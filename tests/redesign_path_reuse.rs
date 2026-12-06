mod redesign_support;

use redesign_support::{assert_native_failure, assert_program};
use vita::{Program, diagnostic::FailureKind, llvm, redesign, scalar_abi, scalar_locals};

fn lowered(source: &str) -> Program {
    let checked = redesign::check(source).unwrap();
    let (abi, _) = scalar_abi::optimize(&checked);
    scalar_locals::optimize(&abi).0
}

#[test]
fn repeated_paths_keep_shared_cell_values_and_same_slot_swaps() {
    let program = lowered(
        r#"
        fn swap(a: i32[][][], i: usize, j: usize) {
            $saved = a[i / 2][i % 2][0] + 0;
            &a[i / 2][i % 2][0] = a[j / 2][j % 2][0];
            &a[j / 2][j % 2][0] = saved;
        }
        $a = [[[10, 11], [20, 21]], [[30, 31], [40, 41]]];
        $old = a[0][0][0];
        swap(a, 0, 0);
        print(old);
        swap(a, 0, 3);
        print(old);
        print(a[1][1][0]);
        "#,
    );
    assert!(
        llvm::emit(&program)
            .matches("; nested array parent reuse")
            .count()
            >= 2
    );
    let baseline = llvm::emit_with_lowering_options(
        &program,
        llvm::LoweringOptions {
            native_proofs: false,
            ..llvm::LoweringOptions::default()
        },
    );
    assert!(!baseline.contains("; nested array parent reuse"));
    assert_program(&program, "10\n40\n10\n");
}

#[test]
fn changing_an_index_or_replacing_a_map_invalidates_reuse() {
    let program = lowered(
        r#"
        fn change(a: i32[][], shared: i32[][], first: usize) -> i32 {
            $i = first;
            $before = a[i][0] + 0;
            i = 1;
            $other = a[i][0] + 0;
            &shared[1] = [90, 91];
            $after = a[i][0] + 0;
            before + other + after
        }
        $a = [[10, 11], [20, 21]];
        print(change(a, a, 0));
        "#,
    );
    assert_program(&program, "120\n");
}

#[test]
fn reuse_keeps_leaf_checks_and_first_failure_span() {
    let program = lowered(
        r#"
        fn touch(a: i32[][], at: usize, last: usize) {
            $saved = a[at][0] + 0;
            &a[at][last] = saved / 0;
        }
        $a = [[10, 11]];
        touch(a, 0, 9);
        "#,
    );
    assert!(llvm::emit(&program).contains("; nested array parent reuse"));
    assert_native_failure(&program, FailureKind::Bounds);
}

#[test]
fn granted_writes_and_effectful_rhs_end_the_reuse_region() {
    let program = lowered(
        r#"
        fn replace(a: i32[][]) -> i32 {
            &a[0] = [90, 91];
            7
        }
        fn change(a: i32[][], at: usize, branch: bool) -> i32 {
            $initial = a[at][0] + 0;
            a[at][0] += 1;
            $increased = a[at][0] + 0;
            $captured = a[at][0];
            &a[at][0] = replace(a);
            ? branch { &a[at] = [50, 51]; }
            $final = a[at][0] + 0;
            initial + increased + captured + final
        }
        $a = [[10, 11]];
        print(change(&a, 0, false));
        print(a[0][0]);
        print(change(a, 0, true));
        print(a[0][0]);
        "#,
    );
    assert_program(&program, "118\n90\n238\n90\n");
}

#[test]
fn cell_backed_indices_can_change_during_a_shared_leaf_write() {
    let program = lowered(
        r#"
        fn change(a: usize[][]) -> usize {
            $index = a[0][0];
            $before = a[index][0] + 0;
            &a[0][0] = 1;
            $after = a[index][0] + 0;
            before + after
        }
        $a = [[0usize], [9usize]];
        print(change(a));
        "#,
    );
    assert!(!llvm::emit(&program).contains("; nested array parent reuse"));
    assert_program(&program, "9\n");
}

#[test]
fn a_reused_scalar_cell_observes_each_write_and_keeps_its_alias() {
    let program = lowered(
        r#"
        fn inc(data: usize[][], row: usize, col: usize) -> usize {
            $old = data[row][col] + 0;
            &data[row][col] += 5;
            $now = data[row][col] + 0;
            &data[row][col] = old + now;
            data[row][col] + 0
        }
        $a = [[1usize, 2usize], [3usize, 4usize]];
        $alias = a[0][0];
        print(inc(a, 0, 0));
        print(alias);
        "#,
    );
    assert_program(&program, "7\n7\n");
}
