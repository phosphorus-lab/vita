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

const THREAD_PROBE: &str = r#"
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
    fs::write(dir.0.join("probe.c"), THREAD_PROBE).unwrap();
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

#[test]
fn array_workers_borrow_a_slice_and_observe_shared_and_detached_elements() {
    let dir = Scratch::new();
    let prefix = "#stdlib::process; fn main() {";
    let body = r#"
        $view = a[1..65540];
        &a[32770] = -7;
        view[3] = -2;
        $i: usize = 1;
        $end = usize::parse(process::arg(1)).unwrap();
        $count = usize::parse(process::arg(2)).unwrap();
        print(42);
        * i < end { ? view[i] < 0 { count += 1; } i += 1; }
        print(i); print(count); print(a[4]); print(view[3]);
    }"#;
    let source = format!("{prefix} $a = [{}1]; {body}", "1,".repeat(65540));
    fs::write(dir.0.join("view.vita"), source).unwrap();
    let vitac = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_vitac"))
            .current_dir(&dir.0)
            .args(args)
            .output()
            .unwrap()
    };
    let ir = success(vitac(&["emit-llvm", "view.vita", FLAG]));
    assert!(String::from_utf8_lossy(&ir).contains("auto-parallel array-count/v1"));
    fs::write(dir.0.join("view.ll"), ir).unwrap();
    fs::write(dir.0.join("probe.c"), THREAD_PROBE).unwrap();
    success(
        Command::new("opt")
            .current_dir(&dir.0)
            .args(["-passes=verify", "-disable-output", "view.ll"])
            .output()
            .unwrap(),
    );
    for level in ["-O0", "-O2"] {
        success(vitac(&[level, "view.vita", "-o", "serial"]));
        success(
            Command::new("clang")
                .current_dir(&dir.0)
                .args([
                    level,
                    "view.ll",
                    "probe.c",
                    "-Wl,--wrap=sched_getaffinity,--wrap=pthread_create,--wrap=pthread_join",
                    "-pthread",
                    "-lm",
                    "-o",
                    "auto",
                ])
                .output()
                .unwrap(),
        );
        for (end, initial, spawned) in [
            ("65538", "5", true),
            ("18", "5", false),
            ("65540", "5", false),
            ("65538", "18446744073709551615", false),
        ] {
            let run = |name: &str| {
                Command::new(dir.0.join(name))
                    .args([end, initial])
                    .env_remove("ONE_CPU")
                    .env_remove("DENY_SPAWN")
                    .env_remove("DENY_FOURTH")
                    .output()
                    .unwrap()
            };
            let serial = run("serial");
            let parallel = run("auto");
            assert_eq!(serial.status, parallel.status);
            assert_eq!(serial.stdout, parallel.stdout);
            let mut expected = Vec::new();
            if spawned {
                expected.extend_from_slice(b"dispatch\njoined\n");
                assert_eq!(parallel.stdout, b"42\n65538\n7\n1\n-2\n");
            }
            expected.extend(serial.stderr);
            assert_eq!(parallel.stderr, expected);
        }
    }
}

#[test]
fn array_count_preserves_interpreter_results_and_rejects_effects() {
    let dir = Scratch::new();
    let body = "$a = [0, 3, 7, 0, 0]; $view = a[1..5]; $i: usize = 0; $n: usize = 0; * i < 4 { ? view[i] == 0 { n += 1; } i += 1; } print(n);";
    for (step, eligible) in [
        ("n += 1;", true),
        ("n += 1; &a[2] = 0;", false),
        ("print(i); n += 1;", false),
    ] {
        fs::write(dir.0.join("small.vita"), body.replace("n += 1;", step)).unwrap();
        let vitac = |args: &[&str]| {
            success(
                Command::new(env!("CARGO_BIN_EXE_vitac"))
                    .current_dir(&dir.0)
                    .args(args)
                    .output()
                    .unwrap(),
            )
        };
        let ir = vitac(&["emit-llvm", "small.vita", FLAG]);
        assert_eq!(
            String::from_utf8_lossy(&ir).contains("auto-parallel array-count/v1"),
            eligible
        );
        let expected = vitac(&["run", "small.vita"]);
        for level in ["-O0", "-O2"] {
            vitac(&[level, FLAG, "small.vita", "-o", "app"]);
            assert_eq!(
                success(Command::new(dir.0.join("app")).output().unwrap()),
                expected
            );
        }
    }
}

#[test]
fn independent_regions_commit_or_replay_against_the_checked_program() {
    let dir = Scratch::new();
    let body = r#"
    $mode = usize::parse(process::arg(1)).unwrap();
    $end = usize::parse(process::arg(2)).unwrap();
    $i: usize = 1;
    $out = a;
    $other = [ZEROS];
    $shared = other;
    print(71);
    * i < end {
        $at = i;
        ? mode == 1 { at = end - i; }
        ? mode == 2 { at = 0; }
        $v = a[i] + other[at];
        ? mode == 2 { out[at] += 1; }! { out[at] += v; }
        ? out[at] > 0 { other[at] = out[at] + 2; }
        ? mode == 3 {
            ? i == 8193 { other[at] = out[at] + 2147483647; }
        }
        i += 1;
    }
    &a[0] = 8;
    &a[8192] = 9;
    print(i); print(out[0]); print(out[8192]); print(other[8192]);
    print(shared[8192]);
    "#;
    let source = format!(
        "#stdlib::process; fn main() {{ $a = [{}1]; {} }}",
        "1,".repeat(8193),
        body.replace("ZEROS", &format!("{}0", "0,".repeat(8193)))
    );
    fs::write(dir.0.join("region.vita"), source).unwrap();
    let vitac = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_vitac"))
            .current_dir(&dir.0)
            .args(args)
            .output()
            .unwrap()
    };
    let ir = String::from_utf8(success(vitac(&["emit-llvm", "region.vita", FLAG]))).unwrap();
    assert!(ir.contains("auto-parallel independent-effects/v1"));
    assert!(ir.contains("cmpxchg"));
    // Observe commit separately from dispatch; a retried loop must never
    // publish a partial result, even after some chunks finish successfully.
    let marker = "; commit independent-effects/v1";
    assert_eq!(ir.matches(marker).count(), 1);
    let instrumented =
        ir.replace(marker, "call void @record_commit()") + "\ndeclare void @record_commit()\n";
    fs::write(dir.0.join("region.ll"), instrumented).unwrap();
    fs::write(
        dir.0.join("probe.c"),
        format!("{THREAD_PROBE}\nvoid record_commit(void) {{ fputs(\"commit\\n\", stderr); }}"),
    )
    .unwrap();
    success(
        Command::new("opt")
            .current_dir(&dir.0)
            .args(["-passes=verify", "-disable-output", "region.ll"])
            .output()
            .unwrap(),
    );
    for level in ["-O0", "-O2"] {
        success(vitac(&[level, "region.vita", "-o", "serial"]));
        success(
            Command::new("clang")
                .current_dir(&dir.0)
                .args([
                    level,
                    "region.ll",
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
        for (mode, end, policy, dispatch, joins, commit) in [
            ("0", "8194", None, 1, 1, true),
            ("1", "8194", None, 1, 1, true),
            ("2", "8194", None, 1, 1, false),
            ("3", "8194", None, 1, 1, false),
            ("0", "8195", None, 1, 1, false),
            ("0", "24576", Some("DENY_FOURTH"), 4, 3, false),
            ("0", "8194", Some("ONE_CPU"), 0, 0, false),
            ("0", "8194", Some("DENY_SPAWN"), 1, 0, false),
            ("0", "45", None, 0, 0, false),
        ] {
            let serial = Command::new(dir.0.join("serial"))
                .args([mode, end])
                .output()
                .unwrap();
            let mut parallel = Command::new(dir.0.join("parallel"));
            parallel
                .args([mode, end])
                .env_remove("ONE_CPU")
                .env_remove("DENY_SPAWN")
                .env_remove("THREE_CPUS")
                .env_remove("DENY_FOURTH");
            if let Some(policy) = policy {
                parallel.env(policy, "1");
            }
            let actual = parallel.output().unwrap();
            let mut trace = b"dispatch\n".repeat(dispatch);
            trace.extend(b"joined\n".repeat(joins));
            if commit {
                trace.extend(b"commit\n");
            }
            trace.extend(&serial.stderr);
            assert_eq!(actual.stderr, trace, "{level} {mode} {end} {policy:?}");
            assert_eq!(actual.status, serial.status);
            assert_eq!(actual.stdout, serial.stdout);
            if level == "-O0" && policy.is_none() && serial.status.success() {
                let interpreted = success(vitac(&[
                    "run",
                    "region.vita",
                    "--fuel",
                    "8000000",
                    "--",
                    mode,
                    end,
                ]));
                assert_eq!(actual.stdout, interpreted);
            }
        }
    }
}

#[test]
fn static_partitions_and_opaque_effects_have_distinct_lowerings() {
    let dir = Scratch::new();
    let source =
        "$i:usize=0; $a=[1,2]; $b=[2,1]; $out=[0,0]; * i < 2 { BODY i+=1; } print(out[0]);";
    for (body, eligible) in [
        ("out[i] = a[i] + b[i];", true),
        ("out[i] = a[i] + b[i]; print(i);", false),
        ("&out[i] = a[i] + b[i];", false),
        ("out[i] = a[i] + b[i]; i += 1;", false),
    ] {
        fs::write(dir.0.join("rule.vita"), source.replace("BODY", body)).unwrap();
        let ir = success(
            Command::new(env!("CARGO_BIN_EXE_vitac"))
                .current_dir(&dir.0)
                .args(["emit-llvm", "rule.vita", FLAG])
                .output()
                .unwrap(),
        );
        let ir = String::from_utf8(ir).unwrap();
        assert_eq!(
            ir.contains("auto-parallel independent-effects/v1"),
            eligible,
            "{body}"
        );
        if eligible {
            let worker = ir
                .split("define internal i64 @__vita_independent_loop_")
                .nth(1)
                .unwrap()
                .split("\n}")
                .next()
                .unwrap();
            assert!(!worker.contains("cmpxchg"));
        }
    }
}

#[test]
fn shared_write_grants_stay_on_the_caller() {
    let dir = Scratch::new();
    let source = format!(
        "fn bump(out:i32[], bias:i32) {{
            $i:usize=0;
            * i < out.len() {{ out[i] += bias; i += 1; }}
            print(out[8192]);
         }}
         fn main() {{
            $a=[{}1]; bump(a,3); print(a[8192]); bump(&a,3); print(a[8192]);
         }}",
        "1,".repeat(8193)
    );
    fs::write(dir.0.join("grant.vita"), source).unwrap();
    let vitac = |args: &[&str]| {
        success(
            Command::new(env!("CARGO_BIN_EXE_vitac"))
                .current_dir(&dir.0)
                .args(args)
                .output()
                .unwrap(),
        )
    };
    let expected = vitac(&["run", "grant.vita", "--fuel", "8000000"]);
    assert_eq!(expected, b"4\n1\n4\n4\n");
    let ir = vitac(&["emit-llvm", "grant.vita", FLAG]);
    assert!(String::from_utf8_lossy(&ir).contains("auto-parallel independent-effects/v1"));
    fs::write(dir.0.join("grant.ll"), ir).unwrap();
    fs::write(dir.0.join("probe.c"), THREAD_PROBE).unwrap();
    for level in ["-O0", "-O2"] {
        success(
            Command::new("clang")
                .current_dir(&dir.0)
                .args([
                    level,
                    "grant.ll",
                    "probe.c",
                    "-Wl,--wrap=sched_getaffinity,--wrap=pthread_create,--wrap=pthread_join",
                    "-pthread",
                    "-lm",
                    "-o",
                    "grant",
                ])
                .output()
                .unwrap(),
        );
        let actual = Command::new(dir.0.join("grant"))
            .env_remove("ONE_CPU")
            .env_remove("DENY_SPAWN")
            .env_remove("THREE_CPUS")
            .env_remove("DENY_FOURTH")
            .output()
            .unwrap();
        assert!(actual.status.success());
        assert_eq!(actual.stdout, expected);
        // Only the call with ordinary CoW writes dispatches.
        assert_eq!(actual.stderr, b"dispatch\njoined\n");
    }
}

#[test]
fn repeated_dispatch_uses_site_timing_and_retains_the_affinity_limit() {
    let dir = Scratch::new();
    let source = r#"
        fn count(end: usize) -> usize {
            $i: usize = 0;
            $n: usize = 0;
            * i < end { ? i % 7 == 0 { n += 1; } i += 1; }
            n
        }
        print(count(4194310)); print(count(4194310)); print(count(4194310));
    "#;
    fs::write(dir.0.join("repeat.vita"), source).unwrap();
    let ir = success(
        Command::new(env!("CARGO_BIN_EXE_vitac"))
            .current_dir(&dir.0)
            .args(["emit-llvm", "repeat.vita", FLAG])
            .output()
            .unwrap(),
    );
    fs::write(dir.0.join("repeat.ll"), ir).unwrap();
    // Fast first observation reduces the second dispatch to two chunks. A
    // slow second observation restores the original eight on the third call.
    let clock = r#"
        #include <time.h>
        int __wrap_clock_gettime(clockid_t id, struct timespec *out) {
            static int calls;
            static const long marks[] = {1, 10001, 10002, 9010002, 9010003, 9020003};
            if (calls >= 6) abort();
            out->tv_sec = 1; out->tv_nsec = marks[calls++]; return 0;
        }
    "#;
    fs::write(dir.0.join("probe.c"), format!("{THREAD_PROBE}\n{clock}")).unwrap();
    success(Command::new("clang").current_dir(&dir.0)
        .args(["-O2","repeat.ll","probe.c","-Wl,--wrap=clock_gettime,--wrap=sched_getaffinity,--wrap=pthread_create,--wrap=pthread_join","-pthread","-lm","-o","repeat"])
        .output().unwrap());
    let result = Command::new(dir.0.join("repeat")).output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stdout, b"599188\n599188\n599188\n");
    let dispatches = "dispatch\n".repeat(7)
        + &"joined\n".repeat(7)
        + "dispatch\njoined\n"
        + &"dispatch\n".repeat(7)
        + &"joined\n".repeat(7);
    assert_eq!(String::from_utf8(result.stderr).unwrap(), dispatches);
}

#[test]
fn disjoint_dense_output_replays_partial_launches_without_staging() {
    let dir = Scratch::new();
    let source = format!(
        r#"
        #stdlib::process;
        fn main() {{
            $out = [{}0];
            $end = usize::parse(process::arg(1)).unwrap();
            $i: usize = 1;
            print(17);
            * i < end {{ out[i] = 7; i += 1; }}
            print(out[0]); print(out[8192]); print(out[20479]); print(out[24575]);
        }}
        "#,
        "0,".repeat(24575),
    );
    fs::write(dir.0.join("direct.vita"), source).unwrap();
    let vitac = |args: &[&str]| {
        success(
            Command::new(env!("CARGO_BIN_EXE_vitac"))
                .current_dir(&dir.0)
                .args(args)
                .output()
                .unwrap(),
        )
    };
    let ir = String::from_utf8(vitac(&["emit-llvm", "direct.vita", FLAG])).unwrap();
    assert!(ir.contains("; direct dense output/v1"));
    assert!(!ir.contains("; commit independent-effects/v1"));
    assert!(ir.contains("icmp ule i64") && ir.contains(", 24576"));
    fs::write(dir.0.join("direct.ll"), ir).unwrap();
    fs::write(dir.0.join("probe.c"), THREAD_PROBE).unwrap();
    for level in ["-O0", "-O2"] {
        vitac(&[level, "direct.vita", "-o", "serial"]);
        success(
            Command::new("clang")
                .current_dir(&dir.0)
                .args([
                    level,
                    "direct.ll",
                    "probe.c",
                    "-Wl,--wrap=sched_getaffinity,--wrap=pthread_create,--wrap=pthread_join",
                    "-pthread",
                    "-lm",
                    "-o",
                    "direct",
                ])
                .output()
                .unwrap(),
        );
        for (end, policy, dispatch, joins) in [
            ("20481", None, 4, 4),
            ("20481", Some("DENY_FOURTH"), 4, 3),
            ("20481", Some("ONE_CPU"), 0, 0),
            ("24577", None, 0, 0),
        ] {
            let expected = Command::new(dir.0.join("serial"))
                .arg(end)
                .output()
                .unwrap();
            let mut run = Command::new(dir.0.join("direct"));
            run.arg(end)
                .env_remove("ONE_CPU")
                .env_remove("DENY_FOURTH")
                .env_remove("DENY_SPAWN")
                .env_remove("THREE_CPUS");
            if let Some(policy) = policy {
                run.env(policy, "1");
            }
            let actual = run.output().unwrap();
            assert_eq!(actual.status, expected.status);
            assert_eq!(actual.stdout, expected.stdout);
            let mut trace = b"dispatch\n".repeat(dispatch);
            trace.extend(b"joined\n".repeat(joins));
            trace.extend(expected.stderr);
            assert_eq!(actual.stderr, trace, "{level} {end} {policy:?}");
        }
    }
    assert_eq!(
        vitac(&["run", "direct.vita", "--fuel", "1000000", "--", "20481"]),
        b"17\n0\n7\n7\n0\n"
    );
}
