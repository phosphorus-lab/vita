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

#[test]
fn clock_reads_require_a_host_and_lower_to_the_target_abi() {
    let program =
        redesign::check("#stdlib::time; print(time::now_ns()); print(time::monotonic_ns());")
            .unwrap();
    let (result, _) = interpreter::execute(&program, 10_000);
    assert!(matches!(
        result,
        Err(interpreter::RuntimeError::ClockUnavailable(_))
    ));
    let ir = vita_codegen::emit(&program);
    assert!(ir.contains("call i32 @clock_gettime(i32 "));
    assert!(!ir.contains("@__vita_clock_ns"));
}
