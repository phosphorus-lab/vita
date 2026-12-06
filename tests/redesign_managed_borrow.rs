mod redesign_support;

use redesign_support::{Scratch, assert_native_failure, assert_program};
use vita::{Program, compile_redesign_file, diagnostic::FailureKind, llvm};

fn compile(source: &str) -> Program {
    let work = Scratch::new();
    let file = work.0.join("managed.vita");
    std::fs::write(&file, source).unwrap();
    compile_redesign_file(&file).unwrap()
}

fn baseline(program: &Program) -> String {
    llvm::emit_with_lowering_options(
        program,
        llvm::LoweringOptions {
            native_proofs: false,
            ..llvm::LoweringOptions::default()
        },
    )
}

fn function_body(ir: &str, name: &str) -> String {
    let signature = format!(" {name}(");
    let line = ir
        .lines()
        .find(|line| line.starts_with("define ") && line.contains(&signature))
        .unwrap();
    ir.split_once(line)
        .unwrap()
        .1
        .split_once("\n}")
        .unwrap()
        .0
        .to_owned()
}

fn entry(ir: &str, program: &Program) -> String {
    function_body(ir, &format!("@__vita_function_{}", program.entry))
}

fn symbol(program: &Program, name: &str) -> String {
    let ordinal = program
        .functions
        .iter()
        .position(|item| item.name == name)
        .unwrap();
    format!("@__vita_function_{ordinal}")
}

fn leases(body: &str, callee: &str) -> Vec<bool> {
    let target = format!(" {callee}(");
    let call = body
        .lines()
        .find(|line| line.contains("call ") && line.contains(&target))
        .unwrap();
    let arguments = call.split_once(&target).unwrap().1;
    arguments
        .split("{ ptr, i1 } ")
        .skip(1)
        .map(|tail| {
            let input = tail.split([',', ')']).next().unwrap();
            let extracted = format!(" = extractvalue {{ ptr, i1 }} {input}, 0");
            let pointer = body
                .lines()
                .find_map(|line| line.split_once(&extracted).map(|(ptr, _)| ptr.trim()))
                .unwrap();
            body.contains(&format!("call void @__vita_cell_retain(ptr {pointer})"))
        })
        .collect()
}

#[test]
fn arrays_enums_and_nested_records_transfer_owners_through_recursive_calls() {
    let program = compile(
        r#"
        struct Packet { values: i32[] }
        enum Message { Data(Packet), Empty }
        fn sum(values: i32[], first: bool) -> i32 {
            first ? { again(values, false) }! { values[0] + 1 }
        }
        fn again(values: i32[], first: bool) -> i32 {
            (values.len() > 0) ? { sum(values, first) }! { 0 }
        }
        fn unpack(message: Message) -> i32 {
            message => { Message::Data(packet) => sum(packet.values, true), Message::Empty => 0 }
        }
        fn inspect(packet: Packet) -> i32 { sum(packet.values, true) }
        $packet: Packet = .{ values = [7] };
        print(unpack(Message::Data(packet)));
        inspect(packet)
        "#,
    );
    let native = llvm::emit(&program);
    let baseline = baseline(&program);
    for (caller, callee) in [
        ("main", "unpack"),
        ("main", "inspect"),
        ("sum", "again"),
        ("again", "sum"),
        ("unpack", "sum"),
        ("inspect", "sum"),
    ] {
        let caller = symbol(&program, caller);
        let callee = symbol(&program, callee);
        assert!(!leases(&function_body(&native, &caller), &callee)[0]);
        assert!(leases(&function_body(&baseline, &caller), &callee)[0]);
    }
    assert_program(&program, "8\n8\n");
}

#[test]
fn escaping_payloads_and_writable_parameters_keep_their_leases() {
    let program = compile(
        r#"
        enum Pair { One(i32[]), None }
        fn expose(value: Pair) -> i32[] {
            value => { Pair::One(saved) => saved, Pair::None => [0] }
        }
        fn mutate(values: i32[]) { &values[0] += 4; }
        $values: i32[] = [7];
        $pair = Pair::One(values);
        $escaped = expose(pair);
        mutate(&escaped);
        values[0]
        "#,
    );
    let optimized = entry(&llvm::emit(&program), &program);
    assert_eq!(leases(&optimized, &symbol(&program, "expose")), [true]);
    assert_eq!(leases(&optimized, &symbol(&program, "mutate")), [true]);
    assert_program(&program, "11\n");
}

#[test]
fn another_argument_can_share_the_map_and_write_its_own_copy() {
    let program = compile(
        r#"
        fn observe(items: i32[], writable: i32[]) -> i32 {
            print(items[0]);
            writable[0] += 2;
            writable[0] + 0
        }
        $values: i32[] = [7];
        observe(values, values)
        "#,
    );
    let optimized = entry(&llvm::emit(&program), &program);
    let callee = symbol(&program, "observe");
    assert_eq!(leases(&optimized, &callee), [false, true]);
    assert_eq!(
        leases(&entry(&baseline(&program), &program), &callee),
        [true, true]
    );
    assert_program(&program, "7\n9\n");
}

#[test]
fn later_arguments_can_rebind_the_source_or_return_before_the_call() {
    let program = compile(
        r#"
        fn observe(items: i32[], extra: i32) -> i32 { items[0] + extra }
        fn use(early: bool) -> i32 {
            $items: i32[] = [7];
            observe(items, early ? { return 19; }! { items = [8]; 1 })
        }
        print(use(true)); use(false)
        "#,
    );
    let native = llvm::emit(&program);
    let baseline = baseline(&program);
    let caller = symbol(&program, "use");
    let callee = symbol(&program, "observe");
    // The early-return branch still releases the single acquired argument.
    assert_eq!(
        leases(&function_body(&native, &caller), &callee),
        [false, true]
    );
    assert_eq!(
        leases(&function_body(&baseline, &caller), &callee),
        [true, true]
    );
    assert_program(&program, "19\n8\n");
}

#[test]
fn cross_unit_reads_use_the_linked_objects_promise_and_preserve_errors() {
    let program = compile(
        r#"
        fn inspect(values: i32[], index: usize) -> i32 { values[index] + 0 }
        $values: i32[] = [7];
        inspect(values, 1)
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
    let no_proofs = llvm::emit_units_with_lowering_options(
        &program,
        &owners,
        &names,
        llvm::LoweringOptions {
            native_proofs: false,
            ..llvm::LoweringOptions::default()
        },
    );
    let application = &units["application"];
    let function_name = |module: &str, word: &str| {
        module
            .lines()
            .find(|line| line.starts_with(word) && line.contains("@__vita_planet_"))
            .unwrap()
            .split_once('@')
            .unwrap()
            .1
            .split_once('(')
            .map(|(name, _)| format!("@{name}"))
            .unwrap()
    };
    let caller = function_name(application, "define hidden");
    let callee = function_name(application, "declare hidden");
    assert_eq!(
        leases(&function_body(application, &caller), &callee),
        [false, true]
    );
    assert_eq!(
        leases(&function_body(&no_proofs["application"], &caller), &callee),
        [true, true]
    );
    let marker = format!("{callee}_readonly_v1_0");
    assert!(application.contains(&format!("{marker} = extern_weak hidden constant")));
    assert!(units["library"].contains(&format!("{marker} = hidden constant")));
    assert!(!no_proofs["library"].contains(&marker));
    let scratch = redesign_support::Scratch::new();
    let source = scratch.0.join("app.ll");
    let library = scratch.0.join("library.ll");
    let executable = scratch.0.join("app");
    std::fs::write(&source, application).unwrap();
    for object in [&units["library"], &no_proofs["library"]] {
        std::fs::write(&library, object).unwrap();
        for optimization in ["-O0", "-O2"] {
            let build = std::process::Command::new("clang")
                .args([optimization, "-o"])
                .arg(&executable)
                .arg(&source)
                .arg(&library)
                .arg("-lm")
                .output()
                .unwrap();
            assert!(
                build.status.success(),
                "{}",
                String::from_utf8_lossy(&build.stderr)
            );
            let run = std::process::Command::new(&executable).output().unwrap();
            assert_eq!(run.status.code(), Some(70));
            assert!(String::from_utf8_lossy(&run.stderr).contains("bounds"));
        }
    }
    assert_native_failure(&program, FailureKind::Bounds);
}
