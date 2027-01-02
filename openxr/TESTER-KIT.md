# Nightjar Headset Two-Minute Tester Kit (Quest 3 / 3S & Steam Frame)

1. Install the opt-in arm64 headset APK (`-Popenxr=true`): `adb install -r nightjar-headset-arm64.apk` (on Quest 3/3S you can also use an on-headset sideload tool; on Steam Frame use SteamOS Desktop/Devkit or ADB into Lepton).
2. Open **Nightjar** in the headset's 2D panel (single icon) and confirm your library, looks, and settings work cleanly.
3. Open **Settings -> Help -> Headset XR Probe** and wait ~5 seconds while it checks OpenXR extensions, waits for `READY`, tests `VirtualDisplay` + `Presentation`, and submits flat and curved test layers.
4. Read the on-screen `PASS` or `FALLBACK` summary and tap **Send report** (choose **Share problem report** or **Send to PC**; no computer needed where sharing or a paired PC is available), then tap **Exit to System**.
5. Pair your PC in Nightjar's 2D panel, open any game page (or library menu), and tap **Big screen** to launch the stream on the curved OpenXR screen with the slim 6-button bar (`Size`, `Distance`, `Curve`, `Room`/`Dark`, `Recenter`, `Exit`).
6. Test headset controllers as gamepad (`L-Menu + L-Stick` = D-pad, `L-Menu + L-X` = Back; hold both grips ~0.6 s to toggle Pointer mode) and aim either controller at the slim bar; hand tracking is intentionally omitted in this build.
7. Check sharpness, dark/light colors, `Recenter` after turning in your chair, taking the headset off for ~20 s and putting it back on, opening the system menu while holding a button (no stuck input), pairing a Bluetooth/USB gamepad, stream audio, and clicking `Exit` back to the 2D panel.
8. Back in the 2D panel, open **Settings -> Help -> Send problem report** to send the automatic zero-personal-data headset diagnostics (`runtime`, `extensions`, `refresh_hz`, `path`, `frames_late`).
9. If your headset cannot share directly and has no paired PC, pull the saved probe file from a computer: `adb pull /sdcard/Android/data/com.butterpollo.client/files/nightjar-xr-probe-report.txt .`.
10. Share the report with your headset model, OS version, and which of the checks above passed or failed.
