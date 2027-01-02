//! The head of a page: the way back over it, its name, and its actions at the end.

use super::*;

impl Launcher {
    /// What names a page under the bar, None where a stage or the page itself does.
    fn page_name(&mut self, ctx: &egui::Context, view: &View<'_>) -> Option<PageName> {
        let title = self.page_title(ctx, view)?;
        let (count, focused) = match self.screen {
            Screen::AllGames => self.all_games_named(ctx, view),
            Screen::Apps(id) if self.work_host != Some(id) => self.apps_named(view, id),
            // Beside the back link's words the PC would stand there twice.
            Screen::UsbDevices(_) if Form::of(ctx) != Form::Phone => {
                return Some(PageName {
                    title,
                    ..Default::default()
                });
            }
            Screen::Files(id) | Screen::UsbDevices(id) => {
                let pc = view.hosts.get(id).map(|h| h.display_name().to_owned());
                return Some(PageName {
                    over: pc,
                    title,
                    ..Default::default()
                });
            }
            _ => {
                return Some(PageName {
                    title,
                    ..Default::default()
                });
            }
        };
        // The search has its field where the title is, and what it found goes by its number.
        if self.search_in_head() {
            let found = match count {
                1 => tr("1 game").to_owned(),
                _ => trf("{} games", &[&count]),
            };
            return Some(PageName {
                title,
                aside: Some(found),
                ..Default::default()
            });
        }
        let count = (count > 0).then(|| count.to_string());
        if !self.tv {
            return Some(PageName {
                title,
                aside: count,
                ..Default::default()
            });
        }
        // On a TV the cover that has the focus is named here, with what other screens say under it.
        Some(match (focused, count) {
            (Some(cover), Some(count)) => PageName {
                over: Some(format!("{title} {count}")),
                title: cover.name,
                aside: cover.says.map(|words| words.into_owned()),
            },
            (_, count) => PageName {
                over: Some(String::new()),
                title,
                aside: count,
            },
        })
    }

    fn page_title(&self, ctx: &egui::Context, view: &View<'_>) -> Option<String> {
        let pc = |id: u64| view.hosts.get(id).map_or("", |h| h.display_name());
        let said = match self.screen {
            Screen::Home | Screen::Settings | Screen::Game { .. } => return None,
            // The bar marks Help where it has a place for it.
            Screen::Help if !self.has_back(ctx) => return None,
            Screen::Help => tr("Help"),
            Screen::AllGames if self.search_open => tr("Search"),
            // With no PC yet the page is the first run's.
            Screen::Hosts if first_run::first_run_of(view.hosts).is_some() => return None,
            Screen::Hosts => tr("PCs"),
            Screen::AllGames => tr("All games"),
            // Work names its PC itself, with its state.
            Screen::Apps(id) if self.work_host == Some(id) => "",
            Screen::Apps(id) | Screen::HostDetails(id) => pc(id),
            Screen::Files(_) => tr("Files"),
            Screen::UsbDevices(_) => tr("USB devices"),
            Screen::HostSettings(_) | Screen::AppSettings(_) | Screen::ProfileSettings(_) => {
                &self.edit_name
            }
            Screen::Profiles => tr("Profiles"),
            Screen::Controllers => {
                let title = tr("Button remapping");
                let whose = match self.controller_scope {
                    ControllerScope::Main => return Some(title.to_owned()),
                    ControllerScope::Pc(id) => pc(id),
                    ControllerScope::Game(_) => self
                        .editing_app
                        .as_ref()
                        .map_or("", |app| app.name.as_str()),
                };
                return Some(format!("{title}: {whose}"));
            }
            Screen::Shortcuts => tr("Keyboard shortcuts"),
            Screen::StreamHotkeys => tr("Stream hotkeys"),
            Screen::WheelPlaces => tr("Places on the wheel"),
            Screen::ButtonCombos => tr("Button combinations"),
            Screen::About => tr("About"),
            Screen::Plugins => tr(plugins::TITLE),
            Screen::Plugin(_) => "",
            Screen::LatencyBenchmark => tr("Latency benchmark"),
            Screen::SplitScreen => tr("Split screen"),
            Screen::HdrCalibration => tr("HDR display calibration"),
        };
        Some(said.to_owned())
    }

    /// What the way back says to a screen reader: it names a destination it leads to, to tell it from
    /// that destination's own button.
    pub(super) fn back_said(&self) -> &'static str {
        match self.screen {
            Screen::Apps(_) if self.trail.last().is_none_or(|(s, _)| *s == Screen::Hosts) => {
                tr("Back to PCs")
            }
            Screen::Profiles if matches!(self.trail.last(), Some((Screen::Game { .. }, _))) => {
                tr("Back")
            }
            Screen::Profiles
            | Screen::Controllers
            | Screen::Shortcuts
            | Screen::StreamHotkeys
            | Screen::WheelPlaces
            | Screen::ButtonCombos
            | Screen::About
            | Screen::LatencyBenchmark
            | Screen::HdrCalibration => tr("Back to Settings"),
            _ => tr("Back"),
        }
    }

    /// The head of a page: the way back over it, then its name with the page's actions at the end. A phone has
    /// the way back in a row of its own on top, and Search beside it where the page lists games.
    pub(in crate::ui) fn header(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        commands: &mut Vec<Command>,
    ) {
        let ctx = ui.ctx().clone();
        let Some(name) = self.page_name(&ctx, view) else {
            return;
        };
        let form = Form::of(&ctx);
        let (above, below) = form.head_gaps();
        let height = t::SIZE_TOUCH_MIN;
        // Where the window starts on the page, which scrolls.
        let top = ui.cursor().top() - frame::page_top(&ctx);
        // egui adds its own space after the head.
        let own = ui.spacing().item_spacing.y;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if self.way_back(ui, view, top) {
                ui.add_space(height - above);
            } else if form == Form::Phone && self.has_back(&ctx) && safe_area::duo(&ctx).is_none() {
                if self.search_in_head() {
                    // The field takes the rest of that row. The page needs no other name.
                    let row = self.phone_top(ui, top);
                    self.search_input(ui, row.with_min_x(row.left() + BACK_SIZE + GAP));
                    self.tools_below = true;
                    ui.add_space(height + crate::theme::plugin_metrics::gap(space::L) - own);
                    return;
                }
                if matches!(self.screen, Screen::AllGames | Screen::Apps(_)) {
                    self.phone_search(ui, top);
                }
                ui.add_space(height + crate::theme::plugin_metrics::gap(space::L));
            }
            // Work names its PC itself.
            if name.title.is_empty() {
                return;
            }
            let over_h = if name.over.is_some() {
                t::TYPE_CONTROL_LINE
            } else {
                0.0
            };
            let height = height.max(over_h + t::TYPE_LARGE_TITLE_LINE);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.set_min_height(height);
                let gap = if self.header_width > 0.0 {
                    crate::theme::plugin_metrics::gap(space::L)
                } else {
                    0.0
                };
                let room = (ui.available_width() - self.header_width - gap).max(1.0);
                if self.search_in_head() {
                    self.head_field(ui, name, vec2(room, height));
                } else {
                    paint_name(ui, name, vec2(room, height), over_h);
                }
                self.actions(ui, view, commands);
            });
            ui.add_space(below - own);
        });
    }

    /// The search's field where other pages have their name, then how many games it found.
    fn head_field(&mut self, ui: &mut Ui, name: PageName, room: Vec2) {
        const WIDEST: f32 = 480.0;
        let width = room.x.min(WIDEST);
        let found = name.aside.map(|found| {
            let font = regular(text::CONTROL);
            ui.painter()
                .layout_no_wrap(found, font, *ON_SURFACE_VARIANT)
        });
        let found = found.filter(|found| {
            width + crate::theme::plugin_metrics::gap(space::L) + found.size().x <= room.x
        });
        let taken = width
            + found.as_ref().map_or(0.0, |f| {
                crate::theme::plugin_metrics::gap(space::L) + f.size().x
            });
        let (rect, _) = ui.allocate_exact_size(vec2(taken, room.y), Sense::hover());
        let middle = rect.center().y;
        let field = Rect::from_min_size(
            pos2(rect.left(), middle - t::SIZE_TOUCH_MIN / 2.0),
            vec2(width, t::SIZE_TOUCH_MIN),
        );
        self.search_input(ui, field);
        if let Some(found) = found {
            let at = pos2(
                field.right() + crate::theme::plugin_metrics::gap(space::L),
                middle - found.size().y / 2.0,
            );
            ui.painter().galley(at, found, *ON_SURFACE_VARIANT);
        }
    }
}

/// A page's name in a row `room` high, at most as wide as it. A long one ends in an ellipsis before the page's
/// actions, after it has given way in size. `over_h` is the room of the line over it.
fn paint_name(ui: &mut Ui, name: PageName, room: Vec2, over_h: f32) {
    let aside = name.aside.map(|aside| {
        let font = regular(text::LARGE_TITLE);
        ui.painter()
            .layout_no_wrap(aside, font, *ON_SURFACE_VARIANT)
    });
    let aside_w = aside.as_ref().map_or(0.0, |a| {
        crate::theme::plugin_metrics::gap(space::S) + a.size().x
    });
    let title = title_galley(ui, &name.title, (room.x - aside_w).max(1.0));
    let size = vec2(title.size().x + aside_w, room.y);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let heading = ui.interact(rect, Id::unique("page-title"), Sense::hover());
    heading.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Heading, true, title.text()));
    // Under the line over it, if there is one with words.
    let over = name.over.filter(|over| !over.is_empty()).map(|over| {
        let font = regular(text::CONTROL);
        ui.painter().layout_no_wrap(over, font, *ON_SURFACE_VARIANT)
    });
    let middle = rect.center().y + if over.is_some() { over_h / 2.0 } else { 0.0 };
    if let Some(over) = over {
        ui.painter().galley(rect.min, over, *ON_SURFACE_VARIANT);
    }
    let at = pos2(rect.left(), middle - title.size().y / 2.0);
    let end = at.x + title.size().x + crate::theme::plugin_metrics::gap(space::S);
    ui.painter().galley(at, title, *ON_SURFACE);
    if let Some(aside) = aside {
        let at = pos2(end, middle - aside.size().y / 2.0);
        ui.painter().galley(at, aside, *ON_SURFACE_VARIANT);
    }
}

/// What a page's head says.
#[derive(Default)]
struct PageName {
    /// A small line over the title; an empty one keeps its room.
    over: Option<String>,
    title: String,
    /// After the title in quieter ink: how many of what it names there are, or how the named one stands.
    aside: Option<String>,
}

/// A page's title in one line, a little smaller where `room` is short of it.
fn title_galley(ui: &Ui, title: &str, room: f32) -> std::sync::Arc<egui::Galley> {
    let wanted = chrome::measure(ui, title, bold(t::TYPE_LARGE_TITLE_SIZE));
    let size = (t::TYPE_LARGE_TITLE_SIZE * room / wanted.max(1.0))
        .clamp(text::TITLE, t::TYPE_LARGE_TITLE_SIZE);
    let format = egui::TextFormat {
        font_id: bold(size),
        color: *ON_SURFACE,
        extra_letter_spacing: t::TYPE_LARGE_TITLE_TRACK,
        line_height: Some(t::TYPE_LARGE_TITLE_LINE),
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::single_section(title.to_owned(), format);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
    ui.painter().layout_job(job)
}
