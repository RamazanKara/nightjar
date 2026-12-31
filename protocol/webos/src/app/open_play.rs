//! Start a chosen or recent game once when the TV app opens. A return from
//! the background is not a new start. The desktop and TV share the countdown
//! and the guard that skips a failed attempt on the next launch.
use std::time::{Instant, SystemTime};

use nightjar_desktop_config::config::{self, Recent};
use nightjar_desktop_config::strings::tr;
use nightjar_desktop_ui::console;
use nightjar_desktop_ui::open_play::{
    AppsSeen, HostSeen, Run, Seen, SessionReads, SessionSeen, Step, at_start,
};
use nightjar_desktop_ui::ui::Dialog;

use super::{App, Apps, Command, LaunchIntent, Running, UiHost};

pub(super) struct Start {
    run: Run,
    // At most one native read can be in flight per PC. Wait out any that
    // started before the countdown ended, then ask who plays now.
    requested: bool,
}

fn listed(host: &UiHost, game: &config::OpenGame) -> AppsSeen {
    match &host.apps {
        Apps::NotLoaded => AppsSeen::NotLoaded,
        Apps::Loading => AppsSeen::Loading,
        Apps::Failed(why) => AppsSeen::Failed(why.clone()),
        Apps::Loaded(apps) => {
            let pairs: Vec<_> = apps
                .iter()
                .filter(|a| !a.is_control_action())
                .map(|a| (a.id, a.uuid.as_str()))
                .collect();
            AppsSeen::Loaded(console::saved_classic_app(
                &pairs,
                &game.install_id,
                game.app_id,
            ))
        }
    }
}

impl App<'_> {
    pub(super) fn prepare_start(&mut self) {
        self.launcher.recents = self.store.recents();
        self.launcher.open_game = self.store.open_play().game;
        let (run, notice) = at_start(
            &self.store,
            &self.launcher.settings,
            &self.launcher.recents,
            true,
            |uid| {
                let pc = self
                    .model
                    .list
                    .iter()
                    .find(|pc| !uid.is_empty() && pc.record.unique_id == uid)?;
                Some((pc.id, pc.display_name().to_owned()))
            },
        );
        self.open_play = run.map(|run| Start {
            run,
            requested: false,
        });
        if let Some((title, body)) = notice {
            self.launcher.notify(title, body);
        }
    }

    pub(super) fn forget_start(&mut self, host: u64, uuid: &str) {
        if self
            .open_play
            .as_ref()
            .is_some_and(|s| s.run.target.host == host)
        {
            self.cancel_start();
        }
        let launcher = &mut self.launcher;
        (launcher.recents, launcher.favourites) =
            self.store
                .forget_host(uuid, &launcher.recents, &launcher.favourites);
        launcher.open_game = self.store.open_play().game;
    }

    pub(super) fn remember_game(&mut self, running: &Running) {
        let (id, uuid) = &running.controller_game;
        let Ok(app_id) = u32::try_from(*id) else {
            return;
        };
        config::remember(
            &mut self.launcher.recents,
            Recent {
                host: running.uuid.clone(),
                install_id: uuid.clone(),
                app_id,
                title: running.app_name.clone(),
                at: SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
            },
        );
        if let Err(e) = self.store.save_recents(&self.launcher.recents) {
            self.save_failed("recent games", &e);
        }
    }

    fn set_guard(&mut self, armed: bool) -> bool {
        let mut state = self.store.open_play();
        state.armed = armed;
        if let Err(e) = self.store.save_open_play(&state) {
            self.save_failed("automatic start", &e);
            return false;
        }
        true
    }

    fn close_countdown(&mut self) {
        if matches!(self.launcher.dialog, Dialog::OpenPlay { .. }) {
            self.launcher.dialog = Dialog::None;
            self.dirty = true;
        }
    }

    pub(super) fn cancel_start(&mut self) {
        if let Some(start) = self.open_play.take() {
            self.close_countdown();
            if start.run.armed() {
                self.set_guard(false);
            }
        }
    }

    pub(super) fn occupied_at_start(&mut self) -> bool {
        let Some(why) = self.open_play.as_ref().and_then(|s| s.run.game_running()) else {
            return false;
        };
        self.cancel_start();
        self.launcher.message(tr("Automatic start skipped"), why);
        self.dirty = true;
        true
    }

    pub(super) fn open_play_step(&mut self) {
        let Some(start) = self.open_play.as_mut() else {
            return;
        };
        if self.background || self.quit {
            self.cancel_start();
            return;
        }
        let target = &start.run.target;
        let id = target.host;
        let host = self
            .model
            .get(id)
            .filter(|pc| pc.record.unique_id == target.game.host);
        let seen = Seen {
            pin_screen: self.launcher.locked(),
            no_dialog: matches!(self.launcher.dialog, Dialog::None),
            countdown: matches!(self.launcher.dialog, Dialog::OpenPlay { .. }),
            message: matches!(
                self.launcher.dialog,
                Dialog::Message { .. } | Dialog::ConnectFailed { .. } | Dialog::WakeFailed { .. }
            ),
            network: !start.run.holding()
                || host.is_none_or(|pc| nightjar_core::route::has_route(&pc.record.address)),
            identity: self.model.has_identity,
            host: host.map(|pc| HostSeen {
                reach: pc.reach,
                paired: pc.paired(),
                wake: self.launcher.wake_availability(&pc.record),
                session: SessionSeen::of(
                    pc.native_api(),
                    pc.native.session.as_ref(),
                    pc.native.error.is_some(),
                ),
                reads: pc.native_api().then_some(SessionReads {
                    asked: u64::from(start.requested),
                    answered: u64::from(start.requested && !pc.native.loading),
                }),
                apps: if start.run.armed() && start.run.before_launch() {
                    listed(pc, &target.game)
                } else {
                    AppsSeen::NotLoaded
                },
            }),
            waking: self.waking.host().is_some(),
            busy: self.connecting.is_some() || self.pending_replace.is_some(),
            streaming: self.running.is_some(),
            ..Default::default()
        };
        match start.run.next(&seen, Instant::now()) {
            Step::Wait => return,
            Step::Repoll => self.command(Command::Refresh(id)),
            Step::ReadSession => {
                if let Some(pc) = self.model.get_mut(id)
                    && !pc.native.loading
                {
                    start.requested = true;
                    pc.native.loading = true;
                    self.hosts.load_native(&pc.record.unique_id);
                }
                return;
            }
            Step::Count(left) => {
                if let Dialog::OpenPlay { left: shown, .. } = &mut self.launcher.dialog {
                    if *shown == left {
                        return;
                    }
                    *shown = left;
                } else {
                    self.launcher.ask(Dialog::OpenPlay {
                        game: start.run.target.game.title.clone(),
                        pc: start.run.target.pc.clone(),
                        left,
                    });
                }
            }
            Step::Begin => {
                if let Dialog::OpenPlay { left, .. } = &mut self.launcher.dialog {
                    *left = 0;
                }
                if !self.set_guard(true) {
                    self.close_countdown();
                    self.open_play = None;
                }
            }
            Step::Wake => {
                self.close_countdown();
                self.command(Command::Wake(id));
            }
            Step::LoadApps => self.load_apps(id),
            Step::Start(app) => {
                let running = host.and_then(UiHost::running_app);
                let resume_only = running.is_some();
                if resume_only && !host.is_some_and(|pc| matching_game(pc, app)) {
                    self.occupied_at_start();
                    return;
                }
                self.close_countdown();
                self.launch(
                    id,
                    app,
                    LaunchIntent {
                        resume_only,
                        ..Default::default()
                    },
                );
            }
            Step::Stopped(why) => {
                self.cancel_start();
                self.launcher.message(tr("Automatic start skipped"), why);
            }
            Step::Failed(why) => {
                self.open_play = None;
                self.close_countdown();
                if let Some(why) = why {
                    self.launcher.message(tr("The stream could not start"), why);
                }
            }
            Step::Over { disarm } => {
                self.close_countdown();
                self.open_play = None;
                if disarm {
                    self.set_guard(false);
                }
            }
        }
        self.dirty = true;
    }
}

fn matching_game(pc: &UiHost, app: i32) -> bool {
    let (Some(info), Apps::Loaded(apps)) = (&pc.info, &pc.apps) else {
        return false;
    };
    apps.iter().any(|a| {
        a.id == app && a.matches_running_app(info.current_game, info.current_game_uuid.as_deref())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_policy::http::{App, AppControl, ServerInfo};
    use std::sync::Arc;

    #[test]
    fn chosen_menu_follows_the_installation_and_cannot_turn_into_a_control_tile() {
        let mut pc = UiHost::new(1, Default::default());
        let target = config::OpenGame {
            host: "pc".into(),
            install_id: "menu".into(),
            app_id: 7,
            title: "Playnite (Fullscreen)".into(),
        };
        let mut app = App {
            name: target.title.clone(),
            id: 8,
            uuid: "menu".into(),
            hdr_supported: false,
            art_version: String::new(),
            desktop: false,
            host_index: None,
            control: AppControl::None,
            monitor_resume: false,
        };
        pc.apps = Apps::Loaded(Arc::new(vec![app.clone()]));
        assert_eq!(listed(&pc, &target), AppsSeen::Loaded(Some(8)));
        pc.info = Some(ServerInfo::parse(r#"<root status_code="200"><hostname>PC</hostname><uniqueid>pc</uniqueid><PairStatus>1</PairStatus><currentgame>8</currentgame><state>SUNSHINE_SERVER_BUSY</state></root>"#, 47989).unwrap());
        assert!(matching_game(&pc, 8));
        pc.info.as_mut().unwrap().current_game = 9;
        assert!(!matching_game(&pc, 8));
        app.control = AppControl::Terminate;
        pc.apps = Apps::Loaded(Arc::new(vec![app.clone()]));
        assert_eq!(listed(&pc, &target), AppsSeen::Loaded(None));
        app.control = AppControl::None;
        app.id = 7;
        app.uuid = "replacement".into();
        pc.apps = Apps::Loaded(Arc::new(vec![app]));
        assert_eq!(listed(&pc, &target), AppsSeen::Loaded(None));
    }
}
