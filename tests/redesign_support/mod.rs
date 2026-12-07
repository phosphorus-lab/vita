// Each integration test binary uses a subset of the shared checks below.
#![allow(dead_code)]

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use vita::interpreter::{self, Value};

pub struct Scratch(pub PathBuf);
impl Scratch {
    pub fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "vita-redesign-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn assert_output(source: &str, expected: &str) {
    let program = vita::redesign::check(source).unwrap_or_else(|e| panic!("{e}\n{source}"));
    assert_program(&program, expected);
}
pub fn assert_program(program: &vita::Program, expected: &str) {
    assert_program_with_fuel(program, expected, 1_000_000);
}

pub fn assert_program_with_fuel(program: &vita::Program, expected: &str, fuel: u64) {
    assert_program_with_ir(program, expected, fuel, vita::llvm::emit(program));
}

pub fn assert_program_with_ir(program: &vita::Program, expected: &str, fuel: u64, ir: String) {
    let (value, mut printed) = interpreter::execute(program, fuel);
    match value.unwrap() {
        Value::Unit => (),
        value => printed.push_str(&format!("{value}\n")),
    }
    assert_eq!(printed, expected);
    let scratch = Scratch::new();
    let ll = scratch.0.join("test.ll");
    std::fs::write(&ll, ir).unwrap();
    assert!(
        Command::new("opt")
            .args(["-passes=verify", "-disable-output"])
            .arg(&ll)
            .status()
            .unwrap()
            .success()
    );
    for opt in ["-O0", "-O2"] {
        let bin = scratch.0.join("program");
        let clang = Command::new("clang")
            .arg(opt)
            .arg(&ll)
            .arg("-lm")
            .arg("-o")
            .arg(&bin)
            .output()
            .unwrap();
        assert!(
            clang.status.success(),
            "{}",
            String::from_utf8_lossy(&clang.stderr)
        );
        let run = Command::new(bin).output().unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8(run.stdout).unwrap(), expected);
    }
}
pub fn assert_error(source: &str) {
    assert!(
        vita::redesign::check(source).is_err(),
        "unexpected success: {source}"
    );
}

/// Compare the native failure (including its span and earlier output) with Checked IR.
pub fn assert_native_failure(program: &vita::Program, expected: vita::diagnostic::FailureKind) {
    let (result, stdout) = interpreter::execute(program, 10000);
    let Err(interpreter::RuntimeError::Failure { kind, span }) = result else {
        panic!("expected {expected:?}, got {result:?}");
    };
    assert_eq!(kind, expected);
    let scratch = Scratch::new();
    let ll = scratch.0.join("failure.ll");
    let exe = scratch.0.join("program");
    std::fs::write(&ll, vita::llvm::emit(program)).unwrap();
    for level in ["-O0", "-O2"] {
        let build = Command::new("clang")
            .arg(level)
            .arg(&ll)
            .arg("-lm")
            .arg("-o")
            .arg(&exe)
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let run = Command::new(&exe).output().unwrap();
        assert_eq!(run.status.code(), Some(70));
        assert_eq!(String::from_utf8(run.stdout).unwrap(), stdout);
        assert_eq!(
            String::from_utf8(run.stderr).unwrap(),
            kind.diagnostic_at(span, program.source_file(span))
        );
    }
}
