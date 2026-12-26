use std::{fs, path::Path, process::Command};

#[path = "../../../tests/redesign_support/mod.rs"]
mod redesign_support;
use redesign_support::Scratch;

fn success(command: &mut Command) -> Vec<u8> {
    let result = command.output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

#[test]
fn vita_formatter_preserves_tokens_and_is_idempotent() {
    let scratch = Scratch::new();
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let formatter = workspace.join("selfhost/src/main.vita");
    let binary = scratch.0.join("vitafmt");
    let vitac = env!("CARGO_BIN_EXE_vitac");
    success(
        Command::new(vitac)
            .args(["-O2"])
            .arg(&formatter)
            .arg("-o")
            .arg(&binary),
    );

    let input = scratch.0.join("main.vita");
    let source = "#stdlib::{io,string};\nfn main(){\n$items=[1;3]; // keep comment\n  ? items[0]==1 {io::writeln(\"hello // { } ก\");}!{io::writeln(\"no\");}\n}\n";
    fs::write(&input, source).unwrap();
    let canonical = String::from_utf8(success(Command::new(&binary).arg(&input))).unwrap();
    assert!(
        canonical.contains(
            "#stdlib::{io, string};\nfn main() {\n    $items = [1; 3]; // keep comment\n"
        )
    );
    assert_eq!(
        vita_parser::lex(source).unwrap(),
        vita_parser::lex(&canonical).unwrap()
    );
    assert_eq!(
        success(
            Command::new(vitac)
                .arg("run")
                .arg(&formatter)
                .arg("--")
                .arg(&input)
        ),
        canonical.as_bytes()
    );
    assert_eq!(
        success(Command::new(vitac).arg("run").arg(&input)),
        b"hello // { } \xe0\xb8\x81\n"
    );
    assert_eq!(
        Command::new(&binary)
            .arg("--check")
            .arg(&input)
            .output()
            .unwrap()
            .status
            .code(),
        Some(1)
    );
    success(Command::new(&binary).arg("--write").arg(&input));
    assert_eq!(fs::read_to_string(&input).unwrap(), canonical);
    success(Command::new(&binary).arg("--check").arg(&input));
    assert_eq!(
        success(Command::new(&binary).arg(&input)),
        canonical.as_bytes()
    );
    assert_eq!(
        success(Command::new(vitac).arg("run").arg(&input)),
        b"hello // { } \xe0\xb8\x81\n"
    );

    // The self-hosted lexer covers the original UTF-8 bytes exactly, including comments and whitespace.
    let output =
        String::from_utf8(success(Command::new(&binary).arg("--tokens").arg(&input))).unwrap();
    let mut end = 0;
    for line in output.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        assert_eq!(fields.len(), 3);
        let start: usize = fields[1].parse().unwrap();
        assert_eq!(start, end);
        end = fields[2].parse().unwrap();
        assert!(end > start && canonical.is_char_boundary(end));
    }
    assert_eq!(end, canonical.len());

    let complex = "struct Pair<T>{left:T,right:T} fn twice(x:i32)->i32{$n=x*-2; ? n<0{return -n;}!{return n+1;}} fn main(){print(twice(5));}";
    fs::write(&input, complex).unwrap();
    let structured = String::from_utf8(success(Command::new(&binary).arg(&input))).unwrap();
    assert!(structured.contains("struct Pair<T> {\n    left: T,\n    right: T\n}"));
    assert!(structured.contains("x * -2"));
    assert!(structured.contains("n < 0"));
    assert_eq!(
        vita_parser::lex(complex).unwrap(),
        vita_parser::lex(&structured).unwrap()
    );
    fs::write(&input, &structured).unwrap();
    assert_eq!(
        success(Command::new(&binary).arg(&input)),
        structured.as_bytes()
    );
    let tree = String::from_utf8(success(Command::new(&binary).arg("--tree").arg(&input))).unwrap();
    assert!(tree.contains("generic-open"));
    assert!(tree.contains("record-open"));
    assert!(tree.contains("prefix"));

    let shifts = "fn main(){print(1<<2);print(12>>1);print(3^1);}";
    fs::write(&input, shifts).unwrap();
    let formatted = String::from_utf8(success(Command::new(&binary).arg(&input))).unwrap();
    assert!(formatted.contains("1 << 2"), "{formatted}");
    assert!(formatted.contains("12 >> 1"), "{formatted}");
    assert!(formatted.contains("3 ^ 1"), "{formatted}");
    fs::write(&input, &formatted).unwrap();
    assert_eq!(
        success(Command::new(vitac).arg("run").arg(&input)),
        b"4\n6\n2\n"
    );
    assert_eq!(
        success(Command::new(&binary).arg(&input)),
        formatted.as_bytes()
    );

    for bad in [
        "fn main() {",
        "fn main(){ /* unterminated",
        "$x = \"unterminated",
        "fn main() { ] }",
    ] {
        fs::write(&input, bad).unwrap();
        let result = Command::new(&binary)
            .arg("--write")
            .arg(&input)
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert_eq!(fs::read_to_string(&input).unwrap(), bad);
    }
}
