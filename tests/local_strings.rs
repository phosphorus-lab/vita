mod redesign_support;

use redesign_support::{Scratch, assert_native_failure, assert_program};
use std::{fs, process::Command};
use vita::diagnostic::FailureKind;
use vita::ir::{Scalar, Type};
use vita::{llvm, redesign, scalar_locals};

#[test]
fn private_strings_keep_value_ownership_without_cells() {
    let original = redesign::check(
        r#"
        fn check(stop: bool) -> usize {
            $text = str::format("é{}", 1);
            print(text.byte_len());
            $seen = text.contains({
                ? stop { return 9usize; }
                text = str::format("ก{}", 2);
                "é1"
            });
            print(seen);
            text.byte_at(0)
        }
        fn main() {
            print(check(true));
            print(check(false));
        }
        "#,
    )
    .unwrap();
    let (optimized, certificates) = scalar_locals::optimize(&original);
    assert!(certificates.iter().any(|proof| {
        scalar_locals::verify(&original, proof)
            && proof.locals.iter().any(|&local| {
                let original = &original.functions[proof.function].locals[local];
                let optimized = &optimized.functions[proof.function].locals[local];
                original.name == "text" && optimized.ty == Type::Scalar(Scalar::Str)
            })
    }));
    let text_cells = |program| {
        llvm::emit(program)
            .lines()
            .filter(|line| {
                line.contains("call ptr @__vita_cell_new(") && line.ends_with(", i1 true)")
            })
            .count()
    };
    assert_eq!(text_cells(&original) - text_cells(&optimized), 2);
    for program in [&original, &optimized] {
        assert_program(program, "3\n9\n3\ntrue\n224\n");
    }
    assert_releases_all_allocations(&optimized);
}

#[test]
fn fresh_strings_rebind_across_branches_and_release_on_loop_edges() {
    let original = redesign::check(
        r#"
        fn main() {
            $index = 0;
            * {
                index += 1;
                $text = str::format("é{}", index);
                ? index == 1 { continue; }
                ? index == 4 { break; }
                text = index == 2 ? { str::format("{text}!") }! { str::format("ก{index}") };
                print(text);
            }
        }
        "#,
    )
    .unwrap();
    let (optimized, _) = scalar_locals::optimize(&original);
    let text = optimized.functions[optimized.entry]
        .locals
        .iter()
        .find(|local| local.name == "text")
        .unwrap();
    assert_eq!(text.ty, Type::Scalar(Scalar::Str));
    for program in [&original, &optimized] {
        assert_program(program, "é2!\nก3\n");
        assert_releases_all_allocations(program);
    }
}

#[test]
fn replays_string_checks_and_declines_aliases_and_escapes() {
    let original = redesign::check(
        r#"$text = str::format("é{}", 1); print(text.byte_len()); text.byte_at(5)"#,
    )
    .unwrap();
    let (optimized, proofs) = scalar_locals::optimize(&original);
    assert_eq!(proofs[0].locals, [0]);
    let mut with_destructor = original.clone();
    with_destructor.functions[original.entry].locals[0].drop = Some(original.entry);
    assert!(!scalar_locals::verify(&with_destructor, &proofs[0]));
    for program in [&original, &optimized] {
        assert_native_failure(program, FailureKind::Bounds);
    }
    for (source, expected) in [
        (
            r#"$text = str::format("é{}", 1); $alias = text; &alias = "new"; print(text)"#,
            "new\n",
        ),
        (
            r#"$text = str::format("é{}", 1); $alias = text; print(alias.byte_len())"#,
            "3\n",
        ),
        (
            r#"fn modify(value: str) { &value = "new"; } $text = str::format("é{}", 1); modify(&text); print(text)"#,
            "new\n",
        ),
        (
            r#"$text = str::format("é{}", 1); $array = [text]; &array[0] = "new"; print(text)"#,
            "new\n",
        ),
        (
            r#"fn count(text: str) { text.byte_len() } print(count("é"))"#,
            "2\n",
        ),
        (
            r#"fn give() -> str { $text = str::format("é{}", 1); text } print(give())"#,
            "é1\n",
        ),
    ] {
        let program = redesign::check(source).unwrap();
        let (function, local) = program
            .functions
            .iter()
            .enumerate()
            .find_map(|(function, body)| {
                body.locals
                    .iter()
                    .position(|local| local.name == "text")
                    .map(|local| (function, local))
            })
            .unwrap();
        let forged = scalar_locals::Certificate {
            function,
            locals: vec![local],
        };
        assert!(!scalar_locals::verify(&program, &forged), "{source}");
        let (optimized, _) = scalar_locals::optimize(&program);
        assert_eq!(
            optimized.functions[function].locals[local].ty,
            Type::Cell(Scalar::Str),
        );
        assert_program(&optimized, expected);
    }
}

fn assert_releases_all_allocations(program: &vita::Program) {
    let scratch = Scratch::new();
    let ll = scratch.0.join("text.ll");
    let counter = scratch.0.join("count.c");
    let executable = scratch.0.join("text");
    fs::write(&ll, llvm::emit(program)).unwrap();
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
        let build = Command::new("clang")
            .arg(level)
            .arg(&ll)
            .arg(&counter)
            .args(["-Wl,--wrap=malloc,--wrap=free", "-o"])
            .arg(&executable)
            .output()
            .unwrap();
        assert!(build.status.success(), "{build:?}");
        let run = Command::new(&executable).output().unwrap();
        assert!(run.status.success(), "{run:?}");
    }
}
