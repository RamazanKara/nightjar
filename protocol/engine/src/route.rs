//! Route reachability checks and retry waits before a recovery attempt.
//!
//! A Wi-Fi network often returns before it has an address toward the PC (DHCP after the
//! reconnect), so recovery waits for a route, checking every [`ROUTE_RETRY_MS`], instead of
//! failing at once and backing off.
//!
//! A link can also be up and pass nothing. An attempt started then fails after its connect timeout,
//! and between its last connection request and the end of the delay after it nobody notices that the
//! link is back. So a silent PC is waited for too, with checks that overlap: one starts every
//! [`ROUTE_RETRY_MS`] and each waits as long as an attempt's own connect ([`PATIENCE`]). Together
//! they reach the PC at least as soon as an attempt could.
//!
//! That needs a port that is known to answer: one that did on this network since the player started
//! the stream ([`stream_started`]). Without one, a check that times out says nothing, and the
//! attempt starts.

use std::cell::Cell;
use std::io::{self, ErrorKind};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use nightjar_policy::recovery::{ROUTE_PROBE_TIMEOUT_MS, ROUTE_RETRY_MS, RouteWait};
use rubylight_traverse::tunnel::{Protocol, local_end};

use crate::http::LONG_CONNECT_TIMEOUT;
use crate::session::local_address_toward;

/// What a route check says of a PC that answered before and is silent now. A fixed text, so that
/// it passes Android's callback unchanged and [`wait_for_route`] knows it again.
/// `NightjarJni.ROUTE_SILENT` repeats it, to name the PC instead of the network.
pub const SILENT: &str = "the PC does not answer";

/// How long a check of a port that is known to answer stays open: as long as the first request of
/// an attempt waits for its connection at most (Android's; desktop's gives up earlier). A slow link
/// answers within it as well.
const PATIENCE: Duration = LONG_CONNECT_TIMEOUT;

/// How long one check holds up its caller.
const CHECK: Duration = Duration::from_millis(ROUTE_PROBE_TIMEOUT_MS);

/// How often [`stream_started`] asks before it leaves the PC as one that never answered.
const START_CHECKS: u32 = 2;

/// Outcome of waiting for a route to the PC before a recovery attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteWaitOutcome {
    /// Start the attempt: the PC answered, or nothing says that waiting longer helps.
    Reachable,
    Exhausted,
    Cancelled,
}

/// A route check's immediate no-route error: no address toward the PC (yet). A check that
/// times out (a slow link, or a closed port, which Windows retries before it says so) or fails
/// otherwise is no reason to wait for a route: the attempt itself decides, loudly, unless the PC
/// is known to answer ([`SILENT`]).
pub fn route_missing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::NetworkUnreachable | ErrorKind::HostUnreachable | ErrorKind::AddrNotAvailable
    )
}

/// Whether the system could send to `address`, a PC's saved address. Sends nothing and looks nothing
/// up, so it is cheap on the UI thread: a name is checked against the default route.
pub fn has_route(address: &str) -> bool {
    use std::net::{Ipv4Addr, Ipv6Addr, UdpSocket};
    let bare = host_name(address);
    let to = if bare.contains('%') {
        // A link-local address with its network card, which may be gone. No name is looked up.
        // macOS answers for an unknown card too, only without its number.
        match (bare, 9).to_socket_addrs().map(|mut all| all.next()) {
            Ok(Some(to @ SocketAddr::V6(v6))) if v6.scope_id() != 0 => to,
            _ => return false,
        }
    } else {
        let ip = bare.parse::<IpAddr>();
        SocketAddr::new(ip.unwrap_or(Ipv4Addr::new(192, 0, 2, 1).into()), 9)
    };
    let local: IpAddr = if to.is_ipv4() {
        Ipv4Addr::UNSPECIFIED.into()
    } else {
        Ipv6Addr::UNSPECIFIED.into()
    };
    match UdpSocket::bind((local, 0)) {
        Ok(socket) => socket.connect(to).is_ok(),
        Err(e) => {
            // Says nothing about the network: the PC's own answer decides then.
            eprintln!("nightjar: checking for a network failed: {e}");
            true
        }
    }
}

/// Whether the system has a way to anywhere at all, through a router: by cable, Wi-Fi or mobile
/// data. The adapters of Docker, WSL or a VPN on their own are none. As cheap as [`has_route`].
pub fn on_a_network() -> bool {
    has_route("192.0.2.1") || has_route("2001:db8::1")
}

/// A port of a PC that answered a check, and the local address the check left from.
struct Answer {
    host: String,
    remote: SocketAddr,
    local: IpAddr,
}

/// The answers since each PC's stream was started by the player. Never stored: another
/// run of the app starts without any.
struct Answers(Vec<Answer>);

static ANSWERS: Mutex<Answers> = Mutex::new(Answers(Vec::new()));

fn lock(known: &Mutex<Answers>) -> MutexGuard<'_, Answers> {
    known.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Answers {
    fn knows(&self, host: &str, remote: SocketAddr, local: IpAddr) -> bool {
        self.0.iter().any(|answer| {
            answer.host == host && answer.remote == remote && same_network(answer.local, local)
        })
    }

    fn remember(&mut self, host: &str, remote: SocketAddr, local: IpAddr) {
        if !self.knows(host, remote, local) {
            self.0.push(Answer {
                host: host.to_owned(),
                remote,
                local,
            });
        }
    }

    fn of(&self, host: &str) -> Vec<(SocketAddr, IpAddr)> {
        let of_host = self.0.iter().filter(|answer| answer.host == host);
        of_host
            .map(|answer| (answer.remote, answer.local))
            .collect()
    }

    fn forget(&mut self, host: &str) {
        self.0.retain(|answer| answer.host != host);
    }
}

/// Whether two local addresses are on one network: the same address, or for IPv6, whose devices
/// change the second half of theirs, the same /64. Every network has the link-local one.
fn same_network(a: IpAddr, b: IpAddr) -> bool {
    match (a, b) {
        (IpAddr::V6(x), IpAddr::V6(y)) if !x.is_unicast_link_local() => {
            x.segments()[..4] == y.segments()[..4]
        }
        _ => a == b,
    }
}

/// What a route check asks of the OS (tests replace it).
trait Network: Send + Sync {
    fn resolve(&self, host: &str, port: u16) -> io::Result<Vec<SocketAddr>>;
    fn connect(&self, remote: SocketAddr, patience: Duration) -> io::Result<()>;
    /// The address a connection toward `remote` leaves from now.
    fn local(&self, remote: SocketAddr) -> Option<IpAddr>;
}

struct OsNetwork;

impl Network for OsNetwork {
    fn resolve(&self, host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
        (host, port).to_socket_addrs().map(Iterator::collect)
    }

    fn connect(&self, remote: SocketAddr, patience: Duration) -> io::Result<()> {
        TcpStream::connect_timeout(&local_end(remote, Protocol::Tcp), patience).map(drop)
    }

    fn local(&self, remote: SocketAddr) -> Option<IpAddr> {
        local_address_toward(remote).ok().map(|local| local.ip())
    }
}

/// `address` without the brackets of an IPv6 literal.
fn host_name(address: &str) -> &str {
    let trimmed = address.trim();
    trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed)
}

/// Whether a check's result came from the PC: a refusal is an answer too.
fn answered(result: &io::Result<()>) -> bool {
    match result {
        Ok(()) => true,
        Err(error) => matches!(
            error.kind(),
            ErrorKind::ConnectionRefused | ErrorKind::ConnectionReset
        ),
    }
}

struct Reply {
    round: u64,
    remote: SocketAddr,
    result: io::Result<()>,
}

/// The route checks of one wait before a recovery attempt. They belong together: the answer to an
/// earlier check ends a later one.
pub struct RouteChecks {
    host: String,
    port: u16,
    network: Arc<dyn Network>,
    known: &'static Mutex<Answers>,
    round: Cell<u64>,
    sender: Sender<Reply>,
    replies: Receiver<Reply>,
}

impl RouteChecks {
    pub fn new(address: &str, port: u16) -> Self {
        Self::with(host_name(address), port, Arc::new(OsNetwork), &ANSWERS)
    }

    fn with(
        host: &str,
        port: u16,
        network: Arc<dyn Network>,
        known: &'static Mutex<Answers>,
    ) -> Self {
        let (sender, replies) = channel();
        Self {
            host: host.to_owned(),
            port,
            network,
            known,
            round: Cell::new(0),
            sender,
            replies,
        }
    }

    /// Whether these are the checks of the PC at `address` and `port`.
    pub fn are_for(&self, address: &str, port: u16) -> bool {
        self.host == host_name(address) && self.port == port
    }

    /// Why an attempt should not start yet: there is no route toward the PC ([`route_missing`], or
    /// its name does not resolve), or it is known to answer here and is silent ([`SILENT`]).
    /// `None` to go on: it answered, refused included, or nothing says that waiting helps.
    pub fn problem(&self) -> Option<String> {
        let found = match self.network.resolve(&self.host, self.port) {
            Ok(found) => found,
            Err(error) => return Some(error.to_string()),
        };
        let mut remotes = self.known_here();
        if remotes.is_empty() {
            return self.check_unknown(&found);
        }
        for remote in found {
            if !remotes.contains(&remote) {
                remotes.push(remote);
            }
        }
        self.check_known(remotes)
    }

    /// The ports of the PC that answered on the network the device is on now.
    fn known_here(&self) -> Vec<SocketAddr> {
        let known = lock(self.known).of(&self.host);
        let here = known.into_iter().filter(|(remote, local)| {
            let now = self.network.local(*remote);
            now.is_some_and(|now| same_network(*local, now))
        });
        here.map(|(remote, _)| remote).collect()
    }

    /// One address after the other, and only a missing route is a reason to wait.
    fn check_unknown(&self, remotes: &[SocketAddr]) -> Option<String> {
        let mut missing = format!("{} did not resolve", self.host);
        for remote in remotes {
            let result = self.network.connect(*remote, CHECK);
            if answered(&result) {
                remember(&self.host, *remote, &*self.network, self.known);
            }
            match result {
                Err(error) if route_missing(&error) => missing = error.to_string(),
                _ => return None,
            }
        }
        Some(missing)
    }

    /// All at once, each in a thread of its own that outlasts this check.
    fn check_known(&self, remotes: Vec<SocketAddr>) -> Option<String> {
        let until = Instant::now() + CHECK;
        let round = self.round.get() + 1;
        self.round.set(round);
        let mut open = 0;
        for remote in remotes {
            let network = self.network.clone();
            let sender = self.sender.clone();
            let started = std::thread::Builder::new()
                .name("nightjar-route-check".into())
                .spawn(move || {
                    let result = network.connect(remote, PATIENCE);
                    // Nobody listens once the wait ended.
                    let _ = sender.send(Reply {
                        round,
                        remote,
                        result,
                    });
                });
            if started.is_err() {
                return None;
            }
            open += 1;
        }
        let mut missing = None;
        let mut silent = false;
        while open > 0 {
            let left = until.saturating_duration_since(Instant::now());
            let Ok(reply) = self.replies.recv_timeout(left) else {
                return Some(SILENT.to_owned());
            };
            if answered(&reply.result) {
                remember(&self.host, reply.remote, &*self.network, self.known);
                return None;
            }
            if reply.round != round {
                continue;
            }
            open -= 1;
            match reply.result {
                Err(error) if route_missing(&error) => missing = Some(error.to_string()),
                // Any other failure (Apple says "host is down") would be the attempt's as well.
                _ => silent = true,
            }
        }
        missing
            .filter(|_| !silent)
            .or_else(|| Some(SILENT.to_owned()))
    }
}

/// What a wait before an attempt is for, for the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitingFor {
    Pc,
    Network,
}

/// Which words a wait shows: they change from the PC to the network and not back, because the checks
/// of a PC that is off alternate between the two. Android's are in `GameRecovery`.
#[derive(Default)]
pub struct WaitWords(Cell<Option<WaitingFor>>);

impl WaitWords {
    /// After a check: what the screen should say from now on, if that changed.
    pub fn after(&self, problem: Option<&str>) -> Option<WaitingFor> {
        let now = match problem? {
            SILENT => WaitingFor::Pc,
            _ => WaitingFor::Network,
        };
        let shown = self.0.get();
        if shown == Some(now) || shown == Some(WaitingFor::Network) {
            return None;
        }
        self.0.set(Some(now));
        Some(now)
    }

    /// Whether the screen said that it waits.
    pub fn shown(&self) -> bool {
        self.0.get().is_some()
    }
}

/// One check outside a wait ([`RouteChecks::problem`]).
pub fn route_problem(address: &str, port: u16) -> Option<String> {
    RouteChecks::new(address, port).problem()
}

fn remember(host: &str, remote: SocketAddr, network: &dyn Network, known: &Mutex<Answers>) -> bool {
    let local = network.local(remote);
    if let Some(local) = local {
        lock(known).remember(host, remote, local);
    }
    local.is_some()
}

/// A stream toward the PC started: asks in the background whether the PC's HTTP port answers on
/// this network, which later checks need to know, or else its HTTPS port (0 if unknown), for a PC
/// that blocks HTTP. `by_player` is false for an automatic reconnect, which keeps what the stream
/// before it learned; the player's own start forgets it.
pub fn stream_started(address: &str, http_port: u16, https_port: u16, by_player: bool) {
    let host = host_name(address).to_owned();
    if by_player {
        lock(&ANSWERS).forget(&host);
    }
    // Without the thread the PC stays one that never answered: its attempts start at once.
    let _ = std::thread::Builder::new()
        .name("nightjar-route-learn".into())
        .spawn(move || {
            for check in 0..START_CHECKS {
                if check > 0 {
                    std::thread::sleep(Duration::from_millis(ROUTE_RETRY_MS));
                }
                if learn(&host, [http_port, https_port], &OsNetwork, &ANSWERS) {
                    return;
                }
            }
        });
}

/// Remembers every address of the PC that answers on the first of `ports` where one does. Whether
/// one did.
fn learn(host: &str, ports: [u16; 2], network: &dyn Network, known: &Mutex<Answers>) -> bool {
    ports.into_iter().filter(|port| *port != 0).any(|port| {
        let mut any = false;
        for remote in network.resolve(host, port).unwrap_or_default() {
            if answered(&network.connect(remote, PATIENCE)) {
                any |= remember(host, remote, network, known);
            }
        }
        any
    })
}

/// Waits until the PC is reachable, `deadline_ms` is reached, or `cancelled()` / `sleep_ms`
/// interrupts the wait. `probe` is [`RouteChecks::problem`].
pub fn wait_for_route(
    deadline_ms: u64,
    now_ms: &dyn Fn() -> u64,
    probe: &dyn Fn() -> Option<String>,
    cancelled: &dyn Fn() -> bool,
    sleep_ms: &dyn Fn(u64) -> bool,
    log_info: &dyn Fn(&str),
    log_warn: &dyn Fn(&str),
) -> RouteWaitOutcome {
    let started_ms = now_ms();
    let mut wait = RouteWait::new(deadline_ms);
    let mut told_no_route = false;
    let mut told_silent = false;
    while !cancelled() {
        let checked_at = now_ms();
        let unreachable = probe();
        let after_probe = now_ms();
        let silent = unreachable.as_deref() == Some(SILENT);
        match wait.next(after_probe, unreachable.is_none()) {
            Some(0) => {
                if wait.unreachable_checks() > 0 {
                    log_info(&format!(
                        "Recovery: the PC is reachable again after {} ms",
                        after_probe.saturating_sub(started_ms)
                    ));
                }
                return RouteWaitOutcome::Reachable;
            }
            None => {
                log_warn(&format!(
                    "Recovery: the PC stayed unreachable until the recovery window ended: {}",
                    unreachable.unwrap_or_default()
                ));
                return RouteWaitOutcome::Exhausted;
            }
            Some(next) => {
                if silent && !told_silent {
                    told_silent = true;
                    log_info(&format!(
                        "Recovery: the PC answered before on this network and does not now, \
                         checking every {ROUTE_RETRY_MS} ms"
                    ));
                } else if !silent && !told_no_route {
                    told_no_route = true;
                    log_info(&format!(
                        "Recovery: no route to the PC yet ({}), checking every {} ms",
                        unreachable.unwrap_or_default(),
                        ROUTE_RETRY_MS
                    ));
                }
                let delay = next.saturating_sub(after_probe.saturating_sub(checked_at));
                if !sleep_ms(delay) {
                    return RouteWaitOutcome::Cancelled;
                }
            }
        }
    }
    RouteWaitOutcome::Cancelled
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::net::{Ipv4Addr, TcpListener};

    /// A link-local address is not a name: whether there is a way there is up to its network card.
    #[test]
    fn a_link_local_address_has_no_route_without_its_network_card() {
        assert!(!has_route("fe80::7%no-such-card"));
        assert!(!has_route("[fe80::7%no-such-card]"));
    }

    #[test]
    fn only_an_immediate_no_route_error_waits_for_the_route() {
        for kind in [
            ErrorKind::NetworkUnreachable,
            ErrorKind::HostUnreachable,
            ErrorKind::AddrNotAvailable,
        ] {
            assert!(route_missing(&io::Error::from(kind)), "{kind:?}");
        }
        for kind in [
            ErrorKind::TimedOut,
            ErrorKind::ConnectionRefused,
            ErrorKind::ConnectionReset,
            ErrorKind::Other,
        ] {
            assert!(!route_missing(&io::Error::from(kind)), "{kind:?}");
        }
        #[cfg(windows)]
        let (unreachable, timed_out) = ([10051, 10065, 10049], 10060);
        #[cfg(not(windows))]
        let (unreachable, timed_out) = (
            [libc::ENETUNREACH, libc::EHOSTUNREACH, libc::EADDRNOTAVAIL],
            libc::ETIMEDOUT,
        );
        for code in unreachable {
            assert!(route_missing(&io::Error::from_raw_os_error(code)), "{code}");
        }
        assert!(!route_missing(&io::Error::from_raw_os_error(timed_out)));
    }

    #[test]
    fn route_problem_allows_listening_port_and_flags_bad_host() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert_eq!(route_problem("127.0.0.1", port), None);
        assert!(route_problem("invalid.invalid.", port).is_some());
        // Bracketed IPv6 literal must not fail DNS/parse due to brackets.
        if let Ok(v6) = std::net::TcpListener::bind("[::1]:0") {
            let v6_port = v6.local_addr().unwrap().port();
            assert_eq!(route_problem("[::1]", v6_port), None);
        }
    }

    #[test]
    fn wait_for_route_handles_reachable_exhausted_and_cancelled() {
        let now = Cell::new(100_u64);
        let probes = Cell::new(0_u32);
        let infos = RefCell::new(Vec::new());
        let warns = RefCell::new(Vec::new());
        let outcome = wait_for_route(
            2_000,
            &|| now.get(),
            &|| {
                let n = probes.get();
                probes.set(n + 1);
                if n < 2 {
                    Some("No route to host".into())
                } else {
                    None
                }
            },
            &|| false,
            &|ms| {
                now.set(now.get() + ms);
                true
            },
            &|msg| infos.borrow_mut().push(msg.to_owned()),
            &|msg| warns.borrow_mut().push(msg.to_owned()),
        );
        assert_eq!(outcome, RouteWaitOutcome::Reachable);
        assert_eq!(infos.borrow().len(), 2);
        assert!(warns.borrow().is_empty());

        now.set(1_000);
        let exhausted = wait_for_route(
            1_600,
            &|| now.get(),
            &|| Some("unreachable".into()),
            &|| false,
            &|ms| {
                now.set(now.get() + ms);
                true
            },
            &|_| {},
            &|_| {},
        );
        assert_eq!(exhausted, RouteWaitOutcome::Exhausted);

        let cancelled = wait_for_route(
            2_000,
            &|| 100,
            &|| Some("unreachable".into()),
            &|| false,
            &|_| false,
            &|_| {},
            &|_| {},
        );
        assert_eq!(cancelled, RouteWaitOutcome::Cancelled);
    }

    const HTTP: u16 = 47989;
    const HTTPS: u16 = 47984;
    const V4: &str = "192.0.2.7:47989";
    const V4_HTTPS: &str = "192.0.2.7:47984";
    const V6: &str = "[2001:db8:7::7]:47989";
    const HOME: &str = "192.0.2.20";

    #[derive(Clone, Copy)]
    enum How {
        Answers,
        Fails(ErrorKind),
        /// Answers once the test lets go of [`FakeNetwork::held`].
        AnswersLate,
    }
    use How::{Answers as Up, AnswersLate, Fails};

    const SILENCE: How = Fails(ErrorKind::TimedOut);

    /// How each address of the PC behaves, and the device's own address. Tests change both.
    struct FakeNetwork {
        now: Mutex<(Vec<(SocketAddr, How)>, IpAddr)>,
        held: Mutex<()>,
    }

    impl Network for FakeNetwork {
        fn resolve(&self, _: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
            let now = self.now.lock().unwrap();
            let remotes = now.0.iter().map(|(remote, _)| *remote);
            Ok(remotes.filter(|remote| remote.port() == port).collect())
        }

        fn connect(&self, remote: SocketAddr, _: Duration) -> io::Result<()> {
            let how = {
                let now = self.now.lock().unwrap();
                now.0
                    .iter()
                    .find(|(a, _)| *a == remote)
                    .map(|(_, how)| *how)
            };
            match how.unwrap_or(SILENCE) {
                Up => Ok(()),
                Fails(kind) => Err(kind.into()),
                AnswersLate => {
                    drop(self.held.lock());
                    Ok(())
                }
            }
        }

        fn local(&self, _: SocketAddr) -> Option<IpAddr> {
            Some(self.now.lock().unwrap().1)
        }
    }

    impl FakeNetwork {
        fn new(local: &str, remotes: &[(&str, How)]) -> Arc<Self> {
            let network = Arc::new(Self {
                now: Mutex::new((Vec::new(), local.parse().unwrap())),
                held: Mutex::new(()),
            });
            network.becomes(local, remotes);
            network
        }

        fn becomes(&self, local: &str, remotes: &[(&str, How)]) {
            let remotes = remotes
                .iter()
                .map(|(remote, how)| (remote.parse().unwrap(), *how));
            *self.now.lock().unwrap() = (remotes.collect(), local.parse().unwrap());
        }
    }

    /// The memory of one app run.
    fn nothing_known() -> &'static Mutex<Answers> {
        Box::leak(Box::new(Mutex::new(Answers(Vec::new()))))
    }

    fn checks(network: &Arc<FakeNetwork>, known: &'static Mutex<Answers>) -> RouteChecks {
        RouteChecks::with("pc.test", HTTP, network.clone(), known)
    }

    fn learns(network: &FakeNetwork, known: &Mutex<Answers>) -> bool {
        learn("pc.test", [HTTP, HTTPS], network, known)
    }

    #[test]
    fn a_pc_that_never_answered_is_not_waited_for() {
        let known = nothing_known();
        let network = FakeNetwork::new(HOME, &[(V4, SILENCE), (V4_HTTPS, SILENCE)]);
        assert!(!learns(&network, known));
        let checks = checks(&network, known);
        assert_eq!(checks.problem(), None);
        assert_eq!(checks.problem(), None);
    }

    #[test]
    fn a_pc_that_answered_before_and_is_silent_now_is_waited_for() {
        for answer in [Up, Fails(ErrorKind::ConnectionRefused)] {
            // Learned at the stream's start, or by the check of a reconnect.
            for at_start in [true, false] {
                let known = nothing_known();
                let network = FakeNetwork::new(HOME, &[(V4, answer)]);
                if at_start {
                    assert!(learns(&network, known));
                } else {
                    assert_eq!(checks(&network, known).problem(), None);
                }
                let checks = checks(&network, known);
                // Apple says "host is down" for a PC it lost, which has no kind of its own.
                for silence in [SILENCE, Fails(ErrorKind::Other)] {
                    network.becomes(HOME, &[(V4, silence)]);
                    assert_eq!(checks.problem().as_deref(), Some(SILENT));
                }
                network.becomes(HOME, &[(V4, answer)]);
                assert_eq!(checks.problem(), None);
            }
        }
    }

    #[test]
    fn a_pc_that_blocks_http_is_known_by_its_https_port() {
        let known = nothing_known();
        let network = FakeNetwork::new(HOME, &[(V4, SILENCE), (V4_HTTPS, Up)]);
        assert!(learns(&network, known));
        let checks = checks(&network, known);
        assert_eq!(checks.problem(), None);
        network.becomes(HOME, &[(V4, SILENCE), (V4_HTTPS, SILENCE)]);
        assert_eq!(checks.problem().as_deref(), Some(SILENT));
        network.becomes(HOME, &[(V4, SILENCE), (V4_HTTPS, Up)]);
        assert_eq!(checks.problem(), None);
        // Without the port, or when HTTP answers, HTTPS is left alone.
        assert!(!learn("pc.test", [HTTP, 0], &*network, nothing_known()));
        let known = nothing_known();
        network.becomes(HOME, &[(V4, Up), (V4_HTTPS, Up)]);
        assert!(learns(&network, known));
        assert_eq!(lock(known).of("pc.test").len(), 1);
    }

    #[test]
    fn another_network_or_pc_does_not_count_as_answered() {
        let known = nothing_known();
        let network = FakeNetwork::new(HOME, &[(V4, Up)]);
        assert!(learns(&network, known));
        let checks = checks(&network, known);
        network.becomes("198.51.100.4", &[(V4, SILENCE)]);
        assert_eq!(checks.problem(), None);
        // Back on the first one, where it had answered.
        network.becomes(HOME, &[(V4, SILENCE)]);
        assert_eq!(checks.problem().as_deref(), Some(SILENT));
        let other = RouteChecks::with("other.test", HTTP, network.clone(), known);
        assert_eq!(other.problem(), None);
    }

    #[test]
    fn an_answer_to_an_earlier_check_ends_a_later_one() {
        let known = nothing_known();
        let network = FakeNetwork::new(HOME, &[(V4, Up)]);
        assert!(learns(&network, known));
        let checks = checks(&network, known);
        let held = network.held.lock().unwrap();
        network.becomes(HOME, &[(V4, AnswersLate)]);
        assert_eq!(checks.problem().as_deref(), Some(SILENT));
        // Every check from here on stays silent: only the first one's answer can end the wait.
        network.becomes(HOME, &[(V4, SILENCE)]);
        assert_eq!(checks.problem().as_deref(), Some(SILENT));
        drop(held);
        let until = Instant::now() + Duration::from_secs(10);
        while checks.problem().is_some() {
            assert!(Instant::now() < until, "the late answer was lost");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn the_players_own_start_forgets_only_that_pc() {
        let known = nothing_known();
        let network = FakeNetwork::new(HOME, &[(V4, Up)]);
        let (remote, local) = (V4.parse().unwrap(), HOME.parse().unwrap());
        assert!(learns(&network, known));
        assert!(learns(&network, known));
        assert_eq!(lock(known).0.len(), 1);
        lock(known).remember("other.test", remote, local);
        lock(known).forget("pc.test");
        network.becomes(HOME, &[(V4, SILENCE)]);
        assert_eq!(checks(&network, known).problem(), None);
        assert!(lock(known).knows("other.test", remote, local));
    }

    #[test]
    fn a_started_stream_forgets_only_when_the_player_started_it() {
        // A name no lookup accepts: the check fails at once, and no other test shares its memory.
        let (host, remote, local) = ("pc\0test", V4.parse().unwrap(), HOME.parse().unwrap());
        lock(&ANSWERS).remember(host, remote, local);
        stream_started(host, HTTP, HTTPS, false);
        assert!(lock(&ANSWERS).knows(host, remote, local));
        stream_started(host, HTTP, HTTPS, true);
        assert!(!lock(&ANSWERS).knows(host, remote, local));
    }

    #[test]
    fn every_address_of_the_pc_is_asked_at_once() {
        // Its IPv6 address drops the port and never answered; IPv4 did.
        let known = nothing_known();
        let network = FakeNetwork::new(HOME, &[(V6, SILENCE), (V4, Up)]);
        assert!(learns(&network, known));
        let checks = checks(&network, known);
        assert_eq!(checks.problem(), None);
        network.becomes(HOME, &[(V6, SILENCE), (V4, SILENCE)]);
        assert_eq!(checks.problem().as_deref(), Some(SILENT));
        let no_route = Fails(ErrorKind::NetworkUnreachable);
        network.becomes(HOME, &[(V6, no_route), (V4, SILENCE)]);
        assert_eq!(checks.problem().as_deref(), Some(SILENT));
        network.becomes(HOME, &[(V6, no_route), (V4, no_route)]);
        let missing = checks.problem();
        assert!(missing.is_some() && missing.as_deref() != Some(SILENT));
        // It has another address now, which was never asked before.
        network.becomes(HOME, &[("192.0.2.8:47989", Up)]);
        assert_eq!(checks.problem(), None);
    }

    #[test]
    fn a_new_ipv6_address_on_the_same_network_is_the_same_network() {
        let same = |a: &str, b: &str| same_network(a.parse().unwrap(), b.parse().unwrap());
        assert!(same("2001:db8:1:2::a", "2001:db8:1:2:9::b"));
        assert!(!same("2001:db8:1:2::a", "2001:db8:1:3::a"));
        assert!(same("fe80::1", "fe80::1"));
        assert!(!same("fe80::1", "fe80::2"));
        assert!(same("192.0.2.20", "192.0.2.20"));
        assert!(!same("192.0.2.20", "192.0.2.21"));
        assert!(!same("192.0.2.20", "2001:db8::1"));
    }

    #[test]
    fn the_words_name_the_pc_until_a_route_is_missing() {
        let words = WaitWords::default();
        assert_eq!(words.after(None), None);
        assert!(!words.shown());
        assert_eq!(words.after(Some(SILENT)), Some(WaitingFor::Pc));
        assert_eq!(words.after(Some(SILENT)), None);
        let network = Some(WaitingFor::Network);
        assert_eq!(words.after(Some("No route to host")), network);
        assert_eq!(words.after(Some(SILENT)), None);
        assert_eq!(words.after(None), None);
        assert!(words.shown());
    }

    /// Runs a wait whose checks answer `probe(time)`, a silent one after its whole time.
    /// Returns the outcome, when it ended and what it logged.
    fn wait(
        deadline_ms: u64,
        probe: impl Fn(u64) -> Option<&'static str>,
        cancelled: impl Fn(u64) -> bool,
    ) -> (RouteWaitOutcome, u64, Vec<String>) {
        let now = Cell::new(0_u64);
        let lines = RefCell::new(Vec::new());
        let outcome = wait_for_route(
            deadline_ms,
            &|| now.get(),
            &|| {
                let problem = probe(now.get());
                if problem == Some(SILENT) {
                    now.set(now.get() + ROUTE_PROBE_TIMEOUT_MS);
                }
                problem.map(str::to_owned)
            },
            &|| cancelled(now.get()),
            &|ms| {
                now.set(now.get() + ms);
                true
            },
            &|line| lines.borrow_mut().push(line.to_owned()),
            &|line| lines.borrow_mut().push(line.to_owned()),
        );
        (outcome, now.get(), lines.into_inner())
    }

    #[test]
    fn an_attempt_starts_within_half_a_second_of_the_link_however_long_it_was_silent() {
        for back in (0..59_000).step_by(100) {
            let (outcome, ended, _) = wait(60_000, |t| (t < back).then_some(SILENT), |_| false);
            assert_eq!(outcome, RouteWaitOutcome::Reachable);
            assert!(
                (back..back + ROUTE_RETRY_MS).contains(&ended),
                "{back}: {ended}"
            );
        }
        let (_, _, lines) = wait(60_000, |t| (t < 2_300).then_some(SILENT), |_| false);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].contains("answered before"), "{lines:?}");
        assert!(lines[1].contains("reachable again"), "{lines:?}");
    }

    #[test]
    fn a_missing_route_after_silence_is_logged_and_waited_for_too() {
        let probe = |t: u64| match t {
            0..1_000 => Some(SILENT),
            1_000..20_000 => Some("No route to host"),
            _ => None,
        };
        let (outcome, ended, lines) = wait(60_000, probe, |_| false);
        assert_eq!((outcome, ended), (RouteWaitOutcome::Reachable, 20_000));
        assert_eq!(lines.len(), 3, "{lines:?}");
    }

    #[test]
    fn silence_ends_with_a_cancel_or_the_recovery_window() {
        let (outcome, ended, _) = wait(60_000, |_| Some(SILENT), |t| t >= 1_000);
        assert_eq!((outcome, ended), (RouteWaitOutcome::Cancelled, 1_000));
        let (outcome, ended, _) = wait(2_000, |_| Some(SILENT), |_| false);
        assert_eq!((outcome, ended), (RouteWaitOutcome::Exhausted, 2_300));
    }
}
