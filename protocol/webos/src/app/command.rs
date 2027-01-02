//! Launcher UI command dispatch, host power/pairing requests, per-host/per-app record
//! persistence, and stream launch orchestration.

use std::time::{Duration, Instant};

use nightjar_core::hosts::pairing::PairSecret;
use nightjar_core::session::Interrupt;
use nightjar_core::wol::{WakeStep, WakeWait};
use nightjar_desktop_config::app_types::{ControllersFrom, controllers_notice};
use nightjar_desktop_config::config::{
    HostRecord, Settings, StartBitrateLayer, keep_start_bitrate,
};
use nightjar_desktop_config::strings::{en, tr, trf};
use nightjar_desktop_ui::console::{Running, recheck_quit};
use nightjar_desktop_ui::hosts_model::{
    Apps, Host as UiHost, LaunchApp, Reach, launch_target, running_app_unlisted,
};
use nightjar_desktop_ui::ui::{
    ABOUT_SOURCE, Command, ConnectingView, ControllerScope, Dialog, GUIDES, Screen, asked_start,
    join_target, playing_elsewhere, settings_line,
};
use nightjar_policy::continue_here::joins_after_read;
use nightjar_policy::game_info::names::is_no_game;
use nightjar_policy::http::{AppControl, AppRole, StreamMove};
use nightjar_policy::recovery::Backoff;

use crate::logf;
use crate::settings::StreamOptions;
use crate::stream::{self, LaunchIntent};

use super::overlay::StreamShows;
use super::session::stream_controls_hint;
use super::{App, Connecting, Event, LaunchSpec, Launcher, UiHosts, send_event};

/// Check the same profile and selected PC override as the launcher's Wake up action.
pub(super) fn wake_allowed(launcher: &Launcher, model: &UiHosts, host: u64) -> bool {
    launcher.wake_enabled_for(model.get(host).map(|h| &h.record))
}

/// The PC's and the game's own settings over the profile in use and the shared ones, as the desktop
/// starts them.
pub(super) fn start_settings(
    launcher: &Launcher,
    pc: &HostRecord,
    uuid: &str,
    id: i32,
    title: &str,
) -> Settings {
    let network = launcher.network.kind(&launcher.profiles.home_wifi);
    let profile = launcher
        .profiles
        .for_game(pc.app_profile(uuid, id, title), None, network);
    let base = profile.map(|p| p.apply(&launcher.settings));
    let settings = pc.settings(base.as_ref().unwrap_or(&launcher.settings));
    pc.app_settings(uuid, id)
        .map_or_else(|| settings.clone(), |own| own.apply(&settings))
}

/// What a player whose controller does nothing is told when Controllers is Off for the stream, by
/// the layer that holds the choice, as the desktop says it.
fn controllers_off(
    launcher: &Launcher,
    pc: &HostRecord,
    uuid: &str,
    id: i32,
    title: &str,
) -> Option<String> {
    let settings = start_settings(launcher, pc, uuid, id, title);
    let network = launcher.network.kind(&launcher.profiles.home_wifi);
    let from = ControllersFrom::of_layers(
        !settings.controllers,
        launcher
            .profiles
            .for_game(pc.app_profile(uuid, id, title), None, network),
        pc.settings.as_ref(),
        pc.app_settings(uuid, id),
        false,
    );
    controllers_notice(&settings, &from, 1)
}

/// How often a PC being woken is asked whether it is there.
const WAKE_CHECK: Duration = Duration::from_secs(2);

pub(super) fn wake_check_due(checked: &mut Option<Instant>, now: Instant) -> bool {
    let due = checked.is_none_or(|at| now.saturating_duration_since(at) >= WAKE_CHECK);
    if due {
        *checked = Some(now);
    }
    due
}

/// The card of a PC that did not wake, in the desktop's words. A slow one often answers on Retry.
pub(super) fn wake_timed_out(host: u64, name: &str) -> Dialog {
    Dialog::WakeFailed {
        host,
        title: tr("The PC did not wake up").to_owned(),
        body: trf(
            "{} did not answer within {} seconds. Check that Wake-on-LAN is on in its firmware and its network adapter settings.",
            &[&name, &WakeWait::TIMEOUT.as_secs()],
        ),
    }
}

/// Whether a game may start. One that waited for its PC to wake can come up to 90 seconds after the
/// press, when another app has the TV's picture and decoder: that player went on to something else.
pub(super) fn may_start(background: bool) -> bool {
    !background
}

/// The app a launch starts: the PC's list has it, or a resume goes back into the game the PC runs
/// although its list does not (a game started on the PC itself, a list that could not be read).
pub(super) fn app_to_launch(
    host: &UiHost,
    app_id: i32,
    resume: bool,
) -> Option<nightjar_policy::http::App> {
    if let Apps::Loaded(apps) = &host.apps
        && let Some(app) = apps.iter().find(|app| app.id == app_id)
    {
        return Some(app.clone());
    }
    match launch_target(host, app_id, resume) {
        LaunchApp::Ready(app) => Some(app),
        // The list is only being read again, as after the stream that Reconnect ended.
        _ if resume && host.running_app() == Some(app_id) => {
            Some(running_app_unlisted(host, app_id))
        }
        _ => None,
    }
}

/// What a start does once the PC said who plays.
pub(super) enum WhoPlays {
    /// "X is playing on Y": continue here, stream here too or join, or leave it.
    Ask(Dialog),
    Start(LaunchSpec),
}

/// Decides as the desktop does (`desktop/src/app/launch/types.rs`, `select_step`).
pub(super) fn after_who_plays(host: &UiHost, spec: LaunchSpec, read: &StreamMove) -> WhoPlays {
    let resume = spec.intent.resume_only;
    let known = match &host.apps {
        Apps::Loaded(apps) => apps.iter().find(|app| app.id == spec.app),
        _ => None,
    };
    let playing_on = read.playing_on.as_ref();
    let playing = playing_elsewhere(host, spec.app, read);
    if resume && joins_after_read(false, playing.is_some(), read.press_failed) {
        return WhoPlays::Start(LaunchSpec {
            app: join_target(known, spec.app, playing_on),
            intent: LaunchIntent {
                join_running: true,
                resume_only: true,
                ..Default::default()
            },
            ..spec
        });
    }
    let Some((name, device)) = playing else {
        return WhoPlays::Start(LaunchSpec {
            intent: LaunchIntent {
                ask_first: false,
                ..spec.intent
            },
            ..spec
        });
    };
    let (app, resume) = asked_start(known, spec.app, resume, playing_on);
    WhoPlays::Ask(Dialog::ContinueHere {
        host: spec.host,
        app,
        resume,
        name,
        device,
        join: host
            .native
            .capabilities
            .as_ref()
            .is_some_and(|native| native.offers_session_guests()),
    })
}

impl<'a> App<'a> {
    /// Puts a new PIN on the screen, which the player types into the PC.
    pub(super) fn show_pin(&mut self, host: u64) -> String {
        let pin = nightjar_core::hosts::pairing::random_pin();
        self.launcher.dialog = Dialog::Pairing {
            host,
            pin: pin.clone(),
        };
        pin
    }

    pub(super) fn toast(&mut self, text: String) {
        if self.streaming() {
            self.overlay.toast = Some((text, Instant::now()));
        } else {
            self.launcher.toast(text);
        }
        self.dirty = true;
    }

    /// Saves what the open page edits, as leaving it does: a TV can end an app that is behind another
    /// one, or being closed, without another word.
    pub(super) fn save_open_page(&mut self) {
        if let Some(save) = self.launcher.screen.save_command() {
            self.command(save);
        }
    }

    pub(super) fn save_settings(&mut self) {
        if let Err(e) = self.store.save_settings(&self.launcher.settings) {
            self.save_failed("settings", &e);
        }
    }

    pub(super) fn save_shortcuts(&mut self) {
        if let Err(e) = self.store.save_shortcuts(&self.launcher.shortcuts) {
            self.save_failed("shortcuts", &e);
        }
    }

    /// Says once a run that a save failed, as the desktop does: a full or read-only storage would
    /// otherwise drop every change at the next start without a word. The log keeps every failure.
    pub(super) fn save_failed(&mut self, what: &str, error: &std::io::Error) {
        logf!("saving {what} failed: {error}");
        let Some((title, text)) = save_failed_words(&mut self.save_failed_told, self.store.dir())
        else {
            return;
        };
        if self.streaming() {
            self.toast(format!("{title}. {text}"));
        } else {
            self.launcher.notify(title, text);
            self.dirty = true;
        }
    }

    /// The PC may run another game by now than the question named: looked up again before anything
    /// is closed, as on the desktop.
    fn recheck_quit(&self, host: u64, named: Option<i32>) -> Running {
        let pc = self.model.get(host);
        recheck_quit(
            named,
            pc.and_then(UiHost::running_app),
            pc.is_some_and(|pc| pc.native.library_running()),
        )
    }

    fn running_app_changed(&mut self) {
        self.launcher.message(
            tr("The running app changed"),
            tr("The PC runs another app now. Check the screen and try again."),
        );
    }

    fn quit_app(&mut self, host: u64) {
        if let Some(uuid) = self.uuid_of(host)
            && let Some(info) = self.model.get(host).and_then(|pc| pc.info.as_ref())
        {
            self.hosts.quit_app(&uuid, info);
            self.toast(tr("Closing the game on the PC…").to_owned());
        } else {
            self.running_app_changed();
        }
    }

    pub(super) fn unavailable(&mut self) {
        self.toast(tr("This isn’t available on a TV.").to_owned());
    }

    pub(super) fn command(&mut self, command: Command) {
        match command {
            Command::Launch { host, app, resume } => self.launch(
                host,
                app,
                LaunchIntent {
                    resume_only: resume,
                    ask_first: true,
                    ..Default::default()
                },
            ),
            Command::LaunchUnasked { host, app, resume } => self.launch(
                host,
                app,
                LaunchIntent {
                    resume_only: resume,
                    ..Default::default()
                },
            ),
            Command::StreamHereToo { host, app, resume } => self.launch(
                host,
                app,
                LaunchIntent {
                    join_running: true,
                    resume_only: resume,
                    ..Default::default()
                },
            ),
            Command::QuitAndLaunch { host, app, named } => match self.recheck_quit(host, named) {
                Running::Changed => self.running_app_changed(),
                running => self.launch(
                    host,
                    app,
                    LaunchIntent {
                        confirm_replace: running == Running::Same,
                        ..Default::default()
                    },
                ),
            },
            Command::ContinueHere { host, app } => self.launch(
                host,
                app,
                LaunchIntent {
                    resume_only: true,
                    continue_here: true,
                    ..Default::default()
                },
            ),
            Command::StreamTooAfterFailedMove { host, app } => self.launch(
                host,
                app,
                LaunchIntent {
                    join_running: true,
                    resume_only: true,
                    ..Default::default()
                },
            ),
            Command::ControlAction { host, app } => self.control_action(host, app),
            Command::PauseAndPlay => {
                if let Some((spec, Some(pause))) = self.pending_replace.take() {
                    self.launch_with(
                        spec.host,
                        spec.app,
                        LaunchIntent::default(),
                        None,
                        Some(pause),
                    );
                }
            }
            Command::ConfirmReplace => {
                if let Some((mut spec, _)) = self.pending_replace.take() {
                    spec.intent.confirm_replace = true;
                    spec.intent.ask_first = false;
                    self.launch(spec.host, spec.app, spec.intent);
                }
            }
            // A TV shows HDR or streams in SDR by itself: its cards never offer the second.
            Command::RetryLaunch | Command::RetryLaunchInSdr => {
                if let Some(spec) = self.failed.take() {
                    self.launch(spec.host, spec.app, spec.intent);
                }
            }
            Command::CancelConnect => {
                if let Some(connecting) = self.connecting.take() {
                    connecting.interrupt.interrupt();
                    self.restore_pads();
                }
            }
            Command::QuitApp { host, named } => match self.recheck_quit(host, named) {
                Running::Changed => self.running_app_changed(),
                // It quit meanwhile: read the PC again so its Quit game goes too.
                Running::Gone => {
                    if let Some(uuid) = self.uuid_of(host) {
                        self.hosts.refresh(&uuid);
                    }
                }
                Running::Same => self.quit_app(host),
            },
            Command::CloseGame(host) => self.quit_app(host),
            Command::UpdateGame { host, app } => {
                let game = self
                    .model
                    .get(host)
                    .and_then(|pc| pc.native.library.as_ref())
                    .and_then(|library| library.games.iter().find(|game| game.app_id == app))
                    .cloned();
                if let Some((uuid, game)) = self.uuid_of(host).zip(game) {
                    let store = game
                        .store
                        .as_ref()
                        .map(|store| {
                            nightjar_policy::console::store_name(&store.source, &store.name)
                        })
                        .unwrap_or_default();
                    self.hosts
                        .update_game(&uuid, game.install_id, store, game.title);
                }
            }
            Command::Pair(host) => {
                if self
                    .model
                    .get(host)
                    .and_then(|pc| pc.info.as_ref())
                    .is_some_and(|info| info.access_ended())
                {
                    self.launcher.access_ended();
                    return;
                }
                if let Some(uuid) = self.uuid_of(host) {
                    let pin = self.show_pin(host);
                    self.hosts.pair(&uuid, PairSecret::Pin(pin));
                }
            }
            // The PC's answer opens the pairing (`Event::PairAgain`).
            Command::PairAgain(host) => {
                if let Some(uuid) = self.uuid_of(host) {
                    self.hosts.pair_again(&uuid);
                }
            }
            Command::PairOtp {
                host,
                pin,
                passphrase,
            } => {
                let unpaired = self.model.get(host).is_some_and(|pc| !pc.paired());
                if let Some(uuid) = self.uuid_of(host).filter(|_| unpaired) {
                    // Without a PIN to show: the PC knows it already.
                    self.launcher.ask(Dialog::Pairing {
                        host,
                        pin: String::new(),
                    });
                    self.hosts
                        .pair(&uuid, PairSecret::OneTime { pin, passphrase });
                }
            }
            Command::CancelPair => self.hosts.pairing.cancel(),
            Command::SleepOffer { host, ask } => self.power(host, ask, None, None),
            Command::Sleep {
                host,
                ask,
                token,
                at,
                both: _,
            } => {
                let at = self.handed_at(ask, at);
                self.power(host, ask, None, Some((token, at)));
            }
            Command::PcPowerOffer { host, ask, action } => {
                self.power(host, ask, Some(action), None)
            }
            Command::PcPower {
                host,
                ask,
                action,
                token,
                at,
            } => {
                let at = self.handed_at(ask, at);
                self.power(host, ask, Some(action), Some((token, at)));
            }
            Command::InstallUpdate { host } => {
                if let Some(uuid) = self.uuid_of(host) {
                    let name = self.host_name(host);
                    let client = self.hosts.client(&uuid);
                    let send = crate::power::sender(self.tx.clone());
                    std::thread::spawn(move || {
                        crate::power::install_update(client, uuid, name, |answer| {
                            send(answer);
                            crate::sdl::wake();
                        });
                    });
                }
            }
            Command::ApprovePairing {
                host,
                request,
                name,
                pin,
            } => {
                self.answer_pairing(host, request, name, Some(pin));
            }
            Command::DenyPairing {
                host,
                request,
                name,
            } => {
                self.answer_pairing(host, request, name, None);
            }
            Command::Unpair(host) => {
                if let Some(uuid) = self.uuid_of(host) {
                    self.hosts.unpair(&uuid);
                }
            }
            Command::Remove(host) => {
                if let Some(uuid) = self.uuid_of(host) {
                    if !uuid.is_empty() {
                        self.forget_start(host, &uuid);
                    }
                    self.hosts.remove(&uuid);
                    self.ids.remove(&uuid);
                    // Added again it must be in sight, not only behind Show hidden.
                    if self.launcher.hidden_devices.contains(&uuid) {
                        self.set_device_hidden(uuid, false);
                    }
                }
                self.sync_model();
            }
            Command::Rename { host, alias } => {
                if let Some(uuid) = self.uuid_of(host) {
                    self.hosts.rename(&uuid, &alias);
                }
            }
            Command::AddHost(text) => {
                let text = text.trim().to_owned();
                if !text.is_empty() {
                    if rubylight_protocol::invite_uri::ParsedInvite::extract(&text).is_some()
                        || rubylight_protocol::invite_uri::ParsedInvite::is_newer(&text)
                    {
                        match nightjar_desktop_ui::hosts_model::parse_invite(&text) {
                            Ok(link) => {
                                self.launcher.dialog = Dialog::ConfirmInvite { link, shown: None };
                            }
                            Err(why) => {
                                self.launcher.message(
                                    tr("Could not join over the internet"),
                                    tr(why),
                                );
                            }
                        }
                    } else {
                        self.launcher.dialog = Dialog::None;
                        self.hosts.add_manual(text.clone());
                        self.launcher
                            .toast(trf("Looking for a PC at {}…", &[&text]));
                    }
                }
            }
            Command::RedeemInvite(link) => {
                let name = link.shown_name();
                let name = if name.is_empty() {
                    tr("the PC").to_owned()
                } else {
                    name
                };
                self.launcher.dialog = Dialog::Inviting { name, code: None };
                self.hosts.redeem_invite(*link);
            }
            Command::Wake(host) => {
                if !wake_allowed(&self.launcher, &self.model, host) {
                    self.launcher
                        .toast(tr("Wake-on-LAN is turned off in Settings.").to_owned());
                    return;
                }
                let now = Instant::now();
                if self.waking.start(host, now) {
                    self.wake_checked = Some(now);
                    self.wake_step(now);
                }
            }
            Command::CancelWake => self.waking.end(),
            Command::Refresh(host) | Command::ReadAppsAgain(host) => {
                // A missing game's old entry must not stay playable during the new read.
                if matches!(command, Command::ReadAppsAgain(_))
                    && let Some(pc) = self.model.get_mut(host)
                {
                    pc.apps = Apps::Loading;
                    pc.native.full_at = None;
                }
                if let Some(uuid) = self.uuid_of(host) {
                    self.hosts.refresh(&uuid);
                }
                // A list that failed before reads as loading from here on: a game that waits for
                // its PC to wake up would take the old failure for the answer.
                self.load_apps(host);
            }
            Command::LoadApps(host) => {
                if matches!(self.model.get(host).map(|h| &h.apps), Some(Apps::NotLoaded)) {
                    self.load_apps(host);
                }
            }
            Command::OpenApps(host) => {
                self.ensure_apps(host, false);
                self.launcher.open(Screen::Apps(host));
            }
            Command::RequestArt { host, app, version } => {
                let uuid = self.uuid_of(host);
                if let (Some(uuid), Some(h)) = (uuid, self.model.get_mut(host))
                    && let Some(version) = h.begin_art(app, &version)
                {
                    let no_game = h.app_name(app).is_some_and(is_no_game);
                    self.hosts
                        .load_cover(self.art_frame, &uuid, app, &version, no_game);
                }
            }
            Command::RequestHeroArt { host, app, version } => {
                let uuid = self.uuid_of(host);
                if let (Some(uuid), Some(h)) = (uuid, self.model.get_mut(host))
                    && let Some(version) = h.begin_hero_art(app, &version)
                {
                    self.hosts
                        .load_wide_art(self.art_frame, &uuid, app, &version);
                }
            }
            Command::RequestCardArt { host, app, version } => {
                let uuid = self.uuid_of(host);
                if let (Some(uuid), Some(h)) = (uuid, self.model.get_mut(host))
                    && let Some(version) = h.card_art.begin(app, &version, false)
                {
                    self.hosts
                        .load_card_art(self.art_frame, &uuid, app, &version);
                }
            }
            Command::SaveSettings => {
                self.save_settings();
                self.rooted.settings_saved(&self.launcher.settings);
                self.pads.configure(&self.launcher.settings);
                self.pads_view = self.pads.view();
                if self.launcher.settings.stream_tips {
                    self.tip_due.now = true;
                } else {
                    self.launcher.tip = None;
                    let records = self.model.list.iter_mut().map(|host| &mut host.record);
                    if let Err(error) = self
                        .hosts
                        .save_and_reload(|| self.store.disable_tips(records))
                    {
                        self.save_failed("stream tips", &error);
                    }
                }
            }
            Command::Tip(action) => self.tip_action(action),
            Command::ControllerSettings => {
                self.command(Command::SaveSettings);
                self.launcher
                    .open_controllers(ControllerScope::Main, &self.pads_view);
            }
            Command::EditController { key, name } => {
                self.command(Command::SaveControllerMapping);
                let main = self.pads.mappings.get(&key).cloned();
                self.launcher.edit_controller(key, name, main);
            }
            Command::SaveControllerMapping => {
                // A PC's or game's remaps are saved with its settings, never as the main mapping.
                if let Some(save) = self.launcher.controller_scope.save_command() {
                    self.command(save);
                } else if !self.launcher.controller_key.is_empty() {
                    let mut mappings = self.pads.mappings.clone();
                    mappings.insert(
                        self.launcher.controller_key.clone(),
                        self.launcher.controller_mapping.clone(),
                    );
                    if let Err(e) = self.store.save_controller_mappings(&mappings) {
                        self.launcher
                            .message(tr("Could not save controller mapping"), e.to_string());
                    }
                    self.pads.set_mappings(mappings);
                    self.pads_view = self.pads.view();
                }
            }
            Command::TestControllerRumble { pad_key } => {
                let feel = self.launcher.settings.rumble_feel;
                let ran = self.pads.test_rumble(self.sdl, pad_key.as_deref(), feel);
                if !ran && let Some(key) = pad_key {
                    self.launcher.pad_rumble_support.insert(key, false);
                }
            }
            Command::Player(action) => self.player_action(action),
            Command::HostSettings(host) => {
                if let Some(h) = self.model.get(host) {
                    self.launcher.open_host_settings(host, h);
                }
            }
            Command::AppSettings { host, app } => {
                if let Some(h) = self.model.get(host) {
                    self.launcher.open_app_settings(host, h, app);
                }
            }
            Command::SaveHostSettings(_)
            | Command::SaveAppSettings(_)
            | Command::RenameGameProfile { .. }
            | Command::SetGameProfile { .. }
            | Command::SetQuitOnLeave { .. }
            | Command::WakeAddresses { .. } => {
                self.apply_record_command(command);
            }
            Command::RemoteCheck(id) => {
                let waker = self.page_waker();
                if let Some(host) = self.model.get(id) {
                    let client = self.hosts.client(&host.record.unique_id);
                    crate::pages::start_check(&mut self.launcher.remote, host, client, waker);
                }
            }
            Command::Coop(id) => {
                let waker = self.page_waker();
                if let Some(host) = self.model.get(id) {
                    let client = self.hosts.client(&host.record.unique_id);
                    crate::pages::open_coop(&mut self.launcher.coop, host, client, waker);
                }
            }
            Command::TestConnection => {
                let waker = self.page_waker();
                self.launcher.test_connection(waker);
            }
            Command::PinAddress { host, address } => {
                if let Some(uuid) = self.uuid_of(host) {
                    self.hosts.pin_address(&uuid, address.as_deref());
                }
            }
            // A profile's own settings page, as the desktop opens it (desktop/src/app/command.rs).
            Command::ProfileSettings(id) => {
                if let Some(profile) = self.launcher.profiles.entries.iter().find(|p| p.id == id) {
                    let name = profile.name.clone();
                    let overrides = profile.settings.clone();
                    self.launcher.inherited_settings = self.launcher.settings.clone();
                    self.launcher.edit_settings =
                        overrides.apply(&self.launcher.inherited_settings);
                    self.launcher.edit_overrides = overrides;
                    self.launcher.inherited_from = Vec::new();
                    self.launcher.edit_name = trf("{} settings", &[&name]);
                    self.launcher.go(Screen::ProfileSettings(id));
                }
            }
            Command::SaveProfile(id) => {
                // The page's changes go into the profile before it is written.
                let overrides = self.launcher.edit_overrides.clone();
                if let Some(profile) = self
                    .launcher
                    .profiles
                    .entries
                    .iter_mut()
                    .find(|p| p.id == id)
                {
                    profile.settings = overrides;
                }
                self.command(Command::SaveProfiles);
            }
            Command::SaveProfiles => {
                if let Err(e) = self.store.save_profiles(&self.launcher.profiles) {
                    logf!("saving profiles failed: {e}");
                    self.launcher
                        .message(tr("Could not save profiles"), e.to_string());
                }
            }
            Command::ToggleFavourite(entry) => {
                nightjar_policy::console::toggle_favourite(&mut self.launcher.favourites, entry);
                if let Err(e) = self.store.save_favourites(&self.launcher.favourites) {
                    self.save_failed("favourites", &e);
                }
            }
            Command::SetHidden { games, hidden } => {
                if nightjar_policy::console::set_hidden(
                    &mut self.launcher.hidden_games,
                    games,
                    hidden,
                ) && let Err(e) = self.store.save_hidden_games(&self.launcher.hidden_games)
                {
                    self.save_failed("hidden games", &e);
                }
            }
            Command::SetDeviceHidden { key, hidden } => self.set_device_hidden(key, hidden),
            Command::Shortcuts => self.launcher.open(Screen::Shortcuts),
            Command::SaveShortcuts => {
                self.save_shortcuts();
            }
            Command::SaveHdrCalibration(volume) => {
                self.launcher.hdr_calibration_store.set(
                    &self.launcher.current_display_id,
                    &self.launcher.current_display_name,
                    volume,
                );
                match self
                    .store
                    .save_hdr_calibrations(&self.launcher.hdr_calibration_store)
                {
                    Ok(()) => self.launcher.toast(tr("HDR calibration saved.")),
                    Err(e) => self.save_failed("the calibration", &e),
                }
            }
            Command::ClearHdrCalibration => {
                self.launcher
                    .hdr_calibration_store
                    .remove(&self.launcher.current_display_id);
                match self
                    .store
                    .save_hdr_calibrations(&self.launcher.hdr_calibration_store)
                {
                    Ok(()) => self.launcher.toast(tr("HDR calibration cleared.")),
                    Err(e) => self.save_failed("the calibration", &e),
                }
            }
            Command::SearchAgain => {
                if !self.hosts.search_again() {
                    self.launcher
                        .toast(tr("Can’t search this network for PCs").to_owned());
                }
            }
            Command::Quit => self.quit = true,
            Command::RestoreWebosGameMode => self.rooted.restore(),
            Command::DiscardWebosGameModeRestore => self.rooted.discard(),
            Command::OpenOnStart(game) => {
                if let Err(error) =
                    nightjar_desktop_ui::open_play::choose(&mut self.launcher, &self.store, game)
                {
                    self.save_failed("settings", &error);
                }
            }
            // Game facts and sign-in are the desktop's.
            Command::SetSignIn(_)
            | Command::SetGameInfoKeys(_)
            | Command::WantFacts(_)
            | Command::StoreFacts { .. }
            | Command::IgdbFacts(_)
            | Command::PinPassed
            | Command::PinCancelled => {}
            // No browser to open a page in: its address, to open elsewhere.
            Command::OpenWebUi(url) => self.launcher.message(tr("Open on another device"), url),
            Command::OpenGuide(page) => self
                .launcher
                .message(tr("Open on another device"), format!("{GUIDES}{page}")),
            Command::OpenSource => self
                .launcher
                .message(tr("Open on another device"), ABOUT_SOURCE),
            _ => self.unavailable(),
        }
    }

    fn set_device_hidden(&mut self, key: String, hidden: bool) {
        let keys = self.launcher.device_visibility(key, hidden);
        match self.store.save_hidden_devices(&keys) {
            Ok(()) => self.launcher.saved_device_visibility(keys),
            Err(e) => self.save_failed("hidden devices", &e),
        }
    }

    /// Waking a PC, a step at a time: packets again every few seconds until it answers, and a card
    /// with Retry when it never does.
    pub(super) fn wake_step(&mut self, now: Instant) {
        let Some(id) = self.waking.host() else {
            return;
        };
        let (Some(uuid), Some(reach)) = (self.uuid_of(id), self.model.get(id).map(|h| h.reach))
        else {
            // Removed meanwhile.
            self.waking.end();
            self.dirty = true;
            return;
        };
        let Some(waking) = self.waking.current() else {
            return;
        };
        let run = waking.run;
        match waking.wait.next(reach == Reach::Online, now) {
            WakeStep::Send => self.hosts.wake(&uuid, id, run),
            WakeStep::Wait => {}
            WakeStep::Online => {
                self.waking.end();
                self.dirty = true;
                return;
            }
            WakeStep::TimedOut => {
                self.waking.end();
                let name = self.host_name(id);
                self.launcher.ask_after(wake_timed_out(id, &name));
                self.dirty = true;
                return;
            }
        }
        // An absent PC is asked only every 12 seconds otherwise, too long to look at a spinner.
        if wake_check_due(&mut self.wake_checked, now) {
            self.hosts.refresh(&uuid);
        }
    }

    /// The packets of wake `run` could not go out: that wake ends, saying why.
    pub(super) fn wake_not_sent(&mut self, host: u64, run: u64, error: String) {
        logf!("wake: {error}");
        if self.waking.failed(host, run) {
            self.launcher.ask_after(Dialog::WakeFailed {
                host,
                title: tr("Could not wake the PC").to_owned(),
                body: error,
            });
            self.dirty = true;
        }
    }

    /// Draws the open page again once its worker has an answer.
    fn page_waker(&self) -> nightjar_desktop_config::hosts_types::Waker {
        let tx = self.tx.clone();
        std::sync::Arc::new(move || {
            send_event(&tx, Event::PageAnswered);
        })
    }

    pub(super) fn host_name(&self, id: u64) -> String {
        self.model
            .get(id)
            .map(|h| h.display_name().to_owned())
            .unwrap_or_default()
    }

    /// The token time an offer kept, or the interface's monotonic copy of it.
    fn handed_at(
        &mut self,
        ask: u64,
        at: nightjar_desktop_ui::hosts_model::Handed,
    ) -> nightjar_core::hosts::power::Handed {
        self.handed
            .remove(&ask)
            .unwrap_or_else(|| nightjar_core::hosts::power::Handed::from_instant(at.0))
    }

    /// Asks the PC for a sleep (`action: None`) or power token, or spends one, on a worker.
    fn power(
        &mut self,
        host: u64,
        ask: u64,
        action: Option<nightjar_core::http::PcPower>,
        token: Option<(String, nightjar_core::hosts::power::Handed)>,
    ) {
        let Some(uuid) = self.uuid_of(host) else {
            return;
        };
        let name = self.host_name(host);
        let client = self.hosts.client(&uuid);
        let send = crate::power::sender(self.tx.clone());
        std::thread::spawn(move || {
            crate::power::run(client, uuid, ask, name, action, token, |answer| {
                send(answer);
                crate::sdl::wake();
            });
        });
    }

    /// Runs a Disconnect or Terminate tile on a worker; its answer is `Event::ControlAction`.
    fn control_action(&mut self, host: u64, app_id: i32) {
        let Some(uuid) = self.uuid_of(host) else {
            return;
        };
        let Some(Apps::Loaded(apps)) = self.model.get(host).map(|h| &h.apps) else {
            return;
        };
        let Some(app) = apps.iter().find(|a| a.id == app_id).cloned() else {
            return;
        };
        let client = self.hosts.selected_client(&uuid);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = client.and_then(|client| stream::control_action(&client, &app));
            send_event(&tx, Event::ControlAction { uuid, result });
        });
    }

    /// Approves (with the PIN the device shows) or denies a device waiting to pair with the PC.
    fn answer_pairing(&mut self, host: u64, request: String, name: String, pin: Option<String>) {
        let Some(uuid) = self.uuid_of(host) else {
            return;
        };
        let client = self.hosts.client(&uuid);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let denied = pin.is_none();
            let result = client.and_then(|c| {
                match &pin {
                    Some(pin) => c.approve_pairing(&request, pin).map(|_| ()),
                    None => c.deny_pairing(&request).map(|_| ()),
                }
                .map_err(|e| e.to_string())
            });
            send_event(
                &tx,
                Event::PairingAnswer {
                    uuid,
                    request,
                    name,
                    denied,
                    result,
                },
            );
        });
    }

    /// A per-PC or per-game setting changed in the interface: written to `hosts.json`, which the
    /// engine's host manager then reads again.
    fn apply_record_command(&mut self, command: Command) {
        match command {
            // What the PC's or the game's settings page edited, into its record, as the desktop does.
            Command::SaveHostSettings(host) => {
                let overrides = &self.launcher.edit_overrides;
                if let Some(h) = self.model.get_mut(host) {
                    h.record.settings = (!overrides.is_empty()).then(|| overrides.clone());
                    h.record.save_pc_maps(self.launcher.edit_maps.clone());
                }
                self.tip_due.now = true;
            }
            Command::SaveAppSettings(host) => {
                if let (Some(h), Some(app)) =
                    (self.model.get_mut(host), self.launcher.editing_app.as_ref())
                {
                    h.record.save_app_settings(
                        &app.uuid,
                        app.id,
                        self.launcher.edit_overrides.clone(),
                    );
                    let maps = self.launcher.edit_maps.clone();
                    h.record.save_game_maps(&app.uuid, app.id, maps);
                }
            }
            Command::RenameGameProfile { id, old, name } => {
                for h in &mut self.model.list {
                    h.record.rename_app_profile(id, &old, &name);
                }
            }
            Command::SetGameProfile { host, app, profile } => {
                if let Some(h) = self.model.get_mut(host) {
                    let chosen = self
                        .launcher
                        .profiles
                        .entries
                        .iter()
                        .find(|p| Some(p.id) == profile);
                    h.record
                        .save_app_profile(&app.uuid, app.id, &app.name, chosen);
                }
            }
            Command::SetQuitOnLeave {
                host,
                uuid,
                id,
                enabled,
            } => {
                if let Some(h) = self.model.get_mut(host) {
                    h.record.set_quit_on_leave(&uuid, id, enabled);
                }
            }
            Command::WakeAddresses { host, macs } => {
                if let Some(h) = self.model.get_mut(host) {
                    h.record.own_wake_macs = macs;
                }
            }
            _ => {}
        }
        self.save_records();
    }

    /// Writes the PCs' records, which the engine's host manager then reads again.
    pub(super) fn save_records(&mut self) {
        let records: Vec<_> = self.model.list.iter().map(|h| h.record.clone()).collect();
        let saved = self
            .hosts
            .save_and_reload(|| self.store.save_hosts(&records));
        if let Err(e) = saved {
            self.hosts.keep_unsaved(&records);
            self.save_failed("the PCs", &e);
        }
    }

    /// The bitrate the next start of the running game begins with; None where the settings hold
    /// PyroWave's, which the TV does not play, where the PC took the number for its encoder's, or
    /// where this TV would not let a start keep it.
    pub(super) fn next_start_kbps(&self) -> Option<u32> {
        if !self.overlay.rates.counts_as_start() {
            return None;
        }
        let (running, spec) = (self.running.as_ref()?, self.running_launch?);
        let pc = &self.model.get(spec.host)?.record;
        let settings = start_settings(
            &self.launcher,
            pc,
            &running.app_uuid,
            spec.app,
            &running.app_name,
        );
        if settings.codec.is_pyrowave() {
            return None;
        }
        let options =
            StreamOptions::from_settings(&settings, self.launcher.display, self.multichannel);
        options.next_start_kbps(older_limit(), running.bitrate_kbps)
    }

    /// The player keeps the bitrate set in this stream for the next ones, as on the desktop.
    pub(super) fn keep_start_bitrate(&mut self) {
        let (Some(running), Some(spec)) = (self.running.as_ref(), self.running_launch) else {
            return;
        };
        let (kbps, uuid) = (running.bitrate_kbps, running.app_uuid.clone());
        let launcher = &mut self.launcher;
        let network = launcher.network.kind(&launcher.profiles.home_wifi);
        let game = self
            .model
            .get(spec.host)
            .and_then(|h| h.record.app_profile(&uuid, spec.app, &running.app_name));
        let profile = launcher
            .profiles
            .for_game(game, None, network)
            .map(|p| p.id);
        match keep_start_bitrate(
            kbps,
            (&uuid, spec.app),
            self.model.get_mut(spec.host).map(|h| &mut h.record),
            launcher
                .profiles
                .entries
                .iter_mut()
                .find(|p| Some(p.id) == profile),
            &mut launcher.settings,
        ) {
            StartBitrateLayer::Game | StartBitrateLayer::Pc => self.save_records(),
            StartBitrateLayer::Profile => {
                if let Err(e) = self.store.save_profiles(&self.launcher.profiles) {
                    self.save_failed("profiles", &e);
                }
            }
            StartBitrateLayer::Main => self.save_settings(),
        }
    }

    /// The PC said that another device plays: the start `spec` asks the player first when it is
    /// this very game, and goes on otherwise.
    pub(super) fn played_elsewhere(&mut self, spec: LaunchSpec, read: &StreamMove) {
        let Some(host) = self.model.get(spec.host) else {
            return;
        };
        match after_who_plays(host, spec, read) {
            WhoPlays::Ask(dialog) => self.launcher.ask_after(dialog),
            WhoPlays::Start(spec) => self.launch(spec.host, spec.app, spec.intent),
        }
    }

    pub(super) fn launch(&mut self, host: u64, app_id: i32, intent: LaunchIntent) {
        self.launch_with(host, app_id, intent, None, None);
    }

    /// [`Self::launch`], or with `recovery` the automatic way back into a stream that dropped.
    pub(super) fn launch_with(
        &mut self,
        host: u64,
        app_id: i32,
        intent: LaunchIntent,
        recovery: Option<Recovery>,
        pause: Option<Box<stream::PauseStart>>,
    ) {
        if self.connecting.is_some() || self.running.is_some() {
            return;
        }
        if !may_start(self.background) {
            logf!("another app is in front: the game is not started");
            return;
        }
        let Some(h) = self.model.get(host) else {
            return;
        };
        let Some(uuid) = self.uuid_of(host) else {
            return;
        };
        let Some(app) = app_to_launch(h, app_id, intent.resume_only) else {
            self.launcher.message(
                tr("The stream could not start"),
                tr("The PC’s app list has no entry for this game."),
            );
            return;
        };
        let intent = LaunchIntent {
            control_tile: app.control != AppControl::None,
            ..intent
        };
        let Some(endpoint) = self.hosts.endpoint(&uuid) else {
            return;
        };
        let settings = start_settings(&self.launcher, &h.record, &app.uuid, app.id, &app.name);
        let mut options =
            StreamOptions::from_settings(&settings, self.launcher.display, self.multichannel);
        let input_only = app.role(false) == AppRole::InputOnly;
        if input_only {
            options.for_input_only();
        }
        let older_limit = older_limit();
        let legacy_adjusted =
            older_limit.is_some_and(|limit| options.limit_to_legacy_for(&settings, limit));
        let saved_kbps = options.bitrate_kbps;
        if let Some(recovery) = &recovery {
            recovery.keep_bitrate(&mut options);
            if recovery.backoff.video_tried() {
                options.simplify_picture(&settings);
            }
        }
        self.tip_due.temporary_settings =
            options.bitrate_kbps != saved_kbps || options.hides_picture_choice(&settings);
        let recovering = recovery.is_some();
        // Chosen on another device: the TV has no PyroWave decoder, and says so (below).
        let pyrowave = settings.codec.is_pyrowave();
        let (width, height, fps, bitrate_kbps) = (
            options.width,
            options.height,
            options.fps,
            options.bitrate_kbps,
        );
        // The controllers and mouse/keyboard modes follow this PC's and game's own settings.
        self.pads.configure(&settings);
        self.stream_mouse_mode = settings.mouse_mode;
        self.stream_mouse_speed = crate::input::MouseSpeed::new(settings.mouse_speed);
        self.stream_mouse_nav_buttons = settings.mouse_nav_buttons;
        self.stream_controllers_off =
            controllers_off(&self.launcher, &h.record, &app.uuid, app.id, &app.name);
        self.stream_capture_system_keys = settings.capture_system_keys;
        self.stream_follows_text = settings.keyboard_follows_text_fields;
        self.stream_auto_reconnect = settings.auto_reconnect;
        self.stream_shows = StreamShows::of(&settings);
        logf!(
            "launch {} on {}: {}x{}@{} {} kbps {}",
            app.name,
            h.display_name(),
            options.width,
            options.height,
            options.fps,
            options.bitrate_kbps,
            options.codec_name()
        );
        // Until the Control Center was opened once on this TV, the connecting screen says how.
        // Not on the way back into a stream.
        let hint =
            (!self.launcher.settings.control_center_opened && !intent.resume_only && !input_only)
                .then(|| {
                    let pads = self.pads.start_back_count();
                    stream_controls_hint(self.input_source, pads, settings.capture_system_keys)
                });
        let names_other_device = h.info.as_ref().is_some_and(|info| {
            info.capabilities
                .has(nightjar_policy::http::Feature::ContinueHere)
        });
        let wants_controller = !recovering && app.role(false) == AppRole::Stream;
        self.next_session_id += 1;
        let session_id = self.next_session_id;
        let interrupt = Interrupt::default();
        self.connecting = Some(Connecting {
            session_id,
            view: ConnectingView {
                app: app.name.clone(),
                host: h.display_name().to_owned(),
                stage: en("Connecting").to_owned(),
                host_id: host,
                app_id,
                notice: controller_notice(wants_controller, self.pads.misses_one()),
                hint,
            },
            interrupt: interrupt.clone(),
            launch: LaunchSpec {
                host,
                app: app_id,
                intent,
            },
            recovering,
            guarded: pause.is_some(),
            wants_controller,
            mode: settings_line((width, height, fps, bitrate_kbps)),
            pending_events: Vec::new(),
        });
        let auto_rate = settings.bitrate_kbps == 0
            && !settings.lower_bitrate.keeps()
            && !pyrowave
            && !recovering
            && !intent.join_running
            && app.role(false) == AppRole::Stream;
        let request = stream::Request {
            session_id,
            uuid: uuid.clone(),
            auto_rate,
            measured: (auto_rate && self.launcher.settings.stream_tips)
                .then(|| (self.store.dir().to_owned(), h.record.server_id().to_owned())),
            address: endpoint.address,
            http_port: endpoint.port,
            app,
            options,
            hdr_calibration: self
                .launcher
                .hdr_calibration_store
                .get(&self.launcher.current_display_id),
            gamepad_mask: self.pads.launch_mask(),
            intent,
            pause,
            names_other_device,
            recovery: recovery.map(|r| r.backoff),
            dualsense_hub: self.pads.dualsense_hub(),
        };
        self.hdr_cal.close();
        if self.launcher.screen == Screen::HdrCalibration {
            // It draws over the connecting screen.
            self.launcher.leave_subpage();
        }
        stream::start(
            self.hosts.selected_client(&uuid),
            request,
            self.tx.clone(),
            interrupt,
        );
        self.dirty = true;
        if recovering || input_only {
            // The first start said what follows, and Remote Input shows no picture to speak of.
            return;
        }
        // One toast shows at a time, so what the start has to say goes in one.
        let mut notices = Vec::new();
        let adjusted = legacy_adjusted.then(|| {
            trf(
                "This TV plays H.264 with stereo sound. This stream runs at {}×{} and {} fps.",
                &[&width, &height, &fps],
            )
        });
        if let Some(adjusted) = adjusted.as_deref() {
            logf!(
                "legacy NDL v1 path: adjusted stream to {}x{}@{} H.264 stereo at {} kbps",
                width,
                height,
                fps,
                bitrate_kbps
            );
            notices.push(adjusted);
        } else if older_limit.is_none()
            && self.legacy_panel_limits
            && (settings.width == 0 || settings.height == 0 || settings.fps == 0)
        {
            logf!("panel: older webOS TV caps Native at 1080p and Automatic at 60 fps");
            notices.push(tr("On older webOS TVs, a stream uses up to 1080p at 60 fps unless you choose a resolution and a frame rate in Settings."));
        }
        if pyrowave && !legacy_adjusted {
            logf!("codec: PyroWave needs a GPU decoder this TV lacks; this stream uses Automatic");
            notices.push(tr(
                "PyroWave isn’t available on a TV: this stream uses Automatic.",
            ));
        }
        // Above 4K60 the TV's decoder may fall behind: logged at every start, toasted only when
        // stream warnings are opted in.
        if nightjar_desktop_ui::ui::tv_stream::stream_may_fall_behind(width, height, fps) {
            logf!("stream {width}x{height}@{fps} is above 4K60: the decoder may fall behind");
            notices.push(nightjar_desktop_ui::ui::tv_stream::fall_behind_warning());
        }
        // Always surface forced legacy setting adjustments even if connection warnings are hidden.
        if let Some(text) = pre_stream_warning_toast(
            settings.hide_connection_warnings && !legacy_adjusted,
            &notices,
        ) {
            self.toast(text);
        }
    }
}

/// What a TV with the older decoder path takes now; None on webOS 5 and later.
fn older_limit() -> Option<crate::decoder_limit::Limit> {
    crate::ndl::legacy().map(|ndl| crate::decoder_limit::older_path(ndl.reports_pictures()))
}

/// What a dropped stream takes along into its automatic reconnect.
pub(super) struct Recovery {
    pub(super) backoff: Backoff,
    /// The bitrate the stream had, or zero to use the setting that Undo just restored.
    pub(super) bitrate_kbps: u32,
    pub(super) bitrate_automatic: bool,
}

impl Recovery {
    /// The stream comes back with the bitrate it had, and with who chose it: the limit of an older
    /// TV ([`StreamOptions::limit_to_legacy`]) looks at both once more when it connects.
    pub(super) fn keep_bitrate(&self, options: &mut StreamOptions) {
        if self.bitrate_kbps == 0 {
            return;
        }
        options.bitrate_kbps = self.bitrate_kbps;
        options.bitrate_automatic = self.bitrate_automatic;
    }
}

/// What the run's first failed save tells the player (title, text); `told` keeps later ones quiet.
pub(super) fn save_failed_words(
    told: &mut bool,
    dir: &std::path::Path,
) -> Option<(&'static str, String)> {
    (!std::mem::replace(told, true)).then(|| {
        (
            tr("Changes could not be saved"),
            trf(
                "Nightjar could not write to {}. Changes apply until Nightjar closes, then go back to how they were; check that the folder is writable.",
                &[&dir.display()],
            ),
        )
    })
}

/// The connecting screen's line for a player with only the remote, in time to fetch a controller.
/// `wanted` is false where none is of use: an input-only session, a remote monitor, and the
/// automatic way back into a stream.
pub(super) fn controller_notice(wanted: bool, misses_one: bool) -> Option<String> {
    (wanted && misses_one).then(|| {
        tr("No controller is connected. Most games need one: plug it in, or pair it in the TV’s Bluetooth settings.").to_owned()
    })
}

/// Joins pre-stream warning notices into a toast only when warnings are explicitly enabled.
pub(super) fn pre_stream_warning_toast(hide_warnings: bool, notices: &[&str]) -> Option<String> {
    (!hide_warnings && !notices.is_empty()).then(|| notices.join(" "))
}
