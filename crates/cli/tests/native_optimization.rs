#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::process::{Command, Output};

#[path = "../../../tests/redesign_support/mod.rs"]
mod redesign_support;
use redesign_support::Scratch;

fn success(output: Output) -> Vec<u8> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn tool(work: &Scratch, name: &str, args: &[&str]) -> Output {
    Command::new(name)
        .current_dir(&work.0)
        .args(args)
        .output()
        .unwrap()
}

fn vitac(work: &Scratch, args: &[&str]) -> Output {
    tool(work, env!("CARGO_BIN_EXE_vitac"), args)
}

fn project() -> Scratch {
    let work = Scratch::new();
    for directory in ["app", "math"] {
        fs::create_dir(work.0.join(directory)).unwrap();
    }
    fs::write(
        work.0.join("math/venus.toml"),
        "[project]\nname = \"math\"\n[lib]\n",
    )
    .unwrap();
    fs::write(
        work.0.join("math/lib.vita"),
        "@fn double(n: i32) -> i32 { n + n }",
    )
    .unwrap();
    fs::write(
        work.0.join("app/venus.toml"),
        "[dependencies]\nmath = \"../math\"\n",
    )
    .unwrap();
    fs::write(
        work.0.join("app/main.vita"),
        "#math; #stdlib::io; #stdlib::process;
         $input = 21;
         ? process::arg(1) == \"overflow\" { input = 2147483647; }
         ? process::arg(1) == \"alternate\" { input = 37; }
         io::writeln(math::double(input));",
    )
    .unwrap();
    work
}

// Encoded suffix of the source name in the provenance-based Planet symbol.
const DOUBLE_NAME: &str = "2e646f75626c657c"; // .double|

fn app_inode(work: &Scratch) -> u64 {
    fs::metadata(work.0.join("app-bin")).unwrap().ino()
}

#[test]
fn lto_links_and_inlines_across_planets_without_eliding_checks() {
    let work = project();
    let expected = success(vitac(&work, &["run", "app/main.vita", "--", "normal"]));
    let baseline = vitac(&work, &["run", "app/main.vita", "--", "overflow"]);
    assert!(!baseline.status.success());

    for level in ["-O0", "-O2"] {
        for mode in [None, Some("--lto"), Some("--lto=full"), None] {
            let mut args = vec![
                level,
                "app/main.vita",
                "--incremental",
                "cache",
                "-o",
                "app-bin",
            ];
            args.extend(mode);
            success(vitac(&work, &args));
            let inode = app_inode(&work);
            success(vitac(&work, &args));
            assert_eq!(app_inode(&work), inode);
            let names = success(tool(&work, "nm", &["app-bin"]));
            let symbols = String::from_utf8(names).unwrap();
            if mode.is_none() {
                assert!(symbols.contains(DOUBLE_NAME));
            } else if mode == Some("--lto=full") && level == "-O2" {
                assert!(!symbols.contains(DOUBLE_NAME));
            }
            assert_eq!(success(tool(&work, "./app-bin", &["normal"])), expected);
            let failure = tool(&work, "./app-bin", &["overflow"]);
            assert!(!failure.status.success());
            assert_eq!(failure.stdout, baseline.stdout);
            assert!(
                String::from_utf8_lossy(&failure.stderr).contains("overflow"),
                "{}",
                String::from_utf8_lossy(&failure.stderr)
            );
        }
    }

    success(vitac(&work, &["--lto", "app/main.vita", "-o", "app-bin"]));
    assert_eq!(success(tool(&work, "./app-bin", &["normal"])), expected);
}

#[test]
fn native_pgo_uses_current_profile_contents_with_and_without_lto() {
    let work = project();
    let expected = success(vitac(&work, &["run", "app/main.vita", "--", "normal"]));
    let baseline = vitac(&work, &["run", "app/main.vita", "--", "overflow"]);
    assert!(!baseline.status.success());

    fs::write(
        work.0.join("companion.c"),
        "static volatile int seen;
         __attribute__((constructor)) static void companion_hook(void) { ++seen; }",
    )
    .unwrap();
    for (level, lto) in [("-O0", None), ("-O2", Some("--lto=thin"))] {
        let mut args = vec![
            "build",
            "app/main.vita",
            level,
            "--incremental",
            "cache",
            "--native-source",
            "companion.c",
            "-o",
            "app-bin",
        ];
        args.extend(lto);
        let mut generate = args.clone();
        generate.push("--pgo-generate=profiles");
        success(vitac(&work, &generate));
        let instrumented = app_inode(&work);
        success(vitac(&work, &generate));
        assert_eq!(app_inode(&work), instrumented);
        let default_profile = Command::new(work.0.join("app-bin"))
            .current_dir(&work.0)
            .env_remove("LLVM_PROFILE_FILE")
            .arg("normal")
            .output()
            .unwrap();
        assert_eq!(success(default_profile), expected);
        assert!(fs::read_dir(work.0.join("profiles")).unwrap().any(|entry| {
            entry
                .unwrap()
                .path()
                .extension()
                .is_some_and(|ext| ext == "profraw")
        }));

        for (input, output) in [
            ("normal", "baseline.profraw"),
            ("alternate", "other.profraw"),
        ] {
            let run = Command::new(work.0.join("app-bin"))
                .current_dir(&work.0)
                .env("LLVM_PROFILE_FILE", work.0.join(output))
                .arg(input)
                .output()
                .unwrap();
            let stdout = success(run);
            if input == "normal" {
                assert_eq!(stdout, expected);
            }
        }
        let mut use_profile = args.clone();
        use_profile.extend(["--pgo-use", "training.profdata"]);
        success(tool(
            &work,
            "llvm-profdata",
            &["merge", "baseline.profraw", "-o", "training.profdata"],
        ));
        let counts = success(tool(
            &work,
            "llvm-profdata",
            &["show", "--all-functions", "--counts", "training.profdata"],
        ));
        let counts = String::from_utf8(counts).unwrap();
        assert!(counts.contains(DOUBLE_NAME));
        assert!(counts.contains("companion_hook"));

        success(vitac(&work, &use_profile));
        let trained = app_inode(&work);
        assert_ne!(trained, instrumented);
        success(vitac(&work, &use_profile));
        assert_eq!(app_inode(&work), trained);

        let profile = work.0.join("training.profdata");
        let first = fs::read(&profile).unwrap();
        success(tool(
            &work,
            "llvm-profdata",
            &["merge", "other.profraw", "-o", "training.profdata"],
        ));
        assert_ne!(fs::read(&profile).unwrap(), first);
        success(vitac(&work, &use_profile));
        assert_ne!(app_inode(&work), trained);
        assert_eq!(success(tool(&work, "./app-bin", &["normal"])), expected);
        let failure = tool(&work, "./app-bin", &["overflow"]);
        assert!(!failure.status.success());
        assert!(
            String::from_utf8_lossy(&failure.stderr).contains("overflow"),
            "{}",
            String::from_utf8_lossy(&failure.stderr)
        );

        let untrained = app_inode(&work);
        fs::write(&profile, "corrupt profile").unwrap();
        assert!(!vitac(&work, &use_profile).status.success());
        assert_eq!(app_inode(&work), untrained);
        assert_eq!(success(tool(&work, "./app-bin", &["normal"])), expected);
        for raw in ["baseline.profraw", "other.profraw"] {
            fs::remove_file(work.0.join(raw)).unwrap();
        }
    }
}

#[test]
fn executable_optimization_flags_validate_before_building() {
    let work = project();
    for (flags, diagnostic) in [
        (&["-c", "--lto"][..], "require an executable"),
        (&["-S", "--pgo-generate"][..], "require an executable"),
        (&["--lto=unknown"][..], "expected --lto=thin or --lto=full"),
        (&["--pgo-use"][..], "missing path"),
        (
            &["--pgo-generate", "--pgo-use=profile"][..],
            "choose either",
        ),
    ] {
        let mut args = vec!["app/main.vita"];
        args.extend(flags);
        let result = vitac(&work, &args);
        assert!(!result.status.success());
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains(diagnostic), "{stderr}");
    }
}
