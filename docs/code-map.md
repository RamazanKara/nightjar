# Code map

[Nightjar docs](index.md) › [For developers](index.md#for-developers) · [Building](building.md) · [Features](features.md)

What Nightjar's source doesn't tell by itself: where to start, which test is the narrowest, what goes together and what went wrong before. It is written for people and coding agents changing the client. What a file does stands in its own header.

Nightjar is developed inside the [Rubylight](https://github.com/RamazanKara/Rubylight) repository, in its `client` folder, and mirrored from there. That repository's `tools/code_map.py` searches the source: `find <what it does>` names the files to start with, `index <folder>` prints each file's header sentence, `with <file>` lists what changed in the same commits, `hot <folder>` where the fixes were. Its `check` verifies the paths and names on this page, so correct the page in the change that moves the code.

## Crates

All Rust is one Cargo workspace in `protocol/`.

| Crate | Folder | Holds |
| --- | --- | --- |
| `rubylight-protocol`, `rubylight-wire`, `rubylight-native-api`, `rubylight-traverse` | `protocol/{core,wire,native-api,traverse}/` | Shared with the host: wire formats (`no_std`, every message id in [`ids.rs`](../protocol/core/src/ids.rs)), codecs and packet crypto with the [GF(2^16) engine](../protocol/wire/src/fec/engine.rs), the types of the native API, and reaching a PC from outside its network. |
| `nightjar-core` | `protocol/client/` | The streaming engine: pairing and HTTPS, RTSP, control, video and audio receive, input, USB forwarding, finding and waking PCs, the stores for PCs, identity and PIN, the library across PCs, updates. Workstation's channels are the `work_*.rs` files, led by the [Work channel loop](../protocol/client/src/work_connection.rs); [how to drive them](https://github.com/RamazanKara/Rubylight/blob/main/docs/designs/00-protocol-reservations.md#private-work-controller-bindings). |
| `nightjar-policy` | `protocol/policy/` | Decisions without I/O or a clock, one file per subject. The settings catalog is `settings.toml`; what a host can do is `http/capabilities.rs`; pictures are paced by `video_pacing.rs`, `vsync.rs`, `source_beat.rs` (a game slower than the screen), `video_queue.rs` and `reanchor_gate.rs`; what the PC does for a game slower than the stream is `slower_games.rs`. |
| `nightjar-desktop-{config,ui,media,usb}`, `nightjar-desktop` | `protocol/desktop*/` | Settings, texts and plain state types (`-config`); pages in egui that only draw and return commands (`-ui`); SDL3, FFmpeg, decoders, presentation and gamepads (`-media`); USB through libusb (`-usb`); the thin program for Windows, Linux, macOS, iOS and tvOS. macOS's root helper is built from `-usb` alone, so that it loads no SDL or FFmpeg. |
| `nightjar-android` | `protocol/android/` | `libnightjar_core.so`, the JNI side of the Android app's engine. |
| `nightjar-webos` | `protocol/webos/` | The LG TV app: the desktop's pages on OpenGL ES, SDL-webOS and the TV's NDL DirectMedia ([Nightjar on LG webOS TVs](webos.md)). |
| `rubylight-protocol-ffi`, `nightjar-cli` | `protocol/ffi/`, `protocol/cli/` | A C interface to `rubylight-protocol`, and a headless client for tests. |

A feature lands in both apps in one change. What they share goes into `nightjar-policy` or `nightjar-core`; an app only draws it and binds it to its platform.

Most features keep one name everywhere: `quick_suspend`, `dvr`, `party_audio`, `launch_curtain`, `hub_sync`, `wake_relay`, `invite`, `away` (playing from outside the home network), `game_info` or `frame_warp` finds the message, the engine's part, both apps and the tests (`QuickSuspend` in Java).

## A stream in the engine

| Step | Where |
| --- | --- |
| Find and pair a PC, list apps, launch | `protocol/client/src/http/` and, shared by the apps, `protocol/client/src/connect/`; what the host offers is [`Feature`, `HostCapabilities`](../protocol/policy/src/http/capabilities.rs) |
| RTSP | `protocol/client/src/rtsp/`, `protocol/client/src/sdp.rs` |
| Control | `protocol/client/src/control/`: `session.rs` is the state machine without a socket, `driver.rs` runs it on ENet, `messages.rs` and `events.rs` are what is sent and received |
| Start | `protocol/client/src/session/mod.rs`, which also defines the [`VideoDecoder`](../protocol/client/src/session/mod.rs) an app implements |
| Video | `binding/video/`, led by `binding/video/MediaCodecDecoderRenderer.java` (callback mode [`MediaCodecAsyncMode`](../app/src/main/java/com/limelight/binding/video/MediaCodecAsyncMode.java), cadence after a reconnect [`PacingCadenceGuard`](../app/src/main/java/com/limelight/binding/video/PacingCadenceGuard.java), battery and heat `binding/video/PowerMonitor.java`); PyroWave `binding/video/PyroWaveDecoderRenderer.java`, Vulkan `binding/video/VulkanRendererBridge.java`, GPU driver packs `binding/video/GpuDriverStore.java`, 3D LUT `binding/video/MediaCodecColorLut.java` |
| Audio | `protocol/client/src/audio/`, `protocol/client/src/session/audio.rs` |
| Input | `protocol/client/src/input/`; `input/queue/repeat.rs` repeats what the host has not confirmed (0x5554), with both ends in `protocol/core/src/input_repeat.rs`: test `cargo --client -- nextest run -p rubylight-protocol -p nightjar-core -E 'test(repeat) + test(input_loss)'` |
| Native API, files | `protocol/client/src/http/native.rs`, one `native_*.rs` per feature beside it |

One PC can answer under several addresses and services: `protocol/policy/src/hosts/record.rs` checks the local key and the reported server ID, `protocol/client/src/hosts/siblings.rs` puts them together for every app (tests: `tests_siblings.rs` beside it, `protocol/desktop/src/hosts/tests/services.rs`).

The library is merged and filtered in [policy](../protocol/policy/src/console/), cached by [`nightjar-core`](../protocol/client/src/console/repo.rs) and drawn by the [desktop](../protocol/desktop-ui/src/console.rs) and Android. The [reader](../protocol/policy/src/http/native_types.rs) and [writer](../protocol/policy/src/http/library_json.rs) keep a game's details across Android and the disk cache. From the Rubylight root: `python3 tools/dev.py check --local --paths client/protocol/policy/src/console client/protocol/client/src/console client/protocol/desktop-ui/src/console.rs`.

## The desktop app

| Part | Start (`protocol/desktop*/src/`) | Good to know |
| --- | --- | --- |
| Program and command line | `desktop/src/main.rs` (`App` and its loop), `desktop/src/cli.rs` | `nightjar json` ([JSON for other programs](json-interface.md)) asks open windows through `desktop/src/control_channel.rs`. |
| What the app does | `desktop/src/app/launcher.rs` (events, frames), `desktop/src/app/command.rs` (what the pages ask for), `desktop/src/app/launch.rs`, `desktop/src/app/session.rs` | One worker per task on PCs in `desktop/src/hosts.rs` and `hosts/`, their results come back as events. |
| Pages | `desktop-ui/src/ui/home.rs`, `desktop-ui/src/ui/settings.rs`, `desktop-ui/src/theme/obsidian_ruby.rs` (colours) | Shared by every page in `desktop-ui/src/ui/`: sizes `frame.rs`, bar, titles and way back `chrome/`, the art behind `stage/`, rows and buttons `widgets/`, covers and lists `covers.rs`. `tests.rs` there draws pages without a window. Interface size: `viewport_scale.rs`. |
| Choose picture | `desktop-ui/src/cover_choice.rs` (what it asks SteamGridDB and holds), `desktop-ui/src/ui/dialogs/picture_dialog.rs`, `desktop/src/pictures.rs` (loads and keeps the picture) | The choices are `client/src/console/pictures.rs`, for Android too; `desktop/src/hosts/chosen.rs` shows them. Tests: `-p nightjar-desktop-ui -p nightjar-desktop -p nightjar-core -E 'test(pictures) + test(picture_tests) + test(cover_choice) + test(chosen)'`. |
| Control Center, over a stream | `desktop-ui/src/ui/control_center.rs`, `desktop-ui/src/stream_menu.rs`, `desktop/src/app/control_center.rs` | What it offers is `nightjar_policy::control_center`, for Android too. Tests: `control_center::tests`, `ui::stream_hud::tests`, `menu_style::tests`, `ui::doctor_card::tests`, `stream::doctor_v2::tests`. |
| Split screen | `policy/src/split_screen.rs` (the rules both clients share), `desktop/src/app/split.rs` (the second side, its controllers and start), `desktop/src/app/split/aftermath.rs` (what each side does when one ends), `desktop-media/src/stream/split.rs` (a side drawn into its half), `desktop-ui/src/ui/split_screen.rs` and `desktop-ui/src/ui/split_screen/setup.rs` (the pages) | Android: `GameSplitSide` (a side's stream in its own process), `SplitSide` (its link to the other), `SplitScreenService` (who plays where), `SplitScreenSetup`. How it works: [Split screen](split-screen.md). Tests: `split_screen::tests` (policy), `split::aftermath::tests`, `stream::split::tests`, `split_screen_tests` (UI), `SplitScreenTest`. |
| Glass | `desktop-ui/src/live_glass.rs`, `desktop-ui/src/ui/glass.rs`, `desktop/src/live_glass.rs` (the SDL chain) | A crash guard and a speed probe decide whether it runs; the result is kept in `glass_probe.txt`. |
| Stream | `desktop-media/src/stream/mod.rs`, `desktop-media/src/stream/pipeline.rs` (pictures, decoder order), `desktop-media/src/stream/present/pacer.rs` (when a picture is shown) | One file per feature in `stream/`, such as `software_badge.rs`: the notice that a stream is decoded in software. |
| Frame generation on the device | `client/src/frame_gen.rs` (the contract and the test pictures), `client/src/frame_gen/repeats.rs` (which pictures the PC sent again), `desktop-media/src/frame_gen/` (the shaders of every platform); the stream menu's row: `desktop/src/app/control_center/pages.rs`, Android `app/src/main/java/com/limelight/GameDeviceFrameGeneration.java` | The design: number 42 of Rubylight's designs. After a change to `passes.hlsl`, `moved.hlsl` or `draw.hlsl` run `frame_gen/generate.py`. |
| Frame generation on the desktop | `desktop-media/src/stream/frame_gen/timing.rs` (which refresh is free), `desktop-media/src/stream/frame_gen/guard.rs` (cost and fallback), `desktop-media/src/stream/frame_gen/presenting.rs` (from one present to the next), `desktop-media/src/stream/frame_gen/platform.rs` (the render loop's calls and what a renderer brings), `desktop-media/src/stream/frame_gen/setting.rs` (the choice in a running stream and the pacings it rests with), `desktop-media/src/stream/frame_gen/linux.rs` with `desktop-media/src/stream/frame_gen/sdl_gpu.rs` (the Vulkan renderer) | Tests: `nextest -p nightjar-desktop-media -E 'test(frame_gen)'`, on a Vulkan device with `--run-ignored all` |
| Frame generation on Windows, the drivers' searches | `desktop-media/src/stream/frame_gen_d3d11.rs` (the Direct3D 11 presenter), `desktop-media/src/motion_search.rs` (Direct3D 12's and NVIDIA's searches, for Linux too) | Tests: `test(frame_gen_d3d11)` and `test(motion_search)`; NVIDIA's rules run against a fake driver. |
| Decoders | `desktop-media/src/media.rs` (FFmpeg), `desktop-media/src/native_decode.rs` (own parsers with Vulkan, D3D12VA, VA-API, V4L2), `desktop-media/src/vulkan_video.rs` | Kept for a reconnect: `stream/decoder_cache.rs`. |
| Controllers, USB | `desktop-media/src/gamepad.rs`, `desktop-media/src/usb.rs` | A controller forwarded over USB pauses as a gamepad (`usb_arbitration.rs`). Each controller that connects, and a joystick SDL has no layout for, gets a log line (`gamepad/arrival.rs`). When the gyro counts is decided once for every app in `policy/src/controller/gyro_button.rs`. |
| Windows only | `desktop-media/src/stream/d3d11.rs`, `desktop-media/src/stream/direct.rs` | |
| Linux only | `desktop-media/src/dmabuf.rs`, `desktop-media/src/stream/wl_scanout.rs`, `desktop-media/src/stream/steamos_vrr/`, `desktop-media/src/kms/` with `desktop-media/src/stream/kms_scanout.rs` | `kms` is output without a desktop session. |
| macOS and iOS | `desktop-media/src/metal/`, `desktop-media/src/stream/macos_metal_present.rs`, `desktop-media/src/ios_bridge.rs` | Packages: `desktop/package-macos.py`, `desktop/package-ios.py` ([Nightjar on iOS and iPadOS](ios.md)). iOS keyboard: `nightjar-desktop-media` tests matching `stream::text_field`, `stream::mobile_runtime` and `stream::touch`. |
| Frame generation on Apple | `desktop-media/src/stream/frame_gen_apple.rs` (the stream's side), `desktop-media/src/stream/frame_gen_metal.rs` (which pass reads what) with `desktop-media/src/stream/frame_gen_metal/native.rs` and `frame_gen_metal.m` (Metal), `desktop-media/src/stream/frame_gen_vt.rs` and `.m` (VideoToolbox's search), `desktop-media/src/stream/macos_metal_present/fill.rs` (which refresh is free), `desktop-media/src/stream/present/moved_buffer.rs` (the picture swapped in) | `nightjar-desktop-media` tests matching `frame_gen` and `macos_metal_present::fill`; the ones that search and draw run on a Mac only and print each search's score and time. Shaders: `desktop-media/src/metal/generate.py` for `frame_gen_planes.hlsl`. |
| [Apple TV](tvos.md) | `desktop-ui/src/ui/settings/tv.rs`, `desktop/src/gui.rs` (Siri Remote), `desktop/src/startup.rs` (Keychain, preferences) | `desktop/package-ios.py --tvos`, `desktop-media/ios-deps.sh`. Check `desktop/tests/config_backup.rs` and `desktop/tests/test_package_ios.py`. |
| Settings, texts | `desktop-config/src/config.rs`, `desktop-config/src/strings.rs` | Several windows write the same files, a launcher and a stream started from Steam for example: save through `desktop-config/src/config/files.rs`, which merges only what this window changed (`merge.rs`; tests `config::tests::windows`). The words around a host's error: `desktop-config/src/host_error.rs`. |
| Stream tips | `native-api/src/advice.rs` (the rules, shared with the PC), `desktop/src/app/tips.rs` | A stream's record is `policy/src/advice.rs`, the change and its undo `desktop-config/src/tips.rs`. Test `-p rubylight-native-api -E 'test(advice::)'`. |
| AI troubleshooting, computer use | `desktop/src/assist.rs` (consent, answers, names taken out), `desktop/src/mcp_bridge.rs` (the local pipe or socket) | What an assistant may suggest: `desktop-config/src/assist.rs`. Tests: `cargo nextest run -p nightjar-desktop -p nightjar-desktop-config -E 'test(assist)'`. |
| Steam Deck plugin | `decky/main.py`, `decky/src/` | Package `decky/package_plugin.py`, listing `decky/DECKYHUB.md`, tests `decky/tests/`. |

`cfg(unix)` includes macOS: Linux-only code takes `target_os = "linux"`. A changed shader `.spv` needs its Metal translation from `protocol/desktop-media/src/metal/generate.py`.

## The Android app

Gradle builds one module, `app/`. Its task [`buildRustEngine`](../app/build.gradle) builds `nightjar-android` for each Android ABI, and `buildHostNightjarCore` builds the host library (`hostNativeLibs`) on `java.library.path` so unit tests run directly against real `nightjar_core` without JNI shims.

A stream and the shared JSON models run on the Rust engine, `nightjar-core`, through pure-JDK JNI holders in `app/src/main/java/com/limelight/nvstream/jni/`, one per subject ([`NightjarJni`](../app/src/main/java/com/limelight/nvstream/jni/NightjarJni.java), [`NightjarPolicyJni`](../app/src/main/java/com/limelight/nvstream/jni/NightjarPolicyJni.java), `NightjarHttpJni` and so on; [`NightjarSessionJni`](../app/src/main/java/com/limelight/nvstream/jni/NightjarSessionJni.java) is kept out of Robolectric's sandbox by `NightjarAndroidConfigurer`), backed by a file of the same subject in `protocol/android/src/`. [`RustBridge`](../app/src/main/java/com/limelight/nvstream/jni/RustBridge.java) delegates stream natives there and binds `MoonBridge` callbacks (`protocol/android/src/bridge.rs`) on stream start, so decoders and input see one interface. [`StreamEngine`](../app/src/main/java/com/limelight/nvstream/jni/StreamEngine.java) records the engine and why a stream could not start. `libmoonlight-core.so` (`app/src/main/jni/moonlight-core/`) serves AAudio output, DualSense USB audio, haptics, the microphone and the controller-type tables; it does not stream.

| Part | Start (`app/src/main/java/com/limelight/`) | Good to know |
| --- | --- | --- |
| Stream | `Game.java` and the `Game*.java` files beside it | The connection is `nvstream/NvConnection.java`. |
| Control Center | `ui/StreamMenu.java` (what it offers), `ui/ControlCenterDock.java` (window, keys), `ui/ControlCenterPage.java` | Tests `ControlCenter*Test`, `StreamMenu*Test`, `StreamDoctorControllerTest`. |
| Video | `binding/video/MediaCodecDecoderRenderer.java` | PyroWave: `binding/video/PyroWaveDecoderRenderer.java`; own GPU drivers: `binding/video/GpuDriverStore.java`. |
| Input, audio | `binding/input/ControllerHandler.java`, `binding/audio/AndroidAudioRenderer.java` | USB and Bluetooth controllers `binding/input/driver/`, on-screen controller `binding/input/pad/`, the touch zone that turns the gyro on `binding/input/TouchGyroSensor.java`, USB forwarding `binding/usb/`. |
| Controller Studio | `ui/ControllerStudioCardView.java`, `preferences/ControllerTestActivity.java`, `preferences/ControllerTestMode.java` (who has the controller during a test) | Tests `ControllerLiveTest`, `ControllerTestFromStudioTest`. |
| Rumble over GameSir's second USB interface | `binding/input/haptics/GameSirHidRumbleSink.java`, `binding/input/haptics/GameSirRumbleChoice.java`, `preferences/ControllerRumbleTrial.java` | Tests `GameSirHidRumbleSinkTest`, `GameSirRumbleTrialTest`. |
| Vibration of wired Xbox controllers | `binding/input/driver/WiredXboxRumble.java` (which ones, and the answer), `binding/input/driver/WiredXboxReturn.java` (back to Android), `GameXboxRumbleQuestion.java` | Tests `WiredXboxRumbleTest`, `GameXboxRumbleQuestionTest`, `ControllerTestWiredXboxTest`. |
| Vibration frames for the Razer Kishi (interface 4): game vibration and DualSense haptics | `binding/input/haptics/KishiFrameHapticsSink.java`, `binding/input/haptics/KishiFrames.java`, opened by `binding/input/haptics/UsbWaveformCompanion.java` | Test `KishiFrameHapticsTest`. |
| Settings | `preferences/PreferenceConfiguration.java`, `preferences/StreamSettings.java` (the page), `preferences/HostStreamSettings.java` (per PC) | Backup and folder sync `backup/ClientBackupManager.java`, [touch presets](sharing.md#move-saved-touch-presets-between-android-devices) `backup/TouchPresetTransfer.java`. Tests `PreviewGeometryTest`, `SettingsPreviewCardTest`, `PresetChipsTest`, `TouchPresetTransferTest`, `PresetPcTransferTest`. |
| Home, PCs, library | `console/ConsoleHomeAdapter.java` (shelves), `console/HomeHero.java`, `computers/` | Test [HomeStageTest](../app/src/test/java/com/limelight/console/HomeStageTest.java). |
| Choose picture | `console/PictureSheet.java` (the sheet), `console/CoverSearch.java` (asks SteamGridDB), `console/CoverPicture.java` (a picture as it is kept) | The choices are `nightjar-core`'s, as on the computer; their JNI side is `protocol/android/src/console/pictures_jni.rs`. Tests `PictureSheetTest`, `PictureChoiceTest`, `CoverPictureTest`, `ConsoleStoresTest`. |
| Wi-Fi during a stream | `utils/WifiDiagnostics.java` (the link), `utils/WifiDirectListening.java` (a TV that listens for other devices) | Late pictures `utils/LateFrames.java`. Tests `WifiFactsTest`, `WifiDirectListeningTest`, `LateFramesTest`. |
| Stream tips | `tips/StreamTips.java`, `tips/TipCard.java` | Decided in `protocol/android/src/advice.rs` with its `advice_contract.json`. Tests `TipCallsTest`, `StreamTipsTest`, `GameStreamTipsTest`. |
| PIN lock, updates, native API, files | `pin/`, `update/`, `nativeapi/`, `files/` | Thin layers over `nightjar_core` and `nightjar_policy`; their JNI side has the same names in `protocol/android/src/`. |
| Workstation | `workstation/WorkSessionController.java`, `workstation/WorkHostState.java`, copied text `workstation/WorkClipboardLeftovers.java` | Rust side `protocol/android/src/work_session.rs`, `protocol/android/src/workspaces.rs`. |

Native code beside the engines, in `app/src/main/jni/`: `pyrowave-renderer/`, `vulkan/`, `adrenotools/` (shared arm64 custom Vulkan loader for Adreno and Mali), `window-dataspace/`, `frame_gen/`.

Frame generation (pictures predicted between the stream's, [design](https://github.com/RamazanKara/Rubylight/blob/main/docs/designs/42-frame-generation.md)) in `frame_gen/`: `vulkan_frame_gen*.cpp` runs it for a renderer (setup, cost, another search during the stream), `search_plan.h` says which search is tried next and at which size for what the person asked for, `self_test.*` checks a search before it is used, `work_timer.h` times the work on a GPU without time stamps, `qcom_motion.*` is Qualcomm's own search, on the decoder's buffers or (PyroWave) on luma drawn into shared ones, `schedule.h` says which refresh gets a predicted picture and which picture the PC sent again (a game slower than the stream). Who draws: `vulkan/vulkan_renderer_frame_gen.cpp` for MediaCodec, `pyrowave-renderer/pyrowave_frame_gen.*` with `frame_gen_fill.h` for PyroWave. Java side: `binding/video/DeviceFrameGeneration.java` (notices, overlay, heat). Tests `DeviceFrameGenerationTest`, `PyroWaveFrameGenerationWiringTest`, native `frame_gen_schedule`, `frame_gen_search_plan`, `frame_gen_spirv_groups`, `frame_gen_vulkan` (on a fake GPU: what is freed when, slow work), `pyrowave_frame_gen_fill`, `pyrowave_schedule`.

## The webOS app

A native app for LG TVs on webOS 4 and later, built for the TV's 32-bit ARM userland (`armv7-unknown-linux-gnueabi`, linked with zig) by `protocol/build-webos.sh` and packaged as an `.ipk` by `scripts/package-webos.py`; `scripts/check_webos_package.py` checks the finished package. It draws the desktop's interface (`nightjar-desktop-ui`) with the desktop's settings catalog (`nightjar-desktop-config`), and uses `nightjar-core`'s `HostManager`, pairing and launch flow as Android does.

Start in `protocol/webos/src/main.rs` and `protocol/webos/src/app.rs`, a stream in `protocol/webos/src/stream.rs`. What its files' headers don't say:

- The desktop's page runs with `tv` set, which leaves out the settings listed in [tv.rs](../protocol/desktop-ui/src/ui/settings/tv.rs).
- webOS 5 and later play through NDL's v2 calls, webOS 4 through v1 ([ndl.rs](../protocol/webos/src/ndl.rs)) with a picture size the TV itself names ([decoder_limit.rs](../protocol/webos/src/decoder_limit.rs)).
- SDL-webOS 2.30.12 comes in the package's lib/backports folder and is opened at run time, else the TV's own SDL2 is.
- Over a stream the window is cleared transparent, so that the TV's video plane shows.
- `HostManager`'s background polls pause while connecting and streaming.
- Settings and logs are in `/media/developer/temp/nightjar` or the first folder the TV lets it write to.

## Checklists

- **A setting**: [add-setting](https://github.com/RamazanKara/Rubylight/blob/main/.agents/skills/add-setting/SKILL.md)
- **A control message**: [add-control-message](https://github.com/RamazanKara/Rubylight/blob/main/.agents/skills/add-control-message/SKILL.md)

A decision both apps make goes into `protocol/policy/src/`.

### A feature that needs the host

Add it to [`Feature`](../protocol/policy/src/http/capabilities.rs) with the evidence that proves it (a serverinfo field, a DESCRIBE line, a native API capability merged by [`with_native`](../protocol/policy/src/http/capabilities.rs)), and to the Java [`HostCapabilities`](../app/src/main/java/com/limelight/nvstream/http/HostCapabilities.java). Both read the recorded replies in `app/src/test/resources/protocol/capabilities/`, checked by `protocol/client/tests/capabilities_contract.rs`. Gate on the feature, never on a host's name.

## The narrowest test

| Change | Test |
| --- | --- |
| Engine | `cargo test -p nightjar-core` in `protocol/`. `protocol/client/tests/` runs standalone loopback and native API tests (`session_loopback.rs`, `control_loopback.rs`, `http_api.rs`; `enet_outage.rs` for ENet resends in a network dropout, in virtual time), while host interop tests run from `tests/interop/` in the root workspace. |
| Bytes from the network | The property tests `protocol/core/src/fuzz.rs`, `protocol/client/src/fuzz_tests.rs` and the `fuzz_tests.rs` under `http/` and `rtsp/`. `PROPTEST_CASES` raises the count. |
| Same bytes as the classic C engine for audio, video and FEC | `cargo test -p nightjar-core --test golden_media` (digests recorded from it in `protocol/client/tests/golden/golden.txt`) |
| A policy | Its module tests, and recorded traces under `protocol/policy/tests/traces/` replayed by `protocol/policy/tests/traces.rs` |
| Desktop UI | `protocol/desktop-ui/src/ui/tests.rs` draws pages and dialogs without a window; `protocol/desktop-ui/src/shot.rs` rasterises them for screenshots. |
| Android | `gradlew :app:testDebugUnitTest --tests <class>` (JUnit and Robolectric, under `app/src/test/java/`). The unit tests do not compile the JNI code: `gradlew :app:externalNativeBuildDebug` does. `scripts/test-native.sh` runs the native C tests, `scripts/emulator-smoke.py` drives the app on an emulator. |
| Documentation | `node scripts/check-doc-links.mjs`, and `scripts/generate-settings.py` leaving `docs/settings.md` unchanged |

[Building](building.md) has the toolchains each of these needs.

## What has gone wrong before

The fix history repeats a few shapes. Check a change against them before calling it done.

- **One app only.** A setting, a text or a behaviour that reached Android or desktop and not the other. `with` on the file you changed shows what the other side touched last time.
- **One language only.** A new text needs an entry in every `protocol/desktop-config/src/strings/<code>.jsonl` and every translated Android topic XML (`app/src/main/res/values*/strings_*.xml`; use `python tools/i18n.py apply` and `check`).
- **Gated by name or model.** A feature follows what the host announced and what the device's decoder reports at run time, not a host brand, a vendor or an Android version.
- **Recovery.** A reconnect, a network change or a stopped stream meets state the first launch set. The cases live in `protocol/desktop-media/src/stream/recovery.rs`, `protocol/policy/src/recovery.rs` and [`GameRecoveryTest`](../app/src/test/java/com/limelight/GameRecoveryTest.java).
- **Linux code compiled for macOS.** `cfg(unix)` is both; the macOS build runs only in CI.
