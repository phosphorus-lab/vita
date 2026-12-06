use std::process::{Command, Output};

#[path = "../../../tests/redesign_support/mod.rs"]
mod redesign_support;
use redesign_support::Scratch;

fn output(result: Output) -> Vec<u8> {
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

fn run_modes(source: &str) -> Vec<Output> {
    run_modes_with_baseline(source, false)
}

fn run_modes_with_baseline(source: &str, compare_baseline: bool) -> Vec<Output> {
    let scratch = Scratch::new();
    std::fs::write(scratch.0.join("test.vita"), source).unwrap();
    let vitac = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_vitac"))
            .args(args)
            .current_dir(&scratch.0)
            .output()
            .unwrap()
    };
    let mut results = vec![vitac(&["run", "test.vita"])];
    output(vitac(&["emit-llvm", "test.vita", "-o", "test.ll"]));
    output(
        Command::new("opt")
            .args(["-passes=verify", "-disable-output", "test.ll"])
            .current_dir(&scratch.0)
            .output()
            .unwrap(),
    );
    for mode in ["-O0", "-O2"] {
        for flags in [None, compare_baseline.then_some("--no-proofs")] {
            let args = [mode, "test.vita", "-o", "test-program"];
            let args = args.into_iter().chain(flags).collect::<Vec<_>>();
            output(vitac(&args));
            let run = Command::new(scratch.0.join("test-program"))
                .output()
                .unwrap();
            results.push(run);
            if !compare_baseline {
                break;
            }
        }
    }
    results
}

fn assert_output(source: &str, expected: &str) {
    for run in run_modes(source) {
        assert_eq!(output(run), expected.as_bytes());
    }
}

#[test]
fn text_search_and_slices_use_utf8_byte_offsets() {
    assert_output(
        r#"
        #stdlib::string;
        print("é".byte_at(0));
        print("é".byte_at(1));
        print("\0".byte_at(0));
        print(char::from_ascii(65));
        print(char::from_ascii(0) == '\0');
        print(char::from_ascii(127) > 'z');
        print(string::before("é::世界::z", "::"));
        print(string::before("abc", "x"));
        print(string::after("é::世界::z", "::"));
        print(string::after("abc", "x"));
        print(string::starts("éé", "é"));
        print(string::ends("abé", "é"));
        print(string::ends("é", "abé"));
        print(string::slice("aé世界", 1, 6));
        print(string::find_ascii("éz!", 1, "!z"));
        print(string::find_ascii("ézz", 0, "é"));
        print(string::find_control("é\0z", 1));
        print(string::find_control("éz", 0));
        print(string::ascii_byte(65));
        print(string::before("a\0b", "\0"));
        print(string::after("a\0b", "\0"));
        print(string::starts("\0é", "\0"));
        print(string::ends("é\0", "\0"));
        print(string::find_ascii("é\0!", 0, "\0"));
        print(string::ascii_byte(0) == "\0");
        print(string::before("abc", "") == "");
        print(string::after("abc", "") == "abc");
        print(string::strip_prefix("éabc", "é"));
        print(string::strip_suffix("abcé", "é"));
        print(string::strip_prefix("abc", "x"));
        print(string::replace("é::é::", "::", "/"));
        print(string::replace("aaaaa", "aa", "b"));
        print(string::replace("abc", "", "x"));
        "#,
        "195\n169\n0\nA\ntrue\ntrue\né\nabc\n世界::z\n\ntrue\ntrue\nfalse\né世\n2\n4\n2\n3\nA\na\nb\ntrue\ntrue\n2\ntrue\ntrue\ntrue\nabc\nabc\nabc\né/é/\nbba\nabc\n",
    );
}

#[test]
fn split_methods_return_indexable_arrays_and_preserve_empty_fields() {
    assert_output(
        r#"
        #stdlib::string;
        $line = " a é ";
        $parts: str[] = line.split(" ");
        print(parts.len());
        print(parts[0] == "");
        print(parts[1]);
        print(parts[2]);
        print(parts[3] == "");
        print("".split(",")[0] == "");
        print("x".split(",")[0]);
        print("aé世éb".split("é")[1]);
        print("aaaaa".split("aa")[2]);
        print("abc".split("").len());
        print("abc".split("")[0]);
        print("a\0b".split("\0")[1]);
        print(string::split("a b", " ")[1]);
        print("éz".starts("é"));
        print("éz".slice(2, 3));
        print("é::z".before("::"));
        print("é::z".after("::"));
        print("é::z".replace("::", "/"));
        "#,
        "4\ntrue\na\né\ntrue\ntrue\nx\n世\na\n1\nabc\nb\nb\ntrue\nz\né\nz\né/z\n",
    );
}

#[test]
fn string_replacement_handles_growing_shrinking_and_unchanged_owned_text() {
    assert_output(
        r#"
        #stdlib::string;
        fn make() -> str {
            $part = "éaé";
            str::format("{part}\0{part}")
        }
        fn replace() -> str { make().replace("missing", "x") }
        print(replace() == "éaé\0éaé");
        print(make().replace("é", ""));
        print(make().replace("a", "世界"));
        print(make().replace("é", "é") == make());
        print(make().replace("\0", "/"));
        print(str::replace("abc", "abc", "") == "");
        "#,
        "true\na\0a\né世界é\0é世界é\ntrue\néaé/éaé\ntrue\n",
    );
}

#[test]
fn temporary_string_slices_keep_the_source_alive_during_consumption() {
    assert_output(
        r#"
        #stdlib::string;
        fn owned() -> str { "aé世界z" }
        fn saved() -> str { owned().slice(1, 6) }
        $input = owned();
        print(input.slice(1, 6).byte_len());
        print(owned().slice(1, 9).char_count());
        print(str::slice(owned(), 1, 6).byte_at(2));
        print(owned().slice(1, 6).contains(owned().slice(3, 6)));
        print(str::slice(owned(), 1, 9).slice(2, 5).byte_len());
        print(input.slice(1, 3).contains({ &input = "changed"; "é" }));
        print(input);
        print(saved());
        "#,
        "5\n3\n228\ntrue\n3\ntrue\nchanged\né世\n",
    );
}

#[test]
fn byte_slice_consumers_preserve_operand_order_and_failures() {
    let source = r#"
        fn source() -> str {
            print("source");
            $text = "aé世界z";
            str::format("{text}")
        }
        fn next(label: str, value: usize) -> usize {
            print(label);
            value
        }
        print(source().slice(next("from", 1), next("to", 9))
            .slice(next("nested from", 2), next("nested to", 5))
            .byte_at(next("index", 1)));
        "#;
    for run in run_modes_with_baseline(source, true) {
        assert_eq!(
            output(run),
            "source\nfrom\nto\nnested from\nnested to\nindex\n184\n".as_bytes()
        );
    }

    for (source, expected_output, expected_error) in [
        (
            r#"print("é".slice(1, 2).byte_at({ print("index"); 9 }));"#,
            "",
            "invalid UTF-8 slice bounds",
        ),
        (
            r#"print("éz".slice(0, 2).byte_at({ print("index"); 2 }));"#,
            "index\n",
            "index out of bounds",
        ),
    ] {
        for run in run_modes_with_baseline(source, true) {
            assert_eq!(run.stdout, expected_output.as_bytes());
            assert!(!run.status.success());
            let stderr = String::from_utf8_lossy(&run.stderr);
            assert!(stderr.contains(expected_error), "{stderr}");
        }
    }
}

#[test]
fn path_helpers_respect_component_boundaries_and_root() {
    assert_output(
        r#"
        #stdlib::path;
        print(path::parent("file"));
        print(path::parent("/α///β/"));
        print(path::parent("/"));
        print(path::basename(""));
        print(path::basename("/α///β/"));
        print(path::basename("///"));
        print(path::relative("/usr/bin", "/usr/bins/work"));
        print(path::relative("/α/β", "/α"));
        print(path::relative("/a/b", "/"));
        print(path::relative("/", "/α"));
        print(path::relative("/α", "/α"));
        print(path::join("/α/", "β"));
        print(path::join("/α", "/β"));
        print(path::join("", "β"));
        print(path::is_absolute("/α"));
        print(path::is_absolute("α"));
        print(path::extension("/α/archive.tar.gz"));
        print(path::stem("/α/archive.tar.gz"));
        print(path::extension("/α/.profile"));
        print(path::stem("/α/.profile"));
        print(path::stem("file."));
        print(path::stem(".."));
        "#,
        ".\n/α\n/\n.\nβ\n/\n../bins/work\n..\n../..\nα\n.\n/α/β\n/β\nβ\ntrue\nfalse\ngz\narchive.tar\n\n.profile\nfile\n..\n",
    );
}

#[test]
fn invalid_text_arguments_fail_in_every_execution_mode() {
    for (expression, expected) in [
        (r#"string::slice("é", 1, 2)"#, "invalid UTF-8 slice bounds"),
        (
            r#"string::find_ascii("x", 2, "x")"#,
            "invalid search offset",
        ),
        (r#""".byte_at(0)"#, "index out of bounds"),
        (
            r#""é".byte_at(18446744073709551615)"#,
            "index out of bounds",
        ),
        ("char::from_ascii(128)", "invalid ASCII byte"),
        ("char::from_scalar(55296)", "invalid Unicode scalar value"),
        ("char::from_scalar(1114112)", "invalid Unicode scalar value"),
        (
            "char::from_scalar(18446744073709551615)",
            "invalid Unicode scalar value",
        ),
        (r#"str::slice("é", 1, 1)"#, "invalid UTF-8 slice bounds"),
        (
            r#""é".slice(1, 2).byte_len()"#,
            "invalid UTF-8 slice bounds",
        ),
        (r#"str::slice("é", 3, 2)"#, "invalid UTF-8 slice bounds"),
        (r#"str::slice("é", 0, 3)"#, "invalid UTF-8 slice bounds"),
        ("string::ascii_byte(128)", "invalid ASCII byte"),
    ] {
        for run in run_modes(&format!("#stdlib::string; print({expression});")) {
            let stderr = String::from_utf8_lossy(&run.stderr);
            assert!(!run.status.success(), "{expression} unexpectedly succeeded");
            assert!(stderr.contains(expected), "{stderr}");
        }
    }
}

#[test]
fn gcd_handles_zero_and_the_full_unsigned_range() {
    assert_output(
        r#"
        #stdlib::math;
        print(math::gcd(0, 0));
        print(math::gcd(0, 12));
        print(math::gcd(12, 0));
        print(math::gcd(48, 18));
        print(math::gcd(13, 7));
        print(math::gcd(18446744073709551615, 4294967295));
        "#,
        "0\n12\n12\n6\n1\n4294967295\n",
    );
}

#[test]
fn incremental_build_discovers_and_reloads_planet_source() {
    let work = Scratch::new();
    let root = work.0.join("stdlib");
    let dir = root.join("extra/src");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        root.join("extra/venus.toml"),
        "[project]\nname = \"extra\"\n[lib]\nsource_dir = \"src\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("lib.vita"),
        "#value; @fn get() -> i32 { value::get() }",
    )
    .unwrap();
    std::fs::write(
        work.0.join("main.vita"),
        "#stdlib::extra; print(extra::get());",
    )
    .unwrap();
    for n in [21, 42] {
        std::fs::write(
            dir.join("value.vita"),
            format!("@fn get() -> i32 {{ {n} }}"),
        )
        .unwrap();
        let run = |args: &[&str]| {
            output(
                Command::new(env!("CARGO_BIN_EXE_vitac"))
                    .current_dir(&work.0)
                    .env("VITA_STDLIB", &root)
                    .args(args)
                    .output()
                    .unwrap(),
            )
        };
        let expected = run(&["run", "main.vita"]);
        assert_eq!(expected, format!("{n}\n").as_bytes());
        for (opt, cache) in [("-O0", "debug-cache"), ("-O2", "release-cache")] {
            run(&["main.vita", opt, "--incremental", cache, "-o", "app"]);
            assert_eq!(
                output(Command::new(work.0.join("app")).output().unwrap()),
                expected
            );
        }
    }
}

#[test]
fn path_methods_preserve_lexical_path_operations() {
    assert_output(
        r#"
        #stdlib::path;
        $root: path::Path = path::Path::new("/srv");
        $tail = path::Path::new("data/é.tar.gz");
        $file = root.join(tail);
        print(file.is_absolute());
        $parent = file.parent();
        print(parent.as_str());
        print(file.basename());
        print(file.stem());
        print(file.extension());
        $relative = file.relative_to(root);
        print(relative.as_str());
        "#,
        "true\n/srv/data\né.tar.gz\né.tar\ngz\ndata/é.tar.gz\n",
    );
}
