# Nightjar on Apple TV

[Nightjar docs](index.md) › [Get started](index.md#get-started) · [Building](building.md) · [Code map](code-map.md) · [iOS and iPadOS](ios.md)

Nightjar runs on Apple TV 4K with tvOS 17 or later. It uses the iPhone app’s VideoToolbox decoder, Metal renderer and audio session, with the TV layout shared with webOS. To install it, download `nightjar-tvos-<version>-arm64.ipa` from the [latest release](https://github.com/RamazanKara/nightjar/releases/latest) and [sign both the app and its Top Shelf extension](#sign-the-app-and-extension) with a compatible tool. Pair the Apple TV with the computer over your network first. With a free Apple ID the signature lasts 7 days, then you have to sign the app again. Releases up to 8.0.1 have no Apple TV package. It follows a new release by some hours.

## Controls

- Use the Siri Remote’s clickpad to move focus. Press **Select** to open a game or text field. Hold **Select** on a game to see its options.
- Press **Back** (Menu) to go back. Far down **Games** or **All games**, it first goes to the top of the page. On the first page the remote goes to the Home Screen and Nightjar stays open in the background. Back on a game controller or Escape on a keyboard asks before closing Nightjar. During a stream, press **Play/Pause** to open the Control Center.
- Connect an Xbox, DualSense, DualShock 4 or MFi controller with an extended gamepad profile to play. Nightjar keeps the remote out of the PC’s controller list. Button hints follow the remote, game controller or keyboard you used last.

When a text field on the PC gets the focus, also one in a web page, the Apple TV keyboard opens, and a nearby iPhone offers its own. It stays closed while the Siri Remote is the mouse or you play with a controller. **Done** sends Enter. **Back** only closes the keyboard.

The keyboard covers the PC’s text field and shows what you type in a field of its own. To also see and delete the text that is already there, turn on **Send text context for suggestions** in the Rubylight console, for all apps or for one. After a click with the remote in a field of one line, you go on typing at the end of the text, wherever you clicked. It is off by default and never sends passwords. A password field therefore opens empty, also when it has a password already: what you type is added to that, and **Delete** while you see nothing clears all of it. A line over the keyboard says so, and tells you once it is done.

Under **Settings › Mouse & keyboard**, turn off **Auto-open keyboard for text fields** to open the keyboard manually. With a paired keyboard, **Right Option as Windows key** sends that key to the PC.

### What the Siri Remote does in a stream

**Settings › Controller › Remote use** decides what the remote does in every new stream. **TV remote mode** also works with the Apple TV Remote in an iPhone’s Control Center, **Mouse** only with a physical Siri Remote (1st or 2nd generation). A PC’s and a game’s own settings have the row too, so one app can differ from the others. The row is there with or without a controller, also with controllers off.

- **Default**: the remote controls only Nightjar. **Play/Pause** opens the Control Center.
- **Mouse**: the clickpad moves the PC’s mouse. A slow finger moves it less far than a quick one, to aim at small things.
- **TV remote mode**: the remote’s buttons go to the app on the PC as keys, for apps laid out for a TV.

### TV remote mode

| Remote | PC |
| --- | --- |
| Clickpad’s edges | Arrow keys |
| Swipes | Shift and an arrow key |
| A finger sliding sideways | F17 (left) and F18 (right), one for each hundredth of the clickpad’s width |
| **Select** | Enter |
| **Select**, held half a second | Opens the Control Center |
| **Back** | Esc |
| **Back**, held | Nothing: tvOS goes to its Home Screen |
| **Play/Pause** | Space |
| **Play/Pause**, held half a second | F5 |
| **Play/Pause**, three times quickly | Two Spaces, then the remote is the mouse |

**Select**, **Back** and **Play/Pause** act as you let go. The arrows repeat on the PC while you hold them. Swipes and slides have keys of their own, so that an app can tell them from a press; an app that knows only plain arrow keys may ignore them. A quick flick is a swipe, also after the thumb rested on the clickpad, and a finger that moves for more than a quarter of a second slides; one movement is never both. A thumb that only rests on the clickpad does neither, however long it rests before it moves.

The PC’s resting mouse pointer is not drawn in this mode until a mouse or a controller moves it. While tvOS’s keyboard is open, the remote types on it. While a game’s launch screen covers the PC, **Back** cancels, **Select** shows the PC’s screen once there is one, and **Play/Pause** opens the Control Center.

### Siri Remote as a mouse

To use it for one stream only, press **Play/Pause** (hold **Select** in TV remote mode), choose **More**, and turn **Remote as mouse** on or off under **Controller**. In TV remote mode, press **Play/Pause** three times quickly to switch to the mouse, and three times again to switch back. Each press has to follow the last within 0.4 seconds, with no other button in between; a long press does not count. While the Apple TV keyboard is open, tvOS takes the button for itself: close it with **Back** first. This does not change the saved setting. An automatic reconnect keeps your choice; a stream you start yourself uses the saved setting.

Use the remote for quick actions like returning to a game from the desktop or dismissing a pop-up. While **Remote as mouse** is on, focusing a text field on the PC does not automatically open the full-screen Apple TV keyboard. You can still open the keyboard manually or type on a paired keyboard. In a stream with TV remote mode, a click into a text field opens it as you let go, and **Done** opens it for the next field the page goes to within three seconds, never again for the same one. A drag opens nothing, nor does a click while you play with a controller. For a click on the field that already has the focus, the PC has to tell where the field and the pointer are; otherwise open the keyboard from the Control Center. The keyboard may start empty then: the text in the field stays on the PC, and what you type goes in at its cursor.

- Slide on the clickpad to move the pointer.
- Press the clickpad to click the left button. Hold it and slide to drag.
- **Back** and **Play/Pause** work as before and stay on Apple TV. In a stream with TV remote mode, the Control Center opens a moment after a short press of **Play/Pause**, as two more presses switch back; a long press does nothing there.

Nightjar adds no controller to the PC for this. Controller mouse mode pauses the remote pointer. With a Bluetooth keyboard connected, you can also press **Control+Option+Shift+Tab** to open the Control Center. There is no right click or scrolling. The switch is offered while a physical Siri Remote is connected.

Settings lists each section separately. Apple TV leaves out Second desktop, touch controls, microphone and clipboard sharing, USB forwarding, file pickers, battery options and mobile data options. When a link needs a browser, Nightjar shows the address so you can open it on another device.

Nightjar looks for a new stable release when it starts, at most every 12 hours, and says so. Download and sign it on your computer as before. Turn this off under Settings › App › **Check for updates automatically**. **Beta releases** below it also offers a beta that has the package for Apple TV.

## HDR

On an HDR TV, turn on **Settings › Video and Audio › Match Content › Match Dynamic Range** on Apple TV, or choose a **4K HDR** format. Nightjar requests HDR10 for HDR streams and calibration and releases the request afterwards. The TV may go black briefly while switching.

If only **Match Frame Rate** is on, Nightjar may report HDR even when the TV stays in SDR. Check the TV’s picture mode before calibrating. PyroWave, 4:4:4 and shader upscaling use SDR on Apple TV.

In HDR calibration, adjust with the clickpad, press **Select** to advance or **Menu** to go back, and hold **Select** to reset the current step. The hints follow the remote or controller you use. On a controller, **A** advances and **X** resets the step.

## 1080p and 1440p at 120 Hz

If your TV takes 1080p or 1440p at 120 Hz from the Apple TV, a stream at 120 fps switches it to that mode. The TV may go black for a moment. When you leave the stream or Nightjar, the mode the TV had before comes back.

- Under **Settings › Video** or **Display & image**, choose the **1080p at 120 fps** or **1440p at 120 fps** preset. They show up when the connected TV has the mode. They set HEVC in SDR, Low latency with V-Sync and automatic bitrate, and turn off 4:4:4, Frame generation and Frame Warp. You see every change before you select **Apply**, and **Undo** takes it back.
- Or choose the resolution and 120 fps yourself, for all PCs, one PC or one game. Streams up to 1080p use the 1080p mode, larger ones up to 1440p the 1440p mode. **Match Frame Rate** does not have to be on. HDR works where the TV has the same mode in HDR10.
- Choose 60 fps if you want the TV to stay in its usual mode.

At 4K the Apple TV stays at 60 Hz. If the TV does not take the mode, the stream goes on in the usual one. The detailed statistics overlay shows the mode in its **HDMI** line.

**If the picture stays black, press Home** on the remote (the TV button). That gives the TV its earlier mode back. Then choose 60 fps for that TV. Siri, the Control Center and the app switcher leave the TV at 120 Hz, because each change of its mode costs a black screen. If you close Nightjar from the app switcher, it puts the earlier mode back when you next open it.

Apple does not document these modes. Nightjar switches to them through a tvOS interface (`CADisplay`) that Apple may change, so a tvOS update can take 120 Hz away. Streams then run as they do on a 60 Hz TV.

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

### Without the undocumented display interface

Apple's App Store refuses apps that use undocumented interfaces. Add `--app-store` to both commands to build and check an app without the 120 Hz switch:

```sh
python3 desktop/package-ios.py --tvos --ipa --app-store
python3 desktop/tests/verify_ios_bundle.py --platform tvos --app-store target/aarch64-apple-tvos/release/Nightjar-*-tvos-arm64.ipa
```

It leaves `desktop-media/src/ios_bridge/tv_mode.m` out, the only file that names the interface. The packager stops if the app still contains any of its names. The presets for 120 fps don't show, and streams use Match Content alone. With plain Cargo, set `NIGHTJAR_APP_STORE=1`.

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
- If the TV stays at 120 Hz after a stream, open Nightjar once: it puts the earlier mode back when it starts.
- If the cards do not appear, move Nightjar to the top row of the Home Screen and focus it. If the static picture stays, check that the extension was kept and signed with its own tvOS profile. The verifier prints the signature, entitlement names and whether a profile is present for both bundles.
