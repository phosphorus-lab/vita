// Intrinsic names here are the identities produced by module linking, so an
// unrelated planet exporting a function with the same spelling stays local.
use super::{Decl, EditorDeclaration, EditorTarget, Index, Item, Path, Program};
use crate::redesign_prepare::modules::Loader;
use std::{path::PathBuf, sync::Arc};

pub(super) fn compiler_file(loader: &Loader<'_>, relative: &Path) -> Option<PathBuf> {
    let checkout = loader.stdlib.as_deref().and_then(Path::parent);
    let executable = std::env::current_exe().ok();
    let packaged = executable
        .as_deref()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(|root| root.join("share/vita/compiler"));
    [
        checkout,
        packaged.as_deref(),
        Some(Path::new(env!("CARGO_MANIFEST_DIR"))),
    ]
    .into_iter()
    .flatten()
    .map(|root| root.join(relative))
    .find(|file| file.is_file())
}

struct Source {
    path: PathBuf,
    text: String,
}

impl Source {
    fn load(loader: &Loader<'_>, relative: &str) -> Option<Self> {
        let path = compiler_file(loader, Path::new(relative))?;
        let text = std::fs::read_to_string(&path).ok()?;
        Some(Self { path, text })
    }

    fn declaration(
        &self,
        anchor: &str,
        selection: &str,
        label: String,
        docs: &str,
    ) -> Option<Decl> {
        let start = self.text.find(anchor)? + anchor.rfind(selection)?;
        Some(Arc::new(EditorDeclaration {
            label,
            documentation: docs.into(),
            variable: false,
            target: EditorTarget::Source {
                path: self.path.clone(),
                start,
                end: start + selection.len(),
            },
        }))
    }
}

impl Index<'_> {
    pub(in crate::redesign_prepare::modules) fn intrinsics(
        &mut self,
        loader: &Loader<'_>,
        program: &Program,
    ) {
        let imports: std::collections::HashSet<_> = loader
            .resolved_imports
            .iter()
            .flat_map(|(_, imports)| imports.values())
            .flat_map(|exports| exports.functions.values().map(String::as_str))
            .collect();
        if imports.contains("#octets")
            && let Some(source) = Source::load(loader, "src/interpreter/octets.rs")
        {
            let type_name = |ty: crate::ir::Scalar| match ty {
                crate::ir::Scalar::Octets => "octets::Storage".into(),
                ty => ty.to_string(),
            };
            for &(name, op, params, result) in crate::redesign::OCTET_INTRINSICS {
                let variant = format!("{op:?}");
                let params = params
                    .iter()
                    .copied()
                    .map(type_name)
                    .collect::<Vec<_>>()
                    .join(", ");
                let signature = format!("fn octets::{name}({params}) -> {}", type_name(result));
                if let Some(decl) = source.declaration(
                    &format!("OctetOp::{variant},"),
                    &variant,
                    signature,
                    "Built-in operation. Definition opens the Vita reference interpreter.",
                ) {
                    self.functions.insert(format!("#octets.{name}"), decl);
                }
            }
        }
        if imports.contains(crate::redesign_prepare::STORAGE_COPY)
            && let Some(source) = Source::load(loader, "src/interpreter/storage.rs")
        {
            use crate::redesign_prepare::{STORAGE_CLONE, STORAGE_COPY, STORAGE_SAME};
            for (symbol, variant, signature) in [
                (STORAGE_COPY, "Copy", "fn storage::copy<T>(value: T) -> T"),
                (
                    STORAGE_CLONE,
                    "Clone",
                    "fn storage::clone<T>(value: T) -> T",
                ),
                (
                    STORAGE_SAME,
                    "Same",
                    "fn storage::same(left, right) -> bool",
                ),
            ] {
                if let Some(decl) = source.declaration(
                    &format!("StorageOp::{variant} =>"),
                    variant,
                    signature.into(),
                    "Built-in operation. Definition opens the Vita reference interpreter.",
                ) {
                    self.functions.insert(symbol.into(), decl);
                }
            }
        }
        if !program
            .items
            .iter()
            .any(|item| matches!(item, Item::Enum {name, ..} if name == "Result"))
            && let Some(source) = Source::load(loader, "src/redesign/enums.rs")
        {
            for (variant, parameter) in [("Ok", "D"), ("Err", "E")] {
                let name = format!("Result::{variant}");
                if let Some(decl) = source.declaration(
                    &format!("(\"{variant}\", \"{parameter}\")"),
                    variant,
                    format!("{name}({parameter})"),
                    "Variant of the built-in Result<D, E> enum.",
                ) {
                    self.functions.insert(name, decl);
                }
            }
        }
    }
}
