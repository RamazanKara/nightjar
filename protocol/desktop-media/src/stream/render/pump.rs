//! Picture pump, loop sleep calculation, alignment crop state, and KMS prepare helpers.

use super::super::*;
use super::unconfirmed_mode_toast;

/// The picture size a decoded frame's setup gives where the frame itself does not tell it (PyroWave,
/// packed 4:4:4): the logical size, which a packed frame's coded size is twice as wide as.
pub(super) fn setup_size(setup: &session::VideoSetup) -> (i32, i32) {
    if setup.logical_width > 0 && setup.logical_height > 0 {
        (setup.logical_width, setup.logical_height)
    } else {
        (setup.width, setup.height)
    }
}

/// One refresh of a display refreshing `refresh_hz` times a second, in microseconds.
pub(in crate::stream) fn refresh_period_us(refresh_hz: f32) -> u64 {
    (1_000_000.0 / refresh_hz.max(1.0)) as u64
}

/// How long after a size change is asked for a picture that fits both the old and the new size
/// plus alignment padding is still taken for the old one: AMD codes a 1920 and a 1904 wide AV1
/// stream both 1920 wide, and the PC's old pictures are on their way for a while.
const SWITCH_GRACE: Duration = Duration::from_secs(1);

/// The sizes a decoded picture may be of, to show it without an encoder's alignment padding
/// (`crop::visible_size`): the size last asked of the PC, the one the stream is at, and for
/// `SWITCH_GRACE` after a change the one before it.
pub(in crate::stream) struct StreamSizes {
    /// The size last sent to the PC; the stream menu's unapplied edits are not.
    pub(in crate::stream) asked: (i32, i32),
    /// The negotiated size, then each size asked for that the PC confirmed.
    current: (i32, i32),
    /// The size before `current`, and when `current` was confirmed.
    previous: Option<((i32, i32), Instant)>,
    /// The size of the last picture: smaller than `current` where the PC limits the size it
    /// encodes ([`scaled_down`]).
    shown: (i32, i32),
    /// `shown` when `asked` was sent.
    before: (i32, i32),
}

/// Whether `shown` can be what a PC that limits the size it encodes (`max_stream_resolution`)
/// makes of a stream of `size`: smaller, and of the same shape but for the rounding to even
/// numbers and an encoder's alignment padding.
fn scaled_down(size: (i32, i32), shown: (i32, i32)) -> bool {
    use nightjar_core::video::crop::{PADDING_COLUMNS, PADDING_ROWS};
    if shown.0 <= 0 || shown.1 <= 0 || shown.0 >= size.0 || shown.1 >= size.1 {
        return false;
    }
    // The scales each side allows; the PC uses one for both.
    let scales = |shown: i32, asked: i32, padding: i32| {
        let asked = f64::from(asked);
        (
            f64::from(shown - padding) / asked,
            f64::from(shown + 2) / asked,
        )
    };
    let columns = scales(shown.0, size.0, PADDING_COLUMNS);
    let rows = scales(shown.1, size.1, PADDING_ROWS);
    columns.0 < rows.1 && rows.0 < columns.1
}

impl StreamSizes {
    pub(in crate::stream) fn new(size: (i32, i32)) -> Self {
        Self {
            asked: size,
            current: size,
            previous: None,
            shown: size,
            before: size,
        }
    }

    /// A size sent to the PC.
    pub(in crate::stream) fn ask(&mut self, size: (i32, i32)) {
        self.asked = size;
        self.before = self.shown;
    }

    /// The PC applied the size asked for, though its pictures could not show it ([`shows`](Self::shows)).
    pub(in crate::stream) fn applied(&mut self) {
        self.current = self.asked;
    }

    /// The size the stream runs at as it was asked for, whatever size the PC encodes it at.
    pub(in crate::stream) fn size(&self) -> (i32, i32) {
        self.current
    }

    /// Whether the stream's pictures already have the size they would have at `size`, so theirs
    /// cannot tell that the PC applied it: they are of that size, or the PC scales `size` and the
    /// one the stream runs at down to the same.
    pub(in crate::stream) fn shows(&self, size: (i32, i32)) -> bool {
        size == self.shown
            || (scaled_down(self.current, self.shown) && scaled_down(size, self.shown))
    }

    /// The stream's part of a picture of `coded` size arriving at `now`, and whether it confirms
    /// `pending`, the size asked for and when, not confirmed yet.
    #[cfg(test)]
    pub(in crate::stream) fn arrive(
        &mut self,
        coded: (i32, i32),
        pending: Option<((i32, i32), Instant)>,
        now: Instant,
    ) -> ((i32, i32), bool) {
        let (visible, confirmed, _) = self.arrive_mode(coded, pending, now);
        (visible, confirmed)
    }

    /// [`arrive`](Self::arrive), also saying whether the size is one the PC applied after the
    /// timeout dropped its pending request: no confirmation, but the asked mode is applied with it.
    pub(in crate::stream) fn arrive_mode(
        &mut self,
        coded: (i32, i32),
        pending: Option<((i32, i32), Instant)>,
        now: Instant,
    ) -> ((i32, i32), bool, bool) {
        use nightjar_core::video::crop::visible_size;
        if self
            .previous
            .is_some_and(|(_, at)| now.saturating_duration_since(at) >= SWITCH_GRACE)
        {
            self.previous = None;
        }
        let sizes = [self.asked, self.current];
        let exact = sizes.contains(&coded) || self.previous.is_some_and(|(size, _)| size == coded);
        // A pending size asked for SWITCH_GRACE ago takes a picture that fits its padding, so the
        // new stream's pictures confirm it.
        let settled = pending
            .filter(|&(_, at)| !exact && now.saturating_duration_since(at) >= SWITCH_GRACE)
            .map(|(size, _)| visible_size(coded, &[size]))
            .filter(|&visible| visible != coded);
        let visible = settled.unwrap_or_else(|| {
            let visible = visible_size(coded, &sizes);
            // Pictures still queued from before a change, only when no current size fits them.
            match self.previous {
                Some((size, _)) if visible == coded => visible_size(coded, &[size]),
                _ => visible,
            }
        });
        // Pictures of the size asked for show that the PC applied it, and so do new, smaller ones
        // of its shape from a PC that limits the size it encodes.
        let applied = |size: (i32, i32)| {
            size == visible || (visible != self.before && scaled_down(size, visible))
        };
        let confirmed = pending.is_some_and(|(size, _)| applied(size));
        // A size the PC applied after the timeout dropped it from pending is the stream's too.
        let late = pending.is_none() && self.asked != self.current && applied(self.asked);
        if confirmed || late {
            self.previous = Some((self.current, now));
            self.current = self.asked;
        }
        self.shown = visible;
        (visible, confirmed, late)
    }
}

/// What a picture whose size applies a reconfigure asks for: a confirmation only moves the rate
/// (the size and settings were set when it was asked), while a late apply after the timeout must
/// set the whole mode, which the timeout had put back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ModeApply {
    Rate(Reconfigure),
    Whole(Reconfigure),
}

pub(super) fn mode_to_apply(
    confirmed: bool,
    late: bool,
    pending: Option<Reconfigure>,
    late_mode: Option<Reconfigure>,
) -> Option<ModeApply> {
    if confirmed {
        pending.map(ModeApply::Rate)
    } else if late {
        late_mode.map(ModeApply::Whole)
    } else {
        None
    }
}

/// Whether AI enhancement is the upscaling in effect: chosen, not failed this stream, and the
/// picture is one it reads (`VideoTexture::enhance_source`: hardware-decoded NV12 or P010 in the
/// video texture). Otherwise the picture is drawn as with bilinear scaling, at its cost, and the
/// statistics say so (`upscaling_line`).
pub(super) fn ai_in_effect(upscaling: config::Upscaling, failed: bool, readable: bool) -> bool {
    upscaling == config::Upscaling::Ai && !failed && readable
}

/// Pictures in a row the presenter could not show before the decoder that made them gives way
/// (`Shared::present_refused`): one that fails alone may be a passing fault, not its format.
pub(super) const UNSHOWN_BEFORE_FALLBACK: u32 = 5;

/// Pictures in a row the presenter could not show.
#[derive(Debug, Default)]
pub(in crate::stream) struct Unshown {
    count: u32,
}

impl Unshown {
    /// A picture was shown.
    pub(in crate::stream) fn shown(&mut self) {
        self.count = 0;
    }

    /// A picture ready at `ready_us` could not be shown: Some(the time to hand the decoder,
    /// never 0) once `UNSHOWN_BEFORE_FALLBACK` did in a row; the next decoder's pictures count
    /// anew.
    pub(in crate::stream) fn failed(&mut self, ready_us: u64) -> Option<u64> {
        self.count += 1;
        if self.count < UNSHOWN_BEFORE_FALLBACK {
            return None;
        }
        self.count = 0;
        Some(ready_us.max(1))
    }
}

/// A shown frame's two shares in microseconds: Nightjar's own work on the render thread, from the
/// first look at the picture (`begin_us`) to the present call (upload or mapping, the draws, the
/// overlay, a wait for the scan), and the present call itself, where the thread waits on what is
/// not its own code: SDL's run of the queued draws, the driver, the refresh with V-Sync, the
/// compositor (gamescope's Vulkan layer takes about 1.15 ms a present on an Iris Plus 655,
/// rust/PERFORMANCE.md, November 12), and a GPU that is behind, whoever loaded it. The overlay's
/// Render counts the first only; the second has its own line, Present wait.
pub(in crate::stream) fn frame_shares(
    begin_us: u64,
    issued_us: u64,
    returned_us: u64,
) -> (u64, u64) {
    (
        issued_us.saturating_sub(begin_us),
        returned_us.saturating_sub(issued_us),
    )
}

/// The rest of a shown frame's time from decoded (`ready_us`) to the return of its present call,
/// beside Nightjar's own drawing ([`frame_shares`]): waiting for its turn, then the present call.
/// `None` for a frame without a decode time, which waited behind a minimized window.
pub(in crate::stream) fn display_wait_us(
    ready_us: u64,
    begin_us: u64,
    issued_us: u64,
    returned_us: u64,
) -> Option<u64> {
    let (drawing, _) = frame_shares(begin_us, issued_us, returned_us);
    (ready_us != 0).then(|| returned_us.saturating_sub(ready_us).saturating_sub(drawing))
}

/// Whether the renderer's window is in exclusive fullscreen, where nothing composes its pictures.
pub(super) fn exclusive_fullscreen(renderer: *mut SDL_Renderer) -> bool {
    // SAFETY: a live renderer and its window.
    unsafe {
        let window = SDL_GetRenderWindow(renderer);
        SDL_GetWindowFlags(window) & SDL_WINDOW_FULLSCREEN != 0
            && !SDL_GetWindowFullscreenMode(window).is_null()
    }
}

impl Streaming {
    pub(in crate::stream) fn init_usb(
        avail: nightjar_core::http::Availability,
        settings: &Settings,
        shared: &pipeline::Shared,
        session: &mut Session,
    ) -> (Option<crate::usb::Panel>, Option<&'static str>) {
        let usb_refused = if settings.usb_forwarding {
            crate::usb::refusal(avail)
        } else {
            None
        };
        if let Some(why) = usb_refused {
            eprintln!("nightjar: USB forwarding is on, but no USB devices are offered: {why}");
        }
        let usb = if settings.usb_forwarding && usb_refused.is_none() {
            lock(&shared.host_client).clone()
        } else {
            None
        }
        .map(|host| {
            crate::usb::Panel::new(
                session.usb_forwarder(host, || {}),
                settings.usb_auto_forwarding,
                settings.usb_auto.clone(),
                settings.usb_ignored.clone(),
            )
        });
        (usb, usb_refused)
    }

    /// Lifetime counter for correlating replacements with main-loop stalls.
    pub fn replaced_pictures(&self) -> u64 {
        self.shared.counters.replaced.load(Ordering::Relaxed)
    }

    /// Moves decoded pictures into the pacer; sends a clock sync probe when due.
    pub fn pump(&mut self) {
        // The keyboard hook keeps the shell's keys only while this loop runs.
        system_keys::alive();
        let now_instant = Instant::now();
        if self.cursor.tick(now_instant) {
            self.needs_redraw = true;
        }
        self.release_shortcut_when_due(now_instant);
        if take_due_overlay_redraw(
            self.overlay_visible,
            now_instant,
            &mut self.overlay_redraw_at,
        ) || self.lens.take_due(now_instant)
        {
            self.needs_redraw = true;
        }
        if self
            .shared
            .usb_pending
            .load(std::sync::atomic::Ordering::Acquire)
            && let Some(native) = lock(&self.shared.usb_native).take()
        {
            self.shared
                .usb_pending
                .store(false, std::sync::atomic::Ordering::Release);
            let avail = crate::usb::availability(&self.plan.info.capabilities, Some(native));
            self.facts.usb = avail;
            let (usb, usb_refused) =
                Self::init_usb(avail, &self.settings, &self.shared, &mut self.session);
            self.usb = usb;
            self.usb_refused = usb_refused;
            self.needs_redraw = true;
        }
        if let Some(Err(error)) = self.microphone.as_mut().map(microphone::Microphone::poll) {
            self.shared.notify(Notice::MicrophoneFailed(error));
        }
        if let Some(microphone) = &self.microphone {
            while let Ok(packet) = microphone.packets.try_recv() {
                if let Err(error) = self.session.send_microphone(&packet) {
                    self.shared.notify(Notice::MicrophoneFailed(format!(
                        "Microphone forwarding stopped: {error}"
                    )));
                    break;
                }
            }
        }
        self.pump_pictures();
        self.check_mode_and_clock();
    }

    /// Just the decoder handoff, safe even inside a window move. All device changes,
    /// notifications and microphone work stay on the ordinary loop.
    pub(in crate::stream) fn pump_pictures(&mut self) {
        let mut frames = std::mem::take(&mut self.taken_frames);
        std::mem::swap(&mut *lock(&self.shared.frames), &mut frames);
        if !frames.is_empty()
            && (self.pacer.mode == PacingMode::HostTimes || self.pacer.host_grid())
        {
            // Observe the live compressed decode queue once for the whole drained batch so a
            // render-thread stall draining several ready pictures does not count one sample
            // multiple times and falsely trip `decoder_behind`.
            self.pacer
                .observe_decode_queue(self.session.decode_queue_len());
        }
        for mut decoded in frames.drain(..) {
            let decoded_size = decoded.picture.size().filter(|_| {
                decoded.setup.chroma_packing == 0
                    && decoded.setup.format & VIDEO_FORMAT_MASK_PYROWAVE == 0
            });
            if let Some(decoded_size) = decoded_size {
                // The size without an encoder's alignment padding, worked out once on arrival: the
                // presenter shows that part of this picture whatever was asked for since.
                let pending = self
                    .pending_mode
                    .map(|(mode, at)| ((i32::from(mode.width), i32::from(mode.height)), at));
                let ((width, height), confirmed, late) =
                    self.stream_sizes
                        .arrive_mode(decoded_size, pending, Instant::now());
                decoded.visible = Some((width, height));
                if (self.facts.width, self.facts.height) != (width, height)
                    && crate::ios_bridge::known_foldable()
                {
                    eprintln!("nightjar: the picture is now {width}x{height}");
                }
                self.facts.width = width;
                self.facts.height = height;
                if confirmed || late {
                    self.fps_evidence = 0;
                    self.mode_before = None;
                    let pending = self.pending_mode.map(|(mode, _)| mode);
                    match mode_to_apply(confirmed, late, pending, self.late_mode) {
                        Some(ModeApply::Rate(mode)) => {
                            self.pending_mode = None;
                            self.late_mode = None;
                            self.stream_rate_changed(mode.fps_millihz);
                        }
                        // The timeout already put the old mode back: apply the whole asked mode.
                        Some(ModeApply::Whole(mode)) => {
                            self.late_mode = None;
                            self.apply_mode(mode);
                        }
                        None => {}
                    }
                }
            } else if decoded.setup.chroma_packing != 0
                || decoded.setup.format & VIDEO_FORMAT_MASK_PYROWAVE != 0
            {
                // The menu's header and the session page name the stream's size: PyroWave and packed
                // 4:4:4 tell it in their setup, a reconfigure's new setup included.
                (self.facts.width, self.facts.height) = setup_size(&decoded.setup);
            }
            if let Some((rtp, received)) = self.last_arrival {
                let ticks = decoded.rtp.wrapping_sub(rtp) as i32;
                if ticks > 0 && decoded.receive_us >= received {
                    let delta = ((decoded.receive_us - received) as f64 / 1000.0
                        - f64::from(ticks) / 90.0)
                        .abs();
                    self.jitter_ms = if self.jitter_ms < 0.0 {
                        delta
                    } else {
                        self.jitter_ms + (delta - self.jitter_ms) / 16.0
                    };
                }
                self.fps_evidence_step(ticks);
            }
            self.last_arrival = Some((decoded.rtp, decoded.receive_us));
            self.doctor.arrived(
                decoded.number,
                decoded.rtp,
                decoded.host_latency,
                decoded.receive_us,
                self.facts.fps.max(0) as u32,
            );
            self.pacer.accept(decoded);
        }
        self.taken_frames = frames;
    }

    fn check_mode_and_clock(&mut self) {
        if self
            .pending_mode
            .is_some_and(|(_, at)| at.elapsed() >= Duration::from_secs(5))
        {
            // Kept for a picture of its size that arrives late: the PC may apply it after all.
            self.late_mode = self.pending_mode.take().map(|(mode, _)| mode);
            self.fps_evidence = 0;
            // The host applied nothing: rate, size, settings, the request in flight, the bitrate
            // policy and the menu's rate go back together, so no field keeps the asked mode.
            if let Some(before) = self.mode_before.take() {
                before.restore(
                    &mut self.facts.fps,
                    &self.shared.fps_millihz,
                    &mut self.settings,
                    &mut self.requested_mode,
                );
                self.plan.settings = self.settings.clone();
                self.decode_generation += 1;
                self.decode_window_us = session::now_us();
                *lock(&self.shared.decode_window) = pipeline::DecodeWindow::default();
                if let Some(rate) = &mut self.bitrate_policy {
                    rate.set_mode(
                        u32::from(before.requested.width),
                        u32::from(before.requested.height),
                        before.requested.fps_millihz.div_ceil(1000),
                    );
                }
                if let Some(rates) = &mut self.rate_change {
                    rates.fps_set(before.fps_millihz);
                }
                self.sync_hint_floor(
                    u32::from(before.requested.width),
                    u32::from(before.requested.height),
                    before.requested.fps_millihz.div_ceil(1000),
                );
                self.stream_rate_changed(before.fps_millihz);
            }
            let quality_on = self.quality_policy.take().is_some();
            self.show_toast(unconfirmed_mode_toast(quality_on));
        }
        if self.facts.clock_sync && self.last_probe.elapsed() >= Duration::from_millis(250) {
            self.last_probe = Instant::now();
            let _ = self.session.send_clock_sync_probe(session::now_us());
        } else if self.facts.capture_timing && !self.facts.clock_sync {
            let now_us = session::now_us();
            if self.capture_clock.begin_probe(now_us) {
                let _ = self.session.send_capture_clock_probe(now_us);
            }
        }
    }

    /// How long the loop may sleep before the next picture is due.
    pub fn wait(&self) -> Wait {
        let now_us = session::now_us();
        // While nobody sees the window nothing is drawn, so nothing drawn is ever due.
        let seen = !self.unseen.resting();
        #[cfg(target_os = "linux")]
        let late_commit = self.kms_late_commit_at_us(now_us);
        #[cfg(not(target_os = "linux"))]
        let late_commit: Option<u64> = None;
        let redraw_waits = self
            .needs_redraw
            .then(|| self.frame_gen_redraw_waits_us(now_us))
            .flatten();
        #[cfg(target_os = "linux")]
        let turn = self.glass_turn_us(now_us);
        #[cfg(not(target_os = "linux"))]
        let turn: Option<u64> = None;
        let redraws = late_commit.is_none()
            && seen
            && redraw_waits.is_none()
            && needs_immediate_redraw(
                self.needs_redraw,
                self.skipped_picture.is_some(),
                self.skipped.due_us(),
            );
        if redraws && turn.is_none() {
            return Wait::Now;
        }
        let due = match (self.pacer.next_due(), self.skipped.due_us()) {
            (Some(due), Some(skipped)) => Some(due.min(skipped)),
            (due, skipped) => due.or(skipped),
        };
        let due = match (due, late_commit) {
            (Some(due), Some(commit_at)) => Some(due.max(commit_at)),
            (None, Some(commit_at)) => Some(commit_at),
            (due, None) => due,
        };
        // Frame Warp's next look at whether the held picture goes out again with a new shift.
        let repeat = self
            .frame_warp
            .as_ref()
            .filter(|warp| seen && warp.allows_repeat(self.pacer.mode == PacingMode::Vsync))
            .and_then(|warp| warp.repeat_due_us(refresh_period_us(self.active_refresh_hz())));
        let mut due = match (due, repeat) {
            (Some(due), Some(repeat)) => Some(due.min(repeat)),
            (due, repeat) => due.or(repeat),
        };
        // Frame generation's next refresh to fill, and a redraw that waits for it no longer.
        for fill in [self.frame_gen_due_us(now_us), redraw_waits] {
            due = match (due, fill.filter(|_| seen)) {
                (Some(due), Some(fill)) => Some(due.min(fill)),
                (due, fill) => due.or(fill),
            };
        }
        // The held picture again, before a VRR panel refreshes by itself.
        let keep = seen.then(|| self.lfc_look_us(now_us)).flatten();
        let due = match (due, keep) {
            (Some(due), Some(keep)) => Some(due.min(keep)),
            (due, keep) => due.or(keep),
        };
        // And for the desktop's pointer on a VRR screen.
        #[cfg(any(windows, target_os = "linux"))]
        let due = match (due, self.pointer_due_us().filter(|_| seen)) {
            (Some(due), Some(pointer)) => Some(due.min(pointer)),
            (due, pointer) => due.or(pointer),
        };
        // And before such a screen refreshes by itself, for an even rhythm.
        #[cfg(target_os = "linux")]
        let due = match (due, self.even_due_us(now_us).filter(|_| seen)) {
            (Some(due), Some(even)) => Some(due.min(even)),
            (due, even) => due.or(even),
        };
        let due = in_turn(due, redraws, turn);
        let wait = match due {
            Some(due) => {
                if due <= now_us {
                    Wait::Now
                } else {
                    Wait::For(Duration::from_micros(due - now_us))
                }
            }
            None => Wait::For(Duration::from_millis(
                if self.guide_waiting || self.audio_status.0.iter().any(|flags| *flags != 0) {
                    20
                } else if self.overlay_visible {
                    250
                } else {
                    500
                },
            )),
        };
        // A hide from the PC waiting out its delay, a held shortcut's release, the launch
        // curtain's quiet watch, an idle overlay fallback, the 250 Hz controller-mouse tick,
        // the end of automatic mouse mode's recentring window and a held button of the Siri Remote
        // wake the loop when due.
        let now = Instant::now();
        let overlay_wake = self
            .overlay_redraw_at
            .filter(|_| self.overlay_visible && late_commit.is_none())
            .map(|due| due.saturating_duration_since(now));
        let controller_mouse_wake = self.controller_mouse_active.then(|| {
            self.controller_mouse_next_tick
                .map_or(crate::controller_mouse::TICK_PERIOD, |due| {
                    due.saturating_duration_since(now)
                })
        });
        let wake = [
            self.cursor.hide_in(now),
            self.shortcut_release_in(now),
            self.curtain_wake_in(now),
            overlay_wake,
            self.lens.due_in(now).filter(|_| late_commit.is_none()),
            controller_mouse_wake,
            self.mouse_update_in(),
            self.remote_keys.hold_in(now),
        ]
        .into_iter()
        .flatten()
        .min();
        match (wait, wake) {
            (Wait::For(wait), Some(wake)) => Wait::For(wait.min(wake)),
            (wait, _) => wait,
        }
    }

    /// When a due KMS picture should wait before committing (fixed-refresh blocking flips only,
    /// nightjar#412). Returns `None` while the menu is open, fractional V-Sync holds frames, no
    /// picture is due, or KMS can flip asynchronously / with VRR.
    #[cfg(target_os = "linux")]
    pub(super) fn kms_late_commit_at_us(&self, now_us: u64) -> Option<u64> {
        if self.menu_visible || self.vrr.held(self.pacer.mode) > 1 {
            return None;
        }
        if !self.pacer.next_due().is_some_and(|due| due <= now_us) {
            return None;
        }
        self.kms
            .as_ref()
            .and_then(|kms| kms.late_commit_at_us(now_us))
    }

    /// Stateful counterpart of [`Self::kms_late_commit_at_us`] for [`Streaming::present`].
    #[cfg(target_os = "linux")]
    pub(super) fn should_defer_kms_commit(&mut self, now_us: u64) -> bool {
        let eligible = !self.menu_visible
            && self.vrr.held(self.pacer.mode) <= 1
            && self.pacer.next_due().is_some_and(|due| due <= now_us);
        let Some(kms) = self.kms.as_mut() else {
            return false;
        };
        if !eligible {
            kms.clear_late_commit_held();
            return false;
        }
        kms.should_defer_commit(now_us)
    }

    /// Whether a display plane may still take the pictures (`kms_scanout`).
    pub(in crate::stream) fn kms_usable(&self) -> bool {
        // In split screen only the side that presents holds the planes, with a plane for the
        // other side (`split::set_split_planes`).
        if lut::gates_direct_paths(self.lut.is_active())
            || (self.split.is_some() && self.split_planes().is_none())
        {
            return false;
        }
        #[cfg(target_os = "linux")]
        return self.kms.as_ref().is_some_and(kms_scanout::Scanout::usable);
        #[cfg(not(target_os = "linux"))]
        false
    }

    /// Readies `decoded` for a display plane instead of the video texture; false leaves it to the
    /// renderer, as before, with a notice the first time the planes give up.
    #[cfg(target_os = "linux")]
    pub(super) fn scan_out(&mut self, decoded: &pipeline::Decoded) -> bool {
        let half = self.split_planes();
        if lut::gates_direct_paths(self.lut.is_active()) || (self.split.is_some() && half.is_none())
        {
            return false;
        }
        let Some(kms) = self.kms.as_mut().filter(|kms| kms.usable()) else {
            return false;
        };
        let (scaling, top) = (self.settings.video_scaling, self.settings.align_video_top);
        let result = match self.texture.scanout_hdr(decoded) {
            // Split screen: the picture fits this side's half (`split::half_viewport`).
            Ok(hdr) => kms.prepare(decoded, hdr, |picture, area| match half {
                Some(half) => super::split::half_viewport(picture, area, half, scaling, top),
                None => {
                    let r = viewport(picture, area, scaling, top);
                    (r.x, r.y, r.w, r.h)
                }
            }),
            Err(why) => {
                kms.give_up(&why);
                Err(why)
            }
        };
        if result.is_err() {
            // Often right after the start notice (the first picture): it joins it, not replaces it.
            self.add_toast(tr("Video planes are unavailable; the stream is drawn by the renderer. The log says why."));
            self.needs_redraw = true;
        }
        result.is_ok()
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) fn scan_out(&mut self, _decoded: &pipeline::Decoded) -> bool {
        false
    }
}

fn needs_immediate_redraw(
    needs_redraw: bool,
    has_skipped_picture: bool,
    skipped_due: Option<u64>,
) -> bool {
    needs_redraw && !has_skipped_picture && skipped_due.is_none()
}

/// When the next present may go out: what is `due`, and a redraw at once, but neither before the
/// screen took the last present (`turn`).
fn in_turn(due: Option<u64>, redraws: bool, turn: Option<u64>) -> Option<u64> {
    match (due, turn) {
        (_, Some(turn)) if redraws => Some(turn),
        (Some(due), Some(turn)) => Some(due.max(turn)),
        _ => due,
    }
}

#[cfg(test)]
mod tests {
    use super::{in_turn, needs_immediate_redraw};

    #[test]
    fn nothing_goes_out_before_its_turn() {
        for due in [None, Some(50), Some(200)] {
            assert_eq!(in_turn(due, false, None), due);
            assert_eq!(
                in_turn(due, true, Some(100)),
                Some(100),
                "a redraw: {due:?}"
            );
        }
        assert_eq!(in_turn(None, false, Some(100)), None, "nothing to show");
        assert_eq!(in_turn(Some(50), false, Some(100)), Some(100));
        assert_eq!(in_turn(Some(200), false, Some(100)), Some(200));
    }

    #[test]
    fn immediate_redraw_wakes_only_without_pending_skipped_frame_or_backoff() {
        assert!(needs_immediate_redraw(true, false, None));
        assert!(!needs_immediate_redraw(false, false, None));
        assert!(!needs_immediate_redraw(true, true, None));
        assert!(!needs_immediate_redraw(true, false, Some(100)));
    }
}
