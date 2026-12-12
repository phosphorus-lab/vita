use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "vitac-c-buffers-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).unwrap();
    }

    fn vitac(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_vitac"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn assert_success(output: Output) -> Vec<u8> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn assert_failure(output: Output, expected: &str) {
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{message}");
    assert!(message.contains(expected), "{message}");
}

#[test]
fn compiled_c_callbacks_match_interpreter_and_native_buffer_semantics() {
    let scratch = Scratch::new();
    scratch.write(
        "callbacks.c",
        r#"
        #include <assert.h>
        #include <math.h>
        #include <stdint.h>
        #include <stddef.h>

        void vita_buffer_i32_duplicate(int32_t *data, size_t len) {
            assert(len == 3 && data[0] == 7 && data[1] == 7 && data[2] == 7);
            data[0] = 11;
            data[1] = 22;
        }
        void vita_buffer_i32_readonly(const int32_t *data, size_t len) {
            assert(len == 3 && data[0] == 11 && data[1] == 22 && data[2] == 7);
        }
        void vita_buffer_i32_read_packed(const int32_t *data, size_t len) {
            assert(len == 2 && data[0] == 10 && data[1] == 20);
        }
        void vita_buffer_i32_unchanged(int32_t *data, size_t len) {
            assert(len == 1 && data[0] == 22);
            data[0] = 17;
            data[0] = 22;
        }
        void vita_buffer_i32_empty(int32_t *data, size_t len) {
            (void)data;
            assert(len == 0);
        }
        void vita_buffer_i32_increment(int32_t *data, size_t len) {
            assert(len == 2);
            data[0] += 1;
            data[1] += 2;
        }
        void vita_buffer_u64_large(uint64_t *data, size_t len) {
            assert(len == 1 && data[0] == UINT64_MAX);
            data[0] = UINT64_MAX - 1;
        }
        void vita_buffer_f32_write_zero(float *data, size_t len) {
            assert(len == 1 && data[0] == 0.0f && !signbit(data[0]));
            data[0] = -0.0f;
        }
        void vita_buffer_f32_read_zero(const float *data, size_t len) {
            assert(len == 1 && data[0] == 0.0f && signbit(data[0]));
        }
        "#,
    );
    std::fs::create_dir(scratch.0.join("shared libs")).unwrap();
    let library = "shared libs/libcallbacks.so";
    assert_success(
        Command::new("clang")
            .args([
                "-shared",
                "-fPIC",
                "-Wl,-soname,libcallbacks.so",
                "callbacks.c",
                "-o",
                library,
            ])
            .current_dir(&scratch.0)
            .output()
            .unwrap(),
    );
    scratch.write(
        "program.vita",
        r#"
        #stdlib::{c, ffi};
        struct Data { items: i32[2] }
        $cell = 7;
        $values = [cell, cell, cell];
        $snapshot = values;
        ffi::write_buffer("duplicate", values);
        ffi::read_buffer("readonly", values);
        print(values[0]); print(values[1]); print(values[2]); print(snapshot[0]);

        c::write_buffer("duplicate", &snapshot);
        print(cell); print(snapshot[0]); print(snapshot[1]); print(snapshot[2]);
        $unchanged = [cell];
        c::write_buffer("unchanged", unchanged);
        &cell += 1;
        print(unchanged[0]); print(values[0]); print(values[2]);

        $empty: i32[] = [];
        c::write_buffer("empty", empty);
        c::write_buffer("empty", &empty);
        c::read_buffer("empty", empty);
        print(empty.len());

        $data_items = [10, 20];
        $data: Data = .{items = data_items};
        $source = [9, 10, 20, 30];
        $slice = source[1..3];
        c::read_buffer("read_packed", slice);
        c::write_buffer("increment", &slice);
        print(source[1]); print(source[2]);
        $calls = 0;
        fn start(calls: i32) -> usize { &calls += 1; 1usize }
        c::write_buffer("increment", &source[start(calls)..3]);
        print(calls); print(source[1]); print(source[2]);
        c::write_buffer("increment", data.items);
        print(data.items[0]); print(data.items[1]); print(data_items[0]); print(data_items[1]);
        c::write_buffer("increment", &data.items);
        print(data.items[0]); print(data.items[1]);

        $wide = [18446744073709551615u64];
        c::write_buffer("large", &wide);
        print(wide[0]);
        $zero = [0.0f32];
        c::write_buffer("write_zero", zero);
        c::read_buffer("read_zero", zero);
        "#,
    );
    let expected =
        b"11\n22\n7\n7\n22\n22\n22\n22\n23\n11\n23\n0\n11\n22\n1\n12\n24\n11\n22\n10\n20\n12\n24\n18446744073709551614\n";
    assert_eq!(
        assert_success(scratch.vitac(&["run", "program.vita", "--c-lib", library])),
        expected
    );
    assert_success(scratch.vitac(&["emit-llvm", "program.vita", "-o", "program.ll"]));
    assert_success(
        Command::new("opt")
            .args(["-passes=verify", "-disable-output", "program.ll"])
            .current_dir(&scratch.0)
            .output()
            .unwrap(),
    );
    for args in [
        &[
            "build",
            "program.vita",
            "--c-lib",
            library,
            "-O0",
            "--rpath",
            "$ORIGIN/shared libs",
        ][..],
        &[
            "--c-lib",
            library,
            "program.vita",
            "-O2",
            "--rpath=$ORIGIN/shared libs",
        ],
    ] {
        assert_success(scratch.vitac(args));
        let output = Command::new(scratch.0.join("program"))
            .current_dir(std::env::temp_dir())
            .output()
            .unwrap();
        assert_eq!(assert_success(output), expected);
    }

    scratch.write(
        "missing.vita",
        r#"#stdlib::c; $values = [1]; c::write_buffer("missing", &values);"#,
    );
    assert_failure(scratch.vitac(&["run", "missing.vita"]), "--c-lib");
    assert_failure(
        scratch.vitac(&["run", "missing.vita", "--c-lib", library]),
        "vita_buffer_i32_missing",
    );
    assert_failure(
        scratch.vitac(&["build", "missing.vita", "--c-lib", library]),
        "vita_buffer_i32_missing",
    );
    assert_failure(
        scratch.vitac(&["build", "missing.vita"]),
        "vita_buffer_i32_missing",
    );
    assert_failure(
        scratch.vitac(&["--c-lib", library, "-c", "program.vita"]),
        "requires an executable build",
    );
}

#[test]
fn unsupported_c_buffer_calls_are_rejected() {
    let scratch = Scratch::new();
    for source in [
        r#"$a = [1]; c::read_buffer("valid", a);"#,
        r#"#stdlib::c; $a = [1]; $name = "valid"; c::read_buffer(name, a);"#,
        r#"#stdlib::c; $a = [1]; c::read_buffer("not-valid", a);"#,
        r#"#stdlib::c; c::read_buffer("valid", [true]);"#,
        r#"#stdlib::c; c::read_buffer("valid", [[1]]);"#,
        r#"#stdlib::c; c::write_buffer("valid", [1]);"#,
        r#"#stdlib::c; $a = [1]; c::unknown("valid", a);"#,
    ] {
        scratch.write("rejected.vita", source);
        let check = scratch.vitac(&["check", "rejected.vita"]);
        assert!(!check.status.success(), "unexpectedly accepted {source}");
    }
}

#[test]
fn c_text_copies_length_delimited_utf8_before_the_next_call() {
    let scratch = Scratch::new();
    scratch.write(
        "callbacks.c",
        r#"
        #include <assert.h>
        #include <stddef.h>
        #include <string.h>

        const char *vita_text_stage(const char *data, size_t len, size_t *out_len) {
            static char buffer[8];
            assert(data && len <= sizeof(buffer));
            memcpy(buffer, data, len);
            *out_len = len;
            return buffer;
        }

        const char *vita_text_alias(const char *data, size_t len, size_t *out_len) {
            *out_len = len;
            return data;
        }

        const char *vita_text_invalid(const char *data, size_t len, size_t *out_len) {
            (void)data;
            (void)len;
            *out_len = 2;
            return "\xc0\x80";
        }
        "#,
    );
    assert_success(
        Command::new("clang")
            .args(["-shared", "-fPIC", "callbacks.c", "-o", "libtext.so"])
            .current_dir(&scratch.0)
            .output()
            .unwrap(),
    );
    scratch.write(
        "text.vita",
        r#"
        #stdlib::{c, ffi};
        fn stage(input: str) -> str { ffi::text("stage", input) }
        $first = stage("ก\0x");
        print(stage(c::text("alias", "second")));
        print(first);
        print(c::text("alias", "").byte_len());
        print(ffi::valid_symbol("_callback_2"));
        print(ffi::valid_symbol(""));
        print(ffi::valid_symbol("9first"));
        print(ffi::valid_symbol("first\0tail"));
        print(ffi::valid_symbol("é"));
        "#,
    );
    let expected = "second\nก\0x\n0\ntrue\nfalse\nfalse\nfalse\nfalse\n".as_bytes();
    assert_eq!(
        assert_success(scratch.vitac(&["run", "text.vita", "--c-lib", "libtext.so"])),
        expected
    );
    assert_success(scratch.vitac(&["emit-llvm", "text.vita", "-o", "text.ll"]));
    assert_success(
        Command::new("opt")
            .args(["-passes=verify", "-disable-output", "text.ll"])
            .current_dir(&scratch.0)
            .output()
            .unwrap(),
    );
    scratch.write(
        "invalid.vita",
        r#"#stdlib::c; print(c::text("invalid", ""));"#,
    );
    let invalid = scratch.vitac(&["run", "invalid.vita", "--c-lib", "libtext.so"]);
    assert_eq!(invalid.status.code(), Some(70));
    assert_failure(invalid, "invalid text returned by C");
    for optimization in ["-O0", "-O2"] {
        assert_success(scratch.vitac(&[
            "build",
            "text.vita",
            "--c-lib",
            "libtext.so",
            "--rpath",
            "$ORIGIN",
            optimization,
        ]));
        assert_eq!(
            assert_success(Command::new(scratch.0.join("text")).output().unwrap()),
            expected
        );
        assert_success(scratch.vitac(&[
            "build",
            "invalid.vita",
            "--c-lib",
            "libtext.so",
            "--rpath",
            "$ORIGIN",
            optimization,
        ]));
        let invalid = Command::new(scratch.0.join("invalid")).output().unwrap();
        assert_eq!(invalid.status.code(), Some(70));
        assert_failure(invalid, "invalid text returned by C");
    }

    scratch.write(
        "missing.vita",
        r#"#stdlib::c; print(c::text("missing", ""));"#,
    );
    assert_failure(scratch.vitac(&["run", "missing.vita"]), "--c-lib");
    assert_failure(
        scratch.vitac(&["run", "missing.vita", "--c-lib", "libtext.so"]),
        "vita_text_missing",
    );
    for options in [
        vec!["-O0"],
        vec!["-O2", "--c-lib", "libtext.so", "--rpath=$ORIGIN"],
        vec![
            "-O2",
            "--incremental",
            "cache",
            "--c-lib",
            "libtext.so",
            "--rpath=$ORIGIN",
        ],
    ] {
        let mut args = vec!["build", "missing.vita", "-o", "missing"];
        args.extend(options);
        assert_success(scratch.vitac(&args));
        assert_failure(
            Command::new(scratch.0.join("missing")).output().unwrap(),
            "vita_text_missing",
        );
    }
}

#[test]
fn c_library_binaries_run_after_relocation() {
    let scratch = Scratch::new();
    scratch.write(
        "program.vita",
        r#"#stdlib::c; print(c::text("echo", "ready"));"#,
    );
    scratch.write(
        "echo.c",
        "#include <stddef.h>\nconst char *vita_text_echo(const char *p, size_t n, size_t *out) { *out = n; return p; }\n",
    );
    let staging = scratch.0.join("staging");
    std::fs::create_dir(&staging).unwrap();
    let library = staging.join("libecho.so");
    assert_success(
        Command::new("clang")
            .args(["-shared", "-fPIC", "echo.c", "-o"])
            .arg(&library)
            .current_dir(&scratch.0)
            .output()
            .unwrap(),
    );
    for (binary, options) in [("plain", vec![]), ("split", vec!["--incremental", "cache"])] {
        let mut args = vec![
            "program.vita",
            "-o",
            binary,
            "--c-lib",
            library.to_str().unwrap(),
        ];
        args.extend(options);
        assert_success(scratch.vitac(&args));
        let dynamic = assert_success(
            Command::new("readelf")
                .args(["-d", binary])
                .current_dir(&scratch.0)
                .output()
                .unwrap(),
        );
        let dynamic = String::from_utf8(dynamic).unwrap();
        assert!(dynamic.contains("[libecho.so]"), "{dynamic}");
        assert!(
            !dynamic.contains("RUNPATH") && !dynamic.contains("RPATH"),
            "{dynamic}"
        );
        args.extend(["--rpath", "$ORIGIN"]);
        assert_success(scratch.vitac(&args));
    }
    let relocated = scratch.0.join("relocated with spaces");
    std::fs::rename(&staging, &relocated).unwrap();
    for binary in ["plain", "split"] {
        let moved = relocated.join(binary);
        std::fs::rename(scratch.0.join(binary), &moved).unwrap();
        assert_eq!(
            assert_success(
                Command::new(moved)
                    .env_remove("LD_LIBRARY_PATH")
                    .current_dir(std::env::temp_dir())
                    .output()
                    .unwrap()
            ),
            b"ready\n"
        );
    }
}

#[test]
fn unsupported_c_text_calls_are_rejected() {
    let scratch = Scratch::new();
    for (source, diagnostic) in [
        (r#"c::text("valid", "");"#, "unknown function"),
        (r#"#stdlib::c; c::text("valid");"#, "takes"),
        (
            r#"#stdlib::c; $name = "valid"; c::text(name, "");"#,
            "string literal",
        ),
        (
            r#"#stdlib::c; c::text("not-valid", "");"#,
            "ASCII C identifier",
        ),
        (r#"#stdlib::c; c::text("valid", true);"#, "expected str"),
    ] {
        scratch.write("rejected.vita", source);
        assert_failure(scratch.vitac(&["check", "rejected.vita"]), diagnostic);
    }
}

#[test]
fn hosted_stdlib_runtime_links_alongside_external_c_callbacks() {
    let scratch = Scratch::new();
    scratch.write(
        "program.vita",
        r#"
        #stdlib::{c, process};
        print(process::argc());
        print(process::arg(1));
        print(c::text("std_arg", "okay"));
        "#,
    );
    scratch.write(
        "companion.c",
        r#"
        #include <stddef.h>
        const char *vita_text_std_arg(const char *text, size_t size, size_t *out) {
            *out = size;
            return text;
        }
        "#,
    );

    let native = |tool: &str, args: &[&str]| {
        assert_success(
            Command::new(tool)
                .args(args)
                .current_dir(&scratch.0)
                .output()
                .unwrap(),
        )
    };
    assert_failure(
        scratch.vitac(&["run", "program.vita", "--", "é"]),
        "vita_text_std_arg requires a C library",
    );
    native(
        "clang",
        &["-shared", "-fPIC", "companion.c", "-o", "libcompanion.so"],
    );
    let expected = "2\né\nokay\n".as_bytes();
    assert_eq!(
        assert_success(scratch.vitac(&[
            "run",
            "program.vita",
            "--c-lib",
            "./libcompanion.so",
            "--",
            "é",
        ])),
        expected
    );
    for mode in ["-O0", "-O2"] {
        for (stage, artifact) in [("-c", "program.o"), ("-S", "program.s")] {
            assert_success(scratch.vitac(&["program.vita", mode, stage, "-o", artifact]));
            native("clang", &[artifact, "companion.c", "-o", "program"]);
            assert_eq!(native("./program", &["é"]), expected);
        }
    }

    assert_success(scratch.vitac(&["emit-llvm", "program.vita", "-o", "program.ll"]));
    native("opt", &["-passes=verify", "-disable-output", "program.ll"]);
    let ir = std::fs::read_to_string(scratch.0.join("program.ll")).unwrap();
    assert!(ir.contains("declare extern_weak ptr @vita_text_std_arg("));
    assert!(ir.contains("ptr @__vita_std_arg("));
    native("clang", &["program.ll", "companion.c", "-o", "program"]);
    assert_eq!(native("./program", &["é"]), expected);

    scratch.write(
        "external.vita",
        r#"#stdlib::c; print(c::text("std_arg", "okay"));"#,
    );
    let ir = assert_success(scratch.vitac(&["emit-llvm", "external.vita"]));
    let ir = String::from_utf8(ir).unwrap();
    assert!(ir.contains("declare extern_weak ptr @vita_text_std_arg("));
    assert!(!ir.contains("@__vita_std_"));
}

#[test]
fn filesystem_source_cannot_import_the_bundled_host_interface() {
    let scratch = Scratch::new();
    scratch.write(
        "stdlib::process",
        r#"#stdlib::host; host::text("exit", "0");"#,
    );
    assert_failure(
        scratch.vitac(&["check", "stdlib::process"]),
        "stdlib/host.vita",
    );
}

#[test]
fn unreachable_optional_text_callback_does_not_require_a_native_library() {
    let scratch = Scratch::new();
    scratch.write(
        "optional.vita",
        r#"
        #stdlib::{c, process};
        ? process::argc() > 1 {
            print(c::text("missing", "a"));
        } ! {
            print("pure");
        }
        "#,
    );
    assert_eq!(
        assert_success(scratch.vitac(&["run", "--fuel", "1000", "optional.vita"])),
        b"pure\n"
    );
    for level in ["-O0", "-O2"] {
        assert_success(scratch.vitac(&["build", level, "optional.vita", "-o", "optional"]));
        let run = |extra: &[&str]| {
            Command::new(scratch.0.join("optional"))
                .args(extra)
                .output()
                .unwrap()
        };
        assert_eq!(assert_success(run(&[])), b"pure\n");
        let failure = run(&["c"]);
        assert_eq!(failure.status.code(), Some(2));
        assert_failure(failure, "vita_text_missing");
    }
}
