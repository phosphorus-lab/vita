//! Venus publishes the direct dependencies of each project before invoking
//! vitac. Keep project discovery shared between disk builds and editor buffers.
use super::{Diagnostic, problem};
use std::collections::{BTreeMap, btree_map::Entry};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(super) struct PackageImports {
    by_root: BTreeMap<PathBuf, BTreeMap<String, PathBuf>>,
}

impl PackageImports {
    pub(super) fn dependency(
        &mut self,
        importer: &Path,
        name: &str,
    ) -> Result<Option<PathBuf>, Diagnostic> {
        let Some(root) = project_root(importer) else {
            return Ok(None);
        };
        let imports = match self.by_root.entry(root.to_owned()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(project_imports(root)?),
        };
        Ok(imports.get(name).cloned())
    }
}

pub(super) fn project_root(importer: &Path) -> Option<&Path> {
    importer
        .ancestors()
        .skip(1)
        .find(|dir| dir.join("venus.toml").is_file())
}

fn target_dir(root: &Path) -> Result<PathBuf, Diagnostic> {
    super::stdlib::target_dir(root)
        .map_err(|e| problem(format!("{}: {e}", root.join("venus.toml").display())))
}

fn project_imports(root: &Path) -> Result<BTreeMap<String, PathBuf>, Diagnostic> {
    // Use the same canonical member path as Venus, independently of the cwd or member alias.
    let directory = if root.as_os_str().is_empty() {
        Path::new(".")
    } else {
        root
    };
    let canonical = directory
        .canonicalize()
        .map_err(|e| problem(format!("{}: {e}", directory.display())))?;
    for ancestor in canonical.ancestors().skip(1) {
        let Ok(members) = super::stdlib::workspace_members(ancestor) else {
            continue;
        };
        if members.values().any(|path| {
            ancestor
                .join(path)
                .canonicalize()
                .is_ok_and(|p| p == canonical)
        }) {
            let relative = canonical
                .strip_prefix(ancestor)
                .expect("ancestor of project");
            let target = target_dir(ancestor)?;
            let member = Path::new("members").join(relative);
            return first_map([
                target.join(&member).join("imports.map"),
                target.join(".venus").join(&member).join("imports"),
                ancestor.join("build/.venus").join(member).join("imports"),
                canonical.join("build/.venus/imports"),
                canonical.join(".venus/imports"),
            ]);
        }
    }
    let target = target_dir(directory)?;
    first_map([
        target.join("imports.map"),
        target.join(".venus/imports"),
        canonical.join("build/.venus/imports"),
        canonical.join(".venus/imports"),
    ])
}

// A newly written empty map also supersedes maps from earlier Venus layouts.
fn first_map(
    paths: impl IntoIterator<Item = PathBuf>,
) -> Result<BTreeMap<String, PathBuf>, Diagnostic> {
    for path in paths {
        if let Some(imports) = read_map(&path)? {
            return Ok(imports);
        }
    }
    Ok(BTreeMap::new())
}

fn read_map(path: &Path) -> Result<Option<BTreeMap<String, PathBuf>>, Diagnostic> {
    let source = match std::fs::read_to_string(path) {
        Ok(source) => source,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(problem(format!("{}: {error}", path.display()))),
    };
    let mut imports = BTreeMap::new();
    for (index, line) in source.lines().enumerate() {
        let invalid = || {
            problem(format!(
                "{}:{}: invalid dependency map; run venus check",
                path.display(),
                index + 1
            ))
        };
        let (name, file) = line.split_once('\t').ok_or_else(invalid)?;
        if !name.split("::").all(crate::ir::is_c_buffer_name)
            || !Path::new(file).is_absolute()
            || file.contains(['\0', '\t', '\r'])
            || imports
                .insert(name.to_owned(), PathBuf::from(file))
                .is_some()
        {
            return Err(invalid());
        }
    }
    Ok(Some(imports))
}
