# Stream health

[Nightjar docs](index.md) › [Troubleshooting](index.md#troubleshooting)

In the Control Center, open **More → Picture**. On Android, choose **Diagnostics**. Select **Why did my stream stutter?** to see what slowed the stream down, the measurement behind it and any fixes you can undo.

## What Auto changes

**Bitrate → Auto** uses recent measurements from this PC and network when you start a game. A connection test is useful for an hour. Measurements from a longer stream can help for up to a day. Nightjar leaves room for bursts of video, sound and lost packets. Without a usable measurement it starts from the picture size, frame rate and codec. Reusing these measurements adds no new speed test. The separate PyroWave test and mobile data limit still apply.

During play, the PC or Nightjar can lower the bitrate when the connection struggles. On a compatible PC without an active bitrate controller, repeated network losses can trigger a single trial at a lower rate. Nightjar briefly tells you when the bitrate drops. A lower rate can smooth out motion but soften fine detail. To reverse a trial, open the Stream Doctor. A trial ends with the stream.

## Try smaller video packets

Some routes, including VPNs on a router, drop large packets even when the PC looks local. When frames repeatedly go missing without a better explanation, Stream Doctor can offer **Try smaller packets and reconnect**. The game keeps running. The picture pauses while Nightjar reconnects and asks for 1200-byte packets. Smaller packets carry less video each, so they add a little overhead.

Keep playing, then open the doctor again. Nightjar compares 15 samples of moving video before and after the change, at a similar bitrate, frame count and watch time. If the share of lost frames falls by at least half, it remembers the smaller size for this PC on this network. Select **Restore Auto and reconnect** to undo it. If the trial does not help or there is too little comparable video, Nightjar reconnects at the normal size and shows the result in the doctor.

The trial leaves remote packet limits, jumbo mode, PyroWave and an explicit desktop packet size alone.

## What it names

The card leads with one finding, the stage that cost the stream its smoothness, and the measurement behind it:

| Finding | The number it shows |
| --- | --- |
| Wi-Fi or network: frames arrive unevenly | How many frames were lost, or in how many of the last seconds frames arrived bunched |
| PC: sending the video takes too long | How many pictures left the PC late, and the time lost |
| PC: the GPU or encoder falls behind | How long the PC took per frame, beside how long a frame lasts |
| This device: the decoder falls behind | How long decoding took, beside how long a frame lasts |
| Screen: frames are shown late | How long frames waited to be shown, beside how long a frame lasts |
| This device: the receive buffer is too small | How much receive buffer the system granted of what Nightjar asked for |

Until it has a few seconds of video it reads **Checking your stream**, and with nothing repeated in the last 30 seconds **Your stream is running smoothly**. Advice follows the finding: a cable or a less busy 5 or 6 GHz Wi-Fi channel, a fixed Wi-Fi channel when the router keeps leaving its own, this device's setting against background Wi-Fi scans when stalls come on a beat, closing other work on the PC or capping the game's frame rate, a lower frame rate or another frame pacing mode for the next stream, or letting this device cool down.

With a PC that offers its own measurements (Rubylight), the finding also uses the PC's stage report: how many pictures left the PC late and the time lost in capture, colour conversion, encoding, packetizing and sending, under **Show technical measurements**. Other PCs get the finding from this device's measurements alone.

## Fixes for this stream

The card can offer two changes for the current stream.

- **Lower bitrate to** a fifth less **(this stream)**, through the PC's own doctor where it offers one, otherwise as the classic bitrate trial below.
- **Lower resolution to** one step down **(this stream)**, with a PC that can change a running stream's size. If the PC can't change it or keeps the size, the card says so and nothing changes.

Once a change takes effect, its button becomes **Undo**. Only the device that started the stream can apply these changes. Guests can still see the findings.

## Stream tips

**Stream tips** compare several streams on this device. If a change consistently helps and the setting is on **Auto**, Home applies it to this PC for the next stream and tells you what changed. For example, Nightjar might have measured that this device shows HEVC pictures 3 ms sooner than AV1. If you picked the setting yourself, Home leaves the decision to you.

- **Why?** shows both sides in numbers.
- **No thanks** ends that tip for good. So does leaving it unanswered on three days.
- **Undo** restores the previous setting. Nightjar remembers when you undo an automatic change and avoids repeating it in the same conditions. If video fails while the change is being tried, Nightjar can restore that setting before reconnecting. After four more evenings, it checks whether the change helped.
- If the Wi-Fi router keeps leaving its channel, the tip says so and has only **Got it**: the fix is in the router's settings. It stays away when the message after the stream already named the router.
- A tip needs five evenings with each of the two values, or a problem on four of the last five evenings, on the same network and screen. Most players see one rarely.

The history stays on this device. Turning off **Stream tips** stops new tips and deletes the history. If Nightjar is still testing an automatic change, it restores the previous setting first. A tip you accepted yourself or a setting you changed later stays as you chose it.

## Colors of HDR games

Some games ask the graphics card's driver for an HDR display instead of asking Windows, among them Elden Ring, Sekiro, Armored Core VI, the Resident Evil 2 and 3 remakes and Atomfall. On a virtual display their HDR switch stays gray. On a real HDR display it works, but Windows still calls the picture an ordinary one, so the stream can look washed out. A PC that recognizes this (Rubylight 8.1) says so on the first page of the Control Center and in the Stream Doctor, with one button right under the text:

- **Read as HDR10**: the PC reads this stream's picture as HDR10. It is a guess from the picture, so nothing changes until you press it. If the colors look wrong afterwards, press **Undo**. It lasts for this stream.
- **Play on** the PC's HDR display **next time**: from the game's next start, the PC plays it on its real HDR display. Turn HDR on in the game then. The PC saves this for the game, and **Undo** puts the game's earlier settings back. It needs **Host control** for this device in the PC's web UI.

Only the device that started the stream gets the buttons. Without one, the text says what else helps: turning HDR off in the game, or connecting an HDR monitor or TV, or a dummy plug that reports HDR, to the PC's graphics card. A reconnect doesn't help here, so none is offered.

## Upscalers

When a lower resolution would help, the card names the upscaler that keeps the picture sharp at it for the next stream (FSR or SGSR, MetalFX on a Mac). When the upscaler in use costs more than it gives, it says so: the stream is already as large as the screen, or the screen or the decoder falls behind with it on, with a lighter upscaler to try or the advice to turn it off for the next stream.

## The measurements

The report uses up to 30 seconds of stream measurements, the start times of network stalls from the last 35 minutes, and the current Wi-Fi reading. It does not move the mouse, record video, contact any service, or write a history to disk. Copying the report puts only the displayed evidence and advice on the clipboard.

The report identifies network loss and variation, slow decoding, host processing, display waits and heat (Android, Linux, Mac, iPhone and iPad) from repeated observations; several findings can appear together. When the host sends timing reports, the host time runs from the frame to its last packet sent, so it includes waiting and sending, not only encoding. Display waits are judged from decode to on screen, the compositor included, and compared with the frames actually released rather than the requested frame rate, so a still or variable-refresh desktop does not count as dropped frames. Missing counters stay unavailable, and an empty report does not prove that every stage is healthy. The stage timings cannot be added up to an input-to-screen latency.

Play for a few seconds, then open the report right after a stutter. Sampling continues while menus are open and pauses while the app is in the background or a host action runs. Stage counters older than two seconds are not used, old history expires, and advice is withheld when there is no recent video.

The classic trial needs a host that accepts bitrate changes during play. It lowers the encoder bitrate by 20%, with a floor of 0.5 Mbps. Try a similar scene for 30 seconds, then undo the trial if nothing improved. When automatic quality, a bitrate controller or a manual change already controls the rate, Nightjar avoids applying another adjustment. Other hosts still get the report.

## Wi-Fi facts

The report ends with a **Connection** section, and the **Debug** performance overlay lists the same lines under Network:

- **Wi-Fi band**, channel and channel width. The width is what the access point announces about its channel (Android 12 and later); Android offers no width field for the connection itself, so older versions show *not available*.
- **Wi-Fi signal** in dBm with a grade: excellent from −55 dBm, good from −67 dBm, fair from −75 dBm, weak below that. A weak signal adds a hint to move closer to the router.
- **Wi-Fi link speed** for sending and receiving (Android 10 and later; older versions show one combined rate). Link speed is the radio's current rate, not the stream's throughput.
- **Wi-Fi standard** (Wi-Fi 4 to 7, Android 11 and later).
- **Low-latency Wi-Fi lock**: whether Nightjar holds Android's low-latency Wi-Fi lock for this stream. The lock exists on Android 10 and later.
- A **2.4 GHz warning**: that band is slower and more crowded than 5 or 6 GHz and a common cause of stutter.

Ethernet, mobile data and VPN connections say so instead. Behind a VPN such as Tailscale, Nightjar shows the Wi-Fi facts when the device has a Wi-Fi association. Anything Android does not report reads *not available* rather than disappearing.

Nightjar reads these values every five seconds on a low-priority thread while a stream is connected; the overlay and the report use the latest reading, so the video, audio and input paths are unaffected. Only the network and Wi-Fi state permissions are needed. The network name (SSID) and the access point's address are not shown: Android treats them as location data, and Nightjar does not request location permission for this.

## Stalls every few minutes

A "lag spike every two minutes" is often a background Wi-Fi scan: the radio leaves the channel for a moment to look for other networks. Nightjar keeps the start time of each network stall (frame loss of at least 2% or round-trip variation above a frame interval) for 35 minutes. A frame or two lost while the picture stands still are no stall, since the PC may then send only two a second, but five lost within half a minute are. When at least four stalls fall on a steady beat between 30 seconds and 10 minutes apart, allowing one missed beat and a few unrelated stalls, the report adds **Repeating stalls** with the period, and the Debug overlay shows **Stall rhythm**. A rhythm needs a few minutes of streaming to show, so it appears even when the last 30 seconds were clean.

To reduce scans:

- On Android, open **Settings → Location → Location services** and turn off **Wi-Fi scanning** and **Bluetooth scanning**. The names and path vary by device.
- Leave **Developer options → Wi-Fi scan throttling** on, so apps cannot scan often.
- Close apps that look for networks or nearby devices while you stream.
- On Windows, lower the Wi-Fi adapter's **Roaming Aggressiveness** in Device Manager and close the list of Wi-Fi networks while you stream.
- On a Mac, iPhone or iPad, turn off AirDrop and Handoff while you stream: they use the same Wi-Fi radio.
- On Linux, set the router's BSSID in the Wi-Fi connection's settings: NetworkManager then stops looking for other networks.
- On the PC, use a cable, or stop tools that scan for Wi-Fi networks.

Nightjar already holds Android's low-latency Wi-Fi lock while streaming, which asks the system to defer scans and power saving. Some devices scan anyway, which is why the rhythm check exists.

## Stalls every few seconds

Some Wi-Fi routers keep leaving their channel for a moment to listen to others. Until they are back, no device on them gets a packet, then everything arrives at once: the picture hitches although nothing is lost and the signal is perfect. A Wi-Fi 7 router measured on 22 December 2026 was away for up to 30 ms, 3 to 6 times 225 ms apart, every 5 seconds.

Nightjar recognises this from two distances that stay the same for minutes: from one stall to the next, and from one series of stalls to the next. Only stalls of at least 12 ms count, after the PC's own time is taken off (see [Frames in bursts](#frames-in-bursts)). The doctor then says how often the Wi-Fi pauses and for how long, with the measured numbers. It takes at least two minutes of streaming, more at a high frame rate or with other disturbances. When the rhythm is not certain, the doctor says nothing about it. A rhythm that ended is forgotten after about five minutes.

What helps: choose a fixed Wi-Fi channel in the router's settings instead of an automatic one, or use a cable. No setting on this device stops it, so the doctor does not offer **Keep Wi-Fi awake** then.

## A TV that listens for other devices

Some TVs listen for Wi-Fi Direct devices, such as a phone that shares its screen or a wireless speaker, from the moment they wake. Each time their Wi-Fi leaves the stream for about a tenth of a second. A TCL TV with Android 14, measured on 22 December 2026 with a 4K stream at 60 fps and 40 Mbit/s, had 54 pauses of more than 60 ms a minute, and 3 a minute after Nightjar had stopped the listening. In the next stream, where Nightjar asked at the start, there were none in the 35 seconds measured.

On a TV with Android 13 or later, Nightjar watches for this while a stream runs over Wi-Fi. When at least 14 of 20 seconds bring such a pause, it asks Android once to stop listening. If the pauses end, it says so once, remembers it for this TV and asks at the start of every later stream. If they stay, it forgets it and asks no more in that stream. Nightjar asks only during a stream, and Android shows no question for it.

The listening then stays off, also after the stream and also when stopping it did not help, until the TV starts it again by itself. Until then, phones may not find the TV for Miracast, and a new wireless speaker may not find it either. What is connected already stays connected. On an older TV, or to avoid all of this, connect the TV with a network cable.

## Frames in bursts

Some Wi-Fi links hold video back for a few tens of milliseconds and then deliver several frames at once. The picture then hitches once per burst. Nightjar compares each frame's arrival with the host's timestamps: a frame that comes at least three quarters of a frame interval (8 ms at the least) later than its timestamp says, after the frame before it, is late. Frames whose timestamps step as far as their arrivals, such as a still desktop, a game that slows down or a capture stall, do not count. The timestamps are taken at capture, so a frame the host itself sent later than the frame before (a slower encode, a wait for its turn, slower sending after a loss) also arrives late. When the host sends timing reports, Nightjar matches each frame with its report and takes off how much later after its capture the host sent its first packet than the frame before's; a frame counts only if it is still late after that. A frame whose report is missing, or a host without timing reports, takes off the change in the frame header's host processing time instead. A sample with late frames is a vote; a run of up to 10 such samples in a row counts as 2 votes, because a launch or a switch to fullscreen holds frames back for a few seconds once and is not reported. When the votes reach 6 and a third of the samples, the report adds **Bursts**.

Pictures that arrive in a burst also wait for each other in the decoder. So a slow second at or beside a burst says nothing about the decoder: Nightjar only names it when it was slow in seconds without one, or nearly all the time.

Wi-Fi power saving is one cause: on some devices the radio sleeps for about 40 ms at a time even while a stream runs. On Wi-Fi the doctor then offers **Keep Wi-Fi awake (this stream)**, if the PC supports it. The PC fills the pauses between frames with tiny packets, up to 500 a second. With a 30 fps game the doctor may not notice the sleep; then try the setting yourself. If the stream is smoother with it, turn on **Keep Wi-Fi awake** under **Settings → Streaming → Connection**. It is off by default since 8.1, and the update from 8.0 turns it off once, also where you had turned it on. If it changes nothing, take it back with **Undo keep Wi-Fi awake**: a crowded Wi-Fi can bunch frames too.

[Documentation](index.md) · [Video and latency](video-and-latency.md) · [Troubleshooting](TROUBLESHOOTING.md)
