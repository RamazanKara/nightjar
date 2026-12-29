//! Pictures of the pages with something to try on them (Controller, Mouse & keyboard, the presets and
//! the pacing choices) for a review by eye, on a desktop, a phone and a TV.

use super::*;
use crate::config::{Language, Theme};

const DESK: Vec2 = vec2(1280., 1400.);
const PHONE: Vec2 = vec2(412., 1700.);
const TV: Vec2 = vec2(1920., 1080.);

/// Gives `f` the letters of `language`, which a computer takes from its own fonts.
fn fonts_for(f: &Frames, language: Language) -> bool {
    if language != Language::Japanese {
        return true;
    }
    let Some(path) = std::env::var_os("NIGHTJAR_SHOTS_JA_FONT") else {
        return false;
    };
    let font = egui::FontData::from_owned(std::fs::read(path).unwrap());
    f.ctx
        .data_mut(|d| d.insert_temp(crate::theme::fonts_key(), crate::strings::Lang::Ja));
    f.ctx
        .set_fonts(crate::theme::definitions(crate::theme::SystemFonts {
            regular: Some(font.clone()),
            semibold: Some(font),
            ..Default::default()
        }));
    true
}

fn page(
    section: &'static str,
    brand: crate::pads_view::PadBrand,
    theme: Theme,
    contrast: bool,
    language: Language,
    size: Vec2,
) -> Option<Frames> {
    let mut f = Frames::new(record("Living Room PC", true, false), Reach::Online);
    f.shots = true;
    f.size = size;
    if size == TV {
        (f.l.tv, f.l.apple_tv) = (true, true);
        f.l.input_source = crate::input_source::InputSource::Remote;
    }
    let s = &mut f.l.settings;
    (s.ui_zoom, s.theme, s.high_contrast, s.language) = (100, theme, contrast, language);
    (s.deadzone, s.stick_outer_deadzone, s.trigger_deadzone) = (5, 4, 6);
    f.pads.pads.push(crate::pads_view::PadEntry {
        index: 0,
        key: "pad".into(),
        name: match brand {
            crate::pads_view::PadBrand::PlayStation => "DualSense",
            _ => "Xbox Controller",
        }
        .into(),
        brand,
        // A stick that rests 9 % off its middle.
        read_raw: Some(Arc::new(|| (0, [2900, -1000, 0, 0, 0, 0]))),
    });
    if !fonts_for(&f, language) {
        return None;
    }
    f.l.go(Screen::Settings);
    f.settle();
    f.l.open_settings_section(section);
    for _ in 0..6 {
        f.settle();
    }
    Some(f)
}

type Look = (&'static str, Theme, bool, Language);

/// Where the pictures go, and the looks each is taken in: every theme, and the three languages whose
/// words are the shortest, the longest and the tallest.
fn looks() -> Option<(std::path::PathBuf, [Look; 5])> {
    let dir = std::path::PathBuf::from(std::env::var_os("NIGHTJAR_SHOTS")?);
    std::fs::create_dir_all(&dir).unwrap();
    let (en, de, ja) = (Language::English, Language::German, Language::Japanese);
    Some((
        dir,
        [
            ("night-en", Theme::Dark, false, en),
            ("day-de", Theme::Light, false, de),
            ("night-ja", Theme::Dark, false, ja),
            ("contrast-en", Theme::Dark, true, en),
            ("oled-de", Theme::Oled, false, de),
        ],
    ))
}

fn pages(device: &str, size: Vec2) {
    use crate::pads_view::PadBrand::{PlayStation, Xbox};
    let Some((dir, looks)) = looks() else {
        return;
    };
    for (look, theme, contrast, language) in looks {
        for (name, section, brand) in [
            ("controller", "Controller", PlayStation),
            ("controller-xbox", "Controller", Xbox),
            ("mouse", "Mouse & keyboard", Xbox),
            ("presets", "Video", Xbox),
            ("pacing", "Display & image", Xbox),
            ("quick", "Quick settings", Xbox),
        ] {
            let Some(f) = page(section, brand, theme, contrast, language, size) else {
                continue;
            };
            f.shoot(&dir, &format!("{device}-{name}-{look}"));
            crate::theme::own_palette();
        }
    }
}

/// The page with each part of the controller chosen, the wheel and the stick's curve open, a preset
/// compared and one applied.
fn choices(device: &str, size: Vec2) {
    use crate::pads_view::PadBrand::{PlayStation, Xbox};
    use crate::ui::controller_studio::Part;
    let Some((dir, looks)) = looks() else {
        return;
    };
    for (look, theme, contrast, language) in looks {
        for part in Part::ALL {
            let brand = if part == Part::Paddles {
                Xbox
            } else {
                PlayStation
            };
            let Some(mut f) = page("Controller", brand, theme, contrast, language, size) else {
                continue;
            };
            f.l.settings_view.studio.part = part;
            let id = egui::Id::unique(part.key());
            f.ctx.memory_mut(|m| m.request_focus(id));
            for _ in 0..4 {
                f.settle();
            }
            f.time += 2.0;
            f.settle();
            let part = part.key().trim_start_matches("controller-part-");
            f.shoot(&dir, &format!("{device}-part-{part}-{look}"));
            crate::theme::own_palette();
        }
        for (name, part, focus) in [
            (
                "wheel",
                Part::Shortcuts,
                egui::Id::unique(("wheel-place", 4)),
            ),
            ("curve", Part::Sticks, egui::Id::unique(Part::Sticks.key())),
        ] {
            let Some(mut f) = page("Controller", PlayStation, theme, contrast, language, size)
            else {
                continue;
            };
            f.l.settings.gamepad_radial_wheel = true;
            f.l.settings_view.studio.part = part;
            f.l.settings_view.studio.curve = true;
            f.settle();
            f.ctx.memory_mut(|m| m.request_focus(focus));
            for _ in 0..4 {
                f.settle();
            }
            if part == Part::Shortcuts {
                // All of the wheel is in sight now; on its left the longest name in many languages.
                let left = egui::Id::unique(("wheel-place", 6));
                f.ctx.memory_mut(|m| m.request_focus(left));
                f.settle();
            }
            f.shoot(&dir, &format!("{device}-{name}-{look}"));
            crate::theme::own_palette();
        }
        let Some(mut f) = page("Video", Xbox, theme, contrast, language, size) else {
            continue;
        };
        f.l.input_source = crate::input_source::InputSource::Remote;
        let card = egui::Id::unique("preset-battery-saver");
        f.ctx.memory_mut(|m| m.request_focus(card));
        f.settle();
        f.press(Key::Enter);
        f.shoot(&dir, &format!("{device}-preset-compared-{look}"));
        f.press(Key::Enter);
        f.shoot(&dir, &format!("{device}-preset-applied-{look}"));
        crate::theme::own_palette();
    }
}

/// `NIGHTJAR_SHOTS=<dir>` with `--run-ignored only -E 'test(interactive_shots)'`, and
/// `NIGHTJAR_SHOTS_JA_FONT=<font>` for the Japanese ones.
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn desk_pages() {
    pages("desk", DESK);
}

#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn phone_pages() {
    pages("phone", PHONE);
}

#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn tv_pages() {
    pages("tv", TV);
}

#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn desk_choices() {
    choices("desk", DESK);
}

#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn phone_choices() {
    choices("phone", PHONE);
}

#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn tv_choices() {
    choices("tv", TV);
}
