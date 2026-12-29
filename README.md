<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/readme/wordmark-dark.png">
    <img src="docs/assets/readme/wordmark-light.png" width="221" alt="Nightjar">
  </picture>
</h1>
<a id="download"></a>
<p align="center">
  <strong>Play your PC games, or work on your PC, from the screen in front of you.</strong><br>
  A Moonlight client for Android, Windows, Linux, SteamOS, macOS, iOS, Apple TV and LG webOS.<br>
  Free and open source (GPL-3.0). No Nightjar account, no ads, no tracking.
</p>
<p align="center">
  <a href="https://github.com/RamazanKara/nightjar/releases/latest"><img src="docs/assets/readme/download.svg" width="204" height="44" alt="Download Nightjar"></a>
  <a href="#host-compatibility"><img src="docs/assets/readme/badges.png" width="320" height="44" alt="Moonlight client · No account · GPL-3.0"></a>
</p>
<p align="center">
  <a href="https://github.com/RamazanKara/nightjar/releases/latest"><b>Windows · macOS · Linux</b></a> &nbsp;·&nbsp;
  <a href="https://play.google.com/store/apps/details?id=com.butterpollo.client"><b>Google Play</b></a> ·
  <a href="https://github.com/RamazanKara/nightjar/releases/latest/download/nightjar.apk">Android APK</a> ·
  <a href="docs/steam-deck.md">Steam Deck</a> ·
  <a href="docs/ios.md">iOS &amp; iPadOS</a> ·
  <a href="docs/tvos.md">tvOS</a> ·
  <a href="docs/webos.md">LG webOS</a>
</p>
<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/readme/showcase-light.webp">
    <img src="docs/assets/readme/showcase.webp" width="960" alt="Nightjar’s Home on a computer and on a phone. Racing Game is running, its art fills the screen, with a Resume button and the recently played games below.">
  </picture><br>
  <sub><b>DEMO</b> · Every picture on this page shows a sample library with original art, and simulated readings</sub>
</p>
<p align="center">
  <a href="#new-in-81">New in 8.1</a> ·
  <a href="#your-games-on-every-screen">Games</a> ·
  <a href="#settings-and-controllers">Settings &amp; controllers</a> ·
  <a href="#during-a-stream">During a stream</a> ·
  <a href="#picture-and-latency">Picture &amp; latency</a> ·
  <a href="#work-and-ai-agents">Work &amp; AI agents</a> ·
  <a href="#get-started-in-three-steps">Get started</a> ·
  <a href="#install">Install</a>
</p>

Your PC runs the game and sends its picture and sound to a phone, tablet, handheld, TV or another computer. Nightjar works with **Rubylight**, **Apollo**, **Vibepollo**, **Sunshine** and any other Moonlight-compatible PC. What only some hosts can do appears when your PC offers it, whichever host it is.

## New in 8.1

- **A new look on every device, and a red icon.** Home opens with the game you played last, its art fills the screen, and one button resumes or starts it. Every game has its own page. Touch, controller, keyboard and TV remote all work the same way.
- **A clearer Control Center.** Eight sections with large tiles over the running game. What is on is red. **Frame generation** sits under Picture with a single switch (`Off`, `This device` or `The PC`), and **Radial wheel button** chooses whether holding `Start` or `Guide` opens the wheel, so long-press `Start` can stay free for the game.
- **Play away without a VPN.** Tailscale and ZeroTier are built in on Android, Windows, Linux, macOS, iPhone, iPad, Apple TV and webOS. Direct internet punching and the away wake relay now use OpenDHT, so update both Rubylight and Nightjar together to keep them working.
- **HDR white level on iPhone and iPad.** Set how many nits of an HDR picture show as normal white (default 203 nits; lower is brighter) so an HDR game matches the room on iPhone and iPad. [Picture setup](docs/video-and-latency.md)
- **Steadier buttons and sticks on poor Wi-Fi.** The next packet, a few milliseconds later, brings along what a lost one held. Needs Rubylight 8.1 on the PC.
- **Snappier input on Mac.** While Nightjar waits to present the next frame, it keeps reading the keyboard, mouse buttons and pointer instead of pausing until the wait is over, so a last-moment turn, click or mute is on its way to the PC right away.
- **Clearer LG webOS HEVC.** On webOS 5+ TVs, video and audio submit straight to NDL from the receive threads, 5.1 surround uses coupled Opus passthrough, and HEVC asks for a single reference with repeated keyframe requests spaced out, to hold a steady picture on older boards.
- **Shortcuts from your controller.** Give a keyboard shortcut a combo such as **Select + X**, and choose what sits in each place of the quick wheel.
- **Magnifier.** A small window over the stream shows a minimap larger.
- **Coming from Moonlight?** Nightjar on a computer can [take over its PCs](docs/pairing.md#from-moonlight), already paired.

[Everything new](https://github.com/RamazanKara/nightjar/releases/latest)

## Your games on every screen

Home shows what is running and what you played last. Every game has a page with its stream settings, its controls and, where the PC sends them, ratings and playing times.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/readme/desktop-game-light.webp">
    <img src="docs/assets/readme/desktop-game.webp" width="920" alt="The page of a game on a computer, with its art across the window, the button to play it and the stream settings it will use.">
  </picture>
</p>

- **One library for all your PCs and stores.** Resume or start a game from Home, wake a sleeping PC from **PCs** (or from away through a wake relay), or start from the PC widget on an Android home screen. **Create shortcut** puts a game on the Android home screen, the Windows desktop or in the Linux app menu. With a Rubylight PC, a cover changed on the PC reaches all your devices. A **backup** with a password takes settings, PCs and profiles to another device: between Android devices, or between Windows, Linux and Mac computers.
- **Layouts for phones, tablets, foldables, handhelds, TVs and computers.** That includes camera cutouts (**Safe fit** and manual centering), 4K TVs (Android TV, Apple TV 4K, LG webOS), fold-aware screens on **iPhone Duo**, a Space of its own on macOS, the system tray and a guard for Windows input methods.
- **Night, day, OLED black and high contrast.** Button hints follow the device you touched last: Xbox, PlayStation, Nintendo, keyboard or TV remote. With touch or a mouse there are none.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/readme/desktop-pcs-light.webp">
    <img src="docs/assets/readme/desktop-pcs.webp" width="920" alt="Four PCs: one runs a game and offers Resume, the others can be opened, woken up or paired.">
  </picture>
</p>
<p align="center">
  <img src="docs/assets/readme/handheld-home.webp" width="49%" alt="Home on an Android handheld with Racing Game running and a row of recently played games.">
  <img src="docs/assets/readme/tv-home.webp" width="49%" alt="Home on Android TV, with the remote on Resume.">
</p>

- **Steam Deck and Linux without a desktop.** The signed Flatpak repository brings updates through Discover. Nightjar uses Gamescope's HDR and VRR, reads the Deck's gyro, trackpads and back grips directly through `hidraw` and has an opt-in VRR recovery for the BenQ GR10 dock. The **Decky Loader** plugin shows your PCs' games in the Quick Access menu, puts them into your Steam library and shows live numbers during a stream. It also runs straight on Linux **DRM/KMS** with HDR10, VRR and `evdev` input, with no desktop session.

[Library &amp; Home guide](docs/console.md) · [Steam Deck &amp; Game Mode](docs/steam-deck.md) · [Launcher integrations](docs/FRONTENDS.md) · [Desktop shortcuts &amp; scaling](protocol/desktop/README.md#using-nightjar)

## Settings and controllers

Search finds a setting by everyday words too, such as "input lag" or "second monitor". **Essentials** holds what most people change. A setting applies to every PC and game until you give one PC, game or profile its own value. **Recommended** has presets if you'd rather not choose: **Native** for games, **Desktop text** for reading and work, **Enthusiast**, **Smooth TV**, **Wi-Fi / Away** and **Battery saver**.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/readme/desktop-settings-light.webp">
    <img src="docs/assets/readme/desktop-settings.webp" width="920" alt="Settings on a computer, open at Essentials, with the sections on the left and a search.">
  </picture>
</p>

- **Previews show what a picture setting does** before you start a game: SDR against HDR with its tone curve, frame pacing from **Ultra low latency** over **Low latency** and **Balanced** to **Smoothest video**, how the picture fills the screen (**Fit**, **Fill**, **Stretch**), and upscaling with **FSR 1**, **Snapdragon GSR (SGSR 1)**, **MetalFX** (macOS and iOS) or **Windows GPU AI enhancement**.
- **Colors for your display.** Run the **HDR calibration** once per display, or load a **`.cube` 3D LUT** (up to 65³, one each for SDR and HDR10) and switch it on and off during a stream to compare.

### Controller Studio

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/readme/desktop-controls-light.webp">
    <img src="docs/assets/readme/desktop-controls.webp" width="920" alt="Button remapping for a controller, with the controller test, the controller type the PC sees and the dead zones.">
  </picture>
</p>

The controller test shows buttons, sticks and triggers as you move them. Set the inner and outer stick dead zones and the trigger dead zone, and test vibration.

- **Gyro.** Aim by moving the controller or the device, all the time or only while you hold a button of your choice.
- **Controllers.** Xbox, PlayStation DualSense, Nintendo Switch and Switch 2 Pro and Steam Deck, with a calibration wizard for the sticks and a choice per game of the controller the PC sees. **Steam Controller (2026)** works over USB and Bluetooth LE with both trackpads, back grips, stick touch, gyro and haptics, and two **Joy-Con (L+R)** pair as one controller.
- **DualSense and haptics.** Adaptive triggers, lightbar, Edge paddles, waveform haptics and the controller's speaker over USB, and speaker and haptics over Bluetooth on Windows, Linux and macOS. On Android, **Audio-to-Haptics** makes vibration from the game's sound.
- **Mouse.** **Local cursor** draws the PC's real cursor on your device at its own refresh rate, so the pointer doesn't wait for the video. That works on Android and on computers, also in **Captured** mouse mode and at Wayland's HiDPI scales. With a host that supports it, **Automatic mouse mode** switches between a captured mouse in games and a free pointer in menus and on the desktop. Computers also have **pointer lock**, native touchpad gestures and a controller mouse at **250 Hz**.
- **Touch controls on Android.** Drag, resize, split and mirror the controls on a grid and save them as presets. Add touch zones for walking and looking around with optional **gyro aiming**, buttons that aim while you hold them, and keyboard or mouse buttons of your own. Layouts can be exported and imported as JSON. Handwriting with a stylus is kept apart from touch, with pressure and tilt, and **Android 16.1+** captures a physical keyboard.

[Controls &amp; Controller Studio guide](docs/controls.md) · [Settings precedence &amp; profiles](docs/settings.md#which-value-a-stream-uses)

## During a stream

The **Control Center** opens over the game with **Back** on Android, **Start+Select+LB+RB** on a controller or **Ctrl+Alt+Shift+Tab** on a keyboard. It has eight sections: **Quick**, **Picture**, **Audio**, **Clips**, **PC**, **Controller**, **Guests** and **Power**. **LT** and **RT** change the section, and one with nothing to offer for your stream is left out.

<p align="center">
  <img src="docs/assets/readme/desktop-center.webp" width="77%" alt="The Control Center at the right edge of a stream, open at Picture, with its eight sections, the bitrate and the buttons Return to stream, Disconnect and Quit game.">
  <img src="docs/assets/readme/phone-center.webp" width="21%" alt="The same Control Center on a phone, as a sheet from the bottom of the screen.">
</p>

- **Picture.** Change the bitrate, open the **magnifier** for a minimap, switch your `.cube` color LUT on and off, and jump between the PC's physical and virtual monitors (**Ctrl+Alt+Shift+F1** to **F12**) without disconnecting. Guests follow.
- **Audio.** Set the stream's volume, switch microphones on Android, mute in the background, or let one game also play on the PC's speakers. With **Couch Party Audio** each guest has their own balance of game and voices, and voices can lower the game.
- **Clips.** Take a screenshot without the overlay. Save the last moments with **Instant Replay**, or record, then browse, download, share and delete clips.
- **PC.** Blank the PC's monitors with the **privacy curtain**, exchange clipboard text, images and files, and start an update of the host.
- **Power.** Suspend and resume the game (**Quick Suspend**), also when your device goes to sleep, or put the PC to sleep, hibernate, restart or shut it down.
- **Continue here** moves a running stream from one device to another, for example from the TV to your phone.
- **Read as HDR10.** When a game such as Elden Ring looks washed out on a Rubylight PC, the Control Center says so and offers the fix, with Undo.
- **USB devices** go through to the PC, without a password prompt on Windows (`usbipd-win`), on Linux (polkit) and, after one installation, on macOS.

### Quick wheel and PC keyboard

<p align="center">
  <img src="docs/assets/readme/desktop-radial-wheel.webp" width="49%" alt="The quick wheel over a stream with eight actions. Screenshot is selected.">
  <img src="docs/assets/readme/desktop-pc-keyboard.webp" width="49%" alt="The PC keyboard over a stream, with Shift held, Ctrl locked and the controller's button hints below the keys.">
</p>

- **Quick wheel.** Turn on **Hold Start radial wheel** in the controller settings (off by default). Then hold **Start** and flick to **Control Center**, **Mouse**, **Keyboard**, **Stats**, **Screenshot**, **Save clip**, **Mute mic** or **Disconnect**, which you can cancel for two seconds. Or put your own in any place: Alt+Tab, a saved shortcut, a Control Center tile.
- **PC keyboard.** All six rows with `Esc`, `F1` to `F12`, arrows and `Del`, `Home`, `End`, `PgUp` and `PgDn`, or a **Compact** layout with larger keys. Tap `Shift`, `Ctrl`, `Alt` or `Win` once to hold it for the next key, twice to lock it. It works with a controller, a TV remote, a mouse or touch.

[Control Center guide](docs/controls.md#the-control-center) · [Clipboard, files &amp; USB device forwarding](docs/sharing.md)

## Picture and latency

The same Rust streaming engine runs in every version of Nightjar.

| | What Nightjar does |
| --- | --- |
| **Decoding** | macOS and iOS decode with **VideoToolbox + Metal** (ProMotion `CADisplayLink`), without FFmpeg. **Native decoders** defaults to **Automatic**. On Linux it uses VA-API for unpacked 8-bit 4:2:0 when the GPU passes a clip check. On Windows it uses FFmpeg. **On** tries native decoders including D3D12VA without the check. **Off** uses FFmpeg only. Android adds low-latency settings per chip, and on request a **Vulkan front buffer** (MediaCodec and PyroWave), **Android 16+ ARR pacing** and a **Decoder CPU warm-up**. |
| **Input** | Sticks, gyro, mouse and touchpad travel over a **Direct-UDP** path of their own, so they never wait behind resent packets. |
| **Frame Warp 2** | Turns the last frame with your mouse, right stick or gyro for the very next refresh of the screen. It uses an exact **3×3 rotational homography** with scanout-lead prediction, keeps the crosshair in the middle and fills the edges in HDR too ([Frame Warp](docs/protocol/frame-warp.md)). |
| **HDR and color** | Hardware **H.264**, **HEVC** and **AV1** with **HDR10**, **HDR10+**, **HLG**, **Dolby Vision**, **10-bit SDR color** and **YUV 4:4:4** (*Sharper colored text*), HDR calibration in three steps and a **`.cube` 3D LUT** per display ([Video &amp; latency](docs/video-and-latency.md)). |
| **PyroWave** | A wavelet codec for very fast networks, up to **8 Gbps** with early decode and **4:4:4 HDR**. The GPU decodes it with **Vulkan** on Windows, Linux and Android (with custom **Adreno** and **Mali/MediaTek PanVK** drivers) and with **Metal** on Apple Silicon ([PyroWave decode](docs/pyrowave-decode.md)). |
| **VRR and pacing** | **[Real VRR](docs/real-vrr.md)** follows the game's own rhythm on VRR displays, on Adaptive-Sync displays of a Mac and on Android 16 ARR screens. **Display Phase Lock** aligns the PC's capture with your screen, **Fractional V-Sync** keeps 60 fps even on 120, 180 and 240 Hz, and Linux shows frames through **Wayland DMA-BUF explicit sync** or **DRM/KMS**. |
| **Network and sound** | **GF(2<sup>16</sup>) SIMD error correction**, **Keep Wi-Fi awake** on both sides, automatic recovery and roaming between IPv4 and IPv6, and **7.1.4, Hi-Res PCM and Dolby passthrough**. |
| **When it stutters** | Stream statistics in four sizes (*Micro*, *Compact*, *Statistics*, *Debug*) that you can drag anywhere, and **Stream Doctor**, which names the likely cause and offers fixes you can undo ([Stream health](docs/stream-health.md)). |

[Performance measurements](docs/measurements.md) · [Android Rust vs C engine comparison](docs/PARITY-MATRIX.md#october-23-rust-engine-against-the-c-engine-on-android-b8) · [Automatic recovery](docs/recovery-and-quality.md)

<a id="games-and-work"></a>

## Work and AI agents

### Work: a Windows desktop of your own

**Workstation Mode** opens a separate, isolated Windows desktop on the PC while someone else plays there. When your PC offers it, **Work** appears beside **Games**. Nightjar remembers your last view for each PC and starts nothing on its own.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/readme/desktop-work-light.webp">
    <img src="docs/assets/readme/desktop-work.webp" width="920" alt="Work on Studio PC with an active workstation, saved workspaces to restore and the choice between the full desktop and app windows.">
  </picture>
</p>

- **Access is separate from games.** Work uses mutual TLS 1.3 and its own permission for each device; pairing for games grants none. You set it up in the [Rubylight console](https://github.com/RamazanKara/Rubylight/blob/main/docs/workstation-mode.md) on Windows Pro or Enterprise (Rubylight 8.0 or newer).
- **App windows or the full desktop,** on computers and on Android. Keyboard and pointer stay with Work until you release them (**Ctrl+Alt+Shift+R**). The toolbar holds clipboard, files, audio, recording and viewers, and each needs your permission.
- **Leave and come back.** Your apps stay open when you disconnect. At the PC, **Emergency disconnect** ends every connection. A browser can connect at `/work/` too, with **Diagnostics** built in. *(Host session-isolated WebAuthn security key forwarding stays off until physical-key testing completes.)*

### Let an AI agent help, and take over any time

An AI assistant that speaks MCP can look at and control **Nightjar on a computer** or a **Rubylight PC** through the separate **`rubylight-mcp`** server. It is off by default, and you always come first.

<p align="center">
  <img src="docs/assets/readme/desktop-mcp-active.webp" width="920" alt="A stream with a teal border and the bar AI AGENT ACTIVE, with Pause, Take over and the agent's last actions, over a demo game.">
</p>

- **You approve every session.** Nightjar on a computer listens only while `mcp_computer_use_enabled` is on (or with `--enable-mcp-bridge`) and asks with **Approve session** and **Deny** before it accepts any input.
- **Your hand wins.** Touch the mouse, keyboard or controller and the agent pauses (for `5000 ms` by default), every key and button it holds is released, and the border turns from **teal** to **amber**. **`Ctrl+Alt+Esc`** stops the agent from anywhere; only you can allow it again, on this device. Nightjar on a computer and on Android show the same border and the agent's last five actions.
- **A program of its own.** `rubylight-mcp` adds nothing to Nightjar. It offers 9 `computer-use` tools over stdio; **`--dev`** adds 8 diagnostic tools for isolated tests (`dev_process`, `dev_telemetry`, `dev_logs`, `dev_config`, `dev_fault_inject`, `dev_watchdogs`, `dev_wait_for_state`, `dev_assert_frame`).

To let an assistant only find out why a stream stutters, without seeing or controlling anything, use [AI troubleshooting](https://github.com/RamazanKara/Rubylight/blob/main/docs/ai-troubleshooting.md) (off by default).

<details>
<summary>Set up <code>rubylight-mcp</code> from source</summary>

From a [Rubylight repository](https://github.com/RamazanKara/Rubylight) checkout, build and stage `rubylight-mcp` with `python3 tools/mcp.py build`, then point your MCP client at `tools/mcp.py` (or run `python3 tools/mcp.py print-config` for an absolute staged binary path):

```json
{
  "mcpServers": {
    "rubylight": {
      "command": "python3",
      "args": ["tools/mcp.py", "run", "--target", "auto"]
    }
  }
}
```

</details>

[MCP Computer Use guide](https://github.com/RamazanKara/Rubylight/blob/main/docs/mcp-computer-use.md) · [`.mcp.json`](https://github.com/RamazanKara/Rubylight/blob/main/.mcp.json)

## Get started in three steps

1. **Prepare the PC.** Nightjar works with **Rubylight**, **Apollo**, **Vibepollo**, **Sunshine**, NVIDIA GameStream and other [Moonlight-compatible hosts](#host-compatibility). Need a host? Try [Rubylight](https://github.com/RamazanKara/Rubylight) on Windows or [Sunshine](https://github.com/LizardByte/Sunshine).
2. **Pair on the same network.** [Install Nightjar](#install), select your PC and enter the PIN in the host's pairing page — or with Rubylight scan a **QR code** (Android, iPhone, iPad) or paste a **pairing link** (computer). Coming from Moonlight on the same computer? [Bring its PCs along](docs/pairing.md#from-moonlight), already paired.
3. **Launch and play.** Pick any game or **Desktop**. Open the **Control Center** with **Back** on Android, **Start+Select+LB+RB** on a controller or **Ctrl+Alt+Shift+Tab** on a computer (or hold **Start** for the quick wheel, once you turn it on). By default, **Disconnect** leaves the game running; **Quit game** closes it on the PC.

[Quick start](docs/quick-start.md) · [Pairing and permissions](docs/pairing.md) · [Play together &amp; away from home](docs/remote-setup.md) · [Troubleshooting](docs/TROUBLESHOOTING.md)

### Easy to miss

Paths are for Android. On Windows, Linux and macOS, **Touch &amp; keyboard** is called **Mouse &amp; keyboard**.

- **The PC takes your screen's shape.** Nightjar asks for this screen's own resolution by default. A PC with virtual displays (Rubylight on Windows 11 23H2 or later, Apollo, Vibepollo) makes one to match, ultrawide too.
- **Copy on one side, paste on the other.** **Settings → Touch &amp; keyboard → More settings → Clipboard sync**, off by default. The PC must offer it and allow it for this device.
- **Aim with your phone.** **Settings → Controller → More settings → Use device motion sensors**, off by default, for a controller without a gyro. Android, iPhone and iPad.
- **Talk in voice chat.** **Settings → Audio → Microphone forwarding**, off by default. A Rubylight PC needs Steam installed.
- **A controller only, no picture.** Start the PC's **Remote Input** or **Input-only** entry; on Rubylight turn on **Remote Input app entry** first. On a PC without one, such as Sunshine, turn on **Settings → Streaming → More settings → Input-only on any PC**, then pick **Input-only** in a game's menu. A small video stream still runs.
- **Start without opening Nightjar.** **Create shortcut** in a game's menu (Android, Windows, Linux), or the **Nightjar PC** widget with wake, library and launch buttons on Android.
- **Small targets with a controller.** **Settings → Controller → More settings → Step-based controller mouse**: in controller mouse mode, hold **X** to move in fixed steps.
- **Less banding in skies and gradients.** **Settings → Video → More settings → 10-bit SDR color**, for streams without HDR.
- **See a minimap better.** **Magnifier** in the Control Center's **Picture** section. On Android turn on **Render through Vulkan** first. To zoom the whole picture with two fingers: **Settings → Touch &amp; keyboard → More settings → Pinch to zoom**, off by default.
- **Turn these on at a Rubylight PC.** Launch curtain, instant replay and Quick Suspend are off until you [enable them there](https://github.com/RamazanKara/Rubylight/blob/main/docs/features.md#turned-off-until-you-need-them).
- **Using MoonDeck on a Steam Deck?** See [MoonDeck](docs/steam-deck.md#moondeck).

## Install

Grab the package for your screen from the [latest release](https://github.com/RamazanKara/nightjar/releases/latest) (checksums in `SHA256SUMS-<version>.txt`, for Apple devices in `SHA256SUMS-<version>-apple.txt`). Check [system requirements](#requirements) before installing.

| Device | Installation |
| --- | --- |
| Android phones, tablets &amp; handhelds | Install from [Google Play](https://play.google.com/store/apps/details?id=com.butterpollo.client) or download [nightjar.apk](https://github.com/RamazanKara/nightjar/releases/latest/download/nightjar.apk). |
| Android TV &amp; Fire TV | Install via Google Play where available, or enter **3815143** in AFTVnews' [Downloader](https://www.aftvnews.com/downloader/). |
| Windows (`x86_64` &amp; `arm64`) | Run the per-user setup executable (no admin required) or extract the portable ZIP. |
| macOS (Apple Silicon &amp; Intel) | Run `brew install --cask ramazankara/tap/nightjar`, or open the universal DMG and drag **Nightjar** to Applications. Then [allow it on first launch](protocol/desktop/README.md#install). |
| Linux (`x86_64` &amp; `aarch64`) | Install from the Flatpak repo (`flatpak install --user --from https://ramazankara.github.io/nightjar/flatpak/nightjar.flatpakref`), `.deb`, `.rpm`, AppImage or `.tar.gz`. |
| Steam Deck &amp; SteamOS | Follow the [Flatpak, Game Mode &amp; Decky Loader guide](docs/steam-deck.md). |
| iPhone &amp; iPad | [Sideload the iOS IPA](docs/ios.md) (`nightjar-ios-<version>-arm64.ipa`) with AltStore, SideStore, Sideloadly or Xcode. |
| Apple TV 4K | [Re-sign and install the tvOS IPA](docs/tvos.md) (`nightjar-tvos-<version>-arm64.ipa`, when the release includes it) with an Apple TV provisioning profile. |
| LG TV (webOS 4+) | Follow the [LG webOS guide](docs/webos.md) for Homebrew Channel or Developer Mode. |

<details>
<summary>Desktop package names and Linux install commands</summary>

Replace `<version>` with the release version from your download:

- **Windows** — `nightjar-desktop-<version>-windows-x86_64-setup.exe` or `nightjar-desktop-<version>-windows-arm64-setup.exe`
- **macOS** — `nightjar-desktop-<version>-macos-universal.dmg`
- **Debian / Ubuntu** — `sudo apt install ./nightjar-desktop-<version>-linux-x86_64.deb`
- **Fedora** — `sudo dnf install ./nightjar-desktop-<version>-linux-x86_64.rpm`
- **Flatpak** — `flatpak install --user ./nightjar-desktop-<version>-x86_64.flatpak`
- **AppImage / archive** — `chmod +x` the AppImage and run it, or extract `.tar.gz` and run `./nightjar`.

</details>

<details>
<summary>Signing, automatic updates &amp; Obtainium</summary>

Release APKs are signed with the Nightjar release key (SHA-256 `312ed322c7c29d1aec4fae4a3979ebcb557af44d821d7f4746c0968548eb630b`). Google Play builds update through Play; sideloaded Android builds check GitHub and prompt before installing. For [Obtainium](https://github.com/ImranR98/Obtainium), add `https://github.com/RamazanKara/nightjar`.

On computers, Nightjar checks for updates once per launch and keeps your settings and paired PCs. Installed from the `.deb` or `.rpm`, it names the command that updates it. iPhone, iPad and Apple TV say when a new version is out. See the [desktop installation guide](protocol/desktop/README.md#installing) for uninstall, signing and config locations.

</details>

## Host compatibility

Nightjar speaks standard Moonlight discovery, PIN pairing, Wake-on-LAN, app lists, video, audio, input, recovery and diagnostics with **any** compatible PC. Extras appear when the host offers them.

| Host capability | Provided by | What Nightjar offers with it |
| --- | --- | --- |
| Sunshine protocol extensions | [Sunshine](https://github.com/LizardByte/Sunshine) and forks | DualSense adaptive triggers &amp; lightbar, controller motion &amp; touchpads, native touch and pen |
| Virtual displays &amp; permissions | [Apollo](https://github.com/ClassicOldSong/Apollo), [Vibepollo](https://github.com/Nonary/Vibepollo), Rubylight | One-time PIN pairing, per-device permissions, virtual display at client resolution &amp; fractional refresh, clipboard transfer and server commands |
| Rubylight Native API (3.0+) | [Rubylight](https://rubylight.de/) 3.0+ | Unified multi-store Home library, Session &amp; graphics page, QR pairing, clipboard sync, file transfers, shared folders &amp; USB forwarding, co-op sessions, HDR10+, HLG &amp; Dolby Vision, 7.1.4 &amp; audio passthrough, live bitrate/FPS changes, host telemetry |
| Rubylight 6.5+ extensions | Rubylight 6.5+ | Frame Warp 2, Quick Suspend, Instant Replay (Stream DVR) &amp; DVR Clips Browser, Launch Curtain, host-side Stream Doctor, away wake relay, video encoder load |
| Rubylight 7.0 / 7.0.1 extensions | Rubylight 7.0+ | **Local cursor &amp; automatic mouse mode** (`0x5542`), **Direct-UDP input**, **GF(2<sup>16</sup>) FEC**, Couch Party Audio (`0x554C`), Host Hub Sync (covers, settings the PC has set), Frame Warp 2 3D rotational homography &amp; crosshair lock, per-game PC speaker routing &amp; emulated controller overrides, live monitor switching (`Ctrl+Alt+Shift+F1`–`F12`), Hibernate PC, one-tap host updates |
| Rubylight 8.0 extensions | Rubylight 8.0+ | **Workstation Mode** (isolated Windows sessions over `rubylight-work/1` mutual TLS 1.3 on Windows Pro/Enterprise, per-device Work grants, detach/resume, emergency disconnect, `/work/` web client), **Live Privacy Curtain**, `Workstation` stream preset, bidirectional **Keep Wi-Fi awake**, and opt-in **MCP Remote Computer Use** via standalone `rubylight-mcp` |

Error correction, host-side automatic bitrate, PyroWave and Dolby passthrough also work with any non-Rubylight host that advertises them. When a host lacks a capability, Nightjar hides the option or explains the required host setting/permission. See the full [host feature support matrix](docs/PARITY-MATRIX.md).

## Requirements

| Platform | Requirement |
| --- | --- |
| Android, Android TV, Fire TV | Android 7.1+. PyroWave needs 64-bit Android 10+ with Vulkan 1.1. Audio passthrough needs Android 10+; 7.1.4 needs Android 12L+ and a 12-channel output. |
| Windows | Windows 10 or 11 (`x86_64` or `arm64` native builds). HDR requires an HDR display with Windows HDR enabled. PyroWave GPU decoding needs Vulkan 1.3. |
| Linux &amp; SteamOS | `x86_64` or `aarch64` with glibc 2.35+ (Ubuntu 22.04, Debian 12, Fedora 36+, SteamOS). Hardware decode via VA-API (including native 8-bit H.264/HEVC VA-API), Vulkan Video, V4L2 M2M or NVDEC. |
| macOS | macOS 13+ on Apple Silicon or Intel (VideoToolbox + Metal + MetalFX + ProMotion + Own Space). PyroWave defaults to CPU; choose **GPU** in Settings on Apple Silicon for native [Metal decoding](docs/pyrowave-decode.md). |
| iOS &amp; iPadOS | iOS / iPadOS 16+ (`arm64`), built with the iOS 27.1 SDK for **iPhone Duo** full-screen and half-open layouts while preserving iOS 16+ support. |
| Apple TV | Apple TV 4K with tvOS 17+. |
| LG TV | webOS 5+. On webOS 4 (TVs from 2018 and 2019) [H.264 and stereo sound](docs/webos.md#tvs-with-webos-4). |
| PC | Any Moonlight-compatible streaming host. |

Run the built-in decoder benchmark to measure your own hardware, or browse community-submitted [device results](docs/devices.md#devices).

## Documentation

Explore the [Nightjar website](https://rubylight.de/nightjar/) or jump straight to a guide in the [documentation index](docs/index.md):

| Topic | Guides |
| --- | --- |
| Setup | [Quick start](docs/quick-start.md), [pairing &amp; permissions](docs/pairing.md), [play away from home](docs/remote-setup.md) |
| Daily use | [Home &amp; session menu](docs/console.md), [Control Center](docs/controls.md#the-control-center), [controls &amp; Controller Studio](docs/controls.md), [clipboard, files &amp; USB](docs/sharing.md), [MCP Computer Use](https://github.com/RamazanKara/Rubylight/blob/main/docs/mcp-computer-use.md) |
| Tuning | [Video &amp; latency](docs/video-and-latency.md), [Real VRR](docs/real-vrr.md), [PyroWave decode](docs/pyrowave-decode.md), [recovery &amp; automatic quality](docs/recovery-and-quality.md), [settings reference](docs/settings.md) |
| Diagnostics | [Troubleshooting](docs/TROUBLESHOOTING.md), [Stream Doctor &amp; health](docs/stream-health.md), [FAQ](docs/faq.md) |
| Platforms | [Desktop (Windows / Linux / macOS)](protocol/desktop/README.md), [Android &amp; desktop parity](docs/CLIENT-PARITY.md), [Steam Deck](docs/steam-deck.md), [iOS](docs/ios.md), [tvOS](docs/tvos.md), [LG webOS](docs/webos.md) |

## What players are saying

<details>
<summary>Read feedback from players</summary>

- *“The inclusion of support for high polling mice and keyboard, the smoothness of the VRR, the reduced latency overall; I'm absolutely floored by how good it's turned out!”* — **/u/flyingk**
- *“Nightjar is currently my favourite Android client. I really love its modern, clean UI. It feels great to use!”* — **daniel7277**
- *“The integrated library, session controls, and host-aware options make it feel like a complete console experience.”* — **tylerlane**
- *“thank you for creating such a beautiful, clean Android client.”* — **rishisinghawadhiya**
- *“I really like your modern on-screen controller design.”* — **magicwand9099**
- *“the vrr works wonders”* — **u/Potential_Sorbet1809**
- *“Played for about 30 minutes, worked great, no issues.”* — **elkinjosetm**
- *“I believe Nightjar is currently the superior client for Android.”* — **jun182**
- *“It looks absolutely beautiful”* — **daniel7277**
- *“feels absolutely amazing! It's so satisfying.”* — **daniel7277**
- *“I love nightjar”* — **ASE236-lang**
- *“the telemetry/export tools make this kind of investigation much easier.”* — **VirtualGIT20**
- *“its working perfectly right now.”* — **leonardo7999-byte**
- *“I have been using nightjar and reporting issues to the developer! It has been great!”* — **u/ssjucrono**
- *“much more plug and play and easier to understand.”* — **u/wolf0x**

</details>

## Building from source

The shared Rust streaming engine and desktop client live in the Cargo workspace under [`protocol/`](protocol). The Android app builds with Gradle + JDK 21 alongside the Android NDK and Rust.

- [Building Nightjar](docs/building.md): toolchains, tests, signing, release workflow and documentation checks.
- [Building the desktop client](protocol/desktop/README.md#building): Windows, Linux and [macOS](protocol/desktop/README.md#macos) builds and packaging.

## Contributing

Report bugs and request features in the [issue tracker](https://github.com/RamazanKara/nightjar/issues/new/choose). Submit hardware benchmarks in [device results](docs/devices.md) or improve any of Nightjar's **15 languages** in [translations](docs/TRANSLATIONS.md#help-translate). Optional support for ongoing development is also welcome via [Buy Me a Coffee](https://buymeacoffee.com/RamazanKara).

## Privacy

Video, audio, input, clipboard contents and files travel directly between your device and your PC — except that when you explicitly enable opt-in **MCP Computer Use**, connected local MCP clients receive screen captures and clipboard contents from your session and may forward them to the external AI provider you choose to use. Nightjar contacts GitHub to check for updates (the Google Play build updates through Play instead) and Moonlight's STUN server (`stun.moonlight-stream.org`) to learn the network's public address, so it can tell whether the PC is reachable from outside. To find a PC away from home, **Play over the internet** also asks `stun.cloudflare.com` and OpenDHT, a public peer-to-peer directory. On Android it also uses Moonlight's connection-test server (`android.conntest.moonlight-stream.org`) to diagnose connection failures. Problem reports stay on the device until you share them. The [privacy policy](docs/PRIVACY.md) has the details.

## License and credits

Nightjar is licensed under the [GNU General Public License v3.0](LICENSE.txt). Everyone who helped, with their GitHub names, is in [CONTRIBUTORS.md](CONTRIBUTORS.md).

**Pull request contributors** — thank you to everyone whose pull requests have been merged into Nightjar:
- **Wan Arif** ([@zerofltexx](https://github.com/zerofltexx)) for Apple TV (tvOS) support ([Rubylight#284](https://github.com/RamazanKara/Rubylight/pull/284)), **Cliwen21** ([@cliwen21](https://github.com/cliwen21)) for iPhone Duo screens and fold-aware layouts ([Rubylight#295](https://github.com/RamazanKara/Rubylight/pull/295)), **Karan Misra** ([@kidoman](https://github.com/kidoman)) for Apple CI runner retries and release verification ([Rubylight#300](https://github.com/RamazanKara/Rubylight/pull/300)), and **harleybong** ([@harleybong](https://github.com/harleybong)) for webOS packaging, quit handling, build optimization, defaults, polling, and cover-blur memory improvements ([#388](https://github.com/RamazanKara/nightjar/pull/388)–[#393](https://github.com/RamazanKara/nightjar/pull/393)) and separate pairings for two hosts on one PC ([#406](https://github.com/RamazanKara/nightjar/pull/406)), and **ouryuk** ([@ouryuk](https://github.com/ouryuk)) for direct HEVC display on the Raspberry Pi 5 ([Rubylight#323](https://github.com/RamazanKara/Rubylight/pull/323)).
- Thanks to [@chakib-belgaid](https://github.com/chakib-belgaid) for macOS support.
- Also thank you to [@umbertomarotta](https://github.com/umbertomarotta), [@griff12](https://github.com/griff12), [@justin-delano](https://github.com/justin-delano), [@madesho](https://github.com/madesho), [@kobimx](https://github.com/kobimx), [@fpanizza1](https://github.com/fpanizza1), [@MarcAlmirallBertran](https://github.com/MarcAlmirallBertran), [@Sapd](https://github.com/Sapd), [@karsyboy](https://github.com/karsyboy), [@sparky3387](https://github.com/sparky3387), [@jtsorlinis](https://github.com/jtsorlinis), [@bclarke123](https://github.com/bclarke123), [@NanashiGIT](https://github.com/NanashiGIT), [@JordanBourgault](https://github.com/JordanBourgault), [@n8jadams](https://github.com/n8jadams), [@jevonlipsey](https://github.com/jevonlipsey), [@buldezir](https://github.com/buldezir), and [@mayankvijay123](https://github.com/mayankvijay123) for their merged pull requests.

Nightjar is a fork of [Moonlight Android](https://github.com/moonlight-stream/moonlight-android) by Cameron Gutman, Diego Waxemberg, Aaron Neyer, Andrew Hennessy and contributors, and was previously published as Butterpollo and as Rubylight Android ([rename history](docs/RENAME.md)).

[License](LICENSE.txt) · [License and credits](docs/index.md#license-and-credits) · [Decoder notices](protocol/desktop/assets/NOTICE-DECODERS.txt) · [Privacy](docs/PRIVACY.md)

<details>
<summary><strong>Upstream ports &amp; third-party credits</strong></summary>

Nightjar incorporates work from these projects:

- [rav1d](https://github.com/memorysafety/rav1d) by VideoLAN, the dav1d authors and Internet Security Research Group, for software AV1 decoding. Nightjar's [BSD-licensed copy](protocol/vendor/rav1d/COPYING) narrows the portable CDEF filter's row borrows at the left edge and keeps its C names private on iPhone, iPad and Apple TV (2026-12-22).
- [moonlight-common-c](https://github.com/moonlight-stream/moonlight-common-c), the protocol library Nightjar's Rust engine was ported from and the project Nightjar began as, and [moonlight-qt](https://github.com/moonlight-stream/moonlight-qt) by Cameron Gutman and contributors, for the desktop client's keyboard and controller tables, decoder setup, default bitrate curve, drawing straight to the display through DRM/KMS on Linux and the display's native resolution on macOS, and Moonlight's FFmpeg patch for HEVC 4:4:4 hardware decoding on Windows ([moonlight-qt-deps](https://github.com/moonlight-stream/moonlight-qt-deps))
- [Artemis Android](https://github.com/ClassicOldSong/moonlight-android) by ClassicOldSong, for Apollo extension behavior, decoder setup and the touchpad gestures (tap to click, two-finger scroll, tap-and-drag), which Umberto Marotta ported
- [Moonlight V+](https://github.com/qiin2333/moonlight-vplus) by qiin2333, for soft-keyboard, stylus handwriting isolation, Android 16.1+ keyboard capture, Nintendo Joy-Con L+R pairing, encrypted backup/SAF sync workflow, home-screen widget and embedded host WebUI concepts, decoder and controller handling, the GL renderer probe, inspiration for the Hold-Start radial quick wheel, draggable 4-style performance HUD and analog stick calibration wizard, the passive USB waveform haptics companion architecture for Razer Kishi Sensa HD and waveform-to-rumble fallback (`binding/input/haptics/`), audio-to-haptics UX inspiration, and in-stream microphone input switcher inspiration (#727), alongside [Moonlight V+ PC](https://github.com/qiin2333/moonlight-qt), for controller button hints, the desktop client's D3D11 draw pass, AI enhancement, touchpad input, Linux USB forwarding, crash dumps, update check, macOS DualSense Bluetooth HID research and the Universal macOS `.dmg` packaging flow
- [AlkaidLab/moonlight-audio-haptics](https://github.com/AlkaidLab/moonlight-audio-haptics) (Apache-2.0), as architectural inspiration for Nightjar Android's client-side audio-to-haptics scene modes and output-target routing (implemented independently in Rust/Java), and [PeaSyo](https://github.com/Geocld/PeaSyo) (AGPL-3.0), for documenting the Razer Kishi HID-PCM wire-format facts used by `KishiPcmEncoder.java` and `KishiUsbHapticsSink.java`
- [tb322fc-linux](https://github.com/h0cheung/tb322fc-linux) by h0cheung and [Consolize](https://github.com/andradereyes/Consolize) by Diego Andrade Reyes (both GPL-3.0), [g8-lab](https://github.com/s1mptom/g8-lab) by s1mptom (MIT), [padsquire](https://github.com/Magniswerfer/padsquire) by Magniswerfer (AGPL-3.0) and the [G9 Control documentation](https://github.com/JRobertoMA/g9-control-center) by JRobertoMA (CC BY-SA 4.0), for documenting the GameSir rumble command used by `GameSirHidRumbleSink.java` (facts only)
- [rumblebridge](https://github.com/Mokomis/rumblebridge) by Mokomis and [HapticBridge](https://github.com/Xuhk12426/HapticBridge) (both MIT), [moonlight-vplus-r](https://github.com/peterHPY/moonlight-vplus-r) by peterHPY and [DELOS](https://github.com/DELOS-STREAM/DELOS-android) (both GPL-3.0), for documenting the Razer Kishi vibration frames used by `KishiFrames.java` and `KishiFrameHapticsSink.java`; `frequencyIndex` there is adapted from DELOS
- [Moonlight X](https://github.com/MoreOrLessSoftware/moonlight-android/tree/mlsoft-x) by MoreOrLessSoftware, for Exynos and Tensor decoder settings and the Vulkan renderer
- [Moonlight iOS/tvOS](https://github.com/moonlight-stream/moonlight-ios) by Cameron Gutman and contributors (GPL-3.0), for the Apple TV controller selection rule
- [jvanderv42's Nightjar fork](https://github.com/jvanderv42/nightjar), for the per-controller gyroscope mapping (axes, inversion, sensitivity and the Flydigi preset) and the in-stream motion readings
- [moonlight-noir](https://github.com/derflacco/moonlight-android) by derflacco, for decoder low-latency settings, opt-in MediaTek Boost preset keys, opt-in immediate frame release, opt-in Fast V-Sync cooperative pacing (`NanoPacer.java`), and the Android CPU warm-up profiles
- Nonary's moonlight-qt fork, the reference for the desktop client's VRR pacing and D3D11VA rendering, and the source of the Windows VRR sync switch `blank` (`stream/present/{pacer,vrr}.rs` and `stream/render/pacing.rs`), the macOS refresh range (`client/protocol/desktop-media/src/mac_display.rs`, commit 19758e5e6), and SteamOS/Flatpak Gamescope WSI host-layer preference, Steam Input controller identity, Steam Performance Overlay VRR advisory detection, and opt-in BenQ GR10 dock VRR recovery (`packaging/linux/flatpak/`, `stream/steamos_vrr/`)
- [Punktfunk](https://git.unom.io/unom/punktfunk) (MIT / Apache-2.0), as an architectural reference for Nightjar's native SteamOS Decky Loader plugin (`client/decky/`)
- [Nonary/moonlight-common-c](https://github.com/Nonary/moonlight-common-c), for the DualSense waveform protocol and the controller speaker PCM format, and Nonary's moonlight-qt fork by Chase Payne at commit b72d0c2, for the DualSense speaker over Bluetooth (`client/protocol/desktop-media/src/dualsense_bt_audio.rs`), built on mrFunkill's [decky-dualsense-wired](https://github.com/mrFunkill/decky-dualsense-wired) research
- [jlobue10/moonlight-android](https://github.com/jlobue10/moonlight-android) and [jlobue10/moonlight-qt-arm](https://github.com/jlobue10/moonlight-qt-arm) by jlobue10, for Steam Controller (2026) Bluetooth LE GATT and HID-over-GATT support (`SteamControllerBleDriver.java`, `SteamControllerBleManager.java`, `sc26_hid.rs`, and `steam_controller_2026.rs`), alongside Linux `hid-steam`, SDL's `SDL_hidapi_steam_triton.c` (zlib), and `SteamController-Android` (MIT)

The desktop and iOS builds include [cros-codecs](https://github.com/chromeos/cros-codecs), [OpenH264](https://github.com/ralfbiedert/openh264-rust) and [rav1d](https://github.com/memorysafety/rav1d). Their [decoder notices](protocol/desktop/assets/NOTICE-DECODERS.txt) ship with each build, alongside the license for [libde265](https://github.com/strukturag/libde265).

The bundled third-party components (PyroWave, Granite, volk, KosmicKrisp from Mesa, the Khronos Vulkan loader, SPIRV-Tools, SPIRV-Headers, libadrenotools, AMD FSR 1, Qualcomm SGSR 1, SDL, FFmpeg, the Figtree font and others) keep their own licenses. [License and credits](docs/index.md#license-and-credits) names each contribution and the notices to retain when redistributing.

</details>

<sub>Thank you to everyone who opened pull requests, reported bugs, requested features and tested builds; you are all in [CONTRIBUTORS.md](CONTRIBUTORS.md).</sub>
