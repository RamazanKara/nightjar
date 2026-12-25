//! The held picture again while the pointer moves over it, for a VRR screen under Wayland.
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
//! would there. A pause followed by a repeat tells that it stands still. A repeat takes exactly as
//! many bytes as the picture before. So do some pictures of a game, as sizes count whole packets, but
//! those come sooner than the PC repeats, or without a pause before them.
//!
//! A running game's picture must not wait. A present keeps the screen busy for one refresh, so one
//! goes out only where that is over before the next picture, going by the shortest of the last few
//! times between pictures, or once that picture is late by more than a doubled frame. Pictures at
//! 60 fps on a 120 Hz screen leave no room for any. Below 30 fps none goes out: KWin refreshes for the
//! pointer there itself, until presents of the window's take that over.
//!
//! Frame generation moves the pointer with the pictures it presents in between. None goes out for the
//! pointer until that has come to rest, over a view that stands still.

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
/// How long after a move the pointer still counts as moving, so a mouse that reports less often
/// than the screen refreshes leaves no refresh out (µs).
const MOVING_US: u64 = 50_000;

/// When the held picture is presented again for the pointer. Times are µs on the session clock.
#[derive(Debug, Default)]
pub struct PointerRefresh {
    /// The pointer's position at the last look.
    at: Option<(f32, f32)>,
    /// Until when it counts as moving.
    moving_until_us: Option<u64>,
    presented_us: Option<u64>,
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
    #[cfg(target_os = "linux")]
    pub count: u64,
}

impl PointerRefresh {
    /// The pointer the desktop draws over the picture; None while it draws none there.
    pub fn look(&mut self, at: Option<(f32, f32)>, now_us: u64) {
        match (self.at, at) {
            (Some(before), Some(now)) if before == now => {}
            (Some(_), Some(_)) => self.moving_until_us = Some(now_us + MOVING_US),
            // It has just come over the picture, or has gone: the desktop draws that itself.
            _ => self.moving_until_us = None,
        }
        self.at = at;
    }

    /// A present was issued at `at_us`: of a new picture of the stream's, of so many bytes encoded
    /// (0 when that is not known), or of the held one (None).
    pub fn presented(&mut self, at_us: u64, picture: Option<u32>) {
        self.presented_us = Some(at_us);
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

    /// When the held picture goes out again on a screen with this refresh; None: not at all.
    pub fn due_us(&self, refresh_us: u64, now_us: u64) -> Option<u64> {
        if self.moving_until_us.is_none_or(|until| now_us >= until) {
            return None;
        }
        if self.mean_us > OWN_US {
            return None;
        }
        let due = self.presented_us? + refresh_us;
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
        // Past a doubled frame, the most common hitch of a game, and by a refresh at the least.
        let last = self.intervals_us[LAST - 1];
        Some(due.max(picture + (last * 5 / 2).max(last + refresh_us)))
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::super::Streaming;
    use super::super::present::PacingMode;
    use super::super::render::refresh_period_us;
    use super::EARLY_US;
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
        /// under a Wayland desktop. gamescope draws its pointer into its own output and is left
        /// alone, and without a desktop (`kms`) there is none.
        fn pointer_needs_refreshes(&self) -> bool {
            self.first_frame
                && self.on_wayland
                && self.split.is_none()
                && self.plan.vrr
                && self.vrr.display_vrr()
                && self.pacer.mode != PacingMode::Vsync
                && !self.kms_engaged()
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
            Some(if self.turns { due - EARLY_US } else { due })
        }
    }

    /// Whether this stream's window is on a Wayland desktop other than gamescope.
    pub(in crate::stream) fn on_wayland() -> bool {
        crate::sdl::video_driver() == "wayland" && !crate::handheld::gamescope()
    }
}
#[cfg(target_os = "linux")]
pub(super) use linux::on_wayland;

#[cfg(test)]
mod tests {
    use super::*;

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
        let mut pointer = PointerRefresh::default();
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
