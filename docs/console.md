# Home and the session menu

[Nightjar docs](index.md) › [Everyday use](index.md#everyday-use)

Home collects your games across PCs. The PC list shows connection status and the apps each host offers. A host with a native library and session API, such as [Rubylight](https://github.com/RamazanKara/Rubylight) 3.0 or later, also provides store shelves, game details and in-stream PC settings. Other hosts, including Sunshine, Apollo and Vibepollo, keep their classic app grid. These instructions cover Android and desktop unless noted.

<a id="games-and-work"></a>

## Games and Second desktop

On a computer or Android device, **Second desktop** opens a private Windows desktop for approved programs. If the paired PC offers Second desktop, Nightjar shows **Games** and **Second desktop** together. It remembers your last view for that PC. Switching views never starts a stream.

- **Set up Second desktop on the PC.** Pairing lets the devices connect. Even a device with **Everything** or **Host control** needs a separate grant for the second desktop. On Windows Pro, Education or Enterprise, open **Second desktop → Set up** in the Rubylight console, run the checks, add approved applications and choose **Enable & verify second desktop**.
- **Choose access.** Under **Second desktop → Device access**, select **Edit access** for this device. Choose **View**, **Control**, **Full access** or **Custom**, then **Save access**. Internet access always needs a separate choice under **Custom**. In Nightjar, open **Second desktop → Devices** to check what the PC allows.
- **Use Second desktop.** Open approved apps, adjust the display or transfer files within the permissions the PC granted. Switching to **Full desktop** while others are watching needs approval for those viewers.
- **Release control.** On desktop, press `Ctrl+Alt+Shift+R` to release input locally. Changing windows stops clipboard sync. Text you copied from the second desktop stays on the clipboard through a focus change and is cleared when you leave the second desktop.
- **Ordinary Desktop stream:** For the Windows desktop already in use at the PC, choose **Desktop** under **Games**.

## Home

On **Games**, choose **Resume** to return to a running game. If the PC reports that another device is playing, Home names it, for example **Playing on Phone**, and offers **Continue here**. Choose it to [move the stream](#a-games-page) to this device. Open the cover for details or the three dots for more actions.

If nothing is running, Home offers a recently played game or one from the library. You can still select **Play** when artwork is missing.

[Desktop preview](assets/readme/desktop-home.webp) · [Android preview](assets/readme/phone-home.webp) · Both use a sample library.

- **Favourites.** Games you starred. Open a game card's options (long-press it, or press **Y** or **X** on a controller, **F** or **Menu** on a keyboard) and choose **Add to favourites**, or use the star on the game's page. Favourites belong to one PC, so the same title on two PCs is two entries. A favourite whose PC is offline stays on Home with its saved cover.
- **Recently played.** Return to another game without searching the whole library. Check its PC if you play the same game on several machines.
- **Library.** The games of every paired PC, with cover art. A game installed on several PCs appears once, marked with the number of PCs.
- **PCs.** Select the PC name at the top of Home to switch PCs or open its options. An offline PC keeps its last known games and offers **Wake up**. On Android, **Wake up** on Home's large game also starts that game once the PC answers.

To go straight to your game library on a Windows PC, open the menu for **Playnite (Fullscreen)** and select **Open when Nightjar starts**. You can choose a game or Steam Big Picture the same way. On startup, press **Back** during the three-second countdown to cancel. Nightjar can wake the PC, resumes the same game if it is already running and leaves another game alone.

**Settings → App → Startup screen** defaults to **Home**. Choose **Show my PCs** to start with the PC list. **Continue my last game** and **A chosen game** start a game after a three-second countdown. These explicit choices take priority over the last Games or the second desktop view. Switching views on its own never starts a stream. See the [settings reference](settings.md#app).

### Showcase

Choose **Showcase** in **Settings → App → Plugins**. **Play** or **Resume** is selected at the lower left. Move along the tall covers to see the artwork and name of each game. A game without artwork shows its name on the tile.

Once you star a game, switch between **All games** and **Favourites** above the covers. When the row runs off the screen, the grid button opens the full library. Use **View** beside it to change the order or layout. On a TV, press Up from a cover to reach Play and Up again for the bar. Down takes you back to the same cover.

### View

**View**, the button at the first library row on Home, sets how the library is laid out, on Android and on Windows and Linux:

- **Layout.** **Grid**, **Rows**, or **List**: a line per game with a small cover, its store and, from a Rubylight PC that sends it, when you last played it.
- **Group by.** **Store** (a row per store), **Type** (games apart from other apps such as launchers and the desktop), **Collection** (below), **Installation** (the installed games, then the rest; offered while the library has both) or **None** (one library).
- **Sort by.** **Title**, **Last played** or **Play time**. **Last played** is the newest time the game's PCs report (Steam and Playnite on a Rubylight PC), or, when none does, when this device last streamed it, which the game's line also shows; **Play time** is the longest any PC reports. Within a row the installed games still come first. All games follows the same order. A game no PC reports a time for counts as never played. A PC's own list follows the same choice, by that PC's times alone, and offers it too (its options on Android, **View** in its head on the desktop); with **Title**, A to Z, it stays as the PC arranged it.
- **Order.** **Ascending** (A to Z, oldest first, least played first) or **Descending**. On Android, choosing the sort already chosen turns its order around, and its arrow shows which way.
- **Card size.** Small, medium or large.

Phones, tablets and TVs keep their usual look until you change it.

**A PC's own list** has a **Layout** and a **Card size** too, on Android in its options, the last button beside the PC's name: **Grid** for covers or **List** for a line per game, and small, medium or large covers. One choice counts for every PC, whatever streaming software it runs, and is separate from Home's. Until you choose a layout, a PC with up to six games shows them as a list and one with more as a grid. Small covers are the same setting as **Settings → App → Compact game grid**.

**After the first pairing.** **Everything is ready** invites you to choose a game, on Home. Nightjar has already picked the resolution, frame rate, picture quality and HDR choice for the device and the PC. It shows while you use Auto and goes away after the first stream or when you close it. Open **Settings → Quick settings** to adjust the picture or sound. Video codecs are under **Expert**.

**Collections.** When a PC names collections (Steam collections, Playnite categories; Rubylight 3.7 or newer), **Group by** offers **Collection**: a row per collection by name, a game in several in each, then **No collection**. All games has a chip for each. Nothing needs setting up on the PC, and with no collections the option does not appear.

**Hiding a device.** On **PCs**, open a card’s options and choose **Manage PC** → **Hide device**. This works before or after pairing. The PC and its games disappear from browsing on this device only. Pairing, settings and favourites stay saved, and a running game remains accessible on Home. Select **Show hidden** on **PCs** to see hidden cards, even if you hid every PC. Choose **Manage PC** → **Unhide device** to bring one back. A discovered PC that is offline may need to reappear on the network first.

**Hiding a game.** Open a game card's options (on Windows and Linux, right-click it or press **F2**) and choose **Hide game**. It leaves Home, All games and the PC's list on this device only; the PC and your other devices keep it. A running game stays accessible on Home. All games has a **Hidden** chip once a game is hidden, where the same menu has **Show game**.

## A game's page

Choose a cover for the game’s artwork, PC, play time and available clips. Choose **Play** or **Resume** to start. Open **Stream settings** to check the resolution, frame rate, bitrate and profile, or make a change for this game.

**Starting a different game.** If the PC is already running a game, Nightjar names both games before it closes anything. If another device is playing, the question can name that device too. **Cancel** leaves the first game alone. **Quit game** closes it and starts the one you chose. Save your progress first. An automatic start never grants permission to close a game. Over the PC's desktop a game starts without a question, unless another device streams that desktop.

**Pause and play** keeps the first game in memory and starts the next one. On the PC, choose **Settings → Games → App behavior → Pause games → Allow from devices**. Leave the first stream so the game is idle, with nobody playing or watching it. The PC must support pausing that game, allow this device to pause it and have enough free memory for both. When you quit the second game, open the first and choose **Resume game**. If the PC can no longer keep both, Nightjar stops the switch without closing the first game.

**Moving a game between devices.** Choose **Continue here** on Home or select a game that’s playing on another device. Confirm the move if asked and enter your Nightjar PIN if required. The stream ends on the other device and the game keeps running on the PC. **Stream here too** lets both devices watch the same game. Choose **Cancel** to leave things as they are.

The first device shows where the stream went and stops trying to reconnect. If Android’s stream PIN lock is on, select the game again before taking it back. The PC can still require approval or limit who can join.

If the transfer fails, the game keeps running. If the new stream never arrives, the game returns to the first device after 15 seconds, or up to a minute while the new stream is starting. Choose **Resume** there. Even if the game normally closes when you leave, Rubylight gives you a minute to return after a failed transfer.

<a id="play-together"></a>

**Play together.** On a PC whose host offers guests (`session.guests`, provided by Rubylight), **Stream here too** reads **Join**. What it does follows the PC's setting for joining a running game: by default this device streams beside the game with its own permissions, as **Stream here too** does elsewhere; with guests turned on it joins as a guest of the device playing, with the same picture and sound and its own controller on the PC. If the PC asks the player first, that device shows "<device> wants to join your game" with **Let in** and **Deny**; Rubylight waits up to 45 seconds for the answer and Nightjar up to 120 seconds for the host, and meanwhile this device says that it waits to be let in, and a refusal says what happened and what to do. The device playing manages its guests from **More → Guests** in the Control Center: what each may do (**View only**, **Controller**, or **Controller, keyboard and mouse**), **Give keyboard** and **Take back keyboard**, **Kick** and **Block**. The PC's side is in Rubylight's [Guests from other devices](https://github.com/RamazanKara/Rubylight/blob/main/docs/multiclient.md).

When the host lists a game as not installed, **Play** is unavailable and the page says so, for example "Not installed on Living-room PC". A game the host cannot start says "Living-room PC can't start this game".

On a TV the page keeps the backdrop that Home showed for the game. The line above the title says where the game runs or is suspended, that it is not installed, or which store it comes from and how long you played it. The line below says what matters now, such as another running game that **Play** would quit; otherwise it names the genre and HDR support.

<p align="center">
  <img src="assets/shots/tv-game-page.webp" width="720" alt="A running game’s page on a TV, with Resume, Favourite, Options, Quit game and the stream settings (demo data)">
</p>

### Artwork and game info

Nightjar shows the cover, play time, collections and last played date your PC
provides. If the PC supplies a Steam app ID, choose **Get game info from Steam**
on the game page to load more details without a developer key. This sends that
ID directly to Steam, which also sees your public IP address. Nightjar keeps the
answer on this device. Opening the page never starts a Steam search.

With an IGDB key, **Get game info from IGDB** asks IGDB again when Steam's info
is shown, or when IGDB had nothing for the game. The source you asked last comes
first, and the other one fills its gaps. If IGDB doesn't accept your client ID
or secret, Nightjar says so.

For optional background lookups, search Settings for **SteamGridDB** or
**IGDB**. You can also find a service you already use under **Expert →
Artwork and game info**. Clear its fields to stop using it. Steam lookups
still work if you remove a service or it stops answering.

- **Covers from SteamGridDB** for games the PC has no cover for, or only a
  picture the host brings itself. A cover the PC or its launcher set always
  wins. Games are found by their Steam app ID when the PC gives one, else by
  their name without trademark signs, editions and platform tags. A SteamGridDB
  key enables this service. A missing cover is looked up where
  the game shows, on Home and in All games too. While a PC is away, the
  computer shows the covers it already has and looks up none.
- **Genres, themes and time to beat from IGDB** on a game's page, and **Genre**
  and **Length** filters in All games (under 5 hours, 5 to 15, 15 to 40, over
  40, by the usual time to finish). IGDB needs a Twitch developer app's client
  ID and client secret (dev.twitch.tv, with two-factor sign-in on).

Entries that are no games, such as Desktop and Steam Big Picture, are never
looked up. They show a picture in Nightjar's own look, also in place of the
grey one a host brings.

These background lookups run one at a time and at most four requests a
second, and are kept for 30 days (7 when nothing was found, an hour after a
failure). On the computer the pictures take at most 512 MB. Nightjar removes
the least recently used ones first. Artwork is
provided by SteamGridDB and game facts by IGDB.com; IGDB's API is free for
non-commercial use under the Twitch Developer Services Agreement.

<a id="choose-picture"></a>

**Choosing a picture yourself.** **Choose picture** in a game's options gives it
another cover, **Desktop** and Steam Big Picture too. The options open with a
long press or a right click on the game's card, or from its page. LG TVs and
Apple TV do not have it; they show a cover chosen on the PC.

- **Automatic** is the cover as described above: the PC's own, else the one
  SteamGridDB has, else Nightjar's tile.
- **Nightjar's tile** shows the game's name in Nightjar's own look. It is
  offered where Automatic shows a picture.
- **From this device** takes one of your pictures. Nightjar keeps a copy the
  size of a cover, without the place a photo was taken at. Android TV does not
  offer it.
- **SteamGridDB** opens setup if you haven't enabled the service. With it
  enabled, opening **Choose picture** requests covers for this game.
  **Search for another game** helps when the name found the wrong one or none.

The picture shows wherever the cover does: on Home, in All games, on the game's
page, on a TV's home screen and with games added to another launcher. A shortcut
already on the home screen keeps the picture it was made with. The choice stays,
also when the PC changes its cover, until you choose **Automatic** or remove the
PC.

It counts on this device only. To give a game another cover on every device,
choose it on the PC: in Rubylight's console, on the game's page, with
**Find cover**.

## On a TV

Home and the PC list have dedicated TV layouts, chosen by Android's television mode. **Interface layout** in the settings is Android-only; Nightjar on the desktop has no TV layout.

- **Library rows.** Recently played, one row per store, Other apps (games no store owns), and On your PCs, not added (games the host found in a store but has not added). A row shows up to 20 games. Its heading gives the number of all of them and opens All games with that row's filter.
- **Cards.** A game that is not installed is dimmed and says so. Selecting a game marked Not added asks the host to add it, when this device may launch games and the host supports it; otherwise the card says **Add it on the PC**.
- **All games.** Every game of the paired PCs in a poster grid, filtered by All, Installed, Not installed, each store in the library, Other apps or Not added. Focus stays on the same card when the library refreshes.
- **PCs.** One card per PC, with its state or the game it runs, and that game's cover when there is one. **OK** on a PC that runs a game opens its menu, which starts with **Resume**. Hints for the remote's buttons are below the cards, and **Add PC** is at the top right.
- **Settings.** The sections form a rail on the left. Right moves into a section, Left returns to the rail, and Back returns to the rail before leaving Settings.

<p align="center">
  <img src="assets/shots/tv-home-stores.webp" width="800" alt="Home on a TV with the Epic Games shelf, the highlighted game’s art behind it and its Play button (demo data)">
</p>

## On Windows and Linux

- **Library rows.** Below the running game, favourites and recent titles, Home shows one row per store in the library (Steam, Epic Games, GOG, EA app, Ubisoft Connect, Battle.net, Xbox), the largest first, then **Other apps** for the apps no store owns. Installed games come first in a row. A row's heading shows how many games it holds and opens All games with that store's filter. A library without stores is one **Library** row, and a library from a single store is that store's row.
- **All games.** Opens from the heading of a row on Home. Every game of the paired PCs as covers, in the order **View** sets, under filter chips: **All**, **Installed** and **Not installed** (when some games are installed and some not), one chip per store, and **Other apps** (beside stores). Each chip shows how many games it holds. A game that is not installed is dimmed and says **Not installed**; its page says **Not installed on** the PC and offers no Play until the PC installs it (a running game still resumes). The first game has focus when the page opens, Up reaches the chips, and Back returns to Home.
- **Menus.** A game's or PC's menu opens by its card; see [PC and game menus on Windows and Linux](#pc-and-game-menus-on-windows-and-linux).
- **Home.** In a wide window the title, PC and **Play** or **Resume** sit next to the artwork. In a narrow window they move underneath it. Press **Down** from the main action to reach the next row.
- **Starting a stream.** **Play** fills the window with the game's cover, the PC and the current step until the stream takes over, and with a PC that offers the [launch curtain](#the-launch-curtain) the cover stays until the game is in front; **Cancel** stops the start. A start that fails turns into a card beside the cover with the reason, **Try again**, **Stream settings** (the stream's resolution, frame rate and bitrate; it opens Settings) and **Test the network**, which asks Moonlight's port-test server whether a firewall blocks the streaming ports and shows the answer in place. **Back** closes the card. See [troubleshooting](TROUBLESHOOTING.md#nightjar-for-windows-and-linux).

## Join co-op

A host with co-op sessions (Rubylight 3.0) can run a game as a split-screen co-op session with one stream per player. Start the game's "(Co-op)" entry from the library on one device; the other players join from theirs:

- **Android:** **Join co-op** in the PC's options lists the PC's co-op sessions with their status, free slots and your own seat. Select a free slot to join, or your seat to return to it, and the stream starts.
- **Windows and Linux:** the PC's details page lists the same sessions and joins a slot.

The device needs the **Can join co-op games** permission in the host's web UI. A refused request shows the host's reason.

## Session and graphics

Open the [Control Center](controls.md#the-control-center) during a stream. The first page shows the actions available now. **Quality** on Android and **Picture** elsewhere open bitrate controls on compatible PCs. **More → PC → Session and graphics** shows what this PC offers.

- **Session.** **Leave** stops this stream. **Leave and restore PC** also gives the PC its screen and sound back. Both keep the game open unless a rule closes it. **Quit game** asks to close the game and requires permission and confirmation. The PC's desktop has no **Quit game**.
- **Connection.** The host, codec, resolution, frame rate and bitrate, and your link: Wi-Fi generation, band and speed, Ethernet or mobile data, with the round-trip time.
- **Graphics settings.** On a supported Radeon PC, you can see driver features such as Anti-Lag and Radeon Chill.

The menu queries the host only while it is open, and the Radeon state at most once a second, never on the video, audio or input paths.

_The earlier menu below used different names for leaving a stream._

<p align="center">
  <img src="assets/shots/session-and-graphics.webp" width="720" alt="Session and graphics over a stream: Resume, Disconnect, End session and Quit game, the connection, and Radeon Anti-Lag and Radeon Chill from the PC (demo)">
</p>

### Radeon panel

Each setting shows the state the host reports:

| State | What you see |
| --- | --- |
| Configurable | A switch, slider or choice you can change |
| Read only | The value, which cannot be changed |
| Needs setup in AMD Software | The value and the one-time step needed on the PC |
| Not supported | A note that the GPU or driver does not support it |
| Temporarily unavailable | The reason; Nightjar asks again |

To change a setting, the PC must mark it configurable, this device needs **Host control**, and you must own the running session. After a change, the panel shows the value the PC reports. **Leave** keeps your changes during the time the PC gives you to reconnect. **Leave and restore PC**, **Quit game**, an expired grace period, unpairing or shutting down the host restores the original values. If the driver refuses a change, the panel shows why.

## The launch curtain

With a PC that offers it (Rubylight with **Launch curtain** on), the game's cover stays over the stream while the game starts, with the step it is at (Preparing PC, Starting game, Opening window, Focusing game), instead of showing the PC's desktop and store windows, and lifts once the game is in front. When a launcher wants you to sign in or is updating, or Windows needs administrator approval on the PC, a card says so with **Show PC screen**, which lifts the curtain so you can answer from this device, and **Cancel**. The curtain always lifts on its own: ten seconds after the picture starts without word from the PC, and in any case a minute after the launch. With other PCs the stream shows at once, as before.

<a id="quick-suspend"></a>

## Pause a game

On the PC, turn on **Settings → Games → App behavior → Pause games → Allow from devices**. This is off by default. In Nightjar’s Control Center, choose **More → Power → Pause**, or **Pause** on Android’s first page. The game stops running temporarily and the stream stays open. Choose **Resume game** to continue. To keep the game paused while you go elsewhere, choose **Leave** after pausing.

Only the device that started the game or one with **Host control** can pause it. Other players or viewers, a protected process, anti-cheat or a game still starting or stopping can prevent pausing. Nightjar shows the PC’s reason. Save progress before leaving a game paused.

On Android, **Settings → Streaming → Pause on sleep** asks the PC to pause when you put the device to sleep and resume after you unlock it. Switching apps is separate. During a regular single-screen game you can [switch apps for up to two minutes](recovery-and-quality.md) without picture-in-picture. Video still uses data. Audio, microphone, input and clipboard sync pause until you return.

## Instant Replay

Turn on **Instant replay & clips** in the Rubylight console under **Settings → Picture → Stream DVR and clips**. In Nightjar, open **More → Clips**. **Save clip** saves the last moments on the PC. **Start recording** records until you choose **Stop recording**. The page shows how many seconds are available or how long the recording has run.

After you play, look for new clips on your device or open the game page. **Share** opens the system share sheet on Android, iPhone and iPad. Android uses a temporary copy. On desktop, paste the copied file into another app. The original stays on the PC.

The Clips section appears only where the PC offers it. A stream another device started, PyroWave, audio passthrough or insufficient disk space can prevent recording.

## Navigation

### The shell bar

**Home**, **PCs** and **Settings** sit in one bar under the top app bar, with the current one highlighted. On a TV the bar and the screens stay inside the safe area.

- The first screen is Home when **Startup screen** is on **Home** and a library exists, otherwise PCs. Back from either of the other two returns to the first screen; Back there leaves the app.
- Switching does not stack screens. A game's page belongs to Home and stays underneath when you open PCs or Settings from it; Back from PCs then returns to Home, not to the game page, and **Home** in the bar closes the game page.
- Settings opened from a menu or with **Ctrl+,** closes on Back.
- Help is under **Settings → App → Help**, on **F1**, and in the pairing guide. On Windows and Linux, **Help** (the question mark) is at the end of the bar, and opens on **F1** or **?** from any page.

### PC options on Android

The three dots at the end of a PC card open its options, as do a long press, a right-click, **Menu**, **Shift+F10** and a controller's **X** or **Y**. On a game card, **X**, **Y** or **F** on a keyboard open the game's options instead of starting it. With a D-pad, press Right on a card to reach its three dots, then Center.

The options depend on the PC's state and what its host offers this device:

| Option | When it appears |
| --- | --- |
| **Open library**, **Resume**, **Quit** | Paired and online; Resume and Quit while a game runs |
| **Join co-op** | The host runs [co-op sessions](#join-co-op) |
| **Speakers only** | [Listen to the PC](#speakers-only) with the screen off |
| **Microphone only** | [Below](#microphone-only); the host lets this device start apps |
| **Shared folders**, **Files** | The host offers them; see [sharing](sharing.md) |
| **Pair**, **Pair with one-time PIN** | Not paired; one-time PIN on hosts that offer it |
| **Wake up** | Offline, with a MAC address learned while paired or added under [Other wake addresses](pairing.md#wake-a-sleeping-pc) |
| **Sleep PC**, **Restart PC**, **Shut down PC** | [Below](#the-pcs-power-and-host-updates); dimmed with the reason where the host does not allow it for this device |
| **Update the PC's streaming app** | The host has an update and lets this device install it |
| **Pair another device** | Hosts with [approval from a paired device](pairing.md#approve-from-a-paired-device); dimmed without the permission |
| **PC settings**, **Rename**, **Connection address** | Always; Connection address when the PC has more than one address or a pinned one |
| **Unpair** or **Pairing help** | Paired and online, or not paired |
| **Remove PC** | Always, last and apart |

- **Rename** sets a name on this device only, used in the library, during streams, in shortcuts and in the TV channel. An empty field restores the PC's own name. Names are limited to 40 characters.
- **Connection address** pins the PC to one address: a pinned address stays when the PC is found again on the network, and **Automatic** brings back the usual choice.
- **Unpair** asks the PC to forget this device and clears the library saved from it; the PC stays in the list as not paired.
- **Remove PC** deletes the PC, its settings, saved library, covers, hidden games and name from this device. The PC still lists this device until you unpair it.
- A failed pairing, unpair or wake explains why, and offers **Try again** where a retry can help.

The same **Rename**, **Unpair** and **Remove PC** actions are in the PC's settings page.

### The PC's power and host updates

On a host that offers them and allows them for this device, the PC's options can put the PC to sleep, restart it or shut it down, on Android and on Windows and Linux. Each asks first; before a shutdown Nightjar warns when the PC may not wake from off, and when Windows refuses it shows Windows' reason.

**Update the PC's streaming app** installs the host's update and waits until the PC is back on the new version. It says when the update waits for another device's stream to end, and shows the PC's reason when it fails. While an automatic update on the PC waits for the PC to be idle, the entry stays in the menu.

### Speakers only

Choose **Speakers only** in the PC menu to hear the PC without starting a game or sharing your microphone or controls. On Android you can turn the screen off. To stop, use **Stop** in the notification or **Stop playback** in the PC menu. On Android 13 and later, Nightjar asks once whether it may show that notification. If you say no, the sound plays all the same and **Stop playback** ends it.

The PC must allow this device to view streams and launch apps. Turn on audio streaming and choose **System audio** as the source on the PC. Its own speakers stay on.

### Microphone only

**Microphone only** sends this device's microphone to the PC with no picture, for voice chat while the game plays elsewhere. On Android it keeps running with the screen off or another app open, with a notification and its **Stop**, and a call on the phone or in another app pauses it until the last call has ended. On Windows and Linux it runs in a small window with **Mute** and **Stop** and leaves the mouse and keyboard to you. It needs a host that offers it (Rubylight 3.4 or newer) and permission to start apps on the PC.

### PC and game menus on Windows and Linux

The bar on top of every page lists **Games**, **PCs** and **Settings**, with **Second desktop** beside Games when a PC offers it. At its end are the search (**Ctrl+K**), the PC button, **Help** and the button that closes Nightjar. Back from PCs or Settings returns to Home, or to PCs when Home is off. **Start** on a controller, or **Settings** in the bar, opens Settings over a library, game or PC page, and Back returns to that page. **Games** and **PCs** leave the page; while a file transfer runs there they ask first, as leaving cancels it. Settings opens on **Quick settings** for smoothness, picture, sound and controls. **Expert** holds the video codec and decoder choices. The other sections are in the list on the left, some of them under **More settings**; a narrow window shows the list first and each section as a page of its own; see the [settings reference](settings.md#nightjar-for-windows-and-linux).

With two or more paired PCs, the PC button at the top opens a list of them; with one it opens that PC's options. **B** on Home offers to close Nightjar, with **Cancel** selected, and to shut down, restart or put to sleep the computer Nightjar runs on, whichever it supports (no Sleep on a Modern Standby PC), each after a confirmation.

PCs and games have a menu that opens by the card, never covering the window or dimming the page:

- **•••** on the card opens it under the dots. A cover shows them while the pointer is on it or it has focus.
- A **right-click** opens it at the pointer.
- **F2**, **F**, **Shift+F10** or a controller's **Y** or **X** (North or West button) open it beside the focused card.

The menu stays inside the window, flipping above or to the left where it would not fit. The item that selecting the card does is marked **Enter**. **Escape** (the controller's **B**) closes it and gives focus back to the card, and a click outside closes it too.

A PC's menu: **Resume**, **Open library** or **Pair**, **Pair with one-time PIN**, **Wake up**, **Check again**, **Customize for this PC**, **Microphone only**, **Files**, **Pair another device** and, while a game runs, **Quit game** (**End session** for the PC's desktop). **Manage PC** leads to **Rename**, **View details**, **Update the PC's streaming app**, **Unpair** and **Remove PC**; **Power** leads to **Sleep PC**, **Hibernate PC**, **Restart PC** and **Shut down PC**. Each appears under the same conditions as on Android. **Join co-op** and **Shared folders** are on the PC's details page. **Ctrl+N** on the PCs page adds a PC by address. Rename, Unpair and Remove behave as on Android; Unpair needs the PC online, and this device keeps its pairing until the PC confirms.

A game's menu on Home and All games: **Game details**, **Add to favourites** or **Remove from favourites** (**Delete** on a favourite), **Hide game** or **Show game**, **Game settings** and **Open library**. **Game settings** needs the PC's app list, so it appears once that list has loaded. A favourite whose PC is away with no saved library still has its menu. On a PC's library page: **Play** or **Resume**, and **Game settings**.

## Accessibility on Android

**Settings → App → Theme** picks **System**, **Dark** or **OLED black**. The settings under **Settings → App → Accessibility** apply to every screen of the app. They are global, and never scale or recolor the stream itself.

- **Interface scale.** 85, 100, 115, 130 or 150 percent. The app's screens scale while touch targets stay at least 48 dp; the system font size applies on top.
- **Interface layout.** **Automatic**, **TV** or **Handheld**: TV gives a handheld docked to a TV the TV layouts; Handheld gives a TV the touch layouts.
- **High contrast.** Black surfaces, outlines on cards, and a thick white focus ring on every control. Body and secondary text reach a contrast ratio of at least 7:1, focus rings at least 3:1.
- **Reduce motion.** **Follow system**, **Reduce** or **Full**. Follow system reduces motion when Android's animation scale is 0. Reduce replaces the TV focus zoom with a still ring and removes sliding transitions.

Every focusable element shows a visible ring when focused with a D-pad or controller, and the app supports TalkBack.

## Accessibility on Windows and Linux

Four settings under **Settings → App** change how Nightjar looks. They are global.

- **Language.** **System default** or one of the 15 languages Nightjar ships, the same as on Android ([translations](TRANSLATIONS.md)). System default uses the operating system's first language that Nightjar supports, otherwise English. Japanese, Korean, Chinese, Cyrillic, Polish, Turkish and Vietnamese text uses the system's own font. Brand names, error text from the host or network, the upscaler names, the performance overlay and log lines stay in English.
- **UI zoom.** Auto by default: the launcher, the Control Center and the overlay scale with the screen's resolution, so a 4K screen the system does not scale, such as a TV a docked handheld drives, is 200 % (at most 250 %), while a handheld's panel, 1080p and 1440p screens and any screen the system already scales stay at 100 %; the size changes when you dock or undock. Choose 85, 100, 115, 130, 150, 200 or 250 percent to fix it, and in full screen on a 1440p screen also 300 percent, on a 4K screen 300 or 400 percent, for a TV read from the sofa. In a smaller window such a size shows smaller, and the setting says so. **Ctrl+=** and **Ctrl+-** step from the current size; **Ctrl+0** returns to Auto. At 150 percent a 1280×720 window still shows every control.
- **High contrast.** Black surfaces, white text, outlines on every control and a thicker focus ring. Body text reaches at least 7:1 and the focus ring at least 3:1; the normal theme meets WCAG AA (4.5:1) for text.
- **Reduce motion.** **Follow system**, **Reduce** or **Full motion**. Follow system reads Windows' **Show animations in Windows** setting or macOS's **Reduce motion**; Linux has no equivalent, so there it leaves motion on.

Screen readers read the interface through UI Automation on Windows, AT-SPI on Linux and VoiceOver on macOS, iPhone and iPad. On iPhone and iPad this also serves Switch Control and Speak Screen. While a stream shows only its picture there is nothing to read; its menu is read when it opens.
