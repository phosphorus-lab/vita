use crate::driver::{Lto, Optimization, Pgo};
use crate::llvm::TARGET;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Write};
use std::os::unix::fs::{FileExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

type BundledObject = (&'static str, &'static [u8], &'static [u8]);
const BUNDLED_OBJECTS: &[BundledObject] = include!(concat!(env!("OUT_DIR"), "/planet_objects.rs"));

pub(crate) fn has_bundled_objects() -> bool {
    !BUNDLED_OBJECTS.is_empty()
}

const CACHE_VERSION: &str = "vita-native-cache-v1";

pub(crate) enum BuildKind<'a> {
    Executable {
        native_source: Option<&'a Path>,
        c_library: Option<&'a Path>,
    },
    Object,
}

#[derive(Clone, Copy)]
pub(crate) struct BuildLog<'a> {
    pub label: &'a str,
    pub color: bool,
}

impl BuildLog<'_> {
    fn status(self, word: &str, style: &str, target: &str) {
        if self.color {
            let padding = 8usize.saturating_sub(word.len());
            eprintln!("{:padding$}\x1b[{style}m{word}\x1b[0m {target}", "");
        } else {
            eprintln!("{word:>8} {target}");
        }
    }
}

// Venus supplies fd 3 only for a single-target progress display. The named
// anonymous file keeps status updates separate from arbitrary child diagnostics.
struct UnitProgress {
    file: Option<File>,
    total: u32,
}

impl UnitProgress {
    fn new(log: Option<BuildLog<'_>>) -> Self {
        let fd = Path::new("/proc/self/fd/3");
        let file = log.and_then(|_| {
            (fs::read_link(fd).ok()?.as_os_str() == "/memfd:vita-build-progress-v1 (deleted)")
                .then(|| File::options().write(true).open(fd).ok())
                .flatten()
        });
        Self { file, total: 0 }
    }

    fn plan(&mut self, units: usize, native: bool, link: bool) {
        self.total = u32::try_from(units + usize::from(native) + usize::from(link)).unwrap_or(0);
    }

    fn report(&self, done: usize) {
        if let Some(file) = &self.file
            && self.total != 0
        {
            let counts = (u64::from(self.total) << 32) | done as u64;
            let _ = file.write_at(&counts.to_le_bytes(), 0);
        }
    }
}

pub(crate) fn build_artifact(
    fingerprint: &[u8],
    output: &Path,
    cache_dir: &Path,
    optimization: Optimization<'_>,
    kind: BuildKind<'_>,
    build_log: Option<BuildLog<'_>>,
    generate: impl FnOnce() -> Result<BTreeMap<String, String>, String>,
) -> Result<(), String> {
    fs::create_dir_all(cache_dir).map_err(|error| file_error(cache_dir, error))?;
    let lock_path = cache_dir.join("build.lock");
    // Targets sharing an object store must agree on one writer, including when
    // repairing a cache entry that another target is about to link.
    let _lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .and_then(|file| {
            file.lock()?;
            Ok(file)
        })
        .map_err(|error| file_error(&lock_path, error))?;

    let output_parent = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let output_parent =
        fs::canonicalize(output_parent).map_err(|error| file_error(output_parent, error))?;
    let output = output_parent.join(output.file_name().ok_or("missing executable filename")?);
    let cache_dir = fs::canonicalize(cache_dir).map_err(|error| file_error(cache_dir, error))?;
    if output.starts_with(&cache_dir) {
        return Err("executable path is inside the native object cache".into());
    }

    let (native_source, c_library) = match kind {
        BuildKind::Executable {
            native_source,
            c_library,
        } => (native_source, c_library),
        BuildKind::Object => (None, None),
    };
    let is_object = matches!(kind, BuildKind::Object);
    // Compile and link against the same bytes that are recorded in cache keys,
    // even if a training job replaces its merged profile during this build.
    let profile_copy;
    let (profile_flag, profile_key) = match optimization.pgo {
        Pgo::Off => (None, None),
        Pgo::Generate(directory) => {
            let flag = match directory {
                Some(directory) => path_flag("-fprofile-generate=", directory),
                None => "-fprofile-generate".into(),
            };
            (Some(flag), None)
        }
        Pgo::Use(path) => {
            let bytes = fs::read(path).map_err(|error| file_error(path, error))?;
            let key = signature(&bytes);
            profile_copy = TempDir::new(&cache_dir)?;
            let snapshot = profile_copy.0.join("profile.profdata");
            fs::write(&snapshot, bytes).map_err(|error| file_error(&snapshot, error))?;
            (Some(path_flag("-fprofile-use=", &snapshot)), Some(key))
        }
    };
    let clang = Compiler::new(
        OsStr::new("clang"),
        true,
        optimization.level,
        optimization.lto,
        profile_flag.as_deref(),
        profile_key,
    )?;
    let native = if native_source.is_some() && !optimization.needs_planets() {
        let cc = std::env::var_os("CC").unwrap_or_else(|| "cc".into());
        Some(Compiler::new(
            &cc,
            false,
            optimization.level,
            Lto::Off,
            None,
            None,
        )?)
    } else {
        None
    };
    let linker = native.as_ref().unwrap_or(&clang);
    let cache = ObjectCache {
        compiler: &clang,
        dir: &cache_dir,
    };
    // Target manifests follow the output path. Individual objects can be reused
    // across targets when the compiler context and IR match byte for byte.
    let output_key = signature(&(&output, is_object));
    let manifest = cache_dir.join(format!("units-{output_key:016x}"));
    let manifest_key = [
        &(fingerprint.len() as u64).to_le_bytes(),
        fingerprint,
        &clang.identity,
    ]
    .concat();
    let target_name = if is_object {
        output.file_stem()
    } else {
        output.file_name()
    };
    let target_name = target_name.unwrap_or_default().to_string_lossy();
    let target_name = match build_log.map(|log| log.label) {
        Some(label) if !label.is_empty() => label.replace(char::is_control, "�").into(),
        _ => target_name,
    };
    let mut progress = UnitProgress::new(build_log);
    let mut compiled = false;
    let (mut objects, refreshed_manifest) = match cache.reuse(&manifest, &manifest_key) {
        Some(objects) => {
            progress.plan(objects.len(), native_source.is_some(), !is_object);
            if !is_object {
                progress.report(objects.len());
            }
            (objects, None)
        }
        None => {
            let mut objects = Vec::new();
            let units = generate()?;
            progress.plan(units.len(), native_source.is_some(), !is_object);
            progress.report(0);
            for (name, ir) in units {
                let stem = unit_stem(&name);
                let bundled = (!is_object
                    && !optimization.needs_planets()
                    && (name.starts_with("stdlib/") || name.starts_with("runtime/")))
                .then(|| {
                    BUNDLED_OBJECTS
                        .iter()
                        .filter(|(_, source, _)| *source == ir.as_bytes())
                        .max_by_key(|(opt, _, _)| *opt == optimization.level)
                        .map(|(_, _, object)| *object)
                })
                .flatten();
                let (object, built) = cache.compile(&stem, "ir", ir.as_bytes(), bundled)?;
                if !is_object {
                    progress.report(objects.len() + 1);
                }
                if built && let Some(log) = build_log {
                    let unit = Path::new(&name)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy();
                    let label = if is_object { &target_name } else { &unit };
                    log.status("Built", "1;92", label);
                }
                compiled |= built;
                objects.push(object);
            }
            let mut updated = manifest_key;
            let mut entries = format!("{}\n", objects.len());
            for object in &objects {
                writeln!(
                    entries,
                    "{} {:016x} {:016x}",
                    object.stem, object.input, object.bytes
                )
                .expect("writing to String is infallible");
            }
            updated
                .extend_from_slice(format!("{:016x}\n", signature(&entries.as_bytes())).as_bytes());
            updated.extend_from_slice(entries.as_bytes());
            (objects, Some(updated))
        }
    };
    if is_object && objects.len() != 1 {
        return Err("standalone object build requires exactly one unit".into());
    }
    if is_object {
        // Keep a receipt for Cargo beside each published library. The checksum binds
        // it to the object even if a publisher stops between the two atomic renames.
        let object = &objects[0];
        let input_path = cache.dir.join(format!("{}.input", object.stem));
        let input = fs::read(&input_path).map_err(|e| file_error(&input_path, e))?;
        let ir = input
            .strip_prefix(clang.identity.as_slice())
            .and_then(|v| v.strip_prefix(b"ir\0"))
            .ok_or("invalid library compilation receipt")?;
        let mut receipt = format!(
            "vita-object-v1 {} {:016x}\n",
            optimization.level, object.bytes
        )
        .into_bytes();
        receipt.extend_from_slice(ir);
        let receipt_path = output.with_added_extension("vita-ir");
        if fs::read(&receipt_path).ok().as_ref() != Some(&receipt) {
            atomic_write(&receipt_path, &receipt)?;
        }
    }
    if let Some(source) = native_source {
        let compiler = native.as_ref().unwrap_or(&clang);
        // Compile the same preprocessed bytes used for lookup so included header
        // changes cannot leave the cached object associated with stale inputs.
        let preprocessed =
            compiler_output(compiler.base_command().args(["-E", "-x", "c"]).arg(source))?;
        let native_cache = ObjectCache {
            compiler,
            dir: &cache_dir,
        };
        let (object, built) =
            native_cache.compile("native", "cpp-output", &preprocessed.stdout, None)?;
        progress.report(objects.len() + 1);
        if built && let Some(log) = build_log {
            log.status(
                "Built",
                "1;92",
                &source.file_name().unwrap_or_default().to_string_lossy(),
            );
        }
        compiled |= built;
        objects.push(object);
    }

    let library_key = c_library
        .map(|path| {
            Ok::<_, String>((
                path,
                signature(&fs::read(path).map_err(|error| file_error(path, error))?),
            ))
        })
        .transpose()?;
    let linker_path = (!is_object).then(|| linker.linker_path()).transpose()?;
    let link_key = signature(&(
        linker_path.as_deref().map(program_identity).transpose()?,
        &linker.identity,
        &objects,
        library_key,
        &output,
    ));
    let stamp = cache_dir.join(format!("linked-{output_key:016x}.stamp"));
    if let Ok(metadata) = fs::symlink_metadata(&output)
        && metadata.is_file()
        && (is_object || metadata.permissions().mode() & 0o111 != 0)
        && let Some(executable_key) = file_signature(&output)
        && stamp_matches(&stamp, link_key, executable_key)
    {
        if let Some(contents) = refreshed_manifest {
            atomic_write(&manifest, &contents)?;
        }
        progress.report(progress.total as usize);
        if !compiled && let Some(log) = build_log {
            log.status("Steady", "1;96", &target_name);
        }
        return Ok(());
    }

    let temporary = TempDir::new(&output_parent)?;
    let artifact = temporary.0.join("artifact");
    if is_object {
        fs::copy(&objects[0].path, &artifact).map_err(|error| file_error(&artifact, error))?;
    } else {
        let mut command = linker.base_command();
        if let Some(lto) = optimization.lto.flag() {
            command.arg(lto).arg(path_flag(
                "--ld-path=",
                linker_path.as_deref().expect("an executable has a linker"),
            ));
        }
        // Generation also links the profiling runtime. Only LTO links consume
        // the profile themselves because they still run LLVM optimization.
        if matches!(optimization.pgo, Pgo::Generate(_)) || optimization.lto.flag().is_some() {
            command.args(profile_flag.as_deref());
        }
        command.args(objects.iter().map(|object| &object.path));
        command.args(["-Wl,--push-state,--as-needed", "-lm", "-Wl,--pop-state"]);
        if let Some(path) = c_library {
            let parent = path.parent().ok_or("missing C library directory")?;
            command
                .arg("-Wl,--push-state,--no-as-needed")
                .arg(path)
                .args(["-Wl,--pop-state", "-Xlinker", "-rpath", "-Xlinker"])
                .arg(parent);
        }
        command.arg("-o").arg(&artifact);
        compiler_output(&mut command)?;
    }
    let artifact_key = file_signature(&artifact).ok_or("cannot read native build output")?;
    if let Some(contents) = refreshed_manifest {
        atomic_write(&manifest, &contents)?;
    }
    write_stamp(&stamp, link_key, artifact_key)?;
    // The old output remains intact until compilation and linking have succeeded.
    // An interrupted publication leaves a mismatched stamp and triggers recovery.
    fs::rename(&artifact, &output).map_err(|error| file_error(&output, error))?;
    progress.report(progress.total as usize);
    if let Some(log) = build_log {
        if !is_object {
            log.status("Linked", "1;95", &target_name);
        } else if !compiled {
            log.status("Reused", "1;93", &target_name);
        }
    }
    Ok(())
}

struct ObjectCache<'a> {
    compiler: &'a Compiler<'a>,
    dir: &'a Path,
}

#[derive(Hash)]
struct Object {
    stem: String,
    path: PathBuf,
    input: u64,
    bytes: u64,
}

impl ObjectCache<'_> {
    fn reuse(&self, path: &Path, key: &[u8]) -> Option<Vec<Object>> {
        let stored = fs::read(path).ok()?;
        let entries = std::str::from_utf8(stored.strip_prefix(key)?).ok()?;
        let (checksum, entries) = entries.split_once('\n')?;
        if u64::from_str_radix(checksum, 16).ok()? != signature(&entries.as_bytes()) {
            return None;
        }
        let (count, entries) = entries.split_once('\n')?;
        let count = count.parse::<usize>().ok()?;
        let mut objects = Vec::new();
        for entry in entries.lines() {
            let mut fields = entry.split(' ');
            let stem = fields.next()?;
            let (owner, variant) = stem.strip_prefix("unit-")?.rsplit_once('-')?;
            let (name, owner_key) = owner.rsplit_once('-')?;
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
                || !is_key(owner_key)
                || !is_key(variant)
            {
                return None;
            }
            let input = u64::from_str_radix(fields.next()?, 16).ok()?;
            let bytes = u64::from_str_radix(fields.next()?, 16).ok()?;
            let object_path = self.dir.join(format!("{stem}.o"));
            if fields.next().is_some()
                || file_signature(&object_path)? != bytes
                || file_signature(&self.dir.join(format!("{stem}.input")))? != input
                || !stamp_matches(&self.dir.join(format!("{stem}.stamp")), input, bytes)
            {
                return None;
            }
            objects.push(Object {
                stem: stem.to_owned(),
                path: object_path,
                input,
                bytes,
            });
        }
        (objects.len() == count).then_some(objects)
    }

    fn compile(
        &self,
        stem: &str,
        language: &str,
        source: &[u8],
        bundled: Option<&[u8]>,
    ) -> Result<(Object, bool), String> {
        let mut expected = self.compiler.identity.clone();
        expected.extend_from_slice(language.as_bytes());
        expected.push(0);
        expected.extend_from_slice(source);
        if let Some(bytes) = bundled {
            expected.extend_from_slice(b"\0prebuilt");
            expected.extend_from_slice(&signature(&bytes).to_le_bytes());
        }
        let input_key = signature(&expected);
        let stem = format!("{stem}-{input_key:016x}");
        let path = self.dir.join(format!("{stem}.o"));
        let input = self.dir.join(format!("{stem}.input"));
        let stamp = self.dir.join(format!("{stem}.stamp"));
        if fs::read(&input).is_ok_and(|stored| stored == expected)
            && let Some(bytes) = file_signature(&path)
            && stamp_matches(&stamp, input_key, bytes)
        {
            return Ok((
                Object {
                    stem,
                    path,
                    input: input_key,
                    bytes,
                },
                false,
            ));
        }

        let temporary = TempDir::new(self.dir)?;
        let object = temporary.0.join("unit.o");
        if let Some(bytes) = bundled {
            fs::write(&object, bytes).map_err(|e| file_error(&object, e))?;
        } else {
            let mut child = self
                .compiler
                .compile_command()
                .args(["-x", language, "-c", "-", "-o"])
                .arg(&object)
                .stdin(Stdio::piped())
                .spawn()
                .map_err(|error| format!("cannot start native compiler: {error}"))?;
            let sent = child
                .stdin
                .take()
                .expect("native compiler has piped input")
                .write_all(source);
            let status = child
                .wait()
                .map_err(|error| format!("cannot wait for native compiler: {error}"))?;
            if !status.success() {
                return Err(format!(
                    "native compiler failed with {status} compiling {stem}"
                ));
            }
            sent.map_err(|error| format!("cannot send source to native compiler: {error}"))?;
        }
        let bytes = file_signature(&object).ok_or("cannot read compiled object")?;
        fs::rename(object, &path).map_err(|error| file_error(&path, error))?;
        atomic_write(&input, &expected)?;
        write_stamp(&stamp, input_key, bytes)?;
        Ok((
            Object {
                stem,
                path,
                input: input_key,
                bytes,
            },
            bundled.is_none(),
        ))
    }
}

struct Compiler<'a> {
    path: PathBuf,
    explicit_target: bool,
    optimization: &'a str,
    lto: Lto,
    profile: Option<&'a OsStr>,
    identity: Vec<u8>,
}

impl<'a> Compiler<'a> {
    fn new(
        name: &OsStr,
        explicit_target: bool,
        optimization: &'a str,
        lto: Lto,
        profile: Option<&'a OsStr>,
        profile_key: Option<u64>,
    ) -> Result<Self, String> {
        let path = find_program(name)
            .ok_or_else(|| format!("cannot find compiler {}", name.to_string_lossy()))?;
        let version = compiler_output(Command::new(&path).arg("--version"))?;
        let executable_identity = program_identity(&path)?;
        let mut identity = Vec::new();
        for piece in [
            CACHE_VERSION.as_bytes(),
            TARGET.as_bytes(),
            optimization.as_bytes(),
            &executable_identity,
            &version.stdout,
            &version.stderr,
        ] {
            identity.extend_from_slice(&(piece.len() as u64).to_le_bytes());
            identity.extend_from_slice(piece);
        }
        identity.push(u8::from(explicit_target));
        let lto_key = lto.flag().unwrap_or_default().as_bytes();
        identity.extend_from_slice(&(lto_key.len() as u64).to_le_bytes());
        identity.extend_from_slice(lto_key);
        match profile_key {
            Some(key) => {
                identity.push(1);
                identity.extend_from_slice(&key.to_le_bytes());
            }
            None => {
                identity.push(0);
                let bytes = profile.unwrap_or_default().as_encoded_bytes();
                identity.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
                identity.extend_from_slice(bytes);
            }
        }
        for name in ["PATH", "COMPILER_PATH", "GCC_EXEC_PREFIX", "LIBRARY_PATH"] {
            let value = std::env::var_os(name).unwrap_or_default();
            let bytes = value.as_encoded_bytes();
            identity.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
            identity.extend_from_slice(bytes);
        }
        Ok(Self {
            path,
            explicit_target,
            optimization,
            lto,
            profile,
            identity,
        })
    }

    fn base_command(&self) -> Command {
        let mut command = Command::new(&self.path);
        if self.explicit_target {
            command.args(["-target", TARGET]);
        }
        command.arg(self.optimization);
        command
    }

    fn compile_command(&self) -> Command {
        let mut command = self.base_command();
        command.args(self.lto.flag()).args(self.profile);
        command
    }

    fn linker_path(&self) -> Result<PathBuf, String> {
        let program = if self.lto.flag().is_some() {
            "ld.lld"
        } else {
            "ld"
        };
        let linker_path = compiler_output(
            self.base_command()
                .arg(format!("-print-prog-name={program}")),
        )?;
        let linker_path = String::from_utf8(linker_path.stdout)
            .map_err(|_| "native compiler reported an invalid linker path")?;
        find_program(OsStr::new(linker_path.trim()))
            .ok_or_else(|| format!("cannot find native compiler linker {program}"))
    }
}

fn path_flag(prefix: &str, path: &Path) -> std::ffi::OsString {
    let mut flag = std::ffi::OsString::from(prefix);
    flag.push(path);
    flag
}

fn find_program(name: &OsStr) -> Option<PathBuf> {
    let path = Path::new(name);
    if path.components().count() > 1 {
        return executable(path).then(|| path.to_owned());
    }
    let search = std::env::var_os("PATH")?;
    std::env::split_paths(&search)
        .map(|root| root.join(name))
        .find(|candidate| executable(candidate))
        .map(|candidate| {
            if candidate.is_absolute() {
                candidate
            } else {
                Path::new(".").join(candidate)
            }
        })
}

fn executable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.is_file() && metadata.mode() & 0o111 != 0)
}

fn program_identity(path: &Path) -> Result<Vec<u8>, String> {
    let canonical = fs::canonicalize(path).map_err(|error| file_error(path, error))?;
    let metadata = fs::metadata(&canonical).map_err(|error| file_error(&canonical, error))?;
    let mut identity = Vec::new();
    for value in [
        metadata.dev(),
        metadata.ino(),
        metadata.len(),
        metadata.mtime() as u64,
        metadata.mtime_nsec() as u64,
        metadata.ctime() as u64,
        metadata.ctime_nsec() as u64,
    ] {
        identity.extend_from_slice(&value.to_le_bytes());
    }
    for name in [path.as_os_str(), canonical.as_os_str()] {
        let bytes = name.as_encoded_bytes();
        identity.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        identity.extend_from_slice(bytes);
    }
    Ok(identity)
}

fn compiler_output(command: &mut Command) -> Result<Output, String> {
    let output = command
        .output()
        .map_err(|error| format!("cannot start native compiler: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "native compiler failed with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim_end()
        ));
    }
    if !output.stderr.is_empty() {
        let _ = io::stderr().write_all(&output.stderr);
    }
    Ok(output)
}

fn signature(value: &impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    value.hash(&mut hash);
    hash.finish()
}

fn file_signature(path: &Path) -> Option<u64> {
    fs::read(path).ok().map(|bytes| signature(&bytes))
}

fn stamp_contents(first: u64, second: u64) -> String {
    format!("{first:016x}\n{second:016x}\n")
}

fn stamp_matches(path: &Path, first: u64, second: u64) -> bool {
    fs::read(path).is_ok_and(|bytes| bytes == stamp_contents(first, second).as_bytes())
}

fn write_stamp(path: &Path, first: u64, second: u64) -> Result<(), String> {
    atomic_write(path, stamp_contents(first, second).as_bytes())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let temporary = TempDir::new(path.parent().expect("cache file has a parent"))?;
    let file = temporary.0.join("metadata");
    fs::write(&file, bytes).map_err(|error| file_error(&file, error))?;
    fs::rename(file, path).map_err(|error| file_error(path, error))
}

fn unit_stem(owner: &str) -> String {
    let name: String = Path::new(owner)
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("planet")
        .chars()
        .take(48)
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    format!("unit-{name}-{:016x}", signature(&owner))
}

fn is_key(value: &str) -> bool {
    value.len() == 16 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn file_error(path: &Path, error: io::Error) -> String {
    format!("{}: {error}", path.display())
}

pub(crate) struct TempDir(pub(crate) PathBuf);

impl TempDir {
    pub(crate) fn new(parent: &Path) -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!(".vita-build-{}-{sequence}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(file_error(&path, error)),
            }
        }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(
        fingerprint: &[u8],
        output: &Path,
        cache_dir: &Path,
        optimization: &str,
        native_source: Option<&Path>,
        c_library: Option<&Path>,
        generate: impl FnOnce() -> Result<BTreeMap<String, String>, String>,
    ) -> Result<(), String> {
        build_artifact(
            fingerprint,
            output,
            cache_dir,
            Optimization {
                level: optimization,
                lto: Lto::Off,
                pgo: Pgo::Off,
            },
            BuildKind::Executable {
                native_source,
                c_library,
            },
            None,
            generate,
        )
    }

    fn build_object(
        fingerprint: &[u8],
        output: &Path,
        cache_dir: &Path,
        optimization: &str,
        generate: impl FnOnce() -> Result<BTreeMap<String, String>, String>,
    ) -> Result<(), String> {
        build_artifact(
            fingerprint,
            output,
            cache_dir,
            Optimization {
                level: optimization,
                lto: Lto::Off,
                pgo: Pgo::Off,
            },
            BuildKind::Object,
            None,
            generate,
        )
    }

    const TRIPLE: &str = "target triple = \"x86_64-unknown-linux-gnu\"\n";

    fn entry() -> String {
        format!(
            "{TRIPLE}declare i32 @planet()\
             \ndefine i32 @main() {{\
             \n  %result = call i32 @planet()\
             \n  ret i32 %result\
             \n}}\n",
        )
    }

    fn planet(add: u8) -> String {
        format!(
            "{TRIPLE}declare i32 @value()\
             \ndefine i32 @planet() {{\
             \n  %value = call i32 @value()\
             \n  %result = add i32 %value, {add}\
             \n  ret i32 %result\
             \n}}\n"
        )
    }

    fn inode(path: &Path) -> u64 {
        fs::metadata(path).unwrap().ino()
    }

    fn status(path: &Path) -> i32 {
        Command::new(path).status().unwrap().code().unwrap()
    }

    #[test]
    fn cache_reuses_valid_objects_and_repairs_missing_or_modified_outputs() {
        if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            return;
        }
        let workspace = TempDir::new(&std::env::temp_dir()).unwrap();
        let cache = workspace.0.join("cache");
        let output = workspace.0.join("main");
        let header = workspace.0.join("value.h");
        let native = workspace.0.join("value.c");
        fs::write(
            &native,
            "#include \"value.h\"\nint value(void) { return VALUE; }",
        )
        .unwrap();
        fs::write(&header, "#define VALUE 20").unwrap();
        let compile = |add: u8, opt: &str, output: &Path| {
            build(&[add], output, &cache, opt, Some(&native), None, || {
                Ok(BTreeMap::from([
                    ("main".into(), entry()),
                    ("planet".into(), planet(add)),
                ]))
            })
            .unwrap();
        };

        for opt in ["-O0", "-O2"] {
            compile(1, opt, &output);
            assert_eq!(status(&output), 21);
            let old_output = inode(&output);
            build(&[1], &output, &cache, opt, Some(&native), None, || {
                panic!("valid cache should bypass IR generation")
            })
            .unwrap();
            assert_eq!(inode(&output), old_output);

            let other = workspace.0.join("other");
            compile(2, opt, &other);
            assert_eq!(status(&other), 22);
            assert_eq!(status(&output), 21);
            assert_eq!(inode(&output), old_output);

            fs::write(&header, "#define VALUE 40").unwrap();
            build(&[1], &output, &cache, opt, Some(&native), None, || {
                panic!("native header change should bypass Vita IR generation")
            })
            .unwrap();
            assert_eq!(status(&output), 41);

            let wrong_source = workspace.0.join("wrong.c");
            fs::write(&wrong_source, "int unrelated(void) { return 0; }").unwrap();
            let failed = build(
                &[1],
                &output,
                &cache,
                opt,
                Some(&wrong_source),
                None,
                || panic!("Vita IR should be reusable even if the link fails"),
            );
            assert!(failed.is_err());
            assert_eq!(status(&output), 41);

            fs::write(&output, "corrupt binary").unwrap();
            compile(1, opt, &output);
            assert_eq!(status(&output), 41);

            for file in fs::read_dir(&cache).unwrap() {
                let file = file.unwrap().path();
                let filename = file.file_name().unwrap().to_str().unwrap();
                if filename.starts_with("unit-") && filename.ends_with(".o") {
                    if filename.starts_with("unit-main-") {
                        fs::remove_file(&file).unwrap();
                    } else {
                        fs::write(&file, "corrupt object").unwrap();
                    }
                }
            }
            compile(1, opt, &output);
            assert_eq!(status(&output), 41);
            fs::write(&header, "#define VALUE 20").unwrap();
        }
    }

    #[test]
    fn concurrent_standalone_builds_share_a_relocatable_object() {
        if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            return;
        }
        let workspace = TempDir::new(&std::env::temp_dir()).unwrap();
        let cache = workspace.0.join("cache");
        let output = workspace.0.join("planet.o");
        let start = std::sync::Barrier::new(2);
        let generations = AtomicU64::new(0);
        std::thread::scope(|threads| {
            for _ in 0..2 {
                threads.spawn(|| {
                    start.wait();
                    build_object(b"library", &output, &cache, "-O2", || {
                        generations.fetch_add(1, Ordering::Relaxed);
                        Ok(BTreeMap::from([("planet".into(), planet(1))]))
                    })
                    .unwrap();
                });
            }
        });
        assert_eq!(generations.load(Ordering::Relaxed), 1);
        assert!(fs::read(&output).unwrap().starts_with(b"\x7fELF"));
        let old_output = inode(&output);
        build_object(b"library", &output, &cache, "-O2", || {
            panic!("valid standalone object should bypass IR generation")
        })
        .unwrap();
        assert_eq!(inode(&output), old_output);
    }
}
