//! iPhone and iPad: the stream on a connected monitor or TV, with the device as its touchpad.
//!
//! The renderer goes on drawing the picture as always, only into a texture of the monitor's size,
//! which the bridge copies into a layer of our own there (`ios_bridge/monitor.m`). The device's
//! screen keeps the renderer's window for what is touched or read: the touchpad's text, on-screen
//! controls, statistics and the Control Center. Everything decided is in
//! `nightjar_policy::monitor_output`. Other systems never have a monitor here.

use nightjar_policy::monitor_output::{
    self as policy, Buried, Change, Follow, Look, Monitor, Sleep,
};

use super::super::*;
use super::Flipped;
use crate::ios_bridge::monitor as bridge;

/// The patched SDL's texture property (`metal-texture-pointer.patch`).
const METAL_TEXTURE: &std::ffi::CStr = c"SDL.texture.metal.texture";

/// The patched SDL's renderer property (`metal-command-queue.patch`).
const METAL_QUEUE: &std::ffi::CStr = c"SDL.renderer.metal.command_queue";

/// What the texture was made for.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Canvas {
    width: u32,
    height: u32,
    /// Extended linear sRGB, as an HDR stream's renderer draws; else 8-bit sRGB.
    linear: bool,
    headroom: f32,
}

impl Canvas {
    /// Whether the picture can still be drawn into this one.
    fn fits(&self, wanted: &Self) -> bool {
        (self.width, self.height, self.linear) == (wanted.width, wanted.height, wanted.linear)
            && !(wanted.linear && policy::headroom_moved(self.headroom, wanted.headroom))
    }
}

/// The monitor of one stream.
pub(in crate::stream) struct MonitorOutput {
    follow: Follow,
    buried: Buried,
    sleep: Sleep,
    /// iOS offers a monitor, whether or not the setting uses it.
    offered: bool,
    /// The stream looked for a monitor before.
    looked: bool,
    /// The renderer cannot draw for a monitor: this stream stays on the device.
    failed: bool,
    headroom: f32,
    canvas: Option<(*mut SDL_Texture, Canvas)>,
    /// The PC is still to be asked for the size of the screen the picture moved to.
    asks: bool,
    /// Something asked for the redraw this pass makes.
    pub(in crate::stream) redraw: bool,
    device_drawn: Option<Instant>,
}

impl Default for MonitorOutput {
    fn default() -> Self {
        Self {
            follow: Follow::default(),
            buried: Buried::default(),
            sleep: Sleep::default(),
            offered: false,
            looked: false,
            failed: false,
            headroom: 1.0,
            canvas: None,
            asks: false,
            redraw: false,
            device_drawn: None,
        }
    }
}

impl MonitorOutput {
    /// Before the renderer goes, or for another size. Main thread.
    pub(in crate::stream) fn drop_canvas(&mut self) {
        if let Some((texture, _)) = self.canvas.take() {
            // SAFETY: made by `canvas_for` on this renderer, and destroyed once.
            unsafe { SDL_DestroyTexture(texture) };
        }
    }
}

impl Streaming {
    /// Whether the picture is on a connected monitor.
    pub fn on_monitor(&self) -> bool {
        self.monitor.follow.shown().is_some()
    }

    /// Whether there is a monitor the picture could go to: the Control Center offers the choice.
    pub fn monitor_offered(&self) -> bool {
        self.monitor.offered
    }

    /// The screen the picture is on: the monitor, or `device`.
    pub fn picture_display(&self, device: Display) -> Display {
        self.monitor
            .follow
            .shown()
            .map_or(device, |monitor| display_of_monitor(&monitor))
    }

    /// The 180° turn is for a device held upside down; a monitor stands as it stands.
    pub(in crate::stream) fn flips_picture(&self) -> bool {
        self.settings.flip_screen && !self.mobile.on_monitor
    }

    /// Full brightness while this screen shows an HDR picture, the player's own again otherwise:
    /// an SDR fallback or the PC switching HDR off says so only once the stream runs.
    fn follow_brightness(&mut self, window: *mut SDL_Window) {
        let boost = boosts_brightness(
            self.settings.hdr && self.settings.hdr_max_brightness,
            self.first_frame
                && self.texture.hdr_on()
                && self.hdr_output.is_none_or(|output| output.shown),
            self.on_monitor(),
            self.shared.background_muted.load(Ordering::Relaxed),
        );
        if boost != self.mobile.brightness_boosted {
            self.mobile.brightness_boosted = boost;
            crate::ios_bridge::set_hdr_brightness(crate::ios_bridge::uikit_window(window), boost);
        }
    }

    /// Once a pass, before [`Self::follow_display`]: the picture goes to a monitor that came and
    /// returns from one that left. `device` is the device's own screen.
    pub fn follow_monitor(
        &mut self,
        window: *mut SDL_Window,
        renderer: *mut SDL_Renderer,
        device: Display,
    ) {
        if !cfg!(target_os = "ios") {
            return;
        }
        #[cfg(target_os = "ios")]
        if self
            .mobile
            .resize_at
            .is_some_and(|at| at.elapsed() >= Duration::from_millis(300))
        {
            self.mobile.resize_at = None;
            if self.focused
                && self.captured
                && !self.overlay_capture.any_open()
                && !self.agent_approval_holds_cursor
            {
                self.set_capture(window, true);
            }
        }
        self.follow_brightness(window);
        let setting = self.settings.external_display;
        if !setting {
            // Switched on again, a buried monitor gets another chance.
            self.monitor.buried = Buried::default();
            self.monitor.failed = false;
        }
        let has_video = self.facts.role != AppRole::InputOnly && !self.audio_only();
        let now = self.started.elapsed().as_millis() as u64;
        let ui_window = crate::ios_bridge::uikit_window(window);
        // Said at once, so a reconnect this pass asks for starts at the size of the right screen.
        bridge::want(ui_window, setting && has_video && !self.monitor.failed);
        let scene = bridge::scene(ui_window);
        // Switched off, iOS 27 no longer says whether there is one: the choice stays to switch back.
        self.monitor.offered = has_video
            && (self.monitor.failed
                || self.monitor.offered && !setting
                || scene.map_or_else(bridge::available, |scene| !scene.app_window_on_it));
        let still_there = setting && scene.is_some();
        let buried = &mut self.monitor.buried;
        let scene = scene.filter(|scene| {
            !self.monitor.failed
                && policy::takes_picture(setting, has_video, scene.app_window_on_it)
                && buried.free(now, scene.id, scene.foreground, scene.attached)
        });
        // The stream was asked for at this monitor's size when it was there from the start.
        let settled = !std::mem::replace(&mut self.monitor.looked, true);
        if let Some(scene) = scene {
            self.monitor.headroom = scene.headroom();
        }
        let change = self
            .monitor
            .follow
            .step(now, scene.map(|scene| scene.monitor()), settled);
        match change {
            Some(Change::Show(monitor)) => {
                if bridge::show() {
                    self.add_toast(format!(
                        "{} · {}",
                        tr("Active monitor"),
                        trf(
                            "{0} × {1} at {2} Hz",
                            &[&monitor.width, &monitor.height, &monitor.refresh_hz]
                        )
                    ));

                    eprintln!(
                        "nightjar: the picture goes to a monitor, {}x{} at {} Hz",
                        monitor.width, monitor.height, monitor.refresh_hz
                    );
                } else {
                    eprintln!("nightjar: iOS took the monitor away before the picture was on it");
                    self.monitor.follow.refused();
                    self.add_toast(tr("Video is back on this device."));
                }
                self.picture_moved(window, renderer, device);
            }
            Some(Change::Leave) => {
                eprintln!("nightjar: the picture returns from the monitor");
                bridge::hide();
                self.picture_moved(window, renderer, device);
                // Hidden behind another app, or put back between two passes: a new connection would
                // start on that monitor again, and again. The stream goes on as it is, scaled.
                self.monitor.asks &= !still_there;
                self.add_toast(tr("Video is back on this device."));
            }
            // The window a reconnect kept, with the monitor or the setting gone meanwhile.
            None if settled => {
                if setting && has_video {
                    // A tester's log says whether iOS offered the connected monitor at all.
                    eprintln!("nightjar: iOS offers no monitor for this stream now");
                }
                bridge::hide();
            }
            None => {}
        }
        // A monitor's HDR can come and go with its own setting, as a window's does.
        if self.on_monitor() {
            bridge::note_hdr(Some(self.monitor.headroom > 1.0));
            self.wake_monitor(now);
        }
        self.ask_for_screen(device);
    }

    /// A monitor switched off at its button keeps its pictures: the device goes on without it.
    fn wake_monitor(&mut self, now_ms: u64) {
        let slept = self.monitor.sleep.asleep();
        match self.monitor.sleep.look(now_ms, bridge::waiting()) {
            Look::Same => {}
            Look::Renew => {
                if !slept {
                    eprintln!(
                        "nightjar: the monitor shows no pictures, it is offered one now and then"
                    );
                }
                if !bridge::renew() {
                    self.monitor.sleep.kept(bridge::waiting());
                }
                self.needs_redraw = true;
            }
            Look::Woke => {
                eprintln!("nightjar: the monitor shows pictures again");
                self.needs_redraw = true;
            }
        }
    }

    /// The picture is on another screen now: nothing of the last one holds.
    fn picture_moved(
        &mut self,
        window: *mut SDL_Window,
        renderer: *mut SDL_Renderer,
        device: Display,
    ) {
        let on = self.on_monitor();
        // Fingers and buttons held meant something else on the other screen.
        self.raise_all_keys();
        self.mobile.on_monitor = on;
        self.mobile.last_video_rect = None;
        self.mobile.touch_sm.reset_zoom();
        (self.mobile.zoom_scale, self.mobile.pan_x, self.mobile.pan_y) = (1.0, 0.0, 0.0);
        self.monitor.drop_canvas();
        self.monitor.device_drawn = None;
        self.monitor.sleep = Sleep::default();
        bridge::note_hdr(on.then_some(self.monitor.headroom > 1.0));
        let display = self.picture_display(device);
        self.monitor.asks =
            (display.width, display.height) != (self.plan.display.width, self.plan.display.height);
        self.display_changed(renderer);
        // The cursor: iOS shows none on a monitor (`cursor_ask`).
        self.set_capture(window, self.captured);
        self.needs_redraw = true;
    }

    /// A PC that changes a running stream gets the new screen's size from `follow_display`. Any other
    /// gets one new connection to the same game, if the picture would not fit otherwise.
    fn ask_for_screen(&mut self, device: Display) {
        if !self.monitor.asks || self.exit.is_some() {
            return;
        }
        let (width, height, fps, _) = stream_mode(&self.settings, self.picture_display(device));
        let millihz = |fps: u32| fps.saturating_mul(1000);
        let unsigned = |value: i32| u32::try_from(value).unwrap_or(0);
        let ask = policy::ask(
            policy::Mode {
                width: unsigned(self.facts.width),
                height: unsigned(self.facts.height),
                fps_millihz: millihz(unsigned(self.facts.fps)),
            },
            policy::Mode {
                width,
                height,
                fps_millihz: millihz(fps),
            },
            self.facts.reconfigure,
            true,
            self.started.elapsed().as_millis() as u64,
        );
        if ask == policy::Ask::Later {
            return;
        }
        self.monitor.asks = false;
        // Not every stream can come back to its game, and one that cannot keeps running, scaled.
        if ask == policy::Ask::Reconnect && self.reconnect_plan(false, false).is_some() {
            eprintln!("nightjar: connecting again for the new screen's {width}x{height}");
            self.exit = Some(Exit::Reconnect);
        }
    }

    /// The texture the picture is drawn into, made again when the monitor or the colors changed.
    fn canvas_for(
        &mut self,
        renderer: *mut SDL_Renderer,
        monitor: Monitor,
    ) -> Option<(*mut SDL_Texture, Canvas)> {
        let wanted = Canvas {
            width: monitor.width,
            height: monitor.height,
            // SAFETY: a live renderer on the main thread.
            linear: unsafe { upscale::renderer_is_linear(renderer) },
            headroom: self.monitor.headroom,
        };
        if let Some((texture, canvas)) = self.monitor.canvas
            && canvas.fits(&wanted)
        {
            return Some((texture, canvas));
        }
        self.monitor.drop_canvas();
        let format = if wanted.linear {
            SDL_PIXELFORMAT_RGBA64_FLOAT
        } else {
            SDL_PIXELFORMAT_ARGB8888
        };
        // SAFETY: a live renderer on the main thread; the properties are destroyed here.
        let texture = unsafe {
            let props = SDL_CreateProperties();
            for (name, value) in [
                (SDL_PROP_TEXTURE_CREATE_FORMAT_NUMBER, i64::from(format.0)),
                (
                    SDL_PROP_TEXTURE_CREATE_ACCESS_NUMBER,
                    i64::from(SDL_TEXTUREACCESS_TARGET.0),
                ),
                (
                    SDL_PROP_TEXTURE_CREATE_WIDTH_NUMBER,
                    i64::from(wanted.width),
                ),
                (
                    SDL_PROP_TEXTURE_CREATE_HEIGHT_NUMBER,
                    i64::from(wanted.height),
                ),
            ] {
                SDL_SetNumberProperty(props, name, value);
            }
            if wanted.linear {
                // SDL tone maps an HDR picture to the headroom of what it draws into.
                SDL_SetFloatProperty(props, SDL_PROP_TEXTURE_CREATE_SDR_WHITE_POINT_FLOAT, 1.0);
                SDL_SetFloatProperty(
                    props,
                    SDL_PROP_TEXTURE_CREATE_HDR_HEADROOM_FLOAT,
                    wanted.headroom,
                );
            }
            let texture = SDL_CreateTextureWithProperties(renderer, props);
            SDL_DestroyProperties(props);
            texture
        };
        if texture.is_null() {
            return None;
        }
        self.monitor.canvas = Some((texture, wanted));
        Some((texture, wanted))
    }

    /// One pass with the picture on a monitor: the picture there, the controls on the device. None
    /// when the picture is on the device.
    pub(super) fn monitor_flip(
        &mut self,
        renderer: *mut SDL_Renderer,
        draw_overlay: &mut impl FnMut(&mut Self, *mut SDL_Renderer),
        picture: bool,
        fresh: bool,
    ) -> Option<Flipped> {
        let monitor = self.monitor.follow.shown()?;
        let Some((texture, canvas)) = self.canvas_for(renderer, monitor) else {
            self.give_up_monitor(&crate::sdl::error());
            return None;
        };
        let mut pass = self.monitor.sleep.pass(
            picture,
            self.monitor.redraw,
            bridge::waiting(),
            self.monitor
                .device_drawn
                .map(|at| at.elapsed().as_millis() as u64),
        );
        let mut issued_us = session::now_us();
        if pass.monitor {
            let draws = self.frame_gen_draws();
            // SAFETY: a live renderer and its own target texture. Leaving the target commits what was
            // drawn, so the copy comes after it on the same queue.
            let aimed = unsafe { SDL_SetRenderTarget(renderer, texture) };
            if aimed {
                // SAFETY: as above.
                unsafe { self.draw_stream(renderer, picture, fresh) };
            }
            // SAFETY: as above.
            let left = unsafe { SDL_SetRenderTarget(renderer, std::ptr::null_mut()) };
            if !aimed || !left {
                self.give_up_monitor(&crate::sdl::error());
                return None;
            }
            self.frame_gen_drew(draws);
            // With Frame Warp the hold came before its shift (`present`).
            if picture && self.frame_warp.is_none() {
                // SAFETY: a live renderer.
                self.hold_for_turn_lending(renderer, unsafe { SDL_GetRenderWindow(renderer) });
            }
            issued_us = session::now_us();
            // SAFETY: SDL's own Metal objects, alive with the renderer and the texture.
            let shown = unsafe {
                bridge::present(
                    SDL_GetPointerProperty(
                        SDL_GetRendererProperties(renderer),
                        METAL_QUEUE.as_ptr(),
                        std::ptr::null_mut(),
                    ),
                    SDL_GetPointerProperty(
                        SDL_GetTextureProperties(texture),
                        METAL_TEXTURE.as_ptr(),
                        std::ptr::null_mut(),
                    ),
                    canvas.linear,
                )
            };
            let worth_it = self.monitor.sleep.gave(
                self.started.elapsed().as_millis() as u64,
                session::now_us().saturating_sub(issued_us) / 1000,
                shown,
            );
            pass.refused = picture && !shown && worth_it;
            pass.again = !picture && !shown && worth_it;
        }
        if self.frame_gen_fills() {
            // A refresh that was not filled is not made up for.
            pass.refused |= std::mem::take(&mut pass.again);
        }
        let returned_us = session::now_us();
        if pass.device || self.capture_wanted {
            self.draw_device(renderer, texture, canvas, draw_overlay);
        }
        if pass.again {
            self.needs_redraw = true;
        }
        if let Some(warp) = self.frame_warp.as_mut().filter(|_| !pass.refused) {
            warp.presented(returned_us);
        }
        Some(Flipped {
            kms_displayed: false,
            issued_us,
            returned_us,
            scan: None,
            refused: pass.refused,
            present_failed: false,
            device_lost: self.check_render_device_lost(),
        })
    }

    /// The device's own screen: black, with the controls and texts over it.
    fn draw_device(
        &mut self,
        renderer: *mut SDL_Renderer,
        texture: *mut SDL_Texture,
        canvas: Canvas,
        draw_overlay: &mut impl FnMut(&mut Self, *mut SDL_Renderer),
    ) {
        // SAFETY: a live renderer and its texture on the main thread.
        unsafe {
            SDL_SetRenderDrawColor(renderer, 0, 0, 0, 255);
            SDL_RenderClear(renderer);
            if self.capture_wanted {
                // A screenshot is read from this window: it holds the picture for this one frame.
                let mut area = (0, 0);
                SDL_GetCurrentRenderOutputSize(renderer, &mut area.0, &mut area.1);
                let size = (canvas.width as i32, canvas.height as i32);
                let rect = viewport(size, area, config::VideoScaling::Fit, false);
                SDL_RenderTexture(renderer, texture, std::ptr::null(), &rect);
                self.needs_redraw = true;
            }
        }
        draw_overlay(self, renderer);
        // SAFETY: as above.
        unsafe { SDL_RenderPresent(renderer) };
        self.monitor.device_drawn = Some(Instant::now());
    }

    /// The renderer cannot draw for the monitor: the stream goes on on the device.
    fn give_up_monitor(&mut self, why: &str) {
        eprintln!("nightjar: the picture cannot go to the monitor: {why}");
        self.monitor.failed = true;
        self.add_toast(tr(
            "Monitor unavailable. Turn Video output off and on to retry.",
        ));
        // `follow_monitor` takes the window away on the next pass.
        self.needs_redraw = true;
    }
}

/// The monitor as the stream's display.
pub fn display_of_monitor(monitor: &Monitor) -> Display {
    Display {
        width: monitor.width,
        height: monitor.height,
        refresh_hz: monitor.refresh_hz,
        refresh_reported: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_patches_have_the_properties_the_copy_reads() {
        let patches = [
            (
                METAL_TEXTURE.to_str().unwrap(),
                include_str!("../../../../vendor/sdl3-src/patches/metal-texture-pointer.patch"),
                "metal-texture-pointer.patch",
            ),
            (
                METAL_QUEUE.to_str().unwrap(),
                include_str!("../../../../vendor/sdl3-src/patches/metal-command-queue.patch"),
                "metal-command-queue.patch",
            ),
        ];
        for (property, patch, name) in patches {
            assert!(patch.contains(&format!("\"{property}\"")), "{name}");
            assert!(
                include_str!("../../../ios-deps.sh").contains(name),
                "{name}"
            );
        }
    }

    #[test]
    fn a_canvas_is_kept_until_the_monitor_or_the_colors_change() {
        let hdr = Canvas {
            width: 3840,
            height: 2160,
            linear: true,
            headroom: 4.0,
        };
        for (wanted, fits) in [
            (hdr, true),
            (
                Canvas {
                    headroom: 3.6,
                    ..hdr
                },
                true,
            ),
            (
                Canvas {
                    headroom: 1.0,
                    ..hdr
                },
                false,
            ),
            (
                Canvas {
                    width: 1920,
                    height: 1080,
                    ..hdr
                },
                false,
            ),
            (
                Canvas {
                    linear: false,
                    ..hdr
                },
                false,
            ),
        ] {
            assert_eq!(hdr.fits(&wanted), fits, "{wanted:?}");
        }
        // Without HDR the headroom changes nothing.
        let sdr = Canvas {
            linear: false,
            ..hdr
        };
        assert!(sdr.fits(&Canvas {
            headroom: 1.0,
            ..sdr
        }));
    }
}

/// `on_monitor`: the device shows no picture then; `away`: the app is in the background.
fn boosts_brightness(asked: bool, hdr_shown: bool, on_monitor: bool, away: bool) -> bool {
    asked && hdr_shown && !on_monitor && !away
}

#[cfg(test)]
mod brightness_tests {
    use super::*;

    #[test]
    fn only_an_hdr_picture_on_this_screen_turns_it_all_the_way_up() {
        let mut texture = crate::stream::present::VideoTexture::new(false, false);
        assert!(
            !boosts_brightness(true, texture.hdr_on(), false, false),
            "asked for HDR, got SDR"
        );
        texture.set_hdr_mode(true, None);
        assert!(boosts_brightness(true, texture.hdr_on(), false, false));
        assert!(!boosts_brightness(true, texture.hdr_on(), true, false));
        assert!(!boosts_brightness(true, texture.hdr_on(), false, true));
        texture.set_hdr_mode(false, None);
        assert!(
            !boosts_brightness(true, texture.hdr_on(), false, false),
            "the PC switched HDR off"
        );
    }
}
