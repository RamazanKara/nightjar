//! Embeds `NIGHTJAR_VERSION` from `client/app/build.gradle` and stages `defaults_gen.rs` generated
//! by `nightjar-policy/build.rs` (single parse of `settings.toml` on the client side).

#[path = "src/version_name.rs"]
mod version_name;

fn write_if_changed(path: &std::path::Path, content: &[u8]) {
    if std::fs::read(path).is_ok_and(|existing| existing == content) {
        return;
    }
    std::fs::write(path, content).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
}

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

    let defaults_src = std::path::PathBuf::from(
        std::env::var_os("DEP_NIGHTJAR_POLICY_CATALOG_DEFAULTS_RS")
            .expect("DEP_NIGHTJAR_POLICY_CATALOG_DEFAULTS_RS from nightjar-policy/build.rs"),
    );
    println!("cargo:rerun-if-changed={}", defaults_src.display());
    let content = std::fs::read(&defaults_src)
        .unwrap_or_else(|e| panic!("read {}: {e}", defaults_src.display()));
    let out_dir = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    write_if_changed(&out_dir.join("defaults_gen.rs"), &content);
}
