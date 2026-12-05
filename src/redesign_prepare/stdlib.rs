//! Source discovery for the toolchain's standard library planets.
use std::path::{Path, PathBuf};

#[path = "../../build_support/stdlib_planet.rs"]
mod metadata;
pub(super) use metadata::{target_dir, workspace_members};

pub(super) fn standard_planet(root: &Path, planet: &std::ffi::OsStr) -> bool {
    // Installations may contain pre-namespace planets.
    metadata::project(&root.join(planet).join("venus.toml"))
        .is_ok_and(|project| project.get("namespace").is_none_or(|name| name == "stdlib"))
}

pub(super) fn checkout_planets(
    root: Option<&Path>,
) -> Option<std::collections::BTreeMap<String, PathBuf>> {
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR"));
    if root? != checkout.join("planets") {
        return None;
    }
    // Fail closed if the source tree has changed during a build.
    Some(metadata::workspace_planets(checkout, "stdlib", |_| {}).unwrap_or_default())
}

pub(super) fn root() -> Option<PathBuf> {
    if let Some(root) = std::env::var_os("VITA_STDLIB") {
        return Some(PathBuf::from(root));
    }
    let installed = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.parent()?.join("share/vita/stdlib")));
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR"));
    installed.filter(|root| root.is_dir()).or_else(|| {
        checkout
            .join("venus.toml")
            .is_file()
            .then(|| checkout.join("planets"))
    })
}

/// A planet's public entry is src/lib.vita. Additional path segments name
/// source modules within the same planet.
pub(super) fn module_path(planet: &str, modules: &[String]) -> PathBuf {
    let src = Path::new(planet).join("src");
    if modules.is_empty() {
        src.join("lib.vita")
    } else {
        src.join(modules.iter().collect::<PathBuf>())
            .with_extension("vita")
    }
}

// Standalone compiler binaries can still use the source shipped at build time.
pub(super) fn embedded(path: &Path) -> Option<(&'static str, &'static str)> {
    include!(concat!(env!("OUT_DIR"), "/stdlib_sources.rs"))
        .iter()
        .find(|(name, _, _)| Path::new(name) == path)
        .map(|&(name, _, source)| (name, source))
}
