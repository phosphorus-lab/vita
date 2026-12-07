use super::*;

fn program() -> Program {
    let span = Span::new(1, 1);
    let function = |name: &str, kind| Function {
        name: name.to_owned(),
        parameters: Vec::new(),
        receiver: false,
        result: Type::Unit,
        locals: Vec::new(),
        body: Block {
            statements: vec![Statement::Return(Expression {
                ty: Type::Unit,
                kind,
                span,
            })],
            locals: Vec::new(),
            returns: true,
        },
    };
    Program {
        source_files: Vec::new(),
        structs: Vec::new(),
        functions: vec![
            function(
                "main",
                ExpressionKind::Call {
                    function: 1,
                    arguments: vec![],
                },
            ),
            function("helper", ExpressionKind::Unit),
        ],
        entry: 0,
    }
}

#[test]
fn planet_ir_is_stable_when_function_indices_change() {
    let mut program = program();
    let owners = ["app".into(), "lib".into()];
    let keys = ["main".into(), "helper".into()];
    let modules = emit_units(&program, &owners, &keys);
    assert!(modules["app"].contains("define i32 @main("));
    assert!(!modules["lib"].contains("define i32 @main("));
    assert!(modules["app"].contains("declare hidden void @__vita_planet_"));

    program.functions.swap(0, 1);
    program.entry = 1;
    let Statement::Return(expression) = &mut program.functions[1].body.statements[0] else {
        unreachable!();
    };
    let ExpressionKind::Call { function, .. } = &mut expression.kind else {
        unreachable!();
    };
    *function = 0;
    assert_eq!(
        modules,
        emit_units(
            &program,
            &[owners[1].clone(), owners[0].clone()],
            &[keys[1].clone(), keys[0].clone()]
        )
    );
}

#[test]
fn library_unit_defines_only_its_real_functions() {
    let mut program = program();
    program.functions.push(program.functions[1].clone());
    program.functions[1].body = program.functions[0].body.clone();
    let Statement::Return(expression) = &mut program.functions[1].body.statements[0] else {
        unreachable!();
    };
    let ExpressionKind::Call { function, .. } = &mut expression.kind else {
        unreachable!();
    };
    *function = 2;
    let owners = ["lib".into(), "lib".into(), "foreign".into()];
    let keys = ["entry".into(), "helper".into(), "foreign".into()];
    let executable = emit_units(&program, &owners, &keys);
    let (owner, library) = emit_library_unit(&program, &owners, &keys);
    assert_eq!(owner, "lib");
    let definition = "define hidden void @__vita_planet_6c6962_68656c706572()";
    assert!(executable["lib"].contains(definition));
    assert!(library.contains(definition));
    assert!(library.contains("declare hidden void @__vita_planet_666f726569676e_666f726569676e()"));
    assert!(!library.contains("define hidden void @__vita_planet_666f726569676e_666f726569676e()"));
    assert!(!library.contains("@__vita_planet_6c6962_656e747279"));
    assert!(!library.contains("@main("));
    assert!(!library.contains("@__vita_host_argc ="));
}

#[test]
fn library_unit_allows_an_empty_owner() {
    let (_, library) = emit_library_unit(
        &program(),
        &["lib".into(), "dep".into()],
        &["entry".into(), "helper".into()],
    );
    assert!(!library.contains("@__vita_planet_"));
    assert!(!library.contains("@main("));
}
