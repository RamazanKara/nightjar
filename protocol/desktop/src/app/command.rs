//! What a launcher page asks the app to do: `App::command`, one arm per `ui::Command`.

use super::*;

/// Remember the explicit retry before its worker can answer on the next drain.
/// Background polls never come here, and online refreshes keep their own progress.
pub(super) fn refresh_pc(hosts: &mut Hosts, launcher: &mut Launcher, id: u64) -> bool {
    let Some(pc) = hosts.get(id) else {
        return false;
    };
    let retry = pc.reach != hosts::Reach::Online;
    if retry && pc.checking {
        return false;
    }
    if retry && hosts.identity().is_none() {
        launcher.toast(tr(
            "This device’s pairing key is not ready yet. Try again in a moment.",
        ));
        return false;
    }
    hosts.check_now(id);
    if retry && let Some(pc) = hosts.get(id) {
        if !pc.checking {
            launcher.toast(tr("The page could not start its worker."));
            return false;
        }
        launcher.pc_recheck_started(id, &pc.record.unique_id);
    }
    true
}

pub(super) fn library_running_for_quit(pc: Option<&hosts::Host>) -> bool {
    pc.is_some_and(|pc| pc.native.library_running())
}

impl App {
    fn running_app_changed(&mut self) {
        self.launcher.message(
            tr("The running app changed"),
            tr("The PC runs another app now. Check the screen and try again."),
        );
    }

    /// Saves the keyboard shortcuts with the controller combos that still fit them, and tells the
    /// controllers, which a running stream listens to.
    pub(super) fn save_shortcuts(&mut self) -> std::io::Result<()> {
        let before = self.store.shortcuts_before_change();
        if self.launcher.follow_wheel_shortcuts(&before.data) {
            self.command(Command::SaveSettings);
        }
        self.launcher.keep_fitting_combos();
        self.pads.set_shortcuts(self.launcher.combo_shortcuts());
        self.store.save_shortcuts(&self.launcher.shortcuts)?;
        match &self.launcher.pad_shortcuts {
            Some(combos) => self.store.save_pad_shortcuts(combos),
            None => Ok(()),
        }
    }

    pub(super) fn request_local_power(&mut self, offer: power::Offer) {
        // One at a time: a second confirm while logind waits on its password is dropped.
        if self.power_request.is_none() {
            eprintln!("nightjar: {:?} this PC", offer.action);
            self.power_request = Some((offer, power::request(offer, self.waker.clone())));
        }
    }

    pub(crate) fn command(&mut self, command: Command) {
        match command {
            Command::PinPassed => match self.pin_pending.take() {
                Some(PinPending::Launch {
                    host,
                    app,
                    resume,
                    kind,
                    from,
                }) => self.launch(host, app, resume, kind, from),
                Some(PinPending::QuitAndLaunch {
                    host,
                    app,
                    named,
                    target,
                }) => {
                    // A PIN can stay open through a switch, even back to the same game.
                    if self
                        .hosts
                        .get(host)
                        .is_some_and(|pc| pc.quit_target().is_ok_and(|now| now == target))
                    {
                        self.command(Command::QuitAndLaunch { host, app, named });
                    } else {
                        self.forget_pin_grant();
                        self.running_app_changed();
                    }
                }
                Some(PinPending::ContinueHere { host, app }) => self.hosts.continue_here(host, app),
                Some(PinPending::Split { setup, side }) => {
                    // The answer is kept with the start, which asks for the other side's PC next.
                    self.forget_pin_grant();
                    self.start_split_or_say(*setup, side + 1);
                }
                None => {}
            },
            Command::PinCancelled => {
                eprintln!("nightjar: stream start cancelled at the PIN");
                if let Some(
                    PinPending::Launch {
                        from: LaunchFrom::CommandLine,
                        ..
                    }
                    | PinPending::Split { .. },
                ) = self.pin_pending.take()
                    && let Some(cli) = self.cli.as_mut()
                {
                    cli.cancel();
                }
            }
            Command::Quit => self.running = false,
            Command::OpenOnStart(game) => self.open_play_choose(game),
            Command::SetSignIn(on) => self.sign_in_set(on),
            Command::CopyPlayLink(game) => self.copy_play_link(&game),
            Command::CreateShortcut { host, app } => {
                if let Some(pc) = self.hosts.get(host) {
                    let target = crate::game_shortcut::Target {
                        pc: pc.display_name().to_owned(),
                        host: pc.record.unique_id.clone(),
                        app: if app.uuid.is_empty() {
                            app.name.clone()
                        } else {
                            app.uuid
                        },
                        title: app.name,
                    };
                    self.game_shortcut =
                        Some(crate::game_shortcut::create(target, self.waker.clone()));
                }
            }
            Command::SetGameInfoKeys(keys) => {
                if keys != self.hosts.game_info_keys() {
                    // Never the keys themselves in the log.
                    if let Err(e) = crate::game_info::save_keys(self.store.dir(), &keys) {
                        eprintln!(
                            "nightjar: artwork and game info keys not saved: {}",
                            e.kind()
                        );
                    }
                    self.hosts.set_game_info_keys(keys);
                }
            }
            Command::WantFacts(games) => self.hosts.want_facts(games),
            Command::StoreFacts { id, fetch } => self.hosts.store_lookup(id, fetch),
            Command::IgdbFacts(game) => self.hosts.igdb_lookup(game),
            Command::Power(offer) => self.request_local_power(offer),
            Command::ResolveHubConflict { host, choice } => {
                self.hosts.resolve_hub_conflict(host, choice)
            }
            Command::Launch { host, app, resume } => self.read_then_start(host, app, resume, false),
            Command::LaunchUnasked { host, app, resume } => {
                self.launch(host, app, resume, LaunchKind::Stream, LaunchFrom::Launcher)
            }
            Command::StreamTooAfterFailedMove { host, app } => {
                self.read_then_start(host, app, true, true)
            }
            Command::StreamHereToo { host, app, resume } => self.launch(
                host,
                app,
                resume,
                LaunchKind::stream_here_too(resume),
                LaunchFrom::Launcher,
            ),
            // The press ends another device's stream: the PIN comes before it, not at the start after it.
            Command::ContinueHere { host, app } => {
                if !self.pin_holds(host, PinPending::ContinueHere { host, app }) {
                    self.hosts.continue_here(host, app);
                }
            }
            Command::LaunchInputOnly { host, app, resume } => self.launch(
                host,
                app,
                resume,
                LaunchKind::SmallInputOnly,
                LaunchFrom::Launcher,
            ),
            Command::MicOnly { host } => self.launch(
                host,
                AUDIO_ONLY_APP_ID,
                false,
                LaunchKind::AudioOnly(stream::AudioOnly::Microphone),
                LaunchFrom::Launcher,
            ),
            Command::SpeakersOnly { host } => self.launch(
                host,
                AUDIO_ONLY_APP_ID,
                false,
                LaunchKind::AudioOnly(stream::AudioOnly::Speakers),
                LaunchFrom::Launcher,
            ),
            Command::ToggleFavourite(entry) => {
                config::toggle_favourite(&mut self.launcher.favourites, entry);
                if let Err(e) = self.store.save_favourites(&self.launcher.favourites) {
                    eprintln!("nightjar: could not save favourites: {e}");
                }
            }
            Command::SetDeviceHidden { key, hidden } => self.set_device_hidden(key, hidden),
            Command::SetHidden { games, hidden } => {
                if config::set_hidden(&mut self.launcher.hidden_games, games, hidden)
                    && let Err(e) = self.store.save_hidden_games(&self.launcher.hidden_games)
                {
                    eprintln!("nightjar: could not save hidden games: {e}");
                }
            }
            Command::QuitApp { host, named } => {
                let pc = self.hosts.get(host);
                let now = pc.and_then(|h| h.running_app());
                let library_running = library_running_for_quit(pc);
                match console::recheck_quit(named, now, library_running) {
                    console::Running::Changed => self.running_app_changed(),
                    // It quit meanwhile: read the PC again so its Quit game goes too.
                    console::Running::Gone => self.hosts.poll_one(host),
                    console::Running::Same => {
                        if let Some(pc) = pc {
                            self.hosts.quit_app(host, pc.quit_target());
                        }
                    }
                }
            }
            Command::RememberHome { host, work } => {
                if (self.hosts.offers_workstation_workspaces(host)
                    || self.hosts.offers_workstation_control(host))
                    && let Some(pc) = self.hosts.get_mut(host)
                    && pc.record.last_home_work != work
                {
                    pc.record.last_home_work = work;
                    self.save_hosts();
                }
            }
            Command::ReadLaunchMonitors(host) => self.hosts.read_launch_monitors(host),
            Command::PickMonitor { host, monitor } => {
                if let Some(pc) = self.hosts.get_mut(host)
                    && pc.record.launch_monitor != monitor
                {
                    pc.record.launch_monitor = monitor;
                    self.save_hosts();
                }
            }
            Command::RenameGameProfile { id, old, name } => {
                for h in &mut self.hosts.list {
                    h.record.rename_app_profile(id, &old, &name);
                }
                self.save_hosts();
            }
            Command::SetGameProfile { host, app, profile } => {
                if let Some(h) = self.hosts.get_mut(host) {
                    let chosen = self
                        .launcher
                        .profiles
                        .entries
                        .iter()
                        .find(|p| Some(p.id) == profile);
                    h.record
                        .save_app_profile(&app.uuid, app.id, &app.name, chosen);
                    self.save_hosts();
                }
            }
            Command::SetQuitOnLeave {
                host,
                uuid,
                id,
                enabled,
            } => {
                if let Some(h) = self.hosts.get_mut(host) {
                    h.record.set_quit_on_leave(&uuid, id, enabled);
                    self.save_hosts();
                }
            }
            Command::ControlAction { host, app } => self.hosts.control_action(host, app),
            Command::QuitAndLaunch { host, app, named } => {
                // The PC may run another app than the prompt named: look again before closing anything.
                let pc = self.hosts.get(host);
                let now = pc.and_then(|h| h.running_app());
                let library_running = library_running_for_quit(pc);
                match console::recheck_quit(named, now, library_running) {
                    console::Running::Changed => self.running_app_changed(),
                    console::Running::Gone => {
                        // No quit granted the PIN, so the ordinary launch still asks for it.
                        self.launch(host, app, false, LaunchKind::Stream, LaunchFrom::Launcher)
                    }
                    console::Running::Same => {
                        let Some(pc) = pc else { return };
                        let Ok(target) = pc.quit_target() else {
                            self.running_app_changed();
                            return;
                        };
                        // Quitting is part of this start, so keep its confirmation through the PIN.
                        if self.pin_holds(
                            host,
                            PinPending::QuitAndLaunch {
                                host,
                                app,
                                named,
                                target: target.clone(),
                            },
                        ) {
                            return;
                        }
                        self.pending_launch = Some((host, app));
                        self.hosts.quit_app(host, Ok(target));
                    }
                }
            }
            Command::ConfirmReplace | Command::PauseAndPlay => {
                if let Some(mut plan) = self.pending_replace.take() {
                    if self.launch_pending() {
                        eprintln!(
                            "nightjar: another launch is under way; not launching app {} again",
                            plan.app.id
                        );
                        return;
                    }
                    if matches!(command, Command::PauseAndPlay) {
                        if plan.pause_and_play.is_none() {
                            return;
                        }
                        // A guarded launch can neither resume nor approve quitting the first game.
                        plan.confirm_replace = false;
                        plan.resume = false;
                        plan.start_or_resume = false;
                    } else {
                        plan.pause_and_play = None;
                        plan.confirm_replace = true;
                    }
                    self.refresh_plan(&mut plan);
                    let stopping = self.take_stopping();
                    self.begin_attempt(*plan, stopping);
                }
            }
            Command::Pair(host) => {
                let Some(pc) = self.hosts.get(host) else {
                    return;
                };
                if pc.info.as_ref().is_some_and(|info| info.access_ended()) {
                    self.launcher.access_ended();
                    return;
                }
                if pc.paired() && !self.hosts.renewed(host) {
                    // A start was refused as not paired before the next poll could notice: the PC is
                    // asked again, and its answer opens the pairing (`pair_added_step`).
                    self.pair_when_answered(host);
                    self.hosts.poll_one(host);
                    return;
                }
                if let Some(why) = pc.pairing_blocked() {
                    self.launcher.pair_failed(host, why, false);
                    return;
                }
                let pin = hosts::random_pin();
                self.launcher.ask(Dialog::Pairing {
                    host,
                    pin: pin.clone(),
                });
                self.hosts.pair(host, pin, None);
            }
            Command::PairAgain(host) => {
                let Some(pc) = self.hosts.get(host) else {
                    return;
                };
                // A card of its own, so the pairing with the old PC stays until the new one is
                // made: this can be another PC after all.
                let (address, port) = (pc.record.address.clone(), pc.record.http_port);
                let new = self.hosts.add_typed(&address, Some(port));
                let known = self
                    .hosts
                    .get(new)
                    .filter(|pc| pc.paired() && pc.reach == hosts::Reach::Online);
                if let Some(known) = known {
                    let words = trf("{} is online.", &[&known.display_name()]);
                    self.launcher.toast(words);
                    // It may have paired before without taking this card's place.
                    self.hosts.refresh_native(new, true);
                    self.take_over_soon(host, new);
                    return;
                }
                self.pair_again = Some((host, new));
                self.pair_when_answered(new);
                self.save_hosts();
            }
            Command::PairOtp {
                host,
                pin,
                passphrase,
            } => {
                let Some(pc) = self.hosts.get(host).filter(|pc| !pc.paired()) else {
                    return;
                };
                if let Some(why) = pc.pairing_blocked() {
                    self.launcher.pair_failed(host, why, true);
                    return;
                }
                self.launcher.ask(Dialog::Pairing {
                    host,
                    pin: String::new(),
                });
                self.hosts.pair(host, pin, Some(passphrase));
            }
            Command::ApprovePairing {
                host,
                request,
                name,
                pin,
            } => self.hosts.approve_pairing(host, request, name, pin),
            Command::DenyPairing {
                host,
                request,
                name,
            } => self.hosts.deny_pairing(host, request, name),
            Command::Wake(host) => {
                self.hosts
                    .set_wake_on_lan(self.launcher.wake_enabled_for(None));
                let host_record = self.hosts.get(host).map(|h| &h.record);
                if !self.launcher.wake_enabled_for(host_record) {
                    self.launcher.notify(
                        tr("Could not wake the PC"),
                        tr("Wake-on-LAN is turned off in Settings."),
                    );
                    return;
                }
                if self.waking.start(host, Instant::now()) {
                    let run = self.waking.current().map_or(0, |w| w.run);
                    match self.hosts.start_wake(host, run) {
                        hosts::WakeStart::Lan => {
                            self.away_wake.clear();
                            self.wake_step();
                        }
                        hosts::WakeStart::Relay { initial_status } => {
                            self.away_wake.begin(initial_status);
                        }
                        hosts::WakeStart::NoRelay { name } => {
                            self.waking.end();
                            self.away_wake.clear();
                            self.launcher.notify(
                                tr("Could not wake the PC"),
                                hosts::wake_relay::no_relay_message(&name),
                            );
                        }
                        hosts::WakeStart::Away { body } => {
                            self.waking.end();
                            self.away_wake.clear();
                            self.launcher.ask(Dialog::WakeFailed {
                                host,
                                title: tr("Could not wake the PC").to_owned(),
                                body,
                            });
                        }
                        hosts::WakeStart::Disabled => {
                            self.waking.end();
                            self.away_wake.clear();
                            self.launcher.notify(
                                tr("Could not wake the PC"),
                                tr("Wake-on-LAN is turned off in Settings."),
                            );
                        }
                        hosts::WakeStart::Missing => {
                            self.waking.end();
                            self.away_wake.clear();
                        }
                    }
                }
            }
            Command::CancelWake => {
                self.hosts.cancel_wake();
                self.waking.end();
                self.away_wake.clear();
                self.launcher.refocus();
                // A start from the command line waits for this wake, and ends with it.
                if let Some(cli) = self.cli.as_mut() {
                    cli.cancel();
                }
            }
            Command::SleepOffer { host, ask } => self.hosts.sleep_offer(host, ask),
            Command::Sleep {
                host,
                ask,
                token,
                at,
                both,
            } => {
                let at = self
                    .pending_power_handed
                    .remove(&ask)
                    .unwrap_or_else(|| hosts::Handed::from_instant(at.0));
                self.hosts.sleep(host, ask, token, at, both);
            }
            Command::PcPowerOffer { host, ask, action } => {
                self.hosts.pc_power_offer(host, ask, action)
            }
            Command::PcPower {
                host,
                ask,
                action,
                token,
                at,
            } => {
                let at = self
                    .pending_power_handed
                    .remove(&ask)
                    .unwrap_or_else(|| hosts::Handed::from_instant(at.0));
                self.hosts.pc_power(host, ask, action, token, at);
            }
            Command::InstallUpdate { host } => self.hosts.install_update(host),
            Command::SetUpUsb { host } => self.hosts.set_up_usb(host),
            Command::LookAtUsb => self.look_at_usb(),
            Command::PrepareUsb { at } => self.prepare_usb(at),
            Command::GiveUsbDevicesBack => {
                #[cfg(windows)]
                nightjar_desktop_media::usb_windows::give_back_in_background();
            }
            Command::RestoreWebosGameMode | Command::DiscardWebosGameModeRestore => {}
            Command::Rename { host, alias } => {
                if rename_host(&mut self.hosts, &self.store, host, &alias).is_err() {
                    self.save_failed();
                }
            }
            Command::WakeAddresses { host, macs } => {
                if self.hosts.set_own_wake_macs(host, macs) {
                    self.save_hosts();
                }
            }
            Command::PinAddress { host, address } => {
                if self.hosts.pin_address(host, address.as_deref()) {
                    self.save_hosts();
                    self.hosts.poll_one(host);
                }
            }
            Command::Tip(action) => self.tip_action(action),
            Command::HostSettings(id) => {
                if let Some(host) = self.hosts.get(id) {
                    self.launcher.open_host_settings(id, &host.ui_view());
                }
            }
            Command::SaveHostSettings(id) => {
                if let Some(host) = self.hosts.get_mut(id) {
                    host.record.settings = (!self.launcher.edit_overrides.is_empty())
                        .then(|| self.launcher.edit_overrides.clone());
                    host.record.save_pc_maps(self.launcher.edit_maps.clone());
                    self.save_hosts();
                    self.refresh_tip();
                }
            }
            Command::AppSettings { host: id, app } => {
                if let Some(host) = self.hosts.get(id) {
                    self.launcher.open_app_settings(id, &host.ui_view(), app);
                }
            }
            Command::SaveAppSettings(id) => {
                if let (Some(host), Some(app)) =
                    (self.hosts.get_mut(id), self.launcher.editing_app.as_ref())
                {
                    host.record.save_app_settings(
                        &app.uuid,
                        app.id,
                        self.launcher.edit_overrides.clone(),
                    );
                    let maps = self.launcher.edit_maps.clone();
                    host.record.save_game_maps(&app.uuid, app.id, maps);
                    self.save_hosts();
                }
            }
            Command::ProfileSettings(id) => {
                if let Some(profile) = self.launcher.profiles.entries.iter().find(|p| p.id == id) {
                    self.launcher.inherited_settings = self.launcher.settings.clone();
                    self.launcher.edit_overrides = profile.settings.clone();
                    self.launcher.edit_settings =
                        profile.settings.apply(&self.launcher.inherited_settings);
                    self.launcher.inherited_from = Vec::new();
                    self.launcher.edit_name = trf("{} settings", &[&profile.name]);
                    self.launcher.go(Screen::ProfileSettings(id));
                }
            }
            Command::SaveProfile(id) => {
                if let Some(profile) = self
                    .launcher
                    .profiles
                    .entries
                    .iter_mut()
                    .find(|p| p.id == id)
                {
                    profile.settings = self.launcher.edit_overrides.clone();
                    self.command(Command::SaveProfiles);
                }
            }
            Command::SaveProfiles => {
                for profile in &mut self.launcher.profiles.entries {
                    profile.settings.clear_client_commands();
                }
                if let Err(e) = self.store.save_profiles(&self.launcher.profiles) {
                    self.launcher
                        .message(tr("Could not save profiles"), e.to_string());
                }
                self.hosts
                    .set_wake_on_lan(self.launcher.wake_enabled_for(None));
            }
            Command::NetworkTest {
                host: id,
                calibrate,
            } => {
                if self.network_test.is_some() {
                    return;
                }
                if self.launcher.screen == Screen::HostSettings(id) {
                    self.command(Command::SaveHostSettings(id));
                }
                let Some(host) = self.hosts.get(id) else {
                    return;
                };
                let Some(identity) = self.hosts.identity() else {
                    return;
                };
                let client = match hosts::client_for(identity, &host.record, host.connect_address())
                {
                    Ok(client) => client,
                    Err(error) => {
                        self.launcher.message(tr("Network test unavailable"), error);
                        return;
                    }
                };
                let settings = host.record.settings(
                    &self.launcher.profiles.settings(
                        &self.launcher.settings,
                        self.launcher
                            .network
                            .kind(&self.launcher.profiles.home_wifi),
                    ),
                );
                let (_, _, fps, bitrate) = stream::stream_mode(
                    &settings,
                    stream_display_of(self.window, settings.stream_orientation),
                );
                self.network_test = Some(network_test::Test::start(
                    id,
                    client,
                    self.launcher.network.clone(),
                    host.connect_address().to_owned(),
                    (bitrate, fps),
                    calibrate,
                    host.bandwidth_test(),
                    settings.jumbo_frames,
                    self.waker.clone(),
                ));
                let stage = if calibrate {
                    tr("Preparing frame-shaped UDP probes")
                } else {
                    strings::en("Measuring ping, jitter and loss")
                };
                self.launcher.dialog = Dialog::NetworkTest {
                    stage: stage.into(),
                    calibrate,
                };
            }
            Command::CancelNetworkTest => {
                self.network_test = None;
                self.launcher.dialog = Dialog::None;
            }
            Command::ClearPace(id) => {
                if let Some(host) = self.hosts.get_mut(id) {
                    host.record.pace = None;
                    self.save_hosts();
                }
            }
            Command::AskFullChromaAgain => {
                let mut changed = false;
                for host in &mut self.hosts.list {
                    changed |= full_chroma::ask_again(&mut host.record);
                }
                if changed {
                    self.save_hosts();
                }
            }
            Command::ControllerSettings => {
                self.command(Command::SaveSettings);
                let pads = self.pads.view();
                self.launcher
                    .open_controllers(ui::ControllerScope::Main, &pads);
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
                    let key = &self.launcher.controller_key;
                    let mapping = &self.launcher.controller_mapping;
                    self.pads.apply_pad_mapping(key, mapping);
                    if let Err(e) = self.store.save_controller_mappings(&self.pads.mappings) {
                        self.launcher
                            .message(tr("Could not save controller mapping"), e.to_string());
                    }
                }
            }
            Command::Shortcuts => {
                self.command(Command::SaveSettings);
                self.launcher.open(Screen::Shortcuts);
            }
            Command::SaveShortcuts => {
                if let Err(e) = self.save_shortcuts() {
                    self.launcher
                        .message(tr("Could not save shortcuts"), e.to_string());
                }
            }
            Command::StreamHotkeys => {
                self.command(Command::SaveSettings);
                self.launcher.open(Screen::StreamHotkeys);
            }
            Command::SaveHotkeys => {
                if let Err(e) = self.store.save_hotkeys(&shortcuts::hotkey_bindings()) {
                    self.launcher
                        .message(tr("Could not save shortcuts"), e.to_string());
                }
            }
            #[cfg(target_os = "ios")]
            Command::ImportShortcutLayout(done) => {
                let wake = self.waker.clone();
                crate::ios_bridge::pick_files(
                    Some(c"json"),
                    false,
                    Box::new(move |picked| {
                        use std::io::Read;
                        let result = picked.map_err(|_| ()).and_then(|files| {
                            let Some(path) = files.first() else {
                                return Ok(None);
                            };
                            let mut text = String::new();
                            std::fs::File::open(path)
                                .map_err(|_| ())?
                                .take((nightjar_policy::shortcuts::MAX_BYTES + 1) as u64)
                                .read_to_string(&mut text)
                                .map_err(|_| ())?;
                            let name = path
                                .file_stem()
                                .and_then(|v| v.to_str())
                                .unwrap_or_default();
                            nightjar_policy::shortcut_panel::Layout::parse(&text, name)
                                .map(Some)
                                .ok_or(())
                        });
                        let _ = done.send(result);
                        wake();
                    }),
                );
            }
            #[cfg(target_os = "ios")]
            Command::ExportShortcutLayout(text) => match sdl::share_shortcut_layout(&text) {
                Ok(()) => self.launcher.toast(tr("Shortcuts exported")),
                Err(e) => self
                    .launcher
                    .message(tr("Could not export shortcuts"), e.to_string()),
            },
            Command::ImportShortcuts | Command::ExportShortcuts => {
                if self.shortcut_file.is_none() {
                    let export = matches!(command, Command::ExportShortcuts);
                    self.shortcut_file = Some((export, sdl::choose_json_file(self.window, export)));
                }
            }
            Command::ShowFolder(dir) => {
                #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
                if let Err(e) = logfile::show_folder(&dir) {
                    self.launcher.message(tr("Could not open the folder"), e);
                }
                // An iPhone or Apple TV has no file manager to open one in; the button is not there.
                #[cfg(any(target_os = "ios", target_os = "tvos"))]
                drop(dir);
            }
            command @ (Command::Backup
            | Command::SaveBackup { .. }
            | Command::ChooseBackup
            | Command::OpenBackup { .. }
            | Command::RestoreBackup { .. }) => self.backup_command(command),
            Command::OpenLogs => {
                if let Err(e) = logfile::open_folder() {
                    self.launcher
                        .message(tr("Could not open the logs folder"), e);
                }
            }
            // Android's ProblemReport: the redacted logs as one file, shown in the logs folder, with
            // the renderer and decoder; crash dumps are named, never included.
            Command::ReportProblem => {
                let decoder = match self.hardware(&self.launcher.settings) {
                    Hardware::None => strings::en("software"),
                    Hardware::D3d11(_) => "Direct3D 11",
                    Hardware::Auto(..) => "automatic",
                    Hardware::Vaapi => "VA-API",
                    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
                    Hardware::VideoToolbox => "VideoToolbox",
                    Hardware::Vulkan(_) => "Vulkan video",
                    Hardware::Cuda => "NVDEC",
                    Hardware::V4l2m2m => "V4L2",
                };
                let header = format!("Nightjar {VERSION} / {} {}
Renderer {}, decoder {decoder} (setting {:?})
Redacted logs, oldest line first; addresses, PC names, user folders, PINs and credentials are removed.",
                    std::env::consts::OS, std::env::consts::ARCH, sdl::renderer_name(self.renderer),
                    self.launcher.settings.decoder);
                match logfile::logs_dir().and_then(|dir| logfile::write_report(&dir, &header)) {
                    Ok(report_path) => {
                        self.launcher.toast(tr("Problem report saved."));
                        #[cfg(any(target_os = "ios", target_os = "tvos"))]
                        {
                            let ui_win = crate::ios_bridge::uikit_window(self.window);
                            if !crate::ios_bridge::share_file(ui_win, &report_path) {
                                self.launcher.message(
                                    tr("Could not open the logs folder"),
                                    report_path.display().to_string(),
                                );
                            }
                        }
                        #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
                        {
                            let _ = report_path;
                            if let Err(e) = logfile::open_folder() {
                                self.launcher
                                    .message(tr("Could not open the logs folder"), e);
                            }
                        }
                    }
                    Err(e) => self
                        .launcher
                        .message(tr("Could not save the report"), e.to_string()),
                }
            }
            // The latency benchmark page (`latency_bench`).
            Command::StartLatencyBenchmark => {
                let hardware = self.hardware(&self.launcher.settings);
                self.latency_bench.device = Some(self.latency_device());
                self.latency_bench.start(hardware, self.waker.clone());
                self.launcher.latency_bench = self.latency_bench.state();
            }
            Command::StopLatencyBenchmark => {
                self.latency_bench.stop();
                self.launcher.latency_bench = self.latency_bench.state();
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
                    Err(e) => self
                        .launcher
                        .message(tr("Could not save HDR calibration"), e.to_string()),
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
                    Err(e) => self
                        .launcher
                        .message(tr("Could not save HDR calibration"), e.to_string()),
                }
            }
            Command::ImportColorLut {
                display_id,
                display_name,
                kind,
            } => {
                if !cfg!(target_os = "tvos")
                    && self.color_lut_file.is_none()
                    && !display_id.trim().is_empty()
                {
                    self.launcher.color_lut_error = None;
                    self.color_lut_file = Some((
                        kind,
                        display_id,
                        display_name,
                        sdl::choose_cube_file(self.window),
                    ));
                }
            }
            Command::SetColorLutEnabled {
                display_id,
                kind,
                enabled,
            } => {
                if display_id.trim().is_empty() {
                    return;
                }
                self.launcher.color_lut_error = None;
                let mut next = self.launcher.color_lut_store.clone();
                if next.set_enabled(&display_id, kind, enabled) {
                    match self.store.save_color_luts(&next) {
                        Ok(()) => {
                            self.launcher.color_lut_store = next;
                            self.sync_color_lut_status();
                        }
                        Err(e) => {
                            self.launcher.color_lut_error =
                                Some(trf("Could not save 3D LUT settings: {}", &[&e]));
                        }
                    }
                }
            }
            Command::RemoveColorLut { display_id, kind } => {
                if display_id.trim().is_empty() {
                    return;
                }
                self.launcher.color_lut_error = None;
                let mut next = self.launcher.color_lut_store.clone();
                if next.remove_slot(&display_id, kind) {
                    match self.store.save_color_luts(&next) {
                        Ok(()) => {
                            self.launcher.color_lut_store = next;
                            self.sync_color_lut_status();
                            self.launcher.toast(tr("3D LUT removed."));
                        }
                        Err(e) => {
                            self.launcher.color_lut_error =
                                Some(trf("Could not save 3D LUT settings: {}", &[&e]));
                        }
                    }
                }
            }
            // Android's Export latency CSV: the last stream's file, saved where the dialog says.
            Command::ExportLatencyCsv => {
                if !self
                    .store
                    .dir()
                    .join("statistics")
                    .join(stream::LATENCY_CSV)
                    .is_file()
                {
                    self.launcher
                        .toast(tr("Finish a stream before exporting its timings."));
                } else if self.latency_csv_file.is_none() {
                    self.latency_csv_file = Some(sdl::choose_csv_file(self.window));
                }
            }
            Command::Assist(click) => self.assist_click(&click),
            Command::RetryMcpBridge => {
                self.retry_mcp_bridge();
            }
            Command::TestControllerRumble { pad_key } => {
                let feel = self.launcher.settings.rumble_feel;
                let ok = self.pads.test_rumble_pad(pad_key.as_deref(), feel);
                if !ok && let Some(key) = pad_key {
                    self.launcher.pad_rumble_support.insert(key, false);
                }
            }
            Command::ConnectAssistant(editor) => {
                if self.launcher.settings.mcp_allow_requests
                    && !editor
                        .install_link()
                        .is_some_and(|link| sdl::open_url(&link).is_ok())
                {
                    self.launcher.toast(tr(
                        "Could not open the assistant. Check that it is installed and try again.",
                    ));
                }
            }
            Command::Player(action) => {
                let allowed = self.streaming.as_ref().map_or_else(
                    || {
                        self.launcher.settings.controllers
                            && self.launcher.settings.multi_controller
                    },
                    |(stream, _)| stream.can_change_players(),
                );
                if !allowed {
                    return;
                }
                match action {
                    ui::players::PlayerAction::Hello(id) => self.pads.say_hello(id),
                    ui::players::PlayerAction::Change(id) => {
                        let input = self
                            .streaming
                            .as_ref()
                            .map(|(s, _)| s.session.input_handle());
                        self.pads.change_player(id, input.as_ref());
                    }
                }
            }
            Command::OpenSource => {
                if let Err(e) = sdl::open_url(ui::ABOUT_SOURCE) {
                    self.launcher.message(tr("No browser could open the page. Its address is below, to open on another device."), format!("{}\n\n{e}", ui::ABOUT_SOURCE));
                }
            }
            #[cfg(target_os = "macos")]
            Command::ShowInputMonitoringHelp => {
                use nightjar_desktop_media::steam_controller_2026::input_monitoring;
                launcher::show_input_monitoring_help(
                    &mut self.launcher,
                    input_monitoring::open_manually(),
                );
            }
            #[cfg(target_os = "macos")]
            Command::RequestInputMonitoring => {
                nightjar_desktop_media::steam_controller_2026::input_monitoring::request();
            }
            #[cfg(target_os = "macos")]
            Command::OpenInputMonitoring => {
                if let Err(e) = sdl::open_url(
                    "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent",
                ) {
                    eprintln!("nightjar: opening Input Monitoring failed: {e}");
                    self.launcher.toast(tr(
                        "Open System Settings › Privacy & Security › Input Monitoring.",
                    ));
                }
            }
            #[cfg(target_os = "macos")]
            Command::RevealNightjar => {
                let result = std::env::current_exe().and_then(|exe| {
                    let path = crate::startup::app_bundle_for(&exe).unwrap_or(exe);
                    std::process::Command::new("/usr/bin/open")
                        .arg("-R")
                        .arg(path)
                        .status()
                });
                if !result.is_ok_and(|status| status.success()) {
                    self.launcher
                        .toast(tr("Could not show Nightjar in Finder."));
                }
            }
            // A Mac's Own Space is SDL's to decide at start (`sdl::fullscreen_spaces`).
            Command::RestartNightjar => {
                #[cfg(target_os = "macos")]
                {
                    self.pads.configure(&self.launcher.settings);
                    if let Err(e) = self.store.save_settings(&self.launcher.settings) {
                        eprintln!("nightjar: saving settings failed: {e}");
                        self.save_failed();
                    } else {
                        match crate::startup::relaunch_when_closed() {
                            Ok(()) => self.running = false,
                            Err(e) => self.launcher.message(tr("Nightjar could not restart itself. Quit Nightjar and open it again."), e),
                        }
                    }
                }
            }
            // Android's UpdateFlow.checkNow: a toast says it asks; the answer is a toast or the notice.
            Command::CheckUpdatesNow => {
                self.check_updates_now();
            }
            Command::RemoteCheck(id) => {
                if let Some(host) = self.hosts.get(id) {
                    page_hosts::start_check(
                        &mut self.launcher.remote,
                        self.hosts.identity(),
                        host,
                        self.waker.clone(),
                    );
                }
            }
            Command::SharedFolders(id) => {
                if let Some(host) = self.hosts.get(id) {
                    page_hosts::start_folders(
                        &mut self.launcher.folders,
                        self.hosts.identity(),
                        host,
                        self.waker.clone(),
                    );
                }
            }
            Command::DvrClips(id) => {
                if let Some(host) = self.hosts.get(id) {
                    page_hosts::start_dvr_clips(
                        &mut self.launcher.dvr_clips,
                        self.hosts.identity(),
                        host,
                        self.waker.clone(),
                    );
                }
            }
            Command::FolderDownload { host, name, size } => {
                let window = self.window;
                start_folder_pick(
                    &mut self.folder_pick,
                    &mut self.launcher.folders,
                    host,
                    |at| FolderPick::Download {
                        host,
                        at,
                        name,
                        size,
                    },
                    || sdl::choose_path(window, true),
                );
            }
            Command::FolderUpload(host) => {
                let window = self.window;
                start_folder_pick(
                    &mut self.folder_pick,
                    &mut self.launcher.folders,
                    host,
                    |at| FolderPick::Upload { host, at },
                    || sdl::choose_path(window, false),
                );
            }
            Command::Coop(id) => {
                if let Some(host) = self.hosts.get(id) {
                    page_hosts::start_coop(
                        &mut self.launcher.coop,
                        self.hosts.identity(),
                        host,
                        self.waker.clone(),
                    );
                }
            }
            Command::OpenFiles(id) => {
                if let Some(host) = self.hosts.get(id) {
                    page_hosts::open_files(
                        &mut self.launcher,
                        self.hosts.identity(),
                        host,
                        self.waker.clone(),
                    );
                }
            }
            Command::ChooseFiles => {
                let window = self.window;
                self.launcher
                    .files
                    .choose(|done| sdl::choose_files(window, done));
            }
            Command::ShareFile(path) => {
                #[cfg(any(target_os = "ios", target_os = "tvos"))]
                {
                    let window = crate::ios_bridge::uikit_window(self.window);
                    if !crate::ios_bridge::share_file(window, &path) {
                        self.launcher.toast(tr("The clip could not be shared."));
                    }
                }
                #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
                if path.is_file()
                    && nightjar_desktop_media::clipboard_files::write_os_files(
                        std::slice::from_ref(&path),
                    )
                    .is_ok()
                {
                    self.launcher
                        .toast(tr("Clip copied. Paste it into another app."));
                } else {
                    self.launcher.toast(tr("The clip could not be shared."));
                    if let Some(dir) = path.parent() {
                        let _ = logfile::show_folder(dir);
                    }
                }
            }
            Command::OpenWebUi(url) => {
                if let Some((title, body)) = host_page::open_web_ui(&url, sdl::open_url) {
                    self.launcher.message(title, body);
                }
            }
            // iPhone and iPad: the value of `UIApplicationOpenSettingsURLString`, Nightjar's own page
            // in Settings. A Mac: Privacy & Security, whose list has Local Network.
            Command::OpenAppSettings => {
                let page = if cfg!(target_os = "macos") {
                    "x-apple.systempreferences:com.apple.preference.security"
                } else {
                    "app-settings:"
                };
                if let Err(e) = sdl::open_url(page) {
                    eprintln!("nightjar: could not open the system's settings: {e}");
                    self.launcher.toast(e);
                }
            }
            // No browser to open a guide in (an Apple TV): Nightjar's own Help says the same.
            Command::OpenGuide(_) if !nightjar_desktop_ui::device::HAS_BROWSER => {
                let mut more = Vec::new();
                self.launcher.open_help(&mut more);
                for next in more {
                    self.command(next);
                }
            }
            Command::OpenGuide(page) => {
                if let Some((title, body)) = host_page::open_guide(page, sdl::open_url) {
                    self.launcher.message(title, body);
                }
            }
            Command::CancelPair => self.hosts.cancel_pairing(),
            Command::AddHost(text) => self.add_entry(&text),
            Command::FromMoonlight => self.read_moonlight(None),
            Command::ChooseMoonlightFile => self.choose_moonlight_file(),
            Command::PairLink(link) => self.pair_link(*link),
            Command::RedeemInvite(link) => self.redeem_invite(*link),
            Command::AddFromClipboard => match gui::clipboard_text() {
                Some(text)
                    if rubylight_protocol::pairing_uri::PairingUri::extract(&text).is_some()
                        || rubylight_protocol::invite_uri::ParsedInvite::extract(&text)
                            .is_some()
                        || rubylight_protocol::invite_uri::ParsedInvite::is_newer(&text) =>
                {
                    self.add_entry(&text)
                }
                _ => self
                    .launcher
                    .no_link_pasted(tr("No pairing link to paste"), tr(hosts::CLIPBOARD_NO_LINK)),
            },
            Command::ScanQr => {
                if !crate::ios_bridge::start_qr_scanner(tr("Cancel")) {
                    self.launcher.no_code_scanned(tr(hosts::NO_CAMERA));
                }
            }
            Command::Unpair(host) => {
                // The library and the certificate go when the PC has answered (see the event).
                if let Err(e) = self.hosts.unpair(host) {
                    self.launcher.message(tr("Could not unpair"), e);
                }
            }
            Command::Remove(host) => {
                let key = self.hosts.get(host).map(|h| h.record.unique_id.clone());
                let removed = remove_host(
                    &mut self.hosts,
                    &self.store,
                    &mut self.launcher.recents,
                    &mut self.launcher.favourites,
                    &mut self.launcher.open_game,
                    host,
                );
                if removed.is_err() {
                    self.save_failed();
                }
                // Added again it must be in sight, not only behind Show hidden.
                if let Some(key) = key.filter(|key| self.launcher.hidden_devices.contains(key)) {
                    self.set_device_hidden(key, false);
                }
            }
            Command::Refresh(host) => {
                if !refresh_pc(&mut self.hosts, &mut self.launcher, host) {
                    return;
                }
                match self.launcher.screen {
                    Screen::Apps(id) if id == host => self.hosts.load_apps(host),
                    // Play needs the classic app list; a failed one is read again.
                    Screen::Game { host: id, .. }
                        if id == host
                            && !matches!(
                                self.hosts.get(host).map(|h| &h.apps),
                                Some(Apps::Loaded(_))
                            ) =>
                    {
                        self.hosts.load_apps(host);
                    }
                    _ => {}
                }
            }
            Command::ReadAppsAgain(host) => {
                self.hosts.poll_one(host);
                self.hosts.load_apps(host);
                self.hosts.refresh_native(host, true);
            }
            Command::RequestArt { host, app, version } => {
                self.hosts.request_art(host, app, &version, &self.store)
            }
            Command::RequestHeroArt { host, app, version } => {
                self.hosts
                    .request_hero_art(host, app, &version, &self.store)
            }
            Command::RequestCardArt { host, app, version } => {
                self.hosts
                    .request_card_art(host, app, &version, &self.store)
            }
            Command::RequestAutomaticArt { host, app, version } => self
                .hosts
                .request_automatic_art(host, app, &version, &self.store),
            Command::ChoosePicture {
                ask,
                copies,
                picked,
            } => self.choose_picture(ask, copies, picked),
            Command::CloseGame(host) => self.hosts.session_action(host, ActionId::CloseGame),
            Command::UpdateGame { host, app } => self.hosts.update_game(host, app),
            Command::LoadApps(host) => {
                if matches!(self.hosts.get(host).map(|h| &h.apps), Some(Apps::NotLoaded)) {
                    self.hosts.load_apps(host);
                }
            }
            Command::StartSplit(setup) => {
                self.start_split_or_say(*setup, 0);
            }
            Command::OpenApps(host) => {
                if !matches!(self.hosts.get(host).map(|h| &h.apps), Some(Apps::Loaded(_))) {
                    self.hosts.load_apps(host);
                }
                self.launcher.open(Screen::Apps(host));
            }
            Command::SaveSettings => {
                self.pads.configure(&self.launcher.settings);
                if let Err(e) = self.store.save_settings(&self.launcher.settings) {
                    eprintln!("nightjar: saving settings failed: {e}");
                    self.save_failed();
                }
                #[cfg(target_os = "ios")]
                {
                    self.launcher.display =
                        stream_display_of(self.window, self.launcher.settings.stream_orientation);
                }
                // A changed Window or Windowed launcher setting updates the launcher window once
                // nothing streams; a stream's own mode applies when it ends (app/session.rs).
                let wanted_launcher = effective_launcher_window_mode(
                    self.launcher.settings.window_mode,
                    self.launcher.settings.windowed_launcher,
                );
                if self.streaming.is_none() && wanted_launcher != self.launcher_window_mode {
                    self.apply_launcher_window_mode();
                }
                self.hosts
                    .set_wake_on_lan(self.launcher.wake_enabled_for(None));
                self.sync_wake_relay();
                self.sync_tray();
                self.refresh_tip();
            }
            Command::WakeRelayReenroll => self.wake_relay_worker.reenroll(),
            Command::WakeRelayLeave => {
                self.launcher.settings.wake_relay = false;
                self.launcher.edit_settings.wake_relay = false;
                if let Err(e) = self.store.save_settings(&self.launcher.settings) {
                    eprintln!("nightjar: saving settings failed: {e}");
                }
                self.wake_relay_worker
                    .request_leave(self.hosts.identity().cloned());
                self.launcher.wake_relay = self.wake_relay_worker.status();
            }
            Command::RetryLaunch => {
                if let Some((host, app, resume, kind)) = self.failed_launch.take() {
                    let host = self.hosts.canonical_id(host);
                    self.launch(host, app, resume, kind, LaunchFrom::Retry);
                }
            }
            Command::RetryLaunchInSdr => {
                if let Some((host, app, resume, kind)) = self.failed_launch.take() {
                    self.sdr_once = true;
                    let host = self.hosts.canonical_id(host);
                    self.launch(host, app, resume, kind, LaunchFrom::Retry);
                }
            }
            Command::TestConnection => self.launcher.test_connection(self.waker.clone()),
            Command::SearchAgain => {
                if !self.hosts.search_again() {
                    eprintln!("nightjar: looking for PCs on the network could not start again");
                    self.launcher.toast(tr("Can’t search this network for PCs"));
                }
            }
            Command::CancelConnect => {
                // The input that ended a split screen side does not cancel the other's reconnect.
                if self.split_taking_over() {
                    eprintln!(
                        "nightjar: split screen: a cancel right after the other side ended is ignored"
                    );
                    return;
                }
                if let Some(cli) = self.cli.as_mut() {
                    cli.cancel();
                }
                self.select_read.cancel();
                self.network_launch = None;
                self.network_query = None;
                self.launcher.refocus();
                self.hdr_wait = None;
                self.steamos_vrr_overlay_note = None;
                if self.base_probed.as_ref().is_some_and(|entry| !entry.sticky) {
                    self.base_probed = None;
                }
                if let Some(probe) = self.probe.take() {
                    eprintln!(
                        "nightjar: the start was cancelled while its pre-launch checks ran; they finish on their own"
                    );
                    self.ending_probes.push(probe);
                }
                self.pending_client_commands = None;
                if self.attempts.cancel() {
                    self.ui_feedback.resume_after_stream();
                    eprintln!(
                        "nightjar: the start was cancelled; the connecting screen ends and its worker finishes on its own"
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host_with_running_library(library_live: bool, error: Option<&str>, running: bool) -> Hosts {
        use nightjar_core::http::native_api::library::{Artwork, Game, Library};

        let mut hosts = Hosts::without_discovery(
            vec![config::HostRecord {
                address: "192.0.2.10".into(),
                manual: true,
                ..Default::default()
            }],
            Arc::new(|| {}),
        );
        let host = &mut hosts.list[0];
        host.native.library_live = library_live;
        host.native.error = error.map(str::to_owned);
        host.native.library = Some(Arc::new(Library {
            revision: "r1".into(),
            games: vec![Game {
                install_id: "install-1".into(),
                app_id: 1001,
                title: "Test Game".into(),
                game_id: Some("steam:1".into()),
                store: None,
                installed: Some(true),
                running,
                artwork: Artwork {
                    cover: None,
                    hero: None,
                    version: String::new(),
                },
                last_played: None,
                playtime_minutes: None,
                collections: Vec::new(),
                update: None,
            }],
        }));
        hosts
    }

    #[test]
    fn library_running_for_quit_requires_live_error_free_library() {
        assert!(!library_running_for_quit(None));
        let stale = host_with_running_library(false, None, true);
        assert!(!library_running_for_quit(stale.list.first()));
        let errored = host_with_running_library(true, Some("offline"), true);
        assert!(!library_running_for_quit(errored.list.first()));
        let idle = host_with_running_library(true, None, false);
        assert!(!library_running_for_quit(idle.list.first()));
        let live = host_with_running_library(true, None, true);
        assert!(library_running_for_quit(live.list.first()));
    }
}
