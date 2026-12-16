//! Active stream session lifecycle, Control Center action dispatch, launch curtain dismissal,
//! host audio/guest helpers, bitrate changes, shortcuts, and server commands.

use std::time::Instant;

use nightjar_core::control::ClientMessage;
use nightjar_desktop_ui::session_page::HostExit;
use nightjar_desktop_ui::stream_menu::{self, Chosen, Leave};
use nightjar_policy::http::Feature;

use crate::logf;
use crate::stream::{self, LaunchIntent};

use super::overlay::MenuPage;
use super::{App, Event, send_event};

impl<'a> App<'a> {
    /// The curtain's Show PC screen: it lifts here, and a host that lifts its own is told.
    pub(super) fn curtain_show_screen(&mut self) {
        let tell = self.overlay.curtain_native;
        let Some(c) = self.overlay.curtain.as_mut() else {
            return;
        };
        let tell = tell && c.host_dismissible();
        if c.dismiss().is_none() {
            return;
        }
        if tell && let Some(running) = &self.running {
            let client = running.client.detached();
            std::thread::spawn(move || {
                if let Err(e) = client.dismiss_launch_curtain() {
                    logf!("launch curtain: the PC did not take Show PC screen: {e}");
                }
            });
        }
        self.sync_stream_input_mode();
        self.dirty = true;
    }

    /// The curtain's Cancel: the start ends, the game keeps what the PC made of it.
    pub(super) fn curtain_cancel(&mut self) {
        self.overlay.curtain = None;
        self.end_stream(false, None);
    }

    pub(super) fn open_menu(&mut self) {
        if self.running.is_none() {
            return;
        }
        // Prime trigger hysteresis before `release_stream_inputs` zeroes raw axes.
        self.overlay.triggers.prime(self.pads.triggers_held());
        self.release_stream_inputs();
        self.close_stream_keyboard();
        self.overlay.open = true;
        self.overlay.page = MenuPage::Grid;
        self.overlay.focus_first = true;
        self.sync_stream_input_mode();
        self.dirty = true;
        self.refresh_host_audio();
    }

    /// Whether this stream's PC answers the native API (night mode, headphone surround).
    fn stream_native(&self) -> Option<(u64, String)> {
        let running = self.running.as_ref()?;
        let id = self.id_of(&running.uuid)?;
        let host = self.model.get(id)?;
        host.info
            .as_ref()
            .is_some_and(|i| i.capabilities.has(Feature::NativeApi))
            .then(|| (running.session_id, running.uuid.clone()))
    }

    /// Reads the PC's sound switches as the stream controls open, on a worker.
    fn refresh_host_audio(&mut self) {
        if !self.overlay.host_audio.wants_read() {
            return;
        }
        let Some((session_id, uuid)) = self.stream_native() else {
            return;
        };
        let Ok(client) = self.hosts.client(&uuid) else {
            return;
        };
        let offered = self.overlay.host_audio.offered();
        self.overlay.host_audio.busy = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            send_event(
                &tx,
                Event::HostAudio {
                    session_id,
                    answer: crate::extras::read_host_audio(&client, offered),
                },
            );
        });
    }

    /// Reads who plays along when due, on a worker.
    pub(super) fn poll_guests(&mut self) {
        let Some((session_id, uuid)) = self.stream_native() else {
            return;
        };
        if !self.overlay.guests.start_read(Instant::now()) {
            return;
        }
        let client = match self.hosts.client(&uuid) {
            Ok(client) => client,
            Err(_) => return self.overlay.guests.read_failed(),
        };
        let offered = self.overlay.guests.offered();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            crate::guests::read(&client, offered, |answer| {
                send_event(&tx, Event::Guests { session_id, answer });
            });
        });
    }

    /// Sends one guest action, or keeps it until the read or action out answers.
    pub(super) fn guest_action(&mut self, action: nightjar_core::http::GuestAction) {
        let Some((session_id, uuid)) = self.stream_native() else {
            return;
        };
        let Some(action) = self.overlay.guests.queue(action) else {
            return;
        };
        let client = self.hosts.client(&uuid);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let answer = match client {
                Ok(client) => crate::guests::act(&client, &action),
                Err(e) => crate::guests::GuestsAnswer::Changed(Err(e)),
            };
            send_event(&tx, Event::Guests { session_id, answer });
        });
    }

    /// Makes an invite to play over the internet with the PC's default permission.
    pub(super) fn create_invite(&mut self) {
        let Some((session_id, uuid)) = self.stream_native() else {
            return;
        };
        self.overlay.guests.invite = crate::guests::Invite::Making;
        let client = self.hosts.client(&uuid);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let answer = match client {
                Ok(client) => crate::guests::make_invite(&client),
                Err(e) => crate::guests::GuestsAnswer::Invite(Err(e)),
            };
            send_event(&tx, Event::Guests { session_id, answer });
        });
    }

    /// Turns one of the PC's sound switches on or off; its answer sets what the menu shows.
    pub(super) fn set_host_audio(&mut self, id: &'static str, on: bool) {
        if self.overlay.host_audio.busy {
            return;
        }
        let Some((session_id, uuid)) = self.stream_native() else {
            return;
        };
        let client = match self.hosts.client(&uuid) {
            Ok(client) => client,
            Err(e) => return self.toast(format!("Could not change the PC’s audio: {e}")),
        };
        self.overlay.host_audio.busy = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            send_event(
                &tx,
                Event::HostAudio {
                    session_id,
                    answer: crate::extras::write_host_audio(&client, id, on),
                },
            );
        });
    }

    pub(super) fn close_menu(&mut self) {
        self.overlay.open = false;
        self.overlay.center.closed();
        self.overlay.page = MenuPage::Grid;
        self.overlay.menu_focus = None;
        self.sync_stream_input_mode();
        self.dirty = true;
    }

    pub(super) fn menu_back(&mut self) {
        if self.overlay.page == MenuPage::Grid {
            self.close_menu();
        } else if self.overlay.page == MenuPage::Editor {
            self.overlay.page = MenuPage::Shortcuts;
            self.overlay.focus_first = true;
        } else {
            self.overlay.page = MenuPage::Grid;
            self.overlay.focus_first = true;
        }
        self.dirty = true;
    }

    /// Ends the stream; `quit` also closes the game. `message` explains why, if it wasn't asked.
    pub(super) fn end_stream(&mut self, quit: bool, message: Option<String>) {
        if self.running.is_none() {
            return;
        }
        self.release_stream_inputs();
        let Some(running) = self.running.take() else {
            return;
        };
        self.close_stream_keyboard();
        nightjar_desktop_ui::theme::set_over_video(&self.egui, false);
        self.guide_check_until = None;
        self.close_menu();
        self.sync_stream_input_mode();
        self.overlay.sample = None;
        self.overlay.poor = false;
        self.pads.stop_motion(self.sdl);
        self.restore_pads();
        let uuid = running.uuid.clone();
        let quit = if quit {
            match self.hosts.client(&uuid) {
                Ok(client) => {
                    self.toast("Closing the game on the PC…".to_owned());
                    Some((client, self.tx.clone(), uuid.clone()))
                }
                Err(e) => {
                    // No client to ask the PC with: say so instead of ending the stream
                    // and leaving the game open in silence.
                    self.launcher.message("The game was not closed", e);
                    None
                }
            }
        } else {
            None
        };
        let quitting = quit.is_some();
        stream::stop(running, quit);
        if let Some(message) = message {
            self.launcher.message("Stream ended", message);
        }
        // When quitting, the app list is refreshed by the `Event::Quit` answer once the
        // PC has actually closed the game; refreshing here would read the list while the
        // game is still closing and show it as running again.
        if !quitting && let Some(id) = self.id_of(&uuid) {
            self.hosts.refresh(&uuid);
            self.load_apps(id);
        }
        self.dirty = true;
    }

    pub(super) fn reconnect(&mut self) {
        let launch = self.running_launch;
        self.end_stream(false, None);
        if let Some(spec) = launch {
            self.launch(
                spec.host,
                spec.app,
                LaunchIntent {
                    resume_only: true,
                    ..Default::default()
                },
            );
        }
    }

    pub(super) fn went_to_background(&mut self) {
        if self.launcher.settings_dirty {
            let _ = self.store.save_settings(&self.launcher.settings);
            self.launcher.settings_dirty = false;
        }
        if self.running.is_some() {
            logf!("went to the background: stopping the stream, the game keeps running");
            self.end_stream(
                false,
                Some("The stream stopped when Nightjar went to the background. The game is still running on the PC: choose it to continue.".into()),
            );
        }
        if let Some(connecting) = self.connecting.take() {
            connecting.interrupt.interrupt();
            self.restore_pads();
        }
    }

    pub(super) fn menu_chosen(&mut self, chosen: Chosen) {
        match chosen {
            Chosen::Tile("keyboard") => self.open_stream_keyboard(),
            Chosen::Tile("overlay") => {
                self.launcher.settings.overlay = !self.launcher.settings.overlay;
                let _ = self.store.save_settings(&self.launcher.settings);
            }
            Chosen::Tile("reconnect") => self.reconnect(),
            Chosen::Tile(id) if crate::extras::QuickSuspend::is_tile(id) => {
                let op = crate::extras::QuickSuspend::op_for(id);
                let request = self.overlay.suspend.request(op);
                self.send_control(ClientMessage::QuickSuspend(request));
                self.close_menu();
            }
            Chosen::Tile("save_clip") => {
                let request = self.overlay.replay.request(rubylight_protocol::stream_dvr::Op::SaveClip);
                self.send_control(ClientMessage::StreamDvr(request));
                self.toast("Saving the last moments as a clip on the PC…".to_owned());
            }
            Chosen::Tile("record") => {
                let op = if self.overlay.replay.recording() {
                    rubylight_protocol::stream_dvr::Op::StopRecord
                } else {
                    rubylight_protocol::stream_dvr::Op::StartRecord
                };
                let request = self.overlay.replay.request(op);
                self.send_control(ClientMessage::StreamDvr(request));
            }
            Chosen::Tile("controller_mouse") => {
                let mut on = false;
                if let Some(running) = &self.running {
                    let pads = &mut self.pads;
                    running.session.input(|q| on = pads.toggle_mouse(q));
                }
                self.close_menu();
                let text = self.pads.mouse_toast(on);
                self.toast(text);
            }
            Chosen::Tile("shortcuts") => {
                self.overlay.page = MenuPage::Shortcuts;
                self.overlay.focus_first = true;
            }
            Chosen::Tile("server_commands") => {
                self.overlay.page = MenuPage::Commands;
                self.overlay.focus_first = true;
            }
            Chosen::Tile("disconnect") => self.end_stream(false, None),
            Chosen::Tile("picture") => {
                self.toast("Picture: the TV’s settings key opens its picture settings.".to_owned())
            }
            Chosen::Tile(id) => {
                if let Some(exit) = [HostExit::End, HostExit::CloseGame, HostExit::QuitApp]
                    .into_iter()
                    .find(|exit| stream_menu::exit_id(*exit) == id)
                {
                    self.overlay.page = MenuPage::Confirm(exit);
                    self.overlay.focus_first = true;
                } else {
                    self.unavailable();
                }
            }
            Chosen::Shortcut(index) => {
                if let Some(keys) = self.launcher.shortcuts.data.get(index).map(|s| s.keys.clone()) {
                    self.close_menu();
                    self.send_shortcut(&keys);
                }
            }
            Chosen::Add => {
                self.overlay.draft = stream_menu::Draft::default();
                self.overlay.page = MenuPage::Editor;
                self.overlay.focus_first = true;
            }
        }
    }

    pub(super) fn menu_leave(&mut self, leave: Leave) {
        match leave {
            Leave::Close => self.close_menu(),
            Leave::Disconnect => self.end_stream(false, None),
            Leave::Exit(exit) => {
                self.overlay.page = MenuPage::Confirm(exit);
                self.overlay.focus_first = true;
            }
        }
    }

    pub(super) fn menu_confirmed(&mut self, exit: HostExit, yes: bool) {
        if !yes {
            self.overlay.page = MenuPage::Grid;
            self.overlay.focus_first = true;
            return;
        }
        match exit {
            HostExit::End => self.session_action(rubylight_native_api::session::ActionId::End),
            HostExit::CloseGame => {
                self.session_action(rubylight_native_api::session::ActionId::CloseGame)
            }
            HostExit::QuitApp => self.end_stream(true, None),
        }
    }

    /// Asks the PC for another bitrate mid-stream; its answer comes back as `Event::Bitrate`.
    pub(super) fn set_bitrate(&mut self, kbps: u32) {
        let Some(running) = &self.running else {
            return;
        };
        let session_id = running.session_id;
        self.overlay.bitrate_busy = true;
        let client = running.client.detached();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = client.set_bitrate(kbps).map_err(|e| e.to_string());
            send_event(&tx, Event::Bitrate { session_id, result });
        });
    }

    /// Presses a saved shortcut's keys on the PC; they are let go of a moment later (`pump`).
    pub(super) fn send_shortcut(&mut self, names: &[String]) {
        let Some(codes) = names
            .iter()
            .map(|name| nightjar_policy::shortcuts::key_code(name))
            .collect::<Option<Vec<u16>>>()
        else {
            self.toast("This shortcut has a key the TV cannot send.".to_owned());
            return;
        };
        let mut codes = codes;
        // Modifiers first, as a hand presses them.
        codes.sort_by_key(|code| key_modifier(*code) == 0);
        let mut held = 0u8;
        self.with_input(|q| {
            for code in &codes {
                held |= key_modifier(*code);
                let _ = q.send_keyboard(0x8000 | code, true, held, 0);
            }
        });
        self.overlay.shortcut_held = Some((codes, Instant::now()));
    }

    pub(super) fn release_shortcut(&mut self) {
        let Some((codes, _)) = self.overlay.shortcut_held.take() else {
            return;
        };
        self.with_input(|q| {
            let mut held = codes.iter().fold(0, |m, c| m | key_modifier(*c));
            for code in codes.iter().rev() {
                held &= !key_modifier(*code);
                let _ = q.send_keyboard(0x8000 | code, false, held, 0);
            }
        });
    }

    /// The ways out that end the PC's session or game: a native host's End session and Close
    /// game as its session allows them (`session_page::actions`), else the classic Quit game.
    pub(super) fn exits(&self) -> Vec<HostExit> {
        let host = self.running_launch.and_then(|spec| self.model.get(spec.host));
        match host {
            Some(h) if h.native_api() => {
                let hints = h.native.session_hints();
                let exits: Vec<HostExit> = nightjar_desktop_ui::session_page::actions(
                    hints.launch,
                    hints.host_control,
                    h.native.session.as_ref(),
                )
                .into_iter()
                .filter(|entry| entry.blocked.is_none())
                .map(|entry| entry.exit)
                .collect();
                if exits.is_empty() { vec![HostExit::QuitApp] } else { exits }
            }
            _ => vec![HostExit::QuitApp],
        }
    }

    /// A native session action (End session, Close game) on a worker, registered under
    /// [`stream::spawn_host_teardown`] before ending the stream so relaunch/shutdown wait for it.
    fn session_action(&mut self, action: rubylight_native_api::session::ActionId) {
        let Some(running) = &self.running else {
            return;
        };
        let client = running.client.detached();
        let uuid = running.uuid.clone();
        let tx = self.tx.clone();
        stream::spawn_host_teardown(move || {
            if let Err(e) = client.session_action(action) {
                logf!("session action {action:?}: {e}");
                send_event(&tx, Event::Toast(format!("The PC refused: {e}")));
            }
            send_event(&tx, Event::RefreshHost { uuid });
        });
        self.end_stream(false, None);
    }

    /// A control message to the PC, with a line on screen when it could not go.
    fn send_control(&mut self, message: ClientMessage) {
        let Some(running) = &self.running else {
            return;
        };
        if let Err(e) = running.session.send(message) {
            self.toast(format!("The PC could not be asked: {e}"));
        }
    }

    pub(super) fn run_command(&mut self, index: usize) {
        let Some(running) = &self.running else {
            return;
        };
        let Some(payload) = server_command_payload(index, running.one_byte_commands) else {
            self.toast("Could not send the command: command index out of range.".to_owned());
            return;
        };
        let sent = running
            .session
            .send(nightjar_core::control::ClientMessage::ServerCommand(payload));
        let name = running.server_commands.get(index).cloned().unwrap_or_default();
        self.toast(match sent {
            Ok(()) => format!("Sent ‘{name}’ to the PC."),
            Err(e) => format!("Could not send the command: {e}"),
        });
    }
}

/// Onboarding toast text when a stream starts, naming the real Control Center chord
/// (`Start + Back`, matching `shortcuts::stream_controls_mask()`) rather than the Quit chord.
pub(super) fn stream_controls_hint(pad_count: usize, capture_system_keys: bool) -> &'static str {
    match (pad_count > 0, capture_system_keys) {
        (false, true) => "Hold BACK on the remote, or Ctrl+Alt+Shift+Tab, opens the Control Center.",
        (true, true) => {
            "Hold BACK on the remote, or Start + Back on the controller, opens the Control Center."
        }
        (false, false) => "BACK on the remote opens the Control Center.",
        (true, false) => {
            "BACK on the remote, or Start + Back on the controller, opens the Control Center."
        }
    }
}

/// The modifier mask a Windows virtual key holds down (`modifier::*`), 0 for any other key.
fn key_modifier(code: u16) -> u8 {
    use nightjar_core::input::packets::modifier;
    match code {
        0x10 | 0xA0 | 0xA1 => modifier::SHIFT,
        0x11 | 0xA2 | 0xA3 => modifier::CTRL,
        0x12 | 0xA4 | 0xA5 => modifier::ALT,
        0x5B | 0x5C => modifier::META,
        _ => 0,
    }
}

pub(super) fn server_command_payload(index: usize, one_byte: bool) -> Option<Vec<u8>> {
    let cmd = u8::try_from(index).ok()?;
    Some(if one_byte {
        vec![cmd]
    } else {
        vec![cmd, 0, 0, 0]
    })
}
