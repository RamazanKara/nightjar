//! Windows D3D11 swapchain switching: keeps SDR streams on an 8-bit sRGB (`BGRA8`) swapchain
//! and switches to 16-bit floating-point scRGB (`SDL_COLORSPACE_SRGB_LINEAR`) only for HDR,
//! 10-bit SDR on an HDR-active non-hybrid/HDR-capable display, or AI enhancement on an HDR display.

use super::*;

/// Optional environment override (`1`/`true` forces scRGB, `0`/`false` forces 8-bit sRGB) for
/// 10-bit SDR streams on Windows.
#[cfg(any(windows, test))]
pub(crate) const WINDOWS_SDR10_SCRGB_ENV: &str = "NIGHTJAR_WINDOWS_SDR10_SCRGB";

/// Whether 10-bit SDR (`settings.sdr_10bit`) should use a 16-bit float scRGB swapchain on Windows.
///
/// Presenting an `R16G16B16A16_FLOAT` scRGB swapchain when Windows HDR is off (`!display_hdr`)—
/// especially on no-MUX Optimus laptops where a dGPU renders across PCIe to an Intel iGPU panel
/// lacking desktop Advanced Color / HDR—pushes DWM / the display pipeline into an uncalibrated
/// composition state and washes out the Windows desktop and other SDR apps. Keeping `BGRA8` sRGB
/// with 10-bit-to-8-bit ordered dithering avoids desktop washout while preserving smooth gradients.
#[cfg(any(windows, test))]
pub(crate) fn windows_sdr10_uses_scrgb(
    display_hdr: bool,
    hybrid_without_desktop_hdr: bool,
    env_override: Option<&str>,
) -> bool {
    match env_override.map(str::trim) {
        Some(v) if v == "1" || v.eq_ignore_ascii_case("true") => return true,
        Some(v) if v == "0" || v.eq_ignore_ascii_case("false") => return false,
        _ => {}
    }
    display_hdr && !hybrid_without_desktop_hdr
}

/// Whether the window's display shows HDR now, for 10-bit SDR and AI enhancement: scRGB helps
/// them only with SDL's HDR report for the window (`window_hdr`),
/// which gives the renderer the display's SDR white and headroom, and that report stays behind when
/// the window moves to another display, so the monitor is asked too (`sdl::window_monitor_hdr`).
#[cfg(any(windows, test))]
pub(crate) fn windows_display_hdr(window_hdr: bool, monitor_hdr: impl FnOnce() -> bool) -> bool {
    window_hdr && monitor_hdr()
}

/// Whether a Windows D3D11 stream needs a 16-bit floating-point scRGB swapchain
/// (`SDL_COLORSPACE_SRGB_LINEAR`) rather than an 8-bit sRGB (`BGRA8`) swapchain. HDR streams do when
/// the window can show HDR (`window_hdr`): without it the stream is refused whatever the swapchain
/// (`handheld::hdr_stream`). 10-bit SDR streams do
/// only when [`windows_sdr10_uses_scrgb`] allows it, and AI enhancement does when the window's
/// display is in HDR (`display_hdr`). Plain 8-bit SDR, dithered 10-bit SDR on SDR or hybrid Optimus
/// displays, shader upscaling, 4:4:4 and PyroWave SDR render on the lightweight 8-bit swapchain.
#[cfg(test)]
pub(crate) fn windows_needs_linear(settings: &config::Settings, display_hdr: bool) -> bool {
    let sdr10_scrgb = windows_sdr10_uses_scrgb(display_hdr, false, None);
    windows_needs_linear_with(settings, display_hdr, display_hdr, sdr10_scrgb)
}

#[cfg(any(windows, test))]
pub(crate) fn windows_needs_linear_with(
    settings: &config::Settings,
    window_hdr: bool,
    display_hdr: bool,
    sdr10_scrgb: bool,
) -> bool {
    if settings.hdr {
        return window_hdr;
    }
    (settings.sdr_10bit && sdr10_scrgb)
        || (settings.upscaling == config::Upscaling::Ai && display_hdr)
}

/// HDR on Auto, and a screen Nightjar could switch.
#[cfg(windows)]
const AUTO_LEAVES_THE_SCREEN: &str = strings::en(
    "HDR is off for this display in Windows. Turn it on there, or turn HDR off and on again in Nightjar’s video settings, and Nightjar switches the display for each stream.",
);

/// What the player reads about a screen Nightjar could not bring to HDR.
#[cfg(windows)]
pub(crate) fn screen_hdr_advice(
    refusal: &nightjar_desktop_media::hdr_switch::Refusal,
) -> &'static str {
    use nightjar_desktop_media::hdr_switch::Refusal;
    match refusal {
        Refusal::NoHdr => tr("Windows reports no HDR support for this display."),
        Refusal::Policy => tr("A system policy keeps HDR off on this display."),
        Refusal::RemoteDesktop => tr("HDR isn’t available over Remote Desktop."),
        Refusal::Battery => tr(
            "On battery, Windows keeps HDR off for this display. Plug the PC in, or allow HDR on battery in the Windows display settings.",
        ),
        Refusal::NotChanged(_) => tr(
            "Windows didn’t turn HDR on for this display. Turn on Use HDR in the Windows display settings, then start the stream again.",
        ),
    }
}

/// Whether a start with these settings may switch the screen's HDR on. Auto takes the screen as it
/// is: a flicker at both ends of every stream is for players who asked for HDR.
#[cfg(any(windows, test))]
pub(crate) fn may_switch_screen_hdr(settings: &config::Settings, hdr_auto: bool) -> bool {
    settings.hdr && settings.hdr_screen_switch && !hdr_auto
}

/// Whether a start plays in the HDR the window shows. Not after a refusal: the screen is on its way
/// back to SDR then, and the window can still have the brightness of the screen it opened on.
#[cfg(any(windows, test))]
pub(crate) fn start_takes_hdr(refused: bool, window_hdr: bool) -> bool {
    !refused && window_hdr
}

#[cfg(windows)]
impl App {
    /// Brings the window's screen to HDR for a stream with `settings`, or back for one that takes
    /// the screen as the player has it. True: not there yet, the start comes back with the next
    /// frame, and the launcher keeps drawing.
    pub(crate) fn screen_hdr_waits(&mut self, settings: &config::Settings, hdr_auto: bool) -> bool {
        use nightjar_desktop_media::hdr_switch::Start;
        // Split screen: the screen stays as the stream on this window already found it.
        if self.stream_holds_renderer() {
            return false;
        }
        if !may_switch_screen_hdr(settings, hdr_auto) {
            return self.hdr_switch.start_without(Instant::now());
        }
        let window = self.window;
        let start = self.hdr_switch.start(
            || sdl::window_screen(window),
            || sdl::window_screen_seen(window),
            Instant::now(),
        );
        match start {
            Start::Go | Start::Refused(_) => false,
            Start::Wait { reread } => {
                if reread {
                    sdl::reread_displays(self.window);
                }
                true
            }
        }
    }

    /// Puts the screen's HDR back once no stream runs, starts or comes back. True: there is
    /// something new to draw.
    #[must_use]
    pub(crate) fn hdr_switch_step(&mut self) -> bool {
        let idle =
            !self.stream_holds_renderer() && !self.stream_comes() && self.pending_end.is_none();
        let may_retry = matches!(self.launcher.dialog, Dialog::ConnectFailed { .. });
        self.hdr_switch.step(idle, may_retry, Instant::now());
        let late = self.hdr_switch.take_late_notice();
        if late {
            self.launcher
                .toast(tr("This display’s HDR is off again, as before the stream."));
        }
        late
    }

    pub(crate) fn screen_hdr_coming(&self) -> bool {
        self.hdr_switch.turning_on()
    }

    /// What the player can do about a start that needs this screen's HDR, where the switch or
    /// Windows says it. `hdr_auto`: Nightjar was not to switch it.
    pub(crate) fn screen_hdr_trouble(
        &self,
        case: handheld::HdrRefusal,
        hdr_auto: bool,
    ) -> Option<&'static str> {
        use nightjar_desktop_media::hdr_switch::Refusal;
        if let Some(refusal) = self.hdr_switch.refusal() {
            return Some(screen_hdr_advice(refusal));
        }
        let (_, state) = sdl::window_screen(self.window)?;
        if case == handheld::HdrRefusal::TurnHdrOn && !state.supported {
            return Some(screen_hdr_advice(&Refusal::NoHdr));
        }
        let could = self.launcher.hdr_switchable && self.launcher.settings.hdr_screen_switch;
        // An "On" from before 8.0.2 reads as Auto too: the way out is the same for both.
        (hdr_auto && could && !state.on).then(|| tr(AUTO_LEAVES_THE_SCREEN))
    }

    /// For the log line of a stream without its HDR: what Windows says of the screen, and what the
    /// switch did about it.
    pub(crate) fn screen_hdr_facts(&self) -> String {
        let screen = sdl::window_screen_hdr(self.window);
        let switch = match self.hdr_switch.refusal() {
            Some(refusal) => refusal.says(),
            None if !self.launcher.settings.hdr_screen_switch => {
                "the setting that switches it on is off".to_owned()
            }
            None => "Nightjar did not switch it".to_owned(),
        };
        format!("; {screen}; {switch}")
    }

    /// Before a stream's checks on Windows: switches the Direct3D 11 swapchain between 8-bit sRGB
    /// (`BGRA8`) and 16-bit float scRGB (`SDL_COLORSPACE_SRGB_LINEAR`) only when the stream format
    /// requires it (`windows_needs_linear_with`), so SDR and 10-bit SDR streams on SDR/Optimus
    /// displays avoid DWM scRGB composition overhead and desktop washout.
    pub(crate) fn switch_for_stream(&mut self, settings: &config::Settings) {
        if !settings.hdr && !self.stream_holds_renderer() {
            sdl::unfollow_screen_hdr(self.window);
        }
        let window_hdr = self.start_shows_hdr(settings.hdr);
        if settings.hdr && window_hdr {
            sdl::follow_screen_hdr(self.window);
            self.log_screen_light();
        }
        let display_hdr = !settings.hdr && window_hdr;
        let (caps, sdr10_scrgb) = if settings.sdr_10bit && !settings.hdr {
            let device =
                sdl::renderer_pointer(self.renderer, SDL_PROP_RENDERER_D3D11_DEVICE_POINTER);
            let swapchain =
                sdl::renderer_pointer(self.renderer, SDL_PROP_RENDERER_D3D11_SWAPCHAIN_POINTER);
            let caps = gpu_adapters::swapchain_output_caps(device, swapchain);
            let hybrid_without_desktop_hdr = caps
                .as_ref()
                .is_some_and(|c| c.hybrid_optimus && !display_hdr);
            let env_override = std::env::var(WINDOWS_SDR10_SCRGB_ENV).ok();
            let sdr10_scrgb = windows_sdr10_uses_scrgb(
                display_hdr,
                hybrid_without_desktop_hdr,
                env_override.as_deref(),
            );
            (caps, sdr10_scrgb)
        } else {
            (None, false)
        };
        let linear = windows_needs_linear_with(settings, window_hdr, display_hdr, sdr10_scrgb);
        if settings.sdr_10bit && !settings.hdr && !linear {
            match &caps {
                Some(c) if c.hybrid_optimus => eprintln!(
                    "nightjar: 10-bit SDR keeps 8-bit sRGB swapchain with ordered dithering \
                     (hybrid Optimus: {} -> {}, display_hdr={}, dxgi_colorspace={}, {} bpc)",
                    c.renderer_adapter,
                    c.output_adapter,
                    display_hdr,
                    c.color_space,
                    c.bits_per_color,
                ),
                Some(c) => eprintln!(
                    "nightjar: 10-bit SDR keeps 8-bit sRGB swapchain with ordered dithering \
                     (display_hdr={}, adapter={}, dxgi_colorspace={}, {} bpc)",
                    display_hdr, c.output_adapter, c.color_space, c.bits_per_color,
                ),
                None => eprintln!(
                    "nightjar: 10-bit SDR keeps 8-bit sRGB swapchain with ordered dithering \
                     (display_hdr={display_hdr})"
                ),
            }
        }
        self.switch_swapchain_linear(linear, "stream");
    }

    /// [`windows_display_hdr`] of this window, at this moment.
    pub(crate) fn window_shows_hdr(&self) -> bool {
        windows_display_hdr(sdl::compositor_window_hdr(self.window), || {
            sdl::window_monitor_hdr(self.window)
        })
    }

    /// Whether the stream that starts finds HDR here. An `hdr` stream needs only Windows to show it:
    /// what SDL does not see of it, `sdl::follow_screen_hdr` adds.
    pub(crate) fn start_shows_hdr(&self, hdr: bool) -> bool {
        let shows = if hdr {
            sdl::window_monitor_hdr(self.window)
        } else {
            self.window_shows_hdr()
        };
        start_takes_hdr(self.hdr_switch.refusal().is_some(), shows)
    }

    /// The values an HDR stream is drawn by, said again only when they are others: a start comes
    /// by here more than once.
    fn log_screen_light(&self) {
        static LAST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
        let light = sdl::window_screen_light(self.window);
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if *last != light {
            eprintln!("nightjar: HDR stream on this screen: {light}");
            *last = light;
        }
    }

    /// Switches the Windows D3D11 swapchain into 16-bit float scRGB while the interactive HDR
    /// calibration page is open on an HDR-enabled display, and back to 8-bit sRGB once left.
    /// Returns `true` when the renderer was recreated for the new colorspace.
    pub(crate) fn sync_hdr_calibration_swapchain(&mut self) -> bool {
        let wants_linear =
            self.launcher.screen == Screen::HdrCalibration && self.calibration_display_hdr;
        if wants_linear && !sdl::renderer_linear(self.renderer) {
            sdl::follow_screen_hdr(self.window);
        }
        self.switch_swapchain_linear(wants_linear, "HDR calibration")
    }

    fn switch_swapchain_linear(&mut self, linear: bool, reason: &str) -> bool {
        if self.stream_holds_renderer()
            || self.attempts.is_busy()
            || self.probe.is_some()
            || !self.ending_probes.is_empty()
            || self.pending_replace.is_some()
            || self.recovery.is_lost()
        {
            return false;
        }
        if !linear {
            sdl::unfollow_screen_hdr(self.window);
        }
        if sdl::renderer_linear(self.renderer) == linear {
            return false;
        }
        if !self.join_teardowns(stream::LEAVE_WAIT)
            || !stream::decoder_cache::clear(Instant::now() + stream::LEAVE_WAIT)
        {
            if linear {
                self.gpu_failure = Some(teardown_switch_text().to_owned());
            } else {
                eprintln!(
                    "nightjar: keeping current swapchain for {reason}: a previous stream is still releasing the device"
                );
            }
            return false;
        }
        stream::pyrowave_mode::settings_probe_reset();
        self.latency_bench.finish();
        self.launcher.latency_bench = self.latency_bench.state();
        self.hdr_cal_painter.release();
        self.gui.release_renderer();
        let old = self.renderer;
        let kind = sdl::renderer_name(old);
        let held = media::DeviceRef::of_device(sdl::renderer_pointer(
            old,
            SDL_PROP_RENDERER_D3D11_DEVICE_POINTER,
        ));
        // SAFETY: the renderer run() made, its gui textures freed, with no stream or launch using it.
        let _ = unsafe { crate::sdl::destroy_renderer(old) };
        let mut devices: Vec<_> = self.launch_devices().cloned().collect();
        devices.push(held);
        Self::flush_released(devices, Self::FLUSH_WAIT);
        let mut made = sdl::remake_renderer(self.window, linear, &kind, Duration::from_secs(2));
        if made.is_null() {
            made = sdl::create_renderer_with(self.window, false, false);
        }
        if made.is_null() {
            no_renderer(&format!(
                "the {kind:?} renderer could not switch colorspace ({})",
                sdl::error()
            ));
        }
        // SAFETY: the renderer just made; flush stale render-device events from the old one now.
        unsafe {
            SDL_SetRenderVSync(made, 1);
            SDL_FlushEvents(
                SDL_EVENT_RENDER_TARGETS_RESET.0,
                SDL_EVENT_RENDER_DEVICE_LOST.0,
            );
        }
        self.renderer = made;
        self.gui.renderer_changed();
        reset_launcher_textures(&mut self.hosts, &mut self.launcher, &self.gui.ctx);
        self.launcher.gpu_device = renderer_gpu_device(made).map(|d| d.0 as usize);
        self.launcher.tearing_supported = media::swapchain_allows_tearing(sdl::renderer_pointer(
            made,
            SDL_PROP_RENDERER_D3D11_SWAPCHAIN_POINTER,
        ));
        self.forget_decoder_checks();
        self.window_changed = true;
        self.gui.ctx.request_repaint();
        self.refresh_hdr_display();
        eprintln!(
            "nightjar: renderer switched to {} swapchain for {reason}",
            if sdl::renderer_linear(made) {
                "scRGB (HDR/10-bit/AI HDR)"
            } else {
                "sRGB (8-bit)"
            }
        );
        true
    }
}

#[cfg(not(windows))]
impl App {
    pub(crate) fn screen_hdr_coming(&self) -> bool {
        false
    }

    pub(crate) fn screen_hdr_facts(&self) -> String {
        String::new()
    }
}
