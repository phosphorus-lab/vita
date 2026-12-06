//! Replayable integer range proofs on native Checked IR.
mod analysis;
pub mod guarded;

use crate::ir::{ExpressionKind, Function, Program};
use crate::specialize::map_block;
use std::collections::BTreeSet;
use std::fmt;

pub const RULE: &str = "integer-range/v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Certificate {
    pub function: usize,
    /// Postorder ordinal of the expression in this Checked IR function.
    pub site: usize,
}

impl fmt::Display for Certificate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{RULE} function={} site={}",
            self.function, self.site
        )
    }
}

/// Whole executables enter through `program.entry`. A standalone library
/// admits arbitrary arguments at every entry. Calls crossing native units
/// always use the declared type bounds for arguments and return values.
pub fn optimize(program: &Program, units: &[usize], library: bool) -> (Program, Vec<Certificate>) {
    let certificates: Vec<_> = analysis::prove(program, units, library)
        .into_iter()
        .collect();
    // The rewriter only receives sites whose reachability and arithmetic
    // obligations can be replayed against the original Checked IR.
    match replay(program, &certificates, units, library) {
        Some(candidate) => (candidate, certificates),
        None => (program.clone(), Vec::new()),
    }
}

/// Reject forged sites, weaker entry assumptions and changes outside the
/// prescribed rewrite. The certificate supplies no trusted range facts.
pub fn verify(
    program: &Program,
    candidate: &Program,
    certificates: &[Certificate],
    units: &[usize],
    library: bool,
) -> bool {
    replay(program, certificates, units, library).as_ref() == Some(candidate)
}

fn replay(
    program: &Program,
    certificates: &[Certificate],
    units: &[usize],
    library: bool,
) -> Option<Program> {
    if !units.is_empty() && units.len() != program.functions.len() {
        return None;
    }
    if certificates.is_empty() {
        return Some(program.clone());
    }
    let permitted = analysis::prove(program, units, library);
    let selected: BTreeSet<_> = certificates.iter().copied().collect();
    if selected.len() != certificates.len() || !selected.is_subset(&permitted) {
        return None;
    }
    let mut candidate = program.clone();
    for (function, body) in candidate.functions.iter_mut().enumerate() {
        rewrite_function(body, function, &selected);
    }
    Some(candidate)
}

fn rewrite_function(body: &mut Function, function: usize, selected: &BTreeSet<Certificate>) {
    let mut site = 0;
    map_block(&mut body.body, &mut |expression| {
        if selected.contains(&Certificate { function, site }) {
            let kind = std::mem::replace(&mut expression.kind, ExpressionKind::Unit);
            let ExpressionKind::CheckedBinary {
                operation,
                left,
                right,
            } = kind
            else {
                unreachable!("a range certificate only selects checked arithmetic");
            };
            expression.kind = ExpressionKind::BinaryProven {
                operation,
                left,
                right,
            };
        }
        site += 1;
    });
}
