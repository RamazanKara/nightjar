# Real VRR

[Nightjar docs](index.md) › [Picture and smoothness](index.md#picture-and-smoothness)

With **Variable refresh rate** on, the screen refreshes whenever Nightjar shows a frame. Shown the
moment each one is decoded, frames reach the screen in the network's rhythm, not the game's: a game
running a steady 90 fps can arrive 8, 14, 9 and 13 ms apart, because packets never arrive perfectly
evenly. **Real VRR** shows each frame at the moment the game presented it on the PC, plus a short,
steady delay, so the screen refreshes in step with the game.

- **Nearly every frame on the game's rhythm** on a clean link, for a delay of a millisecond or two
  (PyroWave, HEVC and AV1 alike), where frames shown on arrival miss it far more often.
- **Built for Wi-Fi too.** The delay follows the connection: it covers the frames that arrive
  together, a frame much later than the rest is shown when it is ready, and the frames behind a
  late one keep the game's spacing. Over Wi-Fi most frame gaps keep their timestamps for a few
  milliseconds of delay, where frames shown on arrival lose most of them.
- **On by default** whenever Variable refresh rate is on.

## Turning it on or off

Real VRR is enabled automatically whenever **Variable refresh rate** is **On** in **Settings → Display & image** on
Android and the desktop:

- **Off:** the screen keeps a fixed refresh, and Frame pacing applies.
- **On:** Real VRR. Each frame is shown at the game's timing, and whole ([whole frames](#tear-free-vrr-on-windows)).

Legacy settings files with `present_at_host_times` or `vrr_tear_free` continue to parse cleanly, while VRR now uses a single On/Off switch (`vrr` / `checkbox_vrr`).

What it needs:

- **Windows and Linux:** a display with G-Sync, FreeSync or HDMI VRR turned on, so that Variable
  refresh rate applies. If the display turns out not to refresh when a frame is presented, Nightjar
  waits for the refresh instead, as without VRR, and the overlay says so.
- **Android:** Variable refresh rate. On a screen with adaptive refresh (ARR, Android 16) the
  screen follows the frames; on any other the frames keep the game's times on its refresh grid.
- **macOS:** an Adaptive-Sync display with a variable refresh rate chosen in System Settings, and the
  stream in **Own Space**. There it stays on while you work on another display. macOS draws a
  Borderless stream with the rest of the desktop, on the display's own refreshes. No call says
  whether macOS then follows the stream, so Nightjar looks at the
  times Metal shows its pictures at: a display that rounds them up to its own refreshes gets V-Sync
  after a few seconds, and the overlay and the log say so. It looks only while the stream is in
  fullscreen and visible, and starts anew after another Space or app. A stream at the display's own
  rate shows the difference only when a picture comes late, so until the first answer up to six
  pictures go about a millisecond later, a few seconds after the start. If they say nothing, Real VRR
  stays on. Around Mission Control macOS may draw the stream with the desktop for a while; once
  pictures show between two whole refreshes again, Real VRR comes back. ProMotion refreshes in fixed
  steps, which would make an even stream uneven, so it keeps V-Sync. The environment variable
  `NIGHTJAR_MAC_VRR=0` turns Real VRR off there, `1` turns it on for ProMotion too and skips the check.
- **A PC:** any Moonlight-compatible host sends a timestamp with every frame, and Real VRR follows
  it. Rubylight stamps each frame with the moment the game presented it; other hosts' stamps follow
  the game as closely as their capture does.

With Variable refresh rate off, two choices that are not the default show each frame on the refresh
nearest its time on the PC: on Windows and Linux the **Balanced** frame pacing, for a stream at the
screen's own rate, and on Android the **Follow PC frame timing** release method. See
[refresh rate and VRR](video-and-latency.md#refresh-rate-and-vrr).

<a id="tear-free-vrr-on-windows"></a>
## Whole frames

A VRR screen starts drawing a frame the moment it is presented and needs one refresh to draw it
(4.2 ms at 240 Hz). A frame presented while the screen is still drawing the last one is torn: the
part of the screen not yet drawn shows the new frame, the rest shows it only on the next refresh.
That happens when two frames arrive close together, and often below the screen's range, where the
graphics driver repeats the last frame by itself.

With Variable refresh rate **On**, a frame that arrives while the screen is drawing waits for it
to finish, at most one refresh, and is then shown whole. With **Fastest** it is shown at once,
with tearing. The steady delay is the same with both. How the wait is done depends on the system:

- **Windows:** before each frame Nightjar reads where the screen is in its drawing, and holds a
  frame until the drawing has finished. A frame that follows another closely is also held until
  that one has reached the screen. A frame whose wait for a scan under way would cost the next
  frame its turn is handed to the swap chain instead: Nightjar presents it with sync interval 1,
  and the swap chain shows it whole at the next refresh, so the wait ends there rather than a
  landing later. Some screens do not always start drawing when a frame reaches them, so where the
  screen is says too little there. When Nightjar sees that at the start of a stream, it hands the
  wait to Windows instead (V-Sync under VRR): a frame that meets the screen
  idle goes out at once, one that arrives while it draws waits for that refresh to end. That
  holds for the rest of the stream and for later streams to the same screen in this run, and
  after Nightjar starts again: the screen is kept by its monitor's device interface path, not the
  output it is plugged into, in the desktop config (`scan_untrusted.json`), so another monitor on
  that output does not inherit V-Sync. The overlay's Pacing line says "tear-free with V-Sync". It
  costs delay now and then: measured on a 240 Hz VRR monitor at 60 fps against showing every
  frame at once, the 95th percentile from present to screen went from 1.2 to 8.3 ms.
  The setting **Whole frames under VRR** in Display & image keeps Nightjar's wait or uses Windows
  V-Sync from the start, for a screen either way; choosing Nightjar's wait forgets a screen kept
  this way, so Automatic learns afresh.
- **Linux, drawing straight to the display** (KMS, without a desktop): Nightjar hands each picture
  to the display in step with it. A picture handed over during a refresh is taken when that
  refresh ends, and starts the next one. Up to Nightjar 5.3.0 every VRR stream there was shown at
  once, with tearing. The log's `kms:` lines say which of the two a stream does and, at its end,
  how long the hand-overs took. It has not been measured on a screen: if you try it, tell us what
  you see.
- **Linux on a Wayland desktop:** the compositor shows whole frames. Fastest presents with tearing
  where the compositor allows it. Up to Nightjar 5.3.0, V-Sync off decided that; its switch is
  hidden while Variable refresh rate is on. Where the desktop draws the window into its own picture,
  KDE's compositor can throw frames away that ask for tearing: on one 120 Hz HDR screen a third of
  them never reached it. Nightjar reads what the compositor reports for each frame. Once it has thrown
  frames away ten times within 200, with nothing newer to take their place, the stream goes on without
  tearing, in whole frames, until it ends. In split screen that holds for both streams, as they share
  the window. At 60 fps it takes about half a second when a third is lost, about three seconds when one in
  twenty is, and minutes when it is two or three in a hundred. The log then says `the compositor never
  showed … pictures presented with tearing`. Where the window goes straight to the screen, tearing
  stays.
- **Linux under gamescope or X11:** frames are presented at once with both choices. gamescope
  shows them whole unless Steam's **Allow tearing** is on.
- **Android and macOS:** the system shows whole frames with both choices.

## How it works

**On the PC.** For a VRR stream to a virtual display, Rubylight runs that display at 1000 Hz
(unless its **Virtual display refresh rate** is Off), so each frame is captured the moment the game
draws it rather than on the next refresh of a 120 Hz display. With automatic capture it uses
Windows Graphics Capture and
stamps each frame with the moment the game called present, which it reads from DXGI's event
trace; where that trace is not available, it uses the time Windows composed the frame. That stamp
is the frame's RTP timestamp, so nothing in the stream changes for other clients.

**In Nightjar.** For every frame, Nightjar compares when the frame was ready to show with its time
on the PC. It needs no shared clock: the offset between the two clocks is the same for every frame,
so it cancels out, and slow drift is followed as it goes. How late the last 128 frames were sets the
delay, and each frame is shown at its PC time plus that delay. It works like a jitter buffer that is
measured in milliseconds instead of frames.

Three rules size that delay:

- **It covers the frames that arrive together, not the stragglers.** Sorted by lateness, most frames
  lie within a millisecond or two of each other and a few trail far behind. The delay stops at that
  knee: where waiting 2 ms longer would bring in fewer than 7% of the frames (and never past the
  97th percentile), plus 0.5 ms for the present call itself. Jitter without a tail is covered
  whole; behind a long tail the delay stays near the typical frame, and a frame later than the
  delay is shown when it is ready.
- **A late frame takes the ones behind it along.** Late frames come in bursts: in the Wi-Fi
  recordings the frame after a late one was late 33 to 43% of the time, against 11 to 17% of all
  frames. A frame later than the delay raises the delay to its own lateness at once, at most 6 ms
  above the typical frame, and the delay falls back with a time constant of 0.1 s. One gap is
  longer; the frames behind it keep the game's spacing instead of each jumping on its own.
- **The screen's limit is respected.** Two frames are never shown closer together than the
  display's fastest refresh, and a frame is pushed back by at most one refresh for it.

**Below the screen's range.** A VRR screen waits only so long for a frame: the longest interval
of its range. Then the graphics driver shows the old picture again (low frame rate compensation),
which takes as long as a refresh at the screen's top rate, and a frame that arrives meanwhile tears
or waits. On a Wayland desktop Nightjar shows the old picture again itself, a little earlier, so that
refresh is over when the next frame comes. It does so without tearing, for frames that come evenly and
about as far apart as the screen waits (45 to 65 fps on a screen whose range begins at 48 Hz).

On Wayland with PC frame times, Nightjar checks the next frame's first packet when planning a
repeat and again when it wakes to send one. If the two frame numbers are consecutive, their
90 kHz RTP timestamps tell how far apart the PC made them. Nightjar skips the repeat if the
next frame would have too little room to follow it. It never waits for a packet. Without a usable
timestamp it keeps the estimate from recent frames.

An early frame may still have to wait for the repeat. Nightjar measures how long frames wait with
repeats and without, about two seconds each, and keeps the better way for a minute. The rhythm
before a frame arrives determines whether its wait counts, even if the frame breaks that rhythm.
If long waits end the first half early and repeats still win, Nightjar checks the result once more.
A sustained change of frame rate or a pause can start the trial over. The final pacing line counts
repeats confirmed by Wayland and lists requests, discards and unanswered requests separately.
More wake-ups and presents also use a little more power.

Below that range Nightjar leaves repeats to the driver and compositor on Wayland.

On Windows Nightjar shows the old picture again itself at every frame rate below the screen's range,
with **On**. It reads from the screen's scan line how long the screen really waits. The next frame's
first packet also tells it to repeat sooner, so that refresh is over when the frame comes, or not at
all. It has no Wayland feedback or wait trial, and its log counts successful submissions. **Fastest**,
frame generation and split screen leave the repeats to the graphics driver.

A Mac's display has no scan line to read but tells its range, and Nightjar repeats by that. The next
frame's first packet counts here too. Repeats matter most on a still desktop, which the PC sends again
48 times a second: on a display whose lowest rate is 48 Hz too, the display's own refreshes kept
crossing those pictures, and the screen could flicker.

A quiet Mac lets its processor doze between two pictures, and they then reach the display unevenly.
On Apple silicon with Variable refresh rate on, **Settings → Display & image → Steadier frames on a
variable refresh display** (off by default) keeps one core lightly awake while Real VRR pictures are
shown, which Activity Monitor shows as a busy core. It rests on battery, when the Mac is hot, and
when the stream stops presenting.

On the desktop, the overlay's **Pacing** line reads **VRR, PC frame times**, with the average hold,
and how many frames came later than the delay. On Android the decoder line of a PyroWave stream ends in **PC frame times**.

## Was it the game or the way to the screen?

On Windows and on a Wayland desktop, Nightjar compares when the screen showed each frame with the PC's
timestamps and writes one line to its log when a stream ends, `evenness:`. A problem report made
during a stream has the same line, with the figures so far. It holds two things:

- **How far the screen was off the PC's timing** from frame to frame: the median, the 95th and 99th
  percentile, and the share that was off by more than half a refresh. The timestamp is the moment the
  game presented the frame, so this is all that came after the game: the PC's capture, encoding and
  sending, the network, the decoder, the delay and the desktop with its screen.
- **How long the game took from frame to frame,** by the same timestamps and with the same
  percentiles. On a VRR screen that states its range, it also gives the share of these intervals that
  was longer than the screen can wait. The graphics driver repeats a frame there, however evenly the
  frames arrive.

Large figures in the first and small ones in the second mean that the game ran evenly and something
after it did not: the PC's own work on the frames, the network or this device. The line does not say
which. The other way round, the game itself was uneven. A frame the screen never showed is in neither:
the `presentation:` line counts those as discarded. An interval of the game's over 100 ms, such as a
loading screen, is counted as a pause. When the window moves to another screen the figures start over,
and the line begins with `since the window came to this screen`.

A Wayland desktop reports the time of each frame itself. Windows does not, so the line names what it
goes by:

- **The scan line,** on a VRR screen that Nightjar has seen follow its frames: the first time the screen
  started drawing after a frame was handed over. The line also counts the frames for which it never
  started before the next one came. A torn frame was seen earlier than that, in the part of the screen
  still being drawn when it came. So **Fastest**, which lets frames tear, looks less even in these
  figures than it was.
- **DXGI's statistics,** with V-Sync at about the screen's own frame rate, where Nightjar reads them
  anyway: the refresh Windows counted for the frame.
- **The present calls** in every other case, for example while another window has the focus. The line then
  begins with "Windows did not tell when the screen showed the pictures": the figures say how evenly
  Nightjar handed the frames over, not how evenly they appeared.

## Measured

A test animation at an uneven, game-like frame rate, streamed at 1080p and 120 fps, keeps far more
of its frames on the game's rhythm with Real VRR than shown on arrival, on the same PC and over
Wi-Fi, for a delay of a few milliseconds; on Windows, whole frames all but end tearing. The
method, the tables and the replays are in [Measurements: Real VRR](measurements.md#real-vrr).

## Limits

- **It adds delay:** a millisecond or two on a clean link and a few milliseconds over Wi-Fi
  ([measured](measurements.md#real-vrr)). That is the price of the steady rhythm.
- **Over Wi-Fi some frames stay off the rhythm.** A frame later than the delay is shown when it is
  ready, and one more than 6 ms later than the typical frame raises the delay no further: some
  frame gaps stay more than 1 ms off their timestamps.
- **Below the screen's range the graphics driver repeats pictures,** and a frame that arrives
  during such a refresh waits for it to end with **On**, or tears with **Fastest**. On a Wayland
  desktop with **On**, Nightjar's own repeats avoid most of that for even frames just around the lower end
  of the range, and on Windows for uneven ones too ([measured](measurements.md#below-the-screens-range),
  [details](../protocol/desktop/README.md)).
- **Frames are shown on arrival** on Windows when **Sharper colored text** streams packed full
  chroma, which it does when the codec's own 4:4:4 is not available on the device or the PC.
- **PyroWave on Android** follows Real VRR on a screen with adaptive refresh. It has not been
  measured on such a screen.
- The rhythm can only be as even as the PC's timestamps. With Rubylight and automatic capture they
  are the game's own present times; a capture method other than Windows Graphics Capture stamps the
  time each frame was captured.
