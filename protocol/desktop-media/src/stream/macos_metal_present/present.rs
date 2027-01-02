//! The V-Sync present on Apple's Metal layer, with at most one picture waiting in front of the
//! display (two while they come unevenly), and the display's times it judges by.

use sdl3_sys::everything::*;

use super::{Fixed, PromotionPacer, Reserve, Turn, Watch, native};
use crate::config::FramePacing;
use crate::stream::Streaming;
use crate::stream::direct_motion::delay_ns;
use crate::stream::present::{NoWait, PacingMode, told_vrr_verdict};
use crate::stream::scanline::{Reason, Verdict};
use nightjar_core::session;

/// How often a measurement run (`NIGHTJAR_TIMING_CSV`) logs its presents.
const TALLY_US: u64 = 10_000_000;

/// The most lines of one kind a stream logs.
const MOST_LINES: u32 = 8;

/// Presents without a refresh time before the log says so.
const UNTOLD_PRESENTS: u32 = 120;

/// Presents without a time from the display before the log says that the first guess stays.
const UNSHOWN_PRESENTS: u32 = 600;

/// Whether these presents work on this display, and what the log said about them.
#[derive(Debug, Default)]
pub struct Said {
    /// Too few pictures reached the display: Metal's queue until the display changes.
    off: bool,
    watch: Watch,
    drawing_us: u64,
    /// Whether the last present went by refresh times, None before the first line.
    timed: Option<bool>,
    untold: u32,
    /// Presents while the display told nothing about any.
    unshown: u32,
    changes: u32,
    learned: u32,
    depth_changes: u32,
    #[cfg(target_os = "macos")]
    telemetry: crate::mac_display::DisplayTelemetryTracker,
}

impl Said {
    /// Another display gets another try.
    pub fn restart(&mut self) {
        self.off = false;
        self.watch = Watch::default();
        self.untold = 0;
    }
}

/// What the display told since the last look: a present's number, and when it was shown on the session
/// clock (us), None for one that was dropped.
fn told() -> impl Iterator<Item = (u64, Option<i64>)> {
    let offset_us = session::now_us() as i64 - (native::media_time() * 1e6).round() as i64;
    // Metal tells 0 for a picture it dropped.
    native::shown_times().map(move |(serial, shown_secs)| {
        let shown_us = (shown_secs > 0.0).then(|| (shown_secs * 1e6).round() as i64 + offset_us);
        (serial, shown_us)
    })
}

impl Streaming {
    /// The system's window the stream is shown in, null without one.
    pub(in crate::stream) fn native_window(
        &self,
        renderer: *mut SDL_Renderer,
    ) -> *mut std::ffi::c_void {
        if self.on_monitor() {
            return crate::ios_bridge::monitor::window();
        }
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        let prop = SDL_PROP_WINDOW_UIKIT_WINDOW_POINTER;
        #[cfg(target_os = "macos")]
        let prop = SDL_PROP_WINDOW_COCOA_WINDOW_POINTER;
        // SAFETY: live renderer on the presenting (main) thread.
        unsafe {
            let window = SDL_GetRenderWindow(renderer);
            if window.is_null() {
                return std::ptr::null_mut();
            }
            SDL_GetPointerProperty(SDL_GetWindowProperties(window), prop, std::ptr::null_mut())
        }
    }

    /// The display's last refresh on the session clock (us) and its current period (ns), from the
    /// stream window's display link, which this starts. None on macOS 13, and while the display link
    /// has told nothing for 100 ms: right after its start, and for a window that is not on screen.
    pub(in crate::stream) fn display_link_refresh(
        &mut self,
        renderer: *mut SDL_Renderer,
    ) -> Option<(i64, i64)> {
        // A display change can drop the link while the window is still hidden.
        if self.unseen.resting() {
            return None;
        }
        if !self.macos_display_link_probed {
            self.macos_display_link_probed = true;
            let native_window = self.native_window(renderer);
            // SAFETY: `native_window` is null or SDL's live `NSWindow`/`UIWindow` on the main thread.
            self.macos_display_link = unsafe { native::DisplayLinkLatch::new(native_window) };
            native::tell_shown_times();
        }
        let now_us = session::now_us();
        let (latch, now_media) = self.macos_display_link.as_ref()?.latest()?;
        PromotionPacer::phase_timing(latch, now_media, now_us)
    }

    /// Take the display's answers once, before drawing. A refused picture returns the time it
    /// gave way. Otherwise carry the same refresh through the draw, or None for SDL or Real VRR.
    pub(in crate::stream) fn prepare_one_waiting(
        &mut self,
        renderer: *mut SDL_Renderer,
        skips: bool,
    ) -> Result<Option<(i64, i64)>, u64> {
        if self.plan.vrr && self.pacer.mode == PacingMode::HostTimes {
            return Ok(None);
        }
        let wanted = self.pacer.mode == PacingMode::Vsync && self.skip_over_waiting;
        let refresh = if wanted && !self.one_waiting_said.off {
            self.display_link_refresh(renderer)
        } else {
            None
        };
        if wanted {
            self.say_how_presented(refresh);
        }
        let fill = self.refresh_to_fill();
        let Some(refresh) = refresh else {
            self.one_waiting.restart();
            // SDL's present would wait for its turn, which a generated picture never does.
            return if fill.is_some() {
                Err(session::now_us())
            } else {
                Ok(None)
            };
        };
        self.learn_from_shown();
        self.one_waiting
            .depth
            .set_whole(self.settings.frame_pacing == FramePacing::Balanced);
        let now_us = session::now_us();
        self.one_waiting_said.drawing_us = now_us;
        if self
            .one_waiting
            .skip_draw(now_us, skips.then(|| self.skipped.hold()), fill)
        {
            if skips {
                self.one_waiting.gave_way();
                let refused_us = self.one_waiting.refused_at_us(now_us);
                self.count_present(refused_us, true, refresh);
                self.no_wait_present = true;
                // The upload replaced the source. A retry or redraw must scale it first.
                if let Some(pass) = &mut self.metalfx {
                    pass.invalidate();
                }
                return Err(refused_us);
            }
            return Err(now_us);
        }
        Ok(Some(refresh))
    }

    /// A V-Sync present that lets no second picture wait in front of the display, or no third while
    /// pictures come unevenly. One that `skips` gives way to the next picture rather than wait longer
    /// than its hold (`SkippedPicture`), any other waits its turn. The frame pacings that show every
    /// picture keep their queue. `Failed`, with nothing presented, where the display's refreshes are
    /// not known: SDL's own present, and Metal's queue, take over.
    pub(in crate::stream) fn present_one_waiting(
        &mut self,
        renderer: *mut SDL_Renderer,
        skips: bool,
        refresh: Option<(i64, i64)>,
    ) -> NoWait {
        if self.plan.vrr && self.pacer.mode == PacingMode::HostTimes {
            return self.present_to_follow(renderer);
        }
        let Some(refresh) = refresh else {
            return NoWait::Failed;
        };
        let fill = self.refresh_to_fill();
        let flush_us = session::now_us();
        // Draws into the next drawable, so that only the present is left after the wait.
        // SAFETY: the live renderer of this thread.
        if !unsafe { SDL_FlushRenderer(renderer) } {
            self.one_waiting.restart();
            return NoWait::Failed;
        }
        let mut issued_us = session::now_us();
        let drew_us = issued_us - flush_us;
        let full_draw_us = issued_us - self.one_waiting_said.drawing_us;
        if skips {
            self.one_waiting.draw_us = full_draw_us;
        }
        if !self.pacer.keeps_every_picture() {
            let hold = skips.then(|| self.skipped.hold());
            let begun_us = issued_us;
            loop {
                match self.one_waiting.turn(issued_us, hold) {
                    Turn::Now => break,
                    Turn::NextPicture => {
                        self.one_waiting.gave_way();
                        self.count_present(issued_us, true, refresh);
                        return NoWait::Refused;
                    }
                    // Keys and clicks come to this thread: they are read meanwhile on a Mac.
                    Turn::At(at_us) => delay_ns((at_us - issued_us) * 1000),
                }
                issued_us = session::now_us();
            }
            if issued_us > begun_us {
                self.one_waiting.waited(issued_us - begun_us);
            }
        }
        if fill.is_some_and(|fill| issued_us > fill.latest_us) {
            return NoWait::Refused;
        }
        let before = native::presented_so_far();
        // SAFETY: the live renderer of this thread.
        if !unsafe { SDL_RenderPresent(renderer) } {
            return NoWait::PresentFailed;
        }
        // One drawable went to the display in there: its number is this present's.
        let serial = native::presented_so_far();
        // A generated one says nothing: it is drawn longer, and the stream's pictures must not be asked
        // for earlier because of it.
        let teaches = fill.is_none() && serial == before.wrapping_add(1);
        self.one_waiting
            .presented(issued_us, refresh, teaches.then_some(serial));
        self.refreshed(refresh);
        // SDL's Metal renderer takes the drawable in the draw, its GPU renderer in the present.
        self.one_waiting
            .drew(drew_us + (session::now_us() - issued_us), full_draw_us);
        if skips {
            self.count_present(issued_us, false, refresh);
        }
        self.log_one_waiting(issued_us);
        NoWait::Shown
    }

    /// A Real VRR present on a Mac: at once, or as soon as the display has drawn the last picture.
    fn present_to_follow(&mut self, renderer: *mut SDL_Renderer) -> NoWait {
        if self.follows.follows().is_none() {
            self.ask_display_to_follow(renderer);
        }
        // SAFETY: the renderer's live window; no window has no flags.
        let flags = unsafe { SDL_GetWindowFlags(SDL_GetRenderWindow(renderer)) };
        let away = SDL_WINDOW_OCCLUDED | SDL_WINDOW_MINIMIZED | SDL_WINDOW_HIDDEN;
        let seen = flags & SDL_WINDOW_FULLSCREEN != 0 && flags & away == 0;
        self.follows.seen(seen);
        let was_fixed = self.follows.fixed();
        for (serial, shown_us) in told() {
            self.follows.shown(serial, shown_us);
        }
        // SAFETY: the live renderer of this thread.
        if !unsafe { SDL_FlushRenderer(renderer) } {
            return NoWait::Failed;
        }
        let ready_us = session::now_us();
        let free_at_us = self.follows.free_at(ready_us);
        if free_at_us > ready_us {
            delay_ns((free_at_us - ready_us) * 1000);
        }
        let issued_us = session::now_us();
        let before = native::presented_so_far();
        // SAFETY: the live renderer of this thread.
        if !unsafe { SDL_RenderPresent(renderer) } {
            return NoWait::PresentFailed;
        }
        let serial = native::presented_so_far();
        self.follows.presented(
            issued_us,
            (serial == before.wrapping_add(1)).then_some(serial),
        );
        #[cfg(target_os = "macos")]
        if seen && self.follows.fixed().is_none() {
            self.awake.presented(issued_us);
        }
        if let (None, Some(fixed)) = (was_fixed, self.follows.fixed()) {
            match fixed {
                Fixed::Steps => eprintln!(
                    "nightjar: Real VRR: this display refreshes at fixed rates, so the stream goes by V-Sync"
                ),
                Fixed::Rounds(spread_us) => eprintln!(
                    "nightjar: Real VRR: pictures wait up to {:.1} ms longer than others for this display, which refreshes on its own, so the stream goes by V-Sync. macOS follows a stream only in fullscreen and with a variable refresh rate chosen in System Settings",
                    spread_us as f64 / 1000.0
                ),
                Fixed::Untold => eprintln!(
                    "nightjar: Real VRR: the display does not tell when it shows a picture, so the stream goes by V-Sync"
                ),
            }
        }
        NoWait::Shown
    }

    /// Asks this stream's display whether Real VRR applies there: false where it cannot refresh at any
    /// moment, unless `NIGHTJAR_MAC_VRR=1` asks for it by hand.
    pub(in crate::stream) fn ask_display_to_follow(&mut self, renderer: *mut SDL_Renderer) -> bool {
        #[cfg(target_os = "macos")]
        let (timing, edr) = {
            let native_window = self.native_window(renderer);
            // SAFETY: null or SDL's live `NSWindow`, on the main thread.
            unsafe {
                (
                    crate::mac_display::of_window(native_window),
                    crate::mac_display::edr_of_window(native_window),
                )
            }
        };
        // No Real VRR on iOS and tvOS, whose displays go by fixed steps.
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        let timing: Option<crate::mac_display::DisplayTiming> = {
            let _ = renderer;
            None
        };
        let switch = crate::stream::env_flag("NIGHTJAR_MAC_VRR");
        let us = |secs: f64| (secs * 1e6).round() as i64;
        let range_us = timing
            .filter(|_| crate::mac_display::real_vrr(timing, switch))
            .map(|timing| {
                (
                    us(timing.minimum_refresh_interval),
                    us(timing.maximum_refresh_interval),
                )
            });
        #[cfg(target_os = "macos")]
        {
            let telemetry = crate::mac_display::DisplayTelemetry {
                timing,
                edr,
                notch_rows: 0,
                real_vrr_offered: range_us.is_some(),
            };
            if self.one_waiting_said.telemetry.update(telemetry) {
                eprintln!("nightjar: macOS stream display: {}", telemetry.summary());
            }
        }
        self.follows.asked(range_us, switch == Some(true));
        native::tell_shown_times();
        range_us.is_some()
    }

    /// Whether the display follows a Real VRR stream, for the display check. None while the stream's
    /// window is not fullscreen, which the check says itself, and before the display was asked.
    pub(in crate::stream) fn follows_verdict(
        &mut self,
        renderer: *mut SDL_Renderer,
    ) -> Option<Verdict> {
        if !self.plan.vrr {
            return None;
        }
        let windowed = self
            .race_probe
            .as_ref()
            .is_none_or(|probe| matches!(probe.verdict(), Verdict::Off(Reason::Windowed, _)));
        // A probe calls a fullscreen window without focus windowed, too. Only SDL's
        // actual fullscreen flag can start a new trial after a fixed verdict.
        let fullscreen = || {
            // SAFETY: the live renderer's window on the presenting thread.
            unsafe {
                SDL_GetWindowFlags(SDL_GetRenderWindow(renderer)) & SDL_WINDOW_FULLSCREEN != 0
            }
        };
        self.follows
            .follows_verdict(windowed, fullscreen)
            .map(|follows| told_vrr_verdict(self.vrr.probe_tears(self.pacer.mode), follows))
    }

    /// Takes what the display told about earlier presents.
    fn learn_from_shown(&mut self) {
        if self.one_waiting.lead.told() == 0 && self.one_waiting_said.unshown < UNSHOWN_PRESENTS {
            self.one_waiting_said.unshown += 1;
            if self.one_waiting_said.unshown == UNSHOWN_PRESENTS {
                eprintln!(
                    "nightjar: Apple display timing: the display does not tell when it shows a picture; {:.1} ms before a refresh is supposed to be in time",
                    self.one_waiting.lead.lead_us() as f64 / 1000.0
                );
            }
        }
        for (serial, shown_us) in told() {
            if self.follows.shown_by_vsync(serial, shown_us) {
                eprintln!("nightjar: Real VRR: this display follows the stream again");
            }
            let kept = self.one_waiting.depth.reserve();
            let Some(way_us) = self.one_waiting.shown(serial, shown_us) else {
                continue;
            };
            self.one_waiting_said.learned += 1;
            if self.one_waiting_said.learned <= MOST_LINES {
                eprintln!(
                    "nightjar: Apple display timing: this display shows a picture {:.1} ms after its present at the earliest{}",
                    way_us as f64 / 1000.0,
                    if self.one_waiting.depth.reserve() < kept {
                        ", so the reserve that the wrong guess caused goes"
                    } else {
                        ""
                    }
                );
            }
        }
    }

    /// Counts a picture that was presented or gave way, for how many may wait and for whether these
    /// presents work here at all.
    fn count_present(&mut self, now_us: u64, gave_way: bool, refresh: (i64, i64)) {
        if self.one_waiting.depth.picture(now_us, gave_way) {
            self.one_waiting_said.depth_changes += 1;
            if self.one_waiting_said.depth_changes <= MOST_LINES {
                eprintln!(
                    "nightjar: Apple display timing: {}",
                    match self.one_waiting.depth.reserve() {
                        Reserve::None => "pictures come evenly, no reserve is kept",
                        Reserve::Earlier =>
                            "pictures come unevenly, so the PC is asked for them a little earlier",
                        Reserve::Picture =>
                            "pictures come unevenly, so a second one may wait for the display",
                    }
                );
            }
        }
        let refresh_hz = 1e9 / refresh.1.max(1) as f64;
        if self
            .one_waiting_said
            .watch
            .picture(now_us, gave_way, refresh_hz)
        {
            self.one_waiting_said.off = true;
            eprintln!(
                "nightjar: Apple display timing: too few pictures reach the display, so its refresh times cannot be right"
            );
        }
    }

    /// One line each time the way of presenting changes, and why.
    fn say_how_presented(&mut self, refresh: Option<(i64, i64)>) {
        let timed = refresh.is_some();
        if self.one_waiting_said.timed == Some(timed) {
            return;
        }
        // The display link tells nothing for its first refreshes.
        if !timed && self.one_waiting_said.timed.is_none() && self.macos_display_link.is_some() {
            self.one_waiting_said.untold += 1;
            if self.one_waiting_said.untold < UNTOLD_PRESENTS {
                return;
            }
        }
        self.one_waiting_said.timed = Some(timed);
        self.one_waiting_said.changes += 1;
        if self.one_waiting_said.changes > MOST_LINES {
            return;
        }
        match refresh {
            Some((_, period_ns)) => eprintln!(
                "nightjar: Apple display timing: presents by the display's refresh times, {:.1} Hz, {}",
                1e9 / period_ns.max(1) as f64,
                if self.pacer.keeps_every_picture() {
                    "every picture in turn"
                } else {
                    "no pictures piling up"
                }
            ),
            None => eprintln!(
                "nightjar: Apple display timing: the display's refresh times are not known, so pictures wait in Metal's queue as in 8.0.2"
            ),
        }
    }

    /// One line every ten seconds of a measurement run.
    fn log_one_waiting(&mut self, now_us: u64) {
        if self.timing_csv.is_none() || now_us.saturating_sub(self.one_waiting_logged_us) < TALLY_US
        {
            return;
        }
        self.one_waiting_logged_us = now_us;
        let tally = self.one_waiting.take_tally();
        eprintln!(
            "nightjar: pacing: {} presents, {} waited for the last picture (longest {:.1} ms), {} gave way, longest draw and present {:.1} ms, reserve {:?}, {} refreshes and {:.1} ms to the screen ({} times told), longest full draw {:.1} ms",
            tally.presents,
            tally.waited,
            tally.longest_wait_us as f64 / 1000.0,
            tally.gave_way,
            tally.longest_draw_us as f64 / 1000.0,
            self.one_waiting.depth.reserve(),
            self.one_waiting.lead.refreshes(),
            self.one_waiting.lead.lead_us() as f64 / 1000.0,
            self.one_waiting.lead.told(),
            tally.longest_full_draw_us as f64 / 1000.0,
        );
    }
}
