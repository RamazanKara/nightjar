//! A game's history and collections come from its PC. Extra descriptions and ratings name
//! the store or provider that supplied them.

use std::f32::consts::{FRAC_PI_2, TAU};

use nightjar_policy::game_info::cache::Facts;

use super::*;

/// A rating's ring, and how thick its line is.
const RING: f32 = 48.0;
const RING_LINE: f32 = 4.0;
/// The widest running text gets: about sixty characters.
const TEXT_MOST: f32 = 560.0;

fn filled(text: Option<&String>) -> Option<&str> {
    text.map(|s| s.trim()).filter(|s| !s.is_empty())
}

/// Whether there is anything to say about the game.
pub(super) fn says_something(facts: &Facts) -> bool {
    filled(facts.summary.as_ref()).is_some()
        || facts.rating.is_some()
        || facts.aggregated_rating.is_some()
        || !grid(facts, false).is_empty()
        || times(facts).next().is_some()
}

/// The facts as names and values. A TV leaves out the genres: its stage says them, and its screen is low.
pub(super) fn grid(facts: &Facts, tv: bool) -> Vec<(&'static str, String)> {
    let list = |values: &[String]| {
        let named: Vec<&str> = values
            .iter()
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
            .collect();
        (!named.is_empty()).then(|| named.join(", "))
    };
    [
        (
            tr("Publisher"),
            filled(facts.publisher.as_ref()).map(str::to_owned),
        ),
        (
            tr("Released"),
            facts.release_year.map(|year| year.to_string()),
        ),
        (tr("Genres"), list(&facts.genres).filter(|_| !tv)),
        (tr("Themes"), list(&facts.themes).filter(|_| !tv)),
    ]
    .into_iter()
    .filter_map(|(name, value)| Some((name, value?)))
    .collect()
}

/// How long the game takes: the story alone, with what is beside it, and all there is.
pub(super) fn times(facts: &Facts) -> impl Iterator<Item = (&'static str, String)> {
    use nightjar_policy::game_info::library::hours;
    [
        (en("Story"), facts.hastily),
        (en("Story + extras"), facts.normally),
        (en("Everything"), facts.completely),
    ]
    .into_iter()
    .filter_map(|(name, seconds)| Some((tr(name), trf("{} h", &[&hours(seconds)?]))))
}

/// A count in few characters: 394200 is "394k", 12500 is "12.5k".
fn short_count(count: u32) -> String {
    if count >= 1_000_000 {
        let millions = f64::from(count) / 1_000_000.0;
        if millions >= 10.0 {
            format!("{millions:.0}M")
        } else {
            format!("{millions:.1}M")
        }
    } else if count >= 100_000 {
        format!("{}k", (count + 500) / 1_000)
    } else if count >= 1_000 {
        let rounded = (f64::from(count) / 100.0).round() / 10.0;
        if (rounded - rounded.round()).abs() < 0.05 {
            format!("{rounded:.0}k")
        } else {
            format!("{rounded:.1}k")
        }
    } else {
        count.to_string()
    }
}

/// The colour of a score out of 100.
fn score_color(score: u8) -> Color32 {
    if high_contrast() {
        return *ON_SURFACE;
    }
    let (night, day) = match score {
        75.. => (t::RATING_GOOD, t::DAY_RATING_GOOD),
        50..=74 => (t::RATING_MID, t::DAY_RATING_MID),
        _ => (t::RATING_LOW, t::DAY_RATING_LOW),
    };
    if look() == Look::Day { day } else { night }
}

/// A score as a part of a ring, from the top clockwise.
fn ring_shapes(center: Pos2, score: u8) -> Vec<Shape> {
    let radius = (RING - RING_LINE) / 2.0;
    let track = Stroke::new(RING_LINE, shade::TINT_TRACK_FILL.get());
    let mut out = vec![Shape::circle_stroke(center, radius, track)];
    let score = score.min(100);
    if score > 0 {
        let sweep = f32::from(score) / 100.0 * TAU;
        let steps = ((sweep / TAU * 72.0).ceil() as usize).max(8);
        let line = (0..=steps)
            .map(|n| {
                let a = -FRAC_PI_2 + sweep * n as f32 / steps as f32;
                center + radius * vec2(a.cos(), a.sin())
            })
            .collect();
        out.push(Shape::line(
            line,
            Stroke::new(RING_LINE, score_color(score)),
        ));
    }
    out
}

fn words(
    text: &str,
    font: egui::FontId,
    line: f32,
    ink: Color32,
    room: f32,
) -> egui::text::LayoutJob {
    let format = egui::TextFormat {
        font_id: font,
        color: ink,
        line_height: Some(line),
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::single_section(text.to_owned(), format);
    job.wrap.max_width = room;
    job
}

/// A rating: its ring with the score inside, who rated and how many.
fn rating(ui: &mut Ui, score: u8, who: &str, count: Option<String>) {
    const GAP: f32 = 12.0;
    let who_said = who.to_owned();
    let who = ui
        .painter()
        .layout_no_wrap(who.to_owned(), semibold(t::TYPE_BODY_SIZE), *ON_SURFACE);
    let count = count.map(|count| {
        ui.painter()
            .layout_no_wrap(count, regular(t::TYPE_SUB_SIZE), *ON_SURFACE_VARIANT)
    });
    let text_w = who.size().x.max(count.as_ref().map_or(0.0, |c| c.size().x));
    let size = vec2(RING + GAP + text_w, RING);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let said = match &count {
        Some(count) => format!("{who_said}: {score}, {}", count.text()),
        None => format!("{who_said}: {score}"),
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, said.clone()));
    let center = pos2(rect.left() + RING / 2.0, rect.center().y);
    ui.painter().extend(ring_shapes(center, score));
    let number =
        ui.painter()
            .layout_no_wrap(score.to_string(), bold(t::TYPE_BODY_SIZE), *ON_SURFACE);
    let at = crate::glyphs::centred_on_ink(&number, center);
    ui.painter().galley(at, number, *ON_SURFACE);
    let left = rect.left() + RING + GAP;
    let height = who.size().y + count.as_ref().map_or(0.0, |c| c.size().y);
    let top = rect.center().y - height / 2.0;
    let below = top + who.size().y;
    ui.painter().galley(pos2(left, top), who, *ON_SURFACE);
    if let Some(count) = count {
        ui.painter()
            .galley(pos2(left, below), count, *ON_SURFACE_VARIANT);
    }
}

/// When its PC says the game was last played.
pub(super) fn last_played(
    source: &Source<'_>,
    game: &rubylight_native_api::library::Game,
) -> Option<u64> {
    source
        .last_played
        .and_then(|m| m.get(&game.install_id).copied())
        .or(game.last_played)
        .filter(|_| source.paired)
}

pub(super) fn personal(
    source: &Source<'_>,
    game: &rubylight_native_api::library::Game,
    steam: Option<u32>,
) -> Vec<(&'static str, String)> {
    let mut result = Vec::new();
    if !source.paired {
        return result;
    }
    if game.store.is_none() && steam.is_some() {
        result.push((tr("Store"), "Steam".to_owned()));
    }
    if let Some(at) = last_played(source, game) {
        let when = console::played_when(
            at,
            home::unix_now(),
            crate::platform_hooks::hooks().local_day,
        );
        result.push((tr("Last played"), when));
    }
    let collections = source
        .collections
        .and_then(|m| m.get(&game.install_id))
        .unwrap_or(&game.collections);
    let names = collections
        .iter()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .take(6)
        .collect::<Vec<_>>();
    if !names.is_empty() {
        result.push((tr("Collections"), names.join(", ")));
    }
    result
}

pub(super) fn show(
    ui: &mut Ui,
    extra: Option<&Facts>,
    mut personal: Vec<(&'static str, String)>,
    tv: bool,
    blocks_shown: Option<[bool; 2]>,
    style: nightjar_policy::plugin::Facts,
    minutes: Option<u64>,
) {
    use nightjar_policy::plugin::Facts as Format;
    let [ratings_visible, time_visible] = blocks_shown.unwrap_or([true, true]);
    let heading = column_heading(ui, tr("About"));
    #[cfg(test)]
    let show_source = !ui.ctx().data(|d| {
        d.get_temp::<bool>(Id::unique("catalogue-demo"))
            .unwrap_or_default()
    });
    #[cfg(not(test))]
    let show_source = true;
    if let Some(facts) = extra.filter(|_| show_source) {
        let provider = match (facts.steam_id.is_some(), facts.filled) {
            (true, false) => "Steam",
            (true, true) => "Steam · IGDB.com",
            (false, true) => "IGDB.com · Steam",
            (false, false) => "IGDB.com",
        };
        let quiet = *ON_SURFACE_VARIANT;
        let font = regular(t::TYPE_CAPTION_SIZE);
        let source = ui
            .painter()
            .layout_no_wrap(provider.to_owned(), font, quiet);
        let at = pos2(
            heading.right() - source.size().x,
            heading.center().y - source.size().y / 2.0,
        );
        ui.painter().galley(at, source, quiet);
    }
    let empty = Facts::default();
    let facts = extra.unwrap_or(&empty);
    let room = ui.available_width();
    if style == Format::Table {
        personal.extend(super::blocks::values(facts, minutes));
        super::blocks::table(ui, personal);
        return;
    }
    // Between the text, the ratings and the facts. A TV brings the first facts over its button hints.
    let blocks = if tv {
        crate::theme::plugin_metrics::gap(space::M)
    } else {
        crate::theme::plugin_metrics::gap(space::L)
    };
    let mut between = 0.0;
    if let Some(summary) = filled(facts.summary.as_ref()) {
        let ink = *ON_SURFACE;
        let font = regular(t::TYPE_BODY_SIZE);
        let mut job = words(summary, font, t::TYPE_BODY_LINE, ink, room.min(TEXT_MOST));
        // A TV keeps the facts in sight under it.
        job.wrap.max_rows = if tv { 2 } else { 8 };
        job.wrap.overflow_character = Some('\u{2026}');
        let galley = cut_after_a_word(ui, job);
        let cut = galley.text() != summary;
        let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, summary));
        ui.painter().galley(rect.min, galley, ink);
        if cut {
            response.on_hover_text(summary);
        }
        between = blocks;
    }
    let ratings = [
        (
            facts.rating,
            tr("Member rating"),
            facts
                .rating_count
                .filter(|&n| n > 0)
                .map(|n| trf("{} ratings", &[&short_count(n)])),
        ),
        (
            facts.aggregated_rating,
            tr("Critic rating"),
            facts
                .aggregated_rating_count
                .filter(|&n| n > 0)
                .map(|n| trf("{} reviews", &[&short_count(n)])),
        ),
    ];
    if ratings_visible && ratings.iter().any(|(score, ..)| score.is_some()) {
        ui.add_space(between);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(
                crate::theme::plugin_metrics::gap(space::XXL),
                crate::theme::plugin_metrics::gap(space::M),
            );
            for (score, who, count) in ratings {
                if let Some(score) = score {
                    rating(ui, score, who, count);
                }
            }
        });
        between = blocks;
    }
    let times: Vec<_> = times(facts).filter(|_| time_visible).collect();
    if !matches!(style, Format::Tiles | Format::None) {
        personal.extend(grid(facts, tv));
    }
    let facts = personal;
    if facts.is_empty() && times.is_empty() {
        return;
    }
    ui.add_space(between);
    let columns = if room < 280.0 { 1 } else { 2 };
    let gap = vec2(
        crate::theme::plugin_metrics::gap(space::XL),
        crate::theme::plugin_metrics::gap(space::M),
    );
    let width = Some(((room + gap.x) / columns as f32 - gap.x).max(1.0));
    for line in facts.chunks(columns) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap.x;
            for (name, value) in line {
                fact(ui, name, value, width);
            }
        });
        ui.add_space(gap.y);
    }
    if !times.is_empty() {
        time_to_beat(ui, &times, room);
        ui.add_space(gap.y);
    }
}

/// How long a game takes, under one name: side by side where they fit on a line, else each on its own with
/// the hours in line under each other.
fn time_to_beat(ui: &mut Ui, times: &[(&'static str, String)], room: f32) {
    const VALUE_GAP: f32 = 6.0;
    let (quiet, ink) = (*ON_SURFACE_VARIANT, *ON_SURFACE);
    let set = |text: &str, font: egui::FontId, line: f32, ink: Color32| {
        let job = words(text, font, line, ink, f32::INFINITY);
        ui.painter().layout_job(job)
    };
    let title = tr("Time to beat");
    let head = set(title, regular(t::TYPE_SUB_SIZE), t::TYPE_SUB_LINE, quiet);
    let set: Vec<_> = times
        .iter()
        .map(|(name, value)| {
            (
                set(name, regular(t::TYPE_BODY_SIZE), t::TYPE_BODY_LINE, quiet),
                set(value, semibold(t::TYPE_BODY_SIZE), t::TYPE_BODY_LINE, ink),
            )
        })
        .collect();
    let gaps = (set.len() - 1) as f32 * crate::theme::plugin_metrics::gap(space::XL);
    let across: f32 = set
        .iter()
        .map(|(name, value)| name.size().x + VALUE_GAP + value.size().x)
        .sum();
    let beside = across + gaps <= room;
    let names_w = set.iter().map(|(name, _)| name.size().x);
    let values_w = set.iter().map(|(_, value)| value.size().x);
    let hours_end = names_w.fold(0.0, f32::max)
        + crate::theme::plugin_metrics::gap(space::L)
        + values_w.fold(0.0, f32::max);
    let lines = if beside { 1 } else { set.len() };
    let size = vec2(room, head.size().y + lines as f32 * t::TYPE_BODY_LINE);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| {
        let said: Vec<_> = times
            .iter()
            .map(|(name, value)| format!("{name} {value}"))
            .collect();
        let said = format!("{title}: {}", said.join(", "));
        egui::WidgetInfo::labeled(egui::Role::Label, true, said)
    });
    let mut at = pos2(rect.left(), rect.top() + head.size().y);
    if !frame::shows_words(ui.ctx(), rect.bottom()) {
        return;
    }
    ui.painter().galley(rect.min, head, quiet);
    for (name, value) in set {
        let (name_w, value_w) = (name.size().x, value.size().x);
        let value_x = if beside {
            at.x + name_w + VALUE_GAP
        } else {
            at.x + hours_end - value_w
        };
        ui.painter().galley(at, name, quiet);
        ui.painter().galley(pos2(value_x, at.y), value, ink);
        if beside {
            at.x = value_x + value_w + crate::theme::plugin_metrics::gap(space::XL);
        } else {
            at.y += t::TYPE_BODY_LINE;
        }
    }
}

/// A fact's name and its value, laid out for `room`.
pub(super) fn fact_words(
    ui: &Ui,
    name: &str,
    value: &str,
    room: f32,
) -> [std::sync::Arc<egui::Galley>; 2] {
    let quiet = *ON_SURFACE_VARIANT;
    let name_font = regular(t::TYPE_SUB_SIZE);
    let key = words(name, name_font, t::TYPE_SUB_LINE, quiet, room);
    let value_font = semibold(t::TYPE_BODY_SIZE);
    let text = words(value, value_font, t::TYPE_BODY_LINE, *ON_SURFACE, room);
    [ui.painter().layout_job(key), ui.painter().layout_job(text)]
}

/// A fact's name over its value.
pub(super) fn fact(ui: &mut Ui, name: &str, value: &str, width: Option<f32>) {
    let words = fact_words(ui, name, value, width.unwrap_or(f32::INFINITY));
    paint_fact(ui, name, value, words, width);
}

/// [`fact`] from its laid out [`fact_words`].
pub(super) fn paint_fact(
    ui: &mut Ui,
    name: &str,
    value: &str,
    [key, text]: [std::sync::Arc<egui::Galley>; 2],
    width: Option<f32>,
) {
    let quiet = *ON_SURFACE_VARIANT;
    let size = vec2(
        width.unwrap_or_else(|| key.size().x.max(text.size().x)),
        key.size().y + text.size().y,
    );
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let said = format!("{name}: {value}");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, said.clone()));
    let below = rect.top() + key.size().y;
    if !frame::shows_words(ui.ctx(), rect.bottom()) {
        return;
    }
    ui.painter().galley(rect.min, key, quiet);
    ui.painter()
        .galley(pos2(rect.left(), below), text, *ON_SURFACE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_are_said_in_few_characters() {
        for (count, said) in [
            (42, "42"),
            (999, "999"),
            (1_000, "1k"),
            (12_500, "12.5k"),
            (394_200, "394k"),
            (1_450_000, "1.4M"),
        ] {
            assert_eq!(short_count(count), said);
        }
    }

    #[test]
    fn a_score_has_the_colour_of_its_third() {
        crate::theme::own_palette();
        assert_eq!(score_color(92), t::RATING_GOOD);
        assert_eq!(score_color(75), t::RATING_GOOD);
        assert_eq!(score_color(64), t::RATING_MID);
        assert_eq!(score_color(38), t::RATING_LOW);
    }

    #[test]
    fn a_ring_stays_in_its_place() {
        crate::theme::own_palette();
        let center = pos2(120.0, 120.0);
        let place = Rect::from_center_size(center, Vec2::splat(RING)).expand(1.0);
        for shape in ring_shapes(center, 88) {
            let bounds = shape.visual_bounding_rect();
            assert!(place.contains_rect(bounds), "{bounds:?}");
        }
    }

    #[test]
    fn there_is_an_about_only_with_something_in_it() {
        let mut facts = Facts::default();
        assert!(!says_something(&facts));
        facts.publisher = Some("   ".into());
        assert!(!says_something(&facts));
        facts.summary = Some("One lamp and a sea nobody has charted.".into());
        assert!(says_something(&facts));
        facts.summary = None;
        facts.rating = Some(91);
        assert!(says_something(&facts));
    }
}
