//! Showcase's Home in a flat window, where the stage is one slim line, and on a phone held sideways, where name and Play stand in
//! the middle as on a TV. Both have the first row whole under it.
use super::placing::{page, part};
use super::walking::{at, focus};
use super::*;
use crate::input_source::InputSource;
use crate::ui::safe_area::{MobileContext, SafeAreaInsets, set_mobile_context};
use nightjar_policy::viewport_scale::FormFactor;

/// iPhones held sideways, each with what its notch and its home bar take at the sides and the foot.
const PHONES: [([f32; 2], f32, f32); 4] = [
    ([667., 375.], 0., 0.),
    ([844., 390.], 47., 21.),
    ([932., 430.], 59., 21.),
    ([956., 440.], 62., 21.),
];
const BUTTONS: [&str; 3] = ["hero-star", "hero-options", "hero-play"];

fn sideways((size, side, bottom): ([f32; 2], f32, f32)) -> Frames {
    let mut f = page("phone", size, "showcase", "en", false);
    let safe = SafeAreaInsets {
        left: side,
        right: side,
        bottom,
        ..Default::default()
    };
    let mobile = MobileContext {
        form: FormFactor::Phone,
        touch_device: true,
        finger: true,
        safe,
        ..Default::default()
    };
    set_mobile_context(&f.ctx, mobile);
    rest(&mut f);
    f
}

fn rest(f: &mut Frames) {
    (0..14).for_each(|_| drop(f.settle()));
}

fn rename(f: &mut Frames, title: &str) {
    let library = Arc::make_mut(f.hosts.list[0].native.library.as_mut().unwrap());
    for game in &mut library.games {
        game.title = title.into();
    }
    rest(f);
}

/// The first card of Your games, from a focus that goes there and back.
fn card(f: &mut Frames) -> Rect {
    let key = format!("continue:{}:{}", f.hosts.list[0].id, demo::FIRST_APP + 3);
    focus(f, &key);
    let id = f.ctx.memory(|m| m.focused()).unwrap();
    let card = f.ctx.read_response(id).unwrap().rect;
    assert_eq!(f.l.page_scrolled, 0.);
    focus(f, "hero-star");
    card
}

/// The name on the stage and the line over it.
fn words(f: &Frames) -> Vec<Rect> {
    let stage = home::placed(&f.ctx).unwrap().stage;
    let top = frame::bar_end(&f.ctx);
    f.placed
        .iter()
        .filter(|(text, at, _)| {
            !text.is_empty() && at.top() >= top && at.bottom() <= stage.bottom()
        })
        .map(|(_, at, _)| *at)
        .collect()
}

/// Everything of the strip between the bar and the row, inside the margins and clear of each other.
fn whole(f: &mut Frames, buttons: &[&str], what: &str) {
    let (left, right) = frame::margins(&f.ctx);
    let (left, right) = (left, f.size.x - right);
    let stage = home::placed(&f.ctx).unwrap().stage;
    // The profile's button has its name in it.
    let in_button = |at: &Rect| {
        let mut buttons = buttons.iter().filter_map(|id| part(f, id));
        buttons.any(|button| button.contains_rect(*at))
    };
    let words: Vec<Rect> = words(f).into_iter().filter(|at| !in_button(at)).collect();
    assert_eq!(words.len(), 2, "{what}: {words:?}");
    let mut end = left;
    for at in &words {
        assert!(at.left() >= left - 0.5, "{what}: {at:?} before {left}");
        end = end.max(at.right());
    }
    for id in buttons {
        let at = part(f, id).unwrap_or_else(|| panic!("{what}: no {id}"));
        assert!(at.left() > end, "{what}: {id} {at:?} over {end}");
        assert!(at.top() >= frame::bar_end(&f.ctx) - 0.5, "{what}: {id}");
        assert!(at.bottom() <= stage.bottom(), "{what}: {id} {at:?}");
        end = at.right();
    }
    assert!((end - right).abs() < 1., "{what}: {end} of {right}");
    let card = card(f);
    let foot = f.size.y - frame::planned_foot(&f.ctx);
    assert!(card.top() > stage.bottom(), "{what}: {card:?}");
    assert!(card.bottom() <= foot, "{what}: {card:?} over {foot}");
}

/// Name, Play and the buttons beside it in the middle, clear of the bar's two ends, with the first row whole under them.
fn middle(f: &mut Frames, what: &str) {
    let placed = home::placed(&f.ctx).unwrap();
    assert!(!placed.is_strip(), "{what}");
    let middle = f.size.x / 2.;
    let play = part(f, "hero-play").unwrap();
    assert!((play.center().x - middle).abs() < 1., "{what}: {play:?}");
    let name = placed.title;
    assert!((name.center().x - middle).abs() < 1., "{what}: {name:?}");
    assert!(name.bottom() <= play.top(), "{what}: {name:?} {play:?}");
    assert!(
        name.top() >= frame::bar_band(&f.ctx).max,
        "{what}: {name:?} in the bar"
    );
    let [star, options] = ["hero-star", "hero-options"].map(|id| part(f, id).unwrap());
    assert!(star.right() < play.left() && play.right() < options.left());
    assert_eq!(star.center().y, play.center().y, "{what}");
    let card = card(f);
    assert!(card.top() > play.bottom(), "{what}: {card:?} {play:?}");
    let foot = f.size.y - crate::ui::safe_area::safe_area(&f.ctx).bottom;
    assert!(card.bottom() <= foot - 4., "{what}: {card:?} over {foot}");
}

#[test]
fn plugin_a_phone_held_sideways_is_as_a_tv_with_its_first_row_whole() {
    for phone in PHONES {
        let mut f = sideways(phone);
        middle(&mut f, &format!("{phone:?}"));
        // The bar has icons alone, and the heading is no button.
        for word in ["Nightjar", "Games", "PCs", "Settings"] {
            assert!(!f.drawn.iter().any(|text| text == word), "{word}");
        }
        assert!(part(&f, "heading:recent").is_none(), "{phone:?}");
        rename(
            &mut f,
            "The Lantern Keepers of the Long Northern Winter and the Lighthouse by the Old Harbour Wall",
        );
        middle(&mut f, &format!("{phone:?} with a long name"));
    }
}

#[test]
fn plugin_keys_walk_a_phone_held_sideways() {
    for phone in PHONES {
        let mut f = sideways(phone);
        f.l.input_source = InputSource::Keyboard;
        rest(&mut f);
        focus(&mut f, "hero-play");
        for (key, to) in [
            (Key::ArrowLeft, "hero-star"),
            (Key::ArrowRight, "hero-play"),
            (Key::ArrowRight, "hero-options"),
        ] {
            pad_press(&mut f, key);
            assert_eq!(at(&f), to, "{phone:?}");
        }
        for from in BUTTONS {
            focus(&mut f, from);
            pad_press(&mut f, Key::ArrowDown);
            rest(&mut f);
            assert!(at(&f).starts_with("continue:"), "{phone:?}: {}", at(&f));
            assert_eq!(f.l.page_scrolled, 0., "{phone:?}");
            pad_press(&mut f, Key::ArrowUp);
            assert_eq!(at(&f), "hero-play", "{phone:?}");
            focus(&mut f, from);
            pad_press(&mut f, Key::ArrowUp);
            assert!(at(&f).starts_with("top-"), "{phone:?}: {}", at(&f));
        }
    }
}

const FLAT: [[f32; 2]; 3] = [[853., 480.], [1000., 420.], [700., 400.]];

fn flat(size: [f32; 2]) -> Frames {
    let mut f = page("desktop", size, "showcase", "en", false);
    rest(&mut f);
    f
}

#[test]
fn plugin_a_long_name_ends_before_the_buttons_of_the_slim_line() {
    for phone in FLAT {
        let mut f = flat(phone);
        rename(
            &mut f,
            "The Lantern Keepers of the Long Northern Winter and the Lighthouse by the Old Harbour Wall",
        );
        whole(&mut f, &BUTTONS, &format!("{phone:?}"));
        // Try again stands before the others, which keep their places.
        let before = BUTTONS.map(|id| part(&f, id).unwrap());
        f.hosts.list[0].apps = crate::hosts::Apps::Failed("No answer".into());
        rest(&mut f);
        let all = ["hero-retry", "hero-star", "hero-options", "hero-play"];
        whole(&mut f, &all, &format!("{phone:?} without its games"));
        assert_eq!(BUTTONS.map(|id| part(&f, id).unwrap()), before);
        assert!(
            f.drawn.iter().any(|text| text.contains("could not")),
            "{:?}",
            f.drawn
        );
    }
}

#[test]
fn plugin_keys_walk_the_slim_line() {
    for phone in FLAT {
        let mut f = flat(phone);
        f.l.input_source = InputSource::Keyboard;
        rest(&mut f);
        focus(&mut f, "hero-play");
        for (key, to) in [
            (Key::ArrowLeft, "hero-options"),
            (Key::ArrowLeft, "hero-star"),
            (Key::ArrowLeft, "hero-cover"),
            (Key::ArrowLeft, "hero-cover"),
            (Key::ArrowRight, "hero-star"),
            (Key::ArrowRight, "hero-options"),
            (Key::ArrowRight, "hero-play"),
            (Key::ArrowRight, "hero-play"),
        ] {
            pad_press(&mut f, key);
            assert_eq!(at(&f), to, "{phone:?}");
        }
        for from in BUTTONS {
            focus(&mut f, from);
            pad_press(&mut f, Key::ArrowDown);
            rest(&mut f);
            assert!(at(&f).starts_with("continue:"), "{phone:?}: {}", at(&f));
            assert_eq!(f.l.page_scrolled, 0., "{phone:?}");
            pad_press(&mut f, Key::ArrowUp);
            // The row's heading is on the way.
            assert_eq!(at(&f), "heading:recent", "{phone:?}");
            pad_press(&mut f, Key::ArrowUp);
            assert_eq!(at(&f), "hero-play", "{phone:?}");
            focus(&mut f, from);
            pad_press(&mut f, Key::ArrowUp);
            assert!(at(&f).starts_with("top-"), "{phone:?}: {}", at(&f));
        }
        focus(&mut f, "hero-cover");
        pad_press(&mut f, Key::ArrowDown);
        assert!(!at(&f).starts_with("hero-"), "{phone:?}: {}", at(&f));
    }
}

/// A flat window is as low as a phone. From 500 points on the big Play and a whole row fit.
#[test]
fn plugin_only_a_flat_window_has_the_slim_line() {
    for (form, size, strip) in [
        ("desktop", [1000., 420.], true),
        ("desktop", [853., 480.], true),
        ("desktop", [1000., 500.], false),
        ("desktop", [853., 533.], false),
        ("desktop", [1280., 800.], false),
        ("tablet", [1024., 768.], false),
        ("phone", [402., 874.], false),
        ("tv", [960., 540.], false),
    ] {
        let mut f = page(form, size, "showcase", "en", false);
        let placed = home::placed(&f.ctx).unwrap();
        assert_eq!(placed.is_strip(), strip, "{form} {size:?}");
        if strip {
            whole(&mut f, &BUTTONS, &format!("{size:?}"));
        }
    }
}

#[test]
fn plugin_the_slim_line_has_the_whole_profile_button() {
    use crate::config::Profile;
    const LINE: [&str; 4] = ["hero-star", "hero-profile", "hero-options", "hero-play"];
    for size in FLAT {
        let mut f = flat(size);
        f.l.input_source = InputSource::Keyboard;
        f.l.profiles.entries = vec![
            Profile::new(1, "Living room, 120 fps", Default::default()),
            Profile::new(2, "Desk", Default::default()),
        ];
        rest(&mut f);
        assert!(home::placed(&f.ctx).unwrap().is_strip(), "{size:?}");
        whole(&mut f, &LINE, &format!("{size:?}"));
        assert!(
            part(&f, "hero-profile").unwrap().width() >= 168.,
            "{size:?}"
        );
        focus(&mut f, LINE[0]);
        for to in &LINE[1..] {
            pad_press(&mut f, Key::ArrowRight);
            assert_eq!(at(&f), *to, "{size:?}");
        }
        for from in LINE {
            focus(&mut f, from);
            pad_press(&mut f, Key::ArrowDown);
            assert!(at(&f).starts_with("continue:"), "{size:?}: {}", at(&f));
        }
    }
}

/// A phone held sideways, its texts at 130%.
fn larger((size, side, bottom): ([f32; 2], f32, f32)) -> ([f32; 2], f32, f32) {
    (size.map(|points| points / 1.3), side / 1.3, bottom / 1.3)
}

/// What stands over the name is under the bar with its PC picker, in every language, and an error is not cut.
#[test]
fn plugin_the_line_over_the_name_keeps_clear_of_the_bar() {
    use crate::config::Language;
    let long = "The PC took too long to answer and then closed the connection, so its list of games is not known";
    for phone in PHONES.into_iter().chain(PHONES.map(larger)) {
        for language in [Language::English, Language::German, Language::Russian] {
            let mut f = sideways(phone);
            f.l.settings.language = language;
            f.hosts.list[0].record.name = "DESKTOP-4F7K2QX in the living room".into();
            for error in [None, Some("No answer"), Some(long)] {
                if let Some(error) = error {
                    f.hosts.list[0].apps = crate::hosts::Apps::Failed(error.into());
                }
                rest(&mut f);
                let what = format!("{phone:?} {language:?} {error:?}");
                let bar = ["top-pc", "top-search-button"].map(|id| part(&f, id));
                let bar = bar.into_iter().flatten().reduce(Rect::union).unwrap();
                let play = part(&f, "hero-play").unwrap();
                let name = home::placed(&f.ctx).unwrap().title;
                let over = f.placed.iter().filter(|(text, at, _)| {
                    !text.is_empty() && at.center().y > bar.bottom() && at.center().y < play.top()
                });
                let over: Vec<_> = over.collect();
                assert!(over.len() >= 2, "{what}: {over:?}");
                for (text, at, _) in over {
                    assert!(at.top() >= bar.bottom(), "{what}: {text:?} {at:?} {bar:?}");
                    assert!(at.bottom() <= play.top(), "{what}: {text:?} {at:?}");
                }
                assert!(name.bottom() <= play.top(), "{what}");
                if home::placed(&f.ctx)
                    .unwrap()
                    .round
                    .is_some_and(|round| round.bare)
                {
                    let cut = f.shapes.iter().any(|clipped| match &clipped.shape {
                        egui::Shape::Text(text) => {
                            text.galley.elided && text.galley.text().contains("No answer")
                                || text.galley.elided
                                    && text.galley.text().contains("took too long")
                        }
                        _ => false,
                    });
                    assert!(!cut, "{what}");
                }
            }
        }
    }
}

/// From every button of the stage Up comes to the bar.
#[test]
fn plugin_up_from_the_stage_reaches_the_bar_of_a_phone_held_sideways() {
    use crate::config::Profile;
    for phone in PHONES.into_iter().chain(PHONES.map(larger)) {
        let mut f = sideways(phone);
        f.l.input_source = InputSource::Keyboard;
        f.l.profiles.entries = vec![
            Profile::new(1, "Living room, 120 fps", Default::default()),
            Profile::new(2, "Desk", Default::default()),
        ];
        for failed in [false, true] {
            if failed {
                f.hosts.list[0].apps = crate::hosts::Apps::Failed("No answer".into());
            }
            rest(&mut f);
            for from in [
                "hero-play",
                "hero-profile",
                "hero-retry",
                "hero-options",
                "hero-star",
            ] {
                // Without its games Play is off.
                if part(&f, from).is_none() || failed && from == "hero-play" {
                    continue;
                }
                focus(&mut f, from);
                let by = super::walking::go(&mut f, Key::ArrowUp, 4, |key| key.starts_with("top-"));
                assert!(at(&f).starts_with("top-"), "{phone:?} {from}: {by:?}");
            }
        }
    }
}

#[test]
fn plugin_a_long_error_fits_the_slim_line_of_a_flat_window() {
    let error = "The PC took too long to answer and then closed the connection";
    for size in FLAT {
        let mut f = flat(size);
        f.hosts.list[0].apps = crate::hosts::Apps::Failed(error.into());
        rest(&mut f);
        let all = ["hero-retry", "hero-star", "hero-options", "hero-play"];
        whole(&mut f, &all, &format!("{size:?}"));
    }
}
