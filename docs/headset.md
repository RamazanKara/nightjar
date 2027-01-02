# Nightjar for Meta Quest and Steam Frame (Headset alpha)

[Back to documentation](index.md) · [Quick start](quick-start.md) · [Troubleshooting](TROUBLESHOOTING.md)

**Alpha: made with emulators, your report helps.**

Nightjar Headset alpha (`nightjar-headset-alpha.apk`) is an arm64 Android APK with its own package ID (`com.butterpollo.client.headset`). It installs alongside ordinary Nightjar without replacing it, and only updates to newer headset alpha beta builds.

## Install

Download `nightjar-headset-alpha-<version>.apk` (or the fixed link `nightjar-headset-alpha.apk`) from a `headset-alpha-*` Nightjar pre-release.

- **Meta Quest 3 / 3S:** Sideload over USB (`adb install -r nightjar-headset-alpha.apk`) or with an on-headset sideload tool.
- **Valve Steam Frame:** Install into Lepton via SteamOS Desktop or ADB (`adb install -r nightjar-headset-alpha.apk`).

## What works today

- **Normal Nightjar in a 2D panel** to add and pair your PC, browse your library and adjust settings.
- **Big screen** from any game page or game menu: opens your PC stream on a curved or flat virtual screen with stream sound and a slim bar underneath (**Size**, **Distance**, **Curve**, **Room / Dark**, **Recenter**, **Exit**).
- **Headset controllers as an Xbox gamepad** (`L-Menu + L-Stick` = D-pad, `L-Menu + L-X` = Back; hold `L-Menu + L-Grip` for ~0.5 s to toggle Pointer mode). Aim either controller at the slim bar and pull the trigger to adjust the screen or leave.
- **Paired Bluetooth or USB gamepads** take over the game automatically while headset controllers can still aim at the slim bar.

## Not included yet

- Native VR games (this streams your PC games onto a virtual cinema screen).
- Hand tracking (use the headset controllers or a paired gamepad).

## Send a report

After opening **Big screen** or running **Headset XR Probe**, problem reports include the headset section automatically (OpenXR runtime, enabled extensions, refresh rate, chosen video path and late frames — no names, IP addresses or accounts).

1. Tap **Send problem report** on the first screen, or open **Settings → App → Help → Share problem report** (or **Settings → App → Report a problem**) and choose **Share problem report** or **Send to PC**.
2. To run the 5-second OpenXR check by itself, open **Settings → App → Help → Headset XR Probe** and tap **Send report**.
3. If your headset has neither a sharing app nor a paired PC, pull the probe report over ADB:
   `adb pull /sdcard/Android/data/com.butterpollo.client.headset/files/nightjar-xr-probe-report.txt .`
