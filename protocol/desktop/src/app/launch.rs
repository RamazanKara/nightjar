//! Starting a stream: waking the PC, the command line's and autostream's steps, the questions before a
//! start (replace, PIN, moved PC), and `launch_ready`, which resolves the settings and connects.

mod types;
mod wake;

use super::*;
pub(crate) use types::*;
pub(crate) use wake::*;

/// Whether a `--quit-on-exit` session is settled enough to inspect any final dialog message and close.
pub(crate) fn cli_stream_settled(
    streaming: bool,
    connecting: bool,
    pending_reconnect: bool,
    pending_end: bool,
) -> bool {
    !streaming && !connecting && !pending_reconnect && !pending_end
}

#[cfg(target_os = "linux")]
fn refresh_linux_output(
    plan: &mut LaunchPlan,
    gpu: bool,
    dmabuf: bool,
    hdr: bool,
    planes: impl Fn(&config::Settings) -> bool,
) {
    let lost_gpu = plan.gpu_renderer && !gpu;
    plan.gpu_renderer = gpu;
    plan.dmabuf = dmabuf;
    if lost_gpu {
        // Both PyroWave decoders and the packed formats need shader passes.
        plan.packed_modes = 0;
        plan.gpu_decoder = None;
        if plan.settings.codec.is_pyrowave() {
            plan.settings.codec = config::CodecPreference::Auto;
        }
        kms::without_gpu(&mut plan.settings, &planes);
    }
    plan.kms_planes = planes(&plan.settings);
    // `hdr`: the swapchain takes it. A graphics renderer made again can still get an SDR one.
    if !hdr && !plan.kms_planes {
        plan.settings.hdr = false;
    }
}

#[cfg(target_os = "linux")]
#[test]
fn linux_reconnect_forgets_the_old_renderers_formats() {
    let mut plan = super::tests::launch_plan(config::Settings {
        codec: config::CodecPreference::PyroWave444,
        prefer_yuv444: true,
        hdr: true,
        ..Default::default()
    });
    plan.packed_modes = 3;
    refresh_linux_output(&mut plan, true, false, true, |_| false);
    assert!(plan.settings.hdr && plan.settings.codec.is_pyrowave());
    assert_eq!(plan.packed_modes, 3);
    refresh_linux_output(&mut plan, true, false, false, |_| false);
    assert!(!plan.settings.hdr, "no HDR picture on an SDR swapchain");
    assert!(plan.settings.codec.is_pyrowave());

    plan.settings.hdr = true;
    plan.dmabuf = true;
    plan.kms_planes = true;
    refresh_linux_output(&mut plan, false, false, false, |_| false);
    assert!(!plan.gpu_renderer && !plan.dmabuf && !plan.kms_planes);
    assert_eq!(plan.packed_modes, 0);
    assert!(!plan.settings.prefer_yuv444 && !plan.settings.codec.is_pyrowave());
    assert!(!plan.settings.hdr);
    // EGL import and direct display planes can be available on OpenGL.
    plan.settings.hdr = true;
    refresh_linux_output(&mut plan, false, true, false, |_| true);
    assert!(plan.dmabuf && plan.kms_planes && plan.settings.hdr);
}

impl App {
    /// From the initial check of who plays through the stream worker. While the launch
    /// scene owns the controls, another start or a launcher shortcut must not take over.
    pub(crate) fn launch_pending(&self) -> bool {
        self.select_read.target().is_some()
            || self.network_launch.is_some()
            || self.probe.as_ref().and_then(LaunchProbe::launch).is_some()
            || self.attempts.is_connecting()
    }

    /// Whether a start is under way or waits for a PIN or for another game to close.
    pub(crate) fn start_waits(&self) -> bool {
        self.launch_pending() || self.pending_launch.is_some() || self.pin_pending.is_some()
    }

    /// Whether a stream may still begin from what is under way: a start, one that asks whether to
    /// close another game, or a reconnect that waits for the new graphics device.
    pub(crate) fn stream_comes(&self) -> bool {
        self.start_waits() || self.pending_replace.is_some() || self.has_pending_device_reconnect()
    }

    /// Resends the wake packets while the PC stays away, and ends the wait when it answers or the
    /// time is up.
    pub(crate) fn wake_step(&mut self) {
        let mut ctx = WakeContext {
            hosts: &mut self.hosts,
            waking: &mut self.waking,
            away: &mut self.away_wake,
            launcher: &mut self.launcher,
        };
        wake_step_at(&mut ctx, Instant::now());
    }

    /// Drives the unattended measurement start (see `autostream`); does nothing otherwise.
    pub(crate) fn autostream_step(&mut self) {
        if self.launch_pending() {
            return;
        }
        let Some(auto) = self.autostream.as_mut() else {
            return;
        };
        if auto.failed {
            return;
        }
        if let Some(why) = self.launcher.message_shown() {
            auto.fail(&why);
            self.running = false;
            return;
        }
        let host = auto.host_seen(&self.hosts);
        let seen = autostream::Seen {
            identity: self.hosts.identity().is_some(),
            host,
            pair_error: matches!(self.launcher.dialog, Dialog::PairError { .. }),
        };
        match auto.next(&seen) {
            autostream::Step::Wait => {}
            autostream::Step::AddHost => {
                let id = self.hosts.add_manual(&auto.address, auto.port);
                auto.host_added(id);
            }
            autostream::Step::Pair(id) => {
                eprintln!(
                    "nightjar: autostream pairing, enter PIN {} on the PC",
                    auto.pin
                );
                self.launcher.dialog = Dialog::Pairing {
                    host: id,
                    pin: auto.pin.clone(),
                };
                self.hosts.pair(id, auto.pin.clone(), None);
            }
            autostream::Step::LoadApps(id) => self.hosts.load_apps(id),
            autostream::Step::Launch(host, app) => {
                self.launch(host, app, false, LaunchKind::Stream, LaunchFrom::Autostream)
            }
            autostream::Step::Fail(why) => {
                auto.fail(&why);
                self.running = false;
            }
        }
    }

    /// Calibrated HDR display volume saved for the monitor the window currently sits on.
    pub(crate) fn current_hdr_calibration(
        &self,
    ) -> Option<nightjar_policy::hdr_calibration::HdrCalibrationVolume> {
        self.launcher
            .hdr_calibration_store
            .get(&self.launcher.current_display_id)
    }

    /// Computes `(vrr_for_recovery, vrr_for_launch)` for preflight checks.
    /// Opt-in Linux dock VRR recovery may run when the connector currently reports no VRR, but
    /// post-preflight warnings and final stream pacing gate strictly on `tearing_supported`.
    pub(crate) fn vrr_launch_flags(
        small: bool,
        audio_only: bool,
        settings: &config::Settings,
        tearing_supported: bool,
        fullscreen_like: bool,
    ) -> (bool, bool) {
        let base = !small && !audio_only && settings.vrr && fullscreen_like;
        let recovery_override = cfg!(target_os = "linux") && settings.steamos_dock_vrr_recovery;
        (
            base && (tearing_supported || recovery_override),
            base && tearing_supported,
        )
    }

    /// Synchronizes the cached SteamOS Performance Overlay VRR warning with `vrr_for_launch`:
    /// clears any stale warning once VRR is inactive (for example after moving to a fixed-refresh
    /// display before confirming replace or reconnecting) and populates it when VRR is active.
    /// Returns true when a fresh warning was just populated.
    pub(crate) fn sync_vrr_overlay_note(
        note: &mut Option<String>,
        vrr_for_launch: bool,
        check: impl FnOnce(bool) -> Option<String>,
    ) -> bool {
        if !vrr_for_launch {
            *note = None;
            return false;
        }
        if note.is_none() {
            *note = check(true);
            return note.is_some();
        }
        false
    }

    /// Recomputes a `LaunchPlan`'s effective VRR flag and pacing mode against `tearing_supported`
    /// without allowing opt-in dock-recovery flags to override an explicit negative probe.
    pub(crate) fn apply_plan_vrr_pacing(plan: &mut LaunchPlan, tearing_supported: bool) {
        let (pacing, vrr) =
            stream::present::pacing_for(&plan.settings, tearing_supported, plan.packed_modes != 0);
        plan.pacing = pacing;
        plan.vrr = vrr;
    }

    /// Only the automatic start request uses the upper pane. The saved scale, the
    /// launcher's display and the negotiated size all survive later turns and folds.
    #[cfg(target_os = "ios")]
    pub(crate) fn size_above_pad(&self, mut plan: LaunchPlan) -> LaunchPlan {
        plan.above_pad = false;
        let s = &plan.settings;
        if !s.osc_below
            || !s.controllers
            || s.osc_only_l3_r3
            || (s.width != 0 && s.height != 0)
            || self.split.is_some()
            || plan.audio_only.is_some()
            || plan.app.role(plan.small_stream_input_only) != nightjar_core::http::AppRole::Stream
            || !nightjar_policy::onscreen_pad::should_show_onscreen_pad(
                s.show_onscreen_controls,
                s.osc_auto_hide,
                s.osc_only_l3_r3,
                self.pads.connected_count() > 0,
            )
        {
            return plan;
        }
        let ui = ios_bridge::uikit_window(self.window);
        let Some(info) = ios_bridge::display_info(ui) else {
            return plan;
        };
        if ios_bridge::monitor::for_next_stream(ui).is_some() {
            return plan;
        }
        let (mut w, mut h) = (0, 0);
        // SAFETY: the live launcher window, on the main thread.
        let density = unsafe {
            SDL_GetWindowSize(self.window, &mut w, &mut h);
            SDL_GetWindowPixelDensity(self.window)
        };
        let safe = nightjar_policy::panel_follow::Insets {
            top: info.safe_top.max(0.),
            bottom: info.safe_bottom.max(0.),
            left: info.safe_left.max(0.),
            right: info.safe_right.max(0.),
        };
        let fold = ios_bridge::known_foldable()
            .then(|| ios_bridge::fold_division(ui))
            .flatten();
        // The window turns only once the stream stands (`request_orientation`).
        use nightjar_policy::touch_modes::StreamOrientation as Turn;
        let sideways = match s.stream_orientation {
            Turn::Portrait => Some(false),
            Turn::Rotate => None,
            // A Duo standing half open turns upright.
            Turn::Auto if info.is_pad || fold.is_some_and(|fold| fold.w > fold.h) => None,
            _ => Some(true),
        };
        if let Some(size) = nightjar_policy::panel_follow::controls_below_size(
            (w as f32, h as f32),
            safe,
            fold,
            sideways,
            if info.is_pad { 132. } else { 160. } / 25.4,
            density,
        ) {
            (plan.display.width, plan.display.height) = size;
            plan.above_pad = true;
        }
        plan
    }

    /// A plan made earlier, with this moment's display and controllers.
    pub(crate) fn refresh_plan(&mut self, plan: &mut LaunchPlan) {
        plan.display = stream_display_of(self.window);
        self.launcher.display = plan.display;
        // SAFETY: a live window.
        self.launcher.fullscreen_modes =
            fullscreen_modes(unsafe { SDL_GetDisplayForWindow(self.window) });
        #[cfg(target_os = "linux")]
        crate::startup::refresh_linux_vrr_support(self.window, &mut self.launcher);
        #[cfg(target_os = "macos")]
        crate::startup::refresh_mac_vrr_support(self.window, &mut self.launcher);
        #[cfg(target_os = "linux")]
        {
            let (pyrowave, hdr) = (plan.settings.codec.is_pyrowave(), plan.settings.hdr);
            refresh_linux_output(
                plan,
                sdl::renderer_is(self.renderer, "gpu"),
                self.dmabuf_import(),
                sdl::swapchain_takes_hdr(self.renderer),
                |settings| kms_planned(settings, self.renderer),
            );
            if pyrowave && !plan.settings.codec.is_pyrowave() {
                self.pyrowave_note = Some(tr("PyroWave output unavailable").to_owned());
            }
            if hdr && !plan.settings.hdr {
                self.hdr_note = Some(trf(
                    "HDR is off for this stream. {}",
                    &[&tr("HDR output unavailable")],
                ));
            }
        }
        Self::apply_plan_vrr_pacing(plan, self.launcher.tearing_supported);
        let fullscreen_like = plan.settings.window_mode != config::WindowMode::Windowed
            || handheld::gamescope()
            || kms::active();
        let vrr_for_launch = plan.vrr
            && !plan.small_stream_input_only
            && plan.audio_only.is_none()
            && fullscreen_like;
        if Self::sync_vrr_overlay_note(
            &mut self.steamos_vrr_overlay_note,
            vrr_for_launch,
            stream::steamos_vrr::overlay_warning::live_vrr_overlay_warning,
        ) {
            eprintln!(
                "nightjar: steamos: Steam Performance Overlay is off with VRR enabled; set it to level 1 or higher if Gamescope VRR pacing stalls"
            );
        }
        // The renderer's device now: SDL makes it again after a driver reset, and the old one is
        // only kept alive, not drawn on.
        plan.hardware = self.hardware(&plan.settings);
        plan.gpu_decoder = plan.gpu_decoder.and(self.gpu_device());
        plan.metal_renderer = sdl::renderer_is(self.renderer, "metal");
        #[cfg(not(target_os = "linux"))]
        {
            plan.gpu_renderer = sdl::renderer_is(self.renderer, "gpu");
        }
        plan.device = media::DeviceRef::of_device(self.renderer_device());
        plan.display_luminance = self
            .current_hdr_calibration()
            .map(nightjar_policy::hdr_calibration::to_display_luminance)
            .or_else(|| sdl::launch_luminance(self.renderer));
        plan.hdr_calibration = self.current_hdr_calibration();
        plan.color_lut_store = self.launcher.color_lut_store.clone();
        plan.lut_assets_dir = self.store.color_luts_dir();
        plan.display_id = self.launcher.current_display_id.clone();
        plan.display_name = self.launcher.current_display_name.clone();
        let pads = split::connecting_pads(self.split.as_ref(), &self.pads);
        let mask = pads.launch_mask(&plan.settings);
        if mask != plan.gamepad_mask {
            let names = pads.connected_names();
            eprintln!(
                "nightjar: {}",
                controllers_line(&plan.settings, &plan.controllers_from, &names, mask)
            );
        }
        plan.gamepad_mask = mask;
        plan.launch_controllers = pads.launch_snapshot(&plan.settings);
    }

    /// The PC refused `plan` until the user confirms closing the app it runs: ask, and name the
    /// other device when one plays it.
    pub(crate) fn ask_replace(
        &mut self,
        plan: Box<LaunchPlan>,
        played: Option<nightjar_core::http::PlayingOn>,
    ) {
        eprintln!(
            "nightjar: the PC asks to confirm closing its running app for app {}",
            plan.app.id
        );
        let can_pause = plan.pause_and_play.is_some();
        let (running, played_on) = match (played, &plan.pause_and_play) {
            (Some(played), _) => (played.app.title, Some(played.device)),
            (None, Some(offer)) => (offer.title.clone(), None),
            (None, None) => (
                self.hosts.get(plan.host_id).map_or_else(
                    || tr("the running app").into(),
                    |h| ui::running_name(&h.ui_view()),
                ),
                None,
            ),
        };
        let app = plan.app.name.clone();
        self.pending_replace = Some(plan);
        // The launcher is out of sight while the other side of a split screen plays.
        if self.split_starts_beside() {
            self.split_ask(&app, &running, played_on.as_deref(), None);
            return;
        }
        self.launcher.ask(Dialog::ConfirmReplace {
            app,
            running,
            played_on,
            can_pause,
        });
    }

    /// A replace prompt closed without the answer (Cancel, Escape, or another dialog over it)
    /// cancels the launch.
    pub(crate) fn replace_step(&mut self) {
        if self.pending_replace.is_some()
            && !matches!(self.launcher.dialog, Dialog::ConfirmReplace { .. })
        {
            self.pending_replace = None;
            eprintln!(
                "nightjar: closing the running app was not confirmed; the launch is cancelled"
            );
            if let Some(cli) = self.cli.as_mut() {
                cli.cancel();
            }
        }
    }

    /// Drives a `--host` start from the command line (see `cli`); does nothing otherwise.
    pub(crate) fn cli_step(&mut self) {
        let pending_reconnect = self.has_pending_device_reconnect();
        let starting = self.launch_pending();
        let Some(cli) = self.cli.as_mut() else { return };
        if cli.failed.is_some() {
            return;
        }
        let message = self.launcher.message_shown();
        // Split screen: the first side's PC and game are found; now the second's.
        if let Some(first) = cli.split_first {
            let identity = self.hosts.identity().is_some();
            let Some(second) = cli.split_second.as_mut() else {
                return;
            };
            let seen = cli::Seen {
                identity,
                host: second.host_seen(&self.hosts),
                message: None,
                waking: self.waking.host() == Some(second.host),
                busy: false,
                confirming: false,
            };
            match second.next(&seen) {
                cli::Step::Wait | cli::Step::OpenApps(_) => {}
                cli::Step::LoadApps(id) => self.hosts.load_apps(id),
                cli::Step::Wake(id) => {
                    self.hosts.wake_from_anywhere(id);
                    self.command(Command::Wake(id));
                }
                cli::Step::Launch(host, app, _) | cli::Step::Play(host, app) => {
                    let target = cli.launch.split.clone().expect("split screen flags");
                    cli.split_first = None;
                    cli.split_second = None;
                    let side = |host, app| SideSetup {
                        host,
                        app,
                        profile: None,
                        audio_output: String::new(),
                        microphone: String::new(),
                    };
                    let setup = SplitSetup {
                        layout: target.layout,
                        share: target.share,
                        resolution: target.resolution,
                        bitrate_kbps: target.bitrate_kbps,
                        sides: [side(first.0, first.1), side(host, app)],
                    };
                    if let Err(why) = self.start_split(setup) {
                        if let Some(cli) = self.cli.as_mut() {
                            cli.fail(why);
                        }
                        self.running = false;
                    }
                }
                cli::Step::Fail(why) => {
                    cli.fail(&format!("split screen: {why}"));
                    self.running = false;
                }
                cli::Step::Close => self.running = false,
            }
            return;
        }
        // The stream and any reconnect are over: --quit-on-exit closes Nightjar once any host reason arrives.
        if cli_stream_settled(
            self.streaming.is_some(),
            starting,
            pending_reconnect,
            self.pending_end.is_some(),
        ) && cli.stream_ended(message.clone())
        {
            self.running = false;
            return;
        }
        let seen = cli::Seen {
            identity: self.hosts.identity().is_some(),
            host: cli.host_seen(&self.hosts),
            message,
            waking: self.waking.host() == Some(cli.host),
            busy: self.streaming.is_some() || starting,
            confirming: self.pending_replace.is_some() || self.pin_pending.is_some(),
        };
        match cli.next(&seen) {
            cli::Step::Wait => {}
            cli::Step::OpenApps(id) => self.command(Command::OpenApps(id)),
            cli::Step::LoadApps(id) => self.hosts.load_apps(id),
            cli::Step::Launch(host, app, _) if cli.split_second.is_some() => {
                cli.split_first = Some((host, app));
            }
            cli::Step::Wake(id) => {
                self.hosts.wake_from_anywhere(id);
                self.command(Command::Wake(id));
            }
            cli::Step::Launch(host, app, resume) => {
                let kind = if cli.launch.join == Some(app) {
                    LaunchKind::JoinRunning
                } else {
                    LaunchKind::Stream
                };
                self.launch(host, app, resume, kind, LaunchFrom::CommandLine)
            }
            cli::Step::Play(host, app) => {
                self.cli = None;
                self.play_in_window(host, app);
            }
            cli::Step::Fail(why) if cli.launch.keep_open => {
                eprintln!("nightjar: the shortcut cannot start: {why}");
                let host = cli.host;
                self.cli = None;
                if self.launcher.message_shown().is_none() {
                    let words = self.why_not_started(host);
                    self.launcher
                        .message(tr("The stream could not start"), words);
                }
            }
            cli::Step::Close if cli.launch.keep_open => self.cli = None,
            cli::Step::Fail(why) => {
                cli.fail(&why);
                self.running = false;
            }
            cli::Step::Close => {
                eprintln!("nightjar: --host start cancelled");
                self.running = false;
            }
        }
    }

    /// What Play on the game's page does, for a shortcut whose PC has answered.
    fn play_in_window(&mut self, host: u64, app: i32) {
        let mut commands = Vec::new();
        let dialog = self.hosts.get(host).and_then(|h| match &h.apps {
            Apps::Loaded(apps) => apps
                .iter()
                .find(|a| a.id == app)
                .and_then(|a| self.launcher.start_app(&h.ui_view(), a, &mut commands)),
            _ => None,
        });
        if let Some(dialog) = dialog {
            self.launcher.ask(dialog);
        }
        for command in commands {
            self.command(command);
        }
    }

    /// Why a shortcut's start ended before the PC was asked for the game, in the player's words.
    fn why_not_started(&self, id: u64) -> String {
        let Some(host) = self.hosts.get(id) else {
            return tr("This PC is no longer in your list.").to_owned();
        };
        let name = host.display_name();
        if host.reach == hosts::Reach::Offline {
            return match self.launcher.wake_availability(&host.record) {
                ui::WakeAvailability::Disabled => {
                    tr("Wake-on-LAN is turned off in Settings.").to_owned()
                }
                ui::WakeAvailability::NoAddress => {
                    trf("{} is offline and has no address to wake it at.", &[&name])
                }
                ui::WakeAvailability::Ready => trf("{} did not answer in time.", &[&name]),
            };
        }
        match &host.apps {
            _ if host.info.is_some() && !host.paired() => trf("{} is not paired.", &[&name]),
            Apps::Failed(why) => trf("The app list could not be loaded. {}", &[why]),
            Apps::Loaded(_) => tr("The PC’s app list has no entry for this game.").to_owned(),
            _ => trf("{} did not answer in time.", &[&name]),
        }
    }

    /// Who plays is read now, not taken from the last poll. One at a time: a second tap while the
    /// PC answers changes nothing.
    pub(crate) fn read_then_start(&mut self, host: u64, app: i32, resume: bool, too: bool) {
        if self.launch_pending() {
            return;
        }
        if self.hosts.offers_continue_here(host) {
            let token = self.select_read.begin(host, app);
            if self.hosts.read_before_start(host, app, resume, too, token) {
                return;
            }
            self.select_read.cancel();
        }
        self.launch(host, app, resume, LaunchKind::Stream, LaunchFrom::Launcher);
    }

    pub(crate) fn launch(
        &mut self,
        host_id: u64,
        app_id: i32,
        resume: bool,
        kind: LaunchKind,
        from: LaunchFrom,
    ) {
        // Dropping the visit signals its worker. Returning from play opens a new visit
        // even when the launcher returns to this same PC.
        self.rate_page = Default::default();
        let busy = self.launch_pending();
        // A new start asks for full chroma as its settings say, and waits for the HDR report anew.
        if !busy {
            self.full_chroma_off = None;
            self.hdr_wait = None;
            self.sdr_once &= from == LaunchFrom::Retry;
            #[cfg(windows)]
            self.hdr_switch.new_start();
            self.dock_vrr_checked = false;
            self.dock_vrr_note = None;
            self.steamos_vrr_overlay_note = None;
            self.pending_client_commands = None;
        }
        eprintln!(
            "nightjar: {}{}",
            launch_line(from, app_id, resume, busy),
            kind.log_suffix()
        );
        if busy {
            // A grant left for this start is not used by it.
            self.forget_pin_grant();
            return;
        }
        if from != LaunchFrom::Retry {
            self.kept = StreamKept::default();
        }
        // The quit-and-start prompt's start was let through with its quit.
        if from != LaunchFrom::Replace
            && self.pin_holds(
                host_id,
                PinPending::Launch {
                    host: host_id,
                    app: app_id,
                    resume,
                    kind,
                    from,
                },
            )
        {
            return;
        }
        if from == LaunchFrom::Retry
            && self
                .hosts
                .get(host_id)
                .is_some_and(|host| retry_needs_apps(host, app_id, resume, kind))
        {
            self.hosts.load_apps(host_id);
        }
        self.network_launch = Some((host_id, app_id, resume, kind));
        self.network_query = Some(network::query(self.waker.clone()));
    }

    /// A start that failed before its first frame: the launch scene turns into its card, which
    /// offers the same start again, the stream's settings (`mode`, else as this PC's settings make
    /// it) and a test of the network. `name`: the game's, when the PC's list may no longer have it.
    pub(crate) fn start_failed(
        &mut self,
        launch: (u64, i32, bool, LaunchKind),
        name: Option<String>,
        mode: Option<(u32, u32, u32, u32)>,
        body: String,
    ) {
        self.pending_client_commands = None;
        if self.split_launch_failed() {
            return;
        }
        self.show_failure(launch, name, mode, body, ui::Failure::Start);
    }

    /// The failure card for `launch`, which its first button starts.
    pub(crate) fn show_failure(
        &mut self,
        launch: (u64, i32, bool, LaunchKind),
        name: Option<String>,
        mode: Option<(u32, u32, u32, u32)>,
        body: String,
        failure: ui::Failure,
    ) {
        let (host_id, app_id, resume, kind) = launch;
        // The poll after a stream can merge its PC into another entry.
        let host_id = self.hosts.canonical_id(host_id);
        let launch = (host_id, app_id, resume, kind);
        let host = self.hosts.get(host_id);
        let mode = mode.or_else(|| {
            let host = host?;
            let mut settings = host.record.settings(
                &self.launcher.profiles.settings(
                    &self.launcher.settings,
                    self.launcher
                        .network
                        .kind(&self.launcher.profiles.home_wifi),
                ),
            );
            if let Apps::Loaded(apps) = &host.apps
                && let Some(overrides) = apps
                    .iter()
                    .find(|a| a.id == app_id)
                    .and_then(|app| host.record.app_settings(&app.uuid, app.id))
            {
                settings = overrides.apply(&settings);
            }
            if let Some(cli) = self.cli.as_ref().filter(|cli| cli.host == host_id) {
                cli.launch.options.apply(&mut settings);
            }
            Some(stream::stream_mode(
                &settings,
                stream_display_of(self.window),
            ))
        });
        let view = ConnectingView {
            app: name
                .or_else(|| host.and_then(|h| app_name_of(h, app_id)))
                .unwrap_or_default(),
            host: host.map_or(String::new(), |h| h.display_name().to_owned()),
            stage: String::new(),
            host_id,
            app_id,
            notice: None,
            hint: None,
        };
        self.failed_launch = Some(launch);
        // An audio-only session has no picture to set up.
        let settings = mode
            .filter(|_| !matches!(kind, LaunchKind::AudioOnly(_)))
            .map(ui::settings_line);
        self.launcher
            .connection_failed(view, body, settings, failure);
    }

    /// This device cannot show what `settings` ask for: the card says `what` and `advice`, and its
    /// Stream settings lead to the setting to change.
    fn output_refused(
        &mut self,
        launch: (u64, i32, bool, LaunchKind),
        name: String,
        settings: &config::Settings,
        what: &str,
        advice: &str,
        failure: ui::Failure,
    ) {
        let mode = stream::stream_mode(settings, stream_display_of(self.window));
        self.pending_client_commands = None;
        if self.split_launch_failed() {
            return;
        }
        let body = refusal_text(what, advice, failure);
        self.show_failure(launch, Some(name), Some(mode), body, failure);
    }

    /// What the player can do about a stream without its HDR here.
    fn no_hdr_advice(&self, refusal: handheld::HdrRefusal, why: &str, hdr_auto: bool) -> String {
        #[cfg(windows)]
        if let Some(advice) = self.screen_hdr_trouble(refusal, hdr_auto) {
            return advice.to_owned();
        }
        #[cfg(not(windows))]
        let _ = hdr_auto;
        match refusal {
            handheld::HdrRefusal::TurnHdrOn => {
                tr("Turn HDR on for this display, then start the stream again.").to_owned()
            }
            handheld::HdrRefusal::RendererSdr => {
                self.gpu_missing(strings::en("HDR")).unwrap_or_else(|| {
                    trf(
                        "This display has HDR on, but the renderer cannot present HDR: {}.",
                        &[&why],
                    )
                })
            }
            handheld::HdrRefusal::ReopenHere => tr(
                "HDR is on for this display, but Nightjar only sees that when it opens there. Close Nightjar here, open it again, then start the stream.",
            )
            .to_owned(),
            handheld::HdrRefusal::MoveWindow => tr(
                "Move this window to the display with HDR on, then start the stream again.",
            )
            .to_owned(),
        }
    }

    /// The PC refused full chroma after `plan`'s launch, so its app runs there: the PC is
    /// remembered as refusing it, and the same start is made once more without it, resuming that
    /// app. That start does not ask for it, so it cannot be refused again.
    pub(crate) fn restart_without_full_chroma(&mut self, plan: &LaunchPlan) {
        if let Some(host) = self.hosts.get_mut(plan.host_id)
            && full_chroma::refused(&mut host.record)
        {
            self.save_hosts();
        }
        let kind = LaunchKind::of_plan(plan.join, plan.small_stream_input_only, plan.audio_only);
        eprintln!(
            "nightjar: the PC refused full chroma after the launch; starting again without it{}",
            kind.log_suffix()
        );
        self.full_chroma_off = Some(ChromaRetry::HostRefused(plan.host_id));
        self.kept = self.kept.after(plan);
        self.pending_client_commands = Some(plan.client_commands.clone());
        // A microphone-only start launches nothing to resume.
        self.launch_ready(
            plan.host_id,
            plan.app.id,
            !matches!(kind, LaunchKind::AudioOnly(_)),
            kind,
        );
    }

    pub(crate) fn forget_pin_grant(&mut self) {
        if let Some(pin) = self.launcher.pin.as_mut() {
            pin.forget_grant();
        }
    }

    /// "Now playing on ...", watched while it is open: a move that fails gives the game back to
    /// this device, which has a minute to come back before close-on-disconnect applies.
    pub(crate) fn show_moved(&mut self, host: u64, app: i32, device: String) {
        self.launcher
            .ask_after(Dialog::NowPlaying { host, app, device });
        self.move_watch.open();
        self.watch_moved_prompt();
    }

    /// The next read for the open prompt. None once it closed, or it has asked enough.
    pub(crate) fn watch_moved_prompt(&mut self) {
        let Some((host, app)) = self.launcher.moved_prompt() else {
            return;
        };
        if let Some(token) = self.move_watch.next()
            && !self.hosts.watch_stream_move(host, app, token)
        {
            self.move_watch.not_started();
        }
    }

    /// Whether the PIN lock holds a stream start on `host` back; it then asks for the PIN and
    /// keeps `pending` until the PIN screen answers (Command::PinPassed or PinCancelled).
    pub(crate) fn pin_holds(&mut self, host: u64, pending: PinPending) -> bool {
        // Split screen asked for both PCs before its first side started (`start_split`): the
        // second one's screen would stand behind the first side's stream.
        if self.split_starts_on(host) {
            return false;
        }
        let Some(pin) = self.launcher.pin.as_mut() else {
            return false;
        };
        let (uuid, name) = self
            .hosts
            .get(host)
            .map_or((String::new(), String::new()), |h| {
                (h.record.unique_id.clone(), h.display_name().to_owned())
            });
        let key = pin_lock::stream_key(&uuid, host);
        // A press leaves a grant to the stream it starts, which uses it up.
        let needed = if matches!(pending, PinPending::ContinueHere { .. }) {
            pin.locks_stream(&key)
        } else {
            pin.needs_pin_for_stream(&key)
        };
        if !needed {
            return false;
        }
        eprintln!("nightjar: the PIN lock asks for the PIN before this start");
        pin.ask_for_stream(&key, &name);
        self.pin_pending = Some(pending);
        true
    }

    /// The renderer's device for a decoder check's plane shader: Direct3D 11 on Windows, the SDL
    /// GPU device on Unix (null for a renderer without one, which the check then refuses). Read on
    /// the main thread; the worker gets it with a `DeviceRef` that holds it while it runs.
    fn probe_device(&self) -> *mut std::ffi::c_void {
        #[cfg(windows)]
        {
            self.renderer_device()
        }
        // Linux (Vulkan) and macOS (Metal) share SDL's GPU device for the decoder probe's plane shader.
        #[cfg(unix)]
        {
            crate::sdl::renderer_pointer(self.renderer, SDL_PROP_RENDERER_GPU_DEVICE_POINTER)
        }
        // Platforms other than Windows and Unix have no plane shader probe device.
        #[cfg(not(any(windows, unix)))]
        {
            std::ptr::null_mut()
        }
    }

    pub(crate) fn forget_decoder_checks(&mut self) {
        self.color_probed = None;
        self.base_probed = None;
        self.base_probe_retried = None;
        self.packed_probed = None;
        self.library_probe.forget_display();
        if let Some(probe) = &mut self.probe {
            probe.stale = !probe.is_dock_vrr();
        }
    }

    /// The open PC's library gives us its usual codec choices. Don't switch
    /// renderers, negotiate with the PC, or guess game-specific overrides.
    /// A launch still checks the exact device, planes and formats it needs.
    pub(crate) fn check_library_decoders(&mut self) {
        let Screen::Apps(id) = self.launcher.screen else {
            return;
        };
        if !cfg!(any(windows, target_os = "linux", target_os = "macos"))
            || self.library_probe != LibraryProbe::Ready
            || self.probe.is_some()
            || self.stream_holds_renderer()
            || self.stream_comes()
            || self.attempts.is_busy()
            || !self.ending_probes.is_empty()
            || self.teardowns_busy()
            || self.is_renderer_lost()
        {
            return;
        }
        let Some(host) = self.hosts.get(id).filter(|pc| pc.paired()) else {
            return;
        };
        if !self.library_probe.begin() {
            return;
        }
        let settings = host.record.settings(&self.launcher.settings);
        if settings.decoder == DecoderPreference::Software || settings.codec.is_pyrowave() {
            return;
        }
        let native = full_chroma::native_probe_settings(&settings);
        let hardware = self.hardware(&settings);
        let formats = stream::base_probe_formats(&native);
        let key = base_probe_key(hardware, formats, kms_planned(&settings, self.renderer));
        let base = (hardware != Hardware::None && formats != 0 && self.base_probed.is_none())
            .then_some((key, formats));
        let wanted = stream::color_probe_formats(&native);
        let color = (wanted != 0 && self.color_probed.is_none() && !self.probe_device().is_null())
            .then_some(((hardware, wanted, false), wanted));
        if base.is_none() && color.is_none() {
            return;
        }
        self.probe = Some(LaunchProbe::start(
            ProbeWork::ColorAndBase {
                color,
                base,
                device: self.probe_device(),
            },
            media::DeviceRef::of_device(self.renderer_device()),
            None,
            String::new(),
            hardware,
            self.waker.clone(),
        ));
    }

    /// Runs the start's decoder checks on a worker (`LaunchProbe`): the connecting screen shows
    /// them and Cancel ends them. The start goes on when `probe_step` reads their result.
    fn decoder_probe(
        &mut self,
        work: ProbeWork,
        hardware: Hardware,
        launch: (u64, i32, bool, LaunchKind),
        app_name: String,
    ) {
        eprintln!("nightjar: checking this device's decoders before the start, on a worker thread");
        self.probe = Some(LaunchProbe::start(
            work,
            media::DeviceRef::of_device(self.renderer_device()),
            Some(launch),
            app_name,
            hardware,
            self.waker.clone(),
        ));
    }

    /// Reads a decoder check's result and goes on with its start; reaps checks let go of after a
    /// Cancel, a timeout or a lost device. Runs once a frame, before the launcher's steps.
    pub(crate) fn probe_step(&mut self) {
        self.ending_probes.retain_mut(|probe| !probe.ended());
        let Some(mut probe) = self.probe.take() else {
            return;
        };
        match (probe.poll(), probe.launch()) {
            (ProbeStep::Waiting, _) => self.probe = Some(probe),
            (ProbeStep::Overdue | ProbeStep::Failed, None) => {
                self.ending_probes.push(probe);
            }
            (ProbeStep::Overdue, Some(launch)) => {
                if probe.is_dock_vrr() {
                    let (host, app, resume, kind) = launch;
                    eprintln!(
                        "nightjar: BenQ GR10 preflight timed out after {} s; continuing stream launch",
                        DOCK_RECOVERY_TIMEOUT.as_secs()
                    );
                    probe.cancel();
                    self.ending_probes.push(probe);
                    self.dock_vrr_checked = true;
                    self.dock_vrr_note = stream::steamos_vrr::gr10_recovery::Outcome::Failed(
                        stream::steamos_vrr::gr10_recovery::FailReason::DockDidNotReenumerate,
                    )
                    .user_warning();
                    self.launch_ready(host, app, resume, kind);
                } else {
                    let app_name = probe.app_name().to_owned();
                    eprintln!(
                        "nightjar: the decoder checks did not answer within {} s; the start ends",
                        PROBE_TIMEOUT.as_secs()
                    );
                    self.ending_probes.push(probe);
                    self.start_failed(launch, Some(app_name), None, stream::connect_timeout_text());
                }
            }
            (ProbeStep::Failed, Some(launch)) => {
                if probe.is_dock_vrr() {
                    let (host, app, resume, kind) = launch;
                    eprintln!(
                        "nightjar: BenQ GR10 preflight ended without an answer; continuing stream launch"
                    );
                    self.dock_vrr_checked = true;
                    self.dock_vrr_note = stream::steamos_vrr::gr10_recovery::Outcome::Failed(
                        stream::steamos_vrr::gr10_recovery::FailReason::StateUnavailable,
                    )
                    .user_warning();
                    self.launch_ready(host, app, resume, kind);
                } else {
                    let app_name = probe.app_name().to_owned();
                    eprintln!("nightjar: a decoder check ended without an answer");
                    self.start_failed(
                        launch,
                        Some(app_name),
                        None,
                        tr("The decoder checks could not finish. Connect again.").to_owned(),
                    );
                }
            }
            (ProbeStep::Done(result), launch) => {
                if probe.stale {
                    if let Some((host, app, resume, kind)) = launch {
                        self.launch_ready(host, app, resume, kind);
                    }
                    return;
                }
                if launch.is_some() {
                    eprintln!(
                        "nightjar: the checks before this start took {} ms",
                        probe.elapsed().as_millis()
                    );
                }
                match result {
                    ProbeResult::ColorAndBase { color, base } => {
                        if let Some((key, found)) = color {
                            self.color_probed = Some((key, found));
                        }
                        if let Some((key, found)) = base {
                            let sticky = base_probe_sticky(key, &found)
                                || self.base_probe_retried == Some(key);
                            if key.1 & !found.decodable == 0 {
                                self.base_probe_retried = None;
                            }
                            self.base_probed = Some(CachedBaseProbe {
                                key,
                                result: found,
                                sticky,
                            });
                        }
                    }
                    ProbeResult::Packed(decoded) => {
                        // The draw and readback belong to the renderer's own thread: its targets do.
                        let hardware = probe.hardware();
                        let found = decoded
                            .and_then(|decoded| {
                                stream::packed444::draw_decoded(self.renderer, decoded)
                            })
                            .map_err(|reason| {
                                eprintln!(
                                    "nightjar: full chroma: no decoder passed the check: {reason}"
                                );
                                reason
                            });
                        self.packed_probed = Some((hardware, found));
                    }
                    ProbeResult::DockVrrRecovery(outcome) => {
                        eprintln!("nightjar: BenQ GR10 preflight: {}", outcome.log_code());
                        self.dock_vrr_checked = true;
                        self.dock_vrr_note = outcome.user_warning();
                    }
                }
                if let Some((host, app, resume, kind)) = launch {
                    self.launch_ready(host, app, resume, kind);
                }
            }
        }
    }

    pub(crate) fn launch_ready(
        &mut self,
        host_id: u64,
        app_id: i32,
        resume: bool,
        kind: LaunchKind,
    ) {
        let small = kind == LaunchKind::SmallInputOnly;
        let audio_only = match kind {
            LaunchKind::AudioOnly(direction) => Some(direction),
            _ => None,
        };
        if self.attempts.is_connecting() {
            return;
        }
        // Finish a library check already holding the renderer before
        // choosing this launch's renderer. Its keyed results are rechecked below.
        if let Some(probe) = self.probe.as_mut().filter(|probe| probe.launch().is_none()) {
            let name = self
                .hosts
                .get(host_id)
                .and_then(|host| app_name_of(host, app_id))
                .unwrap_or_default();
            probe.claim((host_id, app_id, resume, kind), name);
            return;
        }
        // The screen the stream starts on picks the profile kept for it, read now in case a
        // move went unseen while another stream had the window.
        self.launcher.profiles.screen = screen_of(self.window);
        if external_display::refresh(&mut self.launcher.profiles, true) {
            self.forget_decoder_checks();
        }
        let Some(host) = self.hosts.get(host_id) else {
            self.start_failed(
                (host_id, app_id, resume, kind),
                None,
                None,
                tr("This PC is no longer in your list.").to_owned(),
            );
            return;
        };
        let cli_app = self
            .cli
            .as_ref()
            .filter(|cli| cli.host == host_id)
            .and_then(|cli| cli.launch.app.as_deref());
        // An audio-only session names no app of the PC's list, and joining a running
        // stream (`JoinRunning` / `--second-screen-join`) starts directly by `app_id` without
        // blocking on an app list load if `applist` is not loaded or does not list it.
        let app = if let Some(direction) = audio_only {
            audio_only_app(direction)
        } else if kind == LaunchKind::JoinRunning {
            join_running_target(host, app_id, cli_app)
        } else {
            match launch_target(host, app_id, resume) {
                LaunchApp::Ready(app) => app,
                LaunchApp::Wait => {
                    // The list is being read again (the first native read of a run reloads it).
                    // Starting over once it lands keeps the launch instead of dropping it unseen.
                    self.network_launch = Some((host_id, app_id, resume, kind));
                    return;
                }
                LaunchApp::Gone => {
                    // Nothing has read the list yet: read it now and go on when it lands.
                    if read_list_for_launch(&mut self.hosts, host_id) {
                        self.network_launch = Some((host_id, app_id, resume, kind));
                    } else {
                        let why = unreadable_list(&self.hosts, host_id);
                        self.start_failed(
                            (host_id, app_id, resume, kind),
                            None,
                            None,
                            why.to_owned(),
                        );
                    }
                    return;
                }
                LaunchApp::Failed(why) => {
                    self.start_failed(
                        (host_id, app_id, resume, kind),
                        None,
                        None,
                        list_failure(&why),
                    );
                    return;
                }
                LaunchApp::Missing => {
                    self.start_failed(
                        (host_id, app_id, resume, kind),
                        None,
                        None,
                        tr("The PC’s app list has no entry for this game.").to_owned(),
                    );
                    return;
                }
            }
        };
        #[cfg(target_os = "ios")]
        if let Some(why) = self
            .open_play
            .run
            .as_ref()
            .and_then(|run| crate::open_play::shortcut_refusal(run, host, &app, resume, self.full_chroma_off))
        {
            self.open_play_stop(why);
            return;
        }
        if app.is_control_action() {
            self.pending_client_commands = None;
            self.hosts.control_action(host_id, app_id);
            return;
        }
        let listed = matches!(&host.apps, Apps::Loaded(apps) if apps.contains(&app));
        let profile = split::launch_profile(
            self.split.as_ref(),
            host_id,
            &self.launcher.profiles,
            self.launcher
                .network
                .kind(&self.launcher.profiles.home_wifi),
        );
        let profile_id = profile.map(|p| p.id);
        let base = profile.map_or_else(
            || self.launcher.settings.clone(),
            |p| p.apply(&self.launcher.settings),
        );
        let mut settings = host.record.settings(&base);
        if let Some(overrides) = host.record.app_settings(&app.uuid, app.id) {
            settings = overrides.apply(&settings);
        }
        // moonlight-qt's stream options from the command line, for this run's streams from its PC.
        let cli_options = self
            .cli
            .as_ref()
            .filter(|cli| cli.host == host_id)
            .map(|cli| &cli.launch.options);
        if let Some(options) = cli_options {
            options.apply(&mut settings);
        }
        // Reconnect goes back to the stream as the player left it, over a game's own values too.
        if let Some(menu) = self.kept.menu {
            menu.apply(&mut settings);
        }
        let mut controllers_from = ControllersFrom::of_layers(
            !settings.controllers,
            self.launcher.profiles.profile(
                self.launcher
                    .network
                    .kind(&self.launcher.profiles.home_wifi),
            ),
            host.record.settings.as_ref(),
            host.record.app_settings(&app.uuid, app.id),
            cli_options.is_some_and(|options| options.multi_controller.is_some()),
        );
        let hdr_auto = hdr_is_auto(
            &settings,
            [
                self.launcher
                    .profiles
                    .profile(
                        self.launcher
                            .network
                            .kind(&self.launcher.profiles.home_wifi),
                    )
                    .map(|profile| &profile.settings),
                host.record.settings.as_ref(),
                host.record.app_settings(&app.uuid, app.id),
            ],
            cli_options.is_some_and(|options| options.hdr.is_some()),
        );
        if self.sdr_once {
            settings.hdr = false;
        }
        let input_only = input_only_launch(audio_only, app.role(small));
        if input_only {
            input_only_settings(&mut settings);
        }
        if small {
            small_stream(&mut settings);
        }
        if second_screen::this_process() {
            second_screen::stream_settings(&mut settings);
        }
        self.apply_split_side(host_id, &mut settings);
        if let Some(direction) = audio_only {
            audio_only_settings(&mut settings, direction);
        }
        // Both kinds leave the controllers to another stream or to none: nothing the player chose.
        if audio_only.is_some() || second_screen::this_process() {
            controllers_from = ControllersFrom::StreamKind;
        }
        // Before the renderer may be made again for this stream: a launch that cannot go out makes none.
        // The demo library has no identity: its launch goes as far as the checks.
        let identity = self.hosts.identity().cloned();
        if identity.is_none() && !cfg!(feature = "demo-library") {
            self.start_failed(
                (host_id, app_id, resume, kind),
                Some(app.name.clone()),
                None,
                tr("This device’s pairing key is not ready yet. Try again in a moment.").to_owned(),
            );
            return;
        }
        let Some(info) = self.hosts.get(host_id).and_then(|host| host.info.clone()) else {
            self.pending_client_commands = None;
            self.launcher.message(
                tr("The PC is offline"),
                tr("Nightjar has not reached this PC yet."),
            );
            return;
        };
        // Effective VRR state for this launch: under Gamescope or KMS Nightjar always presents
        // fullscreen regardless of `window_mode`; mic-only and small input-only have no VRR video.
        #[cfg(target_os = "linux")]
        crate::startup::refresh_linux_vrr_support(self.window, &mut self.launcher);
        #[cfg(target_os = "macos")]
        crate::startup::refresh_mac_vrr_support(self.window, &mut self.launcher);
        let fullscreen_like = settings.window_mode != config::WindowMode::Windowed
            || handheld::gamescope()
            || kms::active();
        let (vrr_for_recovery, vrr_for_launch) = Self::vrr_launch_flags(
            small,
            audio_only.is_some(),
            &settings,
            self.launcher.tearing_supported,
            fullscreen_like,
        );
        // Opt-in SteamOS BenQ GR10 pre-stream dock VRR recovery runs off the UI thread before
        // presentation probing and host launch; zero side effects when disabled or off Linux.
        if cfg!(target_os = "linux")
            && settings.steamos_dock_vrr_recovery
            && vrr_for_recovery
            && !self.dock_vrr_checked
        {
            eprintln!("nightjar: running opt-in BenQ GR10 dock VRR preflight off the UI thread");
            let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
            self.probe = Some(LaunchProbe::start(
                ProbeWork::DockVrrRecovery {
                    enabled: settings.steamos_dock_vrr_recovery,
                    vrr_active: vrr_for_recovery,
                    cancel,
                },
                media::DeviceRef::of_device(self.renderer_device()),
                Some((host_id, app_id, resume, kind)),
                app.name.clone(),
                Hardware::None,
                self.waker.clone(),
            ));
            return;
        }
        // Non-blocking SteamOS Gamescope Performance Overlay VRR check: warns clearly if level 0
        // is detected while VRR is genuinely enabled on this display, clearing any stale warning
        // if VRR is inactive.
        if Self::sync_vrr_overlay_note(
            &mut self.steamos_vrr_overlay_note,
            vrr_for_launch,
            stream::steamos_vrr::overlay_warning::live_vrr_overlay_warning,
        ) {
            eprintln!(
                "nightjar: steamos: Steam Performance Overlay is off with VRR enabled; set it to level 1 or higher if Gamescope VRR pacing stalls"
            );
        }
        // The screen first: the renderer, the stream's rate and the decoder checks below follow it.
        #[cfg(windows)]
        if self.screen_hdr_waits(&settings, hdr_auto) {
            self.network_launch = Some((host_id, app_id, resume, kind));
            return;
        }
        self.gpu_failure = None;
        // Sharper colored text without the GPU renderer starts without it (`full_chroma::decide`), as
        // on a decoder without it; anything else that needs the renderer refuses the stream.
        self.kms_notes.clear();
        let plain_retry = self.full_chroma_off == Some(ChromaRetry::PlainProbe(host_id));
        if plain_retry {
            // Do not switch back to the GPU renderer and invalidate the new plane probe.
            settings.prefer_yuv444 = false;
        }
        // Split screen: the first side's start makes the renderer for what either side needs.
        self.switch_for_stream(&self.split_renderer_settings(&settings));
        // Linux and macOS (unix): check whether the SDL_GPU renderer is available for requested stream features.
        #[cfg(unix)]
        let (packed_without_gpu, kms_planes) = {
            // Straight to the display the GPU renderer could not be made: what needs it plays
            // without it and the start says so, instead of a refused stream.
            if kms::active()
                && self.gpu_failure.is_some()
                && sdl::renderer_name(self.renderer) != "gpu"
            {
                let renderer = self.renderer;
                for need in kms::without_gpu(&mut settings, |s| kms_planned(s, renderer)) {
                    eprintln!(
                        "nightjar: kms: {need} is off for this stream: the GPU renderer could not be made"
                    );
                    self.kms_notes
                        .push(trf(KMS_GPU_OFF, &[&tr(config::gpu_need_label(need))]));
                }
                self.gpu_failure = None;
            }
            // HDR and PyroWave say it in their own checks below, with what they found.
            // HDR and 10-bit pictures on video planes (KMS) need nothing of the renderer.
            let planes = kms_planned(&settings, self.renderer);
            let for_renderer = config::Settings {
                hdr: settings.hdr && !planes,
                sdr_10bit: settings.sdr_10bit && !planes,
                ..settings.clone()
            };
            match full_chroma::gpu_check(&for_renderer, |need| self.gpu_missing(need)) {
                Ok(true) => {
                    // Explicit OpenGL leaves 4:4:4 out. Probe the plain stream that will run.
                    (
                        true,
                        plain_planes(for_renderer, |s| kms_planned(s, self.renderer)),
                    )
                }
                Ok(false) => (false, planes),
                Err(advice) => {
                    let mode = stream::stream_mode(&settings, stream_display_of(self.window));
                    self.start_failed(
                        (host_id, app_id, resume, kind),
                        Some(app.name.clone()),
                        Some(mode),
                        advice,
                    );
                    return;
                }
            }
        };
        // Non-Unix platforms (Windows) use D3D11 directly rather than switching to SDL's GPU renderer.
        #[cfg(not(unix))]
        let (packed_without_gpu, kms_planes) = (false, false);
        self.hdr_note = None;
        // An iPhone or iPad without HDR of its own can still have a monitor with it.
        let monitor = ios_bridge::monitor::for_next_stream(ios_bridge::uikit_window(self.window));
        let monitor_hdr = monitor.is_some_and(|scene| scene.headroom() > 1.0)
            && sdl::swapchain_takes_hdr(self.renderer);
        let hdr_output = sdl::hdr_available(self.renderer)
            || monitor_hdr
            || (settings.hdr && kms_planes && kms_display_hdr(self.window));
        // The renderer's report stays when the window moves off a screen with HDR on.
        #[cfg(windows)]
        let hdr_output = hdr_output && (!settings.hdr || self.start_shows_hdr());
        #[cfg(windows)]
        let may_come = self.hdr_switch.refusal().is_none();
        #[cfg(not(windows))]
        let may_come = true;
        // The window's HDR report can come a moment after it is shown. The start waits for it
        // over the next frames and comes back here (`network_launch`), so the launcher keeps
        // drawing and Cancel works; at the wait's end it goes on with what the window reports.
        if !hdr_output
            && settings.hdr
            && !handheld::gamescope()
            && hdr_wait_goes_on(
                &mut self.hdr_wait,
                Instant::now(),
                may_come && sdl::window_hdr_may_come(self.renderer),
            )
        {
            self.network_launch = Some((host_id, app_id, resume, kind));
            return;
        }
        // A connected monitor's scene comes a moment after it is asked for (iOS 27): the start waits
        // for it the same way, to ask the PC for that monitor's size at once.
        if ios_bridge::monitor::may_come()
            && hdr_wait_goes_on(&mut self.hdr_wait, Instant::now(), true)
        {
            self.network_launch = Some((host_id, app_id, resume, kind));
            return;
        }
        self.hdr_wait = None;
        let gamescope = handheld::gamescope();
        let kms_auto = hdr_auto && kms::active();
        // Auto can outlive a TV or mode change. Also keep streams needing the shader renderer
        // playable on Apple TV, where only the plain Metal renderer presents HDR.
        let tv_sdr = cfg!(target_os = "tvos")
            && (hdr_auto || sdl::renderer_is(self.renderer, "gpu"));
        match handheld::hdr_stream(settings.hdr, hdr_output, gamescope, kms_auto || tv_sdr) {
            handheld::HdrStream::Refuse => {
                let why = sdl::output_decision().and_then(Result::err).map_or(
                    "the compositor reports no HDR for this window",
                    handheld::SdrReason::says,
                );
                let refusal = sdl::hdr_refusal(self.renderer);
                eprintln!(
                    "nightjar: HDR asked for, refused ({}): {why}{}",
                    refusal.case(),
                    self.screen_hdr_facts()
                );
                // No desktop with KMS to turn HDR on in.
                let advice = if kms::active() {
                    kms_no_hdr(kms_renderer_work(&settings), kms_planes)
                } else {
                    self.no_hdr_advice(refusal, why, hdr_auto)
                };
                self.output_refused(
                    (host_id, app_id, resume, kind),
                    app.name.clone(),
                    &settings,
                    tr("HDR output unavailable"),
                    &advice,
                    ui::Failure::NoHdr,
                );
                return;
            }
            handheld::HdrStream::SdrWithNote => {
                let why = sdl::output_decision()
                    .and_then(Result::err)
                    .map_or("no HDR output", handheld::SdrReason::says);
                eprintln!("nightjar: HDR asked for, streaming in SDR: {why}");
                settings.hdr = false;
                self.hdr_note = Some(if tv_sdr {
                    trf("HDR is off for this stream. {}", &[&tr("HDR output unavailable")])
                } else if gamescope {
                    tr(HDR_OFF_NOTE).to_owned()
                } else {
                    let why = kms_no_hdr(kms_renderer_work(&settings), kms_planes);
                    trf("HDR is off for this stream. {}", &[&why])
                });
            }
            handheld::HdrStream::Hdr | handheld::HdrStream::Sdr => {}
        }
        let mut gpu_decoder = None;
        self.pyrowave_note = None;
        // The renderer's device, when a PyroWave decoder needs it: the Mac check below probes the
        // plane shader on it too, so a shader that does not build falls back before the stream.
        let gpu_device = if settings.codec.is_pyrowave() {
            self.gpu_device()
        } else {
            None
        };
        // A Mac decodes on the processor where the GPU decoder cannot run, and says why.
        // iOS uses the CPU PyroWave decoder directly (no Vulkan/MoltenVK compute SDK on iOS).
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        if settings.codec.is_pyrowave() && settings.pyrowave_decoder == config::PyroWaveDecoder::Gpu
        {
            eprintln!("nightjar: PyroWave decodes on the processor on iOS");
            settings.pyrowave_decoder = config::PyroWaveDecoder::Cpu;
        }
        #[cfg(target_os = "macos")]
        if settings.codec.is_pyrowave() && settings.pyrowave_decoder == config::PyroWaveDecoder::Gpu
        {
            let device = gpu_device.map_or(std::ptr::null_mut(), |device| device.0);
            if let stream::pyrowave_mode::MacChoice::Cpu(reason) =
                stream::pyrowave_mode::this_mac(settings.pyrowave_decoder, settings.hdr, device)
            {
                let reason = reason.unwrap_or_default();
                eprintln!("nightjar: PyroWave decodes on the processor: {reason}");
                self.pyrowave_note = Some(trf("PyroWave decodes on the processor: {}", &[&reason]));
                settings.pyrowave_decoder = config::PyroWaveDecoder::Cpu;
            }
        }
        if settings.codec.is_pyrowave() {
            let probed = stream::pyrowave_mode::availability(
                settings.pyrowave_decoder,
                || stream::pyrowave_gpu::probe(self.renderer, settings.hdr),
                || match gpu_device {
                    Some(device) => stream::pyrowave_mode::gpu_probe(device.0, settings.hdr),
                    None => Err(if cfg!(windows) {
                        "PyroWave GPU decoding needs the Direct3D 11 renderer"
                    } else {
                        "PyroWave GPU decoding needs the SDL GPU renderer"
                    }
                    .to_owned()),
                },
            );
            match (probed, settings.pyrowave_decoder) {
                (Ok(()), config::PyroWaveDecoder::Gpu) => gpu_decoder = gpu_device,
                (Ok(()), config::PyroWaveDecoder::Cpu) => {}
                (Err(reason), config::PyroWaveDecoder::Cpu) => {
                    let advice = self
                        .gpu_missing(strings::en("PyroWave"))
                        .map_or_else(|| format!("{reason}."), |why| format!("{reason}. {why}"));
                    self.output_refused(
                        (host_id, app_id, resume, kind),
                        app.name.clone(),
                        &settings,
                        tr("PyroWave output unavailable"),
                        &advice,
                        ui::Failure::Start,
                    );
                    return;
                }
                (Err(reason), config::PyroWaveDecoder::Gpu) => {
                    // The CPU decoder draws with the GPU renderer too: without it, switching would not help.
                    let advice = match self.gpu_missing(strings::en("PyroWave")) {
                        Some(why) => format!("{reason}. {why}"),
                        None => trf(
                            "{}. Choose another Video codec. To keep PyroWave, set PyroWave decoder to CPU in Settings › Debug.",
                            &[&reason],
                        ),
                    };
                    self.output_refused(
                        (host_id, app_id, resume, kind),
                        app.name.clone(),
                        &settings,
                        tr("PyroWave GPU decoding unavailable"),
                        &advice,
                        ui::Failure::Start,
                    );
                    return;
                }
            }
        }
        // Before the launch: a stream that cannot have sharper colored text starts without it,
        // instead of launching the game and being refused in the handshake.
        let refused_now = self.full_chroma_off == Some(ChromaRetry::HostRefused(host_id));
        let (hardware, size) = (self.hardware(&settings), (settings.width, settings.height));
        // It tries the codec's own 4:4:4 first: what this device decodes of it, and of the plain
        // formats, as a stream without packing has them. Offers follow what the decoder decodes
        // here, not what it is said to. The checks decode on a worker (`LaunchProbe`): a driver
        // reset inside a decoder call must not hold this frame, which draws the window and carries
        // Cancel and the deadline. Their results are kept per decoder and renderer device.
        let native = full_chroma::native_probe_settings(&settings);
        let color_wanted = stream::color_probe_formats(&native);
        let color_key = (hardware, color_wanted, false);
        let color_asked = !packed_without_gpu && stream::probes_color(&native);
        let base_wanted = stream::base_probe_formats(&native);
        let base_key = base_probe_key(hardware, base_wanted, kms_planes);
        let cached_color = self
            .color_probed
            .as_ref()
            .filter(|(key, _)| *key == color_key)
            .map(|(_, found)| found.clone());
        let cached_base = self
            .base_probed
            .as_ref()
            .filter(|entry| entry.key == base_key);
        // Keep the native check parallel with the first hardware probe. On later starts
        // narrow the candidates to the formats that probe actually decoded.
        #[cfg(target_os = "linux")]
        if let Some(formats) = native_probe_formats(
            input_only,
            &settings,
            info.trusted_codec_mode_support(),
            cached_base.map_or(base_wanted, |entry| entry.result.decodable),
        ) {
            stream::pipeline::check_native_ahead(
                settings.native_decoding,
                hardware,
                formats,
                || !kms_planes && self.dmabuf_import(),
            );
        }
        let color_missing = color_asked && cached_color.is_none();
        let base_missing = hardware != Hardware::None && cached_base.is_none();
        if color_missing || base_missing {
            self.decoder_probe(
                ProbeWork::ColorAndBase {
                    color: color_missing.then_some((color_key, color_wanted)),
                    base: base_missing.then_some((base_key, base_wanted)),
                    device: self.probe_device(),
                },
                hardware,
                (host_id, app_id, resume, kind),
                app.name.clone(),
            );
            return;
        }
        let color_decodable = if color_asked {
            cached_color.unwrap_or_default()
        } else {
            (0, String::new())
        };
        let plain_decodable = match hardware {
            Hardware::None => stream::color_probe::Base::software(),
            _ => peek_base_probe(&self.base_probed, base_key)
                .unwrap_or_else(stream::color_probe::Base::software),
        };
        // An update on either side since the PC refused full chroma: it is asked again. Written
        // before the packed check, whose answer the renewed record changes.
        let renewed = {
            let Some(host) = self.hosts.get_mut(host_id) else {
                return;
            };
            full_chroma::automatic(&settings)
                && full_chroma::renew(&mut host.record, VERSION, info.capabilities.host_version())
        };
        if renewed {
            self.save_hosts();
        }
        let known = full_chroma::Known {
            serverinfo_modes: info.packed444_modes,
            host_scm: info.trusted_codec_mode_support(),
            color_decodable: &color_decodable,
            hardware_decodable: plain_decodable.decodable,
            renderer_missing: packed_without_gpu,
        };
        // The packed check decodes too, and only some launches need it: the same decision says so
        // before the decode is started (`full_chroma::needs_device_modes`).
        let packed_cached = self
            .packed_probed
            .as_ref()
            .filter(|(device, _)| *device == hardware)
            .map(|(_, found)| found.clone());
        let packed_missing = packed_cached.is_none() && {
            let Some(host) = self.hosts.get(host_id) else {
                return;
            };
            full_chroma::needs_device_modes(&settings, &host.record, &known, refused_now)
        };
        if packed_missing {
            self.decoder_probe(
                ProbeWork::Packed { hardware },
                hardware,
                (host_id, app_id, resume, kind),
                app.name.clone(),
            );
            return;
        }
        let Some(host) = self.hosts.get_mut(host_id) else {
            self.pending_client_commands = None;
            return;
        };
        let chroma =
            full_chroma::decide(&mut settings, &mut host.record, &known, refused_now, || {
                if packed_without_gpu {
                    eprintln!("nightjar: full chroma: no GPU renderer for its shader pass");
                    return (0, None);
                }
                let modes = match packed_cached {
                    Some(Ok(modes)) => modes,
                    Some(Err(reason)) => {
                        eprintln!("nightjar: full chroma: no decoder passed the check: {reason}");
                        0
                    }
                    None => 0,
                };
                packed_modes_that_fit(hardware, modes, size)
            });
        if chroma.record_changed || renewed {
            self.save_hosts();
        }
        // The restart after a refusal decided without full chroma; the next start is a new one.
        if refused_now || plain_retry {
            self.full_chroma_off = None;
        }
        if !plain_retry {
            self.packed_note = chroma.note;
        }
        let packed_modes = chroma.modes;
        let without_444 = chroma.without_444;
        // If `full_chroma::decide` turned off packed 4:4:4 (for example, 1440p240 exceeding
        // decoder budget), re-evaluate renderer selection so macOS switches back from `"gpu"`
        // to `"metal"` and keeps zero-copy VideoToolbox (`macos_vt_direct`).
        if packed_modes == 0 && !settings.prefer_yuv444 {
            self.switch_for_stream(&self.split_renderer_settings(&settings));
        }
        let final_planes = kms_planned(&settings, self.renderer);
        // Automatic can return to OpenGL after losing 4:4:4. A GPU probe cannot tell
        // whether PRIME decodes HEVC on the final renderer, and conversely.
        if !plain_retry
            && packed_modes == 0
            && plane_probe_changed(base_key, final_planes)
            && kms::hevc_drm_prime()
        {
            let hardware = self.hardware(&settings);
            let key = base_probe_key(hardware, base_wanted, final_planes);
            self.full_chroma_off = Some(ChromaRetry::PlainProbe(host_id));
            self.decoder_probe(
                ProbeWork::ColorAndBase {
                    color: None,
                    base: Some((key, base_wanted)),
                    device: self.probe_device(),
                },
                hardware,
                (host_id, app_id, resume, kind),
                app.name.clone(),
            );
            return;
        }
        // Packed full chroma checks its own formats (`stream::packed444::decode_all`, drawn and
        // read back on this thread) and offers the plain ones whatever the decoder check found.
        let base_decodable = if packed_modes != 0 && hardware != Hardware::None {
            stream::color_probe::Base {
                decodable: 0,
                reason: String::new(),
                backends: Vec::new(),
            }
        } else {
            plain_decodable
        };
        let (Some(identity), Some(host)) = (identity, self.hosts.get(host_id)) else {
            self.pending_client_commands = None;
            return;
        };
        // All probe/guard early returns passed: consume any one-shot V4L2 base probe so the next
        // launch re-probes at most once while this launch proceeds with `base_decodable`.
        consume_non_sticky_base_probe(
            &mut self.base_probed,
            &mut self.base_probe_retried,
            base_key,
        );
        let display = stream_display_of(self.window);
        log_display(self.window, display);
        self.launcher.display = display;
        // SAFETY: a live window.
        self.launcher.fullscreen_modes =
            fullscreen_modes(unsafe { SDL_GetDisplayForWindow(self.window) });
        // Re-probe DRM connector VRR capability after any preflight dock recovery has completed;
        // do NOT let `steamos_dock_vrr_recovery` override a negative connector result for final
        // pacing if recovery was skipped, failed, or timed out.
        #[cfg(target_os = "linux")]
        crate::startup::refresh_linux_vrr_support(self.window, &mut self.launcher);
        #[cfg(target_os = "macos")]
        crate::startup::refresh_mac_vrr_support(self.window, &mut self.launcher);
        let client_commands = match self.pending_client_commands.take() {
            Some(run) => run,
            // The read-only second screen belongs to the first stream.
            None if self.store.is_read_only() || cfg!(feature = "demo-library") => {
                Default::default()
            }
            None => {
                let game_has = host
                    .record
                    .app_settings(&app.uuid, app.id)
                    .is_some_and(|overrides| overrides.has_client_command_layer());
                let pc_has = host
                    .record
                    .settings
                    .as_ref()
                    .is_some_and(|overrides| overrides.has_client_command_layer());
                let commands = nightjar_policy::client_commands::Commands {
                    start: settings.client_command_start.clone(),
                    end: settings.client_command_end.clone(),
                    wait: settings.client_command_wait,
                };
                let layer = nightjar_policy::client_commands::layer_with_commands(game_has, pc_has);
                let current = self.streaming.as_ref().map(|(s, _)| &s.plan);
                let other = self
                    .split
                    .as_ref()
                    .and_then(|split| split.other())
                    .map(|s| &s.plan);
                let previous = split::other_side_plan(self.split.as_ref(), current, other)
                    .map(|plan| &plan.client_commands);
                client_commands_for_launch(
                    previous,
                    commands,
                    layer,
                    self.store.dir().to_path_buf(),
                )
            }
        };
        let (pacing, vrr) = stream::present::pacing_for(
            &settings,
            self.launcher.tearing_supported,
            packed_modes != 0,
        );
        let pads = split::connecting_pads(self.split.as_ref(), &self.pads);
        // Once for the stream: its start, automatic bitrate and the Control Center keep to it.
        let bitrate_limit_kbps = self.launcher.profiles.bitrate_limit(
            self.launcher
                .network
                .kind(&self.launcher.profiles.home_wifi),
            &settings,
        );
        // Joining what runs leaves it where the player who runs it has it.
        let launch_monitor = nightjar_policy::launch_monitor::sent(
            host.record
                .launch_monitor
                .as_deref()
                .filter(|_| kind != LaunchKind::JoinRunning),
            host.native.launch_monitors.list.as_deref(),
            nightjar_policy::launch_monitor::Ask {
                app_id: app.id as u32,
                host_display: settings.host_display.into(),
                virtual_display: settings.virtual_display,
            },
        )
        .map(str::to_owned);
        if launch_monitor.is_none() && host.record.launch_monitor.is_some() {
            eprintln!(
                "nightjar: the stream starts on the PC's own monitor: the picked one is not offered for it"
            );
        }
        let plan = LaunchPlan {
            host_id,
            profile_id,
            record: host.connect_record(),
            host_name: host.display_name().to_owned(),
            info,
            native: host.native.capabilities.clone(),
            app,
            listed,
            resume,
            launch_monitor,
            reconnecting: false,
            pyrowave_fallback_shown: false,
            negotiated_packet_size: 0,
            join: kind == LaunchKind::JoinRunning,
            joined: kind == LaunchKind::JoinRunning,
            small_stream_input_only: small,
            above_pad: false,
            audio_only,
            settings: settings.clone(),
            identity,
            display,
            hardware,
            // Both decoders' device: D3D11VA's (`hardware`) and PyroWave's (`gpu_decoder`).
            device: media::DeviceRef::of_device(self.renderer_device()),
            dmabuf: self.dmabuf_import(),
            kms_planes: final_planes,
            metal_renderer: sdl::renderer_is(self.renderer, "metal"),
            gpu_renderer: sdl::renderer_is(self.renderer, "gpu"),
            gpu_decoder,
            packed_modes,
            without_444,
            color_decodable,
            base_decodable,
            pacing,
            vrr,
            gamepad_mask: pads.launch_mask(&settings),
            launch_controllers: pads.launch_snapshot(&settings),
            controllers_from,
            network: self.launcher.network.clone(),
            pace: host.record.pace.clone(),
            host_link_mbps: host
                .info
                .as_ref()
                .map_or(0, |info| info.pyrowave_host_link_mbps),
            bitrate_limit_kbps,
            microphone_muted: self.kept.muted,
            recovery: None,
            video_shown: false,
            confirm_replace: false,
            pause_and_play: None,
            display_luminance: self
                .current_hdr_calibration()
                .map(nightjar_policy::hdr_calibration::to_display_luminance)
                .or_else(|| sdl::launch_luminance(self.renderer)),
            hdr_calibration: self.current_hdr_calibration(),
            color_lut_store: self.launcher.color_lut_store.clone(),
            lut_assets_dir: self.store.color_luts_dir(),
            display_id: self.launcher.current_display_id.clone(),
            display_name: self.launcher.current_display_name.clone(),
            bitrate_before_manual: None,
            start_or_resume: kind == LaunchKind::Stream
                && self.split.as_ref().is_some_and(|s| s.is_starting()),
            resume_bitrate_kbps: None,
            resume_quality: None,
            client_commands,
            usb: self.usb.along(&settings, self.launcher.usb.once(host_id)),
        };
        let names = pads.connected_names();
        eprintln!(
            "nightjar: {}",
            controllers_line(
                &plan.settings,
                &plan.controllers_from,
                &names,
                plan.gamepad_mask
            )
        );
        // Warm the asynchronous AI-enhancement probe while connecting so Frame 1 never stalls.
        #[cfg(windows)]
        if plan.settings.upscaling == config::Upscaling::Ai {
            let _ = stream::enhance::settings_probe(self.renderer_device());
        }
        // A stream that just ended may still be stopping: this launch's first request waits for it.
        let stopping = self.take_stopping();
        self.begin_attempt(plan, stopping);
    }
}

/// The command run a launch uses: a split screen side with the same layer and command text shares
/// the other side's run; every other start has its own.
fn client_commands_for_launch(
    previous: Option<&Arc<nightjar_desktop_media::client_commands::ClientCommandSide>>,
    commands: nightjar_policy::client_commands::Commands,
    layer: nightjar_policy::client_commands::Layer,
    config_dir: std::path::PathBuf,
) -> Arc<nightjar_desktop_media::client_commands::ClientCommandSide> {
    if let Some(previous) = previous.filter(|run| run.same_commands(&commands, layer)) {
        return Arc::new(previous.shared_from());
    }
    Arc::new(
        nightjar_desktop_media::client_commands::ClientCommandSide::new(
            nightjar_desktop_media::client_commands::ClientCommandRun::new(
                commands,
                layer,
                config_dir,
            ),
        ),
    )
}

/// The microphone-only screen's title. An unavailable microphone says so rather than "muted";
/// `busy`: the PC plays another device's microphone for now.
pub(crate) fn mic_only_title(muted: bool, unavailable: bool, busy: bool) -> &'static str {
    if unavailable {
        strings::en("Microphone unavailable")
    } else if muted {
        strings::en("Microphone muted")
    } else if busy {
        strings::en("Microphone in use on another device")
    } else {
        strings::en("Microphone on")
    }
}

/// Resolves the [`nightjar_core::http::App`] for a `JoinRunning` launch without stalling on
/// or failing when the host's app list has not been loaded yet (such as `--second-screen-join`,
/// where the PC reports no running game to the second screen process).
pub(crate) fn join_running_target(
    host: &hosts::Host,
    app_id: i32,
    cli_app: Option<&str>,
) -> nightjar_core::http::App {
    if let LaunchApp::Ready(app) = launch_target(host, app_id, true) {
        return app;
    }
    let mut app = crate::hosts_model::running_app_unlisted(&host.ui_view(), app_id);
    let running_uuid = host
        .info
        .as_ref()
        .and_then(|i| i.current_game_uuid.as_ref());
    if running_uuid.is_none()
        && let Some(uuid) = cli_app.filter(|candidate| {
            host.record.app_settings(candidate, app_id).is_some()
                || host.record.game_maps(candidate, app_id).is_some()
        })
    {
        app.uuid = uuid.to_owned();
    }
    app
}

/// The app an audio-only session stands for in the stream's title and logs.
pub(crate) fn audio_only_app(direction: stream::AudioOnly) -> nightjar_core::http::App {
    nightjar_core::http::App {
        name: match direction {
            stream::AudioOnly::Microphone => tr("Microphone only"),
            stream::AudioOnly::Speakers => tr("Speakers only"),
        }
        .to_owned(),
        id: AUDIO_ONLY_APP_ID,
        hdr_supported: false,
        uuid: String::new(),
        host_index: None,
        art_version: String::new(),
        control: nightjar_core::http::AppControl::None,
        monitor_resume: false,
    }
}

pub(crate) use crate::app_types::{ControllersFrom, controllers_line, hdr_is_auto};
#[cfg(test)]
pub(crate) use crate::app_types::{ControllersOffNotice, controllers_notice};

/// The card's text for a start this device cannot show. Only its first sentence stands on the card,
/// the rest under Details (`error_details::split`): for HDR that is the reason.
pub(crate) fn refusal_text(what: &str, advice: &str, failure: ui::Failure) -> String {
    match failure {
        ui::Failure::NoHdr => format!("{advice}\n\n{what}"),
        _ => format!("{what}\n\n{advice}"),
    }
}

/// Why no read of the list a launch waits for could start: the PC was removed, or this device's
/// key is still being made.
pub(crate) fn unreadable_list(hosts: &Hosts, host: u64) -> &'static str {
    if hosts.get(host).is_none() {
        tr("This PC is no longer in your list.")
    } else {
        tr("This device’s pairing key is not ready yet. Try again in a moment.")
    }
}

/// Keep pairing blockers recognizable by the launch card, even when it was the
/// app list that first reported them. Other failures keep the context of the read.
pub(crate) fn list_failure(reason: &str) -> String {
    let reason = tr(reason);
    if reason == tr("This PC is not paired.") || reason == tr(hosts::ANOTHER_PC_ANSWERS) {
        reason.to_owned()
    } else {
        trf("The app list could not be loaded. {}", &[&reason])
    }
}

#[cfg(test)]
mod client_commands_tests {
    use super::*;
    use nightjar_policy::client_commands::{Commands, Layer};

    #[test]
    fn split_sides_share_commands_only_when_layer_and_text_match() {
        let dir = std::path::PathBuf::from("commands");
        let commands = Commands {
            start: "start".into(),
            end: "end".into(),
            wait: false,
        };
        let first = client_commands_for_launch(None, commands.clone(), Layer::All, dir.clone());
        let same =
            client_commands_for_launch(Some(&first), commands.clone(), Layer::All, dir.clone());
        assert!(first.shares_run_with(&same));
        let waits = client_commands_for_launch(
            Some(&first),
            Commands {
                wait: true,
                ..commands.clone()
            },
            Layer::All,
            dir.clone(),
        );
        assert!(first.shares_run_with(&waits), "wait only changes the start");
        for (commands, layer) in [
            (commands.clone(), Layer::Pc),
            (
                Commands {
                    start: "other".into(),
                    ..commands.clone()
                },
                Layer::All,
            ),
            (
                Commands {
                    end: "other".into(),
                    ..commands.clone()
                },
                Layer::All,
            ),
        ] {
            let other = client_commands_for_launch(Some(&first), commands, layer, dir.clone());
            assert!(!first.shares_run_with(&other));
        }
    }
}
