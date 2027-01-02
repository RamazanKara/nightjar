# Nightjar for macOS, Windows and Linux

Nightjar for macOS, Windows and Linux is the desktop edition of Nightjar: a Moonlight-protocol game-streaming client built on the same Rust engine (`nightjar-core`) as the Android app. It works with Sunshine, Apollo, Vibepollo, Rubylight and other Moonlight-compatible hosts; features beyond the standard protocol follow the capabilities each host reports.

The first half of this page covers installing and using the client; the second half covers building, packaging and the design. [Android and desktop](../../docs/CLIENT-PARITY.md) compares the two clients feature by feature.

## macOS

The Mac port shares the Rust launcher, pairing, library, audio and input code with the other desktop clients. FFmpeg
VideoToolbox decodes standard video into Metal-compatible buffers (`ffmpeg-patches/macos/`; stock FFmpeg asks for
OpenGL-compatible ones). SDL Metal imports NV12 and P010 Core Video surfaces, with a
mapped-plane fallback. The client probes HEVC and AV1 with fixtures before offering those formats.

![Home in Nightjar on a computer, with a running game, its Resume button and the games played last](../../docs/assets/readme/desktop-home.webp)

Use the **Open URLs** action in Shortcuts on Mac to open `rubylight://nightjar/pcs`, `rubylight://nightjar/games` or `rubylight://nightjar/continue`. Continue shows the most recent visible game on a paired PC. With no matching game it opens the start page. You still choose when to play.

Hot Corners can open Mission Control over a borderless stream, so turn them off while streaming or choose **Own Space** in Nightjar.

### Install

Each release gets a single universal disk image, `nightjar-desktop-<version>-macos-universal.dmg`,
some hours after its other packages,
for both Apple Silicon and Intel Macs running macOS 13 or later. Open the `.dmg` and drag
`Nightjar.app` into the `Applications` folder shortcut inside the disk image.

On Apple silicon, PyroWave decodes on the **GPU** through native Metal. If that can't start, the CPU
decodes and the stream says why. To choose the CPU, set **PyroWave decoder** in **Settings → Debug**.
Intel Macs use the CPU decoder.

The app has an ad-hoc signature and is not notarized by Apple, so macOS asks once before the first
start. On macOS 15 or later, open Nightjar, close the warning with **Done**, then choose **Open Anyway**
under **System Settings → Privacy & Security** and confirm. On macOS 13 and 14, Control-click the app,
choose **Open** and confirm. Alternatively, clear the download's quarantine flag in Terminal:

```sh
xattr -dr com.apple.quarantine /Applications/Nightjar.app
```

When a newer version is out, the launcher's notice has **Update now**: it downloads the release's
disk image, checks its size and SHA-256 against GitHub's release, copies the app out of it, replaces
`Nightjar.app` and starts the new version. Nightjar downloads the image itself, so macOS does not ask
again before that start. The app has to be where you can replace it: your own copy in a folder you
can write to, such as Applications for an administrator. A copy started from the disk image or from
the Downloads folder without having been moved, and a copy in a folder you cannot change, link to the
release page instead; there a newer version installs as the first one did, by replacing the app in
Applications. Until a later start removes it, the replaced app waits in a hidden folder beside the
new one. Settings and paired PCs stay in `~/Library/Application Support/Nightjar/`, where the
download waits in `update/` too. A Homebrew Cask template and generator for a
self-hosted tap (`RamazanKara/homebrew-tap`) live under
[`packaging/homebrew/`](../../packaging/homebrew/README.md).

### Build and run

Install the Xcode Command Line Tools, Rust 1.95 or newer and Python 3.9 or newer. To run against Homebrew libraries,
start from the repository root.

```sh
brew install pkg-config sdl3 ffmpeg opus
cd protocol
cargo run --locked -p nightjar-desktop
```

To build a Finder application, start from the repository root.

```sh
brew install cmake meson ninja pkg-config nasm
python3 protocol/desktop/package-macos.py
open protocol/target/release/Nightjar.app
```

The packager builds checksum-pinned SDL, Opus, dav1d and a decode-only FFmpeg, embeds their dylibs and
licenses, and verifies an ad-hoc signature. The first build downloads the sources. Later builds reuse
the Cargo target directory. The default deployment target is macOS 13.0 on the architecture of the
build Mac. Set `MACOSX_DEPLOYMENT_TARGET` to choose a newer minimum. The bundle can be moved to
Applications and carries its own media libraries. The release workflow adds `--pyrowave-metal` on Apple silicon
to build the native PyroWave decoder. The Intel build uses the command above.

### Build for an Intel Mac

An Intel Mac running macOS Ventura 13 or later uses the `x86_64` build. On an Apple Silicon build
Mac with Rust installed through rustup, add the Intel target first. NASM enables the optimized
Intel code in FFmpeg and dav1d.

```sh
rustup target add x86_64-apple-darwin
python3 protocol/desktop/package-macos.py --arch x86_64 --zip
```

The packager writes `Nightjar-<version>-macos-x86_64.zip` under
`protocol/target/x86_64-apple-darwin/release/`. It checks the executable and every bundled dylib
for the requested architecture and minimum OS. Copy the ZIP to the Intel Mac, double-click it and
move `Nightjar.app` to Applications. The receiving Mac needs only the app. Pair it as a new device
on the streaming host.

To build and check the universal disk image with the same decoder as the release, use
the Intel bundle above and build the Apple silicon bundle with `--pyrowave-metal`.

```sh
python3 protocol/desktop/package-macos.py --arch arm64 --pyrowave-metal
python3 protocol/desktop/package-macos-universal.py \
  --arm64 protocol/target/aarch64-apple-darwin/release/Nightjar.app \
  --x86_64 protocol/target/x86_64-apple-darwin/release/Nightjar.app \
  --out-dir protocol/target/universal/release
python3 protocol/desktop/tests/verify_macos_bundle.py --arch universal --pyrowave-metal \
  protocol/target/universal/release/Nightjar-<version>-macos-universal.dmg
```

### Connect to a PC

Allow Local Network access when macOS asks. Select a discovered PC or use **Add PC** with its LAN
address. Enter the displayed PIN on the host. If the library loads but launching returns HTTP 401,
open the host's device permissions and enable **Launch apps** for the paired Mac. Nightjar stores the pairing identity and settings in
`~/Library/Application Support/Nightjar/`. Microphone forwarding requires microphone access.
**Control + Option + Shift + Tab** opens the Control Center. **Control + Option + Shift + Q** leaves the stream.

FSR1, SGSR1, planar conversion, packed full chroma and PyroWave's Rust decoder use Metal fragment
shaders. With **GPU** selected on Apple silicon, PyroWave writes directly to the three textures
the renderer samples on the same Metal queue. The stream reports `PyroWave (Metal, zero-copy)`.
If the GPU probe or decoder startup fails, the stream uses the CPU and says why.
`nightjar --check-pyrowave <report>` checks the packaged GPU decoder without starting a stream.

HDR requires an HDR display and a compatible host. Live streaming has been
verified on Apple Silicon. The Metal and VideoToolbox
checks passed on Apple Silicon and on an Intel MacBook Pro with a Radeon Pro 560 running Ventura
13.7.8. The Intel Mac decoded HEVC Main and Main10. Its hardware probe declined AV1. Live HDR and
physical controllers still need hardware verification.
The launcher opens Core Audio when a stream starts, so pairing and browsing work while an audio device is unavailable.

For comparison on Apple silicon with macOS 26 or later, `package-macos.py --vulkan <prefix>
--pyrowave-sdk <folder>` still bundles Mesa's KosmicKrisp driver, the Vulkan loader and the
PyroWave Vulkan SDK. This path reads the decoded planes back into memory for the Metal renderer.

### MetalFX spatial upscaling

On macOS 13+, **Settings → Display & image → Image → Upscaling → MetalFX** appears when
Apple's device probe reports support. It scales hardware-decoded SDR NV12/P010 video
on the GPU, including 10-bit SDR. The existing FSR 1 and SGSR 1 options remain available;
bilinear remains the default. MetalFX controls its own sharpening.

The pass converts the decoder's IOSurface to RGB using the frame's color matrix and range,
runs the perceptual spatial scaler, then copies to an IOSurface from a ring of four, imported
by SDL's native Metal renderer. It performs no CPU pixel readback. It currently waits for the GPU before
handing the result to SDL. The statistics line's GPU time includes conversion, scaling and
the output copy; it is not total stream latency.

HDR, software decoding, BT.2020 SDR, Frame Warp, formats requiring SDL's GPU renderer (such as
PyroWave and packed chroma), and native-size or smaller outputs keep the existing presentation
path; the overlay's upscaling line names which.
Creation/submission failures fall back to bilinear for the stream. Intel device support must
be determined by the probe on the actual Mac; Apple Silicon support does not establish it.
HDR MetalFX color processing and low-bitrate game-image quality remain to be evaluated.
See [implementation and local measurements](../../docs/macos-metalfx.md).

### Verify on a Mac

Run these checks from `protocol/` with the development libraries installed. The macOS CI builds on
Apple Silicon and Intel, runs the headless suites and checks the relocated bundle's signature,
version and dylib references. The opt-in hardware check needs a Metal-capable display and a
VideoToolbox HEVC Main10 decoder. It compares pixels from native NV12 and P010 imports with their
mapped planes, then exercises FSR1, SGSR1, PyroWave and packed chroma.

For the native PyroWave check, set `NIGHTJAR_PYROWAVE_METAL=1` before running
`desktop-media/macos-deps.sh` and the hardware test below. Use the prefix the script
prints for `NIGHTJAR_FFMPEG_DIR` and its `lib/pkgconfig` for `PKG_CONFIG_PATH`.
The check compares 8- and 10-bit 4:2:0 and 4:4:4 with CPU decode, reuses the decoder
and switches to packed chroma on the same renderer.

```sh
cargo test --locked -p nightjar-desktop -p nightjar-core -p nightjar-policy
cargo test --locked --manifest-path core/Cargo.toml
cargo test --locked -p nightjar-desktop --features demo-library --test macos_video -- --ignored --nocapture
python3 desktop/tests/verify_macos_bundle.py target/release/Nightjar.app
```

The Metal check also compares MetalFX's 8-bit and 10-bit SDR output with decoded fixtures,
when supported. To compare larger frames, set `NIGHTJAR_METALFX_FIXTURE` to a local
single-frame Annex-B HEVC file without frame reordering while running the check. It warms up five iterations,
then measures 30 completed draws with synchronous readback for MetalFX, FSR 1 and SGSR 1,
and saves diagnostic BMPs in the system temporary directory. Those comparison times include
readback and are not live-stream latency; only MetalFX also reports GPU command time.

The last command uses a previously packaged release app. When checking an Intel cross-build on
Apple Silicon, add `--arch x86_64 --inspect-only` and supply the Intel app path. Run the same
check on the Intel Mac without `--inspect-only` to exercise native launch.

To update the Metal shaders after changing their SPIR-V inputs, run `python3 desktop-media/src/metal/generate.py /path/to/spirv-cross` from
`client/protocol/` with SPIRV-Cross tag `vulkan-sdk-1.4.321.0`. Commit the regenerated `.metal` files
alongside their inputs and run the hardware check.

## Installing

Every release carries these files. The installer and the packages contain the same build as the archives. The Windows setup files and `nightjar.exe` are signed by Open Source Developer Ramazan Kara. The Linux packages are unsigned; the macOS app has an ad-hoc signature and is not notarized, so macOS asks once before the first start ([Install](#install)).

| File | Install | Uninstall |
| --- | --- | --- |
| `nightjar-desktop-<version>-windows-x86_64-setup.exe` | Run it. It installs for the current user, without an administrator prompt, into `%LOCALAPPDATA%\Programs\Nightjar`, with a Start menu shortcut, an optional desktop shortcut and an entry in Apps & features. A newer setup updates in place and closes a running Nightjar first. | **Apps & features → Nightjar → Uninstall** removes the program folder, the shortcuts and the entry. |
| `nightjar-desktop-<version>-windows-x86_64.zip` | Unzip it anywhere and run `nightjar.exe`. | Delete the folder. |
| `nightjar-desktop-<version>-windows-arm64-setup.exe`, `…-windows-arm64.zip` | The same for ARM64 Windows (Snapdragon X and other Windows on Arm PCs), built natively for it. On such a PC the ARM64 setup replaces an x86_64 install in place, and an installed x86_64 Nightjar updates to it. | As above. |
| `nightjar-desktop-<version>-linux-x86_64.deb` | `sudo apt install ./nightjar-desktop-<version>-linux-x86_64.deb` (Debian 12, Ubuntu 22.04 and later) | `sudo apt remove nightjar` |
| `nightjar-desktop-<version>-linux-x86_64.rpm` | `sudo dnf install ./nightjar-desktop-<version>-linux-x86_64.rpm` (Fedora 36 and later) | `sudo dnf remove nightjar` |
| `nightjar-desktop-<version>-x86_64.flatpak` | `flatpak install --user nightjar-desktop-<version>-x86_64.flatpak` (the runtime comes from Flathub); to update, the same with `--reinstall`. For the Steam Deck, see [Steam Deck and Linux handhelds](../../docs/steam-deck.md). | `flatpak uninstall io.github.ramazankara.nightjar` |
| `nightjar-desktop-<version>-x86_64.AppImage` | Make it executable (`chmod +x`) and run it; nothing is installed. Without FUSE, run it with `--appimage-extract-and-run`. | Delete the file. |
| `nightjar-desktop-<version>-linux-x86_64.tar.gz` | Unpack it and run `./nightjar`. `share/` holds the desktop entry and icons, laid out as under `/usr/share`. | Delete the folder. |
| `nightjar-desktop-<version>-macos-universal.dmg` | Open the `.dmg` and drag `Nightjar.app` to Applications; works natively on both Apple Silicon and Intel Macs (macOS 13 and later). The app is not notarized: [allow it once](#install) on first start. Later versions install with **Update now** in the app. | If you approved USB devices, choose **Remove the USB helper** in the stream’s USB list first to clear approvals and uninstall the helper. Then move `Nightjar.app` to the Trash. |

The `.deb` and `.rpm` install the program in `/opt/nightjar`, `nightjar` in `/usr/bin`, and the desktop entry `io.github.ramazankara.nightjar.desktop`, the hicolor icons and the AppStream metadata in `/usr/share`. They require glibc 2.35 or newer, libopus, libva, libudev, and the ALSA, libX11 and libXext libraries without which SDL3 cannot start, and recommend the libraries SDL3 and PyroWave load at run time (Wayland, PulseAudio, PipeWire, Vulkan, a VA-API driver). The AppImage also carries libopus, plus libva, libva-drm and libdrm as fallbacks: its `AppRun` uses them only where the system has none, so an installed libva still finds the system's VA-API drivers (without one, decoding falls back to software, with a notice). ALSA and X11 come from the system.

Every Linux package also comes for ARM handhelds and boards, with `aarch64` in place of `x86_64` in its name.

Settings, paired PCs, controller layouts, app lists, cover art, logs, screenshots and exported statistics are stored in `%APPDATA%\Nightjar\config` on Windows, `~/.config/nightjar` on Linux or `~/Library/Application Support/Nightjar` on macOS, outside every install folder. **Settings → App → Save a backup** puts the settings and PCs into one file with a password, and **Restore a backup** brings them back, also on another computer. Updates never touch them, and uninstalling keeps them, except that the Windows uninstaller offers **Remove them too** (off unless ticked; `unins000.exe /VERYSILENT /REMOVESETTINGS` does the same silently). That option removes everything except the `screenshots` and `statistics` folders. On Linux, delete `~/.config/nightjar` by hand.

`nightjar --version` prints the version and exits without opening a window; on Windows it prints into the Command Prompt or PowerShell window it was started from.

## Using Nightjar

1. Start Nightjar on the same network as the PC. PCs found on the network appear automatically; otherwise choose **Add PC** and enter the address (`host`, `host:port` or an IPv6 address), or paste the pairing link from a Rubylight PC's QR code to add and pair it in one step.
2. Select the PC, choose **Pair** and enter the PIN that Nightjar shows in the host's web UI. With Moonlight on this computer, [its PCs can come over already paired](../../docs/pairing.md#from-moonlight).
3. Choose a game. **Ctrl+Alt+Shift+Tab**, or **Start+Back** on a controller, opens the [Control Center](../../docs/controls.md#the-control-center), a row along the bottom of the game with **Return to stream** in the middle and **More** opening its sections (which the triggers or **Ctrl+Tab** step through); **Ctrl+Alt+Shift+Q**, or **Leave**, leaves the stream.

<table>
<tr>
<td width="50%" valign="top"><img src="../../docs/assets/readme/desktop-settings.webp" alt="Settings on a computer, open at Quick settings, with the sections on the left and a search (demo data)"><br><sub><b>Settings you can find.</b> Sections on the left, a search that works with a controller, and every setting in plain words with a Reset beside each change.</sub></td>
<td width="50%" valign="top"><img src="../../docs/assets/shots/desktop-help.webp" alt="The Help page with getting started in three steps and the keyboard shortcuts in the launcher and in a stream (demo data)"><br><sub><b>Help built in.</b> F1 opens getting started, every keyboard shortcut, your controller's buttons and fixes for common problems.</sub></td>
</tr>
</table>

| Topic | Reference |
| --- | --- |
| Every setting, with defaults | [Settings: Nightjar for Windows and Linux](../../docs/settings.md#nightjar-for-windows-and-linux) |
| Keyboard shortcuts and controllers | [Controls: Nightjar for Windows and Linux](../../docs/controls.md#nightjar-for-windows-and-linux) |
| Problems and their fixes | [Troubleshooting: Nightjar for Windows and Linux](../../docs/TROUBLESHOOTING.md#nightjar-for-windows-and-linux) |
| Clipboard, files, shared folders and USB devices | [Sharing](../../docs/sharing.md) |
| Home, game pages, Quick Suspend and Instant Replay | [Home and the session menu](../../docs/console.md) |
| Playing away from home | [Play away from home](../../docs/remote-setup.md) |

**Files.** The log is `logs/nightjar.log` in the settings folder, with the previous run in `nightjar.prev.log`; **Settings → App → Logs → Open logs folder** opens it. Every line is redacted with the Android app's problem-report rules: saved PC names and addresses, other IP and MAC addresses, URLs, UUIDs, keys and PINs become marks such as `[PC]` or `[address]`, so the log can be attached to an issue as it is. On Windows, a crash also writes a minidump (threads, stacks and modules, no memory contents) to the logs folder. **F12** saves a screenshot to `screenshots/` (or `NIGHTJAR_SCREENSHOT_DIR`), and **Export statistics (last hour)** in the stream menu writes to `statistics/`.

<a id="away-wake-relay"></a>

**Away wake relay.** An always-on computer on the PC's network, such as a Linux mini PC, can wake the paired PC from sleep when you connect from away; Nightjar for Android asks it ([Play away from home](../../docs/remote-setup.md#wake-the-pc-from-away)).

```text
nightjar wake-relay [--name <name>] [--enroll]
nightjar wake-relay --leave
```

Pair the computer with the PC once in Nightjar's window, on the PC's network; then, in the Rubylight console, turn on **Host control** for it and **Away wake relay** with Play over the internet. `nightjar wake-relay` enrolls with every paired PC that offers a relay and runs without a window until Ctrl-C (or SIGTERM on Linux and macOS), printing a line for each change and each wake; the PCs keep it enrolled when it stops. `--name` is how the PCs list the relay (the computer's own name without it), `--enroll` enrolls again with PCs that refused it before, and `--leave` leaves every PC and deletes the saved keys. It keeps its keys in `wake-relay.json` in the settings folder, readable by its owner only, so a relay started again while the PC sleeps still wakes it, and it sends magic packets only on its own network. On Linux it can run as a systemd user service with `loginctl enable-linger`; Rubylight's [Away wake relay](https://github.com/RamazanKara/Rubylight/blob/main/docs/internet-play.md#away-wake-relay) guide has the unit file and the PC's side.

**Starting from a game frontend** (ES-DE, Pegasus, Playnite and similar):

```text
nightjar --host <name|uuid> [--app <name|uuid>] [--quit-on-exit]
```

The PC must be saved and paired. Names match the PC's own name or the name given in Nightjar, ignoring case. Without `--app`, the PC's app list opens; with it, a sleeping PC is woken first. The app the PC is running is resumed; a different running app is an error unless the host asks its user itself. `--quit-on-exit` closes Nightjar when the stream ends. Exit codes: 0 for a normal end or a cancelled start, 1 for an unknown, ambiguous or unreachable PC or app or a stream that cannot start (the reason goes to stderr and the log, never to a message box that could hide behind the frontend), and 64 for an invalid command line. `--help` and an invalid command line print the usage; a Windows release build, which has no console, also shows it in a dialog, except for command lines with `--host`.

## What works

Everything below works on Windows and Linux unless a platform is named; the [macOS](#macos) section lists what differs on a Mac.

**PCs and pairing**

- Discovery over mDNS (`_nvstream._tcp`) and manual addresses, including IPv6. Online state, pairing state and the running app are polled every 4 s, and addresses are merged by the host's unique ID.
- PIN pairing, with the PIN in large separate digits on one panel, and a failed pairing says why beside **Try again**; the first start shows the search for PCs as a quiet pulse and each PC found as a card with its state, its address and **Pair**; one-time PIN pairing (PIN and passphrase) on hosts that report device permissions; QR pairing links, also opened from a browser or the host console through the `rubylight:` scheme. A paired device with the permission approves a new one from **Pair another device**. The host certificate is pinned.
- Wake-on-LAN sends a magic packet for every MAC address the PC reports (from serverinfo, and its other adapters from a native `GET /wake`) to ports 7, 9, 47009 and the Moonlight ports, at every address the PC was known by, 255.255.255.255, each local adapter's subnet broadcast, the PC's own subnet broadcasts and `ff02::1`. **Waking <PC>…** resends every 8 s until the PC answers, for up to 90 s, or until cancelled.
- In the PC's options, where the host offers it and allows it for this device: Sleep PC, Restart PC, Shut down PC and updating the PC's host.
- The PC's web UI opens from its details, and **Remote access → Test this PC** checks that the paired PC answers over HTTPS from the current network.
- `nightjar wake-relay` makes this computer an [away wake relay](#away-wake-relay) for its paired PCs.

**Library**

- Library with cached cover art; launch, resume, quit, and quit-and-start another app. Remote Monitor and Input-only entries start in their role where the host publishes them.
- Home and the game page on hosts with the native API (Rubylight 3.0): a stage with the cover of the game to continue, games to continue, the library of all PCs merged by title, the PCs and what each knows, recently played games, and a page per game with Play or Resume, the stream settings that will apply, game settings and Quit game. The last library of each PC is kept, so Home works while a PC is away. Home can group by collection, and a game can be hidden on this device.
- While a stream connects, the whole window shows the game's cover, the PC and the current step, with **Cancel**; with a PC that offers the [launch curtain](../../docs/console.md#the-launch-curtain), the cover stays until the game is in front. A start that fails turns into a card that says why, with **Try again**, **Stream settings** and **Test the network**, which asks Moonlight's port-test server whether a firewall blocks the streaming ports.
- **Continue here** moves a game another device is playing to this one; **Stream here too** streams beside it.
- **When Nightjar opens** shows Home (the default) or the PCs, continues the last game or starts a chosen game, and **Start Nightjar when I sign in** starts it with the desktop session (also in the Flatpak).
- **Co-op sessions** join or start a co-op session on hosts that offer it, and **Microphone only** sends just this device's microphone. **Speakers only** plays the PC’s sound without video or input and keeps playing when minimized.
- The [Control Center](../../docs/controls.md#the-control-center) over a stream: a row along the bottom of the game with **Return to stream** in the middle, **Picture** opening an inline tuning strip, and **More** opening every section (Quick, Picture, Audio, Clips, PC, Controller, Guests, Power and Split screen). Its PC page has the session and graphics page (Rubylight 3.0): Resume, Disconnect, End session and Quit game with confirmation, the connection facts, and the Radeon panel.
- **Suspend game** and **Resume game** with a PC that has Quick Suspend on, and Instant Replay's **Save clip** and **Start recording** with a PC that offers Stream DVR (see [Quick Suspend](../../docs/console.md#quick-suspend) and [Instant Replay](../../docs/console.md#instant-replay)).
- **Quick resume**, per-game quit on leave, and **Input-only on any PC**.

**Picture**

- H.264, HEVC and AV1 with hardware decoding: D3D11VA on Windows (HEVC 4:4:4 too, through Moonlight's FFmpeg patch in `ffmpeg-patches/windows/`, which FFmpeg 9 lacks); on Linux VA-API, then Vulkan video, then V4L2 M2M (ARM handhelds and boards; 10-bit HEVC where the driver offers P010, through `ffmpeg-patches/`, tested with a fake decoder by `test-v4l2-p010.sh`), then NVDEC. Before a stream, each format is decoded once on the hardware decoder, and only what decodes is offered to the PC; a decoder that gives up mid-stream hands over to the next, with a notice.
- PyroWave decodes on the GPU or the CPU, with a bandwidth test and a frame-pace calibration per network, and skips to the newest frame when the decoder falls behind.
- HDR: HDR10 and HLG, plus Dolby Vision profiles 8.1 and 10.1 on Windows from hosts that send them. On Linux, HDR streams present as HDR10 PQ where the compositor offers it, else scRGB. Straight to the display (no desktop session) they play on video planes; the GPU renderer's HDR there waits for a Mesa fix ([HDR on the GPU renderer straight to the display](../../docs/kms-gpu-hdr.md)). **Less color banding** (10-bit SDR) and **Sharper colored text** (YUV 4:4:4, native or packed full chroma) where the host and decoder support them; Windows decodes HEVC 4:4:4 in hardware on GPUs whose decoder has it.
- Upscaling with bilinear, FSR 1, SGSR 1 or AI enhancement (the GPU vendor's video super resolution).
- **Frame Warp** with a PC that offers it (Rubylight 6.5 or newer), in every presenter ([Frame Warp](../../docs/video-and-latency.md#frame-warp)).
- Variable refresh rate with frames shown at the PC's frame times, frame pacing modes and V-Sync without VRR, fractional refresh rates, virtual displays and the PC's display arrangement.
- **Dual screen mode**: with a second monitor and a host that supports it, a second stream of the same game opens full screen on it.

**Sound**

- Opus in stereo, 5.1 and 7.1; 7.1.4 on Windows. Uncompressed PCM passthrough from hosts that offer it. Microphone with echo cancellation (Windows' Voice Capture DSP, or Linux's PipeWire/PulseAudio echo-cancel module where loaded; a chosen microphone device bypasses both, and macOS records the default microphone without echo cancellation — Nightjar says so in a notice either way), noise suppression and automatic gain. The PC's night mode and headphone surround from the Control Center's Audio page.

**Input**

- Keyboard with system-key capture (optionally only in full screen), captured and desktop-pointer mouse modes with a locally drawn cursor, high-resolution scrolling, native touch and pen, touchpad gestures.
- Controllers through SDL: rumble, trigger rumble, LEDs, motion, touchpad and battery; DualSense adaptive triggers, and USB DualSense audio and waveform haptics, which also play a Bluetooth DualSense's speaker and haptics, and speaker sound from hosts that send it in Nonary's format, such as Vibepollo ([DualSense audio and haptics](../../docs/dualsense-haptics.md#bluetooth-on-windows-linux-and-macos)). **Settings → Controller** holds every controller setting in one place. Controller mouse mode, button mapping, stick dead zones, and saved keyboard shortcuts that import and export in the Android app's format. Stream hotkeys can be changed.

**Sharing**

- Clipboard sync, file transfer, shared folders and USB forwarding on hosts that offer them (see [sharing](../../docs/sharing.md)). On Windows, a device another driver holds goes through usbipd-win, and Windows keeps its driver; on Linux, a device your user may not open goes through Linux's own USB/IP server after a password prompt; on macOS, a device that macOS keeps for its own driver (a joystick, a gamepad) is taken from it after an administrator password prompt, which comes up by itself for a device that comes along, and given back when it is detached. A controller forwarded to the PC is not also read as a gamepad here.

**Network and quality**

- Recovery of interrupted streams (up to five attempts within one minute), network interruption grace, client roaming, stream traffic priority. On Windows, video packets are received several at a time where the network adapter supports UDP receive coalescing.
- **Automatic bitrate**, **Lower bitrate when the network is busy** (with PyroWave's own controller), **Automatic quality** (resolution and frame rate), **Lower bitrate when frames are lost**, **Test the link before starting**, error correction choices, and the **Connection test** speed test in **Settings → Streaming**.

**Diagnostics and interface**

- Performance overlay in Compact, Statistics and Debug modes, with the host's CPU and GPU readings and pipeline frame rates where offered; the [Stream Doctor](../../docs/stream-health.md) (**Why did my stream stutter?**), which names the cause with the number behind it and offers fixes for this stream with undo; statistics export.
- Settings presets, including Desktop text, Smooth TV and Wi-Fi / Away; a stream profile kept for each screen (**Profile for this screen**).
- 15 languages ([translations](../../docs/TRANSLATIONS.md#desktop)); settings search (Ctrl+F); UI zoom, high contrast, reduced motion, and screen readers through UI Automation on Windows and AT-SPI on Linux. PIN lock. An automatic update check at most once every 12 hours, and one on request (**Check for updates now**), with a one-click update on Windows, in the AppImage and on a Mac (a portable Windows copy, and a Mac copy that cannot replace itself, link to the release page).
- Early decode for PyroWave, off by default (see [early decode](../../docs/early-decode.md)).

### Differences from the Android app

Not available on the desktop:

- On-screen controls and the touch modes (trackpad, direct, multi-touch); the desktop sends native touch.
- The network path and delay test of the connection test.
- HDR10+ and Dolby passthrough.

Platform limits:

- On Linux, 7.1.4 is unavailable (SDL opens at most eight channels) and Dolby Vision is not shown. Phase-lock frame timing needs X11 with the OpenGL renderer.
- On Linux, 8-bit 4:2:0 VA-API pictures reach the OpenGL renderer without crossing memory (DMA-BUF), and VA-API and Vulkan video pictures, packed full chroma included, are mapped into the GPU renderer's Vulkan images; NVDEC's are copied into them by CUDA. Other pictures on the OpenGL renderer, and any picture whose mapping fails (the log says why), go through memory.
- On Windows, D3D11VA's 4:4:4 surfaces (AYUV, Y410, Y416), which NVIDIA and Intel decoders make for HEVC 4:4:4, are copied on the GPU and drawn by the plane shader. AMD's decoders have no 4:4:4: the decoder check says so and the stream uses 4:2:0, while the software decoder draws 4:4:4. D3D11VA has no H.264 4:4:4. With **Sharper colored text** on **Automatic** and **Less color banding** on, HEVC 4:4:4 10-bit is asked for where the decoder check passes it and the PC encodes it. On Linux, Intel's VA-API decodes 4:4:4 on the GPU renderer, and NVDEC's 10-bit 4:4:4 (its samples in the high bits) is drawn by the plane shader too.

## Building

### Windows

The GNU toolchain (the default here, as for `nightjar-cli`), with SDL3, FFmpeg and Opus from MSYS2:

```powershell
C:\msys64\usr\bin\pacman.exe -S --needed mingw-w64-ucrt-x86_64-sdl3 mingw-w64-ucrt-x86_64-ffmpeg mingw-w64-ucrt-x86_64-opus mingw-w64-ucrt-x86_64-pkgconf
$env:PATH = "C:\msys64\ucrt64\bin;$env:USERPROFILE\.cargo\bin;" + $env:PATH
$env:LIBCLANG_PATH = "C:\msys64\ucrt64\bin"      # only if another LLVM is installed (bindgen takes the first libclang)
cargo run --release -p nightjar-desktop      # in protocol/
```

On an ARM64 PC, the same with MSYS2's CLANGARM64 environment (`mingw-w64-clang-aarch64-*` packages plus `-llvm-tools`, `C:\msys64\clangarm64\bin`: clang, LLVM's `windres` and libc++ instead of gcc and binutils) and Rust's `stable-aarch64-pc-windows-gnullvm` toolchain. There `build.rs` looks for FFmpeg in `C:\msys64\clangarm64`.

GNU rather than MSVC: the binary needs only the system UCRT (no Visual C++ runtime to redistribute), every native dependency comes from one package manager with matching import libraries, and the build matches `nightjar-cli`'s. The executable links four DLLs directly: `SDL3.dll`, `libopus-0.dll`, `avcodec-63.dll` and `avutil-61.dll` (FFmpeg 9; MSYS2's FFmpeg 8 has `avcodec-62.dll` and `avutil-60.dll`). MSYS2's FFmpeg pulls in every codec library it was built with (82 DLLs, 120 MB), so packages ship a decode-only FFmpeg build instead (see [Packaging for Windows](#packaging-for-windows)).

`NIGHTJAR_FFMPEG_DIR` points the build at another FFmpeg prefix (`include/`, `lib/`). On Windows the prefix also provides Opus; on Linux Opus comes from pkg-config. On Linux the executable then has the run path `$ORIGIN/lib` only, so `cargo run` and `cargo test` binaries need the prefix's `lib` on `LD_LIBRARY_PATH`.

### Linux

```sh
sudo apt install cmake ninja-build pkg-config libavcodec-dev libavutil-dev libopus-dev libva-dev nasm libdav1d-dev \
  libx11-dev libxext-dev libxrandr-dev libxcursor-dev libxi-dev libxss-dev libxfixes-dev libxtst-dev \
  libxkbcommon-dev libwayland-dev wayland-protocols libegl-dev libgl-dev libgles-dev libdrm-dev \
  libgbm-dev libpulse-dev libasound2-dev libpipewire-0.3-dev libudev-dev libdbus-1-dev libdecor-0-dev
git submodule update --init --depth 1 vendor/sdl3-src/SDL   # in protocol/, once
cargo run --release -p nightjar-desktop      # in protocol/
```

`sdl3-sys` builds SDL 3.4.20 from source and links it statically; the X11, Wayland, PulseAudio, PipeWire, ALSA and udev headers above decide which SDL backends are compiled in. The source is the `vendor/sdl3-src/SDL` submodule with a small patch that lets the PyroWave GPU decoder share the renderer's Vulkan device ([vendor/sdl3-src/README.md](../vendor/sdl3-src/README.md)).

### PyroWave

PyroWave GPU decoding (`pyrowave_decoder = Gpu`, the default; see [PyroWave decoding](../../docs/pyrowave-decode.md)) loads the PyroWave SDK library from beside the executable and needs a Vulkan 1.3 device on Linux. Build the library with `scripts/build-pyrowave-sdk.sh` (git, CMake 3.27 or newer, Ninja, a C++ compiler and `libvulkan-dev`; it needs the Rubylight host's checkout for its patches, see the script's header), then either set `NIGHTJAR_PYROWAVE_SDK` to that folder to run from `cargo`, or pass it to `package-linux.sh -s`, which checks it against `pyrowave-sdk.pin`. Without the library, PyroWave is not offered and the settings say why, until the decoder is switched to CPU; the client never switches to the CPU decoder by itself.

`nightjar --check-pyrowave <file>` (no window; the packaging scripts run it on the unpacked package) writes whether the SDK library loads (`load:`) and whether a decoder can be created on this PC's GPU (`probe:`), and exits with 0, 2 (loaded, no usable GPU) or 1 (did not load).

### Native decoders

**Native decoders** is a choice under **Video**: **Automatic** (the default on Linux and Windows), **On** and **Off**. Automatic uses FFmpeg on Windows. On Linux, Automatic tests H.264, HEVC and AV1 once per GPU and driver version against software checksums. For codecs that pass, it uses native VA-API for unpacked 8-bit 4:2:0 on the DMA-BUF renderer. Native D3D12VA, Vulkan Video and V4L2 require On. Nightjar remembers successful checks and wrong pictures in `decoder_checks.json` in the config folder. If a check cannot finish, Nightjar tries again after a restart. On either failure, FFmpeg decodes that codec. The log, statistics overlay and a one-time notice explain why. On tries every eligible native decoder without the pre-check, and Off uses FFmpeg only. The environment variable `NIGHTJAR_NATIVE_DECODER=1`/`=0` overrides the choice as On/Off. If Automatic has to leave VA-API, the GPU and codec stay on FFmpeg for the rest of the process. The first stream using native VA-API in Automatic shows a notice and offers **Turn off** in the Control Center.

On Linux `nightjar --check-decoders <file>` (no window, about a minute) decodes the bundled 1080p60 clips with the native VA-API decoder and with FFmpeg's in turn, at the pace of a stream. The report is safe to post: it uses fixed driver-family labels and omits raw driver text and error messages. It writes, for each codec, whether the native decoder got it right and the p50, p95 and p99 decode time of both, and exits with 0, 1 (a codec came out wrong or failed) or 2 (nothing to check: no VA-API device, or one that decodes none of the three codecs itself).

### Tests

The crate is a member of the `protocol/` workspace but not a default member, so `cargo test` there and `build-android.sh` cover only the engine. Test the desktop client with `cargo test -p nightjar-desktop` and `cargo clippy -p nightjar-desktop --all-targets`.

On Linux with a GPU that has Vulkan video, the ignored tests `cargo test -p nightjar-desktop -- --ignored --test-threads=1 stream::vulkan_tests_unix vulkan_video` decode the fixtures with Vulkan video on an offscreen "gpu" renderer and compare the presenter's pictures with software-decoded ones (Mesa's Intel driver needs `ANV_VIDEO_DECODE=1`).

### Packaging for Windows

`package-windows.ps1` builds the release executable and zips it into `dist/` with the DLLs it imports (found from the import tables, system libraries excluded), so it runs on a PC without MSYS2. With `-FfmpegDir <prefix>`, the executable is built against the decode-only FFmpeg that `ffmpeg-decode-only.sh <ffmpeg 9 source> <prefix>` builds in an MSYS2 UCRT64 shell (CLANGARM64 on an ARM64 PC, with FFmpeg's and dav1d's NEON code): libavcodec and libavutil with the H.264, HEVC and AV1 decoders, their D3D11VA paths and dav1d. The script fails if an import is satisfied neither by the zip nor by Windows itself (the Visual C++ runtime counts as missing), then starts the unpacked executable with only the Windows folders on `PATH`. `-Version` names the zip after a release version, as the release workflow does. The package is for the PC's own architecture (`-windows-x86_64` or `-windows-arm64`), and the script checks the executable's machine type against that name.

### Packaging for Linux

`package-linux.sh -f <FFmpeg prefix> [-s <PyroWave SDK>] [-v <version>]` builds the release binary against the decode-only FFmpeg that `ffmpeg-decode-only.sh <ffmpeg 9 source> <prefix>` builds on Linux: libavcodec and libavutil with the H.264, HEVC and AV1 decoders, their VA-API and NVDEC paths, the V4L2 M2M decoders and dav1d (needs `nasm`, `libdav1d-dev`, `libva-dev`, `libdrm-dev` and `libffmpeg-nvenc-dev`; where dav1d is older than 1.0 or the NVIDIA headers older than 11.1.5.3, as on Ubuntu 22.04, `ffmpeg-deps-linux.sh <prefix>` builds both at pinned versions, and `PKG_CONFIG_PATH=<prefix>/lib/pkgconfig` points the FFmpeg build at them). It ships `libavcodec`, `libavutil` and `libdav1d` in `lib/` beside the executable, with the run paths `$ORIGIN/lib` and `$ORIGIN`, so the system's FFmpeg (another version on a Steam Deck, or none) is never used. FFmpeg stays dynamically linked (LGPL); its license, source offer and dav1d's license are in `licenses-ffmpeg/` and `licenses-dav1d/`. libopus, libva and the desktop libraries come from the system; `LINUX-RUNTIME.txt` lists them, together with the libraries `lib/` needs. The script unpacks the archive and fails if `ldd` shows a libav* or libdav1d library from outside it, or a library that is not found.

### The Windows installer and the Linux packages

Both are built from the finished archives, so they carry exactly the same files (`packaging/`):

- `packaging/windows/build-installer.ps1 -Zip <the zip> [-Smoke]` compiles `packaging/windows/nightjar.iss` with Inno Setup 6 into the setup executable. Inno Setup provides a per-user install (`PrivilegesRequired=lowest`), the uninstaller, the Apps & features entry and in-place upgrades by a fixed AppId out of the box; NSIS would need all of that written by hand, and a Rust self-installer would mean maintaining an installer, an uninstaller and their registry entries. `-Smoke` installs silently, compares every file with the zip, checks the shortcuts and the uninstall entry, runs `nightjar.exe --version`, upgrades in place with a second run (a planted stale DLL must be removed, the settings must stay), runs what Update now runs (`/SILENT /NOCANCEL /RELAUNCH`: an install aborted at a locked file must put the old DLLs back, a held `Local\NightjarStream` must stop Setup with nothing changed, a launch during an install must exit with 75), uninstalls and fails on anything left behind. It then checks that a plain uninstall keeps the settings and that `/REMOVESETTINGS` removes them but keeps screenshots and statistics. On GitHub Actions it runs against the runner's `%APPDATA%\Nightjar`; anywhere else, a test build of the installer (`/DTestDataDir`) uses a temporary folder and the real one is never touched. It refuses to run where Nightjar or its shortcuts are already installed. The packages are not code-signed; `-SignCommand` is the hook for a signing command (see the script's header).
- `packaging/linux/build-packages.sh -n <nfpm> -a <appimagetool> -r <AppImage runtime> <the tar.gz>` builds the `.deb` and `.rpm` with nfpm (one description for both, no rpmbuild needed on the Ubuntu build machine) and the AppImage with appimagetool and a pinned type 2 runtime. Dependencies are read from the binaries: the `.deb` names the packages that own the linked libraries on the build machine and the newest `GLIBC_` symbol version; the `.rpm` requires the same libraries by soname. The script also writes `PKGBUILD` (Arch Linux) and `io.github.ramazankara.nightjar.yml` (Flatpak) from `packaging/linux/aur` and `packaging/linux/flatpak` with the archive's version and SHA-256; these recipes are kept in the repository and not published. `packaging/linux/flatpak/build-bundle.sh <the tar.gz>` builds the release's Flatpak bundle with flatpak-builder from that recipe, with the archive itself as its source.
- `scripts/make_icons.py` draws the icons (hicolor PNGs, `nightjar.ico`, the installer's side panel, the Mac's and the iPhone's) from the bird in the app's header, `site/assets/nightjar.svg`. `build.rs` embeds `nightjar.ico` in `nightjar.exe`; the Windows build needs `windres`, which MSYS2's UCRT64 binutils provide.

The release workflow pins nfpm, appimagetool, the AppImage runtime and Inno Setup by version and SHA-256. It builds on Ubuntu 22.04, the oldest Ubuntu LTS still in standard support, so the packages need only its glibc 2.35. It installs the `.deb` on that runner and in a clean Ubuntu 24.04, the `.rpm` in a clean Fedora container, and the AppImage in another Fedora container without libva and libdrm and in a clean Ubuntu 22.04 without libva (the AppImage catalog's test system), and runs the installer's `-Smoke` on its Windows runner. Because `--version` returns before SDL starts, it also checks that the `.deb` and `.rpm` declare the libraries SDL cannot start without and, with `packaging/linux/check-start.sh`, that each package and the AppImage open the launcher window under Xvfb in a clean container. The Flatpak bundle is installed in a clean, privileged Fedora container (`packaging/linux/flatpak/check-bundle.sh`): `--version`, every linked library resolved in the sandbox, the launcher window with its log in `~/.var/app`, a `--reinstall` that keeps the settings, and the gamescope socket permission. Both scripts install the Flathub runtime in three tries before they build or install.

## Design

### One window: SDL3, with egui drawn through SDL's renderer

The launcher and the stream share one SDL3 window and one `SDL_Renderer`. egui is used without eframe: SDL events become egui input (`src/gui.rs`), and egui's triangles are drawn with `SDL_RenderGeometryRaw`, so the performance overlay is painted over the video in the same frame and swap chain, and moving from the library to the stream creates no new window.

- SDL3 is the natural layer for a streaming client: gamepads (rumble, trigger rumble, LEDs, gyro, touchpads, battery), low-latency audio, relative mouse capture, keyboard grabbing for system keys, Wayland and X11, HiDPI and display modes. moonlight-qt uses SDL for the same reasons.
- SDL's renderer provides D3D11 on Windows (flip model, tearing presents, NV12 and P010 textures, and access to its `ID3D11Device`, which the decoder shares) and OpenGL or Vulkan on Linux.
- egui is immediate-mode and has keyboard focus navigation, so a controller drives the launcher (D-pad or stick moves focus, A selects, B goes back, Start opens settings) without a second navigation system. It scales with the display's content scale. Its AccessKit tree reaches UI Automation and AT-SPI through `src/a11y.rs`, built only while a screen reader asks for it.
- eframe (winit and wgpu) would add a second windowing stack beside SDL and an extra copy or interop step for decoded D3D11 surfaces. Slint and Qt would be heavier for the same result.

### Decoding and presentation

- **Video decoding.** FFmpeg's libavcodec through Rust bindings (`src/media.rs`), in low-delay mode. Packets reach FFmpeg in pooled, reused buffers: a fresh allocation per frame costs page faults once frames reach about 1 MiB on Windows (high bitrates, key frames). A launch with hardware decoding first decodes a small HEVC, HEVC Main10, AV1 and AV1 Main10 picture with the stream's decoder as required hardware (`src/stream/color_probe.rs`, once per decoder) and offers only what decodes, so the PC never streams a format FFmpeg would decode in software; H.264 is always offered. Should FFmpeg still take a hardware decoder to software mid-stream (any backend: no hardware format for the stream, or a picture in memory), the overlay names it, a notice says it, and the next backend of the order opens, or the software decoder, from a key frame. A frame that makes no picture once the decoder has made one, or a picture FFmpeg flags corrupt, asks for recovery. The launch asks for reference frame invalidation for HEVC and AV1 where the backend that decodes them takes it (D3D11VA, VA-API and software, as moonlight-qt; not H.264, Vulkan video, V4L2 or NVDEC), so a lost frame recovers with an invalidation instead of a key frame, and software decoding asks for a slice per decoding thread (up to 4). When active, native D3D12VA, VA-API and Vulkan Video follow the references themselves: they confirm a repaired frame, and ask for a key frame when an HEVC picture predicts from a lost one. AV1 names its references by slot, so a slot that still holds an older picture goes unnoticed there, as with FFmpeg. A V4L2 driver does not say when a reference is missing, so there every loss asks for a key frame.
- **Windows.** D3D11VA decodes on the renderer's own D3D11 device, made multithread-protected because the decoder thread and the renderer share the immediate context. A draw pass (`src/stream/direct.rs`) renders hardware-decoded pictures straight into SDL's back buffer. With decoder-texture binding (Intel GPUs by default; `NIGHTJAR_D3D11_BIND=1` or `0` overrides) it reads the picture from the decoder's texture array; otherwise it reads a GPU copy made under FFmpeg's device lock. Its tone map takes the content peak per frame from the Dolby Vision RPU, else HDR10+ metadata, else the picture itself, and HLG goes through BT.2100's inverse OETF and OOTF for the display's peak. `NIGHTJAR_D3D11_PASS=0` leaves drawing to SDL. 7.1.4 audio plays through WASAPI (`src/stream/wasapi.rs`), since SDL opens at most eight channels.
- **Linux.** The decoder tries VA-API, then FFmpeg's Vulkan video, then the V4L2 memory-to-memory decoders (ARM handhelds and boards, H.264 and HEVC), then NVDEC, the order moonlight-qt and Moonlight V+ use; each failure is logged before the next is tried. Before the first HEVC or AV1 stream the probe also looks at the colours of the picture VA-API makes (`src/media/picture_check.rs`): a driver that answers without an error but shows a black or garbled picture is left out for that codec and depth until Nightjar restarts, the log says what was wrong, and the stream names the decoder that took over. VA-API stays first on the GPU renderer too, its pictures mapped into the renderer's Vulkan images (the mapping and Vulkan video need FFmpeg 7.1, 8 or 9: libavutil 59.34 to 60.26, or 61; with another, the log says so and VA-API pictures go through memory); the Debug setting **Vulkan video first** or `NIGHTJAR_VULKAN_VIDEO_GPU_FIRST=1` puts Vulkan video first there. A VA driver that wraps another API is left out (moonlight-qt's vendor-string checks): nvidia-vaapi-driver, so NVIDIA decodes with Vulkan video, then NVDEC, and the VDPAU backend; `NIGHTJAR_FORCE_VAAPI=1` keeps it. The log names the VA driver, its profiles and largest picture (`vaapi:`), the renderer's Vulkan device, driver and video codecs (`vulkan:`), the order and why (`decoder order:`), and each probed format with the backend that decoded it (`decoder probe:`). The Flatpak unsets `LIBVA_DRIVER_NAME` and `LIBVA_DRIVERS_PATH`, which name host drivers the sandbox lacks. The V4L2 decoders hand their pictures back asynchronously: the decoder thread asks again every 250 µs, for up to half a frame, until the frame just sent comes out, and each picture keeps its own frame's times. Vulkan video (`src/vulkan_video.rs`) decodes on the GPU renderer's own Vulkan device, to which the SDL patch adds video decode queues: the presenter copies the picture's two planes on the GPU into its own images, ordered by the picture's timeline semaphore, and draws them with the plane shader, so range, matrix, 10-bit, HDR10 and HLG are drawn as for the other decoders and the picture never crosses the CPU. When VA-API cannot open a device (NVIDIA's driver) and the GPU has the Vulkan video extensions, the GPU renderer is chosen at start for it, unless every decoder setting, the hosts' and profiles' included, says Software (a stream that then decodes in hardware switches to it, as below). The GPU renderer's device gets the video extensions and decode queues only when a decoder setting allows hardware decoding and `NIGHTJAR_VULKAN_VIDEO` is not `0`, and FFmpeg submits to every queue under SDL's queue lock. The device is checked for the stream's profile and picture format before FFmpeg opens, and FFmpeg's frames are made in the two-plane format the presenter copies; packed 4:4:4 is left to the next decoder, and a stream FFmpeg still decodes in software is logged, named on the overlay and handed to the next decoder. With the OpenGL renderer on EGL (`SDL_HINT_VIDEO_FORCE_EGL` makes X11 use it too), an 8-bit 4:2:0 VA-API picture never crosses the CPU (`src/dmabuf.rs`): the decoder thread exports the surface as DMA-BUFs, one layer per plane, and the presenter binds an EGL image of each to the matching plane of SDL's NV12 texture, holding the picture until the next replaces it. VA-API opens there on the GPU the EGL display runs on (`EGL_EXT_device_query`, its render node), not on FFmpeg's default device, the first render node, which on a PC with two GPUs is often the integrated one whose tiled pictures the other GPU's EGL refuses; the log names the node and why, and a single GPU, or a display whose node EGL does not name, keeps the default device. On the GPU renderer, VA-API opens on the renderer's GPU and FFmpeg maps each picture into Vulkan images on the renderer's device (VA-API to DRM PRIME to Vulkan, after the decode has finished), which the presenter copies as it copies Vulkan video's, holding each until its copy is done; a device without the DMA-BUF import extensions, another GPU, a refused format modifier or `NIGHTJAR_VAAPI_VULKAN_MAP=0` keeps the path below, with the reason logged once. A stream whose pictures cannot be mapped, at its start or after an import fails on a picture, goes to Vulkan video on the renderer's device where that decodes it (from a key frame when it changes mid-stream), so no picture is read back; where it does not, or FFmpeg then takes it to software, VA-API keeps the stream through memory (`NIGHTJAR_UNMAPPED_VULKAN_VIDEO=0` keeps it there at once, and `NIGHTJAR_VAAPI_VULKAN_MAP=0` alone asks for memory). Otherwise (the GPU renderer without that mapping, 10-bit on the OpenGL renderer, packed formats, or a failed import, logged once) the decoder maps each picture for reading and the presenter uploads from that mapping without a second copy. On the GPU renderer, NVDEC pictures are copied by CUDA into Vulkan images of the renderer's device (`vulkan_video::CudaMap`, FFmpeg's CUDA to Vulkan transfer), which needs CUDA on the renderer's GPU (NVDEC on another GPU is refused up front, naming both); where the copy cannot be used, the log says why, a notice says the pictures go through memory, and they are copied out of CUDA memory. `NIGHTJAR_DMABUF=0` turns the import off for A/B measurements. Automatic **Renderer** starts on OpenGL for this unless a saved setting needs the GPU renderer, and a stream that needs it switches at its start: the GUI keeps no copy of its textures: egui sends the font atlas whole again, covers load again from the art cache and the launcher bakes its own again where they are next drawn, live glass is tried again, and the log says `renderer switched from "opengl" to "gpu" for <reason>`; a renderer that cannot be made leaves one of the old kind (from the GPU renderer, the GPU renderer without Vulkan video), the stream's check refuses it with the reason, and no later stream tries again until the Renderer setting changes. It never switches back by itself.
- **Pacing** (`src/stream/present.rs`), chosen at stream start:
  - **Variable refresh rate** (`vrr`, `vrr_tear_free`): On (the default: `vrr` and `vrr_tear_free` on) enables Real VRR pacing (`rubylight_protocol::present_clock::PresentClock`) with whole-frame tear-free presentation. Fastest (`vrr` on, `vrr_tear_free` off) keeps that pacing but waits for no scan under way and may tear (`IMMEDIATE` on Wayland, async flips on KMS, no scan wait on Windows). Without the steady delay it lost more pictures on Windows, on a VRR monitor and a shaped line (2.0% instead of 0.6% at 60 fps on 120 Hz, for 1.4 ms less delay at the median): of two that came close together the first never got a scan. Off turns VRR off. `PresentClock` schedules each picture at the host's frame time (RTP timestamp) plus a steady delay derived from recent lateness, so the display refreshes at the game's cadence. Presents are immediate with tearing allowed (`DXGI_PRESENT_ALLOW_TEARING` on SDL's flip-model swap chain), and the UI thread sleeps to the scheduled time with a 1 ms timer. The launch asks the host for VRR handling when pacing by host times.
  - Without VRR: the selected frame pacing mode, V-Sync (the newest picture each refresh) or immediate. On Windows, a stream with no refreshes to spare at V-Sync with Low latency, Ultra low latency or Balanced (a frame no longer than about one refresh, so 120 fps on 120 Hz or 60 Hz) never waits behind the last picture, which would otherwise stand in a queue for good and hold the D3D11 lock against the decoder: `Present(1, DXGI_PRESENT_DO_NOT_WAIT)` tries for 5 ms, longer on a display where many are refused, then the next picture takes its place. A skipped picture is drawn after all if no next one comes, and four refused in a row make one present wait, to hold back a GPU that is behind. Such a stream reports its phase lock slack to the desktop's deadline instead of the refresh (`present::deadline_before_refresh`, 5 ms before it at 120 Hz, about 7 ms at 60 Hz), so a Rubylight host times pictures to make it, and the overlay's lead reads to that point; exclusive fullscreen, which nothing composes, keeps the refresh. A stream whose presents wait (every V-Sync stream on Wayland, Vulkan and KMS, and the ones Windows and X11 make wait) reports to its own deadline too (`present::path_deadline_us`): the desktop's (measured on a Windows laptop, not yet on a Linux desktop), 2 ms before the refresh where nothing composes (Windows' exclusive fullscreen, KMS without a video plane), and on a KMS plane the late commit's margin plus 1.2 ms for the render loop to find the picture, 5.2 ms at 60 Hz and 3.3 ms at 120 Hz. Where 1.5% of pictures miss their refresh in two windows of 1024 in a row, once the stream has settled, each picture waits its turn again for a while (not with Ultra low latency). `NIGHTJAR_PRESENT_SKIP=0` turns all this off for A/B measurements; `NIGHTJAR_PRESENT_HOLD_US` sets the time it tries and `NIGHTJAR_PRESENT_DEADLINE_US` the deadline ([measurements](https://github.com/RamazanKara/Rubylight/blob/main/rust/PERFORMANCE.md#november-6-nightjar-desktop-at-the-displays-own-rate)).
- **VRR display check** (Windows). A VRR stream that presents with tearing in fullscreen runs the beam race's display check (the scan line around each present, `src/stream/race_probe.rs`). A display that keeps its own refresh switches the stream to the pacing it would have without VRR, and the overlay's Pacing line says "V-Sync: this display does not refresh on present". To be classed as fixed-refresh, the stream must run below about 70% of the display's rate, the calibration must show little blanking, and 60 presents must start no scan, or the restart check must fail or starve. A faster stream leaves a VRR display no idle time either, so a fixed-refresh display still tears there. Only presents to a focused fullscreen window count; entering fullscreen, regaining focus, or the stream slowing below 60% of the display's rate after a check at 70% or more measures again. `NIGHTJAR_VRR_CHECK=0` turns the check off. `NIGHTJAR_VRR_SYNC=present1|scan` selects alternative VRR present strategies for measurement (`present1` uses sync interval 1; `scan` waits out a scan in progress, and presents with sync interval 1 when that wait would cost the next picture its turn); neither became the default ([measurements](https://github.com/RamazanKara/Rubylight/blob/main/rust/performance/2026-10.md#october-29-nightjar-desktop-on-a-vrr-panel-and-a-fixed-one)). Exclusive fullscreen with VRR requests the display's highest refresh rate at the stream's resolution, not the stream's rate.
- **Evenness on Windows** (`src/stream/screen_times.rs`, the `evenness:` line at the stream's end and in a problem report, [how to read it](../../docs/real-vrr.md#was-it-the-game-or-the-way-to-the-screen)). A picture's time on the screen comes from readings the stream makes anyway, so the line costs no call to Windows: the scan line before the next present, where the display check saw the display follow the presents (`RaceProbe::following_beam`), or with V-Sync the statistics `MissWatch` reads. A picture is on the screen at the first scan after its present; one that several scans followed is timed only if they came without a gap. With known times for fewer than half of the intervals the line gives the present calls instead and says so.
- **Tear-free VRR** (Windows, `vrr_tear_free`, part of Variable refresh rate On; `wait_out_scan` in `src/stream/render.rs`). A VRR display starts a scan when a picture is presented and takes one scan at its top rate to draw it. A tearing present that arrives while a scan is under way shows its picture from the beam downwards, and whole only on the next scan, which the display starts by itself up to 11 ms later on the 240 Hz test monitor. Before each present of a VRR stream the scan line is read (`D3DKMTGetScanLine`); while the beam has not left the picture's last row the present waits for it on its thread, at most one scan, and then tears into the blanking. The wait reads the scan line again after each sleep and ends when the beam leaves the last row, or when the counter goes back because the next scan began without a gap; it lasts at most the first reading's time plus 1 ms, against a wrong reading, and the presents that go out before the scan ends are counted in the log at the stream's end. Nightjar 5.4.1 capped the wait at 2 ms, which on a 120 Hz panel (8 ms a scan) let a picture that met a scan go out into it (Nightjar issue 111). A wait whose landing would run past the next picture's due time is handed to the swap chain instead (`scan_wait`): the picture goes out with sync interval 1, which shows it whole at the next refresh, and the present returns there rather than a landing later, when the next picture is due. Whether that keeps the cadence on the reporter's handheld awaits the reporter's run. Without that, a stream at the display's top rate shows one picture a scan plus the flip's landing: the reporter's 5.5.0 log (21,313 presents of 24,651 frames in 213 s, 3,022 replaced, 6.20 ms a wait) ran at about 100 pictures a second of 120, with a display p95 of 30.6 ms. The blanking lines a scan begins with count as the scan: the beam is through them in 0.5 ms at 240 Hz and a present takes 0.4 ms and more to arrive. Counted as blanking, they left 19% of a 57 fps stream's pictures torn, and 3.5% since. Measured from a laptop over Wi-Fi to the 240 Hz VRR monitor, HEVC at 1080p and 120 fps, the scan line recorded every 40 µs for 12 s of each 35-second run, `NIGHTJAR_VRR_SYNC=off` against the default:

  | Test animation | Pictures presented into a scan under way: off | Tear-free VRR | Ready to the first whole scan, p50 / p95: off | Tear-free VRR | Presents that waited |
  |---|---|---|---|---|---|
  | Uneven, gaps of 8 to 25 ms | 34.3% | 0.2% | 2.26 / 9.63 ms | 1.36 / 8.17 ms | 38%, 1.92 ms each |
  | 120 fps | 1.9% | 0.0% | 0.46 / 1.98 ms | 0.46 / 1.94 ms | 3%, 1.65 ms each |
  | About 72 fps | 24.7% | 0.2% | 1.43 / 6.63 ms | 1.55 / 7.41 ms | 30%, 1.86 ms each |
  | About 57 fps | 38.2% | 3.5% | 2.45 / 9.46 ms | 1.91 / 9.15 ms | 36%, 1.98 ms each |

  Each figure is one run, and the share without the wait varies between runs (1.9, 4.5 and 25.7% in three 120 fps runs). The wait costs a whole picture nothing: a torn picture is whole only on the display's next scan. What it takes away is the lower part of a torn picture, which a tearing present shows up to one scan sooner. The pictures still torn were presented while the present before them was still on its way (below). `NIGHTJAR_VRR_SYNC` overrides the setting for measurements: `off`, `scan` (the setting's wait, with sync interval 1 when it would cost the next picture its turn), `present1` (sync interval 1 for every present) and `blank`.

  A present reaches the display once the GPU has finished the work queued ahead of it, and until it does an idle display reads as idle. Read at the present alone, the beam misses two things (`src/stream/scan_sync.rs`). The drawing: a log from a handheld's integrated GPU (Nightjar issue 111; HEVC 4:4:4 at 1080p and 120 fps on a 120 Hz panel) put the scan a present starts a median 4.6 ms after the call, up to 19.8 ms. The present before: a second present sent while the first is still on its way lands in the scan the first one starts, and tears with the display read as idle. That is what the pictures still torn in the recordings above were: with the wait on, 39 of 1032 presents (uneven), 20 of 866 (72 fps) and 13 of 717 (57 fps) had no scan of their own, and 40, 21 and 13 were issued while the present before them had started no scan; none at 120 fps on the 240 Hz monitor. Pictures come back to back in a burst from a Wi-Fi link, and all the time when the stream runs at the display's top rate: the handheld's panel leaves 0.3 ms between scans at 120 fps, and 95% of its presents waited for a scan, 5.85 ms each. So a present waits for the one before it to start its scan, at most 10 ms after that present, and then for that scan, and a picture that waits for either has the GPU finish its drawing meanwhile (a D3D11 event query, `finish_drawing`), so that its present is all that is left. A picture that meets an idle display goes out at once: with its drawing finished first, its scan began 1.5 ms later at the median on uneven content at 240 Hz. Three presents in a row that start no scan in that time rest the second wait for 300 presents: the display does not scan on this window's presents. Keys, clicks and controllers leave from their own threads meanwhile, as under V-Sync. At the stream's end the log says how long the drawing and a present's scan took and how many presents found the one before still on its way. `NIGHTJAR_VRR_SETTLE=0` leaves the beam's reading alone to decide, as 5.3.0 did, and only counts. Scan traces of the same build with and without `NIGHTJAR_VRR_SETTLE=0` (one 12 s recording each, a 1080p 120 fps HEVC stream over Wi-Fi): on uneven content, presents without a scan of their own went from 39 of 1025 to 0 of 995 at 240 Hz and from 45 of 963 to 0 of 1026 on the monitor's 120 Hz mode, and a picture's scan began 1.6 ms after the picture was ready at the median before and 2.0 ms after (19 of 20 within 8.3 and 12.2 ms) at 240 Hz, 3.2 and 4.1 ms at 120 Hz. At 120 fps on 240 Hz nothing changed (0.46 ms both). At 120 fps on the 120 Hz mode, a stream at the display's top rate, the wait costs pictures: a present that starts its scan adds the flip's 0.4 ms to the scan's 8.3 ms, and 114.7, 114.9 and 115.2 pictures a second were shown of 120.1 in three recordings, none without a scan of its own. Without the wait a flip that lands during a scan has the display begin the next one at once, and what follows is not one thing: in one recording the display ran scan after scan and 99% of the presents landed in the blanking rows of a scan already begun, which shows a picture whole only while a flip takes less than those rows do (1.0 ms on this monitor at 120 Hz; a flip took 0.28 to 0.58 ms, and 5.0 ms at the longest); in another, 231 of 1439 presents had no scan of their own. Content under the display's top rate was not recorded on the 120 Hz mode: the 110 fps script arrived at 120.
  The wait trusts the scan line to say when the display shows a picture, which holds only on a display that starts a scan when a picture reaches it. The restart check of the VRR display check tests that on presents to an idle display. Once 3 of its tested presents start no scan within 10 ms (`scan_sync::UNTRUSTED_MISSES`; the check's own fall back to the pacing without VRR comes at 9), the stream presents with sync interval 1 for the rest of the stream, the swap chain's own wait for the refresh, and later streams to the same display in that run of the app, and after Nightjar starts again (the monitor is kept by its device interface path in `scan_untrusted.json`, not by the output name it was on; choosing Nightjar's wait forgets it), do so from their start (`VrrPacing::distrust_scan`); Nightjar's wait itself does not take this switch (a wait that would cost the next picture its turn presents with sync interval 1, `scan_sync::scan_wait`, but that is the wait's own budget). The log says `VRR: tear-free presents wait for the refresh (sync interval 1) from here on`, and the overlay's Pacing line `tear-free with V-Sync`. The handheld of Nightjar issue 111 (Radeon 890M, 120 Hz panel) missed 6 to 9 of about 30 in the sessions where it tore with the wait, and 0 or 1 in the one where it mostly did not; the 240 Hz VRR monitor and the laptop of our rigs missed none in 58 checks and one in 2 others. Sync interval 1 goes out at once to an idle display and waits out a scan under way; its cost is the `present1` row of the October 29 measurements linked under the VRR display check (until displayed p95 1.19 to 8.28 ms at 60 fps on the 240 Hz monitor, against `off`). Whether it stops the tearing on that handheld awaits the reporter's run. After the switch the display check takes the presents as synchronised ones (`probe_tears`), so late scans of sync interval 1 presents do not turn the stream to the pacing without VRR, and keys, clicks and controllers leave from their own threads while the present waits. `NIGHTJAR_VRR_SYNC` keeps whatever it chose. The Display & image setting Whole frames under VRR (`vrr_wait`: Automatic, Nightjar's wait, Windows V-Sync) fixes either wait for a stream; `NIGHTJAR_VRR_SYNC` overrides it too.
- **Whole frames under VRR on Linux** (`vrr_tear_free`, the same key). Drawing straight to the display (`src/stream/kms_scanout.rs`), a VRR stream that asks for whole frames commits each picture as a synchronised flip (`kms::plan::may_tear`): with `VRR_ENABLED` set, a flip made during a scan is taken at that scan's end and starts the next one, so the picture is whole and waits at most one scan. Fastest keeps the async (tearing) flips every VRR stream used up to 5.3.0. The log says `VRR on, whole pictures` or `on, pictures at once (they can tear)` when the planes engage, and at the stream's end how many pictures were committed and how long the commits took on average and at worst, which is where a cost of the blocking flip would show. On a Wayland desktop the same key decides between Mailbox and the tearing Immediate (`wl_scanout::vrr_tearing`); gamescope and X11 present Immediate with both choices. A Wayland stream that presents Immediate, with Fastest or with V-Sync off, reads the compositor's answer for each picture (`present::TearingWatch`): KWin 6.8 tests a tearing flip with the frame it showed last and commits the one it just drew, and where the kernel refuses that one (`Atomic commit failed` in KWin's log) the picture is dropped. Once pictures are discarded ten times within 200 with nothing newer in their place (pictures lost in a row count once), the window takes Mailbox for as long as a stream lives in it, which in split screen is both (`sdl::leave_tearing`), and the log says so, or that the renderer could not. The `evenness:` line at the stream's end, also in a problem report, compares the compositor's times with the PC's, which are the game's present times, so the PC's capture and encoding are in the difference too (`src/stream/evenness.rs`, [how to read it](../../docs/real-vrr.md#was-it-the-game-or-the-way-to-the-screen)), with the screen's lowest VRR rate from its EDID (`kms::plan::edid_vrr_floor_hz`). Built and tested without a card; not measured on a VRR display.
- **`NIGHTJAR_VRR_SYNC=blank`: measured, not on** (Windows; `latch`, `planned_latch` and `present_adaptive` in `src/stream/present/pacer.rs`, a port, see the credits). A present tears only when the swap chain's last present has left the queue and the scan line, read no more than 250 µs before, is in the vertical blank. Any other present goes out with sync interval 1, and so does one closer to the last than a scan, or 20 ms and more after it. On SDL's swap chain and the same monitor, 0.2 to 4.8% of the pictures were presented into a scan (26 to 39% without it), but a present with sync interval 1 reached the display with the display's own next refresh (p95 8.0 to 10.4 ms after the call). In the 120 fps run a row of them showed 89 pictures a second for 5 s, each held 22 ms, and 139 frames were replaced. The wait above has no such state, so this stays a measurement switch.
- **A core awake under Real VRR on a Mac** (`src/stream/macos_metal_present/awake.rs`, setting `mac_vrr_awake_core`, off by default). Between two pictures the cores of a quiet Mac doze, and a picture then reaches the display sooner or later after its present, depending on how fast they wake. When **Settings → Display & image → Steadier frames on a variable refresh display** is on, while Real VRR pictures are presented one thread waits for the processor's event tick, which keeps its core awake at 0.6 to 1.0 W by the system's own count; Activity Monitor shows that as a busy core. Measured on January 2, 2027 on an M4 Max and a 48 to 180 Hz display, one run each way, with a Direct3D test on the PC whose pictures were within 0.15 ms of an even rhythm: the standard deviation of the pictures on the screen from that rhythm fell from 0.89 to 0.53 ms at 40 fps, from 2.44 to 0.76 ms at 60 fps and from 0.94 to 0.35 ms at 90 fps. What is left came from a second display at 75 Hz: pictures presented in the 3 ms after its refresh came up to 3 ms later, the others within 0.1 ms of each other. The thread rests on battery, when the Mac is hot, 100 ms after the last picture and on an Intel Mac.
- **Low frame rates on a VRR display** (Windows and macOS, `src/stream/lfc.rs`; on with Real VRR and, on Windows, whole frames). A VRR display waits for a present only as long as the longest interval of its range; then the driver scans the last picture again, for as long as a scan at the top rate takes, and a picture presented meanwhile tears or waits. So the stream presents the held picture again itself, before the driver would: evenly between two pictures while the game's frames are further apart than the display waits, once more per picture while that would have had at most half as many of the last 128 pictures meet a scan (given up again after 600 pictures that had no need of it), and just before the floor when a picture is overdue. The next picture is expected one frame time after the last, less what that one was late by; a repeat is never started when a waiting picture is due before the display's own refresh, and needs room for two scans within the floor. A picture whose first packet has come counts as waiting, since its RTP timestamp tells when it is due: the repeat before it goes out early enough to be over, or not at all. The wait before a repeat looks for that packet every 3 ms, from a scan and its room ahead. A scan the stream did not start shows how long the display really waits (three that agree replace the assumed 1/48 s); a move to another monitor starts that over. A repeat that wakes late is left out when it would only hold back a picture due before the display's own refresh. There are no repeats with Fastest, with frame generation, in split screen, on a display whose scan line the stream does not trust, or once the game stands still.
  Measured on December 28, 2026 on a 240 Hz monitor (range from about 80 Hz), 25 s a leg, order off, on, on, off, from an independent recording of the scan line: pictures on the glass more than half a refresh off their stamps fell from 91.1 and 98.1% to 4.2 and 1.8% for an uneven 50 fps script with PyroWave and from 91.5 and 86.1% to 8.9 and 10.1% with HEVC, and the median from received to on the glass from 17.3 and 17.4 ms to 13.2 and 13.3 ms and from 10.0 and 9.7 ms to 6.8 and 6.9 ms. Steady 40, 60 and 120 fps scripts did not change. The figures for more scripts are in [Measurements](../../docs/measurements.md#below-the-screens-range).
  It was off until these runs. The ones before (November 13, 2026) had the repeats behind: 18.7%, 33.6% and 30.3% of the intervals more than 1 ms off their stamps instead of 8.7%, 7.6% and 10.5%, for a 60 Hz, a 40 Hz and an uneven script. Those intervals were taken at the present calls, where a call that waits for a scan shows and a picture the display holds back for up to 8 ms does not. The legs without repeats waited for no scan at all, so their pictures tore instead.
  A Mac with Real VRR repeats pictures the same way, with either choice of Variable refresh rate. It has no scan line to read, so the scan and the longest wait are the shortest and longest refresh the display tells (`Keeper::set_range`), and a present waits for a picture still being drawn by itself. Measured on January 2, 2027 on a 48 to 180 Hz display, one run each way with the times Metal tells (`presentedTime`): a still desktop, which the PC sends again at 48 fps, was shown 48 times a second with 57% of the gaps over 20.4 ms and a standard deviation of 4.3 ms, and with the repeats 96 times a second with none and 1.7 ms. The median difference between a picture's gap on the screen and the PC's own fell from 1.7 to 0.5 ms at 30 fps and from 2.1 to 0.7 ms at 40 fps, and the median from decoded to on the screen from 6.6 to 4.3 ms and from 5.8 to 4.6 ms. At 60 and 90 fps nothing was repeated. At 40 fps macOS repeated pictures by itself after about 16.5 ms, sooner than the 20.8 ms the display tells.
  `NIGHTJAR_VRR_LFC=0` leaves the repeats to the driver, `1` turns them on in every VRR pacing without V-Sync, and `count` only counts the pictures that met a scan. The log ends with `VRR low frame rate: N repeat presents submitted, X% of pictures met a scan, panel waits Y ms`. Without repeats the driver's own refreshes come at changing times (11 to 22 ms after a present), so the floor that line names is only meaningful with repeats on.
- **Audio.** Opus multistream (libopus) into an SDL3 audio stream. The queue is capped at 40 ms plus one packet, dropping late packets rather than letting latency grow; when it runs dry, 10 ms of silence goes ahead of the next packet.

### Statistics

- Clock sync (0x5537) every 250 ms gives the host-to-client clock offset, so the overlay shows the latency from the PC's frame to the display. Host timing (0x5536) gives the host's present-to-send and encode times where the host offers them.
- The overlay's **Host processing** is the video frame header's per-frame time averaged over the frames received in the last two seconds, as Artemis and Moonlight show it. It is the first value of **Host** in Statistics. The host's present-to-send is the second one there, **incl. send**, and the line **Host to network** in Debug; the statistics CSV column `host_to_network_ms` (formerly `host_ms`) is that present-to-send time, not host processing. The third, **capture**, is the host timing reports' capture time, averaged over every picture reported in the last second.
- The overlay's **Render** is Nightjar's own work on a picture, from the first look at it to the present call: the upload or mapping, the draws, the overlay. The present call has its own line, **Present wait**: there the thread waits on the GPU, the driver, the refresh with V-Sync and the compositor (gamescope's Vulkan layer, for one), which is not Nightjar's drawing. Moonlight's rendering time includes that call. **Display wait**, in Debug only, is a decoded picture's whole wait: for its turn, then in that call.
- When the host announces link notices (0x5538), the client subscribes, and the overlay adds a **Notice** line, "Host lowered the bitrate to X Mbps: network", while the host holds the bitrate down for the network.
- When the host announces pipeline rates (0x553D), the client requests a report every second, and the overlay adds a **Host pipeline** line: the frames per second the host's display produced, captured, encoded, sent and repeated, with "-" for a stage the host cannot count. A newer host also says how long the PC's graphics card still drew a picture after the stream took it; Debug shows that as **Host waits for drawing**. It is part of the encode time, and long when the card is full, usually from a game.

### Logging

`src/logpipe.rs` diverts stderr into a pipe, so the stream threads pay no more than for `eprintln!`. A separate thread writes the file with UTC timestamps; the reader buffers up to 4 MB for it, and only a disk that stalls beyond that drops log lines (the log records how many) instead of stalling the stream. `src/logfile.rs` handles rotation (also at 4 MB), stamping and redaction (`nightjar-core`'s `report::redact`). Release builds on Windows have no console; elsewhere the console keeps the raw output.

### Diagnostic environment variables

| Variable | Effect |
| --- | --- |
| `NIGHTJAR_CONFIG_DIR`, `NIGHTJAR_SCREENSHOT_DIR` | Override the settings folder and the screenshot folder. |
| `NIGHTJAR_TIMING_CSV=<file or folder>` | Writes one row per displayed picture in the format of the Android app's `nightjar-latency.csv`: times in nanoseconds on the session clock, with the host's stamps from the extended 0x5536 report and the 0x5537 clock offset in the last nine columns. Rubylight's `rust/release/timing_report.py` joins it with the host's record (`BUTTERPOLLO_TIMING_RECORD`). A writer thread does the file work. |
| `NIGHTJAR_PACKET_TRACE=<prefix>` | Records each video and audio datagram's receive time, the receive thread's wait for it, its length, RTP sequence and timestamp (0 for encrypted video) in memory, and writes `<prefix>-video.csv`, `<prefix>-audio.csv` and `<prefix>-canary.csv` (a 1 ms sleeper's late wake-ups) when the stream ends. It distinguishes a network that delivers packets in bursts from a receive thread that woke late (`nightjar-core`'s `session/trace.rs`). |
| `NIGHTJAR_AUTOSTREAM=address[:port]` | Measurement only: starts one stream without the launcher and ends it after `NIGHTJAR_AUTOSTREAM_SECONDS` (default 60), with `NIGHTJAR_AUTOSTREAM_APP` (default "Desktop") and, for an unpaired PC, `NIGHTJAR_AUTOSTREAM_PIN` (default 1234, entered on the PC). `NIGHTJAR_AUTOSTREAM_START_SECONDS` sets the setup timeout including PIN entry (default 90). Exits with 0 after a full run and 2 otherwise. |
| `NIGHTJAR_EARLY_DECODE` | Turn on [early decode](../../docs/early-decode.md) for PyroWave (`1` to enable, off by default). |
| `NIGHTJAR_NATIVE_DECODER=1` / `=0` | Env override for the **Native decoders** setting (Video: Automatic, the default, On or Off): `1` is On and `0` is Off regardless of the setting, while unset (or any other value) defers to it. Automatic uses FFmpeg on Windows. On Linux it uses VA-API on the DMA-BUF renderer for unpacked 8-bit 4:2:0 H.264, HEVC and AV1 after a GPU check. On tries every eligible native rung without the check. Set it in the environment before starting Nightjar Desktop — for example `NIGHTJAR_NATIVE_DECODER=1 nightjar` in a shell, or `$env:NIGHTJAR_NATIVE_DECODER = '1'` in PowerShell. On Linux, VA-API decodes 8-bit H.264, HEVC and AV1 on the OpenGL renderer, Vulkan Video decodes H.264/HEVC/AV1 on the GPU renderer and V4L2 decodes H.264/HEVC when On; on Windows, D3D12VA decodes H.264 (8-bit), HEVC (8/10-bit) and AV1 Profile 0 (8/10-bit) where the presenter and driver support them. If a native decoder refuses the stream, Nightjar logs the reason and falls back to FFmpeg. macOS VideoToolbox direct decoding does not use this switch or the setting. |
| `NIGHTJAR_D3D11_PASS`, `NIGHTJAR_D3D11_BIND`, `NIGHTJAR_DMABUF`, `NIGHTJAR_VRR_CHECK`, `NIGHTJAR_VRR_SYNC`, `NIGHTJAR_VRR_SETTLE`, `NIGHTJAR_VRR_LFC` | A/B switches for the presentation paths described above. |
| `NIGHTJAR_MAC_VRR` | macOS: `0` turns Real VRR off, which is on for a display that refreshes at any moment of its range (`src/mac_display.rs`, NSScreen's intervals and granularity, logged at start) as long as it follows the stream (`stream::macos_metal_present::Follows`). `1` turns it on for ProMotion's fixed steps too, unchecked. |
| `NIGHTJAR_MAC_AWAKE` | macOS on Apple silicon: `1` forces on, `0` forces off, unset defers to **Settings → Display & image → Steadier frames on a variable refresh display** (`mac_vrr_awake_core`, off by default). |
| `NIGHTJAR_GLASS_TURN` | Linux A/B switch, on unless `0`: on a Wayland desktop (not gamescope), each present waits until the compositor has answered for the one before (`stream::glass_turn`), with V-Sync only while the pictures come about as fast as the screen refreshes. So at most one picture is on its way to the screen: two or three where the desktop needs longer than a refresh for one (KWin on a fixed 144 to 500 Hz screen) or, with V-Sync, where the network brings them unevenly, and as many as the swapchain takes where the desktop needs more than three. Not with Smoothest, the FPS limit, Balanced on its refresh grid, Fastest, split screen or running frame generation. The log says when the number changes. A stream as fast as the screen otherwise keeps the swapchain full, and every picture waits behind the ones before it. |
| `NIGHTJAR_EVEN_REFRESH` | Linux A/B switch, on unless `0`: on a Wayland desktop with VRR, where the pictures come evenly and about as far apart as the screen waits for one (45 to 65 fps where its range begins at 48 Hz) and some of them would wait for its own refreshes, the held picture is presented once more before the screen refreshes by itself, for that refresh to be over when the next picture comes (`stream::even_refresh`). Not while the PC stands still, and not with `NIGHTJAR_GLASS_TURN=0`. With PC frame times, the next packet's RTP timestamp can cancel a repeat that would crowd the next frame. The final log distinguishes requests, confirmed displays, discards and unanswered requests. |
| `NIGHTJAR_AMD_LOW_LATENCY_DECODE` | Linux: `1` forces on, `0` forces off, unset (or any other value) defers to **Settings → Expert → AMD low-latency decode** (default **Automatic**: off when a system battery is present, on for desktops without a battery). Asks AMD's Mesa drivers for `lowlatencydec` in `AMD_DEBUG` and `RADV_PERFTEST`, keeping the user's own flags; child processes get the original values (`src/amd_decode.rs`). |
| `NIGHTJAR_FORCE_VAAPI` | Linux: `1` keeps VA-API in the decoder order on a VA driver that wraps another API (nvidia-vaapi-driver, the VDPAU backend) or that decoded the check picture wrong. |
| `NIGHTJAR_VULKAN_VIDEO` | Linux: `1` tries Vulkan video first and picks the GPU renderer for it, `0` leaves Vulkan video out, and the GPU renderer's device is made without its video extensions. |
| `NIGHTJAR_DESKTOP_RFI` | A/B switch, on unless `0`: reference frame invalidation. |
| `NIGHTJAR_VULKAN_VIDEO_GPU_FIRST`, `NIGHTJAR_DESKTOP_SLICES`, `NIGHTJAR_VULKAN_RFI`, `NIGHTJAR_VIDEOTOOLBOX_RFI` | A/B switches for Vulkan video first, Slices for software decoding, Vulkan video recovery and VideoToolbox recovery (all off by default; `NIGHTJAR_DESKTOP_SLICES` overrides the Debug setting, the others are env-only). |
| `NIGHTJAR_VAAPI_VULKAN_MAP` | Linux A/B switch, on unless `0`: on the GPU renderer, VA-API opens on the renderer's GPU (its DRM render node) and its pictures are mapped into Vulkan images on the renderer's device (DMA-BUF import, `VK_EXT_image_drm_format_modifier`) for the presenter's GPU copy, instead of being mapped to memory and uploaded. Why the mapping is not used is logged once. |
| `NIGHTJAR_PYROWAVE_SAMPLE_PLANES` | Linux A/B switch, on unless `0`: where PyroWave decodes on the renderer's Vulkan device, the presenter samples the decoder's planes in place, holding each plane set until the GPU finished the draws that read it, instead of copying them into its own textures first. Which path is used is logged once. |
| `NIGHTJAR_UNMAPPED_VULKAN_VIDEO` | Linux A/B switch, on unless `0`: on the GPU renderer, a VA-API stream whose pictures cannot be mapped into the renderer's Vulkan images (the reason is logged) is decoded with Vulkan video on the renderer's device instead, where that decodes the stream; `0` keeps VA-API with each picture mapped to memory and uploaded. `1` also takes `NIGHTJAR_VAAPI_VULKAN_MAP=0` for a refusal, for test runs. |
| `NIGHTJAR_KMS_GPU_HDR` | Linux, straight to the display (KMS): `1` lets the GPU renderer present HDR10 through the Vulkan driver whatever the driver, `0` never. By default only from a Mesa with the fix for its page flip crash (`handheld::KMS_HDR_FIXED_MESA`); HDR streams otherwise play on video planes with the Automatic or OpenGL renderer ([HDR on the GPU renderer straight to the display](../../docs/kms-gpu-hdr.md)). |
| `NIGHTJAR_KEEP_STEAM_OVERLAY=1` | Keep Steam's injected overlay library in X11 Gamescope sessions. By default Nightjar skips this library under Gamescope to avoid [long-session stalls](https://github.com/ValveSoftware/steam-for-linux/issues/11446). Steam Input and the Gamescope system overlay remain available. |
| `NIGHTJAR_GAMESCOPE_PQ` | Linux A/B switch, on unless `0`: under gamescope, an HDR stream presents as HDR10 PQ where the swapchain offers it, as on a desktop; `0` keeps scRGB first there. The `renderer "gpu": swapchain offers ...` line names the output. |
| `NIGHTJAR_DMABUF_CACHE` | Linux A/B switch, on unless `0`: VA-API pictures are imported once per decoder surface and the import is reused when the decoder hands the surface out again, without exporting it again: the OpenGL renderer's EGL images, and on the GPU renderer the Vulkan images of `NIGHTJAR_VAAPI_VULKAN_MAP` (4:2:0). A new surface pool drops them. Which path is used, and how many pictures came from the cache, is logged. |
| `NIGHTJAR_PQ_VIDEO_ONLY` | Linux A/B switch, on unless `0`: on an HDR10 (PQ) output, a frame of a stream has the plane pass write PQ straight into the swapchain image, without SDL's RGBA16F back buffer and its PQ pass; the overlay, a toast and the stream menu are drawn into it as PQ too. Which path is used is logged once, and so is a frame that was not only the picture. |
| `NIGHTJAR_WAYLAND_HDR_DESCRIPTION` | Linux A/B switch, on unless `0`: on a Wayland desktop (not gamescope, no `ENABLE_HDR_WSI` layer), the PQ renderer's HDR10 swapchain is made pass-through on Mesa's Vulkan driver and Nightjar describes the surface itself (color-management-v1): the compositor's preferred description where that is PQ BT.2020 or its gamma 2.2 BT.2020 blending space (see `NIGHTJAR_WAYLAND_GAMMA22_PRESENT`), else PQ BT.2020 at the output's reference white and peak, followed when the output changes. With the setting HDR brightness follows the desktop, PQ BT.2020 at the default 203-nit reference with the content's MaxCLL instead, changed in place. Off, or where the compositor or driver cannot, Mesa's description stays (PQ at the default 203-nit reference). The end-of-stream `scanout:` line says which. |
| `NIGHTJAR_WAYLAND_DMABUF_REALLOC` | Linux A/B switch, on unless `0`: on a Wayland desktop, the GPU renderer's swapchain is made again when an acquire returns `VK_SUBOPTIMAL_KHR` (Mesa's answer to dmabuf feedback asking for other modifiers, such as a scanout tranche): at most every 2 s and 10 times per renderer. The count is in the `scanout:` line. |
| `NIGHTJAR_WAYLAND_SCANOUT_PROBE` | Linux A/B switch, on unless `0`: a stream on Wayland reads the compositor's globals, its preferred colour description and the surface's dmabuf feedback, and logs at its end a `scanout:` line with them, the swapchain's format, tearing and what stood against direct scanout. |
| `NIGHTJAR_PQ_LAUNCHER_WHITE` | Linux A/B switch, on unless `0`: on a PQ renderer, the launcher draws its white at the reference white the surface's description declares (Mesa's 203 nits, or Nightjar's), which the compositor shows at its own SDR white; streams draw as before. |
| `NIGHTJAR_WAYLAND_VRR_TEARING` | Linux A/B switch, on unless `0`: with Variable refresh rate Fastest (`vrr_tear_free` off), a VRR stream on a Wayland desktop presents Immediate (the driver marks the surface's tearing hint async) instead of Mailbox, so a picture that comes during a scan out shows at once. A compositor that discards such pictures ends it for the window until no stream lives in it (`present::TearingWatch`). On keeps Mailbox. `0` presents Fastest as On. |
| `NIGHTJAR_WAYLAND_GAMMA22_PRESENT` | Linux A/B switch, on unless `0`: where the compositor's preferred description is its gamma 2.2 BT.2020 blending space (KWin 6.5 and later on an HDR output) and the HDR brightness is the PC's, Nightjar describes the surface with that description and the present pass draws in it (gamma 2.2 from the range's minimum to the output's peak, with half a 10-bit step of ordered dither), so the compositor has nothing to convert and can scan the surface out without plane colour pipelines. Off: PQ at the output's reference white and peak, which KWin converts each frame. The `scanout:` line names the description. |

All are off unless set, but for the A/B switches that say otherwise.

### Source layout

| File | Role |
| --- | --- |
| `src/main.rs` | SDL setup, the main loop, switching between launcher and stream, the overlay |
| `src/cli.rs` | `--host`, `--app` and `--quit-on-exit` for game frontends, and a pairing link as the only argument |
| `src/play_link.rs` | **Copy link** and what an opened link to a game does |
| `src/link_channel.rs` | Hands a link to the open window (named pipe, Unix socket in `XDG_RUNTIME_DIR`) |
| `src/gui.rs`, `src/a11y.rs` | egui input from SDL events and painting with `SDL_RenderGeometryRaw`; screen reader access |
| `src/theme.rs` | Palette, Figtree type, the brand mark rasterized from its vector path |
| `src/ui.rs` | The launcher: screens, navigation and focus, the header |
| `src/ui/library.rs`, `src/ui/pages.rs`, `src/ui/settings.rs`, `src/ui/dialogs.rs` | PCs, Home, libraries and a game's page; a PC's pages, profiles, shortcuts and controllers; settings; dialogs, pairing and the waking card |
| `src/ui/launch_scene.rs`, `src/conn_test.rs` | The full-window connecting scene from Play until the stream takes the window; the card of a start that failed, with Try again, Stream settings and Test the network; the network test against Moonlight's port-test server |
| `src/ui/widgets.rs`, `src/ui/cards.rs`, `src/ui/files.rs` | Buttons, switches, rows and scroll areas; PC cards and covers; the shared folder browser |
| `src/console.rs` | What Home and the game page show, derived from what the PCs reported (no egui; unit-tested) |
| `src/hosts.rs`, `src/wol.rs` | Host list, mDNS discovery, serverinfo polling, pairing, app lists, cover art, the native library and session; Wake-on-LAN |
| `src/config.rs` | Settings, identity, paired hosts and saved libraries on disk |
| `src/pin_lock.rs` | The PIN lock, with the Android app's modes, grace time, backoff and hash format |
| `src/update_check.rs` | The update check and its notice (Windows, AppImage, macOS) |
| `src/self_update.rs` | Update now: which kind of copy this is, the checked download, the setup or AppImage hand-over |
| `src/self_update/package.rs` | Which package manager installed this copy, and its command for an update |
| `src/self_update/mac_app.rs` | Update now on a Mac: which bundles can be replaced, the copy out of the release's disk image and its check, the swap and the start of the new one |
| `src/update_net.rs` | The GET under both: WinHTTP on Windows, ureq elsewhere, redirects judged by `self_update.rs` |
| `src/crash_dump.rs` | Windows minidumps for unhandled crashes |
| `src/stream/mod.rs` | The running stream: its state, menu actions, clipboard and the end of the stream |
| `src/stream/render.rs`, `src/stream/notices.rs` | The picture loop (pump, pacing, present, beam race); notices and control events |
| `src/stream/negotiate.rs`, `src/stream/connect.rs` | What a launch asks for (mode, bitrate, codecs, color, HDR); the launch and session start |
| `src/stream/input.rs`, `src/stream/stats.rs` | Keyboard, mouse, touch and controller events; the overlay's statistics |
| `src/stream/pipeline.rs` | The session's decoder, audio renderer and listener |
| `src/stream/present.rs`, `src/stream/direct.rs`, `src/dmabuf.rs` | Video textures and pacing; the Windows draw pass; the Linux DMA-BUF import |
| `src/logfile.rs`, `src/logpipe.rs` | The persistent log file, and the diversion of stderr into it |
| `src/timing_csv.rs` | The client timing CSV |
| `src/gamepad.rs` | Controllers |
| `src/keymap.rs` | SDL scancodes to Windows virtual keys |
| `src/usb.rs`, `src/usb_linux.rs`, `src/usb_macos.rs`, `src/usb_macos_root.rs`, `src/usb_winusb.rs` | USB forwarding (the libusb transport and macOS's root helper are `../desktop-usb/`) |
| `src/media.rs`, `src/media_shim.c` | FFmpeg and Opus |
| `src/linux_video.rs`, `src/vulkan_video.rs`, `src/amd_decode.rs` | Linux: the VA driver and the decoder order; Vulkan video, the VA-API mapping and the CUDA copy into Vulkan; Mesa's low-latency decode flags |
| `src/second_screen.rs` | Dual screen mode: the second stream's process |
| `src/open_play.rs`, `src/autostart.rs` | When Nightjar opens, and Start Nightjar when I sign in |
| `src/power.rs` | Shutting down, restarting or sleeping the computer Nightjar runs on, from Home's Close Nightjar question |

## Credits

Copyright (C) 2026 RamazanKara. GPL-3.0-only.

Nightjar's desktop client ports logic and approaches from:

- [moonlight-qt](https://github.com/moonlight-stream/moonlight-qt) (GPL-3.0, Cameron Gutman
  and contributors): the keyboard table (`keyboard.cpp`), controller mapping
  (`gamepad.cpp`), the special key combos, the FFmpeg decoder setup and the D3D11VA surface
  copy under the device lock (`ffmpeg.cpp`, `d3d11va.cpp`), FFmpeg's Vulkan video on the
  renderer's own Vulkan device (`plvk.cpp`, as Moonlight V+ ships it), and the default
  bitrate curve.
- [Moonlight V+ PC](https://github.com/qiin2333/moonlight-qt) (GPL-3.0, qiin2333 and
  contributors): the Windows D3D11 draw pass and its tone mapping (`d3d11va.cpp`), AI
  enhancement with the GPU vendors' video super resolution and AMF's HQ Scaler
  (`amfsession.cpp`), the Windows touchpad input (`wintouchpad.cpp`), Linux USB forwarding
  through usbip-host, controller glyphs and quit combos, stream menu controls, crash dumps
  (`main.cpp`), the update check (`autoupdatechecker.cpp`), and the VA-API DMA-BUF import as
  Moonlight V+ ships it.
- Nonary's (Chase Payne) moonlight-qt fork (GPL-3.0): the reference for VRR pacing,
  tearing presentation and D3D11VA rendering that this client's pacing and decoder path
  were checked against. The Windows VRR sync switch `blank` (its D3D11 flip protection,
  `d3d11presentpolicy.h`) and what macOS reports about a display's refresh range
  (`macdisplaytiming.{h,mm}`) are ported from commit 19758e5e6.
- [moonlight-common-c](https://github.com/moonlight-stream/moonlight-common-c) (GPL-3.0),
  through `nightjar-core`.

[Figtree](https://github.com/erikdkennedy/figtree) is under the SIL Open Font License 1.1
(`assets/Figtree-OFL.txt`).

[sonora](https://github.com/dignifiedquire/sonora), a Rust port of WebRTC's audio processing
(BSD-3-Clause; the WebRTC project authors, Arun Raghavan and contributors, and dignifiedquire),
runs the microphone's noise suppression and automatic gain (`src/stream/mic_dsp.rs`). Its notice,
`assets/NOTICE-SONORA.txt`, ships in every package.
