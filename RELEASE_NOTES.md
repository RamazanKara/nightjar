# Nightjar release notes

Full GitHub release notes for Nightjar across Android, Android TV, Windows, Linux, SteamOS, macOS, iOS/iPadOS, Apple TV, and LG webOS.

When `release.yml` publishes a tag `vX.Y.Z`, `scripts/extract_release_notes.py` uses the matching `## New in X.Y.Z` section from this file as the GitHub release body (falling back to the 500-character Google Play changelog in `fastlane/metadata/android/en-US/changelogs/<versionCode>.txt` only when no matching section is filled in here).

- Keep pending notes in `notes.d/<topic>.md` on feature branches rather than editing this file directly.
- Structure each `## New in X.Y.Z` section into three tiers: a 1–2 sentence upgrade summary, `## What's new` / `## Fixes` (with contributor credits `Thanks to **Name** (@login, #N).` above the fold), and `<details><summary>Under the hood</summary>`.
- Use full GitHub URLs (`https://github.com/RamazanKara/Rubylight/issues/N`) whenever referencing an issue or PR in the Rubylight host repository.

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
