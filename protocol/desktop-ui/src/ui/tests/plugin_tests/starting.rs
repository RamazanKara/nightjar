//! A start on Showcase: the stage it was pressed on stays, and only Back ends it.

use super::walking::*;
use super::*;
use crate::ui::launch_scene::Failure;

const WINDOWS: [(&str, [f32; 2]); 7] = [
    ("tv", [960., 540.]),
    ("desktop", [1280., 800.]),
    ("desktop", [1920., 1080.]),
    ("handheld", [1280., 800.]),
    ("phone", [412., 915.]),
    ("phone", [874., 402.]),
    ("phone", [320., 568.]),
];

/// The game on the stage, as the app starts it.
fn start(f: &Frames) -> ConnectingView {
    let before =
        f.l.before_start
            .as_ref()
            .expect("a stage with a round Play");
    let host = f.hosts.get(before.host).unwrap();
    let games = &host.library().unwrap().games;
    let game = games.iter().find(|g| g.app_id == before.app).unwrap();
    ConnectingView {
        host_id: before.host,
        app_id: before.app as i32,
        host: host.record.name.clone(),
        app: game.title.clone(),
        stage: "Starting the app on the PC".into(),
        notice: None,
        hint: None,
    }
}

fn place(f: &Frames, id: &str) -> Rect {
    let found = f.ctx.read_response(Id::unique(id));
    found.unwrap_or_else(|| panic!("{id}")).rect
}

fn said(f: &Frames, words: &str) -> Option<Rect> {
    let found = f.placed.iter().find(|(text, ..)| text == words);
    found.map(|(_, at, _)| *at)
}

#[test]
fn plugin_a_start_leaves_the_name_and_play_where_they_are() {
    for (form, size) in WINDOWS {
        for page in [false, true] {
            let mut f = keys(form, size, "showcase", "en", page);
            rest(&mut f);
            let launch = start(&f);
            let (play, name) = (
                if page { "game-play" } else { "hero-play" },
                launch.app.clone(),
            );
            let before = (place(&f, play).center(), said(&f, &name));
            f.connecting = Some(launch);
            rest(&mut f);
            let after = (place(&f, "launch-play").center(), said(&f, &name));
            assert_eq!(before, after, "{form} {size:?} page {page}");
            assert!(said(&f, "Starting game").is_some());
        }
    }
}

#[test]
fn plugin_nothing_of_a_start_lies_over_another_part() {
    for (form, size) in WINDOWS {
        for page in [false, true] {
            for language in ["en", "de"] {
                let mut f = keys(form, size, "showcase", language, page);
                rest(&mut f);
                let mut launch = start(&f);
                launch.notice =
                    Some("The PC is busy with an update. This can take a moment.".into());
                launch.hint = Some("Press Start+Back for the menu or to leave".into());
                f.connecting = Some(launch);
                rest(&mut f);
                let what = format!("{form} {size:?} page {page} {language}");
                let cancel = place(&f, "launch-cancel");
                let play = place(&f, "launch-play");
                let window = Rect::from_min_size(Pos2::ZERO, size.into());
                assert!(window.contains_rect(cancel), "{what}: {cancel:?}");
                assert!(!cancel.intersects(play), "{what}: {cancel:?} {play:?}");
                for (n, (text, at, _)) in f.placed.iter().enumerate() {
                    let own = cancel.contains(at.center());
                    assert!(
                        own || !cancel.intersects(*at),
                        "{what}: {text:?} {at:?} {cancel:?}"
                    );
                    for (other, place, _) in &f.placed[..n] {
                        let both = at.shrink(1.).intersect(place.shrink(1.));
                        assert!(
                            !both.is_positive(),
                            "{what}: {text:?} {at:?} {other:?} {place:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn plugin_only_back_or_a_press_on_it_ends_a_start() {
    let mut f = keys("tv", [960., 540.], "showcase", "en", false);
    let launch = start(&f);
    f.connecting = Some(launch);
    f.settle();
    for key in [Key::Enter, Key::Space] {
        assert!(f.press(key).is_empty(), "{key:?} is a second press of Play");
    }
    assert!(matches!(
        f.press(Key::Escape).as_slice(),
        [Command::CancelConnect]
    ));
    let cancel = place(&f, "launch-cancel").center();
    let pressed = f.click_at(cancel, egui::PointerButton::Primary);
    assert!(matches!(pressed.as_slice(), [Command::CancelConnect]));
}

#[test]
fn plugin_a_lost_connection_has_the_same_look() {
    let mut f = keys("tv", [960., 540.], "showcase", "en", false);
    rest(&mut f);
    let play = place(&f, "hero-play");
    let mut launch = start(&f);
    launch.stage = "Reconnecting \u{b7} attempt 2 of 5".into();
    f.l.reconnecting = true;
    f.connecting = Some(launch);
    rest(&mut f);
    assert_eq!(place(&f, "launch-play").center(), play.center());
    for words in [
        "Connection interrupted",
        "Reconnecting \u{b7} attempt 2 of 5",
        "Stop reconnecting",
    ] {
        assert!(said(&f, words).is_some(), "{words}: {:?}", f.drawn);
    }
}

/// Without a round Play on Home a start keeps Nightjar's own scene.
#[test]
fn plugin_a_start_from_another_look_is_as_before() {
    for look in ["", "showcase"] {
        let mut f = keys("tv", [960., 540.], look, "en", false);
        assert_eq!(f.l.before_start.is_some(), look == "showcase");
        let (_, launch) = launching();
        f.connecting = Some(launch);
        rest(&mut f);
        let ring = f.ctx.read_response(Id::unique("launch-play"));
        assert_eq!(ring.is_some(), look == "showcase", "{look}");
    }
}

/// What failed has the way on in Play's place. It has the focus, and nothing lies over another part.
#[test]
fn plugin_a_start_that_failed_keeps_the_stage() {
    for (form, size) in WINDOWS {
        for language in ["en", "de"] {
            let mut f = keys(form, size, "showcase", language, false);
            rest(&mut f);
            let play = place(&f, "hero-play");
            let launch = start(&f);
            f.l.connection_failed(
                launch,
                "The PC did not answer in time.".into(),
                Some("1920 \u{d7} 1080 at 60 fps, 30 Mbps".into()),
                Failure::Start,
            );
            rest(&mut f);
            let what = format!("{form} {size:?} {language}");
            let retry = place(&f, "launch-retry");
            // One slim line has no room for the reason: that is a page of its own.
            let strip = size[0] > size[1] && size[1] < 500.;
            if !strip {
                assert_eq!(retry.center().x, play.center().x, "{what}");
            }
            let retry_id = Id::unique("launch-retry");
            assert!(f.ctx.memory(|m| m.has_focus(retry_id)), "{what}");
            let details = place(&f, "launch-details");
            let back = place(&f, "launch-back");
            assert!(
                !details.intersects(retry) && !back.intersects(retry),
                "{what}"
            );
            for (n, (text, at, _)) in f.placed.iter().enumerate() {
                for (other, place, _) in &f.placed[..n] {
                    let both = at.shrink(1.).intersect(place.shrink(1.));
                    assert!(
                        !both.is_positive(),
                        "{what}: {text:?} {at:?} {other:?} {place:?}"
                    );
                }
            }
            if size[0] >= 960. {
                assert_eq!(retry.center(), play.center(), "{what}");
                assert!(details.bottom() < size[1], "{what}: {details:?}");
            }
            let pressed = f.press(Key::Enter);
            assert!(
                matches!(pressed.first(), Some(Command::RetryLaunch)),
                "{what}"
            );
        }
    }
}
