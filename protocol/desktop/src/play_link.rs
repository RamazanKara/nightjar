//! Links to a game (`rubylight_protocol::play_uri`): Copy link, and what an opened one does.
//!
//! Any web page or message can open a link, so `nightjar_policy::play_link` lets it do one thing:
//! move the window to the game's page. Until the player does something there, that page asks the PC
//! for nothing ([`by_itself`]), and in its first moment it takes no press ([`LinkPage::refuses`]).
//! The game starts with the player's own Play.

use std::time::{Duration, Instant};

use nightjar_policy::play_link::{Action, PRESS_GUARD_MS, Pc, decide};
use rubylight_protocol::play_uri::{PlayUri, Refused};
use sdl3_sys::everything::*;

use crate::config::OpenGame;
use crate::console;
use crate::hosts::{Apps, Host};
use crate::strings::tr;
use crate::ui::{Command, Dialog, Screen};

/// The page an opened link went to, while it is still up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkPage {
    screen: Screen,
    opened: Instant,
    /// The player has pressed something: the page is theirs now, like any other.
    used: bool,
}

impl LinkPage {
    /// Whether this event is a press that came too soon to be meant for the page.
    fn refuses(&self, kind: SDL_EventType, now: Instant) -> bool {
        matches!(
            kind,
            SDL_EVENT_MOUSE_BUTTON_DOWN
                | SDL_EVENT_FINGER_DOWN
                | SDL_EVENT_PEN_DOWN
                | SDL_EVENT_KEY_DOWN
                | SDL_EVENT_GAMEPAD_BUTTON_DOWN
                | SDL_EVENT_JOYSTICK_BUTTON_DOWN
        ) && now.duration_since(self.opened) < Duration::from_millis(PRESS_GUARD_MS)
    }
}

/// Page links wait until the user finishes any action already underway.
fn opens_page(text: &str) -> bool {
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos", test))]
    if crate::apple_page_link::Destination::parse(text).is_some() {
        return true;
    }
    PlayUri::is_link(text)
}

pub(crate) fn take_waiting_link(
    links: &crate::link_channel::Inbox,
    launcher_ready: bool,
    page_busy: impl FnOnce() -> bool,
) -> Option<String> {
    if !launcher_ready || (links.waits_with(opens_page) && page_busy()) {
        return None;
    }
    links.take()
}

/// Whether Copy link is offered: a link needs the system's clipboard, which a display that Nightjar
/// drives by itself does not come with.
pub fn offered() -> bool {
    nightjar_desktop_ui::device::HAS_CLIPBOARD
        && !(nightjar_desktop_ui::platform_hooks::hooks().kms_active)()
}

/// What a link calls `game`: its UUID in the PC's app list, or its number there when the PC gives
/// its apps none; what the library calls it while that list is not here.
pub(crate) fn id_of(apps: &[(i32, &str)], game: &OpenGame) -> String {
    let listed = console::saved_classic_app(apps, &game.install_id, game.app_id)
        .and_then(|id| apps.iter().find(|(listed, _)| *listed == id));
    match listed {
        Some((_, uuid)) if !uuid.is_empty() => (*uuid).to_owned(),
        Some((id, _)) => id.to_string(),
        None if !game.install_id.is_empty() => game.install_id.clone(),
        None => game.app_id.to_string(),
    }
}

/// The link to `game`, with what the PC's app list calls it where that list is here.
pub(crate) fn link_to(apps: &Apps, game: &OpenGame) -> Option<String> {
    let listed: Vec<(i32, &str)> = match apps {
        Apps::Loaded(apps) => apps.iter().map(|a| (a.id, a.uuid.as_str())).collect(),
        _ => Vec::new(),
    };
    PlayUri::make(&game.host, &id_of(&listed, game), &game.title)
}

/// The page that shows the game a link names, among what this device knows of its PC.
fn find_game(host: &Host, link: &PlayUri) -> Option<Screen> {
    let number = link.app_number();
    let named = |uuid: &str, id: u32| uuid.eq_ignore_ascii_case(&link.app) || number == Some(id);
    let in_library = host
        .library()
        .and_then(|l| l.games.iter().find(|g| named(&g.install_id, g.app_id)));
    if let Some(game) = in_library {
        return Some(Screen::Game {
            host: host.id,
            app: game.app_id,
        });
    }
    match &host.apps {
        // A game its library leaves out has no page of its own.
        Apps::Loaded(apps) if apps.iter().any(|a| named(&a.uuid, a.id as u32)) => {
            Some(Screen::Apps(host.id))
        }
        _ => None,
    }
}

/// What a page asks the PC (or the game info services) for by being open, without a press.
fn by_itself(command: &Command) -> bool {
    matches!(
        command,
        Command::LoadApps(_)
            | Command::RequestArt { .. }
            | Command::RequestHeroArt { .. }
            | Command::RequestCardArt { .. }
            | Command::RequestAutomaticArt { .. }
            | Command::WantFacts(_)
            | Command::ReadLaunchMonitors(_)
    )
}

impl crate::App {
    pub(crate) fn copy_play_link(&mut self, game: &OpenGame) {
        let host = self
            .hosts
            .list
            .iter()
            .find(|h| h.record.unique_id == game.host);
        match link_to(host.map_or(&Apps::NotLoaded, |h| &h.apps), game) {
            #[cfg(target_os = "ios")]
            Some(link) if crate::ios_bridge::launcher::share_link(&link) => {}
            Some(link) if crate::sdl::copy_text(&link) => self.launcher.toast(tr("Link copied")),
            Some(_) => self.launcher.message(
                tr("Could not copy the link"),
                tr("Nightjar cannot reach a clipboard here."),
            ),
            None => self.launcher.toast(tr("Could not copy the link")),
        }
    }

    /// Whether the player has something under way that a link to a game would end by leaving the
    /// page: a start, a wake-up, a question or a transfer. The link waits for it.
    pub(crate) fn busy_for_play_link(&self) -> bool {
        self.start_waits()
            || self.pending_replace.is_some()
            || self.waking.host().is_some()
            || self.cli.is_some()
            || self.launcher.files.transferring()
            || self
                .open_play
                .run
                .as_ref()
                .is_some_and(crate::open_play::Run::armed)
    }

    /// Follows a link to a game, as far as to its page.
    pub(crate) fn open_play_link(&mut self, text: &str) {
        self.leave_for_link();
        let refused = |launcher: &mut crate::ui::Launcher, why: &str| {
            launcher.message(tr("Could not open the link"), why);
        };
        let link = match PlayUri::parse(text) {
            Ok(link) => link,
            Err(Refused::Newer) => {
                return refused(
                    &mut self.launcher,
                    tr(
                        "A newer Nightjar made this link. Update Nightjar, then open the link again.",
                    ),
                );
            }
            Err(Refused::Invalid) => {
                return refused(
                    &mut self.launcher,
                    tr("This link to a game is damaged. Copy it again from the game’s page."),
                );
            }
        };
        let host = self
            .hosts
            .list
            .iter()
            .find(|h| h.record.unique_id == link.pc);
        let page = host.and_then(|h| find_game(h, &link));
        let pc = match host {
            None => Pc::Unknown,
            Some(h) if h.record.server_certificate.is_none() => Pc::NotPaired,
            Some(_) => Pc::Paired,
        };
        let action = decide(pc, page.is_some());
        // Not the link: it names a PC and a game.
        eprintln!("nightjar: a link to a game: {}", action.id());
        match action {
            Action::ShowGame => {
                if let Some(screen) = page {
                    self.show_link_page(screen);
                }
            }
            Action::NoGame => refused(
                &mut self.launcher,
                tr(
                    "Nightjar doesn’t know this game on that PC. Open the PC in Nightjar once, then open the link again.",
                ),
            ),
            Action::NotPaired => {
                self.launcher.switch(Screen::Hosts);
                refused(
                    &mut self.launcher,
                    tr("The PC of this link is not paired. Pair it, then open the link again."),
                );
            }
            Action::AddPc => {
                self.launcher.switch(Screen::Hosts);
                self.launcher.ask(Dialog::AddHost {
                    text: String::new(),
                    error: Some(
                        tr("The PC of this link is not on this device. Add it, then open the link again.")
                            .to_owned(),
                    ),
                });
            }
        }
    }

    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    pub(crate) fn open_apple_page(&mut self, destination: crate::apple_page_link::Destination) {
        self.leave_for_link();
        let hosts: Vec<_> = self.hosts.list.iter().map(Host::ui_view).collect();
        let sources: Vec<_> = hosts.iter().map(console::Source::of).collect();
        let page = destination.page(
            &sources,
            &self.launcher.recents,
            &self.launcher.hidden_games,
            crate::apple_page_link::Destination::start_page(
                self.launcher.settings.console_home,
                &sources,
            ),
        );
        self.show_link_page(page);
    }

    fn show_link_page(&mut self, screen: Screen) {
        if screen != self.launcher.screen {
            self.launcher.open(screen);
        }
        self.link_page = Some(LinkPage {
            screen,
            opened: Instant::now(),
            used: false,
        });
    }

    /// The page the window is on goes, as if the player had left it: a link's own page stands on
    /// the first one, however many links came before it.
    fn leave_for_link(&mut self) {
        if let Some(save) = self.launcher.screen.save_command() {
            self.command(save);
        }
        let root = self.launcher.root();
        self.launcher.switch(root);
        self.link_page = None;
    }

    /// Forgets the link once its page is left.
    pub(crate) fn link_step(&mut self) {
        if self
            .link_page
            .is_some_and(|page| self.launcher.screen != page.screen)
        {
            self.link_page = None;
        }
    }

    /// Whether this event is a press a link's page is too new for, or a key that was held down
    /// since before it and only repeats.
    pub(crate) fn link_refuses_press(&self, event: &SDL_Event) -> bool {
        // SAFETY: reading the event type, and the key of a key event.
        let (kind, repeats) = unsafe {
            let kind = SDL_EventType(event.r#type);
            (kind, kind == SDL_EVENT_KEY_DOWN && event.key.repeat)
        };
        self.link_page
            .is_some_and(|page| page.refuses(kind, Instant::now()) || (repeats && !page.used))
    }

    /// The player pressed something on the page a link opened.
    pub(crate) fn link_page_used(&mut self) {
        if let Some(page) = &mut self.link_page
            && page.opened.elapsed() >= Duration::from_millis(PRESS_GUARD_MS)
        {
            page.used = true;
        }
    }

    /// Whether `command` is one the page a link opened would send by itself.
    pub(crate) fn link_keeps_quiet(&self, command: &Command) -> bool {
        self.link_page
            .is_some_and(|page| !page.used && page.screen == self.launcher.screen)
            && by_itself(command)
            // A press that came without an input event (a screen reader's) needs the list.
            && !self.launcher.play_waits()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::HostRecord;
    use crate::hosts::Hosts;
    use nightjar_core::http::{App, AppControl};
    use std::sync::Arc;

    const UUID: &str = "6f9619ff-8b86-d011-b42d-00c04fc964ff";

    fn game(install_id: &str, app_id: u32) -> OpenGame {
        OpenGame {
            host: "pc-1".into(),
            install_id: install_id.into(),
            app_id,
            title: "Hades".into(),
        }
    }

    #[test]
    fn a_link_names_a_game_as_the_pc_can_find_it_again() {
        let apps = [(7, UUID), (9, "")];
        assert_eq!(
            id_of(&apps, &game(UUID, 3)),
            UUID,
            "whatever its number was"
        );
        assert_eq!(id_of(&apps, &game("", 9)), "9", "a PC without UUIDs");
        assert_eq!(id_of(&apps, &game("steam-1", 9)), "9");
        assert_eq!(id_of(&[], &game(UUID, 7)), UUID, "the list is not here");
        assert_eq!(id_of(&[], &game("", 7)), "7");
    }

    fn link(app: &str) -> PlayUri {
        PlayUri {
            pc: "pc-1".into(),
            app: app.into(),
            name: String::new(),
        }
    }

    #[test]
    fn a_link_finds_its_game_in_what_is_known_of_the_pc() {
        let record = HostRecord {
            unique_id: "pc-1".into(),
            ..Default::default()
        };
        let mut hosts = Hosts::without_discovery(vec![record], Arc::new(|| {}));
        assert_eq!(find_game(&hosts.list[0], &link("7")), None);
        hosts.list[0].apps = Apps::Loaded(Arc::new(vec![App {
            name: "Hades".into(),
            id: 7,
            hdr_supported: false,
            uuid: UUID.into(),
            host_index: None,
            art_version: String::new(),
            desktop: false,
            control: AppControl::None,
            monitor_resume: false,
        }]));
        let pc = &hosts.list[0];
        let page = Some(Screen::Apps(pc.id));
        let upper = UUID.to_uppercase();
        for app in ["7", UUID, upper.as_str()] {
            assert_eq!(find_game(pc, &link(app)), page, "{app}");
        }
        for app in ["8", "Hades", "70"] {
            assert_eq!(find_game(pc, &link(app)), None, "{app}");
        }
    }

    /// Nothing a page does by itself is a start, and a start is never taken for one.
    #[test]
    fn a_page_a_link_opened_sends_only_what_was_pressed() {
        for asks in [
            Command::LoadApps(1),
            Command::RequestArt {
                host: 1,
                app: 7,
                version: String::new(),
            },
            Command::RequestCardArt {
                host: 1,
                app: 7,
                version: String::new(),
            },
            Command::RequestHeroArt {
                host: 1,
                app: 7,
                version: String::new(),
            },
            Command::WantFacts(Vec::new()),
        ] {
            assert!(by_itself(&asks));
        }
        for pressed in [
            Command::Launch {
                host: 1,
                app: 7,
                resume: false,
            },
            Command::Wake(1),
            Command::OpenApps(1),
            Command::CloseGame(1),
        ] {
            assert!(!by_itself(&pressed));
        }
    }

    #[test]
    fn a_press_meant_for_the_browser_does_not_reach_play() {
        let opened = Instant::now();
        let page = LinkPage {
            screen: Screen::Hosts,
            opened,
            used: false,
        };
        let soon = opened + Duration::from_millis(PRESS_GUARD_MS - 1);
        for press in [
            SDL_EVENT_MOUSE_BUTTON_DOWN,
            SDL_EVENT_FINGER_DOWN,
            SDL_EVENT_KEY_DOWN,
            SDL_EVENT_GAMEPAD_BUTTON_DOWN,
        ] {
            assert!(page.refuses(press, soon));
            assert!(!page.refuses(press, opened + Duration::from_millis(PRESS_GUARD_MS)));
        }
        // Letting go of what was held before always gets through, or it would stay held.
        for release in [
            SDL_EVENT_MOUSE_BUTTON_UP,
            SDL_EVENT_FINGER_UP,
            SDL_EVENT_KEY_UP,
            SDL_EVENT_GAMEPAD_BUTTON_UP,
        ] {
            assert!(!page.refuses(release, opened));
        }
    }
}
