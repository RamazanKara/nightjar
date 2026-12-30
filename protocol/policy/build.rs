//! Embed only reviewed plugin.json files. Adding a plugin needs no registry edit.

use std::{env, fs, path::Path};

fn main() {
    let dir = Path::new("../../plugins");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut ids = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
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
    let first = ["showcase", "almanac", "high-score", "pebble", "ledger"];
    for id in first {
        assert!(
            ids.iter().any(|entry| entry == id),
            "Nightjar needs client/plugins/{id}/plugin.json as a regular file of at most 16384 bytes"
        );
    }
    ids.sort();
    ids.sort_by_key(|s| first.iter().position(|&id| s == id).unwrap_or(first.len()));
    let mut table = String::from("&[\n");
    for id in ids {
        table.push_str(&format!(r#"("{id}",include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/../../plugins/{id}/plugin.json"))),"#));
        table.push('\n');
    }
    table.push(']');
    let dest = std::path::PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("plugins.rs");
    fs::write(dest, table).expect("write the Nightjar plugin catalog");
}
