//! Derive and replay the `gpu-pointwise/v1` eligibility certificate from Checked
//! IR. Integer induction, indexing, and ordinary ownership updates remain host
//! operations. The worker receives only snapshotted scalar values.
use super::{Target, parse_target};
use crate::ir::Function;
pub(crate) use vita_core::gpu_pointwise::{Bound, Input, InputKind, Plan, Update};

pub(crate) struct AutoGpu {
    target: Target,
    architecture: String,
    #[cfg(all(
        target_os = "linux",
        target_pointer_width = "64",
        target_endian = "little"
    ))]
    artifacts: std::sync::Mutex<std::collections::BTreeMap<String, Vec<u8>>>,
}

impl AutoGpu {
    pub(crate) fn parse(specification: &str) -> Result<Self, String> {
        let (target, architecture) = specification
            .split_once(':')
            .ok_or_else(|| "GPU offload expects nvidia:sm_XX or amd:gfxXXX".to_string())?;
        Ok(Self {
            target: parse_target(target, architecture)?,
            architecture: architecture.to_owned(),
            #[cfg(all(
                target_os = "linux",
                target_pointer_width = "64",
                target_endian = "little"
            ))]
            artifacts: std::sync::Mutex::new(std::collections::BTreeMap::new()),
        })
    }

    #[cfg(all(
        target_os = "linux",
        target_pointer_width = "64",
        target_endian = "little"
    ))]
    pub(crate) fn execute(
        &self,
        worker: &Function,
        inputs: &[Vec<u8>],
        count: usize,
        result: &mut [u8],
    ) -> Result<(), String> {
        let code = super::emit_worker(worker, self.target)?;
        let extension = if self.target == Target::Nvidia {
            "ptx"
        } else {
            "hsaco"
        };
        // Stage each launch in a temporary directory. Retain the compiled
        // bytes in memory so an explicit guest process exit leaves no cached
        // device artifacts on disk.
        let staging = crate::incremental::TempDir::new(&std::env::temp_dir())?;
        let artifact = staging.0.join(format!("worker.{extension}"));
        let mut cache = self
            .artifacts
            .lock()
            .map_err(|_| "GPU artifact cache unavailable".to_string())?;
        if let Some(bytes) = cache.get(&code.ir) {
            std::fs::write(&artifact, bytes).map_err(|error| error.to_string())?;
        } else {
            super::compile_device(&code.ir, self.target, &self.architecture, &artifact)?;
            let bytes = std::fs::read(&artifact).map_err(|error| error.to_string())?;
            cache.insert(code.ir, bytes);
        }
        drop(cache);
        super::launch_artifact(self.target, &artifact, inputs, count, result)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn native_artifacts(
        &self,
        program: &crate::Program,
    ) -> vita_codegen::gpu_pointwise::Artifacts {
        let mut artifacts = vita_codegen::gpu_pointwise::Artifacts::new();
        let Ok(staging) = crate::incremental::TempDir::new(&std::env::temp_dir()) else {
            return artifacts;
        };
        for (site, plan) in vita_codegen::gpu_pointwise::candidates(program) {
            let Ok(code) = super::emit_worker(&plan.worker, self.target) else {
                continue;
            };
            let path = staging.0.join("worker.image");
            if super::compile_device(&code.ir, self.target, &self.architecture, &path).is_err() {
                continue;
            }
            let Ok(mut image) = std::fs::read(&path) else {
                continue;
            };
            // cuModuleLoadData consumes a NUL-terminated PTX image. HIP loads
            // the ELF image directly from this embedded byte buffer.
            if self.target == Target::Nvidia {
                image.push(0);
            }
            artifacts.insert(
                site,
                vita_codegen::gpu_pointwise::Artifact {
                    plan,
                    amd: self.target == Target::Amd,
                    image,
                },
            );
        }
        artifacts
    }

    #[cfg(not(target_os = "linux"))]
    pub(crate) fn native_artifacts(
        &self,
        _: &crate::Program,
    ) -> vita_codegen::gpu_pointwise::Artifacts {
        vita_codegen::gpu_pointwise::Artifacts::new()
    }

    #[cfg(not(all(
        target_os = "linux",
        target_pointer_width = "64",
        target_endian = "little"
    )))]
    pub(crate) fn execute(
        &self,
        _: &Function,
        _: &[Vec<u8>],
        _: usize,
        _: &mut [u8],
    ) -> Result<(), String> {
        let _ = (self.target, &self.architecture);
        Err("GPU offload requires a 64-bit little-endian Linux host".into())
    }
}
