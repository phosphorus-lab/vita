use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

const RUNTIME: &str = include_str!("host.ll");
static FRAGMENTS: OnceLock<Vec<Fragment>> = OnceLock::new();

struct Fragment {
    symbol: &'static str,
    ir: &'static str,
}

fn fragments() -> &'static [Fragment] {
    FRAGMENTS.get_or_init(|| {
        let mut remaining = RUNTIME;
        let mut entries = Vec::new();
        while let Some((line, next)) = remaining.split_once('\n') {
            if line.starts_with("define ") {
                let (body, next) = remaining
                    .split_once("\n}\n")
                    .expect("embedded host IR function has a closing brace");
                let ir = &remaining[..body.len() + "\n}\n".len()];
                entries.push(Fragment {
                    symbol: symbols(line).next().unwrap(),
                    ir,
                });
                remaining = next;
            } else {
                if line.starts_with('@') || line.starts_with("declare ") {
                    entries.push(Fragment {
                        symbol: symbols(line).next().unwrap(),
                        ir: &remaining[..line.len() + 1],
                    });
                }
                remaining = next;
            }
        }
        entries
    })
}

fn symbols(ir: &str) -> impl Iterator<Item = &str> {
    ir.split('@').skip(1).map(|reference| {
        reference
            .split(|ch: char| !ch.is_ascii_alphanumeric() && !matches!(ch, '_' | '.' | '-' | '$'))
            .next()
            .unwrap()
    })
}

pub(super) fn provides(symbol: &str) -> bool {
    symbol.starts_with(vita_core::ir::HOST_TEXT_PREFIX)
        && fragments()
            .iter()
            .any(|entry| entry.ir.starts_with("define ") && entry.symbol == symbol)
}

pub(super) fn uses_arguments(symbols: &[String]) -> bool {
    symbols
        .iter()
        .any(|symbol| matches!(symbol.as_str(), "__vita_std_argc" | "__vita_std_arg"))
}

// Host callbacks may run in separate planet objects while operating on one process.
const SHARED_GLOBALS: [(&str, &str, &str); 6] = [
    ("__vita_sync_registry", "ptr", "null"),
    ("__vita_net_sockets", "ptr", "null"),
    ("__vita_host_argc", "i32", "0"),
    ("__vita_host_argv", "ptr", "null"),
    ("__vita_host_retained", "ptr", "null"),
    ("__vita_std_lock_directory.locked", "i1", "false"),
];

pub(super) fn emit(
    output: &mut String,
    callbacks: &[String],
    threads: bool,
    split_entry: Option<bool>,
) {
    if split_entry == Some(true) {
        for (symbol, ty, initial) in SHARED_GLOBALS {
            let tls = if matches!(symbol, "__vita_host_retained" | "__vita_sync_registry") {
                "thread_local "
            } else {
                ""
            };
            output.push_str(&format!("@{symbol} = hidden {tls}global {ty} {initial}\n"));
        }
    }
    let mut needed: Vec<&str> = callbacks
        .iter()
        .map(String::as_str)
        .filter(|symbol| provides(symbol))
        .collect();
    if threads {
        needed.push("__vita_parallel_pair");
    }
    if needed.is_empty() {
        return;
    }
    needed.push("__vita_host_release");
    if uses_arguments(callbacks) {
        needed.extend(["__vita_host_argc", "__vita_host_argv"]);
    }

    let fragments = fragments();
    let definitions: HashMap<_, _> = fragments
        .iter()
        .map(|entry| (entry.symbol, entry.ir))
        .collect();
    let mut reachable = HashSet::new();
    while let Some(symbol) = needed.pop() {
        if reachable.insert(symbol)
            && let Some(ir) = definitions.get(symbol)
        {
            needed.extend(symbols(ir).skip(1));
        }
    }

    // Other runtime fragments may already declare some of the same libc functions.
    let declarations: HashSet<_> = output
        .lines()
        .filter(|line| line.starts_with("declare "))
        .filter_map(|line| symbols(line).next().map(str::to_owned))
        .collect();
    for line in RUNTIME.lines().filter(|line| line.starts_with('%')) {
        output.push_str(line);
        output.push('\n');
    }
    for entry in fragments {
        if reachable.contains(entry.symbol)
            && !(entry.ir.starts_with("declare ") && declarations.contains(entry.symbol))
        {
            if let Some(has_entry) = split_entry
                && let Some((_, ty, _)) = SHARED_GLOBALS
                    .iter()
                    .find(|(name, _, _)| *name == entry.symbol)
            {
                if !has_entry {
                    let tls = if matches!(
                        entry.symbol,
                        "__vita_host_retained" | "__vita_sync_registry"
                    ) {
                        "thread_local "
                    } else {
                        ""
                    };
                    output.push_str(&format!(
                        "@{} = external hidden {tls}global {ty}\n",
                        entry.symbol
                    ));
                }
            } else {
                output.push_str(entry.ir);
            }
        }
    }
}
