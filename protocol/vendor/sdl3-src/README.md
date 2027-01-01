# sdl3-src with the Vulkan interop, PQ present and window target patches

The Linux desktop client builds SDL from source (sdl3-sys `build-from-source-static`). This
crate replaces the crates.io `sdl3-src` 3.4.20 there (`[patch.crates-io]` in
`protocol/Cargo.toml`) so that PyroWave GPU decoding and FFmpeg's Vulkan video decoding can
share the renderer's Vulkan device instead of reading every frame back to the CPU. SDL 3.4.20
has no way to share it: SDL_GPU
neither exposes its Vulkan handles nor takes external images, and upstream `main` has nothing
either (libsdl-org/SDL issue 10876; pull request 14157 adds no Vulkan path).

- `SDL` is the upstream repository at tag `release-3.4.20`, a git submodule: run
  `git submodule update --init --depth 1 client/protocol/vendor/sdl3-src/SDL` (in the nightjar
  repository `protocol/vendor/sdl3-src/SDL`) before building on Linux. Windows uses MSYS2's SDL3
  DLL and never builds this.
- `patches/vulkan-interop.patch` (Vulkan backend only) adds device properties with the
  `VkInstance`, `VkPhysicalDevice`, `VkDevice`, the queue, its family and the mutex SDL holds
  around it, `SDL_PROP_GPU_DEVICE_CREATE_VULKAN_VIDEO_DECODE_QUEUES_BOOLEAN`, which gives the
  device one extra queue in each video decode family for the app (SDL never uses them; a device
  property names their families), `SDL_PROP_GPU_DEVICE_CREATE_VULKAN_COMPUTE_QUEUE_BOOLEAN`,
  which gives it one compute queue for PyroWave's decodes (Granite's pick: a family with compute
  but not graphics first, else a second queue of a compute family; device properties name it,
  its family and index), `SDL_PROP_GPU_DEVICE_CREATE_VULKAN_OPTICAL_FLOW_BOOLEAN`, which gives it
  a queue for `VK_NV_optical_flow` and that extension's feature, for frame generation,
  `SDL_PROP_GPU_TEXTURE_CREATE_VULKAN_IMAGE_NUMBER`, which
  wraps an image the app owns in an `SDL_GPUTexture` (never cycled, moved, transitioned or freed
  by SDL), and `SDL_PROP_GPU_TEXTURE_CREATE_VULKAN_IMAGE_ASPECT_NUMBER`, which selects a
  plane aspect (`COLOR` or `PLANE_0..2`) when wrapping a multi-planar `VkImage`. As of 2026-12-30,
  external sampler-only views request just `VK_IMAGE_USAGE_SAMPLED_BIT` so their R and RG plane
  formats need no video decode support. The comments in `SDL_gpu.h` describe the contract.
- `patches/pq-present.patch` (GPU renderer only) lets the app hand the renderer a SPIR-V
  vertex and fragment shader (`SDL.renderer.create.gpu.pq_vertex_spirv`/`_size` and
  `pq_fragment_spirv`/`_size`) with `SRGB_LINEAR` output: the renderer then draws into an
  RGBA16F backbuffer as for scRGB, asks the swapchain for `HDR10_ST2084` and presents through
  that shader (the PQ encode in `desktop/src/pq_present.hlsl`) instead of the blit. Renderer
  creation fails if the swapchain refuses HDR10. SDL 3.4.20's GPU renderer has no HDR10 output
  of its own; it is for gamescope swapchains that offer HDR10 and not scRGB, and for HDR streams
  on desktop compositors that offer HDR10 (`handheld::choose`). The overlay and menus are drawn
  in linear light by SDL's own shaders, so this output keeps the backbuffer and its pass.
  With `SDL.renderer.create.gpu.pq_fragment_uniform_buffers` 1 the fragment shader takes one
  constant buffer, pushed on each present from the renderer properties
  `SDL.renderer.gpu.present_encoding` (0 PQ, 1 gamma 2.2), `present_min_nits` and
  `present_max_nits`: Nightjar's scanout present (`desktop/src/scanout_present.hlsl`) on a
  pass-through swapchain then draws in the compositor's gamma 2.2 blending space.
- `patches/window-hdr-metadata.patch` (Vulkan backend only) enables `VK_EXT_hdr_metadata` where
  the device has it and calls `vkSetHdrMetadataEXT` for an `HDR10_ST2084` swapchain with the
  `VkHdrMetadataEXT` the app keeps in the window property `SDL.window.gpu.hdr_metadata_pointer`,
  each time `SDL.window.gpu.hdr_metadata_serial` changes and on each new swapchain. SDL 3.4.20
  never sets HDR metadata.
- `patches/metal-highlight-shoulder.patch` (Metal renderer, iOS only: `desktop-media/ios-deps.sh`
  applies it) tone maps HDR pictures without dimming white: up to 60 % of the headroom, and at
  least up to white, a picture keeps its brightness, and what is brighter bends so that its peak
  meets the headroom. SDL's own curve takes white to 72 % where the headroom is 2. The renderer
  compiles the patched shaders from text only for a window with the property
  `SDL.window.metal.highlight_shoulder` (Nightjar sets it on iPhone Duo) and tells in
  `SDL.window.metal.highlight_shoulder_used` whether it did; elsewhere it keeps SDL's metallib.
- `patches/metal-sharp-downscale.patch` (the same patched shaders, so iPhone Duo only) draws a
  video picture that is made smaller, as on the folded phone's outer screen, through a Catmull-Rom
  filter of 6x6 texels for its brightness, held between the four nearest texels. SDL's linear
  filter skips texels there and small text loses strokes. A picture made up to a tenth larger, as
  2560x1600 on the open phone, goes through the same filter, where the linear one blurs small text.
  At its own size or larger still nothing changes.
- `patches/ios-display-rest.patch` (UIKit, iOS only) lets the app slow SDL's callbacks down while
  nothing moves: it keeps their `CADisplayLink` in the global property
  `SDL.ios.main_callbacks.display_link`. SDL asks for two thirds of the screen's maximum at least,
  so a ProMotion screen stayed at 80 to 120 Hz on a still home screen. The view controller's second
  link, which calls nothing when the app uses SDL's main callbacks, is no longer made then.
- `patches/ios-pencil-hover-roll.patch` (UIKit, iOS only; dated 2027-01-01, by Nightjar) repairs
  Apple Pencil tilt (`atan2(cos h * cos a, sin h)` and `atan2(cos h * sin a, sin h)`), converts
  counter-clockwise `rollAngle` radians to clockwise SDL degrees `[-180, 180)` only once a non-zero
  roll is seen on iPadOS 17.5+ (keeping non-roll Pencils unknown), leaves tilt unknown on hover
  before iPadOS 16.4, gives hover samples a monotonic timestamp, and ends proximity cleanly on
  hover end/cancel and touch release using deferred `SDL_SendPenProximity(..., false, false)` so a
  touch-down or resuming hover in the same event turn cancels it without a spurious `PROXIMITY_OUT`.
- `patches/ios-dualsense-triggers.patch` (Apple's GameController driver, iOS and tvOS only) keeps
  the framework's controller in the joystick property `SDL.joystick.ios.gc_controller` while it is
  connected. SDL sends no controller effects there, so Nightjar sets a DualSense's trigger effects
  on the framework's own object (`desktop-media/src/ios_bridge.m`).
- `patches/ios-audio-session-close.patch` (CoreAudio, iOS and tvOS via `desktop-media/ios-deps.sh`;
  dated 2026-12-28, by Nightjar) excludes the closing physical device from `CountOpenAudioDevices`
  in `UpdateAudioSession`, skips `setCategory` when no devices remain open, deactivates
  `AVAudioSession` with `NotifyOthersOnDeactivation`, and leaves `AVAudioSession` untouched
  (managing `SDLInterruptionListener` only) when `SDL_HINT_AUDIO_CATEGORY` is `"external"` or a
  device closes while SDL's session is already inactive. SDL 3.4.20 called `UpdateAudioSession`
  before freeing `device->hidden` (switching a closing ambient launcher session to
  `Playback | DuckOthers` and reactivating it) and unconditionally ORed `AllowBluetooth` (`0x4`) on
  record/play-and-record opens, clobbering `ios_bridge.m`'s stream `AVAudioSession`.
- `patches/mfi-back-buttons.patch` (Apple's GameController driver; iOS and tvOS via
  `desktop-media/ios-deps.sh`, macOS via `desktop-media/macos-deps.sh`; dated 2026-12-26, by
  Nightjar) gives a controller without Xbox paddles its back buttons as SDL's paddles. SDL 3.4.20
  knows only the names Apple gives Xbox paddles (`Paddle 1` to `Paddle 4`). Since iOS 17.4 and macOS
  14.4 others are named `Back Left Button 0`, `Back Right Button 0` (paddles 2 and 1), the same with
  1 (paddles 4 and 3), and `Left Bumper` and `Right Bumper` for buttons between a shoulder button
  and the middle (paddles 4 and 3 where no second back button has them). A bumper is taken only
  beside a shoulder button of its own, and a controller with an Xbox paddle is left as it was.
- `patches/tvos-back-leaves.patch` (UIKit, tvOS only) lets Back leave the app for the Home Screen.
  UIKit does that once the press reaches the application, but SDL 3.4.20's view keeps every press.
  On 2026-12-28 Nightjar narrowed freender's patch to the Siri Remote. The Boolean window property
  `SDL.window.uikit.back_leaves` lets a remote Menu press go to UIKit at the root. Gamepads stay
  on the GameController path. Only while passing that specific press up the responder chain does
  the view enable controller UI interaction. Each press keeps its original route until it ends,
  is cancelled or the view loses its window or active state.
- `patches/tvos-remote-keys.patch` follows the Back patch. It keeps physical keyboard keys
  separate from Siri Remote presses and sends clickpad contacts and clicks to Nightjar while
  the optional pointer is active. Back and Play/Pause stay on the local route.
- `patches/tvos-remote-swipe.patch` (cliwen21, #479) follows the remote-keys patch. It marks the
  arrows a swipe makes and the releases of presses the system took, so that TV remote mode can tell
  them from a press, and keeps the touch of a finger that swiped. These three change the same file
  and only apply in this order: `build.rs` takes the patches by name, `desktop-media/ios-deps.sh`
  by its own list. A new name or a change to one of them has to keep the later ones applying
  (`desktop/tests/test_tvos_back.py`).
- `patches/metal-command-queue.patch` (Metal renderer and Metal GPU backend; macOS, iOS and tvOS)
  puts the renderer's `MTLCommandQueue` in its property `SDL.renderer.metal.command_queue`, for
  MetalFX and a connected monitor. Changed 2026-12-22: it also calls the function in the global
  pointer property `SDL.metal.presenting` with each drawable just before its present. Nightjar asks
  the drawable there when it was shown (`desktop-media/src/stream/macos_metal_present.m`).
- `patches/metal-texture-pointer.patch` (Metal renderer, iOS only) puts a texture's `MTLTexture` in
  its property `SDL.texture.metal.texture`, as SDL's Direct3D and OpenGL renderers do with theirs.
  A stream on a connected monitor is drawn into a target texture and copied from there into the
  monitor's own layer.
- `patches/window-target.patch` (GPU renderer only) draws a frame straight into its swapchain
  image instead of the backbuffer, which SDL 3.4.20 blits to the swapchain at present. The image
  is acquired on the frame's first draw into the window's target (a clear before it is folded into
  that draw's pass; a frame that only clears takes it at present), so with FIFO the wait moves from
  the present to that draw. The backbuffer stays for the PQ present, for a frame drawn while the
  renderer property `SDL.renderer.gpu.read_back` is true (`SDL_RenderReadPixels` of the window's
  target, which the swapchain image cannot serve), and for a frame whose image differs from it in
  size or format (a resize). A read-back after the frame took its image fails instead of
  presenting it early. `SDL.renderer.gpu.window_target_frames` counts the frames drawn straight in.
  With the PQ present, a frame drawn while the renderer property `SDL.renderer.gpu.video_only` is
  true (set before the frame's first clear or draw on the window's target; read once a frame, on
  its first run of commands there) takes its HDR10 swapchain image the same way and skips the
  backbuffer and the PQ pass. The app promises that its only draws there are its own render states
  writing PQ as `desktop/src/pq_present.hlsl` encodes (the planes shader's flag 4096); SDL encodes
  a clear the same way and drops its own draws there (they write linear light), with an error and
  a count in `SDL.renderer.gpu.video_only_dropped_draws`. Nightjar draws its overlay and stream
  menu there with such a render state (`desktop/src/ui_pq.hlsl`). Such a frame that cannot take its image
  (a resize, read-back) leaves PQ in the backbuffer, which the present blits as it is.
  `SDL.renderer.gpu.video_only_frame` holds the value SDL settled for the latest frame. The output
  colorspace, HDR headroom and SDR white point properties do not change. The comment above
  `GPU_FrameEligible` is the contract.
- `patches/event-wakeup-race.patch` (all backends with `WaitEventTimeout`: Linux via `build.rs`
  and macOS via `desktop-media/macos-deps.sh`) re-checks `SDL_PeepEvents` immediately after
  publishing `_this->wakeup_window` in `SDL_WaitEventTimeout_Device`, so a cross-thread
  `SDL_PushEvent` racing before the atomic store cannot strand the render thread in
  `WaitEventTimeout` until its idle timeout expires.
- `patches/input-thread.patch` (Wayland, X11 and KMSDRM; dated 2026-12-22, by Nightjar) lets the
  app read the keyboard and the mouse on a thread of its own while the main thread waits in a
  present: SDL 3.4.20 reads them in `SDL_PumpEvents` only, so they waited out V-Sync. The app takes
  a table of functions from the global pointer property `SDL.video.input_thread`; the comment above
  `SDL_InputThreadInterface` in `SDL_video.c` is the contract, `stream/direct_motion/input_thread.rs`
  the caller. On Wayland the keyboard and pointer objects move to an event queue of their own for
  that time, at one point of the event stream and only when the main queue is empty; on X11 the
  thread takes events off the front of Xlib's queue and stops at the first that is not a key,
  button or move; on KMSDRM it polls evdev. Focus changes, grabs, keymaps and VT switches call
  `SDL_ParkInputThread` first, which returns once the main thread stands still. Do not send it to
  SDL: the project takes no AI-written contributions. Drop it if SDL reads input on another thread.
- `patches/display-hdr-state.patch` (Linux via `build.rs` and macOS via `desktop-media/macos-deps.sh`)
  keeps `SDL_PROP_DISPLAY_HDR_ENABLED_BOOLEAN` true to the display's HDR state when
  `SDL_SetDisplayHDRProperties` updates it (late Wayland output answers and macOS
  `Cocoa_UpdateDisplays` HDR toggles). SDL 3.4.20 sets it once, when the display is added. Drop it
  once upstream SDL updates it.
- `patches/renderer-sdr-white.patch` lets the app set the SDR white a renderer with `SRGB_LINEAR`
  output draws with, in the float window property `SDL.window.renderer.sdr_white_level` (above
  zero; read where the renderer reads the window's own level, at creation and on each HDR report).
  SDL 3.4.20 reports a Wayland window's SDR white as the compositor's reference luminance over
  80 nits and multiplies all it draws by that, which is right for the PQ present (1.0 is 80 nits
  there) and about 2.5 times too bright on Mesa's scRGB swapchain, where 1.0 already is the
  reference white. `handheld::renderer_sdr_white` says which output gets which. Check it again
  when upstream SDL changes what the Wayland backend reports (its `main` sets 1.0 there).
- `patches/gamesir-hid.patch` (Linux via `build.rs` and macOS via `desktop-media/macos-deps.sh`;
  dated 2026-12-24) is SDL's own driver for the GameSir G7 Pro 8K in its HID mode (`3537:10b8`),
  `src/joystick/hidapi/SDL_hidapi_gamesir.c` of SDL's `main` at commit `1c9049e0e`, by Sam Lantinga,
  chenzw, walle and XRenWu. It reads the buttons, the four back buttons, the share button, the
  sticks and triggers and the gyro, and sends rumble. SDL 3.4.20 has no gamepad layout for that mode
  on Linux. Unlike `main`, `SDL_IsJoystickGameSirController` names this one controller only, so the
  G7 Pro over Bluetooth and the Tarantula 8K keep what SDL 3.4.20 does with them. The driver needs
  the controller's `/dev/hidraw*` node; the patch also logs, for every controller with a driver of
  SDL's, when that node cannot be opened. Drop the patch with SDL 3.6, whose driver this is.
- `patches/8bitdo-reconnect.patch` (Linux via `build.rs` and macOS via `desktop-media/macos-deps.sh`;
  dated 2026-12-28) is SDL's fix from commit `68c1e451a05e060d94f7884549cbd206d5fdefeb` (in
  SDL 3.4.22), by Sam Lantinga. For the Ultimate 2 Wireless over Bluetooth only, it checks for the
  first report with 5 reads of up to 100 ms instead of 3 of 80 ms, so the 34-byte v1.03 report after
  hotplugging is seen and gyro, rumble and battery stay available. Drop the patch with SDL 3.4.22
  or later. A slow reconnect can hold SDL's joystick lock up to 0.5 s instead of 0.24 s.
- `patches/texture-headroom.patch` (Linux via `build.rs` and macOS via `desktop-media/macos-deps.sh`)
  makes a draw read the texture's `SDL_PROP_TEXTURE_HDR_HEADROOM_FLOAT` again, so SDL's own tone map
  follows the peak of each HDR10+ picture. SDL 3.4.20 reads the headroom once, as it makes the
  texture. sRGB textures and textures made without a headroom are left alone. The renderer property
  `SDL.renderer.texture_headroom_follows` says the patch is in; without it Nightjar keeps the static
  metadata's peak (`stream::tone_map`).
- `patches/wayland-scanout.patch` (Vulkan backend only) adds two window properties for Wayland.
  `SDL.window.gpu.vulkan.hdr10_pass_through` makes an HDR10 swapchain of Mesa's driver take
  `VK_COLOR_SPACE_PASS_THROUGH_EXT`, so Mesa's WSI attaches no colour description and the app
  attaches its own (`stream::wl_scanout`); where that is not offered the swapchain is not made,
  and `SDL.window.gpu.vulkan.hdr10_pass_through_active` says what the last one took.
  `SDL.window.gpu.vulkan.recreate_on_suboptimal` makes the swapchain again after an acquire returns
  `VK_SUBOPTIMAL_KHR` (Mesa's answer to dmabuf feedback asking for other modifiers, such as a
  scanout tranche), which SDL 3.4.20 ignores: at most every 2 s, and while
  `SDL.window.gpu.vulkan.suboptimal_recreates`, which the app resets, is under 10.
- `patches/window-vulkan-kmsdrm.patch` (GPU renderer on KMSDRM only) makes the window a Vulkan
  window before the renderer creates its device. SDL's KMSDRM makes every window without
  `SDL_WINDOW_VULKAN` an OpenGL one whose GBM device keeps SDL's DRM fd master, and the driver's
  `VK_KHR_display` then lists no displays ("Vulkan can't find any displays"), since its own fd of
  the card is master only when no other fd is as it opens it. Making the window Vulkan frees GBM
  and drops master first, as the OpenGL renderers make a window OpenGL. Destroying the OpenGL
  window's cursor also takes the cursor off the CRTC (`SDL_kmsdrmmouse.c`): the kernel kept showing
  it, and with the driver holding master SDL could no longer hide it.
- `build.rs` copies the submodule into the build directory and applies the patches there; a hunk
  that does not match fails the build, and so does a patch that would change nothing (no
  `+++ b/` file, a file without hunks). Its tests: see the top of `build.rs`.

To move to another SDL release: check out the new tag in the submodule, bump the version here
and in `src/lib.rs` to the one sdl3-sys pins, and regenerate the patches against the new files
(`diff -u` of `include/SDL3/SDL_gpu.h` and `src/gpu/vulkan/SDL_gpu_vulkan.c`, of `src/render/gpu/SDL_render_gpu.c`, of `src/render/SDL_render.c`, and of `src/video/SDL_video.c`, paths `a/` and `b/`).
Drop the interop patch once upstream SDL can share the device, and the PQ patch once its GPU renderer outputs HDR10.
