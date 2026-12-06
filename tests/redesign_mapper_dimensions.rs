mod redesign_support;

use redesign_support::{assert_error, assert_native_failure, assert_output};
use vita::diagnostic::FailureKind;

#[test]
fn mapped_pack_and_return_use_original_prefix_extents() {
    assert_output(
        "
        fn convert(columns: usize, rows: i32[columns]... => {
            Integer(n) => { columns += 1; [n, n + 1] },
        }) -> i32[columns] {
            print(columns);
            rows[0]
        }
        $row = convert(2, 10, 20);
        print(row.len());
        print(row[1]);
        ",
        "4\n2\n11\n",
    );
}

#[test]
fn mapper_early_return_checks_captured_result_extent() {
    assert_output(
        "
        fn convert(columns: usize, rows: i32[]... => {
            Integer(n) => { columns += 1; return [n, n + 1]; },
        }) -> i32[columns] { rows[0] }
        print(convert(2, 10, { print(99); 20 })[1]);
        ",
        "11\n",
    );

    let program = vita::redesign::check(
        "
        fn convert(columns: usize, rows: i32[]... => {
            Integer(n) => { columns += 1; return [n, n + 1]; },
        }) -> i32[columns] { rows[0] }
        print(convert(3, 10, { print(99); 20 })[1]);
        ",
    )
    .unwrap();
    assert_native_failure(&program, FailureKind::ArrayLength);
}

#[test]
fn leading_arrays_keep_constraints_during_mapper_rebinds() {
    let program = vita::redesign::check(
        "
        fn convert(columns: usize, row: i32[columns], values: i32... => {
            Integer(n) => { columns += 1; row = [n, n + 1, n + 2]; n },
        }) -> i32 { row[0] }
        print(convert(2, [1, 2], 10, { print(99); 20 }));
        ",
    )
    .unwrap();
    assert_native_failure(&program, FailureKind::ArrayLength);
}

#[test]
fn array_axes_from_a_trailing_parameter_preserve_the_incoming_extent_until_called() {
    assert_output(
        "
        fn convert(rows: i32[][columns], values: i32... => {
            Integer(n) => { rows = [[n, n + 1]]; n },
        }, columns: usize) -> i32 {
            rows[0][1]
        }
        print(convert([[1, 2]], 10, 2));
        ",
        "11\n",
    );

    let program = vita::redesign::check(
        "
        fn convert(rows: i32[][columns], values: i32... => {
            Integer(n) => { rows = [[n, n + 1, n + 2]]; n },
        }, columns: usize) -> i32 { rows[0][0] }
        print(convert([[1, 2]], 10, { print(99); 2 }));
        ",
    )
    .unwrap();
    assert_native_failure(&program, FailureKind::ArrayLength);
}

#[test]
fn empty_nd_arrays_keep_witnessed_inner_extents() {
    assert_output(
        "
        fn early(width: usize, values: i32... => {
            Integer(n) => { width += 1; return []; },
        }) -> i32[][width] { [] }
        fn replace(rows: i32[][width], values: i32... => {
            Integer(n) => { rows = []; n },
        }, width: usize) -> i32[][width] { rows }
        $width: usize = 2;
        $result: i32[][width] = early(width, 1);
        $replaced: i32[][width] = replace(result, 2, width);
        print(replaced.len());
        ",
        "0\n",
    );
}

#[test]
fn returning_from_a_mapper_requires_return_extents_to_be_available() {
    assert_error(
        "
        fn convert(values: i32... => { Integer(n) => { return [n]; }, }, width: usize)
            -> i32[width] { [values[0]] }
        print(convert(1, 1)[0]);
        ",
    );
}
