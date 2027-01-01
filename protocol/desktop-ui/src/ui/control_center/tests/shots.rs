//! Screenshots of the Control Center over a bright and a dark game, for a look at them:
//! `NIGHTJAR_SHOTS=<dir> cargo test -p nightjar-desktop-ui --lib control_center_screenshots -- --ignored`.
//! `NIGHTJAR_SHOTS_ONLY` takes part of a name, `NIGHTJAR_SHOTS_JA_FONT` a font for the Japanese ones.

use super::*;
use crate::strings::Lang;

/// Loads `NIGHTJAR_SHOTS_JA_FONT`: headless rendering has no OS font loader.
fn japanese_font(ctx: &Context) {
    let Some(path) = std::env::var_os("NIGHTJAR_SHOTS_JA_FONT") else {
        return;
    };
    let face = egui::FontData::from_owned(std::fs::read(path).unwrap());
    theme::fonts_for(ctx, Lang::En);
    ctx.data_mut(|d| d.insert_temp(theme::fonts_key(), Lang::Ja));
    ctx.set_fonts(theme::definitions(theme::SystemFonts {
        regular: Some(face.clone()),
        semibold: Some(face),
        ..Default::default()
    }));
}

/// Where and how a screenshot is taken.
#[derive(Clone, Copy)]
struct Place {
    size: (f32, f32, f32),
    form: FormFactor,
    input: InputSource,
}

const PAD: InputSource = InputSource::Pad(glyphs::Style::Xbox);

const fn place(size: (f32, f32, f32), form: FormFactor, input: InputSource) -> Place {
    Place { size, form, input }
}

const DESK: Place = place(
    (1920.0, 1080.0, 1.0),
    FormFactor::Desktop,
    InputSource::Keyboard,
);
const DECK: Place = place((1280.0, 800.0, 1.0), FormFactor::Desktop, PAD);
const COMPACT: Place = place((720.0, 480.0, 1.5), FormFactor::Desktop, PAD);
const TV: Place = place((960.0, 540.0, 2.0), FormFactor::Tv, InputSource::Remote);
const TV_4K: Place = place((960.0, 540.0, 4.0), FormFactor::Tv, PAD);
const PHONE: Place = place((393.0, 852.0, 2.0), FormFactor::Phone, InputSource::None);
const PHONE_ON_SIDE: Place = place((852.0, 393.0, 2.0), FormFactor::Phone, InputSource::None);

fn shoot(
    dir: &std::path::Path,
    name: &str,
    place: Place,
    look: Look,
    bright: bool,
    set: impl FnOnce(&mut Demo, &Context),
) {
    let only = std::env::var("NIGHTJAR_SHOTS_ONLY").ok();
    if only.is_some_and(|only| !name.contains(&only)) {
        return;
    }
    theme::own_look(look);
    let ctx = Context::default();
    theme::apply(&ctx);
    theme::set_over_video(&ctx, true);
    let art = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../app/src/debug/assets/demo/art/3.jpg");
    let art = image::load_from_memory(&std::fs::read(art).expect("the demo cover"))
        .expect("a JPEG")
        .to_rgba8();
    let mut pixels = egui::ColorImage::from_rgba_unmultiplied(
        [art.width() as usize, art.height() as usize],
        &art,
    );
    for pixel in &mut pixels.pixels {
        let lift = |c: u8| {
            if bright {
                150 + (u16::from(c) * 105 / 255) as u8
            } else {
                (u16::from(c) * 70 / 255) as u8
            }
        };
        *pixel = Color32::from_rgb(lift(pixel.r()), lift(pixel.g()), lift(pixel.b()));
    }
    let video = crate::shot::behind(&ctx)
        .unwrap_or_else(|| ctx.load_texture("video", pixels, egui::TextureOptions::LINEAR));
    let mut demo = Demo::new().full(Lang::En);
    (demo.size, demo.ppp) = (vec2(place.size.0, place.size.1), place.size.2);
    (demo.form, demo.input) = (place.form, place.input);
    demo.vitals.battery = (place.form == FormFactor::Phone || place.input == PAD).then_some(76);
    demo.vitals.pad_battery = (place.form == FormFactor::Phone).then_some(64);
    demo.video = Some((video.id(), Color32::WHITE));
    set(&mut demo, &ctx);
    if demo.lang == Some(Lang::Ja) {
        japanese_font(&ctx);
    }
    demo.settle(&ctx);
    paint(&ctx, &mut demo).save(&dir.join(format!("{name}.png")));
    crate::ui::tests::usb_devices_tests::write_edges(&ctx, &dir.join(format!("{name}.edges.txt")));
    theme::own_palette();
}

#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn control_center_screenshots() {
    use Lang::{De, En, Ja};
    use Look::{HighContrast, Night};
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("the folder for the screenshots");
    let japanese = std::env::var_os("NIGHTJAR_SHOTS_JA_FONT").is_some();
    let langs = |all: &[Lang]| -> Vec<Lang> {
        let all = all.iter().copied();
        all.filter(|lang| *lang != Ja || japanese).collect()
    };
    let tag = |lang: Lang| match lang {
        En => "en",
        De => "de",
        _ => "ja",
    };
    // The row, the tuning line, More and the question, wherever they are laid out in another way.
    for (at, place, look, bright, all) in [
        ("desktop", DESK, Night, true, &[En][..]),
        ("desktop-dark", DESK, Night, false, &[De]),
        ("handheld", DECK, Night, true, &[En, Ja]),
        ("compact", COMPACT, Night, true, &[En, De]),
        ("tv", TV, Night, true, &[En, De, Ja]),
        ("tv-4k", TV_4K, Night, false, &[En]),
        ("tv-contrast", TV, HighContrast, true, &[De]),
        ("contrast", DECK, HighContrast, true, &[En]),
        ("phone", PHONE, Night, true, &[En, De]),
        ("phone-side", PHONE_ON_SIDE, Night, true, &[En, De]),
    ] {
        for lang in langs(all) {
            for view in ["row", "tune", "more", "question"] {
                let name = format!("{at}-{}-{view}", tag(lang));
                shoot(&dir, &name, place, look, bright, |demo, ctx| {
                    demo.lang = Some(lang);
                    match view {
                        "tune" => demo.state.go(ctx, View::Tune),
                        "more" => demo.state.go(ctx, View::More),
                        "question" => demo.asked = Some(Page::Confirm(HostExit::QuitApp)),
                        _ => {}
                    }
                });
            }
        }
    }
    // The PC's desktop: Leave is the one way out, beside a game's two.
    for (at, place) in [("desktop", DESK), ("tv", TV), ("phone", PHONE)] {
        for leaving in [Leaving::Game, Leaving::Desktop] {
            for asked in [false, true] {
                let view = if asked { "question" } else { "row" };
                let name = format!("leaving-{at}-{leaving:?}-{view}").to_lowercase();
                shoot(&dir, &name, place, Night, true, |demo, _| {
                    demo.leaving = leaving;
                    demo.asked = asked.then_some(Page::ConfirmDisconnect);
                });
            }
        }
    }
    // Opened from the round button over the stream.
    for (at, place) in [("desktop", DESK), ("handheld", DECK), ("compact", COMPACT)] {
        for (side, norm) in [
            ("right", (1.0, 0.18)),
            ("left", (0.0, 0.5)),
            ("low", (1.0, 1.0)),
        ] {
            for view in ["row", "tune", "more", "picture", "question", "trouble"] {
                let name = format!("button-{at}-{side}-{view}");
                shoot(&dir, &name, place, Night, true, |demo, ctx| {
                    demo.leaving = Leaving::Desktop;
                    let orb = crate::ui::stream_hud::FloatingOrbState {
                        norm_x: norm.0,
                        norm_y: norm.1,
                        ..Default::default()
                    };
                    let window = Rect::from_min_size(egui::Pos2::ZERO, demo.size);
                    demo.state.drop_from(orb.rect_in(window));
                    match view {
                        "tune" => demo.state.go(ctx, View::Tune),
                        "more" => demo.state.go(ctx, View::More),
                        "picture" => demo.on(ctx, Module::Picture),
                        "question" => demo.asked = Some(Page::ConfirmDisconnect),
                        "trouble" => {
                            demo.vitals.health = Health::Poor;
                            demo.vitals.can_ease = true;
                            demo.notice = Some("The controller’s battery is low.");
                        }
                        _ => {}
                    }
                });
            }
        }
    }
    // What a stream in trouble adds.
    for (at, place, lang) in [
        ("handheld", DECK, En),
        ("tv", TV, De),
        ("phone", PHONE, De),
        ("phone-side", PHONE_ON_SIDE, En),
    ] {
        for view in [View::Row, View::Tune] {
            let name = format!("struggling-{at}-{view:?}").to_lowercase();
            shoot(&dir, &name, place, Night, true, |demo, ctx| {
                demo.lang = Some(lang);
                demo.vitals.health = Health::Poor;
                demo.vitals.can_ease = true;
                demo.notice = Some(
                    "The game started at 1920 × 1080: the PC could not switch its display to 2560 × 1440.",
                );
                demo.state.go(ctx, view);
            });
        }
    }
    for (setting, id) in [(1, "scaling"), (2, "frames")] {
        let name = format!("tune-{id}");
        shoot(&dir, &name, DECK, Night, true, |demo, ctx| {
            demo.state.go(ctx, View::Tune);
            demo.state.setting = setting;
        });
    }
    for (at, place) in [("desktop", DECK), ("tv", TV)] {
        let name = format!("sides-{at}");
        shoot(&dir, &name, place, Night, true, |demo, _| {
            demo.available.split_screen = true;
            show_side(demo, Side::Second);
        });
    }
    // Every module's page.
    for (at, place, look, lang) in [
        ("handheld", DECK, Night, En),
        ("tv", TV, Night, De),
        ("compact", COMPACT, HighContrast, Ja),
    ] {
        if lang == Ja && !japanese {
            continue;
        }
        for tab in Module::ALL {
            let name = format!("page-{at}-{}", tab.key());
            shoot(&dir, &name, place, look, true, |demo, ctx| {
                demo.lang = Some(lang);
                demo.bitrate_row = Some("The next stream starts with 60 Mbps");
                demo.audio_surround_row = true;
                demo.available.party_audio = true;
                demo.available.split_screen = tab == Module::Split;
                demo.guests = sample_guests();
                demo.on(ctx, tab);
            });
        }
    }
    shoot(&dir, "sub-page", DECK, Night, true, |demo, ctx| {
        demo.on(ctx, Module::Pc);
        demo.sub_page = Some("Shortcuts");
    });
}

/// The list that says who is Player 1, with the focus on the second line.
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn player_screenshots() {
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("the folder for the screenshots");
    const FOLD_OPEN: Place = place((786.0, 884.0, 2.0), FormFactor::Phone, InputSource::None);
    for (at, place) in [
        ("desktop", DESK),
        ("handheld", DECK),
        ("tv", TV),
        ("phone", PHONE),
        ("phone-side", PHONE_ON_SIDE),
        ("fold-open", FOLD_OPEN),
    ] {
        let name = format!("center-players-{at}");
        shoot(&dir, &name, place, Look::Night, true, |demo, ctx| {
            demo.players = crate::pads_view::player_rows([
                (1, 0, "DualSense Wireless Controller".to_owned()),
                (2, 1, "Xbox Wireless Controller".to_owned()),
                (3, 2, "Pro Controller".to_owned()),
            ]);
            demo.on(ctx, Module::Controller);
            demo.settle(ctx);
            if place.input != InputSource::None {
                let second = crate::ui::players::line_id(1);
                ctx.memory_mut(|m| m.request_focus(second));
            }
        });
    }
}

/// The page "USB devices" during a stream, the question over it, and the notice of a device on the PC.
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn usb_screenshots() {
    use Lang::{De, En};
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("the folder for the screenshots");
    for (at, place) in [
        ("desk", DESK),
        ("deck", DECK),
        ("compact", COMPACT),
        ("tv", TV),
    ] {
        for lang in [En, De] {
            for page in ["center", "question", "notice"] {
                let name = format!("usb-{page}-{at}-{}", if lang == En { "en" } else { "de" });
                shoot(
                    &dir,
                    &name,
                    place,
                    Look::Night,
                    page != "center",
                    |demo, ctx| {
                        demo.lang = Some(lang);
                        crate::strings::with_lang(lang, || match page {
                            "center" => {
                                demo.usb_list = crate::ui::usb_devices::demo_playing();
                                demo.on(ctx, Module::Controller);
                                demo.sub_page = Some(tr("USB devices"));
                            }
                            "question" => demo.usb_question = true,
                            _ => {
                                demo.toast = Some(crate::strings::trf(
                                    "{} is on the PC",
                                    &[&"Logitech G29"],
                                ));
                            }
                        });
                    },
                );
            }
        }
    }
}

#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn favorite_screenshots() {
    let dir = std::path::PathBuf::from(std::env::var_os("NIGHTJAR_SHOTS").unwrap());
    for (at, device) in [
        (
            "720p",
            place(
                (1280.0, 720.0, 1.0),
                FormFactor::Desktop,
                InputSource::Keyboard,
            ),
        ),
        ("4k", place((1920.0, 1080.0, 2.0), FormFactor::Desktop, PAD)),
        ("tv", TV),
        ("phone", PHONE),
        ("landscape", PHONE_ON_SIDE),
    ] {
        for view in ["default", "custom", "compact", "editor"] {
            shoot(
                &dir,
                &format!("{at}-{view}"),
                device,
                Look::Night,
                true,
                |demo, ctx| {
                    if view != "default" {
                        let layout = if view == "compact" { "compact" } else { "row" };
                        demo.favorites = format!(
                            "{layout}:clipboard_receive,controller_mouse,screenshot,microphone,overlay"
                        );
                    }
                    if view == "editor" {
                        demo.on(ctx, Module::Quick);
                        demo.editing_favorites = true;
                    }
                },
            );
        }
    }
}

#[test]
#[ignore = "software Control Center over a game with light and dark launcher choices"]
fn plugin_control_center_pictures() {
    use nightjar_policy::plugin::{self as p, Options};
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    let dir = dir.join("controls");
    std::fs::create_dir_all(&dir).unwrap();
    for (id, _) in p::BUNDLED {
        for day in [false, true] {
            let mode = if day { "day" } else { "night" };
            for (page, module) in [("notice", Module::Quick), ("choices", Module::Picture)] {
                let name = format!("{id}-{mode}-{page}");
                shoot(
                    &dir,
                    &name,
                    DECK,
                    if day { Look::Day } else { Look::Night },
                    true,
                    |demo, ctx| {
                        let file = p::bundled(id).unwrap();
                        let night = file.resolve("", &Options::default()).unwrap();
                        let chosen = file
                            .resolve(
                                "",
                                &Options {
                                    day,
                                    ..Options::default()
                                },
                            )
                            .unwrap();
                        theme::set_over_video(ctx, false);
                        theme::plugin::set(Some(theme::plugin::Prepared::new(
                            &chosen,
                            night.colors,
                        )));
                        theme::set_over_video(ctx, true);
                        ctx.set_fonts(theme::definitions(theme::SystemFonts::default()));
                        demo.vitals.health = Health::Poor;
                        demo.notice = Some("The PC could not change the display size.");
                        demo.on(ctx, module);
                    },
                );
            }
        }
    }
}
