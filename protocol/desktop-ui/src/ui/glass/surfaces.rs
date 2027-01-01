//! Soft shadow nine-slices, the surfaces and controls of the design, the focus ring, feel springs, and
//! deferred painting.

use super::*;

/// The alpha of a rounded rectangle under a Gaussian, `blur` as CSS means it (sigma is half).
pub(super) fn bake_soft(size: Vec2, r: f32, blur: f32, hollow: bool) -> egui::ColorImage {
    // Half resolution holds a blur this soft, and keeps the bake well under a millisecond each.
    let scale = if blur >= 8.0 { 0.5 } else { 1.0 };
    let pad = blur;
    let w = (((size.x + 2.0 * pad) * scale).ceil() as usize).max(2);
    let h = (((size.y + 2.0 * pad) * scale).ceil() as usize).max(2);
    let mut alpha = vec![0.0f32; w * h];
    let half = size / 2.0;
    let center = vec2(w as f32, h as f32) / (2.0 * scale);
    for y in 0..h {
        for x in 0..w {
            let p = vec2((x as f32 + 0.5) / scale, (y as f32 + 0.5) / scale) - center;
            let q = vec2(p.x.abs() - half.x + r, p.y.abs() - half.y + r);
            let d = vec2(q.x.max(0.0), q.y.max(0.0)).length() + q.x.max(q.y).min(0.0) - r;
            alpha[y * w + x] = (0.5 - d * scale).clamp(0.0, 1.0);
        }
    }
    let sigma = (blur / 2.0 * scale).max(0.5);
    let reach = (sigma * 3.0).ceil() as isize;
    let weights: Vec<f32> = (-reach..=reach)
        .map(|i| (-(i as f32).powi(2) / (2.0 * sigma * sigma)).exp())
        .collect();
    let total: f32 = weights.iter().sum();
    let mut across = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            across[y * w + x] = (-reach..=reach)
                .zip(&weights)
                .map(|(i, k)| alpha[y * w + (x as isize + i).clamp(0, w as isize - 1) as usize] * k)
                .sum::<f32>()
                / total;
        }
    }
    let mut image = egui::ColorImage::filled([w, h], Color32::TRANSPARENT);
    for y in 0..h {
        for x in 0..w {
            let a: f32 = (-reach..=reach)
                .zip(&weights)
                .map(|(i, k)| {
                    across[(y as isize + i).clamp(0, h as isize - 1) as usize * w + x] * k
                })
                .sum::<f32>()
                / total;
            // A hollow shadow, as CSS's box-shadow: nothing under the shape itself.
            let a = if hollow {
                a * (1.0 - alpha[y * w + x])
            } else {
                a
            };
            let v = (a * 255.0).round() as u8;
            image.pixels[y * w + x] = Color32::from_rgba_premultiplied(v, v, v, v);
        }
    }
    image
}

/// A blurred rounded shape, drawn as a nine-slice of a bake kept for its radius and blur. A shape
/// too small for flat middles (a capsule under a wide blur) gets a bake of its own short side.
pub fn soft(out: &mut Vec<Shape>, ctx: &Context, rect: Rect, r: f32, blur: f32, color: Color32) {
    soft_shape(out, ctx, rect, r, blur, color, false);
}

/// [`soft`] with nothing under `rect` itself: a glow around a shape, in any order with its fill.
pub fn soft_around(
    out: &mut Vec<Shape>,
    ctx: &Context,
    rect: Rect,
    r: f32,
    blur: f32,
    color: Color32,
) {
    soft_shape(out, ctx, rect, r, blur, color, true);
}

/// How long a window keeps still before it counts as resting.
const WINDOW_REST_S: f64 = 0.25;

/// Whether the window's size changed in the last moments, as seen by the bakes that ask.
pub(super) fn window_resizing(ctx: &Context) -> bool {
    let id = Id::unique("nightjar-soft-window");
    let (size, now) = (ctx.content_rect().size(), ctx.input(|i| i.time));
    match ctx.data(|d| d.get_temp::<(Vec2, f64)>(id)) {
        Some((seen, since)) if seen == size => now - since < WINDOW_REST_S,
        Some(_) => {
            ctx.data_mut(|d| d.insert_temp(id, (size, now)));
            true
        }
        None => {
            ctx.data_mut(|d| d.insert_temp(id, (size, f64::NEG_INFINITY)));
            false
        }
    }
}

/// How many soft shadow/halo nine-slice bakes stay cached in `ctx.data` across window resizes.
const SOFT_BAKES_KEPT: usize = 32;

#[derive(Clone, Default)]
struct SoftBakeOrder(std::collections::VecDeque<Id>);

fn soft_bake_order_id() -> Id {
    Id::unique("nightjar-soft-order")
}

/// Forgets the soft bakes (a new renderer, Linux): they are baked again as they are drawn.
#[cfg_attr(windows, allow(dead_code))]
pub fn forget_soft(ctx: &Context) {
    ctx.data_mut(|d| {
        d.remove_by_type::<TextureHandle>();
        d.remove_by_type::<(TextureHandle, Vec2)>();
        d.remove_by_type::<SoftBakeOrder>();
    });
}

fn soft_shape(
    out: &mut Vec<Shape>,
    ctx: &Context,
    rect: Rect,
    r: f32,
    blur: f32,
    color: Color32,
    hollow: bool,
) {
    if blur <= 0.0 || color.a() == 0 || !rect.is_positive() {
        return;
    }
    let r = fit_radius(rect, r);
    let need = 2.0 * (r.max(blur) + 1.0);
    let baked = vec2(
        rect.width().min(need).round().max(1.0),
        rect.height().min(need).round().max(1.0),
    );
    let id = Id::unique((
        "nightjar-soft",
        r.round() as i32,
        blur.round() as i32,
        baked.x as i32,
        baked.y as i32,
        hollow,
    ));
    let latest_id = Id::unique((
        "nightjar-soft-latest",
        r.round() as i32,
        blur.round() as i32,
        hollow,
    ));
    let exact = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id));
    let (texture, baked) = match exact {
        Some(texture) => (texture, baked),
        None => {
            // A side under a wide blur follows the window; a drag would bake at each size on the
            // UI thread. It takes the last bake until the window rests, then its own.
            let stand_in = window_resizing(ctx)
                .then(|| ctx.data(|d| d.get_temp::<(egui::TextureHandle, Vec2)>(latest_id)))
                .flatten();
            match stand_in {
                Some(latest) => {
                    ctx.request_repaint_after(std::time::Duration::from_secs_f64(WINDOW_REST_S));
                    latest
                }
                None => {
                    let handle = ctx.load_texture(
                        "glass-soft",
                        bake_soft(baked, r.min(baked.x / 2.0).min(baked.y / 2.0), blur, hollow),
                        egui::TextureOptions::LINEAR,
                    );
                    ctx.data_mut(|d| {
                        d.insert_temp(id, handle.clone());
                        d.insert_temp(latest_id, (handle.clone(), baked));
                        let mut order = d
                            .get_temp::<SoftBakeOrder>(soft_bake_order_id())
                            .unwrap_or_default();
                        order.0.push_back(id);
                        while order.0.len() > SOFT_BAKES_KEPT {
                            if let Some(evict) = order.0.pop_front() {
                                d.remove::<egui::TextureHandle>(evict);
                            }
                        }
                        d.insert_temp(soft_bake_order_id(), order);
                    });
                    (handle, baked)
                }
            }
        }
    };
    let pad = blur;
    let (mid_x, mid_y) = (
        slice_middle(rect.x_range(), baked.x),
        slice_middle(rect.y_range(), baked.y),
    );
    let xs = [rect.left() - pad, mid_x.0, mid_x.1, rect.right() + pad];
    let ys = [rect.top() - pad, mid_y.0, mid_y.1, rect.bottom() + pad];
    let (us, vs) = ([0.0, 0.5, 0.5, 1.0], [0.0, 0.5, 0.5, 1.0]);
    let mut mesh = Mesh::with_texture(texture.id());
    for j in 0..4 {
        for i in 0..4 {
            mesh.vertices.push(Vertex {
                pos: pos2(xs[i], ys[j]),
                uv: pos2(us[i], vs[j]),
                color,
            });
        }
    }
    for j in 0..3u32 {
        for i in 0..3u32 {
            let a = j * 4 + i;
            mesh.indices.extend([a, a + 1, a + 5, a, a + 5, a + 4]);
        }
    }
    out.push(Shape::mesh(mesh));
}

/// Where a nine-slice's stretching middle runs along one side. A side that rounded up for its bake
/// is shorter than the bake: its two halves meet at the centre and never overlap, since an overlap
/// paints the blur twice and shows as a bright line out to the bake's edge.
pub(super) fn slice_middle(side: egui::Rangef, baked: f32) -> (f32, f32) {
    if side.span() >= baked {
        (side.min + baked / 2.0, side.max - baked / 2.0)
    } else {
        (side.center(), side.center())
    }
}

/// The ring's width and gap: the TV's (`focus.ringWidthTv`, `focus.gapTv`) on an Apple TV, read
/// from across a room.
fn ring_width(ctx: &Context) -> f32 {
    if crate::ui::safe_area::is_tv(ctx) {
        t::FOCUS_RING_WIDTH_TV
    } else {
        t::FOCUS_RING_WIDTH
    }
}

fn ring_gap(ctx: &Context) -> f32 {
    if crate::ui::safe_area::is_tv(ctx) {
        t::FOCUS_GAP_TV
    } else {
        t::FOCUS_GAP
    }
}

/// How far the ring stands out of what has the focus, to keep it clear of a scroll area's edge.
pub fn focus_reach(ctx: &Context) -> f32 {
    if high_contrast() {
        t::HC_FOCUS_GAP + t::HC_FOCUS_RING_WIDTH
    } else {
        ring_gap(ctx) + ring_width(ctx)
    }
}

/// A contrasting gap and a crisp outline stay legible on artwork and solid fills.
pub fn focus(out: &mut Vec<Shape>, ctx: &Context, rect: Rect, r: f32, on_moon: bool) {
    if !crate::ui::safe_area::shows_ring(ctx) {
        return;
    }
    let r = r.min(rect.height() / 2.0).min(rect.width() / 2.0);
    let (ring, width, gap, gap_color) = if high_contrast() {
        (
            t::HC_FOCUS_RING_COLOR,
            t::HC_FOCUS_RING_WIDTH,
            t::HC_FOCUS_GAP,
            Color32::BLACK,
        )
    } else {
        let ring = if on_moon {
            shade::FOCUS_RING_COLOR_ON_MOON
        } else {
            shade::FOCUS_RING_COLOR
        };
        (
            ring.get(),
            ring_width(ctx),
            ring_gap(ctx),
            shade::FOCUS_GAP_COLOR.get(),
        )
    };
    let gap_rect = rect.expand(gap);
    rim(out, ctx, gap_rect, r + gap, gap, &|_| gap_color);
    let ring_rect = rect.expand(gap + width);
    rim(out, ctx, ring_rect, r + gap + width, width, &|_| ring);
}

/// High contrast's edge around everything that is a thing of its own, `width` wide.
fn hc_rim(out: &mut Vec<Shape>, ctx: &Context, rect: Rect, r: f32, width: f32) {
    rim(out, ctx, rect, r, width, &|_| t::HC_COLOR_RIM);
}

/// A material of the design, opaque on every renderer: a control is a flat fill without an edge; a
/// panel or menu stands one step up with a hairline. High contrast is black with a strong edge.
pub fn surface(out: &mut Vec<Shape>, ctx: &Context, rect: Rect, r: f32, material: Material) {
    if let Some(p) = crate::theme::plugin::active()
        && !high_contrast()
    {
        let control = matches!(material, Material::Chrome | Material::Chip);
        let r = if control {
            crate::theme::plugin::control(r, rect.height())
        } else {
            crate::theme::plugin::corner(r)
        };
        let fill = if control {
            *crate::theme::SURFACE_HIGH
        } else {
            *crate::theme::SURFACE
        };
        solid(out, ctx, rect, r, fill);
        // A panel or menu floats over cards of its own colour, so it keeps a hairline in every look.
        let line = p.shape.line.max(u8::from(!control));
        if line > 0 {
            rim(out, ctx, rect, r, f32::from(line), &|_| {
                *crate::theme::OUTLINE_VARIANT
            });
        }
        return;
    }
    let r = r.min(match material {
        Material::Chrome | Material::Chip => {
            crate::theme::plugin_metrics::control(t::RADIUS_CONTROL)
        }
        Material::Panel => crate::theme::plugin_metrics::surface(t::RADIUS_SHEET),
        Material::Menu => crate::theme::plugin_metrics::surface(t::RADIUS_GROUP),
    });
    if high_contrast() {
        solid(out, ctx, rect, r, t::HC_COLOR_NIGHT);
        hc_rim(out, ctx, rect, r, 2.0);
        return;
    }
    match material {
        Material::Chrome | Material::Chip => {
            solid(out, ctx, rect, r, shade::TINT_CONTROL_FILL.get());
        }
        Material::Panel | Material::Menu => {
            solid(out, ctx, rect, r, shade::POPOVER_FILL.get());
            let edge = shade::POPOVER_SEPARATOR.get();
            rim(out, ctx, rect, r, 1.0, &|_| edge);
        }
    }
}

pub use surface as without_backdrop;

#[cfg(test)]
fn tinted_id() -> Id {
    Id::unique("nightjar-glass-tinted")
}

/// Notes where a group went this pass, for the tests that count the cards of a page ([`tinted`]).
#[cfg(test)]
fn note_tint(ctx: &Context, rect: Rect) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| {
        let noted = d.get_temp_mut_or_default::<(u64, Vec<Rect>)>(tinted_id());
        if noted.0 != pass {
            *noted = (pass, Vec::new());
        }
        noted.1.push(rect);
    });
}

/// Where groups went this pass, so far.
#[cfg(test)]
pub fn tinted(ctx: &Context) -> Vec<Rect> {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<(u64, Vec<Rect>)>(tinted_id()))
        .filter(|(at, _)| *at == pass)
        .map(|(_, rects)| rects)
        .unwrap_or_default()
}

/// A surface on the page: a group of rows, a PC's card. The ramp's step sets it off at night; a
/// hairline does where the step is small (by day) or its fill is the page's own (OLED black).
pub fn group(out: &mut Vec<Shape>, ctx: &Context, rect: Rect, r: f32, fill: Color32) {
    #[cfg(test)]
    note_tint(ctx, rect);
    let r =
        crate::theme::plugin::corner(r.min(crate::theme::plugin_metrics::surface(t::RADIUS_GROUP)))
            .min(rect.height() * 0.5);
    if high_contrast() {
        solid(out, ctx, rect, r, t::HC_COLOR_NIGHT);
        hc_rim(out, ctx, rect, r, 1.5);
        return;
    }
    let base = if fill.a() == 255 {
        fill
    } else {
        shade::TINT_GROUP_FILL.get()
    };
    solid(out, ctx, rect, r, base);
    if look() == Look::Day || base == shade::COLOR_CANVAS.get() {
        let edge = shade::TINT_GROUP_RIM.get();
        rim(out, ctx, rect, r, 1.0, &|_| edge);
    }
}

pub fn control(out: &mut Vec<Shape>, ctx: &Context, rect: Rect, r: f32) {
    surface(out, ctx, rect, r, Material::Chrome);
}

pub fn on_play() -> Color32 {
    if crate::theme::plugin::art_page() {
        return *crate::theme::NIGHT;
    }
    *crate::theme::ON_MOON
}

/// The primary action: a flat ruby.
pub fn play(out: &mut Vec<Shape>, ctx: &Context, rect: Rect, r: f32) {
    let r = if crate::theme::plugin::active().is_some() {
        r
    } else {
        r.min(crate::theme::plugin_metrics::control(t::RADIUS_CONTROL))
    };
    let fill = if crate::theme::plugin::art_page() {
        *crate::theme::ON_SURFACE
    } else {
        *crate::theme::MOON
    };
    solid(out, ctx, rect, r, fill);
    if high_contrast() {
        hc_rim(out, ctx, rect, r, 1.5);
    }
}

/// A cover's one hairline, so art as dark or as light as the page keeps its edge.
pub fn cover_finish(out: &mut Vec<Shape>, ctx: &Context, rect: Rect, r: f32) {
    if high_contrast() {
        hc_rim(out, ctx, rect, r, 1.5);
        return;
    }
    let edge = shade::COVER_RIM.get();
    rim(out, ctx, rect, r, 1.0, &|_| edge);
}

/// How a control or cover feels this frame: the current input and eased visual feedback.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Feel {
    pub hovered: bool,
    pub focused: bool,
    pub pressed: bool,
    pub scale: f32,
    pub lift: f32,
}

/// The states of `response` and their target scale: `focus_scale` on focus, `hover_scale`
/// under the pointer, the press scale while held. With reduced motion nothing scales.
pub fn feel(ctx: &Context, response: &egui::Response, focus_scale: f32, hover_scale: f32) -> Feel {
    let (hovered, focused, pressed) = (
        crate::ui::safe_area::shows_hover(ctx, response.hovered()),
        response.has_focus(),
        response.is_pointer_button_down_on(),
    );
    let target = if !spring::motion(ctx) {
        t::REDUCED_FOCUS_SCALE
    } else if pressed {
        t::PRESS_SCALE
    } else if focused && crate::ui::safe_area::shows_focus(ctx) {
        crate::theme::plugin::active().map_or(focus_scale, |p| p.grow)
    } else if hovered {
        hover_scale
    } else {
        1.0
    };
    let scale = spring::glide(ctx, response.id.with("feel"), target);
    let lift = spring::glide(
        ctx,
        response.id.with("lift"),
        if pressed { 2.0 } else { f32::from(hovered) },
    );
    Feel {
        lift,
        hovered,
        focused,
        pressed,
        scale,
    }
}

pub(super) fn deferred_id() -> Id {
    Id::unique("nightjar-glass-deferred")
}

fn push_deferred(ui: &Ui, clip: Rect, shapes: Vec<Shape>) {
    ui.ctx().data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<(Rect, Vec<Shape>)>>(deferred_id())
            .push((clip, shapes));
    });
}

/// Shapes to paint after the rest of the page: a lifted cover rises over its neighbours.
pub fn defer(ui: &Ui, shapes: Vec<Shape>) {
    push_deferred(ui, ui.clip_rect(), shapes);
}

/// [`defer`] for what has the focus: its ring may reach past the scroll area, whose edge would cut it
/// straight. A focused thing has been scrolled into view, so nothing else shows over its neighbours.
pub fn defer_focused(ui: &Ui, shapes: Vec<Shape>) {
    let clip = ui.clip_rect().expand(focus_reach(ui.ctx()));
    push_deferred(ui, clip, shapes);
}

/// What is deferred so far, left in place.
pub fn deferred(ctx: &Context) -> Vec<(Rect, Vec<Shape>)> {
    ctx.data(|d| d.get_temp(deferred_id())).unwrap_or_default()
}

/// What is deferred so far, taken away, for a test to look at.
#[cfg(test)]
pub fn take_deferred(ui: &Ui) -> Vec<(Rect, Vec<Shape>)> {
    ui.ctx().data_mut(|d| {
        std::mem::take(d.get_temp_mut_or_default::<Vec<(Rect, Vec<Shape>)>>(deferred_id()))
    })
}

/// Paints what was deferred, each in the clip it was asked for in.
pub fn flush_deferred(ui: &Ui) {
    let deferred = ui.ctx().data_mut(|d| {
        std::mem::take(d.get_temp_mut_or_default::<Vec<(Rect, Vec<Shape>)>>(deferred_id()))
    });
    for (clip, shapes) in deferred {
        ui.painter().with_clip_rect(clip).extend(shapes);
    }
}
