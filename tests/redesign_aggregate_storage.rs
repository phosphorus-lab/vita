mod redesign_support;

use redesign_support::{Scratch, assert_native_failure, assert_program};
use vita::{compile_redesign_file, diagnostic::FailureKind, llvm};

fn compile(source: &str) -> vita::Program {
    let scratch = Scratch::new();
    let path = scratch.0.join("aggregate.vita");
    std::fs::write(&path, source).unwrap();
    compile_redesign_file(&path).unwrap()
}

#[test]
fn private_records_use_scalar_fields_across_read_only_calls() {
    let program = compile(
        r#"
        struct Sample { count: i32, ready: bool }
        fn read(sample: Sample) { sample.ready ? { sample.count + 0 }! { 0 } }
        fn forward(sample: Sample) { read(sample) }
        $sample: Sample = .{ count = 6, ready = true };
        sample.count += 3;
        print(forward(sample));
        sample.count = 12;
        sample.count
        "#,
    );
    let ir = llvm::emit(&program);
    let entry_symbol = format!("@__vita_function_{}() {{", program.entry);
    let entry = ir
        .split(&entry_symbol)
        .nth(1)
        .unwrap()
        .split("\n}")
        .next()
        .unwrap();
    assert!(
        entry.contains("alloca { i32, i1 }"),
        "{entry} {:#?}",
        program.functions
    );
    assert!(entry.contains("_record({ i32, i1 }"), "{entry}");
    assert!(!entry.contains("@__vita_cell_retain"), "{entry}");
    assert!(!entry.contains("@__vita_array_new"), "{entry}");
    assert_eq!(
        ir.lines()
            .filter(|line| line.starts_with("define internal") && line.contains("_record("))
            .count(),
        2,
        "{:#?}",
        program.functions
    );
    assert_program(&program, "9\n12\n");
}

#[test]
fn aliases_shared_writes_and_escaping_parameters_keep_managed_storage() {
    let program = compile(
        r#"
        struct Sample { count: i32 }
        fn expose(sample: Sample) { sample }
        $sample: Sample = .{ count = 6 };
        $alias = expose(sample);
        &alias.count += 3;
        sample.count
        "#,
    );
    assert!(!llvm::emit(&program).contains("_record("));
    assert_program(&program, "9\n");
}

#[test]
fn scalar_field_updates_keep_checked_arithmetic_diagnostics() {
    let program = compile(
        r#"
        struct Sample { count: i32 }
        $sample: Sample = .{ count = 2147483647 };
        print(sample.count);
        sample.count += 1;
        "#,
    );
    assert!(llvm::emit(&program).contains("alloca { i32 }"));
    assert_native_failure(&program, FailureKind::Overflow);
}

#[test]
fn recursive_read_only_record_arguments_keep_the_scalar_calling_convention() {
    let program = compile(
        r#"
        struct Sample { count: i32 }
        fn even(sample: Sample, depth: i32, label: str) -> i32 {
            (depth == 0) ? { print(label); sample.count + 0 }! { odd(sample, depth - 1, label) }
        }
        fn odd(sample: Sample, depth: i32, label: str) -> i32 {
            (depth == 0) ? { print(label); sample.count + 1 }! { even(sample, depth - 1, label) }
        }
        $sample: Sample = .{ count = 6 };
        even(sample, 3, "tail")
        "#,
    );
    let ir = llvm::emit(&program);
    assert_eq!(
        ir.lines()
            .filter(|line| line.starts_with("define internal") && line.contains("_record("))
            .count(),
        2,
        "{:#?}",
        program.functions
    );
    assert_program(&program, "tail\n7\n");
}

#[test]
fn a_recursive_edge_with_an_escaping_alias_rejects_its_callers() {
    let program = compile(
        r#"
        struct Sample { count: i32 }
        fn even(sample: Sample, depth: i32) -> i32 {
            (depth == 0) ? { sample.count + 0 }! { odd(sample, depth - 1) }
        }
        fn odd(sample: Sample, depth: i32) -> i32 {
            $alias = sample;
            &alias.count += 2;
            (depth == 0) ? { sample.count + 1 }! { even(sample, depth - 1) }
        }
        $sample: Sample = .{ count = 6 };
        even(sample, 3)
        "#,
    );
    assert!(!llvm::emit(&program).contains("_record("));
    assert_program(&program, "11\n");
}

#[test]
fn native_driver_can_emit_and_execute_the_managed_baseline() {
    let scratch = Scratch::new();
    let source = scratch.0.join("aggregate.vita");
    std::fs::write(
        &source,
        r#"
        struct Sample { count: i32 }
        fn read(sample: Sample) { sample.count + 0 }
        $sample: Sample = .{ count = 6 };
        read(sample)
        "#,
    )
    .unwrap();
    let source = source.to_str().unwrap();
    let output = scratch.0.join("aggregate.ll");
    for proofs in [true, false] {
        let mut flags = vec!["emit-llvm", source, "-o", output.to_str().unwrap()];
        if !proofs {
            flags.push("--no-proofs");
        }
        vita::driver::execute_hosted_cli(&flags.into_iter().map(str::to_owned).collect::<Vec<_>>())
            .unwrap();
        let ir = std::fs::read_to_string(&output).unwrap();
        assert_eq!(ir.contains("_record("), proofs);
        for level in ["-O0", "-O2"] {
            let executable = scratch.0.join("aggregate");
            let clang = std::process::Command::new("clang")
                .arg(level)
                .arg(&output)
                .arg("-lm")
                .arg("-o")
                .arg(&executable)
                .output()
                .unwrap();
            assert!(
                clang.status.success(),
                "{}",
                String::from_utf8_lossy(&clang.stderr)
            );
            let result = std::process::Command::new(executable).output().unwrap();
            assert!(result.status.success());
            assert_eq!(result.stdout, b"6\n");
        }
    }
}

#[test]
fn records_passed_to_other_planets_keep_the_published_managed_abi() {
    let program = compile(
        r#"
        struct Sample { count: i32 }
        fn read(sample: Sample) { sample.count + 0 }
        $sample: Sample = .{ count = 6 };
        read(sample)
        "#,
    );
    let names: Vec<_> = program
        .functions
        .iter()
        .map(|function| function.name.clone())
        .collect();
    let mut owners = vec!["library".to_owned(); names.len()];
    owners[program.entry] = "application".to_owned();
    let units = llvm::emit_units(&program, &owners, &names);
    assert!(units["application"].contains("call ptr @__vita_array_new(i64 1)"));
    assert!(units["application"].contains("declare hidden { ptr, i1 } @__vita_planet_"));
    assert!(units.values().all(|unit| !unit.contains("_record(")));
}
