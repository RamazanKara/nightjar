//! Startup UDP receive-buffer and OOM-score tuning on rooted LG webOS TVs.
//!
//! Unprivileged webOS apps lack `CAP_NET_ADMIN` for `SO_RCVBUFFORCE` and cannot write
//! `/proc/sys/net/core/rmem_max` or lower `/proc/self/oom_score_adj`. Stock webOS caps
//! `net.core.rmem_max` at 512 KiB, clamping Nightjar's ~5.5 MiB 4K120 video receive buffer, and
//! webOS releases where native apps do not inherit a negative `oom_score_adj` from `sam` can leave
//! long high-bitrate streams exposed to the kernel OOM killer.
//!
//! On startup, Nightjar reads both `/proc` values directly. If they already meet the targets
//! (`rmem_max >= 8 MiB` and `oom_score_adj <= -500`), it exits immediately with no Luna calls.
//! Otherwise, it checks `luna://org.webosbrew.hbchannel.service/getConfiguration` for
//! `"root": true` and, only on rooted TVs, applies the needed raise-only `rmem_max` and/or
//! lower-only `oom_score_adj` adjustment in a single `hbchannel.service/exec` call. Unrooted TVs
//! are untouched.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::{locale, logf};

const HBCHANNEL_CONFIG_URI: &str = "luna://org.webosbrew.hbchannel.service/getConfiguration";
const HBCHANNEL_EXEC_URI: &str = "luna://org.webosbrew.hbchannel.service/exec";
const RMEM_MAX_PATH: &str = "/proc/sys/net/core/rmem_max";
const SELF_OOM_SCORE_ADJ_PATH: &str = "/proc/self/oom_score_adj";

/// 8 MiB receive-buffer ceiling: covers `nightjar_core::video::recv_buffer_size` (~5.5 MiB at
/// 1392 B packets) up to ~559 Mbps without forcing sockets to allocate memory they do not ask for.
pub const RMEM_MAX_TARGET: u64 = 8 * 1024 * 1024;

/// Matches webOS's own media daemons (`umediaserver`, `videooutputd`, `audiooutputd`, `pulseaudio`)
/// while staying above `-1000` so a runaway memory leak can never hard-lock the TV. Applied
/// lower-only so TVs whose `sam` already grants `-1000` are never weakened.
pub const OOM_SCORE_ADJ_TARGET: i32 = -500;

/// Maximum time stream startup waits if the background startup tune is still finishing.
pub const STREAM_WAIT_CAP: Duration = Duration::from_millis(500);

static STARTED: AtomicBool = AtomicBool::new(false);
static GATE: OnceLock<TuneGate> = OnceLock::new();

struct TuneGate {
    pending: AtomicBool,
    lock: Mutex<bool>,
    done: Condvar,
}

impl TuneGate {
    fn new() -> Self {
        Self {
            pending: AtomicBool::new(false),
            lock: Mutex::new(false),
            done: Condvar::new(),
        }
    }

    fn begin(&self) {
        let mut guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        *guard = true;
        self.pending.store(true, Ordering::Release);
    }

    fn finish(&self) {
        let mut guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        *guard = false;
        self.pending.store(false, Ordering::Release);
        self.done.notify_all();
    }

    fn wait(&self, timeout: Duration) {
        if !self.pending.load(Ordering::Acquire) {
            return;
        }
        let deadline = Instant::now() + timeout;
        let mut guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        while *guard {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            if remaining.is_zero() {
                break;
            }
            let (next, res) = self
                .done
                .wait_timeout(guard, remaining)
                .unwrap_or_else(|p| p.into_inner());
            guard = next;
            if res.timed_out() {
                break;
            }
        }
    }
}

struct PendingGuard<'a>(&'a TuneGate);

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        self.0.finish();
    }
}

fn gate() -> &'static TuneGate {
    GATE.get_or_init(TuneGate::new)
}

/// Starts the one-shot startup tuning check on a background thread. Safe to call more than once.
pub fn start() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let g = gate();
    g.begin();
    let spawned = std::thread::Builder::new()
        .name("root-tune".into())
        .spawn(move || {
            let _finish = PendingGuard(g);
            run_once();
        });
    if spawned.is_err() {
        g.finish();
    }
}

/// Waits briefly for the startup tuning check if it is still running so the first stream's UDP
/// socket sees the raised `net.core.rmem_max`. Returns immediately once finished (or if [`start`]
/// was never called).
pub fn wait_if_pending(timeout: Duration) {
    if let Some(g) = GATE.get() {
        g.wait(timeout);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct TuneState {
    rmem_max: Option<u64>,
    oom_score_adj: Option<i32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct TunePlan {
    raise_rmem_max: bool,
    lower_oom_score_adj: Option<u32>,
}

impl TunePlan {
    fn from_state(state: TuneState, pid: u32) -> Self {
        let raise_rmem_max = state.rmem_max.is_some_and(|cur| cur < RMEM_MAX_TARGET);
        let lower_oom_score_adj = (pid > 0
            && state
                .oom_score_adj
                .is_some_and(|cur| cur > OOM_SCORE_ADJ_TARGET))
        .then_some(pid);
        Self {
            raise_rmem_max,
            lower_oom_score_adj,
        }
    }

    fn is_empty(&self) -> bool {
        !self.raise_rmem_max && self.lower_oom_score_adj.is_none()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TuneOutcome {
    AlreadySatisfied(TuneState),
    NotRooted,
    ExecFailed,
    Applied { before: TuneState, after: TuneState },
}

trait ProcFs {
    fn read_rmem_max(&self) -> Option<u64>;
    fn read_oom_score_adj(&self) -> Option<i32>;
    fn pid(&self) -> u32;
}

trait LunaBackend {
    fn ask_public(&self, uri: &str, request: &str) -> Option<Vec<u8>>;
}

struct WebosProcFs;

impl ProcFs for WebosProcFs {
    fn read_rmem_max(&self) -> Option<u64> {
        let raw = std::fs::read_to_string(RMEM_MAX_PATH).ok()?;
        parse_rmem_max(&raw)
    }

    fn read_oom_score_adj(&self) -> Option<i32> {
        let raw = std::fs::read_to_string(SELF_OOM_SCORE_ADJ_PATH).ok()?;
        parse_oom_score_adj(&raw)
    }

    fn pid(&self) -> u32 {
        std::process::id()
    }
}

struct WebosLuna;

impl LunaBackend for WebosLuna {
    fn ask_public(&self, uri: &str, request: &str) -> Option<Vec<u8>> {
        locale::ask_webos(uri, request)
    }
}

fn parse_rmem_max(raw: &str) -> Option<u64> {
    raw.trim().parse::<u64>().ok()
}

fn parse_oom_score_adj(raw: &str) -> Option<i32> {
    let val = raw.trim().parse::<i32>().ok()?;
    (-1000..=1000).contains(&val).then_some(val)
}

/// Parses `luna://org.webosbrew.hbchannel.service/getConfiguration`.
fn parse_hbchannel_root(answer: &[u8]) -> bool {
    let Ok(val) = serde_json::from_slice::<Value>(answer) else {
        return false;
    };
    val.get("returnValue").and_then(Value::as_bool) == Some(true)
        && val.get("root").and_then(Value::as_bool) == Some(true)
}

/// Parses `luna://org.webosbrew.hbchannel.service/exec`'s outer status.
fn parse_exec_ok(answer: &[u8]) -> bool {
    let Ok(val) = serde_json::from_slice::<Value>(answer) else {
        return false;
    };
    val.get("returnValue").and_then(Value::as_bool) == Some(true)
}

/// Builds the validated shell command for `hbchannel.service/exec`.
/// Only embeds compile-time constants and a positive decimal PID; re-checks raise-only /
/// lower-only guards right before writing to `/proc`.
fn build_exec_command(plan: &TunePlan) -> Option<String> {
    let mut parts = Vec::with_capacity(2);
    if plan.raise_rmem_max {
        parts.push(format!(
            "cur=$(cat {RMEM_MAX_PATH} 2>/dev/null); \
             case \"$cur\" in ''|*[!0-9]*) ;; *) \
             [ \"$cur\" -lt {RMEM_MAX_TARGET} ] && \
             printf '%s\\n' {RMEM_MAX_TARGET} > {RMEM_MAX_PATH} ;; esac"
        ));
    }
    if let Some(pid) = plan.lower_oom_score_adj.filter(|&p| p > 0) {
        parts.push(format!(
            "cur=$(cat /proc/{pid}/oom_score_adj 2>/dev/null); \
             case \"$cur\" in ''|-|*[!0-9-]*|?*-*) ;; *) \
             [ \"$cur\" -gt {OOM_SCORE_ADJ_TARGET} ] && \
             printf '%s\\n' {OOM_SCORE_ADJ_TARGET} > /proc/{pid}/oom_score_adj ;; esac"
        ));
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

fn build_exec_request(plan: &TunePlan) -> Option<String> {
    let command = build_exec_command(plan)?;
    serde_json::to_string(&json!({ "command": command })).ok()
}

fn read_state(procfs: &dyn ProcFs) -> TuneState {
    TuneState {
        rmem_max: procfs.read_rmem_max(),
        oom_score_adj: procfs.read_oom_score_adj(),
    }
}

fn run_with(procfs: &dyn ProcFs, luna: &dyn LunaBackend) -> TuneOutcome {
    let before = read_state(procfs);
    let plan = TunePlan::from_state(before, procfs.pid());
    if plan.is_empty() {
        return TuneOutcome::AlreadySatisfied(before);
    }

    let rooted = luna
        .ask_public(HBCHANNEL_CONFIG_URI, "{}")
        .is_some_and(|answer| parse_hbchannel_root(&answer));
    if !rooted {
        return TuneOutcome::NotRooted;
    }

    let Some(req) = build_exec_request(&plan) else {
        return TuneOutcome::AlreadySatisfied(before);
    };
    let ok = luna
        .ask_public(HBCHANNEL_EXEC_URI, &req)
        .is_some_and(|answer| parse_exec_ok(&answer));
    if !ok {
        return TuneOutcome::ExecFailed;
    }

    let after = read_state(procfs);
    TuneOutcome::Applied { before, after }
}

fn run_once() {
    match run_with(&WebosProcFs, &WebosLuna) {
        TuneOutcome::AlreadySatisfied(state) => {
            if let (Some(rmem), Some(oom)) = (state.rmem_max, state.oom_score_adj) {
                logf!("rooted tune: limits already met (rmem_max={rmem} B, oom_score_adj={oom})");
            }
        }
        TuneOutcome::NotRooted => {}
        TuneOutcome::ExecFailed => {
            logf!("rooted tune: Homebrew Channel exec did not succeed");
        }
        TuneOutcome::Applied { before, after } => {
            if let (Some(b), Some(a)) = (before.rmem_max, after.rmem_max)
                && b < RMEM_MAX_TARGET
            {
                if a > b {
                    logf!("rooted tune: raised net.core.rmem_max {b} -> {a} B");
                } else {
                    logf!("rooted tune: net.core.rmem_max stayed at {a} B");
                }
            }
            if let (Some(b), Some(a)) = (before.oom_score_adj, after.oom_score_adj)
                && b > OOM_SCORE_ADJ_TARGET
            {
                if a < b {
                    logf!("rooted tune: lowered oom_score_adj {b} -> {a}");
                } else {
                    logf!("rooted tune: oom_score_adj stayed at {a}");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::Arc;

    use super::*;

    struct MockProcFs {
        rmem_max: Cell<Option<u64>>,
        oom_score_adj: Cell<Option<i32>>,
        pid: u32,
    }

    impl ProcFs for MockProcFs {
        fn read_rmem_max(&self) -> Option<u64> {
            self.rmem_max.get()
        }

        fn read_oom_score_adj(&self) -> Option<i32> {
            self.oom_score_adj.get()
        }

        fn pid(&self) -> u32 {
            self.pid
        }
    }

    struct MockLuna {
        config_reply: Option<Vec<u8>>,
        exec_reply: Option<Vec<u8>>,
        calls: RefCell<Vec<(String, String)>>,
        on_exec: Option<Box<dyn Fn()>>,
    }

    impl MockLuna {
        fn new(config_reply: Option<&str>, exec_reply: Option<&str>) -> Self {
            Self {
                config_reply: config_reply.map(|s| s.as_bytes().to_vec()),
                exec_reply: exec_reply.map(|s| s.as_bytes().to_vec()),
                calls: RefCell::new(Vec::new()),
                on_exec: None,
            }
        }

        fn with_on_exec(mut self, f: impl Fn() + 'static) -> Self {
            self.on_exec = Some(Box::new(f));
            self
        }

        fn calls(&self) -> Vec<(String, String)> {
            self.calls.borrow().clone()
        }
    }

    impl LunaBackend for MockLuna {
        fn ask_public(&self, uri: &str, request: &str) -> Option<Vec<u8>> {
            self.calls
                .borrow_mut()
                .push((uri.to_owned(), request.to_owned()));
            if uri == HBCHANNEL_CONFIG_URI {
                return self.config_reply.clone();
            }
            if uri == HBCHANNEL_EXEC_URI {
                if let Some(cb) = &self.on_exec {
                    cb();
                }
                return self.exec_reply.clone();
            }
            None
        }
    }

    #[test]
    fn parses_proc_values_strictly() {
        assert_eq!(parse_rmem_max("524288\n"), Some(524_288));
        assert_eq!(parse_rmem_max("  8388608 \r\n"), Some(8_388_608));
        assert_eq!(parse_rmem_max(""), None);
        assert_eq!(parse_rmem_max("-1"), None);
        assert_eq!(parse_rmem_max("abc"), None);

        assert_eq!(parse_oom_score_adj("-1000\n"), Some(-1000));
        assert_eq!(parse_oom_score_adj("-500"), Some(-500));
        assert_eq!(parse_oom_score_adj("0\n"), Some(0));
        assert_eq!(parse_oom_score_adj("300"), Some(300));
        assert_eq!(parse_oom_score_adj("1000"), Some(1000));
        assert_eq!(parse_oom_score_adj("-1001"), None);
        assert_eq!(parse_oom_score_adj("1001"), None);
        assert_eq!(parse_oom_score_adj(""), None);
        assert_eq!(parse_oom_score_adj("nan"), None);
    }

    #[test]
    fn parses_hbchannel_responses() {
        assert!(parse_hbchannel_root(
            br#"{"returnValue":true,"root":true,"sshdEnabled":true}"#
        ));
        assert!(!parse_hbchannel_root(
            br#"{"returnValue":true,"root":false}"#
        ));
        assert!(!parse_hbchannel_root(
            br#"{"returnValue":false,"root":true}"#
        ));
        assert!(!parse_hbchannel_root(b"not json"));

        assert!(parse_exec_ok(
            br#"{"returnValue":true,"stdoutString":"","stderrString":""}"#
        ));
        assert!(!parse_exec_ok(br#"{"returnValue":false}"#));
        assert!(!parse_exec_ok(b""));
    }

    #[test]
    fn plan_respects_raise_only_and_lower_only_bounds() {
        // Already satisfied: LG C1 with boot hook + sam -1000 inheritance.
        let satisfied = TunePlan::from_state(
            TuneState {
                rmem_max: Some(RMEM_MAX_TARGET),
                oom_score_adj: Some(-1000),
            },
            1234,
        );
        assert!(satisfied.is_empty());

        // Higher rmem_max and exact -500 oom_score_adj are untouched.
        let higher = TunePlan::from_state(
            TuneState {
                rmem_max: Some(16 * 1024 * 1024),
                oom_score_adj: Some(OOM_SCORE_ADJ_TARGET),
            },
            1234,
        );
        assert!(higher.is_empty());

        // Only rmem_max low (stock webOS 6 LG C1 without boot hook).
        let rmem_only = TunePlan::from_state(
            TuneState {
                rmem_max: Some(524_288),
                oom_score_adj: Some(-1000),
            },
            1234,
        );
        assert!(rmem_only.raise_rmem_max);
        assert_eq!(rmem_only.lower_oom_score_adj, None);

        // Only oom_score_adj too high.
        let oom_only = TunePlan::from_state(
            TuneState {
                rmem_max: Some(RMEM_MAX_TARGET),
                oom_score_adj: Some(0),
            },
            4321,
        );
        assert!(!oom_only.raise_rmem_max);
        assert_eq!(oom_only.lower_oom_score_adj, Some(4321));

        // Unreadable procfs or invalid pid 0 skip cleanly.
        let unreadable = TunePlan::from_state(
            TuneState {
                rmem_max: None,
                oom_score_adj: Some(300),
            },
            0,
        );
        assert!(unreadable.is_empty());
    }

    #[test]
    fn builds_single_batched_exec_payload() {
        let plan = TunePlan {
            raise_rmem_max: true,
            lower_oom_score_adj: Some(19382),
        };
        let req = build_exec_request(&plan).expect("valid JSON request");
        let parsed: Value = serde_json::from_str(&req).expect("JSON object");
        let cmd = parsed["command"].as_str().expect("command string");
        assert!(cmd.contains("/proc/sys/net/core/rmem_max"));
        assert!(cmd.contains("8388608"));
        assert!(cmd.contains("/proc/19382/oom_score_adj"));
        assert!(cmd.contains("printf '%s\\n' -500 > /proc/19382/oom_score_adj"));
        assert!(cmd.contains("; "));
    }

    #[test]
    fn already_satisfied_makes_zero_luna_calls() {
        let procfs = MockProcFs {
            rmem_max: Cell::new(Some(RMEM_MAX_TARGET)),
            oom_score_adj: Cell::new(Some(-1000)),
            pid: 555,
        };
        let luna = MockLuna::new(
            Some(r#"{"returnValue":true,"root":true}"#),
            Some(r#"{"returnValue":true}"#),
        );
        assert_eq!(
            run_with(&procfs, &luna),
            TuneOutcome::AlreadySatisfied(TuneState {
                rmem_max: Some(RMEM_MAX_TARGET),
                oom_score_adj: Some(-1000),
            })
        );
        assert!(luna.calls().is_empty());
    }

    #[test]
    fn unrooted_tv_never_calls_exec() {
        let procfs = MockProcFs {
            rmem_max: Cell::new(Some(524_288)),
            oom_score_adj: Cell::new(Some(0)),
            pid: 555,
        };
        let luna = MockLuna::new(Some(r#"{"returnValue":true,"root":false}"#), None);
        assert_eq!(run_with(&procfs, &luna), TuneOutcome::NotRooted);
        let calls = luna.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, HBCHANNEL_CONFIG_URI);
    }

    #[test]
    fn missing_hbchannel_never_calls_exec() {
        let procfs = MockProcFs {
            rmem_max: Cell::new(Some(524_288)),
            oom_score_adj: Cell::new(Some(300)),
            pid: 555,
        };
        let luna = MockLuna::new(None, None);
        assert_eq!(run_with(&procfs, &luna), TuneOutcome::NotRooted);
        assert_eq!(luna.calls().len(), 1);
    }

    #[test]
    fn rooted_tv_applies_both_in_one_exec_and_verifies() {
        let rmem = Rc::new(Cell::new(Some(524_288u64)));
        let oom = Rc::new(Cell::new(Some(300i32)));

        struct SharedProcFs {
            rmem: Rc<Cell<Option<u64>>>,
            oom: Rc<Cell<Option<i32>>>,
            pid: u32,
        }
        impl ProcFs for SharedProcFs {
            fn read_rmem_max(&self) -> Option<u64> {
                self.rmem.get()
            }
            fn read_oom_score_adj(&self) -> Option<i32> {
                self.oom.get()
            }
            fn pid(&self) -> u32 {
                self.pid
            }
        }

        let procfs = SharedProcFs {
            rmem: rmem.clone(),
            oom: oom.clone(),
            pid: 4242,
        };
        let rmem_cb = rmem.clone();
        let oom_cb = oom.clone();
        let luna = MockLuna::new(
            Some(r#"{"returnValue":true,"root":true}"#),
            Some(r#"{"returnValue":true,"stdoutString":""}"#),
        )
        .with_on_exec(move || {
            rmem_cb.set(Some(RMEM_MAX_TARGET));
            oom_cb.set(Some(OOM_SCORE_ADJ_TARGET));
        });

        let outcome = run_with(&procfs, &luna);
        assert_eq!(
            outcome,
            TuneOutcome::Applied {
                before: TuneState {
                    rmem_max: Some(524_288),
                    oom_score_adj: Some(300),
                },
                after: TuneState {
                    rmem_max: Some(RMEM_MAX_TARGET),
                    oom_score_adj: Some(OOM_SCORE_ADJ_TARGET),
                },
            }
        );
        let calls = luna.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0, HBCHANNEL_CONFIG_URI);
        assert_eq!(calls[1].0, HBCHANNEL_EXEC_URI);
    }

    #[test]
    fn exec_failure_reports_cleanly() {
        let procfs = MockProcFs {
            rmem_max: Cell::new(Some(524_288)),
            oom_score_adj: Cell::new(Some(-1000)),
            pid: 100,
        };
        let luna = MockLuna::new(
            Some(r#"{"returnValue":true,"root":true}"#),
            Some(r#"{"returnValue":false,"errorText":"Denied"}"#),
        );
        assert_eq!(run_with(&procfs, &luna), TuneOutcome::ExecFailed);
        assert_eq!(luna.calls().len(), 2);
    }

    #[test]
    fn tune_gate_unblocks_waiter_when_finished() {
        let gate = Arc::new(TuneGate::new());
        // Not pending: returns immediately.
        gate.wait(Duration::from_secs(5));

        gate.begin();
        let bg = gate.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(15));
            bg.finish();
        });
        let started = Instant::now();
        gate.wait(Duration::from_secs(2));
        assert!(started.elapsed() < Duration::from_secs(1));
        t.join().unwrap();
    }
}
