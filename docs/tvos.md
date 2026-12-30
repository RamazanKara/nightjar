# Nightjar on Apple TV

[Nightjar docs](index.md) › [Get started](index.md#get-started) · [Building](building.md) · [Code map](code-map.md) · [iOS and iPadOS](ios.md)

Nightjar runs on Apple TV 4K with tvOS 17 or later. It uses the iPhone app’s VideoToolbox decoder, Metal renderer and audio session, with the TV layout shared with webOS. To install it, download `nightjar-tvos-<version>-arm64.ipa` from the [latest release](https://github.com/RamazanKara/nightjar/releases/latest) and [sign both the app and its Top Shelf extension](#sign-the-app-and-extension) with a compatible tool. Pair the Apple TV with the computer over your network first. With a free Apple ID the signature lasts 7 days, then you have to sign the app again. Releases up to 8.0.1 have no Apple TV package. It follows a new release by some hours.

## Controls

- Use the Siri Remote’s clickpad to move focus. Press **Select** to open a game or text field. Hold **Select** on a game to see its options.
- Press **Back** (Menu) to go back. Far down **Games** or **All games**, it first goes to the top of the page. On the first page the remote goes to the Home Screen and Nightjar stays open in the background. Back on a game controller or Escape on a keyboard asks before closing Nightjar. During a stream, press **Play/Pause** to open the Control Center.
- Connect an Xbox, DualSense, DualShock 4 or MFi controller with an extended gamepad profile to play. Nightjar keeps the remote out of the PC’s controller list. Button hints follow the remote, game controller or keyboard you used last.

Under **Settings › Mouse & keyboard**, turn off **Auto-open keyboard for text fields** to open the keyboard manually. With a paired keyboard, **Right Option as Windows key** sends that key to the PC.

### Siri Remote as a mouse

A physical Siri Remote (1st or 2nd generation) can move the PC’s mouse during a stream. It is off unless you turn it on.

- For every new stream: turn on **Settings › Controller › Remote as mouse**. The row is there with or without a controller, also with controllers off.
- For this stream only: press **Play/Pause**, choose **More**, and turn **Remote as mouse** on or off under **Controller**. This does not change the saved setting. An automatic reconnect keeps your choice; a stream you start yourself uses the saved setting.

Use the remote for quick actions like returning to a game from the desktop or dismissing a pop-up. While **Remote as mouse** is on, focusing a text field on the PC does not automatically open the full-screen Apple TV keyboard. You can still open the keyboard manually or type on a paired keyboard.

- Slide on the clickpad to move the pointer.
- Press the clickpad to click the left button. Hold it and slide to drag.
- **Back** and **Play/Pause** work as before and stay on Apple TV.

Nightjar adds no controller to the PC for this. Controller mouse mode pauses the remote pointer. With a Bluetooth keyboard connected, you can also press **Control+Option+Shift+Tab** to open the Control Center. There is no right click or scrolling. The switch is not offered for the Apple TV Remote in an iPhone’s Control Center or for other TV remotes.

Settings lists each section separately. Apple TV leaves out Work, touch controls, microphone and clipboard sharing, USB forwarding, file pickers, battery options and mobile data options. When a link needs a browser, Nightjar shows the address so you can open it on another device.

Nightjar looks for a new stable release when it starts, at most every 12 hours, and says so. Download and sign it on your computer as before. Turn this off under Settings › App › **Check for updates automatically**.

## HDR

On an HDR TV, turn on **Settings › Video and Audio › Match Content › Match Dynamic Range** on Apple TV, or choose a **4K HDR** format. Nightjar requests HDR10 for HDR streams and calibration and releases the request afterwards. The TV may go black briefly while switching.

If only **Match Frame Rate** is on, Nightjar may report HDR even when the TV stays in SDR. Check the TV’s picture mode before calibrating. PyroWave, 4:4:4 and shader upscaling use SDR on Apple TV.

In HDR calibration, adjust with the clickpad, press **Select** to advance or **Menu** to go back, and hold **Select** to reset the current step. The hints follow the remote or controller you use. On a controller, **A** advances and **X** resets the step.

## Where settings are kept

tvOS can clear `Library/Caches/Nightjar` when storage runs low. Nightjar keeps copies of the pairing identity, paired PC list and PIN lock in the Keychain and backs up small preference files in the app’s defaults. At startup it restores missing files, and removing the PIN deletes its Keychain copy too. **Anyone using Nightjar on the same Apple TV can use its paired PCs**, including after switching Apple TV profiles.

### Private networks

Turn on **Play over the internet** and open **Streaming → Private networks**.
Nightjar runs Tailscale and ZeroTier inside the app. It pauses idle memberships
in the background and resumes them on return if the setting is still on.
A stream or a pending Tailscale sign-in keeps its session until the OS suspends
or terminates the app. Scan the sign-in code privately on your phone.
Nightjar keeps network memberships and identities in the device Keychain so it
can restore them if tvOS clears the cache. Deleting the app may leave its saved
sign-in in the Apple TV’s Keychain, so remove private networks in the app first
(and before sharing the TV).

Release builds include two frameworks. When re-signing, sign both inside
`Nightjar.app/Frameworks` with the app’s identity before signing the app.
Verify the original release before re-signing. After re-signing, add
`--resigned` to the verifier command to check the new team and inventory.
No VPN extension is required. Omit `RUBYLIGHT_NETWORK_SDKS` to build without
these providers.

## Build the IPA

On macOS, install Xcode, Python 3.10 or later and Rust via rustup. Run these commands from the Nightjar directory (`client/` in Rubylight).

```sh
brew install cmake meson ninja pkg-config
# Use Go 1.27.5 to match the release frameworks.
export RUBYLIGHT_NETWORK_SDKS=1
xcodebuild -downloadPlatform tvOS
export NIGHTJAR_TVOS_TOOLCHAIN=nightly-2026-12-12
rustup toolchain install "$NIGHTJAR_TVOS_TOOLCHAIN" --profile minimal --component rust-src
cd protocol
python3 desktop/package-ios.py --tvos --ipa
python3 desktop/tests/verify_ios_bundle.py --platform tvos --arch arm64 --max-minos 17.0 target/aarch64-apple-tvos/release/Nightjar-*-tvos-arm64.ipa
```

The `aarch64-apple-tvos` target has no prebuilt standard library. The packager uses nightly Rust with `-Zbuild-std` and builds static media libraries for `appletvos` with `desktop-media/ios-deps.sh`. The [iOS workflow](../.github/workflows/ios.yml) and the [release workflow](../.github/workflows/release.yml) build and verify the ad-hoc-signed IPA in their `tvos` jobs. It requires re-signing before installation.

## Top Shelf

Select Nightjar in the top row of the Home Screen to see up to 12 recently played games. Selecting a game opens its page. Press Play in Nightjar to start streaming. Games without a cover use a colored tile. The PC’s desktop and Steam Big Picture are left out.

Everyone who uses the Apple TV can see these titles and images. Sharing is on by default, including on the first upgrade from versions without this setting. To turn it off, go to **Settings › App › Show games outside Nightjar**. Hidden games are excluded. Enabling a PIN lock disables game sharing and saves the lock in the tvOS Keychain.

With no game to show, with sharing off or a PIN lock on, or without access to shared storage, three shortcuts show instead. They name no game or PC:

- **Continue** opens the page of the most recent visible, installed game of a paired PC, or the start page if there is none.
- **Games** opens the library, or the start page if no game is visible.
- **PCs** opens the list of PCs.

![Continue, Games and PCs on the Apple TV Home Screen](assets/shots/tvos-top-shelf.jpg)

### Sign the app and extension

The app and the extension are signed separately and need two tvOS provisioning profiles from the same team, each listing the Apple TV:

| Bundle | Identifier |
| --- | --- |
| `Nightjar.app` | `io.github.ramazankara.nightjar.tvos` |
| `PlugIns/NightjarTopShelf.appex` | `io.github.ramazankara.nightjar.tvos.topshelf` |

An iOS profile does not work for either. If you sign under another identifier, the extension’s must stay the app’s followed by `.topshelf`. After re-signing, rerun the verifier with `--bundle-id <new-app-id>` if the app identifier changed. It checks embedded profiles for tvOS, expiration, team and application identifier. A successful ad-hoc check still requires device provisioning before installation. Both profiles and signatures must include the same App Group, named `group.` followed by the signed app’s bundle identifier.

If you can provision only the app, build with `--tvos --ipa --no-top-shelf`.
Verify the resulting `Nightjar-*-tvos-static-arm64.ipa` with `--platform tvos --no-top-shelf`.
This build keeps the static picture and omits the shortcuts.

With a signing tool, keep the app extension when it asks. By hand, put each profile into its bundle as `embedded.mobileprovision`, then sign the extension first and the app last, each with the entitlements of its own profile. Do not use `codesign --deep` to sign: it gives both the same entitlements. Changing the extension afterwards breaks the app’s signature.

## Troubleshooting

- If no PCs appear, use **Add PC** to enter an address. Nightjar also browses `_nvstream._tcp` over Bonjour.
- If the Home Screen shows Continue, Games and PCs after you played a game, sign the app with a tool that keeps app groups and app extensions.
- If the signing tool asks for an iPhone profile, check that `DTPlatformName` in the IPA’s `Info.plist` is `appletvos`.
- If the Siri Remote stops responding while a Bluetooth keyboard is connected, use **Control+Option+Shift+Tab** on the keyboard to open the Control Center. Disconnect the keyboard to return to the remote.
- If a 4K TV stays at 1080p after waking, reopen Nightjar once the TV is ready.
- If the cards do not appear, move Nightjar to the top row of the Home Screen and focus it. If the static picture stays, check that the extension was kept and signed with its own tvOS profile. The verifier prints the signature, entitlement names and whether a profile is present for both bundles.

## Experimental 120 Hz HDMI build

Nightjar adapts [Moonlight 120Hz](https://github.com/lajoerkk/moonlight-120hz/tree/9397c4cb32b2d4619e8ce38739a5aaed34737852)
to Nightjar's tvOS display bridge. It uses undocumented CADisplay APIs. A tvOS update may change or remove them.

In **Video** or **Display & image**, open the **1080p at 120 fps** or **1440p at 120 fps**
card in **Presets**. Review the changes and select **Apply**. The checkmark identifies the
matching preset in both tabs. **Undo** restores the previous settings.
Check the HDMI row during playback to confirm the actual refresh rate.

Each preset uses a fixed resolution, 120 fps, HEVC 8-bit SDR 4:2:0, automatic bitrate,
Bilinear scaling and low latency. It switches off reduced bitrate, adaptive quality, V-Sync,
VRR, frame generation, Frame Warp and lost-frame smoothing. Game settings inherit the selected values.
You can override individual settings for a game. Preset cards are hidden on game pages.

For manual setup, choose 1920 × 1080 or 2560 × 1440 below the Native percentage choices in Video → Resolution.
Percentage choices use the launch resolution for the session so an HDMI switch cannot apply the scale twice.
Adaptive quality can still change the stream size independently.

Choose 120 fps. Streams up to 1920 × 1080 (including 960 × 540) request 1080p output.
Larger streams up to 2560 × 1440 request 1440p. Start with HEVC, Bilinear upscaling and HDR off.
The negotiated stream mode triggers the request even when Match Frame Rate is off. Only an exact
resolution and dynamic range match at 120 or 119.88 Hz qualifies. HDR10 requires Nightjar's existing
HDR support. If no mode matches, standard display matching applies and the stream can still send 120 fps.
Select 60 fps to disable the experiment.

Check the debug overlay HDMI row for the target and tvOS readback status. Compare the TV's input
information with Nightjar's Screen and shown-frame statistics separately.
Verify that disconnecting and pressing Home return the display to its menu mode. Test resume as well.
The single-profile build omits Top Shelf and the optional private network SDKs. For that variant,
use the build and verification commands above with --no-top-shelf and leave RUBYLIGHT_NETWORK_SDKS unset.
