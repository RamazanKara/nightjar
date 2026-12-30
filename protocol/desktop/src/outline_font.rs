//! A TrueType font written from outlines another text engine drew. Apple's PingFang on iOS has
//! only `hvgl` outlines, which `skrifa` cannot read; CoreText can, and `font_loader` passes them
//! on through here.

/// Outlines and metrics in font units, y up. Unsupported sizes make [`OutlineFont::build`] return
/// `None` instead of a font with wrong tables.
pub struct OutlineFont {
    units_per_em: u16,
    ascent: i16,
    descent: i16,
    line_gap: i16,
    glyf: Vec<u8>,
    loca: Vec<u32>,
    /// Advance and left side bearing of each glyph.
    metrics: Vec<(u16, i16)>,
    /// First character, last character, glyph of the first.
    groups: Vec<(u32, u32, u32)>,
    bounds: Option<[i16; 4]>,
    max_points: u16,
    max_contours: u16,
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Point {
    x: i16,
    y: i16,
    on: bool,
}

/// One glyph's contours. Coordinates round to whole font units.
#[derive(Default)]
pub struct Outline {
    contours: Vec<Vec<Point>>,
    last: (f64, f64),
}

impl Outline {
    fn push(&mut self, (x, y): (f64, f64), on: bool) {
        let point = Point {
            x: x.round() as i16,
            y: y.round() as i16,
            on,
        };
        if let Some(contour) = self.contours.last_mut() {
            contour.push(point);
        }
    }

    pub fn move_to(&mut self, to: (f64, f64)) {
        self.contours.push(Vec::new());
        self.push(to, true);
        self.last = to;
    }

    pub fn line_to(&mut self, to: (f64, f64)) {
        self.push(to, true);
        self.last = to;
    }

    pub fn quad_to(&mut self, control: (f64, f64), to: (f64, f64)) {
        self.push(control, false);
        self.push(to, true);
        self.last = to;
    }

    /// TrueType has no cubic curves: four quadratic ones follow it closely enough for a glyph.
    pub fn cubic_to(&mut self, a: (f64, f64), b: (f64, f64), to: (f64, f64)) {
        const PARTS: u32 = 4;
        let from = self.last;
        let axis = |p0: f64, p1: f64, p2: f64, p3: f64, t: f64| {
            let u = 1.0 - t;
            let at = u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3;
            let slope = 3.0 * (u * u * (p1 - p0) + 2.0 * u * t * (p2 - p1) + t * t * (p3 - p2));
            (at, slope)
        };
        let step = 1.0 / f64::from(PARTS);
        for part in 0..PARTS {
            let (t0, t1) = (f64::from(part) * step, f64::from(part + 1) * step);
            let quad = |p0, p1, p2, p3| {
                let ((start, out), (end, into)) =
                    (axis(p0, p1, p2, p3, t0), axis(p0, p1, p2, p3, t1));
                ((start + end) / 2.0 + (out - into) * step / 4.0, end)
            };
            let (cx, x) = quad(from.0, a.0, b.0, to.0);
            let (cy, y) = quad(from.1, a.1, b.1, to.1);
            self.quad_to((cx, cy), (x, y));
        }
        self.last = to;
    }

    /// The contours as TrueType wants them: closed without repeating the first point, and without
    /// the points halfway between two control points, which a reader puts back itself.
    fn finish(self) -> Vec<Vec<Point>> {
        self.contours
            .into_iter()
            .filter_map(|mut points| {
                while points.len() > 1 && points.last() == points.first() {
                    points.pop();
                }
                let n = points.len();
                let implied = |i: usize| {
                    let (before, p, after) =
                        (points[(i + n - 1) % n], points[i], points[(i + 1) % n]);
                    let halfway = |a: i16, m: i16, b: i16| {
                        (i32::from(a) + i32::from(b) - 2 * i32::from(m)).abs() <= 1
                    };
                    i > 0
                        && p.on
                        && !before.on
                        && !after.on
                        && halfway(before.x, p.x, after.x)
                        && halfway(before.y, p.y, after.y)
                };
                let kept: Vec<Point> = (0..n).filter(|&i| !implied(i)).map(|i| points[i]).collect();
                (kept.len() > 2).then_some(kept)
            })
            .collect()
    }
}

impl OutlineFont {
    pub fn new(units_per_em: u16, ascent: i16, descent: i16, line_gap: i16) -> Self {
        let mut font = Self {
            units_per_em,
            ascent,
            descent,
            line_gap,
            glyf: Vec::new(),
            loca: vec![0],
            metrics: Vec::new(),
            groups: Vec::new(),
            bounds: None,
            max_points: 0,
            max_contours: 0,
        };
        // Glyph 0 stands for every character the font lacks.
        font.add_glyph(units_per_em, Outline::default());
        font
    }

    /// Adds the glyph of `c`. Characters must come in ascending order.
    pub fn add(&mut self, c: char, advance: u16, outline: Outline) {
        let (code, glyph) = (u32::from(c), self.metrics.len() as u32);
        self.add_glyph(advance, outline);
        match self.groups.last_mut() {
            Some((_, last, _)) if *last + 1 == code => *last = code,
            _ => self.groups.push((code, code, glyph)),
        }
    }

    fn add_glyph(&mut self, advance: u16, outline: Outline) {
        let contours = outline.finish();
        let points: Vec<Point> = contours.iter().flatten().copied().collect();
        let mut left = 0;
        if let Some(first) = points.first() {
            let mut b = [first.x, first.y, first.x, first.y];
            for p in &points {
                b = [b[0].min(p.x), b[1].min(p.y), b[2].max(p.x), b[3].max(p.y)];
            }
            left = b[0];
            self.bounds = Some(self.bounds.map_or(b, |a| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            }));
            self.max_points = self.max_points.max(points.len() as u16);
            self.max_contours = self.max_contours.max(contours.len() as u16);
            self.glyf.extend((contours.len() as i16).to_be_bytes());
            b.iter().for_each(|v| self.glyf.extend(v.to_be_bytes()));
            let mut end = 0u16;
            for contour in &contours {
                end += contour.len() as u16;
                self.glyf.extend((end - 1).to_be_bytes());
            }
            self.glyf.extend([0, 0]); // no instructions
            self.write_points(&points);
            while !self.glyf.len().is_multiple_of(4) {
                self.glyf.push(0);
            }
        }
        self.loca.push(self.glyf.len() as u32);
        self.metrics.push((advance, left));
    }

    fn write_points(&mut self, points: &[Point]) {
        let (mut x, mut y) = (Vec::new(), Vec::new());
        // One coordinate as its difference from the last: flag bits, and 0 to 2 bytes.
        let delta = |out: &mut Vec<u8>, from: i16, to: i16, short: u8, same: u8| -> u8 {
            let d = to.wrapping_sub(from);
            match d {
                0 => same,
                1..=255 => {
                    out.push(d as u8);
                    short | same
                }
                -255..=-1 => {
                    out.push(d.unsigned_abs() as u8);
                    short
                }
                _ => {
                    out.extend(d.to_be_bytes());
                    0
                }
            }
        };
        let (mut px, mut py) = (0, 0);
        for p in points {
            let flags = u8::from(p.on)
                | delta(&mut x, px, p.x, 0x02, 0x10)
                | delta(&mut y, py, p.y, 0x04, 0x20);
            self.glyf.push(flags);
            (px, py) = (p.x, p.y);
        }
        self.glyf.extend(x);
        self.glyf.extend(y);
    }

    /// The font file, or `None` when it has no glyphs or more than TrueType can number.
    pub fn build(self) -> Option<Vec<u8>> {
        let glyphs = u16::try_from(self.metrics.len()).ok()?;
        let bounds = self.bounds?;
        let words =
            |values: &[u16]| -> Vec<u8> { values.iter().flat_map(|v| v.to_be_bytes()).collect() };
        let widest = self.metrics.iter().map(|m| m.0).max()?;

        let mut head = words(&[1, 0, 1, 0, 0, 0, 0x5F0F, 0x3CF5, 0, self.units_per_em]);
        head.extend([0; 16]); // created, modified
        head.extend(bounds.iter().flat_map(|v| v.to_be_bytes()));
        head.extend(words(&[0, 8, 2, 1, 0])); // long `loca` offsets

        let mut hhea = words(&[1, 0]);
        for v in [self.ascent, self.descent, self.line_gap] {
            hhea.extend(v.to_be_bytes());
        }
        hhea.extend(words(&[widest, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, glyphs]));

        let mut maxp = words(&[1, 0, glyphs, self.max_points, self.max_contours]);
        maxp.extend(words(&[0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0]));

        let mut cmap = words(&[0, 1, 3, 10, 0, 12, 12, 0]);
        let count = self.groups.len() as u32;
        for v in [16 + 12 * count, 0, count] {
            cmap.extend(v.to_be_bytes());
        }
        for (first, last, glyph) in &self.groups {
            for v in [first, last, glyph] {
                cmap.extend(v.to_be_bytes());
            }
        }

        let hmtx = self
            .metrics
            .iter()
            .flat_map(|(advance, left)| {
                let ([a, b], [c, d]) = (advance.to_be_bytes(), left.to_be_bytes());
                [a, b, c, d]
            })
            .collect();
        let loca = self.loca.iter().flat_map(|v| v.to_be_bytes()).collect();

        // In the order of their tags, as the table directory must be.
        let tables: [(&[u8; 4], Vec<u8>); 7] = [
            (b"cmap", cmap),
            (b"glyf", self.glyf),
            (b"head", head),
            (b"hhea", hhea),
            (b"hmtx", hmtx),
            (b"loca", loca),
            (b"maxp", maxp),
        ];
        let count = tables.len() as u16;
        let mut font = words(&[1, 0, count, 64, 2, count * 16 - 64]);
        let mut offset = font.len() + tables.len() * 16;
        for (tag, table) in &tables {
            font.extend(*tag);
            // No reader here checks the checksums.
            for v in [0, offset as u32, table.len() as u32] {
                font.extend(v.to_be_bytes());
            }
            offset += table.len().next_multiple_of(4);
        }
        font.reserve_exact(offset - font.len());
        for (_, table) in tables {
            font.extend(&table);
            font.resize(font.len().next_multiple_of(4), 0);
        }
        Some(font)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_desktop_ui::theme::FIGTREE;
    use skrifa::instance::{LocationRef, Size};
    use skrifa::outline::{DrawSettings, OutlinePen};
    use skrifa::{FontRef, MetadataProvider};

    fn at((x, y): (f32, f32)) -> (f64, f64) {
        (x.into(), y.into())
    }

    impl OutlinePen for Outline {
        fn move_to(&mut self, x: f32, y: f32) {
            Outline::move_to(self, at((x, y)));
        }
        fn line_to(&mut self, x: f32, y: f32) {
            Outline::line_to(self, at((x, y)));
        }
        fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
            Outline::quad_to(self, at((cx, cy)), at((x, y)));
        }
        fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
            Outline::cubic_to(self, at((ax, ay)), at((bx, by)), at((x, y)));
        }
        fn close(&mut self) {}
    }

    /// Signed area and corners of what a pen drew, curves cut into short lines.
    #[derive(Default)]
    struct Shape {
        area: f64,
        start: (f64, f64),
        last: (f64, f64),
        low: (f64, f64),
        high: (f64, f64),
    }

    impl Shape {
        fn to(&mut self, p: (f64, f64)) {
            self.area += (self.last.0 * p.1 - p.0 * self.last.1) / 2.0;
            self.last = p;
            self.low = (self.low.0.min(p.0), self.low.1.min(p.1));
            self.high = (self.high.0.max(p.0), self.high.1.max(p.1));
        }
    }

    impl OutlinePen for Shape {
        fn move_to(&mut self, x: f32, y: f32) {
            self.last = at((x, y));
            self.start = self.last;
        }
        fn line_to(&mut self, x: f32, y: f32) {
            self.to(at((x, y)));
        }
        fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
            let (a, c, b) = (self.last, at((cx, cy)), at((x, y)));
            for i in 1..=16 {
                let t = f64::from(i) / 16.0;
                let mix = |a: f64, c: f64, b: f64| {
                    (1.0 - t).powi(2) * a + 2.0 * t * (1.0 - t) * c + t * t * b
                };
                self.to((mix(a.0, c.0, b.0), mix(a.1, c.1, b.1)));
            }
        }
        fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {
            panic!("a glyf outline has no cubic curves");
        }
        fn close(&mut self) {
            self.to(self.start);
        }
    }

    fn draw(font: &FontRef, c: char, pen: &mut impl OutlinePen) {
        let glyph = font.charmap().map(c).unwrap();
        if let Some(outline) = font.outline_glyphs().get(glyph) {
            let plain = DrawSettings::unhinted(Size::unscaled(), LocationRef::default());
            outline.draw(plain, pen).unwrap();
        }
    }

    #[test]
    fn a_font_copied_glyph_by_glyph_draws_the_same_shapes() {
        let source = FontRef::new(FIGTREE).unwrap();
        let metrics = source.metrics(Size::unscaled(), LocationRef::default());
        let advances = source.glyph_metrics(Size::unscaled(), LocationRef::default());
        let mut chars: Vec<char> = source
            .charmap()
            .mappings()
            .filter_map(|(code, _)| char::from_u32(code))
            .collect();
        chars.sort_unstable();
        let mut copy = OutlineFont::new(
            metrics.units_per_em,
            metrics.ascent as i16,
            metrics.descent as i16,
            metrics.leading as i16,
        );
        for &c in &chars {
            let mut outline = Outline::default();
            draw(&source, c, &mut outline);
            let glyph = source.charmap().map(c).unwrap();
            copy.add(c, advances.advance_width(glyph).unwrap() as u16, outline);
        }
        let bytes = copy.build().unwrap();
        let copy = FontRef::new(&bytes).unwrap();
        let copied = copy.metrics(Size::unscaled(), LocationRef::default());
        assert_eq!(copied.units_per_em, metrics.units_per_em);
        assert_eq!(copied.ascent, metrics.ascent);
        assert_eq!(copied.descent, metrics.descent);
        let copied_advances = copy.glyph_metrics(Size::unscaled(), LocationRef::default());
        for &c in &chars {
            let (mut ours, mut theirs) = (Shape::default(), Shape::default());
            draw(&copy, c, &mut ours);
            draw(&source, c, &mut theirs);
            assert!(
                (ours.area - theirs.area).abs() <= theirs.area.abs() * 0.01 + 50.0,
                "{c:?}: area {} is not {}",
                ours.area,
                theirs.area
            );
            for (a, b) in [
                (ours.low.0, theirs.low.0),
                (ours.low.1, theirs.low.1),
                (ours.high.0, theirs.high.0),
                (ours.high.1, theirs.high.1),
            ] {
                assert!((a - b).abs() <= 2.0, "{c:?}: edge {a} is not {b}");
            }
            assert_eq!(
                copied_advances.advance_width(copy.charmap().map(c).unwrap()),
                advances.advance_width(source.charmap().map(c).unwrap()),
                "{c:?}"
            );
        }
        assert_eq!(copy.charmap().map('中'), None);
    }

    #[test]
    fn egui_draws_a_built_font() {
        crate::startup::register_hooks();
        let mut font = OutlineFont::new(1000, 1060, -340, 0);
        let mut circle = Outline::default();
        // Cubic arcs, as macOS' own PingFang has.
        let k = 0.552_284_749_8 * 400.0;
        circle.move_to((900.0, 400.0));
        circle.cubic_to((900.0, 400.0 - k), (500.0 + k, 0.0), (500.0, 0.0));
        circle.cubic_to((500.0 - k, 0.0), (100.0, 400.0 - k), (100.0, 400.0));
        circle.cubic_to((100.0, 400.0 + k), (500.0 - k, 800.0), (500.0, 800.0));
        circle.cubic_to((500.0 + k, 800.0), (900.0, 400.0 + k), (900.0, 400.0));
        font.add('中', 1000, circle);
        let bytes = font.build().unwrap();
        let mut shape = Shape::default();
        draw(&FontRef::new(&bytes).unwrap(), '中', &mut shape);
        let circle = std::f64::consts::PI * 400.0 * 400.0;
        assert!(
            (shape.area.abs() / circle - 1.0).abs() < 0.01,
            "{}",
            shape.area
        );

        let data = egui::FontData::from_owned(bytes);
        assert!(crate::font_loader::is_usable_outline_face(&data));
        let ctx = egui::Context::default();
        ctx.set_fonts(nightjar_desktop_ui::theme::definitions(
            nightjar_desktop_ui::theme::SystemFonts {
                regular: Some(data),
                ..Default::default()
            },
        ));
        ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.label("中");
        })
        .textures_delta
        .clear();
        let body = nightjar_desktop_ui::theme::regular(16.0);
        assert!(ctx.fonts_mut(|f| f.has_glyph(&body, '中') && !f.has_glyph(&body, '文')));
    }

    #[test]
    fn a_font_without_outlines_is_not_built() {
        let mut font = OutlineFont::new(1000, 800, -200, 0);
        font.add(' ', 250, Outline::default());
        assert!(font.build().is_none());
    }
}
