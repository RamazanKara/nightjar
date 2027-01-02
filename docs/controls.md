# Controls

[Nightjar docs](index.md) › [Controllers](index.md#controllers) · [All defaults](settings.md)

This page describes the Android app; [Nightjar for Windows and Linux](#nightjar-for-windows-and-linux) has its own section at the end. On-screen and touch controls are specific to Android. The desktop client takes keyboard, mouse, touchpad, pen and controller input.

Hosts with per-device permissions must grant this device each input type it uses. If video works but input does not, check the [host permissions](pairing.md#per-device-permissions) first.

<a id="the-stream-menu"></a>

## The Control Center

The Control Center opens over a running stream. On Android, open it with **Back** (swipe back twice from the screen edge with gesture navigation, the first swipe only brings Android’s bars; with three buttons swipe down from the top and tap Back), **Ctrl+Alt+Shift+Tab** on a keyboard, **Start+Back+LB+RB** on a controller, released together (USB-driver controllers too), or by holding the controller's **Guide** for a second (**Hold Guide to open the Control Center**; a short press still goes to the PC). On Windows and Linux, open it with **Ctrl+Alt+Shift+Tab**, **Start+Back** or a held **Guide**; on macOS the key is **Control+Option+Shift+Tab** (see [Nightjar for Windows and Linux](#nightjar-for-windows-and-linux)). The first game says once, in one line, how to open it and leave with what you are using: controller, keyboard, remote or touch. On iPhone and iPad, touch has the round button over the stream instead.

Choose **More → Quick → Edit Control Center** during a stream or **Settings → Controller → Control Center → Edit Control Center**. Select a numbered place to replace or remove its action. Choosing an action that already has a number swaps the two places. **Add** fills an empty place, up to seven actions. **Compact** groups the buttons in a small panel. **Reset** brings back the automatic row and layout. More and the ways out stay available. An action the current PC or device cannot use stays saved and reappears when available.

By default, the Control Center is one row along the bottom of the screen with **Return to stream** in the middle. The game keeps running behind it and is not dimmed, so you see at once what a change does. On an upright phone the row sits below the picture on Android (or on a sheet on iPhone); on a phone held sideways it splits into two rails at both edges under your thumbs.

- **Left:** what you switch while playing — **PC keyboard** (**Keyboard** on Android), **Screenshot**, **Overlay**, **Microphone** and **Sound**.
- **Right:** **Picture**, **Send clipboard**, **More**, **Leave** and **Quit game**.
- **Above:** how the stream is doing, with its frame rate, delay, codec and this device's battery. Choose it for **Overlay & diagnostics**; on LG TVs it opens **Why did my stream stutter?**. When something is wrong, it says so and offers **Reconnect** or **Use Auto bitrate** where that helps.

Only what this stream allows is shown. A small window leaves out the clipboard, the keyboard and the screenshot first; everything stays under **More**. A paused game offers **Resume game** here.

**Picture** puts the settings you can change during the stream on one line in the row's place, so you see the change in the game: **Bitrate** (with **Auto** where the PC offers it), **Video scaling** (on desktop, Apple and TV) and **Frame generation**, where the PC and this device offer them. Left and Right change the setting; on desktop, Apple and TV, Up and Down go to the next one. **Undo** (**X** on a controller, **Ctrl+Z** on a keyboard) takes back everything you changed on the line, also while the PC is still applying a change, and **Done** (**B** on a controller) returns to the row. The full bitrate editor, with **Keep my bitrate** where supported, is under **More → Picture**.

**Return to stream** closes the menu. **Leave** ends your stream and keeps the game running on the PC. **Quit game** ends the game after confirmation. If you set a game to [quit when you leave](#leaving-a-game), the menu shows **Quit game** in place of **Leave**. While you stream the PC's desktop there is no game to quit, so a red **Leave** is the only way out when the PC's Rubylight supports it. Your open programs keep running.

Choose **More** for all the controls listed below. On Android, tap a section to open it and swipe between sections. Elsewhere the sections are tiles, three to a row. A controller's triggers (**LT** and **RT**) move between sections, as do **Ctrl+Tab** and **Ctrl+Shift+Tab** on desktop; on the desktop's row the triggers jump from group to group. **Back**, **Esc** or the controller's **B** retraces your steps through the menu and closes it from the first page. **Return to stream** closes it from anywhere, as does a click or tap on the game beside it. On Android you can also drag down a bottom sheet.

For the PC’s own menu, choose **More → PC → Couch menu**. Moonlight players can still open the Couch menu by holding **L3+R3** or pressing **Ctrl+Alt+Backspace** when the PC offers it.

**Settings → Controller → Controller shortcuts** (under **More settings**, Android and desktop alike) holds every controller shortcut: how a controller opens the Control Center (**Buttons to show/hide the Control Center**, **Guide hold for Control Center** and **Back button**), the **Stream exit shortcut**, **Controller mouse mode**, the **Hold Start radial wheel**, **Keyboard shortcuts on controller combos**, **Button combinations** and the four quick controller buttons below. By default hold **Start+Back+LB+RB** and let go (**Start+Back** on Windows, Linux and macOS), or hold **Guide** for a second; PlayStation controllers call Start **Options** and Back **Create** (**Share** on PS4). **Settings → Controller → Control Center** holds the Control Center's size and, on Android, the **On-screen menu button**; on desktop that is under **Settings → Streaming**. It is off by default: once on, a round button stands over the stream. Press it to open the Control Center, and drag it to move it. On a computer or tablet the Control Center drops down from the button, or up where the button is low, and another press closes it; on a phone it opens in its usual place. The button keeps its place across sessions and rotations. Keys, controllers and gestures still open the Control Center along the bottom. On Android, **Show menu button** under **More → Controller** turns the button on or off during a stream; on desktop it hides while a game has the mouse.

**More** remembers your last section and only shows the sections available for this stream. On Android, changing a setting keeps you on the same page. For example, after choosing a **Video scaling** mode or cancelling the choice, you can adjust another setting on **Picture**. Android-only controls are marked below. On iPhone and iPad, **Settings** after the sections opens Nightjar's settings. It asks before it leaves the stream; the game keeps running on the PC.

| Section | What it holds |
| --- | --- |
| Quick | **Keyboard** (Y, system keyboard; Android), **Mouse** (X, controller mouse), **Overlay** (RB), **Screenshot** (desktop), Touch mode (Android), **Shortcuts** (LB) with your own [shortcuts](#custom-keyboard-shortcuts) and **Add shortcut**, and on desktop **Help**. When this device or the PC knows what is wrong with the stream, it says so here at the top, with **Reconnect** where that helps. |
| Picture | [**Bitrate**](video-and-latency.md#bitrate-frame-rate-and-error-correction-with-a-rubylight-pc) with **Auto**, **Manual** and **Keep my bitrate** where supported, frame rate, [**Magnifier**](#magnifier), **Why did my stream stutter?** ([stream health](stream-health.md)) and the monitor to show. On Android also Video output, **Diagnostics**, [Video scaling](video-and-latency.md#video-scaling), [Picture position](video-and-latency.md#picture-position), **Flip screen 180°**, Zoom, Picture-in-picture and **Adaptive quality**. On desktop also the performance overlay and its position, Stream size, Export statistics and the PC's video encoder load when reported. |
| Audio | **Microphone** and the [microphone button](#microphone), the stream's volume, the PC's night mode and headphone surround, and **Party audio** (Couch Party Audio mixer: game/voice balance, voice ducking at Off / Subtle -6 dB / Clear -12 dB, per-guest volume/mute/stereo pan, and PC speaker mirroring for the session owner on hosts advertising `audio.party` / `0x554C`). On desktop also **DualSense USB audio and waveform haptics**. |
| Clips | **Save clip** and **Start recording** with a PC that offers Stream DVR ([Instant Replay](console.md#instant-replay)). |
| PC | **Send clipboard** and **Get clipboard**, clipboard images, the privacy curtain, **Session and graphics** ([Rubylight 3.0](console.md#session-and-graphics)), **PC commands**, **Files** ([sharing](sharing.md)), **Couch menu**, **Open the PC's web UI** and one-tap **Update host** when an update is ready. |
| Controller | **PC keyboard** (full on-screen PC keyboard), **USB devices** ([sharing](sharing.md#usb-devices)) and **Controller settings** (opens the [controller editor](#the-controller-editor); asks before leaving the stream while the game stays running). On Android also On-screen controls, Edit controller layout, the on-screen menu button, Controls for this game, Show mouse cursor and Keyboard & mouse. |
| Guests | Who plays along, what they may use, and letting them in or out ([play together](console.md#play-together)). |
| Power | **Pause** or **Resume game** ([Pause a game](console.md#quick-suspend)) when the PC allows it, **Reconnect** and **Leave and restore PC** on supporting PCs. Restoring gives the PC its screen and sound back while the game keeps running. |
| Split screen | Add a second PC’s game beside yours. In [split screen](split-screen.md), choose **Who plays where**, change the layout or adjust the bitrate share, sound output and microphone for the selected side. Use the switch above the sections, **L3** or **F6** to select the other side. **Leave** stops streaming the selected side. The other game takes the whole screen. |
| Under every section on Android, on the row elsewhere | **Return to stream**, **Leave** and, when allowed, **Quit game**. In Remote Monitor or Input-only, leaving ends that session. |

While the Control Center is open, a controller's **Y** opens the keyboard, **X** switches the controller mouse, **RB** toggles the overlay and **LB** opens the shortcuts; each tile shows its button. **Y in the Control Center**, **X in the Control Center**, **LB in the Control Center** and **RB in the Control Center** (**Settings → Controller → Controller shortcuts**, on Android and desktop) give a button another tile or turn it off; buttons assigned to **Leave** or **Quit game** ask first. **Shortcuts** holds Task Manager, Switch window, Close window, Start menu, Show desktop, Game Bar (Win+G), Record that (Win+Alt+G, the Game Bar's clip of the last moments) and Security screen (Ctrl+Alt+Del, for a PC that asks for it before you sign in) beside your own; **Add shortcut** picks the keys with the D-pad or a tap, and the name may stay empty to use the keys as the name. A shortcut saved this way shows up in Settings too.

On Android, open **More → Picture → Diagnostics** for the overlay modes, Copy stats, Why did my stream stutter? and Measure input latency. A USB-driver controller's D-pad, A, B, X, Y, LB and RB work throughout the Control Center.

**PC commands** runs commands configured on the host, such as Sleep. Nightjar asks for confirmation and checks the command and the permission again before sending it. **Command sent; result unknown** confirms that the command was sent; the protocol does not report whether it succeeded. If a Sleep command has no effect, check the host's log, and check that the command puts the PC to sleep when run on the host itself. The command's elevation and the PC's sleep states are configured on the host.

## Gamepads

### The controller editor

Open **Settings → Controller** to try a controller without starting a stream. Press buttons or move the sticks on a connected pad. You can also tap the diagram or drag a stick with a finger or mouse. Watch the response curve to see when the stick starts moving and when it reaches full travel.

On desktop, iPhone, iPad, Apple TV and webOS, open **Button remapping** and choose your controller. Press the button you want to change on the picture, then the button it should send. The result appears above the controller. Press the same button twice or use **Back** to cancel an unfinished change. Choose a stick to change its click or either direction. For a trigger, choose the trigger in the game first and then the physical trigger that should control it. Use **Controller test** to check the result.

**More settings** includes **Stick outer dead zone**, motion controls and the Nintendo button layout. For a single game, open its page and choose **Stream settings → Controller**. To reach the main settings during a stream, choose **More → Controller → Controller settings** in the Control Center. Nightjar asks before leaving the stream and keeps the game running on the PC. This shortcut is hidden if Nightjar closes at the end of the stream.

### Controllers and buttons

Connect a Bluetooth controller in Android's Bluetooth settings or plug a USB controller into the device. **Settings → Controller → Controllers** is set to **A player each** by default, which gives each controller its own player (**One player** makes every controller player 1, **Off** sends none); the protocol provides up to 16 controller slots.

Open **Button remapping** and select your controller. On Android, tap a button on the diagram or choose **Map a button** and press it on the controller. Tap a trigger to choose which physical trigger controls it, or choose **Buttons** to pick a button or back paddle by name. Choose what the button should send, including **Nothing** to disable it. Press it again and check which button lights up. For example, if you assign A to X, pressing A should light up X. Nightjar saves mappings by controller model and uses them on the next stream, including with USB drivers. **Reset this controller** restores the defaults for that model.

**Connect as** on the same page sets the controller type the PC sees: **Automatic** (the default), **Xbox**, **PlayStation** or **Nintendo**. Automatic uses the type the controller reports, except that a non-PlayStation controller with motion, or with a button mapped to the touchpad click, connects as PlayStation so the PC gets a controller with those. Pick a type when a game shows the wrong buttons, for example a Razer Kishi that shows up as a PlayStation controller and whose Back button becomes Create. A chosen type always wins. **Xbox** leaves out motion and the touchpad, since an Xbox controller has neither and some hosts turn a controller that reports them into a DualSense. **PlayStation** and **Nintendo** keep motion. A controller set to PlayStation that has no touchpad click clicks it with Select+LB pressed together, also over the USB drivers; whichever of the two is pressed first reaches the game for a moment. Like mappings, the choice is stored per controller model, applies on the next stream and is cleared by **Reset this controller**.

Buttons can also send the **touchpad click**, **Share / Capture** and **paddles 1 to 4**, so extra buttons such as C, Z or Button 1 to 16 press a DualShock 4 or DualSense touchpad click, a Share or Capture button or a paddle on the PC. A controller with a button mapped to the touchpad click connects as a PlayStation controller. A controller whose gyroscope only reports zeros hands player 1's motion to the device's own motion sensors.

### Who is Player 1

With two or more controllers connected and **Controllers** on **Separate players**, Nightjar lists them in the players' order: in the Control Center under **More → Controller**, and before a stream in **Settings → Controller** (on Android under **Who is Player 1**). Press a line to **Make Player 1** of its controller: it changes places with the one that was. The line of Player 1 only says who it is. To see which controller a line stands for, rest on it or choose it, and that controller rumbles briefly, as strong as **Vibration** allows. A controller without rumble, or with **Vibration** off, stays still.

During a stream, Nightjar first lets go of everything both controllers hold, then the PC knows them by their new numbers. Each stays the kind of controller it was, and the game's rumble, lights and motion requests go to whoever has the number now. A game may say for a moment that a controller was disconnected when the two are of different kinds.

The order lasts until you close Nightjar, also for a controller that turns off and comes back, and is not saved. On Android, the on-screen controls and a handheld's built-in ones stay on Player 1, together with the controller that is Player 1. With **Separate player for on-screen controls** they are Player 1 alone, and the controllers change places from Player 2 on. A controller sent to the PC with **USB devices** is not in the list, and neither are a guest's.

#### Remaps for one PC or game

A PC's or a game's own settings have **Button remapping** under **Controller** too. Each button, back paddle, stick axis and trigger there starts as **From main settings** and can send something else for that PC or game alone. A game's remaps go over its PC's, and those over the main mapping, each control for itself: what you leave alone keeps following the level below. **Default button** gives a control its own function back where the main mapping or the PC changed it, and **Disabled** (**Nothing** on Android) silences it. **Controller** on a game's page opens that game's own settings there, and its line says whose controller settings the game plays with. **Reset mapping** in the menu beside the controller (**Reset this controller** on Android) clears only that PC's or game's remaps for it.

On the desktop, iPhone, iPad, Apple TV and webOS, press a back paddle, Share or the touchpad on a connected controller to open its options. **Use default** removes your change for just that control. On an iPhone, iPad, Apple TV or Mac this needs a controller that reports its back buttons to the system (iOS 17.4 or macOS 14.4 and later). For the back grips of a Steam Deck, choose **Paddle 1** to **Paddle 4** below the picture. On Android, **Map a button** waits for a press, and **Buttons** lists every button and back paddle by name, for a controller whose buttons only Nightjar's own driver reads, such as a Steam Controller. **Choose a controller** there picks one of several, or one that is not connected but has a mapping in the main settings or remaps here already. A Steam Controller connected over Bluetooth is listed there, though Android itself does not see it as a controller. Android's page lists every control that the main mapping, the PC or the game changes, and says which of them set it.

Remaps belong to the controller model, as the main mapping does, and apply from the next stream. **Connect as**, the dead zones and motion stay with the main mapping; use **Emulated controller** to change the controller type for one PC or game. A Steam Controller (2026) used over Nightjar's own driver and the back grips of a Steam Deck play with the remaps too.

Open **Sticks, triggers and D-pad** after selecting a controller. Each output stick axis can read either stick's horizontal or vertical axis, optionally inverted, or be disabled. Triggers can read either physical trigger or be disabled; their full analog range is preserved. Each D-pad direction can send another direction, a gamepad button, or nothing. These mappings apply to normalized Android and direct-USB reports, after deadzones, and also apply from the next stream. D-pad directions mapped to the same button stay held until every contributing source is released. Reset restores both digital and axis mappings. Axis mappings do not convert a stick into a trigger or emulate keyboard keys.

**Nintendo button layout** swaps A/B and X/Y. Raise **Stick dead zone** if a stationary stick drifts, and raise **Stick outer dead zone** (0–50%, default 0%, with a live saturation preview in Controller Studio) if a stick falls short of full deflection at its physical rim. **Trigger dead zone** (2% by default, 0% sends every press) ignores light trigger presses; raise it if a resting trigger presses by itself. On desktop, **Stick dead zone**, **Stick outer dead zone** and **Trigger dead zone** (0% by default) apply to every controller, and each controller's **Button remapping** page can set its own. **Vibrate device for rumble** gives you rumble on the phone or tablet when the controller has no motors. **Vibration** set to Off stops every vibration the host asks for: controller and trigger rumble (including the USB Switch Pro driver), USB DualSense waveform haptics and the device vibration above. It applies from the next stream.

### Your phone as the gyro

Does your controller have no motion sensors? Turn on **Settings → Controller → More settings → Use device motion sensors** (off by default; **Use device motion sensor** on iPhone and iPad). Nightjar then sends the phone's or tablet's own gyroscope and accelerometer for Player 1, so clip the device to the controller and aim by moving both. **Motion controls** must be on as well; fresh installations on Android 12 start with it off. The PC may treat the controller as a PlayStation controller, and the game has to read motion, directly or through Steam Input.

### Aim with the gyro while you hold a button

**Settings → Controller → Gyro button** lets the gyro through only while you hold a button, such as **Hold L2 (LT)**, the one many games aim with. **L3 turns it on and off** and the same for R3 switch it with a click; it starts off in every stream. **Always**, the default, sends the gyro whenever the game asks for it.

It works for a phone with a clip-on controller (turn on **Use device motion sensors**), for an iPhone or iPad, for a Steam Deck and for a controller with a gyro of its own. Each controller follows its own button, and the button still does its job in the game. The game has to read a controller's gyro, or Steam Input on the PC has to turn it into aiming. A touch zone's own gyro aiming keeps its own buttons.

### Gyroscope mapping

**Settings → Controller → Gyroscope mapping** lists the connected controllers with the mapping each uses. **Standard**, the default, sends the gyroscope as Android reports it. **Flydigi Apex 4 and Vader 4 Pro (Switch mode)** remaps those pads' axes, from measurements on them, for when their motion aiming turns on the wrong axes. A **custom profile** chooses which controller axis drives up and down (X), left and right (Y) and tilt (Z), inverts any of them, and scales left and right and up and down from 0.10× to 3.00×; tilt is never scaled and the accelerometer is sent as it is. Profiles have names and can be edited, duplicated or deleted under **Custom profiles**; a controller whose profile is deleted goes back to Standard. The choice is stored per controller, so two pads of one model (Flydigi pads in Switch mode both report as Pro Controller) can differ; a pad that Nightjar's USB driver owns uses the choice last made for its model. It applies from the next stream. The device's own motion sensors, used as a fallback, are never remapped.

**Settings → Debug → Diagnostics → Show motion readings** (off by default; Debug is listed once **App → Show debug settings** is on, and search finds it) shows, at the top left of the stream, the motion values each controller sends after its mapping. Its buttons record them and share them as a CSV file, list the connected controllers with their IDs, and try the Flydigi preset on every controller until the stream ends, to compare it with the controllers' own choice. The buttons answer touch only, never a controller.

On desktop, each controller's **Controller buttons** page has the same axis choice, inversion and left-right and up-down sensitivity (10% to 300%) under **Motion**, stored per controller model with its other mappings.

### Controller test

Open **Settings → Controller** and choose **Test controller** in the Controller Studio. While the test runs, buttons, sticks, triggers, the D-pad and paddles only show in the studio; the menus stay where they are. The press that starts the test isn't part of it, and the one that ends it does nothing in the menus.

To finish, hold the button that goes Back for one second: B on an Xbox controller, ○ on a PlayStation one, A on a Nintendo one. The studio names yours and shows how far the hold has come. A short press is only shown. **Done**, Esc on a keyboard and Back on a remote end the test at once. It also ends when the last controller disconnects, when another app or window comes to the front and when a stream starts. Mouse, touch, keyboard and remote keep working all the time.

- **Android** opens the test page with the test running, and finishing returns you to the studio. **Settings → Controller → Controller test** opens the same page without starting the test.
- **Desktop, iPhone, iPad, Apple TV and LG TVs** test in the studio itself. **Settings → Controller → Controller test → Test** shows every connected controller on its page, with the same way to finish, even if you disabled that button in your map. With **Nintendo button layout** on, Back is the lower face button there, as in the menus.

On Android, choose **Tune dead zones** to preview stick and trigger changes. Move a stick and watch the curve while adjusting the sliders. **Cancel** restores your previous values. **Save** applies the new dead zones to all controllers.

The Android test page also shows the following controls.

- **Buttons** light up while held, and the line under them names them for screen readers. LT and RT count as pressed past half travel.
- **Sticks and triggers** draw both sticks and both triggers and print their values, followed by every raw axis the controller reports.
- **Rumble** runs each motor the controller exposes (strong, weak, and the triggers where present) for a moment; **Stop** ends it. **Try rumble** appears for a GameSir controller Nightjar doesn't know yet, see [below](#dualsense-and-usb).
- **Lights** sets an RGB lightbar to red, green or blue where Android 12+ or Nightjar's USB driver can drive it; **Reset** gives it back.
- **Motion sensors** and **Touchpad** show the gyro, accelerometer and finger position where the controller has them.

Anything a controller or Android version lacks says so instead of being hidden. Pads that Nightjar's USB driver owns (see below) are read through the driver, as in a stream, and Android 12+ is needed for rumble per motor, lights and motion on other pads. The page works with a D-pad or controller alone: the D-pad and A move around it, and holding B or Back for one second leaves it. Leaving stops rumble, restores the lights and hands USB pads back to Android.

For a controller without motion sensors, the test shows the device's own motion sensors when **Use device motion sensors** is on, as a stream uses them.

### DualSense and USB

Bluetooth DualSense uses Android's controller path. Controller motion, lights, battery and vibration extensions depend on Android and controller support; motion settings are available on Android 12+, with motion defaulting off on API 31 because of an OS bug.

For direct DualSense or DualSense Edge USB support:

1. Enable **Settings → Controller → USB DualSense driver** and accept its explanation.
2. Connect the pad by USB and start a stream.
3. Allow Android's USB access request. Nightjar can then send host-provided adaptive trigger effects, rumble and lightbar changes and read the pad's input and Edge paddles.

The toggle is off by default. Denying USB access keeps the ordinary Android input path; unplug and reconnect to retry. The host must support the requested feedback.

Enable **USB DualSense audio and haptics**, then reconnect the controller and stream, for native waveform vibration from hosts that support it, such as Rubylight or Vibepollo. Hosts that also support controller audio (currently Rubylight) carry its speaker, headset and microphone audio. Bluetooth waveform output is unavailable through Android’s standard controller API. See [audio and haptics setup](dualsense-haptics.md).

For gyro aiming and radial menus, use the game’s **Steam Input** controller layout on the host and enable controller motion in Nightjar. The client forwards motion and touchpad input; Steam supplies the aiming behavior and menu overlay. Games using native DualSense effects may need Steam Input disabled for that game.

The separate **USB controller driver** setting supplies Xbox USB support. **Always use the USB driver** prefers that path even if Android already recognizes the controller.

For an **8BitDo Pro 3** on Android, turn on **USB controller driver** and **USB Switch Pro driver**, open **Controller test**, then lift the controller out of the dock in **S/X** mode. If the triggers only switch on and off, put the controller back, lift it out again and select **Allow** as soon as Android asks about the **8BitDo receiver**. Android treats the dock, Switch and Xbox connections separately. An **Always** choice for the Switch controller covers only that mode.

Nightjar leaves the receiver alone for up to six seconds when it first appears as **Switch Pro** after undocking. The receiver can then try **Xbox 360** for about a second. If the Xbox connection disappears within 1.5 seconds and Android hasn’t found a gamepad, Nightjar asks for USB access sooner on the next attempt. It remembers this until the app process ends. With **Xbox 360** and `2dc8:310b`, a slow squeeze should move the trigger bars gradually. With **Switch Pro** and `057e:2009`, each trigger reports only pressed or released. Changing **Connect as** can’t restore the missing trigger range.

If the bars still jump straight to full, use **Report a problem** right away. It includes the last 64 USB events with times, vendor and product IDs, device versions and interface types. For the receiver’s Xbox connection, it also shows when Nightjar asked for access and how far the driver got. It omits USB names and serial numbers.

Some TVs, tablets and phones connect a Bluetooth controller but offer apps no vibration for it. Where Android offers no vibrator for the controller, Nightjar’s APK from GitHub (Android 12 or newer) can send vibration straight to the controller over Bluetooth, including trigger motors where the controller has them. This works with DualShock 4, DualSense, DualSense Edge, Bluetooth Xbox Wireless Controllers (Series X|S, One S, Elite Series 2), 8BitDo Ultimate 3 and 8BitDo Ultimate 2.4G in D mode. Controllers that already vibrate through Android keep Android’s path unchanged (including the paced path on Android 14 TVs). It needs Android’s permission for nearby devices: Nightjar asks once when **Controller test** opens with such a controller and once a few seconds into a stream, and not again by itself after an answer. If Android answers without showing a dialog, **Controller test** shows the path to the permission and a button to open Nightjar’s app settings; returning from there enables vibration right away. The Google Play build does not include this fallback.

If a wired Xbox controller doesn't vibrate, the reason is usually Android: many devices run these controllers but can't make them vibrate. Nightjar then asks, a few seconds into a stream, whether it should try while you play. A press at that moment is often meant for the game, so B only closes the question until the next stream, and so does A if you haven't moved to a choice yet. **Let Nightjar do it** disconnects the controller for a moment, and Android may ask for USB access. After the stream, and while it is in picture-in-picture, Android has the controller back. In Android's split screen the controller works only while the stream is the window you last touched. You can change the answer in **Controller test**.

If Nightjar is closed in the middle of a stream and the controller stays dead, open Nightjar again or reconnect the controller. If Android doesn't take a controller back, Nightjar tells you to reconnect it. Unless a second controller of that model is connected, it then leaves the model to Android until you choose **Let Nightjar do it** in **Controller test** again.

Nightjar doesn't ask if something would stop working: back paddles, sound through the controller's USB cable, or a Share or mapped button that only Android reports. If vibration matters more to you, turn on **Always use the USB driver** and connect the controller again.

Android's USB access request for a controller Nightjar drives itself, including the Xbox Wireless Adapter and a DualSense on the USB DualSense driver, offers **Always allow**. With it ticked, Android can keep the answer after Nightjar restarts. Nightjar keeps the Xbox receiver registered between streams for this reason. To stop Android offering Nightjar for it, turn off **USB controller driver** and **Automatic USB forwarding**. The Switch Pro driver has its own setting.

For a GameSir G8+ MFi, green **Xbox mode** uses direct USB input and rumble (keep **USB controller driver** enabled, allow Nightjar’s USB access request when you start a stream or open **Controller test**, and enable **Always use the USB driver** if Android already recognizes it). Blue **Android mode** (`3537:0112`) keeps Android’s native gamepad input and also supports rumble in Nightjar through the controller’s vendor HID interface (`0xFF7A`) once you allow Android’s USB access request during a stream. See the [GameSir manual](https://gamesir.com/support/manuals/gamesir-g8-plus-mfi) for switching modes.

Other controllers with GameSir's vendor number (`3537`) and the same kind of second USB interface, such as the Lenovo Legion G9 models, get no rumble commands until you ask for them. Connect the controller, open **Controller test**, choose **Try rumble** and allow Android's USB access request. Both motors run for half a second, then Nightjar asks whether you felt it. After **Yes**, controllers of that model also rumble in streams on this device. **Turn rumble off again** on the same page takes it back. After **No**, nothing changes. However the try ends, the text above the buttons says how: Android didn't ask for USB access, the controller disconnected, or Nightjar found no way to make it vibrate. A controller that comes back within three seconds is tried on by itself. Android may then ask for USB access a second time. Nightjar stops the motors when you leave the page or a stream ends, and the controller stops them itself after a quarter of a second without a new command.

#### Steam Controller (2026)

Nightjar reads the **Steam Controller (2026)** directly over USB (`28de:1302`), the wireless puck (`28de:1304`) and the **Steam Machine’s built-in receiver** (`28de:1305`). Both receivers have one interface per paired controller. Nightjar forwards both trackpads, back grips, stick touch, gyro, accelerometer and firmware attributes, and returns haptics and settings from the PC (`0x5504`, `0x5505`). It releases the controller or receiver when you forward it over USB.

Nightjar reserves the controller's mouse and keyboard mode, gyro mode, Steam watchdog, wireless report format and trackpad click pressures on every connection. It forwards other settings from the PC. After a reset, Nightjar restores gamepad mode and the requested gyro mode. It refreshes gamepad mode every second and keeps the gyro on while the PC requests motion. Android filters duplicate mouse and keyboard events when Nightjar drives all attached controllers of that model.

On desktop, Nightjar waits for the first state report before assigning a player number. A wireless puck can also announce a controller directly. After three seconds without a state report, Nightjar releases held controls and frees the player number. The next report reconnects the controller. On Android this timeout applies to both wireless receivers.

**SteamOS Game Mode.** When launched by Steam or under Gamescope, Nightjar normally leaves the controller to Steam Input to avoid double presses. The log says `through Steam Input` for a virtual gamepad. Steam can give it the physical controller's name and hardware ID while sending only an Xbox layout. Even if Rubylight picks a Steam Controller on the PC, it can only use the inputs Nightjar receives.

To try native controls, quit Nightjar and open it in Desktop Mode with Steam closed. To request direct access even under Steam or Gamescope, set **Settings → Controller → Read Steam Controller (2026) directly** to **On**. **Off** always leaves the controller to the system or Steam Input. The choice works without a restart and is on Linux, Windows and macOS. Leave **Controllers** on and USB forwarding off for this controller. The option requires an accessible, supported device and grants no permissions.

While Steam's menu or Quick Access menu has the controllers, nothing they do reaches the PC. A button or trigger still held as the menu closes, such as the **B** that closed it, counts as released until you let go of it. Sticks count from where they stand. This also applies after Nightjar's own menu, and after another window had the focus unless **Background controller input** is on.

If Steam Input is also active, presses can register twice or reach the game while a Steam menu is open. Other Steam virtual gamepads can disappear from Nightjar while the direct controller is active. Go back to **Automatic** to undo it.

To leave **Steam** and **…** (Quick Access) on the Steam Machine or Deck, turn on **Settings → Controller → Keep Steam buttons on this device** (Linux). It works without a restart and can differ for each PC, game and profile. This covers direct Steam Controller input, Steam Input virtual pads and the Deck controls. Use **Start+Back** for the Control Center. You can still assign **Back** to **Guide** for the remote PC, or add [button combinations](#button-combinations) (such as two back paddles for **Guide** and two others for **Quick Access**).

If the PC gets a DualSense instead of a Steam Controller, start Steam on the PC before the stream: Rubylight's **Automatic** type makes a virtual Steam Controller only when Steam already runs as the controller connects, because nothing else on Windows reads one. For Steam on the PC this is another controller than the one you forward over USB. If the back buttons do nothing in a game although **Test controller** shows them, assign L4, R4, L5 and R5 in that game's controller layout in Steam on the PC.

The environment variables `NIGHTJAR_SC26_HID` and `NIGHTJAR_LOCAL_STEAM_BUTTONS` (`1` or `0`) win over these two settings when set, for example in a Steam shortcut from before they existed.

In **Settings → Controller → Test controller**, press L4, R4, L5 and R5 without assigning them to other buttons. Both receivers appear as **Steam Controller (Wireless Puck)** once a controller connects. On a Steam Machine, look for `28de:1305, type steam, read by Nightjar's own driver` in the log. If it says `read by the system's driver`, Nightjar is getting the system gamepad instead. The desktop test shows button presses, sticks and triggers. Check both trackpads and the gyro in a streamed game with **Motion controls** on and a game or Steam Input layout on the PC that uses them.

On Linux, direct Steam Controller (2026) access needs read/write permission on the controller's `/dev/hidraw*` nodes (USB `28de:1302`, Bluetooth LE `28de:1303`, wireless puck `28de:1304` or built-in receiver `28de:1305`). The `.deb` and `.rpm` packages install `/usr/lib/udev/rules.d/70-nightjar-steam-controller.rules` with `TAG+="uaccess"` for desktop sessions and `GROUP="input"`, `MODE="0660"` for headless `--kms` setups without a logind seat (add your user to the `input` group and log back in, then replug the controller). The AppImage, tarball and Flatpak cannot install host udev rules. If access is denied, save just the line for your device in `/etc/udev/rules.d/70-nightjar-steam-controller.rules`.

```udev
KERNEL=="hidraw*", ATTRS{idVendor}=="28de", ATTRS{idProduct}=="1302", MODE="0660", GROUP="input", TAG+="uaccess"
KERNEL=="hidraw*", KERNELS=="*:28DE:1303.*", MODE="0660", GROUP="input", TAG+="uaccess"
KERNEL=="hidraw*", ATTRS{idVendor}=="28de", ATTRS{idProduct}=="1304", MODE="0660", GROUP="input", TAG+="uaccess"
KERNEL=="hidraw*", ENV{DEVPATH}=="*/0003:28DE:1305.*/hidraw/*", ATTRS{bInterfaceNumber}=="0[2-5]", MODE="0660", GROUP="input", TAG+="uaccess"
```

Then run `sudo udevadm control --reload-rules && sudo udevadm trigger --subsystem-match=hidraw --action=change` (or replug the controller or puck). Without access, Nightjar shows a notice naming the `/dev/hidraw*` device instead of silently leaving the controller in lizard mode.

#### Your Steam layout for each game

When you start Nightjar through Steam, Steam uses one controller layout for all of Nightjar. Enable Steam Input for Nightjar and turn on **Settings → Controller → More settings → Use the game's Steam controller layout** before starting the stream. Nightjar then asks Steam on this device to use the game's layout for back buttons, trackpads, gyro and menus. When the game changes on the PC, the layout follows. It works on Linux, Windows and macOS, with a Steam Deck's controls and every controller that Steam handles there. The setting shows only when Steam started Nightjar, and it can differ for each PC and game.

- **The layout needs gamepad buttons, or keys and the mouse.** Some games have layouts for their own actions, such as "Jump" or "Open map". Only a game on this device can read those. Nightjar notices such a layout, goes back to the one for Nightjar and says so. In Steam, choose a layout with gamepad buttons for the game, for example from the templates, and the next stream uses it. Nightjar from the Flatpak can't look into every layout and takes such a one as it is: if a game's buttons do nothing there, choose another layout or turn the setting off for that game.
- **Which games.** Games from the Steam store. Rubylight 8.3.1 or later can report which Steam game is running, even if you open it from the streamed desktop. Until the first report, or with an older PC, Nightjar uses the Steam game it can identify from the library entry. Once the PC reports that no Steam game is running, Nightjar stops using the game's layout. With other hosts the layout for Nightjar stays. Games you added to Steam by hand keep the layout for Nightjar. If you gave a streamed game its own entry in your Steam library, for example with the Decky plugin, this setting uses the game's layout there too. Turn it off for that game to use the layout you made for the entry.
- **When Nightjar's own layout is back.** As soon as you leave the stream, switch to another window, open Steam's menu in Game Mode or quit, also when Nightjar crashes or is ended by force. In the Control Center the game's layout stays on.
- **On a desktop, Steam's overlay** over the stream may not take the controller while the game's layout is on. Use the mouse there.
- **One mapping, not two.** If you also have a layout for the same game in Steam on the PC, both apply one after the other. Keep gyro and back buttons in one of them: either here, or on the PC with **Motion controls** on and nothing on the gyro and the back buttons here.
- Split screen with two games keeps the layout for Nightjar, and so does a controller that Nightjar reads itself. So does the Flatpak beside the Steam of Debian's own package, whose folder it can't see.

#### GameSir G7 Pro 8K

Nightjar for Linux and macOS also reads the **GameSir G7 Pro 8K** in its HID mode (`3537:10b8`), with gyro, back buttons and share button. On Linux this needs the same permission. The `.deb` and `.rpm` packages bring the rule along. For the AppImage, tarball or Flatpak, add this line to the same file and run the command above:

```udev
KERNEL=="hidraw*", ATTRS{idVendor}=="3537", ATTRS{idProduct}=="10b8", MODE="0660", GROUP="input", TAG+="uaccess"
```

Without the permission, Nightjar's log says `No access to controller 3537:10b8`. For each controller that connects, the log also has a line with its name, USB number and type, and whether it comes through Steam Input.

### Switch Pro over USB

Android reads a Switch Pro Controller through its own input path; what that path offers for motion, rumble and the Capture button depends on the device and Android version. Nightjar's USB driver provides all of them on every device:

1. Open **Settings → Controller** and enable **USB Switch Pro driver** (off by default, in the **USB** group).
2. Connect a Nintendo Switch Pro Controller by USB and start a stream.
3. Allow Android's USB access request. Denying it keeps the ordinary Android input path; unplug and reconnect to retry.

The driver reads the factory or user stick calibration and motion calibration from the controller (in short parts where a controller ignores the long read, and with default values where it holds none), then sends all buttons including **Home** (Guide) and **Capture** (sent as the Misc button), both sticks, ZL/ZR as fully pressed or released triggers, gyro and accelerometer in the same axes as a DualSense, battery state and rumble. The face buttons follow their position, like Android's own Switch driver: the bottom button (B on the Switch) is A. Use **Nintendo button layout** or **Controller buttons** to match the labels instead. The stream's stick deadzone applies as for any controller, the player lights show the controller's slot, and **Vibration** set to Off silences it. The host's two rumble motors map to the controller's low and high band at a fixed 150 Hz; the host's HD rumble waveforms are not used.

Unplugging the controller releases every button and stops motion on the host; ending the stream stops rumble, turns the motion sensors off and hands the controller back to Android. Joy-Con, the Joy-Con Charging Grip and third-party Switch controllers with other USB IDs stay on Android's input path. **Controller test** reads the controller through this driver when it is on, and turning the driver off returns the controller to Android.

### Hold Start radial wheel

The wheel is off by default. Under **Settings → Controller → Controller shortcuts**, turn on **Hold Start radial wheel**, then choose **Start** (the default) or **Guide** under **Radial wheel button**. Choosing Guide replaces the Guide hold for the Control Center.

During a stream, hold the chosen button for about 0.4 seconds to open the wheel. Select an action and release the button to run it. A short press still goes to the game.

The wheel runs shortcuts from the same Control Center. Its eight default places open the menu, switch mouse mode, open the PC keyboard, change the performance overlay, take a screenshot, save a clip, mute or unmute the microphone, or leave the stream.

To choose your own, open **Settings → Controller → Controller shortcuts → Places on the wheel**. Select a place, on the wheel or in the list, and choose what it runs:

- one of the wheel's own actions
- a built-in shortcut such as Alt+Tab, the Windows key or Task Manager
- a Control Center tile such as **Quality** or **Quit game**
- a [saved keyboard shortcut](#custom-keyboard-shortcuts); if you delete the shortcut, its place stays empty
- nothing

**Suggested for Windows** fills in the keys a Windows PC needs most, and **Reset** brings the usual eight back. What the current stream doesn't offer is dimmed on the wheel. **Leave** and **Quit game** count down for two seconds. Press **B** to cancel. One place always leads to the Control Center or the stream exit.

### Controller mouse mode

With **Controller mouse mode** enabled, hold **Start** to toggle it when the wheel is off. When the wheel is on, choose **Mouse** on the wheel. By default the left stick moves the pointer, the right stick scrolls, **A** left-clicks and **B** right-clicks. **Stick for scrolling** can swap the sticks or make both move the pointer.

On Windows, Linux and macOS with **Automatic** or **Desktop pointer**, the stick moves the pointer on this device at once, as the mouse does, and doesn't wait for the PC. In **Automatic** that begins about a fifth of a second into the first push, once the PC's cursor is seen to go along; before that, and while a game hides, locks or keeps putting back its cursor, the stick moves the PC's cursor and turns the game's view as an ordinary mouse would.

On a desktop the pointer crosses a 4K picture in the same time as a 1080p one; **Controller mouse sensitivity** goes on top. In a game that holds the cursor, and wherever the PC doesn't say what its cursor does, the speed is the same at every resolution. On Android the PC says so once a physical mouse was used in the stream; with a controller alone the speed there is the same at every resolution.

**Step-based controller mouse** (off by default) helps with small targets: while you hold **X**, each stick push moves the pointer a fixed number of pixels in the stick's direction instead of speeding up with the push. Press **Y** to double the step, 1, 2, 4 and so on up to 128 pixels, then back to 1; a short message shows the new step.

## Physical Back on a handheld

If a handheld's dedicated **Back** button works in the app but does not open the Control Center, set **Settings → Controller → Controller shortcuts → Back button** to **Control Center**, then start a new stream. This covers devices such as AYN Thor that can report the physical button through their gamepad input device.

The option is off by default to preserve existing controller mappings. When enabled, a physical `KEYCODE_BACK` opens Nightjar's Control Center instead of being forwarded to the PC. **Select** and **Start** retain their mappings and the **Start+Back+LB+RB** shortcut still works. Mouse right-click, Android's Back gesture and **Keyboard Back sends Windows key** on an alphabetic keyboard retain their behavior. A button configured by Android or the handheld's software to emit another key code needs to be mapped to Android Back first.

## TV and Fire TV remotes

In the PC list, library, settings and the Control Center, use the **D-pad** to move focus, **Select/OK** to activate the highlighted item and **Back** to return. Far down **Games** or **All games**, Back (or **B** on a controller) first goes to the top of the page. On a selected PC or game, the remote's **Menu** button opens its actions. Long-pressing Select also opens the card's actions.

During a stream, **Back** and **Menu** open Nightjar's Control Center. While the PC keyboard or the system keyboard is open, Back closes it instead. They stay local to Nightjar, so a Fire TV remote cannot accidentally send gamepad Start/Select to the PC or lose the way out of the stream. In the open Control Center, D-pad/Select navigate its controls and Back returns to the preceding page or closes it.

With the Control Center closed and input captured, the remote's **D-pad** sends PC arrow keys and **Select** sends Enter. The host must allow keyboard input for that device. A TV remote provides basic keyboard navigation; use a controller or mouse for games or desktop actions that need those inputs. Connected gamepads retain their controller mapping, including the Start button and the Control Center shortcut. Home, voice search and other system-reserved buttons follow the TV's behavior.

Nightjar identifies remotes as Amazon documents in [identifying controllers](https://developer.amazon.com/docs/fire-tv/identify-controllers.html) and [remote input](https://developer.amazon.com/docs/fire-tv/remote-input.html): a non-alphabetic D-pad device without gamepad buttons or joystick axes is a remote. An alphabetic keyboard with arrow keys keeps its keyboard behavior.

## Menu navigation

Use the D-pad to move between cards, settings, menu rows, dialog choices and buttons. **Select/OK** or gamepad **A** activates the focused control. **Back**, gamepad **B** and keyboard **Escape** return from a menu page or cancel an ordinary dialog; canceling a confirmation does not run its action. Dialogs that require an explicit choice still require their on-screen buttons.

In the PC/game grids, **Menu** opens the selected card's actions. A card's small options button can also be highlighted with the direction toward it, then activated. Settings rows expose their explanation with **D-pad right** (left in right-to-left layouts), or **F1**. Sliders in an open editor use left/right to adjust; move focus to **Save/OK** to apply or cancel to keep the prior value. Controller mapping captures inputs only after you explicitly start capture.

## Touch modes

Choose **Settings → Touch & keyboard → Touch mode**, or **Touch mode** in the Control Center under **More → Quick**.

| Mode | Gestures and behavior |
| --- | --- |
| Trackpad (default) | Drag to move the pointer relatively. Tap with one finger for left-click, two for right-click. Lift both fingers quickly in either order. Hold then drag to drag with a mouse button; move two fingers to scroll. |
| Trackpad (touchpad gestures) | Like Trackpad, with the same gestures as a physical touchpad. Tap for left-click, tap with two fingers for right-click and with three for middle-click. Tap and touch again quickly, then move, to drag with the left button; touching again without moving double-clicks. Move two fingers to scroll. A quick flick keeps the pointer gliding. Trackpad speed and Trackpad area apply; Trackpad acceleration and Momentum apply only to Trackpad and Local cursor. |
| Direct mouse | Tap and release to left-click at that location. Move beyond the small hold area to drag with the left button, or hold still for about 0.65 seconds to right-click. A hold sends only the right click. A second finger scrolls. |
| Multi-touch | Send fingers directly to the host touch interface. If native touch is unavailable, Nightjar uses Direct mouse. Use the Control Center for the keyboard. |
| Local cursor | Like Trackpad, but Nightjar draws the pointer on this device, so it follows your finger's direction with no round trip to the PC. The pointer's position goes to the host as an absolute position, so a tap clicks exactly where the drawn arrow points, including while pinch zoom is on. Tap, two-finger tap, hold-then-drag and two-finger scroll work as in Trackpad. With a host that sends [cursor shapes](protocol/cursor-shape.md) (`0x5540`/`0x5541`, Rubylight 3.0+) and live position sync (`0x5542`, Rubylight 7.0.1+), Nightjar draws the PC's own cursor (I-beam, resize arrows and so on) locally at display refresh rate, keeps it synchronized when the host moves or hides it, and the host leaves it out of the video. Other hosts get a plain arrow, and the PC's cursor may also appear in the video. |
| Touch off | The stream ignores fingers, for playing with a controller without stray touches. Android's Back gesture or Back button still opens the Control Center, where you can switch the mode back. On-screen controls, per-game touch buttons, pinch zoom (if you turned it on), a mouse and a pen keep working. |

**Trackpad speed** changes Trackpad movement and **Local cursor speed** changes Local cursor movement, each from 25–400% with 100% as the default. At 100% and with Trackpad acceleration off, the pointer moves as far as your finger. Trackpad speed also sets how far the on-screen controls' pointer touchpad moves the pointer and, in its Camera mode, how far a swipe turns the view. Native pen input is forwarded when supported and permitted by the host.

These options in **Settings → Touch & keyboard → Touch & mouse** shape Trackpad and Local cursor movement. Trackpad acceleration is on by default; the others are off or unchanged. All apply from the next stream:

- **Trackpad acceleration** (Off, Gentle, Medium or Strong): slow finger movement moves the pointer less, for precise aiming, and fast swipes move it farther. The speed is averaged over the last few moves by their timestamps, so one jittery sample does not change the gain. Leave it on unless you want the pointer to follow your finger one to one.
- **Glide after a flick** (Off, Short, Medium or Long): after a quick flick, the pointer keeps moving and slows down. Touching the screen stops it at once, and so do changing the touch mode, opening the Control Center, picture-in-picture, leaving the app and disconnecting. A finger that rests before lifting, a drag and a two-finger scroll do not glide.
- **Trackpad area** (Full screen, Right half, Left half, Bottom half or Top half): Trackpad and Local cursor gestures count only when the first finger lands in that part of the screen; a gesture that starts elsewhere is ignored until every finger lifts. Use it to keep a thumb resting on one side, for example in strategy games.
- **Three-finger tap** and **Four-finger tap**: assign each gesture to **System keyboard**, **PC keyboard**, **Keyboard & mouse**, **Middle click**, or **Off** in Settings → Touch & keyboard → Touch & mouse. Three fingers open Android’s keyboard by default; four fingers are off by default. **Keyboard & mouse** opens or hides the desktop panel in its saved mode. These gestures work in Trackpad, Direct mouse and Local cursor modes. Lift all fingers quickly without dragging. Four fingers never also trigger the three-finger action; five fingers, a drag or a canceled touch do not trigger either shortcut. A tap counts only when all its fingers land together, so a third finger beside two resting thumbs stays a normal touch.
- **Finger taps in Multi-touch** (off by default): in Multi-touch, three- and four-finger taps normally reach the PC as touches; on, they run the actions above instead.

With an external display, the phone always works as a Trackpad (or stays off with Touch off), since a pointer drawn on the phone would not match the external screen.

How acceleration and glide feel depends on the touch screen's sampling rate; try the strengths on your device.

Direct mouse, native touch and pen positions follow the streamed image, including when cutouts, fold panes or window padding shift it. Touch permission and a working host touch interface are still required for Multi-touch.

## Shortcut buttons on iPhone and iPad

Search Settings for **Shortcut buttons**, tap **Edit** and turn on **Show buttons**. Choose a side for the panel, or **Pop-up** to keep it out of the way until you need it. Start with **Photoshop** for drawing or **General** for everyday shortcuts. The panel starts off. You can save the selection and buttons with a profile or in the game's own settings. Tap the layout name in a stream to switch without reconnecting. This choice lasts for the stream. Drag the grip to move the panel or tap it to swap sides. Use the arrow at the other end to fold it away.

- Tap a layout to use it. Open its **…** menu to edit, duplicate, export or delete it. In **Edit**, choose a button or add one, then choose its label, action, icon and position. Position swaps two places within the current group, in reading order. Preview shows the new size and opacity. Valid changes take effect immediately.
- A tap sends a shortcut once. Turn on **Repeat** under **Tap** to send it again while your finger stays down. **Hold** keeps the keys down until you lift your finger, so you can hold Space with one hand and pan with the Pencil. **Toggle** keeps the keys down until another tap.
- To change an action during a stream, open the layout menu and choose **Edit**. You can also press and hold a tap or toggle button to edit it. These edits last until you disconnect. Use Settings to keep changes for future streams.
- To group related buttons, choose **Group** and then **New group** on the first button. Use the same group name on the other buttons. Open the group’s own button to rename it. Choose whether the group closes after one action. A pop-up has its own setting for this. Closing a panel, leaving a group or switching layouts releases held and toggled keys. The same happens if iOS cancels a touch, Nightjar loses focus or the stream ends.
- **Only the Pencil draws** switches between Touch off and the last normal touch mode. With Touch off, fingers can still press the buttons. To open a pop-up with two or three fingers, tap with all of them together and lift them promptly. A large contact, drawing or hovering with the Pencil, or resting a finger on the screen prevents that gesture. Long press needs finger input on.
- Double-tapping a supported Apple Pencil or squeezing a Pencil Pro normally sends a right-click. You can choose a saved shortcut, show the pop-up, switch Pencil only or turn the action off. Nightjar leaves disabled gestures and system shortcuts to iPadOS. When iPadOS reports a hover location, the pop-up opens beside it. Turn off **Open at the Pencil** in **Apple Pencil** settings to open it in the center instead.

**Import layout** and **Export** use Nightjar's Android touch layout JSON. The shared keyboard and mouse buttons work with Android's TouchLayout reader. The Android pad's custom button data also carries groups and scrolling. Readers that only understand the basic layout may discard extra fields such as tap repeats, macros and the layout’s touch mode. A button stores a copy of the saved shortcut it uses. Editing the original later leaves that copy unchanged.

## Mouse and keyboard

USB and Bluetooth mice and keyboards use Android's input support. Android 8+ provides native pointer capture. **Mouse speed** scales relative movement from 25–400% (default 100%). Finger touches on a physical touchpad, such as a keyboard cover's, are handled as a trackpad: tap to left-click, tap with two fingers to right-click, drag with two fingers to scroll, tap and touch again to drag, and flick for momentum; pressing the touchpad still clicks. The touchpad also follows **Trackpad Sensitivity X** and **Trackpad Sensitivity Y** (−200% to 200%, default 100%, in steps of 10%), applied on top of Mouse speed. A negative value flips that axis, which fixes a touchpad that moves the pointer the wrong way. **Trackpad Scroll Speed** (10–300%, default 50%) sets how far two fingers scroll, relative to the finger's travel on the touchpad or screen itself rather than to its input units. **Swap X and Y axis of the trackpad input** swaps the two axes first, for a touchpad that reports them rotated. None of these change the touchscreen modes, which use Trackpad speed. With **Touchpad gestures on the PC** on, the touchpad's fingers and click go to a PC that takes touchpad fingers instead, so the PC's own touchpad gestures work there (two-finger scroll, three- and four-finger swipes); on other PCs the touchpad stays a trackpad, which the stream says once.

On Android 17 and later, Nightjar asks for individual touchpad contacts while a separate mouse still sends relative movement. Press with two fingers or press the bottom-right corner of a clickpad for a right-click. Tap with three fingers for a middle-click. For pinch gestures, turn on **Touchpad gestures on the PC** and use a PC and app that support them.

**Mouse mode** is **Automatic** by default: Nightjar switches between **Captured** and **Desktop pointer** on its own ([mouse modes](#mouse-modes)). Choose **Captured** to keep relative mouse look in every game, or **Desktop pointer** to keep desktop pointer behavior. Enable **Local mouse cursor** to draw a physical mouse or touchpad pointer on this device at display refresh rate with no round-trip delay; games that hide the cursor still receive raw relative movement. Enable **Mouse back/forward buttons** only when needed; some devices report right-click through the same Android key path.

Open the Control Center and select **Keyboard** (Y) on its first page for Android's on-screen keyboard. Opening it hides the desktop panel. It stays hidden when a stream starts, including on tablets. Hardware key events and text input are sent to the host; Android may reserve system keys. Check the host keyboard layout if punctuation or language-specific keys differ.

Select **Keyboard & mouse** in the Control Center under **More → Controller** for the desktop panel. Use the mode selector in the compact toolbar to choose **Keyboard**, **Trackpad**, or **Combined**. The adjacent key-bank selector opens its choices in the same toolbar; select a bank or use Back to return. Keyboard banks provide letters and numbers, F1–F12, navigation and punctuation, a number pad, and shortcuts. Bank choices scroll horizontally; tall key layouts scroll vertically. The single toolbar frees screen space while preserving key sizes and any custom panel height. Combined mode puts the trackpad beside the keyboard on wide screens and below it on narrow screens.

Tap Ctrl, Alt, Shift or Win to combine it with the next panel key; hold a modifier to send it alone, for example Win to open Start. Selected modifiers stay local until a key is sent. **Shortcuts** includes copy/paste, Show desktop, **Task Manager** (Ctrl+Shift+Esc), **Switch window** (Alt+Tab), **Close window** (Alt+F4) and **Security screen** (Ctrl+Alt+Del). Windows takes Ctrl+Alt+Del only through Rubylight's input driver, so it needs **Keyboard driver mode** on **Automatic** or the virtual keyboard on the PC. **System keyboard** opens Android's text keyboard, which uses its own modifiers.

Move one finger on the trackpad to move the pointer; tap to left-click, use two fingers to scroll, or tap two fingers to right-click. Hold **L** while moving on the pad to drag. The **L/R** buttons work independently of keys and the pad, including in Combined mode.

The panel follows **Local cursor** and **Mouse mode**, using its own pointer-speed setting. Movement scales to the streamed picture, including local-cursor zoom, so a dense display does not slow it down. Empty panel margins absorb touches, and the panel leaves keyboard focus on the stream. In split-screen or freeform windows, the first direct button press works while Android is restoring window focus.

The gear opens customization: key and panel size, background opacity, pointer speed, scrolling direction, tap-to-click, mouse buttons (including optional middle/Back/Forward), trackpad side, visible banks, and modifiers that stay selected for several keys. **Edit keyboard shortcuts** adds, edits, deletes or reorders saved chords inside the stream. Apply saves panel settings for this device; Reset panel restores defaults while keeping saved shortcuts. Closing the panel, changing modes, losing focus or disconnecting releases held mouse buttons and clears modifiers. The host's input permissions still apply.

On macOS, and on Linux under Wayland, scrolling follows the system's natural scrolling setting, in Nightjar's menus and in a stream. **Settings → Mouse & keyboard → Scroll speed** (1–300%, default 100%) sets how far the PC scrolls for a mouse wheel or a trackpad on computers, iPhone and iPad. An iPad's trackpad scrolls much further than a wheel, so try 2–5% there.

### Mouse modes

Both clients offer three **Mouse modes**:

- **Automatic** (the default) works like a mouse on the PC itself. On the desktop, in a launcher or a game menu, the mouse is a desktop pointer: Nightjar draws it on this device with the PC's cursor image, so it moves with no network delay, and it stays inside a game's window when the game keeps it there. When a game hides its cursor, locks it or keeps putting it back in the middle, the next mouse movement captures the mouse, and that movement already reaches the game as raw relative motion. When the game shows its cursor again, the mouse is a desktop pointer again at once, where the game put its cursor; while a mouse button is held, that waits for its release, so a camera drag never ends in a jump. On a PC that can't report its cursor, Automatic is Captured, and the statistics overlay's **Mouse** line says so.
- **Captured** sends relative motion, for games that need mouse look.
- **Desktop pointer** sends absolute positions, for desktop work.

In Automatic, **Ctrl+Alt+Shift+M** switches to the other mode and locks it there for the rest of the stream, and **Ctrl+Alt+Shift+A** locks the current mode or returns to automatic; both can be changed in [stream hotkeys](#stream-hotkeys). Use a lock for a game that hides its cursor but still wants a desktop pointer, or the other way round. On Android, Automatic applies to a physical mouse; touch modes are unchanged, and the mouse stays captured in both modes, because Android lets no app move the system pointer, so Nightjar draws the PC's cursor itself.

### Keyboard follows text fields

On a Rubylight PC, the on-screen keyboard opens when you tap, click or type into a text field in the stream, and closes when the field loses focus. It fits the field: digits for a number field, no suggestions for a password. A field a game focuses by itself leaves the keyboard closed, and once you close it, it stays closed for that field, also when you come back to it, while any other field opens it again. On a phone or tablet, tap the field itself: that also works for a field that has the focus already, on a page you opened during the stream, and right after you moved its window. The stream moves up so the field stays above the keyboard. An attached hardware keyboard keeps typing instead. **Settings → Touch & keyboard → Keyboard follows text fields** (**Mouse & keyboard** on Windows, Linux and macOS) is on by default. Nightjar for Windows, Linux and macOS opens its own PC keyboard, or the system's where there is one, for a field you reach by touch, pen or controller, not after a mouse click or typing on a real keyboard. Under gamescope, which makes a mouse of the touch screen, clicks don't count against it. It never opens by itself while you play with a controller: not while a button, trigger or stick is held, nor in the five seconds after, nor later for that same field. With the controller in mouse mode, a click into a field opens it as usual. On an LG TV the TV's own keyboard opens (**Mouse & keyboard → Auto-open keyboard for text fields**), not while you type on a USB keyboard, and **BACK** closes it.

Nightjar also tells a Rubylight PC this device's keyboard layout, so games that read raw keys get the keys printed on your keyboard, German included.

### Pen

A stylus sends its pressure and tilt to hosts that take native pen input. Nightjar for Windows and Linux also sends how far a pen is turned in the hand, to Rubylight hosts that take it; Android reports no such turn.

### PC keyboard

**PC keyboard** in the Control Center under **More → Controller**, **Ctrl+Alt+Shift+K** or a finger-tap gesture set to **PC keyboard** opens a full PC keyboard over the bottom of the stream: Esc and F1-F12, the number row, letters, Tab, Caps, Enter, Backspace, Space, arrows, Home, End, PgUp, PgDn, Ins, Del and PrtSc. It is for keys a phone keyboard lacks, such as F-keys, Ctrl combinations and Win. Opening it closes the desktop panel and the system keyboard, and the other way round. Nightjar for Windows, Linux and macOS has its own version, described [below](#pc-keyboard-on-windows-linux-and-macos).

- **Modifiers are sticky.** Tap Ctrl, Alt, Shift or Win once to apply it to the next key. Tap Ctrl, Alt or Shift a second time to lock it (red) and a third time to release it; locked modifiers stay held on the PC until released. Tap Win a second time while armed to press and release the Windows key by itself (for example, to open the Start menu). An Alt that was locked and never combined with a key sends a neutral key first when released, so it does not steal focus to a menu bar.
- **Keys repeat** while held, like a PC keyboard, and several fingers can press at once.
- **Layout.** English (US), German (QWERTZ) or French (AZERTY), chosen from the system language (German legends only for German, Austrian, Luxembourg and Liechtenstein locales, so Swiss German gets US; French AZERTY for France and Monaco, so Belgian, Canadian and Swiss French get US). Change it for this stream with the layout label in the keyboard's header, or permanently in **Settings → Touch & keyboard → Keyboard → Keyboard layout**. The keys send key positions, not characters, so the Windows layout on the PC decides which character appears. Set both to the same layout.
- **Choose the keys.** The **Keys** button in the keyboard's header opens three switches: **F1–F12**, **123** (the number row) and **←↑↓→** (arrows and navigation keys). A hidden group gives its room to the keys that stay, and your choice is kept for the next stream. The same switches are in **Settings → Touch & keyboard → Keyboard** (**Mouse & keyboard** on iPhone, iPad and desktop): **Show function keys**, **Show number row** and **Show navigation keys and arrows**. Letters, modifiers, Tab, Caps, Enter, Backspace, Space and Esc always stay.
  - Without the function keys, Esc sits left of the number row, as on a compact keyboard. Without the number row too, it sits at the left end of the Space row, so the letters keep their size. PrtSc, ScrLk and Pause need both the function keys and the navigation keys.
  - Without the number row, Backspace sits right of the right Shift key, as on a phone keyboard. On AZERTY the number row also holds é, è, ç and à, on QWERTZ ß.
  - Showing or hiding keys releases everything the keyboard holds, including locked modifiers.
- **Size and opacity** are in the same settings: the keyboard takes 30-70% of the screen height (default 50%) and 30-100% opacity (default 90%). It only covers the bottom of the stream and respects display cutouts and system bars. It fits landscape phones, handhelds and TVs.
- **Closing releases everything.** Closing the keyboard, leaving the stream or losing input releases every key and modifier it pressed, so none stays stuck on the PC.

While the keyboard is open, controllers and TV remotes steer it and the game gets no controller input; a physical keyboard and mouse keep working. Closing it gives the controller back to the game, and buttons still held at that moment reach the game only after they were let go.

| Control | Action |
| --- | --- |
| D-pad or left stick | Move focus between keys (the focused key has a white outline). Holding repeats the move. Up from the top row moves focus to the close button in the header, Left from there to **Keys** and its switches; Down returns to the keys. |
| A (OK on a TV remote, Select) | Press the focused key. Hold to repeat. Modifier keys arm, lock and release. In the header, press the selected button or switch. |
| B (or the controller's own Back, or Back on a TV remote) | Close the keyboard. |
| X | Backspace |
| Y | Space |
| LB / RB | Toggle Shift / Ctrl |
| Start | Enter |

With **Nintendo button layout** on, A/B and X/Y swap here as they do in games, and a button you remapped for that controller in the button map does what its target does here (a disabled button does nothing). A TV remote uses the D-pad and OK. A controller that reports its D-pad both as keys and as a hat moves the selection once. This works for Android-mapped and USB-driver controllers alike; [gamepad navigation](gamepad-navigation.md) describes how each type of controller is handled.

On iPhone, iPad and desktop, **View** (**Share** on PlayStation, **−** on Nintendo) opens the switches for the keys. Left and Right choose one, the confirm button changes it, and the back button or Down returns to the keys.

#### PC keyboard on Windows, Linux and macOS

Open and close it with **Ctrl+Alt+Shift+K** (**Control+Option+Shift+K** on a Mac) or **PC keyboard** in the Control Center under **More → Controller**. It has US legends and two sizes: **Standard** has every row from Esc and F1-F12 to the arrows, **Compact** has only the numbers, letters and most-used keys, but larger. The button in its header switches between the two, and the one beside it closes the keyboard.

Ctrl, Alt, Shift and Win work as on Android: tap once for the next key, twice to lock and a third time to release. Click the keys, or steer with a controller: A presses the selected key, B closes, X is Backspace, Y is Space, LB is Shift, RB switches the size and Start is Enter. While it is open, your mouse and keyboard stay with Nightjar; Esc closes it. Closing it, opening the Control Center or leaving the window releases every key it holds.

With **Keyboard follows text fields** on, it also opens by itself for a text field on the PC where your computer has no on-screen keyboard of its own.

### Keyboard options

These are in **Settings → Touch & keyboard → Keyboard** (**Mouse & keyboard** on Windows, Linux and macOS). Send system keys is on by default, the others off.

- **Send system keys**: Esc, Alt+Tab, the Windows key and similar go to the PC while input is captured. Many keyboards made for Android send Back from their Esc key; an external keyboard's Back sends Esc too on Android 10 and newer (**Keyboard Back sends Windows key** and **Back button** on **Control Center** take priority when on). A built-in keyboard's Back, as on keyboard phones, stays Android's Back. Android hands Alt+Tab and the Windows key to an app only on Android 16 QPR2 and newer and on many Samsung devices; elsewhere Android keeps them, and Home, power and volume always stay with Android. Open the Control Center with **Ctrl+Alt+Shift+Tab**, Android's Back gesture or navigation button, or **Start+Back+LB+RB** on a controller. Turn it off to leave system shortcuts and keyboard Back to Android. Desktop Nightjar has the same option.
- **In full screen**, Send system keys' third choice: the system keys and a keyboard's Back as Esc stay with Android while the stream is in split screen, a freeform window or picture-in-picture, and go to the PC again in full screen. Desktop Nightjar has the same option for a windowed stream.
- **Keyboard Back sends Windows key**: the Back key of a physical keyboard sends the Windows key (Command on a Mac host). Only keyboard Back changes: a controller's Back, a TV remote, Android's navigation button or Back gesture and a mouse's right-click Back keep their usual roles. With this on, open the Control Center with **Ctrl+Alt+Shift+Tab**, Android's Back gesture or navigation button, or **Start+Back+LB+RB** on a controller. While input is released (Ctrl+Alt+Shift+Z), keyboard Back opens the Control Center as before.
- **Right Alt as Windows key**: Right Alt sends the Windows key, which macOS hosts use as Command, so Right Alt+C and Right Alt+V copy and paste. Left Alt stays Alt. Leave it off if you type characters with AltGr, since Right Alt then no longer works as AltGr.

### Custom keyboard shortcuts

In a stream, open **Shortcuts** (LB) under **More → Quick** in the Control Center and choose **Add shortcut**. Tap the key caps, or pick them with the D-pad and A, in any order: modifiers are always pressed first, so Esc, Ctrl, Shift sends Ctrl + Shift + Esc. The name may stay empty to use the keys as the name. Select a shortcut under **Edit keyboard shortcuts** to change its name or keys, or choose **Delete**. A key the caps don't offer, saved by an older version (such as F13), shows as a cap of its own at the start: tap it to take it out. Desktop Nightjar has the same editor.

**Settings → Touch & keyboard → Keyboard → Keyboard shortcuts** lists the same buttons outside a stream. There, **Add shortcut** takes a name and the keys typed as a chord, such as `CTRL + SHIFT + ESC`, `WIN + D` or `ALT + F4`. Unsaved editor text survives screen rotation.

Choose **Add step** to chain chords into a timed macro. **Hold (ms)** sets how long the keys stay down (10–5,000 ms). **Wait (ms)** sets the pause after release (0–10,000 ms). For example, enter `CTRL + C`, set **Wait** to 100, then add `CTRL + V`. Use **Move up**, **Move down** or **Remove step** to change the sequence. A macro can contain 1–16 steps with at most 30 seconds of holds and waits in total.

Existing shortcuts keep their 100 ms hold and need no conversion. Older versions of Nightjar reject exported shortcut files that contain timed macros. Saving one chord with a 100 ms hold and zero wait keeps the classic format. Any other timing, including a 40 ms hold, saves a timed step. Additional steps start at 40 ms with no wait.

Run a macro like any other saved shortcut, including from a controller combo or the [Hold Start wheel](#hold-start-radial-wheel). On desktop and Android, press **Ctrl + Alt + Shift + 1–9** for the first nine macros in list order, skipping classic chords. Release the modifiers to start. **Ctrl + Alt + Shift + 0** stops playback. A configured stream hotkey takes priority. Starting another shortcut, opening the Control Center, losing focus or disconnecting cancels playback and releases the keys the macro pressed.

Your buttons are cards under **More → Quick** in the Control Center and on its **Shortcuts** page. **Keyboard & mouse → Shortcuts** under **More → Controller** has them too. Tapping one closes the Control Center, presses its modifiers and then its other keys, and releases them in reverse order. If input was released before the Control Center opened, the stream captures it again for the shortcut; without the host's keyboard permission a short message says the shortcut was not sent. Panel modifier selections reset when a shortcut is sent unless you enabled the keep-selected option. Shortcuts use the same input path as the built-in panel keys.

**Controller combo** in that editor, also reached with **Keyboard shortcuts on controller combos** under **Settings → Controller → Controller shortcuts**, gives a shortcut a combo: hold Select (Share, −), then press X, B, A or a D-pad direction, and the PC gets the shortcut without the Control Center opening. It is off until you choose one, and each combo belongs to one shortcut. The buttons count by their place on the controller, even when you remapped them.

- While any shortcut has a combo, the PC gets a short press of Select when you let go, and a long one a quarter of a second late. Any other button or a pulled trigger sends Select at once, before itself. Without a combo nothing about Select changes.
- After a combo, neither button reaches the PC until both are up. The other button first and then Select is no combo.
- Joy-Cons count one by one on Android, also when they are combined: with Select (−) on the left one, only the D-pad combos work there. On desktop, a pair that shows up as one controller has all of them.
- Combos rest while the controller is the mouse and while the Control Center, the Hold Start wheel, an on-screen keyboard or the touch layout editor is open. If Back is Guide, or opens the Control Center on desktop, it is no Select, and no combo runs.
- A combo stays on this device: it is not in an exported shortcut file, and importing one removes the combos here. Changing a shortcut's keys or deleting it removes its combo; renaming and moving keep it.

Key names are case-insensitive. Use letters `A`–`Z`, digits `0`–`9`, `F1`–`F24`, modifiers `CTRL`, `SHIFT`, `ALT`, `WIN`, and names such as `ESC`, `TAB`, `ENTER`, `BACKSPACE`, `DELETE`, `HOME`, `END`, `PAGE_UP`, `PAGE_DOWN`, `LEFT`, `RIGHT`, `UP`, `DOWN` and `SPACE`. `CTRL_RIGHT`, `SHIFT_RIGHT`, `ALT_RIGHT` and `META_RIGHT` select right-hand modifiers; `NUMPAD_0`–`NUMPAD_9` select number-pad keys. Other Android key names are accepted only when Nightjar can forward them to the host.

Choose **Export shortcuts** to save a UTF-8 JSON file through Android's file picker. **Import shortcuts** validates a selected file and asks before replacing the entire saved list; canceling keeps your current buttons. Files can contain at most 32 shortcuts and must be at most 64 KiB. Each shortcut has a unique ID containing 1–64 letters, digits, underscores or hyphens, a nonblank name of at most 80 characters without control characters, and either a single chord in `keys` or a sequence in `steps`. Each chord has 1–8 supported keys without duplicates. A step takes `keys` and optional `hold_ms` and `delay_ms` values (defaults 40 and 0). The Settings editor accepts at most 256 characters for a chord.

```json
{
  "version": 1,
  "data": [
    {"id": "copy", "name": "Copy", "keys": ["CTRL", "C"]},
    {"id": "desktop", "name": "Desktop", "keys": ["WIN", "D"]},
    {"id": "paste", "name": "Copy and paste", "steps": [
      {"keys": ["CTRL", "C"], "hold_ms": 100, "delay_ms": 100},
      {"keys": ["CTRL", "V"]}
    ]}
  ]
}
```

The importer also accepts this format without `version`, common Windows names such as `VK_LCONTROL` and `VK_C`, and supported Windows virtual-key values such as `0x41` for A. Exported files may use `ANDROID_KEYCODE_<number>` when the Android version lacks a symbolic label; this explicit form keeps Android codes distinct from digit keys. Empty `data` is valid and clears the list after confirmation.

<a id="button-combinations"></a>

#### Button combinations

**Settings → Controller → Controller shortcuts → Button combinations** maps 2 to 4 controller buttons (including back paddles) pressed together to press and hold **Guide**, **Quick Access** (which sends **Share / Misc** and needs a Steam Controller on the PC), or any other remappable controller button. It is empty by default.

- Press the combination's buttons together (within 80 ms) to hold the chosen button on the PC until you let go of any of them (so holding Guide and Steam Guide chords work). None of the combination's buttons reaches the PC until all of them are up.
- Buttons not in any combination are never delayed. A button in a combination pressed alone waits up to 80 ms, or sends immediately on release (as a 50 ms tap) or when you press another button or pull a trigger.
- Inputs match physical buttons even when remapped or disabled, and the target goes straight to the PC after single-button remapping and **Keep Steam buttons on this device**, so two back paddles can open Steam or Quick Access on the PC while the physical Steam and **…** buttons stay on your Steam Machine or handheld.
- Combinations equal to or part of the active Control Center combo or Stream exit shortcut, or equal to an assigned Select keyboard shortcut, are refused; Nightjar's own Control Center, Guide-hold, Back-menu and exit shortcuts always look at the raw buttons first and win. Combinations stay on this device (never carried by backups), pause while controller mouse mode, the Control Center, the Hold Start wheel, an on-screen keyboard or the touch layout editor is open, and always release any held target if focus is lost or the controller disconnects.

## Display arrangement and administration

Open your PC's menu → **PC settings… → Display on the PC → Display arrangement**. The choice is saved per PC and applies from the next stream; **Settings → Display & image → PC display → Display arrangement** sets it for every PC without a choice of its own. The arrangements apply to PCs whose host supports display modes (Rubylight 2.2.1 or later). Other PCs with a virtual display only use one or not: their own settings offer **The PC's own setting** and **Virtual display** (a **Virtual display** switch on Android).

| Choice | What happens on the PC |
| --- | --- |
| The PC's own setting | Keep the host's display settings. |
| Virtual display | Use a virtual display matching the stream, placed as the host's display settings say. |
| Exclusive | Use a virtual display and switch the PC's other monitors off during the stream. |
| Extended | Keep the other monitors on; choose whether the PC display or virtual display is primary. |
| Extended and separated | Keep the other monitors on, but place the streamed display far away in the desktop layout. Choose which display is primary. Both displays share the same Windows session. |
| Physical display | Stream the PC's monitor without adding a virtual display. |

The host restores the display layout when the stream ends. These choices apply to normal streaming; Remote Monitor and Input-only retain their host-controlled behavior. Remote Monitor asks for a virtual display when the Virtual display value is on, which The PC's own setting turns off and Virtual display turns on. A saved choice is sent only to a host with display modes. With **The PC’s own setting** and **Rotate**, Android can follow a turn when the PC reports that it will use a virtual display by default. With an older PC app, choose **Virtual display** explicitly to follow a turn.

On Android, long-press **Remote Monitor** in the PC’s app list and choose **Stream settings**. Under **Where the sound plays**, choose **The PC** to silence the tablet and keep the sound on the PC, or **Both** to hear it on both. Save your changes. The same settings apply when you resume Remote Monitor on this PC. Desktop and individual games keep their own settings.

On every host except NVIDIA GameStream, **Open the PC's web UI** in an online PC's settings opens the host's web UI in your browser, at its default port six above the PC's HTTPS port. Manage applications, paired devices and host settings there. The web UI uses its own login; pairing does not sign you in. Remote access needs a reachable web UI port, which is separate from the streaming ports. The dialog's address can be selected and copied if no browser is available.

## Cover controls

On Android foldables that offer a rear presentation, open the phone and choose **Settings → Controller → Cover controls**. Turn it on and choose the button and size for each corner of the cover. The percentages shrink each zone toward its center so you can leave space for your grip. During play, switch the controls on or off under **Control Center → More → Controller**. They start off because powering the second screen uses more battery and the phone may raise the inner screen’s refresh rate.

Hold the phone with the game facing you. From that position the top left and right zones are LT and RT (L2 and R2), with LB and RB (L1 and R1) below them. Press for a full trigger, slide up to ease off and back down to press harder. A finger keeps its button until you lift it. Broad contacts are ignored. The controls follow the on-screen controller’s opacity and press vibration and share its player slot, even if the front buttons are hidden.

The phone decides when both screens can run together. Open it fully if the option disappears when partly folded. Cover controls pause in picture-in-picture and are unavailable with Dual screen, split streams or video on an external display. The outer panel must accept touch during presentation. Android 17 and later must also report a separate touchscreen for the second display. A camera preview alone does not establish support.

## On-screen controls

Turn on **Settings → Touch & keyboard → Show on-screen controls**, or use **On-screen controls** in the Control Center under **More → Controller**. The virtual gamepad supports opacity, press vibration, a Guide button and an L3/R3-only layout. **Vibrate on press** makes the controller's buttons and sticks, the WASD stick, the PC keyboard's keys and the trackpads' taps and mouse buttons vibrate when pressed. This press feedback follows the phone's touch feedback setting. With on-screen controls on, the same switch also lets a game's rumble vibrate the phone when no physical controller takes it, whatever the touch feedback setting.

The sculpted dark-metal on-screen controller features double-ring analog sockets, face buttons a thumb can press two at a time, sticks that follow your thumb (**Floating**, the default, centres a stick where your thumb lands; **Fixed** waits at the drawn stick) with their own deadzone (8 % by default), and a stick click by a tap, then touch. Its look stays readable over bright and dark scenes: a button lights ruby the moment you press it, and the sticks show their travel and deadzone.

Select a control to see how far its **Touch area** extends beyond its visible edge. The toolbar moves out of the way if there is room. Drag the toolbar by its grip to keep it where you want it.

During a stream, **Edit controller layout** in the Control Center under **More → Controller** edits it in place: drag a control to move it, pinch it to resize it, or tap it to pick it and drag its round corner handle to set its width and height on their own. A control you move or resize snaps to a fine grid and lines up with the middle of the screen, with other controls and with its twin on the other side; a guide line shows what it lined up with. A small toolbar, which you drag anywhere by its grip, holds **Add** (the controls the layout leaves out, grouped as Gamepad, Keyboard & mouse and Extras, including mobile FPS touch zones for floating WASD with push-to-sprint, floating analog sticks, stealth camera look with tap clicks, and custom keyboard/mouse/scroll buttons with Hold, Toggle and Aim-while-holding modes), **Preset** (including Default, Minimal, Full, FPS Keyboard & mouse, FPS Gamepad and quick split-screen presets), the mirror lock (**Mirror left and right**: a control's left or right twin moves and sizes with it), **Undo**, **More** (every control's size and opacity, the button glyphs, and where **Done** keeps the layout), **Reset**, **Cancel** and **Done**. A picked control shows its own choices in the toolbar's tray: fade or hide it, its **Touch area**, and for the face buttons and the D-pad **Split**, which makes each button or direction a control of its own, and each of those offers **Join**. An earlier Nightjar version shows neither the face buttons nor the D-pad of a split layout; join them before going back to one. A hidden control returns to **Add**. The layout is kept for all games, for one game or for one controller.

**Look zones on Android.** Drag on a **Look (Mouse)** or **Look (Stick)** touch zone to turn the game's camera. Its **Sensitivity** goes from 25 % to 800 % (100 % by default), and **Acceleration** makes slow movements finer and fast ones stronger. Look (Stick) pushes the right stick, and a game turns no faster than at a full push. After a faster swipe the camera therefore keeps turning for a moment, up to about a fifth of a second. The stick stays at full tilt longer within that time and centers more quickly at the end. That makes up for part of the swipe, so a fast swipe still turns less than a slow one of the same length. To stop the camera sooner, put a finger down again on the zone or on a button that aims. If fast swipes turn too little, raise the camera speed in the game as well. If slow swipes with **Look (Stick)** do not turn it at all, the game ignores the middle of the stick: raise **Skip the game's dead zone** in the zone's settings (0 % to 40 %, 10 % by default) until a slow swipe just turns the camera. Gyro aiming does not use it.

If the PC does not report its cursor position, **Local cursor** can stay still while you aim with **Look (Mouse)**, and the next trackpad touch may move the PC pointer back to the cursor you see.

**Gyro aiming on Android.** In **Edit controller layout**, select a **Look (Mouse)** or **Look (Stick)** touch zone and choose **Gyro aiming**. It starts off. Choose **Always while playing** to aim without touching the screen, or **While a selected button is held or toggled on** to aim only with the buttons you pick: your custom buttons and the controller’s own single buttons on the screen, such as LT. A custom button set to **Toggle (tap on/off)** keeps the gyro on until you tap it again. On some devices, turning the screen also switches it off; tap once more. To pick one of A, B, X and Y or a D-pad direction, split its cluster first. The editor marks the picked buttons on the screen. Adjust **Gyro sensitivity**, and choose under **Gyro acceleration** how a fast turn aims: **Linear** (the default) treats every speed the same. With **Look (Mouse)**, **Gentle**, **Medium** and **Strong** take a fast turn up to 1.5, 2 and 3 times as far; with **Look (Stick)**, they push the stick to its edge at a slower turn, never past it. Slow, small corrections stay as precise with all four. The zone’s Y inversion also applies to gyro aim.

One Look zone at a time can use gyro aiming in each orientation. Aiming pauses if controller motion is already sending this device’s gyro to the PC. You can [move saved layouts to another Android device](sharing.md#move-saved-touch-presets-between-android-devices). Older versions can drop the gyro settings when you save a layout again, and cannot import a layout whose gyro uses one of the controller’s own buttons or the Gentle or Strong curve.

**Touch area** (100 % to 300 %, 100 % by default) lets a finger that lands around a stick, button or trackpad still work it, for controls you hit by feel. Where touch areas overlap, the finger works the control nearest to it. At 100 % a control takes only the touches on itself.

Earlier versions also had a classic controller, the default **Controller style**. The first time the controls appear after the update, a layout arranged in it is carried over once to this controller, with each control's place, width, height and opacity. Face buttons still standing in their diamond become the face cluster; moved apart, they become its four separate buttons. With **Nintendo button layout** on, each place keeps sending the button it sent before, also when the classic layout was never moved: its face buttons become four separate buttons with B at the bottom. The setting itself swaps buttons only on physical gamepads. A player who was still on the classic controller gets that arrangement even if they had saved layouts for all games in this one, and with Nintendo button layout their layouts for one game swap the face buttons the same way. A player who had picked **Modern** keeps their layouts as they were.

- The **WASD stick** is not in the default layout. In **Edit controller layout** tap its tile under **Add**, then move, resize and fade it like any other control; **Hide** takes it out again. It looks and moves like the other sticks, with the same deadzone, but holds keys: W, A, S or D in eight equal directions, both neighbouring keys on a diagonal. A key changes only once the thumb is a few degrees past a border, so a thumb resting on one does not flicker. It vibrates with a light tick on entering W, A, S or D and a firmer click on entering a diagonal, only on a change. Every key goes up when you lift, when Android cancels the touch, when the stick is hidden, and when the stream ends or loses focus. **Reset** removes it again.
- The **pointer touchpad** is not in the default layout either. Its **Add** tile places a Steam-Deck-like pad that moves the PC's pointer: slow movement is precise and a quick flick crosses more of the screen, a tap clicks, a two-finger tap right-clicks, and two fingers dragged scroll. With the pad picked, the **Mouse** and **Camera** cards choose what it does; the pad shows its mode. In Camera, the same movement pushes the right stick as a **Look (Stick)** touch zone does. **Trackpad speed** and **Trackpad acceleration** apply to it in both modes as they do to the screen's own touchpad.
- Each orientation keeps its own layout, for all games or for one game; **Only for this game** in the editor decides which. A game with a layout of its own always keeps it, even after another game saves one for all games. **Preset** selects Default, Minimal or Full controls without changing the glyph family or the touchpad's mode, and **Button glyphs** labels the face buttons and shoulders as Xbox (the default), PlayStation or Nintendo. The buttons still send the same Xbox buttons to the PC, so the Nintendo layout is for reading, not for swapping A and B.
- **A layout for one controller.** While a controller is connected, the editor offers **Only with** and the controller's name: turned on, **Done** keeps the layout for that controller model in every game. It shows whenever the controller connects, also with **Hide on-screen controls while a controller is connected** on, and the layout for this game or all games comes back when it disconnects; with several such controllers, the last one connected wins. While it shows, **Remove the layout for** the controller, under the editor's **More**, deletes it and leaves the other layouts as they were. Saving the layout for this game or all games instead takes the controller's layout away.
- **Hide on-screen controls while a controller is connected** (on by default) takes the controls off the screen while a physical gamepad is connected and brings them back when it leaves. They stay with **Only L3/R3** and **On-screen controls as their own player**, which use touch together with a pad, and when **Controllers** is **Off**, since a pad the app does not send cannot replace them.
- **Controls below the picture** (off by default, on Android, iPhone and iPad) moves the picture up and makes it smaller if needed, so the controls sit below it with a layout of their own. When the resolution follows your screen, the stream starts at the size of the part above the controls. When a controller connects or you turn the controls off, it changes to the full size; when the controls come back, it makes room again after about ten seconds. With **Render through Vulkan** on Android, or a PC that cannot change the size of a running stream, the size stays until the next stream.

**Show Touchpad button** (off by default) adds a button that clicks the touchpad of a PlayStation controller on the PC, below Home. While it is on, player 1 (the on-screen controller, or a handheld's built-in controls) connects as a PlayStation controller, unless **Connect as** chose another type.

**Steam Controller controls** (off by default) is for a PC that turns them into a Steam Controller, such as one whose controller type is the Steam Controller. Some hosts also do so on their own for games started through Steam. It adds that controller's two trackpads, the back buttons L4, R4, L5 and R5, and grip touch to the on-screen controls; they move, resize, fade and hide in the layout editor like every other control. A finger on a trackpad touches that pad on the PC, and a tap on it clicks the pad as its own press does; a drag or a lingering finger only moves. A tap on a grip holds it until the next tap. A finger on a stick also sends that stick's touch, as the real controller's capacitive sticks do. The controls join player 1's controller as one Steam Controller, or form their own with **On-screen controls as their own player**. On any other PC they do nothing, and the rest of the controller works as usual.

**On-screen controls as their own player** (off by default) makes the on-screen controls controller 1 on the PC and counts physical controllers, built-in ones too, from 2, for example to give them their own Steam layout. It needs **Controllers** set to **A player each**.

**Reset controls layout** in Settings restores the default sizes and positions in both orientations, including layouts kept for one game.

### Per-game controls

Choose **Controls for this game → Add control** in the Control Center under **More → Controller** and pick a type:

- **Keyboard or mouse button**: a key or chord (`W`, `SPACE`, `CTRL + C`) or a mouse button (`MOUSE_1` left, `MOUSE_2` middle, `MOUSE_3` right, `MOUSE_4` back, `MOUSE_5` forward).
- **Gamepad button**: A, B, X, Y, LB, RB, LS, RS (stick clicks), Back, Start or Guide.
- **Analog trigger**: LT or RT. Pressing it pulls the trigger fully.
- **Analog stick**: the left or right stick. The deadzone (0–50% of the stick's travel) sends nothing near the center, and the rest of the travel is rescaled so small movements still register.
- **D-pad**: eight directions, with the center quarter ignored.
- **WASD stick**: a stick that holds keys instead of moving an axis, `W + A + S + D` by default (up, left, down, right). **Diagonals** sets how far either side of a diagonal both neighboring keys are held: 0 never holds two keys, 45 gives eight equal directions, 90 holds two keys everywhere off the axes.

Sticks and WASD sticks can be **floating**: the stick centers wherever the thumb lands inside its area, so make the area large (for example the left third of the screen). A fixed stick centers in the middle of its area.

Buttons and triggers hold while pressed. **Tap to hold; tap again to release** turns one into a toggle for actions that would otherwise need a long press. TalkBack, Switch Access and keyboard activation can also activate a button; ordinary activation sends an 80 ms press. Sticks, D-pads and WASD sticks take touch only.

The same key, mouse button or gamepad button can be on several controls. Each control releases only its own press, so a shared key stays down until every control holding it lets go. Two sticks on one side send whichever is pushed further.

Gamepad controls join controller 1, the same slot as the fixed on-screen gamepad and a first physical controller; their input is combined. They work without turning on the fixed on-screen gamepad, and like it they send each change a few more times over the next 75 ms so a dropped packet cannot leave a stick pushed.

Set width and height as percentages of the control surface; every control keeps at least a 48 dp touch target. Select **Move game buttons**, drag controls into place, then **Save layout and play**. Touch input to the PC is paused while placing controls. **Snap to grid** (Off, 2.5%, 5% or 10% of the shorter screen edge) shows the grid while moving and snaps each control's top-left corner to it; a control that cannot reach the far edge on the grid can sit flush against it. The grid size is saved for this device. Select a control's name in this menu to edit or delete it.

Layouts and their visibility are saved separately for each PC and game, using the app UUID when available and its numeric ID otherwise. Resume and Running Game tiles select the established game's saved controls when the stream connects. Opening the menu, hiding the layout, entering picture-in-picture, the stream losing focus, leaving the activity, disconnecting, canceling a touch or replacing a layout releases everything the layout holds: keys and mouse buttons go up, gamepad buttons go up, triggers return to 0 and sticks recenter. The host's ordinary keyboard, mouse and gamepad permissions still apply; no host extension is needed.

**Export or share layout** offers selectable JSON, **Copy JSON**, and a JSON file through Android's share sheet. The share sheet may leave the stream according to Android's activity lifecycle; the PC game remains running. On another game or device, **Import layout** accepts pasted JSON and replaces that game's controls only after pressing **Replace**. Layouts are limited to 32 controls and 64 KiB. Coordinates are normalized so layouts scale across devices; review placement on a different aspect ratio.

Layouts with only keyboard and mouse buttons are still saved as version 1, so older Nightjar releases can import them. A layout with any other control is version 2. Unsupported versions, duplicate IDs, unsupported keys or buttons, out-of-range deadzone or diagonal values, nonfinite or off-screen geometry and invalid mouse bindings are rejected without changing the current layout, and the message names the problem and, for a single control, its number and name.

#### Import from Artemis

To move a layout from Artemis, export it there (**Export keyboard layout** for the on-screen keyboard, and keep your **Custom Keys** JSON file if you use custom keys). In Nightjar, long-press the game in the library (or use its options button), choose **Import game controls**, and pick the layout file, the Custom Keys file, or both together. **Import layout** under **Controls for this game** in the Control Center also accepts either file's text. Nightjar shows what it will import and lists everything it skipped, with the reason, before you press **Replace**.

| Artemis element | In Nightjar |
| --- | --- |
| Keys (`key_…`), including toggling ones | Keyboard buttons; toggling ones become **Tap to hold** |
| Mouse buttons left, middle, right, and the toggling right button | Mouse buttons |
| Keyboard stick (`rocker_1`) and keyboard D-pad (`dpad_1`) | WASD sticks with W, A, S and D; the stick's double-tap center key (Shift) is skipped |
| Custom keys (`VK_*` names or `0x..` codes; `sticky` toggles) | Keyboard buttons; `VK_LBUTTON`, `VK_MBUTTON`, `VK_RBUTTON`, `VK_XBUTTON1/2` alone become mouse buttons. Keys the Moonlight protocol cannot send, and keys mixed with mouse buttons, are skipped |
| Touchpad areas (`m_9`, `m_10`, `m_11`) | Skipped: no equivalent |
| Elements turned off or hidden in Artemis | Left out, and counted in the summary |

Artemis saves pixel positions without the screen size, so Nightjar reads them against this device's screen in landscape. A layout made on a larger screen is scaled down to fit, and the summary says so; check the placement either way. A Custom Keys file on its own has no positions, so its keys are laid out in rows as Artemis does, made smaller where needed (as on a portrait screen) so that every key fits without covering another. Custom keys placed in a layout file need the Custom Keys file picked together with it; otherwise they are listed as skipped. Layouts of Artemis's fixed virtual gamepad are not exported by Artemis and so cannot be imported.

### Magnifier

**Magnifier** in the Control Center under **More → Picture** puts a small window over the stream that shows one part of the picture larger, such as a minimap, while the rest keeps its size (Android, Windows, macOS, Linux, iPhone and iPad). Drag it to move it, pinch it or turn the mouse wheel over it to zoom from 1.25× to 6×, and drag its lower right corner to change its size. The **X** in its corner or the tile closes it. Touches and clicks beside it reach the game as before, and nothing done on it reaches the PC. A captured mouse has no pointer to put on it; on a computer, open the Control Center and use the mouse on the magnifier beside it.

It stays open when the stream reconnects. Place, size and zoom are kept on the device for the next stream, which starts without it. Screenshots leave it out, and picture-in-picture hides it.

On Android the magnifier draws the picture a second time on the GPU, so Nightjar has to draw the stream itself: with **Render through Vulkan**, PyroWave, upscaling, Frame Warp or a 3D color LUT. Otherwise the tile says which setting to change. It does not work with **Direct to screen** set to **Fastest, may tear**, and is not offered while the picture is on an external display.

On a computer, iPhone or iPad no setting is needed. Only where Linux shows the video on a display plane of its own, without a desktop, the tile says that the picture can't be magnified. **Magnifier** can also be put on the quick wheel. Apple TV and LG TV have no magnifier.

### Tablet zoom and external displays

Choose **Zoom** in the Control Center under **More → Picture** (**Enable pinch zoom and pan**). Pinch to zoom freely from 0.5× to 4× and drag two fingers anywhere within the screen, including across black borders (so edges and corners of full-screen windows, such as upper-right close buttons, can be pulled inward into clickable reach while keeping a small part of the picture on screen). Even without toggling **Zoom**, pinching past the gesture threshold zooms in or out across the same range and pinching back to 1× resets the view and restores two-finger scrolling. One finger keeps the selected touch mode, and touch, pen and absolute mouse positions map through the active zoom and pan. Trackpad movement stays relative; in Local cursor mode the drawn pointer stays over the same spot of the zoomed image. While zoom is enabled, two fingers move the view instead of scrolling on the PC; a quick two-finger tap still right-clicks in Trackpad and Local cursor modes. **Reset zoom** on the Quick page restores the full image.

To play on a dock, a USB-C or HDMI monitor, or a wireless display that supports Android presentations, choose **Video output** under **More → Picture** in the Control Center and select the display. The item appears while Android offers such a display. Video moves to the monitor, and the device becomes a touchpad with its keyboard toolbar, game buttons and Control Center. Switching reconnects the stream to the same running game; if that game stopped or was replaced in the meantime, the reconnect fails rather than starting or quitting anything. This works with any Moonlight-compatible host and leaves the PC's display layout unchanged. Displays that Android offers only for mirroring cannot be selected.

Select **This device** to return; unplugging the display does the same. The choice lasts for the session and survives reconnects. Picture-in-picture does not start automatically while video is on an external display.

Nightjar follows the external display's refresh rate. With hosts and decoders that support [in-place reconfiguration](recovery-and-quality.md#choosing-automatic-quality) (Rubylight 3.0), a stream that follows the display rate updates its frame rate and automatic-quality ceiling without reconnecting.

On an external display, **Balanced** pacing shows pictures as they arrive, because Android's frame callbacks follow the built-in display. With direct output, a fixed refresh rate and a stream within 2 % of it, Nightjar learns the external display's refreshes from when pictures were shown. Once several pictures within a second narrowly miss a refresh, one that would share a refresh with the picture before it waits for the next, so neither is lost. A picture waits one refresh at most. With a game at the stream's rate, over more than a few seconds they wait half a refresh on average at most (8.3 ms at 60 Hz, 4.2 ms at 120 Hz). A slower game's own pictures can wait longer, up to that whole refresh, on a display at an exact multiple of the game's rate. Nothing waits while pictures arrive in good time, or with **Low latency** or **Ultra low latency**. At any other rate, with VRR or with **Render through Vulkan**, the session uses the lowest-latency path throughout and says so. The saved pacing setting is unchanged. Phase-lock timing is not sent for external displays.

### Touch mapping and video scaling

Every [video scaling](video-and-latency.md#video-scaling) mode maps touch and mouse input to the stream pixel under your finger. Direct mouse, Multi-touch, a pen and an absolute mouse go through the video's rectangle and then pinch zoom, so a tap lands on what you see in Fit, Fill, Stretch and 1:1 alike. A touch on a border beside a Fit or 1:1 picture goes to the nearest edge of the stream. In Fill, the cropped edges are still part of the stream: Trackpad and Local cursor can move the pointer there, and the drawn pointer then leaves the screen until you move it back. Trackpad speed follows the picture's size on screen, so the pointer keeps pace with your finger in every mode. On-screen controls and per-game touch buttons stay where you placed them; they belong to the screen, not the video. When the screen turns ([orientation](video-and-latency.md#orientation)), touch buttons keep their place as a share of the screen's width and height, the on-screen gamepad is laid out again, and input maps through the new picture rectangle.

## Microphone

Turn on **Settings → Audio → Microphone forwarding** (off by default) to talk in games and chat apps on the PC; Nightjar asks for microphone access, and the PC hears it as its streaming microphone. Mute it with **Microphone** under **More → Audio** in the Control Center or with the **microphone button**: a round button on the stream that mutes and unmutes with one tap. Drag it anywhere and it stays there. It shows while the PC takes the microphone; hide or show it on the Audio page, or turn it off with **Microphone button** in Settings.

The microphone's effects sit under **More Audio settings**:

| Setting | Default | What it does |
| --- | --- | --- |
| Echo cancellation | Automatic | On with the speaker, off with headphones and Bluetooth headsets, following a switch during the stream. Pick On if the PC hears its own game sound through a headset. |
| Noise suppression | On | Filters fans and other steady noise. |
| Automatic gain | Off | Levels a voice that swings between quiet and loud. |
| Microphone gain | 100 % | 25 to 400 %, applied before sending. Loud peaks are rounded off instead of crackling. |

Bluetooth LE Audio earbuds can sound worse during a stream than in a music app. With such earbuds connected, **Settings → Audio** shows **Play sound as media** under **Microphone forwarding**, off by default. Nightjar then plays the stream's sound as media, like a music or video app, instead of as a game's. It can add a little delay, and applies to the next stream. While the earbuds' own microphone is in use, the sound can still get worse. Choose **Built-in microphone** under **Microphone input** to avoid that. Nightjar 8.1.0 offered to give back the microphone permission instead. That was wrong, and the button is gone.

A device without one of these effects, or one that refuses to turn it on, says so in the stream and the setting reads "Not on this device". When the microphone stops during a stream, for example because another app took it, Nightjar says so and mutes it; unmuting tries it again. Remote Monitor sessions never open the microphone. Nightjar for Windows and Linux has echo cancellation (Automatic, On or Off) and none of the other effects.

## Input-only on any PC

Input-only turns the phone into a controller, keyboard or touchpad for a game shown elsewhere, for example on the PC's own screen or on another device's stream. Rubylight, Vibepollo and Apollo have a Remote Input entry of their own that starts no video or audio at all. On a Rubylight PC, turn on **Settings → Sound & controls → Input devices → Remote Input app entry** in the PC's console. Then open **Remote Input** in Nightjar's library. Nightjar keeps using this entry on Rubylight even with **Input-only on any PC** on. If the entry is disabled on the PC, no replacement appears in the PC or game menu. On Apollo, turn on its input-only mode.

Other hosts (Sunshine, GameStream, Apollo with its input-only mode off) have no such mode. Turn on **Settings → Streaming → Input-only on any PC** (off by default), then long-press a game in the library and choose **Input-only**. Nightjar then starts an ordinary stream at the smallest size every host accepts and discards it on the phone:

- The PC still encodes and sends video at 640 × 360, 30 fps and 0.5 Mbps with stereo audio. That uses about 0.7 Mbps with error correction, or roughly 310 MB an hour. The row in the game's menu and the stream screen say so.
- The phone does not decode or show the video (no decoder starts) and does not play the audio. Its video and audio still arrive, so the host sees a healthy client.
- The stream asks the PC to keep its own sound and its display mode: no optimal game settings, virtual display, HDR or VRR.
- The row appears only for the running game, or for any game while the PC runs none. It never quits a running game; if another game started meanwhile, the stream stops with a message instead.
- The row is disabled, with the reason, until this device is paired and the host allows it to view streams and send input.
- If the host refuses the stream, the error says so. A host that allows only one stream at a time refuses it while another device streams: end that stream or raise the host's limit on simultaneous streams.
- Hosts that set their display to the client's resolution in their own display settings may switch to 640 × 360. Turn off that option on the PC for Input-only.

The Control Center and Back behave as for the host's own Input-only. **Leave** keeps the game running.

## Leaving a game

**Leave** stops streaming on this device. Unless you or the host chose to quit on leaving, the game keeps running so you can resume it later. **Pause** keeps the stream open and pauses the game itself on a compatible PC. See [Pause a game](console.md#quick-suspend).

- To end a particular game every time you leave, long-press it in the library, open its options or open its page and enable **Quit the game when I leave the stream**. Nightjar remembers this choice for that PC and game on this device. The menu shows **Quit game** and asks before ending the game. The exit hotkey (**Ctrl+Alt+Shift+Q**) and the picture-in-picture exit also ask the PC to quit. If the PC refuses or does not respond, the stream still closes and Nightjar tells you the game is still running. A lost connection, an error, the PC ending the stream or closing the app never triggers this option. It appears only for games in the PC's library when this device may launch and quit them, and not for the PC's desktop unless you turned it on there before.
- To quit once, choose **Quit game** in the stream menu, or long-press the running game in the library or the PC in the PC list and choose **Quit game**. Confirm only after saving your progress. For the PC's desktop, the library and the PC list say **End session**: no game closes.
- **Quick resume** (Settings → App): a tap on a PC that is running a game goes straight back into the game instead of opening the library. The PC's menu still opens the library. Off by default. In the library, a tap on the running game always resumes it.

Quitting uses the standard Moonlight request, so it works with any compatible host that gives this device permission to launch apps. A host may refuse to quit a game another device started.

## Shortcuts

### App navigation

Outside a stream, use D-pad/Tab to navigate and Enter/A to select. Long-press Select or use Menu/Shift+F10 for PC and app actions. **Ctrl+N** on the PCs page adds a PC, **Ctrl+,** opens Settings, **Ctrl+F** searches Settings, **F1** opens Help, and **Esc/B** goes back.

In Settings, Right opens the selected switch's help (Left in RTL). TV settings put Controls first; choose **Map a button** before capturing a controller mapping. Settings search includes every group, including Advanced; preset chips show the matching preset, Default before you change anything, or Custom.

### Stream hotkeys

Both clients take the same stream hotkeys, as Moonlight's desktop client does. **Settings → Touch & keyboard → Stream hotkeys** (**Mouse & keyboard** on Windows, Linux and macOS) changes each one (**Change** records the next 2 to 4 keys: Ctrl, Alt or Shift and one other key; an arrow or Enter alone moves in the dialog and Esc cancels), turns it **Off** or **Reset**s it. A combination another hotkey has is refused, naming that hotkey, and Ctrl+Alt+Del stays with Windows. A hotkey's keys never reach the PC.

| Default | Action | Clients |
| --- | --- | --- |
| Ctrl+Alt+Shift+Tab | Open the Control Center. | Both |
| Ctrl+Alt+Shift+Q | **Leave** the stream. The game keeps running unless you set it to quit when you leave. | Both |
| Ctrl+Alt+Shift+Z | Free or capture the mouse. | Both |
| Ctrl+Alt+Shift+S | Show or hide the performance overlay. | Both |
| Ctrl+Alt+Shift+H | Show the stream's keyboard and controller shortcuts; again, or Esc, closes them. | Desktop |
| Ctrl+Alt+Shift+M | Switch between **Captured** and **Desktop pointer** mouse modes; in **Automatic**, switch to the other mode and lock it. | Both |
| Ctrl+Alt+Shift+A | In **Automatic** mouse mode, lock the current mode, or return to automatic. Without automatic mode the keys go to the PC. | Both |
| Ctrl+Alt+Shift+V / Ctrl+Alt+Shift+C | Send this computer's clipboard to the PC / copy the PC's clipboard here. | Desktop |
| Ctrl+Alt+Shift+X | Toggle fullscreen. | Desktop |
| Ctrl+Alt+Shift+D | Minimize the window. | Desktop |
| Ctrl+Alt+Shift+K | Show or hide the PC keyboard. | Both |
| Ctrl+Alt+Shift+G | [System keys here or on the PC](#system-keys-here-or-on-the-pc). | Both |
| Ctrl+Alt+Shift+P | Show or hide the local cursor and recapture input if needed. With a mouse attached, **Show mouse cursor** in the Control Center under **More → Controller** does the same. | Android |

On Android, the earlier Ctrl+Alt+Shift+C (cursor) still works while that hotkey is unchanged; the first use says where it moved. Ctrl+Alt+Shift+M, which opened the Control Center on Android before, now switches the mouse mode on both clients.

### During a stream

| Shortcut | Action |
| --- | --- |
| Android Back | Open the Control Center. Back moves up one level and closes the menu from the first page. A keyboard's Back key sends Esc (**Send system keys**) or Win (**Keyboard Back sends Windows key**) instead. |
| Hold Start or Guide on a controller | The chosen button opens the [radial wheel](#hold-start-radial-wheel). With the wheel off, hold Start to toggle controller mouse mode if enabled. |
| Hold X / press Y in controller mouse mode | Move in fixed steps / double the step, with **Step-based controller mouse** on. |
| Start+Back+LB+RB on a controller, USB-driver pads included | Open the Control Center once all four are released. The stream keeps running. |
| Start+LB when the controller has no Select/Back button | Send Select/Back. |
| Start+Select when the controller has no Guide button | Send Guide; without Select, use Start+RB. |
| Back on any controller, with **Back button** on **Guide** | Send Guide, also for a handheld's system button that acts as Back and for a controller whose Select is Back. A pad that uses Back as Start keeps it. Android only: desktop controllers report a real Guide button. |
| Select+LB when device-motion fallback emulates a touchpad-capable controller | Send a touchpad click. |
| Three-finger tap in Trackpad, Direct mouse or Local cursor mode | Toggle the system keyboard (or the PC keyboard when set so), or middle-click when **Three-finger tap** is set to Middle click. |
| **Overlay** (RB) in the Control Center | Show or hide the overlay. **Diagnostics** under **More → Picture** chooses Compact, Statistics or Debug. |

Nightjar can also put games on the Android home screen: **Create shortcut** in a game's menu pins that game (Android 8 and later), **Add to home screen** in a PC's settings pins its library, and the **Nightjar PC** widget has buttons to wake the PC, open its library and launch. On Windows and Linux, **Create shortcut** on a game's page puts the game on the desktop or in the app menu. For external game libraries and intent-based shortcuts, see [frontends](FRONTENDS.md).

## Nightjar for Windows and Linux

The desktop client takes a keyboard, a mouse, a touchpad and controllers. It has no on-screen controls; those are Android-only by design. A touch screen scrolls the launcher: a finger drag moves its pages, lists and drop-down menus, a tap still clicks, and a drag that ends over a row does not click it. In a stream every touch goes to the PC at once, and a tap with three fingers opens the Control Center, one with four the keyboard; choose other actions in **Settings → Mouse & keyboard → Three-finger tap** and **Four-finger tap** (Windows and Linux, shown when the computer has a touch screen). Windows 11 keeps such touches for its own gestures until you turn off **Three- and four-finger touch gestures** in Windows Settings under **Bluetooth & devices → Touch**; until then, a round button for the Control Center appears while you use the touch screen. Its settings are listed in the [desktop settings reference](settings.md#nightjar-for-windows-and-linux). Nightjar for macOS uses the same keys with Control and Option in place of Ctrl and Alt (**Control+Option+Shift+Tab** opens the Control Center).

| Input | What it does |
| --- | --- |
| The [stream hotkeys](#stream-hotkeys) | Control Center, Leave, input, overlay, shortcuts, mouse mode, clipboard, fullscreen and minimize. **Help** under **More → Quick** lists them with your changes, and Esc or B from there goes back to the Control Center; the chord on the **Session and graphics** page shows the list over the Control Center. |
| Start+Back on a controller | Open or close the Control Center; Start+Back+LB+RB opens it too, as on Android, unless you chose that combination to leave the stream. With **Back button** on **Control Center**, the controller's Back button opens it alone. |
| Hold Guide for a second | Open or close the Control Center unless Guide opens the radial wheel. **Hold Guide to open the Control Center** sets the time or turns it off. A short press still goes to the PC as Guide. |
| The controller menu combo | Open or close the Control Center, Start+Back by default (Start+Select+LB+RB on Android). **Buttons to show/hide the Control Center**, under **Controller shortcuts** in the Controller settings, chooses another in its place: Select+LB+RB+Y, Start+LB+RB+A, Start+LB+RB+B, LB+RB+X+Y, LB+RB+A+B, or the other platform's default (Start+Select+LB+RB on desktop, Start+Select on Android); on Android, Start+Select chosen there is no longer also Guide for a controller without a Guide button; **Unset** turns it off, and **Reset** sets the default back. Hold Guide and the Back button setting work either way. One combination can't do both: the one chosen to leave the stream isn't offered here, and the one chosen here isn't offered to leave. While another combination is chosen, a button of it pressed alone in the Control Center acts when let go rather than when pressed, and pressed together with another of its buttons does nothing there. |
| The controller quit combo | Leave the stream without the Control Center. Off by default; **Stream exit shortcut** under **Controller shortcuts** offers Start+Select+LB+RB, as in Moonlight, and five others. Settings saved by a version before 8.1, where Start+Select+LB+RB left the stream, keep that choice. With **Back button** on **Control Center**, a combo with Select works as long as Select isn't the first of its buttons pressed. |
| F12 | Save a screenshot of the window to the `screenshots` folder in the configuration folder. |
| Hold Start or Guide on a controller | The chosen button opens the [radial wheel](#hold-start-radial-wheel). With the wheel off, hold Start for 750 ms to toggle controller mouse mode. The stick moves the pointer, A and B click and the D-pad scrolls. |

Outside a stream, **F1** opens **Help** from any page, and so does **?** when no text field has focus; Help is also in the top bar next to Settings. It lists every shortcut above and those of the launcher (arrow keys or Tab to move, Enter to select, Esc to go back, F2 or Shift+F10 for a PC's or game's options, Ctrl+N on the PCs page to add a PC, Ctrl+Plus and Ctrl+Minus to change the UI size and Ctrl+0 to put it back on Auto, F11 for full screen), the controller's buttons in the layout of the controller you use, how to share the clipboard, files, folders and USB devices, and fixes for the most common problems. The Control Center shows each action's shortcut at its right edge.

- **Keyboard:** with **Send system keys** on, Alt+Tab, Alt+Esc, the Windows key and similar go to the PC while input is captured, and Alt+F4 goes to the game (the quit hotkey still ends the stream). On a Mac, Command+Tab, Command+Space, Command+Q, Command+W, Mission Control, Spaces and the screenshot keys go to the PC too, Command as the Windows key a Mac PC reads as Command; they are this Mac's again once input is released, the Control Center opens or another window comes to the front, and a stream that stops responding for a second gives them back. Where a macOS version or environment does not permit overriding these global shortcuts, they stay with the Mac. **System keys only in full screen** keeps them on this computer while the stream is in a window. **Right Alt as Windows key** helps on keyboards without one. Saved key chords are sent from the Control Center, and import and export in the Android app's shortcut format.
- <a id="system-keys-here-or-on-the-pc"></a>**System keys here or on the PC:** **Ctrl+Alt+Shift+G** (**Control+Option+Shift+G** on a Mac) or **System keys** in the Control Center under **More → Controller** switches where Alt+Tab, the Windows key and similar go, whatever **Send system keys** says. The choice stays when you click back into the stream, switch to another window, change to or from full screen or free the mouse with Ctrl+Alt+Shift+Z, until you press it again or the stream starts anew, which a second PC in split screen or the **Reconnect** button does too; a stream that comes back by itself keeps it. A new stream starts from the setting. Everything else you type keeps going to the PC while the stream has the focus. On Android it needs a physical keyboard. Gamescope (Steam Deck game mode) and TVs have no such row.
- **Mouse:** **Automatic** (the default) switches between the two modes below on its own ([mouse modes](#mouse-modes)). **Captured** sends relative motion for games and, on hosts advertising live cursor position sync (`0x5542`, Rubylight 7.0.1+), draws a zero-latency synced host cursor sprite overlay at your display's refresh rate whenever the host shows a pointer; **Desktop pointer** sends absolute positions for desktop work and, with **Local cursor** on, draws the PC's cursor shape locally on this computer from hosts that send it. High-resolution scrolling and the mouse's Back and Forward buttons are sent. On a Mac, a mouse button set to Mission Control, Application windows or Show Desktop in System Settings (**Desktop & Dock → Shortcuts**) opens that on the Mac instead, with **Send system keys** on too and wherever the pointer is.
- **Touchpad and pen:** **Native touchpad gestures** sends the touchpad's fingers to a PC that takes touchpad fingers, so the PC's own gestures work: a precision touchpad on Windows, the touchpad's evdev device on Linux (your user needs the `input` group) and the trackpad on macOS. In **Captured** mouse mode every finger goes to the PC. With a desktop pointer (**Desktop pointer**, and **Automatic** while the PC shows its pointer) one finger moves this computer's pointer as usual; while two or more fingers lie on the touchpad they go to the PC instead, and fewer than two lifts them there. A press made with one finger, such as a drag, stays this computer's mouse. A mouse you use at the same time keeps moving the pointer; on Windows and Linux its wheel notches also pass, while on macOS its wheel waits until your fingers lift. On a Mac, choose **Native touchpad gestures → Exclusive** to keep three- and four-finger swipes on the PC while the mouse is captured. Open the stream menu, free the mouse or switch windows to give swipes back to macOS. If macOS refuses or stops swipe capture, Nightjar tells you once and continues sending touches. Some system gestures remain reserved. No system preference changes. Native pen input is sent where the host supports it.
- **Controllers:** every connected controller becomes a controller on the PC, with motion, rumble and trigger rumble. DualSense over USB adds waveform haptics and its speaker, headset and microphone with **USB DualSense audio and haptics**. **Controller touchpad as mouse** turns a DualSense or similar touchpad into a mouse. **Settings → Controller → Controller buttons** maps buttons and axes per controller model, with each controller's stick and trigger dead zones, and **Connect as** sets the type the PC sees (Automatic, Xbox, PlayStation or Nintendo) when a game shows the wrong buttons, as on Android: Xbox leaves out motion and the touchpad, and Select+LB clicks the touchpad of a controller set to PlayStation that has no touchpad click (the first of the two reaches the game for a moment).
- **Microphone:** **Settings → Audio → Microphone** sends the default microphone to a host that accepts one, with echo cancellation.
