//! SDL input handling for the LG webOS app: remote, USB keyboard, mouse, gamepads, stream
//! input mode transitions, and on-screen keyboard text routing.

use std::time::{Duration, Instant};

use egui::{Key, Modifiers, PointerButton, Pos2, vec2};
use nightjar_desktop_config::config::MouseMode;
use nightjar_desktop_config::strings::{tr, trf};
use nightjar_desktop_ui::input_source::InputSource;
use nightjar_desktop_ui::nav_repeat;
use nightjar_desktop_ui::ui::control_center::View;
use nightjar_desktop_ui::ui::players::PlayerAction;
use nightjar_desktop_ui::ui::{Launcher, Screen};
use rubylight_protocol::text_input::NoticeKind;

use crate::input::{self, ButtonSource, Nav, StreamKey};
use crate::logf;
use crate::pads::Action as PadAction;
use crate::sdl::{self, Event as SdlEvent};
use crate::text_follow::Step;
use crate::usb_mouse::UsbMouse;

use super::overlay::MenuPage;
use super::{App, LAUNCHER_AWAKE};

/// Tells the launcher of a controller's button, also of one without a meaning there: while a
/// dropped stream reconnects it is as much the game's as A and B. Returns which way a shoulder
/// button steps.
pub(super) fn launcher_button(launcher: &mut Launcher, button: u8) -> Option<bool> {
    launcher.pad_pressed = true;
    match button {
        sdl::pad::LEFTSHOULDER => Some(false),
        sdl::pad::RIGHTSHOULDER => Some(true),
        _ => None,
    }
}

/// The USB keyboard's printable fallback until SDL supplies its own text.
fn printable(key: &sdl::Key) -> Option<char> {
    if !(0x20..0x7f).contains(&key.keycode) {
        return None;
    }
    let c = char::from(key.keycode as u8);
    Some(if key.modifiers & sdl::KMOD_SHIFT != 0 {
        match c {
            'a'..='z' => c.to_ascii_uppercase(),
            '0' => ')',
            '1' => '!',
            '2' => '@',
            '3' => '#',
            '4' => '$',
            '5' => '%',
            '6' => '^',
            '7' => '&',
            '8' => '*',
            '9' => '(',
            ';' => ':',
            '-' => '_',
            '/' => '?',
            '.' => '>',
            ',' => '<',
            '\'' => '"',
            '[' => '{',
            ']' => '}',
            '\\' => '|',
            '=' => '+',
            '`' => '~',
            _ => c,
        }
    } else {
        c
    })
}

/// Only an input that actually takes control changes which focus cues are shown.
enum LauncherInput {
    Motion,
    Click,
    Key { device: InputSource, down: bool },
    Pad(InputSource),
    Repeat(InputSource),
}

impl LauncherInput {
    /// A physical keyboard can type spaces. Back and OK never act twice on a hold.
    fn key(
        key: &sdl::Key,
        down: bool,
        typing: bool,
        device: &mut InputSource,
    ) -> Option<(Self, Option<Nav>)> {
        let mut nav = input::nav_for_key(key);
        if nav == Some(Nav::Ok) && key.keycode == 0x20 && typing {
            nav = None;
        }
        // An ignored repeat must not claim focus or change the device hints.
        if key.repeat
            && (matches!(nav, Some(Nav::Back | Nav::Ok))
                || (nav.is_none() && printable(key).is_none()))
        {
            return None;
        }
        // The TV's own keyboard may send letters as keys too.
        if down && !typing {
            *device = input::key_device(key, *device);
        }
        Some((
            Self::Key {
                device: *device,
                down,
            },
            nav,
        ))
    }

    fn apply(self, launcher: &mut Launcher) -> Option<InputSource> {
        let source = match self {
            Self::Motion => InputSource::None,
            Self::Click => {
                launcher.clicked = true;
                InputSource::None
            }
            // Letting go of a key held over a click doesn't move the focus.
            Self::Key { down: false, .. } => return None,
            Self::Key { device, down: true } | Self::Pad(device) | Self::Repeat(device) => device,
        };
        launcher.input_source = source;
        // A remote press and a pointer move may arrive before the same draw.
        launcher.clicked &= source == InputSource::None;
        Some(source)
    }
}

impl<'a> App<'a> {
    /// Synchronises SDL's pointer visibility, relative mouse mode, and webOS Meta-key policy
    /// with whether input is currently going to the streamed game (pausing cleanly while the
    /// Control Center, launch curtain, or on-screen keyboard is up, and restoring on stream end
    /// or exit).
    pub(super) fn sync_stream_input_mode(&mut self) {
        let keyboard_up = self.stream_keyboard_up();
        let wanted = StreamInputMode::for_state(
            self.streaming_input() && !keyboard_up,
            self.stream_mouse_mode,
            self.stream_capture_system_keys,
            self.avoid_sdl_cursor_hide,
        );
        self.follow_input(|input, tv| input.want(wanted, tv));
    }

    /// The Elite Series 2 is Nightjar's alone while nothing of the TV needs it: no other app or
    /// page in front, and no on-screen keyboard to type on.
    pub(super) fn sync_pad_grab(&mut self) {
        // Not SDL's text input by itself: that is on from the start, without a keyboard.
        let tv_keyboard = self.keyboard.shown() || self.stream_keyboard_up();
        let ours = !self.background && self.stream_input.focused() && !tv_keyboard;
        let pads = if ours {
            self.pads.doubled_by_tv()
        } else {
            Vec::new()
        };
        self.pad_grab.follow(pads, Instant::now());
    }

    /// Passes a change on to the TV, and lets the held buttons go when the mouse is no longer
    /// captured. Returns whether anything changed.
    fn follow_input(
        &mut self,
        change: impl FnOnce(&mut StreamInput<UsbMouse>, &mut TvInput) -> bool,
    ) -> bool {
        let captured = self.stream_input.mode.takes_usb_mouse();
        let mut tv = TvInput {
            sdl: self.sdl,
            pointer: &mut self.overlay.pointer,
            tx: &self.tx,
            keyboards: &self.usb_keyboards,
        };
        let changed = change(&mut self.stream_input, &mut tv);
        if captured && !self.stream_input.mode.takes_usb_mouse() {
            let ups = input::release_mouse(&mut self.pads.held_mouse_buttons);
            self.with_input(|q| {
                for button in ups {
                    let _ = q.send_mouse_button(button, false);
                }
            });
        }
        changed
    }

    /// The TV sees nothing of this mouse any more, so its pointer stays away once it is hidden.
    pub(super) fn usb_mouse_taken(&mut self) {
        if self.stream_input.mode.takes_usb_mouse() {
            self.overlay.pointer.hide(self.sdl, "usb mouse taken");
        }
    }

    fn egui_key(&mut self, key: Key, pressed: bool, repeat: bool) {
        self.input.push(egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat,
            modifiers: Modifiers::NONE,
        });
        self.dirty = true;
    }

    fn note_input(&mut self, input: LauncherInput) {
        if let Some(source) = input.apply(&mut self.launcher) {
            // Merely moving over the PC list leaves the start to go on to Home.
            self.just_started &= source == InputSource::None;
            self.input_source = source;
        }
    }

    fn pad_input_source(&self, instance_id: i32) -> InputSource {
        let style = self
            .pads
            .brand(instance_id)
            .map(|brand| nightjar_desktop_ui::glyphs::Style::of_brands([brand]))
            .unwrap_or_else(|| nightjar_desktop_ui::glyphs::Style::of(&self.pads_view));
        InputSource::Pad(style)
    }

    /// A controller test runs: what the controllers send is shown and moves nothing.
    pub(super) fn in_controller_test(&self) -> bool {
        !self.streaming() && self.launcher.controllers_captured()
    }

    /// Restores the launcher's global controller settings (undoing any per-PC/per-game override
    /// applied while launching or streaming) and refreshes the UI's controller view.
    pub(super) fn restore_pads(&mut self) {
        self.restore_pad_settings(false);
    }

    pub(super) fn restore_pad_settings(&mut self, reconnecting: bool) {
        self.pads.set_layers(Default::default());
        self.pads.configure(&self.launcher.settings);
        if self.running.is_none() {
            self.pads.line_up(self.sdl, reconnecting);
        }
        self.pads_view = self.pads.view();
    }

    /// Releases every held gamepad button/axis/touch, keyboard key and mouse button on the PC
    /// (when opening the Control Center, ending a stream, or shutting down).
    pub(super) fn release_stream_inputs(&mut self) {
        self.release_shortcut();
        let keys = std::mem::take(&mut self.held_keys);
        if let Some(running) = &self.running {
            let pads = &mut self.pads;
            running.session.input(|q| {
                pads.release(q);
                for vk in keys {
                    let _ = q.send_keyboard(0x8000 | vk, false, 0, 0);
                }
            });
        } else {
            self.pads.held_mouse_buttons.clear();
        }
    }

    /// A navigation press for the interface: through the launcher, which focuses a page's first
    /// item when nothing has focus, as the desktop does for a controller. While the Control Center
    /// is open and nothing holds focus (and no popup is open), recovers focus with Tab.
    fn nav_tap(&mut self, key: Key) {
        let events = if self.streaming() {
            let lost = self.overlay.open
                && matches!(
                    key,
                    Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight | Key::Enter
                )
                && self.egui.memory(|m| m.focused().is_none())
                && !nightjar_desktop_ui::ui::numpad::is_open(&self.egui)
                && !egui::Popup::is_any_open(&self.egui);
            if lost {
                self.overlay.focus_first = true;
                self.egui.request_repaint();
                nightjar_desktop_ui::gui::tap(Key::Tab).to_vec()
            } else {
                nightjar_desktop_ui::gui::tap(key).to_vec()
            }
        } else {
            self.launcher.controller_key(&self.egui, key)
        };
        self.input.extend(events);
        self.dirty = true;
    }

    pub(crate) fn nav_key(nav: Nav) -> Option<Key> {
        Some(match nav {
            Nav::Up => Key::ArrowUp,
            Nav::Down => Key::ArrowDown,
            Nav::Left => Key::ArrowLeft,
            Nav::Right => Key::ArrowRight,
            Nav::Ok => Key::Enter,
            Nav::Back => Key::Escape,
            Nav::Menu => Key::F2,
            Nav::Delete => Key::Backspace,
            Nav::Digit(_) | Nav::Dot => return None,
        })
    }

    pub fn sdl_event(&mut self, e: &SdlEvent) {
        // Still queued when the mouse went back to the TV: its buttons were let go already.
        if e.taken_mouse().is_some() && !self.stream_input.mouse.as_ref().is_some_and(|m| m.sent(e))
        {
            return;
        }
        let changed = self.follow_input(|input, tv| input.event(e, tv));
        let background = background_after(self.background, e);
        if self.background != background {
            self.background = background;
            self.launcher.plugin_background(background);
            super::network_background(background);
            // Parking now also covers a hide and restore in the same event batch.
            // Resuming polling requests one immediate pass over the saved PCs.
            self.sync_host_polling();
            self.hosts.pause_search(background);
            if !background {
                self.sync_model();
            }
        }
        // A change of the mode has hidden it already.
        if !changed && !self.background && self.overlay.pointer.rehide(self.stream_input.mode, e) {
            self.overlay.pointer.hide(self.sdl, "focus is back");
        }
        match e.kind() {
            sdl::USEREVENT => {}
            // It is meant for the TV's page, and would turn the camera behind it.
            sdl::MOUSEMOTION | sdl::MOUSEWHEEL if self.stream_input.covered() => {}
            sdl::QUIT | sdl::APP_TERMINATING => self.quit = true,
            sdl::APP_WILL_ENTER_BACKGROUND | sdl::APP_DID_ENTER_BACKGROUND => {
                self.went_to_background();
            }
            sdl::APP_DID_ENTER_FOREGROUND => {
                self.dirty = true;
                // It may have changed in the TV's settings.
                crate::locale::ask(&self.tx);
                // Re-probe any DualSense that slept while paired in SDL.
                self.pads.reprobe_inactive_dualsense();
            }
            sdl::WINDOWEVENT => match e.window_event() {
                sdl::WINDOWEVENT_HIDDEN | sdl::WINDOWEVENT_MINIMIZED => self.went_to_background(),
                sdl::WINDOWEVENT_CLOSE => self.quit = true,
                sdl::WINDOWEVENT_SIZE_CHANGED => self.dirty = true,
                _ => self.dirty = true,
            },
            sdl::KEYDOWN => {
                self.keyboard.take_pending();
                self.key(true, e.key());
            }
            sdl::KEYUP => self.key(false, e.key()),
            sdl::TEXTINPUT => {
                let key_text = self.keyboard.take_pending();
                self.text_input(e.text(), key_text);
            }
            sdl::MOUSEMOTION => {
                let (x, y, xrel, yrel) = e.motion();
                if self.streaming_input() {
                    if self.stream_mouse_mode != MouseMode::Absolute {
                        let (dx, dy) = self.stream_mouse_speed.scale(xrel, yrel);
                        if dx != 0 || dy != 0 {
                            self.with_input(|q| {
                                let _ = q.send_mouse_move(dx, dy);
                            });
                        }
                    } else {
                        let (cx, cy, cw, ch) = self.pointer_on_picture(x, y);
                        self.with_input(|q| {
                            let _ = q.send_mouse_position(cx, cy, cw, ch);
                        });
                    }
                } else {
                    self.note_input(LauncherInput::Motion);
                    let at = self.point(x, y);
                    self.input.push(egui::Event::PointerMoved(at));
                    self.dirty = true;
                }
            }
            sdl::MOUSEBUTTONDOWN | sdl::MOUSEBUTTONUP => {
                let down = e.kind() == sdl::MOUSEBUTTONDOWN;
                self.just_started &= !down;
                let (b, x, y) = e.mouse_button();
                if self.streaming_input() {
                    if let Some(button) = input::mouse_button_for(b, self.stream_mouse_nav_buttons)
                    {
                        let changed = ButtonSource::Mouse.changed(
                            &mut self.pads.held_mouse_buttons,
                            button,
                            down,
                        );
                        let send_abs = self.stream_mouse_mode == MouseMode::Absolute;
                        let (cx, cy, cw, ch) = self.pointer_on_picture(x, y);
                        self.with_input(|q| {
                            if send_abs {
                                let _ = q.send_mouse_position(cx, cy, cw, ch);
                            }
                            if changed {
                                let _ = q.send_mouse_button(button, down);
                            }
                        });
                    }
                } else {
                    let button = match b {
                        3 => PointerButton::Secondary,
                        2 => PointerButton::Middle,
                        _ => PointerButton::Primary,
                    };
                    let pos = self.point(x, y);
                    if !down {
                        self.keyboard.clicked(pos);
                    } else if !self.streaming() {
                        // The Magic Remote can click without sending motion first.
                        self.note_input(LauncherInput::Click);
                    }
                    self.input.push(egui::Event::PointerButton {
                        pos,
                        button,
                        pressed: down,
                        modifiers: Modifiers::NONE,
                    });
                    self.dirty = true;
                }
            }
            sdl::MOUSEWHEEL => {
                let (x, y) = e.wheel();
                if self.streaming_input() {
                    self.with_input(|q| send_wheel(q, x, y));
                } else {
                    self.input.push(egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Line,
                        delta: vec2(x as f32, y as f32),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Wheel,
                        modifiers: Modifiers::NONE,
                    });
                    self.dirty = true;
                }
            }
            sdl::CONTROLLERDEVICEADDED => {
                if let Some((name, instance_id)) = self.pads.added(self.sdl, e.controller_which()) {
                    if self.running.is_none() {
                        self.pads.line_up(self.sdl, self.connecting.is_some());
                    }
                    if let Some(number) = self.pads.number_of(instance_id) {
                        self.pads.show_number(self.sdl, number);
                    }
                    self.pads_view = self.pads.view();
                    self.controllers_changed();
                    self.toast(trf("Controller connected: {}", &[&name]));
                    if let Some(running) = &self.running {
                        let pads = &mut self.pads;
                        running.session.input(|q| pads.announce(q, instance_id));
                    }
                }
            }
            sdl::CONTROLLERDEVICEREMOVED => {
                let which = e.controller_which();
                self.nav_repeat.remove_pad(which as u32);
                if let Some(running) = &self.running {
                    let pads = &mut self.pads;
                    running.session.input(|q| pads.release_mouse(q, which));
                }
                if let Some(number) = self.pads.removed(self.sdl, which) {
                    if self.running.is_none() {
                        self.pads.line_up(self.sdl, self.connecting.is_some());
                    }
                    self.pads_view = self.pads.view();
                    self.controllers_changed();
                    let text = controller_lost(self.running.is_some() && self.pads.misses_one());
                    self.toast(text.to_owned());
                    if let Some(running) = &self.running {
                        let pads = &self.pads;
                        running.session.input(|q| pads.send_removed(q, number));
                    }
                }
            }
            sdl::CONTROLLERBUTTONDOWN | sdl::CONTROLLERBUTTONUP => {
                let down = e.kind() == sdl::CONTROLLERBUTTONDOWN;
                let which = e.controller_which();
                let button = e.controller_button();
                if self.background {
                    // It plays the app in front: here it would press what nobody sees.
                    self.pads.observe_button(which, button, down);
                    return;
                }
                if down {
                    self.launcher_awake_until = Some(Instant::now() + LAUNCHER_AWAKE);
                }
                if self.running.is_some() && !self.overlay.open && self.curtain_down() {
                    if down {
                        self.note_input(LauncherInput::Pad(self.pad_input_source(which)));
                        let swap = self.pads.swap_face_buttons();
                        let (ok, back) = if swap {
                            (sdl::pad::B, sdl::pad::A)
                        } else {
                            (sdl::pad::A, sdl::pad::B)
                        };
                        if button == ok {
                            if self
                                .overlay
                                .curtain
                                .as_ref()
                                .is_some_and(|c| c.view().dismissible)
                            {
                                self.curtain_show_screen();
                            }
                        } else if button == back || button == sdl::pad::BACK {
                            self.curtain_cancel();
                        }
                    }
                } else if self.streaming_input() {
                    if button == sdl::pad::GUIDE || button == sdl::pad::BACK {
                        self.guide_check_until = Some(Instant::now() + Duration::from_secs(2));
                    }
                    let mut action = None;
                    if let Some(running) = &self.running {
                        let pads = &mut self.pads;
                        action = running
                            .session
                            .input(|q| pads.button(q, which, button, down));
                    }
                    self.pad_action(action);
                } else {
                    // The Controller test page shows what the controller sends.
                    self.pads.observe_button(which, button, down);
                    if !self.streaming()
                        && input::nav_for_button(button, self.launcher.settings.swap_face_buttons)
                            == Some(Nav::Ok)
                        && nightjar_desktop_ui::ui::hold_settings_key(&self.egui, down)
                    {
                        self.egui_key(Key::Enter, down, false);
                        return;
                    }
                    let tuning = self.overlay.open
                        && self.overlay.page == MenuPage::Grid
                        && self.overlay.center.view() == View::Tune;
                    if down && tuning && button == sdl::pad::X {
                        self.note_input(LauncherInput::Pad(self.pad_input_source(which)));
                        self.overlay.center.request_undo();
                    } else if down && !self.in_controller_test() {
                        let step = launcher_button(&mut self.launcher, button);
                        self.note_input(LauncherInput::Pad(self.pad_input_source(which)));
                        if let Some(forward) = step {
                            if self.overlay.open {
                                if self.overlay.page == MenuPage::Grid {
                                    self.overlay.center.request_step(forward);
                                }
                            } else if !self.streaming()
                                && self.connecting.is_none()
                                && self.waking.host().is_none()
                            {
                                if self.launcher.screen == Screen::HdrCalibration {
                                    self.nav(if forward { Key::PageUp } else { Key::PageDown });
                                } else {
                                    let mut commands = Vec::new();
                                    self.launcher.step_destination(
                                        &self.egui,
                                        forward,
                                        &mut commands,
                                    );
                                    for command in commands {
                                        self.command(command);
                                    }
                                }
                            }
                        } else if !self.streaming()
                            && self.launcher.screen == Screen::HdrCalibration
                            && button == sdl::pad::X
                        {
                            self.nav(Key::R);
                        } else {
                            let swap = if self.streaming() {
                                self.pads.swap_face_buttons()
                            } else {
                                self.launcher.settings.swap_face_buttons
                            };
                            if let Some(key) =
                                input::nav_for_button(button, swap).and_then(Self::nav_key)
                            {
                                self.nav(key);
                                self.hold_navigation(which, nav_repeat::Input::Button(button), key);
                            }
                        }
                    }
                    self.dirty = true;
                }
            }
            sdl::CONTROLLERAXISMOTION => {
                let which = e.controller_which();
                let (axis, value) = e.controller_axis();
                if self.background {
                    self.pads.observe_axis(which, axis, value);
                    return;
                }
                if self.streaming_input() {
                    if let Some(running) = &self.running {
                        let pads = &mut self.pads;
                        running.session.input(|q| pads.axis(q, which, axis, value));
                    }
                } else {
                    self.pads.observe_axis(which, axis, value);
                    if self.overlay.open
                        && matches!(
                            axis,
                            sdl::pad::AXIS_TRIGGERLEFT | sdl::pad::AXIS_TRIGGERRIGHT
                        )
                    {
                        let right = axis == sdl::pad::AXIS_TRIGGERRIGHT;
                        if let Some(forward) = self.overlay.triggers.pull(right, value)
                            && self.overlay.page == MenuPage::Grid
                        {
                            self.note_input(LauncherInput::Pad(self.pad_input_source(which)));
                            self.overlay.center.request_step(forward);
                            self.dirty = true;
                        }
                    // Asked during a test too, so that a stick let go in it counts as let go after it.
                    } else if let Some(key) = self
                        .pads
                        .stick_nav(which, axis, value)
                        .and_then(Self::nav_key)
                        && !self.in_controller_test()
                    {
                        self.note_input(LauncherInput::Pad(self.pad_input_source(which)));
                        self.nav(key);
                        let input = nav_repeat::Input::Axis(axis, value > 0);
                        self.hold_navigation(which, input, key);
                    }
                    if self.launcher.screen == Screen::Controllers || self.in_controller_test() {
                        self.dirty = true;
                    }
                }
            }
            sdl::CONTROLLERTOUCHPADDOWN
            | sdl::CONTROLLERTOUCHPADMOTION
            | sdl::CONTROLLERTOUCHPADUP => {
                if self.streaming_input()
                    && let Some(running) = &self.running
                {
                    let pads = &mut self.pads;
                    running.session.input(|q| pads.touchpad(q, e));
                }
            }
            sdl::CONTROLLERSENSORUPDATE => {
                if self.streaming_input()
                    && let Some(running) = &self.running
                {
                    let pads = &mut self.pads;
                    running.session.input(|q| pads.sensor(q, e));
                }
            }
            _ => {}
        }
    }

    /// The connecting screen follows a controller that comes or goes while the game starts.
    fn controllers_changed(&mut self) {
        let misses_one = self.pads.misses_one();
        if let Some(connecting) = self.connecting.as_mut() {
            connecting.view.notice =
                super::command::controller_notice(connecting.wants_controller, misses_one);
        }
    }

    pub(super) fn can_change_players(&self) -> bool {
        self.running.as_ref().is_none_or(|running| {
            nightjar_policy::controller::player_order::can_change(
                running.role != nightjar_policy::http::AppRole::RemoteMonitor,
                self.pads.separate_players(),
                self.running_launch
                    .is_some_and(|spec| spec.intent.join_running),
                running.controllers_only,
            )
        })
    }

    /// The list of players asks for a controller's short rumble, or for its new place.
    pub(super) fn player_action(&mut self, action: PlayerAction) {
        if !self.can_change_players() {
            return;
        }
        match action {
            PlayerAction::Hello(id) => self.pads.say_hello(self.sdl, id),
            PlayerAction::Change(id) => {
                let Some(both) = self.pads.places_to_change(self.sdl, id) else {
                    return;
                };
                let pads = &mut self.pads;
                match &self.running {
                    Some(running) => running.session.input(|q| pads.hand_over(both, q)),
                    None => pads.exchange(both),
                }
                pads.settle(self.sdl, both);
                pads.say_hello(self.sdl, id);
                self.pads_view = self.pads.view();
                self.dirty = true;
            }
        }
    }

    /// What a controller asked for in a stream.
    fn pad_action(&mut self, action: Option<PadAction>) {
        match action {
            Some(PadAction::Menu) => self.open_menu(),
            Some(PadAction::Quit) => self.menu_disconnect(None),
            Some(PadAction::Mouse(on)) => {
                let text = self.pads.mouse_toast(on);
                self.toast(text);
            }
            None => {}
        }
    }

    /// A window position in the interface's points.
    fn point(&self, x: i32, y: i32) -> Pos2 {
        Pos2::new(
            x as f32 * self.points_per_pixel,
            y as f32 * self.points_per_pixel,
        )
    }

    fn pointer_on_picture(&self, x: i32, y: i32) -> (i16, i16, i16, i16) {
        let area = self.running.as_ref().and_then(|r| r.media.video_area());
        on_picture((x, y), self.window, area)
    }

    pub(super) fn with_input(&self, f: impl FnOnce(&mut nightjar_core::input::InputQueue)) {
        if let Some(running) = &self.running {
            running.session.input(f);
        }
    }

    fn key(&mut self, down: bool, key: sdl::Key) {
        if self.running.is_some() && !self.overlay.open && self.curtain_down() {
            if down && !key.repeat {
                match input::nav_for_key(&key) {
                    Some(Nav::Back) => self.curtain_cancel(),
                    Some(Nav::Ok)
                        if self
                            .overlay
                            .curtain
                            .as_ref()
                            .is_some_and(|c| c.view().dismissible) =>
                    {
                        self.curtain_show_screen();
                    }
                    _ => {}
                }
            }
            return;
        }
        if self.streaming_input() {
            let keyboard_up = self.stream_keyboard_up();
            let sends_back = self.stream_capture_system_keys;
            match input::stream_key(&key, down, keyboard_up, sends_back, &mut self.held_keys) {
                StreamKey::Send(vk) => {
                    if down {
                        self.key_device = input::key_device(&key, self.key_device);
                    }
                    let modifiers = input::modifiers(key.modifiers);
                    self.with_input(|q| {
                        let _ = q.send_keyboard(0x8000 | vk, down, modifiers, 0);
                    });
                }
                StreamKey::Mouse(button) => {
                    if ButtonSource::Remote.changed(&mut self.pads.held_mouse_buttons, button, down)
                    {
                        self.with_input(|q| {
                            let _ = q.send_mouse_button(button, down);
                        });
                    }
                }
                StreamKey::CloseKeyboard => self.close_stream_keyboard(),
                StreamKey::OpenMenu => self.open_menu(),
                StreamKey::Nothing => {}
            }
            return;
        }
        let Some((source, nav)) =
            LauncherInput::key(&key, down, self.keyboard.typing(), &mut self.key_device)
        else {
            return;
        };
        self.note_input(source);
        if down
            && !self.streaming()
            && self.launcher.screen == Screen::HdrCalibration
            && let Some((cal_key, shift)) = hdr_calibration_keyboard_key(&key)
        {
            self.input.push(egui::Event::Key {
                key: cal_key,
                physical_key: None,
                pressed: true,
                repeat: key.repeat,
                modifiers: Modifiers {
                    shift,
                    ..Modifiers::NONE
                },
            });
            self.dirty = true;
            return;
        }
        match nav {
            Some(Nav::Digit(d)) => {
                if down {
                    self.key_text(char::from(b'0' + d).to_string());
                }
            }
            Some(Nav::Dot) => {
                if down {
                    self.key_text(".".into());
                }
            }
            Some(nav) => {
                let Some(k) = Self::nav_key(nav) else {
                    return;
                };
                if matches!(nav, Nav::Up | Nav::Down | Nav::Left | Nav::Right) {
                    let _ = self.sdl.hide_pointer();
                    self.keyboard.arrowed();
                }
                if nav == Nav::Ok {
                    // OK on a text field opens the TV's keyboard; its release stays here too.
                    if down && !key.repeat && self.keyboard.open_on_ok(self.sdl) {
                        self.dirty = true;
                        return;
                    }
                    if !down && self.keyboard.take_ok_release() {
                        return;
                    }
                    if !self.streaming()
                        && nightjar_desktop_ui::ui::hold_settings_key(&self.egui, down)
                    {
                        self.egui_key(Key::Enter, down, key.repeat);
                        return;
                    }
                    // Hold OK opens what the coloured keys do, which many remotes no longer have.
                    if down && self.ok_may_hold() {
                        self.held_ok.press(Instant::now());
                        return;
                    }
                    if !down && self.held_ok.release() && !self.streaming() {
                        self.nav(k);
                        return;
                    }
                } else if down {
                    self.held_ok.forget();
                }
                if down {
                    if self.overlay.open && nav == Nav::Back {
                        if !key.repeat {
                            self.menu_back();
                        }
                        return;
                    }
                    if key.repeat {
                        self.egui_key(k, true, true);
                    } else {
                        self.nav(k);
                    }
                }
            }
            None => {
                if down && let Some(c) = printable(&key) {
                    self.key_text(c.to_string());
                }
            }
        }
        self.dirty = true;
    }

    /// Text a key press gives, until SDL's own text for the same press replaces it.
    fn key_text(&mut self, text: String) {
        self.keyboard.key_text(self.input.len());
        self.input.push(egui::Event::Text(text));
    }

    /// Text from the TV's keyboard, or SDL's text for the key press just handled (with the
    /// keyboard layout and Shift applied), which replaces that press's own.
    fn text_input(&mut self, text: String, key_text: Option<usize>) {
        if self.streaming_input() {
            if self.stream_keyboard_up() {
                let text: String = text.chars().filter(|c| !c.is_control()).collect();
                self.with_input(|q| {
                    let _ = q.send_text(&text);
                });
            }
            return;
        }
        if apply_text_input(&mut self.input, text, key_text) {
            self.dirty = true;
        }
    }

    /// Opens the TV's keyboard over the stream, its text typed on the PC.
    pub(super) fn open_stream_keyboard(&mut self) {
        self.close_menu();
        if !self.sdl.has_screen_keyboard() {
            self.toast(tr("This TV has no on-screen keyboard.").to_owned());
            return;
        }
        self.text_follow.opened_by_hand();
        self.show_stream_keyboard();
        self.explain_stream_keyboard();
    }

    fn show_stream_keyboard(&mut self) {
        self.sdl.start_text();
        self.stream_keyboard = true;
        self.sync_stream_input_mode();
    }

    fn explain_stream_keyboard(&mut self) {
        self.keyboard_explained = true;
        self.toast(tr("What you type goes to the PC. BACK closes the keyboard.").to_owned());
    }

    /// A text field on the PC got or lost the focus: the TV's keyboard comes and goes with it.
    pub(super) fn follow_text_field(&mut self, kind: NoticeKind) {
        let mut busy = !self.streaming_input() || self.key_device == InputSource::Keyboard;
        self.with_input(|q| busy |= q.playing(Instant::now()));
        let up = self.stream_keyboard_up();
        let step = self.text_follow.notice(kind, up, busy);
        logf!("text field: {kind:?}, keyboard up {up}, busy {busy}: {step:?}");
        match step {
            Some(Step::Open) => {
                // The keyboard takes the keys from here on, so the PC would never see their release.
                self.release_stream_inputs();
                self.show_stream_keyboard();
                if !self.keyboard_explained {
                    self.explain_stream_keyboard();
                }
            }
            Some(Step::Close) => self.close_stream_keyboard(),
            None => {}
        }
    }

    pub(super) fn close_stream_keyboard(&mut self) {
        if std::mem::take(&mut self.stream_keyboard) {
            self.sdl.stop_text();
            self.sync_stream_input_mode();
        }
    }

    /// Whether the stream's keyboard is still up: the TV can close it on its own (its close key).
    fn stream_keyboard_up(&mut self) -> bool {
        if self.stream_keyboard && !self.sdl.text_active() {
            self.stream_keyboard = false;
        }
        self.stream_keyboard
    }

    /// Whether an OK pressed now waits to see if it is held: a remote's, on something with options
    /// or on the HDR calibration screen (where Hold OK resets the current step).
    fn ok_may_hold(&self) -> bool {
        self.input_source == InputSource::Remote
            && !self.streaming()
            && self.connecting.is_none()
            && (self.launcher.screen == Screen::HdrCalibration
                || nightjar_desktop_ui::ui::focus_has_options(&self.egui))
    }

    /// Opens the options of what has focus once OK was held long enough.
    pub(super) fn hold_ok_tick(&mut self, now: Instant) {
        if self.streaming() || self.connecting.is_some() || self.background {
            self.held_ok.forget();
        } else if self.held_ok.due(now) {
            self.nav(Key::F2);
        }
    }

    fn nav(&mut self, key: Key) {
        if matches!(
            key,
            Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight
        ) {
            self.keyboard.arrowed();
        }
        if self.overlay.open && key == Key::Escape {
            self.menu_back();
            return;
        }
        self.nav_tap(key);
    }

    /// A controller's direction went down in the interface and steps again while held.
    fn hold_navigation(&mut self, instance_id: i32, input: nav_repeat::Input, key: Key) {
        if matches!(
            key,
            Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight
        ) {
            self.nav_repeat
                .hold(instance_id as u32, input, key, Instant::now());
        }
    }

    /// Steps the held directions that are due, as the desktop does. A direction let go of, or
    /// held on into the stream, the controller test or another app, stops.
    pub(super) fn repeat_navigation(&mut self) {
        if self.background
            || (self.running.is_some() && !self.overlay.open)
            || self.in_controller_test()
        {
            self.nav_repeat.clear();
            return;
        }
        let pads = &self.pads;
        let steps = self.nav_repeat.due_with(
            Instant::now(),
            |pad, input| pads.nav_held(pad as i32, input),
            |pad, key| (pad as i32, key),
        );
        for (pad, key) in steps {
            self.note_input(LauncherInput::Repeat(self.pad_input_source(pad)));
            self.nav(key);
        }
    }
}

/// Extra USB-keyboard keys used on `Screen::HdrCalibration` (PageUp/PageDown, R, -, +, =, and
/// Shift+ArrowLeft/ArrowRight) that `Nav` does not map directly.
pub(super) fn hdr_calibration_keyboard_key(key: &sdl::Key) -> Option<(Key, bool)> {
    let shift = key.modifiers & sdl::KMOD_SHIFT != 0;
    match key.scancode {
        75 => Some((Key::PageUp, shift)),
        78 => Some((Key::PageDown, shift)),
        21 => Some((Key::R, shift)),
        45 => Some((Key::Minus, shift)),
        46 => Some((if shift { Key::Plus } else { Key::Equals }, shift)),
        80 if shift => Some((Key::ArrowLeft, true)),
        79 if shift => Some((Key::ArrowRight, true)),
        _ => None,
    }
}

/// What a controller that went says. The `last` one in a stream leaves the player with the remote in
/// a running game, most often for an empty battery.
pub(super) fn controller_lost(last: bool) -> &'static str {
    if last {
        tr(
            "The controller disconnected. Check its battery and switch it on again, or connect another one.",
        )
    } else {
        tr("Controller disconnected")
    }
}

/// Whether another app covers Nightjar once `e` arrived. SDL-webOS reports both ways with window
/// and app events; a key or click only reaches the app in front, so it also ends the background.
pub(crate) fn background_after(background: bool, e: &SdlEvent) -> bool {
    match e.kind() {
        sdl::APP_WILL_ENTER_BACKGROUND | sdl::APP_DID_ENTER_BACKGROUND => true,
        sdl::APP_DID_ENTER_FOREGROUND | sdl::KEYDOWN | sdl::MOUSEBUTTONDOWN => false,
        sdl::WINDOWEVENT => match e.window_event() {
            sdl::WINDOWEVENT_HIDDEN | sdl::WINDOWEVENT_MINIMIZED => true,
            sdl::WINDOWEVENT_SHOWN | sdl::WINDOWEVENT_RESTORED | sdl::WINDOWEVENT_FOCUS_GAINED => {
                false
            }
            _ => background,
        },
        _ => background,
    }
}

/// Whether Nightjar has the TV's focus once `e` arrived. A TV that never says it is back is taken
/// at its keys and clicks, which go to the page in front. Movement doesn't count: the first of a
/// mouse just given back can still arrive here while the TV's page opens.
pub(crate) fn focused_after(focused: bool, e: &SdlEvent) -> bool {
    match e.kind() {
        sdl::KEYDOWN | sdl::APP_DID_ENTER_FOREGROUND => true,
        sdl::MOUSEBUTTONDOWN if e.taken_mouse().is_none() => true,
        sdl::WINDOWEVENT => match e.window_event() {
            sdl::WINDOWEVENT_FOCUS_LOST => false,
            sdl::WINDOWEVENT_SHOWN | sdl::WINDOWEVENT_RESTORED | sdl::WINDOWEVENT_FOCUS_GAINED => {
                true
            }
            _ => focused,
        },
        _ => focused,
    }
}

/// SDL-webOS redraws the cursor on pointer enter and recenters it on relative motion.
/// Its Wayland visibility callback does not forward visibility changes to the app.
/// Never hide on motion: hiding puts the Magic Remote to sleep, and it only wakes by motion
/// (nightjar#491). A USB mouse is kept from the TV instead (`crate::usb_mouse`).
#[derive(Default)]
pub(super) struct PointerHide {
    logged: u32,
    last_logged: Option<Instant>,
}

impl PointerHide {
    fn hide(&mut self, sdl: &sdl::Sdl, why: &str) {
        let result = sdl.hide_pointer();
        if self.logs(Instant::now()) {
            logf!(
                "LG pointer: hide ({why}), sent={result:?}, relative active={:?}",
                sdl.relative_mouse_active(),
            );
        }
    }

    /// The first ten attempts, then one a minute.
    pub(super) fn logs(&mut self, now: Instant) -> bool {
        let due = self.logged < 10
            || self
                .last_logged
                .is_none_or(|last| now.duration_since(last) >= Duration::from_secs(60));
        if due {
            self.logged = self.logged.saturating_add(1);
            self.last_logged = Some(now);
        }
        due
    }

    pub(super) fn rehide(&self, mode: StreamInputMode, event: &SdlEvent) -> bool {
        if !mode.rehide_on_enter() {
            return false;
        }
        match event.kind() {
            sdl::APP_DID_ENTER_FOREGROUND => true,
            sdl::WINDOWEVENT => matches!(
                event.window_event(),
                sdl::WINDOWEVENT_ENTER
                    | sdl::WINDOWEVENT_SHOWN
                    | sdl::WINDOWEVENT_RESTORED
                    | sdl::WINDOWEVENT_FOCUS_GAINED
            ),
            _ => false,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum PointerAction {
    Show(bool),
    Relative(bool),
    Hide,
}

/// SDL pointer, relative-mouse, and Meta-key state applied during streaming input.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct StreamInputMode {
    pub(super) cursor_hidden: bool,
    pub(super) pointer_hidden: bool,
    pub(super) relative_mouse: bool,
    pub(super) capture_meta: bool,
}

impl StreamInputMode {
    pub(super) fn apply_pointer(self, previous: Self, mut apply: impl FnMut(PointerAction)) {
        // Leave relative mode before restoring the normal cursor surface.
        if !self.relative_mouse && previous.relative_mouse {
            apply(PointerAction::Relative(false));
        }
        if self.cursor_hidden != previous.cursor_hidden {
            apply(PointerAction::Show(!self.cursor_hidden));
        }
        if self.relative_mouse && !previous.relative_mouse {
            apply(PointerAction::Relative(true));
        }
        // SDL can warp to the centre and redraw when it changes modes. Hide last.
        if self.needs_pointer_hide(previous) {
            apply(PointerAction::Hide);
        }
    }

    /// On webOS 24+ SDL redraws the normal cursor on mouse focus and mode changes.
    /// Older TVs retain their transparent cursor across those redraws.
    pub(super) fn rehide_on_enter(self) -> bool {
        self.pointer_hidden && !self.cursor_hidden
    }

    /// Where asking the TV to hide its pointer does not last, a captured USB mouse is read
    /// directly. The Desktop pointer needs the TV's pointer for its place.
    pub(super) fn takes_usb_mouse(self) -> bool {
        self.relative_mouse && self.rehide_on_enter()
    }

    pub(super) fn needs_pointer_hide(self, previous: Self) -> bool {
        self.pointer_hidden
            && (!previous.pointer_hidden
                || (!self.cursor_hidden && self.relative_mouse != previous.relative_mouse))
    }

    /// Computes the desired SDL input mode for whether input is actively reaching the stream.
    pub(super) fn for_state(
        active: bool,
        mouse_mode: MouseMode,
        capture_system_keys: bool,
        avoid_sdl_cursor_hide: bool,
    ) -> Self {
        if !active {
            return Self::default();
        }
        Self {
            cursor_hidden: !avoid_sdl_cursor_hide,
            pointer_hidden: true,
            relative_mouse: mouse_mode != MouseMode::Absolute,
            capture_meta: capture_system_keys,
        }
    }
}

/// What [`StreamInput`] sets on the TV.
pub(super) trait StreamInputTarget {
    type Mouse;
    fn pointer(&mut self, mode: StreamInputMode, action: PointerAction);
    fn capture_meta(&mut self, on: bool);
    fn take_mouse(&mut self) -> Option<Self::Mouse>;
}

/// How the stream's input is set now, and whether Nightjar has the TV's focus.
pub(super) struct StreamInput<M> {
    /// What the stream wants while nothing lies over it.
    wanted: StreamInputMode,
    pub(super) mode: StreamInputMode,
    /// The USB mice, held while a stream captures them on webOS 24 and newer.
    pub(super) mouse: Option<M>,
    /// False while a page of the TV (Settings, the Home bar) lies over Nightjar.
    focused: bool,
}

impl<M> Default for StreamInput<M> {
    fn default() -> Self {
        Self {
            wanted: StreamInputMode::default(),
            mode: StreamInputMode::default(),
            mouse: None,
            focused: true,
        }
    }
}

impl<M> StreamInput<M> {
    /// A page of the TV lies over a stream that captures the mouse, and needs mouse and pointer for
    /// itself. The Desktop pointer and older TVs stay as they are.
    pub(super) fn covered(&self) -> bool {
        !self.focused && self.wanted.takes_usb_mouse()
    }

    pub(super) fn focused(&self) -> bool {
        self.focused
    }

    /// Both return whether the mode changed.
    pub(super) fn want(
        &mut self,
        wanted: StreamInputMode,
        tv: &mut impl StreamInputTarget<Mouse = M>,
    ) -> bool {
        self.wanted = wanted;
        self.follow(tv)
    }

    pub(super) fn event(
        &mut self,
        e: &SdlEvent,
        tv: &mut impl StreamInputTarget<Mouse = M>,
    ) -> bool {
        self.focused = focused_after(self.focused, e);
        self.follow(tv)
    }

    fn follow(&mut self, tv: &mut impl StreamInputTarget<Mouse = M>) -> bool {
        let desired = if self.covered() {
            StreamInputMode::default()
        } else {
            self.wanted
        };
        let current = std::mem::replace(&mut self.mode, desired);
        if desired == current {
            return false;
        }
        desired.apply_pointer(current, |action| tv.pointer(desired, action));
        if desired.capture_meta != current.capture_meta {
            tv.capture_meta(desired.capture_meta);
        }
        if !desired.takes_usb_mouse() {
            self.mouse = None;
        } else if self.mouse.is_none() {
            self.mouse = tv.take_mouse();
        }
        true
    }
}

struct TvInput<'a> {
    sdl: &'a sdl::Sdl,
    pointer: &'a mut PointerHide,
    tx: &'a std::sync::mpsc::Sender<super::Event>,
    keyboards: &'a crate::usb_mouse::Keyboards,
}

impl StreamInputTarget for TvInput<'_> {
    type Mouse = UsbMouse;

    fn pointer(&mut self, mode: StreamInputMode, action: PointerAction) {
        match action {
            PointerAction::Show(show) => self.sdl.show_cursor(show),
            PointerAction::Relative(relative) => {
                if relative && !mode.cursor_hidden {
                    self.sdl.hint("SDL_MOUSE_RELATIVE_CURSOR_VISIBLE", "1");
                }
                if !self.sdl.set_relative_mouse_mode(relative) && relative {
                    logf!(
                        "SDL_SetRelativeMouseMode(true) failed: {}",
                        self.sdl.error()
                    );
                }
            }
            PointerAction::Hide => {
                let why = if mode.relative_mouse {
                    "captured mouse"
                } else {
                    "desktop pointer"
                };
                self.pointer.hide(self.sdl, why);
            }
        }
    }

    fn capture_meta(&mut self, on: bool) {
        let on = if on { "true" } else { "false" };
        self.sdl.hint("SDL_WEBOS_ACCESS_POLICY_KEYS_META", on);
    }

    fn take_mouse(&mut self) -> Option<UsbMouse> {
        UsbMouse::take(self.tx.clone(), self.keyboards.clone())
    }
}

/// Sends a mouse wheel's clicks to the PC, up and down and sideways. A host that takes no sideways
/// scrolling refuses that part by itself.
pub(super) fn send_wheel(q: &mut nightjar_core::input::InputQueue, x: i32, y: i32) {
    let clicks = |n: i32| n.clamp(-127, 127) as i8;
    if y != 0 {
        let _ = q.send_scroll(clicks(y));
    }
    if x != 0 {
        let _ = q.send_hscroll(clicks(x));
    }
}

/// Clamps absolute mouse coordinates and reference window dimensions into `i16` range
/// so huge coordinates never wrap negative.
pub(super) fn clamp_abs_mouse(x: i32, y: i32, w: i32, h: i32) -> (i16, i16, i16, i16) {
    (
        x.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
        y.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
        w.clamp(1, i32::from(i16::MAX)) as i16,
        h.clamp(1, i32::from(i16::MAX)) as i16,
    )
}

/// The pointer at `x`, `y` of a `window`, measured against the picture: `area` on the 1080p plane,
/// or the whole window. The sender clamps what falls beside it.
pub(super) fn on_picture(
    (x, y): (i32, i32),
    (w, h): (i32, i32),
    area: Option<(i32, i32, i32, i32)>,
) -> (i16, i16, i16, i16) {
    let (left, top, width, height) = area.unwrap_or((0, 0, 1920, 1080));
    let across = |v: i32| (i64::from(v) * i64::from(w) / 1920) as i32;
    let down = |v: i32| (i64::from(v) * i64::from(h) / 1080) as i32;
    clamp_abs_mouse(x - across(left), y - down(top), across(width), down(height))
}

/// Applies an `SDL_TEXTINPUT` payload into `input`, replacing the pending `KEYDOWN` fallback slot
/// when present.
pub(super) fn apply_text_input(
    input: &mut Vec<egui::Event>,
    text: String,
    key_text: Option<usize>,
) -> bool {
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    if text.is_empty() {
        return false;
    }
    match key_text.and_then(|at| input.get_mut(at)) {
        Some(egui::Event::Text(own)) => *own = text,
        _ => input.push(egui::Event::Text(text)),
    }
    true
}

#[cfg(test)]
mod focus_tests {
    use super::*;
    use nightjar_desktop_ui::ui::safe_area::shows_ring;

    fn launcher() -> Launcher {
        let mut launcher = Launcher::new(
            Default::default(),
            Default::default(),
            Default::default(),
            super::super::Display {
                width: 1920,
                height: 1080,
                refresh_hz: 60.0,
                refresh_reported: true,
            },
        );
        launcher.tv = true;
        launcher
    }

    #[test]
    fn shift_released_after_a_pointer_click_leaves_the_ring_hidden() {
        let mut launcher = launcher();
        let ctx = egui::Context::default();
        let key = sdl::Key {
            scancode: 225,
            keycode: 0x4000_0000 | 225,
            modifiers: sdl::KMOD_SHIFT,
            repeat: false,
        };
        let device = input::key_device(&key, InputSource::Remote);
        assert_eq!(device, InputSource::Keyboard);
        let shift = |down| LauncherInput::Key { device, down };
        shift(true).apply(&mut launcher);
        LauncherInput::Click.apply(&mut launcher);
        launcher.set_pointer_context(&ctx, Default::default());
        assert!(!shows_ring(&ctx));
        let released = shift(false).apply(&mut launcher);
        launcher.set_pointer_context(&ctx, Default::default());
        assert!(!shows_ring(&ctx));
        assert_eq!(launcher.input_source, InputSource::None);
        assert_eq!(released, None);
    }

    #[test]
    fn a_held_direction_restores_the_ring_when_it_steps_after_a_click() {
        let mut launcher = launcher();
        let ctx = egui::Context::default();
        let mut repeat = nav_repeat::NavRepeat::default();
        let now = Instant::now();
        let pad = InputSource::Pad(nightjar_desktop_ui::glyphs::Style::Xbox);
        LauncherInput::Pad(pad).apply(&mut launcher);
        repeat.hold(7, nav_repeat::Input::Button(12), Key::ArrowDown, now);
        LauncherInput::Click.apply(&mut launcher);
        launcher.set_pointer_context(&ctx, Default::default());
        assert!(!shows_ring(&ctx));
        let due = repeat.due_with(
            now + Duration::from_millis(401),
            |_, _| true,
            |id, key| (id, key),
        );
        assert_eq!(due, [(7, Key::ArrowDown)]);
        LauncherInput::Repeat(pad).apply(&mut launcher);
        LauncherInput::Motion.apply(&mut launcher);
        launcher.set_pointer_context(&ctx, Default::default());
        assert!(shows_ring(&ctx));
    }
    #[test]
    fn discarded_repeats_leave_the_pointer_or_controller_in_charge() {
        let mut launcher = launcher();
        let ctx = egui::Context::default();
        for (scancode, keycode, typing) in [
            (41, 27, false),
            (40, 13, false),
            (40, 13, true),
            (44, 32, false),
            (43, 9, false), // Tab
            (43, 9, true),
            (225, 0x4000_0000 | 225, false), // Shift
            (69, 0x4000_0000 | 69, false),   // F12
            (0, 0, true),
        ] {
            let key = sdl::Key {
                scancode,
                keycode,
                modifiers: 0,
                repeat: true,
            };
            LauncherInput::Click.apply(&mut launcher);
            let dispatch = |launcher: &mut Launcher| {
                let mut device = InputSource::Remote;
                if let Some((event, _)) = LauncherInput::key(&key, true, typing, &mut device) {
                    event.apply(launcher);
                }
                assert_eq!(device, InputSource::Remote);
            };
            dispatch(&mut launcher);
            launcher.set_pointer_context(&ctx, Default::default());
            assert!(!shows_ring(&ctx), "{key:?}");
            let pad = InputSource::Pad(nightjar_desktop_ui::glyphs::Style::Xbox);
            LauncherInput::Pad(pad).apply(&mut launcher);
            dispatch(&mut launcher);
            assert_eq!(launcher.input_source, pad);
        }
    }

    #[test]
    fn printable_repeats_reach_the_text_field() {
        let mut device = InputSource::Keyboard;
        for (scancode, keycode, expected) in [(4, 97, 'A'), (44, 32, ' '), (45, 45, '_')] {
            let key = sdl::Key {
                scancode,
                keycode,
                modifiers: sdl::KMOD_SHIFT,
                repeat: true,
            };
            let (event, nav) = LauncherInput::key(&key, true, true, &mut device).unwrap();
            assert_eq!(nav, None);
            assert_eq!(printable(&key), Some(expected));
            assert_eq!(event.apply(&mut launcher()), Some(InputSource::Keyboard));
        }
    }

    #[test]
    fn printable_maps_shifted_ascii_punctuation_and_digits_for_urls() {
        let cases = [
            (';', ':'),
            ('-', '_'),
            ('/', '?'),
            ('.', '>'),
            (',', '<'),
            ('\'', '"'),
            ('[', '{'),
            (']', '}'),
            ('\\', '|'),
            ('=', '+'),
            ('`', '~'),
            ('0', ')'),
            ('1', '!'),
            ('2', '@'),
            ('3', '#'),
            ('4', '$'),
            ('5', '%'),
            ('6', '^'),
            ('7', '&'),
            ('8', '*'),
            ('9', '('),
            ('a', 'A'),
            (' ', ' '),
        ];
        for (raw, shifted) in cases {
            let unshifted_key = sdl::Key {
                scancode: 0,
                keycode: i32::from(raw as u8),
                modifiers: 0,
                repeat: false,
            };
            assert_eq!(printable(&unshifted_key), Some(raw), "unshifted {raw:?}");
            let shifted_key = sdl::Key {
                modifiers: sdl::KMOD_SHIFT,
                ..unshifted_key
            };
            assert_eq!(printable(&shifted_key), Some(shifted), "shifted {raw:?}");
        }
    }

    #[test]
    fn held_space_still_types_and_arrows_still_repeat() {
        let mut device = InputSource::Keyboard;
        let space = sdl::Key {
            scancode: 44,
            keycode: 32,
            modifiers: 0,
            repeat: true,
        };
        let arrow = sdl::Key {
            scancode: 81,
            keycode: 0x4000_0000 | 81,
            ..space
        };
        assert_eq!(
            LauncherInput::key(&space, true, true, &mut device)
                .unwrap()
                .1,
            None
        );
        assert_eq!(
            LauncherInput::key(&arrow, true, false, &mut device)
                .unwrap()
                .1,
            Some(Nav::Down)
        );
        let release = sdl::Key {
            scancode: 40,
            keycode: 13,
            repeat: false,
            ..space
        };
        assert_eq!(
            LauncherInput::key(&release, false, false, &mut device)
                .unwrap()
                .1,
            Some(Nav::Ok)
        );
    }

    #[test]
    fn held_directions_keep_each_controllers_hints_across_a_keyboard_press() {
        use nightjar_desktop_config::pads_view::PadBrand;
        use nightjar_desktop_ui::glyphs::Style;
        let mut launcher = launcher();
        let mut repeat = nav_repeat::NavRepeat::default();
        let now = Instant::now();
        let brands = [PadBrand::Xbox, PadBrand::Nintendo];
        let aggregate = Style::of_brands(brands);
        let source = |id: u32| InputSource::Pad(Style::of_brands([brands[id as usize]]));
        assert_ne!(InputSource::Pad(aggregate), source(0));
        repeat.hold(0, nav_repeat::Input::Button(12), Key::ArrowDown, now);
        repeat.hold(1, nav_repeat::Input::Button(14), Key::ArrowRight, now);
        LauncherInput::Key {
            device: InputSource::Keyboard,
            down: true,
        }
        .apply(&mut launcher);
        let steps = repeat.due_with(
            now + Duration::from_millis(401),
            |_, _| true,
            |id, key| (source(id), key),
        );
        assert_eq!(
            steps,
            [(source(0), Key::ArrowDown), (source(1), Key::ArrowRight)]
        );
        for (pad, _) in steps {
            LauncherInput::Repeat(pad).apply(&mut launcher);
            LauncherInput::Key {
                device: InputSource::Keyboard,
                down: false,
            }
            .apply(&mut launcher);
            assert_eq!(launcher.input_source, pad);
        }
    }
}
