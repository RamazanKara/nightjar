# Steam Deck and Linux handhelds

[Nightjar docs](index.md) › [Controllers](index.md#controllers) · [Everything Nightjar does](features.md) · [Android and desktop](CLIENT-PARITY.md)

Nightjar for Linux runs on the Steam Deck and other Linux handhelds as a Flatpak. Added to Steam, it runs under gamescope in Game Mode, works with a controller alone, and shows HDR where gamescope offers it.

## Install

### Automatic updates via Nightjar's Flatpak repository (recommended)

Each stable Nightjar release publishes a Flatpak OSTree repository on GitHub Pages (`x86_64` and `aarch64`), so **Discover** and `flatpak update` automatically notify and update Nightjar without re-downloading `.flatpak` bundles by hand.

1. Switch to Desktop Mode (Steam button → Power → Switch to Desktop).
2. Open Konsole and add Nightjar's Flatpak repository once, then install Nightjar:

   ```sh
   flatpak remote-add --user --if-not-exists --no-gpg-verify nightjar https://ramazankara.github.io/nightjar/flatpak/repo/
   flatpak install --user nightjar io.github.ramazankara.nightjar
   ```

   If the repository is GPG-signed with a release key, you can also open or pass the `.flatpakref` directly:

   ```sh
   flatpak install --user --from https://ramazankara.github.io/nightjar/flatpak/nightjar.flatpakref
   ```

   Flatpak fetches the freedesktop runtime from Flathub the first time.
3. On SteamOS x86-64, Nightjar's Flatpak automatically probes and prefers the host Gamescope WSI Vulkan layer (`libVkLayer_FROG_gamescope_wsi_x86_64.so`) for HDR and VRR in Game Mode. Installing the Flathub Gamescope Vulkan layer extension provides an automatic fallback on systems without a compatible host layer:

   ```sh
   flatpak install --user flathub org.freedesktop.Platform.VulkanLayer.gamescope//25.08
   ```

Future releases update automatically through **Discover** or `flatpak update --user`.

### Manual `.flatpak` bundle install (offline fallback)

Every Nightjar release also carries `nightjar-desktop-X-x86_64.flatpak` (X is the version), and `nightjar-desktop-X-aarch64.flatpak` for ARM handhelds, on the [releases page](https://github.com/RamazanKara/nightjar/releases), listed in its `SHA256SUMS` file.

1. Download the `.flatpak` file, open Konsole in the download folder and run:

   ```sh
   flatpak install --user nightjar-desktop-X-x86_64.flatpak
   ```

2. To update a manual bundle install, install the next release's `.flatpak` over the old one with `--reinstall` (without it Flatpak stops at "already installed"):

   ```sh
   flatpak install --user --reinstall nightjar-desktop-X-x86_64.flatpak
   ```

Settings and paired PCs stay across updates. They live in `~/.var/app/io.github.ramazankara.nightjar/config/nightjar`.

### Upgrading from 7.2.0 or earlier (`master` to `stable` branch)

Nightjar switched its Flatpak branch from `master` to `stable` after 7.2.0. If you installed a 7.2.0 or earlier `.flatpak` bundle and then installed a newer release (from the Flatpak repository or a newer `.flatpak`), Flatpak can keep both branches installed side by side and launch the older `master` branch by default. Remove the old `master` branch once:

```sh
flatpak uninstall --user io.github.ramazankara.nightjar//master
```

Your settings and paired PCs are shared and stay untouched. To launch the newer `stable` branch explicitly before removing the old one, run:

```sh
flatpak run --branch=stable io.github.ramazankara.nightjar
```

Nightjar's self-hosted Flatpak repository provides Discover updates today; Flathub itself builds every app from source on its own servers and remains a future distribution step.

## Add a Non-Steam Game

1. In Desktop Mode, open Steam and choose **Games → Add a Non-Steam Game to My Library**.
2. Tick **Nightjar** in the list and choose **Add Selected Programs**.
3. Switch back to Game Mode (the **Return to Gaming Mode** icon on the desktop). Nightjar is in the library under **Non-Steam**.

Optionally give it artwork in the game's **Properties**. A PC or game can also start directly: put `--host <PC> --app <game>` after `io.github.ramazankara.nightjar` in the **Launch Options**.

## MoonDeck

[MoonDeck](https://github.com/FrogTheFrog/moondeck) is a Decky Loader plugin that starts your PC's Steam games from the Deck. It starts Moonlight unless you tell it otherwise. With a Rubylight PC, set it up with [Rubylight's MoonDeck guide](https://github.com/RamazanKara/Rubylight/blob/main/docs/configuration.md#moondeck).

Nightjar understands the command line MoonDeck uses ([details](FRONTENDS.md#windows-and-linux)). To have MoonDeck start Nightjar instead:

1. Pair the PC in Nightjar, saved under the same name as in MoonDeck.
2. In MoonDeck's Moonlight settings, turn on **Use custom Moonlight executable** and choose `/home/deck/.local/share/flatpak/exports/bin/io.github.ramazankara.nightjar`. That is where the install above puts it.

We have not tried the two together on a Steam Deck. MoonDeck closes a stream by looking for Moonlight, so it may not close Nightjar; disconnect from the Control Center (**Start+Back**) then.

## Game Mode controls

Nightjar opens fullscreen without a window border. The controller drives everything:

| Where | Button | Does |
| --- | --- | --- |
| Launcher | D-pad or left stick | Moves the focus; the first press focuses the page's first item |
| Launcher | A / B | Selects / goes back or closes |
| Launcher | L1 / R1 | Switches tabs |
| Stream | **Start+Back** | Opens the Control Center |
| Control Center | LT / RT | Steps through its modules |
| Control Center | B | Returns to the stream |

In Game Mode, when gamescope's frame queue holds a V-Sync stream back after a game changes its frame rate, Nightjar notices within a few seconds and shows the newest frame at each refresh instead, still without tearing, and says so. This applies to Low latency, Ultra low latency and Balanced; Balanced at the screen's own frame rate shows the newest frame that way from the start. A gamescope frame limit keeps its own pacing.

Steam keeps the Steam button in Game Mode, so the Hold Guide shortcut does not reach Nightjar there; Start+Back opens the Control Center instead, and the first seconds of each stream say so. The trackpads move the pointer, and the pointer hides again as soon as the controller is used. The Quick Access menu (…) still opens Steam's own overlay.

While that menu, the Steam menu or Steam's on-screen keyboard is open, the controller belongs to Steam. Nightjar and the streamed game ignore it and let go of any button that was held. Sound, picture and typing carry on. Turn on **Background controller input** if the game should keep getting the controller.

In Game Mode, Nightjar's Flatpak exposes Steam Input's read-only `virtualgamepadinfo.txt` so SDL sees the real Steam Deck or Steam Input controller identity instead of falling back to a generic virtual gamepad. Nightjar keeps the Steam Deck's built-in controls in Xbox layout when streaming to a host without `usbip-win2`. When streaming to Rubylight with `usbip-win2` installed (or when pinned to PlayStation or Nintendo in Controller Studio), Nightjar automatically reads the physical Deck's raw gyroscope, accelerometer, dual trackpads, and back grips (L4/R4/L5/R5) directly from `/dev/hidraw*` alongside Steam Virtual Gamepad whenever **Motion controls** is enabled — no launch-option workaround or disabling Steam Input is required (leave the trackpads unassigned in the Deck's Steam Input layout if Steam on the PC should handle them). Note that Steam Input powers off the Deck's IMU while Nightjar's Steam Input layout has **Gyro Behavior** set to **None**; Nightjar keeps `/dev/hidraw*` read-only so it does not race Steam Input, so if gyro stops registering while Steam is running, enable a Gyro Behavior (for example **Joystick Camera**) in Nightjar's Steam Input layout and bind its activation button to an unused grip button (such as L5) so Steam keeps the IMU active without injecting duplicate stick input. To bypass Steam Virtual Gamepad completely and read the physical controller directly through SDL instead, prepend `SDL_GAMECONTROLLER_ALLOW_STEAM_VIRTUAL_GAMEPAD=0 SDL_GAMECONTROLLER_IGNORE_DEVICES="" %command%` before the existing `run ...` arguments in Steam's **Launch Options** (or pass `--env=SDL_GAMECONTROLLER_ALLOW_STEAM_VIRTUAL_GAMEPAD=0 --env=SDL_GAMECONTROLLER_IGNORE_DEVICES=` after `run`).

A back grip reaches the PC once. If Steam's layout for Nightjar on the Deck gives L4, R4, L5 or R5 a controller button, the PC gets that button and not the grip as well. Only a button that Steam presses more than a tenth of a second later, as for a long press, comes on top of the grip. A grip without a button there reaches the PC as a grip, for Steam or Rubylight to assign. Nightjar learns which it is from the first press in each stream, which can arrive 40 ms later for a grip without a button. If you change the layout during a stream, the first two presses can still give both. A grip that types a key or clicks the mouse in Steam's layout also reaches the PC as a grip, so leave that grip unassigned on the PC.

To use the layout you made for a game in Steam while you stream that game, turn on **Settings → Controller → More settings → Use the game's Steam controller layout** ([how it works](controls.md#your-steam-layout-for-each-game)). While Steam's menu or the Quick Access menu is open, Steam uses its own layout as always.

To aim with the Deck's gyro only while you hold a button, choose it under **Settings → Controller → Gyro button** ([controls](controls.md#aim-with-the-gyro-while-you-hold-a-button)).

## Variable refresh rate (VRR)

- **Host Gamescope WSI preference.** On SteamOS x86-64, Nightjar's Flatpak wrapper tests whether the host's Gamescope WSI Vulkan layer loads cleanly (including SteamOS 3.10+ C++ runtime compatibility) and prefers it automatically for HDR + VRR presentation, falling back safely to the Flathub extension if unavailable.
- **Steam Performance Overlay advisory.** Under SteamOS Gamescope, leaving Steam's Performance Overlay turned completely **Off** (level 0) can stall Gamescope VRR frame pacing on some displays. When Nightjar detects VRR enabled with Steam's overlay turned off, it shows a non-blocking hint during stream launch and in **Stream Doctor** recommending Performance Overlay level 1 or higher — it never blocks launching or changes your VRR setting.
- **BenQ GR10 dock VRR recovery (opt-in).** When a Steam Deck docked to a BenQ GR10 dock wakes up with HDMI VRR stuck off on an external VRR-capable display, enabling **BenQ GR10 dock VRR recovery** under **Settings → Advanced** runs an automatic pre-stream DisplayPort/USB-C handshake reset before connecting. The setting is off by default and has no effect when disabled or on other docks.

## Decky Loader plugin

The [Decky Loader](https://decky.xyz/) plugin puts Nightjar into the Quick Access menu: your PCs with wake, their games with covers, the stream settings, and live numbers with **Disconnect** and **Quit game** while you stream. Press X on a game to give it its own entry with artwork in your Steam library. The plugin also installs and updates Nightjar.

To install it, open Decky's settings in the Quick Access menu, turn on **Developer mode** under **General**, then under **Developer** enter this address at **Install Plugin from URL** when the [latest release](https://github.com/RamazanKara/nightjar/releases/latest) includes `nightjar-decky.zip` (8.0.1 and earlier don't). Decky shows no error if the file is missing:

```
https://github.com/RamazanKara/nightjar/releases/latest/download/nightjar-decky.zip
```

Decky doesn't update a plugin installed this way by itself. Install the same address again to update. The [plugin's README](../decky/README.md) says what it may do on your device and how to build it.

## HDR

With HDR turned on in the Steam Deck OLED's display settings (or gamescope started with `--hdr-enabled` on another handheld), Nightjar presents HDR through gamescope: an HDR stream as HDR10 (PQ) where gamescope offers it, else scRGB. The log names the renderer and the choice (`nightjar: renderer "gpu": swapchain offers ...`). Without HDR output, an HDR stream plays in SDR and its first seconds say so.

## What the Flatpak can't do

- **Kernel `usbip-host` binding for USB devices.** Most USB devices — including webcams, audio devices and composite controllers with isochronous interfaces — are forwarded from the Flatpak through Nightjar's userspace `libusb` path. Binding devices through Linux's kernel `usbip-host` tools (`pkexec` and Nightjar's root helper) is unavailable inside the sandbox; use the `.deb`, `.rpm` or AppImage with your distribution's `usbip` package if you prefer kernel `usbip-host`.

The Flatpak has the network, the GPU, controllers and audio, so discovery, Wake-on-LAN, controllers, the microphone and hardware decoding work as in the other Linux packages. The Steam Deck's AMD graphics decode with the runtime's own drivers; on Intel graphics, VA-API in a Flatpak needs `flatpak install --user flathub org.freedesktop.Platform.VAAPI.Intel//25.08`.

## Not yet run on a Steam Deck

Nightjar's Game Mode runs were made under gamescope with a virtual controller, not on a Steam Deck. Still to check on a real Deck:

- Touching the screen. Nightjar ignores the pointer that SDL makes from touch, but gamescope may pass the Deck's touchscreen on as an ordinary mouse, which Nightjar would then follow.
- The trackpads and HDR on the Steam Deck OLED's own display.
- The controller staying with Steam while its menus or keyboard are open. That was checked with a stand-in for Steam's overlay.
