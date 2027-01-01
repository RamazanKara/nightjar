//! Software comparison of the launcher as shipped, and with an alternate look.

use super::*;
use crate::config::Theme;

mod bar;
mod one_row;
mod placing;
mod trial_pages;
mod walking;

const FORMS: [(&str, [f32; 2]); 4] = [
    ("phone", [412., 915.]),
    ("tablet", [1024., 768.]),
    ("desktop", [1280., 800.]),
    ("tv", [960., 540.]),
];
/// More screens to look at by hand, with `NIGHTJAR_SHOTS_ALL` set.
const MORE_FORMS: [(&str, [f32; 2]); 5] = [
    ("open-up", [750., 832.]),
    ("open-side", [832., 750.]),
    ("deck", [1280., 720.]),
    ("wide", [1920., 1080.]),
    ("portrait", [834., 1194.]),
];

fn scene(form: &str, size: [f32; 2], day: bool) -> Frames {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut l = launcher(true, false);
    let mut hosts = Hosts::without_discovery(demo::records(), Arc::new(|| {}));
    demo::fill(&mut hosts, &mut l, &ctx);
    l.tv = form == "tv";
    l.ios = !matches!(form, "desktop" | "deck" | "wide" | "tv");
    l.settings.theme = if day { Theme::Light } else { Theme::Dark };
    l.auto_zoom = Some(100);
    let mut f = Frames::over(ctx, l, hosts);
    f.size = size.into();
    f.shots = true;
    f
}

fn choice(id: &str) -> nightjar_policy::plugin::Choice {
    nightjar_policy::plugin::Choice {
        id: id.into(),
        ..Default::default()
    }
}

#[test]
fn plugin_trial_is_local_survives_resize_and_can_be_reversed() {
    use nightjar_policy::plugin::Event;
    let mut f = scene("tv", [960., 540.], false);
    demo_page(&mut f, demo::Page::Home);
    let own = *MOON;
    f.l.select_plugin(
        &f.ctx,
        Event::Try {
            choice: choice("ledger"),
        },
    );
    f.settle();
    assert!(f.l.trial_active());
    assert_ne!(*MOON, own);
    assert!(f.ctx.memory(|m| m.has_focus(Id::unique("plugin-confirm"))));
    f.press(Key::ArrowUp);
    f.size = vec2(1280., 800.);
    f.settle();
    assert!(!f.ctx.memory(|m| m.has_focus(Id::unique("plugin-confirm"))));
    for _ in 0..3 {
        pad_press(&mut f, Key::ArrowDown);
        assert!(!f.l.plugins.focused_trial_bar(), "{:?}", f.l.focused_key);
    }
    for _ in 0..10 {
        f.frame(vec![]);
    }
    let button = f.ctx.read_response(Id::unique("plugin-confirm")).unwrap();
    let focused = f.ctx.memory(|m| m.focused()).unwrap();
    let row = f.ctx.read_response(focused).unwrap().rect;
    assert!(
        row.bottom() <= frame::page_rect(&f.ctx).bottom() + 0.5,
        "{row:?}"
    );
    assert!(frame::page_rect(&f.ctx).bottom() < button.rect.top());
    if let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS") {
        f.shoot(std::path::Path::new(&dir), "tv-ledger-trial-row");
    }
    pad_press(&mut f, Key::Enter);
    assert!(
        matches!(f.l.screen, Screen::Game { .. }),
        "{:?}",
        f.l.screen
    );
    pad_press(&mut f, Key::Escape);
    assert_eq!(f.l.screen, Screen::Home);
    assert!(f.l.trial_active());
    pad_press(&mut f, Key::Escape);
    assert!(f.l.trial_active());
    assert!(f.ctx.memory(|m| m.has_focus(Id::unique("plugin-confirm"))));
    pad_press(&mut f, Key::Escape);
    f.settle();
    assert!(!f.l.trial_active());
    assert_eq!(*MOON, own);
}

#[test]
fn plugin_settings_hold_works_with_keys_and_pointer() {
    use nightjar_policy::plugin::Event;
    for pointer in [false, true] {
        let mut f = scene("desktop", [1280., 800.], false);
        f.l.select_plugin(
            &f.ctx,
            Event::Use {
                choice: choice("ledger"),
            },
        );
        f.settle();
        let id = chrome::Place::Settings.id();
        let press = if pointer {
            let at = f.ctx.read_response(id).unwrap().rect.center();
            f.frame(vec![egui::Event::PointerMoved(at)]);
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }
        } else {
            f.ctx.memory_mut(|m| m.request_focus(id));
            assert!(hold_settings_key(&f.ctx, true));
            tap_key(Key::Enter)[0].clone()
        };
        f.frame(vec![press]);
        assert!(!f.l.plugin_modal());
        f.time += 1.01;
        f.settle();
        assert!(f.l.plugin_modal(), "pointer={pointer}");
        assert_eq!(f.l.screen, Screen::Home);
    }
}

#[test]
#[ignore = "renders the chooser, detail and trial"]
fn plugin_catalogue_pictures() {
    let dir = std::path::PathBuf::from(std::env::var_os("NIGHTJAR_SHOTS").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    for (form, size) in FORMS {
        let mut f = scene(form, size, false);
        demo::preview_library(&mut f.hosts, &mut f.l, &f.ctx);
        f.l.go(Screen::Settings);
        f.l.open(Screen::Plugins);
        for _ in 0..3 {
            f.settle();
        }
        f.shoot(&dir, &format!("{form}-plugins"));
        let i = nightjar_policy::plugin::BUNDLED
            .iter()
            .position(|(id, _)| *id == "showcase")
            .unwrap();
        f.l.open(Screen::Plugin(i));
        for _ in 0..3 {
            f.settle();
        }
        f.shoot(&dir, &format!("{form}-detail"));
        f.press(Key::Enter);
        for _ in 0..3 {
            f.settle();
        }
        f.shoot(&dir, &format!("{form}-trial"));
    }
}

#[test]
fn plugin_catalogue_opens_and_returns_with_keys() {
    let mut f = scene("tv", [960., 540.], false);
    f.l.open(Screen::Plugins);
    f.settle();
    f.press(Key::ArrowRight);
    f.press(Key::Enter);
    f.settle();
    assert!(matches!(f.l.screen, Screen::Plugin(_)));
    f.press(Key::Escape);
    assert_eq!(f.l.screen, Screen::Plugins);
}

fn picture_scene(
    form: &str,
    size: [f32; 2],
    day: bool,
    language: &str,
    src: &std::ffi::OsStr,
) -> Frames {
    use crate::config::Language;
    let mut f = scene(form, size, day);
    demo::preview_library(&mut f.hosts, &mut f.l, &f.ctx);
    if src != "own" {
        f.l.plugins.preview(std::path::PathBuf::from(src));
    }
    match language {
        "de" => {
            f.l.settings.language = Language::German;
            f.l.auto_zoom = Some(130);
            f.size /= 1.3;
        }
        "ja" => {
            use crate::{
                strings::Lang,
                theme::{LOADED, SystemFonts},
            };
            f.l.settings.language = Language::Japanese;
            let file = std::env::var_os("NIGHTJAR_SHOTS_JA_FONT").map(std::path::PathBuf::from);
            if let Some(bytes) = file
                .into_iter()
                .chain(
                    [
                        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
                        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                        "/usr/share/fonts/wenquanyi/wqy-zenhei/wqy-zenhei.ttc",
                        "C:\\Windows\\Fonts\\YuGothM.ttc",
                        "/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc",
                    ]
                    .map(std::path::PathBuf::from),
                )
                .find_map(|p| std::fs::read(p).ok())
            {
                let face = egui::FontData::from_owned(bytes);
                let mut loaded = LOADED.lock().unwrap();
                loaded.retain(|(lang, _)| *lang != Lang::Ja);
                loaded.push((
                    Lang::Ja,
                    SystemFonts {
                        regular: Some(face.clone()),
                        semibold: Some(face),
                        ..Default::default()
                    },
                ));
            }
        }
        _ => f.l.settings.language = Language::English,
    }
    f
}

fn actions(game: bool) -> [&'static str; 3] {
    if game {
        ["game-play", "game-star", "game-options"]
    } else {
        ["hero-play", "hero-cover", "hero-options"]
    }
}

fn geometry(f: &Frames, name: &str, game: bool) {
    let mut seen: Vec<(&str, Rect)> = Vec::new();
    for key in actions(game) {
        let r = f
            .ctx
            .read_response(Id::unique(key))
            .unwrap_or_else(|| panic!("{name} lost {key}"))
            .rect;
        assert!(
            r.left() >= -1. && r.right() <= f.size.x + 1.,
            "{name} {key} {r:?} outside {:?}",
            f.size
        );
        let min = if key == "hero-cover" && f.l.plugins.look.is_none() {
            0.
        } else {
            48.
        };
        assert!(
            r.width() >= min - 0.1 && r.height() >= min - 0.1,
            "{name} {key} too small: {r:?}"
        );
        for (old, other) in &seen {
            if f.l.plugins.look.is_some() && key != "hero-cover" && *old != "hero-cover" {
                let reach = glass::focus_reach(&f.ctx) + 4.;
                assert!(
                    !r.expand(reach - 0.1).intersects(*other),
                    "{name} {key} {r:?} leaves no room around {old} {other:?}"
                );
            }
            assert!(
                !r.shrink(0.5).intersects(*other),
                "{name} {key} {r:?} covers {old} {other:?}"
            );
        }
        seen.push((key, r));
    }
    // Shelves intentionally run off either edge of their horizontal scroll area.
    // Stage text and game facts must stay inside their horizontal bounds.
    let top_of_shelves = seen.iter().map(|(_, r)| r.bottom()).fold(0., f32::max) + 8.;
    for (text, rect, clip) in &f.placed {
        if text.is_empty() || !rect.intersects(*clip) || (!game && rect.top() > top_of_shelves) {
            continue;
        }
        if game && f.l.plugins.look.is_some() {
            for (key, button) in &seen {
                if rect.intersects(*button) {
                    assert!(
                        button.expand(1.).contains_rect(*rect),
                        "{name}: {text:?} {rect:?} crosses {key} {button:?}"
                    );
                }
            }
        }
        assert!(
            rect.left() >= clip.left() - 1.
                && rect.right() <= clip.right() + 1.
                && rect.right() <= f.size.x + 1.,
            "{name}: {text:?} {rect:?}, clip {clip:?}, window {:?}",
            f.size
        );
    }
}

#[test]
#[ignore = "software render and geometry check for plugin.py shots and check"]
fn plugin_pictures() {
    let dir = std::path::PathBuf::from(std::env::var_os("NIGHTJAR_SHOTS").unwrap());
    let Some(src) = std::env::var_os("NIGHTJAR_PLUGIN") else {
        return preview_tiles(&dir);
    };
    std::fs::create_dir_all(&dir).unwrap();
    let more: &[_] = if std::env::var_os("NIGHTJAR_SHOTS_ALL").is_some() {
        &MORE_FORMS
    } else {
        &[]
    };
    for &(form, size) in FORMS.iter().chain(more) {
        for theme in ["night", "day"] {
            for language in ["en", "de", "ja"] {
                let mut f = picture_scene(form, size, theme == "day", language, &src);
                for name in ["home", "game"] {
                    if name == "home" {
                        demo_page(&mut f, demo::Page::Home);
                    } else {
                        f.l.go(Screen::Game {
                            host: f.hosts.list[0].id,
                            app: demo::FIRST_APP + 3,
                        });
                        f.settle();
                        f.settle();
                    }
                    f.settle();
                    assert!(
                        f.drawn.iter().any(|text| text.contains("Space Sim")),
                        "expected only the fixed demo game"
                    );
                    assert!(
                        !f.drawn.iter().any(|text| text.contains("IGDB.com")
                            || text.contains("Steam")
                            || text.contains("Living Room PC")),
                        "catalogue preview must not show a real brand"
                    );
                    let key = format!("{form}-{theme}-{language}-{name}");
                    assert_eq!(src != "own", f.l.plugins.look.is_some(), "{key} resolution");
                    f.shoot(&dir, &key);
                    geometry(&f, &key, name == "game");
                }
            }
        }
    }
}

fn stage_walk(form: &str, size: [f32; 2], id: &str, game: bool) -> Vec<String> {
    use nightjar_policy::plugin::Event;
    let mut f = scene(form, size, false);
    f.shots = false;
    f.ctx.enable_accesskit();
    if !id.is_empty() {
        f.l.select_plugin(&f.ctx, Event::Use { choice: choice(id) });
    }
    demo_page(
        &mut f,
        if game {
            demo::Page::Game
        } else {
            demo::Page::Home
        },
    );
    let key = format!("{form} {id} game={game}");
    geometry(&f, &key, game);
    let [play, other, options] = actions(game).map(Id::unique);
    let tree = f.access.as_ref().unwrap();
    let names = [play, other, options]
        .into_iter()
        .map(|item| {
            tree.nodes
                .iter()
                .find(|(node, _)| *node == item.accesskit_id())
                .and_then(|(_, node)| node.label())
                .unwrap_or_else(|| panic!("{key} missing name for {item:?}"))
                .to_owned()
        })
        .collect();
    let focused = |f: &Frames, item| {
        assert_eq!(
            f.ctx.memory(|m| m.focused()),
            Some(item),
            "{key}, focused {:?}",
            f.l.focused_key
        )
    };
    focused(&f, play);
    let [star, main] = [other, play].map(|id| f.ctx.read_response(id).unwrap().rect);
    let center = star.center().x < main.center().x;
    // A stage with room has the other buttons in a row of their own under Play.
    let below = star.top() >= main.bottom();
    if game {
        pad_press(
            &mut f,
            if center {
                Key::ArrowLeft
            } else {
                Key::ArrowRight
            },
        );
        focused(&f, other);
        if center && !below {
            pad_press(&mut f, Key::ArrowRight);
            focused(&f, play);
        }
        pad_press(&mut f, Key::ArrowRight);
    } else {
        // Showcase reserves Up for the TV bar, and nothing is past Favourite.
        let hidden =
            f.l.plugins
                .look
                .as_ref()
                .is_some_and(|p| p.parts.home.bar == nightjar_policy::plugin::Bar::Hidden);
        if hidden {
            for _ in 0..2 {
                pad_press(&mut f, Key::ArrowLeft);
                focused(&f, Id::unique("hero-star"));
            }
            pad_press(&mut f, Key::ArrowRight);
        } else {
            let foot =
                f.l.plugins
                    .look
                    .as_ref()
                    .is_some_and(|p| p.parts.art_is_page());
            pad_press(&mut f, if foot { Key::ArrowLeft } else { Key::ArrowUp });
            focused(&f, other);
            pad_press(&mut f, Key::ArrowDown);
            if id.is_empty() && f.ctx.memory(|m| m.has_focus(options)) {
                pad_press(&mut f, Key::ArrowLeft);
            }
        }
        focused(&f, play);
        pad_press(&mut f, Key::ArrowRight);
    }
    focused(&f, options);
    pad_press(&mut f, Key::Enter);
    assert!(
        matches!(f.l.dialog, Dialog::GameMenu { .. }),
        "{key} options"
    );
    pad_press(&mut f, Key::Escape);
    assert!(matches!(f.l.dialog, Dialog::None), "{key} Back");
    names
}

#[test]
fn plugin_stage_actions_have_the_same_names_and_controller_routes() {
    for (form, size) in FORMS {
        for game in [false, true] {
            let original = stage_walk(form, size, "", game);
            for (id, _) in nightjar_policy::plugin::BUNDLED {
                assert_eq!(stage_walk(form, size, id, game), original, "{form} {id}");
            }
        }
    }
}

fn preview_tiles(dir: &std::path::Path) {
    std::fs::create_dir_all(dir).unwrap();
    for (form, size, id) in [
        ("tv", [960., 540.], "own"),
        ("tv", [960., 540.], "showcase"),
        ("tv", [960., 540.], "panorama"),
        ("phone", [412., 915.], "almanac"),
    ] {
        let path = if id == "own" {
            std::path::PathBuf::from("own")
        } else {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../plugins")
                .join(id)
                .join("plugin.json")
        };
        let mut f = picture_scene(form, size, id == "almanac", "en", path.as_os_str());
        demo_page(&mut f, demo::Page::Home);
        f.settle();
        f.shoot(dir, &format!("{form}-{id}"));
    }
}

#[test]
#[ignore = "compare the original launcher pictures with the unmodified demo fixture"]
fn compare_original_look() {
    let dir = std::path::PathBuf::from(std::env::var_os("NIGHTJAR_SHOTS").unwrap()).join("after");
    std::fs::create_dir_all(&dir).unwrap();
    let more: &[_] = if std::env::var_os("NIGHTJAR_SHOTS_ALL").is_some() {
        &MORE_FORMS
    } else {
        &[]
    };
    for &(form, size) in FORMS.iter().chain(more) {
        for theme in ["night", "day"] {
            let mut f = scene(form, size, theme == "day");
            for (name, page) in [("home", demo::Page::Home), ("game", demo::Page::Game)] {
                demo_page(&mut f, page);
                f.settle();
                f.shoot(&dir, &format!("{form}-{theme}-en-{name}"));
            }
        }
    }
}

/// Prebuilt test binary only, under the lab measurement lock. A scrolling workload
/// measures Home, Settings and the library with their tessellation, before any software or GPU raster.
/// `NIGHTJAR_PLUGIN_SPEED` is the part of "<look> <page>" to measure, or empty for all of it.
#[test]
#[ignore = "launcher scroll comparison on an idle CPU"]
fn measure_plugin_scroll() {
    let Ok(only) = std::env::var("NIGHTJAR_PLUGIN_SPEED") else {
        return;
    };
    use nightjar_policy::plugin::{self as p, Event};
    use std::time::Instant;
    let looks = std::iter::once("").chain(p::BUNDLED.iter().map(|(id, _)| *id));
    let pages = [
        ("home", demo::Page::Home),
        ("settings", demo::Page::Settings),
        ("library", demo::Page::AllGames),
    ];
    for (id, (name, page)) in looks.flat_map(|id| pages.map(|page| (id, page))) {
        let label = format!("{} {name}", if id.is_empty() { "own" } else { id });
        if !label.contains(&only) {
            continue;
        }
        let mut f = scene("tv", [960., 540.], false);
        f.shots = false;
        if !id.is_empty() {
            f.l.select_plugin(&f.ctx, Event::Use { choice: choice(id) });
        }
        let start = Instant::now();
        f.frame(Vec::new());
        let first = start.elapsed();
        demo_page(&mut f, page);
        let (mut times, mut vertices) = (Vec::new(), 0);
        for n in 0..264 {
            let at = Instant::now();
            let delta = if n / 24 % 2 == 0 { -26. } else { 26. };
            f.frame(vec![
                egui::Event::PointerMoved(pos2(560., 300.)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0., delta),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
            let drawn = std::hint::black_box(
                f.ctx
                    .tessellate(std::mem::take(&mut f.shapes), f.ctx.pixels_per_point()),
            );
            if n >= 24 {
                times.push(at.elapsed().as_micros());
                vertices += drawn
                    .iter()
                    .map(|part| match &part.primitive {
                        egui::epaint::Primitive::Mesh(mesh) => mesh.vertices.len(),
                        egui::epaint::Primitive::Callback(_) => 0,
                    })
                    .sum::<usize>();
            }
        }
        times.sort_unstable();
        println!(
            "{label} first_us={} scroll_median_us={} p95_us={} vertices={}",
            first.as_micros(),
            times[120],
            times[228],
            vertices / times.len()
        );
    }
}

#[test]
fn plugin_trial_timeout_respects_a_screen_reader_and_video_isolated() {
    use nightjar_policy::plugin::Event;
    for reader in [false, true] {
        let mut f = scene("desktop", [1280., 800.], false);
        if reader {
            f.ctx.enable_accesskit();
        }
        f.l.select_plugin(
            &f.ctx,
            Event::Try {
                choice: choice("ledger"),
            },
        );
        f.settle();
        let ink = *MOON;
        crate::theme::set_over_video(&f.ctx, true);
        assert!(crate::theme::plugin::active().is_none());
        {
            let _guard = crate::theme::plugin::control_center();
            assert_eq!(*MOON, ink);
        }
        assert!(crate::theme::plugin::active().is_none());
        crate::theme::set_over_video(&f.ctx, false);
        assert_eq!(*MOON, ink);
        f.l.plugins.elapse(31);
        f.settle();
        assert_eq!(f.l.trial_active(), reader);
    }
}

#[test]
fn plugin_kept_choice_and_guard_are_on_disk_before_paint() {
    use crate::config::Store;
    use nightjar_policy::plugin::Event;
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("nightjar-look-{}-{unique}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let store = Store::at(dir.clone()).unwrap();
    let first = || {
        let mut f = scene("desktop", [1280., 800.], false);
        f.l.start_plugins(&store, false, None);
        f
    };
    let mut f = first();
    f.l.select_plugin(
        &f.ctx,
        Event::Try {
            choice: choice("showcase"),
        },
    );
    assert!(store.plugin_state().saved.id.is_empty());
    assert!(!first().l.trial_active());
    f.l.select_plugin(&f.ctx, Event::Keep);
    assert_eq!(store.plugin_state().saved.id, "showcase");
    f.l.plugin_background(true);
    assert!(store.plugin_state().guard.started_ms.is_none());
    f.l.plugins.elapse(61);
    f.l.plugin_background(false);
    f.settle();
    assert!(store.plugin_state().guard.started_ms.is_some());
    f.l.select_plugin(
        &f.ctx,
        Event::Try {
            choice: choice("panorama"),
        },
    );
    f.l.finish_plugins();
    f.l.plugins.elapse(61);
    f.settle();
    assert!(f.l.trial_active());
    assert_eq!(store.plugin_state().saved.id, "showcase");
    assert!(store.plugin_state().guard.started_ms.is_some());
    f.l.finish_plugins();
    assert!(store.plugin_state().guard.started_ms.is_none());
    let mut auto = scene("desktop", [1280., 800.], false);
    auto.l.load_plugins(&store, false, None, true, true);
    assert!(store.plugin_state().guard.started_ms.is_none());
    auto.l.returned_to_launcher();
    auto.settle();
    assert_eq!(auto.l.plugins.look.as_ref().unwrap().choice.id, "showcase");
    let marker = store.plugin_state().guard.started_ms;
    assert!(marker.is_some());
    let mut second = scene("desktop", [1280., 800.], false);
    second.l.load_plugins(&store, false, None, false, false);
    second.settle();
    assert_eq!(
        second.l.plugins.look.as_ref().unwrap().choice.id,
        "showcase"
    );
    assert_eq!(store.plugin_state().guard.failures, 0);
    second.l.select_plugin(
        &second.ctx,
        Event::Use {
            choice: choice("ledger"),
        },
    );
    assert_eq!(store.plugin_state().guard.started_ms, marker);
    auto.l.finish_plugins();
    assert_eq!(store.plugin_state().saved.id, "ledger");
    let mut f = first();
    f.l.settings.home_layout = HomeLayout::Grid;
    f.l.settings.home_card_size = CardSize::Large;
    f.settle();
    assert_eq!(f.l.home_layout(), HomeLayout::List);
    let mut edited = f.l.home_view();
    assert_eq!(edited.size, CardSize::Medium);
    edited.layout = HomeLayout::Rows;
    edited.group = HomeGroup::Installation;
    edited.sort = HomeSort::LastPlayed;
    edited.order = HomeOrder::Descending;
    f.l.change_view(edited, &mut Vec::new());
    assert_eq!(store.plugin_view("ledger"), Some(edited));
    for keep in [false, true] {
        f.l.select_plugin(
            &f.ctx,
            Event::Try {
                choice: choice("panorama"),
            },
        );
        f.settle();
        let mut v = f.l.home_view();
        assert_eq!(v.layout, HomeLayout::Rows);
        v.size = CardSize::Small;
        v.layout = HomeLayout::List;
        f.l.change_view(v, &mut Vec::new());
        assert_eq!(f.l.home_view(), v);
        assert!(store.plugin_view("panorama").is_none());
        f.l.select_plugin(&f.ctx, if keep { Event::Keep } else { Event::Back });
        f.settle();
        assert_eq!(store.plugin_view("panorama"), keep.then_some(v));
        assert_eq!(f.l.home_view(), if keep { v } else { edited });
    }
    f.l.select_plugin(&f.ctx, Event::Own);
    f.settle();
    assert_eq!(f.l.home_layout(), HomeLayout::Grid);
    assert_eq!(f.l.home_view().size, CardSize::Large);
    f.l.select_plugin(
        &f.ctx,
        Event::Use {
            choice: choice("showcase"),
        },
    );
    f.l.finish_plugins();
    drop(first());
    assert!(store.plugin_state().guard.started_ms.is_some());
    let mut retry = first();
    assert_eq!(store.plugin_state().guard.failures, 1);
    retry.l.finish_plugins();
    assert_eq!(store.plugin_state().guard.failures, 1);
    assert_eq!(store.plugin_state().guard.started_ms, None);
    retry.settle();
    assert_eq!(store.plugin_state().guard.failures, 1);
    assert!(store.plugin_state().guard.started_ms.is_some());
    drop(retry);
    let mut restored = first();
    assert!(store.plugin_state().saved.id.is_empty());
    restored.settle();
    assert!(restored.l.plugins.look.is_none());

    // A real write failure with a valid saved choice. Only this run falls back.
    store.save_plugin_choice(&choice("ledger")).unwrap();
    std::fs::create_dir(dir.join("plugin-guard.json")).unwrap();
    let mut broken = first();
    broken.l.settings.language = crate::config::Language::German;
    let prefix = crate::strings::with_lang(crate::strings::Lang::De, || {
        broken.settle();
        trf("The settings were not saved: {}", &[&""])
    });
    let (message, _) = broken.l.toast.as_ref().expect("save failure notice");
    assert!(message.starts_with(prefix.trim()), "{prefix:?} {message:?}");
    assert!(broken.l.plugins.look.is_none());
    assert_eq!(store.plugin_state().saved.id, "ledger");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn plugin_tv_up_reveals_bar_and_reaches_pc_and_settings() {
    let mut f = scene("tv", [960., 540.], false);
    demo::preview_library(&mut f.hosts, &mut f.l, &f.ctx);
    f.l.select_plugin(
        &f.ctx,
        nightjar_policy::plugin::Event::Use {
            choice: choice("showcase"),
        },
    );
    f.l.toast = None;
    demo_page(&mut f, demo::Page::Home);
    let at = |f: &Frames, id| f.ctx.memory(|m| m.has_focus(id));
    assert!(at(&f, Id::unique("hero-play")));
    pad_press(&mut f, Key::ArrowUp);
    assert!(at(&f, chrome::Place::Games.id()), "{:?}", f.l.focused_key);
    if let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS") {
        f.shoot(std::path::Path::new(&dir), "tv-showcase-up");
    }
    pad_press(&mut f, Key::ArrowUp);
    assert!(at(&f, chrome::Place::Games.id()), "{:?}", f.l.focused_key);
    let mut settings = false;
    for _ in 0..8 {
        pad_press(&mut f, Key::ArrowRight);
        settings |= at(&f, chrome::Place::Settings.id());
        if at(&f, Id::unique("top-pc")) {
            break;
        }
    }
    assert!(
        settings && at(&f, Id::unique("top-pc")),
        "{:?}",
        f.l.focused_key
    );

    // Enter each shelf from Resume, then take only Up to the bar. No
    // pointer, Tab key or programmatic focus changes along the route.
    for shelf in ["continue:", "favourite:", ":game:"] {
        let mut f = scene("tv", [960., 540.], false);
        demo::preview_library(&mut f.hosts, &mut f.l, &f.ctx);
        f.l.select_plugin(
            &f.ctx,
            nightjar_policy::plugin::Event::Use {
                choice: choice("showcase"),
            },
        );
        demo_page(&mut f, demo::Page::Home);
        let on_row = |f: &Frames| {
            f.l.focused_key
                .as_deref()
                .is_some_and(|k| k.contains(shelf))
        };
        for _ in 0..10 {
            pad_press(&mut f, Key::ArrowDown);
            if on_row(&f) {
                break;
            }
        }
        assert!(on_row(&f), "missed {shelf}, at {:?}", f.l.focused_key);
        for _ in 0..14 {
            pad_press(&mut f, Key::ArrowUp);
            if f.l
                .focused_key
                .as_deref()
                .is_some_and(|k| k.starts_with("top-"))
            {
                break;
            }
        }
        assert!(
            f.l.focused_key
                .as_deref()
                .is_some_and(|k| k.starts_with("top-")),
            "from {shelf}, at {:?}",
            f.l.focused_key
        );
    }
}

#[test]
fn plugin_tv_up_reaches_visible_bar_pc_and_settings() {
    let mut f = scene("tv", [960., 540.], false);
    demo::preview_library(&mut f.hosts, &mut f.l, &f.ctx);
    f.l.select_plugin(
        &f.ctx,
        nightjar_policy::plugin::Event::Use {
            choice: choice("panorama"),
        },
    );
    f.l.toast = None;
    demo_page(&mut f, demo::Page::Home);
    let at = |f: &Frames, id| f.ctx.memory(|m| m.has_focus(id));
    assert!(at(&f, Id::unique("hero-play")));
    pad_press(&mut f, Key::ArrowUp);
    assert!(at(&f, chrome::Place::Games.id()), "{:?}", f.l.focused_key);
    if let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS") {
        f.shoot(std::path::Path::new(&dir), "tv-panorama-up");
    }
    pad_press(&mut f, Key::ArrowUp);
    assert!(at(&f, chrome::Place::Games.id()), "{:?}", f.l.focused_key);
    let mut settings = false;
    for _ in 0..8 {
        pad_press(&mut f, Key::ArrowRight);
        settings |= at(&f, chrome::Place::Settings.id());
        if at(&f, Id::unique("top-pc")) {
            break;
        }
    }
    assert!(
        settings && at(&f, Id::unique("top-pc")),
        "{:?}",
        f.l.focused_key
    );

    // Both choices share one row. The remote can cross to the switch and back without a pointer.
    for (choice, prefix) in [
        ("home-favourites", "favourite:"),
        ("home-all", "row:library:game:"),
    ] {
        for _ in 0..8 {
            if at(&f, chrome::Place::Games.id()) {
                break;
            }
            let before = f.l.focused_key.clone();
            pad_press(&mut f, Key::ArrowLeft);
            assert_ne!(before, f.l.focused_key);
        }
        pad_press(&mut f, Key::ArrowDown);
        assert!(at(&f, Id::unique("hero-play")));
        for _ in 0..4 {
            pad_press(&mut f, Key::ArrowRight);
            if at(&f, Id::unique(choice)) {
                break;
            }
        }
        assert!(at(&f, Id::unique(choice)), "{:?}", f.l.focused_key);
        pad_press(&mut f, Key::Enter);
        pad_press(&mut f, Key::ArrowDown);
        assert!(
            f.l.focused_key.as_deref().unwrap().starts_with(prefix),
            "{:?}",
            f.l.focused_key
        );
        pad_press(&mut f, Key::ArrowRight);
        let card = f.l.focused_key.clone();
        pad_press(&mut f, Key::ArrowUp);
        assert!(at(&f, Id::unique("hero-play")));
        pad_press(&mut f, Key::ArrowDown);
        assert_eq!(f.l.focused_key, card);
        pad_press(&mut f, Key::ArrowUp);
        pad_press(&mut f, Key::ArrowUp);
        assert!(at(&f, chrome::Place::Games.id()));
    }
}

#[test]
fn plugin_tv_up_reveals_bar_and_reaches_pc_and_settings() {
    let mut f = scene("tv", [960., 540.], false);
    demo::preview_library(&mut f.hosts, &mut f.l, &f.ctx);
    f.l.select_plugin(
        &f.ctx,
        nightjar_policy::plugin::Event::Use {
            choice: choice("showcase"),
        },
    );
    f.l.toast = None;
    demo_page(&mut f, demo::Page::Home);
    let at = |f: &Frames, id| f.ctx.memory(|m| m.has_focus(id));
    assert!(at(&f, Id::unique("hero-play")));
    pad_press(&mut f, Key::ArrowUp);
    assert!(at(&f, chrome::Place::Games.id()), "{:?}", f.l.focused_key);
    if let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS") {
        f.shoot(std::path::Path::new(&dir), "tv-showcase-up");
    }
    pad_press(&mut f, Key::ArrowUp);
    assert!(at(&f, chrome::Place::Games.id()), "{:?}", f.l.focused_key);
    let mut settings = false;
    for _ in 0..8 {
        pad_press(&mut f, Key::ArrowRight);
        settings |= at(&f, chrome::Place::Settings.id());
        if at(&f, Id::unique("top-pc")) {
            break;
        }
    }
    assert!(
        settings && at(&f, Id::unique("top-pc")),
        "{:?}",
        f.l.focused_key
    );

    // Enter each shelf from Resume, then take only Up to the bar. No
    // pointer, Tab key or programmatic focus changes along the route.
    for shelf in ["continue:", ":game:"] {
        let mut f = scene("tv", [960., 540.], false);
        demo::preview_library(&mut f.hosts, &mut f.l, &f.ctx);
        f.l.select_plugin(
            &f.ctx,
            nightjar_policy::plugin::Event::Use {
                choice: choice("showcase"),
            },
        );
        demo_page(&mut f, demo::Page::Home);
        let on_row = |f: &Frames| {
            f.l.focused_key
                .as_deref()
                .is_some_and(|k| k.contains(shelf))
        };
        for _ in 0..10 {
            pad_press(&mut f, Key::ArrowDown);
            if on_row(&f) {
                break;
            }
        }
        assert!(on_row(&f), "missed {shelf}, at {:?}", f.l.focused_key);
        for _ in 0..14 {
            pad_press(&mut f, Key::ArrowUp);
            if f.l
                .focused_key
                .as_deref()
                .is_some_and(|k| k.starts_with("top-"))
            {
                break;
            }
        }
        assert!(
            f.l.focused_key
                .as_deref()
                .is_some_and(|k| k.starts_with("top-")),
            "from {shelf}, at {:?}",
            f.l.focused_key
        );
    }
}

#[test]
fn plugin_first_shelf_leaves_the_running_caption_in_view() {
    for (form, size) in [
        ("desktop", [1280., 800.]),
        ("desktop", [1920., 1080.]),
        ("tv", [960., 540.]),
    ] {
        for id in ["showcase", "panorama", "almanac", "high-score"] {
            let mut f = scene(form, size, false);
            demo::preview_library(&mut f.hosts, &mut f.l, &f.ctx);
            f.l.select_plugin(
                &f.ctx,
                nightjar_policy::plugin::Event::Use { choice: choice(id) },
            );
            f.l.toast = None;
            demo_page(&mut f, demo::Page::Home);
            let area = frame::page_rect(&f.ctx);
            let status = if id == "panorama" {
                "Running on Living-room PC"
            } else {
                "Running"
            };
            assert!(
                f.placed.iter().any(|(t, r, clip)| t == status
                    && r.bottom() <= area.bottom()
                    && r.bottom() <= clip.bottom() + 0.5),
                "{id} {form} at {size:?}: {:?}",
                f.placed
                    .iter()
                    .filter(|(t, ..)| t.contains("Running"))
                    .collect::<Vec<_>>()
            );
        }
    }
}

#[test]
fn plugin_control_center_is_dark_even_from_a_day_launcher() {
    use crate::theme::{self, plugin};
    for (id, _) in nightjar_policy::plugin::BUNDLED {
        for day in [false, true] {
            let mut f = scene("desktop", [1280., 800.], day);
            let normal = (*SURFACE, *WARN, *ERROR);
            f.l.select_plugin(
                &f.ctx,
                nightjar_policy::plugin::Event::Use { choice: choice(id) },
            );
            f.settle();
            theme::set_over_video(&f.ctx, true);
            let fonts = theme::definitions(theme::SystemFonts::default());
            {
                let _menu = plugin::control_center();
                assert_eq!((*SURFACE, *WARN, *ERROR), normal, "{id} day={day}");
                assert_eq!(plugin::active().unwrap().spacing, 1.);
                assert!(fonts.families.contains_key(&regular(14.).family));
            }
            theme::set_over_video(&f.ctx, false);
            if f.l.plugins.background.is_some() {
                let before = f.l.plugins.background.as_ref().unwrap().id();
                f.l.renderer_changed(&f.ctx);
                f.settle();
                assert_ne!(before, f.l.plugins.background.as_ref().unwrap().id());
            }
        }
    }
}

#[test]
fn plugin_down_bypasses_unavailable_play() {
    for (id, _) in nightjar_policy::plugin::BUNDLED {
        for (form, size) in FORMS {
            for reason in ["checking", "not installed", "list missing"] {
                let mut f = scene(form, size, false);
                let pc = &mut f.hosts.list[0];
                match reason {
                    "checking" => {
                        pc.reach = Reach::Offline;
                        pc.record.mac = None;
                        pc.checking = true;
                    }
                    "not installed" => {
                        pc.info.as_mut().unwrap().current_game = 0;
                        let library = Arc::make_mut(pc.native.library.as_mut().unwrap());
                        for game in &mut library.games {
                            game.installed = Some(false);
                            game.running = false;
                        }
                    }
                    _ => pc.apps = Apps::Loaded(Arc::new(vec![])),
                }
                f.l.select_plugin(
                    &f.ctx,
                    nightjar_policy::plugin::Event::Use { choice: choice(id) },
                );
                demo_page(&mut f, demo::Page::Home);
                let msg = format!("{form} {id} {reason}");
                assert!(
                    !navigation::takes_focus(
                        &f.ctx.read_response(Id::unique("hero-play")).unwrap()
                    ),
                    "{msg}"
                );
                f.ctx
                    .memory_mut(|m| m.request_focus(Id::unique("hero-cover")));
                f.settle();
                pad_press(&mut f, Key::ArrowDown);
                assert!(
                    f.ctx.memory(|m| ["hero-retry", "hero-options"]
                        .iter()
                        .any(|k| m.has_focus(Id::unique(*k)))),
                    "{msg} {:?}",
                    f.l.focused_key
                );
                if form == "tv" && matches!(*id, "showcase" | "panorama") {
                    pad_press(&mut f, Key::ArrowUp);
                    assert!(
                        f.ctx.memory(|m| m.has_focus(chrome::Place::Games.id())),
                        "{msg}"
                    );
                    pad_press(&mut f, Key::ArrowDown);
                    assert!(
                        f.ctx.memory(|m| ["hero-retry", "hero-options"]
                            .iter()
                            .any(|k| m.has_focus(Id::unique(*k)))),
                        "{msg}"
                    );
                    demo_page(&mut f, demo::Page::Game);
                    pad_press(&mut f, Key::ArrowUp);
                    pad_press(&mut f, Key::ArrowDown);
                    assert!(
                        !f.l.focused_key
                            .as_deref()
                            .is_some_and(|k| k.starts_with("top-")),
                        "{msg}"
                    );
                }
            }
        }
    }
}

#[test]
fn plugin_trial_yields_back_to_connection_and_wake() {
    let (mut f, _) = launching();
    f.l.select_plugin(
        &f.ctx,
        nightjar_policy::plugin::Event::Try {
            choice: choice("almanac"),
        },
    );
    f.settle();
    assert!(matches!(
        f.press(Key::Escape).as_slice(),
        [Command::CancelConnect]
    ));
    assert!(f.l.trial_active());
    f.connecting = None;
    f.waking = Some(WakingView::new("Desk"));
    f.settle();
    assert!(matches!(
        f.press(Key::Escape).as_slice(),
        [Command::CancelWake]
    ));
    assert!(f.l.trial_active());
    f.l.select_plugin(&f.ctx, nightjar_policy::plugin::Event::Back);
    f.settle();
    assert!(!f.l.trial_active());
    assert!(
        f.press(Key::Escape).is_empty(),
        "ordinary Back must not cancel wake"
    );
}

#[test]
fn plugin_another_players_running_game_preserves_takeover_and_options() {
    for (id, _) in nightjar_policy::plugin::BUNDLED {
        for (form, size) in FORMS {
            let mut f = super::hero_stage_tests::another_player();
            f.l.tv = form == "tv";
            f.l.ios = matches!(form, "phone" | "tablet");
            f.size = size.into();
            f.l.select_plugin(
                &f.ctx,
                nightjar_policy::plugin::Event::Use { choice: choice(id) },
            );
            f.settle();
            f.ctx
                .memory_mut(|m| m.request_focus(Id::unique("hero-cover")));
            f.settle();
            pad_press(&mut f, Key::ArrowDown);
            assert!(
                f.ctx.memory(|m| m.has_focus(Id::unique("hero-play"))),
                "{id} {form}"
            );
            pad_press(&mut f, Key::ArrowRight);
            assert!(
                f.ctx.memory(|m| m.has_focus(Id::unique("hero-options"))),
                "{id} {form}"
            );
        }
    }
}

#[test]
fn plugin_trial_fits_long_italian_actions() {
    for (form, size) in FORMS {
        let mut f = scene(form, size, false);
        f.l.settings.language = crate::config::Language::Italian;
        f.l.select_plugin(
            &f.ctx,
            nightjar_policy::plugin::Event::Try {
                choice: choice("almanac"),
            },
        );
        demo_page(&mut f, demo::Page::Home);
        let b = f
            .ctx
            .read_response(Id::unique("plugin-cancel"))
            .unwrap()
            .rect;
        let label = tr(nightjar_desktop_config::plugin_text::BACK);
        assert!(
            f.placed
                .iter()
                .any(|(t, r, _)| t == label && b.expand(1.).contains_rect(*r)),
            "{form} {label} {b:?}"
        );
    }
}

#[test]
fn plugin_sizes_leave_room_for_the_focus_ring_and_return_without_a_look() {
    use crate::theme::{plugin as paint, plugin_metrics as sizes, radius, space};
    use nightjar_policy::plugin::{self as p, Form, Options};
    crate::theme::own_palette();
    let steps = [
        space::XS,
        space::S,
        space::M,
        space::L,
        space::XL,
        space::XXL,
        space::XXXL,
    ];
    let own = || {
        assert_eq!(steps.map(sizes::gap), steps);
        assert_eq!(sizes::control_u8(radius::CONTROL), radius::CONTROL);
        assert_eq!(sizes::inset_u8(radius::SMALL), radius::SMALL);
        assert_eq!(sizes::surface_u8(radius::SHEET), radius::SHEET);
        assert_eq!(sizes::cover(12.0), 12.0);
    };
    own();
    let ring =
        crate::ui::design_tokens::FOCUS_GAP_TV + crate::ui::design_tokens::FOCUS_RING_WIDTH_TV;
    for (id, _) in p::BUNDLED {
        for form in [Form::Phone, Form::Tablet, Form::Desktop, Form::Tv] {
            let options = Options {
                form,
                language: "en".into(),
                ..Default::default()
            };
            let look = p::bundled(id).unwrap().resolve("", &options).unwrap();
            paint::set(Some(paint::Prepared::new(&look, None)));
            let gaps = steps.map(sizes::gap);
            assert!(gaps[1] >= ring, "{id}: {gaps:?}");
            assert!(gaps.is_sorted(), "{id}: {gaps:?}");
            assert!(gaps.iter().all(|g| g.fract() == 0.0), "{id}: {gaps:?}");
            // A round control is a pill as high as the stage's buttons, and no more on a tall card.
            let corner = f32::from(sizes::control_u8(radius::CONTROL));
            assert!(corner <= 32.0, "{id}: {corner}");
            assert!(f32::from(sizes::inset_u8(radius::SMALL)) <= corner);
            assert_eq!(paint::control(12.0, 200.0), corner);
            paint::set(None);
            own();
        }
    }
}

#[test]
fn plugin_dialogs_keep_nightjars_faces_gaps_and_corners() {
    use nightjar_policy::plugin::Event;
    let mut f = scene("desktop", [1280., 800.], false);
    demo_page(&mut f, demo::Page::Home);
    let face = |ctx: &egui::Context| {
        let style = ctx.global_style();
        (
            style.text_styles[&egui::TextStyle::Body].family.clone(),
            style.spacing.item_spacing,
            style.visuals.widgets.inactive.corner_radius,
        )
    };
    let own = face(&f.ctx);
    f.l.select_plugin(
        &f.ctx,
        Event::Use {
            choice: choice("ledger"),
        },
    );
    f.settle();
    let look = face(&f.ctx);
    assert_ne!(look.0, own.0, "ledger");
    assert_ne!(look.1, own.1, "ledger");
    assert_ne!(look.2, own.2, "ledger");
    let ctx = f.ctx.clone();
    crate::theme::plugin::original(&ctx, || assert_eq!(face(&ctx), own, "ledger"));
    assert_eq!(face(&ctx), look, "ledger: the page has its look again");

    // Also verify a custom look using rounded font, glow, grid, square covers and panel.
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let file = std::env::temp_dir().canonicalize().unwrap().join(format!(
        "nightjar-custom-{}-{unique}.json",
        std::process::id()
    ));
    std::fs::write(
        &file,
        br##"{ "format": 1, "id": "soft-grid", "version": 1, "name": "Soft Grid", "author": "Test",
          "license": "CC0-1.0", "best": ["phone", "tablet"],
          "summary": "Soft colors, square covers in a grid.",
          "description": "Custom look covering rounded font, glow backdrop, grid library, square covers and panel.",
          "palettes": [{ "id": "lilac", "name": "Lilac",
            "night": { "canvas": "#17142B", "surface": "#231F3E", "control": "#332D57", "selected": "#433B70", "text": "#F8F6FF", "quiet": "#D2CBEC", "accent": "#A996FF" },
            "day":   { "canvas": "#F4F0FF", "surface": "#FFFFFF", "control": "#E7E0FB", "selected": "#DAD0F7", "text": "#231B45", "quiet": "#554B7D", "accent": "#6243E0" } }],
          "shape": { "control": "round", "surface": 32, "cover": 26, "line": 0 },
          "space": "roomy", "type": { "titles": "rounded", "text": "rounded" },
          "background": { "kind": "glow", "to": "#FFE3EC", "toNight": "#3A2350" }, "focus": { "ring": "accent", "grow": 1.04 }, "motion": "calm", "sounds": "wood",
          "home": { "stage": "beside", "picture": "square", "at": "start", "panel": true, "facts": "none", "rows": ["favourites", "library"], "library": "grid", "covers": "square", "names": "under" },
          "game": { "stage": "beside", "picture": "square", "at": "start", "panel": true, "facts": "chips", "blocks": ["about", "stream"] } }"##,
    )
    .unwrap();
    let mut custom = scene("desktop", [1280., 800.], false);
    custom.l.plugins.preview(file.clone());
    demo_page(&mut custom, demo::Page::Home);
    assert_eq!(custom.l.home_layout(), HomeLayout::Grid);
    assert!(custom.l.plugins.background.is_some());
    let custom_look = face(&custom.ctx);
    assert_ne!(custom_look.0, own.0, "custom rounded");
    assert_ne!(custom_look.1, own.1, "custom roomy");
    assert_ne!(custom_look.2, own.2, "custom round");
    let ctx = custom.ctx.clone();
    crate::theme::plugin::original(&ctx, || assert_eq!(face(&ctx), own, "custom"));
    assert_eq!(
        face(&ctx),
        custom_look,
        "custom: the page has its look again"
    );
    demo_page(&mut custom, demo::Page::Game);
    std::fs::remove_file(&file).unwrap();
}

#[test]
fn plugin_missing_saved_look_falls_back_to_own_and_notifies_once() {
    use crate::config::Store;
    use nightjar_desktop_config::plugin_text as words;
    use nightjar_policy::plugin::{Choice, Covers, Stage};
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("nightjar-missing-{}-{unique}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let store = Store::at(dir.clone()).unwrap();
    let missing_name =
        std::env::var("NIGHTJAR_SHOTS_MISSING_NAME").unwrap_or_else(|_| "Retired".to_owned());
    store
        .save_plugin_choice(&Choice {
            id: "retired-look".into(),
            palette: "violet".into(),
            name: missing_name.clone(),
        })
        .unwrap();
    let mut first = scene("desktop", [1280., 800.], false);
    first.l.start_plugins(&store, false, None);
    demo_page(&mut first, demo::Page::Home);
    assert!(first.l.plugins.look.is_none());
    assert!(store.plugin_state().saved.id.is_empty());
    let (message, _) = first.l.toast.as_ref().expect("one-time missing notice");
    assert_eq!(message, &trf(words::MISSING, &[&missing_name]));
    if let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS") {
        let dir = std::path::Path::new(&dir);
        std::fs::create_dir_all(dir).unwrap();
        first.shoot(dir, "missing-en");
        let mut de = scene("desktop", [1280., 800.], false);
        de.l.settings.language = crate::config::Language::German;
        store
            .save_plugin_choice(&Choice {
                id: "retired-look".into(),
                palette: "violet".into(),
                name: missing_name.clone(),
            })
            .unwrap();
        de.l.start_plugins(&store, false, None);
        demo_page(&mut de, demo::Page::Home);
        de.shoot(dir, "missing-de");
    }

    // Next start sees Nightjar's normal look with no repeated notice.
    let mut second = scene("desktop", [1280., 800.], false);
    second.l.start_plugins(&store, false, None);
    demo_page(&mut second, demo::Page::Home);
    assert!(second.l.plugins.look.is_none());
    assert!(second.l.toast.is_none());

    // A saved Showcase from a beta opens cleanly as the released Showcase.
    store
        .save_plugin_choice(&Choice {
            id: "showcase".into(),
            palette: "amber".into(),
            name: "Showcase".into(),
        })
        .unwrap();
    let mut showcase = scene("tv", [960., 540.], false);
    showcase.l.start_plugins(&store, false, None);
    demo_page(&mut showcase, demo::Page::Home);
    let look = showcase
        .l
        .plugins
        .look
        .as_deref()
        .expect("released showcase");
    assert_eq!(look.choice.id, "showcase");
    assert_eq!(look.parts.home.stage, Stage::Center);
    assert_eq!(look.parts.home.covers, Covers::Wide);
    assert!(showcase.l.toast.is_none());
    std::fs::remove_dir_all(dir).unwrap();
}
