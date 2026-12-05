use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(vita_host_quad)");
    println!("cargo:rustc-check-cfg=cfg(vita_host_stdlib)");
    println!("cargo:rerun-if-changed=runtime/host.c");
    println!("cargo:rerun-if-changed=runtime/quad.c");
    println!("cargo:rerun-if-changed=runtime/stack.c");
    println!("cargo:rerun-if-env-changed=CC");
    println!("cargo:rerun-if-env-changed=AR");
    if env::var("TARGET").as_deref() != Ok("x86_64-unknown-linux-gnu") {
        return;
    }
    let dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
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
