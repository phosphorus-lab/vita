# Implementing the Vita redesign

The [language draft](../LANGUAGE.md) defines the observable behavior. The redesign parser lives in `crates/parser`, its checker in `src/redesign`, and its command-line entry point in `crates/cli`. The `crates/vita` library defines Checked IR and diagnostics. The `crates/codegen` library emits LLVM IR. The reference interpreter executes Checked IR directly.

| Order | Work | Acceptance example |
| --- | --- | --- |
| 1 | Source tokens, parser, source positions, file and CLI entry points | Parse typed and inferred declarations. Diagnose malformed source. |
| 2 | Bindings, references and function calls | With two aliases, a shared increment changes both. A subsequent ordinary increment changes only its receiver. |
| 3 | Arrays, slices and nested fields | Updating one shared element preserves the aliases of other elements. Runtime slice bounds are checked. |
| 4 | Expressions, control flow, generics, enums and Result | Loop over an array, select one match arm, bind its payload, and return a result. |
| 5 | Records, constructors and closures | An implicit receiver updates the selected field. A captured reference survives outer rebinding. |
| 6 | Numeric and text types, allocation and lifetime | Check width and overflow, keep escaping values alive, and release storage at last use. |
| 7 | Imports, visibility and end-to-end conformance | Run a multi-file program through the interpreter and native builds at both optimization levels. Reject inaccessible symbols. |

Each feature needs positive examples, explicit errors for unsupported forms and interpreter/native agreement before it appears as executable in the README. File-based imports use paths relative to the importing file, with each path segment mapping to a directory or the final `.vita` filename. The builtin `#stdlib::io;` supplies `io::write`, `io::writeln`, `io::read` and `io::readln`.

## Allocation checks

For the scalar program below, the reference interpreter and both native optimization levels return `500500`.

```text
$n = 1000;
$sum = 0;
* n > 0 {
    sum += n;
    n -= 1;
}
sum
```

On x86-64 GNU/Linux, linking the emitted module with wrappers on `malloc` and `free` counted two allocations and two releases for `--no-proofs`. Applying `scalar-locals/v1` yielded zero allocations and zero releases at both `-O0` and `-O2`. These counts cover allocation calls from this module for this input. The scalar proof suite checks the removal of constructors, preservation of checked failure behavior and rejection of forged certificates. The current `scalar-locals/v3` rule promotes eligible private scalar locals in entry functions and ordinary functions, keeping parameters and escaping return values in their original representation. It can keep an owning `str` descriptor directly in a local when initialization and each rebind create a fresh cell and the binding is used only for value reads and cleanup. This applies in mixed bodies such as a loop over an array. Validation tracks each promoted local’s uses and preserves cells whose identity can escape or alias unpromoted storage. Promoted strings retain their original last-use and scope cleanup.

Native builds also run `scalar-abi/v1` before local promotion. The compiler groups direct calls into strongly connected components, processes callees first, and checks recursive groups together. It emits a separate signature for each accepted variant. Source-level entry points remain callable by independently compiled planets and by code that can observe a cell's identity. When the caller needs a cell for a proven fresh return, it boxes the scalar result there. When a later argument can mutate an earlier argument's cell, the call retains the earlier cell and reads it after evaluating the remaining arguments. Both paths preserve checked arithmetic and diagnostic spans.

After scalar lowering, `integer-range/v1` refines by-value integer locals on comparison branches and summarizes directly called functions by their argument intervals. A recursive call with a narrower context can establish a more precise return range. Repeated active contexts and analysis limits use type bounds. Cross-unit calls, exported library entries, worker dispatch and unsupported control flow are handled conservatively, and managed storage supplies no alias-sensitive value facts. Every reachable context must prove that the result fits for the compiler to remove the check. The verifier reconstructs those obligations from Checked IR and applies the exact same-width LLVM arithmetic with the corresponding signed or unsigned no-wrap flag. Operand evaluation and observable effects keep their original order in Checked IR. LLVM may then apply its ordinary optimizations.

`guarded-range/v1` considers same-unit direct-call components whose parameters and results use the by-value ABI. It tries bounded integer windows around comparisons in the entry body and around zero. Each component can get one guarded entry, subject to deterministic limits on proof trials and generated functions. The verifier derives the entry assumptions from the generated comparisons and replays them through the original call graph. Only checks proved across all reachable contexts of the specialized body are elided.

A same-unit call from outside the component evaluates its arguments as usual and enters the dispatcher once. Recursive calls stay in the selected copy of the component. An argument outside the guard takes the ordinary function, which retains its checked path and source diagnostics. Independent link units and opaque calls continue to use their existing entry points. The compiler preserves operand and effect order and lets LLVM optimize the arithmetic it can now see.

The array layout tests check that constant `i32` arrays emit packed data and direct indexed loads, and exercise escaped element references and ordinary and shared writes through overlapping slices against the reference interpreter.

For local literal arrays of `i32` and `usize`, native codegen audits index operations and element identity before choosing a stack allocation. It keeps full-width arithmetic and can store each element in one byte when every possible store is a literal between 0 and 255. The combined dense storage budget is 64 KiB in the entry function and 1 KiB per callable frame. Large literal initializers use a byte fill or a copy from constant data to keep instruction selection practical at `-O0`. Escaped arrays and accesses that depend on preserving a snapshot use the managed representation.

A count of elements equal or unequal to a literal can use a vectorizable loop when the end is in bounds and the counter has enough room for every possible match. A byte array of up to 65,535 elements uses a 16-bit partial count so LLVM can fit more counters in a vector. The final addition keeps the source counter’s full width. The checked loop handles any other range and preserves which source operation fails first.

For a strided fill of a private dense array, the compiler can load an invariant stride once and group four stores per iteration. The access can use the loop index directly or subtract a fixed origin, as in a segmented buffer. The guard checks that the entire window fits the allocation, the positive stride fits its length, and advancing the absolute index is safe. The original loop handles other values and preserves the location of any bounds or overflow failure.

### Borrowing during scalar loads

An owned local keeps a cell and its reachable fields alive for immediate scalar reads. Native lowering borrows through record fields and checked array indices when the entire path consists of locals, literals and side-effect-free integer calculations. A read of managed text still retains its result. Explicit shared scalar writes can borrow the root for the same reason when neither the indices nor the value expression can release a binding. Calls, rebinding and last-use cleanup in an index retain the owning evaluation path. The bounds and arithmetic checks execute at their source positions.

When a last use passes or returns an entire managed local, native lowering can transfer the original ownership to its consumer. It clears the source slot and performs the remaining cleanups in order. This also works for arrays, enums and managed strings without assuming their contents are unique.

### Class method dispatch

A class-bound generic resolves its concrete implementation during type checking. Native calls target the selected symbol directly. This applies to overrides and class defaults.

### Native packed array sharing

Build the compiler and run the benchmark from the repository root. The harness uses Python 3, Clang and a GNU-compatible linker on x86-64 Linux.

```sh
cargo build --offline -p vita-cli
python3 benchmarks/packed-array-sharing.py --optimization O0 O2
```

Each sample constructs one constant `i32` array `a` before the measured region and then runs one million iterations. The baseline reads `a[2]` and `a[1]`. The alias case adds `$b = a;` and reads `a[2]` and `b[1]`. The write case also executes `b[1] += 1;` before the reads. Each iteration starts from the same original array. The checksum includes the two reads per iteration and a final read of `a[1]`, so a write that leaks through to the original fails the harness. The loop includes checked arithmetic, indexed reads and cleanup of the per-iteration alias.

The harness replaces two empty marker functions in emitted LLVM IR with calls to the C driver. It measures elapsed time between the markers with `CLOCK_MONOTONIC`. Sample setup, process startup, the final checksum check and output occur outside the markers. A separate executable links the same Vita object with a `malloc` wrapper to count calls and sum requested bytes within the markers. Each variant gets one warm-up per executable, two matching allocation samples and seven timing samples.

Measured on an AMD Ryzen 7 5700U with Clang 23.1.4 and glibc 2.44, pinned to logical CPU 4. Timings are median nanoseconds per complete loop iteration, with the seven-sample range in parentheses. The baseline and alias cases both made zero `malloc` calls at every size and optimization level.

| Optimization | Elements | Baseline ns | Alias ns | Alias + write ns | Write case mallocs per iteration | Write case requested bytes per iteration |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `-O0` | 8 | 60.26 (58.21–62.62) | 65.62 (65.31–67.08) | 202.25 (187.09–223.52) | 4 | 136 |
| `-O0` | 64 | 65.06 (64.33–65.99) | 72.59 (69.53–83.24) | 225.55 (219.71–239.24) | 5 | 168 |
| `-O0` | 512 | 85.04 (83.20–86.19) | 98.07 (94.18–111.23) | 344.38 (331.79–353.14) | 8 | 264 |
| `-O0` | 4096 | 116.91 (111.89–149.94) | 118.18 (117.06–122.95) | 456.32 (439.34–471.34) | 11 | 360 |
| `-O2` | 8 | 8.67 (8.61–8.73) | 9.11 (8.95–9.53) | 66.65 (63.68–70.37) | 4 | 136 |
| `-O2` | 64 | 10.61 (10.05–17.20) | 12.06 (11.39–12.65) | 68.44 (67.83–101.19) | 5 | 168 |
| `-O2` | 512 | 12.52 (11.92–12.86) | 14.29 (14.06–14.46) | 115.45 (113.36–120.23) | 8 | 264 |
| `-O2` | 4096 | 15.30 (14.92–15.47) | 17.72 (17.35–19.68) | 153.09 (149.72–155.46) | 11 | 360 |

The write case allocated a 24-byte array header, a 48-byte packed leaf view, a 32-byte sparse override entry, a 32-byte replacement cell and one 32-byte branch per tree level on the write path. The leaf view retains the original immutable packed bytes. The increase from 136 to 360 requested bytes follows the depth of that path over these sizes. Requested bytes measure allocation traffic and exclude allocator metadata and rounding.

At `-O2`, subtracting the alias-only median from the write-case median gives approximately 57–135 ns of additional time per iteration. That difference includes the checked update, reading its result and releasing the detached representation. Aliasing alone adds approximately 0.4–2.4 ns by median subtraction, with overlapping timing ranges in some cases. These timings describe repeated writes to a fresh alias of one warm literal and are sensitive to allocator reuse and machine load.
