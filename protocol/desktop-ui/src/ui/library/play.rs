//! Playing a game: what it can do on its PC now, what a press of Play does, and a Play that waits for its PC
//! to wake or for the PC's app list.

use super::*;

/// Home and both detail layouts keep one focus stop for Wake, Play and Resume.
pub(in crate::ui) fn game_action_clicked(
    response: &Response,
    host: &Host,
    game: &rubylight_native_api::library::Game,
    label: &str,
    working: bool,
) -> bool {
    let target = (
        host.id,
        &host.record.unique_id,
        game.app_id,
        &game.install_id,
        &game.title,
    );
    clicked_for(response, (target, label, working)) && !working
}

/// What a game can do on its PC now ([`Launcher::play_state`]).
pub(in crate::ui) struct PlayState {
    pub detail: console::Detail,
    /// Its entry in the PC's app list, which is what starts a stream.
    pub classic: Option<nightjar_policy::http::App>,
    pub resumes: bool,
    /// The other device to ask about. A press still checks with the PC before offering a move.
    pub other_device: Option<String>,
    /// The other game that playing this one would close.
    pub other_running: Option<String>,
    pub can_play: bool,
}

impl PlayState {
    /// Whether Play is on: the PC can start it, and its app list has the entry or may yet.
    pub(in crate::ui) fn could_play(&self, host: &Host) -> bool {
        self.detail.can_start
            && (self.classic.is_some()
                || self.other_device.is_none()
                    && matches!(host.apps, Apps::NotLoaded | Apps::Loading))
    }

    /// Why the PC's app list stops a game that could start, once the list has had its say.
    pub(in crate::ui) fn list_problem(&self, host: &Host) -> Option<String> {
        if host.reach == Reach::Online && host.paired() && !availability::has_list_access(host) {
            return Some(tr("Library access required").to_owned());
        }
        if !self.detail.can_start || self.classic.is_some() {
            return None;
        }
        match &host.apps {
            Apps::Failed(e) => Some(trf("The app list could not be loaded. {}", &[&tr(e)])),
            Apps::Loaded(_) => Some(tr("The PC’s app list has no entry for this game.").to_owned()),
            Apps::NotLoaded | Apps::Loading => None,
        }
    }
}

/// A Play that waits for its PC's app list, and the page it was pressed on.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::ui) struct PendingPlay {
    pub host: u64,
    pub host_uid: String,
    pub app: u32,
    pub install_id: String,
    pub screen: Screen,
    /// Set while the PC is woken first ([`Launcher::wake_and_play`]).
    pub wake: Option<PlayWake>,
}

/// How far a Play that wakes its PC first has come.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::ui) enum PlayWake {
    /// Asked for at this time. Not every app shows the wake it runs ([`View::waking`]).
    Asked(f64),
    Waking,
    /// The wake failed and a dialog says so: only its Retry goes on to the game.
    Failed,
    /// The PC answered at this time; its app list may still be on its way.
    Awake(f64),
}

/// What a Play that wakes its PC does this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::ui) enum WakeStep {
    Wait(PlayWake),
    /// The wake was cancelled, or it failed and has said so.
    LetGo,
    TooLate,
    Ready,
}

impl PlayWake {
    /// As long as a wake waits for its PC.
    const WAKE_S: f64 = nightjar_policy::wol::WakeWait::TIMEOUT.as_secs() as f64;
    /// How long the app list may take once the PC has answered.
    const LIST_S: f64 = 45.0;

    /// `waking`: the wake is on screen. `online`: the PC answers. `listed`: its app list was read,
    /// or could not be.
    pub fn step(self, waking: bool, online: bool, listed: bool, now: f64) -> WakeStep {
        match self {
            Self::Failed => WakeStep::LetGo,
            _ if waking => WakeStep::Wait(Self::Waking),
            // From the next frame on: what is known of the list now can be from before the wake.
            Self::Asked(_) | Self::Waking if online => WakeStep::Wait(Self::Awake(now)),
            Self::Asked(at) if now - at < Self::WAKE_S => WakeStep::Wait(self),
            Self::Asked(_) | Self::Waking => WakeStep::LetGo,
            Self::Awake(at) if now <= at => WakeStep::Wait(self),
            Self::Awake(_) if online && listed => WakeStep::Ready,
            Self::Awake(at) if now - at < Self::LIST_S => WakeStep::Wait(self),
            Self::Awake(_) => WakeStep::TooLate,
        }
    }
}

/// The same question appears in the launcher and beside a playing split screen.
pub fn replacement_text(
    app: &str,
    running: &str,
    played_on: Option<&str>,
    can_pause: bool,
) -> (String, String) {
    if can_pause {
        let title = trf("Pause {} and play {}?", &[&running, &app]);
        let warning = tr("Pausing keeps your place. Quitting may lose unsaved progress.");
        let body = match played_on {
            Some(device) => format!(
                "{} {warning}",
                trf("This ends the stream on {}.", &[&device])
            ),
            None => warning.to_owned(),
        };
        return (title, body);
    }
    let body = match played_on {
        Some(device) => trf(
            "{} is playing on {}. That stream ends, and unsaved progress is lost.",
            &[&running, &device],
        ),
        None => tr("Unsaved progress in the running game is lost.").to_owned(),
    };
    (trf("Quit {} and start {}?", &[&running, &app]), body)
}

/// The question before `app` starts where Nightjar has to quit what the PC runs first: a PC that
/// asks about it itself (`Host::confirms_replacement`) needs none.
pub fn quit_question(host: &Host, app: &nightjar_policy::http::App) -> Option<Dialog> {
    (host.running_app().is_some() && !host.confirms_replacement()).then(|| Dialog::ConfirmQuit {
        host: host.id,
        start: Some((app.id, app.name.clone())),
        running: running_name(host),
        resume: resume_target(host),
        named: host.running_app(),
    })
}

impl Launcher {
    /// Starts an entry of a PC's app list as selecting it does: a control tile asks first, the
    /// running game resumes, another game asks before it replaces the running one. A dialog to ask
    /// first is returned.
    pub fn start_app(
        &mut self,
        host: &Host,
        app: &nightjar_policy::http::App,
        commands: &mut Vec<Command>,
    ) -> Option<Dialog> {
        let id = host.id;
        let is_running = helpers::is_running_entry(host, app);
        if app.is_control_action() {
            return Some(Dialog::ConfirmAction {
                host: id,
                app: app.id,
                name: app.name.clone(),
            });
        }
        if app.control != nightjar_policy::http::AppControl::None {
            commands.push(Command::Launch {
                host: id,
                app: app.id,
                resume: false,
            });
        } else if is_running {
            commands.push(Command::Launch {
                host: id,
                app: app.id,
                resume: true,
            });
        } else if let Some(dialog) = quit_question(host, app) {
            return Some(dialog);
        } else {
            commands.push(Command::Launch {
                host: id,
                app: app.id,
                resume: false,
            });
        }
        None
    }

    /// What a game can do on its PC now, for its Play, Favourite and Quit game. The game page and
    /// Home's hero read the same answer.
    pub(in crate::ui) fn play_state(
        &self,
        host: &Host,
        source: &Source<'_>,
        game: &rubylight_native_api::library::Game,
    ) -> PlayState {
        let app_id = game.app_id;
        let mut detail = console::detail(source, app_id, host.native_api());
        let classic = match &host.apps {
            Apps::Loaded(apps) => {
                let pairs: Vec<(i32, &str)> =
                    apps.iter().map(|a| (a.id, a.uuid.as_str())).collect();
                // The library may be a saved snapshot, or older than the app list. A reused
                // number must never start another installation or invoke a control tile.
                console::saved_classic_app(&pairs, &game.install_id, app_id)
                    .and_then(|id| apps.iter().find(|a| a.id == id))
                    .filter(|a| a.control == nightjar_policy::http::AppControl::None)
                    .cloned()
            }
            _ => None,
        };
        let online = host.reach == Reach::Online;
        let access = availability::has_list_access(host);
        let classic_running = online
            && access
            && classic
                .as_ref()
                .is_some_and(|app| helpers::is_running_entry(host, app));
        // Serverinfo and the library arrive independently. Never offer Quit for one title
        // while the command would name the PC's different current game.
        if !access {
            detail.can_start = false;
            detail.end = EndAction::None;
            detail.state = GameState::Idle;
        } else if online && let Some(running) = host.running_app() {
            let same = classic.as_ref().map_or_else(
                || match host
                    .info
                    .as_ref()
                    .and_then(|info| info.current_game_uuid.as_deref())
                {
                    Some(uuid) if !uuid.is_empty() && !game.install_id.is_empty() => {
                        uuid.eq_ignore_ascii_case(&game.install_id)
                    }
                    _ => running as u32 == app_id,
                },
                |_| classic_running,
            );
            if !same {
                detail.state = GameState::Idle;
                detail.end = EndAction::None;
                detail.can_start &= detail.installed;
                detail.other_running = Some(running_name(host));
            }
        } else if online
            && host.native.error.is_none()
            && host.native.library_live
            && console::runs_for_another_device(
                source,
                app_id,
                host.info
                    .as_ref()
                    .map(|info| (info.current_game != 0).then_some(info.current_game)),
            )
        {
            // Another device left it running: the library marks it for every device, serverinfo
            // only for its owner, and a resume from here is refused as no longer running. Play
            // joins or takes it over on the PC.
            detail.state = GameState::Idle;
            detail.can_start &= detail.installed;
        }
        let other_device = if online
            && access
            && host.paired()
            && host.running_app().is_none()
            && detail.installed
            && host.native.error.is_none()
        {
            helpers::other_player(host, game, classic.as_ref())
        } else {
            None
        };
        if other_device.is_some() {
            // This device can ask to move the game. It does not own it or get a new way to quit it.
            detail.can_start = true;
            detail.other_running = None;
            detail.end = EndAction::None;
        }
        // Another device started it: the PC shows it here, and would refuse to quit it.
        if !host.can_quit_running() {
            detail.end = EndAction::None;
        }
        let resumes = detail.resumes() || classic_running;
        let other_running = if resumes || other_device.is_some() {
            None
        } else {
            detail.other_running.clone().or_else(|| {
                if online {
                    host.running_app().map(|_| running_name(host))
                } else {
                    None
                }
            })
        };
        let can_play = detail.can_start && classic.is_some();
        PlayState {
            detail,
            classic,
            resumes,
            other_device,
            other_running,
            can_play,
        }
    }

    /// Play or Resume: asks first when it would replace another running game.
    pub(in crate::ui) fn press_play(
        &mut self,
        host: &Host,
        game: &rubylight_native_api::library::Game,
        state: &PlayState,
        commands: &mut Vec<Command>,
    ) {
        // The list can land as Enter repeats, even before the first loading frame.
        // settle_play has already acted on the original press in that frame.
        if commands.iter().any(|c| matches!(c, Command::Launch { .. })) {
            return;
        }
        let Some(app) = &state.classic else {
            // The list starts a stream and is not here yet: Play holds until it lands.
            if state.could_play(host) {
                self.pending_play = Some(PendingPlay {
                    host: host.id,
                    host_uid: host.record.unique_id.clone(),
                    app: game.app_id,
                    install_id: game.install_id.clone(),
                    screen: self.screen,
                    wake: None,
                });
                commands.push(Command::LoadApps(host.id));
            }
            return;
        };
        self.pending_play = None;
        if state.resumes || state.other_device.is_some() {
            // Continue here goes through the normal live selection check and PIN. If the other
            // game has gone away in the meantime, only a resume was requested, never a new launch.
            commands.push(Command::Launch {
                host: host.id,
                app: app.id,
                resume: true,
            });
        } else if let (Some(running), false) = (&state.other_running, host.confirms_replacement()) {
            self.dialog = Dialog::ConfirmQuit {
                host: host.id,
                start: Some((app.id, game.title.clone())),
                running: running.clone(),
                resume: resume_target(host),
                named: host.running_app(),
            };
            self.focus_dialog = true;
        } else {
            commands.push(Command::Launch {
                host: host.id,
                app: app.id,
                resume: false,
            });
        }
    }

    /// Wakes the game's PC, and starts the game there once the PC has answered.
    pub(in crate::ui) fn wake_and_play(
        &mut self,
        ctx: &egui::Context,
        host: &Host,
        game: &rubylight_native_api::library::Game,
        commands: &mut Vec<Command>,
    ) {
        self.pending_play = Some(PendingPlay {
            host: host.id,
            host_uid: host.record.unique_id.clone(),
            app: game.app_id,
            install_id: game.install_id.clone(),
            screen: self.screen,
            wake: Some(PlayWake::Asked(ctx.input(|i| i.time))),
        });
        commands.push(Command::Wake(host.id));
    }

    /// Retry after a failed wake: a Play that waits for that PC goes on waiting.
    pub(in crate::ui) fn wake_again(&mut self, ctx: &egui::Context, commands: &[Command]) {
        if let Some(pending) = self.pending_play.as_mut()
            && let Some(wake) = pending.wake.as_mut()
            && commands
                .iter()
                .any(|c| matches!(c, Command::Wake(host) if *host == pending.host))
        {
            *wake = PlayWake::Asked(ctx.input(|i| i.time));
        }
    }

    /// The part of [`Self::settle_play`] for a Play that wakes its PC first. What the library and
    /// the session said is from before the PC slept, so the start goes by the PC's own answer
    /// (`start_app`), as an automatic start after a wake does.
    fn settle_wake(&mut self, ctx: &egui::Context, view: &View<'_>, commands: &mut Vec<Command>) {
        let Some((pending, wake)) = self
            .pending_play
            .clone()
            .and_then(|pending| pending.wake.map(|wake| (pending, wake)))
        else {
            return;
        };
        let Some(host) = view
            .hosts
            .get(pending.host)
            .filter(|host| host.record.unique_id == pending.host_uid)
        else {
            self.pending_play = None;
            return;
        };
        let listed = matches!(host.apps, Apps::Loaded(_) | Apps::Failed(_));
        let now = ctx.input(|i| i.time);
        let online = host.reach == Reach::Online;
        let why = match wake.step(view.waking.is_some(), online, listed, now) {
            WakeStep::Wait(next) => {
                match (&host.apps, next) {
                    (Apps::NotLoaded, PlayWake::Awake(_)) => {
                        commands.push(Command::LoadApps(host.id));
                    }
                    // It failed before the wake, when the PC was gone.
                    (Apps::Failed(_), PlayWake::Awake(_)) if next != wake => {
                        commands.push(Command::ReadAppsAgain(host.id));
                    }
                    _ => {}
                }
                if let Some(pending) = self.pending_play.as_mut() {
                    pending.wake = Some(next);
                }
                // The next step may come from the clock alone.
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
                return;
            }
            WakeStep::LetGo => {
                self.pending_play = None;
                return;
            }
            WakeStep::TooLate => trf("{} did not answer in time.", &[&host.display_name()]),
            WakeStep::Ready if !host.paired() => tr("Not paired").to_owned(),
            WakeStep::Ready if !availability::has_list_access(host) => {
                tr("Library access required").to_owned()
            }
            WakeStep::Ready => match &host.apps {
                Apps::Loaded(apps) => {
                    let pairs: Vec<(i32, &str)> =
                        apps.iter().map(|a| (a.id, a.uuid.as_str())).collect();
                    let app = console::saved_classic_app(&pairs, &pending.install_id, pending.app)
                        .and_then(|id| apps.iter().find(|a| a.id == id))
                        .filter(|a| a.control == nightjar_policy::http::AppControl::None);
                    if let Some(app) = app {
                        self.pending_play = None;
                        if let Some(dialog) = self.start_app(host, app, commands) {
                            self.ask(dialog);
                        }
                        return;
                    }
                    tr("The PC’s app list has no entry for this game.").to_owned()
                }
                Apps::Failed(e) => trf("The app list could not be loaded. {}", &[&tr(e)]),
                Apps::NotLoaded | Apps::Loading => return,
            },
        };
        self.pending_play = None;
        self.message(tr("The stream could not start"), why);
    }

    /// Whether Play on this game is waiting for its PC's app list.
    pub(in crate::ui) fn playing_soon(&self, host: u64, app: u32) -> bool {
        self.pending_play
            .as_ref()
            .is_some_and(|p| p.host == host && p.app == app)
    }

    /// A Play that waited for the list: starts once the entry is there, and says so out loud if it
    /// cannot be. Leaving the page where it was pressed lets it go; an open dialog holds it, so no
    /// stream starts under a menu and no typed text gets replaced.
    pub(in crate::ui) fn settle_play(
        &mut self,
        ctx: &egui::Context,
        view: &View<'_>,
        sources: &[Source<'_>],
        commands: &mut Vec<Command>,
    ) {
        let Some(pending) = &self.pending_play else {
            return;
        };
        if self.screen != pending.screen {
            self.pending_play = None;
            return;
        }
        if !matches!(self.dialog, Dialog::None) {
            let over = match &self.dialog {
                Dialog::WakeFailed { host, .. } => *host == pending.host,
                // A wake that never began, away from home without a relay for one, says so in a
                // plain message.
                Dialog::Message { .. } => {
                    view.waking.is_none() && matches!(pending.wake, Some(PlayWake::Asked(_)))
                }
                _ => false,
            };
            if over && let Some(wake) = self.pending_play.as_mut().and_then(|p| p.wake.as_mut()) {
                *wake = PlayWake::Failed;
            }
            return;
        }
        if pending.wake.is_some() {
            self.settle_wake(ctx, view, commands);
            return;
        }
        let host = view.hosts.get(pending.host);
        let source = sources.iter().find(|s| s.id == pending.host);
        let game = source
            .and_then(|s| s.library)
            .and_then(|l| l.games.iter().find(|g| g.app_id == pending.app));
        let (Some(host), Some(source), Some(game)) = (host, source, game) else {
            self.pending_play = None;
            return;
        };
        let state = self.play_state(host, source, game);
        let why = if host.record.unique_id != pending.host_uid
            || !game.install_id.eq_ignore_ascii_case(&pending.install_id)
        {
            Some(tr("This game is no longer in the PC’s library.").to_owned())
        } else if !availability::has_list_access(host) {
            Some(tr("Library access required").to_owned())
        } else if !state.detail.can_start {
            Some(pc_line_of(host).words().to_owned())
        } else if matches!(host.apps, Apps::NotLoaded | Apps::Loading) {
            return;
        } else {
            state.list_problem(host)
        };
        self.pending_play = None;
        match why {
            Some(why) => self.message(tr("The stream could not start"), why),
            None => self.press_play(host, game, &state, commands),
        }
    }

    /// Quit game, through the native Close game where the PC allows it, else the classic quit.
    pub(in crate::ui) fn end_prompt(
        host: &Host,
        game: &rubylight_native_api::library::Game,
        state: &PlayState,
    ) -> Dialog {
        if state.detail.end == EndAction::CloseGame {
            Dialog::ConfirmClose {
                host: host.id,
                name: game.title.clone(),
            }
        } else {
            Dialog::ConfirmQuit {
                host: host.id,
                start: None,
                running: game.title.clone(),
                resume: None,
                named: host.running_app(),
            }
        }
    }
}
