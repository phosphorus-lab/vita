//! Verified by-value entry points for functions whose scalar cells do not escape.
//!
//! The managed functions remain available for calls that observe cell identity
//! or convey shared-write authority. A raw entry point accepts scalar values
//! and can return a value directly to a scalar consumer, or provide the value
//! for a fresh cell when every original return is known to allocate one.
mod calls;
pub(crate) use vita_core::call_components as components;
mod recurrence;

use crate::ir::{ExpressionKind, Function, Program};
use std::fmt;

pub const RULE: &str = "scalar-abi/v1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Certificate {
    pub source: usize,
    pub variant: usize,
    pub component: Vec<usize>,
    pub erased_receiver: bool,
    pub scalar_parameters: Vec<bool>,
    pub scalar_result: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub variant: usize,
    pub erased_receiver: bool,
    pub scalar_parameters: Vec<bool>,
    pub scalar_result: bool,
}

impl fmt::Display for Certificate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{RULE} source={} variant={} component={:?} parameters={:?} result={}",
            self.source, self.variant, self.component, self.scalar_parameters, self.scalar_result,
        )?;
        if self.erased_receiver {
            formatter.write_str(" receiver=elided")?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rejected;

pub fn optimize(program: &Program) -> (Program, Vec<Certificate>) {
    optimize_with_filter(program, |_| true)
}

pub fn optimize_with_filter(
    program: &Program,
    allowed: impl Fn(usize) -> bool,
) -> (Program, Vec<Certificate>) {
    optimize_in_units(program, allowed, &[])
}

/// Keep source-level managed calls across independently linkable units.
/// Supply one unit ID per original function, or an empty slice for a single unit.
pub fn optimize_in_units(
    program: &Program,
    allowed: impl Fn(usize) -> bool,
    units: &[usize],
) -> (Program, Vec<Certificate>) {
    assert!(valid_units(program, units));
    let mut functions = program.functions.clone();
    let mut graph = call_graph(&mut functions, 0);
    for (caller, targets) in graph.iter_mut().enumerate() {
        targets.retain(|&callee| same_unit(units, caller, callee));
    }
    let components = components::callee_first(&graph);
    let mut targets = vec![None; program.functions.len()];
    for component in components {
        for &id in &component {
            if id != program.entry && allowed(id) {
                targets[id] = crate::scalar_locals::abi_candidate(&program.functions[id], 0);
            }
        }
        // Recursive candidates can prove a call using each other's tentative
        // signatures. Each pass can only restore managed inputs or results.
        loop {
            let previous = targets.clone();
            for &id in &component {
                if let Some(requested) = &previous[id] {
                    let available = for_caller(&previous, units, id);
                    targets[id] = crate::scalar_locals::rewrite_abi(
                        &program.functions[id],
                        requested,
                        &available,
                    )
                    .map(|(_, _, target)| target);
                }
            }
            if targets == previous {
                break;
            }
        }
    }
    for (ordinal, target) in targets.iter_mut().flatten().enumerate() {
        target.variant = program.functions.len() + ordinal;
    }
    replay(program, &targets, units).expect("fixed-point ABI plans satisfy replay")
}

/// Replay each candidate body and call conversion against the input IR. The
/// certificate selects the candidates but supplies no aliasing facts or edges.
pub fn verify(
    original: &Program,
    optimized: &Program,
    certificates: &[Certificate],
) -> Result<(), Rejected> {
    verify_in_units(original, optimized, certificates, &[])
}

pub fn verify_in_units(
    original: &Program,
    optimized: &Program,
    certificates: &[Certificate],
    units: &[usize],
) -> Result<(), Rejected> {
    if !certificates
        .windows(2)
        .all(|pair| pair[0].source < pair[1].source)
    {
        return Err(Rejected);
    }
    let mut targets = vec![None; original.functions.len()];
    for (ordinal, certificate) in certificates.iter().enumerate() {
        if certificate.source == original.entry
            || certificate.variant != original.functions.len() + ordinal
        {
            return Err(Rejected);
        }
        *targets.get_mut(certificate.source).ok_or(Rejected)? = Some(Target {
            variant: certificate.variant,
            erased_receiver: certificate.erased_receiver,
            scalar_parameters: certificate.scalar_parameters.clone(),
            scalar_result: certificate.scalar_result,
        });
    }
    let (expected, expected_certificates) = replay(original, &targets, units)?;
    if expected_certificates != certificates || &expected != optimized {
        return Err(Rejected);
    }
    Ok(())
}

fn valid_units(program: &Program, units: &[usize]) -> bool {
    units.is_empty() || units.len() == program.functions.len()
}

fn same_unit(units: &[usize], caller: usize, target: usize) -> bool {
    units.is_empty() || units[caller] == units[target]
}

fn for_caller(targets: &[Option<Target>], units: &[usize], caller: usize) -> Vec<Option<Target>> {
    targets
        .iter()
        .enumerate()
        .map(|(id, target)| {
            if same_unit(units, caller, id) {
                target.clone()
            } else {
                None
            }
        })
        .collect()
}

fn replay(
    program: &Program,
    targets: &[Option<Target>],
    units: &[usize],
) -> Result<(Program, Vec<Certificate>), Rejected> {
    if !valid_units(program, units) {
        return Err(Rejected);
    }
    let sources: Vec<_> = targets
        .iter()
        .enumerate()
        .filter_map(|(id, target)| target.as_ref().map(|_| id))
        .collect();
    let mut optimized = program.clone();
    let mut fresh_results = vec![false; program.functions.len()];
    for &source in &sources {
        let expected = targets[source].as_ref().ok_or(Rejected)?;
        let available = for_caller(targets, units, source);
        let (mut function, fresh, proved) =
            crate::scalar_locals::rewrite_abi(&program.functions[source], expected, &available)
                .ok_or(Rejected)?;
        if &proved != expected {
            return Err(Rejected);
        }
        fresh_results[source] = fresh;
        function.name.push_str("#scalar-abi");
        optimized.functions.push(function);
    }
    for (id, function) in optimized.functions.iter_mut().enumerate() {
        let source = if id < program.functions.len() {
            id
        } else {
            sources[id - program.functions.len()]
        };
        let available = for_caller(targets, units, source);
        calls::rewrite(function, &available, &fresh_results);
        recurrence::rewrite(function, &available, &fresh_results);
    }
    let graph = call_graph(
        &mut optimized.functions[program.functions.len()..],
        program.functions.len(),
    );
    let components = components::callee_first(&graph);
    let mut membership = vec![0; graph.len()];
    for (id, members) in components.iter().enumerate() {
        for &node in members {
            membership[node] = id;
        }
    }
    let certificates = sources
        .iter()
        .enumerate()
        .map(|(ordinal, &source)| Certificate {
            source,
            variant: targets[source].as_ref().unwrap().variant,
            erased_receiver: targets[source].as_ref().unwrap().erased_receiver,
            scalar_parameters: targets[source].as_ref().unwrap().scalar_parameters.clone(),
            scalar_result: targets[source].as_ref().unwrap().scalar_result,
            component: components[membership[ordinal]]
                .iter()
                .map(|&member| sources[member])
                .collect(),
        })
        .collect();
    Ok((optimized, certificates))
}

pub(crate) fn call_graph(functions: &mut [Function], offset: usize) -> Vec<Vec<usize>> {
    let end = offset + functions.len();
    functions
        .iter_mut()
        .map(|function| {
            let mut edges = Vec::new();
            crate::specialize::map_block(&mut function.body, &mut |expression| {
                if let ExpressionKind::Call { function, .. } = expression.kind
                    && (offset..end).contains(&function)
                {
                    edges.push(function - offset);
                }
            });
            edges.sort_unstable();
            edges.dedup();
            edges
        })
        .collect()
}
