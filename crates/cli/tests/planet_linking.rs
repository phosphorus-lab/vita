use std::fs;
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

#[test]
fn standalone_planet_replaces_the_dependency_object_in_a_hosted_executable() {
    let work = Scratch::new();
    for dir in ["app", "math"] {
        fs::create_dir_all(work.0.join(dir)).unwrap();
    }
    for planet in ["app", "math"] {
        fs::write(
            work.0.join(planet).join("venus.toml"),
            format!("[project]\nname = \"{planet}\"\n[lib]\n"),
        )
        .unwrap();
    }
    let math = work.0.join("math/lib.vita");
    fs::write(&math, "#stdlib::process; @fn argument(i: i32) -> str { process::arg(i) } @fn double(n: i32) -> i32 { n+n }").unwrap();
    fs::write(
        work.0.join("app/venus.toml"),
        "[dependencies]\nmath = \"../math\"",
    )
    .unwrap();
    fs::write(
        work.0.join("app/main.vita"),
        "#math; #stdlib::io; io::writeln(math::argument(1)); io::writeln(math::double(21));",
    )
    .unwrap();
    let vitac = |args: &[&str]| {
        success(
            Command::new(env!("CARGO_BIN_EXE_vitac"))
                .current_dir(&work.0)
                .args(args)
                .output()
                .unwrap(),
        )
    };
    let expected = vitac(&["run", "app/main.vita", "--", "ไทย"]);
    assert_eq!(expected, "ไทย\n42\n".as_bytes());
    for (mode, cache) in [("-O0", "debug"), ("-O2", "release")] {
        vitac(&[
            mode,
            "app/main.vita",
            "--incremental",
            cache,
            "-o",
            "app-bin",
        ]);
        for managed_library in [false, true] {
            let mut args = vec![mode, "-c", "--lib", "math/lib.vita", "-o", "math.o"];
            if managed_library {
                args.push("--no-proofs");
            }
            vitac(&args);
            let mut linker = Command::new("clang");
            linker.current_dir(&work.0).arg("math.o");
            for object in fs::read_dir(work.0.join(cache)).unwrap() {
                let object = object.unwrap().path();
                if object.extension().is_some_and(|s| s == "o")
                    && !object
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with("unit-math-")
                {
                    linker.arg(object);
                }
            }
            success(linker.args(["-lm", "-o", "relinked"]).output().unwrap());
            for exe in ["app-bin", "relinked"] {
                assert_eq!(
                    success(Command::new(work.0.join(exe)).arg("ไทย").output().unwrap()),
                    expected
                );
            }
        }
    }
}
