# Vita v0.0.1

An experimental compiler foundation: source parsing and type checking, a small semantic Checked IR, a reference interpreter, and native compilation through LLVM IR.

Two frontends target Checked IR. `vitac` accepts the [redesigned language](docs/superpowers/specs/2026-12-03-vita-shared-bindings-design.md), including shared bindings. The `vita` binary runs the foundation syntax and its profile-guided proof experiments. The interpreter and LLVM emitter are shared.

Language/compiler work lives here. SolitaOS-specific work belongs in `../solitaos/`.

## Build and try it

Run these commands from `vita/`. The Rust crate has no external dependencies.

```sh
cargo build --offline
cargo run --offline -- --version
cargo run --offline -- check examples/sum.vita
cargo run --offline -- run examples/sum.vita
```

The interpreter prints `100` for the sum example. Compile the same program natively:

```sh
mkdir -p build
cargo run --offline -- emit-llvm examples/sum.vita -o build/sum.ll
opt -passes=verify -disable-output build/sum.ll
cargo run --offline -- build examples/sum.vita -o build/sum -O2
./build/sum
```

### Editor support with `vita-lsp`

`vita-lsp` serves redesigned `.vita` files over stdio. It uses the compiler to show local variable types on hover and publish the first syntax or type error encountered in each check. It reads unsaved editor buffers, including open imports. A generic expression with conflicting types across checked specializations has no single hover type.

Build the server and put its directory on the editor's `PATH`:

```sh
cargo build --offline -p vita-lsp
export PATH="$PWD/target/debug:$PATH"
```

For Neovim 0.11 or newer, add this to `init.lua`:

```lua
vim.filetype.add({ extension = { vita = "vita" } })
vim.lsp.config("vita_lsp", { cmd = { "vita-lsp" }, filetypes = { "vita" } })
vim.lsp.enable("vita_lsp")
```

Open a `.vita` file and press `K` on a checked variable. Editing its value to an incompatible type shows a diagnostic in the buffer.

For syntax highlighting, keep the filetype registration above and run this from the repository root:

```sh
nvim_config="${XDG_CONFIG_HOME:-$HOME/.config}/nvim"
mkdir -p "$nvim_config/syntax"
ln -s "$PWD/editors/nvim/syntax/vita.vim" "$nvim_config/syntax/vita.vim"
```

New Vita buffers use the active color scheme. In an open Vita buffer, run `:setlocal syntax=vita` to load the highlighter immediately.

### Run the redesign

Build `vitac` once, then pass it a `.vita` file to compile. By default the executable takes the source filename without its extension in the working directory. Use `-o` to choose the output path, `-c` for an object file or `-S` for native assembly. Options can precede or follow the source. Cargo and the lexer example below work from the repository root.

```sh
cargo build --offline -p vita-cli
./target/debug/vitac lex '$i32 score'
./target/debug/vitac check examples/redesign/readings.vita
./target/debug/vitac run examples/redesign/readings.vita
./target/debug/vitac examples/redesign/readings.vita -o readings
./readings
```

An array binding declared with `$i32[]` takes its current length from the assigned value and can be rebound to another `i32` array of a different length. A binding declared with `$i32[3]` or inferred from a three-element array literal requires length three. When the source length is known only at runtime, Vita checks it before rebinding. A successful check preserves element sharing. A statically known length mismatch is a compile error.

Multidimensional arrays are rectangular and have one element type. Dimensions are written outermost first, so `$i32[2][3] samples = [[1, 2, 3], [4, 5, 6]];` declares two rows of three integers. Each `[]` takes its length from the assigned value. Sibling subarrays must have the same shape, including their inner dimensions. Vita rejects statically known mismatches and checks runtime shapes when constructing arrays, assigning to fixed dimensions, or replacing a subarray. Whole-array assignment can change dimensions declared with `[]`. Subarray replacement preserves the selected subarray’s existing shape. Zero-length dimensions are allowed.

Shared assignment to an array field (`&obj.items = source;`) or a subarray (`&samples[0] = source;`) preserves the destination array's shape. Every alias of that array sees the replacement elements. References to its former elements and slices taken from the destination keep the cells they captured. The destination shares the new element cells with the source. Ordinary element assignment still detaches the written location. Vita rejects a shared assignment that would create a cycle in recursive data.

An empty slice changes only the sliced axis. Taking zero rows from a matrix with three columns gives a shape of zero rows and three columns, even through an `i32[][]` annotation. In a typed empty literal, trailing `[]` dimensions default to zero when the literal provides no length for them.

The example prints `20`, `25` and `65` on separate lines. It passes an array to a function, adjusts one reading, and matches a `Result<i32[], str>`. The caller can still read the original value at that index. Use `ir` to inspect Checked IR, `emit-llvm` for LLVM IR and `proofs` to see verified scalar allocation elision.

| Area | Executable redesign behavior |
| --- | --- |
| Scalars and text | Signed 32/64/128-bit integers, unsigned 32/64-bit integers, `usize`, `f32`, `f64`, `f128`, `bool`, Unicode `char` and UTF-8 `str`. Numeric defaults are `i32`, `u32` and `f32`. Checked integer arithmetic and bounds checks survive native optimization. Floating arithmetic uses IEEE semantics. |
| Sharing | Declarations share a logical cell. Rebinding changes the binding. An ordinary update detaches its written location, and a shared update through `&` reaches other aliases. Calls and returned references preserve these rules. |
| Aggregates | Fixed-size and length-inferred rectangular arrays, checked runtime slices, element iteration, nested field/index updates, generic structs and enums, recursive data, `impl`, implicit receivers and constructors. Native slices reuse backing chunks. Constant `i32` arrays use packed data with sparse entries for materialized element references and detached writes. |
| Functions | Typed or inferred parameters, function specialization from argument types, trailing-expression returns and closures with pipe-delimited parameters. A closure can capture, escape its declaring function, and be passed to another function. |
| Control flow | `?`/ `!?`/ `!` branches, conditional expressions, infinite and conditional loops, array iteration, `break`, `continue`, qualified enum patterns and literal patterns. A value-producing match must cover all inputs. |
| Errors | `Result<D, E>` with `Result::Ok` and `Result::Err`. A function can handle a payload or return an error using `match`. |
| Modules | Single and grouped imports, module-local functions and exported `@fn` functions/methods. `#a::b;` resolves `a/b.vita` relative to the importing file. `#stdlib::io;` exposes `io::write`, `io::writeln`, `io::read` and `io::readln`. Duplicate bindings, private access and import cycles receive diagnostics. |
| Storage | Last-use analysis releases owning locals on control-flow paths. Closures and returned values extend the lifetime of captured storage. Native text literals use frame storage when proven local and managed storage when they may escape. Eligible scalar-only entry functions can eliminate cell allocation under the independently checked `scalar-locals/v1` rule. Use `--no-proofs` to emit or build the baseline. |

The hosted redesign target is x86-64 GNU/Linux. Building the compiler uses a C compiler and archiver for the interpreter’s binary128 operations and host stack query. Native builds use Clang, and native tests also use LLVM `opt`. Building is offline and requires no third-party Rust crates.

Floating-point remainder and user-defined resource cleanup are outside this implementation. A generic enum constructor needs enough context to determine every type parameter. Shared aggregate assignment supports array-valued fields and indexed subarrays. Compiler nesting and specialization limits produce diagnostics. Logical indexing and slicing work on noncontiguous storage. Source syntax for a general logical pointer and a mutable native-buffer interface remain open in the language draft. The [implementation plan](docs/redesign-implementation.md) tracks the design milestones.

### Standard input and output

Import `#stdlib::io;` to use these functions. Writes before an input operation are visible before it waits for input.

| Function | Behavior |
| --- | --- |
| `io::write(value)` | Writes one scalar, including a `str` or a `char`, without a trailing newline. |
| `io::writeln(value)` | Writes the value and a newline. `io::writeln()` writes just the newline. Existing programs can use `io::print(value)` as an alias. |
| `io::read()` | Returns `Result<char, str>`. Reads one Unicode scalar, including whitespace. |
| `io::readln()` | Returns `Result<str, str>`. Reads through LF and strips LF or CRLF. An empty line returns `Ok("")`. A final line can end at EOF. |

Both readers consume the same UTF-8 input stream. For input `กข\n`, a call to `read()` yields `'ก'` and a subsequent `readln()` yields `"ข"`. A clean EOF before any input returns `Err("end of input")`. Malformed UTF-8 returns `Err("invalid UTF-8")`, and a stream error returns `Err("input error")`.

```vita
#stdlib::io;
io::write("Name? ");
io::readln() => {
    Result::Ok($name) => { io::writeln(name); },
    Result::Err($reason) => { io::writeln(reason); },
};
```

### Generic structs

```vita
struct Pair<T> { $T first, $T second }
impl Pair<T> {
    fn new($T a, $T b) { .{ first = a, second = b } }
    fn first() -> T { .first }
}

$numbers = Pair::new(3, 4);
$Pair<str> names = .{ first = "Ada", second = "Lin" };
```

Generic struct fields require type annotations. A constructor can infer type arguments from the values passed to it or from the expected result type. In `impl Pair<T>`, the header declares a fresh type parameter for that block. Parameters correspond to the struct’s slots by position, so `impl Pair<U>` also works. A same-named struct outside the block is shadowed in type-parameter uses. Concrete records follow the usual field-sharing rules.

### Recursive data in `vitac`

An enum payload or record field can refer to its own type or to another type in the same recursive group, including generic types. Every type in the group needs a way to construct a finite value. An enum variant can end the recursion, as can an empty array of children. Recursion that grows the type arguments at each step is rejected. Fields and payloads follow the usual cell-sharing rules.

```vita
enum List { End, Next(List) }

fn length($List list) -> i32 {
    list => {
        List::End => 0,
        List::Next($tail) => 1 + length(tail),
    }
}

length(List::Next(List::Next(List::End)))  // 2
```

### Recursive functions in `vitac`

Functions can call themselves or each other. The compiler can infer a return type from a base case, a typed operand, or a function reached through the cycle. A function that falls through after its statements returns unit. If the cycle supplies no result-type information, give one function a return annotation to anchor inference. A recursive generic function keeps the same concrete type arguments on each recursive call.

```vita
fn fact($i32 n) {
    n == 0 ? { 1 }! { n * fact(n - 1) }
}

fact(6)  // 720
```

Hosted native calls use the process stack. The interpreter reports a resource-limit diagnostic when it runs low on host stack or fuel. The maximum depth depends on the stack size and the work retained by each caller.

## Proved bounds-check elimination (`loop-bounds/v1`)

`build` and `emit-llvm` apply one verified rewrite by default: inside `for index in 0..S.len() { ... }`, a load `S[index]` from the same array or slice `S` drops its bounds-failure branch. This works because the loop index is immutable and below the captured length, slice bindings can't be reassigned, and array lengths are fixed. `src/prove.rs` proposes candidate sites. An independent `verify` then rebuilds every fact from the original Checked IR and accepts a certificate only if they all hold. Only accepted sites become `IndexProven`. Overflow checks, element stores, effects and control flow are unchanged.

## Proved overflow-check elimination (`loop-successor/v1`)

Inside any `for index in a..b { ... }`, the expression `index + 1` (type `usize`) cannot overflow, because `index < b <= usize::MAX`. `src/successor.rs` proposes these sites, and its `verify` rebuilds the facts from the IR: the site must be exactly `Local(index) + 1`, the index must be an immutable `usize`, and it must belong to an enclosing `for`. Accepted sites become `IncrementProven` and lower to `add nuw`. Other shapes (`i + 2`, `i - 1`, or locals outside a loop) keep their overflow check. `vita proofs` prints both kinds of certificate.

```sh
cargo run --offline -- proofs examples/sum.vita     # list accepted certificates
cargo run --offline -- build examples/sum.vita -o build/sum --no-proofs   # checked baseline
```

Loops with other start values, other bounds, other slices, offset indices, or `while` loops are not proven, and keep their checks. The reference interpreter always performs bounds checks. Native tests run both the checked and the proven program at `-O0`/`-O2` and compare them with the interpreter. Tests also check that forged certificates are rejected.

The native executable also prints `100`. Building requires `clang` and the host C toolchain; LLVM verification and the native conformance tests also require `opt`. Development is tested with Rust 1.99.1 and LLVM/Clang 23.1.4.

The initial native target is **x86_64-unknown-linux-gnu**, with 64-bit `usize`/`isize`. Native building/running is supported only on x86_64 Linux. The interpreter also uses this target width, not a guessed host width. Generated modules use opaque-pointer textual LLVM IR; there is no Rust LLVM binding or network dependency.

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
| Destructors | `impl Drop for File { fn drop(self) { ... } }` makes `File` move-only. Passing, returning or assigning it moves it; reading a field does not. Use after move, moves inside loops, and `?` after a move in the same statement are rejected. Live owners are dropped in reverse declaration order at block end, `return`, `break`/`continue`, reassignment, and on the `?` error path. Drop flags are explicit in Checked IR (`Drop`, `Move`). Fatal failures do not run cleanup. See `examples/resource.vita`. |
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
vita profile examples/specialize.vita -o build/s.profile    # optional analysis runtime
vita proofs  examples/specialize.vita --profile build/s.profile
vita build   examples/specialize.vita --profile build/s.profile -o build/s
```

`profile` runs the reference interpreter with observation enabled. It records scalar argument values (at most 16 distinct values per parameter), call counts, and loop entries, iterations and failures. The output is a text file (`vita-profile 1`) bound to the exact Checked IR by a fingerprint. Every record is marked *observed*. Profiles are untrusted input. A file that is oversized, malformed, stale or out of range produces a warning, and the build falls back to the baseline. A profile never affects safety.

`param-const/v1`: suppose at least 80% of 8 or more observed calls pass the same value `c` for an immutable scalar parameter `p`. The function body then becomes `if p == c { return f#p=c(..) } else { <original body> }`. The fast clone replaces reads of `p` with `c`. The guard is pure and cannot fail, and the original body remains as the fallback. `specialize::verify` rebuilds both functions from the original IR and requires an exact match. Tests cover both paths and failures inside each path, and they check that forged certificates and tampered replacement IR are rejected.

## Freestanding target (milestone 5)

`vita build <src> --freestanding -o out.o` emits an `x86_64-unknown-none-elf` object with no libc imports. It exports `vita_main` and needs only two platform hooks: `vita_platform_write(ptr, len)` and `vita_platform_fail(ptr, len)`, which must not return. Tests link the object into a small host harness and compare the result with the interpreter at `-O0` and `-O2`, including failures. The target does not yet include a boot path, stack-size certification, atomics or MMIO.

## Commands and execution contract

```text
vita check <source>
vita ir <source>
vita run <source> [--fuel <steps>]
vita emit-llvm <source> [-o <file>]
vita build <source> -o <executable> [-O0|-O2]
```

`ir` displays typed, structured Checked IR with explicit `CheckedBinary`, `CheckedNegate`, and `IndexChecked` operations. This debug representation is not a stable serialized proof/caching format and does not yet use a flattened SSA control-flow graph. The public interpreter and LLVM emitter expect compiler-produced Checked IR, not unvalidated externally constructed IR.

Both interpreter execution and the native **hosted test wrapper** print the value returned from parameterless `main` and exit with status 0. Booleans print `true`/`false`; a unit-returning `main` prints nothing extra. This wrapper is not a final language ABI or general I/O library.

Checked overflow, division by zero, and out-of-bounds access print an error with its source location to stderr and terminate with status **70**, without unwinding. Signed minimum divided or remaindered by minus one also fails. The interpreter and native executable preserve the first such failure in source evaluation order.

Try the intentionally failing example:

```sh
cargo run --offline -- run examples/overflow.vita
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

- `src/syntax.rs`: tokenization, syntax limits, and source AST.
- `src/check.rs`: signatures, contextual types, scopes, restricted borrows, recursion rejection, and Checked IR construction.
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

See [LANGUAGE.md](LANGUAGE.md) for the target v0.0.1 semantics and [DESIGN.md](DESIGN.md) for the longer-term compiler architecture.
