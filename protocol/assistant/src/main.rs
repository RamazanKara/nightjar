//! Start the shared local helper with this package's version.

fn main() -> anyhow::Result<()> {
    nightjar_assistant::run(env!("CARGO_PKG_VERSION"))
}
