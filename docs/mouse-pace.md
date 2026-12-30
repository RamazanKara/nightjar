# Mouse motion at the mouse's pace, input during the present (desktop)

[Nightjar docs](index.md) › [Engineering notes](index.md#engineering-notes)

A captured mouse (relative mode) sends its motion from SDL's raw input thread as each report
arrives (`protocol/desktop-media/src/stream/direct_motion.rs`), and streams on Wi-Fi put the adapter in
Windows' media streaming mode (`protocol/desktop-media/src/stream/wlan.rs`). Android already does both: it asks for unbuffered
input dispatch and holds a low-latency Wi-Fi lock. On Linux, SDL's X11, Wayland and KMSDRM backends
push mouse events on the main thread while it pumps events; during the present a thread of
Nightjar's own reads them ([below](#linux-reading-the-devices-during-the-present)).

Keys, clicks, wheel turns and controllers leave the same filter while V-Sync holds the main loop
in the present ([below](#keys-clicks-and-controllers)), on Windows and on Linux. On a Mac the main
thread reads keys, clicks, scrolling and the pointer in its waits before Metal's present
([below](#macos-reading-the-applications-queue-before-metals-present)).

## Why

The main loop takes SDL's events once per pass, and with V-Sync a pass waits in the present for
most of a refresh. On a laptop with a 120 Hz screen a 1000 Hz mouse reached the PC about
120 times a second, phase-locked to the refresh, 5 to 12 ms apart in turn: a steady swipe moved the
PC's pointer in uneven steps. The client's network thread was not the cause; the loopback test
`unbatched_mouse_motion_reaches_the_host_at_the_mouse_pace` sends 1 kHz moves from another thread
and, on an idle machine, sees them leave about 1 ms apart (a busy one merges some, as it should;
the laptop measurement below is the check for the real path).

## How

An SDL event filter runs on the thread that pushes the event. For captured, relative, focused
motion it scales the move (mouse speed, fractions carried over), queues it on the session's input
queue (`Session::input_handle`) and drops the event. A click or wheel turn the main loop sends
holds later motion back while it waits there, so motion never overtakes a click.
Touch and pen (with touch on) and the touchpad's pointer moves while touchpad contacts go to the PC
stay on the main loop, which already handles them.

The once-per-refresh pace used to merge a 4 or 8 kHz mouse's reports; now the input queue does:
relative motion leaves at most once per 0.5 ms after the last packet (`FAST_MOUSE_FLOOR`) even
with "Instant mouse and pen input", instead of one packet per report, which on Wi-Fi would take
airtime from the video. A 1 ms floor (Moonlight's batching interval) was tried first and measured
worse at 1 kHz: the floor counts from the send, which jitters, and Windows rounds the control
thread's wait up to a whole millisecond, so a report a little early waited a millisecond (959
packets/s, gap p90 1.6 ms against about 1100/s and 1.04 ms).

`NIGHTJAR_DIRECT_MOTION=0` keeps all input on the main loop, `NIGHTJAR_DIRECT_INPUT=0` keeps keys,
clicks and controllers there (motion still leaves from the filter), and `NIGHTJAR_WLAN_STREAMING=0`
leaves the Wi-Fi mode alone, for measurements only. `NIGHTJAR_DIRECT_INPUT=0` is not 8.0.1's behavior:
it also switches off the thread that sends controllers, which 8.0.1 had, so they wait for V-Sync too.
The log ends each stream with
`mouse moves: N sent as they arrived, M through the main loop` and
`keys, clicks and controller events: N sent during the present`.

## Keys, clicks and controllers

The main loop reads keys, clicks and controllers between presents. With V-Sync (the default on a
fixed-refresh display) the present waits for most of a refresh, so a key press or button could wait
up to a refresh before the loop read it, and SDL read the controllers only when the loop pumped
events, once per refresh.

While V-Sync holds the loop in the present it changes nothing, so it lends the filter what it
decides with for that time (`DirectMotion::presenting`, `DirectMotion::lend`): whether keys are the
PC's (captured, focused, menu hidden) and the settings that map them, whether clicks are (the same
with nothing of Nightjar's under the pointer), whether controllers send, and its controllers
themselves. Meanwhile a
thread calls `SDL_UpdateJoysticks` every millisecond, as SDL does while the loop waits for events,
so controller events go through the filter on that thread; `Gamepads::handle` turns them into what
the PC gets, the same code the loop runs. Clicks of a captured mouse already come from SDL's raw
input thread. While "Send system keys" grabs the keyboard, keys come from the thread of the
keyboard hook (`system_keys.rs`). SDL's raw keyboard input stays off: with it the hook sees no key
(nightjar#71), and without the grab it reports the second key of Windows' own shortcuts (Tab of
Alt+Tab, D of Win+D), which Windows keeps from the window, so the PC would get it too. Without the
grab keys come through the window, on the main thread
([below](#windows-reading-the-window-in-the-loops-own-waits)).

- No double sends: a key, click or wheel turn the filter sent still reaches the loop, marked, so the
  loop keeps track of held keys and buttons (to let them go when focus leaves) and sends nothing. A
  controller event the filter applied goes no further, unless it asks for something (a quit or menu
  chord, the controller mouse switch): then the loop does that and nothing else.
- Order: whatever the loop sends or decides on itself holds back the keys, clicks and controller
  events after it (a stream shortcut, a key from before the present, a new controller, a chord's
  action), so Shift held before the present still reaches the PC before a click during it, and a
  button after a menu chord goes to the menu. Motion only waits for clicks, as before.
- The UI is unchanged: outside the present, and with the menu open, everything goes through the
  loop; stream shortcuts, F12, Escape and B in the menu, holding Guide and the quit combo work as
  they did.
- Desktop pointer (absolute) mode: the loop also lends where the picture is, and the filter sends
  each move as a position before the click that follows it. A move the loop has not sent yet holds
  later positions and clicks back. The filter leaves the pointer alone while something of
  Nightjar's can be under it (the launch curtain, the on-screen keyboard, the wheel, the agent
  banner, the floating button), while a warp's own motion is still to come, and while the next
  motion switches automatic mouse mode to relative input: those are the loop's decisions. Automatic
  mode learns of the positions sent before it reads the PC's next cursor state, which may answer
  them.
- Locks: the filter may run under SDL's joystick lock, so it only tries the lent state's lock and
  leaves the event to the loop when it is taken (while the loop draws with its controllers).

The time from input to the network has not been measured yet.

### Windows: reading the window in the loop's own waits

Windows hands a window's messages to the thread that made it. Keys without the grab and the desktop
pointer's moves and clicks come that way, so they waited for the main loop. Most of the time V-Sync
holds the loop, Nightjar waits by itself: for the scan, for a picture's turn, and between two tries
of a present that does not wait. `direct_motion/waits.rs` makes these waits read the window's input
(`MsgWaitForMultipleObjectsEx` on a high-resolution timer); SDL makes events of it and the filter
sends them, on the main thread. A present that would wait inside DXGI (Smoothest, or Balanced after
many refused presents) then tries again like the others (`present::ReadingWait`), for up to three
refreshes; after three presents in a row that were refused all that time the stream goes back to
DXGI's own wait and the log says so.

- Only while such input can come: with the grab and a captured mouse nothing changes, neither the
  waits nor the presents.
- Keys and the pointer's messages only, from the front of the queue. The first other message (a
  click on the window's frame, Alt+Space, a pen) ends the reading for this wait, so nothing is
  overtaken and no move or resize loop starts inside the present.
- Messages other threads send, a focus change among them, wait for the main loop as before. The keys
  read before one were pressed before it.

By calculation such a key or click waited up to a refresh before (16.7 ms at 60 Hz, 8.3 ms on
average); it has not been measured.

### Moving a window on Windows

Windows runs its own message loop during a drag, resize or system menu. While SDL is
getting an event, Nightjar lets that loop send keyboard, mouse and controller input
through the usual filter, including the key releases SDL sends on entry. Its timer and size
changes can draw a picture at most once every 10 ms. Statistics and notices stay visible
at their last values. On release the newest picture starts the normal pacing again.
There is no second input pump. The outer loop handles close,
device recovery and dialogs. A curtain, interactive overlay, menu or split view keeps
its last complete frame until the move ends.

### Linux: reading the devices during the present

SDL reads the keyboard and the mouse only in `SDL_PumpEvents`, on the main thread. Nightjar builds
SDL itself on Linux, and `protocol/vendor/sdl3-src/patches/input-thread.patch` adds functions to it that let
another thread wait for the devices and hand their events to the filter while the main thread waits
in the present. `direct_motion/input_thread.rs` opens them once the rules are lent and closes them
before the loop takes the rules back, so one thread at a time reads. An SDL without the patch logs
that keys, clicks and motion wait out V-Sync, and nothing else changes.

- Wayland: the seat's keyboard and pointer objects move to a queue of their own and back, each at
  one point of the event stream. They only move while the main queue is empty: an event that waits
  there (a focus change, a configure) is the main loop's, and what comes after it stays behind it.
- X11: the thread takes key, button and motion events from the front of the queue and stops at the
  first other one. SDL's connection is shared, so the thread also looks once a millisecond.
- KMSDRM: evdev is read on the thread; a VT switch waits for the main thread.
- Handlers that change focus, a grab, the cursor or the keymap park the thread until the main
  thread is back.

By calculation a key, click or move waited up to a refresh before (16.7 ms at 60 Hz, 8.3 ms on
average); it has not been measured on a device.

When a new picture is waiting for the Wayland desktop to confirm the previous one,
the main thread waits for the display socket or a worker's wake signal. The input
thread has already handed the devices back. Reading the socket queues input for
SDL and the answer for Nightjar, each on its usual queue. A controller poll or a
missing answer still has a deadline. An interrupted wait cancels the prepared
read before SDL takes over again.

### macOS: reading the application's queue before Metal's present

macOS gives the main thread every key, click and scroll, and a captured mouse's moves too unless
GameController reports them. The main thread slept through its waits before a Metal present
(`protocol/desktop-media/src/stream/macos_metal_present/present.rs`), so that input stayed in the
application's queue until the main loop ran again. While the loop has lent its rules, `delay_ns` in
`protocol/desktop-media/src/stream/direct_motion/waits.rs` now reads the queue in these waits.

For a wait of `ns` it looks at the front of the queue with `nextEventMatchingMask:`, `dequeue: false`
and an `untilDate:` of `ns - 0.5 ms` from the start of the wait. If the event is input of the stream's
window, it takes the event out, checks it again and hands it to `sendEvent:`. SDL makes its event of it
and the filter sends that, on the main thread. Then it looks again until the time is up.

- The run loop runs in a private mode, `NightjarPresentWait`. Timers, the main queue's blocks, the
  display link and Core Animation run in the usual modes and so stay out of the present.
- It takes keys, and with them clicks, scrolling, pointer motion and drags. While touchpad contacts go
  to the PC, the pointer's events stay with the main loop.
- Trackpad gestures and system events such as media keys stay in the queue for the main loop. Input
  behind them may pass them.
- Any other event ends the reading for this wait, and the main loop handles it: a focus change, another
  window's event, a key press that may be a menu's shortcut (with Command or Globe) or a click on the
  window's frame. While a text field has the keyboard, nothing is read.
- The last 0.5 ms are a plain sleep. AppKit and SDL need time for an event that comes late, and that must
  not hold the present up. A wait of 0.5 ms or less only sleeps.
- These waits read no controllers: their input doesn't come through this queue.

### The last wait before a picture

The main loop's own last wait before a due picture, up to 1.5 ms, lends the keys, clicks and pointer in the
same way (`Streaming::delay_lending` in `protocol/desktop-media/src/stream/render.rs`). Controllers stay
with the loop there. A wait under 0.1 ms, or of 0.5 ms or less on a Mac, is a plain sleep.

## Measured

2026-10-31 and 11-01, a laptop on Wi-Fi 6E and AC power streaming the desktop from a Windows PC
with V-Sync on and the latency frame pacing. A script moved the mouse 2 px every 1 ms for 25 s
(1000 Hz, direction flipping every 500 ms; the 8 kHz rows 1 px every 125 us, flipping every 100 ms);
the PC's pointer was sampled at the PC and the laptop's uplink captured with pktmon. One value per
run.

| arm | PC pointer updates/s | gap p90 | per-frame motion CV | laptop packets/s (gap p90) |
|---|---|---|---|---|
| before | 185 | 13.6 ms | 0.94 | 553 (4.8 ms) |
| Wi-Fi mode only | 126 | 16.9 ms | 1.01 | 504 (5.7 ms) |
| direct motion only, no floor | 90, 402 | stalls to 90 ms, 5.9 ms | –, 0.62 | 1097, 1106 (1.04 ms) |
| both, no floor | 682, 511, 576 | 2.9, 4.0, 3.5 ms | 0.30, 0.49, 0.41 | 1109 to 1143 (1.04 ms) |
| both, 1 ms floor | 77 | stalls to 110 ms | – | 959 (1.6 ms) |
| both, 0.5 ms floor (shipped) | 817, 657 | 2.1, 3.3 ms | 0.22, 0.26 | 1067, 1117 (1.03 ms) |
| 8 kHz, both, 1 ms floor | 277 | 9.2 ms | 0.82 | 1188 (1.1 ms) |
| 8 kHz, both, 0.5 ms floor | 913 | 2.2 ms | 0.41 | 1952 (0.63 ms) |

Every arm delivered the full distance. With direct motion the laptop sends one packet per
millisecond (an 8 kHz mouse about one per 0.5 ms), and in no run did its uplink have a gap over
20 ms. What the PC receives depends on the link: in 2 of 9 direct-motion runs (one with the Wi-Fi
mode, one without) the Wi-Fi delivered the input in clumps 50 to 110 ms apart while the PC was idle,
so a bad Wi-Fi moment still shows. With direct motion, runs with the Wi-Fi mode reached 817, 682,
657, 576, 511 and 77 updates/s, runs without it 90 and 402; alone it changes nothing while motion
still leaves once per refresh.
