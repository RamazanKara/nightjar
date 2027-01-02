# Nightjar on iOS and iPadOS

[Nightjar docs](index.md) › [Get started](index.md#get-started) · [Building](building.md) · [Code map](code-map.md)

Nightjar runs as a native app on iPhone and iPad with iOS / iPadOS 16 or later. It is built directly on Nightjar's unified Rust client and Apple media engine (`nightjar-core`, `nightjar-policy`, `nightjar-desktop-media`, `nightjar-desktop-ui`), streaming from PCs running Sunshine, Apollo, Vibepollo, Rubylight or another Moonlight-compatible host. You install it as an `.ipa` via AltStore, SideStore, Sideloadly or Xcode.

## What it does

The iOS and iPadOS app runs the same interface, Rust streaming engine and Apple VideoToolbox + Metal pipeline as Nightjar for macOS, combined with Nightjar's mobile touch and on-screen controls:

- **PCs and library:** discovery over mDNS (`_nvstream._tcp`), manual addresses, IPv6, Wake-on-LAN, away wake relay, PIN / one-time PIN / camera QR pairing (`rubylight://` links), Home with cover art, Continue playing, store shelves, Host Hub Sync, per-PC / per-game settings and profiles, network-aware cellular/metered bitrate cap (`NWPathMonitor`), and Rubylight host power controls and one-tap updates.
- **Video and display:** hardware H.264, HEVC and AV1 decoding through VideoToolbox into zero-copy Metal surfaces (`CVPixelBuffer` / `IOSurface`), Metal shaders for packed YUV 4:4:4, FSR 1 and SGSR 1, MetalFX spatial upscaling on supported Apple GPUs, HDR10 / EDR output with optional max-brightness boost during HDR streams, ProMotion up to 120 Hz with `CADisplayLink` phase-lock timing, safe-area fit around the Dynamic Island / notch / home indicator, manual picture position, pinch-to-zoom and pan, and per-stream orientation lock / 180° flip. PyroWave runs on the Rust CPU decoder with Metal wavelet presentation.
- **HDR white level:** if HDR looks too dark, lower **HDR white level** in Settings. It says how many nits of the picture show as normal white, from 80 to 300 with 203 as the default. A lower value brightens the whole picture, but bright details can blend together. It needs **HDR** on and applies from the next stream or reconnect. A PC or a game can have its own value.
- **Audio and haptics:** stereo, 5.1 and 7.1 Opus audio over `AVAudioSession` (with automatic route-change and interruption recovery), [Spatial sound](video-and-latency.md#spatial-sound) through Apple's spatial mixer on headphones, Couch Party Audio mixing, per-game PC speaker routing, microphone forwarding with echo cancellation (`AVAudioSession` PlayAndRecord + Bluetooth HFP toggle), device Taptic Engine rumble fallback (`CoreHaptics`), tactile feedback for on-screen controls, and client-side Audio-to-Haptics DSP.
- **Touch, controllers, keyboard and Apple Pencil:**
  - **Six touch modes:** Trackpad (relative with glide), Touchpad, Direct mouse, Local cursor (zero-latency host cursor shapes & position sync), Native multi-touch, and Off, plus configurable 3-finger and 4-finger tap gestures.
  - [**Shortcut buttons**](controls.md#shortcut-buttons-on-iphone-and-ipad) let you hold keys while drawing, switch layouts, and assign double-tap or squeeze on a supported Apple Pencil. The panel starts off. Search Settings for **Shortcut buttons** to get started.
  - **Sculpted on-screen controller:** full virtual gamepad with an in-stream layout editor (drag/resize/hide controls, separate landscape and portrait layouts saved to disk, auto-hide when a physical controller connects, opaque/opacity/scale/glyph/stick-mode settings).
  - **On-screen PC keyboard & system keyboard:** a built-in PC keyboard (Esc, F1–F12, arrows, sticky modifiers; **Keys** in its header hides the function keys, the number row or the navigation keys for larger keys) alongside iOS's native soft keyboard that follows host text fields and adjusts for keyboard occlusion.
  - **Physical controllers, mouse/trackpad and Apple Pencil:** MFi, PlayStation DualSense / DualShock 4, Xbox and Nintendo controllers via Apple's `GameController` framework (through SDL3), DualSense trigger effects, optional `CoreMotion` device gyro fallback for telescopic controllers without an IMU, iPadOS Magic Keyboard trackpad gestures and external keyboards, and Apple Pencil pressure, tilt, hover, barrel roll, double-tap and squeeze support.
    - **Apple Pencil hover** (iPadOS 16.1 or later; hover tilt from iPadOS 16.4): iPad Pro 11-inch (4th generation), iPad Pro 12.9-inch (6th generation), iPad Pro 11-inch and 13-inch (M4 and later), iPad Air 11-inch and 13-inch (M2 and later), and iPad mini (A17 Pro and later), with Apple Pencil (2nd generation), Apple Pencil (USB-C) or Apple Pencil Pro.
    - **Apple Pencil barrel roll** (iPadOS 17.5 or later): Apple Pencil Pro on iPad Pro (M4 and later), iPad Air (M2 and later), and iPad mini (A17 Pro and later). Requires a host that accepts pen barrel roll (such as Rubylight on Windows or Linux).
- **Control Center and sharing.** Common actions sit in one row along the bottom of the game with **Return to stream** in the middle, below the picture on an upright iPhone and in two rails at its edges when you hold it sideways. Choose **More** for the PC keyboard, touch modes, controller layout, video output, audio, guest access, file transfers and [recording clips](console.md#instant-replay). **Pause** is available when the PC permits it. The **On-screen menu button** opens the same menu; on an iPad it drops down from the button. To hide or show it during a stream, set **Three-finger tap** or **Four-finger tap** to **On-screen menu button**. The button follows its setting again once the Control Center opens or the stream ends. **More → Quick → Home Screen** shows the iPhone’s or iPad’s Home Screen; **Edit Control Center** puts it in the row.
- **Files and clips.** Select files in the iOS file picker. Downloads, saved clips and screenshots appear under **Nightjar** in Files. Choose **Share** on a new clip after playing to open the iOS share sheet. Nightjar keeps the display awake during a transfer. Locking the device or switching apps gives it only a few more seconds to finish.
- **Monitor or TV** — a connected display shows the stream full screen while the device is its touchpad and keyboard. See [Stream on a monitor or TV](#stream-on-a-monitor-or-tv).
- **Siri and Shortcuts** — Say “Continue my last game in Nightjar”, “Show games in Nightjar” or “Show PCs in Nightjar”, or find these actions in Spotlight and the Shortcuts app. Nightjar checks your app PIN if set, then gives you 3 seconds to cancel. It wakes the PC if needed and never closes a running game or takes over from another device. If the PC can’t say who owns a running game, resume it by hand. The actions share no game titles, PC names or addresses with Siri.
- **iPhone Duo** — Open or close the phone during a stream to move the picture and touch controls between screens. Native resolution uses the inner screen size on both screens. Change the sidebar position on the inner screen under Settings › App › Side bar position. On the inner screen, the list of settings sections and the settings beside it scroll separately. The sidebar keeps its size when text gets larger. When you use Nightjar beside another app, the sidebar stays on your chosen side of the Nightjar window and has room of its own, so it doesn't cover the page.
  - New installations start at 2670×1808, 80 Mbps and Multi-touch with automatic keyboard opening off. Existing settings stay in place.
  - With automatic orientation, stand the phone half open in portrait to play above the fold. Turn on On-screen controls in Control Center to use the lower half as a gamepad. In landscape the picture spans the screen and Control Center opens to the right of the fold.
  - Half-open layouts require iOS 27.1 or later and a build made with the iOS 27.1 SDK or later. Builds made with older SDKs still support switching screens on a recognized Duo.
- **Not on iOS:** Second desktop (private desktops and approved program windows), USB device forwarding (iOS sandboxes raw USB access), DualSense Bluetooth speaker audio, desktop window modes, and desktop auto-start.

## Using the launcher on iPhone and iPad

Leave **Interface size** on **Auto** to follow your device’s text size. Nightjar fits the launcher to the space left in the current orientation. Swipe inward from the leading screen edge with one finger to go back one page. A second touch cancels the gesture. During a stream, the launcher gives up that gesture.

Press and hold a game to see its actions. **Share** opens the iOS share sheet with a link to the game’s page. The recipient needs a paired PC with that game and decides when to press **Play**.

Add Nightjar’s widget to the Home Screen or Lock Screen. **Continue** opens the most recent visible, installed game of a paired PC after Nightjar’s usual PIN check, or returns to the start page if there is none. The medium widget also opens **Games** and **PCs**. The widget opens the selected page without automatically launching a game. If you’re still streaming, a tap returns to the stream.

On iOS 16.2 or later, a Live Activity shows elapsed time and stream status on supported devices. On iOS and iPadOS 17 or later, press **Leave** in the expanded Dynamic Island or on the Lock Screen to end the stream without opening Nightjar; it keeps the game running on the PC (even if **Quit game when I leave** is on, since the indicator cannot ask first) and hides itself once the indicator goes stale. The Live Activity leaves out game titles and PC names. A Nightjar PIN lock turns it off. You can dismiss it or turn off Live Activities in iOS. The indicator can go stale after three minutes without an update. It does not keep a background stream connected.

## Stream on a monitor or TV

Connect a monitor or TV and start a stream, or connect it during one. The picture goes to the monitor full screen, and the PC is asked for the monitor's own resolution and refresh rate where Settings leave them on Display. HDR shows when HDR is on in Nightjar and the monitor takes it. The iPhone or iPad turns black and becomes the touchpad: keyboard, on-screen controls, statistics, notices and the floating button for Control Center stay on it. Fingers move the pointer (Trackpad or Touchpad), since they cannot see what they touch; Apple Pencil and an absolute mouse use the whole device for the whole monitor.

- **Which devices:** iPads with USB-C, and iPhones with USB-C that support display output (iPhone 15 and later, but not iPhone 16e and 17e), up to 4K at 60 Hz as Apple states it. Others can use a TV through AirPlay, which adds its own delay.
- **Turn it off:** **Settings → Display & image → Stream on a connected monitor**, or **Video output** in Control Center during a stream. iOS then mirrors the device's screen, as every app without this does.
- **During a stream:** a Rubylight PC changes the running stream to the monitor's size and back. Any other PC gets one reconnect to the same game, not in the first ten seconds and not when only the refresh rate differs. A fixed resolution in Settings stays as it is and is scaled.
- **Unplugging** brings the picture back to the device at once. Leaving Nightjar, locking the device or answering a call stops the picture as without a monitor; it goes on when Nightjar is in front again.
- **A monitor that sleeps** or is switched off at its button while iOS still reports it: the device goes on as touchpad, and Nightjar offers the monitor a picture every two seconds until it shows one.
- **Stage Manager:** with Nightjar's own window on the monitor the stream stays in that window. If iOS keeps the monitor for other apps' windows, the picture returns to the iPad after two seconds.
- **Between streams** iOS mirrors the device, so Nightjar's library shows on both.

### Check it on a device

The Simulator's extra display cannot be added from the command line, so no automatic test covers the monitor itself.

Needs an iPad or iPhone from the list above, a USB-C or HDMI monitor and, best, a Rubylight PC and one with another host. Note the iOS version, the device, the monitor and the cable or adapter.

1. Connect the monitor, open Nightjar and check that the monitor mirrors the library.
2. Start a stream with Resolution and Frame rate on Display. The monitor must show only the stream, without black borders on a 16:9 monitor; the device must be black with a short text and the on-screen menu button. In Statistics the size and rate are the monitor's.
3. Move and tap on the device, use two fingers to scroll, open the keyboard and Control Center. All of it must stay on the device, and the pointer must move on the monitor.
4. Switch **Video output** off and on in Control Center. Off: the stream is on the device and mirrored. On: it is on the monitor alone.
5. Unplug the monitor. The stream must be on the device within a second, with the notice "Video is back on this device." Plug it in again: the monitor takes the picture after about a second. Do it with both PCs, and once in the first ten seconds of a stream.
   Then switch the monitor off at its button for 20 seconds: touchpad and Control Center must react as before, and the picture must be back within about two seconds of switching it on.
6. Turn on HDR in Nightjar and on the monitor and repeat step 2 with an HDR game: bright parts must be brighter than white text on the desktop, and the colors must match the device's.
7. Open iOS's Control Center, lock the device, take a call and switch to another app and back. The stream must go on on the monitor each time.
8. On an iPad with Stage Manager turned on for the monitor: start a stream with Nightjar's window on the iPad, then move that window to the monitor.
9. Start a stream to an Apple TV or AirPlay TV in the same way.
10. Leave the stream. The monitor must mirror the library again.

Send the log (**Settings → App → Report a problem**). Its lines "the picture goes to a monitor" and "the picture returns from the monitor" name the size and rate iOS reported. If the monitor only ever mirrors, look for "iOS offers no monitor for this stream now": iOS then never gave Nightjar the monitor, which is the first thing to know.

## Install (.ipa sideloading)

Nightjar for iOS and iPadOS is distributed as an ad-hoc-signed `.ipa` (`nightjar-ios-<version>-arm64.ipa` on GitHub Releases, built locally as `Nightjar-<version>-ios-arm64.ipa`). Sideloading tools re-sign it with your Apple ID or developer certificate on install:

- **AltStore Classic and compatible tools** can check for updates from Nightjar’s stable releases. In **Sources**, add `https://github.com/RamazanKara/nightjar/releases/latest/download/nightjar-source.json`, then select Nightjar. The source lists the current stable IPA and its privacy permissions. It is available on releases that include `nightjar-source.json`.
- **Nightjar itself** looks for a new stable release when it starts, at most every 12 hours, and links to its page. It installs nothing. Turn this off under Settings › App › **Check for updates automatically**. **Beta releases** below it also offers a beta that has the package for this device.
- **Manual install** remains available. Download `nightjar-ios-<version>-arm64.ipa` on your iPhone or iPad, open it in AltStore or SideStore, and refresh its signature as required by your account.
- **Sideloadly:** connect your iPhone or iPad to your computer, drop `nightjar-ios-<version>-arm64.ipa` into Sideloadly, and install.
- **Xcode:** connect your device, open **Window → Devices and Simulators**, and install an Xcode-signed `.app` / `.ipa` built from source.

If the signing tool asks about app extensions, keep **NightjarWidget** to use the widget and Live Activity. The extension has its own identifier under the app’s bundle identifier. Both need to be re-signed together. The widget and activity use no shared account or push service.

On first launch, allow **Local Network** access when iOS prompts so Nightjar can discover and stream from your PC.

### Private networks

Turn on **Play over the internet** and open **Streaming → Private networks**.
Nightjar runs Tailscale and ZeroTier inside the app. It pauses idle memberships
in the background and resumes them on return if the setting is still on.
A stream or a pending Tailscale sign-in keeps its session until the OS suspends
or terminates the app. Return to Nightjar after signing in through the browser.

Release builds include two frameworks. When re-signing, sign both inside
`Nightjar.app/Frameworks` with the app’s identity before signing the app.
Verify the original release before re-signing. After re-signing, add
`--resigned` to the verifier command to check the new team and inventory.
No VPN extension is required. Omit `RUBYLIGHT_NETWORK_SDKS` to build without
these providers.

## Build the .ipa and Simulator .app

On macOS with Xcode 27.1 or later (iOS 27.1 SDK for iPhone Duo; `IPHONEOS_DEPLOYMENT_TARGET` stays 16.0 so the app still supports iOS 16+), Rust stable and Python 3.10+:

```sh
brew install cmake meson ninja pkg-config
# Use Go 1.27.5 to match the release frameworks.
export RUBYLIGHT_NETWORK_SDKS=1
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
cd protocol

# Release device .ipa (Payload/Nightjar.app):
python3 desktop/package-ios.py --ipa
python3 desktop/tests/verify_ios_bundle.py --platform device --arch arm64 \
  target/aarch64-apple-ios/release/Nightjar-*-ios-arm64.ipa

# Debug iOS Simulator .app (Apple Silicon):
python3 desktop/package-ios.py --debug --simulator
python3 desktop/tests/verify_ios_bundle.py --platform simulator --arch arm64 \
  target/aarch64-apple-ios-sim/debug/Nightjar.app
```

- **Static native dependencies:** `desktop-media/ios-deps.sh` builds checksum-pinned static `libSDL3.a` (with Nightjar's Metal/HDR patches), `libopus.a`, `libdav1d.a` and decode-only `libavcodec.a`/`libavutil.a` (with VideoToolbox Metal-buffer patch) for `iphoneos` or `iphonesimulator`, cached under `protocol/target/ios-native/`.
- **App Store builds:** Apple's App Store refuses apps that use undocumented interfaces. Add `--app-store` to both commands to build and check an app without the Home Screen button.
- **CI verification:** [The iOS workflow](../.github/workflows/ios.yml) builds and verifies both the release `aarch64-apple-ios` `.ipa` and a simulator `.app` on macOS, boots an iPhone Simulator with `xcrun simctl`, installs and launches Nightjar, confirms it stays running cleanly and that iOS can load its widget, and captures a launch screenshot. Live ProMotion 120 Hz EDR, MetalFX spatial upscaling, CoreHaptics Taptic Engine feedback and physical Bluetooth/telescopic controllers require a physical iPhone or iPad to verify.

## Troubleshooting

- **Share a problem report:** open **Settings → App → Report a problem** (or **Open logs folder**); Nightjar opens the iOS share sheet (`UIActivityViewController`) with the redacted log/report, and exposes its Documents folder in the iOS **Files** app (`UIFileSharingEnabled`).
- **No PCs appear:** check **Settings → Privacy & Security → Local Network → Nightjar** on your iPhone or iPad, or add your PC by IP address under **Add PC**.
- **Audio stops after a call or switching Bluetooth headphones:** Nightjar listens to `AVAudioSession` interruption and route-change notifications and reopens its audio stream automatically.
- **Screen returns from background mid-stream:** Nightjar suspends Metal rendering, input, haptics and CoreMotion immediately when iOS enters the background and resumes cleanly when you switch back.
