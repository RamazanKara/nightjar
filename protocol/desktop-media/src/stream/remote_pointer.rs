//! Session-scoped Siri Remote pointer capture and routing.

use super::{Streaming, mouse_mode::PointerMap};
use crate::siri_remote::{self, RemoteCapture, RemoteEvent};
use sdl3_sys::everything::*;
use std::sync::{Arc, Mutex};

type Release = Arc<dyn super::direct_motion::RemoteRelease>;

/// The choice of a stream that reconnects on its own, for the stream that takes over from it:
/// `(host id, app id, on)`.
static CARRIED: Mutex<Option<(u64, i32, bool)>> = Mutex::new(None);

fn carry(host: u64, app: i32, on: bool) {
    *CARRIED.lock().unwrap_or_else(|p| p.into_inner()) = Some((host, app, on));
}
#[derive(Default)]
pub(super) struct RemotePointer {
    on: bool,
    pub(super) suspended: bool,
    capture: Option<RemoteCapture>,
    retry_after: Option<std::time::Instant>,
    contact: siri_remote::Contact,
    steady: siri_remote::Steady,
    release: Option<Release>,
}

impl RemotePointer {
    /// A stream starts with the saved setting; an automatic reconnect of the same game keeps the
    /// stream's own choice. Every start takes the carried choice, so it never reaches another
    /// stream. Only an Apple TV has the pointer, whatever a settings file from elsewhere says.
    pub(super) fn start(apple_tv: bool, saved: bool, host: u64, app: i32, reconnect: bool) -> Self {
        let carried = CARRIED.lock().unwrap_or_else(|p| p.into_inner()).take();
        let carried = carried
            .filter(|&(h, a, _)| reconnect && h == host && a == app)
            .map(|(_, _, on)| on);
        let mut remote = Self::default();
        remote.on = apple_tv && carried.unwrap_or(saved);
        remote
    }

    pub(super) fn close(&mut self) {
        self.close_with_reason("input ownership changed");
    }

    fn close_with_reason(&mut self, reason: &str) {
        if self.capture.take().is_some() {
            eprintln!("nightjar: Siri Remote pointer gate closed: {reason}");
        }
        self.contact = siri_remote::Contact::default();
        self.steady = siri_remote::Steady::default();
        if let Some(release) = self.release.take() {
            eprintln!("nightjar: Siri Remote pointer released Select on gate close");
            release.release(false);
        }
    }

    pub(super) fn held(&self) -> bool {
        self.release.is_some()
    }

    pub(super) fn dispatch(
        &mut self,
        open: bool,
        event: RemoteEvent,
        press: impl FnOnce() -> Release,
    ) -> Dispatch {
        if !open || event == RemoteEvent::Lost {
            self.close_with_reason(if event == RemoteEvent::Lost {
                "remote disconnected"
            } else {
                "input gate blocked"
            });
            return Dispatch::Stop;
        }
        match event {
            RemoteEvent::Move { dx, dy } if dx.is_finite() && dy.is_finite() => {
                Dispatch::Move(dx, dy)
            }
            RemoteEvent::Button { down } if down != self.held() => {
                if down {
                    self.release = Some(press());
                } else if let Some(release) = self.release.take() {
                    release.release(true);
                }
                Dispatch::Button
            }
            _ => Dispatch::Ignore,
        }
    }
}

impl Drop for RemotePointer {
    fn drop(&mut self) {
        self.close_with_reason("stream ended");
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Dispatch {
    Move(f32, f32),
    Button,
    Stop,
    Ignore,
}

struct Gate {
    on: bool,
    captured: bool,
    focused: bool,
    takes_input: bool,
    primary: bool,
    blocked: [bool; 10],
    suspended: bool,
    ending: bool,
}

impl Gate {
    #[cfg(test)]
    fn open(&self) -> bool {
        self.block_reason().is_none()
    }

    fn block_reason(&self) -> Option<&'static str> {
        [
            (!self.on, "pointer switched off"),
            (!self.captured, "stream capture released"),
            (!self.focused, "window lost focus or visibility"),
            (
                !self.takes_input || !self.primary,
                "stream input ownership changed",
            ),
            (self.blocked[0], "Control Center opened"),
            (self.blocked[1], "controller mouse enabled"),
            (self.blocked[2], "curtain opened"),
            (
                self.blocked[3] || self.blocked[4],
                "agent overlay took input",
            ),
            (
                self.blocked[5] || self.blocked[6] || self.blocked[7] || self.blocked[8],
                "local overlay opened",
            ),
            (self.blocked[9], "split-screen input held"),
            (self.suspended, "stream suspended"),
            (self.ending, "stream ending"),
        ]
        .into_iter()
        .find_map(|(blocked, reason)| blocked.then_some(reason))
    }
}

impl Streaming {
    /// Whether to offer Siri Remote pointer mode on this side of the stream.
    pub fn remote_pointer_offered(&self) -> bool {
        cfg!(target_os = "tvos")
            && self.direct_motion.is_primary()
            && self.takes_input()
            && (self.remote_pointer.on || siri_remote::available())
    }

    /// The session choice, including while an overlay temporarily holds input.
    pub fn remote_pointer_on(&self) -> bool {
        self.remote_pointer.on
    }

    /// Keeps this stream's choice for its automatic reconnect.
    pub(super) fn carry_remote_pointer(&self) {
        carry(self.host_id, self.plan.app.id, self.remote_pointer.on);
    }

    /// Enables or disables the remote as a pointer for this stream; the saved setting stays.
    pub fn toggle_remote_pointer(&mut self) {
        if self.remote_pointer.on {
            self.close_remote_pointer();
            self.remote_pointer.on = false;
        } else if self.remote_pointer_offered() {
            self.leave_remote_keys();
            self.remote_pointer.on = true;
            // A field focused before Control Center opened must not bring the
            // full-screen tvOS keyboard back when the menu closes.
            self.text_field.put_away();
            // Enabling the pointer requests capture once the last overlay closes.
            self.overlay_capture.note_explicit_capture(true);
        }
    }

    pub(super) fn remote_pointer_block_reason(
        &self,
        window: *mut SDL_Window,
    ) -> Option<&'static str> {
        Gate {
            on: self.remote_pointer.on,
            captured: self.captured,
            focused: self.focused
                // SAFETY: called on the main thread with the live stream window.
                && unsafe {
                    let flags = SDL_GetWindowFlags(window);
                    flags & SDL_WINDOW_INPUT_FOCUS != 0
                        && flags & (SDL_WINDOW_HIDDEN | SDL_WINDOW_MINIMIZED) == 0
                },
            takes_input: self.takes_input(),
            primary: self.direct_motion.is_primary(),
            blocked: [
                self.menu_visible,
                self.controller_mouse_active,
                self.curtain_down(),
                self.agent_approval_holds_cursor,
                self.agent_banner_pointer_active,
                self.radial_wheel_visible,
                self.virtual_keyboard_visible,
                self.shortcut_sheet.is_some(),
                self.overlay_capture.any_open(),
                self.split_input_held(),
            ],
            suspended: self.remote_pointer.suspended || self.quick_suspend.paused(),
            ending: self.exit.is_some() || self.render_device_lost(),
        }
        .block_reason()
    }

    /// The remote is the PC's mouse no longer, or not now: what it began does nothing later.
    pub(super) fn close_remote_pointer(&mut self) {
        self.remote_pointer.close();
        // In TV remote mode this is called in every pass with a controller as the mouse.
        if self.remote_pointer.on {
            self.remote_keys.start_over();
            self.text_field.forget_chosen();
        }
    }

    pub(super) fn close_remote_pointer_if_blocked(&mut self, window: *mut SDL_Window) {
        if self.remote_pointer.capture.is_some()
            && let Some(reason) = self.remote_pointer_block_reason(window)
        {
            self.remote_pointer.close_with_reason(reason);
        }
    }

    /// Updates the UIKit gate after local input and services physical remote disconnects.
    pub fn service_remote_pointer(
        &mut self,
        window: *mut SDL_Window,
        renderer: *mut SDL_Renderer,
        wake: fn(),
    ) {
        if !self.remote_pointer.on {
            return;
        }
        if let Some(reason) = self.remote_pointer_block_reason(window) {
            self.remote_pointer.close_with_reason(reason);
            self.text_field.forget_chosen();
            return;
        }
        if self
            .remote_pointer
            .capture
            .as_ref()
            .is_some_and(RemoteCapture::disconnected)
        {
            self.apply_remote_pointer(window, renderer, RemoteEvent::Lost);
            return;
        }
        if self.remote_pointer.capture.is_none() {
            let now = std::time::Instant::now();
            if self
                .remote_pointer
                .retry_after
                .is_some_and(|next| now < next)
            {
                return;
            }
            self.remote_pointer.capture = RemoteCapture::arm(wake);
            self.remote_pointer.retry_after = self
                .remote_pointer
                .capture
                .is_none()
                .then(|| now + std::time::Duration::from_millis(250));
            if self.remote_pointer.capture.is_some() {
                eprintln!("nightjar: Siri Remote pointer gate opened: stream captured");
            }
        }
    }

    /// Consumes pointer input before local GUI dispatch, in the original SDL event order.
    pub fn handle_remote_pointer_event(
        &mut self,
        event: &SDL_Event,
        window: *mut SDL_Window,
        renderer: *mut SDL_Renderer,
    ) -> bool {
        if !cfg!(target_os = "tvos") {
            return false;
        }
        let select = siri_remote::pointer_select(event);
        if select {
            self.remote_keys.start_over();
        }
        let Some(capture) = self.remote_pointer.capture.as_ref() else {
            return select;
        };
        let touch = siri_remote::indirect_touch(event);
        let synthetic_mouse = super::input::remote_touch_mouse_event(true, event);
        if !(select || touch || synthetic_mouse) {
            return false;
        }
        if capture.disconnected() {
            self.apply_remote_pointer(window, renderer, RemoteEvent::Lost);
            return true;
        }
        if let Some(reason) = self.remote_pointer_block_reason(window) {
            self.remote_pointer.close_with_reason(reason);
            return select;
        }
        if !synthetic_mouse {
            // Only a new down can claim a contact. UIKit's motion timestamps come from the
            // touch clock, while the patch stamps downs and Select edges at SDL enqueue time.
            // SAFETY: both SDL event variants share the type and timestamp layout.
            let stale = unsafe {
                (select || event.r#type == SDL_EVENT_FINGER_DOWN.0)
                    && event.common.timestamp < capture.opened_at
            };
            if !stale {
                let action = if touch {
                    // SAFETY: indirect_touch checks the SDL event variant.
                    self.remote_pointer.contact.handle(unsafe { event.tfinger })
                } else {
                    siri_remote::select_edge(event)
                };
                let now = std::time::Instant::now();
                if action == Some(RemoteEvent::Button { down: true })
                    && !self.remote_pointer.held()
                    && let Some(back) = self.remote_pointer.steady.back(now)
                {
                    self.apply_remote_pointer(window, renderer, back);
                }
                if let Some(action) = action
                    && let Some(action) = self.remote_pointer.steady.passes(action, now)
                {
                    self.apply_remote_pointer(window, renderer, action);
                }
            }
        }
        true
    }

    /// Where the PC's pointer is, normalized; `None` where neither this side nor the PC says.
    fn remote_pointer_at(
        &self,
        window: *mut SDL_Window,
        renderer: *mut SDL_Renderer,
    ) -> Option<(u16, u16)> {
        if self.absolute
            && !renderer.is_null()
            && let Some((x, y)) = self.direct_motion.tracked_pointer()
        {
            let map = self.pointer_map(window, renderer);
            return Some(super::mouse_mode::sent_norm(map.reference(x, y)));
        }
        let at = self.cursor.host_position.filter(|at| at.visible)?;
        Some((at.x_norm, at.y_norm))
    }

    fn apply_remote_pointer(
        &mut self,
        window: *mut SDL_Window,
        renderer: *mut SDL_Renderer,
        event: RemoteEvent,
    ) {
        // Both callers already checked ownership before routing motion and clicks.
        // Lost always closes the gate, including when a disconnect races suspension.
        let done = self
            .remote_pointer
            .dispatch(true, event, || self.direct_motion.press_remote_left());
        if self.remote_keys.on() {
            match done {
                Dispatch::Button if self.remote_pointer.held() => self.text_field.remote_down(),
                Dispatch::Button => {
                    let at = self.remote_pointer_at(window, renderer);
                    let playing = self.session.input(|q| q.playing(std::time::Instant::now()));
                    self.text_field.remote_up(at, playing);
                }
                Dispatch::Move(dx, dy) => self.text_field.remote_moved(dx, dy),
                Dispatch::Stop => self.text_field.forget_chosen(),
                Dispatch::Ignore => {}
            }
        }
        match done {
            Dispatch::Stop | Dispatch::Button => self.mouse_buttons_changed(window),
            Dispatch::Move(dx, dy) => {
                self.direct_motion.note_human_motion();
                if !self.absolute {
                    self.direct_motion.send(dx, dy, self.settings.mouse_speed);
                } else if self.motion_switches_to_relative(SDL_MouseID(0)) {
                    self.switch_on_motion(window, (dx, dy));
                } else if !renderer.is_null() {
                    let map = self.pointer_map(window, renderer);
                    let at = self.tv_pointer_seed(map);
                    let (x, y) = move_pointer(
                        map,
                        self.confined_rect,
                        at,
                        picture_delta(map, dx, dy),
                        self.settings.mouse_speed,
                    );
                    self.warp_pointer(window, x, y);
                    self.send_absolute_position(map.reference(x, y));
                }
            }
            Dispatch::Ignore => {}
        }
    }
}

// Convert reference counts to picture pixels before move_pointer maps them to
// window points. The same swipe covers the same fraction of a 1080p or 4K desktop.
fn picture_delta(map: PointerMap, dx: f32, dy: f32) -> (f32, f32) {
    (dx * map.rect.2 / 1920.0, dy * map.rect.3 / 1080.0)
}

fn move_pointer(
    map: PointerMap,
    confinement: Option<(i32, i32, i32, i32)>,
    at: (f32, f32),
    delta: (f32, f32),
    speed: u32,
) -> (f32, f32) {
    let scale = super::direct_motion::speed_factor(speed) / map.density.max(0.01);
    let (x, y, w, h) = confinement.map_or_else(
        || {
            let density = map.density.max(0.01);
            let (x, y, w, h) = map.rect;
            (
                x / density,
                y / density,
                (w - 1.0) / density,
                (h - 1.0) / density,
            )
        },
        |(x, y, w, h)| (x as f32, y as f32, (w - 1) as f32, (h - 1) as f32),
    );
    (
        (at.0 + delta.0 * scale).clamp(x, x + w.max(0.0)),
        (at.1 + delta.1 * scale).clamp(y, y + h.max(0.0)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_gate() -> Gate {
        Gate {
            on: true,
            captured: true,
            focused: true,
            takes_input: true,
            primary: true,
            blocked: [false; 10],
            suspended: false,
            ending: false,
        }
    }

    #[test]
    fn remote_pointer_gate_requires_every_condition() {
        assert!(open_gate().open());
        for gate in [
            Gate {
                on: false,
                ..open_gate()
            },
            Gate {
                captured: false,
                ..open_gate()
            },
            Gate {
                focused: false,
                ..open_gate()
            },
            Gate {
                takes_input: false,
                ..open_gate()
            },
            Gate {
                primary: false,
                ..open_gate()
            },
            Gate {
                suspended: true,
                ..open_gate()
            },
            Gate {
                ending: true,
                ..open_gate()
            },
        ] {
            assert!(!gate.open());
        }
        for index in 0..open_gate().blocked.len() {
            let mut gate = open_gate();
            gate.blocked[index] = true;
            assert!(!gate.open());
        }
    }

    #[test]
    fn remote_pointer_loss_keeps_the_switch_for_this_stream_only() {
        let mut remote = RemotePointer {
            on: true,
            suspended: false,
            capture: None,
            retry_after: None,
            contact: siri_remote::Contact::default(),
            steady: siri_remote::Steady::default(),
            release: None,
        };
        assert_eq!(
            remote.dispatch(true, RemoteEvent::Lost, || panic!("Lost cannot press")),
            Dispatch::Stop
        );
        assert!(remote.on);
        assert!(remote.capture.is_none());
        assert!(!RemotePointer::default().on);
    }

    #[test]
    fn remote_pointer_absolute_delta_clamps_to_picture_and_confinement() {
        let map = PointerMap {
            rect: (200.0, 100.0, 1000.0, 800.0),
            flipped: false,
            density: 2.0,
            window: (700.0, 500.0),
            picture: (1920, 1080),
        };
        for density in [1.0, 2.0] {
            let screen = PointerMap {
                rect: (0.0, 0.0, 1920.0 * density, 1080.0 * density),
                density,
                ..map
            };
            let delta = picture_delta(screen, 128.0, 72.0);
            assert_eq!(
                move_pointer(screen, None, (0.0, 0.0), delta, 100),
                (128.0, 72.0)
            );
        }
        let at = move_pointer(map, None, (300.0, 200.0), (12.5, -25.0), 200);
        assert_eq!(
            move_pointer(map, None, (300.0, 200.0), (12.5, -25.0), 100),
            (306.25, 187.5)
        );
        assert_eq!(at, (312.5, 175.0));
        assert_eq!(map.reference(at.0, at.1), (425, 250, 1000, 800));
        assert_eq!(
            move_pointer(map, None, at, (-1000.0, 1000.0), 100),
            (100.0, 449.5)
        );
        assert_eq!(
            move_pointer(map, Some((300, 200, 50, 30)), at, (1000.0, -1000.0), 100),
            (349.0, 200.0)
        );
    }
}

#[cfg(test)]
mod choice_tests {
    use super::*;

    /// One test: the carried choice is one for the whole process.
    #[test]
    fn the_choice_starts_from_the_setting_and_survives_only_its_own_reconnect() {
        let on = |apple_tv, saved, host, app, reconnect| {
            RemotePointer::start(apple_tv, saved, host, app, reconnect).on
        };
        assert!(on(true, true, 7, 3, false));
        assert!(!on(true, false, 7, 3, false));
        assert!(!on(false, true, 7, 3, false), "only an Apple TV");

        // Turned off or on for the stream, its reconnect keeps that, once.
        for chosen in [false, true] {
            carry(7, 3, chosen);
            assert_eq!(on(true, !chosen, 7, 3, true), chosen);
            assert_eq!(on(true, !chosen, 7, 3, true), !chosen, "consumed");

            carry(7, 3, chosen);
            assert_eq!(on(true, !chosen, 8, 3, true), !chosen, "another PC");
            assert_eq!(on(true, !chosen, 7, 3, true), !chosen, "dropped");

            carry(7, 3, chosen);
            assert_eq!(on(true, !chosen, 7, 4, true), !chosen, "another game");

            carry(7, 3, chosen);
            assert_eq!(on(true, !chosen, 7, 3, false), !chosen, "a fresh stream");
            assert_eq!(on(true, !chosen, 7, 3, true), !chosen, "dropped");
        }
    }
}
