//! Milestone 3: optional observations stored as an untrusted, versioned profile.
//!
//! A profile is produced by the analysis runtime (`interpreter::observe`) and is only
//! ever a source of candidates. It is bound to the exact Checked IR by a fingerprint;
//! any mismatch, corruption or oversize input is rejected with a diagnostic and the
//! build falls back to the baseline. Nothing in a profile is treated as proven.

use crate::interpreter::{DISTINCT_LIMIT, Trace};
use crate::ir::{Program, Type};
use std::collections::BTreeMap;
use std::fmt::Write;

pub const HEADER: &str = "vita-profile 1";
pub const SIZE_LIMIT: usize = 1 << 20;
pub const LINE_LIMIT: usize = 10_000;

/// Observed scalar arguments, marked as observed (never proven).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profile {
    pub fingerprint: u64,
    /// `(function, parameter)` → total observed calls.
    pub calls: BTreeMap<(usize, usize), u64>,
    /// `(function, parameter)` → value → count.
    pub values: BTreeMap<(usize, usize), BTreeMap<i128, u64>>,
    /// `(function, line, column)` → (entries, iterations, failures).
    pub loops: BTreeMap<(usize, usize, usize), (u64, u64, u64)>,
}

/// FNV-1a over the canonical debug rendering of the Checked IR.
pub fn fingerprint(program: &Program) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in format!("{program:?}").bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

impl Profile {
    pub fn from_trace(program: &Program, trace: &Trace) -> Self {
        Self {
            fingerprint: fingerprint(program),
            calls: trace.calls.clone(),
            values: trace.arguments.clone(),
            loops: trace
                .loops
                .iter()
                .map(|((function, span), observation)| {
                    (
                        (*function, span.line, span.column),
                        (
                            observation.entries,
                            observation.iterations,
                            observation.failures,
                        ),
                    )
                })
                .collect(),
        }
    }

    pub fn render(&self) -> String {
        let mut output = format!("{HEADER}\nfingerprint {:016x}\n", self.fingerprint);
        for ((function, ordinal), total) in &self.calls {
            writeln!(output, "observed-calls {function} {ordinal} {total}").unwrap();
        }
        for ((function, ordinal), values) in &self.values {
            for (value, count) in values {
                writeln!(
                    output,
                    "observed-value {function} {ordinal} {value} {count}"
                )
                .unwrap();
            }
        }
        for ((function, line, column), (entries, iterations, failures)) in &self.loops {
            writeln!(
                output,
                "observed-loop {function} {line} {column} {entries} {iterations} {failures}"
            )
            .unwrap();
        }
        output
    }

    /// Parses and validates an untrusted profile against the current program.
    pub fn parse(text: &str, program: &Program) -> Result<Self, String> {
        if text.len() > SIZE_LIMIT {
            return Err("profile exceeds the size limit".into());
        }
        let mut lines = text.lines();
        if lines.next() != Some(HEADER) {
            return Err(format!("unsupported profile format; expected `{HEADER}`"));
        }
        let fingerprint = lines
            .next()
            .and_then(|line| line.strip_prefix("fingerprint "))
            .and_then(|hex| u64::from_str_radix(hex, 16).ok())
            .ok_or("missing or malformed fingerprint")?;
        if fingerprint != self::fingerprint(program) {
            return Err("profile was recorded for different Checked IR (stale profile)".into());
        }
        let mut profile = Self {
            fingerprint,
            ..Self::default()
        };
        for (number, line) in lines.enumerate() {
            if number >= LINE_LIMIT {
                return Err("profile exceeds the record limit".into());
            }
            let fields: Vec<&str> = line.split_whitespace().collect();
            let bad = || format!("malformed profile record on line {}", number + 3);
            let unsigned = |text: &str| text.parse::<u64>().map_err(|_| bad());
            let parameter = |function: &str, ordinal: &str| -> Result<(usize, usize), String> {
                let function = function.parse::<usize>().map_err(|_| bad())?;
                let ordinal = ordinal.parse::<usize>().map_err(|_| bad())?;
                let local = program
                    .functions
                    .get(function)
                    .and_then(|function| function.parameters.get(ordinal))
                    .ok_or_else(|| format!("unknown profile site on line {}", number + 3))?;
                if !matches!(
                    program.functions[function].locals[*local].ty,
                    Type::Scalar(_)
                ) {
                    return Err(format!("non-scalar profile site on line {}", number + 3));
                }
                Ok((function, ordinal))
            };
            match fields.as_slice() {
                ["observed-calls", function, ordinal, total] => {
                    let key = parameter(function, ordinal)?;
                    profile.calls.insert(key, unsigned(total)?);
                }
                ["observed-value", function, ordinal, value, count] => {
                    let key = parameter(function, ordinal)?;
                    let value = value.parse::<i128>().map_err(|_| bad())?;
                    let values = profile.values.entry(key).or_default();
                    if values.len() >= DISTINCT_LIMIT {
                        return Err("too many distinct values for one site".into());
                    }
                    values.insert(value, unsigned(count)?);
                }
                [
                    "observed-loop",
                    function,
                    line,
                    column,
                    entries,
                    iterations,
                    failures,
                ] => {
                    let function = function.parse::<usize>().map_err(|_| bad())?;
                    if function >= program.functions.len() {
                        return Err(format!("unknown profile site on line {}", number + 3));
                    }
                    profile.loops.insert(
                        (
                            function,
                            line.parse().map_err(|_| bad())?,
                            column.parse().map_err(|_| bad())?,
                        ),
                        (
                            unsigned(entries)?,
                            unsigned(iterations)?,
                            unsigned(failures)?,
                        ),
                    );
                }
                [] => {}
                _ => return Err(bad()),
            }
        }
        Ok(profile)
    }
}
