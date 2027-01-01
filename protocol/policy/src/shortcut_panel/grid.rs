//! Shared hit rectangles for direct contacts. All dimensions include the touch target.

use super::{Controller, Placement, Target};
use crate::panel_follow::Rect;

#[derive(Default, Debug)]
pub struct Grid {
    pub bounds: Rect,
    pub targets: Vec<(Rect, Target)>,
    viewport: Option<([f32; 2], Rect, u64)>,
    pub drawing: bool,
    pub compact: bool,
    pub brush_size: Option<Rect>,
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
        self.brush_size = None;
        self.drawing = false;
        if !state.visible() || safe.w < 158. || safe.h < 160. {
            return;
        }
        let Some(layout) = state.panel.active() else {
            return;
        };
        let popup = state.popup.is_some();
        let short = safe.h < 520.;
        let margin = if short { 4. } else { 14. };
        let side = |w| {
            if state.panel.placement == Placement::Right {
                safe.x + safe.w - margin - w
            } else {
                safe.x + margin
            }
        };
        let pinned = |h: f32| {
            (safe.y + safe.h * state.pinned_y - h / 2.)
                .clamp(safe.y, (safe.y + safe.h - h).max(safe.y))
        };
        if state.folded && !popup {
            self.bounds = Rect {
                x: side(48.),
                y: pinned(64.),
                w: 48.,
                h: 64.,
            };
            self.targets.push((self.bounds, Target::Handle));
            return;
        }
        self.compact = short || popup || safe.w < 520.;
        let compact = self.compact;
        let width = (if popup && !short {
            288_f32
        } else if compact {
            262.
        } else {
            212.
        })
        .min(safe.w - 2. * margin);
        let gap = if short { 4. } else { 6. };
        let pad = if short { 6. } else { 8. };
        let inner = width - 2. * pad;
        let group = state
            .group
            .and_then(|i| layout.buttons.get(i))
            .map_or("", |b| b.id.as_str());
        let positions = layout.positions(group);
        let mut y = if short { 44. } else { 48. };
        let footer = if short { 48. } else { 58. };
        let room = safe.h - 2. * margin - y - footer;
        self.drawing = !state.layouts
            && positions.len() == 9
            && inner >= 200. - 4.
            && room
                >= if short {
                    212.
                } else if compact {
                    258.
                } else {
                    368.
                }
            && positions
                .iter()
                .zip([
                    "undo", "redo", "minus", "plus", "brush", "eraser", "hand", "dropper", "line",
                ])
                .all(|(&i, icon)| {
                    let b = &layout.buttons[i];
                    b.icon == icon && b.width == 0.10 && b.height == 0.055
                });
        let mut pages = 1;
        if self.drawing {
            let combos: &[&[usize]] = if compact {
                &[&[0, 1, 6], &[2, 3], &[4, 5, 7], &[8]]
            } else {
                &[&[0, 1], &[2, 3], &[4, 5], &[6, 7], &[8]]
            };
            let heights: &[f32] = if short {
                &[56., 44., 56., 44.]
            } else if compact {
                &[68., 48., 68., 48.]
            } else {
                &[66., 54., 78., 78., 55.]
            };
            for (&row, &h) in combos.iter().zip(heights) {
                let gap_x = if !compact && row[0] == 0 { 0. } else { gap };
                let w = (inner - (row.len() - 1) as f32 * gap_x) / row.len() as f32;
                if row[0] == 2 {
                    self.brush_size = Some(Rect {
                        x: pad,
                        y,
                        w: inner,
                        h,
                    });
                }
                for (col, &i) in row.iter().enumerate() {
                    let (x, w) = if row[0] == 2 {
                        (if col == 0 { pad } else { pad + inner - 50. }, 50.)
                    } else {
                        (pad + col as f32 * (w + gap_x), w)
                    };
                    self.targets
                        .push((Rect { x, y, w, h }, Target::Button(positions[i])));
                }
                y += h + gap;
            }
        } else {
            let items = if state.layouts {
                std::iter::once(Target::Edit)
                    .chain((0..state.panel.layouts.len()).map(Target::Layout))
                    .collect::<Vec<_>>()
            } else {
                positions.into_iter().map(Target::Button).collect()
            };
            let cols = if state.layouts {
                1
            } else if compact && inner >= 3. * 48. + 2. * gap {
                3
            } else {
                2
            };
            let cell = (inner - (cols - 1) as f32 * gap) / cols as f32;
            let mut rows = vec![Vec::new()];
            let start = y;
            let mut col = 0;
            let mut row_h = 48_f32;
            for target in items {
                let (span, h) = if let Target::Button(i) = target {
                    let b = &layout.buttons[i];
                    let natural = if short {
                        48.
                    } else if b.icon.is_empty() {
                        50.
                    } else {
                        74.
                    };
                    (
                        (if b.width >= 0.15 { 2 } else { 1 }).min(cols),
                        (natural * b.height / 0.055).clamp(48., room.clamp(48., 96.)),
                    )
                } else {
                    (1, 48.)
                };
                if col + span > cols {
                    col = 0;
                    y += row_h + gap;
                    row_h = 48.;
                }
                if y + h > start + room && y > start {
                    rows.push(Vec::new());
                    col = 0;
                    y = start;
                    row_h = 48.;
                }
                row_h = row_h.max(h);
                let r = Rect {
                    x: pad + col as f32 * (cell + gap),
                    y,
                    w: span as f32 * (cell + gap) - gap,
                    h,
                };
                rows.last_mut().unwrap().push((r, target));
                col += span;
            }
            pages = rows.len();
            let page = &rows[state.page % pages];
            y = page
                .iter()
                .map(|(r, _)| r.y + r.h + gap)
                .fold(start, f32::max);
            self.targets.extend_from_slice(page);
        }
        let height = y + footer;
        let (x, top) = if let Some([nx, ny]) = state.popup {
            let right = nx * screen[0] + 12.;
            let x = if right + width <= safe.x + safe.w {
                right
            } else {
                nx * screen[0] - width - 12.
            };
            (
                x.clamp(safe.x, safe.x + safe.w - width),
                (ny * screen[1] - height / 2.)
                    .clamp(safe.y, (safe.y + safe.h - height).max(safe.y)),
            )
        } else {
            (side(width), pinned(height))
        };
        self.bounds = Rect {
            x,
            y: top,
            w: width,
            h: height,
        };
        let mut add = |x, y, w, h, target| self.targets.push((Rect { x, y, w, h }, target));
        add(0., 0., 44., 44., Target::Move);
        add(44., 0., width - 88., 44., Target::Layouts);
        add(width - 44., 0., 44., 44., Target::Close);
        let next = if pages > 1 { 48. } else { 0. };
        if pages > 1 {
            add(width - next, y, next, 48., Target::Next);
        }
        add(0., y, width - next, footer, Target::PencilOnly);
        for r in self
            .targets
            .iter_mut()
            .map(|(r, _)| r)
            .chain(self.brush_size.iter_mut())
        {
            r.x += x;
            r.y += top;
        }
    }
}
