//! Active stream session lifecycle, Control Center action dispatch, launch curtain dismissal,
//! host audio/guest helpers, bitrate changes, shortcuts, and server commands.

use std::time::Instant;

use nightjar_core::control::ClientMessage;
use nightjar_core::input::{InputError, shortcuts::Playback};
use nightjar_desktop_config::strings::{tr, trf};
use nightjar_desktop_ui::input_source::InputSource;
use nightjar_desktop_ui::session_page::HostExit;
use nightjar_desktop_ui::stream_menu::{self, Chosen, Leave};
use nightjar_desktop_ui::ui::{ConnectingView, Dialog, Failure, settings_line};
use nightjar_policy::http::{AppRole, Feature};
use nightjar_policy::launch::Leaving;
use nightjar_policy::shortcuts::Shortcut;
use rubylight_native_api::session::ActionId;

use crate::logf;
use crate::stream;

use super::command::Recovery;
use super::overlay::{DECODER_BUSY, MenuPage};
use super::{App, Event, LaunchSpec, send_event};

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
        self.release_curtain_art();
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
        self.release_curtain_art();
        self.cancel_start();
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
        self.pads.keep_rumbling(self.sdl, Instant::now(), true);
        if !self.launcher.settings.control_center_opened {
            self.launcher.settings.control_center_opened = true;
            let _ = self.store.save_settings(&self.launcher.settings);
        }
        self.overlay.page = MenuPage::Grid;
        self.overlay.focus_first = true;
        self.sync_stream_input_mode();
        self.dirty = true;
        self.refresh_host_audio();
        self.ask_frame_generation(None);
    }

    /// Reads the generated frames of the running game as the stream controls open, or changes
    /// them; `poll_frame_generation` hears the answer.
    pub(super) fn ask_frame_generation(
        &mut self,
        request: Option<nightjar_core::http::native_api::frame_generation::FrameGenerationRequest>,
    ) {
        let Some(running) = self
            .running
            .as_ref()
            .filter(|running| running.role == AppRole::Stream)
        else {
            return;
        };
        let offered = self
            .id_of(&running.uuid)
            .and_then(|id| self.model.get(id)?.info.as_ref())
            .is_some_and(|info| info.capabilities.has(Feature::FrameGeneration));
        if !offered {
            return;
        }
        let client = running.client.detached();
        let ask = Box::new(move |request: Option<_>| {
            match request {
                Some(request) => client.set_frame_generation(&request),
                None => client.frame_generation(),
            }
            .map_err(|e| crate::power::native_error(&e))
        });
        let wake = std::sync::Arc::new(crate::sdl::wake);
        match request {
            Some(request) => self.overlay.frame_generation.change(request, ask, wake),
            None => self.overlay.frame_generation.refresh(ask, wake),
        }
    }

    pub(super) fn poll_frame_generation(&mut self) {
        let Some(toast) = self.overlay.frame_generation.poll() else {
            return;
        };
        if let Some(text) = toast {
            self.toast(text);
        }
        if self.overlay.open {
            self.dirty = true;
        }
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
        let tx = self.tx.clone();
        let guests = &mut self.overlay.guests;
        if !guests.reader.request(
            guests.offered().is_none(),
            || self.hosts.client(&uuid).ok().map(std::sync::Arc::new),
            move |answer| {
                send_event(&tx, Event::Guests { session_id, answer });
            },
        ) {
            guests.read_failed();
        }
    }

    /// Whether this stream's PC tells what it knows of the stream (`GET /stream/doctor`).
    fn doctor_offered(&self) -> bool {
        self.running
            .as_ref()
            .and_then(|running| self.id_of(&running.uuid))
            .and_then(|id| self.model.get(id)?.info.as_ref())
            .is_some_and(|info| info.capabilities.has(Feature::StreamDoctorV2))
    }

    /// Reads what the PC knows of the stream when due, on a worker: only while the Control
    /// Center's cards or the Stream Doctor are open.
    pub(super) fn poll_doctor(&mut self) {
        let every = match self.overlay.page {
            _ if !self.overlay.open => return,
            MenuPage::Grid => crate::doctor::PROBLEMS_EVERY,
            MenuPage::Doctor => crate::doctor::CARD_EVERY,
            _ => return,
        };
        if !self.doctor_offered() || !self.overlay.doctor.start_read(every, Instant::now()) {
            return;
        }
        self.ask_doctor(crate::doctor::read);
    }

    /// The PC tries its lower bitrate for this stream, or takes the trial `undo` back.
    pub(super) fn doctor_step(&mut self, undo: Option<String>) {
        if self.running.is_none() || !self.overlay.doctor.start_step() {
            return;
        }
        self.overlay.tried = true;
        self.overlay.auto_trial.clear();
        self.overlay.bitrate_by_hand = false;
        self.ask_doctor(move |client| crate::doctor::step(client, undo));
    }

    fn ask_doctor(
        &self,
        ask: impl FnOnce(&nightjar_core::http::HostClient) -> crate::doctor::DoctorAnswer
        + Send
        + 'static,
    ) {
        let Some(running) = &self.running else {
            return;
        };
        let (session_id, client) = (running.session_id, running.client.detached());
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let answer = ask(&client);
            send_event(&tx, Event::Doctor { session_id, answer });
        });
    }

    /// What the TV and the PC know is wrong with the stream now, for the Control Center.
    pub(super) fn stream_problems(&self) -> crate::doctor::Problems {
        let Some(running) = &self.running else {
            return crate::doctor::Problems::default();
        };
        let controllers = self.pads.count() > 0;
        let shows = running.role != AppRole::InputOnly;
        let uses = nightjar_policy::stream_problems::Uses {
            picture: shows,
            sound: shows,
            input: running.role != AppRole::RemoteMonitor,
            controller: controllers && self.pads.sends(),
        };
        crate::doctor::problems(
            crate::doctor::Here {
                picture: self.overlay.stalled.then(|| tr(DECODER_BUSY)),
                sound_refused: running.media.sound_refused(),
                controllers_off: self.stream_controllers_off.clone().filter(|_| controllers),
            },
            &self.overlay.doctor.problems(uses, Instant::now()),
        )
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
            Err(e) => return self.toast(trf("Could not change the PC’s audio: {}", &[&e])),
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
        if let Some(kbps) = self.overlay.close(&self.egui) {
            self.set_bitrate(kbps);
        }
        self.pads.forget_buttons();
        self.sync_stream_input_mode();
        self.dirty = true;
    }

    /// Whether leaving this stream also quits its game, as Quit game when I leave on its page says.
    pub(super) fn disconnect_quits(&self) -> bool {
        let (Some(running), Some(spec)) = (&self.running, self.running_launch) else {
            return false;
        };
        running.role == AppRole::Stream
            && self.model.get(spec.host).is_some_and(|host| {
                running.can_quit_game(host.info.as_ref())
                    && leaving_quits(&host.record, &running.app_uuid, spec)
            })
    }

    /// What the Control Center calls Leave for this stream.
    pub(super) fn leaving(&self) -> Leaving {
        let desktop = self
            .running
            .as_ref()
            .is_some_and(|running| running.role == AppRole::Stream && running.desktop);
        Leaving::of(desktop, self.disconnect_quits())
    }

    /// The player leaves the stream, with Disconnect in the Control Center or with the quit combo:
    /// Nightjar asks first when that would also quit the game. `answer` is the player's to that
    /// question. All of them come through here, so none can skip it.
    pub(super) fn menu_disconnect(&mut self, answer: Option<bool>) {
        let quits = self.disconnect_quits();
        let asks = self.leaving() == Leaving::QuitsGame;
        match disconnect_step(asks, self.overlay.open, answer) {
            DisconnectStep::Leave => self.leave_stream(quits),
            DisconnectStep::Show { page, open_menu } => {
                if open_menu {
                    self.open_menu();
                }
                self.overlay.page = page;
                self.overlay.focus_first = true;
            }
        }
    }

    pub(super) fn menu_back(&mut self) {
        if !self.overlay.back(&self.egui) {
            self.close_menu();
        }
        self.dirty = true;
    }

    /// A player who leaves immediately still had a successful start.
    pub(super) fn leave_stream(&mut self, quit: bool) {
        self.cancel_start();
        self.end_stream(quit, None);
    }

    /// Ends the stream; `quit` also closes the game. `message` explains why, if it wasn't asked.
    pub(super) fn end_stream(&mut self, quit: bool, message: Option<String>) {
        self.finish_stream(quit, message, false);
    }

    fn finish_stream(&mut self, quit: bool, message: Option<String>, reconnecting: bool) {
        if self.running.is_none() {
            return;
        }
        self.release_stream_inputs();
        self.pads.stop_rumble(self.sdl);
        let Some(running) = self.running.take() else {
            return;
        };
        for (index, &flags) in running.controller_audio_status.0.iter().enumerate() {
            if flags != 0 {
                let _ = running
                    .session
                    .send(nightjar_core::control::ClientMessage::ControllerAudioStatus {
                        controller: index as u16,
                        flags: 0,
                    });
            }
        }
        if let Some(mut display) = self.overlay.telemetry.take() {
            display.sample(&running.media.telemetry, true);
            self.overlay.stats.clear();
        }
        self.close_stream_keyboard();
        self.keep_tip_stream(&running);
        // A stream that failed has its own card, which says what to do.
        self.tip_due.now = message.is_none();
        nightjar_desktop_ui::theme::set_over_video(&self.egui, false);
        self.guide_check_until = None;
        self.close_menu();
        self.sync_stream_input_mode();
        self.usb_keyboards = Default::default();
        self.overlay.guests = Default::default();
        self.overlay.sample = None;
        self.overlay.poor = false;
        self.pads.stream_ended(self.sdl);
        self.restore_pad_settings(reconnecting);
        let uuid = running.uuid.clone();
        let app_name = running.app_name.clone();
        let mode = settings_line((
            running.width,
            running.height,
            running.fps,
            self.overlay.bitrate_kbps,
        ));
        let quit = if quit {
            match self.hosts.client(&uuid) {
                Ok(client) => {
                    self.toast(tr("Closing the game on the PC…").to_owned());
                    Some((client, self.tx.clone(), uuid.clone()))
                }
                Err(e) => {
                    // No client to ask the PC with: say so instead of ending the stream
                    // and leaving the game open in silence.
                    self.launcher.message(tr("Could not quit the game"), e);
                    None
                }
            }
        } else {
            None
        };
        let quitting = quit.is_some();
        let pictures = running
            .media
            .frames
            .load(std::sync::atomic::Ordering::Relaxed);
        let failure = end_failure(pictures, running.role, running.recovery.is_some());
        stream::stop(running, quit);
        if let Some(message) = message {
            self.show_stream_end(app_name, mode, message, failure);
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

    /// A stream nobody ended: the card of a failed start says why and leads back into the game.
    fn show_stream_end(&mut self, app: String, mode: String, message: String, failure: Failure) {
        // The card's button starts what `failed` holds, so it never comes up under another prompt.
        match self.running_launch.map(LaunchSpec::again) {
            Some(spec) if matches!(self.launcher.dialog, Dialog::None) => {
                self.failed = Some(spec);
                let view = ConnectingView {
                    app,
                    host: self.host_name(spec.host),
                    stage: String::new(),
                    host_id: spec.host,
                    app_id: spec.app,
                    notice: None,
                    hint: None,
                };
                self.launcher
                    .connection_failed(view, message, Some(mode), failure);
            }
            _ => self.launcher.ask_after(Dialog::Message {
                title: tr("The stream ended").into(),
                body: message,
            }),
        }
    }

    /// Ends the stream for one that brings the same game back at once.
    fn end_to_reconnect(&mut self) {
        if let Some(running) = &self.running {
            running.rooted.reconnects();
        }
        self.finish_stream(false, None, true);
    }

    pub(super) fn reconnect(&mut self) {
        let launch = self.running_launch.map(LaunchSpec::again);
        self.end_to_reconnect();
        if let Some(spec) = launch {
            self.launch(spec.host, spec.app, spec.intent);
        }
    }

    /// Local playback can fail in the same tick as a transport error. Handle the local
    /// failure once so the network reconnect cannot start the same broken decoder again.
    pub(super) fn finish_media_failure(&mut self) -> bool {
        let Some(running) = &self.running else {
            return false;
        };
        let message = match running.media.take_failure() {
            None => return false,
            Some(crate::media::MediaFailure::Other(message)) => message,
            Some(crate::media::MediaFailure::Video(message)) => {
                if let Some(launch) = self.running_launch
                    && running.role == AppRole::Stream
                    && running.controller_game.0 == launch.app
                {
                    let failed = stream::FailedPicture {
                        pc_uuid: running.uuid.clone(),
                        game_uuid: running.app_uuid.clone(),
                        bitrate_kbps: running.bitrate_kbps,
                        bitrate_automatic: running.bitrate_automatic,
                    };
                    if self.retry_local_video(launch, failed) {
                        return true;
                    }
                }
                message
            }
        };
        if self.running.is_some() {
            self.end_stream(false, Some(message));
        } else if matches!(self.launcher.dialog, Dialog::None) {
            // The PC disappeared from the list while the first connection closed.
            self.launcher.message(tr("The stream ended"), message);
        }
        true
    }

    /// One resume-only attempt after a local decoder failure. The ordinary reconnect budget
    /// and the PC's check for a stream moved to another device still apply.
    pub(super) fn retry_local_video(
        &mut self,
        launch: LaunchSpec,
        failed: stream::FailedPicture,
    ) -> bool {
        if self.background
            || !self.stream_auto_reconnect
            || !matches!(self.launcher.dialog, Dialog::None)
        {
            return false;
        }
        let Some(host) = self.model.get(launch.host).filter(|h| h.paired()) else {
            return false;
        };
        let Some(game) = super::command::app_to_launch(host, launch.app, true) else {
            return false;
        };
        let Some(spec) = launch.video_rejoin(self.uuid_of(launch.host).as_deref(), &game, &failed)
        else {
            return false;
        };
        let mut backoff = self
            .running
            .as_ref()
            .and_then(|r| r.recovery.clone())
            .unwrap_or_default();
        if self.running.is_some() {
            backoff.reset_after(self.overlay.started.elapsed().as_millis() as u64);
        }
        let now = stream::now_ms();
        backoff.begin(now);
        if backoff.video_tried() || !backoff.allows_attempt(now) {
            return false;
        }
        let mut active = super::command::start_settings(
            &self.launcher,
            &host.record,
            &game.uuid,
            game.id,
            &game.name,
        );
        if !active.auto_reconnect || active.codec.is_pyrowave() || active.dual_screen {
            return false;
        }
        let simpler = crate::settings::StreamOptions::from_settings(
            &active,
            self.launcher.display,
            self.multichannel,
        )
        .simplify_picture(&active);
        let previous = active.bitrate_kbps;
        // A measured Auto start can happen to match a fixed rate saved while the TV was playing.
        let used_kbps = if failed.bitrate_automatic {
            0
        } else {
            failed.bitrate_kbps
        };
        let restored = previous == used_kbps
            && self.undo_failed_stream_tip(launch.host, (&game.uuid, game.id), &mut active);
        if !simpler && !restored {
            return false;
        }
        backoff.note_video_retry(restored);
        let recovery = Recovery {
            backoff,
            bitrate_kbps: if restored && previous != active.bitrate_kbps {
                0
            } else {
                failed.bitrate_kbps
            },
            bitrate_automatic: failed.bitrate_automatic,
        };
        if self.running.is_some() {
            self.overlay.tips = Default::default();
            self.end_to_reconnect();
        }
        self.launch_with(spec.host, spec.app, spec.intent, Some(recovery), None);
        self.connecting.is_some()
    }

    /// The connection ended by itself: a stream that lost it comes back on its own when it may, and
    /// else its card says why.
    pub(super) fn stream_dropped(&mut self, code: i32, reason: Option<String>) {
        let recovery = self.running.as_ref().and_then(|running| {
            let frames = running
                .media
                .frames
                .load(std::sync::atomic::Ordering::Relaxed);
            stream::recovery_after(
                running.recovery.as_ref(),
                self.stream_auto_reconnect && !self.background,
                code,
                frames,
                self.overlay.started.elapsed().as_millis() as u64,
                stream::now_ms(),
            )
            .map(|backoff| Recovery {
                backoff,
                bitrate_kbps: running.bitrate_kbps,
                bitrate_automatic: running.bitrate_automatic,
            })
        });
        let (Some(recovery), Some(spec)) = (recovery, self.running_launch.map(LaunchSpec::again))
        else {
            self.end_stream(false, reason);
            return;
        };
        logf!("the connection was lost: reconnecting");
        self.end_to_reconnect();
        self.launch_with(spec.host, spec.app, spec.intent, Some(recovery), None);
        if self.connecting.is_none()
            && let Some(body) = reason
        {
            // The PC or the game is gone from the list: there is nothing to go back to.
            self.launcher.ask_after(Dialog::Message {
                title: tr("The stream ended").into(),
                body,
            });
        }
    }

    pub(super) fn went_to_background(&mut self) {
        self.launcher.end_controller_test();
        self.hdr_cal.close();
        if self.running.is_some() {
            logf!("went to the background: stopping the stream, the game keeps running");
            self.end_stream(
                false,
                Some(nightjar_desktop_config::failure_text::left_app_text().into()),
            );
        }
        if let Some(connecting) = self.connecting.take() {
            connecting.interrupt.interrupt();
            self.restore_pads();
        }
        // Last, so a save that fails is said beside the card of the stream that ended.
        self.save_open_page();
        if std::mem::take(&mut self.launcher.settings_dirty) {
            self.save_settings();
        }
    }

    pub(super) fn menu_chosen(&mut self, chosen: Chosen) {
        match chosen {
            Chosen::Tile("keyboard") => self.open_stream_keyboard(),
            Chosen::Tile("overlay") => {
                self.stream_shows.overlay = !self.stream_shows.overlay;
                self.sync_telemetry();
                self.launcher.settings.overlay = self.stream_shows.overlay;
                self.save_settings();
            }
            Chosen::Tile("reconnect") => self.reconnect(),
            Chosen::Tile(id) if crate::extras::QuickSuspend::is_tile(id) => {
                let op = crate::extras::QuickSuspend::op_for(id);
                let request = self.overlay.suspend.request(op);
                self.send_control(ClientMessage::QuickSuspend(request));
                self.close_menu();
            }
            Chosen::Tile("save_clip") => {
                let request = self
                    .overlay
                    .replay
                    .request(rubylight_protocol::stream_dvr::Op::SaveClip);
                self.send_control(ClientMessage::StreamDvr(request));
                self.toast(tr("Saving clip…").to_owned());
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
            Chosen::Tile("disconnect") => self.menu_disconnect(None),
            Chosen::Tile("picture") => self.toast(
                tr("The settings key on the remote opens the TV’s picture settings.").to_owned(),
            ),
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
                if let Some(shortcut) = self.launcher.shortcuts.data.get(index).cloned() {
                    self.close_menu();
                    self.send_shortcut(&shortcut);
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
            Leave::Disconnect => self.menu_disconnect(None),
            Leave::Exit(exit) => {
                self.overlay.page = MenuPage::Confirm(exit);
                self.overlay.focus_first = true;
            }
        }
    }

    pub(super) fn menu_confirmed(&mut self, exit: HostExit, yes: bool) {
        if !yes || !self.exits().contains(&exit) {
            self.overlay.page = MenuPage::Grid;
            self.overlay.focus_first = true;
            return;
        }
        match exit {
            HostExit::End => self.session_action(ActionId::End),
            HostExit::CloseGame => self.session_action(ActionId::CloseGame),
            HostExit::QuitApp => self.leave_stream(true),
        }
    }

    /// The compatibility path for a PC without link notices. The trial is an encoder rate,
    /// distinct from the rate-change control stream's target. It never replaces a saved target.
    pub(super) fn health_trial(&mut self, undo: bool) {
        let Some(running) = &self.running else { return };
        if self.overlay.bitrate_busy {
            return;
        }
        self.overlay.tried = true;
        self.overlay.bitrate_busy = true;
        let trial = self.overlay.auto_trial;
        let session_id = running.session_id;
        let client = running.client.detached();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let outcome = client.bitrate_trial(trial, undo);
            send_event(
                &tx,
                Event::HealthTrial {
                    session_id,
                    outcome,
                },
            );
        });
    }

    /// Asks the PC for another bitrate mid-stream; its answer comes back as `Event::RateChange`,
    /// or as `Event::Bitrate` from a PC that takes it over HTTP only.
    pub(super) fn set_bitrate(&mut self, kbps: u32) {
        let Some(running) = &self.running else {
            return;
        };
        self.overlay.tried = true;
        self.overlay.auto_trial.clear();
        if self.overlay.rates.offered {
            let request = self.overlay.rates.change(kbps, Instant::now());
            match running.session.send(ClientMessage::RateChange(request)) {
                Ok(()) => self.overlay.bitrate_busy = true,
                Err(e) => {
                    self.overlay.rates.unsent();
                    self.bitrate_answered(Err(e.to_string()), false);
                }
            }
            return;
        }
        let session_id = running.session_id;
        self.overlay.bitrate_busy = true;
        let client = running.client.detached();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = client
                .set_bitrate(kbps)
                .map_err(|e| crate::power::native_error(&e));
            send_event(&tx, Event::Bitrate { session_id, result });
        });
    }

    pub(super) fn send_shortcut(&mut self, shortcut: &Shortcut) {
        self.release_shortcut();
        if self.overlay.shortcut_held.is_some() {
            return;
        }
        let now = Instant::now();
        match Playback::new(shortcut, now) {
            Ok(playback) => {
                self.overlay.shortcut_held = Some(playback);
                self.advance_shortcut(now, false);
            }
            Err(_) => self.toast(tr("This shortcut has a key a TV can’t send.").to_owned()),
        }
    }

    pub(super) fn release_shortcut(&mut self) {
        if self.overlay.shortcut_held.is_some() {
            self.advance_shortcut(Instant::now(), true);
        }
    }

    pub(super) fn advance_shortcut(&mut self, now: Instant, cancel: bool) {
        let Some(mut playback) = self.overlay.shortcut_held.take() else {
            return;
        };
        let Some(running) = &self.running else { return };
        let result = running
            .session
            .input(|q| playback.advance(now, cancel, &self.held_keys, q));
        if matches!(result, Ok(()) | Err(InputError::QueueFull)) && !playback.finished() {
            self.overlay.shortcut_held = Some(playback);
        }
    }

    /// The ways out that end the PC's session or game: a native host's End session and Close
    /// game as its session allows them (`session_page::actions`), else the classic Quit game.
    /// A remote monitor and an input-only session run beside a game and leave it alone.
    pub(super) fn exits(&self) -> Vec<HostExit> {
        let Some(running) = self.running.as_ref().filter(|r| r.role == AppRole::Stream) else {
            return Vec::new();
        };
        let host = self
            .running_launch
            .and_then(|spec| self.model.get(spec.host));
        if !running.can_quit_game(host.and_then(|h| h.info.as_ref())) {
            return Vec::new();
        }
        let target = running.quit_target();
        let mut exits = match host {
            Some(h) if h.native_api() => nightjar_desktop_ui::session_page::stream_exits(
                h.native.session_hints(h.info.as_ref()),
                h.native.session.as_ref(),
                &target,
            ),
            _ if HostExit::QuitApp.applies_to(&target) => vec![HostExit::QuitApp],
            _ => Vec::new(),
        };
        let leaving = self.leaving();
        exits.retain(|exit| exit.offered(leaving));
        exits
    }

    /// A native session action (End session, Close game) on a worker, registered under
    /// [`stream::spawn_host_teardown`] before ending the stream so relaunch/shutdown wait for it.
    fn session_action(&mut self, action: ActionId) {
        let Some(running) = &self.running else {
            return;
        };
        let client = running.client.detached();
        let uuid = running.uuid.clone();
        let caps = self
            .running_launch
            .and_then(|spec| self.model.get(spec.host))
            .and_then(|pc| pc.info.as_ref())
            .map(|info| &info.capabilities);
        let target = if action == ActionId::End {
            nightjar_desktop_ui::session_page::restore_target(&running.quit_target(), caps)
                .cloned()
                .map(Some)
        } else if action == ActionId::CloseGame {
            let offered = caps.is_some_and(|caps| caps.has(Feature::TargetedQuit));
            running.quit_target().and_then(|game| {
                if game.is_some() && !offered {
                    return Err(nightjar_core::http::Error::InvalidArgument(
                        tr("Not available right now.").into(),
                    ));
                }
                Ok(game)
            })
        } else {
            Ok(None)
        };
        let tx = self.tx.clone();
        stream::spawn_host_teardown(move || {
            if let Err(e) = target.and_then(|game| client.session_action_for(action, game.as_ref()))
            {
                logf!("session action {action:?}: {e}");
                let what = match action {
                    ActionId::CloseGame => tr("Could not quit the game"),
                    _ => tr("Could not end the session"),
                };
                let why = crate::power::native_error(&e);
                send_event(&tx, Event::Toast(format!("{what}. {why}")));
            }
            send_event(&tx, Event::RefreshHost { uuid });
        });
        self.leave_stream(false);
    }

    /// A control message to the PC, with a line on screen when it could not go.
    fn send_control(&mut self, message: ClientMessage) {
        let Some(running) = &self.running else {
            return;
        };
        if let Err(e) = running.session.send(message) {
            self.toast(trf("Could not ask the PC: {}", &[&e]));
        }
    }

    pub(super) fn run_command(&mut self, index: usize) {
        let Some(running) = &self.running else {
            return;
        };
        let Some(payload) = server_command_payload(index, running.one_byte_commands) else {
            let why = tr("Not available right now.");
            self.toast(trf("Could not send the command: {}", &[&why]));
            return;
        };
        let sent = running
            .session
            .send(nightjar_core::control::ClientMessage::ServerCommand(
                payload,
            ));
        let name = running
            .server_commands
            .get(index)
            .cloned()
            .unwrap_or_default();
        self.toast(match sent {
            Ok(()) => trf("Sent ‘{}’ to the PC.", &[&name]),
            Err(e) => trf("Could not send the command: {}", &[&e]),
        });
    }
}

/// What leaving the stream does next.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum DisconnectStep {
    Leave,
    /// `open_menu`: the page is in the Control Center, which is still closed after the quit combo.
    Show {
        page: MenuPage,
        open_menu: bool,
    },
}

pub(super) fn disconnect_step(
    quits: bool,
    menu_open: bool,
    answer: Option<bool>,
) -> DisconnectStep {
    let page = match answer {
        Some(false) => MenuPage::Grid,
        // Unsaved progress goes with the game, so one press never does it.
        None if quits => MenuPage::ConfirmDisconnect,
        _ => return DisconnectStep::Leave,
    };
    DisconnectStep::Show {
        page,
        open_menu: !menu_open,
    }
}

/// Leaving quits the game when its page says so, except beside another device's stream: that
/// device still plays it.
pub(super) fn leaving_quits(
    record: &nightjar_desktop_config::config::HostRecord,
    app_uuid: &str,
    spec: LaunchSpec,
) -> bool {
    !spec.intent.join_running
        && nightjar_policy::launch::quits_on_leave(
            record.quits_on_leave(app_uuid, spec.app),
            nightjar_policy::launch::Role::Stream,
            true,
            false,
        )
}

/// How the page names a stream's end: without a single picture the player saw a start that failed.
pub(super) fn end_failure(pictures: u64, role: AppRole, reconnects: bool) -> Failure {
    if pictures == 0 && stream::waits_for_first_picture(role, reconnects) {
        Failure::Start
    } else {
        Failure::Stream
    }
}

/// How to get to the Control Center and out, with what is in the `hand`: a controller's real chord
/// (`Start+Back`, matching `shortcuts::stream_controls_mask()`) rather than the Quit chord, else
/// the remote, which every TV has.
pub(super) fn stream_controls_hint(
    hand: InputSource,
    pad_count: usize,
    capture_system_keys: bool,
) -> String {
    if matches!(hand, InputSource::Pad(_)) && pad_count > 0 {
        trf("Press {} for the menu or to leave", &[&"Start+Back"])
    } else if capture_system_keys {
        tr("Hold BACK on the remote for the menu or to leave").to_owned()
    } else {
        tr("Press BACK on the remote for the menu or to leave").to_owned()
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
