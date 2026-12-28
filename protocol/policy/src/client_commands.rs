//! Commands the player's own computer runs when a stream starts and ends (nightjar#479).
//!
//! A layer holds a start command, an end command and whether the launch waits for the start.
//! The nearest layer that sets a start or end command wins as a whole, and a layer can clear both
//! to say none. The commands are desktop-only and typed here, never imported or synced.

/// How long a launch may wait for the start command when "Wait until finished" is on.
pub const START_WAIT_LIMIT_MS: u64 = 10_000;
/// The longest command line the settings page accepts.
pub const MAX_COMMAND_CHARS: usize = 2048;
/// The settings keys of one client command layer.
pub const KEYS: [&str; 3] = [
    "client_command_start",
    "client_command_end",
    "client_command_wait",
];

/// Which layer supplied the commands used for a stream.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layer {
    #[default]
    All,
    Pc,
    Game,
}

impl Layer {
    /// A stable key for a stream's settings and crash note.
    pub fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Pc => "pc",
            Self::Game => "game",
        }
    }
}

/// One resolved pair of client commands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Commands {
    pub start: String,
    pub end: String,
    pub wait: bool,
}

impl Commands {
    /// Whether there is neither a start nor an end command.
    pub fn is_empty(&self) -> bool {
        self.start.trim().is_empty() && self.end.trim().is_empty()
    }
}

/// Clear the inherited pair and wait before applying a layer with either command.
/// An explicit empty string counts. A wait-only override keeps the pair.
pub fn replaces_pair(start: Option<&str>, end: Option<&str>) -> bool {
    start.is_some() || end.is_some()
}

/// The layer whose commands win: the nearest of the game, the PC and all PCs that sets one.
pub fn layer_with_commands(game_has: bool, pc_has: bool) -> Layer {
    if game_has {
        Layer::Game
    } else if pc_has {
        Layer::Pc
    } else {
        Layer::All
    }
}

/// Whether `key` is one of the client command settings keys.
pub fn is_key(key: &str) -> bool {
    KEYS.contains(&key)
}

/// Whether a command can be stored and passed to the system shell.
pub fn valid_command(command: &str) -> bool {
    command.chars().count() <= MAX_COMMAND_CHARS && !command.contains('\0')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearest_layer_with_a_command_wins_as_a_whole() {
        assert!(replaces_pair(Some("start-pc"), None));
        assert!(replaces_pair(None, Some("end-game")));
        assert!(replaces_pair(Some(""), Some("")));
        assert!(replaces_pair(None, Some("")));
    }

    #[test]
    fn a_layer_that_only_sets_wait_keeps_the_commands_below_it() {
        assert!(!replaces_pair(None, None));
    }

    #[test]
    fn the_nearest_layer_that_sets_a_command_is_named() {
        assert_eq!(layer_with_commands(false, false), Layer::All);
        assert_eq!(layer_with_commands(false, true), Layer::Pc);
        assert_eq!(layer_with_commands(true, true), Layer::Game);
        assert!(KEYS.iter().all(|key| is_key(key)));
        assert!(!is_key("client_command_other"));
        assert_eq!(START_WAIT_LIMIT_MS, 10_000);
    }

    #[test]
    fn blank_or_overlong_commands_are_recognized() {
        assert!(valid_command("taskkill /im steam.exe"));
        assert!(valid_command(""));
        assert!(!valid_command(&"x".repeat(MAX_COMMAND_CHARS + 1)));
        assert!(!valid_command("echo a\0b"));
        assert!(Commands::default().is_empty());
        assert!(
            !Commands {
                end: "cleanup".into(),
                ..Default::default()
            }
            .is_empty()
        );
    }
}
