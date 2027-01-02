//! Presses on the games of Showcase's Home: the first brings Play, on the stage or on the cover, and the second starts the game.
use super::placing::first_game;
use super::walking::{at, focus, go, keys, rest, shown};
use super::*;
use crate::input_source::InputSource;
use crate::ui::tests::coast_tests::finger;

const KEYS: [(&str, [f32; 2]); 3] = [
    ("tv", [960., 540.]),
    ("desktop", [1280., 800.]),
    ("desktop", [1920., 1080.]),
];

fn in_all(key: &str) -> bool {
    key.contains(":game:")
}

/// Whether a press started a game or asked what has to be known first.
fn starts(f: &Frames, commands: &[Command]) -> bool {
    commands.iter().any(|c| matches!(c, Command::Launch { .. }))
        || f.l.pending_play.is_some()
        || matches!(f.l.dialog, Dialog::ConfirmQuit { .. })
}

fn middle(f: &Frames, key: &str) -> Pos2 {
    assert_eq!(at(f), key);
    let id = f.ctx.memory(|m| m.focused()).expect("a focus");
    f.ctx.read_response(id).expect("it is drawn").rect.center()
}

/// Home with a pointer over nothing, and the middle of a card of the row and of one in all games, in view with the row or not.
fn pointed(form: &str, size: [f32; 2], touch: bool, all: bool) -> (Frames, Pos2, Id) {
    pointed_in("showcase", form, size, touch, all)
}

fn pointed_in(
    look: &str,
    form: &str,
    size: [f32; 2],
    touch: bool,
    all: bool,
) -> (Frames, Pos2, Id) {
    let mut f = keys(form, size, look, "en", false);
    crate::ui::safe_area::set_mobile_context(
        &f.ctx,
        crate::ui::safe_area::MobileContext {
            touch_device: touch,
            ..Default::default()
        },
    );
    first_game(&mut f);
    go(&mut f, Key::ArrowRight, 1, |_| true);
    if all {
        go(&mut f, Key::ArrowDown, 8, in_all);
        go(&mut f, Key::ArrowRight, 1, |_| true);
        assert!(in_all(&at(&f)), "{}", at(&f));
    }
    rest(&mut f);
    let key = at(&f);
    let place = middle(&f, &key);
    let id = f.ctx.memory(|m| m.focused()).expect("a focus");
    f.ctx.memory_mut(|m| m.stop_text_input());
    f.l.input_source = InputSource::None;
    f.l.follow = Default::default();
    rest(&mut f);
    (f, place, id)
}

#[test]
fn plugin_a_press_in_the_row_goes_to_play_and_back() {
    for (form, size) in KEYS {
        let mut f = keys(form, size, "showcase", "en", false);
        focus(&mut f, "hero-play");
        go(&mut f, Key::ArrowDown, 1, |_| true);
        go(&mut f, Key::ArrowRight, 2, |_| false);
        // At once, before the stage has turned to it.
        let card = at(&f);
        pad_press(&mut f, Key::Enter);
        assert_eq!((at(&f).as_str(), f.l.screen), ("hero-play", Screen::Home));
        let name = shown(&f);
        assert!(f.l.pressed.cover.is_none());
        // Down and Back both return to the card.
        pad_press(&mut f, Key::ArrowDown);
        assert_eq!(at(&f), card, "{form}");
        rest(&mut f);
        assert_eq!(shown(&f), name);
        pad_press(&mut f, Key::Enter);
        assert!(!f.l.on_first_page());
        pad_press(&mut f, Key::Escape);
        assert_eq!(at(&f), card, "{form}");
        assert!(matches!(f.l.dialog, Dialog::None));
        pad_press(&mut f, Key::Enter);
        let commands = f.press(Key::Enter);
        assert!(starts(&f, &commands), "{form}: the second starts it");
        assert_eq!(f.l.screen, Screen::Home);
    }
}

#[test]
fn plugin_a_press_in_all_games_brings_play_onto_the_cover() {
    for (form, size) in KEYS {
        let mut f = keys(form, size, "showcase", "en", false);
        focus(&mut f, "hero-play");
        go(&mut f, Key::ArrowDown, 8, in_all);
        go(&mut f, Key::ArrowRight, 2, |_| false);
        let card = at(&f);
        assert!(in_all(&card), "{form}: {card}");
        rest(&mut f);
        let scrolled = f.l.page_scrolled;
        let commands = f.press(Key::Enter);
        assert!(!starts(&f, &commands), "{form}");
        assert_eq!((at(&f), f.l.screen), (card.clone(), Screen::Home));
        assert!(f.l.pressed.cover.is_some());
        assert_eq!(f.l.page_scrolled, scrolled);
        // Back takes only Play away, and so does going on.
        pad_press(&mut f, Key::Escape);
        assert!(f.l.pressed.cover.is_none());
        assert_eq!(at(&f), card);
        assert!(f.ctx.memory(|m| m.focused()).is_some());
        pad_press(&mut f, Key::Enter);
        assert!(f.l.pressed.cover.is_some());
        pad_press(&mut f, Key::ArrowLeft);
        assert!(f.l.pressed.cover.is_none());
        pad_press(&mut f, Key::ArrowRight);
        pad_press(&mut f, Key::Enter);
        let commands = f.press(Key::Enter);
        assert!(starts(&f, &commands), "{form}");
        assert_eq!(f.l.screen, Screen::Home);
        // After the stream the focus is on the cover again, where the page was.
        f.l.pending_play = None;
        f.l.dialog = Dialog::None;
        f.ctx
            .memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        f.l.refocus();
        rest(&mut f);
        assert_eq!(at(&f), card, "{form}");
        assert_eq!(f.l.page_scrolled, scrolled);
    }
}

/// Back from Play goes to the card only right after it was pressed, not once the focus has been elsewhere.
#[test]
fn plugin_back_forgets_the_card_when_the_focus_leaves_the_stage() {
    let mut f = keys("desktop", [1280., 800.], "showcase", "en", false);
    focus(&mut f, "hero-play");
    go(&mut f, Key::ArrowDown, 1, |_| true);
    go(&mut f, Key::ArrowRight, 2, |_| false);
    let card = at(&f);
    pad_press(&mut f, Key::Enter);
    assert!(f.l.has_press());
    pad_press(&mut f, Key::ArrowLeft);
    assert!(f.l.has_press(), "{} is on the stage too", at(&f));
    focus(&mut f, &card);
    go(&mut f, Key::ArrowLeft, 1, |_| true);
    focus(&mut f, "hero-play");
    assert!(!f.l.has_press());

    // A card that is gone leaves the one that took its place.
    focus(&mut f, &card);
    pad_press(&mut f, Key::Enter);
    let app: u32 = card.rsplit(':').next().unwrap().parse().unwrap();
    f.l.recents.retain(|recent| recent.app_id != app);
    f.l.favourites.clear();
    f.settle();
    assert!(f.l.walk.yours.iter().all(|(key, _)| *key != card));
    pad_press(&mut f, Key::Escape);
    let now = at(&f);
    assert!(f.l.walk.yours.iter().any(|(key, _)| *key == now), "{now}");
}

#[test]
fn plugin_a_game_that_cannot_start_opens_its_page() {
    let mut f = keys("tv", [960., 540.], "showcase", "en", false);
    focus(&mut f, "hero-play");
    go(&mut f, Key::ArrowDown, 8, in_all);
    let library = Arc::make_mut(f.hosts.list[0].native.library.as_mut().unwrap());
    for game in &mut library.games {
        game.installed = Some(false);
    }
    f.settle();
    pad_press(&mut f, Key::Enter);
    assert_eq!(f.l.screen, Screen::Home);
    pad_press(&mut f, Key::Enter);
    assert!(
        matches!(f.l.screen, Screen::Game { .. }),
        "{:?}",
        f.l.screen
    );
}

#[test]
fn plugin_a_finger_puts_a_game_on_the_stage_and_plays_on_covers() {
    let size = [412., 915.];
    let (mut f, card, id) = pointed("phone", size, true, false);
    let before = shown(&f);
    f.click_at(card, egui::PointerButton::Primary);
    assert_eq!(f.l.screen, Screen::Home);
    let tapped = shown(&f);
    assert_ne!(tapped, before, "it is on the stage");
    // It slides to the middle and stays on the stage. Another tap there brings no second Play and starts nothing.
    rest(&mut f);
    let now = f.ctx.read_response(id).expect("it is drawn").rect.center();
    assert!((now.x - size[0] / 2.).abs() < 1., "{now:?}");
    assert_eq!(now.y, card.y, "only the row moves");
    let commands = f.click_at(now, egui::PointerButton::Primary);
    rest(&mut f);
    assert!(!starts(&f, &commands));
    assert_eq!((shown(&f), f.l.screen), (tapped, Screen::Home));
    assert!(f.l.pressed.cover.is_none());

    let (mut f, card, _) = pointed("phone", size, true, true);
    let commands = f.click_at(card, egui::PointerButton::Primary);
    assert!(!starts(&f, &commands));
    assert!(f.l.pressed.cover.is_some());
    let options = super::placing::part(&f, "cover-options").expect("its options");
    f.click_at(options.center(), egui::PointerButton::Primary);
    assert!(matches!(f.l.dialog, Dialog::GameMenu { .. }));
    f.l.dialog = Dialog::None;
    f.settle();
    assert!(f.l.pressed.cover.is_some());
    let commands = f.click_at(card, egui::PointerButton::Primary);
    assert!(starts(&f, &commands), "the second tap starts it");
}

/// A finger moves the row at `y` by most of a phone's width and lifts. The game on the stage after each step.
fn swipe_row(f: &mut Frames, y: f32) -> Vec<String> {
    // egui scrolls under a finger once it has seen one.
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
    let (from, to) = (pos2(350., y), pos2(60., y));
    f.frame(finger(from, true));
    let mut stage = Vec::new();
    for step in 1..=8 {
        let at = from.lerp(to, step as f32 / 8.);
        f.time -= 0.034;
        f.frame(vec![egui::Event::PointerMoved(at)]);
        stage.push(shown(f));
    }
    f.frame(finger(to, false));
    // A tap on a row that still glides only stops it.
    for _ in 0..200 {
        f.time -= 0.034;
        f.frame(Vec::new());
    }
    rest(f);
    stage.push(shown(f));
    stage
}

#[test]
fn plugin_a_swiped_row_leaves_the_stage_alone() {
    let size = [412., 915.];
    let (mut f, card, id) = pointed("phone", size, true, false);
    f.click_at(card, egui::PointerButton::Primary);
    rest(&mut f);
    let tapped = shown(&f);
    let was = f.ctx.read_response(id).expect("it is drawn").rect;
    let stage = swipe_row(&mut f, card.y);
    let moved = f
        .ctx
        .read_response(id)
        .is_none_or(|r| (r.rect.left() - was.left()).abs() > 50.);
    assert!(moved, "the row moved");
    assert!(stage.iter().all(|game| *game == tapped), "{stage:?}");
    f.click_at(pos2(size[0] / 2., card.y), egui::PointerButton::Primary);
    assert_ne!(shown(&f), tapped, "a tap turns it");
}

/// Panorama's row has its choice at the start: a swipe there still turns the stage.
#[test]
fn plugin_a_swiped_row_turns_panoramas_stage() {
    let (mut f, card, _) = pointed_in("panorama", "phone", [412., 915.], true, false);
    let before = shown(&f);
    let stage = swipe_row(&mut f, card.y);
    assert_ne!(stage.last(), Some(&before));
}

#[test]
fn plugin_a_tapped_game_stays_on_the_stage_where_several_fit() {
    let size = [1024., 1366.];
    let (mut f, card, _) = pointed("tablet", size, true, false);
    for x in [card.x, size[0] - 60., 60.] {
        f.click_at(pos2(x, card.y), egui::PointerButton::Primary);
        let tapped = shown(&f);
        rest(&mut f);
        assert_eq!(shown(&f), tapped, "at {x}");
        assert!(f.l.pressed.cover.is_none());
    }
}

#[test]
fn plugin_a_mouse_gets_play_on_every_cover() {
    for all in [false, true] {
        let (mut f, card, _) = pointed("desktop", [1280., 800.], false, all);
        f.frame(vec![egui::Event::PointerMoved(card)]);
        rest(&mut f);
        let commands = f.click_at(card, egui::PointerButton::Primary);
        assert!(!starts(&f, &commands), "all {all}");
        assert!(f.l.pressed.cover.is_some(), "all {all}");
        assert!(super::placing::part(&f, "cover-options").is_none());
        let commands = f.click_at(card, egui::PointerButton::Primary);
        assert!(starts(&f, &commands), "all {all}");
    }
}

/// A press beside the cover, or a mouse that is gone for a while, takes Play away and starts nothing.
#[test]
fn plugin_a_pointer_that_goes_elsewhere_takes_play_off_the_cover() {
    for (form, size, touch) in [
        ("phone", [412., 915.], true),
        ("desktop", [1280., 800.], false),
    ] {
        let (mut f, card, _) = pointed(form, size, touch, true);
        let arm = |f: &mut Frames| {
            f.click_at(card, egui::PointerButton::Primary);
            assert!(f.l.pressed.cover.is_some(), "{form}");
        };
        arm(&mut f);
        // At the edge of the page, where nothing is.
        let commands = f.click_at(pos2(3., card.y), egui::PointerButton::Primary);
        assert!(f.l.pressed.cover.is_none(), "{form}");
        assert!(!starts(&f, &commands), "{form}");
        let commands = f.click_at(card, egui::PointerButton::Primary);
        assert!(!starts(&f, &commands), "{form}: it has to be asked again");
        assert!(f.l.pressed.cover.is_some(), "{form}");
        if touch {
            f.frame(vec![egui::Event::PointerGone]);
            rest(&mut f);
            assert!(f.l.pressed.cover.is_some(), "a finger is gone after a tap");
            continue;
        }
        let out = vec![egui::Event::PointerMoved(pos2(3., card.y))];
        f.time -= 0.03;
        f.frame(out);
        f.frame(vec![egui::Event::PointerMoved(card)]);
        rest(&mut f);
        assert!(f.l.pressed.cover.is_some(), "it came back at once");
        f.frame(vec![egui::Event::PointerMoved(pos2(3., card.y))]);
        f.time += 1.;
        f.settle();
        assert!(f.l.pressed.cover.is_none());
    }
}

/// A screen reader hears what the next press of the card does.
#[test]
fn plugin_a_cover_with_play_on_it_says_so() {
    let (mut f, card, _) = pointed("desktop", [1280., 800.], false, true);
    f.ctx.enable_accesskit();
    f.click_at(card, egui::PointerButton::Primary);
    let title = shown(&f);
    let said = |f: &Frames| -> Vec<String> {
        let nodes = &f.access.as_ref().expect("a tree").nodes;
        nodes
            .iter()
            .filter_map(|(_, node)| node.label().map(str::to_owned))
            .collect()
    };
    let wanted = ["Play", "Resume"].map(|does| format!("{does}, {title}"));
    let heard = said(&f);
    assert!(heard.iter().any(|s| wanted.contains(s)), "{heard:?}");
    f.click_at(pos2(3., card.y), egui::PointerButton::Primary);
    let heard = said(&f);
    assert!(!heard.iter().any(|s| wanted.contains(s)), "{heard:?}");
}

/// On the smallest covers too Options has the room of a finger and stays clear of Play.
#[test]
fn plugin_options_on_a_small_cover_stay_clear_of_play() {
    for (size, zoom) in [
        ([412., 915.], 100),
        ([360., 640.], 130),
        ([320., 568.], 130),
    ] {
        let scale = zoom as f32 / 100.;
        let (mut f, card, _) = pointed("phone", size.map(|points| points / scale), true, true);
        f.click_at(card, egui::PointerButton::Primary);
        let options = super::placing::part(&f, "cover-options").unwrap();
        let play = super::placing::part(&f, "cover-play").unwrap();
        assert!(options.size().min_elem() >= 44., "{size:?}: {options:?}");
        let apart = options.distance_to_pos(play.center()) - play.width() / 2.;
        assert!(apart >= 3.9, "{size:?} {zoom}: {options:?} {play:?}");
        let cover = f.l.pressed.cover.as_ref().unwrap();
        assert!(cover.image().contains_rect(play), "{size:?} {play:?}");
    }
}

/// The shade on a cover does not hide the button for its options from a mouse.
#[test]
fn plugin_a_mouse_sees_the_options_of_a_cover_with_play_on_it() {
    let (mut f, card, _) = pointed("desktop", [1280., 800.], false, true);
    f.click_at(card, egui::PointerButton::Primary);
    let image = f.l.pressed.cover.as_ref().unwrap().image();
    let dots = covers::dots_rect(image);
    let fills = |f: &Frames| {
        let shapes = f.shapes.iter().map(|clipped| &clipped.shape);
        let all: Vec<_> = shapes.flat_map(flat).collect();
        let last = |rect: Rect| {
            all.iter().rposition(|shape| {
                (shape.visual_bounding_rect().center() - rect.center()).length() < 1.
                    && (shape.visual_bounding_rect().width() - rect.width()).abs() < 3.
            })
        };
        (last(image), last(dots))
    };
    let (shade, button) = fills(&f);
    assert!(shade.is_some() && button > shade, "{shade:?} {button:?}");
    f.click_at(dots.center(), egui::PointerButton::Primary);
    assert!(matches!(f.l.dialog, Dialog::GameMenu { .. }));
}

fn flat(shape: &egui::Shape) -> Vec<&egui::Shape> {
    match shape {
        egui::Shape::Vec(list) => list.iter().flat_map(flat).collect(),
        other => vec![other],
    }
}

#[test]
fn plugin_other_looks_open_the_games_page() {
    for look in ["", "almanac", "high-score", "ledger", "panorama"] {
        let mut f = keys("tv", [960., 540.], look, "en", false);
        first_game(&mut f);
        pad_press(&mut f, Key::Enter);
        assert!(matches!(f.l.screen, Screen::Game { .. }), "{look}");
    }
}
