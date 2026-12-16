//! The PCs the TV knows, on the engine's shared [`HostManager`] (the same `hosts.json`, polling
//! and pairing Android uses), with mDNS discovery and the slow requests (pairing, app lists,
//! quitting, waking) on worker threads that report back as [`Event`]s.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use nightjar_core::hosts::manager::{HostManager, HostSnapshot};
use nightjar_core::hosts::pairing::{PairSecret, execute_pair_checked};
use nightjar_core::hosts::HostEntry;
use nightjar_core::http::HostClient;
use nightjar_policy::hosts::pairing::PairFailureKind;
use nightjar_policy::hosts::DEFAULT_HTTP_PORT;
use nightjar_policy::http::{App, ServerInfo};

use crate::app::{Event, send_event};
use crate::logf;

/// Disk budget for cached box-art thumbnails under `<data_dir>/covers/` (40 MiB).
const COVER_DISK_BUDGET: u64 = 40 * 1024 * 1024;
/// High-water mark above [`COVER_DISK_BUDGET`] before scanning the disk cache to prune.
const COVER_DISK_HIGH_WATER: u64 = COVER_DISK_BUDGET + 4 * 1024 * 1024;

const MDNS_SERVICE: &str = "_nvstream._tcp.local.";

/// Where and how to reach a PC for one request.
struct Reach {
    address: String,
    http_port: u16,
    https_port: u16,
    cert_der: Option<Vec<u8>>,
}

pub struct Hosts {
    manager: HostManager,
    events: Sender<Event>,
    _mdns: Option<mdns_sd::ServiceDaemon>,
    adding: Arc<Mutex<HashSet<String>>>,
    /// The PCs being read again on a worker, and whether another read was asked for meanwhile.
    refreshing: Arc<Mutex<HashMap<String, bool>>>,
    covers: Sender<CoverJob>,
}

/// What a host's native API said (Rubylight and hosts like it): read on a worker, put into the
/// interface's model as the desktop does (`desktop/src/hosts/native.rs`, `events.rs`).
pub struct NativeRead {
    pub capabilities: nightjar_core::http::NativeCapabilities,
    pub library: Option<nightjar_core::http::NativeLibrary>,
    pub session: Result<rubylight_native_api::session::Session, String>,
    pub update: Option<nightjar_core::http::HostUpdate>,
    pub pairing_requests: Vec<nightjar_core::http::PairingRequest>,
}

/// One cover the interface asked for.
struct CoverJob {
    uuid: String,
    app_id: i32,
    version: String,
    client: Result<HostClient, String>,
}

impl Hosts {
    pub fn open(events: Sender<Event>) -> Result<Self, String> {
        let dir = crate::paths::data_dir();
        let manager = HostManager::open(&dir, None).map_err(|e| e.to_string())?;
        manager.pool().set_device_name("LG TV (Nightjar)");
        let tx = events.clone();
        manager.set_listener(Some(Arc::new(move |_snapshot: &HostSnapshot| {
            send_event(&tx, Event::HostsChanged);
        })));
        // Each poll is a fresh TLS handshake on a weak TV CPU: stretch the steady-state
        // cadence, and pause polling entirely while streaming (see `App::sync_host_polling`).
        manager.set_poll_cadence(5_000, 12_000);
        manager.start_polling();
        let covers = start_cover_worker(events.clone());
        let mut hosts = Self {
            manager,
            events,
            _mdns: None,
            adding: Arc::new(Mutex::new(HashSet::new())),
            refreshing: Arc::new(Mutex::new(HashMap::new())),
            covers,
        };
        hosts._mdns = hosts.start_discovery();
        Ok(hosts)
    }

    fn reach(&self, uuid: &str) -> Option<Reach> {
        let s = self.manager.get_snapshot(uuid)?;
        let shared = &s.entry.shared;
        let (address, http_port) = match &s.active_endpoint {
            Some(e) => (e.address.clone(), e.port),
            None => (shared.address.clone(), shared.http_port),
        };
        let https_port = s
            .server_info
            .as_ref()
            .map_or(shared.https_port, |i| i.https_port);
        Some(Reach {
            address,
            http_port: if http_port == 0 {
                DEFAULT_HTTP_PORT
            } else {
                http_port
            },
            https_port,
            cert_der: s.entry.server_certificate_der(),
        })
    }

    /// A client for one request to `uuid`, pinned to its certificate once paired.
    pub fn client(&self, uuid: &str) -> Result<HostClient, String> {
        let reach = self.reach(uuid).ok_or("This PC is no longer known.")?;
        let (client, _) = self
            .manager
            .pool()
            .take(
                &reach.address,
                reach.http_port,
                reach.https_port,
                reach.cert_der.as_deref(),
            )
            .map_err(|e| e.to_string())?;
        Ok(client)
    }

    pub fn address(&self, uuid: &str) -> Option<String> {
        self.reach(uuid).map(|r| r.address)
    }

    /// Reads a PC again on a worker: one that is off waits out its connection timeouts there,
    /// not on the interface, which reads every PC when the app comes back to the foreground. A
    /// read asked for while one runs follows it once.
    /// Parks or resumes the background serverinfo polls. Paused while a stream is
    /// connecting or running; resuming forces one immediate pass per PC.
    pub fn set_polling_paused(&self, paused: bool) {
        self.manager.set_polling_paused(paused);
    }

    pub fn refresh(&self, uuid: &str) {
        {
            let mut busy = self.refreshing.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(again) = busy.get_mut(uuid) {
                *again = true;
                return;
            }
            busy.insert(uuid.to_owned(), false);
        }
        let manager = self.manager.clone();
        let refreshing = Arc::clone(&self.refreshing);
        let uuid = uuid.to_owned();
        std::thread::spawn(move || {
            loop {
                manager.poll_host(&uuid, true);
                let mut busy = refreshing.lock().unwrap_or_else(|e| e.into_inner());
                if busy.get(&uuid) == Some(&true) {
                    busy.insert(uuid.clone(), false);
                    continue;
                }
                busy.remove(&uuid);
                break;
            }
        });
    }

    fn start_discovery(&self) -> Option<mdns_sd::ServiceDaemon> {
        let daemon = mdns_sd::ServiceDaemon::new()
            .map_err(|e| logf!("mdns: {e}"))
            .ok()?;
        let receiver = daemon
            .browse(MDNS_SERVICE)
            .map_err(|e| logf!("mdns browse: {e}"))
            .ok()?;
        let manager = self.manager.clone();
        let adding = self.adding.clone();
        let events = self.events.clone();
        std::thread::Builder::new()
            .name("mdns".into())
            .spawn(move || {
                while let Ok(event) = receiver.recv() {
                    let mdns_sd::ServiceEvent::ServiceResolved(service) = event else {
                        continue;
                    };
                    let mut addresses: Vec<IpAddr> = service
                        .addresses
                        .iter()
                        .map(|a| a.to_ip_addr())
                        .filter(|a| !a.is_loopback())
                        .collect();
                    addresses.sort_by_key(|a| !a.is_ipv4());
                    let Some(address) = addresses.first().map(ToString::to_string) else {
                        continue;
                    };
                    let known = manager.snapshots().iter().any(|s| {
                        s.entry.shared.address == address
                            || s.entry.shared.other_addresses.contains(&address)
                    });
                    if known {
                        continue;
                    }
                    let port = service.port;
                    add_in_background(&manager, &adding, &events, address, port, false);
                }
            })
            .ok()?;
        Some(daemon)
    }

    /// Adds a PC by the address the person typed.
    pub fn add_manual(&self, address: String) {
        let (address, port) = split_port(&address);
        add_in_background(
            &self.manager,
            &self.adding,
            &self.events,
            address,
            port,
            true,
        );
    }

    pub fn remove(&self, uuid: &str) {
        if let Err(e) = self.manager.remove_computer(uuid) {
            logf!("remove {uuid}: {e}");
        }
        send_event(&self.events, Event::HostsChanged);
    }

    /// Pairs with `pin`, which the person types into the PC (Sunshine's PIN page).
    pub fn pair(&self, uuid: &str, pin: String) {
        let manager = self.manager.clone();
        let events = self.events.clone();
        let uuid = uuid.to_owned();
        let reach = self.reach(&uuid);
        std::thread::spawn(move || {
            let result = (|| -> Result<(), String> {
                let reach = reach.ok_or("This PC is no longer known.")?;
                let (client, _) = manager
                    .pool()
                    .take(&reach.address, reach.http_port, reach.https_port, None)
                    .map_err(|e| e.to_string())?;
                let der = execute_pair_checked(&client, &PairSecret::Pin(pin), false, false, &[])
                    .map_err(pair_failure_text)?;
                let mut entry = HostEntry::default();
                entry.set_server_certificate_der(Some(&der));
                manager
                    .set_server_certificate_pem(&uuid, entry.shared.server_certificate.as_deref())
                    .map_err(|e| e.to_string())?;
                manager.poll_host(&uuid, true);
                Ok(())
            })();
            if let Err(e) = &result {
                logf!("pairing failed: {e}");
            }
            send_event(&events, Event::Paired { uuid, result });
        });
    }

    pub fn load_apps(&self, uuid: &str) {
        let events = self.events.clone();
        let uuid = uuid.to_owned();
        let client = self.client(&uuid);
        std::thread::spawn(move || {
            let result = (|| -> Result<(Vec<App>, Box<ServerInfo>), String> {
                let client = client?;
                let info = client.server_info_https().map_err(|e| e.to_string())?;
                if !info.paired {
                    return Err("This TV is no longer paired with the PC. Pair it again.".into());
                }
                let mut apps = client
                    .app_list(&info.capabilities)
                    .map_err(|e| e.to_string())?;
                apps.retain(|a| a.id > 0 || !a.uuid.is_empty());
                Ok((apps, Box::new(info)))
            })();
            send_event(&events, Event::Apps { uuid, result });
        });
    }

    /// Asks for one game's cover; it arrives as `Event::Cover`, `Event::CoverMissing`, or
    /// `Event::CoverFailed`.
    pub fn load_cover(&self, uuid: &str, app_id: i32, version: &str) {
        let _ = self.covers.send(CoverJob {
            uuid: uuid.to_owned(),
            app_id,
            version: version.to_owned(),
            client: self.client(uuid),
        });
    }

    /// Reads `uuid`'s native API on a worker; the answer arrives as `Event::Native`.
    pub fn load_native(&self, uuid: &str) {
        let events = self.events.clone();
        let uuid = uuid.to_owned();
        let client = self.client(&uuid);
        std::thread::Builder::new()
            .name("native".into())
            .spawn(move || {
                let result = (|| -> Result<Box<NativeRead>, String> {
                    let client = client?;
                    let capabilities = client
                        .native_capabilities_with_files()
                        .map_err(|e| e.to_string())?;
                    let library = client
                        .library()
                        .map_err(|e| logf!("native library of {uuid} not read: {e}"))
                        .ok();
                    let update = capabilities
                        .capabilities
                        .features
                        .iter()
                        .any(|f| f == nightjar_core::http::FEATURE_UPDATE)
                        .then(|| client.host_update().ok())
                        .flatten();
                    let pairing_requests = if capabilities.may_approve_pairing() {
                        client.pairing_requests().map(|r| r.requests).unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    let session = client.session().map_err(|e| e.to_string());
                    Ok(Box::new(NativeRead {
                        capabilities,
                        library,
                        session,
                        update,
                        pairing_requests,
                    }))
                })();
                if let Err(e) = &result {
                    logf!("native API of {uuid} not read: {e}");
                }
                send_event(&events, Event::Native { uuid, result });
            })
            .ok();
    }

    /// The engine's view of every PC, for the interface's model.
    pub fn snapshots(&self) -> Vec<HostSnapshot> {
        self.manager.snapshots()
    }

    /// Takes in what another writer saved to `hosts.json` (per-PC settings from the interface).
    pub fn reload(&self) {
        self.manager.reload_from_store();
    }

    pub fn rename(&self, uuid: &str, alias: &str) {
        let alias = alias.trim();
        if let Err(e) = self
            .manager
            .rename_computer(uuid, (!alias.is_empty()).then_some(alias))
        {
            logf!("rename {uuid}: {e}");
        }
        send_event(&self.events, Event::HostsChanged);
    }

    /// Unpairs on the PC where it answers, and forgets its certificate here either way.
    pub fn unpair(&self, uuid: &str) {
        let manager = self.manager.clone();
        let events = self.events.clone();
        let uuid = uuid.to_owned();
        let client = self.client(&uuid);
        std::thread::spawn(move || {
            if let Ok(client) = client
                && let Err(e) = nightjar_core::hosts::pairing::execute_unpair_verified(&client)
            {
                logf!("unpair {uuid}: {e:?}");
            }
            if let Err(e) = manager.forget_certificate(&uuid) {
                logf!("forget certificate {uuid}: {e}");
            }
            manager.poll_host(&uuid, true);
            send_event(&events, Event::HostsChanged);
        });
    }

    pub fn quit_app(&self, uuid: &str) {
        let events = self.events.clone();
        let uuid = uuid.to_owned();
        let client = self.client(&uuid);
        std::thread::spawn(move || {
            let result = client.and_then(|c| match c.cancel() {
                Ok(true) => Ok(()),
                Ok(false) => Err("The PC did not close the game.".to_owned()),
                Err(e) => Err(e.to_string()),
            });
            send_event(&events, Event::Quit { uuid, result });
        });
    }

    pub fn wake(&self, uuid: &str) {
        let Some(s) = self.manager.get_snapshot(uuid) else {
            return;
        };
        let shared = s.entry.shared.clone();
        let events = self.events.clone();
        std::thread::spawn(move || {
            let endpoints = vec![(shared.address.clone(), shared.http_port)];
            let host = nightjar_core::wol::WakeHost {
                mac: shared.mac.as_deref(),
                endpoints: &endpoints,
                wake_macs: &shared.wake_macs,
                wake_broadcasts: &shared.wake_broadcasts,
                own_wake_macs: &shared.own_wake_macs,
                fallback_http_port: DEFAULT_HTTP_PORT,
            };
            let links = nightjar_core::wol::Links {
                broadcasts: local_broadcasts(),
                ..Default::default()
            };
            let result = nightjar_core::wol::plan(&host, &links)
                .and_then(|plan| nightjar_core::wol::send_udp(&plan));
            send_event(&events, Event::Woke { result });
        });
    }

    pub fn shutdown(&self) {
        self.manager.shutdown();
    }
}

fn add_in_background(
    manager: &HostManager,
    adding: &Arc<Mutex<HashSet<String>>>,
    events: &Sender<Event>,
    address: String,
    port: u16,
    manual: bool,
) {
    if !adding
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(address.clone())
    {
        return;
    }
    let manager = manager.clone();
    let adding = adding.clone();
    let events = events.clone();
    std::thread::spawn(move || {
        let mut entry = HostEntry::default();
        entry.shared.address = address.clone();
        entry.shared.http_port = if port == 0 { DEFAULT_HTTP_PORT } else { port };
        entry.shared.manual = manual;
        let added = manager.add_computer_blocking(entry);
        adding
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&address);
        logf!(
            "add {address}: {}",
            if added.is_some() { "found" } else { "no answer" }
        );
        if manual {
            let result = added
                .map(|s| s.entry.shared.name)
                .ok_or_else(|| {
                    format!("No PC answered at {address}. Check that Sunshine (or another Moonlight host) runs on it and that the address is right.")
                });
            send_event(&events, Event::Added { result });
        }
        send_event(&events, Event::HostsChanged);
    });
}

/// One thread fetches covers in the order asked, from the cache in the data folder or the PC. A
/// cover is cached shrunk under its art version, and a PC's placeholder as an empty file.
fn start_cover_worker(events: Sender<Event>) -> Sender<CoverJob> {
    let (tx, rx) = std::sync::mpsc::channel::<CoverJob>();
    let root = crate::paths::data_dir().join("covers");
    let _ = std::thread::Builder::new().name("covers".into()).spawn(move || {
        let mut cache_bytes = prune_cover_disk_cache(&root, COVER_DISK_BUDGET);
        while let Ok(job) = rx.recv() {
            let dir = root.join(safe_name(&job.uuid));
            let _ = std::fs::create_dir_all(&dir);
            let file = dir.join(format!("{}-{}.png", job.app_id, safe_name(&job.version)));
            enum CoverOutcome {
                Ready(image::RgbaImage),
                Missing,
                Transient,
            }
            let mut wrote_cache = false;
            let cover = match std::fs::read(&file) {
                Ok(cached) if cached.is_empty() => CoverOutcome::Missing,
                Ok(cached) => match image::load_from_memory(&cached) {
                    Ok(img) => CoverOutcome::Ready(img.to_rgba8()),
                    Err(_) => {
                        let _ = std::fs::remove_file(&file);
                        CoverOutcome::Transient
                    }
                },
                Err(_) => match job.client.as_ref().map(|c| c.box_art(job.app_id)) {
                    Ok(Ok(bytes)) if nightjar_core::http::is_placeholder_box_art(&bytes) => {
                        if std::fs::write(&file, b"").is_ok() {
                            let freed = remove_stale_cover_versions(&dir, job.app_id, &file);
                            cache_bytes = cache_bytes.saturating_sub(freed);
                            wrote_cache = true;
                        }
                        CoverOutcome::Missing
                    }
                    Ok(Ok(bytes)) => match thumbnail(&bytes) {
                        Some(thumb) => {
                            let part = file.with_extension("part");
                            match thumb.save_with_format(&part, image::ImageFormat::Png) {
                                Ok(()) => {
                                    let added = std::fs::metadata(&part).map_or(0, |m| m.len());
                                    if std::fs::rename(&part, &file).is_ok() {
                                        let freed =
                                            remove_stale_cover_versions(&dir, job.app_id, &file);
                                        cache_bytes =
                                            cache_bytes.saturating_sub(freed).saturating_add(added);
                                        wrote_cache = true;
                                    } else {
                                        let _ = std::fs::remove_file(&part);
                                    }
                                }
                                Err(e) => {
                                    let _ = std::fs::remove_file(&part);
                                    logf!("cover {} not cached: {e}", job.app_id);
                                }
                            }
                            CoverOutcome::Ready(thumb)
                        }
                        None => CoverOutcome::Missing,
                    },
                    Ok(Err(e)) => {
                        logf!("cover {}: {e}", job.app_id);
                        CoverOutcome::Transient
                    }
                    Err(e) => {
                        logf!("cover {}: {e}", job.app_id);
                        CoverOutcome::Transient
                    }
                },
            };
            if wrote_cache && cache_bytes > COVER_DISK_HIGH_WATER {
                cache_bytes = prune_cover_disk_cache(&root, COVER_DISK_BUDGET);
            }
            let event = match cover {
                CoverOutcome::Ready(cover) => {
                    let size = [cover.width() as usize, cover.height() as usize];
                    let image = egui::ColorImage::from_rgba_unmultiplied(size, cover.as_raw());
                    // Both the ambient backdrop and the 97-tap Gaussian hero wash are baked here
                    // off the ARM UI thread.
                    let ambient = nightjar_desktop_ui::ambient::bake(&image);
                    let prepared = nightjar_desktop_ui::ambient::PreparedCover::from_cover(&image);
                    Event::Cover {
                        uuid: job.uuid,
                        app_id: job.app_id,
                        version: job.version,
                        image,
                        ambient,
                        prepared,
                    }
                }
                CoverOutcome::Missing => Event::CoverMissing {
                    uuid: job.uuid,
                    app_id: job.app_id,
                    version: job.version,
                },
                CoverOutcome::Transient => Event::CoverFailed {
                    uuid: job.uuid,
                    app_id: job.app_id,
                    version: job.version,
                },
            };
            if !send_event(&events, event) {
                return;
            }
        }
    });
    tx
}

/// Removes stale cached `{app_id}-*.png` files for `app_id` in `dir` other than `keep`,
/// returning the total bytes removed.
fn remove_stale_cover_versions(dir: &Path, app_id: i32, keep: &Path) -> u64 {
    let prefix = format!("{app_id}-");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut freed = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if path == keep {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with(&prefix) && name.ends_with(".png") {
            let size = entry.metadata().map_or(0, |m| m.len());
            if std::fs::remove_file(&path).is_ok() {
                freed = freed.saturating_add(size);
            }
        }
    }
    freed
}

/// Prunes cached cover files under `root` oldest-mtime-first until total disk usage fits within
/// `budget` bytes, returning the remaining bytes on disk.
fn prune_cover_disk_cache(root: &Path, budget: u64) -> u64 {
    let Ok(hosts) = std::fs::read_dir(root) else {
        return 0;
    };
    let mut files: Vec<(SystemTime, u64, std::path::PathBuf)> = Vec::new();
    let mut total: u64 = 0;
    let mut collect_file = |path: std::path::PathBuf, meta: std::fs::Metadata| {
        if meta.is_file() {
            let size = meta.len();
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            total = total.saturating_add(size);
            files.push((modified, size, path));
        }
    };
    for entry in hosts.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            if let Ok(inner) = std::fs::read_dir(&path) {
                for item in inner.flatten() {
                    if let Ok(m) = item.metadata() {
                        collect_file(item.path(), m);
                    }
                }
            }
        } else {
            collect_file(path, meta);
        }
    }
    if total <= budget {
        return total;
    }
    files.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.cmp(&b.2)));
    for (_, size, path) in files {
        if total <= budget {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(size);
        }
    }
    total
}

/// A cover from the PC (PNG or JPEG) at a little over the size a tile draws it.
fn thumbnail(bytes: &[u8]) -> Option<image::RgbaImage> {
    Some(image::load_from_memory(bytes).ok()?.thumbnail(360, 480).to_rgba8())
}

/// A file name from a PC's id or an art version.
fn safe_name(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
        .collect()
}

/// "192.168.1.5:48989" → (address, port); IPv6 literals keep their colons.
fn split_port(text: &str) -> (String, u16) {
    let text = text.trim();
    if text.matches(':').count() == 1
        && let Some((host, port)) = text.rsplit_once(':')
        && let Ok(port) = port.parse()
    {
        return (host.to_owned(), port);
    }
    (text.to_owned(), DEFAULT_HTTP_PORT)
}

fn pair_failure_text(kind: PairFailureKind) -> String {
    match kind {
        PairFailureKind::PinWrong | PairFailureKind::OneTimePinWrong | PairFailureKind::LinkPinWrong => {
            "The PIN did not match. Start pairing again and type the PIN shown on the TV.".into()
        }
        PairFailureKind::AlreadyInProgress => {
            "The PC is pairing with another device. Try again in a moment.".into()
        }
        PairFailureKind::InGame => "The PC is streaming a game. Quit it on the PC, then pair.".into(),
        PairFailureKind::Network => "The PC could not be reached while pairing.".into(),
        PairFailureKind::ServerUnverified => "The PC's answer could not be verified.".into(),
        PairFailureKind::Declined | PairFailureKind::Refused => {
            "The PC refused to pair. Allow new devices in the host's settings, then try again.".into()
        }
        PairFailureKind::LinkCertMismatch | PairFailureKind::Failed => {
            "Pairing failed. Try again; if it keeps failing, restart the host on the PC.".into()
        }
    }
}

/// Each IPv4 adapter's broadcast address, for Wake-on-LAN.
fn local_broadcasts() -> std::collections::BTreeSet<Ipv4Addr> {
    let mut out = std::collections::BTreeSet::new();
    // SAFETY: getifaddrs fills a list freed with freeifaddrs; each entry is read before that.
    unsafe {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut list) != 0 {
            return out;
        }
        let mut at = list;
        while !at.is_null() {
            let ifa = &*at;
            if !ifa.ifa_addr.is_null()
                && i32::from((*ifa.ifa_addr).sa_family) == libc::AF_INET
                && ifa.ifa_flags & libc::IFF_BROADCAST as u32 != 0
                && ifa.ifa_flags & libc::IFF_LOOPBACK as u32 == 0
            {
                let broad = ifa.ifa_ifu;
                if !broad.is_null() {
                    let sin = &*(broad as *const libc::sockaddr_in);
                    out.insert(Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr)));
                }
            }
            at = ifa.ifa_next;
        }
        libc::freeifaddrs(list);
    }
    out
}

/// One PC's client for a game page's Neural Rendering (`nightjar_desktop_ui::neural_page`): the
/// panel reads and writes from its own worker, as on the desktop.
pub struct NeuralClient(pub HostClient);

impl nightjar_desktop_ui::neural_page::NeuralSource for NeuralClient {
    fn neural(&self, app: &str) -> Result<nightjar_core::http::Neural, nightjar_core::http::Error> {
        self.0.neural(app)
    }
    fn write(&self, write: &nightjar_core::http::NeuralWrite) -> Result<nightjar_core::http::Neural, nightjar_core::http::Error> {
        self.0.write_neural(write)
    }
    fn cancel(&self) {
        self.0.cancel_pending_requests();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_stale_cover_versions_keeps_current_and_other_apps() {
        let dir = std::env::temp_dir().join(format!(
            "nightjar-webos-stale-covers-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create dir");

        let old_v1 = dir.join("42-v1.png");
        let old_v2 = dir.join("42-v2.png");
        let current = dir.join("42-v3.png");
        let other_app = dir.join("420-v1.png");
        for p in [&old_v1, &old_v2, &current, &other_app] {
            std::fs::write(p, b"png").expect("write cover");
        }

        remove_stale_cover_versions(&dir, 42, &current);

        assert!(!old_v1.exists(), "stale v1 should be removed");
        assert!(!old_v2.exists(), "stale v2 should be removed");
        assert!(current.exists(), "current version must remain");
        assert!(other_app.exists(), "other app_id with shared prefix must remain");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prune_cover_disk_cache_evicts_oldest_until_within_budget() {
        let root = std::env::temp_dir().join(format!(
            "nightjar-webos-prune-covers-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let host_a = root.join("host-a");
        let host_b = root.join("host-b");
        std::fs::create_dir_all(&host_a).expect("host a");
        std::fs::create_dir_all(&host_b).expect("host b");

        let f1 = host_a.join("1-v1.png");
        let f2 = host_b.join("2-v1.png");
        let f3 = host_a.join("3-v1.png");
        std::fs::write(&f1, vec![1u8; 40]).expect("write f1");
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&f2, vec![2u8; 40]).expect("write f2");
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&f3, vec![3u8; 40]).expect("write f3");

        // Total is 120 bytes; budget 80 bytes must evict the oldest file (f1).
        let remaining = prune_cover_disk_cache(&root, 80);
        assert_eq!(remaining, 80);

        assert!(!f1.exists(), "oldest cover should be evicted");
        assert!(f2.exists(), "newer cover f2 should stay");
        assert!(f3.exists(), "newest cover f3 should stay");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn remove_stale_cover_versions_reports_freed_bytes() {
        let dir = std::env::temp_dir().join(format!(
            "nightjar-webos-freed-covers-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create dir");
        let old = dir.join("7-v1.png");
        let keep = dir.join("7-v2.png");
        std::fs::write(&old, vec![0u8; 32]).expect("write old");
        std::fs::write(&keep, vec![0u8; 48]).expect("write keep");
        assert_eq!(remove_stale_cover_versions(&dir, 7, &keep), 32);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
