//! Which refresh a generated picture may take, and when to begin it, so that no real one comes later.
//!
//! A picture that went to the display keeps its refresh: a real one that comes a moment later waits
//! behind it for the next. So a refresh a real picture is expected in time for is left to it, as Frame
//! Warp's repeats do, and any other is taken as late as possible, when a real one that came early would
//! hardly make it either. A generated picture that itself is not ready in time is not shown at all: it
//! would take the refresh after, which may be a real one's.

use super::one_waiting::{OneWaiting, refresh_at_or_after};

/// Begun this much earlier than needed: timers wake late.
const ROOM_US: i64 = 500;

/// A refresh to fill (session clock, us).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fill {
    /// When to begin drawing.
    pub begin_us: u64,
    /// Too late to present after this.
    pub latest_us: u64,
    /// The refresh itself, as `shown_at_us` gives it.
    pub shown_at_us: i64,
}

/// How late after their expected time the stream's pictures come: a refresh is left to one until it is
/// later than any was.
#[derive(Clone, Copy, Debug)]
pub struct Uneven {
    late_us: u64,
}

impl Default for Uneven {
    /// Careful until the stream showed how even it is.
    fn default() -> Self {
        Self { late_us: 4_000 }
    }
}

impl Uneven {
    /// A picture was ready at `ready_us` that was expected at `expected_us`, where pictures are usually
    /// `frame_us` apart. The most is forgotten slowly, by half in about 180 pictures.
    pub fn picture(&mut self, ready_us: u64, expected_us: u64, frame_us: u64) {
        let late_us = ready_us.saturating_sub(expected_us);
        // Nearly a whole picture late is one that was lost, or a game that got slower.
        let counts = late_us < frame_us * 3 / 4;
        self.late_us = (self.late_us - self.late_us / 256).max(if counts { late_us } else { 0 });
    }

    /// With room for one that is later still.
    fn room_us(self) -> i64 {
        (self.late_us + self.late_us / 4) as i64 + ROOM_US
    }
}

impl OneWaiting {
    /// The next refresh to fill, seen from `now_us`. `refresh`: as in `presented`. `cost_us`: what a
    /// generated picture takes to draw, on the CPU and the GPU. `next_picture_us`: when the next real
    /// one is to be expected at the earliest, `uneven` how much later it may be.
    pub fn fill(
        &self,
        now_us: u64,
        refresh: (i64, i64),
        cost_us: u64,
        next_picture_us: Option<u64>,
        uneven: Uneven,
    ) -> Option<Fill> {
        let last = self.shown_at_us().filter(|_| self.lead.settled())?;
        let (now, cost, lead) = (now_us as i64, cost_us as i64, self.lead.lead_us());
        let period_us = refresh.1 / 1000;
        if period_us <= 0 || cost + ROOM_US >= period_us {
            return None;
        }
        // Behind the last present, and still to be made.
        let behind = refresh_at_or_after(last + period_us / 2, refresh);
        let at = behind.max(refresh_at_or_after(now + lead + cost, refresh));
        let latest = at - lead;
        if let Some(next) = next_picture_us.map(|us| us as i64) {
            // One this late is not waited for: it is lost, or the game is slow.
            let late = uneven.room_us().max(period_us / 2);
            let given_up = now > next + late;
            if !given_up && next - ROOM_US <= latest {
                return None;
            }
        }
        Some(Fill {
            begin_us: (latest - cost - ROOM_US).max(0) as u64,
            latest_us: latest.max(0) as u64,
            shown_at_us: at,
        })
    }
}

/// Pictures further apart than this are not two of one motion: the stream paused.
const PAUSE_US: u64 = 100_000;
/// Pictures remembered for how the next one comes, as many as `frame_gen::timing` remembers.
const GAPS: usize = 16;

/// A picture that was ready, and the one before it.
#[derive(Clone, Copy, Debug, Default)]
struct Gap {
    /// Between them here, and by the PC's clock.
    ready_us: u64,
    host_us: u64,
    /// From the PC's time until it was ready, on two clocks: only its changes mean anything.
    delay_us: i64,
}

/// The last picture: when it was ready, its 90 kHz time, and the PC's clock counted from the first.
#[derive(Clone, Copy, Debug)]
struct Last {
    ready_us: u64,
    rtp: u32,
    ticks: u64,
}

impl Last {
    fn host_us(&self) -> u64 {
        self.ticks * 100 / 9
    }
}

/// The refreshes behind the picture on the screen.
#[derive(Debug, Default)]
pub struct Filling {
    /// The display's refresh times at the last present, as `OneWaiting::presented` got them.
    pub refresh: Option<(i64, i64)>,
    last: Option<Last>,
    gaps: [Gap; GAPS],
    count: usize,
    uneven: Uneven,
    /// The refresh that is being drawn for.
    pub now: Option<Fill>,
    /// Up to here nothing more is tried: the refresh was looked at.
    settled_us: u64,
}

impl Filling {
    /// A picture of the stream's own that was ready at `ready_us` goes to the screen. `rtp` is the PC's
    /// 90 kHz time of it.
    pub fn picture(&mut self, ready_us: u64, rtp: u32) {
        if let (Some(expected), Some(usual)) = (self.expected_us(), self.usual_us()) {
            self.uneven.picture(ready_us, expected, usual);
        }
        let before = self.last;
        let ticks = before.map_or(0, |last| u64::from(rtp.wrapping_sub(last.rtp)));
        let last = Last {
            ready_us,
            rtp,
            ticks: before.map_or(0, |last| last.ticks) + ticks,
        };
        let gap = Gap {
            ready_us: before.map_or(0, |last| ready_us.saturating_sub(last.ready_us)),
            host_us: ticks * 100 / 9,
            delay_us: ready_us as i64 - last.host_us() as i64,
        };
        if [gap.ready_us, gap.host_us]
            .iter()
            .all(|us| (1..=PAUSE_US).contains(us))
        {
            self.gaps[self.count % GAPS] = gap;
            self.count += 1;
        } else {
            self.count = 0;
        }
        self.last = Some(last);
        self.settled_us = 0;
    }

    fn gaps(&self) -> &[Gap] {
        &self.gaps[..self.count.min(GAPS)]
    }

    /// The usual time between two pictures.
    fn usual_us(&self) -> Option<u64> {
        let mut gaps: Vec<u64> = self.gaps().iter().map(|gap| gap.ready_us).collect();
        gaps.sort_unstable();
        gaps.get(gaps.len() / 2).copied()
    }

    /// When the next picture is ready at the earliest: `frame_gen::timing`'s rule, whose own times are of
    /// the refreshes that show the pictures. The PC makes it as soon after the last as it made any lately,
    /// and it gets here as fast as any did. The last one may have been late itself, so the time since it
    /// says less: a punctual one after it is not early.
    fn expected_us(&self) -> Option<u64> {
        let soonest = self.gaps().iter().map(|gap| gap.host_us).min()?;
        let delay_us = self.gaps().iter().map(|gap| gap.delay_us).min()?;
        // One pair the PC made close together is no rhythm.
        let apart = soonest.max(self.usual_us()? / 2);
        Some((self.last?.host_us() + apart).saturating_add_signed(delay_us))
    }

    /// The next refresh to fill (`OneWaiting::fill`). `waiting`: when a picture that is already here is
    /// to be shown.
    pub fn next(
        &self,
        display: &OneWaiting,
        now_us: u64,
        cost_us: u64,
        waiting: Option<u64>,
    ) -> Option<Fill> {
        let expected = self.expected_us()?;
        display.fill(
            now_us.max(self.settled_us),
            self.refresh?,
            cost_us,
            waiting.or(Some(expected)),
            self.uneven,
        )
    }

    /// Whether to look at `fill` now; each refresh is looked at once.
    pub fn begins(&mut self, fill: Fill, now_us: u64) -> bool {
        if now_us < fill.begin_us {
            return false;
        }
        self.settled_us = fill.latest_us + 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HZ120: (i64, i64) = (0, 8_333_333);
    const COST: u64 = 1_000;
    /// Pictures that come to the microsecond: `ROOM_US` is left.
    const EVEN: Uneven = Uneven { late_us: 0 };

    /// A time in the PC's 90 kHz clock.
    fn rtp(us: u64) -> u32 {
        (us * 9 / 100) as u32
    }

    /// A real picture presented at `issued`, with 3 ms to the screen.
    fn shown(issued: u64) -> OneWaiting {
        let mut display = OneWaiting::new(Some(3_000));
        display.presented(issued, HZ120, None);
        display
    }

    #[test]
    fn sixty_pictures_on_120_hz_leave_every_second_refresh_to_fill() {
        // Ready 1.5 ms before the deadline of the refresh at 25 ms, the next 16.7 ms later.
        let display = shown(20_500);
        let fill = display
            .fill(21_000, HZ120, COST, Some(37_166), EVEN)
            .unwrap();
        assert_eq!(fill.latest_us, 33_333 - 3_000);
        assert_eq!(fill.begin_us, 33_333 - 3_000 - 1_000 - 500);
        assert_eq!(fill.shown_at_us, 33_333);
        // Once that is shown, the refresh after is the real picture's.
        let mut display = display;
        display.presented(fill.begin_us, HZ120, None);
        assert_eq!(display.fill(30_400, HZ120, COST, Some(37_166), EVEN), None);
    }

    #[test]
    fn a_refresh_a_real_picture_can_still_make_is_left_to_it() {
        let display = shown(20_500);
        // Expected right at the deadline, before it, a moment after, and clearly after.
        for (next, left) in [
            (30_333, true),
            (29_000, true),
            (30_833, true),
            (30_834, false),
        ] {
            assert_eq!(
                display
                    .fill(28_900, HZ120, COST, Some(next), EVEN)
                    .is_none(),
                left,
                "{next}"
            );
        }
    }

    #[test]
    fn a_picture_that_does_not_come_is_given_up_after_half_a_refresh() {
        let display = shown(20_500);
        assert_eq!(display.fill(29_000, HZ120, COST, Some(25_000), EVEN), None);
        let fill = display
            .fill(29_200, HZ120, COST, Some(25_000), EVEN)
            .unwrap();
        assert_eq!(fill.latest_us, 30_333);
    }

    #[test]
    fn a_refresh_that_cannot_be_made_is_passed_over() {
        let display = shown(20_500);
        // Woken within the room it still is this refresh, later it is the next one.
        assert_eq!(
            display
                .fill(29_333, HZ120, COST, None, EVEN)
                .unwrap()
                .latest_us,
            30_333
        );
        let fill = display.fill(29_400, HZ120, COST, None, EVEN).unwrap();
        assert_eq!(fill.latest_us, 38_666);
        assert_eq!(fill.shown_at_us, 41_666);
    }

    #[test]
    fn a_slow_stream_leaves_several_refreshes_in_a_row() {
        // 30 fps on 120 Hz: three to fill.
        let mut display = shown(20_500);
        for k in 1..=3u64 {
            let now = 20_600 + (k - 1) * 8_333;
            let fill = display.fill(now, HZ120, COST, Some(53_833), EVEN).unwrap();
            assert!(
                (fill.shown_at_us - 25_000 - k as i64 * 8_333).abs() <= 2,
                "{k}: {fill:?}"
            );
            display.presented(fill.begin_us, HZ120, None);
        }
        assert_eq!(display.fill(46_000, HZ120, COST, Some(53_833), EVEN), None);
    }

    #[test]
    fn nothing_is_filled_before_a_real_picture_or_when_drawing_takes_a_refresh() {
        let display = OneWaiting::new(Some(3_000));
        assert_eq!(display.fill(1_000, HZ120, COST, None, EVEN), None);
        assert_eq!(shown(20_500).fill(21_000, HZ120, 7_900, None, EVEN), None);
        let mut moved = shown(20_500);
        moved.new_display();
        assert_eq!(moved.fill(21_000, HZ120, COST, None, EVEN), None);
    }

    #[test]
    fn a_lost_picture_does_not_make_the_next_ones_waited_for_longer() {
        let mut uneven = EVEN;
        uneven.picture(33_333, 16_667, 16_667);
        assert_eq!(uneven.late_us, 0);
        uneven.picture(45_000, 40_000, 16_667);
        assert_eq!(uneven.late_us, 5_000);
        for _ in 0..180 {
            uneven.picture(0, 0, 16_667);
        }
        assert!((2_300..2_700).contains(&uneven.late_us), "{uneven:?}");
    }

    #[test]
    fn each_refresh_is_looked_at_once_and_the_usual_distance_is_learned() {
        let mut filling = Filling {
            refresh: Some(HZ120),
            uneven: EVEN,
            ..Filling::default()
        };
        // 30 fps in whatever stream: known from the second picture on.
        filling.picture(1_000, rtp(1_000));
        let display = shown(34_833);
        assert_eq!(filling.next(&display, 35_000, COST, None), None);
        filling.picture(34_333, rtp(34_333));
        filling.uneven = EVEN;
        let mut now = 35_000;
        for refresh in [50_000, 58_333, 66_666] {
            let fill = filling.next(&display, now, COST, None).unwrap();
            assert!((fill.shown_at_us - refresh).abs() <= 1, "{fill:?}");
            assert!(!filling.begins(fill, fill.begin_us - 1));
            assert!(filling.begins(fill, fill.begin_us));
            // Whatever came of it, the loop does not spin on it.
            now = fill.begin_us;
        }
        // The next one is expected 33.3 ms after the last.
        assert_eq!(filling.next(&display, now, COST, None), None);
    }

    #[test]
    fn filling_waits_until_the_displays_way_is_known_and_again_after_it_changed() {
        let mut display = OneWaiting::new(None);
        let fills_after = |display: &mut OneWaiting, way_us: i64| {
            (1..400u64).find(|serial| {
                let issued = 20_500 + serial * 16_667;
                display.presented(issued, HZ120, Some(*serial));
                let shown = refresh_at_or_after(issued as i64 + way_us, HZ120);
                display.shown(*serial, Some(shown));
                display
                    .fill(issued + 100, HZ120, COST, None, EVEN)
                    .is_some()
            })
        };
        assert_eq!(fills_after(&mut display, 2_900), Some(60));
        // Generated pictures present without a number, so nothing is learned from them.
        display.restart();
        assert_eq!(fills_after(&mut display, 2_900), Some(60));
        // A longer way is learned first.
        let mut slow = OneWaiting::new(None);
        let after = fills_after(&mut slow, 2_900 + 8_333).unwrap();
        assert!((61..100).contains(&after), "{after}");
        let way_us = slow.lead.refreshes() * HZ120.1 / 1_000 + slow.lead.lead_us();
        assert!(way_us > crate::stream::macos_metal_present::PRESENT_LEAD_US);
        // And one that never tells keeps the guess, but not forever.
        let mut silent = OneWaiting::new(None);
        let after = (1..700u64).find(|serial| {
            let issued = 20_500 + serial * 16_667;
            silent.presented(issued, HZ120, Some(*serial));
            silent.fill(issued + 100, HZ120, COST, None, EVEN).is_some()
        });
        assert_eq!(after, Some(600));
    }

    #[test]
    fn a_pause_starts_the_rhythm_anew() {
        let mut filling = Filling {
            refresh: Some(HZ120),
            ..Filling::default()
        };
        (0..5).for_each(|k| filling.picture(1_000 + k * 16_667, rtp(k * 16_667)));
        assert_eq!(filling.usual_us(), Some(16_667));
        filling.picture(900_000, rtp(900_000));
        assert_eq!(filling.usual_us(), None);
        assert_eq!(filling.next(&shown(900_500), 901_000, COST, None), None);
    }

    /// What `pictures` (the PC's time and when it is ready) lead to: the share of the refreshes between
    /// them that are filled, and that of the pictures which come later than without.
    fn filled_and_later(pictures: &[(u64, u64)], period_us: u64) -> (f64, f64) {
        let mut filling = Filling::default();
        let (mut with, mut without) = (OneWaiting::new(Some(3_000)), OneWaiting::new(Some(3_000)));
        let (mut filled, mut later) = (0, 0);
        for (k, (host_us, ready)) in pictures.iter().enumerate() {
            with.presented(*ready, HZ120, None);
            without.presented(*ready, HZ120, None);
            later += u32::from(with.shown_at_us() > without.shown_at_us());
            filling.refresh = Some(HZ120);
            filling.picture(*ready, rtp(*host_us));
            let next = pictures.get(k + 1).map_or(0, |(_, ready)| *ready);
            let mut now = ready + 100;
            while let Some(fill) = filling.next(&with, now, COST, None) {
                now = now.max(fill.begin_us);
                if now >= next {
                    break;
                }
                assert!(filling.begins(fill, now));
                with.presented(now + COST, HZ120, None);
                filled += 1;
            }
        }
        let all = pictures.len() as f64;
        let free = all * (period_us as f64 / 8_333.333 - 1.0);
        (f64::from(filled) / free, f64::from(later) / all)
    }

    /// `count` pictures, a game uneven by `game_us`, a way here that takes up to `way_us` longer, and one in
    /// `late` 5 to 15 ms longer (0: none).
    fn stream(count: u64, period_us: u64, game_us: u64, way_us: u64, late: u64) -> Vec<(u64, u64)> {
        let mut seed = 7u64;
        let mut random = move |below: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) % below.max(1)
        };
        (0..count)
            .map(|k| {
                let host = 20_000 + k * period_us + random(game_us * 2);
                let slow = late > 0 && random(late) == 0;
                let more = if slow { 5_000 + random(10_000) } else { 0 };
                (host, host + 500 + random(way_us) + more)
            })
            .collect()
    }

    /// Each real picture is shown at the refresh it would have had without, but for a very few that come
    /// sooner than any did lately.
    #[test]
    fn hardly_a_real_picture_comes_later_than_without() {
        for (period, game, way, late) in [
            (16_667, 0, 700, 0),
            (16_667, 0, 700, 100),
            (16_667, 0, 2_500, 100),
            (16_667, 2_000, 700, 100),
            (20_000, 500, 2_500, 100),
            (33_333, 2_000, 2_500, 100),
            (41_667, 2_000, 2_500, 100),
        ] {
            let pictures = stream(20_000, period, game, way, late);
            let (filled, later) = filled_and_later(&pictures, period);
            eprintln!(
                "{period} us, game {game}, way {way}, one late in {late}: {:.1} % filled, {:.2} % later",
                filled * 100.0,
                later * 100.0
            );
            assert!(later < 0.005, "{period} {game} {way} {late}: {later}");
        }
    }

    /// One picture in a hundred 5 to 15 ms late: the punctual ones after it are not early, and nothing is
    /// held back for them.
    #[test]
    fn a_few_late_pictures_do_not_end_the_filling() {
        let share = |late| filled_and_later(&stream(20_000, 16_667, 0, 700, late), 16_667).0;
        let (without, with) = (share(0), share(100));
        assert!(without > 0.7 && with > without - 0.1, "{without} {with}");
    }
}
