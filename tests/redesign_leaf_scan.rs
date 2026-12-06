mod redesign_support;

use redesign_support::{assert_native_failure, assert_program};
use vita::{diagnostic::FailureKind, llvm, redesign, scalar_abi, scalar_locals};

const SCAN: &str = r#"
fn sum(a: i32[], b: i32[], start: usize, end: usize) -> i32 {
    $i = start;
    $sum: i32 = 0;
    * i < end {
        sum += a[i] * b[i];
        i += 1;
    }
    sum
}
"#;

fn lowered(source: &str) -> vita::Program {
    let checked = redesign::check(source).unwrap();
    let (abi, _) = scalar_abi::optimize(&checked);
    scalar_locals::optimize(&abi).0
}

#[test]
fn scan_reads_sliced_packed_and_shared_values_across_misaligned_leaves() {
    let source = format!(
        r#"
        {SCAN}
        $a: i32[71] = [2; 71];
        $b: i32[83] = [3; 83];
        $left = a[5..67];
        $right = b[9..71];
        &a[35] = 11;
        right[32] = 17;
        &left[40] = 7;
        print(sum(left, right, 2, 61));
        print(sum(left, left, 0, 62));
        sum(left, right, 80, 70)
        "#
    );
    let program = lowered(&source);
    let ir = llvm::emit(&program);
    assert!(ir.contains("; array leaf scan/v1"));
    assert!(ir.contains("call ptr @__vita_packed_array_repeat"));
    assert!(ir.contains("call i32 @__vita_leaf_read_i32"));
    let checked = llvm::emit_with_lowering_options(
        &program,
        llvm::LoweringOptions {
            native_proofs: false,
            ..llvm::LoweringOptions::default()
        },
    );
    assert!(!checked.contains("; array leaf scan/v1"));
    assert_program(&program, "424\n410\n0\n");
}

#[test]
fn array_length_bound_scans_slices_and_preserves_first_fault() {
    let scan = SCAN.replace("i < end", "i < a.len()");
    let source =
        format!("{scan} $a = [1,2,3,4]; print(sum(a[1..3], a, 0, 0)); sum(a[0..0], a, 0, 0)");
    let program = lowered(&source);
    assert!(llvm::emit(&program).contains("; array leaf scan/v1"));
    assert_program(&program, "8\n0\n");

    for (first, expected) in [
        ("2147483647", FailureKind::Overflow),
        ("1", FailureKind::Bounds),
    ] {
        let source = format!("{scan} $a = [{first}, 3]; $b = [2]; print(11); sum(a,b,0,0)");
        assert_native_failure(&lowered(&source), expected);
    }
}

#[test]
fn scan_preserves_float_product_and_accumulation_order() {
    let source = r#"
        fn dot(a: f64[], b: f64[]) -> f64 {
            $i: usize = 0;
            $sum: f64 = 0.0;
            * i < 4 {
                sum += a[i] * b[i];
                i += 1;
            }
            sum
        }
        $values: f64[4] = [10000000000000000.0, 1.0, -10000000000000000.0, 2.0];
        $ones: f64[4] = [1.0, 1.0, 1.0, 1.0];
        print(dot(values, ones) == 2.0);
        &values[0] = 0.0 / 0.0;
        print(dot(values, ones).is_nan());
    "#;
    let program = lowered(source);
    let ir = llvm::emit(&program);
    let scan = ir.split_once("; array leaf scan/v1").unwrap().1;
    assert!(scan.contains("fmul double"));
    assert!(scan.contains("fadd double"));
    assert_program(&program, "true\ntrue\n");
}

#[test]
fn scan_preserves_fault_spans_and_source_order() {
    for (left, right, expected) in [
        ("2147483647", "2", FailureKind::Overflow),
        ("2147483647", "2, 2", FailureKind::Overflow),
        ("2", "2", FailureKind::Bounds),
    ] {
        let source = format!(
            r#"
            {SCAN}
            $a = [{left}, {left}];
            $b = [{right}];
            print(17);
            sum(a, b, 0, 2)
            "#
        );
        let program = lowered(&source);
        assert!(llvm::emit(&program).contains("; array leaf scan/v1"));
        assert_native_failure(&program, expected);
    }
}

#[test]
fn scan_declines_loops_that_mutate_through_an_alias() {
    let source = r#"
        $a = [1, 1, 1];
        $b = a;
        $i: usize = 0;
        $sum: i32 = 0;
        * i < 3 {
            &b[i] += 4;
            sum += a[i];
            i += 1;
        }
        sum
    "#;
    let program = lowered(source);
    assert!(!llvm::emit(&program).contains("; array leaf scan/v1"));
    assert_program(&program, "15\n");
}

#[test]
fn sequential_write_scan_keeps_escaped_cells_and_overlapping_views_independent() {
    let source = r#"
        $a: i32[70] = [2; 70];
        $saved = a[20];
        $overlap = a[34..70];
        $i: usize = 1;
        * i < 69 {
            a[i] = 4;
            i += 1;
        }
        &saved = 8;
        print(a[0]); print(a[20]); print(saved); print(a[68]); print(a[69]);
        print(overlap[0]);
    "#;
    let program = lowered(source);
    let ir = llvm::emit(&program);
    assert!(ir.contains("; array leaf write scan/v1"));
    assert!(ir.contains("call {ptr,i64} @__vita_array_find_unique_leaf"));
    assert!(ir.contains("call void @__vita_leaf_write_scalar"));
    assert_program(&program, "2\n4\n8\n4\n2\n2\n");
}

#[test]
fn range_write_scan_respects_permission_and_replays_bounds_failures() {
    let source = r#"
        fn write(a: i32[], end: usize) {
            $i: usize = 1;
            * i < end { a[i] = 7; i += 1; }
        }
        $base: i32[70] = [2; 70];
        write(&base, 69);
        print(base[0]); print(base[35]); print(base[68]); print(base[69]);
    "#;
    let program = lowered(source);
    assert!(llvm::emit(&program).contains("; array leaf write scan/v1"));
    assert_program(&program, "2\n7\n7\n2\n");

    let source = source.replace("write(&base, 69);", "print(17); write(&base, 71);");
    assert_native_failure(&lowered(&source), FailureKind::Bounds);
}

const NESTED_SCAN: &str = r#"
fn sum(a: i32[][][], plane: usize, row: usize, start: usize, end: usize) -> i32 {
    $i = start;
    $sum: i32 = 0;
    * i < end {
        sum += a[plane][row][i] + a[plane][1][i];
        i += 1;
    }
    sum
}
"#;

#[test]
fn nested_scan_resolves_invariant_paths_across_leaves() {
    let source = format!(
        r#"
        {NESTED_SCAN}
        $a: i32[70] = [2; 70];
        $b: i32[70] = [3; 70];
        $matrix = [[a, b]];
        &a[33] = 7;
        print(sum(matrix, 0, 0, 2, 69));
        print(sum(matrix, 7, 8, 2, 2));
        "#
    );
    let program = lowered(&source);
    let ir = llvm::emit(&program);
    assert!(ir.contains("; array nested leaf scan/v1"));
    let checked = llvm::emit_with_lowering_options(
        &program,
        llvm::LoweringOptions {
            native_proofs: false,
            ..llvm::LoweringOptions::default()
        },
    );
    assert!(!checked.contains("; array nested leaf scan/v1"));
    assert_program(&program, "340\n0\n");
}

#[test]
fn nested_scan_preserves_short_circuit_and_fault_order_when_a_row_is_missing() {
    let short_circuit = r#"
        fn check(a: i32[][], row: usize, limit: usize, enabled: bool) -> bool {
            $i: usize = 0;
            $result = false;
            * i < limit {
                result = enabled && a[row][i] > 0;
                i += 1;
            }
            result
        }
        print(check([[1]], 5, 2, false));
        print(check([[1]], 0, 1, false));
        check([[1]], 0, 1, true)
    "#;
    let program = lowered(short_circuit);
    assert!(llvm::emit(&program).contains("; array nested leaf scan/v1"));
    assert_program(&program, "false\nfalse\ntrue\n");

    let overflow = r#"
        fn calculate(a: i32[][], row: usize, n: i32) -> i32 {
            $i: usize = 0;
            $sum: i32 = 0;
            * i < 1 {
                sum = n + 1;
                sum += a[row][i];
                i += 1;
            }
            sum
        }
        print(17);
        calculate([[1]], 5, 2147483647)
    "#;
    let program = lowered(overflow);
    assert!(llvm::emit(&program).contains("; array nested leaf scan/v1"));
    assert_native_failure(&program, FailureKind::Overflow);
    let program = lowered(&overflow.replace("2147483647", "0"));
    assert_native_failure(&program, FailureKind::Bounds);
}

#[test]
fn nested_scan_rejects_a_prefix_assigned_in_the_loop() {
    let source = r#"
        fn sum(a: i32[][]) -> i32 {
            $i: usize = 0;
            $row: usize = 0;
            $sum: i32 = 0;
            * i < 2 {
                sum += a[row][i];
                row += 1;
                i += 1;
            }
            sum
        }
        sum([[2, 9], [9, 3]])
    "#;
    let program = lowered(source);
    assert!(!llvm::emit(&program).contains("; array nested leaf scan/v1"));
    assert_program(&program, "5\n");
}

#[test]
fn repeat_write_scan_uses_absolute_page_boundaries_for_offset_views() {
    let program = lowered(
        r#"
        $source: i32[130] = [2; 130];
        $view = source[23..110];
        $i: usize = 0;
        * i < 86 { view[i] = 4; i += 1; }
        $old = view[32];
        i = 1;
        * i < 84 { view[i] = 7; i += 1; }
        &old = 9;
        &source[23] = 11;
        &source[109] = 12;
        print(view[0]); print(view[1]); print(view[32]); print(old);
        print(view[83]); print(view[84]); print(view[85]); print(view[86]);
        print(source[24]); print(source[55]);
        "#,
    );
    let ir = llvm::emit(&program);
    assert!(ir.contains("call {i1,i64} @__vita_repeat_write_range"));
    assert!(ir.contains("call void @__vita_repeat_write_scalar"));
    assert_program(&program, "4\n7\n7\n9\n7\n4\n4\n12\n2\n2\n");
}

#[test]
fn repeat_write_scan_preserves_checked_rhs_failure() {
    let program = lowered(
        r#"
        fn write(seed: i32) {
            $a: i32[130] = [2; 130];
            $i: usize = 0;
            * i < 64 { a[i] = seed + 1; i += 1; }
        }
        print(17);
        write(2147483647);
        "#,
    );
    assert!(llvm::emit(&program).contains("call {i1,i64} @__vita_repeat_write_range"));
    assert_native_failure(&program, FailureKind::Overflow);
}
