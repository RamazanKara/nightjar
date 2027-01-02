//! `GET /session` and the session actions.
use serde::{Deserialize, Serialize};

use crate::error::ErrorCode;

/// A specific run of a game, as seen by the device confirming Quit.
/// Returning from another game invalidates earlier confirmations, even
/// when the PC resumes the same process. This grants no permission.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameTarget {
    pub app_id: u32,
    pub generation: String,
    pub returns: u64,
    /// The generation identifies this device's own launch instead of the foreground game.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub separate: bool,
}

impl GameTarget {
    pub fn for_stream(app_id: u32, id: &str) -> Self {
        Self {
            app_id,
            generation: id.into(),
            returns: 0,
            separate: true,
        }
    }

    pub fn is_valid(&self) -> bool {
        self.app_id != 0
            && (!self.separate || self.returns == 0)
            && crate::quick_suspend::valid_generation(&self.generation)
    }

    pub fn parse(text: &str) -> Option<Self> {
        let (id, rest) = text.split_once('.')?;
        let (generation, count) = rest.split_once('.')?;
        if generation.len() != 36 {
            return None;
        }
        let app_id = id.parse().ok()?;
        let target = if count == "stream" {
            Self::for_stream(app_id, generation)
        } else {
            Self {
                app_id,
                generation: generation.into(),
                returns: count.parse().ok()?,
                separate: false,
            }
        };
        (target.is_valid() && target.to_string() == text).then_some(target)
    }
}

impl std::fmt::Display for GameTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.", self.app_id, self.generation)?;
        if self.separate {
            f.write_str("stream")
        } else {
            write!(f, "{}", self.returns)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Idle,
    Preparing,
    Launching,
    Streaming,
    Suspended,
    Stopping,
    /// A state from a newer host: clients treat it as `idle` with no actions.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Owner {
    None,
    You,
    OtherDevice,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionId {
    Resume,
    Disconnect,
    End,
    CloseGame,
    /// An action from a newer host: clients hide it.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    pub id: ActionId,
    pub allowed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<ErrorCode>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionApp {
    pub install_id: String,
    pub app_id: u32,
    pub title: String,
}

/// Availability of `POST /session/switch-user` for the calling device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwitchUserStatus {
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Accepted response from `POST /session/switch-user`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwitchUserAccepted {
    pub expires_in_s: u32,
    pub message: String,
}

/// What a launcher (Steam, Epic, EA app, Ubisoft Connect) is showing in place of the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LauncherKind {
    /// An update, install or download is in the way.
    Update,
    /// The launcher wants a sign in, a verification code or a confirmation of the account.
    SignIn,
    /// A dialog the host cannot classify: a licence, a settings question, a dismissable
    /// notice. `window_title` names it.
    Prompt,
    /// Windows asks for administrator permission on its secure desktop (UAC). Only in a
    /// launch curtain's prompt ([`crate::curtain`]); a client without it shows a prompt.
    Uac,
    /// A kind from a newer host: clients show it as `prompt`.
    #[serde(other)]
    Unknown,
}

/// The game was launched and a launcher window is up instead of it. The host never clicks
/// through: the person at the PC, or the client with the host's own remote input, does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LauncherNotice {
    /// `steam`, `epic`, `ea`, `ubisoft` or the launcher's id from the library.
    pub launcher: String,
    pub kind: LauncherKind,
    /// The launcher window's title, at most 120 characters.
    pub window_title: String,
    /// When the host first saw it.
    pub since_unix_ms: u64,
}

/// What the host does before it starts the game, when that takes a while.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchStep {
    /// Steam closes and starts again with the account the PC's owner chose for the device. Which
    /// account is never said.
    SteamAccount,
    /// A step from a newer host: clients show their usual line.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileState {
    /// The host is writing the settings.
    Applying,
    Applied,
    /// The settings were not applied; `message` says why. The game runs without them.
    Failed,
    #[serde(other)]
    Unknown,
}

/// The Radeon profile of the running game (`radeon-profile` in the app), as the host applied it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RadeonProfile {
    /// `competitive`, `smoothness`, `quality` or `custom`.
    pub profile: String,
    pub state: ProfileState,
    /// Why the profile failed, or what it left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The setting ids the host wrote. They go back when the session ends.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub revision: u64,
    pub state: State,
    pub owner: Owner,
    /// `null` for other devices and without View or Launch permission.
    pub app: Option<SessionApp>,
    pub game_running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_unix_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspended_until_unix_ms: Option<u64>,
    /// Present while a launcher shows a prompt or an update instead of the game; the owner
    /// only. Only when the host lists `session.launcher` in its features.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher: Option<LauncherNotice>,
    /// Present while the launch waits for this step; the owner only. Only when the host lists
    /// `session.launch_step` in its features.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_step: Option<LaunchStep>,
    /// The Radeon profile of the app, while the session runs it; the owner only. Only when
    /// the host lists `radeon.profile` in its features.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radeon_profile: Option<RadeonProfile>,
    /// True while the caller's microphone reaches the host but another device's plays: one
    /// microphone plays at a time. Absent otherwise. Only when the host lists
    /// `session.mic_only` in its features.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub microphone_busy: bool,
    /// The running game and the device playing it, when that is another device; for callers
    /// with List or View permission. Only when the host lists `session.continue_here` in its
    /// features.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playing_on: Option<PlayingOn>,
    /// The caller's stream moved to another device, within the last two minutes, and that device
    /// is on its way or streaming. Only when the host lists `session.continue_here` in its
    /// features.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_to: Option<MovedTo>,
    /// The running game is the caller's: its resume finds it, whether or not a session holds it
    /// (a game without a kept display has none between streams). Together with `moved_to` gone,
    /// this is how a device that was told its stream moved learns that the move failed. Only when
    /// the host lists `session.continue_here` in its features.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub owns_game: bool,
    /// The press that took the caller's stream or kept display failed, and the game went back to
    /// another device: its `moved_to` is gone because nothing moved, not because it ran out. Only
    /// when the host lists `session.continue_here` in its features.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub press_failed: bool,
    pub actions: Vec<Action>,
}

/// The game another device plays, as [`Session::playing_on`] names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayingOn {
    /// The device's name, as it was paired.
    pub device: String,
    pub app: SessionApp,
}

/// Where the caller's stream went, as [`Session::moved_to`] says it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovedTo {
    /// The device's name, as it was paired; empty for callers without List or View permission.
    pub device: String,
    pub since_unix_ms: u64,
}

/// `POST /session/couch-menu`: open or close the menu the host draws into the caller's
/// stream. Idempotent. Only when the host lists `session.couch_menu` in its features.
/// A request: unknown fields are rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CouchMenuRequest {
    pub open: bool,
}

/// The reply to [`CouchMenuRequest`]: whether the menu is open now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CouchMenu {
    pub open: bool,
}

#[cfg(test)]
mod tests {
    use super::{CouchMenu, CouchMenuRequest, GameTarget, Session};
    use crate::capabilities::Capabilities;
    use crate::feature;

    #[test]
    fn game_target_distinguishes_a_separate_stream_from_the_foreground() {
        let id = "894b8bf0-26b8-4efb-838e-d28159281a1b";
        let stream = GameTarget::for_stream(17, id);
        assert_eq!(stream.to_string(), format!("17.{id}.stream"));
        assert_eq!(
            GameTarget::parse(&stream.to_string()).as_ref(),
            Some(&stream)
        );
        let json = serde_json::to_value(&stream).unwrap();
        assert_eq!(json["separate"], true);
        assert_eq!(serde_json::from_value::<GameTarget>(json).unwrap(), stream);
        let old = format!(r#"{{"app_id":17,"generation":"{id}","returns":0}}"#);
        let foreground: GameTarget = serde_json::from_str(&old).unwrap();
        assert_eq!(serde_json::to_string(&foreground).unwrap(), old);
        assert_eq!(foreground.to_string(), format!("17.{id}.0"));
        assert_ne!(stream, foreground);
        assert!(
            !GameTarget {
                returns: 1,
                ..stream
            }
            .is_valid()
        );
        for invalid in ["separate", "17.bad.stream", &format!("017.{id}.stream")] {
            assert!(GameTarget::parse(invalid).is_none());
        }
    }

    #[test]
    fn couch_menu_request_round_trips_and_stays_strict() {
        let request: CouchMenuRequest = serde_json::from_str(r#"{"open":true}"#).unwrap();
        assert_eq!(request, CouchMenuRequest { open: true });
        let text = serde_json::to_string(&CouchMenuRequest { open: false }).unwrap();
        assert_eq!(text, r#"{"open":false}"#);
        for bad in [
            r#"{"open":true,"page":"radeon"}"#,
            "{}",
            r#"{"open":"yes"}"#,
        ] {
            assert!(
                serde_json::from_str::<CouchMenuRequest>(bad).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn couch_menu_reply_round_trips_and_ignores_new_fields() {
        let reply: CouchMenu = serde_json::from_str(r#"{"open":false}"#).unwrap();
        assert_eq!(reply, CouchMenu { open: false });
        let text = serde_json::to_string(&CouchMenu { open: true }).unwrap();
        assert_eq!(text, r#"{"open":true}"#);
        let newer: CouchMenu = serde_json::from_str(r#"{"open":true,"page":"main"}"#).unwrap();
        assert!(newer.open);
    }

    #[test]
    fn a_session_says_where_a_stream_moved_only_when_it_did() {
        let old = r#"{"revision":1,"state":"idle","owner":"none","app":null,
            "game_running":false,"actions":[]}"#;
        let session: Session = serde_json::from_str(old).unwrap();
        assert!(session.playing_on.is_none() && session.moved_to.is_none());
        let text = serde_json::to_string(&session).unwrap();
        assert!(!text.contains("playing_on") && !text.contains("moved_to"));
        let moved = r#"{"revision":1,"state":"idle","owner":"none","app":null,
            "game_running":true,"actions":[],
            "playing_on":{"device":"Phone","app":{"install_id":"a","app_id":1,"title":"Game"}},
            "moved_to":{"device":"TV","since_unix_ms":5}}"#;
        let session: Session = serde_json::from_str(moved).unwrap();
        assert_eq!(session.playing_on.unwrap().device, "Phone");
        assert_eq!(session.moved_to.unwrap().device, "TV");
        assert_eq!(feature::CONTINUE_HERE, "session.continue_here");
    }

    #[test]
    fn capabilities_of_a_1_0_host_still_parse_without_the_feature() {
        let old = r#"{"api_version":1,"host":{"name":"PC","version":"2.6.0","unique_id":"X"},
            "features":["library","session","session.close_game","radeon.read","radeon.write"],
            "permissions":{"list":true,"view":true,"launch":true,"host_control":false}}"#;
        let capabilities: Capabilities = serde_json::from_str(old).unwrap();
        assert!(
            !capabilities
                .features
                .iter()
                .any(|f| f == feature::COUCH_MENU)
        );
        assert_eq!(feature::COUCH_MENU, "session.couch_menu");
    }
}
