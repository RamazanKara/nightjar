//! Routes direct finger contacts ahead of the emulated mouse. Pencil strokes keep their own path.

use super::{Streaming, controls::modifier_bit_for_vk};
use nightjar_policy::shortcut_panel::{Contact, Controller, Edge, Grid, Input, Panel};
use nightjar_policy::touch_modes::{FingerTapAction, TouchMode};
use std::collections::HashSet;

pub struct Shortcuts {
    pub state: Controller,
    /// Painted in logical points. The very same bounds decide which finger owns a key.
    pub grid: Grid,
    sent: HashSet<Input>,
    size: [f32; 2],
    pen_captured: bool,
    active: bool,
}

impl Shortcuts {
    pub(super) fn new(panel: Panel, touch: TouchMode) -> Self {
        Self {
            state: Controller::new(panel, touch),
            grid: Grid::default(),
            sent: HashSet::new(),
            size: [1., 1.],
            pen_captured: false,
            active: false,
        }
    }

    /// Background, loss of focus and stream teardown all disown contacts before
    /// the session drains the final key-up packets. Late touch events are inert.
    pub(super) fn cancel(&mut self) {
        self.state.cancel();
        self.pen_captured = false;
        self.active = false;
        self.grid.refresh(&self.state);
    }

    /// The physical device and the panel can acquire the same key in
    /// either order. Whichever lets go last owes the release.
    pub(super) fn holds_key(&self, code: u16) -> bool {
        self.sent.contains(&Input::Key(code))
    }

    pub(super) fn holds_button(&self, button: u8) -> bool {
        self.sent.contains(&Input::Mouse(button))
    }

    pub(super) fn modifiers(&self) -> u8 {
        self.sent.iter().fold(0, |mask, &input| match input {
            Input::Key(code) => mask | modifier_bit_for_vk(code),
            Input::Mouse(_) => mask,
        })
    }

    pub(super) fn flush(
        &mut self,
        keys: &HashSet<u16>,
        mouse: &HashSet<u8>,
        queue: &mut nightjar_core::input::InputQueue,
    ) {
        let sent = &mut self.sent;
        self.state.engine.flush(|edge| {
            let (input, down) = match edge {
                Edge::Change(input, down) => (input, down),
                Edge::Scroll(n) => return queue.send_scroll(n).is_ok(),
            };
            let physical = match input {
                Input::Key(code) => keys.contains(&code),
                Input::Mouse(button) => mouse.contains(&button),
            };
            if physical {
                if down {
                    sent.insert(input);
                } else {
                    sent.remove(&input);
                }
                return true;
            }
            if !down && !sent.contains(&input) {
                return true;
            }
            let result = match input {
                Input::Key(code) => {
                    let mut mask = keys
                        .iter()
                        .fold(0, |mask, &key| mask | modifier_bit_for_vk(key));
                    for key in sent.iter() {
                        if let Input::Key(key) = *key {
                            mask |= modifier_bit_for_vk(key);
                        }
                    }
                    queue.send_keyboard(0x8000 | code, down, mask | modifier_bit_for_vk(code), 0)
                }
                Input::Mouse(button) => queue.send_mouse_button(button, down),
            };
            if result.is_err() {
                return false;
            }
            if down {
                sent.insert(input);
            } else {
                sent.remove(&input);
            }
            true
        });
    }
}

impl Streaming {
    pub(super) fn reset_shortcuts(&mut self) {
        if let Some(panel) = &mut self.mobile.shortcuts {
            panel.cancel();
            self.needs_redraw = true;
            if panel.state.engine.has_pending() {
                self.session
                    .input(|q| panel.flush(&self.keys_down, &self.mouse_down, q));
            }
        }
    }

    pub(super) fn panel_finger(
        &mut self,
        id: u64,
        phase: Contact,
        pos: [f32; 2],
        size: [f32; 2],
        age_ms: u64,
    ) -> bool {
        let Some(panel) = &mut self.mobile.shortcuts else {
            return false;
        };
        let now = (self.started.elapsed().as_millis() as u64).saturating_sub(age_ms);
        panel.active = true;
        panel.size = size;
        let revision = panel.state.revision;
        let old_mode = panel.state.touch;
        let popup = panel.state.popup;
        if phase == Contact::Down && crate::ios_bridge::pencil_hovering() {
            panel.state.pen(None, now);
        }
        if phase == Contact::Down {
            panel.grid.refresh(&panel.state);
        }
        // Do not queue new button presses for replay after a network cut.
        // Leave the normal touch path alone when this is not a panel contact.
        if self.session.input_contact_lost() {
            return panel.grid.hit(pos) != nightjar_policy::shortcut_panel::Target::Outside
                || panel.state.popup.is_some()
                || panel.state.touch == TouchMode::Off;
        }
        let radius = crate::ios_bridge::finger_radius(id).unwrap_or_default();
        let captured = panel
            .state
            .finger(id, phase, panel.grid.hit(pos), (pos, size), radius, now);
        let reset = old_mode != panel.state.touch || popup != panel.state.popup;
        self.needs_redraw |= revision != panel.state.revision;
        if panel.state.engine.has_pending() {
            self.session
                .input(|q| panel.flush(&self.keys_down, &self.mouse_down, q));
        }
        if reset {
            self.reset_panel_fingers();
        }
        captured || reset
    }

    /// The Pencil can press shortcuts as well as draw. Only a stroke that
    /// starts on the panel belongs to it, even when it later crosses an edge.
    pub(super) fn panel_pen(&mut self, phase: Contact, pos: [f32; 2], size: [f32; 2]) -> bool {
        use nightjar_policy::shortcut_panel::Target;
        const PEN: u64 = u64::MAX - 1;
        let Some(panel) = &mut self.mobile.shortcuts else {
            return false;
        };
        if phase == Contact::Down {
            panel.grid.refresh(&panel.state);
            panel.pen_captured = self.captured
                && self.focused
                && !self.menu_visible
                && panel.state.visible()
                && (panel.grid.hit(pos) != Target::Outside || panel.state.popup.is_some());
        }
        if !panel.pen_captured {
            return false;
        }
        if matches!(phase, Contact::Up | Contact::Cancel) {
            panel.pen_captured = false;
        }
        if phase != Contact::Move {
            self.panel_finger(PEN, phase, pos, size, 0);
        }
        true
    }

    fn reset_panel_fingers(&mut self) {
        let mobile = &mut self.mobile;
        let mut actions = std::mem::take(&mut mobile.touch_actions_scratch);
        actions.clear();
        mobile.touch_sm.reset_contacts(&mut actions);
        let size = (
            self.facts.width.clamp(1, i32::from(i16::MAX)) as i16,
            self.facts.height.clamp(1, i32::from(i16::MAX)) as i16,
        );
        self.session.input(|q| {
            self.touch.release_fingers(q);
            mobile.apply_touch_actions(&actions, size, q);
        });
        actions.clear();
        mobile.touch_actions_scratch = actions;
    }

    pub(super) fn tick_shortcuts(&mut self, now: u64) {
        let allowed = self.captured
            && self.focused
            && !self.menu_visible
            && (self.mobile.shortcuts.is_none() || !self.session.input_contact_lost());
        if !allowed && self.mobile.shortcuts.as_ref().is_some_and(|p| p.active) {
            self.reset_shortcuts();
        }
        let mut reset = false;
        while let Some((squeeze, hover)) = crate::ios_bridge::take_pencil_event() {
            if !allowed && self.mobile.shortcuts.is_some() {
                continue;
            }
            let click = self.mobile.shortcuts.as_mut().is_none_or(|panel| {
                panel.active = true;
                let mode = panel.state.touch;
                let popup = panel.state.popup;
                let click = panel.state.pencil(squeeze, hover, now);
                reset |= mode != panel.state.touch || popup != panel.state.popup;
                self.needs_redraw |= reset;
                click
            });
            if click {
                self.mobile
                    .pending_gestures
                    .push(FingerTapAction::RightClick);
            }
        }
        if let Some(panel) = &mut self.mobile.shortcuts {
            let popup = panel.state.popup;
            let revision = panel.state.revision;
            panel.state.tick(now, panel.size);
            self.needs_redraw |= revision != panel.state.revision;
            reset |= panel.state.popup != popup;
            if panel.state.engine.has_pending() {
                self.session
                    .input(|q| panel.flush(&self.keys_down, &self.mouse_down, q));
            }
        }
        if reset {
            self.reset_panel_fingers();
        }
    }
}
