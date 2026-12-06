use std::fs;
use std::process::{Command, Output};

#[path = "../../../tests/redesign_support/mod.rs"]
mod redesign_support;
use redesign_support::Scratch;

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn ordinary_dense_loops_fuse_and_vectorize_with_checked_fallbacks() {
    let dir = Scratch::new();
    let vitac = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_vitac"))
            .current_dir(&dir.0)
            .args(args)
            .output()
            .unwrap()
    };
    let input = "7,".repeat(256);
    let zero = "0,".repeat(256);
    fs::write(
        dir.0.join("loops.vita"),
        format!(
            r#"
#stdlib::{{io, process}};
fn main() {{
    $src = [{input}];
    $middle = [{zero}];
    $out = [{zero}];
    $i = usize::parse(process::arg(1)).unwrap();
    $j = usize::parse(process::arg(2)).unwrap();
    $end = usize::parse(process::arg(3)).unwrap();
    * i < end {{
        middle[i] = src[i] + 1;
        i += 1;
    }}
    * j < end {{
        out[j] = middle[j] & 15;
        j += 1;
    }}
    io::writeln(i);
    io::writeln(j);
    io::writeln(out[17]);
}}
"#
        ),
    )
    .unwrap();
    let llvm = success(vitac(&["emit-llvm", "loops.vita"]));
    assert!(llvm.contains("dense-loop fusion/v1"));
    fs::write(dir.0.join("loops.ll"), llvm).unwrap();
    let optimized = success(
        Command::new("opt")
            .current_dir(&dir.0)
            .args(["-passes=default<O2>", "-S", "loops.ll"])
            .output()
            .unwrap(),
    );
    assert!(
        optimized.split("\n\n").any(|block| {
            block.starts_with("vector.body")
                && block.contains("store <")
                && block.contains("= and <")
                && block
                    .lines()
                    .any(|line| line.contains("= add") && line.contains(" x i32>"))
        }),
        "expected one vector loop with the producer's add and consumer's mask"
    );
    for level in ["-O0", "-O2"] {
        success(vitac(&["loops.vita", level, "-o", "native"]));
        for args in [
            ["0", "0", "256"],
            ["1", "3", "21"],
            ["260", "260", "256"],
            ["0", "0", "257"],
        ] {
            let expected = vitac(&["run", "loops.vita", "--", args[0], args[1], args[2]]);
            let observed = Command::new(dir.0.join("native"))
                .args(args)
                .output()
                .unwrap();
            assert_eq!(observed.status.code(), expected.status.code(), "{args:?}");
            assert_eq!(observed.stdout, expected.stdout, "{args:?}");
            if !expected.status.success() {
                assert!(
                    String::from_utf8_lossy(&observed.stderr).contains("bounds"),
                    "{observed:?}"
                );
            }
        }
    }
}

#[test]
fn induction_reset_can_fuse_but_cross_iteration_accesses_keep_order() {
    let dir = Scratch::new();
    let vitac = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_vitac"))
            .current_dir(&dir.0)
            .args(args)
            .output()
            .unwrap()
    };
    let zero = "0,".repeat(64);
    let source = format!(
        r#"
#stdlib::io;
fn main() {{
    $a = [{zero}];
    $b = [{zero}];
    $i: usize = 0;
    * i < a.len() {{
        a[i] = 10;
        i += 1;
    }}
    i = 0;
    * i < b.len() {{
        b[i] = a[i] + 1;
        i += 1;
    }}
    io::writeln(b[9]);
}}
"#
    );
    fs::write(dir.0.join("loops.vita"), &source).unwrap();
    let llvm = success(vitac(&["emit-llvm", "loops.vita"]));
    assert!(llvm.contains("dense-loop fusion/v1"));
    let checked = success(vitac(&["emit-llvm", "loops.vita", "--no-proofs"]));
    assert!(!checked.contains("dense-loop "));

    // Reading an element at a different index would see a different value if the first
    // loop had only completed part of its range.
    let offset = source.replace("a[i] + 1", "a[63 - i] + 1");
    fs::write(dir.0.join("loops.vita"), offset).unwrap();
    let llvm = success(vitac(&["emit-llvm", "loops.vita"]));
    assert!(!llvm.contains("dense-loop fusion/v1"));
    assert!(llvm.contains("dense-loop vectorize/v1"));

    // The first iteration must report overflow. The following loop would
    // fail its bounds check at the end of its range.
    let failing = source
        .replace(
            &format!("$a = [{zero}];"),
            &format!("$a = [2147483647,{zero}];"),
        )
        .replace("a[i] = 10", "a[i] += 1")
        .replace("i < b.len()", "i < a.len()");
    fs::write(dir.0.join("loops.vita"), failing).unwrap();
    let llvm = success(vitac(&["emit-llvm", "loops.vita"]));
    assert!(!llvm.contains("dense-loop fusion/v1"));
    let expected = vitac(&["run", "loops.vita"]);
    assert!(!expected.status.success());
    assert!(String::from_utf8_lossy(&expected.stderr).contains("overflow"));
    for level in ["-O0", "-O2"] {
        success(vitac(&["loops.vita", level, "-o", "native"]));
        let observed = Command::new(dir.0.join("native")).output().unwrap();
        assert_eq!(observed.status.code(), expected.status.code());
        assert!(String::from_utf8_lossy(&observed.stderr).contains("overflow"));
    }
}

#[test]
fn float_pointwise_operations_vectorize_with_ieee_semantics() {
    let dir = Scratch::new();
    let vitac = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_vitac"))
            .current_dir(&dir.0)
            .args(args)
            .output()
            .unwrap()
    };
    for width in ["f32", "f64"] {
        let input = format!(
            "-0.0{width},0.0{width},0.0{width},{}",
            format!("3.0{width},").repeat(125)
        );
        let zero = format!("0.0{width},").repeat(128);
        let source = format!(
            r#"
#stdlib::{{io, process}};
fn main() {{
    $src = [{input}];
    $middle = [{zero}];
    $out = [{zero}];
    src[2] = 0.0{width} / 0.0{width};
    $end = usize::parse(process::arg(1)).unwrap();
    $i: usize = 0;
    * i < end {{
        middle[i] = src[i] * 2.0{width};
        i += 1;
    }}
    i = 0;
    * i < end {{
        out[i] = 1.0{width} / middle[i];
        i += 1;
    }}
    io::writeln(middle[0]);
    io::writeln(out[0] < 0.0{width} && !out[0].is_finite());
    io::writeln(out[1] > 0.0{width} && !out[1].is_finite());
    io::writeln(out[2].is_nan());
    io::writeln(out[3] == 1.0{width} / 6.0{width});
    $zeros: usize = 0;
    i = 0;
    * i < end {{
        ? middle[i] == 0.0{width} {{ zeros += 1; }}
        i += 1;
    }}
    io::writeln(zeros);
}}
"#
        );
        fs::write(dir.0.join("float.vita"), source).unwrap();
        let llvm = success(vitac(&["emit-llvm", "float.vita"]));
        assert!(llvm.contains("dense-loop fusion/v1"), "{width}");
        let threaded = success(vitac(&[
            "emit-llvm",
            "float.vita",
            "--experimental-auto-parallel",
        ]));
        assert!(!threaded.contains("; auto-parallel "));
        let baseline = success(vitac(&["emit-llvm", "float.vita", "--no-proofs"]));
        assert!(!baseline.contains("alloca [128 x i"));
        fs::write(dir.0.join("float.ll"), llvm).unwrap();
        let optimized = success(
            Command::new("opt")
                .current_dir(&dir.0)
                .args(["-passes=default<O2>", "-S", "float.ll"])
                .output()
                .unwrap(),
        );
        assert!(
            optimized.split("\n\n").any(|block| {
                block.starts_with("vector.body")
                    && block.contains("= fmul <")
                    && block.contains("= fdiv <")
                    && block.contains("store <")
            }),
            "expected fused SIMD floating arithmetic without fast-math flags for {width}"
        );
        let expected = success(vitac(&["run", "float.vita", "--", "128"]));
        assert!(expected.starts_with("-0."));
        assert!(expected.ends_with("true\ntrue\ntrue\ntrue\n2\n"));
        for level in ["-O0", "-O2"] {
            success(vitac(&["float.vita", level, "-o", "native"]));
            let observed = success(
                Command::new(dir.0.join("native"))
                    .arg("128")
                    .output()
                    .unwrap(),
            );
            assert_eq!(observed, expected, "{width} {level}");
        }
    }
}
