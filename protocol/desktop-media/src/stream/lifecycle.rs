//! Stream session startup (`Streaming::new`) and teardown (`Streaming::finish`).

use super::*;

/// A reconnect keeps the new ceiling and requests the previous step once video arrives.
fn initial_quality(
    reconfigure: bool,
    settings: &Settings,
    ceiling: Reconfigure,
    resume: Option<Reconfigure>,
) -> Result<Option<quality::Quality>, nightjar_policy::quality::QualityError> {
    if !reconfigure || settings.adaptive_quality == QualityMode::Off {
        return Ok(None);
    }
    let mut policy = quality::Quality::new(
        settings.adaptive_quality,
        ceiling,
        settings.quality_min_short_edge,
        settings.quality_min_fps,
        0,
    )?;
    if let Some(step) = resume {
        policy.resume_at(step);
    }
    Ok(Some(policy))
}

impl Streaming {
    /// `locked`: the computer is locked as the stream begins (a reconnect during it), so it is
    /// silent and its microphone stays closed until the unlock.
    pub fn new(
        mut connecting: Connecting,
        mut session: Session,
        facts: Facts,
        display: Display,
        locked: bool,
    ) -> Self {
        let min_interval = display.refresh_interval_us().unwrap_or(0);
        crate::sdl::alt_f4_to_host(facts.keeps_alt_f4());
        crate::sdl::keep_screen_awake(true);
        let slower_games =
            render::slower_games(connecting.pacing, connecting.settings.frame_pacing);
        if facts.host_timing {
            let _ = session.send(ClientMessage::HostTimingRequest(HostTimingRequest {
                enabled: true,
                slower_games,
            }));
        }
        if facts.link_notice {
            let _ = session.send(ClientMessage::LinkNoticeRequest(LinkNoticeRequest {
                enabled: true,
            }));
        }
        if facts.pipeline_rates {
            // Every second, as the overlay refreshes.
            let _ = session.send(ClientMessage::PipelineRatesRequest(PipelineRatesRequest {
                enabled: true,
                interval_ms: 1000,
            }));
        }
        if facts.display_caps
            && connecting.settings.hdr
            && facts.role != AppRole::InputOnly
            && let Some(calibrated) = connecting.plan.hdr_calibration
        {
            let _ = session.send(ClientMessage::DisplayCaps(calibrated.to_display_caps()));
        }
        let quick_suspend = quick_suspend::QuickSuspend::new(facts.quick_suspend);
        // Without the request the PC sends no notices, so the keyboard stays as the user leaves it.
        if facts.text_input
            && connecting.settings.keyboard_follows_text_fields
            && let Err(error) = session.send(ClientMessage::TextInputRequest(text_field::request(
                cfg!(any(target_os = "ios", target_os = "tvos")),
                cfg!(target_os = "tvos"),
                &connecting.plan.info.capabilities,
            )))
        {
            eprintln!("nightjar: text field: could not ask for notices: {error}");
        }
        let settings = connecting.settings.clone();
        let mic_refused = connecting.plan.mic_only() && !session.microphone_available();
        let facts_host = facts.host_name.clone();
        let mut muted_before_lock = None;
        let microphone_muted = input::lock_mutes(
            &mut muted_before_lock,
            locked,
            connecting.plan.microphone_muted,
        );
        if locked {
            connecting
                .shared
                .background_muted
                .store(true, Ordering::Relaxed);
        }
        let microphone = if !connecting.plan.speakers_only()
            && settings.microphone
            && !microphone_muted
            && facts.role != AppRole::RemoteMonitor
            && !(cfg!(any(target_os = "ios", target_os = "tvos"))
                && crate::ios_bridge::audio_is_interrupted())
        {
            if session.microphone_available() {
                match microphone::Microphone::open(
                    connecting.shared.clone(),
                    microphone::echo_for(connecting.plan.mic_only(), settings.mic_echo_cancel),
                    settings.mic_gain,
                    mic_dsp::Choice::of(&settings),
                    &settings.mic_input_device,
                    settings.mic_input_channel,
                ) {
                    Ok(microphone) => Some(microphone),
                    Err(error) => {
                        connecting.shared.notify(Notice::MicrophoneFailed(error));
                        None
                    }
                }
            } else if !settings.controller_audio && !mic_refused {
                connecting.shared.notify(Notice::MicrophoneFailed(
                    "The PC did not offer an encrypted microphone stream.".into(),
                ));
                None
            } else {
                None
            }
        } else {
            None
        };
        let bitrate_kbps = facts.bitrate_kbps.max(1) as u32;
        let mode = Reconfigure {
            width: facts.width as u16,
            height: facts.height as u16,
            fps_millihz: facts.fps as u32 * 1000,
        };
        let (quality_policy, quality_failed) = match initial_quality(
            facts.reconfigure,
            &settings,
            mode,
            connecting.plan.resume_quality,
        ) {
            Ok(policy) => (policy, false),
            Err(error) => {
                eprintln!(
                    "nightjar: automatic quality off for {}x{}@{}: {error}",
                    facts.width, facts.height, facts.fps
                );
                (None, true)
            }
        };
        let rate_change = facts.rate_change.then(|| {
            let mut rates = rate_change::RateChange::for_session(
                bitrate_kbps,
                facts.fps.max(1) as u32 * 1000,
                settings.lower_bitrate,
                connecting.plan.bitrate_limit_kbps,
                connecting.plan.bitrate_before_manual.is_some(),
                connecting.plan.resume_bitrate_kbps,
            );
            if facts.format & VIDEO_FORMAT_MASK_PYROWAVE != 0 {
                rates.set_hint_floor_kbps(nightjar_policy::pyrowave::minimum_kbps(
                    facts.width.max(1) as u32,
                    facts.height.max(1) as u32,
                    facts.fps.max(1) as u32,
                ));
            }
            rates
        });
        if settings.lower_bitrate.keeps() && rate_change.is_none() {
            eprintln!(
                "nightjar: Never: keep my bitrate is chosen, but this PC takes no bitrate changes from the device; the stream runs as The PC decides"
            );
        }
        let backlog = connecting.shared.pacer_backlog.clone();
        // The stream controls read the attachments each time they are drawn. If the host USB
        // capabilities ask is still in flight, defer setup until `Streaming::pump` receives it.
        let (usb, usb_refused) = if connecting
            .shared
            .usb_pending
            .load(std::sync::atomic::Ordering::Acquire)
        {
            (None, None)
        } else {
            Self::init_usb(facts.usb, &settings, &connecting.shared, &mut session)
        };
        let hdr_stream = present::hdr_negotiated(settings.hdr, facts.format);
        let vrr_fallback = present::without_vrr(&settings);
        let stream_fps = u32::try_from(facts.fps).unwrap_or(0);
        if settings.frame_pacing != config::FramePacing::Latency {
            eprintln!(
                "nightjar: frame pacing {:?} without VRR at {stream_fps} fps",
                settings.frame_pacing
            );
        }
        let vrr_check = checks_display_for_vrr(
            connecting.plan.vrr,
            connecting.pacing,
            vrr_fallback,
            env_flag("NIGHTJAR_VRR_CHECK"),
        );
        #[cfg(target_os = "linux")]
        let keeps_mailbox = !present::prefers_immediate(
            true,
            crate::sdl::video_driver() == "wayland",
            crate::handheld::gamescope(),
        ) && !super::wl_scanout::vrr_tearing(
            settings.vrr_tear_free,
            super::wl_scanout::env_on(super::wl_scanout::VRR_TEARING_ENV),
        );
        #[cfg(not(target_os = "linux"))]
        let keeps_mailbox = false;
        let present_check = checks_display_for_present_mode(
            connecting.plan.vrr,
            connecting.pacing,
            vrr_check,
            keeps_mailbox,
            env_flag("NIGHTJAR_VRR_CHECK"),
        );
        let sync_env = std::env::var("NIGHTJAR_VRR_SYNC").ok();
        let vrr_sync = if connecting.plan.vrr {
            present::VrrSync::choose(sync_env.as_deref(), settings.vrr_tear_free, cfg!(windows))
        } else {
            present::VrrSync::Off
        };
        if sync_env.is_some() && connecting.plan.vrr {
            eprintln!(
                "nightjar: VRR sync {} (NIGHTJAR_VRR_SYNC)",
                vrr_sync.label()
            );
        }
        // Whether the stream repeats pictures for a VRR panel itself (`lfc::Repeats`), from the
        // scan line, which is read on Windows. A Mac's display tells its range (`sync_keeper`).
        let repeats = lfc::Repeats::choose(std::env::var("NIGHTJAR_VRR_LFC").ok().as_deref());
        let vrr_lfc =
            cfg!(windows) && connecting.plan.vrr && repeats.runs(connecting.pacing, vrr_sync);
        if matches!(vrr_sync, present::VrrSync::Scan | present::VrrSync::Blank) && !vrr_check {
            eprintln!(
                "nightjar: VRR sync {} reads the scan line; the display check's verdict changes no pacing on this stream",
                vrr_sync.label()
            );
        }
        let sync_set = sync_env
            .as_deref()
            .is_some_and(|sync| !sync.trim().is_empty());
        let vrr_pacing =
            present::VrrPacing::new(vrr_check, vrr_fallback, vrr_sync, connecting.pacing)
                .with_present_check(present_check)
                .with_lfc(vrr_lfc)
                .with_sync_forced(sync_set);
        let mut doctor = doctor::Doctor::default();
        doctor.receive_buffer = session.video_receive_buffer();
        #[cfg(windows)]
        let wlan = facts
            .wlan_streaming
            .then(|| wlan::StreamingMode::begin(session.remote_address()))
            .flatten();
        #[cfg(windows)]
        {
            doctor.wlan_status = wlan
                .as_ref()
                .map_or(wlan::Status::Inactive, wlan::StreamingMode::status);
        }
        // iOS and Linux/Windows Direct-mouse fallback handle fingers in the touch engine even
        // when the PC lacks native touch, so synthetic touch-mouse events stay out of the direct
        // filter; pens still pass through SDL_PEN_MOUSEID on desktop when the PC lacks native pen.
        let direct_motion = direct_motion::DirectMotion::new(
            session.input_handle(),
            super::input::suppress_touch_mouse(facts.touch),
            super::input::suppress_pen_mouse(facts.touch),
            cfg!(target_os = "macos") && settings.raw_mouse,
            crate::sdl::ScrollAxisLock::for_host(
                connecting
                    .plan
                    .info
                    .capabilities
                    .evidence()
                    .map_or(-1, |e| e.scroll_points_per_notch),
            ),
        );
        let warp_presenter = facts.frame_warp.clone().map(|warp| {
            if facts.fps > 0 {
                warp.set_fps(facts.fps as f32);
            }
            let mut presenter = frame_warp::Presenter::new(warp);
            presenter.set_refresh_hz(display.refresh_hz);
            presenter
        });
        phase::reset_display_timing();
        let mouse_auto =
            Self::automatic_mouse_for(&settings, &facts, &connecting.plan, connecting.host_id);
        let system_keys_toggled = system_keys::take_carried(
            connecting.host_id,
            connecting.plan.app.id,
            connecting.plan.recovery.is_some(),
        );
        // A reconnect of a stream locked to the desktop pointer starts in it.
        let absolute = settings.mouse_mode == MouseMode::Absolute
            || mouse_auto.as_ref().is_some_and(|auto| {
                auto.policy.locked() == Some(nightjar_policy::cursor_mode::Mode::Absolute)
            });
        let reconnect_recovery = connecting.plan.recovery.is_some();
        let remote_keys =
            remote_keys::RemoteKeys::start(cfg!(target_os = "tvos"), settings.siri_remote_use);
        let remote_pointer = remote_pointer::RemotePointer::start(
            cfg!(target_os = "tvos"),
            settings.siri_remote_use == nightjar_policy::siri_remote::Use::Mouse,
            connecting.host_id,
            connecting.plan.app.id,
            reconnect_recovery,
        );
        let dvr = facts.stream_dvr.then(dvr::Dvr::default);
        let spatial_sound = spatial_sound::Live::new(
            &facts.spatial_sound,
            connecting
                .shared
                .audio_devices_changed
                .load(Ordering::Acquire),
            Instant::now(),
        )
        .watched(&facts.spatial_sound, {
            let shared = connecting.shared.clone();
            move || {
                shared.audio_devices_changed.fetch_add(1, Ordering::AcqRel);
            }
        });
        let party_audio =
            party_audio::PartyAudio::new(facts.party_audio, facts.party_audio_control);
        // A launch asks for the curtain on a stream with a picture from a PC that follows a game's start.
        let curtain = launch_curtain::StreamCurtain::start(
            facts.role == AppRole::Stream
                && connecting
                    .plan
                    .info
                    .capabilities
                    .has(Feature::LaunchCurtain),
            facts.launch_curtain,
            connecting.plan.native.as_ref().is_some_and(|native| {
                native
                    .capabilities
                    .features
                    .iter()
                    .any(|f| f == nightjar_core::http::native_api::feature::LAUNCH_CURTAIN)
            }),
            Instant::now(),
        );
        let color_lut = lut::StreamLut::new(
            connecting.plan.color_lut_store.clone(),
            connecting.plan.lut_assets_dir.clone(),
            connecting.plan.display_id.clone(),
            connecting.plan.display_name.clone(),
        );
        let guests_changed = facts.guests_changed;
        // Negotiation alone says nothing about which game runs. The first report, even
        // "no game", supersedes the launch's ID.
        let running_game = nightjar_policy::steam_layout::library_game(&connecting.plan.app.uuid);
        if settings.steam_game_layout {
            eprintln!(
                "nightjar: Steam layout: PC offers 0x555D={}, library app ID={running_game:?}",
                facts.running_game
            );
        }
        let mut streaming = Self {
            remote_pointer,
            remote_keys,
            audio_session: connecting.audio_session.take(),
            usb,
            usb_refused,
            direct_motion,
            #[cfg(windows)]
            wlan,
            session,
            mobile: {
                let mut m = super::mobile_runtime::MobileRuntime::new();
                if cfg!(target_os = "ios")
                    && let Some(panel) = settings.shortcut_panel.as_deref()
                    && panel.needs_runtime()
                {
                    m.shortcuts = Some(Box::new(super::shortcut_panel::Shortcuts::new(
                        panel.clone(),
                        settings.touch_mode,
                    )));
                    crate::ios_bridge::track_shortcut_contacts(panel.enabled());
                }
                m.pcm_ring = Arc::clone(&connecting.shared.audio_haptics_ring);
                connecting
                    .shared
                    .audio_haptics_enabled
                    .store(settings.audio_haptics, std::sync::atomic::Ordering::Relaxed);
                m
            },
            monitor: render::MonitorOutput::default(),
            shared: connecting.shared,
            facts,
            pacer: Pacer::with_backlog(connecting.pacing, min_interval, backlog)
                .with_frame_pacing(settings.frame_pacing, stream_fps)
                .with_kms(crate::kms::active()),
            texture: VideoTexture::new(connecting.settings.upscaling == config::Upscaling::Bilinear, hdr_stream),
            upscaler: None,
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            metalfx: None,
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            metalfx_blocked: None,
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            macos_display_link: None,
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            macos_display_link_probed: false,
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            one_waiting: macos_metal_present::OneWaiting::from_env(),
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            one_waiting_logged_us: 0,
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            one_waiting_said: Default::default(),
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            follows: Default::default(),
            #[cfg(target_os = "macos")]
            awake: macos_metal_present::Awake::new(connecting.settings.mac_vrr_awake_core),
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            _macos_activity: macos_activity::LatencyActivity::begin(),
            #[cfg(windows)]
            enhancer: None,
            #[cfg(windows)]
            ai_enhance_reason: None,
            upscale_failed: false,
            #[cfg(target_os = "linux")]
            kms_last_flip_us: None,
            #[cfg(target_os = "linux")]
            phase_source_logged: None,
            #[cfg(target_os = "linux")]
            phase_missing_logged: false,
            #[cfg(target_os = "linux")]
            phase_first_miss_us: None,
            phase: phase::Phase::default(),
            phase_reported: false,
            slower_games,
            race_probe: None,
            // The sync interval as `App::begin_stream` set it.
            vrr: vrr_pacing,
            skip_over_waiting: env_flag("NIGHTJAR_PRESENT_SKIP").unwrap_or(true),
            present_deadline_us: std::env::var("NIGHTJAR_PRESENT_DEADLINE_US").ok().and_then(|us| us.parse().ok()),
            held_margin_us: std::env::var("NIGHTJAR_HELD_MARGIN_US").ok().and_then(|us| us.parse().ok()).inspect(|us| {
                eprintln!("nightjar: NIGHTJAR_HELD_MARGIN_US: fractional V-Sync's held pictures must make their turn {us} us before the refresh");
            }),
            held_guard_us: phase::held_guard_from_env(),
            held_report_refresh: std::env::var_os("NIGHTJAR_HELD_REPORT").is_some_and(|v| v == "0"),
            held_anchor: phase::HeldAnchor::default(),
            held_wait_us: None,
            held_draw: present::DrawTime::default(),
            held_clock: phase::HeldClock::default(),
            held_untimed_logged: false,
            held_logged: 1,
            held_stats: phase::StatsWatch::default(),
            no_wait_present: false,
            #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
            reading_wait: Default::default(),
            skipped: present::SkippedPicture::new(std::env::var("NIGHTJAR_PRESENT_HOLD_US").ok().and_then(|us| us.parse().ok()).map_or(present::REFUSED_HOLD, Duration::from_micros))
                .with_frame_pacing(settings.frame_pacing),
            #[cfg(target_os = "windows")]
            queued_flip: Default::default(),
            skipped_picture: None,
            uploaded_epoch: 0,
            miss_watch: present::MissWatch::default(),
            #[cfg(windows)]
            screen_times: Default::default(),
            #[cfg(target_os = "linux")]
            gamescope_fifo: present::FifoWatch::default(),
            #[cfg(target_os = "linux")]
            newest_presents: false,
            phase_steady_windows: std::env::var("NIGHTJAR_PHASE_STEADY_WINDOWS").ok().and_then(|windows| windows.parse().ok()).unwrap_or(phase::STEADY_WINDOWS),
            scan_waits: (0, 0),
            scan_tally: scan_sync::Tally::default(),
            scan_query: scan_sync::DrawQuery::new(),
            #[cfg(any(windows, target_os = "linux"))]
            last_output_size: (0, 0),
            scan_settles: env_flag("NIGHTJAR_VRR_SETTLE") != Some(false),
            keeper: None,
            keeper_on: false,
            repeats,
            flip_guard: present::FlipGuard::default(),
            overlay_visible: settings.overlay,
            virtual_keyboard_visible: false,
            radial_wheel_visible: false,
            agent_banner_visible: false,
            agent_approval_holds_cursor: false,
            agent_banner_pointer_active: false,
            overlay_capture: OverlayCaptureState::default(),
            cursor_kept_out: false,
            #[cfg(target_os = "linux")]
            kms: None,
            overlay_mode: settings.overlay_mode,
            overlay_corner: settings.overlay_position,
            overlay_opacity: settings.overlay_panel_opacity,
            overlay_opacity_kept: settings.overlay_panel_opacity,
            overlay_size: settings.overlay_size,
            overlay_size_kept: settings.overlay_size,
            compact_metrics: settings.compact_overlay_metrics,
            compact_metrics_kept: settings.compact_overlay_metrics,
            overlay_kept: (settings.overlay, settings.overlay_mode, settings.overlay_position),
            menu_kept: MenuSettings::of(&settings),
            overlay: Overlay::default(),
            last_measures: overlay::Measures::default(),
            software_decoding: Default::default(),
            hardware_poll: HardwarePoll::default(),
            hardware: None,
            power_watch: power_watch::PowerWatch::start(),
            power: Default::default(),
            heat_watch: Default::default(),
            link_notice: None,
            link_lowered_told: false,
            client_took_bitrate: false,
            launch_notice: None,
            keep_change: None,
            start_bitrate_change: None,
            pipeline_rates: None,
            // A PC that set up no microphone gives Microphone only nothing to do.
            exit: mic_refused.then(|| Exit::Ended(Some(trf(MSG_MIC_NOT_ACCEPTED, &[&facts_host])))),
            render_device_lost: false,
            toast: None,
            toast_is_drop: false,
            network_lost: false,
            network_moved: false,
            retry_now: false,
            host_id: connecting.host_id,
            absolute,
            mouse_auto,
            confined_rect: None,
            settings,
            microphone,
            cursor: cursor::Cursor::for_system(),
            cursor_warning: false,
            text_field: text_field::TextField::default(),
            ime_guard: ime_guard::StreamImeGuard::default(),
            keyboard_layout: text_field::KeyboardLayoutState::default(),
            clipboard_busy: false,
            clipboard_sync: None,
            clipboard_async_tx: None,
            command: Default::default(),
            audio_status: ([0; 16], Instant::now() - Duration::from_secs(1)),
            controller_mouse_active: false,
            controller_mouse_next_tick: None,
            session_locked: locked,
            muted_before_lock,
            guide_menu: false,
            guide_waiting: false,
            lateness: late_input::Lateness::default(),
            host_audio: Default::default(),
            spatial_sound,
            access_ended: false,
            guests: guests::Guests::new(guests_changed),
            running_game: running_game.map(Some),
            quick_suspend,
            curtain,
            pending_command: None,
            bitrate_busy: false,
            bitrate_again: None,
            packed_hint_shown: false,
            bitrate_kbps,
            adaptive_bitrate: false,
            bitrate_policy: None,
            host_abr: None,
            host_abr_start: None,
            host_abr_stop: None,
            doctor,
            doctor_v2: doctor_v2::DoctorV2::default(),
            tips: tips::Tips::default(),
            rate_change,
            dvr,
            party_audio,
            quality_policy,
            quality_ceiling: mode,
            decode_window_us: session::now_us(),
            decode_generation: 0,
            requested_mode: mode,
            pending_mode: None,
            late_mode: None,
            fps_evidence: 0,
            mode_before: None,
            stream_sizes: render::StreamSizes::new((i32::from(mode.width), i32::from(mode.height))),
            display_change: None,
            controls_room: adaptation::ControlsRoom::new(connecting.plan.above_pad),
            panel_size: (connecting.plan.display.width, connecting.plan.display.height),
            last_arrival: None,
            taken_frames: VecDeque::new(),
            jitter_ms: -1.0,
            focused: false,
            microphone_muted,
            microphone_unavailable: false,
            microphone_busy: None,
            plan: connecting.plan,
            controllers_off: Default::default(),
            controllers_only_told: false,
            export_statistics: false,
            export_problem_report: false,
            settings_after: None,
            floating_button_turned: false,
            settings_asked: false,
            closes_app: false,
            sound_unsaved: false,
            statistics: VecDeque::new(),
            menu_visible: false,
            menu_turn: MenuTurn::default(),
            session_page_open: false,
            session_page_busy: false,
            close_session_page_requested: false,
            quit_on_leave: false,
            keep_game_on_leave: false,
            shortcut_sheet: None,
            keys_down: HashSet::new(),
            pending_macro: Default::default(),
            shortcut_held: None,
            mouse_down: HashSet::new(),
            physical_left_in_mouse_down: false,
            touch: touch::Touch::default(),
            taps_kept: finger_taps::system_keeps_taps(),
            touchpad: touchpad::Touchpad::default(),
            captured: false,
            in_game: false,
            fullscreen: false,
            #[cfg(target_os = "macos")]
            mac_window: Default::default(),
            system_keys_toggled,
            lone_modifier: None,
            focus_gained_at: 0,
            offset: ClockOffset::default(),
            capture_clock: CaptureClockTracker::default(),
            capture_latency: CaptureLatencyTracker::default(),
            timing_csv: open_timing_csv(reconnect_recovery),
            #[cfg(target_os = "linux")]
            glass: wl_presentation::Glass::default(),
            #[cfg(target_os = "linux")]
            _in_window: crate::sdl::InWindow::enter(),
            #[cfg(target_os = "linux")]
            window_target: WindowTargetCount::default(),
            #[cfg(target_os = "linux")]
            swapchain_hdr_metadata: None,
            rtp_clock: RtpClock::default(),
            last_probe: Instant::now(),
            window: Window::default(),
            last_counters: (0, 0, 0, 0, 0, 0, 0),
            last_decode_samples: 0,
            last_video_bytes: 0,
            last_wire_bytes: 0,
            last_audio_bytes: 0,
            host_average: HostAverage::default(),
            last_early: (0, 0),
            last_video: (0, 0, 0),
            loss_window: LossWindow::default(),
            pyrowave_loss_window: LossWindow::default(),
            last_skipped: 0,
            behind: stats::Behind::default(),
            started: Instant::now(),
            first_frame: false,
            picture_came: None,
            unshown: render::Unshown::default(),
            unseen: render::Unseen::default(),
            surface_line: render::SurfaceLine::default(),
            capture_wanted: false,
            needs_redraw: true,
            #[cfg(any(windows, target_os = "linux"))]
            pointer_refresh: pointer_refresh::PointerRefresh::new(cfg!(windows)),
            #[cfg(target_os = "linux")]
            even_refresh: Default::default(),
            #[cfg(target_os = "linux")]
            on_wayland: super::pointer_refresh::on_wayland(),
            #[cfg(target_os = "linux")]
            turns: false,
            #[cfg(target_os = "linux")]
            turns_said: false,
            overlay_redraw_at: None,
            hdr_output: hdr_stream.then(|| HdrOutput::new(true)),
            reported_on_planes: false,
            timings: VecDeque::new(),
            frame_warp: warp_presenter,
            // By the first pass of the loop, as the setting says (`frame_gen::setting`).
            frame_gen: None,
            lut: color_lut,
            split: None,
            lens: render::Lens::default(),
        };
        streaming.report_keyboard_layout();
        streaming.query_quick_suspend();
        // Before anything that sets a bitrate: what the PC counts this stream's bitrate as.
        if let Some(request) = streaming
            .rate_change
            .as_mut()
            .map(|rates| rates.query_request(0))
        {
            streaming.send_rate_query(request);
        }
        streaming.start_clipboard_sync();
        streaming.dvr_start();
        if quality_failed {
            streaming.show_toast(tr(MSG_AUTO_QUALITY_NO_MODE));
        }
        streaming
    }

    /// Ends the stream: releases input, stops the session on a reaper thread. Returns the request
    /// that turns the PC's automatic bitrate off while it runs (one closing Nightjar waits for it)
    /// and the teardown's handle, which a caller that owns the renderer or starts the next
    /// connection waits for where it must.
    pub fn finish(
        mut self,
        window: *mut SDL_Window,
        pads: &mut Gamepads,
    ) -> (Option<host_abr::AbrStop>, Teardown) {
        // These calls run on the window's thread: the log names the one that freezes it.
        let watch = nightjar_core::hang::HangWatch::start("closing the microphone", |line| {
            eprintln!("nightjar: {line}")
        });
        self.microphone = None;
        watch.next("letting go of keys, controllers and the pointer");
        crate::ios_bridge::track_shortcut_contacts(false);
        self.stop_host_abr();
        if let Some(client) = &*lock(&self.shared.host_client) {
            client.cancel_pending_requests();
        }
        self.raise_all_keys_with_pad_mask(pads.active_mask());
        if !self.audio_only() {
            self.session.input(|q| pads.release(q));
        }
        self.text_field.stop(window);
        self.set_capture(window, false);
        self.ime_guard.restore();
        let (direct, queued) = self.direct_motion.counts();
        if direct + queued > 0 {
            eprintln!(
                "nightjar: mouse moves: {direct} sent as they arrived, {queued} through the main loop"
            );
        }
        let input = self.direct_motion.input_count();
        if input > 0 {
            eprintln!(
                "nightjar: keys, clicks and controller events: {input} sent during the present"
            );
        }
        self.cursor.clear();
        crate::sdl::alt_f4_to_host(false);
        crate::sdl::keep_screen_awake(false);
        if self.sends_controllers() {
            for controller in 0..16 {
                if self.audio_status.0[usize::from(controller)] != 0 {
                    let _ = self.session.send(ClientMessage::ControllerAudioStatus {
                        controller,
                        flags: 0,
                    });
                }
            }
        }
        // SAFETY: a live window.
        unsafe { SDL_ShowCursor() };
        pads.reset();
        watch.next("releasing the stream's pictures on the GPU");
        self.skipped_picture = None;
        phase::reset_display_timing();
        self.taken_frames.clear();
        clear_shared_pictures(&self.shared);
        // What it keeps on the renderer's device goes before the renderer. On Linux that waits for its
        // thread. On Windows threads of their own let go, and hold the device until they are done.
        if let Some(own) = self.frame_gen.take() {
            eprintln!("nightjar: frame generation: {}", own.summary());
        }
        self.upscaler = None;
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        {
            self.metalfx = None;
            self._macos_activity = None;
        }
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        {
            let ui_win = crate::ios_bridge::uikit_window(window);
            crate::ios_bridge::stop_haptics();
            crate::ios_bridge::set_device_motion_enabled(false);
            crate::ios_bridge::set_hdr_brightness(ui_win, false);
            self.audio_session = None;
        }
        #[cfg(windows)]
        {
            self.enhancer = None;
        }
        self.lut.destroy();
        self.monitor.drop_canvas();
        self.texture.destroy();
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        VideoTexture::release_vt444_ring();
        watch.next("reading the stream's last numbers");
        if let Some(warp) = &self.facts.frame_warp
            && let Some(summary) = warp.cover_summary()
        {
            eprintln!("nightjar: motion cover: {summary}");
        }
        if self.facts.format & VIDEO_FORMAT_MASK_PYROWAVE != 0 {
            eprintln!("nightjar: decoder {}", lock(&self.shared.decoder).name);
        }
        if let Some(summary) = self.texture.pyrowave_stages.summary() {
            eprintln!("nightjar: PyroWave presenter stages {summary} (CPU submit time)");
        }
        #[cfg(target_os = "linux")]
        {
            self.take_glass_answers();
            for line in self.glass.lines() {
                eprintln!("nightjar: {line}");
            }
        }
        #[cfg(any(target_os = "linux", windows))]
        if let Some(line) = self.evenness_line() {
            eprintln!("nightjar: evenness: {line}");
        }
        #[cfg(any(windows, target_os = "linux"))]
        if self.pointer_refresh.count > 0 {
            eprintln!(
                "nightjar: pointer: submitted {} refreshes for pointer movement on this VRR screen",
                self.pointer_refresh.count
            );
        }
        #[cfg(target_os = "linux")]
        if let Some(line) = self.even_refresh.line() {
            eprintln!("nightjar: {line}");
        }
        #[cfg(target_os = "linux")]
        {
            // SAFETY: a live window; its renderer, if any, too.
            let renderer = unsafe { SDL_GetRenderer(window) };
            if self.window_target.presents > 0 && !renderer.is_null() {
                eprintln!(
                    "nightjar: {}",
                    window_target_report(
                        &crate::sdl::renderer_name(renderer),
                        self.window_target.direct(),
                        self.window_target.presents
                    )
                );
            }
            // The window outlives the stream: the next one (or the launcher) must not inherit this
            // stream's mastering metadata.
            if matches!(self.swapchain_hdr_metadata, Some(Some(_))) {
                crate::sdl::set_swapchain_hdr_metadata(window, None);
            }
        }
        let stats = self.session.stats();
        eprintln!(
            "{}",
            video_summary(
                stats.frames_submitted,
                stats.frames_skipped,
                stats.decode_queue_overflows,
                self.shared.counters.replaced.load(Ordering::Relaxed)
            )
        );
        if let Some(summary) = self.shared.counters.chip.summary() {
            eprintln!("nightjar: {summary}");
        }
        if self.facts.early_decode {
            let c = &self.shared.counters;
            eprintln!(
                "{}",
                early_summary(
                    c.early_frames.load(Ordering::Relaxed),
                    c.early_fallbacks.load(Ordering::Relaxed),
                    c.early_us_total.load(Ordering::Relaxed),
                    stats.early_chunks_dropped
                )
            );
        }
        if self.vrr.sync == present::VrrSync::Scan
            || self.vrr.distrusted
            || (self.keeper.is_some() && self.vrr.lfc)
        {
            let (waits, ns) = self.scan_waits;
            eprintln!(
                "nightjar: VRR: {waits} presents waited for a scan under way, {:.2} ms each",
                if waits > 0 {
                    ns as f64 / f64::from(waits) / 1e6
                } else {
                    0.0
                }
            );
            for line in self.scan_tally.lines() {
                eprintln!("nightjar: {line}");
            }
        }
        if let Some(keeper) = &self.keeper {
            eprintln!("nightjar: VRR low frame rate: {}", keeper.line());
        }
        if self.vrr.sync == present::VrrSync::Blank {
            let guard = &self.flip_guard;
            eprintln!(
                "nightjar: VRR blank sync: {} presents tore in the blank, {} synchronised near the last flip or after a gap, {} synchronised for a scan under way or missing evidence",
                guard.tearing, guard.planned, guard.protected
            );
        }
        lock(&self.shared.roam_watch).take();
        // `Session::stop` joins the receive, decode and audio threads, which can wait on a socket
        // timeout or a decoder call: a reaper thread stops it while the launcher comes back.
        let session = self.session;
        (self.host_abr_stop.take(), reap_session(session))
    }

    /// Advances mobile touch momentum, Audio-to-Haptics DSP -> CoreHaptics, CoreMotion gyro
    /// fallback, Apple Pencil double-taps, and CoreAudio route-change detection.
    pub fn tick_mobile(&mut self, window: *mut SDL_Window, pads: &mut Gamepads) {
        if !cfg!(any(target_os = "ios", target_os = "tvos")) {
            if super::input::desktop_touch_fallback(self.facts.touch) {
                self.tick_desktop_touch(window);
            }
            return;
        }
        let now_ms = self.started.elapsed().as_millis() as u64;
        self.shared
            .audio_haptics_enabled
            .store(self.settings.audio_haptics, Ordering::Relaxed);
        let route_gen = crate::ios_bridge::audio_route_generation();
        if route_gen != self.mobile.last_audio_route_gen {
            self.mobile.last_audio_route_gen = route_gen;
            self.shared
                .audio_devices_changed
                .fetch_add(1, Ordering::AcqRel);
        }
        #[cfg(target_os = "ios")]
        self.shared.microphone_route_forwarded();
        if route_gen != self.mobile.last_mic_route_gen && !crate::ios_bridge::audio_is_interrupted()
        {
            self.mobile.last_mic_route_gen = route_gen;
            if let Some(mic) = &mut self.microphone {
                mic.note_audio_devices_changed();
            }
        }
        // SAFETY: `window` is the live stream window on the main thread.
        let renderer = unsafe { SDL_GetRenderer(window) };
        self.tick_shortcuts(now_ms, window, renderer);
        let (mut win_w, mut win_h) = (0, 0);
        // SAFETY: `window` is the live stream window on the main thread.
        unsafe { SDL_GetWindowSize(window, &mut win_w, &mut win_h) };
        let viewport = self
            .mobile
            .video_viewport(None, ((win_w.max(1)) as f32, (win_h.max(1)) as f32));
        let ref_size = (
            self.facts.width.clamp(1, i32::from(i16::MAX)) as i16,
            self.facts.height.clamp(1, i32::from(i16::MAX)) as i16,
        );
        let physical_pad_has_gyro = pads.has_gyro();
        let onscreen_motion = crate::gamepad::device_motion(&self.settings)
            && !physical_pad_has_gyro
            && self.onscreen_pad_shown(pads);
        let device_gyro = !physical_pad_has_gyro && !self.menu_visible && self.sends_controllers();
        let host_touch = self.facts.touch;
        let rumble_allowed = self.rumble_allowed();
        self.mobile.scroll_run_on = self.scroll_run_on();
        self.mobile
            .heed_other_input(self.direct_motion.human_press_epoch(), self.focused);
        let settings = &self.settings;
        let mobile = &mut self.mobile;
        self.session.input(|q| {
            mobile.announce_onscreen_motion(onscreen_motion, pads, q);
            mobile.tick(
                now_ms,
                settings,
                viewport,
                ref_size,
                host_touch,
                device_gyro,
                rumble_allowed,
                pads,
                q,
            );
        });
    }

    /// Manually opens the system on-screen keyboard for stream text input.
    pub fn open_screen_keyboard(&mut self, window: *mut SDL_Window) {
        self.mobile.touch_sm.stop_scroll();
        self.text_field.open_manual(window);
    }

    /// Toggles the system on-screen keyboard open or closed for stream text input.
    pub fn toggle_screen_keyboard(&mut self, window: *mut SDL_Window) {
        self.mobile.touch_sm.stop_scroll();
        self.text_field.toggle_manual(window);
    }

    /// Suspends stream input, mic/audio session, and device haptics/sensors when iOS enters the
    /// background so no keys, buttons, touches, or GPU/audio resources hang while suspended.
    pub fn suspend_for_background(&mut self, window: *mut SDL_Window, pads: &mut Gamepads) {
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        if let Some(link) = &mut self.macos_display_link {
            link.pause(true);
        }
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        {
            self.texture.drop_vt444_wrappers();
            VideoTexture::release_vt444_ring();
        }
        self.remote_pointer.suspended = true;
        self.microphone = None;
        self.mobile.ios_audio_mic_state = None;
        pads.stop_rumble();
        self.raise_all_keys_with_pad_mask(pads.active_mask());
        if !self.audio_only() {
            self.session.input(|q| pads.release(q));
        }
        self.text_field.stop(window);
        self.shared.background_muted.store(true, Ordering::Relaxed);
        let ui_window = crate::ios_bridge::uikit_window(window);
        crate::ios_bridge::stop_haptics();
        crate::ios_bridge::set_device_motion_enabled(false);
        crate::ios_bridge::set_hdr_brightness(ui_window, false);
        self.mobile.brightness_boosted = false;
        if let Some(hold) = &mut self.audio_session {
            hold.release();
        }
    }

    /// Resumes stream sensors, audio session/playback and mic, and requests a fresh
    /// IDR keyframe when iOS returns to the foreground.
    pub fn resume_from_foreground(&mut self, window: *mut SDL_Window) {
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        if let Some(link) = &mut self.macos_display_link {
            link.pause(self.unseen.resting());
        }
        self.remote_pointer.suspended = false;
        #[cfg(not(target_os = "ios"))]
        self.shared.background_muted.store(false, Ordering::Relaxed);
        self.mobile.resumed_at = Some(Instant::now());
        #[cfg(target_os = "ios")]
        {
            self.mobile.awaiting_picture =
                !self.audio_only() && self.facts.role != AppRole::InputOnly;
            if self.focused
                && self.captured
                && !self.overlay_capture.any_open()
                && !self.agent_approval_holds_cursor
            {
                self.set_capture(window, true);
            }
        }
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        {
            let with_mic = self.settings.microphone
                && !self.microphone_muted
                && self.facts.role != AppRole::RemoteMonitor
                && self.session.microphone_available();
            match &mut self.audio_session {
                Some(hold) => hold.reconfigure(with_mic, self.settings.mic_allow_bluetooth),
                None => {
                    self.audio_session = Some(crate::ios_bridge::AudioSessionGuard::acquire(
                        with_mic,
                        self.settings.mic_allow_bluetooth,
                    ));
                }
            }
            self.mobile.ios_audio_mic_state = Some((with_mic, self.settings.mic_allow_bluetooth));
        }
        self.shared
            .audio_devices_changed
            .fetch_add(1, Ordering::AcqRel);
        // Keep the output excused until the foreground session is active
        // and the audio thread can see the new device generation.
        #[cfg(target_os = "ios")]
        self.shared.background_muted.store(false, Ordering::Release);
        let ui_window = crate::ios_bridge::uikit_window(window);
        if self.settings.gamepad_motion_fallback && self.settings.controller_motion {
            crate::ios_bridge::set_device_motion_enabled(true);
        }
        crate::ios_bridge::request_orientation(ui_window, self.settings.stream_orientation);
        self.mobile.turn_lock.forget();
        self.session.request_idr_frame();
        self.needs_redraw = true;
    }
}

/// Drains pictures held inside [`Shared`] so detached threads holding
/// `Arc<Shared>` (such as `start_host_abr`) can never drop GPU frames
/// after teardown or renderer destruction.
fn clear_shared_pictures(shared: &Shared) {
    lock(&shared.frames).clear();
    lock(&shared.pacer_backlog).clear();
}

#[cfg(test)]
mod quality_start_tests {
    use super::*;

    fn detail() -> Settings {
        Settings {
            adaptive_quality: QualityMode::Detail,
            quality_min_short_edge: 720,
            quality_min_fps: 30,
            ..Settings::default()
        }
    }

    #[test]
    fn invalid_mode_is_only_an_error_when_automatic_quality_can_run() {
        let mut settings = detail();
        let invalid = Reconfigure {
            width: 0,
            height: 0,
            fps_millihz: 0,
        };
        assert!(matches!(
            initial_quality(false, &settings, invalid, None),
            Ok(None)
        ));
        assert!(matches!(
            initial_quality(true, &settings, invalid, None),
            Err(nightjar_policy::quality::QualityError::InvalidStream)
        ));
        settings.adaptive_quality = QualityMode::Off;
        assert!(matches!(
            initial_quality(true, &settings, invalid, None),
            Ok(None)
        ));
    }

    #[test]
    fn reconnect_requests_the_previous_step_once_after_video_arrives() {
        let ceiling = quality::target(1920, 1080, 60_000).unwrap();
        let step = quality::target(1920, 1080, 45_000).unwrap();
        let mut policy = initial_quality(true, &detail(), ceiling, Some(step))
            .unwrap()
            .unwrap();

        assert_eq!(policy.sample(&Stats::default(), true, None), None);
        let mut video = Stats {
            recent_video: true,
            now_ms: 1000,
            ..Stats::default()
        };
        assert_eq!(policy.sample(&video, true, None), Some(step));
        assert_eq!(policy.current(), Some(ceiling));
        policy.applied(step, 1000).unwrap();
        assert_eq!(policy.current(), Some(step));
        video.now_ms = 2000;
        assert_eq!(policy.sample(&video, true, None), None);
    }
}

#[cfg(test)]
mod pipeline_finish_cleanup_tests {
    use super::*;

    #[test]
    fn clear_shared_pictures_drains_frames_and_pacer_backlog_with_detached_arc() {
        let shared = Shared::new(Arc::new(|| {}), 4);
        let detached = shared.clone();
        lock(&shared.frames).push_back(present::tests::decoded(1));
        lock(&shared.pacer_backlog).push_back(present::Pending {
            decoded: present::tests::decoded(2),
            present_us: 2,
            hold_us: 0,
            late: false,
            uploaded: false,
            phase_sampled: false,
            host_timed: false,
        });

        clear_shared_pictures(&shared);
        drop(shared);

        assert!(lock(&detached.frames).is_empty());
        assert!(lock(&detached.pacer_backlog).is_empty());
    }
}
