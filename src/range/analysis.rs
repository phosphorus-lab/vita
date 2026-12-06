use super::Certificate;
use crate::ir::{
    Binary, Block, Expression, ExpressionKind as Expr, Function, Program, ReceiverCallee,
    Statement, Type,
};
use crate::specialize::{map_block, map_expression};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

// A bounded cache allows a recursive call with a decreasing interval to have a
// tighter summary. A repeated active context uses the full result type bound.
// Budget exhaustion schedules a conservative entry instead of skipping a call.
pub(super) const CONTEXTS_PER_FUNCTION: usize = 128;
const CALL_DEPTH: usize = 96;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Interval {
    pub(super) low: i128,
    pub(super) high: i128,
}

type Numeric = Option<Interval>;

impl Interval {
    pub(super) fn for_type(ty: &Type) -> Numeric {
        let scalar = ty.scalar()?;
        if !scalar.integer() || (scalar.bits() == 128 && !scalar.signed()) {
            return None;
        }
        let (low, high) = scalar.bounds();
        Some(Self { low, high })
    }

    fn exact(value: i128) -> Self {
        Self {
            low: value,
            high: value,
        }
    }

    fn union(self, other: Self) -> Self {
        Self {
            low: self.low.min(other.low),
            high: self.high.max(other.high),
        }
    }

    pub(super) fn intersect(self, other: Self) -> Numeric {
        let low = self.low.max(other.low);
        let high = self.high.min(other.high);
        (low <= high).then_some(Self { low, high })
    }

    fn arithmetic(self, other: Self, operation: Binary) -> Numeric {
        let (low, high) = match operation {
            Binary::Add => (
                self.low.checked_add(other.low)?,
                self.high.checked_add(other.high)?,
            ),
            Binary::Subtract => (
                self.low.checked_sub(other.high)?,
                self.high.checked_sub(other.low)?,
            ),
            Binary::Multiply => {
                let products = [
                    self.low.checked_mul(other.low)?,
                    self.low.checked_mul(other.high)?,
                    self.high.checked_mul(other.low)?,
                    self.high.checked_mul(other.high)?,
                ];
                (*products.iter().min()?, *products.iter().max()?)
            }
            _ => return None,
        };
        Some(Self { low, high })
    }
}

#[derive(Clone)]
struct State {
    locals: Vec<Numeric>,
    reachable: bool,
}

impl State {
    fn merge(mut self, other: Self) -> Self {
        if !self.reachable {
            return other;
        }
        if other.reachable {
            for (left, right) in self.locals.iter_mut().zip(other.locals) {
                // None represents unknown at a join, including a local forgotten
                // by an unsupported statement.
                *left = left.zip(right).map(|(left, right)| left.union(right));
            }
        }
        self
    }
}

struct Frame<'a> {
    body: &'a Function,
    returns: Numeric,
    function: usize,
}

impl Frame<'_> {
    fn record_return(&mut self, value: Numeric) {
        if let Some(value) = value.or_else(|| Interval::for_type(&self.body.result)) {
            self.returns = Some(self.returns.map_or(value, |previous| previous.union(value)));
        }
    }
}

pub(super) type Context = Vec<Numeric>;

#[derive(Clone, Copy)]
enum Summary {
    Active,
    Complete(Numeric),
}

struct Analysis<'a> {
    program: &'a Program,
    units: &'a [usize],
    sites: &'a BTreeMap<usize, Certificate>,
    checks: BTreeMap<Certificate, bool>,
    contexts: Vec<BTreeMap<Context, Summary>>,
    pending: VecDeque<usize>,
    scheduled: BTreeSet<usize>,
    depth: usize,
}

pub(super) struct Prepared {
    program: Program,
    sites: BTreeMap<usize, Certificate>,
}

impl Prepared {
    pub(super) fn new(program: &Program) -> Self {
        let mut program = program.clone();
        let mut sites = BTreeMap::new();
        for (function, body) in program.functions.iter_mut().enumerate() {
            let mut site = 0;
            map_block(&mut body.body, &mut |expression| {
                if matches!(expression.kind, Expr::CheckedBinary { .. }) {
                    sites.insert(
                        std::ptr::from_ref(expression).addr(),
                        Certificate { function, site },
                    );
                }
                site += 1;
            });
        }
        Self { program, sites }
    }

    fn analysis<'a>(&'a self, units: &'a [usize]) -> Analysis<'a> {
        assert!(units.is_empty() || units.len() == self.program.functions.len());
        Analysis {
            program: &self.program,
            units,
            sites: &self.sites,
            checks: BTreeMap::new(),
            contexts: vec![BTreeMap::new(); self.program.functions.len()],
            pending: VecDeque::new(),
            scheduled: BTreeSet::new(),
            depth: 0,
        }
    }

    /// Analyze the contexts that the generated runtime guards will admit.
    pub(super) fn prove_from(
        &self,
        units: &[usize],
        roots: impl IntoIterator<Item = (usize, Context)>,
    ) -> BTreeSet<Certificate> {
        let mut analysis = self.analysis(units);
        for (function, context) in roots {
            analysis.summarize(function, context);
        }
        analysis.finish()
    }
}

pub(super) fn prove(program: &Program, units: &[usize], library: bool) -> BTreeSet<Certificate> {
    let prepared = Prepared::new(program);
    let mut analysis = prepared.analysis(units);
    if library {
        for function in 0..program.functions.len() {
            analysis.schedule_unknown(function);
        }
    } else {
        analysis.schedule_unknown(program.entry);
    }
    analysis.finish()
}

pub(super) fn type_bounds(function: &Function) -> Context {
    function
        .parameters
        .iter()
        .map(|&local| Interval::for_type(&function.locals[local].ty))
        .collect()
}

impl Analysis<'_> {
    fn finish(mut self) -> BTreeSet<Certificate> {
        while let Some(function) = self.pending.pop_front() {
            self.summarize(function, type_bounds(&self.program.functions[function]));
        }
        self.checks
            .into_iter()
            .filter_map(|(site, safe)| safe.then_some(site))
            .collect()
    }

    fn schedule_unknown(&mut self, function: usize) {
        if self.scheduled.insert(function) {
            self.pending.push_back(function);
        }
    }

    fn summarize(&mut self, id: usize, mut context: Context) -> Numeric {
        let body = &self.program.functions[id];
        let full_result = Interval::for_type(&body.result);
        if let Some(summary) = self.contexts[id].get(&context) {
            return match summary {
                Summary::Active => full_result,
                Summary::Complete(result) => *result,
            };
        }
        if self.depth >= CALL_DEPTH {
            self.schedule_unknown(id);
            return full_result;
        }
        if self.contexts[id].len() >= CONTEXTS_PER_FUNCTION {
            context = type_bounds(body);
            if let Some(summary) = self.contexts[id].get(&context) {
                return match summary {
                    Summary::Active => full_result,
                    Summary::Complete(result) => *result,
                };
            }
        }

        self.contexts[id].insert(context.clone(), Summary::Active);
        self.depth += 1;
        let mut frame = Frame {
            body,
            returns: None,
            function: id,
        };
        let mut state = State {
            locals: vec![None; body.locals.len()],
            reachable: true,
        };
        for (&local, value) in body.parameters.iter().zip(context.iter().copied()) {
            state.locals[local] = value;
        }
        for destructor in body.locals.iter().filter_map(|local| local.drop) {
            self.schedule_unknown(destructor);
        }
        self.block(&mut frame, &mut state, &body.body);
        self.depth -= 1;
        let result = frame.returns.or(full_result);
        self.contexts[id].insert(context, Summary::Complete(result));
        result
    }

    fn block(&mut self, frame: &mut Frame<'_>, state: &mut State, block: &Block) {
        for statement in &block.statements {
            if !state.reachable {
                break;
            }
            match statement {
                Statement::Initialize { local, value } | Statement::Assign { local, value } => {
                    let value = self.expression(frame, state, value);
                    state.locals[*local] =
                        Interval::for_type(&frame.body.locals[*local].ty).and(value);
                }
                Statement::Return(value) => {
                    let value = self.expression(frame, state, value);
                    if state.reachable {
                        frame.record_return(value);
                        state.reachable = false;
                    }
                }
                Statement::Evaluate(value)
                | Statement::Print { value, .. }
                | Statement::CellUpdate { value, .. } => {
                    self.expression(frame, state, value);
                }
                Statement::If {
                    condition,
                    then_block,
                    else_block,
                } => {
                    self.expression(frame, state, condition);
                    let mut yes = narrowed(state.clone(), condition, true);
                    let mut no = narrowed(state.clone(), condition, false);
                    self.block(frame, &mut yes, then_block);
                    self.block(frame, &mut no, else_block);
                    clear_scope(&mut yes, then_block);
                    clear_scope(&mut no, else_block);
                    *state = yes.merge(no);
                }
                Statement::Block(block) => {
                    self.block(frame, state, block);
                    clear_scope(state, block);
                }
                Statement::Drop(_) | Statement::ReleaseCell(_) => {}
                statement => {
                    // Loop backedges, match bindings, and mutable aggregate
                    // effects are opaque to this rule. Calls under them can
                    // still reach user functions with any valid argument.
                    let mut block = Block {
                        statements: vec![statement.clone()],
                        locals: Vec::new(),
                        returns: false,
                    };
                    map_block(&mut block, &mut |expression| self.opaque_edge(expression));
                    uncertain(frame, state);
                }
            }
        }
    }

    fn expression(
        &mut self,
        frame: &mut Frame<'_>,
        state: &mut State,
        expression: &Expression,
    ) -> Numeric {
        if !state.reachable {
            return None;
        }
        let full = Interval::for_type(&expression.ty);
        match &expression.kind {
            Expr::Integer(value) => full.map(|_| Interval::exact(*value)),
            Expr::Local(local) => full.and(state.locals[*local]).or(full),
            Expr::Boolean(_) | Expr::Unit | Expr::Text(_) => None,
            Expr::BlockValue { block, value } => self.block_value(frame, state, block, value),
            Expr::IfValue {
                condition,
                then_block,
                then_value,
                else_block,
                else_value,
            } => {
                self.expression(frame, state, condition);
                let mut yes = narrowed(state.clone(), condition, true);
                let mut no = narrowed(state.clone(), condition, false);
                let left = self.block_value(frame, &mut yes, then_block, then_value);
                let right = self.block_value(frame, &mut no, else_block, else_value);
                let value = match (yes.reachable, no.reachable) {
                    (true, true) => left.zip(right).map(|(left, right)| left.union(right)),
                    (true, false) => left,
                    (false, true) => right,
                    (false, false) => None,
                };
                *state = yes.merge(no);
                value.or(full)
            }
            Expr::ReleaseCells { value, .. } => self.expression(frame, state, value),
            Expr::CellNew(value) | Expr::CellAccess { cell: value, .. } => {
                self.expression(frame, state, value);
                None
            }
            Expr::CellRead(cell) => match &cell.kind {
                // The newly created cell cannot be written through an alias
                // between its initialization and this read.
                Expr::CellNew(value) => self.expression(frame, state, value),
                _ => {
                    self.expression(frame, state, cell);
                    full
                }
            },
            Expr::Compare { left, right, .. } => {
                self.expression(frame, state, left);
                self.expression(frame, state, right);
                full
            }
            Expr::Not(value) => {
                self.expression(frame, state, value);
                full
            }
            Expr::CheckedBinary {
                operation,
                left,
                right,
            }
            | Expr::BinaryProven {
                operation,
                left,
                right,
            } => {
                let left = self.expression(frame, state, left);
                let right = self.expression(frame, state, right);
                if !state.reachable {
                    return None;
                }
                let valid = full
                    .zip(left.zip(right))
                    .and_then(|(limit, (left, right))| {
                        let result = left.arithmetic(right, *operation)?;
                        (result.intersect(limit) == Some(result)).then_some(result)
                    });
                if let Some(&site) = self.sites.get(&std::ptr::from_ref(expression).addr()) {
                    self.checks
                        .entry(site)
                        .and_modify(|safe| *safe &= valid.is_some())
                        .or_insert(valid.is_some());
                }
                valid.or(full)
            }
            Expr::Call {
                function,
                arguments,
            } => {
                let context: Context = arguments
                    .iter()
                    .map(|argument| self.expression(frame, state, argument))
                    .collect();
                if !state.reachable {
                    return None;
                }
                if self.units.is_empty() || self.units[frame.function] == self.units[*function] {
                    self.summarize(*function, context).or(full)
                } else {
                    self.schedule_unknown(*function);
                    full
                }
            }
            _ => {
                map_expression(&mut expression.clone(), &mut |expression| {
                    self.opaque_edge(expression)
                });
                uncertain(frame, state);
                full
            }
        }
    }

    fn block_value(
        &mut self,
        frame: &mut Frame<'_>,
        state: &mut State,
        block: &Block,
        value: &Expression,
    ) -> Numeric {
        self.block(frame, state, block);
        let result = self.expression(frame, state, value);
        clear_scope(state, block);
        result
    }

    fn opaque_edge(&mut self, expression: &Expression) {
        match expression.kind {
            Expr::Call { function, .. }
            | Expr::Parallel { function, .. }
            | Expr::CellMethodCall {
                callee: ReceiverCallee::Function(function),
                ..
            } => {
                self.schedule_unknown(function);
            }
            _ => {}
        }
    }
}

fn clear_scope(state: &mut State, block: &Block) {
    for &local in &block.locals {
        state.locals[local] = None;
    }
}

fn uncertain(frame: &mut Frame<'_>, state: &mut State) {
    state.locals.fill(None);
    // An opaque body may contain an early return.
    frame.record_return(None);
}

fn narrowed(mut state: State, condition: &Expression, taken: bool) -> State {
    match &condition.kind {
        Expr::Boolean(value) => state.reachable &= *value == taken,
        Expr::Not(value) => return narrowed(state, value, !taken),
        Expr::Compare {
            operation,
            left,
            right,
        } => {
            let (local, literal, operation) = match (&left.kind, &right.kind) {
                (Expr::Local(local), Expr::Integer(literal)) => (local, literal, *operation),
                (Expr::Integer(literal), Expr::Local(local)) => {
                    let swapped = match operation {
                        Binary::Less => Binary::Greater,
                        Binary::LessEqual => Binary::GreaterEqual,
                        Binary::Greater => Binary::Less,
                        Binary::GreaterEqual => Binary::LessEqual,
                        operation => *operation,
                    };
                    (local, literal, swapped)
                }
                _ => return state,
            };
            let Some(current) =
                Interval::for_type(&left.ty).and_then(|full| state.locals[*local].or(Some(full)))
            else {
                return state;
            };
            let limit = match (operation, taken) {
                (Binary::Less, true) | (Binary::GreaterEqual, false) => {
                    literal.checked_sub(1).map(|high| Interval {
                        low: i128::MIN,
                        high,
                    })
                }
                (Binary::Greater, true) | (Binary::LessEqual, false) => {
                    literal.checked_add(1).map(|low| Interval {
                        low,
                        high: i128::MAX,
                    })
                }
                (Binary::LessEqual, true) | (Binary::Greater, false) => Some(Interval {
                    low: i128::MIN,
                    high: *literal,
                }),
                (Binary::GreaterEqual, true) | (Binary::Less, false) => Some(Interval {
                    low: *literal,
                    high: i128::MAX,
                }),
                (Binary::Equal, true) | (Binary::NotEqual, false) => {
                    Some(Interval::exact(*literal))
                }
                (Binary::Equal, false) | (Binary::NotEqual, true)
                    if current == Interval::exact(*literal) =>
                {
                    None
                }
                _ => return state,
            };
            state.locals[*local] = limit.and_then(|limit| current.intersect(limit));
            state.reachable &= state.locals[*local].is_some();
        }
        _ => {}
    }
    state
}
