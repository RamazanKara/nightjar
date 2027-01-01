# Nightjar for Kodi (CoreELEC & LibreELEC)

Standalone workspace for the `script.nightjar` Kodi add-on and its `nightjar-kodi`
companion binary. Kept outside `client/protocol/Cargo.toml` so main builds and CI
pay nothing for it.

## Slice 1 (local x86_64 verification)

```sh
cargo test --manifest-path client/kodi/Cargo.toml -j 4
cargo build --manifest-path client/kodi/Cargo.toml -j 4 --release
client/kodi/bundle.sh client/kodi/target/release/nightjar-kodi 0.1.0 client/kodi/dist
python3 client/kodi/tests/fake_kodi.py client/kodi/dist/script.nightjar-0.1.0.zip
```

For CoreELEC 21 ARM64 packaging (which ships a 64-bit kernel with 32-bit userspace),
pass `--bundle-libs` to `bundle.sh` in an ARM64 cross-build environment with
`LIBS=/usr/lib/aarch64-linux-gnu` and `STRIP=aarch64-linux-gnu-strip`.

No ported third-party code is included in Slice 1. Subsequent slices add the Amlogic
decoder, framebuffer UI layer and raw evdev input handling behind `#[cfg(target_os = "linux")]`.
