mod redesign_support;
use redesign_support::{Scratch, assert_output, assert_program};

#[test]
fn choose_a_class_on_the_instance_and_keep_receiver_writeback() {
    assert_output(
        r#"
        class Reset { fn run(); }
        class Restore { fn run(); }
        struct Counter { value:i32 }
        impl Counter: Reset { fn run() { .value = 0; } }
        impl Counter: Restore { fn run() { .value = 10; } }
        fn clear<T: Reset>(x:T) { x.run(); }
        $counter: Counter = .{value = 50};
        $alias = counter;
        Reset::counter.run();
        print(counter.value); print(alias.value);
        Restore::counter.run();
        print(counter.value);
        clear(&counter);
        print(counter.value);
    "#,
        "0\n50\n10\n0\n",
    );
}

#[test]
fn one_method_resolves_without_a_qualifier_and_generic_impls_are_nominal() {
    assert_output(
        r#"
        class Read { fn number() -> i32; }
        struct Box<T> { item:T }
        impl Box<T>: Read { fn number() { 42 } }
        fn read<T: Read>(v:T) { v.number() }
        $box: Box<bool> = .{item = true};
        print(box.number()); print(read(box));
    "#,
        "42\n42\n",
    );
}

#[test]
fn inherent_methods_win_and_class_defaults_can_be_overridden() {
    assert_output(
        r#"
        class Animal {
            fn speak() { print(1); }
            fn twice() { .speak(); .speak(); }
            fn quiet() {}
        }
        class Living { fn speak() { print(2); } }
        struct Dog { age:i32 }
        impl Dog { fn speak() { print(3); } }
        impl Dog: Animal { fn speak() { print(4); } }
        impl Dog: Living {}
        fn animal<T: Animal>(x:T) { x.speak(); }
        $dog = Dog { age=3 };
        dog.speak(); Dog::speak();
        Animal::dog.speak(); Living::dog.speak();
        dog.twice(); dog.quiet(); animal(dog);
    "#,
        "3\n3\n4\n2\n4\n4\n4\n",
    );
}

#[test]
fn reject_ambiguous_calls_incomplete_impls_and_unsatisfied_bounds() {
    let base = "class A { fn run(); } struct S { n:i32 }";
    for (extra, message) in [
        ("impl S:A {} fn main() {}", "missing method `run`"),
        (
            "impl S:A { fn run(x:i32) {} } fn main() {}",
            "signature mismatch",
        ),
        (
            "impl S:A { fn run()->i32 { 1 } } fn main() {}",
            "return type mismatch",
        ),
        ("impl S:A { fn run(){ 1 } } fn main() {}", "expected"),
        (
            "impl S:A { fn run(){} } impl S:A { fn run(){} } fn main() {}",
            "duplicate impl",
        ),
        ("impl S:Z {} fn main() {}", "unknown class"),
        ("fn test<T: Z>(v:T) {} fn main() {}", "unknown class"),
        (
            "impl S { fn run(){ .n = 0; } } fn test<T:A>(v:T) {} $s:S=.{n=2}; test(s);",
            "does not implement class",
        ),
        (
            "class B { fn run(); } impl S:A { fn run(){} } impl S:B { fn run(){} } $s:S=.{n=2}; s.run();",
            "ambiguous method",
        ),
        ("class Bad { fn f(x:Missing); } fn main() {}", "Missing"),
    ] {
        let error = vita::redesign::check(&format!("{base}\n{extra}")).unwrap_err();
        assert!(error.message.contains(message), "{extra}: {error}");
    }
}

#[test]
fn exported_classes_keep_their_identity_across_modules() {
    let dir = Scratch::new();
    std::fs::write(
        dir.0.join("contracts.vita"),
        "@class Tick { fn tick(n:i32); fn repeat(n:i32) { .tick(n); .tick(n); } }",
    )
    .unwrap();
    let source = r#"
        #contracts;
        struct Counter { value: i32 }
        impl Counter: contracts::Tick { fn tick(by) { .value += by; } }
        $c: Counter = .{value=5};
        contracts::Tick::c.repeat(3);
        contracts::Tick::c.tick(1);
        print(c.value);
    "#;
    let file = dir.0.join("main.vita");
    std::fs::write(&file, source).unwrap();
    let program = vita::compile_redesign_file(&file).unwrap();
    assert_program(&program, "12\n");
}

#[test]
fn exported_types_support_associated_calls_and_public_contracts() {
    let dir = Scratch::new();
    std::fs::write(
        dir.0.join("api.vita"),
        r#"
        @struct Counter { n: i32 }
        struct Internal { n: i32 }
        @enum Output { Number(i32), Missing }
        @class Read {
            fn read() -> i32;
            fn doubled() -> i32 { .read() * 2 }
        }
        impl Counter {
            @fn new(n: i32) -> Counter { .{ n=n } }
            fn private_factory() -> Counter { .{ n=99 } }
        }
        impl Counter: Read { fn read() { .n } }
        "#,
    )
    .unwrap();
    let file = dir.0.join("main.vita");
    std::fs::write(
        &file,
        r#"
        #api;
        fn sample<T: api::Read>(x: T) -> api::Output {
            api::Output::Number(x.doubled())
        }
        $counter: api::Counter = api::Counter::new(6);
        $other = api::Counter { n=2 };
        print(other.read());
        sample(counter) => { api::Output::Number(n) => print(n), api::Output::Missing => print(0) };
    "#,
    )
    .unwrap();
    assert_program(&vita::compile_redesign_file(&file).unwrap(), "2\n12\n");
    for (source, error) in [
        ("$hidden: api::Internal = .{ n=0 };", "no public type"),
        ("$hidden = api::Counter::private_factory();", "private"),
    ] {
        std::fs::write(&file, format!("#api; {source}")).unwrap();
        assert!(
            vita::compile_redesign_file(&file)
                .unwrap_err()
                .message
                .contains(error)
        );
    }
}

#[test]
fn mapped_arguments_resolve_module_types_classes_and_builtin_groups() {
    let dir = Scratch::new();
    std::fs::write(
        dir.0.join("types.vita"),
        r#"
        @class Display { fn text() -> str; }
        @struct Dog { age:i32 }
        @struct Cat { age:i32 }
        impl Dog: Display { fn text() { "dog" } }
    "#,
    )
    .unwrap();
    std::fs::write(
        dir.0.join("formatters.vita"),
        r#"
        #types;
        @fn render(xs: str... => {
            types::Display(pet) => pet.text(),
            types::Cat(pet) => str::format("cat {}", pet.age),
            UnsignedInteger(n) => str::format("unsigned {}", n),
            Number(n) => str::format("number {}", n),
            Boolean(x) | Character(x) | String(x) => str::format("{}", x),
        }) { * $x:xs { print(x); } }
    "#,
    )
    .unwrap();
    let input = dir.0.join("main.vita");
    std::fs::write(
        &input,
        r#"
        #formatters; #types;
        $dog = types::Dog { age = 3 }; $cat = types::Cat { age = 2 };
        formatters::render(dog, cat, 7usize, -2, true, 'ก', "bye");
    "#,
    )
    .unwrap();
    assert_program(
        &vita::compile_redesign_file(&input).unwrap(),
        "dog\ncat 2\nunsigned 7\nnumber -2\ntrue\nก\nbye\n",
    );
}

#[test]
fn variadic_array_elements_check_dependent_dimensions() {
    use redesign_support::{assert_native_failure, assert_output};
    let declaration = "fn count(n: usize, rows: i32[n]...) -> usize { rows.len() }";
    assert_output(
        &format!("{declaration} print(count(2)); print(count(2, [1,2], [3,4]));"),
        "0\n2\n",
    );
    let program = vita::redesign::check(&format!("{declaration} print(count(3, [1,2]));")).unwrap();
    assert_native_failure(&program, vita::diagnostic::FailureKind::ArrayLength);
}

#[test]
fn unmatched_variadic_argument_points_to_its_call_site() {
    let source =
        "fn render(items: str... => { String(m) => m }) {}\nrender(\n    \"ok\",\n    true\n);";
    let err = vita::redesign::check(source).unwrap_err();
    assert!(err.message.contains("no variadic mapping arm"), "{err}");
    assert_eq!((err.span.line, err.span.column), (4, 5));
}

#[test]
fn class_bound_calls_target_the_concrete_override_in_native_ir() {
    let source = r#"
        class Area { fn area() -> i32 { 99 } }
        struct Square { side: i32 }
        impl Square: Area { fn area() { .side * .side } }
        fn measure<T: Area>(s: T) -> i32 { s.area() }
        $s = Square { side = 4 }; print(measure(s));
    "#;
    let program = vita::redesign::check(source).unwrap();
    let ir = vita::llvm::emit(&program);
    let method = program.functions.iter().position(|f| f.receiver).unwrap();
    assert!(
        ir.lines().any(|line| line.contains(" = call ")
            && line.contains(&format!(" @__vita_function_{method}(")))
    );
    assert_program(&program, "16\n");
}
