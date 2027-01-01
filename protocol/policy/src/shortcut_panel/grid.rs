//! Shared hit rectangles for direct contacts. All dimensions include the touch target.

use super::{Controller, Placement, Target};
use crate::panel_follow::Rect;

#[derive(Default, Debug)]
pub struct Grid {
    pub bounds: Rect,
    pub targets: Vec<(Rect, Target)>,
    viewport: Option<([f32; 2], Rect, u64)>,
}

impl Grid {
    pub fn hit(&self, pos: [f32; 2]) -> Target {
        let contains =
            |r: Rect| pos[0] >= r.x && pos[0] < r.x + r.w && pos[1] >= r.y && pos[1] < r.y + r.h;
        if !contains(self.bounds) {
            return Target::Outside;
        }
        self.targets
            .iter()
            .find(|(r, _)| contains(*r))
            .map_or(Target::Padding, |(_, t)| *t)
    }

    /// Several contacts can arrive between two paints. After switching layouts
    /// the next contact must see the new buttons, even before the next paint.
    pub fn refresh(&mut self, state: &Controller) {
        if let Some((screen, safe, revision)) = self.viewport
            && revision != state.revision
        {
            self.arrange(state, screen, safe);
        }
    }

    /// Build only when the view changes. Coordinates include safe-area insets.
    pub fn arrange(&mut self, state: &Controller, screen: [f32; 2], safe: Rect) {
        self.viewport = Some((screen, safe, state.revision));
        self.targets.clear();
        self.bounds = Rect::default();
        if !state.visible() || safe.w < 160. || safe.h < 160. {
            return;
        }
        let Some(layout) = state.panel.active() else {
            return;
        };
        let right = state.panel.placement == Placement::Right;
        let popup = state.popup.is_some();
        let short = safe.h < 520.;
        let margin = if short { 6. } else { 10. };
        let gap = if short { 4. } else { 6. };
        let side = |w| {
            if right {
                safe.x + safe.w - margin - w
            } else {
                safe.x + margin
            }
        };
        if state.folded && !popup {
            self.bounds = Rect {
                x: side(48.),
                y: safe.y + (safe.h - 60.) * 0.5,
                w: 48.,
                h: 60.,
            };
            self.targets.push((self.bounds, Target::Handle));
            return;
        }
        let max_width = (safe.w - 2. * margin).max(144.);
        let width = (if state.layouts || popup {
            284_f32
        } else if short {
            244.
        } else {
            212.
        })
        .min(max_width);
        let inner = width - 2. * gap;
        let columns = if state.layouts {
            1
        } else if (short || popup) && inner >= 3. * 48. + 2. * gap {
            3
        } else {
            2
        };
        let cell = (inner - (columns - 1) as f32 * gap) / columns as f32;
        let group = state
            .group
            .and_then(|i| layout.buttons.get(i))
            .map_or("", |b| b.id.as_str());
        let mut items: Vec<_> = if state.layouts {
            (0..state.panel.layouts.len()).map(Target::Layout).collect()
        } else {
            layout
                .positions(group)
                .into_iter()
                .map(Target::Button)
                .collect()
        };
        let row_height = if short { 48. } else { 60. };
        let room = safe.h - 2. * margin - 96. - gap;
        let mut pages = vec![Vec::new()];
        let mut col = 0;
        let mut y = 0.;
        let mut row_h = 48_f32;
        for target in items.drain(..) {
            let (span, h) = match target {
                Target::Button(i) => {
                    let b = &layout.buttons[i];
                    let span = if b.width >= 0.15 { 2 } else { 1 };
                    let h = (row_height * b.height / 0.055).clamp(48., room.clamp(48., 96.));
                    (span.min(columns), h)
                }
                _ => (1, 48.),
            };
            if col + span > columns {
                col = 0;
                y += row_h + gap;
                row_h = 48.;
            }
            if y + h > room && y > 0. {
                if col != 0 {
                    // A tall neighbour starts a fresh page rather than overlap the footer.
                    col = 0;
                }
                pages.push(vec![]);
                y = 0.;
                row_h = 48.;
            }
            row_h = row_h.max(h);
            let r = Rect {
                x: gap + col as f32 * (cell + gap),
                y: 48. + y,
                w: span as f32 * (cell + gap) - gap,
                h,
            };
            pages.last_mut().unwrap().push((r, target));
            col += span;
        }
        let page = &pages[state.page % pages.len()];
        let content = page.iter().map(|(r, _)| r.y + r.h).fold(48_f32, f32::max);
        let height = content + gap + 48.;
        let (x, y) = if let Some([nx, ny]) = state.popup {
            let x = nx * screen[0] + 12.;
            let x = if x + width <= safe.x + safe.w {
                x
            } else {
                nx * screen[0] - width - 12.
            };
            (
                x.clamp(safe.x, safe.x + safe.w - width),
                (ny * screen[1] - height / 2.)
                    .clamp(safe.y, (safe.y + safe.h - height).max(safe.y)),
            )
        } else {
            (side(width), safe.y + (safe.h - height) / 2.)
        };
        self.bounds = Rect {
            x,
            y,
            w: width,
            h: height,
        };
        self.targets.extend(page.iter().map(|&(mut r, t)| {
            r.x += x;
            r.y += y;
            (r, t)
        }));
        let mut bar = |offset, w, y, target| {
            self.targets.push((
                Rect {
                    x: x + offset,
                    y,
                    w,
                    h: 48.,
                },
                target,
            ))
        };
        bar(0., width - 48., y, Target::Layouts);
        bar(width - 48., 48., y, Target::Close);
        let footer = y + height - 48.;
        let mut available = width;
        if pages.len() > 1 {
            available -= 48.;
            bar(available, 48., footer, Target::Next);
        }
        if !popup {
            available -= 48.;
            bar(available, 48., footer, Target::Move);
        }
        bar(0., available, footer, Target::PencilOnly);
    }
}
