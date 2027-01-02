# Nightjar for Kodi (LibreELEC)

Standalone workspace for the `script.nightjar` Kodi add-on and its `nightjar-kodi`
helper binary. Kept outside `client/protocol/Cargo.toml` so main builds and CI pay
nothing for it, and never linked into iOS, iPadOS, or Apple TV targets.

## What works now

- **LibreELEC (x86_64 Generic & ARM64 Pi 4/5):** native Kodi plugin flow (private-LAN
  mDNS discovery, PIN pairing through `nightjar-core` sharing `NIGHTJAR_CONFIG_DIR` with
  the pinned `nightjar-desktop` 8.3.1 binary, cover wall, `systemd-run` + `RestartApp`
  handoff to `nightjar --kms`, and automatic return to Kodi on exit or crash).
- **CoreELEC (Amlogic):** read-only box probe (`Check this box`) works safely; live
  streaming is parked on a separate branch until built against real kernel headers, and
  the add-on explains this honestly without stopping Kodi.

## Local verification

```sh
python3 tools/dev.py cargo -- test --manifest-path client/kodi/Cargo.toml -j 4
python3 tools/dev.py cargo -- build --manifest-path client/kodi/Cargo.toml -j 4 --release
client/kodi/bundle.sh client/kodi/target/release/nightjar-kodi 0.1.0 client/kodi/dist --max-glibc 2.38
python3 client/kodi/tests/fake_kodi.py client/kodi/dist/script.nightjar-0.1.0-x86_64.zip
```

## Third-party notices

The Kodi systemd handoff scripts (`session.sh` and the `audio_device` / `systemd-run`
handoff in `default.py`) are adapted from Punktfunk (MIT; full text bundled in
`licenses/punktfunk-LICENSE-MIT.txt` and recorded in `NOTICE` and `rust/THIRD_PARTY.md`).
LibreELEC companion libraries (`libopus0`, and `libva2`/`libva-drm2` on `aarch64`) carry
their Debian copyright files in `licenses/`.
