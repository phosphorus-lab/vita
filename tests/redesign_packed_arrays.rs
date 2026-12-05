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
