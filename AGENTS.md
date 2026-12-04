# Vita project guidance

- Keep all language/compiler work in `vita/`; `solitaos/` is a separate OS project.
- Read `README.md` for the implemented subset, `LANGUAGE.md` for proposed semantics, and `DESIGN.md` for longer-term architecture. Do not equate draft features with implemented support.
- Use Rust/Cargo. The foundation currently has no external crates; prefer offline builds and tests.
- Maintain the semantic Checked IR → LLVM IR → native pipeline. The reference interpreter executes Checked IR.
- Keep language-required checks in all build modes. Observations never justify unchecked assumptions.
- Explicitly reject unsupported language features. Do not silently introduce partial ownership, error-cleanup, or concurrency semantics.
- Changes to execution semantics need interpreter/native conformance coverage at both `-O0` and `-O2`. Native tests require Clang and LLVM `opt` on x86_64 Linux.
- Run `cargo fmt --check`, `cargo test --offline`, and `cargo clippy --offline --all-targets -- -D warnings` when validating changes.
- Update the implemented-subset documentation when capabilities change. Proof rules: `loop-bounds/v1` (`src/prove.rs`), `loop-successor/v1` (`src/successor.rs`), `param-const/v1` (`src/specialize.rs`); new rewrites need their own verifier and forged-certificate tests. The analysis runtime is `interpreter::observe`; its profiles are hints only.
