#[path = "../../../tests/redesign_support/mod.rs"]
mod redesign_support;

use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::process::Command;

#[test]
fn fallible_file_io_matches_across_execution_modes() {
    let work = redesign_support::Scratch::new();
    fs::write(work.0.join("bad"), b"ok\xff").unwrap();
    fs::create_dir(work.0.join("invalid-names")).unwrap();
    let invalid_name = std::ffi::OsStr::from_bytes(b"bad\xff");
    fs::write(work.0.join("invalid-names").join(invalid_name), []).unwrap();
    fs::write(
        work.0.join("file_io.vita"),
        r#"
#stdlib::{file, io};
fn main() {
    file::ensure_dir("data");
    io::writeln(file::list_dir("data").unwrap().len());
    io::writeln(file::list_dir("invalid-names") => { Ok(_) => false, Err(_) => true });
    file::try_append("data/wal", "one").unwrap();
    file::append("data/wal", "\0two");
    io::writeln(file::sync("data/wal").unwrap());
    io::writeln(file::sync_dir("data").unwrap());
    io::writeln(file::list_dir("data").unwrap()[0]);
    $input = file::open("data/wal", "read").unwrap();
    io::writeln(input.read(3).unwrap().to_utf8().unwrap());
    io::writeln(input.seek(4).unwrap());
    io::writeln(input.read_to_end().unwrap().to_utf8().unwrap());
    io::writeln(input.read(1).unwrap().len());
    io::writeln(input.close().unwrap());
    $output = file::open("data/wal", "append").unwrap();
    output.seek(0).unwrap();
    output.write("!").unwrap();
    io::writeln(output.sync().unwrap());
    io::writeln(input.close() => { Ok(_) => false, Err(_) => true });
    io::writeln(input.read(1) => { Ok(_) => false, Err(_) => true });
    output.close().unwrap();
    io::writeln(file::read_bytes("data/wal").unwrap().to_hex());
    io::writeln(file::open("data/wal", "create") => { Ok(_) => false, Err(_) => true });
    $created = file::open("data/new", "create").unwrap();
    created.write("long").unwrap();
    created.close().unwrap();
    $rewritten = file::open("data/new", "write").unwrap();
    rewritten.write("x").unwrap();
    rewritten.close().unwrap();
    io::writeln(file::try_read("data/new").unwrap());
    io::writeln(file::open("data/wal", "bad") => { Ok(_) => false, Err(_) => true });
    io::writeln(file::sync("data") => { Ok(_) => false, Err(_) => true });
    io::writeln(file::try_read("bad") => { Ok(_) => false, Err(_) => true });
    io::writeln(file::read_bytes("bad").unwrap().to_hex());
    io::writeln(file::try_read("missing") => { Ok(_) => false, Err(_) => true });
    io::writeln(file::sync_dir("bad") => { Ok(_) => false, Err(_) => true });
    io::writeln(file::list_dir("bad") => { Ok(_) => false, Err(_) => true });
    io::writeln(file::try_append("a\0b", "x") => { Ok(_) => false, Err(_) => true });
}
"#,
    )
    .unwrap();

    for mode in ["run", "-O0", "-O2"] {
        let source = "file_io.vita";
        let mut vitac = Command::new(env!("CARGO_BIN_EXE_vitac"));
        vitac.current_dir(&work.0);
        let run = if mode == "run" {
            vitac.args([mode, source]).output().unwrap()
        } else {
            let build = vitac
                .args([mode, source, "-o", "program"])
                .output()
                .unwrap();
            assert!(
                build.status.success(),
                "{mode}: {}",
                String::from_utf8_lossy(&build.stderr)
            );
            Command::new(work.0.join("program"))
                .current_dir(&work.0)
                .output()
                .unwrap()
        };
        assert!(
            run.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(
            String::from_utf8(run.stdout).unwrap(),
            "0\ntrue\ntrue\ntrue\nwal\none\n4\ntwo\n0\ntrue\ntrue\ntrue\ntrue\n6f6e650074776f21\ntrue\nx\ntrue\ntrue\ntrue\n6f6bff\ntrue\ntrue\ntrue\ntrue\n",
            "{mode}"
        );
        fs::remove_dir_all(work.0.join("data")).unwrap();
    }
}

#[test]
fn raw_binary_reads_preserve_payload_aliases_and_error_replies() {
    let work = redesign_support::Scratch::new();
    let bytes = (0u8..=255).cycle().take(8193).collect::<Vec<_>>();
    fs::write(work.0.join("raw"), bytes).unwrap();
    fs::write(work.0.join("empty"), []).unwrap();
    let source = work.0.join("raw_reads.vita");
    fs::write(
        &source,
        r#"
#stdlib::file;
fn main() {
    $all = file::read_bytes("raw").unwrap();
    $saved = all;
    print(all.len());
    print(all.get(255).unwrap());
    print(all.get(8192).unwrap());
    all.set(0, 255).unwrap();
    print(saved.get(0).unwrap());
    print(all.get(0).unwrap());
    $handle = file::open("raw", "read").unwrap();
    $first = handle.read(4097).unwrap();
    $rest = handle.read_to_end().unwrap();
    print(first.len());
    print(rest.len());
    print(first.get(4096).unwrap());
    print(rest.get(0).unwrap());
    print(handle.read(0).unwrap().len());
    print(handle.read(1).unwrap().len());
    handle.close().unwrap();
    print(handle.read(1) => { Ok(_) => "unexpected", Err(e) => e });
    print(file::read_bytes("missing") => { Ok(_) => "unexpected", Err(e) => e });
    print(file::read_bytes("empty").unwrap().len());
}
"#,
    )
    .unwrap();
    let compiler = env!("CARGO_BIN_EXE_vitac");
    let expected = "8193\n255\n0\n0\n255\n4097\n4096\n0\n1\n0\n0\nfile I/O failed (errno 9)\nfile I/O failed (errno 2)\n0\n";
    for mode in ["run", "-O0", "-O2"] {
        let mut command = Command::new(compiler);
        command
            .current_dir(&work.0)
            .args([mode, source.to_str().unwrap()]);
        let run = if mode == "run" {
            command.output().unwrap()
        } else {
            let binary = work.0.join("raw-program");
            let build = command.arg("-o").arg(&binary).output().unwrap();
            assert!(
                build.status.success(),
                "{}",
                String::from_utf8_lossy(&build.stderr)
            );
            Command::new(binary).current_dir(&work.0).output().unwrap()
        };
        assert!(
            run.status.success(),
            "{mode}: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8(run.stdout).unwrap(), expected, "{mode}");
    }
    let ir = Command::new(compiler)
        .arg("emit-llvm")
        .arg(source)
        .output()
        .unwrap();
    assert!(
        ir.status.success(),
        "{}",
        String::from_utf8_lossy(&ir.stderr)
    );
    let body = String::from_utf8(ir.stdout).unwrap();
    assert!(body.contains("call i1 @__vita_host_take_binary"));
    assert!(body.contains("@__vita_std_file_read_bytes_raw"));
    assert!(body.contains("@__vita_std_file_handle_read_raw"));
}
