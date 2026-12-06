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

#[test]
fn packed_i64_and_float_backings_preserve_width_and_alias_behavior() {
    let source = r#"
        $a: i64[3] = [4294967297, 9223372036854775807, 3];
        $copy = a;
        $middle = a[1..3];
        $saved = a[0];
        copy[0] += 3;
        &saved += 2;
        &middle[1] = 4294967300;
        print(a[0]); print(copy[0]); print(copy[1]); print(copy[2]);

        $f: f32[3] = [2.5; 3];
        $negative: f32[2] = [-0.0, -1.25];
        $same = negative;
        print(1.0f32 / same[0] < 0.0);
        $g = f[1..3];
        $held = g[1];
        g[1] += 1.25;
        &held = -0.0;
        print(g[1] == 3.75);
        print(1.0f32 / f[2] < 0.0);

        $d: f64[65] = [9007199254740992.0; 65];
        $tail = d[32..65];
        $snapshot = d;
        tail[0] = 1.5;
        &d[64] = 2.5;
        print(tail[0] == 1.5);
        print(d[32] == 9007199254740992.0);
        print(snapshot[64] == 2.5);
    "#;
    let program = redesign::check(source).unwrap();
    let ir = llvm::emit(&program);
    assert!(ir.contains("constant [3 x i64] [i64 4294967297, i64 9223372036854775807, i64 3]"));
    assert!(ir.contains("constant [32 x i32] [i32 1075838976,"));
    assert!(ir.contains("constant [2 x i32] [i32 -2147483648, i32 -1080033280]"));
    assert!(ir.contains("constant [32 x i64] [i64 4845873199050653696,"));
    assert!(ir.contains("call ptr @__vita_packed_wide_array_repeat"));
    assert!(ir.contains("call i64 @__vita_array_read_i64"));
    assert_program(
        &program,
        "4294967299\n4294967300\n9223372036854775807\n4294967300\ntrue\ntrue\ntrue\ntrue\ntrue\ntrue\n",
    );
}

#[test]
fn populated_packed_leaves_keep_shared_cells_across_table_promotion_and_slicing() {
    let source = r#"
        $a: i64[64] = [4294967296; 64];
        $alias = a;
        $saved = a[3];
        $i: usize = 0;
        * i < 16 { &a[i] += 4; i += 1; }
        $view = a[1..16];
        i = 0;
        * i < 13 { a[i] = 43; i += 1; }
        $slice = a[1..16];
        &slice[0] += 1;
        &view[2] += 2;
        print(saved);
        print(alias[3]);
        print(a[1]);
        print(a[3]);
        print(slice[12]);
        print(a[16]);
    "#;
    let program = redesign::check(source).unwrap();
    assert_program(
        &program,
        "4294967302\n4294967302\n44\n43\n4294967300\n4294967296\n",
    );
}

#[test]
fn split_units_keep_the_legacy_packed_backing_layout() {
    let source = r#"
        fn make() -> i64[] { [4294967297; 65] }
        fn make_float() -> f32[] { [2.5; 65] }
        fn main() {
            $a = make();
            $f = make_float();
            print(a[1]); print(f[3]);
        }
    "#;
    let program = redesign::check(source).unwrap();
    let owners = program
        .functions
        .iter()
        .map(|function| {
            if function.name.starts_with("make") {
                "provider"
            } else {
                "consumer"
            }
            .to_owned()
        })
        .collect::<Vec<_>>();
    let keys = program
        .functions
        .iter()
        .map(|function| function.name.clone())
        .collect::<Vec<_>>();
    let units = llvm::emit_units(&program, &owners, &keys);
    let provider = &units["provider"];
    assert!(!provider.contains("@.vita.packed.0 ="));
    assert!(provider.contains("@.vita.packed_tables = private constant i1 false"));
    assert!(provider.contains("%vita.packed_backing = type { i64, ptr, ptr }"));
    assert!(llvm::emit(&program).contains("@.vita.packed.0 ="));
}

#[test]
fn isolated_entry_unit_uses_wide_backing_when_only_scalars_cross_units() {
    let source = r#"
        fn foreign_scalar() -> usize { 1 }
        fn main() {
            $a: i64[65] = [4294967297; 65];
            print(a[foreign_scalar()]);
            print(a[64]);
        }
    "#;
    let program = redesign::check(source).unwrap();
    let owners = program
        .functions
        .iter()
        .map(|function| {
            if function.name == "foreign_scalar" {
                "provider"
            } else {
                "consumer"
            }
            .to_owned()
        })
        .collect::<Vec<_>>();
    let keys = program
        .functions
        .iter()
        .map(|function| function.name.clone())
        .collect::<Vec<_>>();
    let units = llvm::emit_units(&program, &owners, &keys);
    assert!(units["consumer"].contains("@.vita.packed_tables = private constant i1 true"));
    assert!(
        units["consumer"].contains("call ptr @__vita_packed_wide_array_repeat(ptr @.vita.packed.")
    );
}

#[test]
fn nested_wide_writes_prefer_ordinary_storage_only_for_connected_sites() {
    let source = r#"
        fn make() -> f64[] { [2.5; 65] }
        fn main() {
            $matrix = [make(), make()];
            matrix[1][1] = 4.5;
            print(matrix[1][1] == 4.5);
            print(matrix[0][1] == 2.5);
            $independent: f64[65] = [7.25; 65];
            print(independent[64] == 7.25);
            $steps: i64[65] = [4294967297; 65];
            print(steps[64]);
        }
    "#;
    let program = redesign::check(source).unwrap();
    let ir = llvm::emit(&program);
    assert!(ir.contains("constant [32 x i64] [i64 4294967297,"));
    assert!(!ir.contains("constant [32 x i64] [i64 4612811918334230528,"));
    assert!(ir.contains("constant [32 x i64] [i64 4619848792751996928,"));
    assert!(!ir.contains("call ptr @__vita_row_new(i64 65, i1 true)"));
    assert_program(&program, "true\ntrue\ntrue\n4294967297\n");
}

#[test]
fn sparse_written_rows_preserve_identity_across_partial_slices_and_detachment() {
    let program = redesign::check(
        r#"
        fn make() -> i64[] { [4294967297; 513] }
        fn edit(a: i64[][]) {
            &a[0][255] += 1;
            &a[0][256] += 2;
        }
        fn main() {
            $a = [make()];
            $view = a[0][245..265];
            $same = a[0][255];
            edit(a);
            print(view[10]); print(view[11]); print(same);
            $b = a;
            b[0][255] = 12;
            print(b[0][255]); print(view[10]);
            &view[11] += 3;
            print(a[0][256]); print(b[0][256]);
        }
    "#,
    )
    .unwrap();
    let ir = llvm::emit(&program);
    assert!(!ir.contains("call ptr @__vita_row_new(i64 513, i1 true)"));
    assert_program(
        &program,
        "4294967298\n4294967299\n4294967298\n12\n4294967298\n4294967302\n4294967302\n",
    );
}

#[test]
fn sequential_fill_selects_long_leaves_and_preserves_shared_views() {
    let program = redesign::check(
        r#"
        fn make() -> i64[] { [5; 513] }
        fn main() {
            $a = [make()];
            $index: usize = 0;
            * index < 513 { a[0][index] = 9; index += 1; }
            $row = a[0];
            $slice = row[250..270];
            &slice[6] = 12;
            print(row[256]); print(a[0][255]);
        }
    "#,
    )
    .unwrap();
    // The CLI applies scalar-local promotion before native emission.
    let (program, _) = vita::scalar_locals::optimize(&program);
    assert!(llvm::emit(&program).contains("call ptr @__vita_row_new(i64 513, i1 true)"));
    assert_program(&program, "12\n9\n");
}

#[test]
fn repeated_slices_keep_absolute_cells_across_sparse_pages() {
    assert_output(
        r#"
        fn repeated(n: usize) -> i32[] { [5; n] }
        $original = repeated(8193);
        $view = original[63..8162];
        $snapshot = original;
        $held = view[193];
        &original[256] += 1;
        &view[8097] += 2;
        &view[1] += 3;
        original[8160] = 18;
        original[64] = 19;
        original[256] = 20;
        original[1] = 21;
        original[8192] = 22;
        $overrides = original[62..8161];
        $middle = overrides[1..8099];
        &middle[1] += 4;
        &middle[8097] += 5;
        &held += 6;
        print(original[64]); print(original[8160]); print(original[256]);
        print(view[1]); print(view[8097]); print(view[193]);
        print(snapshot[256]); print(snapshot[8192]); print(original[8192]);
        print(middle[0]); print(middle[2]); print(original[1]);
        "#,
        "23\n23\n20\n8\n7\n12\n12\n5\n22\n5\n5\n21\n",
    );
}

#[test]
fn nonliteral_repeat_still_evaluates_the_seed_for_each_element() {
    assert_output(
        r#"
        fn create(count: i32) -> i32 { &count += 1; count + 0 }
        $count = 0;
        $empty = [create(count); 0];
        $six = [create(count); 6];
        print(empty.len()); print(count);
        print(six[0]); print(six[5]);
        "#,
        "0\n6\n1\n6\n",
    );
}

#[test]
fn detached_scalar_payloads_survive_promotion_slicing_and_escaped_references() {
    let program = redesign::check(
        r#"
        fn make(n: usize) -> i64[] { [5; n] }
        $a = make(131);
        $before = a;
        a[32] = -9223372036854775807i64;
        a[34] = 34; a[35] = 35; a[36] = 36; a[37] = 37;
        a[38] = 38; a[39] = 39; a[40] = 40; a[41] = 41;
        print(a[32] == -9223372036854775807i64);
        print(a[41]); print(before[32]);
        $view = a[31..77];
        $held = view[1];
        &view[1] = 70;
        print(a[32]);
        a[32] = 80;
        &held = 90;
        print(a[32]); print(view[1]); print(held); print(a[33]);
        "#,
    )
    .unwrap();
    let ir = llvm::emit(&program);
    assert!(ir.contains("call ptr @__vita_map_write_scalar"));
    assert_program(&program, "true\n41\n5\n70\n80\n90\n90\n5\n");
}

#[test]
fn detached_scalar_rebind_checks_the_index_before_the_rhs() {
    use redesign_support::assert_native_failure;
    use vita::diagnostic::FailureKind;

    let program = redesign::check(
        r#"
        fn write(index: usize, seed: i32) {
            $a: i32[65] = [2; 65];
            $alias = a;
            print(alias[0]);
            a[index] = seed + 1;
        }
        write(65, 2147483647);
        "#,
    )
    .unwrap();
    assert!(llvm::emit(&program).contains("call ptr @__vita_map_write_scalar"));
    assert_native_failure(&program, FailureKind::Bounds);
}

#[test]
fn scalar_writes_cross_units_with_the_legacy_layout() {
    use redesign_support::Scratch;
    use std::{fs, process::Command};

    let program = redesign::check(
        r#"
        fn make() -> i32[] {
            $a: i32[65] = [5; 65];
            $alias = a;
            a[32] = 9;
            a[31] += 2;
            a
        }
        fn inspect(a: i32[]) {
            &a[32] += 1;
            print(a[31]); print(a[32]); print(a[33]);
        }
        fn main() {
            $a = make();
            $cut = a[31..65];
            a[33] = 7;
            inspect(a);
            print(cut[1]); print(cut[2]);
        }
        "#,
    )
    .unwrap();
    let owners = program
        .functions
        .iter()
        .map(|function| {
            if function.name == "main" {
                "consumer"
            } else {
                "provider"
            }
            .to_owned()
        })
        .collect::<Vec<_>>();
    let keys = program
        .functions
        .iter()
        .map(|function| function.name.clone())
        .collect::<Vec<_>>();
    let mut units = llvm::emit_units(&program, &owners, &keys);
    let legacy = llvm::emit_units_with_lowering_options(
        &program,
        &owners,
        &keys,
        llvm::LoweringOptions {
            native_proofs: false,
            ..llvm::LoweringOptions::default()
        },
    );
    units.insert("provider".to_owned(), legacy["provider"].clone());
    let scratch = Scratch::new();
    let mut paths = Vec::new();
    for (name, unit) in units {
        assert!(unit.contains("@.vita.packed_tables = private constant i1 false"));
        assert!(!unit.contains("call ptr @__vita_map_write_scalar"));
        let path = scratch.0.join(format!("{name}.ll"));
        fs::write(&path, unit).unwrap();
        paths.push(path);
    }
    for level in ["-O0", "-O2"] {
        let binary = scratch.0.join("split");
        let build = Command::new("clang")
            .arg(level)
            .args(&paths)
            .args(["-lm", "-o"])
            .arg(&binary)
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let run = Command::new(&binary).output().unwrap();
        assert!(run.status.success());
        assert_eq!(run.stdout, b"7\n10\n7\n10\n5\n");
    }
}

#[test]
fn ordinary_compound_updates_use_packed_slots_and_preserve_saved_cells() {
    let program = redesign::check(
        r#"
        fn make(n: usize) -> i64[] { [5; n] }
        fn update(a: i64[], index: usize, delta: i64) {
            a[index] += delta;
            print(a[index]);
        }
        $a = make(131);
        $old = a[40];
        $alias = a;
        a[40] += 2i64;
        a[65] *= 3i64;
        print(a[40]); print(a[65]); print(old); print(alias[40]);
        $view = a[39..99];
        $saved = view[1];
        &view[1] += 2i64;
        update(&view, 1, 1i64);
        update(view, 1, 3i64);
        print(a[40]); print(saved); print(view[1]);
        "#,
    )
    .unwrap();
    assert!(
        llvm::emit(&program).contains("call ptr @__vita_map_write_scalar"),
        "ordinary compound update should store a detached packed payload"
    );
    assert_program(&program, "7\n15\n5\n5\n10\n13\n10\n10\n10\n");
}

#[test]
fn compound_leaf_scan_preserves_page_and_slice_boundaries() {
    let program = redesign::check(
        r#"
        fn make(n: usize) -> i32[] { [5; n] }
        $source = make(135);
        $result = source[29..130];
        $held = result[3];
        &held = 9;
        result[35] = 12;
        $i: usize = 0;
        * i < 100 { result[i] += 3; i += 1; }
        print(result[0]); print(result[3]); print(result[35]); print(result[99]); print(result[100]);
        print(source[29]); print(source[32]); print(source[64]); print(held);
        "#,
    )
    .unwrap();
    let (optimized, _) = vita::scalar_locals::optimize(&program);
    let ir = llvm::emit(&optimized);
    assert!(ir.contains("; array leaf write scan/v1"));
    assert!(ir.contains("call i64 @__vita_repeat_read_scalar"));
    const EXPECTED: &str = "8\n12\n15\n8\n5\n5\n9\n5\n9\n";
    assert_program(&optimized, EXPECTED);

    let ir = llvm::emit_with_lowering_options(
        &program,
        llvm::LoweringOptions {
            native_proofs: false,
            ..llvm::LoweringOptions::default()
        },
    );
    assert!(!ir.contains("; array leaf write scan/v1"));
    redesign_support::assert_program_with_ir(&program, EXPECTED, 1_000_000, ir);
}

#[test]
fn compound_rhs_observes_the_old_value_and_selected_identity() {
    assert_output(
        r#"
        fn replace(a: i32[], saved: i32) -> i32 {
            print(a[31]);
            &saved = 60;
            &a = [90; 65];
            7
        }
        $ordinary = [5; 65];
        $target = ordinary[31];
        ordinary[31] += replace(ordinary, target);
        print(ordinary[31]); print(ordinary[32]); print(target);
        $shared = [5; 65];
        $target2 = shared[31];
        &shared[31] += replace(shared, target2);
        print(shared[31]); print(shared[32]); print(target2);
        "#,
        "5\n12\n5\n60\n5\n90\n90\n12\n",
    );
}

#[test]
fn compound_array_checks_match_interpreter_failure_order() {
    use redesign_support::assert_native_failure;
    use vita::diagnostic::FailureKind;

    for (index, expected) in [(64, FailureKind::Overflow), (65, FailureKind::Bounds)] {
        let program = redesign::check(&format!(
            r#"
            fn rhs() -> i32 {{ print(11); 1 }}
            fn update(index: usize) {{
                $a = [2147483647; 65];
                print(7);
                a[index] += rhs();
            }}
            update({index});
            "#
        ))
        .unwrap();
        assert_native_failure(&program, expected);
    }

    let program = redesign::check(
        r#"
        $a = [9; 65];
        a[23] = 2147483647;
        $i: usize = 0;
        print(7);
        * i < a.len() { a[i] += 1; i += 1; }
        "#,
    )
    .unwrap();
    let (program, _) = vita::scalar_locals::optimize(&program);
    assert!(llvm::emit(&program).contains("; array leaf write scan/v1"));
    assert_native_failure(&program, FailureKind::Overflow);
}

#[test]
fn floating_compound_updates_keep_lane_width_and_detach_aliases() {
    let program = redesign::check(
        r#"
        $a = [-1.5f32; 103];
        $b = [1.25f64; 103];
        $snapshot = a[32];
        &snapshot = 6.0f32;
        b[65] = -3.0f64;
        $i: usize = 0;
        * i < 103 { a[i] *= 2.0f32; i += 1; }
        i = 0;
        * i < 103 { b[i] -= 0.25f64; i += 1; }
        print(a[0] == -3.0f32); print(a[32] == 12.0f32); print(snapshot == 6.0f32);
        print(b[102] == 1.0f64); print(b[65] == -3.25f64);
        "#,
    )
    .unwrap();
    let (optimized, _) = vita::scalar_locals::optimize(&program);
    assert_program(&optimized, "true\ntrue\ntrue\ntrue\ntrue\n");
}
