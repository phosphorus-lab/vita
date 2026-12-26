# Vita self-hosting tools

The bootstrap now includes a self-compiling Vita core. The production
compiler builds the first stage; the first stage compiles the core; the
core then compiles the same source and reproduces its own LLVM IR and native
executable. No production compiler is invoked during the self-compilation.

## Reproduce the compiler

From the repository root, with the production Vita compiler, Clang and LLVM
`opt` available:

```sh
./selfhost/bootstrap.sh
```

Once a compatible core is available, use it directly to build later generations
without Cargo, Rust or the production compiler:

```sh
VITA_BOOTSTRAP_CORE="$PWD/target/selfhost/vitac-stage3" ./selfhost/bootstrap.sh
```

This route uses the previous core and Clang to build stage two, then repeats
all fixed-point checks before publishing. The stage-one artifact is only built
by the initial bootstrap route. The seed must support the syntax and runtime
operations used by the new core source.

The script produces the following artifacts in `target/selfhost/` (an optional
output directory can be passed as its first argument):

| Artifact | Meaning |
| --- | --- |
| `core.vita` | The complete core compiler's bundled Vita source |
| `vitac-stage1` | Compiler built with the production compiler |
| `vitac-stage2` | Core compiler built with stage one |
| `stage2.ll` | LLVM IR emitted by stage two when it compiles itself |
| `vitac-stage3` | Core compiler linked from `stage2.ll` |
| `stage3.ll` | LLVM IR emitted by stage three for the same source |
| `vitac-stage4` | Core compiler linked from `stage3.ll` |

The bootstrap verifies both LLVM modules, compares the IR byte for byte and
compares stage-three and stage-four executables byte for byte. Stage two and
stage three emit the IR with an empty executable search path. Clang is only
needed by the external assembler/linker step. The source assembly script
concatenates unchanged Vita modules in a deterministic order with their
standard-library imports; it does not translate or generate compiler logic.

The core source lives in `core/common.vita` (lossless byte-offset lexer and
packet arena), `core/parser.vita`, `core/module_loader.vita`, `core/checker.vita`,
`core/methods.vita`, `core/generics.vita`, `core/emitter.vita`,
`core/cell_runtime.vita`, `core/aggregate_runtime.vita`, `core/main.vita`, and the shared
LLVM runtime source `src/stage_runtime.vita`.
The module loader resolves relative source imports, namespaces declarations
and checks export visibility before checking the whole program. The checker
finishes before the emitter writes IR. Scalar bindings use reference-counted
cells, including dynamic immutable strings. Rebinding, explicit shared
mutation, parameter grants and returned cells preserve shared-binding semantics.
Array and record cells hold reference-counted mappings of element and field
cells. Ordinary projected writes rebuild the captured mapping along the selected
path, retaining references to untouched members. Explicit shared writes replace
the captured cell in place, validate array shape and reject ownership cycles.
Slices retain their selected element cells. Aggregate destruction uses an
intrusive worklist so releasing a deep recursive value does not recurse on the
host stack. Concrete class implementations are expanded before checking; method
calls capture the receiver and produce an updated binding for ordinary writes.
Generic function instances are discovered from checked calls and checked once
per concrete type tuple. Recursive calls reuse the same instance; a recursive
call that changes its type specialization is rejected.
The emitter currently uses managed function arguments and results throughout,
releasing temporary references as they are consumed and local cells at function
exit. Scalar allocation elision remains to be implemented. Checked integer operations, shifts, UTF-8
boundaries and stack exhaustion retain their runtime checks.

Use the resulting core compiler without a production Vita compiler:

```sh
target/selfhost/vitac-stage3 check selfhost/examples/scalars.vita
target/selfhost/vitac-stage3 emit-llvm selfhost/examples/scalars.vita > scalars.ll
clang -O2 -pthread scalars.ll -o scalars
./scalars
```

The verified core supports `i32`, `i64`, `u32`, `u64`, `usize`, `bool` and
`str`, checked arithmetic, bitwise operations and shifts, scalar conversions,
functions and recursion, lexical bindings, conditional expressions, branches,
loops, inclusive/exclusive integer ranges, scalar output, positional string
formatting, UTF-8 byte operations, file reads and process arguments. It also
supports homogeneous rectangular arrays with fixed or runtime-determined
extents, repeat literals, both array type spellings, checked indices and
inclusive/exclusive slices, array iteration, and nominal non-generic structs
with explicitly typed fields, named/contextual construction, recursive types
through arrays and enums and ordinary/shared projected writes. It supports
non-generic `impl` blocks, implicit receivers, associated calls, class contracts,
defaults and overrides, explicit class qualification, non-generic enums with
payloads, single-subject matches with exhaustiveness checks for value-producing
matches, partial standalone matches, tail-match returns, and inferred
non-generic method return types. Unconstrained generic functions specialize
from inferred argument types, including arrays and recursive calls. Local
imports (`#name;`, `#directory::name;`) resolve to `.vita` files relative to the
importing file and expose public functions, structs, enums and classes through
the final path segment.
Repeated dependencies are linked once by their lexical path; cycles and
private calls are rejected. It targets hosted x86-64 GNU/Linux. It is a
fixed-point bootstrap compiler for this subset. The production compiler still
supplies the remaining language features, including floats, general function
parameter and field inference, named runtime dimensions in type annotations,
generic records and enums, generic impls and class bounds, alternative and
multi-subject match patterns, general block-valued match expressions, closures,
the complete standard library, general module resolution (including re-exports
and planet linking), and its optimization passes. Core aggregate storage uses a cell mapping and rebuilds
mappings on ordinary projected writes; packed storage and proof-directed
allocation elision remain to be ported. The core rejects unsupported syntax.

The release workflow packages `vitac-stage2-x86_64-unknown-linux-gnu` from the
reproduced stage-three executable with a SHA-256 checksum.

## Stage-one compiler

Build the first stage with the current production Vita compiler:

```sh
vitac -O2 selfhost/src/compiler_main.vita -o vitac-stage1
# Alternatively, inside selfhost/: venus build vitac-stage1 --release
# The workspace artifact is target/venus/release/vitafmt--vitac-stage1
```

The release workflow also packages the experimental compiler as
`vitac-stage1-x86_64-unknown-linux-gnu` with a SHA-256 checksum.

```sh
vitac-stage1 check selfhost/examples/scalars.vita
vitac-stage1 ast selfhost/examples/scalars.vita
vitac-stage1 ir selfhost/examples/scalars.vita
vitac-stage1 emit-llvm selfhost/examples/scalars.vita -o scalars.ll
vitac-stage1 -O2 selfhost/examples/scalars.vita -o scalars
./scalars
```

Stage one uses the lossless lexer in `src/lexer.vita`, an arena AST in
`src/syntax.vita`, scalar checking in `src/checker.vita`, and independent
LLVM emission in `src/codegen.vita`. Its build driver invokes Clang to
assemble/link the emitted IR and publishes output only after success.

The stage-one language subset includes `i32`, `i64`, `u32`, `u64`, `usize`,
`bool`, `f32`, `f64`, immutable UTF-8 strings (including dynamic construction,
formatting, slicing and byte access), local bindings, direct calls, typed
function signatures, recursion, conditional expressions, statement branches,
loops, ranges, loop control, returns, scalar output, file reads and process
arguments. Str values have reference-counted backing; strings are immutable
and ordinary rebinding retains scalar copy behavior. Stage one accepts the
bundled `io`, `file` and `process` imports and rejects general module loading,
managed arrays, records, enums, classes, generics, closures and explicit
shared mutation. The production compiler builds the richer stage-one source;
from there the bootstrap core can reproduce its own source independently.

## Formatter

Build the formatter with the current Vita compiler or Venus:

```sh
vitac -O2 selfhost/src/main.vita -o vitafmt
# Alternatively, from the Vita checkout root:
venus build vitafmt --release
# The workspace artifact is target/venus/release/vitafmt
```

```sh
vitafmt main.vita          # print formatted source
vitafmt --write main.vita  # format in place
vitafmt --check main.vita  # exit 1 when formatting differs
vitafmt --tokens main.vita # inspect token kinds and byte spans
vitafmt --tree main.vita   # inspect syntax groups and layout roles
```

`tree.vita` builds a lossless syntax tree with parent/group links, identifies
records, match groups, generic arguments and operator roles, and uses the
stage-one AST for precise operators when the source is in its grammar. Other
Vita syntax uses the structural tree and conservative formatting. Every
non-whitespace token retains its original spelling and kind; comments and
quoted literals retain their spelling. The formatter checks token equality
and delimiter balance before publishing output. `--write` and `--check`
accept multiple explicit paths.
