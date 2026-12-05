#[path = "build_support/planet_objects.rs"]
mod planet_objects;
#[path = "build_support/stdlib_planet.rs"]
mod stdlib_planet;
use std::env;
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn embed_modules(planet: &str, root: &Path, dir: &Path, table: &mut String) {
    let mut paths: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            embed_modules(planet, root, &path, table);
        } else if path.extension().is_some_and(|ext| ext == "vita") {
            let name = Path::new("stdlib")
                .join(planet)
                .join(path.strip_prefix(root).unwrap());
            writeln!(table, "({name:?}, include_str!({path:?})),").unwrap();
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build_support/stdlib_planet.rs");
    println!("cargo:rerun-if-changed=venus.toml");
    let dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed=build_support/planet_objects.rs");
    planet_objects::bundle(&dir);
    let mut table = String::from("[\n");
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (name, planet) in stdlib_planet::workspace_planets(workspace, |manifest| {
        println!("cargo:rerun-if-changed={}", manifest.display())
    })
    .expect("read standard library workspace")
    {
        let src = planet.join("src");
        println!("cargo:rerun-if-changed={}", src.display());
        embed_modules(&name, &planet, &src, &mut table);
    }
    table.push(']');
    fs::write(dir.join("stdlib_sources.rs"), table).unwrap();
    println!("cargo:rustc-check-cfg=cfg(vita_host_quad)");
    println!("cargo:rustc-check-cfg=cfg(vita_host_stdlib)");
    println!("cargo:rerun-if-changed=runtime/host.c");
    for fragment in ["bytes", "services", "net", "sync", "thread"] {
        println!("cargo:rerun-if-changed=runtime/{fragment}.inc");
    }
    println!("cargo:rerun-if-changed=runtime/quad.c");
    println!("cargo:rerun-if-changed=runtime/stack.c");
    println!("cargo:rerun-if-env-changed=CC");
    println!("cargo:rerun-if-env-changed=AR");
    if env::var("TARGET").as_deref() != Ok("x86_64-unknown-linux-gnu") {
        return;
    }
    let mut archive = Command::new(env::var_os("AR").unwrap_or_else(|| "ar".into()));
    archive.arg("rcs").arg(dir.join("libvita_host.a"));
    for name in ["quad", "stack", "host"] {
        let obj = dir.join(format!("{name}.o"));
        let build = Command::new(env::var_os("CC").unwrap_or_else(|| "cc".into()))
            .args(["-std=gnu11", "-O2", "-fPIC", "-c"])
            .arg(format!("runtime/{name}.c"))
            .arg("-o")
            .arg(&obj)
            .status()
            .expect("start C compiler for interpreter support");
        assert!(build.success(), "could not compile runtime/{name}.c");
        archive.arg(obj);
    }
    let archive = archive.status().expect("start ar");
    assert!(archive.success(), "could not archive interpreter support");
    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rustc-link-lib=static=vita_host");
    println!("cargo:rustc-link-lib=m");
    println!("cargo:rustc-cfg=vita_host_quad");
    println!("cargo:rustc-cfg=vita_host_stdlib");
}
