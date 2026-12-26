use std::time::Duration;

use nightjar_core::frame_gen::{Method, Search, Trial};

use super::timing::{Schedule, Screen, Shows};
use super::*;

/// The overlay's line for a second, in English.
fn said(own: &mut FrameGen) -> String {
    let [line, _] = own.lines(1.0);
    line
}

fn screen(hz: f64, shows: Shows) -> Screen {
    Screen {
        refresh_us: (1e6 / hz) as u64,
        shows,
        // Between a picture at a whole multiple of the refresh and the next one.
        refreshed_us: Some(4_000),
    }
}

/// A display and a stream, with and without predicted pictures in between.
struct Run {
    /// When each picture of the stream is seen.
    seen: Vec<u64>,
    /// The predicted ones: when seen, and how far on.
    predicted: Vec<(u64, f32)>,
}

/// Pictures at `arrivals` on a display; `known` when its refreshes are, `on` for predicted ones.
/// A present at a refresh waits behind the one before it, as V-Sync's queue does.
fn run(arrivals: &[u64], period: u64, display: Screen, known: bool, on: bool) -> Run {
    let refresh = display.refresh_us;
    // The refreshes are at whole multiples, half a millisecond on.
    let at_refresh = |t: u64| t.saturating_sub(500).div_ceil(refresh) * refresh + 500;
    let mut out = Run {
        seen: Vec::new(),
        predicted: Vec::new(),
    };
    let mut schedule = Schedule::default();
    let mut busy_until = 0u64;
    let mut show = |at: u64| {
        let seen = match display.shows {
            Shows::AtRefresh => at_refresh(at).max(busy_until),
            Shows::AtOnce => at,
            Shows::Follows => at.max(busy_until),
        };
        busy_until = seen
            + if display.shows == Shows::AtOnce {
                0
            } else {
                refresh
            };
        seen
    };
    for (index, &arrival) in arrivals.iter().enumerate() {
        let number = index as u32;
        let screen = |now: u64| Screen {
            refreshed_us: known.then(|| (now.saturating_sub(500) / refresh) * refresh + 500),
            ..display
        };
        schedule.picture(number, index as u64 * period + 1, arrival, 0, false);
        schedule.drawing(0.0, None);
        out.seen.push(show(arrival));
        schedule.presented(arrival);
        schedule.ready(number);
        let end = arrivals.get(index + 1).copied().unwrap_or(arrival);
        let mut now = arrival;
        if !on {
            continue;
        }
        while let Some(due) = schedule.due_us(now, &screen(now), None) {
            // The loop wakes a little late.
            now = due.max(now) + 60;
            if now >= end {
                break;
            }
            if schedule.fills(now, &screen(now), None) {
                let phase = schedule.phase_at(now, &screen(now));
                schedule.drawing(phase, None);
                out.predicted.push((show(now), phase));
                schedule.presented(now);
            }
        }
    }
    out
}

fn noise(seed: &mut u64) -> f64 {
    *seed = seed
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    (*seed >> 40) as f64 / f64::from(1 << 24) * 2.0 - 1.0
}

fn arrivals(period: u64, jitter_us: f64, start: u64) -> Vec<u64> {
    let mut seed = 7;
    (0..600)
        .map(|n| start + 5_000 + n * period + (noise(&mut seed) * jitter_us + jitter_us) as u64)
        .collect()
}

#[test]
fn no_picture_of_a_steady_stream_is_seen_later_for_it() {
    for fps in [30.0, 40.0, 60.0, 72.0, 90.0, 120.0] {
        for hz in [60.0, 90.0, 119.88, 144.0, 165.0, 240.0] {
            for shows in [Shows::AtRefresh, Shows::AtOnce, Shows::Follows] {
                for known in [true, false] {
                    let period = (1e6 / fps) as u64;
                    let times = arrivals(period, 300.0, (hz * 13.0) as u64);
                    let display = screen(hz, shows);
                    let without = run(&times, period, display, known, false);
                    let with = run(&times, period, display, known, true);
                    let later = with
                        .seen
                        .iter()
                        .zip(&without.seen)
                        .filter(|(with, without)| with > without)
                        .count();
                    assert_eq!(
                        later, 0,
                        "{fps} fps on {hz} Hz, {shows:?}, refreshes known: {known}"
                    );
                }
            }
        }
    }
}

/// A network's jitter is no rhythm: now and then a picture comes earlier than any before.
#[test]
fn on_an_uneven_link_hardly_any_picture_is_later() {
    for (fps, hz) in [(60.0, 120.0), (60.0, 144.0), (60.0, 240.0), (30.0, 60.0)] {
        let period = (1e6 / fps) as u64;
        let times = arrivals(period, 2_000.0, 0);
        let display = screen(hz, Shows::AtRefresh);
        let without = run(&times, period, display, true, false);
        let with = run(&times, period, display, true, true);
        let later = with.seen.iter().zip(&without.seen).filter(|(a, b)| a > b);
        let later = later.count();
        assert!(later <= times.len() / 50, "{fps} on {hz}: {later}");
        assert!(with.predicted.len() > times.len() / 4, "{fps} on {hz}");
    }
}

#[test]
fn sixty_pictures_fill_a_faster_screen() {
    let period = 16_667;
    let times = arrivals(period, 200.0, 0);
    for (hz, shows, each) in [
        (120.0, Shows::AtRefresh, 1.0),
        (240.0, Shows::AtRefresh, 3.0),
        (165.0, Shows::Follows, 1.0),
        (240.0, Shows::Follows, 2.0),
    ] {
        let with = run(&times, period, screen(hz, shows), true, true);
        let share = with.predicted.len() as f64 / times.len() as f64;
        assert!(
            (share - each).abs() < 0.35,
            "{hz} Hz {shows:?}: {share} a picture"
        );
    }
    // 60 Hz has nothing to fill, and a 120 Hz VRR screen would keep the next picture waiting.
    for (hz, shows) in [(60.0, Shows::AtRefresh), (120.0, Shows::Follows)] {
        assert!(
            run(&times, period, screen(hz, shows), true, true)
                .predicted
                .is_empty()
        );
    }
}

#[test]
fn half_way_between_two_pictures_the_motion_is_half_done() {
    let times = arrivals(16_667, 100.0, 0);
    let with = run(&times, 16_667, screen(120.0, Shows::AtRefresh), true, true);
    let odd = with
        .predicted
        .iter()
        .filter(|(_, phase)| (phase - 0.5).abs() > 0.02)
        .count();
    assert!(odd <= 2, "{odd} of {}", with.predicted.len());
}

#[test]
fn a_view_that_stopped_ends_on_its_own_picture() {
    let display = screen(120.0, Shows::AtRefresh);
    let mut schedule = Schedule::default();
    for n in 0..5u64 {
        schedule.picture(n as u32, n * 16_667 + 1, n * 16_667, 0, false);
        schedule.drawing(0.0, None);
        schedule.presented(n * 16_667);
        schedule.ready(n as u32);
    }
    let last = 4 * 16_667;
    let due = schedule
        .due_us(last, &display, None)
        .expect("a refresh to fill");
    assert!(schedule.fills(due, &display, None));
    schedule.drawing(schedule.phase_at(due, &display), None);
    assert!(schedule.presented(due), "a predicted one");
    let settled = schedule
        .due_us(due, &display, None)
        .expect("it has to go back");
    assert!(settled > last + 3 * 16_667 && settled < last + 6 * 16_667);
    assert!(
        !schedule.fills(settled - 20_000, &display, None),
        "the next picture is late: nothing in its way"
    );
    assert!(schedule.fills(settled, &display, None));
    assert_eq!(schedule.phase_at(settled, &display), 0.0);
    schedule.drawing(0.0, None);
    assert!(!schedule.presented(settled));
    assert_eq!(schedule.due_us(settled, &display, None), None, "at rest");
}

#[test]
fn a_waiting_picture_has_its_refresh_to_itself() {
    let display = screen(120.0, Shows::AtRefresh);
    let mut schedule = Schedule::default();
    for n in 0..5u64 {
        schedule.picture(n as u32, n * 16_667 + 1, n * 16_667, 0, false);
        schedule.presented(n * 16_667);
        schedule.ready(n as u32);
    }
    let now = 4 * 16_667 + 8_400;
    assert!(schedule.fills(now, &display, None));
    assert!(schedule.fills(now, &display, Some(now + 8_200)));
    assert!(!schedule.fills(now, &display, Some(now + 3_000)));
}

#[test]
fn nothing_moves_without_its_motion_or_after_a_pause() {
    let display = screen(120.0, Shows::AtRefresh);
    let mut schedule = Schedule::default();
    schedule.picture(1, 1, 0, 0, false);
    schedule.presented(0);
    schedule.ready(1);
    assert_eq!(schedule.due_us(0, &display, None), None, "one picture");
    schedule.picture(2, 16_668, 16_667, 0, false);
    schedule.presented(16_667);
    assert_eq!(schedule.phase_at(25_000, &display), 0.0, "not searched yet");
    schedule.ready(1);
    assert_eq!(schedule.phase_at(25_000, &display), 0.0, "an older one's");
    schedule.ready(2);
    assert!((schedule.phase_at(25_000, &display) - 0.5).abs() < 0.001);
    schedule.picture(3, 900_000, 900_000, 0, false);
    schedule.presented(900_000);
    schedule.ready(3);
    assert_eq!(schedule.phase_at(908_400, &display), 0.0, "a pause");
}

fn arrival(number: u32, host_us: u64) -> Arrival {
    Arrival {
        number,
        host_us,
        ..Arrival::default()
    }
}

fn trial(search: Search, right: f32, us: u64) -> Trial {
    Trial {
        search,
        size: (1920, 1080),
        right,
        took: Duration::from_micros(us),
    }
}

#[test]
fn a_failing_search_gives_way_and_the_last_one_is_said() {
    let refresh = 8_333;
    let mut gen_ = FrameGen::default();
    gen_.tried(trial(Search::Shader, 0.95, 1_500));
    gen_.tried(trial(Search::NvidiaOpticalFlow, 0.97, 400));
    assert_eq!(gen_.choose(refresh), Some(Search::NvidiaOpticalFlow));
    assert_eq!(
        gen_.search_failed("device lost", refresh),
        Some(Search::Shader)
    );
    assert!(gen_.on() && gen_.take_notice().is_none());
    assert_eq!(gen_.search_failed("again", refresh), None);
    assert_eq!(gen_.state(), Err(Off::Search));
    assert!(
        gen_.take_notice()
            .is_some_and(|text| text.contains("search"))
    );
    assert!(gen_.take_notice().is_none(), "once");
    assert!(said(&mut gen_).starts_with("off"));
}

#[test]
fn another_search_than_the_chosen_one_is_said_once() {
    let refresh = 8_333;
    let chip = |right| trial(Search::Direct3D12, right, 400);
    let shader = |us| trial(Search::Shader, 0.95, us);

    // The chip's finds nothing: ours stands in, with its margin.
    let mut own = FrameGen::new(Method::Chip);
    own.tried(chip(0.2));
    own.tried(shader(1_500));
    assert_eq!(own.choose(refresh), Some(Search::Shader));
    let said = own.take_notice().unwrap();
    assert!(said.contains("uses Nightjar’s own search"), "{said}");
    assert!(own.take_notice().is_none());

    // It fails later: said then, once.
    let mut own = FrameGen::new(Method::Chip);
    own.tried(chip(0.95));
    own.tried(shader(1_500));
    assert_eq!(own.choose(refresh), Some(Search::Direct3D12));
    assert!(own.take_notice().is_none());
    assert_eq!(own.search_failed("gone", refresh), Some(Search::Shader));
    assert!(own.take_notice().is_some() && own.take_notice().is_none());

    // Ours by hand may take what a stream may; Automatic would have taken the chip's.
    let mut own = FrameGen::new(Method::Own);
    own.tried(chip(0.95));
    own.tried(shader(2_080));
    assert_eq!(own.choose(refresh), Some(Search::Shader));
    assert!(own.take_notice().is_none());

    // Off says why it is off, and nothing of a search in use.
    let mut own = FrameGen::new(Method::Own);
    own.tried(chip(0.95));
    own.tried(shader(5_000));
    assert_eq!(own.choose(refresh), Some(Search::Direct3D12));
    own.turn_off(Off::Renderer);
    assert!(own.take_notice().unwrap().contains("is off"));
    assert!(own.take_notice().is_none());
}

/// Chosen on a stream whose renderer has no optical flow: the next one brings it.
#[test]
fn a_search_that_only_needs_a_reconnect_says_that() {
    let mut own = FrameGen::new(Method::Chip);
    own.tried(trial(Search::Shader, 0.95, 400));
    own.chip_needs_reconnect(true);
    assert_eq!(own.choose(8_333), Some(Search::Shader));
    let said = own.take_notice().unwrap();
    assert!(said.contains("reconnect"), "{said}");
    assert_eq!(own.search_shown(), said);
}

#[test]
fn it_rests_with_a_lowest_delay_pacing_and_says_so_once() {
    let mut own = FrameGen::default();
    own.rest(Some("Low latency"));
    assert_eq!(own.state(), Err(Off::Pacing));
    let notice = own.take_notice().unwrap();
    assert!(
        notice.contains("Balanced frame pacing, not Low latency"),
        "{notice}"
    );
    assert!(own.take_notice().is_none());
    // Tried all the same: ready, and still nothing is drawn.
    own.tried(trial(Search::Shader, 0.95, 1_500));
    own.choose(8_333);
    assert!(!own.on());
    let display = screen(120.0, Shows::AtRefresh);
    own.picture(arrival(1, 1), 0, &display);
    own.motion_asked(1);
    assert_eq!(own.draw(8_400, &display, false), 0.0);
    assert!(said(&mut own).starts_with("off, "));
    // The display follows the pictures now: no pacing is in charge.
    own.rest(None);
    assert!(own.on() && own.take_notice().is_none());
    own.rest(Some("Low latency"));
    assert!(own.take_notice().is_none(), "once");
}

#[test]
fn a_right_but_slow_search_is_called_slow() {
    let mut gen_ = FrameGen::default();
    gen_.tried(trial(Search::Shader, 0.95, 5_000));
    assert_eq!(gen_.choose(8_333), None);
    assert_eq!(gen_.state(), Err(Off::Slow));
}

#[test]
fn work_that_is_not_done_in_time_ends_it_after_some_seconds_only() {
    let refresh = 8_000;
    let mut gen_ = FrameGen::default();
    gen_.tried(trial(Search::Shader, 0.95, 1_500));
    gen_.choose(refresh);
    for n in 0..200u64 {
        gen_.cost(n * 16_667, 6_000, refresh);
    }
    assert!(gen_.on(), "three seconds");
    // A quiet moment starts the count again.
    for n in 200..230u64 {
        gen_.cost(n * 16_667, 500, refresh);
    }
    for n in 230..460u64 {
        gen_.cost(n * 16_667, 6_000, refresh);
    }
    assert!(gen_.on());
    for n in 460..520u64 {
        gen_.cost(n * 16_667, 6_000, refresh);
    }
    assert_eq!(gen_.state(), Err(Off::Slow));
}

#[test]
fn a_screen_without_free_refreshes_is_said_once_and_stays_ready() {
    let mut gen_ = FrameGen::default();
    gen_.tried(trial(Search::Shader, 0.95, 1_500));
    gen_.choose(16_667);
    let display = screen(60.0, Shows::AtRefresh);
    let mut said = 0;
    for n in 0..900u32 {
        let at = u64::from(n) * 16_667;
        gen_.picture(arrival(n, at + 1), at, &display);
        said += u32::from(gen_.take_notice().is_some());
    }
    assert_eq!(said, 1);
    assert!(gen_.on());
}

/// Something else keeps every refresh, as fractional V-Sync did: that is no lack of them, so the player
/// is not told so. It is in the log once, but not over a view that stands still.
#[test]
fn a_stream_that_never_gets_one_is_in_the_log_only() {
    let display = screen(120.0, Shows::AtRefresh);
    let run = |still: bool, filled: bool| {
        let mut gen_ = FrameGen::default();
        gen_.tried(trial(Search::Shader, 0.95, 1_500));
        gen_.choose(8_333);
        for n in 0..900u32 {
            let at = u64::from(n) * 16_667;
            gen_.picture(arrival(n, at + 1), at, &display);
            gen_.draw(at, &display, false);
            gen_.presented(at, true);
            gen_.motion_asked(n);
            if still && n > 0 {
                gen_.compared(n, 0.0, 0.0);
            } else if filled && gen_.draw(at + 8_400, &display, false) > 0.0 {
                gen_.presented(at + 8_400, false);
            }
            assert!(gen_.take_notice().is_none());
        }
        assert!(gen_.on());
        gen_.none_said
    };
    assert!(run(false, false));
    assert!(!run(false, true));
    assert!(!run(true, false));
}

#[test]
fn the_overlay_counts_predicted_pictures_apart() {
    let display = screen(120.0, Shows::AtRefresh);
    let mut gen_ = FrameGen::default();
    gen_.tried(trial(Search::Shader, 0.95, 1_500));
    gen_.choose(8_333);
    for n in 0..60u32 {
        let at = u64::from(n) * 16_667;
        gen_.picture(arrival(n, at + 1), at, &display);
        assert_eq!(gen_.draw(at, &display, false), 0.0, "the stream's own");
        gen_.presented(at, true);
        gen_.motion_asked(n);
        let due = at + 8_400;
        if gen_.fills(due, &display, None) {
            assert!(gen_.draw(due, &display, false) > 0.0);
            gen_.presented(due, false);
        }
    }
    // All but the first, which has no motion yet.
    let line = said(&mut gen_);
    assert!(line.starts_with("119 fps shown, 60 from the PC"), "{line}");
    assert_eq!(said(&mut gen_), "no refreshes to fill");
    let at = 61 * 16_667;
    assert_eq!(gen_.draw(at, &display, true), 0.0, "motion cover has it");
}

/// A graphics chip just fast enough at the start stays on in the stream, where it runs at a third of its
/// clock between the pictures: measured with 1.5 ms at the start and 4.3 ms at 60 fps.
#[test]
fn a_start_near_the_limit_does_not_turn_itself_off() {
    let refresh_us = 8_333;
    let mut gen_ = FrameGen::default();
    let small = Trial {
        size: (1280, 720),
        ..trial(Search::Shader, 1.0, 1_660)
    };
    gen_.tried(trial(Search::Shader, 1.0, 1_700));
    gen_.tried(small);
    assert_eq!(gen_.choose(refresh_us), Some(Search::Shader));
    for n in 0..1_000 {
        gen_.cost(
            n * 16_667,
            [1_660, 4_300, 5_300][n as usize % 3],
            refresh_us,
        );
    }
    assert!(gen_.on());
    gen_.shown.predicted = 60;
    let line = said(&mut gen_);
    assert!(line.contains("(Nightjar’s own, 1280x720, "), "{line}");
    for n in 1_000..1_400 {
        gen_.cost(n * 16_667, 6_500, refresh_us);
    }
    assert_eq!(gen_.state(), Err(Off::Slow));
}

/// On a fast screen a search has half of the time between two pictures, where the platform draws from a
/// motion only once it is there; and how far they are apart is not read from a stream's first two.
#[test]
fn a_fast_screen_asks_no_faster_search_than_the_stream_does() {
    let display = screen(480.0, Shows::AtRefresh);
    let slow = trial(Search::Shader, 0.95, 1_200);
    for says_when in [false, true] {
        let mut own = FrameGen::default();
        own.tried(slow);
        if says_when {
            own.may_search_at(vec![slow.size]);
        }
        let mut at = 0;
        for n in 0..9u32 {
            own.picture(arrival(n + 1, at), at, &display);
            assert_eq!(own.knows_rate(), n >= 5, "{n}");
            // The first is long on its own.
            at += if n == 0 { 90_000 } else { 16_667 };
        }
        let chosen = own.choose(display.refresh_us);
        assert_eq!(chosen.is_some(), says_when);
    }
}

#[test]
fn nothing_is_searched_for_a_screen_without_free_refreshes() {
    for (hz, wanted) in [(60.0, false), (75.0, false), (120.0, true)] {
        let display = screen(hz, Shows::AtRefresh);
        let mut own = FrameGen::default();
        for n in 0..9u32 {
            let at = u64::from(n) * 16_667;
            own.picture(arrival(n + 1, at), at, &display);
        }
        assert_eq!(own.worth_searching(&display), wanted, "{hz}");
        // A game at half the stream's rate has its repeats moved on, on any screen.
        for n in 9..19u32 {
            let at = u64::from(n) * 16_667;
            own.picture(arrival(n + 1, at), at, &display);
            own.compared(n + 1, if n % 2 == 0 { 0.5 } else { 0.0 }, 0.0);
        }
        assert!(own.worth_searching(&display), "{hz}");
    }
}

/// A VRR screen shows the desktop's pointer moved only with a present. Generated pictures are such presents
/// while the stream moves; over a view that stands still there are none, and the pointer's own take over.
#[test]
fn the_pointer_has_the_refreshes_of_a_view_that_stands_still() {
    use crate::stream::pointer_refresh::PointerRefresh;
    /// How long the comparison with the picture before takes.
    const COMPARES: u64 = 4_000;
    // 60 fps leave a 120 Hz screen nothing to fill.
    for (hz, game_us) in [(144.0, 16_667), (120.0, 20_833), (120.0, 25_000)] {
        let display = Screen {
            refreshed_us: None,
            ..screen(hz, Shows::Follows)
        };
        let refresh = display.refresh_us;
        // A game, the PC's pause after its last picture, and that one again at 48 fps.
        let mut pictures: Vec<(u64, bool)> = (0..240).map(|n| (n * game_us, true)).collect();
        let stops = pictures.last().unwrap().0;
        pictures.extend((0..100).map(|n| (stops + 67_000 + n * 20_833, false)));
        let mut gen_ = FrameGen::default();
        gen_.tried(trial(Search::Shader, 0.95, 1_200));
        assert_eq!(gen_.choose(refresh), Some(Search::Shader));
        let mut pointer = PointerRefresh::default();
        let (mut generated, mut own, mut presents) = (0, Vec::new(), Vec::new());
        let (mut next, mut answer) = (0, None::<(u32, bool, u64)>);
        for now in (0..pictures.last().unwrap().0).step_by(100) {
            pointer.look(Some((now as f32, 0.0)), now);
            if let Some((number, new, _)) = answer.take_if(|(.., at)| now >= *at) {
                gen_.compared(number, if new { 0.4 } else { 0.0 }, 0.0);
            }
            if let Some(&(at, new)) = pictures.get(next).filter(|picture| now >= picture.0) {
                let number = next as u32;
                let bytes = if new { 1_000 + number } else { 1_239 };
                let came = Arrival {
                    bytes,
                    again: gen_.expects_again(bytes),
                    ..arrival(number, at + 1)
                };
                gen_.picture(came, now, &display);
                gen_.draw(now, &display, false);
                gen_.presented(now, true);
                pointer.presented(now, Some(bytes));
                gen_.motion_asked(number);
                answer = Some((number, new, now + COMPARES));
                next += 1;
            } else if gen_.fills(now, &display, None) {
                gen_.draw(now, &display, false);
                gen_.presented(now, false);
                pointer.presented(now, None);
                generated += u32::from(now < stops);
            } else if !gen_.moves_on(now, &display)
                && (pointer.due_us(refresh, now)).is_some_and(|due| now >= due)
            {
                gen_.draw(now, &display, false);
                gen_.presented(now, false);
                pointer.presented(now, None);
                own.push(now);
            } else {
                continue;
            }
            presents.push(now);
        }
        assert!(generated > 200, "{game_us}: {generated}");
        // The rate is not known over the first pictures: nothing is generated there yet.
        let running = own.iter().filter(|&&at| at > 20 * game_us && at < stops);
        assert_eq!(running.count(), 0, "{game_us}: the game has them");
        // From the second repeat on, which tells that the desktop stands still.
        let still = stops + 67_000 + 2 * 20_833;
        let longest = (presents.windows(2).filter(|two| two[0] >= still))
            .map(|two| two[1] - two[0])
            .max();
        assert!(longest <= Some(refresh + 100), "{game_us}: {longest:?}");
    }
}

#[test]
fn the_shader_keeps_the_size_metal_prepared_for_video_toolbox() {
    let mut own = FrameGen::new(Method::Chip);
    let refresh = 8_333;
    own.tried(trial(Search::Shader, 0.95, 1_000));
    own.tried(trial(Search::VideoToolbox, 0.95, 5_000));
    own.tried(Trial {
        size: (1280, 720),
        ..trial(Search::VideoToolbox, 0.95, 900)
    });
    assert_eq!(own.choose(refresh), Some(Search::VideoToolbox));
    assert_eq!(own.search_failed("lost", refresh), Some(Search::Shader));
    assert_eq!(own.edge(), 1280);
    own.shown.predicted = 1;
    assert!(said(&mut own).contains("1280x720"));
}

#[test]
fn a_game_that_slows_down_after_startup_is_found_on_a_full_screen() {
    let display = screen(60., Shows::AtRefresh);
    for stride in [2, 3, 4, 5, 6, 8, 15, 30, 46, 47] {
        for phase in 0..stride {
            let mut own = FrameGen::default();
            let mut last = false;
            let mut searched = 0;
            let mut found = false;
            for n in 0..=(470 + 139 * stride) {
                let at = u64::from(n) * 16_667;
                let again = n >= 470 && n % stride == phase;
                // Constant bit rate: only the comparison can tell a repeat.
                own.picture(
                    Arrival {
                        bytes: 42_000,
                        ..arrival(n + 1, at)
                    },
                    at,
                    &display,
                );
                let look = own.worth_searching(&display);
                if look && last {
                    searched += 1;
                    own.compared(n + 1, if again { 0.0 } else { 0.5 }, 0.);
                } else if look {
                    own.unsearched();
                }
                last = look;
                if n == 469 {
                    assert_eq!(searched, 20);
                }
                if own.schedule.repeats() {
                    found = true;
                    break;
                }
            }
            assert!(found, "one in {stride}, phase {phase}");
        }
    }
}
