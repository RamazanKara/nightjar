//! Software comparison of the launcher as shipped, and with an alternate look.

use super::*;
use crate::config::Theme;

const FORMS: [(&str, [f32; 2]); 4] = [
    ("phone", [412., 915.]),
    ("tablet", [1024., 768.]),
    ("desktop", [1280., 800.]),
    ("tv", [960., 540.]),
];

fn scene(form: &str, size: [f32; 2], day: bool) -> Frames {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut l = launcher(true, false);
    let mut hosts = Hosts::without_discovery(demo::records(), Arc::new(|| {}));
    demo::fill(&mut hosts, &mut l, &ctx);
    l.tv = form == "tv";
    l.ios = matches!(form, "phone" | "tablet");
    l.settings.theme = if day { Theme::Light } else { Theme::Dark };
    l.auto_zoom = Some(100);
    let mut f = Frames::over(ctx, l, hosts);
    f.size = size.into();
    f.shots = true;
    f
}

#[test]
#[ignore = "compare the original launcher pictures with the unmodified demo fixture"]
fn compare_original_look() {
    let dir = std::path::PathBuf::from(std::env::var_os("NIGHTJAR_SHOTS").unwrap()).join("after");
    std::fs::create_dir_all(&dir).unwrap();
    for (form, size) in FORMS {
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
    f.settle();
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
    pad_press(&mut f, Key::ArrowDown);
    assert!(f.l.trial_active());
    assert!(f.ctx.memory(|m| m.has_focus(Id::unique("plugin-confirm"))));
    pad_press(&mut f, Key::ArrowUp);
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
            choice: choice("pebble"),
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
    drop(first());
    assert!(store.plugin_state().guard.started_ms.is_some());
    drop(first());
    assert_eq!(store.plugin_state().guard.failures, 1);
    let mut restored = first();
    assert!(store.plugin_state().saved.id.is_empty());
    restored.settle();
    assert!(restored.l.plugins.look.is_none());
    std::fs::remove_dir_all(dir).unwrap();
}
