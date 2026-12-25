//! What a platform's renderer does for frame generation, and the render loop's side of it.
//!
//! The loop (`render.rs`, `render/pump.rs`) calls the `frame_gen_*` methods below; they ask
//! [`Presenting`] what to do and the platform, through [`Platform`], to do it. A renderer that can
//! generate pictures brings its own [`Generator`] and `impl Platform for Streaming` for its target in
//! place of the ones at the end of this file.
//!
//! One pass, in order: [`Platform::look`]; then `begin` for a pass that has nothing else to present;
//! [`Platform::draw_moved`] for every draw but a picture's first; after the present
//! [`Platform::feed`] with a new picture. A refused present of a generated picture ends its pass and
//! changes nothing for the stream's own pictures.

use nightjar_core::session;
use sdl3_sys::everything::SDL_Renderer;

#[cfg(not(any(
    target_os = "linux",
    windows,
    target_os = "macos",
    target_os = "ios",
    target_os = "tvos"
)))]
use super::Off;
use super::presenting::{Next, Shown};
use super::timing::{Screen, Shows};
use crate::stream::Streaming;
use crate::stream::pipeline::Decoded;
use crate::stream::present::PacingMode;
use crate::stream::render::refresh_period_us;

/// The platform's part. Every method runs on the presenting thread, and only with the setting on.
pub(in crate::stream) trait Platform {
    /// A refresh of the display on the session clock (us) and its period (ns), where they are known.
    fn refresh_times(
        &mut self,
        renderer: *mut SDL_Renderer,
        now_us: u64,
        refresh_hz: f32,
    ) -> Option<(i64, i64)>;

    /// When the next refresh to fill has to be begun, for a platform that knows its display's
    /// refreshes.
    fn next_fill(&self, _now_us: u64) -> Next {
        Next::ByScreen
    }

    /// Whether to fill a refresh now, where [`Self::next_fill`] tells when.
    fn fills_now(&mut self, _now_us: u64) -> Option<bool> {
        None
    }

    /// When a draw begun at `now_us` will be seen. The time itself where [`Screen`] tells the
    /// refreshes: it counts to the one that shows it.
    fn will_be_seen_us(&self, now_us: u64) -> u64 {
        now_us
    }

    /// When the present made at `issued_us` is seen, likewise.
    fn is_seen_us(&self, issued_us: u64) -> u64 {
        issued_us
    }

    /// Takes what was found out since the last pass: searches that passed the test, a motion that is
    /// there (`FrameGen::motion_asked`), a search that failed, what the work took.
    fn look(&mut self, _renderer: *mut SDL_Renderer, _now_us: u64) {}

    /// Whether another choice of the player's, or `off`, has to wait until what is under way is done.
    fn busy(&self, _off: bool) -> bool {
        false
    }

    /// The motion of the picture on the screen is still searched for, and nothing wakes the loop when it
    /// is found: it looks again every millisecond, which costs a battery. Only for a search that cannot
    /// tell its end to another thread. One that can calls the loop's waker (`Shared::waker`) there.
    fn polls(&self) -> bool {
        false
    }

    /// `picture` went to the display and is still what the draws read: starts the search for its
    /// motion, without waiting for it. A renderer or a picture that cannot do it turns it off
    /// ([`Off::Renderer`]).
    fn feed(&mut self, renderer: *mut SDL_Renderer, picture: Shown);

    /// `Streaming::draw_picture` with the picture moved on by `phase`. False when it was drawn as it
    /// came.
    ///
    /// # Safety
    /// As `draw_picture`.
    unsafe fn draw_moved(&mut self, renderer: *mut SDL_Renderer, phase: f32, fresh: bool) -> bool;
}

impl Streaming {
    /// How the display takes the presents of the moment.
    fn frame_gen_shows(&self) -> Shows {
        let follows = self.frame_gen_follows()
            || self
                .race_probe
                .as_ref()
                .is_some_and(|probe| probe.verdict().refreshes_on_present());
        match self.pacer.mode {
            _ if follows => Shows::Follows,
            PacingMode::Vsync => Shows::AtRefresh,
            _ => Shows::AtOnce,
        }
    }

    fn frame_gen_read_screen(&mut self, renderer: *mut SDL_Renderer) {
        let shows = self.frame_gen_shows();
        let refresh_hz = self.active_refresh_hz();
        let times = (shows == Shows::AtRefresh)
            .then(|| self.refresh_times(renderer, session::now_us(), refresh_hz))
            .flatten();
        let screen = Screen {
            refresh_us: times.map_or_else(
                || refresh_period_us(refresh_hz),
                |(_, period_ns)| (period_ns / 1000).max(1) as u64,
            ),
            shows,
            refreshed_us: times.and_then(|(at_us, _)| u64::try_from(at_us).ok()),
        };
        if let Some(own) = self.frame_gen.as_mut() {
            own.read_screen(screen);
        }
    }

    /// The start of a pass of the loop.
    pub(in crate::stream) fn frame_gen_look(&mut self, renderer: *mut SDL_Renderer) {
        self.frame_gen_follow_setting();
        if self.frame_gen.is_none() {
            return;
        }
        self.look(renderer, session::now_us());
        // Its picture is half of what a present shows, and a present for it would be one for both.
        let split = self.split.is_some();
        let notice = self.frame_gen.as_mut().and_then(|own| {
            if split {
                own.set_aside();
            }
            own.shared.take_notice()
        });
        if let Some(notice) = notice {
            self.add_toast(notice);
        }
    }

    /// Whether generated pictures are shown in the refreshes between the stream's own.
    pub(in crate::stream) fn frame_gen_takes_refreshes(&self) -> bool {
        (self.frame_gen.as_ref().filter(|_| self.split.is_none()))
            .is_some_and(|own| own.shared.takes_refreshes(&own.screen))
    }

    /// Whether a generated picture may still follow the one on the screen: not over a view that
    /// stands still.
    #[cfg(any(windows, target_os = "linux"))]
    pub(in crate::stream) fn frame_gen_moves_on(&self, now_us: u64) -> bool {
        (self.frame_gen.as_ref().filter(|_| self.split.is_none()))
            .is_some_and(|own| own.shared.moves_on(now_us, &own.screen))
    }

    /// Whether the display is to take the newest picture at each refresh, not one after the other: with
    /// every refresh in use V-Sync's queue never empties, and one generated picture that is late would
    /// put all later ones a refresh back. Steady, as the renderer makes its images anew for it.
    #[cfg(target_os = "linux")]
    pub(in crate::stream) fn frame_gen_wants_newest(&self) -> bool {
        let fps = self
            .shared
            .fps_millihz
            .load(std::sync::atomic::Ordering::Relaxed) as f32
            / 1000.0;
        self.pacer.mode == PacingMode::Vsync
            && nightjar_core::frame_gen::worth_it(fps, self.active_refresh_hz())
            && (self.frame_gen.as_ref().filter(|_| self.split.is_none()))
                .is_some_and(|own| own.shared.on())
    }

    /// When the loop has to look at a refresh to fill, for its wait.
    pub(in crate::stream) fn frame_gen_due_us(&self, now_us: u64) -> Option<u64> {
        let own = self.frame_gen.as_ref().filter(|_| self.split.is_none())?;
        own.due_us(
            now_us,
            self.next_picture_us(),
            self.next_fill(now_us),
            self.polls(),
        )
    }

    /// Until when a redraw without a new picture waits for one that shows it too; None: not at all.
    pub(in crate::stream) fn frame_gen_redraw_waits_us(&self, now_us: u64) -> Option<u64> {
        let own = self.frame_gen.as_ref().filter(|_| self.split.is_none())?;
        own.redraw_waits_us(now_us, self.next_picture_us())
    }

    /// Whether this pass shows the held picture moved on. `idle`: it has nothing else to present.
    pub(in crate::stream) fn frame_gen_begins(&mut self, now_us: u64, idle: bool) -> bool {
        if self.frame_gen.is_none() {
            return false;
        }
        let answer = if idle { self.fills_now(now_us) } else { None };
        let waiting = self.next_picture_us();
        self.frame_gen
            .as_mut()
            .is_some_and(|own| own.begin(now_us, idle, waiting, answer))
    }

    /// Whether the present under way is of a generated picture, which must wait for nothing.
    pub(in crate::stream) fn frame_gen_fills(&self) -> bool {
        self.frame_gen.as_ref().is_some_and(|own| own.filling())
    }

    /// This pass began to draw at `begun_us` and is done, the overlay included. Before its waits.
    pub(in crate::stream) fn frame_gen_drew(&mut self, begun_us: Option<u64>) {
        if let (Some(own), Some(begun_us)) = (self.frame_gen.as_mut(), begun_us) {
            own.drew(session::now_us().saturating_sub(begun_us));
        }
    }

    /// When this pass begins to draw, for [`Self::frame_gen_drew`].
    pub(in crate::stream) fn frame_gen_draws(&self) -> Option<u64> {
        self.frame_gen.as_ref().map(|_| session::now_us())
    }

    /// Whether the generated picture of this pass took too long to draw and must not be presented.
    pub(in crate::stream) fn frame_gen_too_late(&mut self, now_us: u64) -> bool {
        let waiting = self.next_picture_us();
        self.frame_gen
            .as_mut()
            .is_some_and(|own| own.filling() && !own.in_time(now_us, waiting))
    }

    /// The display did not take the generated picture.
    pub(in crate::stream) fn frame_gen_refused(&mut self) {
        if let Some(own) = self.frame_gen.as_mut() {
            own.refused(session::now_us());
        }
    }

    /// Another picture was uploaded: the draws read it from here on.
    pub(in crate::stream) fn frame_gen_uploaded(&mut self, number: u32) {
        if let Some(own) = self.frame_gen.as_mut() {
            own.uploaded(self.shared.frame_sizes.of(number));
        }
    }

    /// `draw_picture` over the whole target, moved on by frame generation unless it is a `new`
    /// picture's.
    ///
    /// # Safety
    /// As `draw_picture`.
    pub(in crate::stream) unsafe fn draw_stream(
        &mut self,
        renderer: *mut SDL_Renderer,
        new: bool,
        fresh: bool,
    ) {
        let (at_us, phase) = match self.frame_gen {
            None => (0, 0.0),
            Some(_) => {
                let at_us = self.will_be_seen_us(session::now_us());
                let covered = self.frame_warp.as_ref().is_some_and(|warp| warp.covering());
                let own = self.frame_gen.as_mut();
                (at_us, own.map_or(0.0, |own| own.phase(at_us, new, covered)))
            }
        };
        // SAFETY: the caller's promise.
        unsafe {
            if phase == 0.0 {
                self.draw_picture(renderer, fresh, true);
            } else if !self.draw_moved(renderer, phase, fresh)
                && let Some(own) = self.frame_gen.as_mut()
            {
                own.drawn_as_it_came(at_us);
            }
        }
    }

    /// A present was made at `issued_us`: `new` is the picture it showed for the first time.
    pub(in crate::stream) fn frame_gen_presented(
        &mut self,
        renderer: *mut SDL_Renderer,
        issued_us: u64,
        new: Option<&Decoded>,
    ) {
        if !self.frame_gen.as_ref().is_some_and(|own| own.wanted()) {
            return;
        }
        let new = new.filter(|_| self.split.is_none()).map(|new| Shown {
            number: new.number,
            rtp: new.rtp,
            bytes: self.shared.frame_sizes.of(new.number),
            ready_us: new.ready_us,
        });
        if new.is_some() {
            self.frame_gen_read_screen(renderer);
        }
        let at_us = self.is_seen_us(issued_us);
        if let Some(own) = self.frame_gen.as_mut() {
            own.presented(at_us, new);
        }
        if let Some(new) = new {
            self.feed(renderer, new);
        }
    }
}

#[cfg(target_os = "linux")]
pub(in crate::stream) use super::linux::Generator;
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
pub(in crate::stream) use crate::stream::frame_gen_apple::Metal as Generator;
#[cfg(windows)]
pub(in crate::stream) use crate::stream::frame_gen_d3d11::platform::Generator;

/// The renderer's own state; nothing for a target whose renderer cannot generate pictures.
#[cfg(not(any(
    target_os = "linux",
    windows,
    target_os = "macos",
    target_os = "ios",
    target_os = "tvos"
)))]
#[derive(Debug, Default)]
pub(in crate::stream) struct Generator;

#[cfg(not(any(
    target_os = "linux",
    windows,
    target_os = "macos",
    target_os = "ios",
    target_os = "tvos"
)))]
impl Platform for Streaming {
    fn refresh_times(
        &mut self,
        renderer: *mut SDL_Renderer,
        now_us: u64,
        refresh_hz: f32,
    ) -> Option<(i64, i64)> {
        self.display_timing(renderer, now_us, refresh_hz, 1, false)
    }

    fn feed(&mut self, _renderer: *mut SDL_Renderer, _picture: Shown) {
        if let Some(own) = self.frame_gen.as_mut() {
            own.turn_off(Off::Renderer);
        }
    }

    unsafe fn draw_moved(&mut self, renderer: *mut SDL_Renderer, _phase: f32, fresh: bool) -> bool {
        // SAFETY: the caller's promise.
        unsafe { self.draw_picture(renderer, fresh, true) };
        false
    }
}
