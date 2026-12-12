mod redesign_support;

use redesign_support::{assert_output, assert_program_with_fuel};

#[test]
fn byte_search_respects_both_views_and_returns_the_first_relative_match() {
    assert_output(
        r#"
        #stdlib::bytes;
        fn miss(result: Result<usize, str>) -> bool {
            result => {
                Result::Ok(_) => false,
                Result::Err(message) => message == "byte sequence not found",
            }
        }
        fn exercise() -> bool {
            $buffer = bytes::Bytes::from_hex("ff0061ff0062ff0062fe").unwrap();
            $haystack = buffer.slice(1, 9).unwrap().slice(1, 8).unwrap();
            $needle = buffer.slice(6, 9).unwrap();
            $empty = buffer.slice(10, 10).unwrap();
            $zero = buffer.slice(1, 2).unwrap();
            $prefix = buffer.slice(0, 2).unwrap();
            $suffix = buffer.slice(8, 10).unwrap();

            haystack.find(needle).unwrap() == 1 &&
            haystack.find(zero).unwrap() == 2 &&
            haystack.find(haystack).unwrap() == 0 &&
            haystack.find(empty).unwrap() == 0 &&
            empty.find(empty).unwrap() == 0 &&
            !haystack.contains(suffix) &&
            miss(haystack.find(buffer)) &&
            miss(empty.find(needle)) &&
            miss(haystack.slice(2, 6).unwrap().find(needle)) &&
            miss(buffer.slice(1, 3).unwrap().find(prefix))
        }
        exercise()
        "#,
        "true\n",
    );
}

#[test]
fn byte_search_of_large_views_runs_with_a_fixed_execution_budget() {
    let program = vita::redesign::check(
        r#"
        #stdlib::bytes;
        $text = "x";
        * text.byte_len() < 1048576 { text = str::format("{}{}", text, text); }
        $buffer = bytes::Bytes::from_utf8(str::format("\n{}\n", text));
        $needle = bytes::Bytes::from_utf8("\n");
        $interior = buffer.slice(1, 1048577).unwrap();
        $with_end = buffer.slice(1, 1048578).unwrap();
        print(interior.contains(needle));
        print(with_end.find(needle).unwrap());
        "#,
    )
    .unwrap();
    assert_program_with_fuel(&program, "false\n1048576\n", 10_000);
}
