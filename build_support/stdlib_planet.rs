// Only the string fields that locate toolchain sources are needed before Venus
// itself has been built. Venus validates the complete project manifests.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub fn quoted_value(text: &str) -> Option<String> {
    let mut chars = text.trim_start().strip_prefix('"')?.chars();
    let mut out = String::new();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                let rest = chars.as_str().trim();
                return (rest.is_empty() || rest.starts_with('#')).then_some(out);
            }
            '\\' => out.push(match chars.next()? {
                '"' => '"',
                '\\' => '\\',
                'b' => '\x08',
                't' => '\t',
                'n' => '\n',
                'f' => '\x0c',
                'r' => '\r',
                _ => return None,
            }),
            _ => out.push(ch),
        }
    }
    None
}

pub fn section<'a>(
    source: &'a str,
    section: &str,
) -> Option<impl Iterator<Item = (&'a str, &'a str)>> {
    let mut lines = source.lines().map(str::trim);
    lines.find(|line| {
        line.strip_prefix('[')
            .and_then(|s| s.split_once(']'))
            .is_some_and(|(name, _)| name.trim() == section)
    })?;
    Some(
        lines
            .take_while(|line| !line.starts_with('['))
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| line.split_once('='))
            .map(|(key, raw)| (key.trim(), raw.trim())),
    )
}

pub fn fields(source: &str, name: &str) -> BTreeMap<String, String> {
    section(source, name)
        .into_iter()
        .flatten()
        .filter_map(|(key, raw)| Some((key.to_owned(), quoted_value(raw)?)))
        .collect()
}

pub fn project(manifest: &Path) -> std::io::Result<BTreeMap<String, String>> {
    Ok(fields(&std::fs::read_to_string(manifest)?, "project"))
}

pub fn target_dir(root: &Path) -> std::io::Result<PathBuf> {
    let source = std::fs::read_to_string(root.join("venus.toml"))?;
    let mut build = fields(&source, "build");
    Ok(root.join(build.remove("target_dir").unwrap_or_else(|| "build".into())))
}

pub fn workspace_members(workspace: &Path) -> std::io::Result<BTreeMap<String, String>> {
    let source = std::fs::read_to_string(workspace.join("venus.toml"))?;
    Ok(fields(&source, "workspace.members"))
}

/// Map planet names in a toolchain namespace to their canonical project directories.
pub fn workspace_planets(
    workspace: &Path,
    namespace: &str,
    mut on_manifest: impl FnMut(&Path),
) -> std::io::Result<BTreeMap<String, PathBuf>> {
    let mut planets = BTreeMap::new();
    let members: std::collections::BTreeSet<_> = workspace_members(workspace)?
        .into_values()
        .map(|relative| workspace.join(relative).canonicalize())
        .collect::<std::io::Result<_>>()?;
    for root in members {
        let manifest = root.join("venus.toml");
        on_manifest(&manifest);
        let project = project(&manifest)?;
        if project.get("namespace").is_some_and(|n| n == namespace)
            && let Some(name) = project.get("name")
            && planets.insert(name.clone(), root).is_some()
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("duplicate {namespace} planet {name}"),
            ));
        }
    }
    Ok(planets)
}
