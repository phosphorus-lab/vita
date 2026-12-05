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
        output(vitac(&[mode, "test.vita", "-o", "test-program"]));
        let run = Command::new(scratch.0.join("test-program"))
            .output()
            .unwrap();
        results.push(run);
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
        #stdlib::text;
        print(text::before("é::世界::z", "::"));
        print(text::before("abc", "x"));
        print(text::after("é::世界::z", "::"));
        print(text::after("abc", "x"));
        print(text::starts("éé", "é"));
        print(text::ends("abé", "é"));
        print(text::ends("é", "abé"));
        print(text::slice("aé世界", 1, 6));
        print(text::find_ascii("éz!", 1, "!z"));
        print(text::find_ascii("ézz", 0, "é"));
        print(text::find_control("é\0z", 1));
        print(text::find_control("éz", 0));
        print(text::ascii_byte(65));
        print(text::before("a\0b", "\0"));
        print(text::after("a\0b", "\0"));
        print(text::starts("\0é", "\0"));
        print(text::ends("é\0", "\0"));
        print(text::find_ascii("é\0!", 0, "\0"));
        print(text::ascii_byte(0) == "\0");
        print(text::before("abc", "") == "");
        print(text::after("abc", "") == "abc");
        "#,
        "é\nabc\n世界::z\n\ntrue\ntrue\nfalse\né世\n2\n4\n2\n3\nA\na\nb\ntrue\ntrue\n2\ntrue\ntrue\ntrue\n",
    );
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
        "#,
        ".\n/α\n/\n.\nβ\n/\n../bins/work\n..\n../..\nα\n.\n",
    );
}

#[test]
fn invalid_text_arguments_fail_in_every_execution_mode() {
    for (expression, expected) in [
        (r#"text::slice("é", 1, 2)"#, "invalid UTF-8 slice bounds"),
        (r#"text::find_ascii("x", 2, "x")"#, "invalid search offset"),
        ("text::ascii_byte(128)", "invalid ASCII byte"),
    ] {
        for run in run_modes(&format!("#stdlib::text; print({expression});")) {
            let stderr = String::from_utf8_lossy(&run.stderr);
            assert!(!run.status.success(), "{expression} unexpectedly succeeded");
            assert!(stderr.contains(expected), "{stderr}");
        }
    }
}
