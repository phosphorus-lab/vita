//! Direct dependencies belong to the importing project. Venus supplies its
//! resolved graph, while standalone builds and editor sessions use manifests.
use super::stdlib::metadata::{fields, quoted_value, section, workspace_members};
use super::{Diagnostic, problem};
use std::collections::{BTreeMap, btree_map::Entry};
use std::path::{Path, PathBuf};

type Aliases = BTreeMap<String, PathBuf>;

#[derive(Default)]
pub(crate) struct PackageImports {
    by_root: BTreeMap<PathBuf, Aliases>,
    owners: BTreeMap<PathBuf, Option<PathBuf>>,
    supplied: bool,
}

impl PackageImports {
    pub(crate) fn from_argument(rows: &str) -> Result<Self, String> {
        let mut graph = Self {
            supplied: true,
            ..Self::default()
        };
        for line in rows.lines() {
            let mut parts = line.split('\t');
            let root = Path::new(parts.next().unwrap_or_default());
            if !root.is_absolute() {
                return Err("expected an absolute import scope".into());
            }
            let aliases = graph.by_root.entry(root.to_owned()).or_default();
            match (parts.next(), parts.next(), parts.next()) {
                (None, None, None) => {}
                (Some(name), Some(file), None)
                    if name.split("::").all(crate::ir::is_c_buffer_name)
                        && Path::new(file).is_absolute() =>
                {
                    if aliases.insert(name.into(), file.into()).is_some() {
                        return Err(format!("duplicate dependency {name} in {}", root.display()));
                    }
                }
                _ => return Err("invalid --venus-imports entry".into()),
            }
        }
        Ok(graph)
    }

    pub(super) fn dependency(
        &mut self,
        importer: &Path,
        name: &str,
    ) -> Result<Option<PathBuf>, Diagnostic> {
        let Some(directory) = importer.parent() else {
            return Ok(None);
        };
        let Some(root) = self
            .owners
            .entry(directory.into())
            .or_insert_with(|| project_root(importer).map(Path::to_owned))
        else {
            return Ok(None);
        };
        let imports = match self.by_root.entry(root.clone()) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(_) if self.supplied => return Ok(None),
            Entry::Vacant(e) => e.insert(project_imports(root)?),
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

fn absolute(path: &Path) -> Result<PathBuf, Diagnostic> {
    path.canonicalize()
        .map_err(|e| problem(format!("{}: {e}", path.display())))
}

fn manifest(root: &Path) -> Result<String, Diagnostic> {
    let path = root.join("venus.toml");
    std::fs::read_to_string(&path).map_err(|e| problem(format!("{}: {e}", path.display())))
}

fn relative(value: &str) -> Result<&Path, Diagnostic> {
    let path = Path::new(value);
    if value.is_empty() || path.is_absolute() || value.contains(['\t', '\r', '\n', '\0']) {
        return Err(problem(format!(
            "expected a relative manifest path, got {value:?}"
        )));
    }
    Ok(path)
}

fn workspace(root: &Path) -> Result<BTreeMap<String, PathBuf>, Diagnostic> {
    for parent in root.ancestors().skip(1) {
        if let Ok(members) = workspace_members(parent)
            && members
                .values()
                .any(|v| parent.join(v).canonicalize().is_ok_and(|p| p == root))
        {
            return members
                .into_iter()
                .map(|(k, v)| Ok((k, parent.join(relative(&v)?))))
                .collect();
        }
    }
    Err(problem(format!(
        "no enclosing workspace lists {} as a member",
        root.display()
    )))
}

fn project_imports(root: &Path) -> Result<Aliases, Diagnostic> {
    let source = manifest(root)?;
    let mut aliases = Aliases::new();
    let mut members = None;
    for (alias, raw) in section(&source, "dependencies").into_iter().flatten() {
        let dep = if let Some(value) = quoted_value(raw) {
            root.join(relative(&value)?)
        } else {
            let pair = raw
                .split('#')
                .next()
                .unwrap_or("")
                .trim()
                .strip_prefix('{')
                .and_then(|v| v.strip_suffix('}'))
                .and_then(|v| v.split_once('='));
            if !pair.is_some_and(|(k, v)| k.trim() == "workspace" && v.trim() == "true") {
                return Err(problem(format!(
                    "invalid dependency {alias} in {}",
                    root.display()
                )));
            }
            if members.is_none() {
                members = Some(workspace(root)?);
            }
            members
                .as_ref()
                .and_then(|m| m.get(alias))
                .cloned()
                .ok_or_else(|| problem(format!("no workspace member named {alias}")))?
        };
        let dep = absolute(&dep)?;
        let source = manifest(&dep)?;
        if section(&source, "lib").is_none() {
            return Err(problem(format!("{}: missing [lib] entry", dep.display())));
        }
        let lib = fields(&source, "lib");
        let directory = lib
            .get("source_dir")
            .map_or(Ok(Path::new(".")), |v| relative(v))?;
        let entry = absolute(&dep.join(directory).join(relative(
            lib.get("entry").map_or("lib.vita", String::as_str),
        )?))?;
        if !entry.is_file() || project_root(&entry) != Some(dep.as_path()) {
            return Err(problem(format!(
                "invalid library entry for {alias}: {}",
                entry.display()
            )));
        }
        let project = fields(&source, "project");
        let qualified = project
            .get("namespace")
            .zip(project.get("name"))
            .map(|(ns, n)| format!("{ns}::{}", n.replace('-', "_")));
        for name in std::iter::once(alias.replace('-', "_")).chain(qualified) {
            if aliases.insert(name.clone(), entry.clone()).is_some() {
                return Err(problem(format!(
                    "duplicate dependency {name} in {}",
                    root.display()
                )));
            }
        }
    }
    Ok(aliases)
}
