//! The held picture again while the pointer moves over it, for a VRR screen under Wayland and Windows.
//!
//! The desktop's compositor draws the pointer, where it is when the screen refreshes. A fixed-rate
//! screen refreshes for a pointer move alone. On a VRR screen KWin leaves the refreshes to a window
//! that draws 30 pictures a second or more: a moved pointer shows with the window's next picture, or
//! when the screen refreshes by itself at its lowest rate, 20 ms after the last on a 48 to 120 Hz TV.
//! The PC sends no picture for a move of a pointer this device draws, and repeats a still desktop at
//! 48 fps, with a pause of 67 ms after a change (its `StillRefresh`). So the pointer took steps of 8
//! to 20 ms, one unlike the other.
//!
//! The stream presents the picture on the screen again while the pointer moves, at most once a
//! refresh. Over a PC that stands still that is every refresh: the pointer moves as evenly as on a
//! fixed-rate screen, and a change on the desktop waits for the rest of one refresh at most, as it
//! would there; on Windows for one more, where a present for the pointer waits already. A pause
//! followed by a repeat tells that it stands still. A repeat takes exactly as many bytes as the picture
//! before. So do some pictures of a game, as sizes count whole packets, but those come sooner than the
//! PC repeats, or without a pause before them.
//!
//! A running game's picture must not wait. A present keeps the screen busy for one refresh, so one
//! goes out only where that is over before the next picture, going by the shortest of the last few
//! times between pictures, or once that picture is late by more than a doubled frame. Pictures at
//! 60 fps on a 120 Hz screen leave no room for any. Below 30 fps none goes out: KWin refreshes for the
//! pointer there itself, until presents of the window's take that over.
//!
//! Frame generation moves the pointer with the pictures it presents in between. None goes out for the
//! pointer until that has come to rest, over a view that stands still.
//!
//! Windows shows a moved pointer with the screen's next refresh too, and no move starts one: over a
//! desktop that stood still a 240 Hz VRR monitor refreshed 96 times a second, 5 to 17 ms apart, as
//! often as the graphics driver repeated the last picture by itself, whether the pointer moved or not
//! (25 December 2026). It leaves no rate to the compositor ([`PointerRefresh::new`]). A present that
//! waited there for the end of the scan under way had its drawing still before it, 2.6 ms on a
//! graphics card with nothing else to do, and every refresh came that much late. So it goes out that
//! much before the end, with sync interval 1, which shows it right there ([`turn`]). One for a screen
//! that waits takes it too: the screen may refresh by itself before that one is drawn.

#[cfg(any(windows, test))]
use super::scan_sync;

/// The times between pictures that tell when the next one comes at the earliest.
const LAST: usize = 4;
/// How much earlier than that it may come (µs).
const EARLY_US: u64 = 1_000;
/// Pictures further apart than this are no game, video or animation (the PC's `LIVE`, 60 ms, less
/// some jitter): the PC stands still (µs).
const PAUSE_US: u64 = 55_000;
/// The PC repeats a picture 48 times a second at the most: one that comes sooner is a new one, whatever
/// its size (µs).
const REPEAT_US: u64 = 18_000;
/// This many changed pictures in a row are no effect under the pointer: something runs.
const RUNS: u32 = 12;
/// Changed pictures further apart than this are no effect either, but a game or a film below 40 fps:
/// two do (µs).
const SLOW_US: u64 = 24_000;
/// The compositor refreshes for the pointer by itself where the window's pictures are further apart
/// than this on average (KWin's `RenderLoop::repaintDriver`), over about so many of them (µs).
const OWN_US: u64 = 33_333;
const MEAN: u64 = 100;
/// A refresh at 120 Hz or more, which a picture of a desktop may wait for (µs).
const SHORT_US: u64 = 8_400;
/// How soon the scan line is read again for a present that has not started its scan yet (µs).
#[cfg(any(windows, test))]
const LANDS_US: u64 = 300;
/// None goes out so soon after a scan began (ns): which of the two came first tells whether the scan
/// is that present's ([`Scan::owed`]).
#[cfg(any(windows, test))]
const BEGUN_NS: u64 = 300_000;
/// How much longer than at the median a present may take to its scan and still make it (ns).
#[cfg(any(windows, test))]
const SPARE_NS: u64 = 1_000_000;
/// The longest refresh of a screen whose range begins high (ns). Drivers repeat a picture about halfway
/// between the shortest and the longest: on a 48 to 240 Hz monitor after 11.4 ms.
#[cfg(any(windows, test))]
const LONGEST_NS: u64 = 16_667_000;
/// After so many presents in a row for the pointer one counts as in doubt, whatever is known: should one
/// too many be on its way, that ends it.
#[cfg(any(windows, test))]
const ROW: u32 = 480;
/// How long after a move the pointer still counts as moving, so a mouse that reports less often
/// than the screen refreshes leaves no refresh out (µs).
const MOVING_US: u64 = 50_000;

/// The screen's scan as a present for the pointer meets it on Windows (times in ns).
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug)]
pub struct Scan {
    /// How long one takes.
    pub whole_ns: u64,
    /// How much of the one under way is left; None while the screen waits for a present.
    pub left_ns: Option<u64>,
    /// When this was read (µs on the session clock). How long before that the last one began, and the
    /// last present went out.
    pub read_us: u64,
    pub since_ns: u64,
    pub since_present_ns: u64,
    /// Whether that one went out with sync interval 1.
    pub latched: bool,
    /// Which scans after it are not its own.
    pub others: Others,
}

/// Which scans after a present are another's, which it waits behind, by how long after it they began
/// (ns).
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Others {
    /// Those that began sooner are: of a present before it.
    pub before_ns: u64,
    /// Those that began from here to there may be: a refresh of the screen's own ([`Scan::own_ns`]).
    /// Nothing tells whose it is until it is over, and the present drawn.
    pub from_ns: u64,
    pub to_ns: u64,
    /// The latest that it is drawn.
    pub drawn_ns: u64,
}

#[cfg(any(windows, test))]
impl Others {
    /// The same for a present that went out so long after the reading they count from.
    fn after(self, ns: u64) -> Self {
        Self {
            before_ns: self.before_ns.saturating_sub(ns),
            from_ns: self.from_ns.saturating_sub(ns),
            ..self
        }
    }
}

#[cfg(any(windows, test))]
impl Scan {
    /// Whether the last present has not started its scan yet.
    pub fn owed(&self) -> bool {
        if self.left_ns.is_none() && !self.latched {
            // One with tearing is on the screen once it is drawn, also in a scan that began before it.
            let drawn = self.since_present_ns >= self.others.drawn_ns;
            return scan_sync::on_its_way(self.since_ns, self.since_present_ns, self.whole_ns)
                || self.before() && !drawn
                || self.behind();
        }
        self.before() || self.behind()
    }

    /// Whether the scan began before the last present.
    fn before(&self) -> bool {
        self.since_ns > self.since_present_ns + BEGUN_NS / 2
    }

    /// The latest that a present is drawn which takes `landing_ns` at the median. On a still desktop
    /// the graphics card may be slower than it was for a game's pictures.
    fn latest_ns(landing_ns: u64) -> u64 {
        landing_ns + (2 * SPARE_NS).max(landing_ns / 4)
    }

    /// How long after a scan began the screen may refresh by itself. One that begins sooner is that of
    /// a present, however long its drawing takes.
    fn alone_ns(&self) -> u64 {
        ((self.whole_ns + LONGEST_NS) * 45 / 100).max(self.whole_ns * 11 / 10)
    }

    /// How long after the reading it may.
    fn own_ns(&self) -> u64 {
        self.alone_ns().saturating_sub(self.since_ns)
    }

    /// [`Scan::others`] of a present that goes out now, by the median time to its scan, where none
    /// waits before it.
    fn maybe_alone(&self, landing_ns: u64) -> Others {
        Others {
            before_ns: 0,
            from_ns: self.own_ns(),
            to_ns: scan_sync::LANDING_LIMIT_NS,
            drawn_ns: Self::latest_ns(landing_ns),
        }
    }

    /// How long after the last present the scan began.
    fn began_ns(&self) -> u64 {
        self.since_present_ns.saturating_sub(self.since_ns)
    }

    /// Whether the last present waits behind another's scan that began after it, or may do so.
    fn behind(&self) -> bool {
        let began_ns = self.began_ns();
        !self.before() && (began_ns < self.others.before_ns || self.maybe_behind(began_ns))
    }

    /// Whether that is one that may be the screen's own.
    fn maybe_behind(&self, began_ns: u64) -> bool {
        (self.others.from_ns..self.others.to_ns).contains(&began_ns)
            && (self.since_ns < self.whole_ns + BEGUN_NS
                || self.since_present_ns < self.others.drawn_ns)
    }
}

/// What a present for the pointer does about it.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    /// It goes out: the screen waits for one.
    Now,
    /// It goes out: drawn by the end of the scan under way, it starts the next one right there.
    Next,
    /// The scan line is read again so much later (µs).
    In(u64),
}

/// A present that takes `landing_ns` to its scan: never a second one behind one that waits, and none
/// into a scan with much of it left, where a picture that comes meanwhile would wait for both.
#[cfg(any(windows, test))]
pub fn turn(scan: &Scan, landing_ns: u64) -> Turn {
    let early_ns = landing_ns + SPARE_NS;
    match scan.left_ns {
        Some(left_ns) if scan.owed() => Turn::In(left_ns.div_ceil(1_000) + LANDS_US),
        Some(left_ns) if left_ns > early_ns => Turn::In((left_ns - early_ns).div_ceil(1_000)),
        Some(_) if scan.since_ns < BEGUN_NS => Turn::In((BEGUN_NS - scan.since_ns).div_ceil(1_000)),
        Some(_) => Turn::Next,
        None if scan.owed() && scan.since_present_ns < scan_sync::LANDING_LIMIT_NS => {
            Turn::In(LANDS_US)
        }
        None => Turn::Now,
    }
}

/// When the held picture is presented again for the pointer. Times are µs on the session clock.
#[derive(Debug, Default)]
pub struct PointerRefresh {
    /// However few pictures come, nobody else refreshes the screen for the pointer.
    alone: bool,
    /// The pointer's position at the last look.
    at: Option<(f32, f32)>,
    /// Until when it counts as moving.
    moving_until_us: Option<u64>,
    presented_us: Option<u64>,
    /// No present goes out before: the screen is busy ([`Turn::In`]).
    busy_until_us: u64,
    /// This one goes out with sync interval 1, and the last present was one for the pointer that did.
    #[cfg(any(windows, test))]
    latches: bool,
    #[cfg(any(windows, test))]
    latched: bool,
    /// [`Scan::others`] of the coming present, by how long after the reading at `read_us`, and of the
    /// last one.
    #[cfg(any(windows, test))]
    next_others: Others,
    #[cfg(any(windows, test))]
    read_us: u64,
    #[cfg(any(windows, test))]
    others: Others,
    /// How many since the last one that any scan may be another's for.
    #[cfg(any(windows, test))]
    row: u32,
    /// When the last picture of the stream's own was presented.
    picture_us: Option<u64>,
    /// The last times between two of them, the newest last; 0 until there were as many.
    intervals_us: [u64; LAST],
    /// The encoded size of the last picture; 0 when it is not known.
    bytes: u32,
    /// There was a pause since something ran.
    paused: bool,
    /// The PC stands still: a repeat came after such a pause.
    still: bool,
    /// Changed pictures since, each repeat taking one back; `RUNS` mean that something runs.
    changes: u32,
    /// The mean time between pictures, over about `MEAN` of them.
    mean_us: u64,
    /// Presents made for the pointer.
    #[cfg(any(windows, target_os = "linux"))]
    pub count: u64,
}

impl PointerRefresh {
    /// `alone`: nobody else refreshes the screen for the pointer, as KWin does below 30 fps.
    pub fn new(alone: bool) -> Self {
        Self {
            alone,
            ..Self::default()
        }
    }

    /// The pointer the desktop draws over the picture; None while it draws none there.
    pub fn look(&mut self, at: Option<(f32, f32)>, now_us: u64) {
        match (self.at, at) {
            (Some(before), Some(now)) if before == now => {}
            (Some(_), Some(_)) => self.moving_until_us = Some(now_us + MOVING_US),
            // It has just come over the picture, or has gone: the desktop draws that itself.
            _ => self.moving_until_us = None,
        }
        self.at = at;
        #[cfg(any(windows, test))]
        {
            (self.latches, self.next_others) = (false, Others::default());
        }
    }

    /// A present was issued at `at_us`: of a new picture of the stream's, of so many bytes encoded
    /// (0 when that is not known), or of the held one (None).
    pub fn presented(&mut self, at_us: u64, picture: Option<u32>) {
        self.presented_us = Some(at_us);
        #[cfg(any(windows, test))]
        {
            self.latched = std::mem::take(&mut self.latches);
            // Drawing it took a while since the reading.
            let since_ns = at_us.saturating_sub(self.read_us) * 1_000;
            self.others = std::mem::take(&mut self.next_others).after(since_ns);
        }
        let Some(bytes) = picture else { return };
        let repeat = bytes != 0 && bytes == std::mem::replace(&mut self.bytes, bytes);
        let Some(before) = self.picture_us.replace(at_us) else {
            // A desktop that stands still is repeated from the first picture on, without a pause.
            self.paused = true;
            return;
        };
        let interval = at_us.saturating_sub(before);
        self.intervals_us.rotate_left(1);
        self.intervals_us[LAST - 1] = interval;
        self.mean_us = if self.mean_us == 0 {
            interval.min(REPEAT_US)
        } else {
            (self.mean_us * (MEAN - 1) + interval.min(100_000)) / MEAN
        };
        if interval >= PAUSE_US {
            // Or a game's hitch: the repeats after it tell.
            self.paused = true;
            self.changes = 0;
        } else if repeat && interval >= REPEAT_US {
            self.still |= self.paused;
            self.changes = self.changes.saturating_sub(1);
        } else {
            let weight = if interval > SLOW_US { RUNS / 2 } else { 1 };
            self.changes = (self.changes + weight).min(RUNS);
            if self.changes == RUNS {
                self.still = false;
                self.paused = false;
            }
        }
    }

    /// The PC stands still, as far as its pictures tell: it repeats the last one.
    #[cfg(target_os = "linux")]
    pub fn stands_still(&self) -> bool {
        self.still
    }

    /// A present the display took none of: tried again a refresh later, if still wanted.
    pub fn refused(&mut self, at_us: u64) {
        self.presented_us = Some(at_us);
    }

    /// The scan line was read: whether the present that is due goes out. Without a reading nothing
    /// says whether the last one is on the screen: none goes out until a refresh later. Nor does one on
    /// a graphics card that may still draw it when it is no longer waited for: that would be busy with
    /// nothing else, for few more refreshes than the screen does by itself.
    #[cfg(any(windows, test))]
    pub fn goes_out(
        &mut self,
        scan: Option<&Scan>,
        landing_ns: u64,
        refresh_us: u64,
        now_us: u64,
    ) -> bool {
        let scan = scan.filter(|_| Scan::latest_ns(landing_ns) <= scan_sync::LANDING_LIMIT_NS);
        let turn = scan.map_or(Turn::In(refresh_us), |scan| turn(scan, landing_ns));
        if let Some(scan) = scan.filter(|scan| scan.behind())
            && scan.began_ns() >= scan.others.before_ns
        {
            // The one after this scan is its own.
            self.others.to_ns = scan.began_ns() + scan.whole_ns / 2;
        }
        if let Turn::In(us) = turn {
            self.busy_until_us = now_us + us;
            return false;
        }
        self.latches = true;
        self.read_us = scan.map_or(now_us, |scan| scan.read_us);
        self.next_others = scan.map_or_else(Others::default, |scan| scan.maybe_alone(landing_ns));
        self.row += 1;
        if self.row > ROW {
            (self.next_others.from_ns, self.next_others.to_ns) = (0, Scan::latest_ns(landing_ns));
            self.row = 0;
        }
        true
    }

    /// Whether the present that goes out now takes sync interval 1.
    #[cfg(any(windows, test))]
    pub fn latches(&self) -> bool {
        self.latches
    }

    /// Whether the last present was one for the pointer that still waits to be on the screen.
    #[cfg(any(windows, test))]
    fn waits(&self, scan: &Scan) -> bool {
        self.latched && scan.owed()
    }

    /// Whether the picture that goes out now goes behind one that waits.
    #[cfg(any(windows, test))]
    fn goes_behind(&mut self, scan: &Scan, landing_ns: u64) -> bool {
        self.read_us = scan.read_us;
        self.next_others = scan.maybe_alone(landing_ns);
        if !self.waits(scan) {
            return false;
        }
        // That one's scan begins with the end of this one, or once it is drawn: maybe after one
        // more of the screen's own.
        let latest_ns = Scan::latest_ns(landing_ns);
        let near = self.others.from_ns < latest_ns;
        let own_ns = if near { scan.whole_ns } else { 0 };
        let drawn_ns = latest_ns.saturating_sub(scan.since_present_ns);
        let first_ns = (scan.left_ns.filter(|&left| left >= drawn_ns)).unwrap_or(drawn_ns + own_ns);
        self.next_others.before_ns = first_ns + scan.whole_ns / 2;
        // Else this one is that already, or the screen's own.
        if scan.before() {
            self.next_others.from_ns = scan.left_ns.unwrap_or(0) + scan.alone_ns();
        }
        true
    }

    /// When the held picture goes out again on a screen with this refresh; None: not at all.
    pub fn due_us(&self, refresh_us: u64, now_us: u64) -> Option<u64> {
        if self.moving_until_us.is_none_or(|until| now_us >= until) {
            return None;
        }
        if !self.alone && self.mean_us > OWN_US {
            return None;
        }
        // Where the scan line keeps the presents apart, it is read a little before: one that also
        // starts a little late for its own turn would miss refreshes.
        let early_us = if self.alone { EARLY_US } else { 0 };
        let due = (self.presented_us? + refresh_us - early_us).max(self.busy_until_us);
        if self.still {
            return Some(due);
        }
        let picture = self.picture_us?;
        let shortest = *self.intervals_us.iter().min()?;
        if shortest == 0 {
            return None;
        }
        // From now on, if it was due before the pointer moved.
        if due.max(now_us) + refresh_us + EARLY_US <= picture + shortest {
            return Some(due);
        }
        // A desktop where something changes now and then: nothing says when, and a picture that comes
        // meanwhile waits for a short refresh at the most.
        let longest = *self.intervals_us.iter().max()?;
        let now_and_then = self.mean_us > OWN_US && longest > shortest + shortest / 2;
        if self.alone && now_and_then && refresh_us <= SHORT_US {
            return Some(due);
        }
        // Past a doubled frame, the most common hitch of a game, and by a refresh at the least.
        let last = self.intervals_us[LAST - 1];
        Some(due.max(picture + (last * 5 / 2).max(last + refresh_us)))
    }
}

#[cfg(any(windows, target_os = "linux"))]
mod desktop {
    use super::super::Streaming;
    use super::super::present::PacingMode;
    use super::super::render::refresh_period_us;
    #[cfg(target_os = "linux")]
    use super::EARLY_US;
    #[cfg(windows)]
    use super::{Scan, scan_sync};
    use nightjar_core::session;
    use sdl3_sys::everything::{
        SDL_CursorVisible, SDL_GetMouseFocus, SDL_GetMouseState, SDL_Window,
    };

    impl Streaming {
        /// Looks where the pointer is, once a pass, before anything is drawn.
        pub(in crate::stream) fn look_at_pointer(&mut self, window: *mut SDL_Window) {
            let at = self
                .pointer_needs_refreshes()
                .then(|| {
                    let (mut x, mut y) = (0.0, 0.0);
                    // SAFETY: SDL's mouse state, on the main thread; both pointers are live.
                    let over = unsafe {
                        SDL_GetMouseState(&mut x, &mut y);
                        SDL_GetMouseFocus() == window && SDL_CursorVisible()
                    };
                    over.then_some((x, y))
                })
                .flatten();
            self.pointer_refresh.look(at, session::now_us());
        }

        /// Whether the desktop moves its pointer only with the stream's presents: VRR in charge
        /// under a Wayland desktop, or on Windows once the display check found the screen
        /// refreshing on present. gamescope draws its pointer into its own output and is left
        /// alone, and without a desktop (`kms`) there is none.
        fn pointer_needs_refreshes(&self) -> bool {
            self.first_frame
                && self.screen_follows_window()
                && self.split.is_none()
                && self.plan.vrr
                && self.vrr.display_vrr()
                && self.pacer.mode != PacingMode::Vsync
                && !self.kms_engaged()
        }

        #[cfg(target_os = "linux")]
        fn screen_follows_window(&self) -> bool {
            self.on_wayland
        }

        #[cfg(windows)]
        fn screen_follows_window(&self) -> bool {
            self.race_probe
                .as_ref()
                .is_some_and(|probe| probe.verdict().refreshes_on_present())
        }

        /// When the held picture goes out again for the pointer. A picture that waits goes first, and a
        /// generated one that may still come.
        pub(in crate::stream) fn pointer_due_us(&self) -> Option<u64> {
            let now_us = session::now_us();
            if self.next_picture_us().is_some() || self.frame_gen_moves_on(now_us) {
                return None;
            }
            let due = self
                .pointer_refresh
                .due_us(refresh_period_us(self.active_refresh_hz()), now_us)?;
            // Turns keep the presents apart (`sync_turns`): one that also starts a little late for
            // its own turn would miss refreshes.
            #[cfg(target_os = "linux")]
            let due = if self.turns { due - EARLY_US } else { due };
            Some(due)
        }

        /// Whether the held picture goes out now for the pointer.
        pub(in crate::stream) fn pointer_refreshes(&mut self) -> bool {
            let now = session::now_us();
            if self.pointer_due_us().is_none_or(|due| now < due) {
                return false;
            }
            #[cfg(windows)]
            {
                let scan = self.scan_for_pointer();
                let refresh_us = refresh_period_us(self.active_refresh_hz());
                let landing_ns = self.landing_ns();
                (self.pointer_refresh).goes_out(scan.as_ref(), landing_ns, refresh_us, now)
            }
            #[cfg(not(windows))]
            {
                true
            }
        }

        /// How long a present takes to its scan.
        #[cfg(windows)]
        fn landing_ns(&self) -> u64 {
            let landing_ns = self.scan_tally.landing.median_ns();
            landing_ns.unwrap_or(scan_sync::TEAR_LANDING_NS)
        }

        /// The scan as the last present meets it; None when the scan line says nothing, or is still
        /// that of a screen the window has left.
        #[cfg(windows)]
        fn scan_for_pointer(&self) -> Option<Scan> {
            let probe = self.race_probe.as_ref().filter(|probe| probe.at_window())?;
            let (beam, sample) = (probe.beam()?, probe.before()?);
            let last_us = self.flip_guard.last_flip_us?;
            let read_us = session::now_us();
            Some(Scan {
                read_us,
                whole_ns: beam.scan_ns,
                left_ns: beam.scan_left_ns(&sample),
                since_ns: beam.since_scan_ns(&sample),
                since_present_ns: read_us.saturating_sub(last_us) * 1_000,
                latched: self.flip_guard.last_flip_latched,
                others: self.pointer_refresh.others,
            })
        }

        /// Whether a present for the pointer still waits to be on the screen. A picture goes out
        /// behind it with sync interval 1 then: with tearing it would land in the scan that present
        /// starts.
        #[cfg(windows)]
        pub(in crate::stream) fn pointer_goes_first(&mut self) -> bool {
            let landing_ns = self.landing_ns();
            (self.scan_for_pointer())
                .is_some_and(|scan| self.pointer_refresh.goes_behind(&scan, landing_ns))
        }
    }

    /// Whether this stream's window is on a Wayland desktop other than gamescope.
    #[cfg(target_os = "linux")]
    pub(in crate::stream) fn on_wayland() -> bool {
        crate::sdl::video_driver() == "wayland" && !crate::handheld::gamescope()
    }
}
#[cfg(target_os = "linux")]
pub(super) use desktop::on_wayland;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    const REFRESH: u64 = 8_333;

    /// A mouse that moves all the time over a stream whose pictures come at `pictures`, each a new
    /// one: when the screen got a present, and which of them were pictures.
    fn run(pictures: &[u64]) -> Vec<(u64, bool)> {
        let sized: Vec<_> = pictures.iter().copied().zip(1..).collect();
        run_sized(&sized)
    }

    /// As [`run`], with the pictures' encoded sizes.
    fn run_sized(pictures: &[(u64, u32)]) -> Vec<(u64, bool)> {
        run_at(REFRESH, pictures)
    }

    /// As [`run_sized`], on a screen with this refresh.
    fn run_at(refresh_us: u64, pictures: &[(u64, u32)]) -> Vec<(u64, bool)> {
        run_with(PointerRefresh::default(), refresh_us, pictures)
    }

    fn run_with(
        mut pointer: PointerRefresh,
        refresh_us: u64,
        pictures: &[(u64, u32)],
    ) -> Vec<(u64, bool)> {
        let (mut shown, mut next, mut x) = (Vec::new(), 0, 0.0);
        for now in (0..=pictures.last().unwrap().0 + 100).step_by(100) {
            x += 1.0;
            pointer.look(Some((x, 0.0)), now);
            if next < pictures.len() && now >= pictures[next].0 {
                pointer.presented(now, Some(pictures[next].1));
                next += 1;
                shown.push((now, true));
            } else if pointer
                .due_us(refresh_us, now)
                .is_some_and(|due| now >= due)
            {
                pointer.presented(now, None);
                shown.push((now, false));
            }
        }
        shown
    }

    /// Pictures these times apart (µs).
    fn apart(intervals: impl IntoIterator<Item = u64>) -> Vec<u64> {
        let mut at = 0;
        std::iter::once(0)
            .chain(intervals.into_iter().map(|us| {
                at += us;
                at
            }))
            .collect()
    }

    /// 0 to 1, the same ones in each run.
    fn random() -> impl FnMut() -> f64 {
        let mut seed = 1u64;
        move || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as f64 / (1u64 << 31) as f64
        }
    }

    fn per_second(shown: &[(u64, bool)]) -> f64 {
        shown.len() as f64 * 1e6 / shown.last().unwrap().0 as f64
    }

    fn extra(shown: &[(u64, bool)]) -> usize {
        shown.iter().filter(|s| !s.1).count()
    }

    /// How long each picture waits for a refresh that a present for the pointer started.
    fn waits(shown: &[(u64, bool)]) -> Vec<u64> {
        waits_at(REFRESH, shown)
    }

    fn waits_at(refresh_us: u64, shown: &[(u64, bool)]) -> Vec<u64> {
        shown
            .windows(2)
            .filter(|w| !w[0].1 && w[1].1)
            .map(|w| refresh_us.saturating_sub(w[1].0 - w[0].0))
            .collect()
    }

    fn longest_wait(shown: &[(u64, bool)]) -> u64 {
        waits(shown).into_iter().max().unwrap_or(0)
    }

    #[test]
    fn slow_pictures_leave_room_for_the_pointer_and_never_wait() {
        // 48, 50 and 33 fps.
        for (interval, jitter) in [(20_833, 2_000.0), (20_000, 500.0), (30_000, 500.0)] {
            let mut random = random();
            let pictures = apart(
                (0..400).map(|_| (f64::from(interval) + jitter * (2.0 * random() - 1.0)) as u64),
            );
            let shown = run(&pictures);
            assert!(
                per_second(&shown) > 85.0,
                "{interval}: {}",
                per_second(&shown)
            );
            assert!(
                longest_wait(&shown) <= 100,
                "{interval}: {}",
                longest_wait(&shown)
            );
        }
    }

    #[test]
    fn a_film_leaves_the_pointer_to_the_desktop() {
        // 24 and 25 fps: KWin refreshes for the pointer itself, until the window presents more often.
        for interval in [41_667, 40_000] {
            let pictures = apart((0..600).map(|_| interval));
            let after = pictures[200];
            let shown = run(&pictures);
            assert_eq!(shown.iter().filter(|s| s.0 > after && !s.1).count(), 0);
        }
    }

    #[test]
    fn where_nobody_else_refreshes_for_the_pointer_a_film_gets_presents_between_its_pictures() {
        // On a 240 Hz screen, with every picture of the film still on time.
        for interval in [41_667, 40_000, 100_000] {
            let pictures: Vec<_> = (0..600).map(|n| (n * interval, n as u32 + 1)).collect();
            let shown = run_with(PointerRefresh::new(true), 4_167, &pictures);
            let after = shown.iter().filter(|s| s.0 > pictures[200].0).count() as u64;
            let presents = after * 1_000_000 / (interval * 400);
            assert!(presents > 190, "{interval}: {presents} a second");
            assert!(waits_at(4_167, &shown).iter().all(|&wait| wait <= 100));
        }
    }

    #[test]
    fn a_game_whose_pictures_are_often_the_same_size_is_no_still_desktop() {
        // Sizes count whole packets, so small pictures often have the one before's.
        for refresh_us in [8_333, 6_944, 4_167] {
            for fps in [60, 75, 90, 120] {
                for same in [0.1, 0.4, 0.9, 1.0] {
                    // A hitch as long as the PC's pause now and then.
                    for hitch in [0.0, 0.005] {
                        let mut random = random();
                        let (mut at, mut size) = (0, 1);
                        let pictures: Vec<_> = (0..2_400)
                            .map(|_| {
                                size += u32::from(random() >= same);
                                at += (1e6 / f64::from(fps) + 600.0 * (random() - 0.5)) as u64;
                                at += if random() < hitch { 60_000 } else { 0 };
                                (at, size)
                            })
                            .collect();
                        let waits = waits_at(refresh_us, &run_at(refresh_us, &pictures));
                        let waiting = waits.iter().filter(|&&us| us > 500).count();
                        // None without a hitch, at most the one after it with one.
                        let most = if hitch == 0.0 { 0 } else { 2_400 / 100 };
                        assert!(
                            waiting <= most,
                            "{fps} fps, {refresh_us} µs, {same} the same, {hitch}: {waiting}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_running_game_gets_no_present_in_its_way() {
        // 60, 90 and 120 fps with jitter and doubled frames.
        for fps in [60, 90, 120] {
            for doubled in [0.0, 0.1] {
                let mut random = random();
                let pictures = apart((0..1_200).map(|_| {
                    let frames = if random() < doubled { 2.0 } else { 1.0 };
                    (1e6 / f64::from(fps) * frames + 600.0 * (random() - 0.5)) as u64
                }));
                assert_eq!(extra(&run(&pictures)), 0, "{fps} fps, {doubled} doubled");
            }
        }
        // 40 fps leaves room, but none that a doubled frame would meet. At 30 fps that frame is as
        // long as the PC's pause, and two more pictures may wait until it is clear that a game runs.
        for (interval, most) in [(25_000.0, 0), (33_333.0, 3 * 120)] {
            let mut random = random();
            let pictures = apart(
                (0..1_200).map(|_| (interval * if random() < 0.1 { 2.0 } else { 1.0 }) as u64),
            );
            let waits = waits(&run(&pictures));
            let waiting = waits.iter().filter(|&&us| us > 100).count();
            assert!(waiting <= most, "{interval}: {waiting}");
        }
    }

    #[test]
    fn a_game_with_an_unsteady_rate_hardly_waits() {
        // Any time from 35 to 70 fps for each frame, the worst there is, and one in four doubled,
        // which now and then looks like half the rate for a moment.
        let mut one = random();
        let mut two = random();
        for (pictures, most) in [
            (
                apart((0..3_000).map(|_| (14_286.0 + 14_285.0 * one()) as u64)),
                100,
            ),
            (
                apart((0..3_000).map(|_| if two() < 0.25 { 33_333 } else { 16_667 })),
                20,
            ),
        ] {
            let waits = waits(&run(&pictures));
            let mean = waits.iter().sum::<u64>() / pictures.len() as u64;
            assert!(mean <= most, "{mean} µs");
        }
    }

    /// Pictures of a real stream, how long after the one before (0.1 ms) and how large (100 bytes):
    /// the PC's desktop in PyroWave with nothing but the mouse moving, whose hover effects come in
    /// bursts with pauses between them.
    #[rustfmt::skip]
    const DESKTOP: [(u16, u32); 60] = [
        (207, 16206), (209, 16206), (91, 16220), (211, 16220), (221, 16206), (630, 16206),
        (135, 16220), (209, 16220), (213, 16220), (127, 16206), (672, 16206), (168, 16234),
        (197, 16234), (149, 16206), (678, 16206), (112, 16248), (158, 16248), (87, 9065),
        (86, 16248), (76, 16206), (675, 16206), (72, 16261), (155, 16261), (209, 16261),
        (206, 16261), (82, 16206), (150, 16206), (204, 16206), (204, 16206), (213, 16206),
        (205, 16206), (210, 16206), (207, 16206), (110, 16234), (213, 16234), (211, 16234),
        (207, 16234), (209, 16234), (205, 16234), (158, 16206), (82, 16220), (623, 16206),
        (211, 16206), (213, 16206), (198, 16206), (211, 16206), (207, 16206), (214, 16261),
        (211, 16261), (196, 16261), (211, 16261), (118, 16206), (212, 16206), (212, 16206),
        (246, 16248), (172, 16248), (149, 16206), (677, 16206), (133, 16261), (221, 16261),
    ];

    #[test]
    fn a_real_desktop_moves_the_pointer_every_refresh() {
        let mut at = 0;
        let pictures: Vec<_> = (DESKTOP.iter())
            .map(|&(tenths, bytes)| {
                at += u64::from(tenths) * 100;
                (at, bytes)
            })
            .collect();
        // From the first repeat after the first pause.
        let shown: Vec<_> = (run_sized(&pictures).into_iter())
            .filter(|s| s.0 >= pictures[7].0)
            .collect();
        let longest = shown.windows(2).map(|w| w[1].0 - w[0].0).max().unwrap();
        assert!(longest <= REFRESH + 100, "{longest} µs");
        assert!(longest_wait(&shown) <= REFRESH);
    }

    #[test]
    fn a_desktop_that_stands_still_from_the_start_needs_no_pause_to_tell() {
        let pictures: Vec<_> = (0..100).map(|n| (n * 20_833, 7)).collect();
        assert!(per_second(&run_sized(&pictures)) > 115.0);
    }

    #[test]
    fn a_game_that_starts_on_the_desktop_soon_has_its_refreshes_to_itself() {
        // Still, then a game at the PC's repeat rate or another, with a pause for loading.
        for interval in [8_333, 11_111, 16_667, 20_833, 25_000, 33_333] {
            let mut pictures: Vec<(u64, u32)> = (0..10).map(|n| (n * 20_833, 7)).collect();
            for _ in 0..2 {
                let start = pictures.last().unwrap().0 + 70_000;
                let size = pictures.len() as u32 * 100;
                pictures.extend((0..60).map(|n| (start + u64::from(n) * interval, size + n)));
            }
            // From the first pause on: before it come the repeats, which may wait.
            let first = pictures[10].0;
            let shown: Vec<_> = (run_sized(&pictures).into_iter())
                .filter(|s| s.0 >= first)
                .collect();
            let waiting = waits(&shown).iter().filter(|&&us| us > 100).count();
            assert!(waiting <= 2 * (RUNS as usize + 1), "{interval}: {waiting}");
            let last = pictures[90].0;
            let after: Vec<_> = shown.into_iter().filter(|s| s.0 > last).collect();
            assert!(longest_wait(&after) <= 100, "{interval}");
        }
    }

    #[test]
    fn a_still_pointer_and_one_that_comes_or_goes_ask_for_nothing() {
        const APART: u64 = 20_000;
        let mut pointer = PointerRefresh::default();
        let ask = |pointer: &mut PointerRefresh, at: Option<f32>, now| {
            pointer.look(at.map(|x| (x, 0.0)), now);
            pointer.due_us(REFRESH, now)
        };
        for n in 0..=4 {
            let now = n * APART;
            assert_eq!(ask(&mut pointer, Some(n as f32), now), None, "no rhythm");
            pointer.presented(now, Some(n as u32 + 1));
        }
        let now = 4 * APART;
        let due = Some(now + REFRESH);
        assert_eq!(ask(&mut pointer, Some(5.0), now), due);
        assert_eq!(
            ask(&mut pointer, Some(5.0), now + 1),
            due,
            "it moved just now"
        );
        assert_eq!(
            ask(&mut pointer, Some(5.0), now + MOVING_US),
            None,
            "it rests"
        );
        assert_eq!(ask(&mut pointer, Some(6.0), now), due);
        assert_eq!(ask(&mut pointer, None, now), None, "it went");
        assert_eq!(ask(&mut pointer, Some(7.0), now), None, "it came back");
        assert_eq!(ask(&mut pointer, Some(8.0), now), due);
    }

    #[test]
    fn a_desktop_that_changes_now_and_then_leaves_the_pointer_its_refreshes() {
        // 5 to 50 changes a second on a 240 Hz screen under Windows, each another picture.
        let mut random = random();
        let pictures = apart((0..400).map(|_| 20_000 + (180_000.0 * random()) as u64));
        let pictures: Vec<_> = pictures.into_iter().zip(1..).collect();
        let presents = |alone, refresh_us| {
            let shown = run_with(PointerRefresh::new(alone), refresh_us, &pictures);
            let shown: Vec<_> = (shown.into_iter())
                .filter(|s| s.0 > pictures[100].0)
                .collect();
            let longest = waits_at(refresh_us, &shown).into_iter().max().unwrap_or(0);
            let us = pictures[400].0 - pictures[100].0;
            (shown.len() as u64 * 1_000_000 / us, longest)
        };
        let (rate, longest) = presents(true, 4_167);
        assert!(rate > 230 && longest <= 4_167, "{rate} a second, {longest}");
        // On a slow screen the pictures go first.
        let (rate, longest) = presents(true, 16_667);
        assert!(rate < 50, "{rate} a second, {longest}");
    }

    #[test]
    fn a_present_waits_for_the_scan_under_way() {
        let mut pointer = PointerRefresh::new(true);
        for n in 0..100 {
            pointer.look(Some((n as f32, 0.0)), n * 20_833);
            pointer.presented(n * 20_833, Some(7));
        }
        let last = 99 * 20_833;
        assert_eq!(pointer.due_us(4_167, last), Some(last + 3_167));
        let mut screen = Screen::new(4_167, 11_400);
        (screen.began, screen.last) = (last + 3_000, (last, false));
        let go = |pointer: &mut PointerRefresh, now| {
            let scan = screen.scan(now, Others::default());
            pointer.goes_out(Some(&scan), 2_000_000, 4_167, now)
        };
        assert!(!go(&mut pointer, last + 3_200));
        assert_eq!(pointer.due_us(4_167, last), Some(last + 4_167));
        assert!(go(&mut pointer, last + 4_167));
        // The next present's turn counts from it alone.
        pointer.presented(last + 4_167, None);
        assert_eq!(pointer.due_us(4_167, last + 4_167), Some(last + 7_334));
    }

    /// A VRR screen on Windows under a still desktop (times in µs): it waits for a present after each
    /// scan, but refreshes by itself after a while, and a present's drawing takes a while.
    struct Screen {
        whole: u64,
        own: u64,
        began: u64,
        /// The presents under way: when each went out, when it is drawn, whether with sync interval 1,
        /// and whether it is a picture.
        waits: VecDeque<(u64, u64, bool, bool)>,
        last: (u64, bool),
        scans: Vec<u64>,
        /// Presents for the pointer that went out behind one that waited.
        behind: u32,
        /// How often a picture would have gone out with tearing while one waited, and how often one
        /// landed in a scan of the pointer's.
        missed: u32,
        torn: u32,
        /// Whether the last scan was of a present for the pointer.
        pointers: bool,
        /// How long each picture took to its scan.
        pictures: Vec<u64>,
        /// How often its scan line was read.
        reads: usize,
    }

    /// Those that may be the screen's own, and until when the present is drawn.
    const fn maybe(from_ns: u64, to_ns: u64, drawn_ns: u64) -> Others {
        Others {
            before_ns: 0,
            from_ns,
            to_ns,
            drawn_ns,
        }
    }

    /// Nothing ever changes ([`Screen::moves`]).
    const NONE: u64 = 1 << 40;

    impl Screen {
        fn new(whole: u64, own: u64) -> Self {
            Self {
                whole,
                own,
                began: 0,
                waits: VecDeque::new(),
                last: (0, false),
                scans: Vec::new(),
                behind: 0,
                missed: 0,
                torn: 0,
                pointers: false,
                pictures: Vec::new(),
                reads: 0,
            }
        }

        fn left(&self, now: u64) -> Option<u64> {
            (self.began + self.whole)
                .checked_sub(now)
                .filter(|&us| us > 0)
        }

        fn pass(&mut self, now: u64) {
            let idle = self.left(now).is_none();
            let lands = (self.waits.front())
                .is_some_and(|&(_, drawn, latched, _)| now >= drawn && (idle || !latched));
            if lands && let Some((at, _, _, picture)) = self.waits.pop_front() {
                if picture {
                    self.pictures.push(now - at);
                    self.torn += u32::from(!idle && self.pointers);
                }
                self.pointers = if idle { !picture } else { self.pointers };
            } else if idle && now >= self.began + self.own {
                self.pointers = false;
            }
            if idle && (lands || now >= self.began + self.own) {
                self.began = now;
                self.scans.push(now);
            }
        }

        fn present(&mut self, now: u64, takes: u64, latched: bool, picture: bool) {
            // One with tearing before it is on the screen once it is drawn.
            let waits = self.waits.iter().any(|&(_, _, latched, _)| latched);
            self.behind += u32::from(!picture && waits);
            self.waits.push_back((now, now + takes, latched, picture));
            self.last = (now, latched);
        }

        fn scan(&self, now: u64, others: Others) -> Scan {
            Scan {
                read_us: now,
                whole_ns: self.whole * 1_000,
                left_ns: self.left(now).map(|us| us * 1_000),
                since_ns: (now - self.began) * 1_000,
                since_present_ns: (now - self.last.0) * 1_000,
                latched: self.last.1,
                others,
            }
        }

        /// The pointer moves over it from one time to the other, with presents that take `takes` to
        /// land and are known to take `landing`, and go out so long after the scan line was read.
        /// Something changes there so long after the first move, and every 61 ms from then on.
        fn moves(
            mut self,
            (from, to): (u64, u64),
            (landing, late): (u64, u64),
            mut change: u64,
            mut takes: impl FnMut() -> u64,
        ) -> Self {
            let mut pointer = PointerRefresh::new(true);
            // The PC repeats its still picture until then.
            for n in 0..10 {
                self.last.0 = 700_000 + n * 20_833;
                pointer.presented(self.last.0, Some(7));
            }
            let landing_ns = landing * 1_000;
            // A picture that waits for the end of the scan that began then (`wait_out_scan`). What is
            // about to go out: when, whether with sync interval 1, and whether it is a picture.
            let (mut held, mut next) = (None, None);
            for now in (950_000..to).step_by(20) {
                self.pass(now);
                if let Some((at, latched, picture)) = next {
                    if now >= at {
                        self.present(now, takes(), latched, picture);
                        pointer.presented(now, picture.then_some(now as u32));
                        next = None;
                    }
                    continue;
                }
                if let Some(began) = held {
                    if self.began != began || self.left(now).is_none() {
                        (held, next) = (None, Some((now + late, false, true)));
                    }
                    continue;
                }
                pointer.look(Some((now.max(from) as f32, 0.0)), now);
                let scan = self.scan(now, pointer.others);
                let waits = self.waits.back().is_some_and(|&(.., picture)| !picture);
                self.missed += u32::from(waits && !pointer.waits(&scan));
                if now >= from + change {
                    change += 61_000;
                    if pointer.goes_behind(&scan, landing_ns) {
                        next = Some((now + late, true, true));
                    } else {
                        held = Some(self.began);
                    }
                } else if (pointer.due_us(self.whole, now)).is_some_and(|due| now >= due) {
                    self.reads += 1;
                    if pointer.goes_out(Some(&scan), landing_ns, self.whole, now) {
                        next = Some((now + late, pointer.latches(), false));
                    }
                }
            }
            self
        }
    }

    #[test]
    fn a_still_desktop_refreshes_as_fast_as_the_screen_can_for_the_pointer() {
        // Presents that take as long as they did there, one that is fast, and one that takes longer
        // than a scan. After each of those the screen may have refreshed by itself.
        for (landing, spread, least) in [(2_600, 900, 235), (400, 300, 235), (6_000, 900, 95)] {
            let mut random = random();
            let takes = || landing - spread + (2.0 * spread as f64 * random()) as u64;
            let screen = Screen::new(4_167, 11_400).moves(
                (1_000_000, 11_000_000),
                (landing, 100),
                NONE,
                takes,
            );
            let refreshes = screen.scans.len() as u64 / 10;
            assert!(refreshes >= least, "{landing}: {refreshes} a second");
            assert_eq!((screen.behind, screen.missed), (0, 0), "{landing}");
            // The loop sleeps in between.
            assert!(
                screen.reads < 12 * screen.scans.len(),
                "{landing}: {}",
                screen.reads
            );
        }
    }

    #[test]
    fn the_first_move_may_meet_a_refresh_of_the_screens_own() {
        // Wherever in its wait: a present that is still drawn as that begins is on the screen after
        // it, and the next one does not queue behind.
        for whole in [16_667, 10_000, 8_333, 6_944, 6_061, 4_167, 2_778, 2_083] {
            // On screens whose range begins at 60 Hz and at 48, repeating halfway or at its end.
            for own in [(whole + 16_667) / 2, (whole + 20_833) / 2, 15_600, 19_700] {
                let own = own.max(whole * 9 / 8);
                // What a present is known to take, and what it takes: also more, by a card that slows
                // down over a still desktop.
                for (landing, least, more) in [
                    (400, 300, 200),
                    (2_600, 1_950, 1_300),
                    (2_600, 3_900, 600),
                    (6_000, 4_500, 3_000),
                ] {
                    // A picture drawn for longer than two refreshes may let one queue behind it.
                    if landing > 2 * whole {
                        continue;
                    }
                    for from in (1_000_000..1_020_000).step_by(1_000) {
                        for change in [300, 1_900, 4_300, 9_100, NONE] {
                            // Half of them go out 0.7 ms after the scan line was read.
                            let late = from / 1_000 % 2 * 700;
                            let mut random = random();
                            let takes = || least + (more as f64 * random()) as u64;
                            let screen = Screen::new(whole, own);
                            let screen =
                                screen.moves((from, from + 80_000), (landing, late), change, takes);
                            let which = format!(
                                "{whole}, own {own}, {least} of {landing} from {from}, {change}"
                            );
                            let faults = (screen.behind, screen.missed, screen.torn);
                            assert_eq!(faults, (0, 0, 0), "{which}");
                            // Behind the one for the pointer, that behind the screen's own.
                            let longest = screen.pictures.iter().max().copied().unwrap_or(0);
                            let limit = 2 * whole + least + more + late + 100;
                            assert!(longest <= limit, "{which}: {longest}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn no_time_a_picture_comes_at_leaves_a_present_queued() {
        // The screen refreshed by itself while a picture was drawn: one behind the pointer's, one alone,
        // one that went out just after that refresh began, and one still drawn when it was over.
        for (screen, times, change, takes) in [
            (
                (6_061, 10_400),
                (1_009_500, 2_600, 700),
                8_700,
                [2_100, 4_400, 2_600],
            ),
            (
                (2_778, 14_213),
                (1_019_049, 3_327, 490),
                11,
                [4_310, 4_024, 3_335],
            ),
            (
                (2_083, 11_892),
                (1_009_472, 2_807, 452),
                5,
                [2_490, 3_390, 2_346],
            ),
            (
                (2_083, 10_000),
                (1_009_700, 2_600, 0),
                0,
                [4_400, 1_900, 1_900],
            ),
        ] {
            let ((whole, own), (from, landing, late)) = (screen, times);
            let mut takes = takes.into_iter();
            let screen = Screen::new(whole, own).moves(
                (from, from + 80_000),
                (landing, late),
                change,
                || takes.next().unwrap_or(landing),
            );
            let faults = (screen.behind, screen.missed, screen.torn);
            assert_eq!(faults, (0, 0, 0), "{whole}, own {own}");
        }
        // Any screen and any time, with drawing of up to two refreshes that takes 1.9 ms or a quarter
        // more than it is known to at the most.
        let mut random = random();
        for run in 0..2_000 {
            let mut up_to = |most: u64| (most as f64 * random()) as u64;
            let whole = [16_667, 10_000, 8_333, 6_944, 6_061, 4_167, 2_778, 2_083][run % 8];
            let own = ((whole + 16_667) * 45 / 100).max(whole * 11 / 10) + 30;
            let own = own + up_to(21_000 - own);
            let landing = 300 + up_to((2 * whole).min(8_000) - 300);
            let (from, change, late) = (1_000_000 + up_to(20_000), up_to(30_000), up_to(800));
            let least = landing * 3 / 5 + up_to(landing * 2 / 5);
            let more = up_to(landing * 5 / 4 - least).max(up_to(landing + 1_900 - least));
            let takes = || least + up_to(more);
            let moves = (from, from + 60_000);
            let screen = Screen::new(whole, own).moves(moves, (landing, late), change, takes);
            let faults = (screen.behind, screen.missed, screen.torn);
            let which = format!("{whole}, own {own}, {least} and {more} of {landing}, {late} late");
            assert_eq!(faults, (0, 0, 0), "{which}, from {from}, {change}");
        }
    }

    #[test]
    fn a_picture_after_one_for_the_pointer_is_none() {
        let mut pointer = PointerRefresh::new(true);
        // How long ago the scan began, how long one takes. Which scans may be another's.
        let go = |pointer: &mut PointerRefresh, since: u64, whole: u64| {
            let scan = Scan {
                read_us: 0,
                whole_ns: whole * 1_000,
                left_ns: None,
                since_ns: since * 1_000,
                since_present_ns: 50_000_000,
                latched: false,
                others: Others::default(),
            };
            assert!(pointer.goes_out(Some(&scan), 2_600_000, whole, 0) && pointer.latches());
            assert!(!pointer.waits(&scan));
            pointer.presented(0, None);
            assert!(!pointer.latches());
            // It waits for the end of a scan, or for its drawing. A picture's own wait is none.
            let others = pointer.others;
            let (from, to) = (others.from_ns, others.to_ns);
            let after = |left: Option<u64>, since: u64, since_present: u64| Scan {
                left_ns: left.map(|us| us * 1_000),
                since_ns: since * 1_000,
                since_present_ns: since_present * 1_000,
                latched: true,
                others,
                ..scan
            };
            assert!(pointer.waits(&after(Some(1_000), whole - 1_000, 500)));
            assert!(pointer.waits(&after(None, whole + 1_500, 1_000)));
            // A scan that began so long after it is its own, or the screen's.
            let (from, to) = (from / 1_000, to / 1_000);
            let began = |at: u64| pointer.waits(&after(Some(whole - 100), 100, at + 100));
            assert!(from == 0 || !began(from - 1));
            assert!(from > to || began(from + 1) && !began(to));
            // Until it is over.
            assert!(!pointer.waits(&after(None, whole + 700, whole + 701 + from)));
            pointer.presented(10, Some(7));
            assert!(!pointer.waits(&after(Some(1_000), whole - 1_000, 500)));
            others
        };
        // Such screens may refresh by themselves from 9.4, 11.3 and 18.3 ms on.
        for (since, whole, own) in [
            (4_700, 4_167, 9_375_300),
            (6_500, 8_333, 11_250_000),
            (13_600, 16_667, 18_333_700),
            (11_000, 4_167, 11_000_000),
        ] {
            let others = maybe(own - since * 1_000, 10_000_000, 4_600_000);
            assert_eq!(go(&mut pointer, since, whole), others, "{since} of {whole}");
        }
        // And for one after so many any scan about then may be the one's before it.
        pointer.row = 0;
        let any: Vec<_> = (0..2 * ROW + 2)
            .filter(|_| go(&mut pointer, 0, 4_167) == maybe(0, 4_600_000, 4_600_000))
            .collect();
        assert_eq!(any, [ROW, 2 * ROW + 1]);
        // Nothing goes out while the scan line cannot be read. A turn not taken is gone with the next
        // look.
        assert!(!pointer.goes_out(None, 2_600_000, 4_167, 100) && !pointer.latches());
        assert_eq!(pointer.busy_until_us, 4_267);
        // Nor on a card that takes more than 8 ms for one.
        let idle = Screen::new(4_167, 11_400).scan(5_000, Others::default());
        assert!(!pointer.goes_out(Some(&idle), 8_000_001, 4_167, 5_000));
        assert!(pointer.goes_out(Some(&idle), 8_000_000, 4_167, 5_000));
        go(&mut pointer, 5_000, 4_167);
        pointer.latches = true;
        pointer.look(None, 20);
        assert!(!pointer.latches());
    }

    #[test]
    fn the_scan_after_one_in_doubt_is_the_presents_own() {
        let mut pointer = PointerRefresh::new(true);
        let others = maybe(3_000_000, 10_000_000, 4_600_000);
        (pointer.latches, pointer.next_others) = (true, others);
        pointer.presented(0, None);
        // Read so long after that present, in a scan that began so long before.
        let scan = |pointer: &PointerRefresh, since_present: u64, since: u64| Scan {
            read_us: since_present,
            whole_ns: 4_000_000,
            left_ns: Some(4_000_000 - since * 1_000),
            since_ns: since * 1_000,
            since_present_ns: since_present * 1_000,
            latched: true,
            others: pointer.others,
        };
        // One that began 4 ms after it, and the next one, before and after somebody saw the first.
        assert!(pointer.waits(&scan(&pointer, 5_000, 1_000)));
        assert!(pointer.waits(&scan(&pointer, 9_000, 1_000)));
        let first = scan(&pointer, 5_000, 1_000);
        assert!(!pointer.goes_out(Some(&first), 2_600_000, 4_000, 5_000));
        assert!(pointer.waits(&scan(&pointer, 7_000, 3_000)));
        assert!(!pointer.waits(&scan(&pointer, 9_000, 1_000)));
        // One before those in doubt tells nothing about them.
        pointer.others = Others {
            before_ns: 5_000_000,
            ..maybe(8_000_000, 10_000_000, 4_600_000)
        };
        assert!(!pointer.goes_out(Some(&scan(&pointer, 5_000, 1_000)), 2_600_000, 4_000, 5_000));
        assert_eq!(pointer.others.to_ns, 10_000_000);
    }

    #[test]
    fn a_picture_behind_one_that_waits_is_shown_after_it() {
        let mut pointer = PointerRefresh::new(true);
        let scan = |left: Option<u64>, since: u64, since_present: u64, others: Others| Scan {
            read_us: since_present,
            whole_ns: 4_000_000,
            left_ns: left.map(|us| us * 1_000),
            since_ns: since * 1_000,
            since_present_ns: since_present * 1_000,
            latched: true,
            others,
        };
        // The pointer's waits for the end of a scan, 0.5 ms after it went out. A picture goes behind.
        const SURE: Others = maybe(6_000_000, 10_000_000, 4_600_000);
        const DOUBT: Others = maybe(3_000_000, 10_000_000, 4_600_000);
        let mut behind = |others, left| {
            (pointer.latches, pointer.next_others) = (true, others);
            pointer.presented(0, None);
            assert!(pointer.goes_behind(&scan(left, 1_000, 500, others), 2_600_000));
            pointer.presented(500, Some(7));
            // Another picture does as after any that waits.
            assert!(!pointer.waits(&scan(Some(2_000), 2_000, 3_000, pointer.others)));
            let Others {
                to_ns, drawn_ns, ..
            } = pointer.others;
            assert_eq!((to_ns, drawn_ns), (10_000_000, 4_600_000));
            (pointer.others.before_ns, pointer.others.from_ns)
        };
        // It is drawn when that scan ends. The screen's own may come 9.3 ms after the pointer's began.
        for others in [SURE, DOUBT] {
            assert_eq!(behind(others, Some(4_200)), (6_200_000, 13_500_150));
        }
        // Or not yet: a refresh of the screen's own may come first.
        for (left, own) in [(None, 9_300_150), (Some(4_000), 13_300_150)] {
            assert_eq!(behind(SURE, left), (6_100_000, own));
            assert_eq!(behind(DOUBT, left), (10_100_000, own));
        }
        // Both count from when they went out, not from the reading before that.
        assert_eq!(SURE.after(700_000), maybe(5_300_000, 10_000_000, 4_600_000));
        assert_eq!(DOUBT.after(3_100_000), maybe(0, 10_000_000, 4_600_000));
        for (later, to_ns) in [(500, 6_200_000), (900, 5_800_000)] {
            (pointer.latches, pointer.next_others) = (true, SURE);
            pointer.presented(0, None);
            assert!(pointer.goes_behind(&scan(Some(4_200), 1_000, 500, SURE), 2_600_000));
            pointer.presented(later, Some(7));
            assert_eq!(pointer.others.before_ns, to_ns);
        }
        // Where the scan may be the pointer's already, the screen's own counts from that one.
        (pointer.latches, pointer.next_others) = (true, maybe(0, 10_000_000, 4_600_000));
        pointer.presented(0, None);
        assert!(pointer.goes_behind(&scan(Some(3_000), 1_000, 1_500, pointer.others), 2_600_000));
        assert_eq!(pointer.next_others.from_ns, 8_300_150);
        pointer.presented(1_500, Some(8));
        // The next scan is the pointer's, the one after it the picture's.
        let before = Others {
            before_ns: 6_200_000,
            ..Others::default()
        };
        assert!(scan(Some(2_000), 2_000, 6_200, before).owed());
        assert!(!scan(Some(2_000), 2_000, 10_200, before).owed());
        // One that nothing waits before is none, whatever went out before that.
        assert!(!pointer.goes_behind(&scan(None, 9_000, 20_000, before), 2_600_000));
        // But the screen may refresh by itself before it is drawn.
        pointer.presented(1_600, Some(9));
        assert_eq!(pointer.others, maybe(300_150, 10_000_000, 4_600_000));
        // Nor does that hold for the present after it.
        pointer.presented(1_600, None);
        assert_eq!(pointer.others, Others::default());
    }

    #[test]
    fn a_present_for_the_pointer_goes_out_shortly_before_the_scan_ends() {
        let scan = |left: Option<u64>, since: u64, since_present: u64, latched| Scan {
            read_us: since_present,
            whole_ns: 4_167_000,
            left_ns: left.map(|us| us * 1_000),
            since_ns: since * 1_000,
            since_present_ns: since_present * 1_000,
            latched,
            others: Others::default(),
        };
        let turn = |scan| turn(&scan, 2_000_000);
        // The scan of the last present, early and late in it.
        assert_eq!(turn(scan(Some(3_667), 500, 2_500, false)), Turn::In(667));
        assert_eq!(turn(scan(Some(3_000), 1_167, 3_167, false)), Turn::Next);
        // Not right at its start, where nobody could tell whose it is.
        let slow = scan(Some(4_067), 100, 6_000, true);
        assert_eq!(super::turn(&slow, 5_000_000), Turn::In(200));
        // That present waits for the end of this one, or is still drawn after it.
        assert_eq!(turn(scan(Some(1_000), 3_167, 500, true)), Turn::In(1_300));
        assert_eq!(turn(scan(None, 4_500, 3_300, true)), Turn::In(300));
        assert_eq!(turn(scan(None, 9_000, 3_300, false)), Turn::In(300));
        // It has had its scan, or never gets one.
        assert_eq!(turn(scan(None, 4_500, 6_500, true)), Turn::Now);
        assert_eq!(turn(scan(None, 4_500, 6_500, false)), Turn::Now);
        assert_eq!(turn(scan(None, 20_000, 10_000, false)), Turn::Now);
        // One that went out late in the screen's wait may have met the screen's own refresh, unless
        // that began long after it: it waits for the end of that.
        let late = |scan| Scan {
            others: maybe(0, 3_000_000, 3_000_000),
            ..scan
        };
        for (began, then) in [
            (500, Turn::In(1_300)),
            (2_900, Turn::In(1_300)),
            (3_100, Turn::Next),
        ] {
            let scan = scan(Some(1_000), 3_167, 3_167 + began, true);
            assert_eq!(turn(late(scan)), then, "{began}");
            assert_eq!(turn(scan), Turn::Next, "{began}");
        }
        assert_eq!(turn(late(scan(None, 4_367, 5_000, true))), Turn::In(300));
        assert_eq!(turn(late(scan(None, 4_567, 5_000, true))), Turn::Now);
    }

    #[test]
    fn a_refused_present_is_tried_again_a_refresh_later() {
        let mut pointer = PointerRefresh::default();
        pointer.look(Some((0.0, 0.0)), 0);
        for n in 0..=4 {
            pointer.presented(n * 50_000, Some(n as u32 + 1));
        }
        pointer.look(Some((1.0, 0.0)), 208_400);
        pointer.refused(209_000);
        assert_eq!(pointer.due_us(REFRESH, 209_000), Some(209_000 + REFRESH));
    }
}
