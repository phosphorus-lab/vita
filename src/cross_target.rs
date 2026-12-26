//! The current managed representation is word-sized and little-endian. These
//! targets have that layout, but the platform ABI and hosted libraries differ.
//! Only modules whose external dependencies have a known portable ABI may be
//! retargeted; Linux-specific services retain an explicit diagnostic.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CrossTarget {
    Aarch64Linux,
    X86Windows,
    ArmWindows,
    X86Mac,
    ArmMac,
}

impl CrossTarget {
    pub(crate) fn parse(triple: &str) -> Result<Option<Self>, String> {
        Ok(Some(match triple {
            crate::llvm::TARGET => return Ok(None),
            "aarch64-unknown-linux-gnu" => Self::Aarch64Linux,
            "x86_64-pc-windows-msvc" => Self::X86Windows,
            "aarch64-pc-windows-msvc" => Self::ArmWindows,
            "x86_64-apple-darwin" => Self::X86Mac,
            "aarch64-apple-darwin" => Self::ArmMac,
            _ => return Err(format!("unsupported target `{triple}`")),
        }))
    }

    pub(crate) fn triple(self) -> &'static str {
        match self {
            Self::Aarch64Linux => "aarch64-unknown-linux-gnu",
            Self::X86Windows => "x86_64-pc-windows-msvc",
            Self::ArmWindows => "aarch64-pc-windows-msvc",
            Self::X86Mac => "x86_64-apple-darwin",
            Self::ArmMac => "aarch64-apple-darwin",
        }
    }

    pub(crate) fn windows(self) -> bool {
        matches!(self, Self::X86Windows | Self::ArmWindows)
    }

    pub(crate) fn mac(self) -> bool {
        matches!(self, Self::X86Mac | Self::ArmMac)
    }

    pub(crate) fn retarget(self, ir: &str) -> Result<String, String> {
        // The emitted module is complete: even operations reached through
        // generic specializations or imported planets declare their external
        // runtime dependencies. This allowlist is deliberately conservative.
        for line in ir.lines() {
            let line = line.trim_start();
            if line.starts_with("declare ") {
                let name = line
                    .split_once('@')
                    .and_then(|(_, rest)| rest.split_once('('))
                    .map(|(name, _)| name);
                if !name.is_some_and(portable_function) {
                    return Err(self.unsupported(name.unwrap_or("external declaration")));
                }
            } else if line.starts_with('@')
                && line.contains(" = external ")
                && line != "@stdout = external global ptr"
            {
                return Err(
                    self.unsupported(line.split_once(' ').map_or(line, |(symbol, _)| symbol))
                );
            }
            if line.contains("fp128") || line.contains("x86_fp80") || line.contains(" asm ") {
                return Err(self.unsupported("target-specific numerical or assembly operation"));
            }
        }
        let mut result = ir.replacen(
            &format!("target triple = \"{}\"", crate::llvm::TARGET),
            &format!("target triple = \"{}\"", self.triple()),
            1,
        );
        if self.mac() {
            // Darwin's libc exposes the standard output stream as __stdoutp.
            result = result
                .replace(
                    "@stdout = external global ptr",
                    "@__stdoutp = external global ptr",
                )
                .replace("load ptr, ptr @stdout", "load ptr, ptr @__stdoutp");
        } else if self.windows() {
            // UCRT uses an accessor for FILE streams and a 32-bit write ABI.
            result = result
                .replace(
                    "@stdout = external global ptr",
                    "declare ptr @__acrt_iob_func(i32)",
                )
                .replace("load ptr, ptr @stdout", "call ptr @__acrt_iob_func(i32 1)")
                .replace("declare i64 @write(i32, ptr, i64)", WINDOWS_WRITE);
        }
        Ok(result)
    }

    fn unsupported(self, operation: &str) -> String {
        format!(
            "portable target `{}` does not support `{operation}` yet",
            self.triple()
        )
    }
}

fn portable_function(name: &str) -> bool {
    matches!(
        name,
        "printf"
            | "puts"
            | "putchar"
            | "fflush"
            | "fwrite"
            | "write"
            | "exit"
            | "malloc"
            | "calloc"
            | "realloc"
            | "free"
            | "memcpy"
            | "memset"
            | "memcmp"
            | "snprintf"
            | "strtof"
            | "strtod"
    ) || matches!(
        name.strip_suffix('f').unwrap_or(name),
        "exp"
            | "log"
            | "log2"
            | "log10"
            | "sin"
            | "cos"
            | "tan"
            | "asin"
            | "acos"
            | "atan"
            | "sinh"
            | "cosh"
            | "tanh"
            | "floor"
            | "ceil"
            | "round"
            | "trunc"
            | "pow"
            | "atan2"
            | "hypot"
    ) || [
        "llvm.memcpy.",
        "llvm.memmove.",
        "llvm.memset.",
        "llvm.ctlz.",
        "llvm.cttz.",
        "llvm.sadd.with.overflow.",
        "llvm.uadd.with.overflow.",
        "llvm.ssub.with.overflow.",
        "llvm.usub.with.overflow.",
        "llvm.smul.with.overflow.",
        "llvm.umul.with.overflow.",
        "llvm.sqrt.",
        "llvm.fabs.",
        "llvm.lifetime.",
        "llvm.stacksave.",
        "llvm.stackrestore.",
        "llvm.assume",
        "llvm.ctpop.",
        "llvm.umin.",
        "llvm.umax.",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
}

const WINDOWS_WRITE: &str = r#"declare i32 @_write(i32, ptr, i32)
define internal i64 @write(i32 %fd, ptr %data, i64 %length) {
entry:
  ; _write may return a short write. The caller handles the same contract as write.
  %large = icmp ugt i64 %length, 2147483647
  %bounded = select i1 %large, i64 2147483647, i64 %length
  %count = trunc i64 %bounded to i32
  %written = call i32 @_write(i32 %fd, ptr %data, i32 %count)
  %result = sext i32 %written to i64
  ret i64 %result
}"#;
