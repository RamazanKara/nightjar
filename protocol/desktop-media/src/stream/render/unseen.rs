//! A minimized or hidden window: nobody sees the stream, so its pictures are taken and passed on
//! undrawn. Sound, input and decoding go on, and the newest picture is there when the window is.

use super::*;

/// Whether the stream's pictures rest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::stream) struct Unseen {
    resting: bool,
}

/// What a pass does with its pictures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pass {
    Draw,
    /// The window is back: what stands there is from before.
    DrawAnew,
    Rest,
}

impl Unseen {
    pub fn resting(self) -> bool {
        self.resting
    }

    /// Only a visibility change can pause or resume the display link. An idle but visible
    /// desktop still needs its fastest refresh for the next picture.
    #[cfg(any(target_vendor = "apple", test))]
    fn link_pause(self, before: Self) -> Option<bool> {
        (self.resting != before.resting).then_some(self.resting)
    }

    /// `away`: the window is minimized or hidden. `needed`: the pass has to draw all the same, for
    /// the stream's first picture, which lifts the launch curtain, or for a screenshot.
    fn pass(&mut self, away: bool, needed: bool) -> Pass {
        let before = std::mem::replace(&mut self.resting, away && !needed);
        match (before, self.resting) {
            (_, true) => Pass::Rest,
            (true, false) => Pass::DrawAnew,
            (false, false) => Pass::Draw,
        }
    }
}

impl Streaming {
    /// Whether the pass has to draw although nobody sees the window ([`Unseen::pass`]). A split
    /// screen side that presents also draws the other side's first picture.
    pub(in crate::stream) fn draws_unseen(&self) -> bool {
        !self.first_frame
            || self.capture_wanted
            || self.split.as_ref().is_some_and(|state| state.other_waits)
    }

    /// Whether this pass draws nothing because nobody sees the window.
    pub(in crate::stream) fn rests_unseen(
        &mut self,
        renderer: *mut SDL_Renderer,
        needed: bool,
    ) -> bool {
        // SAFETY: a live renderer; no window has no flags.
        let away = unsafe {
            let window = SDL_GetRenderWindow(renderer);
            !window.is_null()
                && SDL_GetWindowFlags(window) & (SDL_WINDOW_MINIMIZED | SDL_WINDOW_HIDDEN) != 0
        };
        let now = session::now_us();
        #[cfg(target_vendor = "apple")]
        let before = self.unseen;
        let pass = self.unseen.pass(away, needed);
        #[cfg(target_vendor = "apple")]
        if let Some(paused) = self.unseen.link_pause(before)
            && let Some(link) = &mut self.macos_display_link
        {
            link.pause(paused);
        }
        match pass {
            Pass::Draw => false,
            Pass::DrawAnew => {
                self.needs_redraw = true;
                if let Some(kept) = &mut self.skipped_picture {
                    // It waited for the window, not for this device: no decode time means that it
                    // counts in no latency.
                    kept.decoded.ready_us = 0;
                    self.skipped.draw_at(now);
                }
                false
            }
            Pass::Rest => {
                while let (Some(picture), _) = self.pacer.take_due(now) {
                    // PyroWave's and packed pictures lie in the decoder's own few buffers, and
                    // each of them is whole: the next one does.
                    let keeps = picture.decoded.setup.chroma_packing == 0
                        && picture.decoded.setup.format & VIDEO_FORMAT_MASK_PYROWAVE == 0;
                    self.skipped_picture = keeps.then_some(picture);
                }
                self.skipped.rest();
                self.needs_redraw = false;
                self.overlay_redraw_at = None;
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Pass, Unseen};

    #[test]
    fn the_link_runs_through_a_still_desktop_and_resumes_on_the_first_visible_pass() {
        let mut unseen = Unseen::default();
        let mut pass = |away, needed| {
            let before = unseen;
            (unseen.pass(away, needed), unseen.link_pause(before))
        };
        // The last timestamp before two minutes of stillness would be too old. A new picture
        // just after a tick would miss that tick's target if it had to wake the link first.
        use crate::mac_display::DisplayLatch;
        use crate::stream::macos_metal_present::PromotionPacer;
        let mut latch = DisplayLatch {
            timestamp_secs: 1.0,
            target_timestamp_secs: 1.0 + 1.0 / 120.0,
            duration_secs: 1.0 / 120.0,
        };
        let timing = |sample| PromotionPacer::phase_timing(sample, 121.001, 121_001_000);
        assert!(timing(latch).is_none());
        for tick in 1..=14_400 {
            assert_eq!(pass(false, false), (Pass::Draw, None));
            latch.timestamp_secs = 1.0 + f64::from(tick) / 120.0;
            latch.target_timestamp_secs = latch.timestamp_secs + latch.duration_secs;
        }
        assert_eq!(timing(latch), Some((121_000_000, 8_333_333)));
        assert_eq!(pass(true, false), (Pass::Rest, Some(true)));
        for _ in 1..14_400 {
            assert_eq!(pass(true, false), (Pass::Rest, None));
        }
        assert_eq!(pass(false, false), (Pass::DrawAnew, Some(false)));
        assert_eq!(pass(true, false), (Pass::Rest, Some(true)));
        assert_eq!(pass(true, true), (Pass::DrawAnew, Some(false)));
    }

    #[test]
    fn a_minimized_stream_rests_and_draws_anew_when_it_is_back() {
        let mut unseen = Unseen::default();
        assert_eq!(unseen.pass(false, false), Pass::Draw);
        assert_eq!(unseen.pass(true, false), Pass::Rest);
        assert_eq!(unseen.pass(true, false), Pass::Rest);
        assert!(unseen.resting());
        assert_eq!(unseen.pass(false, false), Pass::DrawAnew);
        assert_eq!(unseen.pass(false, false), Pass::Draw);
    }

    #[test]
    fn the_first_picture_and_a_screenshot_are_drawn_all_the_same() {
        let mut unseen = Unseen::default();
        assert_eq!(unseen.pass(true, true), Pass::Draw, "the first picture");
        assert_eq!(unseen.pass(true, false), Pass::Rest);
        assert_eq!(unseen.pass(true, true), Pass::DrawAnew, "a screenshot");
        assert_eq!(unseen.pass(true, false), Pass::Rest);
        assert!(unseen.resting());
    }
}
