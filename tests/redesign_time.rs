#[path = "redesign_support/mod.rs"]
mod support;

#[test]
fn utc_formats_gregorian_boundaries_and_preserves_the_two_range_errors() {
    support::assert_output(
        r#"
        #stdlib::time;
        fn show(seconds: i64) {
            time::utc(seconds) => {
                Result::Ok(value) => print(value),
                Result::Err(error) => print(error),
            };
        }
        show(-62167219201);
        show(-62167219200);
        show(-2203891200);
        show(-1);
        show(0);
        show(951782400);
        show(4107542400);
        show(253402300799);
        show(253402300800);
        show(-9223372036854775808);
        show(9223372036854775807);
        "#,
        concat!(
            "UTC year is outside 0000–9999\n",
            "0000-01-01T00:00:00Z\n",
            "1900-03-01T00:00:00Z\n",
            "1969-12-31T23:59:59Z\n",
            "1970-01-01T00:00:00Z\n",
            "2000-02-29T00:00:00Z\n",
            "2100-03-01T00:00:00Z\n",
            "9999-12-31T23:59:59Z\n",
            "UTC year is outside 0000–9999\n",
            "UTC date is out of range\n",
            "UTC date is out of range\n",
        ),
    );
}

#[test]
fn time_abi_is_private() {
    let result = vita::redesign::check("#runtime::time_abi; time_abi::clock_gettime(0);");
    assert!(result.is_err());
}
