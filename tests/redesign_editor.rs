mod redesign_support;

use std::collections::HashMap;
use std::path::PathBuf;
use vita::analyze_redesign_buffer;

#[test]
fn analyzes_an_unsaved_entry_and_import() {
    let root = PathBuf::from("/vita-editor-fixture/main.vita");
    let dependency = root.with_file_name("math.vita");
    let source = "#math; $result = math::number(); result";
    let overlays = HashMap::from([(dependency, "@fn number() { 7u64 }".into())]);
    let analysis = analyze_redesign_buffer(&root, source, &overlays);
    assert!(analysis.diagnostic.is_none(), "{:?}", analysis.diagnostic);
    assert!(
        analysis
            .hovers
            .iter()
            .any(|hover| { &source[hover.start..hover.end] == "result" && hover.ty == "u64" })
    );
}

#[test]
fn imported_diagnostics_retain_their_document_and_byte_offsets() {
    let root = PathBuf::from("/vita-editor-fixture/main.vita");
    let dependency = root.with_file_name("math.vita");
    let source = "#math; math::number()";
    let module = "\n@fn number() { $text = \"🌱\"; missing }";
    let overlays = HashMap::from([(dependency.clone(), module.into())]);
    let error = analyze_redesign_buffer(&root, source, &overlays)
        .diagnostic
        .unwrap();
    assert_eq!(error.path, dependency);
    assert_eq!(error.start, module.find("missing").unwrap());
    assert_eq!(&module[error.start..error.end], "missing");

    let overlays = HashMap::from([(dependency.clone(), "@fn number() {".into())]);
    let error = analyze_redesign_buffer(&root, source, &overlays)
        .diagnostic
        .unwrap();
    assert_eq!(error.path, dependency);
}

#[test]
fn standalone_library_buffers_validate_typed_functions_without_main() {
    let path = PathBuf::from("/vita-editor-fixture/math.vita");
    let source = "@fn number() { $result = 7u64; result }";
    let analysis = analyze_redesign_buffer(&path, source, &HashMap::new());
    assert!(analysis.diagnostic.is_none(), "{:?}", analysis.diagnostic);
    assert!(
        analysis
            .hovers
            .iter()
            .any(|hover| { &source[hover.start..hover.end] == "result" && hover.ty == "u64" })
    );
}

#[test]
fn open_import_buffers_override_disk_until_closed() {
    let scratch = redesign_support::Scratch::new();
    let root = scratch.0.join("main.vita");
    let dependency = root.with_file_name("math.vita");
    let disk = "@fn number() { 7 }";
    std::fs::write(&dependency, disk).unwrap();
    let source = "#math; $result = math::number(); result";
    let overlays = HashMap::from([(dependency.clone(), "@fn number() { true }".into())]);
    let check =
        |overlays, expected: &str| {
            let analysis = analyze_redesign_buffer(&root, source, overlays);
            assert!(analysis.diagnostic.is_none(), "{:?}", analysis.diagnostic);
            assert!(analysis.hovers.iter().any(|hover| {
                &source[hover.start..hover.end] == "result" && hover.ty == expected
            }));
        };
    check(&overlays, "bool");
    check(&HashMap::new(), "i32");
    assert_eq!(std::fs::read_to_string(dependency).unwrap(), disk);
    assert!(!root.exists());
}
