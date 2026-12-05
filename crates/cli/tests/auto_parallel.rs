use std::fs;
use std::process::{Command, Output};

#[path = "../../../tests/redesign_support/mod.rs"]
mod redesign_support;
use redesign_support::Scratch;

const FLAG: &str = "--experimental-auto-parallel";
const SOURCE: &str = r#"
#stdlib::{process, io};
fn main() {
    $i = usize::parse(process::arg(1)).unwrap();
    $end = usize::parse(process::arg(2)).unwrap();
    $m = usize::parse(process::arg(3)).unwrap();
    $count = usize::parse(process::arg(4)).unwrap();
    io::writeln("begin");
    * i < end {
        ? (i * i + i) % m < 1234 { count += 1; }
        i += 1;
    }
    io::writeln(i);
    io::writeln(count);
}
"#;

fn success(output: Output) -> Vec<u8> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
fn proof_dispatch_and_checked_fallback_match_the_serial_executable() {
    let dir = Scratch::new();
    let vitac = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_vitac"))
            .current_dir(&dir.0)
            .args(args)
            .output()
            .unwrap()
    };
    fs::write(dir.0.join("count.vita"), SOURCE).unwrap();
    let ir = success(vitac(&["emit-llvm", "count.vita", FLAG]));
    assert!(String::from_utf8_lossy(&ir).contains("auto-parallel range-count/v1"));
    fs::write(dir.0.join("count.ll"), ir).unwrap();
    success(
        Command::new("opt")
            .current_dir(&dir.0)
            .args(["-passes=verify", "-disable-output", "count.ll"])
            .output()
            .unwrap(),
    );
    // Override capacity so this also exercises dispatch on a one-CPU CI host.
    // The successful path still starts and joins a real POSIX thread.
    fs::write(
        dir.0.join("probe.c"),
        r#"
#define _GNU_SOURCE
#include <pthread.h>
#include <sched.h>
#include <stdio.h>
#include <stdlib.h>
#include <errno.h>
int __wrap_sched_getaffinity(pid_t pid, size_t size, cpu_set_t *set) {
    CPU_ZERO(set);
    CPU_SET(0, set);
    int capacity = getenv("ONE_CPU") ? 1 : getenv("THREE_CPUS") ? 3 : 16;
    for (int i = 1; i < capacity; ++i) CPU_SET(i, set);
    return 0;
}
int __real_pthread_create(pthread_t *, const pthread_attr_t *, void *(*)(void *), void *);
int __wrap_pthread_create(pthread_t *t, const pthread_attr_t *a, void *(*f)(void *), void *x) {
    fputs("dispatch\n", stderr);
    static int attempts;
    ++attempts;
    if (getenv("DENY_SPAWN") || (getenv("DENY_FOURTH") && attempts == 4)) return EAGAIN;
    return __real_pthread_create(t, a, f, x);
}
int __real_pthread_join(pthread_t, void **);
int __wrap_pthread_join(pthread_t t, void **out) {
    int result = __real_pthread_join(t, out);
    if (!result) fputs("joined\n", stderr);
    return result;
}
"#,
    )
    .unwrap();
    for level in ["-O0", "-O2"] {
        success(vitac(&["count.vita", level, "-o", "serial"]));
        success(
            Command::new("clang")
                .current_dir(&dir.0)
                .args([
                    level,
                    "count.ll",
                    "probe.c",
                    "-Wl,--wrap=sched_getaffinity,--wrap=pthread_create,--wrap=pthread_join",
                    "-pthread",
                    "-lm",
                    "-o",
                    "parallel",
                ])
                .output()
                .unwrap(),
        );
        let run = |name: &str, args: &[&str], mode: Option<&str>| {
            let mut cmd = Command::new(dir.0.join(name));
            cmd.args(args)
                .env_remove("ONE_CPU")
                .env_remove("DENY_SPAWN")
                .env_remove("THREE_CPUS")
                .env_remove("DENY_FOURTH");
            if let Some(mode) = mode {
                cmd.env(mode, "1");
            }
            cmd.output().unwrap()
        };
        for (start, end, modulus, initial, mode, attempts, joins) in [
            ("7", "1048584", "32749", "11", None, 1, 1),
            ("7", "4194314", "32749", "11", None, 7, 7),
            ("7", "4194314", "32749", "11", Some("THREE_CPUS"), 2, 2),
            ("7", "4194314", "32749", "11", Some("DENY_FOURTH"), 4, 3),
            ("7", "1048584", "32749", "11", Some("ONE_CPU"), 0, 0),
            ("7", "1048584", "32749", "11", Some("DENY_SPAWN"), 1, 0),
            ("7", "1048582", "32749", "11", None, 0, 0),
            ("7", "2", "0", "11", None, 0, 0),
            ("7", "1048584", "0", "11", None, 0, 0),
            ("7", "1048584", "32749", "18446744073709551615", None, 0, 0),
            ("4294967296", "4296015872", "32749", "11", None, 0, 0),
        ] {
            let args = [start, end, modulus, initial];
            let baseline = run("serial", &args, None);
            let actual = run("parallel", &args, mode);
            assert_eq!(actual.status.code(), baseline.status.code());
            assert_eq!(actual.stdout, baseline.stdout);
            let mut expected_errors = b"dispatch\n".repeat(attempts);
            expected_errors.extend(b"joined\n".repeat(joins));
            expected_errors.extend(baseline.stderr);
            assert_eq!(actual.stderr, expected_errors, "{args:?} {mode:?}");
            if attempts > 0 {
                let count = (7..end.parse::<u64>().unwrap())
                    .filter(|i| (i * i + i) % 32749 < 1234)
                    .count()
                    + 11;
                assert_eq!(actual.stdout, format!("begin\n{end}\n{count}\n").as_bytes());
            }
        }
    }
}

#[test]
fn flags_effects_and_loop_carried_values_control_eligibility() {
    let dir = Scratch::new();
    let emit = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_vitac"))
            .current_dir(&dir.0)
            .args(["emit-llvm", "count.vita"])
            .args(args)
            .output()
            .unwrap()
    };
    fs::write(dir.0.join("count.vita"), SOURCE).unwrap();
    assert!(!String::from_utf8_lossy(&success(emit(&[]))).contains("@__vita_auto_count_chunks"));
    assert!(!emit(&[FLAG, "--no-proofs"]).status.success());
    for change in ["count += 1; io::writeln(i);", "&count += 1;"] {
        fs::write(
            dir.0.join("count.vita"),
            SOURCE.replace("count += 1;", change),
        )
        .unwrap();
        assert!(
            !String::from_utf8_lossy(&success(emit(&[FLAG]))).contains("@__vita_auto_count_chunks")
        );
    }
    fs::write(
        dir.0.join("count.vita"),
        SOURCE.replace("i * i + i", "i + count"),
    )
    .unwrap();
    assert!(
        !String::from_utf8_lossy(&success(emit(&[FLAG]))).contains("@__vita_auto_count_chunks")
    );
}

#[test]
fn incremental_build_distinguishes_parallel_and_serial_artifacts() {
    let dir = Scratch::new();
    fs::write(dir.0.join("count.vita"),
        "$i: usize = 0; $n: usize = 0; * i < 1048581 { ? i % 7 == 0 { n += 1; } i += 1; } print(n);").unwrap();
    for parallel in [false, true, false] {
        let mut build = Command::new(env!("CARGO_BIN_EXE_vitac"));
        build.current_dir(&dir.0).args([
            "count.vita",
            "-O0",
            "--incremental",
            "cache",
            "-o",
            "app",
        ]);
        if parallel {
            build.arg(FLAG);
        }
        success(build.output().unwrap());
        let exe = dir.0.join("app");
        let symbols = success(Command::new("nm").arg("-u").arg(&exe).output().unwrap());
        assert_eq!(
            String::from_utf8_lossy(&symbols).contains("sched_getaffinity"),
            parallel
        );
        assert_eq!(success(Command::new(exe).output().unwrap()), b"149798\n");
    }
}
