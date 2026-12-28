//! A link to a game on a paired PC: `rubylight://play?v=1&pc=&app=&name=`.
//!
//! `pc` is the PC's unique id, `app` the game's UUID or, without one, its number in the PC's list.
//! `name` is only ever the link's claim. Any web page or message can hold one, so it only ever shows
//! the game (`nightjar_policy::play_link`): it carries nothing that could say more, and an unknown
//! key means nothing. Values are percent-encoded UTF-8, as in a pairing link
//! ([`crate::pairing_uri`]).

use alloc::string::String;
use core::fmt::Write;

use crate::pairing_uri::{decode, encode, query_pairs, shown_text};

/// Scheme and path of every link to a game.
pub const PREFIX: &str = "rubylight://play?";
/// The same link as Windows' shell hands it to its handler: it adds the empty path's slash.
const SHELL_PREFIX: &str = "rubylight://play/?";
/// The link version this module reads and writes.
pub const VERSION: u32 = 1;
/// The longest link read, in bytes; a real one stays far below it.
pub const MAX_LEN: usize = crate::pairing_uri::MAX_LEN;
/// The longest id of a PC or a game, in bytes; both are UUIDs or little more.
const MAX_ID_LEN: usize = 200;

/// Why a link that means a game is not followed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Made by a newer Nightjar.
    Newer,
    /// Anything else that is not a whole link.
    Invalid,
}

/// A link to a game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayUri {
    /// The PC's unique id.
    pub pc: String,
    /// The game's UUID, or its number in the PC's app list.
    pub app: String,
    /// The game's name when the link was made: the link's claim.
    pub name: String,
}

impl PlayUri {
    pub fn to_uri(&self) -> String {
        let mut out = String::from(PREFIX);
        let _ = write!(out, "v={VERSION}&pc=");
        encode(&mut out, &self.pc);
        out.push_str("&app=");
        encode(&mut out, &self.app);
        out.push_str("&name=");
        encode(&mut out, &self.name);
        out
    }

    /// The text of a link to this game. None when its name or an id makes one that nobody could
    /// read, rather than a link that fails later.
    pub fn make(pc: &str, app: &str, name: &str) -> Option<String> {
        let link = Self {
            pc: pc.into(),
            app: app.into(),
            name: name.into(),
        };
        let uri = link.to_uri();
        (Self::parse(&uri).as_ref() == Ok(&link)).then_some(uri)
    }

    /// Whether a text is meant as a link to a game, whole or not.
    pub fn is_link(text: &str) -> bool {
        const STEM: &str = "rubylight://play";
        text.trim()
            .strip_prefix(STEM)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['?', '/', '#', '&']))
    }

    /// Parses a link. Another scheme or path, more than [`MAX_LEN`] bytes, a missing or empty `v`,
    /// `pc` or `app`, an id that is too long or holds a control character, a bad percent escape,
    /// text that is not UTF-8 and a repeated key reject it. Unknown keys are ignored.
    pub fn parse(uri: &str) -> Result<Self, Refused> {
        let uri = uri.trim();
        if uri.len() > MAX_LEN {
            return Err(Refused::Invalid);
        }
        let query = uri
            .strip_prefix(PREFIX)
            .or_else(|| uri.strip_prefix(SHELL_PREFIX))
            .ok_or(Refused::Invalid)?;
        // Before the rest is read: a newer link may hold what this version calls broken.
        let version = query
            .split('&')
            .find_map(|part| part.strip_prefix("v="))
            .and_then(decode)
            .ok_or(Refused::Invalid)?;
        match version.parse::<u32>() {
            Ok(VERSION) if version == "1" => {}
            Ok(newer) if newer > VERSION && version.bytes().all(|b| b.is_ascii_digit()) => {
                return Err(Refused::Newer);
            }
            _ => return Err(Refused::Invalid),
        }
        let pairs = query_pairs(query).ok_or(Refused::Invalid)?;
        let take = |key: &str| {
            pairs
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| value.as_str())
        };
        let id = |key: &str| {
            take(key)
                .filter(|id| {
                    !id.is_empty() && id.len() <= MAX_ID_LEN && !id.chars().any(char::is_control)
                })
                .map(String::from)
                .ok_or(Refused::Invalid)
        };
        Ok(Self {
            pc: id("pc")?,
            app: id("app")?,
            name: take("name").map(String::from).unwrap_or_default(),
        })
    }

    /// The link's name for a message, as a pairing link's is shown.
    pub fn shown_name(&self) -> String {
        shown_text(&self.name)
    }

    /// The game's number, when the link names it by that rather than by a UUID.
    pub fn app_number(&self) -> Option<u32> {
        (self.app.bytes().all(|b| b.is_ascii_digit()))
            .then(|| self.app.parse().ok())
            .flatten()
            .filter(|&id| id > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    fn link() -> PlayUri {
        PlayUri {
            pc: "0A1B2C3D-0000-1111-2222-333344445555#48089".into(),
            app: "6f9619ff-8b86-d011-b42d-00c04fc964ff".into(),
            name: "Hades II & more ä".into(),
        }
    }

    #[test]
    fn links_round_trip_with_encoding() {
        let uri = link().to_uri();
        assert_eq!(
            uri,
            "rubylight://play?v=1&pc=0A1B2C3D-0000-1111-2222-333344445555%2348089&app=6f9619ff-8b86-d011-b42d-00c04fc964ff&name=Hades%20II%20%26%20more%20%C3%A4"
        );
        assert_eq!(PlayUri::parse(&uri), Ok(link()));
    }

    #[test]
    fn a_link_reads_the_same_after_the_windows_shell_added_its_slash() {
        let from_shell = link().to_uri().replacen(PREFIX, SHELL_PREFIX, 1);
        assert_eq!(PlayUri::parse(&from_shell), Ok(link()));
        assert!(PlayUri::is_link(&from_shell));
    }

    #[test]
    fn a_broken_link_to_a_game_is_still_known_as_one() {
        for meant in [
            "rubylight://play",
            "rubylight://play/",
            "rubylight://play?",
            " rubylight://play?v=9&x\n",
            "rubylight://play/x?v=1",
        ] {
            assert!(PlayUri::is_link(meant), "{meant}");
            assert!(PlayUri::parse(meant).is_err(), "{meant}");
        }
        for other in [
            "rubylight://playlist?v=1",
            "rubylight://pair?v=1",
            "rubylight://invite#v=1",
            "https://play?v=1",
            "",
        ] {
            assert!(!PlayUri::is_link(other), "{other}");
        }
    }

    #[test]
    fn a_newer_link_is_told_from_a_broken_one() {
        let good = link().to_uri();
        for (version, refused) in [
            ("v=2", Refused::Newer),
            ("v=40", Refused::Newer),
            ("v=0", Refused::Invalid),
            ("v=", Refused::Invalid),
            ("v=01", Refused::Invalid),
            ("v=+2", Refused::Invalid),
            ("v=x", Refused::Invalid),
            ("v=99999999999", Refused::Invalid),
        ] {
            let other = good.replacen("v=1", version, 1);
            assert_eq!(PlayUri::parse(&other), Err(refused), "{version}");
        }
        // What a newer one holds is not this version's to judge.
        assert_eq!(
            PlayUri::parse("rubylight://play?v=2&profile&profile"),
            Err(Refused::Newer)
        );
    }

    #[test]
    fn bad_links_are_refused() {
        let good = link().to_uri();
        let long = format!("app={}", "a".repeat(MAX_ID_LEN + 1));
        for (from, to) in [
            ("v=1&", ""),
            ("&pc=", "&cp="),
            ("&app=", "&ppa="),
            ("app=6f9619ff-8b86-d011-b42d-00c04fc964ff", "app="),
            ("app=6f9619ff-8b86-d011-b42d-00c04fc964ff", long.as_str()),
            ("app=6f96", "app=%0A6f96"),
            ("&name=", "&app=2&name="),
            ("&name=", "&v=1&name="),
            ("%2348089", "%2"),
            ("%C3%A4", "%C3"),
            ("rubylight://", "https://"),
        ] {
            let bad = good.replacen(from, to, 1);
            assert_ne!(bad, good, "{from}");
            assert_eq!(PlayUri::parse(&bad), Err(Refused::Invalid), "{bad}");
        }
    }

    /// A link says which game, and nothing in it can ask for more than to be shown.
    #[test]
    fn whatever_else_a_link_says_means_nothing() {
        let good = link().to_uri();
        for more in [
            "&k=a5a5",
            "&start=1",
            "&cmd=calc.exe",
            "&client_command_start=calc.exe",
            "&client_command_end=calc.exe",
            "&otp=1234&pass=x",
            "&host=1.2.3.4",
        ] {
            assert_eq!(
                PlayUri::parse(&format!("{good}{more}")),
                Ok(link()),
                "{more}"
            );
        }
    }

    #[test]
    fn a_game_that_no_link_can_name_gets_none() {
        let good = link();
        assert_eq!(
            PlayUri::make(&good.pc, &good.app, &good.name),
            Some(good.to_uri())
        );
        for (pc, app) in [("", "7"), ("pc", ""), ("pc", "a\nb")] {
            assert_eq!(PlayUri::make(pc, app, "x"), None, "{pc:?} {app:?}");
        }
        assert_eq!(PlayUri::make("pc", "7", &"ä".repeat(4096)), None);
    }

    #[test]
    fn a_long_link_is_refused_at_any_size() {
        let good = link().to_uri();
        let fits = format!("{good}&x={}", "a".repeat(MAX_LEN - good.len() - 3));
        assert_eq!(fits.len(), MAX_LEN);
        assert!(PlayUri::parse(&fits).is_ok());
        for hostile in [
            format!("{fits}a"),
            format!("{good}{}", "&x=v".repeat(1024 * 1024)),
        ] {
            assert_eq!(PlayUri::parse(&hostile), Err(Refused::Invalid));
        }
    }

    #[test]
    fn a_game_is_a_uuid_or_a_number() {
        let named = |app: &str| {
            PlayUri {
                app: app.into(),
                ..link()
            }
            .app_number()
        };
        assert_eq!(named("1093255277"), Some(1_093_255_277));
        for uuid in [
            "6f9619ff-8b86-d011-b42d-00c04fc964ff",
            "0",
            "-4",
            "+4",
            "99999999999",
        ] {
            assert_eq!(named(uuid), None, "{uuid}");
        }
    }
}
