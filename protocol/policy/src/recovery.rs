//! Automatic reconnecting: which failures may retry, and the retry budget.
//!
//! [`StreamRecoveryPolicy`] is Android's (`StreamRecoveryPolicy.java`). [`Backoff`] is the
//! desktop client's budget, which starts its window at the drop and resets on a stable
//! connection's length instead of its start time.

use serde_json::Value;

use crate::trace::{self, Args, Subject};

pub const MAX_ATTEMPTS: u32 = 5;
pub const WINDOW_MS: u64 = 60_000;
pub const STABLE_MS: u64 = 30_000;
/// The resume after the user's own trip: its own fixed delay, never counted as an attempt.
pub const TRIP_RESUME_DELAY_MS: u64 = 1_000;
/// The wait before each attempt. The first starts at once: a stream that dropped has already waited
/// for its connection to time out, and an attempt still waits for a route to the PC. The later
/// waits spare a PC that answers with another failure, and the last attempt starts no earlier
/// than 27 s after the drop, so a PC that needs half a minute is still found.
const DELAYS_MS: [u64; MAX_ATTEMPTS as usize] = [0, 2000, 4000, 8000, 13000];

/// How an automatic recovery that gives up ends, after why its last attempt failed.
pub const RECOVERY_STOPPED: &str =
    "Automatic reconnecting stopped. Your game was not quit; check the connection and try again.";
/// Why a recovery gave up when no attempt got as far as failing: the PC never answered within its minute.
pub const RECOVERY_UNREACHABLE: &str = "The PC could not be reached.";

/// A retry budget that survives replacing the stream activity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamRecoveryPolicy {
    attempts: u32,
    started_at_ms: u64,
}

impl StreamRecoveryPolicy {
    /// Restores saved state; an out-of-range attempt count is clamped.
    pub fn new(attempts: u32, started_at_ms: u64) -> Self {
        Self {
            attempts: attempts.min(MAX_ATTEMPTS),
            started_at_ms,
        }
    }

    /// The delay before the next attempt, or `None` when the budget is spent.
    pub fn next_delay(&mut self, now_ms: u64, connected_at_ms: Option<u64>) -> Option<u64> {
        self.reset_after_stable_connection(now_ms, connected_at_ms);
        if self.attempts == 0 {
            self.started_at_ms = now_ms;
        }
        if self.attempts >= MAX_ATTEMPTS || now_ms < self.started_at_ms {
            return None;
        }
        let delay = DELAYS_MS[self.attempts as usize];
        if now_ms - self.started_at_ms + delay >= WINDOW_MS {
            return None;
        }
        self.attempts += 1;
        Some(delay)
    }

    /// Whether [`StreamRecoveryPolicy::next_delay`] would allow an attempt now, spending none.
    pub fn allows_attempt(&self, now_ms: u64, connected_at_ms: Option<u64>) -> bool {
        let mut probe = *self;
        probe.next_delay(now_ms, connected_at_ms).is_some()
    }

    pub fn reset_after_stable_connection(&mut self, now_ms: u64, connected_at_ms: Option<u64>) {
        // Briefly starting a stream must not give a flapping connection an unlimited budget.
        if connected_at_ms.is_some_and(|at| now_ms.saturating_sub(at) >= STABLE_MS) {
            *self = Self::default();
        }
    }

    /// The budget left after the user's own trip away (Home, Files, a lock) that began at
    /// `left_at_ms`: the trip spends nothing. With no failure being recovered the budget is full;
    /// a window already running pauses for the time away instead of running on.
    pub fn after_user_trip(
        attempts: u32,
        started_at_ms: u64,
        left_at_ms: u64,
        now_ms: u64,
    ) -> Self {
        if attempts == 0 {
            return Self::default();
        }
        Self::new(
            attempts,
            started_at_ms.saturating_add(now_ms.saturating_sub(left_at_ms)),
        )
    }

    pub fn attempts(&self) -> u32 {
        self.attempts
    }

    pub fn started_at_ms(&self) -> u64 {
        self.started_at_ms
    }
}

/// How long the stream had been connected before a user trip, kept only if a recovery budget was
/// already running.
pub fn trip_connected_before(attempts: u32, connected_for_ms: u64) -> u64 {
    if attempts > 0 { connected_for_ms } else { 0 }
}

/// The cause a recovery that gives up names: the last failure's, else `unreachable`.
pub fn gave_up_cause<'a>(last_failure: Option<&'a str>, unreachable: &'a str) -> &'a str {
    last_failure
        .filter(|m| !m.is_empty())
        .unwrap_or(unreachable)
}

/// What an automatic recovery that gives up says: why its last attempt failed, then that it
/// stopped and the game was not quit.
pub fn gave_up_text(cause: &str, stopped: &str) -> String {
    if cause.is_empty() {
        stopped.to_owned()
    } else {
        format!("{cause}\n\n{stopped}")
    }
}

/// Combined give-up text for both Desktop and Android.
pub fn recovery_gave_up(last_failure: Option<&str>, unreachable: &str, stopped: &str) -> String {
    gave_up_text(gave_up_cause(last_failure, unreachable), stopped)
}

/// Where automatic bitrate starts after a reconnect: on an `automatic` reconnect of a stream whose
/// automatic bitrate owned the rate, the rate it had cut to; `None` after a bitrate the player set.
pub fn reconnect_bitrate_start(
    automatic: bool,
    automatic_owned: bool,
    manual: bool,
    kbps: u32,
) -> Option<u32> {
    (automatic && automatic_owned && !manual && kbps > 0).then_some(kbps)
}

/// Where automatic bitrate's first claim starts: the encoder's rate, or an earlier cut when lower.
pub fn automatic_bitrate_start(encoder_kbps: u32, resume_kbps: Option<u32>) -> u32 {
    resume_kbps
        .filter(|&kbps| kbps > 0 && kbps < encoder_kbps)
        .unwrap_or(encoder_kbps)
}

/// One new playback pipeline after a confirmed *local* video failure, within the normal
/// reconnect budget. The caller must positively identify a decoder or renderer failure:
/// Android and the core assign the same negative numbers to different failures.
/// Only display-following dimensions/rates are passed in. Zero leaves a fixed value alone.
/// Keep the aspect ratio and use even dimensions for ordinary 4:2:0 video.
pub fn video_retry(
    auto_reconnect: bool,
    tried: bool,
    solo_video: bool,
    pyrowave: bool,
    [width, height, fps]: [u32; 3],
) -> Option<[u32; 3]> {
    if !auto_reconnect || tried || !solo_video || pyrowave {
        return None;
    }
    let mut picture = [0, 0, if fps > 60 { 60 } else { 0 }];
    if width >= 64 && height >= 64 {
        let long = u64::from(width.max(height));
        let short = u64::from(width.min(height));
        let scale = (long * 720).max(short * 1280);
        if scale > 1280 * 720 {
            let shrink = |side: u32| ((u64::from(side) * 1280 * 720 / scale) as u32) & !1;
            let (w, h) = (shrink(width), shrink(height));
            if w.min(h) >= 64 {
                picture[0] = w;
                picture[1] = h;
            }
        }
    }
    Some(picture)
}

/// Whether video started: this connection showed a picture, or an earlier one of its automatic
/// reconnect chain did.
pub fn video_started(decoder_received_video: bool, chain_video_shown: bool) -> bool {
    decoder_received_video || chain_video_shown
}

/// Whether this stream start is a recovery attempt or a resume after a user trip.
pub fn is_recovery_attempt(attempts: u32, trip_resume: bool) -> bool {
    attempts > 0 || trip_resume
}

/// Whether this start only resumes an existing game (never launches a new one).
pub fn is_resume_only_stream(attempts: u32, trip_resume: bool, output_resume_only: bool) -> bool {
    is_recovery_attempt(attempts, trip_resume) || output_resume_only
}

/// Whether handing off starts the next screen in this stream's own task before finishing.
pub fn hand_off_in_place(task_root: bool, multi_window: bool, picture_in_picture: bool) -> bool {
    task_root && multi_window && !picture_in_picture
}

/// Whether a lost connection would reconnect automatically right now (spends nothing).
#[allow(clippy::too_many_arguments)]
pub fn can_auto_recover(
    auto_reconnect: bool,
    displayed_failure: bool,
    connected: bool,
    foreground: bool,
    video_started: bool,
    finishing_or_destroyed: bool,
    handoff_or_pending: bool,
    stream_role: bool,
    control_action: bool,
    has_resume_target: bool,
    policy: StreamRecoveryPolicy,
    now_ms: u64,
    connected_at_ms: Option<u64>,
) -> bool {
    auto_reconnect
        && !displayed_failure
        && connected
        && foreground
        && video_started
        && !finishing_or_destroyed
        && !handoff_or_pending
        && stream_role
        && !control_action
        && has_resume_target
        && policy.allows_attempt(now_ms, connected_at_ms)
}

/// Whether leaving the stream should keep a resume intent for when the user returns.
#[allow(clippy::too_many_arguments)]
pub fn can_remember_resume(
    already_remembered: bool,
    auto_reconnect: bool,
    connected: bool,
    displayed_failure: bool,
    finishing_or_destroyed: bool,
    cancelled_on_pause: bool,
    handoff_in_progress: bool,
    recovery_app_id: i32,
    stream_role: bool,
    control_action: bool,
) -> bool {
    !already_remembered
        && auto_reconnect
        && connected
        && !displayed_failure
        && !finishing_or_destroyed
        && !cancelled_on_pause
        && !handoff_in_progress
        && recovery_app_id != 0
        && stream_role
        && !control_action
}

/// The host restarts because Windows switched or ended its console session (`rlSessionSwitch`,
/// host reason 0x80030124): the stream reconnects once the new host answers, and may start its
/// game again ([`relaunches_after`]). Java's `CLIENT_ERROR_SESSION_SWITCH`; the codes before it
/// are taken, -110 by [`crate::connect_text::UNUSABLE_ANSWER`].
pub const SESSION_SWITCH: i32 = -111;

/// Native media timeouts, transport errors and a host restarting for a Windows session switch.
/// Graceful (0), protected content (-103), conversion (-104) and unrecognized host errors never
/// retry.
pub fn transient_termination(code: i32) -> bool {
    matches!(code, -102..=-100) || code == SESSION_SWITCH || transport_termination(code)
}

/// Whether the recovery after a stream that ended with `code` may start the stream's game again
/// instead of only resuming it: Windows ended the game with its session, not the player, so
/// starting it again in the new session carries on what they were doing.
pub fn relaunches_after(code: i32) -> bool {
    code == SESSION_SWITCH
}

/// Whether a stream that ended with `code` reconnects on its own: a [`transient_termination`]
/// of a connection whose video started (its first frame arrived). One that never had video
/// failed to start, most often at a firewall blocking the media ports: reconnecting would only
/// hide why behind up to [`MAX_ATTEMPTS`] attempts, a minute in all. Ported from Moonlight V+
/// PC (qiin2333/moonlight-qt 6792aeed, "avoid reconnect loop before first video").
pub fn recovers_termination(code: i32, video_started: bool) -> bool {
    video_started && transient_termination(code)
}

/// Only ambiguous transport failures can stand in for a lost host-exit packet. Media timeouts
/// and an early host exit keep their meaning. -1 is an ENet failure without an errno.
pub fn transport_termination(code: i32) -> bool {
    matches!(code, -1 | 32 | 54 | 57 | 60 | 64 | 100..=104 | 107 | 110..=113
        | 10050..=10054 | 10057 | 10060 | 10061 | 10064 | 10065)
        || (cfg!(target_vendor = "apple") && apple_network_error(code))
}

/// The address gone with its network, network down, unreachable or reset, connection aborted or
/// refused and host unreachable on Apple's systems. The same numbers name other errors on Linux and Android.
const fn apple_network_error(code: i32) -> bool {
    matches!(code, 49..=53 | 61 | 65)
}

/// The start stages whose transport failures Android retries during a recovery, by
/// `LiGetStageName` (Android's `StreamRecoveryPolicy.RETRYABLE_STAGES`, mirrored here for the
/// traces). The desktop's table is `RETRYABLE_START_STAGES` in its `stream/recovery.rs`, and
/// lists the same stages. Video and audio stages stay out: a decoder or audio device that fails
/// reports codes a transport failure uses too.
pub const RETRYABLE_STAGES: [&str; 5] = [
    "name resolution",
    "RTSP handshake",
    "control stream initialization",
    "control stream establishment",
    "input stream establishment",
];

/// Whether a failed start may retry while recovering a previously connected session. Host
/// rejection, pairing, permission and decoder errors need a user decision.
pub fn transient_startup(stage: Option<&str>, port_flags: i32, error: i32) -> bool {
    // NvConnection reports Java transport failures with both HTTP port flags and error 0; its
    // stage is the game's name then, not a native startup stage.
    if port_flags == 0x0001 | 0x0002 && error == 0 {
        return true;
    }
    let Some(stage) = stage else {
        return false;
    };
    // Native startup reports positive errno values; positive host status codes stay manual, so
    // only known transport errors pass. Only RTSP and control startup carry port flags.
    (error <= 0 || transient_termination(error))
        && (RETRYABLE_STAGES
            .iter()
            .any(|s| stage.eq_ignore_ascii_case(s))
            || (port_flags != 0 && !stage.to_lowercase().contains("video")))
}

/// The PC's words, with status 503, for a start refused because the stream before it has not
/// finished closing (`butterpollo_stream::launch::STILL_CLOSING`). They change on both sides together:
/// the host's reconnect tests compare them.
pub const HOST_STILL_CLOSING: &str =
    "The previous stream is still closing. Try again in a few seconds.";

/// Sunshine's words, with status 503, for a start while it already has as many streams as it allows:
/// one unless its owner raised "Channels" (0.20 to 0.23.1; later versions have no such limit). It
/// counts a dropped stream until it has heard nothing for its own ten seconds, so a recovery that
/// starts at once can come too early. Earlier versions refuse without words, which could be any 503.
pub const HOST_STREAM_LIMIT: &str = "The host's concurrent stream limit has been reached. Stop an existing stream or increase the 'Channels' value in the Sunshine Web UI.";

/// Why a PC refused a start that a recovery tries again, because the PC frees the stream by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenStreamRefusal {
    /// It has not finished closing the stream this start replaces.
    StillClosing,
    /// It allows no further stream, and most likely still counts the one that dropped.
    StreamLimit,
}

/// Reads a refused start as [`OpenStreamRefusal`]. The status alone does not say so (a PC without
/// an encoder, or one that is updating, answers 503 too), so its words are read as
/// `continue_here::resume_refusal` reads the others. A start the user made shows the refusal.
pub fn open_stream_refusal(code: i32, message: &str) -> Option<OpenStreamRefusal> {
    match (code, message.trim()) {
        (503, HOST_STILL_CLOSING) => Some(OpenStreamRefusal::StillClosing),
        (503, HOST_STREAM_LIMIT) => Some(OpenStreamRefusal::StreamLimit),
        _ => None,
    }
}

/// Whether a recovery tries again after this refusal ([`open_stream_refusal`]).
pub fn host_still_closing(code: i32, message: &str) -> bool {
    open_stream_refusal(code, message).is_some()
}

/// Between two route checks while the PC is not reachable (Android's `NetworkReturnRecovery`).
pub const ROUTE_RETRY_MS: u64 = 500;
/// One route check's connect timeout: below [`ROUTE_RETRY_MS`], so checks keep their pace.
pub const ROUTE_PROBE_TIMEOUT_MS: u64 = 400;

/// The connection's own timeout without a network drop tolerance (the engine's
/// `CONTROL_PEER_TIMEOUT`): a tolerance up to it changes nothing.
pub const PEER_TIMEOUT_MS: u32 = 10_000;

/// "Wait through network dropouts": the waits both clients offer, in seconds. 0 is Off: the
/// connection keeps its own timeout ([`PEER_TIMEOUT_MS`]), so any wait up to it changes nothing
/// and reads as Off. Android stores the seconds (`list_network_grace`), desktop the milliseconds
/// (`network_grace_ms`); neither default changes.
pub const NETWORK_GRACE_CHOICES_S: [u32; 5] = [0, 15, 20, 30, 60];

/// The choice, in seconds, that a stored wait in milliseconds reads as: Off up to the
/// connection's own timeout, else the nearest longer wait offered (a tie takes the longer one).
pub fn network_grace_choice_s(stored_ms: u32) -> u32 {
    if stored_ms <= PEER_TIMEOUT_MS {
        return 0;
    }
    NETWORK_GRACE_CHOICES_S
        .into_iter()
        .filter(|&s| s > 0)
        .min_by_key(|&s| {
            (u64::from(s) * 1000).abs_diff(u64::from(stored_ms)) * 2
                + u64::from(s * 1000 < stored_ms)
        })
        .unwrap_or(0)
}

/// A stored wait as the engine takes it: Off as stored (any wait up to the timeout is the same),
/// a longer one moved onto its choice.
pub fn network_grace_ms(stored_ms: u32) -> u32 {
    match network_grace_choice_s(stored_ms) {
        0 => stored_ms,
        seconds => seconds * 1000,
    }
}

/// A network is back after the stream's was lost. True: reconnect now, since the engine said
/// the connection cannot carry on over it (`cannot_continue`: the route toward the PC leaves
/// from another address and the stream did not roam there) and would only time out. Never when
/// it roamed or carries on (the same address back, or no route yet: its own timeout decides),
/// with automatic reconnection off, on a `metered` network without "Continue on mobile data"
/// (`mobile_allowed`), or with a network drop tolerance above [`PEER_TIMEOUT_MS`] (it holds
/// the connection, and decides).
pub fn reconnects_at_once(
    cannot_continue: bool,
    metered: bool,
    mobile_allowed: bool,
    auto_reconnect: bool,
    network_grace_ms: u32,
) -> bool {
    cannot_continue
        && (!metered || mobile_allowed)
        && auto_reconnect
        && network_grace_ms <= PEER_TIMEOUT_MS
}

/// The wait for a route to the PC before a recovery attempt. A Wi-Fi network is often back
/// before it has an address toward the PC (DHCP after the reconnect), so the attempt waits,
/// checking every [`ROUTE_RETRY_MS`], instead of failing at once and backing off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteWait {
    deadline_ms: u64,
    unreachable: u32,
}

impl RouteWait {
    /// `deadline_ms`: when the recovery gives up (its window ends).
    pub fn new(deadline_ms: u64) -> Self {
        Self {
            deadline_ms,
            unreachable: 0,
        }
    }

    /// After a route check at `now_ms`: `Some(0)` to start the attempt, `Some(delay)` before the
    /// next check, `None` when the window ended without a route (the recovery gives up, loudly).
    pub fn next(&mut self, now_ms: u64, reachable: bool) -> Option<u64> {
        if reachable {
            return Some(0);
        }
        self.unreachable += 1;
        if now_ms >= self.deadline_ms {
            return None;
        }
        Some(ROUTE_RETRY_MS.min(self.deadline_ms - now_ms))
    }

    /// Route checks that found the PC unreachable so far.
    pub fn unreachable_checks(&self) -> u32 {
        self.unreachable
    }
}

/// The desktop client's reconnect budget: the same delays within one minute of the first drop,
/// renewed only after a connection that lasted [`STABLE_MS`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Backoff {
    attempts: u32,
    started_at_ms: Option<u64>,
    /// The next attempt starts without its delay (a network came back); it still spends one.
    now: bool,
    /// Renewing the network budget does not give a flapping decoder another attempt.
    video: Option<VideoRecovery>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VideoRecovery {
    Simpler,
    Restored,
    Reported,
}

impl Backoff {
    /// Starts the window when the stream drops, before the first attempt.
    pub fn begin(&mut self, now_ms: u64) {
        self.started_at_ms.get_or_insert(now_ms);
    }

    pub fn reset_after(&mut self, connected_ms: u64) {
        if connected_ms >= STABLE_MS {
            *self = Self {
                video: self.video,
                ..Self::default()
            };
        }
    }

    pub fn video_tried(&self) -> bool {
        self.video.is_some()
    }

    pub fn note_video_retry(&mut self, restored: bool) {
        self.video = Some(if restored {
            VideoRecovery::Restored
        } else {
            VideoRecovery::Simpler
        });
    }

    /// Tell the player once, and only on a successful connection.
    pub fn take_video_restored(&mut self) -> Option<bool> {
        let change = self.video?;
        if change == VideoRecovery::Reported {
            return None;
        }
        self.video = Some(VideoRecovery::Reported);
        Some(change == VideoRecovery::Restored)
    }

    pub fn remaining(&self, now_ms: u64) -> u64 {
        self.started_at_ms.map_or(WINDOW_MS, |started| {
            WINDOW_MS.saturating_sub(now_ms.saturating_sub(started))
        })
    }

    pub fn next_delay(&mut self, now_ms: u64) -> Option<u64> {
        let delay = *DELAYS_MS.get(self.attempts as usize)?;
        let delay = if self.now { 0 } else { delay };
        self.started_at_ms.get_or_insert(now_ms);
        if delay >= self.remaining(now_ms) {
            return None;
        }
        self.now = false;
        self.attempts += 1;
        Some(delay)
    }

    /// Whether [`Backoff::next_delay`] at `now_ms` would allow an attempt, spending none.
    pub fn allows_attempt(&self, now_ms: u64) -> bool {
        DELAYS_MS.get(self.attempts as usize).is_some_and(|delay| {
            let delay = if self.now { 0 } else { *delay };
            delay < self.remaining(now_ms)
        })
    }

    /// The next attempt starts at once: the network came back without the stream roaming.
    pub fn retry_now(&mut self) {
        self.now = true;
    }

    pub fn attempts(&self) -> u32 {
        self.attempts
    }
}

fn classify(method: &str, args: &Value) -> Option<Result<Value, String>> {
    let result = match method {
        "transient_termination" => Args::new(args, 1)
            .and_then(|a| a.int(0))
            .map(|code| transient_termination(code).into()),
        "recovers_termination" => {
            Args::new(args, 2).and_then(|a| Ok(recovers_termination(a.int(0)?, a.flag(1)?).into()))
        }
        "transport_termination" => Args::new(args, 1)
            .and_then(|a| a.int(0))
            .map(|code| transport_termination(code).into()),
        "transient_startup" => Args::new(args, 3)
            .and_then(|a| Ok(transient_startup(a.text(0)?, a.int(1)?, a.int(2)?).into())),
        "host_still_closing" => Args::new(args, 2)
            .and_then(|a| Ok(host_still_closing(a.int(0)?, a.text(1)?.unwrap_or("")).into())),
        "after_user_trip" => Args::new(args, 4).and_then(|a| {
            let p =
                StreamRecoveryPolicy::after_user_trip(a.int(0)?, a.int(1)?, a.int(2)?, a.int(3)?);
            Ok(Value::Array(vec![
                p.attempts().into(),
                p.started_at_ms().into(),
            ]))
        }),
        _ => return None,
    };
    Some(result)
}

struct TracedPolicy(Option<StreamRecoveryPolicy>);

pub(crate) fn traced_policy(args: &Value) -> Result<Box<dyn Subject>, String> {
    let policy = match args {
        Value::Null => None,
        _ => {
            let a = Args::new(args, 2)?;
            Some(StreamRecoveryPolicy::new(a.int(0)?, a.int(1)?))
        }
    };
    Ok(Box::new(TracedPolicy(policy)))
}

impl Subject for TracedPolicy {
    fn call(&mut self, method: &str, args: &Value) -> Result<Value, String> {
        if let Some(result) = classify(method, args) {
            return result;
        }
        let policy = self.0.as_mut().ok_or("no instance (new is null)")?;
        match method {
            "next_delay" => {
                let a = Args::new(args, 2)?;
                let delay = policy.next_delay(a.int(0)?, a.optional_ms(1)?);
                Ok(trace::optional_ms(delay))
            }
            "reset_after_stable_connection" => {
                let a = Args::new(args, 2)?;
                policy.reset_after_stable_connection(a.int(0)?, a.optional_ms(1)?);
                Ok(Value::Null)
            }
            "allows_attempt" => {
                let a = Args::new(args, 2)?;
                Ok(policy.allows_attempt(a.int(0)?, a.optional_ms(1)?).into())
            }
            "attempts" => Args::new(args, 0).map(|_| policy.attempts().into()),
            "started_at" => Args::new(args, 0).map(|_| policy.started_at_ms().into()),
            _ => Err(format!("unknown method {method}")),
        }
    }
}

pub(crate) fn traced_backoff(args: &Value) -> Result<Box<dyn Subject>, String> {
    Args::new(args, 0)?;
    Ok(Box::new(Backoff::default()))
}

impl Subject for Backoff {
    fn call(&mut self, method: &str, args: &Value) -> Result<Value, String> {
        match method {
            "begin" => {
                self.begin(Args::new(args, 1)?.int(0)?);
                Ok(Value::Null)
            }
            "reset_after" => {
                self.reset_after(Args::new(args, 1)?.int(0)?);
                Ok(Value::Null)
            }
            "remaining" => Ok(self.remaining(Args::new(args, 1)?.int(0)?).into()),
            "next_delay" => {
                let delay = self.next_delay(Args::new(args, 1)?.int(0)?);
                Ok(trace::optional_ms(delay))
            }
            "attempts" => Args::new(args, 0).map(|_| self.attempts().into()),
            "allows_attempt" => {
                Args::new(args, 1).and_then(|a| Ok(self.allows_attempt(a.int(0)?).into()))
            }
            "retry_now" => {
                Args::new(args, 0)?;
                self.retry_now();
                Ok(Value::Null)
            }
            _ => Err(format!("unknown method {method}")),
        }
    }
}

/// Java's `NetworkReturnRecovery`: `new` is the deadline, or null for the static decision.
pub(crate) fn traced_route_wait(args: &Value) -> Result<Box<dyn Subject>, String> {
    let wait = match args {
        Value::Null => None,
        _ => Some(RouteWait::new(Args::new(args, 1)?.int(0)?)),
    };
    Ok(Box::new(TracedRouteWait(wait)))
}

struct TracedRouteWait(Option<RouteWait>);

impl Subject for TracedRouteWait {
    fn call(&mut self, method: &str, args: &Value) -> Result<Value, String> {
        if method == "reconnects_at_once" {
            let a = Args::new(args, 5)?;
            return Ok(reconnects_at_once(
                a.flag(0)?,
                a.flag(1)?,
                a.flag(2)?,
                a.flag(3)?,
                a.int(4)?,
            )
            .into());
        }
        let wait = self.0.as_mut().ok_or("no instance (new is null)")?;
        match method {
            "next" => {
                let a = Args::new(args, 2)?;
                Ok(trace::optional_ms(wait.next(a.int(0)?, a.flag(1)?)))
            }
            "unreachable_checks" => Args::new(args, 0).map(|_| wait.unreachable_checks().into()),
            _ => Err(format!("unknown method {method}")),
        }
    }
}

#[cfg(test)]
mod session_switch_tests {
    use super::*;

    #[test]
    fn a_session_switch_reconnects_and_may_start_the_game_again() {
        assert!(transient_termination(SESSION_SWITCH));
        assert!(recovers_termination(SESSION_SWITCH, true));
        assert!(
            !recovers_termination(SESSION_SWITCH, false),
            "no video: a failed start"
        );
        assert!(relaunches_after(SESSION_SWITCH));
        // Every other ending only resumes: a recovery never starts a game the player left.
        for code in [0, -1, -100, -101, -102, -103, -104, -108, 10054] {
            assert!(!relaunches_after(code), "{code}");
        }
        assert!(
            !transport_termination(SESSION_SWITCH),
            "the host said why: not a lost connection"
        );
    }
}

#[cfg(test)]
mod video_retry_tests {
    use super::*;

    #[test]
    fn only_a_first_local_failure_on_a_solo_video_stream_can_try_again() {
        for flags in 0u8..16 {
            assert_eq!(
                video_retry(
                    flags & 1 != 0,
                    flags & 2 != 0,
                    flags & 4 != 0,
                    flags & 8 != 0,
                    [0; 3]
                ),
                (flags == 5).then_some([0; 3])
            );
        }
    }

    #[test]
    fn only_display_following_values_step_down_and_the_picture_does_not_stretch() {
        let safer = |picture| video_retry(true, false, true, false, picture).unwrap();
        assert_eq!(safer([1920, 1080, 120]), [1280, 720, 60]);
        assert_eq!(safer([1600, 2560, 60]), [720, 1152, 0]);
        assert_eq!(safer([3440, 1440, 0]), [1280, 534, 0]);
        assert_eq!(safer([0, 0, 90]), [0, 0, 60]);
        assert_eq!(safer([1024, 576, 30]), [0; 3]);
        assert_eq!(safer([0, 0, 0]), [0; 3]);
        assert_eq!(safer([64, u32::MAX, 0]), [0; 3]);
    }
}

#[cfg(test)]
mod network_grace_tests {
    use super::*;

    #[test]
    fn every_stored_wait_reads_as_one_choice() {
        // Desktop's old list (0, 3, 5, 10, 15 s) and default (3 s): up to the timeout all are Off.
        for ms in [0, 3_000, 5_000, 10_000] {
            assert_eq!(network_grace_choice_s(ms), 0, "{ms}");
            assert_eq!(network_grace_ms(ms), ms, "{ms}: Off stays as stored");
        }
        assert_eq!(network_grace_choice_s(15_000), 15);
        // Android's list (Off, 20, 30, 60 s) keeps its values.
        for s in [20, 30, 60] {
            assert_eq!(network_grace_choice_s(s * 1000), s);
        }
        // A hand-edited value moves to the nearest; a tie takes the longer wait.
        assert_eq!(network_grace_choice_s(10_001), 15);
        assert_eq!(network_grace_choice_s(17_500), 20);
        assert_eq!(network_grace_choice_s(24_000), 20);
        assert_eq!(network_grace_choice_s(45_000), 60);
        assert_eq!(network_grace_choice_s(600_000), 60);
        assert_eq!(network_grace_ms(12_000), 15_000);
        // Every choice reads as itself.
        for s in NETWORK_GRACE_CHOICES_S {
            assert_eq!(network_grace_choice_s(s * 1000), s);
        }
    }

    #[test]
    fn apples_network_errors_are_transport_failures_only_there() {
        for code in [49, 50, 51, 52, 53, 61, 65] {
            assert!(apple_network_error(code), "{code}");
            assert_eq!(
                transport_termination(code),
                cfg!(target_vendor = "apple"),
                "{code}"
            );
        }
        assert!(!apple_network_error(0));
    }

    #[test]
    fn backoff_allows_attempt_respects_retry_now() {
        let mut backoff = Backoff::default();
        backoff.begin(0);
        assert_eq!(backoff.next_delay(0), Some(0));
        // 500 ms left in the 60 s window, below DELAYS_MS[1] (2000 ms).
        let near_end = WINDOW_MS - 500;
        assert!(!backoff.allows_attempt(near_end));
        backoff.retry_now();
        assert!(backoff.allows_attempt(near_end));
        assert!(!backoff.allows_attempt(WINDOW_MS));
        assert_eq!(backoff.next_delay(near_end), Some(0));
    }

    #[test]
    fn user_trip_spends_nothing_and_pauses_running_window() {
        let idle = StreamRecoveryPolicy::after_user_trip(0, 0, 5_000, 120_000);
        assert_eq!((idle.attempts(), idle.started_at_ms()), (0, 0));
        assert_eq!(trip_connected_before(0, 12_000), 0);

        let paused = StreamRecoveryPolicy::after_user_trip(2, 1_000, 10_000, 70_000);
        assert_eq!((paused.attempts(), paused.started_at_ms()), (2, 61_000));
        assert_eq!(trip_connected_before(2, 12_000), 12_000);
    }

    #[test]
    fn give_up_and_bitrate_helpers_match_both_clients() {
        assert_eq!(
            gave_up_cause(None, RECOVERY_UNREACHABLE),
            RECOVERY_UNREACHABLE
        );
        assert_eq!(
            gave_up_cause(Some(""), RECOVERY_UNREACHABLE),
            RECOVERY_UNREACHABLE
        );
        assert_eq!(
            gave_up_cause(Some("refused"), RECOVERY_UNREACHABLE),
            "refused"
        );
        assert_eq!(
            recovery_gave_up(None, RECOVERY_UNREACHABLE, RECOVERY_STOPPED),
            format!("{RECOVERY_UNREACHABLE}\n\n{RECOVERY_STOPPED}")
        );
        assert_eq!(gave_up_text("", RECOVERY_STOPPED), RECOVERY_STOPPED);
        assert_eq!(
            reconnect_bitrate_start(true, true, false, 12_000),
            Some(12_000)
        );
        assert_eq!(reconnect_bitrate_start(false, true, false, 12_000), None);
        assert_eq!(reconnect_bitrate_start(true, false, false, 12_000), None);
        assert_eq!(reconnect_bitrate_start(true, true, true, 12_000), None);
        assert_eq!(reconnect_bitrate_start(true, true, false, 0), None);
        assert_eq!(automatic_bitrate_start(30_000, Some(12_000)), 12_000);
        assert_eq!(automatic_bitrate_start(20_000, Some(30_000)), 20_000);
        assert_eq!(automatic_bitrate_start(30_000, None), 30_000);
        assert_eq!(automatic_bitrate_start(30_000, Some(0)), 30_000);
        assert!(hand_off_in_place(true, true, false));
        assert!(!hand_off_in_place(true, true, true));
        assert!(can_auto_recover(
            true,
            false,
            true,
            true,
            true,
            false,
            false,
            true,
            false,
            true,
            StreamRecoveryPolicy::default(),
            1_000,
            Some(0),
        ));
        assert!(!can_auto_recover(
            false,
            false,
            true,
            true,
            true,
            false,
            false,
            true,
            false,
            true,
            StreamRecoveryPolicy::default(),
            1_000,
            Some(0),
        ));
        assert!(can_remember_resume(
            false, true, true, false, false, false, false, 42, true, false
        ));
        assert!(!can_remember_resume(
            true, true, true, false, false, false, false, 42, true, false
        ));
    }
}

#[cfg(test)]
mod still_closing_tests {
    use super::*;

    /// A PC that frees the old stream `closes_at_ms` after the drop and lets a start wait 5 s for
    /// it, as the host does: when the resume got through, or when the recovery gave up.
    fn resume_against_a_closing_pc(closes_at_ms: u64) -> Result<u64, u64> {
        const HOST_WAIT_MS: u64 = 5_000;
        let mut backoff = Backoff::default();
        let mut now = 0;
        backoff.begin(now);
        while let Some(delay) = backoff.next_delay(now) {
            now += delay;
            if now + HOST_WAIT_MS >= closes_at_ms {
                return Ok(now.max(closes_at_ms));
            }
            now += HOST_WAIT_MS;
            assert!(host_still_closing(503, HOST_STILL_CLOSING));
        }
        Err(now)
    }

    #[test]
    fn a_recovery_outlasts_a_pc_that_is_still_closing_but_not_its_minute() {
        // Closed within the first attempt's wait at the PC, then only after several refusals.
        for closes_at_ms in [3_000, 9_000, 20_000, 40_000] {
            let resumed = resume_against_a_closing_pc(closes_at_ms).expect("the PC closed in time");
            assert!(resumed < WINDOW_MS, "{closes_at_ms}: {resumed}");
        }
        // One that never closes ends the recovery within the same minute as any other failure.
        let gave_up = resume_against_a_closing_pc(u64::MAX / 2).expect_err("it never closes");
        assert!(gave_up < WINDOW_MS, "{gave_up}");
    }
}

#[cfg(test)]
mod first_attempt_tests {
    use super::*;

    /// Drops at 0, and every attempt takes `attempt_ms` before the stream is gone again: when each
    /// attempt started, on both clients' budgets, which agree. Panics when it does not end.
    fn attempts_of_a_stream_that_keeps_failing(attempt_ms: u64) -> Vec<u64> {
        let (mut desktop, mut android) = (Backoff::default(), StreamRecoveryPolicy::default());
        let mut starts = Vec::new();
        let mut now = 0;
        desktop.begin(now);
        let mut connected_at = Some(now);
        loop {
            let delay = desktop.next_delay(now);
            // Android keeps its budget in the intent of the next stream screen.
            android = StreamRecoveryPolicy::new(android.attempts(), android.started_at_ms());
            assert_eq!(delay, android.next_delay(now, connected_at), "at {now}");
            let Some(delay) = delay else { return starts };
            now += delay;
            starts.push(now);
            assert!(starts.len() <= MAX_ATTEMPTS as usize, "{starts:?}");
            connected_at = Some(now);
            now += attempt_ms;
            desktop.reset_after(attempt_ms);
        }
    }

    #[test]
    fn a_stream_that_fails_right_after_each_reconnect_ends_instead_of_looping() {
        assert_eq!(
            attempts_of_a_stream_that_keeps_failing(0),
            [0, 2_000, 6_000, 14_000, 27_000]
        );
        // One second longer up each time, and up to just short of a stable connection.
        for attempt_ms in [1_000, 5_000, 15_000, STABLE_MS - 1] {
            let starts = attempts_of_a_stream_that_keeps_failing(attempt_ms);
            assert!(starts.iter().all(|&at| at < WINDOW_MS), "{starts:?}");
            // Only the first attempt follows a drop at once.
            for pair in starts.windows(2) {
                assert!(pair[1] - pair[0] >= attempt_ms + 2_000, "{starts:?}");
            }
        }
    }

    #[test]
    fn a_flapping_link_gets_one_attempt_at_once_for_each_stable_connection() {
        let mut backoff = Backoff::default();
        let mut now = 0;
        for _ in 0..10 {
            backoff.reset_after(STABLE_MS);
            backoff.begin(now);
            assert_eq!(backoff.next_delay(now), Some(0));
            assert_eq!(backoff.attempts(), 1);
            // Down again before it was stable: the budget goes on, with a wait.
            backoff.reset_after(STABLE_MS - 1);
            assert_eq!(backoff.next_delay(now + STABLE_MS - 1), Some(2_000));
            now += 2 * STABLE_MS;
        }
    }

    #[test]
    fn the_recovery_reaches_as_far_as_before_the_first_wait_went() {
        assert_eq!(
            DELAYS_MS.iter().sum::<u64>(),
            1000 + 2000 + 4000 + 8000 + 12000
        );
    }
}
