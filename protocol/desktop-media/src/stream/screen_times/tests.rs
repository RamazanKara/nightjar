use super::*;

/// A 120 Hz VRR monitor's scan, as its calibration had it.
const SCAN_US: u64 = 8_270;
const REFRESH_US: u64 = 8_333;

fn rtp(us: u64) -> u32 {
    (us * 9 / 100) as u32
}

/// A display that begins a scan `lands_us` after a present reaches it while it waits, or when the
/// scan under way is through, and by itself once it waited `patience_us`.
struct Screen {
    began_us: u64,
    lands_us: u64,
    patience_us: u64,
}

impl Screen {
    /// The scan line at `now_us`, the display having waited or repeated its picture until then.
    fn read(&mut self, now_us: u64) -> Reading {
        while now_us >= self.began_us + SCAN_US + self.patience_us {
            self.began_us += SCAN_US + self.patience_us;
        }
        let since_scan_us = now_us - self.began_us;
        Reading {
            since_scan_us,
            left_us: SCAN_US.saturating_sub(since_scan_us),
            scan_us: SCAN_US,
        }
    }

    fn present(&mut self, now_us: u64) {
        self.began_us = (now_us + self.lands_us).max(self.began_us + SCAN_US);
    }
}

/// Presents pictures at `(PC time, present time)` to a VRR screen, those `keeps` says; the others
/// never reach it.
fn vrr(
    pictures: impl IntoIterator<Item = (u64, u64)>,
    patience_us: u64,
    keeps: impl Fn(u32) -> bool,
) -> ScreenTimes {
    let mut times = ScreenTimes::default();
    let mut screen = Screen {
        began_us: 900_000,
        lands_us: 400,
        patience_us,
    };
    for (number, (pc_us, at_us)) in (0..).zip(pictures) {
        let told = Told::Scan(screen.read(at_us));
        times.presented((number, rtp(pc_us)), at_us, at_us + 60, REFRESH_US, told);
        if keeps(number) {
            screen.present(at_us);
        }
    }
    times
}

/// 60 to 80 fps, uneven.
fn game(n: u64) -> impl Iterator<Item = u64> {
    let mut at_us = 1_000_000;
    (0..n).map(move |i| {
        at_us += [12_500, 15_000, 13_700, 16_600][(i % 4) as usize];
        at_us
    })
}

#[test]
fn a_display_that_follows_the_presents_shows_an_uneven_game_evenly() {
    let times = vrr(
        game(1_001).map(|pc_us| (pc_us, pc_us + 9_000)),
        30_000,
        |_| true,
    );
    assert_eq!((times.by_scan, times.never), (1_000, 0));
    let line = times.line().unwrap();
    assert!(
        line.starts_with(
            "from picture to picture the screen was off the PC's timing by p50/p95/p99 0.0"
        ),
        "{line}"
    );
    assert!(line.contains(", 0.0% of 999 by more than half a refresh (4.13 ms), going by the scan line (1000 pictures, 0 more had no refresh"), "{line}");
    assert!(
        line.contains("; the PC's own intervals were p50/p95/p99 "),
        "{line}"
    );
}

#[test]
fn a_late_present_shows_on_the_screen_and_not_in_the_pcs_intervals() {
    // Every fourth picture 5 ms late: two intervals in four are off.
    let times = vrr(
        (0..1_002_u64).map(|i| {
            let pc_us = 1_000_000 + i * 16_670;
            (pc_us, pc_us + if i % 4 == 3 { 14_000 } else { 9_000 })
        }),
        30_000,
        |_| true,
    );
    let line = times.line().unwrap();
    assert!(
        line.contains(", 50.0% of 1000 by more than half a refresh"),
        "{line}"
    );
    assert!(line.contains("16.67/16.6"), "{line}");
}

#[test]
fn a_picture_the_display_never_scanned_is_counted() {
    // KWin's loss, had Windows it: every third present never reaches the screen.
    let times = vrr(
        game(1_001).map(|pc_us| (pc_us, pc_us + 9_000)),
        30_000,
        |number| number % 3 != 1,
    );
    assert_eq!(times.never, 333);
    assert_eq!(times.by_scan, 667);
    assert!(
        times
            .line()
            .unwrap()
            .contains("(667 pictures, 333 more had no refresh of their own"),
        "{}",
        times.line().unwrap()
    );
}

#[test]
fn a_screen_that_shows_few_of_the_pictures_is_not_called_unknown() {
    // Three presents in four never reach it, and it waits for the fourth without a repeat of its own:
    // fewer than half of the intervals have times, but Windows did tell, and this is the worst it can
    // say.
    let times = vrr(
        game(1_001).map(|pc_us| (pc_us, pc_us + 9_000)),
        60_000,
        |number| number % 4 == 0,
    );
    assert_eq!((times.by_scan, times.never), (250, 750));
    let line = times.line().unwrap();
    assert!(
        line.contains("the scan line (250 pictures, 750 more had no refresh of their own"),
        "{line}"
    );
    assert!(!line.contains("did not tell"), "{line}");
    // Not one of them: no figures of nothing, which would read as perfectly even.
    let line = vrr(
        game(101).map(|pc_us| (pc_us, pc_us + 9_000)),
        10_000_000,
        |_| false,
    )
    .line()
    .unwrap();
    assert!(
        line.starts_with("100 of 100 pictures had no refresh of their own"),
        "{line}"
    );
}

#[test]
fn a_display_that_repeats_a_picture_by_itself_tells_when_it_never_stopped() {
    // The second scan follows the first without a gap: the first began a scan before it.
    assert_eq!(scanned(0, SCAN_US + 400, SCAN_US), Scanned::At(400));
    assert_eq!(scanned(0, 2 * SCAN_US - 100, SCAN_US), Scanned::At(0));
    // It waited 3 ms in between, before its own repeat or after: nobody knows.
    assert_eq!(scanned(0, SCAN_US + 3_000, SCAN_US), Scanned::Unknown);
    // The first after the present, and none since.
    assert_eq!(scanned(1_000, 5_000, SCAN_US), Scanned::At(5_000));
    assert_eq!(
        scanned(1_000, 900, SCAN_US),
        Scanned::At(900),
        "the clocks' own error"
    );
    assert_eq!(scanned(1_000, 700, SCAN_US), Scanned::Never);
    assert_eq!(
        scanned(1_000, 5_000, 0),
        Scanned::At(5_000),
        "no scan length, no division"
    );
}

#[test]
fn a_reading_during_a_scan_frees_the_display_at_its_end() {
    let beam = Beam {
        rows: 1080,
        blank_rows: 35,
        total_rows: 1115,
        scan_ns: 8_270_000,
        refresh_hz: 121.0,
        lines_per_ms: 134.9,
        vblank_fraction: 0.51,
        scans: 14,
        idle_from: 1249,
        longest_idle_ns: 17_000_000,
        idle_scans: 14,
    };
    let half = Reading::new(&beam, 557);
    assert_eq!(half.scan_us, 8_270);
    assert!(half.since_scan_us.abs_diff(4_129) <= 1 && half.left_us.abs_diff(4_136) <= 1);
    let waits = Reading::new(&beam, 2_000);
    assert_eq!(waits.left_us, 0);
    assert!(waits.since_scan_us.abs_diff(14_825) <= 1);
}

/// V-Sync on a fixed 60 Hz screen: DXGI tells of the present before the last one, at the refresh
/// that ended up showing it.
fn vsync(n: u32, tells: impl Fn(u32) -> bool) -> ScreenTimes {
    const PERIOD_US: u64 = 16_667;
    let mut times = ScreenTimes::default();
    for i in 0..n {
        let sync_us = 1_000_000 + u64::from(i) * PERIOD_US;
        let flip = Flip {
            present_count: 50 + i,
            stat_present_count: if tells(i) { 49 + i } else { 7 },
            stat_present_refresh: 9_000 + i,
            // The refresh after the one that showed it is the last one timed.
            stat_sync_refresh: 9_001 + i,
            stat_sync_us: sync_us,
            ..Default::default()
        };
        let pc_us = 500_000 + u64::from(i) * PERIOD_US;
        times.presented(
            (i, rtp(pc_us)),
            sync_us + 2_000,
            sync_us + 2_100,
            PERIOD_US,
            Told::Refresh(flip),
        );
    }
    times
}

#[test]
fn a_v_sync_stream_goes_by_the_refresh_dxgi_counted() {
    let times = vsync(600, |_| true);
    assert_eq!(times.by_refresh, 599, "the first is told of nothing yet");
    let line = times.line().unwrap();
    assert!(
        line.contains("the screen was off the PC's timing by p50/p95/p99 0.0"),
        "{line}"
    );
    assert!(
        line.contains("going by DXGI's statistics (599 pictures); the PC's own"),
        "{line}"
    );
    assert!(!line.contains("no refresh of their own"), "{line}");
}

#[test]
fn statistics_that_stand_still_are_no_time_on_the_screen() {
    // As with tearing presents, and in exclusive fullscreen.
    let line = vsync(600, |_| false).line().unwrap();
    assert!(
        line.starts_with("Windows did not tell when the screen showed the pictures (0 of 599 intervals), so this is no time on the screen: from picture to picture the present calls were off the PC's timing by "),
        "{line}"
    );
    assert!(!line.contains("the screen was off"), "{line}");
    // Told of fewer than half, the few are not passed off for the stream.
    let line = vsync(600, |i| i < 200).line().unwrap();
    assert!(line.contains("(198 of 599 intervals)"), "{line}");
    assert!(ScreenTimes::default().line().is_none());
}

/// What the screen before showed, and a scan still awaited there, are in nothing said of the next.
#[test]
fn another_screen_starts_everything_over_and_the_line_says_so() {
    let mut times = vrr(
        game(301).map(|pc_us| (pc_us, pc_us + 9_000)),
        30_000,
        |number| number % 3 != 1,
    );
    times.new_display();
    assert!(times.line().is_none(), "nothing shown here yet");
    for number in 0..100_u32 {
        let at_us = 60_000_000 + u64::from(number) * 16_670;
        let told = Told::Scan(Reading {
            since_scan_us: 16_270,
            left_us: 0,
            scan_us: SCAN_US,
        });
        times.presented((number, rtp(at_us)), at_us, at_us + 60, REFRESH_US, told);
    }
    assert_eq!((times.by_scan, times.never), (99, 0));
    let line = times.line().unwrap();
    assert!(
        line.starts_with(
            "since the window came to this screen, from picture to picture the screen"
        ),
        "{line}"
    );
    assert!(line.contains(", 0.0% of 98 by more than half"), "{line}");
}

#[test]
fn a_picture_the_stream_repeats_is_told_by_the_reading_before_the_repeat() {
    let mut times = ScreenTimes::default();
    let reading = |since_scan_us| Reading {
        since_scan_us,
        left_us: 0,
        scan_us: SCAN_US,
    };
    // Pictures 25 ms apart whose scans begin 400 us after the present, each repeated 11 ms later.
    for n in 0..10u64 {
        let at_us = 100_000 + n * 25_000;
        times.presented(
            (n as u32, rtp(n * 25_000)),
            at_us,
            at_us + 50,
            REFRESH_US,
            Told::Scan(reading(13_600)),
        );
        times.before_repeat(at_us + 11_000, reading(10_600));
        times.redrawn();
    }
    assert_eq!((times.by_scan, times.never), (10, 0));
    assert_eq!(times.even.screen.intervals(), 9);
    // A second repeat of the same picture says nothing new.
    times.before_repeat(100_000 + 9 * 25_000 + 22_000, reading(10_600));
    assert_eq!(times.by_scan, 10);
    // The picture's scan had not begun when the repeat was due: it is not known to have had none.
    times.presented(
        (10, rtp(250_000)),
        350_000,
        350_050,
        REFRESH_US,
        Told::Scan(reading(13_600)),
    );
    times.before_repeat(361_000, reading(24_600));
    assert_eq!((times.by_scan, times.never), (10, 0));
}

#[test]
fn nothing_told_a_redraw_and_another_source_leave_no_wrong_time() {
    let mut times = ScreenTimes::default();
    let read = |since_scan_us| {
        Told::Scan(Reading {
            since_scan_us,
            left_us: 0,
            scan_us: SCAN_US,
        })
    };
    times.presented((1, 0), 100_000, 100_050, REFRESH_US, read(12_000));
    times.redrawn();
    times.presented((2, 1_500), 116_670, 116_720, REFRESH_US, read(9_000));
    assert_eq!(times.by_scan, 0, "that scan may be the redraw's");
    times.presented((3, 3_000), 133_340, 133_390, REFRESH_US, read(16_270));
    assert_eq!(times.by_scan, 1);
    // The display check starts over: the next reading comes after a gap in them.
    times.presented((4, 4_500), 150_010, 150_060, REFRESH_US, Told::Nothing);
    times.presented((5, 6_000), 166_680, 166_730, REFRESH_US, read(16_270));
    assert_eq!((times.by_scan, times.never), (1, 0));
    times.presented((6, 7_500), 183_350, 183_400, REFRESH_US, read(16_270));
    assert_eq!(times.by_scan, 2);
    assert_eq!(
        times.even.screen.intervals(),
        0,
        "no interval runs over the gap"
    );
    assert_eq!(times.calls.intervals(), 5);
}
