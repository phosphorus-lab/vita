mod redesign_support;

use std::process::Command;
use vita::{Program, compile_redesign_file, llvm};

use redesign_support::{Scratch, assert_program};

fn compile(source: &str) -> Program {
    let scratch = Scratch::new();
    let path = scratch.0.join("aggregate.vita");
    std::fs::write(&path, source).unwrap();
    compile_redesign_file(&path).unwrap()
}

#[test]
fn deferred_and_reused_records_preserve_observable_identity() {
    let program = compile(
        r#"
        #stdlib::mem;
        struct Pair { first: i32, second: i32 }

        fn alias(pair: Pair) -> Pair { pair }
        $pair: Pair = .{ first = 2, second = 3 };
        print(pair.first);
        $saved = alias(pair);
        $leaf = saved.first;
        $shallow = mem::copy(pair);
        $deep = mem::clone(pair);
        print(mem::same(pair, saved));
        print(mem::same(pair.first, shallow.first));
        print(mem::same(pair.first, deep.first));
        &leaf = 7;
        pair = .{ first = 8, second = 9 };
        print(mem::same(pair, saved));
        print(mem::same(leaf, saved.first));
        print(pair.first);
        print(saved.first);
        print(shallow.first);
        print(deep.first);
        $n = 0;
        * n < 8 {
            pair = .{ first = pair.first + 2, second = n + 30 };
            n += 1;
        }
        print(pair.first);
        print(pair.second);
        print(saved.second);
        "#,
    );
    let ir = llvm::emit(&program);
    assert!(ir.contains("call ptr @__vita_record_take_storage("));
    assert_program(
        &program,
        "2\ntrue\ntrue\nfalse\nfalse\ntrue\n8\n7\n7\n2\n24\n37\n3\n",
    );
}

#[test]
fn packed_views_and_compact_payloads_keep_each_leaf_alive() {
    let program = compile(
        r#"
        #stdlib::mem;
        struct Holder { first: i32[], second: i32[] }
        enum Optional { Empty, Present(Holder) }

        fn make() -> Optional {
            $values = [3; 73];
            $view = values[30..68];
            $holder: Holder = .{ first = view, second = view };
            Optional::Present(holder)
        }
        $entry = make();
        $shallow = mem::copy(entry);
        $deep = mem::clone(entry);
        $original = entry => {
            Optional::Present(value) => value,
            Optional::Empty => .{ first = [], second = [] },
        };
        $copy = shallow => {
            Optional::Present(value) => value,
            Optional::Empty => .{ first = [], second = [] },
        };
        $clone = deep => {
            Optional::Present(value) => value,
            Optional::Empty => .{ first = [], second = [] },
        };
        print(mem::same(original, copy));
        print(mem::same(original.first, clone.first));
        print(mem::same(clone.first, clone.second));
        $leaf = original.first[34];
        $entry_alias = entry;
        &entry = Optional::Empty;
        print(entry_alias => { Optional::Empty => true, _ => false });
        &entry_alias = Optional::Present(copy);
        print(entry => { Optional::Present(value) => mem::same(value, copy), _ => false });
        &leaf = 17;
        print(copy.second[34]);
        print(clone.first[34]);
        print(mem::same(leaf, copy.first[34]));
        $view = copy.second[1..37];
        view[33] = 22;
        print(view[33]);
        print(copy.second[34]);
        &clone.first[34] = 41;
        print(clone.second[34]);
        "#,
    );
    assert_program(
        &program,
        "true\nfalse\ntrue\ntrue\ntrue\n17\n3\ntrue\n22\n17\n41\n",
    );
}

#[test]
fn nested_foreign_receivers_keep_the_managed_abi_across_proof_versions() {
    const EXPECTED: &str = "11\ntrue\n14\nfalse\n14\n34\n";
    let program = compile(
        r#"
        #stdlib::mem;
        struct Point { value: i32 }
        struct Outer { items: Point[] }
        impl Point {
            @fn get() -> i32 { .value + 0 }
            @fn add(by: i32) { &.value += by; }
        }
        fn get(outer: Outer) -> i32 { outer.items[0].get() }
        fn pick(outer: Outer) -> Point { outer.items[0] }

        $initial: Point = .{ value = 11 };
        $outer: Outer = .{ items = [initial] };
        print(get(outer));
        $saved = pick(outer);
        print(mem::same(initial, saved));
        (&outer.items[0]).add(3);
        print(saved.get());
        $fresh: Point = .{ value = 34 };
        outer.items[0] = fresh;
        print(mem::same(saved, outer.items[0]));
        print(saved.get());
        print(get(outer));
        "#,
    );
    assert_program(&program, EXPECTED);

    let keys: Vec<_> = (0..program.functions.len())
        .map(|index| index.to_string())
        .collect();
    let mut owners = vec!["library".to_owned(); keys.len()];
    owners[program.entry] = "application".to_owned();
    let optimized = llvm::emit_units(&program, &owners, &keys);
    let baseline = llvm::emit_units_with_lowering_options(
        &program,
        &owners,
        &keys,
        llvm::LoweringOptions {
            native_proofs: false,
            ..llvm::LoweringOptions::default()
        },
    );
    let scratch = Scratch::new();
    let app = scratch.0.join("app.ll");
    let library = scratch.0.join("library.ll");
    let executable = scratch.0.join("program");
    for (app_ir, lib_ir) in [
        (&optimized["application"], &baseline["library"]),
        (&baseline["application"], &optimized["library"]),
    ] {
        std::fs::write(&app, app_ir).unwrap();
        std::fs::write(&library, lib_ir).unwrap();
        for optimization in ["-O0", "-O2"] {
            let build = Command::new("clang")
                .arg(optimization)
                .arg(&app)
                .arg(&library)
                .args(["-lm", "-o"])
                .arg(&executable)
                .output()
                .unwrap();
            assert!(
                build.status.success(),
                "{}",
                String::from_utf8_lossy(&build.stderr)
            );
            let run = Command::new(&executable).output().unwrap();
            assert!(
                run.status.success(),
                "{}",
                String::from_utf8_lossy(&run.stderr)
            );
            assert_eq!(run.stdout, EXPECTED.as_bytes());
        }
    }
}
