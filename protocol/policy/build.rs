//! Embed only reviewed plugin.json files. Adding a plugin needs no registry edit.

use std::{env, fs, path::Path};

const BUILT_INS: [&str; 5] = ["showcase", "panorama", "almanac", "high-score", "ledger"];

// A new submission has no shots yet. Count the generated files, including
// the stamp, whenever they are present in a maintainer's build.
fn preview_bytes(dir: &Path) -> u64 {
    let shots = dir.join("shots");
    if !shots.exists() {
        return 0;
    }
    assert!(
        shots.is_dir() && !shots.is_symlink(),
        "Invalid preview directory {}",
        shots.display()
    );
    let mut bytes = 0;
    for entry in fs::read_dir(&shots).expect("read plugin previews") {
        let path = entry.expect("read preview entry").path();
        let meta = fs::symlink_metadata(&path).expect("read preview size");
        assert!(meta.is_file(), "Invalid preview {}", path.display());
        bytes += meta.len();
    }
    assert!(bytes <= 245_000, "{} exceeds 245 KB", shots.display());
    bytes
}

fn main() {
    let dir = Path::new("../../plugins");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut ids = Vec::new();
    let mut total = 0;
    let mut built_in = 0;
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let bytes = preview_bytes(&entry.path());
            total += bytes;
            if id == "own" || BUILT_INS.contains(&id.as_str()) {
                built_in += bytes;
            }
            if id == "own"
                || id == "nightjar"
                || id.len() > 32
                || !id.starts_with(|c: char| c.is_ascii_lowercase())
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            {
                continue;
            }
            let path = entry.path().join("plugin.json");
            if fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() <= 16 * 1024) {
                ids.push(id);
            }
        }
    }
    assert!(
        built_in <= 1_500_000,
        "Built-in plugin previews exceed 1.5 MB"
    );
    assert!(total <= 3_000_000, "Plugin previews exceed 3 MB");
    for id in BUILT_INS {
        assert!(
            ids.iter().any(|entry| entry == id),
            "Nightjar needs client/plugins/{id}/plugin.json as a regular file of at most 16384 bytes"
        );
    }
    ids.sort();
    ids.sort_by_key(|s| {
        BUILT_INS
            .iter()
            .position(|&id| s == id)
            .unwrap_or(BUILT_INS.len())
    });
    let mut table = String::from("&[\n");
    for id in ids {
        table.push_str(&format!(r#"("{id}",include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/../../plugins/{id}/plugin.json"))),"#));
        table.push('\n');
    }
    table.push(']');
    let dest = std::path::PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("plugins.rs");
    fs::write(dest, table).expect("write the Nightjar plugin catalog");
}
