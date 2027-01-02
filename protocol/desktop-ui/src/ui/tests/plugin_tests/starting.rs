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

/// Cancel has the focus from the start. A second press of Play, or one that is held, is none of it.
#[test]
fn plugin_ok_ends_a_start_only_after_a_moment() {
    let held = |key| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    };
    for key in [Key::Enter, Key::Space] {
        let mut f = keys("tv", [960., 540.], "showcase", "en", false);
        let launch = start(&f);
        f.connecting = Some(launch);
        f.frame(vec![]);
        let cancel = Id::unique("launch-cancel");
        assert!(f.ctx.memory(|m| m.has_focus(cancel)));
        for _ in 0..2 {
            assert!(f.press(key).is_empty(), "{key:?} is a second press of Play");
        }
        // egui calls it a repeat from the second time on.
        f.frame(vec![held(key)]);
        rest(&mut f);
        assert!(f.frame(vec![held(key)]).is_empty(), "{key:?} is still held");
        f.frame(vec![tap_key(key)[1].clone()]);
        let pressed = f.press(key);
        assert!(matches!(pressed.as_slice(), [Command::CancelConnect]));
    }
}

/// A screen reader that goes to the words stays there.
#[test]
fn plugin_a_start_does_not_take_the_focus_back() {
    let mut f = keys("desktop", [1280., 800.], "showcase", "en", false);
    let launch = start(&f);
    f.connecting = Some(launch);
    f.settle();
    let words = Id::unique("launch-words");
    f.ctx.memory_mut(|m| m.request_focus(words));
    f.frame(vec![]);
    let cancel = Id::unique("launch-cancel");
    assert!(!f.ctx.memory(|m| m.has_focus(cancel)));
}

#[test]
fn plugin_back_or_a_press_on_it_ends_a_start() {
    let mut f = keys("tv", [960., 540.], "showcase", "en", false);
    let launch = start(&f);
    f.connecting = Some(launch);
    f.settle();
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

/// Another look lets the wide art go, and the stage does not hold on to it for a fade.
#[test]
fn plugin_another_look_gives_up_the_wide_art() {
    use crate::hosts_model::wide_goes;
    let mut f = keys("desktop", [1280., 800.], "showcase", "en", false);
    let image = egui::ColorImage::filled([64, 20], Color32::RED);
    let art = f
        .ctx
        .load_texture("wide", image, egui::TextureOptions::LINEAR);
    let id = art.id();
    let app = f.l.before_start.as_ref().unwrap().app as i32;
    for host in &mut f.hosts.list {
        Arc::make_mut(&mut host.hero_art).insert(app, Art::Ready(art.clone()));
    }
    drop(art);
    rest(&mut f);
    assert!(!wide_goes(&f.ctx));
    f.l.plugins.change(nightjar_policy::plugin::Event::Own);
    f.frame(vec![]);
    for host in &mut f.hosts.list {
        Arc::make_mut(&mut host.hero_art).clear();
    }
    f.settle();
    assert!(wide_goes(&f.ctx));
    assert!(f.ctx.tex_manager().read().meta(id).is_none());
}

/// Nothing of `placed` lies over another part of it, and all of it is in the window.
fn clear(f: &Frames, what: &str) {
    let window = Rect::from_min_size(Pos2::ZERO, f.size).expand(0.5);
    for (n, (text, at, _)) in f.placed.iter().enumerate() {
        assert!(window.contains_rect(*at), "{what}: {text:?} {at:?}");
        for (other, place, _) in &f.placed[..n] {
            let both = at.shrink(1.).intersect(place.shrink(1.));
            let apart = !both.is_positive();
            assert!(apart, "{what}: {text:?} {at:?} {other:?} {place:?}");
        }
    }
}

/// The texts that end in an ellipsis.
fn cut(f: &Frames) -> Vec<String> {
    fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Vec(list) => list.iter().for_each(|shape| walk(shape, out)),
            egui::Shape::Text(text) if text.galley.elided => {
                out.push(text.galley.text().to_owned())
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    f.shapes.iter().for_each(|s| walk(&s.shape, &mut out));
    out
}

/// `size` as it is in points with texts at 130%.
fn larger(size: [f32; 2]) -> [f32; 2] {
    size.map(|points| points / 1.3)
}

#[test]
fn plugin_long_words_of_a_start_wrap_on_a_narrow_phone() {
    for size in [[412., 915.], [360., 780.], [320., 568.]] {
        let mut f = keys("phone", larger(size), "showcase", "de", false);
        f.l.input_source = crate::input_source::InputSource::None;
        let mut launch = start(&f);
        launch.stage = "Reconnecting \u{b7} attempt 2 of 5".into();
        f.l.reconnecting = true;
        f.connecting = Some(launch);
        rest(&mut f);
        let words = "Verbindungsversuche stoppen";
        let label = said(&f, words).unwrap_or_else(|| panic!("{:?}", f.drawn));
        let key = place(&f, "launch-cancel");
        assert!(key.contains_rect(label), "{size:?}: {key:?} {label:?}");
        let most = f.size.x - 2. * space::L;
        assert!(key.width() <= most + 0.5, "{size:?}: {key:?} in {most}");
        clear(&f, &format!("{size:?}"));
        assert!(!cut(&f).iter().any(|text| text == words));
    }
}

/// The curtain over the stream in place of the launcher, as `f` left it.
fn curtain(f: &mut Frames, view: &nightjar_policy::launch_curtain::View) {
    let kept = f.l.kept_start().expect("a stage that stays");
    let before = f.l.before_start.clone().unwrap();
    for _ in 0..4 {
        f.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, f.size)),
            time: Some(f.time),
            ..Default::default()
        };
        let mut output = f.ctx.run_ui(input, |ui| {
            launch_curtain::show(
                ui,
                &launch_curtain::Scene {
                    game: "The Lantern Keepers",
                    pc: "Living Room PC",
                    host_id: before.host,
                    app_id: before.app as i32,
                    art: None,
                    kept: Some(&kept),
                    wide: None,
                    view,
                    go_hint: &[],
                    cancel_hint: &[],
                },
            );
        });
        output.textures_delta.clear();
        f.placed.clear();
        for clipped in &output.shapes {
            collect_placed(&clipped.shape, clipped.clip_rect, &mut f.placed);
        }
        f.shapes = output.shapes;
    }
}

#[test]
fn plugin_a_sign_in_stands_whole_on_a_phone_held_sideways() {
    use crate::strings::{Lang, with_lang};
    use nightjar_policy::launch_curtain as policy;
    for (form, size) in [
        ("phone", [667., 375.]),
        ("phone", [844., 390.]),
        ("phone", larger([667., 375.])),
        ("phone", larger([844., 390.])),
        ("desktop", [853., 480.]),
        ("desktop", [700., 400.]),
    ] {
        for (lang, language) in [(Lang::En, "en"), (Lang::De, "de")] {
            let mut f = keys(form, size, "showcase", language, false);
            rest(&mut f);
            let view = policy::View {
                stage: None,
                attention: Some(policy::Attention {
                    progress: None,
                    words: policy::SIGN_IN,
                    launcher: Some("Rockstar Games Launcher"),
                    title: "Steam Guard - Computer Authorization Required".into(),
                }),
                dismissible: true,
            };
            let hint = with_lang(lang, || {
                curtain(&mut f, &view);
                launch_scene::curtain_words(policy::HINT)
            });
            let heading = with_lang(lang, || {
                launch_curtain::attention_line(view.attention.as_ref().unwrap())
            });
            let what = format!("{form} {size:?} {language}");
            for words in [hint, &heading] {
                assert!(
                    said(&f, words).is_some(),
                    "{what}: {words} in {:?}",
                    f.placed
                );
                assert!(!cut(&f).iter().any(|text| text == words), "{what}: {words}");
            }
            clear(&f, &what);
        }
    }
}

#[test]
fn plugin_a_long_reason_keeps_clear_of_the_way_back() {
    let reason = "Der PC hat die Verbindung angenommen, aber kein Bild geschickt.\n\
        Die Firewall auf dem PC l\u{e4}sst das Video vielleicht nicht durch.\n\
        Pr\u{fc}fe die Firewall und starte den PC neu, wenn das nicht hilft.\n\
        Im Netzwerk blockiert vielleicht auch der Router die Verbindung.";
    for (form, size) in WINDOWS {
        for page in [false, true] {
            for size in [size, larger(size)] {
                let mut f = keys(form, size, "showcase", "de", page);
                rest(&mut f);
                let launch = start(&f);
                let body = reason.into();
                f.l.connection_failed(launch, body, None, Failure::Start);
                rest(&mut f);
                let what = format!("{form} {size:?} page {page}");
                let back = place(&f, "launch-back").shrink2(vec2(0., 10.));
                for (text, at, _) in &f.placed {
                    assert!(
                        back.contains(at.center()) || !at.shrink(1.).intersects(back),
                        "{what}: {text:?} {at:?} {back:?}"
                    );
                }
            }
        }
    }
}

/// Without motion the ring is as long as the start has come, and there is a little of it from the first step on.
#[test]
fn plugin_a_still_ring_shows_that_a_start_has_begun() {
    let mut f = keys("desktop", [1280., 800.], "showcase", "en", false);
    f.l.settings.reduce_motion = crate::config::ReduceMotion::Reduce;
    rest(&mut f);
    let mut launch = start(&f);
    launch.stage = "Connecting".into();
    f.connecting = Some(launch);
    rest(&mut f);
    let play = place(&f, "launch-play");
    fn arcs(shape: &egui::Shape, around: Pos2, out: &mut Vec<f32>) {
        match shape {
            egui::Shape::Vec(list) => list.iter().for_each(|shape| arcs(shape, around, out)),
            egui::Shape::Path(path) if !path.closed && path.points.len() > 20 => {
                let radius = (path.points[0] - around).length();
                if path
                    .points
                    .iter()
                    .all(|at| ((*at - around).length() - radius).abs() < 0.1)
                {
                    let ends = path.points.windows(2).map(|two| (two[1] - two[0]).length());
                    out.push(ends.sum::<f32>() / radius);
                }
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    for clipped in &f.shapes {
        arcs(&clipped.shape, play.center(), &mut found);
    }
    assert!(found.iter().any(|arc| *arc > 0.3), "{found:?}");
}
