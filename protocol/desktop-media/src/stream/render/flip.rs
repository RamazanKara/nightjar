//! AI enhancement, direct draw, PQ video-only clear, and PyroWave unshown helpers.

use super::super::*;
#[cfg(windows)]
use super::AI_ENHANCE_UNAVAILABLE;
use super::PYROWAVE_UNSHOWN;
use super::pump::ai_in_effect;

/// The patched SDL GPU renderer's properties for video-only frames and read-backs
/// (`vendor/sdl3-src/patches/window-target.patch`, `GPU_FrameEligible`).
#[cfg(target_os = "linux")]
const VIDEO_ONLY_PROPERTY: &std::ffi::CStr = c"SDL.renderer.gpu.video_only";
#[cfg(target_os = "linux")]
const VIDEO_ONLY_FRAME_PROPERTY: &std::ffi::CStr = c"SDL.renderer.gpu.video_only_frame";
#[cfg(target_os = "linux")]
const VIDEO_ONLY_DROPPED_PROPERTY: &std::ffi::CStr = c"SDL.renderer.gpu.video_only_dropped_draws";
#[cfg(target_os = "linux")]
const READ_BACK_PROPERTY: &std::ffi::CStr = c"SDL.renderer.gpu.read_back";

/// Whether Windows' D3D11 back buffer clear (`SDL_RenderClear`) can be skipped safely because the
/// opaque video pass covers every pixel of `output` (saving a 66 MB/frame 4K `RGBA16F` clear on
/// integrated GPUs). Never skips when there is no opaque video texture, when Frame Warp may leave
/// shifted edges, when the picture is letterboxed/pillarboxed, or on a frame that must flush a
/// resize/display change (`force_clear`).
#[cfg(any(windows, target_os = "linux", test))]
pub(super) fn skip_window_clear(
    has_video: bool,
    dst: &SDL_FRect,
    output: (i32, i32),
    warp_identity: bool,
    force_clear: bool,
) -> bool {
    if !has_video || !warp_identity || force_clear || output.0 <= 0 || output.1 <= 0 {
        return false;
    }
    if !(dst.x.is_finite() && dst.y.is_finite() && dst.w.is_finite() && dst.h.is_finite()) {
        return false;
    }
    dst.x <= 0.0
        && dst.y <= 0.0
        && dst.x + dst.w >= output.0 as f32
        && dst.y + dst.h >= output.1 as f32
}

/// Whether Linux's OpenGL window clear can be skipped: only a confirmed SDL OpenGL renderer
/// (never SDL GPU/Vulkan, Metal or KMS), not HDR/PQ or a read-back frame, and only when the
/// opaque full-viewport video draw covers every pixel (`skip_window_clear`). The remaining
/// conditions are gathered lazily so non-OpenGL renderers never query the driver, KMS, HDR or
/// read-back state.
#[cfg(any(target_os = "linux", test))]
pub(super) fn skip_window_clear_opengl(
    renderer_opengl: bool,
    conditions: impl FnOnce() -> bool,
) -> bool {
    renderer_opengl && conditions()
}

/// The Linux OpenGL clear-skip conditions besides the renderer backend (`skip_window_clear_opengl`).
#[cfg(any(target_os = "linux", test))]
#[allow(clippy::too_many_arguments)]
pub(super) fn skip_window_clear_opengl_conditions(
    kms: bool,
    pq_output: bool,
    hdr: bool,
    read_back: bool,
    has_video: bool,
    dst: &SDL_FRect,
    output: (i32, i32),
    warp_identity: bool,
    output_changed: bool,
) -> bool {
    !kms && !pq_output
        && !hdr
        && !read_back
        && skip_window_clear(has_video, dst, output, warp_identity, output_changed)
}

impl Streaming {
    /// The current picture through AI enhancement at `output`, or None to draw the picture itself:
    /// a picture it does not read (software-decoded, PyroWave, packed), or the mode failed, which
    /// is logged and shown once and leaves the stream on bilinear scaling.
    #[cfg(windows)]
    pub(in crate::stream) fn enhanced(
        &mut self,
        renderer: *mut SDL_Renderer,
        output: (i32, i32),
    ) -> Option<*mut SDL_Texture> {
        if self.upscale_failed {
            return None;
        }
        let Some(source) = self.texture.enhance_source() else {
            self.enhancer = None;
            return None;
        };
        if output.0 <= 0 || output.1 <= 0 || output.0 > 16384 || output.1 > 16384 {
            return None;
        }
        let key = enhance::Key {
            source,
            output,
            hdr_display: crate::sdl::hdr_available(renderer),
        };
        if !self
            .enhancer
            .as_ref()
            .is_some_and(|enhancer| enhancer.matches(&key))
        {
            self.enhancer = None;
            let device = crate::render_device::live_renderer_pointer(
                renderer,
                SDL_PROP_RENDERER_D3D11_DEVICE_POINTER,
            );
            let probed = enhance::cached_probe(device)?;
            let made = probed
                .and_then(|capability| {
                    capability.ok_or_else(|| {
                        "this GPU has neither video super resolution nor RTX Video HDR".to_owned()
                    })
                })
                .and_then(|capability| {
                    enhance::Enhancer::new(renderer, key, capability, self.facts.fps.max(1) as u32)
                });
            match made {
                Ok(enhancer) => {
                    eprintln!(
                        "nightjar: {} for {}x{} to {}x{}",
                        enhancer.label, source.picture.0, source.picture.1, output.0, output.1
                    );
                    self.enhancer = Some(enhancer);
                }
                Err(error) => return self.enhance_failed(error),
            }
        }
        let direct = self.enhancer.as_ref().is_some_and(|e| {
            self.texture
                .enhance_held_frame()
                .is_some_and(|f| e.can_read_held(f))
        });
        if !direct {
            self.texture.copy_held();
        }
        let held = if direct {
            self.texture.enhance_held_frame()
        } else {
            None
        };
        match self.enhancer.as_mut()?.draw_frame(renderer, held) {
            Ok(texture) => Some(texture),
            Err(error) => {
                self.texture.copy_held();
                self.enhance_failed(error)
            }
        }
    }

    #[cfg(not(windows))]
    pub(in crate::stream) fn enhanced(
        &mut self,
        _: *mut SDL_Renderer,
        _: (i32, i32),
    ) -> Option<*mut SDL_Texture> {
        None
    }

    /// Whether AI enhancement draws the current picture (`ai_in_effect`); where it does not, its enhancer goes.
    #[cfg(windows)]
    pub(super) fn ai_enhances(&mut self, renderer: *mut SDL_Renderer, output: (i32, i32)) -> bool {
        let source = self.texture.enhance_source();
        let eligible = ai_in_effect(
            self.settings.upscaling,
            self.upscale_failed,
            source.is_some(),
        );
        let ai = eligible && source.is_some_and(|s| enhance::should_enhance(renderer, s, output));
        self.ai_enhance_reason = if eligible && !ai {
            source.and_then(|s| enhance::unsupported_range_reason(renderer, s))
        } else {
            None
        };
        if !ai {
            self.enhancer = None;
        }
        ai
    }

    #[cfg(not(windows))]
    pub(super) fn ai_enhances(&mut self, _: *mut SDL_Renderer, _: (i32, i32)) -> bool {
        ai_in_effect(self.settings.upscaling, self.upscale_failed, false)
    }

    #[cfg(windows)]
    fn enhance_failed(&mut self, error: String) -> Option<*mut SDL_Texture> {
        eprintln!(
            "nightjar: AI enhancement failed: {error}; the stream continues with bilinear scaling"
        );
        self.enhancer = None;
        self.upscale_failed = true;
        self.show_toast(tr(AI_ENHANCE_UNAVAILABLE));
        None
    }

    /// The stats line for the upscaling setting.
    pub(in crate::stream) fn upscaling_line(&self) -> String {
        if self.settings.upscaling == config::Upscaling::Ai {
            #[cfg(windows)]
            if let Some(enhancer) = &self.enhancer {
                return enhancer.label.clone();
            }
            #[cfg(windows)]
            if let Some(reason) = self.ai_enhance_reason {
                return format!("Bilinear ({reason})");
            }
            return if self.upscale_failed {
                "Bilinear (AI enhancement unavailable)".into()
            } else if cfg!(windows) {
                "Bilinear (not a hardware-decoded picture)".into()
            } else {
                "Bilinear (AI enhancement needs Direct3D 11)".into()
            };
        }
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        if self.settings.upscaling == config::Upscaling::MetalFx {
            return match (&self.metalfx, self.metalfx_blocked) {
                (Some(pass), None) => format!("MetalFX ({:.2} ms GPU)", pass.gpu_ms),
                (_, Some(reason)) => format!("Bilinear ({reason})"),
                (None, None) => "Bilinear (no picture yet)".into(),
            };
        }
        if self.upscale_failed {
            "Bilinear (GPU unavailable)".into()
        } else if self.texture.is_hdr() {
            "Bilinear (HDR)".into()
        } else if self.upscaler.is_some() {
            self.settings.upscaling.label().into()
        } else {
            "Bilinear (no upscale needed)".into()
        }
    }

    /// Draws the picture itself into the back buffer (`direct` on Windows, the plane pass on
    /// Linux), or returns false for SDL to draw the video texture.
    // Windows and Unix (Linux and macOS): direct draw path; other targets fall back to SDL.
    #[cfg(any(windows, unix))]
    pub(in crate::stream) fn draw_direct(
        &mut self,
        renderer: *mut SDL_Renderer,
        dst: &SDL_FRect,
        texture: *mut SDL_Texture,
    ) -> bool {
        if lut::gates_direct_paths(self.lut.is_active())
            || (self.lens_reads_texture() && !self.texture.scales_direct())
        {
            return false;
        }
        self.texture.draw_direct(renderer, dst, texture)
    }

    /// Direct draw fallback after a 3D LUT pass failed for the current frame, bypassing the LUT
    /// direct-path gate so Windows retains accurate 10-bit SDR decoding and HDR direct tone mapping.
    // Windows and Unix (Linux and macOS): direct draw fallback path; other targets fall back to SDL.
    #[cfg(any(windows, unix))]
    pub(in crate::stream) fn draw_direct_fallback(
        &mut self,
        renderer: *mut SDL_Renderer,
        dst: &SDL_FRect,
        texture: *mut SDL_Texture,
    ) -> bool {
        self.texture.draw_direct(renderer, dst, texture)
    }

    // Non-Windows, non-Unix (Linux/macOS) targets: no direct draw path.
    #[cfg(not(any(windows, unix)))]
    pub(in crate::stream) fn draw_direct(
        &mut self,
        _renderer: *mut SDL_Renderer,
        _dst: &SDL_FRect,
        _texture: *mut SDL_Texture,
    ) -> bool {
        false
    }

    // Non-Windows, non-Unix (Linux/macOS) targets: no direct draw fallback path.
    #[cfg(not(any(windows, unix)))]
    pub(in crate::stream) fn draw_direct_fallback(
        &mut self,
        _renderer: *mut SDL_Renderer,
        _dst: &SDL_FRect,
        _texture: *mut SDL_Texture,
    ) -> bool {
        false
    }

    /// Clears the window's target for a frame, black. On a PQ output, a frame that will draw only
    /// the picture with the plane pass (`unscaled`) and what of the overlay's writes PQ too asks the patched SDL
    /// for a video-only frame (`present::VideoOnly`): SDL settles it on the frame's first run of
    /// commands on the window's target, which the flush of the clear is (a clear takes no swapchain
    /// image, so V-Sync's wait stays at the frame's first draw). The property is true only around
    /// that flush, so nothing else (the launcher, a later frame) inherits it; the plane pass writes
    /// PQ only when SDL reports the frame video only, and scRGB otherwise.
    ///
    /// # Safety
    /// `renderer` is the live renderer of the presenting thread.
    #[cfg(target_os = "linux")]
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn clear_window(
        &mut self,
        renderer: *mut SDL_Renderer,
        unscaled: bool,
        has_video: bool,
        dst: &SDL_FRect,
        output: (i32, i32),
        warp_identity: bool,
        output_changed: bool,
    ) {
        // SAFETY: caller guarantees `renderer` is the live renderer of the presenting thread.
        unsafe {
            // Check the backend before gathering any other clear-skip condition: Vulkan/SDL GPU
            // frames must not query the video driver or KMS/HDR state for a clear they keep.
            let renderer_opengl = crate::sdl::renderer_is(renderer, "opengl");
            let props = SDL_GetRendererProperties(renderer);
            let pq_output = crate::sdl::output_decision() == Some(Ok(crate::handheld::Output::Pq));
            let read_back = SDL_GetBooleanProperty(props, READ_BACK_PROPERTY.as_ptr(), false);
            let skip_clear = skip_window_clear_opengl(renderer_opengl, || {
                skip_window_clear_opengl_conditions(
                    self.kms_engaged()
                        || crate::kms::active()
                        || crate::sdl::video_driver_is(crate::kms::KMS_DRIVER),
                    pq_output,
                    self.texture.is_hdr() || self.hdr_output.is_some(),
                    read_back,
                    has_video,
                    dst,
                    output,
                    warp_identity,
                    output_changed,
                )
            });
            // In split screen the other side's picture is drawn into this frame too: video only
            // when it draws with the plane pass as well.
            let planes_direct = unscaled
                && self.texture.draws_planes_direct()
                && !lut::gates_direct_paths(self.lut.is_active())
                && self
                    .split
                    .as_ref()
                    .and_then(|state| state.view)
                    .is_none_or(|view| view.other_draws_planes_direct);
            // What `draw_overlay` in app/overlay.rs and `cursor.draw_overlay` draw: nothing, or
            // textured draws that write PQ themselves (`ui_pq`) where a frame could be video only
            // but for them.
            let ui_draws = self.draws_overlay_meshes() || self.cursor.draws_overlay();
            let frame = present::VideoOnlyFrame {
                pq_output,
                planes_direct,
                nothing_else: self.facts.role != nightjar_core::http::AppRole::InputOnly
                    && !self.mic_only()
                    && (!ui_draws
                        || (pq_output && planes_direct && self.texture.ui_draws_pq(renderer))),
                read_back,
            };
            let (asked, line) = self.texture.video_only().wanted(frame, session::now_us());
            if let Some(line) = line {
                eprintln!("{line}");
            }
            if asked {
                SDL_SetBooleanProperty(props, VIDEO_ONLY_FRAME_PROPERTY.as_ptr(), false);
                SDL_SetBooleanProperty(props, VIDEO_ONLY_PROPERTY.as_ptr(), true);
            }
            if !skip_clear {
                SDL_SetRenderDrawColor(renderer, 0, 0, 0, 255);
                SDL_RenderClear(renderer);
            }
            let mut pq_target = false;
            if asked {
                // SDL_FlushRenderer's failure leaves the frame undecided, which the reset below settles
                // as not video only; the settled value says which it was either way.
                SDL_FlushRenderer(renderer);
                SDL_SetBooleanProperty(props, VIDEO_ONLY_PROPERTY.as_ptr(), false);
                pq_target =
                    SDL_GetBooleanProperty(props, VIDEO_ONLY_FRAME_PROPERTY.as_ptr(), false);
                if let Some(line) = self.texture.video_only().settled(pq_target) {
                    eprintln!("{line}");
                }
            }
            self.texture.set_pq_target(pq_target);
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) unsafe fn clear_window(
        &mut self,
        renderer: *mut SDL_Renderer,
        _unscaled: bool,
        skip_clear: bool,
    ) {
        // On Windows D3D11, skipping a redundant full-screen clear when the opaque video quad
        // covers the entire viewport avoids writing 66 MB/frame to an RGBA16F 4K back buffer.
        // macOS Metal (TBDR) keeps `SDL_RenderClear` so the pass uses `MTLLoadActionClear`.
        #[cfg(windows)]
        if skip_clear {
            return;
        }
        #[cfg(not(windows))]
        let _ = skip_clear;
        // SAFETY: caller guarantees `renderer` is live on the calling thread.
        unsafe {
            SDL_SetRenderDrawColor(renderer, 0, 0, 0, 255);
            SDL_RenderClear(renderer);
        }
    }

    /// The render state `draw_overlay` in app/overlay.rs hands egui's painter for this frame: null unless
    /// the frame is video only on a PQ output, where SDL would drop its own draws (`ui_pq`).
    #[cfg(target_os = "linux")]
    pub fn ui_state(&mut self, renderer: *mut SDL_Renderer) -> *mut SDL_GPURenderState {
        // SAFETY: the live renderer of the presenting thread.
        unsafe { self.texture.ui_pq_state(renderer) }
    }

    #[cfg(not(target_os = "linux"))]
    pub fn ui_state(&mut self, _renderer: *mut SDL_Renderer) -> *mut SDL_GPURenderState {
        std::ptr::null_mut()
    }

    /// After a present: a video-only frame in which SDL dropped draws of its own holds video-only
    /// frames off (`present::VideoOnly::presented`).
    #[cfg(target_os = "linux")]
    pub(super) fn video_only_presented(&mut self, renderer: *mut SDL_Renderer) {
        self.texture.set_pq_target(false);
        // SAFETY: a live renderer and a property name constant.
        let dropped = unsafe {
            SDL_GetNumberProperty(
                SDL_GetRendererProperties(renderer),
                VIDEO_ONLY_DROPPED_PROPERTY.as_ptr(),
                0,
            )
        };
        if let Some(line) = self
            .texture
            .video_only()
            .presented(dropped, session::now_us())
        {
            eprintln!("{line}");
        }
    }

    /// Ends a stream whose PyroWave pictures cannot be shown; the reason goes to the log.
    pub(super) fn end_pyrowave_unshown(&mut self) {
        eprintln!(
            "nightjar: PyroWave pictures cannot be shown: {}",
            self.texture
                .failure
                .take()
                .as_deref()
                .unwrap_or("GPU reconstruction failed")
        );
        self.exit = Some(Exit::Ended(Some(tr(PYROWAVE_UNSHOWN).to_owned())));
    }

    /// Whether `draw_overlay` has HUD, menu, toast, suspend banner, curtain, interactive HUD, mute or software badge, or prompt meshes to draw.
    pub fn draws_overlay_meshes(&self) -> bool {
        draws_overlay_meshes(
            self.overlay_visible || self.menu_leaves(),
            self.toast.is_some(),
            self.quick_suspend.banner().is_some(),
            self.menu_visible,
            self.curtain_down(),
            self.mic_only(),
            self.interactive_hud_visible(),
            !self.menu_visible
                && (self.software_badge().is_some()
                    || self.local_audio_available() && self.stream_muted()),
            self.facts.role,
        )
    }

    /// Notes a once-a-second stats update so it rides the next video frame instead of stealing a
    /// vblank mid-refresh, with a 100 ms fallback when the stream has no incoming pictures.
    pub fn note_overlay_updated(&mut self) {
        let immediate = self.facts.role == AppRole::InputOnly || self.plan.mic_only;
        if schedule_overlay_redraw(
            self.overlay_visible,
            immediate,
            Instant::now(),
            &mut self.overlay_redraw_at,
        ) {
            self.needs_redraw = true;
        }
    }

    /// Whether the menu that just closed is still on its way out. A stream that drew nothing meanwhile (a
    /// minimized window) does not bring it back later.
    pub fn menu_leaves(&self) -> bool {
        !self.menu_visible && still_leaving(self.menu_closed.map(|at| at.elapsed()))
    }

    /// Whether the overlay is painted on the KMS planes' software canvas right now.
    pub fn kms_overlay_engaged(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self.kms.as_ref().is_some_and(kms_scanout::Scanout::engaged);
        #[cfg(not(target_os = "linux"))]
        false
    }

    /// Whether KMS video planes already hold the current overlay frame on screen.
    pub fn kms_overlay_keeps_frame(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self
            .kms
            .as_ref()
            .is_some_and(kms_scanout::Scanout::overlay_keeps_frame);
        #[cfg(not(target_os = "linux"))]
        false
    }

    /// Clears the dirty rectangle of the KMS software overlay canvas before a repaint.
    pub fn kms_clear_overlay_canvas(&mut self) {
        #[cfg(target_os = "linux")]
        if let Some(kms) = self.kms.as_mut() {
            kms.clear_overlay_canvas();
        }
    }

    /// Syncs the newly painted `[x0, y0, x1, y1]` bounds from the KMS overlay canvas to its plane.
    pub fn kms_overlay_drawn(&mut self, bounds: Option<[i32; 4]>) {
        #[cfg(target_os = "linux")]
        if let Some(kms) = self.kms.as_mut() {
            kms.overlay_drawn(bounds);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = bounds;
    }

    /// Hides the KMS overlay plane when nothing draws over the picture this frame.
    pub fn kms_overlay_hidden(&mut self) {
        #[cfg(target_os = "linux")]
        if let Some(kms) = self.kms.as_mut() {
            kms.overlay_hidden();
        }
    }
}
