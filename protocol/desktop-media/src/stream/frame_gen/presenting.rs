//! What a presenter keeps for frame generation from one present to the next, and what it decides
//! with that: whether the loop fills a refresh now, and what of the stream a present showed. Free of
//! SDL and of the graphics chip, so that the tests run the loop's own steps.

use nightjar_core::frame_gen::Method;
use nightjar_core::reprojection::Plan;

use super::timing::{Rhythm, Screen, Shows};
use super::{Arrival, FrameGen, Off};

/// Until the next look for a motion that is still searched for, where its end wakes nothing.
const LOOK_AGAIN_US: u64 = 1_000;
/// What the graphics chip needs for a generated picture after its present was made.
const DRAW_US: u64 = 1_000;
/// Draws the time of the next one is told from: about a second of a stream.
const DRAWS: usize = 64;
/// Draws of the stream's own pictures that have to be known before the first generated one: they take
/// the same way. The first of a stream are slower, and not of the kind to come.
const LEARN: usize = 32;

/// When the PC made the pictures, from their 90 kHz times, which wrap every 13 hours.
#[derive(Clone, Copy, Debug, Default)]
struct HostClock(Option<(u32, u64)>);

impl HostClock {
    fn us(&mut self, rtp: u32) -> u64 {
        let us = match self.0 {
            // It starts anywhere, and a picture may be older than the one before.
            None => 1_000_000,
            Some((last, us)) => {
                let ticks = i64::from(rtp.wrapping_sub(last) as i32);
                us.saturating_add_signed(ticks * 100 / 9)
            }
        };
        self.0 = Some((rtp, us));
        us
    }
}

/// A picture of the stream's own that went to the display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shown {
    pub number: u32,
    /// Its 90 kHz time.
    pub rtp: u32,
    /// Its size encoded, 0 when not known.
    pub bytes: u32,
    /// When it was decoded.
    pub ready_us: u64,
}

/// What the platform knows about the next refresh to fill ([`Presenting::due_us`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Nothing of its own: [`FrameGen`] goes by the stream's pictures and [`Screen`].
    ByScreen,
    /// It knows the display's refreshes: when to begin drawing for the next one that is free.
    At(Option<u64>),
}

/// How long this thread draws a picture, in which no other goes out.
#[derive(Clone, Copy, Debug)]
struct Draws {
    last: [u64; DRAWS],
    count: usize,
    /// The longest a generated one took lately.
    generated_us: u64,
}

impl Default for Draws {
    fn default() -> Self {
        Self {
            last: [0; DRAWS],
            count: 0,
            generated_us: 0,
        }
    }
}

impl Draws {
    fn drew(&mut self, took_us: u64) {
        self.last[self.count % DRAWS] = took_us;
        self.count += 1;
    }

    fn generated(&mut self, took_us: u64) {
        self.generated_us = self.generated_us.max(took_us);
    }

    /// A picture later. Forgotten by half in 350: one slow draw does not end it, and a slow chip is
    /// not tried again and again.
    fn forget_slowly(&mut self) {
        self.generated_us -= self.generated_us / 512;
    }

    /// What one takes as a rule.
    fn usual_us(&self) -> u64 {
        let mut last = self.last;
        let known = &mut last[..self.count.min(DRAWS)];
        known.sort_unstable();
        known.get(known.len() / 2).copied().unwrap_or(0)
    }

    /// The time to count on for the next one; None until it is known.
    fn next_us(&self) -> Option<u64> {
        let known = self.count >= LEARN;
        let most = self.last.iter().max().copied().unwrap_or(0);
        known.then(|| (most + most / 2).max(self.generated_us))
    }
}

/// Frame generation in a presenter. `G` is the platform's renderer for it.
#[derive(Debug)]
pub struct Presenting<G> {
    pub shared: FrameGen,
    pub generator: G,
    pub screen: Screen,
    rhythm: Rhythm,
    clock: HostClock,
    /// The picture the draws read is the one the last present of a new picture showed. Not from the
    /// upload of the next one until its present: that motion is not its own.
    current: bool,
    /// The one uploaded last is taken for the held picture again, which the PC sent once more: its first
    /// draw is moved on like the refreshes before it.
    again: bool,
    fills: bool,
    /// The platform chose the refresh, and tells itself when it is too late for it.
    chosen: bool,
    begun_us: u64,
    draws: Draws,
    /// No refresh is filled before this: the display did not take the last one.
    not_before_us: u64,
    /// Generated pictures drawn but not presented: too late, or the display took none.
    late: u32,
    refused: u32,
    /// Object-motion weights for the current draw and the last accepted present.
    /// A refusal leaves the latter alone. A fallback shows no object motion.
    residual_draw: f32,
    residual_shown: f32,
    residual_filtered: u32,
    residual_attempts: u32,
    residual_presents: u32,
    /// Which ways of showing were named in the log. A display that follows the pictures may change often.
    said: [bool; 3],
}

impl<G> Presenting<G> {
    pub fn new(generator: G, refresh_us: u64, method: Method) -> Self {
        Self {
            shared: FrameGen::new(method),
            generator,
            screen: Screen {
                refresh_us,
                shows: Shows::AtOnce,
                refreshed_us: None,
            },
            rhythm: Rhythm::default(),
            clock: HostClock::default(),
            current: false,
            again: false,
            fills: false,
            chosen: false,
            begun_us: 0,
            draws: Draws::default(),
            not_before_us: 0,
            late: 0,
            refused: 0,
            residual_draw: 0.0,
            residual_shown: 0.0,
            residual_filtered: 0,
            residual_attempts: 0,
            residual_presents: 0,
            said: [false; 3],
        }
    }

    /// The display of the moment, as the presents are made for it. One that is thought to keep its own
    /// refreshes and does not is told by them.
    pub fn read_screen(&mut self, mut screen: Screen) {
        if let (Shows::AtRefresh, Some(at_us)) = (screen.shows, screen.refreshed_us) {
            self.rhythm.refreshed(at_us, screen.refresh_us);
            if self.rhythm.follows() {
                screen.shows = Shows::Follows;
            }
        }
        if screen.shows != self.screen.shows {
            if !std::mem::replace(&mut self.said[screen.shows as usize], true) {
                eprintln!(
                    "frame generation: the screen shows pictures {}",
                    screen.shows.name()
                );
            }
            self.shared.screen_changed();
        }
        self.shared.keeps_grid(screen.shows == Shows::AtRefresh);
        self.screen = screen;
    }

    fn ready(&self) -> bool {
        self.current && self.shared.on()
    }

    /// When the loop has to ask [`Self::begin`] again. `waiting`: when a picture that is already
    /// here is to be shown. `polls`: the motion of the one on the screen is not found yet, and nothing
    /// wakes the loop when it is.
    pub fn due_us(
        &self,
        now_us: u64,
        waiting: Option<u64>,
        next: Next,
        polls: bool,
    ) -> Option<u64> {
        if !self.ready() {
            return None;
        }
        let due = match next {
            Next::At(due) => due,
            Next::ByScreen if polls => Some(now_us + LOOK_AGAIN_US),
            // What does not fit then does not fit later.
            Next::ByScreen => self
                .shared
                .due_us(self.presents_us(now_us), &self.screen, waiting)
                .map(|due| due.saturating_sub(self.presents_us(0)))
                .map(|due| due.max(self.not_before_us))
                .filter(|&due| self.fits(due.max(now_us), waiting)),
        };
        due.map(|due| due.max(self.not_before_us))
    }

    /// When a draw begun at `now_us` is presented, where that says which refresh it is shown at.
    fn presents_us(&self, now_us: u64) -> u64 {
        if self.shared.by_the_screen() {
            now_us + self.draws.usual_us()
        } else {
            now_us
        }
    }

    /// Whether a generated picture begun at `now_us` is out of the next one's way when it is done.
    fn fits(&self, now_us: u64, waiting: Option<u64>) -> bool {
        let Some(draw_us) = self.draws.next_us() else {
            return false;
        };
        if self.shared.by_the_screen() {
            return (self.shared).fills(self.presents_us(now_us), &self.screen, waiting);
        }
        // The next picture is expected at its present, and has to be drawn before.
        let done_us = now_us + draw_us + draw_us.max(DRAW_US);
        self.shared.fills(now_us, &self.screen, waiting)
            && self.shared.fills(done_us, &self.screen, waiting)
    }

    /// The time to count on for this thread's next draw, None until it is known: for a platform that
    /// chooses the refreshes itself.
    pub fn draw_us(&self) -> Option<u64> {
        self.draws.next_us()
    }

    /// Until when a redraw waits at `now_us` that shows no new picture: every refresh is in use, so
    /// one of its own would put the stream's next picture behind it. That one, or a generated one
    /// before it, shows what changed. None when it goes out now.
    pub fn redraw_waits_us(&self, now_us: u64, waiting: Option<u64>) -> Option<u64> {
        if !self.ready() {
            return None;
        }
        let draw_us = self.draws.next_us().unwrap_or(DRAW_US);
        let done_us = now_us + draw_us + draw_us.max(DRAW_US);
        self.shared
            .in_the_way_us(now_us, done_us, &self.screen, waiting)
    }

    /// A pass of the loop drew the picture and what lies over it in `took_us`, its waits not counted.
    pub fn drew(&mut self, took_us: u64) {
        self.draws.drew(took_us);
    }

    /// Whether this pass of the loop shows the held picture moved on, in a refresh no other is for.
    /// `idle`: it has nothing else to present, or a redraw that waits
    /// ([`Self::redraw_waits_us`]). `own` is the platform's answer where it knows the
    /// display's refreshes.
    pub fn begin(
        &mut self,
        now_us: u64,
        idle: bool,
        waiting: Option<u64>,
        own: Option<bool>,
    ) -> bool {
        self.residual_draw = 0.0;
        self.chosen = own.is_some();
        self.fills = idle
            && self.ready()
            && now_us >= self.not_before_us
            && own.unwrap_or_else(|| self.fits(now_us, waiting));
        self.begun_us = now_us;
        self.fills
    }

    /// Whether the present under way fills a refresh ([`Self::begin`]).
    pub fn filling(&self) -> bool {
        self.fills
    }

    /// Whether the generated picture, drawn by now, can still go out without being in the way of the
    /// next one: its refresh may have passed meanwhile.
    pub fn in_time(&mut self, now_us: u64, waiting: Option<u64>) -> bool {
        self.draws.generated(now_us.saturating_sub(self.begun_us));
        let in_time = self.chosen
            || self
                .shared
                .makes_it(now_us, &self.screen)
                .unwrap_or_else(|| (self.shared).fills(now_us + DRAW_US, &self.screen, waiting));
        self.late += u32::from(!in_time);
        in_time
    }

    /// The display took no present for this refresh. Another one now would be in the next picture's
    /// way.
    pub fn refused(&mut self, now_us: u64) {
        self.fills = false;
        self.refused += 1;
        self.not_before_us = now_us + self.screen.refresh_us;
    }

    /// The draws read another picture from here on, of `bytes` encoded ones (0: not known).
    pub fn uploaded(&mut self, bytes: u32) {
        self.current = false;
        self.again = self.shared.expects_again(bytes);
    }

    /// How far on a draw that is seen at `at_us` shows its picture. `new` for a picture's first: 0 unless
    /// it is taken for the held one again. `covered` when only the camera can be trusted.
    pub fn phase(&mut self, at_us: u64, new: bool, covered: bool) -> f32 {
        let moves = if new { self.again } else { self.current };
        let at_us = self.presents_us(at_us);
        self.shared.draw(at_us, &self.screen, covered || !moves)
    }

    /// The weight to compare with the next draw, only while this pair can
    /// update a stationary view and the display can take another present.
    pub fn residual_shown(&self, now_us: u64) -> Option<f32> {
        (self.current
            && now_us >= self.not_before_us
            && self.shared.on()
            && self.shared.schedule.adjacent_pair()
            && self.shared.schedule.phase_at(now_us, &self.screen) > 0.0)
            .then_some(self.residual_shown)
    }

    /// Apply Motion Cover's choice only at the shader boundary. The presentation
    /// scheduler still sees ordinary time in picture periods.
    pub fn draw_phase(&mut self, at_us: u64, new: bool, plan: Plan) -> f32 {
        let requested = matches!(plan, Plan::Residual(_));
        let plan = if plan != Plan::Ordinary && (new || !self.shared.schedule.adjacent_pair()) {
            Plan::CameraOnly
        } else {
            plan
        };
        let phase = self.phase(at_us, new, plan == Plan::CameraOnly);
        self.residual_draw = match plan {
            Plan::Residual(weight) if phase > 0.0 => weight,
            _ => 0.0,
        };
        if requested {
            if self.residual_draw > 0.0 {
                self.residual_attempts += 1;
            } else {
                self.residual_filtered += 1;
            }
        }
        plan.shader_phase(phase)
    }

    /// The draw could not move its picture on after all.
    pub fn drawn_as_it_came(&mut self, at_us: u64) {
        self.residual_draw = 0.0;
        self.shared.draw(at_us, &self.screen, true);
    }

    /// A present is seen from `at_us` on, `new` the picture of the stream's own that it shows for the
    /// first time. Before the search for that one's motion begins.
    pub fn presented(&mut self, at_us: u64, new: Option<Shown>) {
        let residual = std::mem::take(&mut self.residual_draw);
        if let Some(new) = new {
            let host_us = self.clock.us(new.rtp);
            let new = Arrival {
                number: new.number,
                host_us,
                bytes: new.bytes,
                again: std::mem::take(&mut self.again),
            };
            self.shared.picture(new, at_us, &self.screen);
            self.current = true;
            self.draws.forget_slowly();
        } else if !self.current {
            return;
        }
        self.residual_shown = residual;
        if residual > 0.0 && new.is_none() {
            self.residual_presents += 1;
        }
        self.shared.presented(at_us, new.is_some());
    }

    /// The presenter draws something else than this one's held picture alone (split screen).
    pub fn set_aside(&mut self) {
        self.current = false;
        self.again = false;
        self.shared.set_aside();
    }

    /// What came of it, for the log at the stream's end.
    pub fn summary(&self) -> String {
        format!(
            "{}, {} not in time, {} not presented, {} us to draw one, \
             {} residual plans filtered, {} residual draw attempts, {} residual presents",
            self.shared.summary(),
            self.late,
            self.refused,
            self.draws.next_us().unwrap_or(0),
            self.residual_filtered,
            self.residual_attempts,
            self.residual_presents
        )
    }

    /// Whether there is anything to do for the stream's pictures.
    pub fn wanted(&self) -> bool {
        self.shared.state().is_ok()
    }

    pub fn turn_off(&mut self, why: Off) {
        self.shared.turn_off(why);
    }
}

#[cfg(test)]
mod desktop_tests;
#[cfg(test)]
mod tests;
