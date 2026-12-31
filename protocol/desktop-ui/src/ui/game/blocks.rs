//! Optional game facts and related games. Suggestions only use the visible merged library
//! and already cached facts. No additional requests to a store or provider.

use super::*;
use nightjar_policy::game_info::cache::Facts;
use std::{collections::HashMap, sync::Arc};

pub(super) fn values(facts: &Facts, minutes: Option<u64>) -> Vec<(&'static str, String)> {
    let mut fields = about::grid(facts, true);
    if let Some(hours) =
        crate::ui::stage::format_playtime(minutes.unwrap_or_default()).filter(|_| minutes.is_some())
    {
        fields.push((tr("Play time"), hours));
    }
    if let Some((name, time)) = about::times(facts).next() {
        fields.push((name, time));
    }
    if let Some(score) = facts.aggregated_rating {
        fields.push((tr("Critic rating"), format!("{score} / 100")));
    }
    fields
}

/// Between a tile's edge and its words.
const TILE_PAD: f32 = 12.;

pub(super) fn tiles(ui: &mut Ui, facts: Option<&Facts>, minutes: Option<u64>, radius: u8) {
    let empty = Facts::default();
    let fields = values(facts.unwrap_or(&empty), minutes);
    if fields.is_empty() {
        return;
    }
    let (page, gap) = (ui.available_width(), covers::cover_gap(Form::of(ui.ctx())));
    let shown = &fields[..fields.len().min(4)];
    let per = if page < 620. { 2 } else { 4 };
    for row in shown.chunks(per) {
        // The tiles of a row end where the page does and are all as high as the one with the most lines.
        let spans = spans(ui, row.len(), per);
        let words: Vec<_> = row
            .iter()
            .zip(&spans)
            .map(|((name, value), span)| {
                about::fact_words(ui, name, value, span.span() - 2. * TILE_PAD)
            })
            .collect();
        let height = words
            .iter()
            .map(|[name, value]| name.size().y + value.size().y)
            .fold(0., f32::max);
        let size = vec2(page, height + 2. * TILE_PAD);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        for (((name, value), span), words) in row.iter().zip(spans).zip(words) {
            let tile = Rect::from_x_y_ranges(span, rect.y_range());
            ui.painter().rect_filled(tile, radius, *SURFACE);
            // A child of its own: the next part starts under the tile, not under its words.
            let place = UiBuilder::new().max_rect(tile.shrink(TILE_PAD));
            let room = tile.width() - 2. * TILE_PAD;
            about::paint_fact(&mut ui.new_child(place), name, value, words, Some(room));
        }
        ui.add_space(gap);
    }
    // The next part begins as far under it as every other part does. A low page has no room for that.
    let air = if Form::of(ui.ctx()).is_low() {
        gap + crate::theme::plugin_metrics::gap(space::S)
    } else {
        crate::theme::plugin_metrics::gap(space::XXL)
    };
    ui.add_space(air - gap);
}

/// `count` tiles in the two halves of the page, which are the columns under them: the first half has two of them where `per` of
/// them have a row, and the last tile fills what is left.
fn spans(ui: &Ui, count: usize, per: usize) -> Vec<egui::Rangef> {
    let page = ui.available_rect_before_wrap().x_range();
    let gap = if per == 2 {
        covers::cover_gap(Form::of(ui.ctx()))
    } else {
        super::middle(ui.ctx(), page.span())
    };
    let halves = |of: egui::Rangef, gap: f32| {
        let half = ((of.span() - gap) / 2.).floor();
        [
            egui::Rangef::new(of.min, of.min + half),
            egui::Rangef::new(of.min + half + gap, of.max),
        ]
    };
    if count < 2 {
        return vec![page];
    }
    let [left, right] = safe_area::duo_columns(ui.ctx(), page.min, page.max)
        .filter(|_| per > 2)
        .unwrap_or_else(|| halves(page, gap));
    match count {
        2 => vec![left, right],
        3 => [halves(left, gap).to_vec(), vec![right]].concat(),
        _ => [halves(left, gap), halves(right, gap)].concat(),
    }
}

/// Where the letters of a text's first line stand.
fn baseline(text: &egui::Galley) -> f32 {
    text.rows.first().map_or(0., |row| {
        row.pos.y + row.glyphs.first().map_or(0., |glyph| glyph.pos.y)
    })
}

pub(in crate::ui) fn table(ui: &mut Ui, fields: Vec<(&'static str, String)>) {
    let w = ui.available_width();
    // The values begin in one line, right of the longest name.
    let longest = fields
        .iter()
        .map(|(name, _)| {
            let ink = Color32::PLACEHOLDER;
            let name = ui
                .painter()
                .layout_no_wrap((*name).into(), regular(14.), ink);
            name.size().x.ceil()
        })
        .fold(0., f32::max);
    let left = (longest + 26.).max((w * 0.4).min(146.)).min(w * 0.6);
    for (name, value) in fields {
        let label = ui
            .painter()
            .layout(name.into(), regular(14.), *ON_SURFACE_VARIANT, left - 12.);
        let text = ui
            .painter()
            .layout(value.clone(), semibold(15.), *ON_SURFACE, w - left - 14.);
        // A name stands on the first line of its value.
        let shift = (baseline(&text) - baseline(&label)).max(0.);
        let high = text.size().y.max(shift + label.size().y);
        let h = (high + 18.).max(40.);
        let (r, response) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{name}, {value}"))
        });
        ui.painter().rect_filled(r, 0., *SURFACE);
        let top = (h - high) * 0.5;
        ui.painter()
            .galley(r.min + vec2(10., top + shift), label, *ON_SURFACE_VARIANT);
        ui.painter()
            .galley(r.min + vec2(left, top), text, *ON_SURFACE);
        ui.painter().line_segment(
            [r.left_bottom(), r.right_bottom()],
            Stroke::new(1., *OUTLINE_VARIANT),
        );
    }
}

struct Matches {
    generation: u64,
    facts: Arc<HashMap<String, Facts>>,
    game: String,
    indices: Vec<usize>,
}

impl Launcher {
    pub(super) fn alike(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        sources: &[Source<'_>],
        key: &str,
        commands: &mut Vec<Command>,
    ) {
        let Some(facts) = view.hosts.facts(key).filter(|f| !f.genres.is_empty()) else {
            return;
        };
        let library = self.library.get(sources, &self.hidden_games);
        let id = Id::unique("similar-games");
        let matches = ui
            .ctx()
            .data(|d| d.get_temp::<Arc<Matches>>(id))
            .filter(|m| {
                m.generation == library.generation()
                    && m.game == key
                    && Arc::ptr_eq(&m.facts, &view.hosts.facts)
            })
            .unwrap_or_else(|| {
                let indices = library
                    .shown_meta()
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| {
                        m.facts_key != key
                            && view.hosts.facts(&m.facts_key).is_some_and(|f| {
                                f.genres
                                    .iter()
                                    .any(|g| !g.is_empty() && facts.genres.contains(g))
                            })
                    })
                    .map(|(index, _)| index)
                    .take(4)
                    .collect();
                let matched = Arc::new(Matches {
                    game: key.to_owned(),
                    generation: library.generation(),
                    facts: Arc::clone(&view.hosts.facts),
                    indices,
                });
                ui.ctx().data_mut(|d| d.insert_temp(id, matched.clone()));
                matched
            });
        if matches.indices.is_empty() {
            return;
        }
        ui.add_space(14.);
        column_heading(ui, tr(nightjar_desktop_config::plugin_text::ALIKE));
        let n = matches
            .indices
            .len()
            .min(if ui.available_width() < 360. { 3 } else { 4 });
        let width = ((ui.available_width() - 12. * (n - 1) as f32) / n as f32).min(120.);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.;
            for &i in matches.indices.iter().take(n) {
                let entry = &library.shown()[i];
                let item = home::CoverItem::of(entry, format!("alike:game:{}", entry.key));
                self.game_cover(
                    ui,
                    view,
                    &item,
                    Caption::name(width),
                    width,
                    false,
                    commands,
                );
            }
        });
    }
}
