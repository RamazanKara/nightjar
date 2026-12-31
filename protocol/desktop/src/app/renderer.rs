//! The window's SDL renderer: which one the settings and a stream need, rebuilding it, and the decoder
//! devices that hang on it.

use super::*;

/// What Linux's renderer was made for, beyond what SDL says of it.
#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Debug)]
pub(crate) struct RendererState {
    /// The Renderer setting last applied: a change is applied once, with nothing streaming.
    pub(crate) choice: config::Renderer,
    /// Made for an HDR stream with a display's HDR on (`handheld::RendererNow`).
    pub(crate) made_for_hdr: bool,
    /// Made with Vulkan video's extensions and queues, when it is the GPU renderer.
    pub(crate) vulkan_video: bool,
    /// Why the GPU renderer could not be made this run. A stream does not try it again (each try
    /// makes a working renderer again, and one that fails then ends Nightjar); a changed Renderer
    /// setting does.
    pub(crate) gpu_failed: Option<String>,
}

#[cfg(any(target_os = "linux", test))]
impl RendererState {
    pub(crate) fn for_launcher(
        choice: config::Renderer,
        vulkan_video: bool,
        gpu_failed: Option<String>,
    ) -> Self {
        // The launcher never asks for an HDR stream's PQ present, even with HDR enabled in settings.
        // Its first HDR stream must still prepare that output (`switch_for_stream`).
        Self {
            choice,
            made_for_hdr: false,
            vulkan_video,
            gpu_failed,
        }
    }
}

/// Whether Linux `Screen::HdrCalibration` may rebuild the SDL renderer to a Vulkan `"gpu"` HDR
/// swapchain. Under tty/KMS (`kms_active`), an OpenGL launcher (`!is_gpu`) uses direct DRM/KMS
/// planes (`stream::kms_hdr_calibration`) instead of rebuilding OpenGL into Vulkan `"gpu"`.
#[cfg(any(target_os = "linux", test))]
pub(crate) const fn linux_calibration_uses_gpu_swapchain(
    choice: config::Renderer,
    gpu_failed: bool,
    kms_active: bool,
    is_gpu: bool,
) -> bool {
    if kms_active && !is_gpu {
        return false;
    }
    !matches!(choice, config::Renderer::OpenGl) && !gpu_failed
}

/// Tracks Unix (macOS / Linux / SteamOS) HDR calibration swapchain transitions so entering
/// `Screen::HdrCalibration` upgrades once to an HDR swapchain when the display supports HDR
/// (without retrying every frame if the compositor or panel refuses HDR), and leaving restores
/// the previous SDR swapchain cleanly.
// Linux & macOS (Unix, plus unit tests on Windows): HDR calibration swapchain state machine.
#[cfg(any(unix, test))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct UnixHdrCalibrationSwapchain {
    attempted_hdr: bool,
    restore_gpu_on_exit: Option<bool>,
}

/// Requested Unix renderer rebuild for entering or leaving `Screen::HdrCalibration`.
// Linux & macOS (Unix, plus unit tests on Windows): HDR calibration swapchain switch request.
#[cfg(any(unix, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UnixCalibrationSwitch {
    pub(crate) gpu: bool,
    pub(crate) hdr: bool,
    pub(crate) reason: &'static str,
}

// Linux & macOS (Unix, plus unit tests on Windows): HDR calibration transition rules.
#[cfg(any(unix, test))]
impl UnixHdrCalibrationSwapchain {
    /// Decides whether entering or leaving `Screen::HdrCalibration` requires rebuilding the
    /// renderer swapchain.
    ///
    /// - `target_gpu_for_hdr`: `true` on Linux (requires SDL Vulkan `"gpu"` renderer for scRGB /
    ///   HDR10 PQ), `is_gpu` on macOS (Metal supports `SDL_COLORSPACE_SRGB_LINEAR` directly).
    /// - `can_use_hdr_backend`: `false` on Linux when the user forced OpenGL or GPU creation
    ///   already failed this run; `true` on macOS.
    pub(crate) fn decide(
        &mut self,
        calibrating: bool,
        display_hdr: bool,
        is_gpu: bool,
        swapchain_hdr: bool,
        can_use_hdr_backend: bool,
        target_gpu_for_hdr: bool,
    ) -> Option<UnixCalibrationSwitch> {
        if calibrating {
            if swapchain_hdr {
                self.attempted_hdr = true;
                return None;
            }
            if self.attempted_hdr || !display_hdr {
                return None;
            }
            self.attempted_hdr = true;
            if !can_use_hdr_backend {
                return None;
            }
            self.restore_gpu_on_exit = Some(is_gpu);
            return Some(UnixCalibrationSwitch {
                gpu: target_gpu_for_hdr,
                hdr: true,
                reason: "HDR calibration",
            });
        }
        self.attempted_hdr = false;
        if let Some(prev_gpu) = self.restore_gpu_on_exit.take()
            && (swapchain_hdr || is_gpu != prev_gpu)
        {
            return Some(UnixCalibrationSwitch {
                gpu: prev_gpu,
                hdr: false,
                reason: "leaving HDR calibration",
            });
        }
        None
    }
}

/// Why `rebuild_renderer` did not make the renderer asked for.
// Linux and macOS (unix): renderer switch failure reasons shared by both platforms.
#[cfg(unix)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Rebuild {
    /// Something still uses the old renderer's device (a teardown, a decoder dropping). Nothing was
    /// tried, so it is no failure of the renderer: the switch may be asked again later.
    Busy(String),
    /// The renderer asked for could not be made.
    Failed(String),
}

// Linux and macOS (unix): human-readable text for Rebuild errors.
#[cfg(unix)]
impl Rebuild {
    pub(crate) fn text(&self) -> &str {
        match self {
            Self::Busy(why) | Self::Failed(why) => why,
        }
    }
}

#[cfg(any(target_os = "linux", test))]
impl RendererState {
    /// What a stream that asked for the GPU renderer is told when the switch was refused. Only a
    /// renderer that could not be made is remembered (`gpu_failed`); a busy device is not.
    // Linux and macOS (unix): records GPU renderer creation failures (tested on Unix).
    #[cfg(unix)]
    pub(crate) fn rebuild_refused(&mut self, error: &Rebuild) -> String {
        if let Rebuild::Failed(why) = error {
            self.gpu_failed = Some(why.clone());
        }
        error.text().to_owned()
    }
}

#[cfg(any(windows, target_os = "linux", test))]
pub(crate) use crate::render_device::RemakeGuard;
pub(crate) use crate::render_device::renderer_gone;

/// Whether any layer (the global settings, a PC, a game or a profile) asks for YUV 4:4:4.
#[cfg(windows)]
pub(crate) fn any_yuv444_asked(
    settings: &config::Settings,
    hosts: &[config::HostRecord],
    profiles: &config::Profiles,
) -> bool {
    settings.prefer_yuv444
        || hosts
            .iter()
            .flat_map(|host| host.settings.iter().chain(host.app_settings.values()))
            .chain(profiles.entries.iter().map(|profile| &profile.settings))
            .any(|own| own.apply(settings).prefer_yuv444)
}

/// Ends Nightjar, loudly, when it has no renderer to draw with: `why` goes to the log and a
/// message box.
pub(super) fn no_renderer(why: &str) -> ! {
    let why = format!("Nightjar has no renderer any more: {why}");
    eprintln!("nightjar: {why}");
    message_box(SDL_MESSAGEBOX_ERROR, &why);
    logpipe::shutdown();
    std::process::exit(1);
}

/// The renderer's device PyroWave GPU decoding is tied to: the Direct3D 11 device on Windows, the
/// SDL GPU device (the "gpu" renderer, Vulkan) elsewhere.
pub(crate) fn renderer_gpu_device(
    renderer: *mut SDL_Renderer,
) -> Option<stream::pipeline::GpuDevice> {
    let (name, property) = if cfg!(windows) {
        ("direct3d11", SDL_PROP_RENDERER_D3D11_DEVICE_POINTER)
    } else {
        ("gpu", SDL_PROP_RENDERER_GPU_DEVICE_POINTER)
    };
    if sdl::renderer_name(renderer) != name {
        return None;
    }
    #[cfg(windows)]
    let device = crate::render_device::live_renderer_pointer(renderer, property);
    #[cfg(not(windows))]
    let device = sdl::renderer_pointer(renderer, property);
    (!device.is_null()).then_some(stream::pipeline::GpuDevice(device))
}

/// Whether Linux should use the GPU renderer (Vulkan) for Vulkan video or Vulkan presentation
/// when the Renderer setting is Automatic:
/// - Never when no stream decodes in hardware (`possible == false`) or `NIGHTJAR_VULKAN_VIDEO=0`.
/// - When `NIGHTJAR_VULKAN_VIDEO=1`, when VA-API is unavailable, or when VA-API wraps another API
///   (`nvidia-vaapi-driver`), if `zero_copy::video_devices()` succeeds.
/// - On desktop/compositor sessions (`prefer_gpu == true`, i.e. not direct KMS video planes),
///   whenever `zero_copy::video_devices()` confirms Vulkan 1.3 video decode is available on the GPU,
///   promoting Linux `Auto` to Vulkan while leaving older GPUs without Vulkan Video on OpenGL.
///
/// Explicit `Renderer::OpenGl` and direct KMS video planes are never overridden.
#[cfg(target_os = "linux")]
pub(crate) fn gpu_for_vulkan_video(
    possible: bool,
    choice: vulkan_video::Choice,
    prefer_gpu: bool,
) -> bool {
    use vulkan_video::Choice;
    if !possible || choice == Choice::Off {
        return false;
    }
    let vaapi_reason = match (choice, media::vaapi_device(None)) {
        (Choice::First, _) => Some(format!("{}=1", vulkan_video::ENVIRONMENT)),
        (_, Err(error)) => Some(format!("VAAPI is unavailable ({error})")),
        // A wrapper VA driver (nvidia-vaapi-driver) is left out of the order: Vulkan video
        // decodes instead, on the GPU renderer.
        (_, Ok(identity)) => match linux_video::vaapi_plan(
            Ok(&identity.vendor),
            stream::env_flag(linux_video::FORCE_VAAPI_ENVIRONMENT) == Some(true),
        ) {
            linux_video::VaapiPlan {
                skip: true,
                why: Some(why),
            } => Some(why),
            _ => None,
        },
    };
    if vaapi_reason.is_none() && !prefer_gpu {
        return false;
    }
    match stream::pyrowave_sdk::zero_copy::video_devices() {
        Ok(_) => {
            match vaapi_reason {
                Some(why) => vulkan_video::note(&format!(
                    "{why}: the GPU renderer is used for Vulkan video decoding"
                )),
                None => vulkan_video::note(
                    "Vulkan video decoding is available on this GPU: using the Vulkan GPU renderer by default",
                ),
            }
            true
        }
        Err(error) => {
            if let Some(why) = vaapi_reason {
                vulkan_video::note(&format!(
                    "{why}, and Vulkan video cannot be used either: {error}"
                ));
            }
            false
        }
    }
}

/// Whether a stream can decode with Vulkan video or map VAAPI's pictures into Vulkan images, so the
/// GPU renderer's device is made with the extensions for them (video ones and decode queues unless
/// `NIGHTJAR_VULKAN_VIDEO` is 0, `choice`; DMA-BUF import ones unless `NIGHTJAR_VAAPI_VULKAN_MAP`
/// is 0, `map`): on Linux, when a stream may decode in hardware (`any_hardware_decoding`).
#[cfg(any(target_os = "linux", test))]
pub(crate) fn vulkan_video_possible(
    hardware_decoding: bool,
    choice: vulkan_video::Choice,
    map: bool,
) -> bool {
    cfg!(target_os = "linux") && hardware_decoding && (choice != vulkan_video::Choice::Off || map)
}

/// `NIGHTJAR_VAAPI_VULKAN_MAP` from the environment (`vulkan_video::map_switched_on`).
#[cfg(target_os = "linux")]
pub(crate) fn vaapi_map_switched_on() -> bool {
    vulkan_video::map_switched_on(std::env::var_os(vulkan_video::MAP_ENVIRONMENT).as_deref())
}

/// Whether a stream may decode in hardware: the global decoder setting, or a profile's, a host's
/// or an app's override of it, applied over the global settings as a stream applies it. The
/// renderer is chosen once for every stream, so only when all of them say Software is it chosen
/// as for software decoding.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn any_hardware_decoding<'a>(
    settings: &config::Settings,
    overrides: impl IntoIterator<Item = &'a config::Overrides>,
) -> bool {
    settings.decoder != DecoderPreference::Software
        || overrides
            .into_iter()
            .any(|own| own.apply(settings).decoder != DecoderPreference::Software)
}

/// `settings` or an override of it (`any_hardware_decoding`) asks for the graphics chip's own search
/// for frame generation, which on Linux a renderer has to be made for.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn any_chip_search<'a>(
    settings: &config::Settings,
    overrides: impl IntoIterator<Item = &'a config::Overrides>,
) -> bool {
    let chip =
        |settings: &config::Settings| settings.frame_generation == config::FrameGeneration::Chip;
    chip(settings) || overrides.into_iter().any(|own| chip(&own.apply(settings)))
}

/// `settings` or an override of it (`any_hardware_decoding`) asks for HDR.
pub(crate) fn any_hdr_asked<'a>(
    settings: &config::Settings,
    overrides: impl IntoIterator<Item = &'a config::Overrides>,
) -> bool {
    settings.hdr || overrides.into_iter().any(|own| own.apply(settings).hdr)
}

/// What a start says when a session that has ended is still using the graphics card: a renderer
/// switch cannot be made while its decoder and audio threads run.
pub(crate) fn teardown_switch_text() -> &'static str {
    tr(
        "A start that has ended is still using the graphics card, so it cannot be switched yet. The change is kept and applied when that start stops; if it does not stop, restart Nightjar.",
    )
}

impl App {
    /// Why the GPU renderer `need` asks for is missing, when a failed switch or the Renderer setting
    /// at OpenGL is why; None otherwise (Windows, or the GPU renderer is there).
    pub(crate) fn gpu_missing(&self, need: &'static str) -> Option<String> {
        if let Some(why) = &self.gpu_failure {
            return Some(trf(
                "Nightjar couldn’t start the graphics renderer. {}",
                &[why],
            ));
        }
        (cfg!(target_os = "linux")
            && self.launcher.settings.renderer == config::Renderer::OpenGl
            && sdl::renderer_name(self.renderer) != "gpu")
            .then(|| {
                trf(
                    "{} needs the GPU renderer.",
                    &[&tr(config::gpu_need_label(need))],
                )
            })
    }

    /// The gui's textures back on the window's renderer, off a stream's or KMS calibration's
    /// overlay plane renderer before that renderer goes.
    pub(crate) fn gui_back_from_overlay(&mut self) {
        overlay_back_to_main(
            &mut self.gui_overlay,
            &mut self.gui,
            &mut self.hosts,
            &mut self.launcher,
        );
    }

    /// Moves `gui` textures onto a KMS overlay plane renderer (`kms_hdr_calibration`).
    #[cfg(target_os = "linux")]
    pub(crate) fn gui_to_overlay(&mut self, renderer: *mut SDL_Renderer) {
        switch_overlay_target(
            &mut self.gui_overlay,
            self.renderer,
            renderer,
            &mut self.gui,
            &mut self.overlay,
        );
    }

    /// True while direct Linux tty/KMS HDR10 calibration planes are active (`nightjar#313`).
    pub(crate) fn kms_hdr_calibration_active(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.kms_hdr_cal.is_some()
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    /// Software overlay `SDL_Renderer` for active Linux tty/KMS HDR10 calibration, if engaged.
    pub(crate) fn kms_hdr_cal_overlay_renderer(&self) -> Option<*mut SDL_Renderer> {
        #[cfg(target_os = "linux")]
        {
            self.kms_hdr_cal.as_ref().map(|c| c.overlay_renderer())
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    }

    /// Detaches GUI textures from the KMS calibration overlay renderer first, then restores the
    /// CRTC/connector/planes via `KmsHdrCalibration::drop`. Returns whether calibration was active.
    pub(crate) fn teardown_kms_hdr_calibration(&mut self) -> bool {
        #[cfg(target_os = "linux")]
        if let Some(cal) = self.kms_hdr_cal.take() {
            self.gui_back_from_overlay();
            drop(cal);
            return true;
        }
        false
    }

    /// Updates the KMS HDR10 calibration pattern, paints the egui HUD onto the software overlay
    /// canvas with the premultiplied `sRGB -> PQ (~150 nits)` LUT, and commits atomically without
    /// presenting the hidden OpenGL renderer.
    pub(crate) fn present_kms_hdr_calibration(
        &mut self,
        ui_renderer: *mut SDL_Renderer,
        output: egui::FullOutput,
        still_calibrating: bool,
    ) {
        #[cfg(target_os = "linux")]
        {
            if !still_calibrating {
                // Leaving calibration this frame: skip painting onto the closing overlay; the
                // post-frame `sync_hdr_calibration_swapchain` detaches and restores KMS state.
                return;
            }
            let pattern = self.launcher.hdr_calibration.pattern();
            if let Some(cal) = self.kms_hdr_cal.as_mut() {
                cal.update_pattern(&pattern);
                cal.clear_overlay_canvas();
            }
            self.gui.overlay_paint(ui_renderer, output, 0);
            let bounds = self.gui.overlay_bounds();
            let commit_err = if let Some(cal) = self.kms_hdr_cal.as_mut() {
                cal.overlay_drawn(bounds);
                cal.commit().err()
            } else {
                None
            };
            if let Some(why) = commit_err {
                eprintln!(
                    "nightjar: kms: HDR calibration commit failed, falling back to SDR preview: {why}"
                );
                let _ = self.teardown_kms_hdr_calibration();
                self.window_changed = true;
                self.gui.ctx.request_repaint();
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (ui_renderer, output, still_calibrating);
        }
    }

    /// Before a stream's checks on Linux: switches to the GPU renderer when the stream needs it
    /// (`handheld::renderer_switch`). A failure keeps a renderer of the old kind and leaves why in
    /// `gpu_failure`, which the check that refuses the stream then says.
    #[cfg(target_os = "linux")]
    pub(crate) fn switch_for_stream(&mut self, settings: &config::Settings) {
        // Before a renderer made for the stream: its HDR description is made for this brightness.
        #[cfg(target_os = "linux")]
        stream::wl_scanout::set_brightness(stream::wl_scanout::Brightness::of_setting(
            settings.hdr_desktop_brightness,
        ));
        self.apply_renderer_choice();
        self.back_to_planes(settings);
        let gpu = sdl::renderer_name(self.renderer) == "gpu";
        let state = self.renderer_state.clone();
        // A GPU renderer that failed this run: the checks that refuse the stream say why.
        self.gpu_failure.clone_from(&state.gpu_failed);
        let flow = settings.frame_generation == config::FrameGeneration::Chip;
        sdl::want_optical_flow(flow);
        let now = handheld::RendererNow {
            gpu,
            hdr_swapchain: sdl::swapchain_takes_hdr(self.renderer),
            made_for_hdr: state.made_for_hdr,
            gpu_failed: state.gpu_failed.is_some(),
            pq_unused: gpu
                && handheld::pq_unused(
                    handheld::keeps_scrgb_first(),
                    sdl::output_decision(),
                    sdl::hdr10_offered(self.renderer),
                    sdl::pq_failed(),
                ),
            hdr_unreachable: gpu && sdl::pq_failed() && !sdl::scrgb_offered(self.renderer),
            flow_missing: gpu
                && flow
                && !settings.frame_generation_rests(settings.vrr)
                && sdl::optical_flow_missing(),
        };
        let vulkan_choice = vulkan_video::Choice::from_environment();
        let vulkan_video = state.vulkan_video
            || vulkan_video_possible(
                settings.decoder != DecoderPreference::Software,
                vulkan_choice,
                vaapi_map_switched_on(),
            );
        // A stream decoding in hardware where every saved one decoded in software: Vulkan video
        // may need the GPU renderer, as at start.
        // A stream on video planes (KMS) shows HDR and 10-bit pictures on the plane, not the renderer.
        let planes = kms_planned(settings, self.renderer);
        let display_hdr = settings.hdr
            && handheld::hdr_display(handheld::gamescope(), sdl::display_hdr_for(self.window));
        let has_lut = !kms::active()
            && stream::lut::display_needs_gpu_for_lut(
                &self.launcher.color_lut_store,
                &self.store.color_luts_dir(),
                &self.launcher.current_display_id,
                settings.hdr,
                display_hdr,
            );
        let need = if planes { None } else { settings.gpu_need() }
            .or_else(|| {
                (!gpu
                    && vulkan_video
                    && state.choice == config::Renderer::Auto
                    && gpu_for_vulkan_video(vulkan_video, vulkan_choice, !kms::active()))
                .then_some("Vulkan video")
            })
            .or_else(|| {
                (!gpu && state.choice == config::Renderer::Auto && has_lut).then_some("color LUT")
            })
            // Its shaders run on Vulkan only. Without it the stream plays and says so.
            .or_else(|| {
                (!gpu
                    && state.choice == config::Renderer::Auto
                    && settings.frame_generation.on()
                    && !settings.frame_generation_rests(settings.vrr))
                .then_some("frame generation")
            });
        // A stream that still stops on the old device: wait for it before a switch this stream
        // needs, and refuse the start when it does not end in time instead of skipping the switch
        // silently. For optical flow it waits too, or a reconnect would never get it, but starts
        // without it then.
        let teardowns_busy = self.teardowns_busy();
        let wanted = handheld::renderer_switch(
            state.choice,
            now,
            need,
            settings.hdr && !planes,
            display_hdr && !planes,
            false,
        );
        if let Some(switch) = wanted.filter(|_| teardowns_busy)
            && !self.join_teardowns(stream::LEAVE_WAIT)
        {
            if switch.needed() {
                self.gpu_failure = Some(teardown_switch_text().to_owned());
            }
            return;
        }
        // The quit-and-start prompt's plan holds the renderer's device, and a launch's checks may
        // still decode on it.
        let busy = self.stream_holds_renderer()
            || self.attempts.is_busy()
            || self.probe.is_some()
            || !self.ending_probes.is_empty()
            || self.pending_replace.is_some()
            || self.teardowns_busy();
        let Some(switch) = handheld::renderer_switch(
            state.choice,
            now,
            need,
            settings.hdr && !planes,
            display_hdr && !planes,
            busy,
        ) else {
            return;
        };
        if let Err(error) = self.rebuild_renderer(
            true,
            settings.hdr && !planes,
            display_hdr && !planes,
            vulkan_video,
            switch.reason(),
        ) {
            // A busy device refuses this stream only; the next one asks again.
            let why = self.renderer_state.rebuild_refused(&error);
            if switch.needed() || matches!(error, Rebuild::Failed(_)) {
                self.gpu_failure = Some(why);
            }
        }
    }

    /// Straight to the display at Automatic, a stream that video planes can show goes back from
    /// the GPU renderer an earlier stream needed to OpenGL, the renderer the launcher starts on
    /// there (`handheld::back_to_planes`). A stream that would ask for the GPU renderer again on
    /// OpenGL (Vulkan video, as `switch_for_stream` asks) stays on it, and so does a stream while
    /// the device is still in use, as before.
    #[cfg(target_os = "linux")]
    fn back_to_planes(&mut self, settings: &config::Settings) {
        let kms_auto_planes =
            kms::active() && kms::renderer_for(self.renderer_state.choice, true) == Some(false);
        if !kms_auto_planes || sdl::renderer_name(self.renderer) != "gpu" {
            return;
        }
        let busy = self.stream_holds_renderer()
            || self.attempts.is_busy()
            || self.probe.is_some()
            || !self.ending_probes.is_empty()
            || self.pending_replace.is_some()
            || self.teardowns_busy();
        let needs_vulkan_video = || {
            let vulkan_choice = vulkan_video::Choice::from_environment();
            let vulkan_video = vulkan_video_possible(
                settings.decoder != DecoderPreference::Software,
                vulkan_choice,
                vaapi_map_switched_on(),
            );
            // In KMS direct-to-display mode, keep OpenGL video planes whenever VA-API works.
            gpu_for_vulkan_video(vulkan_video, vulkan_choice, false)
        };
        let on_planes =
            stream::kms_scanout::planned(settings, "opengl").is_ok() && !needs_vulkan_video();
        if !handheld::back_to_planes(kms_auto_planes, true, on_planes, busy) {
            return;
        }
        // OpenGL has no Vulkan video: a later stream that needs it asks for the GPU renderer again.
        if let Err(error) = self.rebuild_renderer(false, false, false, false, "video planes") {
            eprintln!(
                "nightjar: kms: staying on the GPU renderer for this stream: {}",
                error.text()
            );
        }
    }

    /// Switches macOS / Linux / SteamOS between an SDR swapchain and an HDR swapchain
    /// (`SDL_COLORSPACE_SRGB_LINEAR` / HDR10 PQ) while `Screen::HdrCalibration` is open on an
    /// HDR-capable display, restoring the previous SDR swapchain once calibration closes.
    /// Returns `true` when the renderer was recreated.
    // Linux & macOS (Unix): Windows uses `win_renderer::App::sync_hdr_calibration_swapchain`.
    #[cfg(unix)]
    pub(crate) fn sync_hdr_calibration_swapchain(&mut self) -> bool {
        if self.stream_holds_renderer()
            || self.attempts.is_busy()
            || self.probe.is_some()
            || !self.ending_probes.is_empty()
            || self.pending_replace.is_some()
        {
            return false;
        }
        let calibrating = self.launcher.screen == Screen::HdrCalibration;
        let is_gpu = sdl::renderer_name(self.renderer) == "gpu";
        // Under Linux tty/KMS with Renderer::Auto, an earlier SDR stream that promoted the
        // launcher to Vulkan `"gpu"` leaves `is_gpu == true`; return to OpenGL before opening
        // direct DRM/KMS HDR calibration planes.
        #[cfg(target_os = "linux")]
        if kms::active()
            && calibrating
            && is_gpu
            && self.renderer_state.choice == config::Renderer::Auto
            && !self.kms_hdr_cal_attempted
        {
            if self.teardowns_busy() && !self.join_teardowns(stream::LEAVE_WAIT) {
                return false;
            }
            match self.rebuild_renderer(false, false, false, false, "HDR calibration") {
                Ok(()) => {
                    self.gui.ctx.request_repaint();
                    return true;
                }
                Err(Rebuild::Busy(_)) => return false,
                Err(error @ Rebuild::Failed(_)) => {
                    self.kms_hdr_cal_attempted = true;
                    eprintln!(
                        "nightjar: kms: could not return to OpenGL for HDR calibration: {}",
                        error.text()
                    );
                    return false;
                }
            }
        }
        // Under Linux tty/KMS on the OpenGL launcher, drive 10-bit PQ DRM planes directly instead
        // of rebuilding OpenGL into Vulkan `"gpu"` (nightjar#313).
        #[cfg(target_os = "linux")]
        if kms::active() && !is_gpu {
            if calibrating {
                if self.kms_hdr_cal.is_some() || self.kms_hdr_cal_attempted {
                    return false;
                }
                self.kms_hdr_cal_attempted = true;
                let pattern = self.launcher.hdr_calibration.pattern();
                return match stream::kms_hdr_calibration::KmsHdrCalibration::open(
                    self.window,
                    &pattern,
                ) {
                    Ok(cal) => {
                        let overlay_r = cal.overlay_renderer();
                        self.kms_hdr_cal = Some(cal);
                        self.gui_to_overlay(overlay_r);
                        self.gui.ctx.request_repaint();
                        true
                    }
                    Err(why) => {
                        eprintln!(
                            "nightjar: kms: HDR calibration planes unavailable, showing SDR preview: {why}"
                        );
                        false
                    }
                };
            }
            self.kms_hdr_cal_attempted = false;
            if self.teardown_kms_hdr_calibration() {
                self.window_changed = true;
                self.gui.ctx.request_repaint();
                return true;
            }
            return false;
        }
        #[cfg(target_os = "linux")]
        if !calibrating {
            self.kms_hdr_cal_attempted = false;
            let _ = self.teardown_kms_hdr_calibration();
        }
        let swapchain_hdr = sdl::swapchain_takes_hdr(self.renderer);
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        let (display_hdr, can_use_hdr_backend, target_gpu_for_hdr, vulkan_video) =
            (sdl::window_display_hdr(self.window), true, is_gpu, false);
        // Only Metal can show HDR on Apple TV. Leave AVPlayer alone on ordinary launcher frames.
        #[cfg(target_os = "tvos")]
        let (display_hdr, can_use_hdr_backend, target_gpu_for_hdr, vulkan_video) = (
            calibrating && !swapchain_hdr && sdl::window_display_hdr(self.window),
            true,
            false,
            false,
        );
        #[cfg(target_os = "linux")]
        let (display_hdr, can_use_hdr_backend, target_gpu_for_hdr, vulkan_video) = (
            handheld::hdr_display(handheld::gamescope(), sdl::display_hdr_for(self.window)),
            linux_calibration_uses_gpu_swapchain(
                self.renderer_state.choice,
                self.renderer_state.gpu_failed.is_some(),
                kms::active(),
                is_gpu,
            ),
            true,
            self.renderer_state.vulkan_video,
        );
        let prev_state = self.hdr_calibration_swapchain;
        let Some(switch) = self.hdr_calibration_swapchain.decide(
            calibrating,
            display_hdr,
            is_gpu,
            swapchain_hdr,
            can_use_hdr_backend,
            target_gpu_for_hdr,
        ) else {
            return false;
        };
        if self.teardowns_busy() && !self.join_teardowns(stream::LEAVE_WAIT) {
            self.hdr_calibration_swapchain = prev_state;
            return false;
        }
        #[cfg(target_os = "linux")]
        if switch.hdr {
            stream::wl_scanout::set_brightness(stream::wl_scanout::Brightness::of_setting(
                self.launcher.settings.hdr_desktop_brightness,
            ));
        }
        match self.rebuild_renderer(
            switch.gpu,
            switch.hdr,
            switch.hdr,
            switch.gpu && vulkan_video,
            switch.reason,
        ) {
            Ok(()) => {
                self.gui.ctx.request_repaint();
                true
            }
            Err(Rebuild::Busy(_)) => {
                self.hdr_calibration_swapchain = prev_state;
                false
            }
            Err(error @ Rebuild::Failed(_)) => {
                #[cfg(target_os = "linux")]
                if switch.gpu {
                    let _ = self.renderer_state.rebuild_refused(&error);
                }
                #[cfg(not(target_os = "linux"))]
                let _ = error;
                self.gui.ctx.request_repaint();
                true
            }
        }
    }

    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    pub(crate) fn switch_for_stream(&mut self, settings: &config::Settings) {
        if self.stream_holds_renderer()
            || self.attempts.is_busy()
            || self.probe.is_some()
            || !self.ending_probes.is_empty()
            || self.pending_replace.is_some()
        {
            return;
        }
        let has_lut = settings.upscaling != config::Upscaling::MetalFx
            && stream::lut::display_needs_gpu_for_lut(
                &self.launcher.color_lut_store,
                &self.store.color_luts_dir(),
                &self.launcher.current_display_id,
                settings.hdr,
                settings.hdr,
            );
        let shaders = settings.codec.is_pyrowave()
            || settings.prefer_yuv444
            || settings.upscaling.is_shader()
            || settings.upscaling == config::Upscaling::Ai
            || (settings.decoder == DecoderPreference::Software
                && (settings.hdr || settings.sdr_10bit))
            || (settings.hdr && stream::hlg_requested())
            || has_lut;
        // Apple TV has no HDR renderer for a stream that needs shaders or a TV that can't show it.
        let hdr = settings.hdr
            && (!cfg!(target_os = "tvos") || (!shaders && sdl::window_display_hdr(self.window)));
        let wanted = (sdl::renderer_name(self.renderer) == "gpu") != shaders
            || sdl::swapchain_takes_hdr(self.renderer) != hdr;
        if wanted {
            // As on Linux: wait for the session still stopping, and refuse the start when it does
            // not end in time rather than skip the switch silently.
            if !self.join_teardowns(stream::LEAVE_WAIT) {
                self.gpu_failure = Some(teardown_switch_text().to_owned());
                return;
            }
            self.gpu_failure = self
                .rebuild_renderer(shaders, hdr, true, false, "the stream format")
                .err()
                .map(|error| error.text().to_owned());
        }
    }

    /// A changed Graphics card setting, applied once with nothing streaming: Nightjar closes and
    /// starts again when it draws on the other GPU (`gpu_adapters::choose_now`).
    #[cfg(windows)]
    pub(crate) fn apply_graphics_card(&mut self) {
        let choice = self.launcher.settings.graphics_card;
        if choice == self.graphics_card
            || self.stream_holds_renderer()
            || self.pending_replace.is_some()
            || self.recovery.is_lost()
            || self.recovery.pending_reconnect.is_some()
        {
            return;
        }
        // A start still connecting uses the device it would replace; a start that was cancelled or
        // timed out and whose worker has not let go of the graphics card blocks the change, and
        // says so once (it applies when that worker ends).
        if self.attempts.is_connecting() || self.probe.is_some() {
            return;
        }
        if self.attempts.is_busy() || self.teardowns_busy() {
            if self.graphics_card_blocked != Some(choice) {
                self.graphics_card_blocked = Some(choice);
                self.launcher.notify(
                    tr("Graphics card not changed"),
                    tr("A start that has ended is still using the graphics card, so it cannot be switched yet. The change is kept and applied when that start stops; if it does not stop, restart Nightjar."),
                );
            }
            return;
        }
        self.graphics_card_blocked = None;
        // Persist the new card choice first: if saving fails, restart would re-launch on the old
        // card while leaving Nightjar unexpectedly closed.
        if let Err(e) = self.store.save_settings(&self.launcher.settings) {
            eprintln!("nightjar: saving settings failed: {e}");
            self.graphics_card = choice;
            self.save_failed();
            return;
        }
        self.graphics_card = choice;
        if gpu_adapters::choose_now(
            choice,
            any_yuv444_asked(
                &self.launcher.settings,
                &self.hosts.records(),
                &self.launcher.profiles,
            ),
            self.store.dir(),
        ) {
            self.running = false;
        }
    }

    /// Back in the launcher on Apple TV, the renderer made for an HDR stream is made again for
    /// SDR, which gives the TV's display mode back (`sdl::create_renderer_with`).
    #[cfg(target_os = "tvos")]
    pub(crate) fn leave_hdr_after_stream(&mut self) {
        let hdr = self.launcher.screen != Screen::HdrCalibration
            && sdl::renderer_is(self.renderer, "metal")
            && sdl::swapchain_takes_hdr(self.renderer);
        if !hdr || self.hdr_leave_retry.is_some_and(|at| Instant::now() < at) {
            return;
        }
        // A start on its way, or one that waits for an answer, keeps the mode it was made for.
        let busy = self.stream_comes()
            || self.stream_holds_renderer()
            || self.attempts.is_busy()
            || !self.ending_probes.is_empty()
            || self.teardowns_busy();
        if busy {
            self.hdr_leave_retry = Some(Instant::now() + Duration::from_secs(1));
            return;
        }
        self.hdr_leave_retry = None;
        match self.rebuild_renderer(false, false, false, false, "the launcher in SDR") {
            Ok(()) => {}
            Err(Rebuild::Busy(_)) => self.hdr_leave_retry = Some(Instant::now() + Duration::from_secs(1)),
            Err(error @ Rebuild::Failed(_)) => eprintln!(
                "nightjar: the SDR renderer after an HDR stream could not be made: {}",
                error.text()
            ),
        }
    }

    /// Back in the launcher straight to the display (KMS), the GPU renderer made for an HDR stream
    /// is made again for SDR (`handheld::sdr_after_hdr_stream`), so the display leaves HDR as it
    /// does after a stream on OpenGL's video planes. At Automatic with video planes it goes back to
    /// OpenGL, the renderer the launcher starts on there, as `back_to_planes` would before the next
    /// stream. The next HDR stream switches again (`switch_for_stream`). A device still in use asks
    /// again after a pause.
    #[cfg(target_os = "linux")]
    pub(crate) fn leave_hdr_after_stream(&mut self) {
        if self.launcher.screen == Screen::HdrCalibration {
            return;
        }
        // A renderer the KMS guard kept at SDR (`handheld::kms_gpu_hdr`) has no HDR to leave.
        let hdr_swapchain = self.renderer_state.made_for_hdr
            && kms::active()
            && sdl::swapchain_takes_hdr(self.renderer);
        if !hdr_swapchain || self.hdr_leave_retry.is_some_and(|at| Instant::now() < at) {
            return;
        }
        let busy = self.stream_holds_renderer()
            || self.pending_replace.is_some()
            || self.attempts.is_connecting()
            || self.attempts.is_busy()
            || self.probe.is_some()
            || !self.ending_probes.is_empty()
            || self.teardowns_busy();
        if !handheld::sdr_after_hdr_stream(true, true, hdr_swapchain, busy) {
            self.hdr_leave_retry = Some(Instant::now() + Duration::from_secs(1));
            return;
        }
        self.hdr_leave_retry = None;
        let gpu = kms::renderer_for(self.renderer_state.choice, true) != Some(false);
        let vulkan_video = gpu && self.renderer_state.vulkan_video;
        match self.rebuild_renderer(gpu, false, false, vulkan_video, "the launcher in SDR") {
            Ok(()) => {}
            Err(Rebuild::Busy(_)) => {
                self.hdr_leave_retry = Some(Instant::now() + Duration::from_secs(1))
            }
            // A renderer of the old kind was made in its place, not for HDR: nothing to ask again.
            Err(error @ Rebuild::Failed(_)) => eprintln!(
                "nightjar: the SDR renderer after an HDR stream could not be made: {}",
                error.text()
            ),
        }
    }

    /// A changed Renderer setting, applied once with nothing streaming (`handheld::renderer_for_choice`).
    #[cfg(target_os = "linux")]
    pub(crate) fn apply_renderer_choice(&mut self) {
        let choice = self.launcher.settings.renderer;
        if choice == self.renderer_state.choice
            || self.stream_holds_renderer()
            || self.pending_replace.is_some()
        {
            return;
        }
        // As `apply_graphics_card`: a start still connecting waits; one that ended (its worker or
        // a decoder check) and has not let go of the device blocks the change, and says so once.
        if self.attempts.is_connecting() || self.probe.is_some() {
            return;
        }
        if self.attempts.is_busy() || !self.ending_probes.is_empty() || self.teardowns_busy() {
            if self.renderer_choice_blocked != Some(choice) {
                self.renderer_choice_blocked = Some(choice);
                self.launcher.notify(
                    tr("Renderer not changed"),
                    tr("A start that has ended is still using the graphics card, so it cannot be switched yet. The change is kept and applied when that start stops; if it does not stop, restart Nightjar."),
                );
            }
            return;
        }
        // A decoder still dropping on the old device defers the change; it is asked again after a pause.
        if self
            .renderer_choice_retry
            .is_some_and(|at| Instant::now() < at)
        {
            return;
        }
        self.renderer_choice_retry = None;
        let currently_gpu = sdl::renderer_name(self.renderer) == "gpu";
        let vulkan_choice = vulkan_video::Choice::from_environment();
        let vulkan_possible = vulkan_video_possible(
            self.launcher.settings.decoder != DecoderPreference::Software,
            vulkan_choice,
            vaapi_map_switched_on(),
        );
        let promote_auto_to_gpu = choice == config::Renderer::Auto
            && !currently_gpu
            && !kms::active()
            && gpu_for_vulkan_video(vulkan_possible, vulkan_choice, true);
        let Some(gpu) = handheld::renderer_for_choice(choice, currently_gpu)
            .or_else(|| promote_auto_to_gpu.then_some(true))
        else {
            self.renderer_choice_blocked = None;
            self.renderer_state.choice = choice;
            return;
        };
        let want_vulkan_video = gpu && (self.renderer_state.vulkan_video || vulkan_possible);
        match self.rebuild_renderer(gpu, false, false, want_vulkan_video, "the Renderer setting") {
            Ok(()) => {
                self.renderer_choice_blocked = None;
                self.renderer_state.choice = choice;
                if gpu {
                    self.renderer_state.gpu_failed = None;
                }
            }
            Err(Rebuild::Busy(_)) => {
                // The choice stays unapplied (`renderer_state.choice` is the one last applied).
                self.renderer_choice_retry = Some(Instant::now() + Duration::from_secs(2));
                if self.renderer_choice_blocked != Some(choice) {
                    self.renderer_choice_blocked = Some(choice);
                    self.launcher.notify(
                        tr("Renderer not changed"),
                        tr("A start that has ended is still using the graphics card, so it cannot be switched yet. The change is kept and applied when that start stops; if it does not stop, restart Nightjar."),
                    );
                }
            }
            Err(error @ Rebuild::Failed(_)) => {
                self.renderer_choice_blocked = None;
                self.renderer_state.choice = choice;
                if gpu {
                    self.renderer_state.gpu_failed = Some(error.text().to_owned());
                }
                self.launcher.message(
                    tr("Renderer"),
                    trf("The renderer could not be made: {}.", &[&error.text()]),
                );
            }
        }
    }

    /// Makes the Unix (Linux/macOS) renderer again on the same window, as the GPU renderer (`gpu`)
    /// or OpenGL/Metal, with nothing streaming or launching on it: what the GUI made on the old
    /// one goes first and comes back on the new one, and what run() took from the renderer is
    /// taken again. `hdr`: for an HDR stream (`display_hdr`: a display has HDR on). When the
    /// renderer asked for cannot be made, one of the old kind is (the GPU renderer once more
    /// without Vulkan video's options, never OpenGL/Metal in its place), and the error says why;
    /// with none at all Nightjar ends, loudly.
    // Linux (gpu/opengl) and macOS (gpu/metal) share dynamic renderer rebuild on the live window.
    #[cfg(unix)]
    fn rebuild_renderer(
        &mut self,
        gpu: bool,
        hdr: bool,
        display_hdr: bool,
        vulkan_video: bool,
        reason: &str,
    ) -> Result<(), Rebuild> {
        // A session still stopping on this renderer's GPU device keeps it: the caller says the
        // change waits, with the message a start that has ended gets.
        if self.teardowns_busy() {
            return Err(Rebuild::Busy(tr("A start that has ended is still using the graphics card, so it cannot be switched yet. The change is kept and applied when that start stops; if it does not stop, restart Nightjar.").to_owned()));
        }
        // A decoder kept for a reconnect may borrow or hold this device: it goes first, within the
        // leaving deadline; one that does not let go keeps the renderer, as a stuck teardown does.
        if !stream::decoder_cache::clear(Instant::now() + stream::LEAVE_WAIT) {
            return Err(Rebuild::Busy(tr("A start that has ended is still using the graphics card, so it cannot be switched yet. The change is kept and applied when that start stops; if it does not stop, restart Nightjar.").to_owned()));
        }
        let from = sdl::renderer_name(self.renderer);
        let wanted = if gpu {
            "gpu"
        } else if cfg!(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos"
        )) {
            "metal"
        } else {
            "opengl"
        };
        // Waits for a settings probe still on the old device, and forgets what it found.
        stream::pyrowave_mode::settings_probe_reset();
        // And for the latency benchmark's decoders, which may decode on the old device.
        if !self
            .latency_bench
            .finish_until(Instant::now() + stream::LEAVE_WAIT)
        {
            self.launcher.latency_bench = self.latency_bench.state();
            return Err(Rebuild::Busy(tr("A start that has ended is still using the graphics card, so it cannot be switched yet. The change is kept and applied when that start stops; if it does not stop, restart Nightjar.").to_owned()));
        }
        self.launcher.latency_bench = self.latency_bench.state();
        // Reclaim any timed-out native Vulkan decode sessions parked on this renderer's device
        // before releasing KMS calibration or GUI resources; if quiescence cannot be confirmed,
        // keep the existing renderer intact and defer the switch.
        // SAFETY: `self.renderer` is live on the main thread.
        if !unsafe { crate::sdl::reclaim_renderer_device(self.renderer) } {
            return Err(Rebuild::Busy(tr("A start that has ended is still using the graphics card, so it cannot be switched yet. The change is kept and applied when that start stops; if it does not stop, restart Nightjar.").to_owned()));
        }
        let _ = self.teardown_kms_hdr_calibration();
        self.hdr_cal_painter.release();
        self.gui.release_renderer();
        // SAFETY: the renderer run() made, its textures freed, with no stream or launch using it.
        if !unsafe { crate::sdl::destroy_renderer(self.renderer) } {
            // The renderer was preserved; restore released GUI state so it keeps drawing.
            self.gui.renderer_changed();
            reset_launcher_textures(&mut self.hosts, &mut self.launcher, &self.gui.ctx);
            return Err(Rebuild::Busy(tr("A start that has ended is still using the graphics card, so it cannot be switched yet. The change is kept and applied when that start stops; if it does not stop, restart Nightjar.").to_owned()));
        }
        if hdr {
            sdl::set_hdr_asked(true);
        }
        // Only an HDR stream's renderer may present as HDR10 PQ; the launcher and SDR streams keep
        // the window target.
        sdl::set_hdr_stream(hdr && display_hdr);
        let mut made = sdl::create_renderer_with(self.window, gpu, vulkan_video);
        #[cfg(target_os = "linux")]
        let mut vulkan_video = vulkan_video;
        #[allow(unused_mut)] // Linux can retry with fewer Vulkan extensions.
        let mut failure = if made.is_null() {
            Some(sdl::error())
        } else if gpu && sdl::renderer_name(made) != "gpu" {
            Some(
                sdl::gpu_renderer_failure()
                    .unwrap_or_else(|| format!("SDL made {:?} instead", sdl::renderer_name(made))),
            )
        } else {
            None
        };
        #[cfg(target_os = "linux")]
        if failure.is_some() && gpu && from == "gpu" {
            // SDL's own fallback is OpenGL: from the GPU renderer, the GPU renderer once more, plainly.
            if !made.is_null() {
                // SAFETY: the renderer just made, nothing on it yet.
                let _ = unsafe { crate::sdl::destroy_renderer(made) };
            }
            made = sdl::create_renderer_with(self.window, true, false);
            if !made.is_null() && sdl::renderer_name(made) == "gpu" {
                eprintln!(
                    "nightjar: the GPU renderer for {reason} is made without Vulkan video: {}",
                    failure.take().unwrap_or_default()
                );
                vulkan_video = false;
            }
        }
        if made.is_null() {
            #[cfg(target_os = "linux")]
            let previous_vulkan = self.renderer_state.vulkan_video;
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            let previous_vulkan = false;
            made = sdl::create_renderer_with(self.window, from == "gpu", previous_vulkan);
        }
        if made.is_null() && from == "gpu" {
            made = sdl::create_renderer_with(self.window, false, false);
        }
        sdl::set_hdr_stream(false);
        if made.is_null() {
            no_renderer(&format!(
                "the {wanted:?} renderer for {reason} and the {from:?} one before it could not be made ({})",
                sdl::error()
            ));
        }
        // SAFETY: the renderer just made.
        unsafe { SDL_SetRenderVSync(made, 1) };
        self.renderer = made;
        self.gui.renderer_changed();
        reset_launcher_textures(&mut self.hosts, &mut self.launcher, &self.gui.ctx);
        self.launcher.gpu_device = renderer_gpu_device(made).map(|d| d.0 as usize);
        self.forget_decoder_checks();
        self.window_changed = true;
        self.refresh_hdr_display();
        let to = sdl::renderer_name(made);
        #[cfg(target_os = "linux")]
        {
            self.renderer_state.made_for_hdr = to == "gpu" && hdr && display_hdr;
            if failure.is_none() {
                self.renderer_state.vulkan_video = to == "gpu" && vulkan_video;
            }
        }
        match failure {
            None => {
                eprintln!("nightjar: renderer switched from {from:?} to {to:?} for {reason}");
                Ok(())
            }
            Some(why) => {
                eprintln!(
                    "nightjar: renderer {from:?} could not switch to {wanted:?} for {reason} ({why}); drawing with {to:?}"
                );
                Err(Rebuild::Failed(why))
            }
        }
    }

    /// A render device event (`renderer_gone`), from the launcher's loop or a stream's: Windows
    /// and Linux recreate the renderer in the launcher's next frame (`recover_renderer`).
    pub(crate) fn note_render_device(&mut self, kind: SDL_EventType) {
        let gone = renderer_gone(kind);
        #[cfg(any(windows, target_os = "linux"))]
        if gone {
            self.recovery.lost = true;
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        let _ = gone;
    }

    /// Intel Macs: an SDR picture's color space follows its display, in the launcher and in a stream.
    pub(crate) fn note_display_colors(&self, kind: SDL_EventType) {
        #[cfg(target_os = "macos")]
        if crate::startup::other_display_colors(kind) {
            sdl::follow_display_colors(self.renderer);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = kind;
    }

    /// Whether the renderer's device is known to be lost or has a pending SDL render-device event.
    /// Always false on Apple targets, where `recover_renderer` does not apply.
    pub(crate) fn is_renderer_lost(&self) -> bool {
        #[cfg(any(windows, target_os = "linux"))]
        {
            self.recovery.is_lost()
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            false
        }
    }

    /// Sets the renderer's V-Sync interval unless the render device is already lost (SDL3's
    /// `D3D11_ReleaseAll` zeroes `swapChain` without clearing `swapChainFlags`, so calling
    /// `SDL_SetRenderVSync` on a lost D3D11 renderer dereferences a null swap chain).
    pub(crate) fn set_render_vsync(&self, interval: i32) {
        if !self.is_renderer_lost() {
            // SAFETY: renderer call on the main thread while the render device is live.
            unsafe { SDL_SetRenderVSync(self.renderer, interval) };
        }
    }

    /// Suspends launcher and Workstation SDL audio before spawning `Connecting::start`, registers
    /// the attempt with `self.attempts`, and watches its shared device-loss latch through start
    /// and asynchronous teardown.
    ///
    /// Releasing any open mono/stereo SDL audio streams before the connection worker opens
    /// streaming audio guarantees SDL3 closes its 2-channel physical playback device first so
    /// 5.1/7.1 streams open natively at 6 or 8 channels instead of downmixing to stereo (#299).
    pub(crate) fn begin_attempt(&mut self, plan: LaunchPlan, stopping: Vec<stream::Teardown>) {
        self.ui_feedback.suspend_for_stream();
        self.work.set_stream_audio_suppressed(true);
        self.lock_watch.stream_starts();
        #[cfg(target_os = "ios")]
        let plan = self.size_above_pad(plan);
        let connecting = Connecting::start(plan, self.waker.clone(), stopping);
        #[cfg(any(windows, target_os = "linux"))]
        self.recovery.watch_loss(connecting.loss_flag());
        self.attempts.begin(connecting);
    }

    /// Records render-device loss from a stream's `exit` or latched device-loss flag, keeps
    /// watching the stream's shared loss flag through asynchronous teardown, and (on Windows)
    /// keeps its device reference so `recover_renderer` can log `GetDeviceRemovedReason()` and
    /// flush releases.
    pub(crate) fn note_stream_end_device(
        &mut self,
        exit: &Exit,
        streaming: &mut Streaming,
    ) -> bool {
        #[cfg(any(windows, target_os = "linux"))]
        {
            self.recovery.watch_loss(streaming.loss_flag());
            if matches!(exit, Exit::RenderDeviceLost(_)) || streaming.render_device_lost() {
                self.recovery.lost = true;
            }
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        let _ = (exit, streaming);
        let lost = self.is_renderer_lost();
        #[cfg(windows)]
        if lost {
            self.recovery.lost = true;
            self.recovery.remember_device(streaming.take_device());
        }
        lost
    }

    /// Starts a stream reconnect immediately, or defers it until `recover_renderer` replaces a
    /// lost Windows or Linux render device.
    pub(crate) fn start_or_defer_reconnect(
        &mut self,
        plan: LaunchPlan,
        teardown: stream::Teardown,
        renderer_lost: bool,
    ) {
        // Split screen: the other side may wait for the new device already.
        let mut plan = match self.split_waits_to_reconnect(plan) {
            Ok(plan) => plan,
            Err(()) => return self.push_teardown(teardown),
        };
        #[cfg(any(windows, target_os = "linux"))]
        if renderer_lost {
            self.recovery.defer_reconnect(plan);
            self.push_teardown(teardown);
            return;
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        let _ = renderer_lost;
        self.refresh_plan(&mut plan);
        let mut stopping = self.take_stopping();
        stopping.push(teardown);
        self.begin_attempt(plan, stopping);
    }

    /// Whether a mid-stream reconnect is waiting for `recover_renderer` to finish.
    pub(crate) fn has_pending_device_reconnect(&self) -> bool {
        #[cfg(any(windows, target_os = "linux"))]
        {
            self.recovery.pending_reconnect.is_some()
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            false
        }
    }

    /// Ends the stream with `exit` and updates `--autostream` if active.
    pub(crate) fn finish_stream_exit(&mut self, exit: Exit) {
        let exit = self.split_takeover_exit(exit);
        // A split screen side that ended for good leaves the other to play alone.
        if self.split_stream_exit(&exit) {
            return;
        }
        let planned = matches!(exit, Exit::User);
        self.end_stream(exit);
        // A split screen side reconnecting: the side still playing takes the window back.
        self.split_after_end();
        let reconnecting = self.attempts.is_connecting() || self.has_pending_device_reconnect();
        if let Some(auto) = self.autostream.as_mut()
            && !auto.stream_ended(planned, reconnecting)
        {
            self.running = false;
        }
    }

    /// Checks whether a launcher present lost the render device (via SDL event or, on Windows,
    /// `GetDeviceRemovedReason()` on `DXGI_ERROR_DEVICE_RESET`) and recovers before commands run.
    pub(crate) fn recover_after_launcher_present(&mut self, present_failed: bool) {
        if present_failed {
            eprintln!(
                "nightjar: launcher SDL_RenderPresent failed: {}",
                sdl::error()
            );
        }
        #[cfg(windows)]
        {
            self.recovery.poll_watched_losses();
            if self.recovery.is_lost()
                || self
                    .recovery
                    .check_launcher_present_failure(present_failed, self.renderer_device())
            {
                self.recover_renderer();
            }
        }
        #[cfg(target_os = "linux")]
        {
            self.recovery.poll_watched_losses();
            if self.recovery.is_lost() {
                self.recover_renderer();
            }
        }
    }

    /// Recreates the Linux renderer after SDL reports render-device loss/reset (`renderer_gone` or
    /// `Exit::RenderDeviceLost`). Guards against infinite loss loops via [`RemakeGuard`], tears
    /// down pending launches/probes on the dead device, rebuilds the renderer (falling back
    /// visibly to OpenGL if Vulkan cannot be recreated), and resumes any deferred reconnect.
    #[cfg(target_os = "linux")]
    pub(crate) fn recover_renderer(&mut self) {
        self.library_probe.renderer_lost();
        self.recovery.lost = false;
        let from = sdl::renderer_name(self.renderer);
        eprintln!("nightjar: the Linux {from:?} render device was lost; rebuilding the renderer");
        if let Some(connecting) = self.attempts.take() {
            eprintln!("nightjar: the launch connecting on the lost device ends");
            self.attempts.end(connecting);
            self.launcher.message(
                tr("The stream could not start"),
                tr("The graphics driver was reset, which ended the stream. Connect again."),
            );
        }
        if let Some(probe) = self.probe.take() {
            let (launch, name) = (probe.launch(), probe.app_name().to_owned());
            eprintln!("nightjar: the decoder checks on the lost device end");
            self.ending_probes.push(probe);
            if let Some(launch) = launch {
                self.start_failed(
                    launch,
                    Some(name),
                    None,
                    tr("The graphics driver was reset, which ended the stream. Connect again.")
                        .to_owned(),
                );
            }
        }
        if let Some((launch, name)) =
            release_pending_replace(&mut self.pending_replace, &mut self.launcher.dialog, None)
        {
            eprintln!(
                "nightjar: the launch waiting to replace the running app ends on the lost device"
            );
            self.start_failed(
                launch,
                Some(name),
                None,
                tr("The graphics driver was reset, which ended the stream. Connect again.")
                    .to_owned(),
            );
        }
        if !self.recovery.remakes.allow(Instant::now()) {
            no_renderer(&format!(
                "the graphics driver lost its device {} times within {} seconds",
                RemakeGuard::MOST,
                RemakeGuard::WITHIN.as_secs()
            ));
        }
        // Linux holds no refcounted GPU device handle (`DeviceRef` is a no-op outside Windows):
        // every connecting attempt, decoder probe, PyroWave settings probe, and stream teardown
        // that may hold a raw `SDL_GPUDevice*` must exit before `rebuild_renderer` destroys the
        // old renderer, or we exit loudly without freeing the device under an active worker.
        let deadline = Instant::now() + stream::LEAVE_WAIT;
        let mut probes_stopped = true;
        for probe in std::mem::take(&mut self.ending_probes) {
            probes_stopped &= probe.finish_until(deadline);
        }
        let pyrowave_stopped = stream::pyrowave_mode::settings_probe_finish_until(deadline);
        for teardown in self.attempts.drain_teardowns() {
            self.push_teardown(teardown);
        }
        let teardowns_stopped =
            self.join_teardowns(deadline.saturating_duration_since(Instant::now()));
        let mut attempts_stopped = false;
        stream::end_all_before(
            self.attempts.take_all(),
            deadline.saturating_duration_since(Instant::now()),
            || {
                attempts_stopped = true;
            },
        );
        let bench_stopped = self.latency_bench.finish_until(deadline);
        self.launcher.latency_bench = self.latency_bench.state();
        if !probes_stopped
            || !pyrowave_stopped
            || !teardowns_stopped
            || !attempts_stopped
            || !bench_stopped
        {
            no_renderer(
                "a background launch, decoder probe, latency benchmark, or teardown did not release the lost graphics device in time",
            );
        }
        // Every worker on the old renderer has exited above: clear old-device loss watches before
        // recreating the renderer so none can re-trigger recovery on the new device.
        self.recovery.lost = false;
        self.recovery.clear_watched_losses();
        // The lost device's own events. One that comes from here on is another loss, and stays.
        // SAFETY: only drops queued events, on the main thread.
        unsafe {
            SDL_FlushEvents(
                SDL_EVENT_RENDER_TARGETS_RESET.0,
                SDL_EVENT_RENDER_DEVICE_LOST.0,
            );
        }
        let want_gpu = from == "gpu";
        let want_vk_video = want_gpu && self.renderer_state.vulkan_video;
        // Make the stream's output directly, before refreshing the plan's luminance.
        let hdr = recovery_hdr(
            want_gpu,
            self.recovery
                .pending_reconnect
                .iter()
                .chain(self.split.as_ref().and_then(SplitScreen::waiting)),
        );
        let display_hdr = hdr
            && handheld::hdr_display(handheld::gamescope(), sdl::display_hdr_for(self.window));
        if let Err(error) =
            self.rebuild_renderer(want_gpu, hdr, display_hdr, want_vk_video, "render device loss")
        {
            match error {
                Rebuild::Busy(why) => {
                    no_renderer(&format!(
                        "the lost {from:?} renderer is still busy and cannot be safely recreated ({why})"
                    ));
                }
                Rebuild::Failed(why) => {
                    if want_gpu {
                        eprintln!(
                            "nightjar: Vulkan GPU renderer recovery failed ({why}); falling back to OpenGL"
                        );
                        self.renderer_state.gpu_failed = Some(why.clone());
                        // It may have made OpenGL's in its place already.
                        if !sdl::renderer_is(self.renderer, "opengl")
                            && let Err(gl_err) = self.rebuild_renderer(
                                false,
                                false,
                                false,
                                false,
                                "OpenGL fallback after render device loss",
                            )
                        {
                            no_renderer(&format!(
                                "neither GPU nor OpenGL renderer could be rebuilt after device loss ({why}; {})",
                                gl_err.text()
                            ));
                        }
                        self.launcher.notify(
                            tr("Renderer"),
                            trf("Nightjar couldn’t start the graphics renderer. {}", &[&why]),
                        );
                    } else {
                        no_renderer(&format!(
                            "the {from:?} renderer could not be rebuilt after device loss ({why})"
                        ));
                    }
                }
            }
        }
        self.work.recover_renderers();
        if let Some(mut plan) = self.recovery.take_reconnect()
            && self.running
        {
            eprintln!(
                "nightjar: reconnecting {} after Linux renderer recovery",
                plan.app.name
            );
            self.refresh_plan(&mut plan);
            let stopping = self.take_stopping();
            self.begin_attempt(plan, stopping);
        }
    }

    /// Makes the window's renderer again once SDL lost its Direct3D 11 device (`renderer_gone`),
    /// before this frame's commands, so that nothing launches on the old device: SDL leaves its
    /// pointer behind, freed, when it cannot make another. SDL makes the device again once by
    /// itself, with every texture gone; when that fails its renderer has no device and never
    /// presents again, and the window kept its last picture with nothing on it answering
    /// (nightjar#115: the connecting screen, frozen, Cancel unanswered). A launch still connecting
    /// ends, as its decoder is on the old device, which the launch holds (`media::DeviceRef`); so
    /// do the decoder checks before one. With no renderer to be had, or a driver that loses each
    /// new one (`RemakeGuard`), Nightjar ends, loudly.
    #[cfg(windows)]
    pub(crate) fn recover_renderer(&mut self) {
        self.library_probe.renderer_lost();
        self.recovery.lost = false;
        self.recovery.clear_watched_losses();
        // Direct3D's reason, from a launch's or ended stream's hold on the old device; with none,
        // SDL let it go.
        let why = self
            .launch_devices()
            .chain(self.recovery.lost_devices.iter())
            .find_map(|device| device.removed_reason());
        let why = why.map_or(String::new(), |why| format!(" ({why})"));
        eprintln!(
            "nightjar: the renderer's Direct3D 11 device was lost{why}; the renderer is made again"
        );
        if let Some(connecting) = self.attempts.take() {
            eprintln!("nightjar: the launch connecting on the lost device ends");
            self.attempts.end(connecting);
            self.launcher.message(
                tr("The stream could not start"),
                tr("The graphics driver was reset, which ended the stream. Connect again."),
            );
        }
        if let Some(probe) = self.probe.take() {
            let (launch, name) = (probe.launch(), probe.app_name().to_owned());
            eprintln!("nightjar: the decoder checks on the lost device end");
            self.ending_probes.push(probe);
            if let Some(launch) = launch {
                self.start_failed(
                    launch,
                    Some(name),
                    None,
                    tr("The graphics driver was reset, which ended the stream. Connect again.")
                        .to_owned(),
                );
            }
        }
        if let Some((launch, name)) = release_pending_replace(
            &mut self.pending_replace,
            &mut self.launcher.dialog,
            Some(&mut self.recovery.lost_devices),
        ) {
            eprintln!(
                "nightjar: the launch waiting to replace the running app ends on the lost device"
            );
            self.start_failed(
                launch,
                Some(name),
                None,
                tr("The graphics driver was reset, which ended the stream. Connect again.")
                    .to_owned(),
            );
        }
        if !self.recovery.remakes.allow(Instant::now()) {
            no_renderer(&format!(
                "the graphics driver lost its device {} times within {} seconds{why}",
                RemakeGuard::MOST,
                RemakeGuard::WITHIN.as_secs()
            ));
        }
        // Wait for any ending stream's teardown (`Session::stop`) so its decoder releases COM
        // references on the old device before SDL destroys the renderer and flushes the swap chain.
        if !self.join_teardowns(stream::LEAVE_WAIT) {
            eprintln!(
                "nightjar: a stream's teardown is still letting go of the lost device after {} ms; continuing renderer recovery",
                stream::LEAVE_WAIT.as_millis()
            );
        }
        // Waits for a settings probe and the latency benchmark, which may decode on the old device.
        stream::pyrowave_mode::settings_probe_reset();
        self.latency_bench.finish();
        self.launcher.latency_bench = self.latency_bench.state();
        let _ = self.teardown_kms_hdr_calibration();
        self.hdr_cal_painter.release();
        self.gui.release_renderer();
        let old = self.renderer;
        let kind = sdl::renderer_name(old);
        // The colorspace it was made in: scRGB when the start asked for the GPU renderer.
        let linear = sdl::renderer_linear(old);
        // A decoder kept for a reconnect holds a reference to the old device, which the remake waits to see go.
        // Every Windows decoder holds its own: FFmpeg's D3D11VA through `DeviceRef`'s clone, and
        // PyroWave's GPU decoder through the D3D11 textures and fences it made on the device (its
        // Vulkan side is a device of its own). So a drop that is slow costs the remake's wait, not
        // a use after free, and the process goes on.
        if !stream::decoder_cache::clear(Instant::now() + stream::LEAVE_WAIT) {
            eprintln!(
                "nightjar: a decoder kept from the last stream is still letting go of the lost device; the remake waits for its references"
            );
        }
        // SAFETY: the renderer run() made, its gui textures freed. No stream runs in the launcher's
        // frame, and a launch or a decoder still on the old device holds that device itself.
        let _ = unsafe { crate::sdl::destroy_renderer(old) };
        // The old swap chain stays on the window, which then takes no new one, while anything
        // else holds its device (a launch's `LaunchPlan::device`, its decoder, or an ended stream):
        // Direct3D destroys it at the device's next flush. Taking `lost_devices` drops our own
        // references as soon as the flush completes, before `remake_renderer`.
        let mut devices: Vec<_> = self.launch_devices().cloned().collect();
        devices.extend(std::mem::take(&mut self.recovery.lost_devices));
        Self::flush_released(devices, Self::FLUSH_WAIT);
        // The lost device's own events. One that comes from here on is another loss, and stays.
        // SAFETY: only drops queued events, on the main thread.
        unsafe {
            SDL_FlushEvents(
                SDL_EVENT_RENDER_TARGETS_RESET.0,
                SDL_EVENT_RENDER_DEVICE_LOST.0,
            );
        }
        // An HDR stream comes back on it, and the loss can have changed the window's HDR state.
        sdl::refollow_screen_hdr(self.window);
        let made = sdl::remake_renderer(self.window, linear, &kind, Duration::from_secs(10));
        if made.is_null() {
            no_renderer(&format!(
                "the {kind:?} renderer could not be made again after its device was lost ({})",
                sdl::error()
            ));
        }
        self.work.recover_renderers();
        if !nightjar_desktop_media::render_device::event_pending() {
            // SAFETY: the renderer just made, its device live.
            unsafe { SDL_SetRenderVSync(made, 1) };
        }
        self.renderer = made;
        self.gui.renderer_changed();
        reset_launcher_textures(&mut self.hosts, &mut self.launcher, &self.gui.ctx);
        self.launcher.gpu_device = renderer_gpu_device(made).map(|d| d.0 as usize);
        self.launcher.tearing_supported = media::swapchain_allows_tearing(sdl::renderer_pointer(
            made,
            SDL_PROP_RENDERER_D3D11_SWAPCHAIN_POINTER,
        ));
        let device = sdl::renderer_pointer(made, SDL_PROP_RENDERER_D3D11_DEVICE_POINTER);
        // What the probes found was found on the old device, or its loss.
        self.forget_decoder_checks();
        self.window_changed = true;
        self.refresh_hdr_display();
        let gpu = gpu_adapters::renderer_gpu(device).unwrap_or_else(|| "an unknown GPU".to_owned());
        eprintln!(
            "nightjar: renderer {} made again on {gpu}, tearing {}",
            sdl::renderer_name(made),
            self.launcher.tearing_supported
        );
        // If a running stream was ended by this device loss, reconnect on the fresh renderer now.
        if let Some(mut plan) = self.recovery.take_reconnect()
            && self.running
        {
            eprintln!(
                "nightjar: reconnecting {} after renderer recovery",
                plan.app.name
            );
            self.refresh_plan(&mut plan);
            let stopping = self.take_stopping();
            self.begin_attempt(plan, stopping);
        }
    }

    /// How long a remake waits for the old devices to flush what their users let go of: the flush
    /// takes a decoder's lock, which a start stuck in a driver call may hold.
    #[cfg(windows)]
    pub(super) const FLUSH_WAIT: Duration = Duration::from_secs(2);

    /// Flushes `devices` on a thread of their own, waited for at most `wait`: the remake then goes
    /// on even when a stuck decoder holds the device's lock, instead of freezing the window before
    /// it. What a device still holds when the wait ends stays on the window; the remake's tries
    /// say what they made of it.
    #[cfg(windows)]
    pub(super) fn flush_released(devices: Vec<media::DeviceRef>, wait: Duration) {
        if devices.is_empty() {
            return;
        }
        let (sender, flushed) = channel();
        let spawned = std::thread::Builder::new()
            .name("renderer flush".into())
            .spawn(move || {
                for device in devices {
                    device.flush_released();
                }
                let _ = sender.send(());
            });
        match spawned {
            Ok(_) => match flushed.recv_timeout(wait) {
                Ok(()) => {}
                Err(_) => eprintln!(
                    "nightjar: the old device did not flush within {} ms (a decoder still holds it); the renderer is made again without waiting",
                    wait.as_millis()
                ),
            },
            Err(e) => eprintln!("nightjar: the device flush thread cannot start: {e}"),
        }
    }

    /// The holds launches keep on the renderer's device (`LaunchPlan::device`): a start
    /// connecting or ending, a decoder check running or let go of, and one waiting to replace a
    /// game.
    #[cfg(windows)]
    pub(super) fn launch_devices(&self) -> impl Iterator<Item = &media::DeviceRef> {
        let connecting = self.attempts.devices();
        let probes = self
            .probe
            .iter()
            .chain(self.ending_probes.iter())
            .map(LaunchProbe::device);
        connecting
            .chain(self.pending_replace.iter().map(|plan| &plan.device))
            .chain(probes)
    }

    /// The renderer's device, for PyroWave decoding on the GPU.
    pub(crate) fn gpu_device(&self) -> Option<stream::pipeline::GpuDevice> {
        #[cfg(windows)]
        if self.recovery.is_lost() {
            return None;
        }
        renderer_gpu_device(self.renderer)
    }

    /// The renderer's device as it is now (null: none): the one a launch holds and decodes on
    /// ([`media::DeviceRef`]). None while it is lost: SDL may have freed it (`recover_renderer`).
    pub(crate) fn renderer_device(&self) -> *mut std::ffi::c_void {
        self.gpu_device()
            .map_or(std::ptr::null_mut(), |device| device.0)
    }

    pub(crate) fn hardware(&self, settings: &config::Settings) -> Hardware {
        if settings.decoder == DecoderPreference::Software {
            return Hardware::None;
        }
        #[cfg(windows)]
        if self.recovery.is_lost() {
            return Hardware::None;
        }
        if cfg!(windows) {
            if sdl::renderer_name(self.renderer) == "direct3d11" {
                let device =
                    sdl::renderer_pointer(self.renderer, SDL_PROP_RENDERER_D3D11_DEVICE_POINTER);
                if !device.is_null() {
                    return Hardware::D3d11(device);
                }
            }
            Hardware::None
        } else {
            let gpu =
                renderer_gpu_device(self.renderer).map_or(std::ptr::null_mut(), |device| device.0);
            Hardware::Auto(
                gpu,
                if gpu.is_null() {
                    self.display_vaapi_node()
                } else {
                    None
                },
            )
        }
    }

    /// The render node VAAPI opens on for the OpenGL renderer: the GPU its EGL display runs on,
    /// when that is not the default device (`dmabuf::renderer_vaapi_node`).
    pub(crate) fn display_vaapi_node(&self) -> Option<u32> {
        #[cfg(target_os = "linux")]
        {
            dmabuf::renderer_vaapi_node(self.renderer)
        }
        #[cfg(not(target_os = "linux"))]
        None
    }

    /// Whether VAAPI pictures go to the renderer as DMA-BUFs (`dmabuf`): its OpenGL renderer on
    /// EGL, unless `NIGHTJAR_DMABUF=0`.
    pub(crate) fn dmabuf_import(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            dmabuf::enabled_by_environment(std::env::var_os("NIGHTJAR_DMABUF").as_deref())
                && dmabuf::renderer_imports(self.renderer)
        }
        #[cfg(not(target_os = "linux"))]
        false
    }
}

#[cfg(test)]
mod hdr_calibration_swapchain_tests {
    use super::{UnixCalibrationSwitch, UnixHdrCalibrationSwapchain};

    #[test]
    fn apple_tv_calibration_borrows_metal_and_returns_to_the_sdr_shader_renderer() {
        let mut state = UnixHdrCalibrationSwapchain::default();
        let switch = |state: &mut UnixHdrCalibrationSwapchain, calibrating, display, gpu, hdr| {
            state.decide(calibrating, display, gpu, hdr, true, false).map(|s| (s.gpu, s.hdr))
        };
        assert_eq!(switch(&mut state, true, false, true, false), None, "SDR TV");
        assert_eq!(switch(&mut state, true, true, true, false), Some((false, true)));
        assert_eq!(switch(&mut state, false, true, false, true), Some((true, false)));
        assert_eq!(switch(&mut state, false, true, true, false), None);
    }

    #[test]
    fn macos_metal_calibration_switches_to_hdr_once_and_restores_sdr_on_exit() {
        let mut state = UnixHdrCalibrationSwapchain::default();
        // Entering calibration on HDR display upgrades Metal to linear HDR.
        assert_eq!(
            state.decide(true, true, false, false, true, false),
            Some(UnixCalibrationSwitch {
                gpu: false,
                hdr: true,
                reason: "HDR calibration",
            })
        );
        // Subsequent frames on HDR swapchain do not rebuild.
        assert_eq!(state.decide(true, true, false, true, true, false), None);
        // Exiting calibration restores Metal SDR.
        assert_eq!(
            state.decide(false, true, false, true, true, false),
            Some(UnixCalibrationSwitch {
                gpu: false,
                hdr: false,
                reason: "leaving HDR calibration",
            })
        );
        // Already back in SDR -> no further rebuilds.
        assert_eq!(state.decide(false, true, false, false, true, false), None);
    }

    #[test]
    fn linux_steamos_calibration_promotes_opengl_to_gpu_hdr_and_does_not_loop_on_sdr_panel() {
        let mut state = UnixHdrCalibrationSwapchain::default();
        // Linux launcher on OpenGL entering calibration on Wayland/Gamescope HDR promotes to GPU HDR.
        assert_eq!(
            state.decide(true, true, false, false, true, true),
            Some(UnixCalibrationSwitch {
                gpu: true,
                hdr: true,
                reason: "HDR calibration",
            })
        );
        // Even if Gamescope is on an LCD (SDR-only) so `swapchain_hdr` stays false, do NOT retry!
        assert_eq!(state.decide(true, true, true, false, true, true), None);
        // Exiting restores original OpenGL SDR backend.
        assert_eq!(
            state.decide(false, true, true, false, true, true),
            Some(UnixCalibrationSwitch {
                gpu: false,
                hdr: false,
                reason: "leaving HDR calibration",
            })
        );
        // Forced OpenGL (`can_use_hdr_backend == false`) never triggers a switch.
        assert_eq!(state.decide(true, true, false, false, false, true), None);
        // SDR display (`display_hdr == false`) never triggers a switch.
        let mut sdr_state = UnixHdrCalibrationSwapchain::default();
        assert_eq!(
            sdr_state.decide(true, false, false, false, true, true),
            None
        );
    }

    #[test]
    fn kms_active_skips_opengl_to_gpu_calibration_rebuild() {
        use crate::config::Renderer;

        assert!(!super::linux_calibration_uses_gpu_swapchain(
            Renderer::Auto,
            false,
            true,
            false,
        ));
        assert!(!super::linux_calibration_uses_gpu_swapchain(
            Renderer::OpenGl,
            false,
            true,
            false,
        ));
        // Desktop (non-KMS) Automatic OpenGL launcher still promotes to GPU HDR.
        assert!(super::linux_calibration_uses_gpu_swapchain(
            Renderer::Auto,
            false,
            false,
            false,
        ));
        // Forced GPU renderer already on GPU stays eligible for GPU HDR if not blocked/failed.
        assert!(super::linux_calibration_uses_gpu_swapchain(
            Renderer::Gpu,
            false,
            true,
            true,
        ));
        assert!(!super::linux_calibration_uses_gpu_swapchain(
            Renderer::Gpu,
            true,
            true,
            true,
        ));

        let mut state = UnixHdrCalibrationSwapchain::default();
        let can_use_gpu =
            super::linux_calibration_uses_gpu_swapchain(Renderer::Auto, false, true, false);
        assert_eq!(
            state.decide(true, true, false, false, can_use_gpu, true),
            None,
            "KMS OpenGL launcher must never rebuild OpenGL -> Vulkan gpu for HDR calibration"
        );
    }
}

#[cfg(any(windows, target_os = "linux", test))]
pub(crate) fn release_pending_replace(
    pending_replace: &mut Option<Box<LaunchPlan>>,
    dialog: &mut Dialog,
    lost_devices: Option<&mut Vec<media::DeviceRef>>,
) -> Option<((u64, i32, bool, LaunchKind), String)> {
    let plan = pending_replace.take()?;
    if matches!(dialog, Dialog::ConfirmReplace { .. }) {
        *dialog = Dialog::None;
    }
    if let Some(lost) = lost_devices {
        lost.push(plan.device.clone());
    }
    let kind = LaunchKind::of_plan(plan.join, plan.small_stream_input_only, plan.audio_only);
    Some((
        (plan.host_id, plan.app.id, plan.resume, kind),
        plan.app.name,
    ))
}

/// Whether a stream that comes back wants HDR from the renderer. On video planes the display takes
/// it from them.
#[cfg(target_os = "linux")]
fn recovery_hdr<'a>(gpu: bool, reconnects: impl IntoIterator<Item = &'a LaunchPlan>) -> bool {
    gpu && reconnects
        .into_iter()
        .any(|plan| plan.settings.hdr && !plan.kms_planes)
}

#[cfg(target_os = "linux")]
#[test]
fn linux_rebuild_requests_hdr_for_the_waiting_stream_only() {
    let mut plan = super::tests::launch_plan(config::Settings {
        hdr: true,
        ..Default::default()
    });
    assert!(recovery_hdr(true, Some(&plan)));
    assert!(!recovery_hdr(false, Some(&plan)));
    assert!(!recovery_hdr(true, None));
    plan.kms_planes = true;
    assert!(!recovery_hdr(true, Some(&plan)), "the planes show it");
    let mut sdr = super::tests::launch_plan(Default::default());
    sdr.settings.hdr = false;
    plan.kms_planes = false;
    assert!(recovery_hdr(true, [&sdr, &plan]), "either side of Split Screen");
    assert!(!recovery_hdr(true, Some(&sdr)));
}

#[cfg(test)]
mod device_loss_tests {
    use super::*;

    /// Flushed afterwards, a second loss while the renderers are made would go unnoticed.
    #[test]
    fn only_the_lost_devices_events_are_dropped() {
        // Windows may check the file out with its own line ends.
        let source = include_str!("renderer.rs").replace("\r\n", "\n");
        for (from, make) in [
            ("target_os = \"linux\")]\n    pub(crate) fn recover_renderer(", "self.rebuild_renderer("),
            ("cfg(windows)]\n    pub(crate) fn recover_renderer(", "sdl::remake_renderer("),
        ] {
            let recover = &source[source.find(from).expect("recover_renderer")..];
            let recover = &recover[..recover.find("\n    }\n").unwrap()];
            assert_eq!(recover.matches("SDL_FlushEvents(").count(), 1);
            let flush = recover.find("SDL_FlushEvents(").unwrap();
            assert!(flush < recover.find(make).unwrap());
            assert!(flush < recover.find("work.recover_renderers(").unwrap());
        }
    }

    /// nightjar#534: SDL's renderer reads the window's HDR state as it is made, and a stream that
    /// comes back does not pass `switch_for_stream`.
    #[test]
    fn a_renderer_made_after_a_loss_has_the_screens_hdr() {
        let source = include_str!("renderer.rs").replace("\r\n", "\n");
        let recover = &source[source.find("cfg(windows)]\n    pub(crate) fn recover_renderer(").unwrap()..];
        let follow = recover.find("sdl::refollow_screen_hdr(").unwrap();
        assert!(follow < recover.find("sdl::remake_renderer(").unwrap());
    }

    #[test]
    fn release_pending_replace_drops_plan_dismisses_dialog_and_hands_device_to_flush_list() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?><root status_code="200"><hostname>PC</hostname><uniqueid>uid</uniqueid><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>1</PairStatus><state>SUNSHINE_SERVER_FREE</state></root>"#;
        let settings = config::Settings::default();
        let (pacing, vrr) = stream::present::pacing_for(&settings, false, false);
        let plan = LaunchPlan {
            host_id: 42,
            profile_id: None,
            record: Default::default(),
            host_name: "PC".into(),
            info: nightjar_core::http::ServerInfo::parse(xml, 47989).expect("valid xml"),
            native: None,
            listed: true,
            app: nightjar_core::http::App {
                name: "Elden Ring".into(),
                id: 99,
                hdr_supported: false,
                uuid: String::new(),
                host_index: None,
                art_version: String::new(),
                desktop: false,
                control: nightjar_core::http::AppControl::None,
                monitor_resume: false,
            },
            resume: false,
            launch_monitor: None,
            reconnecting: false,
            pyrowave_fallback_shown: false,
            full_color_lost_shown: false,
            negotiated_packet_size: 0,
            join: false,
            joined: false,
            small_stream_input_only: false,
            above_pad: false,
            audio_only: None,
            settings,
            identity: Arc::new(ClientIdentity::generate().expect("identity")),
            display: Display {
                width: 1920,
                height: 1080,
                refresh_hz: 60.0,
                refresh_reported: true,
            },
            hardware: Hardware::None,
            device: Default::default(),
            dmabuf: false,
            kms_planes: false,
            metal_renderer: false,
            gpu_renderer: false,
            gpu_decoder: None,
            packed_modes: 0,
            without_444: None,
            color_decodable: (0, String::new()),
            base_decodable: stream::color_probe::Base::software(),
            pacing,
            vrr,
            gamepad_mask: 0,
            launch_controllers: Default::default(),
            controllers_from: Default::default(),
            microphone_muted: false,
            bitrate_limit_kbps: 0,
            network: Default::default(),
            pace: None,
            host_link_mbps: 0,
            recovery: None,
            video_shown: false,
            confirm_replace: false,
            pause_and_play: None,
            display_luminance: None,
            hdr_calibration: None,
            color_lut_store: Default::default(),
            lut_assets_dir: std::path::PathBuf::new(),
            display_id: String::new(),
            display_name: String::new(),
            bitrate_before_manual: None,
            start_or_resume: false,
            resume_bitrate_kbps: None,
            resume_quality: None,
            client_commands: Default::default(),
            usb: Default::default(),
        };
        let mut pending = Some(Box::new(plan));
        let mut dialog = Dialog::ConfirmReplace {
            app: "Elden Ring".into(),
            running: "Desktop".into(),
            played_on: None,
            can_pause: false,
        };
        let mut lost = Vec::new();

        let out = release_pending_replace(&mut pending, &mut dialog, Some(&mut lost));
        assert!(
            pending.is_none(),
            "pending_replace must be cleared before remake_renderer"
        );
        assert!(
            matches!(dialog, Dialog::None),
            "ConfirmReplace prompt must be dismissed"
        );
        assert_eq!(
            lost.len(),
            1,
            "lost device handle must be queued for Flush_released"
        );
        assert_eq!(
            out,
            Some(((42, 99, false, LaunchKind::Stream), "Elden Ring".into()))
        );

        // Unrelated dialog stays intact if another dialog was open.
        let mut other = Dialog::Message {
            title: "Other".into(),
            body: "Keep".into(),
        };
        assert!(release_pending_replace(&mut pending, &mut other, Some(&mut lost)).is_none());
        assert!(matches!(other, Dialog::Message { .. }));
    }
}
