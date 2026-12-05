use std::collections::hash_map::DefaultHasher;
use std::fmt::Write;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::ErrorKind;
use std::path::Path;

// A clean Cargo build bootstraps vitac from source. After a Venus build,
// snapshot only the outputs named in its last successful workspace index.
pub fn bundle(out: &Path) {
    let mut table = String::from("&[\n");
    let target =
        super::stdlib_planet::target_dir(Path::new(".")).expect("read Venus build directory");
    for profile in ["debug", "release"] {
        let index = target.join(profile).join("objects.list");
        let entries = match fs::read_to_string(&index) {
            Ok(entries) => entries,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                // The other profile may be the only one built. Watching a
                // missing list would rerun this script on every Cargo build.
                println!("cargo:rerun-if-changed={}", target.display());
                continue;
            }
            Err(err) => panic!("cannot read {}: {err}", index.display()),
        };
        println!("cargo:rerun-if-changed={}", index.display());
        for (i, file) in entries.lines().enumerate() {
            let path = Path::new(file);
            let receipt_path = path.with_added_extension("vita-ir");
            println!("cargo:rerun-if-changed={file}");
            println!("cargo:rerun-if-changed={}", receipt_path.display());
            let Ok(receipt) = fs::read_to_string(&receipt_path) else {
                println!("cargo:warning=missing receipt for {file}; run venus build to bundle it");
                continue;
            };
            let (header, ir) = receipt
                .split_once('\n')
                .expect("invalid Venus object receipt");
            let mut fields = header.split_ascii_whitespace();
            assert_eq!(
                fields.next(),
                Some("vita-object-v1"),
                "rebuild {file} with current vitac"
            );
            let opt = fields.next().expect("missing optimization level");
            let object = fs::read(path)
                .unwrap_or_else(|err| panic!("cannot read {file}: {err}; rerun venus build"));
            let mut hash = DefaultHasher::new();
            object.hash(&mut hash);
            assert_eq!(
                fields.next(),
                Some(format!("{:016x}", hash.finish()).as_str()),
                "stale receipt for {file}; rerun venus build"
            );
            let ir_path = out.join(format!("planet-{profile}-{i}.ll"));
            let obj_path = out.join(format!("planet-{profile}-{i}.o"));
            fs::write(&ir_path, ir).unwrap();
            fs::write(&obj_path, object).unwrap();
            writeln!(
                table,
                "({opt:?}, include_bytes!({ir_path:?}), include_bytes!({obj_path:?})),"
            )
            .unwrap();
        }
    }
    table.push(']');
    fs::write(out.join("planet_objects.rs"), table).unwrap();
}
