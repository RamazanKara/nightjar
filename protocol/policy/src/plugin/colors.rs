//! Format 1 works in OKLab, then checks the exact quantized sRGB colors the UI paints.

use super::{Backdrop, Background, Colors, Correction, Rgb, Ring, Swatch};

const BLACK: Rgb = Rgb(0);
const WHITE: Rgb = Rgb(0xffffff);

impl Rgb {
    fn linear(self) -> [f64; 3] {
        [16u32, 8, 0].map(|shift| {
            let v = f64::from((self.0 >> shift) & 255) / 255.;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        })
    }

    fn luma(self) -> f64 {
        let [r, g, b] = self.linear();
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    fn lab(self) -> [f64; 3] {
        let [r, g, b] = self.linear();
        let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
        let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
        let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
        [
            0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
            1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
            0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
        ]
    }

    fn from_lab([light, a, b]: [f64; 3]) -> Self {
        let l = (light + 0.3963377774 * a + 0.2158037573 * b).powi(3);
        let m = (light - 0.1055613458 * a - 0.0638541728 * b).powi(3);
        let s = (light - 0.0894841775 * a - 1.291485548 * b).powi(3);
        let gamma = |x: f64| {
            let v = if x <= 0.0031308 {
                12.92 * x
            } else {
                1.055 * x.powf(1. / 2.4) - 0.055
            };
            (v.clamp(0., 1.) * 255.).round() as u32
        };
        let r = gamma(4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s);
        let g = gamma(-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s);
        let b = gamma(-0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s);
        Self((r << 16) | (g << 8) | b)
    }

    fn mix(self, other: Self, t: f64) -> Self {
        let x = self.lab();
        let y = other.lab();
        Self::from_lab(std::array::from_fn(|i| x[i] + (y[i] - x[i]) * t))
    }

    fn adjust(self, up: bool, fade: f64, ok: impl Fn(Self) -> bool) -> Self {
        if ok(self) {
            return self;
        }
        let [l, a, b] = self.lab();
        for i in 1..=100 {
            let t = f64::from(i) / 100.;
            let k = 1. - fade * t;
            let x = Self::from_lab([
                if up { l + (1. - l) * t } else { l * (1. - t) },
                a * k,
                b * k,
            ]);
            if ok(x) {
                return x;
            }
        }
        if up { WHITE } else { BLACK }
    }

    fn safe_ground(self, day: bool) -> bool {
        if day {
            ratio(self.luma(), 0.) >= 13.5
        } else {
            ratio(self.luma(), 1.) >= 10.
        }
    }

    fn held(self, day: bool) -> Self {
        self.adjust(day, 1., |color| color.safe_ground(day))
    }

    // The grid uses ordinary sRGB alpha blending, unlike palette mixing in OKLab.
    fn over(self, ground: Self, alpha: u32) -> Self {
        let channel = |shift: u32| {
            let fg = (self.0 >> shift) & 255;
            let bg = (ground.0 >> shift) & 255;
            (fg * alpha + bg * (255 - alpha) + 127) / 255
        };
        Self(channel(16) << 16 | channel(8) << 8 | channel(0))
    }

    fn readable<const N: usize>(self, on: [Rgb; N], least: f64) -> Self {
        let grounds = on.map(Self::luma);
        self.adjust(grounds[0] < 0.18, 0.6, |color| {
            let y = color.luma();
            grounds.iter().all(|&g| ratio(y, g) >= least)
        })
    }
}

fn ratio(x: f64, y: f64) -> f64 {
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

pub(super) fn derive(
    s: Swatch,
    day: bool,
    ring: Ring,
    backdrop: &mut Backdrop,
    notes: &mut Vec<Correction>,
) -> Colors {
    let mut fix = |field, from, to| {
        if from != to {
            notes.push(Correction { field, from, to });
        }
        to
    };
    let canvas = fix("canvas", s.canvas, s.canvas.held(day));
    let surface = fix("surface", s.surface, s.surface.held(day));
    let control = fix("control", s.control, s.control.held(day));
    let selected = fix("selected", s.selected, s.selected.held(day));
    let mut stop = canvas;
    let mut grid = [canvas; 4];
    if backdrop.kind != Background::Plain {
        let (field, value) = if day {
            ("background.to", backdrop.to)
        } else {
            ("background.toNight", backdrop.to_night)
        };
        let value = value.unwrap_or(canvas);
        stop = fix(field, value, value.held(day));
        backdrop.to = Some(stop);
        backdrop.to_night = Some(stop);
        if backdrop.kind == Background::Floor
            && let Some(value) = backdrop.ink
        {
            // Home and the game page, at both ends of the gradient.
            let painted = |ink: Rgb| {
                [
                    ink.over(canvas, 0x2b),
                    ink.over(stop, 0x2b),
                    ink.over(canvas, 0x22),
                    ink.over(stop, 0x22),
                ]
            };
            let ink = value.adjust(day, 1., |candidate| {
                painted(candidate).into_iter().all(|c| c.safe_ground(day))
            });
            backdrop.ink = Some(fix("background.ink", value, ink));
            grid = painted(ink);
        }
    } else {
        *backdrop = Backdrop::default();
    }
    let grounds = [
        canvas, surface, control, selected, stop, grid[0], grid[1], grid[2], grid[3],
    ];
    let primary = s.text.readable(grounds, 7.);
    let accent = fix("accent", s.accent, s.accent.readable([canvas, surface], 3.));
    let on_accent = [WHITE, if day { s.text } else { canvas }]
        .into_iter()
        .find(|ink| ratio(ink.luma(), accent.luma()) >= 4.5)
        .unwrap_or(BLACK);
    let accent_soft = surface.mix(accent, if day { 0.13 } else { 0.24 }).held(day);
    let [_, a, b] = accent.lab();
    let near = (b.atan2(a).to_degrees() - 40.).abs() < 32.;
    let red = Rgb(match (day, near) {
        (true, true) => 0xa3103a,
        (true, false) => 0xb5290a,
        (false, true) => 0xff8a9b,
        (false, false) => 0xfb8763,
    })
    .readable(grounds, 4.5);
    let danger_soft = surface.mix(red, if day { 0.12 } else { 0.2 }).held(day);
    let all = [
        canvas,
        surface,
        control,
        selected,
        stop,
        grid[0],
        grid[1],
        grid[2],
        grid[3],
        accent_soft,
        danger_soft,
    ];
    let text = fix("text", s.text, primary.readable(all, 4.5));
    let quiet = fix("quiet", s.quiet, s.quiet.readable(all, 4.5));
    let danger = red.readable(all, 4.5);
    let accent_ink = accent.readable(all, 4.5);
    Colors {
        canvas,
        surface,
        control,
        selected,
        text,
        quiet,
        faint: quiet
            .mix(canvas, 0.25)
            .readable([canvas, surface, control], 4.5),
        accent,
        on_accent,
        accent_ink,
        accent_soft,
        line: surface.mix(s.text, if day { 0.14 } else { 0.13 }),
        danger,
        danger_soft,
        ok: Rgb(if day { 0x006940 } else { 0x52db9c }).readable(grounds, 4.5),
        ring: if ring == Ring::Text { text } else { accent_ink },
    }
}
