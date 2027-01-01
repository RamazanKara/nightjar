# Quick start

[Nightjar docs](index.md) › [Get started](index.md#get-started)

Start with both devices on the same local network. Connect the PC by Ethernet if possible. After a successful local stream, follow [Play away from home](remote-setup.md).

- **On the PC**, use a Moonlight-compatible host such as [Sunshine](https://github.com/LizardByte/Sunshine), [Apollo](https://github.com/ClassicOldSong/Apollo), [Vibepollo](https://github.com/Nonary/Vibepollo) or [Rubylight](https://github.com/RamazanKara/Rubylight).
- **On the device you play from**, check [Nightjar's requirements](../README.md#requirements). There are builds for Android, iPhone, iPad, Windows, Linux, macOS and [supported TVs](index.md#get-started).

## Five steps to your first stream

1. **Prepare the PC.** Start the host, open its web UI and check that the game is in its app list.
2. **Install Nightjar.** Choose the [package for your device](../README.md#install). On macOS, drag Nightjar to Applications and [allow it to open](../protocol/desktop/README.md#install). See the [Steam Deck guide](steam-deck.md) for Game Mode and Flatpak.
3. **Find the PC.** The PC appears in Nightjar by itself once its host runs and both devices are on the same router. Select it. Until one shows, the first page lists what it takes and says so when this device has no network or only mobile data. If the PC stays missing, choose **Add PC** and enter its local IP address or host name. Use the address of the PC running the host. The address `127.0.0.1` always refers to the device you are using.
4. **Pair.** In Rubylight, choose **Pair a device** on Home or in Devices. On Android, iPhone or iPad, choose **Add PC → Scan QR code** in Nightjar. On desktop, choose **Copy pairing link** on the PC, then **Paste link** in Nightjar. If you started pairing in Nightjar, a request showing your device’s name replaces the QR code. Check the name, enter Nightjar’s PIN and choose **Approve**. See [pairing and permissions](pairing.md) for other hosts.
5. **Play.** Select a game on Home or in the PC library. If the host offers **Desktop**, try it first to check the picture, sound and input. For a refused launch, check that the host allows your device to list, view and launch apps and use the controls you need.

Start with **Settings → Quick settings**. With **Bitrate** on **Auto**, Nightjar uses recent connection measurements when available. If playback stutters, Nightjar can adjust the stream and tell you what changed. See [stream health](stream-health.md) for details and [which value the stream uses](settings.md#which-value-a-stream-uses) for changes specific to a game or PC.

The first page’s **How to connect** (**Pairing help** on Android) shows the way to a first stream step by step. The **?** button opens the built-in help, which works offline. The first game says once how to open the menu and leave, for the controller, keyboard, remote or touch you are using; on iPhone and iPad, touch has a round button for it.

## Use a lower bitrate on Wi-Fi

Keep the wired bitrate in your main settings or active profile. Under **Settings → Profiles**, create a profile with just a lower **Bitrate**. Turn on **Choose by network** on Android or **Choose automatically** on desktop and assign it to **Other Wi-Fi**. If you have saved home networks, assign it to **Home Wi-Fi** too.

Nightjar picks a profile when you start a stream. Ethernet uses the active profile or main settings. Metered Wi-Fi follows the mobile rule on both clients, as does metered Ethernet on desktop. If the bitrate stays the same, check for a [display, PC or game override](settings.md#which-value-a-stream-uses).

## Your PC library

Select a PC to open its library, pair it or wake it. Use the options button or long-press for **PC settings…**. [Home](console.md#home) gathers games from paired PCs. A running game appears first in its PC's library. See [app navigation](controls.md#app-navigation) for shortcuts.

On Android or desktop, open [Second desktop](console.md#games-and-work) on a compatible PC to use approved apps on a private desktop. Pairing alone gives no access. On the PC, set up **Second desktop** and grant this device access under **Device access**. To stream the Windows desktop already in use, choose **Games → Desktop**.

## During a stream

Open the **Control Center** without leaving your game.

| Client | Touch, keyboard or remote | Controller |
| --- | --- | --- |
| Android | **Back** (or the back gesture), or **Ctrl+Alt+Shift+Tab** | **Start+Back+LB+RB**, or hold **Guide** for a second |
| Windows and Linux | **Ctrl+Alt+Shift+Tab** | **Start+Back**, or hold **Guide** for a second |
| macOS | **Control+Option+Shift+Tab** | **Start+Back**, or hold **Guide** for a second |
| [Apple TV](tvos.md) | Press **Play/Pause** on the remote. | See [Apple TV controls](tvos.md#controls). |
| [LG webOS](webos.md) | Hold **BACK** on the remote. | **Start+Back** |

The first page shows the most useful actions for this stream. On a compatible PC, **Quality** on Android and **Picture** elsewhere open bitrate controls. Choose **More** for the [full Control Center](controls.md#the-control-center).

- **Leave** stops this stream. The game stays open unless you or the host chose to quit on leaving. Select the same game to resume.
- **Pause** pauses the game and keeps the stream connected. See [Pause a game](console.md#quick-suspend) for setup or [Pause and play](console.md#a-games-page) to switch games.
- **Reconnect stream** (desktop **Reconnect**) restarts the connection to the running game.
- **Quit game** asks the host to close the game. Save progress first. The host must allow it and Nightjar asks you to confirm.

Hosts such as Apollo, Vibepollo and Rubylight also accept clipboard text and commands configured on the host, both from the Control Center. A PC whose host supports sharing adds clipboard sync, images, files, shared folders and USB devices; see [sharing](sharing.md).

## Next

- Choose [presets and per-PC profiles](settings.md).
- Set up your [controls](controls.md).
- If pairing or the stream fails, start with [troubleshooting](TROUBLESHOOTING.md).
