# Nightjar for Samsung TV (Tizen)

Standalone Samsung TV `.wgt` packager for Nightjar. Zero dependencies, outside all
Cargo/Gradle/Xcode workspaces and main CI.

## Current status (Slice 1)

This first slice provides:
- `tizen/config.xml` — public-privilege Tizen 8.0+ (`tv-samsung`) manifest with `use.game.mode=true`.
- `tools/icon.mjs` / `tizen/icon.png` — 512×423 PNG generated from Nightjar's ruby mark.
- `tools/wgt.mjs` — deterministic, dependency-free `.wgt` (ZIP) writer (`config.xml` first).
- `tools/build.mjs` — packages either the minimal bootstrap shell (`--shell`, default) or a built `rust/web/dist/play` (`--dist <dir>`), stripping `.map` files, rewriting `/play/` → `./`, and injecting `$WEBAPIS/webapis/webapis.js`.
- `tools/verify-wgt.mjs` — checks ZIP integrity, CRC-32, manifest fields, public-only privileges, PNG dimensions, `$WEBAPIS` tag, and absence of `.map` files or root-relative `/play/` references.
- `app/tizen-bridge.js` — Tizen remote key registration, Back (`keyCode 10009`), host address validation (`ws://<host>:8000/` or `wss://<host>:47991/play/signal`), and runtime capability checks.
- `tests/packager.test.mjs` and `tests/browser.test.mjs` — Node unit tests and a headless Chromium `file://` + mock-`ws://` test.

## Build and test

```sh
cd client/tizen
npm run icon          # regenerate tizen/icon.png
npm run build         # writes build/nightjar-tizen-0.0.1.wgt (unsigned shell slice)
npm run verify        # verify the built .wgt
npm test              # Node unit tests + headless Chromium file:// test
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
