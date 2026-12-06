//! Direct-call components in callee-first order. Keeping DFS frames on the
//! heap avoids using the compiler's own call stack for long call chains.
pub(super) fn callee_first(graph: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let mut incoming = vec![Vec::new(); graph.len()];
    for (caller, callees) in graph.iter().enumerate() {
        for &callee in callees {
            incoming[callee].push(caller);
        }
    }

    let mut seen = vec![false; graph.len()];
    let mut finished = Vec::with_capacity(graph.len());
    let mut stack = Vec::new();
    for root in 0..graph.len() {
        if std::mem::replace(&mut seen[root], true) {
            continue;
        }
        stack.push((root, 0));
        while let Some((node, next)) = stack.last_mut() {
            if let Some(&child) = graph[*node].get(*next) {
                *next += 1;
                if !std::mem::replace(&mut seen[child], true) {
                    stack.push((child, 0));
                }
            } else {
                finished.push(*node);
                stack.pop();
            }
        }
    }

    seen.fill(false);
    let mut components = Vec::new();
    let mut pending = Vec::new();
    for root in finished.into_iter().rev() {
        if std::mem::replace(&mut seen[root], true) {
            continue;
        }
        let mut component = Vec::new();
        pending.push(root);
        while let Some(node) = pending.pop() {
            component.push(node);
            for &caller in &incoming[node] {
                if !std::mem::replace(&mut seen[caller], true) {
                    pending.push(caller);
                }
            }
        }
        // Certificates list function IDs in a stable order within a cycle.
        component.sort_unstable();
        components.push(component);
    }
    components.reverse();
    components
}
