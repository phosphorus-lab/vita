use vita_parser::{ast::*, parse};

#[test]
fn binding_sharing_and_precedence() {
    let program = parse("$a: i32[3] = [1, 2 * 3, 4]; $b = a[0..2]; &b[0] += 1;").unwrap();
    let [
        Stmt::Bind {
            ty:
                Some(Type::Array {
                    len: Some(ArrayLength::Fixed(3)),
                    ..
                }),
            value,
            ..
        },
        Stmt::Bind { value: slice, .. },
        Stmt::Assign {
            target,
            op: AssignOp::Add,
            ..
        },
    ] = program.body.statements.as_slice()
    else {
        panic!("unexpected AST: {program:#?}");
    };
    let ExprKind::Array(elements) = &value.kind else {
        panic!("expected array")
    };
    assert!(matches!(
        elements[1].kind,
        ExprKind::Binary {
            op: BinaryOp::Mul,
            ..
        }
    ));
    assert!(matches!(slice.kind, ExprKind::Slice { .. }));
    let ExprKind::Share(place) = &target.kind else {
        panic!("expected shared place")
    };
    assert!(matches!(place.kind, ExprKind::Index { .. }));
}

#[test]
fn prefix_and_postfix_array_types_have_the_same_dimensions() {
    for (prefix, postfix) in [
        ("[i32; 1_000]", "i32[1000]"),
        ("[[T; cols]; rows]", "T[rows][cols]"),
        ("[[i32; 3]; 2]", "i32[2][3]"),
        ("[i32[]; 2]", "i32[2][]"),
        ("[i32; 0][]", "i32[][0]"),
        ("Box<[T; 2]>", "Box<T[2]>"),
    ] {
        let program = parse(&format!("fn f(a: {prefix}, b: {postfix}) {{}}")).unwrap();
        let Item::Function(f) = &program.items[0] else {
            unreachable!()
        };
        assert_eq!(f.params[0].ty, f.params[1].ty);
    }
    for bad in ["[i32; ]", "[i32; -1]", "[i32; 3.5]", "[i32; 2"] {
        assert!(parse(&format!("fn f(a: {bad}) {{}}")).is_err(), "{bad}");
    }
}

#[test]
fn parses_design_item_and_control_forms() {
    let source = r#"
        #network::{http, https};
        enum Result<D, E> { Ok(D), Err(E), }
        struct Counter { value, limit: i32, }
        impl Counter {
            @fn init() { .{ value = 10, limit = 20, } }
            fn get() { .value }
            fn add(n) { .value += n; }
        }
        fn result(input: Result<i32, Result<i32, i32>>) {
            input => { Result::Ok(n) => n, Result::Err(err) => 0, }
        }
        $counter = Counter::init();
        $add = |n: i32| (&counter).add(n);
        * n:[1, 2, 3] { add(n); }
        ? true { add(1); }!? false { add(2); }! { add(3); }
        $count = true ? { 1 }! { 2 };
    "#;
    let program = parse(source).unwrap();
    assert_eq!(program.items.len(), 5);
    assert_eq!(program.body.statements.len(), 5);
}

#[test]
fn declaration_and_parameter_names_keep_their_spans() {
    let source = "
        struct Record { field: Container<i32[2]>, inferred }
        fn get(argument: Container<i32[2]>, other) {
            $local: Container<i32[2]> = argument;
            |typed: i32, untyped| local.value[typed] + untyped
        }
    ";
    let program = parse(source).unwrap();
    let [Item::Struct { fields, .. }, Item::Function(function)] = program.items.as_slice() else {
        panic!("expected a struct and a function");
    };
    let [Stmt::Bind { name_span, .. }] = function.body.statements.as_slice() else {
        panic!("expected a local binding");
    };
    let ExprKind::Lambda { params, .. } = &function.body.tail.as_ref().unwrap().kind else {
        panic!("expected a closure");
    };
    assert_eq!(&source[name_span.start..name_span.end], "local");
    for (bindings, expected_names) in [
        (fields, ["field", "inferred"]),
        (&function.params, ["argument", "other"]),
        (params, ["typed", "untyped"]),
    ] {
        assert_eq!(bindings.len(), 2);
        assert!(bindings[0].ty.is_some());
        assert!(bindings[1].ty.is_none());
        for (binding, name) in bindings.iter().zip(expected_names) {
            let span = binding.name_span.unwrap();
            assert_eq!(&source[span.start..span.end], name);
        }
    }
}

#[test]
fn rejects_old_declarations_and_parameter_markers() {
    for (source, token) in [
        ("$i32 value = 1;", "value"),
        ("$i32[2] value = [1, 2];", "["),
        ("struct Record { i32 field }", "field"),
        ("struct Record { $field: i32 }", "$"),
        ("struct Record { $field }", "$"),
        ("fn f($value) {}", "$"),
        ("fn f($i32 value) {}", "$"),
        ("fn f(i32 value) {}", "value"),
        ("impl Record { fn f($value) {} }", "$"),
        ("x => { Result::Ok($value) => value }", "$"),
        ("|$value| value", "$"),
        ("|$i32 value| value", "$"),
    ] {
        let error = parse(source).expect_err(source);
        assert_eq!(&source[error.span.start..error.span.end], token, "{source}");
    }
}

#[test]
fn error_reports_utf8_byte_range() {
    let source = "$x = \"é\"; $y = ~;";
    let error = parse(source).unwrap_err();
    assert_eq!(&source[error.span.start..error.span.end], "~");
}

#[test]
fn lexer_keeps_binding_tokens_and_separates_ranges_from_floats() {
    use vita_parser::{Token, lex};

    assert_eq!(
        lex("$score"),
        Ok(vec![Token::Bind, Token::Identifier("score".into())])
    );
    assert_eq!(
        lex("1..2 // endpoint\n 3.5f64"),
        Ok(vec![
            Token::Integer("1".into()),
            Token::Symbol(".."),
            Token::Integer("2".into()),
            Token::Float("3.5f64".into()),
        ])
    );
}

#[test]
fn nested_block_comments_separate_tokens_and_preserve_offsets() {
    use vita_parser::lex;

    let source = "12/* ไทย\n /* ignored */ } */ / 3/**//2";
    assert_eq!(lex(source).unwrap(), lex("12 / 3 / 2").unwrap());
    assert!(parse(r#"fn/**/f() { "/* text */" /* " */ } // /*"#).is_ok());

    let source = "// 🌙\n/* unfinished /* inner */";
    let error = parse(source).unwrap_err();
    assert_eq!(error.message, "unterminated block comment");
    assert_eq!(error.span.start, source.find("/*").unwrap());
    assert_eq!(&source[error.span.start..error.span.end], "/*");
}

#[test]
fn deeply_nested_and_flat_chains_have_diagnostics() {
    let parentheses = format!("{}true{}", "(".repeat(500), ")".repeat(500));
    let unary = format!("{}true", "!".repeat(500));
    let postfix = format!("value{}", ".field".repeat(500));
    let binary = format!("1{}", " + 1".repeat(500));
    let qualifier = format!("{}value", "owner::".repeat(500));
    let branches = format!("? true {{}} {}", "!? false {} ".repeat(500));
    let types = format!("$data: i32{} = [];", "[]".repeat(500));
    for input in [
        parentheses,
        unary,
        postfix,
        binary,
        qualifier,
        branches,
        types,
    ] {
        assert!(parse(&input).unwrap_err().message.contains("limit"));
    }
    assert!(parse(&format!("$data = [{}];", "0,".repeat(500))).is_ok());
}

#[test]
fn iteration_binds_a_bare_name_only_before_a_single_colon() {
    let source = "* ch /* comment */ : txt {} * flag {} * module::ready() {} * {}";
    let program = parse(source).unwrap();
    let [
        Stmt::Loop {
            header: LoopHeader::Each {
                name, name_span, ..
            },
            ..
        },
        Stmt::Loop {
            header: LoopHeader::While(_),
            ..
        },
        Stmt::Loop {
            header: LoopHeader::While(_),
            ..
        },
        Stmt::Loop {
            header: LoopHeader::Always,
            ..
        },
    ] = program.body.statements.as_slice()
    else {
        panic!("unexpected loop headers")
    };
    assert_eq!(name, "ch");
    assert_eq!(&source[name_span.start..name_span.end], "ch");
    assert!(
        parse("* $ch: txt {}")
            .unwrap_err()
            .message
            .contains("* name: iterable")
    );
}
