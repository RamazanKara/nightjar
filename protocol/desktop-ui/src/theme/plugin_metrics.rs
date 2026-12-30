//! The design's gaps and corners as the launcher's look sets them, and Nightjar's own (`own`, a
//! design token) without one. They read the state the palette reads, so video, pairing, dialogs and
//! the way back leave both together.
//!
//! What a finger or a remote aims at, the safe area and the type keep their size in every look.

use super::plugin::active;

/// Between two things, or from a thing to the edge around it. Whole points, so edges stay sharp.
pub(crate) fn gap(own: f32) -> f32 {
    active().map_or(own, |p| (own * p.spacing).round())
}

/// A button, a field, a row's fill.
pub(crate) fn control(own: f32) -> f32 {
    active().map_or(own, |p| p.control_corner())
}

/// Something inside a control, such as a segment: the corner that runs along the control's.
pub(crate) fn inset(own: f32) -> f32 {
    active().map_or(own, |p| (p.control_corner() - 4.0).max(0.0))
}

/// A group of rows, a card, a menu.
pub(crate) fn surface(own: f32) -> f32 {
    active().map_or(own, |p| f32::from(p.shape.surface))
}

pub(crate) fn cover(own: f32) -> f32 {
    active().map_or(own, |p| f32::from(p.shape.cover))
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
