mod redesign_support;
use redesign_support::{assert_native_failure, assert_program};
use vita::{Program, diagnostic::FailureKind, llvm, redesign, scalar_locals};

fn fixture(start: u64, end: u64, pos: u64, step: u64, table: bool) -> Program {
    let increment = if table { "steps[pos]" } else { "step" };
    let source = format!(
        r#"
        $a = [0,0,0,0,0,0,0,0,0,0];
        $steps: usize[] = [{step}];
        $step: usize = {step};
        $pos: usize = {pos};
        $i: usize = {start};
        $end: usize = {end};
        * i < end {{
            a[i] = 7;
            i += {increment};
        }}
        print(i);
        $j: usize = 0;
        * j < 10 {{ print(a[j]); j += 1; }}
    "#
    );
    let (program, _) = scalar_locals::optimize(&redesign::check(&source).unwrap());
    assert!(llvm::emit(&program).contains("dense.stride.group"));
    program
}

#[test]
fn fast_groups_and_scalar_tails_preserve_every_element_and_final_index() {
    for (start, end, step, table) in [
        (0, 10, 1, false),
        (1, 10, 2, true),
        (2, 9, 3, true),
        (4, 8, 20, false),
    ] {
        let mut a = [0; 10];
        let mut i = start;
        while i < end {
            a[i as usize] = 7;
            i += step;
        }
        let mut expected = format!("{i}\n");
        for item in a {
            expected.push_str(&format!("{item}\n"));
        }
        assert_program(&fixture(start, end, 0, step, table), &expected);
    }
}

#[test]
fn empty_fill_does_not_read_an_invalid_step() {
    assert_program(
        &fixture(22, 10, 19, 0, true),
        "22\n0\n0\n0\n0\n0\n0\n0\n0\n0\n0\n",
    );
}

#[test]
fn fallback_preserves_bounds_and_overflow_error_locations() {
    for (start, end, pos, step, kind) in [
        (9, 11, 0, 1, FailureKind::Bounds),
        (2, 10, 1, 1, FailureKind::Bounds),
        (10, 11, 1, 1, FailureKind::Bounds),
        (1, 10, 0, u64::MAX, FailureKind::Overflow),
    ] {
        assert_native_failure(&fixture(start, end, pos, step, true), kind);
    }
}

#[test]
fn stride_depending_on_the_changing_index_stays_checked() {
    let program = redesign::check("$a=[0,0,0]; $steps: usize[]=[1,2,1]; $i:usize=0; $end:usize=3; * i < end { a[i]=7; i+=steps[i]; } print(a[2]);").unwrap();
    let (program, _) = scalar_locals::optimize(&program);
    assert!(!llvm::emit(&program).contains("dense.stride.group"));
    assert_program(&program, "0\n");
}

fn window(start: u64, end: u64, base: u64, step: u64) -> Program {
    let source = format!(
        r#"
        $a = [0,0,0,0,0,0,0,0,0,0];
        $base:usize={base}; $i:usize={start}; $end:usize={end}; $step:usize={step};
        * i < end {{ a[i-base]=7; i+=step; }}
        print(i);
        $j:usize=0;
        * j < 10 {{ print(a[j]); j+=1; }}
    "#
    );
    let (program, _) = scalar_locals::optimize(&redesign::check(&source).unwrap());
    assert!(llvm::emit(&program).contains("dense.stride.group"));
    program
}

#[test]
fn relative_stride_keeps_the_absolute_index_and_exact_error() {
    assert_program(
        &window(101, 110, 100, 2),
        "111\n0\n7\n0\n7\n0\n7\n0\n7\n0\n7\n",
    );
    assert_program(
        &window(95, 94, 100, 3),
        "95\n0\n0\n0\n0\n0\n0\n0\n0\n0\n0\n",
    );
    assert_program(
        &window(u64::MAX - 2, u64::MAX, u64::MAX - 2, 1),
        "18446744073709551615\n7\n7\n0\n0\n0\n0\n0\n0\n0\n0\n",
    );
    for (start, end, base, step, kind) in [
        (99, 110, 100, 2, FailureKind::Overflow),
        (109, 112, 100, 2, FailureKind::Bounds),
        (
            u64::MAX - 2,
            u64::MAX,
            u64::MAX - 2,
            3,
            FailureKind::Overflow,
        ),
    ] {
        assert_native_failure(&window(start, end, base, step), kind);
    }
}
