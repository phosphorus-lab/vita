//! Build hosted Venus targets from per-planet native translation units.
use crate::{NativeLowering, incremental, llvm, redesign_prepare};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

pub(crate) struct Options<'a> {
    pub output: &'a Path,
    pub cache: Option<&'a Path>,
    pub build_log: Option<incremental::BuildLog<'a>>,
    pub optimization: crate::driver::Optimization<'a>,
    pub proofs: bool,
    pub auto_parallel: bool,
    pub library: bool,
    pub native_source: Option<&'a Path>,
    pub c_library: Option<&'a Path>,
    pub runpath: Option<&'a str>,
}

impl Options<'_> {
    pub fn build(
        &self,
        source_path: &Path,
        source: &str,
        imports: redesign_prepare::PackageImports,
    ) -> Result<(), String> {
        let diagnostic = |error: crate::Diagnostic| format!("{}:{error}", source_path.display());
        let prepared = redesign_prepare::prepare_path_with_imports(
            source_path,
            source,
            Some(self.output),
            self.library,
            imports,
        )
        .map_err(diagnostic)?;
        let mut key = prepared.fingerprint();
        key.extend([
            u8::from(self.proofs),
            u8::from(self.library),
            u8::from(self.auto_parallel),
        ]);
        if self.cache.is_some() {
            // The embedded standard library, lowering and ABI are part of this binary.
            // On Linux /proc/self/exe identifies the running executable even after replacement.
            use std::os::unix::fs::MetadataExt;
            let meta = std::fs::metadata("/proc/self/exe")
                .map_err(|e| format!("compiler identity: {e}"))?;
            for part in [
                meta.dev(),
                meta.ino(),
                meta.len(),
                meta.ctime() as u64,
                meta.ctime_nsec() as u64,
            ] {
                key.extend(part.to_le_bytes());
            }
        }
        let generate = || {
            let (program, mut provenance) = prepared.lower().map_err(diagnostic)?;
            let lowered = self.proofs.then(|| {
                // A standalone library can be linked to dependencies built with
                // --no-proofs. Keep those external calls on their published ABI.
                let mut numbers = BTreeMap::new();
                let units: Vec<_> = provenance
                    .owners
                    .iter()
                    .map(|owner| {
                        let next = numbers.len();
                        *numbers.entry(owner).or_insert(next)
                    })
                    .collect();
                let lowered = crate::scalar_abi::optimize_in_units(
                    &program,
                    |source| !self.library || units[source] == units[program.entry],
                    &units,
                );
                NativeLowering::optimize(lowered, units, self.library)
            });
            if let Some(lowered) = &lowered {
                for proof in &lowered.abi {
                    debug_assert_eq!(proof.variant, provenance.owners.len());
                    let owner = provenance.owners[proof.source].clone();
                    let key = format!("{}|scalar-abi/v1", provenance.function_keys[proof.source]);
                    provenance.owners.push(owner);
                    provenance.function_keys.push(key);
                }
                for proof in &lowered.guarded_ranges {
                    for (source, derived, role) in proof.generated_functions() {
                        debug_assert_eq!(derived, provenance.owners.len());
                        let owner = provenance.owners[source].clone();
                        let key = format!("{}|{role}", provenance.function_keys[source]);
                        provenance.owners.push(owner);
                        provenance.function_keys.push(key);
                    }
                }
            }
            let program = lowered
                .as_ref()
                .map_or(&program, |lowered| &lowered.program);
            let owners = &provenance.owners;
            let keys = &provenance.function_keys;
            let options = llvm::LoweringOptions {
                auto_parallel: self.auto_parallel,
                native_proofs: self.proofs,
                ..llvm::LoweringOptions::default()
            };
            Ok(if self.library {
                BTreeMap::from([llvm::emit_library_unit_with_options(
                    program, owners, keys, options,
                )])
            } else {
                llvm::emit_units_with_lowering_options(program, owners, keys, options)
            })
        };
        if let Some(cache) = self.cache {
            let kind = if self.library {
                incremental::BuildKind::Object
            } else {
                incremental::BuildKind::Executable {
                    native_source: self.native_source,
                    c_library: self.c_library,
                    runpath: self.runpath,
                }
            };
            incremental::build_artifact(
                &key,
                self.output,
                cache,
                self.optimization,
                kind,
                self.build_log,
                generate,
            )
        } else {
            let units = generate()?;
            let ir = units.values().next().expect("one standalone library unit");
            let mut child = Command::new("clang")
                .args([
                    "-target",
                    llvm::TARGET,
                    "-x",
                    "ir",
                    "-",
                    self.optimization.level,
                    "-c",
                    "-o",
                ])
                .arg(self.output)
                .stdin(Stdio::piped())
                .spawn()
                .map_err(|e| format!("cannot start clang: {e}"))?;
            let write = child.stdin.take().unwrap().write_all(ir.as_bytes());
            let status = child
                .wait()
                .map_err(|e| format!("cannot wait for clang: {e}"))?;
            if !status.success() {
                return Err(format!("clang failed with {status}"));
            }
            write.map_err(|e| format!("cannot send LLVM IR to clang: {e}"))
        }
    }
}
