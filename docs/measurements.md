# Measurements

[Nightjar docs](index.md) › [Engineering notes](index.md#engineering-notes) · [Real VRR](real-vrr.md) · [Video and latency](video-and-latency.md)

The guides say what each feature does and what it costs; this note keeps the measurements behind
them, with their conditions. Each records the build and the devices it was taken on, so a later
build can differ. Measurements of the host and of both together are in Rubylight's
[measurement record](https://github.com/RamazanKara/Rubylight/blob/main/rust/PERFORMANCE.md).
The frame pacing **Low latency** was called Lowest latency up to 8.1.2; it is the same mode.

## Balanced at 60 fps on a 120 Hz Android screen

On 30 December 2026 four one-minute runs used a moving 640×360 AVC picture
at 28 Mbps on the same 120 Hz screen. The PC captured a window with WGC and
encoded with AMF. The first and last runs gave the decoder its display time
in advance, with 1.7 ms for handoff. The middle two used the display callback.
All four had the usual decoder queue recovery and a 35% window brightness.

| Release path | PC fps | Decoder to screen, median / p95 | Holds other than two refreshes | Unseen pictures |
|---|---|---|---|---|
| In advance | 59.828 | 19.43 / 27.46 ms | 29 | 1 |
| Display callback | 59.886 | 25.64 / 31.05 ms | 44 | 15 |
| Display callback | 59.876 | 25.19 / 30.60 ms | 55 | 27 |
| In advance | 59.780 | 20.44 / 30.13 ms | 43 | 1 |

SurfaceFlinger provided the actual display times. The new path reduced uneven
holds by 27% and unseen pictures from 42 to 2. The mean of the two medians fell
by 5.48 ms. No run showed a three-refresh hold followed by one refresh.
An earlier tablet comparison also showed fewer uneven holds and unseen
pictures, but added 3.49 ms. Its source was less steady and the test builds
had different callback handling from the final builds.

A tool that copies the screen was running during those four runs, and it costs
display time of its own. The comparison was therefore repeated without it on the
same day: one 40-second run each way, same picture and size, nobody touching the
screen.

| Release path | Pictures decoded per second | Decoder to screen, median / p95 | Holds other than two refreshes | Unseen pictures |
|---|---|---|---|---|
| Display callback | 59.91 | 24.87 / 30.81 ms | 53 | 28 |
| In advance | 59.88 | 19.86 / 31.74 ms | 26 | 1 |

Both comparisons used builds from before the check of the callback rate
described below. In the earlier recordings the callbacks came at 120 Hz during a
60 fps stream, so the check leaves this case as it was.

This applies to direct SDR output with a valid local Android frame timeline
and deadline, when the display gives each picture two, three or four turns.
The frame callbacks must also come at the display mode's own rate. A screen that
drops to 60 Hz inside its 120 Hz mode has no turn in between, so after three
callbacks at another spacing the display callback takes over, until three in a
row come at the mode's rate again.
HDR, uneven ratios such as 60 fps on 144 Hz, and screens with unknown
timing keep their previous pacing.

### 30 fps on 60, 90 and 120 Hz, calculated

For 30 fps streams the decoder times of two recorded TV runs, each a little over
a minute, were put through the same release code with a calculated screen, at
eight positions of its refresh. The first recording arrives evenly, the second has
gaps. This is a calculation, not a measurement on a screen. The table has the
sums of the eight positions, with 6 ms between the deadline and the refresh.

| Recording and screen | Uneven holds, callback / in advance | Unseen, callback / in advance | Median delay, callback / in advance |
|---|---|---|---|
| Even, 60 Hz | 248 / 234 | 152 / 0 | 33.22 / 32.19 ms |
| Even, 90 Hz | 247 / 298 | 115 / 0 | 27.41 / 29.75 ms |
| Even, 120 Hz | 268 / 343 | 102 / 0 | 24.06 / 28.91 ms |
| With gaps, 60 Hz | 1,704 / 1,169 | 839 / 6 | 31.12 / 38.48 ms |
| With gaps, 90 Hz | 1,787 / 1,438 | 717 / 0 | 24.14 / 36.06 ms |
| With gaps, 120 Hz | 1,859 / 1,623 | 668 / 0 | 20.52 / 34.87 ms |

At 60 Hz the path in advance is better on both counts, so it has no lower limit
of the refresh rate. At 90 and 120 Hz it shows every picture of the even recording,
with 21% and 28% more holds that are off by a refresh. With gaps it is 7 to 14 ms
later, because it shows the pictures that the callback path throws away.

## When the decoder repeats the time it was given

On 30 December 2026 four one-minute Android runs used Ultra low latency, direct output,
1080p120 HEVC and a 120 Hz screen. In the first and last runs the decoder repeated
Nightjar’s request to the nanosecond. The stream summary counted 7,940 and 7,919
pictures as shown. SurfaceFlinger showed only 100.29 and 97.72 pictures a second
in the steady minute. In the two middle runs the new check recognized the echo
on the first valid callback. It left all 7,864 and 7,931 such times unverified
and omitted the on-screen hold counts. The callback totals cover the whole stream,
including startup. The steady minutes showed 102.10 and 102.85 pictures a second.
Median decoder-to-screen delay was 16.30 and 16.72 ms before, 16.65 and 16.47 ms
with the check. The benefit is reliable reporting. Release times remain available.

## Android stream health sampling

On 30 December 2026 a POCO Pad M1 running Android 16 timed the Java stage summary from
8.2.1 and a version with reusable arrays. The stream health worker reads the last two seconds
once a second, even with the overlay closed. Previously it allocated and filtered up to ten
600-entry arrays under the same lock used for frame input, output and display callbacks.
Now it copies the samples and their times under that lock and filters and sorts them afterwards.
The readers share about 94 KiB of scratch space per renderer. The window and the report stay the same.

| Time holding the frame lock | Original, two runs | Reused arrays, two runs |
|---|---|---|
| Median | 109 and 118 µs | 20 and 21 µs |
| 95th percentile | 178 and 204 µs | 23 and 22 µs |

The isolated Java test ran on cores 0–3 in original, changed, changed, original order. Each run
filled the rings with 6,020 synthetic 120 fps frames including host reports, warmed up with 150
reads and timed 500 reads. JNI and watcher callbacks were stubbed. These times measure one
summary, not the delay of every frame. They cannot establish a change in visible stutter.

A second check used an optimized arm64 build of 8.2.1 with the two summary paths selectable,
a 240 Hz moving test picture on a Windows host with phase lock active, Balanced pacing,
2560×1600 HEVC at 120 fps, and the overlay closed. Four short Wi-Fi streams in the same order
showed 14, 16, 9 and 9 extra refreshes respectively in 7.6 seconds each. SurfaceFlinger reported
hardware composition for the video and the app window. The decoder echoed the planned timestamps,
so the counts use the SurfaceView’s actual presentation timestamps. The stream health and latency
threads together took about 0.03 CPU ms per requested frame in both versions under Perfetto.
In the central seven seconds of each trace, Android recorded eight waits behind the original
stage summary (up to 1.52 ms) and none behind the revised one. Other waits remained, including
three behind the frame-rate read in one revised run.

At 60 fps H.264 on the same 120 Hz screen, skipping the Java host timing reports in a test build
left 72 extra refreshes across two samples, the same count as keeping them over a similar 17 seconds.
That counts time beyond two refreshes per picture, including three-refresh steps paired with shorter
ones. These short tests show no consistent gain from losing the host-side breakdown of a late frame.

## Real VRR

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/real-vrr/chart-dark.png">
    <img src="assets/real-vrr/chart-light.png" width="900" alt="Chart: on the same PC, 2.5 to 3.1% of frames land more than 1 ms off the game's rhythm with Real VRR instead of 10.2 to 19.4% shown on arrival, for 1.3 to 1.5 ms of delay. Over Wi-Fi, 29 to 31% instead of 64 to 74%, for 2.6 to 4.2 ms.">
  </picture>
</p>

A test animation runs at an uneven, game-like frame rate and is streamed at 1080p and 120 fps. A
frame is counted as off the rhythm when the gap before it is more than 1 ms away from the
animation's own timing, measured at the moment Nightjar presents it. A VRR screen that is waiting
shows it then; [below its range](#below-the-screens-range) it often is not. Each figure is two
45-second runs.

**On the same PC** (no network in between, frame gaps of 8, 12, 8, 17 and 12 ms):

| Frames more than 1 ms off the game's rhythm | Shown on arrival | Real VRR | Delay Real VRR adds (median) |
|---|---|---|---|
| PyroWave | 10.2% (one run) | 2.5% | 1.5 ms |
| HEVC | 19.4% | 2.9% | 1.4 ms |
| AV1 | 15.5% | 3.1% | 1.3 ms |

The result is steadier than the PC's own capture timestamps, which vary by a millisecond or two. On
a 240 Hz monitor with VRR turned on, Real VRR added the same 1.3 to 1.4 ms. (That run cannot judge
the rhythm: the test animation and Nightjar share one screen there, and Nightjar's own presents set
when that screen refreshes.)

**Over Wi-Fi** (a laptop streams to the PC, frame gaps of 8, 17, 8, 25 and 17 ms):

| Frames off the rhythm, delay added | Shown on arrival | Real VRR without the 2 ms bound | Real VRR |
|---|---|---|---|
| PyroWave | 64 to 73% | 25%, 10.0 ms | 31%, 4.2 ms |
| HEVC | 68 to 69% | 20%, 8.0 ms | 29%, 2.6 ms |
| AV1 | 74% | 22%, 8.2 ms | 30%, 3.0 ms |

Part of the share left over Wi-Fi is the test laptop itself, whose capture timestamps are rough.

The Real VRR column is the rule before this one, a fixed bound of 2 ms above the typical frame.
With the delay following the link, the same recordings replayed through Nightjar's clock and
judged against the frames' own timestamps (which leaves the laptop's capture out):

| Frame gaps more than 1 ms off their timestamps, mean delay | 2 ms bound | Follows the link |
|---|---|---|
| Wi-Fi recordings above (24 runs) | 19.0%, 2.0 ms | 10.6%, 3.5 ms |
| Laptop to the PC's 240 Hz VRR monitor, HEVC (16 runs) | 12.5%, 1.9 ms | 9.6%, 2.6 ms |
| Same PC | 1.0 ms | 0.9 ms, the same rhythm |

On the 240 Hz monitor the replay matched the share each run showed on screen within a point. A
fixed bound with the same delay leaves 10.8% there and about 12% in the Wi-Fi recordings. For
PyroWave on that monitor both rules showed the same share (10.7 and 10.9%).
The method, the raw figures and the replays behind the 2 ms bound are in
[PyroWave decoding: Real VRR](pyrowave-decode.md#real-vrr-measured-cadence-and-a-link-with-a-long-tail).

**Whole frames on Windows** (a laptop streams HEVC over Wi-Fi to the PC's 240 Hz VRR monitor, whose
drawing position is recorded every 40 µs for 12 seconds of each 35-second run):

| Test animation | Frames torn: off | On | From frame ready to whole on screen, median / 19 of 20: off | On |
|---|---|---|---|---|
| Uneven, frame gaps of 8 to 25 ms | 34.3% | 0.2% | 2.3 / 9.6 ms | 1.4 / 8.2 ms |
| 120 fps | 1.9% | 0.0% | 0.5 / 2.0 ms | 0.5 / 1.9 ms |
| About 72 fps | 24.7% | 0.2% | 1.4 / 6.6 ms | 1.6 / 7.4 ms |
| About 57 fps | 38.2% | 3.5% | 2.5 / 9.5 ms | 1.9 / 9.2 ms |

A frame counts as torn when it was presented while the screen was drawing. Each figure is one run,
and the share with the setting off varies from run to run (2 to 26% in three 120 fps runs). About
a third of the frames waited, 1.7 to 2.0 ms each (3% of them at 120 fps). A whole frame is on
screen no later for it, because a torn frame is whole only on the screen's next refresh. What the
wait gives up is the part of a torn frame that would have appeared up to one refresh sooner.
[Details](../protocol/desktop/README.md).

The delay: about 1.3 to 1.5 ms on a clean link and 2.6 to 3.5 ms over Wi-Fi in the runs above (19
of 20 frames within 5.6 to 7.1 ms). Over Wi-Fi about 10% of frame gaps stayed more than 1 ms off
their timestamps.

### Below the screen's range

A VRR screen that has waited long enough shows the old picture again by itself, and a frame that
comes meanwhile has to wait. On Windows Nightjar repeats the picture itself, early enough to be out
of the way.

Measured on a 240 Hz monitor whose range ends near 80 Hz, with test animations streamed over Wi-Fi at
1080p and 120 fps. Each figure is one 25-second run, in the order driver, Nightjar, Nightjar, driver.
Off the rhythm is a frame that reached the screen more than 2.1 ms (half a refresh) away from the
animation's own timing, read from the monitor's scan line by a separate program. A first run of the
PyroWave row was left out: the Wi-Fi held packets back for four seconds in one of its legs.

| Test animation | Off the rhythm: driver repeats | Nightjar repeats | Received to on screen (median): driver | Nightjar |
| --- | --- | --- | --- | --- |
| Uneven 50 fps (gaps of 17 and 25 ms), PyroWave | 91.1 and 98.1% | 4.2 and 1.8% | 17.3 and 17.4 ms | 13.2 and 13.3 ms |
| Uneven 50 fps, HEVC | 91.5 and 86.1% | 8.9 and 10.1% | 10.0 and 9.7 ms | 6.8 and 6.9 ms |
| Even 40 fps, HEVC | 11.9 and 12.7% | 10.4 and 10.8% | 6.8 and 7.0 ms | 7.0 and 7.0 ms |
| Even 60 fps, PyroWave | 1.1 and 3.9% | 2.3 and 2.3% | 13.4 and 13.3 ms | 13.3 and 13.3 ms |
| Even 120 fps, HEVC (inside the range) | 6.7 and 6.3% | 6.5 and 4.9% | 4.9 and 4.9 ms | 4.9 and 4.9 ms |

Two more uneven animations could not be compared this way, because the separate program's clock did
not line up with Nightjar's in the runs without repeats. By Nightjar's own reading of the scan line,
which misses part of what the driver holds back, 75 fps (gaps of 8 and 17 ms) went from 35.3 and
29.5% to 18.4 and 13.2%, and 35 fps (25 and 33 ms) from 34.1 and 27.0% to 10.4 and 21.5%. At 35 fps
a repeat often ends just as the next frame is due, because the first packet of an HEVC frame comes
only about 6 ms before that.

The next frame's first packet matters for uneven games: without looking at it, 23.7 and 30.7% of the
uneven 50 fps PyroWave frames were off the rhythm, with it 3.1 and 3.4%.

## PyroWave records decoded while they arrive

Measured on a Retroid Pocket 6 (1080p60, 400 Mbps, Low latency pacing, 50 s per arm in the order off, on, on, off): the median from the frame's last packet to its completed decode went from 3.5 and 3.8 ms to 3.0 ms (p95 from 6.0 to 3.4 ms), and the native submit per frame from 1.8 to 0.8 ms. The median picture age went from 29.2 and 30.2 ms to 28.2 and 28.8 ms (p95 from 33.6 and 35.8 ms to 33.0 and 33.2 ms). Every frame arrived early, and no frame was pushed whole.

## A PyroWave decoder slower than the stream

On a Radeon 780M laptop with a stream its decoder could not keep up with (7168x4032 at 120 fps), the median delay from the PC's frame to the present fell from 88 to 90 ms to 34 ms. Skipped frames count as **Decoder drops**.

## Low latency, Ultra low latency and Balanced

Measured on 2026-12-25 with release builds on a Retroid Pocket 6 (120 Hz screen): HEVC 1080p at 32 Mbps over
Wi-Fi from a Rubylight 8.1.2 host with a Radeon RX 7900 XT, a test animation at the stream's rate, 60 s a run,
two runs each. One round a rate, in the order 8.1.2 (at 120 fps only), low, ultra, balanced and back again.
Shown is when the picture reached the screen (SurfaceFlinger).

| Stream and screen | Frame pacing | Received to shown, median | 95 % | Shown again, a minute | Never seen, a minute |
|---|---|---|---|---|---|
| 120 fps, 120 Hz | Low latency, 8.1.2 (then called Lowest latency) | 21.6 ms | 27.2 ms | 351 | 346 |
| | Low latency | 21.8 ms | 27.5 ms | 358 | 353 |
| | Ultra low latency | 17.4 ms | 21.9 ms | 750 | 747 |
| | Balanced | 25.5 ms | 30.7 ms | 94 | 52 |
| 60 fps, 60 Hz | Low latency | 30.9 ms | 38.7 ms | 184 | 189 |
| | Ultra low latency | 30.7 ms | 38.0 ms | 206 | 211 |
| | Balanced | 37.4 ms | 49.9 ms | 48 | 45 |

At 120 fps Ultra low latency saves 4.4 ms for about twice the uneven pictures. On a 60 Hz screen it hardly
differs from Low latency, which holds a picture there only after repeated conflicts. Balanced has a fifth of
Low latency's uneven pictures at 120 fps for 3.7 ms more, and a quarter at 60 fps for 6.5 ms more.

Single runs differ a lot: at 120 fps Low latency had 452 and 969 uneven pictures, and 1043 and 351 in 8.1.2.
That it is the same mode is shown by a replay instead: the arrivals of 13 recorded runs, played through the
pacing of 8.1.2 and of this version, give the same decision for every picture.

At 60 fps on 120 Hz there are runs with debug builds only, from the day before and with another PC. Low latency
with Fractional V-Sync took 27.2 ms (95 %: 30.9 ms), with 43 pictures a minute shown again and 5 never seen;
Ultra low latency 24.8 ms (30.8 ms), with 72 and 22; Balanced 30.6 ms (35.7 ms), with 46 and 23. While single
packets came 10 to 60 ms late at 120 fps, Balanced was no more even than Low latency there: 567 uneven pictures
a minute against 532.

On Windows and Linux only a replay of recorded arrivals compares them so far, at the display's own rate. In
a composed window Ultra low latency took 3.5 ms less on average at 60 Hz and 1.6 ms at 120 Hz, for 2.4 and
1.6 times the pictures never seen. Shown directly it was 0.2 to 0.3 ms, and under KMS 0.6 to 0.7 ms.

## Balanced on the next free refresh

In the Android app, from a host that takes phase-lock reports and a stream within 2 % of the
panel's rate, **Balanced** gives each frame the next free refresh: 0.10 % of display intervals off
expected at 120 fps on a 120 Hz screen, against 7.73 % without it, for about one refresh more delay
than **Low latency** (25 against 17 ms receive to present, medians).

**Frames shown twice at 120 fps on a 120 Hz screen**
([#291](https://github.com/RamazanKara/Rubylight/issues/291)). Up to 8.1.0 **Balanced** and **Smoothest
video** gave the refresh kept in reserve back after 0.3 seconds although frames still needed it, and
asked the PC to have frames ready right at the moment the screen takes them. A frame that missed it left
the one before up for two refreshes, and soon afterwards another was never seen. Now the reserve stays
while frames need it, and the PC is asked for them 2 ms earlier
([the rule](video-and-latency.md#refresh-rate-and-vrr)). Android names that moment, but of the frames
handed over less than 0.2 ms before it 98 in 100 came a refresh late on the handheld below and 64 in 100
on a phone with Android 17, and still 11 and 16 in 100 of those 0.4 to 0.6 ms before it. Where the
reserve stays, half a millisecond is therefore counted on top.

**Balanced** measured on a Retroid Pocket 6 (Android 13, 120 Hz, **Render through Vulkan** off) with
test builds that have both rules, about 42 s per run in the order 8.1.0, now, now, 8.1.0. In the first
row there was no PC, the app played the frames from a file, and the last run is missing. The last three
rows were measured before the half millisecond was added. The app handed frames from a stock to the
decoder at recorded arrival times, so that every run got the same connection: once without its frames
over 3 ms late (even), once with them, up to 32 ms late (uneven).

| Game, connection | Shown twice a minute, 8.1.0 | Now | Decoder to screen, 8.1.0 | Now |
| --- | --- | --- | --- | --- |
| The stream's rate, even | 55 | 7, 4 | 16.6 ms | 19.3, 19.5 ms |
| The stream's rate, uneven | 108, 125 | 68, 68 | 17.8, 17.8 ms | 20.2, 20.4 ms |
| Twice the stream's rate, uneven | 145, 138 | 82, 78 | 17.0, 17.0 ms | 19.8, 20.1 ms |
| Twice the stream's rate, even | 63, 98 | 4, 3 | 14.6, 14.9 ms | 15.5, 15.5 ms |
| 1.55 times the stream's rate, even | 65, 78 | 7, 6 | 15.2, 15.5 ms | 16.1, 15.8 ms |
| The stream's rate, always 2 ms before the latest moment, even | 94, 118 | 6 (one run) | 15.0, 15.4 ms | 20.5 ms |

On the even connection about as many frames were never seen as were shown twice; on the uneven one 88 to
115 a minute before and 38 to 59 now. The PC can move its capture only for a game faster than the
stream. The frames of a game at the stream's rate drift past the latest moment, and its rows count the
42 s of one such pass, from 3 ms before that moment on. In the last row they were held just before it:
about one frame in 50 came too late there, so the reserve stayed for all of them, for 5 ms. The first
three rows cost 2.5 to 3.1 ms, one pair of five 0.1 ms more than the 3 ms set as the limit before the
runs. The half millisecond alone took the first row's game from 19 and 21 repeats a minute to 9 and 7.

On a screen of 120 Hz or more both modes do all of this, on a slower one **Smoothest video** too and
**Balanced** within a limit. **Smoothest video** was measured there in the same way, on the same
handheld at 60 Hz with a game at the stream's rate of 60 fps and the even connection, the first two rows
without a PC:

| **Smoothest video** at 60 Hz, frames ready | Shown twice a minute, 8.1.0 | 8.1.1 | Decoder to screen, 8.1.0 | 8.1.1 |
| --- | --- | --- | --- | --- |
| One whole pass through the refresh, 60 s | 27 | 8 | 25.5 ms | 26.7 ms |
| Drifting past the latest moment, 42 s | 135, 105 | 1, 1 | 28.4, 28.7 ms | 32.9, 32.8 ms |
| Always 13 ms before it | 1, 3 | 3, 1 | 28.4, 28.3 ms | 28.5, 28.4 ms |
| Always 1.5 ms before it | 210, 219 | 1, 1 | 28.2, 27.0 ms | 33.8, 33.8 ms |

As many frames were never seen as were shown twice. Such a game drifts through the whole refresh again
and again, and most of the time its frames are far from that moment: over the whole pass in the first
row they showed 1.3 ms later than in 8.1.0. While they drift past it, it is 4.5 and 4.0 ms, more than
the 3 ms set as the limit before the runs. The half millisecond alone took that stretch from 22, 16, 24
and 20 repeats a minute to 0, 0, 0 and 3, for 1.5, 0.9, 1.4 and 1.1 ms more; its own limit, 1 ms more in
each pair, was missed in three of four. Both count all the same, because even motion is what this mode
is for. The last two rows were measured without the half millisecond. The last one is no upper limit: in
8.1.0 so many frames were late there that the reserve was mostly in use as well. With fewer late ones it
costs up to one refresh, 16.7 ms at 60 Hz.

After 8.1.1 **Smoothest video** keeps the reserve longer: once two frames needed it less than ten seconds
apart, until none has for ten seconds. In 8.1.1 it went back as soon as frames came well before the latest
moment for three seconds, so on an uneven connection the next late one met no reserve. Same handheld, no
PC, both rules in one test build, 29 to 48 s per run without its first 8 s, one run each:

| **Smoothest video**: arrival times | Shown twice a minute, 8.1.1 | Now | Decoder to screen, 8.1.1 | Now |
| --- | --- | --- | --- | --- |
| 4K stream on a TV stick, 60 fps at 60 Hz | 56 | 46 | 30.6 ms | 40.6 ms |
| Busy Wi-Fi, 60 fps at 60 Hz | 31 | 14 | 25.6 ms | 35.9 ms |
| Busy Wi-Fi, 120 fps at 120 Hz | 85 | 52 | 20.3 ms | 24.4 ms |
| Game at 30 fps in a 60 fps stream, 60 Hz | 27 | 25 | 29.9 ms | 30.1 ms |

What it costs depends on where in the refresh the frames arrive. The same rule fed with the decoder times
of these runs at 20 positions in the refresh gives 8.6, 5.8 and 2.5 ms more on average for the first three
rows, and at no position more repeats than before.

The limit for the third row, set before the run, was 2.1 ms more. It measured 4.1 ms: the limit was missed.
The change was accepted all the same, because this mode is one the user chose for even motion (the
default was **Low latency** then), a connection without late frames pays almost nothing (0.2 ms in the last
row), and on the busy Wi-Fi 55 % fewer frames were shown twice at 60 Hz and 39 % fewer at 120 Hz. With the
TV stick's arrival times it was 18 % on this handheld; the TV stick itself wasn't measured.

A refresh of reserve costs more on a slower screen. There **Balanced** keeps it while frames need it
until it has added 2 ms to each frame in the long run; at a stretch that is about 11 seconds of reserve
at 60 Hz. Then it gives it back after 0.3 seconds until half of what it added is made up for. In one
whole pass through the refresh at 60 Hz, two minutes with a game at the stream's rate, 29 frames a
minute were shown twice without the reserve and 6 with it, for 0.9 ms more. Frames that keep arriving
just before the latest moment use the limit up: by a model of the rule, at 1.5 ms before it, still 269 a
minute are shown twice instead of 319, for 2 ms more. **Balanced** doesn't count the half millisecond
there: at the stream's rate, without the reserve, that took 133 and 101 repeats a minute to 40 and 36
for 2 ms more, over the limit of 1 ms set for it before the run. Asking the PC 2 ms earlier helps it all
the same, in games faster than the stream. The same handheld at 60 Hz, 42 s per run; the first two pairs
of runs in the first row had a PC, in all others the app played the frames from a file. They were
measured without the reserve:

| **Balanced** at 60 Hz: game, connection | Shown twice a minute, 8.1.0 | Now | Decoder to screen, 8.1.0 | Now |
| --- | --- | --- | --- | --- |
| Twice the stream's rate, even | 69, 60, 76, 80 | 1, 4, 6, 7 | 23.2, 22.7, 23.5, 24.1 ms | 23.2, 23.2, 23.2, 23.3 ms |
| 1.55 times the stream's rate, even | 109, 95 | 4, 3 | 25.9, 26.2 ms | 24.3, 24.1 ms |
| Twice the stream's rate, uneven | 102, 82 | 32, 32 | 25.3, 24.6 ms | 25.1, 24.6 ms |
| 1.55 times the stream's rate, uneven | 96, 108 | 26, 35 | 26.8, 30.1 ms | 25.7, 25.8 ms |

## A Shield's display queue

On an NVIDIA Shield the display's own queue held one buffer too many, and input-to-output time rose
by 10 to 12 ms for 45 seconds with nothing behind the held output. A stream a little faster than
the panel filled the display's queue at 45-50 ppm, about 0.05 ms a second, on the Shield captures.
Replayed with a frame of room per drop, which the replay assumes and cannot show, input-to-output above 2 ms lasted 12 to 18 seconds instead of 130, with the drop at about 3.4 ms instead of 8.7, and steady parts dropped nothing.

## Follow PC frame timing on a fixed-refresh panel

Measured on a Retroid Pocket 6 (120 Hz panel), median time from receipt to SurfaceFlinger's present time, two 60-second runs per arm:

| Stream | Off | On | Display jitter p99, off / on |
| --- | --- | --- | --- |
| 90 fps | 17.22 ms | 17.97 ms | 11.2 / 9.2 ms |
| 60 fps | 20.03 ms | 17.97 ms | 8.7 / 8.6 ms |

Present times come from `dumpsys SurfaceFlinger --latency`, not from the moment the client hands a frame over: a frame released at once waits in SurfaceFlinger's queue, while a frame released with a due time does not, so hand-over times would make the scheduler appear about 15 ms later than it is. Absolute values varied between sessions, so compare arms within one session.

## Two Debug settings after the input hand-off

Measured on a Retroid Pocket 6 (120 Hz panel, HEVC 1080p60 20 Mbps, Smoothest pacing, Direct submit and Prioritize stream traffic on, 90 s per leg, order off, on, on, off), receive to release from Nightjar's latency CSV. **Speed up frame hand-off** and **Decoder priority for receiving** were each compared with the other off. The load legs ran 8 busy shell loops on the device; 10 s into each leg the script checked that the loops were running and that the device's CPUs were at least 95 % busy (each check read 100 %, `tools/hw/settings_ab.py`). The hand-off's idle legs came from an earlier build of the same branch, so compare off with on within a row, not idle with load; the priority setting was measured again idle and with a second block of four load legs on a later build of the branch (after the two-thread hint, before the review fixes).

| Setting | Load | Off p50 / p95 ms (each leg) | On p50 / p95 ms (each leg) | Catch-up drops |
| --- | --- | --- | --- | --- |
| Speed up frame hand-off | idle | 2.47 / 4.67, 2.58 / 4.51 | 2.47 / 4.52, 2.54 / 4.60 | Off 0, 0; On 0, 0 |
| Speed up frame hand-off | 8 loops, CPUs ≥ 95 % busy | 1.37 / 3.20, 1.41 / 3.65 | 1.39 / 3.54, 1.39 / 3.28 | Off 0, 0; On 2, 0 |
| Decoder priority for receiving | idle | 2.46 / 4.63, 2.50 / 4.51 | 2.58 / 4.46, 2.61 / 4.63 | Off 0, 0; On 0, 0 |
| Decoder priority for receiving | 8 loops, CPUs ≥ 95 % busy | 1.39 / 3.61, 1.39 / 3.68, 1.33 / 3.27, 1.38 / 3.61 | 1.39 / 3.39, 1.38 / 3.29, 1.37 / 3.34, 1.37 / 3.50 | Off 3, 1, 1, 1; On 0, 2, 1, 0 |

With 8 loops, Decoder priority for receiving had a p95 receive-to-release of 3.29 to 3.50 ms (mean 3.38) against 3.27 to 3.68 ms Off (mean 3.54) over four legs each, with the median unchanged at about 1.38 ms: lower on average, but one Off leg (3.27 ms) beat every On leg. Idle, the arms overlapped (p95 4.46 to 4.63 ms both). Speed up frame hand-off moved neither the median nor the p95 beyond the spread between legs of one arm, idle or under load. Catch-up drops stayed at three or fewer per 90-second leg; with Decoder priority for receiving there were 6 over the four Off load legs and 3 over the four On legs. The hand-off worker (InputSubmit) was handed only one or two units per stream, the start of the stream, so the second submit thread the hint setting adds was in the session but did almost no work; a decoder that stalls would exercise it, and this one never did.

## Speed up frame hand-off at the app's defaults

Measured on 2026-11-26 with a debug build of main (`88fe00458e`): HEVC 1080p60 at 20 Mbps from an isolated test host on this PC over Wi-Fi, Low latency pacing, Decoder priority for receiving, Direct submit and Prioritize stream traffic on (the defaults), 90 s per leg in the order off, on, on, off (`tools/hw/settings_ab.py run --setting submit --defaults`). Receive to release from Nightjar's latency CSV after the first 5 s.

| Device | Load | Off p50 / p95 ms (each leg) | On p50 / p95 ms (each leg) |
| --- | --- | --- | --- |
| Retroid Pocket 6 (120 Hz panel) | idle | 6.21 / 8.39, 6.21 / 9.04 | 6.32 / 8.69, 6.28 / 8.60 |
| Retroid Pocket 6 | 8 busy loops, CPUs 100 % busy | 4.67 / 6.84, 4.69 / 6.94 | 5.43 / 9.60, 4.76 / 7.21 |
| TCL Smart TV Pro (MediaTek MT9689, Android 14, 60 Hz) | idle | 16.77 / 25.56, 16.46 / 23.62 | 15.83 / 19.26, 15.59 / 19.75 |

On the TCL both legs with it on beat both legs without it: about 1 ms off the median and 4 to 6 ms off the 95th percentile, with the decoder's own input to output unchanged (8.04 to 8.16 ms median), so the gain is in the threads that feed and release frames. On the Retroid the arms overlapped idle and under load, apart from one loaded leg with it on (p95 9.60 ms). It is on by default since. One Retroid leg (idle, off) received only 46 frames a second from the host; its median matched the other legs. With the CPUs loaded, the Retroid released frames about 1.5 ms sooner and decoded in 0.9 instead of 1.64 ms (median input to output), whatever the setting: its clocks stay higher under load.

## Keep TV video smooth at the app's defaults

Measured on 2026-11-26 as the section above (same build, defaults and order off, on, on, off, 90 s per leg, Speed up frame hand-off off in both arms), with the setting's dot redrawn ten times a second in the On legs (`settings_ab.py run --setting tv --defaults`). Receive to release from Nightjar's latency CSV after the first 5 s; frames a second as received over the leg.

| Device | Off p50 / p95 ms (each leg) | On p50 / p95 ms (each leg) | Gaps over 25 ms, off / on | Frames a second, off / on |
| --- | --- | --- | --- | --- |
| TCL Smart TV Pro (MediaTek MT9689, Android 14, 60 Hz) | 17.46 / 28.21, 17.10 / 26.57 | 16.18 / 21.53, 16.08 / 20.92 | 353, 292 / 197, 175 | 58.7, 58.6 / 59.8, 59.9 |
| Retroid Pocket 6 (120 Hz panel) | 6.42 / 9.31, 6.43 / 9.22 | 6.19 / 10.14, 6.05 / 9.82 | 155, 128 / 50, 50 | 59.3, 58.0 / 60.0, 59.8 |

On the TCL both legs with the dot beat both legs without it: 1.0 to 1.4 ms off the median, 5 to 7 ms off the 95th percentile, fewer gaps between released frames and nearly every frame received, with the decoder's own input to output 0.2 ms longer (8.28 to 8.35 against 8.10 to 8.15 ms median). On the Retroid the median was 0.3 ms lower and the 95th percentile 0.6 to 0.9 ms higher. Neither device reports when SurfaceFlinger shows a frame here, so the dot's own composition cost is not in these numbers. A first set of TCL legs ran while a Gradle build loaded this PC (41 to 58 frames a second received in both arms) and was set aside; it pointed the same way.

## Zero-dot `SurfaceControl` keepalive at 1 Hz

Measured on 2026-11-26 on the same two devices (`checkbox_submit_hint` on, Low latency pacing, HEVC 20 Mbps over Wi-Fi, 60 s per leg, metrics after 10 s warmup) comparing off against a `1×1` transparent child `SurfaceControl` (`PixelFormat.RGBA_8888`, `PorterDuff.Mode.CLEAR`, `NightjarCompositorKeepalive`) ticked off the UI thread at `1000 ms` (1 Hz) or `100 ms` (10 Hz).

- **TCL Smart TV Pro (MediaTek MT9689, Android 14, 60 Hz panel, `resolution_follows_screen` negotiated `3840x2160` 60 fps)**:
  - Off (`tv=false`, `baseline-off-r1`): `0.0%` `rendered` callbacks (`1077` `render_unobserved`, `0` `rendered`), `r2r p50 / p95 = 13.96 / 18.39 ms`, `669` release gaps `> 25 ms`. (A second baseline leg and `view_black` control leg were interrupted when remote Back input stopped launch before RTSP.)
  - `sc_clear @ 1000 ms` (`sc-clear-1000ms-r1`): **`97.72%` `rendered`** (`1798` `rendered`, `42` `render_unobserved`, `0` low-callback seconds), `NightjarCompositorKeepalive` `1×1` layer present in `dumpsys SurfaceFlinger`, `0` `Plane[0]: hide!!!!` during the stream (`1` on stream stop), `0` `osdDisplayWorkThread` jank warnings, `r2r p50 / p95 = 15.45 / 18.77 ms`, `output_to_render p50 / p95 = 27.42 / 30.91 ms`, `render_ns` inter-frame gap `p50 / p95 / max = 16.67 / 50.02 / 66.70 ms`.
  - `sc_clear @ 100 ms` (`sc-clear-100ms-r1`): **`96.27%` `rendered`** (`1471` `rendered`, `57` `render_unobserved`, `0` low-callback seconds), `0` `osdDisplayWorkThread` jank warnings, `r2r p50 / p95 = 12.10 / 18.23 ms`, `output_to_render p50 / p95 = 23.29 / 33.18 ms`, `render_ns` inter-frame gap `p50 / p95 / max = 16.70 / 50.05 / 233.35 ms`.
- **Retroid Pocket 6 (1080p, 120 Hz panel, alternating `off, on, off, on`)**:
  - Off: `100.0%` `rendered` both legs; `r2r p50 / p95 = 3.83 / 5.58 ms` and `3.64 / 6.33 ms`; `output_to_render p50 / p95 = 0.09 / 0.17 ms` and `0.12 / 0.53 ms`.
  - `sc_clear @ 1000 ms`: `100.0%` `rendered` both legs; `NightjarCompositorKeepalive` layer attached cleanly with 0 errors; `r2r p50 / p95 = 3.64 / 7.25 ms` and `3.07 / 6.28 ms`; `output_to_render p50 / p95 = 0.15 / 0.37 ms` and `0.13 / 0.32 ms` (zero measurable display overhead; host WGC desktop capture rate varied between arms, ~26–31 fps in `off` vs ~57–58 fps in `on`).
- **Retroid Pocket 6 Phase 2 default-off `CompositorWatch` check (2 × 60 s, `tv=false`, `submit=true`)**: `100.0%` `rendered` both legs (`3171` and `2808` post-warmup frames), `r2r p50 / p95 = 4.40 / 6.22 ms` and `4.03 / 6.13 ms`, `ren_gap p50 / p95 / max = 16.68 / 19.99 / 28.15 ms` and `17.96 / 23.74 / 53.32 ms`, with `0` `CompositorWatch` triggers and no `NightjarCompositorKeepalive` layer (remaining 100% dormant even when leg 2 hit 100 upstream `release_ns` gaps over 25 ms). Phase 2 default-off E2E on TCL Smart TV Pro was not run because the TV was in active media playback.

## MediaTek Android TV decoder, pacing and full-range sweep (exploratory debug builds)

Measured on 2026-12-21 with debug APKs (exploratory A/B comparisons within one session, not release-build performance benchmarks) on a TCL Smart TV Pro (MediaTek MT9689 / `mt5896`, Android 14, `armeabi-v7a`, `3840x2160@60 Hz`, Mali-G52) against an isolated Windows Rubylight host running a 60 fps motion probe over Wi-Fi (45 s per leg, first 10 s warmup excluded; Low latency pacing, `checkbox_submit_hint` on, direct `SurfaceView` unless noted).

| Leg | Stream / mode | Decode (`input_to_output`) p50 / p95 ms | `output_to_render` p50 / p95 ms | Render gaps > 33.3 ms | `rendered` CB % | Notes |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| Baseline Auto (`01`, `20`, `31`) | 1080p60 HEVC 20M, `vendor.START.low-latency.enable=1` | 4.68–4.73 / 8.79–10.68 | 22.11–23.62 / 28.40–32.67 | 110–140 | 85.8–89.8% | Codec2 `output.delay=40` |
| Compositor `off` / `sc1` / `sc10` / `view10` | 1080p60 HEVC 20M | 4.64–4.81 / 8.08–12.26 | — / 24.13 / 21.47 / 22.74 | — / 100 / 113 / 179 | 0% / 89.6% / 88.7% / 83.5% | `sc1` ≈ `sc10`; HWUI `view10` adds judder |
| Sync codec (`async_codec=0`) | 1080p60 HEVC 20M | 4.68 / 8.52 | 23.23 / 32.95 | 296 | 75.9% | Async cuts doubled scanouts vs sync |
| Immediate release (`0L` / `bool`) | 1080p60 HEVC 20M | 4.70–5.07 / 9.72–10.06 | 22.97–27.66 / 33.01–33.51 | 180–183 | 81.2–83.0% | Worse scanout cadence than default |
| Fast V-Sync (`NanoPacer`) | 1080p60 HEVC 20M, Auto / MTK Off | 4.79 / 9.50 (Off: 3.32 / 6.20) | 34.71 / 41.90 (Off: 34.24 / 42.30) | 51 (Off: 93) | 99.2% (Off: 96.4%) | Tighter `ren_gap_p95` (`33.3 -> 16.7 ms` in Auto) at ~+12 ms latency |
| **Without `vendor.START.low-latency.enable`** (`11`, `22`, `32`) | 1080p60 HEVC 20M (MTK Off, `priority=0`, and Auto `operating-rate=32767`) | **3.16–3.30 / 6.15–6.33** | 20.49–23.87 / 33.59–34.34 | 136–186 | 82.7–85.4% | Codec2 `output.delay=25`; lower 1080p60 p50 and p95 decode |
| **AV1 baseline vs without `vendor.START.*`** (`13` vs `33`) | 1080p60 AV1 20M (`c2.mtk.av1.decoder`) | 5.96 / 12.13 → **4.31 / 7.61** | 23.31 → 23.83 | 95 → **86** | 89.5% → 89.3% | Lower 1080p60 AV1 p50 and p95 decode |
| **4K60 baseline vs without `vendor.START.*`** (`14` vs `16`, `34`) | 4K60 HEVC 40M | 8.50 / 17.17 → **7.29–7.41 / 17.07–17.49** | 21.81 → 24.43–24.94 | 192 → **105–129** | 81.1% → 84.9–85.6% | `output.delay` 40 → 24; lower p50 decode, p95 unchanged, fewer >33 ms gaps |
| **Full-range SDR immediate vs deferred check** (`12` vs `26`) | 1080p60 HEVC 20M, `checkbox_full_range=true` | 9.04 / 27.25 → **4.75 / 9.30** | 37–40 → **22.80 / 32.19** | 29 / 123 | 91.0% / 87.8% | Stays direct `SurfaceView` with `color-range=1` after 59 ms second `onOutputFormatChanged`; avoids Vulkan fallback |
| `vendor.mtk-codec2.game-mode=1` (`23`, `25`, `29`, `30`) | 1080p60/4K60 HEVC & AV1 | 46.73–66.28 / 68.09–382.69 | 21.61–26.46 | 111–201 | 82.0–92.3% | **Harmful**: driver turns off `vendor.mtk-codec2.low-latency-mode` after ~1 s (`e2e` 82–306 ms) |
| **Final out-of-the-box Auto defaults** (`35`, `36`, `37`) | 1080p60 HEVC / 1080p60 Full-range SDR / 4K60 HEVC 40M (zero debug overrides) | **3.30 / 5.85** · **3.39 / 5.78** · **6.82 / 14.01** | 23.42 · 24.34 · **20.82 / 28.81** | 187 · 143 · **94** | 83.0% · 86.0% · **88.5%** | Clean `low-latency=1, priority=0` (`vendor off (none)`), `output.delay` 24–25, full-range SDR stays direct with `color-range=1` |

Key takeaways applied to defaults (exploratory debug-APK evidence; release-build benchmarks remain to be captured):

- **`vendor.START.low-latency.enable` excluded from `VendorLowLatencyKeys.looksLikeLowLatencySwitch`**: this Tencent START Cloud Gaming hook was matched accidentally by the generic `vendor.*low-latency*.enable` heuristic, inflating `output.delay` from 24–25 to 40. Dropping it lowered exploratory 1080p60 HEVC decode from `4.68–4.73 / 8.79–10.68 ms` to `3.16–3.30 / 6.15–6.33 ms`, 1080p60 AV1 decode from `5.96 / 12.13 ms` to `4.31 / 7.61 ms`, and 4K60 HEVC median decode from `8.50 ms` to `7.29–7.41 ms` (4K60 p95 stayed `17.07–17.49 ms` vs `17.17 ms`, with fewer `> 33.3 ms` render gaps: `192 → 105–129`).
- **Clean MediaTek TV Codec2 default in `Auto`**: when a `c2.mtk.*` decoder declares the TV `vendor.mtk-codec2.*` parameter family without any mobile `vendor.mtk.vdec.low-latency*` parameter, `Auto` now skips the ignored mobile `vendor.mtk.vdec.*` preset, OMX `vdec-lowlatency`, `operating-rate=32767`, and extra declared vendor keys, configuring cleanly with `KEY_LOW_LATENCY=1` and real-time `KEY_PRIORITY=0` (`priority=0` in `Input format`, zero unconfirmed vendor keys, and no unnecessary `restartRecreates`). Explicit `Boost` and `debug.nightjar.mtk_preset` overrides still apply the mobile preset when requested.
- **MediaTek full-range SDR deferral**: `c2.mtk.hevc.decoder` emits a stale `color-range=2` on its initial pre-VUI `onOutputFormatChanged` and updates to `color-range=1` ~59 ms later. Deferring the full-range Vulkan check for 5 decoded frames on MediaTek decoders keeps direct `SurfaceView` output with full-range color instead of falling back to Vulkan.
- **Boost configure fallback ladder**: `c2.mtk.hevc.decoder` rejects `operating-rate=32767` combined with `priority=0` in `configure()`. Boost try 1 now drops `operating-rate=32767` while keeping `KEY_LOW_LATENCY=1` and `KEY_PRIORITY=0` instead of falling through to try 3 without either flag.
- **Never set `vendor.mtk-codec2.game-mode=1` on MediaTek TVs**: the driver drops `vendor.mtk-codec2.low-latency-mode` back to `0` ~1 s into playback.

## Picture stall when the keepalive starts late on a MediaTek TV

Read on 2026-12-24 from the logs of 14 streams (HEVC and Dolby Vision, 1080p60 and 4K, one at 30 fps) on a TCL Smart TV Pro (`merak`, Android 14, debug builds, isolated host). Once the connecting screen is gone the video is the only layer, `OnFrameRendered` stops, and in some streams the display driver's own queue (`HWComposerDisplayHalMiRender::osdDisplayWorkThread: OSD display queue size is N`) grows by about 30 entries a second. The first new layer waits until that queue is worked off, one entry per refresh, and the video with it.

| Queue when the keepalive started | Until the driver showed the layer | Gap on screen at that moment |
| ---: | ---: | ---: |
| 96 | 1.63 s | 1665 ms |
| 60 | 1.04 s | 1060 ms |
| 31 | 0.56 s | 576 ms |
| 0 to 2 (the other 11) | 0.01 to 0.05 s | below 100 ms |

The callbacks stopped 0.6 to 0.8 s into the SDR streams (about 6 s in Dolby Vision), the keepalive came at 6.6 to 6.9 s (9.7 s). In all 14 the queue was still empty half a second after the last frame that got a callback; working callbacks paused for at most 0.21 s apart from one 0.67 s pause at a stream start. TVs with this chip (`mt5896`) therefore keep the layer from the stream's start to its end, so the video is never their only layer.

Run on the same TV on 2026-12-25 (3840x2160 at 60 fps, HEVC SDR, 80 Mbit/s, the app's data cleared before every stream, 11 streams of each kind in mixed order, the first 9 s of each):

| | Layer after 6.6 s, as in 8.1.2 | Without a layer | Layer from the start |
| --- | ---: | ---: | ---: |
| Largest queue in a stream, median (highest) | 7 (60) | 7 (94) | 0 (2) |
| Longest gap in a stream, median (highest) | 117 ms (1033 ms) | 117 ms (167 ms) | 100 ms (183 ms) |
| Streams with a gap above 0.5 s | 3 | 0 | 0 |
| Pictures with a callback, median | 25 % | 0 % | 90 % |

The three long gaps (527, 881 and 1033 ms) came with the late layer, at queues of 29, 52 and 60. The hardware composer took the video itself (`DEVICE`) in every stream, in Dolby Vision too; only the 2x2 pixel layer is drawn by the GPU. From the release of a picture to SurfaceFlinger's latch the layer changed 0.2 ms within the same stream (95 % interval -1.8 to 2.4 ms) and -0.2 ms between streams (-2.6 to 2.1 ms); from there to the display driver it took 2.9 instead of 2.0 ms in two traces each. Without a layer this driver does not report when the video is on the panel, so that time cannot be compared.

The TV's own volume bar one minute into a stream, one run each: without a layer the picture stood still for 3.98 s (queue 263), with the layer from the start the longest gap was 33 ms (queue 0). In the stream with the layer, the stream menu then opened after three minutes with a longest gap of 50 ms. In two further streams the layer came back with the picture after a trip to the home screen, and it stayed on screen over a 2560x1080 picture cropped to fill (queue 0 in both).

**What the layer costs.** A TCL C8K owner timed the video layer with `dumpsys SurfaceFlinger --latency`: 2 to 12 ms from release to screen with the video alone, 16 to 33 ms with any second layer ([moonlight-android issue 1533](https://github.com/moonlight-stream/moonlight-android/issues/1533#issuecomment-5541016503)). We could not time the first case ourselves. A TV whose reports stop gets the layer from the watch after about six seconds anyway, so there the start costs nothing more. That is why only TVs seen to stop reporting have it from the start: `mt5896`, and since 2026-12-31 `mtktv`, the name newer MediaTek TVs of several makers report. A Hisense with that name lost its reports in 7 of 8 streams, had them back within a second of the late layer, and was smooth in one stream and uneven in the next ([nightjar#379](https://github.com/RamazanKara/nightjar/issues/379)). The change has not been timed on such a TV yet.
