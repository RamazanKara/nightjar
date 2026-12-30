//! Alternate placements for the same Stage, its artwork and its actions. Measure all
//! words before reserving the action row so a language change never covers a button.

use super::*;
use nightjar_policy::game_info::cache::Facts as Details;
use nightjar_policy::plugin::{At, Facts, Look as Recipe, Page, Picture as Format, Stage as Kind};

impl Stage<'_> {
    pub(in crate::ui) fn on_page(
        self,
        ui: &mut Ui,
        limit: Option<f32>,
        recipe: Option<&Recipe>,
        game: bool,
        details: Option<&Details>,
    ) -> Placed {
        let Some(recipe) = recipe else {
            return self.show_above(ui, limit);
        };
        let page = if game {
            &recipe.parts.game
        } else {
            &recipe.parts.home
        };
        if page.stage == Kind::Side {
            return self.show_above(ui, limit);
        }
        self.arrange(ui, recipe, page, game, details)
    }

    fn arrange(
        mut self,
        ui: &mut Ui,
        recipe: &Recipe,
        page: &Page,
        game: bool,
        details: Option<&Details>,
    ) -> Placed {
        let screen = ui.ctx().content_rect();
        let body = ui.available_rect_before_wrap();
        let form = Form::of(ui.ctx());
        let low = form.is_low();
        let narrow = body.width() < 620.;
        let phone = form == Form::Phone;
        let center = page.stage == Kind::Center;
        let line = page.stage == Kind::Line;
        let panel = line || page.panel;
        let pad = if line {
            12.
        } else if !panel {
            0.
        } else if narrow || low {
            16.
        } else {
            24.
        };
        let gap = if line {
            14.
        } else if narrow {
            18.
        } else if low {
            30.
        } else {
            44.
        };
        let top =
            body.top() + frame::bar_end(ui.ctx()) + self.over + if low || phone { 6. } else { 16. };
        let inside = body.shrink2(vec2(pad, 0.)).with_min_y(top + pad);
        let width = inside.width();
        let picture = if center || matches!(self.picture, Picture::Plain) {
            Vec2::ZERO
        } else if line {
            vec2(48., 64.)
        } else {
            let h = if low && !game && page.picture == Format::Cover {
                180.
            } else if low || narrow {
                200.
            } else {
                300.
            };
            match page.picture {
                Format::Cover => vec2(h * 0.667, h) * (1.0_f32.min(width * 0.38 / (h * 0.667))),
                Format::Square if narrow => vec2(width, width * 0.62),
                Format::Square => Vec2::splat(h.min(width * 0.37)),
                Format::Wide => {
                    let w = if narrow {
                        width
                    } else {
                        (width * if low && !game { 0.42 } else { 0.50 }).min(620.)
                    };
                    vec2(w, w * 0.5625)
                }
            }
        };
        let art = picture.x > 0.;
        let stacked = art && !line && narrow && page.picture != Format::Cover;
        let start = line || narrow || page.at == At::Start;
        let beside = art && !stacked;
        let columns = beside && !narrow;
        let offset = if beside { picture.x + gap } else { 0. };
        let action_end = if line && !narrow {
            if game { 340. } else { 248. }
        } else {
            0.
        };
        let words = inside
            .with_min_x(inside.left() + if start { offset } else { 0. })
            .with_max_x(inside.right() - if start { action_end } else { offset });
        let mut y = if center {
            body.top()
                + if phone {
                    screen.height().min(915.) * if game { 0.17 } else { 0.25 }
                } else if low {
                    if game { 82. } else { 58. }
                } else {
                    128.
                }
        } else {
            inside.top() + if stacked { picture.y + gap } else { 0. }
        };
        y = y.max(top);
        let mut background = Vec::new();
        let slot = ui.painter().add(egui::Shape::Noop);
        let title_size = if line {
            if narrow { 20. } else { 23. }
        } else if narrow {
            30.
        } else if low {
            38.
        } else {
            46.
        };
        let ink = if center { Color32::WHITE } else { *ON_SURFACE };
        let secondary = if center {
            Color32::from_gray(230)
        } else {
            *ON_SURFACE_VARIANT
        };
        let x = |w: f32| {
            if center {
                words.center().x - w * 0.5
            } else {
                words.left()
            }
        };
        let say = |line: &Line, y: f32| {
            let galley = line_galley(ui, line, words.width());
            let left = x(line_width(line, &galley));
            let h = galley.size().y;
            paint_line(ui.painter(), pos2(left, y), line, galley);
            y + h
        };
        if !line && let Some(status) = &mut self.status {
            status.rows = 3;
            status.ink = secondary;
            y = say(status, y) + if center && !game { 10. } else { 4. };
        }
        let title = ui.painter().layout(
            self.title.to_owned(),
            crate::theme::plugin::game_title(title_size),
            ink,
            words.width(),
        );
        let mut title_box = Rect::from_min_size(pos2(x(title.size().x), y), title.size());
        let hit_h = title_box.height().max(if game { 0. } else { 48. });
        title_box = title_box.translate(vec2(0., (hit_h - title_box.height()) * 0.5));
        ui.painter().galley(title_box.min, title, ink);
        title_box =
            Rect::from_center_size(title_box.center(), vec2(title_box.width().max(48.), hit_h));
        y += hit_h;
        if line && let Some(mut status) = self.status.take() {
            status.rows = 2;
            y = say(&status, y);
        }
        let chips = page.facts == Facts::Chips;
        for l in &mut self.lines {
            if l.rows == 1 {
                if matches!(page.facts, Facts::None) || line && narrow {
                    continue;
                }
                if chips {
                    if narrow && beside {
                        y = y.max(inside.top() + picture.y);
                    }
                    let area = if narrow { inside } else { words };
                    y = chips_at(ui, area.with_min_y(y + 8.), &l.words, recipe);
                    continue;
                }
                l.rows = 3;
                l.ink = secondary;
            }
            y = say(l, y + if center && !game { 10. } else { 4. });
        }
        if narrow && beside {
            y = y.max(inside.top() + picture.y);
        }
        if page.about
            && let Some(summary) = details.and_then(|d| d.summary.as_deref())
        {
            let area = if narrow { inside } else { words };
            let text = ui.painter().layout(
                summary.into(),
                regular(if low { 14. } else { 16. }),
                ink,
                area.width().min(620.),
            );
            y += 10.;
            let h = text.size().y;
            ui.painter().galley(pos2(area.left(), y), text, ink);
            y += h;
        }
        let words_bottom = y;
        let mut row = if columns { words } else { inside };
        let mut height = Size::STAGE.height;
        if line && !narrow {
            row = inside.with_min_x(words.right() + 16.);
            y = inside.top() + (picture.y.max(y - inside.top()) - height) * 0.5;
        } else {
            y += if low { 14. } else { 20. };
        }
        if center && row.width() >= 232. {
            height = if low || phone {
                (if low { 80_f32 } else { 96_f32 }).min(row.width() - 152.)
            } else {
                112.
            };
        }
        let actions = Rect::from_min_size(pos2(row.left(), y), vec2(row.width(), height));
        let mut end = actions.bottom().max(words_bottom) + if center { 36. } else { 0. };
        if columns {
            end = end.max(inside.top() + picture.y);
        }
        let card = body.with_min_y(top).with_max_y(end + pad);
        let edge = recipe.parts.shape;
        if panel {
            let radius = f32::from(edge.surface);
            glass::solid(&mut background, ui.ctx(), card, radius, *SURFACE);
            if edge.line > 0 {
                glass::rim(
                    &mut background,
                    ui.ctx(),
                    card,
                    radius,
                    f32::from(edge.line),
                    &|_| *OUTLINE_VARIANT,
                );
            }
        }
        let cover = if center {
            let h = if phone {
                640.
            } else if game {
                640_f32.min(screen.height())
            } else {
                screen.height()
            };
            let rect =
                Rect::from_min_size(pos2(screen.left(), body.top()), vec2(screen.width(), h));
            self.art(ui, &mut background, rect, 0.);
            let mut mesh = egui::epaint::Mesh::default();
            let stops = [(0., 170), (0.22, 102), (0.58, 173), (1., 255)];
            for (p, a) in stops {
                let color = if p == 1. {
                    *NIGHT
                } else {
                    Color32::from_black_alpha(a)
                };
                for x in [rect.left(), rect.right()] {
                    mesh.colored_vertex(pos2(x, rect.top() + rect.height() * p), color);
                }
            }
            for i in [0, 2, 4] {
                mesh.add_triangle(i, i + 1, i + 2);
                mesh.add_triangle(i + 1, i + 2, i + 3);
            }
            background.push(egui::Shape::mesh(mesh));
            None
        } else if art {
            let delta = if columns && !line {
                (end - inside.top() - picture.y) * 0.5
            } else {
                0.
            };
            let pos = pos2(
                if start {
                    inside.left()
                } else {
                    inside.right() - picture.x
                },
                inside.top() + delta,
            );
            let rect = Rect::from_min_size(pos, picture);
            let r = f32::from(edge.cover).min(picture.x * 0.5);
            if !line && page.picture == Format::Wide {
                glass::solid(
                    &mut background,
                    ui.ctx(),
                    rect.translate(vec2(6., 6.)),
                    r,
                    *MOON,
                );
            }
            self.art(ui, &mut background, rect, r);
            Some(rect)
        } else {
            None
        };
        ui.painter().set(slot, egui::Shape::Vec(background));
        end = card.bottom()
            + if line {
                10.
            } else if center {
                if low { 6. } else { 38. }
            } else {
                18.
            };
        if center && !game {
            end = end.max(
                body.top()
                    + if low {
                        304.
                    } else {
                        screen.height().min(840.) * 0.64
                    },
            );
        }
        let stage = Rect::from_min_max(pos2(screen.left(), body.top()), pos2(screen.right(), end));
        ui.advance_cursor_after_rect(body.with_max_y(end));
        Placed {
            stage,
            title: title_box,
            actions,
            cover,
            upright: false,
            over_art: center,
        }
    }

    fn art(&self, ui: &Ui, shapes: &mut Vec<egui::Shape>, rect: Rect, r: f32) {
        match &self.picture {
            Picture::Wide { art, .. } => glass::image(
                shapes,
                ui.ctx(),
                rect,
                r,
                art.id(),
                cover_uv(art.size_vec2(), rect.size()),
                Color32::WHITE,
            ),
            Picture::Cover { sharp, .. } | Picture::Tile { sharp, .. } => cover_art(
                ui,
                shapes,
                rect,
                rect.width(),
                r,
                sharp.id,
                self.title,
                sharp.art.as_ref(),
                true,
            ),
            Picture::Plain => {}
        }
    }
}

fn chips_at(ui: &Ui, room: Rect, text: &str, recipe: &Recipe) -> f32 {
    let mut at = room.min;
    let mut bottom = at.y;
    for value in text.split(" · ") {
        let galley = ui.painter().layout(
            value.into(),
            semibold(13.),
            *ON_SURFACE_VARIANT,
            room.width() - 22.,
        );
        let size = galley.size() + vec2(22., 12.);
        if at.x + size.x > room.right() + 0.5 {
            at = pos2(room.left(), bottom + 8.);
        }
        let rect = Rect::from_min_size(at, size);
        let r = f32::from(recipe.parts.shape.control).min(rect.height() * 0.5);
        ui.painter().rect_filled(rect, r, *SURFACE_HIGH);
        ui.painter()
            .galley(rect.min + vec2(11., 6.), galley, *ON_SURFACE_VARIANT);
        at.x = rect.right() + 8.;
        bottom = bottom.max(rect.bottom());
    }
    bottom
}
