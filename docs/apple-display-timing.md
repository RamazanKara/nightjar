# Display timing on macOS, iOS and tvOS

[Nightjar docs](index.md) › [Engineering notes](index.md#engineering-notes)

How Nightjar decides when a picture goes to an Apple display with V-Sync on. The figures on this page are calculated: `stream/macos_metal_present/tests.rs` builds a model of a display around the real decision code.

## One picture in front of the display

A `CAMetalLayer` queues up to three drawables. At a stream rate equal to the refresh rate no refresh is ever spare, so a picture that once waits behind another makes every later one wait too.

Nightjar works out which refresh takes a picture (`OneWaiting`). The refresh times come from the display link of the stream's window. Until the display has taken the last picture, the next one could at best queue up behind it:

- With **Low latency** at or above the display's rate, the next picture waits for its turn if the last one is shown within 5 ms. Otherwise it gives way to the picture after it, as on Windows and X11.
- Any other present waits its turn.
- **Balanced** lets two pictures wait instead of one. **Smoothest video** and the FPS limit keep Metal's queue.

Nightjar checks the turn after upload, before drawing the picture and the overlay. It allows 1.5 ms for drawing. If the last draw took longer or the picture could still make it, Nightjar decides after the Metal flush. If the desktop stops changing, the last skipped picture is still available to draw, including a fresh MetalFX pass. A generated picture past its deadline can also skip the draw.

It does not use two drawables instead of three: that queue is shorter but never drains.

## Trying Real VRR again on a Mac

A hitch can make the times Metal reports look like a fixed refresh rate. Missing times can have the same effect. On a screen that offers a variable rate, Nightjar uses the existing display check to try again after ten seconds. It forgets the earlier samples before judging the new ones. If the screen still behaves like a fixed one, automatic retries stop. Leaving full screen and returning gives it another try. A screen that offers only fixed rates keeps its original timing.

## How early a display needs a picture

Apple documents no such time, and [some systems show each picture a whole refresh later](https://developer.apple.com/forums/thread/780668). So Nightjar starts with 3 ms (`PRESENT_LEAD_US`) and learns the rest (`Lead`) from [`presentedTime`](https://developer.apple.com/documentation/metal/mtldrawable/presentedtime), which Metal tells through a presented handler on each drawable. SDL makes the drawables, so its Metal renderers hand each one to Nightjar first (`metal-command-queue.patch`).

- A picture that comes a refresh late with nothing shown just before it needed more time. Two of them make the time longer.
- One that comes late right behind another waited in a queue. Three in a row correct what Nightjar knows of the queue, and it drains.
- Six that come earlier than expected make the time shorter, if they took clearly less than the known time. Otherwise fewer pictures waited than supposed, and the time stays.
- Near a whole refresh (above 80 % of one), a refresh more is supposed once. A display that needs 6 ms at 120 Hz is below that. Phase lock asks for pictures at most 9/10 of a refresh early.

In the model, displays that need a picture 0.5 to 9 ms before a refresh, and 0 to 2 refreshes more, all settle within two seconds.

## Uneven arrival

The queue also hid uneven arrival. When pictures give way in three of ten seconds, the reserve grows a step (`Depth`):

1. The phase lock asks a Rubylight PC for pictures a quarter of a refresh earlier: 4 ms at 60 Hz, 2 ms at 120 Hz.
2. Two pictures may wait, as with Balanced. In the model of very uneven Wi-Fi at 60 Hz this takes 9 jumps a minute down to 4, for 4 ms more delay.

In the first five seconds on a display, each time Nightjar learns how early it needs a picture, it forgets the pictures that gave way before and takes the reserve they caused back. They gave way for the wrong guess, not for the network.

After 30 even seconds it shrinks a step. If that was too early, it waits twice as long the next time.

## When it goes back to Metal's queue

- On macOS 13, which has no such display link, and while a window is not on screen.
- When far fewer pictures reach the display than came, over five seconds: the refresh times cannot be right then.

`nightjar.log` says in lines beginning with `nightjar: Apple display timing:` which way ran, what was learned and each change of the reserve. `NIGHTJAR_PRESENT_SKIP=0` turns all of it off.

## Aim of the phase lock

With a Rubylight PC that times pictures to the screen, they are aimed at 5.0 ms before the refresh at 120 Hz and 7.2 ms at 60 Hz (`deadline_before_refresh`), also when the display has refreshes to spare, and earlier where the display needs it.

## When the window is hidden

Nightjar pauses the stream’s display link when the window stops drawing because it is hidden or minimized, and when iOS or tvOS puts the app in the background. The first draw on return can use SDL immediately, before the next display timestamp arrives. While the window is visible the link keeps its full rate, even on a still desktop. On a 120 Hz screen, waking it only after a new picture arrives could cost a refresh (8.3 ms).

## Passes on iOS and tvOS

SDL runs the app once per refresh there. During a stream a decoded picture or an input of a game controller also queues a pass on the main queue, one at a time (`OnePass`). The display link's passes continue for menus and animations. Nothing is queued without a stream or in the background. A keyboard's keys still wait for the display link's next pass.

## Check on a device

Compare this build with the one before it, with the same PC, game and settings: V-Sync on, Variable refresh rate off, Low latency, HEVC, no upscaling. Use a game that runs faster than the stream, or the phase lock does not steer. Use a cable where possible. Take two minutes for each run and leave out the first 20 seconds.

| Device | Runs |
| --- | --- |
| Mac, macOS 14 or later | 60 on 60 Hz, 120 on 120 Hz, 60 on 120 Hz, each in full screen and in a window |
| iPhone or iPad with ProMotion | 120 fps and 60 fps |
| Apple TV or a 60 Hz iPhone | 60 fps |
| Mac on macOS 13, if there is one | 60 on 60 Hz: it must behave as before |

For a 120 fps stream on a 60 Hz screen, repeat with MetalFX on. Compare draws and presents in Metal System Trace. In the log, “longest draw and present” still measures only the flush and present calls. “Longest full draw” includes drawing the picture and the overlay through the flush. Fewer draws should reach the GPU while the same number of pictures reach the screen. Stop moving and check that the final desktop picture appears.

**Start with the measurement log on**

```sh
# Mac
NIGHTJAR_TIMING_CSV=~/Desktop/timing.csv MTL_HUD_ENABLED=1 /Applications/Nightjar.app/Contents/MacOS/nightjar
# iPhone, iPad, Apple TV (developer-signed). The file is in the app's Documents, Library/Caches on Apple TV.
xcrun devicectl device process launch --device <device> \
  --environment-variables '{"NIGHTJAR_TIMING_CSV":"timing.csv"}' <bundle id>
```

`NIGHTJAR_PRESENT_SKIP=0` turns the one-picture rule off, for a comparison within one build.

**Compare**

| Number | Where | Expected |
| --- | --- | --- |
| Decoded to present call | `present_ns` − `decoder_output_ns` in the CSV | iPhone, iPad, Apple TV: from anywhere within a refresh to under 2 ms for most pictures |
| Present call to screen | Instruments, **Metal System Trace**, display track | No more than one picture queued behind the one on screen, two with the reserve |
| `longest draw and present` | `nightjar: pacing:` lines in `nightjar.log`, every 10 s | A few ms. Close to a whole refresh means that Metal's queue is full |
| Time to the screen | the same lines, `refreshes and … ms to the screen` | The same in every run on one device, with `times told` above 0 |
| `gave way` | the same lines | Over a cable fewer than ten a minute. Hundreds mean the refresh times are wrong |
| Phase lock | `nightjar: phase report: … aim …` in the log | `aim` at least 7200 at 60 Hz and 5000 at 120 Hz, never 0 |
| Delay to the screen | a 240 fps camera on the PC's screen and the device, a flash or a mouse click | After a stall about 40 ms less at 60 on 60 Hz and 20 ms less at 120 on 120 Hz (calculated), never more than before |

**Provoke a stall:** switch the Wi-Fi access point's channel, or pause the PC's network for a moment. The delay must be back within a second.

**Check what was learned:** repeat 120 on 120 Hz with `NIGHTJAR_PRESENT_LEAD_US` at 1000, 3000, 5000 and 7000, which switches learning off. No run may be smoother or quicker than the one that learns.

**On iPhone, iPad and Apple TV also try**

- Switch to another app and back, open Control Center, lock the screen and take a call during a stream. The picture must return and no input may stay pressed.
- End the stream from the menu, and by stopping the game on the PC, ten times each.
- Open the stream menu and scroll in it while the game moves. It must stay smooth and answer touches.
- Move a stick in circles for a minute. Watch the CPU use in Xcode and the device's heat against the build before.
- Connect and remove a controller during a stream, then press a button within a second of a pause.

Send back `nightjar.log`, the CSV files and the Metal System Trace of one run each.
