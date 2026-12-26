# Vita self-hosting tools

The bootstrap starts with the lossless lexical frontend in `src/lexer.vita`,
which evolved from Pulsar's Vita lexer. The syntax tree and compiler stages
are written in Vita too. The production Rust compiler builds these tools;
the stage-one compiler then parses, checks and emits code independently for
its supported language subset.

## Stage-one compiler

Build the self-hosted compiler with the current Vita compiler:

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

The pipeline is implemented in four Vita modules:

- `lexer.vita` and `syntax.vita` preserve token spans and build an arena AST.
- `checker.vita` resolves lexical bindings and function signatures and checks
  scalar types, control flow, returns and call arguments in the arena.
- `codegen.vita` lowers checked expressions and statements to LLVM IR with
  left-to-right evaluation, short-circuit control flow, checked integer
  arithmetic and a hosted Linux stack check. The build driver invokes Clang
  to assemble/link the emitted IR and publishes output only after success.

The supported stage-one subset includes `i32`, `i64`, `u32`, `u64`, `usize`,
`bool`, `f32`, `f64`, immutable UTF-8 `str` literals and value descriptors,
local bindings, direct calls, explicitly typed function signatures, recursion,
conditional expressions with single-expression arms, statement branches,
conditional/infinite loops, exclusive/inclusive integer ranges, loop control,
explicit and trailing-expression returns, and scalar printing. Integer
operations retain overflow and division checks. Ordinary scalar copies and
rebinding have the same visible value behavior as Vita; the subset exposes
no shared-cell identity or explicit shared mutation. Range induction values
are read-only in this stage.

The stage-one compiler targets hosted x86-64 GNU/Linux. It rejects general
module imports except `#stdlib::io;`, shared writes, managed arrays, records,
enums, classes, generics, closures, dynamic strings and other unimplemented
syntax. A program must define `fn main()` with no parameters and a unit
result; non-unit functions need an explicit return type. The stage-one
compiler does not yet compile its own source. The production compiler remains
responsible for that bootstrap until the subset grows to the compiler's full
source requirements.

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
