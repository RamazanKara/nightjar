//! One setting as a row of its group: the name, one muted line and the control. The hint shows while
//! the pointer is over the row or focus is in it; a row of a PC, a game or a profile says where its
//! value comes from. How the words and the control share the row is every row's (`words_and_control`).

use super::*;

/// The saved value is read-only. Only the link and (where present) Reset take focus.
pub(super) fn inactive(
    ui: &mut Ui,
    layer: Id,
    id: &'static str,
    label: &str,
    saved: &str,
    (key, title): (&'static str, &'static str),
    note: Option<&(String, Color32)>,
) -> Response {
    // Keep the link aligned with switches above and below. A wide saved value at the
    // right edge can put the link outside the arrow keys' focus cone.
    let words = |ui: &mut Ui| {
        ui.add_enabled(
            false,
            egui::Label::new(RichText::new(saved).font(semibold(text::BODY))),
        );
    };
    let from_end = ui.layout().prefer_right_to_left();
    if !from_end {
        words(ui);
    }
    let link = button_with(
        ui,
        Some(layer.with(("parent", id))),
        Some(Icon::Right),
        tr(title),
        None,
        Tone::Plain,
        Size::COMPACT,
    );
    ui.ctx().accesskit_node_builder(link.id, |node| {
        if let Some((reason, _)) = note {
            node.set_description(format!("{}: {saved}. {reason}", tr(label)));
        }
    });
    if from_end {
        words(ui);
    }
    if link.clicked() {
        ui.data_mut(|d| d.insert_temp(layer.with("open parent"), key));
    }
    link
}

/// Resolve once after all sections, including links across sections (HDR format → Video).
pub(super) fn parent_jump(ui: &Ui, layer: Id) -> Option<&'static str> {
    let key = ui.data_mut(|d| d.remove_temp::<&'static str>(layer.with("open parent")))?;
    let at = SECTION_KEYS
        .iter()
        .position(|section| section.iter().any(|keys| keys[0] == key))?;
    let pass = ui.ctx().cumulative_pass_nr() + 1;
    ui.data_mut(|d| d.insert_temp(layer.with("focus parent"), (pass, key)));
    Some(SETTINGS_SECTIONS[at])
}

/// The first pass measures the controls, the next can move them below their labels,
/// and the last sees the resulting row heights on a narrow screen.
pub(super) fn parent_pass(ui: &Ui, layer: Id, id: &str) -> Option<u64> {
    let (pass, key) = ui.data(|d| d.get_temp::<(u64, &'static str)>(layer.with("focus parent")))?;
    let age = ui.ctx().cumulative_pass_nr().checked_sub(pass)?;
    (key == id && age < 3).then_some(age)
}

/// How a row in a scoped settings page (PC, game, or profile) relates to the inherited value.
pub(super) enum LayerState {
    /// Inherited from main settings, a PC, or a profile.
    Inherited(String),
    /// Customized in this scope, showing the scope tag and what it would inherit otherwise.
    Customized {
        scope: &'static str,
        otherwise: String,
    },
    /// On the main settings, a profile's value (`profile_values`): where it comes from, and what the
    /// main settings say where the row has one value of its own.
    Profile {
        from: String,
        otherwise: Option<String>,
    },
}

/// Optional contextual visual preview payload for a setting row.
pub(super) struct PreviewSlot {
    pub(super) id: &'static str,
    pub(super) kind: Preview,
    pub(super) picture: Picture,
    pub(super) caption: &'static str,
    pub(super) open: bool,
    pub(super) toggled: bool,
    /// "Show details", once it is drawn.
    pub(super) toggle: Option<Id>,
}

/// What a row says beside its control.
pub(super) struct RowText<'a> {
    pub(super) label: &'a str,
    pub(super) inactive: bool,
    /// Put the explanation inside Show details with its illustration.
    pub(super) guide: bool,
    pub(super) hint: &'a str,
    /// A line that always shows, such as a warning about the value.
    pub(super) note: Option<&'a (String, Color32)>,
    pub(super) state: Option<LayerState>,
    /// Keep the hint to hover and focus on a narrow window too (Essentials).
    pub(super) quiet: bool,
}

/// A row this wide or wider keeps its hint to hover and focus; a narrower one is a touch screen's
/// or a small window's, where nothing hovers.
pub(super) const WIDE_FROM: f32 = 520.0;
/// The least a drop-down takes; it is as wide as its value from there.
const COMBO_MIN: f32 = 96.0;
/// The least a name keeps beside its control before the control goes under it.
const NAME_MIN: f32 = 200.0;

/// Whether a focused widget should reveal a settings row's hint: it must sit in the row's own
/// layer and over the row. A list open on the row keeps its options in a popup layer of their own,
/// so moving through them never unhides the hints of the rows the open list covers (the ring stays
/// on the list; without this check the rows it sits over would light up their hints behind it).
fn focus_in_row(ui: &Ui, row: Rect) -> bool {
    let Some(id) = ui.memory(|m| m.focused()) else {
        return false;
    };
    // read_response processes the click again and can surrender the focus
    // a closing popover just returned to its trigger. Only inspect the bounds.
    ui.ctx().viewport(|v| {
        v.this_pass
            .widgets
            .get(id)
            .or_else(|| v.prev_pass.widgets.get(id))
            .is_some_and(|r| r.layer_id == ui.layer_id() && row.contains(r.rect.center()))
    })
}

/// "Show details" under a row with a picture, and "Hide details" while it is open.
fn preview_toggle(ui: &mut Ui, setting_label: &str, open: bool) -> Response {
    const CHEVRON: f32 = 16.0;
    let text = if open {
        tr("Hide details")
    } else {
        tr("Show details")
    };
    let words =
        ui.painter()
            .layout_no_wrap(text.to_owned(), semibold(text::LABEL), Color32::PLACEHOLDER);
    let size = vec2(words.size().x + space::XS + CHEVRON, 32.0);
    let (rect, hit) = ui.allocate_exact_size(size, Sense::hover());
    // The target reaches into the row's own margin below, and as far to both sides.
    let target = Rect::from_min_max(
        rect.min - vec2(space::S, space::XS),
        rect.max + vec2(space::S, space::M),
    );
    let response = ui
        .interact(target, hit.id.with("details"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let said = format!("{}: {}", tr(setting_label), text);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &said));
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_expanded(open));
    let lit = response.has_focus() || safe_area::shows_hover(ui.ctx(), response.hovered());
    let ink = if lit {
        *ON_SURFACE
    } else {
        *ON_SURFACE_VARIANT
    };
    let y = rect.center().y;
    let at = Pos2::new(rect.left(), y - words.size().y / 2.0);
    let chevron = Rect::from_center_size(
        Pos2::new(rect.right() - CHEVRON / 2.0, y),
        Vec2::splat(CHEVRON),
    );
    ui.painter().galley_with_override_text_color(at, words, ink);
    icons::paint(
        ui.painter(),
        if open { Icon::Up } else { Icon::Down },
        chevron,
        ink,
    );
    focus_ring(
        ui,
        rect.expand2(vec2(space::S, 0.0)),
        &response,
        crate::theme::plugin_metrics::inset_u8(radius::SMALL),
    );
    response
}

/// A row of the settings, with the picture its `card` holds under it while that is open.
/// `reset_w` is the room its Keep or Reset action takes beside the control.
pub(super) fn settings_row(
    ui: &mut Ui,
    text: &RowText<'_>,
    reset_w: f32,
    card: &std::cell::RefCell<Option<PreviewSlot>>,
    control: impl FnOnce(&mut Ui) -> Response,
) -> Response {
    let mut out = None;
    group_row(ui, |ui| {
        ui.spacing_mut().combo_width = COMBO_MIN;
        let label = text.label;
        let scoped = text.state.is_some();
        let wide = ui.available_width() >= WIDE_FROM;
        let open_id = Id::unique(("settings-hint-open", label, scoped));
        let open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
        // A narrow row's hint always shows, as nothing hovers there. A scoped one says where its value
        // comes from instead.
        let shows =
            !text.guide && !text.hint.is_empty() && (open || !(wide || scoped || text.quiet));
        let t = spring::animate(
            ui.ctx(),
            Id::unique(("settings-hint", label, scoped)),
            if shows { 1.0 } else { 0.0 },
            spring::FOCUS,
        )
        .clamp(0.0, 1.0);
        let sharing = Sharing {
            key: Id::unique(("settings-control", label, scoped, text.inactive)),
            words_min: if wide || text.quiet || text.guide {
                name_width(ui, tr(label)).min(NAME_MIN)
            } else {
                NAME_MIN
            },
            list_end: if scoped {
                reset_w + ui.spacing().item_spacing.x
            } else {
                0.0
            },
        };
        let mut hint_below = false;
        let mut state_below = None;
        let words = |ui: &Ui, width: f32| {
            let name = if text.inactive {
                WordLine::new(
                    ui,
                    tr(label),
                    semibold(text::BODY),
                    *ON_SURFACE_VARIANT,
                    width,
                )
            } else {
                WordLine::name(ui, tr(label), width)
            };
            let mut lines = vec![name];
            state_below = None;
            if let Some(state) = &text.state {
                let mut said = state_words(ui, state, width);
                // As the hint below: full-width under a wide control, not a tall narrow column.
                if let (LayerState::Profile { otherwise, .. }, true) = (state, width < NAME_MIN) {
                    said.truncate(1);
                    state_below = Some(profile_words(otherwise.as_deref()));
                }
                lines.extend(said);
            }
            // A note that already says the hint stands for it. Where a wide control leaves less
            // than `NAME_MIN` beside it, put the hint full-width underneath instead of squeezing it
            // into a tall narrow column (which can grow taller than a TV screen and yank the next
            // row behind the top bar when it closes).
            if shows && text.note.is_none_or(|(note, _)| note != tr(text.hint)) {
                if width < NAME_MIN {
                    hint_below = true;
                } else {
                    let hint = WordLine::muted(ui, tr(text.hint), width);
                    lines.push(WordLine {
                        strength: t,
                        ..hint
                    });
                }
            }
            if let Some((note, ink)) = text.note {
                lines.push(WordLine::new(ui, note, regular(text::LABEL), *ink, width));
            }
            lines
        };
        let response = words_and_control(ui, &sharing, words, control);
        if let Some(words) = state_below {
            ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
            ui.label(
                RichText::new(words)
                    .font(regular(text::LABEL))
                    .color(ON_SURFACE_VARIANT),
            );
        }
        if hint_below {
            ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
            ui.label(
                RichText::new(tr(text.hint))
                    .font(regular(text::LABEL))
                    .color(ON_SURFACE_VARIANT.gamma_multiply(t)),
            );
        }
        let margin = vec2(18.0, 10.0);
        let lines = ui.min_rect().expand2(margin);
        let focused = focus_in_row(ui, lines);
        // The page went to the control before the row grew by its hint, which took the control along: now
        // the row stands whole.
        let grew_id = Id::unique(("settings-hint-grew", label, scoped));
        if ui.data_mut(|d| d.remove_temp::<bool>(grew_id)).is_some() && focused {
            crate::gui::scroll_into_view(ui, lines, frame::page_top(ui.ctx()));
        }
        if let Some(slot) = card.borrow_mut().as_mut() {
            details(ui, text, slot);
        }
        // Under a finger a row that grew would take its control along.
        let row = ui.min_rect().expand2(margin);
        let now = focused || (wide && ui.rect_contains_pointer(row));
        if now != open {
            ui.data_mut(|d| {
                d.insert_temp(open_id, now);
                if focused && !shows {
                    d.insert_temp(grew_id, true);
                }
            });
            ui.ctx().request_repaint();
        }
        out = Some(response);
    });
    out.expect("control drawn")
}

/// Where a scoped row's value comes from. A set one names the scope in full ink and, beside it where there
/// is room, what the value would be otherwise.
fn state_words(ui: &Ui, state: &LayerState, width: f32) -> Vec<WordLine> {
    match state {
        LayerState::Inherited(from) => vec![WordLine::muted(ui, from, width)],
        LayerState::Customized { scope, otherwise } => {
            let own = semibold(text::LABEL);
            let mut own = WordLine::new(ui, tr(scope), own, *ON_SURFACE, width);
            let otherwise = WordLine::muted(ui, otherwise, width);
            if own.galley.size().x
                + crate::theme::plugin_metrics::gap(space::S)
                + otherwise.galley.size().x
                <= width
            {
                own.after = Some(otherwise.galley);
                vec![own]
            } else {
                vec![own, otherwise]
            }
        }
        LayerState::Profile { from, otherwise } => {
            let words = profile_words(otherwise.as_deref());
            vec![
                WordLine::new(ui, from, semibold(text::LABEL), *ON_SURFACE, width),
                WordLine::muted(ui, &words, width),
            ]
        }
    }
}

/// What a row whose value a profile holds says under the profile's name.
fn profile_words(otherwise: Option<&str>) -> String {
    let kept = tr("Changes here are saved in the profile.");
    match otherwise {
        Some(otherwise) => format!("{otherwise} \u{b7} {kept}"),
        None => kept.to_owned(),
    }
}

fn details(ui: &mut Ui, text: &RowText<'_>, slot: &mut PreviewSlot) {
    let label = text.label;
    let toggle = preview_toggle(ui, label, slot.open);
    slot.toggle = Some(toggle.id);
    slot.toggled |= toggle.clicked();
    if !slot.open {
        return;
    }
    if text.guide {
        ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
        ui.label(
            RichText::new(tr(text.hint))
                .font(regular(text::LABEL))
                .color(*ON_SURFACE_VARIANT),
        );
        if !slot.picture.tells_the_value() {
            return;
        }
    }
    let legend: Vec<(Mark, &str)> = slot
        .kind
        .legend()
        .iter()
        .map(|(mark, meaning)| (*mark, tr(meaning)))
        .collect();
    ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
    settings_previews::card(
        ui,
        &settings_previews::Card {
            id: Id::unique(("settings-preview", label)),
            title: tr(label),
            caption: slot.caption,
            legend: &legend,
            picture: slot.picture,
        },
    );
    ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `build` for two frames in `ctx` (one to take focus, one to settle) and returns
    /// `focus_in_row(ui, row)` from the second frame.
    fn reveals(ctx: &egui::Context, row: Rect, build: impl Fn(&mut Ui)) -> bool {
        let mut revealed = false;
        for settle in [false, true] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 400.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                build(ui);
                if settle {
                    revealed = focus_in_row(ui, row);
                }
            });
            output.textures_delta.clear();
        }
        revealed
    }

    /// An open list keeps its options in a popup layer, so a focused option sitting over a row
    /// behind it does not reveal that row's hint; a control in the row's own layer still does.
    #[test]
    fn focus_reveals_a_row_only_from_its_own_layer() {
        let row = Rect::from_min_size(Pos2::ZERO, vec2(300.0, 60.0));
        // A focused option in a popup layer (an Area) over the row: the row behind stays hidden.
        let popup = egui::Context::default();
        let over = reveals(&popup, row, |ui| {
            egui::Area::new(egui::Id::unique("list"))
                .fixed_pos(row.center())
                .show(ui.ctx(), |ui| {
                    ui.button("option").request_focus();
                });
        });
        assert!(
            !over,
            "a list's option over the row must not reveal the row's hint behind it"
        );
        // A focused control in the row's own layer, over the row: the row's hint shows.
        let same = egui::Context::default();
        let here = reveals(&same, row, |ui| {
            ui.put(
                Rect::from_center_size(row.center(), vec2(40.0, 20.0)),
                egui::Button::new("here"),
            )
            .request_focus();
        });
        assert!(
            here,
            "a control in the row's own layer must reveal the row's hint"
        );
    }

    /// A wide control on a TV-width row can leave less than `NAME_MIN` beside it. Putting a long
    /// hint underneath at full width keeps the row compact instead of squeezing the hint into a
    /// narrow column taller than the screen.
    #[test]
    fn narrow_words_column_puts_long_hint_full_width_below() {
        let ctx = egui::Context::default();
        let long_hint = "Smooth video holds a short queue so network jitter does not cause hitches, \
            at the cost of a little extra delay. On a variable refresh rate screen the picture waits \
            for the next refresh instead of tearing, and when VRR is off a high refresh rate display \
            or V-Sync keeps frames paced evenly across the screen without uneven cadence jumps.";
        let mut row_height = 0.0_f32;
        let mut control_top_offset = 0.0_f32;
        let mut control_bottom_offset = 0.0_f32;
        for frame in 0..4 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640.0, 600.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    // `group_row` adds 36 px of horizontal margin, leaving ~536 px inside: wide
                    // enough for a 410 px control beside "Frame pacing", yet leaving < NAME_MIN
                    // (~110 px) for the words column so the `hint_below` branch must run.
                    ui.set_max_width(572.0);
                    let card = std::cell::RefCell::new(None);
                    let before = ui.cursor().top();
                    let response = settings_row(
                        ui,
                        &RowText {
                            label: "Frame pacing",
                            hint: long_hint,
                            state: None,
                            note: None,
                            quiet: false,
                            guide: false,
                            inactive: false,
                        },
                        0.0,
                        &card,
                        |ui| {
                            ui.add_sized(
                                vec2(410.0, 36.0),
                                egui::Button::new("Smoothest video (more delay)"),
                            )
                        },
                    );
                    if frame == 0 {
                        response.request_focus();
                    }
                    control_top_offset = response.rect.top() - before;
                    control_bottom_offset = response.rect.bottom() - before;
                    row_height = ui.cursor().top() - before;
                });
            });
            output.textures_delta.clear();
        }
        assert!(
            control_top_offset < 30.0,
            "control must stay side-by-side with the label, got top offset {control_top_offset:.1}"
        );
        assert!(
            row_height > control_bottom_offset + 30.0,
            "hint must render underneath the side-by-side control (row {row_height:.1}, control bottom {control_bottom_offset:.1})"
        );
        assert!(
            row_height < 220.0,
            "hint should wrap full-width below the control instead of a narrow column, got row height {row_height:.1}"
        );
    }
}
