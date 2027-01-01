//! A TV's hidden bar: it comes only when the focus goes up to it, and its mark is there all the time.
use super::walking::{at, focus, go, keys};
use super::*;

const TV: [f32; 2] = [960., 540.];

/// Whether the last frame had the bar.
fn bar(f: &Frames) -> bool {
    says(f, "Games")
}

fn says(f: &Frames, word: &str) -> bool {
    f.drawn.iter().any(|text| text == word)
}

/// The top of Nightjar's mark in the last frame.
fn mark(f: &mut Frames) -> Option<f32> {
    let logo = f.l.logo(&f.ctx);
    f.shapes.iter().find_map(|shape| match &shape.shape {
        egui::Shape::Rect(rect) if rect.fill_texture_id() == logo => Some(rect.rect.top()),
        egui::Shape::Mesh(mesh) if mesh.texture_id == logo => Some(mesh.calc_bounds().top()),
        _ => None,
    })
}

/// A press of the remote, looking at every frame of it.
fn press_unseen(f: &mut Frames, key: Key) {
    let events = f.l.controller_key(&f.ctx, key);
    f.frame(events);
    for n in 0..8 {
        assert!(!bar(f), "{key:?}, frame {n}, at {}", at(f));
        f.frame(Vec::new());
    }
}

#[test]
fn plugin_a_hidden_bar_stays_hidden_between_the_games() {
    let mut f = keys("tv", TV, "showcase", "en", false);
    focus(&mut f, "hero-play");
    for key in [Key::ArrowDown; 5] {
        press_unseen(&mut f, key);
    }
    press_unseen(&mut f, Key::ArrowRight);
    let mut ups = 0;
    while at(&f) != "hero-play" {
        press_unseen(&mut f, Key::ArrowUp);
        ups += 1;
        assert!(ups < 12, "Up comes back to Play, not to {}", at(&f));
    }
    go(&mut f, Key::ArrowUp, 1, |_| true);
    assert!(at(&f).starts_with("top-"), "{}", at(&f));
    assert!(bar(&f));
    // Along the bar and back, never to a button of the page under it.
    for (key, last) in [(Key::ArrowRight, "top-pc"), (Key::ArrowLeft, "top-Games")] {
        for stop in go(&mut f, key, 6, |at| at == last) {
            assert!(stop.starts_with("top-"), "{key:?}: {stop}");
        }
        assert_eq!(at(&f), last);
    }
    pad_press(&mut f, Key::ArrowDown);
    assert_eq!(at(&f), "hero-play");
    assert!(!bar(&f));
}

#[test]
fn plugin_a_hidden_bar_leaves_its_mark() {
    for game in [false, true] {
        let mut f = keys("tv", TV, "showcase", "en", game);
        focus(&mut f, if game { "play" } else { "hero-play" });
        assert!(!bar(&f));
        let waiting = mark(&mut f).expect("the mark without the bar");
        go(&mut f, Key::ArrowUp, 3, |key| key.starts_with("top-"));
        assert!(bar(&f), "game {game}: {}", at(&f));
        assert_eq!(mark(&mut f), Some(waiting), "it does not move");
        assert!(!says(&f, "Nightjar"));
    }
}

#[test]
fn plugin_the_mark_goes_up_with_the_page() {
    let mut f = keys("tv", TV, "showcase", "en", false);
    focus(&mut f, "hero-play");
    let start = mark(&mut f).unwrap();
    go(&mut f, Key::ArrowDown, 6, |_| false);
    f.settle();
    assert!(f.l.page_scrolled > 100., "{}", f.l.page_scrolled);
    assert!(mark(&mut f).is_none_or(|top| top < start - 100.));
}

#[test]
fn plugin_a_hidden_bar_names_only_the_button_with_the_focus() {
    let mut f = keys("tv", TV, "showcase", "en", false);
    let pc = f.hosts.list[0].display_name().to_owned();
    focus(&mut f, "hero-play");
    go(&mut f, Key::ArrowUp, 1, |_| true);
    let words = ["PCs", "Settings", pc.as_str()];
    for (stop, word) in [
        ("top-Games", None),
        ("top-PCs", Some("PCs")),
        ("top-Settings", Some("Settings")),
        ("top-search", None),
        ("top-pc", Some(pc.as_str())),
    ] {
        assert_eq!(at(&f), stop);
        assert!(says(&f, "Games"), "the page that is open, at {stop}");
        let said: Vec<_> = words.into_iter().filter(|word| says(&f, word)).collect();
        assert_eq!(said, word.into_iter().collect::<Vec<_>>(), "{stop}");
        pad_press(&mut f, Key::ArrowRight);
    }
}

/// A fast swipe up out of the games ends on Play. The bar takes a press of its own.
#[test]
fn plugin_one_swipe_up_never_opens_a_hidden_bar() {
    let mut f = keys("tv", TV, "showcase", "en", false);
    focus(&mut f, "hero-play");
    for key in [Key::ArrowDown; 4] {
        go(&mut f, key, 1, |_| true);
    }
    for _ in 0..12 {
        let events = f.l.controller_key(&f.ctx, Key::ArrowUp);
        f.frame(events);
        f.frame(Vec::new());
        assert!(!bar(&f), "at {}", at(&f));
    }
    assert_eq!(at(&f), "hero-play");
    f.settle();
    go(&mut f, Key::ArrowUp, 1, |key| key.starts_with("top-"));
    assert!(bar(&f));
}

#[test]
fn hidden_bar_follows_spatial_focus_before_the_key_is_recorded() {
    let mut f = keys("tv", TV, "showcase", "en", false);
    for id in [
        Id::unique(("nav", "PCs")),
        Id::unique(("nav", "Settings")),
        Id::unique("top-search-button"),
        Id::unique("top-pc"),
    ] {
        focus(&mut f, "hero-play");
        assert!(!bar(&f));
        f.ctx.memory_mut(|m| m.request_focus(id));
        f.frame(Vec::new());
        assert!(bar(&f), "invisible focus at {id:?}");
    }
}

#[test]
fn hidden_bar_keeps_the_mark_on_a_scrolled_game_page() {
    let mut f = keys("tv", TV, "showcase", "en", true);
    focus(&mut f, "play");
    let start = mark(&mut f).unwrap();
    // The bar reads the previous frame's scroll offset before laying out the game.
    f.l.page_scrolled = 100.;
    f.frame(Vec::new());
    assert_eq!(mark(&mut f), Some(start));
}

#[test]
fn hidden_bar_gives_the_pc_the_space_of_the_words_it_hides() {
    use crate::config::Language;
    for language in [Language::German, Language::Russian] {
        let mut f = keys("tv", [960. / 1.3, 540. / 1.3], "showcase", "en", false);
        f.window = Some(egui::vec2(960., 540.));
        f.l.settings.ui_zoom = 130;
        f.l.settings.language = language;
        let name = "Living room computer";
        f.hosts.list[0].record.alias = Some(name.into());
        f.settle();
        focus(&mut f, "hero-play");
        go(&mut f, Key::ArrowUp, 1, |_| true);
        go(&mut f, Key::ArrowRight, 6, |key| key == "top-pc");
        f.settle();
        assert_eq!(at(&f), "top-pc");
        assert!(says(&f, name), "{language:?}: {:?}", f.drawn);
        go(&mut f, Key::ArrowLeft, 4, |key| key == "top-Settings");
        f.settle();
        assert_eq!(at(&f), "top-Settings");
        let rect = |id| f.ctx.read_response(id).unwrap().rect;
        let last = rect(Id::unique(("nav", "Settings")));
        let search = rect(Id::unique("top-search-button"));
        assert!(
            last.right() < search.left(),
            "{language:?} {last:?} {search:?}"
        );
    }
}
