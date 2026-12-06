use std::collections::HashMap;
use std::fmt::{Display, Write};
use std::path::PathBuf;

// Use the build toolchain's Unicode data for both backends. Zero means that
// the input bytes can be copied. No Unicode case mapping introduces a NUL.
fn replacement(c: char, mut mapped: impl Iterator<Item = char>) -> u64 {
    let first = mapped.next().unwrap();
    let second = mapped.next();
    if first == c && second.is_none() {
        return 0;
    }
    let mut bytes = [0; 8];
    let mut used = 0;
    for ch in [Some(first), second].into_iter().flatten().chain(mapped) {
        used += ch.encode_utf8(&mut bytes[used..]).len();
    }
    u64::from_le_bytes(bytes)
}

// Default casing has one contextual rule, Final_Sigma. Classify a scalar
// with the same rule the interpreter uses, including characters that are
// both Cased and Case_Ignorable. Only the compiler build runs these probes.
fn sigma_context(c: char, probe: &mut String) -> u16 {
    probe.clear();
    probe.push_str("AΣ");
    probe.push(c);
    if probe.to_lowercase().starts_with("aσ") {
        return 1; // a significant cased character
    }
    probe.push('A');
    if probe.to_lowercase().starts_with("aσ") {
        return 2; // ignored when looking for the next significant character
    }
    0
}

fn array<T: Display>(ir: &mut String, name: &str, ty: &str, values: &[T]) {
    write!(
        ir,
        "@.vita.case.{name} = private unnamed_addr constant [{} x {ty}] [",
        values.len()
    )
    .unwrap();
    for (index, value) in values.iter().enumerate() {
        if index != 0 {
            ir.push_str(", ");
        }
        write!(ir, "{ty} {value}").unwrap();
    }
    ir.push_str("]\n");
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let mut pairs = vec![[0, 0]];
    let mut pair_ids = HashMap::from([([0, 0], 0u16)]);
    let mut page_ids = HashMap::new();
    let mut pages = Vec::new();
    let mut directory = Vec::new();
    let mut probe = String::with_capacity(10);
    for base in (0..=0x10ffff).step_by(256) {
        let mut page = [0u16; 256];
        for (offset, entry) in page.iter_mut().enumerate() {
            let Some(c) = char::from_u32(base + offset as u32) else {
                continue;
            };
            let pair = [
                replacement(c, c.to_lowercase()),
                replacement(c, c.to_uppercase()),
            ];
            let index = pair_ids.entry(pair).or_insert_with(|| {
                let id = u16::try_from(pairs.len()).unwrap();
                pairs.push(pair);
                id
            });
            *entry = index.checked_mul(4).unwrap() | sigma_context(c, &mut probe);
        }
        directory.push(*page_ids.entry(page).or_insert_with(|| {
            let id = u16::try_from(pages.len() / 256).unwrap();
            pages.extend(page);
            id
        }));
    }
    let mut ir = String::new();
    array(&mut ir, "directory", "i16", &directory);
    array(&mut ir, "pages", "i16", &pages);
    array(&mut ir, "maps", "i64", pairs.as_flattened());
    ir.push_str(
        r#"
define internal i64 @__vita_raw_case_entry(i64 %scalar) {
  %page = lshr i64 %scalar, 8
  %slot = getelementptr i16, ptr @.vita.case.directory, i64 %page
  %id = load i16, ptr %slot
  %wide = zext i16 %id to i64
  %base = shl i64 %wide, 8
  %offset = and i64 %scalar, 255
  %index = or i64 %base, %offset
  %address = getelementptr i16, ptr @.vita.case.pages, i64 %index
  %entry = load i16, ptr %address
  %result = zext i16 %entry to i64
  ret i64 %result
}
define internal i64 @__vita_raw_case_mapping(i64 %entry, i1 %upper) {
  %pair = lshr i64 %entry, 2
  %base = shl i64 %pair, 1
  %side = zext i1 %upper to i64
  %index = or i64 %base, %side
  %address = getelementptr i64, ptr @.vita.case.maps, i64 %index
  %bytes = load i64, ptr %address
  ret i64 %bytes
}
define internal i64 @__vita_raw_case_new_text(i64 %size) {
  %text = call i64 @__vita_rt_primitives_new_text(i64 %size)
  ret i64 %text
}
"#,
    );
    let dir = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(dir.join("unicode_case.ll"), ir).unwrap();
}
