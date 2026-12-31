<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/readme/wordmark-dark.png">
    <img src="docs/assets/readme/wordmark-light.png" width="221" alt="Nightjar">
  </picture>
</h1>
<a id="download"></a>
<p align="center">
  <strong>Your PC games on every screen you own, made to feel like they run right there.</strong><br>
  A Moonlight client for Android, Windows, Linux, SteamOS, macOS, iPhone, iPad, Apple TV and LG webOS.<br>
  Free and open source (GPL-3.0). No Nightjar account, no ads, no tracking.
</p>
<p align="center">
  <a href="https://github.com/RamazanKara/nightjar/releases/latest"><img src="docs/assets/readme/download.svg" width="204" height="44" alt="Download Nightjar"></a>
  <a href="#host-compatibility"><img src="docs/assets/readme/badges.png" width="320" height="44" alt="Moonlight client · No account · GPL-3.0"></a>
</p>
<p align="center">
  <a href="https://github.com/RamazanKara/nightjar/releases/latest"><b>Windows&nbsp;· macOS&nbsp;· Linux</b></a> ·
  <a href="https://play.google.com/store/apps/details?id=com.butterpollo.client"><b>Google&nbsp;Play</b></a> ·
  <a href="https://github.com/RamazanKara/nightjar/releases/latest/download/nightjar.apk">Android&nbsp;APK</a> ·
  <a href="docs/steam-deck.md">Steam&nbsp;Deck</a> ·
  <a href="docs/ios.md">iPhone&nbsp;&amp;&nbsp;iPad</a> ·
  <a href="docs/tvos.md">Apple&nbsp;TV</a> ·
  <a href="docs/webos.md">LG&nbsp;webOS</a>
</p>
<p align="center">
  <picture>
    <source media="(max-width: 600px)" srcset="docs/assets/readme/showcase-small.webp">
    <img src="docs/assets/readme/showcase.webp" width="960" alt="A racing game streamed to a computer and to a phone, with Nightjar’s Control Center open on both. On the computer it is one line at the bottom edge, on the phone a small panel below the game. The game stays in full view.">
  </picture><br>
  <sub><b>DEMO</b> · The app screens on this page show a sample library with original art and simulated readings</sub>
</p>

- **Your input doesn’t wait for the picture.** On a computer, your mouse and keys go out to the PC while a finished frame still waits for the screen.
- **Motion keeps the game’s rhythm.** On a VRR screen, Nightjar times frames to the game and not to your Wi-Fi, so far fewer of them fall out of step.
- **The menu leaves the game alone.** One line at the bottom edge, nothing dimmed, and one press takes you back to playing.
- **It feels at home on every screen.** One design for the desk, the sofa, a handheld and a phone, with a controller, a TV remote, touch or a mouse.

Nightjar works with **Rubylight**, **Sunshine**, **Apollo**, **Vibepollo** and any other Moonlight-compatible PC. Extras appear when your PC offers them, [whichever host it is](#host-compatibility).

<p align="center">
  <a href="#why-nightjar-feels-fast">Why&nbsp;it&nbsp;feels&nbsp;fast</a> ·
  <a href="#picture-and-sound">Picture</a> ·
  <a href="#a-control-center-that-stays-out-of-the-way">Control&nbsp;Center</a> ·
  <a href="#controls-and-settings-that-show-what-they-do">Controls</a> ·
  <a href="#every-screen-you-own">Every&nbsp;screen</a> ·
  <a href="#play-from-anywhere-and-together">Anywhere</a> ·
  <a href="#work-and-ai-agents">Work</a> ·
  <a href="#get-started-in-three-steps">Get&nbsp;started</a> ·
  <a href="#install">Install</a>
</p>

## Why Nightjar feels fast

Two things give a stream away: input that waits for the screen, and frames that arrive unevenly. Nightjar works on both.

<p align="center">
  <picture>
    <source media="(max-width: 600px)" srcset="docs/assets/readme/latency-small.webp">
    <img src="docs/assets/readme/latency.webp" width="960" alt="Three drawings. Input at the mouse’s pace: a 60 Hz screen holds each picture for 16.7 ms, and a key, a click and every movement of the mouse still go to the PC at once. Real VRR: frames more than 1 ms off the game’s rhythm fall from 19.4% to 2.9% with HEVC, from 15.5% to 3.1% with AV1 and from 10.2% to 2.5% with PyroWave, for 1.3 to 1.5 ms. Frame Warp: the newest picture turns with your mouse, stick or gyro, and the crosshair stays where it is.">
  </picture>
</p>

- **Over Wi-Fi too.** There, Real VRR brought frames off the game’s rhythm from 64–74% down to 29–31%, for 2.6 to 4.2 ms. On computers it is on by default. On Android 16 and newer, you turn on **Variable refresh rate** where your screen offers it. [How it was measured](docs/measurements.md#real-vrr)
- **Just in time for your screen.** Without VRR, **Display phase lock** has a Rubylight PC time its frames to arrive right before your screen refreshes, for less delay and less stutter. It is on by default.
- **60 fps on a 120 Hz screen, smoother.** **Frame generation on this device** draws the pictures in between on the device you play on. It works with any PC, and the stream’s own frames never wait for it. **Frame generation on the PC** is the other way: a Rubylight PC with Lossless Scaling makes the extra frames and streams them to you. Both stay off until you choose one.
- **A path of their own for sticks and gyro.** With a Rubylight PC, sticks, gyro, mouse and touchpad travel beside the video over **Direct-UDP**, so they never wait behind packets that are sent again.

> “The inclusion of support for high polling mice and keyboard, the smoothness of the VRR, the reduced latency overall; I'm absolutely floored by how good it's turned out!” — **/u/flyingk**

[Input at the mouse’s pace](docs/mouse-pace.md) · [Real VRR](docs/real-vrr.md) · [Frame Warp](docs/video-and-latency.md#frame-warp) · [Which one do I need?](docs/video-and-latency.md#which-one-do-i-need)

## Picture and sound

One streaming engine, written in Rust, runs in every version of Nightjar. You decide how it uses your network and your screen.

<p align="center">
  <picture>
    <source media="(max-width: 600px)" srcset="docs/assets/readme/picture-small.webp">
    <img src="docs/assets/readme/picture.webp" width="960" alt="Three drawings. PyroWave: a picture split into wavelet layers, which the graphics chip gets while the rest is still on its way. HDR: the three calibration steps, deepest black, peak highlight and full screen, and the white level on iPhone and iPad from 80 to 300 nits, set to 203. Frame pacing: five choices from Ultra low latency to Smoothest video, with Balanced chosen.">
  </picture>
</p>

| | What Nightjar does |
| --- | --- |
| **Decoding** | H.264, HEVC and AV1 on your device’s own video hardware. macOS, iOS and tvOS use **VideoToolbox + Metal**, Android **MediaCodec** with low-latency settings per chip, Windows **D3D11**, and Linux VA-API, Vulkan Video, V4L2 or NVDEC. |
| **PyroWave** | A wavelet codec for very fast networks, up to **8 Gbps**, with 4:4:4 and HDR. The GPU decodes it with Vulkan, or with Metal on Apple silicon. |
| **HDR and color** | **HDR10**, **HDR10+**, **HLG** and **Dolby Vision**, as far as your PC sends them and your screen shows them. **10-bit SDR** keeps skies and gradients smooth, **4:4:4** keeps colored text sharp, and a **`.cube` 3D LUT** (up to 65³, one each for SDR and HDR10) matches your display’s own calibration. |
| **Pacing** | Up to **500 fps** on a computer. You choose the **frame pacing**, from the least delay to the most even motion; on Apple devices the list starts at **Low latency**. **Fractional V-Sync** keeps 60 fps even on 120, 180 and 240 Hz. |
| **Upscaling** | **FSR 1**, **Snapdragon GSR (SGSR 1)**, **MetalFX** on macOS and iOS, or the graphics chip’s own **AI enhancement** on Windows. |
| **Sound** | Stereo to **7.1.4**, lossless PCM, Dolby passthrough, and **spatial sound** for headphones. |
| **Weak networks** | Error correction repairs lost packets, the bitrate follows the connection, and **Auto-reconnect** goes back into the running game after a dropout. **Smooth over lost frames** keeps the picture moving when Wi-Fi drops one, with a Rubylight PC. |
| **When it stutters** | **Stream Doctor** names the likely cause with the number behind it and offers fixes you can undo. The statistics come in four sizes and can stand anywhere on the screen. |

[Video &amp; latency](docs/video-and-latency.md) · [PyroWave](docs/pyrowave-decode.md) · [Recovery &amp; automatic quality](docs/recovery-and-quality.md) · [Stream Doctor](docs/stream-health.md) · [Measurements](docs/measurements.md)

<a id="new-in-81"></a>

## A Control Center that stays out of the way

Open it while you play. It is one line at the bottom edge, and nothing is dimmed. **Return to stream** sits in the middle, already selected, with everyday actions on both sides of it. The small line above says how the stream is doing.

<p align="center">
  <picture>
    <source media="(max-width: 600px)" srcset="docs/assets/readme/desktop-center-small.webp">
    <img src="docs/assets/readme/desktop-center.webp" width="960" alt="The Control Center over a racing game: one line at the bottom edge, with Return to stream selected and with actions such as Overlay, Microphone, Sound and Picture beside it. Above the line stands Stream good, 120 fps, 4 ms, HEVC 10-bit and the battery at 76%.">
  </picture>
</p>

**Leave** keeps the game running on the PC, so you can come back to it. **Quit game** closes it there, and asks first.

**Picture** turns the same line into a slider. Change the bitrate while you watch the game, and press **Undo** if you liked it better before. **Video scaling** and **Frame generation** stand beside it where they are offered. For generated frames, you pick who draws them: this device or the PC.

<p align="center">
  <picture>
    <source media="(max-width: 600px)" srcset="docs/assets/readme/center-picture-small.webp">
    <img src="docs/assets/readme/center-picture.webp" width="960" alt="The same line as a slider: the bitrate at 80 Mbps, with Auto on its left and Undo and Done on its right. The game stays visible above it.">
  </picture>
</p>

**On a phone it comes to your thumbs.** Held upright, it opens in the space below the game. Held sideways, it moves to the left and right edge.

<p align="center">
  <picture>
    <source media="(max-width: 600px)" srcset="docs/assets/readme/phone-center-small.webp">
    <img src="docs/assets/readme/phone-center.webp" width="960" alt="Upright phones with the game at the top and the Control Center below it: the bitrate slider with Undo and Done, and the page More with Quick, Picture, Audio, Clips, PC, Controller, Guests and Power.">
  </picture>
</p>
<p align="center">
  <img src="docs/assets/readme/phone-center-side.webp" width="960" alt="A phone held sideways. The actions stand in two columns at the left and right edge, Return to stream at the bottom, and the game is in full view between them.">
</p>

**More** holds the rest, sorted into eight pages:

- **See more.** A **magnifier** makes a minimap larger, one button switches your color LUT on and off, and **Ctrl+Alt+Shift+F1** to **F12** jump between the PC’s monitors.
- **Keep the moment.** Save the last moments as a clip, or record, then watch, download and share it.
- **Use the PC.** Copy text, images and files both ways, hand over a USB device, blank the PC’s monitors with the **privacy curtain**, or install an update of the host.
- **Set the mood.** Night mode, headphone surround and **Couch Party Audio**, where every guest has their own balance of game and voices.
- **Take a break.** **Pause** the game, or put the PC to sleep. To move on from the TV to your phone, choose **Continue here** on the phone.

| Your device | Open the Control Center with |
| --- | --- |
| **Android** | **Back**, or **Start+Back+LB+RB** on a controller |
| **iPhone and iPad** | A tap with three fingers |
| **Windows and Linux** | **Ctrl+Alt+Shift+Tab**, or **Start+Back** on a controller |
| **macOS** | **Control+Option+Shift+Tab**, or **Start+Back** on a controller |
| **Apple TV** | **Play/Pause** on the remote |
| **LG webOS** | **BACK** held on the remote, or **Start+Back** on a controller |

On Android and computers, holding **Guide** for a second works too.

[Control Center guide](docs/controls.md#the-control-center) · [Clipboard, files &amp; USB devices](docs/sharing.md)

## Controls and settings that show what they do

Your controller is the settings page. Press a part of it to change it, and the drawing moves along with your sticks, triggers and buttons. The large circle shows what your thumb does and what the game gets.

<p align="center">
  <picture>
    <source media="(min-width: 601px) and (prefers-color-scheme: light)" srcset="docs/assets/readme/desktop-controls-light.webp">
    <source media="(min-width: 601px)" srcset="docs/assets/readme/desktop-controls.webp">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/readme/desktop-controls-small-light.webp">
    <source media="(max-width: 600px)" srcset="docs/assets/readme/desktop-controls-small.webp">
    <img src="docs/assets/readme/desktop-controls.webp" width="920" alt="The Controller page: a drawing of a PlayStation controller with labels for triggers, sticks, touchpad, buttons, motion, vibration and shortcuts. Below it stand the left stick’s live position, its two dead zones as handles, and the bars Left stick 77% and Game 79%.">
  </picture>
</p>

**Shortcuts without letting go of the controller.** Turn on **Hold Start radial wheel**, then hold **Start**, point at one of eight places and let go. A quick press of Start still goes to the game. The **PC keyboard** has all six rows, from **Esc** and **F12** down to the arrows, for a controller, a TV remote, a mouse or touch. A shortcut of your own can be a **timed macro** of up to 16 steps, each with its own hold and pause, and it runs from the wheel, a controller combo or the keyboard.

<p align="center">
  <img src="docs/assets/readme/desktop-radial-wheel.webp" width="410" alt="The radial wheel over a game with Control Center, Mouse, Keyboard, Overlay, Screenshot, Save clip, Unmute mic and Leave. Screenshot is selected, and the middle says Release Start.">
  <img src="docs/assets/readme/desktop-pc-keyboard.webp" width="410" alt="The PC keyboard over a game, with Ctrl locked, Shift held for the next key and the controller’s buttons listed below the keys.">
</p>

**Quick settings** holds what most people change. Previews show what smoothness, HDR, upscaling and picture size do before you start a game. A setting applies everywhere until you give one PC, game or profile its own value.

<p align="center">
  <picture>
    <source media="(min-width: 601px) and (prefers-color-scheme: light)" srcset="docs/assets/readme/desktop-settings-light.webp">
    <source media="(min-width: 601px)" srcset="docs/assets/readme/desktop-settings.webp">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/readme/desktop-settings-small-light.webp">
    <source media="(max-width: 600px)" srcset="docs/assets/readme/desktop-settings-small.webp">
    <img src="docs/assets/readme/desktop-settings.webp" width="920" alt="Quick settings, open at Stream smoothness, with the choices Auto, Low delay, Balanced and Smoothest. A drawing shows when frames arrive and how long each one stays on the screen.">
  </picture>
</p>

**Presets show their changes first,** so you know what you get before you press **Apply**. **Shortcuts** draws how long a button has to be held before it is Nightjar’s and not the game’s.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/readme/settings-presets-light.webp">
    <img src="docs/assets/readme/settings-presets.webp" width="410" alt="Six presets: Native, Desktop text, Enthusiast, Smooth TV, Wi-Fi / Away and Battery saver. Wi-Fi / Away is selected, with the old and new values for resolution, frame rate, bitrate and frame pacing.">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/readme/settings-shortcuts-light.webp">
    <img src="docs/assets/readme/settings-shortcuts.webp" width="410" alt="Shortcuts on the controller page: Options opens the radial wheel after 0.4 seconds, PS opens the Control Center after one second, and Share always goes to the game.">
  </picture>
</p>

- **Controllers.** Xbox, PlayStation, Nintendo Switch and Switch 2 Pro, Steam Deck, two **Joy-Con** as one, and the **Steam Controller (2026)** with trackpads, back grips and gyro. You choose which controller the PC sees, for each game.
- **DualSense in full.** Adaptive triggers, lightbar, Edge paddles, waveform haptics and the speaker over USB. Haptics and speaker work over Bluetooth too on Windows, Linux and macOS.
- **Gyro.** Aim with the controller or with your phone, all the time or only while you hold a button.
- **Mouse.** With a Rubylight PC, **Local cursor** draws the PC’s pointer on your device, so it doesn’t wait for the video. **Automatic mouse mode** captures the mouse in games and sets it free in menus and on the desktop.
- **Touch.** Move and resize the on-screen controls on Android, iPhone and iPad. On Android you can also split and mirror them, add zones for walking and looking around, and share a layout as a file.
- **Search in your own words.** “Input lag” or “second monitor” finds the setting.

[Controls guide](docs/controls.md) · [Settings reference](docs/settings.md) · [Settings per PC, game and profile](docs/settings.md#which-value-a-stream-uses)

## Every screen you own

Home opens with the game you played last, and one button resumes it. All your PCs and stores share one library, and Nightjar lays it out for the screen in front of you.

<p align="center">
  <picture>
    <source media="(max-width: 600px)" srcset="docs/assets/readme/every-screen-small.webp">
    <img src="docs/assets/readme/every-screen.webp" width="960" alt="Home on a computer, a phone, a TV, a handheld and a tablet. Racing Game is running, its art fills the screen, with a Resume button and a row of recently played games.">
  </picture>
</p>

| Screen | Made for it |
| --- | --- |
| **Windows, macOS and Linux** | In a window, borderless or full screen, and in a Space of its own on a Mac. **Create shortcut** puts a game on the Windows desktop or in the Linux app menu. |
| **Steam Deck and handhelds** | HDR and VRR in Game Mode, and the Deck’s own gyro, trackpads and back grips. The [Decky Loader plugin](docs/steam-deck.md#decky-loader-plugin) brings your PCs and games to Quick Access and puts a game into your Steam library with **X**. |
| **Android phones, tablets and foldables** | A picture that stays clear of the camera, layouts that follow the fold, **Create shortcut** for a game and a widget for your PCs. |
| **iPhone and iPad** | ProMotion, HDR with a white level you set, and layouts for a full-screen or half-open **iPhone Duo**. |
| **Android TV, Fire TV, Apple TV and LG webOS** | Every page works with the remote, in up to 4K, and with surround sound where the TV takes it. |

Button hints follow what you touched last: Xbox, PlayStation, Nintendo, keyboard or TV remote. There is a night look, a day look, **OLED black** and **high contrast**, in 15 languages.

**Every game has its own page,** with your playing time and stream settings of its own, and with a description and ratings where your PC or a game service provides them. **PCs** shows what each one is doing, and wakes up one that sleeps.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/readme/desktop-game-light.webp">
    <img src="docs/assets/readme/desktop-game.webp" width="410" alt="The page of a running game, with its art, the buttons Resume, Favourite and Options, a description, ratings, the publisher and the year.">
  </picture>
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/readme/desktop-pcs-light.webp">
    <img src="docs/assets/readme/desktop-pcs.webp" width="410" alt="Three PCs: one runs a game and offers Resume, one is online and can be opened, and one is off and can be woken up.">
  </picture>
</p>

> “The integrated library, session controls, and host-aware options make it feel like a complete console experience.” — **tylerlane**

[Home &amp; library](docs/console.md) · [Nightjar on a computer](protocol/desktop/README.md#using-nightjar) · [Steam Deck &amp; Game Mode](docs/steam-deck.md) · [Launcher integrations](docs/FRONTENDS.md)

## Play from anywhere, and together

**Two games from two PCs on one screen,** side by side or one above the other. Each side has its own controllers, sound output and microphone, and when one player leaves, the other gets the whole screen. It works on computers, Android TV and most newer Android phones and tablets, with any two Moonlight-compatible PCs.

<p align="center">
  <img src="docs/assets/readme/split-screen.webp" width="960" alt="A racing game on the left half of the screen and a puzzle on the right half. The Control Center belongs to the right side, which has a red frame.">
</p>

- **Private networks are built in.** Join your **Tailscale** network, or one or more **ZeroTier** networks, inside Nightjar. You don’t need to install a VPN. For a Rubylight PC, on Android, Windows, Linux, macOS, iPhone, iPad, Apple TV and LG webOS.
- **Or go direct.** With **Play over the internet**, Nightjar and your Rubylight PC find a path through both routers by themselves. They meet through public servers and OpenDHT, a public peer-to-peer directory that holds only encrypted notes. Connect once at home first.
- **Wake it from away.** A small computer or an Android TV box at home wakes the sleeping Rubylight PC for you.
- **Let a friend join.** Send a one-time link, or say yes when another device asks. Guests get the picture, the sound and a controller, and you decide about the rest.

[Play away from home](docs/remote-setup.md) · [Private networks](docs/remote-setup.md#private-networks) · [Split screen](docs/split-screen.md) · [Play together](docs/console.md#play-together)

<a id="games-and-work"></a>

## Work and AI agents

### Work: a Windows desktop of your own

**Workstation Mode** gives you a second Windows desktop on your PC. Open your code editor, a terminal and shared folders there, from a laptop or a tablet. A game at the desk keeps its focus, and the keyboard, mouse, clipboard and sound of Work stay in Work. When your PC offers it, **Work** appears beside **Games**.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/readme/desktop-work-light.webp">
    <img src="docs/assets/readme/desktop-work.webp" width="920" alt="Work on Studio PC: an active desktop with Leave and End Work, three saved workspaces to restore, the choice between the full desktop and app windows, and one viewer.">
  </picture>
</p>

- **App windows or the full desktop,** on computers and on Android. Keyboard and pointer stay with Work until you release them (**Ctrl+Alt+Shift+R**).
- **Leave and come back.** Your apps stay open when you disconnect. A browser can connect at `/work/` too.
- **Access is separate from games.** Work uses mutual TLS 1.3 and its own permission for each device; pairing for games grants none. At the PC, **Emergency disconnect** ends every connection. You set it up in the [Rubylight console](https://github.com/RamazanKara/Rubylight/blob/main/docs/workstation-mode.md) on Windows Pro, Education or Enterprise.

### Let an AI agent help, and take over any time

An AI assistant that speaks MCP can look at and control **Nightjar on a computer** or a **Rubylight PC**. It is off by default, and you always see what it does.

<p align="center">
  <img src="docs/assets/readme/desktop-mcp-active.webp" width="920" alt="A stream with a teal border and the bar AI AGENT ACTIVE, with Pause, Take over and the agent’s last five actions.">
</p>

- **You approve every session** before it accepts any input.
- **Your hand wins.** Touch the mouse, keyboard or controller and the agent pauses, every key and button it holds is released, and the border turns from **teal** to **amber**.
- **`Ctrl+Alt+Esc` stops it from anywhere.** Only you can allow it again, on this device.

To let an assistant only find out why a stream stutters, without seeing or controlling anything, use [AI troubleshooting](https://github.com/RamazanKara/Rubylight/blob/main/docs/ai-troubleshooting.md) (off by default).

<details>
<summary>Set up <code>rubylight-mcp</code> from source</summary>

`rubylight-mcp` is a program of its own and adds nothing to Nightjar. From a [Rubylight repository](https://github.com/RamazanKara/Rubylight) checkout, build and stage it with `python3 tools/mcp.py build`, then point your MCP client at `tools/mcp.py` (or run `python3 tools/mcp.py print-config` for an absolute staged binary path):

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

- Nightjar on a computer listens only while `mcp_computer_use_enabled` is on, or with `--enable-mcp-bridge`.
- After you touch the mouse, keyboard or controller, the agent stays paused for `5000 ms` by default.
- The server offers 9 `computer-use` tools over stdio. **`--dev`** adds 8 diagnostic tools for isolated tests.

</details>

[MCP Computer Use guide](https://github.com/RamazanKara/Rubylight/blob/main/docs/mcp-computer-use.md) · [`.mcp.json`](https://github.com/RamazanKara/Rubylight/blob/main/.mcp.json)

## Get started in three steps

1. **Prepare the PC.** Any [Moonlight-compatible host](#host-compatibility) will do. Need one? Try [Rubylight](https://github.com/RamazanKara/Rubylight) or [Sunshine](https://github.com/LizardByte/Sunshine).
2. **Pair on the same network.** [Install Nightjar](#install), select your PC and enter the PIN on the host’s pairing page. With Rubylight you can scan a **QR code** (Android, iPhone, iPad) or paste a **pairing link** (computer) instead. Coming from Moonlight on the same computer? [Bring its PCs along](docs/pairing.md#from-moonlight), already paired.
3. **Play.** Pick a game or **Desktop**.

[Quick start](docs/quick-start.md) · [Pairing and permissions](docs/pairing.md) · [Troubleshooting](docs/TROUBLESHOOTING.md)

<details>
<summary><b>Easy to miss</b></summary>

These settings are off until you turn them on. Type the name into **Search settings** to find them.

- **Clipboard sync.** Copy on one side, paste on the other. The PC must offer it and allow it for this device.
- **Use device motion sensors.** Aim with your phone or tablet when the controller has no gyro. Android, iPhone and iPad.
- **Microphone forwarding.** Talk in voice chat. A Rubylight PC needs Steam installed.
- **Input-only on any PC.** Your device as a controller, without a picture: long-press a game and choose **Input-only**. A small video stream still runs. Rubylight has **Remote Input** in the library instead, once **Remote Input app entry** is on in its console.
- **Step-based controller mouse.** Hit small targets with a controller: hold **X** in controller mouse mode to move in fixed steps.
- **10-bit SDR color.** Less banding in skies and gradients, for streams without HDR.

And these need no setting:

- **The PC takes your screen’s shape.** Nightjar asks for this screen’s own resolution. A PC with virtual displays (Rubylight on Windows 11 23H2 or later, Apollo, Vibepollo) makes one to match, ultrawide too.
- **Take your settings along.** A **backup** with a password moves settings, PCs and profiles between Android devices, or between Windows, Linux and Mac computers.
- **Using MoonDeck on a Steam Deck?** See [MoonDeck](docs/steam-deck.md#moondeck).

On a Rubylight PC, the launch curtain, clips and pausing a game are off until you [turn them on there](https://github.com/RamazanKara/Rubylight/blob/main/docs/features.md#turned-off-until-you-need-them).

</details>

## Install

Grab the package for your screen from the [latest release](https://github.com/RamazanKara/nightjar/releases/latest) (checksums in `SHA256SUMS-<version>.txt`, for Apple devices in `SHA256SUMS-<version>-apple.txt`). Check [system requirements](#requirements) before installing.

**A new version comes out every week.** Beta releases come out every day for experienced players who want the newest features first and don’t mind a rough edge: turn on **Settings → App → Beta releases**. Copies from Google Play, Flatpak and other stores stay with full versions.

| Device | Installation |
| --- | --- |
| Android phones, tablets &amp; handhelds | Install from [Google Play](https://play.google.com/store/apps/details?id=com.butterpollo.client) or download [nightjar.apk](https://github.com/RamazanKara/nightjar/releases/latest/download/nightjar.apk). |
| Android TV &amp; Fire TV | Install via Google Play where available, or enter **3815143** in AFTVnews' [Downloader](https://www.aftvnews.com/downloader/). |
| Windows (`x86_64` &amp; `arm64`) | Run the per-user setup executable (no admin required) or extract the portable ZIP. |
| macOS (Apple Silicon &amp; Intel) | Run `brew install --cask ramazankara/tap/nightjar`, or open the universal DMG and drag **Nightjar** to Applications. Then [allow it on first launch](protocol/desktop/README.md#install). |
| Linux (`x86_64` &amp; `aarch64`) | Install the **Flatpak** with the command below, or download the `.deb`, `.rpm`, AppImage or `.tar.gz`. |
| Steam Deck &amp; SteamOS | Follow the [Flatpak, Game Mode &amp; Decky Loader guide](docs/steam-deck.md). |
| iPhone &amp; iPad | [Sideload the iOS IPA](docs/ios.md) (`nightjar-ios-<version>-arm64.ipa`) with AltStore, SideStore, Sideloadly or Xcode. |
| Apple TV 4K | [Re-sign and install the tvOS IPA](docs/tvos.md) (`nightjar-tvos-<version>-arm64.ipa`, when the release includes it) with an Apple TV provisioning profile. |
| LG TV (webOS 4+) | Follow the [LG webOS guide](docs/webos.md) for Homebrew Channel or Developer Mode. For rooted TVs there is also [Nightjar Root](docs/webos.md#nightjar-root-for-rooted-tvs). |

```sh
flatpak install --user --from https://ramazankara.github.io/nightjar/flatpak/nightjar.flatpakref
```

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

Nightjar speaks standard Moonlight discovery, PIN pairing, Wake-on-LAN, app lists, video, sound and input with **any** compatible PC. What happens on your own device works with all of them: Real VRR and the other frame pacings, upscaling, frame generation on this device, split screen and the Control Center.

| Your PC runs | What you get with it |
| --- | --- |
| Any Moonlight host | H.264, HEVC and AV1, HDR10, surround sound, and controllers, mouse, keyboard and touch |
| [Sunshine](https://github.com/LizardByte/Sunshine) and its forks | DualSense adaptive triggers and lightbar, controller motion and touchpads, native touch and pen |
| [Apollo](https://github.com/ClassicOldSong/Apollo) and [Vibepollo](https://github.com/Nonary/Vibepollo) | A virtual display in your screen’s own resolution and refresh rate, one-time PIN pairing, permissions per device, clipboard and server commands |
| [Rubylight](https://rubylight.de/) | All of that, and one library from all your launchers, QR pairing, files, shared folders and USB devices, **Display phase lock**, **Frame Warp**, **Local cursor** and **Automatic mouse mode**, **Direct-UDP** input, **Play over the internet** and private networks, guests, co-op and **Couch Party Audio**, clips, pause and the launch curtain, HDR10+, HLG and Dolby Vision, 7.1.4, **Work** and AI agents |

Error correction, automatic bitrate on the PC, PyroWave and Dolby passthrough also work with every other host that offers them. When a host lacks something, Nightjar hides the option or says which setting or permission the PC needs. [What each host supports, with versions](docs/PARITY-MATRIX.md)

## Requirements

| Platform | Requirement |
| --- | --- |
| Android, Android TV, Fire TV | Android 7.1+. PyroWave needs 64-bit Android 10+ with Vulkan 1.1. Audio passthrough needs Android 10+; 7.1.4 needs Android 12L+ and a 12-channel output. |
| Windows | Windows 10 or 11 (`x86_64` or `arm64` native builds). HDR requires an HDR display with Windows HDR enabled. PyroWave GPU decoding needs Vulkan 1.3. |
| Linux &amp; SteamOS | `x86_64` or `aarch64` with glibc 2.35+ (Ubuntu 22.04, Debian 12, Fedora 36+, SteamOS). Hardware decode via VA-API (including native 8-bit H.264/HEVC VA-API), Vulkan Video, V4L2 M2M or NVDEC. |
| macOS | macOS 13+ on Apple silicon or Intel (VideoToolbox + Metal + MetalFX + ProMotion + Own Space). On Apple silicon, PyroWave decodes on the **GPU** by default, with [native Metal](docs/pyrowave-decode.md#apple-silicon-with-native-metal). Intel Macs decode it on the CPU. |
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
| Daily use | [Home &amp; library](docs/console.md), [Control Center](docs/controls.md#the-control-center), [controls &amp; controller editor](docs/controls.md), [split screen](docs/split-screen.md), [clipboard, files &amp; USB](docs/sharing.md), [MCP Computer Use](https://github.com/RamazanKara/Rubylight/blob/main/docs/mcp-computer-use.md) |
| Tuning | [Video &amp; latency](docs/video-and-latency.md), [Real VRR](docs/real-vrr.md), [Frame Warp](docs/video-and-latency.md#frame-warp), [PyroWave decode](docs/pyrowave-decode.md), [recovery &amp; automatic quality](docs/recovery-and-quality.md), [settings reference](docs/settings.md) |
| Diagnostics | [Troubleshooting](docs/TROUBLESHOOTING.md), [Stream Doctor &amp; health](docs/stream-health.md), [FAQ](docs/faq.md) |
| Platforms | [Desktop (Windows / Linux / macOS)](protocol/desktop/README.md), [Android &amp; desktop parity](docs/CLIENT-PARITY.md), [Steam Deck](docs/steam-deck.md), [iPhone &amp; iPad](docs/ios.md), [Apple TV](docs/tvos.md), [LG webOS](docs/webos.md) |

## What players are saying

> “Nightjar is currently my favourite Android client. I really love its modern, clean UI. It feels great to use!” — **daniel7277**

<details>
<summary>Read more feedback from players</summary>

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

Report bugs in the [issue tracker](https://github.com/RamazanKara/nightjar/issues/new/choose). Wish for a feature or vote for one in [Ideas](https://github.com/RamazanKara/Rubylight/discussions/categories/ideas). Submit hardware benchmarks in [device results](docs/devices.md) or improve any of Nightjar's **15 languages** in [translations](docs/TRANSLATIONS.md#help-translate). Optional support for ongoing development is also welcome via [Buy Me a Coffee](https://buymeacoffee.com/RamazanKara).

## Privacy

Video, audio, input, clipboard contents and files travel directly between your device and your PC — except that when you explicitly enable opt-in **MCP Computer Use**, connected local MCP clients receive screen captures and clipboard contents from your session and may forward them to the external AI provider you choose to use. Nightjar contacts GitHub to check for updates (the Google Play build updates through Play instead) and Moonlight's STUN server (`stun.moonlight-stream.org`) to learn the network's public address, so it can tell whether the PC is reachable from outside. To find a PC away from home, **Play over the internet** also asks `stun.cloudflare.com` and OpenDHT, a public peer-to-peer directory. On Android it also uses Moonlight's connection-test server (`android.conntest.moonlight-stream.org`) to diagnose connection failures. Problem reports stay on the device until you share them. The [privacy policy](docs/PRIVACY.md) has the details.

## License and credits

Nightjar is written and maintained by [RamazanKara](https://github.com/RamazanKara) and licensed under the [GNU General Public License v3.0](LICENSE.txt). Part of its code also carries an [app store permission](APP-STORE-EXCEPTION.md). Everyone who helped, with their GitHub names, is in [CONTRIBUTORS.md](CONTRIBUTORS.md).

**Pull request contributors** — thank you to everyone whose pull requests have been merged into Nightjar:
- **Wan Arif** ([@zerofltexx](https://github.com/zerofltexx)) for Apple TV (tvOS) support ([Rubylight#284](https://github.com/RamazanKara/Rubylight/pull/284)), **Cliwen21** ([@cliwen21](https://github.com/cliwen21)) for iPhone Duo screens and fold-aware layouts ([Rubylight#295](https://github.com/RamazanKara/Rubylight/pull/295)), **Karan Misra** ([@kidoman](https://github.com/kidoman)) for Apple CI runner retries and release verification ([Rubylight#300](https://github.com/RamazanKara/Rubylight/pull/300)), and **harleybong** ([@harleybong](https://github.com/harleybong)) for webOS packaging, quit handling, build optimization, defaults, polling, and cover-blur memory improvements ([#388](https://github.com/RamazanKara/nightjar/pull/388)–[#393](https://github.com/RamazanKara/nightjar/pull/393)) and separate pairings for two hosts on one PC ([#406](https://github.com/RamazanKara/nightjar/pull/406)), and **ouryuk** ([@ouryuk](https://github.com/ouryuk)) for direct HEVC display on the Raspberry Pi 5 ([Rubylight#323](https://github.com/RamazanKara/Rubylight/pull/323)).
- Thanks to [@chakib-belgaid](https://github.com/chakib-belgaid) for macOS support.
- Also thank you to [@umbertomarotta](https://github.com/umbertomarotta), [@griff12](https://github.com/griff12), [@justin-delano](https://github.com/justin-delano), [@madesho](https://github.com/madesho), [@kobimx](https://github.com/kobimx), [@fpanizza1](https://github.com/fpanizza1), [@MarcAlmirallBertran](https://github.com/MarcAlmirallBertran), [@Sapd](https://github.com/Sapd), [@karsyboy](https://github.com/karsyboy), [@sparky3387](https://github.com/sparky3387), [@jtsorlinis](https://github.com/jtsorlinis), [@bclarke123](https://github.com/bclarke123), [@NanashiGIT](https://github.com/NanashiGIT), [@JordanBourgault](https://github.com/JordanBourgault), [@n8jadams](https://github.com/n8jadams), [@jevonlipsey](https://github.com/jevonlipsey), [@buldezir](https://github.com/buldezir), and [@mayankvijay123](https://github.com/mayankvijay123) for their merged pull requests.

Nightjar is a fork of [Moonlight Android](https://github.com/moonlight-stream/moonlight-android) by Cameron Gutman, Diego Waxemberg, Aaron Neyer, Andrew Hennessy and contributors, and was previously published as Butterpollo and as Rubylight Android ([rename history](docs/RENAME.md)).

Nightjar also builds on the work of other open source projects. [License and credits](docs/index.md#license-and-credits) and the [desktop credits](protocol/desktop/README.md#credits) name them, [NOTICE](https://github.com/RamazanKara/Rubylight/blob/main/NOTICE) lists each part with its authors and license, and [THIRD_PARTY.md](https://github.com/RamazanKara/Rubylight/blob/main/rust/THIRD_PARTY.md) covers the bundled components. The [decoder notices](protocol/desktop/assets/NOTICE-DECODERS.txt) ship with each build.

[License](LICENSE.txt) · [Privacy](docs/PRIVACY.md)

<sub>Thank you to everyone who opened pull requests, reported bugs, requested features and tested builds; you are all in [CONTRIBUTORS.md](CONTRIBUTORS.md).</sub>
