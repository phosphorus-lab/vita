mod redesign_support;
use redesign_support::assert_output;

#[test]
fn named_and_contextual_initializers_construct_the_same_record() {
    assert_output(
        r#"
        struct Counter { value:i32 }
        struct Pair<T> { left:T, right:T }
        struct Empty {}
        fn read(c:Counter) { c.value }
        $a: Counter = .{value=10};
        $b = Counter {value=10};
        $c: Counter = Counter {value=10};
        $p = Pair<Counter> {right=b, left=Counter {value=3}};
        $empty = Empty {};
        print(read(a)); print(b.value); print(c.value); print(p.left.value);
        $shared = b; b.value += 2; print(shared.value); print(b.value);
        ? read(Counter {value=1}) > 0 { print(c.value); }
        $flag = true;
        ? flag { flag = false; }
        * flag { print(77); }
        $n=2; print(1 < n);
    "#,
        "10\n10\n10\n3\n10\n12\n10\ntrue\n",
    );
}

#[test]
fn explicit_names_and_fields_are_checked() {
    let declarations = "struct A { n:i32 } struct B { n:i32 } ";
    for (source, expected) in [
        ("$x:A=B{n=1};", "expected A"),
        ("$x=A{};", "exactly one value"),
        ("$x=A{m=1};", "field"),
        ("$x=A{n=true};", "expected i32"),
        ("$x=Missing{n=1};", "Missing"),
    ] {
        let error = vita::redesign::check(&format!("{declarations}{source}")).unwrap_err();
        assert!(error.message.contains(expected), "{source}: {error}");
    }
}
