use vita::{interpreter, redesign};

#[test]
fn interpreter_consumers_do_not_invoke_process_wide_host_bindings() {
    let program = redesign::check("#stdlib::process; process::exit(17);").unwrap();
    let (result, _) = interpreter::execute(&program, 10_000);
    assert!(matches!(
        result,
        Err(interpreter::RuntimeError::CText { .. })
    ));

    let (result, _, _) = interpreter::observe(&program, 10_000);
    assert!(matches!(
        result,
        Err(interpreter::RuntimeError::CText { .. })
    ));
}
