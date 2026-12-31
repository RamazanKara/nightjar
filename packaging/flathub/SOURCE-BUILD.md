# Building Nightjar for Flathub: facts

Research for the person who writes the Flathub manifest, made with AI on 2026-12-22 against Nightjar 8.0.1 and the 26.08 SDK. It contains no manifest text, because Flathub [does not accept AI-assisted manifests](README.md#read-this-first-the-ai-rules). **No source build has been run**, so everything about building is read from the scripts and the SDK.

## Runtime and SDK

| | |
| --- | --- |
| Runtime and SDK | `org.freedesktop.Platform` and `org.freedesktop.Sdk`, 26.08. Our own bundle uses 25.08, for which the linter already reports a newer version |
| Rust | `org.freedesktop.Sdk.Extension.rust-stable` 26.08 has Rust 1.100.1; Nightjar needs 1.94, our releases use 1.98.1 |
| libclang | bindgen needs it at build time and the SDK has none: `org.freedesktop.Sdk.Extension.llvm23` 26.08, with `LIBCLANG_PATH` pointing to its `lib` folder |
| In the SDK already | CMake 4.4.5, Meson, Ninja, NASM 3.02, glslang, Opus 1.6.1, dav1d 1.5.4, libva, libdrm, FFmpeg 8.1.4 headers, and the Wayland, X11, PipeWire, PulseAudio, libdecor and udev headers SDL looks for |

## Sources

| Part | Source | Pinned by |
| --- | --- | --- |
| Nightjar | git `https://github.com/RamazanKara/nightjar.git`, tag and commit. v8.0.1 is `f3529006ec37e316d68bcd7471d651d3f10d382e` | the tag |
| SDL 3.4.20 | the submodule `protocol/vendor/sdl3-src/SDL`, commit `f00dc919ca35b9756316e86c4777392de442f9b2`; flatpak-builder fetches submodules of git sources. GitHub's source archives leave it out | the submodule |
| SDL patches | `protocol/vendor/sdl3-src/patches`; the crate's `build.rs` applies them to a copy, no extra step | Nightjar's tag |
| Crates | `cargo-sources.json`, below | `protocol/Cargo.lock` |
| libde265 1.1.3 | `https://github.com/strukturag/libde265/releases/download/v1.1.3/libde265-1.1.3.tar.gz`, SHA-256 `554228bd17788c99a7e63b37ab5634722190e6e2bf60c1dcb01cef328e133905` | `protocol/desktop-media/build.rs` |
| PyroWave | git `https://github.com/Themaister/pyrowave.git`, commit `a32b05e03d70826b19d4d11ff74fe166ed74371b`, no tag | `protocol/desktop-media/pyrowave-sdk.pin` |
| Granite, in PyroWave's `Granite` folder | git `https://github.com/Themaister/Granite`, commit `53090429539bf3404250d18fe58db971f0907c04` | PyroWave's `checkout_granite.sh` |
| volk, in Granite's `third_party/volk` | git `https://github.com/zeux/volk`, commit `47cddf7ed97b94118a08aacb548a411188e016cc` | Granite's submodule |
| Vulkan headers, in Granite's `third_party/khronos/vulkan-headers` | git `https://github.com/KhronosGroup/Vulkan-Headers`, commit `6802bb4733b63ed5efd3adb308a6c885ef180ea1` | Granite's submodule |
| PyroWave patches 0003 to 0006 | `app/src/main/jni/pyrowave-renderer/patches` in Nightjar | Nightjar's tag |
| PyroWave patch 0002 | only in the host's public repository: `https://raw.githubusercontent.com/RamazanKara/Rubylight/957ace5a9cdb14b5f39cffbe662f0df1dcb41caf/rust/codec-patches/pyrowave/0002-payload-data-444-sizing.patch`, SHA-256 `8a3c3e71ee6bd73d71ef4845aef5a7b9fe88249d8c97c9f58aa5c35f0fdd4d38` | `RUBYLIGHT_SHA` in `release.yml` |

Granite has about 20 submodules and PyroWave needs two. The linter refuses two git sources in the same folder, so each needs its own destination.

### Cargo crates

Flathub's generator reads only the lock file:

```sh
git clone --depth 1 https://github.com/flatpak/flatpak-builder-tools
uv run --no-project --with aiohttp --with tomlkit --with PyYAML \
  python flatpak-builder-tools/cargo/flatpak-cargo-generator.py protocol/Cargo.lock -o cargo-sources.json
```

Checked with the generator of 2026-10-25: 390 crates for v8.0.1, all from crates.io, about 210 KB. The workspace's own crates and the patched ones in `protocol/vendor` are path dependencies. They have no source in the lock file, the generator leaves them out, and Cargo takes them from the Nightjar checkout. At v8.0.1 the patched ones are `sdl3-src` and `rusty_enet`; later versions also have `rav1d` there, which v8.0.1 still takes from crates.io.

## Building

- **The whole repository is needed**, not only `protocol/`: the build scripts read the version from `app/build.gradle` and the code embeds clips from `app/src/main/assets`.
- **Run Cargo inside `protocol/`.** Cargo looks for `.cargo/config.toml` from the working directory, and `protocol/.cargo/config.toml` has flags without which the aarch64 build stops. Setting `RUSTFLAGS` replaces them, so do not set it.
- The generator's Cargo configuration lands in the module's `cargo` folder: `CARGO_HOME` has to point there.
- The release build is `cargo build --offline --locked --release -p nightjar-desktop`; the program is `protocol/target/release/nightjar`. It uses thin LTO with one codegen unit, which is slow. If Flathub's builders run out of time or memory, they can move the app to larger ones on request.
- **libde265** must be installed before Nightjar, as a static library. Without it `build.rs` tries to download it and fails offline. The CMake options are in `ffmpeg-deps-linux.sh`. `build.rs` finds it through pkg-config or `NIGHTJAR_LIBDE265_DIR`.
- **FFmpeg:** leave `NIGHTJAR_FFMPEG_DIR` unset, and `build.rs` takes the SDK's through pkg-config.
- **PyroWave:** `scripts/build-pyrowave-sdk.sh` clones its sources and cannot run offline. Its steps are: apply the patches in the pin's order, configure with `PYROWAVE_DEVEL` and `PYROWAVE_UTILS` off as a release build, build, install `libpyrowave-shared.so`.
- **Install layout:** Nightjar loads `libpyrowave-shared.so` from the folder its own program is in. Our bundle puts both in `/app/lib/nightjar` with a link in `/app/bin`; the link works because the program looks up its real path.
- **Data files** come from `protocol/desktop/packaging`: the desktop file, the metainfo and the icons in 16 to 512 pixels. USB helper, polkit policy and udev rules do nothing in a sandbox.
- **Licences** belong in `/app/share/licenses/io.github.ramazankara.nightjar`. `package-linux.sh` lists the notices we ship; add those of libde265, PyroWave, Granite and volk.

## What is prebuilt today

Our bundle repacks the release archive, so everything in it is prebuilt from Flathub's view.

| Part | From source on Flathub |
| --- | --- |
| `nightjar`, with SDL, libusb, OpenH264, ring, sonora and rav1d built in | Yes, from the checkout and the crates |
| libde265 (linked in) | Yes, own module |
| `libpyrowave-shared.so` | Yes, own module |
| FFmpeg 9.0.2 with our V4L2 patch | Not needed: the runtime has 8.1.4, below |
| dav1d | In the runtime |
| Gamescope layer probe | Yes, one C file, if the layer launcher is kept at all |

Generated files that stay prebuilt unless extra steps are added:

- Ten SPIR-V shaders (`protocol/desktop-media/src/*.spv`). Their HLSL sources lie beside them, most with the `glslangValidator` command in the header, and the SDK has glslang. Whether its version gives the same files is unchecked.
- PyroWave's `shaders/slangmosh.hpp`, compiled shaders its author commits, with the sources beside it.
- ring's `pregenerated` assembly, part of the published crate and used by every Rust program with ring.
- 31 Windows crates in `cargo-sources.json`, some with import libraries. Nothing on Linux uses them, but the generator cannot leave them out.

Nothing we ship is without source. A reviewer may still ask about the first two.

### The runtime's FFmpeg

`org.freedesktop.Platform` 26.08 has libavcodec 62.28 and libavutil 60.26 (FFmpeg 8.1.4). The base copy has no H.264 software decoder; the `codecs-extra` extension, which Flatpak installs with the runtime, replaces it with a full one. Its library names the VA-API, Vulkan and NVDEC paths for H.264, HEVC and AV1 and the V4L2 decoders for H.264 and HEVC, and libavutil links libdrm. The desktop README lists libavutil up to 60.26 as working with the Vulkan renderer.

**What is lost:** 10-bit HEVC through V4L2 on ARM boards and handhelds, which needs `ffmpeg-patches/0001-v4l2m2m-p010.patch`. Building FFmpeg 9.0.2 as a module would keep it, but `ffmpeg-decode-only.sh` downloads libde265 and needs changes for that.

**Untested:** a stream with this FFmpeg inside the 26.08 runtime.

## Permissions

The linter reports no error for any permission in our current template, so **no linter exception is needed**. Flathub's moderators judge permissions separately, and a clean linter run is no approval. The columns are facts for your own explanation, not text to paste.

| Permission | Used for | Narrower way | Suggestion |
| --- | --- | --- | --- |
| `--share=network`, `--share=ipc`, `--socket=wayland`, `--socket=fallback-x11`, `--socket=pulseaudio` | Streaming, discovery, wake-up, window, sound, microphone | None | Keep |
| `--device=all` | See below | `dri`, `input` and `usb` together miss hidraw and video nodes | Keep |
| `--talk-name=org.freedesktop.ScreenSaver` | Keeping the screen on | Already done: SDL 3.4.20 uses the Inhibit portal when it finds a sandbox (`SDL_dbus.c`, `SDL_DBus_ScreensaverInhibit`) | Drop, nothing lost. Check once that the screen stays on |
| `--filesystem=xdg-download` | Files received from the PC, and saved clips, which go there when no Videos folder is visible (`files.rs`, `page_hosts.rs`) | The file chooser portal, one dialog for each file or a folder chosen once. Not written | Keep; reviewers may ask for the portal |
| `--system-talk-name=org.freedesktop.login1` | Shut down, restart and sleep in the power menu (`power.rs`); muting the microphone and the sound while the session is locked (`session_lock.rs`) | None for power. The Inhibit portal can report the lock, not written | Hardest to defend. Without it the power menu has no entries, and **on a locked computer the microphone stays live** and the sound keeps playing. Move the lock to the portal before dropping it |
| `--system-talk-name=org.freedesktop.NetworkManager` | Reading Wi-Fi name, link speed and metered state (`network.rs`) | The network portal has the metered state only. Without NetworkManager the code reads `/sys/class/net`, which the sandbox shows | Can be dropped. Lost: Wi-Fi name, metered state, and hints that need them |
| `--system-talk-name=org.freedesktop.RealtimeKit1` | Priority of the stream threads | Already done: the Realtime portal is asked first (`priority/realtime.rs`) | Can be dropped. Lost only where the desktop has no Realtime portal |
| `--filesystem=xdg-run/gamescope-0` | HDR in Steam's Game Mode: the Vulkan layer talks to gamescope there | None. Another streaming app on Flathub has the same permission | Keep |
| `--filesystem=xdg-data/Steam/config/virtualgamepadinfo.txt:ro` | SDL reads which real controller is behind Steam's virtual one | None, it is one file, read-only | Keep. Without it controllers show as a generic pad in Game Mode |
| `--filesystem=~/.steam:ro` | Telling Steam whose controller layout to use, through the pipe it reads links from (`steam_layout.rs`) | None: `xdg-open` brings Steam to the front, and starts it | Drop with the setting **Use the game's Steam controller layout**, or keep. The folder also holds Steam's `registry.vdf` with the account's name, and a token for programs on this device. Nightjar reads neither |
| `--filesystem=xdg-data/Steam/…:ro`: `logs`, `controller_base`, `Steam Controller Configs` and the Workshop's layouts | Seeing which layout Steam loaded and whether it has gamepad buttons | None, all read-only | As the row above. Without them the setting falls back to the layout for Nightjar in every game |
| `--filesystem=xdg-run/nightjar-gr10-vrr:create` | Lock and 60-second pause of the BenQ GR10 dock recovery (`gr10_recovery.rs`), an opt-in for one dock | Flatpak shares `$XDG_RUNTIME_DIR/app/<app ID>` between runs of the same app without a permission. Needs a small code change | Drop. Until the change, the pause is forgotten when Nightjar closes |
| `--filesystem=host-os:ro` | Loading SteamOS's own gamescope Vulkan layer into the sandbox (`nightjar-gamescope-launcher.sh`) | The Flathub extension `org.freedesktop.Platform.VulkanLayer.gamescope`, 26.08, both architectures | Drop, see below |
| `--env=XDG_DATA_DIRS=…` | Finding that extension's layer | The 26.08 Vulkan loader already names `/usr/lib/extensions/vulkan/share` in its search paths | Probably not needed; check in Game Mode |
| `--unset-env=LIBVA_DRIVER_NAME`, `--unset-env=LIBVA_DRIVERS_PATH` | Host values name drivers the sandbox lacks | None | Keep |

**`--device=all`.** The narrower classes cover the GPU (`dri`), gamepads (`input`) and USB forwarding (`usb`). They miss:

- `/dev/hidraw*`: DualSense triggers, lightbar and haptics, the Steam Controller (2026), the Steam Deck's gyro, trackpads and grips, and security keys;
- `/dev/video*`: hardware decoding on ARM boards.

The USB portal could replace direct access for forwarding, one device at a time, but not for hidraw. The conditional forms the linter allows fall back to `all` on older Flatpak versions and do not add hidraw either.

**`--filesystem=host-os:ro`.** It exposes the host's `/usr` and loads a host library, on SteamOS 3.10 even with the host's C++ runtime preloaded. Flathub rejects "overly permissive configurations", so expect a no. Without it:

- HDR and variable refresh rate in Game Mode rely on the extension. People have to install it once, and its version can differ from SteamOS's gamescope.
- The launcher script, the probe and the layer file are not needed, which makes the package simpler.
- SteamOS detection keeps working: Flatpak shows `/run/host/os-release` without any permission.

None of this changes our own Flatpak, which keeps all its permissions.

## Checks

Run on 2026-12-22, `flatpak-builder-lint` 3.0.0.post937, `appstreamcli` 1.2.4:

| Check | Result |
| --- | --- |
| Linter, our current manifest template filled in for 8.0.1 | No errors. One warning: runtime 26.08 is available |
| Linter, metainfo | Passed |
| `appstreamcli validate --pedantic`, metainfo | Passed |
| `appstreamcli compose` with metainfo, desktop file and icons | Passed; all four screenshots were fetched and converted |
| `desktop-file-validate` | Valid, with a hint: more than one main category, so some menus may list Nightjar twice |
| Linter, Flathub manifest and `repo` | Not run, there is no manifest and no build |
