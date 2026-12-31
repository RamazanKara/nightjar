//! Embeds `NIGHTJAR_VERSION` from `client/app/build.gradle` for `nightjar-desktop-config`.

#[path = "src/version_name.rs"]
mod version_name;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CARGO_MANIFEST_DIR");
    // The release version is Android's versionName, so both clients report the same one.
    let manifest_dir = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"),
    );
    let gradle = manifest_dir.join("../../app/build.gradle");
    println!("cargo:rerun-if-changed=../../app/build.gradle");
    println!("cargo:rerun-if-changed=src/version_name.rs");
    let gradle_text = std::fs::read_to_string(&gradle)
        .unwrap_or_else(|e| panic!("read {}: {e}", gradle.display()));
    let version = version_name::parse(&gradle_text)
        .unwrap_or_else(|| panic!("no versionName \"<version>\" line in {}", gradle.display()));
    println!("cargo:rustc-env=NIGHTJAR_VERSION={version}");
    copy_strings(&manifest_dir);
}

/// The tables `src/strings.rs` embeds. A build for Apple's App Store has no way to the Home Screen
/// (`config::APP_STORE`), so the texts of its setting stay out as well: `verify_ios_bundle.py` looks.
fn copy_strings(manifest_dir: &std::path::Path) {
    const LEFT_OUT: [&str; 2] = [
        "[\"Home button shows the Home Screen\"",
        "[\"A short press of the controller’s home button",
    ];
    println!("cargo:rerun-if-env-changed=NIGHTJAR_APP_STORE");
    println!("cargo:rerun-if-changed=src/strings");
    let app_store = std::env::var("NIGHTJAR_APP_STORE").as_deref() == Ok("1");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    for entry in std::fs::read_dir(manifest_dir.join("src/strings")).expect("read src/strings") {
        let path = entry.expect("read src/strings").path();
        if path
            .extension()
            .is_none_or(|extension| extension != "jsonl")
        {
            continue;
        }
        let mut table = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        if app_store {
            let kept = table
                .split_inclusive('\n')
                .filter(|line| !LEFT_OUT.iter().any(|start| line.starts_with(start)));
            table = kept.collect();
        }
        std::fs::write(out.join(path.file_name().expect("a table's name")), table)
            .unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
    }
}
