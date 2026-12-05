#[path = "fixtures/checked_ir.rs"]
mod checked_ir;

use checked_ir::{
    BoundsCase, I32, USIZE, binary, freestanding_scalars, integer, program_with_return,
    scale_program, successor_program, sum_program, training_program,
};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use vita::interpreter::{self, RuntimeError};
use vita::ir::{Binary, Type};
use vita::profile::Profile;
use vita::specialize::{self, Certificate};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "vita-milestones-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn outcome(program: &vita::Program) -> String {
    let (result, printed) = interpreter::execute(program, 1_000_000);
    match result {
        Ok(value) => format!("{printed}ok {value}"),
        Err(error @ RuntimeError::Failure { .. }) => format!("{printed}fail {error}"),
        Err(error) => panic!("limit: {error}"),
    }
}

fn profiled(program: vita::Program) -> (vita::Program, Profile) {
    let (_, _, trace) = interpreter::observe(&program, 1_000_000);
    let profile = Profile::from_trace(&program, &trace);
    (program, profile)
}

#[test]
fn analysis_runtime_does_not_change_behavior() {
    for program in [
        training_program(),
        sum_program(&[1, 2, 3], BoundsCase::Canonical),
        sum_program(&[1], BoundsCase::ArbitraryEnd),
    ] {
        let (observed, printed, _) = interpreter::observe(&program, 1_000_000);
        let (baseline, expected) = interpreter::execute(&program, 1_000_000);
        assert_eq!(printed, expected);
        assert_eq!(format!("{observed:?}"), format!("{baseline:?}"));
    }
}

#[test]
fn guarded_specialization_preserves_both_paths_and_failures() {
    let (training, profile) = profiled(training_program());
    let candidates = specialize::propose(&training, &profile);
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].value, 1);
    assert_eq!(candidates[0].observed_percent, 95);
    let (specialized, accepted) = specialize::apply(&training, &candidates);
    assert_eq!(accepted, candidates);
    assert_eq!(specialized.functions.len(), training.functions.len() + 1);
    assert_eq!(outcome(&specialized), outcome(&training));

    // The learned constant is used only on the guarded path. Exercise success
    // and overflow on both paths with inputs the profiler did not see.
    let (training, profile) = profiled(scale_program(10, [2; 10]));
    for (data, factor, expected) in [
        (3, 2, "ok 6"),
        (3, 3, "ok 9"),
        (100, 2, "fail"),
        (100, 3, "fail"),
        (-128, -1, "fail"),
    ] {
        let baseline = scale_program(data, [factor]);
        let fingerprinted = profile.render().replace(
            &format!("{:016x}", vita::profile::fingerprint(&training)),
            &format!("{:016x}", vita::profile::fingerprint(&baseline)),
        );
        let profile = Profile::parse(&fingerprinted, &baseline).unwrap();
        let (specialized, accepted) =
            specialize::apply(&baseline, &specialize::propose(&baseline, &profile));
        assert_eq!(accepted.len(), 1, "data={data}, factor={factor}");
        assert!(outcome(&baseline).starts_with(expected));
        assert_native_matches(&baseline, &specialized);
        let (proven, _) = vita::prove::optimize(&specialized);
        assert_eq!(outcome(&proven), outcome(&baseline));
    }
}

#[test]
fn profiles_round_trip_and_bad_profiles_are_rejected() {
    let (program, profile) = profiled(training_program());
    let text = profile.render();
    assert_eq!(Profile::parse(&text, &program).unwrap(), profile);
    assert!(text.contains("observed-value 0 1 1 19"));

    let other = scale_program(11, [1; 20]);
    let stale = text.clone();
    let bad = [
        ("", "unsupported profile format"),
        ("vita-profile 2\n", "unsupported profile format"),
        ("vita-profile 1\nfingerprint zz\n", "fingerprint"),
        (
            &text.replace("observed-value 0 1 1", "observed-value 9 1 1"),
            "unknown profile site",
        ),
        (
            &text.replace("observed-value 0 1 1", "observed-value 0 0 1"),
            "non-scalar",
        ),
        (&format!("{text}garbage\n"), "malformed"),
        (&text.replace("19\n", "-19\n"), "malformed"),
    ];
    for (input, message) in bad {
        let error = Profile::parse(input, &program).unwrap_err();
        assert!(error.contains(message), "{message:?} vs {error:?}");
    }
    assert!(
        Profile::parse(&stale, &other)
            .unwrap_err()
            .contains("stale")
    );
    assert!(Profile::parse(&"x".repeat(2 << 20), &program).is_err());
}

#[test]
fn forged_specialization_certificates_are_rejected() {
    let (program, profile) = profiled(training_program());
    let genuine = specialize::propose(&program, &profile).remove(0);
    let (specialized, _) = specialize::apply(&program, std::slice::from_ref(&genuine));
    let fast_index = program.functions.len();
    let original = &program.functions[genuine.function];
    let guarded = &specialized.functions[genuine.function];
    let fast = &specialized.functions[fast_index];
    assert!(specialize::verify(
        original, guarded, fast, fast_index, &genuine
    ));

    let forged = [
        Certificate {
            value: 2,
            ..genuine.clone()
        },
        Certificate {
            parameter: 0,
            ..genuine.clone()
        },
        Certificate {
            parameter: 9,
            ..genuine.clone()
        },
    ];
    for certificate in &forged {
        assert!(
            !specialize::verify(original, guarded, fast, fast_index, certificate),
            "forged {certificate}"
        );
    }
    // Tampered replacement IR: fast path from another function, wrong call target.
    assert!(!specialize::verify(
        original,
        guarded,
        &program.functions[1],
        fast_index,
        &genuine
    ));
    assert!(!specialize::verify(
        original,
        guarded,
        fast,
        fast_index + 1,
        &genuine
    ));
    assert!(!specialize::verify(
        original, original, fast, fast_index, &genuine
    ));
    // Out-of-range values and the entry function never apply.
    let huge = Certificate {
        function: 0,
        parameter: 1,
        value: 300,
        observed_percent: 100,
    };
    assert!(specialize::apply(&program, &[huge]).1.is_empty());
    let entry = Certificate {
        function: 0,
        parameter: 1,
        value: 1,
        observed_percent: 100,
    };
    let mut scale_as_entry = program;
    scale_as_entry.entry = 0;
    assert!(specialize::apply(&scale_as_entry, &[entry]).1.is_empty());
}

#[test]
fn freestanding_objects_match_the_interpreter() {
    let directory = Scratch::new();
    let host = directory.0.join("host.c");
    std::fs::write(
        &host,
        "#include <unistd.h>\n#include <stdlib.h>\n#include <stdio.h>\nVITA_RESULT vita_main(void);\nvoid vita_platform_write(const char *p, long n) { write(1, p, n); }\nvoid vita_platform_fail(const char *p, long n) { write(2, p, n); exit(70); }\nint main(void) { long long r = vita_main(); printf(\"%lld\\n\", r); return 0; }\n",
    )
    .unwrap();
    let cases = [
        ("scalar formatting", freestanding_scalars()),
        (
            "loop and borrowed array",
            sum_program(&[1, 2, 3], BoundsCase::Canonical),
        ),
        (
            "bounds failure",
            sum_program(&[1], BoundsCase::ArbitraryEnd),
        ),
        (
            "overflow failure",
            sum_program(&[i128::from(i32::MAX), 1], BoundsCase::Canonical),
        ),
    ];
    for (case, program) in cases {
        let result_type = if program.functions[program.entry].result == Type::Scalar(I32) {
            "-DVITA_RESULT=int"
        } else {
            "-DVITA_RESULT=long long"
        };
        let llvm = vita::llvm::emit_for(&program, true);
        for forbidden in ["printf", "@puts", "@exit", "@write("] {
            assert!(!llvm.contains(forbidden), "{forbidden} in freestanding IR");
        }
        let (result, printed) = interpreter::execute(&program, 100_000);
        let (status, stdout, stderr) = match result {
            Ok(value) => (0, format!("{printed}{value}\n"), String::new()),
            Err(error @ RuntimeError::Failure { .. }) => (70, printed, format!("{error}\n")),
            Err(error) => panic!("{error}"),
        };
        for optimization in ["-O0", "-O2"] {
            let object = directory.0.join("program.o");
            let mut clang = Command::new("clang")
                .args([
                    "-target",
                    vita::llvm::FREESTANDING_TARGET,
                    "-x",
                    "ir",
                    "-",
                    optimization,
                ])
                .args(["-c", "-ffreestanding", "-fno-builtin", "-fPIC", "-o"])
                .arg(&object)
                .stdin(Stdio::piped())
                .spawn()
                .expect("freestanding tests require clang");
            clang
                .stdin
                .take()
                .unwrap()
                .write_all(llvm.as_bytes())
                .unwrap();
            assert!(clang.wait().unwrap().success(), "{llvm}");
            let symbols = Command::new("nm").arg("-u").arg(&object).output().unwrap();
            let undefined = String::from_utf8_lossy(&symbols.stdout).to_string();
            for line in undefined.lines() {
                assert!(line.contains("vita_platform_"), "unexpected import {line}");
            }
            let executable = directory.0.join("program");
            let linked = Command::new("clang")
                .arg(&host)
                .arg(result_type)
                .arg(&object)
                .arg("-o")
                .arg(&executable)
                .status()
                .unwrap();
            assert!(linked.success());
            let actual = Command::new(&executable).output().unwrap();
            assert_eq!(actual.status.code(), Some(status), "{optimization}: {case}");
            assert_eq!(
                String::from_utf8_lossy(&actual.stdout),
                stdout,
                "{optimization}: {case}"
            );
            assert_eq!(
                String::from_utf8_lossy(&actual.stderr),
                stderr,
                "{optimization}: {case}"
            );
        }
    }
}

#[test]
fn loop_successor_certificates_are_replayed_and_forgeries_rejected() {
    use vita::successor;
    let program = successor_program();
    let function = program.functions.len() - 1;
    let proposed = successor::propose(function, &program.functions[function]);
    assert_eq!(proposed.len(), 1, "only `i + 1` qualifies");
    let genuine = proposed[0].clone();
    assert!(successor::verify(&program.functions[function], &genuine));
    let (optimized, accepted) = successor::optimize(&program);
    assert_eq!(accepted, proposed);
    assert_eq!(outcome(&optimized), outcome(&program));
    assert!(format!("{optimized:?}").contains("IncrementProven"));

    let total_sites = 8;
    for site in 0..total_sites {
        for index in 0..program.functions[function].locals.len() + 1 {
            let forged = successor::Certificate {
                function,
                site,
                index,
            };
            if forged != genuine {
                assert!(
                    !successor::verify(&program.functions[function], &forged),
                    "{forged}"
                );
            }
        }
    }

    let outside = program_with_return(
        binary(
            Binary::Add,
            integer(USIZE, i128::from(u64::MAX)),
            integer(USIZE, 1),
        ),
        USIZE,
    );
    assert!(successor::propose(0, &outside.functions[0]).is_empty());
    assert!(!successor::verify(
        &outside.functions[0],
        &successor::Certificate {
            function: 0,
            site: 0,
            index: 0
        }
    ));
    let (kept, none) = successor::optimize(&outside);
    assert!(none.is_empty());
    assert!(outcome(&kept).starts_with("fail"));
    assert_native_matches(&program, &optimized);
    assert_native_matches(&outside, &kept);
}
#[test]
fn loop_bounds_proofs_are_replayed_and_narrow() {
    let program = sum_program(&[1, 2, 3], BoundsCase::Canonical);
    let (optimized, certificates) = vita::prove::optimize(&program);
    let baseline = vita::llvm::emit(&program);
    assert_eq!(baseline, vita::llvm::emit(&program));
    assert!(!baseline.contains("llvm.assume"));
    assert_eq!(certificates.len(), 1);
    let llvm = vita::llvm::emit(&optimized);
    assert!(llvm.contains("getelementptr inbounds"));
    assert!(
        llvm.contains("llvm.sadd.with.overflow.i32"),
        "overflow check must remain"
    );
    assert!(!vita::llvm::emit(&program).contains("inbounds"));

    for case in [
        BoundsCase::NonzeroStart,
        BoundsCase::OtherRoot,
        BoundsCase::OffsetIndex,
        BoundsCase::ArbitraryEnd,
        BoundsCase::While,
    ] {
        let rejected = sum_program(&[1, 2, 3], case);
        assert!(vita::prove::optimize(&rejected).1.is_empty(), "{case:?}");
    }

    let function = &program.functions[0];
    let genuine = certificates[0].clone();
    assert!(vita::prove::verify(function, &genuine));
    for forged in [
        vita::prove::Certificate {
            site: 7,
            ..genuine.clone()
        },
        vita::prove::Certificate {
            index: 1,
            ..genuine.clone()
        },
        vita::prove::Certificate {
            root: 1,
            ..genuine.clone()
        },
        vita::prove::Certificate {
            root: 99,
            ..genuine.clone()
        },
    ] {
        assert!(!vita::prove::verify(function, &forged), "forged {forged}");
    }

    for (data, case) in [
        (&[1, 2, 3][..], BoundsCase::Canonical),
        (&[][..], BoundsCase::Canonical),
        (&[i128::from(i32::MAX), 1][..], BoundsCase::Canonical),
        (&[1][..], BoundsCase::ArbitraryEnd),
    ] {
        let baseline = sum_program(data, case);
        let (rewritten, _) = vita::prove::optimize(&baseline);
        assert_native_matches(&baseline, &rewritten);
    }
}
#[cfg(all(
    target_arch = "x86_64",
    target_os = "linux",
    target_pointer_width = "64"
))]
fn assert_native_matches(program: &vita::Program, proven: &vita::Program) {
    let (result, printed) = interpreter::execute(program, 100_000);
    let expected = match result {
        Ok(interpreter::Value::Unit) => (0, printed, String::new()),
        Ok(value) => (0, format!("{printed}{value}\n"), String::new()),
        Err(error @ RuntimeError::Failure { .. }) => (70, printed, format!("{error}\n")),
        Err(error) => panic!("unexpected interpreter limit: {error}"),
    };
    let directory = Scratch::new();
    assert_eq!(outcome(proven), outcome(program));
    for variant in [program, proven] {
        let llvm = vita::llvm::emit(variant);
        let ir_path = directory.0.join("program.ll");
        std::fs::write(&ir_path, &llvm).unwrap();
        let verification = Command::new("opt")
            .args(["-passes=verify", "-disable-output"])
            .arg(&ir_path)
            .output()
            .expect("native conformance tests require LLVM opt");
        assert!(
            verification.status.success(),
            "{}\n{llvm}",
            String::from_utf8_lossy(&verification.stderr)
        );
        for optimization in ["-O0", "-O2"] {
            let executable = directory.0.join("program");
            let mut compiler = Command::new("clang")
                .args([
                    "-target",
                    vita::llvm::TARGET,
                    "-x",
                    "ir",
                    "-",
                    optimization,
                    "-o",
                ])
                .arg(&executable)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("native conformance tests require clang");
            compiler
                .stdin
                .take()
                .unwrap()
                .write_all(llvm.as_bytes())
                .unwrap();
            let compiled = compiler.wait_with_output().unwrap();
            assert!(
                compiled.status.success(),
                "{}\n{llvm}",
                String::from_utf8_lossy(&compiled.stderr)
            );
            let actual = Command::new(&executable).output().unwrap();
            assert_eq!(actual.status.code(), Some(expected.0), "{optimization}");
            assert_eq!(
                String::from_utf8_lossy(&actual.stdout),
                expected.1,
                "{optimization}"
            );
            assert_eq!(
                String::from_utf8_lossy(&actual.stderr),
                expected.2,
                "{optimization}"
            );
        }
    }
}

#[cfg(not(all(
    target_arch = "x86_64",
    target_os = "linux",
    target_pointer_width = "64"
)))]
fn assert_native_matches(program: &vita::Program, proven: &vita::Program) {
    assert_eq!(outcome(proven), outcome(program));
}
