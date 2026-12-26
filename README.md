# Vita

Vita is an experimental compiled language with shared bindings, checked arithmetic and array bounds, and a hosted standard library for x86-64 GNU/Linux. The `vitac` compiler can interpret Checked IR or compile it to native code through LLVM.

Nightly builds follow master, changed beta candidates ship weekly, and stable pairs are reviewed every four weeks. [Release calendar and approval process](docs/release-train.md)

## Quickstart

You need Rust and Cargo 1.95 or newer, Clang, and an archiver. The build works offline and uses no third-party Rust crates. Native conformance tests also require LLVM `opt`.

On x86-64 GNU/Linux, install the current `master` compiler to `~/.local/bin` with curl. The installer downloads the source and builds release executables for `vitac` and, when included in the selected source revision, the self-hosted `vitafmt` formatter locally. It requires the tools above plus curl and tar.

```sh
curl -fsSL https://raw.githubusercontent.com/phosphorus-lab/vita/master/install.sh | sh
export PATH="$HOME/.local/bin:$PATH"
vitac --version
```

Run the same command to update. Set `VITA_INSTALL_ROOT` to an absolute prefix to change the installation directory, or `VITA_REF` to a Git tag or commit to choose the compiler revision. For example, add `VITA_REF=v0.0.1` before `sh` on the right side of the pipe to build that tag.

To install a published x86-64 GNU/Linux binary, select the latest release or set `VITA_RELEASE` to its tag. This mode verifies the SHA-256 checksum of each tested executable and installs `vitac` and `vitafmt` when both are published. Older releases with only a compiler remain installable. The binaries are built on Ubuntu 24.04. Native compilation still requires Clang. For tags without binary assets, use the source installation above.

```sh
curl -fsSL https://raw.githubusercontent.com/phosphorus-lab/vita/master/install.sh | VITA_RELEASE=latest sh
```

From the repository root, build `vitac` and try [the readings example](examples/readings.vita). By default the executable takes the source filename without its extension in the working directory. Use `-o` to choose the output path, `-c` for an object file or `-S` for native assembly. Options can precede or follow the source.

```sh
cargo build --offline -p vitac
./target/debug/vitac check examples/readings.vita
./target/debug/vitac run examples/readings.vita
./target/debug/vitac examples/readings.vita -o target/debug/vita-readings
./target/debug/vita-readings
```

Both runs print `20`, `25`, and `65` on separate lines. The example passes an array to a function, adjusts one reading, and matches a `Result<i32[], str>`. The caller still sees the original value at that index. Use `vitac ir` to inspect Checked IR, `vitac emit-llvm` for LLVM IR, and `vitac proofs` to see verified scalar allocation and integer range optimizations.

### Checked integer optimizations

Native builds can elide overflow checks on integer addition, subtraction and multiplication when argument ranges and earlier conditions prove the operation safe. The proof uses return ranges from direct calls within the same native unit, including recursive calls. For eligible recursive calls, Vita can also generate a guarded by-value variant. It checks the argument ranges at entry and uses the ordinary checked function outside those ranges. Run `vitac proofs <file>` to inspect `integer-range/v1` and `guarded-range/v1` certificates. Use `--no-proofs` with `build` or `emit-llvm` to compare the checked baseline.

### Experimental GPU kernels

Use `vitac gpu` to compile independent floating-point Vita functions to NVIDIA PTX or AMDGPU HSA code objects and `vitac gpu-run` to launch them. `vitac gpu-tensor` supports shaped matrix multiplication and row reductions in `f16`, `bf16`, `f32`, and `f64`. `vitac run` and regular hosted `vitac build` with `--experimental-auto-gpu nvidia:sm_80` (or `amd:gfx1100`) automatically offload sufficiently large, checked pointwise float array loops. Native builds embed verified device images and require only the optional GPU driver at runtime. It stages snapshots, preserves ordinary copy-on-write identities, and falls back to checked CPU execution on unsupported operations or launch failure. See [GPU kernel compilation and launch contract](docs/gpu.md) for supported operations, examples and hardware requirements.

### Native storage and calls

Private records with up to eight unmanaged scalar fields can use a stack slot that LLVM can split into registers. Same-unit calls can pass those fields by value when every use in the call group only reads or forwards the record. For managed arrays, enums and nested records, the compiler can pass an existing reference to a read-only call and skip a redundant retain/release pair. Bindings that share the same cell continue to observe shared writes. Direct calls on a local captureless closure can also pass eligible scalars by value when the receiver is unused. A call can pass an integer by value alongside a managed floating-point array, or a float alongside an integer array, when the other parameters also exclude an alias. These decisions account for recursive calls, aliasing and argument evaluation order.

When an ordinary scalar update immediately follows the construction of a compact record that captured that scalar, native code can keep the old bits in the field and reuse the scalar cell for the new value. This also works for a fresh record wrapped in an enum. The fast path checks that the field and the updating binding are the only two references and that the old value fits the inline encoding. The checked arithmetic completes before storage changes. Shared writes and additional live aliases follow the usual cell rules.

Hosted native builds can allocate a managed record or enum and its initial storage leaf in one block when the value uses 1–32 slots. The map and leaf retain independent lifetimes, so shallow copies and shared replacement can keep a leaf alive. This layout is available to whole-program builds and to an executable's entry planet when checked call signatures keep managed maps inside that planet. A two-slot enum and its fresh record payload can share one allocation while keeping both map identities and both storage lifetimes. This also applies when the variant immediately consumes a fresh local record as its last use, including in an explicit return or as the value of a conditional arm or block. Library objects retain the published managed layout.

Side-effect-free scalar array scans with a unit-stride index can traverse one storage leaf at a time. The native scan checks that the complete interval fits each operand, then keeps source arithmetic order while advancing across leaf boundaries. A bound such as `i < a.len()` reads the length once when the loop body proves it stable. In a read-only scan, an invariant path such as `matrix[row][i]` can resolve the row once per traversal. For packed numeric operands the scan can read consecutive literal bytes directly, or reuse one repeated literal. The interval ends when an operand reaches a materialized cell, a detached value or the end of its leaf. An invalid row or a short input runs the checked loop, preserving short-circuit evaluation and the source order of failures.

Compact enums can keep the discriminant in the map header. Compact records can keep fresh unmanaged scalars up to 32 bits inline, along with 64-bit integers whose high bit is clear. A projection that needs a field address materializes an ordinary shared cell. Binding a field to an existing cell preserves that cell. Eligible fresh scalar records start in the frame and acquire managed storage on paths exposing their identity. A last-use field projection can take the existing child reference from a unique map and leaf. A compatible fresh rebind can reuse a uniquely held record after evaluating the replacement fields.

A split planet can publish a versioned read-only parameter promise as a symbol in its object. Callers can omit a redundant lease when the linked object supplies that promise. Replacing it with an older or baseline object automatically restores the ordinary lease. Direct unsigned comparisons such as `i < a.len()` can also discharge repeated bounds checks in the guarded arm when its operations preserve both operands.

Constant scalar arrays and repeated literals can use packed backing for `i32`. Whole-program builds and isolated entry planets can also pack `f32`, `i64` and `f64`. The compiler traces nested indexed writes through local bindings, array construction and direct calls to select ordinary numeric rows at the corresponding allocation sites. A sequential fill can use leaves of up to 256 slots, so long scans resolve fewer tree branches. Sparse updates retain smaller leaves to limit the cost of detaching a shared row. Independent arrays of the same type remain eligible for packed storage. All readers accept either representation. Reads and writes preserve scalar bits, element identity and slice sharing. A unit-step loop with one eligible ordinary scalar assignment or compound update can write a leaf at a time when the map and the path to that leaf are unique. If those conditions stop holding, the checked loop resumes at the current index.

In an isolated native unit, an eligible packed repeat such as `[0; n]` with more than 32 elements initially stores one literal and its logical length. Taking an element reference or detaching a position creates storage for that position on demand. An ordinary fresh scalar write in such a unit can store its bits directly in a detached packed slot. Taking a reference to that slot materializes its cell. When a view copies an overridden position that must share identity, both views retain the same cell. Overlapping slices preserve shared element identities. A verified sequential writer can reuse the detached page for consecutive positions, including on an offset slice. Repeats with an effectful initializer still evaluate it once per element.

A short-lived ordinary array copy with a single indexed scalar write can keep the changed coordinates and value in local temporaries. Subsequent scalar reads compare their coordinates and load all other values from the source. This also applies to nested arrays. The proof requires that the source remains live and the copy is only observed through supported value reads.

Across straight-line scalar operations the compiler can reuse a nested array parent after its bounds check succeeds. For scalar types that always occupy cells, it can reuse the checked final address as well. A later read still loads the current value after a shared write. Rebinding a parent or changing an index invalidates the relevant traversal.

For string formatting with known integer and text operands, native code writes into a result buffer sized from the text lengths and the maximum decimal width of each integer type. An immediately consumed string slice can pass its checked byte pointer and length directly to a byte operation. UTF-8 boundary checks and index errors keep their source order.

These native storage decisions are made during LLVM emission. Use `vitac emit-llvm` to inspect the resulting representation and `--no-proofs` to compare it with managed lowering.

### Dense loop fusion and SIMD

Native compilation can fuse consecutive unit-step loops over the same range and generate SIMD for pointwise operations on frame-local dense `i32`, `usize`, `f32`, and `f64` arrays. An eligible loop may read and write several arrays at its current index. The compiler only removes integer arithmetic checks it can prove safe. Floating-point operations retain their IEEE behavior and evaluation order within each element. A later loop can consume the value that an earlier loop wrote at that index. The native fast path checks the full range before starting. A failed guard runs the original checked loops in order. Indirect indexing, shared writes, effects such as I/O, and potentially overflowing arithmetic retain their normal lowering.

### Experimental automatic parallelization

Build with `vitac -O2 --experimental-auto-parallel main.vita -o main` to enable automatic loop partitioning on up to eight CPUs. Write the loop normally. The compiler analyzes reads and writes in the checked loop body, including local scalar calculations, branches, and updates to multiple arrays. For example, it can split `out[i] = a[i] + b[i]` and use the result again later in the same iteration.

For a bounded range, direct accesses to element `i` belong to one partition. For indirect accesses to a writable array, workers claim each visited element before reading or writing. If two partitions touch the same such element, the compiler-generated code discards the staged changes and runs the original loop. Arithmetic and bounds errors also replay in source order. Managed i32 arrays and slices retain their copy-on-write behavior. Workers stage ordinary writes, and the caller commits only touched elements after joining. Dense arrays use temporary snapshots. These checks and temporary buffers have a cost. This path considers ranges of at least 8,192 iterations.

For a single disjoint store into a frame-local dense output, the dispatcher can skip the destination snapshot and write directly. This path requires an in-bounds interval and a replay-safe scalar value. If a launch only partially succeeds, joined workers and the sequential replay write identical bits.

Each parallel loop starts with a chunk count bounded by the trip count and CPU affinity. After a successful run the dispatcher samples monotonic elapsed time and estimates the iterations in a 500 µs chunk for the next invocation of that site. It stays within the existing two-to-eight chunk limit and uses the original checked loop when dispatch fails.

The analysis currently handles unit-step `usize` ranges, scalar expressions and local bindings, conditional blocks, and one-dimensional dense integer or managed i32 arrays. Calls with unknown effects, I/O, shared writes, and unrecognized updates to loop-carried scalars keep sequential execution. The specialized counting reductions have their own safety guards and thresholds. See the [range-count benchmark](benchmarks/auto-parallel/README.md) for measurement under a fixed CPU budget.

### Portable cross-compilation

Use `--target <triple>` with `-c`, `-S`, `emit-llvm`, or an executable build.
The supported portable targets are `aarch64-unknown-linux-gnu`,
`x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc`,
`x86_64-apple-darwin` and `aarch64-apple-darwin`.

```sh
vitac --target=aarch64-unknown-linux-gnu -c examples/hello.vita -o hello.o
vitac --target=aarch64-apple-darwin -S examples/hello.vita -o hello.s
```

Portable modules use the target's libc ABI for allocation, UTF-8 text and bytes,
numeric parsing and formatting, standard input/output and checked failure.
The compiler checks the complete reachable runtime closure before emitting
an artifact; unused functions imported from a planet do not require their
platform services.

- AArch64 GNU/Linux additionally supports file and directory services,
  file handles, process arguments and environment, clocks, secure entropy,
  recursive stack checks and binary128 math/formatting. It uses the AArch64
  glibc file metadata, flag and pthread layouts.
- macOS (Intel 10.15+ or Apple Silicon 11+) additionally supports standard
  streams, file and directory services, file handles, cwd and absolute paths,
  environment variables, process arguments and executable path, clocks, sleep
  and secure entropy. File metadata uses the Darwin inode64 layout and native
  open flags; exclusive directory/file publication uses the Darwin no-replace
  rename operation.
- Windows uses UCRT binary streams, a compatible line reader and variadic
  formatting entry points. The UTF-16 file, environment and process-argument
  bridges are not implemented.

Cross executable linking uses LLD and requires a matching target SDK and
compiler runtime. For Linux and macOS, `--sysroot <path>` selects the target
sysroot. For Windows, configure the MSVC/UCRT toolchain or pass a directory
containing the target's library files via `--sysroot`; the Clang target
compiler-rt builtins must also be installed. Process spawning, networking,
thread workers, split planets and C callbacks remain restricted to the
hosted x86-64 GNU/Linux target. Binary128 library operations need the
GNU/Linux runtime.

Object emission and LLVM verification are exercised on all five cross targets.
AArch64 integer overflow and hosted file, input, environment, time, entropy
and binary128 operations are exercised under QEMU at both optimization levels
when a glibc sysroot is available. To enable the hosted test, set
`VITA_AARCH64_SYSROOT` to its root and `VITA_AARCH64_LOADER_ROOT` to the
directory that contains the target `lib/ld-linux-aarch64.so.1`.
Windows and macOS executable runtime testing requires their corresponding
SDK and execution environment. Set `VITA_MACOS_SYSROOT` to a macOS SDK to
add Darwin executable linking to the cross-target file test.

### Self-hosted compiler stages and formatting

The [self-hosting tools](selfhost/README.md) include a lossless Vita lexer,
structural syntax tree, scalar parser, type checker, LLVM emitter and
formatter, written in Vita. Run `./selfhost/bootstrap.sh` to build the
first stage, compile the self-hosted core, and reproduce it again from its
own Vita source. The bootstrap checks that independent generations emit
byte-identical LLVM IR and produce byte-identical native executables. Set
`VITA_BOOTSTRAP_CORE` to a compatible reproduced core to build subsequent core
generations without Rust or Cargo. The core uses its own frontend and emitter
with Clang for native linking. It currently supports a checked integer, boolean
and immutable-string subset, including functions, branches, loops, shifts,
ranges, file reads, process arguments, local source imports, rectangular arrays,
non-generic typed structs, enums, classes and impls, generic functions,
single-subject matches and shared-binding semantics. The production compiler supplies
full-language features and optimization passes. Build `vitac-stage1` with
`vitac -O2 selfhost/src/compiler_main.vita -o vitac-stage1` for the separate
scalar frontend with IEEE floating-point operations, dynamic strings and
AST/checked-IR inspection.

Build `vitafmt` with `venus build vitafmt --release` or
`vitac -O2 selfhost/src/main.vita -o vitafmt`. `vitafmt --write`, `--check`,
`--tokens` and `--tree` expose formatting, the lossless lexer and syntax
layout roles. The formatter checks token preservation before writing files.

## Language

Use `//` for a line comment and `/* ... */` for a block comment. Block comments can span lines and nest inside each other.

```vita
#stdlib::io;

$original = 10;
$reading = original;
reading += 5;
io::writeln(original); // 10

$alias = original;
&alias = 20;
io::writeln(original); // 20
```

Declare a local with `$name = value;` or supply a type with `$name: T = value;`. Struct fields use `field` or `field: T`. Function, method and closure parameters use bare names, as in `fn double(n: i32)` and `|n: i32| n * 2`. A variant pattern such as `Result::Ok(value)` binds `value` within its match arm.

Binary `&` (AND), `^` (XOR), `|` (OR), `<<` (left shift) and `>>` (right shift) operate on two integers of the same type and return that type. Shifts check that the count is nonnegative and smaller than the bit width in every build mode. A left shift discards bits beyond the width, and a right shift sign-extends signed integers or zero-extends unsigned integers. Both operands are evaluated left to right. From tightest to loosest, arithmetic binds before shifts, then `&`, `^`, `|`, comparisons, equality, `&&` and `||`. For example, `flags & 4 == 4` tests whether bit 2 is set.

An array binding declared as `$values: i32[]` takes its current length from the assigned value and can be rebound to another `i32` array of a different length. A binding declared as `$values: i32[3]` or inferred from a three-element array literal requires length three. When the source length is known only at runtime, Vita checks it before rebinding. A successful check preserves element sharing. Assigning to a struct field declared as `T[]` can similarly replace it with a different-length array. Assigning an array row or writing through a shared array reference still preserves the existing shape. A statically known length mismatch is a compile error.

Use `$zeros: [i32; 10] = [0; 10];` for ten integers. In an expression, `[value; count]` evaluates the `usize` count once, then evaluates `value` for each slot in order. A zero count skips the initializer. Repeating a binding such as `[x; n]` shares the existing value in each slot, just like writing `[x, x, ...]`. A literal such as `[0; n]` gives each slot its own value.

In a type annotation, `[T; 10]` and `T[10]` both require ten elements. A `usize` binding can supply the extent in either spelling. For example, `$xs: [i32; n] = [0; n];` captures the value of `n` before evaluating the initializer. Every whole-array assignment to `xs` must match that captured length, even after `n` changes. Function parameter and return annotations capture their extents from the arguments at entry. A mismatch produces an array length error. Use `T[]` when each assignment should take its length from the value. For example, `[[i32; 3]; 2]` and `i32[2][3]` both describe two rows of three integers.

Multidimensional arrays are rectangular and have one element type. Dimensions are written outermost first, so `$samples: i32[2][3] = [[1, 2, 3], [4, 5, 6]];` declares two rows of three integers. Each `[]` takes its length from the assigned value. Sibling subarrays must have the same shape, including their inner dimensions. Vita rejects statically known mismatches and checks runtime shapes when constructing arrays, assigning to fixed dimensions, or replacing a subarray. Whole-array assignment can change dimensions declared with `[]`. Subarray replacement preserves the selected subarray’s existing shape. Zero-length dimensions are allowed.

Shared assignment to an array binding (`&b = source;`), an array field (`&obj.items = source;`) or a subarray (`&samples[0] = source;`) preserves the destination array's shape. Every alias of that array sees the replacement elements. References to its former elements and slices taken from the destination keep the cells they captured. The destination shares the new element cells with the source. Ordinary element assignment still detaches the written location. Vita rejects a shared assignment that would create a cycle in recursive data.

For a struct or enum, `&pos = next;`, `&player.pos = next;` and `&states[i] = next;` replace the whole value in the selected cell. Every alias of that cell sees the new fields or the new enum variant and payload. A reference previously taken to an individual field or payload still points to its original cell. The replacement must have the same type as the destination. Ordinary assignment to a name (`pos = next;`) rebinds that name, including when it names a parameter.

An empty slice changes only the sliced axis. Taking zero rows from a matrix with three columns gives a shape of zero rows and three columns, even through an `i32[][]` annotation. In a typed empty literal, trailing `[]` dimensions default to zero when the literal provides no length for them.

| Area | Implemented behavior |
| --- | --- |
| Scalars and text | Signed 32/64/128-bit integers, unsigned 32/64-bit integers, `usize`, `f16`, `bf16`, `f32`, `f64`, `f128`, `bool`, Unicode `char` and UTF-8 `str`. Numeric defaults are `i32`, `u32` and `f32`. Checked integer arithmetic and bounds checks survive native optimization. Floating arithmetic uses IEEE semantics. |
| Sharing | Declarations share a logical cell. Rebinding changes the binding. An ordinary update detaches its written location, and a shared update through `&` reaches other aliases. Calls and returned references preserve these rules. |
| Aggregates | Fixed-size and length-inferred rectangular arrays, checked runtime slices, element iteration, nested field/index updates, generic structs and enums, recursive data, `impl`, implicit receivers and constructors. Native slices reuse backing chunks. Constant `i32` arrays use packed data with sparse entries for materialized element references and detached writes. |
| Functions | Parameters written as `name: T` or `name`, function specialization from argument types, trailing-expression returns and closures with pipe-delimited parameters. A closure can capture, escape its declaring function, and be passed to another function. |
| Control flow | `?`/ `!?`/ `!` branches, conditional expressions, infinite and conditional loops, array iteration, `break`, `continue`, qualified enum patterns, literal patterns, OR patterns with `|`, and multi-subject matches with `(a, b) => { ... }`. A value-producing match must cover all input combinations. A `return` inside an `if` or match expression exits the enclosing function, method or closure. Only branches that continue supply a value to the expression. |
| Errors | `Result<D, E>` supports `Ok(value)` and `Err(error)` in constructors and match patterns. The qualified spellings `Result::Ok` and `Result::Err` also work. `result.unwrap()` returns the shared `Ok` payload or stops the program at the call site on `Err`. `is_ok()` and `is_err()` test the variant. `unwrap_or(default)` returns the `Ok` payload or the supplied default. Its argument is evaluated before the variant is tested. |
| Modules | Single and grouped imports, module-local functions and exported `@fn` functions/methods. `#a::b;` resolves `a/b.vita` relative to the importing file. `#stdlib::io;` exposes `io::write`, `io::writeln`, `io::read` and `io::readln`. Duplicate bindings, private access and import cycles receive diagnostics. |
| Storage | Last-use analysis releases owning locals on control-flow paths. Closures and returned values extend the lifetime of captured storage. Native text literals use frame storage when proven local and managed storage when they may escape. The independently checked `scalar-locals/v3` rule eliminates cell allocation for eligible private scalars, including in functions that use arrays or call other functions. For a local string with a fresh, unshared binding, the slot can hold the string descriptor directly. Its buffer follows the existing last-use and cleanup rules. Within a native compilation unit, `scalar-abi/v1` gives proven scalar call edges a by-value entry point, including calls in mutually recursive groups. Calls that need cell identity or shared writes can still use the managed entry point. Use `vitac proofs <file>` to inspect Checked IR rewrite certificates or `--no-proofs` to build the baseline. |

Floating-point remainder and user-defined resource cleanup are outside this implementation. A generic enum constructor needs enough context to determine every type parameter. Compiler nesting and specialization limits produce diagnostics. Logical indexing and slicing work on noncontiguous storage. Source syntax for a general logical pointer remains open in the language draft. The [implementation plan](docs/redesign-implementation.md) tracks the design milestones.

A function can collect arguments with `items: i32...` and convert mixed argument types with a mapping such as `items: str... => { String(m) => m, Integer(m) => str::format("{}", m) }`. See [variadic parameters](LANGUAGE.md#variadic-parameters) for a complete example.

### Primitive functions in `vitac`

Primitive functions are available without an import. Use a type name to construct a result and a dot to operate on a value.

| Types | Functions |
| --- | --- |
| `i32`, `i64`, `i128` | `T::parse(text)`, `T::from(value)`, `n.abs()`, `n.min(other)`, `n.max(other)` |
| `u32`, `u64`, `usize` | `T::parse(text)`, `T::from(value)`, `n.min(other)`, `n.max(other)` |
| `f16`, `bf16` (hosted) | `T::parse(text)`, `T::from(value)`, `x.abs()`, `x.sqrt()`, `x.is_nan()`, `x.is_finite()` |
| `f32`, `f64` | `T::parse(text)`, `T::from(value)`, `T::from_bits(bits)`, `x.to_bits()`, `x.abs()`, `x.sqrt()`, `x.is_nan()`, `x.is_finite()` |
| `f128` | `T::parse(text)`, `x.abs()`, `x.sqrt()`, `x.is_nan()`, `x.is_finite()` |
| `f16`, `bf16`, `f32`, `f64` (hosted) | `x.exp()`, `x.ln()`, `x.log2()`, `x.log10()`, `x.sin()`, `x.cos()`, `x.tan()`, `x.asin()`, `x.acos()`, `x.atan()`, `x.sinh()`, `x.cosh()`, `x.tanh()`, `x.floor()`, `x.ceil()`, `x.round()`, `x.trunc()`, `x.pow(y)`, `x.atan2(y)`, `x.hypot(y)` |
| `bool` | `bool::parse(text)` accepts `"true"` and `"false"` |
| `char` | `c.is_whitespace()` tests Unicode whitespace. `c.is_ascii_digit()` tests `'0'` through `'9'`. `char::from_ascii(value: usize)` accepts 0 through 127 and fails outside that range. `char::from_scalar(value: usize)` constructs a character from a Unicode scalar value and fails on surrogate code points or values above U+10FFFF. |
| `str` | `str::format(literal, ...)`, `s.trim()`, `s.lower()`, `s.upper()`, `s.contains(text)`, `s.byte_len()`, `s.char_count()`. `s.byte_at(index: usize)` returns one UTF-8 byte as a `usize` from 0 through 255 and fails if the index is out of bounds. `text[i]` returns a `char` and `text[from..to]` returns a `str`. Brackets count Unicode scalars from zero. `text[from..to]` excludes `to`, and `text[from..=to]` includes it. Arrays support both range forms with the same endpoint rules. Use `text.char_count()` for the scalar length. Iterate in the same order with `* ch: text { ... }`. `text.slice(from, to)` and `str::slice(text, from, to)` take UTF-8 byte offsets. Native code can read the original bytes directly when a scalar consumer uses the slice immediately. `str::replace(text, pattern, replacement)` replaces nonoverlapping literal matches and leaves the source unchanged for an empty pattern. `s.check_offset(offset: usize)` returns the original offset if it is at most the byte length and fails otherwise. |

`f32::from_bits(u32)` and `f64::from_bits(u64)` reinterpret IEEE encodings, preserving every bit including signed zero and NaN payloads. `x.to_bits()` returns the corresponding unsigned integer. The static forms `f32::to_bits(x)` and `f64::to_bits(x)` are equivalent.

String casing uses locale-independent Unicode mappings, so `"Straße".upper()` yields `"STRASSE"` and `"ΟΣ".lower()` yields `"ος"`. Both methods return a string and preserve the receiver.

Integer types expose checked conversions such as `i64::from(count)`. Conversions that cannot represent the input report integer overflow. The integer functions `checked_add`, `checked_sub`, `checked_mul`, `checked_div`, `checked_rem` and `checked_neg` return `Result<T, str>`. They report `Err` on overflow or division by zero, including the signed minimum divided by -1. Numeric loops use `* i: start..end` or `* i: start..=end`. Both endpoints are evaluated once. Endpoints have the same integer type, and the inclusive form can stop at the type's maximum value.

`T::parse` returns `Result<T, str>`. For example, `i32::parse("95").unwrap()` yields `95`. Numeric parsing consumes the entire decimal string. Floats accept a decimal point and a signed exponent. An invalid spelling or overflow yields `Err("invalid input")`. Use `trim()` to remove surrounding Unicode whitespace before parsing input. Integer `abs()` on the minimum signed value raises the usual overflow error.

```vita
#stdlib::io;
$name = "Vita";
$raw = " 42 ";
i32::parse(raw.trim()) => {
    Result::Ok(score) => io::writeln(str::format("{name} scored {score}")),
    Result::Err(reason) => io::writeln(reason),
};
```

Each `{}` takes the next positional expression. For example, `str::format("Hello {}", 122 + 1)` returns `"Hello 123"`. You can mix `{}` with named captures such as `{name}`. Placeholders are evaluated once each, from left to right. The compiler reports missing and unused arguments. Each value uses the same representation as `io::write`. Write `{{` and `}}` for literal braces. Ordinary string literals preserve braces verbatim. The returned string can be assigned, shared or returned from a function.

Hosted builds link the system math library. When linking emitted LLVM IR or objects that use floating-point square roots directly with Clang, add `-lm`.

Both length methods return `usize`. For example, `"ก".byte_len()` is 3 and `"ก".char_count()` is 1. The latter counts Unicode scalar values. `contains` searches for a substring, including embedded NUL characters.

### Calling C with an array

Import `#stdlib::c;` to pass a one-dimensional numeric array or slice to a C buffer function. In this example, save the Vita code as `demo.vita` and the C code as `ops.c`.

```vita
#stdlib::c;
#stdlib::io;
$a = [10, 20, 30];
$b = a;
c::write_buffer("increment_first", b);
io::writeln(b[0]); // 11
io::writeln(a[0]); // 10
$alias = a;
c::write_buffer("increment_first", &a);
io::writeln(alias[0]); // 11
```

```c
#include <stdint.h>
#include <stddef.h>

void vita_buffer_i32_increment_first(int32_t *data, size_t length) {
    if (length) data[0] += 1;
}
```

```sh
cc -shared -fPIC ops.c -o libops.so
./target/debug/vitac run demo.vita --c-lib ./libops.so
./target/debug/vitac demo.vita --c-lib ./libops.so --rpath '$ORIGIN' -o demo
./demo
```

The first argument is a string literal naming the operation. Export `vita_buffer_<element type>_<name>` with return type `void` and parameters `T *data, size_t length`. For `c::read_buffer`, declare the first parameter as `const T *data`. The library must follow this ABI and access the pointer only during the call and within the supplied element count. An empty array calls C with length zero. Supported Vita element types are `i32`, `u32`, `i64`, `u64`, `i128`, `usize`, `f32`, `f64` and `f128`. On the hosted target these correspond to the fixed-width integer types, signed `__int128`, `size_t`, `float`, `double` and IEEE binary128 (`__float128`).

Vita presents elements in index order. Read-only calls can borrow suitable packed storage directly. Writable calls use temporary storage and write back only elements whose final bits changed. Passing `b` detaches changed elements as for ordinary indexed assignment. Passing `&b` updates their shared cells. When several changed indices share one cell, writeback proceeds in ascending index order. A named slice supports both modes. To write through a slice expression directly, pass `&a[start..end]`.

### Calling C with text

With `#stdlib::c;`, use `c::text("name", input)` to pass a `str` to a C callback and receive a `str`. The name must be a string literal containing an ASCII C identifier. Use the same `--c-lib` option for interpretation and native builds as in the array example. A `c::text` callback can be optional. If its symbol is missing, Vita reports an error when execution reaches the call.

Native builds record the shared library's ELF SONAME if present, or its filename otherwise. The dynamic loader uses its normal library search paths. To ship a shared library beside the executable, pass `--rpath '$ORIGIN'` when building and keep both files together.

```c
#include <stddef.h>

const char *vita_text_echo(const char *data, size_t len, size_t *out_len) {
    *out_len = len;
    return data;
}
```

`c::text("echo", "Hello")` calls `vita_text_echo`. Both lengths are byte counts and either string can contain embedded NUL bytes. The callback must leave the input untouched and write the output length through `out_len`. It must return a non-null pointer even for an empty result. The result may alias the input and must remain readable until Vita copies it immediately after the call. Vita owns the copy. The library is responsible for releasing any memory it allocated for the result. Vita rejects a null result, an out-of-range length or invalid UTF-8 as a runtime failure. The library is trusted to supply readable memory for the complete reported result and may only access the input and length slot during the call.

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
    Result::Ok(name) => { io::writeln(name); },
    Result::Err(reason) => { io::writeln(reason); },
};
```

### Struct literals and capability classes

A struct literal can take its type from the surrounding declaration or name the type directly. These declarations each create a `Counter` with the same field value.

```vita
struct Counter { value: i32 }

$a: Counter = .{ value = 10 };
$b = Counter { value = 10 };
$c: Counter = Counter { value = 10 };
```

Explicit type annotations must agree with the literal's named type. Generic records can spell their arguments, as in `Pair<i32> { first = 3, second = 4 }`. In an `if` or loop condition, parentheses separate a named literal from the following block, as in `? (Counter { value = 10 }).value > 0 { ... }`.

A class declares instance methods. A signature ending in `;` requires an implementation. A method with a body supplies a default that `impl Record: Class` can inherit or override. An omitted return type in a class signature means unit. An implementation can inherit parameter and return annotations from the signature.

```vita
class Reset { fn run(); }
class Restore { fn run(); }

impl Counter: Reset { fn run() { .value = 0; } }
impl Counter: Restore { fn run() { .value = 10; } }

fn clear<T: Reset>(counter: T) { counter.run(); }
$counter = Counter { value = 5 };
Reset::counter.run();
Restore::counter.run();
clear(&counter);
```

An unqualified call such as `counter.run()` first selects the method declared in `impl Counter`, even when its body never accesses the receiver. Otherwise a unique class method is selected. When several classes supply that name, qualify the instance with the intended class. A generic parameter bound to a class can call its methods directly. Membership is explicit and checked at compile time. Export a class with `@class` to make its contract and methods available across modules. Use `@struct` or `@enum` to export a data type. A caller can name the type in an annotation, call its public associated functions, and match variants of an exported enum.

### Generic structs

```vita
struct Pair<T> { first: T, second: T }
impl Pair<T> {
    fn new(a: T, b: T) { .{ first = a, second = b } }
    fn first() -> T { .first }
}

$numbers = Pair::new(3, 4);
$names: Pair<str> = .{ first = "Ada", second = "Lin" };
```

Generic struct fields require type annotations. A constructor can infer type arguments from the values passed to it or from the expected result type. In `impl Pair<T>`, the header declares a fresh type parameter for that block. Parameters correspond to the struct’s slots by position, so `impl Pair<U>` also works. A same-named struct outside the block is shadowed in type-parameter uses. Concrete records follow the usual field-sharing rules.

### Recursive data in `vitac`

Enum variants can carry several values, for example `enum Entry { Empty, Pair(i32, str) }`. Construct one with `Entry::Pair(7, "seven")` and bind both positions with `Entry::Pair(number, text)` in a match. Use `_` for a position you do not need.

An enum payload or record field can refer to its own type or to another type in the same recursive group, including generic types. Every type in the group needs a way to construct a finite value. An enum variant can end the recursion, as can an empty array of children. Recursion that grows the type arguments at each step is rejected. Fields and payloads follow the usual cell-sharing rules.

```vita
enum List { End, Next(List) }

fn length(list: List) -> i32 {
    list => {
        List::End => 0,
        List::Next(tail) => 1 + length(tail),
    }
}

length(List::Next(List::Next(List::End)))  // 2
```

### Recursive functions in `vitac`

Functions can call themselves or each other. The compiler can infer a return type from a base case, a typed operand, or a function reached through the cycle. A function that falls through after its statements returns unit. If the cycle supplies no result-type information, give one function a return annotation to anchor inference. A recursive generic function keeps the same concrete type arguments on each recursive call.

```vita
fn fact(n: i32) {
    n == 0 ? { 1 }! { n * fact(n - 1) }
}

fact(6)  // 720
```

The redesign compiler checks expression nesting separately in each function and checks the available host stack while lowering calls. Hosted native code checks remaining stack space in recursive call cycles. The CLI interpreter reserves 128 MiB of stack by default and reports when it runs low. Use `vitac run <file> --stack-mib N` to select a different stack size. The maximum depth depends on the stack size and the work retained by each caller. By default `vitac run` runs without a practical step limit. Use `--fuel N` to bound execution.

## Hosted standard library

The [runtime](runtime/) ships with the compiler. Three private library planets implement its managed services. [core](runtime/core/) handles bytes and strings, [host](runtime/host/) handles the environment, networking, random bytes and clocks, and [concurrency](runtime/concurrency/) handles threads and synchronization. Each has a `venus.toml` and a `src/lib.vita`. From the workspace root, `venus build runtime_host` builds the host library. Running `venus check` or `venus build` inside its directory uses the same workspace and target directory. The [bootstrap functions](runtime/bootstrap/) use a scalar, by-value subset of Vita so that allocating and releasing cells and text can run before managed storage exists. Cargo compiles these functions while building the compiler, including on a fresh checkout. Their typed, allowlisted ABI operations lower to LLVM instructions or calls to the x86-64 GNU/Linux libraries. Both the interpreter and native backend use the Vita implementation for gathering a contiguous FFI buffer and writing changed elements back. Application programs cannot import the private runtime or access its address operations.

The [standard library](planets/) is a collection of Venus library planets. Each standard planet declares `namespace = "stdlib"` under `[project]` in its own `venus.toml` and has a `src/lib.vita` entry. For example, `#stdlib::math;` loads [the math planet](planets/math/src/lib.vita), and `math::gcd(48, 18)` returns 6. The hosted math planet also exports binary64 `pi()`, `e()`, `abs(x)`, `sqrt(x)` and the scientific functions listed in the floating-point method table, with the same names and argument order. Explicitly typed versions of the methods use suffixes `_f16`, `_bf16` and `_f32`; `abs_f128` and `sqrt_f128` are also provided. These methods use radians for angles, natural logarithms for `ln`, and halfway-away-from-zero rounding for `round`. The interpreter and native compiler use hosted floating-point math routines. The narrow-format square root computes the binary64 square root of the exact input with enough precision for a correctly rounded result in the declared format. Other narrow-format scientific methods evaluate the same binary64 host operation on exact widened inputs and round its result to the declared format. Transcendental functions inherit host libm accuracy and are not guaranteed correctly rounded relative to the mathematical function. Domain errors and overflow produce IEEE NaN or infinity as appropriate. Binary128 retains its existing primitive operations. Binary16 and bfloat16 are distinct 16-bit floating types with 10 and 7 fraction bits, respectively. They support decimal literals (for example `1.5f16` and `1.5bf16`), arithmetic, IEEE comparisons and classification, arrays, function arguments and returns, and printing and formatting. `f16::from(x)`, `bf16::from(x)`, `f32::from(x)`, and `f64::from(x)` explicitly convert among these four formats and from supported integers. Integer-to-float conversion rounds directly to the target format using round-to-nearest, ties-to-even, including an infinity if binary16 overflows. Each integer type also accepts these floating types with `T::from(value)`, truncating toward zero and checking the truncated value against the target range. NaN, infinity and out-of-range integral results fail with integer overflow. Binary128 conversions and C buffers for the two 16-bit types remain unsupported. Narrowing conversions, decimal literals, decimal parsing and arithmetic use round-to-nearest, ties-to-even. Arithmetic rounds each result to the declared format. Standard planets declare dependencies such as `string = { workspace = true }` under `[dependencies]`. Venus gets their paths from the root `[workspace.members]`, including when invoked inside a member. Run `venus build` inside a planet to compile its object. To add a standard module, create a library planet at `planets/<name>/` using this layout and list it in the root `venus.toml`.

Both `vitac` and Pulsar look for the planets in `../share/vita/stdlib` relative to the executable directory, then at the member paths in the compiler checkout’s root `venus.toml`. Set `VITA_STDLIB` to the directory containing the planets to select a different copy. When editing a standard-library planet in a Vita checkout, the analyzer resolves its imports against the members of that checkout, even when the extension ships its own stdlib. The source checkout uses the manifest namespace to select its standard planets. Changes there take effect on the next compile. A standalone tool with neither directory available uses the sources embedded at build time. The compiler provides the I/O and C interfaces and the private host operations used on x86-64 GNU/Linux.

```vita
#stdlib::{file, io, process};

fn main() {
    $source = file::read("venus.toml");
    io::write(source);
    $status = process::run("vitac", ["check", "src/main.vita"]);
    process::exit(status);
}
```

Use methods on values and class bounds on functions that accept several kinds of value. For example, this program splits a command line at literal spaces and checks the size of the resulting list.

```vita
#stdlib::{collections, io, string};

fn empty<T: collections::Sized>(items: T) -> bool { items.is_empty() }

$words = "echo hello".split(" ");
$items = collections::List::new(words);
io::writeln(empty(items));            // false
io::writeln(items.first().unwrap()); // echo
```

The following reads a two-byte packet header. `Buffer::new()` starts empty,
`Buffer::new(n)` starts with `n` zero bytes, and `with_capacity(n)` reserves space for an empty buffer.
A frozen view keeps its bytes when the buffer changes. Both `freeze()` and
`Bytes.slice(from, to)` share packed storage. Cursor reads and writes check the
remaining length and advance only on success.

```vita
#stdlib::bytes;

$packet = bytes::Buffer::with_capacity(2);
packet.push(1).unwrap();
packet.push(2).unwrap();
$reader = bytes::Cursor::new(packet.freeze());
print(reader.read_u16_be().unwrap()); // 258
```

| Module | Operations |
| --- | --- |
| `bytes` | Use `Bytes` for packed binary data, `Buffer` to build it, and `Cursor` to read or overwrite words in sequence. See the [byte view](planets/bytes/src/bytes.vita), [growable buffer](planets/bytes/src/buffer.vita), and [cursor](planets/bytes/src/cursor.vita) APIs. Existing functions such as `bytes::new(length)` and `bytes::write_u8(data, offset, value)` keep their value-returning behavior. |
| `collections` | `List`, `Stack`, `Queue`, `HashMap` and `Set` implement `Sized` with `len()` and `is_empty()`. Lists support `prepend`, `first`, `rest` and `reverse`. Stack and queue operations include push, pop, peek and length. Hash maps and sets support lookup, insertion, removal and length. |
| `encoding` | Encode and decode UTF-8, hex and Base64. The Base64 codec uses the standard alphabet and checks padding and unused bits. Decoders return a `Result` for invalid input. |
| `env` | Read with `get`, test with `has`, or modify the process environment with `set` and `unset`. `get` distinguishes a missing variable from an empty value. |
| `ffi` | Call C adapters through `text`, `read_buffer` and `write_buffer`. Check a callback identifier with `valid_symbol(name)`. The `c` module names remain available. |
| `file` | Read text or bytes, create or replace files, append, sync, open handles for incremental I/O, and list directories. Inspect and manage paths using the [file module](planets/file/src/lib.vita). |
| `iter` | Use `iter::Map::new(items, transform)` for a lazy indexed view. Its methods include `at(index)`, `fold(initial, combine)` and the operations from `collections::Sized`. `map_collect`, `filter` and `filter_list` yield lists. `fold` consumes an array and `fold_list` consumes a list. |
| `math` | Compute the greatest common divisor with `gcd(a: u64, b: u64)`. Two zero inputs give zero. |
| `mem` | `copy(value)` creates a fresh outer cell with shared child cells. `clone(value)` copies all reachable cells, preserving sharing among those copies. `same(left, right)` tests whether values refer to the same cell. |
| `net` | Resolve host names, use `TcpStream`, `TcpListener` and `UdpSocket` through their `Socket` capability, receive binary data, look up a bound port, and close socket handles. Check socket readiness with `poll` and use nonblocking TCP operations. |
| `path` | Construct a `path::Path` and call `parent()`, `basename()`, `extension()` or `stem()` for lexical path operations. Use `is_absolute` and `join` with Unix paths, and `relative(base, path)` with two canonical absolute paths. |
| `process` | Read arguments with `argc` and `arg`, read environment variables with `env`, locate executables with `which` and `executable`, write a line to stderr with `error`, and set the exit status with `exit`. `process::Command::new(program, arguments).run()` passes each string as one argument and waits for the child's exit status. `run_forwarded(program, start)` forwards the current arguments starting at an index. |
| `random` | Create a deterministic `random::Generator` from a seed and call `next()` to advance it. Obtain up to 1 MiB of OS-generated random bytes per call with `secure(count)` or `secure_hex(count)`. |
| `string` | Use `text.split(separator)` for a `str[]` of all parts. Split around the first delimiter with `before` and `after`, test or remove prefixes and suffixes, replace literal matches, and scan or slice using UTF-8 byte offsets. |
| `sync` | Create `sync::Atomic`, `sync::Mutex` or a bounded FIFO `sync::Channel` with `new(...)`. Atomic and Mutex implement `IntegerCell` with `load()`, `store(value)` and `add(delta)`. All three implement `Closeable`. Calling `close()` invalidates their shared runtime handle. |
| `thread` | Query the online processor count with `available()`. Use `parallel(worker, inputs)` to run a named worker on an i64 array or slice and join its results in order. |
| `time` | Read an `i64` nanosecond count with `now_ns()` (Unix epoch) or `monotonic_ns()` (elapsed-time measurements), construct a `Duration` with `from_seconds`, `from_milliseconds` or `from_nanoseconds`, sleep with `sleep_ns`, and format Unix seconds in UTC with `utc`. |

Hash maps and sets grow by splitting buckets along the bits of a caller-supplied `usize` hash. Each branch uses a 16-slot bitmap and stores only occupied children. A leaf with more than eight entries splits when any two stored hashes differ. Keys with identical hashes share a collision chain. Keys must support equality, and equal keys must hash consistently. Stored keys are copied. `hash_map(key_type, value_type, hash)` creates an empty map using the two arrays to infer key and value types. `set(items, hash)` inserts the supplied items. Normal method calls on stacks, queues, maps and sets preserve snapshots held by other bindings. Map and set updates share untouched buckets. A shared receiver such as `(&map).put(key, value)` publishes the update through aliases. The module-level mutating wrapper functions retain their shared-update behavior. Empty stack or queue reads and missing map keys return an error. Lists keep their structure when prepended to, and can still share element cells under Vita's shared-binding rules.

`iter::map(items, transform)` calls the transform on each access. `map_collect(items, transform, output_type)` transforms each input once in order. Its third argument is a typed array that supplies the element type even for empty inputs. `filter`, `filter_list` and all folds process inputs from first to last. The indexed `Map.fold` calls its transform and combiner directly for each item. When a loop rebinds its accumulator to a verified fresh scalar result and no other use needs that cell, the compiler can carry the scalar by value between iterations. An empty fold returns the original cell. The first step retains the original argument evaluation order, including any callback effects. Use `iter::fold_filtered(items, initial, predicate, combine)` or `mapped.fold_filtered(initial, predicate, combine)` to consume selected elements in one pass. For each item the mapped form runs the transform once, both forms run the predicate once, and the combiner runs immediately for accepted items.

The string replacement primitive scans non-overlapping matches and fills one output buffer. Immediate scalar consumers of UTF-8 slices, such as byte length, byte access, and string equality, can borrow the requested byte range while the backing stays alive. A partial slice that escapes still owns its data.

The bytes APIs store arbitrary binary data, including NUL and invalid UTF-8. Buffers store raw bytes, and hexadecimal encoding is available through the conversion APIs. TCP sends report the bytes written and may be partial. An empty TCP receive indicates EOF. A UDP receive consumes one datagram and reports an error if it exceeds the limit. Both receive operations accept limits from 1 byte to 1 MiB.

`net::tcp_try_accept(listener)`, `net::tcp_try_recv_hex(stream, limit)`, and `net::tcp_try_send_hex(stream, hex)` perform nonblocking TCP operations. A successful call returns an attempt. `net::tcp_would_block(attempt)` tests whether to wait for readiness and retry. `net::tcp_ready(attempt)` returns the accepted stream, received hex, or written byte count if ready. An empty receive is EOF, and a successful write may consume only part of the payload. Use the returned byte count to advance by twice that many hex characters. The ordinary `tcp_accept`, `tcp_recv`, and `tcp_send` operations still wait as needed.

On x86-64 GNU/Linux, `net::poll(socket, interest, timeout_ms)` waits for readiness on a registered TCP or UDP socket. Use `1` for readable, `4` for writable, or `5` for both. The timeout ranges from 0 to 2,147,483,647 milliseconds. A zero timeout checks immediately. A successful result is a bit mask, with zero for a timeout and flags `1` for readable, `4` for writable, `8` for a socket error, and `16` for hangup. EOF may appear as read readiness. An interrupted wait or invalid socket returns an error. Readiness is a snapshot and socket operations may still block if it changes before the operation.

`net::poll_many(sockets, interests, timeout_ms)` waits on parallel arrays with 1 to 1024 registrations in one kernel call. Its result is `[index, flags]` for the first ready entry in input order or `[-1, 0]` on timeout. Flag `32` identifies an invalid or closed socket at the returned index. `net::poll_set(entries, count, timeout_ms)` accepts the same registrations as NUL-terminated decimal handle and interest fields, with two fields per registration.

`net::poll_ready(sockets, interests, timeout_ms)` returns every ready entry from one poll as a flat `[index, flags, …]` array in input order. An empty array means the wait timed out. `net::poll_ready_set(entries, count, timeout_ms)` returns the same result and lets the caller reuse a registration string across waits. These variants also accept 1 to 1024 registrations per wait.

The synchronization constructors `atomic(initial)`, `mutex(initial)` and `channel(capacity)` return `Result<i64, str>`. Atomics expose `atomic_load`, `atomic_store`, `atomic_add` and `atomic_compare_exchange(handle, expected, value)`. The mutex-protected integer exposes `mutex_get`, `mutex_set`, `mutex_add` and `mutex_swap`. Add operations report signed overflow. Channels expose `send(handle, value)` and `try_receive(handle)`. A full send or empty receive returns an error without waiting for capacity or data.

`thread::parallel(worker, inputs)` snapshots the values in an i64 array or slice and returns one i64 result per input in the same order. An empty array returns an empty array. With N positive inputs the caller handles one and the runtime starts N−1 scoped threads. Supplying two or more scalar inputs directly, as in `thread::parallel(worker, 3, 7)`, is also supported. The worker must be a named function accepting and returning `i64`. A mapped variadic worker maps each input inside its own worker call. Workers can compute on local values, format strings, call helpers such as `string::slice` and use the synchronization APIs. The effect check follows calls through mappings and helper functions. The compiler rejects captures, console or process I/O, networking, FFI and nested parallel calls from workers. Both the reference interpreter and native builds may run the calls simultaneously. Pass shared integer state through a `sync` handle.

Use `file::try_read(path)` for fallible UTF-8 reads and `file::read_bytes(path)` for arbitrary bytes. Binary file reads and handle reads transfer raw octets without hex encoding; native builds adopt the runtime allocation directly into a managed buffer. `file::try_write(path, data)` atomically creates or replaces a file and preserves an existing file's mode. `file::try_append(path, data)` appends text and creates a missing file. New files use mode 0666 filtered by the process umask. `read`, `write` and `append` terminate with a diagnostic on failure. Use `sync(path)` to flush file data and metadata and `sync_dir(path)` to flush directory entries after creating or renaming files.

`file::open(path, mode)` returns a handle. Modes are `"read"`, `"write"`, `"append"` and `"create"`. The handle provides `read(count)` and `read_to_end()` for bytes, `write(str)`, `seek(offset)`, `sync()` and `close()`. Handle operations return `Result`. Close the handle when finished. `file::list_dir(path)` returns the UTF-8 basenames in filesystem order.

A child that cannot be launched returns status 127 if missing, or 126 on other launch failures. `process::terminal_width(fd)` returns the standard stream's width in columns, or zero when redirected. `process::run_with_status(program, arguments, label)` shows a spinner on an interactive stderr while a command runs. `process::run_with_progress(program, arguments, label, done, total)` positions the spinner on a horizontal track using the supplied completion count. Passing zero for both counts lets a cooperating child report progress through fd 3 on Linux. It receives an anonymous file named `vita-build-progress-v1` and writes a pair of little-endian 32-bit counts (completed, total) at offset zero. Until the child reports its total the display shows a spinner. Child output on the same terminal clears the animation and the exit status is preserved. Argument zero identifies the program. To pass guest arguments when interpreting, use `vitac run program.vita -- arg1 arg2`. In this mode `process::executable()` identifies the interpreter executable.

### Shipping prebuilt standard library objects

From the Vita root, run `venus build` then `cargo build --offline`. The root [Venus manifest](venus.toml) selects the library planets and sets `[build] target_dir = "target/venus"`. Venus writes each native object and its compilation receipt under `target/venus/debug/` and publishes the list of completed libraries in `target/venus/debug/objects.list`. Use `venus build --release` for optimized library objects. On a fresh checkout, first build a bootstrap `vitac` with `cargo build --offline -p vitac`. If Venus is in a sibling checkout, use `../venus/venus` for the Venus command.

Cargo bundles the listed x86-64 GNU/Linux objects as data in `vitac`. When building a Vita executable, the compiler checks the program and compares each standard planet's generated LLVM IR with its receipt. A matching object goes directly to the native linker. A changed module or generic specialization gets compiled normally. If both library profiles were packaged, the compiler prefers the requested optimization level. Otherwise the precompiled library retains its own build profile. The compiler can also bootstrap and compile from source when no objects have been published.

## Venus projects

Venus manages Vita project targets and local library dependencies. `venus add ../geometry` makes an exported function from the library available through `#geometry;`. Venus passes resolved project-scoped imports directly to the compiler. Standalone vitac and Pulsar resolve local and workspace dependencies from `venus.toml`, including on a fresh checkout. A local module with the same name as a dependency produces a diagnostic. Library-only source files can be checked with `vitac check lib.vita --lib` and compiled to a relocatable object with `vitac -c --lib lib.vita -o library.o`.

Venus invokes `vitac build <entry> --incremental <cache-dir> -o <target>`. This mode generates one native object per planet with instantiated functions and links those objects. Venus keeps the cache under `build/<profile>/incremental/`. After a source change the compiler rechecks the program and reuses objects whose generated LLVM IR and native toolchain inputs still match. Unchanged builds resolve the source imports, skip lowering and code generation, and reuse the linked output. A library object contains concrete functions emitted for that build. Consumers still need the Vita sources for type checking and generic specialization.

For executable builds, `vitac` supports [cross-planet link-time optimization and LLVM profile-guided optimization](docs/native-link-optimization.md).

## Editor support

[Pulsar](https://github.com/phosphorus-lab/pulsar#editor-integration) provides the Vita language servers, VS Code extension and Neovim setup. Run `pulsar lsp --semantic` for the compiler-backed language server. It uses this compiler’s analysis API for diagnostics, hover and Go to Definition. On calls to the private octet and storage operations, Go to Definition opens the operation in the Rust reference interpreter. On explicit built-in `Result::Ok` and `Result::Err` constructors it opens the compiler’s variant declaration.

For standalone Neovim syntax highlighting, register the file type with `vim.filetype.add({ extension = { vita = "vita" } })` in your Neovim config and run this from the Vita repository root:

```sh
nvim_config="${XDG_CONFIG_HOME:-$HOME/.config}/nvim"
mkdir -p "$nvim_config/syntax"
ln -s "$PWD/editors/nvim/syntax/vita.vim" "$nvim_config/syntax/vita.vim"
```

New Vita buffers use the active color scheme. In an open Vita buffer, run `:setlocal syntax=vita` to load the highlighter immediately.

## Benchmarks

The [native benchmark suite](benchmarks/native/README.md) compares Vita, C, and Rust executables on eight workloads and records checksums, wall time, peak RSS, and CPU counters.

## Development

```sh
cargo fmt --all --check
cargo test --offline --workspace
cargo clippy --offline --workspace --all-targets -- -D warnings
```

GitHub Actions runs the workspace checks on pull requests and pushes to `master`, then uploads a release-mode compiler and its SHA-256 checksum as a workflow artifact. Pushing a new version tag such as `v0.0.2` runs those checks on the tagged source and publishes the same files in GitHub Releases after they pass.

The native conformance tests verify LLVM IR with `opt`, compile with Clang at `-O0` and `-O2`, and compare native execution with the interpreter.

- [Vita language design](LANGUAGE.md) and [implementation milestones](docs/redesign-implementation.md)
- [Compiler architecture](DESIGN.md)
