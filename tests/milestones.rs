use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use vita::interpreter::{self, RuntimeError};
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

fn profiled(source: &str) -> (vita::Program, Profile) {
    let program = vita::compile(source).unwrap();
    let (_, _, trace) = interpreter::observe(&program, 1_000_000);
    let profile = Profile::from_trace(&program, &trace);
    (program, profile)
}

const SCALE: &str = include_str!("fixtures/foundation/specialize.vita");

#[test]
fn analysis_runtime_does_not_change_behavior() {
    for source in [
        SCALE,
        include_str!("fixtures/foundation/sum.vita"),
        include_str!("fixtures/foundation/generic.vita"),
        "fn main() -> i32 { let data: [i32; 1] = [1]; for index in 0..2 { print(data[index]); } 0 }",
    ] {
        let program = vita::compile(source).unwrap();
        let (observed, printed, _) = interpreter::observe(&program, 1_000_000);
        let (baseline, expected) = interpreter::execute(&program, 1_000_000);
        assert_eq!(printed, expected);
        assert_eq!(format!("{observed:?}"), format!("{baseline:?}"));
    }
}

#[test]
fn profiles_round_trip_and_bad_profiles_are_rejected() {
    let (program, profile) = profiled(SCALE);
    let text = profile.render();
    assert_eq!(Profile::parse(&text, &program).unwrap(), profile);
    assert!(text.contains("observed-value 0 1 1 19"));

    let other = vita::compile(&SCALE.replace("round == 7", "round == 8")).unwrap();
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
fn guarded_specialization_preserves_both_paths_and_failures() {
    let (program, profile) = profiled(SCALE);
    let candidates = specialize::propose(&program, &profile);
    assert_eq!(candidates.len(), 1);
    let (specialized, accepted) = specialize::apply(&program, &candidates);
    assert_eq!(accepted, candidates);
    assert_eq!(specialized.functions.len(), program.functions.len() + 1);
    assert_eq!(outcome(&specialized), outcome(&program));

    // Exercise fast path, fallback path and a failure inside each, with a profile
    // learned from a different workload.
    let template = "fn scale(data: &[i8], factor: i8) -> i8 { let mut total: i8 = 0; for index in 0..data.len() { total += data[index] * factor; } total } fn main() -> i8 { let data: [i8; 2] = [DATA]; let mut sum: i8 = 0; for round in 0..10 { sum = scale(&data, FACTOR); } sum }";
    let learn = vita::compile(&template.replace("DATA", "1, 2").replace("FACTOR", "1")).unwrap();
    let (_, _, trace) = interpreter::observe(&learn, 1_000_000);
    let text = Profile::from_trace(&learn, &trace).render();
    for (data, factor) in [
        ("1, 2", "1"),
        ("1, 2", "3"),
        ("100, 100", "1"),
        ("100, 100", "3"),
        ("-128, 0", "-1"),
    ] {
        let source = template.replace("DATA", data).replace("FACTOR", factor);
        let program = vita::compile(&source).unwrap();
        let fingerprinted = text.replace(
            &format!("{:016x}", vita::profile::fingerprint(&learn)),
            &format!("{:016x}", vita::profile::fingerprint(&program)),
        );
        let profile = Profile::parse(&fingerprinted, &program).unwrap();
        let (specialized, accepted) =
            specialize::apply(&program, &specialize::propose(&program, &profile));
        assert_eq!(accepted.len(), 1, "{source}");
        assert_eq!(outcome(&specialized), outcome(&program), "{source}");
        let (proven, _) = vita::prove::optimize(&specialized);
        assert_eq!(outcome(&proven), outcome(&program), "{source}");
    }
}

#[test]
fn forged_specialization_certificates_are_rejected() {
    let (program, profile) = profiled(SCALE);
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
    let wide = vita::compile("fn f(v: u8) -> u8 { v } fn main() -> u8 { f(1) }").unwrap();
    let huge = Certificate {
        function: 0,
        parameter: 0,
        value: 300,
        observed_percent: 100,
    };
    assert!(specialize::apply(&wide, &[huge]).1.is_empty());
    let entry = Certificate {
        function: 1,
        parameter: 0,
        value: 0,
        observed_percent: 100,
    };
    assert!(specialize::apply(&wide, &[entry]).1.is_empty());
}

#[test]
fn freestanding_objects_match_the_interpreter() {
    let directory = Scratch::new();
    let host = directory.0.join("host.c");
    std::fs::write(
        &host,
        "#include <unistd.h>\n#include <stdlib.h>\n#include <stdio.h>\nlong long vita_main(void);\nvoid vita_platform_write(const char *p, long n) { write(1, p, n); }\nvoid vita_platform_fail(const char *p, long n) { write(2, p, n); exit(70); }\nint main(void) { long long r = vita_main(); printf(\"%lld\\n\", r); return 0; }\n",
    )
    .unwrap();
    let cases = [
        "fn main() -> i64 { print(-42i64); print(0u8); print(true); print(false); print(18446744073709551615u64); print(-9223372036854775808i64); 7 }",
        "fn main() -> i64 { let data: [i64; 3] = [1, 2, 3]; let mut total: i64 = 0; for index in 0..data.len() { total += data[index]; } total }",
        "fn main() -> i64 { let data: [i64; 1] = [1]; print(5i64); data[1] }",
        "fn main() -> i64 { let x: i64 = 9223372036854775807; x + 1 }",
    ];
    for source in cases {
        let program = vita::compile(source).unwrap();
        let llvm = vita::llvm::emit_for(&program, true);
        for forbidden in ["printf", "@puts", "@exit", "@write("] {
            assert!(!llvm.contains(forbidden), "{forbidden} in freestanding IR");
        }
        let (result, printed) = interpreter::execute(&program, 100_000);
        let (status, stdout) = match result {
            Ok(value) => (0, format!("{printed}{value}\n")),
            Err(RuntimeError::Failure { .. }) => (70, printed),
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
                .arg(&object)
                .arg("-o")
                .arg(&executable)
                .status()
                .unwrap();
            assert!(linked.success());
            let actual = Command::new(&executable).output().unwrap();
            assert_eq!(
                actual.status.code(),
                Some(status),
                "{optimization}: {source}"
            );
            assert_eq!(
                String::from_utf8_lossy(&actual.stdout),
                stdout,
                "{optimization}: {source}"
            );
        }
    }
}

#[test]
fn loop_successor_certificates_are_replayed_and_forgeries_rejected() {
    use vita::successor;
    let source = "fn main() -> usize { let mut total: usize = 0; let mut k: usize = 0; for i in 0..4 { total += i + 1; total += i + 2; total += k + 1; total += i - 0; } total }";
    let program = vita::compile(source).unwrap();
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

    let outside =
        vita::compile("fn main() -> usize { let i: usize = 18446744073709551615; i + 1 }").unwrap();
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
}
