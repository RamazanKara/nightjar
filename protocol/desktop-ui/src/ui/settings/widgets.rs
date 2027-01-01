//! What stands around the settings rows: the search field, the list of sections, a scope's facts and
//! notices, and which row shows with what state (`setting_row`).

use super::*;

/// A list that shows the selected value with the same label as in the menu.
pub(super) fn choice<'a, T: Copy + PartialEq, L: egui::IntoAtoms<'a>>(
    ui: &mut Ui,
    id: &str,
    selected: &mut T,
    options: impl IntoIterator<Item = T>,
    label: impl Fn(T) -> L,
) -> Response {
    choice_with_text(ui, id, label(*selected), selected, options, label).0
}

/// Recommended can show Custom over the saved value. A click on that same value
/// still counts, so it can clear advanced overrides.
pub(super) fn choice_with_text<'a, T: Copy + PartialEq, L: egui::IntoAtoms<'a>>(
    ui: &mut Ui,
    id: &str,
    text: L,
    selected: &mut T,
    options: impl IntoIterator<Item = T>,
    label: impl Fn(T) -> L,
) -> (Response, bool) {
    let mut picked = false;
    let response = Combo::from_id_salt(id)
        .selected_text(text)
        .show_ui(ui, |ui| {
            for each in options {
                picked |= ui.selectable_value(selected, each, label(each)).clicked();
            }
        })
        .response;
    (response, picked)
}

pub(super) fn reset_id(screen: Screen) -> Id {
    Id::unique(("settings-reset", screen))
}

/// Cancel takes the original button's place and focus. Repeating A or Enter cannot clear
/// settings without first moving to the separate confirmation button.
pub(super) fn reset_actions(
    ui: &mut Ui,
    screen: Screen,
    confirm: &mut bool,
    ask: &str,
    apply: &str,
) -> (Response, bool) {
    let pending = *confirm;
    let label = if pending { tr("Cancel") } else { tr(ask) };
    let button = button_with(
        ui,
        Some(reset_id(screen)),
        None,
        label,
        None,
        Tone::Quiet,
        Size {
            height: 48.,
            ..Size::CONTROL
        },
    );
    if button.clicked() {
        *confirm = !pending;
    }
    let applied = pending && primary_button(ui, apply).clicked();
    if applied {
        *confirm = false;
        button.request_focus();
    }
    (button, applied)
}

impl Launcher {
    /// Under the title of a PC's, game's or profile's settings: how many settings are set here, what
    /// that means, and the way to clear them all without leaving the page.
    pub(super) fn layer_header(&mut self, ui: &mut Ui) {
        let clear = if matches!(self.screen, Screen::AppSettings(_)) {
            en("Clear all for this game")
        } else {
            en("Use defaults")
        };
        // The rows set here, and the settings set here that have no row (e.g. from a newer build
        // or the stream menu): Clear all clears those too.
        let screen = self.screen;
        let rows = SECTION_KEYS
            .iter()
            .flat_map(|keys| keys.iter())
            .filter(move |keys| super::rows::page_offers(screen, keys[0]));
        let in_rows = rows
            .clone()
            .filter(|keys| self.edit_overrides.has(keys))
            .count();
        let without_row = self
            .edit_overrides
            .keys()
            .filter(|key| !rows.clone().any(|keys| keys.contains(key)))
            .count();
        let remapped = !matches!(screen, Screen::ProfileSettings(_))
            && crate::controller_layers::remaps(&self.edit_maps);
        let set = in_rows + without_row + usize::from(remapped);
        // A game follows its PC's remaps as it does its settings.
        let pc_remaps = matches!(screen, Screen::AppSettings(_))
            && crate::controller_layers::remaps(&self.inherited_maps);
        let count = match set {
            0 if !pc_remaps
                && self
                    .inherited_from
                    .iter()
                    .all(|(layer, _)| layer.is_empty()) =>
            {
                tr("Using main settings").to_owned()
            }
            0 => tr("Using defaults").to_owned(),
            1 => tr("1 setting is set here.").to_owned(),
            n => trf("{} settings are set here.", &[&n]),
        };
        let hidden = match without_row {
            0 => None,
            1 => Some(tr("1 of them has no row on this page; Clear all clears it too.").to_owned()),
            n => Some(trf(
                "{} of them have no row on this page; Clear all clears them too.",
                &[&n],
            )),
        };
        let confirm = &mut self.settings_view.confirm_reset;
        if set == 0 {
            *confirm = false;
        }
        let mut cleared = false;
        let screen = self.screen;
        let line = |ui: &mut Ui, words: &str| {
            ui.label(
                RichText::new(words)
                    .font(regular(text::LABEL))
                    .color(ON_SURFACE_VARIANT),
            );
        };
        let words = |ui: &mut Ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(
                    RichText::new(&count)
                        .font(semibold(text::BODY))
                        .color(ON_SURFACE),
                );
                line(ui, tr("Settings you leave unchanged use your defaults."));
                if let Some(hidden) = &hidden {
                    line(ui, hidden);
                }
            });
        };
        let width = ui.available_width().min(SETTINGS_W);
        ui.allocate_ui(vec2(width, 0.0), |ui| {
            if set == 0 {
                words(ui);
            } else if width < 560.0 || safe_area::duo_narrow(ui.ctx()) {
                words(ui);
                ui.add_space(crate::theme::plugin_metrics::gap(space::S));
                ui.horizontal_wrapped(|ui| {
                    cleared = reset_actions(ui, screen, confirm, clear, en("Clear all")).1;
                });
            } else {
                ui.horizontal(|ui| {
                    ui.allocate_ui(vec2(width - 300.0, 0.0), words);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        cleared = reset_actions(ui, screen, confirm, clear, en("Clear all")).1;
                    });
                });
            }
        });
        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
        if cleared {
            self.edit_overrides = Overrides::default();
            self.edit_settings = self.inherited_settings.clone();
            if remapped {
                self.edit_maps.clear();
            }
            // The scope has no Clear all button left to take focus.
            self.settings_view.focus_rows = true;
        }
    }

    /// The search field, a filled control. Ctrl+F reaches it.
    pub(super) fn settings_search(&mut self, ui: &mut Ui) {
        const ICON: f32 = 20.0;
        const PAD: f32 = 14.0;
        let keys_named = self.input_source.names_keys();
        let view = &mut self.settings_view;
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(vec2(width, SIDE_ITEM_H), Sense::hover());
        let focused = ui.memory(|m| m.has_focus(search_id()));
        let lit = focused || safe_area::shows_hover(ui.ctx(), ui.rect_contains_pointer(rect));
        let round = crate::theme::plugin_metrics::control_u8(radius::CONTROL);
        let mut shapes = Vec::new();
        glass::control(&mut shapes, ui.ctx(), rect, f32::from(round));
        paint_lift(
            &mut shapes,
            ui.ctx(),
            rect,
            f32::from(round),
            if lit { 1.0 } else { 0.0 },
        );
        let glyph = Rect::from_center_size(
            Pos2::new(rect.left() + PAD + ICON / 2.0, rect.center().y),
            Vec2::splat(ICON),
        );
        shapes.extend(icons::shapes(Icon::Search, glyph, *ON_SURFACE_VARIANT));
        ui.painter().extend(shapes);
        let clear_w = if view.query.is_empty() {
            0.0
        } else {
            CONTROL_HEIGHT
        };
        let field = Rect::from_min_max(
            Pos2::new(glyph.right() + 12.0, rect.top()),
            Pos2::new(rect.right() - 8.0 - clear_w, rect.bottom()),
        );
        // The field keeps 4 pt at each side of its words.
        let hint_font = fitting(
            ui,
            tr("Search settings"),
            egui::TextStyle::Body.resolve(ui.style()),
            field.width() - 9.0,
        );
        let edit = ui
            .scope_builder(
                UiBuilder::new()
                    .max_rect(field)
                    .layout(Layout::left_to_right(Align::Center)),
                |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut view.query)
                            .id(search_id())
                            .frame(Frame::NONE)
                            .font(regular(text::CONTROL))
                            .text_color(*ON_SURFACE)
                            .hint_text(
                                RichText::new(tr("Search settings"))
                                    .font(hint_font)
                                    .color(ON_SURFACE_VARIANT),
                            )
                            .desired_width(field.width())
                            // The words and the hint on the magnifier's line, not at the field's top.
                            .min_size(vec2(field.width(), field.height()))
                            .align(egui::Align2::LEFT_CENTER)
                            .char_limit(60)
                            // Up and Down leave the field, as from any other control.
                            .event_filter(egui::EventFilter {
                                horizontal_arrows: true,
                                ..Default::default()
                            }),
                    )
                },
            )
            .inner;
        name_for_readers(
            ui,
            &edit,
            en("Search settings"),
            en("Finds settings in every section by their name or description."),
        );
        if edit.changed() {
            view.to_top = true;
            view.confirm_reset = false;
        }
        // The shortcut, where the field is empty and waiting, and only where the placeholder ends
        // before it: a long one (French) in a narrow column keeps the field to itself.
        if view.query.is_empty() && !focused && keys_named && safe_area::shows_focus(ui.ctx()) {
            let shortcut = if cfg!(target_os = "macos") {
                "Cmd+F"
            } else {
                tr("Ctrl+F")
            };
            let key = ui.painter().layout_no_wrap(
                shortcut.to_owned(),
                regular(text::CAPTION),
                *ON_SURFACE_VARIANT,
            );
            let at = Pos2::new(
                rect.right() - 14.0 - key.size().x,
                rect.center().y - key.size().y / 2.0,
            );
            let hint = ui
                .painter()
                .layout_no_wrap(
                    tr("Search settings").to_owned(),
                    regular(text::CONTROL),
                    *ON_SURFACE_VARIANT,
                )
                .size()
                .x;
            if at.x > field.left() + hint + 16.0 {
                ui.painter().galley(at, key, *ON_SURFACE_VARIANT);
            }
        }
        if !view.query.is_empty() {
            let spot = Rect::from_min_max(
                Pos2::new(rect.right() - CONTROL_HEIGHT, rect.top()),
                rect.max,
            );
            let clear = ui
                .interact(spot, search_id().with("clear"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            clear.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Clear search"))
            });
            let lit = clear.has_focus() || safe_area::shows_hover(ui.ctx(), clear.hovered());
            icons::paint(
                ui.painter(),
                Icon::Close,
                Rect::from_center_size(spot.center(), Vec2::splat(18.0)),
                if lit {
                    *ON_SURFACE
                } else {
                    *ON_SURFACE_VARIANT
                },
            );
            focus_ring(
                ui,
                spot.shrink(6.0),
                &clear,
                crate::theme::plugin_metrics::inset_u8(radius::SMALL),
            );
            if clear.clicked() {
                view.query.clear();
                view.to_top = true;
                edit.request_focus();
            }
        }
        if edit.has_focus() {
            focus_ring_around(ui, rect, round);
        }
        view.search_focused = edit.has_focus();
    }

    /// "Customized only", under the search field: the rows become the settings changed from their
    /// defaults, from every section. The whole line takes the press, the switch the focus.
    pub(super) fn customized_switch(&mut self, ui: &mut Ui) {
        const PAD: f32 = 14.0;
        let label = en("Customized only");
        let (rect, pressed) =
            ui.allocate_exact_size(vec2(ui.available_width(), SIDE_ITEM_H), Sense::CLICK);
        let size = vec2(design_tokens::SIZE_SWITCH_W, design_tokens::SIZE_SWITCH_H);
        let at = Rect::from_center_size(
            Pos2::new(rect.right() - PAD - size.x / 2.0, rect.center().y),
            size,
        );
        let left = rect.left() + PAD;
        let room = (at.left() - crate::theme::plugin_metrics::gap(space::S) - left).max(1.0);
        let mut job = egui::text::LayoutJob::simple_singleline(
            tr(label).to_owned(),
            fitting(ui, tr(label), semibold(text::CONTROL), room),
            *ON_SURFACE_VARIANT,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        let words = ui.painter().layout_job(job);
        ui.painter().galley(
            Pos2::new(left, rect.center().y - words.size().y / 2.0),
            words,
            *ON_SURFACE_VARIANT,
        );
        let mut on = self.settings_view.customized_only;
        let switch = ui
            .scope_builder(UiBuilder::new().max_rect(at), |ui| toggle(ui, &mut on))
            .inner;
        if pressed
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            on = !on;
        }
        name_for_readers(
            ui,
            &switch,
            label,
            en("Shows every setting you changed, from all sections."),
        );
        self.focus_item(&switch, "customized-only", false);
        if on != self.settings_view.customized_only {
            self.settings_view.set_customized_only(on);
        }
    }

    /// Profiles, then the sections, the current one marked. While searching, or listing the
    /// customized settings, each that found rows says how many, and a click on any ends that; on a PC's, game's or profile's settings
    /// each says how many it sets. Returns each section entry's id, and whether Profiles was chosen.
    pub(super) fn section_list(
        &mut self,
        ui: &mut Ui,
        sections: &[&'static str],
        layered: bool,
        place: ListPlace,
        commands: &mut Vec<Command>,
    ) -> (Vec<(&'static str, Id)>, bool) {
        let listing = self.settings_view.listing();
        let mut entries = Vec::new();
        if place == ListPlace::Side {
            ui.add_space(SIDE_INSET);
            // A TV's focus ring stands further out: closer, the next entry's fill would lie on it.
            ui.spacing_mut().item_spacing.y = if self.apple_tv {
                crate::theme::plugin_metrics::gap(space::M)
            } else {
                crate::theme::plugin_metrics::gap(space::XS)
            };
        }
        // Simple first: the sections most people need, then More settings,
        // which unfolds Profiles and the sections of detail under it.
        let mut profiles = false;
        let profiles_hint = if self.tv {
            en("Manage profiles")
        } else {
            en("Different settings for different networks.")
        };
        let open = layered || self.settings_view.rail_open();
        let mut toggled = false;
        let ordered: Vec<&'static str> = if layered {
            sections.to_vec()
        } else {
            sections
                .iter()
                .copied()
                .filter(|s| !rail_folded(s))
                .chain(sections.iter().copied().filter(|s| rail_folded(s)))
                .collect()
        };
        let mut fold_drawn = layered;
        for name in &ordered {
            if !fold_drawn && rail_folded(name) {
                fold_drawn = true;
                if !listing {
                    let more = rail_fold_item(ui, open, place);
                    self.focus_item(&more, "rail-more", false);
                    toggled = more.clicked();
                }
                if open {
                    let item = section_item(
                        ui,
                        en("Profiles"),
                        false,
                        Badge::None,
                        egui::Role::Link,
                        place,
                    );
                    name_for_readers(ui, &item, en("Profiles"), profiles_hint);
                    self.focus_item(&item, "profiles-link", false);
                    profiles = item.clicked();
                }
            }
            if !open && rail_folded(name) {
                continue;
            }
            let at = section_index(name);
            let badge = if listing {
                Badge::Found(self.settings_view.found[at])
            } else if layered {
                Badge::Set(
                    SECTION_KEYS[at]
                        .iter()
                        .filter(|keys| self.edit_overrides.has(keys))
                        .count(),
                )
            } else {
                Badge::None
            };
            let current =
                place == ListPlace::Side && !listing && self.settings_view.section == *name;
            let role = match place {
                ListPlace::Side => egui::Role::Tab,
                ListPlace::Page => egui::Role::Link,
            };
            let item = section_item(ui, name, current, badge, role, place);
            self.focus_item(&item, &format!("section-{name}"), false);
            entries.push((*name, item.id));
            if item.clicked() {
                self.settings_view.open(name);
                // Its page takes the list's place, so the focus goes to its rows. It does so from an
                // Apple TV's side list too, whose remote has just chosen them.
                if place == ListPlace::Page || self.apple_tv {
                    self.settings_view.focus_rows = true;
                }
                if place == ListPlace::Page {
                    self.settings_view.to_top = true;
                }
            }
        }
        // Nothing folds on an Apple TV (`rail_folded`): Profiles closes the list.
        if !fold_drawn && !listing {
            let item = section_item(
                ui,
                en("Profiles"),
                false,
                Badge::None,
                egui::Role::Link,
                place,
            );
            name_for_readers(ui, &item, en("Profiles"), profiles_hint);
            self.focus_item(&item, "profiles-link", false);
            profiles = item.clicked();
        }
        if toggled {
            self.toggle_more_settings(commands);
        }
        if place == ListPlace::Side {
            ui.add_space(SIDE_INSET);
        }
        (entries, profiles)
    }
}

/// A row as it was drawn, for the tests that try them all.
#[cfg(test)]
#[derive(Clone)]
pub(in crate::ui) struct DrawnRow {
    pub(in crate::ui) id: &'static str,
    pub(in crate::ui) label: String,
    /// It says that it is the profile's.
    pub(in crate::ui) of_profile: bool,
    pub(in crate::ui) control: Id,
}

#[cfg(test)]
impl DrawnRow {
    pub(in crate::ui) fn store() -> Id {
        Id::unique("rows drawn, for tests")
    }
}

/// A setting's row, or None while it is not shown (another section, a closed fold, a setting it
/// depends on, or the search passes it). `keys` empty: an action row (`Rows::action`), with no
/// default and no scope state.
pub(in crate::ui) fn setting_row(
    ui: &mut Ui,
    settings: &mut Settings,
    rows: &mut Rows<'_>,
    keys: &[&'static str],
    label: &str,
    description: &str,
    control: impl FnOnce(&mut Ui, &mut Settings) -> Response,
) -> Option<Response> {
    rows.settle(settings);
    let (action, mut note, room) = (
        rows.action.take(),
        rows.note.take(),
        std::mem::take(&mut rows.room),
    );
    let (reason, held, defer_reset, custom_reset) = (
        rows.row_reason(),
        std::mem::take(&mut rows.held),
        std::mem::take(&mut rows.defer_reset),
        rows.custom_reset.take(),
    );
    let under = rows.under.take();
    let line = std::mem::take(&mut rows.line);
    let id = keys.first().copied().or(action).unwrap_or_default();
    let scope_keys = super::rows::scope_keys(keys);
    let from_profile = rows
        .profile
        .as_ref()
        .is_some_and(|profile| profile.sets(id, scope_keys));
    let parent = reason.as_ref().and_then(|idle| idle.parent);
    let has_reason = reason.is_some();
    let row_id = action.unwrap_or(id);
    let kept_id = egui::Id::unique(("setting row in use", row_id));
    if !rows.accepts(id) {
        let _ = rows.preview.take();
        let _ = rows.preview_override.take();
        rows.preview_matched = false;
        if (has_reason || !super::rows::main_row(id))
            && !rows.elsewhere(id)
            && ui.ctx().data(|d| d.get_temp::<egui::Id>(kept_id)).is_some()
        {
            ui.ctx().data_mut(|d| d.remove::<egui::Id>(kept_id));
        }
        return None;
    }
    // A row that does nothing now still shows while it holds another value than its default, or
    // the PC's, game's or profile's layer sets it, so the value can be seen and set back.
    // Customized rows behind "More … settings" are also surfaced outside the closed fold so
    // non-default settings are never hidden (`nightjar#422`).
    let need_idle = has_reason && !rows.searching();
    let foldable = !super::rows::main_row(id) && !cfg!(target_os = "tvos") && !rows.searching();
    let check_changed = need_idle || foldable || rows.customized_only();
    let changed = check_changed
        && (held
            || custom_reset.is_some_and(|(_, differs)| differs)
            || (custom_reset.is_none()
                && keys.first().is_some_and(|key| {
                    value_text_for(key, settings, &rows.display, rows.style, rows.tv)
                        != value_text_for(key, rows.defaults, &rows.display, rows.style, rows.tv)
                }))
            || rows
                .layer
                .as_ref()
                .is_some_and(|(_, overrides)| !keys.is_empty() && overrides.has(scope_keys))
            // The profile's value is worth seeing where it differs from the one under it.
            || (from_profile && custom_reset.is_none() && {
                let of = [keys, super::profile_values::written_by(id)].concat();
                rows.profile
                    .as_ref()
                    .is_some_and(|p| p.main.keys_digest(&of) != settings.keys_digest(&of))
            }));
    // A row whose own control had focus or was dragged when last drawn stays while that control still
    // has it, so setting it back to its default does not take the row from under the slider or the focus.
    let in_use_id = check_changed
        .then(|| ui.ctx().data(|d| d.get_temp::<egui::Id>(kept_id)))
        .flatten();
    let kept = check_changed
        && !changed
        && in_use_id.is_some_and(|c| {
            ui.ctx().dragged_id() == Some(c) || ui.ctx().memory(|m| m.focused() == Some(c))
        });
    // A PC's, game's or profile's page lists what it sets itself, not what the main settings changed.
    let customized = match &rows.layer {
        // Remaps have their own storage. The row checked the layer being edited.
        Some(_) if id == "controller_buttons" => held,
        Some((_, overrides)) => !keys.is_empty() && overrides.has(scope_keys),
        None => changed,
    };
    if rows.left_out(row_id, customized) {
        let _ = rows.preview.take();
        let _ = rows.preview_override.take();
        if in_use_id.is_some() {
            ui.ctx().data_mut(|d| d.remove::<egui::Id>(kept_id));
        }
        return None;
    }
    let idle = need_idle && !changed && !kept && !rows.customized_only();
    // A link may lead behind a closed fold. Surface just its target, then let the existing
    // focused-row rule keep it there without changing the user's saved folds.
    let landing = if rows.listing() {
        None
    } else {
        row::parent_pass(ui, rows.layer_id, id)
    };
    let pinned = foldable && (changed || kept || landing.is_some());
    let shows = rows.shows(ui, id, label, description, idle, pinned);
    // Contextual preview: stays tucked away behind "Show details" until the user opens it,
    // changes this setting, or searches for words inside its diagram legend.
    let preview = rows.preview.take();
    let preview_override = rows.preview_override.take();
    let preview_matched = std::mem::take(&mut rows.preview_matched);
    let also = rows.also.take();
    if !shows {
        if in_use_id.is_some() {
            ui.ctx().data_mut(|d| d.remove::<egui::Id>(kept_id));
        }
        return None;
    }
    rows.of_profile = from_profile;
    let guide = id == "simple_smoothness" && preview.is_some();
    let was_preview_open =
        preview.is_some() && (rows.open_previews.contains(&id) || preview_matched);
    let card = std::cell::RefCell::new(None::<PreviewSlot>);
    let mut auto_open_preview = false;
    let build_card = |s: &Settings, opened_now: bool| {
        if let Some(kind) = preview {
            let (picture, caption) = if opened_now {
                // Re-read from updated settings so the preview matches the choice made this frame.
                (kind.picture(s), kind.caption(s))
            } else if let Some(over) = preview_override {
                over
            } else {
                (kind.picture(s), kind.caption(s))
            };
            if !guide && !picture.tells_the_value() {
                return;
            }
            *card.borrow_mut() = Some(PreviewSlot {
                id,
                kind,
                picture,
                caption,
                open: was_preview_open || opened_now,
                toggled: false,
                toggle: None,
            });
        }
    };
    if let Some(idle) = reason {
        if let Some((text, _)) = &mut note {
            if parent.is_some() {
                *text = format!("{} · {text}", idle.reason);
            }
        } else {
            note = Some((idle.reason, *ON_SURFACE_VARIANT));
        }
    }
    if let Some(also) = also.filter(|_| note.is_none()) {
        note = Some((trf("Also: {}", &[&also]), *ON_SURFACE_VARIANT));
    }
    let first = keys.first().copied();
    let second = first.is_some_and(|k| rows.reset_drawn.contains(&k));
    if let Some(k) = first {
        rows.reset_drawn.push(k);
    }
    let note = note.as_ref();
    let opacity = ui.opacity();
    ui.multiply_opacity(super::rows::arrival(ui.ctx(), rows.page(), id));
    let action_width = |text: &str, size: Size| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), semibold(size.font), *ON_SURFACE)
            .size()
            .x
            + 2.0 * size.pad
    };
    // Do not run a blocked editor, even inside a disabled Ui. Sliders can clamp while
    // drawing and action editors can open another page. The parent link takes their focus.
    let control = |ui: &mut Ui, settings: &mut Settings| {
        if let Some(parent) = parent {
            let saved = value_text_for(id, settings, &rows.display, rows.style, rows.tv);
            row::inactive(ui, rows.layer_id, id, label, &saved, parent, note)
        } else {
            control(ui, settings)
        }
    };
    let row_text = |state, quiet| row::RowText {
        label,
        hint: description,
        guide,
        note,
        state,
        quiet,
        inactive: parent.is_some(),
    };
    let essentials = rows.essentials();
    // A profile's value on the main settings is changed and set back as on the profile's own page.
    let profile_row = first.is_some_and(|_| from_profile && custom_reset.is_none() && !defer_reset);
    let from = rows
        .profile
        .as_ref()
        .filter(|_| from_profile)
        .map(|profile| profile.from.clone());
    let own_name = from.clone().unwrap_or_else(|| tr(rows.own).to_owned());
    let profile_state = |otherwise| {
        let from = from.clone()?;
        Some(LayerState::Profile { from, otherwise })
    };
    let layer = match (rows.layer.as_mut(), rows.profile.as_mut()) {
        (Some((inherited, overrides)), _) => Some((*inherited, &mut **overrides)),
        (None, Some(profile)) if profile_row => Some((&profile.main, &mut profile.own)),
        _ => None,
    };
    let response = match (layer, first) {
        (Some((inherited, overrides)), Some(key)) => {
            let own = overrides.has(scope_keys);
            // A PC without display arrangements offers the virtual switch alone. Keeping that
            // switch should save exactly what choosing the visible option would have saved.
            let display_choice = (key == "host_display"
                && !rows.display_modes
                && inherited.host_display != HostDisplay::HostDefault)
                .then(|| Settings {
                    host_display: HostDisplay::HostDefault,
                    ..inherited.clone()
                });
            let choice = display_choice.as_ref().unwrap_or(inherited);
            let inherited_val = value_text_for(key, choice, &rows.display, rows.style, rows.tv);
            let source = rows
                .sources
                .iter()
                .find(|(layer, _)| layer.has(scope_keys))
                .map_or(tr("From main settings"), |(_, from)| from.as_str());
            let otherwise = trf("Otherwise {}", &[&inherited_val]);
            let state = if let Some(state) = profile_state(Some(otherwise.clone())) {
                state
            } else if own {
                LayerState::Customized {
                    scope: rows.own,
                    otherwise,
                }
            } else {
                LayerState::Inherited(source.to_owned())
            };
            let size = Size {
                height: 48.0,
                pad: 6.0,
                font: text::CAPTION,
            };
            // Both actions occupy one target. Keeping a choice doesn't move its Reset or the
            // value beside it, and custom inputs for the same keys need no second action.
            let show_action = !second && (own || parent.is_none());
            let width = if !show_action {
                0.0
            } else {
                action_width(tr("Keep this value"), size).max(action_width(tr("Use default"), size))
            };
            settings_row(
                ui,
                &row_text(Some(state), false),
                width + room,
                &card,
                |ui| {
                    // Direct editing captures the changed keys for this scope without requiring a
                    // separate checkbox step; Reset restores the inherited value in one click.
                    let chose = chosen(ui);
                    let before = chose.then(|| settings.keys_digest(keys));
                    let preview_before = (preview.is_some() && chose).then(|| settings.digest());
                    let value = control(ui, settings);
                    name_for_readers(ui, &value, label, description);
                    ui.ctx().accesskit_node_builder(value.id, |node| {
                        let context = if own { own_name.as_str() } else { source };
                        let hint = node.description().unwrap_or(tr(description));
                        node.set_description(format!("{context}. {hint}"));
                    });
                    // A shortcut layout returns from Files on a later frame without a pointer event.
                    let changed = before.is_some_and(|b| settings.keys_digest(keys) != b)
                        || (id == "shortcut_panel" && value.changed());
                    if changed {
                        overrides.capture(settings, picked_keys(scope_keys, settings));
                    }
                    let preview_changed = preview_before.is_some_and(|b| settings.digest() != b)
                        || (preview.is_some() && value.changed());
                    if preview_changed {
                        auto_open_preview = true;
                    }
                    if show_action {
                        let action = if own {
                            tr("Use default")
                        } else {
                            tr("Keep this value")
                        };
                        let button = button_at_least(
                            ui,
                            Some(rows.layer_id.with(key)),
                            None,
                            action,
                            None,
                            Tone::Plain,
                            size,
                            width,
                        );
                        rows.actions.push((button.id, value.id));
                        let name = if own {
                            trf("Reset {} to its default, {}", &[&tr(label), &inherited_val])
                        } else {
                            format!("{action}, {}, {inherited_val}, {own_name}", tr(label))
                        };
                        ui.ctx().accesskit_node_builder(button.id, |node| {
                            node.set_label(name.as_str());
                            node.set_description(if own { source } else { tr(description) });
                        });
                        let tooltip = if own {
                            format!("{source} · {inherited_val}")
                        } else {
                            name
                        };
                        let button = button.on_hover_text(tooltip);
                        if button.clicked() {
                            if parent.is_some() && button.has_focus() {
                                value.request_focus();
                            }
                            if own {
                                overrides.clear(scope_keys);
                                *settings = overrides.apply(inherited);
                            } else if !changed {
                                // Keep the stored choice (including Auto/Native), not a widget's
                                // clamped display value or the resolution it happens to imply.
                                overrides.capture(choice, picked_keys(scope_keys, choice));
                                if display_choice.is_some() {
                                    *settings = overrides.apply(inherited);
                                }
                            }
                        }
                    }
                    build_card(settings, preview_changed);
                    value
                },
            )
        }
        (None, Some(_)) if essentials && custom_reset.is_none() && !defer_reset => {
            let text = row_text(profile_state(None), true);
            settings_row(ui, &text, room, &card, |ui| {
                let value = control(ui, settings);
                name_for_readers(ui, &value, label, description);
                value
            })
        }
        (None, Some(key)) => {
            let reset_w = action_width(
                tr("Reset"),
                Size {
                    pad: 12.0,
                    ..Size::CONTROL
                },
            );
            let (default, differs) = match custom_reset {
                Some((default, differs)) => (tr(default).to_owned(), differs),
                None => {
                    let default =
                        value_text_for(key, rows.defaults, &rows.display, rows.style, rows.tv);
                    let differs = !second
                        && value_text_for(key, settings, &rows.display, rows.style, rows.tv)
                            != default;
                    (default, differs)
                }
            };
            let mut reset = false;
            let otherwise = under
                .as_ref()
                .map(|main| trf("Otherwise {}", &[&main.value]));
            let differs = differs || under.as_ref().is_some_and(|main| main.release);
            let (default, tip) = match (under, &otherwise) {
                (Some(main), Some(otherwise)) => (main.value, otherwise.clone()),
                _ => (default.clone(), trf("Default: {}", &[&default])),
            };
            let response = settings_row(
                ui,
                &row_text(profile_state(otherwise), false),
                reset_w + room,
                &card,
                |ui| {
                    let preview_before =
                        (preview.is_some() && chosen(ui)).then(|| settings.digest());
                    let value = control(ui, settings);
                    name_for_readers(ui, &value, label, description);
                    let preview_changed = preview_before.is_some_and(|b| settings.digest() != b)
                        || (preview.is_some() && value.changed());
                    if preview_changed {
                        auto_open_preview = true;
                    }
                    build_card(settings, preview_changed);
                    if differs {
                        let button = text_button(ui, "Reset").on_hover_text(tip);
                        rows.actions.push((button.id, value.id));
                        let name = trf("Reset {} to its default, {}", &[&tr(label), &default]);
                        ui.ctx()
                            .accesskit_node_builder(button.id, |node| node.set_label(name));
                        reset = button.clicked();
                        // This Reset disappears at the default. Keep the keyboard on its row.
                        if reset && button.has_focus() {
                            value.request_focus();
                        }
                    }
                    value
                },
            );
            if reset {
                if defer_reset {
                    rows.reset_clicked = true;
                } else {
                    let mut defaults = Overrides::default();
                    defaults.capture(rows.defaults, keys);
                    *settings = defaults.apply(settings);
                }
            }
            response
        }
        _ => settings_row(
            ui,
            &row_text(profile_state(None), false),
            room,
            &card,
            |ui| {
                let value = control(ui, settings);
                name_for_readers(ui, &value, label, description);
                build_card(settings, false);
                value
            },
        ),
    };
    ui.set_opacity(opacity);
    if auto_open_preview {
        rows.reveal_preview(id);
    }
    let slot = card.into_inner();
    let details = slot.as_ref().and_then(|slot| slot.toggle);
    if let Some(slot) = slot.filter(|slot| slot.toggled) {
        if let Some(pos) = rows
            .open_previews
            .iter()
            .position(|&open_id| open_id == slot.id)
        {
            rows.open_previews.remove(pos);
        } else {
            rows.open_previews.push(slot.id);
        }
    }
    if rows.focus_first || landing == Some(0) {
        rows.focus_first = false;
        response.request_focus();
    }
    #[cfg(test)]
    ui.ctx().data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<DrawnRow>>(DrawnRow::store())
            .push(DrawnRow {
                id,
                label: label.to_owned(),
                of_profile: from_profile,
                control: response.id,
            })
    });
    let line = line.filter(|_| parent.is_none());
    let upright = line.and_then(|line| line.upright(ui));
    rows.walk(
        ui,
        super::rows::RowSpot {
            control: response.id,
            rect: response.rect,
            ends: upright.unwrap_or([response.id; 2]),
            details,
            line: line.is_some(),
            link: parent.is_some(),
        },
    );
    // Follow the moving parent without taking focus back from the next D-pad press.
    if landing.is_some() && response.has_focus() {
        crate::gui::scroll_into_view(ui, response.rect, frame::page_top(ui.ctx()));
    }
    if check_changed {
        // The control that has the focus or the drag, if it is this row's: a slider's rail or its number
        // field, which have ids of their own. A finger that scrolls the page drags the page, which
        // lies under every row, is no control and takes no focus.
        let ctx = ui.ctx().clone();
        let in_use = [ctx.memory(|m| m.focused()), ctx.dragged_id()]
            .into_iter()
            .flatten()
            .find(|held| {
                ctx.read_response(*held)
                    .is_some_and(|r| r.sense.is_focusable() && response.rect.intersects(r.rect))
            });
        ctx.data_mut(|d| match in_use {
            Some(held) => {
                d.insert_temp(kept_id, held);
            }
            None => {
                d.remove::<egui::Id>(kept_id);
            }
        });
    }
    Some(response)
}

/// Whether this frame's input could have chosen a value: a click, a drag, a key, typing or a
/// screen reader's action. A range row clamping a value it was handed as it is drawn chooses nothing.
pub(super) fn chosen(ui: &Ui) -> bool {
    ui.input(|i| {
        i.pointer.any_released()
            || i.pointer.any_down()
            || i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key { pressed: true, .. }
                        | egui::Event::Text(_)
                        | egui::Event::AccessKitActionRequest(_)
                )
            })
    })
}

/// Where the list of sections stands.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ListPlace {
    /// Beside the rows, the open section marked.
    Side,
    /// A page of its own on a narrow window, each entry leading to its section's.
    Page,
}

/// What a section's entry says on its right.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Badge {
    None,
    /// Rows the search or "Customized only" found in it.
    Found(usize),
    /// Rows a PC, game or profile sets in it.
    Set(usize),
}

/// A section's mark in the list beside the rows, the same glyph as Android's (`SettingsRail.iconOf`).
pub(super) fn section_icon(name: &str) -> Icon {
    match name {
        n if n == en("Profiles") => Icon::Folder,
        QUICK_SETTINGS => Icon::Bolt,
        n if n == en("Video") => Icon::Video,
        n if n == en("Display & image") => Icon::Monitor,
        n if n == en("Controller") => Icon::Controller,
        n if n == en("Mouse & keyboard") => Icon::Keyboard,
        n if n == en("Audio") => Icon::Speaker,
        n if n == en("Streaming") => Icon::Network,
        n if n == en("App") => Icon::App,
        n if n == en("Expert") => Icon::Sliders,
        _ => Icon::Terminal,
    }
}

/// What a badge adds to a section's name for a screen reader.
fn badge_said(words: &str, badge: Badge) -> String {
    match badge {
        Badge::Found(n) => trf("{}, {} found", &[&words, &n]),
        Badge::Set(n) if n > 0 => trf("{}, {} set here", &[&words, &n]),
        Badge::None | Badge::Set(_) => words.to_owned(),
    }
}

/// The number a badge shows, if it has one to show.
fn badge_count(badge: Badge) -> Option<usize> {
    match badge {
        Badge::Found(n) | Badge::Set(n) if n > 0 => Some(n),
        _ => None,
    }
}

/// A line of the list of sections: an icon, a name and a count at its end. Beside the rows the current one
/// stands on the neutral selected fill; on a page of their own they share one surface and point onwards.
#[allow(clippy::too_many_arguments)]
fn list_item(
    ui: &mut Ui,
    icon: Icon,
    words: &str,
    current: bool,
    ink: Color32,
    count: Option<usize>,
    place: ListPlace,
    leads_on: bool,
) -> Response {
    const ICON: f32 = 20.0;
    const GAP: f32 = 12.0;
    const ONWARDS: f32 = 18.0;
    let page = place == ListPlace::Page;
    let pad = if page { 18.0 } else { 14.0 };
    let rect = if page {
        surface_row(ui, design_tokens::SIZE_ROW_HEIGHT, pad + ICON + GAP)
    } else {
        let width = ui.max_rect().width() - 2.0 * SIDE_INSET;
        let (_, slot) = ui.allocate_space(vec2(ui.available_width(), SIDE_ITEM_H));
        Rect::from_min_size(
            Pos2::new(ui.max_rect().left() + SIDE_INSET, slot.top()),
            vec2(width, SIDE_ITEM_H),
        )
    };
    let response = ui
        .interact(rect, ui.next_auto_id(), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    ui.skip_ahead_auto_ids(1);
    let ctx = ui.ctx();
    let feel = glass::feel(ctx, &response, 1.0, 1.0);
    let lit = current || feel.hovered || feel.focused;
    let ink = if lit || page { *ON_SURFACE } else { ink };
    let r = f32::from(crate::theme::plugin_metrics::control_u8(radius::CONTROL));
    let mut shapes = Vec::new();
    if current {
        Tone::Selected.paint(&mut shapes, ctx, rect, r);
    } else {
        let lit = if page { rect.shrink(4.0) } else { rect };
        paint_lift(&mut shapes, ctx, lit, r, feel.lift);
    }
    let y = rect.center().y;
    let glyph = Rect::from_min_size(
        Pos2::new(rect.left() + pad, y - ICON / 2.0),
        Vec2::splat(ICON),
    );
    shapes.extend(icons::shapes(icon, glyph, ink));
    let mut right = rect.right() - pad;
    if page && leads_on {
        let at = Rect::from_min_size(
            Pos2::new(right - ONWARDS, y - ONWARDS / 2.0),
            Vec2::splat(ONWARDS),
        );
        shapes.extend(icons::shapes(Icon::Right, at, *ON_SURFACE_VARIANT));
        right = at.left() - GAP;
    }
    if let Some(count) = count {
        let count = ui.painter().layout_no_wrap(
            count.to_string(),
            regular(text::LABEL),
            *ON_SURFACE_VARIANT,
        );
        right -= count.size().x;
        let at = Pos2::new(right, y - count.size().y / 2.0);
        shapes.push(egui::Shape::galley(at, count, *ON_SURFACE_VARIANT));
        right -= GAP;
    }
    let left = glyph.right() + GAP;
    let font = if current && high_contrast() {
        bold(text::CONTROL)
    } else {
        semibold(if page { text::BODY } else { text::CONTROL })
    };
    let room = (right - left).max(1.0);
    let font = fitting(ui, words, font, room);
    let mut job = egui::text::LayoutJob::simple_singleline(words.to_owned(), font, ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
    let name = ui.painter().layout_job(job);
    let at = Pos2::new(left, y - name.size().y / 2.0);
    shapes.push(egui::Shape::galley(at, name, ink));
    ui.painter().extend(shapes);
    let ring = if page { rect.shrink(4.0) } else { rect };
    if page {
        focused_surface_row(ui, &response);
    }
    focus_ring(
        ui,
        ring,
        &response,
        crate::theme::plugin_metrics::control_u8(radius::CONTROL),
    );
    response
}

/// An entry in the list beside the rows (a section, or Profiles). `role` is what a screen reader calls it.
/// While searching or listing the customized settings, one without a row steps back.
pub(super) fn section_item(
    ui: &mut Ui,
    name: &str,
    current: bool,
    badge: Badge,
    role: egui::Role,
    place: ListPlace,
) -> Response {
    let words = tr(name);
    let ink = match badge {
        Badge::Found(0) => *OUTLINE,
        Badge::Found(_) => *ON_SURFACE,
        Badge::None | Badge::Set(_) => *ON_SURFACE_VARIANT,
    };
    let count = badge_count(badge);
    let response = list_item(
        ui,
        section_icon(name),
        words,
        current,
        ink,
        count,
        place,
        true,
    );
    let said = badge_said(words, badge);
    response.widget_info(|| egui::WidgetInfo::selected(role, true, current, &said));
    response
}

/// "More settings" in the list beside the rows: an entry without a page, with a chevron where a
/// section has its icon, down to unfold Profiles and the sections of detail and up to fold them.
pub(super) fn rail_fold_item(ui: &mut Ui, open: bool, place: ListPlace) -> Response {
    let words = tr("More settings");
    let icon = if open { Icon::Up } else { Icon::Down };
    let response = list_item(
        ui,
        icon,
        words,
        false,
        *ON_SURFACE_VARIANT,
        None,
        place,
        false,
    );
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, open, words));
    response
}

/// A fact above the rows on a surface of its own: words on the left, the button that deals with it
/// on the right, or under them where there is no room.
pub(super) fn banner(
    ui: &mut Ui,
    words: impl FnOnce(&mut Ui),
    action: impl FnOnce(&mut Ui) -> Response,
) -> Response {
    let mut out = None;
    group_row(ui, |ui| {
        if ui.available_width() < 520.0 || safe_area::duo_narrow(ui.ctx()) {
            ui.vertical(|ui| {
                words(ui);
                ui.add_space(crate::theme::plugin_metrics::gap(space::S));
                out = Some(action(ui));
            });
            return;
        }
        // The words take the action's middle. A column starts at its top, so how far down
        // comes from their height, known from the last pass.
        let memory = ui.next_auto_id().with("banner-words");
        let tall = ui.ctx().data(|d| d.get_temp::<f32>(memory)).unwrap_or(0.0);
        let size = vec2(ui.available_width(), CONTROL_HEIGHT);
        ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - 240.0).max(200.0));
                ui.add_space(((CONTROL_HEIGHT - tall) / 2.0).max(0.0));
                let height = ui.vertical(words).response.rect.height();
                if (height - tall).abs() > 0.5 {
                    ui.ctx().data_mut(|d| d.insert_temp(memory, height));
                    ui.ctx().request_repaint();
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                out = Some(action(ui))
            });
        });
    });
    flush_group_run(ui.ctx());
    ui.add_space(crate::theme::plugin_metrics::gap(space::L));
    out.expect("action drawn")
}

/// A notice above the main settings' rows, with the button that deals with it.
pub(super) fn notice(ui: &mut Ui, text: &str, button: &'static str) -> Response {
    banner(
        ui,
        |ui| {
            ui.label(
                RichText::new(text)
                    .font(regular(text::LABEL))
                    .color(ON_SURFACE),
            );
        },
        |ui| quiet_button(ui, button),
    )
}
