//! Motion cover against a stream whose camera and timing are known: messages, pictures and
//! refreshes at their own times, some of them lost.

use super::*;

const PERIOD: u64 = 16_667;
/// How long after its message a picture is drawn.
const DELAY: u64 = 14_000;
/// The camera's move from each picture to the next: a turn, 1 % of the picture.
const TURN: f32 = 0.01;

fn turn(by: f32) -> Step {
    Step::Moved(Move([1.0, 0.0, by, 0.0, 1.0, 0.0, 0.0, 0.0]))
}

/// The message of `frame`, its own move not measured yet.
fn message(frame: u32, step: impl Fn(u32) -> Step) -> Moves {
    Moves {
        frame,
        skip: 1,
        steps: (1..=6).map(|back| step(frame.wrapping_sub(back))).collect(),
    }
}

/// When frame `frame`'s message arrives.
fn sent(frame: u32) -> u64 {
    u64::from(frame) * PERIOD
}

/// What one refresh showed.
#[derive(Clone, Copy, Debug)]
struct Shown {
    at_us: u64,
    picture: u32,
    placed: Option<Placed>,
}

impl Shown {
    /// Which moment of the stream's constant turn it shows, in pictures.
    fn moment(&self) -> f32 {
        self.picture as f32 + self.placed.map_or(0.0, |placed| placed.by.0[2] / TURN)
    }
}

/// Plays frames 1 to `last` to a 120 Hz screen: a picture is drawn when it comes, and looked at
/// again every refresh until the next one.
fn play(
    cover: &mut Cover,
    last: u32,
    step: impl Fn(u32) -> Step,
    heard: impl Fn(u32) -> bool,
    drawn_at: impl Fn(u32) -> Option<u64>,
) -> Vec<Shown> {
    let mut out: Vec<Shown> = Vec::new();
    let mut next_message = 1;
    let mut held: Option<u32> = None;
    for at_us in (0..sent(last) + DELAY).step_by(1_000) {
        while next_message <= last && sent(next_message) <= at_us {
            if heard(next_message) {
                cover.on_moves(&message(next_message, &step), at_us);
            }
            next_message += 1;
        }
        let newest = (1..next_message)
            .rev()
            .take(40)
            .find(|&frame| drawn_at(frame).is_some_and(|due| due <= at_us));
        let fresh = newest != held;
        held = newest;
        let Some(picture) = held else { continue };
        let last_draw = out.last().map_or(0, |shown| shown.at_us);
        if !fresh {
            if at_us < last_draw + 8_333 || !cover.watches(at_us) {
                continue;
            }
            let looked = cover.place(picture, at_us, false);
            if looked == out.last().and_then(|shown| shown.placed) {
                continue;
            }
        }
        let placed = cover.place(picture, at_us, true);
        out.push(Shown {
            at_us,
            picture,
            placed,
        });
    }
    out
}

fn on_time(frame: u32) -> Option<u64> {
    Some(sent(frame) + DELAY)
}

#[test]
fn nothing_moves_while_every_picture_comes() {
    let mut cover = Cover::default();
    let shown = play(&mut cover, 200, |_| turn(TURN), |_| true, on_time);
    assert!(shown.iter().all(|shown| shown.placed.is_none()));
    // Nor while they come up to seven milliseconds early or late.
    let mut cover = Cover::default();
    let jitter = |frame: u32| Some(sent(frame) + 7_000 + u64::from(frame * 7919 % 14) * 1_000);
    let shown = play(&mut cover, 400, |_| turn(TURN), |_| true, jitter);
    assert!(shown.iter().all(|shown| shown.placed.is_none()));
    let status = cover.status();
    assert_eq!((status.gaps, status.pictures, status.heard), (0, 0, 400));
}

#[test]
fn a_gap_goes_on_moving_and_ends_without_a_jump() {
    let mut cover = Cover::default();
    let lost = 101..107;
    let shown = play(
        &mut cover,
        140,
        |_| turn(TURN),
        |_| true,
        |frame| on_time(frame).filter(|_| !lost.contains(&frame)),
    );
    let mut moments: Vec<(u64, f32)> = Vec::new();
    for shown in shown.iter().filter(|shown| shown.picture > 90) {
        // Never behind the last whole frame that was due by half a frame more than a frame, and
        // never ahead of the stream.
        let truth = (shown.at_us - DELAY) as f32 / PERIOD as f32;
        let moment = shown.moment();
        assert!(moment <= truth + 0.1, "{shown:?}: {moment} at {truth}");
        assert!(moment >= truth - 1.8, "{shown:?}: {moment} at {truth}");
        if let Some(&(_, before)) = moments.last() {
            assert!(moment >= before - 1e-3, "back from {before} to {moment}");
            assert!(moment <= before + 2.1, "on from {before} to {moment}");
        }
        moments.push((shown.at_us, moment));
    }
    assert_eq!(
        cover.status(),
        Status {
            gaps: 1,
            pictures: 6,
            heard: 140,
        }
    );
    assert!(shown.last().unwrap().placed.is_none(), "back to normal");
}

#[test]
fn moves_that_were_lost_too_come_with_a_later_message_or_from_their_neighbours() {
    let lost = 101..107;
    let mut cover = Cover::default();
    let shown = play(
        &mut cover,
        140,
        |_| turn(TURN),
        // The messages of the first four lost pictures are lost with them.
        |frame| !(101..105).contains(&frame),
        |frame| on_time(frame).filter(|_| !lost.contains(&frame)),
    );
    // Until the message of frame 105 nobody can know; then the picture catches up.
    let caught_up = shown
        .iter()
        .find(|shown| shown.picture == 100 && shown.placed.is_some())
        .unwrap();
    assert!(caught_up.at_us >= sent(105));
    assert!(caught_up.moment() >= 103.0, "{caught_up:?}");
    // Moves nobody measured: the mean of the ones beside them.
    let mut cover = Cover::default();
    let step = |frame: u32| match frame {
        102 | 103 => Step::Unknown,
        ..=101 => turn(0.01),
        _ => turn(0.03),
    };
    for frame in 80..106 {
        cover.on_moves(&message(frame, step), sent(frame));
    }
    let by = cover.reach(100, 104).unwrap().by.0[2];
    assert!((by - (0.01 + 0.02 + 0.02 + 0.03)).abs() < 1e-4, "{by}");
}

#[test]
fn a_stream_that_stops_sending_stands_still() {
    let mut cover = Cover::default();
    for frame in 1..=60 {
        cover.on_moves(&message(frame, |_| turn(TURN)), sent(frame));
        assert_eq!(cover.place(frame, sent(frame) + DELAY, true), None);
    }
    // The game shows a menu that never changes: no picture, no message, no move.
    for later in 0..60 {
        let at_us = sent(60) + DELAY + later * 8_333;
        assert_eq!(cover.place(60, at_us, true), None);
        // The looks for it end soon.
        assert_eq!(cover.watches(at_us), later * 8_333 <= cover.longest_us());
    }
}

#[test]
fn a_cut_a_long_gap_and_a_far_move_end_it() {
    let mut cover = Cover::default();
    let feed = |cover: &mut Cover, step: &dyn Fn(u32) -> Step| {
        *cover = Cover::default();
        for frame in 1..=140 {
            cover.on_moves(&message(frame, step), sent(frame));
            if frame <= 100 {
                cover.place(frame, sent(frame) + DELAY, true);
            }
        }
    };
    let far = sent(140) + DELAY;
    feed(&mut cover, &|frame| match frame {
        103 => Step::Cut,
        _ => turn(TURN),
    });
    assert_eq!(cover.place(100, far, true).unwrap().target, 102);
    // A quarter of a second at 60 fps.
    feed(&mut cover, &|_| turn(TURN));
    assert_eq!(cover.place(100, far, true).unwrap().target, 115);
    feed(&mut cover, &|_| turn(0.1));
    assert_eq!(cover.place(100, far, true).unwrap().target, 103);
    // A still camera needs no other place, and says which picture it shows.
    feed(&mut cover, &|_| Step::Still);
    let placed = cover.place(100, far, true).unwrap();
    assert_eq!((placed.by, placed.target), (Move::STILL, 115));
}

#[test]
fn frame_numbers_that_start_over_start_afresh() {
    let mut cover = Cover::default();
    play(&mut cover, 100, |_| turn(TURN), |_| true, on_time);
    cover.on_moves(&message(7, |_| turn(TURN)), sent(101));
    assert!(
        cover
            .summary()
            .contains("101 messages (step lag 0/1/2/3+ frames [0, 101, 0, 0])")
    );
    assert_eq!(cover.arrivals.len(), 1);
    assert_eq!(cover.usual_us, None);
    // An overtaken message fills in its moves and says nothing about the time.
    cover.on_moves(&message(9, |_| turn(TURN)), sent(103));
    cover.on_moves(&message(8, |_| turn(TURN)), sent(103) + 1);
    assert_eq!(cover.arrivals.back().unwrap().0, 9);
}

#[test]
fn the_summary_counts_how_far_measurements_lag_even_for_overtaken_messages() {
    let mut cover = Cover::default();
    for (frame, skip) in [(16, 0), (17, 1), (19, 3), (18, 2), (20, 8)] {
        let moves = Moves {
            frame,
            skip,
            steps: vec![Step::Still],
        };
        cover.on_moves(&moves, sent(20));
    }
    assert!(
        cover
            .summary()
            .contains("5 messages (step lag 0/1/2/3+ frames [1, 1, 1, 2])")
    );
}

#[test]
fn the_draw_owns_its_residual_until_the_next_draw() {
    let mut cover = Cover::default();
    for frame in 1..=30 {
        cover.on_moves(&message(frame, |_| turn(TURN)), sent(frame));
        cover.place(frame, sent(frame) + DELAY, true);
    }
    assert_eq!(cover.reprojection(), Plan::Ordinary);
    let at = sent(32) + 10_000;
    // The camera can carry on before the measurement for frame 31 arrives.
    cover.on_moves(&message(31, |_| turn(TURN)), sent(31));
    assert_eq!(cover.place(30, at, true).unwrap().target, 31);
    assert_eq!(cover.reprojection(), Plan::CameraOnly);
    assert_eq!(cover.diagnostics.target, 1);
    cover.on_moves(&message(32, |_| turn(TURN)), at);
    assert!(cover.residual_changed(at));
    assert_eq!(cover.place(30, at, false).unwrap().target, 31);
    assert_eq!(cover.diagnostics.eligible, 0);
    assert_eq!(cover.place(30, at, true).unwrap().target, 31);
    assert_eq!(cover.reprojection(), Plan::Residual(1.0));
    cover.place(32, at + DELAY, false);
    assert_eq!(cover.reprojection(), Plan::Residual(1.0));
    cover.place(32, at + DELAY, true);
    assert_eq!(cover.reprojection(), Plan::Ordinary);
    let summary = cover.summary();
    assert!(summary.contains(", 1 eligible,"));
    assert!(summary.contains(", 1 missing target,"));
}

#[test]
fn no_object_prediction_from_a_pair_that_skipped_a_picture() {
    let mut cover = Cover::default();
    for frame in 1..=24 {
        cover.on_moves(&message(frame, |_| Step::Still), sent(frame));
        if frame <= 20 && frame != 19 {
            cover.place(frame, sent(frame) + DELAY, true);
        }
    }
    let now = sent(22) + 10_000;
    assert!(!cover.residual_changed(now));
    assert_eq!(cover.diagnostics.nonconsecutive, 0);
    assert!(cover.place(20, now, true).is_some());
    assert_eq!(cover.reprojection(), Plan::CameraOnly);
    assert_eq!(cover.diagnostics.nonconsecutive, 1);
}
