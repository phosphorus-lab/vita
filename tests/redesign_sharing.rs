mod redesign_support;

use redesign_support::{Scratch, assert_output};
use std::{fs, process::Command};
use vita::{diagnostic::FailureKind, interpreter::RuntimeError};

#[test]
fn shared_root_array_replacement_preserves_aliases_and_captures_the_target() {
    assert_output(
        r#"
        fn replace(target: i32[], source: i32[]) { &target = source; }
        fn rebind(target: i32[]) { target = [90]; }
        $a = [1, 2]; $b = a; $old = b[0]; $source = [7, 8];
        &b = source;
        print(a[0]); print(b[1]); print(old);
        &source[1] += 1; print(a[1]);
        rebind(&b); print(b[0]);
        &b = true ? { b = [3, 4]; [5, 6] }! { source };
        print(a[0]); print(b[0]);
        replace(a, b); &a = a; a[1]
        "#,
        "7\n8\n1\n9\n7\n5\n3\n4\n",
    );
}

#[test]
fn shared_root_records_and_enums_preserve_identity() {
    assert_output(
        r#"
        struct Point { x: i32 }
        enum State { Idle, At(Point) }
        $point: Point = .{x = 1}; $alias = point; $x = point.x;
        &point = .{x = 9}; print(alias.x); print(x);
        $state = State::Idle; $saved = state;
        &state = State::At(point);
        $p = saved => { State::At(value) => value, _ => .{x = 0} };
        &state = State::Idle;
        print(saved => { State::Idle => 1, _ => 0 });
        p.x
        "#,
        "9\n1\n1\n9\n",
    );
}

#[test]
fn shared_root_replacement_checks_shape_type_and_cycles() {
    redesign_support::assert_error("$a = [1, 2]; &a = [3];");
    redesign_support::assert_error(
        "struct A { x: i32 } struct B { x: i32 }
        $a: A = .{x = 1}; $b: B = .{x = 2}; &a = b;",
    );
    assert_failure(
        "$a: i32[][] = [[1, 2]]; &a = [[3]];",
        FailureKind::ArrayLength,
    );
    assert_failure(
        "enum List { End, Next(List) } $list = List::End; &list = List::Next(list);",
        FailureKind::CyclicAggregateRebind,
    );
}

#[test]
fn annotated_array_can_rebind_to_a_different_length() {
    assert_output(
        "fn prefix(xs: i32[], n: usize) -> i32[] { xs[0..n] }
         $xs: i32[] = [10, 20, 30]; $saved = xs;
         xs = prefix(xs, 1); print(xs.len()); print(saved.len());
         xs = []; xs.len()",
        "1\n3\n0\n",
    );
    redesign_support::assert_error("$xs: i32[3] = [10, 20, 30]; xs = [1];");
}

#[test]
fn runtime_length_is_checked_when_rebinding_a_fixed_array() {
    assert_output(
        "fn prefix(xs: i32[], n: usize, calls: i32) -> i32[] {
             &calls += 1; xs[0..n]
         }
         $calls = 0; $source = [10, 20, 30]; $target = [1, 2]; $old = target;
         target = prefix(source, 2, calls);
         &target[0] += 1;
         print(calls); print(source[0]); print(old[0]); target.len()",
        "1\n11\n1\n2\n",
    );
    assert_failure(
        "fn prefix(xs: i32[], n: usize) -> i32[] { xs[0..n] }
         $target = [1, 2]; target = prefix(target, 1);",
        FailureKind::ArrayLength,
    );
}

#[test]
fn rectangular_array_literals_reject_unequal_rows_and_element_types() {
    for source in [
        "$matrix = [[1, 2], [3]];",
        "$matrix: i32[][] = [[1, 2], [3]];",
        "$cube: i32[][][] = [[[1, 2]], [[3]]];",
        "$matrix: i32[3][2] = [[1, 2, 3], [4, 5, 6]];",
        "$matrix = [[1i32, 2i32], [3u32, 4u32]];",
    ] {
        redesign_support::assert_error(source);
    }
}

#[test]
fn rectangular_arrays_use_outermost_dimension_first_and_preserve_sharing() {
    assert_output(
        r#"
        fn prefix(xs: i32[], n: usize) -> i32[] { xs[0..n] }
        $fixed: i32[2][3] = [[1, 2, 3], [4, 5, 6]];
        print(fixed.len());
        print(fixed[1].len());
        $row = prefix(fixed[0], 2);
        $matrix: i32[][] = [row, prefix(fixed[1], 2)];
        $saved = matrix;
        matrix[1] = prefix(fixed[0], 2);
        &matrix[1][0] += 9;
        print(fixed[0][0]);
        print(matrix[0][0]);
        print(saved[1][0]);
        print(matrix[1][1]);
        $cube: i32[1][2][3] = [fixed];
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
        "fn prefix(xs: i32[], n: usize) -> i32[] { xs[0..n] }
         $a = [1, 2, 3];
         $matrix: i32[][] = [prefix(a, 2), prefix(a, 3)];",
        "fn square(xs: i32[], n: usize) -> i32[][] { [xs[0..n], xs[0..n]] }
         $a = [1, 2, 3];
         $cube: i32[][][] = [square(a, 2), square(a, 3)];",
    ] {
        assert_failure(source, FailureKind::ArrayLength);
    }
}

#[test]
fn ordinary_row_replacement_checks_the_existing_runtime_shape() {
    assert_failure(
        "fn prefix(xs: i32[], n: usize) -> i32[] { xs[0..n] }
         $a = [1, 2, 3];
         $matrix: i32[][] = [prefix(a, 2), prefix(a, 2)];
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
        fn replace(cube: i32[1][2][2]) {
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
        "fn prefix(xs: i32[], n: usize) -> i32[] { xs[0..n] }
         $a = [[1, 2]]; &a[0] = prefix(a[0], 1);",
        FailureKind::ArrayLength,
    );
    assert_failure(
        "fn plane(xs: i32[], n: usize) -> i32[][] { [xs[0..n]] }
         $a = [1, 2, 3];
         $cube: i32[][][] = [plane(a, 2)];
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
        struct Data { values: i32[] }
        $original: Data = .{values = [1, 2]};
        $short: Data = .{values = [9]};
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
        struct Counter { value: i32 }
        impl Counter {
            fn add(n: i32) { .value += n; }
        }
        struct Data { values: Counter[] }
        $first: Counter = .{value = 1};
        $second: Counter = .{value = 2};
        $other: Counter = .{value = 9};
        $original: Data = .{values = [first, second]};
        $short: Data = .{values = [other]};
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
        struct Tree { children: Tree[][] }
        $leaf: Tree = .{children = []};
        $matrix: Tree[][] = [[leaf]];
        $branch: Tree = .{children = matrix};
        &matrix[0] = [branch];
        "#,
        FailureKind::CyclicRowRebind,
    );
}

#[test]
fn shared_row_replacement_accepts_repeated_children_in_recursive_data() {
    assert_output(
        r#"
        struct Tree { weight: i32, children: Tree[][] }
        $leaf: Tree = .{weight = 1, children = []};
        $branch: Tree = .{weight = 2, children = [[leaf, leaf]]};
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
    let source = "fn matrix(xs: i32[], n: usize) -> i32[][] { [xs[0..n], xs[0..n]] }
                  $a = [1, 2, 3];";
    assert_output(
        &format!("{source} $fixed: i32[2][3] = matrix(a, 3); &fixed[1][2] += 1; a[2]"),
        "4\n",
    );
    assert_failure(
        &format!("{source} $fixed: i32[2][3] = matrix(a, 2);"),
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
            "fn choose(flag: bool) -> i32[1][] {{ {choice} }}
             $fitted: i32[1][1] = choose(false); fitted[0][0]"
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
        "$rows: i32[2][0] = [[], []];
         $no_rows: i32[0][3] = [];
         print(rows.len()); print(rows[1].len()); no_rows.len()",
        "2\n0\n0\n",
    );
}

#[test]
fn empty_matrix_shapes_survive_slicing_and_dynamic_annotations() {
    let source = "fn empty(xs: i32[], n: usize) -> i32[][] {
                      $matrix: i32[][] = [xs[0..n], xs[0..n]];
                      matrix[1..1]
                  }
                  $a = [1, 2, 3];";
    assert_output(
        &format!(
            "{source}
             $sliced: i32[0][3] = empty(a, 3);
             $erased: i32[][] = sliced;
             $narrowed: i32[0][3] = erased;
             $no_witness: i32[0][][] = [];
             $zeros: i32[0][0][0] = no_witness;
             print(narrowed.len()); zeros.len()"
        ),
        "0\n0\n",
    );
    assert_failure(
        &format!("{source} $wrong: i32[0][2] = empty(a, 3);"),
        FailureKind::ArrayLength,
    );
    assert_failure(
        &format!("{source} $cube: i32[][][] = [empty(a, 2), empty(a, 3)];"),
        FailureKind::ArrayLength,
    );
    assert_failure(
        "$no_witness: i32[0][][] = []; $wrong: i32[0][0][3] = no_witness;",
        FailureKind::ArrayLength,
    );
}

#[test]
fn scalar_binding_and_call_sharing() {
    assert_output(
        r#"
        fn inc(x: i32) {
            x += 1;
            x
        }

        fn bump(x: i32) {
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
        fn bump(view: i32[]) {
            view[0] += 1;
        }
        fn main() {
            $a = [10, 20, 30];
            $b = a;
            $saved = b[1];
            $window: i32[] = a[0..2];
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
            * n:empty { total += n; }
            * n:window { total += n; }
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
        struct Counter { value, limit, }
        impl Counter {
            fn init() { .{value = 10, limit = 20} }
            fn get() { .value }
            fn add(n) { .value += n; .value }
            fn raise_limit(n) { .limit += n; }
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
        struct Data { samples: i32[3], }
        impl Data { fn init() { .{samples = [10, 20, 30]} } }
        struct Outer { data: Data, }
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
    assert_failure_after_output(source, expected, "");
}

fn assert_failure_after_output(source: &str, expected: FailureKind, expected_output: &str) {
    let program = vita::redesign::check(source).unwrap();
    let (result, output) = vita::interpreter::execute(&program, 100_000);
    let Err(RuntimeError::Failure { kind, span }) = result else {
        panic!("expected a checked failure, got {result:?} for {source}");
    };
    assert_eq!(kind, expected);
    assert_eq!(output, expected_output);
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
        assert_eq!(run.stdout, expected_output.as_bytes());
        assert_eq!(
            String::from_utf8(run.stderr).unwrap(),
            expected.diagnostic(span)
        );
    }
}

#[test]
fn ordinary_element_rebind_keeps_the_captured_entries_across_shared_replacement() {
    assert_output(
        r#"
        $target = [10, 20]; $alias = target; $old = target[0];
        $replacement = 99;
        target[0] = true ? { &target = [30, 40]; replacement }! { replacement };
        &replacement += 1;
        print(target[0]); print(target[1]);
        print(alias[0]); print(alias[1]); print(old);
        "#,
        "100\n20\n30\n40\n10\n",
    );
    assert_failure(
        "fn rhs() { print(91); 2 } $a = [10]; a[1] = rhs(); a[0]",
        FailureKind::Bounds,
    );
}

#[test]
fn projected_assignment_rebinds_scalar_and_aggregate_references() {
    assert_output(
        r#"
        struct Data { samples: i32[2], }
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
        struct Counter { value, limit, }
        impl Counter {
            fn init() { .{value = 10, limit = 20} }
            fn get() { .value }
            fn add(n) { .value += n; .value }
            fn set(n) { .value = n; }
            fn raise_limit(n) { .limit += n; }
        }
        struct Data { counters: Counter[2], }
        impl Data {
            fn init() { .{counters = [Counter::init(), Counter::init()]} }
            fn forward(i: usize, n: i32) { .counters[i].add(n); }
        }
        fn index(seen: i32) { &seen += 1; 0usize }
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
        struct Counter { n, }
        impl Counter {
            fn init() { .{n = 1} }
            fn add(x) { .n += x; }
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
        struct Data { items: i32[2] }
        $data: Data = .{items = [1, 2]};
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
        struct Data { items: i32[2][2] }
        struct Outer { data: Data }
        impl Outer {
            fn replace(items: i32[2][2]) {
                .data.items = items;
                .data.items = .data.items;
            }
        }
        $data: Data = .{items = [[1, 2], [3, 4]]};
        $outer: Outer = .{data = data};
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
        "struct Data { items: i32[2] }
         $data: Data = .{items = [1, 2]}; &data.items = [3];",
        "struct Data { items: i32[] }
         $data: Data = .{items = [1, 2]}; &data.items = [3u32, 4u32];",
    ] {
        redesign_support::assert_error(source);
    }
    assert_failure(
        "fn prefix(xs: i32[], n: usize) -> i32[] { xs[0..n] }
         struct Data { items: i32[2] }
         $data: Data = .{items = [1, 2]}; &data.items = prefix(data.items, 1);",
        FailureKind::ArrayLength,
    );
    assert_failure(
        "fn matrix(xs: i32[], n: usize) -> i32[][] { [xs[0..n]] }
         struct Data { items: i32[][] }
         $source = [1, 2, 3];
         $data: Data = .{items = matrix(source, 2)}; &data.items = matrix(source, 3);",
        FailureKind::ArrayLength,
    );
}

#[test]
fn shared_array_field_replacement_rejects_a_cycle_in_recursive_data() {
    assert_failure(
        r#"
        struct Tree { children: Tree[] }
        $leaf: Tree = .{children = []};
        $branch: Tree = .{children = [leaf]};
        &branch.children = [branch];
        "#,
        FailureKind::CyclicRowRebind,
    );
}

#[test]
fn shared_record_replacement_preserves_aliases_to_the_record_and_its_fields() {
    assert_output(
        r#"
        struct Item { value: i32 }
        struct Data { item: Item }
        impl Data {
            fn replace(source: Item) {
                .item = source;
                .item = .item;
            }
        }
        $original: Item = .{value = 10};
        $data: Data = .{item = original};
        $alias = data;
        $saved = data.item;
        $old_field = saved.value;
        $source: Item = .{value = 7};
        (&data).replace(source);
        &source.value += 1;
        print(alias.item.value);
        print(saved.value);
        &old_field += 2;
        print(old_field);
        saved.value = 20;
        source.value = 30;
        print(saved.value);
        print(source.value);
        print(alias.item.value);
        data.item = source;
        print(data.item.value);
        alias.item.value
        "#,
        "8\n8\n12\n20\n30\n8\n30\n8\n",
    );
}

#[test]
fn shared_record_replacement_keeps_the_target_captured_before_the_rhs() {
    assert_output(
        r#"
        struct Item { value: i32 }
        struct Data { item: Item }
        $original: Item = .{value = 1};
        $detached: Item = .{value = 2};
        $source: Item = .{value = 3};
        $data: Data = .{item = original};
        &data.item = true ? { print(4); data.item = detached; source }! { original };
        print(original.value);
        data.item.value
        "#,
        "4\n3\n2\n",
    );
}

#[test]
fn ordinary_nested_write_uses_the_captured_path_after_shared_record_replacement() {
    assert_output(
        r#"
        struct Item { values: i32[] }
        struct Data { item: Item }
        $original: Item = .{values = [1, 2]};
        $short: Item = .{values = [9]};
        $data: Data = .{item = original};
        $alias = data;
        data.item.values[1] += true ? { &data.item = short; 3 }! { 0 };
        print(data.item.values[0]);
        print(data.item.values[1]);
        alias.item.values[0]
        "#,
        "1\n5\n9\n",
    );
}

#[test]
fn shared_aggregate_replacement_requires_the_same_nominal_type() {
    for source in [
        "struct Item { value: i32 } struct Other { value: i32 }
         struct Data { item: Item }
         $data: Data = .{item = .{value = 1}}; $other: Other = .{value = 2};
         &data.item = other;",
        "enum Item<T> { Value(T) }
         struct Data { item: Item<i32> }
         $data: Data = .{item = Item::Value(1)}; $other: Item<u32> = Item::Value(2u32);
         &data.item = other;",
    ] {
        let error = vita::redesign::check(source).unwrap_err();
        assert!(error.message.contains("expected"), "{error:?}");
    }
}

#[test]
fn shared_enum_replacement_updates_variant_and_preserves_payload_cells() {
    assert_output(
        r#"
        enum State { Count(i32), Text(str), Empty }
        struct Data { state: State }
        fn number(state: State) {
            state => { State::Count(n) => n, _ => 0 }
        }
        fn replace(data: Data, source: State) {
            data.state = source;
        }
        $old = 10;
        $data: Data = .{state = State::Count(old)};
        $saved = data.state;
        $alias = data;
        $payload = saved => { State::Count(n) => n, _ => 0 };
        replace(&data, State::Text("new"));
        saved => { State::Text(text) => print(text), _ => print("wrong") };
        &payload += 2;
        print(old);
        $count = 7;
        $source = State::Count(count);
        &data.state = source;
        &data.state = data.state;
        &count += 1;
        print(number(alias.state));
        data.state = State::Empty;
        print(number(data.state));
        print(number(alias.state));
        &alias.state = State::Empty;
        print(number(saved));
        number(source)
        "#,
        "new\n12\n8\n0\n8\n0\n8\n",
    );
}

#[test]
fn shared_array_index_replacement_updates_record_and_enum_aliases() {
    assert_output(
        r#"
        struct Item { value: i32 }
        enum State { Count(i32), Empty }
        $first: Item = .{value = 1};
        $next: Item = .{value = 2};
        $items = [first];
        $states = [State::Empty];
        $saved_item = items[0];
        $saved_state = states[0];
        &items[0] = next;
        &states[0] = State::Count(next.value);
        &next.value += 3;
        print(saved_item.value);
        saved_state => { State::Count(n) => n, State::Empty => 0 }
        "#,
        "5\n5\n",
    );
}

#[test]
fn shared_record_replacement_rejects_an_indirect_cycle_after_the_rhs() {
    assert_failure_after_output(
        r#"
        struct Tree { children: Tree[] }
        struct Owner { tree: Tree }
        fn branch(tree: Tree) -> Tree { print(1); .{children = [tree]} }
        $leaf: Tree = .{children = []};
        $owner: Owner = .{tree = leaf};
        &owner.tree = branch(leaf);
        "#,
        FailureKind::CyclicAggregateRebind,
        "1\n",
    );
}

#[test]
fn shared_enum_replacement_rejects_a_cycle_through_its_payload() {
    assert_failure(
        r#"
        enum List { End, Next(List) }
        struct Owner { list: List }
        $owner: Owner = .{list = List::End};
        &owner.list = List::Next(owner.list);
        "#,
        FailureKind::CyclicAggregateRebind,
    );
}

#[test]
fn projected_shared_text_assignment_keeps_the_new_backing_live() {
    assert_output(
        r#"
        struct Label { name: str, }
        impl Label {
            fn init() { .{name = "original"} }
            fn set(value: str) { .name = value; }
        }
        $label = Label::init();
        $other = label;
        (&other).set("replacement");
        label.name
        "#,
        "replacement\n",
    );
}

#[test]
fn signed_minimum_abs_fails_before_a_result_is_observable() {
    for source in [
        "$n: i32 = -2147483648; print(n.abs());",
        "$n: i64 = -9223372036854775808; print(n.abs());",
        "$n: i128 = -170141183460469231731687303715884105728; print(n.abs());",
    ] {
        assert_failure(source, FailureKind::Overflow);
    }
}

#[test]
fn unwrap_err_stops_at_the_call_site() {
    assert_failure_after_output(
        r#"print(1); print(i32::parse("oops").unwrap()); print(2);"#,
        FailureKind::UnwrapErr,
        "1\n",
    );
}

#[test]
fn repeat_expressions_create_fresh_values_and_preserve_explicit_aliases() {
    assert_output(
        r#"
        struct Pair { shared: i32, fresh: i32 }
        enum Flag { On, Off }
        $x = 3;
        $zeros: [i32; 3] = [0; 3];
        &zeros[0] = 7;
        print(zeros[0]); print(zeros[1]);
        $shared = [x; 3];
        &shared[1] = 6;
        print(x); print(shared[0]);
        shared[0] = 9;
        print(x);
        $pairs: [Pair; 2] = [.{ shared = x, fresh = 0 }; 2];
        &pairs[0].fresh = 4;
        &pairs[1].shared = 8;
        print(pairs[1].fresh); print(pairs[0].shared); print(x);
        $matrix: [[i32; 2]; 3] = [[x, 1]; 3];
        &matrix[0][1] = 5;
        print(matrix[1][1]);
        $flags = [Flag::Off; 2];
        &flags[0] = Flag::On;
        flags[1] => { Flag::On => print(1), Flag::Off => print(0) };
        "#,
        "7\n0\n6\n6\n6\n0\n8\n8\n1\n0\n",
    );
}

#[test]
fn repeat_count_is_evaluated_once_and_initializer_runs_in_order() {
    assert_output(
        r#"
        fn count(n: usize) -> usize { print(90); n }
        fn next(x: i32) -> i32 { &x += 1; print(x); x + 0 }
        $x = 0;
        $items = [next(x); count(3)];
        print(items[0]); print(items[2]);
        $empty = [next(x); count(0)];
        print(empty.len()); print(x);
        fn f(n: usize) -> i32 {
            $xs: i32[] = [{ return 42; }; n];
            99
        }
        print(f(0)); print(f(1));
        "#,
        "90\n1\n2\n3\n1\n3\n90\n0\n3\n99\n42\n",
    );
}

#[test]
fn repeat_checks_counts_and_runtime_row_shapes() {
    for source in [
        "$a: [i32; 3] = [0; 2];",
        "$a = [0; -1];",
        "$a = [0; true];",
        "$a = [0; 1.5];",
    ] {
        redesign_support::assert_error(source);
    }
    assert_failure(
        "fn fill(n: usize) -> [i32; 3] { [1; n] } fill(2).len()",
        FailureKind::ArrayLength,
    );
    assert_failure(
        "fn row(xs: i32[], n: usize) -> i32[] { &n += 1; xs[0..n] }
         $n = 0usize; $xs = [1, 2, 3]; $rows = [row(xs,n); 2]; rows.len()",
        FailureKind::ArrayLength,
    );
}

#[test]
fn repeat_can_return_after_initializing_part_of_an_array() {
    assert_output(
        r#"
        struct Record { message: str }
        fn build(count: usize, saved: str) -> i32 {
            $calls = 0;
            $values = [{
                calls += 1;
                ? calls == 3 { return calls; }
                Record { message = saved }
            }; count];
            print(values.len());
            calls
        }
        $saved = "held";
        print(build(0, saved));
        print(build(2, saved));
        print(build(128, saved));
        print(saved);
        "#,
        "0\n0\n2\n2\n3\nheld\n",
    );
}

#[test]
fn repeat_rejects_oversized_allocation_before_evaluating_the_initializer() {
    assert_failure_after_output(
        r#"
        fn count() -> usize { print(1); 18446744073709551615usize }
        fn seed() -> i32 { print(2); 0 }
        $items = [seed(); count()];
        print(items.len());
        "#,
        FailureKind::Allocation,
        "1\n",
    );
}

#[test]
fn repeat_checks_constant_allocation_before_a_returning_initializer() {
    assert_failure_after_output(
        r#"
        fn build() -> i32 {
            $items: i32[] = [{ print(1); return 42; }; 18446744073709551615usize];
        }
        print(build());
        "#,
        FailureKind::Allocation,
        "",
    );
    assert_output(
        r#"
        fn build() -> i32 { [{ return 42; }; 2] }
        print(build());
        "#,
        "42\n",
    );
}

#[test]
fn named_array_dimensions_capture_values_before_the_initializer() {
    assert_output(
        r#"
        fn make(n: usize) -> i32[] { &n += 1; [1; n - 1] }
        $n = 2usize; $alias = n;
        $a: [i32; n] = make(n);
        print(n); &alias += 4;
        a = [3, 4]; print(a.len());
        { $n = 1usize; $b: i32[n] = [9]; print(b[0]); }
        $zero = 0usize; $b: i32[zero] = []; print(b.len());
        a[1]
        "#,
        "3\n2\n9\n0\n4\n",
    );
    for source in [
        "$n = 2usize; $a: i32[n] = [1];",
        "$n = 2usize; $a: [i32; n] = [1; n]; &n += 1; a = [0; n];",
        "$n = 2usize; $a: [i32; n] = [1; n]; &a = [1];",
        "$n = 2usize; $m = 1usize; $a: [[i32; m]; n] = [[0,1]; n];",
    ] {
        assert_failure(source, FailureKind::ArrayLength);
    }
}

#[test]
fn named_array_dimensions_check_function_parameters_and_returns() {
    assert_output(
        "fn row<T>(size: usize, rows: [[T; size]; 2]) -> T[size] {
             &size += 1; rows[0]
         }
         $n = 2usize; $a = [[3,4],[5,6]]; $r = row(n,a); print(n); r[1]",
        "3\n4\n",
    );
    for source in [
        "fn accept(n: usize, xs: i32[n]) { print(1); } accept(2, [3]);",
        "fn bad(n: usize) -> [i32; n] { &n += 1; return [0; n]; } bad(2);",
        "fn change(n: usize, xs: i32[n]) { &n += 1; xs = [0; n]; } change(1,[0]);",
    ] {
        assert_failure(source, FailureKind::ArrayLength);
    }
    for source in [
        "$x: i32[missing] = [1];",
        "$n = 2i32; $x: [i32; n] = [1,2];",
        "fn f(n: bool, x: i32[n]) {}",
    ] {
        redesign_support::assert_error(source);
    }
}

#[test]
fn named_array_dimensions_preserve_empty_shapes_and_existing_array_identity() {
    assert_output(
        "fn verify(m: i32[0][3]) { print(m.len()); }
         fn empty(n: usize) -> i32[0][n] { [] }
         $n = 3usize; $rows = 0usize;
         $a: i32[rows][n] = [[0; n]; rows]; verify(a);
         a = []; verify(a);
         $cube: i32[2][0][n] = [[], []]; cube[0] = []; verify(cube[0]); verify(empty(3));
         a = true => { true => [], false => [] }; verify(a);
         $f = || { $b: i32[n] = [0; n]; b.len() }; f()",
        "0\n0\n0\n0\n0\n3\n",
    );
    assert_failure(
        "$n = 3usize; $a: i32[0][2] = []; $b: i32[0][n] = a;",
        FailureKind::ArrayLength,
    );
}

#[test]
fn named_array_dimensions_in_closures_and_inferred_fields() {
    assert_output(
        "struct Packet { items }
         impl Packet { fn make(n: usize, xs: i32[n]) { .{ items = xs } } }
         $n = 3usize; $size = |xs: [i32; n]| xs.len();
         print(size([1,2,3])); Packet::make(n,[4,5,6]).items[2]",
        "3\n6\n",
    );
}

#[test]
fn named_array_dimensions_in_class_contracts_follow_parameter_positions() {
    assert_output(
        "class Row { fn run(n: usize, xs: i32[n]) -> i32[n]; }
         struct S { x: i32 }
         impl S: Row { fn run(size: usize, xs: [i32; size]) -> [i32; size] { xs } }
         $s = S { x = 0 }; s.run(2,[3,4])[0]",
        "3\n",
    );
}

#[test]
fn named_array_dimensions_prove_the_extent_of_a_repeat_with_the_same_count() {
    let same = vita::redesign::check(
        "fn size(n: usize) -> usize { $a: [i32; n] = [0; n]; a.len() } size(4)",
    )
    .unwrap();
    let different = vita::redesign::check(
        "fn size(n: usize, m: usize) -> usize { $a: [i32; n] = [0; m]; a.len() } size(4,4)",
    )
    .unwrap();
    let check = "call i1 @__vita_array_axis_length(";
    assert!(!vita::llvm::emit(&same).contains(check));
    assert!(vita::llvm::emit(&different).contains(check));
}
