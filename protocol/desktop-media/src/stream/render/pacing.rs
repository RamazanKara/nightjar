//! VRR pacing, fractional V-Sync hold, scan-line wait, and LFC/warp repeats.

use nightjar_policy::slower_games::{self, PicturePath};

use super::super::*;
use super::pump::{exclusive_fullscreen, refresh_period_us};

#[cfg(target_os = "linux")]
const MSG_GAMESCOPE_LEFT_FIFO: &str =
    en("Gamescope was holding frames back, so V-Sync now shows the newest frame at each refresh.");

/// KMS can commit a different rate at the same resolution. Keep SDL's original display
/// (including its distinction between an unknown rate and an actual 60 Hz) for fallback.
fn scanout_display(desktop: Display, kms_hz: Option<f32>) -> Display {
    match kms_hz.filter(|hz| hz.is_finite() && *hz >= 1.0) {
        Some(refresh_hz) => Display {
            refresh_hz,
            refresh_reported: true,
            ..desktop
        },
        None => desktop,
    }
}

/// Whether nothing composes the stream's pictures: Windows' exclusive fullscreen, and straight to the
/// display (KMS), on a video plane or drawn by the renderer.
fn uncomposed(renderer: *mut SDL_Renderer) -> bool {
    crate::kms::active()
        || present::uncomposed_fullscreen(exclusive_fullscreen(renderer), cfg!(windows))
}

/// What this display needs of a game slower than the stream, by the pacing in force.
pub(in crate::stream) fn slower_games(
    pacing: PacingMode,
    frame_pacing: config::FramePacing,
) -> SlowerGames {
    #[cfg(windows)]
    let path = PicturePath::Windows;
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    let path = PicturePath::Apple;
    #[cfg(target_os = "linux")]
    let path = if crate::kms::active() {
        PicturePath::Kms
    } else if crate::sdl::video_driver_is("wayland") {
        PicturePath::Wayland
    } else {
        PicturePath::X11
    };
    let waits = pacing == PacingMode::Vsync;
    slower_games::slower_games(path, frame_pacing.into(), waits)
}

impl Streaming {
    /// Tells the PC when the pacing changed and with it what a slower game needs: the display
    /// check may find that this display doesn't follow the pictures, or does so again.
    pub(super) fn tell_slower_games(&mut self) {
        let slower_games = slower_games(self.pacer.mode, self.settings.frame_pacing);
        if self.facts.host_timing
            && slower_games != self.slower_games
            && self
                .session
                .send(ClientMessage::HostTimingRequest(HostTimingRequest {
                    enabled: true,
                    slower_games,
                }))
                .is_ok()
        {
            self.slower_games = slower_games;
        }
    }

    pub(in crate::stream) fn active_display(&self) -> Display {
        #[cfg(target_os = "linux")]
        let kms_hz = self
            .kms
            .as_ref()
            .and_then(kms_scanout::Scanout::mode_refresh_hz);
        #[cfg(not(target_os = "linux"))]
        let kms_hz = None;
        scanout_display(self.plan.display, kms_hz)
    }

    pub(in crate::stream) fn active_refresh_hz(&self) -> f32 {
        self.active_display().refresh_hz
    }

    /// Refreshes each V-Sync picture is held for (fractional V-Sync,
    /// `nightjar_policy::vsync::refreshes_per_frame`): the multiple the display's refresh is of the
    /// stream's rate, with the setting on, frame generation not filling them, V-Sync pacing and VRR
    /// not actively driving the display (when VRR falls back to V-Sync on a fixed-refresh or windowed
    /// display, fractional V-Sync engages). The stream holds each picture itself (`hold_for_turn`), whatever the swap chain's
    /// sync interval.
    pub(super) fn vsync_refreshes(&mut self) -> u32 {
        let Some(refresh_hz) = self.active_display().reported_refresh_hz() else {
            return 1;
        };
        let fps = f64::from(self.shared.fps_millihz.load(Ordering::Relaxed)) / 1000.0;
        let vrr = present::fractional_vsync_stands_aside(
            self.plan.vrr,
            self.vrr.fell_back,
            self.pacer.mode,
            self.settings.frame_pacing,
        );
        // Respect the user's Fractional V-Sync setting directly (Recommended and Presets enable it
        // by default for Auto/Balanced/Smoothest, and the user can override it in Display & image).
        let refreshes = nightjar_policy::vsync::refreshes_per_frame(
            f64::from(refresh_hz),
            fps,
            vrr,
            self.settings.fractional_vsync,
        );
        if refreshes <= 1 {
            return refreshes;
        }
        // The refreshes between go to generated pictures: each of the stream's own is shown at the next
        // refresh, so none later than held for its turn.
        if self.frame_gen_takes_refreshes() {
            return 1;
        }
        match self.held_times() {
            phase::HeldTimes::Told => refreshes,
            // Wayland's feedback before its first answer was due: nothing to say yet.
            phase::HeldTimes::Unknown => 1,
            phase::HeldTimes::Untold => {
                if !std::mem::replace(&mut self.held_untimed_logged, true) {
                    eprintln!(
                        "nightjar: pacing: fractional V-Sync needs accurate display timing. Missing or mismatched refresh data, showing pictures at the next refresh"
                    );
                }
                1
            }
        }
    }

    /// The sync interval the renderer gets for `interval`, the pacing's. Balanced's grid hands over
    /// one picture a refresh: V-Sync's queue would keep a late one, and all after it, a refresh
    /// behind, so where it can, the display takes the newest picture instead (`sdl::shows_newest`).
    /// So it does while frame generation fills the refreshes (`frame_gen_wants_newest`).
    /// Under gamescope a V-Sync stream whose presents were found held in gamescope's FIFO queue asks
    /// for MAILBOX with V-Sync off (`watch_gamescope_fifo`, Nightjar #181), and the other modes take
    /// IMMEDIATE again (`present::prefers_immediate`). Elsewhere, and until then, it is `interval`.
    #[cfg(target_os = "linux")]
    pub(super) fn linux_interval(&self, renderer: *mut SDL_Renderer, interval: i32) -> i32 {
        let newest = (self.pacer.host_grid() || self.frame_gen_wants_newest())
            && crate::sdl::shows_newest(renderer);
        if newest {
            crate::sdl::prefer_mailbox(renderer);
            return 0;
        }
        let gamescope = crate::handheld::gamescope();
        if !gamescope {
            return interval;
        }
        if self.gamescope_fifo.mailbox()
            && present::gamescope_fifo_watched(
                self.pacer.mode,
                self.pacer.in_order(),
                gamescope,
                crate::sdl::renderer_is(renderer, "gpu"),
            )
        {
            crate::sdl::prefer_mailbox(renderer);
            return 0;
        }
        self.prefer_immediate_under_gamescope(renderer);
        interval
    }

    #[cfg(target_os = "linux")]
    fn prefer_immediate_under_gamescope(&self, renderer: *mut SDL_Renderer) {
        crate::sdl::prefer_immediate(
            renderer,
            present::prefers_immediate(
                self.vrr.display_vrr(),
                crate::sdl::video_driver() == "wayland",
                true,
            ),
        );
    }

    /// Takes the window out of tearing once the compositor threw a clear share of the tearing pictures
    /// away (`present::TearingWatch`), for as long as a stream lives in it (`sdl::leave_tearing`):
    /// going back to find out would lose pictures again. The log says what came of it.
    #[cfg(target_os = "linux")]
    pub(super) fn leave_tearing(&mut self, renderer: *mut SDL_Renderer) {
        let Some(loss) = self.glass.take_tearing_loss() else {
            return;
        };
        // Only a tearing present is refused like that, and gamescope has its own rules.
        if !crate::sdl::tears(renderer) || crate::handheld::gamescope() {
            return;
        }
        let left = crate::sdl::leave_tearing(renderer, || self.sync_vrr(renderer, true));
        // The watch goes on, so the next finding tries again; one line says that it had to.
        if !left && std::mem::replace(&mut self.glass.still_tears_said, true) {
            return;
        }
        eprintln!(
            "nightjar: presentation: the compositor never showed {} of {} pictures presented with tearing, {} (present mode {})",
            loss.lost,
            loss.pictures,
            if left {
                "so the stream goes on without tearing"
            } else {
                "and the renderer could not leave tearing"
            },
            crate::sdl::present_mode_name(crate::sdl::present_mode(renderer))
        );
    }

    /// Reads a shown picture's present, issued at `issued_us` and back at `returned_us` with
    /// `replaced` pacer drops and monotonic `total_replaced` (`Shared::counters.replaced`), for
    /// gamescope's FIFO queue holding the stream back (`present::FifoWatch`, Nightjar #181). Once
    /// it does, the stream asks for MAILBOX; if the presents then stop waiting it keeps it and
    /// tells the player, and if they still wait (gamescope's frame limit keeps its FIFO) it goes
    /// back to FIFO. Only V-Sync streams under gamescope on the GPU renderer are read.
    #[cfg(target_os = "linux")]
    pub(super) fn watch_gamescope_fifo(
        &mut self,
        renderer: *mut SDL_Renderer,
        issued_us: u64,
        returned_us: u64,
        replaced: u32,
        total_replaced: u64,
    ) {
        let gamescope = crate::handheld::gamescope();
        if !gamescope
            || self.pacer.host_grid()
            || self.gamescope_fifo.settled()
            || !present::gamescope_fifo_watched(
                self.pacer.mode,
                self.pacer.in_order(),
                gamescope,
                crate::sdl::renderer_is(renderer, "gpu"),
            )
        {
            return;
        }
        let refresh_us = (1_000_000.0 / self.plan.display.refresh_hz.max(1.0)) as u64;
        let Some(step) = self.gamescope_fifo.presented_with_total_replaced(
            returned_us,
            returned_us.saturating_sub(issued_us),
            refresh_us,
            replaced,
            total_replaced,
        ) else {
            return;
        };
        // The watch counts afresh while the device is going away.
        if crate::render_device::event_pending() || self.plan.device.is_removed() {
            return;
        }
        match step {
            present::FifoStep::Leave => {
                crate::sdl::prefer_mailbox(renderer);
                // SAFETY: the live renderer belongs to the presenting thread.
                if unsafe { SDL_SetRenderVSync(renderer, 0) } {
                    self.gamescope_fifo.asked();
                    eprintln!(
                        "nightjar: gamescope: presents kept waiting over a refresh and a half while pictures were replaced; V-Sync asks for Mailbox (present mode {})",
                        crate::sdl::present_mode_name(crate::sdl::present_mode(renderer))
                    );
                } else {
                    eprintln!(
                        "nightjar: gamescope: presents keep waiting over a refresh and a half while pictures are replaced, but V-Sync could not ask for Mailbox, so it stays on FIFO: {}",
                        crate::sdl::error()
                    );
                    self.prefer_immediate_under_gamescope(renderer);
                    self.gamescope_fifo.stay();
                }
            }
            present::FifoStep::Left => {
                eprintln!(
                    "nightjar: gamescope: presents stopped waiting on Mailbox; V-Sync stays on it"
                );
                self.show_toast(tr(MSG_GAMESCOPE_LEFT_FIFO));
            }
            present::FifoStep::Held => {
                self.prefer_immediate_under_gamescope(renderer);
                // SAFETY: the live renderer belongs to the presenting thread.
                let set = unsafe { SDL_SetRenderVSync(renderer, self.vrr.interval) };
                eprintln!(
                    "nightjar: gamescope: presents still wait on Mailbox, so gamescope keeps its FIFO (its frame limit); V-Sync is back on FIFO (sync interval {}{})",
                    self.vrr.interval,
                    if set {
                        String::new()
                    } else {
                        format!(", not set: {}", crate::sdl::error())
                    }
                );
            }
        }
    }

    /// Whether this display tells when it showed a picture, which fractional V-Sync's turns count
    /// from: Windows' swap chain statistics while they can be read, a KMS commit, or Wayland's
    /// presentation feedback with times in the last second.
    fn held_times(&self) -> phase::HeldTimes {
        #[cfg(windows)]
        {
            self.held_stats.times(session::now_us())
        }
        #[cfg(target_os = "linux")]
        {
            if self.kms_engaged() {
                phase::HeldTimes::Told
            } else {
                self.glass.times(session::now_us())
            }
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            phase::HeldTimes::Untold
        }
    }

    /// How long before its refresh a picture has to be ready here (`present::path_deadline_us`), or
    /// what `NIGHTJAR_PRESENT_DEADLINE_US` sets.
    pub(super) fn deadline_us(&self, renderer: *mut SDL_Renderer, refresh_hz: f32) -> i64 {
        #[cfg(target_os = "linux")]
        let commit_us = self
            .kms
            .as_ref()
            .and_then(kms_scanout::Scanout::commit_margin_us);
        #[cfg(not(target_os = "linux"))]
        let commit_us = None;
        self.present_deadline_us.unwrap_or_else(|| {
            let usual_us = present::path_deadline_us(uncomposed(renderer), commit_us, refresh_hz);
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            let usual_us = self.one_waiting.deadline_us(usual_us, refresh_hz);
            usual_us
        })
    }

    /// The deadline a held picture's turn must make: the desktop's, or 2 ms in Windows' exclusive
    /// fullscreen, which nothing composes (`NIGHTJAR_HELD_MARGIN_US` sets this base for a
    /// measurement). It only says which turn a picture that comes late takes: the present itself
    /// goes out just after the refresh that opens the turn, and the phase report aims the host's
    /// frames at that present lead (`phase::held_present_lead_us`), not at this deadline. With Frame
    /// Warp the hold comes before the draw, so the draw's recent time is added
    /// (`present::held_margin_us`).
    fn held_margin_us(&self, renderer: *mut SDL_Renderer) -> u64 {
        let refresh_hz = self.active_refresh_hz();
        #[cfg(target_os = "linux")]
        if self.kms_engaged() {
            return present::held_base_margin_us(self.held_margin_us, true, refresh_hz);
        }
        let base_us =
            present::held_base_margin_us(self.held_margin_us, uncomposed(renderer), refresh_hz);
        let draw_us = if self.frame_warp.is_some() {
            self.held_draw.p90_us()
        } else {
            None
        };
        present::held_margin_us(
            base_us,
            draw_us,
            (1e6 / f64::from(refresh_hz.max(1.0))) as u64,
        )
    }

    /// Fractional V-Sync: waits before the picture's present until the refresh that opens its turn
    /// comes (`phase::HeldAnchor::hold`), so the swap chain latches the flip into the turn; its
    /// margin (`held_margin_us`) is the desktop's deadline the turn must make, and its guard
    /// (`held_guard_us`) how long after the opening refresh the present goes out.
    pub(super) fn hold_for_turn(&mut self, renderer: *mut SDL_Renderer) {
        let held = self.vrr.held(self.pacer.mode);
        if held <= 1 {
            return;
        }
        let margin_us = self.held_margin_us(renderer);
        let refresh_hz = self.active_refresh_hz();
        let wait_us = if cfg!(windows) {
            // Without the statistics nothing is held: the next pictures show at the next refresh
            // and the phase report aims at it (`held_times`).
            let wait = phase::held_wait_us(
                renderer,
                refresh_hz,
                held,
                margin_us,
                self.held_guard_us,
                &mut self.held_anchor,
                &mut self.held_stats,
            );
            self.held_stats.read(wait.is_some(), session::now_us());
            wait.unwrap_or(0)
        } else {
            self.held_clock.hold(
                session::now_us(),
                held,
                (1e6 / f64::from(refresh_hz.max(1.0))) as u64,
                margin_us,
                self.held_guard_us,
            )
        };
        self.held_wait_us = Some(wait_us);
        if wait_us > 0 {
            // Kernel high-resolution timer sleep (no CPU busy-spin): fractional V-Sync still has
            // the rest of the opening refresh minus HELD_LATCH_GUARD_US to latch the flip.
            direct_motion::delay_ns(wait_us * 1000);
        }
    }

    /// Turns Tear-free VRR to sync interval 1 once the display check finds presents to an idle
    /// display that start no scan (`scan_sync::UNTRUSTED_MISSES`), or a stream of this run found
    /// that on the same display, and says so once (`present::VrrPacing::distrust_scan`).
    pub(super) fn distrust_scan_line(vrr: &mut present::VrrPacing, probe: &race_probe::RaceProbe) {
        let display = probe.display_id();
        let scan = vrr.sync == present::VrrSync::Scan;
        if !scan || vrr.sync_forced {
            return;
        }
        let check = probe.restart_check();
        let marked = display.is_some_and(scan_sync::untrusted);
        let distrust = scan_sync::distrusts(check.missed, marked, scan, vrr.sync_forced);
        if let (true, Some(display)) = (distrust.remember, display) {
            scan_sync::remember_untrusted(display);
        }
        if !distrust.turn || !vrr.distrust_scan() {
            return;
        }
        let why = if distrust.remember {
            format!(
                "{} of {} presents to an idle display started no scan within {} ms",
                check.missed,
                check.tested,
                scanline::RESTART_WINDOW_NS / 1_000_000
            )
        } else {
            "an earlier stream found presents to this display starting no scan".to_owned()
        };
        eprintln!(
            "nightjar: VRR: tear-free presents wait for the refresh (sync interval 1) from here on: {why}, so the scan line does not tell when the display shows a picture"
        );
    }

    /// Before a picture's present: what the display is doing goes to the keeper, and while the
    /// beam is in the picture's rows the present waits for it to leave the last one, so the picture
    /// is shown whole. That wait is for `VrrSync::Scan` and for Real VRR on a display the keeper
    /// repeats pictures for, where a scan under way is rare; a stream that shows pictures as they
    /// come tears instead, as it asked to. Returns whether the present goes out with sync interval 1
    /// instead (`scan_sync::scan_wait`): waiting for the scan and its landing would have run past
    /// the next picture's due time, and sync interval 1 shows this one whole at the next refresh.
    ///
    /// The beam alone says too little (`scan_sync`): `VrrSync::Scan` also waits for the present
    /// before this one to start its scan while that one is still on its way, and has the GPU
    /// finish the drawing of a picture that waits, so that its present is all that is left.
    pub(super) fn wait_out_scan(
        &mut self,
        renderer: *mut SDL_Renderer,
        due_us: Option<u64>,
    ) -> bool {
        // The tearing modes that present whole pictures; the beam race times its own presents.
        if !matches!(
            self.pacer.mode,
            PacingMode::Immediate | PacingMode::HostTimes
        ) {
            return false;
        }
        let keeping = self.keeper_on && self.keeper.is_some();
        let syncs = self.vrr.sync == present::VrrSync::Scan;
        if !syncs && !keeping {
            return false;
        }
        let Some(probe) = self.race_probe.as_ref() else {
            return false;
        };
        if !can_wait_out_scan(probe.verdict()) {
            return false;
        }
        let Some(beam) = probe.beam() else {
            return false;
        };
        let Some(mut sample) = probe.before() else {
            return false;
        };
        if let Some(keeper) = self.keeper.as_mut().filter(|_| keeping) {
            let seen = keeper.observe(
                session::now_us(),
                beam.since_scan_ns(&sample) / 1000,
                beam.row_of(&sample).is_some(),
                true,
            );
            if let Some(floor) = seen.floor_us {
                eprintln!(
                    "nightjar: VRR low frame rate: the panel refreshes by itself after {:.1} ms",
                    floor as f64 / 1e3
                );
            }
        }
        if !syncs && (self.pacer.mode != PacingMode::HostTimes || !self.repeats.by_stream()) {
            return false;
        }
        // The one before may be for the desktop's pointer and still wait to be on the screen.
        #[cfg(windows)]
        if self.pointer_goes_first() {
            return true;
        }
        // A picture that has to wait has its drawing finished meanwhile, bounded by the wait we
        // already owe (the rest of the active scan or a predecessor flip on its way) and the
        // remaining frame budget (`scan_sync::drawing_limit_ns`), so an integrated GPU whose draw
        // sits behind `DecodeBridge::wait_on_renderer()` never stalls past the scan or burns the
        // frame budget into unnecessary `ScanWait::Latch` sync-interval-1 presents. One that meets
        // an idle display (or is already going to latch) goes out without waiting here.
        if syncs && self.scan_settles {
            let flip_wait_ns = self
                .flip_on_its_way(&beam, &sample)
                .map(|since| scan_sync::LANDING_LIMIT_NS.saturating_sub(since));
            let budget_ns = due_us.map(|due| {
                scan_sync::wait_budget_ns(due, self.pacer.frame_us(), session::now_us())
            });
            let landing_ns = self
                .scan_tally
                .landing
                .median_ns()
                .unwrap_or(scan_sync::TEAR_LANDING_NS);
            let draw_limit_ns = scan_sync::drawing_limit_ns(
                beam.scan_left_ns(&sample),
                flip_wait_ns,
                budget_ns,
                landing_ns,
            );
            if draw_limit_ns > 0 {
                // SAFETY: the live renderer of this thread.
                match unsafe {
                    scan_sync::finish_drawing(
                        renderer,
                        Duration::from_nanos(draw_limit_ns),
                        &mut self.scan_query,
                    )
                } {
                    Some(took) => self.scan_tally.drawing.push(took.as_nanos() as u64),
                    None => self.scan_tally.undrawn += 1,
                }
                match self
                    .race_probe
                    .as_ref()
                    .and_then(race_probe::RaceProbe::before)
                {
                    Some(reading) => sample = reading,
                    None => return false,
                }
            }
        }
        if syncs {
            sample = self.wait_for_landing(&beam, sample);
        }
        // The next picture is taken to be due one frame after this one's. A wait whose landing
        // would pass that time would show this picture after the next one is due, which can then
        // replace it before it is shown; at a stream rate equal to the display's each picture
        // starts a scan a landing after the last one ends (`scan_sync::scan_wait`). Sync interval
        // 1 shows this picture whole at the next refresh instead, and the present returns there,
        // without a landing after it.
        if syncs && let (Some(left), Some(due)) = (beam.scan_left_ns(&sample), due_us) {
            let budget_ns =
                scan_sync::wait_budget_ns(due, self.pacer.frame_us(), session::now_us());
            let landing_ns = self
                .scan_tally
                .landing
                .median_ns()
                .unwrap_or(scan_sync::TEAR_LANDING_NS);
            if scan_sync::scan_wait(left, budget_ns, landing_ns) == scan_sync::ScanWait::Latch {
                return true;
            }
        }
        // Until the beam leaves the last row, reading it again after each sleep: at most one scan
        // plus `SCAN_WAIT_SLACK_NS`, since a reading can be wrong (`scan_sync::wait_out`).
        let begun = Instant::now();
        let probe = self.race_probe.as_ref();
        // A high-resolution timer sleep (0.5 ms granularity on Windows).
        let Some(waited) = scan_sync::wait_out(
            &beam,
            sample,
            || probe.and_then(race_probe::RaceProbe::before),
            direct_motion::delay_ns,
            || begun.elapsed().as_nanos() as u64,
        ) else {
            return false;
        };
        if waited.cut_short {
            self.scan_tally.cut_short += 1;
        }
        if waited.wrapped {
            self.scan_tally.wrapped += 1;
        }
        self.scan_waits.0 += 1;
        self.scan_waits.1 += waited.ns;
        false
    }

    /// How long ago the present before this one was issued (ns), while it is still on its way to a
    /// display that `sample` reads as idle (`scan_sync::on_its_way`); None once it has started its
    /// scan, or `scan_sync::LANDING_LIMIT_NS` after it.
    pub(in crate::stream) fn flip_on_its_way(
        &self,
        beam: &scanline::Beam,
        sample: &scanline::Sample,
    ) -> Option<u64> {
        let since_present_ns =
            session::now_us().saturating_sub(self.flip_guard.last_flip_us?) * 1000;
        let idle = beam.scan_left_ns(sample).is_none();
        (idle
            && since_present_ns < scan_sync::LANDING_LIMIT_NS
            && scan_sync::on_its_way(beam.since_scan_ns(sample), since_present_ns, beam.scan_ns))
        .then_some(since_present_ns)
    }

    /// The present before this one, seen from `sample` (a reading of the beam just now): timed if
    /// it has started its scan, and waited for while it is still on its way to an idling display,
    /// where a second present would land in the scan the first one starts
    /// (`scan_sync::on_its_way`). Returns the reading to go on with: of the scan that began, or
    /// the last one of a wait that saw none begin within `scan_sync::LANDING_LIMIT_NS` of that
    /// present.
    fn wait_for_landing(
        &mut self,
        beam: &scanline::Beam,
        sample: scanline::Sample,
    ) -> scanline::Sample {
        let latched_before = self.flip_guard.last_flip_latched;
        let Some(since_present_ns) = self.flip_on_its_way(beam, &sample) else {
            if let Some(last_us) = self.flip_guard.last_flip_us {
                let since_present_ns = session::now_us().saturating_sub(last_us) * 1000;
                let took = scan_sync::landing_ns(beam.since_scan_ns(&sample), since_present_ns);
                self.scan_tally.landing_measured(took, latched_before);
            }
            self.scan_tally.found_landed();
            return sample;
        };
        self.scan_tally.behind += 1;
        if !self.scan_settles || !self.scan_tally.waits() {
            return sample;
        }
        let Some(probe) = &self.race_probe else {
            return sample;
        };
        let (last, waited, landed) = scan_sync::wait_landing(
            beam,
            sample,
            Duration::from_nanos(scan_sync::LANDING_LIMIT_NS - since_present_ns),
            || probe.before(),
            direct_motion::delay_ns,
        );
        if landed {
            let took = scan_sync::landing_ns(beam.since_scan_ns(&last), since_present_ns + waited);
            self.scan_tally.landing_measured(took, latched_before);
        }
        if self.scan_tally.waited_for(waited, landed) {
            eprintln!(
                "nightjar: VRR: {} presents in a row started no scan within {} ms, the next {} do not wait for the one before",
                scan_sync::GIVE_UPS_IN_A_ROW,
                scan_sync::LANDING_LIMIT_NS / 1_000_000,
                scan_sync::REST_PRESENTS
            );
        }
        last
    }

    /// `VrrSync::Blank` on Windows: presents with tearing only when the display is in its vertical
    /// blank and the last present has left the queue, otherwise with sync interval 1. Until the scan
    /// line can be read no present tears, as upstream has it: unknown scanout authorises no tearing
    /// flip. Returns `Some(ok)` when it presented, or `None` to leave the present to the caller.
    pub(super) fn blank_present(
        &mut self,
        renderer: *mut SDL_Renderer,
        probe: bool,
    ) -> Option<bool> {
        if !cfg!(windows)
            || !probe
            || self.vrr.sync != present::VrrSync::Blank
            || !matches!(
                self.pacer.mode,
                PacingMode::Immediate | PacingMode::HostTimes
            )
        {
            return None;
        }
        let now = session::now_us();
        let since = self
            .flip_guard
            .last_flip_us
            .map(|last| now.saturating_sub(last));
        // The display's mode gives the period until the scan is calibrated.
        let period_us = self
            .race_probe
            .as_ref()
            .and_then(race_probe::RaceProbe::beam)
            .map_or_else(
                || refresh_period_us(self.plan.display.refresh_hz),
                |beam| beam.scan_ns / 1000,
            );
        let planned = present::planned_latch(since, period_us);
        let probe_ref = self.race_probe.as_ref();
        let latched = present::latch(
            planned,
            period_us,
            || {
                // SAFETY: the renderer is live on this thread.
                let (predecessor_known, statistics_valid, pending) =
                    unsafe { present::flip_statistics(renderer) };
                let mut observation = present::FlipObservation {
                    predecessor_known,
                    statistics_valid,
                    pending,
                    ..Default::default()
                };
                if statistics_valid && !pending {
                    let read_start = session::now_us();
                    let sample = probe_ref.and_then(race_probe::RaceProbe::before);
                    let read_end = session::now_us();
                    observation.raster_valid = sample.is_some();
                    observation.in_vertical_blank = sample.is_some_and(|sample| sample.vblank);
                    observation.raster_query_start_us = read_start;
                    observation.raster_query_end_us = read_end;
                }
                observation
            },
            session::now_us,
        );
        if planned {
            self.flip_guard.planned += 1;
        } else if latched {
            self.flip_guard.protected += 1;
        } else {
            self.flip_guard.tearing += 1;
        }
        // SAFETY: a live renderer.
        Some(unsafe { present::present_adaptive(renderer, latched) || SDL_RenderPresent(renderer) })
    }

    /// Balanced's grid: the display's refreshes and how long before one a picture has to be there,
    /// for the pictures accepted next (`Pacer::set_grid`).
    pub(super) fn sync_host_grid(&mut self, renderer: *mut SDL_Renderer) {
        let refresh_hz = self.active_refresh_hz();
        let deadline_us = self.deadline_us(renderer, refresh_hz);
        // The refresh grid itself: a hold of 1 never reads the anchor.
        if let Some((refresh_us, period_ns)) =
            self.display_timing(renderer, session::now_us(), refresh_hz, 1, false)
        {
            self.pacer
                .set_grid(present::refresh_grid(refresh_us, period_ns), deadline_us);
        }
    }

    /// Whether each present waits until the screen took the one before (`glass_turn`): on a Wayland
    /// desktop. gamescope has a queue of its own to keep short, tearing presents do not queue, the
    /// pacings that show every picture keep theirs, and Balanced on the refresh grid and generated
    /// pictures are timed to the refresh. V-Sync takes turns only while its pictures come fast enough
    /// to queue; under VRR they also tell when the screen refreshed (`even_refresh`).
    #[cfg(target_os = "linux")]
    pub(super) fn sync_turns(&mut self, renderer: *mut SDL_Renderer) {
        let refresh_us = refresh_period_us(self.active_refresh_hz());
        self.turns = self.on_wayland
            && self.glass.answers()
            && self.split.is_none()
            && (self.pacer).may_take_turns(self.glass.turn.as_fast_as(refresh_us))
            && !self.frame_gen_takes_refreshes()
            && !self.kms_engaged()
            && !crate::sdl::tears(renderer)
            && self.active_display().reported_refresh_hz().is_some()
            && self.glass.turn.at_a_time().is_some()
            && super::super::wl_scanout::env_on(super::super::glass_turn::GLASS_TURN_ENV);
        if self.turns && !std::mem::replace(&mut self.turns_said, true) {
            eprintln!("nightjar: pacing: each present waits until the screen took the last one");
        }
        self.pacer.set_turns(self.turns);
    }

    /// This side of a split screen presents no more, so it waits for no answer.
    pub fn steps_aside(&mut self) {
        #[cfg(target_os = "linux")]
        {
            self.turns = false;
            self.pacer.set_turns(false);
        }
    }

    /// Until when a present waits for that.
    #[cfg(target_os = "linux")]
    pub(in crate::stream) fn glass_turn_us(&self, now_us: u64) -> Option<u64> {
        let refresh_us = refresh_period_us(self.active_refresh_hz());
        (self.turns)
            .then(|| self.glass.turn.waits_until_us(refresh_us, now_us))
            .flatten()
    }

    /// When the next picture that already waits is due.
    pub(in crate::stream) fn next_picture_us(&self) -> Option<u64> {
        match (self.pacer.next_due(), self.skipped.due_us()) {
            (Some(due), Some(skipped)) => Some(due.min(skipped)),
            (due, skipped) => due.or(skipped),
        }
    }

    /// Turns the keeper on while the stream tears whole pictures onto a display the check found
    /// refreshing on present and whose scan it calibrated, and off otherwise (`lfc::Keeper`). A Mac
    /// display that follows the stream tells its range instead.
    pub(in crate::stream) fn sync_keeper(&mut self) {
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        self.sync_told_keeper();
        #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
        self.sync_scan_keeper();
    }

    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    fn sync_told_keeper(&mut self) {
        let range_us =
            (self.plan.vrr && self.repeats.runs_told(self.pacer.mode) && self.vrr.display_vrr())
                .then(|| self.follows.panel_us())
                .flatten();
        if let Some((scan_us, floor_us)) = range_us {
            self.keeper
                .get_or_insert_with(|| lfc::Keeper::new(scan_us))
                .set_range(scan_us, floor_us);
            if !self.keeper_on {
                eprintln!(
                    "nightjar: VRR low frame rate: the stream repeats pictures before the display does, which waits {:.1} ms",
                    floor_us as f64 / 1e3
                );
            }
        } else if let Some(keeper) = self.keeper.as_mut().filter(|_| self.keeper_on) {
            keeper.forget();
        }
        self.keeper_on = range_us.is_some();
    }

    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
    fn sync_scan_keeper(&mut self) {
        let scan_us = (self.vrr.lfc
            && self.repeats.runs(self.pacer.mode, self.vrr.sync)
            && self.vrr.display_vrr())
        .then(|| {
            self.race_probe
                .as_ref()
                .filter(|probe| probe.verdict().refreshes_on_present())
                .and_then(race_probe::RaceProbe::beam)
        })
        .flatten()
        .map(|beam| beam.scan_ns / 1000);
        match (scan_us, self.keeper.as_mut()) {
            (Some(scan_us), Some(keeper)) => keeper.set_scan_us(scan_us),
            (Some(scan_us), None) => self.keeper = Some(lfc::Keeper::new(scan_us)),
            (None, Some(keeper)) if self.keeper_on => keeper.forget(),
            (None, _) => {}
        }
        // A move drops the beam, but so does measuring the same display again.
        if let (Some(keeper), Some(probe)) = (self.keeper.as_mut(), self.race_probe.as_ref()) {
            keeper.on_monitor(probe.moves());
        }
        if scan_us.is_some() != self.keeper_on {
            self.keeper_on = scan_us.is_some();
            match scan_us {
                Some(scan_us) if self.repeats.by_stream() => eprintln!(
                    "nightjar: VRR low frame rate: the stream repeats pictures before the panel does (a scan takes {:.2} ms)",
                    scan_us as f64 / 1e3
                ),
                Some(_) => eprintln!(
                    "nightjar: VRR low frame rate: counting the pictures that meet a scan (NIGHTJAR_VRR_LFC=count), the display repeats pictures itself"
                ),
                None => {
                    eprintln!(
                        "nightjar: VRR low frame rate: off, the display's scan is not known or the pacing changed"
                    )
                }
            }
        }
    }

    /// When the held picture goes to a VRR panel again. Not with frame generation, whose pictures
    /// fill the same gaps, nor in split screen, where two streams share one present.
    fn lfc_due_us(&self, now_us: u64) -> Option<u64> {
        self.lfc_times_us(now_us).map(|(due, _)| due)
    }

    /// When the wait before that repeat looks at its time again (`lfc::Keeper::look_us`).
    pub(super) fn lfc_look_us(&self, now_us: u64) -> Option<u64> {
        self.lfc_times_us(now_us).map(|(_, look)| look)
    }

    fn lfc_times_us(&self, now_us: u64) -> Option<(u64, u64)> {
        if !self.keeper_on
            || !self.repeats.by_stream()
            || !self.first_frame
            || self.split.is_some()
            || self.frame_gen_takes_refreshes()
        {
            return None;
        }
        let keeper = self.keeper.as_ref()?;
        #[cfg(any(windows, target_os = "macos"))]
        let incoming = self.session.incoming_video_timestamp();
        #[cfg(not(any(windows, target_os = "macos")))]
        let incoming = None;
        let waiting = self.next_picture_us();
        let due = keeper.repeat_due_us(waiting, incoming, now_us)?;
        let look = match waiting {
            Some(_) => due,
            None => keeper.look_us(due, incoming, now_us),
        };
        Some((due, look))
    }

    /// Whether the held picture goes to the display again now, so a VRR panel does not refresh
    /// by itself into the next picture (`lfc::Keeper`). The scan line is read first: a scan under
    /// way, the panel's own or one that began late, is the refresh already.
    pub(super) fn lfc_repeat(&mut self, now: u64) -> bool {
        if !self.lfc_due_us(now).is_some_and(|due| now >= due) {
            return false;
        }
        // No scan line on a Mac: the present itself waits for a picture still being drawn
        // (`Follows::free_at`).
        if cfg!(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos"
        )) {
            return true;
        }
        let reading = self
            .race_probe
            .as_ref()
            .and_then(|probe| Some((probe.beam()?, probe.before()?)));
        let Some(keeper) = self.keeper.as_mut() else {
            return false;
        };
        let Some((beam, sample)) = reading else {
            // The scan line is gone: nothing says when the panel refreshes.
            keeper.forget();
            return false;
        };
        #[cfg(windows)]
        let read_us = session::now_us();
        let since_scan_us = beam.since_scan_ns(&sample) / 1000;
        let scanning = beam.row_of(&sample).is_some();
        let seen = keeper.observe(now, since_scan_us, scanning, false);
        if let Some(floor) = seen.floor_us {
            eprintln!(
                "nightjar: VRR low frame rate: the panel refreshes by itself after {:.1} ms",
                floor as f64 / 1e3
            );
        }
        if scanning {
            keeper.scan_under_way(now, since_scan_us);
            return false;
        }
        if seen.foreign {
            return false;
        }
        #[cfg(windows)]
        self.screen_times.before_repeat(
            read_us,
            crate::stream::screen_times::Reading::new(&beam, sample.line),
        );
        true
    }

    /// Whether Frame Warp shows the held picture again now, its shift having moved
    /// (`frame_warp::Repeat`): at most once a refresh, never into the refresh a picture that is
    /// waiting or expected is due for.
    pub(super) fn warp_repeat(&mut self, now: u64) -> bool {
        if self.frame_warp.is_none() {
            return false;
        }
        let next_picture_us = self.next_picture_us();
        let refresh_hz = self.active_refresh_hz();
        let timing = frame_warp::Timing {
            residual_shown: self
                .frame_gen
                .as_ref()
                .and_then(|own| own.residual_shown(now)),
            refresh_us: refresh_period_us(refresh_hz),
            vsync: self.pacer.mode == PacingMode::Vsync,
            next_picture_us,
        };
        let frame_us = self.pacer.frame_us();
        self.frame_warp.as_mut().is_some_and(|warp| {
            warp.set_refresh_hz(refresh_hz);
            warp.repeat_now(now, timing, frame_us)
        })
    }
}

/// Whether `wait_out_scan` may wait for a scan under way or finish drawing on `verdict`: only
/// while the display check is still measuring or confirmed VRR is on, never once it returned
/// `Verdict::Off(..)` (`Reason::Windowed`, `Reason::NoVrr`, etc.).
fn can_wait_out_scan(verdict: &scanline::Verdict) -> bool {
    matches!(
        verdict,
        scanline::Verdict::Checking | scanline::Verdict::On(..)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::scanline::{Beam, RaceCapability, Reason, Verdict};

    #[test]
    fn kms_mode_drives_the_frame_floor_holds_and_phase_until_sdl_takes_over() {
        let desktop = Display {
            width: 1920,
            height: 1080,
            refresh_hz: 144.0,
            refresh_reported: true,
        };
        let direct = scanout_display(desktop, Some(119.88));
        assert_eq!(direct.refresh_interval_us(), Some(8_341));
        let rate = direct.reported_refresh_hz().unwrap();
        let held = nightjar_policy::vsync::refreshes_per_frame(f64::from(rate), 59.94, false, true);
        assert_eq!(held, 2);
        #[cfg(target_os = "linux")]
        {
            let (_, period) =
                phase::glass_phase_timing(Some(100_000), None, 102_000, rate).unwrap();
            assert!(period.abs_diff(8_341_675) <= 1);
        }
        for invalid in [None, Some(0.0), Some(f32::NAN), Some(f32::INFINITY)] {
            let restored = scanout_display(desktop, invalid);
            assert_eq!(restored.reported_refresh_hz(), Some(144.0));
            assert_eq!(restored.refresh_interval_us(), Some(6_944));
        }
        let unknown = Display {
            refresh_reported: false,
            refresh_hz: 60.0,
            ..desktop
        };
        assert_eq!(
            scanout_display(unknown, Some(120.0)).reported_refresh_hz(),
            Some(120.0)
        );
        assert_eq!(scanout_display(unknown, None).reported_refresh_hz(), None);
    }

    #[test]
    fn wait_out_scan_skips_when_verdict_is_off_including_windowed() {
        let capability = RaceCapability {
            tearing: true,
            vrr: false,
            flip_inferred: false,
            scanline: true,
        };
        let beam = Beam {
            rows: 1440,
            blank_rows: 82,
            total_rows: 1522,
            scan_ns: 8_320_000,
            refresh_hz: 120.0,
            lines_per_ms: 183.0,
            vblank_fraction: 0.05,
            scans: 40,
            idle_from: 1600,
            longest_idle_ns: 0,
            idle_scans: 0,
        };
        assert!(can_wait_out_scan(&Verdict::Checking));
        assert!(can_wait_out_scan(&Verdict::On(
            beam,
            RaceCapability {
                vrr: true,
                flip_inferred: true,
                ..capability
            }
        )));
        for reason in [
            Reason::Windowed,
            Reason::NoVrr,
            Reason::NoRestart,
            Reason::NoIdle,
            Reason::RowsDiffer,
            Reason::NoScan,
            Reason::NoScanline,
            Reason::NoTearing,
            Reason::VrrNoScanline,
        ] {
            assert!(
                !can_wait_out_scan(&Verdict::Off(reason, capability)),
                "{reason:?}"
            );
        }
    }
}
