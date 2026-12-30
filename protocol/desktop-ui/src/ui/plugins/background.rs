//! A single texture per resolved backdrop, independent of scrolling and window size.

use super::{p, paint};
use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};

const HOME_INK: f32 = 43. / 255.;
const GAME_INK: f32 = 34. / 255.;

pub(super) fn make(ctx: &Context, look: &p::Look) -> Option<TextureHandle> {
    let back = &look.parts.background;
    if back.kind == p::Background::Plain {
        return None;
    }
    let floor = back.kind == p::Background::Floor;
    let c = look.colors?;
    let start = paint::rgb(c.canvas);
    let end = paint::rgb(back.to?);
    let ink = paint::rgb(back.ink.unwrap_or(c.canvas));
    const W: usize = 768;
    const H: usize = 512;
    // A single upload. A floor has two strips in the same texture so changing
    // pages never uploads it again or computes the perspective while scrolling.
    let mut image = ColorImage::filled([W, H], start);
    let h = if floor { H / 2 } else { H };
    for (row, line) in image.pixels.as_chunks_mut::<W>().0.iter_mut().enumerate() {
        let y = (row % h) as f32 / h as f32;
        if !floor {
            let dy = (y - 0.12).powi(2);
            for (col, pixel) in line.iter_mut().enumerate() {
                let x = col as f32 / W as f32;
                *pixel = start.lerp_to_gamma(end, (1. - ((x - 0.8).powi(2) + dy).sqrt()).max(0.));
            }
            continue;
        }
        let base = start.lerp_to_gamma(end, 1. - (y - 0.47).abs() * 1.7);
        let depth = ((y - 0.61) / 0.39).max(0.);
        if depth == 0. {
            line.fill(base);
            continue;
        }
        let floor_ink = if row < h { HOME_INK } else { GAME_INK };
        let axis = |v: f32| (v - v.round()).abs();
        let horizontal = axis(14. * (1. - depth.sqrt()));
        for (col, pixel) in line.iter_mut().enumerate() {
            let x = col as f32 / W as f32;
            let grid = axis((x - 0.5) * 12. / (0.2 + depth)).min(horizontal);
            *pixel = base.lerp_to_gamma(ink, (1. - grid * 12.).max(0.) * floor_ink * depth.sqrt());
        }
    }
    Some(ctx.load_texture("look-background", image, TextureOptions::LINEAR))
}

#[test]
fn plugin_floor_has_contrast_on_its_brightest_line() {
    fn luminance(c: Color32) -> f32 {
        let linear = |x: u8| {
            let x = f32::from(x) / 255.;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
    }
    let file = p::bundled("high-score").unwrap();
    let card = file.card(p::Form::Desktop, "en");
    for chip in &card.palettes {
        let look = file.resolve(chip.id, &p::Options::default()).unwrap();
        let colors = look.colors.unwrap();
        let base = paint::rgb(look.parts.background.to.unwrap());
        let peak = base.lerp_to_gamma(paint::rgb(look.parts.background.ink.unwrap()), HOME_INK);
        for ink in [colors.text, colors.quiet, colors.accent_ink] {
            let ratio = (luminance(paint::rgb(ink)) + 0.05) / (luminance(peak) + 0.05);
            assert!(ratio >= 4.5, "{} {ratio}", chip.name);
        }
    }
}
