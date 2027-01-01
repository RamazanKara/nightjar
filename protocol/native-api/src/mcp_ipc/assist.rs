//! AI troubleshooting over the local MCP bridge: what an assistant may ask, and
//! the owner's consent ([`AssistGuard`]) every answer needs.
//!
//! Separate from computer use: an assistant with this access reads stream
//! measurements and may *propose* a setting, but never sees the screen, sends
//! input or reads the clipboard. `rubylight-mcp` makes the token itself, sends
//! it with [`AssistCall::Request`] and keeps it in memory; the owner's Allow
//! makes that token valid for [`GRANT_MS`]. The assistant's model never sees it.
//!
//! Allow covers measurements and settings, to read. The log and suggesting a
//! setting are an [`AssistRight`] each, which the owner turns on one by one for
//! the access in force; a new access starts without them.
//!
//! Every `now_ms` here is a monotonic clock of the bridge's own, never the wall
//! clock, so setting the PC's clock back cannot lengthen an access.

use std::collections::VecDeque;
use std::fmt;

use serde::{Deserialize, Serialize};

use super::{McpErrorCode, McpIpcError};

pub mod proposals;

/// How long an Allow lasts.
pub const GRANT_MS: u64 = 60 * 60 * 1000;
/// How long a request waits for the owner before it lapses.
pub const PENDING_MS: u64 = 5 * 60 * 1000;
/// How long after a Don't allow or End access nobody may ask again.
pub const DENIED_MS: u64 = 60 * 1000;
/// Calls an assistant may make in one second.
pub const CALLS_PER_SECOND: usize = 5;
/// Hex characters of an [`AssistToken`]: 256 bits.
pub const TOKEN_CHARS: usize = 64;
/// The longest assistant name and reason shown to the owner.
const MAX_CLIENT_CHARS: usize = 40;
const MAX_REASON_CHARS: usize = 200;

/// The secret that ties calls to the access the owner allowed.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AssistToken(String, #[serde(skip)] Option<u64>);

impl AssistToken {
    pub fn new(hex: impl Into<String>) -> Self {
        Self(hex.into(), None)
    }

    /// Only the receiving bridge can attach its connection identity. It is never on the wire.
    pub fn on_connection(mut self, connection: Option<u64>) -> Self {
        self.1 = connection;
        self
    }

    fn well_formed(&self) -> bool {
        self.0.len() == TOKEN_CHARS && self.0.bytes().all(|b| b.is_ascii_hexdigit())
    }

    /// Compares without stopping at the first difference.
    fn matches(&self, other: &Self) -> bool {
        self.1 == other.1
            && self.0.len() == other.0.len()
            && self
                .0
                .bytes()
                .zip(other.0.bytes())
                .fold(0, |different, (a, b)| different | (a ^ b))
                == 0
    }
}

impl fmt::Debug for AssistToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AssistToken(<redacted>)")
    }
}

/// One setting an assistant would like changed. The value is the text the
/// settings file holds; empty goes back to the default. `device` is a mark such
/// as `device-2`; without one the change is for all devices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssistChange {
    pub setting: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
}

/// What an assistant asks the bridge.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
pub enum AssistCall {
    /// Ask the owner for access. `client` and `reason` are the assistant's own
    /// words and are shown as such.
    Request { client: String, reason: String },
    /// Whether there is access, and for how long.
    Status,
    /// The PC or app: version, encoder, displays, devices, warnings.
    Overview,
    /// Ended streams, newest first.
    Streams {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<usize>,
    },
    /// One reading of every running stream.
    Live,
    /// What limits a stream: the running one, or an ended one by its mark.
    Doctor {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stream: Option<String>,
    },
    /// Known problems found in the log, and its last lines, redacted.
    Logs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<usize>,
        /// Only warnings and errors.
        #[serde(default)]
        problems_only: bool,
    },
    /// The streaming settings an assistant may read and propose.
    Settings,
    /// Ask the owner to change settings. Nothing changes until they apply it.
    Propose {
        changes: Vec<AssistChange>,
        reason: String,
    },
    /// What became of the proposals.
    Proposals,
}

/// What an access does not cover until the owner turns it on for that access.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssistRight {
    /// Read the log: free text, in which a filter may miss a name.
    Log,
    /// Suggest settings, for the owner to apply or decline.
    Suggest,
}

/// The rights the owner turned on for the access in force. None at first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AssistRights {
    pub log: bool,
    pub suggest: bool,
}

impl AssistRights {
    fn has(self, right: AssistRight) -> bool {
        match right {
            AssistRight::Log => self.log,
            AssistRight::Suggest => self.suggest,
        }
    }
}

impl AssistCall {
    /// The right it needs beyond the access itself.
    pub fn right(&self) -> Option<AssistRight> {
        match self {
            Self::Logs { .. } => Some(AssistRight::Log),
            Self::Propose { .. } => Some(AssistRight::Suggest),
            Self::Request { .. }
            | Self::Status
            | Self::Overview
            | Self::Streams { .. }
            | Self::Live
            | Self::Doctor { .. }
            | Self::Settings
            | Self::Proposals => None,
        }
    }

    /// The name the owner reads in the activity list.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Request { .. } => "request",
            Self::Status => "status",
            Self::Overview => "overview",
            Self::Streams { .. } => "streams",
            Self::Live => "live",
            Self::Doctor { .. } => "doctor",
            Self::Logs { .. } => "logs",
            Self::Settings => "settings",
            Self::Propose { .. } => "propose",
            Self::Proposals => "proposals",
        }
    }
}

/// Where the owner's consent stands for one token.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssistAccess {
    /// The owner has not turned AI troubleshooting on.
    Off,
    /// Nobody asked, the access ran out, or the owner ended it.
    None,
    /// The owner has not answered yet.
    Waiting,
    Allowed,
}

/// The answer to [`AssistCall::Request`] and [`AssistCall::Status`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssistStatus {
    pub access: AssistAccess,
    /// Until the access or the request lapses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_seconds: Option<u64>,
    /// What the access covers beyond measurements and settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rights: Option<AssistRights>,
}

/// One kind of call, for the owner's activity list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AssistActivity {
    /// When it was last made.
    pub seconds_ago: u64,
    pub call: &'static str,
    pub ok: bool,
    /// How often since the access began.
    pub times: u32,
}

/// A request waiting for the owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AssistPending {
    pub id: String,
    pub client: String,
    pub reason: String,
    pub remaining_seconds: u64,
}

/// The access in force.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AssistGrant {
    pub id: String,
    pub client: String,
    pub reason: String,
    pub rights: AssistRights,
    pub remaining_seconds: u64,
}

/// What the owner sees.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AssistSnapshot {
    pub connected: bool,
    pub enabled: bool,
    pub pending: Option<AssistPending>,
    pub grant: Option<AssistGrant>,
    /// Newest first.
    pub activity: Vec<AssistActivity>,
}

struct Asked {
    token: AssistToken,
    client: String,
    reason: String,
}

struct Pending {
    id: String,
    asked: Asked,
    until_ms: u64,
}

struct Grant {
    id: String,
    asked: Asked,
    rights: AssistRights,
    since_ms: u64,
    until_ms: u64,
}

struct Noted {
    last_ms: u64,
    call: &'static str,
    ok: bool,
    times: u32,
}

/// The owner's consent: off, or on and then allowed for one token at a time.
#[derive(Default)]
pub struct AssistGuard {
    connected: std::collections::BTreeSet<u64>,
    enabled: bool,
    pending: Option<Pending>,
    grant: Option<Grant>,
    denied_until_ms: u64,
    requests: u64,
    calls_ms: VecDeque<u64>,
    /// One entry for each kind of call, the last one made at the end.
    activity: Vec<Noted>,
}

impl AssistGuard {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            ..Self::default()
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// The owner's switch. Off ends the access and forgets a waiting request.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.connected.clear();
            self.target_changed();
        }
    }

    /// Keep a connected helper connected, but drop the old question and all rights.
    pub fn target_changed(&mut self) {
        self.pending = None;
        self.grant = None;
    }

    /// Drop exactly this pipe's consent. A probe cannot end somebody else's session.
    pub fn disconnect(&mut self, connection: u64) {
        self.connected.remove(&connection);
        self.pending
            .take_if(|p| p.asked.token.1 == Some(connection));
        self.grant.take_if(|g| g.asked.token.1 == Some(connection));
    }

    pub fn in_use(&mut self, now_ms: u64) -> bool {
        self.expire(now_ms);
        self.pending.is_some() || self.grant.is_some()
    }

    fn expire(&mut self, now_ms: u64) {
        if self.pending.as_ref().is_some_and(|p| now_ms >= p.until_ms) {
            self.pending = None;
        }
        if self.grant.as_ref().is_some_and(|g| now_ms >= g.until_ms) {
            self.grant = None;
        }
    }

    /// An assistant asks. Allowed already, it stays allowed; another assistant's
    /// access goes on until the owner allows the new one.
    pub fn request(
        &mut self,
        token: &AssistToken,
        client: &str,
        reason: &str,
        now_ms: u64,
    ) -> Result<AssistStatus, McpIpcError> {
        self.expire(now_ms);
        if !self.enabled {
            return Err(off());
        }
        if !token.well_formed() {
            return Err(McpIpcError::new(
                McpErrorCode::Invalid,
                "the access token must be 256 bits in hex",
            ));
        }
        if self.holds(token) {
            return Ok(self.status(token, now_ms));
        }
        if let Some(pending) = &self.pending {
            return if pending.asked.token.matches(token) {
                Ok(self.status(token, now_ms))
            } else {
                Err(McpIpcError::new(
                    McpErrorCode::Busy,
                    "another assistant is waiting for the owner's answer; it lapses after five minutes",
                ))
            };
        }
        if now_ms < self.denied_until_ms {
            return Err(McpIpcError::new(
                McpErrorCode::RateLimited,
                "the owner said no or ended the access; do not ask again unless they tell you to, and then after a minute",
            ));
        }
        self.requests += 1;
        self.pending = Some(Pending {
            id: match token.1 {
                Some(connection) => {
                    // A stale click must not match the first request after a listener restart.
                    use std::hash::{BuildHasher, RandomState};
                    let generation = RandomState::new().hash_one((connection, self.requests));
                    format!("ask-{generation:016x}-{}", self.requests)
                }
                None => format!("ask-{}", self.requests),
            },
            asked: Asked {
                token: token.clone(),
                client: shown(client, MAX_CLIENT_CHARS),
                reason: shown(reason, MAX_REASON_CHARS),
            },
            until_ms: now_ms.saturating_add(PENDING_MS),
        });
        self.note("request", true, now_ms);
        Ok(self.status(token, now_ms))
    }

    fn holds(&self, token: &AssistToken) -> bool {
        self.grant
            .as_ref()
            .is_some_and(|grant| grant.asked.token.matches(token))
    }

    /// Where `token` stands.
    pub fn status(&mut self, token: &AssistToken, now_ms: u64) -> AssistStatus {
        if self.enabled
            && let Some(connection) = token.1
        {
            self.connected.insert(connection);
        }
        self.expire(now_ms);
        let left = |until: u64| Some(until.saturating_sub(now_ms).div_ceil(1000));
        let mut rights = None;
        let (access, remaining_seconds) = if !self.enabled {
            (AssistAccess::Off, None)
        } else if let Some(grant) = self.grant.as_ref().filter(|g| g.asked.token.matches(token)) {
            rights = Some(grant.rights);
            (AssistAccess::Allowed, left(grant.until_ms))
        } else if let Some(pending) = self
            .pending
            .as_ref()
            .filter(|p| p.asked.token.matches(token))
        {
            (AssistAccess::Waiting, left(pending.until_ms))
        } else {
            (AssistAccess::None, None)
        };
        AssistStatus {
            access,
            remaining_seconds,
            rights,
        }
    }

    /// Whether `token` may make `call` now. Counts it against the rate.
    pub fn authorize(
        &mut self,
        token: &AssistToken,
        call: &AssistCall,
        now_ms: u64,
    ) -> Result<(), McpIpcError> {
        let status = self.status(token, now_ms);
        match status.access {
            AssistAccess::Off => return Err(off()),
            AssistAccess::None => {
                return Err(McpIpcError::new(
                    McpErrorCode::AwaitingApproval,
                    "no access: ask the owner first, an access lasts one hour",
                ));
            }
            AssistAccess::Waiting => {
                return Err(McpIpcError::new(
                    McpErrorCode::AwaitingApproval,
                    "the owner has not answered yet",
                ));
            }
            AssistAccess::Allowed => {}
        }
        if let Some(right) = call.right()
            && !status.rights.unwrap_or_default().has(right)
        {
            return Err(McpIpcError::new(
                McpErrorCode::Unsupported,
                match right {
                    AssistRight::Log => {
                        "your access does not cover the log; only if you need it, ask the owner to turn on reading the log beside your access"
                    }
                    AssistRight::Suggest => {
                        "your access does not cover suggesting settings; tell the owner what to change and where, or ask them to turn suggestions on beside your access"
                    }
                },
            ));
        }
        while self
            .calls_ms
            .front()
            .is_some_and(|at| now_ms.saturating_sub(*at) >= 1000)
        {
            self.calls_ms.pop_front();
        }
        if self.calls_ms.len() >= CALLS_PER_SECOND {
            return Err(McpIpcError::new(
                McpErrorCode::RateLimited,
                format!("at most {CALLS_PER_SECOND} calls a second"),
            ));
        }
        self.calls_ms.push_back(now_ms);
        Ok(())
    }

    /// Lists a call for the owner.
    pub fn note(&mut self, call: &'static str, ok: bool, now_ms: u64) {
        // By kind, so no number of other calls pushes out that the log was read.
        let before = self
            .activity
            .iter()
            .position(|noted| noted.call == call && noted.ok == ok)
            .map_or(0, |at| self.activity.remove(at).times);
        self.activity.push(Noted {
            last_ms: now_ms,
            call,
            ok,
            times: before.saturating_add(1),
        });
    }

    /// The owner allows request `id`, without any [`AssistRight`]. False when that
    /// request is gone, so a late click never allows somebody else's.
    pub fn allow(&mut self, id: &str, now_ms: u64) -> bool {
        self.expire(now_ms);
        match self.pending.take_if(|pending| pending.id == id) {
            Some(pending) if self.enabled => {
                self.grant = Some(Grant {
                    id: pending.id,
                    asked: pending.asked,
                    rights: AssistRights::default(),
                    since_ms: now_ms,
                    until_ms: now_ms.saturating_add(GRANT_MS),
                });
                // What an earlier assistant read says nothing about this one.
                self.activity.clear();
                true
            }
            _ => false,
        }
    }

    /// The owner turns `right` on or off for access `id`. False when another access
    /// or none is in force.
    pub fn set_right(&mut self, id: &str, right: AssistRight, on: bool, now_ms: u64) -> bool {
        self.expire(now_ms);
        let Some(grant) = self.grant.as_mut().filter(|grant| grant.id == id) else {
            return false;
        };
        match right {
            AssistRight::Log => grant.rights.log = on,
            AssistRight::Suggest => grant.rights.suggest = on,
        }
        true
    }

    /// When the access in force began.
    pub fn since(&mut self, now_ms: u64) -> Option<u64> {
        self.expire(now_ms);
        self.grant.as_ref().map(|grant| grant.since_ms)
    }

    /// The same, if it covers suggesting settings. A suggestion from before, or without
    /// that right, is no longer on offer.
    pub fn suggests_since(&mut self, now_ms: u64) -> Option<u64> {
        self.expire(now_ms);
        let grant = self.grant.as_ref()?;
        grant.rights.suggest.then_some(grant.since_ms)
    }

    /// The owner refuses request `id`.
    pub fn deny(&mut self, id: &str, now_ms: u64) -> bool {
        self.expire(now_ms);
        let denied = self.pending.take_if(|pending| pending.id == id).is_some();
        if denied {
            self.denied_until_ms = now_ms.saturating_add(DENIED_MS);
        }
        denied
    }

    /// The owner ends the access in force. False when there was none.
    pub fn end(&mut self, now_ms: u64) -> bool {
        self.expire(now_ms);
        let ended = self.grant.take().is_some();
        if ended {
            self.denied_until_ms = now_ms.saturating_add(DENIED_MS);
        }
        ended
    }

    /// Whether `token` still has access, and `right`, at `now_ms`: for an answer that
    /// took a while.
    pub fn holds_now(
        &mut self,
        token: &AssistToken,
        right: Option<AssistRight>,
        now_ms: u64,
    ) -> bool {
        self.expire(now_ms);
        self.enabled
            && self.grant.as_ref().is_some_and(|grant| {
                grant.asked.token.matches(token) && right.is_none_or(|r| grant.rights.has(r))
            })
    }

    pub fn snapshot(&mut self, now_ms: u64) -> AssistSnapshot {
        self.expire(now_ms);
        let left = |until: u64| until.saturating_sub(now_ms).div_ceil(1000);
        AssistSnapshot {
            connected: !self.connected.is_empty(),
            enabled: self.enabled,
            pending: self.pending.as_ref().map(|pending| AssistPending {
                id: pending.id.clone(),
                client: pending.asked.client.clone(),
                reason: pending.asked.reason.clone(),
                remaining_seconds: left(pending.until_ms),
            }),
            grant: self.grant.as_ref().map(|grant| AssistGrant {
                id: grant.id.clone(),
                rights: grant.rights,
                client: grant.asked.client.clone(),
                reason: grant.asked.reason.clone(),
                remaining_seconds: left(grant.until_ms),
            }),
            activity: self
                .activity
                .iter()
                .rev()
                .map(|noted| AssistActivity {
                    seconds_ago: now_ms.saturating_sub(noted.last_ms) / 1000,
                    call: noted.call,
                    ok: noted.ok,
                    times: noted.times,
                })
                .collect(),
        }
    }
}

fn off() -> McpIpcError {
    McpIpcError::new(
        McpErrorCode::Disabled,
        "The owner can turn on Allow requests in Settings, AI assistant.",
    )
}

/// An assistant's own words as the owner reads them: one line, no control or
/// direction-changing characters that could disguise the text, at most `max`.
pub fn shown(text: &str, max: usize) -> String {
    let mut line = String::new();
    for word in text.split_whitespace() {
        let word: String = word
            .chars()
            .filter(|c| {
                !c.is_control()
                    && !matches!(*c, '\u{00ad}' | '\u{061c}' | '\u{e0000}'..='\u{e007f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
            })
            .collect();
        if word.is_empty() {
            continue;
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(&word);
    }
    if line.chars().count() > max {
        line = line.chars().take(max.saturating_sub(1)).collect();
        line.push('…');
    }
    line
}

#[cfg(test)]
mod tests;
