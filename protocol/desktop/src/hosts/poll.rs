//! Host worker events (`Event`), per-PC background worker lanes, mDNS discovery, STUN lookup and polling.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::Instant;

use nightjar_core::http::native_api::session::{ActionId, Session};
use nightjar_core::http::{App, InfoPath, PcPower, ServerInfo, StreamMove};

use super::{
    ANOTHER_PC_ANSWERS, Art, Hosts, Lane, MDNS_SERVICE, NativeRead, PcJob, PcPowerStep,
    PollFailure, RECHECK_WINDOW, Reach, SleepStep, UpdateStep, client_for, poll_error,
};
use crate::config::HostRecord;

pub enum Event {
    Info {
        id: u64,
        seq: u64,
        address: String,
        /// How the answer was reached: what its pairing status is worth.
        path: InfoPath,
        result: Result<Box<ServerInfo>, String>,
    },
    Discovered {
        name: String,
        addresses: Vec<IpAddr>,
        port: u16,
    },
    /// Whether the PC `unique_id` has Foundation Sunshine's bandwidth test; None when the
    /// question did not get through.
    FoundationProbe {
        id: u64,
        unique_id: String,
        found: Option<bool>,
    },
    /// The PC's `/internet-play/v1` reply as it came, read on its network.
    InternetPlay {
        id: u64,
        unique_id: String,
        result: Result<String, String>,
    },
    /// This device's WAN address from STUN, the remote address of a PC found on the LAN.
    Remote {
        id: u64,
        result: std::io::Result<Option<Ipv4Addr>>,
    },
    Paired {
        id: u64,
        request: u64,
        result: Result<String, String>,
    },
    /// An invite opened: the PC reached and paired over the internet, or why not. `id` is the
    /// PC in the list once the answer was taken in.
    Invited {
        result: Result<Box<nightjar_core::invite::Redeemed>, String>,
        id: Option<u64>,
    },
    Apps {
        id: u64,
        result: Result<Vec<App>, String>,
    },
    Art {
        id: u64,
        app: i32,
        version: String,
        image: Option<egui::ColorImage>,
        ambient: Option<egui::ColorImage>,
        /// Worker-computed `HERO_SIZE` thumbnail & blurred hero wash so the UI thread never clones
        /// or blurs the cover on registration.
        prepared: Option<crate::ambient::PreparedCover>,
        /// The pixels per point `image` was made smaller for, None when it is at its own size.
        sized: Option<f32>,
    },
    /// A cover that was given up for room has no file to come back from, and its PC is away: it
    /// is asked for again when the PC is back.
    ArtAway {
        id: u64,
        app: i32,
        version: String,
    },
    /// A cover's download failed other than with "not found": a title for now, and asked for
    /// again after [`ART_RETRY_INTERVAL`].
    ArtFailed {
        id: u64,
        app: i32,
        version: String,
    },
    /// A cover that was made smaller, loaded again for a screen that shows more of it.
    ArtSharper {
        id: u64,
        app: i32,
        version: String,
        image: egui::ColorImage,
        sized: Option<f32>,
    },
    /// Wide hero key art fetched from SteamGridDB cache or the host's hero asset endpoint.
    HeroArt {
        id: u64,
        app: i32,
        version: String,
        image: Option<egui::ColorImage>,
    },
    /// Wide hero key art was not on disk while the PC was away; clear loading without a retry penalty.
    HeroArtAway {
        id: u64,
        app: i32,
        version: String,
    },
    /// Hero key art fetch failed with a transient error; retried after [`ART_RETRY_INTERVAL`].
    HeroArtFailed {
        id: u64,
        app: i32,
        version: String,
    },
    Native {
        id: u64,
        epoch: u64,
        seq: u64,
        result: Result<Box<NativeRead>, String>,
    },
    /// Who plays the running game, read for selecting `app`; None when the PC did not say in time.
    SelectRead {
        id: u64,
        app: i32,
        resume: bool,
        /// The user pressed Stream here too on "did not move".
        too: bool,
        read: Option<StreamMove>,
    },
    StreamMoved {
        id: u64,
        app: i32,
        /// The device the stream moved to; None when it did not, or the PC could not say.
        device: Option<String>,
    },
    MoveWatched {
        /// The prompt that asked: see [`crate::move_watch`].
        token: u64,
        id: u64,
        app: i32,
        read: Result<StreamMove, String>,
    },
    ContinueHere {
        id: u64,
        app: i32,
        result: Result<(), String>,
    },
    Session {
        id: u64,
        action: ActionId,
        result: Result<Box<Session>, String>,
    },
    Quit {
        id: u64,
        result: Result<(), String>,
    },
    Wake {
        id: u64,
        run: u64,
        result: Result<(), String>,
    },
    WakeProgress {
        id: u64,
        run: u64,
        status: String,
    },
    WakeRelayDone {
        id: u64,
        run: u64,
        name: String,
        outcome: super::wake_relay::Outcome,
        relays: Vec<String>,
    },
    /// A Sleep PC step: the offer to confirm, or (`confirmed`) the answer to the request. `ask`
    /// is the number the UI gave the request, so an answer to an earlier ask is told apart.
    Sleep {
        id: u64,
        ask: u64,
        /// The PC's name when it was asked, for the message about the answer.
        name: String,
        confirmed: bool,
        result: Result<SleepStep, String>,
    },
    /// A Restart PC or Shut down PC step, as [`Event::Sleep`].
    PcPower {
        id: u64,
        ask: u64,
        name: String,
        action: PcPower,
        confirmed: bool,
        result: Result<PcPowerStep, String>,
    },
    /// The PC answered an approval or a denial of a device waiting to pair.
    PairingAnswer {
        id: u64,
        request: String,
        name: String,
        denied: bool,
        result: Result<(), String>,
    },
    /// The PC's host update: `Started` once the PC took the request, then `Back` once it
    /// answers with the new version, or why either failed.
    HostUpdate {
        id: u64,
        name: String,
        result: Result<UpdateStep, String>,
    },
    /// The PC answered (or not) to being asked to drop this device. The pin is gone either way.
    Unpaired {
        id: u64,
        result: Result<(), String>,
    },
    Action {
        id: u64,
        result: Result<(), String>,
    },
    /// A game's artwork and facts record, looked up or read from disk ([`crate::game_info`]).
    GameInfo(Box<nightjar_policy::game_info::cache::Record>),
    /// Host Hub Sync pass completed (`hub/snapshot`, outbox replay, and ETag covers).
    HubSync {
        id: u64,
        epoch: u64,
        seq: u64,
        engine: Box<nightjar_policy::hub_sync::SyncEngine>,
        cover_etags: std::collections::BTreeMap<u32, String>,
        updated_covers: Vec<u32>,
    },
}

/// The mDNS browse currently running, for the unicast probe below: each
/// `start_discovery` supersedes the last probe.
#[cfg(not(target_os = "ios"))]
static MDNS_PROBE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Whether the current browse found anything: while true the unicast probe
/// stays silent, so a normal network sees no extra traffic at all.
#[cfg(not(target_os = "ios"))]
static MDNS_FOUND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// How long the browse may stay empty before the unicast probe runs.
#[cfg(not(target_os = "ios"))]
const MDNS_SETTLE: std::time::Duration = std::time::Duration::from_secs(3);

#[cfg(target_os = "ios")]
static IOS_BONJOUR_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(target_os = "ios")]
static IOS_BONJOUR_ACTIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

impl Hosts {
    pub(super) fn spawn(&self, name: &str, work: impl FnOnce() -> Option<Event> + Send + 'static) {
        // The demo library never reaches for a network, even by accident.
        if cfg!(feature = "demo-library") {
            return;
        }
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        if let Err(e) = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                if let Some(event) = work() {
                    let _ = sender.send(event);
                    waker();
                }
            })
        {
            eprintln!("nightjar: cannot start {name} worker: {e}");
        }
    }

    /// Runs `work` on PC `id`'s worker for `lane`, started on its first request: the lane's
    /// requests wait for each other rather than each starting a thread. False when no worker
    /// could take it.
    pub(super) fn run_on(
        &mut self,
        id: u64,
        lane: Lane,
        work: impl FnOnce() -> Option<Event> + Send + 'static,
    ) -> bool {
        // The demo library never reaches for a network, even by accident.
        if cfg!(feature = "demo-library") {
            return true;
        }
        let mut job: PcJob = Box::new(work);
        if let Some(worker) = self.pc_workers.get(&(id, lane)) {
            match worker.send(job) {
                Ok(()) => return true,
                // Its thread ended (a request panicked): a new one takes the job.
                Err(std::sync::mpsc::SendError(back)) => job = back,
            }
        }
        let (jobs, queue) = channel::<PcJob>();
        let (sender, waker) = (self.sender.clone(), self.waker.clone());
        let name = match lane {
            Lane::Asked => "pc-worker",
            Lane::Background => "pc-poller",
        };
        let started = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                for job in queue {
                    if let Some(event) = job() {
                        if sender.send(event).is_err() {
                            return;
                        }
                        waker();
                    }
                }
            });
        let accepted = started.is_ok() && jobs.send(job).is_ok();
        if accepted {
            self.pc_workers.insert((id, lane), jobs);
        }
        accepted
    }

    /// Ends PC `id`'s workers, once the requests they hold are done.
    pub(super) fn drop_workers(&mut self, id: u64) {
        self.pc_workers.retain(|(pc, _), _| *pc != id);
    }

    /// Starts looking for PCs on the network again, when it could not start (a network not up yet,
    /// or its port held). True when it runs now.
    pub fn search_again(&mut self) -> bool {
        #[cfg(target_os = "ios")]
        {
            if !self.discovering {
                self._mdns = self.start_discovery();
                self.discovering =
                    IOS_BONJOUR_ACTIVE.load(std::sync::atomic::Ordering::Acquire);
            }
            return self.discovering;
        }
        #[cfg(not(target_os = "ios"))]
        {
            if self._mdns.is_none() {
                self._mdns = self.start_discovery();
                self.discovering = self._mdns.is_some();
            }
            self.discovering
        }
    }

    pub(super) fn start_discovery(&self) -> Option<mdns_sd::ServiceDaemon> {
        #[cfg(target_os = "ios")]
        {
            let _ = MDNS_SERVICE;
            if !crate::ios_bridge::start_bonjour_browser() {
                return None;
            }
            let generation =
                IOS_BONJOUR_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            IOS_BONJOUR_ACTIVE.store(true, std::sync::atomic::Ordering::Release);
            let sender = self.sender.clone();
            let waker = self.waker.clone();
            let started = std::thread::Builder::new()
                .name("ios-bonjour".into())
                .spawn(move || {
                    while IOS_BONJOUR_GEN.load(std::sync::atomic::Ordering::Acquire) == generation {
                        let hosts = crate::ios_bridge::poll_bonjour_hosts();
                        for (name, addresses, port) in hosts {
                            if sender
                                .send(Event::Discovered {
                                    name,
                                    addresses,
                                    port,
                                })
                                .is_err()
                            {
                                if IOS_BONJOUR_GEN.load(std::sync::atomic::Ordering::Acquire)
                                    == generation
                                {
                                    IOS_BONJOUR_ACTIVE
                                        .store(false, std::sync::atomic::Ordering::Release);
                                    crate::ios_bridge::stop_bonjour_browser();
                                }
                                return;
                            }
                            waker();
                        }
                        std::thread::sleep(std::time::Duration::from_millis(250));
                    }
                });
            if started.is_err() {
                IOS_BONJOUR_ACTIVE.store(false, std::sync::atomic::Ordering::Release);
                crate::ios_bridge::stop_bonjour_browser();
            }
            None
        }
        #[cfg(not(target_os = "ios"))]
        {
            let daemon = mdns_sd::ServiceDaemon::new().ok()?;
            let receiver = daemon.browse(MDNS_SERVICE).ok()?;
            let sender = self.sender.clone();
            let waker = self.waker.clone();
            let generation =
                MDNS_PROBE_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            MDNS_FOUND.store(false, std::sync::atomic::Ordering::Release);
            let browse_sender = sender.clone();
            let browse_waker = waker.clone();
            std::thread::Builder::new()
                .name("mdns".into())
                .spawn(move || {
                    while let Ok(event) = receiver.recv() {
                        if let mdns_sd::ServiceEvent::ServiceResolved(service) = event {
                            MDNS_FOUND.store(true, std::sync::atomic::Ordering::Release);
                            let mut addresses: Vec<IpAddr> = service
                                .addresses
                                .iter()
                                .map(|a| a.to_ip_addr())
                                .filter(|a| !a.is_loopback())
                                .collect();
                            // IPv4 first: link-local IPv6 needs a scope the HTTP client may lack.
                            addresses.sort_by_key(|a| !a.is_ipv4());
                            let name = service
                                .fullname
                                .split("._nvstream")
                                .next()
                                .unwrap_or_default()
                                .to_owned();
                            if browse_sender
                                .send(Event::Discovered {
                                    name,
                                    addresses,
                                    port: service.port,
                                })
                                .is_err()
                            {
                                break;
                            }
                            browse_waker();
                        }
                    }
                })
                .ok()?;
            // Multicast-blocked networks lose new hosts silently: when this
            // browse found nothing in its settle window, sweep our own IPv4
            // subnets once, unicast, for a serverinfo answer (bounded in
            // `subnet_probe_addresses`: /24 or smaller, first success per
            // subnet, batches of 32). Nothing is probed while mDNS works.
            if let Some(identity) = self.identity.clone() {
                let _ = std::thread::Builder::new()
                    .name("mdns-probe".into())
                    .spawn(move || {
                        std::thread::sleep(MDNS_SETTLE);
                        let stale = || {
                            MDNS_PROBE_GEN.load(std::sync::atomic::Ordering::Acquire)
                                != generation
                                || MDNS_FOUND.load(std::sync::atomic::Ordering::Acquire)
                        };
                        if stale() {
                            return;
                        }
                        for (local, prefix) in probe_subnets() {
                            if stale() {
                                return;
                            }
                            let candidates =
                                nightjar_core::hosts::poll::subnet_probe_addresses(local, prefix);
                            'batches: for batch in candidates.chunks(32) {
                                if stale() {
                                    return;
                                }
                                let found = probe_batch(&identity, batch);
                                if let Some((ip, name)) = found {
                                    MDNS_FOUND.store(true, std::sync::atomic::Ordering::Release);
                                    if sender
                                        .send(Event::Discovered {
                                            name,
                                            addresses: vec![IpAddr::V4(ip)],
                                            port: 47989,
                                        })
                                        .is_err()
                                    {
                                        return;
                                    }
                                    waker();
                                    break 'batches;
                                }
                            }
                        }
                    });
            }
            Some(daemon)
        }
    }

    /// Asks STUN for this device's WAN address, which reaches a PC on its LAN from outside it
    /// once the router forwards the PC's ports (`LiFindExternalAddressIP4`, as Moonlight V+ PC
    /// does for a PC found by mDNS or added by a private IPv4 address).
    pub(super) fn find_remote_address(&self, id: u64) {
        // Legacy STUN for a LAN PC's remote address only while Play over the internet is on:
        // with it off, no public-network contact at all (the PC may then simply have no
        // remote address; LAN and manual addresses are unaffected).
        if !self.stun || !nightjar_core::internet::enabled() {
            return;
        }
        self.spawn("stun", move || {
            let result = nightjar_core::stun::find_external_ipv4(
                nightjar_core::stun::MOONLIGHT_STUN_SERVER,
                nightjar_core::stun::MOONLIGHT_STUN_PORT,
                nightjar_core::stun::STUN_TIMEOUT,
            );
            Some(Event::Remote { id, result })
        });
    }

    /// Checks every host that is due. While the window is away (`shown` false) only the PC being
    /// woken (`waking`) and those in their recheck window are: a wake waits for its PC's answer,
    /// and a quit or a stream's end for the PC's new state. The others wait for the window.
    pub fn poll(&mut self, shown: bool, waking: Option<u64>) {
        #[cfg(target_os = "ios")]
        {
            self.discovering = IOS_BONJOUR_ACTIVE.load(std::sync::atomic::Ordering::Acquire);
        }
        for id in self.due(Instant::now(), shown, waking) {
            self.start_poll(id, Lane::Background);
        }
    }

    /// The hosts [`Self::poll`] asks at `now`.
    pub(super) fn due(&self, now: Instant, shown: bool, waking: Option<u64>) -> Vec<u64> {
        self.list
            .iter()
            .filter(|h| {
                shown || Some(h.id) == waking || h.recheck_until.is_some_and(|until| now < until)
            })
            .filter(|h| !h.polling && h.background_poll.is_none())
            .filter(|h| {
                h.last_poll
                    .is_none_or(|t| now.saturating_duration_since(t) >= h.poll_interval(now))
            })
            .map(|h| h.id)
            .collect()
    }

    /// A quit, a closed game or a stream has ended: ask the PC what runs now, and keep asking
    /// every second for a while, since the PC changes its state after it has answered. Reads the
    /// native session and library too, because Home shows the running game from those.
    pub fn refresh_after_exit(&mut self, id: u64) {
        let Some(host) = self.get_mut(id) else { return };
        host.recheck_until = Some(Instant::now() + RECHECK_WINDOW);
        self.poll_one(id);
        self.refresh_native(id, true);
    }

    /// [`Self::poll_one`] for a check the user asked for, which the card shows as Checking….
    pub fn check_now(&mut self, id: u64) {
        self.poll_one(id);
        if let Some(host) = self.get_mut(id) {
            host.checking = host.polling;
        }
    }

    /// Asks the PC now, beside a background poll still out rather than behind it. While another
    /// asked poll is out, this one starts once that answers: they never queue up, and only the
    /// answer to the newest ends the PC's Checking….
    pub fn poll_one(&mut self, id: u64) {
        if self.identity.is_none() {
            return;
        }
        let Some(host) = self.get_mut(id) else {
            return;
        };
        if host.asked_poll.is_some() {
            host.polling = true;
            host.last_poll = Some(Instant::now());
            host.poll_seq += 1;
            host.asked_again = true;
            return;
        }
        self.start_poll(id, Lane::Asked);
    }

    /// Poll `seq` of PC `id` answered, and its lane is free again. True when a poll was asked for
    /// meanwhile and starts now.
    pub(super) fn poll_landed(&mut self, id: u64, seq: u64) -> bool {
        let Some(host) = self.get_mut(id) else {
            return false;
        };
        if host.background_poll == Some(seq) {
            host.background_poll = None;
        }
        if host.asked_poll != Some(seq) {
            return false;
        }
        host.asked_poll = None;
        std::mem::take(&mut host.asked_again)
    }

    pub(super) fn start_poll(&mut self, id: u64, lane: Lane) {
        let Some(identity) = self.identity.clone() else {
            return;
        };
        let Some(host) = self.get_mut(id) else {
            return;
        };
        host.polling = true;
        host.last_poll = Some(Instant::now());
        host.poll_seq += 1;
        let seq = host.poll_seq;
        match lane {
            Lane::Asked => host.asked_poll = Some(seq),
            Lane::Background => host.background_poll = Some(seq),
        }
        let record = host.record.clone();
        let likely_online = host.reach == Reach::Online;
        let away = host.reach == Reach::Offline;
        let poll = move || {
            let internet_enabled = internet_enabled_for(&record);
            let mut failure = PollFailure::default();
            let mut tried = Vec::new();
            for address in poll_addresses_for(&record, internet_enabled) {
                let result = client_for(&identity, &record, &address).and_then(|c| {
                    c.server_info_checked(likely_online)
                        .map_err(|e| poll_error(&e))
                });
                match result {
                    Ok((info, path)) => {
                        return Some(Event::Info {
                            id,
                            seq,
                            address,
                            path,
                            result: Ok(Box::new(info)),
                        });
                    }
                    Err(e) => {
                        tried.push(address);
                        failure.failed(e);
                    }
                }
            }
            // Every direct path failed: a punched one, where the PC gave this device its key, once
            // the PC reads as away (`punches_now`), or while its stored address is a tunnel or a
            // tunnel is already active/punching (for example right after redeeming a punched invite).
            let punch = punches_now(away, || {
                should_punch_for_tunnel(&record.address, || {
                    nightjar_core::internet::active(&record.unique_id)
                })
            });
            if internet_enabled
                && record.pinned_address.is_none()
                && punch
                && let Some(reply) = internet_reply(&record)
            {
                let asked = |address: String| tried.contains(&address);
                let tried = nightjar_core::internet::Tried {
                    lan: asked(record.address.clone()),
                    ipv6: reply.ipv6.iter().any(|ip| asked(ip.to_string())),
                    mapped: reply.external_ipv4.is_some_and(|ip| asked(ip.to_string())),
                };
                let punched = nightjar_core::internet::punch(&record.unique_id, &reply, tried)
                    .and_then(|at| {
                        let address = at.ip().to_string();
                        client_for(&identity, &record, &address)
                            .and_then(|c| c.server_info_checked(true).map_err(|e| poll_error(&e)))
                            .map(|info| (address, info))
                            .map_err(|e| {
                                failure.another_pc |= e == ANOTHER_PC_ANSWERS;
                                nightjar_core::internet::unreachable(&reply, tried, Some(e))
                            })
                    });
                match punched {
                    Ok((address, (info, path))) => {
                        return Some(Event::Info {
                            id,
                            seq,
                            address,
                            path,
                            result: Ok(Box::new(info)),
                        });
                    }
                    Err(words) => failure.failed(words),
                }
            }
            Some(Event::Info {
                id,
                seq,
                address: record.address.clone(),
                path: InfoPath::Plain,
                result: Err(failure.reason()),
            })
        };
        let accepted = self.run_on(id, lane, poll);
        if !accepted {
            // No worker could take it (no thread to be had): the lane is free for the next poll, or
            // the PC would read Checking… and take none until Nightjar is started again.
            if let Some(host) = self.get_mut(id) {
                match lane {
                    Lane::Asked => host.asked_poll = None,
                    Lane::Background => host.background_poll = None,
                }
                host.polling = false;
                host.checking = false;
            }
        }
    }

    /// A new renderer (Linux's switch to the GPU renderer): the covers and ambients went with the
    /// old one and load again from the art cache as they are asked for ([`Self::request_art`]).
    pub fn renderer_changed(&mut self) {
        for host in &mut self.list {
            Arc::make_mut(&mut host.art).retain(|_, art| !matches!(art, Art::Ready(_)));
            Arc::make_mut(&mut host.hero_art).retain(|_, art| !matches!(art, Art::Ready(_)));
            Arc::make_mut(&mut host.ambient).clear();
            Arc::make_mut(&mut host.art_sized).clear();
        }
        self.art_used.clear();
    }

    #[cfg(test)]
    pub(crate) fn insert_test_cover(&mut self, app: i32, ctx: &egui::Context) {
        let id = self.list[0].id;
        Arc::make_mut(&mut self.list[0].art_versions).insert(app, "v1".into());
        self.sender
            .send(Event::Art {
                id,
                app,
                version: "v1".into(),
                image: Some(egui::ColorImage::filled(
                    [30, 40],
                    egui::Color32::from_rgb(20, 200, 20),
                )),
                ambient: Some(egui::ColorImage::filled(
                    [16, 16],
                    egui::Color32::from_rgb(10, 40, 20),
                )),
                prepared: None,
                sized: Some(1.0),
            })
            .expect("art channel");
        self.drain(ctx);
    }

    #[cfg(test)]
    pub(crate) fn has_cover_version(&self, app: i32) -> bool {
        self.list[0].art_versions.contains_key(&app)
    }
}

/// Whether a poll whose direct paths failed tries the punched path now.
pub(super) fn punches_now(away: bool, tunnel_up: impl FnOnce() -> bool) -> bool {
    if away {
        nightjar_policy::hosts::punches_now(false, true, false)
    } else {
        nightjar_policy::hosts::punches_now(false, false, tunnel_up())
    }
}

/// Whether the host's active address or in-flight tunnel requires punching immediately even before
/// the host has transitioned to `Reach::Offline`.
pub(super) fn should_punch_for_tunnel(address: &str, tunnel_active: impl FnOnce() -> bool) -> bool {
    nightjar_policy::hosts::is_tunnel_address(address) || tunnel_active()
}

/// Whether Play over the internet is allowed for `record`, combining the global setting
/// (`nightjar_core::internet::enabled()`) with any per-PC override on `record.settings`.
pub(super) fn internet_enabled_for(record: &HostRecord) -> bool {
    let base = crate::config::Settings {
        internet_play: nightjar_core::internet::enabled(),
        ..crate::config::Settings::default()
    };
    record.settings(&base).internet_play
}

/// The addresses a poll tries in turn.
pub(crate) fn poll_addresses(record: &HostRecord) -> Vec<String> {
    poll_addresses_for(record, true)
}

/// The addresses a poll tries in turn, omitting cached `internet_play` WAN endpoints when
/// `internet_enabled` is false.
pub(crate) fn poll_addresses_for(record: &HostRecord, internet_enabled: bool) -> Vec<String> {
    let reply = internet_enabled.then(|| internet_reply(record)).flatten();
    nightjar_core::hosts::poll::desktop_poll_addresses(&record.to_shared_fields(), reply.as_ref())
}

/// The PC's stored internet play reply, read again.
pub(super) fn internet_reply(record: &HostRecord) -> Option<nightjar_core::http::InternetPlay> {
    nightjar_core::hosts::poll::parse_internet_reply(record.internet_play.as_deref())
}

/// Whether `address` reaches the PC from outside its network.
pub(super) fn away_address(record: &HostRecord, address: &str) -> bool {
    nightjar_core::hosts::poll::away_address(
        &record.to_shared_fields(),
        internet_reply(record).as_ref(),
        address,
    )
}

/// `text` as an IPv4 address that a PC outside this network can be reached at.
pub(super) fn public_ipv4(text: &str) -> Option<String> {
    nightjar_policy::hosts::public_ipv4(text).map(|ip| ip.to_string())
}

/// This device's own IPv4 subnets worth a unicast probe: up, non-loopback
/// interfaces (tunnel addresses are /32s and sweep nothing anyway), one entry
/// per subnet.
#[cfg(not(target_os = "ios"))]
fn probe_subnets() -> Vec<(Ipv4Addr, u8)> {
    let Ok(interfaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let mut subnets: Vec<(Ipv4Addr, u8)> = Vec::new();
    for interface in &interfaces {
        if !interface.is_oper_up() || interface.is_loopback() {
            continue;
        }
        if let if_addrs::IfAddr::V4(v4) = &interface.addr {
            let prefix = u32::from(v4.netmask).count_ones() as u8;
            // Only a sweepable subnet (the sweep itself re-checks): this also
            // keeps the mask shift inside 2..=8.
            if !(24..=30).contains(&prefix) {
                continue;
            }
            let mask = u32::MAX << (32 - prefix);
            let network = u32::from(v4.ip) & mask;
            if !subnets
                .iter()
                .any(|&(ip, p)| p == prefix && u32::from(ip) & mask == network)
            {
                subnets.push((v4.ip, prefix));
            }
        }
    }
    subnets
}

/// One probe batch: the first address (in batch order) whose serverinfo
/// answers, with the name it gave. A bare TCP answer is not enough: only a
/// `/serverinfo` success becomes a candidate, exactly like a poll.
#[cfg(not(target_os = "ios"))]
fn probe_batch(
    identity: &Arc<nightjar_core::http::ClientIdentity>,
    batch: &[Ipv4Addr],
) -> Option<(Ipv4Addr, String)> {
    let mut handles = Vec::with_capacity(batch.len());
    for &ip in batch {
        let identity = Arc::clone(identity);
        let spawned = std::thread::Builder::new()
            .name("mdns-probe-ip".into())
            .spawn(move || probe_one(&identity, ip));
        match spawned {
            Ok(handle) => handles.push(Some(handle)),
            Err(_) => handles.push(None),
        }
    }
    for (handle, &ip) in handles.into_iter().zip(batch.iter()) {
        if let Some(Ok(Some(name))) = handle.map(|h| h.join()) {
            return Some((ip, name));
        }
    }
    None
}

#[cfg(not(target_os = "ios"))]
fn probe_one(
    identity: &Arc<nightjar_core::http::ClientIdentity>,
    ip: Ipv4Addr,
) -> Option<String> {
    let address = (ip, 47989).into();
    std::net::TcpStream::connect_timeout(&address, std::time::Duration::from_millis(350)).ok()?;
    let record = HostRecord {
        address: ip.to_string(),
        ..Default::default()
    };
    let (info, _) = client_for(identity, &record, &ip.to_string())
        .ok()?
        .server_info_checked(false)
        .ok()?;
    Some(if info.hostname.is_empty() {
        ip.to_string()
    } else {
        info.hostname
    })
}
