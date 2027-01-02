# Nightjar for Samsung TV (Tizen)

Standalone Samsung TV `.wgt` packager for Nightjar. Zero dependencies, outside all
Cargo/Gradle/Xcode workspaces and main CI.

## Current status

- `wasm/` — standalone Rust workspace (`nightjar-tizen-wasm`, outside root/protocol Cargo workspaces) compiling Nightjar's own protocol crates (`nightjar-core`, `nightjar-engine`, `nightjar-gamestream`, `nightjar-policy`) to `wasm32-wasip1` (`-C target-cpu=mvp`) with platform traits (`TizenSockets`, `TizenClock`, `TizenThreads`, `TizenMediaDecoder`), EMSS profile/level selection, RTP+FEC video playback, PIN pairing, pinned mutual-TLS HTTPS, and encrypted RTSP.
- `app/tizen-wasm-runtime.js` — thin WASI + `tizentvwasm` JS bridge (`ElementaryMediaStreamSource`, `SideThreadElementaryMediaTrack`, `SocketsManager`).
- `probe/` + `tools/build-probe.mjs` — two-minute Samsung TV Tester Kit (`nightjar-tizen-probe-*.wgt`, unsigned, omits forced Game Mode for Tizen 9/10 safety, zero personal data in reports) + 10-line `probe/INSTRUCTIONS.txt`.
- `tizen/` + `tools/{build,icon,wgt,verify-wgt}.mjs` — deterministic, dependency-free `.wgt` (ZIP) packager and verifier.
- `app/tizen-bridge.js` — Tizen remote key registration, Back (`keyCode 10009`), host address validation, and runtime capability checks.
- `tests/` — packager tests, compiled `.wasm` RTP+FEC video playback tests (Node + headless Chromium), compiled `.wasm` PIN pairing + `/serverinfo` + `/applist` + `/launch` + RTSP test against the Rubylight host test server, and probe `.wgt` test.

## Build and test

```sh
# 1. Build the Rust WebAssembly engine (wasm32-wasip1, WebAssembly 1.0 MVP)
(cd client/tizen/wasm && RUSTC_BOOTSTRAP=0 cargo build -j 4 --target wasm32-wasip1 --release)
# Native Rust unit tests for EMSS config & video pipeline:
(cd client/tizen/wasm && cargo test -j 4 --lib)

# 2. Build packages and run JS + Chromium tests
cd client/tizen
npm run icon          # regenerate tizen/icon.png
npm run build         # writes build/nightjar-tizen-0.0.1.wgt (unsigned shell)
npm run build:probe   # writes build/nightjar-tizen-probe-0.1.0.wgt (unsigned 2-min probe)
npm run verify        # verify the built .wgt
npm test              # packager, WASM video playback, probe, and Chromium tests
# Full end-to-end pairing + RTSP against our Rubylight host test server:
cargo build -j 4 -p rubylight-interop-tests --example tizen_test_host
node --test tests/wasm-pair-connect.test.mjs
```

To package a built `/play` bundle instead of the shell:

```sh
node tools/build.mjs --dist ../../rust/web/dist/play --version 0.1.0
```

## Install on a TV (Developer Mode)

1. On the TV, open **Apps → Apps Settings**, enter `12345` with the remote, turn **Developer Mode** on, enter your PC's IP address, and reboot the TV.
2. Obtain the TV's DUID with `sdb shell 0 getduid` (Samsung TVs from 2023 onward require a distributor certificate listing each TV's DUID).
3. Sign the unsigned `.wgt` for that DUID using Apps2Samsung or the Tizen CLI container, then install and launch via SDB.

## Known limits (not yet verified on a Samsung TV)

- Not tested on a physical Samsung TV.
- Samsung's public TV emulator is not run in CI/dev here (it requires a Samsung account sign-in for certificates and does not provide the hardware TV video decoder).
- Host discovery over UDP 8000 is not available to pure Tizen web apps; users enter a host IP/hostname.
- WebRTC `multiopus` 5.1, HDR10, and 4K120 hardware decode on Tizen remain unverified pending a physical TV run.
