# Clipboard, files, folders and USB devices

[Nightjar docs](index.md) › [Everyday use](index.md#everyday-use) · [All defaults](settings.md) · [Host feature support](PARITY-MATRIX.md)

A PC whose host supports sharing ([Rubylight](https://github.com/RamazanKara/Rubylight) 3.0) can exchange more than the stream with this device: its clipboard, a file-transfer folder, the folders it shares, and USB devices plugged into this device. Each feature needs the host to offer it and to allow it for this device on the **Devices** page of its web UI. When a permission or setting is missing, Nightjar names what to change on the PC. Hosts without these features keep the classic clipboard transfer in the Control Center where they offer it.

Everything on this page applies to Android and to Nightjar for Windows and Linux; differences are noted.

## Clipboard

### Clipboard sync

**Settings → Touch & keyboard → Clipboard sync** (**Mouse & keyboard** on Windows, Linux and macOS; off by default) shares copied text both ways while you stream, without opening the Control Center: text copied on this device goes on the PC's clipboard, and text copied on the PC comes here.

- The PC must offer clipboard sync and let this device read and write its clipboard. If it doesn't, the stream says so once.
- Android lets an app read the clipboard only while it is in front, so a copy made in another app goes to the PC once you are back in the stream.
- It carries text. A copy too large for the sync, or an image copied on the PC, names the Control Center entry that carries it.

<a id="text-and-images-from-the-stream-menu"></a>

### Text and images from the Control Center

The Control Center's **PC** section moves the clipboard by hand, when the PC allows it: text with the **Send clipboard** and **Get clipboard** cards, images with the rows under them.

| Entry | What it does |
| --- | --- |
| Send clipboard | Puts the text on this device's clipboard on the PC's. |
| Get clipboard | Copies the PC's text here. |
| Send clipboard image to PC | Sends a copied image to the PC (desktop: **Send image to PC**). |
| Copy PC clipboard image | Copies the image on the PC's clipboard here (desktop: **Copy PC image here**). |

Images travel as PNG and use the same clipboard permissions as text. An image too large for this device or for the PC says which side refused it, and an image that can't be read is refused with a message rather than sent.

## Files

**Files** sends files to the PC and downloads files from its file-transfer folder.

- **Android:** open it from a PC's options (long-press the PC, or its three dots), from Home, or from the Control Center's PC page. From the Control Center it opens its own screen; the game keeps running on the PC. You can also share files to **Send to PC** from another app.
- **Windows and Linux:** **Files** is on the PC's options. Downloads land in your Downloads folder.

On Windows, Linux and Mac you can also drag files from your computer onto the stream's window, full screen or not, and let go: Nightjar sends them to the PC and says where they are. If the game holds the mouse, free it first with **Ctrl+Alt+Shift+Z** (**Control+Option+Shift+Z** on a Mac). Folders are not sent. What is still on its way when the stream ends goes on while Nightjar stays open; closing Nightjar stops it, and the PC keeps no half file. Windows lets no Explorer window drop files onto a Nightjar that runs as administrator.

The page shows the PC's folder with its free space and a list of transfers. Each transfer shows its progress and can be cancelled or retried; cancelling ends it at once, even when the PC has stopped answering. **Clear finished** removes completed transfers from the list.

<p align="center">
  <img src="assets/shots/desktop-files.webp" width="800" alt="Files on a computer: Send files, and under On the PC three files to download, with the PC's folder and its free space">
</p>
 A refusal says what to change: **Upload files** or **Download files** for this device on the web UI's Devices page, or a file larger than the PC allows.

A download never overwrites a file: an existing name, or another download's unfinished `.part` file, stops it with an error. A download that exceeds the size the PC listed also stops, and an unfinished file that cannot be deleted is named. On Android, transfers continue through changes of theme, font size or language.

### Move saved touch presets between Android devices

Open **Settings → App → More settings → Backup and sync** on Android. Use an online paired PC with file transfer enabled. The sending device needs **Upload files** and the receiving device needs **Download files**.

1. Choose **Send touch presets to PC**, set a password and select the PC. Keep the password separately. Note the saved filename. If `nightjar-touch.njpresets` already exists, the PC adds a number.
2. On the receiving device, choose **Import touch presets from PC** and select the same PC. Choose the `.njpresets` file from its file-transfer folder and confirm **Download**.
3. Enter the password and review the names. Choose **Add** to import copies. Matching names get a number. Cancel to leave everything unchanged.

The transfer goes on while the screen is off or another app is in front. If you close the backup screen, or Android recreates it for a new theme, font size or language, start the action again. If Files is busy, finish those transfers first. The encrypted file can be up to 8 MiB.

To use the Android document picker instead, choose **Export saved touch presets** and save the encrypted file. Move it with **Files** or another storage provider, then select it under **Import touch presets**. Both routes use the same password and preview.

Only saved presets travel, including their names, button labels and saved orientations. The active layout, game and controller assignments, history, deleted presets, pairing keys and other settings stay on each device. If a button switches to a deleted preset, restore that preset or edit the button before exporting. Use **Restore from backup file** only for full backups.

Folder sync does not import these files.

## Shared folders

A PC can share folders with a device. **Shared folders** opens them:

- **Android:** in a PC's options. Browse the folders, download files to Downloads and upload files where the PC grants writing.
- **Windows and Linux:** on the PC's details page. Downloads go into a folder you choose, and with a write grant you can upload a file. Each transfer shows its progress and each refusal its reason.

A PC that shares no folders, or a host without shared folders, says so and points to the web UI (on a Rubylight PC, **Settings → Network → Shared folders** in its console). A folder Windows does not let the host read says so and points to that folder's permissions on the PC.

## USB devices

Use a wheel, a flight stick, a drive or another USB device plugged into this device on the PC, until you give it back or unplug it or the stream ends.

- **Plug in and answer once.** Plug a wheel, pedals, a flight stick, a throttle or a drawing tablet into this device, and Nightjar asks **Use it on** your PC**?** in the launcher and during a stream. **Use on PC** brings it along by itself from then on, whenever you play. **Keep here** leaves it here. Either way, Nightjar remembers the answer for that model and does not ask again. The buttons take presses half a second after the question appears, so a press meant for the game decides nothing. During a stream the question goes away after 15 seconds and nothing is decided. A drawing tablet whose pen already works in the stream is not asked about. **Settings → Controller → Ask about USB devices** turns the question off.
- **One list.** **USB devices** in the PC's menu and on the Control Center's **Controller** page shows what is plugged in here, each with where it stands and one button: **Use on PC**, **Give back** or **Keep here**. A security key, a drive, a webcam and sound devices are never asked about: choose them here. They go for one stream. **…** beside a device has the rest: **Bring it along by itself**, and lending a keyboard, a mouse or a wireless receiver, which stops working here while the PC has it. Hubs and network adapters that may carry the stream are not listed.
- **There when the game starts.** What comes along is on the PC before the game starts, so a game that looks for a wheel only once finds it, also when you start it from a shortcut or from Steam. The start waits at most 5 seconds for it. If a device is not there by then, the game starts and Nightjar says so. While Android, Windows or Linux asks you something about the device first, the start waits for your answer, for up to a minute. Without such a device, a game starts as fast as ever. If the start fails, the device comes back here. This needs Rubylight 8.3.1 on the PC; an older one gets the device once the stream runs.
- **Set up the PC once.** A Rubylight PC takes no USB devices until somebody presses **Set up**: in the question, in the PC's list of **USB devices**, or in the PC's web UI under **Devices**. In Nightjar, this device needs **Keyboard** and **Mouse** on the PC. It only runs while nobody streams from the PC. If the PC waits for something else, such as one restart, the list says so.
- **Windows:** a device that uses another driver than WinUSB, which is nearly every one, goes through [usbipd-win](https://github.com/dorssel/usbipd-win), a free program you install once; Windows keeps its own driver for the device. Windows asks for administrator rights to lend it, and again to stop. After you share a device in usbipd-win yourself (`usbipd bind`), nothing asks any more and the share stays. Nightjar only ever ends shares it made itself; after a crash the launcher asks once whether to give leftover shares back, and **USB devices** in the Control Center offers it after that. Installing WinUSB for the device (for example with Zadig) works too, but Windows itself can't use it then.
- **macOS:** a device that macOS keeps for one of its own drivers, such as a flight stick or a controller, asks for an administrator password once for each model, best while nobody plays. Approval installs Nightjar's USB helper, a small program that runs as root. **Any app running under your account can then use the helper to access any device with the same vendor and product IDs without another prompt.** macOS gets the device back when you give it back or unplug it. While macOS asks, Nightjar says what it wants the device for, which the prompt of macOS 27 does not. **Remove the USB helper**, below the list in the Control Center, removes the helper and forgets the devices you allowed (macOS asks for the password for that too).
- **Linux:** a device your user has no permission to open goes through Linux's own USB/IP tools, and Linux asks for your password each time. Your distribution's `usbip` package brings these tools; a udev rule that gives your user access to the device needs neither (see [Steam Deck](steam-deck.md#what-the-flatpak-cant-do)). Webcams and sound devices use the same tools where they are installed.
- **Android** asks for permission to use the device. Once you handed a device to a PC, its question offers **Always allow**; with it ticked, Android keeps the answer after Nightjar restarts and stops asking for that device. Android then also offers Nightjar for other USB devices you plug in; turning **Automatic USB forwarding** off ends that. On Android TV, Android asks each time. After a no, a device that comes along by itself stays here and its row says so; Nightjar asks again when you press **Use on PC**.
- **A cancelled password** leaves that device alone for the rest of the stream. Choose **Use on PC** in the list to be asked again. Over a running stream, no password question comes up by itself; only macOS asks once for a new model.
- **When the PC is locked,** a device waits until somebody signs in there, then goes to the PC by itself. Until then a keyboard, a mouse or a controller keeps working in the stream, so you can sign in with it.
- **Keep devices here for one game.** Open **Stream settings for this game → Controller** and turn off **Automatic USB forwarding**. Nothing comes along by itself and nothing asks in that game, even if you unplug a device and plug it back in. You can still choose **Use on PC** in the list. Your answers stay for other games. **Settings → Controller → Automatic USB forwarding** does the same for every game; the question in the launcher is then about the next stream alone.
- **On a foldable,** the question and the list stay clear of the crease. Half open, the question stands on the lower half. Over a stream, only the touch controls under it step aside until it is gone.

On a Rubylight PC, your own paired devices with **Keyboard** and **Mouse** may use USB devices once the PC is set up, unless its owner says no for a device; guests, devices that came by an invite and browsers need the owner's yes. A PC that never takes USB devices shows nothing. The PC's side is in Rubylight's [USB devices](https://github.com/RamazanKara/Rubylight/blob/main/docs/usb-forwarding.md) guide. On Android, lending a controller that Nightjar's built-in USB driver is using releases it automatically for the stream, and on Windows, macOS and Linux a controller that is on the PC stops being one of the stream's gamepads until it is back. A device that can't go to the PC names the reason: no permission, USB devices off on the PC, a network adapter, too many tries, the PC's limit of attached devices, its USB driver, a timeout or a device that stopped answering.

## Privacy

Clipboard text, images, files and USB traffic go only between this device and the PC you stream from, over the paired connection. See [privacy](PRIVACY.md).
