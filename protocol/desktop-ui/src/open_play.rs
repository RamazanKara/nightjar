//! Nightjar's automatic start on desktop and TV. The same guard, cancelable countdown,
//! wake, and checks for an occupied PC apply to both launchers.
use std::time::{Duration, Instant};

use crate::config::{OpenGame, OpenOnStart, Recent, Settings, Store};
use crate::console;
use crate::hosts_model::Reach;
use crate::strings::{tr, trf};
use crate::ui::{Launcher, WakeAvailability};
use nightjar_policy::http::native_api::session::{Owner, Session};
use nightjar_policy::open_play::{self as policy, Action, Entry, Facts, Game};

/// How long the PC gets to answer and its app list to load, outside a wake's own wait.
pub const START_LIMIT: Duration = Duration::from_secs(45);

/// How long a sign-in start waits for the network before it opens as usual.
pub const NETWORK_LIMIT: Duration = Duration::from_secs(60);

pub const NETWORK_SETTLE: Duration = Duration::from_millis(policy::NETWORK_SETTLE_MS);

/// The game an automatic start goes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub host: u64,
    pub pc: String,
    pub game: OpenGame,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// The PIN screen or a dialog from before comes first.
    Hold,
    Counting {
        until: Instant,
    },
    /// `shown`: the dialog with its Cancel stands in front, except during a wake, which has its own.
    Starting {
        wake_asked: bool,
        apps_asked: bool,
        since: Instant,
        shown: bool,
    },
    /// The launch was asked for: the stream comes, or a prompt or the PIN stands in front of it.
    Launched,
    /// `since`: when the stream came up, without a break since; None while it reconnects.
    Streaming {
        since: Option<Instant>,
    },
}

/// The app list as far as a start cares.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppsSeen {
    NotLoaded,
    Loading,
    Failed(String),
    Loaded(Option<i32>),
}

/// Whose game the PC is streaming, as far as a start cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionSeen {
    /// A read that says is still to come.
    Waiting,
    /// Nothing of another device's, or a PC without the native API, which cannot tell (a host refuses a
    /// start it may not make).
    Free,
    /// Another device is playing there: an automatic start never moves that.
    Elsewhere,
}

impl SessionSeen {
    /// `read_failed`: the latest read did not answer, so a free session from before is old news. The
    /// next poll reads again, within the start's limit.
    pub fn of(native_api: bool, session: Option<&Session>, read_failed: bool) -> Self {
        match session {
            _ if !native_api => Self::Free,
            // No `console::active`: the host does not name another device's app to this one.
            Some(s) if s.owner == Owner::OtherDevice && console::live(s) => Self::Elsewhere,
            _ if read_failed => Self::Waiting,
            Some(_) => Self::Free,
            None => Self::Waiting,
        }
    }
}

/// The PC's session reads so far, counted in the order they started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionReads {
    pub asked: u64,
    pub answered: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostSeen {
    pub reach: Reach,
    pub wake: WakeAvailability,
    pub paired: bool,
    pub apps: AppsSeen,
    pub session: SessionSeen,
    /// `None` on a PC without the native API, which has no session to read.
    pub reads: Option<SessionReads>,
}

/// The latest poll requested for the target PC and whether that very poll confirmed the pairing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Poll {
    pub seq: u64,
    pub paired: bool,
}

/// What the launcher shows now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    pub pin_screen: bool,
    pub no_dialog: bool,
    pub countdown: bool,
    pub message: bool,
    pub identity: bool,
    pub host: Option<HostSeen>,
    pub waking: bool,
    /// Only looked at before the countdown.
    pub network: bool,
    pub poll: Poll,
    /// A launch, connection, PIN or prompt is under way.
    pub busy: bool,
    pub streaming: bool,
    pub left_by_player: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Wait,
    /// The network is back: ask the PC now rather than at the next poll.
    Repoll,
    /// The countdown is over: ask who plays now, as another device may have started during it.
    ReadSession,
    /// Show the countdown with this many seconds left; 0 once it ran out and the start is under way.
    Count(u64),
    /// The countdown ran out: the guard is armed from here.
    Begin,
    Wake,
    LoadApps,
    Start(i32),
    /// Nothing failed, the start just must not happen: one line says why, and the guard is off.
    Stopped(String),
    /// The start failed; a message says why unless one is up already. The guard stays armed.
    Failed(Option<String>),
    /// It is over; `disarm` says it ended well or was the player's doing.
    Over {
        disarm: bool,
    },
}

/// One automatic start, one step per frame.
pub struct Run {
    pub target: Target,
    phase: Phase,
    /// Started by the system at sign-in, which may be ahead of the network and of the PC.
    pub at_sign_in: bool,
    /// Asked for by the player, through Siri or a shortcut: a failure says nothing about the game
    /// chosen for Nightjar's start, so the guard stays as it is.
    pub asked: bool,
    /// A shortcut must see the PC answer a new poll before waking it or starting anything.
    pub poll_before: Option<u64>,
    network_down_since: Option<Instant>,
    /// Deadline and last poll already requested when the network came back.
    settling: Option<(Instant, u64)>,
    /// The session reads asked by the end of the countdown: only a later one says who plays now.
    session_reads_before: u64,
}

impl Run {
    pub fn new(target: Target) -> Self {
        Self {
            target,
            phase: Phase::Hold,
            at_sign_in: false,
            asked: false,
            poll_before: None,
            network_down_since: None,
            settling: None,
            session_reads_before: 0,
        }
    }

    pub fn counting(&self) -> bool {
        matches!(self.phase, Phase::Counting { .. })
    }

    pub fn before_launch(&self) -> bool {
        matches!(
            self.phase,
            Phase::Hold | Phase::Counting { .. } | Phase::Starting { .. }
        )
    }

    /// Whether the guard is armed for this run: past the countdown.
    pub fn armed(&self) -> bool {
        !matches!(self.phase, Phase::Hold | Phase::Counting { .. })
    }

    /// What to say when this run's launch met another game, in the PC's report or in the host's
    /// answer: the player pressed nothing, so there is nothing to confirm. `None` for any other
    /// launch, which asks as usual.
    pub fn game_running(&self) -> Option<String> {
        matches!(self.phase, Phase::Launched).then(|| {
            trf(
                "A game is already running on {}, so Nightjar opened as usual.",
                &[&self.target.pc],
            )
        })
    }

    /// Before the countdown, while the network still counts.
    pub fn holding(&self) -> bool {
        self.phase == Phase::Hold
    }

    pub fn next(&mut self, seen: &Seen, now: Instant) -> Step {
        if self.asked
            && seen.pin_screen
            && matches!(self.phase, Phase::Counting { .. } | Phase::Starting { .. })
        {
            return Step::Over { disarm: false };
        }
        match self.phase {
            Phase::Hold => {
                // The player got there first, and nothing is armed yet.
                if seen.busy || seen.streaming {
                    return Step::Over { disarm: false };
                }
                if seen.pin_screen || !seen.no_dialog {
                    return Step::Wait;
                }
                if !seen.network {
                    let down_since = *self.network_down_since.get_or_insert(now);
                    if self.at_sign_in && now.saturating_duration_since(down_since) < NETWORK_LIMIT
                    {
                        return Step::Wait;
                    }
                    return Step::Stopped(
                        tr("No network, so Nightjar opened as usual.").to_owned(),
                    );
                }
                if self.network_down_since.take().is_some() {
                    self.settling = Some((now + NETWORK_SETTLE, seen.poll.seq));
                    return Step::Repoll;
                }
                if let Some((deadline, before)) = self.settling
                    && now < deadline
                    && !(seen.poll.seq > before && seen.poll.paired)
                {
                    return Step::Wait;
                }
                self.phase = Phase::Counting {
                    until: now + Duration::from_millis(policy::COUNTDOWN_MS),
                };
                Step::Count(policy::COUNTDOWN_MS.div_ceil(1000))
            }
            Phase::Counting { until } => {
                // Cancel, B, Back, Escape, or anything that took the dialog's place.
                if !seen.countdown {
                    return Step::Over { disarm: false };
                }
                if now >= until {
                    if self.asked {
                        self.poll_before = Some(seen.poll.seq);
                    }
                    self.session_reads_before = seen
                        .host
                        .as_ref()
                        .and_then(|h| h.reads)
                        .map_or(0, |r| r.asked);
                    self.phase = Phase::Starting {
                        wake_asked: false,
                        apps_asked: false,
                        since: now,
                        shown: true,
                    };
                    return Step::Begin;
                }
                Step::Count((until - now).as_millis().div_ceil(1000) as u64)
            }
            Phase::Starting { .. } => self.starting(seen, now),
            Phase::Launched => {
                if seen.streaming {
                    self.phase = Phase::Streaming { since: Some(now) };
                    Step::Wait
                } else if seen.message {
                    Step::Failed(None)
                } else if seen.busy || !seen.no_dialog {
                    Step::Wait
                } else {
                    // Closed without a stream or a word: the PIN or a prompt was cancelled.
                    Step::Over { disarm: true }
                }
            }
            Phase::Streaming { since } => {
                let lasted = since.map_or(0, |since| {
                    now.saturating_duration_since(since).as_millis() as u64
                });
                if seen.streaming {
                    // Only a stream that is up now can have lasted: the clock starts over after a reconnect.
                    if since.is_none() {
                        self.phase = Phase::Streaming { since: Some(now) };
                        Step::Wait
                    } else if lasted >= policy::SETTLED_MS {
                        Step::Over { disarm: true }
                    } else {
                        Step::Wait
                    }
                } else if seen.busy {
                    self.phase = Phase::Streaming { since: None };
                    Step::Wait
                } else {
                    Step::Over {
                        disarm: policy::stream_end_disarms(lasted, seen.left_by_player),
                    }
                }
            }
        }
    }

    fn starting(&mut self, seen: &Seen, now: Instant) -> Step {
        let Phase::Starting {
            wake_asked,
            apps_asked,
            since,
            shown,
        } = self.phase
        else {
            return Step::Wait;
        };
        let pc = self.target.pc.clone();
        // The player got there first: this run must not start a game on top of it.
        if seen.busy || seen.streaming {
            return Step::Over { disarm: true };
        }
        if seen.message {
            return Step::Failed(None);
        }
        let Some(host) = &seen.host else {
            return Step::Failed(Some(trf("{} is no longer saved.", &[&pc])));
        };
        if seen.waking {
            // The wake has its own limit and its own message.
            self.phase = Phase::Starting {
                wake_asked,
                apps_asked,
                since: now,
                shown,
            };
            return Step::Wait;
        }
        // Cancel, B, Back or Escape while the PC answers and its list loads.
        if shown && !seen.countdown {
            return Step::Over { disarm: true };
        }
        let late = now.saturating_duration_since(since) > START_LIMIT;
        let in_time = |step: Step| {
            if late {
                Step::Failed(Some(trf("{} did not answer in time.", &[&pc])))
            } else {
                step
            }
        };
        if !seen.identity {
            return in_time(Step::Wait);
        }
        if self.asked && !host.paired {
            return Step::Failed(Some(trf("{} is not paired.", &[&pc])));
        }
        match host.reach {
            Reach::Unknown => in_time(Step::Wait),
            Reach::Offline if wake_asked => {
                // The wait is over without the PC or a message: the player stopped it.
                Step::Over { disarm: true }
            }
            Reach::Offline if host.wake == WakeAvailability::Ready => {
                self.phase = Phase::Starting {
                    wake_asked: true,
                    apps_asked,
                    since: now,
                    shown: false,
                };
                Step::Wake
            }
            // Right after sign-in the PC may simply not have been reached yet.
            Reach::Offline if self.at_sign_in => in_time(Step::Wait),
            Reach::Offline if host.wake == WakeAvailability::Disabled => Step::Failed(Some(
                tr("Wake-on-LAN is turned off in Settings.").to_owned(),
            )),
            Reach::Offline => Step::Failed(Some(trf(
                "{} is offline and has no address to wake it at.",
                &[&pc],
            ))),
            Reach::Online if !host.paired => Step::Failed(Some(trf("{} is not paired.", &[&pc]))),
            // Before what the session says: the other device may have stopped during the countdown too.
            Reach::Online
                if host
                    .reads
                    .is_some_and(|r| r.answered <= self.session_reads_before) =>
            {
                let asked = host
                    .reads
                    .is_some_and(|r| r.asked > self.session_reads_before);
                in_time(if asked { Step::Wait } else { Step::ReadSession })
            }
            Reach::Online if host.session == SessionSeen::Elsewhere => Step::Stopped(trf(
                "A game on {} is playing on another device, so Nightjar opened as usual.",
                &[&pc],
            )),
            Reach::Online if !shown => {
                // Back from the wake: Cancel again for the rest of the way.
                self.phase = Phase::Starting {
                    wake_asked,
                    apps_asked,
                    since,
                    shown: true,
                };
                Step::Count(0)
            }
            Reach::Online if host.session == SessionSeen::Waiting => in_time(Step::Wait),
            Reach::Online => match &host.apps {
                AppsSeen::NotLoaded if !apps_asked => {
                    self.phase = Phase::Starting {
                        wake_asked,
                        apps_asked: true,
                        since,
                        shown,
                    };
                    Step::LoadApps
                }
                AppsSeen::NotLoaded => in_time(Step::Wait),
                AppsSeen::Loading => {
                    // A list that drops back to unloaded later is asked for again.
                    self.phase = Phase::Starting {
                        wake_asked,
                        apps_asked: false,
                        since,
                        shown,
                    };
                    in_time(Step::Wait)
                }
                AppsSeen::Failed(why) => {
                    Step::Failed(Some(trf("The app list could not be loaded. {}", &[why])))
                }
                AppsSeen::Loaded(None) => Step::Failed(Some(
                    tr("The PC’s app list has no entry for this game.").to_owned(),
                )),
                AppsSeen::Loaded(Some(app)) => {
                    self.phase = Phase::Launched;
                    Step::Start(*app)
                }
            },
        }
    }
}

/// What a start of Nightjar does: the run to make, and the one line to say when it skips one.
pub fn at_start(
    store: &Store,
    settings: &Settings,
    recents: &[Recent],
    launcher_start: bool,
    host_of: impl Fn(&str) -> Option<(u64, String)>,
) -> (Option<Run>, Option<(String, String)>) {
    let mut state = store.open_play();
    let target_of = |game: &OpenGame| {
        host_of(&game.host).map(|(host, pc)| Target {
            host,
            pc,
            game: game.clone(),
        })
    };
    let last = recents
        .first()
        .map(|r| OpenGame {
            host: r.host.clone(),
            install_id: r.install_id.clone(),
            app_id: r.app_id,
            title: r.title.clone(),
        })
        .as_ref()
        .and_then(target_of);
    let chosen = state.game.as_ref().and_then(target_of);
    let decision = policy::decide(Facts {
        entry: Entry {
            first_screen: true,
            launcher: launcher_start,
            restored: false,
            from_recents: false,
        },
        opens: settings.open_on_start.opens(),
        has_last: last.is_some(),
        has_chosen: chosen.is_some(),
        armed: state.armed,
    });
    if decision.disarm {
        state.armed = false;
        if let Err(e) = store.save_open_play(&state) {
            eprintln!("nightjar: saving the automatic start failed: {e}");
        }
    }
    let target = |game: Game| match game {
        Game::Last => last.clone(),
        Game::Chosen => chosen.clone(),
    };
    match decision.action {
        Action::Stay => (None, None),
        Action::Countdown(game) => (target(game).map(Run::new), None),
        Action::Skip(game) => {
            let title = target(game).map_or(String::new(), |t| t.game.title);
            (
                None,
                Some((
                    tr("Automatic start skipped").to_owned(),
                    trf(
                        "{} didn’t start last time, so Nightjar opened as usual.",
                        &[&title],
                    ),
                )),
            )
        }
    }
}

/// The game menu's choice, or taking it back: the setting follows it, so the choice does what it says.
pub fn choose(
    launcher: &mut Launcher,
    store: &Store,
    game: Option<OpenGame>,
) -> std::io::Result<()> {
    let mut state = store.open_play();
    state.game = game.clone();
    state.armed = false;
    if let Err(e) = store.save_open_play(&state) {
        launcher.message(tr("Could not save this choice"), e.to_string());
        return Ok(());
    }
    match &game {
        Some(game) => {
            launcher.settings.open_on_start = OpenOnStart::Chosen;
            launcher.toast(trf("{} opens when Nightjar starts", &[&game.title]));
        }
        None if launcher.settings.open_on_start == OpenOnStart::Chosen => {
            launcher.settings.open_on_start = OpenOnStart::Pcs
        }
        None => {}
    }
    launcher.open_game = game;
    store.save_settings(&launcher.settings)
}
