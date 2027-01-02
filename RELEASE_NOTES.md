# Nightjar release notes

Full GitHub release notes for Nightjar across Android, Android TV, Windows, Linux, SteamOS, macOS, iOS/iPadOS, Apple TV, and LG webOS.

When `release.yml` publishes a tag `vX.Y.Z`, `scripts/extract_release_notes.py` uses the matching `## New in X.Y.Z` section from this file as the GitHub release body (falling back to the 500-character Google Play changelog in `fastlane/metadata/android/en-US/changelogs/<versionCode>.txt` only when no matching section is filled in here).

- Keep pending notes in `notes.d/<topic>.md` on feature branches rather than editing this file directly.
- Structure each `## New in X.Y.Z` section into three tiers: a 1–2 sentence upgrade summary, `## What's new` / `## Fixes` (with contributor credits `Thanks to **Name** (@login, #N).` above the fold), and `<details><summary>Under the hood</summary>`.
- Use full GitHub URLs (`https://github.com/RamazanKara/Rubylight/issues/N`) whenever referencing an issue or PR in the Rubylight host repository.

## New in 8.3.2-beta.3

**Showcase gets a grid and a calm start, Android sets itself up faster, and Apple devices are easier to control.**

- **Showcase, tidied up.** All games stand in a grid of covers, a press brings Play right onto the cover, and the picture stays calm while a game starts. Thanks to freender. This is in the apps for computers and Apple devices.
- **A new Android device is ready sooner.** Bring your PCs and settings over from another device on the first screen. One card asks for what a Bluetooth controller needs, and plugging in a DualSense or Switch Pro offers its full features.
- **Choose where the sound plays:** on this device, on the PC, or both.
- **Better with the Siri Remote.** On Apple TV the pointer stays steady when you click, moves finely when you move slowly, and the keyboard opens reliably. Thanks to cliwen21.
- **iPhone and iPad.** Hold a finger still to drag, and leave a stream from the Dynamic Island or the Lock Screen. On iPad you can hold a shortcut button while you draw, and the Pencil's first press lands where you put it.
- **On a Mac,** the Command key can act as Ctrl or the Windows key, you can pick the microphone's input, and Real VRR stays even. Thanks to Jason.
- **Touch on Linux and the Steam Deck.** Drag to scroll in Game Mode, and tap to click in games that don't take touch.

**[Download for Android](https://github.com/RamazanKara/nightjar/releases/download/v8.3.2-beta.3/nightjar-8.3.2-beta.3.apk)** · [Windows](https://github.com/RamazanKara/nightjar/releases/download/v8.3.2-beta.3/nightjar-desktop-8.3.2-beta.3-windows-x86_64-setup.exe) ([ARM](https://github.com/RamazanKara/nightjar/releases/download/v8.3.2-beta.3/nightjar-desktop-8.3.2-beta.3-windows-arm64-setup.exe)) · [Debian and Ubuntu](https://github.com/RamazanKara/nightjar/releases/download/v8.3.2-beta.3/nightjar-desktop-8.3.2-beta.3-linux-x86_64.deb) · [Fedora and openSUSE](https://github.com/RamazanKara/nightjar/releases/download/v8.3.2-beta.3/nightjar-desktop-8.3.2-beta.3-linux-x86_64.rpm) · [AppImage](https://github.com/RamazanKara/nightjar/releases/download/v8.3.2-beta.3/nightjar-desktop-8.3.2-beta.3-x86_64.AppImage) · [LG TV](https://github.com/RamazanKara/nightjar/releases/download/v8.3.2-beta.3/com.butterpollo.nightjar_8.3.2-beta.3_arm.ipk)

**Already on Nightjar?** Turn on **Settings → App → Beta releases**, and it offers you the newest beta.

### Thank you!

- **Direct Bluetooth vibration on Android 14 TVs and TV boxes.** Thanks to **JanMrt-d** (@JanMrt-d, [nightjar#551](https://github.com/RamazanKara/nightjar/issues/551)).
- **Bluetooth controller vibration on devices where Android offers none.** Thanks to **Skakrolik** (@Skakrolik, [#596](https://github.com/RamazanKara/Rubylight/pull/596)).
- **Direct touch mouse fallback on Linux and Windows.** Thanks to **Felitendo** (@Felitendo, [nightjar#553](https://github.com/RamazanKara/nightjar/issues/553)).
- **Hold then drag on iPhone and iPad.** Thanks to **Felitendo** (@Felitendo, [nightjar#555](https://github.com/RamazanKara/nightjar/issues/555)).
- **Picture and sound arrive again when the PC or Mac is connected to the same network more than once.** Thanks to **yangzz05** (@yangzz05, [Rubylight#495](https://github.com/RamazanKara/Rubylight/issues/495)).

### New since 8.3.2-beta.2

- **New device setup.** While no PC is paired, the first screen offers **Bring my PCs and settings** to restore from another device.
- **Bluetooth controllers.** One card asks for **Nearby devices** outside a game or at stream start, and offers **Open settings** if a TV shows no prompt.
- **Wired DualSense and Switch Pro.** Plugging one in by cable asks once to turn on its USB driver for adaptive triggers, fine vibration, speaker or Switch Pro motion and buttons.
- **Direct Bluetooth vibration on Android 14 TVs and TV boxes.** On TVs and TV boxes running Android 14, Android’s own controller vibration path can crash the system and restart the box. With the APK from GitHub and permission for nearby devices, Nightjar now sends vibration straight to supported Bluetooth controllers (DualShock 4, DualSense, Xbox Wireless, 8BitDo Ultimate 3 and 8BitDo Ultimate 2.4G) instead of calling Android’s vibrator. Without permission it asks once and keeps the paced Android path; if the direct path fails, it goes back to the paced Android path so vibration is not lost.
- On Apple TV, when streaming from a Mac with the Siri Remote as the mouse, clicking a text field that already has the focus opens the keyboard again without clicking beside it first. Thanks to **cliwen21** (@cliwen21, [#603](https://github.com/RamazanKara/Rubylight/pull/603)).
- On Apple TV, clicking with the Siri Remote as a mouse now keeps the pointer steady instead of drifting as your thumb presses down and lets go, a held drag no longer pops up the keyboard, and the keyboard retries if tvOS leaves it closed. Thanks to **cliwen21** (@cliwen21, [#604](https://github.com/RamazanKara/Rubylight/pull/604)).
- On Apple TV in **TV remote mode**, flicking after your thumb rested on the clickpad now sends a swipe reliably, and releasing a button held just over half a second no longer counts as a tap. Thanks to **cliwen21** (@cliwen21, [#606](https://github.com/RamazanKara/Rubylight/pull/606), [#609](https://github.com/RamazanKara/Rubylight/pull/609)).
- On Apple TV, clicking a single-line text field with the Siri Remote as a mouse now moves the cursor to the end and shows the existing text in the keyboard when **Send text context for suggestions** is turned on. Thanks to **cliwen21** (@cliwen21, [#607](https://github.com/RamazanKara/Rubylight/pull/607)).
- On Apple TV, moving slowly on the Siri Remote’s clickpad as a mouse now scales down pointer speed for finer aiming and skips the initial landing jump, while quick swipes keep full speed. Thanks to **cliwen21** (@cliwen21, [#605](https://github.com/RamazanKara/Rubylight/pull/605)).
- On Apple TV, an empty password keyboard now shows a short note that **Delete** clears any password already on the PC and confirms once it has been cleared. Thanks to **cliwen21** (@cliwen21, [#608](https://github.com/RamazanKara/Rubylight/pull/608)).
- **Bluetooth controller vibration on devices where Android offers none.** On Android 12 and newer TVs, tablets and phones whose system exposes no vibrator for a Bluetooth controller, Nightjar’s APK from GitHub can now vibrate DualShock 4, DualSense, Xbox Wireless (including trigger motors), 8BitDo Ultimate 3 (including trigger motors) and 8BitDo Ultimate 2.4G (D mode) controllers directly over Bluetooth. Controllers that already vibrate through Android keep Android’s path unchanged. Allow nearby devices when Nightjar asks, or in **Controller test**.
- **Touch scrolling in SteamOS Game Mode.** Finger drags now scroll Nightjar's pages, lists and drop-down menus on a Steam Deck in Game Mode without jumping or clicking rows at the end of a swipe.
- **Direct touch mouse fallback on Linux and Windows.** When a streamed PC does not accept native touch (such as a Linux game in headless Gamescope or a PC with native pen and touch off), touching the screen now works like Direct mouse: tap to click where you touch, drag with the left button held, two-finger scroll and two-finger tap to right-click.
- Add PC takes an address copied from the browser.
- **Add PC takes an address copied from the browser**, such as `https://192.168.1.20:47990`, and removes what it doesn't need.
- On Linux, when Nightjar came as a .deb or .rpm, the update notice shows the command that installs the new version, with a **Copy** button.
- On a Mac, the note about a Steam Controller explains what to do when Input Monitoring is ticked but macOS still blocks it after an update.
- On computers and Apple devices, the first start says after 8 seconds instead of 10 that no PC was found, and offers what to do next.
- **Hold then drag on iPhone and iPad.** In Trackpad and Local cursor modes on iPhone and iPad, resting one finger still for about two-thirds of a second now holds the left mouse button (with a light tap feel on iPhone) so you can drag windows, select text and move files, and lifting releases it cleanly.
- On iPhone and iPad with iOS 17 or later, you can now leave a running stream from the expanded Dynamic Island or the Lock Screen without opening Nightjar. Thanks to **Felitendo** (@Felitendo, [Rubylight#612](https://github.com/RamazanKara/Rubylight/discussions/612)).
- On iPad, holding a button in the shortcut pop-up now keeps the key down and the pop-up open while drawing with Apple Pencil (closing on the next stroke outside after release without losing its first point), each button can override whether the pop-up stays open after pressing, and double-tap or squeeze without hover opens the pop-up where the Pencil last touched for up to a minute. Thanks to **IDFWT** (@IDFWT, [nightjar#536](https://github.com/RamazanKara/nightjar/issues/536)).
- On iPhone, a stream started while the phone is held upright now asks the PC for a picture that fits the screen lying down.
- On a Mac, choose **Command key** under **Mouse & keyboard** to send **Windows key** (requires **Send system keys**; otherwise Command stays with the Mac) or **Ctrl** so copy, paste and undo work as on a Mac. Both sides release when focus or capture leaves, and local Mac shortcuts stay untouched outside capture.
- On a Mac, choose **Microphone input** under **Audio** to pick an input channel on multi-input microphones (including unnamed inputs by number and channel position). **Automatic** excludes inputs labelled as loopback so game audio is never mixed in by itself, and switching to a device with fewer inputs falls back cleanly.
- On a Mac, a stream in **Own Space** now keeps Real VRR while you work on another display. Thanks to **Jason** (@jtsorlinis, [#611](https://github.com/RamazanKara/Rubylight/pull/611)).
- On a Mac with Real VRR, a still desktop no longer flickers on a display whose lowest refresh rate is 48 Hz. Thanks to **Jason** (@jtsorlinis, [#610](https://github.com/RamazanKara/Rubylight/pull/610)).
- On a Mac with Real VRR, a picture that comes early no longer has to wait behind a repeat of the one before it. Thanks to **Jason** (@jtsorlinis, [#610](https://github.com/RamazanKara/Rubylight/pull/610)).
- On a Mac, Real VRR no longer gives way to V-Sync on a display that follows the stream, and comes back by itself once the display follows again, for example after Mission Control. Thanks to **Jason** (@jtsorlinis, [#610](https://github.com/RamazanKara/Rubylight/pull/610)).
- On an Apple silicon Mac with a variable refresh display, **Settings → Display & image → Steadier frames on a variable refresh display** (off by default) keeps one processor core lightly awake while a stream plays so each picture reaches the screen on time. It needs the charger, uses a little more power, shows one busy core in Activity Monitor, and rests on battery, when the Mac gets hot, and when the stream stops presenting. Thanks to **Jason** (@jtsorlinis, [#610](https://github.com/RamazanKara/Rubylight/pull/610)).
- **Picture and sound arrive again when the PC or Mac is connected to the same network more than once.** Even when a host answers from another of its network addresses, Nightjar now accepts verified video and sound from that address instead of staying on a black screen.
- On iPads without Apple Pencil hover, the first press after moving between a canvas and an app's buttons lands where you put the Pencil. Drawing apps such as Aseprite could take it for the spot before, press the wrong button or draw a stray line.
- On Showcase, pressing a game brings Play instead of opening its page: on top for the games in the first row, on the cover for the others. The next press starts the game. On a touch screen, a tap in the first row also slides the game to the middle.
- Play leaves the cover again when you press somewhere else or move the mouse away. Thanks to **freender** (@freender, [#615](https://github.com/RamazanKara/Rubylight/pull/615)).
- On Showcase a game’s page opens with its art, its name, Play and one line of facts.
- The facts are play time, last played, time to beat, critic rating and the year.
- About and Options are one screen lower. Down goes there, and so does a press on the arrow at the foot. Up or Back returns to Play. Thanks to **freender** (@freender, [#615](https://github.com/RamazanKara/Rubylight/pull/615)).
- Showcase has All games as a grid of covers under your games, in place of a second sideways row. All games and a PC's page show the same covers. A layout you chose in View stays. Thanks to **freender** (@freender, [#615](https://github.com/RamazanKara/Rubylight/pull/615)).
- On an iPhone held sideways, Showcase looks as on a TV: the game's name and Play in the middle, and your games whole under them.
- In a low window the game's name, Favourite, Options and a smaller Play stand in one line over your games. Thanks to **freender** (@freender, [#615](https://github.com/RamazanKara/Rubylight/pull/615)).
- In Showcase the game, its name and Play stay where they are when you start a game. A ring turns around Play until the picture is there, and Back cancels; so does OK on Cancel once the start has gone on for a second. A start that failed has Try again in Play's place. Thanks to **freender** (@freender, [#615](https://github.com/RamazanKara/Rubylight/pull/615)).
- On a touch screen, swiping through your games on Showcase no longer changes the game on top. Tap a game to bring it there. Thanks to **freender** (@freender, [#615](https://github.com/RamazanKara/Rubylight/pull/615)).
- **Sleep both** in a PC's Power menu asks once, puts the PC to sleep first, and only puts this computer to sleep after the PC accepts.
- `nightjar json wake <PC> --wait <seconds>` waits for the PC to answer as ready and reports `timeout` if the time limit runs out. Without `--wait`, output and exit codes stay the same.
- **Where the sound plays.** Choose **This device**, **Both**, or **The PC** in **Settings → Audio** and under **Next stream** in **Control Center → Audio**, while temporary **Mute audio** and **Stream volume** stay together in the Control Center. Your saved choices stay.
- **Where the sound plays.** Choose **This device**, **Both**, or **The PC** in **Settings → Audio** and under **Next stream** in **Control Center → Audio**, while temporary **Mute audio** and **Stream volume** stay together in the Control Center. Your saved choices stay.

<details><summary>Already in the betas since 8.3.1</summary>

- If an 8BitDo Pro 3 receiver leaves Xbox mode too quickly, Nightjar asks for USB access sooner the next time. Dock the controller, lift it out again and choose Allow for analog triggers.
- **Time to save your game.** If the PC owner set an end time for this device, Nightjar warns you five minutes before it and tells you when access ends.
- **The AI assistant's bar fits a narrow window.** While an assistant uses the PC, the bar over the stream now leaves the same room on both sides, and its text no longer runs to the edge.
- **AI assistant** in Settings now brings connection and access requests together. Every session needs your approval, even if you previously turned that prompt off. Access lasts up to an hour. When you take over, the assistant must ask again.
- 4K HDR streams at 60 fps should be smoother on first- and second-generation Apple TV 4K.
- On Apple TV, the keyboard also opens for the next text field, for example the password after the user name, and the remote no longer stops working there. Thanks to **cliwen21** (@cliwen21, [#561](https://github.com/RamazanKara/Rubylight/pull/561)).
- On Apple TV, the keyboard says above it when a password or an email address is asked for. A password field no longer opens with a row of dots, and Nightjar's own password fields hide what you type. **Delete** in a password field that shows nothing clears the password it has on the PC. Thanks to **cliwen21** (@cliwen21, [#561](https://github.com/RamazanKara/Rubylight/pull/561)).
- On Apple TV, in **TV remote mode**, press **Play/Pause** on the Siri Remote three times quickly to use it as the mouse, for a window that the arrow keys do not reach. Three more presses switch back. As the mouse, a click into a text field on the PC opens the keyboard, and **Done** opens it for the next field. Thanks to **cliwen21** (@cliwen21, [#564](https://github.com/RamazanKara/Rubylight/pull/564)).
- **TV remote mode** on Apple TV: a finger sliding on the clickpad sends F17 and F18 instead of F15 and F16, as a Mac takes F15 for its screen’s brightness. Thanks to **cliwen21** (@cliwen21, [#562](https://github.com/RamazanKara/Rubylight/pull/562)).
- On Apple TV, the keyboard names the setting when you type a number, such as **Bitrate**, and no longer only its unit. Thanks to **cliwen21** (@cliwen21, [#563](https://github.com/RamazanKara/Rubylight/pull/563)).
- Second desktop keeps browser visitors on the list while they are offline. You can remove a viewer or choose Continue here while the browser is away.
- **Longer browser visits to the second desktop.** Choose whether an invited browser may stay for 1 hour, 4 hours, 8 hours, 1 day or 7 days. The code itself must still be used within an hour. More than 1 hour needs this version of Rubylight on the PC too.
- In a co-op stream, which takes only controllers, Nightjar leaves mouse and keyboard to your device: the pointer stays free, and Alt+Tab works as usual.
- When you play co-op on the host PC, Nightjar uses your own controller and leaves the virtual controllers to the games.
- **Darken unused second screen.** On Android devices with two built-in screens, you can turn the other screen black while streaming on one (an OLED stays dark). Turn it on in **Settings → Streaming → More**. Tap the black screen to bring it back; it also clears at once when that screen is removed, you leave Nightjar, or the stream ends.
- **Controller battery in the Control Center.** It stands beside the time and the device's own battery. Thanks to **JustAnotherPU** (@JustAnotherPU, [#569](https://github.com/RamazanKara/Rubylight/pull/569)).
- **Hold the Home button again to close the Control Center**, just as you opened it. Thanks to **JustAnotherPU** (@JustAnotherPU, [#570](https://github.com/RamazanKara/Rubylight/pull/570)).
- The start screen shows the game's picture again after a stream, instead of staying black. Thanks to **JustAnotherPU** (@JustAnotherPU, [#568](https://github.com/RamazanKara/Rubylight/pull/568)).
- **Drop files onto the stream.** Drag files from your computer onto a game or the desktop you stream and let go: Nightjar sends them to the PC and tells you which folder they are in. Turn on **File transfer** on the PC and allow **Upload files** for this device first.
- An empty file sent to the PC no longer counts as failed.
- Nightjar reconnects faster after a lost connection.
- Nightjar’s new interface sounds are calmer and lower.
- On iPhone and iPad, pin shortcut buttons beside a stream or open them with a gesture. Hold a key while drawing, switch layouts without reconnecting, and keep layouts with a game or profile.
- On iPad, choose what a double-tap or squeeze on a supported Apple Pencil does. Let only the Pencil draw while your fingers work the buttons.
- **LG TVs (Nightjar Root):** TV game mode now restores your low-latency SDR and HDR picture modes when a stream ends, whether you leave or the PC closes the game, and clears any leftover mode on the next stream in that range. Thanks to **KamilPostrozny** (@KamilPostrozny, [#472](https://github.com/RamazanKara/Rubylight/pull/472)).
- **LG TVs:** an Xbox Elite Series 2 over Bluetooth no longer counts each press twice on webOS 26, and games no longer switch between keyboard and controller prompts. Thanks to **Magnus H.** (@MagnusHeinesen, [#588](https://github.com/RamazanKara/Rubylight/pull/588)).
- On LG TVs, a picture that lost several packets on the way is repaired with the faster method that every other device uses.
- On a Mac, a borderless stream that slipped below the menu bar moves back into place when you return. You can leave full screen with the shortcut even with the Control Center open.
- **Panorama**, a new look with full-screen artwork, Play at the lower left and one row of tall covers that switches between All games and Favourites. Thanks to **ludipraxa** (@ludipraxa, [nightjar#520](https://github.com/RamazanKara/nightjar/issues/520)).
- Pebble is no longer included in Nightjar; players who used it return to Nightjar’s own look and can pick another under **Settings → Plugins**.
- On supported iPads, Apple Pencil hover now tracks above the screen with accurate tilt and leaves cleanly when you lift the Pencil away, move over the shortcut panel or open Control Center.
- On iPadOS 17.5 and later with an Apple Pencil Pro, barrel roll turns compatible brushes on your Windows or Linux PC as you twist the Pencil.
- **Choose who is Player 1.** With two or more controllers, open **More → Controller** in the Control Center, or the Controller settings before a stream, and press the one that should be Player 1. It rumbles briefly, and the two change places. The order lasts until you close Nightjar.
- On TV, Showcase keeps the top bar hidden as you move between games. Press Up from Play to see the icons and the name of the selected button. Thanks to **freender** (@freender, [#585](https://github.com/RamazanKara/Rubylight/pull/585)).
- Showcase uses wide artwork on game cards when available. Other games keep their covers. Thanks to **freender** (@freender, [#584](https://github.com/RamazanKara/Rubylight/pull/584)).
- Showcase puts your three most recent games first, followed by your favourites and the rest of your recent games. Each game appears once in the row. A star marks favourites. Thanks to **freender** (@freender, [#587](https://github.com/RamazanKara/Rubylight/pull/587)).
- Showcase opens on Play with Favourite and Options close by, brighter artwork and larger cards. On TV, press Down to reach your games without scrolling the page. Thanks to **freender** (@freender, [#586](https://github.com/RamazanKara/Rubylight/pull/586)).
- With two or more stream profiles, choose one beside Play in Panorama. Nightjar remembers it for that game on that PC and device. Choose Automatic to follow your display and network rules again.
- Showcase has Quit game beside Play on a game's page while the game runs. It asks first. Thanks to **freender** (@freender, [#583](https://github.com/RamazanKara/Rubylight/pull/583)).
- Nightjar can use the Steam game you picked while it waits for the PC to identify it. If the controller layout can’t switch, Nightjar tells you and records what happened in the support file.
- While a game starts, Nightjar shows the size of a Steam update when known, whether it’s queued or paused, and how much was downloaded before a pause.
- **Vibration is gentler on TV boxes with Android 14.** Frequent rumble can crash Android itself on some of them and end the stream. To make that rarer, Nightjar now sends fewer, larger changes on every TV with Android 14, as it already did on TCL TVs. Thanks to **JanMrt-d** (@JanMrt-d, [nightjar#551](https://github.com/RamazanKara/nightjar/issues/551)).
- In Full desktop on Android, tap to click, hold and lift to right-click, drag to move a window and slide two fingers to scroll. If your PC allows only approved apps on the second desktop, Nightjar tells you where to change access.
- On Android 11 and newer, Nightjar asks for a faster screen refresh when the PC sets the limit for Full desktop above 60 fps. Android can keep the current rate. The support log reports how many pictures reached the decoder and screen surface, averaged over a minute.
- **Work is now called Second desktop.** Only the name changed.
- On Android, expand an app or the full desktop to fill the screen. Back returns to the Second desktop page.
- Fixed a switch from apps to the full desktop that could fail even after the PC agreed.
- Nightjar on Android remembers your second desktop profile and frame rate for each paired PC. Performance shows the limits the PC reports separately from the settings saved on this device.

</details>

<details><summary>Every change, one by one</summary>

- The script for the newest beta explains itself
- The USB launch test waits for a late answer before it goes on
- The latest release's page leads to the newest beta
- Settle media UDP peers on first packet without timer or second port (#495)
- Pin macOS wildcard replies and recover authenticated media after 2 s (#495)
- The button's choice reads Always stay open
- Restore Android 14 TV rumble warning and gate controller cards
- iPad shortcut pop-up: hold-and-draw, per-button keep open, and last Pencil touch origin
- Notes name who built Showcase's new grid and stay true to when Android asks; the curtain's width hold ends with the stream
- The cut's text check knows the Samsung app's texts; three old sound texts are gone
- Add missing beta.3 translations across desktop, Android, and console
- The layout test counts a controller's motors like the other tests do
- A pen's press moves the PC's pen there first
- The idle Showcase may only wake for its one check after the first minute
- Look for a controller that needs the permission before reading the preferences
- Repair what the full run found after the last merges
- Cycle privacy curtain through host-supported modes
- Advertise supported privacy curtain modes
- Showcase: on a touch screen, swiping a row leaves the stage alone, only a tap turns it
- Make offline-PC and idle-repaint checks deterministic
- Fix Samsung Tizen 6.0/7.0 emulator faults and align test stand-ins
- Give first-run transfer card surface background so quiet grey button aligns with heading
- Ignore synthetic simulator UITouch majorRadius in shortcut panel palm check
- Remove redundant @​Optional on @​Internal CargoAndroidBuild.customTargetDir
- Fix sleep/wake stream hold, -38 swapchain pacing, shutdown detach, GLES bar flip, and Back
- Fix JNI global Surface ref, sleep/wake & probe teardown, bar height, and action profiles
- Android XR & Horizon manifest, shared Big screen menu, and Gradle build dedup
- Expose Pressed::from to ui and fix edge-test types
- Revert "Showcase: a swiped row leaves the stage alone, only a tap turns it" (isolate as standalone commit)
- Cover Showcase edge libraries, stale snapshots, long locales and idle repaints
- Add Android setup transfer, Bluetooth controller permission card, and wired USB controller prompts
- Cache kept-start snapshot for curtain and release wide art on dismiss
- Skip per-frame grid back-key clone and centered galley re-layout
- Guard plugin look state, stale stage snapshots and empty game options
- Add Leave button to iOS Dynamic Island and Lock Screen Live Activity
- Nightjar's update on a Mac tries again when the disk service is busy
- Fix Android unit test regressions from Where the sound plays and UI sound race
- The Steam layout switch says whose layout it uses
- Click the mac_vrr_awake_core switch via AccessKit
- Repair launch curtain on locked PCs, Mac hosts, initial tick and webOS
- Hint Own Space on the Variable refresh rate row and preview Mac VRR rows
- Make the Real VRR awake core an opt-in setting
- Showcase on a phone held sideways: the line over the name stays under the bar, and Up always reaches it
- Showcase: a game's first screen leaves out no button and no facts on its way down
- Showcase: a start keeps its wide picture until the curtain lifts, and its words and keys fit everywhere
- Repair patch and zip/rusqlite advisories, cover all 7 lockfiles, and ignore remaining notices
- Mac host builds again with the new game libraries; lists of private files, Apple inputs and Mac rows follow
- Add 650 ms hold-then-drag in Trackpad and Local cursor modes (nightjar#555)
- Client/openxr: wire Big Screen, real OpenXR actions, single-thread session, and sleep/wake (Step B)
- Real VRR on a Mac: a frame on its way cancels the repeat it would meet
- Rest the Mac awake core when unseen and join it on stream end
- Explain macOS stale Input Monitoring tick in Steam Controller notice
- Show copyable install command in Linux deb/rpm update banner
- Avoid macOS dead_code warning on recapture_position test wrapper
- Accept pasted console URLs in Add PC via shared policy rule
- Desktop/Apple first run: settle empty discovery after 8 s to match Android
- Client/openxr: repair probe JNI refs, READY wait, redaction, and manifest (Step A)
- Fall back to Direct touch mouse on Linux and Windows streams without native touch
- Polish German, Turkish and Spanish password Delete hint (#608)
- Skip suppressed click roll in Aim speed window (#605)
- Bound cursor-Right burst, drop on focus/stream end, never keep multiline text (#607)
- Expire and reset post-rest flick suppression, trim duplicate log traces (#606)
- Skip click take-back if Select is already held (#604)
- Showcase: Play on a cover goes with the pointer, has room for Options and is read aloud
- Own Space is the default window mode on a Mac, and keeps Real VRR without the focus
- Showcase: Up from all games always finds Your games, and the arrows walk through every group
- Undo an unrelated formatting change
- Apple releases wait for the Mac and iPhone checks of a colour or logo change too
- Real VRR on a Mac: even pictures, no flicker on a still desktop, no wrong V-Sync
- Use 12-hex USB serial matching feature 0x09 MAC (#601)
- A Mac host tells where its pointer is
- Orient iPhone and full-screen iPad native stream sizes to match stream_orientation
- Test the profile button in Showcase's slim line
- Nightjar on Apple TV: a slow finger on the remote aims, and a landing one doesn't jump
- Nightjar on Apple TV: a long press that ends just after half a second is no tap
- Nightjar on Apple TV: a password's keyboard says what Delete does and that it did
- Nightjar on Apple TV: after a click the keyboard opens with the field's text and the cursor at its end
- Nightjar on Apple TV: a flick of a thumb that rested on the clickpad is a swipe
- Nightjar on Apple TV: the pointer stays where it is while the remote clicks
- Handle Gamescope mouse-emulated touch in Nightjar's own pages
- Showcase: a swiped row leaves the stage alone, only a tap turns it
- Showcase on a TV: Your games has a plain heading, and View stands beside All games
- Review repairs from REVIEW-C1F (points 1-8)
- Raise nightjar-kodi.service LimitNOFILE to 16384
- Split desktop-ui settings_tests.rs by topic under settings_tests/
- Derive setting and search-question counts from catalogs instead of hardcoded totals
- Split policy settings.toml into topic files under settings.d/
- Include settings.toml file and line number on build.rs type errors
- Generate policy and desktop-config settings tables via toml build-dep
- Generate desktop-ui design tokens in build.rs instead of committing
- Format the controller driver; the Showcase test waits for its last rest
- Second desktop page says nothing about connecting to who is connected; file tests wait for a busy disk
- Address REVIEW-KODI-2 findings and move mDNS discovery into nightjar-kodi
- Mark user-facing errors with err.userFacing so friendlyError preserves non-English text
- Fix REVIEW-TIZEN-B High #1-#3, Medium #4-#7, strict Samsung API stand-ins and test consolidation
- Step B security, EMSS lifecycle/video visibility, surround/drift soak, M69 CSS, 15 locales and strict E2E
- Step A probe v3 fixes (privileges, EMSS state machine, live Worker tests, pure-MVP wasm, scrollable summary)
- Slice 8 dedicated WASM Web Worker, M69/strict stubs, mid-flight cancel, 4x input bench and probe v2
- Slice 7 auto-discovery (mDNS + /24 scan), generated-PIN pairing and pre-filled remote keypad
- Live Add PC/PIN pairing/covers/quit, unified Showcase TV UI, privacy audit and arrows-only E2E (slice 6)
- Wire shared Nightjar TV HTML design system, plain-words delay mode, and per-page screenshots (slice 5)
- Full WASM streaming loop with Opus decode, ENet control, gamepad/rumble and 4x CPU benchmark (slice 4)
- Add two-minute TV hardware probe tester kit
- Pair and connect WASM engine to Rubylight host test server (slice 2)
- Compile Nightjar engine to wasm32-wasip1 with EMSS video pipeline (slice 1)
- Add standalone Samsung Tizen TV (.wgt) packager and browser smoke test (slice 1)
- Fix LibreELEC pairing via nightjar-core, harden add-on and park CoreELEC
- Fix Rubylight naming, auto-closing PIN dialog, icons, cover wall and single-PC flow
- Fix pluginsource sys.argv indexing found in real Kodi
- Add Kodi Slice 6: bundled LibreELEC companion libs, native plugin flow, EN/DE strings
- Add Kodi Slice 4 groundwork: nightjar-core/policy headless pairing & loopback stream
- Add Kodi Slice 5: LibreELEC pinned 8.3.1 launcher, --kms handoff, ELF64 missing-lib probe
- Add Kodi two-minute tester kit (read-only --probe, probe.py, TESTER.txt)
- Add Kodi Slice 3 input: keys.rs with guaranteed EVIOCGRAB release
- Add Kodi Slice 2: amcodec port, amhdr save/restore, hardened session.sh
- Add standalone Kodi add-on slice 1 (script.nightjar, headless mock runner)
- Nightjar for the Mac builds again, and the hook's name without a nested loop
- Fall back to paced Android rumble if direct Bluetooth never connects
- Add Switch user action via Windows sign-in screen (Slice 2)
- Settings tests know the one sound row
- Use direct Bluetooth HID rumble on Android 14 TVs when allowed
- Nightjar: both halves of the sound choice are saved together
- Untranslated texts stop signed Android builds, and two credits merge without a conflict
- Enforce cut-time i18n, exact default rows, full source scan, and safe fragments
- Client/openxr: add R8 keep rules and privacy-safe headset diagnostics in ProblemReport
- Client/openxr: complete seamless picture path, auto input arbitration, and Monado proof
- Client/openxr: prototype real-Nightjar 2D-panel, VirtualDisplay, and 6-button bar
- Add OpenXR stream host, passthrough, refresh rate, and gamepad/pointer routing (Slice 3)
- Add opt-in -Popenxr=true wiring, GLES SurfaceTexture fallback, and probe activity (Slice 2)
- Add opt-in OpenXR quad/cylinder screen layer crate and probe (Slice 1)
- Consolidate tiny Android string files and remove dead resources
- Eliminate hand-kept lists, hardcoded counters, and RESTART_KEYS double
- Allow English-only branches with beta-cut i18n completeness and branch converter
- Use Windows key/Ctrl labels, drop duplicate loopback tag, move notes to client/notes.d
- Add Sleep both to the desktop Power menu and bounded wait to json wake
- Remove unused PC audio required code and shorten release note
- Combine Keep PC audio playing and Mute audio into Where the sound plays
- Add macOS microphone input channel selection and loopback exclusion
- Speed up builds: enable lld for Windows GNU and consolidate nightjar-core tests
- Add macOS Command key choice (As today / Works as Ctrl) during streams
- A start keeps the stage where it was pressed, also on a page that scrolled
- A start on Showcase keeps the game and Play, with a ring around it
- Showcase opens a game on its art, Play and one line of facts
- A phone held sideways looks as a TV on Showcase: name and Play in the middle, over your games
- Showcase's stage is one slim line on an iPhone held sideways, with your games whole under it
- A tap in the first row slides the game to the middle, and leaves one Play
- A press on a game brings Play on Showcase's Home, on the stage or on its cover
- All games come to the top of a TV, under a first screen without covers at its foot
- Show all games as a grid of covers on Showcase

</details>

### Good to know

This is a beta release for experienced players: the newest features and fixes, with a rough edge now and then. To go back to the weekly version, turn off **Beta releases** and install [8.3.1](https://github.com/RamazanKara/nightjar/releases/tag/v8.3.1) again. Or stay on this one until the next weekly version is offered to you.

[Every change since 8.3.2-beta.2](https://github.com/RamazanKara/nightjar/compare/v8.3.2-beta.2...v8.3.2-beta.3) · [How it was built](https://github.com/RamazanKara/Rubylight/actions/runs/53314601615), from 807d1ac838 on main

## New in 8.3.1

**Your first game in three steps, your own Steam controller layout for each game, and a PC you set up again is back with one press.** Nightjar 8.3.1 has a small number and a lot inside, for phones, TVs, computers and everything from Apple.

- **Playing in three steps.** The first page shows what your PC needs, pairing says where the PIN goes, and when no picture comes, you read why.
- **Pair again.** A PC that was set up again comes back with one press and a new PIN, and keeps its settings.
- **Your Steam controller layouts** can follow the game you stream, on a Steam Deck and on computers.
- **Your wheel on the PC, with one tap.** Plug in a wheel, pedals or a flight stick and choose **Use on PC**. From then on it comes along by itself and is there before the game starts.
- **Five looks, one tidy grid:** Almanac, High Score, Ledger, Pebble and Showcase line up on every screen and use both halves of a foldable. Showcase turns to the game you stop at, with sharp artwork up to 4K.
- **iPhone and iPad:** the widget works, scrolling runs on after a flick, and the Control Center has buttons for the Home Screen and the settings.
- **LG TVs:** the Magic Remote moves the pointer again on newer models, and rooted TVs get **Nightjar Root**, an app of its own.

**Get Rubylight 8.3.1 with it:** some of this needs the new version on the PC. It installs with one click, keeps fullscreen games smooth and brings your monitors back sooner. [See what’s new in Rubylight](https://github.com/RamazanKara/Rubylight/releases/tag/v8.3.1).

### Thank you!

Thanks to **JustAnotherPU** (@JustAnotherPU) for three changes at once for iPhone and iPad: a button for the settings ([#503](https://github.com/RamazanKara/Rubylight/pull/503)), one for the Home Screen ([#504](https://github.com/RamazanKara/Rubylight/pull/504)) and a tap that hides the floating button ([#502](https://github.com/RamazanKara/Rubylight/pull/502)).

Thanks to **Randy Kim** (@rhkim1292) for **Scroll speed** ([#494](https://github.com/RamazanKara/Rubylight/pull/494)) and for bringing back a row of the settings ([#493](https://github.com/RamazanKara/Rubylight/pull/493)).

The stream menu now opens right at its button on the picture, the PC's desktop has one clear **Leave**, and only one mouse pointer shows while the Control Center is open. Thanks to **Jason** (@jtsorlinis, [#512](https://github.com/RamazanKara/Rubylight/pull/512)).

Thanks to **BorkforceOne** (@BorkforceOne, [#539](https://github.com/RamazanKara/nightjar/issues/539)), who found out why Dual screen mode left the lower screen of an AYN Thor dark, and offered a fix.

Thanks to **Benja444** (@Benja444, [#540](https://github.com/RamazanKara/nightjar/issues/540)), who found out why DualSense haptics stuttered over Bluetooth on a Mac, measured it and wrote a first version of the fix.

Thanks to **harleybong** (@harleybong, [#531](https://github.com/RamazanKara/nightjar/pull/531)), whose change clears old PCs out of the list.

Thanks to **Kamil Postrożny** (@KamilPostrozny), who gives rooted LG TVs more: a TV game mode ([#468](https://github.com/RamazanKara/Rubylight/pull/468)) and more room for high bitrates ([#472](https://github.com/RamazanKara/Rubylight/pull/472)), and a steadier **Display phase lock** for every LG TV ([#489](https://github.com/RamazanKara/Rubylight/pull/489)).

Thanks to **Cliwen21** (@cliwen21), who made the Apple TV keyboard ([#477](https://github.com/RamazanKara/Rubylight/pull/477)) and **TV remote mode** ([#479](https://github.com/RamazanKara/Rubylight/pull/479)).

Thanks to **NickMagic25** (@NickMagic25), who repaired the widget ([#488](https://github.com/RamazanKara/Rubylight/pull/488)) and gave the iPad its exact size ([#480](https://github.com/RamazanKara/Rubylight/pull/480)).

**Your reports and ideas made this version better:** [@kinland](https://github.com/RamazanKara/nightjar/issues/254) asked for Steam layouts for each game, [@Lropss](https://github.com/RamazanKara/nightjar/issues/526) for a screen that may go off, for profiles beside the presets ([#524](https://github.com/RamazanKara/nightjar/issues/524)) and for settings that show what counts ([#525](https://github.com/RamazanKara/nightjar/issues/525)), and [@Gershy13](https://github.com/RamazanKara/nightjar/issues/532) for a compact overlay of your choice. [@nickcst](https://github.com/RamazanKara/nightjar/issues/491) told us about the Magic Remote, [@hoangnk5641](https://github.com/RamazanKara/nightjar/issues/499) about USB mice on LG TVs, [@razz2234](https://github.com/RamazanKara/nightjar/issues/497) about dead zones, [@dnewlu1-commits](https://github.com/RamazanKara/nightjar/issues/534) about HDR on Windows, [@Senescento](https://github.com/RamazanKara/nightjar/issues/446) about 8BitDo receivers, [@BuddaBob](https://github.com/RamazanKara/Rubylight/issues/518) about vibrating triggers, [@ObsoleteSavior](https://github.com/RamazanKara/nightjar/issues/471) about Steam’s menu, [@drauziooppenheimer](https://github.com/RamazanKara/nightjar/issues/379) about smooth TVs, [@Niz09090](https://github.com/RamazanKara/Rubylight/issues/454) about HEVC, [@Loyola-London](https://github.com/RamazanKara/nightjar/issues/535) about Windows Server, [@yangzz05](https://github.com/RamazanKara/Rubylight/issues/497) about scrolling from a Mac, [@jun182](https://github.com/RamazanKara/nightjar/issues/545) about split screen on an upright tablet and [the light in the Control Center](https://github.com/RamazanKara/nightjar/issues/548), [@joseluisametller](https://github.com/RamazanKara/nightjar/issues/520) about game info that Steam's replaced, and [@ludipraxa](https://github.com/RamazanKara/nightjar/issues/520) about Showcase, with a picture that showed two faults at once.

### What’s new

- **Getting started is easier.** The first page shows step by step what your PC needs, and says why when no PC appears. Pairing tells you where the PIN goes on the PC.
- When a game starts but no picture comes, Nightjar shows the PC’s own reason and what to do.
- Your first game says once how to open the menu and leave, for the controller, keyboard, remote or touch you are using.
- **Pair again** on every device: when a PC was set up again, Nightjar says so. Choose its card and enter a new PIN, and it keeps its settings. Before, you had to remove the PC and add it again. **Unpair** works for such a PC too on computers, Apple devices and LG TVs.
- **One clear Leave for your PC's desktop.** While you stream the desktop, a red **Leave** replaces **Leave** and **Quit game**, because there is no game to quit. A desktop you left running says **End session** in the library. This needs Rubylight 8.3.1 on the PC.
- **The stream menu opens where you press.** On computers and tablets, the Control Center drops down from the round button over the stream. The button shows the Nightjar logo, lets more of the picture through and, on computers, stays where you drag it. Its setting is now called **On-screen menu button**.
- **USB devices with one question and one list.** Plug in a wheel, pedals or a flight stick, and Nightjar asks once whether to use it on the PC. Drives, webcams and everything else are under **USB devices**, in the PC’s menu and in the Control Center, with one button each. **Set up** for the PC is there too, needed once. On Windows, Linux and Mac, the USB device itself can need [one step more](https://github.com/RamazanKara/Rubylight/blob/main/docs/usb-forwarding.md#set-it-up-once). The master switch in Settings is gone. Needs the new Rubylight on the PC.
- Your Steam controller layout for each game now works while you stream it: back buttons, trackpads, gyro and menus as you set them up for that game, instead of one layout for all of Nightjar. Start Nightjar through Steam and turn on **Use the game's Steam controller layout** under **Settings → Controller → More Controller settings**. It is for games from Steam, with Steam Input on for Nightjar. The layout follows when the game changes on a PC with this version's Rubylight. If a layout has no gamepad buttons, Nightjar's layout stays on and a message says so. For Steam Deck, Linux, Windows and Mac.
- New setting "Screen during a stream" under Display & image on Android, Android TV, Windows, macOS, Linux and Steam Deck: the screen stays on as before, or after 5, 10, 20 or 30 minutes without input your device's own screen timeout or screensaver takes over. Any key, touch, mouse or controller input keeps the screen on again.
- On computers, Apple devices and LG TVs, your own profiles now stand beside the built-in presets, in Quick settings too, each with its resolution and frame rate. One press puts a profile in use, another press on it turns it off again. "Save as a profile…" keeps your current values as a new one.
- While a profile is in use, the settings it changes say so and show the profile's value, so you see what your next stream uses.
- When Nightjar streams with a simpler picture after the video stopped, it now says so on the picture, and that your next stream uses your own settings again.
- When the PC lowers a bitrate you chose yourself, or a stream starts without the 4:4:4 full color you turned on, Nightjar tells you once per stream, also with **Hide connection warnings** on.

#### The five looks

- The looks Almanac, High Score, Ledger, Pebble and Showcase line up on every screen. Opened foldables get their own layout, half open the game stands on one half and your library on the other.
- Folding, opening or turning the screen keeps your games and your place.
- The same five looks use one margin and one grid on Windows, Linux, Mac, Steam Deck, iPhone, iPad and LG TVs, and tall covers show whole in square and wide frames.
- Showcase turns to the game you stop at. Its artwork, name and Play button follow the controller, the keyboard, a mouse and a swiped row.
- In all five looks Up leads from any game to Play and on to the navigation, and Down brings you back to the same game.
- Showcase's artwork is sharp on large screens. Nightjar loads it at the size of the window and never blows up a small picture.
- Half open, a game's cover stands clear of its name and Play, and a controller reaches every row, the search and the tabs.
- Folding or opening the screen on a game's page keeps the row you are at in sight.
- With a controller or a keyboard on a tablet or an opened foldable, the button hints no longer cover the games and their names in the five looks.

#### Android

- **Look (Stick)**: small swipes aim in games that ignore the middle of their stick. Set **Skip the game's dead zone** from 0 to 40% in the touch zone's settings. A controller's **Stick dead zone** now goes down to −30%.
- HDR10+ can now be chosen on newer Snapdragon devices with Android 12 or later and an HDR10+ screen: **HDR format › HDR10+ (adds delay)**. It adds up to 10 ms of delay there; **Automatic** keeps the short delay and shows HDR10.
- Audio passthrough can send 5.1 sound to optical and older ARC receivers: choose **Dolby Digital (AC3) for optical or ARC** where your device offers it.
- The game gets quieter while your assistant or navigation speaks.
- Taps, two-finger scrolling and gestures work on the touchpads of more keyboard covers.
- If games on the PC can’t see your controller, the Control Center now says why. On Windows Server, one button gives you a controller type that works. Needs the newest Rubylight on the PC.

#### iPhone, iPad and Apple TV

- The Nightjar widget on iPhone and iPad now works. Before, it crashed each time iOS started it. Thanks to **NickMagic25** (@NickMagic25, [#488](https://github.com/RamazanKara/Rubylight/pull/488)).
- **To the Home Screen and back (iPhone and iPad):** **More → Quick** in the Control Center has a **Home Screen** button, and **Edit Control Center** puts it in the row. Thanks to **JustAnotherPU** (@JustAnotherPU, [#504](https://github.com/RamazanKara/Rubylight/pull/504)).
- **Settings from the Control Center (iPhone and iPad):** **More** has a **Settings** button. It asks first, then leaves the stream and opens Nightjar's settings, while the game keeps running on the PC. Thanks to **JustAnotherPU** (@JustAnotherPU, [#503](https://github.com/RamazanKara/Rubylight/pull/503)).
- **Hide the floating button while you play (iPhone and iPad):** Set **Three-finger tap** or **Four-finger tap** to **Floating Control Center button**, and a tap hides or shows it. The tap also works on Linux and Windows PCs with a touch screen; on Windows, turn off its own three- and four-finger gestures first. Thanks to **JustAnotherPU** (@JustAnotherPU, [#502](https://github.com/RamazanKara/Rubylight/pull/502)).
- On Apple TV, **TV remote mode** steers TV-style apps on the PC with the Siri Remote: arrow keys, Enter, Esc and Space from its buttons. Turn it on for all apps under **Settings › Controller › Remote use**, or for one app in its own settings. Thanks to **Cliwen21** (@cliwen21, [#479](https://github.com/RamazanKara/Rubylight/pull/479)).
- The Apple TV keyboard shows what you type, its Delete and Done keys work on the PC, and it opens for text fields in web pages too. Thanks to **Cliwen21** (@cliwen21, [#477](https://github.com/RamazanKara/Rubylight/pull/477)).
- **Spatial sound** on Mac, iPhone, iPad and Apple TV now also places sounds above you with headphones: Nightjar asks a Rubylight PC for 7.1.4.

#### Windows, Mac, Linux and Steam Deck

- Windows: a stream with HDR turned on now switches the screen's HDR on by itself and puts it back afterwards. You no longer have to turn on **Use HDR** in Windows first. To keep doing it by hand, turn off **Turn on this screen’s HDR for HDR streams** under **Settings → Video → More Video settings**. If the screen stays as it is although HDR is on in Nightjar, turn HDR off and on again there once.
- Windows: moving Nightjar from a screen with HDR on to one without no longer starts an HDR stream there.
- When a stream can't start in HDR, the message says why and offers **Play in SDR** for this one stream.
- Windows: when HDR is on for your screen, HDR streams now start there. On some screens, laptop screens among them, Nightjar refused them and told you to close and open it again, also after you had moved its window to another screen. Move Nightjar to a screen without HDR during an HDR stream, or switch HDR off in Windows, and the stream goes on in SDR with the right colors.
- **Scroll speed (Windows, Linux, Mac, iPhone and iPad):** Set how far the PC scrolls with a mouse wheel or a trackpad, such as an iPad's Magic Keyboard, under **Settings → Mouse & keyboard → More Mouse & keyboard settings**. Thanks to **Randy Kim** (@rhkim1292, [#494](https://github.com/RamazanKara/Rubylight/pull/494)).
- Choose what the Compact performance overlay shows: frame rate, decode time, bitrate, round trip and frame loss, and the PC's CPU and GPU. Set **Performance overlay** to **Compact** and find **Visible metrics** under **Settings → Streaming → More Streaming settings**, or in the Control Center during a stream.
- With **Mute in background** on, Nightjar lets go of your headphones two seconds after you switch to another window. A headset connected to two devices can then play the other one, and the stream's sound is back as soon as you return.

#### LG TVs

- New for rooted LG TVs: **Nightjar Root**, an app of its own beside the ordinary Nightjar. With **TV game mode**, the TV switches to its Game picture and sound for each stream and back to your own settings afterwards. You find it in the same Homebrew Channel repository as Nightjar, or as the `.ipk` ending in `_arm-rooted.ipk`. Thanks to **Kamil Postrożny** (@KamilPostrozny, [#468](https://github.com/RamazanKara/Rubylight/pull/468)).
- **Nightjar Root** also gives high bitrates more room, so a burst is less likely to lose packets, and makes it less likely that the TV closes Nightjar when its memory runs low. This and TV game mode are on from the start, and **Settings → Streaming → Rooted TV** turns them off. Thanks to **Kamil Postrożny** (@KamilPostrozny, [#472](https://github.com/RamazanKara/Rubylight/pull/472)).

### Fixes

- Getting a game's info from Steam no longer replaces what IGDB knew: ratings and play times stay, and with your IGDB key you can go back to IGDB at any time. If IGDB doesn't accept your key, the game's page now tells you.
- **Remote wake relay:** the device at home that wakes your PC now puts far less load on your router. If the router keeps devices on mobile data from reaching it, Nightjar says so and tells you what can help.

#### Android and Android TV

- **Dual screen mode** uses the lower screen of handhelds with two screens, also on models like the AYN Thor where it stayed dark until now. A connected TV or monitor is still left alone. Thanks to **BorkforceOne** (@BorkforceOne, [#539](https://github.com/RamazanKara/nightjar/issues/539)).
- **Split screen on a foldable:** open or close it while you play, and both games take the size of the screen in front of you.
- When the game window you stream closes on the PC, the stream page says so and what to do.
- Split screen on a tablet, phone or foldable held upright: each game now has the shape of its half. Before, it was a thin strip with a lot of black around it. Turn the device while you play and both games follow.
- Turning off the stream's sound no longer reads **Stream struggling** in the Control Center. Its light now follows the connection and the picture alone. When those really get weak, you see it there, with **Use Auto bitrate** beside it.
- On TVs and Fire TV sticks with a MediaTek chip, Dolby Vision no longer stays black or falls back to SDR on Android 7 to 11.
- Screens at 59.94 or 119.88 Hz now count as 60 and 120 Hz, so 60 and 120 fps run evenly and **Battery-saving refresh rate** finds the lower one.
- Split screen keeps running when the screen’s color mode, the font weight or the system’s form of address changes.
- If **4:4:4 full color** stops working while you are in another app, the stream carries on in 4:2:0 when you come back.
- A picture that stalls while you are in another app no longer costs you **Direct to screen** or the decoder’s low-latency mode afterwards.
- An imported **Custom GPU driver** stays selected when Android or a task manager ends Nightjar in the middle of a stream.
- With HDR turned on, a TV on Android 14 or later switches to a mode that shows it, at a lower refresh rate if need be. HDR also starts when only the TV's menu runs without it.
- More devices play HDR when you turn it on.
- **Newer TVs with a MediaTek chip** get Nightjar's help for an even picture from the first second of every stream. Before, it came about six seconds in, and the same game could run smoothly in one stream and unevenly in the next ([#379](https://github.com/RamazanKara/nightjar/issues/379)).
- Other TVs that need this help get it from the first second too, once it has helped twice. It now also works above the refresh rate the TV reports and after a change of frame rate or frame pacing.
- HEVC from a PC with an Intel Arc card shows a picture, also if the PC’s Rubylight is older.
- A second controller you connect while the first one is in use stays connected and keeps its type.
- Controllers on the USB driver stop vibrating when you open the menu or leave the stream, also with vibration made from sound.
- A connected Bluetooth controller no longer freezes some phones and tablets for seconds. The PC no longer sees its battery level.
- An 8BitDo receiver that shows up as a Switch controller after docking or undocking gets time to change to its Xbox mode, so analog triggers can work. Turn on **USB controller driver** and **USB Switch Pro driver** for it.
- Sticks of more Switch Pro controllers rest in the middle over USB.
- On Android 14 and newer, Back leaves Add PC, the QR code scan, stream profiles and other pages again.
- "Speakers only" now asks once whether it may show its notification on Android 13 and later. On a new installation the notification and its Stop button were missing. If you say no, the sound still plays, and "Stop playback" in the PC's menu ends it.
- On Android and LG TVs, a PC that was only found on the network now leaves the list after 30 days on which Nightjar looked for it in the PC's network and got no answer. PCs you paired, added by hand, named or changed a setting for stay. Thanks to **harleybong** (@harleybong, [#531](https://github.com/RamazanKara/nightjar/pull/531)).
- The statistics show the real decode time on Snapdragon devices, where the average said 0 ms.
- The connection check no longer blames your device's decoder for a short Wi-Fi burst.
- Long labels stay inside small on-screen buttons.
- **Show details** in error messages is easy to read in the light design, and on a TV you see when it is selected.
- Waking a PC from away also works from mobile networks that only offer IPv6.
- After every beta, Nightjar checks this device's video decoder again instead of using results from the version before.

#### iPhone, iPad, Apple TV and Mac

- iPhone Duo: HDR pictures now use all the brightness the screen has at the moment. Before, they stayed at what it had when Nightjar started, so white was darker and highlights were flat.
- When the PC has no picture to send, the Control Center now reads **Stream struggling** instead of what it measured before, and doesn't offer **Use Auto bitrate**, which can't bring the picture back.
- On a Mac, a game's DualSense haptics over Bluetooth run on without breaks instead of arriving as separate pulses, as long as the controller's own speaker is silent.
- Two-finger scrolling on iPhone and iPad runs on after a flick, about as far as a page on the device. A touch, a click or a key stops it. In a game that holds the pointer it ends with your fingers.
- From Nightjar on a Mac to a Mac, a trackpad scrolls the page as far as your fingers go, instead of three times as far. Needs this version's Rubylight on the other Mac.
- When Nightjar fills the iPad's own screen, streams at the display's resolution now ask for the screen's exact pixel size, also with Display Zoom set to More Space. Before, the picture could come out slightly larger than the screen. Thanks to **NickMagic25** (@NickMagic25, [#480](https://github.com/RamazanKara/Rubylight/pull/480)).
- HDR in AV1 no longer stays black on Apple devices when the PC sends each picture in two parts.
- iPhone, iPad and Apple TV connect to PCs that the network offers over a local IPv6 address only.
- **More Mouse & keyboard settings (iPhone, iPad and PCs with a touch screen):** The row that opens the rest of the section is there again, instead of showing only while a finger scrolled the page. Thanks to **Randy Kim** (@rhkim1292, [#493](https://github.com/RamazanKara/Rubylight/pull/493)).
- iPhone and iPad no longer keep vibrating after you pause, open the menu, connect a controller, lose the connection or turn Vibration off. The phone now also follows how strong you set Vibration.

#### Windows, Linux and Steam Deck

- Linux: when Nightjar is killed or crashes while your PC has your wheel, the wheel works on this computer again as soon as you start Nightjar. Before, you had to end another stream or plug it in again.
- Linux: a USB device that is several things at once, such as a wheel with a serial port, works completely again on this computer after the stream. Before, a part of it could stay off until you plugged it in again.
- Windows: the picture of a webcam your PC uses waits until the camera is ready for it, and starts again when the camera's video breaks off.
- Windows: when you turn HDR off in Windows during an HDR stream, or move Nightjar to another screen first, the menu and the statistics no longer stay too bright until the stream ends, and screenshots look like the picture.
- An 8-bit picture on a screen with HDR on is no longer too bright and washed out with FSR or SGSR.
- Windows: highlights stay bright with software decoding when Windows' SDR brightness slider is above what the screen says it can show.
- When the PC has no picture to send, the Control Center now reads **Stream struggling** instead of what it measured before, and doesn't offer **Use Auto bitrate**, which can't bring the picture back.
- With the Control Center open, the PC's mouse pointer no longer shows as a second one in the picture. That was so on Mac, too.
- The triggers of an Xbox One or Xbox Series controller on a Windows computer now vibrate when the game on the PC asks for it.
- Closing Steam's menu with B in Game Mode no longer presses B on the PC. What you hold while Steam has the controller counts once you press it again.
- **BenQ GR10 dock VRR recovery** for the Steam Deck is gone from the settings. If variable refresh rate is missing after waking the Deck, unplug the dock and plug it in again: that does the same.
- With Beta releases on and no beta for your device, Nightjar now offers the latest full version.
- Turning **Beta releases** off again takes the offered beta away at once.
- On Windows, `choco upgrade` leaves a newer beta alone, and the full version still replaces its own betas.

#### LG TVs

- When the PC has no picture to send, the Control Center now reads **Stream struggling** instead of what it measured before, and doesn't offer **Use Auto bitrate**, which can't bring the picture back.
- The Magic Remote moves the PC's pointer again on newer LG TVs.
- With a USB mouse in **Captured** mode, newer LG TVs no longer show their own pointer over the picture when you move it.
- On LG TVs, controllers rest while the Control Center is open. Back in the game, they go on with what the game wants by then.
- On LG TVs, Display phase lock stays on through short pauses of the TV. Before, it could switch itself off for the rest of the stream. Thanks to **Kamil Postrożny** (@KamilPostrozny, [#489](https://github.com/RamazanKara/Rubylight/pull/489)).
- LG TVs find PCs on the home network more reliably: every address a PC announces is tried, the most likely first. Before, the TV picked one of them by chance.

## New in 8.3.0

**Nightjar 8.3.0 checks your connection while you choose a game, so Auto can start with a bitrate that fits, and it can wear five new looks.** You also choose what’s on the first page of the Control Center, put the on-screen controls below the picture, and get four extra buttons on the outer screen of a foldable. Update Rubylight on the PC too: it now also runs on a Mac.

### Thank you!

Thanks to **NickMagic25** (@NickMagic25), who made the help for Steam Controller access on the Mac ([#441](https://github.com/RamazanKara/Rubylight/pull/441)) and reported what happens after an update ([#508](https://github.com/RamazanKara/nightjar/issues/508)).

Thanks to **Kamil Postrożny** (@KamilPostrozny), who made LG TVs better four times: the picture timing option ([#455](https://github.com/RamazanKara/Rubylight/pull/455), [#483](https://github.com/RamazanKara/Rubylight/pull/483)), the detailed stream statistics ([#470](https://github.com/RamazanKara/Rubylight/pull/470)), a controller mouse that moves smoothly ([#471](https://github.com/RamazanKara/Rubylight/pull/471)) and HDR calibration on the TV itself ([#473](https://github.com/RamazanKara/Rubylight/pull/473)).

Thanks to [@nickcst](https://github.com/RamazanKara/nightjar/issues/491), [@isair](https://github.com/RamazanKara/nightjar/issues/503), [@Senescento and @jazzyr85](https://github.com/RamazanKara/nightjar/issues/446), [@drauziooppenheimer](https://github.com/RamazanKara/nightjar/issues/379), [@joseluisametller](https://github.com/RamazanKara/nightjar/issues/521), [@GBry](https://github.com/RamazanKara/nightjar/issues/460), [@ObsoleteSavior](https://github.com/RamazanKara/nightjar/issues/471), [@rhkim1292](https://github.com/RamazanKara/nightjar/issues/487), [@razz2234](https://github.com/RamazanKara/nightjar/issues/497), [@vincentbobi-boop](https://github.com/RamazanKara/nightjar/issues/510) and [@stalingodmode](https://github.com/RamazanKara/nightjar/issues/518) for their reports and ideas.

The PC side has its first Mac host, written by [**Karan Misra**](https://github.com/kidoman) (@kidoman, [#397](https://github.com/RamazanKara/Rubylight/pull/397)).

Thanks to **freender** (@freender) for the idea behind the look **Showcase**: one game that fills the screen, one big Play button and a row of games below ([#507](https://github.com/RamazanKara/nightjar/issues/507)).

Thanks to [@SirvanD](https://github.com/RamazanKara/nightjar/issues/517), who like razz2234 asked for a Control Center you arrange yourself, and to [@Lropss](https://github.com/RamazanKara/nightjar/issues/522) for spotting that the quick settings showed the wrong resolution.

Thanks to **Slowie** (@dwojc6), who brought 120 Hz to Apple TV ([#474](https://github.com/RamazanKara/Rubylight/pull/474)).

Thanks to **cliwen21** (@cliwen21), whose fix keeps Home at one size on Apple TV ([#475](https://github.com/RamazanKara/Rubylight/pull/475)).

### A new version every week

- **Weekly, for everyone.** From now on, Nightjar and Rubylight get a new version every week. You no longer wait long for a fix.
- **Daily, for the curious.** Beta releases come out every day with the newest features and fixes. Expect a rough edge now and then: they’re made for experienced players who don’t mind one. Turn on **Settings → App → Beta releases**, and Nightjar offers them to you. Turn it off, and you go on with the next weekly version. You find the switch in every copy that updates itself. Copies from Google Play, Flatpak and other stores stay with full versions. Rubylight has the same switch.

### What’s new

- **Your connection is checked before you press Play.** While you choose a game at home, Nightjar finds out how much your connection can carry. With **Auto**, even the first stream then starts with a bitrate that fits, and climbs as far as the network allows. On a simulated 9 Mbit/s line, the picture stood still for 0.19 seconds over the whole start instead of 1.07. Update Rubylight too.
- **Five new looks.** Open **Settings → Plugins** and give Nightjar another face: **Showcase** with one game and one big Play button, **Pebble** with soft colors and round covers, **High Score** like an arcade at night, **Ledger** with your library as one quick list, or **Almanac** with everything about a game on one page. Try a look first, then keep it or go back. Hold **Settings** for a second to return to Nightjar’s own look. On iPhone, iPad and Apple TV, the page is called **Looks**. On Android, you need Android 11 or newer.
- **Make a look of your own.** A look is one small text file. [The guide](https://github.com/RamazanKara/Rubylight/blob/main/client/plugins/README.md) shows how to change one and send it in. The ones we accept come with Nightjar for everybody.
- **Controls below the picture.** Keep the whole game in view on Android, iPhone and iPad: the picture moves up, and the on-screen controls get the space below it with a layout of their own. The picture fills the screen again when a controller takes over.
- **Your actions in the Control Center.** Put up to seven of them on the first page, or switch to a compact panel: **More → Quick → Edit Control Center** ([#517](https://github.com/RamazanKara/nightjar/issues/517), [#519](https://github.com/RamazanKara/nightjar/issues/519)).
- **Playnite Fullscreen on your home screen.** It gets its own tile when Rubylight finds Playnite on the PC. Choose **Open when Nightjar starts** in its menu to go straight to your games.
- **The privacy curtain shows what it covers.** You see how many of the PC’s monitors are covered, and Nightjar warns you if that changes.
- **Smaller packets for difficult networks.** If a network keeps losing pictures, Stream Doctor can reconnect with smaller packets. It remembers what helped for that PC and network, and you can undo it.

#### Android

- **Foldables: four more buttons on the outer screen.** While you play on the inside, your fingers reach four buttons on the back. Choose them under **Controller → Cover controls**. Using both screens can need more battery.
- **Turn the tablet, and the PC’s display turns along.** With **Automatic** orientation and the display at your screen’s resolution, the virtual display follows. If the PC or the tablet can’t do that during a stream, Nightjar reconnects for a moment ([#510](https://github.com/RamazanKara/nightjar/issues/510)).
- **The whole width of an unfolded phone.** **Fit** uses it for widescreen streams. **Safe fit** keeps the picture clear of the camera.
- **Smooth over lost frames, now in HDR10** on more devices. It can use more power and takes the place of upscaling and Dolby Vision.
- **Android 17: keyboard touchpads keep their gestures** while the mouse is captured, with tap to click, dragging and scrolling.

#### Computers and LG TVs

- **Steam Deck and Steam Machine: keep the Steam buttons for yourself.** Turn on **Settings → Controller → Keep Steam buttons on this device**, and Steam and Quick Access stay with your device ([#471](https://github.com/RamazanKara/nightjar/issues/471)).
- **Who reads the Steam Controller from 2026?** **Settings → Controller → Read Steam Controller (2026) directly** lets you choose between Nightjar and Steam. **Automatic** works as before.
- **Quick wheel on Start or Guide.** Turn on **Hold Start radial wheel**, then choose the button under **Radial wheel button**. A short press still goes to the PC.
- **Sound a little sooner, or steadier.** On Windows, and on Linux with PipeWire, **Settings → Audio → Sound output delay** can bring the sound about 5 ms sooner (**Short**), or help if it crackles (**Normal**).
- **Linux desktops with AMD graphics: steady clocks.** **Settings → Expert → AMD stable clocks** can shorten the decode time of HEVC streams in 1440p and 4K at 60 fps. It uses more power. AMD settings only show with an AMD card.
- **Mac: help when a Steam Controller stops working after an update.** Nightjar shows how to give it access again. You find the help any time under **Settings → Controller → Steam Controller access** ([#508](https://github.com/RamazanKara/nightjar/issues/508)). Thanks to **NickMagic25** (@NickMagic25, [#441](https://github.com/RamazanKara/Rubylight/pull/441)).
- **LG TVs: Display phase lock.** Turn it on under **Settings → Display & image**, and compatible PCs send each picture in time with your TV. It’s off at first, because it’s extra work for the TV. Thanks to **Kamil Postrożny** (@KamilPostrozny, [#455](https://github.com/RamazanKara/Rubylight/pull/455)). It also works on TVs that report their refresh rate in another way. Thanks to **Kamil Postrożny** (@KamilPostrozny, [#483](https://github.com/RamazanKara/Rubylight/pull/483)).
- **LG TVs: a smoother mouse with the controller.** It follows small stick movements and updates up to 250 times a second. Thanks to **Kamil Postrożny** (@KamilPostrozny, [#471](https://github.com/RamazanKara/Rubylight/pull/471)).
- **LG TVs: see where a delay comes from.** The statistics show how long pictures take to reach the TV’s player, and compatible PCs add their own times. Thanks to **Kamil Postrożny** (@KamilPostrozny, [#470](https://github.com/RamazanKara/Rubylight/pull/470)).
- **LG TVs: HDR that fits your TV.** On webOS 5 or later, **Settings → Video → HDR display calibration** shows its test pictures in HDR, so games on a compatible PC can match how dark and bright your TV gets. If the TV can’t show them in HDR, you see a preview. Thanks to **Kamil Postrożny** (@KamilPostrozny, [#473](https://github.com/RamazanKara/Rubylight/pull/473)).
- **LG TVs: start right in a game.** Nightjar can open your last game or one you choose. Press Back during the three-second countdown to cancel.

- **Apple TV: 120 Hz.** Play in 1080p or 1440p at 120 fps when your TV has that mode. Pick the new preset under **Settings → Video**. The TV may go black for a moment as it switches, and gets its earlier mode back when you leave the stream. A future tvOS update can take 120 Hz away. Thanks to **Slowie** (@dwojc6, [#474](https://github.com/RamazanKara/Rubylight/pull/474)).

### Smoother and faster

- **Touch aiming without an edge.** Look (Mouse), aiming by dragging and mouse gyro keep turning when your finger or the pointer reaches the edge of the screen. New layouts use exactly the sensitivity you set, and your old ones keep theirs.
- **Fast swipes turn farther.** In **Look (Stick)** on Android, a quick swipe turns more, and the stick comes to rest sooner ([#497](https://github.com/RamazanKara/nightjar/issues/497)).
- **60 fps, steadier on fast screens.** On Android, **Balanced** gives each picture its place on a 120 Hz screen in advance, so motion can be more even.
- **Frame Warp without jumps.** It stays smooth when camera updates go missing or the game changes its sensitivity, and tears less with the fastest setting.
- **A device that stays cooler.** When Android slows your device down because of heat, Nightjar pauses frame generation until it has cooled. With **Thermal protection** on and the bitrate on Auto, it can also ask a compatible PC for less. Apple and Linux devices can lower the quality in the heat, too.
- **Less data in the background.** When you switch to another app on Android, a stream with a fixed bitrate uses less data and asks for your bitrate again as soon as you return. The PC needs live bitrate changes, as Rubylight has them ([#460](https://github.com/RamazanKara/nightjar/issues/460)).
- **Fewer freezes on busy Wi-Fi.** Nightjar tells Rubylight when pictures start arriving late, so the PC can slow down before the picture stops.
- **Copying doesn’t get in the way.** Touch and requests for a fresh picture get through while a large image is on its way, and a new copy no longer waits for an older one.
- **Sound without holes on Android.** Stereo and surround cover short gaps in the network and fade out softly in longer ones. For surround, you need Android 12L or newer.
- **Sound catches up sooner** after several packets were lost, and Dolby Digital starts sooner when you connect or reconnect.
- **Android: ready a little sooner.** Starting a game skips a second download of your game list, and your input works a moment earlier.

#### Computers, iPhone, iPad, Apple TV and LG TVs

- **Windows: move the window, and the game keeps running.** While a window was dragged or resized, the picture used to stand still. In our measurements, the longest pause went from 1,912 to 27 ms.
- **Windows: a short hiccup doesn’t leave a delay behind.** In a window, or with VRR off and V-Sync on, Nightjar can take back the extra refresh. In our measurements, four of four corrections saved one refresh at a fixed 120 Hz.
- **Computers: no waiting for the video check.** Nightjar checks what your computer can decode while you browse your games.
- **Linux with Wayland: the next picture is drawn a touch sooner.**
- **Small computers: less delay without a video chip.** If you choose H.264 and the processor decodes it on its own, the PC now splits each picture across up to four cores. It costs a little bitrate ([#503](https://github.com/RamazanKara/nightjar/issues/503)).
- **Mac, iPhone, iPad and Apple TV: less work for the same picture.** Nightjar no longer draws pictures the screen has no time to show, and does less while its window is hidden, minimized or in the background.
- **LG TVs: a bitrate that leaves room on the cable.** Automatic no longer fills a wired connection to the brim, also at 4K and 120 Hz ([#491](https://github.com/RamazanKara/nightjar/issues/491)).
- **More memory for the stream.** On iPhone, iPad, LG TVs and small computers, game covers make room while you play.
- **iPhone and iPad: game sound keeps playing when you turn the microphone on or off.** It also comes back right away when you return to Nightjar.

### Fixes

- **Picture and sound keep going after a damaged packet arrives.** If the stream does lose its place, it finds its way back by itself in a moment.
- **Dolby Vision: the whole picture flickers in brightness.** With Rubylight 8.3.0 on the PC, small highlights are far less likely to cause that, so update the PC too ([#521](https://github.com/RamazanKara/nightjar/issues/521)).
- **The game list doesn’t load, although the PC is on.** Nightjar tries another address of the same PC that it already trusts. The address you chose stays.
- **HEVC with HDR is missing.** It stays available when only the PC’s 8-bit check failed ([Rubylight #459](https://github.com/RamazanKara/Rubylight/issues/459)).
- **Quick settings show the wrong resolution.** **Screen** now names what your next stream really asks for, also with a size or frame rate of your own ([#522](https://github.com/RamazanKara/nightjar/issues/522)).
- **Quit game does nothing because another device started the game.** Nightjar now shows it only where your device can quit the game.
- **A controller that doesn’t work, and no reason why.** Nightjar now tells you whether Rubylight needs administrator rights, the controller driver needs repair or reconnecting may help.
- **A bitrate far too high when PyroWave isn’t available.** Other codecs start with a normal one ([#518](https://github.com/RamazanKara/nightjar/issues/518)).

#### Android

- **HEVC freezes on some TVs.** Nightjar no longer fills a decoder that has few places with pictures for later, and gives slow ones more time between two attempts to recover.
- **Stream Doctor blames the PC for the wrong things.** It stays quiet about a PC that delivers every picture, and names the decoder when that one is too slow.
- **Settings are empty after you turn a tablet or resize the window.**
- **The connection message of a game shortcut can’t be read** when Nightjar is dark and the phone is light.
- **HDR looks washed out on Sony TVs with Android 9.** Nightjar no longer triggers the TV’s own switch to game mode. For the lowest delay, set the TV’s picture mode to **Game** yourself ([#487](https://github.com/RamazanKara/nightjar/issues/487)).
- **Games without HDR look too dark** when a 10-bit 4:4:4 stream keeps HDR on. They have their normal brightness now.
- **8BitDo Pro 3: its receiver isn’t recognized as an Xbox controller.** Nightjar now knows more of these receivers, even when Android only sees a keyboard. If you don’t want Android to offer Nightjar for them, turn off **USB controller driver** ([#446](https://github.com/RamazanKara/nightjar/issues/446)).
- **Judder on TVs that report a lower refresh rate than the stream has.** Nightjar now tries to get the TV’s timing reports going again ([#379](https://github.com/RamazanKara/nightjar/issues/379)).
- **Settings → App → Language opens the TV’s own list of languages** on some Android TVs. Nightjar now shows its own list there.
- **Surround stays stereo** after the TV changes its mode again, or while a receiver is still waking up.
- **Choosing a picture ends the stream.** On Android 10 to 13, Nightjar warns you first if that would happen.
- **Changing several settings, one page at a time.** The Control Center now stays on its page.
- **Send system keys leads nowhere.** The version from GitHub now opens the right page of the Accessibility settings.

#### Computers, iPhone, iPad, Apple TV and LG TVs

- **Text looks soft at its original size.** Text and fine lines stay sharp now, also in 1080p.
- **Dark gradients show steps.** They look smoother in 10-bit streams on Linux and Apple devices, and MetalFX places the edges of colors more accurately.
- **Linux: 10-bit streams without HDR look far too bright** when the graphics card can’t hand its pictures straight to the screen. Their colors are right now.
- **Work windows stay black after the graphics driver restarts.** On Windows and Linux, they get their picture back.
- **Linux: HDR is gone after the graphics driver restarts.** It comes back with the stream. If the screen can only show SDR then, Nightjar says so.
- **Split Screen: the second side ignores a new screen.** Both sides adapt when you move the window or turn HDR on or off.
- **Mac: variable refresh rate stays off after one hitch.** It now comes back during the stream.
- **Apple TV: Home jumps between two sizes** while you move around with the remote. It keeps one size now. Thanks to **cliwen21** (@cliwen21, [#475](https://github.com/RamazanKara/Rubylight/pull/475)).
- **Apple TV shows Wi-Fi although a cable is connected.**
- **LG TVs: HDR turns on although the player can only show SDR.** Automatic HDR checks the TV first.
- **LG TVs: the pointer comes back over the game.** On newer models, Nightjar asks the TV to hide it again.
- **LG TVs: Nightjar keeps working behind other apps.** It stops checking your PCs and drawing until you return.
- **Older LG TVs: the sound stays late after one interruption.** The delay goes away again once the network settles, and short gaps fade softly.

<details><summary>Under the hood</summary>

- On Xiaomi devices with an XRing chip, enter `nightjar.xring-hevc=1` in **Custom decoder flags** to try faster HEVC decoding. Compare the times under **Video codec**, and clear the flag if the picture suffers or the device runs hot.
- The connection check sends test data for about a quarter of a second. While you choose a game, it only runs in your home network and never over mobile data.
- The statistics no longer count a picture as shown when a decoder only repeats its time.
- The stream check uses less memory and time on Android, Android 14 and later skip screen measurements nothing needs, and Work looks for updates less often while the picture is still.
- With an updated PC, Nightjar hears about guests instead of asking every two seconds.
- LG TVs keep repairing the picture while they wait for a new one from the PC.
- On Mac, iPhone and iPad, a 4:4:4 stream gives its memory back when it ends.
- A PC you remove on Android takes its learned sound setting with it.
- Problem reports list which USB devices were connected and disconnected.

</details>

## New in 8.2.1

**Nightjar 8.2.1 is a smaller release after 8.2.0's big one: sound that starts right on networks with short pauses, surround that comes back after the TV changes its mode, PCs you can hide, Wi-Fi-aware streaming on LG TVs, and many fixes for Android, Apple TV, iPhone, Mac and Linux.**

### Thank you!

Hide PCs you never stream from. Thanks to **donny110** (@donny110, https://github.com/RamazanKara/Rubylight/pull/451).

On LG TVs, compatible PCs pace video for Wi-Fi or the wired connection, and large key frames can use stronger loss recovery on webOS 5 and later. Thanks to **Kamil Postrożny** (@KamilPostrozny, https://github.com/RamazanKara/Rubylight/pull/457).

A DualSense on USB plays the controller speaker's sound from Vibepollo hosts on Android. Thanks to **mightymietz** (@mightymietz, https://github.com/RamazanKara/Rubylight/pull/423).

Chinese text shows on iPhone, iPad and Apple TV. Thanks to **Cliwen21** (@cliwen21, https://github.com/RamazanKara/Rubylight/pull/449).
On Apple TV, the remote's focus stays in place in Settings. Thanks to **Cliwen21** (@cliwen21, https://github.com/RamazanKara/Rubylight/pull/452).
On an open iPhone Duo, Settings follow a controller's or keyboard's focus. Thanks to **Cliwen21** (@cliwen21, https://github.com/RamazanKara/Rubylight/pull/456).

Thanks to [@c7r4x](https://github.com/RamazanKara/Rubylight/issues/394) for one surround recording after another until the cause showed, [@yangzz05](https://github.com/RamazanKara/nightjar/issues/513) for measuring how long the sound buffer needs on each device and for [reporting the missing Chinese font](https://github.com/RamazanKara/nightjar/issues/514), and [@Nussbutter](https://github.com/RamazanKara/nightjar/issues/499) and [@nickcst](https://github.com/RamazanKara/nightjar/issues/491) for reporting the second pointer on LG TVs.

### What’s new

- **Sound that starts right.** On networks with regular short pauses, the sound could crackle for the first minutes of every stream while the automatic sound buffer grew. On computers, Apple devices and Android, Nightjar now remembers the size that worked for each PC, sound output and kind of network and starts the next stream with it.
- **Hide PCs you never stream from,** paired or just discovered. **Show hidden** brings them back without pairing again. Thanks to **donny110** (@donny110, https://github.com/RamazanKara/Rubylight/pull/451).
- **LG TVs: video paced for your connection.** Compatible PCs can pace video for Wi-Fi or the wired connection, including USB Ethernet adapters. Large key frames can use stronger loss recovery on webOS 5 and later. To choose adaptive error correction, enable **Show debug settings** and open **Debug → Error correction (FEC)**. Thanks to **Kamil Postrożny** (@KamilPostrozny, https://github.com/RamazanKara/Rubylight/pull/457).
- **Controller speaker from more PCs.** On Android, a DualSense on USB plays the controller speaker's sound from Vibepollo hosts when **USB DualSense driver** and **USB DualSense audio and haptics** are on. Thanks to **mightymietz** (@mightymietz, https://github.com/RamazanKara/Rubylight/pull/423).
- **HDR that looks dim on Android 14 and later.** Try **HDR window color mode** in **Settings → Expert → More settings**, under **Compatibility**. Problem reports now include HDR and calibration details.

### Fixes

- **Copied spreadsheet cells arrive as a picture.** They arrive as text again with **Send clipboard** and **Get clipboard**.
- **A frame rate changed during a stream looks uneven later.** When the video decoder had to restart, each picture could be held too long or too short until the stream ended.
- **The Diagnostics entry on the Hold Start wheel does nothing.** It opens its page.

#### Android

- **A surround receiver shows stereo,** or switches from surround to stereo seconds after a stream started. Android left the sound on its stereo output when HDMI came back from a change of the TV's display mode. Nightjar now asks for the surround output again.
- **Wrong or uneven HDR brightness.** Nightjar checks the HDR colors in Vulkan and switches to standard playback if the wrong color space persists; features such as **Smooth over lost frames** pause for that stream. Fixed inconsistent brightness when the PC leaves out an HDR light level, **Maximize screen brightness in HDR** raising the brightness before an HDR picture arrives, and a missing warning when HDR calibration can only show an SDR preview.
- **Undo doesn't bring back Keep my bitrate.** It does after you switch **Auto** on and back off, even when the bitrate stays the same.
- **A custom frame-rate flag is gone after changing the stream's FPS.** It stays when the decoder restarts.
- **“virtual_display_mode” in the list of what your PC has set for a game.** It says **Virtual display** again.

#### iPhone, iPad, Apple TV and Mac

- **Chinese text shows as empty boxes** on iPhone, iPad and Apple TV. A collection's name also shows its letters in every interface language. Thanks to **Cliwen21** (@cliwen21, https://github.com/RamazanKara/Rubylight/pull/449).
- **Apple TV: the focus jumps in Settings.** Left goes from any row to the list of sections, and the focus stays where you left it. Thanks to **Cliwen21** (@cliwen21, https://github.com/RamazanKara/Rubylight/pull/452).
- **Open iPhone Duo: the focus leaves the screen in Settings.** The page follows a controller's or keyboard's focus. Thanks to **Cliwen21** (@cliwen21, https://github.com/RamazanKara/Rubylight/pull/456).
- **Apple TV: the TV stays in the stream's HDR or frame-rate mode** when a stream or the HDR calibration ends after you switched to another app.
- **Apple TV: the TV goes dark at every step** through the frame rates in the Control Center. The TV follows once the new rate is applied.
- **Mac: a PC on Nightjar's built-in Tailscale looks offline** or fails to connect now and then although it is reachable.

#### Linux and LG TVs

- **Linux: a thin line of wrong color at the bottom of some videos** with the native Vulkan decoder. Vulkan playback also uses less GPU memory in longer streams.
- **webOS 24 and later: the LG pointer stays in the middle of the picture** beside the PC's pointer. Nightjar asks the TV to hide it after switching mouse modes and when the pointer returns to the stream.

<details><summary>Under the hood</summary>

The rule for what a copy goes as is shared by the desktop and Android apps. Android's inactive Vulkan probes and a second count of the same latency are gone. The route timeline in Android's problem reports names an HDMI device that was replaced.

</details>

## New in 8.2.0

**Nightjar 8.2.0 is a landmark release across every screen — introducing the redesigned Control Center across all platforms, live interactive Controller and Stream settings, 16-step timed macros, launch-time monitor picking, automatic HDMI display profiles, Siri & Shortcuts on iPhone and iPad, direct Tailscale pairing, major Apple and LG webOS performance upgrades, and much smaller Android downloads.** Update both Nightjar and Rubylight together to keep direct internet punching and Remote wake relay working over OpenDHT; local network, IPv6, forwarded ports, Tailscale and ZeroTier keep working across versions.

### Thank you!

Welcome to **JustAnotherPU** for their first contributions and to **Kamil Postrożny** for his first code contributions!

On iPhone and iPad, Siri, Spotlight and the Shortcuts app can continue your last game, show your games or show your PCs — just say "Continue my last game in Nightjar". Thanks to **JustAnotherPU** (@JustAnotherPU, https://github.com/RamazanKara/Rubylight/pull/447).
On iPhone and iPad, lower **HDR white level** if HDR looks too dark while keeping the default at 203 nits. Thanks to **JustAnotherPU** (@JustAnotherPU, https://github.com/RamazanKara/Rubylight/pull/444).

On LG webOS 5+ TVs, 5.1 surround negotiates coupled Opus passthrough instead of software re-encoding. Thanks to **Kamil Postrożny** (@KamilPostrozny, [#500](https://github.com/RamazanKara/nightjar/pull/500)).
On LG webOS 5+ TVs, video and audio submit straight to NDL from the receive threads. Thanks to **Kamil Postrożny** (@KamilPostrozny, [#501](https://github.com/RamazanKara/nightjar/pull/501)).
On webOS, HEVC requests a single reference frame for lower high-refresh delay. Thanks to **Kamil Postrożny** (@KamilPostrozny, [#502](https://github.com/RamazanKara/nightjar/pull/502)).
On webOS, repeated key-frame retries wait 1.5 s to let the TV drain its buffer. Thanks to **Kamil Postrożny** (@KamilPostrozny, [#504](https://github.com/RamazanKara/nightjar/pull/504)).
On supported webOS TVs, Nightjar lets the TV skip stale frames when video backs up. Thanks to **Kamil Postrożny** (@KamilPostrozny, https://github.com/RamazanKara/Rubylight/pull/448).

Apple TV Top Shelf now shows up to 12 recently played games on the Home Screen. Thanks to **Michael** (@freender, https://github.com/RamazanKara/Rubylight/pull/435) and **NickMagic25** (@NickMagic25, https://github.com/RamazanKara/Rubylight/pull/435).
On iPhone, taps in the launcher can be felt with subtle haptics. Thanks to **freender** (@freender, https://github.com/RamazanKara/Rubylight/pull/426).
New shortcut focus rings and arrow glyphs now show whole. Thanks to **freender** (@freender, https://github.com/RamazanKara/Rubylight/pull/430).

On macOS, a Steam Controller on its wireless Puck counts once instead of twice. Thanks to **NickMagic25** (@NickMagic25, https://github.com/RamazanKara/Rubylight/pull/436).
Fixed the Mac app icon appearing as coloured static at small sizes in System Settings. Thanks to **NickMagic25** (@NickMagic25, https://github.com/RamazanKara/Rubylight/pull/442).
Fixed the iPhone Duo split-screen sidebar covering the page beside another app. Thanks to **NickMagic25** (@NickMagic25, https://github.com/RamazanKara/Rubylight/pull/443).

Stream & device diagnostics adds a **Picture check** explaining scaling and 4:4:4. Thanks to **eve-ai-dev** (@Heeervas, https://github.com/RamazanKara/Rubylight/pull/427).
**Desktop text** adds a dedicated reading and work preset alongside **Native**. Thanks to **eve-ai-dev** (@Heeervas, https://github.com/RamazanKara/Rubylight/pull/428).

On macOS, mouse buttons mapped to Mission Control, Application windows or Show Desktop stay with the Mac during a stream. Thanks to **Jason** (@jtsorlinis, https://github.com/RamazanKara/Rubylight/pull/437).

Thanks to [@Nicodark284](https://github.com/RamazanKara/nightjar/issues/472) for tracing webOS 4.4 decoder freezes, [@Li-es](https://github.com/RamazanKara/nightjar/issues/498) for requesting automatic HDMI display profile switching, [@isair](https://github.com/RamazanKara/nightjar/issues/503) for reporting Raspberry Pi 5 desktop HEVC decoding, [@razz2234](https://github.com/RamazanKara/nightjar/issues/497) for reporting touch Look-stick and mouse-look responsiveness, [@Nussbutter](https://github.com/RamazanKara/nightjar/issues/499) for reporting webOS 24 cursor freezes, [@GBry](https://github.com/RamazanKara/nightjar/issues/461) for requesting Android hardware keyboard system-key capture, [@Zhonecage](https://github.com/RamazanKara/nightjar/issues/481) for reporting notched MacBook Pro Native resolution, [@jun182](https://github.com/RamazanKara/nightjar/issues/493) for requesting [radial wheel button selection](https://github.com/RamazanKara/nightjar/issues/493) and [unified Frame generation](https://github.com/RamazanKara/nightjar/issues/494), [@cliwen21](https://github.com/RamazanKara/Rubylight/issues/431) for reporting macOS two-finger scroll drift, and [@daniel7277](https://github.com/RamazanKara/nightjar/issues/505) for suggesting Quick settings Back navigation.

### What’s new

- **Redesigned Control Center across every platform.** One solid row along the bottom of the game with **Return to stream** right in the center and zero dimming over the picture so you see every change live. On upright phones it sits cleanly below the game; on sideways phones it splits into two thumb rails. Choose **Picture** for an inline live strip covering **Bitrate** (with **Auto**), **Video scaling** (desktop/Apple/TV) and unified **Frame generation** (`Off`, `This device`, `The PC`), with one-press **Undo** (**X** / **Ctrl+Z**) — even while a previous change is still applying. **Radial wheel button** now lets you choose `Start` or `Guide` hold.
- **Interactive Controller and Stream settings, plus Desktop text and Picture check.** Tap a stick, trigger, button, paddle, motor, gyro or shortcut tile on Desktop, Apple, TV or Android to see live input and tune its settings right underneath. Drag dead zones directly on the live diagram, test your exact chosen vibration strength immediately, try mouse and touch behavior on a miniature PC screen (desktop), preview preset diffs before applying with Undo, and pick **Stream smoothness** and **Frame pacing** along clear scales. **Desktop text** adds a dedicated native-resolution reading and work preset, and diagnostics adds a **Picture check** explaining scaling and 4:4:4 (Thanks to **eve-ai-dev**, https://github.com/RamazanKara/Rubylight/pull/427, https://github.com/RamazanKara/Rubylight/pull/428).
- **Multi-step timed macros (up to 16 steps).** Build keyboard macros with per-step hold durations and waits on Desktop, webOS and Android. Trigger them from the Control Center, a controller combo, the Hold Start wheel or **Ctrl+Alt+Shift+1–9** (**Ctrl+Alt+Shift+0** stops playback).
- **Pick the PC’s monitor before you play and automatic HDMI display profiles.** On a Rubylight PC with two or more monitors, a button beside **Play** and **Play on monitor…** in a game’s menu list each monitor’s name, resolution and refresh rate so the stream opens straight onto your chosen screen, remembered per PC with **PC default** handing control back. Choose an external-display profile in **Profiles** to apply it automatically to new streams whenever an external display is plugged in and return to your previous profile when unplugged (without disturbing a running stream).
- **Direct Tailscale pairing, multiple ZeroTier networks and OpenDHT away play.** Pair in **Add PC** using a Tailscale name or IP address (even away from home), add Tailscale in one tap, paste ZeroTier IDs with spaces or hyphens, join several ZeroTier networks with per-network subnet-route choices, and use OpenDHT for direct internet punching and Remote wake relay.
- **Much smaller Android downloads, faster touch aiming, custom decoder flags and system keys.** Android downloads shrink by roughly **45 MB** for the APK and **11 MB** on Google Play. On custom touch overlays, fast swipes on **Look (Stick)** turn the camera far further with smoother motion and acceleration, and Look touch-zone sensitivity goes up to **800%**. Android also adds custom `MediaFormat` decoder flags with automatic fallback, plus an optional keyboard accessibility service in the GitHub APK build for Windows, Alt+Tab and Home keys while streaming.

### Interface, settings and usability

- **Tidied Home, game pages, PC cards and TV edges.** Cleaner layouts across Desktop, TV and Android, with touch guest controls kept clear of the picture, extra room for long names and large font sizes on Android, wrapped links and focus rings kept inside narrow phone widths, and hidden headings kept non-clickable.
- **Inactive settings stay searchable, reachable and resettable.** On both Desktop and Android, settings disabled by another switch still show up in search, remain reachable by D-pad/remote, jump directly to the parent setting that unlocks them, and let you reset saved overrides cleanly.
- **Clearer USB consent, Private networks and Work shortcuts.** Model-wide USB approval explains its scope clearly and keeps picker actions on the selected device; Private networks explains provider-specific routing and membership limits; and desktop forwards **Browser Home** while preserving takeover confirmations and decoder overrides.

### Apple (macOS, iPhone, iPad, Apple TV)

- **iPhone and iPad Siri, Spotlight, Shortcuts and HDR white level.** Ask Siri or run Shortcuts to continue your last game, open Games or open PCs, and tune **HDR white level** when HDR looks too dark on iPhone or iPad. Thanks to **JustAnotherPU** (@JustAnotherPU, https://github.com/RamazanKara/Rubylight/pull/447, https://github.com/RamazanKara/Rubylight/pull/444).
- **iPhone and iPad per-game touch presets and safe-area polish.** iOS remembers touch overlay presets per game, fits dialogs to live safe areas, releases neutral pad contacts on resize, recovers display/input/Live Activity state cleanly, and adds subtle launcher tap haptics on iPhone (Thanks to **freender**, https://github.com/RamazanKara/Rubylight/pull/426) and an unobstructed iPhone Duo split-screen sidebar (Thanks to **NickMagic25**, https://github.com/RamazanKara/Rubylight/pull/443).
- **Apple TV Top Shelf, PIN lock and display matching.** Up to 12 recently played games appear on the Apple TV Home Screen by default (turn off **Show games outside Nightjar** or enable PIN lock for Continue, Games and PCs; Thanks to **Michael**, https://github.com/RamazanKara/Rubylight/pull/435). Apple TV enables PIN lock with Keychain persistence, improves living-room focus recovery, matches negotiated SDR/HDR10 dimensions and fractional frame rates via `AVDisplayCriteria`, frees offscreen artwork during 4K streams, reuses Siri Remote input storage, and adds automatic keyboard opening and Right Option as Windows key.
- **macOS polish and shared shortcuts.** macOS shares Apple page shortcuts cleanly (discarding stray interprocess page shortcuts during active streams), keeps System Settings icons sharp (Thanks to **NickMagic25**, https://github.com/RamazanKara/Rubylight/pull/442), counts Steam Controller on its wireless Puck once (Thanks to **NickMagic25**, https://github.com/RamazanKara/Rubylight/pull/436), leaves Mission Control/Exposé mouse buttons with macOS (Thanks to **Jason**, https://github.com/RamazanKara/Rubylight/pull/437), uses exact 16:10 below-notch **Native** height in **Own Space** on notched MacBook Pros, and locks two-finger scrolling to the dominant axis.
- **Zero-copy Metal 4:4:4 and Apple pipeline speedups.** Native 4:4:4 VideoToolbox decoding copies planes directly on the GPU via `CVMetalTextureCache` (eliminating CPU readbacks for SDR and HDR 10-bit 4:4:4), Frame Generation coalesces Metal compute passes, MetalFX samples full-resolution luma directly, audio decode joins CoreAudio’s real-time `os_workgroup`, PyroWave 4:2:0 skips inactive chroma on Apple Silicon, and macOS disables VideoToolbox power-efficiency throttling for lower decode delay on battery *(may use slightly more battery on laptops)*.

### Performance, picture and playback

- **Lower input delay during present waits on Windows, Linux and macOS.** Nightjar on Desktop and macOS now reads keyboard, mouse, click and pointer input during the final wait right before each picture is presented to the screen, cutting end-to-end input delay without changing frame pacing.
- **LG webOS 5+ pipeline & latency upgrades.** 5.1 surround negotiates coupled Opus passthrough, video and audio submit straight to NDL from receive threads, HEVC requests one reference frame, key-frame retries wait 1.5 s between attempts, and supported TVs skip stale frames when video backs up. Thanks to **Kamil Postrożny** (@KamilPostrozny, [#500](https://github.com/RamazanKara/nightjar/pull/500), [#501](https://github.com/RamazanKara/nightjar/pull/501), [#502](https://github.com/RamazanKara/nightjar/pull/502), [#504](https://github.com/RamazanKara/nightjar/pull/504), https://github.com/RamazanKara/Rubylight/pull/448).
- **Smoother Android playback, Balanced pacing and richer Vulkan diagnostics.** Android playback now uses `SurfaceView` throughout with lower frame-pacing, muted-playout and trackpad overhead, determines custom frame rates before codec configure, hands synchronous decoder retries to the submit worker after one attempt, and avoids reading cached app lists on the UI thread in Game Detail. **Balanced** avoids unnecessary frame drops as stream and screen clocks drift at matching frame rates, temporary 60 Hz refresh drops clear cleanly once stable, and problem reports break Vulkan drops down by cause alongside `VK_GOOGLE_display_timing` status and acquire timeouts.
- **Faster video, audio, input and UI paths across platforms.** Reordered/recovered video packets slot in linear time; shared audio receive borrows packets directly and recycles FEC blocks by pointer; direct-UDP input sealing uses hardware AES-128-GCM; HUD text, server snapshots, response buffers and cached cover pixels are reused; Wi-Fi audio reserve hysteresis holds steady across recurring pauses; and Raspberry Pi 5 users with a compatible patched FFmpeg can set `NIGHTJAR_HEVC_DRM_PRIME=1` for hardware HEVC decoding on Wayland or X11 without taking over the display.

### Fixes

- **LG webOS 4.3/4.4 freeze workaround and webOS 24 (9.x)+ cursor fix.** Nightjar works around a video decoder fault on some LG TVs with webOS 4.3 and 4.4 that can freeze playback a few seconds into a stream, and LG webOS 24 (9.x)+ no longer attaches SDL’s hidden cursor surface during streams (so Magic Remote and Home navigation should no longer freeze). Delayed webOS Stream Doctor replies can also no longer revert bitrate or Undo.
- **Keyboards, controllers, USB and touch.** Right Alt as Windows key works in Work (including Command+C / Command+V); on Android, **Keyboard Back sends Windows key** also works with a spare built-in Back key when **Back button** is set to Back; USB configuration claims stay recoverable with packed ISO offsets and deduplicated DualSense touch IDs; fixed a Windows Split Screen crash when USB forwarding suspends and resumes SDL gamepads; and Qualcomm Frame Generation retries decoder fence waits on signal interruption.
- **WebRTC, roaming, navigation, pairing and audio.** WebRTC rebuilds offers cleanly when media and data channels share a MID, bounds offer waits and discards stale UDP tails on roam; Back from Video returns directly to **Screen** in Quick settings; offline pairing errors let you check connection and retry in place; Android pending pairing requests refresh in place; TV game titles stay clear above remote hints at 4K; New shortcut focus rings and arrows render whole (Thanks to **freender**, https://github.com/RamazanKara/Rubylight/pull/430); and fixed iOS/iPadOS/tvOS audio-session deactivation races on rapid stream cancel/restart and route switches.

<details><summary>Under the hood</summary>

Retired unused client settings (desktop cursor shapes, orphaned spectator virtual display, Android automatic connection test toggle) while preserving defaults, and folded redundant Android audio passthrough and desktop rumble switches with automatic migration. Android Direct-to-screen BLAST frame timing cleans up written timestamps cleanly across frames, stream logs record hardware-decode CPU readbacks on Linux and Windows, macOS display hotplug invalidates cached panel/notch metrics and refreshes ProMotion/EDR telemetry, and macOS bundle verification pins bundle identifiers with Hardened Runtime entitlements.

</details>

## New in 8.1.7

**Nightjar 8.1.7 is a major performance, smoothness and low-latency release across every platform.** Headline upgrades include **Direct to screen** pacing on Android, last-moment **Frame Warp** camera turns, faster **Frame generation** (4–7× faster desktop motion reduction and smoother 120 fps on Android) working together with **Smooth over lost frames**, Windows **VRR** and **V-Sync** optimizations, automatic native hardware decoders on Linux, an adaptive Wi-Fi **Sound buffer** and a **Detailed P99** frame-gap overlay — alongside built-in Tailscale and ZeroTier, new interface sounds, launcher shortcuts, touch sliders and two games on one TV.

### Thank you!

Welcome to **Arshad**, **Schllek**, **eve-ai-dev** and **mightymietz** for their first contributions!

DualSense waveform haptics can start on Android TVs that can’t report USB speed. Thanks to **mightymietz** (@mightymietz, [#421](https://github.com/RamazanKara/Rubylight/pull/421)).

Pin a game from its page on Android. Thanks to **Arshad** (@nisegami, [#408](https://github.com/RamazanKara/Rubylight/pull/408)).
Export just your favourites to a launcher. Thanks to **Arshad** (@nisegami, [#409](https://github.com/RamazanKara/Rubylight/pull/409)).

Right-click with the red button on a webOS remote. Thanks to **Schllek** (@Schllek, [#415](https://github.com/RamazanKara/Rubylight/pull/415)).
Nightjar leaves X and Y in place when Android already maps the right Joy-Con correctly. Thanks to **eve-ai-dev** (@Heeervas, [#482](https://github.com/RamazanKara/nightjar/pull/482)).

On Apple TV, Back from the first page returns to the Home Screen. Thanks to **freender** (@freender, [#398](https://github.com/RamazanKara/Rubylight/pull/398)).
On iPhone and iPad, a tap stops a scrolling page without opening a game. Thanks to **freender** (@freender, [#402](https://github.com/RamazanKara/Rubylight/pull/402)).

On iOS and iPadOS, swipe from the left edge to go back to your place in the list. Thanks to **freender** (@freender, [#403](https://github.com/RamazanKara/Rubylight/pull/403)).
A click or tap clears the focus ring. Keyboard and controller navigation keep it visible. Thanks to **freender** (@freender, [#404](https://github.com/RamazanKara/Rubylight/pull/404)).

Thanks to **NickMagic25** (@NickMagic25, [#412](https://github.com/RamazanKara/Rubylight/pull/412)). Their prototype led to [Top Shelf shortcuts](https://github.com/RamazanKara/nightjar/issues/484) on Apple TV.

The remote can now [double as a mouse](https://github.com/RamazanKara/nightjar/issues/485). Thanks to **NickMagic25** (@NickMagic25, [#413](https://github.com/RamazanKara/Rubylight/pull/413)).
The diagnostics show [how video is decoded](https://github.com/RamazanKara/nightjar/issues/489) on Apple platforms. Thanks to **NickMagic25** (@NickMagic25, [#414](https://github.com/RamazanKara/Rubylight/pull/414)).

Thanks to **cliwen21** (@cliwen21, [#416](https://github.com/RamazanKara/Rubylight/pull/416)). They fixed the iPhone Duo sidebar and [reported extra remote clicks](https://github.com/RamazanKara/nightjar/issues/488).

Thanks to [@al3x1337](https://github.com/RamazanKara/nightjar/issues/483) for tracking down the decoder recovery loop, [@C1fer](https://github.com/RamazanKara/nightjar/issues/480) for requesting phone rumble, [@Zhonecage](https://github.com/RamazanKara/nightjar/issues/481) for spotting the Mac resolution error and [@Nicodark284](https://github.com/RamazanKara/nightjar/issues/472) for reporting frozen playback on webOS.

Thanks to [@ludipraxa](https://github.com/RamazanKara/nightjar/issues/479) for requesting commands on the client, [@yangzz05](https://github.com/RamazanKara/nightjar/issues/470) for describing audio crackling over Wi-Fi and [@YessirMiller](https://github.com/RamazanKara/nightjar/issues/474) for proposing a wake relay on Android TV.

Thanks to [@fishycodie](https://github.com/RamazanKara/nightjar/issues/492) for suggesting mouse capture during camera turns and [@GBry](https://github.com/RamazanKara/nightjar/issues/462) for proposing button groups, [custom icons](https://github.com/RamazanKara/nightjar/issues/463) and [sliders](https://github.com/RamazanKara/nightjar/issues/464).

Thanks to [@c7r4x](https://github.com/RamazanKara/Rubylight/issues/394) for the HDMI surround recordings and [@Senescento](https://github.com/RamazanKara/nightjar/issues/446) for reporting trouble connecting a USB controller.

### What’s new

- **Direct to screen** replaces **Vulkan front buffer** on Android. It’s on by default for supported PyroWave streams on Android 12 and newer. **Balanced** holds pictures briefly (capped tight for responsiveness) for smoother motion; choose **Ultra low latency** for the quickest response at the cost of less even motion, or **Low latency** to keep the window’s queue.
- **Sharper, lower-latency Frame Warp.** On Android and desktop, Frame Warp reads your latest camera turn just before drawing and coordinates camera handoff cleanly with Frame generation across mouse, stick and gyro.
- **Faster Frame generation + Smooth over lost frames.** Turn both on so moving objects keep moving briefly when a packet is lost instead of stalling. On desktop, a rewritten 4×4 motion-reduction shader ran 4–7 times faster in measurements (tested and optimized on Google Colab, datacenter T4), and Windows optical-flow estimation hardens its capability buffer and per-slot shared luma fence. On Android, improved Qualcomm motion-estimation warmup and timing budgets let **Automatic** hold smooth 120 fps without unnecessary fallbacks.
- **Windows VRR and V-Sync optimizations.** Uneven games that dip below a VRR screen’s range look smoother, covering and uncovering a V-Sync stream no longer leaves it lagging, and moving a fullscreen stream to another monitor updates the refresh rate immediately.
- **Adaptive Wi-Fi Sound buffer.** Automatically adapts to repeated Wi-Fi pauses, with a configurable 20–120 ms floor in Settings when you want extra headroom (LG TVs manage this on their own; Dolby passthrough skips it; larger buffers add audio delay, including on controller headphones).
- **New interface sounds.** Subtle sounds play as you move focus, confirm or open menus on Android, Windows, Linux, macOS, iPhone, iPad and Apple TV, and mute automatically during a stream. Search Settings for **Interface sounds** to turn them off.
- **Launch straight into a game.** On supported Android launchers, choose **Create shortcut** on the game page or in Options. Turn on **Only favourites in launchers** in a PC’s settings to export just its starred games.
- **Two games on one TV.** Open a pair saved in Rubylight to share one Windows session. In **Controllers**, keep **Separate players**, then assign a different controller in each game.
- **Start and end commands** run on Windows, macOS and Linux for all PCs, one PC or one game. They’re unavailable in the Flatpak. You can wait up to ten seconds for the start command.
- **Apple TV shortcuts.** Put Nightjar in the top row of the Home Screen for **Continue**, **Games** and **PCs**. Continue opens your most recent available game’s page without starting it. To install, [sign the app and its Top Shelf extension](https://github.com/RamazanKara/nightjar/blob/v8.1.7/docs/tvos.md#sign-the-app-and-extension) with separate profiles.

### Playing away from home

- Tailscale and ZeroTier work inside Nightjar on Android, Windows, Linux, macOS, iOS, iPadOS, Apple TV and webOS. Turn on **Play over the internet** in both apps, then restart Rubylight when it asks. In Settings, search for **Private networks**, then join the same network as Rubylight. Once both show an address, connect once at home.
- On Android TV, Fire TV, Apple TV and webOS, choose **Sign in** for Tailscale and scan the code privately with your phone. Tailscale keys expire after 180 days by default; choose **Sign in again** then, or disable key expiry in Tailscale. For ZeroTier, enter the network ID and approve the TV in your network console.
- Nightjar shows the connection it used beside the PC. A relay can add delay and use more data. Nightjar remembers your networks on restart. Turning off internet play pauses them and keeps your sign-ins.
- The GitHub build on Android TV can wake a paired PC while you’re away. It needs settings on the PC and the TV, and one connection at home from each device you take along. [Set it up and test it](https://github.com/RamazanKara/nightjar/blob/v8.1.7/docs/remote-setup.md) before you leave.

### Performance, picture and playback

- **Detailed P99 frame-gap overlay on Android.** Choose the **Detailed** style when customizing the overlay to show the 99th-percentile gap between displayed frames when display timing is available, surfacing micro-stutter even at high average frame rates.
- **Background screenshots on Android.** Stream screenshots are captured in the background and leave the magnifier out of the picture.
- **Native hardware decoders (Windows and Linux).** **Settings → Expert → Native decoders** defaults to **Automatic** on new installs (updates keep your saved choice). On Linux with OpenGL, Automatic uses direct hardware decoding where supported to shorten delay (Vulkan uses FFmpeg), tests the GPU first, and offers a first-use **Turn off** shortcut in Control Center. On Windows, **Automatic** keeps FFmpeg because native decoding sometimes delivered more late pictures; choose **On** to try native decoding or **Off** to keep FFmpeg. The desktop performance overlay names the active decoder and previews its size and translated readings in Settings.
- **Linux AMD battery life.** **Settings → Expert → AMD low-latency decode** defaults to **Automatic**, which keeps Mesa’s low-latency AMD video decode off on devices with a battery (such as handhelds and laptops) while keeping it on for desktops. Skipping it lowers GPU power draw significantly at the cost of a small increase in video decode time; choose **On** when you prefer the shortest AMD decoding delay at the cost of higher power draw and faster battery drain (applies on next launch).
- **Linux split-screen pacing.** Split screen keeps steady cadence when only one side changes.
- **Wired startup bitrate headroom.** On Windows, Linux and Android, automatic bitrate leaves room for slower wired connections at startup to prevent early picture loss at the cost of some detail (manual bitrate stays unchanged).
- **Cleaner startup cancel and HDR10+ readout.** Cancelling a stream during startup turns off the microphone and gauges, and the overlay shows when the PC stops sending HDR10+.
- **Apple decoder diagnostics.** Stream diagnostics on Apple platforms report hardware, software or unknown for the built-in video decoder.
- **Android decoder and PyroWave resilience.** A decoder that pauses after a keyframe gets another quarter second to catch up before Nightjar requests another keyframe. PyroWave guards against missing image formats on the first picture, reports GPU finish errors, and keeps consecutive pictures on separate refreshes after a delay even on non-integer refresh multiples.
- **Android audio and TV stability.** Nightjar rechecks surround PCM after HDMI or display mode changes (reopening audio output once per stream while honoring explicit output choices), stops streams without restarting audio, checks firmware before enabling Game Mode on Android TV, and paces vibration on TCL Android 14 TVs to reduce system crashes.
- **webOS 4 decoder stall recovery.** Nightjar restarts the decoder once if the TV refuses every frame for five seconds, ending cleanly for same-resolution reconnect if it can’t recover (some webOS 4 TVs still stop after a few seconds).

### Settings and controls

- Open **More settings** in Controller for dead zones, Streaming for overlay appearance and Expert for advanced colour options. Search still finds them and your saved choices still apply.
- On Android, go to **Audio → More settings → Microphone input** and choose **Test microphone**. Record up to five seconds and listen once on your device with forwarding off.
- In the Android touch editor, group buttons and close the group after one press or by tapping outside. Use your own pictures as icons before you start a stream. Add horizontal or vertical stick and trigger sliders that spring back or stay in place.
- On desktop, if the camera spins too fast while the pointer is visible, enable **Capture mouse on right drag** in **Automatic** mouse mode. Release the right button to return the pointer to its starting point.
- On Android, turn on **Vibrate device for rumble**, then **Always vibrate this device**, to feel Player 1 rumble on your phone even when the controller vibrates. Controllers with vibrating triggers can play adaptive trigger effects.
- On Android, some wired controllers appeared to hold Guide at startup. Nightjar now sends startup commands to more USB receivers and includes driver details in exported reports.
- If DualSense USB haptics fail on Android, Control Center shows the problem. Ordinary rumble remains available. When a controller reports its charge, Nightjar uses it in place of the phone’s battery level.
- On Android, **Release input** now releases controllers too.
- Controller vibration and trigger effects pause for menus and return afterwards, including rumble on both sides of a split view. A newly connected controller starts without the previous one’s trigger effects.
- In Nightjar’s desktop app, an 8BitDo Ultimate 2 Wireless that reconnects over Bluetooth now gets its vibration, motion controls and battery level back without restarting Nightjar.
- On Apple TV, **Remote as mouse** is off by default. Turn it on in **Settings → Controller** or for one stream in Control Center. Slide on the clickpad to move the pointer and press to click. Touch alone no longer sends an extra click. Nightjar can show the cursor when the PC sends it separately.
- On webOS, press the red button to right-click or hold it to drag. A pointer click hides the focus ring. Navigate with the remote to bring it back.
- On Linux, a touchpad plugged in during a stream works right away.
- Lifting one of three fingers no longer makes the pointer jump. Text and key presses reach the PC in order, and you can switch from pen to eraser mid-stroke.

### Launchers and navigation

- On Android, launcher sync leaves edited shortcuts and covers alone. If a PC has no starred games, **Only favourites in launchers** can remove all the shortcuts Nightjar generated for it. Nightjar asks before creating a missing favourites list.
- On iOS and iPadOS, swipe up or down on a row of games to scroll the page. With iPhone Duo unfolded, the sidebar stays on your chosen side at every text size.
- On a 14-inch MacBook Pro, **Native** in **Own Space** requests 3024 × 1890 to fit below the notch.

<details><summary>Under the hood</summary>

PyroWave bounds memory use for damaged frames and reuses image views on Android. If a packet goes missing, the decoder can show the picture without waiting for the next one.

If you had **Vulkan front buffer** on, **Direct to screen** keeps that behaviour as **Fastest, may tear**. Choose **Off** for overlays that need every frame to go through the normal display queue.

On [supported Linux desktops](https://github.com/RamazanKara/nightjar/blob/v8.1.7/docs/video-and-latency.md#hardware-decoding-on-windows-and-linux), try `NIGHTJAR_AMD_STABLE_CLOCKS=1` for HEVC at 1440p or 4K and 60 fps. It can shorten decoding time but use more power. It’s off by default.

</details>

## New in 8.1.6

**Move a game between screens, switch apps on Android without losing your stream, or play from two PCs on one Android TV.** You can also use your phone or computer as speakers for another PC.

### What's new

- **Move a game between devices.** Home shows where you’re playing. Choose **Continue here** to take over. The first device shows where the stream went and stops trying to reconnect. To keep both screens in the game, choose **Stream here too** or **Join** where available.
- **Pause and play.** Leave a game idle on a compatible PC, then start a second game without closing the first. Both use memory. If the PC can no longer keep both open, Nightjar cancels the switch. When you finish the second game, open the first and choose **Resume game**.
- **Switch apps on Android.** With picture-in-picture off, a single game can stay connected for up to two minutes. Video still uses data. Sound, microphone, clipboard sync and controls pause. Tap the notification to return or choose **Leave** to disconnect. Locking the screen, using a Nightjar PIN, split screen, a second display or USB forwarding can end the connection.
- **Split screen on Android TV.** Pair two PCs and choose **Split screen** beside the PC selector on Home. Pick one game on each PC and play side by side or one above the other. In the stream menu, open **More → Split screen** to assign controllers, change the layout or adjust each side’s sound and share of the bitrate.
- **Speakers only.** Select it in the PC menu with Rubylight 8.1.6 and **System audio** enabled. Listen without starting a game, streaming a picture, using the microphone or sending input. On Android you can turn the screen off and stop playback from the notification. On desktop you can minimize Nightjar and keep listening.
- **Change controls for one game.** Open **Controller → Button remapping** in a PC’s or game’s settings. A game can override individual buttons, paddles, stick axes and triggers. The rest follow the PC’s layout and your main settings. Start a new stream to use your changes.

### During a stream

- **Control Center** opens with shortcuts for the current stream. The wheel uses the same actions. **More** remembers your last section. Switch sections with the controller triggers, swipe on Android or press `Ctrl+Tab` on desktop. **Back** retraces your steps. **Return to stream** closes the menu from any page.
- **Leave** ends this stream and normally keeps the game running. **Leave and restore PC** also gives the PC its screen and sound back. **Pause** keeps you connected while the game waits. **Quit game** asks before closing the game. If a game is set to quit when you leave, the menu shows **Quit game** in place of **Leave**.
- Open **Quality** on a compatible PC to choose **Auto**, enter a **Manual** rate in Mbps or select **Keep my bitrate** to stop automatic adjustments. Nightjar shows the rate the PC accepted. **Start with this bitrate from now on** saves it to the game, PC, profile or main settings that supplied the original rate.
- If motion breaks up, open **More → Picture → Why did my stream stutter?** On Android, look under **Diagnostics**. When repeated network loss triggers a trial at a lower bitrate, you can undo it here. A lower rate can smooth out motion and soften fine detail.

### Settings and controls

- **Quick settings** brings smoothness, picture, sound and controls together. Look under **Expert** for video codecs. After the first pairing, Android shows the resolution, frame rate, starting bitrate and HDR choice for this PC on Auto.
- In **Bitrate**, **Auto** can use a speed test from the last hour or video measurements from the last day on this PC and network. The mobile data limit still applies. **Adjust sooner** reacts earlier to missing pictures. **Manual** requests a fixed rate. Earlier combinations appear as **Custom** until you change them.
- **Stream tips** can apply a change to an **Auto** setting for one PC after several streams show it helps. Home explains the change and offers **Undo**. You decide whether to change settings you picked yourself. Turning tips off clears the local history and reverses any trial still in progress.
- New Android installs use **HDR Auto** for brighter highlights when the PC, screen and decoder support HDR. This can use more bandwidth. Updates keep your choice. Changing smoothness or picture quality leaves HDR alone.
- **Find what you changed.** In Settings, turn on **Customized only** under the search box. On Android, open **Customized settings** and tap a result to go straight to it. The list includes individual wheel slots and Control Center buttons. Private artwork keys stay hidden.
- **Work → Devices** shows what the PC allows. On Android, choose **Custom** to manage what this device shares. On desktop, open **Details** for the full report when a connection fails. Switching windows pauses clipboard sync. Leaving Work clears text you copied from it. Work needs its own permission on the PC, even for an already paired device.
- On desktop, select a button on the controller picture, then press the button it should send. On Android, **Map a button** listens for a press and **Buttons** lists paddles by name. Resetting one game’s mapping leaves the PC and other games alone.
- To keep a USB receiver here for one game, open **Stream settings for this game → Controller** and turn off **Automatic USB forwarding**. This keeps all automatic devices local for that game, even after you plug them back in. You can still attach devices manually.

### Games and clips

- On desktop, Home can load a paired PC’s game library faster. On Android, **Wake and play** can continue as soon as the PC comes online. It keeps the original PC pairing when retrying.
- Game pages show artwork, time played and clips from your PC above the game’s stream settings. **Get game info from Steam** sends that game’s numeric ID directly to Steam and saves the answer locally. You don’t need an API key. Search Settings for **SteamGridDB** or **IGDB** to set up optional background lookups.
- Choose **Share** on a new clip. Android uses a temporary copy and leaves your Movies library alone. iPhone opens the share sheet. On desktop, paste the copied file into another app.
- On iPhone and iPad, **Interface size → Auto** follows the system text size where space allows. Swipe in from the edge to go back. Hold a game for actions, including sharing a link to its page. The recipient needs a paired PC with that game.
- On iPhone and iPad, add the Nightjar widget to your Home Screen or Lock Screen to open the most recent visible game, Games or PCs. On supported devices from iOS 16.2, a Live Activity shows status and elapsed time, hides game and PC names and stays off when you use a Nightjar PIN.
- On Mac, use **Native touchpad gestures → Exclusive** to send built-in trackpad gestures to a compatible PC while the mouse is captured. Open the stream menu or switch windows to return control to the Mac. macOS can reserve some gestures.
- **Browse games on TV.** In Games and All games, press Back to jump to the top and again to leave. Apple TV and LG TVs keep the selected row in view, show game names below the covers and scroll the top bar away to make room. On Home you can switch between Grid and List.
- **HDR on Apple TV.** Turn on **Match Dynamic Range** or choose **4K HDR** on Apple TV. With only **Match Frame Rate** enabled, Nightjar may report HDR while the TV stays in SDR. Check the TV’s picture mode before calibrating. PyroWave, 4:4:4 and shader upscaling use SDR.

### Fixes

**Starting, switching and reconnecting**

- If another game is running, Nightjar names both games before asking to close one. An automatic start can’t give that permission. On older Rubylight versions, desktop **Quit game** stays available after launch even if Home still shows the PC as idle or starting.
- If a move to another screen fails, the game keeps running. Choose **Resume** on the first device after 15 seconds. If the new connection has already started, the wait can last up to a minute.
- With **Auto-reconnect** on, a decoder failure can use one retry to resume the same game with simpler video settings. Nightjar keeps your explicit resolution, frame rate, bitrate and codec choices. Android can also retry without optional video processing after a rendering failure.

**Controllers and keyboards**

- On Android, editing a game’s controls offline or changing its cover keeps the mapping with that game. Another game that gets the same number on the PC won’t inherit it.
- On Steam Deck, using a grip while Nightjar looks for motion input now keeps the PC’s requested motion reporting rate.
- On Android with a Spanish physical keyboard, the keys for `<`, `>` and `Ç` now send the correct positions to the PC. Nightjar sends Shift only when you hold it.
- On Android, an 8BitDo Pro 3 receiver in Xbox mode could appear as a keyboard and leave the controller unresponsive. Nightjar can now use its Xbox interface while Android keeps the keyboard. In **Controller test**, look for **Xbox 360** for analog triggers. **Switch Pro** reports only pressed or released.
- **Controller test** now sends rumble to the selected USB controller. Moving another device no longer changes that controller’s trigger readings. The page also shows which USB driver is reading the buttons.
- After a USB permission prompt, you could get stuck on the controller test page. Hold the right face button for a second, then release it to leave the page. That’s B on an Xbox layout or A on a Switch layout.

**Steam Controller (2026)**

- Nightjar now recognizes the Steam Machine’s built-in wireless receiver. For direct access to the gyro, trackpads and back buttons, start Nightjar in Desktop Mode with Steam closed. Flatpak users may need to [allow receiver access on Linux](https://github.com/RamazanKara/nightjar/blob/v8.1.6/docs/controls.md#steam-controller-2026).
- When Steam Input shares a known Steam Controller ID, Nightjar now sends it with the correct controller type. With Steam running on Windows and the virtual controller driver available, Rubylight can pick the Steam Controller on Automatic. Steam Input may still supply only an Xbox layout.
- Linux could miss a controller connected by cable. You can now use its trackpads, gyro and back buttons over USB.
- Steam could switch off gamepad mode or the gyro over USB or the wireless puck. Nightjar keeps both available. Android also filters duplicate mouse and keyboard events from controllers Nightjar is handling.
- Input could stay held when a controller went to sleep. Nightjar releases it after three seconds of silence and reconnects when the controller wakes. This works on desktop and with the wireless puck on Android. A sleeping Bluetooth controller waits until it wakes to take a player number.
- After unplugging or reconnecting a controller, Nightjar discards old input and rumble commands so they can’t reach the next controller.

**TV menus and playback**

- On Android TV, the focus frame now clears nearby tabs and the selected icon and label are easier to see.
- On Android TV and handhelds, Home could open without a visible selection. Nightjar now waits for the Play button to appear and leaves the selection alone if you’ve already moved it.
- On Apple TV, **A** on a controller or **Select** on the remote now advances HDR calibration. Hold **Select** to reset the current step.
- On older LG TVs, video could stay frozen while audio continued. If the decoder refuses pictures for five seconds, Nightjar now tries to restart it once. If playback still stalls, Nightjar ends the stream so you can reconnect.
- On Apple TV, LG TVs, iPhone and computers, the focus ring on Home could overlap nearby covers and text. On Apple TV, scrolling now updates with each screen refresh. On Apple TV and LG TVs, covers behind the button hints no longer respond to clicks.

**Picture and sound**

- **Crackling on Windows.** Nightjar requests 10 ms of sound at a time again for standard playback to prevent crackling on outputs that struggle with shorter buffers. This can add about 5 ms per audio buffer on outputs that handled 5 ms cleanly. To request the shorter period, start Nightjar with `NIGHTJAR_WASAPI_LOW_PERIOD=1`. Native 7.1.4 output still requests short periods by default.
- Streams can start sooner on longer connections to Rubylight 8.1.6. Nightjar can also start playing live audio sooner and recover short bursts of missing video packets faster.
- On desktop, switching from host timing to V-Sync at startup could make **Balanced** wait twice for a picture. Nightjar now keeps the timing already set for that picture.
- On desktop, checking for guests could repeat the last picture between video frames. Nightjar now skips that redraw when the list is unchanged, the menu is closed and nobody is waiting to join.
- On Windows, looking for controllers could briefly interrupt the first few seconds of video. Nightjar now avoids that delay.
- On fast connections, a burst of packets arriving out of order could cost several pictures. Nightjar now keeps more of the burst within the same one-millisecond wait.
- **Capture to display** is back in Statistics when the clocks are synchronized and the screen confirms display times. It shows the median over five seconds, including the wait for the screen, and the timing uncertainty.
- On Android, a display timestamp could go backward and distort the latency reading. Nightjar now leaves unconfirmed times out of that reading and the feedback it uses to pace pictures.
- A receiver could stay in stereo when Android reconnected HDMI as a stream started. Nightjar now checks the surround output again during startup and follows the receiver if its device ID changes. Surround sound stays off the USB controller’s audio output while HDMI reconnects.
- On Intel Macs, brightness could flicker in full screen with HDR off. Nightjar now uses the current display’s color profile for that stream.

<details><summary>Under the hood</summary>

**Starting a stream.** Rubylight 8.1.6 can include media setup in its encrypted session description. Nightjar can also open the playback connection while the PC accepts the stream settings. Nightjar can start playing live sound as soon as it has cleared the audio backlog.

**Timing.** Nightjar separates sending a picture to the renderer from confirming it appeared. It excludes queued Vulkan pictures and asynchronous Linux display updates from confirmed times. Drawing on an external monitor no longer counts as confirmation from the Linux display driver. Debug can still show capture to submission. Android keeps suspect timestamps for diagnosis.

**Input.** Nightjar sends fewer identical reports from idle controllers while continuing to repeat button releases until the PC acknowledges them. Moving the pointer no longer restarts the wait for queued text, and a late wake-up no longer lets a click overtake text that was due.

**HDR.** Apple TV uses an extra rendering pass for HDR10. Switching the TV into or out of HDR can briefly blank the screen.

**Video packets.** Nightjar can repair up to three missing packets directly when enough recovery data arrives. Linux avoids checking the receive queue again after isolated packets. Nightjar skips extra work when packets arrive in order or a PyroWave block is already complete. In our measurements, this step cut processing time by 8.8% for a 30-packet HEVC picture and by 12.3% for early delivery of a PyroWave picture. These figures cover packet handling alone.

**Library and launch.** Desktop reuses the merged library for game details and cover changes. On Android, launching a game no longer builds a second copy of the whole game list in Java. Nightjar can match timing reports that arrive before the picture without searching the entire frame history.

</details>

[Compare all Nightjar changes since 8.1.5](https://github.com/RamazanKara/nightjar/compare/v8.1.5...v8.1.6)

### Thank you!

Welcome to our new contributors NickMagic25, Jonathan LoBue and freender!

- You can now [remap buttons and back paddles for a single PC or game](https://github.com/RamazanKara/Rubylight/issues/401). Thanks to **NickMagic25** (@NickMagic25, [#388](https://github.com/RamazanKara/Rubylight/pull/388)).
- Apple TV can play HDR10 streams, and [HDR calibration responds to the remote and controller](https://github.com/RamazanKara/nightjar/issues/473). Thanks to **NickMagic25** (@NickMagic25, [#400](https://github.com/RamazanKara/Rubylight/pull/400)).
- The virtual Steam Controller now sends reports on a [4 ms timer](https://github.com/RamazanKara/Rubylight/pull/391). Nightjar keeps the [gyro available](https://github.com/RamazanKara/Rubylight/pull/389), recognizes a [wired controller on Linux](https://github.com/RamazanKara/Rubylight/pull/392) and picks up input again after wake. Thanks to **Jonathan LoBue** (@jlobue10, [#393](https://github.com/RamazanKara/Rubylight/pull/393)).
- While browsing games on TV, [the selected row](https://github.com/RamazanKara/Rubylight/pull/390) stays in view, [the top bar](https://github.com/RamazanKara/Rubylight/pull/399) scrolls away and [the focus ring](https://github.com/RamazanKara/Rubylight/pull/396) stays clear of other covers. [Apple TV scrolling](https://github.com/RamazanKara/Rubylight/pull/395) follows the screen refresh rate. Back takes you to the top. Thanks to **freender** (@freender, [#398](https://github.com/RamazanKara/Rubylight/pull/398)).
- Nightjar can list just the settings you changed. Thanks to **Jason** (@jtsorlinis, [#384](https://github.com/RamazanKara/Rubylight/pull/384)).
- **@IQSANS** asked to [use a phone as PC speakers](https://github.com/RamazanKara/Rubylight/issues/377). **@c7r4x** compared [two starts with a 5.1 receiver](https://github.com/RamazanKara/Rubylight/issues/394).
- **@VirtualGIT20** showed us [where focus was hard to see on Android TV](https://github.com/RamazanKara/nightjar/issues/445). **@ZeroFox5866** asked to [play from two PCs on one TV](https://github.com/RamazanKara/nightjar/issues/465).
- **@GBry** described [losing a stream when switching apps](https://github.com/RamazanKara/nightjar/issues/460). **@sakthyvelsivanesan-code** asked to [send gestures from a built-in Mac trackpad](https://github.com/RamazanKara/nightjar/issues/458).
- **@ObsoleteSavior** identified the [built-in Steam Machine receiver that Nightjar missed](https://github.com/RamazanKara/nightjar/issues/471).
- **@ludipraxa** described [playing together on one TV](https://github.com/RamazanKara/Rubylight/issues/405), found [which virtual controllers appeared in setup](https://github.com/RamazanKara/Rubylight/issues/406) and asked to [keep the USB receiver on that device for one game](https://github.com/RamazanKara/nightjar/issues/478).
- **@thomassicaud** isolated [a startup crash in Work on Linux](https://github.com/RamazanKara/Rubylight/issues/407) and found how to keep the private desktop running.
- **@Kirihi147** tracked down [crackling on Windows](https://github.com/RamazanKara/nightjar/issues/475) by comparing audio settings. **@davidigea** traced [two misplaced keys on Spanish keyboards](https://github.com/RamazanKara/nightjar/issues/476) to their physical positions.
- **@Senescento** reported [missing trigger travel and rumble on an 8BitDo Pro 3 and getting stuck in Controller test](https://github.com/RamazanKara/nightjar/issues/446).
- **@Nicodark284** shared [two logs from an LG TV](https://github.com/RamazanKara/nightjar/issues/472) showing where video froze while sound kept playing.
- **@malcommoniz** shared [session reports](https://github.com/RamazanKara/nightjar/issues/456) that helped us trace gaps between pictures.
- **@VirtualGIT20** shared [frame timing reports](https://github.com/RamazanKara/Rubylight/issues/144) and [recordings after reconnecting](https://github.com/RamazanKara/nightjar/issues/7). **@what9000**, **@c7r4x** and **@Dur-K** compared [pacing in games](https://github.com/RamazanKara/Rubylight/issues/291). **@Dur-K** also asked for [small receiver buffers to stay protected at a fixed rate](https://github.com/RamazanKara/Rubylight/issues/339).
- **@Felitendo** described how [Gamescope defaults](https://github.com/RamazanKara/Rubylight/issues/373), [two Steam accounts](https://github.com/RamazanKara/Rubylight/issues/374), [play before sign-in](https://github.com/RamazanKara/Rubylight/issues/378) and [closing idle Steam](https://github.com/RamazanKara/Rubylight/issues/380) would help at home.
- **@galaxychickendog-git** tried [background games from a launcher](https://github.com/RamazanKara/Rubylight/issues/335), **@pissssman** traced [Work startup failures to Store apps](https://github.com/RamazanKara/Rubylight/issues/341) and **@razz2234** reported [games left behind after uninstalling](https://github.com/RamazanKara/Rubylight/issues/387).
- **@KashifRehmanPK** investigated [flicker and idle GPU activity](https://github.com/RamazanKara/Rubylight/issues/315), **@jun182** reported [missing Linux video encoders](https://github.com/RamazanKara/Rubylight/issues/386) and **@luchoarielramirez** spotted [a graphics card listed twice](https://github.com/RamazanKara/Rubylight/issues/383).
- **@samiur** reported [lost keyboard input after upgrades](https://github.com/RamazanKara/Rubylight/issues/269). **@J32US** and **@shikkoku** helped track down [missing mouse pointers](https://github.com/RamazanKara/Rubylight/issues/222).

## New in 8.1.5

**Nightjar can now fill the gaps between pictures right on your device, so a 60 fps stream can look smoother on a 120 Hz screen.** Linux gets quicker, more even playback on variable refresh rate screens, and Android’s menus finally make a sound.

### Thank you!

- **@luchoarielramirez** reported that [H.264 was missing on older Radeon cards and Remote Input couldn’t connect](https://github.com/RamazanKara/Rubylight/issues/383).
- With **Native decoders** on Windows, streams can start sooner and avoid a [green flash at startup](https://github.com/RamazanKara/Rubylight/pull/372). Thanks to **Don** (@donny110, [Rubylight #376](https://github.com/RamazanKara/Rubylight/pull/376)). Welcome, and thank you for your first two contributions!
- **@ZeroFox5866** [asked for game search in split screen](https://github.com/RamazanKara/nightjar/issues/465). Thanks to **karsyboy** (@karsyboy, [Rubylight #369](https://github.com/RamazanKara/Rubylight/pull/369)).
- You can now aim without mouse acceleration on a Mac. Thanks to **Lenny** (@lennybakkalian, [Rubylight #371](https://github.com/RamazanKara/Rubylight/pull/371)).
- **@BalHaise** tried a second device to help us find the [missing Android sounds](https://github.com/RamazanKara/nightjar/issues/468). **@Nicodark284** sent the [error that kept older LG TVs from starting](https://github.com/RamazanKara/nightjar/issues/466).
- **@Crazycat7546** measured [growing delay on Fire TV](https://github.com/RamazanKara/nightjar/issues/450). Recordings from **@VirtualGIT20** led us to [extra work in the statistics overlay](https://github.com/RamazanKara/nightjar/issues/7), and **@MarcAlmirallBertran** shared [timing data](https://github.com/RamazanKara/nightjar/issues/412) we used to check Linux playback.
- **@Felitendo** asked for [more than 720p in Work on Linux](https://github.com/RamazanKara/Rubylight/issues/305#issuecomment-8076340362). **@jun182** asked for and tested the original [in-game switch for frame generation on the PC](https://github.com/RamazanKara/nightjar/issues/447).

### What's new

- **Frame generation on this device.** Try **Automatic** with **Balanced** frame pacing in Video settings or the stream menu, for one game or all of them. You can also choose **Nightjar’s own** or, where available, **Graphics chip’s own**. With variable refresh rate, aim for more than twice the stream rate, such as 144 Hz for 60 fps. Frame generation is off by default and available on Android, Windows, Linux, Mac, iPhone, iPad and Apple TV. It uses more battery, and fast scenes can show small errors. It won’t make your controls respond sooner. The old switch is now called **Frame generation on the PC**.
- **Smoother streams and pointer movement on variable refresh rate screens.** The pointer now moves evenly over a still desktop on Windows and on Linux with Wayland. On Wayland, motion is also smoother near the bottom of the screen’s refresh range. At 120 fps and 120 Hz, pictures reached the screen about 10 ms sooner with VRR and about 20 ms sooner with V-Sync in our measurements. On an uneven connection, a picture can occasionally stay up one refresh longer.
- **Interface sounds on Android.** Moving through menus, choosing an item, going back and starting a game each have a sound. They follow media volume and stay quiet in silent mode and during play. Turn them off under **Settings → App → More**.
- **Test your controller in Controller Studio.** Choose **Test controller** under **Settings → Controller**. Press buttons and move the sticks without moving through menus. Hold the button shown on screen for a second to finish.
- **Smoother, sharper windows in Work.** On Linux, [Rubylight 8.1.5](https://github.com/RamazanKara/Rubylight/releases/tag/v8.1.5) can now draw the desktop and encode the stream on the graphics card, freeing up the processor for your apps. On Windows and Linux, **Workstations → Setup** on the PC lets you choose **Match device** or set up to 4K at 120 fps. The frame rate depends on your PC. Work now starts at 1080p and 60 fps, which uses more bandwidth. You can still pick 720p at 30 fps.
- **Find a game in split screen.** Search in **Pick a game** when a PC has more than one game.

### Fixes

**Less work for your device**

- **Statistics overlay on Android.** Its text takes about two thirds less processor work in **Statistics** and almost a third less in **Compact** in our measurements. The figures look the same. Thanks to **@VirtualGIT20**, whose recordings [led us there](https://github.com/RamazanKara/nightjar/issues/7).
- **First picture on Windows.** With **Native decoders**, it’s decoded in 23 ms instead of 151 in our measurements. Nightjar now prepares the graphics card while it waits for the video. Thanks to **Don** (@donny110, [Rubylight #376](https://github.com/RamazanKara/Rubylight/pull/376)).
- On computers, Nightjar checks an idle controller for held buttons four times a second instead of at every picture.
- On Android, a large library updates its home screen shortcuts in one go instead of game by game.

**Picture and smoothness**

- On Android and desktop, text containing commas or quotes stays in one column when you open a timing CSV in a spreadsheet.
- On Windows, 1080p and 2160p streams now play on drivers that need extra rows of pixels during decoding.
- On a Mac, a late picture no longer makes motion jump backwards. On Linux, some HEVC streams no longer break up or play unevenly.
- When Nightjar follows the PC’s frame times near the screen’s refresh limit, it now cuts the delay that could linger after a late picture. Two pictures can then land on the same refresh. You may see only the newer one.
- If you choose PyroWave and the stream uses another codec, Nightjar tells you which one once per stream, even when connection warnings are hidden.
- On Windows and Linux, PyroWave’s automatic bitrate checks what the network can carry before streaming through a port faster than 1 Gbit/s. A slower link along the way can now lower the starting bitrate.

**Sound**

- On iPhone, iPad and Apple TV, sound comes back when another app lets go of the audio output. A Mac now stops playing through the old output when you switch back to the default.
- On Windows, 7.1.4 follows your chosen output and comes back when you plug it in again.

**Controllers and input**

- With Rubylight 8.1.5, **Remote Input** works even when H.264 encoding is unavailable. Enable Remote Input on the PC, then open it in your library.
- On a Mac, choose **Ignore the Mac's pointer acceleration** for consistent aim at any mouse speed. On a Windows host with Rubylight’s input driver, **Security screen** sends Ctrl+Alt+Del.
- Two controllers sharing a player no longer release each other’s buttons. Vibration stops on each controller independently. Opening the Control Center stops motion aiming.
- Steam Deck grips and trackpad clicks follow your mappings. A grip no longer presses two buttons with motion controls on.
- On computers, Steam Controller (2026) profiles now apply in games over USB, Bluetooth and the wireless receiver.
- Brief network interruptions no longer turn a drag into a misplaced click or leave a finger down on a controller touchpad. On iPhone, iPad and PC touchscreens, two taps in **Touchpad** mode click twice again.

**Android**

- After a network switch, Nightjar no longer reconnects with packets too large for the new connection. The mobile data limit still applies when you change bitrate while playing.
- An interrupted drag in Samsung DeX releases the mouse button. Moving a stick no longer releases a held direction or trigger on some controllers.
- If a download would replace a file or Nightjar can’t tell whether it’s empty, the download uses temporary space on your device. If you cancel or the transfer fails, your old file stays intact. You can still replace backups and exports you choose, including in cloud storage.
- Opening **Backup and sync** leaves the backup you wanted to restore alone. An update waiting for your approval asks again if Android closes the app.
- To see the time from capture on the PC to your screen, choose the **Debug** overlay. The other overlays no longer show it.
- A game’s page opens complete as its cover moves into place. TalkBack can reach each key on the PC keyboard.

**TV**

- Delay no longer builds up over minutes on some Fire TV sticks at 60 fps. Nightjar now starts on older LG TVs that closed with an OpenGL error.
- On LG TVs, clicks land where you point on wide and 4:3 pictures. Controllers set to Off stay off, and switching apps stops Nightjar taking button presses.
- A library refresh no longer moves the remote’s focus to Play behind the search results.

**Work, co-op and connecting**

- If Work won’t reopen after its Linux desktop crashes, choose **Retry cleanup** in Rubylight’s console, then start Work again.
- On a Mac, copying the same text again keeps an incoming picture from replacing it.
- Shared folders no longer look empty when the first entries are links. Copying an edited file works even if its size hasn’t changed.
- On computers, hold Guide on either side of split screen to open the Control Center. Both sides show requests to join, and a changing list keeps your choice on the right guest.
- Starting by PC name works more reliably when a VPN and home network both reach it. Two open Nightjar windows no longer lose a pairing or setting when one closes during a save.
- In dual screen mode, unplugging a monitor ends the second stream instead of putting both on one screen.
- On computers, a saved profile keeps its other settings and rules even if Nightjar can’t read the screen match or resolution scale.
- Turning off a setting hides the choices that depend on it and keeps their values.

<details><summary>Under the hood</summary>

- On Android, turning device frame generation on or off can reconnect the stream. Most video then uses Vulkan, where a picture can arrive one refresh later. Nightjar can reduce the workload or stop generating pictures if the device can’t keep up.
- Near the lower end of the variable refresh range on Wayland, Nightjar tries repeating a picture before the screen does. It keeps doing so where it shortens waits. An early picture can wait for that repeat.
- The Linux HEVC fixes cover picture corruption with Vulkan Video and uneven timing with V4L2.
- The statistics overlay reuses text layouts. On computers, Compact and Statistics now show figures in your language. Debug stays in English for reports.

</details>

<details><summary>All fixes</summary>

All 157 fixes since 8.1.3, each with its change in the source code.

**Android**

- Interface sounds follow the media volume on Android ([31fe95a9](https://github.com/RamazanKara/Rubylight/commit/31fe95a9c9e6a986739710a20e451bc21c05d7c3))
- Play Android interface sounds for navigation and presses ([a8f078fc](https://github.com/RamazanKara/Rubylight/commit/a8f078fce0c48098b4f7fb688f46fa61eee46075))
- The statistics over a stream are cheap to lay out again ([5e602093](https://github.com/RamazanKara/Rubylight/commit/5e6020933b4e10c2940624a79bf2e1045bc1474e))
- Split screen keeps Dolby Vision with frame generation on ([462c43e3](https://github.com/RamazanKara/Rubylight/commit/462c43e3b1d55630afdcc3989685d9d32eaf39df))
- The Hold Start wheel goes by its own controller ([5250f6d1](https://github.com/RamazanKara/Rubylight/commit/5250f6d15792d213eac9eb703dd4edd8aad204e9))
- Start does not stick when its controller changes during a tap ([bd2ba50e](https://github.com/RamazanKara/Rubylight/commit/bd2ba50e06fd7f027b34633c4b9c1b0fbba70ac0))
- A controller that leaves lets go of its own input only ([0740dcc9](https://github.com/RamazanKara/Rubylight/commit/0740dcc97a790971b5d79da4fdfef2508a2527d9))
- A drag Android cancels in DeX lets the mouse button go ([67a93cd7](https://github.com/RamazanKara/Rubylight/commit/67a93cd76bd7e430f526f76ed1bbe26234fee6e2))
- The widget's Library button opens the library ([bc86760e](https://github.com/RamazanKara/Rubylight/commit/bc86760ed5f9ad04a09bbb5fdb4fc03b5342f330))
- An update waiting for its confirmation survives the end of the app ([9b7ffbbe](https://github.com/RamazanKara/Rubylight/commit/9b7ffbbe56c5d7e1236901143d28ef57d662be95))
- Turning frame generation off gives the stream back as it was ([08ecc191](https://github.com/RamazanKara/Rubylight/commit/08ecc191e41b2a9a0f8836b84a10cc6acaaf1766))
- Retain frame generation resources until the queue finishes ([0d96e1b7](https://github.com/RamazanKara/Rubylight/commit/0d96e1b79bb109a2278a560c21182dd54815f332))
- Wake Android audio writes and finish cleanup before reconnect ([463dad04](https://github.com/RamazanKara/Rubylight/commit/463dad04d55b3a69ee9c5fe7640f99d64e6e5348))
- Count successful presents and redraw still frames after calibration ([6944e786](https://github.com/RamazanKara/Rubylight/commit/6944e7862b3bb7c65d7b794d978491d19232c370))
- Bound ordinary decoder recovery and carry HDR changes through flush ([9d528c75](https://github.com/RamazanKara/Rubylight/commit/9d528c757de919ca3f72075777895b061840fdab))
- Publish one complete latency recording at a time ([f2c49209](https://github.com/RamazanKara/Rubylight/commit/f2c492099f0edeee6afe4f0aca8fc250682ec1b5))
- Confirm automatic quality changes against the applied stream ([1ef04172](https://github.com/RamazanKara/Rubylight/commit/1ef04172d970b3f7b70b9067ce7cc335ff58ec75))
- Retain the confirmed coded ceiling across repeated layout callbacks ([2d70c0ca](https://github.com/RamazanKara/Rubylight/commit/2d70c0ca464148b0b9f4b424aa1ba6a68d1793cf))
- Protect the folder backup during restore and failed writes ([0f36fcbb](https://github.com/RamazanKara/Rubylight/commit/0f36fcbbc6acecfccd7972806869d8696db91b46))
- Keep game resets and screen profile overrides intact ([d4f01202](https://github.com/RamazanKara/Rubylight/commit/d4f0120257390e58c917f014b63af8eed29fbe79))
- Batch library shortcut updates and reuse cover credentials ([0a7924a1](https://github.com/RamazanKara/Rubylight/commit/0a7924a12994c961093e956b946935440960d559))
- Preserve temporary touch layouts and show where edits go ([90955028](https://github.com/RamazanKara/Rubylight/commit/909550289f9fd2cd4470955306aad3bcc6c55933))
- Expose individual PC keyboard keys to TalkBack ([5cc338fc](https://github.com/RamazanKara/Rubylight/commit/5cc338fc9d798df2ccc215a423928df78f4893a9))
- Answer the latest manual update check in Settings ([0ccdb8ec](https://github.com/RamazanKara/Rubylight/commit/0ccdb8ecce4850db8360d11dcfaa47f935943dcb))
- Stop each controller’s fallback rumble on time ([54eb2623](https://github.com/RamazanKara/Rubylight/commit/54eb2623ccf247ac339370d32a5b2c5ef292c2be))
- Refuse nonempty download destinations before writing ([d570365a](https://github.com/RamazanKara/Rubylight/commit/d570365a0b5cf777a1309ac3c36ddc8c4d39d229))
- Forget the old packet size on a direct network switch ([8253b702](https://github.com/RamazanKara/Rubylight/commit/8253b7024ecfaca9c47057f0455212cf79f549a2))
- Recognize physical keyboards in Settings ([2bf83eb3](https://github.com/RamazanKara/Rubylight/commit/2bf83eb3db11b9e89be56a1cbf8fa30edca7a6f9))
- Keep digital pad presses through unrelated axis events ([b0da42e9](https://github.com/RamazanKara/Rubylight/commit/b0da42e955c0f78d23a2f9defe63db2891e0b1e9))
- Match DualSense Edge USB paddles to desktop sides ([ac39690c](https://github.com/RamazanKara/Rubylight/commit/ac39690c8d69f1eb594a79e93a7b3cf2e980163c))
- Close the current Add PC spinner when the PC answers ([3dfd2527](https://github.com/RamazanKara/Rubylight/commit/3dfd25276adfffbe4d97de6988485d13ce8e2f7c))
- Let Back leave a stalled Help page ([ce8d98e1](https://github.com/RamazanKara/Rubylight/commit/ce8d98e15338bcdc03a61fffbd0cf377b4508080))
- Keep the focused Home search filter across library changes ([a1b85244](https://github.com/RamazanKara/Rubylight/commit/a1b85244fca62f3880b803799a530ba0f3d4af03))
- Leave focus in search when a PC library arrives ([5737f181](https://github.com/RamazanKara/Rubylight/commit/5737f181d6fd4b83c399b24e1e1facbac0f7cd86))
- Restore All games filters and local sorting with the window ([41d5d80e](https://github.com/RamazanKara/Rubylight/commit/41d5d80e2d9376d1f297cd5e0a20a3d6ff08b3ba))
- Keep TV Play controls out of focus behind search ([eeeaae92](https://github.com/RamazanKara/Rubylight/commit/eeeaae92a1d245cf0f6cab8b9bd15fd6aaeff117))
- Reject incomplete folder listings before writing ([74dc4485](https://github.com/RamazanKara/Rubylight/commit/74dc44858c80f2b289f5bacddba48eb0ffb6fb1b))
- Stage latency logs in reclaimable storage ([37f99b33](https://github.com/RamazanKara/Rubylight/commit/37f99b33c2699e3ea056e95f77d9d9fe5406feaf))
- Check unopened download destinations before cleanup ([add9e6f5](https://github.com/RamazanKara/Rubylight/commit/add9e6f504ace10f708dbe1b6bfdaa6ab9b30353))
- Forward changed captions for the same local image ([a2e75e72](https://github.com/RamazanKara/Rubylight/commit/a2e75e726eecd440a31f1cafb91a1e4ed662141f))
- Preserve pending images when focus returns ([f03eaf8c](https://github.com/RamazanKara/Rubylight/commit/f03eaf8c71b6c301a2ad47da5b814dbd03177269))
- Preserve the decoder watchdog duration in hang reports ([94c4c3ef](https://github.com/RamazanKara/Rubylight/commit/94c4c3efec817d0e52ab01c786312ba729a6de8a))
- Check picked documents before writing or deleting them ([e2a4f12c](https://github.com/RamazanKara/Rubylight/commit/e2a4f12c5d32e701dfd67ebb1c0ca69f4fab5751))
- Allow intentional overwrites and stage picked downloads ([87caf480](https://github.com/RamazanKara/Rubylight/commit/87caf480b3d1025dc06cb968c74f25ea1be409b8))
- Show what happened after Android opened a forwarded device ([38f1c4fb](https://github.com/RamazanKara/Rubylight/commit/38f1c4fb7ebae43a688a44db455bd7680dc838ce))

**Windows, Mac and Linux**

- PyroWave goes through the text tables, one unused text leaves ([7669cb62](https://github.com/RamazanKara/Rubylight/commit/7669cb6231b3020ab41a3ce929e841a2e8f99d5d))
- Every native decoder's NV12 output is tried before the first picture ([2eaa5933](https://github.com/RamazanKara/Rubylight/commit/2eaa593389341cd6ea0b7da37ea7e5037ca4d23d))
- A window that ends gets its turn to save beside one that keeps saving ([893b893c](https://github.com/RamazanKara/Rubylight/commit/893b893ca46e65372521e901cbc321e6025d4190))
- A prepared decoder keeps its device without queues, and a reset one is made anew ([893755b0](https://github.com/RamazanKara/Rubylight/commit/893755b02cb9e0042529c77de52738fb26bfb5de))
- The graphics chip's own search is there from the next stream on ([e2647e74](https://github.com/RamazanKara/Rubylight/commit/e2647e74c97535a9c957b1c97533e1c909fca45a))
- The pointer moves evenly over a still desktop with frame generation on ([6712f249](https://github.com/RamazanKara/Rubylight/commit/6712f249f94d3a4b3c75a4f83167104b5495015d))
- Reuse decode timing storage and consumed D3D11 events ([86d20ca6](https://github.com/RamazanKara/Rubylight/commit/86d20ca652ef950198cacb4bfd289f3e0507d963))
- Preserve the renderer of a stalled shared PyroWave decoder ([a27cf731](https://github.com/RamazanKara/Rubylight/commit/a27cf731d4bd1838176093eb45c4a75c298cde9e))
- Keep explicit SDR pictures out of PQ conversion during HDR startup ([c1569006](https://github.com/RamazanKara/Rubylight/commit/c156900686c2068d0833d9cd552de5d8f6430c53))
- Keep each click with the guest or item the player chose ([da9c43d8](https://github.com/RamazanKara/Rubylight/commit/da9c43d85abb44dca4939c16f84dce1cd3746f08))
- Queue guest decisions in order and retire expired prompts ([70274d77](https://github.com/RamazanKara/Rubylight/commit/70274d7702fca1677416221f7660ca2175ce8724))
- Handle Guide and join requests on both split-screen PCs ([4063538d](https://github.com/RamazanKara/Rubylight/commit/4063538d1477ade81a57982f0662bea1111b8619))
- Ask the PC for its banner before using cached fallback art ([ba158ba5](https://github.com/RamazanKara/Rubylight/commit/ba158ba580402377436977dd7563b768ea0b2286))
- A slow finger moves the pointer and scrolls ([a6ca096e](https://github.com/RamazanKara/Rubylight/commit/a6ca096e285c4c3b422fb628c4503f14ff5bd509))
- Space out checks for held buttons on idle controllers ([37efc36e](https://github.com/RamazanKara/Rubylight/commit/37efc36ec32dcaa3258d187298418178629b8041))
- Keep refused controllers out of mouse and shortcut input ([11ad4e3e](https://github.com/RamazanKara/Rubylight/commit/11ad4e3edb89d20deaab206c0ce653b71062dedd))
- Time the PC command cooldown from submission ([95e8d05c](https://github.com/RamazanKara/Rubylight/commit/95e8d05c6b3cb6ab60c9394d40199c51a22f9a4a))
- Preserve settings and recover profiles individually ([01d7ca45](https://github.com/RamazanKara/Rubylight/commit/01d7ca45a10989259a59e7aa6970367205f29b1d))
- Move playback cleanly and probe the selected receiver ([baac6517](https://github.com/RamazanKara/Rubylight/commit/baac65172b48d007c4c7495f69f3ea35603accc5))
- One stroke, with its first pressure ([aa3bff83](https://github.com/RamazanKara/Rubylight/commit/aa3bff8319df76c984de475241a86c28ed11a0cb))
- A failed claim is tried again, not reported as ready ([bee50fd2](https://github.com/RamazanKara/Rubylight/commit/bee50fd2a18ecc74f67bca30f6a88aec4dd8c9fa))
- A monitor that left ends the second stream ([45462968](https://github.com/RamazanKara/Rubylight/commit/454629685368c5c341e7555e8836ec081f4dceae))
- Hide endpoints until all interfaces are claimed ([51c18962](https://github.com/RamazanKara/Rubylight/commit/51c18962148256ebb01ddc0b01d95961e49b5466))
- Remember both monitors before starting the companion ([0b4e0f6b](https://github.com/RamazanKara/Rubylight/commit/0b4e0f6bc153d9e11860f56dae338a3fd54b7845))
- Offer Reset for custom Recommended values ([cae4dbca](https://github.com/RamazanKara/Rubylight/commit/cae4dbcac8b3c6b01f0a7a3ac2011c089185e331))
- Poll controllers for the settings of each playing stream ([283ca67c](https://github.com/RamazanKara/Rubylight/commit/283ca67cfaad3a06439c95ea3c28283f285145b3))
- Hide Home Wi-Fi rules where network names are unavailable ([06bdcf13](https://github.com/RamazanKara/Rubylight/commit/06bdcf13ab5f8068e1b6c97cfae90db4bba618f7))
- Keep the measured HEVC predicted reference set length ([7657f883](https://github.com/RamazanKara/Rubylight/commit/7657f883cf5923a39e6c120e68b589a50a8c9176))
- Honor the decoder and texture alignment requirements ([b9170f2c](https://github.com/RamazanKara/Rubylight/commit/b9170f2c50ca86c5408fafce3022093fd80d46be))
- Apply saved profiles to direct Steam Controller reports ([65ed2486](https://github.com/RamazanKara/Rubylight/commit/65ed248624e59523515593a61c7339c56357b3de))
- Boost brightness only after HDR reaches the display ([de958a4e](https://github.com/RamazanKara/Rubylight/commit/de958a4ee8365331baf2c700d72fb66d338f92a6))
- Mark join requests announced when the stream takes them ([97e32316](https://github.com/RamazanKara/Rubylight/commit/97e32316dfcaee8e51993282d940c814370117db))
- Keep the window lock through slow saves ([fa16b847](https://github.com/RamazanKara/Rubylight/commit/fa16b847e52a9b99c2fc4b8ccc2f835c5b93a352))
- Look for repeats after the game slows down ([0190ea88](https://github.com/RamazanKara/Rubylight/commit/0190ea88d6df802fe166ba6fae2151f0442af38b))
- Keep matching motion across repeated tiles on Direct3D 12 ([a54648ae](https://github.com/RamazanKara/Rubylight/commit/a54648ae91cc6e694831a220b24aaaf6f995fd41))
- Honor a repeated local copy while preparing an image ([7b51cb49](https://github.com/RamazanKara/Rubylight/commit/7b51cb49e1a55a45e7e907e42d4863ee80ff34c4))
- Recover profiles with multiple unreadable options ([920a1d04](https://github.com/RamazanKara/Rubylight/commit/920a1d041419c92900f4596310ab6d201ace4629))
- The pointer moves evenly over a still desktop with VRR on Windows too ([42f83b98](https://github.com/RamazanKara/Rubylight/commit/42f83b98da0ee5d844f5cbb159bf82071ba3286c))

**Linux and Steam Deck**

- A Steam Deck back grip presses one button, not two ([08176404](https://github.com/RamazanKara/Rubylight/commit/081764044883719b92caa71eca36eff58aa3b800))
- The pointer moves evenly over a still desktop with VRR on Linux ([cd420ebd](https://github.com/RamazanKara/Rubylight/commit/cd420ebd1efcf9e61ed507454b633c3f72193e7e))
- Two quick taps on a Steam Deck back grip are two in the game ([a111a204](https://github.com/RamazanKara/Rubylight/commit/a111a204db0b97d573cac5cd793a1df246ac91ce))
- Back off and rediscover a failed Steam Deck reader ([c5119129](https://github.com/RamazanKara/Rubylight/commit/c51191294f4e7de59027e96a4e5cf7d59a7d02ad))
- Search for the Deck sensor outside the picture loop ([a74c7f1d](https://github.com/RamazanKara/Rubylight/commit/a74c7f1d574f8c7c2ef6e2a9cfa5014199cf4e5f))
- Keep polling after a failed wake status request ([ba2d348e](https://github.com/RamazanKara/Rubylight/commit/ba2d348e7f3e405652ff3312401f8744a6293d0e))
- Keep Steam shortcut results and cached IDs in sync ([d9ef6ba9](https://github.com/RamazanKara/Rubylight/commit/d9ef6ba9aaaa602f9fafcfdcf45461c7c74346e2))
- Select VA-API fallback libraries individually ([a1d043a3](https://github.com/RamazanKara/Rubylight/commit/a1d043a37bfae6d3c9a7d89358c9c78eda1bb3f2))
- Release cover data after each read ([6644d9c0](https://github.com/RamazanKara/Rubylight/commit/6644d9c099711f09398924314a5c192e09405f6f))
- Skip reading ordinary covers when listing games for Decky ([730c6bb1](https://github.com/RamazanKara/Rubylight/commit/730c6bb1024b7a914a76ce44c54963b8915894e1))
- Use the live classic cover version in Decky ([f2646ce8](https://github.com/RamazanKara/Rubylight/commit/f2646ce8dac9db4f8a0cff7eb511690a8b5c9950))
- Wait only for displayable HEVC pictures ([49d7beca](https://github.com/RamazanKara/Rubylight/commit/49d7beca9e8ca5112de53c9b8aee3d3cd1bc3dae))
- Honor Steam Deck mappings for direct grip and trackpad presses ([e3c24249](https://github.com/RamazanKara/Rubylight/commit/e3c24249411b87697db049d75553e7fd99f8456c))
- A stream as fast as the screen no longer queues on a Wayland desktop ([d9460406](https://github.com/RamazanKara/Rubylight/commit/d9460406499e3bfe6c30ff7a75084ec648bb74e7))
- Pictures run into a VRR screen's own refresh less often on a Wayland desktop ([9a37416b](https://github.com/RamazanKara/Rubylight/commit/9a37416bf2d720f98aebc1d506446b6b59b2bddd))
- A game's start lets no second picture on its way on a Wayland desktop ([93d1fc37](https://github.com/RamazanKara/Rubylight/commit/93d1fc37dd8f6dfdcc363a8683e454f23acdde97))

**Mac, iPhone, iPad and Apple TV**

- Frame generation on Apple devices reads every picture filtered ([50c06716](https://github.com/RamazanKara/Rubylight/commit/50c0671674184b1128cb7d3ea021ec05b8d2e4f7))
- VideoToolbox's motion search answers to the pixel, for the chip's own only ([ef3e3904](https://github.com/RamazanKara/Rubylight/commit/ef3e3904a4d098063aaf80cfde71855d98579caa))
- Frame generation goes on when VideoToolbox never answers ([1a6b2dc4](https://github.com/RamazanKara/Rubylight/commit/1a6b2dc4f0a08197412d29afc7aff98b63d53cbc))
- Publish direct VideoToolbox callbacks in forward order ([965ac745](https://github.com/RamazanKara/Rubylight/commit/965ac7451b6b656ce56b64982c0d2d6166031f9b))
- Upload software Main10 pictures after a Metal decoder fallback ([0e6d9b9f](https://github.com/RamazanKara/Rubylight/commit/0e6d9b9fd68f9c1212c714c616936854b1fe4db8))
- Own queued SDL text and expire it on interruption ([65beba1c](https://github.com/RamazanKara/Rubylight/commit/65beba1c81e7f1eb5760308b2ac90cf5d3c56716))
- The pointer turns with a flipped picture ([47596b89](https://github.com/RamazanKara/Rubylight/commit/47596b89256ec6dfeff626456d49e07dd9f261d8))
- Full brightness only while the picture is HDR ([371e4f66](https://github.com/RamazanKara/Rubylight/commit/371e4f66f34de51797d82789ad12d9f946ad0528))
- Keep the picture at the top beside the cutouts ([b97e5557](https://github.com/RamazanKara/Rubylight/commit/b97e55579bb6aacb9a0b3f3ce24e067a42830a3f))
- Forget Pencil double-taps between streams ([f062433b](https://github.com/RamazanKara/Rubylight/commit/f062433b4ae30da06bf7d66752d8098accdabea0))
- Hide unavailable AI troubleshooting in Settings ([ac2a8f39](https://github.com/RamazanKara/Rubylight/commit/ac2a8f39e9586c2925030e4793c304cfec524c91))
- Keep a deferred suspension until input is released ([6cc01afd](https://github.com/RamazanKara/Rubylight/commit/6cc01afd32ae4650c1ccfbd3fd8eb3cc2be1c593))
- Retry a refused audio activation after an interruption ([6a63533d](https://github.com/RamazanKara/Rubylight/commit/6a63533dca80d3610e0d43d2b3fa06451cd8fd2b))
- Translate the Apple TV remote’s Select hint ([f4103520](https://github.com/RamazanKara/Rubylight/commit/f410352031d0abe56633f8d60723d8d1724a8c6b))
- Report Metal’s actual search size and select block medians directly ([0a6bfa30](https://github.com/RamazanKara/Rubylight/commit/0a6bfa30afa7895fa14e1408cdfa643c9bcd5997))
- Count Metal search time when the next picture arrives ([8815ff4d](https://github.com/RamazanKara/Rubylight/commit/8815ff4d3aea568ae8d2d36b563912497e22ad3c))
- Require OS 26 for VideoToolbox motion estimation ([376d7fb7](https://github.com/RamazanKara/Rubylight/commit/376d7fb7676e655af37ecb36d600e2e4cefb37e6))

**LG TVs**

- Start on TVs whose GPU only has OpenGL ES 2.0 ([#466](https://github.com/RamazanKara/nightjar/issues/466)) ([0e144df2](https://github.com/RamazanKara/Rubylight/commit/0e144df2c4ed1286074a4990daab008d32cb4e55))
- Release LG TV shortcuts even after the modifier is up ([51a9f347](https://github.com/RamazanKara/Rubylight/commit/51a9f347fb2e34b680948067ffb8300a65bbbac2))
- Combine controller input per player and honor Controllers Off on LG TVs ([a28e9b19](https://github.com/RamazanKara/Rubylight/commit/a28e9b198b47da4642882488ba318a8d78c1d1f1))
- Follow the legacy picture and respect manual keyboard ownership ([3faf7a06](https://github.com/RamazanKara/Rubylight/commit/3faf7a06a65ed5253c631cc5d929a4080cb3952d))
- Leave unavailable network rules out of Profiles ([9026555f](https://github.com/RamazanKara/Rubylight/commit/9026555fafc99144f7361f1a6775f92291de227d))
- Measure frame loss over the whole sample ([092526ab](https://github.com/RamazanKara/Rubylight/commit/092526ab9a4af3ad0ac64e00359df78219d7dc05))
- Suspend controller navigation and animation when leaving the app ([a0b5f8b5](https://github.com/RamazanKara/Rubylight/commit/a0b5f8b5b5b6f97575951d983f4d1ff2010c8ef7))
- Share the first library request after pairing ([c78f39cd](https://github.com/RamazanKara/Rubylight/commit/c78f39cdcef29946d77a811082ba4f62831995dc))
- Announce shared controllers without a mutable registry borrow ([d1be5d9c](https://github.com/RamazanKara/Rubylight/commit/d1be5d9c9367941f76146048b25ec878a5ed35f9))

**Several platforms**

- A screen that shows pictures twice no longer fills its queue while drops are paused ([f977dc90](https://github.com/RamazanKara/Rubylight/commit/f977dc909f3959972ea806f91872adac1aa4b4c4))
- A wait that falls by more than one drop gives back moved by itself ([81308be0](https://github.com/RamazanKara/Rubylight/commit/81308be0b047fcf3d222c216697a6e4830a402c3))
- Split screen finds titles spelled with full stops ([d0023a5a](https://github.com/RamazanKara/Rubylight/commit/d0023a5a99192a800db05e3a5742158f392cadb0))
- Ctrl+Alt+Del is not offered where it logs out ([a7a3aac9](https://github.com/RamazanKara/Rubylight/commit/a7a3aac9883f201b7f6255459e2019753c49e119))
- A shortcut with only a PC's name asks which PC it means ([27609757](https://github.com/RamazanKara/Rubylight/commit/27609757f4b4f6cd6f51c43027f0d839408dea99))
- A mouse move behind a waiting click stays behind it ([8871b2b5](https://github.com/RamazanKara/Rubylight/commit/8871b2b55794c218fa30b091e1fbead3d3c808ac))
- A direct move no longer overtakes the click it follows ([314b0b59](https://github.com/RamazanKara/Rubylight/commit/314b0b591e115756debb742280cd714a48198372))
- A finger lifted during a network gap is lifted on the PC ([304600b4](https://github.com/RamazanKara/Rubylight/commit/304600b445dbb0d6b50e9511cb7623cc8dfcc620))
- A controller that joins in a network gap stays connected ([aaa38c7a](https://github.com/RamazanKara/Rubylight/commit/aaa38c7afadb11fbe19eb76b5c479921b3031c7f))
- Two quick taps on the touchpad are two clicks, not three ([37a7cdd6](https://github.com/RamazanKara/Rubylight/commit/37a7cdd60136bd3e6ab93b4effd7deae45816345))
- The automatic bitrate waits longer after each failure at the top ([34f65ade](https://github.com/RamazanKara/Rubylight/commit/34f65ade37ba817c38fe27db8dbb8430790bebb9))
- The mobile data limit holds for bitrates set during a stream ([2768c82e](https://github.com/RamazanKara/Rubylight/commit/2768c82e057a5a1f3be6790e090281afee59da00))
- Preserve every drag boundary in longer input backlogs ([a8e2ab8a](https://github.com/RamazanKara/Rubylight/commit/a8e2ab8a28092428eae4fa09e2611183d398e05a))
- Bound controller touch recovery across long network gaps ([ca17309b](https://github.com/RamazanKara/Rubylight/commit/ca17309b8330030bbc5c1c00a8cf6c79622539c2))
- Stop gyro turns when opening the controls ([5ecc0e2f](https://github.com/RamazanKara/Rubylight/commit/5ecc0e2fd6cb258d99a5d2fa081c4894583babf7))
- Restore controller lights after a game sets them ([f8a91d7f](https://github.com/RamazanKara/Rubylight/commit/f8a91d7fc4d7f6b6261f3c9b296b5accbf4cb24d))
- A folder is not called empty while more pages follow ([0dce938e](https://github.com/RamazanKara/Rubylight/commit/0dce938e8a2fff6cb1fd1d2ce5f0b3f607a2cfab))
- Keep the newest copy and distinguish updated files ([77114f3f](https://github.com/RamazanKara/Rubylight/commit/77114f3f2dc4638a351b15a146298ef0c282b704))
- The keypad's Enter stays the keypad's ([d6baa31f](https://github.com/RamazanKara/Rubylight/commit/d6baa31fa0b3d284f37f199749f3b2d4b6fad654))
- Let players test a controller without moving the menus ([0f9e9067](https://github.com/RamazanKara/Rubylight/commit/0f9e9067a9deefe3009d58e944d1005db1119ef1))
- Keep the HTTPS launch peer for stream setup ([7e76796e](https://github.com/RamazanKara/Rubylight/commit/7e76796e2b715d9185fcc87a7633fd2f9fc9def9))
- Release cancelled mDNS probes when forgetting a PC ([0cfa6cce](https://github.com/RamazanKara/Rubylight/commit/0cfa6ccea82250053fa9ebe8e80b8e165b4248c7))
- Send to IPv6 targets even when IPv4 is disabled ([b7aaa899](https://github.com/RamazanKara/Rubylight/commit/b7aaa89985cae27f5ecbb8b230463c8ce0e4cb17))
- Poll the live tunnel on the ports it opened ([0cd86e7a](https://github.com/RamazanKara/Rubylight/commit/0cd86e7a1854f877bed8e05ab62ac8841045fc86))
- Let another relay try when no packet left the first ([913706b3](https://github.com/RamazanKara/Rubylight/commit/913706b3fc8a01c5e2f6049136418939e0e2d5da))
- Say that the clocks differ when that stops play over the internet ([a516fb39](https://github.com/RamazanKara/Rubylight/commit/a516fb39831f603b86e02c3e15ace43231adec21))
- Match translated stream controls in settings and hints ([d4db5418](https://github.com/RamazanKara/Rubylight/commit/d4db541825b01c478c48228a7cfb68d4fbad18f4))
- PyroWave's automatic bitrate counts on the path to the PC, not on the port alone ([65a62125](https://github.com/RamazanKara/Rubylight/commit/65a621250e137d4bec66eeef7bd19ff69971464d))
- Release persistent VRR hold near the display rate ([e919feb3](https://github.com/RamazanKara/Rubylight/commit/e919feb3ee55f9918e16f90b115f7eedb8a6e2d9))
- Let Remote Input connect without a live video encoder ([485bca41](https://github.com/RamazanKara/Rubylight/commit/485bca41b6e264a895fe96d4967447103cbd717d))
- Keep timing CSV text in a single column ([c2382cfd](https://github.com/RamazanKara/Rubylight/commit/c2382cfd3b617209cbe8a59a826e5d657e65862e))
- Show the PyroWave fallback once per stream ([17987b0f](https://github.com/RamazanKara/Rubylight/commit/17987b0f9cfe4803d9d062f78d007e07208601d9))

</details>

## New in 8.1.3

**The smoothest Nightjar yet on Android: Balanced gives you wonderfully even motion from the first start, and the new Ultra low latency is there when every millisecond counts.** And your next streaming PC can run Linux: [Rubylight 8.1.3](https://github.com/RamazanKara/Rubylight/releases/tag/v8.1.3) makes it happen.

### Thank you!

- **Lenny** (@lennybakkalian) wrote the setting that keeps the mouse wheel vertical on a Mac while Shift is held ([Rubylight #368](https://github.com/RamazanKara/Rubylight/pull/368)). A first contribution. Welcome!
- **Karan Misra** (@kidoman) brought PyroWave's Metal decoder to Nightjar for Mac ([Rubylight #301](https://github.com/RamazanKara/Rubylight/pull/301), [#314](https://github.com/RamazanKara/Rubylight/pull/314)). Now it is the default on Apple silicon.
- **harleybong** (@harleybong) measured Nightjar's decoder switches on the Exynos 1380 and found the one that helps ([#455](https://github.com/RamazanKara/nightjar/pull/455)).
- **@VirtualGIT20** looked closely at the TV app and sent the photos that made the focus frame easy to fix ([#445](https://github.com/RamazanKara/nightjar/issues/445)).
- **@what9000**, **@Dur-K** ([Rubylight #291](https://github.com/RamazanKara/Rubylight/issues/291)) and **@malcommoniz** ([#456](https://github.com/RamazanKara/nightjar/issues/456)) compared frame pacing on their own devices, over and over, and helped Balanced become as good as it is.
- And one player had just switched from Moonlight and asked about a weak subwoofer. That question led us to the missing bass.

Joar Fogler and ouryuk brought Rubylight to Linux, and [its notes](https://github.com/RamazanKara/Rubylight/releases/tag/v8.1.3) thank them. Found something yourself? [Tell us](https://github.com/RamazanKara/nightjar/issues/new/choose), the next version may well have your name in it.

### What's new

- **Smooth from the first start.** Balanced is the new default frame pacing on Android and Android TV. In our measurements it cut uneven pictures to a fifth at 120 fps and to a quarter at 60 fps, for about 4 and 6.5 ms more delay. Already using Nightjar? Your setting stays, and Nightjar asks you once if you want to switch.
- **Ultra low latency, for those who feel every millisecond.** Nothing is held back: each picture goes off to the screen the moment it is ready, in our measurements on Android about 4 ms sooner than with Low latency at 120 fps, with motion that is less even. On Android, Android TV, Windows and Linux. What was called Lowest latency is now **Low latency** and works as before, and Lowest delay under **Stream smoothness** is now **Low delay**.
- **PyroWave takes off on the Mac.** It now decodes on the graphics chip of every Apple silicon Mac: in our measurements at 4K and 120 fps, a picture was on its way to the screen after 8 ms instead of 29. Macs that already use Nightjar switch once, and **PyroWave decoder** takes you back to the CPU.
- **No more guessing about surround.** Turn **Hide connection warnings** off, and Nightjar tells you when 5.1 or 7.1 ends up on an output that can only do stereo, and on Android also when **Audio passthrough** would bring it back.
- **MediaTek TV showing only half the pictures?** Try **Full frame rate (TV)** under **MediaTek decoder tuning**, made for exactly that. It can add delay, so return to **Auto** if a game feels slower.
- **Shift and scroll on a Mac.** Switch on **Keep the mouse wheel vertical with Shift**, made for games where you sprint or sneak while you scroll, for all of them or just one. Thanks to **Lenny** (@lennybakkalian, [Rubylight #368](https://github.com/RamazanKara/Rubylight/pull/368)).
- **Update your Linux PC from the sofa.** Nightjar installs new versions of Rubylight there, just as it does on Windows.

### Fixes

- **No more standstill on TCL Google TVs.** On some of them the picture stopped for up to a second shortly after the start. Now it keeps running.
- **Faster on the Exynos 1380.** Samsung devices such as the Galaxy Tab S9 FE decode H.264 and HEVC sooner. Thanks to **harleybong** (@harleybong, #455).
- **A focus frame you can't miss.** On TVs and with a controller it is whole and equally thick in menus, dialogs, lists and Home, and every PC that is online has its red button ([#445](https://github.com/RamazanKara/nightjar/issues/445)).
- **The bass is back.** The subwoofer's channel no longer goes missing when surround plays on a controller's headset or an LG TV's stereo output.
- **Dolby Vision on MediaTek TVs.** Nightjar leaves out the HDR10+ data that can keep the picture black when a stream uses HEVC.
- **MediaTek TVs on Auto** no longer push the video decoder to its highest speed, which not every one of these TVs keeps up with.
- **Sound from the first moment.** Nightjar no longer throws away half a second of sound at the start when it has already caught up with the PC.
- **Playback on computers** has less to wait for when several pictures arrive at once.

<details><summary>Under the hood</summary>

- PyroWave early decoding now uses the parser's record count to avoid looking up every block a second time. Missing blocks can still be recovered from the previous picture.
- Nightjar updates the packet count separately when the other video statistics stay the same. The performance overlay still receives the full set of counters.

</details>

## New in 8.1.2

**The performance overlay is much smaller, and you choose its size. On Android, Smoothest video repeats fewer pictures on a busy Wi-Fi, and split screen keeps every controller, bitrate and place.** For games in the background, update your PC to [Rubylight 8.1.2](https://github.com/RamazanKara/Rubylight/releases/tag/v8.1.2) too.

### What's new

- **A game in the background while somebody uses the PC ([Rubylight #335](https://github.com/RamazanKara/Rubylight/issues/335)):** With Rubylight 8.1.2 on the PC and the switch turned on there, your game runs in a Windows session of its own. The PC keeps its screen and its sound for the person in front of it.
- **A smaller overlay, as large as you like:** It is much smaller on Windows, Mac and Linux and a little smaller on phones and tablets. **Overlay size** changes it, and at 100% **Overlay opacity** nothing of the game shines through. On computers the Control Center is smaller too.
- **Alt+Tab here or on the PC, while you play:** **Ctrl+Alt+Shift+G**, or **System keys** in the Control Center, switches where Alt+Tab, the Windows key and similar go. The choice holds until you switch again or the stream starts anew. On Android it needs a physical keyboard, and only some Android versions and devices hand these keys to an app.
- **Vibration for more controllers (Android):** Many wired Xbox controllers now vibrate on devices that can't do it themselves; Nightjar asks during a stream. The Razer Kishi Ultra vibrates in its HID mode, with DualSense haptics.
- **GameSir G7 Pro 8K on Linux and Mac:** Nightjar reads it in its HID mode, with gyro, back buttons and share button ([#451](https://github.com/RamazanKara/nightjar/issues/451)). With the Flatpak, AppImage or tarball, Linux first needs the udev rule from the controls guide.
- **Every controller shortcut in one place:** **Settings → Controller → More settings → Controller shortcuts** ([#452](https://github.com/RamazanKara/nightjar/issues/452)).
- **Home and All games find missing covers** on computers, with your own SteamGridDB key.

### Different after updating

- **On mobile data and metered Wi-Fi, such as many phones' hotspots, Automatic bitrate uses a quarter of the usual bitrate,** but at least 5 Mbps. The stream holds better there, and the picture can be softer. If your line is fast, choose a bitrate yourself: that one stays as it is.
- **The controller mouse is twice as fast on a PC's 4K desktop** (Windows, Mac and Linux, with Rubylight's virtual display or Desktop Duplication on the PC), because it now crosses the screen equally fast at every resolution. If you had raised **Controller mouse sensitivity** for the desktop at 4K, set it back to 100%.
- **On computers, the on-screen keyboard opens by itself only for a text box you reach by touch or with a controller,** not after a mouse click or typing ([#454](https://github.com/RamazanKara/nightjar/issues/454)).
- **On computers with Native touchpad gestures on,** two-finger scrolling and 3/4-finger swipes reach the PC with **Automatic** and **Desktop pointer** too.

### Fixes

#### Smoother motion on Android
- **Smoothest video repeats fewer pictures on a busy Wi-Fi:** The spare refresh for late pictures stays for ten seconds after it was last needed. There, pictures come about 10 ms later on average at 60 Hz and 4 ms at 120 Hz.
- **Smoothest video no longer gets slower during a long stream** on screens that fall behind the PC, such as some Fire TV sticks ([#450](https://github.com/RamazanKara/nightjar/issues/450)).
- **More pictures over a hotspot or an uneven Wi-Fi:** Where the network delivers pictures in bunches, **Balanced** now shows more of them, and more evenly. There, pictures come up to one picture later. It works when the stream is slower than the screen, and with a streaming PC other than Rubylight at every rate, on devices whose video decoder has a low-latency mode.
- **When a device doesn't hold the screen rate Nightjar asks for,** Nightjar now asks for a lower one that still fits the stream, until the stream ends. Before, it kept asking for the same rate, and the picture could stutter.
- **With a refresh rate limit in Android,** Nightjar asks for the highest rate within it. The screen could fall back to 60 Hz.

#### Split screen
- **Each side keeps its controllers, its bitrate and its place,** also when the other side reconnects or ends, on every device. Thanks to **karsyboy** (@karsyboy, [#360](https://github.com/RamazanKara/Rubylight/pull/360)).
- **While one side reconnects, the other plays on.** When one ends, the other takes the whole screen and offers **Split screen** again.
- **Picking a PC that is asleep wakes it,** and a muted microphone stays muted.

#### Windows, Mac and Linux
- **The controller mouse is no longer sluggish:** On Rubylight's virtual display the pointer follows the stick at once instead of waiting for the PC.
- **Variable refresh rate on Fastest lost up to a third of the pictures on some Linux PCs with KDE.** Nightjar notices and shows the stream without tearing from then on.
- **Sharp again in Fullscreen on a scaled Linux desktop (Wayland):** At 200% on a 4K screen, only 1920x1080 were used.
- **Sound comes about 5 ms sooner on Linux with PipeWire.** If it crackles, start Nightjar with `NIGHTJAR_AUDIO_LOW_PERIOD=0`.
- **Covers no longer stay pale** when they arrive while the window is behind another one.

#### Every device
- **Streaming from outside your home:** Nightjar no longer marks its picture and sound packets as urgent there. Some networks drop marked packets, and a stream could then end without a picture.
- **Starting a stream over mobile data or a VPN** hangs less often: Nightjar sends smaller packets there. When a PC's name leads to several addresses and none answers, it tries them once more.
- **Adding a PC by its address also finds a Rubylight that sits beside Apollo or Sunshine on that PC,** and lists it as a second PC. Before, you had to know its port.
- **A key or a reconnect at the wrong moment no longer leaves a key held down** in split screen on computers.
- **Work:** Two fingers on a touchpad scroll, and its displays are called Display 1 and Display 2. With Rubylight 8.1.2 on the PC, ending it says so at once, and what the PC refuses is said in your language.
- **A Bluetooth keyboard that connects or drops out no longer disturbs the picture** (Android).
- **Down goes back to where you were** in the library with a remote or controller (Android).
- **LG TVs with webOS 4:** If a picture above 1080p stays black at a bitrate you chose above 50 Mbps, the next stream keeps the picture and lowers the bitrate.

<details><summary>Under the hood</summary>

- The log and a problem report say how evenly the pictures came on the screen, on Windows and on Linux with Wayland, apart from how evenly the game made them.
- The Debug overlay shows how long the graphics chip really decodes (**Decoded by the chip**, Windows and Linux) and how long the PC's encoder waited for the graphics card.
- If a connection goes silent at a start, the app list comes over a new one after about 2 seconds.
- On Android 12 and older the automatic codec choice goes by when a picture is finished.
- **Vulkan front buffer** avoids broken blocks along the tear line on more devices (Android 13 and later).

</details>

## New in 8.1.1

**On Windows, Mac and Linux, Work no longer stays black. You can choose the picture of every game yourself, and on Android, 120 fps runs more evenly on a 120 Hz screen.** For smooth windows and working dialogs in Work, update your PC to [Rubylight 8.1.1](https://github.com/RamazanKara/Rubylight/releases/tag/v8.1.1) too.

### What's new

- **Choose a game's picture:** **Choose picture** in a game's options gives it another cover on this device, **Desktop** too: one from SteamGridDB with your own free key, one of your own pictures (not on a TV), or Nightjar's tile. **Automatic** brings the usual one back.
- **Choose picture on Windows, Mac, Linux, iPhone and iPad, too:** It is in a game's options there as well, with the same choices.
- **Switch on generated frames while you play:** With Lossless Scaling on your Rubylight PC, turn on **Generate frames** in the Control Center's **Picture** section and pick a **Game frame rate**, such as 60 for a game locked to 60 fps. The PC remembers both for each game. Generated frames add delay, so leave them off where a fast reaction counts. This needs Rubylight 8.1.1 and **Host control** for your device in its console.
- **Split screen with two PCs:** Two games from two different PCs share one screen, side by side or one above the other, each with its own controllers and sound. Start it with **Split screen** beside the PC selector on Home, or add the second PC from the Control Center. It works on Windows, Mac and Linux, and on most phones and tablets from Android 12L on. Thanks to **karsyboy** (@karsyboy, [#343](https://github.com/RamazanKara/Rubylight/pull/343)).
- **Grid or list for a PC's games (Android):** A PC's game list now lets you choose its layout and the size of the covers, whatever streaming software the PC runs.
- **No more grey picture for Desktop:** **Desktop** and **Steam Big Picture** get a tile in Nightjar's own look instead of the PC's old picture, also with other PCs such as Sunshine and Apollo.
- **One package for every LG TV from 2018 on:** If you have webOS 4 and added Nightjar in Homebrew Channel, you don't have to change anything; the new package comes as a normal update.
- **More than 1080p on LG TVs with webOS 4 ([#449](https://github.com/RamazanKara/nightjar/issues/449)):** Choose 1440p or 4K in **Settings**, and Nightjar uses the largest picture your TV can play. On an LG C8 from 2018, that's 4K at 60 fps. Above 1080p, the bitrate you set counts; left on automatic, Nightjar uses at most 50 Mbps there. If it stutters, choose 1080p. **Native** and **Automatic** stay at up to 1080p and 60 fps.
- **"Set on this PC" (Android):** This page in a PC's settings, formerly "Synced profiles & PC overrides", lists what that PC has set for this device and for single games.

### Fixes

#### Work on Windows, Mac and Linux
- **Work could stay black although the PC was ready to show it ([#443](https://github.com/RamazanKara/nightjar/issues/443)):** Nightjar lost the PC's answer and then said that the PC had refused. Now the picture comes.
- **Work's windows stay open when another one opens or closes.** They used to close and come back, and lost their place, their size and the keyboard. This needs Rubylight 8.1.1 on the PC.
- **Work's windows fit on your screen** when they open or grow, also when the PC's screen is larger than yours. The title bar stays in reach and shows the PC's name.
- **Work's windows keep their shape, and a click lands where you see it.** Windows with another shape than the stream looked squashed, with black bars in them, and clicks landed beside the spot.
- **In Work's app windows, Nightjar's toolbar is now a small arrow** at the upper edge. Click it or press **Ctrl+Alt+Shift+R** to open the toolbar. It used to lie over the top of the window, so fields and buttons under it couldn't be clicked.
- **A new Work window opens with its picture.** It used to stand there black for up to a second.
- **The bar in Work's window showed empty boxes** instead of letters. Now you can read it, in every language.
- **If Work has no picture, Nightjar says why** and what helps, and keeps asking the PC.

#### Windows, Mac and Linux
- **Play over the internet works from a PC that runs Rubylight itself:** Nightjar on such a Windows PC now reaches your other PC, too.
- **The Control Center's bitrate slider stays where you put it.** It no longer blinks or loses the controller's selection, and you can go on moving it while the PC answers. A list there closes when you pick with a controller, and the Library's filter lists move one line at a time. Thanks to **karsyboy** (@karsyboy, [#343](https://github.com/RamazanKara/Rubylight/pull/343)).
- **Right colors after an HDR stream on a Mac, iPhone or iPad ([Rubylight #315](https://github.com/RamazanKara/Rubylight/issues/315)):** The next stream without HDR was too bright and pale until you restarted Nightjar, and so was Nightjar itself after the HDR calibration. Now both look right.
- **Covers from SteamGridDB also show on Home and in All games.** If your PC has no cover for a game, the one Nightjar found with your own key used to show only in the PC's own list.
- **The notice that the picture is decoded in software goes away after a few seconds ([#437](https://github.com/RamazanKara/nightjar/issues/437)).** It shows for about 8 seconds and used to stay for the whole stream. The Control Center still says **SW decode**.

#### Android
- **More even motion at 120 fps on a 120 Hz screen ([Rubylight #291](https://github.com/RamazanKara/Rubylight/issues/291)):** With **Balanced** or **Smoothest video** and **Render through Vulkan** off, many pictures were shown twice and others skipped. On an even connection, that happened 3 to 7 times a minute in our test instead of 55 to 98, and on an uneven one it's less frequent, too. In return, pictures show up to about 3 ms later, or up to 8 ms while they keep arriving just before the screen takes them.
- **Smoothest video is more even on slower screens, too:** On a 60 Hz screen, 8 pictures a minute were shown twice in our test instead of 27. In return, pictures show 1.3 ms later on average, and up to 4.5 ms while a game's pictures drift past the moment the screen takes them. While they keep arriving just before it, it can be a whole refresh of the screen, 17 ms at 60 Hz.
- **Balanced is more even on slower screens, too:** On a 60 Hz screen, 6 pictures a minute were shown twice in our test instead of 29. In return, pictures showed 0.9 ms later on average. Nightjar keeps that to about 2 ms in the long run, even if some pictures are then shown twice again.
- **Work on Android works with several programs open.** It shows one window at a time. With Rubylight 8.1.1 on the PC, a program you start from Nightjar comes to the front. The switcher goes on to the next one.
- **Launch in Work tells you when a program is already open.** It used to say that the operation is unavailable. With several windows open, the switcher takes you to the program.
- **Work's picture on Android no longer breaks into blocks, stripes and wrong colors.** In 8.1.0, that happened in program windows as soon as more than a small part of one changed.
- **In Work on Android, a tap lands where you see it.** It used to land beside the spot, most of all in small windows. Each window now also shows as large as your screen allows.
- **With a mouse in Work on Android, a right click opens the menu.** Before, the right and middle buttons were swapped, and they stayed pressed on the PC.
- **Work starts from a PC's own page, too:** Under **PCs**, a PC's **Work** tab said that this version of Nightjar can't start a Work session. Now it starts there as it does from Home.
- **End workstation works at the first press,** also after you started a program in Work. Before, that first press was refused. **Apply displays** works right away then, too, without **Refresh displays** first.
- **The last picture stays while a stream reconnects:** After a short drop, you see it with a small notice instead of the reconnect screen, for up to ten seconds or until you press **Back**. Thanks to **sparky3387** (@sparky3387, [#354](https://github.com/RamazanKara/Rubylight/pull/354)).
- **Bluetooth LE Audio earbuds that sound worse during a stream ([#441](https://github.com/RamazanKara/nightjar/issues/441)):** With such earbuds connected, **Settings → Audio** now has the switch **Play sound as media**. Nightjar then plays the stream's sound as a music app does, which can add a little delay. What 8.1.0 said about the microphone permission was wrong, and its button is gone.
- **A stream comes back after "I forgot my PIN" on the PC,** and your game starts again. This needs Rubylight 8.1.1 on the PC. Thanks to **sparky3387** (@sparky3387, [#350](https://github.com/RamazanKara/Rubylight/pull/350)).
- **If somebody else has signed in to Windows before your stream comes back,** Nightjar says so and leaves it to you: **Try again** starts the game on that account. This needs Rubylight 8.1.1 on the PC.
- **A controller or remote no longer lands on blocks of plain text,** such as while a game starts ([#448](https://github.com/RamazanKara/nightjar/issues/448)). The PIN screens show the selected row or key again.
- **A tap opens the keyboard for a field that's already selected,** such as the one in Windows' Run window. With a mouse, only the left button does.
- **On a TV, Settings shows more rows at once** at the same text size, and the bar on top is lower ([#445](https://github.com/RamazanKara/nightjar/issues/445)). **More settings** now selects its first entry instead of jumping past it.
- **The bitrate settings follow the codec:** up to 8000 Mbps with PyroWave, 2000 with the others. Your PyroWave bitrate stays saved.
- **The bitrate goes on adapting to the network after a reconnect.** It stopped if you had changed only the frame rate during the stream.
- **When the PC can't show Work,** Nightjar says so and what helps. It used to say that no window was open.
- **Report a problem says more about uneven motion:** how many pictures nobody saw, and how often one was shown again.
- **Report a problem names the HDR format ([#360](https://github.com/RamazanKara/nightjar/issues/360)),** such as HDR10+, and says why HDR10+ or 4:4:4 wasn't used. Windows, Mac and Linux do the same, and their statistics now show packed 4:4:4 as 4:4:4 instead of 4:2:0.

#### Every device
- **Typing goes on while a Work window opens:** Nightjar holds what you type until the window is ready and sends it in order. Before, those letters were lost.
- **Quick Suspend names the anti-cheat ([Rubylight #342](https://github.com/RamazanKara/Rubylight/issues/342)):** When one keeps the PC from pausing a game, Nightjar says which, if the PC has Rubylight 8.1.1. With **Auto Quick Suspend on sleep**, Android also tells you afterwards that the game kept running, and why.
- **OLED black:** Groups of settings now stand out from the black page.
- **A stream goes on when a firewall blocks its control connection.** **sparky3387** saw Windows do this on their PC when it changed the network from Public to Private. With Rubylight on the PC, Nightjar now moves to a new port after about 3 seconds. In 8.1.0, the stream ended after about 11. Thanks to **sparky3387** (@sparky3387, [#349](https://github.com/RamazanKara/Rubylight/pull/349)).
- **The stream menu shows the right bitrate after Stream Doctor lowered it.** If the frame rate was changing at that moment, the old number came back.
- **A game's page no longer shows a time to beat of thousands of hours.**

<details><summary>Under the hood</summary>

- A PC that rounds the bitrate got the same request every half second. The slider now keeps the PC's own number until you move it.

</details>

## New in 8.1.0

**Nightjar 8.1 has a new look and a red icon on every device, with your last game right on Home. Your controls stay steadier on a poor connection, and away from home it finds your PC sooner.** Coming from Moonlight, you no longer have to pair your PCs again.

Update your PC too: what is marked with **PC** needs [Rubylight 8.1](https://github.com/RamazanKara/Rubylight/releases/tag/v8.1.0). There, your game also keeps its display when the connection drops.

### What's new

- **A new look:** Home opens with the game you played last, its art fills the screen, and one button resumes or starts it. Every game has its own page. While a stream starts, you see how far it is, and if it can't start, why and what helps. It works the same with touch, a controller and a remote, in dark, light, OLED black and high contrast.
- **A clearer Control Center:** Eight sections, Quick, Picture, Audio, Clips, PC, Controller, Guests and Power, with large tiles for what one press does. It also says what is wrong with a stream and what you can do.
- **Steadier controls on a poor connection (PC):** A lost packet no longer holds up a button press or freezes the sticks until it was sent again. The next one, a few milliseconds later, brings what is missing, for mouse and keyboard too. After a short network dropout, presses also reach the game sooner.
- **Keep pressing, it still reconnects:** Buttons you press as the connection drops no longer cancel reconnecting. In our tests, after 10 and after 30 seconds without Wi-Fi, the stream came back by itself 6 to 10 seconds after the Wi-Fi did, and the buttons worked from the first picture. To stop reconnecting, let go for a second, then press Back.
- **Streams start sooner (PC):** Nightjar and the PC now prepare more at the same time. In our tests over Wi-Fi, with everything already running, the first picture came 0.53 seconds after **Play**, instead of 0.72 with 8.0.2. The sound starts sooner by as much.
- **Back at your PC sooner away from home ([#440](https://github.com/RamazanKara/nightjar/issues/440)):** With **Play over the internet** on, on the PC and in Nightjar, it looks for the PC over the internet from the first second, no longer only after several failed tries, and the PC's row says so. Phones, tablets and TVs that only ever connect through a VPN such as Tailscale are now set up for it too ([Rubylight #336](https://github.com/RamazanKara/Rubylight/issues/336)).
- **Shortcuts from your controller ([#381](https://github.com/RamazanKara/nightjar/issues/381)):** Give a saved keyboard shortcut a combo such as Select + X. You can also choose what sits in each of the eight places of the Hold Start wheel.
- **Magnifier ([#309](https://github.com/RamazanKara/nightjar/issues/309)):** A small window over the stream shows one part of the picture larger, such as a minimap. Drag it, zoom it and resize it. On Android it works when Nightjar draws the stream on the GPU, for example with **Render through Vulkan**. LG TVs and Apple TV don't have it.
- **Washed-out colors in Elden Ring and similar HDR games (PC):** The Control Center says so and can read the picture as HDR10, with Undo. If a game offers HDR only on a real HDR display, one tap plays it there next time.
- **Sound around you, on headphones:** With **Spatial sound** under **Settings → Audio**, a game's surround sound plays around you. Your device does it where its system can: Android 12L or newer, with head tracking if the headphones offer it, Windows with Windows Sonic, Dolby Atmos or DTS, and Mac, iPhone, iPad and Apple TV. For other headphones, and on Linux, the PC's headphone surround does it. Off by default. LG TVs don't have it. On Android the sound arrives more than a tenth of a second later.
- **Coming from Moonlight (Windows, macOS, Linux):** Nightjar can use the PCs of the Moonlight on the same computer without pairing again. The first start offers it when it finds Moonlight, and it stays under **Add PC → From Moonlight**. In the Flatpak you choose Moonlight's file there.

### 30 fps games on Android

- **Games that hold 30 fps move more evenly on Android:** With 8.0.2, they were less even than with 7.9.7. With **Balanced** and **Smoothest**, on screens of up to about 60 Hz, Nightjar now keeps their rhythm itself. In our measurements at 60 Hz with **Balanced**, 106 pictures a minute were uneven with it and 169 without, in two streams one right after the other. The Wi-Fi in this test has short stalls of its own, and they are included in both numbers. With it, the pictures showed about 3 ms later on average, about as late as with 7.9.7 and 8.0.1. **Lowest latency**, the default on Android, stays as it is, so choose **Balanced** under **Settings → Display & image → Frame pacing** if you play games at 30 fps. [How it works](https://github.com/RamazanKara/nightjar/blob/main/docs/video-and-latency.md#games-at-30-fps-in-a-60-fps-stream).
- **If Nightjar can't find a game's rhythm, the PC helps (PC):** It then sends the game's latest picture again in between. In our tests, a test source with an emulator's rhythm, 30 fps in uneven steps, moved more evenly with it on Android with **Balanced**, and showed about 4 ms later.

### Also new

- **Aim with the gyro only while you hold a button:** Choose it under **Settings → Controller → Gyro button**. A click on L3 or R3 can switch the gyro instead. With the on-screen controls on Android ([#439](https://github.com/RamazanKara/nightjar/issues/439)), a button that toggles keeps the gyro on until you tap it again, and LT and the other built-in buttons can be picked too. **Gyro acceleration** there has four curves, from Linear to Strong.
- **Your own Steam account (PC):** While the PC changes to the account you chose for this device in its console, Nightjar says so.
- **The PC follows your foldable (Android, PC, [Rubylight #275](https://github.com/RamazanKara/Rubylight/issues/275)):** With **Resolution** on **Screen size**, opening or closing the device during a stream also changes the PC's virtual display. If the PC can't follow, the statistics overlay says why.
- **See a waiting game update (PC):** A game's card and page say when its update is waiting or running, and how far it is.
- **Tips for your streams:** After a few evenings, Home can suggest one setting that does better on your device, with its numbers and Undo.
- **Find settings by the words you use:** Typing "vsync", "input lag" or "second monitor" finds the right setting. The words are English only.
- **Choose the keys of the PC keyboard (Android, iPhone, iPad, [#398](https://github.com/RamazanKara/nightjar/issues/398)):** Hide F1–F12, the number row or the arrow keys, and the other keys get larger.
- **Games outside Nightjar (off by default):** Your PCs' games in Android TV's own search and a **Continue playing** channel, the last three under Nightjar's icon, and in Spotlight on iPhone and iPad.
- **A link to a game:** **Copy link** on a game's page makes a link for a note, an NFC tag or another app. It opens the page and never starts a game by itself.
- **HDR10+ together with 4:4:4 full color (PC, [#315](https://github.com/RamazanKara/nightjar/issues/315)):** Linux and macOS now also follow the brightness of each scene in HDR10+ streams.
- **Router trouble has a name:** The Stream Doctor recognises a Wi-Fi router that keeps leaving its channel, says how long the Wi-Fi pauses, and what stops it.
- **Smoother streams on TVs that interrupt their own Wi-Fi (Android TV):** Some TVs keep listening for screen sharing and wireless speakers, and each time their Wi-Fi leaves the stream for a moment, about once a second. Nightjar notices it, stops the listening and tells you once. On one TV, the pauses fell from 54 to 3 a minute, and the breaks in the sound from 54 to 2. It needs Android 13 or newer. [What it means for your TV](https://github.com/RamazanKara/nightjar/blob/main/docs/stream-health.md#a-tv-that-listens-for-other-devices).
- **Rumble for more GameSir controllers (Android, [#320](https://github.com/RamazanKara/nightjar/issues/320)):** For models Nightjar doesn't know yet, such as the Lenovo Legion G9, **Controller test** has **Try rumble**. If you felt it, the controller rumbles in streams too.

#### Windows, Linux, Mac and Steam Deck
- **Move to a new computer:** **Settings → App** saves your settings, PCs, profiles and shortcuts to one file with a password and restores them on another Windows, Linux or Mac computer. Your pairings go along if you include them.
- **Start a game from the desktop:** **Create shortcut** on a game's page puts it on the Windows desktop or in the Linux app menu.
- **Decky panel for Steam Deck ([#322](https://github.com/RamazanKara/nightjar/issues/322)):** It shows your PCs' games with covers, puts them into your Steam library, changes resolution, frame rate, bitrate and HDR, and shows live numbers while you stream.
- **Touch screens on Windows and Linux ([#398](https://github.com/RamazanKara/nightjar/issues/398)):** A tap with three fingers opens the Control Center, one with four the keyboard. Both can be changed.
- **Menus you can read from the sofa ([#442](https://github.com/RamazanKara/nightjar/issues/442)):** **Interface scale** now goes up to 400 % in full screen on a 4K screen, and 300 % on a 1440p one. Before, 250 % was the most.
- **Search from anywhere:** Ctrl+K opens the search on every page.

#### iPhone, iPad, Apple TV and Mac
- **Play on a monitor or TV (iPhone and iPad):** A connected display shows the stream full screen, at its own resolution, refresh rate and HDR. The device becomes its touchpad and keyboard.
- **DualSense triggers (iPhone, iPad, Apple TV):** Games can give them resistance, a weapon's pull and vibration.
- **VoiceOver (iPhone and iPad):** The launcher, the settings and the menu of a stream can be used with VoiceOver, Switch Control and Speak Screen.
- **Variable refresh rate on a Mac:** With an Adaptive-Sync display, a fullscreen stream shows pictures at the game's own pace. Nightjar goes back to V-Sync if the display doesn't follow.

#### LG TVs
- **10-bit SDR color:** Smoother skies and gradients without HDR, with HEVC or AV1.
- **The PC's Remote Monitor, Remote Input, Disconnect and Terminate tiles** now do what they say.

### Different after updating

These change without you choosing them.

- **Keep Wi-Fi awake is off:** 8.0 turned it on for everyone, and this update turns it off once, also if you had turned it on yourself in 8.0. Turn it on again under **Settings → Streaming → Connection** if your stream stutters because the Wi-Fi of your device goes to sleep. **Why did my stream stutter?** then offers it. With a 30 fps game it may not notice, so try it yourself there.
- **Nightjar's icon is red:** a folded bird instead of the yellow moon. It is the same app, and your PCs and settings are still there.
- **Slower games can come a few milliseconds later on Android with Balanced and Smoothest:** This is about games that hold a lower frame rate than the stream, such as 30 fps in a 60 fps stream, on screens of up to about 60 Hz. **Lowest latency**, the default on Android, doesn't change.
- **Balanced on an HDMI or USB-C display (Android) waits for the next refresh:** Pictures that arrive just around a refresh show later: with a game at the stream's rate up to half a refresh on average, about 8 ms at 60 Hz and 4 ms at 120 Hz, and with a slower game up to a whole one. In return, it no longer drops several pictures a second ([#334](https://github.com/RamazanKara/nightjar/issues/334)). **Lowest latency**, the default, stays as it is.
- **Sound (Windows, Linux, Apple devices, older LG TVs) waits as long as your network needs:** Less on a steady network, up to 35 ms on Wi-Fi that delivers in bursts, and up to 55 ms on older LG TVs. About 20 seconds after the network calms down it goes back; older LG TVs take ten minutes.
- **Some statistics are counted differently, which makes nothing faster:** **Display wait** and **Host incl. send** cover the last two seconds, so a slow start no longer raises them for up to ten. On Windows, Linux and Mac, **Capture** is now the capture time of every picture. On LG TVs, the "most" value includes a picture's whole wait and can be higher than before.
- **Select and controller combos:** Only if you set such a combo, a short press of Select reaches the PC when you let go, and a long one a quarter of a second late.
- **Start + Select + LB + RB opens the Control Center** in new installations on Windows, Linux, Mac, iPhone, iPad, Apple TV and LG TVs, as on Android. If you already use Nightjar, it keeps leaving the stream until you set **Stream exit shortcut** to **Off**.
- **The on-screen keyboard (desktop)** no longer opens by itself while you play with a controller.
- **The TV's keyboard (LG TVs) opens by itself** when a text field on the PC gets the focus, unless you play with a controller or type on a USB keyboard. **Auto-open keyboard for text fields** turns it off.
- **A Mac with an Adaptive-Sync display uses Variable refresh rate** in fullscreen. Each picture waits a short moment so that it appears in the game's rhythm. Turn **Variable refresh rate** off for V-Sync.
- **Taps with three and four fingers on a touch screen (Windows, Linux)** open the Control Center and the keyboard. **Three-finger tap** and **Four-finger tap** can be set to **Off**.
- **An iPhone or iPad connected to a monitor** shows the stream there. Turn it off under **Settings → Display & image → Stream on a connected monitor**.
- **Text and pictures copied from Work stay on your clipboard** while another window is in front, so that you can paste them there. They go when you leave Work. On Windows, copied text stays out of the clipboard history and the cloud clipboard. [Details](https://github.com/RamazanKara/Rubylight/blob/main/docs/workstation-mode.md#copy-text-and-pictures).
- **Away from home, Nightjar asks public servers sooner:** That is now one second after it starts looking for a PC that offers **Play over the internet**, also when the PC is off. With that setting off, it never asks them. [What they see](https://github.com/RamazanKara/nightjar/blob/main/docs/PRIVACY.md).
- **Mobile data:** Android, iPhone and iPad, and Windows and Linux on a metered network, tell you at most once a day when a stream uses it, also with **Hide connection warnings** on.
- **iPhone, iPad and Apple TV say when a new version is out.** **Check for updates automatically** turns it off.
- **LG TVs open on Home,** as **Startup screen** says.
- **An Android TV that already showed your games on its home screen** keeps them: **Show games outside Nightjar** is on there.
- **Stream tips are on.** **Stream tips** in the settings turns them off.

### Fixes

#### All platforms
- **Work:** A window that the PC stopped comes back by itself, or Nightjar says that it can't (PC). On Android, Work now offers to resume after a Wi-Fi dropout. A copy made in another app reaches the Workstation when you go back to its window, and file transfers go on when a window opens, closes or changes its size.
- **A dropout of a little over ten seconds ended the stream with error 0x80004005:** Nightjar now reconnects, with older Rubylight versions on the PC too.
- **Guests stay out once they are removed (PC):** If the player removes you from their game while your connection is gone, Nightjar says so and no longer asks to join again by itself. If only the connection dropped, it still brings you back.
- **Fewer waits at the start:** Nightjar sends several of a stream's opening requests together. With **Jumbo frames** on, a wired network that passed the test isn't tested before every stream again.
- **The 14 translations were read against the English texts:** Wrong meanings, texts still in English and settings with two names are corrected.

<details>
<summary><b>Android & Android TV</b></summary>

- **Backups forgot choices made for one PC:** They now hold **Display on the PC**, **Adaptive quality** and the game chosen for **Startup screen**.
- **The mobile data notice never showed for most people:** It was tied to **Hide connection warnings**.
- **The bar with Test inputs covered buttons in the touch layout editor ([#439](https://github.com/RamazanKara/nightjar/issues/439)):** You can now drag it away.
- **Installed with Obtainium,** Nightjar leaves updates to it instead of asking a second time.
- **Slow TV boxes and phones with little memory:** Nightjar keeps less artwork in memory and opens Home with less work in its way.
- **Home changed to a blurred cover for a moment after a stream:** It no longer does.
- **Bluetooth LE Audio earbuds sounded worse during a stream ([#441](https://github.com/RamazanKara/nightjar/issues/441)):** Android can lower their sound just because Nightjar may use the microphone. With **Microphone forwarding** off, **Settings → Audio** now offers to give that permission back, on Android 13 or newer.
- **A TV with a wrong heat reading** no longer warns of heat in every stream.
- **Settings on a TV could open with the on-screen keyboard over the page,** which took every key of the remote until you pressed Back. It stays closed now.
- **A stream left with Auto Quick Suspend on sleep could stay black after unlocking ([#444](https://github.com/RamazanKara/nightjar/issues/444)):** It now comes back by itself.

</details>

<details>
<summary><b>Windows, Linux, Mac & Steam Deck</b></summary>

- **HDR on a second monitor (Windows):** Streams now start in HDR when Nightjar opens there. Before, they were refused with “Move this window to the display with HDR on”.
- **Turning HDR on or off in Windows went unnoticed:** HDR calibration now follows at once, AI enhancement and 10-bit SDR color from the next stream on.
- **Streams at 480 FPS and more (Windows)** lose fewer pictures after a network hiccup on a screen with a variable refresh rate.
- **A black or garbled picture with some Linux graphics drivers:** Before the first HEVC or AV1 stream, Nightjar checks that the driver decodes a picture correctly. If not, the next decoder takes over and Nightjar tells you.
- **The first picture on Windows waited for Nightjar's own drawing code:** It is now prepared while Nightjar connects.
- **PyroWave with HDR ran in SDR without a word:** A PC whose PyroWave has no HDR now streams HDR in HEVC. When no HDR codec fits at all, Nightjar says that the stream runs in SDR.
- **Automatic quality turned itself off** while the picture stood still, or when you changed the size on a PC with a **Max encode resolution**.
- **Two open Nightjar windows undid each other's changes** to settings, profiles, PCs, shortcuts and favorites.
- **A PC that was set up again:** Its card offers **Pair again** and keeps its settings, recent games and favorites.
- **Invites:** Opening one while you are away no longer replaces the PC's home address, and pairing the same PC by PIN at the same time now works.
- **Many games, many PCs:** After a fast scroll through a long library, the covers on screen load first. On very large networks, Nightjar lists up to 48 found PCs; those you added or paired always have their place.
- **Files with long Cyrillic or Chinese names (Linux and Mac)** now download, and the number field takes a comma as the decimal point.
- **Installed from the `.deb` or `.rpm`,** Nightjar never said that there was a new version. It does now, and **About** names the command that updates it.

</details>

<details>
<summary><b>iPhone, iPad, Apple TV & Mac</b></summary>

- **Pictures piled up in front of the display (macOS 14 or later, iPhone, iPad, Apple TV):** Now only one waits there, and a second one only while the connection is uneven or with **Balanced**.
- **A finished picture or controller input waited for the next screen refresh (iPhone, iPad, Apple TV):** Nightjar now handles it at once.
- **File transfers stopped when the screen locked itself (iPhone and iPad):** The screen should now stay on. If you lock the device yourself or switch apps, iOS still ends a longer transfer.
- **Exports, screenshots and space (iPhone and iPad):** A new export no longer replaces the last one, older screenshots stay, and Nightjar deletes its copy of a file once it is sent.
- **Mouse speed above 300 percent and the size of the on-screen controls (iPhone and iPad)** now do what the settings say. The phone also vibrates while a controller without rumble is connected.
- **Apple TV forgot the game chosen for Startup screen** when the system cleared the app's storage. It keeps it now.

</details>

<details>
<summary><b>LG TVs</b></summary>

- **Cancel now ends a pairing:** Before, the PC went on asking for the old PIN.
- **Settings that did nothing:** The buttons for the Control Center, the controller's mouse speed, **Overlay opacity**, and an overlay chosen for one PC or game now apply. Settings the TV can't use are gone.
- **Menus shrank after Reset all settings:** They keep the size made for a TV.
- **The TV's own remote reached the PC as an extra controller:** It no longer does.
- **A late first picture when the TV's player wasn't ready in time:** Nightjar asks the PC for a fresh picture at once.

</details>

### Please try again with 8.1

- **Hardware decoding on Windows fails ([#437](https://github.com/RamazanKara/nightjar/issues/437)):** The problem report now names the step that failed, with the error code and the driver's version. Please send a new one: **Settings → App → Report a problem → Save report**.

<details>
<summary>Under the hood</summary>

- **Input when packets get lost:** Every event has a number. Each packet repeats what the PC hasn't confirmed yet, and the PC applies each event once and in order.
- **Uneven connections on Apple devices:** Nightjar learns how early the display needs a picture and asks the PC to aim for that. Only when pictures still arrive unevenly does a second one wait; after 30 even seconds the reserve shrinks again. macOS 13 stays as it was.
- **60 fps on a 120 Hz Mac:** With a Rubylight PC that times pictures to the screen, they are aimed at the right refresh.
- **Sound on Windows:** Nightjar asks for a 5 ms audio period, which helps only with drivers that offer periods below 10 ms.
- **Sound after a network stall (Windows, Linux, Apple devices, LG TVs):** It fades back in instead of jumping, and the delay the stall caused goes away again.
- **Sound at low bitrates (Android):** Nightjar now uses short sound packets from 2 Mbps on instead of 5, so a lost one costs 20 ms instead of 40.
- **Linux decoders:** With **Native decoders** on, a graphics driver that hangs no longer keeps a stream from starting, and a decoder that failed isn't tried again at every reconnect.
- **First picture:** The log has a line for each stream that shows how long each step took.
- **Settings:** The pages of a PC, game or profile no longer list settings without an effect there. **Reset all settings** on desktop also turns off the mobile data bitrate cap. **Use spectator virtual display** is gone, as it never did anything in Nightjar.
- **Command line:** PCs and games are found by name in upper or lower case in every alphabet.
- **Problem reports:** A user name with an apostrophe is hidden completely.

</details>

Something doesn't work, or motion looks worse than before? Please [open an issue](https://github.com/RamazanKara/nightjar/issues/new/choose), attach Nightjar's problem report, and say which device and which **Frame pacing** you use. Thank you!

## New in 8.0.2

**Nightjar 8.0.2 makes motion smoother on Windows, gets you back into a dropped stream sooner, and wakes your PC and starts your game with one button.** On Android you can now aim by turning your device. There are many fixes for Android TV, desktop, iPhone and iPad, and LG TVs.

For the smoothest games, update your PC too: Rubylight 8.0.2 no longer holds back frames when a game's frame rate doesn't quite match the display. [More about it](https://github.com/RamazanKara/Rubylight/releases/tag/v8.0.2)

The Mac, iPhone, iPad and Apple TV versions will follow later. Until then, [Nightjar 8.0.1](https://github.com/RamazanKara/nightjar/releases/tag/v8.0.1) keeps working on Mac, iPhone and iPad.

### What's new

- **Smoother motion on Windows, for a little more delay:** New installations now start with **Balanced** as their **Frame pacing**. When the stream runs at your screen's own rate, motion should be more even, but pictures show about half a screen refresh later: about 8 ms at 60 Hz, 4 ms at 120 Hz. This applies when **Variable refresh rate** is off or your screen doesn't have it. For the quickest response, open **Settings → Display & image**, turn **Variable refresh rate** off if it is on, and set **Frame pacing** to **Lowest latency**. If you already use Nightjar, your setting stays, and Nightjar asks you once if it can't tell whether you chose it and the answer would change something. Linux, Mac and Android stay on Lowest latency; on Linux and Android you can choose Balanced yourself. On an external HDMI display connected to an Android device, it changes nothing.
- **Keys and clicks reach your PC sooner (Windows and Linux):** With V-Sync, they could wait for the next screen refresh, up to 16.7 ms at 60 Hz. On Linux, keys, clicks and mouse movements now mostly go out at once; on Wayland some still wait, more often while the mouse moves. On Windows, this helps keys with **Send system keys** off, and moves and clicks of the desktop pointer.
- **Back into the game after a dropped connection:** The first automatic reconnect starts at once, and it keeps trying while the PC is still closing the old stream. Mac, iPhone, iPad and Apple TV now also reconnect when the network itself goes away, and LG TVs now reconnect by themselves.
- **Play wakes your PC:** When the PC is asleep, the big button on Home (Android) and **Play** on a game (desktop) wake it and then start the game. So does a game you start on desktop from Steam, Playnite, ES-DE or the command line.
- **Nightjar says what is wrong:** No sound, a controller the game ignores or a picture that stands still? The first page of the Control Center names the problem (for problems only the PC can see, update Rubylight to 8.0.2). A stream that fails says what happened and, in most cases, what to do next instead of only showing a code. Each PC says whether you can play it away from home.
- **Aim by turning your device (Android):** In a Look (Mouse) or Look (Stick) touch zone, turn on gyro aiming for all play or only while you hold a custom button.

### Also new

- **Smooth over lost frames (Android and desktop, off by default):** When Wi-Fi drops frames, the last whole picture should keep moving with the game's camera for up to a quarter of a second instead of freezing. Characters hold their pose meanwhile, and edges may blur. Turn it on under **Settings → Video → More**. It needs Rubylight 8.0.2 on the PC.
- **Take your touch presets with you (Android):** Send saved presets to a paired Rubylight PC or save them to a password-protected file, and import them on another device. Your existing layouts stay as they are.
- **More devices:** LG TVs from 2018 and 2019 and the Decky plugin for Steam Deck now have their own downloads. They are listed under **New downloads** below.
- **Dolby format of your choice (Android):** With **Audio passthrough** on, pick Dolby Digital (AC3) or Dolby Digital Plus (E-AC3) for stereo or 5.1, even when your TV also offers PCM. If a stream uses Opus instead, its status line says why.
- **Two streaming hosts on one PC (Android, desktop, LG TVs):** Hosts that share an ID but use different ports keep separate pairings. Thanks to **harleybong** (@harleybong, https://github.com/RamazanKara/nightjar/pull/406).
- **HEVC without copying on a Raspberry Pi 5:** With a custom Raspberry Pi FFmpeg build, `NIGHTJAR_HEVC_DRM_PRIME=1` should show 8-bit HEVC directly on the screen when Linux runs without a desktop. Thanks to **ouryuk** (@ouryuk, https://github.com/RamazanKara/Rubylight/pull/323).
- **Keep a bitrate you changed during a stream:** Choose **Start with this bitrate from now on** under the slider in the Control Center.
- **During a call (Android):** The stream says that it paused the game's sound and your microphone. **Keep playing** turns both on again, for example when you use voice chat on the same device. A phone call always pauses them.
- **Playing with others:** Nightjar says that you are waiting to be let in, and why it didn't work out. Before you take over or quit a game on another device, it says what happens to the stream there.
- **iPhone and iPad:** Pair with the QR code on the PC's Devices page and send files to the PC. Clips, screenshots and downloads are in Nightjar's folder in the Files app.
- **Battery and heat:** The statistics show what a stream takes from the battery and how long the charge lasts (charge and heat only on iPhone and iPad). Nightjar tells you once when heat slows the device down.
- **No controller connected (Android TV and LG TVs):** The connecting screen says so and where to pair one, and Nightjar tells you when the last one disconnects.
- **`nightjar json` (desktop):** Other launchers can read your PCs, games, stream and settings.

### Fixes

#### All platforms
- **A broken picture stayed while nothing on the PC moved:** With **Keep Wi-Fi awake** on, Nightjar now asks for it again within about half a second.
- **Still pictures and the connection warning:** Rubylight 8.0.2 sends a still picture as rarely as twice a second. One lost frame of it doesn't turn the performance overlay's dot red or lower the bitrate.
- **Controllers could wait for other work:** On Android, a slow controller's rumble no longer holds up what else the PC sends. On desktop, a controller whose button you hold is read every millisecond instead of every four.
- **One late packet turned off early loss recovery for five minutes:** It no longer does, so a later loss is repaired sooner. With some older Sunshine hosts, a wrong guess even turned it off for the rest of the stream.
- **Lossless sound stayed off after a long network outage:** With lossless surround or Hi-Res sound, and with **Disconnect timeout** on the PC and **Network dropout timeout** raised, it now comes back within about half a second.
- **A saved PC lost its pairing or was not found:** A PC that Nightjar is connected to keeps its pairing when a clone of it or a second host on it refuses this device. On desktop, a PC is also found again after it got another saved PC's old address.
- **A click landed where the pointer went after it on a poor connection:** It now lands where you clicked.
- **Motion after a still screen started up to 8 ms late with variable refresh rate:** It should now start without that delay.
- **Everyday settings were hard to find:** Video codec, Adaptive bitrate and Frame pacing are on the first Settings page (Frame pacing only while variable refresh rate is not in use).
- **When a PC refuses to pair,** you see its own reason.

<details>
<summary><b>Android & Android TV</b></summary>

- **Coming back to a stream from another app closed it after 10 seconds when the PC didn't answer:** It now reconnects, or stays open with the reason and **Reconnect**.
- **The stream ended when you changed to a screen with or without HDR,** or turned on bold text in the small window. It goes on now.
- **A TV remote took a player slot:** With separate players, a remote that also calls itself a gamepad waits for a gamepad button first.
- **The phone's gyro stayed off after a controller disconnected:** With on-screen controls, it now comes back at once.
- **Steam Controller (2026) went back to moving the mouse, or stopped vibrating after half a second:** Both should be fixed, and several controllers on one puck should each get their own player.
- **Clicks landed beside the pointer with a mouse attached:** With **Mouse mode** on **Automatic**, the pointer now keeps up when you move it slowly with a finger or a controller.
- **Quit game did nothing for a game another device had left running:** It works now, and the question says when another device has the game open.
- **Settings and touch layouts for one game did not always apply:** They now hold wherever you start the game. If you chose the settings with an earlier version, open the game's page once.
- **Calls left the microphone off or let the game's sound in after a reconnect:** Sound and microphone now follow the call.
- **Workstation's picture stayed smeared or black, or the session ended for small reasons:** The picture catches up after a network hiccup, the screen stays on, and the session goes on when the theme changes, you unfold the phone or Android asks for the microphone.
- **AV1 with sound but no picture on some boxes ([#243](https://github.com/RamazanKara/nightjar/issues/243)):** After a decoder hangs, Nightjar sets it up without any low-latency option, which should bring the picture back. You can also turn them off yourself with **AV1 low-latency flags** in **Settings → Advanced**.
- **120 fps looked like 60 on TVs that report 60 Hz ([#231](https://github.com/RamazanKara/nightjar/issues/231)):** **Render through Vulkan** and PyroWave should no longer skip every other picture with **Balanced** or **Smoothest video** once you unlocked the higher frame rate.
- **Sharper colored text was called unsupported on devices with an NVIDIA decoder:** The check now uses a picture size these decoders should accept.
- **Phone performance hints were on although Settings said off:** They are now really off after a new installation. If they are on for you, they stay on.
- **HDR10+ data got through with HDR10 only:** It is now blocked with Vulkan and Frame Warp too.
- **Dead ends when adding a PC, updating or restoring a backup:** Adding a PC goes straight to pairing, invites show their result again after an interruption, a stopped update can be tried again, and a mistyped backup password can be corrected.
- **Large text, TalkBack and turning the phone:** Long choices take a second line, HDR calibration keeps its buttons on the screen, TalkBack names the sliders, and Home keeps your search.
- **Questions before playing:** The first stream no longer starts with a battery question whose button did nothing, and the mobile data warning comes once a day instead of at every start.

</details>

<details>
<summary><b>Desktop & SteamOS</b></summary>

- **Pictures missed their screen refresh although a Rubylight PC timed them (Wayland; Windows and X11 with Balanced with FPS limit or Smoothest video):** The PC now sends them earlier, so far fewer should miss it.
- **Even motion got lost on Linux:** Fractional V-Sync keeps its rhythm on Wayland after a second without a new picture, and pictures are timed to your screen again two seconds after its clock failed for a moment.
- **The launcher ignored keyboard and controller after a stream:** It responds again, and switching away lets go of held buttons, so nothing opens by accident when you return.
- **The last stream never finished closing and blocked the next one:** Nightjar now says to close and reopen the app. On Windows, a 7.1.4 sound output that stops answering no longer blocks a new stream.
- **Buttons you still held for the game stopped a reconnect:** They no longer do.
- **Friends who wanted to join were not always announced:** They are again, and the Control Center has its **Guests** page and the invite, also when the PC lets devices join without asking.
- **An HDR stream ended when the display stopped showing HDR:** It goes on in SDR, and bright parts are no longer cut off there.
- **Changes in the Control Center were lost:** Touch input, on-screen controls, audio haptics and video scaling now stay for the next stream.
- **First start did not find a PC you allowed a little later:** Nightjar keeps looking and offers **Search again**.
- **A minimized stream kept drawing:** It rests now, while sound and input go on.
- **Updates:** Starting without a network no longer puts off the check for 12 hours, and **Update now** works again after an update that did not install.
- **Controller navigation:** The D-pad gets out of text fields again, and closing a dialog returns to the row you came from.
- **Covers and the stream menu did not fit a TV:** The PC cards show the whole game cover, and the menu leaves more of the picture visible.
- **Start did nothing in Work > Overview on an idle PC:** It now sends its request. Resume, Watch, Continue here and Refresh status also work before you connect.
- **Steam Controller (2026):** It should vibrate with every host and controller type, and trackpad clicks in menus should no longer move the pointer.
- **Motion controls did nothing on the Steam Deck:** Nightjar now says when Steam has switched the motion sensor off, and what to change.
- **Nightjar opened on the wrong one of two identical monitors:** It returns to the one it was closed on.
- **Fullscreen lowered an external monitor's resolution or refresh rate (Mac):** It should stay as it is when it already shows the whole stream evenly.
- **Linux without a desktop:** **Fill (crop)** crops instead of squeezing the picture, HDR at Auto no longer stops a start, touches land where you touch, and the PC learns that your display shows HDR. A graphics driver that refuses video planes no longer makes Nightjar crash when a stream ends.
- **Native decoders (off by default):** On Linux they now decode AV1 too and no longer show wrong blocks and colors in some streams. On Windows they lose fewer pictures after a network hiccup on a VRR screen.

</details>

<details>
<summary><b>iPhone, iPad & Mac</b></summary>

- **HDR streams in AV1 looked gray:** That should be fixed on devices that decode AV1 in the chip.
- **Use device motion sensor needed a PlayStation controller first (iPhone and iPad):** It should now work with the on-screen controller and controllers without a gyro, and turn the right way however you hold the device.
- **The keyboard covered the text field (iPhone and iPad):** With a Rubylight PC, the stream should now move up to keep the field visible.
- **The search for PCs did not start again (iPhone, iPad and Apple TV):** It now should when you come back to Nightjar and right after you allow Local Network access.
- **The screen could slow down during a stream above 60 fps, and stayed fast on a still home screen (iPhone and iPad with 120 Hz):** Nightjar now asks iOS for the full rate only while you play.
- **The Work tab showed programs that can't open here (iPhone, iPad and Apple TV):** It is gone for a PC in Workstation Mode, because its programs need several windows.
- **The video decoder was allowed to run slowly to save power:** Nightjar no longer allows that.

</details>

<details>
<summary><b>LG TVs</b></summary>

- **Frozen picture when the TV's decoder stopped:** Nightjar should now say so and try to bring the picture back. On webOS 4.4 the stream ends and Nightjar offers **Reconnect**.
- **Cancel, Resume and Quit did not do what they said:** Cancelling a slow start should no longer start the game anyway, Resume should work for a game the PC doesn't list, and **Quit game when I leave** should really close it, after asking.
- **Waking a PC sent one signal and said nothing:** Nightjar now shows that it is waiting and tries again for up to 90 seconds.
- **A game played on another device started without asking:** The TV now asks whether to continue here, join or stream here too.
- **Buttons that did nothing or only said "not available":** Search again, pairing with a one-time PIN, testing the connection and joining a co-op session should work now.
- **Missing settings:** **PC display**, **Emulated controller**, **Network dropout timeout** and **Mouse speed** are now on the TV too.
- **Messages in English only, and named after keyboard keys:** They now follow your language and say **OK** and **Back**. Holding **OK** on a game or PC opens its options.
- **Full storage or a damaged pairing key:** Nightjar keeps your paired PCs when the storage is full, and offers to pair again instead of closing at every start.
- **Buttons reached the wrong app:** A controller used in another app should no longer operate Nightjar.

</details>

### New downloads

- **LG TVs from 2018 and 2019 (webOS 4):** Add `https://ramazankara.github.io/nightjar/webos44/repo.json` in the Homebrew Channel. The package from the usual address does not start on these TVs, so uninstall that one first.
- **Decky plugin for Steam Deck:** `nightjar-decky.zip`. Install it with Decky's **Install Plugin from URL**.

### Still open: please try again with 8.0.2

- **“Bad Image” error when Nightjar starts on Windows with Smart App Control ([#430](https://github.com/RamazanKara/nightjar/issues/430)):** The DLLs in the ZIP and installer are now signed, because Smart App Control can block unsigned ones. If the error is still there, please tell us the name of the blocked file.
- **Steam's sidebar and the game react to the same button in the Steam Deck's Game Mode ([#429](https://github.com/RamazanKara/nightjar/issues/429)):** Nightjar now leaves the controller to Steam while its sidebar, menu or on-screen keyboard is open. Please tell us how it goes on your Deck.

<details>
<summary>Under the hood</summary>

- **Balanced on Windows and on Linux with X11:** Each picture is shown at the refresh its time on the PC falls on, when the stream is within 2 % of the screen's rate.
- **What Balanced costs on Windows:** Where Windows shows Nightjar's window directly, as it often does in borderless fullscreen, the default, a picture shows about 8 ms later than with Lowest latency at 60 Hz, 4 ms at 120 Hz and 2.5 ms at 240 Hz. With a Rubylight PC that times its pictures to your screen, it can be 6 to 10 ms at 60 Hz. Where the desktop puts the picture together, as in a window, it is only about 1 to 2.5 ms. On a screen faster than the stream, such as 60 fps on 144 Hz, it should add almost nothing. The **Native** and **Enthusiast** presets and `--no-frame-pacing` still use Lowest latency.
- **Why Linux stays on Lowest latency:** On Wayland and with Vulkan, Lowest latency queues pictures for the screen, and Balanced no longer does. There, Balanced should show them sooner, but more of them come out uneven.
- **Linux without a desktop (KMS):** Balanced shows every picture in turn. With a PC that times pictures, every pacing but Lowest latency should now miss far fewer refreshes. Lowest latency is timed as before.
- **Balanced on Android (not the default):** With a PC that times pictures, such as Rubylight, each picture takes the next free refresh. Motion should be more even, for about one refresh more delay.
- **Smooth over lost frames:** The PC sends the camera's movement with every frame, under 0.1 Mbit/s at 60 fps. While it is on, Android upscaling and Dolby Vision give way, as with Frame Warp.
- **Frame processing:** Fewer frame and packet copies, shared decoder state and error correction work, and separate decode and presentation dependencies.
- **AV1:** The native parser reads tile sizes and skips tile data by checked offsets, rejects incomplete groups and recovers at the next sequence. iPhone, iPad and Apple TV without AV1 in the chip use a decoder made for ARM processors.
- **Still pictures:** A PC may send only two frames a second while nothing moves. Loss is now judged once 24 frames of a moving picture or five lost frames have come together.
- **Shared hosts:** Pairing is bound to the selected address, port and certificate from handshake to save.
- **Problem reports:** They say when a button, key, touch or mouse move left late or never reached the PC, never which key or where.
- **Video planes (Linux without a desktop):** When a driver refuses them, the renderer draws an 8-bit stream and a notice says so. A 10-bit or HDR stream ends with a message.

</details>

Something doesn't work, or motion looks worse than before? Please [open an issue](https://github.com/RamazanKara/nightjar/issues/new/choose), attach Nightjar's problem report, and say which device and which **Frame pacing** you use. Thank you!

## New in 8.0.1

**Nightjar 8.0.1 delivers a major upgrade for MediaTek Android TVs, fixes Desktop 5.1/7.1 surround sound downmixing, adds a unified lowest-latency release method selector with Follow PC frame timing, unlocks 256-button virtual controller presets with History & Undo, adds Apple Silicon macOS Game Mode and wakeup fixes, polishes Desktop overlays & Steam Deck controls, and includes a webOS 4.4 legacy testing build in CI!**

### What's new

- **MediaTek Android TV decoder defaults, direct full-range SDR & unified lowest-latency release method (Android):** MediaTek TV decoders now configure cleanly with Android low-latency mode and real-time priority out of the box, wait past MediaTek's initial pre-VUI output format so full-range SDR streams stay on direct output when supported, and add **MediaTek decoder tuning** (Auto, Boost, Off), a unified **Lowest-latency release method** selector (**Standard**, **Follow PC frame timing**, **Fast V-Sync**, **Immediate**) with inline eligibility notes, and **Retry decoder low-latency keys** under **Settings → Advanced → Compatibility**.
- **256 custom on-screen buttons & safer preset editing (Android, #400, #401, #402):** Touch layouts now unlock up to 256 custom buttons and support direct preset overwrite, 5-version History restore, and Undo right after deleting a preset.
- **Individual Nintendo Joy-Con (L/R) vertical mode (Desktop, [Rubylight#325](https://github.com/RamazanKara/Rubylight/issues/325)):** Single Joy-Cons now stream in upright vertical orientation with unrotated stick, shoulder, SL/SR, and gyro/accelerometer axes paired with dedicated Joy-Con (L) and (R) host profiles.
- **Remembered expanded settings & surfaced overrides (Android & Desktop, #422):** Desktop now remembers expanded "More settings" sections across restarts just like Android, and any customized or per-PC/game/profile overridden setting automatically stays visible even when a "More settings" fold is closed.
- **Host-guided on-screen keyboard panning (Android, [Rubylight#308](https://github.com/RamazanKara/Rubylight/issues/308)):** When streaming from a Rubylight 8.0.1 host, Android automatically pans to the focused text field so auto-focused inputs stay clearly above the keyboard.
- **LG webOS 4.4 legacy playback in CI testing builds (webOS, #394, #426):** Adds automatic fallback to legacy NDL v1 video (H.264 up to 1080p60) and stereo SDL audio with bundled libopus, published for now as an optional glibc 2.24 CI testing artifact (`webos44-release`) rather than a standard release asset. Thanks to **harleybong** (@harleybong, #394). Thanks to **harleybong** (@harleybong, #426).

Thanks to **Karan Misra** (@kidoman, https://github.com/RamazanKara/Rubylight/pull/304).

### Fixes

#### Android & Android TV
- **Calmer Keep Wi-Fi awake packet cadence:** Sends fewer return packets during quiet scenes to avoid recurring Wi-Fi batching behavior.
- **Adaptive audio buffering across short network gaps:** Android audio adapts to repeated short network interruptions without raising starting delay or extending gaps while the reserve refills.
- **Immediate touch delivery beside on-screen controls:** Android requests unbuffered touch dispatch beside on-screen controls and sends pointer moves before collecting timing diagnostics.
- **Cleaner Android TV PCs screen & covers:** Shows the full cover art of running apps, keeps remote button hints clear of the selected PC card, keeps covers visible with large text and update notices, and trims the default TV wallpaper raster size.
- **Clearer decoder, compositor, and color diagnostics:** Stream Doctor and recent stream logs explain exactly why vendor low-latency keys were skipped, report SDR and HDR color-aspect mismatches cleanly while ignoring unspecified values, keep measuring post-lock TV compositor judder after callback recovery, and only announce a full-range Vulkan switch after Vulkan creation succeeds.

#### Desktop & SteamOS
- **True 5.1 and 7.1 surround sound restored on Desktop & SteamOS ([Rubylight#299](https://github.com/RamazanKara/Rubylight/issues/299)):** Releases Nightjar's launcher interface-sound audio device before starting a stream connection (and keeps launcher audio closed while connecting) so SDL3 opens the playback device natively at 6 or 8 channels instead of downmixing 5.1/7.1 streams to stereo at lower volume.
- **Workstation Mode Start and Resume from idle/detached PCs (#428):** **Work → Overview** maps unstarted workstations cleanly to ready-to-start, keeps Start and Resume enabled for controllers across both Rubylight 8.0.1 and 8.0.0, hides unavailable Watch actions while detached, and cleans up stale displays/runtimes on host reset.
- **No more accidental tab switches from trigger mouse clicks (#418):** Analog LT/RT pulls no longer switch launcher tabs or hide the cursor on Steam Deck and Steam Controller mouse-trackpad layouts (tabs switch via LB/RB while LT/RT keeps 10× coarse stepping on sliders and the numeric keypad).
- **No bleed-through gamepad input behind overlays (#429):** When another window or overlay (such as Steam Big Picture / SteamOS overlay) covers Nightjar, launcher menus, Launch Curtain, Control Center, virtual keyboard, Radial Quick Wheel, and held-Guide/chord shortcuts ignore gamepad and Steam Controller HID input and clear held navigation repeats on focus loss.

#### macOS
- **No forced macOS Game Mode throttling in fullscreen (#420):** Opts the macOS app bundle out of automatic Game Mode so entering fullscreen on Apple Silicon no longer throttles background audio or disrupts Bluetooth peripherals.
- **SDL3 event-wakeup race & HDR display state updates (#420):** Applies the SDL3 event-wakeup-race and display-HDR-state patches in the bundled macOS SDL3 build so VideoToolbox frame-ready notifications wake the render loop reliably and macOS display HDR state changes propagate cleanly.

<details>
<summary>Under the hood</summary>

- **MediaTek TV Codec2 (`vendor.mtk-codec2.*`):** Auto skips inapplicable mobile `vendor.mtk.vdec.*` presets, `vdec-lowlatency`, `operating-rate=32767`, and `vendor.START.low-latency.enable` (while preserving detection-only AV1/RFI capability reporting via `vendor.mtk-codec2.low-latency-mode`). Boost try 1 drops `operating-rate=32767` while retaining `KEY_LOW_LATENCY=1` and `KEY_PRIORITY=0`. Background `DecoderBenchmark` shares the configure fallback ladder and keys cache entries by MediaTek mode and `VendorKeyHangs` quarantine.
- **Pre-VUI full-range deferral:** Defers MediaTek full-range SDR Vulkan fallback for 5 decoded frames after the initial `onOutputFormatChanged`, preserving prior mismatch evidence on aspectless confirmation formats and handling transient `CodecException` locally after output buffer release.
- **Lowest-latency release method & Follow PC frame timing:** Unifies `list_low_latency_release_mode` (`standard`, `host_timing`, `fast_vsync`, `immediate`) with inline `SettingRules` eligibility reasons, migrates pre-release `checkbox_immediate_release` / `checkbox_fast_vsync` keys, and routes `host_timing` through `HostFrameClock` / `ScheduledRelease` on fixed-refresh direct Lowest latency output (refreshing across mid-stream Vulkan or upscaler handovers).
- **Desktop launcher audio lifecycle ([Rubylight#299](https://github.com/RamazanKara/Rubylight/issues/299)):** Calls `UiFeedbackPlayer::suspend_for_stream()` inside `App::begin_attempt` before spawning `Connecting::start`, suppresses launcher audio while connecting or launching, and restores feedback cleanly on cancel or failure so SDL3 closes its 2-channel physical device before surround stream initialization.
- **macOS bundle & SDL3:** Declares `public.app-category.utilities`, `LSSupportsGameMode=false`, and `GCSupportsGameMode=false`, and patches SDL3 wakeup and HDR display notifications in `macos-deps.sh`.
- **webOS legacy NDL v1:** Probes `NDL_DirectMediaLoad` explicitly before choosing v2 vs v1, tracks stream ownership tokens in `LegacyNdl`, guards SDL audio FFI teardown, and packages a glibc 2.24 `webos44-release` variant.

</details>
