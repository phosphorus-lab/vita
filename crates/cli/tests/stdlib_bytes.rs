use std::process::{Command, Output};

#[path = "../../../tests/redesign_support/mod.rs"]
mod redesign_support;
use redesign_support::Scratch;

fn output(result: Output) -> Vec<u8> {
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

fn assert_modes(source: &str, expected: &str) {
    let scratch = Scratch::new();
    std::fs::write(scratch.0.join("test.vita"), source).unwrap();
    let vitac = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_vitac"))
            .args(args)
            .current_dir(&scratch.0)
            .output()
            .unwrap()
    };
    assert_eq!(output(vitac(&["run", "test.vita"])), expected.as_bytes());
    output(vitac(&["emit-llvm", "test.vita", "-o", "test.ll"]));
    let ir = std::fs::read_to_string(scratch.0.join("test.ll")).unwrap();
    assert!(!ir.contains("@__vita_std_"), "codecs linked a host binding");
    output(
        Command::new("opt")
            .args(["-passes=verify", "-disable-output", "test.ll"])
            .current_dir(&scratch.0)
            .output()
            .unwrap(),
    );
    for mode in ["-O0", "-O2"] {
        output(vitac(&[mode, "test.vita", "-o", "test-program"]));
        assert_eq!(
            output(
                Command::new(scratch.0.join("test-program"))
                    .output()
                    .unwrap()
            ),
            expected.as_bytes()
        );
    }
}

#[test]
fn byte_buffers_check_ranges_and_round_trip_endian_values() {
    assert_modes(
        r#"
        #stdlib::bytes;
        $zero = bytes::new(12);
        print(bytes::len(zero));
        print(bytes::to_hex(zero));
        $buffer = bytes::write_u64_le(zero, 1, 18364758544493064720) => {
            Result::Ok(value) => value,
            Result::Err(_) => zero,
        };
        buffer = bytes::write_u16_be(buffer, 9, 43981) => {
            Result::Ok(value) => value,
            Result::Err(_) => zero,
        };
        print(bytes::to_hex(buffer));
        print(bytes::to_hex(zero));
        bytes::read_u64_le(buffer, 1) => {
            Result::Ok(value) => print(value),
            Result::Err(_) => print("error"),
        };
        bytes::read_u64_be(buffer, 1) => {
            Result::Ok(value) => print(value),
            Result::Err(_) => print("error"),
        };
        bytes::read_u32_le(buffer, 1) => {
            Result::Ok(value) => print(value),
            Result::Err(_) => print("error"),
        };
        bytes::read_u8(buffer, 9) => {
            Result::Ok(value) => print(value),
            Result::Err(_) => print("error"),
        };
        bytes::slice(buffer, 9, 11) => {
            Result::Ok(value) => print(bytes::to_hex(value)),
            Result::Err(_) => print("error"),
        };
        bytes::read_u16_be(buffer, 18446744073709551615) => {
            Result::Ok(_) => print("error"),
            Result::Err(reason) => print(reason),
        };
        bytes::write_u8(buffer, 0, 256) => {
            Result::Ok(_) => print("error"),
            Result::Err(reason) => print(reason),
        };
        bytes::write_u32_be(buffer, 10, 10) => {
            Result::Ok(_) => print("error"),
            Result::Err(reason) => print(reason),
        };
        print(bytes::to_hex(bytes::concat(bytes::empty(), buffer)));
        $hex = bytes::to_hex(buffer);
        &hex = "not hex";
        print(bytes::to_hex(buffer));
        print(bytes::len(bytes::new(0)));
        bytes::from_byte(255) => {
            Result::Ok(value) => print(bytes::to_hex(value)),
            Result::Err(_) => print("error"),
        };
        bytes::write_u64_be(buffer, 4, 18446744073709551615) => {
            Result::Ok(value) => {
                bytes::read_u64_be(value, 4) => {
                    Result::Ok(number) => print(number),
                    Result::Err(_) => print("error"),
                };
            },
            Result::Err(_) => print("error"),
        };
        "#,
        "12\n000000000000000000000000\n001032547698badcfeabcd00\n000000000000000000000000\n18364758544493064720\n1167088121787636990\n1985229328\n171\nabcd\nbyte range out of bounds\nvalue does not fit in byte width\nbyte range out of bounds\n001032547698badcfeabcd00\n001032547698badcfeabcd00\n0\nff\n18446744073709551615\n",
    );
}

#[test]
fn codecs_enforce_utf8_hex_and_base64_grammar() {
    assert_modes(
        r#"
        #stdlib::{bytes, encoding};
        $encoded = encoding::utf8_encode("é\0世🦀");
        print(encoding::hex_encode(encoded));
        encoding::utf8_decode(encoded) => {
            Result::Ok(text) => print(text == "é\0世🦀"),
            Result::Err(_) => print(false),
        };
        $binary = encoding::hex_decode("00fF804142") => {
            Result::Ok(value) => value,
            Result::Err(_) => bytes::empty(),
        };
        print(encoding::hex_encode(binary));
        print(encoding::base64_encode(binary));
        print(encoding::base64_encode(bytes::empty()) == "");
        * input: ["", "Zg==", "Zm8=", "Zm9v", "AP+AQUI="] {
            encoding::base64_decode(input) => {
                Result::Ok(value) => print(bytes::to_hex(value)),
                Result::Err(_) => print("error"),
            };
        }
        * input: ["Zg", "Zh==", "Zm9=", "=m9v", "Zg==AAAA", "Zg=\n", "AA-_", "Zgé="] {
            encoding::base64_decode(input) => {
                Result::Ok(_) => print("error"),
                Result::Err(reason) => print(reason),
            };
        }
        * input: ["f", "0g", "é", "  ", "00\0f", "aa🚀"] {
            encoding::hex_decode(input) => {
                Result::Ok(_) => print("error"),
                Result::Err(reason) => print(reason),
            };
        }
        * input: ["80", "c080", "eda080", "f4908080", "f09f", "ff"] {
            $raw = encoding::hex_decode(input) => {
                Result::Ok(value) => value,
                Result::Err(_) => bytes::empty(),
            };
            encoding::utf8_decode(raw) => {
                Result::Ok(_) => print("error"),
                Result::Err(reason) => print(reason),
            };
        }
        "#,
        concat!(
            "c3a900e4b896f09fa680\ntrue\n00ff804142\nAP+AQUI=\ntrue\n\n66\n666f\n666f6f\n00ff804142\n",
            "invalid base64\ninvalid base64\ninvalid base64\ninvalid base64\n",
            "invalid base64\ninvalid base64\ninvalid base64\ninvalid base64\n",
            "invalid hex\ninvalid hex\ninvalid hex\ninvalid hex\ninvalid hex\ninvalid hex\n",
            "invalid UTF-8\ninvalid UTF-8\ninvalid UTF-8\ninvalid UTF-8\ninvalid UTF-8\ninvalid UTF-8\n",
        ),
    );
}

#[test]
fn base64_validates_padding_across_group_boundaries() {
    let source = r#"
        #stdlib::{bytes, encoding};
        $buf = bytes::from_hex("HEXff") => {
            Result::Ok(value) => value, Result::Err(_) => bytes::empty()
        };
        print(encoding::base64_encode(buf) == "B64/w==");
        * input: ["B64/w==", "B64/x==", "Zg==B64", "!m9vB64"] {
            encoding::base64_decode(input) => {
                Result::Ok(value) => print(bytes::to_hex(value) == "HEXff"),
                Result::Err(reason) => print(reason),
            };
        }
    "#
    .replace("HEX", &"666f6f".repeat(40))
    .replace("B64", &"Zm9v".repeat(40));
    assert_modes(
        &source,
        "true\ntrue\ninvalid base64\ninvalid base64\ninvalid base64\n",
    );
}

#[test]
fn utf8_sequences_cross_balanced_decode_boundaries() {
    let source = r#"
        #stdlib::{bytes, encoding};
        $text = "____ABCDEFGHIJK🦀0123456789α🌍\0";
        $encoded = encoding::utf8_encode(text);
        encoding::utf8_decode(encoded) => {
            Result::Ok(decoded) => print(decoded == text),
            Result::Err(reason) => print(reason),
        };
        * hex: ["PREFIXf0808080TAIL", "PREFIXf48fbfbfTAIL", "PREFIXe08080TAIL"] {
            $raw = encoding::hex_decode(hex) => {
                Result::Ok(value) => value, Result::Err(_) => bytes::empty(),
            };
            encoding::utf8_decode(raw) => {
                Result::Ok(decoded) => print(decoded == "EXPECTED"),
                Result::Err(reason) => print(reason),
            };
        }
    "#
    .replace("PREFIX", &"61".repeat(22))
    .replace("TAIL", &"62".repeat(22))
    .replace(
        "EXPECTED",
        &format!("{}{}{}", "a".repeat(22), '\u{10ffff}', "b".repeat(22)),
    );
    assert_modes(&source, "true\ninvalid UTF-8\ntrue\ninvalid UTF-8\n");
}

#[test]
fn hex_normalization_abi_is_private_to_the_runtime() {
    let result = vita::redesign::check("#runtime::bytes_abi; bytes_abi::normalize(\"ff\");");
    assert!(result.unwrap_err().to_string().contains("private runtime"));
}

#[test]
fn hex_normalization_works_without_cli_host_services() {
    let program = vita::redesign::check(
        r#"
        #stdlib::bytes;
        bytes::from_hex("FFaBcD") => {
            Result::Ok(data) => bytes::to_hex(data) == "ffabcd",
            Result::Err(_) => false,
        }
        "#,
    )
    .unwrap();
    assert_eq!(
        vita::interpreter::run(&program, 1000).unwrap(),
        vita::interpreter::Value::Boolean(true)
    );
}

#[test]
fn public_writes_reuse_unique_backing_and_copy_shared_backing() {
    let scratch = Scratch::new();
    std::fs::write(
        scratch.0.join("test.vita"),
        r#"
        #stdlib::bytes;
        fn first(data) -> u64 {
            bytes::read_u8(data, 0) => {
                Result::Ok(number) => number,
                Result::Err(_) => 999,
            }
        }
        bytes::write_u8(bytes::new(100003), 0, 41) => {
            Result::Ok(data) => print(first(data)),
            Result::Err(_) => print(999),
        };
        $named = bytes::new(100019);
        bytes::write_u8(named, 0, 42) => {
            Result::Ok(data) => print(first(data)),
            Result::Err(_) => print(999),
        };
        $shared = bytes::new(100043);
        $alias = shared;
        bytes::write_u8(shared, 0, 43) => {
            Result::Ok(data) => print(first(data)),
            Result::Err(_) => print(999),
        };
        print(first(alias));
        $receiver = bytes::Buffer::new(100049);
        receiver.write_u8(0, 44) => {
            Result::Ok(data) => print(first(data)),
            Result::Err(_) => print(999),
        };
        print(first(receiver));
        $growing = bytes::Buffer::with_capacity(100057);
        * i: [1u64, 2u64, 3u64] { growing.push(i).unwrap(); }
        print(growing.to_hex());
        $builder = bytes::Buffer::with_capacity(100069);
        builder.push(17).unwrap();
        $snapshot = builder.freeze().slice(0, 1).unwrap();
        builder.push(18).unwrap();
        builder.push(19).unwrap();
        print(snapshot.to_hex());
        print(builder.to_hex());
        "#,
    )
    .unwrap();
    let vitac = |args: &[&str]| {
        output(
            Command::new(env!("CARGO_BIN_EXE_vitac"))
                .args(args)
                .current_dir(&scratch.0)
                .output()
                .unwrap(),
        )
    };
    let expected = b"41\n42\n43\n0\n44\n0\n010203\n11\n111213\n";
    assert_eq!(vitac(&["run", "test.vita"]), expected);
    vitac(&["emit-llvm", "test.vita", "-o", "test.ll"]);
    let llvm = scratch.0.join("test.ll");
    let ir = std::fs::read_to_string(&llvm).unwrap();
    let copy = "define internal void @__vita_raw_copy_bytes(i64 %to, i64 %from, i64 %size) {\n";
    assert!(ir.contains(copy));
    std::fs::write(
        &llvm,
        ir.replace(
            copy,
            &format!("declare void @count_copy(i64)\n{copy}  call void @count_copy(i64 %size)\n"),
        ),
    )
    .unwrap();
    let counter = scratch.0.join("count.c");
    std::fs::write(
        &counter,
        r#"
        #include <assert.h>
        #include <stddef.h>
        static const size_t payloads[] = {100003, 100019, 100043, 100049, 100057, 100069};
        static unsigned allocations[6], copies[6];
        void *__real_malloc(size_t);
        void *__wrap_malloc(size_t n) {
            for (size_t i = 0; i < 6; ++i)
                if (n == payloads[i] + 8) ++allocations[i];
            return __real_malloc(n);
        }
        void count_copy(size_t n) {
            for (size_t i = 0; i < 6; ++i)
                if (n == payloads[i]) ++copies[i];
        }
        __attribute__((destructor)) static void verify(void) {
            assert(allocations[0] == 1 && copies[0] == 0);
            assert(allocations[1] == 1 && copies[1] == 0);
            assert(allocations[2] == 2 && copies[2] == 1);
            assert(allocations[3] == 2 && copies[3] == 1);
            assert(allocations[4] == 1 && copies[4] == 0);
            assert(allocations[5] == 2 && copies[5] == 1);
        }
        "#,
    )
    .unwrap();
    for level in ["-O0", "-O2"] {
        let binary = scratch.0.join("test-program");
        output(
            Command::new("clang")
                .arg(level)
                .arg(&llvm)
                .arg(&counter)
                .args(["-Wl,--wrap=malloc", "-o"])
                .arg(&binary)
                .output()
                .unwrap(),
        );
        assert_eq!(output(Command::new(binary).output().unwrap()), expected);
    }
}

#[test]
fn exported_buffer_methods_share_the_codec_and_copy_on_write_behavior() {
    assert_modes(
        r#"
        #stdlib::{bytes, encoding};
        $original: bytes::Buffer = bytes::Buffer::from_utf8("one");
        $copy = original;
        $modified = copy.write_u8(0, 79) => {
            Result::Ok(data) => data,
            Result::Err(_) => copy,
        };
        print(original.to_hex());
        print(modified.to_hex());
        print(encoding::base64_encode(modified));
        modified.slice(1, modified.len()) => {
            Result::Ok(data) => data.to_utf8() => {
                Result::Ok(text) => print(text),
                Result::Err(reason) => print(reason),
            },
            Result::Err(reason) => print(reason),
        };
        "#,
        "6f6e65\n4f6e65\nT25l\nne\n",
    );
}

#[test]
fn public_byte_views_buffers_and_cursors() {
    assert_modes(
        include_str!("../../../planets/bytes/tests/views.vita"),
        "true\n",
    );
    assert_modes(
        include_str!("../../../planets/bytes/tests/buffer.vita"),
        "true\n",
    );
    assert_modes(
        include_str!("../../../planets/bytes/tests/cursor.vita"),
        "true\ntrue\ntrue\n",
    );
}

#[test]
fn packed_receiver_is_captured_before_evaluating_arguments() {
    assert_modes(
        r#"
        #stdlib::bytes;
        $b = bytes::Buffer::from_utf8("a");
        b.push({ b = bytes::Buffer::from_utf8("b"); 99u64 }).unwrap();
        print(b.to_utf8().unwrap());
        b.push({ b = bytes::Buffer::from_utf8("d"); 300u64 });
        print(b.to_utf8().unwrap());
    "#,
        "ac\nd\n",
    );
}
