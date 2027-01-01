//! Malformed files, colors, layout bounds and a fake launcher clock.

use super::*;
use serde_json::{Value, json};

#[test]
fn calm_is_the_default_and_older_sound_choices_survive() {
    assert_eq!(Parts::default().sounds, Sounds::Calm);
    for name in ["calm", "facet", "glass", "wood", "arcade"] {
        let parts: Parts = serde_json::from_value(json!({"sounds": name})).unwrap();
        assert_eq!(json!(parts.sounds), name);
    }
}

fn random(seed: &mut u32) -> u32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    *seed
}

#[test]
fn rejects_or_bounds_arbitrary_bytes_and_damaged_files() {
    let source = BUNDLED[0].1;
    let mut seed = 17;
    for i in 0..4000 {
        let n = random(&mut seed) as usize % (MAX_BYTES + 64);
        let mut bytes = if i % 2 == 0 {
            source.to_vec()
        } else {
            vec![0; n]
        };
        if i % 2 == 0 {
            let j = random(&mut seed) as usize % bytes.len();
            bytes[j] = random(&mut seed) as u8;
        } else {
            for b in &mut bytes {
                *b = random(&mut seed) as u8;
            }
        }
        if let Ok(p) = read(&bytes) {
            assert!(bytes.len() <= MAX_BYTES);
            assert!((1..=MAX_PALETTES).contains(&p.palettes.len()));
            let _ = p.resolve("", &Options::default());
        }
    }
    assert_eq!(read(&vec![0; MAX_BYTES + 1]).unwrap_err(), Reason::TooLarge);
    assert!(read("[".repeat(MAX_BYTES).as_bytes()).is_err());
    let mut file: Value = serde_json::from_slice(source).unwrap();
    for (field, bad) in [
        ("id", json!("own")),
        ("id", json!("../x")),
        ("id", json!("A")),
        ("description", json!("https://example.com")),
        ("author", json!("<b>")),
        ("name", json!("x".repeat(33))),
        ("license", json!("other")),
        ("palettes", json!([])),
        ("palettes", json!(vec![file["palettes"][0].clone(); 7])),
        ("focus", json!({"grow":1.061})),
    ] {
        let old = file[field].take();
        file[field] = bad;
        assert!(read(file.to_string().as_bytes()).is_err(), "{field}");
        file[field] = old;
    }
    file["needs"] = json!(PARTS + 1);
    assert_eq!(
        read(file.to_string().as_bytes())
            .unwrap()
            .resolve("", &Options::default())
            .unwrap_err(),
        Reason::Needs
    );
}

fn contrast(a: Rgb, b: Rgb) -> f64 {
    let luma = |Rgb(rgb): Rgb| {
        let [r, g, b] = [16, 8, 0].map(|shift: u32| {
            let x = f64::from(rgb >> shift & 255) / 255.;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    (luma(a).max(luma(b)) + 0.05) / (luma(a).min(luma(b)) + 0.05)
}

fn painted(ground: Rgb, ink: Rgb, alpha: u8) -> Rgb {
    let fraction = f64::from(alpha) / 255.;
    let [r, g, b] = [16, 8, 0].map(|shift: u32| {
        let from = f64::from((ground.0 >> shift) & 255);
        let to = f64::from((ink.0 >> shift) & 255);
        (from + (to - from) * fraction).round() as u32
    });
    Rgb((r << 16) | (g << 8) | b)
}

#[test]
fn high_score_keeps_the_pink_grid_at_both_painted_opacities() {
    let plugin = bundled("high-score").unwrap();
    for palette in &plugin.palettes {
        let l = plugin.resolve(&palette.id, &Options::default()).unwrap();
        let bg = l.parts.background;
        assert_eq!(bg.ink, Some(Rgb(0xff3fa4)));
        let colors = l.colors.unwrap();
        for alpha in [0x2b, 0x22] {
            let floor = painted(bg.to_night.unwrap(), bg.ink.unwrap(), alpha);
            assert!(contrast(colors.text, floor) > 10.);
            assert!(contrast(colors.quiet, floor) > 4.5);
        }
    }
}

#[test]
fn random_sevens_end_readable_on_all_supported_pairs() {
    let mut seed = 7;
    for i in 0..6000 {
        let mut next = || Rgb(random(&mut seed) & 0xffffff);
        let s = Swatch {
            canvas: next(),
            surface: next(),
            control: next(),
            selected: next(),
            text: next(),
            quiet: next(),
            accent: next(),
        };
        let day = i % 2 == 0;
        let ring = if i % 4 < 2 { Ring::Accent } else { Ring::Text };
        let mut bg = Backdrop {
            kind: Background::Floor,
            to: Some(next()),
            to_night: Some(next()),
            ink: Some(next()),
        };
        let c = colors::derive(s, day, ring, &mut bg, &mut Vec::new());
        assert_eq!(bg.to, bg.to_night);
        for g in [
            c.canvas,
            c.surface,
            c.control,
            c.selected,
            bg.to.unwrap(),
            painted(bg.to.unwrap(), bg.ink.unwrap(), 0x2b),
            painted(c.canvas, bg.ink.unwrap(), 0x2b),
            painted(bg.to.unwrap(), bg.ink.unwrap(), 0x22),
            painted(c.canvas, bg.ink.unwrap(), 0x22),
        ] {
            assert!(if day {
                contrast(g, Rgb(0)) >= 13.5
            } else {
                contrast(g, Rgb(0xffffff)) >= 10.
            });
            assert!(contrast(c.text, g) >= 7.);
            assert!(contrast(c.ring, g) >= 3.);
            for ink in [c.quiet, c.ok, c.danger, c.accent_ink] {
                assert!(contrast(ink, g) >= 4.5);
            }
        }
        for g in [c.accent_soft, c.danger_soft] {
            assert!(contrast(c.text, g) >= 4.5);
            assert!(contrast(c.quiet, g) >= 4.5);
            assert!(contrast(c.accent_ink, g) >= 4.5);
        }
        for g in [c.canvas, c.surface, c.control] {
            assert!(contrast(c.faint, g) >= 4.5);
        }
        for g in [c.canvas, c.surface] {
            assert!(contrast(c.accent, g) >= 3.);
        }
        assert!(contrast(c.on_accent, c.accent) >= 4.5);
        assert!(contrast(c.accent_ink, c.accent_soft) >= 4.5);
        assert!(contrast(c.danger, c.danger_soft) >= 4.5);
    }
}

#[test]
fn all_looks_preserve_sizes_and_player_overrides() {
    for &(id, _) in BUNDLED {
        let plugin = bundled(id).unwrap();
        for palette in &plugin.palettes {
            for form in [Form::Phone, Form::Tablet, Form::Desktop, Form::Tv] {
                for day in [true, false] {
                    let mut o = Options {
                        form,
                        day,
                        ..Default::default()
                    };
                    let l = plugin.resolve(&palette.id, &o).unwrap();
                    assert_eq!(l.day, day && palette.day.is_some());
                    assert!(l.corrections.is_empty(), "{id} {l:?}");
                    assert!(
                        l.control_min >= 48
                            && l.row_height >= 48
                            && l.bar_min >= if form == Form::Tv { 40 } else { 48 }
                    );
                    o.high_contrast = true;
                    o.reduced_motion = true;
                    o.language = "ja".into();
                    o.library = Some(Library::Rows);
                    o.muted = true;
                    let a = plugin.resolve(&palette.id, &o).unwrap();
                    assert!(a.colors.is_none() && a.muted);
                    assert_eq!(a.parts.home.library, Library::Rows);
                    assert_eq!(a.parts.faces.titles, Face::System);
                    assert_eq!(a.parts.faces.text, Face::System);
                    assert_eq!(a.parts.motion, Motion::None);
                    o.high_contrast = false;
                    o.oled = true;
                    let oled = plugin.resolve(&palette.id, &o).unwrap();
                    assert_eq!(oled.colors.unwrap().canvas, Rgb(0));
                    assert_eq!(oled.parts.background.kind, Background::Plain);
                }
            }
        }
    }
}

fn choice() -> Choice {
    Choice {
        id: "showcase".into(),
        ..Default::default()
    }
}
#[test]
fn trial_only_expires_after_idle_and_never_survives_start() {
    let mut s = State::default();
    let preview = Event::Try { choice: choice() };
    s.apply(preview.clone(), 1, false);
    s.apply(Event::Input, 30_000, false);
    s.apply(Event::Tick, 59_999, false);
    assert_eq!(s.active().id, "showcase");
    s.apply(Event::Tick, 60_000, false);
    assert!(s.trial.is_none() && s.saved.id.is_empty());
    s.apply(preview.clone(), 61_000, true);
    s.apply(Event::Tick, 101_000, true);
    assert!(s.trial.is_some());
    s.apply(Event::Start, 0, true);
    assert!(s.trial.is_none() && s.saved.id.is_empty());
    s.apply(preview.clone(), 1, false);
    s.apply(Event::Back, 2, false);
    assert!(s.active().id.is_empty());
    s.apply(preview, 3, false);
    s.apply(Event::Keep, 4, false);
    assert_eq!(s.saved.id, "showcase");
    assert_eq!(s.saved.palette, "ruby");
    s.apply(Event::Own, 5, false);
    assert!(s.active().id.is_empty());
}

#[test]
fn two_crashes_even_before_the_first_picture_but_not_clean_exits() {
    let mut s = State {
        saved: choice(),
        ..Default::default()
    };
    s.apply(Event::Start, 10, false);
    assert_eq!(s.guard.started_ms, Some(10));
    s.apply(Event::Healthy, 60_009, false);
    assert!(s.guard.started_ms.is_some());
    s.apply(Event::Healthy, 60_010, false);
    assert!(s.guard.started_ms.is_none());
    s.apply(Event::Start, 1, false);
    s.apply(Event::Exit, 2, false);
    assert!(s.apply(Event::Start, 3, false).is_none());
    assert!(s.apply(Event::Start, 4, false).is_none());
    assert_eq!(
        s.apply(Event::Start, 5, false).unwrap().reason,
        Reason::Crashes
    );
    assert!(s.apply(Event::Start, 6, false).is_none());
    assert!(s.saved.id.is_empty());
    s.saved.id = "removed".into();
    assert_eq!(
        s.apply(Event::Start, 7, false).unwrap().reason,
        Reason::Missing
    );
    assert!(s.apply(Event::Start, 8, false).is_none());
    assert!(s.saved.id.is_empty());
}

#[test]
fn two_crashes_after_returning_from_home_disable_the_look() {
    let mut s = State {
        saved: choice(),
        ..State::default()
    };
    for failures in 0..2 {
        assert!(s.apply(Event::Start, 0, false).is_none());
        assert_eq!(s.guard.failures, failures);
        s.apply(Event::Exit, 5_000, false);
        assert!(s.guard.started_ms.is_none());
        assert!(s.apply(Event::Start, 10_000, false).is_none());
        // Crash immediately on return, restoring only the on-disk fields.
        s = serde_json::from_value(json!({"saved": s.saved, "guard":s.guard})).unwrap();
    }
    assert_eq!(
        s.apply(Event::Start, 0, false).unwrap().reason,
        Reason::Crashes
    );
    assert!(s.saved.id.is_empty());
}

#[test]
fn healthy_or_a_new_choice_forgives_an_earlier_crash() {
    let mut s = State {
        saved: choice(),
        ..State::default()
    };
    for reset in [
        Event::Healthy,
        Event::Use {
            choice: Choice {
                id: "ledger".into(),
                ..Choice::default()
            },
        },
        Event::Own,
    ] {
        assert!(s.apply(Event::Start, 0, false).is_none());
        assert!(s.apply(Event::Start, 10, false).is_none());
        assert_eq!(s.guard.failures, 1);
        assert!(
            s.apply(
                Event::Use {
                    choice: s.saved.clone()
                },
                500,
                false
            )
            .is_none()
        );
        assert_eq!(s.guard.failures, 1);
        assert!(s.apply(reset, 60_010, false).is_none());
        assert_eq!(s.guard.failures, 0);
        s.apply(Event::Exit, 61_000, false);
    }
}

#[test]
fn home_button_is_neutral_but_crashes_preparing_stream_controls_count() {
    let mut s = State {
        saved: choice(),
        ..State::default()
    };
    for _ in 0..10 {
        assert!(s.apply(Event::Start, 0, false).is_none());
        s.apply(Event::Exit, 9_000, false);
        s = serde_json::from_value(json!({"saved": s.saved, "guard":s.guard})).unwrap();
    }
    assert!(s.apply(Event::Start, 0, false).is_none());
    assert_eq!(s.active().id, "showcase");
    // Exit comes after the stream controls are ready. Neither attempt got that far.
    assert!(s.apply(Event::Start, 0, false).is_none());
    assert_eq!(
        s.apply(Event::Start, 0, false).unwrap().reason,
        Reason::Crashes
    );
    assert!(s.active().id.is_empty());
}

#[test]
fn future_parts_do_not_hide_a_card_or_the_way_back() {
    let mut v: Value = serde_json::from_slice(BUNDLED[0].1).unwrap();
    v["best"] = json!(["watch", "tv"]);
    v["home"]["bar"] = json!("hidden");
    v["game"]["bar"] = json!("hidden");
    for control in [json!("future"), json!(27), json!(-1), json!(1.5)] {
        v["shape"]["control"] = control;
        let p = read(v.to_string().as_bytes()).unwrap();
        assert_eq!(p.card(Form::Phone, "en").best, ["tv"]);
        for form in [Form::Phone, Form::Tablet, Form::Desktop, Form::Tv] {
            let parts = p
                .resolve(
                    "",
                    &Options {
                        form,
                        ..Default::default()
                    },
                )
                .unwrap()
                .parts;
            assert_eq!(parts.shape.control, Shape::default().control);
            assert!(parts.home.rows.contains(&Row::Favourites));
            let expected = if form == Form::Tv {
                Bar::Hidden
            } else {
                Bar::Visible
            };
            assert_eq!(parts.home.bar, expected);
            assert_eq!(parts.game.bar, expected);
        }
    }
    v["needs"] = json!(PARTS + 1);
    v["game"] = json!(["future"]);
    let p = read(v.to_string().as_bytes()).unwrap();
    assert!(!p.card(Form::Phone, "de").available);
    assert_eq!(
        p.resolve("", &Options::default()).unwrap_err(),
        Reason::Needs
    );
}

#[test]
fn a_day_gradient_never_replaces_the_night_canvas() {
    let mut v: Value = serde_json::from_slice(BUNDLED[0].1).unwrap();
    v["background"] = json!({"kind":"glow","to":"#FFE3EC"});
    let p = read(v.to_string().as_bytes()).unwrap();
    let look = p.resolve("", &Options::default()).unwrap();
    assert_eq!(
        look.parts.background.to_night,
        Some(look.colors.unwrap().canvas)
    );
    v["background"]["kind"] = json!("floor");
    v["background"]["toNight"] = json!("#FFFFFF");
    v["background"]["ink"] = json!("#FFFFFF");
    let p = read(v.to_string().as_bytes()).unwrap();
    let look = p.resolve("", &Options::default()).unwrap();
    for field in ["background.toNight", "background.ink"] {
        assert!(look.corrections.iter().any(|change| change.field == field));
    }
}

#[test]
fn custom_recipe_keeps_rounded_glow_grid_square_and_panel_working() {
    const RECIPE: &[u8] = br##"{ "format": 1, "id": "soft-grid", "version": 1, "name": "Soft Grid", "author": "Test",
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
      "game": { "stage": "beside", "picture": "square", "at": "start", "panel": true, "facts": "chips", "blocks": ["about", "stream"] } }"##;
    let plugin = read(RECIPE).unwrap();
    for day in [false, true] {
        let look = plugin
            .resolve(
                "lilac",
                &Options {
                    form: Form::Tablet,
                    day,
                    ..Options::default()
                },
            )
            .unwrap();
        assert_eq!(look.day, day);
        assert!(
            look.corrections.is_empty(),
            "day={day}: {:?}",
            look.corrections
        );
        assert_eq!(look.parts.faces.titles, Face::Rounded);
        assert_eq!(look.parts.faces.text, Face::Rounded);
        assert_eq!(look.parts.background.kind, Background::Glow);
        assert_eq!(look.parts.home.library, Library::Grid);
        assert_eq!(look.parts.home.covers, Covers::Square);
        assert_eq!(look.parts.home.picture, Picture::Square);
        assert!(look.parts.home.panel);
        assert_eq!(look.parts.game.picture, Picture::Square);
        assert!(look.parts.game.panel);
    }
}

#[test]
fn removed_saved_look_reports_missing_once_and_saved_showcase_keeps_working() {
    let mut s = State {
        saved: Choice {
            id: "retired-look".into(),
            palette: "violet".into(),
            name: "Retired Look".into(),
        },
        guard: Guard {
            id: "retired-look".into(),
            failures: 1,
            started_ms: Some(10),
        },
        trial: None,
    };
    let notice = s.apply(Event::Start, 100, false).unwrap();
    assert_eq!(notice.reason, Reason::Missing);
    assert_eq!(notice.name, "Retired Look");
    assert!(s.saved.id.is_empty());
    assert!(s.guard.id.is_empty());
    assert!(s.apply(Event::Start, 200, false).is_none());

    // Without a stored display name, the id still fills the notice.
    s.saved.id = "retired-look".into();
    let notice = s.apply(Event::Start, 300, false).unwrap();
    assert_eq!(notice.reason, Reason::Missing);
    assert_eq!(notice.name, "retired-look");
    assert!(s.saved.id.is_empty());

    // A saved Showcase choice from a beta stays valid and resolves the released Showcase.
    s.saved = Choice {
        id: "showcase".into(),
        palette: "amber".into(),
        name: "Showcase".into(),
    };
    assert!(s.apply(Event::Start, 400, false).is_none());
    assert_eq!(s.active().id, "showcase");
    assert_eq!(s.active().palette, "amber");
    let look = resolve(
        s.active(),
        &Options {
            form: Form::Tv,
            ..Options::default()
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(look.parts.home.stage, Stage::Center);
    assert_eq!(look.parts.home.covers, Covers::Wide);
    assert_eq!(look.parts.home.bar, Bar::Hidden);
}
