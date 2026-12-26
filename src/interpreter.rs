use crate::diagnostic::{FailureKind, Span};
use crate::ir::{
    Binary, Block, CellProjection, CellReceiver, Expression, ExpressionKind, Program,
    ReceiverCallee, Scalar, Statement, Type,
};
use crate::stack_budget::StackBudget;
use std::cell::RefCell;
use std::collections::HashSet;
use std::fmt;
use std::io::{self, BufRead};
use std::rc::Rc;

mod c_buffer;
mod gpu;
mod host_cli;
mod octets;
mod primitives;
mod storage;
mod sync;
mod threads;
mod time;
pub use c_buffer::CBufferLibrary;
pub(crate) use host_cli::Host as CliHost;

type Cell = Rc<RefCell<Value>>;
// The outer allocation identifies a map. Its immutable entries can be saved across evaluation.
type CellMap = Rc<RefCell<Rc<CellMapStorage>>>;
type SavedProjection = (usize, Rc<CellMapStorage>);

#[derive(Default)]
struct PathSnapshot {
    first: [Option<SavedProjection>; 2],
    remaining: Vec<SavedProjection>,
}

impl PathSnapshot {
    fn push(&mut self, depth: usize, projection: SavedProjection) {
        if let Some(slot) = self.first.get_mut(depth) {
            *slot = Some(projection);
        } else {
            self.remaining.push(projection);
        }
    }

    fn is_empty(&self) -> bool {
        self.first[0].is_none()
    }

    fn projections(self) -> impl Iterator<Item = SavedProjection> {
        self.first.into_iter().flatten().chain(self.remaining)
    }
}

fn i64_array<const N: usize>(fields: [i64; N]) -> Value {
    let cells = fields
        .into_iter()
        .map(|value| {
            Value::Cell(
                Rc::new(RefCell::new(Value::Integer(i128::from(value)))),
                false,
            )
        })
        .collect();
    Value::CellMap(cell_map(CellMapStorage::Entries(cells)), false)
}

fn cell_map(storage: CellMapStorage) -> CellMap {
    Rc::new(RefCell::new(Rc::new(storage)))
}

fn empty_array_storage(layout: &Type) -> CellMapStorage {
    CellMapStorage::EmptyArray {
        inner_lengths: layout
            .array_dimensions()
            .skip(1)
            .map(Option::unwrap_or_default)
            .collect(),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum CellMapStorage {
    Entries(Vec<Value>),
    /// An empty axis has no first child from which to read the remaining extents.
    EmptyArray {
        inner_lengths: Box<[usize]>,
    },
}

impl std::ops::Deref for CellMapStorage {
    type Target = [Value];

    fn deref(&self) -> &[Value] {
        match self {
            Self::Entries(entries) => entries,
            Self::EmptyArray { .. } => &[],
        }
    }
}

// Drain uniquely owned child maps without tying the call stack to aggregate depth.
impl Drop for CellMapStorage {
    fn drop(&mut self) {
        let Self::Entries(entries) = self else {
            return;
        };
        let mut entries = std::mem::take(entries);
        let mut pending = Vec::new();
        loop {
            for value in entries.drain(..) {
                if let Value::CellMap(child, _) = value
                    && let Some(child) = Rc::into_inner(child)
                    && let Some(mut storage) = Rc::into_inner(child.into_inner())
                    && let Self::Entries(child_entries) = &mut storage
                {
                    pending.push(std::mem::take(child_entries));
                }
            }
            let Some(children) = pending.pop() else {
                break;
            };
            entries = children;
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Integer(i128),
    Character(char),
    Half(f32),
    F32(f32),
    F64(f64),
    F128(i128),
    Text(Rc<str>),
    Octets(Rc<[u8]>),
    Boolean(bool),
    Unit,
    Cell(Cell, bool),
    CellMap(CellMap, bool),
    Array(Rc<RefCell<Vec<Value>>>),
    Slice(Rc<RefCell<Vec<Value>>>),
    Struct(Vec<Value>),
    /// Enum variant index and its payload.
    Variant(usize, Vec<Value>),
}

impl fmt::Display for Value {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Integer(value) => write!(formatter, "{value}"),
            Self::Character(value) => write!(formatter, "{value}"),
            Self::Half(value) | Self::F32(value) => format_float(formatter, f64::from(*value), 8),
            Self::F64(value) => format_float(formatter, *value, 16),
            Self::F128(bits) => formatter.write_str(&crate::quad::format(*bits)),
            Self::Text(value) => write!(formatter, "{value}"),
            Self::Octets(_) => formatter.write_str("<binary storage>"),
            Self::Boolean(value) => write!(formatter, "{value}"),
            Self::Unit => write!(formatter, "()"),
            Self::Cell(..) | Self::CellMap(..) | Self::Array(_) | Self::Slice(_) => {
                write!(formatter, "<storage>")
            }
            Self::Struct(_) => write!(formatter, "<struct>"),
            Self::Variant(..) => write!(formatter, "<enum>"),
        }
    }
}

fn format_float(formatter: &mut fmt::Formatter, value: f64, precision: usize) -> fmt::Result {
    if value.is_nan() {
        return formatter.write_str("nan");
    }
    let decimal = format!("{value:.precision$e}");
    if let Some((mantissa, exponent)) = decimal.split_once('e') {
        let exponent: i32 = exponent.parse().expect("Rust float exponent");
        write!(formatter, "{mantissa}e{exponent:+03}")
    } else {
        formatter.write_str(&decimal)
    }
}

impl Value {
    fn with_grant(self, shared: bool) -> Self {
        match self {
            Self::Cell(cell, _) => Self::Cell(cell, shared),
            Self::CellMap(map, _) => Self::CellMap(map, shared),
            _ => unreachable!("checked cell access operand"),
        }
    }

    fn integer(&self) -> i128 {
        let Self::Integer(value) = self else {
            unreachable!("invalid checked IR operand")
        };
        *value
    }

    fn ordered_integer(&self) -> i128 {
        if let Self::Character(character) = self {
            i128::from(u32::from(*character))
        } else {
            self.integer()
        }
    }

    fn boolean(&self) -> bool {
        let Self::Boolean(value) = self else {
            unreachable!("invalid checked IR operand")
        };
        *value
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum RuntimeError {
    Failure {
        kind: FailureKind,
        span: Span,
    },
    FuelExhausted(Span),
    StackExhausted(Span),
    ClockUnavailable(Span),
    CBuffer {
        message: String,
        span: Span,
    },
    CText {
        message: String,
        span: Span,
    },
    /// Internal: `?` returning an `Err` to the nearest caller. Never escapes `call`.
    Propagate(Box<Value>),
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        self.format_at(formatter, |_| None)
    }
}

impl RuntimeError {
    pub(crate) fn located<'a>(&'a self, program: &'a Program) -> impl fmt::Display + 'a {
        struct Located<'a>(&'a RuntimeError, &'a Program);
        impl fmt::Display for Located<'_> {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.format_at(formatter, |span| self.1.source_file(span))
            }
        }
        Located(self, program)
    }

    fn format_at<'a>(
        &self,
        formatter: &mut fmt::Formatter<'_>,
        source: impl Fn(Span) -> Option<&'a std::path::Path>,
    ) -> fmt::Result {
        let location = |span: &Span| span.location(source(*span));
        match self {
            Self::Failure { kind, span } => {
                write!(
                    formatter,
                    "{}",
                    kind.diagnostic_at(*span, source(*span)).trim_end()
                )
            }
            Self::FuelExhausted(span) => write!(
                formatter,
                "vita: interpreter fuel exhausted at {} (execution limit, not a language failure)",
                location(span)
            ),
            Self::StackExhausted(span) => write!(
                formatter,
                "vita: interpreter stack limit reached at {}",
                location(span)
            ),
            Self::ClockUnavailable(span) => write!(
                formatter,
                "vita: clock read requires the hosted standard library at {}",
                location(span)
            ),
            Self::CBuffer { message, span } => {
                write!(formatter, "vita: C buffer at {}: {message}", location(span))
            }
            Self::CText { message, span } => {
                write!(formatter, "vita: C text at {}: {message}", location(span))
            }
            Self::Propagate(_) => write!(formatter, "vita: internal error propagation"),
        }
    }
}

impl std::error::Error for RuntimeError {}

pub fn run(program: &Program, fuel: u64) -> Result<Value, RuntimeError> {
    execute(program, fuel).0
}

/// Runs with empty input and captures its output.
pub fn execute(program: &Program, fuel: u64) -> (Result<Value, RuntimeError>, String) {
    execute_with_input(program, fuel, &mut io::empty())
}

/// Runs with an explicit input stream and captures the output.
pub fn execute_with_input(
    program: &Program,
    fuel: u64,
    input: &mut dyn BufRead,
) -> (Result<Value, RuntimeError>, String) {
    let mut output = String::new();
    let result = execute_with_io(program, fuel, input, &mut |text| output.push_str(text));
    (result, output)
}

/// Runs with explicit input and delivers each print as it happens.
pub fn execute_with_io(
    program: &Program,
    fuel: u64,
    input: &mut dyn BufRead,
    output: &mut dyn FnMut(&str),
) -> Result<Value, RuntimeError> {
    execute_with_callbacks(program, fuel, input, output, None, None, None)
}

/// Runs with explicit input and output and resolves C buffer calls in the supplied library.
pub fn execute_with_c_library(
    program: &Program,
    fuel: u64,
    input: &mut dyn BufRead,
    output: &mut dyn FnMut(&str),
    library: &CBufferLibrary,
) -> Result<Value, RuntimeError> {
    execute_with_callbacks(program, fuel, input, output, Some(library), None, None)
}

pub(crate) fn execute_with_callbacks(
    program: &Program,
    fuel: u64,
    input: &mut dyn BufRead,
    output: &mut dyn FnMut(&str),
    c_library: Option<&CBufferLibrary>,
    cli_host: Option<&CliHost>,
    auto_gpu: Option<&crate::gpu::AutoGpu>,
) -> Result<Value, RuntimeError> {
    let mut interpreter = Interpreter {
        program,
        fuel,
        worker_fuel: None,
        input,
        output,
        observations: None,
        c_library,
        cli_host,
        auto_gpu,
        gpu_failed: false,
        current: program.entry,
        stack: StackBudget::current(),
        last_span: Span::new(1, 1),
    };
    interpreter.call(program.entry, Vec::new())
}

/// Per-loop observations collected by the optional analysis runtime, keyed by
/// `(function index, loop span)`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Observation {
    pub entries: u64,
    pub iterations: u64,
    pub failures: u64,
}

pub type Observations = std::collections::BTreeMap<(usize, Span), Observation>;

/// Observed scalar argument values per `(function, parameter ordinal)`: value → count.
pub type Arguments =
    std::collections::BTreeMap<(usize, usize), std::collections::BTreeMap<i128, u64>>;

/// Distinct values kept per parameter; extra values only count toward the total.
pub const DISTINCT_LIMIT: usize = 16;

#[derive(Clone, Debug, Default)]
pub struct Trace {
    pub loops: Observations,
    pub arguments: Arguments,
    pub calls: std::collections::BTreeMap<(usize, usize), u64>,
}

/// Runs the program with the analysis runtime enabled. Observations are hints only:
/// they never change program behavior and are never trusted by the compiler.
pub fn observe(program: &Program, fuel: u64) -> (Result<Value, RuntimeError>, String, Trace) {
    let mut input = io::empty();
    let mut output = String::new();
    let mut print = |text: &str| output.push_str(text);
    let mut interpreter = Interpreter {
        program,
        fuel,
        worker_fuel: None,
        input: &mut input,
        output: &mut print,
        observations: Some(Trace::default()),
        c_library: None,
        cli_host: None,
        auto_gpu: None,
        gpu_failed: false,
        current: program.entry,
        stack: StackBudget::current(),
        last_span: Span::new(1, 1),
    };
    let result = interpreter.call(program.entry, Vec::new());
    let trace = interpreter.observations.unwrap_or_default();
    (result, output, trace)
}

enum Flow {
    Normal,
    Break,
    Continue,
}

// An expression can leave its containing function before producing a value.
enum EvalExit {
    Return(Value),
    Error(RuntimeError),
}

impl From<RuntimeError> for EvalExit {
    fn from(error: RuntimeError) -> Self {
        Self::Error(error)
    }
}

struct Interpreter<'program, 'io> {
    worker_fuel: Option<&'io std::sync::atomic::AtomicU64>,
    program: &'program Program,
    fuel: u64,
    input: &'io mut dyn BufRead,
    output: &'io mut dyn FnMut(&str),
    observations: Option<Trace>,
    c_library: Option<&'io CBufferLibrary>,
    cli_host: Option<&'io CliHost>,
    auto_gpu: Option<&'io crate::gpu::AutoGpu>,
    gpu_failed: bool,
    current: usize,
    stack: StackBudget,
    last_span: Span,
}

impl StackBudget {
    fn check(&self, span: Span) -> Result<(), RuntimeError> {
        if self.exhausted() {
            return Err(RuntimeError::StackExhausted(span));
        }
        Ok(())
    }
}

impl Interpreter<'_, '_> {
    fn tick(&mut self, span: Span) -> Result<(), RuntimeError> {
        self.last_span = span;
        self.stack.check(span)?;
        if let Some(fuel) = self.worker_fuel {
            use std::sync::atomic::Ordering::Relaxed;
            fuel.try_update(Relaxed, Relaxed, |n| n.checked_sub(1))
                .map_err(|_| RuntimeError::FuelExhausted(span))?;
        } else {
            self.fuel = self
                .fuel
                .checked_sub(1)
                .ok_or(RuntimeError::FuelExhausted(span))?;
        }
        Ok(())
    }

    fn call(&mut self, function: usize, arguments: Vec<Value>) -> Result<Value, RuntimeError> {
        self.call_values(function, arguments)
            .map(|(value, _)| value)
    }

    fn call_values(
        &mut self,
        function: usize,
        arguments: Vec<Value>,
    ) -> Result<(Value, Option<Value>), RuntimeError> {
        if let Some(trace) = &mut self.observations {
            for (ordinal, argument) in arguments.iter().enumerate() {
                let value = match argument {
                    Value::Integer(value) => *value,
                    Value::Boolean(value) => i128::from(*value),
                    _ => continue,
                };
                *trace.calls.entry((function, ordinal)).or_default() += 1;
                let values = trace.arguments.entry((function, ordinal)).or_default();
                if values.contains_key(&value) || values.len() < DISTINCT_LIMIT {
                    *values.entry(value).or_default() += 1;
                }
            }
        }
        // A call owns the access established by its arguments through return, even
        // if the callee rebinds a parameter or the caller has no later local uses.
        // Private Buffer routines can take ownership of their evaluated arguments.
        let callee = &self.program.functions[function];
        let leases: Vec<_> = arguments
            .iter()
            .enumerate()
            .filter(|&(ordinal, value)| {
                matches!(value, Value::Cell(..) | Value::CellMap(..))
                    && !(ordinal == 0 && callee.transfers_buffer_receiver())
                    && !callee.consumes_octet_parameter(ordinal)
            })
            .map(|(_, value)| value.clone())
            .collect();
        let caller = std::mem::replace(&mut self.current, function);
        let result = self.invoke(function, arguments);
        self.current = caller;
        drop(leases);
        result
    }

    fn record(&mut self, span: Span, update: impl FnOnce(&mut Observation)) {
        if let Some(trace) = &mut self.observations {
            update(trace.loops.entry((self.current, span)).or_default());
        }
    }

    fn invoke(
        &mut self,
        function: usize,
        arguments: Vec<Value>,
    ) -> Result<(Value, Option<Value>), RuntimeError> {
        let function = &self.program.functions[function];
        let mut locals = vec![None; function.locals.len()];
        for (&parameter, argument) in function.parameters.iter().zip(arguments) {
            locals[parameter] = Some(argument);
        }
        let result = match self.block(&function.body, &mut locals) {
            Err(EvalExit::Return(value)) => value,
            Ok(_) => Value::Unit,
            Err(EvalExit::Error(RuntimeError::Propagate(value))) => *value,
            Err(EvalExit::Error(error)) => return Err(error),
        };
        let receiver = if function.receiver {
            locals[function.parameters[0]].take()
        } else {
            None
        };
        Ok((result, receiver))
    }

    fn block(&mut self, block: &Block, locals: &mut [Option<Value>]) -> Result<Flow, EvalExit> {
        let flow = self.block_statements(block, locals);
        for &local in block.locals.iter().rev() {
            locals[local] = None;
        }
        flow
    }

    fn block_statements(
        &mut self,
        block: &Block,
        locals: &mut [Option<Value>],
    ) -> Result<Flow, EvalExit> {
        self.stack.check(self.last_span)?;
        let mut flow = Flow::Normal;
        for statement in &block.statements {
            match statement {
                Statement::Drop(local) => self.drop(*local, locals)?,
                Statement::ReleaseCell(local) => locals[*local] = None,
                Statement::Initialize { local, value } | Statement::Assign { local, value } => {
                    locals[*local] = Some(self.expression(value, locals)?);
                }
                Statement::CellUpdate {
                    local,
                    value,
                    shared,
                } => {
                    let Some(Value::Cell(cell, granted)) = locals[*local].clone() else {
                        unreachable!("checked cell update target")
                    };
                    let result = self.expression(value, locals)?;
                    if *shared || granted {
                        *cell.borrow_mut() = result;
                    } else {
                        locals[*local] = None;
                        let updated = if Rc::strong_count(&cell) == 1 {
                            *cell.borrow_mut() = result;
                            cell
                        } else {
                            Rc::new(RefCell::new(result))
                        };
                        locals[*local] = Some(Value::Cell(updated, false));
                    }
                }
                Statement::CellArrayUpdate {
                    local,
                    index,
                    value,
                    compound,
                    shared,
                    span,
                } => {
                    let Some(Value::CellMap(mut array, granted)) = locals[*local].clone() else {
                        unreachable!("checked array update target")
                    };
                    let index_value = self.integer_expression(index, locals)? as usize;
                    let position = cell_map_index(&array, index_value, index.span)?;
                    let snapshot = (!*shared && !granted).then(|| array.borrow().clone());
                    let Value::Cell(cell, _) = position else {
                        unreachable!("checked scalar array element")
                    };
                    let left = compound.map(|_| cell.borrow().clone());
                    let rhs = self.expression(value, locals)?;
                    let result = if let Some(operation) = compound {
                        numeric_operation(
                            *operation,
                            left.unwrap(),
                            rhs,
                            value.ty.scalar().unwrap(),
                            *span,
                        )?
                    } else {
                        rhs
                    };
                    if *shared || granted {
                        *cell.borrow_mut() = result;
                    } else {
                        locals[*local] = None;
                        drop(cell);
                        detach_path(
                            &mut array,
                            [(
                                index_value,
                                snapshot.expect("ordinary array write snapshot"),
                            )],
                            result,
                        );
                        locals[*local] = Some(Value::CellMap(array, false));
                    }
                }
                Statement::CellPathRebind {
                    local,
                    path,
                    value,
                    dynamic_shape_depth,
                    shared,
                    span,
                } => {
                    let Some(Value::CellMap(mut root, granted)) = locals[*local].clone() else {
                        unreachable!("checked rebind target")
                    };
                    let shared = *shared || granted;
                    // A single ordinary element rebind only needs the original
                    // entry list. Keep it alive across the RHS, without cloning
                    // the selected reference or constructing a nested path.
                    if !shared
                        && *dynamic_shape_depth == 0
                        && let [CellProjection::Index(index)] = path.as_slice()
                    {
                        let offset = self.integer_expression(index, locals)? as usize;
                        let saved = {
                            let storage = root.borrow();
                            if offset >= storage.len() {
                                return Err(RuntimeError::Failure {
                                    kind: FailureKind::Bounds,
                                    span: index.span,
                                }
                                .into());
                            }
                            storage.clone()
                        };
                        let replacement = self.expression(value, locals)?;
                        locals[*local] = None;
                        *mutable_leaf(&mut root, [(offset, saved)]) = replacement;
                        locals[*local] = Some(Value::CellMap(root, false));
                        continue;
                    }
                    let (selected, snapshot) = self.project_path(&root, path, locals, !shared)?;
                    let replacement = self.expression(value, locals)?;
                    if *dynamic_shape_depth != 0 {
                        check_array_shape(&selected, &replacement, *dynamic_shape_depth, *span)?;
                    }
                    if shared {
                        match (selected, replacement) {
                            (Value::CellMap(destination, _), Value::CellMap(source, _)) => {
                                rebind_shared_map(&destination, &source, &value.ty, *span)?;
                            }
                            (Value::Cell(destination, _), Value::Cell(source, _)) => {
                                let data = source.borrow().clone();
                                *destination.borrow_mut() = data;
                            }
                            _ => unreachable!("checked shared path rebind operands"),
                        }
                    } else {
                        locals[*local] = None;
                        drop(selected);
                        *mutable_leaf(&mut root, snapshot.projections()) = replacement;
                        locals[*local] = Some(Value::CellMap(root, false));
                    }
                }
                Statement::CellPathUpdate {
                    local,
                    path,
                    value,
                    compound,
                    shared,
                    span,
                } => {
                    let Some(Value::CellMap(mut map, granted)) = locals[*local].clone() else {
                        unreachable!("checked field update target")
                    };
                    let (selected, snapshot) =
                        self.project_path(&map, path, locals, !*shared && !granted)?;
                    let Value::Cell(cell, _) = selected else {
                        unreachable!("checked leaf projection")
                    };
                    let left = compound.map(|_| cell.borrow().clone());
                    let rhs = self.expression(value, locals)?;
                    let result = if let Some(operation) = compound {
                        numeric_operation(
                            *operation,
                            left.unwrap(),
                            rhs,
                            value.ty.scalar().unwrap(),
                            *span,
                        )?
                    } else {
                        rhs
                    };
                    if *shared || granted {
                        *cell.borrow_mut() = result;
                    } else {
                        locals[*local] = None;
                        drop(cell);
                        detach_path(&mut map, snapshot.projections(), result);
                        locals[*local] = Some(Value::CellMap(map, false));
                    }
                }
                Statement::Store {
                    slice,
                    index,
                    value,
                    compound,
                    span,
                } => {
                    let Value::Slice(values) = self.expression(slice, locals)? else {
                        unreachable!("checked store target")
                    };
                    let position = self.integer_expression(index, locals)?;
                    let position = usize::try_from(position)
                        .ok()
                        .filter(|position| *position < values.borrow().len())
                        .ok_or(RuntimeError::Failure {
                            kind: FailureKind::Bounds,
                            span: slice.span,
                        })?;
                    let right = self.expression(value, locals)?;
                    let stored = match compound {
                        None => right,
                        Some(operation) => {
                            let left = values.borrow()[position].clone();
                            numeric_operation(
                                *operation,
                                left,
                                right,
                                value.ty.scalar().unwrap(),
                                *span,
                            )?
                        }
                    };
                    values.borrow_mut()[position] = stored;
                }
                Statement::SetField {
                    local,
                    field,
                    value,
                    compound,
                    span,
                } => {
                    let right = self.expression(value, locals)?;
                    let Some(Value::Struct(fields)) = &mut locals[*local] else {
                        unreachable!("checked struct local")
                    };
                    fields[*field] = match compound {
                        None => right,
                        Some(operation) => numeric_operation(
                            *operation,
                            fields[*field].clone(),
                            right,
                            value.ty.scalar().unwrap(),
                            *span,
                        )?,
                    };
                }
                Statement::Return(value) => {
                    return Err(EvalExit::Return(self.expression(value, locals)?));
                }
                Statement::Evaluate(value) => {
                    self.expression(value, locals)?;
                }
                Statement::Print { value, newline } => {
                    let value = self.expression(value, locals)?;
                    let mut text = value.to_string();
                    if *newline {
                        text.push('\n');
                    }
                    (self.output)(&text);
                }
                Statement::Match { value, arms } => {
                    let (variant, payload) = match self.expression(value, locals)? {
                        Value::Variant(variant, payload) => (variant, payload),
                        Value::CellMap(entries, _) => {
                            let entries = entries.borrow();
                            let Value::Cell(tag, _) = &entries[0] else {
                                unreachable!("checked enum discriminator")
                            };
                            (tag.borrow().integer() as usize, entries[1..].to_vec())
                        }
                        _ => unreachable!("checked match operand"),
                    };
                    let arm = arms
                        .iter()
                        .find(|arm| arm.variant.is_none_or(|other| other == variant))
                        .expect("checked match is exhaustive");
                    for (binding, value) in arm.bindings.iter().zip(payload) {
                        if let Some(local) = binding {
                            locals[*local] = Some(value);
                        }
                    }
                    flow = self.block(&arm.body, locals)?;
                }
                Statement::If {
                    condition,
                    then_block,
                    else_block,
                } => {
                    let branch = if self.expression(condition, locals)?.boolean() {
                        then_block
                    } else {
                        else_block
                    };
                    flow = self.block(branch, locals)?;
                }
                Statement::For {
                    index,
                    start,
                    end,
                    body,
                    span,
                } => {
                    let mut current = self.integer_expression(start, locals)?;
                    let bound = self.integer_expression(end, locals)?;
                    self.record(*span, |observation| observation.entries += 1);
                    while current < bound {
                        self.tick(*span)?;
                        self.record(*span, |observation| observation.iterations += 1);
                        locals[*index] = Some(Value::Integer(current));
                        let outcome = self.block(body, locals);
                        if matches!(outcome, Err(EvalExit::Error(RuntimeError::Failure { .. }))) {
                            self.record(*span, |observation| observation.failures += 1);
                        }
                        match outcome? {
                            Flow::Break => break,
                            Flow::Normal | Flow::Continue => {}
                        }
                        current = checked(current.checked_add(1), Scalar::Usize, *span)?;
                    }
                    locals[*index] = None;
                }
                Statement::While {
                    condition,
                    body,
                    span,
                } => {
                    if self.try_gpu_while(condition, body, locals) {
                        continue;
                    }
                    while self.expression(condition, locals)?.boolean() {
                        self.tick(*span)?;
                        match self.block(body, locals)? {
                            Flow::Break => break,
                            Flow::Normal | Flow::Continue => {}
                        }
                    }
                }
                Statement::Loop { body, span, .. } => loop {
                    self.tick(*span)?;
                    match self.block(body, locals)? {
                        Flow::Break => break,
                        Flow::Normal | Flow::Continue => {}
                    }
                },
                Statement::Break => flow = Flow::Break,
                Statement::Continue => flow = Flow::Continue,
                Statement::Block(block) => {
                    flow = self.block(block, locals)?;
                }
            }
            if !matches!(flow, Flow::Normal) {
                break;
            }
        }
        Ok(flow)
    }

    fn project_path(
        &mut self,
        root: &CellMap,
        path: &[CellProjection],
        locals: &mut [Option<Value>],
        save_path: bool,
    ) -> Result<(Value, PathSnapshot), EvalExit> {
        let mut selected = Value::CellMap(root.clone(), false);
        let mut snapshot = PathSnapshot::default();
        for (depth, part) in path.iter().enumerate() {
            let Value::CellMap(map, _) = selected else {
                unreachable!("checked intermediate projection")
            };
            let (index, child) = match part {
                CellProjection::Field(index) => (*index, map.borrow()[*index].clone()),
                CellProjection::Index(index) => {
                    let offset = self.integer_expression(index, locals)? as usize;
                    (offset, cell_map_index(&map, offset, index.span)?)
                }
            };
            if save_path {
                snapshot.push(depth, (index, map.borrow().clone()));
            }
            selected = child;
        }
        Ok((selected, snapshot))
    }

    fn block_value(
        &mut self,
        block: &Block,
        value: &Expression,
        locals: &mut [Option<Value>],
    ) -> Result<Value, EvalExit> {
        let result = match self.block_statements(block, locals) {
            Ok(Flow::Normal) => self.expression(value, locals),
            Ok(Flow::Break | Flow::Continue) => unreachable!("checked value block loop control"),
            Err(exit) => Err(exit),
        };
        for &local in block.locals.iter().rev() {
            locals[local] = None;
        }
        result
    }

    fn array_repeat(
        &mut self,
        expression: &Expression,
        count: &Expression,
        seed: &Expression,
        locals: &mut [Option<Value>],
    ) -> Result<Value, EvalExit> {
        let length = self.integer_expression(count, locals)? as usize;
        let allocation_failure = || RuntimeError::Failure {
            kind: FailureKind::Allocation,
            span: expression.span,
        };
        if length > (isize::MAX as usize) / 16 {
            return Err(allocation_failure().into());
        }
        let storage = if length == 0 {
            empty_array_storage(&expression.ty)
        } else {
            let mut cells = Vec::new();
            cells
                .try_reserve_exact(length)
                .map_err(|_| allocation_failure())?;
            if let ExpressionKind::CellNew(literal) = &seed.kind
                && let ExpressionKind::Text(text) = &literal.kind
            {
                // The literal backing can be shared. Each element still owns
                // its cell, and every evaluation consumes the original fuel.
                let text: Rc<str> = Rc::from(text.as_str());
                for _ in 0..length {
                    self.tick(seed.span)?;
                    self.tick(literal.span)?;
                    cells.push(Value::Cell(
                        Rc::new(RefCell::new(Value::Text(text.clone()))),
                        false,
                    ));
                }
            } else {
                let depth = seed.ty.dynamic_shape_depth();
                for _ in 0..length {
                    let value = self.expression(seed, locals)?.with_grant(false);
                    if depth != 0
                        && let Some(first) = cells.first()
                    {
                        check_array_shape(first, &value, depth, seed.span)?;
                    }
                    cells.push(value);
                }
            }
            CellMapStorage::Entries(cells)
        };
        Ok(Value::CellMap(cell_map(storage), false))
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    fn read_cell(
        &mut self,
        operand: &Expression,
        locals: &mut [Option<Value>],
    ) -> Result<Value, EvalExit> {
        fn contents(value: &Value) -> Value {
            let Value::Cell(cell, _) = value else {
                unreachable!("checked cell read operand");
            };
            cell.borrow().clone()
        }
        match &operand.kind {
            ExpressionKind::Local(local) => {
                self.tick(operand.span)?;
                Ok(contents(
                    locals[*local].as_ref().expect("checked cell local"),
                ))
            }
            ExpressionKind::CellArrayIndex { array, index } => {
                self.tick(operand.span)?;
                // Capture the original array before the index expression runs.
                let Value::CellMap(array, _) = self.expression(array, locals)? else {
                    unreachable!("checked array index operand");
                };
                let offset = self.integer_expression(index, locals)? as usize;
                let storage = array.borrow();
                let selected = storage.get(offset).ok_or(RuntimeError::Failure {
                    kind: FailureKind::Bounds,
                    span: index.span,
                })?;
                Ok(contents(selected))
            }
            ExpressionKind::CellRecordField { receiver, field } => {
                self.tick(operand.span)?;
                if let ExpressionKind::Local(local) = receiver.kind {
                    self.tick(receiver.span)?;
                    let Some(Value::CellMap(record, _)) = &locals[local] else {
                        unreachable!("checked field receiver");
                    };
                    Ok(contents(&record.borrow()[*field]))
                } else {
                    let Value::CellMap(record, _) = self.expression(receiver, locals)? else {
                        unreachable!("checked field receiver");
                    };
                    Ok(contents(&record.borrow()[*field]))
                }
            }
            ExpressionKind::ReleaseCells {
                value,
                locals: released,
            } if let ExpressionKind::Local(local) = value.kind => {
                self.tick(operand.span)?;
                self.tick(value.span)?;
                // Clearing bindings cannot run guest code. Read the
                // contents directly before clearing the scheduled bindings.
                let loaded = contents(locals[local].as_ref().expect("checked cell local"));
                for &local in released {
                    locals[local] = None;
                }
                Ok(loaded)
            }
            _ => Ok(contents(&self.expression(operand, locals)?)),
        }
    }

    // Integer locals and literals do not need a full Value temporary. Keep
    // the same fuel charges and fall back for expressions with other effects.
    #[inline]
    fn integer_expression(
        &mut self,
        expression: &Expression,
        locals: &mut [Option<Value>],
    ) -> Result<i128, EvalExit> {
        match &expression.kind {
            ExpressionKind::Integer(value) => {
                self.tick(expression.span)?;
                Ok(*value)
            }
            ExpressionKind::Local(local) => {
                self.tick(expression.span)?;
                Ok(locals[*local]
                    .as_ref()
                    .expect("checked integer local")
                    .integer())
            }
            ExpressionKind::CellRead(cell) if let ExpressionKind::Local(local) = cell.kind => {
                self.tick(expression.span)?;
                self.tick(cell.span)?;
                let Some(Value::Cell(cell, _)) = &locals[local] else {
                    unreachable!("checked integer cell local");
                };
                Ok(cell.borrow().integer())
            }
            _ => Ok(self.expression(expression, locals)?.integer()),
        }
    }

    fn expression(
        &mut self,
        expression: &Expression,
        locals: &mut [Option<Value>],
    ) -> Result<Value, EvalExit> {
        self.tick(expression.span)?;
        Ok(match &expression.kind {
            ExpressionKind::Boolean(value) => Value::Boolean(*value),
            ExpressionKind::Unit => Value::Unit,
            ExpressionKind::Local(local) => locals[*local]
                .clone()
                .expect("checked local is initialized"),
            ExpressionKind::Move(local) => locals[*local]
                .take()
                .expect("checked move source is initialized"),
            ExpressionKind::CellRead(cell) => self.read_cell(cell, locals)?,
            ExpressionKind::CellAccess { cell, shared } => {
                self.expression(cell, locals)?.with_grant(*shared)
            }
            ExpressionKind::CellArrayLength(array) => {
                if let ExpressionKind::Local(local) = array.kind {
                    self.tick(array.span)?;
                    let Some(Value::CellMap(array, _)) = &locals[local] else {
                        unreachable!("checked array length operand");
                    };
                    Value::Integer(array.borrow().len() as i128)
                } else {
                    let Value::CellMap(array, _) = self.expression(array, locals)? else {
                        unreachable!("checked array length operand");
                    };
                    Value::Integer(array.borrow().len() as i128)
                }
            }
            ExpressionKind::CellRecordField { receiver, field }
                if let ExpressionKind::Local(local) = receiver.kind =>
            {
                self.tick(receiver.span)?;
                let Some(Value::CellMap(record, _)) = &locals[local] else {
                    unreachable!("checked field receiver")
                };
                record.borrow()[*field].clone()
            }
            ExpressionKind::CellArrayIndex { array, index } => {
                let Value::CellMap(array, _) = self.expression(array, locals)? else {
                    unreachable!("checked array index operand")
                };
                let i = self.integer_expression(index, locals)? as usize;
                cell_map_index(&array, i, index.span)?
            }
            ExpressionKind::Integer(value) if expression.ty.scalar() == Some(Scalar::Char) => {
                Value::Character(char::from_u32(*value as u32).expect("checked character literal"))
            }
            ExpressionKind::Integer(value)
                if expression.ty.scalar().is_some_and(Scalar::narrow_float) =>
            {
                Value::Half(crate::half::decode(
                    *value as u16,
                    expression.ty.scalar().unwrap(),
                ))
            }
            ExpressionKind::Integer(value) if expression.ty.scalar() == Some(Scalar::Float(32)) => {
                Value::F32(f32::from_bits(*value as u32))
            }
            ExpressionKind::Integer(value) if expression.ty.scalar() == Some(Scalar::Float(64)) => {
                Value::F64(f64::from_bits(*value as u64))
            }
            ExpressionKind::Integer(value)
                if expression.ty.scalar() == Some(Scalar::Float(128)) =>
            {
                Value::F128(*value)
            }
            ExpressionKind::Integer(value) => Value::Integer(*value),
            ExpressionKind::CheckedBinary {
                operation,
                left,
                right,
            }
            | ExpressionKind::BinaryProven {
                operation,
                left,
                right,
            } => {
                let scalar = expression.ty.scalar().unwrap();
                if scalar.integer() {
                    let left = self.integer_expression(left, locals)?;
                    let right = self.integer_expression(right, locals)?;
                    Value::Integer(arithmetic(
                        *operation,
                        left,
                        right,
                        scalar,
                        expression.span,
                    )?)
                } else {
                    let left = self.expression(left, locals)?;
                    let right = self.expression(right, locals)?;
                    numeric_operation(*operation, left, right, scalar, expression.span)?
                }
            }
            ExpressionKind::Compare {
                operation,
                left,
                right,
            } => {
                if left.ty.scalar().is_some_and(Scalar::integer)
                    && right.ty.scalar().is_some_and(Scalar::integer)
                {
                    let left = self.integer_expression(left, locals)?;
                    let right = self.integer_expression(right, locals)?;
                    return Ok(Value::Boolean(match operation {
                        Binary::Equal => left == right,
                        Binary::NotEqual => left != right,
                        Binary::Less => left < right,
                        Binary::LessEqual => left <= right,
                        Binary::Greater => left > right,
                        Binary::GreaterEqual => left >= right,
                        _ => unreachable!("checked integer comparison"),
                    }));
                }
                let left = self.expression(left, locals)?;
                let right = self.expression(right, locals)?;
                if let (Value::F128(left), Value::F128(right)) = (&left, &right) {
                    return Ok(Value::Boolean(crate::quad::compare(
                        *operation, *left, *right,
                    )));
                }
                use std::cmp::Ordering::{Equal, Greater, Less};
                let order = || match (&left, &right) {
                    (Value::Half(left), Value::Half(right))
                    | (Value::F32(left), Value::F32(right)) => left.partial_cmp(right),
                    (Value::F64(left), Value::F64(right)) => left.partial_cmp(right),
                    _ => Some(left.ordered_integer().cmp(&right.ordered_integer())),
                };
                let result = match operation {
                    Binary::Equal => left == right,
                    Binary::NotEqual => left != right,
                    Binary::Less => order() == Some(Less),
                    Binary::LessEqual => matches!(order(), Some(Less | Equal)),
                    Binary::Greater => order() == Some(Greater),
                    Binary::GreaterEqual => matches!(order(), Some(Greater | Equal)),
                    _ => unreachable!(),
                };
                Value::Boolean(result)
            }
            ExpressionKind::Logical {
                operation,
                left,
                right,
            } => {
                let left = self.expression(left, locals)?.boolean();
                let result = match operation {
                    Binary::And => left && self.expression(right, locals)?.boolean(),
                    Binary::Or => left || self.expression(right, locals)?.boolean(),
                    _ => unreachable!(),
                };
                Value::Boolean(result)
            }
            _ => return self.complex_expression(expression, locals),
        })
    }

    // Keep aggregate and hosted operations out of the frame for ordinary reads.
    #[inline(never)]
    fn complex_expression(
        &mut self,
        expression: &Expression,
        locals: &mut [Option<Value>],
    ) -> Result<Value, EvalExit> {
        let span = expression.span;
        Ok(match &expression.kind {
            ExpressionKind::Integer(_)
            | ExpressionKind::Boolean(_)
            | ExpressionKind::Unit
            | ExpressionKind::Local(_)
            | ExpressionKind::Move(_)
            | ExpressionKind::CellRead(_)
            | ExpressionKind::CellArrayIndex { .. }
            | ExpressionKind::CellAccess { .. }
            | ExpressionKind::CellArrayLength(_)
            | ExpressionKind::CheckedBinary { .. }
            | ExpressionKind::BinaryProven { .. }
            | ExpressionKind::Compare { .. }
            | ExpressionKind::Logical { .. } => unreachable!("handled by expression"),
            ExpressionKind::Text(value) => Value::Text(Rc::from(value.as_str())),
            ExpressionKind::CTextCall { symbol, value } => {
                let Value::Text(input) = self.expression(value, locals)? else {
                    unreachable!("checked C text argument")
                };
                let error = |message| RuntimeError::CText { message, span };
                if symbol.starts_with(crate::ir::HOST_TEXT_PREFIX) {
                    if expression.ty == Type::Scalar(Scalar::Octets) {
                        if let Some(host) = self.cli_host
                            && let Some(bytes) = host.bytes(symbol, &input).map_err(error)?
                        {
                            return Ok(Value::Octets(bytes));
                        }
                        return Err(
                            error("operation requires the hosted standard library".into()).into(),
                        );
                    }
                    if let Some(host) = self.cli_host
                        && let Some(text) = host.text(symbol, &input).map_err(error)?
                    {
                        return Ok(Value::Text(text));
                    }
                    return Err(
                        error("operation requires the hosted standard library".into()).into(),
                    );
                }
                let library = self.c_library.ok_or_else(|| {
                    error(format!(
                        "{symbol} requires a C library (pass --c-lib <path>)"
                    ))
                })?;
                let text =
                    library
                        .text(symbol, &input)
                        .map_err(error)?
                        .ok_or(RuntimeError::Failure {
                            kind: FailureKind::InvalidCText,
                            span,
                        })?;
                Value::Text(text)
            }
            ExpressionKind::Time { op, args } => self.time(*op, args, locals, span)?,
            ExpressionKind::Sync { args } => self.sync(args, locals, span)?,
            ExpressionKind::ThreadCount => {
                let word = self
                    .cli_host
                    .and_then(host_cli::Host::thread_count)
                    .ok_or_else(|| RuntimeError::CText {
                        message: "operation requires the hosted standard library".into(),
                        span,
                    })?;
                Value::Integer(i128::from(word))
            }
            ExpressionKind::ReadInput { line } => {
                let result = if *line {
                    read_line(self.input).map(|line| Value::Text(Rc::from(line)))
                } else {
                    read_character(self.input).map(Value::Character)
                };
                result_value(result)
            }
            ExpressionKind::Primitive {
                op: crate::ir::PrimitiveOp::ArrayRepeat,
                args,
            } => self.array_repeat(expression, &args[0], &args[1], locals)?,
            ExpressionKind::Primitive { op, args } => {
                let mut values = args
                    .iter()
                    .map(|argument| self.expression(argument, locals))
                    .collect::<Result<Vec<_>, _>>()?;
                primitives::evaluate(*op, args, &mut values, span)?
            }
            ExpressionKind::Storage { op, args } => {
                let operands = args
                    .iter()
                    .map(|argument| self.expression(argument, locals))
                    .collect::<Result<Vec<_>, _>>()?;
                storage::evaluate(*op, &operands)
            }
            ExpressionKind::ReleaseCells {
                value,
                locals: released,
            } => {
                let value = if let ExpressionKind::Local(local) = value.kind
                    && released.contains(&local)
                {
                    self.tick(value.span)?;
                    locals[local].take().expect("checked local is initialized")
                } else {
                    self.expression(value, locals)?
                };
                for &local in released {
                    locals[local] = None;
                }
                value
            }
            ExpressionKind::CellNew(value) => Value::Cell(
                Rc::new(RefCell::new(self.expression(value, locals)?)),
                false,
            ),
            ExpressionKind::CellGrant(cell) => match self.expression(cell, locals)? {
                Value::Cell(_, shared) | Value::CellMap(_, shared) => Value::Boolean(shared),
                _ => unreachable!("checked cell grant operand"),
            },
            ExpressionKind::CellArrayNew(elements) | ExpressionKind::CellRecordNew(elements) => {
                let depth = match &expression.ty {
                    Type::CellArray(element, _) => element.dynamic_shape_depth(),
                    _ => 0,
                };
                let mut cells = Vec::with_capacity(elements.len());
                for element in elements {
                    let value = self.expression(element, locals)?.with_grant(false);
                    if depth != 0
                        && let Some(first) = cells.first()
                    {
                        check_array_shape(first, &value, depth, element.span)?;
                    }
                    cells.push(value);
                }
                let storage = if cells.is_empty() && matches!(expression.ty, Type::CellArray(..)) {
                    empty_array_storage(&expression.ty)
                } else {
                    CellMapStorage::Entries(cells)
                };
                Value::CellMap(cell_map(storage), false)
            }
            ExpressionKind::CellRecordField { receiver, field } => {
                let Value::CellMap(record, _) = self.expression(receiver, locals)? else {
                    unreachable!("checked field receiver")
                };
                record.borrow()[*field].clone()
            }
            ExpressionKind::CheckArrayLength {
                array,
                axis,
                length,
            } => {
                let value = self.expression(array, locals)?;
                let Value::CellMap(map, _) = &value else {
                    unreachable!("checked array length operand")
                };
                let length = self.integer_expression(length, locals)? as usize;
                if dimensions(map.clone()).nth(*axis) != Some(length) {
                    return Err(RuntimeError::Failure {
                        kind: FailureKind::ArrayLength,
                        span,
                    }
                    .into());
                }
                value
            }
            ExpressionKind::UnwrapResult(result) => {
                let Value::CellMap(map, _) = self.expression(result, locals)? else {
                    unreachable!("checked Result receiver")
                };
                let entries = map.borrow();
                let Value::Cell(tag, _) = &entries[0] else {
                    unreachable!("checked Result discriminator")
                };
                if tag.borrow().integer() != 0 {
                    return Err(RuntimeError::Failure {
                        kind: FailureKind::UnwrapErr,
                        span,
                    }
                    .into());
                }
                entries[1].clone()
            }
            ExpressionKind::CellArraySlice {
                array,
                start,
                end,
                inclusive,
            } => {
                let Value::CellMap(array, _) = self.expression(array, locals)? else {
                    unreachable!("checked array slice operand")
                };
                let first = self.integer_expression(start, locals)? as usize;
                let last = self.integer_expression(end, locals)? as usize;
                let entries = array.borrow();
                let slice = if *inclusive {
                    (first <= last).then(|| entries.get(first..=last)).flatten()
                } else {
                    entries.get(first..last)
                }
                .ok_or(RuntimeError::Failure {
                    kind: FailureKind::Bounds,
                    span,
                })?;
                let storage = if slice.is_empty() {
                    CellMapStorage::EmptyArray {
                        inner_lengths: dimensions(array.clone())
                            .take(expression.ty.array_dimensions().count())
                            .skip(1)
                            .collect(),
                    }
                } else {
                    CellMapStorage::Entries(slice.to_vec())
                };
                Value::CellMap(cell_map(storage), false)
            }
            ExpressionKind::BlockValue { block, value } => {
                self.block_value(block, value, locals)?
            }
            ExpressionKind::IfValue {
                condition,
                then_block,
                then_value,
                else_block,
                else_value,
            } => {
                let (block, value) = if self.expression(condition, locals)?.boolean() {
                    (then_block, then_value)
                } else {
                    (else_block, else_value)
                };
                self.block_value(block, value, locals)?
            }
            ExpressionKind::Array(elements) => {
                let values = elements
                    .iter()
                    .map(|value| self.expression(value, locals))
                    .collect::<Result<_, _>>()?;
                Value::Array(Rc::new(RefCell::new(values)))
            }
            ExpressionKind::Construct(fields) => Value::Struct(
                fields
                    .iter()
                    .map(|value| self.expression(value, locals))
                    .collect::<Result<_, _>>()?,
            ),
            ExpressionKind::Field { base, field } => {
                let Value::Struct(mut fields) = self.expression(base, locals)? else {
                    unreachable!("checked struct operand")
                };
                fields.swap_remove(*field)
            }
            ExpressionKind::SharedSlice(local) | ExpressionKind::MutableSlice(local) => {
                let Some(Value::Array(values)) = &locals[*local] else {
                    unreachable!("checked array storage")
                };
                Value::Slice(Rc::clone(values))
            }
            ExpressionKind::Length(slice) => {
                let Value::Slice(values) = self.expression(slice, locals)? else {
                    unreachable!()
                };
                Value::Integer(values.borrow().len() as i128)
            }
            ExpressionKind::IndexChecked { slice, index }
            | ExpressionKind::IndexProven { slice, index } => {
                let Value::Slice(values) = self.expression(slice, locals)? else {
                    unreachable!()
                };
                let index = self.integer_expression(index, locals)?;
                let index = usize::try_from(index).map_err(|_| RuntimeError::Failure {
                    kind: FailureKind::Bounds,
                    span,
                })?;
                let element = values.borrow().get(index).cloned();
                element.ok_or(RuntimeError::Failure {
                    kind: FailureKind::Bounds,
                    span,
                })?
            }
            ExpressionKind::CheckedNegate(value) => match self.expression(value, locals)? {
                Value::Half(value) => Value::Half(-value),
                Value::F32(value) => Value::F32(-value),
                Value::F64(value) => Value::F64(-value),
                Value::F128(bits) => Value::F128(bits ^ i128::MIN),
                Value::Integer(value) => Value::Integer(checked(
                    value.checked_neg(),
                    expression.ty.scalar().unwrap(),
                    span,
                )?),
                _ => unreachable!("checked numeric operand"),
            },
            ExpressionKind::Not(value) => {
                Value::Boolean(!self.expression(value, locals)?.boolean())
            }
            ExpressionKind::IncrementProven(local) => {
                Value::Integer(locals[*local].as_ref().unwrap().integer() + 1)
            }
            ExpressionKind::CellMethodCall {
                callee,
                receiver,
                arguments,
                shared,
            } => {
                if let CellReceiver::Place { local, path } = receiver
                    && path.is_empty()
                    && let ReceiverCallee::Function(function) = callee
                    && self.program.functions[*function].transfers_buffer_receiver()
                {
                    let Some(Value::CellMap(original, grant)) = locals[*local].clone() else {
                        unreachable!("checked Buffer receiver")
                    };
                    let mut values = vec![Value::CellMap(original.clone(), *shared || grant)];
                    for argument in arguments {
                        values.push(self.expression(argument, locals)?);
                    }
                    // Arguments can rebind the receiver. Keep the old snapshot
                    // for conditional writeback when that actually happened.
                    let snapshot = if matches!(&locals[*local], Some(Value::CellMap(current, g)) if *g == grant && Rc::ptr_eq(current, &original))
                    {
                        locals[*local] = None;
                        drop(original);
                        None
                    } else {
                        Some(original)
                    };
                    let (result, receiver) = self.call_values(*function, values)?;
                    let Some(Value::CellMap(updated, _)) = receiver else {
                        unreachable!("checked Buffer writeback")
                    };
                    if snapshot.is_none_or(|old| !Rc::ptr_eq(&old, &updated)) {
                        locals[*local] = Some(Value::CellMap(updated, grant));
                    }
                    return Ok(result);
                }
                let (receiver, destination) = match receiver {
                    CellReceiver::Place { local, path } => {
                        let Some(Value::CellMap(root, granted)) = locals[*local].clone() else {
                            unreachable!("checked place receiver")
                        };
                        let (snapshot, selected) = if path.is_empty() {
                            (
                                PathSnapshot::default(),
                                Value::CellMap(root.clone(), granted),
                            )
                        } else {
                            let (selected, snapshot) =
                                self.project_path(&root, path, locals, true)?;
                            (snapshot, selected.with_grant(granted))
                        };
                        (selected, Some((*local, root, granted, snapshot)))
                    }
                    CellReceiver::Value(value) => (self.expression(value, locals)?, None),
                };
                let Value::CellMap(original, granted) = receiver else {
                    unreachable!("checked method receiver")
                };
                let write_shared = *shared || granted;
                let (result, updated) = match callee {
                    ReceiverCallee::Function(function) => {
                        let mut values = Vec::with_capacity(arguments.len() + 1);
                        values.push(Value::CellMap(original.clone(), write_shared));
                        for argument in arguments {
                            values.push(self.expression(argument, locals)?);
                        }
                        let (result, receiver) = self.call_values(*function, values)?;
                        let Some(Value::CellMap(updated, _)) = receiver else {
                            unreachable!("checked method result receiver")
                        };
                        (result, updated)
                    }
                    ReceiverCallee::Staged { binding, body } => {
                        locals[*binding] = Some(Value::CellMap(original.clone(), write_shared));
                        let result = self.expression(body, locals);
                        let updated = locals[*binding].take();
                        let result = result?;
                        let Some(Value::CellMap(updated, _)) = updated else {
                            unreachable!("checked staged receiver")
                        };
                        (result, updated)
                    }
                    ReceiverCallee::CBuffer {
                        symbol,
                        element,
                        writable,
                    } => {
                        let error = |message| RuntimeError::CBuffer { message, span };
                        let library = self.c_library.ok_or_else(|| {
                            error(format!(
                                "{symbol} requires a C library (pass --c-lib <path>)"
                            ))
                        })?;
                        let changes = library
                            .changes(&original, symbol, *element, *writable)
                            .map_err(error)?;
                        let mut updated = original.clone();
                        c_buffer::apply_changes(&mut updated, write_shared, changes);
                        (Value::Unit, updated)
                    }
                };
                if let Some((local, mut root, granted, snapshot)) = destination
                    && !Rc::ptr_eq(&original, &updated)
                {
                    locals[local] = None;
                    if snapshot.is_empty() {
                        locals[local] = Some(Value::CellMap(updated, granted));
                    } else {
                        *mutable_leaf(&mut root, snapshot.projections()) =
                            Value::CellMap(updated, false);
                        locals[local] = Some(Value::CellMap(root, granted));
                    }
                }
                result
            }
            ExpressionKind::Parallel { function, args } => {
                let mut inputs = Vec::with_capacity(args.len());
                for arg in args {
                    match self.expression(arg, locals)? {
                        Value::CellMap(map, _) => {
                            for item in map.borrow().iter() {
                                let Value::Cell(cell, _) = item else {
                                    unreachable!("checked i64 array")
                                };
                                inputs.push(cell.borrow().integer());
                            }
                        }
                        scalar => inputs.push(scalar.integer()),
                    }
                }
                self.parallel(*function, inputs, span)?
            }
            ExpressionKind::Call {
                function,
                arguments,
            } => {
                let values = arguments
                    .iter()
                    .map(|value| self.expression(value, locals))
                    .collect::<Result<_, _>>()?;
                self.call(*function, values)?
            }
            ExpressionKind::Variant { variant, values } => Value::Variant(
                *variant,
                values
                    .iter()
                    .map(|value| self.expression(value, locals))
                    .collect::<Result<_, _>>()?,
            ),
            ExpressionKind::Try(value, cleanups) => match self.expression(value, locals)? {
                Value::Variant(0, mut payload) => payload.pop().unwrap_or(Value::Unit),
                error => {
                    for &local in cleanups {
                        self.drop(local, locals)?;
                    }
                    return Err(RuntimeError::Propagate(Box::new(error)).into());
                }
            },
        })
    }

    /// Runs the destructor of `local` if its drop flag (an initialized slot) is set.
    fn drop(&mut self, local: usize, locals: &mut [Option<Value>]) -> Result<(), RuntimeError> {
        let destructor = self.program.functions[self.current].locals[local]
            .drop
            .expect("checked drop target has a destructor");
        if let Some(value) = locals[local].take() {
            self.call(destructor, vec![value])?;
        }
        Ok(())
    }
}

fn result_value(result: Result<Value, &'static str>) -> Value {
    let (tag, payload) = match result {
        Ok(value) => (0, value),
        Err(message) => (1, Value::Text(Rc::from(message))),
    };
    Value::CellMap(
        cell_map(CellMapStorage::Entries(vec![
            Value::Cell(Rc::new(RefCell::new(Value::Integer(tag))), false),
            Value::Cell(Rc::new(RefCell::new(payload)), false),
        ])),
        false,
    )
}

fn read_line(input: &mut dyn BufRead) -> Result<String, &'static str> {
    let mut bytes = Vec::new();
    let length = input
        .read_until(b'\n', &mut bytes)
        .map_err(|_| "input error")?;
    if length == 0 {
        return Err("end of input");
    }
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
    }
    String::from_utf8(bytes).map_err(|_| "invalid UTF-8")
}

fn peek_byte(input: &mut dyn BufRead) -> Result<Option<u8>, &'static str> {
    loop {
        match input.fill_buf() {
            Ok(bytes) => return Ok(bytes.first().copied()),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err("input error"),
        }
    }
}

fn read_character(input: &mut dyn BufRead) -> Result<char, &'static str> {
    let first = peek_byte(input)?.ok_or("end of input")?;
    input.consume(1);
    let width = match first {
        0..=0x7f => return Ok(char::from(first)),
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return Err("invalid UTF-8"),
    };
    let mut bytes = [0; 4];
    bytes[0] = first;
    for index in 1..width {
        bytes[index] = peek_byte(input)?.ok_or("invalid UTF-8")?;
        match std::str::from_utf8(&bytes[..=index]) {
            Ok(character) => {
                input.consume(1);
                return Ok(character.chars().next().expect("one UTF-8 character"));
            }
            Err(error) if error.error_len().is_none() => input.consume(1),
            Err(_) => return Err("invalid UTF-8"),
        }
    }
    unreachable!("a complete UTF-8 sequence was accepted or rejected")
}

fn cell_map_index(map: &CellMap, index: usize, span: Span) -> Result<Value, RuntimeError> {
    map.borrow()
        .get(index)
        .cloned()
        .ok_or(RuntimeError::Failure {
            kind: FailureKind::Bounds,
            span,
        })
}

fn mutable_leaf(
    mut map: &mut CellMap,
    snapshot: impl IntoIterator<Item = (usize, Rc<CellMapStorage>)>,
) -> &mut Value {
    let mut path = snapshot.into_iter().peekable();
    while let Some((index, saved)) = path.next() {
        if Rc::ptr_eq(&map.borrow(), &saved) {
            drop(saved);
        } else {
            // Restore the entries used to select this index. The aliased map
            // retains any shared replacement made during RHS evaluation.
            *map = Rc::new(RefCell::new(saved));
        }
        let storage = Rc::make_mut(map).get_mut();
        let CellMapStorage::Entries(entries) = Rc::make_mut(storage) else {
            unreachable!("checked write to empty array")
        };
        let selected = &mut entries[index];
        if path.peek().is_none() {
            return selected;
        }
        let Value::CellMap(nested, _) = selected else {
            unreachable!("checked intermediate projection")
        };
        map = nested;
    }
    unreachable!("checked update path is nonempty")
}

fn dimensions(root: CellMap) -> impl Iterator<Item = usize> {
    let mut current = Some(root);
    let mut inner_lengths = Box::<[usize]>::default().into_iter();
    std::iter::from_fn(move || {
        let Some(map) = current.take() else {
            return inner_lengths.next();
        };
        let storage = map.borrow();
        let length = storage.len();
        current = match &**storage {
            CellMapStorage::EmptyArray {
                inner_lengths: lengths,
            } => {
                inner_lengths = lengths.clone().into_iter();
                None
            }
            CellMapStorage::Entries(entries) => match entries.first() {
                Some(Value::CellMap(child, _)) => Some(child.clone()),
                _ => None,
            },
        };
        Some(length)
    })
}

fn rebind_shared_map(
    destination: &CellMap,
    source: &CellMap,
    ty: &Type,
    span: Span,
) -> Result<(), RuntimeError> {
    if Rc::ptr_eq(destination, source) {
        return Ok(());
    }

    if ty.contains_recursive_map() {
        let mut visited = HashSet::new();
        let mut pending = vec![source.clone()];
        while let Some(map) = pending.pop() {
            if Rc::ptr_eq(destination, &map) {
                return Err(RuntimeError::Failure {
                    kind: ty.shared_cycle_failure(),
                    span,
                });
            }
            if visited.insert(Rc::as_ptr(&map)) {
                pending.extend(map.borrow().iter().filter_map(|value| match value {
                    Value::CellMap(child, _) => Some(child.clone()),
                    _ => None,
                }));
            }
        }
    }

    let replacement = source.borrow().clone();
    destination.replace(replacement);
    Ok(())
}

// The operands are rectangular, so one branch determines their dimensions.
fn check_array_shape(
    left: &Value,
    right: &Value,
    depth: usize,
    span: Span,
) -> Result<(), RuntimeError> {
    let (Value::CellMap(a, _), Value::CellMap(b, _)) = (left, right) else {
        unreachable!("checked array shape operands")
    };
    if dimensions(a.clone())
        .take(depth)
        .ne(dimensions(b.clone()).take(depth))
    {
        return Err(RuntimeError::Failure {
            kind: FailureKind::ArrayLength,
            span,
        });
    }
    Ok(())
}

fn detach_path(
    map: &mut CellMap,
    snapshot: impl IntoIterator<Item = (usize, Rc<CellMapStorage>)>,
    result: Value,
) {
    let Value::Cell(cell, _) = mutable_leaf(map, snapshot) else {
        unreachable!("checked update path")
    };
    if Rc::strong_count(cell) == 1 {
        *cell.borrow_mut() = result;
    } else {
        *cell = Rc::new(RefCell::new(result));
    }
}

fn numeric_operation(
    operation: Binary,
    left: Value,
    right: Value,
    scalar: Scalar,
    span: Span,
) -> Result<Value, RuntimeError> {
    macro_rules! ieee_operation {
        ($left:expr, $right:expr) => {
            match operation {
                Binary::Add => $left + $right,
                Binary::Subtract => $left - $right,
                Binary::Multiply => $left * $right,
                Binary::Divide => $left / $right,
                _ => unreachable!("checked floating-point operation"),
            }
        };
    }
    Ok(match (left, right) {
        (Value::Half(left), Value::Half(right)) => Value::Half(crate::half::round(
            ieee_operation!(f64::from(left), f64::from(right)),
            scalar,
        )),
        (Value::F32(left), Value::F32(right)) => Value::F32(ieee_operation!(left, right)),
        (Value::F64(left), Value::F64(right)) => Value::F64(ieee_operation!(left, right)),
        (Value::F128(left), Value::F128(right)) => {
            Value::F128(crate::quad::binary(operation, left, right))
        }
        (Value::Integer(left), Value::Integer(right)) => {
            Value::Integer(arithmetic(operation, left, right, scalar, span)?)
        }
        _ => unreachable!("checked numeric operands"),
    })
}

fn arithmetic(
    operation: Binary,
    left: i128,
    right: i128,
    scalar: Scalar,
    span: Span,
) -> Result<i128, RuntimeError> {
    let result = match operation {
        Binary::Add => left.checked_add(right),
        Binary::Subtract => left.checked_sub(right),
        Binary::Multiply => left.checked_mul(right),
        Binary::BitOr => return Ok(left | right),
        Binary::BitXor => return Ok(left ^ right),
        Binary::BitAnd => return Ok(left & right),
        Binary::ShiftLeft | Binary::ShiftRight => {
            let bits = scalar.bits();
            if right < 0 || right >= i128::from(bits) {
                return Err(RuntimeError::Failure {
                    kind: FailureKind::ShiftCount,
                    span,
                });
            }
            let count = right as u32;
            if operation == Binary::ShiftRight {
                return Ok(left >> count);
            }
            let shifted = left.wrapping_shl(count);
            if bits == 128 {
                return Ok(shifted);
            }
            let modulus = 1i128 << bits;
            let low = shifted & (modulus - 1);
            return Ok(if scalar.signed() && low >= modulus / 2 {
                low - modulus
            } else {
                low
            });
        }
        Binary::Divide | Binary::Remainder => {
            if right == 0 {
                return Err(RuntimeError::Failure {
                    kind: FailureKind::DivisionByZero,
                    span,
                });
            }
            if scalar.signed() && left == scalar.bounds().0 && right == -1 {
                return Err(RuntimeError::Failure {
                    kind: FailureKind::Overflow,
                    span,
                });
            }
            if operation == Binary::Divide {
                left.checked_div(right)
            } else {
                left.checked_rem(right)
            }
        }
        _ => unreachable!(),
    };
    checked(result, scalar, span)
}

fn checked(value: Option<i128>, scalar: Scalar, span: Span) -> Result<i128, RuntimeError> {
    value
        .filter(|value| scalar.fits(*value))
        .ok_or(RuntimeError::Failure {
            kind: FailureKind::Overflow,
            span,
        })
}
