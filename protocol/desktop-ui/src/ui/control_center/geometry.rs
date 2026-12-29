//! Where the Control Center's surfaces stand: the row low in the middle of the window over the game, a sheet
//! across the bottom of an upright phone, and the panel of a page at the right, as high as its page. What a
//! device keeps at its edges stays clear, as does the edge of a TV's picture.

use egui::{Context, Rect, pos2, vec2};
use nightjar_policy::control_center::{self as model, Placement};
use nightjar_policy::viewport_scale::FormFactor;

use super::super::safe_area::{self, SafeAreaInsets};
use super::super::{design_tokens as tokens, space};

/// Between a surface and the edges of the window.
const FLOAT: f32 = space::M;
/// The same at the bottom of a phone, whose own bar is there.
const FLOAT_PHONE: f32 = space::XXL;
/// The same on a TV, which may cut its picture's edges.
const TV_MARGIN: egui::Vec2 = vec2(tokens::LAYOUT_SAFE_TV, 27.0);
/// A window lower than this takes the compact measures: TVs and handhelds.
pub(super) const COMPACT_HEIGHT: f32 = 600.0;
/// The panel's width; a narrower window gives it all it has.
const PANEL_W: f32 = tokens::SIZE_CONTROL_CENTER_WIDTH;
/// The part of the window's height the panel takes at most, and what it may take of a low one.
const PART: f32 = 0.72;
const LOW: f32 = 440.0;

/// Where a page's panel is in a window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub placement: Placement,
    /// The whole panel, clear of the window's edges.
    pub panel: Rect,
    /// The header and the scrolling page, inside the panel's margin.
    pub content: Rect,
    /// Less air, for a TV or a handheld.
    pub compact: bool,
}

/// The part of the window the surfaces may stand in, inside their margins.
#[derive(Clone, Copy, Debug)]
pub(super) struct Room {
    pub rect: Rect,
    /// How high the window is, or the pane of a folded one.
    pub window: f32,
    pub placement: Placement,
    pub form: FormFactor,
    pub compact: bool,
}

impl Room {
    fn of(area: Rect, form: FormFactor, safe: SafeAreaInsets) -> Self {
        let placement = model::placement(form, area.width(), area.height());
        let margin = if form == FormFactor::Tv {
            TV_MARGIN
        } else {
            vec2(FLOAT, FLOAT)
        };
        let below = match placement {
            Placement::Sheet => FLOAT_PHONE,
            Placement::Dock => margin.y,
        };
        let min = area.min + vec2(margin.x.max(safe.left), margin.y.max(safe.top));
        let max = area.max - vec2(margin.x.max(safe.right), below.max(safe.bottom));
        Self {
            rect: Rect::from_min_max(min, max.max(min)),
            window: area.height(),
            placement,
            form,
            compact: area.height() < COMPACT_HEIGHT,
        }
    }

    pub fn tv(&self) -> bool {
        self.form == FormFactor::Tv
    }

    /// The least a target measures here.
    pub fn target(&self) -> f32 {
        if self.tv() {
            1.5 * tokens::LAYOUT_TOUCH_MIN
        } else {
            tokens::LAYOUT_TOUCH_MIN
        }
    }

    /// The panel of a page that needs `height`, or as high as it may become.
    fn panel(&self, height: Option<f32>) -> Geometry {
        let most = match self.placement {
            Placement::Dock => (PART * self.window).max(LOW),
            Placement::Sheet => tokens::SHEET_DETENT_MEDIUM * self.window,
        }
        .min(self.rect.height())
        .round();
        let width = match self.placement {
            Placement::Dock => PANEL_W.min(self.rect.width()),
            Placement::Sheet => self.rect.width(),
        };
        let size = vec2(width, height.map_or(most, |height| height.min(most)));
        let panel = Rect::from_min_max(self.rect.max - size, self.rect.max);
        let pad = match self.compact {
            true => vec2(space::L, 14.0),
            false => vec2(space::L, space::L),
        };
        Geometry {
            placement: self.placement,
            panel,
            content: panel.shrink2(pad),
            compact: self.compact,
        }
    }
}

/// The panel at its highest in a desktop window.
pub fn geometry(screen: Rect) -> Geometry {
    geometry_for(screen, FormFactor::Desktop, SafeAreaInsets::ZERO, None)
}

/// The panel on `screen`, clear of what the device keeps at its edges (`safe`), `height` points high where
/// its page is known. A longer page scrolls.
pub fn geometry_for(
    screen: Rect,
    form: FormFactor,
    safe: SafeAreaInsets,
    height: Option<f32>,
) -> Geometry {
    Room::of(screen, form, safe).panel(height)
}

/// Where the surfaces stand in the window `ctx` draws. An iPhone Duo half open keeps them to one side of the
/// fold: the pane below it while the phone stands with the picture above, else the one at its right.
pub(super) fn room(ctx: &Context) -> Room {
    let screen = ctx.content_rect();
    let safe = safe_area::safe_area(ctx);
    let form = if safe_area::is_tv(ctx) {
        FormFactor::Tv
    } else {
        safe_area::form_factor(ctx)
    };
    let pane = safe_area::duo(ctx).and_then(|duo| {
        let below = duo.lower_pane(screen);
        let below = below.map(|pane| (pane, SafeAreaInsets { top: 0.0, ..safe }));
        below.or_else(|| {
            Some((
                duo.right_pane(screen)?,
                SafeAreaInsets { left: 0.0, ..safe },
            ))
        })
    });
    let (area, safe) = pane.unwrap_or((screen, safe));
    Room::of(area, form, safe)
}

pub(super) fn placed(ctx: &Context, height: Option<f32>) -> Geometry {
    room(ctx).panel(height)
}

/// `size` low in the middle of `room`, on whole points.
pub(super) fn low(room: &Room, size: egui::Vec2) -> Rect {
    let left = (room.rect.center().x - size.x / 2.0).round();
    let min = pos2(left, room.rect.bottom() - size.y);
    Rect::from_min_size(min, size)
}
