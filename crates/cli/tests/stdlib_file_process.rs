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
        $command = process::Command::new("sh", ["-c", "exit 8"]);
        ? command.run() != 8 { process::exit(8); }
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

#[path = "../../../tests/redesign_support/mod.rs"]
mod redesign_support;

#[test]
fn replacement_preserves_permissions_and_discards_failed_staging_files() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let work = redesign_support::Scratch::new();
    let program = work.0.join("replace.vita");
    let invalid = work.0.join("invalid.vita");
    fs::write(
        &program,
        r#"
        #stdlib::{file, process};
        file::write("target", "updated");
        ? file::read("target") != "updated" { process::exit(2); }
        file::write("link", "unwanted");
        "#,
    )
    .unwrap();
    fs::write(&invalid, r#"#stdlib::file; print(file::read("bad-utf8"));"#).unwrap();
    fs::write(work.0.join("bad-utf8"), [0xf4, 0x90, 0x80, 0x80]).unwrap();
    symlink("target", work.0.join("link")).unwrap();

    let vitac = env!("CARGO_BIN_EXE_vitac");
    for mode in ["run", "-O0", "-O2"] {
        let target = work.0.join("target");
        fs::write(&target, "original").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
        let run = |source: &Path| {
            if mode == "run" {
                Command::new(vitac)
                    .args([mode])
                    .arg(source)
                    .current_dir(&work.0)
                    .output()
                    .unwrap()
            } else {
                let binary = work.0.join("program");
                success(
                    Command::new(vitac)
                        .arg(mode)
                        .arg(source)
                        .arg("-o")
                        .arg(&binary)
                        .output()
                        .unwrap(),
                );
                Command::new(binary).current_dir(&work.0).output().unwrap()
            }
        };

        let failure = run(&program);
        assert!(!failure.status.success(), "{mode}");
        let stderr = String::from_utf8_lossy(&failure.stderr);
        assert!(
            stderr.contains("cannot prepare replacement for 'link'"),
            "{stderr}"
        );
        assert_eq!(fs::read(&target).unwrap(), b"updated");
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o640
        );
        assert!(
            fs::symlink_metadata(work.0.join("link"))
                .unwrap()
                .is_symlink()
        );
        assert!(fs::read_dir(&work.0).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".vita-")
        }));

        let failure = run(&invalid);
        assert!(!failure.status.success(), "{mode}");
        let stderr = String::from_utf8_lossy(&failure.stderr);
        assert!(
            stderr.contains("file is not valid UTF-8 'bad-utf8'"),
            "{stderr}"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn progress_animation_preserves_partial_child_output_on_a_terminal() {
    use std::ffi::{c_int, c_void};
    use std::fs::File;
    use std::io::{ErrorKind, Read};
    use std::os::fd::FromRawFd;
    use std::ptr;

    #[repr(C)]
    struct WindowSize {
        rows: u16,
        columns: u16,
        xpixel: u16,
        ypixel: u16,
    }

    unsafe extern "C" {
        fn openpty(
            master: *mut c_int,
            slave: *mut c_int,
            name: *mut u8,
            termios: *const c_void,
            size: *const WindowSize,
        ) -> c_int;
    }

    let work = redesign_support::Scratch::new();
    let source = work.0.join("terminal.vita");
    fs::write(&source, r#"
        #stdlib::process;
        process::exit(process::run_with_progress("sh", ["-c", "sleep 0.2; printf part; sleep 0.2; echo ial; exit 7"], "Orbiting", 1, 2));
    "#).unwrap();
    let vitac = env!("CARGO_BIN_EXE_vitac");
    for mode in ["run", "-O0", "-O2"] {
        let mut command = if mode == "run" {
            let mut run = Command::new(vitac);
            run.arg("run").arg(&source);
            run
        } else {
            let binary = work.0.join("program");
            success(
                Command::new(vitac)
                    .arg(mode)
                    .arg(&source)
                    .arg("-o")
                    .arg(&binary)
                    .output()
                    .unwrap(),
            );
            Command::new(binary)
        };
        let size = WindowSize {
            rows: 24,
            columns: 80,
            xpixel: 0,
            ypixel: 0,
        };
        let (mut master, mut slave) = (-1, -1);
        // openpty initializes two independent descriptors on success.
        assert_eq!(
            unsafe { openpty(&mut master, &mut slave, ptr::null_mut(), ptr::null(), &size) },
            0
        );
        let mut master = unsafe { File::from_raw_fd(master) };
        let slave = unsafe { File::from_raw_fd(slave) };
        let mut child = command
            .env("NO_COLOR", "1")
            .env("TERM", "xterm")
            .env("LC_ALL", "C.UTF-8")
            .stdout(slave.try_clone().unwrap())
            .stderr(slave)
            .spawn()
            .unwrap();
        drop(command);
        let mut transcript = Vec::new();
        let mut chunk = [0; 4096];
        loop {
            match master.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => transcript.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                // Linux signals EOF on the PTY master with EIO.
                Err(e) if e.raw_os_error() == Some(5) => break,
                Err(e) => panic!("reading terminal: {e}"),
            }
        }
        assert_eq!(child.wait().unwrap().code(), Some(7));
        let output = String::from_utf8(transcript).unwrap();
        for expected in ["Orbiting", "🌑", "🌒", "1/2", "partial\r\n"] {
            assert!(output.contains(expected), "{mode}: {output:?}");
        }
    }
}
