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
#[ignore = "writes PNGs with the built-in look"]
fn compare_original_look() {
    let dir = std::path::PathBuf::from(std::env::var_os("NIGHTJAR_SHOTS").unwrap());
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
    f.press(Key::Escape);
    assert!(f.l.trial_active());
    assert!(f.ctx.memory(|m| m.has_focus(Id::unique("plugin-confirm"))));
    f.press(Key::Escape);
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
