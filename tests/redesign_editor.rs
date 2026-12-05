mod redesign_support;

use std::collections::HashMap;
use std::path::PathBuf;
use vita::analyze_redesign_buffer;

#[test]
fn bundled_modules_load_in_memory_and_ignore_filesystem_shadows() {
    let source =
        "#stdlib::{file, path, process, string};\n$result = path::basename(\"/tmp/vita\"); result";
    vita::redesign::check(source).unwrap();

    let scratch = redesign_support::Scratch::new();
    let root = scratch.0.join("main.vita");
    let shadow = scratch.0.join("stdlib").join("string.vita");
    std::fs::create_dir(shadow.parent().unwrap()).unwrap();
    std::fs::write(&root, source).unwrap();
    std::fs::write(&shadow, "@fn invalid(").unwrap();
    vita::compile_redesign_file(&root).unwrap();

    let overlays = HashMap::from([(shadow, "let invalid".into())]);
    let analysis = analyze_redesign_buffer(&root, source, &overlays);
    assert!(analysis.diagnostic.is_none(), "{:?}", analysis.diagnostic);
    assert!(
        analysis
            .hovers
            .iter()
            .any(|hover| { &source[hover.start..hover.end] == "result" && hover.ty == "str" })
    );
}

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

#[test]
fn venus_imports_follow_each_project_and_share_editor_overlays() {
    use std::fs;
    let scratch = redesign_support::Scratch::new();
    let app = scratch.0.join("app");
    let geom = scratch.0.join("geom");
    let units = scratch.0.join("units");
    for dir in [&app, &geom, &units] {
        fs::create_dir_all(dir.join(".venus")).unwrap();
        fs::write(dir.join("venus.toml"), "[project]\nname = \"fixture\"\n").unwrap();
    }
    let main = app.join("main.vita");
    let lib = geom.join("lib.vita");
    let leaf = units.join("units.vita");
    let source = "#geometry; $area = geometry::area(); area";
    fs::write(&main, source).unwrap();
    fs::write(&lib, "#scale; @fn area() { scale::unit() }").unwrap();
    fs::write(&leaf, "@fn unit() { 42 }").unwrap();
    fs::write(
        app.join(".venus/imports"),
        format!("geometry\t{}\n", lib.display()),
    )
    .unwrap();
    fs::write(
        geom.join(".venus/imports"),
        format!("scale\t{}\n", leaf.display()),
    )
    .unwrap();
    let program = vita::compile_redesign_file(&main).unwrap();
    redesign_support::assert_program(&program, "42\n");

    let overlays = HashMap::from([(leaf, "@fn unit() { true }".to_owned())]);
    let analysis = analyze_redesign_buffer(&main, source, &overlays);
    assert!(analysis.diagnostic.is_none(), "{:?}", analysis.diagnostic);
    assert!(
        analysis
            .hovers
            .iter()
            .any(|h| &source[h.start..h.end] == "area" && h.ty == "bool")
    );

    fs::write(app.join("geometry.vita"), "@fn area() { 0 }").unwrap();
    let error = vita::compile_redesign_file(&main).unwrap_err();
    assert!(
        error
            .message
            .contains("both a local module and a Venus dependency")
    );
}
