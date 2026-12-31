# Nightjar privacy

[Nightjar docs](index.md) › [Reference](index.md#reference)

This policy covers Nightjar for Android, Android TV and Fire TV, and
Nightjar for Windows, Linux, macOS, iPhone, iPad, Apple TV and LG TVs. The
sections up to [Backups and deletion](#backups-and-deletion) describe the
Android app; [Nightjar for Windows and Linux](#nightjar-for-windows-and-linux)
covers the desktop client. On iPhone, iPad, Apple TV and LG TVs the app works
as on a computer; what is different there is on the
[website's privacy page](https://rubylight.de/privacy/#nightjar).

Nightjar streams your PC's desktop, apps, video and audio to your
device. Your controls and any clipboard text you choose to send go to your PC.
Nightjar does not operate a streaming relay, advertising service, analytics
service or automatic crash-report upload service, and has no user accounts.

## What stays on your device

Nightjar stores saved and paired hosts, including their names, addresses,
identifiers and host certificates. It also stores the client certificate and
private key used for pairing, a locally generated client identifier, app and
per-PC settings, controller mappings, and cached app lists and artwork.

If you list a home Wi-Fi for named profiles, Nightjar stores that Wi-Fi name
on this device to tell your home Wi-Fi from other Wi-Fi.
Android shows the name of the Wi-Fi you are on only to apps with location
access, so Nightjar asks for location access when you add the Wi-Fi you are
on, after explaining why. Nightjar reads no location with it. It reads the
Wi-Fi name on the Profiles screen and, if you use automatic profiles and have
listed a home Wi-Fi, when choosing the profile for a connection check or a
stream. It never sends, logs or includes Wi-Fi names in reports. Without the
access, every Wi-Fi counts as other Wi-Fi. Turn it off in Android's app
settings at any time, and remove listed names under **Settings → Profiles**.

**Stream tips** (on by default) keep one short record for each longer stream:
its length, codec, resolution, frame rate and bitrate, how quickly and evenly
pictures came, and whether pictures were lost or the device got hot. The
network, screen and decoder are stored as short marks instead of names or
addresses. Stream measurements identify the PC by a short mark on desktop
and webOS, and by its identifier on Android. To offer **Undo**, Nightjar
keeps the PC identifier alongside the setting a tip changed. The records
stay on this device for at most 90 days and are never sent, backed up, synced or
put into reports. Turning **Stream tips** off stops recording and deletes the
history. If Nightjar is still testing an automatic change, it restores the
previous setting first. If it cannot save that setting, it keeps the local
file and tries again the next time it starts.

To pick a starting bitrate, Nightjar can keep the latest successful connection
test alongside those records. It saves the measured speed, time and the PC and
network identifiers described above. Auto uses the test for up to one hour.
It can also use recent measurements from large video frames for up to a day.
Those measurements contain no pictures. Turning **Stream tips** off clears
this history too.

A short, redacted event log is kept in memory. A redacted record of the latest
crash or abnormal exit is saved locally. Android also saves one line about each
of the last eight streams for a problem report: its start and length, picture
format, decoder, connection type and counters, without names or addresses.
Frame-timing measurements are saved in a local CSV file that you can export.
Preparing a problem report creates a temporary local file. These records can
include the app version, Android version, device model, decoder settings, timing
measurements and crash details.

During a stream, Nightjar reads this device's Wi-Fi band, channel, signal
strength, link speed and Wi-Fi standard for the Debug overlay and the stream
health report. It does not read the network name or access point address. The
reading stays in memory and is sent nowhere; **Copy** in the stream health
report includes it in the text you copy.

## Network connections

Stream content, input and clipboard transfers are between your device and the
PC you connect to. When you turn on **Microphone forwarding**, Nightjar asks
for microphone access and, during a stream, sends your microphone, encrypted, to
that PC only. It is not recorded or stored on your device, and it stops when you
mute it in the Control Center or the stream ends. Pairing exchanges identity
information with that PC. Host discovery also uses your local network.

**Checking the starting rate.** While you choose a game, a paired PC can
send about a quarter second of test packets at the rate Auto would request.
They contain no game pictures, audio or input. This check runs only in the
foreground on an unmetered local network, never on mobile data. At 40 Mbps
the test packets use about 1.15 MB. If you interrupt a check, Nightjar can
try again up to twice, at least five seconds apart. After a minute, browsing again on the
same page can trigger one more check. Starting a game cancels the page check.
A compatible PC can also offer a check when you start a new stream. On
uncapped mobile data this can use up to 32 Mbps for that quarter second.
The device uses a local connection identifier to
match a result to the same PC and network. It does not send that identifier
to the PC or save the result in your settings. The PC receives the result.
Both Nightjar and the PC log the rate they tested. The PC also logs the
measured rate if the connection could not carry the full amount.

**Guests.** On a PC that offers guests, the device playing reads every few
seconds during a stream which devices joined its game or want to; their device
names come from the PC and stay in memory for the stream. A device that joins
as a guest sees and hears everything the stream shows.

**Scan QR code** in Add PC asks for camera access only when you tap it. The
camera reads the pairing code on your PC's screen; no picture is saved or
sent. Without the access, type the PC's address instead.

**Clipboard sync** (off by default) reads this device's clipboard while the
stream is in front and sends copied text to the PC you stream from, and puts
the PC's copied text on this device's clipboard. Clipboard images, **Files**,
**Shared folders** and **USB devices** move only what you pick, and only
between this device and that PC, over the paired connection. Downloaded files
are saved where you choose or in Downloads; Nightjar keeps no copy of them.
See [sharing](sharing.md).

**Check for updates automatically** (not in the Google Play build) asks
GitHub's public API for Nightjar's latest release when the app opens, at most
twice a day (with **Beta releases** on, for its newest releases, and for the
latest one too if none of those has a file for this device; once more after you
turn that on), and when a Rubylight PC does not report its own updates, the same
setting asks that API for the latest Rubylight release to tell you that your
PC's host has an update. GitHub receives your public IP address. Nothing is
installed without your choice. The Google Play build never asks GitHub; it shows
a host update only when the Rubylight PC reports one itself.

If **Hardware metrics** is on (Rubylight's default) on a host that supports it
(Rubylight 3.0), Nightjar can request host CPU usage and available AMD GPU
readings, including GPU names, utilization, clocks, temperatures, power, fans and VRAM use. This
uses the paired streaming HTTPS connection during this device's active video
stream while its foreground performance overlay is visible. Polling stops
when the overlay is hidden, the app is paused or in picture in picture, or the
stream ends. These readings are held in memory for the overlay and are not
sent to an analytics service. **Copy stats** includes available hardware
readings and GPU names in the text you choose to copy or share.

The locally generated client identifier is sent with every host HTTP request,
including polling an unpaired host over unencrypted HTTP. Hosts can use this
identifier to recognize this installation across requests.

The app also makes public network checks. While **Play over the internet**
is on, it can contact `stun.moonlight-stream.org` for a PC reached on your
local network to find an external network address for it; with that setting
off it never does, and such a PC simply has no remote address (local and
manual addresses still work). Moonlight's port-test server
`android.conntest.moonlight-stream.org` diagnoses connection failures. The
port test runs when you choose **Test the network** on the screen of a
stream that could not start, and — unless you turn **Test the network
automatically after a failure** off under Settings → Streaming →
Connection (on by default) — by itself after some failed connections, such
as a stream that stops or cannot start or a PC you add by address that
cannot be reached. It never runs during a stream. Those servers receive
your public IP address and network protocol traffic. They do not receive
your stream, clipboard or problem reports. Their operators' retention
practices apply.

**Play over the internet** (on by default, Settings → Streaming → Connection)
acts only for a PC that offers it and that gave this device its key. A paired
PC gives the key over the encrypted connection the two paired with, at home
and also through a VPN such as Tailscale. An invite link from a friend brings
one along.

For the direct punch, Nightjar asks public servers. It doesn't wait until every
other way has failed: from another network than the PC's, it asks them as
early as one second after it starts looking, while the PC's own addresses
(local network, VPN, IPv6 or a forwarded port) are still being tried. If the
PC answers at one of those within that second, this search asks none of them.
While you're on a network that may be the PC's, one attempt at its own
addresses has to fail first. A PC that is asleep or switched off doesn't
answer, so the servers are asked for it too, at home as well, and again about
every two minutes while Nightjar is open and looking for it.

The servers are `stun.moonlight-stream.org` and `stun.cloudflare.com`, which
tell this device its public address, and OpenDHT, where it meets the PC: a
public peer-to-peer directory also used by Jami and other OpenDHT apps (joined
through `bootstrap.jami.net:4222`). Nightjar runs in client/read-only mode
(it does not store data for others or route queries) and only reads and leaves
opaque encrypted notes there. Third-party OpenDHT nodes, run by volunteers and
others, see your public IP address and port, queries for hashes that change
every hour, and encrypted notes sealed with keys only this device and the PC
hold; they cannot read their contents. Notes refresh while online and expire
shortly after going offline. A node that sees a note published can link
refreshes within the same hour, but not across hours: the target hash changes
every hour and only this device and the PC can derive the next one. On a
punched path the encrypted stream travels directly between this device and the
PC. Turn the setting off to stop these lookups.

### Private networks

To [join a private network in Nightjar](remote-setup.md#private-networks),
sign in through Tailscale or your own coordination server, or authorize the
device in your ZeroTier controller. The provider handles device identity,
membership and IP addresses, even between streams. Nightjar gets the PC's
private network addresses over paired HTTPS. They stay out of the public
directory. Nightjar can try the private network alongside the direct punch.
A relay may carry the encrypted stream and see its timing and volume.

Turning off **Play over the internet** suspends memberships and keeps their
identities on this device. Remove the profile to delete its local identity
once the provider shuts down. Revoke the device separately with the provider.
On Apple TV, deleting the app may leave its saved sign-in in the Apple TV's
Keychain, so remove private networks in Nightjar first. The same goes for the
list of your PCs, the pairing key and the PIN: first remove the PCs and the PIN
in Nightjar, and the Apple TV on each PC.

### Other connections

Opening a help or source link contacts the website you choose to visit. The
site and your browser apply their own privacy practices.

**Get game info from Steam** is optional. For a known Steam game, choosing
this action sends its numeric game ID directly to `store.steampowered.com`.
Steam sees your public IP address and that ID. Nightjar caches the returned
details locally. This lookup needs no developer key and uses no Rubylight
cloud service.

Background lookups are off by default. Search Settings for **SteamGridDB** or
**IGDB** to set up an optional service. Services you've already set up appear
under **Settings → Expert → Artwork and game info**.
With a SteamGridDB API key, Nightjar sends the names (or Steam app ids) of
games your PC has no cover for to `www.steamgriddb.com` and downloads the cover
it finds. With an IGDB client ID and secret (a Twitch developer app), it asks
`id.twitch.tv` for an access token and sends your games' names or Steam app ids
to `api.igdb.com` for their genres, themes and time to beat. The keys stay on
this device, in a file of their own (`game_info_keys.json` beside the desktop
settings; a preferences file of its own on Android), never in shared settings,
profiles or logs, and the token only in memory. What came back is kept in the
app's cache folder (`game-info`) for up to 30 days; on computers its pictures
take at most 512 MB. Those services see your
public IP address and the game names; their own terms and privacy policies
apply. Clear the service's fields to stop its background lookups. Choosing
**Get game info from Steam** remains available independently. **Get game info
from IGDB** on a game's page sends the same as the background lookup, for that
one game, and is there only with an IGDB client ID and secret.

**Choose picture** in a game's options asks SteamGridDB for the covers of that
game when you open it, with your key: it sends the game's name or Steam app id,
also of an entry like Desktop, and what you type into its search. The covers it
lists come from steamgriddb.com's own servers, which do not get the key. Without
a key it sends nothing. Nightjar never sends a picture of your own anywhere. The
picture you choose is kept in the app's own files until you choose another or
**Automatic**, or remove the PC. Android's backup and a backup saved in Nightjar
leave it out. On an iPhone, iPad or Mac, the system's own backup takes it along
with the app's other files.

## Sharing a problem or crash report

Nightjar does not automatically send problem or crash reports. A report is
shared only after you choose Share and select a receiving app in Android's
share sheet, or choose **Send to PC**, which copies it into the file-transfer
folder of the paired PC you pick. Canceling either does not share the report. The report omits
addresses, user-assigned host names, PINs, credentials and free-text diagnostic
details. The receiving app controls what happens to the report afterward.

The latency benchmark's **Share results** works the same way: nothing is sent
unless you copy or share the text yourself. The text lists the device's
manufacturer, model and codename, SoC maker and model, hardware and board
names, GPU name, Android version and API level, the Nightjar version, the
decoder names, timings and low-latency switches from the decoder benchmark,
and the display, audio and timing figures of the latest latency test. It leaves
out PC names, addresses, serial numbers, the build fingerprint, account data
and anything about your streams. See
[device results](devices.md#what-is-left-out).

**Open report form** copies that text and opens the public GitHub issue form
for device results in your browser. The link carries no device data, and the
form holds none until you paste the text. If you post it, the issue is public on
GitHub under your account, and the maintainers copy the results into the
public device table on the Nightjar website. GitHub's own privacy practices
apply to the issue. Nightjar makes no network request for this.

## Backups and deletion

Android backup and device transfer are enabled. Depending on your Android
settings, eligible app data, including local latency files, may be backed up
or transferred by Android. The saved-host database is excluded entirely, as
are client certificates, private keys, the client identifier, preferences,
the saved copies of what PCs have set for this device (`hub_sync`) and
WebView data (`app_webview`).
Crash records and temporary report files are kept outside Android backup.

On an iPhone or iPad, a backup of the device to iCloud or a computer holds the
app's files, including saved PCs, the client certificate, its private key and
settings. Identities for private networks are left out.

Remove a saved PC in Nightjar to remove its saved-host entry, per-PC and
per-game settings, hidden-app choices, cached app list and artwork. Revoke
pairing on the PC to remove that device's access there. Clear Nightjar's app storage
or uninstall it to remove its local data. Separately delete any exported logs,
shared reports or Android backups using the app or service holding them.

Nightjar has no developer-hosted user account to delete. For questions about
this policy, open an issue in the
[Nightjar repository](https://github.com/RamazanKara/nightjar/issues) or use
the contact details on the Nightjar store listing.

## Nightjar for Windows and Linux

The desktop client stores its settings, paired PCs (names, addresses,
identifiers and host certificates), its client certificate and private key,
controller layouts, cached app lists and cover art, and its logs in
`%APPDATA%\Nightjar\config` on Windows, `~/.config/nightjar` on Linux
(`~/.var/app/io.github.ramazankara.nightjar/config/nightjar` in the Flatpak)
or `~/Library/Application Support/Nightjar` on macOS.
Screenshots you take with F12 and statistics you export are saved there too.
**Stream tips** keep their records in `tips.json` there. Turning tips off
restores any pending automatic change and deletes the file as described above.
The log keeps the last two runs and stays on the computer until you attach it
to a report yourself. If you list a home Wi-Fi for named profiles, its name is
stored in the settings and compared on this computer when a stream starts; it
is never sent.

**Start and end commands** on this computer are stored only in this computer's
own settings, per PC and per game as typed here. They are never taken from a
PC, a link, a command line, a profile, a backup, another device or Hub Sync,
and they are left out of problem reports, logs, backups and restored backups.
The log records only that a command ran, its layer and its exit code. While a
stream runs, a locked file in the config folder holds a fingerprint of the end command.
After a crash, Nightjar runs only a matching command still saved on this computer. These rows are not offered
in a Flatpak, where the sandbox would run a command against its own files, nor
on phones, tablets or TVs.

Stream content, input, clipboard text, files, shared-folder transfers, USB
traffic and the microphone go only between this computer and the PC you
stream from, as on Android. The one opt-in exception is **MCP Computer Use**
(disabled by default): when you explicitly enable the local MCP bridge and
connect a local MCP client, that MCP client receives screen captures and
clipboard contents from your session and may forward them to the external AI
provider you configure. **AI troubleshooting** (disabled by default, separate
from MCP Computer Use) lets an AI assistant on this computer read stream
measurements and settings for one hour each time you allow it, and the log, with
the names, addresses and paths Nightjar recognizes removed, only if you turn that
on for this access; it usually passes those to its provider too. Apart from your PCs, the desktop client contacts:

- `api.github.com` on Windows, a Mac, an iPhone, an iPad, an Apple TV and in the AppImage,
  when Nightjar starts and at most every twelve hours, to check
  for a newer Nightjar release when **Check for updates automatically** is on,
  once when you turn on **Beta releases** beside it, which asks for the newest
  releases, and for the latest one only if none of those fits this device, and once each time you choose **Check now**
  under **Check for updates now**.
  Nothing is downloaded until you choose **Update now**, which fetches the release from
  `github.com` and GitHub's asset storage (`release-assets.githubusercontent.com`,
  `objects.githubusercontent.com`).
- `stun.moonlight-stream.org`, only while **Play over the internet** is on,
  to learn this network's public IPv4 address, so a PC on your home network
  can be reached from outside it. With that setting off, no such PC gets a
  remote address this way (local and manual addresses still work).
- The servers and the public directory named above under **Play over the
  internet**, only while that setting is on, to find a PC that does not answer
  directly, as described there.
- The [private network providers](#private-networks) you join in Nightjar.
- `qt.conntest.moonlight-stream.org`, Moonlight's port-test server, only when
  you choose **Test the network** on the card of a stream that could not
  start; never during a stream. It tries TCP ports 47984, 47989 and 48010 and
  UDP ports 47998 to 48000 and 48010, after port 443 as a reference, to tell
  whether a firewall blocks streaming.

All of them receive your public IP address. To remove the desktop client's data on
Windows, choose "Remove them too" in the uninstaller: it deletes everything in
`%APPDATA%\Nightjar\config` except the `screenshots` and `statistics`
folders, which hold your own files; delete those yourself. On Linux, delete
`~/.config/nightjar` (or the Flatpak's folder above); on macOS, delete
`~/Library/Application Support/Nightjar`. Revoke pairing on the PC to remove
this computer's access there.
