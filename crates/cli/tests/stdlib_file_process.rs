use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn success(output: Output) -> Vec<u8> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn check_run(command: &mut Command, directory: &Path) {
    let output = command
        .current_dir(directory)
        .env("VITA_TEST", "ok")
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    assert_eq!(success(output), b"ok\n2\n");
    assert_eq!(
        fs::read(directory.join("final.txt")).unwrap(),
        "ไทย\0Vita".as_bytes()
    );
    assert!(!directory.join("before.txt").exists());
    assert!(!directory.join("scratch").exists());
}

#[test]
fn file_operations_and_process_arguments() {
    let work = std::env::temp_dir().join(format!("vita-file-process-{}", std::process::id()));
    fs::create_dir(&work).unwrap();
    let program = work.join("check.vita");
    fs::write(
        &program,
        r#"
        #stdlib::{file, process, io};
        file::ensure_dir("scratch");
        file::create("before.txt", "previous");
        file::write("before.txt", "ไทย\0Vita");
        file::move_file("before.txt", "final.txt");
        file::remove_dir("scratch");
        ? file::read("final.txt") != "ไทย\0Vita" { process::exit(3); }
        ? process::terminal_width(1) != 0 || process::terminal_width(2) != 0 { process::exit(5); }
        ? process::run_with_status("sh", ["-c", "exit 7"], "Building") != 7 { process::exit(6); }
        ? process::run_with_progress("sh", ["-c", "exit 9"], "Orbiting test", 1, 2) != 9 { process::exit(7); }
        $status = process::run_with_status("printf", ["%s%s\n", process::env("VITA_TEST"), ""], "Building");
        ? status != 0 { process::exit(status); }
        io::writeln(process::argc());
        ? process::arg(1) != "hello world" { process::exit(4); }
    "#,
    )
    .unwrap();
    let vitac = env!("CARGO_BIN_EXE_vitac");
    let binary = work.join("program");
    for optimization in ["-O0", "-O2"] {
        success(
            Command::new(vitac)
                .arg(optimization)
                .arg(&program)
                .arg("-o")
                .arg(&binary)
                .output()
                .unwrap(),
        );
        check_run(Command::new(&binary).arg("hello world"), &work);
    }
    check_run(
        Command::new(vitac)
            .arg("run")
            .arg(&program)
            .args(["--", "hello world"]),
        &work,
    );
    fs::remove_dir_all(&work).unwrap();
}
