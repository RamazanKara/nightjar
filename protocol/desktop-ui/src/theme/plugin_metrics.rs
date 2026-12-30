//! The design's gaps and corners as the launcher's look sets them, and Nightjar's own (`own`, a
//! design token) without one. They read the state the palette reads, so video, pairing, dialogs and
//! the way back leave both together.
//!
//! What a finger or a remote aims at, the safe area and the type keep their size in every look.

use std::cell::Cell;

use super::plugin::Prepared;
use crate::ui::design_tokens as t;

/// What a page asks for hundreds of times a frame, apart from the rest of the look.
#[derive(Clone, Copy)]
struct Sizes {
    spacing: f32,
    control: f32,
    surface: f32,
    cover: f32,
}

thread_local! {
    static SIZES: Cell<Option<Sizes>> = const { Cell::new(None) };
}

/// [`super::plugin::set`] keeps the sizes with the look they belong to.
pub(super) fn set(look: Option<&Prepared>) {
    SIZES.set(look.map(|p| Sizes {
        spacing: p.spacing,
        control: p.control_corner(),
        surface: f32::from(p.shape.surface),
        cover: f32::from(p.shape.cover),
    }));
}

/// Between two things, or from a thing to the edge around it. Whole points, so edges stay sharp, and
/// never less than the focus ring of a TV needs, where Nightjar's own gap has that room.
pub(crate) fn gap(own: f32) -> f32 {
    const RING: f32 = t::FOCUS_GAP_TV + t::FOCUS_RING_WIDTH_TV;
    SIZES
        .get()
        .map_or(own, |p| (own * p.spacing).round().max(own.min(RING)))
}

/// A button, a field, a row's fill.
pub(crate) fn control(own: f32) -> f32 {
    SIZES.get().map_or(own, |p| p.control)
}

/// Something inside a control, such as a segment: the corner that runs along the control's.
pub(crate) fn inset(own: f32) -> f32 {
    SIZES.get().map_or(own, |p| (p.control - 4.0).max(0.0))
}

/// A group of rows, a card, a menu.
pub(crate) fn surface(own: f32) -> f32 {
    SIZES.get().map_or(own, |p| p.surface)
}

pub(crate) fn cover(own: f32) -> f32 {
    SIZES.get().map_or(own, |p| p.cover)
}

pub(crate) fn control_u8(own: u8) -> u8 {
    control(f32::from(own)) as u8
}

pub(crate) fn inset_u8(own: u8) -> u8 {
    inset(f32::from(own)) as u8
}

pub(crate) fn surface_u8(own: u8) -> u8 {
    surface(f32::from(own)) as u8
}
