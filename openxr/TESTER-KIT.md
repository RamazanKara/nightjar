# Nightjar Headset Two-Minute Tester Kit (Quest 3 / 3S & Steam Frame)

1. Install the opt-in probe APK via USB: `adb install -r nightjar-openxr-probe.apk` (on Steam Frame, connect `adb` to Lepton or launch via SteamOS Devkit).
2. Put on the headset and open **Nightjar XR Probe** from Unknown Sources / Library.
3. Wait 5 seconds while it checks OpenXR extensions, creates a test video surface, and draws a flat screen then a curved screen.
4. Read the on-screen PASS/FALLBACK summary and note whether the flat and curved test screens looked sharp and steady.
5. Press the headset menu/back button to exit; the probe restores normal display settings automatically.
6. Pull the report file: `adb pull /sdcard/Android/data/com.butterpollo.client.debug/files/nightjar-xr-probe-report.txt .`
7. Open the report file to verify it contains only Android API level, OpenXR extension booleans, frame counts, and error codes (no names, IPs, accounts, or serials).
8. Share that file plus two short notes: headset model + OS version, and whether colors/sharpness looked right.
9. If anything failed or showed a black screen, note which step failed; the app will return cleanly to your home menu.
10. Uninstall anytime with `adb uninstall com.butterpollo.client.debug`.
