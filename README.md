# Vita v0.0.1

An experimental compiler foundation: source parsing and type checking, a small semantic Checked IR, a reference interpreter, and native compilation through LLVM IR.

Two frontends target Checked IR. `vitac` accepts the [redesigned language](docs/superpowers/specs/2026-12-03-vita-shared-bindings-design.md), including shared bindings. The `vita` binary runs the foundation syntax and its profile-guided proof experiments. The interpreter and LLVM emitter are shared.

Language/compiler work lives here. SolitaOS-specific work belongs in `../solitaos/`.

## Build and try it

Run these commands from `vita/`. The Rust crate has no external dependencies.

```sh
cargo build --offline
cargo run --offline -- --version
cargo run --offline -- check tests/fixtures/foundation/sum.vita
cargo run --offline -- run tests/fixtures/foundation/sum.vita
```

The interpreter prints `100` for the sum example. Compile the same program natively:

```sh
mkdir -p build
cargo run --offline -- emit-llvm tests/fixtures/foundation/sum.vita -o build/sum.ll
opt -passes=verify -disable-output build/sum.ll
cargo run --offline -- build tests/fixtures/foundation/sum.vita -o build/sum -O2
./build/sum
```

### Editor support with `vita-lsp`

`vita-lsp` serves redesigned `.vita` files over stdio. Hover shows variable and parameter types, function signatures, and comments immediately above declarations. Go to Definition follows scoped bindings, functions imported from other source files, and methods resolved by the checker. The server publishes the first syntax or type error encountered in each check. It reads unsaved edits to file-backed buffers, including open imports, and checks unnamed editor buffers in memory. Save an unnamed buffer to give its relative imports a project directory. When editing a Vita source checkout, both the language server and `vitac check` use the bootstrap checker and the native build’s per-module ABI signatures for `runtime/bootstrap/*.vita`. A generic expression with conflicting types across checked specializations has no single hover type.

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
./target/debug/vitac lex '$score: i32'
./target/debug/vitac check examples/readings.vita
./target/debug/vitac run examples/readings.vita
./target/debug/vitac examples/readings.vita -o readings
./readings
```

Declare a local with `$name = value;` or supply a type with `$name: T = value;`. Struct fields use `field` or `field: T`. Function, method and closure parameters use bare names, as in `fn double(n: i32)` and `|n: i32| n * 2`. A variant pattern such as `Result::Ok(value)` binds `value` within its match arm.

An array binding declared as `$values: i32[]` takes its current length from the assigned value and can be rebound to another `i32` array of a different length. A binding declared as `$values: i32[3]` or inferred from a three-element array literal requires length three. When the source length is known only at runtime, Vita checks it before rebinding. A successful check preserves element sharing. A statically known length mismatch is a compile error.

Multidimensional arrays are rectangular and have one element type. Dimensions are written outermost first, so `$samples: i32[2][3] = [[1, 2, 3], [4, 5, 6]];` declares two rows of three integers. Each `[]` takes its length from the assigned value. Sibling subarrays must have the same shape, including their inner dimensions. Vita rejects statically known mismatches and checks runtime shapes when constructing arrays, assigning to fixed dimensions, or replacing a subarray. Whole-array assignment can change dimensions declared with `[]`. Subarray replacement preserves the selected subarray’s existing shape. Zero-length dimensions are allowed.

Shared assignment to an array binding (`&b = source;`), an array field (`&obj.items = source;`) or a subarray (`&samples[0] = source;`) preserves the destination array's shape. Every alias of that array sees the replacement elements. References to its former elements and slices taken from the destination keep the cells they captured. The destination shares the new element cells with the source. Ordinary element assignment still detaches the written location. Vita rejects a shared assignment that would create a cycle in recursive data.

For a struct or enum, `&pos = next;`, `&player.pos = next;` and `&states[i] = next;` replace the whole value in the selected cell. Every alias of that cell sees the new fields or the new enum variant and payload. A reference previously taken to an individual field or payload still points to its original cell. The replacement must have the same type as the destination. Ordinary assignment to a name (`pos = next;`) rebinds that name, including when it names a parameter.

An empty slice changes only the sliced axis. Taking zero rows from a matrix with three columns gives a shape of zero rows and three columns, even through an `i32[][]` annotation. In a typed empty literal, trailing `[]` dimensions default to zero when the literal provides no length for them.

The example prints `20`, `25` and `65` on separate lines. It passes an array to a function, adjusts one reading, and matches a `Result<i32[], str>`. The caller can still read the original value at that index. Use `ir` to inspect Checked IR, `emit-llvm` for LLVM IR and `proofs` to see verified scalar allocation elision.

| Area | Executable redesign behavior |
| --- | --- |
| Scalars and text | Signed 32/64/128-bit integers, unsigned 32/64-bit integers, `usize`, `f32`, `f64`, `f128`, `bool`, Unicode `char` and UTF-8 `str`. Numeric defaults are `i32`, `u32` and `f32`. Checked integer arithmetic and bounds checks survive native optimization. Floating arithmetic uses IEEE semantics. |
| Sharing | Declarations share a logical cell. Rebinding changes the binding. An ordinary update detaches its written location, and a shared update through `&` reaches other aliases. Calls and returned references preserve these rules. |
| Aggregates | Fixed-size and length-inferred rectangular arrays, checked runtime slices, element iteration, nested field/index updates, generic structs and enums, recursive data, `impl`, implicit receivers and constructors. Native slices reuse backing chunks. Constant `i32` arrays use packed data with sparse entries for materialized element references and detached writes. |
| Functions | Parameters written as `name: T` or `name`, function specialization from argument types, trailing-expression returns and closures with pipe-delimited parameters. A closure can capture, escape its declaring function, and be passed to another function. |
| Control flow | `?`/ `!?`/ `!` branches, conditional expressions, infinite and conditional loops, array iteration, `break`, `continue`, qualified enum patterns and literal patterns. A value-producing match must cover all inputs. A `return` inside an `if` or match expression exits the enclosing function, method or closure. Only branches that continue supply a value to the expression. |
| Errors | `Result<D, E>` with `Result::Ok` and `Result::Err`. A function can handle a payload or return an error using `match`. |
| Modules | Single and grouped imports, module-local functions and exported `@fn` functions/methods. `#a::b;` resolves `a/b.vita` relative to the importing file. `#stdlib::io;` exposes `io::write`, `io::writeln`, `io::read` and `io::readln`. Duplicate bindings, private access and import cycles receive diagnostics. |
| Storage | Last-use analysis releases owning locals on control-flow paths. Closures and returned values extend the lifetime of captured storage. Native text literals use frame storage when proven local and managed storage when they may escape. Eligible scalar-only entry functions can eliminate cell allocation under the independently checked `scalar-locals/v1` rule. Use `--no-proofs` to emit or build the baseline. |

The hosted redesign target is x86-64 GNU/Linux. Cargo uses Clang and an archiver to compile the interpreter’s hosted runtime objects. Native builds use Clang, and native tests also use LLVM `opt`. Building is offline and requires no third-party Rust crates.

Floating-point remainder and user-defined resource cleanup are outside this implementation. A generic enum constructor needs enough context to determine every type parameter. Compiler nesting and specialization limits produce diagnostics. Logical indexing and slicing work on noncontiguous storage. Source syntax for a general logical pointer remains open in the language draft. The [implementation plan](docs/redesign-implementation.md) tracks the design milestones.

### Hosted standard library

The [runtime](runtime/) ships with the compiler. Three private library planets implement its managed services. [core](runtime/core/) handles bytes and strings, [host](runtime/host/) handles the environment, networking, random bytes and clocks, and [concurrency](runtime/concurrency/) handles threads and synchronization. Each has a `venus.toml` and a `src/lib.vita`. From the workspace root, `venus build runtime_host` builds the host library. Running `venus check` or `venus build` inside its directory uses the same workspace and target directory. The [bootstrap functions](runtime/bootstrap/) use a scalar, by-value subset of Vita so that allocating and releasing cells and text can run before managed storage exists. Cargo compiles these functions while building the compiler, including on a fresh checkout. Their typed, allowlisted ABI operations lower to LLVM instructions or calls to the x86-64 GNU/Linux libraries. Both the interpreter and native backend use the Vita implementation for gathering a contiguous FFI buffer and writing changed elements back. Application programs cannot import the private runtime or access its address operations.

The [standard library](planets/) is a collection of Venus library planets. Each standard planet declares `namespace = "stdlib"` under `[project]` in its own `venus.toml` and has a `src/lib.vita` entry. For example, `#stdlib::math;` loads [the math planet](planets/math/src/lib.vita), and `math::gcd(48, 18)` returns 6. Standard planets declare dependencies such as `string = { workspace = true }` under `[dependencies]`. Venus gets their paths from the root `[workspace.members]`, including when invoked inside a member. Run `venus build` inside a planet to compile its object. To add a standard module, create a library planet at `planets/<name>/` using this layout and list it in the root `venus.toml`.

Both `vitac` and `vita-lsp` look for the planets in `../share/vita/stdlib` relative to the executable directory, then at the member paths in the compiler checkout’s root `venus.toml`. Set `VITA_STDLIB` to the directory containing the planets to select a different copy. When editing a standard-library planet in a Vita checkout, the analyzer resolves its imports against the members of that checkout, even when the extension ships its own stdlib. The source checkout uses the manifest namespace to select its standard planets. Changes there take effect on the next compile. A standalone tool with neither directory available uses the sources embedded at build time. The compiler provides the I/O and C interfaces and the private host operations used on x86-64 GNU/Linux.

```vita
#stdlib::{file, io, process};

fn main() {
    $source = file::read("venus.toml");
    io::write(source);
    $status = process::run("vitac", ["check", "src/main.vita"]);
    process::exit(status);
}
```

| Module | Operations |
| --- | --- |
| `bytes` | Construct binary buffers from UTF-8, hex, byte values or a zero-filled length. Slice and concatenate buffers. Read and replace unsigned 8-, 16-, 32- and 64-bit words with checked offsets and explicit endianness for multi-byte values. Writes return a new buffer. |
| `collections` | Construct persistent lists with `list`, `list_prepend`, `list_first`, `list_rest`, `list_reverse` and `list_len`. Stack and queue operations include push, pop, peek and length. Hash maps and sets support lookup, insertion, removal and length. |
| `encoding` | Encode and decode UTF-8, hex and Base64. The Base64 codec uses the standard alphabet and checks padding and unused bits. Decoders return a `Result` for invalid input. |
| `env` | Read with `get`, test with `has`, or modify the process environment with `set` and `unset`. `get` distinguishes a missing variable from an empty value. |
| `ffi` | Call C adapters through `text`, `read_buffer` and `write_buffer`. Check a callback identifier with `valid_symbol(name)`. The `c` module names remain available. |
| `file` | Read UTF-8 files with `read`, create a new file with `create`, or atomically create or replace contents with `write`. Inspect paths with `exists`, `is_file`, `is_dir`, `cwd`, and `absolute`. Create, rename, publish, lock and remove paths using the [file module](planets/file/src/lib.vita). |
| `iter` | Use `map` for a lazy indexed view, `map_len` and `map_at` to inspect it, and `fold_map` to consume it. `map_collect`, `filter` and `filter_list` yield lists. `fold` consumes an array and `fold_list` consumes a list. |
| `math` | Compute the greatest common divisor with `gcd(a: u64, b: u64)`. Two zero inputs give zero. |
| `mem` | `copy(value)` creates a fresh outer cell with shared child cells. `clone(value)` copies all reachable cells, preserving sharing among those copies. `same(left, right)` tests whether values refer to the same cell. |
| `net` | Resolve host names, connect to or listen for TCP, bind and send UDP, receive binary data, look up a bound port, and close socket handles. Network operations are synchronous. |
| `path` | Compute `parent`, `basename`, `extension` and `stem` lexically. Use `is_absolute` and `join` with Unix paths, and `relative(base, path)` with two canonical absolute paths. |
| `process` | Read arguments with `argc` and `arg`, read environment variables with `env`, locate executables with `which` and `executable`, write a line to stderr with `error`, and set the exit status with `exit`. `run(program, arguments)` passes each string as one argument and waits for the child's exit status. `run_forwarded(program, start)` forwards the current arguments starting at an index. |
| `random` | Advance a deterministic generator with `next(state: u64)`. Obtain up to 1 MiB of OS-generated random bytes per call with `secure(count)` or `secure_hex(count)`. |
| `string` | Split around the first delimiter with `before` and `after`, test or remove prefixes and suffixes, replace literal matches, and scan or slice using UTF-8 byte offsets. |
| `sync` | Create `i64` atomics, mutex-protected integers and bounded FIFO channels. Use `close(handle)` to invalidate the handle. |
| `thread` | Query the online processor count with `available()`. Use `parallel(worker, first, second)` to run the same worker on two integers and receive the two results. |
| `time` | Read an `i64` nanosecond count with `now_ns()` (Unix epoch) or `monotonic_ns()` (elapsed-time measurements), convert integer durations with `seconds` and `milliseconds`, sleep with `sleep_ns`, and format Unix seconds in UTC with `utc`. |

Hash maps and sets use 16 buckets with collision chains and accept a caller-supplied hash from the key type to `usize`. Keys must support equality, and equal keys must hash consistently. Stored keys are copied. `hash_map(key_type, value_type, hash)` creates an empty map using the two arrays to infer key and value types. `set(items, hash)` inserts the supplied items. Stack, queue, map and set updates are visible through aliases. Empty stack or queue reads and missing map keys return an error. Lists keep their structure when prepended to, and can still share element cells under Vita's shared-binding rules.

`iter::map(items, transform)` calls the transform on each access. `map_collect(items, transform, output_type)` transforms each input once in order. Its third argument is a typed array that supplies the element type even for empty inputs. `filter`, `filter_list` and all folds process inputs from first to last.

The bytes APIs store arbitrary binary data, including NUL and invalid UTF-8. The current representation uses two ASCII hex digits per byte. TCP sends report the bytes written and may be partial. An empty TCP receive indicates EOF. A UDP receive consumes one datagram and reports an error if it exceeds the limit. Both receive operations accept limits from 1 byte to 1 MiB.

The synchronization constructors `atomic(initial)`, `mutex(initial)` and `channel(capacity)` return `Result<i64, str>`. Atomics expose `atomic_load`, `atomic_store`, `atomic_add` and `atomic_compare_exchange(handle, expected, value)`. The mutex-protected integer exposes `mutex_get`, `mutex_set`, `mutex_add` and `mutex_swap`. Add operations report signed overflow. Channels expose `send(handle, value)` and `try_receive(handle)`. A full send or empty receive returns an error without waiting for capacity or data.

`thread::parallel(worker, first: i64, second: i64)` returns `i64[2]` in argument order after both calls finish. The worker must be a named function accepting and returning `i64`. Workers can compute on local values, format strings, call helpers such as `string::slice` and use the synchronization APIs. The effect check follows calls through helper functions. The compiler rejects captures, console or process I/O, networking, FFI and nested parallel calls from workers. Both the reference interpreter and native builds may run the calls simultaneously. Pass shared integer state through a `sync` handle.

`file::read` reports an error for a missing file or invalid UTF-8. File I/O failures print a diagnostic and terminate the program. A child that cannot be launched returns status 127 if missing, or 126 on other launch failures. `process::terminal_width(fd)` returns the standard stream's width in columns, or zero when redirected. `process::run_with_status(program, arguments, label)` shows a spinner on an interactive stderr while a command runs. `process::run_with_progress(program, arguments, label, done, total)` positions the spinner on a horizontal track using the supplied completion count. Child output on the same terminal clears the animation and the exit status is preserved. Argument zero identifies the program. To pass guest arguments when interpreting, use `vitac run program.vita -- arg1 arg2`. In this mode `process::executable()` identifies the interpreter executable.

### Shipping prebuilt standard library objects

From the Vita root, run `venus build` then `cargo build --offline`. The root [Venus manifest](venus.toml) selects the library planets and sets `[build] target_dir = "target/venus"`. Venus writes each native object and its compilation receipt under `target/venus/debug/` and publishes the list of completed libraries in `target/venus/debug/objects.list`. Use `venus build --release` for optimized library objects. On a fresh checkout, first build a bootstrap `vitac` with `cargo build --offline -p vita-cli`. If Venus is in a sibling checkout, use `../venus/venus` for the Venus command.

Cargo bundles the listed x86-64 GNU/Linux objects as data in `vitac`. When building a Vita executable, the compiler checks the program and compares each standard planet's generated LLVM IR with its receipt. A matching object goes directly to the native linker. A changed module or generic specialization gets compiled normally. If both library profiles were packaged, the compiler prefers the requested optimization level. Otherwise the precompiled library retains its own build profile. The compiler can also bootstrap and compile from source when no objects have been published.

### Venus projects

Venus manages Vita project targets and local library dependencies. `venus add ../geometry` makes an exported function from the library available through `#geometry;`. Run `venus check` after checking out a project or editing its dependencies. A workspace stores each listed planet's direct imports under `<target_dir>/members/<member-path>/imports.map` using the workspace root’s target directory. Both `vitac` and `vita-lsp` look up the importing file's project there. Standalone projects use `<target_dir>/imports.map`. The default target directory is `build`. Maps under earlier `.venus/` layouts remain readable until Venus publishes a current map. A local module with the same name as a dependency produces a diagnostic. Library-only source files can be checked with `vitac check lib.vita --lib` and compiled to a relocatable object with `vitac -c --lib lib.vita -o library.o`.

Venus invokes `vitac build <entry> --incremental <cache-dir> -o <target>`. This mode generates one native object per planet with instantiated functions and links those objects. Venus keeps the cache under `build/incremental/<profile>/`. After a source change the compiler rechecks the program and reuses objects whose generated LLVM IR and native toolchain inputs still match. Unchanged builds resolve the source imports, skip lowering and code generation, and reuse the linked output. A library object contains concrete functions emitted for that build. Consumers still need the Vita sources for type checking and generic specialization.

### Primitive functions in `vitac`

Primitive functions are available without an import. Use a type name to construct a result and a dot to operate on a value.

| Types | Functions |
| --- | --- |
| `i32`, `i64`, `i128` | `T::parse(text)`, `n.abs()`, `n.min(other)`, `n.max(other)` |
| `u32`, `u64`, `usize` | `T::parse(text)`, `n.min(other)`, `n.max(other)` |
| `f32`, `f64`, `f128` | `T::parse(text)`, `x.abs()`, `x.sqrt()`, `x.is_nan()`, `x.is_finite()` |
| `bool` | `bool::parse(text)` accepts `"true"` and `"false"` |
| `char` | `c.is_whitespace()` tests Unicode whitespace. `c.is_ascii_digit()` tests `'0'` through `'9'`. `char::from_ascii(value: usize)` accepts 0 through 127 and fails outside that range. `char::from_scalar(value: usize)` constructs a character from a Unicode scalar value and fails on surrogate code points or values above U+10FFFF. |
| `str` | `str::format(literal)`, `s.trim()`, `s.contains(text)`, `s.byte_len()`, `s.char_count()`. `s.byte_at(index: usize)` returns one UTF-8 byte as a `usize` from 0 through 255 and fails if the index is out of bounds. `str::slice(text, from, to)` copies a checked half-open byte range with UTF-8 boundaries. `s.check_offset(offset: usize)` returns the original offset if it is at most the byte length and fails otherwise. |

`T::parse` returns `Result<T, str>`. Numeric parsing consumes the entire decimal string. Floats accept a decimal point and a signed exponent. An invalid spelling or overflow yields `Err("invalid input")`. Use `trim()` to remove surrounding Unicode whitespace before parsing input. Integer `abs()` on the minimum signed value raises the usual overflow error.

```vita
#stdlib::io;
$name = "Vita";
$raw = " 42 ";
i32::parse(raw.trim()) => {
    Result::Ok(score) => io::writeln(str::format("{name} scored {score}")),
    Result::Err(reason) => io::writeln(reason),
};
```

A format literal captures primitive values by name from the calling scope. Each value uses the same representation as `io::write`. Write `{{` and `}}` for literal braces. Ordinary string literals preserve braces verbatim. The returned string can be assigned, shared or returned from a function.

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
./target/debug/vitac demo.vita --c-lib ./libops.so -o demo
./demo
```

The first argument is a string literal naming the operation. Export `vita_buffer_<element type>_<name>` with return type `void` and parameters `T *data, size_t length`. For `c::read_buffer`, declare the first parameter as `const T *data`. The library must follow this ABI and access the pointer only during the call and within the supplied element count. An empty array calls C with length zero. Supported Vita element types are `i32`, `u32`, `i64`, `u64`, `i128`, `usize`, `f32`, `f64` and `f128`. On the hosted target these correspond to the fixed-width integer types, signed `__int128`, `size_t`, `float`, `double` and IEEE binary128 (`__float128`).

Vita presents elements in index order. Read-only calls can borrow suitable packed storage directly. Writable calls use temporary storage and write back only elements whose final bits changed. Passing `b` detaches changed elements as for ordinary indexed assignment. Passing `&b` updates their shared cells. When several changed indices share one cell, writeback proceeds in ascending index order. A named slice supports both modes. To write through a slice expression directly, pass `&a[start..end]`.

### Calling C with text

With `#stdlib::c;`, use `c::text("name", input)` to pass a `str` to a C callback and receive a `str`. The name must be a string literal containing an ASCII C identifier. Use the same `--c-lib` option for interpretation and native builds as in the array example.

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

The redesign compiler checks expression nesting separately in each function and checks the available host stack while lowering calls. Hosted native calls use the process stack. The interpreter reports a resource-limit diagnostic when it runs low on host stack or fuel. The maximum depth depends on the stack size and the work retained by each caller.

## Proved bounds-check elimination (`loop-bounds/v1`)

`build` and `emit-llvm` apply one verified rewrite by default: inside `for index in 0..S.len() { ... }`, a load `S[index]` from the same array or slice `S` drops its bounds-failure branch. This works because the loop index is immutable and below the captured length, slice bindings can't be reassigned, and array lengths are fixed. `src/prove.rs` proposes candidate sites. An independent `verify` then rebuilds every fact from the original Checked IR and accepts a certificate only if they all hold. Only accepted sites become `IndexProven`. Overflow checks, element stores, effects and control flow are unchanged.

## Proved overflow-check elimination (`loop-successor/v1`)

Inside any `for index in a..b { ... }`, the expression `index + 1` (type `usize`) cannot overflow, because `index < b <= usize::MAX`. `src/successor.rs` proposes these sites, and its `verify` rebuilds the facts from the IR: the site must be exactly `Local(index) + 1`, the index must be an immutable `usize`, and it must belong to an enclosing `for`. Accepted sites become `IncrementProven` and lower to `add nuw`. Other shapes (`i + 2`, `i - 1`, or locals outside a loop) keep their overflow check. `vita proofs` prints both kinds of certificate.

```sh
cargo run --offline -- proofs tests/fixtures/foundation/sum.vita     # list accepted certificates
cargo run --offline -- build tests/fixtures/foundation/sum.vita -o build/sum --no-proofs   # checked baseline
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
vita profile tests/fixtures/foundation/specialize.vita -o build/s.profile    # optional analysis runtime
vita proofs  tests/fixtures/foundation/specialize.vita --profile build/s.profile
vita build   tests/fixtures/foundation/specialize.vita --profile build/s.profile -o build/s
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

See [LANGUAGE.md](LANGUAGE.md) for the target v0.0.1 semantics and [DESIGN.md](DESIGN.md) for the longer-term compiler architecture.
