use vita_parser::{ast::*, parse};

#[test]
fn binding_sharing_and_precedence() {
    let program = parse("$i32[3] a = [1, 2 * 3, 4]; $b = a[0..2]; &b[0] += 1;").unwrap();
    let [
        Stmt::Bind {
            ty: Some(Type::Array { len: Some(3), .. }),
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
fn parses_design_item_and_control_forms() {
    let source = r#"
        #network::{http, https};
        enum Result<D, E> { Ok(D), Err(E), }
        struct Counter { $value, $i32 limit, }
        impl Counter {
            @fn init() { .{ value = 10, limit = 20, } }
            fn get() { .value }
            fn add($n) { .value += n; }
        }
        fn result($Result<i32, Result<i32, i32>> input) {
            input => { Result::Ok($n) => n, Result::Err($err) => 0, }
        }
        $counter = Counter::init();
        $add = |$i32 n| (&counter).add(n);
        * $n:[1, 2, 3] { add(n); }
        ? true { add(1); }!? false { add(2); }! { add(3); }
        $count = true ? { 1 }! { 2 };
    "#;
    let program = parse(source).unwrap();
    assert_eq!(program.items.len(), 5);
    assert_eq!(program.body.statements.len(), 5);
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
fn deeply_nested_and_flat_chains_have_diagnostics() {
    let parentheses = format!("{}true{}", "(".repeat(500), ")".repeat(500));
    let unary = format!("{}true", "!".repeat(500));
    let postfix = format!("value{}", ".field".repeat(500));
    let binary = format!("1{}", " + 1".repeat(500));
    let qualifier = format!("{}value", "owner::".repeat(500));
    let branches = format!("? true {{}} {}", "!? false {} ".repeat(500));
    let types = format!("$i32{} data = [];", "[]".repeat(500));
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
