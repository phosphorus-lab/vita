use std::process::Command;

#[test]
fn source_file_compiles_with_named_or_inferred_output() {
    let dir = std::env::temp_dir().join(format!("vitac-cli-build-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let sources = dir.join("src");
    std::fs::create_dir(&sources).unwrap();
    std::fs::write(sources.join("sample.vita"), "6 * 7").unwrap();
    for (args, output) in [
        (vec!["src/sample.vita", "-o", "named"], "named"),
        (vec!["src/sample.vita"], "sample"),
        (vec!["-O0", "-o", "before", "src/sample.vita"], "before"),
    ] {
        let build = Command::new(env!("CARGO_BIN_EXE_vitac"))
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let run = Command::new(dir.join(output)).output().unwrap();
        assert!(run.status.success());
        assert_eq!(run.stdout, b"42\n");
    }
    for (flag, artifact) in [("-c", "sample.o"), ("-S", "sample.s")] {
        assert!(
            Command::new(env!("CARGO_BIN_EXE_vitac"))
                .args([flag, "src/sample.vita"])
                .current_dir(&dir)
                .status()
                .unwrap()
                .success()
        );
        assert!(
            Command::new("clang")
                .args([artifact, "-o", "linked"])
                .current_dir(&dir)
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(
            Command::new(dir.join("linked")).output().unwrap().stdout,
            b"42\n"
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}
