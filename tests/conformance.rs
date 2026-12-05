use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use vita::diagnostic::FailureKind;
use vita::interpreter::{self, RuntimeError};

fn result(source: &str) -> String {
    let program = vita::compile(source).unwrap();
    interpreter::run(&program, 100_000).unwrap().to_string()
}

#[test]
fn functions_arrays_slices_and_loops() {
    assert_eq!(result(include_str!("fixtures/foundation/sum.vita")), "100");
    assert_eq!(
        result(include_str!("fixtures/foundation/branches.vita")),
        "42"
    );
}

#[test]
fn integer_widths_and_signedness_are_explicit() {
    for name in [
        "i8", "i16", "i32", "i64", "u8", "u16", "u32", "u64", "isize", "usize",
    ] {
        assert_eq!(
            result(&format!(
                "fn main() -> {name} {{ return (12 + 3) * 2 - 5; }}"
            )),
            "25"
        );
    }
    assert_eq!(
        result("fn main() -> u64 { return 18446744073709551615; }"),
        "18446744073709551615"
    );
    assert_eq!(
        result("fn main() -> i64 { return -9223372036854775808; }"),
        "-9223372036854775808"
    );
    assert_eq!(result("fn main() -> i32 { return -7 / 3; }"), "-2");
    assert_eq!(result("fn main() -> i32 { return -7 % 3; }"), "-1");
}

#[test]
fn loop_bounds_are_captured_once() {
    assert_eq!(
        result(
            "fn main() -> i32 { let mut bound: usize = 4; let mut total: i32 = 0; for index in 0..bound { bound = 0; total = total + 1; } return total; }"
        ),
        "4"
    );
}

#[test]
fn lexical_scopes_and_shared_slice_aliases() {
    assert_eq!(
        result(
            "fn read(data: &[i32]) -> i32 { return data[0]; } fn main() -> i32 { let data: [i32; 1] = [9]; let view: &[i32] = &data; { let data: [i32; 1] = [2]; read(&data); } return read(view); }"
        ),
        "9"
    );
}

#[test]
fn empty_arrays_and_short_circuiting() {
    assert_eq!(
        result("fn main() -> usize { let data: [i32; 0] = []; return data.len(); }"),
        "0"
    );
    assert_eq!(
        result("fn main() -> bool { return true || (1i32 / 0 == 2); }"),
        "true"
    );
    assert_eq!(
        result("fn main() -> bool { return false && (1i32 / 0 == 2); }"),
        "false"
    );
}

#[test]
fn checked_failures_are_not_undefined_behavior() {
    let cases = [
        ("fn main() -> i8 { return 127 + 1; }", FailureKind::Overflow),
        ("fn main() -> u8 { return 0 - 1; }", FailureKind::Overflow),
        (
            "fn main() -> u64 { return 18446744073709551615 * 18446744073709551615; }",
            FailureKind::Overflow,
        ),
        (
            "fn main() -> i32 { return 1 / 0; }",
            FailureKind::DivisionByZero,
        ),
        (
            "fn main() -> i64 { return -9223372036854775808 / -1; }",
            FailureKind::Overflow,
        ),
        (
            "fn main() -> i64 { return -9223372036854775808 % -1; }",
            FailureKind::Overflow,
        ),
        (
            "fn main() -> i64 { let minimum: i64 = -9223372036854775808; return -minimum; }",
            FailureKind::Overflow,
        ),
        (
            "fn main() -> i32 { let data: [i32; 0] = []; return data[0]; }",
            FailureKind::Bounds,
        ),
    ];
    for (source, expected) in cases {
        let program = vita::compile(source).unwrap();
        assert!(
            matches!(interpreter::run(&program, 100_000), Err(RuntimeError::Failure { kind, .. }) if kind == expected),
            "{source}"
        );
    }
}

#[test]
fn evaluation_preserves_the_first_failure() {
    let source = "fn combine(left: i32, right: i32) -> i32 { return left + right; } fn main() -> i32 { let data: [i32; 0] = []; return combine(1 / 0, data[0]); }";
    let program = vita::compile(source).unwrap();
    assert!(matches!(
        interpreter::run(&program, 100_000),
        Err(RuntimeError::Failure {
            kind: FailureKind::DivisionByZero,
            ..
        })
    ));
}

#[test]
fn unsupported_and_ill_typed_programs_are_rejected() {
    let cases = [
        (
            "fn main() -> i32 { let value = 1; return value; }",
            "literal requires",
        ),
        ("fn main() -> i8 { return 128; }", "outside the range"),
        ("fn main() -> u8 { return -1; }", "outside the range"),
        (
            "fn main() -> i32 { let value: i32 = 1; value = 2; return value; }",
            "immutable",
        ),
        ("fn main() -> i32 { return true; }", "expected i32"),
        ("fn main() -> i32 { return missing; }", "out-of-scope"),
        (
            "fn main() -> i32 { { let value: i32 = 1; } return value; }",
            "out-of-scope",
        ),
        (
            "fn main() -> i32 { if true { return 1; } }",
            "not every path",
        ),
        ("fn main() -> i32 { return main(); }", "recursion"),
        (
            "fn first() -> i32 { return second(); } fn second() -> i32 { return first(); } fn main() -> i32 { return first(); }",
            "recursion",
        ),
        (
            "fn main() -> i32 { let data: [i32; 1] = [1]; data[0] = 2; data[0] }",
            "must be a `let mut` array",
        ),
        (
            "fn main() -> i32 { let data: [i32; 1] = [1]; let copy: [i32; 1] = data; return copy[0]; }",
            "array copying",
        ),
        (
            "fn fill(data: &mut [i32]) { } fn main() { let data: [i32; 1] = [1]; fill(&mut data); }",
            "cannot borrow immutable",
        ),
        (
            "struct Pair<T> { a: T } fn main() {}",
            "generics are not implemented",
        ),
        (
            "fn duplicate<Value>(value: Value) -> Value { let first: Value = value; value } fn main() {}",
            "use of moved value",
        ),
        (
            "fn add<Value: Copy>(value: Value) -> Value { value + value } fn main() {}",
            "scalar operands",
        ),
        (
            "fn copy<T: Copy>(v: T) -> T { v } fn pass<U>(v: U) -> U { copy(v) } fn main() {}",
            "must be constrained by `Copy`",
        ),
        (
            "fn f<T>(v: i32) -> i32 { v } fn main() -> i32 { f(1) }",
            "cannot infer every type parameter",
        ),
        (
            "fn f<T>(v: T) -> T { loop { let a: T = v; break; } v } fn main() {}",
            "every loop iteration",
        ),
        ("fn main<T>() -> i32 { 0 }", "main must not be generic"),
        (
            "fn f<T>(v: T) -> T { f(v) } fn main() -> i32 { f(1i32) }",
            "recursion",
        ),
        (
            "fn f<T: Ord>(v: T) -> T { v } fn main() {}",
            "only supported constraint",
        ),
        (
            "fn read(data: &[i32]) -> i32 { data[0] = 1; 0 } fn main() -> i32 { 0 }",
            "cannot assign through",
        ),
        (
            "fn pair(left: &mut [i32], right: &[i32]) { } fn main() { let mut data: [i32; 1] = [1]; pair(&mut data, &data); }",
            "mutably borrowed and used again",
        ),
        (
            "fn pair(left: &mut [i32], right: &mut [i32]) { } fn main() { let mut data: [i32; 1] = [1]; pair(&mut data, &mut data); }",
            "mutably borrowed and used again",
        ),
        (
            "fn main() { let mut data: [i32; 1] = [1]; let view: &[i32] = &data; }",
            "cannot be stored in bindings",
        ),
        (
            "fn main() { let mut data: [i32; 1] = [1]; let view: &mut [i32] = &mut data; }",
            "cannot be stored in bindings",
        ),
        (
            "fn main() { let mut data: [i32; 1] = [1]; data = [2]; }",
            "whole-array assignment",
        ),
        (
            "fn main() { let mut flags: [bool; 1] = [true]; flags[0] += true; }",
            "integer operands",
        ),
        (
            "fn main() -> bool { return true + false; }",
            "requires integer operands",
        ),
        ("fn main() -> i32 { return 1; return 2; }", "unreachable"),
        (
            "fn main() -> i32 { for index in 0..1 { 1 } return 0; }",
            "trailing expression",
        ),
        ("fn main() -> i32 { 1 2 }", "expected"),
        ("fn main() -> i32 { break; }", "outside of a loop"),
        ("fn main() { print(); }", "exactly one argument"),
        (
            "fn main() { let data: [i32; 1] = [1]; print(&data); }",
            "only integer and bool",
        ),
        (
            "fn main() -> i32 { let value: i32 = print(1i32); value }",
            "unknown function",
        ),
        ("fn print(value: i32) { } fn main() { }", "built-in"),
        ("fn main() -> i32 { continue; }", "outside of a loop"),
        ("fn main() -> i32 { loop { break; } }", "not every path"),
        ("fn main() -> i32 { loop { } return 1; }", "unreachable"),
        (
            "fn main() -> i32 { let value: i32 = 1; value += 1; value }",
            "immutable",
        ),
        ("fn main() -> i32 { var value: i32 = 1; value }", "let mut"),
        (
            "fn main() -> usize { let data: [i32; 1] = [1]; data.len }",
            "has no fields",
        ),
        (
            "struct Point { x: i32 } fn main() -> i32 { let p = Point { x: 1 }; p.x = 2; p.x }",
            "immutable",
        ),
        (
            "#[derive(Clone, Copy)] struct Point { x: i32, y: i32 } fn main() -> i32 { let p = Point { y: 1, x: 2 }; p.x }",
            "declaration order",
        ),
        (
            "#[derive(Clone, Copy)] struct Point { x: i32 } fn main() -> i32 { let p = Point { x: 1 }; p.x = 2; p.x }",
            "immutable",
        ),
        (
            "#[derive(Clone, Copy)] struct Point { x: i32 } fn main() -> i32 { let p = Point { x: 1 }; p.z }",
            "no field `z`",
        ),
        (
            "#[derive(Clone, Copy)] struct Wrap { data: [i32; 2] } fn main() { }",
            "only integer and bool",
        ),
        (
            "#[derive(Clone, Copy)] struct Point { x: i32 } fn main() -> Point { Point { x: 1 } }",
            "main must return",
        ),
        ("fn main() { let p: Missing = 1; }", "unknown type"),
        (
            "#[derive(Debug)] struct Point { x: i32 } fn main() { }",
            "only `#[derive(Clone, Copy)]`",
        ),
        (
            "enum E { A, B } fn main() -> i32 { match E::A { E::A => 1, } }",
            "non-exhaustive match; missing B",
        ),
        (
            "enum E { A, B } fn main() -> i32 { match E::A { E::A => 1, E::A => 2, E::B => 3, } }",
            "unreachable match arm",
        ),
        (
            "enum E { A, B } fn main() -> i32 { match E::A { _ => 1, E::B => 2, } }",
            "unreachable match arm",
        ),
        (
            "enum E { A } fn main() -> i32 { let e = E::C; 0 }",
            "no variant `C`",
        ),
        (
            "enum E { A(i32) } fn main() -> i32 { match E::A(1) { E::A(x, y) => x, } }",
            "has 1 field",
        ),
        (
            "fn f() -> Result<i32, u8> { Ok(1) } fn main() -> i32 { let v = f()?; v }",
            "same error type",
        ),
        (
            "fn f() -> Result<i32, u8> { Ok(1) } fn g() -> Result<i32, bool> { let v = f()?; Ok(v) } fn main() { }",
            "same error type",
        ),
        (
            "fn main() -> i32 { let r = Ok(1); 0 }",
            "needs a `Result` type",
        ),
        (
            "fn main() -> i32 { let v: i32 = 1; v? }",
            "requires a `Result`",
        ),
        ("enum E { A } fn main() -> E { E::A }", "main must return"),
        (
            "#[derive(Clone, Copy)] struct Point { x: i32 } fn main() { let p = Point { x: 1 }; print(p); }",
            "only integer and bool",
        ),
        (
            "struct R { v: i32 } impl Drop for R { fn drop(self) {} } fn take(r: R) {} fn main() { let a = R { v: 1 }; take(a); take(a); }",
            "use of moved value `a`",
        ),
        (
            "struct R { v: i32 } impl Drop for R { fn drop(self) {} } fn take(r: R) {} fn main() { let a = R { v: 1 }; take(a); print(a.v); }",
            "use of moved value `a`",
        ),
        (
            "struct R { v: i32 } impl Drop for R { fn drop(self) {} } fn take(r: R) {} fn main() { let a = R { v: 1 }; for i in 0..2 { take(a); } }",
            "moved in every loop iteration",
        ),
        (
            "struct R { v: i32 } impl Drop for R { fn drop(self) {} } fn take(r: R) {} fn main() { let a = R { v: 1 }; if true { take(a); } print(a.v); }",
            "use of moved value `a`",
        ),
        (
            "#[derive(Clone, Copy)] struct R { v: i32 } impl Drop for R { fn drop(self) {} } fn main() {}",
            "cannot implement `Drop`",
        ),
        (
            "enum E { A } impl Drop for E { fn drop(self) {} } fn main() {}",
            "only supported for structs",
        ),
        (
            "struct R { v: i32 } impl Drop for R { fn drop(self) { let x = self; } } fn main() {}",
            "cannot be moved out of a destructor",
        ),
        (
            "struct R { v: i32 } impl Drop for R { fn drop(self) {} } fn make() -> R { R { v: 1 } } fn main() { make(); }",
            "discarding a value with a destructor",
        ),
        (
            "struct R { v: i32 } impl Drop for R { fn drop(self) {} } fn dup<T: Copy>(v: T) -> T { v } fn main() { let a = dup(R { v: 1 }); }",
            "is not `Copy`",
        ),
        (
            "struct R { v: i32 } impl Drop for R { fn drop(self) {} } fn f(a: R, b: i32) -> Result<i32, u8> { Ok(b) } fn g() -> Result<i32, u8> { let r = R { v: 1 }; let x = f(r, f(R { v: 2 }, 1)?)?; Ok(x) } fn main() {}",
            "`?` after moving",
        ),
        (
            "struct R { v: i32 } impl Clone for R { fn drop(self) {} } fn main() {}",
            "only `impl Drop for Type`",
        ),
    ];
    for (source, message) in cases {
        let error = vita::compile(source).unwrap_err();
        assert!(
            error.message.contains(message),
            "expected {message:?}, got {error}: {source}"
        );
    }
}

#[test]
fn implicit_returns_use_the_final_expression() {
    assert_eq!(result("fn main() -> i32 { 7 }"), "7");
    assert_eq!(
        result("fn main() -> i32 { let value: i32 = 2; value * 3 }"),
        "6"
    );
    assert_eq!(
        result(
            "fn pick(flag: bool) -> u8 { if flag { 1 } else if false { 2 } else { 3 } } fn main() -> u8 { pick(false) }"
        ),
        "3"
    );
    assert_eq!(result("fn main() -> i32 { if true { return 4; } 5 }"), "4");
    assert_eq!(result("fn main() -> i32 { { 9 } }"), "9");
}

#[test]
fn loops_and_compound_assignment() {
    assert_eq!(
        result(
            "fn main() -> i32 { let mut total: i32 = 1; total += 4; total *= 3; total -= 1; total /= 2; total %= 4; total }"
        ),
        "3"
    );
    assert_eq!(
        result(
            "fn main() -> u32 { let mut count: u32 = 0; while count < 5 { count += 1; } count }"
        ),
        "5"
    );
    assert_eq!(
        result(
            "fn main() -> u32 { let mut count: u32 = 0; loop { count += 1; if count == 7 { break; } } count }"
        ),
        "7"
    );
    assert_eq!(
        result(
            "fn main() -> u32 { let mut total: u32 = 0; for index in 0..10 { if index % 2 == 0 { continue; } total += 1; } total }"
        ),
        "5"
    );
    assert_eq!(result("fn main() -> i32 { loop { return 3; } }"), "3");
    assert_eq!(
        result(
            "fn main() -> usize { let mut found: usize = 99; for index in 0..10 { if index == 4 { found = index; break; } } found }"
        ),
        "4"
    );
}

#[test]
fn mutable_arrays_and_exclusive_slices() {
    assert_eq!(result(include_str!("fixtures/foundation/sort.vita")), "15");
    assert_eq!(
        result(
            "fn main() -> i32 { let mut data: [i32; 3] = [1, 2, 3]; data[1] = 7; data[2] += data[1]; data[0] + data[2] }"
        ),
        "11"
    );
    assert_eq!(
        result(
            "fn bump(data: &mut [u8]) { for index in 0..data.len() { data[index] += 1; } } fn total(data: &[u8]) -> u8 { data[0] + data[1] } fn main() -> u8 { let mut data: [u8; 2] = [4, 5]; bump(&mut data); bump(&mut data); total(&data) }"
        ),
        "13"
    );
}

#[test]
fn print_writes_values_in_order() {
    let program =
        vita::compile("fn main() -> i32 { for index in 0..3 { print(index); } print(false); 7 }")
            .unwrap();
    let (result, output) = interpreter::execute(&program, 1_000);
    assert_eq!(result.unwrap().to_string(), "7");
    assert_eq!(output, "0\n1\n2\nfalse\n");
}

#[test]
fn fuel_exhaustion_is_separate_from_program_failure() {
    let program = vita::compile("fn main() { loop { } }").unwrap();
    assert!(matches!(
        interpreter::run(&program, 10),
        Err(RuntimeError::FuelExhausted(_))
    ));
    let program = vita::compile("fn main() -> usize { let mut count: usize = 0; for index in 0..1000 { count = count + 1; } return count; }").unwrap();
    assert!(matches!(
        interpreter::run(&program, 10),
        Err(RuntimeError::FuelExhausted(_))
    ));
}

#[test]
fn checked_ir_retains_operations_and_llvm_is_deterministic() {
    let program = vita::compile(include_str!("fixtures/foundation/sum.vita")).unwrap();
    let checked = format!("{program:#?}");
    assert!(checked.contains("CheckedBinary"));
    assert!(checked.contains("IndexChecked"));
    let first = vita::llvm::emit(&program);
    assert_eq!(first, vita::llvm::emit(&program));
    assert!(first.contains("llvm.sadd.with.overflow.i32"));
    assert!(!first.contains(" inbounds "));
    assert!(!first.contains("llvm.assume"));
}

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

#[test]
fn expression_depth_limit_covers_flat_operator_chains() {
    let expression = vec!["1"; 200].join(" + ");
    let source = format!("fn main() -> i32 {{ return {expression}; }}");
    assert!(
        vita::compile(&source)
            .unwrap_err()
            .message
            .contains("nesting")
    );
}

#[test]
fn syntax_depth_limit_covers_else_if_chains() {
    let branches = "if true { return 1; } else ".repeat(200);
    let source = format!("fn main() -> i32 {{ {branches} {{ return 0; }} }}");
    assert!(
        vita::compile(&source)
            .unwrap_err()
            .message
            .contains("nesting")
    );
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let unique = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "vita-conformance-{}-{time}-{unique}",
            std::process::id()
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

#[test]
#[cfg(all(
    target_arch = "x86_64",
    target_os = "linux",
    target_pointer_width = "64"
))]
fn native_o0_and_o2_match_reference_execution() {
    let cases = [
        include_str!("fixtures/foundation/sum.vita"),
        include_str!("fixtures/foundation/branches.vita"),
        include_str!("fixtures/foundation/overflow.vita"),
        "fn main() -> u64 { return 18446744073709551615; }",
        "fn main() -> i32 { return -7 % 3; }",
        "fn main() -> bool { return (true || (1i32 / 0 == 2)) && !(false && (1i32 / 0 == 2)); }",
        "fn main() -> bool { let data: [bool; 2] = [true, false]; return data[0] && !data[1]; }",
        "fn main() { return; }",
        include_str!("fixtures/foundation/sort.vita"),
        "fn total(data: &[i8]) -> i8 { let mut sum: i8 = 0; for index in 0..data.len() { sum += data[index]; } sum } fn main() -> i8 { let data: [i8; 3] = [100, 20, 10]; total(&data) }",
        "fn total(data: &[i32]) -> i32 { let mut sum: i32 = 0; for index in 0..data.len() { sum += data[index]; } sum } fn main() -> i32 { let data: [i32; 0] = []; total(&data) }",
        "fn total(data: &[i32]) -> i32 { let mut sum: i32 = 0; for index in 0..data.len() + 1 { sum += data[index]; } sum } fn main() -> i32 { let data: [i32; 2] = [1, 2]; total(&data) }",
        "fn main() -> i32 { let mut data: [i32; 3] = [1, 2, 3]; for index in 0..data.len() { print(data[index]); data[index] *= 2; } data[2] }",
        "fn main() -> u8 { let mut data: [u8; 1] = [255]; data[0] += 1; data[0] }",
        "fn write(data: &mut [i32], index: usize) { data[index] = 1; } fn main() { let mut data: [i32; 2] = [0, 0]; print(9i32); write(&mut data, 2); }",
        "fn main() -> i32 { let mut data: [i32; 2] = [8, 0]; data[0] /= data[1]; data[0] }",
        "#[derive(Clone, Copy)] struct Point { x: i64, y: i64 } fn add(a: Point, b: Point) -> Point { Point { x: a.x + b.x, y: a.y + b.y } } fn main() -> i64 { let mut p = Point { x: 1, y: 2 }; let q = p; p.x += 10; p.y = 5; let r = add(p, q); print(q.x); if r.x > 0 { print(r.y); } r.x * 100 + r.y }",
        "#[derive(Clone, Copy)] struct Flags { on: bool, count: u8 } fn main() -> u8 { let mut f = Flags { on: true, count: 250 }; while f.on { f.count += 1; } f.count }",
        "enum Shape { Circle(i64), Rect(i64, i64), Empty } fn area(shape: Shape) -> i64 { match shape { Shape::Circle(r) => 3 * r * r, Shape::Rect(w, h) => w * h, Shape::Empty => 0, } } fn main() -> i64 { print(area(Shape::Rect(3, 4))); area(Shape::Circle(2)) + area(Shape::Empty) }",
        "fn divide(a: i32, b: i32) -> Result<i32, u8> { if b == 0 { return Err(7); } Ok(a / b) } fn compute(a: i32, b: i32) -> Result<i32, u8> { let q = divide(a, b)?; print(q); Ok(q + 1) } fn main() -> i32 { match compute(10, 2) { Ok(v) => print(v), Err(e) => print(e), } match compute(1, 0) { Ok(v) => v, Err(e) => 100, } }",
        "fn check(v: u8) -> Result<(), bool> { if v > 3 { return Err(true); } Ok(()) } fn run() -> Result<u8, bool> { check(1)?; check(9)?; Ok(1) } fn main() -> bool { match run() { Ok(_) => false, Err(flag) => flag, } }",
        "enum Op { Add(u8), Halt } fn main() -> u8 { let op = Op::Add(255); match op { Op::Add(v) => v + 1, _ => 0, } }",
        include_str!("fixtures/foundation/generic.vita"),
        "fn choose<T>(flag: bool, value: T) -> T { if flag { return value; } value } fn wrap<T>(v: T) -> T { choose(true, v) } fn main() -> u8 { wrap(250u8) + wrap(10u8) }",
        "#[derive(Clone, Copy)] struct Pair { a: i32, b: i32 } fn main() -> i32 { let p = Pair { a: 1 / 0, b: 2 }; p.b }",
        "fn main() { let small: i8 = -5; let big: u64 = 18446744073709551615; print(small); print(big); print(true); print(1i32 < 0); }",
        "fn main() -> u8 { let mut value: u8 = 253; loop { print(value); value += 1; } }",
        "fn main() -> u32 { let mut total: u32 = 0; let mut index: u32 = 0; while index < 10 { index += 1; if index == 3 { continue; } if index == 8 { break; } total += index; } total }",
        "fn main() -> u8 { let mut value: u8 = 250; loop { value += 1; } }",
        "fn main() -> i32 { let mut found: i32 = 0; for index in 0..5 { if index == 1 { continue; } found += 1; if index == 3 { break; } } found }",
        "fn main() -> i32 { loop { return 9; } }",
        "fn main() -> usize { let mut data: [usize; 4] = [0, 0, 0, 0]; for i in 0..data.len() { data[i] = i + 1; } for i in 1..3 { print(i + 1); } data[3] + data[0] }",
        "fn main() -> usize { let mut total: usize = 0; for i in 0..5 { total += i + 1; let j = i; total += j + 1; } total }",
        "fn main() -> usize { let big: usize = 18446744073709551615; let mut i: usize = big; i + 1 }",
        "fn main() -> i8 { let value: i8 = 127; value + 1 }",
        "fn main() -> i32 { if false { 1 } else { 2 } }",
        "fn main() -> usize { let data: [u32; 0] = []; return data.len(); }",
        "fn main() -> i32 { let data: [i32; 0] = []; for index in 0..data.len() { return data[index]; } return 7; }",
        "fn main() -> i32 { let mut limit: usize = 3; let mut total: i32 = 0; for index in 0..limit { limit = 0; total = total + 1; } return total; }",
        "fn read(data: &[i32], index: usize) -> i32 { return data[index]; } fn main() -> i32 { let data: [i32; 1] = [3]; return read(&data, 1); }",
        "fn main() -> i32 { let data: [i32; 0] = []; return data[0]; }",
        "fn main() -> u8 { return 0 - 1; }",
        include_str!("fixtures/foundation/resource.vita"),
        "struct R { v: u8 } impl Drop for R { fn drop(self) { print(self.v); } } fn main() -> u8 { let a = R { v: 1 }; let b = R { v: 2 }; if a.v == 1 { let c = R { v: 3 }; return c.v + b.v; } 0 }",
        "struct R { v: i32 } impl Drop for R { fn drop(self) { print(self.v); } } fn take(r: R) -> i32 { r.v } fn main() -> i32 { let a = R { v: 1 }; let b = R { v: 2 }; let mut total: i32 = 0; if total == 0 { total = take(a); } total + b.v }",
        "struct R { v: i32 } impl Drop for R { fn drop(self) { print(self.v); } } fn main() -> i32 { let mut x = R { v: 1 }; for i in 0..3 { let t = R { v: 10 }; if i == 0 { continue; } x = R { v: 20 }; } x.v }",
        "struct R { v: u8 } impl Drop for R { fn drop(self) { print(self.v); } } fn main() -> u8 { let a = R { v: 9 }; let b = R { v: 255 }; b.v + 1 }",
        "struct R { v: u8 } impl Drop for R { fn drop(self) { let x: u8 = 0; print(self.v / x); } } fn main() { let a = R { v: 4 }; print(1u8); }",
        "fn main() -> u64 { return 18446744073709551615 * 18446744073709551615; }",
        "fn main() -> i32 { return 1 / 0; }",
        "fn main() -> i64 { return -9223372036854775808 / -1; }",
        "fn main() -> i64 { return -9223372036854775808 % -1; }",
        "fn main() -> i64 { let minimum: i64 = -9223372036854775808; return -minimum; }",
        "fn combine(left: i32, right: i32) -> i32 { return left + right; } fn main() -> i32 { let data: [i32; 0] = []; return combine(1 / 0, data[0]); }",
    ];
    for source in cases {
        let program = vita::compile(source).unwrap();
        let (outcome, printed) = interpreter::execute(&program, 100_000);
        let expected = match outcome {
            Ok(interpreter::Value::Unit) => (0, printed, String::new()),
            Ok(value) => (0, format!("{printed}{value}\n"), String::new()),
            Err(error @ RuntimeError::Failure { .. }) => (70, printed, format!("{error}\n")),
            Err(error) => panic!("unexpected interpreter limit: {error}"),
        };
        let directory = Scratch::new();
        let (proven, _) = vita::prove::optimize(&program);
        let (proven, _) = vita::successor::optimize(&proven);
        let (replayed, _) = interpreter::execute(&proven, 100_000);
        assert_eq!(
            format!("{replayed:?}"),
            format!("{:?}", interpreter::execute(&program, 100_000).0),
            "{source}"
        );
        for variant in [&program, &proven] {
            let llvm = vita::llvm::emit(variant);
            let ir_path = directory.0.join("program.ll");
            std::fs::write(&ir_path, &llvm).unwrap();
            let verification = Command::new("opt")
                .args(["-passes=verify", "-disable-output"])
                .arg(&ir_path)
                .output()
                .expect("native conformance tests require LLVM opt");
            assert!(
                verification.status.success(),
                "{}\n{llvm}",
                String::from_utf8_lossy(&verification.stderr)
            );
            for optimization in ["-O0", "-O2"] {
                let executable = directory.0.join("program");
                let mut compiler = Command::new("clang")
                    .args([
                        "-target",
                        vita::llvm::TARGET,
                        "-x",
                        "ir",
                        "-",
                        optimization,
                        "-o",
                    ])
                    .arg(&executable)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .expect("native conformance tests require clang");
                compiler
                    .stdin
                    .take()
                    .unwrap()
                    .write_all(llvm.as_bytes())
                    .unwrap();
                let compiled = compiler.wait_with_output().unwrap();
                assert!(
                    compiled.status.success(),
                    "{}\n{llvm}",
                    String::from_utf8_lossy(&compiled.stderr)
                );
                let actual = Command::new(&executable).output().unwrap();
                assert_eq!(
                    actual.status.code(),
                    Some(expected.0),
                    "{optimization}: {source}"
                );
                assert_eq!(
                    String::from_utf8_lossy(&actual.stdout),
                    expected.1,
                    "{optimization}: {source}"
                );
                assert_eq!(
                    String::from_utf8_lossy(&actual.stderr),
                    expected.2,
                    "{optimization}: {source}"
                );
            }
        }
    }
}

#[test]
fn loop_bounds_proofs_are_replayed_and_narrow() {
    let proven = |source: &str| {
        let program = vita::compile(source).unwrap();
        let (optimized, certificates) = vita::prove::optimize(&program);
        (program, optimized, certificates)
    };
    let (program, optimized, certificates) = proven(include_str!("fixtures/foundation/sum.vita"));
    assert_eq!(certificates.len(), 1);
    let llvm = vita::llvm::emit(&optimized);
    assert!(llvm.contains("getelementptr inbounds"));
    assert!(
        llvm.contains("llvm.sadd.with.overflow.i32"),
        "overflow check must remain"
    );
    assert!(!vita::llvm::emit(&program).contains("inbounds"));

    let rejected = [
        "fn f(data: &[i32]) -> i32 { let mut total: i32 = 0; for index in 1..data.len() { total += data[index]; } total } fn main() -> i32 { 0 }",
        "fn f(data: &[i32], other: &[i32]) -> i32 { let mut total: i32 = 0; for index in 0..data.len() { total += other[index]; } total } fn main() -> i32 { 0 }",
        "fn f(data: &[i32]) -> i32 { let mut total: i32 = 0; for index in 0..data.len() { total += data[index + 1]; } total } fn main() -> i32 { 0 }",
        "fn f(data: &[i32], limit: usize) -> i32 { let mut total: i32 = 0; for index in 0..limit { total += data[index]; } total } fn main() -> i32 { 0 }",
        "fn f(data: &[i32]) -> i32 { let mut total: i32 = 0; let mut index: usize = 0; while index < data.len() { total += data[index]; index += 1; } total } fn main() -> i32 { 0 }",
    ];
    for source in rejected {
        assert!(
            proven(source).2.is_empty(),
            "unsound proof accepted: {source}"
        );
    }

    let function = &program.functions[0];
    let genuine = certificates[0].clone();
    assert!(vita::prove::verify(function, &genuine));
    for forged in [
        vita::prove::Certificate {
            site: 7,
            ..genuine.clone()
        },
        vita::prove::Certificate {
            index: 1,
            ..genuine.clone()
        },
        vita::prove::Certificate {
            root: 1,
            ..genuine.clone()
        },
        vita::prove::Certificate {
            root: 99,
            ..genuine.clone()
        },
    ] {
        assert!(!vita::prove::verify(function, &forged), "forged {forged}");
    }
}
