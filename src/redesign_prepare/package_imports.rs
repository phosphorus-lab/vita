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
            Entry::Vacant(entry) => {
                entry.insert(match read_map(&root.join("build/.venus/imports"))? {
                    Some(imports) => imports,
                    None => read_map(&root.join(".venus/imports"))?.unwrap_or_default(),
                })
            }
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
        if !crate::ir::is_c_buffer_name(name)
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
