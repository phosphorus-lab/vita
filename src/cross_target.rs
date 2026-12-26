//! The current managed representation is word-sized and little-endian. These
//! targets have that layout, but the platform ABI and hosted libraries differ.
//! Only modules whose external dependencies have a known portable ABI may be
//! retargeted; unsupported services retain an explicit diagnostic.

use std::collections::{HashMap, HashSet};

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
        // Imported planets contribute their public API even if the entry
        // only calls one function. Keep the complete reachable closure
        // before validating dependencies, at every optimization level.
        let ir = reachable_module(ir);
        for line in ir.lines() {
            let line = line.trim_start();
            if line.starts_with("declare ") {
                let name = line
                    .split_once('@')
                    .and_then(|(_, rest)| rest.split_once('('))
                    .map(|(name, _)| name);
                if !name.is_some_and(|name| self.supports_function(name)) {
                    return Err(self.unsupported(name.unwrap_or("external declaration")));
                }
            } else if self.windows()
                && line.starts_with("define ")
                && ir_symbol(line) == Some("__vita_std_arg")
            {
                return Err(self.unsupported("UTF-16 process arguments"));
            } else if line.starts_with('@')
                && line.contains(" = external ")
                && ![
                    "@stdout = external global ptr",
                    "@stdin = external global ptr",
                    "@stderr = external global ptr",
                ]
                .contains(&line)
            {
                return Err(
                    self.unsupported(line.split_once(' ').map_or(line, |(symbol, _)| symbol))
                );
            }
            if !line.starts_with('@')
                && !line.starts_with(';')
                && ((self != Self::Aarch64Linux && line.contains("fp128"))
                    || line.contains("x86_fp80")
                    || line.contains(" asm "))
            {
                return Err(self.unsupported("target-specific numerical or assembly operation"));
            }
        }
        let mut result = ir.replacen(
            &format!("target triple = \"{}\"", crate::llvm::TARGET),
            &format!("target triple = \"{}\"", self.triple()),
            1,
        );
        if self.mac() {
            // The Darwin libc stream symbols and errno accessor differ.
            for (stream, symbol) in [
                ("stdin", "__stdinp"),
                ("stdout", "__stdoutp"),
                ("stderr", "__stderrp"),
            ] {
                result = result
                    .replace(
                        &format!("@{stream} = external global ptr"),
                        &format!("@{symbol} = external global ptr"),
                    )
                    .replace(
                        &format!("load ptr, ptr @{stream}"),
                        &format!("load ptr, ptr @{symbol}"),
                    );
            }
            result = result.replace("@__errno_location()", "@__error()");
            result = mac_file_abi(result, self == Self::X86Mac);
            if result.contains("define internal i64 @__vita_raw_executable_path()") {
                result = replace_function(result, "__vita_raw_executable_path", MAC_EXECUTABLE);
                ensure_declaration(&mut result, "declare i32 @_NSGetExecutablePath(ptr, ptr)");
                ensure_declaration(&mut result, "declare ptr @__error()");
                ensure_declaration(&mut result, "declare ptr @malloc(i64)");
                ensure_declaration(&mut result, "declare void @free(ptr)");
            }
            if result.contains("declare i32 @clock_gettime(i32, ptr)") {
                result = result
                    .replace(
                        "call i32 @clock_gettime(",
                        "call i32 @__vita_clock_gettime(",
                    )
                    .replace("declare i32 @clock_gettime(i32, ptr)", MAC_CLOCK_TIME);
            }
            if result.contains("declare i32 @clock_nanosleep(i32, i32, ptr, ptr)") {
                result = result.replace(
                    "declare i32 @clock_nanosleep(i32, i32, ptr, ptr)",
                    MAC_SLEEP,
                );
                if !result.contains("declare ptr @__error()") {
                    result.push_str("\ndeclare ptr @__error()\n");
                }
            }
            if result.contains("declare i64 @getrandom(ptr, i64, i32)") {
                result = result.replace("declare i64 @getrandom(ptr, i64, i32)", MAC_ENTROPY);
            }
        } else if self.windows() {
            // UCRT uses an accessor for FILE streams and a 32-bit write ABI.
            let mut streams = result.contains("declare i32 @printf(ptr, ...)");
            let mut varargs = false;
            if result.contains("declare i32 @printf(ptr, ...)") {
                result = result.replace("declare i32 @printf(ptr, ...)", WINDOWS_PRINTF);
                varargs = true;
            }
            if result.contains("declare i32 @snprintf(ptr, i64, ptr, ...)") {
                result = result.replace(
                    "declare i32 @snprintf(ptr, i64, ptr, ...)",
                    WINDOWS_SNPRINTF,
                );
                varargs = true;
            }
            if varargs {
                result.push_str(
                    "\ndeclare void @llvm.va_start(ptr)\ndeclare void @llvm.va_end(ptr)\n",
                );
            }
            result = result.replace(
                "@.vita.host_number_format = private constant [4 x i8] c\"%ld\\00\"",
                "@.vita.host_number_format = private constant [5 x i8] c\"%lld\\00\"",
            );
            for (stream, index) in [("stdin", 0), ("stdout", 1), ("stderr", 2)] {
                let declaration = format!("@{stream} = external global ptr");
                if result.contains(&declaration) {
                    streams = true;
                    result = result
                        .replace(&declaration, "")
                        .replace(
                            &format!("load ptr, ptr @{stream}, align 8"),
                            &format!("call ptr @__acrt_iob_func(i32 {index})"),
                        )
                        .replace(
                            &format!("load ptr, ptr @{stream}"),
                            &format!("call ptr @__acrt_iob_func(i32 {index})"),
                        );
                }
            }
            if streams {
                result.push_str("\ndeclare ptr @__acrt_iob_func(i32)\n");
            }
            result = result.replace("declare i64 @write(i32, ptr, i64)", WINDOWS_WRITE);
            if result.contains("declare i64 @getline(ptr, ptr, ptr)") {
                result = result.replace("declare i64 @getline(ptr, ptr, ptr)", WINDOWS_GETLINE);
                if !result.contains("declare ptr @realloc(ptr, i64)") {
                    result.push_str("\ndeclare ptr @realloc(ptr, i64)\n");
                }
            }
            // Prevent the CRT's text mode from translating UTF-8 stream
            // bytes or treating a literal Ctrl-Z as end-of-file.
            result = result.replace("define i32 @main() {\nentry:\n", "define i32 @main() {\nentry:\n  call void @__vita_binary_streams()\n")
                .replace("define i32 @main(i32 %argc, ptr %argv) {\nentry:\n", "define i32 @main(i32 %argc, ptr %argv) {\nentry:\n  call void @__vita_binary_streams()\n");
            result.push_str(WINDOWS_STREAM_MODE);
        } else {
            // Verify these LP64 glibc ABI sizes/offsets using the target
            // headers: struct stat 128, st_mode 16, attr 64, mutex 48.
            result = result
                .replace("%stat = alloca [144 x i8]", "%stat = alloca [128 x i8]")
                .replace(
                    "%metadata = alloca [144 x i8]",
                    "%metadata = alloca [128 x i8]",
                )
                .replace(
                    "%mode_address = getelementptr i8, ptr %stat, i64 24",
                    "%mode_address = getelementptr i8, ptr %stat, i64 16",
                )
                .replace(
                    "%address = getelementptr i8, ptr %metadata, i64 24",
                    "%address = getelementptr i8, ptr %metadata, i64 16",
                )
                .replace("%attr = alloca [56 x i8]", "%attr = alloca [64 x i8]")
                .replace(
                    "@__vita_file_mutex = internal global [5 x i64]",
                    "@__vita_file_mutex = internal global [6 x i64]",
                );
            // The runtime uses x86 Linux open flag values. AArch64's
            // O_DIRECTORY and O_NOFOLLOW occupy bits 14 and 15.
            result = result.replace(
                "%value = call i32 (ptr, i32, ...) @open(ptr %b0, i32 %a1, i32 %a2)",
                ARM64_OPEN,
            );
        }
        let result = reachable_module(&result);
        if self.mac()
            && (result.contains("call i32 @pthread_mutex_lock(")
                || result.contains("call i32 @pthread_mutex_unlock("))
        {
            return Err(self.unsupported("pthread synchronization outside the file registry"));
        }
        Ok(result)
    }

    fn supports_function(self, name: &str) -> bool {
        if portable_function(name) {
            return true;
        }
        if name == "getline" {
            return true;
        }
        if self == Self::Aarch64Linux {
            return matches!(
                name,
                "strtof128"
                    | "strfromf128"
                    | "sqrtf128"
                    | "clock_gettime"
                    | "clock_nanosleep"
                    | "getrandom"
                    | "pthread_self"
                    | "pthread_getattr_np"
                    | "pthread_attr_getstack"
                    | "pthread_attr_destroy"
                    | "pthread_mutex_lock"
                    | "pthread_mutex_unlock"
                    | "__errno_location"
                    | "close"
                    | "lstat"
                    | "stat"
                    | "fstat"
                    | "fchmod"
                    | "chmod"
                    | "unlink"
                    | "rename"
                    | "renameat2"
                    | "strlen"
                    | "getcwd"
                    | "realpath"
                    | "mkdir"
                    | "open"
                    | "read"
                    | "mkdtemp"
                    | "rmdir"
                    | "flock"
                    | "getenv"
                    | "setenv"
                    | "unsetenv"
                    | "access"
                    | "dprintf"
                    | "strerror"
                    | "fsync"
                    | "lseek"
                    | "opendir"
                    | "readdir"
                    | "closedir"
                    | "sysconf"
            );
        }
        if self.mac() {
            return matches!(
                name,
                "clock_gettime"
                    | "clock_nanosleep"
                    | "getrandom"
                    | "__errno_location"
                    | "strlen"
                    | "getcwd"
                    | "realpath"
                    | "getenv"
                    | "setenv"
                    | "unsetenv"
                    | "strerror"
                    | "dprintf"
                    | "mkdtemp"
                    | "chmod"
                    | "rmdir"
                    | "unlink"
                    | "close"
                    | "stat"
                    | "lstat"
                    | "fstat"
                    | "open"
                    | "read"
                    | "rename"
                    | "renameat2"
                    | "fchmod"
                    | "mkdir"
                    | "flock"
                    | "fsync"
                    | "lseek"
                    | "access"
                    | "opendir"
                    | "readdir"
                    | "closedir"
                    | "pthread_mutex_lock"
                    | "pthread_mutex_unlock"
            );
        }
        // Windows path/argument/environment APIs need a UTF-16 bridge.
        // Permit only the byte-oriented stdlib and process stderr/exit.
        matches!(name, "strlen")
    }

    fn unsupported(self, operation: &str) -> String {
        format!(
            "portable target `{}` does not support `{operation}` yet",
            self.triple()
        )
    }
}

// The compiler emits unquoted symbols and complete top-level function
// definitions. A declaration is retained exactly when a reachable function
// or global references it. Other top-level records (target, metadata, etc.)
// are preserved verbatim. No LLVM optimization or target ABI is needed.
fn reachable_module(ir: &str) -> String {
    struct Fragment<'a> {
        symbol: Option<&'a str>,
        root: bool,
        text: &'a str,
    }

    let mut fragments = Vec::new();
    let mut rest = ir;
    while !rest.is_empty() {
        let line = rest.split_once('\n').map_or(rest, |(line, _)| line);
        let length = if line.starts_with("define ") {
            rest.find("\n}\n").expect("complete emitted function") + 3
        } else {
            (line.len() + 1).min(rest.len())
        };
        let text = &rest[..length];
        let symbol =
            if line.starts_with("define ") || line.starts_with("declare ") || line.starts_with('@')
            {
                ir_symbol(line)
            } else {
                None
            };
        let root = if line.starts_with("define ") {
            !line.starts_with("define internal ") && !line.starts_with("define private ")
        } else if line.starts_with('@') {
            !line.contains(" = internal ")
                && !line.contains(" = private ")
                && !line.contains(" = external ")
        } else {
            symbol.is_none()
        };
        fragments.push(Fragment { symbol, root, text });
        rest = &rest[length..];
    }

    let by_symbol: HashMap<_, _> = fragments
        .iter()
        .filter_map(|fragment| fragment.symbol.map(|symbol| (symbol, fragment)))
        .collect();
    let mut required = HashSet::new();
    let mut pending: Vec<_> = fragments
        .iter()
        .filter(|fragment| fragment.root)
        .flat_map(|fragment| ir_symbols(fragment.text))
        .collect();
    while let Some(symbol) = pending.pop() {
        if required.insert(symbol)
            && let Some(fragment) = by_symbol.get(symbol)
        {
            pending.extend(ir_symbols(fragment.text));
        }
    }
    fragments
        .into_iter()
        .filter(|fragment| {
            fragment.root
                || fragment
                    .symbol
                    .is_some_and(|symbol| required.contains(symbol))
        })
        .map(|fragment| fragment.text)
        .collect()
}

fn ir_symbol(text: &str) -> Option<&str> {
    ir_symbols(text).next()
}

fn ir_symbols(text: &str) -> impl Iterator<Item = &str> {
    let mut offset = 0;
    std::iter::from_fn(move || {
        let bytes = text.as_bytes();
        while offset < bytes.len() {
            match bytes[offset] {
                b'"' => {
                    offset += 1;
                    while offset < bytes.len() && bytes[offset] != b'"' {
                        // LLVM's escaped strings use a backslash and hex bytes.
                        offset += if bytes[offset] == b'\\' { 3 } else { 1 };
                    }
                    offset = (offset + 1).min(bytes.len());
                }
                b';' => {
                    while offset < bytes.len() && bytes[offset] != b'\n' {
                        offset += 1;
                    }
                }
                b'@' => {
                    offset += 1;
                    let start = offset;
                    while offset < bytes.len()
                        && (bytes[offset].is_ascii_alphanumeric()
                            || matches!(bytes[offset], b'_' | b'.' | b'-' | b'$'))
                    {
                        offset += 1;
                    }
                    if offset != start {
                        return Some(&text[start..offset]);
                    }
                }
                _ => offset += 1,
            }
        }
        None
    })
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
            | "fgetc"
            | "ungetc"
            | "ferror"
            | "feof"
            | "clearerr"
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

const ARM64_OPEN: &str = r#"%legacy.flags = and i32 %a1, 196608
  %mapped.flags = lshr i32 %legacy.flags, 2
  %other.flags = and i32 %a1, -196609
  %native.flags = or i32 %other.flags, %mapped.flags
  %value = call i32 (ptr, i32, ...) @open(ptr %b0, i32 %native.flags, i32 %a2)"#;

const MAC_CLOCK_TIME: &str = r#"declare i32 @clock_gettime(i32, ptr)
define internal i32 @__vita_clock_gettime(i32 %clock, ptr %out) {
  %monotonic = icmp eq i32 %clock, 1
  %native = select i1 %monotonic, i32 6, i32 0
  %status = call i32 @clock_gettime(i32 %native, ptr %out)
  ret i32 %status
}"#;

const MAC_SLEEP: &str = r#"declare i32 @nanosleep(ptr, ptr)
define internal i32 @clock_nanosleep(i32 %clock, i32 %flags, ptr %request, ptr %remaining) {
  %status = call i32 @nanosleep(ptr %request, ptr %remaining)
  %ok = icmp eq i32 %status, 0
  br i1 %ok, label %done, label %error
error:
  %address = call ptr @__error()
  %errno = load i32, ptr %address, align 4
  ret i32 %errno
done:
  ret i32 0
}"#;

const MAC_ENTROPY: &str = r#"declare i32 @getentropy(ptr, i64)
define internal i64 @getrandom(ptr %buffer, i64 %length, i32 %flags) {
  %large = icmp ugt i64 %length, 256
  %count = select i1 %large, i64 256, i64 %length
  %status = call i32 @getentropy(ptr %buffer, i64 %count)
  %success = icmp eq i32 %status, 0
  %result = select i1 %success, i64 %count, i64 -1
  ret i64 %result
}"#;

const WINDOWS_STREAM_MODE: &str = r#"
declare i32 @_setmode(i32, i32)
define internal void @__vita_binary_streams() {
  call i32 @_setmode(i32 0, i32 32768)
  call i32 @_setmode(i32 1, i32 32768)
  call i32 @_setmode(i32 2, i32 32768)
  ret void
}
"#;

const WINDOWS_GETLINE: &str = include_str!("cross_windows_getline.ll");

const WINDOWS_PRINTF: &str = r#"declare i32 @__stdio_common_vfprintf(i64, ptr, ptr, ptr, ptr)
define internal i32 @printf(ptr %format, ...) {
  %arguments = alloca ptr, align 8
  call void @llvm.va_start(ptr %arguments)
  %list = load ptr, ptr %arguments
  %stdout = call ptr @__acrt_iob_func(i32 1)
  %written = call i32 @__stdio_common_vfprintf(i64 0, ptr %stdout, ptr %format, ptr null, ptr %list)
  call void @llvm.va_end(ptr %arguments)
  ret i32 %written
}"#;

const WINDOWS_SNPRINTF: &str = r#"declare i32 @__stdio_common_vsprintf(i64, ptr, i64, ptr, ptr, ptr)
define internal i32 @snprintf(ptr %buffer, i64 %size, ptr %format, ...) {
  %arguments = alloca ptr, align 8
  call void @llvm.va_start(ptr %arguments)
  %list = load ptr, ptr %arguments
  ; _CRT_INTERNAL_PRINTF_STANDARD_SNPRINTF_BEHAVIOR
  %written = call i32 @__stdio_common_vsprintf(i64 2, ptr %buffer, i64 %size, ptr %format, ptr null, ptr %list)
  call void @llvm.va_end(ptr %arguments)
  ret i32 %written
}"#;

/// Replace exactly one complete generated function, keeping its symbol and ABI.
fn replace_function(mut ir: String, symbol: &str, replacement: &str) -> String {
    let start = ir
        .split_inclusive('\n')
        .scan(0, |offset, line| {
            let start = *offset;
            *offset += line.len();
            Some((start, line))
        })
        .find_map(|(start, line)| {
            (line.starts_with("define ") && ir_symbol(line) == Some(symbol)).then_some(start)
        });
    if let Some(start) = start {
        let end = start
            + ir[start..]
                .find("\n}\n")
                .expect("complete emitted function")
            + 3;
        ir.replace_range(start..end, replacement);
    }
    ir
}

fn ensure_declaration(ir: &mut String, declaration: &str) {
    if !ir
        .lines()
        .any(|line| line.starts_with("declare ") && ir_symbol(line) == ir_symbol(declaration))
    {
        ir.push('\n');
        ir.push_str(declaration);
        ir.push('\n');
    }
}

fn mac_file_abi(mut ir: String, intel: bool) -> String {
    // The inode64 format is the default ABI on both supported macOS
    // architectures. Intel uses symbol aliases; Apple Silicon uses the
    // unsuffixed names. The 144-byte stat has uint16_t st_mode at offset 4.
    if intel {
        for symbol in ["stat", "lstat", "fstat", "readdir"] {
            ir = ir.replace(&format!("@{symbol}("), &format!("@{symbol}$INODE64("));
        }
    }
    ir = ir.replace("%mode_address = getelementptr i8, ptr %stat, i64 24", "%mode_address = getelementptr i8, ptr %stat, i64 4")
        .replace("%mode = load i32, ptr %mode_address, align 4", "%mode.short = load i16, ptr %mode_address, align 2\n  %mode = zext i16 %mode.short to i32")
        .replace("%address = getelementptr i8, ptr %metadata, i64 24", "%address = getelementptr i8, ptr %metadata, i64 4")
        .replace("%mode = load i32, ptr %address, align 4", "%mode.short = load i16, ptr %address, align 2\n  %mode = zext i16 %mode.short to i32")
        .replace("%name = getelementptr i8, ptr %entry, i64 19", "%name = getelementptr i8, ptr %entry, i64 21")
        .replace("declare i32 @fchmod(i32, i32)", "declare i32 @fchmod(i32, i16 zeroext)")
        .replace("%status = call i32 @fchmod(i32 %descriptor, i32 %mode)", "%mode.short = trunc i32 %mode to i16\n  %status = call i32 @fchmod(i32 %descriptor, i16 zeroext %mode.short)")
        .replace("declare i32 @chmod(ptr, i32)", "declare i32 @chmod(ptr, i16 zeroext)")
        .replace("call i32 @chmod(ptr %path, i32 448)", "call i32 @chmod(ptr %path, i16 zeroext 448)")
        .replace("declare i32 @mkdir(ptr, i32)", "declare i32 @mkdir(ptr, i16 zeroext)")
        .replace("call i32 @mkdir(ptr %b0, i32 511)", "call i32 @mkdir(ptr %b0, i16 zeroext 511)")
        .replace("%value = call i32 (ptr, i32, ...) @open(ptr %b0, i32 %a1, i32 %a2)", MAC_OPEN)
        .replace("declare i32 @renameat2(i32, ptr, i32, ptr, i32)", "declare i32 @renamex_np(ptr, ptr, i32)")
        .replace("call i32 @renameat2(i32 -100, ptr %from, i32 -100, ptr %to, i32 1)", "call i32 @renamex_np(ptr %from, ptr %to, i32 4)");
    file_registry_abi(ir)
}

// Use a private acquire/release spin lock for the self-contained file registry.
// No Windows or Darwin pthread object layout assumptions are needed.
fn file_registry_abi(mut ir: String) -> String {
    if ir.contains("@__vita_file_mutex = internal global") {
        ir = ir.replace(
            "@__vita_file_mutex = internal global [5 x i64] zeroinitializer, align 8",
            "@__vita_file_mutex = internal global i8 0, align 1",
        );
        ir = replace_function(ir, "__vita_file_lock", FILE_SPIN_LOCK);
        ir = replace_function(ir, "__vita_file_unlock", FILE_SPIN_UNLOCK);
    }
    ir
}

const FILE_SPIN_LOCK: &str = r#"define internal void @__vita_file_lock() {
entry:
  br label %lock
lock:
  %old = atomicrmw xchg ptr @__vita_file_mutex, i8 1 acquire
  %ready = icmp eq i8 %old, 0
  br i1 %ready, label %done, label %lock
done:
  ret void
}
"#;

const FILE_SPIN_UNLOCK: &str = r#"define internal void @__vita_file_unlock() {
  store atomic i8 0, ptr @__vita_file_mutex release, align 1
  ret void
}
"#;

const MAC_OPEN: &str = r#"%access.mode = and i32 %a1, 3
  %create = and i32 %a1, 64
  %create.native = shl i32 %create, 3
  %exclusive = and i32 %a1, 128
  %exclusive.native = shl i32 %exclusive, 4
  %truncate = and i32 %a1, 512
  %truncate.native = shl i32 %truncate, 1
  %append = and i32 %a1, 1024
  %append.native = lshr i32 %append, 7
  %nonblock = and i32 %a1, 2048
  %nonblock.native = lshr i32 %nonblock, 9
  %directory = and i32 %a1, 65536
  %directory.native = shl i32 %directory, 4
  %nofollow = and i32 %a1, 131072
  %nofollow.native = lshr i32 %nofollow, 9
  %cloexec = and i32 %a1, 524288
  %cloexec.native = shl i32 %cloexec, 5
  %flags.0 = or i32 %access.mode, %create.native
  %flags.1 = or i32 %flags.0, %exclusive.native
  %flags.2 = or i32 %flags.1, %truncate.native
  %flags.3 = or i32 %flags.2, %append.native
  %flags.4 = or i32 %flags.3, %nonblock.native
  %flags.5 = or i32 %flags.4, %directory.native
  %flags.6 = or i32 %flags.5, %nofollow.native
  %native.flags = or i32 %flags.6, %cloexec.native
  %value = call i32 (ptr, i32, ...) @open(ptr %b0, i32 %native.flags, i32 %a2)"#;

const MAC_EXECUTABLE: &str = r#"define internal i64 @__vita_raw_executable_path() {
entry:
  %size = alloca i32, align 4
  store i32 0, ptr %size, align 4
  call i32 @_NSGetExecutablePath(ptr null, ptr %size)
  %required = load i32, ptr %size, align 4
  %valid = icmp ne i32 %required, 0
  br i1 %valid, label %allocate, label %error
allocate:
  %bytes = zext i32 %required to i64
  %buffer = call ptr @malloc(i64 %bytes)
  %missing = icmp eq ptr %buffer, null
  br i1 %missing, label %failed, label %path
path:
  %status = call i32 @_NSGetExecutablePath(ptr %buffer, ptr %size)
  %ok = icmp eq i32 %status, 0
  br i1 %ok, label %resolve, label %release
resolve:
  %resolved = call ptr @realpath(ptr %buffer, ptr null)
  call void @free(ptr %buffer)
  %address = ptrtoint ptr %resolved to i64
  ret i64 %address
release:
  call void @free(ptr %buffer)
  br label %error
error:
  %errno = call ptr @__error()
  store i32 63, ptr %errno, align 4
  ret i64 0
failed:
  ret i64 0
}
"#;
