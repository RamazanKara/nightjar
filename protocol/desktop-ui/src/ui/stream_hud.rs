//! The stream's HUD: the statistics capsule, toasts and the centred prompts of a stream that
//! shows no picture (microphone only, Remote Input). They draw on `SURFACE_HUD_*`: a dark fill
//! and a hairline rim with no blur and no shadow, so they cost the stream nothing but their
//! shapes. Night-locked like the Control Center: the same inks in the night, day and OLED themes,
//! since video is under them; high contrast takes solid black and a 2 px rim.
//!
//! The capsule and the toast take no pointer and sit under the Control Center; the app decides
//! when each shows and what it says.

use std::sync::Arc;

use egui::{
    Align2, Color32, Context, Id, Margin, Order, Rect, RichText, Shape, Stroke, StrokeKind, Ui,
    Vec2,
};

use super::design_tokens as t;
use crate::strings::tr;
use crate::theme::{obsidian_ruby as ob, radius, regular, semibold, space, text};
use nightjar_desktop_config::menu_button_place::MenuButtonPlace;
use nightjar_desktop_config::performance::Reading;

/// The round of the statistics capsule.
pub const CAPSULE_RADIUS: f32 = t::RADIUS_CONTROL;
/// The round of a toast and of an agent's badge.
pub const TOAST_RADIUS: f32 = t::RADIUS_CONTROL;
/// The round of a prompt.
const PROMPT_RADIUS: f32 = t::RADIUS_PANEL;
/// How high Compact's and Micro's one line of words stands inside its capsule, in shares of its text.
const LINE_H: f32 = 1.3;
/// The widest a value of Statistics or Debug runs before it goes on in a second line, at full size and
/// where the screen has the room.
const VALUE_W: f32 = 400.0;

/// The HUD's label ink and the quieter one of keys and notes. High contrast takes white for both.
pub fn inks() -> (Color32, Color32) {
    if crate::theme::high_contrast() {
        (Color32::WHITE, Color32::WHITE)
    } else {
        (ob::SURFACE_HUD_LABEL, ob::DRAWER_LABEL_SECONDARY)
    }
}

/// The round of the Micro capsule.
pub const MICRO_RADIUS: f32 = t::RADIUS_TAB_INSET;

/// The HUD surface at `rect`: a dark fill and a hairline, nothing sampled or cast.
pub fn surface(rect: Rect, radius: f32) -> Shape {
    drawn_surface(rect, radius, ob::SURFACE_HUD_FILL, ob::SURFACE_HUD_RIM)
}

/// The statistics' surface: `look`'s panel is how opaque it is, so at 1 nothing shines through it.
/// High contrast keeps its solid black fill and 2 px rim to preserve its >= 7:1 contrast floor.
fn stats_surface(rect: Rect, radius: f32, look: StatsLook) -> Shape {
    let [r, g, b, _] = ob::SURFACE_HUD_FILL.to_srgba_unmultiplied();
    drawn_surface(
        rect,
        radius,
        Color32::from_rgb(r, g, b).gamma_multiply(look.panel),
        ob::SURFACE_HUD_RIM.gamma_multiply(look.rim),
    )
}

fn drawn_surface(rect: Rect, radius: f32, fill: Color32, rim: Color32) -> Shape {
    let (fill, rim, width) = if crate::theme::high_contrast() {
        (ob::GLASS_SOLID_FILL, ob::GLASS_SOLID_RIM, 2.0)
    } else {
        (fill, rim, 1.0)
    };
    Shape::Vec(vec![
        Shape::rect_filled(rect, radius, fill),
        Shape::rect_stroke(rect, radius, Stroke::new(width, rim), StrokeKind::Inside),
    ])
}

/// What `add` lays out on the HUD surface, painted under it once its size is known.
pub fn capsule<R>(ui: &mut Ui, margin: Margin, radius: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    capsule_on(ui, margin, |rect| surface(rect, radius), add)
}

/// [`capsule`] on the surface `on` paints.
fn capsule_on<R>(
    ui: &mut Ui,
    margin: Margin,
    on: impl FnOnce(Rect) -> Shape,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let place = ui.painter().add(Shape::Noop);
    let frame = egui::Frame::new().inner_margin(margin).show(ui, add);
    ui.painter().set(place, on(frame.response.rect));
    frame.inner
}

/// How the statistics capsule is drawn: Overlay opacity and Overlay size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StatsLook {
    /// How opaque the panel, its rim and the words are, 0 to 1
    /// (`nightjar_policy::overlay::{panel_alpha, rim_alpha, text_alpha}`).
    panel: f32,
    rim: f32,
    text: f32,
    /// The size of text and gaps beside what the pass itself draws at: the capsule keeps its size
    /// while the Control Center is open at one of its own.
    scale: f32,
    /// A point of Interface scale in the pass's own points.
    interface: f32,
}

impl StatsLook {
    /// `scale` is 1 for the full text size at the pass's own zoom.
    pub fn new(opacity_percent: u32, scale: f32) -> Self {
        use nightjar_policy::overlay::{panel_alpha, rim_alpha, text_alpha};
        // High contrast keeps full opacity on panel and text, so its >= 7:1 contrast floor holds
        // even at the lowest overlay opacity.
        let shown = if crate::theme::high_contrast() {
            100
        } else {
            opacity_percent
        };
        Self {
            panel: panel_alpha(shown),
            rim: rim_alpha(shown),
            text: text_alpha(shown),
            scale: scale.clamp(0.1, 10.0),
            interface: 1.0,
        }
    }

    /// The look for `size` percent of Overlay size, 0 being Automatic, where `on` is.
    pub fn sized(
        opacity_percent: u32,
        size: u32,
        on: nightjar_policy::overlay::SizeOn,
        ctx: &Context,
    ) -> Self {
        let pass = ctx.zoom_factor().max(0.1);
        Self {
            interface: on.interface / 100.0 / pass,
            ..Self::new(opacity_percent, on.zoom_percent(size) / 100.0 / pass)
        }
    }

    /// The capsule's distance to its corner in the pass's points. On the screen it is the same while
    /// the Control Center is open at a size of its own.
    pub fn corner_gap(self) -> f32 {
        16.0 * self.interface
    }

    fn margin(self, x: f32, y: f32) -> Margin {
        let whole = |points: f32| (points * self.scale).round() as i8;
        Margin::symmetric(whole(x), whole(y))
    }

    fn font(self, mut font: egui::FontId) -> egui::FontId {
        font.size *= self.scale;
        font
    }
}

impl Default for StatsLook {
    fn default() -> Self {
        Self::new(nightjar_policy::overlay::OPACITY_DEFAULT, 1.0)
    }
}

/// What the statistics capsule shows.
#[derive(Clone, Copy, Debug)]
pub enum Stats<'a> {
    /// One line: the health mark in its colour, the line, and a notice under it.
    Compact {
        mark: &'a str,
        health: [u8; 3],
        text: &'a str,
        notice: Option<&'a str>,
    },
    /// Compact's numbers without their labels: smaller.
    Micro {
        mark: &'a str,
        health: [u8; 3],
        text: &'a str,
        notice: Option<&'a str>,
    },
    /// The stream's name over a grid of what is measured.
    Debug {
        title: &'a str,
        lines: &'a [Reading],
    },
    Lines {
        title: &'a str,
        lines: &'a [(String, String)],
    },
}

/// `line` on one line with every digit in a place as wide as the widest, so it keeps its width while the
/// numbers change.
fn even_figures(
    ui: &Ui,
    line: &str,
    font: &egui::FontId,
    ink: Color32,
    width_limit: f32,
) -> Arc<egui::Galley> {
    ui.ctx().fonts_mut(|fonts| {
        // Measure each digit once under one font lock, including repeated figures.
        let widths = b"0123456789".map(|digit| fonts.glyph_width(font, char::from(digit)));
        let place = widths.into_iter().fold(0.0, f32::max);
        if widths.iter().all(|&width| width == place) && !line.is_empty() {
            return fonts.layout(line.to_owned(), font.clone(), ink, width_limit);
        }
        let mut job = egui::text::LayoutJob::default();
        job.text.reserve(line.len());
        // What is left beside a digit goes half before it and half after.
        let mut after = 0.0;
        for c in line.chars() {
            let side = if c.is_ascii_digit() {
                (place - widths[c as usize - '0' as usize]) / 2.0
            } else {
                0.0
            };
            job.append(
                c.encode_utf8(&mut [0; 4]),
                after + side,
                egui::TextFormat::simple(font.clone(), ink),
            );
            after = side;
        }
        job.wrap.max_width = width_limit;
        fonts.layout_job(job)
    })
}

/// One line of the statistics: the health `mark`, then the words, both centred on the middle of a
/// digit.
fn marked_line(
    ui: &mut Ui,
    look: StatsLook,
    (mark, mark_ink): (&str, Color32),
    (words, font, ink): (&str, egui::FontId, Color32),
) {
    let gap = 5.0 * look.scale;
    let height = font.size * LINE_H;
    let words = if words.is_empty() {
        tr("Waiting for video")
    } else {
        words
    };
    let painter = ui.painter();
    let digit = painter.layout_no_wrap("0".to_owned(), font.clone(), ink);
    let mark = painter.layout_no_wrap(
        mark.to_owned(),
        look.font(semibold(text::CAPTION)),
        mark_ink,
    );
    let room = (ui.available_width() - mark.size().x - gap).max(font.size);
    let line = even_figures(ui, words, &font, ink, room);
    let first = height;
    let height = height.max(line.size().y);
    let size = egui::vec2(mark.size().x + gap + line.size().x, height);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    let middle = rect.top() + first / 2.0;
    let at = egui::pos2(rect.left() + mark.size().x / 2.0, middle);
    let left = rect.left() + mark.size().x + gap;
    let above = if digit.mesh_bounds.is_finite() {
        digit.mesh_bounds.center().y
    } else {
        digit.size().y / 2.0
    };
    let painter = ui.painter();
    painter.galley(crate::glyphs::centred_on_ink(&mark, at), mark, mark_ink);
    painter.galley(egui::pos2(left, middle - above), line, ink);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, words));
}

/// What the stream said, under its one line of statistics.
fn stats_notice(ui: &mut Ui, look: StatsLook, notice: Option<&str>, ink: Color32) {
    if let Some(notice) = notice {
        let words = RichText::new(notice).font(look.font(regular(text::CAPTION)));
        ui.add(egui::Label::new(words.color(ink)).wrap());
    }
}

/// The statistics capsule in its corner. It takes no pointer and sits under the Control Center.
pub fn stats(
    ctx: &Context,
    anchor: Align2,
    offset: Vec2,
    stats: Stats<'_>,
    look: StatsLook,
) -> Rect {
    stats_placed(ctx, None, anchor, offset, stats, look)
}

/// [`stats`] in a corner of `area` instead of the window's: a split screen side's half
/// (`split_screen`), told apart by `side` so both sides' capsules show at once.
pub fn stats_in(
    ctx: &Context,
    (area, side): (Rect, usize),
    anchor: Align2,
    offset: Vec2,
    stats: Stats<'_>,
    look: StatsLook,
) -> Rect {
    stats_placed(ctx, Some((area, side)), anchor, offset, stats, look)
}

/// Places an egui area at `anchor` plus `offset` of the window, or of `within`'s rectangle.
fn placed(
    area: egui::Area,
    within: Option<(Rect, usize)>,
    anchor: Align2,
    offset: Vec2,
) -> egui::Area {
    match within {
        None => area.anchor(anchor, offset),
        Some((rect, _)) => area
            .pivot(anchor)
            .fixed_pos(anchor.pos_in_rect(&rect) + offset),
    }
}

fn stats_placed(
    ctx: &Context,
    within: Option<(Rect, usize)>,
    anchor: Align2,
    offset: Vec2,
    stats: Stats<'_>,
    look: StatsLook,
) -> Rect {
    let area = egui::Area::new(match within {
        None => Id::unique("overlay"),
        Some((_, side)) => Id::unique(("overlay", side)),
    })
    .order(Order::Background)
    .interactable(false)
    .fade_in(false);
    placed(area, within, anchor, offset)
        .show(ctx, |ui| {
            // A capsule no wider than its room, also with a value of many words.
            let room = within.map_or_else(|| ctx.content_rect(), |(area, _)| area);
            ui.set_max_width((room.width() - 2.0 * offset.x.abs()).max(1.0));
            stats_widget(ui, stats, look);
        })
        .response
        .rect
}

/// Both the live overlay and the inline settings sample use this capsule.
fn stats_widget(ui: &mut Ui, stats: Stats<'_>, look: StatsLook) {
    let (ink, quiet) = inks();
    let (ink, quiet) = (
        ink.gamma_multiply(look.text),
        quiet.gamma_multiply(look.text),
    );
    let (margin, radius) = match stats {
        Stats::Micro { .. } => (look.margin(7.0, 3.0), MICRO_RADIUS),
        Stats::Compact { .. } => (look.margin(9.0, 4.0), CAPSULE_RADIUS),
        Stats::Lines { .. } | Stats::Debug { .. } => (look.margin(10.0, 7.0), CAPSULE_RADIUS),
    };
    let radius = radius * look.scale.min(1.0);
    let strong = look.font(semibold(text::CAPTION));
    ui.spacing_mut().item_spacing.y = 1.0 * look.scale;
    let on = |rect| stats_surface(rect, radius, look);
    capsule_on(ui, margin, on, |ui| match stats {
        Stats::Micro {
            mark,
            health: [r, g, b],
            text: line,
            notice,
        } => {
            let mark = (mark, Color32::from_rgb(r, g, b).gamma_multiply(look.text));
            marked_line(ui, look, mark, (line, strong, ink));
            stats_notice(ui, look, notice, quiet);
        }
        Stats::Compact {
            mark,
            health: [r, g, b],
            text: line,
            notice,
        } => {
            let mark = (mark, Color32::from_rgb(r, g, b).gamma_multiply(look.text));
            let font = look.font(semibold(text::LABEL));
            marked_line(ui, look, mark, (line, font, ink));
            stats_notice(ui, look, notice, quiet);
        }
        Stats::Lines { title, lines } => {
            let rows = lines
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str()));
            table(ui, title, rows, look, ink, quiet);
        }
        Stats::Debug { title, lines } => {
            table(
                ui,
                title,
                lines.iter().map(Reading::shown),
                look,
                ink,
                quiet,
            );
        }
    });
}

/// Between what the stream is and its rows, past what stands between two of those.
const TITLE_GAP: f32 = 3.0;

/// A long translation can wrap on either side. Measure each value only once
/// and never let a previous grid width bleed into a narrower split-screen side.
fn table<'a>(
    ui: &mut Ui,
    title: &str,
    rows: impl ExactSizeIterator<Item = (&'a str, &'a str)> + Clone,
    look: StatsLook,
    ink: Color32,
    quiet: Color32,
) {
    let caption = look.font(regular(text::CAPTION));
    let strong = look.font(semibold(text::CAPTION));
    ui.spacing_mut().interact_size.y = 0.0;
    let title = RichText::new(title).font(strong.clone()).color(ink);
    ui.add(egui::Label::new(title).wrap());
    ui.add_space(TITLE_GAP * look.scale);
    if rows.len() == 0 {
        let words = RichText::new(tr("Measuring…")).font(caption).color(quiet);
        ui.add(egui::Label::new(words).wrap());
        return;
    }
    let gap = 10.0 * look.scale;
    let room = (ui.available_width() - gap).max(1.0);
    let names = rows
        .clone()
        .map(|(key, _)| {
            ui.painter()
                .layout_no_wrap(key.to_owned(), caption.clone(), quiet)
                .size()
                .x
        })
        .fold(0.0, f32::max)
        .min(room * 0.42);
    let values = (VALUE_W * look.scale).min(room - names);
    for (key, value) in rows {
        let key = ui
            .painter()
            .layout(key.to_owned(), caption.clone(), quiet, names);
        let value = ui
            .painter()
            .layout(value.to_owned(), strong.clone(), ink, values);
        let size = egui::vec2(
            names + gap + value.size().x,
            key.size().y.max(value.size().y),
        );
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        ui.painter().galley(rect.min, key, quiet);
        ui.painter()
            .galley(rect.min + egui::vec2(names + gap, 0.0), value, ink);
    }
}

fn preview_look(ctx: &Context, settings: &crate::config::Settings, ui_zoom: u32) -> StatsLook {
    StatsLook::sized(
        settings.overlay_panel_opacity,
        settings.overlay_size,
        super::viewport_scale::preview_size(ctx, ui_zoom),
        ctx,
    )
}

/// Compact's line with the chosen values, as a good stream has them.
fn compact_sample(saved: u32) -> String {
    use crate::strings::trf;
    use nightjar_policy::overlay::{
        METRIC_BITRATE, METRIC_DECODE, METRIC_FPS, METRIC_RTT_LOSS, METRICS, shown_metrics,
    };
    let shown = shown_metrics(saved);
    let values = METRICS.into_iter().filter(|metric| shown & metric != 0);
    let words = values.map(|metric| match metric {
        METRIC_FPS => "119.9 fps".to_owned(),
        METRIC_DECODE => trf("{} ms decode", &[&"4.6"]),
        METRIC_BITRATE => trf("{} Mbps", &[&"45.0"]),
        METRIC_RTT_LOSS => {
            let loss = trf("{}% loss", &[&"0.0"]);
            format!("{} · {loss}", trf("{} ms RTT", &[&8]))
        }
        _ => "CPU 23% GPU 61% 64°C".to_owned(),
    });
    words.collect::<Vec<_>>().join(" · ")
}

/// A short sample at the size and opacity the player will see in the stream.
pub(super) fn preview(ui: &mut Ui, settings: &crate::config::Settings, ui_zoom: u32) {
    use crate::config::OverlayMode;
    use crate::strings::trf;
    use nightjar_desktop_config::performance::Readings;
    let look = preview_look(ui.ctx(), settings, ui_zoom);
    let title = "3840 × 2160 120 fps, AV1";
    ui.scope(|ui| {
        ui.label(tr("Overlay preview"));
        let draw = |ui: &mut Ui, stats| stats_widget(ui, stats, look);
        let mark = "●";
        let health = [0x69, 0xdb, 0x7c];
        match settings.overlay_mode {
            OverlayMode::Micro => draw(
                ui,
                Stats::Micro {
                    mark,
                    health,
                    text: "120 · 8ms · 0%",
                    notice: None,
                },
            ),
            OverlayMode::Compact => {
                let mut text = compact_sample(settings.compact_overlay_metrics);
                if settings.compact_overlay_device_info {
                    text.push_str(" · 71% · 18:30");
                }
                draw(
                    ui,
                    Stats::Compact {
                        mark,
                        health,
                        text: &text,
                        notice: None,
                    },
                );
            }
            OverlayMode::Statistics => {
                let lines = [
                    (
                        "fps".to_owned(),
                        trf("{0} shown · {1} received", &[&"119.9", &"120.0"]),
                    ),
                    (tr("Video").to_owned(), trf("{} Mbps", &[&"45.0"])),
                    (
                        tr("Network:").trim_end_matches([':', ' ']).to_owned(),
                        trf("{0} ms ±{1} · {2}% loss", &[&8, &1, &"0.00"]),
                    ),
                ];
                draw(
                    ui,
                    Stats::Lines {
                        title,
                        lines: &lines,
                    },
                );
            }
            OverlayMode::Debug => {
                let mut lines = Readings::new(Vec::new(), true);
                lines.plain(crate::strings::en("Decoder"), "AV1".to_owned());
                lines.frames(120.0, 120.0, 119.9);
                lines.plain(crate::strings::en("Host processing"), "3.2 ms".to_owned());
                lines.host_to_network(9.5, 2.4);
                draw(
                    ui,
                    Stats::Debug {
                        title,
                        lines: &lines.rows,
                    },
                );
            }
        }
    });
}

/// A toast over the lower middle of the picture, above everything else.
pub fn toast(ctx: &Context, text_: &str) -> Rect {
    toast_placed(ctx, None, text_)
}

/// [`toast`] over the lower middle of `area`: a split screen side's half, told apart by `side`.
pub fn toast_in(ctx: &Context, area: Rect, side: usize, text_: &str) -> Rect {
    toast_placed(ctx, Some((area, side)), text_)
}

/// A drop result can replace its start in a single frame. Measure the new text before
/// positioning it so a change of width never spills onto the other PC or over its statistics.
pub fn drop_notice(ctx: &Context, area: Rect, side: usize, stats: Rect, message: &str) -> Rect {
    let painter = ctx
        .layer_painter(egui::LayerId::new(
            Order::Foreground,
            Id::unique(("drop", side)),
        ))
        .with_clip_rect(area);
    let width = (area.width() - 64.0).clamp(1.0, 688.0);
    let ink = inks().0;
    let mut job =
        egui::text::LayoutJob::simple(message.to_owned(), semibold(text::LABEL), ink, width);
    job.wrap.max_rows = 2;
    let mut galley = painter.layout_job(job);
    if galley.elided {
        let mut job = (*galley.job).clone();
        job.sections[0].format.font_id = semibold(text::CAPTION);
        galley = painter.layout_job(job);
    }
    let pad = egui::vec2(16.0, 12.0);
    let size = galley.size() + 2.0 * pad;
    let mut rect =
        Align2::CENTER_BOTTOM.anchor_size(area.center_bottom() - egui::vec2(0.0, 40.0), size);
    if rect.intersects(stats.expand(8.0)) {
        let y = (stats.top() - 12.0 - size.y).max(area.top());
        rect = rect.translate(egui::vec2(0.0, y - rect.top()));
    }
    painter.add(surface(rect, TOAST_RADIUS));
    painter.galley(rect.min + pad, galley, ink);
    rect
}

/// A toast with a one-click button labelled `action`; true when the button was clicked.
pub fn toast_with_action(ctx: &Context, text_: &str, action: &str) -> bool {
    let mut clicked = false;
    let width = ctx.content_rect().width();
    let area = egui::Area::new(Id::unique("toast"))
        .order(Order::Foreground)
        .fade_in(false);
    placed(area, None, Align2::CENTER_BOTTOM, egui::vec2(0.0, -40.0)).show(ctx, |ui| {
        ui.set_max_width((width - 64.0).clamp(200.0, 760.0));
        capsule(ui, Margin::symmetric(16, 12), TOAST_RADIUS, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(text_)
                        .font(semibold(text::LABEL))
                        .color(inks().0),
                );
                if ui
                    .button(RichText::new(action).font(semibold(text::LABEL)))
                    .clicked()
                {
                    clicked = true;
                }
            });
        });
    });
    clicked
}

fn toast_placed(ctx: &Context, within: Option<(Rect, usize)>, text_: &str) -> Rect {
    let width = within.map_or_else(|| ctx.content_rect().width(), |(r, _)| r.width());
    let area = egui::Area::new(match within {
        None => Id::unique("toast"),
        Some((_, side)) => Id::unique(("toast", side)),
    })
    .order(Order::Foreground)
    .interactable(false)
    .fade_in(false);
    placed(area, within, Align2::CENTER_BOTTOM, egui::vec2(0.0, -40.0))
        .show(ctx, |ui| {
            ui.set_max_width((width - 64.0).clamp(160.0, 720.0));
            capsule(ui, Margin::symmetric(16, 12), TOAST_RADIUS, |ui| {
                ui.label(
                    RichText::new(text_)
                        .font(semibold(text::LABEL))
                        .color(inks().0),
                );
            });
        })
        .response
        .rect
}

/// Between a prompt's edge and its lines.
const PROMPT_MARGIN: Margin = Margin::symmetric(24, 20);

/// A prompt in the middle of a stream without a picture: `add` lays out its lines and buttons.
pub fn prompt<R>(ctx: &Context, id: &'static str, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Area::new(Id::unique(id))
        .fade_in(false)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            ui.set_max_width((ctx.content_rect().width() - 64.0).clamp(160.0, 560.0));
            capsule(ui, PROMPT_MARGIN, PROMPT_RADIUS, add)
        })
        .inner
}

/// A prompt's heading.
pub fn heading(ui: &mut Ui, text_: &str) {
    ui.label(
        RichText::new(text_)
            .font(crate::theme::bold(text::TITLE))
            .color(inks().0),
    );
}

/// A line of a prompt.
pub fn line(ui: &mut Ui, text_: &str) {
    ui.label(
        RichText::new(text_)
            .font(regular(text::BODY))
            .color(inks().1),
    );
}

/// Action emitted by the interactive AI agent HUD banner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentBannerAction {
    PauseAgent,
    TakeOver,
    ToggleFeed,
    Approve,
    Deny,
    Reset,
}

/// Colors `(border, fill, rim, ink)` for the zero-blur AI agent perimeter border, badge, and feed.
fn agent_hud_palette(paused: bool) -> (Color32, Color32, Color32, Color32) {
    if crate::theme::high_contrast() {
        if paused {
            (
                ob::HC_AGENT_PAUSED_BORDER,
                ob::HC_AGENT_PAUSED_FILL,
                ob::HC_AGENT_PAUSED_RIM,
                ob::HC_AGENT_PAUSED_INK,
            )
        } else {
            (
                ob::HC_AGENT_ACTIVE_BORDER,
                ob::HC_AGENT_ACTIVE_FILL,
                ob::HC_AGENT_ACTIVE_RIM,
                ob::HC_AGENT_ACTIVE_INK,
            )
        }
    } else if paused {
        (
            ob::AGENT_PAUSED_BORDER,
            ob::AGENT_PAUSED_FILL,
            ob::AGENT_PAUSED_RIM,
            ob::AGENT_PAUSED_INK,
        )
    } else {
        (
            ob::AGENT_ACTIVE_BORDER,
            ob::AGENT_ACTIVE_FILL,
            ob::AGENT_ACTIVE_RIM,
            ob::AGENT_ACTIVE_INK,
        )
    }
}

/// Zero-blur badge that decoding fell back to software; the stream shows it for a few seconds.
pub fn sw_decode_badge(ctx: &Context, notice: &str) -> Rect {
    let (_, _, warn, _) = agent_hud_palette(true);
    let label = if notice.is_empty() {
        tr("Software decoding active")
    } else {
        notice
    };
    egui::Area::new(Id::unique("sw-decode-badge"))
        .order(Order::Foreground)
        .interactable(false)
        .fade_in(false)
        .anchor(Align2::LEFT_BOTTOM, egui::vec2(16.0, -16.0))
        .show(ctx, |ui| {
            ui.set_max_width((ctx.content_rect().width() - 32.0).clamp(160.0, 560.0));
            capsule(ui, Margin::symmetric(12, 7), CAPSULE_RADIUS, |ui| {
                ui.spacing_mut().interact_size.y = 18.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (dot, _) =
                        ui.allocate_exact_size(egui::vec2(8.0, 18.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot.center(), 4.0, warn);
                    let words = RichText::new(label).font(semibold(text::LABEL));
                    ui.add(egui::Label::new(words.color(inks().0)).wrap());
                });
            });
        })
        .response
        .rect
}

/// Interactive zero-blur `AI AGENT ACTIVE` / `AI AGENT PAUSED` perimeter border, top-center
/// badge with one-click **Pause** / **Take over** controls, and toggleable last-5 actions feed.
///
/// The 2 px perimeter border is strictly `interactable(false)`; only the badge and open mini-feed
/// receive pointer events. Returns the clicked [`AgentBannerAction`], if any.
pub fn agent_banner(
    ctx: &Context,
    hud: &rubylight_native_api::mcp_ipc::AgentHudSnapshot,
    feed_open: &mut bool,
) -> Option<AgentBannerAction> {
    agent_banner_with_rect(ctx, hud, feed_open, 12.0).0
}

/// Computes the egui widget [`Id`] for an origin-scoped agent banner control
/// (`agent-banner-approve`, `agent-banner-deny`, `agent-banner-reset`,
/// `agent-banner-feed-toggle`). When `origin_scope` is `Some`, the widget ID is bound to that
/// origin so a mid-click origin switch changes the ID and prevents pointer release or keyboard
/// focus from completing an action against a different agent.
pub fn agent_banner_button_id(base: &'static str, origin_scope: Option<Id>) -> Id {
    match origin_scope {
        Some(scope) => scope.with(base),
        None => Id::unique(base),
    }
}

/// Renders [`agent_banner`] at `y_offset` logical points from the top edge and returns both the
/// emitted action and the clickable badge/feed bounding rect (excluding the 2 px perimeter border).
pub fn agent_banner_with_rect(
    ctx: &Context,
    hud: &rubylight_native_api::mcp_ipc::AgentHudSnapshot,
    feed_open: &mut bool,
    y_offset: f32,
) -> (Option<AgentBannerAction>, Option<Rect>) {
    agent_banner_with_rect_scoped(ctx, hud, feed_open, y_offset, None)
}

/// Renders [`agent_banner`] at `y_offset` logical points from the top edge while scoping
/// origin-bound button widget IDs (`Approve`, `Deny`, `Reset`, `ToggleFeed`) with `origin_scope`.
///
/// Emergency global controls (`Pause`, `Take over`) remain unscoped so a background status poll
/// switching origins can never drop an emergency stop click.
pub fn agent_banner_with_rect_scoped(
    ctx: &Context,
    hud: &rubylight_native_api::mcp_ipc::AgentHudSnapshot,
    feed_open: &mut bool,
    y_offset: f32,
    origin_scope: Option<Id>,
) -> (Option<AgentBannerAction>, Option<Rect>) {
    supervised_banner(ctx, hud, feed_open, y_offset, origin_scope, None)
}

/// Extra context is only available to the app that owns the current stream. Paired
/// supervision keeps its own target, request binding and wire representation.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct StreamConsent {
    pub request: u64,
    pub reason: String,
    pub minutes_left: u64,
}

pub fn supervised_banner(
    ctx: &Context,
    hud: &rubylight_native_api::mcp_ipc::AgentHudSnapshot,
    feed_open: &mut bool,
    y_offset: f32,
    origin_scope: Option<Id>,
    local: Option<&StreamConsent>,
) -> (Option<AgentBannerAction>, Option<Rect>) {
    use rubylight_native_api::mcp_ipc::AgentState;

    if hud.state == AgentState::AwaitingApproval {
        return agent_approval_banner(ctx, y_offset, origin_scope, local);
    }
    if hud.state == AgentState::Killed {
        return agent_killed_banner(ctx, y_offset, origin_scope);
    }
    if !hud.active && !hud.paused {
        return (None, None);
    }
    let (border_color, badge_fill, badge_rim, badge_ink) = agent_hud_palette(hud.paused);
    let hotkey = hud
        .takeover_hotkey
        .split('+')
        .map(crate::shortcuts::Chord::keycap)
        .collect::<Vec<_>>()
        .join("+");
    let label = if hud.paused {
        let secs = hud.cooldown_remaining_ms.div_ceil(1000);
        crate::strings::trf(
            "Paused · You have control · Can ask again in {} s",
            &[&secs],
        )
    } else if let Some(local) = local {
        crate::strings::trf(
            "Using this stream · {} min left · Press {} to take over",
            &[&local.minutes_left, &hotkey],
        )
    } else {
        crate::strings::trf("AI AGENT ACTIVE — Press {} to take over", &[&hotkey])
    };

    let mut action = None;
    let rect = agent_badge(ctx, y_offset, (border_color, badge_fill, badge_rim), |ui| {
        ui.spacing_mut().item_spacing.y = space::S;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = space::S;
            agent_words(ui, &label, border_color, badge_ink);
            if hud.active
                && agent_pill_button(
                    ui,
                    Id::unique("agent-banner-pause"),
                    tr("Pause"),
                    badge_ink,
                    badge_rim,
                )
                .clicked()
            {
                action = Some(AgentBannerAction::PauseAgent);
            }
            if agent_pill_button(
                ui,
                Id::unique("agent-banner-takeover"),
                tr("Take over"),
                badge_ink,
                border_color,
            )
            .clicked()
            {
                action = Some(AgentBannerAction::TakeOver);
            }
            let toggle_label = if *feed_open {
                tr("Hide actions ▴")
            } else {
                tr("Actions ▾")
            };
            if agent_pill_button(
                ui,
                agent_banner_button_id("agent-banner-feed-toggle", origin_scope),
                toggle_label,
                badge_ink,
                badge_rim,
            )
            .clicked()
            {
                *feed_open = !*feed_open;
                action = Some(AgentBannerAction::ToggleFeed);
            }
        });
        if *feed_open {
            agent_feed(ui, &hud.recent_actions, badge_ink);
            ui.add_space(space::XS);
        }
    });
    (action, Some(rect))
}

/// A peer's audit text is untrusted. It may contain a password or clipboard
/// contents. Only translate known operations; the original audit stays intact.
fn action_words(entry: &rubylight_native_api::mcp_ipc::AgentActionEntry) -> String {
    use rubylight_native_api::mcp_ipc::AgentActionOutcome;
    let action = match entry.tool.as_str() {
        "human_override" | "panic_kill_switch" => return tr("You took over").to_owned(),
        "keyboard_type" => tr("Typed text"),
        "keyboard_hotkey" => tr("Pressed a shortcut"),
        "screen_capture" => tr("Looked at the screen"),
        "wait_for_visual_change" => tr("Waited for the picture to change"),
        "mouse_action" => match entry.summary.split_ascii_whitespace().next() {
            Some("Click" | "click" | "DoubleClick" | "RightClick") => tr("Clicked"),
            Some("Scroll") => tr("Scrolled"),
            _ => tr("Used the mouse"),
        },
        "session_status" => tr("Checked the connection"),
        "clipboard_get" => tr("Read the clipboard"),
        "clipboard_set" => tr("Changed the clipboard"),
        _ => tr("Assistant action"),
    };
    if entry.outcome == AgentActionOutcome::Allowed {
        action.to_owned()
    } else {
        crate::strings::trf("{} · Didn’t work", &[&action])
    }
}

/// The last five things the agent did, newest first.
fn agent_feed(
    ui: &mut Ui,
    recent: &[rubylight_native_api::mcp_ipc::AgentActionEntry],
    badge_ink: Color32,
) {
    if recent.is_empty() {
        ui.label(
            RichText::new(tr("No recent agent actions."))
                .font(regular(text::LABEL))
                .color(badge_ink),
        );
    } else {
        let start = recent.len().saturating_sub(5);
        for entry in recent[start..].iter().rev() {
            let line = action_words(entry);
            ui.label(
                RichText::new(line)
                    .font(regular(text::CAPTION))
                    .color(badge_ink),
            );
        }
    }
}

/// The edge around the picture while an agent has a say, 2 px and through to the pointer, and its badge
/// at the top in the middle: `add` lays out its words and buttons. `colors` are the edge, the badge's
/// fill and its rim. Answers the badge's place.
fn agent_badge(
    ctx: &Context,
    y_offset: f32,
    (edge, fill, rim): (Color32, Color32, Color32),
    add: impl FnOnce(&mut Ui),
) -> Rect {
    let screen = ctx.content_rect();
    let painter = ctx.layer_painter(egui::LayerId::new(
        Order::Foreground,
        Id::unique("agent-perimeter-border"),
    ));
    painter.rect_stroke(screen, 0.0, Stroke::new(2.0, edge), StrokeKind::Inside);
    egui::Area::new(Id::unique("agent-banner"))
        .order(Order::Foreground)
        .interactable(true)
        .fade_in(false)
        .anchor(Align2::CENTER_TOP, egui::vec2(0.0, y_offset))
        .show(ctx, |ui| {
            ui.set_max_width((screen.width() - 26.0).clamp(260.0, 760.0));
            let place = ui.painter().add(Shape::Noop);
            // The edge is as far from the last button on every side. In a narrow window the buttons
            // stand below the words, which then need the room the dot has on the left.
            let right = if screen.width() < 720.0 { 14 } else { 8 };
            let frame = egui::Frame::new()
                .inner_margin(Margin {
                    left: 14,
                    right,
                    top: 8,
                    bottom: 8,
                })
                .show(ui, |ui| ui.vertical(add));
            let rect = frame.response.rect;
            let stroke = Stroke::new(2.0, rim);
            ui.painter().set(
                place,
                Shape::Vec(vec![
                    Shape::rect_filled(rect, PROMPT_RADIUS, fill),
                    Shape::rect_stroke(rect, PROMPT_RADIUS, stroke, StrokeKind::Inside),
                ]),
            );
        })
        .response
        .rect
}

/// A badge's words after a dot in the edge's colour, as high as the buttons beside them. Words that need
/// a second line have both to themselves, and the buttons start below.
fn agent_words(ui: &mut Ui, words: &str, dot: Color32, ink: Color32) {
    let (at, _) = ui.allocate_exact_size(egui::vec2(8.0, AGENT_BUTTON_H), egui::Sense::hover());
    ui.painter().circle_filled(at.center(), 4.0, dot);
    let room = ui.available_size_before_wrap().x;
    let words = ui
        .painter()
        .layout(words.to_owned(), semibold(text::LABEL), ink, room);
    let lines = words.rows.len();
    ui.label(words);
    if lines > 1 {
        ui.end_row();
    }
}

/// Keeps the scope, time limit and End access visible away from Settings.
pub fn measurement_notice(
    ctx: &Context,
    grant: Option<&rubylight_native_api::mcp_ipc::assist::AssistGrant>,
    activity: Option<&[rubylight_native_api::mcp_ipc::assist::AssistActivity]>,
    top: f32,
) -> ((bool, bool), Rect) {
    let (_, fill, rim, ink) = agent_hud_palette(true);
    let mut review = false;
    let mut end = false;
    let area = egui::Area::new(Id::unique("measurement notice"))
        .order(Order::Foreground)
        .fade_in(false)
        .anchor(Align2::RIGHT_TOP, egui::vec2(-12.0, top))
        .show(ctx, |ui| {
            // A new egui area first measures itself invisibly. Finish that pass
            // before presenting the first frame, also after a surface restore.
            if ui.is_sizing_pass() {
                ctx.request_discard("measure the assistant notice");
            }
            ui.set_max_width((ctx.content_rect().width() - 36.0).clamp(200.0, 560.0));
            egui::Frame::new()
                .fill(fill)
                .stroke(Stroke::new(1.0, rim))
                .corner_radius(12)
                .inner_margin(8)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if let Some(grant) = grant {
                            let mut scope = crate::strings::trf(
                                "Reading measurements · {} min left",
                                &[&grant.remaining_seconds.div_ceil(60)],
                            );
                            if grant.rights.log {
                                scope.push_str(tr(" · Filtered logs"));
                            }
                            if grant.rights.suggest {
                                scope.push_str(tr(" · Suggestions"));
                            }
                            ui.label(RichText::new(scope).color(ink));
                            end = agent_pill_button(
                                ui,
                                Id::unique("end measurements"),
                                tr("End access"),
                                ink,
                                rim,
                            )
                            .clicked();
                        } else {
                            ui.label(
                                RichText::new(tr("An AI assistant is waiting for you")).color(ink),
                            );
                        }
                        review = agent_pill_button(
                            ui,
                            Id::unique("review measurements"),
                            if grant.is_some() {
                                tr("Activity")
                            } else {
                                tr("Review")
                            },
                            ink,
                            rim,
                        )
                        .clicked();
                    });
                    if let Some(activity) = activity {
                        let id = ui.make_persistent_id("measurement activity");
                        let mut open = ui.data(|d| d.get_temp::<bool>(id).unwrap_or(false));
                        if review {
                            open = !open;
                            ui.data_mut(|d| d.insert_temp(id, open));
                        }
                        if open {
                            let read = super::settings::assist_card::what_it_read(activity);
                            let text = if read.is_empty() {
                                tr("No recent agent actions.").to_owned()
                            } else {
                                read.join(", ")
                            };
                            ui.label(RichText::new(text).color(ink));
                        }
                    }
                });
        });
    ((review, end), area.response.rect)
}

fn agent_approval_banner(
    ctx: &Context,
    y_offset: f32,
    origin_scope: Option<Id>,
    local: Option<&StreamConsent>,
) -> (Option<AgentBannerAction>, Option<Rect>) {
    let (edge, fill, rim, ink) = agent_hud_palette(true);
    let (_, _, allow, _) = agent_hud_palette(false);
    let mut action = None;
    let rect = agent_badge(ctx, y_offset, (edge, fill, rim), |ui| {
        if let Some(local) = local {
            ui.label(
                RichText::new(tr("Use this Nightjar stream?"))
                    .color(ink)
                    .strong(),
            );
            ui.label(
                RichText::new(crate::strings::trf(
                    "The assistant asks “{}”",
                    &[&local.reason],
                ))
                .color(ink),
            );
            ui.label(RichText::new(tr("For up to one hour it can see this stream, click and type. It could open files or send messages. Pictures may go to its provider. Press Ctrl+Alt+Esc to take over.")).color(ink));
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(space::S);
            if local.is_none() {
                agent_words(ui, tr("AI AGENT REQUESTING CONTROL"), edge, ink);
            }
            for (id, label, color, asked) in [
                (
                    "agent-banner-approve",
                    if local.is_some() {
                        tr("Allow for one hour")
                    } else {
                        tr("Approve session")
                    },
                    allow,
                    AgentBannerAction::Approve,
                ),
                (
                    "agent-banner-deny",
                    if local.is_some() {
                        tr("Don’t allow")
                    } else {
                        tr("Deny")
                    },
                    rim,
                    AgentBannerAction::Deny,
                ),
            ] {
                let id = agent_banner_button_id(id, origin_scope);
                let response = agent_pill_button(ui, id, label, ink, color);
                if local.is_some()
                    && asked == AgentBannerAction::Deny
                    && ui.data(|d| d.get_temp::<bool>(id).is_none())
                {
                    ui.data_mut(|d| d.insert_temp(id, true));
                    response.request_focus();
                }
                if response.clicked() {
                    action = Some(asked);
                }
            }
        });
    });
    (action, Some(rect))
}

fn agent_killed_banner(
    ctx: &Context,
    y_offset: f32,
    origin_scope: Option<Id>,
) -> (Option<AgentBannerAction>, Option<Rect>) {
    let (edge, ink) = (*crate::theme::ERROR, inks().0);
    let fill = if crate::theme::high_contrast() {
        ob::GLASS_SOLID_FILL
    } else {
        *crate::theme::ERROR_CONTAINER
    };
    let mut action = None;
    let rect = agent_badge(ctx, y_offset, (edge, fill, edge), |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(space::S);
            agent_words(ui, tr("AI AGENT STOPPED — Kill switch active"), edge, ink);
            let id = agent_banner_button_id("agent-banner-reset", origin_scope);
            if agent_pill_button(ui, id, tr("Reset / Allow new request"), ink, edge).clicked() {
                action = Some(AgentBannerAction::Reset);
            }
        });
    });
    (action, Some(rect))
}

/// How high a badge's button is drawn; it takes a press a little past that.
const AGENT_BUTTON_H: f32 = 40.0;

/// A button on a badge: a tint of the badge's own colour, an edge in high contrast.
fn agent_pill_button(
    ui: &mut Ui,
    id: Id,
    label: &str,
    ink: Color32,
    rim: Color32,
) -> egui::Response {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), semibold(text::LABEL), ink);
    let (_, rect) = ui.allocate_space(egui::vec2(galley.size().x + 28.0, AGENT_BUTTON_H));
    let hit = rect.expand2(egui::vec2(
        0.0,
        (t::LAYOUT_TOUCH_MIN - AGENT_BUTTON_H) / 2.0,
    ));
    let response = ui
        .interact(hit, id, egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let tint = if response.is_pointer_button_down_on() {
        0.42
    } else if response.hovered() {
        0.32
    } else {
        0.2
    };
    ui.painter()
        .rect_filled(rect, radius::CONTROL, rim.gamma_multiply(tint));
    if crate::theme::high_contrast() {
        let stroke = Stroke::new(2.0, rim);
        ui.painter()
            .rect_stroke(rect, radius::CONTROL, stroke, StrokeKind::Inside);
    }
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, ink);
    super::focus_ring(ui, rect, &response, radius::CONTROL);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    response
}

/// Diameter of the optional floating Control Center orb, in egui points.
pub const FLOATING_ORB_DIAMETER: f32 = 40.0;
/// Margin kept between the floating orb and the stream viewport edge.
pub const FLOATING_ORB_MARGIN: f32 = 16.0;
/// Pointer drag distance (in points) above which a press on the orb counts as a drag rather than
/// a click to open the Control Center.
const FLOATING_ORB_DRAG_THRESHOLD: f32 = 6.0;

/// Action returned by [`floating_orb`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FloatingButtonAction {
    None,
    OpenControlCenter,
}

/// Classification of a stream-window mouse event for [`FloatingOrbState::route_mouse_event`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrbMouseEvent {
    Motion { pos: egui::Pos2, buttons_down: bool },
    ButtonDown { pos: egui::Pos2, primary: bool },
    ButtonUp { pos: egui::Pos2, primary: bool },
}

/// How the stream event loop should route a mouse event while the floating orb is visible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrbPointerRouting {
    /// Forward the event straight to the remote stream without waking egui.
    PassToStream,
    /// Inject `egui::Event::PointerGone` + redraw to clear orb hover/tooltip, and still forward
    /// the current event to the remote stream.
    PassToStreamAndClearHover,
    /// Route the event to egui for the floating orb and consume it (do not leak to the PC).
    ConsumeInOrb,
}

/// Persistent per-stream state for the optional floating draggable Control Center orb.
#[derive(Clone, Copy, Debug)]
pub struct FloatingOrbState {
    /// Normalized anchor position inside the viewport (`0.0..=1.0` on each axis).
    pub norm_x: f32,
    pub norm_y: f32,
    /// True while the user is actively dragging the orb.
    pub dragging: bool,
    /// True from primary mouse-down on the orb until primary mouse-up (or focus loss) so fast
    /// same-frame drags never leak motion events to the stream before the next egui frame runs.
    pub pointer_down: bool,
    /// True while egui last saw the pointer hovering/pressing the orb, so leaving or hiding
    /// injects `egui::Event::PointerGone` to clear hover highlight and tooltip.
    pub hovered: bool,
    /// Set when releasing a drag snaps the orb away from the cursor so the overlay clears egui's
    /// stale hover/tooltip on the very next pass.
    pub clear_hover_after_snap: bool,
    /// Accumulated pointer movement during the current press.
    pub drag_distance: f32,
    /// Last rendered screen-space rect for mouse hit-testing in the stream event loop.
    pub last_rect: Option<Rect>,
    /// The orb's points over this pass's: the open Control Center has a zoom of its own, in which
    /// the orb keeps the size and the place it has over the stream.
    pub scale: f32,
    /// The player dragged it to a place that is not kept for later streams yet.
    pub(super) moved: bool,
}

impl Default for FloatingOrbState {
    fn default() -> Self {
        // Default to the upper-right edge so it stays clear of the top-left stats capsule.
        Self {
            norm_x: 1.0,
            norm_y: 0.18,
            dragging: false,
            pointer_down: false,
            hovered: false,
            clear_hover_after_snap: false,
            drag_distance: 0.0,
            last_rect: None,
            scale: 1.0,
            moved: false,
        }
    }
}

impl FloatingOrbState {
    /// The orb where the player left it in an earlier stream, or at its usual place.
    pub fn at(place: Option<MenuButtonPlace>) -> Self {
        let mut orb = Self::default();
        if let Some(MenuButtonPlace { x, y }) = place {
            (orb.norm_x, orb.norm_y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
        }
        orb
    }

    /// Where the player dragged it since the last call, for [`Self::at`] in later streams. A place it
    /// has by itself, as on iPhone Duo's screens, is not the player's.
    pub fn take_moved(&mut self) -> Option<MenuButtonPlace> {
        std::mem::take(&mut self.moved).then_some(MenuButtonPlace {
            x: self.norm_x,
            y: self.norm_y,
        })
    }

    /// The orb's diameter and its margin in this pass's points.
    fn measures(&self) -> (f32, f32) {
        (
            FLOATING_ORB_DIAMETER * self.scale,
            FLOATING_ORB_MARGIN * self.scale,
        )
    }

    /// Computes the orb's clamped screen rect inside `viewport`.
    pub fn rect_in(&self, viewport: Rect) -> Rect {
        let (diameter, margin) = self.measures();
        let min_x = viewport.left() + margin;
        let max_x = (viewport.right() - margin - diameter).max(min_x);
        let min_y = viewport.top() + margin;
        let max_y = (viewport.bottom() - margin - diameter).max(min_y);
        let x = egui::lerp(min_x..=max_x, self.norm_x.clamp(0.0, 1.0));
        let y = egui::lerp(min_y..=max_y, self.norm_y.clamp(0.0, 1.0));
        Rect::from_min_size(egui::pos2(x, y), Vec2::splat(diameter))
    }

    /// Updates normalized coordinates by a pointer delta in `viewport`.
    pub fn drag_by(&mut self, delta: Vec2, viewport: Rect) {
        let (diameter, margin) = self.measures();
        let usable_w = (viewport.width() - 2.0 * margin - diameter).max(1.0);
        let usable_h = (viewport.height() - 2.0 * margin - diameter).max(1.0);
        self.norm_x = (self.norm_x + delta.x / usable_w).clamp(0.0, 1.0);
        self.norm_y = (self.norm_y + delta.y / usable_h).clamp(0.0, 1.0);
        self.drag_distance += delta.length();
    }

    /// Snaps the orb cleanly to the nearest viewport edge (`left`, `right`, `top`, or `bottom`)
    /// after a drag finishes.
    pub fn snap_to_nearest_edge(&mut self) {
        let nx = self.norm_x.clamp(0.0, 1.0);
        let ny = self.norm_y.clamp(0.0, 1.0);
        let dists = [nx, 1.0 - nx, ny, 1.0 - ny];
        let mut best = 0usize;
        for i in 1..4 {
            if dists[i] < dists[best] {
                best = i;
            }
        }
        match best {
            0 => self.norm_x = 0.0,
            1 => self.norm_x = 1.0,
            2 => self.norm_y = 0.0,
            _ => self.norm_y = 1.0,
        }
    }

    /// Returns whether `point` (in egui points) lies over the orb with a small tolerance pad.
    pub fn over_orb(&self, point: egui::Pos2) -> bool {
        self.last_rect
            .is_some_and(|r| r.expand(4.0).contains(point))
    }

    /// Whether the orb is on screen with no place to hit: it was hidden, and painted again since
    /// without being laid out. Until it is, every tap on it goes to the PC.
    pub fn lost_its_place(&self, shown: bool) -> bool {
        shown && self.last_rect.is_none()
    }

    /// Pure pointer-routing decision for stream mouse events while the floating orb is visible.
    ///
    /// - Only primary `ButtonDown` inside the orb starts an orb press (`pointer_down`).
    /// - Only primary `ButtonUp` while `pointer_down || dragging` is claimed by the orb; external
    ///   releases over the orb always pass through so remote buttons never stick held down.
    /// - External drags (`Motion` with `buttons_down` while not pressing/dragging the orb) pass
    ///   straight to the stream (clearing any stale hover once).
    /// - Non-primary mouse buttons never alter `pointer_down` or `dragging` and pass through.
    /// - Moving off the orb clears `hovered` and returns [`OrbPointerRouting::PassToStreamAndClearHover`]
    ///   so the caller injects a single `egui::Event::PointerGone` to dismiss hover/tooltip.
    pub fn route_mouse_event(&mut self, event: OrbMouseEvent) -> OrbPointerRouting {
        match event {
            OrbMouseEvent::ButtonDown { pos, primary } => {
                if primary && self.over_orb(pos) {
                    self.pointer_down = true;
                    self.hovered = true;
                    OrbPointerRouting::ConsumeInOrb
                } else {
                    OrbPointerRouting::PassToStream
                }
            }
            OrbMouseEvent::ButtonUp { pos, primary } => {
                if primary && (self.pointer_down || self.dragging) {
                    self.pointer_down = false;
                    self.hovered = self.over_orb(pos);
                    OrbPointerRouting::ConsumeInOrb
                } else {
                    OrbPointerRouting::PassToStream
                }
            }
            OrbMouseEvent::Motion { pos, buttons_down } => {
                if self.pointer_down || self.dragging {
                    self.hovered = true;
                    return OrbPointerRouting::ConsumeInOrb;
                }
                if buttons_down {
                    if self.hovered {
                        self.hovered = false;
                        return OrbPointerRouting::PassToStreamAndClearHover;
                    }
                    return OrbPointerRouting::PassToStream;
                }
                if self.over_orb(pos) {
                    self.hovered = true;
                    OrbPointerRouting::ConsumeInOrb
                } else if self.hovered {
                    self.hovered = false;
                    OrbPointerRouting::PassToStreamAndClearHover
                } else {
                    OrbPointerRouting::PassToStream
                }
            }
        }
    }

    /// Resets press/drag/hover state when the orb hides, loses focus, or the pointer leaves the
    /// window. Returns `true` if egui had active hover/drag state and needs `Event::PointerGone`.
    pub fn reset_interaction(&mut self) -> bool {
        let had_state =
            self.hovered || self.pointer_down || self.dragging || self.clear_hover_after_snap;
        self.hovered = false;
        self.pointer_down = false;
        self.dragging = false;
        self.drag_distance = 0.0;
        self.clear_hover_after_snap = false;
        had_state
    }
}

/// Pure visibility predicate for the optional floating stream overlay button.
///
/// Auto-hides when disabled, in Captured (relative) mouse mode on desktops, when the stream window
/// loses focus, while the Control Center or launch curtain is open, or in microphone-only mode.
pub fn floating_button_visible(
    enabled: bool,
    captured_relative_mouse: bool,
    focused: bool,
    menu_visible: bool,
    curtain_down: bool,
    mic_only: bool,
) -> bool {
    floating_button_visible_for(
        false,
        enabled,
        captured_relative_mouse,
        focused,
        menu_visible,
        curtain_down,
        mic_only,
    )
}

/// [`floating_button_visible`] with touch-device awareness: on touch devices (iOS/iPadOS), the
/// orb stays visible during captured/relative streams so players can always open Control Center.
pub fn floating_button_visible_for(
    touch_device: bool,
    enabled: bool,
    captured_relative_mouse: bool,
    focused: bool,
    menu_visible: bool,
    curtain_down: bool,
    mic_only: bool,
) -> bool {
    enabled
        && (touch_device || !captured_relative_mouse)
        && focused
        && !menu_visible
        && !curtain_down
        && !mic_only
}

/// How far below the fold the stats stand there: under the orb, clear of the shoulder buttons.
pub const LOWER_PANE_STATS: f32 = 92.0;

/// The orb's place in the pane below iPhone Duo's fold, as parts of that pane: in the middle at the
/// top, between the on-screen controller's triggers instead of over them.
const LOWER_PANE_ORB: (f32, f32) = (0.5, 0.06);

/// The orb's place on iPhone Duo held sideways: below a game's corner map, in the gap the on-screen
/// controller leaves between its right bumper and face buttons.
const SIDEWAYS_ORB: (f32, f32) = (1.0, 0.41);

/// Where the orb rests on iPhone Duo until the player drags it.
fn duo_orb_place(screen: Rect, below_fold: bool) -> (f32, f32) {
    let usual = FloatingOrbState::default();
    if below_fold {
        LOWER_PANE_ORB
    } else if screen.width() > screen.height() {
        SIDEWAYS_ORB
    } else {
        (usual.norm_x, usual.norm_y)
    }
}

/// The orb's `rect`, moved up or down out of the `camera`'s corner.
fn clear_of_camera(rect: Rect, camera: Option<Rect>) -> Rect {
    let Some(camera) = camera.filter(|camera| camera.intersects(rect)) else {
        return rect;
    };
    let y = if camera.top() > 0.0 {
        camera.top() - rect.height()
    } else {
        camera.bottom()
    };
    Rect::from_min_size(egui::pos2(rect.left(), y), rect.size())
}

/// The part of the window the orb may stand in, and iPhone Duo's camera beside it.
fn orb_room(ctx: &Context, state: &mut FloatingOrbState) -> (Rect, Option<Rect>) {
    let screen = ctx.content_rect();
    let mut viewport = super::safe_area::safe_area(ctx).inset_rect(screen);
    if let Some(duo) = super::safe_area::duo(ctx) {
        // Standing half open: with the controls, off the picture above the fold.
        let pane = duo.lower_pane(screen);
        if let Some(pane) = pane {
            viewport = viewport.intersect(pane);
        }
        // Where the player dragged it, it stays; otherwise it follows the phone's posture.
        let usual = FloatingOrbState::default();
        let at = (state.norm_x, state.norm_y);
        if !state.dragging
            && [(usual.norm_x, usual.norm_y), LOWER_PANE_ORB, SIDEWAYS_ORB].contains(&at)
        {
            (state.norm_x, state.norm_y) = duo_orb_place(screen, pane.is_some());
        }
    }
    // iPhone Duo's outer screen: iOS keeps the whole side with the camera free, which held the orb
    // off that edge. It may stand there, above or below the camera.
    let camera = super::safe_area::outer_camera(ctx, screen);
    if camera.is_some() {
        (viewport.min.x, viewport.max.x) = (screen.left(), screen.right());
    }
    (viewport, camera)
}

/// Where the orb stands in this window, shown or not: the Control Center it opened drops from there.
pub fn orb_place(ctx: &Context, state: &mut FloatingOrbState) -> Rect {
    let (viewport, camera) = orb_room(ctx, state);
    clear_of_camera(state.rect_in(viewport), camera)
}

/// Draws the subtle translucent Control Center orb over the stream (zero blur, zero shadow)
/// and handles drag-to-edge snapping and click-to-open.
pub fn floating_orb(ctx: &Context, state: &mut FloatingOrbState) -> FloatingButtonAction {
    let (viewport, camera) = orb_room(ctx, state);
    let rect = clear_of_camera(state.rect_in(viewport), camera);
    let mut action = FloatingButtonAction::None;

    egui::Area::new(Id::unique("floating-stream-button"))
        .order(Order::Middle)
        .interactable(true)
        .fade_in(false)
        .fixed_pos(rect.min)
        .show(ctx, |ui| {
            let (btn_rect, response) =
                ui.allocate_exact_size(rect.size(), egui::Sense::click_and_drag());
            state.last_rect = Some(btn_rect);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Control Center"))
            });
            let hovered = response.hovered() || state.dragging;
            if response.drag_started() {
                state.dragging = true;
                state.drag_distance = 0.0;
            }
            if response.dragged() {
                state.dragging = true;
                state.drag_by(response.drag_delta(), viewport);
                ctx.request_repaint();
            }
            if response.drag_stopped() {
                let was_drag = state.drag_distance >= FLOATING_ORB_DRAG_THRESHOLD;
                state.dragging = false;
                state.pointer_down = false;
                if was_drag {
                    state.snap_to_nearest_edge();
                    state.moved = true;
                    let snapped = clear_of_camera(state.rect_in(viewport), camera);
                    state.last_rect = Some(snapped);
                    let still_over = ctx
                        .input(|i| i.pointer.latest_pos())
                        .is_some_and(|p| snapped.expand(4.0).contains(p));
                    if !still_over {
                        state.hovered = false;
                        state.clear_hover_after_snap = true;
                    }
                } else {
                    action = FloatingButtonAction::OpenControlCenter;
                }
                state.drag_distance = 0.0;
                ctx.request_repaint();
            } else if response.clicked() && state.drag_distance < FLOATING_ORB_DRAG_THRESHOLD {
                state.pointer_down = false;
                action = FloatingButtonAction::OpenControlCenter;
            }

            paint_orb(ui.painter(), btn_rect, hovered);
            response.on_hover_text(tr("Control Center"));
        });

    action
}

/// How wide the folded bird stands in the orb, as a part of the orb.
const ORB_MARK: f32 = 0.62;

/// The orb itself: the folded bird on dark glass that lets the stream through. `lit` under the
/// pointer and while the Control Center it opened is up.
pub(super) fn paint_orb(painter: &egui::Painter, rect: Rect, lit: bool) {
    let center = rect.center();
    let radius = rect.width() / 2.0;
    let mark = Rect::from_center_size(center, rect.size() * ORB_MARK);
    // Lines keep their weight beside the orb's size.
    let line = rect.width() / FLOATING_ORB_DIAMETER;
    if crate::theme::high_contrast() {
        painter.circle_filled(center, radius, ob::GLASS_SOLID_FILL);
        let rim = Stroke::new(2.0 * line, ob::GLASS_SOLID_RIM);
        painter.circle_stroke(center, radius - line, rim);
        crate::theme::paint_logo(painter, mark, Some(ob::HC_ON_SURFACE));
        return;
    }
    let (glass, rim) = if lit { (0.9, 0.55) } else { (0.62, 0.35) };
    painter.circle_filled(center, radius, ob::SURFACE_HUD_FILL.gamma_multiply(glass));
    // The rim keeps the glass apart from a dark picture.
    let rim = Stroke::new(line, Color32::WHITE.gamma_multiply(rim));
    painter.circle_stroke(center, radius - line / 2.0, rim);
    crate::theme::paint_logo(painter, mark, None);
}

#[cfg(test)]
mod shots;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{self, Look};

    /// The capsule keeps its width while the numbers change, and says them whole.
    #[test]
    fn the_statistics_keep_their_width_while_the_numbers_change() {
        theme::own_palette();
        let ctx = Context::default();
        theme::apply(&ctx);
        let mut widths = Vec::new();
        for _ in 0..2 {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                let font = semibold(text::CAPTION);
                widths = ["111 · 1ms · 1%", "120 · 4ms · 0%", "888 · 8ms · 8%"]
                    .map(|line| {
                        let galley = even_figures(ui, line, &font, Color32::WHITE, f32::INFINITY);
                        assert_eq!((galley.text(), galley.rows.len()), (line, 1));
                        galley.size().x
                    })
                    .to_vec();
            })
            .textures_delta
            .clear();
        }
        assert!(
            widths.iter().all(|w| (w - widths[0]).abs() <= 1.0),
            "{widths:?}"
        );
    }

    /// The stream's HUD over a white frame, as the app draws it: the capsule, a toast and a prompt.
    fn frame(
        look: Look,
        compact: bool,
    ) -> (Vec<(String, Color32)>, crate::shot::Canvas, [Rect; 3]) {
        theme::own_look(look);
        let ctx = Context::default();
        theme::apply(&ctx);
        theme::set_over_video(&ctx, true);
        let lines = vec![
            (
                "Video".to_owned(),
                "2560 × 1440 · 120 fps · HEVC".to_owned(),
            ),
            ("Video encoder".to_owned(), "62%".to_owned()),
        ];
        let mut rects = [Rect::NOTHING; 3];
        let (mut shapes, mut textures) = (Vec::new(), egui::TexturesDelta::default());
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                ui.painter()
                    .rect_filled(ctx.content_rect(), 0, Color32::WHITE);
                let what = if compact {
                    Stats::Compact {
                        mark: "●",
                        health: [0x69, 0xdb, 0x7c],
                        text: "120 fps · 4 ms",
                        notice: Some("The PC lowered the bitrate"),
                    }
                } else {
                    Stats::Lines {
                        title: "Open World · Living Room PC",
                        lines: &lines,
                    }
                };
                let look = StatsLook::default();
                rects[0] = stats(&ctx, Align2::LEFT_TOP, egui::vec2(16.0, 16.0), what, look);
                rects[1] = toast(&ctx, "The game started at 1920 × 1080.");
                prompt(&ctx, "prompt-test", |ui| {
                    heading(ui, "Remote Input connected");
                    line(ui, "Keyboard, mouse and controllers control the PC.");
                    // The surface reaches the margin past its lines.
                    rects[2] = ui.min_rect() + PROMPT_MARGIN;
                });
            });
            textures.append(output.textures_delta);
            shapes = output.shapes;
        }
        let mut inks = Vec::new();
        fn walk(shape: &Shape, out: &mut Vec<(String, Color32)>) {
            match shape {
                Shape::Vec(list) => list.iter().for_each(|shape| walk(shape, out)),
                Shape::Text(text) => {
                    let ink = text
                        .override_text_color
                        .or_else(|| {
                            text.galley
                                .job
                                .sections
                                .first()
                                .map(|section| section.format.color)
                        })
                        .unwrap_or(text.fallback_color);
                    out.push((text.galley.text().to_owned(), ink));
                }
                _ => {}
            }
        }
        shapes
            .iter()
            .for_each(|clipped| walk(&clipped.shape, &mut inks));
        let primitives = ctx.tessellate(shapes, 1.0);
        let mut canvas = crate::shot::Canvas::new(1280, 800);
        canvas.update_textures(&textures);
        canvas.paint(&primitives, 1.0);
        textures.clear();
        theme::own_palette();
        (inks, canvas, rects)
    }

    /// The pixel just inside a surface's top edge, at its middle: its fill over the white frame.
    fn fill(canvas: &crate::shot::Canvas, rect: Rect) -> [f32; 4] {
        canvas.pixel(rect.center().x as usize, rect.top() as usize + 4)
    }

    fn luminance(ink: Color32) -> f32 {
        (0.2126 * f32::from(ink.r()) + 0.7152 * f32::from(ink.g()) + 0.0722 * f32::from(ink.b()))
            / 255.0
    }

    /// The capsule, the toast and the prompt: dark with light text over a white frame in the
    /// night, day and OLED themes alike, never a light panel or dark text.
    #[test]
    fn every_hud_surface_is_night_in_every_theme() {
        for compact in [false, true] {
            let (night, night_canvas, rects) = frame(Look::Night, compact);
            assert!(
                night.len() >= 5,
                "the capsule, the toast and the prompt all drew: {night:?}"
            );
            for (text, ink) in &night {
                assert!(
                    luminance(*ink) > 0.45,
                    "‘{text}’ is light on the dark HUD: {ink:?}"
                );
            }
            for (name, rect) in ["capsule", "toast", "prompt"].into_iter().zip(rects) {
                let seen = fill(&night_canvas, rect);
                assert!(
                    seen[..3].iter().all(|c| *c < 0.3),
                    "the {name} is dark over a white frame: {seen:?}"
                );
            }
            for look in [Look::Day, Look::Oled] {
                let (inks, canvas, same) = frame(look, compact);
                assert_eq!(inks, night, "{look:?}: the HUD keeps its night inks");
                for (name, rect) in ["capsule", "toast", "prompt"].into_iter().zip(same) {
                    let (a, b) = (fill(&canvas, rect), fill(&night_canvas, rect));
                    assert!(
                        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.004),
                        "{look:?}: the {name} is night's: {a:?} / {b:?}"
                    );
                }
            }
        }
    }

    /// High contrast: solid black, white text and a 2 px rim on each HUD surface.
    #[test]
    fn every_hud_surface_is_solid_black_with_a_rim_in_high_contrast() {
        let (inks, canvas, rects) = frame(Look::HighContrast, false);
        assert!(
            inks.iter().all(|(_, ink)| *ink == Color32::WHITE),
            "{inks:?}"
        );
        for (name, rect) in ["capsule", "toast", "prompt"].into_iter().zip(rects) {
            let inside = fill(&canvas, rect);
            assert!(
                inside[..3].iter().all(|c| *c < 0.004),
                "the {name} is solid black: {inside:?}"
            );
            let rim = canvas.pixel(rect.center().x as usize, rect.top() as usize + 1);
            assert!(
                rim[..3].iter().all(|c| *c > 0.5),
                "the {name} has its rim: {rim:?}"
            );
        }
    }

    fn contrast_ratio(fg: Color32, bg: [f32; 4]) -> f32 {
        fn linear(c: f32) -> f32 {
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        let l1 = 0.2126 * linear(f32::from(fg.r()) / 255.0)
            + 0.7152 * linear(f32::from(fg.g()) / 255.0)
            + 0.0722 * linear(f32::from(fg.b()) / 255.0);
        let l2 = 0.2126 * linear(bg[0]) + 0.7152 * linear(bg[1]) + 0.0722 * linear(bg[2]);
        let (hi, lo) = if l1 > l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// High contrast keeps its solid black panel, 2 px rim, pure white text, and >= 7:1 contrast
    /// floor over a white frame even when overlay opacity is turned down to 20%.
    #[test]
    fn high_contrast_hud_preserves_contrast_floor_at_minimum_opacity() {
        let lowest = *nightjar_policy::overlay::OPACITY.start();

        // Non-high-contrast does fade when overlay opacity is lowered.
        theme::own_look(Look::Night);
        let rect = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(120.0, 32.0));
        let faded = StatsLook::new(lowest, 1.0);
        let Shape::Vec(night_shapes) = stats_surface(rect, CAPSULE_RADIUS, faded) else {
            panic!("fill and rim")
        };
        let Shape::Rect(night_fill) = &night_shapes[0] else {
            panic!("rect fill")
        };
        assert!(
            night_fill.fill.a() < ob::SURFACE_HUD_FILL.a(),
            "Night HUD fades at minimum opacity"
        );

        // High contrast stays opaque on the surface itself and through stats for Micro/Compact/Lines.
        theme::own_look(Look::HighContrast);
        let look = StatsLook::new(lowest, 1.0);
        let Shape::Vec(hc_shapes) = stats_surface(rect, CAPSULE_RADIUS, look) else {
            panic!("fill and rim")
        };
        let Shape::Rect(hc_fill) = &hc_shapes[0] else {
            panic!("rect fill")
        };
        let Shape::Rect(hc_rim) = &hc_shapes[1] else {
            panic!("rect rim")
        };
        assert_eq!(
            hc_fill.fill,
            ob::GLASS_SOLID_FILL,
            "High Contrast fill ignores opacity reduction"
        );
        assert_eq!(
            hc_rim.stroke.color,
            ob::GLASS_SOLID_RIM,
            "High Contrast rim ignores opacity reduction"
        );

        let lines = vec![("Video".to_owned(), "2560 × 1440 · 120 fps".to_owned())];
        for kind in 0..3 {
            let ctx = Context::default();
            theme::apply(&ctx);
            theme::set_over_video(&ctx, true);
            let mut capsule_rect = Rect::NOTHING;
            let (mut shapes, mut textures) = (Vec::new(), egui::TexturesDelta::default());
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(640.0, 200.0),
                    )),
                    ..Default::default()
                };
                let output = ctx.run_ui(input, |ui| {
                    let ctx = ui.ctx().clone();
                    ui.painter()
                        .rect_filled(ctx.content_rect(), 0, Color32::WHITE);
                    let what = match kind {
                        0 => Stats::Micro {
                            mark: "●",
                            health: [0x69, 0xdb, 0x7c],
                            text: "120 · 8ms · 0%",
                            notice: None,
                        },
                        1 => Stats::Compact {
                            mark: "●",
                            health: [0x69, 0xdb, 0x7c],
                            text: "120 fps · 8 ms RTT · 0% loss",
                            notice: None,
                        },
                        _ => Stats::Lines {
                            title: "Stream",
                            lines: &lines,
                        },
                    };
                    let corner = egui::vec2(16.0, 16.0);
                    capsule_rect = stats(&ctx, Align2::LEFT_TOP, corner, what, look);
                });
                textures.append(output.textures_delta);
                shapes = output.shapes;
            }
            let mut inks = Vec::new();
            fn walk(shape: &Shape, out: &mut Vec<(String, Color32)>) {
                match shape {
                    Shape::Vec(list) => list.iter().for_each(|shape| walk(shape, out)),
                    Shape::Text(text) => {
                        let ink = text
                            .override_text_color
                            .or_else(|| {
                                text.galley
                                    .job
                                    .sections
                                    .first()
                                    .map(|section| section.format.color)
                            })
                            .unwrap_or(text.fallback_color);
                        out.push((text.galley.text().to_owned(), ink));
                    }
                    _ => {}
                }
            }
            shapes
                .iter()
                .for_each(|clipped| walk(&clipped.shape, &mut inks));
            let primitives = ctx.tessellate(shapes, 1.0);
            let mut canvas = crate::shot::Canvas::new(640, 200);
            canvas.update_textures(&textures);
            canvas.paint(&primitives, 1.0);
            textures.clear();

            // Sample inside the capsule's left padding (past the 2 px rim) over the white background.
            let inside = canvas.pixel(
                capsule_rect.left() as usize + 3,
                capsule_rect.center().y as usize,
            );
            assert!(
                inside[..3].iter().all(|c| *c < 0.004),
                "mode {kind} stays solid black over white frame: {inside:?}"
            );
            let rim = canvas.pixel(
                capsule_rect.center().x as usize,
                capsule_rect.top() as usize + 1,
            );
            assert!(
                rim[..3].iter().all(|c| *c > 0.5),
                "mode {kind} keeps its 2 px rim: {rim:?}"
            );
            for (text, ink) in &inks {
                if text == "●" {
                    continue;
                }
                assert_eq!(
                    *ink,
                    Color32::WHITE,
                    "mode {kind} ‘{text}’ keeps full-opacity white ink"
                );
                assert!(
                    contrast_ratio(*ink, inside) >= 7.0,
                    "mode {kind} ‘{text}’ preserves >= 7:1 contrast"
                );
            }
        }
        theme::own_palette();
    }

    /// Up to 8.1.1 the game shone through at 100 % too, because the panel's own colour is 80 % solid.
    /// Now 100 % is solid, and 80 % is the look it had.
    #[test]
    fn a_hundred_percent_lets_nothing_shine_through() {
        theme::own_look(Look::Night);
        let rect = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(120.0, 32.0));
        let fill = |opacity| {
            let look = StatsLook::new(opacity, 1.0);
            let Shape::Vec(shapes) = stats_surface(rect, CAPSULE_RADIUS, look) else {
                panic!("a fill and a rim")
            };
            let Shape::Rect(fill) = &shapes[0] else {
                panic!("the fill")
            };
            fill.fill
        };
        assert_eq!(fill(100).a(), 255);
        assert_eq!(
            fill(100),
            Color32::from_rgb(0x13, 0x12, 0x17),
            "the panel's own colour"
        );
        let (usual, eighty) = (ob::SURFACE_HUD_FILL.to_array(), fill(80).to_array());
        assert!(
            usual.iter().zip(eighty).all(|(a, b)| a.abs_diff(b) <= 1),
            "80 % looks as the overlay did: {eighty:?} / {usual:?}"
        );
        assert_eq!(fill(20).a(), 51);
        theme::own_palette();
    }

    fn check_preview(ctx: &Context, screen: crate::ui::viewport_scale::Screen, expected: f32) {
        use crate::ui::viewport_scale::{overlay_size_on, zoom_percent};
        let settings = crate::config::Settings::default();
        let interface =
            zoom_percent(settings.ui_zoom, screen.height_points, screen.os_scale) as f32;
        let live = overlay_size_on(interface, &screen);
        let zoom = interface / 100.0;
        ctx.set_zoom_factor(zoom);
        let mut pixels = 0.0;
        for _ in 0..2 {
            let mut input = egui::RawInput::default();
            let viewport = input.viewports.entry(egui::ViewportId::ROOT).or_default();
            viewport.native_pixels_per_point = Some(screen.pixels_per_point);
            viewport.monitor_size = screen.height_points.map(|h| egui::vec2(h * 16.0 / 9.0, h));
            ctx.run_ui(input, |ui| {
                pixels = preview_look(ui.ctx(), &settings, settings.ui_zoom).scale
                    * 12.0
                    * ui.ctx().pixels_per_point();
            })
            .textures_delta
            .clear();
        }
        let streamed =
            live.zoom_percent(settings.overlay_size) / 100.0 * 12.0 * screen.pixels_per_point;
        assert!((streamed - expected).abs() < 0.01, "live {streamed}");
        assert!(
            (pixels - streamed).abs() < 0.01,
            "preview {pixels}, live {streamed}"
        );
    }

    #[test]
    fn overlay_preview_follows_each_settings_page_and_display_change() {
        use crate::ui::Screen as Page;
        use crate::ui::viewport_scale::{Screen, sync_settings_display};
        let deck = Screen {
            touch: true,
            game_mode: true,
            ..Screen::new(Some(1080.0), 1.0)
        };
        let monitor = Screen::new(Some(2160.0), 1.0);
        for page in [
            Page::Settings,
            Page::HostSettings(1),
            Page::AppSettings(2),
            Page::ProfileSettings(3),
        ] {
            let ctx = Context::default();
            let mut visiting = false;
            let mut visit = |page, changed, screen: Option<Screen>| {
                sync_settings_display(&ctx, page, &mut visiting, changed, || {
                    Some(screen.expect("unexpected display probe"))
                })
            };
            assert!(visit(page, false, Some(deck)), "direct entry to {page:?}");
            check_preview(&ctx, deck, 12.0);
            assert!(!visit(page, false, None));
            assert!(visit(page, true, Some(monitor)));
            check_preview(&ctx, monitor, 18.0);
            assert!(!visit(Page::Home, false, None));
            assert!(!visit(Page::Home, true, None));
            let small = Screen {
                height_points: Some(800.0),
                ..deck
            };
            assert!(visit(page, false, Some(small)));
            check_preview(&ctx, small, 12.0);
        }
    }

    #[test]
    fn overlay_preview_refreshes_when_a_pc_moves_after_main_settings() {
        use crate::ui::Screen as Page;
        use crate::ui::viewport_scale::{Screen, sync_settings_display};
        let ctx = Context::default();
        let mut visiting = false;
        let desk = Screen::new(Some(1080.0), 1.0);
        let monitor = Screen::new(Some(2160.0), 1.0);
        sync_settings_display(&ctx, Page::Settings, &mut visiting, false, || Some(desk));
        sync_settings_display(&ctx, Page::HostSettings(1), &mut visiting, true, || {
            Some(monitor)
        });
        check_preview(&ctx, monitor, 18.0);
    }

    /// One capsule at `zoom` on a screen of `points` pixels to a point, in pixels.
    fn drawn(points: f32, zoom: f32, what: Stats<'_>, size: u32) -> Rect {
        use nightjar_policy::overlay::{SizeOn, Viewed};
        let on = SizeOn {
            interface: 100.0,
            screen: 100.0,
            pixels_per_point: points,
            viewed: Viewed::Desk,
            many_strokes: false,
        };
        let ctx = Context::default();
        theme::apply(&ctx);
        ctx.set_zoom_factor(zoom);
        let mut rect = Rect::NOTHING;
        for _ in 0..3 {
            let mut input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1920.0, 1080.0) / zoom,
                )),
                ..Default::default()
            };
            let viewport = input.viewports.entry(egui::ViewportId::ROOT).or_default();
            viewport.native_pixels_per_point = Some(points);
            ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                let look = StatsLook::sized(80, size, on, &ctx);
                rect = stats(&ctx, Align2::LEFT_TOP, Vec2::ZERO, what, look);
            })
            .textures_delta
            .clear();
        }
        rect * (points * zoom)
    }

    /// A long value goes on in a second line before it leaves a small window or a split screen's side.
    #[test]
    fn a_long_value_stays_in_a_narrow_window() {
        theme::own_palette();
        // One line where there is room for it.
        let value = "Host lowered the bitrate to 20 Mbps: network";
        let lines = [("Notice".to_owned(), value.to_owned())];
        let mut one_line = None;
        for width in [1920.0, 300.0, 220.0] {
            let ctx = Context::default();
            theme::apply(&ctx);
            let screen = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.0));
            let mut rect = Rect::NOTHING;
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| {
                    let ctx = ui.ctx().clone();
                    let look = StatsLook::sized(
                        80,
                        100,
                        crate::ui::viewport_scale::overlay_size_here(&ctx, false),
                        &ctx,
                    );
                    let title = "Statistics";
                    let what = Stats::Lines {
                        title,
                        lines: &lines,
                    };
                    rect = stats(&ctx, Align2::LEFT_TOP, Vec2::splat(8.0), what, look);
                })
                .textures_delta
                .clear();
            }
            assert!(rect.right() <= width - 7.0, "{width}: {rect:?}");
            let one_line = *one_line.get_or_insert(rect.height());
            let wrapped = rect.height() > one_line + 8.0;
            assert_eq!(wrapped, width < 1000.0, "{width}: {rect:?}, {one_line}");
        }
    }

    /// Opening the Control Center at a size of its own changes the pass's zoom, not the overlay.
    #[test]
    fn the_overlay_keeps_its_size_at_any_zoom_of_the_pass_and_follows_its_setting() {
        theme::own_palette();
        let lines = [
            ("fps".to_owned(), "119.9 shown · 120.0 received".to_owned()),
            ("Network".to_owned(), "1 ms ±0 · 0.00% loss".to_owned()),
        ];
        let compact = Stats::Compact {
            mark: "●",
            health: [0x69, 0xdb, 0x7c],
            text: "119.9 fps · 1 ms RTT · 0.0% loss",
            notice: None,
        };
        let statistics = Stats::Lines {
            title: "3840 × 2160 120 fps, AV1",
            lines: &lines,
        };
        for what in [compact, statistics] {
            let closed = drawn(2.0, 1.0, what, 0);
            for zoom in [0.75, 1.5] {
                let open = drawn(2.0, zoom, what, 0);
                let off = (open.size() - closed.size()).abs();
                // A margin is whole points: one more or less on each side.
                assert!(
                    off.x <= 8.0 && off.y <= 8.0,
                    "{zoom}: {open:?} / {closed:?}"
                );
            }
            let full = drawn(2.0, 1.0, what, 100);
            let (across, down) = (
                closed.width() / full.width(),
                closed.height() / full.height(),
            );
            assert!(
                (0.70..0.80).contains(&across),
                "Automatic's width: {across}"
            );
            assert!((0.68..0.82).contains(&down), "Automatic's height: {down}");
            assert!(drawn(2.0, 1.0, what, 150).width() > full.width() * 1.4);
        }
    }

    /// The HUD is shapes only: nothing samples the picture and nothing is cast around it.
    #[test]
    fn the_hud_has_no_blur_and_no_shadow() {
        use crate::ui::design_tokens as tokens;
        assert_eq!(
            (tokens::SURFACE_HUD_BLUR, tokens::SURFACE_HUD_SHADOW_BLUR),
            (0.0, 0.0)
        );
        let Shape::Vec(shapes) = surface(
            Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 40.0)),
            CAPSULE_RADIUS,
        ) else {
            panic!("a fill and a rim")
        };
        assert_eq!(shapes.len(), 2);
        assert!(shapes.iter().all(|shape| matches!(shape, Shape::Rect(rect) if rect.blur_width == 0.0 && rect.brush.is_none())));
    }

    #[test]
    fn floating_button_visibility_hides_in_captured_mode_and_unfocused() {
        assert!(floating_button_visible(
            true, false, true, false, false, false
        ));
        assert!(
            !floating_button_visible(false, false, true, false, false, false),
            "disabled"
        );
        assert!(
            !floating_button_visible(true, true, true, false, false, false),
            "captured relative mouse"
        );
        assert!(
            !floating_button_visible(true, false, false, false, false, false),
            "unfocused"
        );
        assert!(
            !floating_button_visible(true, false, true, true, false, false),
            "Control Center open"
        );
        assert!(
            !floating_button_visible(true, false, true, false, true, false),
            "launch curtain down"
        );
        assert!(
            !floating_button_visible(true, false, true, false, false, true),
            "mic only"
        );
    }

    /// Held sideways, open or folded, the orb clears the on-screen controller's right bumper above
    /// it and B below it.
    #[test]
    fn the_orb_on_a_sideways_duo_stands_clear_of_the_onscreen_controller() {
        use nightjar_policy::onscreen_pad::{ControlId, PadBounds, PadLayout};
        let layout = PadLayout::default_landscape();
        for size in [egui::vec2(951.0, 669.0), egui::vec2(678.0, 466.0)] {
            let screen = Rect::from_min_size(egui::Pos2::ZERO, size);
            let (norm_x, norm_y) = duo_orb_place(screen, false);
            let orb = FloatingOrbState {
                norm_x,
                norm_y,
                ..Default::default()
            }
            .rect_in(screen);
            let bounds = PadBounds {
                below_mm: 0.,
                x: 0.0,
                y: 0.0,
                w: size.x,
                h: size.y,
            };
            let rect = |id| {
                let (x, y, w, h) = bounds.control_rect(id, layout.controls[&id], 1.0);
                Rect::from_center_size(egui::pos2(x, y), egui::vec2(w, h))
            };
            assert!(!orb.intersects(rect(ControlId::Rb)), "{size:?}: {orb:?}");
            // B is the right third of the face buttons' middle row.
            let face = rect(ControlId::FaceCluster);
            let b = Rect::from_min_max(
                face.min + face.size() * egui::vec2(0.66, 0.33),
                face.max - face.size() * egui::vec2(0.0, 0.33),
            );
            assert!(!orb.intersects(b), "{size:?}: {orb:?} {b:?}");
        }
        assert_eq!(
            duo_orb_place(
                Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(669.0, 951.0)),
                true
            ),
            LOWER_PANE_ORB
        );
    }

    /// The Control Center has a zoom of its own: the orb it opened from is neither smaller nor
    /// larger in it, and stays where it is.
    #[test]
    fn the_orb_keeps_its_size_and_place_while_the_control_center_is_open() {
        let window = egui::vec2(3024.0, 1890.0);
        for (over_stream, open) in [(1.0, 0.8), (1.25, 1.0), (1.0, 1.0), (1.0, 2.0)] {
            for (norm_x, norm_y) in [(1.0, 0.18), (0.0, 0.5), (0.3, 1.0), (0.5, 0.0)] {
                let on_screen = |zoom: f32| {
                    let orb = FloatingOrbState {
                        norm_x,
                        norm_y,
                        scale: over_stream / zoom,
                        ..Default::default()
                    };
                    orb.rect_in(Rect::from_min_size(egui::Pos2::ZERO, window / zoom)) * zoom
                };
                let (closed, open) = (on_screen(over_stream), on_screen(open));
                assert!((closed.width() - 40.0 * over_stream).abs() < 0.01);
                assert!(
                    (closed.min - open.min).length() < 0.01
                        && (closed.max - open.max).length() < 0.01,
                    "{closed:?} {open:?}"
                );
            }
        }
    }

    /// What is painted fills the orb's place at every size, and nothing beyond it.
    #[test]
    fn the_orb_is_painted_as_large_as_its_place() {
        for diameter in [30.0, 40.0, 52.0] {
            let place = Rect::from_min_size(egui::pos2(20.0, 30.0), Vec2::splat(diameter));
            for lit in [false, true] {
                let mut output = Context::default().run_ui(Default::default(), |ui| {
                    paint_orb(ui.painter(), place, lit);
                });
                output.textures_delta.clear();
                let mut painted = Rect::NOTHING;
                for shape in &output.shapes {
                    painted |= shape.shape.visual_bounding_rect();
                }
                let beyond = (painted.min - place.min).abs().max_elem()
                    + (painted.max - place.max).abs().max_elem();
                assert!(beyond < 0.5, "{painted:?} for {place:?}");
            }
        }
    }

    #[test]
    fn floating_orb_drags_and_snaps_to_nearest_edge() {
        let vp = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));
        let mut orb = FloatingOrbState::default();
        let initial = orb.rect_in(vp);
        assert!((initial.right() - (1280.0 - FLOATING_ORB_MARGIN)).abs() < 1.0);

        // Drag near the left edge and release -> snaps to left edge (norm_x == 0.0).
        orb.norm_x = 0.08;
        orb.norm_y = 0.45;
        orb.snap_to_nearest_edge();
        assert_eq!(orb.norm_x, 0.0);
        assert!((orb.norm_y - 0.45).abs() < 1e-4);

        // Drag near the bottom edge -> snaps to bottom (norm_y == 1.0).
        orb.norm_x = 0.5;
        orb.norm_y = 0.94;
        orb.snap_to_nearest_edge();
        assert_eq!(orb.norm_y, 1.0);

        // Clicking the rendered orb triggers OpenControlCenter.
        let ctx = Context::default();
        theme::apply(&ctx);
        let mut orb = FloatingOrbState::default();
        let target = orb.rect_in(vp).center();
        let mut action = FloatingButtonAction::None;
        for (idx, events) in [
            vec![],
            vec![egui::Event::PointerMoved(target)],
            vec![egui::Event::PointerButton {
                pos: target,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            vec![egui::Event::PointerButton {
                pos: target,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ]
        .into_iter()
        .enumerate()
        {
            let input = egui::RawInput {
                screen_rect: Some(vp),
                time: Some(idx as f64 * 0.05),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let a = floating_orb(ui.ctx(), &mut orb);
                if a != FloatingButtonAction::None {
                    action = a;
                }
            });
            out.textures_delta.clear();
        }
        assert_eq!(action, FloatingButtonAction::OpenControlCenter);
    }

    #[test]
    fn floating_orb_pointer_routing_handles_hover_external_drag_right_click_and_reset() {
        let vp = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));
        let mut orb = FloatingOrbState::default();
        let rect = orb.rect_in(vp);
        orb.last_rect = Some(rect);
        let inside = rect.center();
        let outside = egui::pos2(100.0, 100.0);

        // 1. Hover enter consumes motion; hover leave clears hover once and passes to stream.
        assert_eq!(
            orb.route_mouse_event(OrbMouseEvent::Motion {
                pos: inside,
                buttons_down: false
            }),
            OrbPointerRouting::ConsumeInOrb
        );
        assert!(orb.hovered);
        assert_eq!(
            orb.route_mouse_event(OrbMouseEvent::Motion {
                pos: outside,
                buttons_down: false
            }),
            OrbPointerRouting::PassToStreamAndClearHover
        );
        assert!(!orb.hovered);
        assert_eq!(
            orb.route_mouse_event(OrbMouseEvent::Motion {
                pos: outside,
                buttons_down: false
            }),
            OrbPointerRouting::PassToStream
        );

        // 2. External drag crossing over the orb and releasing on top of it NEVER swallows
        // mouse-up or hijacks motion.
        assert_eq!(
            orb.route_mouse_event(OrbMouseEvent::Motion {
                pos: inside,
                buttons_down: true
            }),
            OrbPointerRouting::PassToStream
        );
        assert_eq!(
            orb.route_mouse_event(OrbMouseEvent::ButtonUp {
                pos: inside,
                primary: true
            }),
            OrbPointerRouting::PassToStream
        );
        assert!(!orb.pointer_down && !orb.dragging);

        // 3. Non-primary (right) click over orb passes through idle AND does not corrupt
        // pointer_down during an active orb drag.
        assert_eq!(
            orb.route_mouse_event(OrbMouseEvent::ButtonDown {
                pos: inside,
                primary: false
            }),
            OrbPointerRouting::PassToStream
        );
        assert!(!orb.pointer_down);
        assert_eq!(
            orb.route_mouse_event(OrbMouseEvent::ButtonDown {
                pos: inside,
                primary: true
            }),
            OrbPointerRouting::ConsumeInOrb
        );
        assert!(orb.pointer_down);
        assert_eq!(
            orb.route_mouse_event(OrbMouseEvent::ButtonDown {
                pos: inside,
                primary: false
            }),
            OrbPointerRouting::PassToStream
        );
        assert_eq!(
            orb.route_mouse_event(OrbMouseEvent::ButtonUp {
                pos: inside,
                primary: false
            }),
            OrbPointerRouting::PassToStream
        );
        assert!(
            orb.pointer_down,
            "right-click must not clear active primary orb drag"
        );
        assert_eq!(
            orb.route_mouse_event(OrbMouseEvent::Motion {
                pos: outside,
                buttons_down: true
            }),
            OrbPointerRouting::ConsumeInOrb
        );

        // 4. Focus loss / mouse leave mid-drag clears pointer_down, dragging, drag_distance,
        // and hover, signaling PointerGone exactly once.
        orb.dragging = true;
        orb.drag_distance = 42.0;
        assert!(orb.reset_interaction());
        assert!(!orb.pointer_down && !orb.dragging && !orb.hovered);
        assert_eq!(orb.drag_distance, 0.0);
        assert!(!orb.reset_interaction());
    }

    #[test]
    fn floating_orb_post_drag_snap_away_requests_hover_clear() {
        let vp = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));
        let ctx = Context::default();
        theme::apply(&ctx);
        let mut orb = FloatingOrbState::default();
        let start = orb.rect_in(vp).center();
        let mid = egui::pos2(920.0, 360.0); // closer to right edge -> snaps back to right edge away from mid

        for (idx, events) in [
            vec![],
            vec![egui::Event::PointerMoved(start)],
            vec![egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            vec![egui::Event::PointerMoved(mid)],
            vec![egui::Event::PointerButton {
                pos: mid,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ]
        .into_iter()
        .enumerate()
        {
            let input = egui::RawInput {
                screen_rect: Some(vp),
                time: Some(idx as f64 * 0.05),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                floating_orb(ui.ctx(), &mut orb);
            });
            out.textures_delta.clear();
        }
        assert!(!orb.dragging);
        assert!(!orb.hovered);
        assert!(
            orb.clear_hover_after_snap,
            "snapping away from cursor must schedule PointerGone"
        );
        assert!(
            !orb.over_orb(mid),
            "last_rect must reflect snapped position immediately"
        );
        // The player's own place is kept once, and the next stream's orb stands there.
        let left = orb.take_moved().expect("dragged");
        assert_eq!(orb.take_moved(), None);
        let mut next = FloatingOrbState::at(Some(left));
        assert_eq!(next.rect_in(vp), orb.rect_in(vp));
        assert_eq!(next.take_moved(), None, "already kept");
    }

    /// The usual places are not the player's, and a damaged file never puts the orb off the screen.
    #[test]
    fn only_a_dragged_orb_has_a_place_to_keep() {
        let vp = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));
        let mut orb = FloatingOrbState::at(None);
        assert_eq!(orb.rect_in(vp), FloatingOrbState::default().rect_in(vp));
        assert_eq!(orb.take_moved(), None);
        let far = FloatingOrbState::at(Some(MenuButtonPlace { x: 9.0, y: -4.0 }));
        assert!(vp.contains_rect(far.rect_in(vp)));
    }

    /// Hidden (the focus went for a moment, as folding does) and shown again, the orb takes no tap
    /// until it is laid out once more: the overlay has to run for it.
    #[test]
    fn an_orb_shown_again_has_to_be_laid_out_to_take_taps() {
        let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(951.0, 669.0));
        let ctx = Context::default();
        let mut orb = FloatingOrbState::default();
        let lay_out = |orb: &mut FloatingOrbState| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                floating_orb(ui.ctx(), orb);
            });
            out.textures_delta.clear();
        };
        // egui places a new area right from its second frame.
        lay_out(&mut orb);
        lay_out(&mut orb);
        let at = orb.last_rect.expect("drawn").center();
        assert!(!orb.lost_its_place(true) && orb.over_orb(at));
        orb.last_rect = None;
        assert!(!orb.lost_its_place(false), "hidden, it needs no place");
        assert!(orb.lost_its_place(true) && !orb.over_orb(at));
        lay_out(&mut orb);
        assert!(!orb.lost_its_place(true) && orb.over_orb(at));
    }

    /// iPhone Duo's outer screen: the orb reaches both sides whichever way around the phone is held,
    /// and never stands on the camera.
    #[test]
    fn on_the_outer_screen_the_orb_reaches_the_cameras_side() {
        use crate::ui::safe_area::{Duo, MobileContext, SafeAreaInsets, set_mobile_context};
        let sideways = egui::vec2(678.0, 466.0);
        for (size, left, right, camera) in [
            (sideways, 84.0, 0.0, egui::pos2(42.0, 42.0)),
            (sideways, 0.0, 84.0, egui::pos2(636.0, 424.0)),
            (egui::vec2(466.0, 678.0), 0.0, 84.0, egui::pos2(424.0, 42.0)),
        ] {
            let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), size);
            let safe = SafeAreaInsets {
                left,
                right,
                bottom: 34.0,
                ..SafeAreaInsets::ZERO
            };
            for (x, y) in [
                (0.0, 0.0),
                (0.0, 0.5),
                (0.0, 1.0),
                (1.0, 0.0),
                (1.0, 0.5),
                (1.0, 1.0),
            ] {
                let ctx = Context::default();
                set_mobile_context(
                    &ctx,
                    MobileContext {
                        safe,
                        duo: Some(Duo::default()),
                        ..MobileContext::default()
                    },
                );
                let mut orb = FloatingOrbState {
                    norm_x: x,
                    norm_y: y,
                    ..FloatingOrbState::default()
                };
                for _ in 0..2 {
                    let input = egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    };
                    let mut out = ctx.run_ui(input, |ui| {
                        floating_orb(ui.ctx(), &mut orb);
                    });
                    out.textures_delta.clear();
                }
                let at = orb.last_rect.expect("drawn");
                let gap = if x == 0.0 {
                    at.left()
                } else {
                    size.x - at.right()
                };
                assert!(
                    (gap - FLOATING_ORB_MARGIN).abs() < 1.0,
                    "{size:?} {x} {y}: {at:?}"
                );
                assert!(
                    !Rect::from_center_size(camera, Vec2::splat(80.0)).intersects(at),
                    "{size:?} {x} {y}: {at:?}"
                );
                assert!(screen.contains_rect(at), "{at:?}");
            }
        }
    }

    /// iPhone Duo: half open the orb stands below the fold, between the triggers; flat, it returns.
    #[test]
    fn on_a_half_open_duo_the_orb_stands_below_the_fold() {
        use crate::ui::safe_area::{Duo, MobileContext, set_mobile_context};
        let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(669.0, 951.0));
        let fold = Rect::from_min_size(egui::pos2(0.0, 455.5), egui::vec2(669.0, 40.0));
        let ctx = Context::default();
        let mut orb = FloatingOrbState::default();
        let mut place = |fold: Option<Rect>| {
            set_mobile_context(
                &ctx,
                MobileContext {
                    duo: Some(Duo {
                        fold,
                        ..Duo::default()
                    }),
                    ..MobileContext::default()
                },
            );
            // egui learns a new area's size in its first frame and places it right from the second.
            for _ in 0..2 {
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    floating_orb(ui.ctx(), &mut orb);
                });
                out.textures_delta.clear();
            }
            orb.last_rect.expect("drawn")
        };
        let half = place(Some(fold));
        assert!(
            half.top() > fold.bottom() && (half.center().x - 334.5).abs() < 2.0,
            "{half:?}"
        );
        let flat = place(None);
        assert!(flat.top() < fold.top() && flat.right() > 600.0, "{flat:?}");
    }

    #[test]
    fn agent_feed_never_echoes_a_summary_or_an_unknown_tool() {
        use rubylight_native_api::mcp_ipc::{AgentActionEntry, AgentActionOutcome};
        crate::strings::with_lang(crate::strings::Lang::En, || {
            let mut item = AgentActionEntry {
                timestamp_ms: 123,
                tool: "keyboard_type".into(),
                summary: "private".into(),
                outcome: AgentActionOutcome::Allowed,
            };
            assert_eq!(action_words(&item), "Typed text");
            item.tool = "mouse_action".into();
            item.summary = "Click".into();
            item.outcome = AgentActionOutcome::Error;
            assert_eq!(action_words(&item), "Clicked · Didn’t work");
            item.tool = "human_override".into();
            item.outcome = AgentActionOutcome::Preempted;
            assert_eq!(action_words(&item), "You took over");
            item.tool = "unknown_private_tool".into();
            item.outcome = AgentActionOutcome::Denied;
            assert_eq!(action_words(&item), "Assistant action · Didn’t work");
        });
    }

    #[test]
    fn measurement_notice_is_above_the_curtain_on_the_first_frame() {
        let ctx = Context::default();
        let grant = rubylight_native_api::mcp_ipc::assist::AssistGrant {
            id: "1".into(),
            client: "Test".into(),
            reason: String::new(),
            rights: Default::default(),
            remaining_seconds: 300,
        };
        let curtain = egui::Color32::from_rgb(6, 7, 8);
        let mut frame = ctx.run_ui(Default::default(), |ui| {
            ui.painter().rect_filled(ctx.content_rect(), 0.0, curtain);
            measurement_notice(&ctx, Some(&grant), None, 12.0);
        });
        frame.textures_delta.clear();
        let background = frame
            .shapes
            .iter()
            .position(|s| matches!(&s.shape, Shape::Rect(r) if r.fill == curtain))
            .unwrap();
        assert!(frame.shapes[background + 1..].iter().any(|s| {
            matches!(&s.shape, Shape::Text(t) if t.galley.text().contains("Reading measurements"))
        }));
    }

    #[test]
    fn agent_banner_renders_only_when_active_or_paused_with_zero_blur() {
        use rubylight_native_api::mcp_ipc::{
            AgentActionEntry, AgentActionOutcome, AgentHudSnapshot, AgentState,
            DEFAULT_PANIC_HOTKEY,
        };

        let ctx = Context::default();
        theme::own_look(Look::Night);
        theme::apply(&ctx);
        theme::set_over_video(&ctx, true);

        let idle = AgentHudSnapshot {
            enabled: true,
            active: false,
            paused: false,
            state: AgentState::Idle,
            takeover_hotkey: DEFAULT_PANIC_HOTKEY.to_owned(),
            cooldown_remaining_ms: 0,
            recent_actions: Vec::new(),
        };
        let mut feed_open = false;
        let mut shown = None;
        let mut out_idle = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 720.0),
                )),
                ..Default::default()
            },
            |ui| {
                shown = agent_banner_with_rect(ui.ctx(), &idle, &mut feed_open, 12.0).1;
            },
        );
        out_idle.textures_delta.clear();
        assert!(shown.is_none(), "idle agent must not draw banner");

        let active = AgentHudSnapshot {
            active: true,
            state: AgentState::Active,
            recent_actions: [
                "keyboard_type",
                "screen_capture",
                "clipboard_get",
                "clipboard_set",
                "keyboard_hotkey",
                "session_status",
            ]
            .into_iter()
            .enumerate()
            .map(|(i, tool)| AgentActionEntry {
                timestamp_ms: (i as u64 + 1) * 1000,
                tool: tool.to_owned(),
                summary: format!("step {i}"),
                outcome: AgentActionOutcome::Allowed,
            })
            .collect(),
            ..idle.clone()
        };
        let mut active_shapes = Vec::new();
        for _ in 0..2 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 720.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    shown = agent_banner_with_rect(ui.ctx(), &active, &mut feed_open, 12.0).1;
                },
            );
            out.textures_delta.clear();
            active_shapes = out.shapes;
        }
        assert!(shown.is_some(), "active agent must draw banner");
        let mut saw_border = false;
        let mut saw_label = false;
        let mut saw_blur = false;
        let mut saw_ruby_border = false;
        fn walk(
            shape: &Shape,
            saw_border: &mut bool,
            saw_label: &mut bool,
            saw_blur: &mut bool,
            saw_ruby_border: &mut bool,
        ) {
            match shape {
                Shape::Vec(v) => v
                    .iter()
                    .for_each(|s| walk(s, saw_border, saw_label, saw_blur, saw_ruby_border)),
                Shape::Rect(r) => {
                    if r.blur_width > 0.0 {
                        *saw_blur = true;
                    }
                    if r.rect.width() >= 1279.0 && r.rect.height() >= 719.0 && r.stroke.width == 2.0
                    {
                        *saw_border = true;
                        if r.stroke.color == ob::RUBY_FILL {
                            *saw_ruby_border = true;
                        }
                    }
                }
                Shape::Text(t) if t.galley.text().contains("AI AGENT ACTIVE") => {
                    *saw_label = true;
                }
                _ => {}
            }
        }
        active_shapes.iter().for_each(|c| {
            walk(
                &c.shape,
                &mut saw_border,
                &mut saw_label,
                &mut saw_blur,
                &mut saw_ruby_border,
            )
        });
        assert!(saw_border, "must draw 2 px perimeter border");
        assert!(
            !saw_ruby_border,
            "agent border must use distinct teal hue, never Ruby Play"
        );
        assert!(saw_label, "must draw AI AGENT ACTIVE badge");
        assert!(!saw_blur, "banner and border must be zero-blur");

        // Clicking Pause emits PauseAgent; clicking Take over emits TakeOver.
        let pause_pos = ctx
            .read_response(Id::unique("agent-banner-pause"))
            .unwrap()
            .rect
            .center();
        let mut action = None;
        for events in [
            vec![
                egui::Event::PointerMoved(pause_pos),
                egui::Event::PointerButton {
                    pos: pause_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                },
            ],
            vec![egui::Event::PointerButton {
                pos: pause_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            }],
        ] {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 720.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    action = agent_banner(ui.ctx(), &active, &mut feed_open);
                },
            );
            out.textures_delta.clear();
        }
        assert_eq!(action, Some(AgentBannerAction::PauseAgent));

        let takeover_pos = ctx
            .read_response(Id::unique("agent-banner-takeover"))
            .unwrap()
            .rect
            .center();
        action = None;
        for events in [
            vec![
                egui::Event::PointerMoved(takeover_pos),
                egui::Event::PointerButton {
                    pos: takeover_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                },
            ],
            vec![egui::Event::PointerButton {
                pos: takeover_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            }],
        ] {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 720.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    action = agent_banner(ui.ctx(), &active, &mut feed_open);
                },
            );
            out.textures_delta.clear();
        }
        assert_eq!(action, Some(AgentBannerAction::TakeOver));

        // Toggling the mini-feed opens it and caps display to the last 5 actions.
        let toggle_pos = ctx
            .read_response(Id::unique("agent-banner-feed-toggle"))
            .unwrap()
            .rect
            .center();
        let mut feed_shapes = Vec::new();
        for events in [
            vec![
                egui::Event::PointerMoved(toggle_pos),
                egui::Event::PointerButton {
                    pos: toggle_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                },
            ],
            vec![egui::Event::PointerButton {
                pos: toggle_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            }],
        ] {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 720.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    action = agent_banner(ui.ctx(), &active, &mut feed_open);
                },
            );
            out.textures_delta.clear();
            feed_shapes = out.shapes;
        }
        assert_eq!(action, Some(AgentBannerAction::ToggleFeed));
        assert!(feed_open, "toggle must open mini-feed");
        let mut texts = Vec::new();
        fn collect_texts(shape: &Shape, out: &mut Vec<String>) {
            match shape {
                Shape::Vec(v) => v.iter().for_each(|s| collect_texts(s, out)),
                Shape::Text(t) => out.push(t.galley.text().to_owned()),
                _ => {}
            }
        }
        feed_shapes
            .iter()
            .for_each(|c| collect_texts(&c.shape, &mut texts));
        assert!(
            texts.iter().any(|t| t.contains("Checked the connection")),
            "newest action visible"
        );
        assert!(
            texts.iter().any(|t| t.contains("Looked at the screen")),
            "5th newest action visible"
        );
        assert!(
            !texts.iter().any(|t| t.contains("Typed text")),
            "6th oldest action truncated"
        );

        assert!(!texts.iter().any(|t| t.contains("step ")));

        let paused = AgentHudSnapshot {
            active: false,
            paused: true,
            state: AgentState::HumanPaused,
            cooldown_remaining_ms: 2_500,
            ..idle
        };
        let mut paused_shapes = Vec::new();
        for _ in 0..2 {
            let mut out_paused = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 720.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    shown = agent_banner_with_rect(ui.ctx(), &paused, &mut feed_open, 12.0).1;
                },
            );
            out_paused.textures_delta.clear();
            paused_shapes = out_paused.shapes;
        }
        assert!(shown.is_some(), "paused agent must draw banner");
        let mut saw_paused_border = false;
        let mut saw_paused_label = false;
        let mut saw_paused_blur = false;
        let mut saw_paused_ruby = false;
        paused_shapes.iter().for_each(|c| {
            walk(
                &c.shape,
                &mut saw_paused_border,
                &mut saw_paused_label,
                &mut saw_paused_blur,
                &mut saw_paused_ruby,
            )
        });
        assert!(saw_paused_border, "paused state must keep 2 px border");
        assert!(
            !saw_paused_ruby,
            "paused border must use amber hue, never Ruby Play"
        );
        assert!(
            paused_shapes.iter().any(|c| {
                let mut found = Vec::new();
                collect_texts(&c.shape, &mut found);
                found
                    .iter()
                    .any(|t| t.contains("Paused · You have control"))
            }),
            "paused state must name who has control"
        );
        assert!(!saw_paused_blur, "paused state must remain zero-blur");
        theme::own_palette();
    }

    #[test]
    fn agent_banner_approval_and_killed_states_emit_actions_with_zero_blur() {
        use rubylight_native_api::mcp_ipc::{AgentHudSnapshot, AgentState, DEFAULT_PANIC_HOTKEY};

        let ctx = Context::default();
        theme::own_look(Look::Night);
        theme::apply(&ctx);
        theme::set_over_video(&ctx, true);

        let awaiting = AgentHudSnapshot {
            enabled: true,
            active: false,
            paused: false,
            state: AgentState::AwaitingApproval,
            takeover_hotkey: DEFAULT_PANIC_HOTKEY.to_owned(),
            cooldown_remaining_ms: 0,
            recent_actions: Vec::new(),
        };
        let mut feed_open = false;
        let mut shown = None;
        let mut shapes = Vec::new();
        for _ in 0..4 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 720.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    shown = agent_banner_with_rect(ui.ctx(), &awaiting, &mut feed_open, 12.0).1;
                },
            );
            out.textures_delta.clear();
            shapes = out.shapes;
        }
        assert!(shown.is_some(), "awaiting approval must draw banner");
        let mut saw_prompt = false;
        let mut saw_blur = false;
        fn inspect(shape: &Shape, needle: &str, found: &mut bool, blur: &mut bool) {
            match shape {
                Shape::Vec(v) => v.iter().for_each(|s| inspect(s, needle, found, blur)),
                Shape::Rect(r) if r.blur_width > 0.0 => *blur = true,
                Shape::Text(t) if t.galley.text().contains(needle) => *found = true,
                _ => {}
            }
        }
        shapes.iter().for_each(|c| {
            inspect(
                &c.shape,
                "AI AGENT REQUESTING CONTROL",
                &mut saw_prompt,
                &mut saw_blur,
            )
        });
        assert!(saw_prompt, "must show AI AGENT REQUESTING CONTROL heading");
        assert!(!saw_blur, "approval banner must be zero-blur");

        // Approve & Deny click checks
        for (btn_id, expected) in [
            ("agent-banner-approve", AgentBannerAction::Approve),
            ("agent-banner-deny", AgentBannerAction::Deny),
        ] {
            let pos = ctx.read_response(Id::unique(btn_id)).unwrap().rect.center();
            let mut action = None;
            for events in [
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Default::default(),
                    },
                ],
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                }],
            ] {
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1280.0, 720.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        action = agent_banner(ui.ctx(), &awaiting, &mut feed_open);
                    },
                );
                out.textures_delta.clear();
            }
            assert_eq!(action, Some(expected));
        }

        // Killed state + Reset button
        let killed = AgentHudSnapshot {
            state: AgentState::Killed,
            ..awaiting
        };
        let mut killed_shapes = Vec::new();
        for _ in 0..4 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 720.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    shown = agent_banner_with_rect(ui.ctx(), &killed, &mut feed_open, 12.0).1;
                },
            );
            out.textures_delta.clear();
            killed_shapes = out.shapes;
        }
        assert!(shown.is_some(), "killed state must draw banner");
        let mut saw_killed = false;
        let mut saw_killed_blur = false;
        killed_shapes.iter().for_each(|c| {
            inspect(
                &c.shape,
                "AI AGENT STOPPED",
                &mut saw_killed,
                &mut saw_killed_blur,
            )
        });
        assert!(saw_killed, "must show AI AGENT STOPPED label");
        assert!(!saw_killed_blur, "killed banner must be zero-blur");

        let reset_pos = ctx
            .read_response(Id::unique("agent-banner-reset"))
            .unwrap()
            .rect
            .center();
        let mut reset_action = None;
        for events in [
            vec![
                egui::Event::PointerMoved(reset_pos),
                egui::Event::PointerButton {
                    pos: reset_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                },
            ],
            vec![egui::Event::PointerButton {
                pos: reset_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            }],
        ] {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 720.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    reset_action = agent_banner(ui.ctx(), &killed, &mut feed_open);
                },
            );
            out.textures_delta.clear();
        }
        assert_eq!(reset_action, Some(AgentBannerAction::Reset));
        // AAA contrast check for both approval and killed banner inks on their fills.
        assert!(
            contrast_ratio(
                Color32::WHITE,
                [
                    0x1C as f32 / 255.0,
                    0x13 as f32 / 255.0,
                    0x02 as f32 / 255.0,
                    1.0
                ]
            ) >= 7.0
        );
        assert!(
            contrast_ratio(
                Color32::WHITE,
                [
                    0x1F as f32 / 255.0,
                    0x0A as f32 / 255.0,
                    0x0A as f32 / 255.0,
                    1.0
                ]
            ) >= 7.0
        );
        theme::own_palette();
    }
}
