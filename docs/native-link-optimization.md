# Link-time and profile-guided optimization

`vitac` can optimize across Vita Planet boundaries when it links an x86-64 GNU/Linux executable. The compiler emits LLVM bitcode for each Planet and synthesizes the executable with LLD. `--lto` selects ThinLTO, as does `--lto=thin`. Use `--lto=full` to optimize the linked LLVM module as a whole.

```sh
vitac --lto -O2 --incremental build/cache app/main.vita -o build/app
```

Native profile-guided optimization uses LLVM instrumentation. Build with `--pgo-generate`, run the executable with representative inputs, merge the raw profiles with `llvm-profdata`, and rebuild with `--pgo-use`.

```sh
vitac --lto --pgo-generate -O2 --incremental build/cache app/main.vita -o build/app
LLVM_PROFILE_FILE='build/app-%m-%p.profraw' build/app representative-input
llvm-profdata merge build/app-*.profraw -o build/app.profdata
vitac --lto --pgo-use build/app.profdata -O2 --incremental build/cache app/main.vita -o build/app
```

Use a compatible Clang, LLVM profile runtime, and `llvm-profdata` for both builds. LTO also requires a compatible `ld.lld`. Set `LLVM_PROFILE_FILE` to control raw filenames at runtime. Alternatively, `--pgo-generate=<dir>` sets the default output directory. Relative directories are resolved from the running executable's working directory. The generation and use builds should use the same sources, optimization level, LTO mode, and options that affect code generation. Retrain when changes cause LLVM to report mismatched profile records.

These options can be used individually or together and apply to executable builds. Bundled standard Planet and runtime objects are rebuilt from their generated LLVM IR in these modes. A `--native-source` C companion is also compiled with Clang and participates in the selected modes. Explicit `--incremental` preserves the object cache across runs. Its keys include the LTO and PGO mode and the contents of the merged profile, so replacing a profile at the same path invalidates affected objects and the linked executable.

Vita still type-checks every build. Required bounds and overflow checks follow the same semantic rules under LTO and PGO.
