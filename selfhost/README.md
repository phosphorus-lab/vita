# Vita self-hosting tools

The first self-hosted compiler component is the lossless lexical frontend in
`src/lexer.vita`. It evolved from Pulsar's Vita lexer and exposes UTF-8 byte
ranges, including comments and whitespace. `vitafmt` uses the same frontend
for formatting and verifies that every non-whitespace token retains its
original spelling and kind. The existing Rust parser and Checked IR compiler
remain the authoritative language implementation during bootstrap.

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
```

The formatter uses four-space indentation, normalized spacing and block
layout. Comments and quoted literals keep their spelling. Ambiguous operator
spacing remains conservative; lexical errors and unbalanced delimiters stop
formatting before any file write. `--write` and `--check` accept multiple
explicit paths.
