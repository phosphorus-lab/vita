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
fn imported_buffer_hovers_show_its_public_name() {
    let path = PathBuf::from("/vita-editor-fixture/main.vita");
    let source = "#stdlib::bytes; $buf = bytes::Buffer::new(3); buf.len()";
    let analysis = analyze_redesign_buffer(&path, source, &HashMap::new());
    assert!(analysis.diagnostic.is_none(), "{:?}", analysis.diagnostic);
    assert!(
        analysis
            .hovers
            .iter()
            .any(|hover| { &source[hover.start..hover.end] == "buf" && hover.ty == "Buffer" })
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
        fs::create_dir_all(dir).unwrap();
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
        app.join("venus.toml"),
        "[dependencies]\ngeometry = \"../geom\"\n",
    )
    .unwrap();
    fs::write(
        geom.join("venus.toml"),
        "[lib]\n[dependencies]\nscale = \"../units\"\n",
    )
    .unwrap();
    fs::write(units.join("venus.toml"), "[lib]\nentry = \"units.vita\"").unwrap();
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

#[test]
fn bootstrap_sources_check_with_their_native_abi() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime/bootstrap");
    for entry in dir.read_dir().unwrap() {
        let file = entry.unwrap().path();
        if file.extension().is_some_and(|ext| ext == "vita") {
            let text = std::fs::read_to_string(&file).unwrap();
            let result = analyze_redesign_buffer(&file, &text, &HashMap::new());
            assert!(
                result.diagnostic.is_none(),
                "{}: {:?}",
                file.display(),
                result.diagnostic
            );
        }
    }
    let host = dir.join("host_services.vita");
    let source = "// 🌱\nfn n(a: usize) -> i64 { $count = entropy_read(a, a); count }";
    let result = analyze_redesign_buffer(&host, source, &HashMap::new());
    assert!(result.diagnostic.is_none());
    assert!(
        result
            .hovers
            .iter()
            .any(|h| h.start == source.rfind("count").unwrap() && h.ty == "i64")
    );

    let typo = source.replace("entropy_read", "entropy_typo");
    let error = analyze_redesign_buffer(&host, &typo, &HashMap::new())
        .diagnostic
        .unwrap();
    assert_eq!(&typo[error.start..error.end], "entropy_typo");
    assert!(error.message.contains("entropy_typo"));
    let bad = source.replace("entropy_read(a, a)", "entropy_read(true, a)");
    assert!(
        analyze_redesign_buffer(&host, &bad, &HashMap::new())
            .diagnostic
            .is_some()
    );

    for outside in [
        dir.join("memory.vita"),
        dir.parent().unwrap().join("example.vita"),
    ] {
        let error = analyze_redesign_buffer(&outside, source, &HashMap::new())
            .diagnostic
            .unwrap();
        assert!(error.message.contains("entropy_read"), "{error:?}");
    }
}

#[test]
fn bootstrap_rejects_calls_outside_its_scalar_runtime() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime/bootstrap/memory.vita");
    for (source, reason) in [
        ("fn helper() { main(); }", "unknown function `main`"),
        ("fn first() { next(); } fn next() { first(); }", "recursive"),
        ("fn helper(n: usize) { n = 0; }", "immutable"),
        ("fn cstr() {}", "reserved"),
        ("fn helper() { let n: usize = 1; }", "expected"),
    ] {
        let error = analyze_redesign_buffer(&path, source, &HashMap::new())
            .diagnostic
            .expect(source);
        assert!(error.message.contains(reason), "{source}: {error:?}");
    }
}

#[test]
fn method_definition_uses_the_receiver_type() {
    let path = PathBuf::from("/vita-editor-fixture/main.vita");
    let source = "
struct A { value: i32, }
impl A { fn init() { .{value = 1} } fn get() { .value } }
struct B { value: bool, }
impl B { fn init() { .{value = true} } fn get() { .value } }
fn main() {
    $a = A::init();
    $b = B::init();
    print(a.get());
    print(b.get());
}";
    let analysis = analyze_redesign_buffer(&path, source, &HashMap::new());
    assert!(analysis.diagnostic.is_none(), "{:?}", analysis.diagnostic);
    let defs = source.match_indices("fn get").map(|(i, _)| i + 3);
    for ((call, _), expected) in source.match_indices(".get()").zip(defs) {
        let symbol = analysis
            .symbols
            .iter()
            .find(|s| s.start == call + 1)
            .unwrap();
        let vita::EditorTarget::Source {
            path: target,
            start,
            end,
        } = &symbol.declaration.target
        else {
            panic!("expected a Vita declaration")
        };
        assert_eq!(target, &path);
        assert_eq!((*start, *end), (expected, expected + 3));
    }
}

#[test]
fn editor_uses_the_open_planets_checkout_for_private_and_sibling_imports() {
    let scratch = redesign_support::Scratch::new();
    let root = &scratch.0;
    let write = |file: &str, text: &str| {
        let file = root.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    write("crates/codegen/src/bootstrap.rs", "");
    write(
        "venus.toml",
        "[workspace.members]\nmem = \"modules/mem\"\nmath = \"modules/math\"",
    );
    for name in ["mem", "math", "outside"] {
        write(
            &format!("modules/{name}/venus.toml"),
            &format!("[project]\nname = \"{name}\"\nnamespace = \"stdlib\""),
        );
    }
    let math = root.join("modules/math/src/lib.vita");
    write(
        "modules/math/src/lib.vita",
        "@fn local_only() -> i32 { 42 }",
    );
    let source = "#stdlib::{storage, math}; @fn sample() { storage::copy(math::local_only()) }";
    let analyze = |file: &str| analyze_redesign_buffer(&root.join(file), source, &HashMap::new());
    let local = analyze("modules/mem/src/lib.vita");
    assert!(local.diagnostic.is_none(), "{:?}", local.diagnostic);
    assert!(
        local
            .symbols
            .iter()
            .any(|symbol| matches!(&symbol.declaration.target,
        vita::EditorTarget::Source {path,..} if path == &math))
    );
    assert!(
        analyze("modules/outside/src/lib.vita")
            .diagnostic
            .unwrap()
            .message
            .contains("storage")
    );
}

#[test]
fn private_octets_cannot_escape_as_the_program_result() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("planets/bytes/src/lib.vita");
    let analysis =
        analyze_redesign_buffer(&path, "#stdlib::octets; octets::zero(1)", &HashMap::new());
    assert!(
        analysis
            .diagnostic
            .unwrap()
            .message
            .contains("main cannot return private binary storage")
    );
}

#[test]
fn module_imports_link_each_name_to_its_resolved_source() {
    let scratch = redesign_support::Scratch::new();
    let source = "// ไทย\n@#local; #stdlib::{bytes, math};";
    let local = scratch.0.join("local.vita");
    let overlays = HashMap::from([(
        local.clone(),
        "//! Local tools.\n@fn calculate() { 1 } fn hidden() { 2 }".into(),
    )]);
    let analysis = analyze_redesign_buffer(&scratch.0.join("lib.vita"), source, &overlays);
    assert!(analysis.diagnostic.is_none(), "{:?}", analysis.diagnostic);
    for (name, file, label) in [
        ("local", local, "module local"),
        (
            "bytes",
            PathBuf::from("bytes/src/lib.vita"),
            "module stdlib::bytes",
        ),
        (
            "math",
            PathBuf::from("math/src/lib.vita"),
            "module stdlib::math",
        ),
    ] {
        let symbol = analysis
            .symbols
            .iter()
            .find(|s| &source[s.start..s.end] == name)
            .unwrap();
        assert_eq!(symbol.declaration.label, label);
        let vita::EditorTarget::Source {
            path,
            start: 0,
            end: 0,
        } = &symbol.declaration.target
        else {
            panic!("expected a module file")
        };
        assert!(path.ends_with(file));
        if name == "local" {
            let docs = &symbol.declaration.documentation;
            assert!(
                docs.contains("Local tools.")
                    && docs.contains("Functions: calculate")
                    && !docs.contains("hidden")
            );
        }
    }
}

#[test]
fn private_module_imports_link_to_their_compiler_registration() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("planets/bytes/src/buffer.vita");
    let source = "#stdlib::{octets, storage};";
    let analysis = analyze_redesign_buffer(&path, source, &HashMap::new());
    for name in ["octets", "storage"] {
        let symbol = analysis
            .symbols
            .iter()
            .find(|s| &source[s.start..s.end] == name)
            .unwrap();
        let vita::EditorTarget::Source { path, start, end } = &symbol.declaration.target else {
            panic!("missing registry")
        };
        assert_eq!(&std::fs::read_to_string(path).unwrap()[*start..*end], name);
        assert!(
            symbol
                .declaration
                .documentation
                .contains(if name == "storage" {
                    "clone"
                } else {
                    "Types: Storage"
                })
        );
    }
}

#[test]
fn intrinsic_calls_open_the_reference_source_at_the_operation() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("planets/bytes/src/buffer.vita");
    let text = std::fs::read_to_string(&path).unwrap();
    let analysis = analyze_redesign_buffer(&path, &text, &HashMap::new());
    assert!(analysis.diagnostic.is_none(), "{:?}", analysis.diagnostic);
    for (call, file, token) in [
        ("octets::write", "interpreter/octets.rs", "Write"),
        ("octets::zero", "interpreter/octets.rs", "Zero"),
        ("storage::copy", "interpreter/storage.rs", "Copy"),
        ("Result::Ok", "redesign/enums.rs", "Ok"),
        ("Result::Err", "redesign/enums.rs", "Err"),
    ] {
        let end = text.find(call).unwrap() + call.len();
        let symbol = analysis
            .symbols
            .iter()
            .find(|s| s.end == end)
            .unwrap_or_else(|| panic!("missing {call}"));
        assert_eq!(&text[symbol.start..end], call.rsplit("::").next().unwrap());
        let vita::EditorTarget::Source { path, start, end } = &symbol.declaration.target else {
            panic!("expected Rust source")
        };
        assert!(path.ends_with(file));
        assert_eq!(&std::fs::read_to_string(path).unwrap()[*start..*end], token);
    }
}

#[test]
fn a_user_result_does_not_navigate_to_the_builtin() {
    let scratch = redesign_support::Scratch::new();
    let text = "enum Result { Ok(i32), Err(str) } fn main() { $v = Result::Ok(3); }";
    let analysis = analyze_redesign_buffer(&scratch.0.join("main.vita"), text, &HashMap::new());
    assert!(analysis.diagnostic.is_none(), "{:?}", analysis.diagnostic);
    let end = text.find("::Ok").unwrap() + 4;
    assert!(!analysis.symbols.iter().any(|s| s.end == end && matches!(
        &s.declaration.target, vita::EditorTarget::Source {path, ..} if path.ends_with("redesign/enums.rs")
    )));
}
