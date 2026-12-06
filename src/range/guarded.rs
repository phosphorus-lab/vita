//! Verified runtime dispatch into a specialized direct-call component.
use super::analysis::{CONTEXTS_PER_FUNCTION, Context, Interval, Prepared, type_bounds};
use super::{Certificate as Site, rewrite_function};
use crate::diagnostic::Span;
use crate::ir::{
    Binary, Block, Expression, ExpressionKind as Expr, Function, Local, Program, Scalar, Statement,
    Type,
};
use crate::scalar_abi::{call_graph, components};
use crate::specialize::map_block;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub const RULE: &str = "guarded-range/v1";

const MAX_VARIANTS: usize = 24;
const MAX_TRIALS_PER_ENTRY: usize = 48;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Bound {
    pub parameter: usize,
    pub low: i128,
    pub high: i128,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Certificate {
    pub entry: usize,
    pub bounds: Vec<Bound>,
    pub component: Vec<usize>,
    pub first_variant: usize,
    pub dispatch: usize,
    pub checks: Vec<Site>,
}

impl Certificate {
    pub fn generated_functions(&self) -> impl Iterator<Item = (usize, usize, &'static str)> + '_ {
        self.component
            .iter()
            .enumerate()
            .map(|(offset, &source)| (source, self.first_variant + offset, "range-fast/v1"))
            .chain(std::iter::once((
                self.entry,
                self.dispatch,
                "range-dispatch/v1",
            )))
    }
}

impl fmt::Display for Certificate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{RULE} entry={} component={:?}",
            self.entry, self.component
        )?;
        for bound in &self.bounds {
            write!(f, " arg{}=[{}, {}]", bound.parameter, bound.low, bound.high)?;
        }
        write!(
            f,
            " checks={} dispatch={}",
            self.checks.len(),
            self.dispatch
        )
    }
}

struct Group {
    members: Vec<usize>,
    entries: Vec<usize>,
    checks: usize,
}

pub fn optimize(program: &Program, units: &[usize]) -> (Program, Vec<Certificate>) {
    let groups = groups(program, units);
    if groups.is_empty() {
        return (program.clone(), Vec::new());
    }
    let analysis = Prepared::new(program);
    let mut next = program.functions.len();
    let mut proofs = Vec::new();
    for group in &groups {
        if next - program.functions.len() + group.members.len() + 1 > MAX_VARIANTS {
            continue;
        }
        let mut best: Option<Certificate> = None;
        for &entry in &group.entries {
            let source = &program.functions[entry];
            let full = type_bounds(source);
            for bounds in candidates(source, &full) {
                let context = context_from_bounds(&full, &bounds).expect("candidate bounds fit");
                let checks = prove_sites(&analysis, units, group, entry, context);
                if checks.is_empty()
                    || best
                        .as_ref()
                        .is_some_and(|best| best.checks.len() >= checks.len())
                {
                    continue;
                }
                best = Some(Certificate {
                    entry,
                    bounds,
                    component: group.members.clone(),
                    first_variant: next,
                    dispatch: next + group.members.len(),
                    checks,
                });
                if best
                    .as_ref()
                    .is_some_and(|best| best.checks.len() == group.checks)
                {
                    break;
                }
            }
            if best
                .as_ref()
                .is_some_and(|best| best.checks.len() == group.checks)
            {
                break;
            }
        }
        if let Some(proof) = best {
            next = proof.dispatch + 1;
            proofs.push(proof);
        }
    }

    match replay(program, units, &groups, &analysis, &proofs) {
        Some(optimized) => (optimized, proofs),
        None => (program.clone(), Vec::new()),
    }
}

/// Rebuild the dispatch, prove each selected operation from its guarded entry,
/// and reject changes to call targets, evaluation order or the fallback body.
pub fn verify(
    original: &Program,
    candidate: &Program,
    units: &[usize],
    certificates: &[Certificate],
) -> bool {
    if !units.is_empty() && units.len() != original.functions.len() {
        return false;
    }
    if certificates.is_empty() {
        return original == candidate;
    }
    let groups = groups(original, units);
    let analysis = Prepared::new(original);
    replay(original, units, &groups, &analysis, certificates).as_ref() == Some(candidate)
}

fn same_unit(units: &[usize], left: usize, right: usize) -> bool {
    units.is_empty() || units[left] == units[right]
}

fn by_value(ty: &Type) -> bool {
    matches!(ty, Type::Scalar(scalar) if !scalar.managed_bytes()) || *ty == Type::Unit
}

fn groups(program: &Program, units: &[usize]) -> Vec<Group> {
    assert!(units.is_empty() || units.len() == program.functions.len());
    let mut bodies = program.functions.clone();
    let mut graph = call_graph(&mut bodies, 0);
    let mut callers = vec![Vec::new(); graph.len()];
    for (caller, targets) in graph.iter_mut().enumerate() {
        targets.retain(|&target| same_unit(units, caller, target));
        for &target in targets.iter() {
            callers[target].push(caller);
        }
    }

    let mut groups = Vec::new();
    for members in components::callee_first(&graph) {
        if members.len() == 1 && !graph[members[0]].contains(&members[0]) {
            continue;
        }
        if members.len() >= MAX_VARIANTS
            || members.iter().any(|&id| {
                let f = &program.functions[id];
                id == program.entry
                    || f.receiver
                    || !by_value(&f.result)
                    || f.parameters
                        .iter()
                        .any(|&p| !by_value(&f.locals[p].ty) || f.locals[p].drop.is_some())
            })
        {
            continue;
        }
        let entries: Vec<_> = members
            .iter()
            .copied()
            .filter(|&entry| {
                callers[entry]
                    .iter()
                    .any(|caller| members.binary_search(caller).is_err())
                    && type_bounds(&program.functions[entry])
                        .iter()
                        .any(Option::is_some)
            })
            .collect();
        if entries.is_empty() {
            continue;
        }
        let mut checks = 0;
        for &member in &members {
            map_block(&mut bodies[member].body, &mut |expression| {
                if matches!(
                    expression.kind,
                    Expr::CheckedBinary {
                        operation: Binary::Add | Binary::Subtract | Binary::Multiply,
                        ..
                    }
                ) && Interval::for_type(&expression.ty).is_some()
                {
                    checks += 1;
                }
            });
        }
        if checks > 0 {
            groups.push(Group {
                members,
                entries,
                checks,
            });
        }
    }
    groups
}

fn prove_sites(
    analysis: &Prepared,
    units: &[usize],
    group: &Group,
    entry: usize,
    context: Context,
) -> Vec<Site> {
    analysis
        .prove_from(units, [(entry, context)])
        .into_iter()
        .filter(|site| group.members.binary_search(&site.function).is_ok())
        .collect()
}

fn context_from_bounds(full: &Context, bounds: &[Bound]) -> Option<Context> {
    if bounds.is_empty()
        || !bounds
            .windows(2)
            .all(|pair| pair[0].parameter < pair[1].parameter)
    {
        return None;
    }
    let mut context = full.clone();
    for bound in bounds {
        let slot = context.get_mut(bound.parameter)?;
        let original = (*slot)?;
        let interval = Interval {
            low: bound.low,
            high: bound.high,
        };
        if original == interval || original.intersect(interval) != Some(interval) {
            return None;
        }
        *slot = Some(interval);
    }
    Some(context)
}

/// Probe windows around comparisons already in the entry body and around zero.
/// These are search hints only. A candidate still has to be proved through
/// every relevant recursive call before it becomes a runtime guard.
fn candidates(source: &Function, full: &Context) -> Vec<Vec<Bound>> {
    let pivots = comparison_pivots(source);
    let mut candidates = Vec::new();
    let mut seen = BTreeSet::new();
    let radii = std::iter::successors(Some(CONTEXTS_PER_FUNCTION as i128 / 2 - 1), |&radius| {
        (radius > 1).then_some(radius / 2)
    });
    for radius in radii {
        for anchors in [&pivots[..], &[]] {
            for (unbounded_low, unbounded_high, low_delta, high_delta) in [
                (true, false, 0, radius),
                (false, true, -radius, 0),
                (false, false, -radius, radius),
                (false, false, 0, radius),
                (false, false, -radius, 0),
            ] {
                let joint: Vec<_> = full
                    .iter()
                    .enumerate()
                    .filter_map(|(parameter, limit)| {
                        let limit = (*limit)?;
                        let anchor = anchors.get(parameter).copied().unwrap_or(0);
                        let window = Interval {
                            low: if unbounded_low {
                                i128::MIN
                            } else {
                                anchor.saturating_add(low_delta)
                            },
                            high: if unbounded_high {
                                i128::MAX
                            } else {
                                anchor.saturating_add(high_delta)
                            },
                        };
                        let interval = limit.intersect(window)?;
                        (interval != limit).then_some(Bound {
                            parameter,
                            low: interval.low,
                            high: interval.high,
                        })
                    })
                    .collect();

                let choices = (joint.len() > 1)
                    .then(|| joint.clone())
                    .into_iter()
                    .chain(joint.into_iter().map(|bound| vec![bound]));
                for bounds in choices {
                    if seen.insert(bounds.clone()) {
                        candidates.push(bounds);
                        if candidates.len() == MAX_TRIALS_PER_ENTRY {
                            return candidates;
                        }
                    }
                }
            }
        }
    }
    candidates
}

fn comparison_pivots(source: &Function) -> Vec<i128> {
    let mut pivots = vec![None; source.parameters.len()];
    map_block(&mut source.body.clone(), &mut |expression| {
        if let Expr::Compare { left, right, .. } = &expression.kind {
            let (local, literal) = match (&left.kind, &right.kind) {
                (Expr::Local(local), Expr::Integer(literal))
                | (Expr::Integer(literal), Expr::Local(local)) => (local, literal),
                _ => return,
            };
            if let Some(ordinal) = source
                .parameters
                .iter()
                .position(|parameter| parameter == local)
            {
                pivots[ordinal].get_or_insert(*literal);
            }
        }
    });
    pivots.into_iter().map(|pivot| pivot.unwrap_or(0)).collect()
}

fn replay(
    original: &Program,
    units: &[usize],
    groups: &[Group],
    analysis: &Prepared,
    certificates: &[Certificate],
) -> Option<Program> {
    let mut output = original.clone();
    let mut dispatches = BTreeMap::new();
    let mut selected_groups = BTreeSet::new();
    for proof in certificates {
        let group = groups
            .iter()
            .find(|group| group.members == proof.component)?;
        if !group.entries.contains(&proof.entry)
            || !selected_groups.insert(group.members[0])
            || proof.first_variant != output.functions.len()
            || proof.dispatch != proof.first_variant + group.members.len()
            || proof.dispatch - original.functions.len() >= MAX_VARIANTS
        {
            return None;
        }

        let source = &original.functions[proof.entry];
        let context = context_from_bounds(&type_bounds(source), &proof.bounds)?;
        let checked = prove_sites(analysis, units, group, proof.entry, context);
        if checked.is_empty() || checked != proof.checks {
            return None;
        }
        let checked = checked.into_iter().collect::<BTreeSet<_>>();

        let variants: BTreeMap<_, _> = group
            .members
            .iter()
            .copied()
            .zip(proof.first_variant..proof.dispatch)
            .collect();
        for &member in &group.members {
            let mut body = original.functions[member].clone();
            body.name.push_str("#range-fast");
            rewrite_function(&mut body, member, &checked);
            map_block(&mut body.body, &mut |expression| {
                if let Expr::Call { function, .. } = &mut expression.kind
                    && let Some(&variant) = variants.get(function)
                {
                    *function = variant;
                }
            });
            output.functions.push(body);
        }
        output
            .functions
            .push(dispatch(source, proof, variants[&proof.entry]));
        dispatches.insert(proof.entry, (proof.dispatch, group.members.as_slice()));
    }

    for (caller, function) in output.functions[..original.functions.len()]
        .iter_mut()
        .enumerate()
    {
        map_block(&mut function.body, &mut |expression| {
            if let Expr::Call { function, .. } = &mut expression.kind
                && let Some(&(dispatch, members)) = dispatches.get(function)
                && members.binary_search(&caller).is_err()
                && same_unit(units, caller, *function)
            {
                *function = dispatch;
            }
        });
    }
    Some(output)
}

fn dispatch(source: &Function, proof: &Certificate, fast: usize) -> Function {
    let locals: Vec<_> = source
        .parameters
        .iter()
        .map(|&local| Local {
            name: source.locals[local].name.clone(),
            ty: source.locals[local].ty.clone(),
            mutable: false,
            drop: None,
        })
        .collect();
    let expression = |ty, kind| Expression {
        ty,
        kind,
        span: Span::default(),
    };
    let local = |ordinal: usize| expression(locals[ordinal].ty.clone(), Expr::Local(ordinal));
    let compare = |param, operation, value| {
        let left = local(param);
        let right = expression(left.ty.clone(), Expr::Integer(value));
        expression(
            Type::Scalar(Scalar::Bool),
            Expr::Compare {
                operation,
                left: Box::new(left),
                right: Box::new(right),
            },
        )
    };

    let condition = proof
        .bounds
        .iter()
        .flat_map(|bound| {
            let full = Interval::for_type(&locals[bound.parameter].ty).expect("integer guard");
            [
                (bound.low != full.low)
                    .then(|| compare(bound.parameter, Binary::GreaterEqual, bound.low)),
                (bound.high != full.high)
                    .then(|| compare(bound.parameter, Binary::LessEqual, bound.high)),
            ]
            .into_iter()
            .flatten()
        })
        .reduce(|left, right| {
            expression(
                Type::Scalar(Scalar::Bool),
                Expr::Logical {
                    operation: Binary::And,
                    left: Box::new(left),
                    right: Box::new(right),
                },
            )
        })
        .expect("a guarded entry narrows at least one parameter");

    let call = |function| Block {
        statements: vec![Statement::Return(expression(
            source.result.clone(),
            Expr::Call {
                function,
                arguments: (0..locals.len()).map(local).collect(),
            },
        ))],
        locals: Vec::new(),
        returns: true,
    };
    let body = Block {
        statements: vec![Statement::If {
            condition,
            then_block: call(fast),
            else_block: call(proof.entry),
        }],
        locals: Vec::new(),
        returns: true,
    };
    Function {
        name: format!("{}#range-dispatch", source.name),
        parameters: (0..locals.len()).collect(),
        receiver: false,
        result: source.result.clone(),
        locals,
        body,
    }
}
