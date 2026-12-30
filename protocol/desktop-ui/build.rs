//! Pack only the offline previews the target can display. The screenshot generator can
//! build even with no previous pictures, including for a newly contributed plugin.

use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=../../plugins");
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap();
    let tv = os == "tvos" || (os == "linux" && env::var("CARGO_CFG_TARGET_ARCH").unwrap() == "arm");
    let mut entries = Vec::new();
    for dir in fs::read_dir("../../plugins").unwrap().flatten() {
        let shots = dir.path().join("shots");
        if !dir.file_type().unwrap().is_dir() || !shots.is_dir() || shots.is_symlink() {
            continue;
        }
        for shot in fs::read_dir(shots).unwrap().flatten() {
            let path = shot.path();
            let name = shot.file_name();
            let name = name.to_string_lossy();
            if !shot.file_type().unwrap().is_file()
                || !name.ends_with(".webp")
                || !matches!(
                    name.split('-').next(),
                    Some("desktop" | "tv" | "tablet" | "phone")
                )
            {
                continue;
            }
            let enabled = match name.split('-').next() {
                Some("tv") => tv,
                Some("tablet") => os == "ios",
                Some("desktop") => !tv && os != "ios",
                Some("phone") => !tv,
                _ => false,
            };
            let cfg = if enabled { "" } else { "#[cfg(test)] " };
            let key = format!("{}/{}", dir.file_name().to_string_lossy(), name);
            entries.push(format!(
                "{cfg}({key:?}, include_bytes!({:?}) as &[u8]),",
                path.canonicalize().unwrap()
            ));
        }
    }
    entries.sort();
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("previews.rs");
    fs::write(out, format!("&[{}]", entries.join("\n"))).unwrap();
}
