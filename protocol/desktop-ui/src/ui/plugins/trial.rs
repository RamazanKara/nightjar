//! Preview controls and recovery stay in the original palette and typeface, even over
//! a locally edited file. Back visits the bar before cancelling a TV preview.

use super::*;
use crate::ui::chrome::Place;
use egui::Key;

#[derive(Default)]
pub(super) struct Bar {
    rescue: bool,
    focus: bool,
    on_bar: bool,
    from_page: Option<Id>,
    since: Option<f64>,
    keyboard: bool,
}

/// Pads normally emit a tap. Keep both edges of OK while Settings can be held, even if
/// opening the confirmation has moved focus by the time the button comes up.
pub fn hold_settings_key(ctx: &egui::Context, down: bool) -> bool {
    let key = Id::unique("settings-key-held");
    if down {
        if paint::active().is_none() || !ctx.memory(|m| m.has_focus(Place::Settings.id())) {
            return false;
        }
        ctx.data_mut(|d| d.insert_temp(key, true));
        true
    } else {
        ctx.data_mut(|d| d.remove_temp::<bool>(key)).is_some()
    }
}

impl super::Plugins {
    pub(in crate::ui) fn focused_trial_bar(&self) -> bool {
        self.state.trial.is_some() && self.bar.on_bar
    }
}

impl Launcher {
    pub(in crate::ui) fn activate_place(&mut self, place: Place, response: &Response) -> bool {
        if place != Place::Settings || self.plugins.look.is_none() {
            return response.clicked();
        }
        let ctx = &response.ctx;
        let (now, down, released) =
            ctx.input(|i| (i.time, i.key_down(Key::Enter), i.key_released(Key::Enter)));
        let bar = &mut self.plugins.bar;
        let key = down && response.has_focus();
        // egui retires a potential click on long press. Track the physical
        // button after the first frame, still cancelling when it leaves the tab.
        let pointer = ctx.input(|i| {
            i.pointer.primary_down()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| response.interact_rect.contains(p))
                && (response.is_pointer_button_down_on() || (bar.since.is_some() && !bar.keyboard))
        });
        if (key || pointer) && response.enabled() && !bar.rescue {
            bar.keyboard = key;
            let wait = 1.0 - (now - *bar.since.get_or_insert(now));
            if wait <= 0. {
                bar.rescue = true;
                bar.focus = true;
                bar.keyboard = false;
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(Duration::from_secs_f64(wait));
            }
            return false;
        }
        bar.since = None;
        let tap = std::mem::take(&mut bar.keyboard) && released && response.has_focus();
        !bar.rescue && (response.clicked() || tap)
    }

    pub(in crate::ui) fn trial_active(&self) -> bool {
        self.plugins.state.trial.is_some()
    }

    pub(in crate::ui) fn plugin_modal(&self) -> bool {
        self.plugins.bar.rescue
    }

    pub(in crate::ui) fn plugin_escape(&mut self, ctx: &egui::Context) -> bool {
        if !matches!(self.dialog, Dialog::None) {
            return false;
        }
        let root = self.screen == self.root();
        let bar = &mut self.plugins.bar;
        if bar.rescue {
            *bar = Bar::default();
        } else if root && self.plugins.state.trial.is_some() {
            if self.tv && !bar.on_bar {
                bar.from_page = ctx.memory(|m| m.focused());
                bar.focus = true;
                ctx.request_repaint();
                return true;
            }
            self.plugins.change(Event::Back);
            self.plugins.bar = Bar::default();
        } else {
            return false;
        }
        ctx.request_repaint();
        true
    }

    pub(in crate::ui) fn select_plugin(&mut self, ctx: &egui::Context, event: Event) {
        self.plugins.author = None;
        self.plugins.start.get_or_insert_with(Instant::now);
        self.plugins.bar = Bar {
            focus: matches!(event, Event::Try { .. }),
            ..Default::default()
        };
        let enabled = matches!(event, Event::Use { .. } | Event::Keep);
        self.plugins.change(event);
        if enabled && self.plugins.pending.is_none() && self.plugins.save_error.is_none() {
            self.toast(trf(words::ENABLED, &[&self.plugins.state.saved.name]));
        }
        ctx.request_repaint();
    }

    pub(in crate::ui) fn trial_page_end(&mut self, last: Id) {
        if self.tv && self.trial_active() && !self.plugins.bar.on_bar {
            self.plugins.bar.from_page = Some(last);
            self.plugins.bar.focus = true;
        }
    }

    pub(in crate::ui) fn trial_keys(&mut self, ctx: &egui::Context) {
        if !self.tv
            || !self.trial_active()
            || !matches!(self.dialog, Dialog::None)
            || self.plugin_modal()
        {
            return;
        }
        if self.plugins.bar.on_bar
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowUp))
        {
            ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            if let Some(id) = self.plugins.bar.from_page.take()
                && let Some(row) = ctx.read_response(id)
                && row.enabled()
                && row.sense.is_focusable()
            {
                row.request_focus();
            } else {
                self.refocus();
            }
            ctx.request_repaint();
        }
    }

    pub(in crate::ui) fn plugin_bar(&mut self, ctx: &egui::Context) {
        let rescue = self.plugins.bar.rescue;
        if self.plugins.state.trial.is_none() && self.plugins.reserved {
            frame::trial_room(ctx, 0.);
            self.plugins.reserved = false;
        }
        if (!rescue && self.plugins.state.trial.is_none()) || !matches!(self.dialog, Dialog::None) {
            return;
        }
        let Some(look) = &self.plugins.look else {
            ctx.request_repaint();
            return;
        };
        let name = &look.choice.name;
        let event = paint::original(ctx, || {
            let focus = std::mem::take(&mut self.plugins.bar.focus);
            let mut draw = |ui: &mut Ui| {
                let (event, on_bar) = prompt(ui, name, rescue, focus);
                self.plugins.bar.on_bar = on_bar;
                event
            };
            let width = (ctx.content_rect().width() - 32.).min(if rescue { 440. } else { 560. });
            let panel = Frame::new()
                .fill(*SURFACE)
                .corner_radius(20.)
                .inner_margin(16.)
                .stroke(Stroke::new(1., *OUTLINE_VARIANT));
            if rescue {
                egui::Modal::new(Id::unique("own-look"))
                    .frame(panel)
                    .show(ctx, |ui| {
                        ui.set_width(width - 34.);
                        draw(ui)
                    })
                    .inner
            } else {
                let bottom = if frame::has_bottom_bar(ctx) {
                    frame::foot(ctx) + 12.
                } else {
                    24. + safe_area::safe_area(ctx).bottom
                };
                let shown = egui::Area::new(Id::unique("keep-look"))
                    .order(egui::Order::Foreground)
                    .anchor(Align2::CENTER_BOTTOM, [0., -bottom])
                    .movable(false)
                    .show(ctx, |ui| {
                        panel
                            .show(ui, |ui| {
                                ui.set_width(width - 34.);
                                draw(ui)
                            })
                            .inner
                    });
                self.plugins.reserved = true;
                frame::trial_room(ctx, bottom + shown.response.rect.height() + 12.);
                shown.inner
            }
        });
        if let Some(event) = event {
            if rescue && matches!(event, Event::Back) {
                self.plugins.bar = Bar::default();
                ctx.request_repaint();
            } else {
                self.select_plugin(ctx, event);
            }
        }
    }
}

fn prompt(ui: &mut Ui, name: &str, rescue: bool, focus: bool) -> (Option<Event>, bool) {
    let title = if rescue {
        tr(words::RESET).to_owned()
    } else {
        trf(words::TRIAL, &[&name])
    };
    let text = if rescue {
        trf(
            if STORE_BUILD {
                words::SAVED_LOOKS
            } else {
                words::SAVED
            },
            &[&name],
        )
    } else {
        tr(words::LOOK_AROUND).into()
    };
    let first = tr(if rescue { words::BACK } else { words::KEEP });
    let last = if rescue {
        trf(words::KEEP_NAME, &[&name])
    } else {
        tr(words::BACK).into()
    };
    let width = ui.available_width();
    let confirm = Face::new(None, first, Tone::Primary, Size::CONTROL);
    let cancel = Face::new(None, &last, Tone::Quiet, Size::CONTROL);
    let needed = confirm.width(ui).max(cancel.width(ui)).max(116.);
    let side = !rescue && width >= 220. + 2. * needed + 28.;
    let copy = if side {
        width - 2. * needed - 28.
    } else {
        width
    };
    let start = ui.next_widget_position();
    ui.allocate_ui(vec2(copy, 0.), |ui| {
        ui.set_width(copy);
        ui.label(
            RichText::new(title)
                .font(bold(if rescue { 20. } else { 17. }))
                .color(*ON_SURFACE),
        );
        ui.label(
            RichText::new(text)
                .font(regular(14.))
                .color(*ON_SURFACE_VARIANT),
        );
    });
    let y = if side {
        start.y
    } else {
        ui.next_widget_position().y + 10.
    };
    let stacked = rescue || 2. * needed + 12. > width;
    let w = if side {
        needed
    } else if stacked {
        width
    } else {
        (width - 12.) * 0.5
    };
    let x = if side {
        start.x + width - 2. * w - 12.
    } else {
        start.x
    };
    let a = Rect::from_min_size(pos2(x, y), vec2(w, 48.));
    let b = a.translate(if stacked {
        vec2(0., 60.)
    } else {
        vec2(w + 12., 0.)
    });
    ui.expand_to_include_rect(b);
    let primary = button_in(ui, a, Id::unique("plugin-confirm"), confirm, true);
    let secondary = button_in(ui, b, Id::unique("plugin-cancel"), cancel, true);
    if focus {
        primary.request_focus();
    }
    let event = if focus {
        None
    } else if primary.clicked() {
        Some(if rescue { Event::Own } else { Event::Keep })
    } else if secondary.clicked() {
        Some(Event::Back)
    } else {
        None
    };
    (event, focus || primary.has_focus() || secondary.has_focus())
}
