//! Local page links from macOS, the iPhone widget and Apple TV Top Shelf.

use crate::{console, ui::Screen};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Destination {
    Continue,
    Games,
    Pcs,
}

impl Destination {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        match text {
            "rubylight://nightjar/continue" => Some(Self::Continue),
            "rubylight://nightjar/games" => Some(Self::Games),
            "rubylight://nightjar/pcs" => Some(Self::Pcs),
            _ => None,
        }
    }

    // A cold URL can arrive before the first UI pass has populated Launcher::root.
    pub(crate) fn start_page(enabled: bool, sources: &[console::Source<'_>]) -> Screen {
        if console::opens_on_home(enabled, sources) {
            Screen::Home
        } else {
            Screen::Hosts
        }
    }

    pub(crate) fn page(
        self,
        sources: &[console::Source<'_>],
        recents: &[crate::config::Recent],
        hidden: &[crate::config::Favourite],
        root: Screen,
    ) -> Screen {
        match self {
            Self::Pcs => Screen::Hosts,
            Self::Games
                if sources.iter().any(|source| {
                    source.paired
                        && source.library.is_some_and(|library| {
                            library.games.iter().any(|game| {
                                !console::is_hidden(source, &game.install_id, game.app_id, hidden)
                            })
                        })
                }) =>
            {
                Screen::AllGames
            }
            Self::Games => root,
            // A game still running on a PC belongs here too, so exclude only hidden games.
            Self::Continue => console::recently_shown(sources, recents, &[], hidden, 1)
                .first()
                .map_or(root, |game| Screen::Game {
                    host: game.host,
                    app: game.app_id,
                }),
        }
    }
}

/// Take precedence over a pending automatic start at URL delivery. Waiting for the launcher
/// to be ready first would let its countdown finish. The inbox still waits for the PIN.
pub(crate) fn take_page_link(
    text: &str,
    playing: bool,
    links: &crate::link_channel::Inbox,
    play: &mut crate::open_play::OpenPlay,
    dialog: &mut crate::ui::Dialog,
) -> bool {
    if Destination::parse(text).is_none() {
        return is_page_link(text);
    }
    // Leave a stream or reconnect and its return page alone.
    if !playing {
        play.cancel_unarmed(dialog);
        links.put(text.to_owned());
    }
    true
}

/// Recognize the reserved host even when the URL is malformed.
pub(crate) fn is_page_link(text: &str) -> bool {
    let Some((scheme, rest)) = text.split_once(':') else {
        return false;
    };
    let authority = rest
        .trim_start_matches('/')
        .split(['/', '?', '#', '\\'])
        .next()
        .unwrap_or_default();
    let host = authority
        .rsplit('@')
        .next()
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default();
    scheme.eq_ignore_ascii_case("rubylight")
        && host
            .trim()
            .trim_end_matches('.')
            .eq_ignore_ascii_case("nightjar")
}

fn in_session(streaming: bool, reconnecting: bool, device_reconnect: bool, phone: bool) -> bool {
    streaming || reconnecting || device_reconnect || phone
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
impl crate::App {
    pub(crate) fn apple_page_link_blocked(&self) -> bool {
        #[cfg(target_os = "ios")]
        let phone = self.iphone.in_stream;
        #[cfg(not(target_os = "ios"))]
        let phone = false;

        in_session(
            self.streaming.is_some(),
            self.attempts
                .current()
                .is_some_and(|c| c.plan().reconnecting),
            self.has_pending_device_reconnect(),
            phone,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_fixed_widget_pages_open_and_an_empty_library_falls_back_to_home() {
        for (path, destination) in [
            ("continue", Destination::Continue),
            ("games", Destination::Games),
            ("pcs", Destination::Pcs),
        ] {
            let link = format!("rubylight://nightjar/{path}");
            assert_eq!(Destination::parse(&link), Some(destination));
            for extra in ["/launch", "?play=1", "#fragment", " "] {
                assert_eq!(Destination::parse(&format!("{link}{extra}")), None);
            }
            let page = destination.page(&[], &[], &[], Screen::Home);
            assert_eq!(
                page,
                if path == "pcs" {
                    Screen::Hosts
                } else {
                    Screen::Home
                }
            );
        }
        assert_eq!(Destination::parse("rubylight://play/continue"), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_command_line_shortcuts_respect_the_reserved_host_and_dialogs() {
        let links = crate::link_channel::Inbox::default();
        links.put("rubylight://nightjar/pcs".into());
        links.put("rubylight://nightjar/games?launch=1".into());
        assert_eq!(
            crate::play_link::take_waiting_link(&links, true, || true),
            None
        );
        assert_eq!(
            crate::play_link::take_waiting_link(&links, true, || false).as_deref(),
            Some("rubylight://nightjar/pcs")
        );
    }

    #[test]
    fn malformed_page_links_leave_a_waiting_pairing_link_in_place() {
        let links = crate::link_channel::Inbox::default();
        let mut play = crate::open_play::OpenPlay::default();
        let mut dialog = crate::ui::Dialog::None;
        let pairing = "rubylight://pair?v=1";
        for text in [
            "rubylight://nightjar",
            "rubylight:nightjar/games",
            r"rubylight://nightjar\games",
            "rubylight://nightjar /games",
            "rubylight://nightjar/continue/launch",
            "rubylight://nightjar/games?launch=1",
            "rubylight://nightjar/pcs#fragment",
            "rubylight://nightjar/Games",
            "RUBYLIGHT://Nightjar/games",
            "rubylight://nightjar:123/games",
            "rubylight://nightjar./games",
            "rubylight://user@nightjar/games",
        ] {
            for playing in [false, true] {
                links.put(pairing.into());
                assert!(take_page_link(
                    text,
                    playing,
                    &links,
                    &mut play,
                    &mut dialog
                ));
                assert_eq!(links.take().as_deref(), Some(pairing));
                assert!(matches!(dialog, crate::ui::Dialog::None));
            }
        }
        for text in [
            pairing,
            "rubylight://invite?v=1",
            "rubylight://play?v=1",
            "rubylight://nightjar-other/games",
            "rubylight://nightjarx/games",
        ] {
            assert!(!take_page_link(text, false, &links, &mut play, &mut dialog));
        }
    }

    #[test]
    fn starting_a_stream_discards_only_waiting_shortcuts() {
        let links = crate::link_channel::Inbox::default();
        links.put("rubylight://nightjar/games".into());
        links.discard_if(is_page_link);
        assert!(links.take().is_none());
        let pairing = "rubylight://pair?v=1";
        links.put(pairing.into());
        links.discard_if(is_page_link);
        assert_eq!(links.take().as_deref(), Some(pairing));
    }

    #[test]
    fn session_or_reconnect_discards_the_page_instead_of_deferring_it() {
        let links = crate::link_channel::Inbox::default();
        let mut play = crate::open_play::OpenPlay::default();
        let mut dialog = crate::ui::Dialog::None;
        for (streaming, reconnecting, device_reconnect, phone) in [
            (true, false, false, false),
            (false, true, false, false),
            (false, false, true, false),
            (false, false, false, true),
        ] {
            let blocked = in_session(streaming, reconnecting, device_reconnect, phone);
            assert!(take_page_link(
                "rubylight://nightjar/pcs",
                blocked,
                &links,
                &mut play,
                &mut dialog,
            ));
            assert!(links.take().is_none());
        }
    }

    #[test]
    fn warm_page_links_replace_the_waiting_page_and_open_once_ready() {
        let links = crate::link_channel::Inbox::default();
        let mut play = crate::open_play::OpenPlay::default();
        let mut dialog = crate::ui::Dialog::None;
        for url in ["rubylight://nightjar/games", "rubylight://nightjar/pcs"] {
            assert!(take_page_link(url, false, &links, &mut play, &mut dialog));
            assert_eq!(
                crate::play_link::take_waiting_link(&links, true, || true),
                None
            );
        }
        // The same launcher-ready gate is closed by the PIN screen or an open dialog.
        assert_eq!(
            crate::play_link::take_waiting_link(&links, false, || false),
            None
        );
        assert_eq!(
            crate::play_link::take_waiting_link(&links, true, || false)
                .as_deref()
                .and_then(Destination::parse),
            Some(Destination::Pcs),
        );
        assert!(links.take().is_none());
    }

    #[test]
    fn pages_respect_pairing_visibility_and_installed_recents() {
        use crate::config::{Favourite, HostRecord, Recent};
        use nightjar_policy::console::{ClassicApp, ClassicApps, classic_library};
        use std::sync::Arc;

        let record = HostRecord {
            unique_id: "pc".into(),
            server_certificate: Some("paired".into()),
            ..Default::default()
        };
        let mut hosts = crate::hosts::Hosts::without_discovery(vec![record], Arc::new(|| {}));
        let host = &mut hosts.list[0];
        let apps = ClassicApps {
            apps: [7, 9]
                .map(|id| ClassicApp {
                    id,
                    name: format!("Game {id}"),
                    uuid: id.to_string(),
                    art_version: String::new(),
                })
                .to_vec(),
            ..Default::default()
        };
        host.classic = Some(Arc::new(classic_library(&apps, None)));
        let recent = [7, 9].map(|id| Recent {
            host: "pc".into(),
            install_id: id.to_string(),
            app_id: id,
            title: format!("Game {id}"),
            at: 100 - u64::from(id),
        });
        let hidden = [Favourite {
            host: "pc".into(),
            install_id: "7".into(),
            app_id: 7,
            title: "Game 7".into(),
        }];
        let page = |host: &crate::hosts::Host| {
            let view = host.ui_view();
            let sources = [console::Source::of(&view)];
            Destination::Continue.page(&sources, &recent, &hidden, Screen::Hosts)
        };
        assert_eq!(
            page(host),
            Screen::Game {
                host: host.id,
                app: 9
            }
        );
        // Siri continues the game this page shows, and none when it shows none.
        let siri = |host: &crate::hosts::Host, hidden: &[Favourite]| {
            let view = host.ui_view();
            crate::open_play::last_shown(&[console::Source::of(&view)], &recent, hidden)
                .map(|target| (target.host, target.game.host, target.game.title))
        };
        assert_eq!(
            siri(host, &hidden),
            Some((host.id, "pc".into(), "Game 9".into()))
        );
        let games = |host: &crate::hosts::Host, hidden: &[Favourite]| {
            let view = host.ui_view();
            let sources = [console::Source::of(&view)];
            Destination::Games.page(&sources, &[], hidden, Screen::Hosts)
        };
        assert_eq!(games(host, &hidden), Screen::AllGames);
        let all_hidden = [
            hidden[0].clone(),
            Favourite {
                host: "pc".into(),
                install_id: "9".into(),
                app_id: 9,
                title: "Game 9".into(),
            },
        ];
        assert_eq!(games(host, &all_hidden), Screen::Hosts);
        assert_eq!(siri(host, &all_hidden), None);
        let view = host.ui_view();
        let mut sources = [console::Source::of(&view)];
        sources[0].classic = false;
        let root = Destination::start_page(true, &sources);
        assert_eq!(root, Screen::Home);
        assert_eq!(Destination::start_page(false, &sources), Screen::Hosts);
        for destination in [Destination::Continue, Destination::Games] {
            assert_eq!(
                destination.page(&sources, &[], &all_hidden, root),
                Screen::Home
            );
        }
        Arc::make_mut(host.classic.as_mut().unwrap()).games[1].installed = Some(false);
        assert_eq!(page(host), Screen::Hosts);
        host.record.server_certificate = None;
        assert_eq!(siri(host, &[]), None);
        assert_eq!(games(host, &[]), Screen::Hosts);
        Arc::make_mut(host.classic.as_mut().unwrap()).games[1].installed = Some(true);
        assert_eq!(page(host), Screen::Hosts);
    }
}
