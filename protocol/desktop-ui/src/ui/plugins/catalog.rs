//! Offline catalogue. A card holds the same pictures as the detail page. Only visible
//! pictures are decoded, and leaving these two pages drops their textures.

use super::*;
use nightjar_policy::plugin::Choice;
use std::sync::OnceLock;

const PICTURES: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/previews.rs"));

#[derive(Default)]
pub(in crate::ui) struct Catalogue {
    images: std::collections::HashMap<String, TextureHandle>,
    palette: String,
    game: bool,
}

fn plugins() -> &'static [p::Plugin] {
    static CATALOGUE: OnceLock<Vec<p::Plugin>> = OnceLock::new();
    CATALOGUE.get_or_init(|| {
        p::BUNDLED
            .iter()
            .filter_map(|(id, _)| p::bundled(id).ok())
            .collect()
    })
}

fn kind(form: Form) -> &'static str {
    match form {
        Form::Desktop => "desktop",
        Form::Tablet => "tablet",
        Form::Tv => "tv",
        Form::Phone => "phone",
    }
}

impl Catalogue {
    fn picture(&mut self, ui: &Ui, id: &str, form: Form, game: bool, rect: Rect) {
        if !ui.is_rect_visible(rect) {
            return;
        }
        let page = if game { "game" } else { "home" };
        let key = |theme: &str| format!("{id}/{}-{theme}-{page}.webp", kind(form));
        let name = key(if look() == Look::Day { "day" } else { "night" });
        ui.painter().rect_filled(rect, 12., *SURFACE);
        if !self.images.contains_key(&name) {
            let bytes = PICTURES
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, bytes)| *bytes);
            // The first software build can generate the pictures and immediately open
            // that same catalogue, before a second build packs them into the binary.
            #[cfg(test)]
            let disk = if bytes.is_none() {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../plugins")
                    .join(id)
                    .join("shots")
                    .join(name.split_once('/').unwrap().1)
                    .canonicalize()
                    .ok()
                    .and_then(|path| std::fs::read(path).ok())
            } else {
                None
            };
            #[cfg(test)]
            let bytes = bytes.or(disk.as_deref());
            if let Some(bytes) = bytes
                && let Ok(image) = image::load_from_memory(bytes)
            {
                let rgb = image.into_rgb8();
                let picture = egui::ColorImage::from_rgb(
                    [rgb.width() as usize, rgb.height() as usize],
                    rgb.as_raw(),
                );
                self.images.insert(
                    name.clone(),
                    ui.ctx()
                        .load_texture(&name, picture, egui::TextureOptions::LINEAR),
                );
            }
        }
        if let Some(texture) = self.images.get(&name) {
            let mut uv = cover_uv(texture.size_vec2(), rect.size());
            uv = uv.translate(vec2(0., -uv.top()));
            let mut out = Vec::new();
            glass::image(
                &mut out,
                ui.ctx(),
                rect,
                12.,
                texture.id(),
                uv,
                Color32::WHITE,
            );
            ui.painter().extend(out);
        } else {
            icons::paint(
                ui.painter(),
                Icon::Picture,
                Rect::from_center_size(rect.center(), Vec2::splat(36.)),
                *ON_SURFACE_VARIANT,
            );
        }
        ui.painter().rect_stroke(
            rect,
            12.,
            Stroke::new(1., *OUTLINE_VARIANT),
            StrokeKind::Inside,
        );
    }
}

fn label(ui: &mut Ui, text: &str, font: egui::FontId, ink: Color32) {
    ui.add(
        egui::Label::new(RichText::new(text).font(font).color(ink))
            .wrap()
            .selectable(false),
    );
}

impl Launcher {
    pub(in crate::ui) fn plugin_pages(&mut self, ui: &mut Ui) {
        let form = form(ui.ctx(), self.ios);
        let lang = code(crate::strings::current());
        if let Screen::Plugin(index) = self.screen {
            if let Some(plugin) = plugins().get(index) {
                self.detail(ui, form, &plugin.card(form, lang));
            } else {
                self.pop(Screen::Plugins);
            }
            return;
        }
        label(ui, tr(words::INTRO), regular(16.), *ON_SURFACE_VARIANT);
        ui.add_space(if self.tv { 10. } else { 18. });
        let best = if frame::Form::of(ui.ctx()) == frame::Form::Handheld {
            "handheld"
        } else {
            kind(form)
        };
        let mut cards = plugins()
            .iter()
            .enumerate()
            .map(|(i, p)| (i, p.card(form, lang)))
            .collect::<Vec<_>>();
        cards.sort_by_key(|(_, p)| !p.best.iter().any(|b| b == best));
        let columns = if ui.available_width() >= 720. {
            3
        } else if ui.available_width() >= 276. {
            2
        } else {
            1
        };
        ui.spacing_mut().item_spacing = vec2(if columns == 2 { 14. } else { 20. }, 4.);
        for row in 0..(cards.len() + 1).div_ceil(columns) {
            ui.columns(columns, |cols| {
                for (n, ui) in cols.iter_mut().enumerate() {
                    let i = row * columns + n;
                    if i > cards.len() {
                        break;
                    }
                    let card = i.checked_sub(1).map(|pos| &cards[pos]);
                    self.plugin_card(ui, form, card);
                }
            });
            ui.add_space(16.);
        }
    }

    fn plugin_card(&mut self, ui: &mut Ui, form: Form, card: Option<&(usize, p::Card<'_>)>) {
        let (id, name, summary, available) = card.map_or(
            ("own", tr(words::OWN), tr(words::OWN_SUMMARY), true),
            |(_, c)| (c.id, c.name, c.summary, c.available),
        );
        let active = if card.is_some() {
            self.plugins.state.saved.id == id
        } else {
            self.plugins.state.saved.id.is_empty()
        };
        let width = ui.available_width();
        let height = width * if form == Form::Phone { 1.52 } else { 0.56 };
        let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        self.plugins.catalog.picture(ui, id, form, false, rect);
        let badge = if !available {
            Some(words::NEEDS)
        } else if active {
            Some(words::ACTIVE)
        } else {
            None
        };
        if let Some(text) = badge {
            let at = rect.min + vec2(9., 9.);
            let galley =
                ui.painter()
                    .layout(tr(text).into(), semibold(13.), Color32::WHITE, width - 34.);
            ui.painter().rect_filled(
                Rect::from_min_size(at, galley.size() + vec2(16., 10.)),
                10.,
                SCRIM,
            );
            ui.painter()
                .galley(at + vec2(8., 5.), galley, Color32::WHITE);
        }
        ui.add_space(4.);
        label(ui, name, bold(17.), *ON_SURFACE);
        label(ui, summary, regular(14.), *ON_SURFACE_VARIANT);
        let whole = rect.with_max_y(ui.min_rect().bottom());
        let res = ui.interact(
            whole,
            Id::unique(("plugin", id)),
            if available {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        res.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, available, name));
        let status = if !available {
            words::NEEDS
        } else if active {
            words::ACTIVE
        } else {
            words::INACTIVE
        };
        name_for_readers(ui, &res, name, &format!("{summary} {}", tr(status)));
        self.focus_item(&res, id, card.is_none());
        focus_ring(ui, rect, &res, 12);
        if res.clicked() {
            if let Some((index, c)) = card {
                self.plugins.catalog.palette = if active {
                    self.plugins.state.saved.palette.clone()
                } else {
                    c.palettes[0].id.into()
                };
                self.plugins.catalog.game = false;
                self.open(Screen::Plugin(*index));
            } else {
                self.select_plugin(ui.ctx(), Event::Own);
                self.switch(self.root());
            }
        }
    }

    fn detail(&mut self, ui: &mut Ui, form: Form, card: &p::Card<'_>) {
        if !card
            .palettes
            .iter()
            .any(|chip| chip.id == self.plugins.catalog.palette)
        {
            self.plugins.catalog.palette = card.palettes[0].id.into();
        }
        let width = ui.available_width();
        let two = width >= 730.;
        let small = form == Form::Tv;
        let gap = if small { 30. } else { 40. };
        let left = if two { (width * 0.52).min(660.) } else { width };
        let at = ui.next_widget_position();
        let mut gallery =
            ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(at, vec2(left, 0.))));
        let phone = form == Form::Phone;
        if !phone {
            let (rect, _) = gallery.allocate_exact_size(vec2(left, left * 0.5625), Sense::hover());
            self.plugins
                .catalog
                .picture(&gallery, card.id, form, self.plugins.catalog.game, rect);
            gallery.add_space(8.);
        }
        gallery.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.;
            let w = if phone {
                (left - 12.) / 2.
            } else {
                (left * 0.31).min(155.)
            };
            for game in [false, true] {
                let (rect, r) = ui.allocate_exact_size(
                    vec2(w, w * if phone { 1.7 } else { 0.5625 }),
                    Sense::click(),
                );
                self.plugins.catalog.picture(ui, card.id, form, game, rect);
                let name = tr(if game { en("Game") } else { en("Home") });
                r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
                self.focus_item(&r, if game { "game-shot" } else { "home-shot" }, false);
                focus_ring(ui, rect, &r, 12);
                if r.clicked() {
                    self.plugins.catalog.game = game;
                }
                if !phone && game == self.plugins.catalog.game {
                    ui.painter().rect_stroke(
                        rect,
                        12.,
                        Stroke::new(1.5, *ON_SURFACE),
                        StrokeKind::Inside,
                    );
                }
            }
        });
        if two {
            changes(&mut gallery, card);
        }
        let start = if two {
            at + vec2(left + gap, 0.)
        } else {
            pos2(at.x, gallery.min_rect().bottom() + 16.)
        };
        let mut info = ui.new_child(
            UiBuilder::new().max_rect(Rect::from_min_max(start, pos2(at.x + width, start.y))),
        );
        info.spacing_mut().item_spacing.y = 6.;
        label(
            &mut info,
            card.name,
            bold(if small || !two { 30. } else { 40. }),
            *ON_SURFACE,
        );
        let description = |ui: &mut Ui| {
            let mut job = egui::text::LayoutJob::default();
            job.append(
                card.description,
                0.,
                egui::TextFormat {
                    font_id: regular(16.),
                    color: *ON_SURFACE,
                    line_height: Some(22.),
                    ..Default::default()
                },
            );
            ui.add(egui::Label::new(job).wrap().selectable(false));
        };
        if !phone {
            description(&mut info);
        }
        info.add_space(16.);
        let w = info.available_width();
        let stack = w < 360.;
        let try_width = if stack {
            w
        } else {
            Size::PLAY
                .width(&info, false, tr(words::TRY))
                .max(100.)
                .min(w * 0.44)
        };
        let chosen = self.plugins.state.saved.id == card.id;
        let top = info.next_widget_position();
        let a = Rect::from_min_size(top, vec2(try_width, 52.));
        let b = Rect::from_min_max(
            if stack {
                top + vec2(0., 64.)
            } else {
                a.right_top() + vec2(18., 0.)
            },
            top + vec2(w, if stack { 116. } else { 52. }),
        );
        info.advance_cursor_after_rect(a.union(b));
        let start = button_in(
            &mut info,
            a,
            Id::unique("try-plugin"),
            Face::new(None, tr(words::TRY), Tone::Primary, Size::PLAY),
            true,
        );
        self.focus_item(&start, "try-plugin", true);
        let use_it = use_switch(&mut info, b, chosen, card.name);
        self.focus_item(&use_it, "use-plugin", false);
        if phone {
            info.add_space(16.);
            description(&mut info);
        }
        info.add_space(24.);
        label(&mut info, tr(words::COLORS), bold(17.), *ON_SURFACE);
        let mut picked = false;
        info.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(12.);
            for chip in &card.palettes {
                let on = self.plugins.catalog.palette == chip.id;
                let text =
                    ui.painter()
                        .layout_no_wrap(chip.name.into(), semibold(15.), *ON_SURFACE);
                let width = (text.size().x + 24. + 32.).min(w);
                let rect = ui.allocate_exact_size(vec2(width, 48.), Sense::hover()).0;
                let face = Face::new(
                    None,
                    "",
                    if on { Tone::Selected } else { Tone::Quiet },
                    Size::CONTROL,
                )
                .said(chip.name);
                let res = button_in(ui, rect, Id::unique(("chip", chip.id)), face, true);
                ui.ctx().accesskit_node_builder(res.id, |node| {
                    node.set_role(egui::Role::RadioButton);
                    node.set_label(chip.name);
                    node.set_toggled(on.into());
                });
                let dot = rect.left_center() + vec2(23., 0.);
                ui.painter().circle_filled(dot, 7., paint::rgb(chip.accent));
                if on {
                    ui.painter()
                        .circle_stroke(dot, 10., Stroke::new(2., *ON_SURFACE));
                }
                let pos = rect.left_center() + vec2(40., -0.5 * text.size().y);
                ui.painter().galley(pos, text, *ON_SURFACE);
                self.focus_item(&res, chip.id, false);
                if res.clicked() {
                    self.plugins.catalog.palette = chip.id.into();
                    picked = true;
                }
            }
        });
        if high_contrast() {
            label(
                &mut info,
                tr(words::CONTRAST),
                regular(14.),
                *ON_SURFACE_VARIANT,
            );
        } else if card
            .palettes
            .iter()
            .any(|chip| chip.id == self.plugins.catalog.palette && !chip.day)
        {
            label(
                &mut info,
                &trf(words::DARK, &[&card.name]),
                regular(14.),
                *ON_SURFACE_VARIANT,
            );
        }
        if !two {
            changes(&mut info, card);
        }
        about(&mut info, card);
        ui.advance_cursor_after_rect(gallery.min_rect().union(info.min_rect()));
        if start.clicked() || use_it.clicked() || picked && chosen {
            let choice = Choice {
                id: card.id.into(),
                name: card.name.into(),
                palette: self.plugins.catalog.palette.clone(),
            };
            let event = if start.clicked() {
                Event::Try { choice }
            } else if chosen && use_it.clicked() {
                Event::Own
            } else {
                Event::Use { choice }
            };
            self.select_plugin(ui.ctx(), event);
            if start.clicked() {
                self.switch(self.root());
            }
        }
    }
}

fn use_switch(ui: &mut Ui, rect: Rect, on: bool, name: &str) -> Response {
    let text = trf(words::USE, &[&name]);
    let response = ui.interact(rect, Id::unique("use-plugin"), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, true, on, &text));
    ui.painter().rect_filled(rect, 14., *SURFACE);
    let at = Rect::from_center_size(rect.right_center() - vec2(40., 0.), vec2(52., 32.));
    let mut shapes = Vec::new();
    switch_shapes(
        &mut shapes,
        ui.ctx(),
        at,
        switch_along(ui.ctx(), response.id, on),
    );
    ui.painter().extend(shapes);
    let galley = ui.painter().layout(
        text,
        semibold(15.),
        *ON_SURFACE,
        (rect.width() - 90.).max(40.),
    );
    ui.painter().galley(
        rect.left_center() + vec2(12., -galley.size().y * 0.5),
        galley,
        *ON_SURFACE,
    );
    focus_ring(ui, rect, &response, 14);
    response
}

fn changes(ui: &mut Ui, card: &p::Card<'_>) {
    ui.add_space(14.);
    label(ui, tr(words::CHANGES), bold(17.), *ON_SURFACE);
    let items = [
        (Icon::Moon, words::SHAPES, true),
        (Icon::Gamepad, words::HOME, card.changes_home),
        (Icon::Sliders, words::CENTER, true),
        (Icon::Speaker, words::SOUNDS, card.changes_sounds),
    ];
    for (icon, text, show) in items {
        if !show {
            continue;
        }
        ui.horizontal(|ui| {
            let rect = ui.allocate_exact_size(Vec2::splat(20.), Sense::hover()).0;
            icons::paint(ui.painter(), icon, rect, *ON_SURFACE_VARIANT);
            label(ui, tr(text), regular(15.), *ON_SURFACE);
        });
    }
}

fn about(ui: &mut Ui, card: &p::Card<'_>) {
    let best = card
        .best
        .iter()
        .filter_map(|key| match key.as_str() {
            "phone" => Some(words::PHONE),
            "tablet" => Some(words::TABLET),
            "desktop" => Some(words::DESKTOP),
            "handheld" => Some(words::HANDHELD),
            "tv" => Some(words::TV),
            _ => None,
        })
        .map(tr)
        .collect::<Vec<_>>()
        .join(", ");
    ui.add_space(10.);
    let version = card.version.to_string();
    let size = format!("{} KB", card.size.div_ceil(1024));
    for (k, v) in [
        (words::AUTHOR, card.author),
        (words::IDEA, card.idea.unwrap_or_default()),
        (words::BEST, best.as_str()),
        (words::VERSION, &version),
        (words::SIZE, &size),
    ] {
        if v.is_empty() {
            continue;
        }
        ui.separator();
        let width = ui.available_width();
        let col = (width * 0.44).min(160.);
        let top = ui.next_widget_position();
        let mut cell = |x: f32, w: f32, text: &str, ink: Color32| {
            let rect = Rect::from_min_size(top + vec2(x, 0.), vec2(w, 0.));
            let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
            label(&mut child, text, regular(15.), ink);
            child.min_rect()
        };
        let key = cell(0., col - 12., tr(k), *ON_SURFACE_VARIANT);
        let value = cell(col, width - col, v, *ON_SURFACE);
        ui.advance_cursor_after_rect(key.union(value));
    }
}
