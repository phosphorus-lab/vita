use std::fmt::Write;
use std::fs::{self, File};
use std::process::{Command, Output};

#[path = "../../../tests/redesign_support/mod.rs"]
mod redesign_support;
use redesign_support::Scratch;

const ROUND_TRIP: &str = r#"
#stdlib::{bytes, io};

fn exercise(input: str) -> Result<str, str> {
    $original = bytes::from_hex(input) => {
        Result::Ok(value) => value,
        Result::Err(reason) => { return Result::Err(reason); },
    };
    $alias = original;
    $size = bytes::len(alias);
    ? size != 1048576 { return Result::Err("wrong input size"); }

    $changed = bytes::write_u16_be(original, 0, 65280) => {
        Result::Ok(value) => value,
        Result::Err(reason) => { return Result::Err(reason); },
    };
    $first = bytes::read_u16_be(changed, 0) => {
        Result::Ok(value) => value,
        Result::Err(reason) => { return Result::Err(reason); },
    };
    $last = bytes::read_u8(changed, size - 1) => {
        Result::Ok(value) => value,
        Result::Err(reason) => { return Result::Err(reason); },
    };
    ? first != 65280 || last != 255 { return Result::Err("write changed the wrong bytes"); }

    $empty = bytes::slice(alias, size, size) => {
        Result::Ok(value) => value,
        Result::Err(reason) => { return Result::Err(reason); },
    };
    ? bytes::len(empty) != 0 || bytes::to_hex(empty) != "" {
        return Result::Err("nonempty end slice");
    }

    $left = bytes::slice(alias, 0, size / 2) => {
        Result::Ok(value) => value,
        Result::Err(reason) => { return Result::Err(reason); },
    };
    $right = bytes::slice(alias, size / 2, size) => {
        Result::Ok(value) => value,
        Result::Err(reason) => { return Result::Err(reason); },
    };
    Result::Ok(bytes::to_hex(bytes::concat(bytes::concat(empty, left), right)))
}

io::readln() => {
    Result::Ok(input) => exercise(input) => {
        Result::Ok(hex) => print(hex),
        Result::Err(reason) => print(reason),
    },
    Result::Err(reason) => print(reason),
};
"#;

fn successful_stdout(output: Output, mode: &str) -> Vec<u8> {
    assert!(
        output.status.success(),
        "{mode}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn verify_round_trip(output: Output, expected: &[u8], mode: &str) {
    let stdout = successful_stdout(output, mode);
    let hex = stdout.strip_suffix(b"\n").expect("terminated hex output");
    assert_eq!(hex.len(), expected.len() * 2, "{mode}: wrong output length");
    for (index, (pair, &expected)) in hex.as_chunks::<2>().0.iter().zip(expected).enumerate() {
        let text = std::str::from_utf8(pair).expect("ASCII hex");
        let byte = u8::from_str_radix(text, 16).expect("valid hex pair");
        assert_eq!(byte, expected, "{mode}: byte {index}");
    }
}

#[test]
fn packed_buffers_round_trip_one_mebibyte_and_preserve_aliases() {
    let scratch = Scratch::new();
    let raw: Vec<u8> = (u8::MIN..=u8::MAX).cycle().take(1024 * 1024).collect();
    let mut hex = String::with_capacity(raw.len() * 2 + 1);
    for byte in &raw {
        write!(hex, "{byte:02x}").unwrap();
    }
    hex.push('\n');
    let input = scratch.0.join("input.hex");
    fs::write(&input, hex).unwrap();
    fs::write(scratch.0.join("round_trip.vita"), ROUND_TRIP).unwrap();

    let run = |mut command: Command| {
        command
            .current_dir(&scratch.0)
            .stdin(File::open(&input).unwrap())
            .output()
            .unwrap()
    };
    let vitac = env!("CARGO_BIN_EXE_vitac");
    let mut interpreted = Command::new(vitac);
    interpreted.args(["run", "round_trip.vita"]);
    verify_round_trip(run(interpreted), &raw, "interpreter");

    for optimization in ["-O0", "-O2"] {
        let output = Command::new(vitac)
            .current_dir(&scratch.0)
            .args([optimization, "round_trip.vita", "-o", "round_trip"])
            .output()
            .unwrap();
        successful_stdout(output, optimization);
        verify_round_trip(
            run(Command::new(scratch.0.join("round_trip"))),
            &raw,
            optimization,
        );
    }
}

#[test]
fn packed_buffer_capacity_overflow_fails_before_publishing_a_value() {
    let scratch = Scratch::new();
    fs::write(
        scratch.0.join("capacity.vita"),
        "#stdlib::bytes; print(bytes::len(bytes::new(18446744073709551615)));",
    )
    .unwrap();
    let vitac = env!("CARGO_BIN_EXE_vitac");
    let check = |output: Output, mode: &str| {
        assert_eq!(output.status.code(), Some(70), "{mode}: {output:?}");
        assert!(output.stdout.is_empty(), "{mode}: {output:?}");
        assert!(
            !output.stderr.is_empty(),
            "{mode}: missing failure diagnostic"
        );
    };
    let invoke = |args: &[&str]| {
        Command::new(vitac)
            .current_dir(&scratch.0)
            .args(args)
            .output()
            .unwrap()
    };
    check(invoke(&["run", "capacity.vita"]), "interpreter");
    for optimization in ["-O0", "-O2"] {
        successful_stdout(
            invoke(&[optimization, "capacity.vita", "-o", "capacity"]),
            optimization,
        );
        check(
            Command::new(scratch.0.join("capacity")).output().unwrap(),
            optimization,
        );
    }
}
