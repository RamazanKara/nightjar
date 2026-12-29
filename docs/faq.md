# FAQ

[Nightjar docs](index.md) › [Troubleshooting](index.md#troubleshooting)

## What do I need?

A device with Android 7.1 or newer, Windows 10 or 11, x86-64 Linux with glibc 2.35 or newer, Linux on ARM64, macOS 13 or newer, iOS or iPadOS 16 or newer, Apple TV 4K with tvOS 17 or newer, or an LG TV from 2018 or newer ([webOS 4](webos.md#tvs-with-webos-4) and up); a PC running a Moonlight-compatible host such as Sunshine, Apollo, Vibepollo or Rubylight; and a network between them. Start with the [quick start](quick-start.md). Some features, such as PyroWave, the HDR formats and audio passthrough, have further device or host requirements, listed with each feature.

## Does Nightjar run the game on this device?

No. The game runs on the PC. Nightjar shows its video, plays its audio and sends your input back.

## Does it work without Rubylight?

Yes. Nightjar works with any Moonlight-compatible host and enables each feature from what the host reports. Some features need host extensions that Rubylight 3.0 provides, such as Home, sharing and co-op; [host feature support](PARITY-MATRIX.md) lists what each feature needs.

## I use Sunshine. Do I have to pair again after moving to Rubylight?

No. Rubylight's installer brings the settings and paired devices of Sunshine, Apollo or Vibepollo along when it replaces them, so your devices stay paired. [Coming from another host](https://github.com/RamazanKara/Rubylight/blob/main/docs/getting-started.md#coming-from-another-host)

## Can I copy and paste between the PC and this device?

Yes, on a PC whose host offers it, such as Rubylight. Turn on **Clipboard sync** in Nightjar's settings (off by default) and allow the clipboard for this device on the PC. [Clipboard](sharing.md#clipboard)

## Can my phone be the controller's gyro?

Yes, on Android, iPhone and iPad. Turn on **Use device motion sensors** for a controller that has none. [Your phone as the gyro](controls.md#your-phone-as-the-gyro)

## Will the PC use my screen's resolution, also on an ultrawide?

Nightjar asks for this screen's own resolution by default. A PC with virtual displays makes one to match and goes back after the stream. On Rubylight that needs Windows 11 23H2 or later.

## Can I use this device only as a controller, without the picture?

Yes. Start the PC's **Remote Input** or **Input-only** entry, or turn on **Input-only on any PC** for a PC without one. [Input-only](controls.md#input-only-on-any-pc)

## Can I keep Moonlight installed?

Yes. Nightjar has its own application ID and pairs separately, so it installs beside Moonlight and other clients. On Windows, macOS and Linux it can also [take over Moonlight's PCs and pairing](pairing.md#from-moonlight), so you don't pair again. It can import Artemis on-screen keyboard layouts and Custom Keys files ([import from Artemis](controls.md#import-from-artemis)).

## Does it need root?

No. Nightjar needs no root access; see [building](building.md#variants-and-outputs).

## Why do filenames or package names contain a different identifier?

Nightjar was previously called Butterpollo and then Rubylight Android. The Android package ID remains `com.butterpollo.client`, so existing installations keep their identity and Nightjar installs over Rubylight Android with its PCs, pairing and settings. The ES-DE export folder is still `butterpollo`, and some internal identifiers keep their earlier names; [the rename history](RENAME.md) lists them.

## Can I stream outside my home network?

Yes, when this device can reach the host's streaming ports. Pair on the local network first, then connect through a private network such as Tailscale or your own VPN, and add the PC by its address on that network. A PC that offers Play over the internet (Rubylight with the option on) needs no VPN once this device has connected to it at home or through a VPN. With Rubylight, both apps can also join a Tailscale or ZeroTier network themselves. Over Tailscale you can then pair from away with the PC's Tailscale name or address. [Play away from home](remote-setup.md) walks through both.

## Where do I set device permissions?

In the host's web UI, on hosts with per-device permissions such as Apollo, Vibepollo and Rubylight. Nightjar opens it from an online PC's settings (**Open the PC's web UI** on Android, **The PC’s web UI** on the desktop); sign in with the web UI's own account. Listing apps, viewing, launching, each input type, each clipboard direction and commands are separate permissions. See [pairing](pairing.md#per-device-permissions).

<a id="does-disconnect-close-my-game"></a>

## Does leaving close my game?

Usually the game stays open. **Leave** ends your stream and **Resume** reconnects to the running game. **Pause** stops the game temporarily on a compatible PC. **Quit game** closes it after confirmation and needs permission.

To quit every time you leave a particular game, enable **Quit game when I leave** on its page. The PC may also have its own rule for the last device leaving. Nightjar never sends a quit request just because the connection dropped. See [leaving a game](controls.md#leaving-a-game).

## Why did changing a preset do nothing?

The PC has its own values, which take precedence over the preset for that PC. In the PC's settings, set them to **Same as all PCs**, save, and start a new stream. [Settings](settings.md) lists what each preset writes and what each reset clears.

## Which codec or upscaler should I choose?

Start with the automatic codec and the default upscaling. Change them only after comparing decode time and image quality on your device. [Video and latency](video-and-latency.md) explains the choices, HDR and VRR.

## Why do I see banding in gradients and skies?

8-bit video can show visible steps in smooth gradients. If the screen has no HDR, or you keep HDR off, turn on **10-bit SDR color** (**Settings → Video**). It needs a Main10 HEVC or AV1 decoder on this device and a PC that offers 10-bit; otherwise the stream stays 8-bit and Nightjar says so. The PC's display must be in SDR. See [HDR and color](video-and-latency.md#hdr-and-color).

## Is the overlay latency the delay I feel?

Not entirely. **Statistics** shows network round trip, host processing, decode time and display wait separately, and **Debug** adds detailed stage timings. None of them covers the full path from input sampling to display scan-out; that needs an external measurement. Choose the view on the Control Center's Picture page (on Android under **Diagnostics**).

## Can I use my launcher?

Yes. Nightjar exports game files for ES-DE and accepts launches from Daijisho, Pegasus, Beacon and other Android frontends; see [launcher integrations](FRONTENDS.md). On Windows and Linux, `nightjar --host <PC> --app <game>` starts a game from any launcher.

## Does an update preserve pairing?

Yes, for an update signed with the same key. Uninstalling, clearing app storage or restoring onto another device requires pairing again. An APK signed with a different key cannot update the installed app.

## Does Nightjar upload diagnostics automatically?

No. On Android, a problem report stays on the device until you choose an app in the share sheet or send it to one of your PCs with **Send to PC**. The desktop client writes a redacted local log that you attach yourself. See [exporting a problem report](TROUBLESHOOTING.md#export-a-problem-report), and [privacy](PRIVACY.md) for network checks, storage and backups.

---

Nightjar is free and open source (GPL-3.0). Optional support for development: [Buy Me a Coffee](https://buymeacoffee.com/RamazanKara).
