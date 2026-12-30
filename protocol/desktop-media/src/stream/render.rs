//! The stream's picture loop: taking decoded pictures and slices, pacing them, and drawing,
//! enhancing and presenting them, with the beam race and VRR checks around the present.

use super::*;

mod flip;
mod lens;
mod monitor;
mod pacing;
mod pump;
mod surface;
mod unseen;

pub(super) use lens::Lens;
pub use lens::LensSupport;
use lens::Way;
pub(super) use monitor::MonitorOutput;
pub use monitor::display_of_monitor;
pub(super) use pacing::slower_games;
pub(super) use pump::refresh_period_us;
#[cfg(test)]
use pump::{ModeApply, ai_in_effect, mode_to_apply, setup_size};
pub(super) use pump::{StreamSizes, Unshown, display_wait_us, frame_shares};
use pump::{UNSHOWN_BEFORE_FALLBACK, exclusive_fullscreen};
pub(super) use surface::SurfaceLine;
pub(super) use unseen::Unseen;

/// The end of a stream whose packed 4:4:4 pictures cannot be shown.
const PACKED_UNSHOWN: &str = en("This device can’t display this stream in full color.");
/// Toast when AI enhancement fails mid-stream.
#[cfg_attr(not(windows), allow(dead_code))]
const AI_ENHANCE_UNAVAILABLE: &str = en("AI enhancement is unavailable; using bilinear scaling.");
/// Stream end notice when PyroWave pictures cannot be shown.
const PYROWAVE_UNSHOWN: &str = en("This device can’t display PyroWave video.");

/// What the toast says when the PC did not confirm a requested size or frame rate in time:
/// automatic quality stops only where it was on for the stream.
fn unconfirmed_mode_toast(quality_on: bool) -> &'static str {
    if quality_on {
        tr("The PC did not confirm the requested size. Adaptive quality stopped.")
    } else {
        tr("The PC did not apply the new size or frame rate.")
    }
}

/// A present of the texture: when the call was issued and returned (us), and the beam around it.
struct Flipped {
    kms_displayed: bool,
    issued_us: u64,
    returned_us: u64,
    scan: Option<race_probe::ScanReport>,
    /// The picture was not presented: the last one still waits for the display.
    refused: bool,
    /// `SDL_RenderPresent` or the blank/EGL present returned false.
    present_failed: bool,
    /// The render device was lost or reset during this present: the swap chain must not be read.
    device_lost: bool,
}

/// When the present that showed a picture went out, for [`Streaming::record_shown`].
pub(super) struct Shown {
    pub(super) begin_us: u64,
    pub(super) issued_us: u64,
    pub(super) returned_us: u64,
    pub(super) scan: Option<race_probe::ScanReport>,
    pub(super) flip: crate::timing_csv::Flip,
    pub(super) to_glass: bool,
    pub(super) kms_displayed: bool,
}

/// The main loop keeps the input in a wait shorter than this: handing it over and taking it back
/// costs about 20 us (measured on Wayland), and the loop reads its events right after. On macOS,
/// `direct_motion::waits::cocoa` only reads input for waits strictly above its 500 us tail sleep
/// (`SLEPT_NS`), so shorter waits skip rule lookup and lending locks altogether.
#[cfg(target_os = "macos")]
const LENDS_FROM_NS: u64 = 500_001;
#[cfg(not(target_os = "macos"))]
const LENDS_FROM_NS: u64 = 100_000;

/// Lends `rules` for a `delay` of `ns` and takes them back. Setup time comes off the delay on both
/// paths, so the wake is late only by teardown and scheduler jitter (around 13 us median on
/// Wayland, higher under load). Without keys to lend (the menu has them, or the capture is gone)
/// there are no clicks either, and it falls back to a plain delay for the remaining time.
///
/// Controllers stay the main loop's: they are lent on their own, around a present only
/// (`direct_motion::DirectMotion::lend`).
pub(super) fn delay_lent(
    ns: u64,
    rules: impl FnOnce() -> direct_motion::Rules,
    lend: impl Fn(Option<direct_motion::Rules>),
    delay: impl FnOnce(u64),
) {
    if ns < LENDS_FROM_NS {
        delay(ns);
        return;
    }
    let begun = Instant::now();
    let rules = rules();
    if rules.keys.is_none() {
        let spent = u64::try_from(begun.elapsed().as_nanos()).unwrap_or(u64::MAX);
        if let Some(left) = ns.checked_sub(spent).filter(|left| *left > 0) {
            delay(left);
        }
        return;
    }
    lend(Some(direct_motion::Rules {
        pads: false,
        ..rules
    }));
    let spent = u64::try_from(begun.elapsed().as_nanos()).unwrap_or(u64::MAX);
    if let Some(left) = ns.checked_sub(spent).filter(|left| *left > 0) {
        delay(left);
    }
    lend(None);
}

impl Streaming {
    /// The main loop's last wait before a picture, too short for SDL's own wait for events, in
    /// place of `SDL_DelayNS`, which reads none: keys, clicks and the pointer leave during it as
    /// they do during a present, instead of up to 1.5 ms later. The loop changes nothing
    /// meanwhile, and reads its events right before and after: a stream shortcut or a focus change
    /// that comes now holds subsequent keys and clicks until the main loop handles it (pointer
    /// motion may still pass before a menu opens).
    pub fn delay_lending(&self, window: *mut SDL_Window, ns: u64) {
        delay_lent(
            ns,
            || self.direct_rules(window),
            |rules| self.direct_motion.presenting(rules),
            direct_motion::delay_ns,
        );
    }

    /// `hold_for_turn` before the present lends the input, as Frame Warp's hold before its draw
    /// does: keys, clicks and controllers leave from their own threads while it waits
    /// (`direct_motion`), so Frame Warp's shift takes them in. Lent only for the wait: the draws
    /// after it, the overlay's with the lent controllers among them, run with the main loop's input
    /// as without the hold, and the present lends it again for its own wait (`render_flip`).
    fn hold_for_turn_lending(&mut self, renderer: *mut SDL_Renderer, window: *mut SDL_Window) {
        if self.vrr.held(self.pacer.mode) <= 1 {
            return;
        }
        self.direct_motion
            .presenting(Some(self.direct_rules(window)));
        self.hold_for_turn(renderer);
        self.direct_motion.presenting(None);
    }

    /// Turns a VRR stream to the pacing it would have without VRR once the display check finds the
    /// display scanning at its own rate (`present::VrrPacing`), and gives the renderer the sync
    /// interval the pacing and `NIGHTJAR_VRR_SYNC` ask for.
    pub(super) fn sync_vrr(&mut self, renderer: *mut SDL_Renderer, refresh_output: bool) {
        let before = self.pacer.mode;
        let display_vrr = self.vrr.display_vrr();
        let now = session::now_us();
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        let told_verdict = self.follows_verdict(renderer);
        let probe = self.race_probe.as_ref();
        if let Some(probe) = probe {
            Self::distrust_scan_line(&mut self.vrr, probe);
        }
        #[cfg(target_os = "linux")]
        let told_verdict = self
            .kms
            .as_ref()
            .and_then(kms_scanout::Scanout::vrr_engaged)
            .map(|kms_vrr| {
                present::told_vrr_verdict(self.vrr.probe_tears(self.pacer.mode), kms_vrr)
            });
        #[cfg(windows)]
        let told_verdict: Option<scanline::Verdict> = None;
        let verdict = told_verdict
            .as_ref()
            .or_else(|| probe.map(race_probe::RaceProbe::verdict));
        let interval = self.vrr.step(&mut self.pacer.mode, verdict, now);
        // The renderer gets its interval again when Balanced's grid or frame generation begins or ends
        // (`linux_interval`).
        #[cfg(target_os = "linux")]
        let refresh_output = {
            let newest = self.pacer.host_grid() || self.frame_gen_wants_newest();
            refresh_output | (std::mem::replace(&mut self.newest_presents, newest) != newest)
        };
        #[cfg(target_os = "linux")]
        if let Some(kms) = self.kms.as_mut().filter(|kms| kms.engaged()) {
            kms.set_tearing(self.pacer.mode != PacingMode::Vsync);
        }
        // Use the effective mode on the very first frame after a VRR verdict.
        let held = self.vrr.held(before);
        let refreshes = self.vsync_refreshes();
        // The turns are on a new grid, and a display mode may restart its refresh count: the old
        // grid's aim and lateness say nothing about them. A stream at one rate keeps its turns.
        if self
            .held_anchor
            .restart_on_rate_change(self.vrr.refreshes, refreshes)
        {
            self.held_clock = phase::HeldClock::default();
        }
        self.vrr.set_refreshes(refreshes);
        // Once per hold: a swap chain whose statistics failed tries the hold again every few seconds.
        if self.vrr.held(self.pacer.mode) != held
            && self.vrr.refreshes > 1
            && std::mem::replace(&mut self.held_logged, self.vrr.refreshes) != self.vrr.refreshes
        {
            eprintln!(
                "nightjar: pacing: fractional V-Sync, each picture shown for {} refreshes",
                self.vrr.refreshes
            );
        }
        self.pacer
            .set_held_refreshes(self.vrr.held(self.pacer.mode));
        // MAILBOX for VRR on Wayland only while the display refreshes on present; a fixed refresh
        // one tears like any stream without V-Sync (`prefers_immediate`). SDL picks the mode
        // again when it is given a sync interval, the current one if it did not change.
        #[cfg(target_os = "linux")]
        if self.vrr.display_vrr() != display_vrr || refresh_output {
            let wayland = crate::sdl::video_driver() == "wayland";
            crate::sdl::prefer_immediate(
                renderer,
                present::prefers_immediate(
                    self.vrr.display_vrr(),
                    wayland,
                    crate::handheld::gamescope(),
                ),
            );
        }
        #[cfg(target_os = "linux")]
        let interval = self
            .vrr
            .renderer_interval(interval, display_vrr, refresh_output)
            .map(|interval| self.linux_interval(renderer, interval));
        #[cfg(not(target_os = "linux"))]
        let _ = (display_vrr, refresh_output);
        if self.pacer.mode != before {
            let line = told_verdict.map_or_else(
                || {
                    self.race_probe
                        .as_ref()
                        .map_or(String::new(), race_probe::RaceProbe::line)
                },
                |v| v.line(),
            );
            if self.vrr.fell_back {
                eprintln!(
                    "nightjar: pacing: {}, this display does not refresh on present (display check: {line})",
                    self.pacer.mode.label()
                );
            } else {
                eprintln!(
                    "nightjar: pacing: {}, the display refreshes on present again (display check: {line})",
                    self.pacer.mode.label()
                );
            }
        }
        if self.vrr.recheck_due(now)
            && let Some(probe) = self.race_probe.as_mut()
        {
            probe.recheck();
            #[cfg(target_os = "macos")]
            self.follows.recheck();
        }
        if let Some(interval) = interval {
            if crate::render_device::event_pending() || self.plan.device.is_removed() {
                return;
            }
            // SAFETY: the live renderer belongs to the presenting thread.
            let set = unsafe { SDL_SetRenderVSync(renderer, interval) };
            if !set {
                eprintln!(
                    "nightjar: pacing: could not set the sync interval to {interval}: {}",
                    crate::sdl::error()
                );
            }
            #[cfg(target_os = "linux")]
            if set {
                eprintln!(
                    "nightjar: pacing: sync interval {interval}, present mode {}",
                    crate::sdl::present_mode_name(crate::sdl::present_mode(renderer))
                );
            }
        }
    }

    /// Draws the picture, and the cursor the app draws over it, into the window's target: over the
    /// whole window, or into this stream's half of it in split screen ([`split::SplitView`]).
    /// `clears` clears the window first; the second side of a split screen draws after the first
    /// cleared it, so it clears nothing. Presents nothing.
    ///
    /// # Safety
    /// `renderer` is the live renderer of the presenting thread.
    pub(super) unsafe fn draw_picture(
        &mut self,
        renderer: *mut SDL_Renderer,
        #[cfg_attr(
            not(any(target_os = "macos", target_os = "ios", target_os = "tvos")),
            allow(unused_variables)
        )]
        fresh: bool,
        clears: bool,
    ) {
        // SAFETY: the caller's renderer is live on this thread.
        unsafe {
            let (mut w, mut h) = (0, 0);
            SDL_GetCurrentRenderOutputSize(renderer, &mut w, &mut h);
            let window = SDL_GetRenderWindow(renderer);
            let density = if window.is_null() || self.mobile.on_monitor {
                1.0
            } else {
                SDL_GetWindowPixelDensity(window).clamp(1.0, 4.0)
            };
            let safe_insets = if cfg!(any(target_os = "ios", target_os = "tvos")) {
                self.mobile.safe_insets_for(window)
            } else {
                super::mobile_runtime::SafeInsets::default()
            };
            // In split screen the picture fits this side's half, where the window's whole size
            // stays the frame of reference for input (`last_video_rect`).
            let (origin, area) = split::area(self.split.as_ref(), (w, h));
            let mut dst = self.mobile.video_rect(
                self.texture.size(),
                area,
                density,
                safe_insets,
                &self.settings,
            );
            dst.x += origin.0;
            dst.y += origin.1;
            let output = (dst.w as i32, dst.h as i32);
            let input = self.texture.size();
            self.mobile.keep_video_rect(input, dst, (w, h));
            let sizes = surface::Sizes {
                surface: (w, h),
                picture: input,
                placed: output,
            };
            self.surface_line.note(sizes, window, session::now_us());
            // An OS cursor is made at the size the picture draws it, and made again when a
            // resize or scaling change moves that scale.
            self.cursor.set_picture(&dst, input, density);
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            if self.settings.upscaling != config::Upscaling::MetalFx {
                self.metalfx = None;
            }
            let use_upscaler = self.settings.upscaling.is_shader()
                && !self.upscale_failed
                && !self.texture.is_hdr()
                && output.0 >= input.0
                && output.1 >= input.1
                && output != input
                && output.0 <= 16384
                && output.1 <= 16384;
            // AI enhancement only where it runs: a picture it does not read, or a failed
            // enhancer, costs what bilinear scaling costs.
            let ai = self.ai_enhances(renderer, output);
            #[cfg(windows)]
            let enhancer_sdr_to_hdr = ai && self.enhancer.as_ref().is_some_and(|e| e.sdr_to_hdr);
            #[cfg(not(windows))]
            let enhancer_sdr_to_hdr = false;
            // Resolve active 3D LUT BEFORE `clear_window` (`video_only` / `pq_target`) and
            // `draw_direct` so SDL keeps its regular linear back buffer + presentation shaders.
            // Never mutate `direct_packed` on redraws so an uploaded packed picture is preserved.
            self.prepare_color_lut(renderer, None, enhancer_sdr_to_hdr, false);
            // The video texture's picture goes into the window's target as it is, by the plane
            // pass or SDL, not through an upscaler or AI enhancement.
            let unscaled = !self.texture.texture.is_null() && !use_upscaler && !ai;
            #[cfg(any(windows, target_os = "linux"))]
            let (has_video, output_changed) = {
                let output_changed = self.last_output_size != (w, h);
                if output_changed {
                    self.last_output_size = (w, h);
                    #[cfg(windows)]
                    self.texture.release_back_buffers();
                }
                let has_video = !self.texture.texture.is_null()
                    && self.facts.role != AppRole::InputOnly
                    && !self.audio_only();
                (has_video, output_changed)
            };
            #[cfg(windows)]
            let skip_clear = flip::skip_window_clear(
                has_video,
                &dst,
                (w, h),
                self.texture.warp.is_identity(),
                output_changed,
            );
            #[cfg(not(any(windows, target_os = "linux")))]
            let skip_clear = false;
            // The plane pass draws only a picture the display places one texel to one pixel.
            let unscaled_draw =
                unscaled && !self.lens_reads_texture() && present::draws_one_to_one(&dst, input);
            #[cfg(target_os = "linux")]
            if clears {
                self.clear_window(
                    renderer,
                    unscaled_draw,
                    has_video,
                    &dst,
                    (w, h),
                    self.texture.warp.is_identity(),
                    output_changed,
                );
            } else {
                // The side that cleared settled whether the frame writes PQ; this side's plane
                // pass writes what it does.
                let pq_target = self
                    .split
                    .as_ref()
                    .and_then(|state| state.view)
                    .is_some_and(|view| view.pq_target);
                self.texture.set_pq_target(pq_target);
            }
            #[cfg(not(target_os = "linux"))]
            if clears {
                self.clear_window(renderer, unscaled_draw, skip_clear);
            }
            #[cfg(windows)]
            if !unscaled {
                self.texture.release_back_buffers();
            }
            if !self.texture.texture.is_null() {
                let mut texture = self.texture.texture;
                let mut way = Way::Sdl;
                if ai {
                    self.upscaler = None;
                    if let Some(enhanced) = self.enhanced(renderer, output) {
                        texture = enhanced;
                    }
                    // Re-resolve active 3D LUT if AI enhancement (RTX Video HDR) promoted SDR to HDR10 PQ.
                    #[cfg(windows)]
                    {
                        let promoted = self.enhancer.as_ref().is_some_and(|e| e.sdr_to_hdr);
                        if promoted != enhancer_sdr_to_hdr {
                            self.prepare_color_lut(renderer, None, promoted, false);
                        }
                    }
                } else if self.settings.upscaling == config::Upscaling::MetalFx {
                    self.upscaler = None;
                    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
                    {
                        let source = self.texture.metalfx_source();
                        let panel = self.active_display();
                        let metalfx_output =
                            super::metalfx::effective_output(output, (panel.width, panel.height));
                        // Decided by the stream's settings and picture, not by this present's Frame
                        // Warp shift, so the pass is not dropped and rebuilt as the shift comes and goes.
                        self.metalfx_blocked =
                            super::metalfx::blocker(&super::metalfx::Conditions {
                                failed: self.upscale_failed,
                                hdr: self.texture.is_hdr(),
                                frame_warp: self
                                    .facts
                                    .frame_warp
                                    .as_ref()
                                    .is_some_and(|warp| warp.warps()),
                                motion_cover: self.frame_warp.is_some(),
                                metal_renderer: !SDL_GetRenderMetalLayer(renderer).is_null(),
                                hardware: source.is_some(),
                                bt2020: source
                                    .as_ref()
                                    .is_some_and(|(_, info)| matches!(info.color_space, 9 | 10)),
                                input,
                                output: metalfx_output,
                            });
                        if self.metalfx_blocked.is_none() {
                            if !self
                                .metalfx
                                .as_ref()
                                .is_some_and(|p| p.matches(input, metalfx_output))
                            {
                                self.metalfx =
                                    super::metalfx::Spatial::new(renderer, input, metalfx_output);
                                if self.metalfx.is_some() {
                                    eprintln!(
                                        "nightjar: MetalFX upscaling {}x{} to {}x{}",
                                        input.0, input.1, metalfx_output.0, metalfx_output.1
                                    );
                                }
                            }
                            let (buffer, info) = source.unwrap();
                            // A present without a new picture (an overlay redraw, a repeat) shows
                            // the last MetalFX output again, not a second pass of the same picture.
                            let reused = if self.texture.scales_anew() || fresh {
                                None
                            } else {
                                self.metalfx.as_ref().and_then(|pass| pass.output())
                            };
                            let drawn = match reused {
                                Some(scaled) => Some(scaled),
                                None => {
                                    // `pass.draw` waits synchronously on the GPU (`[command waitUntilCompleted]`).
                                    self.direct_motion.presenting(Some(
                                        self.direct_rules(SDL_GetRenderWindow(renderer)),
                                    ));
                                    let drawn = self
                                        .metalfx
                                        .as_mut()
                                        .and_then(|pass| pass.draw(renderer, buffer, &info));
                                    self.direct_motion.presenting(None);
                                    drawn
                                }
                            };
                            match drawn {
                                Some(scaled) => texture = scaled,
                                None => {
                                    eprintln!(
                                        "nightjar: MetalFX {} failed for {}x{} to {}x{}; bilinear for this stream",
                                        if self.metalfx.is_some() {
                                            "submission"
                                        } else {
                                            "creation"
                                        },
                                        input.0,
                                        input.1,
                                        metalfx_output.0,
                                        metalfx_output.1
                                    );
                                    self.metalfx = None;
                                    self.upscale_failed = true;
                                    self.show_toast(tr(
                                        "GPU upscaling is unavailable; using bilinear scaling.",
                                    ));
                                }
                            }
                        } else {
                            self.metalfx = None;
                        }
                    }
                } else if use_upscaler {
                    // The upscalers read the picture as SDL would draw it.
                    texture = self.texture.sdl_texture(renderer);
                    // Frame Warp shifts the picture on its way into the upscaler, in the picture's own
                    // pixels; the upscaled picture is drawn as it is.
                    let warp = std::mem::take(&mut self.texture.warp);
                    let mut refused = None;
                    let high_bit_depth =
                        !texture.is_null() && upscale::is_high_bit_depth_format((*texture).format);
                    let output_linear = upscale::renderer_is_linear(renderer);
                    if !self.upscaler.as_ref().is_some_and(|u| {
                        u.matches(
                            input,
                            output,
                            self.settings.upscaling,
                            high_bit_depth,
                            output_linear,
                        )
                    }) {
                        self.upscaler = upscale::Upscaler::new(
                            renderer,
                            input,
                            output,
                            self.settings.upscaling,
                            high_bit_depth,
                        )
                        .map_err(|e| refused = Some(e))
                        .ok();
                    }
                    let drawn = match self.upscaler.as_mut() {
                        Some(u) => u.draw_warped(
                            renderer,
                            texture,
                            self.settings.upscale_sharpness,
                            &warp,
                            &mut self.texture.warp_mesh,
                        ),
                        None => Err(refused.unwrap_or_default()),
                    };
                    match drawn {
                        Ok(upscaled) => texture = upscaled,
                        Err(reason) => {
                            eprintln!(
                                "nightjar: GPU upscaling failed: {reason}; the stream continues with bilinear scaling"
                            );
                            self.texture.warp = warp;
                            self.upscaler = None;
                            self.upscale_failed = true;
                            self.show_toast(tr(
                                "GPU upscaling is unavailable; using bilinear scaling.",
                            ));
                        }
                    }
                } else {
                    self.upscaler = None;
                }
                let lut_active = self.lut.is_active();
                if self.flips_picture() && cfg!(target_os = "ios") {
                    if texture == self.texture.texture {
                        texture = self.texture.sdl_texture(renderer);
                    }
                    let source = self.texture.source_rect(texture);
                    let ten_bit = self.texture.is_ten_bit_source();
                    #[cfg(windows)]
                    let lut_drawn = lut_active
                        && self.lut.draw_video(
                            renderer,
                            texture,
                            source.as_ref(),
                            &dst,
                            true,
                            &self.texture.warp,
                            &mut self.texture.warp_mesh,
                            ten_bit,
                            None,
                        );
                    #[cfg(not(windows))]
                    let lut_drawn = lut_active
                        && self.lut.draw_video(
                            renderer,
                            texture,
                            source.as_ref(),
                            &dst,
                            true,
                            &self.texture.warp,
                            &mut self.texture.warp_mesh,
                            ten_bit,
                        );
                    if let Some(toast) = self.lut.take_draw_failure_toast() {
                        self.add_toast(toast);
                    }
                    if lut_drawn {
                        way = Way::Lut;
                    } else {
                        let src_ptr = source.as_ref().map_or(std::ptr::null(), std::ptr::from_ref);
                        SDL_RenderTextureRotated(
                            renderer,
                            texture,
                            src_ptr,
                            &dst,
                            180.0,
                            std::ptr::null(),
                            SDL_FLIP_NONE,
                        );
                    }
                } else if lut_active {
                    let ten_bit = self.texture.is_ten_bit_source();
                    #[cfg(windows)]
                    let lut_drawn = {
                        let can_direct_mat = self.texture.can_direct_materialize(texture);
                        if can_direct_mat {
                            let source = self.texture.source_rect(texture);
                            let warp_snapshot = self.texture.warp.clone();
                            let mut warp_mesh_unused = frame_warp::Mesh::default();
                            let video_tex = &mut self.texture;
                            let mut cb = |target: *mut SDL_Texture, linear: bool, headroom: f32| {
                                video_tex.materialize_direct_for_lut(
                                    renderer, texture, target, linear, headroom,
                                )
                            };
                            self.lut.draw_video(
                                renderer,
                                texture,
                                source.as_ref(),
                                &dst,
                                false,
                                &warp_snapshot,
                                &mut warp_mesh_unused,
                                ten_bit,
                                Some(&mut cb),
                            )
                        } else {
                            if texture == self.texture.texture {
                                texture = self.texture.sdl_texture(renderer);
                            }
                            // Never route an SDR P010 texture (e.g. AMF-enhanced 10-bit SDR if direct
                            // materialization failed) through SDL's generic PQ P010 converter.
                            let sdr_p010 = !texture.is_null()
                                && (*texture).format == SDL_PIXELFORMAT_P010
                                && !self.texture.is_hdr();
                            if sdr_p010 {
                                self.lut.note_draw_failure(
                                    "SDR P010 requires Direct3D 11 materialization",
                                );
                                false
                            } else {
                                let source = self.texture.source_rect(texture);
                                self.lut.draw_video(
                                    renderer,
                                    texture,
                                    source.as_ref(),
                                    &dst,
                                    false,
                                    &self.texture.warp,
                                    &mut self.texture.warp_mesh,
                                    ten_bit,
                                    None,
                                )
                            }
                        }
                    };
                    #[cfg(not(windows))]
                    let lut_drawn = {
                        if texture == self.texture.texture {
                            texture = self.texture.sdl_texture(renderer);
                        }
                        let source = self.texture.source_rect(texture);
                        self.lut.draw_video(
                            renderer,
                            texture,
                            source.as_ref(),
                            &dst,
                            false,
                            &self.texture.warp,
                            &mut self.texture.warp_mesh,
                            ten_bit,
                        )
                    };
                    if let Some(toast) = self.lut.take_draw_failure_toast() {
                        self.add_toast(toast);
                    }
                    if lut_drawn {
                        way = Way::Lut;
                    } else if self.draw_direct_fallback(renderer, &dst, texture) {
                        way = Way::Direct;
                    } else {
                        if texture == self.texture.texture {
                            texture = self.texture.sdl_texture(renderer);
                        }
                        let source = self.texture.source_rect(texture);
                        frame_warp::render_texture(
                            renderer,
                            texture,
                            source.as_ref(),
                            &dst,
                            &self.texture.warp,
                            &mut self.texture.warp_mesh,
                        );
                    }
                } else if self.draw_direct(renderer, &dst, texture) {
                    way = Way::Direct;
                } else {
                    if texture == self.texture.texture {
                        texture = self.texture.sdl_texture(renderer);
                    }
                    // The video texture's alignment padding stays out of the picture.
                    let source = self.texture.source_rect(texture);
                    frame_warp::render_texture(
                        renderer,
                        texture,
                        source.as_ref(),
                        &dst,
                        &self.texture.warp,
                        &mut self.texture.warp_mesh,
                    );
                }
                self.draw_lens(renderer, &dst, (w, h), texture, way, fresh);
            } else if !self.texture.draw(renderer, &dst) {
                eprintln!("nightjar: packed full-chroma presentation failed");
                self.exit = Some(Exit::Ended(Some(tr(PACKED_UNSHOWN).to_owned())));
            }
            let cursor_state = if self.cursor.draws_overlay() {
                self.ui_state(renderer)
            } else {
                std::ptr::null_mut()
            };
            let flipped = cfg!(target_os = "ios") && self.flips_picture();
            self.cursor
                .draw_overlay(renderer, &dst, input, flipped, cursor_state);
        }
    }

    /// Draws the texture and the overlay and presents. `fresh` is a whole newly decoded picture
    /// (for MetalFX reuse); `probe` reads the beam around the present; `due_us` is when the
    /// picture was due, for the wait's budget against the next one.
    fn render_flip(
        &mut self,
        renderer: *mut SDL_Renderer,
        draw_overlay: &mut impl FnMut(&mut Self, *mut SDL_Renderer),
        probe: bool,
        fresh: bool,
        due_us: Option<u64>,
    ) -> Flipped {
        if let Some(flipped) = self.monitor_flip(renderer, draw_overlay, probe, fresh) {
            return flipped;
        }
        let skips = probe
            && self.skip_over_waiting
            && !self.skipped.must_wait()
            && self.vrr.sync != present::VrrSync::Blank
            && self
                .pacer
                .skips_instead_of_waiting(self.plan.display.refresh_hz);
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        let refresh = match self.prepare_one_waiting(renderer, skips) {
            Ok(refresh) => refresh,
            Err(now) => {
                // The predicted end of a skipped draw anchors the retry on a still desktop.
                return Flipped {
                    kms_displayed: false,
                    issued_us: now,
                    returned_us: now,
                    scan: None,
                    refused: true,
                    present_failed: false,
                    device_lost: false,
                };
            }
        };
        let draws = self.frame_gen_draws();
        // SAFETY: drawing on a live renderer.
        unsafe { self.draw_stream(renderer, probe, fresh) };
        draw_overlay(self, renderer);
        self.frame_gen_drew(draws);
        // The display probe reads the scan line around the present (nothing without a VRR check or
        // VRR sync on the scan).
        if let (Some(topic), true, true) =
            (display_probe(&self.vrr), probe, self.race_probe.is_none())
        {
            self.race_probe = Some(race_probe::RaceProbe::begin(
                renderer,
                self.vrr.probe_tears(self.pacer.mode),
                f64::from(self.facts.fps),
                topic,
            ));
        }
        // Keys, clicks and controllers leave from their own threads while V-Sync holds the present,
        // and while a VRR present waits for the picture's drawing and the scan under way: nearly
        // every present of a stream at the display's top rate does, for most of a scan. So does a
        // VRR present with sync interval 1 once Tear-free VRR turned to it, or when the wait would
        // cost the next picture its turn (`scan_sync::ScanWait::Latch`), in the swap chain.
        let mode_tears = self.pacer.mode != PacingMode::Vsync;
        // And one for the pointer.
        #[cfg(windows)]
        let pointer_latches = !probe && self.pointer_refresh.latches();
        #[cfg(not(windows))]
        let pointer_latches = false;
        let holds = !mode_tears
            || pointer_latches
            || self.vrr.distrusted
            || (cfg!(any(
                target_os = "macos",
                target_os = "ios",
                target_os = "tvos"
            )) && self.pacer.mode == PacingMode::HostTimes)
            || self.vrr.sync == present::VrrSync::Present1
            || (probe
                && matches!(
                    self.vrr.sync,
                    present::VrrSync::Blank | present::VrrSync::Scan
                ))
            || (probe
                && self.pacer.mode == PacingMode::HostTimes
                && self.keeper_on
                && self.repeats.by_stream());
        if holds {
            // SAFETY: a live renderer.
            self.direct_motion.presenting(Some(
                self.direct_rules(unsafe { SDL_GetRenderWindow(renderer) }),
            ));
        }
        let latch = if probe {
            self.wait_out_scan(renderer, due_us)
        } else {
            pointer_latches
        };
        let beam_before = self
            .race_probe
            .as_ref()
            .filter(|_| probe)
            .and_then(race_probe::RaceProbe::before);
        #[cfg(target_os = "linux")]
        if probe {
            // SAFETY: a live renderer.
            self.glass
                .request(unsafe { SDL_GetRenderWindow(renderer) }, session::now_us());
        }
        #[cfg(target_os = "linux")]
        {
            self.window_target.before_present(
                renderer as usize,
                crate::sdl::window_target_frames(renderer),
            );
            // The host's mastering metadata for an HDR10 swapchain, again when it or the peak changes.
            // Once HDR stops, the swapchain gets unknown metadata instead of keeping the last stream's.
            let stream = self.texture.hdr_metadata().map(|m| {
                crate::sdl::swapchain_hdr_metadata(&m, crate::sdl::output_peak_nits(renderer))
            });
            if let Some(metadata) = swapchain_metadata_change(stream, self.swapchain_hdr_metadata) {
                if crate::sdl::output_decision() == Some(Ok(crate::handheld::Output::Pq)) {
                    match metadata {
                        Some(m) => eprintln!(
                            "nightjar: HDR10 swapchain metadata: mastering {:.4}-{:.0} nits, MaxCLL {:.0}, MaxFALL {:.0}",
                            m.min_luminance,
                            m.max_luminance,
                            m.max_content_light_level,
                            m.max_frame_average_light_level
                        ),
                        None => eprintln!(
                            "nightjar: HDR10 swapchain metadata: unknown (none passed on)"
                        ),
                    }
                }
                // SAFETY: a live renderer.
                crate::sdl::set_swapchain_hdr_metadata(
                    unsafe { SDL_GetRenderWindow(renderer) },
                    metadata,
                );
                self.swapchain_hdr_metadata = Some(metadata);
            }
        }
        if self.check_render_device_lost() {
            if holds {
                self.direct_motion.presenting(None);
            }
            let now = session::now_us();
            return Flipped {
                kms_displayed: false,
                issued_us: now,
                returned_us: now,
                scan: None,
                refused: false,
                present_failed: false,
                device_lost: true,
            };
        }
        // With Frame Warp the hold came before its shift (`present`).
        if probe && self.frame_warp.is_none() {
            self.hold_for_turn(renderer);
        }
        let fills = self.frame_gen_fills();
        let issued_us = session::now_us();
        let late = self.frame_gen_too_late(issued_us);
        #[cfg(target_os = "linux")]
        if fills && !late {
            self.glass.request_generated(issued_us);
        } else if !probe && !fills {
            self.glass.request_held(issued_us);
        }
        let blank = if late {
            None
        } else {
            self.blank_present(renderer, probe || fills)
        };
        // SAFETY: a live renderer.
        let mut latched = false;
        let (refused, present_failed) = unsafe {
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            let done = if late {
                present::NoWait::Refused
            } else if blank.is_some() {
                present::NoWait::Failed
            } else {
                self.present_one_waiting(renderer, skips, refresh)
            };
            #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
            let done = if late {
                present::NoWait::Refused
            } else if skips {
                present::present_without_waiting(
                    renderer,
                    self.skipped.hold(),
                    self.plan.display.refresh_hz,
                )
            } else if fills && !mode_tears && blank.is_none() {
                // Now or not at all: behind another picture it would take the next one's refresh.
                present::present_without_waiting(
                    renderer,
                    Duration::ZERO,
                    self.plan.display.refresh_hz,
                )
            } else if let Some(limit) = self
                .reading_wait
                .limit(self.plan.display.refresh_hz)
                .filter(|_| {
                    blank.is_none()
                        && !latch
                        && direct_motion::reads_input()
                        && present::presents_at_vsync(renderer)
                })
            {
                // Windows gives this thread keys and clicks the filter would send: it waits for its
                // turn itself, reading them, where DXGI's own wait would keep them.
                let done =
                    present::present_without_waiting(renderer, limit, self.plan.display.refresh_hz);
                self.reading_wait.done(done)
            } else {
                present::NoWait::Failed
            };
            if skips {
                self.no_wait_present = !matches!(done, present::NoWait::Failed);
            }
            let failed = if let Some(ok) = blank {
                !ok
            } else {
                match done {
                    present::NoWait::Shown | present::NoWait::Refused => false,
                    present::NoWait::PresentFailed => true,
                    present::NoWait::Failed => {
                        // Sync interval 1 shows the picture whole at the next refresh when the wait for
                        // the scan would have cost the next picture its turn (`scan_sync::scan_wait`).
                        latched = latch && present::present_adaptive(renderer, true);
                        !latched && !SDL_RenderPresent(renderer)
                    }
                }
            };
            (done == present::NoWait::Refused, failed)
        };
        let device_lost =
            crate::render_device::after_present_lost(present_failed, &self.plan.device);
        if device_lost {
            self.note_render_device_lost(crate::render_device::lost_reason().into());
        } else if !refused && !present_failed {
            self.texture.mark_d3d11_flushed();
            #[cfg(target_os = "linux")]
            if !skips || !self.no_wait_present {
                phase::note_external_present();
            }
        }
        #[cfg(windows)]
        if present_failed {
            self.texture.release_back_buffers();
            self.last_output_size = (0, 0);
        }
        // A generated picture the display did not take left everything as it was.
        let unfilled = fills && refused;
        if !unfilled {
            self.flip_guard.last_flip_us = Some(issued_us);
            self.flip_guard.last_flip_latched = latched;
        }
        if latched && probe {
            self.scan_tally.latched += 1;
        }
        let returned_us = session::now_us();
        if let Some(warp) = self.frame_warp.as_mut().filter(|_| !unfilled) {
            warp.presented(returned_us);
        }
        #[cfg(target_os = "linux")]
        if !device_lost {
            self.window_target
                .after_present(crate::sdl::window_target_frames(renderer));
            self.video_only_presented(renderer);
        }
        if holds {
            self.direct_motion.presenting(None);
        }
        let (fps, probe_tears) = (
            f64::from(self.facts.fps),
            self.vrr.probe_tears(self.pacer.mode),
        );
        let scan = self
            .race_probe
            .as_mut()
            .filter(|_| probe && !refused && !device_lost)
            .map(|probe| {
                probe.after_present(renderer, beam_before, probe_tears, fps);
                probe.report(beam_before)
            });
        Flipped {
            kms_displayed: false,
            issued_us,
            returned_us,
            scan,
            refused,
            present_failed,
            device_lost,
        }
    }

    /// Phase lock: a picture about to be shown reports how long it waits for the display's
    /// latch, once, so a host that takes the report times its frames to land just before it. In
    /// split screen each side reports for its own PC against the one display both share.
    pub(super) fn sample_phase(
        &mut self,
        renderer: *mut SDL_Renderer,
        p: &mut present::Pending,
        begin: u64,
    ) {
        if self.phase_lock_enabled() && self.focused && !self.menu_visible {
            if !p.phase_sampled {
                p.phase_sampled = true;
                // A picture has to make its path's deadline, which comes before the refresh.
                let refresh_hz = self.active_refresh_hz();
                let skipping = self.no_wait_present
                    && !self.skipped.waits()
                    && self.pacer.skips_instead_of_waiting(refresh_hz);
                let exclusive = exclusive_fullscreen(renderer);
                let held = self.vrr.held(self.pacer.mode);
                let fallback_refresh_ns = (1e9 / f64::from(refresh_hz.max(1.0))).round() as i64;
                #[cfg(target_os = "linux")]
                let refresh_ns = if self.kms_engaged() {
                    fallback_refresh_ns
                } else {
                    self.glass
                        .refresh_ns(refresh_hz)
                        .unwrap_or(fallback_refresh_ns)
                };
                #[cfg(not(target_os = "linux"))]
                let refresh_ns = fallback_refresh_ns;
                let refresh_us = ((refresh_ns + 500) / 1000).max(1) as u64;
                // A hold longer than a report's period (20 fps held 3 refreshes of 60 Hz) reports
                // over a refresh instead.
                let mut report_held = if self.held_report_refresh {
                    1
                } else {
                    nightjar_policy::vsync::report_refreshes(held, refresh_ns.max(1) as u64)
                };
                // Elsewhere a held stream's grid is the clocked one (`phase::HeldClock`); separate
                // whether a valid physical hold anchor exists from whether `held` fits inside a
                // single wire phase report (`report_held`).
                let has_hold_anchor = cfg!(windows)
                    || (held > 1 && self.held_clock.has_anchor(begin, held, refresh_ns));
                let clocked = if !cfg!(windows) && report_held > 1 {
                    self.held_clock.timing_ns(begin, report_held, refresh_ns)
                } else {
                    None
                };
                if !cfg!(windows) && held > 1 && clocked.is_none() {
                    report_held = 1;
                }
                // Split screen with VRR: the side beside the one that presents is shown at that
                // side's presents, so they are its latches (`split::SplitView::clock`).
                let beside_clock = self
                    .split
                    .as_ref()
                    .and_then(|state| state.view)
                    .filter(|view| !view.presents && self.pacer.mode != PacingMode::Vsync)
                    .and_then(|view| view.clock);
                let timing = beside_clock.or(clocked).or_else(|| {
                    self.display_timing(renderer, begin, refresh_hz, report_held, true)
                });
                // Fractional V-Sync: the lock aims at the hold's own target, the present lead
                // (`phase::held_present_lead_us`, the guard `held_guard_us` into the refresh), not at
                // the deadline the turn must make: aimed at the deadline, the host delivered the
                // picture after the refresh that opens its turn, so the hold never waited and its
                // present raced the refresh.
                let aim_us = if held > 1 && has_hold_anchor {
                    phase::held_present_lead_us(refresh_us, self.held_guard_us) as i64
                } else if let Some(aim_us) = self.pacer.grid_aim_us() {
                    aim_us
                } else {
                    let deadline_us = self.deadline_us(renderer, refresh_hz);
                    #[cfg(target_os = "linux")]
                    let wayland = crate::sdl::video_driver_is("wayland");
                    #[cfg(not(target_os = "linux"))]
                    let wayland = false;
                    let quickest = cfg!(target_os = "linux")
                        && !wayland
                        && !self.settings.frame_pacing.forces_vsync();
                    present::phase_lock_aim_us(quickest, skipping, exclusive, deadline_us)
                };
                let timing = phase::aimed(timing, aim_us);
                // Steady-report suppression requires a miss signal (`MissWatch` -> `phase.missed()`)
                // so real refresh misses break through immediately; only Windows has `MissWatch`.
                let steady_windows = if cfg!(windows) && skipping {
                    self.phase_steady_windows
                } else {
                    0
                };
                if let Some(report) =
                    self.phase
                        .sample(p.decoded.ready_us, begin, timing, steady_windows)
                {
                    if self.timing_csv.is_some() {
                        eprintln!(
                            "nightjar: phase report: lead {} us, spread {} us, period {} us, aim {aim_us} us, held {held}",
                            report.lead_ns / 1000,
                            report.spread_ns / 1000,
                            report.period_ns / 1000
                        );
                    }
                    if self
                        .session
                        .send(ClientMessage::PhaseLockReport(report))
                        .is_ok()
                    {
                        self.phase_reported = true;
                    }
                }
            }
        } else {
            self.phase.reset();
            self.maybe_release_phase_lock();
        }
    }

    /// Counts a picture that reached the screen: the window's figures, the doctor's display time,
    /// the timing CSV's row and the latencies. Both sides of a split screen count theirs after
    /// the one present that showed them.
    pub(super) fn record_shown(&mut self, p: present::Pending, at: Shown) {
        #[cfg(target_os = "ios")]
        if std::mem::take(&mut self.mobile.awaiting_picture)
            && self
                .toast
                .as_ref()
                .is_some_and(|(text, _)| text == tr("Reconnecting…"))
        {
            self.toast = None;
            self.needs_redraw = true;
        }
        let presented = at.returned_us;
        let w = &mut self.window;
        w.shown += 1;
        let (drawing, present_call) = frame_shares(at.begin_us, at.issued_us, at.returned_us);
        w.render_us += drawing;
        w.present_us += present_call;
        if let Some(wait) = display_wait_us(
            p.decoded.ready_us,
            at.begin_us,
            at.issued_us,
            at.returned_us,
        ) {
            w.display_wait_us += wait;
            w.display_wait_n += 1;
        }
        w.hold_us += p.hold_us;
        w.late += u32::from(p.late);
        w.network_us += p.decoded.enqueue_us.saturating_sub(p.decoded.receive_us);
        w.network_n += 1;
        // While the glass times arrive, they give the display time instead of the present call.
        // Only Linux on Wayland has them: on Windows and X11 the doctor's display time still
        // ends at the present call, so the platforms' figures differ by the compositor's part.
        self.doctor.shown(
            p.decoded.host_latency,
            if at.to_glass { 0 } else { p.decoded.ready_us },
            presented,
        );
        self.tips.picture(
            p.decoded.enqueue_us,
            p.decoded.ready_us,
            (!at.to_glass).then_some(presented),
        );
        if let Some(csv) = &self.timing_csv {
            let d = &p.decoded;
            csv.row(crate::timing_csv::Row {
                number: d.number,
                rtp: d.rtp,
                receive_us: d.receive_us,
                enqueue_us: d.enqueue_us,
                input_us: d.input_us,
                output_us: d.ready_us,
                render_us: presented,
                host_latency: d.host_latency,
                drops: self.shared.counters.replaced.load(Ordering::Relaxed),
                clock: self
                    .offset
                    .offset_at(d.enqueue_us as i64)
                    .zip(self.offset.rtt_us()),
                early: d.early,
                first_block_us: d.first_block_us,
                scan: at.scan.unwrap_or_default(),
                due_us: p.present_us,
                begin_us: at.begin_us,
                flip: at.flip,
            });
        }
        let host_us = self.rtp_clock.host_us(p.decoded.rtp);
        if let Some(offset) = self.offset.offset_at(presented as i64) {
            let latency = presented as i64 - (host_us + offset);
            if (0..2_000_000).contains(&latency) {
                w.latency_us += latency;
                w.latency_n += 1;
            }
        }
        let capture_host_us = if p.decoded.capture_start_host_us != 0 {
            Some(p.decoded.capture_start_host_us)
        } else {
            u64::try_from(host_us).ok().filter(|&us| us > 0)
        };
        // Without a decode time it waited while the window was minimized (`render::unseen`).
        if let Some(host_capture_us) = capture_host_us.filter(|_| p.decoded.ready_us != 0) {
            let now_us = session::now_us();
            if let Some(estimate) = self.capture_clock.estimate(now_us, host_capture_us) {
                let id = u64::from(p.decoded.number);
                self.capture_latency
                    .record_submit(Some(id), presented, host_capture_us, estimate);
                if at.kms_displayed {
                    self.capture_latency.record_display(id, presented, 0);
                }
            }
        }
        // A picture on a display plane stays out of the decoder's pool while it shows.
        #[cfg(target_os = "linux")]
        if let Some(kms) = self.kms.as_mut().filter(|kms| kms.engaged()) {
            kms.keep(p);
        }
    }

    pub(super) fn handle_upload_failure(&mut self, p: &present::Pending) {
        if p.decoded.setup.format & VIDEO_FORMAT_MASK_PYROWAVE != 0 {
            self.end_pyrowave_unshown();
        } else if p.decoded.setup.chroma_packing != 0 {
            eprintln!(
                "nightjar: packed full-chroma reconstruction failed: the decoded planes, GPU, or HDR output are unsupported"
            );
            self.exit = Some(Exit::Ended(Some(tr(PACKED_UNSHOWN).to_owned())));
        } else {
            // A picture format this presenter cannot show: after a few in a row the decoder
            // gives way as a refused one does (the next backend, then software, from a key
            // frame), saying so; when software's cannot be shown either, the stream ends.
            let reason = self.texture.failure.take();
            if let Some(ready_us) = self.unshown.failed(p.decoded.ready_us) {
                eprintln!(
                    "nightjar: {UNSHOWN_BEFORE_FALLBACK} {} pictures in a row could not be shown ({}); the decoder gives way",
                    p.decoded.picture.format_name(),
                    reason.as_deref().unwrap_or("no reason given")
                );
                self.shared
                    .present_refused
                    .store(ready_us, Ordering::Relaxed);
            }
        }
    }

    /// The pictures the compositor answered for since the last look: the doctor's display time runs
    /// to the glass, and the next held picture's turn counts from there.
    #[cfg(target_os = "linux")]
    pub(super) fn take_glass_answers(&mut self) {
        self.glass
            .set_refresh_us(self.plan.display.refresh_interval_us());
        let refresh_us = refresh_period_us(self.active_refresh_hz());
        for shown in self.glass.poll(session::now_us()) {
            self.even_refresh.answered(shown, refresh_us);
            if matches!(
                shown.frame,
                wl_presentation::GENERATED | wl_presentation::HELD
            ) {
                continue;
            }
            if self.vrr.check
                && self.vrr.fallback == PacingMode::Vsync
                && self.pacer.mode == PacingMode::HostTimes
                && self.settings.fractional_vsync
                && let Some(probe) = self.race_probe.as_mut()
                && let Some(hz) = self.plan.display.reported_refresh_hz()
            {
                probe.observe_wayland(shown, hz, self.shared.fps_millihz.load(Ordering::Relaxed));
            }
            let Some(answer) = crate::timing_csv::Glass::presented(shown) else {
                continue;
            };
            if let Some(glass_us) = answer.at_us {
                self.doctor.shown(0, shown.ready_us, glass_us);
                self.tips.on_glass(shown.ready_us, glass_us);
                self.held_clock.shown(shown.frame, glass_us);
                if let Some(own) = self.frame_gen.as_mut() {
                    own.shared.seen(shown.frame, glass_us);
                }
                self.capture_latency
                    .record_display(u64::from(shown.frame), glass_us, 0);
            }
            if let Some(csv) = &self.timing_csv {
                csv.glass(answer);
            }
        }
        let generated = self.glass.take_generated();
        if let Some(own) = self.frame_gen.as_mut() {
            own.shared.generated_seen(generated);
        }
    }

    /// Shows the due picture, if any. Returns whether something was drawn.
    pub fn present(
        &mut self,
        renderer: *mut SDL_Renderer,
        mut draw_overlay: impl FnMut(&mut Self, *mut SDL_Renderer),
    ) -> bool {
        phase::clear_frame_egl_sync();
        if self.exit.is_some()
            || self.check_render_device_lost()
            || self.rests_unseen(renderer, self.draws_unseen())
        {
            return false;
        }
        self.follow_pointer_with_sprite(renderer);
        // The planes gave up, or a color LUT took the pictures from them: the renderer shows them.
        if self.reported_on_planes != self.kms_usable() {
            self.send_display_caps(renderer);
        }
        // An HDR stream whose output stops showing HDR for a held second plays on in SDR: an HDR10
        // picture is drawn tone mapped to the output (SDL's draw of the texture, or the direct and
        // plane passes, with SDL's tone map to the output's headroom), and HDR output that comes
        // back for a held second is used again. A display plane shows HDR itself.
        if self.hdr_output.is_some() && !self.kms_usable() {
            let shown = crate::sdl::hdr_available(renderer);
            if let Some(on) = self
                .hdr_output
                .as_mut()
                .and_then(|output| output.observe(shown, Instant::now()))
            {
                eprintln!(
                    "nightjar: an HDR stream's output is now {}",
                    if on { "HDR" } else { "SDR, tone mapped" }
                );
                self.show_toast(if on {
                    tr("HDR is back on this display.")
                } else {
                    tr("This display stopped showing HDR. The stream is drawn in SDR.")
                });
                self.needs_redraw = true;
            }
            #[cfg(target_os = "linux")]
            {
                let lost = self.hdr_output.is_some_and(|output| !output.shown);
                self.needs_redraw |= crate::sdl::stream_white(renderer, lost);
            }
        }
        // After a pause the last picture's answer has long been there: read before `sync_vrr` asks
        // whether the display still tells its times.
        #[cfg(target_os = "linux")]
        self.take_glass_answers();
        self.sync_vrr(renderer, false);
        #[cfg(target_os = "linux")]
        self.leave_tearing(renderer);
        self.tell_slower_games();
        if !self.phase_lock_enabled() {
            self.phase.reset();
            self.maybe_release_phase_lock();
        }
        self.sync_keeper();
        self.frame_gen_look(renderer);
        let wireless =
            self.plan.network.wifi || self.plan.network.cellular || self.plan.network.metered;
        let profile = present::select_link_profile(
            wireless,
            self.plan.network.error.is_some(),
            self.offset.rtt_us(),
        );
        self.pacer.set_link_profile(profile);
        let now = session::now_us();
        #[cfg(target_os = "linux")]
        if self.should_defer_kms_commit(now) {
            return false;
        }
        #[cfg(target_os = "linux")]
        {
            self.sync_turns(renderer);
            if self.glass_turn_us(now).is_some() {
                return false;
            }
        }
        let overdue = self.skipped.take_due(now);
        #[cfg(target_os = "linux")]
        let kms_late_commit = !self.menu_visible
            && self.vrr.held(self.pacer.mode) <= 1
            && self
                .kms
                .as_ref()
                .is_some_and(kms_scanout::Scanout::blocks_on_picture_flip);
        #[cfg(not(target_os = "linux"))]
        let kms_late_commit = false;
        let (picture, mut dropped) = self.pacer.take_due_for_kms(now, kms_late_commit);
        let (mut picture, replaced) =
            present::take_over_kept(picture, &mut self.skipped_picture, overdue);
        dropped += replaced;
        #[cfg(target_os = "linux")]
        if dropped > 0 && self.turns && self.pacer.bridges_gaps() {
            self.glass.left_out(now);
        }
        self.window.dropped_pacing += dropped;
        self.shared
            .counters
            .replaced
            .fetch_add(u64::from(dropped), Ordering::Relaxed);
        let mut has_picture = picture.is_some();
        if has_picture && self.pacer.host_grid() {
            self.sync_host_grid(renderer);
        }
        // With frame generation a redraw goes out with the next picture, not before it in its place.
        let redraw =
            self.needs_redraw && (has_picture || self.frame_gen_redraw_waits_us(now).is_none());
        // Without a picture or a redraw, the held picture may go out again: for a VRR panel
        // about to refresh by itself, or shifted anew by Frame Warp.
        let kept = !has_picture && !redraw && self.lfc_repeat(now);
        // Or moved on by frame generation, in a refresh no picture is expected for.
        let fills = self.frame_gen_begins(now, !has_picture && !redraw && !kept);
        let presents = has_picture || redraw || kept || fills || self.warp_repeat(now);
        // Or for the desktop's pointer, which a VRR screen shows moved only with a present.
        // Or before such a screen refreshes by itself, for an even rhythm.
        #[cfg(any(windows, target_os = "linux"))]
        let for_pointer = {
            // SAFETY: a live renderer, on the main thread.
            self.look_at_pointer(unsafe { SDL_GetRenderWindow(renderer) });
            !presents && self.pointer_refreshes()
        };
        #[cfg(not(any(windows, target_os = "linux")))]
        let for_pointer = false;
        #[cfg(target_os = "linux")]
        let for_rhythm = {
            self.learn_floor();
            !presents && self.even_due_us(now).is_some_and(|due| now >= due)
        };
        #[cfg(not(target_os = "linux"))]
        let for_rhythm = false;
        if !presents && !for_pointer && !for_rhythm {
            return false;
        }
        // The next answer says whether the desktop makes a picture a refresh one at a time, but for
        // two that are timed to meet.
        #[cfg(target_os = "linux")]
        {
            let repeat = for_rhythm && !for_pointer;
            let meets = self.even_refresh.goes_out(repeat);
            if repeat {
                self.glass.turn.repeats();
            }
            let since = picture.as_ref().map_or(now, |p| p.present_us);
            (self.glass.turn).since((self.turns && !meets).then_some(since));
            if let Some(p) = &picture {
                self.glass.turn.shows(p.decoded.number);
            }
        }
        // Attach DXGI's frame-latency waitable swapchain unconditionally so `SetMaximumFrameLatency(1)`
        // is always enforced on Windows D3D11 (preventing hidden 3-frame queuing on NoWait fallbacks),
        // while keeping `WaitForSingleObjectEx` strictly gated to blocking V-Sync presents (never in
        // Immediate / HostTimes / NoWait modes), with exact 1:1 wait-per-actual-Present credit
        // tracking and DirectMotion armed across the blocking wait.
        #[cfg(windows)]
        {
            if win_directflip::directflip_enabled() {
                let needs_probe = !self.waitable_probed
                    || self
                        .waitable_swapchain
                        .as_ref()
                        .is_some_and(|ws| !ws.matches(renderer));
                if needs_probe {
                    self.waitable_probed = true;
                    // SAFETY: `renderer` is the live D3D11 renderer on the presenting thread.
                    self.waitable_swapchain =
                        unsafe { win_directflip::native::WaitableSwapChain::attach(renderer) };
                    eprintln!(
                        "nightjar: windows presentation: {}",
                        direct::win_perf_mode_label(self.waitable_swapchain.is_some())
                    );
                }
                let no_wait = self.skip_over_waiting
                    && !self.skipped.must_wait()
                    && self
                        .pacer
                        .skips_instead_of_waiting(self.plan.display.refresh_hz);
                let waitable_allowed = win_directflip::waitable_wait_allowed(
                    self.pacer.mode == PacingMode::Vsync,
                    no_wait,
                    self.vrr.sync == present::VrrSync::Blank,
                );
                if waitable_allowed
                    && self
                        .waitable_swapchain
                        .as_ref()
                        .is_some_and(|ws| ws.should_wait(true))
                {
                    // A generated picture waits for no other.
                    if fills
                        && !self
                            .waitable_swapchain
                            .as_mut()
                            .is_some_and(|ws| ws.free_now())
                    {
                        self.frame_gen_refused();
                        return false;
                    }
                    // SAFETY: a live renderer.
                    let wait_window = unsafe { SDL_GetRenderWindow(renderer) };
                    self.direct_motion
                        .presenting(Some(self.direct_rules(wait_window)));
                    if let Some(ws) = self.waitable_swapchain.as_mut() {
                        ws.wait_default();
                    }
                    self.direct_motion.presenting(None);
                }
            }
        }
        let begin = session::now_us();
        // Resolve active 3D LUT BEFORE KMS scanout (`scan_out`) and texture upload (`direct_packed`).
        #[cfg(windows)]
        let current_enhancer_hdr = self.enhancer.as_ref().is_some_and(|e| e.sdr_to_hdr);
        #[cfg(not(windows))]
        let current_enhancer_hdr = false;
        // Only allow packed 4:4:4 mode changes right before a fresh picture upload. Retries of
        // a previously uploaded picture (`p.uploaded && self.uploaded_epoch == destroy_epoch()`)
        // or already-taken pictures must not destroy the retained packed reconstruction.
        let will_freshly_upload = picture.as_ref().is_some_and(|p| {
            let already_uploaded =
                p.uploaded && self.uploaded_epoch == self.texture.destroy_epoch();
            !already_uploaded && !p.decoded.picture.is_taken()
        });
        self.prepare_color_lut(
            renderer,
            will_freshly_upload
                .then(|| picture.as_ref().map(|p| &p.decoded))
                .flatten(),
            current_enhancer_hdr,
            will_freshly_upload,
        );
        let mut freshly_uploaded = false;
        let mut scanned_out = false;
        let kms_was_engaged = self.kms_engaged();
        let mut upload_failed: Option<present::Pending> = None;
        if let Some(p) = &mut picture {
            self.sample_phase(renderer, p, begin);
            // Only a picture on the screen counts as the stream's video (`has_picture`, the
            // no-video watchdog, `video_started`). A refused `skipped_picture` was already
            // uploaded into `self.texture` / `direct_planes` / `held`. After a texture reset,
            // only a picture that still owns its source can be uploaded again.
            if p.uploaded && self.uploaded_epoch != self.texture.destroy_epoch() {
                p.uploaded = false;
            }
            if p.uploaded {
                self.unshown.shown();
            } else if p.decoded.picture.is_taken() {
                has_picture = false;
            } else if self.scan_out(&p.decoded) {
                scanned_out = true;
                freshly_uploaded = true;
                self.unshown.shown();
                self.first_frame = true;
            } else if self.texture.upload_take(renderer, &mut p.decoded) {
                p.uploaded = true;
                self.uploaded_epoch = self.texture.destroy_epoch();
                self.frame_gen_uploaded(p.decoded.number);
                freshly_uploaded = true;
                self.unshown.shown();
                self.first_frame = true;
            } else {
                has_picture = false;
                let fallback_setup = p.decoded.setup;
                upload_failed = Some(present::Pending {
                    decoded: std::mem::replace(
                        &mut p.decoded,
                        super::pipeline::Decoded {
                            number: 0,
                            rtp: 0,
                            receive_us: 0,
                            enqueue_us: 0,
                            input_us: 0,
                            ready_us: 0,
                            host_latency: 0,
                            capture_start_host_us: 0,
                            early: 0,
                            first_block_us: 0,
                            setup: fallback_setup,
                            picture: crate::media::Picture::Taken,
                            visible: None,
                        },
                    ),
                    present_us: p.present_us,
                    hold_us: p.hold_us,
                    late: p.late,
                    uploaded: false,
                    phase_sampled: p.phase_sampled,
                    host_timed: p.host_timed,
                });
            }
        }
        if !has_picture {
            picture = None;
        }
        if let Some(failed) = upload_failed {
            self.handle_upload_failure(&failed);
        }
        #[cfg(target_os = "linux")]
        if let Some(p) = &picture {
            self.glass
                .next_picture(p.decoded.number, p.decoded.rtp, p.decoded.ready_us);
        }
        // Again before the present and its hold, which count the turn from the last picture's answer:
        // it comes at that picture's refresh, which may only just have been.
        #[cfg(target_os = "linux")]
        let to_glass = {
            self.take_glass_answers();
            self.glass.timing(session::now_us())
        };
        #[cfg(not(target_os = "linux"))]
        let to_glass = false;
        // The first prepare may have committed a different display mode. Apply its
        // VRR verdict before the first hold and flip. Later frames already did so above.
        #[cfg(target_os = "linux")]
        if !kms_was_engaged && self.kms_engaged() {
            self.scanout_changed(renderer, false);
        }
        // Fractional V-Sync holds the picture before Frame Warp's shift, so the shift is as fresh as
        // without the hold. Without Frame Warp it holds after the draw (`render_flip`, `kms_flip`),
        // whose time then stays out of the hold's margin.
        let held_before_draw =
            has_picture && self.frame_warp.is_some() && self.vrr.held(self.pacer.mode) > 1;
        // SAFETY: a live renderer.
        if self.exit.is_some() || self.check_render_device_lost() {
            return false;
        }
        let window = unsafe { SDL_GetRenderWindow(renderer) };
        if held_before_draw {
            self.hold_for_turn_lending(renderer, window);
        }
        let draw_begin_us = session::now_us();
        if self.kms_engaged() != kms_was_engaged {
            // Re-apply full capture state (not just `sync_cursor_mode`) so ending or re-entering
            // automatic mouse mode updates relative mouse mode, hides/shows SDL's cursor, and
            // re-syncs direct motion and pointer confinement (nightjar#293).
            self.set_capture(window, self.captured);
        }
        let had_redraw = std::mem::replace(&mut self.needs_redraw, false);
        self.monitor.redraw = had_redraw;
        // Latch the held picture's input after display setup and all pacing waits.
        let display = self.active_display();
        if let Some(warp) = self.frame_warp.as_mut() {
            if let Some(p) = &picture {
                warp.picture(p.decoded.number, p.decoded.ready_us);
            }
            warp.set_refresh_hz(display.refresh_hz);
            // SAFETY: the live renderer's window on the presenting thread.
            unsafe { warp.set_display(window, display.refresh_reported) };
            self.texture.warp = warp.draw();
        }
        let (flipped, by_kms) = match self.kms_flip(window, &mut draw_overlay, has_picture) {
            Some(flipped) => {
                if scanned_out && let Some(p) = &mut picture {
                    p.uploaded = true;
                }
                (flipped, true)
            }
            None => {
                // A failed prepare, or a failed flip even on the first frame, hands
                // presentation back to SDL. Reapply the interval to its swap chain.
                #[cfg(target_os = "linux")]
                if kms_was_engaged || scanned_out {
                    self.scanout_changed(renderer, true);
                }
                if scanned_out && let Some(p) = picture.as_mut() {
                    if !p.decoded.picture.is_taken()
                        && self.texture.upload_take(renderer, &mut p.decoded)
                    {
                        p.uploaded = true;
                        self.uploaded_epoch = self.texture.destroy_epoch();
                        self.frame_gen_uploaded(p.decoded.number);
                    } else {
                        if let Some(failed) = picture.take() {
                            self.handle_upload_failure(&failed);
                        }
                        has_picture = false;
                        freshly_uploaded = false;
                    }
                }
                (
                    self.render_flip(
                        renderer,
                        &mut draw_overlay,
                        has_picture,
                        freshly_uploaded,
                        picture.as_ref().map(|p| p.present_us),
                    ),
                    false,
                )
            }
        };
        if flipped.device_lost {
            return true;
        }
        if let Some(state) = self.split.as_mut() {
            state.last_flip = Some(
                (!flipped.refused && !flipped.present_failed)
                    .then_some((flipped.issued_us, flipped.returned_us)),
            );
        }
        if !flipped.refused && !flipped.present_failed {
            #[cfg(windows)]
            if let Some(ws) = self.waitable_swapchain.as_mut() {
                ws.note_presented();
            }
            if let Some(frame) = picture.as_ref().and_then(|p| p.decoded.picture.frame()) {
                frame.mark_d3d11_flushed();
            }
        }
        #[cfg(target_os = "linux")]
        if by_kms && !flipped.refused {
            self.kms_last_flip_us = Some(flipped.returned_us);
        }
        // The draw after the hold, which the hold's margin has to leave time for.
        if held_before_draw && !flipped.refused {
            self.held_draw
                .record(flipped.issued_us.saturating_sub(draw_begin_us));
        } else if self.frame_warp.is_none() {
            self.held_draw.reset();
        }
        // A held stream's turns count from its pictures, not its redraws (`phase::HeldAnchor`).
        if let Some(p) = picture.as_ref().filter(|_| {
            !flipped.refused && !flipped.present_failed && self.vrr.held(self.pacer.mode) > 1
        }) {
            if cfg!(windows) {
                self.held_anchor
                    .presented(phase::last_present_count(renderer));
            } else {
                self.held_clock.presented(p.decoded.number);
                // A KMS commit returns at the refresh that shows it.
                if by_kms {
                    self.held_clock.shown(p.decoded.number, flipped.returned_us);
                }
            }
        }
        // Every present starts a scan on a display that refreshes on present.
        let failed = flipped.refused || flipped.present_failed;
        if let Some(keeper) = (self.keeper.as_mut()).filter(|_| self.keeper_on && (!failed || kept))
        {
            match &picture {
                _ if failed => keeper.redrawn(flipped.returned_us),
                Some(p) => {
                    keeper.picture(flipped.issued_us, (p.decoded.number, p.decoded.rtp));
                }
                None if kept => keeper.repeated(flipped.issued_us),
                None => keeper.redrawn(flipped.issued_us),
            }
        }
        if fills && (flipped.refused || flipped.present_failed) {
            // No picture of the stream's own was in it: nothing is tried again or counted. A redraw
            // that went along waits for the next.
            self.needs_redraw |= had_redraw;
            self.frame_gen_refused();
            return true;
        }
        #[cfg(any(windows, target_os = "linux"))]
        if (for_pointer || for_rhythm) && (flipped.refused || flipped.present_failed) {
            // Nor was one in a present for the pointer or the rhythm: the pictures' own pacing
            // learns nothing.
            self.needs_redraw |= had_redraw;
            self.pointer_refresh.refused(flipped.returned_us);
            return true;
        }
        if flipped.refused {
            if had_redraw {
                self.needs_redraw = true;
            }
            self.skipped_picture = picture;
            let (refresh_us, was_waiting) = (
                (1_000_000.0 / self.plan.display.refresh_hz.max(1.0)) as u64,
                self.skipped.waits(),
            );
            if let Some(hold) =
                self.skipped
                    .skipped(flipped.returned_us, self.pacer.frame_us(), refresh_us)
            {
                eprintln!(
                    "nightjar: pacing: many presents find the last picture waiting, each now tries for {hold:?}"
                );
            } else if !was_waiting && self.skipped.waits() {
                eprintln!(
                    "nightjar: pacing: presents still refused after a whole refresh, waiting for each picture's turn"
                );
            }
            return true;
        }
        #[cfg(any(windows, target_os = "linux"))]
        {
            let bytes = (picture.as_ref()).map(|p| self.shared.frame_sizes.of(p.decoded.number));
            self.pointer_refresh.presented(flipped.issued_us, bytes);
            self.pointer_refresh.count += u64::from(for_pointer);
        }
        #[cfg(target_os = "linux")]
        {
            if for_rhythm && !for_pointer {
                self.even_refresh.repeat(flipped.issued_us);
            }
            if let Some(p) = &picture
                && !flipped.refused
                && !flipped.present_failed
            {
                let stamp = (p.decoded.number, p.decoded.rtp);
                self.even_refresh
                    .picture(stamp, p.present_us, self.floor_us());
            }
        }
        // A redraw for the menu or the overlay leaves a kept picture to be shown and counted.
        self.overlay_redraw_at = None;
        if has_picture && !flipped.present_failed {
            match self.skipped.shown() {
                present::ShownOutcome::Unchanged => {}
                present::ShownOutcome::ResumedNoWait => {
                    eprintln!(
                        "nightjar: pacing: trying no-wait presents again (hold {:?})",
                        self.skipped.hold()
                    );
                }
                present::ShownOutcome::Shortened(hold) => {
                    eprintln!(
                        "nightjar: pacing: presents stopped waiting, each now tries for {hold:?}"
                    );
                }
            }
        }
        #[cfg(target_os = "linux")]
        if has_picture && !by_kms {
            let total_replaced = self.shared.counters.replaced.load(Ordering::Relaxed);
            self.watch_gamescope_fifo(
                renderer,
                flipped.issued_us,
                flipped.returned_us,
                dropped,
                total_replaced,
            );
        }
        if !flipped.present_failed {
            self.frame_gen_presented(
                renderer,
                flipped.issued_us,
                picture.as_ref().map(|p| &p.decoded),
            );
        }
        let presented = flipped.returned_us;
        let scan = flipped.scan;
        let watches = cfg!(windows)
            && has_picture
            && self.no_wait_present
            && !self.skipped.waits()
            && self
                .pacer
                .skips_instead_of_waiting(self.plan.display.refresh_hz);
        let mut flip = if (self.timing_csv.is_some() || watches) && picture.is_some() {
            phase::present_stats(renderer)
        } else {
            Default::default()
        };
        (flip.held_wait_us, flip.issued_us) = (self.held_wait_us.take(), flipped.issued_us);
        if watches {
            let refresh_us = (1_000_000.0 / self.plan.display.refresh_hz.max(1.0)) as u64;
            self.miss_watch
                .presented(flip.present_count, flipped.issued_us);
            if self.miss_watch.seen(flip, refresh_us) {
                self.phase.missed();
                if let Some(hold) = self.skipped.missed(self.pacer.frame_us(), refresh_us) {
                    eprintln!(
                        "nightjar: pacing: many pictures miss their refresh here, each now waits its turn ({hold:?})"
                    );
                }
            }
        }
        #[cfg(windows)]
        self.note_screen_time(picture.as_ref(), &flipped, flip);
        if let Some(p) = picture {
            self.record_shown(
                p,
                Shown {
                    begin_us: begin,
                    issued_us: flipped.issued_us,
                    returned_us: presented,
                    scan,
                    flip,
                    to_glass,
                    kms_displayed: flipped.kms_displayed,
                },
            );
        }
        true
    }

    /// Tells the `evenness:` line's figures about a present, with what was read for it anyway: the
    /// scan line where the display follows the presents, DXGI's statistics with V-Sync.
    #[cfg(windows)]
    fn note_screen_time(
        &mut self,
        picture: Option<&present::Pending>,
        flipped: &Flipped,
        flip: crate::timing_csv::Flip,
    ) {
        let Some(p) = picture.filter(|_| !flipped.present_failed) else {
            self.screen_times.redrawn();
            return;
        };
        let line = flipped.scan.and_then(|scan| scan.line);
        let beam = self
            .race_probe
            .as_ref()
            .and_then(race_probe::RaceProbe::following_beam);
        let told = match (line, beam) {
            (Some(line), Some(beam)) => {
                screen_times::Told::Scan(screen_times::Reading::new(&beam, line))
            }
            _ if self.pacer.mode == PacingMode::Vsync => screen_times::Told::Refresh(flip),
            _ => screen_times::Told::Nothing,
        };
        self.screen_times.presented(
            (p.decoded.number, p.decoded.rtp),
            flipped.issued_us,
            flipped.returned_us,
            pump::refresh_period_us(self.plan.display.refresh_hz),
            told,
        );
    }

    #[cfg(target_os = "linux")]
    pub(super) fn scanout_changed(&mut self, renderer: *mut SDL_Renderer, returning_to_sdl: bool) {
        self.kms_last_flip_us = None;
        if let Some(kms) = self.kms.as_mut() {
            kms.reset_late_commit();
        }
        self.race_probe = None;
        self.phase.reset();
        (self.held_anchor, self.held_clock, self.held_stats) = Default::default();
        self.pacer
            .set_min_interval_us(self.active_display().refresh_interval_us().unwrap_or(0));
        self.sync_vrr(renderer, returning_to_sdl);
        self.maybe_release_phase_lock();
    }

    /// Shows the readied picture on its display plane, the overlay drawn into its own plane above
    /// it, in one commit; None while the planes do not show the stream, or when they just gave up
    /// (then the renderer draws this frame).
    #[cfg(target_os = "linux")]
    fn kms_flip(
        &mut self,
        window: *mut SDL_Window,
        draw_overlay: &mut impl FnMut(&mut Self, *mut SDL_Renderer),
        picture: bool,
    ) -> Option<Flipped> {
        if lut::gates_direct_paths(self.lut.is_active()) {
            if let Some(kms) = self.kms.as_mut().filter(|k| k.engaged()) {
                kms.give_up("3D LUT color calibration uses the renderer");
            }
            return None;
        }
        if !self.kms_engaged() {
            return None;
        }
        let meshes = self.draws_overlay_meshes();
        match self
            .kms
            .as_ref()
            .and_then(kms_scanout::Scanout::overlay_target)
            .filter(|_| meshes)
        {
            Some(overlay) => draw_overlay(self, overlay),
            None => {
                if let Some(kms) = self.kms.as_mut() {
                    kms.overlay_hidden();
                }
            }
        }
        // Keys, clicks and controllers leave from their own threads while fractional V-Sync holds the
        // picture or the KMS commit can block on a refresh, as in the renderer's present (`render_flip`);
        // the overlay is drawn before. With Frame Warp the hold came before its shift and gave the
        // input back (`hold_for_turn_lending`), so it is lent again only for the commit's wait.
        let holds = picture && self.vrr.held(self.pacer.mode) > 1;
        let lends = holds
            || self
                .kms
                .as_ref()
                .is_some_and(kms_scanout::Scanout::may_block);
        if lends {
            self.direct_motion
                .presenting(Some(self.direct_rules(window)));
        }
        // KMS has no margin to call for a renderer: `held_margin_us` answers before it would.
        if holds && self.frame_warp.is_none() {
            self.hold_for_turn(std::ptr::null_mut());
        }
        let issued_us = session::now_us();
        let committed = self
            .kms
            .as_mut()
            .map_or(Ok(false), kms_scanout::Scanout::commit);
        let returned_us = session::now_us();
        if lends {
            self.direct_motion.presenting(None);
        }
        if committed.is_err() {
            self.add_toast(tr("Video planes are unavailable; the stream is drawn by the renderer. The log says why."));
            self.set_capture(window, self.captured);
            self.needs_redraw = true;
            return None;
        }
        Some(Flipped {
            kms_displayed: committed == Ok(true),
            issued_us,
            returned_us,
            scan: None,
            refused: false,
            present_failed: false,
            device_lost: false,
        })
    }

    #[cfg(not(target_os = "linux"))]
    fn kms_flip(
        &mut self,
        _window: *mut SDL_Window,
        _draw_overlay: &mut impl FnMut(&mut Self, *mut SDL_Renderer),
        _picture: bool,
    ) -> Option<Flipped> {
        None
    }

    pub(super) fn phase_lock_enabled(&self) -> bool {
        // Split screen: the side that does not present times its frames to the other side's
        // presents, with VRR too, so both PCs' frames go out in one present.
        let beside = self
            .split
            .as_ref()
            .and_then(|state| state.view)
            .is_some_and(|view| !view.presents);
        phase_lock_active(
            self.facts.phase_lock,
            self.settings.phase_lock,
            self.pacer.mode,
        ) || (beside && self.facts.phase_lock && self.settings.phase_lock)
    }

    /// Sends a reliable Phase Lock release sentinel once a stream that previously reported fixed-
    /// refresh timing leaves V-Sync pacing (e.g. VRR becomes active) or disables Phase Lock, even
    /// while no new picture is arriving. Preserves `phase_reported` if enqueue fails so a later
    /// tick retries.
    fn maybe_release_phase_lock(&mut self) {
        if !self.phase_lock_enabled()
            && self.phase_reported
            && self
                .session
                .send(ClientMessage::PhaseLockReport(
                    rubylight_protocol::phase_lock::Report::RELEASE,
                ))
                .is_ok()
        {
            self.phase_reported = false;
        }
    }
}

#[cfg(test)]
mod tests;

pub(super) fn phase_lock_active(
    host_supported: bool,
    setting_enabled: bool,
    mode: PacingMode,
) -> bool {
    host_supported && setting_enabled && mode == PacingMode::Vsync
}
