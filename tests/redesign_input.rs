#![cfg(all(target_arch = "x86_64", target_os = "linux"))]

mod redesign_support;

use redesign_support::Scratch;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use vita::interpreter::{self, Value};

#[test]
fn reads_lines_in_order() {
    let source = r#"
#stdlib::io;
fn echo() {
    io::readln() => {
        Result::Ok($line) => io::print(line),
        Result::Err($reason) => io::print(reason),
    };
}
io::print(1);
echo(); echo(); echo(); echo(); echo(); echo();
"#;
    let input = b"\n\xff\n\xf0\x9f\xa6\x80\0text\r\n\xed\xa0\x80\nlast\r";
    let expected = "1\n\ninvalid UTF-8\n🦀\0text\ninvalid UTF-8\nlast\r\nend of input\n";
    assert_input(source, Some(input), expected);
}

#[test]
fn reads_scalars_and_lines_from_the_same_stream() {
    let source = r#"
#stdlib::io;
fn next_character() -> Result<char, str> { io::read() }
fn next_line() -> Result<str, str> { io::readln() }
fn character() {
    next_character() => {
        Result::Ok($value) => io::print(value),
        Result::Err($reason) => io::print(reason),
    };
}
fn line() {
    next_line() => {
        Result::Ok($value) => io::print(value),
        Result::Err($reason) => io::print(reason),
    };
}
character(); character(); character(); character();
line(); character(); character(); line();
character(); character(); character();
"#;
    let input = b" \n\xc2\xa3\0\xe0\xa0\x80more\n\xe2\x82A\xff\r\n\xf4\x8f\xbf\xbf\xf0\x90";
    let expected = " \n\n\n£\n\0\nࠀmore\ninvalid UTF-8\nA\ninvalid UTF-8\n\u{10ffff}\ninvalid UTF-8\nend of input\n";
    assert_input(source, Some(input), expected);
}

#[test]
fn reports_read_failures() {
    let source = r#"
#stdlib::io;
io::read() => {
    Result::Ok($value) => io::print(value),
    Result::Err($reason) => io::print(reason),
};
io::readln() => {
    Result::Ok($value) => io::print(value),
    Result::Err($reason) => io::print(reason),
};
"#;
    // Linux rejects reading a directory descriptor with EISDIR.
    assert_input(source, None, "input error\ninput error\n");
}

#[test]
fn requires_import_and_rejects_arguments() {
    for source in [
        "io::read();",
        "io::readln();",
        "#stdlib::io; io::read(1);",
        "#stdlib::io; io::readln(1);",
    ] {
        assert!(vita::redesign::check(source).is_err(), "{source}");
    }
}

fn assert_input(source: &str, input: Option<&[u8]>, expected: &str) {
    let scratch = Scratch::new();
    let program = vita::redesign::check(source).unwrap();
    let mut reader: Box<dyn BufRead> = match input {
        Some(bytes) => Box::new(bytes),
        None => Box::new(BufReader::new(File::open(&scratch.0).unwrap())),
    };
    let (result, stdout) = interpreter::execute_with_input(&program, 1_000_000, &mut *reader);
    assert_eq!(result.unwrap(), Value::Unit);
    assert_eq!(stdout, expected);

    let llvm = scratch.0.join("test.ll");
    std::fs::write(&llvm, vita::llvm::emit(&program)).unwrap();
    assert!(
        Command::new("opt")
            .args(["-passes=verify", "-disable-output"])
            .arg(&llvm)
            .status()
            .unwrap()
            .success()
    );
    for optimization in ["-O0", "-O2"] {
        let binary = scratch.0.join("test");
        let compile = Command::new("clang")
            .arg(optimization)
            .arg(&llvm)
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        assert!(compile.status.success(), "{compile:?}");
        let stdin = if input.is_some() {
            Stdio::piped()
        } else {
            File::open(&scratch.0).unwrap().into()
        };
        let mut child = Command::new(binary)
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(input) = input {
            child.stdin.take().unwrap().write_all(input).unwrap();
        }
        let run = child.wait_with_output().unwrap();
        assert!(run.status.success(), "{run:?}");
        assert!(run.stderr.is_empty(), "{run:?}");
        assert_eq!(run.stdout, expected.as_bytes(), "{optimization}");
    }
}
