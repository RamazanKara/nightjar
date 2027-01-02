//! A finger on a page that still coasts after a flick.

use super::*;

/// A phone's Home (rows of covers that scroll sideways) or All games (a grid).
fn phone(all_games: bool) -> Frames {
    let stores = ["steam", "epic", "gog", "xbox", "ubisoft", "ea"];
    let names: Vec<(String, &str)> = (0..60)
        .map(|n| (format!("Game {n:02}"), stores[n / 10]))
        .collect();
    let games: Vec<_> = names.iter().map(|(n, s)| (n.as_str(), *s, true)).collect();
    let mut f = home_with_stores(&games);
    f.l.ios = true;
    f.size = vec2(390.0, 844.0);
    let touch = |phase| egui::Event::Touch {
        device_id: egui::TouchDeviceId(0),
        id: egui::TouchId(0),
        phase,
        pos: Pos2::ZERO,
        force: None,
    };
    f.frame(vec![
        touch(egui::TouchPhase::Start),
        touch(egui::TouchPhase::End),
    ]);
    f.settle();
    if all_games {
        f.l.open(Screen::AllGames);
        f.settle();
    }
    f
}

pub(super) fn finger(pos: Pos2, pressed: bool) -> Vec<egui::Event> {
    let button = egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let mut events = vec![egui::Event::PointerMoved(pos), button];
    if !pressed {
        events.push(egui::Event::PointerGone);
    }
    events
}

/// A frame at a phone's pace: egui takes a flick's speed from the last tenth of a second.
fn quick(f: &mut Frames, events: Vec<egui::Event>) {
    f.time -= 0.04;
    f.frame(events);
}

/// Flicks the page up.
fn flick(f: &mut Frames) {
    let from = if f.l.screen == Screen::Home {
        let heading = f.placed.iter().find(|(t, _, _)| t == "EA");
        pos2(200.0, heading.expect("a heading").1.center().y)
    } else {
        pos2(200.0, 640.0)
    };
    quick(f, finger(from, true));
    for up in [40.0, 100.0, 170.0] {
        quick(f, vec![egui::Event::PointerMoved(from - vec2(0.0, up))]);
    }
    quick(f, finger(from - vec2(0.0, 240.0), false));
    quick(f, Vec::new());
    let was = f.l.page_scrolled;
    quick(f, Vec::new());
    assert!(f.l.page_scrolled > was + 1.0, "the page coasts");
}

fn cover(f: &Frames) -> Pos2 {
    let clear = frame::bar_end(&f.ctx) + 200.0..=frame::page_rect(&f.ctx).bottom() - 120.0;
    f.placed
        .iter()
        .find(|(t, r, _)| t.starts_with("Game ") && clear.contains(&r.center().y))
        .map(|(_, r, _)| r.center() - vec2(0.0, 60.0))
        .expect("a cover")
}

fn tap(f: &mut Frames, at: Pos2) {
    f.frame(finger(at, true));
    f.frame(finger(at, false));
}

#[test]
fn a_tap_on_a_coasting_page_stops_it_and_opens_nothing() {
    for all_games in [false, true] {
        let mut f = phone(all_games);
        let page = f.l.screen;
        flick(&mut f);
        let at = cover(&f);
        let usual = f.ctx.options(|o| o.input_options.max_click_duration);
        tap(&mut f, at);
        assert_eq!(f.ctx.options(|o| o.input_options.max_click_duration), usual);
        assert_eq!(f.l.screen, page, "all games {all_games}");
        let stopped = f.l.page_scrolled;
        f.settle();
        assert_eq!(f.l.screen, page, "all games {all_games}");
        assert!(
            (f.l.page_scrolled - stopped).abs() < 1.0,
            "all games {all_games}: {stopped} to {}",
            f.l.page_scrolled
        );
        // The page stands still: the next tap opens the game under it.
        let at = cover(&f);
        tap(&mut f, at);
        f.settle();
        assert!(
            matches!(f.l.screen, Screen::Game { .. }),
            "all games {all_games}"
        );
    }
}

/// Holding a finger there is no long press either, and it drags the page on from where it stopped.
#[test]
fn a_finger_that_stops_the_page_holds_and_drags_it() {
    let mut f = phone(true);
    flick(&mut f);
    let at = cover(&f);
    f.frame(finger(at, true));
    let stopped = f.l.page_scrolled;
    for _ in 0..30 {
        f.frame(Vec::new());
    }
    assert!(f.no_dialog(), "no menu opens");
    assert!((f.l.page_scrolled - stopped).abs() < 1.0);
    f.frame(vec![egui::Event::PointerMoved(at - vec2(0.0, 50.0))]);
    f.frame(Vec::new());
    assert!((f.l.page_scrolled - stopped - 50.0).abs() < 2.0);
    f.frame(finger(at - vec2(0.0, 50.0), false));
    assert_eq!(f.l.screen, Screen::AllGames);
}

/// The bar across a phone's bottom lies over the page and does not move with it.
#[test]
fn the_tab_bar_takes_a_tap_while_the_page_coasts() {
    let mut f = phone(true);
    flick(&mut f);
    let below = frame::page_rect(&f.ctx).bottom() - 90.0;
    let home = f
        .placed
        .iter()
        .find(|(t, r, _)| t == "Games" && r.center().y > below)
        .map(|p| p.1.center())
        .expect("Games in the bar");
    tap(&mut f, home);
    f.settle();
    assert_eq!(f.l.screen, Screen::Home);
}

/// Moves a finger that came down at `from` through `by`, without lifting it.
fn drag(f: &mut Frames, from: Pos2, by: &[Vec2]) {
    quick(f, finger(from, true));
    for by in by {
        quick(f, vec![egui::Event::PointerMoved(from + *by)]);
    }
    quick(f, Vec::new());
}

/// A cover in EA's row, and a place on it.
fn cover_in_a_row(f: &Frames) -> (String, Pos2) {
    let screen = f.ctx.content_rect();
    let found = f
        .placed
        .iter()
        .find(|(t, r, _)| t.starts_with("Game 5") && screen.contains(r.center() - vec2(0.0, 60.0)));
    let (name, rect, _) = found.expect("a cover in the row");
    (name.clone(), rect.center() - vec2(0.0, 60.0))
}

fn left_of(f: &Frames, name: &str) -> f32 {
    let found = f.placed.iter().find(|(t, _, _)| t == name);
    found.expect("the cover").1.left()
}

#[test]
fn a_swipe_up_that_starts_on_a_row_of_covers_scrolls_the_page() {
    let mut f = phone(false);
    let (name, at) = cover_in_a_row(&f);
    let left = left_of(&f, &name);
    let up = [20.0, 60.0, 110.0, 170.0].map(|y| vec2(3.0, -y));
    drag(&mut f, at, &up);
    let held = f.l.page_scrolled;
    assert!(held > 100.0, "the page follows the finger: {held}");
    assert!((left_of(&f, &name) - left).abs() < 4.0, "the row stays");
    quick(
        &mut f,
        vec![egui::Event::PointerMoved(at - vec2(0.0, 240.0))],
    );
    quick(&mut f, finger(at - vec2(0.0, 300.0), false));
    f.settle();
    assert!(f.l.page_scrolled > held + 100.0, "and coasts on");
    assert_eq!(f.l.screen, Screen::Home);
}

/// Once it goes sideways it stays with the row, however it moves on.
#[test]
fn a_swipe_along_a_row_of_covers_scrolls_only_the_row() {
    let mut f = phone(false);
    let (name, at) = cover_in_a_row(&f);
    let left = left_of(&f, &name);
    let along = [vec2(-20.0, -3.0), vec2(-50.0, -20.0), vec2(-60.0, -90.0)];
    drag(&mut f, at, &along);
    assert!(left_of(&f, &name) < left - 40.0, "the row follows");
    assert!(f.l.page_scrolled.abs() < 1.0, "the page stays");
    quick(&mut f, finger(at + vec2(-60.0, -90.0), false));
    f.settle();
    assert!(f.l.page_scrolled.abs() < 1.0, "the page stays");
    assert_eq!(f.l.screen, Screen::Home);
}
