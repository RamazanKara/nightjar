//! Malformed files, colors, layout bounds and a fake launcher clock.

use super::*;
use serde_json::{Value, json};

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
        ("shape", json!({"control":27})),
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
        let c = colors::derive(s, day, ring, &mut Vec::new());
        for g in [c.canvas, c.surface, c.control, c.selected] {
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
                    assert_eq!(
                        plugin
                            .resolve(&palette.id, &o)
                            .unwrap()
                            .colors
                            .unwrap()
                            .canvas,
                        Rgb(0)
                    );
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
