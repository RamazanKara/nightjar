//! What a stage shows behind its words: wide art over a blurred copy of itself, a cover's own colours, or
//! a tile's, and the scrim in the canvas's colour that makes the words readable over any of them.

use super::*;
use egui::TextureHandle;
use egui::epaint::Mesh;

/// The picture behind a stage. Cheap to keep: textures are handles.
#[derive(Clone)]
pub(in crate::ui) enum Picture {
    /// Wide art at the end side.
    Wide {
        art: TextureHandle,
        soft: Option<TextureHandle>,
    },
    /// Only a cover: its colours fill the stage, and it stands sharp at the end side.
    Cover {
        soft: Option<TextureHandle>,
        sharp: Sharp,
    },
    /// No art: the title's own tile takes the cover's place and its hue the stage.
    Tile { hue: usize, sharp: Sharp },
    /// The canvas alone.
    Plain,
}

/// The cover or tile that stands on a stage.
#[derive(Clone)]
pub(in crate::ui) struct Sharp {
    pub id: Id,
    pub title: String,
    pub art: Option<Art>,
}

/// Where the part of wide art stands that matters most, as shares of it.
const FOCUS_WIDE: Vec2 = vec2(0.5, 0.42);
pub(super) const FOCUS_UPRIGHT: Vec2 = vec2(0.74, 0.5);
/// The least of a wide window the sharp art takes, and how much of its own width its start edge fades in
/// over.
const ART_SHARE: f32 = 0.8;
const ART_FADE: f32 = 0.34;
/// The blurred copy is drawn this much larger, so its soft edges stay outside.
const SOFT_ZOOM: f32 = 1.24;

/// How strong the scrim is in one look.
#[derive(Clone, Copy)]
struct Scrim {
    /// At the window's top edge, and where the bar's middle is.
    top: (f32, f32),
    /// Under the words.
    words: f32,
}

fn scrim() -> Scrim {
    match look() {
        Look::HighContrast => Scrim {
            top: (0.96, 0.90),
            words: 0.94,
        },
        Look::Day => Scrim {
            top: (0.86, 0.74),
            words: 0.84,
        },
        Look::Night | Look::Oled => Scrim {
            top: (0.80, 0.66),
            words: 0.74,
        },
    }
}

/// How much of the canvas lies over the art where the words stand.
#[cfg(test)]
pub(in crate::ui) fn words_scrim() -> f32 {
    scrim().words
}

/// How strong a blurred wash is over the canvas.
fn wash_alpha(tile: bool) -> f32 {
    match (look(), tile) {
        (Look::Day, _) => 0.62,
        (_, true) => 0.8,
        (_, false) => 1.0,
    }
}

/// The part of art of size `art` that fills `size` without stretching it, held at `focus`.
pub(super) fn fill_uv(art: Vec2, size: Vec2, focus: Vec2) -> Rect {
    let part = cover_uv(art, size).size();
    let free = Vec2::splat(1.0) - part;
    Rect::from_min_size((free * focus).to_pos2(), part)
}

/// A quad of `texture` whose alpha goes through `stops` along x: (place in the rectangle, alpha).
fn strip(texture: &TextureHandle, rect: Rect, uv: Rect, stops: &[(f32, f32)]) -> Mesh {
    let mut mesh = Mesh::with_texture(texture.id());
    for &(at, alpha) in stops {
        let x = egui::lerp(rect.x_range(), at);
        let u = egui::lerp(uv.x_range(), at);
        let color = Color32::WHITE.gamma_multiply(alpha);
        for (y, v) in [(rect.top(), uv.top()), (rect.bottom(), uv.bottom())] {
            mesh.vertices.push(egui::epaint::Vertex {
                pos: pos2(x, y),
                uv: pos2(u, v),
                color,
            });
        }
    }
    join(&mut mesh, stops.len());
    mesh
}

/// Triangles between neighbouring pairs of vertices.
fn join(mesh: &mut Mesh, pairs: usize) {
    for n in 0..pairs.saturating_sub(1) as u32 {
        let at = 2 * n;
        mesh.add_triangle(at, at + 1, at + 2);
        mesh.add_triangle(at + 1, at + 3, at + 2);
    }
}

/// The canvas laid over `rect`, its alpha through `stops`: (points from the rectangle's start, alpha), from
/// the top down or from the start side.
pub(super) fn veil(
    rect: Rect,
    down: bool,
    stops: impl IntoIterator<Item = (f32, f32)>,
    canvas: Color32,
) -> Mesh {
    let mut mesh = Mesh::default();
    let mut pairs = 0;
    for (at, alpha) in stops {
        let color = canvas.gamma_multiply(alpha.min(1.0));
        let ends = if down {
            let y = rect.top() + at;
            [pos2(rect.left(), y), pos2(rect.right(), y)]
        } else {
            let x = rect.left() + at;
            [pos2(x, rect.top()), pos2(x, rect.bottom())]
        };
        for end in ends {
            mesh.colored_vertex(end, color);
        }
        pairs += 1;
    }
    join(&mut mesh, pairs);
    mesh
}

impl Picture {
    /// What stands sharp on the stage, where the picture is not the art itself.
    pub(super) fn sharp(&self) -> Option<&Sharp> {
        match self {
            Self::Cover { sharp, .. } | Self::Tile { sharp, .. } => Some(sharp),
            Self::Wide { .. } | Self::Plain => None,
        }
    }

    /// Whether `other` fills the stage with the same colours: a cover that lands on its placeholder shows
    /// itself, the stage does not fade for it.
    fn fills_as(&self, other: &Self) -> bool {
        let id = |texture: &Option<TextureHandle>| texture.as_ref().map(TextureHandle::id);
        match (self, other) {
            (Self::Wide { art: a, soft: x }, Self::Wide { art: b, soft: y }) => {
                a.id() == b.id() && id(x) == id(y)
            }
            (Self::Cover { soft: x, .. }, Self::Cover { soft: y, .. }) => id(x) == id(y),
            (Self::Tile { hue: a, .. }, Self::Tile { hue: b, .. }) => a == b,
            (Self::Plain, Self::Plain) => true,
            _ => false,
        }
    }

    /// Draws the picture over `rect` at `alpha`, `upright` on a screen that is not wide.
    pub(super) fn paint(&self, ui: &Ui, rect: Rect, upright: bool, alpha: f32, wide: Rect) {
        let painter = ui.painter();
        let soft = |texture: &TextureHandle| {
            let part = fill_uv(texture.size_vec2(), rect.size(), Vec2::splat(0.5));
            let shown = Rect::from_center_size(part.center(), part.size() / SOFT_ZOOM);
            let tint = Color32::WHITE.gamma_multiply(alpha * wash_alpha(false));
            painter.image(texture.id(), rect, shown, tint);
        };
        match self {
            Self::Plain => {}
            Self::Cover { soft: under, .. } => {
                if let Some(under) = under {
                    soft(under);
                }
            }
            Self::Tile { hue, .. } => {
                let (top, bottom) = tile_colors(*hue);
                let strength = alpha * wash_alpha(true);
                let fill = glass::gradient(rect, 145.0, &[(0.0, top), (1.0, bottom)]);
                let mut mesh = Mesh::default();
                for corner in [
                    rect.left_top(),
                    rect.right_top(),
                    rect.left_bottom(),
                    rect.right_bottom(),
                ] {
                    mesh.colored_vertex(corner, fill(corner).gamma_multiply(strength));
                }
                mesh.add_triangle(0, 1, 2);
                mesh.add_triangle(1, 3, 2);
                painter.add(mesh);
            }
            Self::Wide { art, soft: under } => {
                if let Some(under) = under {
                    soft(under);
                }
                let (place, focus) = if upright {
                    (wide, FOCUS_UPRIGHT)
                } else {
                    let width = (wide.width() * ART_SHARE)
                        .max(2.0 * wide.height())
                        .min(wide.width());
                    (wide.with_min_x(wide.right() - width), FOCUS_WIDE)
                };
                let uv = fill_uv(art.size_vec2(), place.size(), focus);
                let stops: &[(f32, f32)] = if upright {
                    &[(0.0, alpha), (1.0, alpha)]
                } else {
                    &[(0.0, 0.0), (ART_FADE, alpha), (1.0, alpha)]
                };
                painter
                    .with_clip_rect(rect)
                    .add(strip(art, place, uv, stops));
            }
        }
    }
}

/// What stands on the top of a stage's art.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Above {
    /// The bar with the destinations.
    Bar,
    /// A phone's status bar and two buttons with fills of their own.
    Buttons,
    /// Nothing: a launch has the window to itself.
    Nothing,
}

/// The scrim over a wide stage's art: under the bar, at the foot, and at the start side under the words, which
/// go as far as `words_end`.
pub(super) fn paint_scrim(ui: &Ui, rect: Rect, safe_top: f32, above: Above, words_end: f32) {
    let canvas = frame::canvas(ui.ctx());
    let Scrim { top, words } = scrim();
    let painter = ui.painter();
    if above == Above::Bar {
        painter.add(veil(rect, true, bar_stops(top, safe_top), canvas));
    }
    let h = rect.height();
    let foot = [
        (0.52, 0.0),
        (0.64, 0.14),
        (0.75, 0.42),
        (0.85, 0.76),
        (0.93, 0.95),
        (1.0, 1.0),
    ];
    painter.add(veil(rect, true, foot.map(|(at, a)| (at * h, a)), canvas));
    let end = words_end - rect.left();
    let side = side_stops(rect.width(), words, frame::is_narrow(ui.ctx()), end);
    painter.add(veil(rect, false, side, canvas));
}

/// The bar stands on this wherever the art goes up behind it.
fn bar_stops((edge, middle): (f32, f32), safe_top: f32) -> [(f32, f32); 5] {
    [
        (0.0, edge),
        (48.0 + safe_top, middle),
        (84.0 + safe_top, 0.34),
        (118.0 + safe_top, 0.10),
        (150.0 + safe_top, 0.0),
    ]
}

/// How many steps the side's scrim eases out in.
const SIDE_STEPS: usize = 10;

/// Constant under the words' column, then eased to nothing before the end side: where that starts and where
/// it ends. A narrow window's words take more of it, and so do words that `end` further out.
fn side_stops(width: f32, words: f32, narrow: bool, end: f32) -> [(f32, f32); SIDE_STEPS + 2] {
    let (from, to) = if narrow { (0.66, 1.0) } else { (0.38, 0.84) };
    let from = (end / width.max(1.0)).clamp(from, to - 0.2);
    std::array::from_fn(|n| match n {
        0 => (0.0, words * 1.16),
        _ => {
            let t = (n - 1) as f32 / SIDE_STEPS as f32;
            let eased = 1.0 - t * t * (3.0 - 2.0 * t);
            (egui::lerp(from..=to, t) * width, words * eased)
        }
    })
}

/// The scrim over an upright stage's art. The words bring their own, from `words_top` down, so a title that
/// wraps grows up over the art and stays readable.
pub(super) fn paint_scrim_upright(
    ui: &Ui,
    rect: Rect,
    safe_top: f32,
    above: Above,
    words_top: f32,
) {
    let canvas = frame::canvas(ui.ctx());
    let Scrim { top, words } = scrim();
    let painter = ui.painter();
    match above {
        Above::Bar => {
            painter.add(veil(rect, true, bar_stops(top, safe_top), canvas));
        }
        Above::Buttons => {
            let more = (safe_top - 44.0).max(0.0);
            let stops = [
                (0.0, top.0),
                (34.0 + more, 0.62),
                (72.0 + more, 0.22),
                (112.0 + more, 0.0),
            ];
            painter.add(veil(rect, true, stops, canvas));
        }
        Above::Nothing => {}
    }
    let h = rect.height();
    let foot = [(0.56, 0.0), (0.72, 0.28), (0.86, 0.72), (1.0, 1.0)];
    painter.add(veil(rect, true, foot.map(|(at, a)| (at * h, a)), canvas));
    let own = rect.with_min_y((words_top - 104.0).max(rect.top()));
    let down = own.height();
    let stops = [
        (0.0, 0.0),
        (30.0, 0.14),
        (64.0, 0.44),
        (100.0, words),
        (down.max(100.0), words),
    ];
    let clipped = painter.with_clip_rect(painter.clip_rect().intersect(rect));
    clipped.add(veil(own, true, stops, canvas));
}

/// Lets go of the pictures the stages hold for their fades. Drawn again, a stage shows its picture at once.
pub fn release_art(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove_by_type::<Fade>());
}

/// What a stage showed and shows, for the fade from one to the other.
#[derive(Clone)]
pub(super) struct Fade {
    /// The game it is about now.
    key: Id,
    pub now: Picture,
    pub was: Option<Picture>,
    since: f64,
    /// How far `now` has come, 1 when it stands.
    pub along: f32,
}

impl Fade {
    /// The fade of the stage `id`, which shows `picture` of the game `key` this frame. The first picture of
    /// a visit is there at once.
    pub(super) fn step(ctx: &egui::Context, id: Id, key: Id, picture: Picture) -> Self {
        let time = ctx.input(|i| i.time);
        let frame = ctx.cumulative_frame_nr();
        let seconds = f64::from(glass::ambient_ms(ctx).max(1)) / 1000.0;
        let seen_id = id.with("seen");
        let unseen = crate::gui::unseen(ctx);
        let fade = ctx.data_mut(|d| {
            let seen = d.get_temp::<u64>(seen_id);
            d.insert_temp(seen_id, frame);
            let kept = d
                .get_temp::<Self>(id)
                .filter(|_| seen.is_some_and(|seen| seen + 1 >= frame));
            let mut fade = kept.unwrap_or_else(|| Self {
                key,
                now: picture.clone(),
                was: None,
                since: time - seconds,
                along: 1.0,
            });
            let was = std::mem::replace(&mut fade.now, picture);
            if fade.key != key || !fade.now.fills_as(&was) {
                (fade.key, fade.since, fade.was) = (key, time, Some(was));
            }
            if unseen {
                // Whole for good: a later look does not take the fade up again.
                fade.since = time - seconds;
            }
            fade.along = ((time - fade.since) / seconds).clamp(0.0, 1.0) as f32;
            if fade.along >= 1.0 {
                fade.was = None;
            }
            d.insert_temp(id, fade.clone());
            fade
        });
        if fade.along < 1.0 {
            ctx.request_repaint();
        }
        fade
    }

    /// Paints the pictures over `rect`: the last one stays under the new until that covers it.
    pub(super) fn paint(&self, ui: &Ui, rect: Rect, upright: bool, wide: Rect) {
        if let Some(was) = &self.was {
            was.paint(ui, rect, upright, self.leaving(), wide);
        }
        self.now.paint(ui, rect, upright, self.along, wide);
    }

    /// How strong what it showed before still is.
    pub(super) fn leaving(&self) -> f32 {
        (2.0 * (1.0 - self.along)).min(1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// However far the words go, the scrim is whole under all of them and gone at the end side.
    #[test]
    fn the_sides_scrim_is_whole_as_far_as_the_words_go() {
        let words = 0.8;
        for (width, narrow) in [
            (960.0, false),
            (1280.0, false),
            (2560.0, false),
            (720.0, true),
        ] {
            for share in [0.0, 0.3, 0.5, 0.6] {
                let end = share * width;
                let stops = side_stops(width, words, narrow, end);
                assert!(
                    stops
                        .windows(2)
                        .all(|s| s[0].0 < s[1].0 && s[0].1 >= s[1].1)
                );
                assert!(
                    stops[1].0 >= end && stops[1].1 >= words,
                    "{width}, {narrow}: {end} in {stops:?}"
                );
                let last = stops[stops.len() - 1];
                assert!(last.0 <= width && last.1 == 0.0, "{stops:?}");
            }
        }
    }
}
