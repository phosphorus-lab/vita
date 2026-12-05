mod redesign_support;

use redesign_support::{assert_output, assert_program};
use std::{fs, process::Command};
use vita::ir::{ExpressionKind, Statement};

#[test]
fn early_returns_release_partially_evaluated_calls_aggregates_and_paths() {
    let source = r#"
        struct Row { items: i32[2] }
        fn number(n: i32) { n }
        fn consume(pair: i32[2], rest: i32[]) { pair[0] + rest[0] }
        impl Row { fn get(n: usize) { .items[n] } }
        fn check(which: i32) -> i32 {
            $row: Row = .{items = [1, 2]};
            $rows = [row]; $alias = rows;
            rows[0].items[1] += which == 1 ? { return 1; }! { 1 };
            rows[0].items[which == 2 ? { return 2; }! { 0usize }] = 7;
            $n = rows[0].get(which == 3 ? { return 3; }! { 0 });
            consume([number(n), number(4)], [number(5), which == 4 ? { return 4; }! { 0 }]);
            alias[0].items[0]
        }
        print(check(1)); print(check(2)); print(check(3)); print(check(4)); check(0)
    "#;
    let program = vita::redesign::check(source).unwrap();
    let scratch = redesign_support::Scratch::new();
    let llvm = scratch.0.join("program.ll");
    fs::write(&llvm, vita::llvm::emit(&program)).unwrap();
    let counter = scratch.0.join("count.c");
    fs::write(
        &counter,
        r#"
        #include <assert.h>
        #include <stddef.h>
        void *__real_malloc(size_t);
        void __real_free(void *);
        static long live;
        void *__wrap_malloc(size_t n) {
            void *p = __real_malloc(n);
            if (p) ++live;
            return p;
        }
        void __wrap_free(void *p) {
            if (p) --live;
            __real_free(p);
        }
        __attribute__((destructor)) static void verify(void) { assert(live == 0); }
    "#,
    )
    .unwrap();
    for level in ["-O0", "-O2"] {
        let binary = scratch.0.join("program");
        let build = Command::new("clang")
            .arg(level)
            .arg(&llvm)
            .arg(&counter)
            .args(["-Wl,--wrap=malloc,--wrap=free", "-o"])
            .arg(&binary)
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let run = Command::new(binary).output().unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(run.stdout, b"1\n2\n3\n4\n1\n");
    }
}

#[test]
fn releases_dead_and_branch_excluded_bindings_on_the_selected_edge() {
    let program = vita::redesign::check(
        r#"
        fn main() {
            $never_used = 14;
            $yes_only = 20;
            $no_only = 30;
            $choice = true;
            ? choice { print(yes_only); }! { print(no_only); }
        }
        "#,
    )
    .unwrap();
    let function = &program.functions[program.entry];
    let [
        Statement::Initialize { local: unused, .. },
        Statement::ReleaseCell(released),
        ..,
    ] = function.body.statements.as_slice()
    else {
        panic!("an unused initializer must be released immediately");
    };
    assert_eq!(unused, released);
    let (then_block, else_block, condition) = function
        .body
        .statements
        .iter()
        .find_map(|statement| match statement {
            Statement::If {
                then_block,
                else_block,
                condition,
            } => Some((then_block, else_block, condition)),
            _ => None,
        })
        .unwrap();
    assert!(
        matches!(&condition.kind, ExpressionKind::CellRead(value) if matches!(value.kind, ExpressionKind::ReleaseCells { .. }))
    );
    let name = |statement: &Statement| match statement {
        Statement::ReleaseCell(local) => function.locals[*local].name.as_str(),
        _ => panic!("expected a branch-edge release"),
    };
    assert_eq!(name(&then_block.statements[0]), "no_only");
    assert_eq!(name(&else_block.statements[0]), "yes_only");
    assert_program(&program, "20\n");
}

#[test]
fn releases_slots_on_last_use_without_breaking_loop_back_edges_or_returned_aliases() {
    assert_output(
        r#"
        fn share(value: i32) { value }
        fn main() {
            $limit = 3;
            $n = 0;
            $sum = 0;
            * n < limit {
                n += 1;
                ? n == 2 { continue; }
                $item = share(n);
                sum += item;
            }
            $retained = share(sum);
            * {
                &retained += 1;
                ? retained == 5 { break; }
            }
            retained
        }
        "#,
        "5\n",
    );
}

#[test]
fn captures_the_update_target_before_an_unconditional_rhs_rebind() {
    assert_output(
        r#"
        fn main() {
            $a = 3;
            $b = a;
            $other = 20;
            &b = { b = other; 5 };
            $array = [a];
            &array[0] += { array = [other]; 1 };
            print(b);
            print(array[0]);
            a
        }
        "#,
        "20\n20\n6\n",
    );
}
