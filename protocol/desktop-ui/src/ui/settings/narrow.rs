//! Settings where the list of sections has no room beside the rows: the list first, then a page per
//! section with a way back to it. Escape and B go the same way (`escape_search`). An open iPhone Duo and an
//! Apple TV have both beside each other, each with a scroll of its own.

use super::*;

/// The side list of an open iPhone Duo or an Apple TV in a scroll area of its own, `list` from its first row on. It
/// lies on the page, which scrolls beside it, and passes beneath the bar as the page does.
pub(super) fn own_scroll<R>(
    page: &mut Ui,
    screen: Screen,
    list: Rect,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    /// Room at the sides for a focus ring, which the area would cut.
    const RING: f32 = 6.0;
    let window = page.clip_rect();
    // Under a page's own name the list starts below that. Once the name has gone, it runs up to the window's edge.
    let under_bar = list.top() <= window.top() + frame::page_top(page.ctx()) + 0.5;
    let top = if under_bar { window.top() } else { list.top() };
    let area = Rect::from_min_max(
        Pos2::new(list.left() - RING, top),
        Pos2::new(list.right() + RING, window.bottom()),
    );
    // A finger on this half never moves the rows, not even where the list has nothing to scroll.
    // A TV has no finger, and its remote would find this as something to go to.
    if !safe_area::is_tv(page.ctx()) {
        page.interact(area, Id::unique("settings-side-half"), Sense::drag());
    }
    let id = ("settings-side", screen);
    let scrolled = page.scope_builder(UiBuilder::new().max_rect(area), |ui| {
        egui::ScrollArea::vertical()
            .id_salt(id)
            .auto_shrink(false)
            .scroll_source(egui::scroll_area::ScrollSource {
                scroll_bar: false,
                ..Default::default()
            })
            .show(ui, |ui| {
                crate::gui::follow_focus_apart(ui, id, list.top() - top);
                let room = ui.available_rect_before_wrap();
                let inside = Rect::from_min_max(
                    Pos2::new(list.left(), room.top()),
                    Pos2::new(list.right(), room.bottom()),
                );
                ui.scope_builder(UiBuilder::new().max_rect(inside), |ui| {
                    ui.add_space(list.top() - top);
                    let added = add(ui);
                    ui.add_space(
                        crate::theme::plugin_metrics::gap(space::XXL)
                            + safe_area::safe_area(ui.ctx()).bottom,
                    );
                    added
                })
                .inner
            })
    });
    // The page draws the bar's ground only once it has scrolled itself.
    let scrolled = scrolled.inner;
    crate::ui::coast::note(page, &scrolled);
    if scrolled.state.clamped_offset().y > chrome::GROUND_FROM {
        let end = if under_bar {
            window.top() + frame::bar_end(page.ctx())
        } else {
            top
        };
        chrome::lay_ground(page.painter(), area.with_max_y(end));
    }
    scrolled.inner
}

impl Launcher {
    /// The list of sections as a page: its title with who the settings are for, the search and the
    /// sections on one surface. A search or "Customized only" shows its rows here in the list's place. Returns the
    /// entries' ids and whether Profiles was chosen.
    pub(super) fn section_page(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        sections: &[&'static str],
        layered: bool,
        commands: &mut Vec<Command>,
    ) -> (Vec<(&'static str, Id)>, bool) {
        if !layered {
            let screen = self.screen;
            self.page_head(ui, view, tr("Settings"), commands);
            if self.screen != screen {
                return (Vec::new(), false);
            }
        }
        self.settings_search(ui);
        self.customized_switch(ui);
        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
        if self.settings_view.listing() {
            return (Vec::new(), false);
        }
        if layered {
            self.layer_header(ui);
        }
        let first = self.focus_screen && self.restore_key.is_none();
        let before = self.settings_view.section;
        let (entries, profiles) =
            self.section_list(ui, sections, layered, ListPlace::Page, commands);
        if first && let Some((_, id)) = entries.iter().find(|(name, _)| *name == before) {
            self.focus_screen = false;
            ui.memory_mut(|m| m.request_focus(*id));
        }
        ui.add_space(crate::theme::plugin_metrics::gap(space::XL));
        (entries, profiles)
    }

    /// Above a section's page: the way back to the list, and who the settings are for at the end.
    pub(super) fn section_way_back(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        layered: bool,
        commands: &mut Vec<Command>,
    ) {
        // iPhone Duo has the way back under its rail, as every other page there (`rail_back`), and who
        // the settings are for beside the title (`section_title`).
        if safe_area::duo(ui.ctx()).is_some() {
            let back = self.rail_back(ui, Id::unique("back"), tr("Back"));
            self.focus_item(&back, "back", false);
            if back.clicked() {
                self.back_from_section();
            }
            return;
        }
        /// How far the words' button reaches past the page's edge: its icon lines up with the title.
        const REACH: f32 = 14.0;
        let width = ui.available_width();
        let phone = Form::of(ui.ctx()) == Form::Phone;
        let words = if self.settings_view.page_linked {
            self.back_words(view)
        } else if !layered && self.settings_view.return_quick_row.is_some() {
            tr(QUICK_SETTINGS).to_owned()
        } else if layered {
            self.edit_name.clone()
        } else {
            tr("Settings").to_owned()
        };
        let size = Size {
            pad: if phone {
                Size::CONTROL.pad
            } else {
                REACH - 1.0
            },
            ..Size::CONTROL
        };
        let face = if phone {
            Face::new(Some(Icon::Back), "", Tone::Quiet, size)
        } else {
            Face::new(Some(Icon::Back), &words, Tone::Plain, size)
        }
        .said(tr("Back"));
        let (row, _) = ui.allocate_exact_size(vec2(width, size.height), Sense::hover());
        let reach = if phone { 0.0 } else { REACH };
        let back_w = face.width(ui).min(width * 0.5);
        let at = Rect::from_min_size(row.min - vec2(reach, 0.0), vec2(back_w, size.height));
        let back = button_in(ui, at, Id::unique("back"), face, true);
        self.focus_item(&back, "back", false);
        if back.clicked() {
            feedback_hook::report_touch(
                ui.ctx(),
                nightjar_policy::ui_feedback_contract::Event::Back,
            );
            self.back_from_section();
        }
        let room = Rect::from_min_max(
            Pos2::new(
                at.right() + crate::theme::plugin_metrics::gap(space::S),
                row.top(),
            ),
            row.max,
        );
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(room)
                .layout(Layout::right_to_left(Align::Center)),
            |ui| self.scope_control(ui, view, room.width(), commands),
        );
        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
    }

    /// Where a section's Back leads: the list, or the game's page that linked to the section.
    fn back_from_section(&mut self) {
        if self.settings_view.page_linked {
            self.back_pressed = true;
        } else if !self.return_to_quick_settings() {
            self.leave_section();
        }
    }

    /// Whether a section's page stands in place of the list, which is then the page above it.
    pub(in crate::ui) fn section_over_list(&self) -> bool {
        matches!(
            self.screen,
            Screen::Settings
                | Screen::HostSettings(_)
                | Screen::AppSettings(_)
                | Screen::ProfileSettings(_)
        ) && self.settings_view.stacked
            && self.settings_view.page_open
    }

    /// Back to the list, on the entry of the section it leaves.
    pub(super) fn leave_section(&mut self) {
        let view = &mut self.settings_view;
        view.page_open = false;
        view.to_top = true;
        view.scope_open = false;
        view.focus_rows = true;
    }
}
