mod redesign_support;

use redesign_support::{Scratch, assert_output};
use std::{fs, process::Command};
use vita::{diagnostic::FailureKind, interpreter::RuntimeError};

#[test]
fn annotated_array_can_rebind_to_a_different_length() {
    assert_output(
        "fn prefix($i32[] xs, $usize n) -> i32[] { xs[0..n] }
         $i32[] xs = [10, 20, 30]; $saved = xs;
         xs = prefix(xs, 1); print(xs.len()); print(saved.len());
         xs = []; xs.len()",
        "1\n3\n0\n",
    );
    redesign_support::assert_error("$i32[3] xs = [10, 20, 30]; xs = [1];");
}

#[test]
fn runtime_length_is_checked_when_rebinding_a_fixed_array() {
    assert_output(
        "fn prefix($i32[] xs, $usize n, $i32 calls) -> i32[] {
             &calls += 1; xs[0..n]
         }
         $calls = 0; $source = [10, 20, 30]; $target = [1, 2]; $old = target;
         target = prefix(source, 2, calls);
         &target[0] += 1;
         print(calls); print(source[0]); print(old[0]); target.len()",
        "1\n11\n1\n2\n",
    );
    assert_failure(
        "fn prefix($i32[] xs, $usize n) -> i32[] { xs[0..n] }
         $target = [1, 2]; target = prefix(target, 1);",
        FailureKind::ArrayLength,
    );
}

#[test]
fn rectangular_array_literals_reject_unequal_rows_and_element_types() {
    for source in [
        "$matrix = [[1, 2], [3]];",
        "$i32[][] matrix = [[1, 2], [3]];",
        "$i32[][][] cube = [[[1, 2]], [[3]]];",
        "$i32[3][2] matrix = [[1, 2, 3], [4, 5, 6]];",
        "$matrix = [[1i32, 2i32], [3u32, 4u32]];",
    ] {
        redesign_support::assert_error(source);
    }
}

#[test]
fn rectangular_arrays_use_outermost_dimension_first_and_preserve_sharing() {
    assert_output(
        r#"
        fn prefix($i32[] xs, $usize n) -> i32[] { xs[0..n] }
        $i32[2][3] fixed = [[1, 2, 3], [4, 5, 6]];
        print(fixed.len());
        print(fixed[1].len());
        $row = prefix(fixed[0], 2);
        $i32[][] matrix = [row, prefix(fixed[1], 2)];
        $saved = matrix;
        matrix[1] = prefix(fixed[0], 2);
        &matrix[1][0] += 9;
        print(fixed[0][0]);
        print(matrix[0][0]);
        print(saved[1][0]);
        print(matrix[1][1]);
        $i32[1][2][3] cube = [fixed];
        print(cube.len());
        print(cube[0].len());
        print(cube[0][0].len());
        matrix = [prefix(fixed[1], 3)];
        print(matrix.len());
        matrix[0].len()
        "#,
        "2\n3\n10\n10\n4\n2\n1\n2\n3\n1\n3\n",
    );
}

#[test]
fn rectangular_array_construction_checks_runtime_dimensions_recursively() {
    for source in [
        "fn prefix($i32[] xs, $usize n) -> i32[] { xs[0..n] }
         $a = [1, 2, 3];
         $i32[][] matrix = [prefix(a, 2), prefix(a, 3)];",
        "fn square($i32[] xs, $usize n) -> i32[][] { [xs[0..n], xs[0..n]] }
         $a = [1, 2, 3];
         $i32[][][] cube = [square(a, 2), square(a, 3)];",
    ] {
        assert_failure(source, FailureKind::ArrayLength);
    }
}

#[test]
fn ordinary_row_replacement_checks_the_existing_runtime_shape() {
    assert_failure(
        "fn prefix($i32[] xs, $usize n) -> i32[] { xs[0..n] }
         $a = [1, 2, 3];
         $i32[][] matrix = [prefix(a, 2), prefix(a, 2)];
         matrix[0] = prefix(a, 3);",
        FailureKind::ArrayLength,
    );
}

#[test]
fn shared_row_replacement_updates_the_row_with_independent_element_maps() {
    assert_output(
        r#"
        $a = [[1, 2], [3, 4]];
        $row = a[0];
        $old_element = row[0];
        $old_members = row[0..2];
        $rows = a[0..1];
        &a[0] = [7, 8];
        print(row[0]);
        print(rows[0][1]);
        print(old_element);
        print(old_members[1]);

        $source = [10, 20];
        &a[0] = source;
        &source[0] += 1;
        print(row[0]);
        row[0] = 40;
        print(row[0]);
        print(source[0]);
        source[1] = 50;
        print(source[1]);
        print(a[0][1]);

        a[0] = [60, 70];
        print(row[0]);
        a[0][0]
        "#,
        "7\n8\n1\n2\n11\n40\n11\n50\n20\n40\n60\n",
    );
}

#[test]
fn shared_parameters_can_replace_subarrays_and_assign_them_to_themselves() {
    assert_output(
        r#"
        fn replace($i32[1][2][2] cube) {
            cube[0] = [[7, 8], [9, 10]];
            cube[0] = cube[0];
        }
        $cube = [[[1, 2], [3, 4]]];
        $plane = cube[0];
        $old_row = plane[0];
        replace(&cube);
        print(cube[0][0][1]);
        print(plane[1][0]);
        old_row[0]
        "#,
        "8\n9\n1\n",
    );
}

#[test]
fn shared_subarray_replacement_checks_fixed_and_runtime_shapes() {
    redesign_support::assert_error("$a = [[1, 2]]; &a[0] = [3];");
    assert_failure(
        "fn prefix($i32[] xs, $usize n) -> i32[] { xs[0..n] }
         $a = [[1, 2]]; &a[0] = prefix(a[0], 1);",
        FailureKind::ArrayLength,
    );
    assert_failure(
        "fn plane($i32[] xs, $usize n) -> i32[][] { [xs[0..n]] }
         $a = [1, 2, 3];
         $i32[][][] cube = [plane(a, 2)];
         &cube[0] = plane(a, 3);",
        FailureKind::ArrayLength,
    );
}

#[test]
fn shared_row_and_element_writes_keep_the_target_captured_before_the_rhs() {
    assert_output(
        r#"
        $a = [[1, 2]];
        $row = a[0];
        &a[0] = true ? { a[0] = [3, 4]; [7, 8] }! { [0, 0] };
        print(row[0]);
        print(a[0][0]);
        $old = a[0][0];
        &a[0][0] += true ? { &a[0] = [10, 20]; 2 }! { 0 };
        print(old);
        a[0][0]
        "#,
        "7\n3\n5\n10\n",
    );
    assert_failure(
        "fn effect() -> i32[2] { print(1); [7, 8] }
         $a = [[1, 2]]; &a[1] = effect();",
        FailureKind::Bounds,
    );
}

#[test]
fn ordinary_nested_writes_use_the_captured_path_after_shared_row_replacement() {
    assert_output(
        r#"
        struct Data { $i32[] values }
        $Data original = .{values = [1, 2]};
        $Data short = .{values = [9]};
        $matrix = [[original]];
        $alias = matrix;
        $calls = 0;
        matrix[0][0].values[1] += true ? {
            &matrix[0] = [short];
            &calls += 1;
            3
        }! { 0 };
        print(calls);
        print(matrix[0][0].values[0]);
        print(matrix[0][0].values[1]);
        alias[0][0].values[0]
        "#,
        "1\n1\n5\n9\n",
    );
}

#[test]
fn projected_method_writeback_uses_the_captured_path_after_shared_row_replacement() {
    assert_output(
        r#"
        struct Counter { $i32 value }
        impl Counter {
            fn add($i32 n) { .value += n; }
        }
        struct Data { $Counter[] values }
        $Counter first = .{value = 1};
        $Counter second = .{value = 2};
        $Counter other = .{value = 9};
        $Data original = .{values = [first, second]};
        $Data short = .{values = [other]};
        $matrix = [[original]];
        $alias = matrix;
        matrix[0][0].values[1].add(true ? { &matrix[0] = [short]; 3 }! { 0 });
        print(matrix[0][0].values[0].value);
        print(matrix[0][0].values[1].value);
        print(second.value);
        alias[0][0].values[0].value
        "#,
        "1\n5\n2\n9\n",
    );
}

#[test]
fn shared_row_replacement_rejects_a_cycle_in_recursive_data() {
    assert_failure(
        r#"
        struct Tree { $Tree[][] children }
        $Tree leaf = .{children = []};
        $Tree[][] matrix = [[leaf]];
        $Tree branch = .{children = matrix};
        &matrix[0] = [branch];
        "#,
        FailureKind::CyclicRowRebind,
    );
}

#[test]
fn shared_row_replacement_accepts_repeated_children_in_recursive_data() {
    assert_output(
        r#"
        struct Tree { $i32 weight, $Tree[][] children }
        $Tree leaf = .{weight = 1, children = []};
        $Tree branch = .{weight = 2, children = [[leaf, leaf]]};
        $matrix = [[leaf]];
        $row = matrix[0];
        &matrix[0] = [branch];
        print(row[0].weight);
        row[0].children[0][1].weight
        "#,
        "2\n1\n",
    );
}

#[test]
fn rectangular_array_narrowing_checks_fixed_inner_dimensions() {
    let source = "fn matrix($i32[] xs, $usize n) -> i32[][] { [xs[0..n], xs[0..n]] }
                  $a = [1, 2, 3];";
    assert_output(
        &format!("{source} $i32[2][3] fixed = matrix(a, 3); &fixed[1][2] += 1; a[2]"),
        "4\n",
    );
    assert_failure(
        &format!("{source} $i32[2][3] fixed = matrix(a, 2);"),
        FailureKind::ArrayLength,
    );
}

#[test]
fn branch_results_keep_the_selected_inner_dimensions() {
    for choice in [
        "flag ? { [[1, 2]] }! { [[3]] }",
        "flag => { true => [[1, 2]], false => [[3]] }",
    ] {
        let source = format!(
            "fn choose($bool flag) -> i32[1][] {{ {choice} }}
             $i32[1][1] fitted = choose(false); fitted[0][0]"
        );
        assert_output(&source, "3\n");
        assert_failure(
            &source.replace("choose(false)", "choose(true)"),
            FailureKind::ArrayLength,
        );
    }
}

#[test]
fn rectangular_arrays_accept_empty_axes() {
    assert_output(
        "$i32[2][0] rows = [[], []];
         $i32[0][3] no_rows = [];
         print(rows.len()); print(rows[1].len()); no_rows.len()",
        "2\n0\n0\n",
    );
}

#[test]
fn empty_matrix_shapes_survive_slicing_and_dynamic_annotations() {
    let source = "fn empty($i32[] xs, $usize n) -> i32[][] {
                      $i32[][] matrix = [xs[0..n], xs[0..n]];
                      matrix[1..1]
                  }
                  $a = [1, 2, 3];";
    assert_output(
        &format!(
            "{source}
             $i32[0][3] sliced = empty(a, 3);
             $i32[][] erased = sliced;
             $i32[0][3] narrowed = erased;
             $i32[0][][] no_witness = [];
             $i32[0][0][0] zeros = no_witness;
             print(narrowed.len()); zeros.len()"
        ),
        "0\n0\n",
    );
    assert_failure(
        &format!("{source} $i32[0][2] wrong = empty(a, 3);"),
        FailureKind::ArrayLength,
    );
    assert_failure(
        &format!("{source} $i32[][][] cube = [empty(a, 2), empty(a, 3)];"),
        FailureKind::ArrayLength,
    );
    assert_failure(
        "$i32[0][][] no_witness = []; $i32[0][0][3] wrong = no_witness;",
        FailureKind::ArrayLength,
    );
}

#[test]
fn scalar_binding_and_call_sharing() {
    assert_output(
        r#"
        fn inc($i32 x) {
            x += 1;
            x
        }

        fn bump($i32 x) {
            &x += 1;
        }

        fn main() {
            $a = 5;
            $b = a;
            $c = 20;
            $same = 5;
            &b += 1;
            b = c;
            &b += 1;
            $d = inc(a);
            $e = inc(&a);
            bump(e);
            $active = false;
            ? c == 21 {
                active = true;
            }
            ? active {
                &d += 1;
            }
            a * 100000 + b * 1000 + c * 10 + d + e + same
        }
        "#,
        "821231\n",
    );
}

#[test]
fn array_aliases_slice_ranges_and_parameters_share_individual_cells() {
    assert_output(
        r#"
        fn bump($i32[] view) {
            view[0] += 1;
        }
        fn main() {
            $a = [10, 20, 30];
            $b = a;
            $saved = b[1];
            $i32[] window = a[0..2];
            b[1] += 5;
            &window[1] += 1;
            bump(&window);
            bump(a);
            print(a[0]);
            print(a[1]);
            print(b[0]);
            print(b[1]);
            print(window[1]);
            print(saved);
            $empty = a[3..3];
            $total = 0;
            * $n:empty { total += n; }
            * $n:window { total += n; }
            total
        }
        "#,
        "11\n21\n11\n25\n21\n21\n32\n",
    );
}

#[test]
fn branch_selection_and_rhs_effects_keep_the_original_update_target() {
    assert_output(
        r#"
        fn main() {
            $a = 5;
            $b = a;
            $c = 20;
            &b += true ? { b = c; 1 }!{ 100 };
            $array = [a, c];
            $old = array;
            &array[0] += true ? { array = [100, 200]; 2 }!{ 200 };
            print(a);
            print(b);
            print(old[0]);
            array[0]
        }
        "#,
        "8\n20\n8\n100\n",
    );
}

#[test]
fn receiver_writeback_and_returned_field_references_follow_current_mapping() {
    assert_output(
        r#"
        struct Counter { $value, $limit, }
        impl Counter {
            fn init() { .{value = 10, limit = 20} }
            fn get() { .value }
            fn add($n) { .value += n; .value }
            fn raise_limit($n) { .limit += n; }
        }
        fn main() {
            $a = Counter::init();
            $b = a;
            $n = a.get();
            print(b.add(4));
            (&b).raise_limit(1);
            (&b).add(1);
            &n += 2;
            print(a.get());
            print(b.get());
            print(a.limit);
            b.limit
        }
        "#,
        "14\n12\n15\n21\n21\n",
    );
}

#[test]
fn nested_writes_preserve_unmodified_array_positions_and_saved_views() {
    assert_output(
        r#"
        struct Data { $i32[3] samples, }
        impl Data { fn init() { .{samples = [10, 20, 30]} } }
        struct Outer { $Data data, }
        impl Outer { fn init() { .{data = Data::init()} } }
        fn main() {
            $a = Outer::init();
            $b = a;
            $saved = b.data.samples;
            b.data.samples[1] += 5;
            &saved[1] += 1;
            &b.data.samples[0] += 2;
            print(a.data.samples[1]);
            print(b.data.samples[1]);
            print(saved[1]);
            print(a.data.samples[0]);
            print(b.data.samples[0]);
            saved[0]
        }
        "#,
        "21\n25\n21\n12\n12\n12\n",
    );
}

#[test]
fn split_views_retain_only_their_logical_ranges_across_multiple_chunks() {
    let elements = (0..137)
        .map(|value| value.to_string())
        .collect::<Vec<_>>()
        .join(",");
    assert_output(
        &format!(
            r#"
            fn main() {{
                $a = [{elements}];
                $outer = a[13..122];
                $inner = outer[18..85];
                $again = inner[1..65];
                $alias = again;
                alias[30] += 2000;
                &alias[0] += 1000;
                &inner[31] += 1000;
                &a[96] += 1000;
                print(a[32]);
                print(again[30]);
                print(alias[30]);
                print(outer[83]);
                print(inner[65]);
                print(alias[63]);
                a[136]
            }}
            "#
        ),
        "1032\n1062\n2062\n1096\n1096\n95\n136\n",
    );
}

#[test]
fn invalid_view_ranges_and_updates_fail_before_rhs_is_evaluated() {
    for source in [
        "$a = [10, 20, 30]; $b = a[2..1]; b.len()",
        "$a = [10, 20, 30]; $b = a[1..4]; b.len()",
        "fn rhs() { print(91); 2 } $a = [10]; &a[1] += rhs(); a[0]",
    ] {
        assert_failure(source, FailureKind::Bounds);
    }
}

fn assert_failure(source: &str, expected: FailureKind) {
    let program = vita::redesign::check(source).unwrap();
    let (result, output) = vita::interpreter::execute(&program, 100_000);
    let Err(RuntimeError::Failure { kind, span }) = result else {
        panic!("expected a checked failure, got {result:?} for {source}");
    };
    assert_eq!(kind, expected);
    assert!(output.is_empty());
    let scratch = Scratch::new();
    let input = scratch.0.join("failure.ll");
    fs::write(&input, vita::llvm::emit(&program)).unwrap();
    assert!(
        Command::new("opt")
            .args(["-passes=verify", "-disable-output"])
            .arg(&input)
            .status()
            .unwrap()
            .success()
    );
    for level in ["-O0", "-O2"] {
        let executable = scratch.0.join("failure");
        let build = Command::new("clang")
            .arg(level)
            .arg(&input)
            .arg("-o")
            .arg(&executable)
            .output()
            .unwrap();
        assert!(build.status.success(), "{build:?}");
        let run = Command::new(executable).output().unwrap();
        assert_eq!(run.status.code(), Some(70));
        assert!(run.stdout.is_empty());
        assert_eq!(
            String::from_utf8(run.stderr).unwrap(),
            expected.diagnostic(span)
        );
    }
}

#[test]
fn projected_assignment_rebinds_scalar_and_aggregate_references() {
    assert_output(
        r#"
        struct Data { $i32[2] samples, }
        impl Data { fn init() { .{samples = [10, 20]} } }
        fn main() {
            $a = Data::init();
            $b = a;
            $original = a.samples[0];
            $source = 100;
            b.samples[0] = source;
            &source += 1;
            print(b.samples[0]);
            print(original);
            $replacement = [50, 60];
            b.samples = replacement;
            &replacement[1] += 2;
            &b.samples[0] += 3;
            print(a.samples[1]);
            print(b.samples[1]);
            replacement[0]
        }
        "#,
        "101\n10\n20\n62\n53\n",
    );
}

#[test]
fn projected_methods_update_only_the_captured_receiver_place() {
    assert_output(
        r#"
        struct Counter { $value, $limit, }
        impl Counter {
            fn init() { .{value = 10, limit = 20} }
            fn get() { .value }
            fn add($n) { .value += n; .value }
            fn set($n) { .value = n; }
            fn raise_limit($n) { .limit += n; }
        }
        struct Data { $Counter[2] counters, }
        impl Data {
            fn init() { .{counters = [Counter::init(), Counter::init()]} }
            fn forward($usize i, $i32 n) { .counters[i].add(n); }
        }
        fn index($i32 seen) { &seen += 1; 0usize }
        fn main() {
            $a = Data::init();
            $b = a;
            $found = 0;
            $saved = b.counters[0];
            print(b.counters[index(found)].add(4));
            (&b.counters[0]).raise_limit(2);
            (&b).forward(1, 3);
            $value = 50;
            b.counters[0].set(value);
            &value += 1;
            print(found);
            print(b.counters[0].get());
            print(saved.get());
            print(saved.limit);
            print(b.counters[1].get());
            a.counters[1].get()
        }
        "#,
        "14\n1\n51\n10\n22\n13\n13\n",
    );
}

#[test]
fn projected_call_checks_bounds_before_evaluating_arguments() {
    assert_failure(
        r#"
        struct Counter { $n, }
        impl Counter {
            fn init() { .{n = 1} }
            fn add($x) { .n += x; }
        }
        fn effect() { print(1); 42 }
        $values = [Counter::init()];
        values[1].add(effect());
        "#,
        FailureKind::Bounds,
    );
}

#[test]
fn shared_array_field_replacement_preserves_aliases_and_escaped_cells() {
    assert_output(
        r#"
        struct Data { $i32[2] items }
        $Data data = .{items = [1, 2]};
        $alias = data;
        $items = data.items;
        $element = items[0];
        $window = items[0..2];
        $source = [7, 8];
        &data.items = source;
        &source[0] += 1;
        print(alias.items[0]);
        print(items[1]);
        &element += 2;
        print(window[0]);
        print(window[1]);
        items[0] = 9;
        source[0] = 10;
        print(items[0]);
        print(source[0]);
        print(alias.items[0]);
        data.items = [11, 12];
        print(alias.items[1]);
        data.items[0]
        "#,
        "8\n8\n3\n2\n9\n10\n8\n8\n11\n",
    );
}

#[test]
fn shared_receiver_replaces_nested_array_fields() {
    assert_output(
        r#"
        struct Data { $i32[2][2] items }
        struct Outer { $Data data }
        impl Outer {
            fn replace($i32[2][2] items) {
                .data.items = items;
                .data.items = .data.items;
            }
        }
        $Data data = .{items = [[1, 2], [3, 4]]};
        $Outer outer = .{data = data};
        $alias = outer;
        $items = data.items;
        $old_row = items[0];
        $source = [[7, 8], [9, 10]];
        (&alias).replace(source);
        &source[1][1] += 1;
        print(outer.data.items[0][1]);
        print(items[1][1]);
        old_row[0]
        "#,
        "8\n11\n1\n",
    );
}

#[test]
fn shared_array_field_replacement_checks_fixed_and_runtime_shapes() {
    for source in [
        "struct Data { $i32[2] items }
         $Data data = .{items = [1, 2]}; &data.items = [3];",
        "struct Data { $i32[] items }
         $Data data = .{items = [1, 2]}; &data.items = [3u32, 4u32];",
    ] {
        redesign_support::assert_error(source);
    }
    assert_failure(
        "fn prefix($i32[] xs, $usize n) -> i32[] { xs[0..n] }
         struct Data { $i32[2] items }
         $Data data = .{items = [1, 2]}; &data.items = prefix(data.items, 1);",
        FailureKind::ArrayLength,
    );
    assert_failure(
        "fn matrix($i32[] xs, $usize n) -> i32[][] { [xs[0..n]] }
         struct Data { $i32[][] items }
         $source = [1, 2, 3];
         $Data data = .{items = matrix(source, 2)}; &data.items = matrix(source, 3);",
        FailureKind::ArrayLength,
    );
}

#[test]
fn shared_array_field_replacement_rejects_a_cycle_in_recursive_data() {
    assert_failure(
        r#"
        struct Tree { $Tree[] children }
        $Tree leaf = .{children = []};
        $Tree branch = .{children = [leaf]};
        &branch.children = [branch];
        "#,
        FailureKind::CyclicRowRebind,
    );
}

#[test]
fn shared_receiver_rejects_record_rebinding_before_evaluating_rhs() {
    assert_failure(
        r#"
        struct Item { $i32 value }
        struct Data { $Item item }
        fn effect() -> Item { print(1); .{value = 7} }
        impl Data {
            fn init() { .{item = .{value = 10}} }
            fn reset() { .item = effect(); }
        }
        $data = Data::init();
        (&data).reset();
        "#,
        FailureKind::SharedAggregateRebind,
    );
    redesign_support::assert_error(
        "struct Item { $i32 value } struct Data { $Item item }
         $Item item = .{value = 10}; $Data data = .{item = item}; &data.item = item;",
    );
}

#[test]
fn projected_shared_text_assignment_keeps_the_new_backing_live() {
    assert_output(
        r#"
        struct Label { $str name, }
        impl Label {
            fn init() { .{name = "original"} }
            fn set($str value) { .name = value; }
        }
        $label = Label::init();
        $other = label;
        (&other).set("replacement");
        label.name
        "#,
        "replacement\n",
    );
}
