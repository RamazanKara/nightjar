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

Hand a wheel, a joystick, a drive or another USB device plugged into this device to the PC, until you detach or unplug it or the stream ends. Nightjar needs no setting for it.

- **Set up the PC once.** A Rubylight PC takes no USB devices until somebody presses **Set up**: in Nightjar in the PC's menu under **Manage PC → Set up USB devices**, or in the PC's web UI under **Devices**. In Nightjar, this device needs **Keyboard** and **Mouse** on the PC. It only runs while nobody streams from the PC. If the PC waits for something else, such as one restart, the menu says so.
- **During a stream,** the Control Center's Controller page shows **USB devices** when the PC takes them. If a step is missing, it says which one.
- **Windows, macOS and Linux.** Isochronous endpoints (such as webcams, USB audio devices and composite controllers/adapters with an audio interface) are supported across all three platforms: on Windows through Windows's built-in WinUSB driver (no extra driver install beyond WinUSB), on macOS through `libusb`, and on Linux through your distribution's `usbip` tools with an automatic `libusb` fallback when `usbip-host` is unavailable (see [Steam Deck](steam-deck.md#what-the-flatpak-cant-do)). On Windows, the list names the driver of any device that uses another driver instead of offering it: with [usbipd-win](https://github.com/dorssel/usbipd-win) installed, **Forward with usbipd-win** forwards it while Windows keeps its own driver (Windows asks for administrator rights to share it, and again to stop; Nightjar only ever unshares what it shared itself; after a crash the launcher asks once whether to give leftover shares back, and **USB devices** offers it after that); otherwise install WinUSB for that device (for example with Zadig). On Linux, a device you have no permission to open goes through Linux's own USB/IP tools after a password prompt, instead of needing a udev rule first. On macOS, a device that macOS keeps for one of its own drivers, such as a joystick or a gamepad, asks for an administrator password the first time you attach it: approval installs Nightjar's USB helper, a small program that runs as root. **Any app running under your account can then use the helper to access any device with the same vendor and product IDs without another prompt.** macOS gets the device back when you detach it. While macOS asks, the stream says what Nightjar wants the device for, which the prompt of macOS 27 does not. **Remove the USB helper**, below the list of devices, removes the helper and forgets the devices you allowed (macOS asks for the password for that too). Unplugging such a device ends its attachment.
- **Automatic:** tick **Automatic** for a device in **USB devices** (Android) or in the stream controls' USB list (Windows, macOS and Linux), and Nightjar attaches it by itself: as soon as the PC is known to take USB devices, and whenever it is plugged in during a stream, recognised by its vendor and product on any port. On Windows, a device that uses another driver also offers **Automatic** once it is already shared in `usbipd-win` (`usbipd bind`), attaching and detaching without an administrator prompt while keeping that share intact. On macOS, a device that needs the administrator password needs it once: for a device Nightjar's USB helper was not allowed yet, the prompt comes up by itself and says that Automatic is why, and from then on the device attaches without one. Cancel the prompt, or have the attach fail after it, and Nightjar leaves that device alone until you press Attach or tick Automatic again; a device you detach stays detached until you plug it in again. Untick it to attach that device by hand again.
- **When the PC is locked,** a device waits until somebody signs in there, then attaches by itself. Until then a keyboard, a mouse or a controller keeps working in the stream, so you can sign in with it.
- **Network adapters** stay here, unless the PC's settings allow them.
- **Keep devices here for one game.** Open **Stream settings for this game → Controller** and turn off **Automatic USB forwarding**. Devices stay on this client even if you unplug them and plug them back in. You can still attach them by hand. This leaves your Automatic list intact for other games. **Settings → Controller → Automatic USB forwarding** does the same for every game.
- **Always allow (Android):** once you handed a device to a PC, Android's USB permission request offers **Always allow**; with it ticked, Android keeps the answer after Nightjar restarts and stops asking for that device. Android then also offers Nightjar for other USB devices you plug in; turning **Automatic USB forwarding** off ends that.

On a Rubylight PC, your own paired devices with **Keyboard** and **Mouse** may use USB devices once the PC is set up, unless its owner says no for a device; guests, devices that came by an invite and browsers need the owner's yes. A PC that never takes USB devices shows nothing. The PC's side is in Rubylight's [USB devices](https://github.com/RamazanKara/Rubylight/blob/main/docs/usb-forwarding.md) guide. Hubs are not listed; on Android, forwarding a controller that Nightjar's built-in USB driver is using releases it automatically for the stream, and on Windows, macOS and Linux a forwarded controller stops being one of the stream's gamepads until it is detached. A device that can't be attached names the reason: no permission, USB devices off on the PC, a network adapter, too many tries, the PC's limit of attached devices, its USB driver, a timeout or a device that stopped answering.

## Privacy

Clipboard text, images, files and USB traffic go only between this device and the PC you stream from, over the paired connection. See [privacy](PRIVACY.md).
