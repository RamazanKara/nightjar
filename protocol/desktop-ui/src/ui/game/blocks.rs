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

pub(super) fn tiles(ui: &mut Ui, facts: Option<&Facts>, minutes: Option<u64>, radius: u8) {
    let empty = Facts::default();
    let fields = values(facts.unwrap_or(&empty), minutes);
    let columns = if ui.available_width() < 620. { 2 } else { 4 };
    let width = (ui.available_width() - 12. * (columns - 1) as f32) / columns as f32;
    for row in fields.iter().take(4).collect::<Vec<_>>().chunks(columns) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.;
            for (name, value) in row {
                egui::Frame::new()
                    .fill(*SURFACE)
                    .corner_radius(radius)
                    .inner_margin(10.)
                    .show(ui, |ui| {
                        about::fact(ui, name, value, Some(width - 20.));
                    });
            }
        });
        ui.add_space(12.);
    }
}

pub(super) fn table(ui: &mut Ui, fields: Vec<(&'static str, String)>) {
    let w = ui.available_width();
    for (name, value) in fields {
        let left = (w * 0.4).min(146.);
        let label = ui
            .painter()
            .layout(name.into(), regular(14.), *ON_SURFACE_VARIANT, left - 12.);
        let text = ui
            .painter()
            .layout(value.clone(), semibold(15.), *ON_SURFACE, w - left - 14.);
        let h = (label.size().y.max(text.size().y) + 18.).max(40.);
        let (r, response) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{name}, {value}"))
        });
        ui.painter().rect_filled(r, 0., *SURFACE);
        ui.painter().galley(
            r.min + vec2(10., (h - label.size().y) * 0.5),
            label,
            *ON_SURFACE_VARIANT,
        );
        ui.painter().galley(
            r.min + vec2(left, (h - text.size().y) * 0.5),
            text,
            *ON_SURFACE,
        );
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
                self.game_cover(ui, view, &item, Caption::NAME, width, false, commands);
            }
        });
    }
}
