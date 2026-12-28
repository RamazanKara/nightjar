# Launcher integrations

[Nightjar docs](index.md) › [Everyday use](index.md#everyday-use)

Nightjar can stream a game opened from Beacon, ES-DE, Daijisho, Pegasus or another Android launcher. Exported `.art` entries identify the paired PC and app; the launcher opens the entry with Nightjar. No PC-side export script or manually copied game IDs are needed. On Windows and Linux, launchers start Nightjar from the [command line](#windows-and-linux), and can read your PCs, games and settings [as JSON](json-interface.md).

## Export and update games

1. Pair the PC in Nightjar and open its library once to cache the current app list.
2. Open **PC settings → Add games to a launcher** and choose your launcher.
3. Pick a ROMs folder. Nightjar creates a `butterpollo` subfolder containing one `.art` entry per visible game. Use that subfolder as the launcher's game folder.
4. For ES-DE, optionally select its configuration folder as well. Other launchers go straight to export.
5. Follow the setup instructions shown when export finishes. **Copy launch command** copies a command for the installed Nightjar package, including root or debug builds.

Nightjar remembers each successful export's folders separately for each PC and launcher, and from then on keeps that export in sync by itself: whenever it sees the PC's games change (fetched while the PC's library is open) or a game is hidden or shown, it writes the export again a few seconds later in the background. Unchanged lists write nothing. The PC's settings show **Kept in sync** with the launchers; the launcher's menu offers **Update games** to export at once, **Pick folder** to change the destination, **Setup instructions** to reopen the guide and command, and **Stop syncing** to forget the destination (the exported files stay). If folder access expires or the SD card is absent, syncing stops with a notice, the PC's settings say so, and the launcher's menu offers the folder picker again.

**Only favourites in launchers**, below it in the PC's settings, exports just the games you marked as favourites. Turning it on or off, or changing a favourite, updates every launcher's folder by itself.

On Android 11+, select the actual ROMs/ES-DE directories rather than a restricted storage root. The folder provider must permit creating and updating files. Devices without a system folder picker cannot export locally; Android home-screen shortcuts remain available when the home launcher supports them.

## Beacon

1. Export with **Beacon** selected in Nightjar.
2. In Beacon, add a **Custom** platform. Choose **Nightjar** as **Player app** and the exported `butterpollo` subfolder as **ROMs folder**. Include `.art` in the scanned extensions.
3. Under **Advanced**, select **Default** file handling, enable **Use custom launch**, and paste Nightjar's copied command:

```text
am start -n com.butterpollo.client/com.limelight.ShortcutTrampoline -a android.intent.action.VIEW --grant-read-uri-permission -d {file_uri}
```

4. Save and scan the platform. Selecting a game opens Nightjar and starts that game on its paired PC.

Keep Beacon's `{file_uri}` placeholder exactly as written; its underscore differs from Daijisho/Pegasus. The URI and read grant let Nightjar open the entry without broad storage permissions. Use the **Custom** platform and command rather than Beacon's built-in Moonlight player: these are self-contained `.art` entries, not numeric `.moonlight` files or a `Moonlight.uuid` setup. Existing `.moonlight` exports need to be re-exported through Nightjar.

The custom-command placeholders are also documented by [Bannerlator's Beacon integration](https://github.com/moukrea/Bannerlator-AutoSetup/blob/main/marcescence-frontends.md). Launcher field labels may vary with its language/version.

## ES-DE

1. Pair the PC in Nightjar and open its library once to refresh the cached app list.
2. Long-press the PC, choose **PC settings…**, then **Add games to a launcher → ES-DE**.
3. Select the ROMs folder used by ES-DE. The exporter creates a `butterpollo` subfolder containing a game entry for each visible app.
4. Select the ES-DE folder to merge the custom system and copy cached covers. Skip this step when exporting only game files for another frontend.
5. Restart ES-DE and open its **Nightjar** system.

Entries are matched by PC and app identity and updated in place even if a game was renamed; the existing filename and matching cover filename stay stable. Same-name games from different PCs are disambiguated. This behavior also applies to exports for the other launchers.

An unsuccessful new entry or cover write is removed when the document provider permits it, so a retry does not leave a broken duplicate or empty cover. Existing custom covers and files belonging to other PCs are preserved. Every export (by hand or in sync) removes the entries it wrote for this PC's games that were removed or hidden, and the covers Nightjar wrote for them. Entries it writes carry `[nightjar_export] 1`; an unmarked entry counts as the export's only when it is exactly what an earlier export wrote for one game. Entries you wrote (only a PC, a game by name, or edited), other files, other PCs' entries, and covers Nightjar did not write or that changed since (by you or a scraper) are never touched. Covers Nightjar wrote are replaced when the PC's art changes, and covers the library never loaded are fetched from the PC. Exports never empty the folder when no game list is cached. If storage permission or a provider failure prevents cleanup, remove the incomplete file before retrying.

The system folder and emulator name stay `butterpollo` and `BUTTERPOLLO` from the app's earlier name, so existing ROM and media folders keep working; ES-DE shows the system as **Nightjar**. The exporter uses these literal paths and identifiers:

| Relative to selected folder | Contents |
| --- | --- |
| ROMs: `butterpollo/*.art` | Game entries; hidden apps are omitted. |
| ES-DE: `custom_systems/es_systems.xml` | Merged Nightjar system definition; other systems are retained. |
| ES-DE: `custom_systems/es_find_rules.xml` | Android component lookup. |
| ES-DE: `downloaded_media/butterpollo/covers/` | Available cached game covers. |

The generated system uses `%ROMPATH%/butterpollo`, extensions `.art .ART`, the `pc` platform and `windows` theme. Its command is:

```text
%EMULATOR_BUTTERPOLLO% %ACTIVITY_CLEAR_TASK% %ACTIVITY_CLEAR_TOP% %ACTION%=android.intent.action.VIEW %DATA%=%ROMPROVIDER%
```

The Android component is `com.butterpollo.client/com.limelight.ShortcutTrampoline`.

## Daijisho

Create a platform for `.art` files and point it at the exported ROMs subfolder. Configure its Android player with the following intent arguments:

```text
-n com.butterpollo.client/com.limelight.ShortcutTrampoline -a android.intent.action.VIEW --grant-read-uri-permission -d {file.uri}
```

The frontend must provide a readable file/content URI and grant read access to it.

## Pegasus

Use the exported entries with an Android launch command:

```text
launch: am start -n com.butterpollo.client/com.limelight.ShortcutTrampoline -a android.intent.action.VIEW --grant-read-uri-permission -d {file.uri}
```

`{file.uri}` is supplied by the frontend, not entered as a literal address.

## Open at boot

A launcher or a device that starts an app at boot needs no entry for one game: set "Startup screen" to your last game or to a game chosen from its menu, and starting Nightjar counts down into it. On Windows and Linux, "Launch at sign-in" starts it too. Shortcuts, links and the intents below never trigger this. [Settings](settings.md)

## Entry format and direct intents

A game entry is plain UTF-8 text. This example uses synthetic identifiers:

```text
# Nightjar game entry
[host_uuid] 11111111-1111-1111-1111-111111111111
[host_name] Gaming PC
[app_uuid] 22222222-2222-2222-2222-222222222222
[app_name] Example game
[app_id] 1234567
[nightjar_export] 1
```

`[nightjar_export] 1` marks an entry Nightjar's export wrote and may update or remove; leave it out of entries you write yourself.

The host UUID is preferred over its name. The app UUID is preferred over a numeric ID, then an app name; name lookup uses the known app list. Entries without app fields open the PC library.

A launcher can also target the same component with these string extras instead of a file:

| Extra | Meaning |
| --- | --- |
| `UUID` | Paired host UUID. |
| `Name` | Host name if UUID is absent. When several paired PCs share it, Nightjar asks which one. |
| `AppUuid` | Preferred app UUID. |
| `AppId` | Numeric application ID. |
| `AppName` | App name to resolve from the known library. |

The parser is [FrontendEntry.java](../app/src/main/java/com/limelight/utils/FrontendEntry.java), export paths/commands are in [FrontendExporter.java](../app/src/main/java/com/limelight/utils/FrontendExporter.java), and intent handling is in [ShortcutTrampoline.java](../app/src/main/java/com/limelight/ShortcutTrampoline.java) and the [manifest](../app/src/main/AndroidManifest.xml).

## Links to a game

**Copy link** on a game's page and in its menu copies a link that opens that page. Open it from a note, an NFC tag, a Stream Deck or a home automation; one press on **Play** then starts the game, waking the PC if needed. The link works on every device that has the PC paired.

- **iPhone and iPad:** for an icon on the Home Screen, open Apple's Shortcuts app, add the action **Open URLs**, paste the link, and choose **Add to Home Screen**.
- **A link never starts anything.** Any web page or message can hold one, so it only shows the game, with **Play** in focus. The page shows what is saved on the device and asks the PC for nothing until you use it, and it takes no press in its first second, so a tap meant for the web page can't land on **Play**. A link can't pair, wake a PC, change a setting or run a command either. To start a game with one click, use a [shortcut](#windows-and-linux), or **Create shortcut** on Android.
- A link opened during a stream, a start or a file transfer, or while Nightjar asks something, waits for its end.
- A PC that is not on the device, one that is not paired, a game Nightjar has not seen on that PC and a link of a newer Nightjar each say so.

```
rubylight://play?v=1&pc=<PC's unique id>&app=<app UUID or number>&name=<name>
```

Portable Windows copies and Linux archives do not register `rubylight:` links ([details](pairing.md#open-a-pairing-link)). `nightjar "<link>"` works there too. On an Android TV, an Apple TV and an LG TV, **Copy link** is not offered.

## Windows and Linux

To start a game from the desktop, open its page in Nightjar and choose **Create shortcut**. On Windows the shortcut goes on the desktop, on Linux in the app menu; from there Steam can add it to its library. It wakes the PC first if needed. On Linux the Flatpak asks before it adds the entry, and Steam's Game Mode has no place for one, so create it in Desktop Mode. Delete the shortcut like any other.

Frontends such as ES-DE, Pegasus and Playnite start a game with:

```text
nightjar --host <PC name or UUID> [--app <app name or UUID>] [--quit-on-exit]
```

- The PC must be saved and paired in Nightjar. Names match the PC's own name or the name you gave it, ignoring case.
- With `--app`, a PC that is asleep is woken first, when Nightjar knows its MAC address and **Wake-on-LAN** is on. Nightjar then waits up to 90 seconds for it, longer through a wake relay.
- Without `--app`, the PC's app list opens. A running app is resumed; a different running app is an error unless the PC asks its user itself.
- `--quit-on-exit` closes Nightjar when the stream ends. `--keep-open`, which Nightjar's own shortcuts use, starts the game as **Play** in the window does: it asks before it closes another game, and says there why a start failed.
- Exit codes: 0 when you cancel the start, 1 when the PC or app is unknown, ambiguous or unreachable or the stream cannot start (the reason goes to stderr and the log), and 64 for a wrong command line.

Tools written for moonlight-qt, such as MoonDeck, can use its form instead:

```text
nightjar [options] stream <PC name or UUID> <app name or UUID>
```

It starts the app and closes Nightjar when the stream ends. moonlight-qt's stream options work in both forms and change only the streams of that run, never the saved settings:

- `--resolution <width>x<height>` (or `--720`, `--1080`, `--1440`, `--4K`), `--fps <n>` and `--bitrate <Kbps>`. A resolution or frame rate without a bitrate gets the automatic bitrate for it.
- `--video-codec auto|H.264|HEVC|AV1`, `--video-decoder auto|software|hardware`, `--audio-config stereo|5.1-surround|7.1-surround`, `--display-mode fullscreen|windowed|borderless` and `--capture-system-keys never|fullscreen|always`.
- On/off options, each with a `--no-` form: `--hdr`, `--vsync`, `--frame-pacing` (Smoothest video; `--no-frame-pacing` is Low latency, or Ultra low latency where that was chosen), `--performance-overlay`, `--quit-after` (leaving the stream quits the game on the PC), `--yuv444` (Sharper colored text), `--audio-on-host`, `--absolute-mouse`, `--game-optimization`, `--multi-controller`, `--swap-gamepad-buttons` and `--background-gamepad`.
- `--packet-size <256..8192>` sets the video packet size for this run, including the encryption header, never above the PC's per-stream offer; above 1400 it asks for jumbo packets and runs their pre-flight. `--mute-on-focus-loss` (and `--no-mute-on-focus-loss`) sets **Mute in background** for this run. `--mouse-buttons-swap`, `--touchscreen-trackpad`, `--reverse-scroll-direction` and `--keep-awake` are accepted and change nothing.

`nightjar list <PC name or UUID> [--verbose]` prints the PC's apps, one name a line, without opening a window, as moonlight-qt's `list` does; MoonDeck reads it to add the PC's apps to Steam. It exits with 0, with -1 (255 on Linux) when the PC is not saved, not paired or cannot be reached, and with 1 when the PC does not give its app list. moonlight-qt's `list --csv` is not available.

### Without a desktop (Linux)

On a console or kiosk box with no Wayland or X11 session, Nightjar draws straight to the display through DRM/KMS and reads keyboards, mice and controllers from evdev. The whole app works there fullscreen, the PC list and settings included, and so does the command line above:

```text
nightjar --kms --host <PC name or UUID> --app <app name or UUID> --quit-on-exit
```

- `--kms` draws straight to the display for this start, `--no-kms` through the desktop, whatever **Display output** (Settings › Advanced) says. At its default, Automatic, Nightjar draws straight to the display only when no Wayland or X11 session is there. `SDL_VIDEO_DRIVER` in the environment wins over both.
- Start it from a text console (Ctrl+Alt+F3, a getty autologin or a systemd service on a VT), as a user with read and write access to `/dev/dri/card*` and `/dev/input/event*`: the `video` and `input` groups, or a seat from logind. No other program may be showing on that display.
- A stream's pictures go straight onto a display plane, with HDR10, VRR and content type Game sent to the display, and the overlay and the Control Center on a plane above them (**Video planes**, on by default). Upscaling, Frame Warp, Sharper colored text and PyroWave are drawn by the renderer instead. Where the display or driver refuses the planes, an 8-bit stream is drawn by the renderer and a notice says so; the log says why. The OpenGL renderer has no 10-bit pictures, so a 10-bit or HDR stream ends with a message there. The oldest Ryzen graphics (Ryzen 2000G and 3000G and their laptop versions) take no cropped picture on a plane, so **Fill screen** is drawn by the renderer on them when the stream and the display differ in shape.
- The log's `nightjar: kms:` lines say which way Nightjar draws and why, which planes a stream took and the display mode it chose.

## Fix an integration

| Symptom | Cause | Fix |
| --- | --- | --- |
| Game file cannot be opened | Invalid entry or unreadable URI. | Re-export; make sure the launcher grants read access. Keep `%ROMPROVIDER%` in the ES-DE command. |
| PC not found | PC is not saved on this Android installation. | Pair it here and export again. |
| Library opens instead of the game | Entry has no usable app fields. | Open the PC library to refresh it, then re-export. |
| Beacon opens the wrong app or rejects the file | Built-in Moonlight player, wrong placeholder or missing read grant. | Select Nightjar on a Custom platform, scan `.art`, and paste Nightjar's copied command with `{file_uri}` and `--grant-read-uri-permission`. |
| Update games fails after working previously | SD card absent, folder moved or access revoked. | Restore the card or choose **Pick folder** and grant access again. |
| Nightjar system absent in ES-DE | Configuration folder was skipped/wrong or ES-DE has not reloaded it. | Select the correct ES-DE folder, check both custom XML files, then restart ES-DE. |
