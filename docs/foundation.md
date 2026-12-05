# Vita foundation frontend

The `vita` binary implements the original experimental frontend and its guarded specialization and proof rules. It shares Checked IR, reference interpretation, and LLVM code generation with [`vitac`](../README.md).

## Build and try it

Run these commands from the repository root. The Rust crate has no external dependencies.

```sh
cargo build --offline -p vita
cargo run --offline -p vita -- --version
cargo run --offline -p vita -- check tests/fixtures/foundation/sum.vita
cargo run --offline -p vita -- run tests/fixtures/foundation/sum.vita
```

The interpreter prints `100` for the sum example. Compile the same program natively:

```sh
mkdir -p build
cargo run --offline -p vita -- emit-llvm tests/fixtures/foundation/sum.vita -o build/sum.ll
opt -passes=verify -disable-output build/sum.ll
cargo run --offline -p vita -- build tests/fixtures/foundation/sum.vita -o build/sum -O2
./build/sum
```

The native executable also prints `100`. Building requires `clang` and the host C toolchain; LLVM verification and the native conformance tests also require `opt`. Development is tested with Rust 1.99.1 and LLVM/Clang 23.1.4.

The initial native target is **x86_64-unknown-linux-gnu**, with 64-bit `usize`/`isize`. Native building/running is supported only on x86_64 Linux. The interpreter also uses this target width, not a guessed host width. Generated modules use opaque-pointer textual LLVM IR; there is no Rust LLVM binding or network dependency.

## Proved bounds-check elimination (`loop-bounds/v1`)

`build` and `emit-llvm` apply this verified rewrite by default. Inside `for index in 0..S.len() { ... }`, a load `S[index]` from the same array or slice `S` drops its bounds-failure branch. This works because the loop index is immutable and below the captured length, slice bindings can't be reassigned, and array lengths are fixed. `src/prove.rs` proposes candidate sites. An independent `verify` then rebuilds every fact from the original Checked IR and accepts a certificate only if they all hold. Only accepted sites become `IndexProven`. Overflow checks, element stores, effects and control flow are unchanged.

## Proved overflow-check elimination (`loop-successor/v1`)

Inside any `for index in a..b { ... }`, the expression `index + 1` (type `usize`) cannot overflow, because `index < b <= usize::MAX`. `src/successor.rs` proposes these sites, and its `verify` rebuilds the facts from the IR: the site must be exactly `Local(index) + 1`, the index must be an immutable `usize`, and it must belong to an enclosing `for`. Accepted sites become `IncrementProven` and lower to `add nuw`. Other shapes (`i + 2`, `i - 1`, or locals outside a loop) keep their overflow check. `vita proofs` prints both kinds of certificate.

```sh
cargo run --offline -p vita -- proofs tests/fixtures/foundation/sum.vita     # list accepted certificates
cargo run --offline -p vita -- build tests/fixtures/foundation/sum.vita -o build/sum --no-proofs   # checked baseline
```

Loops with other start values, other bounds, other slices, offset indices, or `while` loops are not proven, and keep their checks. The reference interpreter always performs bounds checks. Native tests run both the checked and the proven program at `-O0`/`-O2` and compare them with the interpreter. Tests also check that forged certificates are rejected.

## Foundation frontend subset

| Area | Implemented |
|---|---|
| Values | `bool`, `i8/i16/i32/i64`, `u8/u16/u32/u64`, `isize`, `usize`, and unit returns. |
| Functions | Typed parameters, forward calls, scalar/unit results, static rejection of direct and indirect recursion. |
| Bindings | Initialized `let`/`let mut`, lexical scopes and shadowing, mutable scalars and arrays. |
| Control flow | `if`/`else`, half-open increasing `for` ranges, `while`, `loop`, `break`/`continue` (innermost loop), explicit `return` and implicit final-expression return, short-circuit `&&`/`||`. |
| Arithmetic | Checked `+`, `-`, `*`, `/`, `%` and `+=`/`-=`/`*=`/`/=`/`%=` on mutable scalar locals, unary negation, and scalar comparisons. |
| Memory | Fixed arrays of scalar elements, shared `&[T]` and exclusive `&mut [T]` slices, `.len()`, checked indexing and element assignment (`data[i] = v`, `data[i] += v`). |
| Structs | `struct Point { x: i64, y: i64 }` with integer/bool fields, copied by value (`#[derive(Clone, Copy)]` is optional); construction in declaration order, `p.x` reads, `p.x = v` / `p.x += v` on `let mut`, pass and return by value. |
| Enums | `enum Shape { Circle(i64), Rect(i64, i64), Empty }` with scalar payloads, `Shape::Rect(3, 4)`, exhaustive `match` statements (`_` wildcard, unreachable arms rejected). |
| `Result` | `Result<T, E>` with scalar or `()` payloads, `Ok(..)`/`Err(..)` from a typed context, and `?` propagation when the error types match. |
| Generics | `fn identity<T>(value: T) -> T` and `fn pick<T: Copy>(..)`. Each body is checked once with opaque type parameters (no operators; a non-`Copy` value may be used at most once on a path), then monomorphized per call site and re-checked. Inference uses the arguments; at most 256 instances. |
| Destructors | `impl Drop for File { fn drop(self) { ... } }` makes `File` move-only. Passing, returning or assigning it moves it; reading a field does not. Use after move, moves inside loops, and `?` after a move in the same statement are rejected. Live owners are dropped in reverse declaration order at block end, `return`, `break`/`continue`, reassignment, and on the `?` error path. Drop flags are explicit in Checked IR (`Drop`, `Move`). Fatal failures do not run cleanup. See the [resource example](../tests/fixtures/foundation/resource.vita). |
| Output | `print(value);` statement for integers and `bool`, one value per line. |
| Diagnostics | Source line/column, explicit unsupported-feature/type errors, defined runtime failures. |

Statements such as bindings, assignments, calls, and returns end with semicolons. A function's final expression without a semicolon is its result: `fn double(value: i32) -> i32 { value * 2 }`. This also works in the final branches of a closing `if`/`else` or block; elsewhere, such as inside a `for` body, it is rejected. Array literals require a type annotation, such as `let values: [i32; 2] = [10, 20];`. Each array is limited to 4096 elements in this implementation. Decimal literals may contain separators or an integer suffix, such as `1_000u64`.

Literal inference is contextual: a return type, annotated binding, function parameter, typed operand, or literal suffix must establish its type. `let value = 1;` is rejected; `let value: i32 = 1;` and `let value = 1i32;` work. There are no implicit numeric casts.

Ranges evaluate both endpoints once, left to right, as `usize`; changing a source bound inside the body does not change the captured loop limit. The loop index is immutable.

Borrowing is deliberately restricted: `&array` creates a read-only slice and `&mut array` (of a `let mut` array) creates an exclusive slice. An exclusive borrow exists only for the duration of one call: it may not appear in a binding, and a call may not receive an array both exclusively and through any other argument. Shared slices of mutable arrays also cannot be stored in bindings, so no stored view can observe a later write. Elements are assigned through a `let mut` array or a `&mut` parameter; the index and stored value are evaluated before the store, and the bounds check happens before the value is evaluated. Arrays cannot be reassigned as a whole, copied to another array binding, or returned. Slices cannot escape through return values or stored aggregates, and there are no raw pointers. These restrictions make this subset safe without pretending that the full ownership/lifetime checker exists.

## Foundation frontend limits

- Struct/enum fields that are arrays/structs/references, `Result` payloads with destructors, moving out of fields, borrowing resources, and the full ownership model.
- Generic structs/enums, trait bounds other than `Copy`, explicit type arguments, exclusive references to scalars, `&mut` bindings, returning references, field-sensitive borrowing, and whole-array assignment.
- Tuples, general recursion, labeled `break`/`continue`, `break` with a value, integer conversions, shifts/bitwise operations, and wrapping/saturating APIs.
- Allocation, FFI/assembly, threads, atomics, MMIO, DMA, a kernel boot path, and a freestanding target for any ISA other than x86-64.
- Proof rules beyond `loop-bounds/v1`, `loop-successor/v1` and `param-const/v1`, serialized certificates, and SMT.

Unsupported constructs are rejected; they are not given approximate semantics. The syntax nesting limit and per-array size limit are implementation limits, not a complete stack/resource proof. Finite call chains and the total size of local storage are not yet resource-certified.

## Profiles and guarded specialization (milestones 3–4)

```sh
mkdir -p build
./target/debug/vita profile tests/fixtures/foundation/specialize.vita -o build/s.profile
./target/debug/vita proofs tests/fixtures/foundation/specialize.vita --profile build/s.profile
./target/debug/vita build tests/fixtures/foundation/specialize.vita --profile build/s.profile -o build/s
```

`profile` runs the reference interpreter with observation enabled. It records scalar argument values (at most 16 distinct values per parameter), call counts, and loop entries, iterations and failures. The output is a text file (`vita-profile 1`) bound to the exact Checked IR by a fingerprint. Every record is marked *observed*. Profiles are untrusted input. A file that is oversized, malformed, stale or out of range produces a warning, and the build falls back to the baseline. A profile never affects safety.

`param-const/v1`: suppose at least 80% of 8 or more observed calls pass the same value `c` for an immutable scalar parameter `p`. The function body then becomes `if p == c { return f#p=c(..) } else { <original body> }`. The fast clone replaces reads of `p` with `c`. The guard is pure and cannot fail, and the original body remains as the fallback. `specialize::verify` rebuilds both functions from the original IR and requires an exact match. Tests cover both paths and failures inside each path, and they check that forged certificates and tampered replacement IR are rejected.

## Freestanding target (milestone 5)

`vita build <src> --freestanding -o out.o` emits an `x86_64-unknown-none-elf` object with no libc imports. It exports `vita_main` and needs two platform hooks. Provide `vita_platform_write(ptr, len)` for output and a non-returning `vita_platform_fail(ptr, len)` for fatal errors. Tests link the object into a small host harness and compare the result with the interpreter at `-O0` and `-O2`, including failures. The target does not yet include a boot path, stack-size certification, atomics or MMIO.

## Commands and execution contract

```text
vita check <source>
vita ir <source>
vita run <source> [--fuel <steps>]
vita profile <source> -o <profile> [--fuel <steps>]
vita proofs <source> [--profile <profile>]
vita emit-llvm <source> [-o <file>] [--no-proofs] [--profile <profile>] [--freestanding]
vita build <source> -o <output> [-O0|-O2] [--no-proofs] [--profile <profile>] [--freestanding]
```

`ir` displays typed, structured Checked IR with explicit `CheckedBinary`, `CheckedNegate`, and `IndexChecked` operations. This debug representation is not a stable serialized proof/caching format and does not yet use a flattened SSA control-flow graph. The public interpreter and LLVM emitter expect compiler-produced Checked IR, not unvalidated externally constructed IR.

Both interpreter execution and the native **hosted test wrapper** print the value returned from parameterless `main` and exit with status 0. Booleans print `true`/`false`; a unit-returning `main` prints nothing extra. This wrapper is not a final language ABI or general I/O library.

Checked overflow, division by zero, and out-of-bounds access print an error with its source location to stderr and terminate with status **70**, without unwinding. Signed minimum divided or remaindered by minus one also fails. The interpreter and native executable preserve the first such failure in source evaluation order.

Try the intentionally failing example:

```sh
cargo run --offline -p vita -- run tests/fixtures/foundation/overflow.vita
```

Invalid source, CLI errors, compiler failures, and interpreter budget exhaustion use status **2**. Interpreter fuel defaults to 1,000,000 steps; exhaustion is an execution-tool limit, not a language failure or a prediction that native execution would fail. Native output has no fuel counter.

Release output links the ordinary hosted C support needed for printing and failure handling. It has **no analysis runtime**, but is not a freestanding kernel binary or a claim of zero support-library dependencies. Output paths must have existing parent directories; source-file overwrites through the same canonical path are refused.

## Validate

```sh
cargo fmt --all --check
cargo test --offline --workspace
cargo clippy --offline --workspace --all-targets -- -D warnings
```

The conformance suite checks frontend rejection, arithmetic boundaries, loop-bound capture, lexical scope, failure order, and interpreter fuel limits. On x86_64 Linux it verifies generated modules with LLVM `opt`, compiles them with Clang at `-O0` and `-O2`, and compares return output, stderr, and exit status with reference interpretation. Native tests require `clang` and `opt` on `PATH` and create their temporary artifacts outside the repository.

These tests do not prove LLVM, the interpreter, or the compiler correct. Backend lowering remains in the trusted computing base.

## Code map and next milestone

- `crates/foundation/src/syntax.rs`: tokenization, syntax limits, and source AST.
- `crates/foundation/src/check.rs`: signatures, contextual types, scopes, restricted borrows, recursion rejection, and Checked IR construction.
- `crates/vita/src/ir.rs` contains target-aware types and semantic operations shared by both frontends.
- `src/interpreter.rs`: reference execution and explicit checked failures.
- `crates/codegen/src/lib.rs` lowers Checked IR to LLVM, including failure branches and the hosted entry wrapper.
- `src/prove.rs`: the `loop-bounds/v1` candidate generator, certificate checker, and rewrite.
- `crates/cli/src/cli.rs` and `src/main.rs` expose the redesign and foundation commands. `src/driver.rs` runs the selected compiler pipeline.
- `tests/conformance.rs`: semantic and native differential checks.
- `src/profile.rs`: versioned, fingerprinted, size-bounded profile format (milestone 3).
- `src/specialize.rs`: the `param-const/v1` candidate generator, verifier and rewrite (milestone 4).
- `src/successor.rs`: the `loop-successor/v1` overflow-discharge rule (milestone 6).
- `tests/milestones.rs`: profile safety, guarded-specialization, forged-certificate and freestanding differential tests.

Next: borrowing of resources (`&File`), a kernel boot harness for the freestanding target, and broader proof rules (serialized certificates, SMT). Ownership must never be inferred from profiles.

See [LANGUAGE.md](../LANGUAGE.md) for the target v0.0.1 semantics and [DESIGN.md](../DESIGN.md) for the longer-term compiler architecture.
