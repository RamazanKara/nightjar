# Nightjar Headset Two-Minute Tester Kit (Quest 3 / 3S & Steam Frame)

1. Install the opt-in probe APK via USB: `adb install -r nightjar-openxr-probe.apk` (on Steam Frame, connect `adb` to Lepton or launch via SteamOS Devkit).
2. First open normal **Nightjar** in the headset's 2D panel: verify browsing your library, choosing a look, and clicking with the controller/hand pointer work cleanly.
3. Next open **Nightjar XR Probe** from Unknown Sources / Library and wait 5 seconds while it probes OpenXR extensions, `VirtualDisplay`+`Presentation`, and flat/curved screen layers.
4. Read the on-screen PASS/FALLBACK summary and note whether the flat and curved test screens looked sharp, steady, and correctly colored (not washed out or crushed).
5. Press **Exit to System** (or headset Back/Menu) and verify you return cleanly to the headset home/2D panel with normal refresh rate restored.
6. Pull the zero-personal-data report file: `adb pull /sdcard/Android/data/com.butterpollo.client.debug/files/nightjar-xr-probe-report.txt .`
7. Open the report file to confirm it has only Android API level, OpenXR runtime name, extension booleans, `virtual_display_presentation`, frame counts, and error codes (no names, IPs, accounts, or serials).
8. Share that file plus four short answers: (a) headset model & OS version; (b) did normal 2D Nightjar work cleanly before launching the probe; (c) did 2D-panel -> VR transition and Exit return cleanly; (d) how did colors, sharpness, controller buttons, and sound direction feel?
9. If anything failed or showed a black screen, note which step failed; the app always exits cleanly back to the system.
10. Uninstall anytime with `adb uninstall com.butterpollo.client.debug`.
