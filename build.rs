#[path = "build_support/planet_objects.rs"]
mod planet_objects;
#[path = "build_support/stdlib_planet.rs"]
mod stdlib_planet;
use std::env;
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn embed_modules(namespace: &Path, root: &Path, dir: &Path, table: &mut String) {
    let mut paths: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            embed_modules(namespace, root, &path, table);
        } else if path.extension().is_some_and(|ext| ext == "vita") {
            let name = namespace.join(path.strip_prefix(root).unwrap());
            writeln!(table, "({name:?}, {path:?}, include_str!({path:?})),").unwrap();
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build_support/stdlib_planet.rs");
    println!("cargo:rerun-if-changed=venus.toml");
    let dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed=build_support/planet_objects.rs");
    planet_objects::bundle(&dir);
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"));
    for namespace in ["stdlib", "runtime"] {
        let mut table = String::from("[\n");
        for (name, planet) in stdlib_planet::workspace_planets(workspace, namespace, |manifest| {
            println!("cargo:rerun-if-changed={}", manifest.display())
        })
        .expect("read toolchain workspace")
        {
            let src = planet.join("src");
            println!("cargo:rerun-if-changed={}", src.display());
            embed_modules(&Path::new(namespace).join(name), &planet, &src, &mut table);
        }
        table.push(']');
        fs::write(dir.join(format!("{namespace}_sources.rs")), table).unwrap();
    }
    println!("cargo:rustc-check-cfg=cfg(vita_host_quad)");
    println!("cargo:rustc-check-cfg=cfg(vita_host_stdlib)");

    println!("cargo:rerun-if-env-changed=CLANG");
    println!("cargo:rerun-if-env-changed=AR");
    if env::var("TARGET").as_deref() != Ok("x86_64-unknown-linux-gnu") {
        return;
    }
    let mut archive = Command::new(env::var_os("AR").unwrap_or_else(|| "ar".into()));
    let fresh = dir.join("libvita_host.next.a");
    if fresh.exists() {
        fs::remove_file(&fresh).expect("clear incomplete host archive");
    }
    archive.arg("rcs").arg(&fresh);
    archive.arg(compile_ir(
        &dir,
        "process",
        &vita_codegen::process::interpreter_ir(),
    ));
    archive.arg(compile_ir(
        &dir,
        "network",
        &vita_codegen::network::interpreter_ir(),
    ));
    archive.arg(compile_ir(
        &dir,
        "sync",
        &vita_codegen::sync_interpreter_ir(),
    ));
    archive.arg(compile_ir(&dir, "ffi", &vita_codegen::ffi_object_ir()));
    archive.arg(compile_ir(
        &dir,
        "stack",
        &vita_codegen::bootstrap::stack_object_ir(),
    ));
    archive.arg(compile_ir(
        &dir,
        "quad",
        &vita_codegen::bootstrap::quad_object_ir(),
    ));
    archive.arg(compile_ir(
        &dir,
        "host_services",
        &vita_codegen::host_services_object_ir(),
    ));
    let archive = archive.status().expect("start ar");
    assert!(archive.success(), "could not archive interpreter support");
    fs::rename(fresh, dir.join("libvita_host.a")).expect("publish interpreter runtime");
    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rustc-link-lib=static=vita_host");
    println!("cargo:rustc-link-lib=m");
    println!("cargo:rustc-cfg=vita_host_quad");
    println!("cargo:rustc-cfg=vita_host_stdlib");
}

fn compile_ir(dir: &Path, name: &str, ir: &str) -> PathBuf {
    let path = dir.join(format!("{name}.ll"));
    let obj = dir.join(format!("{name}.o"));
    fs::write(&path, ir).expect("write runtime LLVM module");
    let status = Command::new(env::var_os("CLANG").unwrap_or_else(|| "clang".into()))
        .args(["--target=x86_64-unknown-linux-gnu", "-O2", "-fPIC", "-c"])
        .arg(&path)
        .arg("-o")
        .arg(&obj)
        .status()
        .expect("start Clang for interpreter runtime");
    assert!(status.success(), "failed to compile {name} runtime");
    obj
}
