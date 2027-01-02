//! Routes direct finger contacts ahead of the emulated mouse. Pencil strokes keep their own path.

use super::{Streaming, controls::modifier_bit_for_vk};
use nightjar_policy::shortcut_panel::{Contact, Controller, Edge, Grid, Input, Panel};
use nightjar_policy::touch_modes::TouchMode;
use sdl3_sys::everything::*;
use std::collections::HashSet;

#[derive(Clone, Copy)]
pub(super) struct DeferredFinger {
    pub(super) event: SDL_Event,
    pub(super) now_ms: u64,
    pub(super) goes_out: bool,
}

pub(super) enum FingerOutcome {
    Consumed {
        reset: bool,
        flush: Vec<DeferredFinger>,
    },
    Hold,
    Pass {
        flush: Vec<DeferredFinger>,
    },
}

pub struct Shortcuts {
    pub state: Controller,
    /// Painted in logical points. The very same bounds decide which finger owns a key.
    pub grid: Grid,
    sent: HashSet<Input>,
    size: [f32; 2],
    pen_captured: bool,
    pen_fingers: HashSet<u64>,
    deferred: Vec<DeferredFinger>,
    pub(super) active: bool,
}

impl Shortcuts {
    pub(super) fn new(panel: Panel, touch: TouchMode) -> Self {
        Self {
            state: Controller::new(panel, touch),
            grid: Grid::default(),
            sent: HashSet::new(),
            size: [1., 1.],
            pen_captured: false,
            pen_fingers: HashSet::new(),
            deferred: Vec::new(),
            active: false,
        }
    }

    /// Background, loss of focus and stream teardown all disown contacts before
    /// the session drains the final key-up packets. Late touch events are inert.
    pub(super) fn cancel(&mut self) {
        self.state.cancel();
        self.pen_captured = false;
        self.pen_fingers.clear();
        self.deferred.clear();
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

    pub(super) fn holds_any_key(&self) -> bool {
        self.sent.iter().any(|i| matches!(i, Input::Key(_)))
    }

    pub(super) fn holds_any_button(&self) -> bool {
        self.sent.iter().any(|i| matches!(i, Input::Mouse(_)))
    }

    pub(super) fn blocks_direct_keys(&self) -> bool {
        self.holds_any_key() || self.state.engine.has_pending()
    }

    pub(super) fn blocks_direct_clicks(&self) -> bool {
        self.holds_any_button() || self.state.engine.has_pending()
    }

    pub(super) fn modifiers(&self) -> u8 {
        self.sent.iter().fold(0, |mask, &input| match input {
            Input::Key(code) => mask | modifier_bit_for_vk(code),
            Input::Mouse(_) => mask,
        })
    }

    pub(super) fn flush_with_direct(
        &mut self,
        keys: &HashSet<u16>,
        mouse: &HashSet<u8>,
        direct_keys: &HashSet<u16>,
        direct_mouse: &HashSet<u8>,
        queue: &mut nightjar_core::input::InputQueue,
    ) {
        let sent = &mut self.sent;
        self.state.engine.flush(|edge| {
            let (input, down) = match edge {
                Edge::Change(input, down) => (input, down),
                Edge::Scroll(n) => return queue.send_scroll(n).is_ok(),
            };
            let physical = match input {
                Input::Key(code) => keys.contains(&code) || direct_keys.contains(&code),
                Input::Mouse(button) => mouse.contains(&button) || direct_mouse.contains(&button),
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
                        .chain(direct_keys.iter())
                        .fold(0, |mask, &key| mask | modifier_bit_for_vk(key));
                    for &held in sent.iter() {
                        if let Input::Key(key) = held
                            && (down || key != code)
                        {
                            mask |= modifier_bit_for_vk(key);
                        }
                    }
                    if down {
                        mask |= modifier_bit_for_vk(code);
                    }
                    queue.send_keyboard(0x8000 | code, down, mask, 0)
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

    #[cfg(test)]
    pub(super) fn flush(
        &mut self,
        keys: &HashSet<u16>,
        mouse: &HashSet<u8>,
        queue: &mut nightjar_core::input::InputQueue,
    ) {
        let empty_keys = HashSet::new();
        let empty_mouse = HashSet::new();
        self.flush_with_direct(keys, mouse, &empty_keys, &empty_mouse, queue);
    }

    pub(super) fn wants_pen_down(&mut self, pos: [f32; 2]) -> bool {
        use nightjar_policy::shortcut_panel::Target;
        self.grid.refresh(&self.state);
        self.state.visible()
            && (self.grid.hit(pos) != Target::Outside
                || self.state.layouts
                || (self.state.popup.is_none()
                    && self.state.group.is_some()
                    && !self.state.holding_button()))
    }

    fn handle_pen_down(&mut self, allowed: bool, pos: [f32; 2], contact_lost: bool) -> bool {
        use nightjar_policy::shortcut_panel::Target;
        if !allowed {
            return false;
        }
        self.grid.refresh(&self.state);
        if !self.state.visible() {
            return false;
        }
        if self.grid.hit(pos) != Target::Outside {
            return true;
        }
        if contact_lost {
            return self.state.popup.is_some() || self.state.layouts || self.state.group.is_some();
        }
        let was_popup = self.state.popup.is_some();
        let consume = self.state.pen_outside();
        if !consume && was_popup && self.state.popup.is_none() {
            self.deferred.clear();
            self.grid.refresh(&self.state);
        }
        consume
    }

    /// Routes one direct finger or synthetic pen-finger event against the panel.
    /// Synthetic `SDL_PEN_TOUCHID` contacts are owned by `route_pen` on the panel and otherwise
    /// pass straight through to the touch engine (never double-firing buttons or getting
    /// swallowed by `TouchMode::Off`). Real fingers that may still become a pop-up gesture are
    /// held in `deferred` until either the pop-up opens (discarded) or the gesture is ruled out.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn route_finger(
        &mut self,
        event: SDL_Event,
        id: u64,
        is_pen_finger: bool,
        phase: Contact,
        pos: [f32; 2],
        size: [f32; 2],
        radius: f32,
        now: u64,
        goes_out: bool,
        contact_lost: bool,
    ) -> FingerOutcome {
        if is_pen_finger {
            if matches!(phase, Contact::Down | Contact::Move | Contact::Up)
                && size[0] > 0.0
                && size[1] > 0.0
            {
                self.state
                    .pen_touch([pos[0] / size[0], pos[1] / size[1]], now);
            }
            let consumed = match phase {
                Contact::Down => {
                    if self.pen_captured || self.handle_pen_down(true, pos, contact_lost) {
                        self.pen_fingers.insert(id);
                        true
                    } else {
                        self.pen_fingers.remove(&id);
                        false
                    }
                }
                Contact::Move => self.pen_fingers.contains(&id),
                Contact::Up | Contact::Cancel => self.pen_fingers.remove(&id),
            };
            return if consumed {
                FingerOutcome::Consumed {
                    reset: false,
                    flush: Vec::new(),
                }
            } else {
                FingerOutcome::Pass { flush: Vec::new() }
            };
        }

        self.active = true;
        self.size = size;
        let old_mode = self.state.touch;
        let popup = self.state.popup;
        if phase == Contact::Down {
            self.grid.refresh(&self.state);
        }
        // Do not queue new button presses for replay after a network cut.
        // Leave the normal touch path alone when this is not a panel contact.
        if contact_lost {
            self.deferred.clear();
            let consumed = self.grid.hit(pos) != nightjar_policy::shortcut_panel::Target::Outside
                || self.state.popup.is_some()
                || self.state.touch == TouchMode::Off;
            return if consumed {
                FingerOutcome::Consumed {
                    reset: false,
                    flush: Vec::new(),
                }
            } else {
                FingerOutcome::Pass { flush: Vec::new() }
            };
        }
        let captured = self
            .state
            .finger(id, phase, self.grid.hit(pos), (pos, size), radius, now);
        let reset = old_mode != self.state.touch || popup != self.state.popup;
        if reset {
            self.deferred.clear();
            return FingerOutcome::Consumed {
                reset,
                flush: Vec::new(),
            };
        }
        if phase == Contact::Cancel {
            // The PC never saw a held-back finger. One it did see must come up there too.
            let held_back = self.deferred.iter().any(|held| {
                // SAFETY: only finger events are held back.
                unsafe { held.event.tfinger.fingerID.0 == id }
            });
            self.deferred.clear();
            return if captured || held_back {
                FingerOutcome::Consumed {
                    reset: false,
                    flush: Vec::new(),
                }
            } else {
                FingerOutcome::Pass { flush: Vec::new() }
            };
        }
        if captured {
            let flush = self.drain_deferred_if_clear(now);
            return FingerOutcome::Consumed {
                reset: false,
                flush,
            };
        }
        if self.state.gesture_pending(now) {
            self.deferred.push(DeferredFinger {
                event,
                now_ms: now,
                goes_out,
            });
            FingerOutcome::Hold
        } else {
            let flush = std::mem::take(&mut self.deferred);
            FingerOutcome::Pass { flush }
        }
    }

    pub(super) fn route_pen(
        &mut self,
        allowed: bool,
        phase: Contact,
        pos: [f32; 2],
        size: [f32; 2],
        now: u64,
        contact_lost: bool,
    ) -> Option<(bool, Vec<DeferredFinger>)> {
        const PEN: u64 = u64::MAX - 1;
        if allowed && matches!(phase, Contact::Down | Contact::Up) && size[0] > 0.0 && size[1] > 0.0
        {
            self.state
                .pen_touch([pos[0] / size[0], pos[1] / size[1]], now);
        }
        if phase == Contact::Down {
            self.pen_captured = self.handle_pen_down(allowed, pos, contact_lost);
        }
        if !self.pen_captured {
            return None;
        }
        if matches!(phase, Contact::Up | Contact::Cancel) {
            self.pen_captured = false;
        }
        let mut reset = false;
        let mut flush = Vec::new();
        if phase != Contact::Move {
            let dummy = SDL_Event { r#type: 0 };
            if let FingerOutcome::Consumed { reset: r, flush: f } = self.route_finger(
                dummy,
                PEN,
                false,
                phase,
                pos,
                size,
                0.0,
                now,
                true,
                contact_lost,
            ) {
                reset = r;
                flush = f;
            }
        }
        Some((reset, flush))
    }

    pub(super) fn drain_deferred_if_clear(&mut self, now: u64) -> Vec<DeferredFinger> {
        if !self.deferred.is_empty() && !self.state.gesture_pending(now) {
            std::mem::take(&mut self.deferred)
        } else {
            Vec::new()
        }
    }

    /// Called when the virtual on-screen gamepad claims a finger that was just held (or passed):
    /// rejects any pending pop-up gesture and returns any earlier buffered canvas fingers.
    pub(super) fn consume_osc_finger(&mut self, was_held: bool) -> Vec<DeferredFinger> {
        if was_held {
            self.deferred.pop();
        }
        self.state.reject_gesture();
        std::mem::take(&mut self.deferred)
    }
}

impl Streaming {
    pub(super) fn flush_shortcuts(&mut self) {
        let Some(panel) = &mut self.mobile.shortcuts else {
            return;
        };
        if !panel.state.engine.has_pending() {
            return;
        }
        let keys = &self.keys_down;
        let mouse = &self.mouse_down;
        let session = &self.session;
        self.direct_motion
            .with_sent_down(|direct_keys, direct_mouse| {
                session.input(|q| {
                    panel.flush_with_direct(keys, mouse, direct_keys, direct_mouse, q);
                });
            });
    }

    pub(super) fn reset_shortcuts(&mut self) {
        if let Some(panel) = &mut self.mobile.shortcuts {
            panel.cancel();
            self.needs_redraw = true;
            self.flush_shortcuts();
        }
    }

    pub(super) fn flush_deferred_fingers(
        &mut self,
        deferred: Vec<DeferredFinger>,
        window: *mut SDL_Window,
        renderer: *mut SDL_Renderer,
    ) {
        if deferred.is_empty() {
            return;
        }
        if !self.captured || !self.focused || self.menu_visible || self.audio_only() {
            return;
        }
        for d in deferred {
            self.forward_mobile_finger(&d.event, d.now_ms, d.goes_out, window, renderer);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn panel_finger_event(
        &mut self,
        event: SDL_Event,
        id: u64,
        is_pen_finger: bool,
        phase: Contact,
        pos: [f32; 2],
        size: [f32; 2],
        now: u64,
        goes_out: bool,
    ) -> FingerOutcome {
        let Some(panel) = &mut self.mobile.shortcuts else {
            return FingerOutcome::Pass { flush: Vec::new() };
        };
        let revision = panel.state.revision;
        if !is_pen_finger && phase == Contact::Down && crate::ios_bridge::pencil_hovering() {
            panel.state.pen(None, now);
        }
        let radius = if is_pen_finger {
            0.0
        } else {
            crate::ios_bridge::finger_radius(id).unwrap_or_default()
        };
        let contact_lost = self.session.input_contact_lost();
        let outcome = panel.route_finger(
            event,
            id,
            is_pen_finger,
            phase,
            pos,
            size,
            radius,
            now,
            goes_out,
            contact_lost,
        );
        self.needs_redraw |= revision != panel.state.revision;
        self.flush_shortcuts();
        outcome
    }

    /// The Pencil can press shortcuts as well as draw. Only a stroke that
    /// starts on the panel belongs to it, even when it later crosses an edge.
    pub(super) fn panel_pen(
        &mut self,
        phase: Contact,
        pos: [f32; 2],
        size: [f32; 2],
        now: u64,
        window: *mut SDL_Window,
        renderer: *mut SDL_Renderer,
    ) -> bool {
        let Some(panel) = &mut self.mobile.shortcuts else {
            return false;
        };
        let revision = panel.state.revision;
        let allowed = self.captured && self.focused && !self.menu_visible;
        let contact_lost = self.session.input_contact_lost();
        let handled = panel.route_pen(allowed, phase, pos, size, now, contact_lost);
        self.needs_redraw |= revision != panel.state.revision;
        self.flush_shortcuts();
        if let Some((reset, flush)) = handled {
            if reset {
                self.reset_panel_fingers();
            } else {
                self.flush_deferred_fingers(flush, window, renderer);
            }
            true
        } else {
            let flush = self
                .mobile
                .shortcuts
                .as_mut()
                .map_or_else(Vec::new, |p| p.drain_deferred_if_clear(now));
            self.flush_deferred_fingers(flush, window, renderer);
            false
        }
    }

    pub(super) fn reset_panel_fingers(&mut self) {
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

    pub(super) fn tick_shortcuts(
        &mut self,
        now: u64,
        window: *mut SDL_Window,
        renderer: *mut SDL_Renderer,
    ) {
        let allowed = self.captured
            && self.focused
            && !self.menu_visible
            && (self.mobile.shortcuts.is_none() || !self.session.input_contact_lost());
        if !allowed && self.mobile.shortcuts.as_ref().is_some_and(|p| p.active) {
            self.reset_shortcuts();
        }
        let mut reset = false;
        while let Some((squeeze, hover)) = crate::ios_bridge::take_pencil_event() {
            let (redraw, r) = self
                .mobile
                .dispatch_pencil_event(allowed, squeeze, hover, now);
            self.needs_redraw |= redraw;
            reset |= r;
        }
        let mut deferred = Vec::new();
        if let Some(panel) = &mut self.mobile.shortcuts {
            let popup = panel.state.popup;
            let revision = panel.state.revision;
            panel.state.tick(now, panel.size);
            self.needs_redraw |= revision != panel.state.revision;
            reset |= panel.state.popup != popup;
            if reset {
                panel.deferred.clear();
            } else {
                deferred = panel.drain_deferred_if_clear(now);
            }
        }
        self.flush_shortcuts();
        if reset {
            self.reset_panel_fingers();
        } else {
            self.flush_deferred_fingers(deferred, window, renderer);
        }
    }
}

#[cfg(test)]
mod fix_tests {
    use super::*;
    use crate::stream::mobile_runtime::MobileRuntime;
    use nightjar_core::control::HostCapabilities;
    use nightjar_core::input::InputQueue;
    use nightjar_core::input::packets::{magic, modifier, mouse_button};
    use nightjar_policy::shortcut_panel::{Binding, Button, Panel, Press};
    use nightjar_policy::touch_modes::{TouchAction, TouchMouseButton};
    use std::time::Instant;

    fn key_packets(q: &mut InputQueue) -> Vec<(u16, bool, u8)> {
        let mut packets = Vec::new();
        q.drain(Instant::now(), false, &mut packets);
        packets
            .iter()
            .filter_map(|p| {
                if p.data.len() < 12 {
                    return None;
                }
                let kind = u32::from_le_bytes(p.data[4..8].try_into().unwrap());
                let vk = u16::from_le_bytes(p.data[9..11].try_into().unwrap()) & 0x00FF;
                let mods = p.data[11];
                if kind == magic::KEY_DOWN {
                    Some((vk, true, mods))
                } else if kind == magic::KEY_UP {
                    Some((vk, false, mods))
                } else {
                    None
                }
            })
            .collect()
    }

    fn mouse_packets(q: &mut InputQueue) -> Vec<(u8, bool)> {
        let mut packets = Vec::new();
        q.drain(Instant::now(), false, &mut packets);
        packets
            .iter()
            .filter_map(|p| {
                if p.data.len() < 9 {
                    return None;
                }
                let kind = u32::from_le_bytes(p.data[4..8].try_into().unwrap());
                if kind == magic::MOUSE_BUTTON_DOWN {
                    Some((p.data[8], true))
                } else if kind == magic::MOUSE_BUTTON_UP {
                    Some((p.data[8], false))
                } else {
                    None
                }
            })
            .collect()
    }

    #[test]
    fn modifier_key_up_clears_its_own_modifier_bit_while_keeping_other_held_modifiers() {
        let mut panel = Shortcuts::new(Panel::default(), TouchMode::Direct);
        let caps = HostCapabilities {
            app_version: [7, 1, 0, -1],
            ..Default::default()
        };
        let mut q = InputQueue::new(&caps);
        let keys = HashSet::new();
        let mouse = HashSet::new();
        let ctrl = Button::new(0, "Ctrl", "CTRL", Press::Hold);
        let shift = Button::new(1, "Shift", "SHIFT", Press::Hold);

        panel.state.engine.down(1, &ctrl, 1);
        panel.state.engine.down(2, &shift, 2);
        panel.flush(&keys, &mouse, &mut q);
        assert_eq!(
            key_packets(&mut q),
            [
                (0xA2, true, modifier::CTRL),
                (0xA0, true, modifier::CTRL | modifier::SHIFT),
            ]
        );

        panel.state.engine.up(2);
        panel.flush(&keys, &mouse, &mut q);
        assert_eq!(
            key_packets(&mut q),
            [(0xA0, false, modifier::CTRL)],
            "releasing Shift must clear SHIFT bit while keeping CTRL"
        );

        panel.state.engine.up(1);
        panel.flush(&keys, &mouse, &mut q);
        assert_eq!(
            key_packets(&mut q),
            [(0xA2, false, 0)],
            "releasing Ctrl must clear CTRL bit"
        );
    }

    #[test]
    fn touch_emulated_mouse_clicks_do_not_release_panel_held_button() {
        let mut mobile = MobileRuntime::new();
        let mut panel = Shortcuts::new(Panel::default(), TouchMode::Direct);
        let mut q = InputQueue::new(&HostCapabilities::default());
        let keys = HashSet::new();
        let mouse = HashSet::new();
        let mut drag = Button::new(0, "Drag", "SPACE", Press::Toggle);
        drag.binding = Binding::Mouse(mouse_button::LEFT);

        panel.state.engine.down(1, &drag, 1);
        panel.state.engine.up(1);
        panel.flush(&keys, &mouse, &mut q);
        assert_eq!(mouse_packets(&mut q), [(mouse_button::LEFT, true)]);
        assert!(panel.holds_button(mouse_button::LEFT));

        mobile.shortcuts = Some(Box::new(panel));
        mobile.apply_touch_actions(
            &[
                TouchAction::MouseButton {
                    button: TouchMouseButton::Left,
                    pressed: true,
                },
                TouchAction::MouseButton {
                    button: TouchMouseButton::Left,
                    pressed: false,
                },
            ],
            (1920, 1080),
            &mut q,
        );
        assert!(
            mouse_packets(&mut q).is_empty(),
            "touch-emulated left mouse down/up must not bypass panel.holds_button"
        );
    }

    #[test]
    fn shortcut_panel_gates_direct_motion_only_while_holding_keys_or_buttons() {
        use crate::stream::direct_motion::{ClickRules, KeyRules, Rules};
        use crate::stream::input::panel_direct_rules;
        use nightjar_policy::shortcut_panel::{Layout, Placement};

        let base = Rules {
            keys: Some(KeyRules {
                system_keys: true,
                right_alt_as_meta: false,
                swap_macos_modifiers: false,
                command_as_ctrl: false,
            }),
            clicks: Some(ClickRules {
                nav_buttons: true,
                shift_wheel_vertical: false,
                scroll_speed: 100,
                pointer: None,
            }),
            pads: true,
            pads_local_actions: true,
            stick_points: false,
            right_drag: false,
        };
        let mut panel = Shortcuts::new(
            Panel {
                placement: Placement::Left,
                layouts: Layout::examples(|s| s),
                ..Panel::default()
            },
            TouchMode::Direct,
        );
        // Enabled panel holding NOTHING must add zero delay to DirectMotion.
        let idle = panel_direct_rules(base, Some(&panel));
        assert_eq!(
            idle.keys, base.keys,
            "idle panel must not block DirectMotion keys"
        );
        assert_eq!(
            idle.clicks, base.clicks,
            "idle panel must not block DirectMotion clicks"
        );

        let mut q = InputQueue::new(&HostCapabilities::default());
        let keys = HashSet::new();
        let mouse = HashSet::new();
        let shift = Button::new(0, "Line", "SHIFT", Press::Toggle);
        panel.state.engine.down(1, &shift, 1);
        panel.state.engine.up(1);
        panel.flush(&keys, &mouse, &mut q);
        let holding_key = panel_direct_rules(base, Some(&panel));
        assert!(
            holding_key.keys.is_none(),
            "held panel key must gate DirectMotion keys"
        );
        assert_eq!(
            holding_key.clicks, base.clicks,
            "held panel key alone leaves clicks direct"
        );

        // Toggle Shift off -> DirectMotion keys resume with zero delay.
        panel.state.engine.down(2, &shift, 2);
        panel.state.engine.up(2);
        panel.flush(&keys, &mouse, &mut q);
        assert_eq!(panel_direct_rules(base, Some(&panel)).keys, base.keys);

        // Hold mouse button -> gates DirectMotion clicks only.
        let mut mb = Button::new(1, "Drag", "SPACE", Press::Hold);
        mb.binding = Binding::Mouse(mouse_button::LEFT);
        panel.state.engine.down(3, &mb, 3);
        panel.flush(&keys, &mouse, &mut q);
        let holding_btn = panel_direct_rules(base, Some(&panel));
        assert!(
            holding_btn.clicks.is_none(),
            "held panel mouse button must gate DirectMotion clicks"
        );
        assert_eq!(holding_btn.keys, base.keys);
    }

    #[test]
    fn shortcut_panel_flush_reconciles_direct_motion_sent_down() {
        let mut panel = Shortcuts::new(Panel::default(), TouchMode::Direct);
        let mut q = InputQueue::new(&HostCapabilities::default());
        let keys = HashSet::new();
        let mouse = HashSet::new();
        // Physical CTRL was sent by DirectMotion during present before main loop reconciled keys_down.
        let direct_keys = HashSet::from([0xA2u16]);
        let direct_mouse = HashSet::new();
        let undo = Button::new(0, "Undo", "CTRL+Z", Press::Hold);

        panel.state.engine.down(1, &undo, 1);
        panel.flush_with_direct(&keys, &mouse, &direct_keys, &direct_mouse, &mut q);
        assert_eq!(
            key_packets(&mut q),
            [(0x5A, true, modifier::CTRL)],
            "CTRL already sent by DirectMotion must not send duplicate KEY_DOWN"
        );
        assert!(panel.holds_key(0xA2));

        panel.state.engine.up(1);
        panel.flush_with_direct(&keys, &mouse, &direct_keys, &direct_mouse, &mut q);
        assert_eq!(
            key_packets(&mut q),
            [(0x5A, false, modifier::CTRL)],
            "CTRL still held in DirectMotion sent_down must not be released by panel"
        );
    }

    #[test]
    fn default_off_pencil_events_are_ignored_while_menu_is_open() {
        use nightjar_policy::touch_modes::FingerTapAction;
        let mut mobile = MobileRuntime::new();
        assert!(mobile.shortcuts.is_none(), "default off");
        mobile.dispatch_pencil_event(false, false, None, 10);
        mobile.dispatch_pencil_event(false, true, None, 20);
        assert!(
            mobile.pending_gestures.is_empty(),
            "Pencil double-tap/squeeze while Control Center is open must not queue RightClick"
        );
        mobile.dispatch_pencil_event(true, false, None, 30);
        assert_eq!(mobile.pending_gestures, [FingerTapAction::RightClick]);
    }

    #[test]
    fn multi_touch_suppresses_three_finger_tap_when_claimed_by_popup() {
        use crate::config::Settings;
        use nightjar_policy::shortcut_panel::{Gesture, Layout, Placement};
        use nightjar_policy::touch_modes::FingerTapAction;

        let mut mobile = MobileRuntime::new();
        let settings = Settings {
            three_finger_tap: FingerTapAction::ControlCenter,
            four_finger_tap: FingerTapAction::Keyboard,
            ..Settings::default()
        };
        mobile.shortcuts = Some(Box::new(Shortcuts::new(
            Panel {
                placement: Placement::Popup,
                gesture: Gesture::Three,
                layouts: Layout::examples(|s| s),
                ..Panel::default()
            },
            TouchMode::MultiTouch,
        )));
        let actions = mobile.finger_tap_actions(&settings);
        assert_eq!(
            actions.three,
            FingerTapAction::None,
            "native MultiTouch path must suppress three_finger_tap when Gesture::Three is claimed"
        );
        assert_eq!(actions.four, FingerTapAction::Keyboard);
    }

    fn make_finger(
        kind: SDL_EventType,
        touch_id: SDL_TouchID,
        finger_id: u64,
        x: f32,
        y: f32,
        ms: u64,
    ) -> SDL_Event {
        SDL_Event {
            tfinger: SDL_TouchFingerEvent {
                r#type: kind,
                timestamp: ms * 1_000_000,
                touchID: touch_id,
                fingerID: SDL_FingerID(finger_id),
                x,
                y,
                pressure: 0.5,
                ..Default::default()
            },
        }
    }

    #[test]
    fn a_cancelled_finger_the_pc_already_has_is_passed_on_and_a_held_back_one_is_not() {
        use nightjar_policy::shortcut_panel::{Gesture, Layout, Placement};
        let size = [1000.0f32, 600.0f32];
        let route = |shortcuts: &mut Shortcuts, kind, phase, id, pos: [f32; 2], now| {
            let event = make_finger(kind, SDL_TouchID(7), id, pos[0] / 1000., pos[1] / 600., now);
            shortcuts.route_finger(event, id, false, phase, pos, size, 4., now, true, false)
        };
        for mode in [
            TouchMode::Direct,
            TouchMode::Trackpad,
            TouchMode::MultiTouch,
        ] {
            let mut panel = Panel {
                placement: Placement::Left,
                gesture: Gesture::Off,
                layouts: Layout::examples(|s| s),
                ..Panel::default()
            };
            panel.layouts[0].touch_mode = None;
            let mut shortcuts = Shortcuts::new(panel.clone(), mode);
            let picture = [800., 300.];
            let down = route(
                &mut shortcuts,
                SDL_EVENT_FINGER_DOWN,
                Contact::Down,
                1,
                picture,
                0,
            );
            assert!(matches!(down, FingerOutcome::Pass { .. }));
            let cancel = route(
                &mut shortcuts,
                SDL_EVENT_FINGER_CANCELED,
                Contact::Cancel,
                1,
                picture,
                300,
            );
            assert!(
                matches!(cancel, FingerOutcome::Pass { .. }),
                "{mode:?}: the PC keeps the finger down"
            );

            // Waiting for a second finger, the first one never reached the PC.
            panel.placement = Placement::Popup;
            panel.gesture = Gesture::Two;
            let mut shortcuts = Shortcuts::new(panel, mode);
            let down = route(
                &mut shortcuts,
                SDL_EVENT_FINGER_DOWN,
                Contact::Down,
                1,
                picture,
                0,
            );
            assert!(matches!(down, FingerOutcome::Hold));
            let cancel = route(
                &mut shortcuts,
                SDL_EVENT_FINGER_CANCELED,
                Contact::Cancel,
                1,
                picture,
                20,
            );
            assert!(matches!(
                cancel,
                FingerOutcome::Consumed { reset: false, .. }
            ));
            assert!(shortcuts.deferred.is_empty());
        }
    }

    #[test]
    fn popup_gesture_leaks_nothing_in_direct_and_multitouch_without_delaying_tap_or_stroke() {
        use crate::config::Settings;
        use crate::stream::present::letterbox;
        use crate::stream::touch::Touch;
        use nightjar_policy::shortcut_panel::{Gesture, Layout, Placement};
        use nightjar_policy::touch_modes::{TouchStateMachine, VideoViewport};

        let size = [1000.0f32, 600.0f32];
        let area = (1000, 600);
        let rect = letterbox(area, area);
        let vp = VideoViewport {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
            window_w: size[0],
            window_h: size[1],
        };

        let forward_one = |ev: &SDL_Event,
                           now_ms: u64,
                           mobile: &mut MobileRuntime,
                           touch: &mut Touch,
                           settings: &Settings,
                           host_touch: bool,
                           q: &mut InputQueue| {
            // SAFETY: synthetic tfinger event.
            let (kind, f) = unsafe { (SDL_EventType(ev.r#type), ev.tfinger) };
            let cfg =
                mobile.touch_config_for_source(settings, host_touch, f.touchID == SDL_PEN_TOUCHID);
            let mut actions = Vec::new();
            match kind {
                SDL_EVENT_FINGER_DOWN => mobile.touch_sm.finger_down(
                    f.fingerID.0,
                    f.x,
                    f.y,
                    now_ms,
                    &cfg,
                    vp,
                    &mut actions,
                ),
                SDL_EVENT_FINGER_MOTION => mobile.touch_sm.finger_move(
                    f.fingerID.0,
                    f.x,
                    f.y,
                    now_ms,
                    &cfg,
                    vp,
                    &mut actions,
                ),
                _ => {
                    mobile.touch_sm.finger_up(
                        f.fingerID.0,
                        f.x,
                        f.y,
                        now_ms,
                        kind == SDL_EVENT_FINGER_CANCELED,
                        &cfg,
                        &mut actions,
                    );
                }
            }
            mobile.apply_touch_actions(&actions, (1920, 1080), q);
            if TouchStateMachine::forwards_native_multi_touch(&cfg) {
                touch.handle(ev, rect, area, 1.0, q);
            }
        };

        let drain_all = |q: &mut InputQueue| -> Vec<Vec<u8>> {
            let mut out = Vec::new();
            q.drain(Instant::now(), false, &mut out);
            out.into_iter().map(|p| p.data.to_vec()).collect()
        };

        for mode in [TouchMode::Direct, TouchMode::MultiTouch] {
            for gesture in [Gesture::Two, Gesture::Three, Gesture::LongPress] {
                let mut panel = Panel {
                    placement: Placement::Popup,
                    gesture,
                    layouts: Layout::examples(|s| s),
                    ..Panel::default()
                };
                panel.layouts[0].touch_mode = None;
                let mut mobile = MobileRuntime::new();
                mobile.shortcuts = Some(Box::new(Shortcuts::new(panel, mode)));
                let settings = Settings {
                    touch_mode: mode,
                    ..Settings::default()
                };
                let mut touch = Touch::default();
                let mut q = InputQueue::new(&HostCapabilities {
                    feature_flags: 1,
                    ..Default::default()
                });
                drain_all(&mut q); // drop initial haptics packet

                let send = |kind,
                            id,
                            x,
                            y,
                            ms,
                            mobile: &mut MobileRuntime,
                            touch: &mut Touch,
                            q: &mut InputQueue| {
                    let ev = make_finger(kind, SDL_TouchID(1), id, x, y, ms);
                    let phase = match kind {
                        SDL_EVENT_FINGER_DOWN => Contact::Down,
                        SDL_EVENT_FINGER_UP => Contact::Up,
                        SDL_EVENT_FINGER_CANCELED => Contact::Cancel,
                        _ => Contact::Move,
                    };
                    let outcome = mobile.shortcuts.as_mut().unwrap().route_finger(
                        ev,
                        id,
                        false,
                        phase,
                        [x * size[0], y * size[1]],
                        size,
                        10.0,
                        ms,
                        true,
                        false,
                    );
                    match outcome {
                        FingerOutcome::Consumed { flush, .. } => {
                            for d in flush {
                                forward_one(&d.event, d.now_ms, mobile, touch, &settings, true, q);
                            }
                        }
                        FingerOutcome::Hold => {}
                        FingerOutcome::Pass { flush } => {
                            for d in flush {
                                forward_one(&d.event, d.now_ms, mobile, touch, &settings, true, q);
                            }
                            forward_one(&ev, ms, mobile, touch, &settings, true, q);
                        }
                    }
                };

                // 1. Completing the pop-up gesture sends ZERO packets to the PC.
                match gesture {
                    Gesture::Two => {
                        send(
                            SDL_EVENT_FINGER_DOWN,
                            1,
                            0.4,
                            0.5,
                            10,
                            &mut mobile,
                            &mut touch,
                            &mut q,
                        );
                        send(
                            SDL_EVENT_FINGER_DOWN,
                            2,
                            0.5,
                            0.5,
                            25,
                            &mut mobile,
                            &mut touch,
                            &mut q,
                        );
                        send(
                            SDL_EVENT_FINGER_UP,
                            1,
                            0.4,
                            0.5,
                            60,
                            &mut mobile,
                            &mut touch,
                            &mut q,
                        );
                        send(
                            SDL_EVENT_FINGER_UP,
                            2,
                            0.5,
                            0.5,
                            70,
                            &mut mobile,
                            &mut touch,
                            &mut q,
                        );
                    }
                    Gesture::Three => {
                        send(
                            SDL_EVENT_FINGER_DOWN,
                            1,
                            0.3,
                            0.5,
                            10,
                            &mut mobile,
                            &mut touch,
                            &mut q,
                        );
                        send(
                            SDL_EVENT_FINGER_DOWN,
                            2,
                            0.4,
                            0.5,
                            20,
                            &mut mobile,
                            &mut touch,
                            &mut q,
                        );
                        send(
                            SDL_EVENT_FINGER_DOWN,
                            3,
                            0.5,
                            0.5,
                            30,
                            &mut mobile,
                            &mut touch,
                            &mut q,
                        );
                        send(
                            SDL_EVENT_FINGER_UP,
                            1,
                            0.3,
                            0.5,
                            60,
                            &mut mobile,
                            &mut touch,
                            &mut q,
                        );
                        send(
                            SDL_EVENT_FINGER_UP,
                            2,
                            0.4,
                            0.5,
                            65,
                            &mut mobile,
                            &mut touch,
                            &mut q,
                        );
                        send(
                            SDL_EVENT_FINGER_UP,
                            3,
                            0.5,
                            0.5,
                            70,
                            &mut mobile,
                            &mut touch,
                            &mut q,
                        );
                    }
                    Gesture::LongPress => {
                        send(
                            SDL_EVENT_FINGER_DOWN,
                            1,
                            0.4,
                            0.5,
                            10,
                            &mut mobile,
                            &mut touch,
                            &mut q,
                        );
                        let p = mobile.shortcuts.as_mut().unwrap();
                        p.state.tick(510, size);
                        p.deferred.clear();
                        send(
                            SDL_EVENT_FINGER_UP,
                            1,
                            0.4,
                            0.5,
                            550,
                            &mut mobile,
                            &mut touch,
                            &mut q,
                        );
                    }
                    Gesture::Off => unreachable!(),
                }
                assert!(
                    mobile.shortcuts.as_ref().unwrap().state.popup.is_some(),
                    "{mode:?}/{gesture:?}: popup must open"
                );
                let leaked = drain_all(&mut q);
                assert!(
                    leaked.is_empty(),
                    "{mode:?}/{gesture:?}: pop-up gesture leaked {} packets to PC",
                    leaked.len()
                );

                // Close popup, then verify plain single tap flushes immediately on Up with 0 extra delay.
                mobile.shortcuts.as_mut().unwrap().cancel();
                send(
                    SDL_EVENT_FINGER_DOWN,
                    10,
                    0.4,
                    0.5,
                    1000,
                    &mut mobile,
                    &mut touch,
                    &mut q,
                );
                send(
                    SDL_EVENT_FINGER_UP,
                    10,
                    0.4,
                    0.5,
                    1040,
                    &mut mobile,
                    &mut touch,
                    &mut q,
                );
                let tap_pkts = drain_all(&mut q);
                assert!(
                    !tap_pkts.is_empty(),
                    "{mode:?}/{gesture:?}: plain single tap must flush immediately on Up"
                );

                // Verify plain stroke (>10pt) flushes immediately on Move with 0 extra delay.
                send(
                    SDL_EVENT_FINGER_DOWN,
                    11,
                    0.4,
                    0.5,
                    2000,
                    &mut mobile,
                    &mut touch,
                    &mut q,
                );
                send(
                    SDL_EVENT_FINGER_MOTION,
                    11,
                    0.45,
                    0.5,
                    2016,
                    &mut mobile,
                    &mut touch,
                    &mut q,
                );
                let stroke_pkts = drain_all(&mut q);
                assert!(
                    !stroke_pkts.is_empty(),
                    "{mode:?}/{gesture:?}: stroke >10pt must flush immediately on Move"
                );
                send(
                    SDL_EVENT_FINGER_UP,
                    11,
                    0.45,
                    0.5,
                    2050,
                    &mut mobile,
                    &mut touch,
                    &mut q,
                );
                drain_all(&mut q);

                // For Two/Three, stationary single finger flushes after the 85ms simultaneity window.
                if matches!(gesture, Gesture::Two | Gesture::Three) {
                    send(
                        SDL_EVENT_FINGER_DOWN,
                        12,
                        0.4,
                        0.5,
                        3000,
                        &mut mobile,
                        &mut touch,
                        &mut q,
                    );
                    assert!(
                        drain_all(&mut q).is_empty(),
                        "{mode:?}/{gesture:?}: 1st finger held within 85ms window"
                    );
                    let flushed = mobile
                        .shortcuts
                        .as_mut()
                        .unwrap()
                        .drain_deferred_if_clear(3086);
                    assert_eq!(flushed.len(), 1, "{mode:?}/{gesture:?}: flushes at 86ms");
                    for d in flushed {
                        forward_one(
                            &d.event,
                            d.now_ms,
                            &mut mobile,
                            &mut touch,
                            &settings,
                            true,
                            &mut q,
                        );
                    }
                    assert!(!drain_all(&mut q).is_empty());
                    send(
                        SDL_EVENT_FINGER_UP,
                        12,
                        0.4,
                        0.5,
                        3120,
                        &mut mobile,
                        &mut touch,
                        &mut q,
                    );
                    drain_all(&mut q);
                }
            }
        }

        // Finger 1 buffered on canvas + Finger 2 presses a shortcut button -> Finger 1 flushes immediately.
        let mut panel = Panel {
            placement: Placement::Left,
            gesture: Gesture::Two,
            layouts: Layout::examples(|s| s),
            ..Panel::default()
        };
        panel.layouts[0].touch_mode = None;
        let mut shortcuts = Shortcuts::new(panel, TouchMode::Direct);
        shortcuts.grid.arrange(
            &shortcuts.state,
            size,
            nightjar_policy::panel_follow::Rect {
                x: 0.0,
                y: 24.0,
                w: size[0],
                h: size[1] - 44.0,
            },
        );
        let canvas_ev = make_finger(SDL_EVENT_FINGER_DOWN, SDL_TouchID(1), 21, 0.7, 0.5, 10);
        assert!(matches!(
            shortcuts.route_finger(
                canvas_ev,
                21,
                false,
                Contact::Down,
                [700., 300.],
                size,
                10.,
                10,
                true,
                false
            ),
            FingerOutcome::Hold
        ));
        let btn_rect = shortcuts
            .grid
            .targets
            .iter()
            .find(|(_, t)| *t == nightjar_policy::shortcut_panel::Target::Button(6))
            .unwrap()
            .0;
        let btn_pos = [btn_rect.x + btn_rect.w / 2., btn_rect.y + btn_rect.h / 2.];
        let btn_ev = make_finger(
            SDL_EVENT_FINGER_DOWN,
            SDL_TouchID(1),
            22,
            btn_pos[0] / size[0],
            btn_pos[1] / size[1],
            25,
        );
        match shortcuts.route_finger(
            btn_ev,
            22,
            false,
            Contact::Down,
            btn_pos,
            size,
            10.,
            25,
            true,
            false,
        ) {
            FingerOutcome::Consumed {
                reset: false,
                flush,
            } => {
                assert_eq!(
                    flush.len(),
                    1,
                    "buffered canvas finger must flush when 2nd finger hits panel"
                );
            }
            _ => panic!("panel button press must consume finger 2 and flush finger 1"),
        }
    }

    #[test]
    fn pencil_on_non_touch_host_fires_panel_buttons_once_and_draws_in_pencil_only_mode() {
        use crate::config::Settings;
        use nightjar_policy::panel_follow::Rect;
        use nightjar_policy::shortcut_panel::{Layout, Placement, Target};
        use nightjar_policy::touch_modes::VideoViewport;

        let size = [1194.0f32, 834.0f32];
        let viewport = Rect {
            x: 0.0,
            y: 24.0,
            w: 1194.0,
            h: 790.0,
        };
        let vp = VideoViewport {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
            window_w: size[0],
            window_h: size[1],
        };
        let keys = HashSet::new();
        let mouse = HashSet::new();
        let settings = Settings {
            touch_mode: TouchMode::Direct,
            ..Settings::default()
        };

        // Test both SDL event orders (PEN first, and synthetic FINGER first) for Tap and Toggle buttons.
        for pen_first in [true, false] {
            let mut panel = Shortcuts::new(
                Panel {
                    placement: Placement::Left,
                    layouts: Layout::examples(|s| s),
                    ..Panel::default()
                },
                TouchMode::Direct,
            );
            panel.grid.arrange(&panel.state, size, viewport);
            let mut mobile = MobileRuntime::new();
            mobile.shortcuts = Some(Box::new(panel));
            let mut q = InputQueue::new(&HostCapabilities::default());
            let mut drain = Vec::new();
            q.drain(Instant::now(), false, &mut drain);

            // Button 0 = Undo (Tap: CTRL+Z), Button 8 = Straight line (Toggle: SHIFT).
            for (btn_idx, expected_down_count) in [(0usize, 1usize), (8usize, 1usize)] {
                let p = mobile.shortcuts.as_mut().unwrap();
                p.grid.refresh(&p.state);
                let r = p
                    .grid
                    .targets
                    .iter()
                    .find(|(_, t)| *t == Target::Button(btn_idx))
                    .unwrap()
                    .0;
                let pos = [r.x + r.w / 2., r.y + r.h / 2.];
                let ev_down = make_finger(
                    SDL_EVENT_FINGER_DOWN,
                    SDL_PEN_TOUCHID,
                    99,
                    pos[0] / size[0],
                    pos[1] / size[1],
                    10,
                );
                let ev_up = make_finger(
                    SDL_EVENT_FINGER_UP,
                    SDL_PEN_TOUCHID,
                    99,
                    pos[0] / size[0],
                    pos[1] / size[1],
                    30,
                );

                if pen_first {
                    assert!(
                        p.route_pen(true, Contact::Down, pos, size, 10, false)
                            .is_some()
                    );
                    assert!(matches!(
                        p.route_finger(
                            ev_down,
                            99,
                            true,
                            Contact::Down,
                            pos,
                            size,
                            0.0,
                            10,
                            true,
                            false
                        ),
                        FingerOutcome::Consumed { .. }
                    ));
                    assert!(
                        p.route_pen(true, Contact::Up, pos, size, 30, false)
                            .is_some()
                    );
                    assert!(matches!(
                        p.route_finger(
                            ev_up,
                            99,
                            true,
                            Contact::Up,
                            pos,
                            size,
                            0.0,
                            30,
                            true,
                            false
                        ),
                        FingerOutcome::Consumed { .. }
                    ));
                } else {
                    assert!(matches!(
                        p.route_finger(
                            ev_down,
                            99,
                            true,
                            Contact::Down,
                            pos,
                            size,
                            0.0,
                            10,
                            true,
                            false
                        ),
                        FingerOutcome::Consumed { .. }
                    ));
                    assert!(
                        p.route_pen(true, Contact::Down, pos, size, 10, false)
                            .is_some()
                    );
                    assert!(matches!(
                        p.route_finger(
                            ev_up,
                            99,
                            true,
                            Contact::Up,
                            pos,
                            size,
                            0.0,
                            30,
                            true,
                            false
                        ),
                        FingerOutcome::Consumed { .. }
                    ));
                    assert!(
                        p.route_pen(true, Contact::Up, pos, size, 30, false)
                            .is_some()
                    );
                }
                p.flush(&keys, &mouse, &mut q);
                let pkts = key_packets(&mut q);
                if btn_idx == 0 {
                    // Undo (Tap) sends CTRL down + Z down once (not twice!).
                    let z_downs = pkts
                        .iter()
                        .filter(|&&(vk, down, _)| vk == 0x5A && down)
                        .count();
                    assert_eq!(
                        z_downs, expected_down_count,
                        "pen_first={pen_first}: Undo tap must fire once, got {pkts:?}"
                    );
                } else {
                    // Straight line (Toggle) must stay held ON (1 SHIFT down, 0 SHIFT up).
                    assert_eq!(
                        pkts,
                        [(0xA0, true, modifier::SHIFT)],
                        "pen_first={pen_first}: Straight line toggle must latch ON once"
                    );
                    assert!(p.holds_key(0xA0));
                }
                // Tick past tap release so next button starts clean.
                p.state.tick(500, size);
                p.flush(&keys, &mouse, &mut q);
                key_packets(&mut q);
            }

            // Now verify Pencil OUTSIDE the panel draws/clicks on a non-touch host even under
            // "Only the Pencil draws" (Photoshop layout defaults to TouchMode::Off!).
            assert_eq!(
                mobile.shortcuts.as_ref().unwrap().state.touch,
                TouchMode::Off
            );
            let outside = [800.0f32, 400.0f32];
            assert!(
                mobile
                    .shortcuts
                    .as_mut()
                    .unwrap()
                    .route_pen(true, Contact::Down, outside, size, 600, false)
                    .is_none()
            );
            let pen_down = make_finger(
                SDL_EVENT_FINGER_DOWN,
                SDL_PEN_TOUCHID,
                100,
                outside[0] / size[0],
                outside[1] / size[1],
                600,
            );
            let outcome = mobile.shortcuts.as_mut().unwrap().route_finger(
                pen_down,
                100,
                true,
                Contact::Down,
                outside,
                size,
                0.0,
                600,
                true,
                false,
            );
            assert!(
                matches!(outcome, FingerOutcome::Pass { .. }),
                "pen_first={pen_first}: Pencil outside panel must pass through under TouchMode::Off"
            );
            let cfg = mobile.touch_config_for_source(&settings, false, true);
            let mut actions = Vec::new();
            mobile.touch_sm.finger_down(
                100,
                outside[0] / size[0],
                outside[1] / size[1],
                600,
                &cfg,
                vp,
                &mut actions,
            );
            mobile.apply_touch_actions(&actions, (1920, 1080), &mut q);
            assert_eq!(
                mouse_packets(&mut q),
                [(mouse_button::LEFT, true)],
                "pen_first={pen_first}: Pencil must still draw/click on non-touch host when Only the Pencil draws is on"
            );

            // Meanwhile, a regular finger outside the panel is still blocked under TouchMode::Off.
            let finger_down = make_finger(
                SDL_EVENT_FINGER_DOWN,
                SDL_TouchID(1),
                101,
                outside[0] / size[0],
                outside[1] / size[1],
                620,
            );
            assert!(matches!(
                mobile.shortcuts.as_mut().unwrap().route_finger(
                    finger_down,
                    101,
                    false,
                    Contact::Down,
                    outside,
                    size,
                    10.0,
                    620,
                    true,
                    false
                ),
                FingerOutcome::Consumed { .. }
            ));
        }
    }

    #[test]
    fn popup_hold_lets_pencil_draw_and_first_stroke_after_release_closes_without_losing_first_point()
     {
        use crate::config::Settings;
        use nightjar_policy::panel_follow::Rect;
        use nightjar_policy::shortcut_panel::{KeepOpen, Layout, Placement, Target};
        use nightjar_policy::touch_modes::VideoViewport;

        let size = [1194.0f32, 834.0f32];
        let viewport = Rect {
            x: 0.0,
            y: 24.0,
            w: 1194.0,
            h: 790.0,
        };
        let vp = VideoViewport {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
            window_w: size[0],
            window_h: size[1],
        };
        let keys = HashSet::new();
        let mouse = HashSet::new();
        let settings = Settings {
            touch_mode: TouchMode::Direct,
            ..Settings::default()
        };

        for pen_first in [true, false] {
            let mut panel = Panel {
                placement: Placement::Popup,
                squeeze: nightjar_policy::shortcut_panel::Pencil::Popup,
                layouts: Layout::examples(|s| s),
                ..Panel::default()
            };
            // Pick color (Alt, button 7) stays open so we can verify both while-holding and
            // first-stroke-after-release closing without losing the first point.
            panel.layouts[0].buttons[7].keep_open = KeepOpen::Stay;

            let mut mobile = MobileRuntime::new();
            mobile.shortcuts = Some(Box::new(Shortcuts::new(panel, TouchMode::Direct)));
            let caps = HostCapabilities {
                app_version: [7, 1, 0, -1],
                ..Default::default()
            };
            let mut q = InputQueue::new(&caps);
            let mut drain = Vec::new();
            q.drain(Instant::now(), false, &mut drain);

            // Open pop-up near the left.
            let p = mobile.shortcuts.as_mut().unwrap();
            p.state.pencil(true, Some([0.2, 0.5]), 0);
            p.grid.arrange(&p.state, size, viewport);
            assert!(p.state.popup.is_some());

            // Finger 1 holds Alt (button 7) inside the pop-up.
            let alt_rect = p
                .grid
                .targets
                .iter()
                .find(|(_, t)| *t == Target::Button(7))
                .unwrap()
                .0;
            let alt_pos = [alt_rect.x + alt_rect.w / 2., alt_rect.y + alt_rect.h / 2.];
            let alt_down = make_finger(
                SDL_EVENT_FINGER_DOWN,
                SDL_TouchID(1),
                1,
                alt_pos[0] / size[0],
                alt_pos[1] / size[1],
                10,
            );
            assert!(matches!(
                p.route_finger(
                    alt_down,
                    1,
                    false,
                    Contact::Down,
                    alt_pos,
                    size,
                    10.0,
                    10,
                    true,
                    false
                ),
                FingerOutcome::Consumed { reset: false, .. }
            ));
            p.flush(&keys, &mouse, &mut q);
            assert_eq!(key_packets(&mut q), [(0xA4, true, modifier::ALT)]);

            // While finger 1 holds Alt, Pencil draws outside the pop-up.
            let draw1 = [900.0f32, 400.0f32];
            let draw2 = [940.0f32, 420.0f32];
            let pen_down_ev = make_finger(
                SDL_EVENT_FINGER_DOWN,
                SDL_PEN_TOUCHID,
                50,
                draw1[0] / size[0],
                draw1[1] / size[1],
                20,
            );
            let pen_up_ev = make_finger(
                SDL_EVENT_FINGER_UP,
                SDL_PEN_TOUCHID,
                50,
                draw2[0] / size[0],
                draw2[1] / size[1],
                40,
            );
            if pen_first {
                assert!(
                    p.route_pen(true, Contact::Down, draw1, size, 20, false)
                        .is_none(),
                    "pen_first={pen_first}: Pencil down outside while holding Alt must reach PC"
                );
                assert!(matches!(
                    p.route_finger(
                        pen_down_ev,
                        50,
                        true,
                        Contact::Down,
                        draw1,
                        size,
                        0.0,
                        20,
                        true,
                        false
                    ),
                    FingerOutcome::Pass { .. }
                ));
            } else {
                assert!(matches!(
                    p.route_finger(
                        pen_down_ev,
                        50,
                        true,
                        Contact::Down,
                        draw1,
                        size,
                        0.0,
                        20,
                        true,
                        false
                    ),
                    FingerOutcome::Pass { .. }
                ));
                assert!(
                    p.route_pen(true, Contact::Down, draw1, size, 20, false)
                        .is_none()
                );
            }
            assert!(
                p.state.popup.is_some(),
                "pop-up must stay open while holding Alt and drawing"
            );
            p.flush(&keys, &mouse, &mut q);
            assert!(
                key_packets(&mut q).is_empty(),
                "Alt must stay down while Pencil draws"
            );
            assert!(p.holds_key(0xA4));

            // Forward Pencil stroke through TouchStateMachine and verify mouse down/up reach PC.
            let cfg = mobile.touch_config_for_source(&settings, false, true);
            let mut actions = Vec::new();
            mobile.touch_sm.finger_down(
                50,
                draw1[0] / size[0],
                draw1[1] / size[1],
                20,
                &cfg,
                vp,
                &mut actions,
            );
            mobile.touch_sm.finger_up(
                50,
                draw2[0] / size[0],
                draw2[1] / size[1],
                40,
                false,
                &cfg,
                &mut actions,
            );
            mobile.apply_touch_actions(&actions, (1920, 1080), &mut q);
            assert_eq!(
                mouse_packets(&mut q),
                [(mouse_button::LEFT, true), (mouse_button::LEFT, false)]
            );
            let p = mobile.shortcuts.as_mut().unwrap();
            assert!(
                p.route_pen(true, Contact::Up, draw2, size, 40, false)
                    .is_none()
            );
            assert!(matches!(
                p.route_finger(
                    pen_up_ev,
                    50,
                    true,
                    Contact::Up,
                    draw2,
                    size,
                    0.0,
                    40,
                    true,
                    false
                ),
                FingerOutcome::Pass { .. }
            ));

            // Finger 1 lets go of Alt -> Alt released, pop-up stays open (KeepOpen::Stay).
            let alt_up = make_finger(
                SDL_EVENT_FINGER_UP,
                SDL_TouchID(1),
                1,
                alt_pos[0] / size[0],
                alt_pos[1] / size[1],
                60,
            );
            assert!(matches!(
                p.route_finger(
                    alt_up,
                    1,
                    false,
                    Contact::Up,
                    alt_pos,
                    size,
                    10.0,
                    60,
                    true,
                    false
                ),
                FingerOutcome::Consumed { reset: false, .. }
            ));
            p.flush(&keys, &mouse, &mut q);
            assert_eq!(key_packets(&mut q), [(0xA4, false, 0)]);
            assert!(p.state.popup.is_some());

            // First Pencil stroke outside after release: closes pop-up AND reaches PC from first point!
            let next_pt = [960.0f32, 460.0f32];
            let next_down = make_finger(
                SDL_EVENT_FINGER_DOWN,
                SDL_PEN_TOUCHID,
                51,
                next_pt[0] / size[0],
                next_pt[1] / size[1],
                80,
            );
            if pen_first {
                assert!(
                    p.route_pen(true, Contact::Down, next_pt, size, 80, false)
                        .is_none(),
                    "pen_first={pen_first}: first stroke outside must reach PC from first point"
                );
                assert!(
                    p.state.popup.is_none(),
                    "pen_first={pen_first}: first stroke outside must close pop-up"
                );
                assert!(matches!(
                    p.route_finger(
                        next_down,
                        51,
                        true,
                        Contact::Down,
                        next_pt,
                        size,
                        0.0,
                        80,
                        true,
                        false
                    ),
                    FingerOutcome::Pass { .. }
                ));
            } else {
                assert!(matches!(
                    p.route_finger(
                        next_down,
                        51,
                        true,
                        Contact::Down,
                        next_pt,
                        size,
                        0.0,
                        80,
                        true,
                        false
                    ),
                    FingerOutcome::Pass { .. }
                ));
                assert!(
                    p.state.popup.is_none(),
                    "pen_first={pen_first}: first stroke outside must close pop-up"
                );
                assert!(
                    p.route_pen(true, Contact::Down, next_pt, size, 80, false)
                        .is_none()
                );
            }
            actions.clear();
            mobile.touch_sm.finger_down(
                51,
                next_pt[0] / size[0],
                next_pt[1] / size[1],
                80,
                &cfg,
                vp,
                &mut actions,
            );
            mobile.apply_touch_actions(&actions, (1920, 1080), &mut q);
            assert_eq!(
                mouse_packets(&mut q),
                [(mouse_button::LEFT, true)],
                "pen_first={pen_first}: first point of closing stroke must reach PC"
            );
        }

        // Verify all release triggers while holding Alt in the pop-up:
        // finger cancelled, background/Control Center/stream end (cancel), layout changed.
        for trigger in ["cancel_finger", "session_cancel", "layout_change"] {
            let mut shortcuts = Shortcuts::new(
                Panel {
                    placement: Placement::Popup,
                    squeeze: nightjar_policy::shortcut_panel::Pencil::Popup,
                    layouts: Layout::examples(|s| s),
                    ..Panel::default()
                },
                TouchMode::Direct,
            );
            let caps = HostCapabilities {
                app_version: [7, 1, 0, -1],
                ..Default::default()
            };
            let mut q = InputQueue::new(&caps);
            let mut drain = Vec::new();
            q.drain(Instant::now(), false, &mut drain);
            shortcuts.state.pencil(true, Some([0.2, 0.5]), 0);
            shortcuts.grid.arrange(&shortcuts.state, size, viewport);
            let alt_rect = shortcuts
                .grid
                .targets
                .iter()
                .find(|(_, t)| *t == Target::Button(7))
                .unwrap()
                .0;
            let alt_pos = [alt_rect.x + alt_rect.w / 2., alt_rect.y + alt_rect.h / 2.];
            let down = make_finger(
                SDL_EVENT_FINGER_DOWN,
                SDL_TouchID(1),
                1,
                alt_pos[0] / size[0],
                alt_pos[1] / size[1],
                10,
            );
            shortcuts.route_finger(
                down,
                1,
                false,
                Contact::Down,
                alt_pos,
                size,
                10.0,
                10,
                true,
                false,
            );
            shortcuts.flush(&keys, &mouse, &mut q);
            assert_eq!(key_packets(&mut q), [(0xA4, true, modifier::ALT)]);

            match trigger {
                "cancel_finger" => {
                    let cancel = make_finger(
                        SDL_EVENT_FINGER_CANCELED,
                        SDL_TouchID(1),
                        1,
                        alt_pos[0] / size[0],
                        alt_pos[1] / size[1],
                        20,
                    );
                    shortcuts.route_finger(
                        cancel,
                        1,
                        false,
                        Contact::Cancel,
                        alt_pos,
                        size,
                        10.0,
                        20,
                        true,
                        false,
                    );
                }
                "session_cancel" => shortcuts.cancel(),
                "layout_change" => shortcuts.state.select(1),
                _ => unreachable!(),
            }
            shortcuts.flush(&keys, &mouse, &mut q);
            assert_eq!(
                key_packets(&mut q),
                [(0xA4, false, 0)],
                "trigger={trigger}: held Alt must be released"
            );
        }
    }

    #[test]
    fn route_pen_records_last_touch_for_hoverless_popup_until_cleared_by_turn() {
        use nightjar_policy::shortcut_panel::{Layout, Pencil, Placement};

        let size = [1194.0f32, 834.0f32];
        let mut mobile = MobileRuntime::new();
        mobile.shortcuts = Some(Box::new(Shortcuts::new(
            Panel {
                placement: Placement::Popup,
                double_tap: Pencil::Popup,
                squeeze: Pencil::Popup,
                layouts: Layout::examples(|s| s),
                ..Panel::default()
            },
            TouchMode::Direct,
        )));

        // Pen touches down and lifts at [955.2, 667.2] -> [0.8, 0.8].
        let p = mobile.shortcuts.as_mut().unwrap();
        assert!(
            p.route_pen(true, Contact::Down, [955.2, 667.2], size, 1_000, false)
                .is_none()
        );
        assert!(
            p.route_pen(true, Contact::Up, [955.2, 667.2], size, 1_050, false)
                .is_none()
        );

        // Double-tap with hover == None opens at last Pencil touch.
        let (redraw, reset) = mobile.dispatch_pencil_event(true, false, None, 2_000);
        assert!(redraw && reset);
        let popup = mobile.shortcuts.as_ref().unwrap().state.popup.unwrap();
        assert!((popup[0] - 0.8).abs() < 0.001 && (popup[1] - 0.8).abs() < 0.001);

        // Device turns -> clears last pen touch -> squeeze without hover opens in middle.
        mobile.shortcuts.as_mut().unwrap().state.clear_pen_touch();
        mobile.dispatch_pencil_event(true, true, None, 2_500);
        assert_eq!(
            mobile.shortcuts.as_ref().unwrap().state.popup,
            Some([0.5, 0.5])
        );
    }
}
