# Nightjar on LG webOS TVs

[Nightjar docs](index.md) › [Get started](index.md#get-started) · [Building](building.md) · [Code map](code-map.md)

Nightjar runs as a native app on LG TVs from 2018 on (webOS 4 and later). It streams from PCs running Sunshine or another Moonlight host. You install it in the TV's Developer Mode as an `.ipk`; one file is for every TV. If your TV is rooted, there is also [Nightjar Root](#nightjar-root-for-rooted-tvs), an app of its own with two more switches.

To open Playnite Fullscreen or a game each time you launch Nightjar, choose **Open when Nightjar starts** in its menu. Press **Back** during the three-second countdown to stay in Nightjar. A sleeping PC wakes first if Wake-on-LAN is ready. If a start fails, Nightjar skips the next attempt so you can change **Settings → App → Startup screen**. Returning from another TV app leaves the current session alone.

**On LG TVs from 2018 and 2019 (webOS 4)** Nightjar plays H.264 with stereo sound, because these TVs give apps an older video decoder. See [TVs with webOS 4](#tvs-with-webos-4).

## What it does

The TV app shows Nightjar's own interface, the one the desktop app draws: Home with your games and their covers, the PCs, a page for every game, Settings and the same dialogs. It runs on the TV's engine, with the TV's hardware decoder (LG's NDL DirectMedia, the path moonlight-tv uses).

- **PCs:** found on your network, or added by address. While Nightjar knows no PC, it asks the network again every 20 seconds, and **Search again** does so at once. Pairing shows a PIN to type into the host's web page; for Sunshine that is `https://<pc>:47990`, then **PIN**. Where the host makes a one-time PIN (Rubylight, Apollo), **Pair with one-time PIN** in the PC's menu pairs with that PIN and its passphrase instead. Wake-on-LAN, rename, unpair and remove work as on the desktop; Nightjar keeps waking a PC for up to 90 seconds until it answers. On a PC that offers Nightjar's native API (Rubylight), the PC's menu also puts it to sleep, restarts or shuts it down and installs its host update, and the TV lets in or turns away other devices waiting to pair. **Manage PC → View details** tests whether the PC answers from the network the TV is on, and joins a Nucleus Co-op session that runs on it. Reconnect does not lead back into such a session: choose **Show sessions → Return to my slot** there.
- **Games.** Home keeps covers from paired PCs, even when they go offline. Open a cover for play time and **Stream settings** for that game. A compatible PC also shows your collections and when you last played. Favourites, hidden games and profiles work as on desktop. If another device is playing, **Continue here** can [move the stream](console.md#a-games-page) with the PC’s permission. To start a different game while keeping the first open, look for **Pause and play**. The first game must be idle and the PC must [allow pausing](console.md#quick-suspend) and have enough memory for both.
- **Settings:** start with **Quick settings**. Look under **Expert** for video codec options. Native resolution and Automatic frame rate follow the TV's panel as webOS reports it. On TVs with webOS 4, Native uses up to 1080p and Automatic uses up to 60 fps; you can [choose more](#tvs-with-webos-4). Above 4K or 60 fps, Settings warns that it may be more than the TV can decode in time; choose a lower frame rate or resolution if the stream falls behind. Turn off **Hide connection warnings** to be told at the start of a stream too, also about a codec the TV can't play, and while the TV's decoder falls behind. On the TV a stream follows Resolution, Frame rate, Bitrate, Video codec (Automatic, H.264, HEVC or AV1; PyroWave needs a GPU decoder the TV lacks, so a PyroWave chosen on another device streams as Automatic), HDR, 10-bit SDR color (HEVC or AV1; the stream says when the PC sends 8-bit instead), Audio (surround plays as 5.1 where the TV's output takes it), Play audio on the PC, Optimise game settings, Mouse mode (Captured for relative mouse look or Desktop pointer for absolute positioning), Mouse speed, Mouse back/forward buttons, Send system keys, Auto-reconnect, Network dropout timeout, PC display (PC display mode, PC render resolution and PC display scaling, under Display & image), HDR display calibration (webOS 5 or later), the statistics overlay and Interface size. For a stream that breaks up on a lossy connection, turn on **App → Show debug settings** and try **Automatic** under **Debug → Error correction (FEC)**. The default leaves recovery up to the PC. Settings that only the desktop app uses (its windows, decoders, upscaling, other mouse and keyboard options, microphone, other network tuning and updates) are hidden on the TV.
- **HDR display calibration** (**Settings → Video**, webOS 5 or later) shows its test pictures in HDR. A TV without HDR10 shows a preview and says so. If your TV has a resolution below 4K and doesn’t tell Nightjar whether it has HDR10, you see the preview too; HDR in a stream still works when you turn it on.
- **Display phase lock** is off by default. Under **Settings → Display & image**, turn it on to let a compatible PC time frames to the TV’s refresh. This can reduce delay and stutter, but checking the decoder takes extra work. Turn it off if playback gets worse. It needs webOS 5 or later, a TV that reports its output rate and a matching stream rate, such as 60 or 120 fps on a 120 Hz TV. When timing or decoder readings are unavailable, the PC keeps its usual timing.
- **Input:** the remote (arrows, OK, BACK, and Hold OK or a coloured key for options; during a stream, red is the right mouse button), the Magic Remote's pointer, USB mice, game controllers and USB keyboards. During a stream, the TV's own pointer hides automatically (returning in the Control Center, on-screen keyboard, and launcher; on webOS 24 / 9.x and later, Nightjar avoids SDL's transparent Wayland cursor surface so the TV's Magic Remote pointer does not freeze after leaving a stream, and reads a USB mouse directly while a stream captures it, so moving it does not bring the pointer back; the mouse goes back to the TV, and the pointer with it, while one of its own pages lies over the stream, a device that sends keys, such as a keyboard with a touchpad, does so for the rest of the stream, and Bluetooth mice always go through the TV); **Mouse mode** defaults to **Captured** (relative movement for games) and can be switched to **Desktop pointer** (absolute). With **Send system keys** on (default), webOS's Back/Esc key and the Windows key (webOS 23 and later) are forwarded to the PC alongside Alt+Tab; turn it off if you prefer short **BACK** on the remote to open the Control Center. A text field (Add a PC, a name, a number in Settings) opens the TV's keyboard when you choose it with OK or the pointer, or when it opens ready to type; **BACK** closes the keyboard and OK on the field opens it again. The arrows pass over a text field without opening it. During a stream it also opens when a text field on a Rubylight PC gets the focus, and closes with it; **Auto-open keyboard for text fields** turns that off.
- **Controllers:** Settings → Controller works as on the desktop: Controllers (each player, one player or off), Emulated controller, the buttons page with each controller model's mapping and the controller test, dead zones, motion, vibration, Nintendo layout, the buttons that leave the stream, the controller mouse (hold Start), holding Guide or pressing Back for the Control Center. Motion and the touchpad reach the PC, and a game's trigger rumble and light bar colour reach the controller, where the TV's SDL supports them. While a game starts without a controller, the connecting screen says so; when the last one disconnects in a stream, a message says what to do.
- **During a stream.** Open the Control Center with **Hold BACK** on the remote (a short **BACK** when **Send system keys** is off), **Start + Back** on a controller or **Ctrl+Alt+Shift+Tab** on a keyboard. It is one row along the bottom of the game, with **Return to stream** in the middle, what this stream allows beside it and everything else under **More**.
  - **Leave** returns to Nightjar and normally keeps the game running. With **Quit game when I leave** on, Nightjar asks first, including after the controller’s quit combo. **Quit game** asks to close the game on the PC. A compatible PC can also offer **Pause**, **Resume game** and **Leave and restore PC** under **More → Power**.
  - **Picture** opens bitrate controls where the PC can adjust the stream. **More → Picture → Why did my stream stutter?** shows what fell behind. On compatible PCs, Auto can try a lower bitrate and offer **Undo**.
  - **More** includes the TV’s keyboard (**BACK** closes it), shortcuts for the PC, statistics, the controller mouse and **Reconnect**. **Controller settings** leaves the stream for **Settings → Controller** and keeps the game running. Some PCs also offer commands, guest controls and audio effects. **More → Clips** can save a replay on a compatible PC.
- **Language:** **System default** follows the language of the TV's menus where the TV tells Nightjar what it is, and is read again when you come back to Nightjar. If the TV doesn't tell it, has no font with its letters, or Nightjar doesn't have that language, it speaks English; **Settings → App → Language** picks one by hand. Messages before, during and after a stream follow it too; only the labels of the statistics overlay and the technical details of an error stay English.
- **When a stream fails to start:** the message offers **Test the network**, as on the desktop. It checks whether your network lets a stream's ports out, against Moonlight's test server, and never touches the PC.
- **When the connection drops:** Nightjar goes back into the running game by itself, with up to five attempts within a minute. The remote's **BACK** or a click on **Stop reconnecting** ends that at once, a controller or keyboard once you have pressed nothing on it for a second, and leaving Nightjar ends it too. It only resumes the game, and never starts or closes one. If video fails to start on the TV, Nightjar can undo an automatic change or try a simpler picture and resume the same game once. It won’t reconnect if the PC ended the stream. **Settings → Streaming → Auto-reconnect** turns it off.
- **Remote Monitor and Remote Input:** where the PC lists these tiles, Remote Monitor shows the PC's extra display and sends no input, and Remote Input sends the TV's keyboard, mouse and controllers without a picture or sound. Both run beside a game, so their Control Center has no Quit game. Some PCs also publish tiles named `Disconnect` and `Terminate`. They ask first, then act on the PC without starting a stream. This hasn't been confirmed on a TV yet.
- **When another app takes the TV's video decoder:** Nightjar keeps the stream when the TV refuses its picture, says so and keeps trying to bring the picture back. This hasn't been confirmed on a TV yet: if the picture stays frozen, choose **Reconnect** in the Control Center. On webOS 4.4 the stream ends and offers **Reconnect**.
- **When video data is lost:** H.264 and HEVC streams need a new key frame from the PC to recover. Nightjar asks for the first one at once. Any further request waits until at least 1.5 seconds after the last one, so that the TV can drain its buffer. Repeated loss can therefore take longer to recover from.
- **HEVC with one reference frame:** Nightjar asks the PC to build each HEVC picture from a single earlier one. The TV then holds fewer pictures, which can reduce delay at high frame rates. AV1 can also recover from loss without a key frame.
- **When the TV's player is late:** a TV can take the first pictures before its player is ready for them. Nightjar then asks the PC for a fresh key frame, and `nightjar.log` has a line beginning with `ndl: player ready`. This hasn't been confirmed on a TV yet.
- **Not on the TV:** the microphone, clipboard, USB forwarding, a DualSense's speaker and waveform haptics, and files: sending them, shared folders and saved clips. The TV has no browser for Nightjar to open either, so its guides, a PC's web UI and other links show their address to open on another device.
- **Xbox Elite Series 2 over Bluetooth:** webOS 26 also takes this controller for a remote, so each press would count twice and games would switch between keyboard and controller prompts. While Nightjar is in front, it keeps the controller from the TV. The TV gets it back for its own pages, its keyboard and when you leave Nightjar. On LG's home screen the buttons stay as the TV reads them.
- **The TV's own settings:** the remote's settings key opens them at any time, also over a running game. On webOS 26 this also leaves a controller's View button to webOS, which may open LG's Gaming Portal.

## TVs with webOS 4

LG's 4K TVs from 2018 and 2019 differ in what their decoder takes: 4K at 60 fps on some, 4K at 30 fps on others. Nightjar asks the TV when it starts and keeps every stream within the answer.

- **Native and Automatic** stay at up to 1080p and 60 fps, which every one of these TVs plays.
- **For 4K**, choose the resolution and frame rate in **Settings**. If the TV can't have both, Nightjar keeps the frame rate and makes the picture smaller: 4K at 60 fps then becomes 1440p at 60 fps. A message at the start says what the stream uses. With **Bitrate** set to **Auto**, a picture above 1080p gets at most 50 Mbps, the most LG names for these TVs. A bitrate you choose yourself stays as chosen there.
- **If the TV doesn't answer**, 1080p at 60 fps is the limit. A stream you set larger then gets at most the usual bitrate for 1080p; to use your own, choose 1080p yourself.
- **If the TV shows no picture** above 1080p at 60 fps, Nightjar ends the stream after about five seconds and says so. If you had chosen more than 50 Mbps, it then uses at most 50 Mbps with the same picture until you close Nightjar. Otherwise it uses a smaller picture until then. If the TV shows nothing again later at up to 50 Mbps, Nightjar stays with the smaller picture on this TV.
- **If 4K stutters**, open **More → Picture → Why did my stream stutter?**. If the TV can’t keep up with more than 50 Mbps above 1080p, Nightjar tells you and limits subsequent streams to 50 Mbps until you close the app.
- **If playback stops after a few seconds**, Nightjar restarts the decoder once when the TV refuses every frame for five seconds and ends the stream so you can reconnect. Some webOS 4 TVs still stop after a few seconds.
- HEVC, AV1, HDR and surround sound need webOS 5 or later.

`nightjar.log` has the TV's answer in the lines that begin with `decoder:`.

**Back to version 8.1.0.** Version 8.1.0 was the last with a package of its own for webOS 4. If a later version doesn't open on your TV or plays worse there:

1. Choose **Uninstall** for Nightjar in Homebrew Channel or webOS Dev Manager. Your PCs and settings stay in [Nightjar's data folder](#troubleshooting).
2. Download `com.butterpollo.nightjar_8.1.0_arm-webos44.ipk` from the [8.1.0 release](https://github.com/RamazanKara/nightjar/releases/tag/v8.1.0) and install it with [webOS Dev Manager](#install-with-webos-dev-manager).

Homebrew Channel then shows the newer version again, but installs it only when you choose it. Please [report](https://github.com/RamazanKara/nightjar/issues) what happened, with the TV's model and `nightjar.log`.

## Install with Homebrew Channel (automatic updates)

If your LG TV already has the [webOS Homebrew Channel](https://github.com/webosbrew/webos-homebrew-channel) installed, add Nightjar's repository once to install Nightjar and receive updates directly on the TV:

1. Open **Homebrew Channel** on the TV and go to **Settings → Repositories**.
2. Add the repository URL:

   ```text
   https://ramazankara.github.io/nightjar/webos/repo.json
   ```

3. Return to the main list, pick **Nightjar**, and choose **Install** (or **Update** whenever a new release ships).

Each stable GitHub release automatically publishes an updated repository manifest and SHA-256 checksum to this address.

**If you added `https://ramazankara.github.io/nightjar/webos44/repo.json`** for a TV with webOS 4, you don't have to change anything. Until version 8.1.0, these TVs had a package of their own there; the address now brings the same package as the other one, as a normal update that keeps your PCs and settings.

For catalog maintainers, every stable release has `com.butterpollo.nightjar.manifest.json` and, for Nightjar Root, `com.butterpollo.nightjar.root.manifest.json`. The download URL and SHA-256 digest in each identify the package of that exact release.

## Install with webOS Dev Manager

1. **Turn on Developer Mode on the TV:**
   1. Install the **Developer Mode** app from the LG Content Store.
   2. Sign in with an LG developer account.
   3. Turn on **Dev Mode Status** and let the TV restart.
   4. Turn on **Key Server**.
2. **Add the TV to Dev Manager:**
   1. Install [webOS Dev Manager](https://github.com/webosbrew/dev-manager-desktop/releases) on your computer.
   2. Add the TV with its IP address and the passphrase the Developer Mode app shows.
   3. On webOS 26, use Dev Manager **1.99.20 or later**. Older versions cannot install on webOS 11.x, which is the version webOS 26 reports.
3. **Install Nightjar:** in Dev Manager open **Apps**, choose **Install**, and pick the file ending in `_arm.ipk`. It is on the page of the [latest release](https://github.com/RamazanKara/nightjar/releases/latest).
4. Start **Nightjar** from the TV's home screen.

Developer Mode expires after 50 hours unless you extend it in the Developer Mode app. Dev Manager can extend it for you.

## Nightjar Root for rooted TVs

Nightjar Root is Nightjar with two things that only a rooted TV allows. It is an app of its own with a `#` on its icon, so you can have it beside the ordinary Nightjar or instead of it. The ordinary Nightjar never asks for root.

**Rooted** means that apps like Homebrew Channel can change parts of the TV that LG keeps closed. Whether your TV can be rooted depends on its model and webOS version. If you don't know whether yours is rooted, take the ordinary Nightjar. Nightjar Root doesn't root a TV.

Both switches are under **Settings → Streaming → Rooted TV**:

- **Larger receive buffer and memory protection** (on). High bitrates get more room, so a burst is less likely to lose packets: the TV's limit for receive buffers rises to 8 MiB, unless it is higher already. It also makes it less likely that the TV closes Nightjar when its memory runs low. The larger limit stays until the TV restarts, for other apps too.
- **TV game mode** (on). When you start a stream, the TV switches to its Game picture and sound, and motion smoothing and noise reduction go off, which means less delay. In HDR it uses the TV's Game mode for HDR. When the stream ends, your own settings come back. What you change with the remote during a stream stays as you set it. If a stream is cut off, for example by a power cut, your settings come back at the next start of Nightjar Root. Those for HDR come back after the next HDR stream, because webOS changes them only while the TV shows HDR. The same happens if a stream changes from HDR to SDR before it ends, or if an HDR stream loses the PC and can't reconnect. If you turn TV game mode off in between, Nightjar Root asks once whether you want your settings back.

Everything else works as in the ordinary Nightjar. If Nightjar Root finds no Homebrew Channel with root access, it says so beside the switches and plays like the ordinary app.

**Install it** in one of these ways:

- **Homebrew Channel:** add [the same repository](#install-with-homebrew-channel-automatic-updates) as for Nightjar and pick **Nightjar Root**. Each app gets its own updates.
- **webOS Dev Manager:** pick the file ending in `_arm-rooted.ipk` on the page of the [latest release](https://github.com/RamazanKara/nightjar/releases/latest).

The first time it starts, Nightjar Root takes over your PCs, their pairing and your settings from the ordinary Nightjar, where the TV lets it read them. If it shows no PCs, add and pair them again. From then on each app keeps its own list and settings, and its own `nightjar.log`, in `/media/developer/temp/nightjar-root/`. To your PCs both apps are still the same device, so if you unpair the TV on a PC, you have to pair both again.

**To go back**, end the stream so that your picture settings return, uninstall Nightjar Root in Homebrew Channel or Dev Manager, and restart the TV. The restart sets the receive buffer back to the TV's own limit. Nothing else stays changed, and the ordinary Nightjar has its PCs and settings as before.

The lines in `nightjar.log` that begin with `root:` or `game mode:` say what it found and changed.

## Private networks

In **Streaming**, turn on **Play over the internet** and open **Private networks**.
Add the same network as the PC. For Tailscale, select **Sign in** and scan
the code with your phone. Keep the code private and close it when done.
For ZeroTier, enter the 16-digit network ID and approve the TV in the network
console. Leaving the app suspends membership until you return.

## Build the .ipk

On Linux or macOS, with [rustup](https://rustup.rs), [zig](https://ziglang.org) 0.15.2 and CMake installed:

```bash
protocol/build-webos.sh
```

To include both providers, install Go 1.27.5 and Git, then run
`RUBYLIGHT_NETWORK_SDKS=1 protocol/build-webos.sh`. CI checks the final
package using QEMU with the ARM glibc 2.24 loader.

- **Output:** `com.butterpollo.nightjar_<version>_arm.ipk` and, for rooted TVs, `com.butterpollo.nightjar.root_<version>_arm-rooted.ipk`, both in `protocol/target/webos/`. The version is the Android app's `versionName`. They come from the same code; the Cargo feature `root` adds what [Nightjar Root](#nightjar-root-for-rooted-tvs) does.
- **No LG SDK needed:** zig cross-compiles and links for the TV's 32-bit ARM userland, against the system library (glibc 2.24) of webOS 4, so that the app starts there too. The app opens NDL DirectMedia and libopus from the TV at run time.
- **SDL comes with the app:** the first build downloads webosbrew's [SDL-webOS](https://github.com/webosbrew/SDL-webOS) 2.30.12, the build moonlight-tv ships. The download is checked against a fixed SHA-256 and packaged in `lib/backports/`. LG's own SDL 2.0.14 does not deliver the remote's arrow keys to the app.
- **`NIGHTJAR_WEBOS_SDL=/path/libSDL2-2.0.so.0`** ships another SDL build instead. **`NIGHTJAR_WEBOS_SDL=system`** ships none and uses the TV's SDL.
- **Opus comes with the app too:** webOS 4 has no libopus. The first build downloads Opus 1.5.2, checks it against a fixed SHA-256 and compiles it into `lib/`. A TV that has its own libopus uses that.
- **`NIGHTJAR_WEBOS_OPUS=/path/libopus.so.0`** ships another libopus instead of building one.

## Troubleshooting

Nightjar writes `nightjar.log` (and `nightjar.log.prev` from the run before) to its data folder. It keeps its pairing data and settings there too. **Settings** shows the folder's path at the bottom of the screen.

- **Usual location:** `/media/developer/temp/nightjar/`. Open it in Dev Manager's **Files**. This folder is kept across restarts and reinstalls.
- **Fallback:** if the TV doesn't let the app write there, the log goes to the next writable folder. The log's first lines list the folders it couldn't use.
- **A damaged pairing key:** if `identity.json` can't be read, Nightjar says so at the start and offers **Try again**, **Pair again** and **Close**. **Pair again** gives the TV a new key, so every PC has to be paired once more; the old file stays beside it as `identity.json.old1`.
- **What the log shows:** each stream's start and what failed (the decoder, a PC's answer, saving, a crash). Covers are cached in its `covers/` folder.

- **The app closes right after it starts:** `nightjar.log` has the reason. When the TV gives Nightjar no window, it also asks the TV to show a message naming that file; some TVs may not allow it. On webOS 24 and later, a firmware update can leave Developer Mode's jail without its settings: turn Developer Mode off, restart the TV and turn it on again. If it still closes, send `nightjar.log` and `nightjar.log.prev` with your report.
- **It worked before a webOS update and now hangs:** reinstall the `.ipk`.
- **No PCs appear:** add the PC by its address. Discovery needs mDNS, which some networks block.
- **"The PC answered, but no video arrived"** or **"a firewall or router is blocking the stream":** allow the host in the PC's firewall. It needs TCP 48010 and UDP 47998–48000. If something went wrong on a Rubylight PC, the page shows the PC's own reason instead.
- **The picture stutters or breaks up.** Check **More → Picture → Why did my stream stutter?** for the cause and any automatic change. A wired connection helps most at 4K and 120 fps. On a rooted TV, [Nightjar Root](#nightjar-root-for-rooted-tvs) gives high bitrates more room.
- **The picture lags behind the controls:** **Statistics** splits the delay Nightjar can see into its stages: **PC encode** (the host's capture to send), **Frame transfer** (a frame's first packet to its last), **Nightjar** (its queue and the hand-off to the TV's decoder), **TV buffer** (pictures waiting inside the TV's decoder) and their sum, **Measured delay**; the TV's own decoding and picture processing are not in it. A TV buffer of more than one or two frames, or one that keeps rising, means the TV can't keep up: lower Resolution or Frame rate. A long Frame transfer means the link is slow for the bitrate. The TV's TruMotion (OLED Motion) and noise reduction add delay of their own; the remote's settings key turns them off during a stream. On a rooted TV, [Nightjar Root](#nightjar-root-for-rooted-tvs) can do that for each stream.
- **Surround sound shows "Stereo only on this TV":** the TV's NDL output does not report multichannel PCM, so Nightjar asks the PC for stereo.
