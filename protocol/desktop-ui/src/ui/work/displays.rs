//! Work's Displays: how the workstation's virtual displays stand, their size, scale and rotation, the
//! match with this device's own, saved layouts, and which display is shown on a single screen. Edits
//! stay a draft until they are applied.

use egui::{Align2, Id, Rect, Sense, Ui, pos2, vec2};

use crate::strings::{tr, trf};
use crate::theme::{
    self, ON_SURFACE, ON_SURFACE_VARIANT, high_contrast, regular, semibold, shade, space, text,
};
use crate::ui::design_tokens as t;
use crate::ui::glass;
use crate::ui::widgets::{Tone, group_row};

use super::WorkUiState;
use super::model::{
    DisplayOrientation, PresentationMode, WorkDisplayEntry, WorkHostState, WorkIntent,
};
use super::rows::{self, Act, Line};

pub const MATCH_CLIENT_ID: &str = "work-displays-match-client";
pub const APPLY_DISPLAYS_ID: &str = "work-displays-apply";

const RESOLUTION_PRESETS: [(u32, u32); 5] = [
    (1920, 1080),
    (2560, 1440),
    (3840, 2160),
    (2560, 1080),
    (3440, 1440),
];
const POSITION_STEP_PX: f64 = 320.0;
/// From the least size on, this meets every preset.
const DIMENSION_STEP_PX: f64 = 8.0;
const SCALE_STEP_PCT: f64 = 5.0;
/// How far a display may stand from the first one.
const POSITION_MOST: i32 = 32_768;

pub fn show(
    state: &mut WorkUiState,
    ui: &mut Ui,
    work: &WorkHostState,
    intents: &mut Vec<WorkIntent>,
) {
    let multi_display = work.capabilities.multi_display;
    if !multi_display {
        // One primary panel, as the host validates it.
        let single = state
            .display_draft
            .iter()
            .find(|d| d.primary)
            .or_else(|| state.display_draft.first())
            .cloned();
        state.display_draft = single.into_iter().collect();
        if let Some(single) = state.display_draft.first_mut() {
            single.normalize_single_panel();
        }
    }
    rows::columns(ui, |ui, side| {
        if side == 0 {
            show_layout(state, ui, work, intents);
        } else {
            show_switcher(state, ui, work, intents);
            show_saved_layouts(ui, work, intents);
        }
    });
}

/// What a display is called: its own name, or its number.
pub(super) fn display_name(display: &WorkDisplayEntry, index: usize) -> String {
    if display.label.is_empty() {
        trf("Display {}", &[&(index + 1).to_string()])
    } else {
        display.label.clone()
    }
}

fn show_layout(
    state: &mut WorkUiState,
    ui: &mut Ui,
    work: &WorkHostState,
    intents: &mut Vec<WorkIntent>,
) {
    let can_control = work.grants.can_control();
    let multi_display = work.capabilities.multi_display;
    rows::heading(ui, tr("Displays"), &[]);
    if state.display_draft.is_empty() {
        rows::note_row(ui, tr("No virtual displays configured"));
    } else if state.display_draft.len() > 1 {
        group_row(ui, |ui| show_arrangement(ui, &state.display_draft));
    }
    let several = state.display_draft.len() > 1;
    let mut primary = None;
    for (index, display) in state.display_draft.iter_mut().enumerate() {
        if index > 0 {
            rows::section_gap(ui);
        }
        if show_display(ui, display, index, several, can_control) {
            primary = Some(display.id);
        }
        if !multi_display {
            display.normalize_single_panel();
        }
    }
    if let Some(primary) = primary {
        for display in &mut state.display_draft {
            display.primary = display.id == primary;
        }
    }
    if !multi_display {
        rows::note_row(ui, tr("This PC supports one virtual display on the second desktop."));
    }
    crate::ui::widgets::flush_group_run(ui.ctx());
    ui.add_space(crate::theme::plugin_metrics::gap(space::L));
    let edited = state.display_draft != work.displays;
    let acts = [
        Act::new(Id::unique(MATCH_CLIENT_ID), tr("Match client monitors")).enabled(can_control),
        Act::new(Id::unique(APPLY_DISPLAYS_ID), tr("Apply display layout"))
            .tone(if edited { Tone::Selected } else { Tone::Quiet })
            .enabled(can_control && !state.display_draft.is_empty()),
    ];
    match rows::acts(ui, &acts, false) {
        Some(0) => intents.push(WorkIntent::MatchClientMonitors),
        Some(_) => {
            let mut displays = state.display_draft.clone();
            for display in &mut displays {
                if multi_display {
                    display.ensure_valid_dimensions();
                } else {
                    display.normalize_single_panel();
                }
            }
            intents.push(WorkIntent::ApplyDisplays {
                expected_revision: work.revision,
                displays,
            });
        }
        None => {}
    }
}

/// The controls of one display. Answers whether it becomes the primary one.
fn show_display(
    ui: &mut Ui,
    display: &mut WorkDisplayEntry,
    index: usize,
    several: bool,
    enabled: bool,
) -> bool {
    let id = display.id;
    let mut facts = Vec::new();
    if display.primary {
        facts.push(tr("Primary").to_owned());
    }
    if display.refresh_hz > 0 {
        facts.push(format!("{} Hz", display.refresh_hz));
    }
    let lines = [Line::facts(facts.join(" · "))];
    let lines: &[Line] = if facts.is_empty() { &[] } else { &lines };
    let primary = Id::unique(("work-display-primary", id));
    let set = [Act::new(primary, tr("Set primary")).enabled(enabled)];
    let acts = if several && !display.primary {
        &set[..]
    } else {
        &[]
    };
    let made_primary = rows::row(ui, &display_name(display, index), lines, acts).is_some();

    show_resolution(ui, display, enabled);
    let range = WorkDisplayEntry::MIN_DIM..=WorkDisplayEntry::MAX_DIM;
    let mut width = display.width;
    let step = DIMENSION_STEP_PX;
    if rows::slider_row(
        ui,
        tr("Width"),
        &mut width,
        range.clone(),
        step,
        "",
        enabled,
    ) {
        display.width = WorkDisplayEntry::clamp_even_width(width);
        if !display
            .orientation
            .matches_dimensions(display.width, display.height)
        {
            display.height = WorkDisplayEntry::clamp_height(display.width);
        }
    }
    let mut height = display.height;
    if rows::slider_row(ui, tr("Height"), &mut height, range, step, "", enabled) {
        display.height = WorkDisplayEntry::clamp_height(height);
        if !display
            .orientation
            .matches_dimensions(display.width, display.height)
        {
            display.width = WorkDisplayEntry::clamp_even_width(display.height);
        }
    }
    rows::slider_row(
        ui,
        tr("Scale"),
        &mut display.scale_pct,
        WorkDisplayEntry::MIN_SCALE_PCT..=WorkDisplayEntry::MAX_SCALE_PCT,
        SCALE_STEP_PCT,
        "%",
        enabled,
    );
    let turns = DisplayOrientation::ALL.map(|turn| tr(turn.label()).to_owned());
    let turned = DisplayOrientation::ALL
        .iter()
        .position(|turn| *turn == display.orientation);
    let shown = tr(display.orientation.label());
    let key = ("work-display-rotate", id);
    if let Some(n) = rows::pick_row(ui, key, tr("Rotation"), shown, &turns, turned, enabled) {
        display.set_orientation_preserving_aspect(DisplayOrientation::ALL[n]);
    }
    if several {
        let range = -POSITION_MOST..=POSITION_MOST;
        let step = POSITION_STEP_PX;
        rows::number_row(ui, "X", &mut display.x, range.clone(), step, enabled);
        rows::number_row(ui, "Y", &mut display.y, range, step, enabled);
    }
    made_primary
}

/// The usual sizes, and the display's own where it is none of them.
fn show_resolution(ui: &mut Ui, display: &mut WorkDisplayEntry, enabled: bool) {
    let (width, height) = (display.width, display.height);
    let own = (width.max(height), width.min(height));
    let mut sizes = RESOLUTION_PRESETS.to_vec();
    if !sizes.contains(&own) {
        sizes.insert(0, own);
    }
    // As they stand: a portrait display's sizes are portrait too.
    let upright = display.orientation.is_portrait();
    let words: Vec<String> = sizes
        .iter()
        .map(|&(long, short)| {
            if upright {
                format!("{short} × {long}")
            } else {
                format!("{long} × {short}")
            }
        })
        .collect();
    let current = sizes.iter().position(|size| *size == own);
    let shown = format!("{width} × {height}");
    let key = ("work-display-resolution", display.id);
    let name = tr("Resolution");
    if let Some(n) = rows::pick_row(ui, key, name, &shown, &words, current, enabled) {
        let (long, short) = sizes[n];
        display.apply_resolution_preset(long, short);
    }
}

/// How several displays stand to each other. Host `WorkDisplay` width and height already match
/// `orientation` (`rust/host/stream/src/workstation/services/displays.rs`): never swap them again.
fn show_arrangement(ui: &mut Ui, displays: &[WorkDisplayEntry]) {
    const HEIGHT: f32 = 168.0;
    let size = vec2(ui.available_width(), HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Image,
            true,
            trf(
                "Virtual display layout with {} monitors",
                &[&displays.len().to_string()],
            ),
        )
    });
    let mut whole: Option<[i64; 4]> = None;
    for d in displays {
        let (x, y) = (i64::from(d.x), i64::from(d.y));
        let (right, bottom) = (x + i64::from(d.width), y + i64::from(d.height));
        whole = Some(whole.map_or([x, y, right, bottom], |[l, t, r, b]| {
            [l.min(x), t.min(y), r.max(right), b.max(bottom)]
        }));
    }
    let Some([left, top, right, bottom]) = whole else {
        return;
    };
    let span = vec2((right - left).max(1) as f32, (bottom - top).max(1) as f32);
    let inner = rect.shrink2(vec2(0.0, crate::theme::plugin_metrics::gap(space::S)));
    let scale = (inner.width() / span.x).min(inner.height() / span.y);
    let origin = inner.center() - span * scale / 2.0;
    for (index, d) in displays.iter().enumerate() {
        let at = vec2(
            (i64::from(d.x) - left) as f32 * scale,
            (i64::from(d.y) - top) as f32 * scale,
        );
        let size = vec2(d.width as f32 * scale, d.height as f32 * scale);
        let tile = Rect::from_min_size(origin + at, size).shrink(2.0);
        let r = f32::from(crate::theme::plugin_metrics::inset_u8(theme::radius::SMALL));
        let mut shapes = Vec::new();
        if high_contrast() {
            glass::rim(&mut shapes, ui.ctx(), tile, r, 1.0, &|_| t::HC_COLOR_RIM);
        } else {
            let fill = if d.primary {
                shade::TINT_SEG_ON_FILL.get()
            } else {
                shade::TINT_TRACK_FILL.get()
            };
            glass::solid(&mut shapes, ui.ctx(), tile, r, fill);
        }
        ui.painter().extend(shapes);
        let clipped = ui.painter().with_clip_rect(tile.shrink(3.0));
        clipped.text(
            pos2(tile.center().x, tile.center().y - 8.0),
            Align2::CENTER_CENTER,
            display_name(d, index),
            semibold(text::CAPTION),
            *ON_SURFACE,
        );
        clipped.text(
            pos2(tile.center().x, tile.center().y + 8.0),
            Align2::CENTER_CENTER,
            trf("{} × {}", &[&d.width, &d.height]),
            regular(text::CAPTION),
            *ON_SURFACE_VARIANT,
        );
    }
}

fn show_switcher(
    state: &mut WorkUiState,
    ui: &mut Ui,
    work: &WorkHostState,
    intents: &mut Vec<WorkIntent>,
) {
    rows::heading(ui, tr("Single-monitor screen switcher"), &[]);
    if work.displays.is_empty() {
        rows::note_row(ui, tr("No virtual displays available."));
        return;
    }
    let supported = work.capabilities.desktop_presentation;
    let enabled = work.grants.can_control() && supported;
    for (index, display) in work.displays.iter().enumerate() {
        let size = trf("{} × {}", &[&display.width, &display.height]);
        let used = rows::choice_row(
            ui,
            Id::unique(("work-displays-switch", display.id)),
            &display_name(display, index),
            &[Line::facts(size)],
            work.active_display_id == Some(display.id),
            enabled,
        );
        if !used {
            continue;
        }
        let display_id = display.id;
        let switch = WorkIntent::SelectActiveDisplay { display_id };
        // From application windows, whoever watches would come to see a whole display.
        if matches!(work.presentation, PresentationMode::AppWindows) {
            let target = PresentationMode::SingleMonitor { display_id };
            super::overview::show_desktop(state, work, target, switch, intents);
        } else {
            intents.push(switch);
        }
    }
    if !supported {
        rows::note_row(ui, tr("Desktop presentation unavailable on host"));
    }
}

fn show_saved_layouts(ui: &mut Ui, work: &WorkHostState, intents: &mut Vec<WorkIntent>) {
    // Without layouts to switch between there is nothing to choose here.
    if !work.capabilities.saved_layouts {
        return;
    }
    rows::section_gap(ui);
    rows::heading(ui, tr("Saved display layouts"), &[]);
    if work.saved_layouts.is_empty() {
        rows::note_row(ui, tr("No saved display layouts yet."));
        return;
    }
    for layout in &work.saved_layouts {
        let displays = if layout.display_count == 1 {
            tr("1 display").to_owned()
        } else {
            trf("{} displays", &[&layout.display_count.to_string()])
        };
        let used = rows::choice_row(
            ui,
            Id::unique(("work-displays-layout", layout.id.as_str())),
            &layout.name,
            &[Line::facts(displays)],
            layout.active,
            work.grants.can_control(),
        );
        if used {
            intents.push(WorkIntent::ApplySavedLayout {
                layout_id: layout.id.clone(),
            });
        }
    }
}
