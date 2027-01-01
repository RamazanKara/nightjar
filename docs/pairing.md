# Pairing and host permissions

[Nightjar docs](index.md) › [Get started](index.md#get-started)

Pair Nightjar once on each device. In Rubylight, start with the [QR code or pairing link](#pair-with-a-qr-code) on your PC. You can also use a [four-digit PIN](#pin-flow) with any compatible host. If you're setting up a TV across the room, [approve it from a paired device](#approve-from-a-paired-device). Pairing exchanges certificates so both devices recognize each other the next time they connect.

| Method | Host support | Who enters what |
| --- | --- | --- |
| [PIN](#pin-flow) | Every Moonlight-compatible host | Nightjar shows a PIN; you enter it on the host |
| [One-time PIN](#host-generated-one-time-pin) | Hosts with one-time PINs, such as Apollo, Vibepollo and Rubylight | The host shows a PIN and passphrase; you enter them in Nightjar |
| [QR code or pairing link](#pair-with-a-qr-code) | Hosts with QR pairing (Rubylight 3.0) | You scan the host's code, or open or paste its link |
| [From a paired device](#approve-from-a-paired-device) | Rubylight with `pairing.approve` | The new device shows a PIN; you enter it on a paired device with Approve new devices |
| [From Moonlight](#from-moonlight) | Every host paired with Moonlight on the same Windows, macOS or Linux computer | Nothing: one click takes the pairing over |

## Find the PC

Keep the host running and the PC awake on the same network. Select the PC Nightjar discovered, or choose **Add PC** and enter a host name, IPv4 address or IPv6 address. A custom port can be given as `hostname:port` or `[IPv6-address]:port`; it is the streaming service's HTTP port, not the port of the host's web UI.

Nightjar keeps a PC's pairing when the PC comes back at a new address after a reboot, an update or a wake, and when another program or device answers at the PC's old address: the PC shows as unavailable with the reason instead of asking to pair again.

If you run two streaming hosts on one PC, start both before adding them. Give each its own HTTP and HTTPS ports. In **Add PC**, enter the PC's address with each host's HTTP port in turn. Nightjar can list both services even when they report the same PC ID. Pair each entry separately. If two ports lead to the same HTTPS service, Nightjar treats them as routes to one host.

If you move a host, keep its existing pairing and let Nightjar find it again. When two hosts share an ID and a certificate, changing both the address and port at once can make them impossible to tell apart. Try their previous ports first. Older Nightjar builds cannot distinguish these entries in a shared PC list.

Discovery does not cross guest networks, VLANs or VPNs. Add the PC by its address there; manual entry works over any route that reaches the PC through its firewall.

## PIN flow

1. In Nightjar, select your PC and choose **Pair**. Leave the four digits on screen.
2. On the PC, click the message about the new device. Rubylight and most other hosts show one. Without a message, open the host yourself. In Rubylight, a request such as **Bedroom TV wants to connect** replaces the QR code. If you see a banner, choose **Review in Devices**. You can also open **Devices → Pair a device → Use PIN**. Other hosts have a **PIN** page in their web UI.
3. Check that the request is from your device. Enter the PIN you see in Nightjar and choose **Approve** (**Pair device** on older hosts). If several devices are waiting, select the right request first.
4. Wait for Nightjar to confirm the pairing, then open the PC's library. If a game is already running, use **Resume** to return to it.

**Still waiting for confirmation?** Leave Nightjar open and use **Check again** on the PC. If Nightjar reports a rejected or expired PIN, cancel the pending attempt and start again on that device. Use only the new digits. If the PC refuses pairing during a stream, wait until that stream ends.

Rubylight lists approved devices in **Devices**. Review the permissions there if a game or action is missing. **Second desktop** needs a separate grant even for the first paired device. [Set up Second desktop](console.md#games-and-work) and choose **Second desktop → Device access → Edit access** on the PC. Pairing and enabling access never start a second desktop session on their own.

## From Moonlight

If Moonlight is on the same Windows, macOS or Linux computer, Nightjar can use its PCs without pairing again. The first start offers it when it finds Moonlight, and later it is under **Add PC → From Moonlight**. Nightjar reads Moonlight's settings only after you choose **Use its PCs**, and never changes them.

- **One device, one set of permissions.** Nightjar takes over Moonlight's pairing key, so each PC sees both apps as the same device. Unpairing one unpairs both.
- **If a PC is already paired in Nightjar**, Nightjar keeps its own key. Moonlight's other PCs are added with their addresses and wake addresses, and you pair each of them once. The same happens when Moonlight's key is damaged or not an RSA key.
- **In the Flatpak** Nightjar can't see Moonlight's folder, so the first start doesn't offer it. Go to **Add PC → From Moonlight** and choose the file `Moonlight.conf` yourself. Flathub's Moonlight keeps it in `~/.var/app/com.moonlight_stream.Moonlight/config/Moonlight Game Streaming Project`, other packages in `~/.config/Moonlight Game Streaming Project`. File dialogs hide folders that start with a dot until you show hidden files.
- **A portable Moonlight** keeps its PCs in `Moonlight Game Streaming Project/Moonlight.ini` beside `portable.dat`. Use **Choose file…**.

Nightjar keeps its earlier key as `identity.json.before-moonlight` in its [settings folder](../protocol/desktop/README.md). Phones, tablets and TVs don't let one app read another's data, so this works on computers only.

## Approve from a paired device

A TV or console can pair without a walk to the PC. Select the PC on the new device so it shows its PIN, then on a device that is already paired:

1. Home shows **"Living room TV" wants to pair**, or open the PC's options and choose **Pair another device**. The list says what to do on the new device when nothing waits.
2. Select the request, compare the address with the new device, and enter its PIN. A controller works: every digit is a button, and the digit keys of a keyboard work too.
3. Choose **Approve**, or **Deny** to end the request. Backing out leaves it waiting.

The new device gets what a PIN entered on the PC gives by default, Play, and never more than the approving device holds. Host control, Approve new devices and shared folders are not passed on. Three wrong PINs end the requests from that device for five minutes; the PC's own Devices page can still pair it. The PC shows a toast for every approval, and logs and sends a webhook naming both devices.

This needs **Approve new devices** on the approving device, or Host control. If Nightjar is the first device paired on a host, it gets this permission. If a browser or another device paired first, grant it separately in the host's web UI under **Devices** → device → **Custom permissions**. Existing devices keep their permissions. It allows approving and nothing else. Without it, Home shows no requests, and **Pair another device** in the PC's options is dimmed and names the permission and the Devices page.

## Host-generated one-time PIN

1. Open **Devices → Other ways to pair** in Rubylight, or the one-time PIN settings in your host.
2. Choose a passphrase of at least four characters and select **Create PIN**.
3. In Nightjar, open the PC's options (long-press the PC on Android) and choose **Pair with one-time PIN**. Enter the four digits and the same passphrase.

The PIN expires in three minutes. Create a fresh PIN if you change the passphrase, device name or permissions. A previously issued PIN may still work until it expires.

## Pair with a QR code

In Rubylight, choose **Pair a device** on Home or in **Devices**. The QR code and pairing link work once and expire after three minutes. A pending request replaces the code. Review the device name before approving it, or decline an unexpected request. Choose **Show a new code** if the old one expired.

- **Android:** choose **Add PC**, then **Scan QR code**, and point the camera at the code; the viewfinder's corners light up when they read a pairing code. Nightjar asks for camera access only at this point; without it, enter the address instead. Devices without a camera do not show the button.
- **iPhone and iPad:** choose **Add PC**, then **Scan QR code**, and point the camera at the code. The first time, iOS asks for camera access.
- **Windows, Mac and Linux:** choose **Copy pairing link** under the code on the PC, then **Paste link** in Nightjar's **Add PC** dialog, or paste the link into its address field.
- **Any device with Nightjar:** open the console in that device's browser and choose **Open in Nightjar** under the code, or scan the code with another QR reader and open the link. See [Open a pairing link](#open-a-pairing-link).

Scanned in Nightjar or pasted there, Nightjar adds the PC at the code's address and pairs immediately. It refuses to pair if the PC presents a certificate other than the one named in the code, so a code only pairs with the PC that showed it. A code is consumed by a failed attempt as well as a successful one; scanning a used or expired code again reports that and asks for a new code.

### Open a pairing link

Android, and the Windows installer and the Linux packages (including the Flatpak), make Nightjar the handler of `rubylight:` links. The portable Windows zip and a Linux archive or AppImage that was not integrated into the desktop do not register it; paste the link there.

Any web page can open a link, so a link opened from outside Nightjar never pairs on its own. Nightjar first asks, naming the PC and its address, with **Pair** and **Cancel**; focus starts on **Cancel**, and a controller reaches both. **Pair** stays off for a second after the question appears or changes, so a click meant for something else cannot land on it. Nothing is added or paired before **Pair**, and the certificate check above still applies. A name in a link is the link's claim, so check the address. A link that is not valid, including one of another version or a very long one, is refused like a pasted one. A `rubylight://play` link is about a game, not about pairing: see [links to a game](FRONTENDS.md#links-to-a-game).

A link cannot replace a saved pairing with a different certificate. A PC's own link can still find it at a new address. A separate service running alongside it on the same PC gets its own entry and pairing.

On Android, the question opens in its own window, and it leaves no entry in Recents. A link that arrives during a stream or a pairing waits for it to end, and only the newest link waits.

On Windows and Linux, a link goes to the window that is already open, and that window comes to the front. It waits for a running stream or an open dialog to end, and only the newest link waits. With no window open, the link opens one. Nightjar otherwise starts as usual, and more than one window can be open; the first one takes the links.

### Pairing link

The QR code contains a single link; **Copy pairing link** copies the same text and **Open in Nightjar** opens it:

```
rubylight://pair?v=1&host=<address>&port=<http port>&otp=<one-time PIN>&pass=<passphrase>&id=<host uniqueid>&fp=<certificate SHA-256>&name=<host name>
```

- `v` is `1`; other versions are refused.
- `host`, `port`, `otp` and `fp` are required. `host` is a host name or IP address of up to 255 ASCII characters: letters, digits, `.`, `-` and `_`, or an IPv6 address, in brackets or not, whose zone alone may follow a `%`. `port` is the host's HTTP port, 1 to 65535. `fp` is the SHA-256 of the host certificate's DER encoding, as 64 hexadecimal digits.
- `pass`, `id` and `name` are optional. Unknown keys are ignored; a repeated key invalidates the link.
- Values are percent-encoded UTF-8. A link longer than 4096 bytes is refused.

The PIN and passphrase pair exactly like a host-generated one-time PIN. Treat the link as a secret until it expires: anyone on your network who uses it within those three minutes can pair.

## Per-device permissions

Apollo, Vibepollo, Rubylight and other hosts with per-device permissions set them in the host's web UI, separately for each paired installation. Nightjar shows the permissions the host reports and checks them before protected actions; the host remains the authority for every permission. Hosts that do not report permissions behave as usual.

| Permission | What it allows |
| --- | --- |
| List applications | Read the host's permitted library entries. |
| View streams | View an existing host stream. |
| Launch and quit applications | Start or end host apps, subject to host policy and confirmations. |
| Controller input | Send gamepad input. |
| Touch input | Send native multi-touch input. |
| Pen input | Send native pen input. |
| Mouse input | Send a physical or emulated mouse, including the trackpad and direct touch modes. |
| Keyboard input | Send hardware or on-screen keyboard input. |
| Send clipboard | Send explicitly selected text from this device to the PC. |
| Read clipboard | Request text from the PC. |
| Server commands | Run a command configured by the host's administrator. |

A Rubylight 3.0 host adds permissions for its extensions: **Host control** (closing games and changing Radeon settings, see [the session menu](console.md#session-and-graphics)), **Approve new devices** (see [above](#approve-from-a-paired-device)), **Upload files** and **Download files**, shared folders, **USB devices** (your own devices have it with **Keyboard** and **Mouse** unless you say no), and **Can join co-op games** (see [sharing](sharing.md) and [Join co-op](console.md#join-co-op)). When an action needs a permission the device lacks, Nightjar names it and points to the Devices page of the host's web UI.

For normal play, grant list, view, launch and the input permissions you use. A device with view permission only can watch without controlling.

Hosts that list these roles also offer two restricted ones: **Remote Monitor** watches only, and **Input-only** sends controls without starting the video and audio decoders. Rubylight and Vibepollo list both; Apollo lists a Remote Input entry when its input-only mode is on. On other hosts, [Input-only on any PC](controls.md#input-only-on-any-pc) provides the same through a small stream and needs view and input permissions.

During a stream, **Permissions and frame limits** on the Control Center's PC page shows the host's status and this device's permissions. The host's per-app restrictions can limit an action further.

## Identity, updates and removal

Updates of the same installation keep its pairing. Android backups and device transfers exclude the client certificate, private key and installation identity, so a restored installation pairs again.

To move from one computer to another, **Settings → App → Save a backup** can take the pairings along. Only do that for a computer that replaces this one: the PCs can't tell the two apart. The file is encrypted (AES-256-GCM) with a key made from your password, and Nightjar keeps neither. A lost password can't be recovered; save a new backup. If somebody else may have the file and its password, remove this device in the host's web UI on every PC and pair it again. After a restore the replaced pairing stays beside the new one as `identity.json.before-restore`; delete it when all is well, since it holds a private key. A backup cannot turn on **Allow requests** or restore an assistant’s access.

**Remove PC** clears the PC's saved entry, per-PC settings, cached library and artwork, and hidden-app choices. Other PCs and this installation's identity are unaffected. To revoke the device's access, remove it in the host's web UI. Clearing app storage or uninstalling removes the installation's identity. Launcher entries exported to a folder are separate files and remain after a PC is removed.

## Wake a sleeping PC

Pair once while the PC is awake, so Nightjar learns the MAC address of its network adapter. Enable Wake-on-LAN in the PC's firmware and adapter settings. Then select the offline PC, or choose **Wake up** from its menu.

If the PC has another network adapter that wakes it while the one used for streaming cannot, add that adapter's MAC address under **Other wake addresses**: in the PC's settings under **Connection** on Android, in the PC's details on desktop. Nightjar then wakes the PC through every address it knows.

Whether a PC wakes from sleep, from shutdown or from another subnet depends on the PC and the network. A sent wake packet does not confirm that the PC woke; the PC is ready when Nightjar shows it online.
