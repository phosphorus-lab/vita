mod redesign_support;

use redesign_support::{assert_output, assert_program};
use vita::{llvm, redesign};

#[test]
fn aliased_literal_i32_arrays_lower_to_packed_storage_and_direct_reads() {
    let program = redesign::check("$a = [10, 20, 30]; $b = a; b[1]").unwrap();
    let llvm = llvm::emit(&program);
    let body = llvm
        .split("define internal i32 @__vita_function_0")
        .nth(1)
        .unwrap();
    assert!(body.contains("call ptr @__vita_packed_array_new"));
    assert!(body.contains("call i32 @__vita_array_read_i32"));
    assert!(!body.contains("call ptr @__vita_cell_new"));
    assert!(llvm.contains("constant [3 x i32] [i32 10, i32 20, i32 30]"));
    assert_program(&program, "20\n");
}

#[test]
fn packed_views_preserve_cell_identity_when_reads_escape_or_values_detach() {
    assert_output(
        r#"
        $a = [10, 20, 30, 40];
        $other = [10, 20, 30, 40];
        $slice = a[1..4];
        $old_middle = a[1];
        $copy = a;
        copy[1] += 5;
        &slice[0] += 2;
        &old_middle += 3;
        &copy[1] += 4;
        $sub = copy[1..3];
        &sub[0] += 1;
        &a[2] += 7;
        print(a[1]); print(other[1]); print(slice[0]); print(copy[1]);
        print(sub[0]); print(a[2]); print(copy[2]); old_middle
        "#,
        "25\n20\n25\n30\n30\n37\n37\n25\n",
    );
}

#[test]
fn packed_updates_keep_evaluation_order_when_rhs_writes_shared_cells() {
    assert_output(
        r#"
        $a = [10, 20];
        $b = a;
        a[0] += { &b[0] += 5; 2 };
        print(a[0]); print(b[0]);
        &b[1] += { a = [90, 80]; 3 };
        print(a[1]); b[1]
        "#,
        "12\n15\n80\n23\n",
    );
}

#[test]
fn repeated_i32_literals_use_one_packed_chunk_and_distinct_cells() {
    let source = r#"
        fn dynamic(n: usize) -> i32[] { [5; n] }
        $fixed: i32[65] = [5; 65];
        &fixed[0] = 7;
        &fixed[32] = 9;
        $tail = fixed[32..65];
        &tail[32] = 11;
        print(fixed[0]); print(fixed[1]); print(fixed[32]);
        print(fixed[33]); print(fixed[63]); print(fixed[64]);
        print(dynamic(0).len());
        $other = dynamic(65);
        print(other[0]); print(other[32]); print(other[64]);
    "#;
    let program = vita::redesign::check(source).unwrap();
    let ir = vita::llvm::emit(&program);
    assert!(ir.contains("@.vita.packed.0 = private unnamed_addr constant [32 x i32]"));
    assert!(!ir.contains("@.vita.packed.1 ="));
    assert!(ir.contains("call ptr @__vita_packed_array_repeat(ptr @.vita.packed.0, i64 65)"));
    redesign_support::assert_program(&program, "7\n5\n9\n5\n5\n11\n0\n5\n5\n5\n");
}
