mod redesign_support;

use redesign_support::assert_output;

#[test]
fn specialized_records_preserve_fields_methods_and_sharing() {
    assert_output(
        r#"
        struct Pair<T> { first: T, second: T }
        impl Pair<T> {
            fn new(left: T, right: T) { .{ first = left, second = right } }
            fn first() -> T { .first }
            fn replace(next: T) { .second = next; }
        }
        fn second<T>(pair: Pair<T>) -> T { pair.second }
        $n = 2;
        $wide: Pair<i64> = Pair::new(3, 4);
        $p = Pair::new(n, 5);
        $alias = p;
        &p.first += 7;
        alias.replace(10);
        print(n); print(p.first()); print(second(p)); print(second(alias)); print(second(wide));
        $flags: Pair<bool> = .{ first = true, second = false };
        print(flags.first()); print(second(flags));
        "#,
        "9\n9\n5\n10\n4\ntrue\nfalse\n",
    );
}

#[test]
fn recursive_and_unresolved_instantiations_report_errors() {
    for (source, message) in [
        (
            "struct Box<T> { value: T } $x: Box = .{ value = 3 };",
            "requires 1 type arguments",
        ),
        (
            "struct Box<T> { value: T } $x: Box<i32, bool> = .{ value = 3 };",
            "requires 1 type arguments",
        ),
        (
            "struct Box<T> { value: T } struct Box<T> { value: T }",
            "duplicate type",
        ),
        (
            "struct Box<T> { value: Box<T> } fn main() {}",
            "recursive record",
        ),
        (
            "struct Box<T> { value: Either<T> } enum Either<T> { Next(Box<T>) } fn main() {}",
            "recursive record",
        ),
        (
            "struct Box<T> { value: T } $x: Box<i32> = .{value = true};",
            "expected i32",
        ),
        (
            "struct Box<T, T> { value: T } fn main() {}",
            "duplicate type parameter",
        ),
        (
            "struct Box<T> { value: T } impl Box<i32> {} fn main() {}",
            "primitive type `i32` cannot be an impl type parameter",
        ),
        (
            "struct Box<T> { value: T } impl<T> Box<T> {} fn main() {}",
            "declare impl parameters after the record name",
        ),
        (
            "struct Box<T> { value: T } impl Box<A, B> {} fn main() {}",
            "expected 1, got 2",
        ),
        (
            "struct Pair<A, B> {} impl Pair<T, T> {} fn main() {}",
            "duplicate type parameter",
        ),
        (
            "struct Box<T> { value } fn main() {}",
            "requires a type annotation",
        ),
        (
            "struct Box<T> { value: T } impl Box<T> { fn make<T>() {} } fn main() {}",
            "redeclares an impl type parameter",
        ),
        (
            "struct Token<T> {} impl Token<T> { fn make() { .{} } } $token = Token::make();",
            "could not infer every function type parameter",
        ),
    ] {
        let error = vita::redesign::check(source).unwrap_err();
        assert!(error.message.contains(message), "{error:?}");
    }
}

#[test]
fn nested_records_keep_nominal_arguments_and_field_layouts() {
    assert_output(
        r#"
        struct Box<T> { value: T }
        struct Duo<A, B> { left: A, right: B }
        impl Duo<X, Y> {
            fn swap() -> Duo<Y, X> { .{ left = .right, right = .left } }
        }
        fn extract<T>(nested: Box<Box<T>>) -> T { nested.value.value }
        $nested: Box<Box<i32>> = .{ value = .{ value = 11 } };
        $pair: Duo<bool, Box<Box<i32>>> = .{ left = true, right = nested };
        $flipped = pair.swap();
        print(extract(flipped.left));
        print(flipped.right);
        "#,
        "11\ntrue\n",
    );
}

#[test]
fn phantom_types_remain_nominally_distinct() {
    let error = vita::redesign::check(
        "struct Token<T> { } $first: Token<i32> = .{}; $second: Token<bool> = first;",
    )
    .unwrap_err();
    assert!(
        error
            .message
            .contains("expected Token<bool>, got Token<i32>")
    );
}

#[test]
fn imported_methods_resolve_type_parameters_in_their_defining_module() {
    let dir = redesign_support::Scratch::new();
    std::fs::write(
        dir.0.join("pairs.vita"),
        r#"
        struct T { flag: bool }
        struct Pair<Item> { first: Item, second: Item }
        impl Pair<T> {
            @fn first() -> T { .first }
            fn new(first: T, second: T) { .{ first = first, second = second } }
        }
        @fn build<T>(value: T) -> Pair<T> { Pair::new(value, value) }
        "#,
    )
    .unwrap();
    let main = dir.0.join("main.vita");
    std::fs::write(&main, "#pairs; $p = pairs::build(7); p.first()").unwrap();
    redesign_support::assert_program(&vita::compile_redesign_file(&main).unwrap(), "7\n");
}
