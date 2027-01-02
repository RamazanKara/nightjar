# Android and desktop

[Nightjar docs](index.md) › [Reference](index.md#reference) · [Everything Nightjar does](features.md) · [Host feature support](PARITY-MATRIX.md)

Which Nightjar features each client provides: Android (phones, handhelds, tablets, Android TV and Fire TV) and the [desktop client](../protocol/desktop/README.md) for Windows, Linux and macOS. Both clients run the same Rust streaming engine and share much of their behavior through the `nightjar-policy` crate. Host requirements are identical for both and are listed in [host feature support](PARITY-MATRIX.md).

Downloads: an APK for Android; an installer and a zip for Windows (x86_64 and ARM64); `.deb`, `.rpm`, AppImage, Flatpak and `tar.gz` for Linux on x86_64 and aarch64; a single universal `.dmg` with `Nightjar.app` for macOS 13 or later on Apple Silicon and Intel ([installing](../protocol/desktop/README.md#installing)).

The tables below have no macOS or iOS column. The Mac client shares the desktop library, protocol and controls (including Bluetooth DualSense speaker and waveform haptics), decodes directly with VideoToolbox and draws with Metal (with ProMotion, `CADisplayLink` phase-lock vblank timing on macOS 14+, MetalFX spatial upscaling, optional **Own Space** window mode, and native Metal PyroWave decoding on Apple silicon); its differences and hardware checks are in the [macOS section](../protocol/desktop/README.md#macos) of the desktop guide. The [iOS and iPadOS client](ios.md) builds the same Rust + VideoToolbox + Metal + MetalFX + ProMotion stack for iPhone and iPad (iOS 16+) and adds Nightjar's mobile 6-mode touch engine, sculpted on-screen controller with layout editor, on-screen PC keyboard, CoreHaptics / Audio-to-Haptics, CoreMotion gyro fallback, camera QR pairing and safe-area / orientation controls.

On Mac, **Native touchpad gestures → Exclusive** can send trackpad swipes to a compatible PC while the focused stream captures the mouse. Opening the menu, releasing capture or switching windows gives the gestures back to macOS. [Some system gestures stay reserved](controls.md#nightjar-for-windows-and-linux).

[On iPhone and iPad](ios.md#using-the-launcher-on-iphone-and-ipad), the launcher follows the system text size on Auto, supports an edge swipe to go back and opens game actions on a long press. Share a game link or clip with the iOS share sheet. A widget opens the launcher without starting a game. On supported devices from iOS 16.2, a Live Activity can show stream status and elapsed time while Nightjar’s PIN lock is off.

| Status | Meaning |
| --- | --- |
| **Yes** | Provided by this client. |
| **Partial** | Provided, with the limitation in the notes. |
| **No** | Not provided by this client. |
| **N/A** | Does not apply to this platform. |

[Verification on our hardware](#verification-on-our-hardware) lists the features we have run on real devices, with dates and results.

## Library and PCs

| Feature | Android | Windows | Linux | Notes |
| --- | --- | --- | --- | --- |
| Discovery, manual addresses, IPv6, Wake-on-LAN | Yes | Yes | Yes | |
| Leave out PCs that were only discovered and did not answer on 30 days on which the app looked for them in their network | Yes | No | No | `HostManager::drop_stale_discoveries` at the start of the list, counted by its polls. LG TVs do the same. The desktop, iPhone and Apple TV apps poll and save a list of their own. |
| Startup screen: PCs, last game or a chosen game, with countdown and guard | Yes | Yes | Yes | The decision is shared (`nightjar-policy`'s `open_play`). |
| Launch at sign-in | No | Yes | Yes | Run value on Windows; a launch agent on a Mac; XDG autostart on Linux (a removed package leaves the per-user entry, which `TryExec` makes the desktop skip), the Background portal in a Flatpak. A start at sign-in waits up to a minute for the network. Android has no sign-in start. |
| "Continue" with the last game on the app icon's long press | Yes | No | No | An Android launcher feature. |
| First page: what a first stream needs, step by step, and why no PC shows | Yes | Yes | Yes | It names a missing network, mobile data only (phones and tablets) and, on Android, a VPN. |
| PIN and one-time PIN pairing | Yes | Yes | Yes | The PIN’s page says where it goes on the PC. |
| Approve a new device from a paired one | Yes | Yes | Yes | On a Rubylight host, for a device with Approve new devices or Host control. Home shows who waits; Pair another device is always in the PC's options, dimmed with the reason without the permission. |
| QR pairing | Yes | Yes | Yes | Android scans the code; the desktop pastes the host's pairing link. |
| Open a pairing link from a browser, a QR reader or the host console | Yes | Yes | Yes | Asks with the PC and its address first. On the desktop a link goes to the open window; the Windows installer and the Linux packages register the `rubylight:` scheme. |
| Copy link to a game's page | Yes | Yes | Yes | Also on iPhone, iPad and Mac. Not on a TV, which has no clipboard. The link format is `rubylight-protocol`'s `play_uri`, and what an opened link does `nightjar-policy`'s `play_link`: it shows the game and starts nothing. |
| Home, library, artwork and game pages | Yes | Yes | Yes | Both show Home once a paired PC has supplied its app list or its native library (Rubylight 3.0), and keep the last app list so Home works while the PC sleeps; app lists alone leave the list of PCs as the start page. Store shelves and the richer game pages need the native library on both. |
| Game details and stream settings | Yes | Yes | Yes | The PC supplies local facts and clips. **Stream settings** opens the stream controls for this game. On a known Steam game, **Get game info from Steam** uses the numeric ID with your consent. [Artwork and game info](console.md#artwork-and-game-info) |
| Second desktop | Yes | Yes | Yes | A private desktop for approved applications. The PC must [grant second desktop access](console.md#games-and-work) separately from pairing. Also on Mac. |
| Host Hub Sync (the PC's covers, settings the PC has set) | Yes | Yes | Yes | Kept on the device for when the PC is off. Hosts that advertise Hub Sync (Rubylight 7.0+). |
| Choose picture: another cover for a game or Desktop on this device | Yes | Yes | Yes | Choose a picture from this device, Nightjar’s tile or a cover from an optional SteamGridDB account. Also on iPhone, iPad and Mac. Android TV offers no pictures of the device; Apple TV and LG TVs show a cover chosen on the PC. Shared in `nightjar-policy`'s `game_info/choices.rs` and `console/pictures.rs`, kept by `nightjar-core`'s `console/pictures.rs`. |
| Group Home by collection | Yes | Yes | Yes | Needs a host that sends `collections` (Rubylight 3.7). Shared grouping in `nightjar-policy`. |
| Hide a game on this device | Yes | Yes | Yes | Per device; a **Hidden** chip in All games shows them again. |
| Store shelves, All games and the TV layout | Yes | Partial | Partial | The desktop Home has a row per store whose heading opens All games, and All games filters by All, Installed, each store and Other apps, as on Android. It has no **Not added** chip and no per-PC last-played row, because the desktop API does not provide that data, and no separate TV layout. |
| Launch, resume, leave and quit | Yes | Yes | Yes | **Leave** stops the stream. **Quit game** closes the game after confirmation. |
| Confirmation before a running game closes | Yes | Yes | Yes | |
| Launch curtain: the game's cover over the stream while it starts | Yes | Yes | Yes | With a PC that offers it. Android keeps its connecting screen up; the desktop draws the cover over the stream. |
| Pause and Resume game | Yes | Yes | Yes | In the menu or under **More → Power** when the PC offers [pausing](console.md#quick-suspend). Android also has **Pause on sleep**. |
| Pause and play | Yes | Yes | Yes | Keeps the idle first game in memory while starting another. The PC checks the device’s permission and available memory. [Switch games](console.md#a-games-page) |
| Generated frames: Lossless Scaling on the PC, on or off, and the game's own frame rate | Yes | Yes | Yes | On the Control Center’s **More → Picture** page, with a Rubylight PC that has Lossless Scaling. Changing it needs **Host control**. |
| Save, record and share clips | Yes | Yes | Yes | **More → Clips** saves to a PC with **Instant replay & clips** on. **Share** on a new clip uses the Android share sheet or copies the desktop file for pasting. Also available in the iOS share sheet. [Instant Replay](console.md#instant-replay) |
| Wake a sleeping PC from away through a wake relay | Yes | Yes | Yes | Both Android and desktop (Windows, Linux, macOS) can wake an offline PC from away through an enrolled relay with live status, Cancel and Retry. Desktop can also act as the LAN wake relay through **Settings → Streaming → Remote wake relay** (pausing automatically while streaming) or `nightjar wake-relay`; Android TV (GitHub build) can act as the relay through the same switch. |
| Continue here | Yes | Yes | Yes | Home shows the device playing the game and offers to move the stream. Requires `session.continue_here`, View and Launch. |
| Join co-op | Yes | Yes | Yes | |
| Microphone only | Yes | Yes | Yes | A session that sends only this device's microphone, on hosts that offer it, for a device with Launch. |
| Restart, shut down or sleep the PC; one-tap host updates | Yes | Yes | Yes | In the PC's options, launcher and Control Center, where the host offers it and allows it for this device. See [the PC's power and host updates](console.md#the-pcs-power-and-host-updates). |
| Quick resume and quit on leave, per game | Yes | Yes | Yes | Off by default (**Settings → App**). |
| Remote Monitor and Input-only entries | Yes | Yes | Yes | Remote Monitor sends no input, microphone, clipboard or commands. |
| Input-only on any PC | Yes | Yes | Yes | Off by default. A 640×360, 30 fps, 500 kbps stream that is neither shown nor played. |
| Settings per PC and per game, profiles by network, mobile data cap | Yes | Yes | Yes | |
| The value of the profile in use at the setting itself | Yes | Yes | Yes | Desktop: every setting a profile can hold shows the profile's value, and a change there is saved in the profile. Android: resolution, frame rate, bitrate, codec and HDR on **Video** say the profile's value, and a change there is saved in the main settings. |
| Profile for this screen | Yes | Yes | Yes | A stream started on that screen uses the profile, ahead of the network choice. |
| Quick settings | Yes | Yes | Yes | Smoothness, picture, sound and controls share one page. Each choice changes its own setting. Search reaches the other sections, including **Expert**. |
| Window modes (`Fullscreen`, `Borderless`, `Windowed`, macOS `Own Space`) | N/A | Yes | Yes | With the default trackpad mode, **Own Space** keeps three-finger swipes and Mission Control available for switching apps. It also works with screen sharing. During input capture, **Send system keys** sends `Cmd+Tab` and Mission Control’s keys to the PC where macOS allows it. Own Space is the default on a Mac; `Borderless` covers the notch of a MacBook that has one. |
| Settings search | Yes | Yes | Yes | Desktop: the search field or Ctrl+F. |
| Only the settings changed from their defaults | Yes | Yes | Yes | Android: the **Customized settings** page, whose rows lead to the setting. Desktop: **Customized only** under the search field. |
| Settings presets (Native, Desktop text, Enthusiast, Smooth TV, Wi-Fi / Away, Battery saver) | Yes | Yes | Yes | Apple TV also has 1080p and 1440p at 120 fps, on a TV with those modes. |
| Own profiles beside the presets, chosen and turned off with one press | No | Yes | Yes | Also in Quick settings on desktop, iPhone, iPad, Apple TV and LG TVs. On Android the Profiles page chooses the active profile. |
| Preview pictures for Frame pacing, HDR, Upscaling and Video scaling | Yes | Yes | Yes | |
| PIN lock | Yes | Yes | Yes | Android can also lock individual PCs. |
| Launching from a launcher or frontend | Yes | Yes | Yes | Android: TV home screen, Beacon, ES-DE, Daijisho, Pegasus and shortcuts. Desktop: `nightjar --host … [--app …] [--quit-on-exit]`, or moonlight-qt's `nightjar stream … …` with its stream options. |
| Host software in the PC's details, host web UI button | Yes | Yes | Yes | |
| Interface scale, high contrast, reduced motion | Yes | Yes | Yes | On Linux, **Follow system** leaves motion on, since there is no system setting to read. |
| Screen reader | Yes | Yes | Yes | Android: TalkBack. Desktop: the platform accessibility API (UI Automation on Windows, AT-SPI on Linux, VoiceOver on macOS, iPhone and iPad). Not on Apple TV, where VoiceOver follows the system's own focus, which Nightjar does not use. |
| Languages | Yes | Yes | Yes | The same 15 languages everywhere. Desktop CJK, Cyrillic, Polish, Turkish and Vietnamese text uses a system font ([Translations](TRANSLATIONS.md#desktop)). |
| Theme (System, Light, Dark, OLED black) | Yes | Yes | Yes | |
| Update check | Yes | Yes | Partial | Android outside Google Play and Obtainium, automatically or with **Check for updates now**; Windows, the AppImage and the Mac app likewise: automatically at most once every 12 hours with **Check for updates automatically**, and on request with **Check for updates now**. A deb or rpm checks too. Flatpak, AUR and Scoop copies update through their package manager, which About names. Where Nightjar checks itself, **Beta releases** (off by default) offers pre-releases too. |
| One-click update | Yes | Yes | Partial | Android outside Google Play; the installed Windows copy runs the new setup with its progress window and restarts, the AppImage replaces its file and restarts. Size and SHA-256 are checked first. A portable Windows copy, a deb and an rpm keep the link to the release page; Flatpak, AUR and Scoop copies update through their package manager. |
| Problem reports and crash records | Yes | Yes | Yes | Redacted problem-report export on both; the desktop also writes redacted logs to its logs folder, and on Windows a minidump for each crash. |
| Backup and restore settings and PCs | Yes | Yes | Yes | One file, encrypted with a password; the pairings only if you include them. Android and the desktop each read only their own backups, since their settings differ. Android also keeps backups in a folder you choose and sends them through a PC ([Backup and sync](settings.md)). |

## Picture

| Feature | Android | Windows | Linux | Notes |
| --- | --- | --- | --- | --- |
| H.264, HEVC and AV1 hardware decoding | Yes | Yes | Yes | Before a stream, the desktop decodes a test picture of each format and offers the PC only what the hardware decodes. Windows: D3D11VA, without CPU copies. Linux: VA-API, then Vulkan video, then V4L2 M2M (ARM handhelds and boards), then NVDEC; NVIDIA with nvidia-vaapi-driver decodes with Vulkan video, then NVDEC. VA-API and Vulkan video pictures stay on the GPU on both renderers, and NVDEC's are copied into the GPU renderer by CUDA; where a mapping cannot be made, the log says why and the pictures go through memory. A decoder that gives up mid-stream hands over to the next one, with a notice. |
| HDR10 | Yes | Yes | Yes | New Android installs use **Auto**. Updates keep the existing choice. Linux presents HDR10 PQ (BT.2020) where the compositor offers it, with the host's mastering metadata, else scRGB; under gamescope it asks the swapchain. |
| Client-side 3D LUT color calibration (`.cube`) | Yes | Yes | Yes | Separate per-display SDR and HDR10 `.cube` slots (up to 65³, `RGBA16F` trilinear lookup) under **Settings → Video → More**, plus an instant session A/B toggle in the Control Center's **Picture** section. Applied once to the video image after upscaling, tone mapping and Frame Warp; overlays stay untouched; Dolby Vision and HLG bypass explicitly. Also supported on macOS (Metal via `SDL_GPU`). |
| Turn on this screen’s HDR for HDR streams (setting) | N/A | Yes | N/A | On by default, for streams with HDR turned on by hand, and put back afterwards. Android's system does this itself; no Linux desktop offers apps a common switch for it. |
| HDR brightness follows the desktop (setting) | N/A | N/A | Yes | Off by default: the stream keeps the PC's absolute HDR brightness. Android hands HDR to the system and Windows maps it itself, so only a Wayland desktop has the choice. |
| HDR10+ | Yes | No | No | |
| HLG | Yes | Yes | Yes | The desktop draws HLG through the BT.2100 inverse OETF and OOTF for the display's peak; on Linux for hardware-decoded pictures. |
| Dolby Vision | Yes | Yes | No | Profiles 8.1 (HEVC) and 10.1 (AV1). Windows draws them on the HDR10 base layer, with the tone map's peak from the Dolby Vision metadata. |
| 10-bit SDR color | Yes | Yes | Yes | Offered only when this device's decoder outputs 10-bit pictures. |
| Sharper colored text (YUV 4:4:4) | Yes | Yes | Yes | See [Sharper colored text](#sharper-colored-text-yuv-444). |
| PyroWave | Yes | Yes | Yes | Decoding, the bandwidth test, pace calibration and PyroWave's own automatic bitrate (`nightjar-policy`). When the decoder falls behind, the desktop skips to the newest frame. |
| Whole frames under VRR (setting) | N/A | Yes | N/A | Automatic by default, in Display & image: Nightjar's wait for the scan line, with Windows V-Sync on a screen Nightjar found not to refresh on present (kept across starts), or Windows V-Sync from the start by choice. Nightjar's wait presents with sync interval 1 when waiting for a scan would cost the next picture its turn, shown whole at the next refresh. Only Windows waits on the scan line; Android, macOS and Linux show whole frames through the system or synchronised flips ([Real VRR](real-vrr.md#tear-free-vrr-on-windows)). |
| Upscaling (FSR 1, SGSR 1, MetalFX, Windows AI) | Yes | Yes | Yes | Windows also offers the GPU's video upscaler (**AI enhancement**); macOS 13+ offers **MetalFX** spatial upscaling. |
| Render through Vulkan | Yes | N/A | N/A | Desktop has its own immediate presentation modes. |
| Direct to screen | Yes | N/A | N/A | On Android 12+, PyroWave hands its pictures to the compositor itself in Balanced and Ultra low latency. **Fastest, may tear** uses a shared Vulkan front buffer for MediaCodec and PyroWave in Low latency and Ultra low latency with VRR off. |
| Renderer choice (**Settings → Expert**) | N/A | N/A | Yes | Automatic starts on OpenGL and switches to the GPU (Vulkan) renderer when a stream needs it. You can also select either renderer directly. |
| Custom Vulkan GPU drivers (Adreno and ARM Mali / MediaTek) | Yes | N/A | N/A | Import Adreno or Mali/MediaTek (PanVK/Mesa) Vulkan driver ZIPs on arm64 Android for PyroWave and the Vulkan video renderer (H.264, HEVC, AV1) with automatic system-driver fallback. |
| Resolution, fractional refresh, virtual display, display arrangement | Yes | Yes | Yes | |
| Live monitor switching (`Ctrl+Alt+Shift+F1`–`F12`) | Yes | Yes | Yes | Switches capture across active PC displays mid-stream without disconnecting on hosts that support it (Rubylight 6.5.3+, keyboard permission); joined guests follow automatically. |
| Split screen | Yes | Yes | Yes | Two games from two different PCs on one screen, side by side or top and bottom, each side with half the resolution, a share of the bitrate, its own PC's profile, sound output, microphone and controllers, and one Control Center for both. Any host. Android TV uses two game windows. Phones and tablets need activity embedding, available on most devices since Android 12L. [Split screen](split-screen.md) |
| Dual screen mode | Yes | Yes | Yes | Off by default. A second stream of the same game on a second screen (the desktop: full screen on another monitor), with sound, controllers and the microphone on the first. Needs a host with `SecondScreenVersion` (Rubylight 3.11). |
| Ready the decoder for folding | Yes | N/A | N/A | Foldables: a fold or turn needs no decoder restart. Off by default. |
| Variable refresh rate | Yes | Yes | Yes | See [Variable refresh rate](#variable-refresh-rate). |
| Frame pacing modes | Yes | Yes | Yes | One row on the main page: Ultra low latency (not on macOS), Low latency, Balanced, Balanced with FPS limit and Smoothest video. At the screen's own frame rate Balanced gives each frame a refresh of its own: by its time on the PC on Windows and Linux, in turn under KMS, the next free refresh on Android. macOS shows the newest frame at each refresh. |
| Take back display queue delay | Yes | N/A | N/A | Automatic on a fixed refresh. Desktop has no compositor display queue to watch. |
| Lower refresh rate | Yes | N/A | N/A | Off, On, or On and matched to the game. |
| Keep TV video smooth (automatic, `CompositorWatch`) | Yes | N/A | N/A | No setting: `CompositorWatch` detects dead `OnFrameRendered` callbacks or sustained post-handoff display judder with steady decoder output and enables an invisible `1×1` transparent child `SurfaceControl` (`SurfaceView`, API 29+, ticked every `1000 ms` off the UI thread), escalating immediately to the 1 dp opaque corner heartbeat when stalls persist. After it brought the callbacks back in two streams within a week, the next stream on that output starts with the layer and checks it once (`TvCompositorHistory`), at any frame rate, also above the refresh rate the TV reports. TVs with MediaTek's own display software (hardware `mt5896` or `mtktv`, any maker) have the layer from before the stream connects, and with it the first picture, to its end, because a layer added later can hold the picture up there; the watch then only reports what it sees (`CompositorWatch: keepalive on from the start`), and the stream report names the layer (`TV display:`). TCL's TVs (such as the C6K) with the TV maker's fix (T653T01/0012T01 V655, T653T02/0012T02 V339) keep the watch alone. MediaTek's other TV chips keep the watch too, since the layer can cost up to a refresh of delay ([measurements](measurements.md#picture-stall-when-the-keepalive-starts-late-on-a-mediatek-tv)). Android TV compositor behaviour only; desktop has no counterpart. |
| Phase-lock frame timing | Yes | Yes | Partial | Windows uses DXGI frame statistics, or the desktop compositor's (DWM) clock where there are none; Linux uses X11 (EGL/GLX sync control), Wayland (`wp_presentation` + DMA-BUF explicit syncobj), KMS, and DRM vblank (including the GPU/Vulkan renderer); macOS 14+ uses `CADisplayLink` vblank latch timing. |
| Early decode (PyroWave) | N/A | Yes | Yes | Off by default; see [early decode](early-decode.md). |
| Screen during a stream: on, or off after a time without input | Yes | Yes | Yes | On by default. After that time the device's own screen timeout or screensaver takes over ([Screen during a stream](video-and-latency.md#screen-during-a-stream)). On a computer the stream runs on; on Android it is kept or ends as when you leave Nightjar. Not on iPhone, iPad and Apple TV, where the system stops the app with the screen, and not on an LG TV. |
| Rotation, picture-in-picture, external displays | Yes | N/A | N/A | The iPhone and iPad app shows a stream [on a connected monitor](ios.md#stream-on-a-monitor-or-tv) too. |
| Switch apps while streaming | Yes | N/A | N/A | On Android a regular single-screen stream can stay connected for up to two minutes without picture-in-picture. Video still uses data. [Limits](recovery-and-quality.md) |
| Safe fit, Picture position, Landscape (either side), Flip screen 180° | Yes | N/A | N/A | For a phone's camera cutout, curved edges and a controller plugged in on either side. |

### Sharper colored text (YUV 4:4:4)

Both clients have one setting, **Sharper colored text** (Off or Automatic), decided the same way in `nightjar-core`: **Automatic** asks for true 4:4:4 where this device decodes it and the PC encodes it, else full chroma packed into a stream that any HEVC or AV1 hardware decoder handles. True 4:4:4 needs a 4:4:4 decoder; the software decoder has one, few hardware decoders do. PyroWave has its own chroma modes. Before a stream starts, the desktop checks the PC's modes and each codec against this device's decoder and offers only those whose pictures come out as 4:4:4; otherwise the stream starts in 4:2:0 and states the reason, and a PC that refuses full chroma after the launch gets the stream again without it.

- **Windows.** GPUs whose decoder supports HEVC 4:4:4 (8- and 10-bit; NVIDIA and Intel, as AYUV, Y410 and Y416 surfaces) decode it in hardware, drawn by the plane shader. AMD decoders have no 4:4:4.
- **Linux.** Packed full chroma from VA-API and Vulkan video is rebuilt on the GPU. On the GPU renderer, Intel's VA-API decodes true 4:4:4 in hardware, and NVDEC's 10-bit 4:4:4 is drawn by the plane shader.
- **With 10-bit SDR color.** With **Sharper colored text** on **Automatic** and **10-bit SDR color** on, a PC that encodes HEVC 4:4:4 10-bit streams both at once where the decoder check passes it; otherwise the PC provides either 4:4:4 or 10-bit SDR, not both. When HDR takes priority over YUV 4:4:4, the notice says so.
- **Android** asks only for 8-bit 4:4:4: its media API lists no 10-bit 4:4:4 profile.

### Variable refresh rate

- **Desktop.** Frames are presented on decode with tearing for VRR, with host-time pacing, or with V-Sync. On a display that keeps its own refresh rate, the stream waits for each refresh: on Windows in fullscreen when it runs below about 70% of that rate (a faster stream there still tears), on Linux when the graphics driver reports that the display is not running VRR.
- **Android.** **Variable refresh rate** can be turned on. On Android 16 with a screen that supports adaptive refresh rate (ARR) Android matches the refresh rate to the stream; on any other screen the stream runs at the screen's highest refresh rate, with frames still on its refresh grid. Under ARR the stream votes for its own frame rate instead of 0, which would leave a game at Android's 60 Hz default. The overlay flags a screen that presents only half the rendered frames for 3 seconds.

Android needs no scan-line check: SurfaceFlinger never flips mid-scan.

## Stream quality and the network

| Feature | Android | Windows | Linux | Notes |
| --- | --- | --- | --- | --- |
| Bitrate | Yes | Yes | Yes | **Auto** uses recent measurements from the same PC and network when available. **Adjust sooner** reacts earlier to lost frames. **Manual** requests a fixed rate. An existing mixed choice stays **Custom** until edited. |
| Stutter relief | Yes | Yes | Yes | Nightjar lets an active bitrate controller handle loss. Otherwise, a compatible PC can try a lower rate for the current stream. The stream reports the change. [Undo the trial](stream-health.md#what-auto-changes) |
| Automatic resolution and frame rate | Yes | Yes | Yes | |
| Change bitrate / frame rate during a stream | Yes | Yes | Yes | |
| Error correction choice and the loss report | Yes | Yes | Yes | Under **Settings → Debug** on both; the PC's setting by default. |
| Auto-reconnect | Yes | Yes | Yes | On by default. A confirmed local decoder failure can use one simpler, resume-only attempt within the same retry budget. |
| Network dropout timeout | Yes | Yes | Yes | |
| Wi-Fi and link speed reported to the PC | Yes | Yes | Yes | |
| Stream Doctor: the cause, one-tap fixes with undo, upscaler advice, OEM 60 Hz hints | Yes | Yes | Yes | The PC's stage report needs a PC that offers it (Rubylight); Android 15/16 OEM 60 Hz unlock steps show on Android when a phone clamps high-refresh streams. |
| Stream tips on Home | Yes | Yes | Yes | An eligible tip for an Auto setting includes **Undo**. A setting the player chose stays under their control. LG TVs measure loss and picture transfers. A tip about heat needs a device that reports throttling. |
| Speed test and PyroWave pace calibration | Yes | Yes | Yes | **Settings → Streaming → Connection test** and **Settings → Debug → PyroWave pace calibration**, and both in each PC's settings; with several paired PCs you choose the PC. |
| Connection test | Yes | Partial | Partial | The desktop's **Connection test** reports ping, jitter and loss and measures the download speed, on PCs that offer the test; it has no network path or delay test. Its **Remote access** check verifies the paired PC over HTTPS. |
| Why no first picture came | Yes | Yes | Yes | The PC’s own reason and what to do. A PC that keeps its reason (Rubylight) gets 20 seconds for its first picture, any other 10. |
| The first game says how to open the menu and leave | Yes | Yes | Yes | One line, once, for the input in hand. |
| Test the network after a failed start | Yes | Yes | Yes | Moonlight's port-test server checks whether a firewall blocks the streaming ports. Android also runs the check by itself after some failed connections; the desktop runs it only when you choose it. |
| Play away from home | Yes | Partial | Partial | Android has the Tailscale setup guide; the desktop has the **Remote access** check only. |
| Stream traffic priority | Yes | Yes | Yes | The engine sets socket and thread priorities on Android and Linux, and thread priorities on Windows. |

## Sound

| Feature | Android | Windows | Linux | Notes |
| --- | --- | --- | --- | --- |
| Stereo, 5.1, 7.1 and loss concealment | Yes | Yes | Yes | |
| 7.1.4 (12 channels) | Yes | Yes | No | Offered when the output has 12 channels and the PC reports 7.1.4. Windows plays it through WASAPI; SDL, used on Linux, opens at most 8 channels. |
| Audio passthrough | Yes | Partial | Partial | Android offers Automatic, Dolby Digital only, Dolby Digital Plus only, or Dolby Digital for optical and older ARC receivers where the output takes it. Automatic also supports PCM. Desktop supports PCM. |
| Couch Party Audio (`0x554C`) | Yes | Yes | Yes | Game/voice balance, voice ducking (Off, Subtle -6 dB, Clear -12 dB), per-guest volume/mute/stereo pan, and PC speaker mirroring for the session owner in the Control Center's **Audio** section (Rubylight 7.0+). |
| Per-game "Play audio on the PC too" | Yes | Yes | Yes | Per-PC, per-profile and per-game audio routing override without changing the global setting. |
| Microphone | Yes | Yes | Yes | |
| Echo cancellation | Yes | Yes | Yes | **Automatic**, **On** or **Off**. Automatic turns it off with headphones. Windows uses its Voice Capture DSP, but a chosen microphone device bypasses it (with a notice); Linux needs the PipeWire or PulseAudio echo-cancel module; macOS records the default microphone without echo cancellation (with a notice). |
| Pause sound and microphone during a call | Yes | N/A | N/A | A phone call always pauses both. **During calls** keeps them on for calls in other apps, and **Keep playing** does so for one call. The game also gets quieter while the assistant or a navigation app speaks. Desktop systems have no call state. |
| Microphone gain | Yes | Yes | Yes | |
| Noise suppression, automatic gain, microphone button | Yes | No | No | |
| Spatial sound | Yes | Yes | Yes | Off by default. Rendered by Android's spatial audio (12L or newer), Windows' spatial sound (up to 7.1.4) or Apple's spatial mixer (7.1, headphones); otherwise by the PC's headphone surround, always on Linux. Head tracking on Android only. |
| The PC's night mode and headphone surround | Yes | Yes | Yes | In the Control Center's **Audio** section, on hosts that offer them. |

## Controls

| Feature | Android | Windows | Linux | Notes |
| --- | --- | --- | --- | --- |
| Stream menu | Yes | Yes | Yes | A single page of actions with **More** for the rest. The wheel is a shortcut into the same menu. Available actions depend on the stream, device and PC. |
| Controller editor (**Settings → Controller**) | Yes | Yes | Yes | On desktop, select a control on the controller picture, then press the button to send. Android also offers on-screen controls. [Controller editor](controls.md#the-controller-editor) |
| Controllers and per-model mapping | Yes | Yes | Yes | The desktop drives rumble, motion, touchpads, LEDs, battery and DualSense features through SDL's gamepad API. |
| Controller remaps for one PC or game | Yes | Yes | Yes | Buttons, back paddles, sticks and triggers, layered over the main mapping ([remaps for one PC or game](controls.md#remaps-for-one-pc-or-game)). The rule is shared (`policy/src/controller/map_layers.rs`); also on iPhone, iPad, Apple TV and webOS. |
| Controller test, stick and trigger dead zones, Back button | Yes | Yes | Yes | Controller Studio previews simulated or physical input and plots the response curve. Android's **Tune dead zones** previews changes before applying them to all controllers. Desktop also offers per-controller dead zones. |
| Steam Controller (2026) direct HID | Yes | Yes | Yes | Direct USB (`28de:1302`) and wireless receivers (`28de:1304` and `28de:1305`) HID driver forwarding dual capacitive trackpads, back grips, stick touch, gyro, haptics (`0x5504`), settings (`0x5505`) and firmware attributes, yielding cleanly when forwarded over USB. |
| [Your Steam layout for each game](controls.md#your-steam-layout-for-each-game) | N/A | N/A | Yes | Steam on this device uses the layout of the streamed game (`policy/src/steam_layout.rs`). Needs Steam Input, which only a computer has. |
| Steam Deck Game Mode (gamescope) | N/A | N/A | Yes | Under gamescope the Flatpak opens fullscreen without a border; built-in controls stay in Xbox mode under Automatic (gyro/accel engage when pinned to PlayStation or Nintendo), the pointer hides while the controller is used, and Start+Back opens the Control Center since Steam keeps the Guide button. [Steam Deck](steam-deck.md) |
| Extra buttons: touchpad click, Share / Capture, paddles | Yes | Yes | Yes | The desktop maps every SDL button. |
| DualSense, Xbox and Switch Pro USB drivers | Yes | N/A | N/A | SDL handles these controllers on the desktop. |
| DualSense speaker and haptics over Bluetooth | No | Yes | Yes | The desktop (Windows, Linux and macOS) sends Sony's Bluetooth audio reports through its own HID handle. Android without root lets no app send those reports to a Bluetooth controller, so there they need USB. [DualSense audio and haptics](dualsense-haptics.md#bluetooth-on-windows-linux-and-macos) |
| Sculpted on-screen controller, mobile FPS touch zones & custom KBM buttons | Yes | No | No | Dark-metal on-screen controller (double-ring analog sockets, ruby press glow), Touch area, per-controller layouts, floating WASD with push-to-sprint, floating analog sticks, stealth camera look with tap clicks, custom keyboard/chord/mouse/scroll buttons (Hold/Toggle/Aim-while-holding), and FPS presets. |
| Per-game touch controls | Yes | No | No | |
| Magnifier over the stream | Yes | Yes | Yes | One geometry in `nightjar_policy::magnifier` ([Magnifier](controls.md#magnifier)). Android needs a renderer that draws the picture itself; the desktop, iPhone and iPad draw it through the texture while it is open. Not on a KMS plane, Apple TV or webOS. |
| Touch modes (trackpad, direct, multi-touch, local cursor) | Yes | Partial | Partial | The desktop sends native touch only, with three- and four-finger taps on a touch screen of Windows or Linux. Its touch defaults intentionally differ from Android's: three-finger tap opens Control Center and four-finger tap the keyboard, and pinch-to-zoom is on (Android defaults to keyboard, none and off). |
| Zero-latency host cursor shapes & position sync (`0x5540`/`0x5542`) | Yes | Yes | Yes | Draws the host's own cursor locally at your display's refresh rate in Android Local cursor and desktop Desktop pointer and **Captured** mouse mode (synced host cursor sprite overlay). |
| Smooth over lost frames | Yes | Yes | Yes | [Renderer and HDR limits](video-and-latency.md#smooth-over-lost-frames). Android Vulkan, PyroWave or OpenGL ES, Windows D3D11, Linux Vulkan and Apple Metal. No access to decoded pictures on webOS. |
| Frame Warp 2 (3D rotational homography & crosshair lock) | Yes | Yes | Yes | 3D perspective turn, scanout-lead prediction, joint stick+gyro learning, central crosshair lock and HDR-safe edge fades. Android: Vulkan, or OpenGL ES without upscaling, and PyroWave's own renderer with its upscaling and HDR; not with Full chroma. Desktop: every presenter, macOS through Metal; with beam racing one shift per frame. |
| Smooth over lost frames (motion cover, `0x5559`) | Yes | Yes | Yes | The last whole frame moves on with the camera while the next ones are missing. Drawn by every path that draws Frame Warp, with it or alone. |
| Frame generation | Yes | Yes | Yes | Predicted frames in the refreshes between two frames of the stream, without added delay. Off by default, per PC and per game too. Drawn by the GPU renderers; a stream that cannot have it says why. |
| Keyboard, mouse and pen | Yes | Yes | Yes | The desktop also sends pen rotation. |
| Send system keys: In full screen | Yes | Yes | Yes | With **Send system keys** on **In full screen**, Alt+Tab, the Windows key and similar stay with this device while the stream is in a window (Android: split screen or a window). |
| System keys here or on the PC | Yes | Yes | Yes | A stream hotkey (**Ctrl+Alt+Shift+G**) and a Control Center row; the choice holds until the stream ends. Android needs a physical keyboard. Not in gamescope or on a TV. |
| On-screen PC keyboard | Yes | Yes | Yes | Android adds German and French legends, size, opacity and key repeat; the desktop has a Standard and a Compact size. |
| Keyboard follows text fields | Yes | Yes | Yes | A setting on both, on by default. Android opens it only after a tap, click or key of the player's own; the desktop opens it for any field, but not while a controller is played with (`controller/play.rs` in `protocol/policy`). The LG app does the same with the TV's keyboard (`text_follow.rs`). |
| Keyboard layout reported to the PC | Yes | Yes | Yes | |
| Saved key chords, import and export | Yes | Yes | Yes | Same file format on both clients. |
| Stream hotkeys, changeable | Yes | Yes | Yes | One table for both clients. Mouse mode, clipboard, fullscreen, minimize and the shortcut list are desktop-only; the local cursor is Android-only. |

## Sharing with your PC

Each sharing feature appears only when the host reports it and allows it for this device.

| Feature | Android | Windows | Linux | Notes |
| --- | --- | --- | --- | --- |
| Clipboard text from the Control Center, host commands | Yes | Yes | Yes | |
| Clipboard sync | Yes | Yes | Yes | |
| Clipboard images | Yes | Yes | Yes | |
| Files | Yes | Yes | Yes | |
| Shared folders | Yes | Yes | Yes | |
| USB devices | Yes | Yes | Yes | The question on plug-in, the list **USB devices**, the PC's one step and devices that are there before the game are the same everywhere; which device is asked about comes from one table in `nightjar-policy`. **Ask about USB devices** turns the question off, **Automatic USB forwarding** keeps everything here. What the system asks differs: Windows for administrator rights (never for a device shared in `usbipd-win`), Linux for a password (not where a polkit or udev rule allows it), macOS for a password once for a model, Android for its own permission. iPhone, iPad, Apple TV and LG TVs hand no USB device over, and the search in Settings says so. |

## Diagnostics

| Feature | Android | Windows | Linux | Notes |
| --- | --- | --- | --- | --- |
| Performance overlay: Compact, Statistics, Debug, host CPU and GPU, the PC's video encoder load | Yes | Yes | Yes | The desktop also shows the host's pipeline frame rates. |
| Choose the values in the small overlay | Yes | Yes | Yes | Android: **Customize performance HUD**. Desktop, iPhone, iPad and Apple TV: **Visible metrics** for Compact. LG TVs draw Statistics only. |
| This device's battery draw, time left and heat in the statistics; a message when heat slows it down | Yes | Yes | Yes | Windows reports no heat. iPhone and iPad report charge and heat, no watts. [Details](video-and-latency.md#battery-and-heat-of-this-device) |
| Input latency test, decoder benchmark, timing CSV | Yes | Yes | Yes | The desktop has the latency benchmark page (input latency test and decoder benchmark) and exports statistics and the timing CSV. |

## Verification on our hardware

Our test devices include a Retroid Pocket 6 (Snapdragon, Android 13), a Galaxy Z Fold7, a TCL C6K TV (MediaTek, Android 14), a Windows laptop with a Radeon 780M, a Windows PC with a Radeon RX 7900 XT, and an Intel NUC that runs Nightjar for Linux. CI builds and tests the desktop client on Windows, Linux and macOS. For an automated hardware run, use a fresh, authorized device session with an isolated `RunManifest`. The table records measurements from specific runs. The release notes record later device runs.

| Feature | Device and date | Result |
| --- | --- | --- |
| QR pairing | Retroid, 2026-10-28 | A pairing link adds and pairs the PC without a PIN; a forged certificate is refused. |
| TV layout | TCL C6K, 2026-10-28 | Rows, presets, dark theme and screen edges. |
| Confirmation before a running game closes | Retroid, 2026-10-28 | Cancel keeps the running game; confirming starts the new one. |
| Settings that open on the main rows | Retroid, 2026-10-28 | Each section shows its main rows; "More … settings" opens the rest in place. |
| Hardware decoding | Retroid and TCL C6K, 2026-10-28 | Snapdragon low-latency HEVC and H.264 at 120 fps; MediaTek's short queues on the first configure. |
| HDR10, HDR10+ | TCL C6K, 2026-10-28 | AV1 HDR10; HEVC and AV1 shown as HDR10+, also through **Render through Vulkan**. |
| HLG | Retroid, 2026-10-28 | PyroWave HLG on screen through the per-device window probe. |
| Dolby Vision | TCL C6K, 2026-10-28 | Profile 8.1 over HEVC and 10.1 over AV1 on the TV's Dolby Vision decoders, on a pre-release build. |
| 10-bit SDR | Windows laptop, 2026-10-28 | 2305 HEVC Main10 and 2436 AV1 frames decoded with HDR off; 8-bit unchanged. |
| YUV 4:4:4 | Windows laptop, 2026-10-28 | The decoder refused the 4:4:4 test pictures; the stream used 4:2:0 and stated the reason. |
| Render through Vulkan | TCL C6K, 2026-10-28 | HDR10 and HDR10+ shown. The TV presents fewer frames than the stream carries, and the pace message reports it. |
| VRR on the desktop | Windows PC and laptop, 2026-10-29 | On a 240 Hz FreeSync panel the stream stays on decode, and 12% of a 60 fps stream's presents land mid-scan. The laptop's fixed 120 Hz panel switches to V-Sync 2.2 s into the stream ([measurement](https://github.com/RamazanKara/Rubylight/blob/main/rust/performance/2026-10.md#october-29-nightjar-desktop-on-a-vrr-panel-and-a-fixed-one)). |
| Refresh rate on Android | Retroid, 2026-10-29 | HEVC 1080p120 with a 60 Hz test pattern: the game's rate (59.959 Hz) was detected 7 s after the stream started, with one vote in 70 s. |
| Error correction and the loss report | Retroid, 2026-10-28; NUC, 2026-10-27 | Automatic asked the PC to follow, one loss report a second, none refused. NUC on shaped links ([measurement](https://github.com/RamazanKara/Rubylight/blob/main/rust/performance/2026-10.md#october-27-client-error-correction-and-a-link-test-before-the-first-bitrate-nuc)). |
| Test the link before starting | NUC, 2026-10-27 | Measured worse than without it, so it stays off by default (same measurement). |
| Audio passthrough | Retroid, 2026-10-28; Windows, 2026-10-27 and 2026-10-28 | PCM stereo to the AAudio output; PCM stereo and 5.1 on Windows. |
| Microphone, echo cancellation | Retroid, 2026-10-28 | The PC received the voice; **Automatic** follows a headphone plug. |
| Microphone gain and mute | Retroid, 2026-10-28 | 400% and 25% gain differ by 24 dB at the PC without clipping; a missing effect is named; the mute button mutes and keeps its position. |
| Extra controller buttons | Retroid, 2026-10-28 | Mapped buttons reached the PC as the DualSense touchpad click and as Capture on a Switch Pro Controller. |
| On-screen controls | Retroid, 2026-10-28 | The Modern pad reached the PC, also in portrait. |
| Keyboard follows text fields | Retroid and Windows, 2026-10-28 | Text, number and password fields open the matching keyboard; a closed keyboard stays closed for its field; the stream moves up above it. On Windows, the PC's text-field notices reach the client. |
| Keyboard layout reported to the PC | Windows, 2026-10-28 | The PC logged the reported layout. |
| Clipboard sync and images | Retroid, 2026-10-28 | Text both ways, including accents and emoji; a PNG with alpha both ways. |
| Shared folders | Retroid, 2026-10-28 | Browse, byte-exact download, upload, and cancelling a large upload; 36 of 36 host-side checks. |
| USB forwarding | Retroid and Windows laptop, 2026-10-28 | The Control Center row appears only when the PC allows USB for this device. On Windows a mouse attached, enumerated on the PC and detached. |
| Performance overlay | Retroid, 2026-10-28 | Debug shows frame pacing, vsyncs per frame and the timeline. |
