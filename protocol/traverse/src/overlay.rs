//! Application-owned private networks. The provider has its own identity and UDP socket.
//! Only a paired Internet Play tunnel can enter the host through this socket.

use crate::crypto;
use serde_json::{Value, json};
use std::{
    fs, io,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex, OnceLock, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[cfg(not(target_os = "tvos"))]
mod inventory;
#[cfg(any(target_os = "tvos", test))]
mod keychain;
mod lifecycle;
mod messages;
mod routing;
#[cfg(not(target_arch = "wasm32"))]
mod tailscale;
#[cfg(not(target_arch = "wasm32"))]
mod zerotier;
#[cfg(target_arch = "wasm32")]
mod tailscale {
    use super::{Config, Destination, PacketSocket, Status};
    use crate::record::Ports;
    use std::io;
    use std::net::{IpAddr, TcpStream};
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    pub(super) fn available(_path: &Path) -> bool {
        false
    }
    pub(super) fn probe(_path: &Path) -> bool {
        false
    }
    pub(super) fn open(
        _config: &Config,
        _report: &dyn Fn(Status),
    ) -> io::Result<Arc<dyn PacketSocket>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "overlay libraries are unavailable on wasm32",
        ))
    }
    pub fn host_ports(
        _bind: IpAddr,
        _ports: Ports,
        _expected: impl Fn(IpAddr) -> bool + Send + Sync + 'static,
    ) {
    }
    pub fn tailscale_peer(_name: &str) -> Option<Destination> {
        None
    }
    pub fn tailscale_connect(
        _name: &str,
        _expected: Option<&Destination>,
        _port: u16,
        _timeout: Duration,
    ) -> io::Result<(Destination, TcpStream)> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "overlay libraries are unavailable on wasm32",
        ))
    }
}
#[cfg(target_arch = "wasm32")]
mod zerotier {
    use super::{Config, PacketSocket, Status};
    use std::io;
    use std::path::Path;
    use std::sync::Arc;

    pub(super) fn available(_path: &Path) -> bool {
        false
    }
    pub(super) fn probe(_path: &Path) -> bool {
        false
    }
    pub(super) fn check_socket_abi(_path: &Path) -> io::Result<()> {
        Ok(())
    }
    pub(super) fn network_id(value: &str) -> io::Result<u64> {
        if value.len() == 16 && value.bytes().all(|c| c.is_ascii_hexdigit()) {
            let id = u64::from_str_radix(value, 16).unwrap();
            if id != 0 && id >> 56 != 0xff {
                return Ok(id);
            }
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "ZeroTier network ID must be 16 hex digits",
        ))
    }
    pub(super) fn open(
        _config: &Config,
        _report: &dyn Fn(Status),
    ) -> io::Result<Arc<dyn PacketSocket>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "overlay libraries are unavailable on wasm32",
        ))
    }
}
#[cfg(target_os = "tvos")]
pub use keychain::register_keychain;
pub use routing::{Destination, is_virtual, provider, route};
pub(crate) use routing::{LOST, Probes, RETRY, Receiver, answer, listen, send, watch};
pub use tailscale::{host_ports, tailscale_connect, tailscale_peer};

const PORT: u16 = 47998;
const LIMIT: usize = 8;
static REGISTRY: OnceLock<Registry> = OnceLock::new();
#[cfg(test)]
static FAKE_PROVIDERS: OnceLock<fn()> = OnceLock::new();
#[cfg(test)]
static NO_HARD_LINKS: AtomicBool = AtomicBool::new(false);
static ONLINE_EPOCH: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
pub struct Config {
    pub library: PathBuf,
    pub state: PathBuf,
    pub port: u16,
    pub network: String,
    pub hostname: String,
    pub planet: Option<PathBuf>,
    pub accept_routes: Arc<AtomicBool>,
    pub stop: Arc<AtomicBool>,
    pub refresh_login: Arc<AtomicBool>,
    pub login_seq: Arc<AtomicU64>,
}

#[derive(Clone)]
pub enum Status {
    Connecting,
    Login { url: String, again: bool },
    Approve(String),
    ApprovalPending,
    Online(SocketAddr),
    Error(&'static str),
}

pub trait PacketSocket: Send + Sync {
    fn local_addr(&self) -> io::Result<SocketAddr>;
    fn send_to(&self, data: &[u8], to: SocketAddr) -> io::Result<usize>;
    fn recv_from(&self, data: &mut [u8]) -> io::Result<(usize, SocketAddr)>;
    /// Runs on a separate worker so the SDK cannot stall media I/O.
    fn healthy(&self) -> bool {
        true
    }
    fn resolve_peer(&self, _name: &str) -> Option<std::net::Ipv4Addr> {
        None
    }
    fn dial_peer(
        &self,
        _peer: std::net::Ipv4Addr,
        _port: u16,
        _timeout: Duration,
    ) -> io::Result<std::net::TcpStream> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn path(&self, _peer: IpAddr) -> &'static str {
        "unknown"
    }
}

struct Registry {
    root: PathBuf,
    host: bool,
    #[cfg(any(target_os = "tvos", test))]
    keychain: Option<&'static keychain::Store>,
    hostname: String,
    enabled: AtomicBool,
    edits: Mutex<()>,
    profiles: Mutex<Vec<Arc<Profile>>>,
}
struct Profile {
    id: String,
    provider: String,
    config: Config,
    status: Mutex<Status>,
    socket: RwLock<Option<Arc<dyn PacketSocket>>>,
    routes: routing::Routes,
    removing: AtomicBool,
    ready: bool,
    // Only the process with a lease may run, prepare or remove this identity.
    _lease: Option<lifecycle::Lease>,
    worker: Mutex<Option<thread::JoinHandle<()>>>,
}

fn library(provider: &str) -> Option<PathBuf> {
    let name = match (provider, std::env::consts::OS) {
        ("tailscale", "windows") => "rltsnet.dll",
        ("zerotier", "windows") => "libzt-shared.dll",
        ("tailscale", "ios" | "tvos") => "Frameworks/rltsnet.framework/rltsnet",
        ("zerotier", "ios" | "tvos") => "Frameworks/zt.framework/zt",
        ("tailscale", "macos") => "librltsnet.dylib",
        ("zerotier", "macos") => "libzt.dylib",
        ("tailscale", "linux" | "android") => "librltsnet.so",
        ("zerotier", "linux" | "android") => "libzt.so",
        _ => return None,
    };
    if cfg!(target_os = "android") {
        return Some(name.into());
    }
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    if cfg!(target_os = "macos") && dir.ends_with("Contents/MacOS") {
        return Some(dir.parent()?.join("Frameworks").join(name));
    }
    // The 32-bit ARM webOS package keeps its shared libraries under lib/.
    if cfg!(all(
        target_os = "linux",
        target_arch = "arm",
        target_abi = "eabi"
    )) {
        return Some(dir.join("lib").join(name));
    }
    Some(dir.join(name))
}

// Android loads by soname. Check the files in the APK's native library directory
// before restoring saved profiles, without starting either runtime.
static ANDROID_LIBRARIES: OnceLock<(bool, bool)> = OnceLock::new();

pub fn set_android_libraries(tailscale: bool, zerotier: bool) {
    let _ = ANDROID_LIBRARIES.set((tailscale, zerotier));
}

/// Libraries come from the program installation, never a profile or the working directory.
pub fn available(provider: &str) -> bool {
    library(provider).is_some_and(|path| installed(provider, &path))
}

fn installed(provider: &str, path: &Path) -> bool {
    #[cfg(test)]
    if let Some(check) = FAKE_PROVIDERS.get() {
        check();
        return true;
    }
    // Cargo tracks option_env!, including across incremental builds. Leftover
    // libraries and profiles must never opt a new executable into either SDK.
    option_env!("RUBYLIGHT_NETWORK_SDKS") == Some("1")
        && if cfg!(target_os = "android") {
            matches!(
                (provider, ANDROID_LIBRARIES.get()),
                ("tailscale", Some((true, _))) | ("zerotier", Some((_, true)))
            )
        } else {
            path.is_file()
        }
}

/// Explicit packaging check. Call both SDKs without opening profiles or joining networks.
pub fn check_libraries() -> Result<(), &'static str> {
    for provider in ["tailscale", "zerotier"] {
        let path = library(provider).ok_or(provider)?;
        if !installed(provider, &path) {
            return Err(provider);
        }
        let ready = match provider {
            "tailscale" => tailscale::probe(&path),
            _ => zerotier::probe(&path),
        };
        if !ready {
            return Err(provider);
        }
        #[cfg(target_os = "windows")]
        if provider == "zerotier" {
            zerotier::check_socket_abi(&path).map_err(|_| provider)?;
        }
    }
    Ok(())
}

fn usable(provider: &str, path: &Path) -> bool {
    if provider == "tailscale" {
        tailscale::available(path)
    } else {
        zerotier::available(path)
    }
}

fn https(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("https://") else {
        return false;
    };
    !value.contains(['@', '\\', '#'])
        && !value.chars().any(|c| c.is_control() || c.is_whitespace())
        && !rest.split(['/', '?']).next().unwrap_or_default().is_empty()
}

fn label_part(value: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// A valid Tailscale host name: `rubylight` or `nightjar`, plus the device's own readable name
/// when known. Never an internal program name like `butterpollo` or `app_process64`.
pub fn device_hostname(app: &str, device: Option<&str>) -> String {
    let base = label_part(app);
    let base = if base.is_empty() {
        "nightjar".to_owned()
    } else {
        base
    };
    let Some(device) = device else {
        return base;
    };
    let mut suffix = label_part(device);
    if let Some(rest) = suffix
        .strip_prefix(&base)
        .and_then(|rest| rest.strip_prefix('-'))
    {
        suffix = rest.to_owned();
    } else if let Some(rest) = suffix
        .strip_suffix(&base)
        .and_then(|rest| rest.strip_suffix('-'))
    {
        suffix = rest.to_owned();
    }
    if suffix.is_empty()
        || suffix == base
        || matches!(
            suffix.as_str(),
            "butterpollo" | "app-process64" | "app-process32" | "rubylight" | "nightjar"
        )
    {
        return base;
    }
    let room = 63usize.saturating_sub(base.len() + 1);
    suffix.truncate(suffix.len().min(room));
    while suffix.ends_with('-') {
        suffix.pop();
    }
    if suffix.is_empty() {
        base
    } else {
        format!("{base}-{suffix}")
    }
}

const DEFAULT_CONTROL: &str = "https://controlplane.tailscale.com";

fn validate(provider: &str, network: &str) -> Result<String, String> {
    match provider {
        "tailscale"
            if network.is_empty()
                || (network.len() <= 256 && !network.contains('?') && https(network)) =>
        {
            let url = network.trim_end_matches('/');
            Ok(if url == DEFAULT_CONTROL { "" } else { url }.to_owned())
        }
        "zerotier" if zerotier::network_id(network).is_ok() => Ok(network.to_ascii_lowercase()),
        "zerotier" => Err(messages::ZEROTIER_ID.into()),
        _ => Err(messages::PROVIDER.into()),
    }
}

fn selector(provider: &str, network: &str) -> String {
    let digest = crypto::sha256(&[provider.as_bytes(), b"/", network.as_bytes()]);
    digest[..16].iter().map(|b| format!("{b:02x}")).collect()
}

fn matches_selector(left: &str, right: &str) -> bool {
    // Pairing records and identity directories may predate default URL normalization.
    static DEFAULT_IDS: LazyLock<[String; 2]> = LazyLock::new(|| {
        [
            selector("tailscale", ""),
            selector("tailscale", DEFAULT_CONTROL),
        ]
    });
    left == right
        || [left, right]
            .into_iter()
            .all(|id| DEFAULT_IDS.iter().any(|d| d == id))
}

#[test]
fn device_hostnames_are_readable_valid_and_never_internal() {
    assert_eq!(
        device_hostname("Rubylight", Some("Gaming PC")),
        "rubylight-gaming-pc"
    );
    assert_eq!(
        device_hostname("Nightjar", Some("Nightjar (Living Room)")),
        "nightjar-living-room"
    );
    assert_eq!(
        device_hostname("Nightjar", Some("LG TV (Nightjar)")),
        "nightjar-lg-tv"
    );
    assert_eq!(
        device_hostname("Nightjar", Some("SHIELD Android TV")),
        "nightjar-shield-android-tv"
    );
    assert_eq!(device_hostname("Rubylight", Some("Rubylight")), "rubylight");
    assert_eq!(device_hostname("Nightjar", Some("butterpollo")), "nightjar");
    assert_eq!(
        device_hostname("Nightjar", Some("app_process64")),
        "nightjar"
    );
    assert_eq!(device_hostname("Nightjar", Some("  ")), "nightjar");
    let long = device_hostname("Nightjar", Some(&"A really long device name ".repeat(8)));
    assert!(long.len() <= 63 && long.starts_with("nightjar-a-really-long"));
    for name in [
        device_hostname("Rubylight", Some("Gaming PC")),
        device_hostname("Nightjar", Some("Pixel 8")),
    ] {
        assert!(name.len() <= 63);
        assert!(
            name.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        );
        assert!(!name.starts_with('-') && !name.ends_with('-'));
        assert!(name != "butterpollo" && !name.contains("app-process"));
    }
}

#[test]
fn default_tailscale_server_matches_saved_selectors_only() {
    let id = |url| selector("tailscale", &validate("tailscale", url).unwrap());
    let default = id("");
    let legacy = selector("tailscale", "https://controlplane.tailscale.com");
    let custom = id("https://controlplane.tailscale.com/custom");
    assert!(matches_selector(&legacy, &default));
    assert!(matches_selector(&default, &legacy));
    assert_eq!(id("https://controlplane.tailscale.com/"), default);
    assert!(!matches_selector(&custom, &default));
    assert!(!matches_selector(&legacy, &custom));
}

fn link_file(source: &Path, target: &Path) -> io::Result<()> {
    #[cfg(test)]
    if NO_HARD_LINKS.load(Ordering::Relaxed) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    fs::hard_link(source, target)
}

#[cfg(test)]
thread_local! {
    static DISK_FULL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(super) fn fail_disk_writes(enable: bool) {
    DISK_FULL.with(|flag| flag.set(enable));
}

pub(super) fn disk_available() -> io::Result<()> {
    #[cfg(test)]
    if DISK_FULL.with(|flag| flag.get()) {
        return Err(io::Error::other("disk full"));
    }
    Ok(())
}

fn staged_write(
    dir: &Path,
    write: impl FnOnce(&mut fs::File) -> io::Result<()>,
    commit: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    disk_available()?;
    // A crash can strand a scratch file. Never reuse its name.
    let nonce = u64::from_ne_bytes(crypto::random());
    let scratch = dir.join(format!("profile-{nonce:016x}.tmp"));
    let mut file = fs::File::create_new(&scratch)?;
    let written = write(&mut file).and_then(|()| file.sync_all());
    drop(file);
    let published = written.and_then(|()| commit(&scratch));
    let _ = fs::remove_file(scratch);
    published
}

fn publish_new(
    dir: &Path,
    target: &Path,
    write: impl FnOnce(&mut fs::File) -> io::Result<()>,
) -> io::Result<()> {
    staged_write(dir, write, |scratch| {
        match link_file(scratch, target) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(error),
            Err(_) => {
                // Both the inventory and the identity lease exclude competing
                // writers on volumes without hard links. Recheck after sync.
                match target.symlink_metadata() {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => fs::rename(scratch, target),
                    Err(e) => Err(e),
                    Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
                }
            }
        }
    })
}

fn private_dir(root: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(root)?;
    if fs::symlink_metadata(root)?.file_type().is_symlink() {
        return Err(io::Error::other("Invalid network directory"));
    }
    Ok(())
}

pub fn init(root: &Path) -> Result<(), String> {
    initialize(root, false, None)
}
pub fn init_host(root: &Path) -> Result<(), String> {
    initialize(root, true, None)
}
pub fn init_with_name(root: &Path, device: Option<&str>) -> Result<(), String> {
    initialize(root, false, device)
}
pub fn init_host_with_name(root: &Path, device: Option<&str>) -> Result<(), String> {
    initialize(root, true, device)
}

fn initialize(root: &Path, host: bool, device: Option<&str>) -> Result<(), String> {
    let root = std::path::absolute(root)
        .map_err(|_| "No local settings directory")?
        .join("networks");
    if let Some(reg) = REGISTRY.get() {
        return if reg.root == root && reg.host == host {
            Ok(())
        } else {
            Err("Network profile directory changed".into())
        };
    }
    #[cfg(target_os = "tvos")]
    let store = keychain::get()?;
    let reg = Registry {
        root: root.clone(),
        host,
        #[cfg(target_os = "tvos")]
        keychain: Some(store),
        #[cfg(all(test, not(target_os = "tvos")))]
        keychain: None,
        hostname: device_hostname(if host { "Rubylight" } else { "Nightjar" }, device),
        enabled: AtomicBool::new(false),
        edits: Mutex::new(()),
        profiles: Mutex::new(Vec::new()),
    };
    // Keep the registry private until restore succeeds. A failed initialization
    // must not expose a partial list to foreground or settings callbacks.
    #[cfg(target_os = "tvos")]
    restore_keychain(&reg, store);
    #[cfg(not(target_os = "tvos"))]
    reg.refresh()?;
    if REGISTRY.set(reg).is_err() {
        return initialize(root.parent().unwrap(), host, device);
    }
    Ok(())
}

/// Internet Play controls membership independently of the invite rendezvous.
pub fn set_enabled(enabled: bool) {
    if let Some(reg) = REGISTRY.get() {
        reg.set_enabled(enabled);
    }
}

/// Update a joined network without rotating its node or interrupting siblings.
pub fn set_routes(id: &str, accept: bool) -> Result<(), String> {
    let reg = REGISTRY.get().ok_or(messages::UNAVAILABLE)?;
    #[cfg(not(target_os = "tvos"))]
    let _inventory = reg.lock_inventory(inventory::EDIT_WAIT)?;
    let _edit = reg.edits.lock().unwrap();
    let p = profiles()
        .into_iter()
        .find(|p| p.provider == "zerotier" && p.id == id)
        .ok_or(messages::UNKNOWN)?;
    p.check_lease()?;
    if !p.ready || p.removing.load(Ordering::Acquire) {
        return Err(messages::REMOVING.into());
    }
    #[cfg(target_os = "tvos")]
    keychain::get()?.set_routes(id, accept)?;
    #[cfg(not(target_os = "tvos"))]
    {
        use io::Write as _;
        let dir = reg.root.join(id);
        let mut data = inventory::verified(&dir, id, false).ok_or(messages::SAVE)?;
        data["acceptRoutes"] = json!(accept);
        staged_write(
            &dir,
            |file| file.write_all(data.to_string().as_bytes()),
            |tmp| fs::rename(tmp, dir.join("profile.json")),
        )
        .map_err(|_| messages::SAVE)?;
    }
    p.config.accept_routes.store(accept, Ordering::Release);
    Ok(())
}

pub fn configure(provider: &str, network: &str, accept_routes: bool) -> Result<(), String> {
    let reg = REGISTRY.get().ok_or(messages::UNAVAILABLE)?;
    #[cfg(not(target_os = "tvos"))]
    let _inventory = {
        if !reg.enabled.load(Ordering::Acquire) {
            return Err(messages::ENABLE.into());
        }
        reg.lock_inventory(inventory::EDIT_WAIT)?
    };
    let _edit = reg.edits.lock().unwrap();
    // The setting can change while an edit is waiting its turn.
    if !reg.enabled.load(Ordering::Acquire) {
        return Err(messages::ENABLE.into());
    }
    #[cfg(not(target_os = "tvos"))]
    {
        let complete = reg.restore()?;
        reg.reconcile();
        if !complete {
            return Err(messages::SAVE.into());
        }
    }
    add(reg, provider, network.trim(), accept_routes, true)
}

#[cfg(not(target_os = "tvos"))]
fn prepare(dir: &Path, new: Option<Value>) -> Result<bool, &'static str> {
    let removing = inventory::record_exists(&dir.join("removing.json"))?;
    let saved = inventory::record_exists(&dir.join("profile.json"))?;
    if removing && (new.is_some() || saved) {
        return Err(messages::REMOVING);
    }
    if !removing {
        if new.is_none() && !saved {
            return Err(messages::REMOVED);
        }
        for d in [dir, &dir.join("node")] {
            private_dir(d).map_err(|_| messages::DIRECTORY)?;
        }
        if new.is_some() {
            lifecycle::prepare_fresh_node(dir).map_err(|_| messages::DIRECTORY)?;
        }
    }
    if let Some(data) = new {
        use io::Write as _;
        publish_new(dir, &dir.join("profile.json"), |file| {
            file.write_all(data.to_string().as_bytes())
        })
        .map_err(|_| messages::SAVE)?;
    }
    Ok(removing)
}

#[cfg(any(target_os = "tvos", test))]
fn restore_keychain(reg: &Registry, store: &keychain::Store) {
    keychain::recover(&reg.root, store);
    for (provider, network, routes) in store.members() {
        if let Err(error) = add(reg, &provider, &network, routes, false) {
            eprintln!("nightjar: could not restore private network: {error}");
        }
    }
}

#[cfg(any(target_os = "tvos", test))]
fn open_keychain(
    store: &keychain::Store,
    root: &Path,
    dir: &Path,
    id: &str,
    new: Option<Value>,
) -> Result<(Option<fs::File>, bool, Status), &'static str> {
    let save = new.is_some();
    let lease = private_dir(root)
        .map_err(|_| messages::DIRECTORY)
        .and_then(|()| lifecycle::lease(root, id));
    match lease {
        Ok(file) => match store.prepare(dir, id, new) {
            Ok(()) => Ok((Some(file), true, Status::Connecting)),
            Err(error) if save => Err(error),
            // Keep a saved entry visible and removable when cache restore fails.
            Err(error) => Ok((Some(file), false, Status::Error(error))),
        },
        Err(error) if save => Err(error),
        Err(error) => Ok((None, false, Status::Error(error))),
    }
}

#[cfg(not(target_os = "tvos"))]
fn open_inventory(
    root: &Path,
    dir: &Path,
    id: &str,
    new: Option<Value>,
) -> Result<(Option<fs::File>, bool, bool, Status), String> {
    let save = new.is_some();
    private_dir(root).map_err(|_| messages::DIRECTORY)?;
    let lease = lifecycle::lease(root, id);
    match lease.and_then(|file| Ok((file, prepare(dir, new)?))) {
        Ok((file, removing)) => Ok((Some(file), removing, true, Status::Error(messages::OFF))),
        Err(error) if save => Err(error.into()),
        // A saved record counts even when we cannot open its identity.
        Err(error) => Ok((None, false, false, Status::Error(error))),
    }
}

fn add(
    reg: &Registry,
    provider: &str,
    network: &str,
    accept_routes: bool,
    save: bool,
) -> Result<(), String> {
    let p = open_profile(reg, provider, network, accept_routes, save)?;
    reg.profiles.lock().unwrap().push(p.clone());
    reg.resume(&p);
    Ok(())
}

fn open_profile(
    reg: &Registry,
    provider: &str,
    network: &str,
    accept_routes: bool,
    save: bool,
) -> Result<Arc<Profile>, String> {
    let original = network;
    let network = validate(provider, network)?;
    // Reopen the original identity in place, including the old explicit default.
    let id = selector(provider, if save { &network } else { original });
    let library = library(provider).ok_or(messages::PLATFORM)?;
    if save && !installed(provider, &library) {
        return Err(messages::MISSING.into());
    }
    let check_limits = {
        #[cfg(any(target_os = "tvos", test))]
        {
            save || reg.keychain.is_some()
        }
        #[cfg(not(any(target_os = "tvos", test)))]
        {
            save
        }
    };
    if check_limits {
        let list = reg.profiles.lock().unwrap();
        if list.len() >= LIMIT {
            return Err(messages::LIMIT.into());
        }
        // Preserve access to both pre-existing nodes if both forms were saved.
        if list.iter().any(|p| {
            p.id == id
                || (save && matches_selector(&p.id, &id))
                || (provider == "zerotier" && p.provider == provider && p.config.network == network)
        }) {
            return Err(messages::DUPLICATE.into());
        }
        // Shared node state must not be copied from an identity another process
        // owns or a membership whose retirement is incomplete.
        if save
            && provider == "zerotier"
            && list.iter().any(|p| {
                p.provider == "zerotier"
                    && (!p.ready || p.check_lease().is_err() || p.removing.load(Ordering::Acquire))
            })
        {
            return Err(messages::IN_USE.into());
        }
    }
    let dir = reg.root.join(&id);
    let state = dir.join("node");
    let new =
        save.then(|| json!({"provider":provider,"network":network,"acceptRoutes":accept_routes}));
    #[cfg(target_os = "tvos")]
    let (lease, removing, ready, status) = {
        let store = reg.keychain.ok_or(messages::UNAVAILABLE)?;
        let (lease, ready, status) = open_keychain(store, &reg.root, &dir, &id, new)?;
        (lease, false, ready, status)
    };
    #[cfg(all(test, not(target_os = "tvos")))]
    let (lease, removing, ready, status) = if let Some(store) = reg.keychain {
        let (lease, ready, status) = open_keychain(store, &reg.root, &dir, &id, new)?;
        (lease, false, ready, status)
    } else {
        open_inventory(&reg.root, &dir, &id, new)?
    };
    #[cfg(not(any(target_os = "tvos", test)))]
    let (lease, removing, ready, status) = open_inventory(&reg.root, &dir, &id, new)?;
    let planet = dir.join("planet");
    let planet = (provider == "zerotier" && planet.is_file()).then_some(planet);
    let config = Config {
        library,
        state,
        port: if reg.host { PORT } else { 0 },
        network,
        hostname: reg.hostname.clone(),
        planet,
        accept_routes: Arc::new(AtomicBool::new(accept_routes)),
        stop: Arc::new(AtomicBool::new(false)),
        refresh_login: Arc::new(AtomicBool::new(false)),
        login_seq: Arc::new(AtomicU64::new(0)),
    };
    #[cfg(target_os = "tvos")]
    let lease = lease.map(lifecycle::Lease::keychain);
    #[cfg(all(test, not(target_os = "tvos")))]
    let lease = lease.map(|file| {
        if reg.keychain.is_some() {
            lifecycle::Lease::keychain(file)
        } else {
            lifecycle::Lease::new(file, &dir, removing)
        }
    });
    #[cfg(not(any(target_os = "tvos", test)))]
    let lease = lease.map(|file| lifecycle::Lease::new(file, &dir, removing));
    Ok(Arc::new(Profile {
        id,
        provider: provider.into(),
        config,
        status: Mutex::new(status),
        socket: RwLock::new(None),
        routes: routing::Routes::new(),
        removing: AtomicBool::new(removing),
        ready,
        _lease: lease,
        worker: Mutex::new(None),
    }))
}

impl Profile {
    fn report(&self, status: Status) {
        #[cfg(target_os = "tvos")]
        if matches!(
            status,
            Status::Login { .. } | Status::Approve(_) | Status::ApprovalPending
        ) {
            if !keychain::save_prompt(
                || keychain::snapshot(self, false),
                |error| {
                    *self.status.lock().unwrap() = Status::Error(error);
                    thread::sleep(Duration::from_millis(250));
                    !self.config.stop.load(Ordering::Acquire)
                },
            ) {
                return;
            }
        } else if matches!(status, Status::Online(_))
            && let Err(error) = keychain::snapshot(self, false)
        {
            *self.status.lock().unwrap() = Status::Error(error);
            return;
        }
        let mut current = self.status.lock().unwrap();
        if !matches!(*current, Status::Online(_)) && matches!(status, Status::Online(_)) {
            ONLINE_EPOCH.fetch_add(1, Ordering::AcqRel);
        }
        *current = status;
    }

    fn run(&self) {
        let report = |s| self.report(s);
        // Probe the ABI once, only after opt-in and on the worker. A wrong-architecture
        // or incomplete install cannot be repaired by reconnecting every minute.
        if !usable(&self.provider, &self.config.library) {
            report(Status::Error(messages::COMPONENT));
            return;
        }
        let mut backoff = Duration::from_secs(1);
        while !self.config.stop.load(Ordering::Acquire) {
            report(Status::Connecting);
            let result = if self.provider == "tailscale" {
                tailscale::open(&self.config, &report)
            } else {
                zerotier::open(&self.config, &report)
            };
            match result {
                Ok(socket) => {
                    backoff = Duration::from_secs(1);
                    self.serve(socket, Duration::from_secs(3));
                    report(Status::Connecting);
                }
                Err(_) => {
                    report(Status::Error(messages::AUTHORIZATION));
                }
            }
            // Also covers provider restarts and accounts awaiting renewed approval.
            let retry = Instant::now() + backoff;
            while Instant::now() < retry && !self.config.stop.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(100));
            }
            backoff = (backoff * 2).min(Duration::from_secs(60));
        }
    }

    fn serve(&self, socket: Arc<dyn PacketSocket>, interval: Duration) {
        let Ok(addr) = socket.local_addr() else {
            return;
        };
        *self.socket.write().unwrap() = Some(socket.clone());
        self.report(Status::Online(addr));
        let healthy = AtomicBool::new(true);
        thread::scope(|scope| {
            let (done, wait) = std::sync::mpsc::channel::<()>();
            let monitor = thread::Builder::new()
                .name("network status".into())
                .spawn_scoped(scope, {
                    let socket = &socket;
                    let healthy = &healthy;
                    move || {
                        while matches!(
                            wait.recv_timeout(interval),
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                        ) {
                            if !socket.healthy() {
                                healthy.store(false, Ordering::Release);
                                break;
                            }
                            #[cfg(target_os = "tvos")]
                            self.report(Status::Online(addr));
                        }
                    }
                });
            if monitor.is_err() {
                return;
            }
            let mut data = [0; 65536];
            while !self.config.stop.load(Ordering::Acquire) && healthy.load(Ordering::Acquire) {
                match socket.recv_from(&mut data) {
                    Ok((n, peer))
                        if n <= data.len()
                            && !self.config.stop.load(Ordering::Acquire)
                            && healthy.load(Ordering::Acquire) =>
                    {
                        self.routes.dispatch(peer, &mut data[..n])
                    }
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::WouldBlock
                                | io::ErrorKind::TimedOut
                                | io::ErrorKind::Interrupted
                        ) =>
                    {
                        continue;
                    }
                    _ => break,
                }
            }
            drop(done);
        });
        *self.status.lock().unwrap() = Status::Connecting;
        // Send the authenticated close while the old socket can still reach the peer.
        self.routes.retire();
        self.socket.write().unwrap().take();
    }
}

pub fn remove(id: &str) -> Result<(), String> {
    let reg = REGISTRY.get().ok_or(messages::UNAVAILABLE)?;
    reg.remove(id, Duration::from_millis(500))
}

/// Asks a signed-out Tailscale profile for a fresh sign-in link and waits briefly for it.
pub fn login_again(id: &str) -> Result<String, String> {
    let reg = REGISTRY.get().ok_or(messages::UNAVAILABLE)?;
    let profile = reg
        .profiles
        .lock()
        .unwrap()
        .iter()
        .find(|p| p.id == id)
        .cloned()
        .ok_or(messages::UNKNOWN)?;
    profile.check_lease()?;
    if !matches!(*profile.status.lock().unwrap(), Status::Login { .. }) {
        return Err(messages::LOGIN.into());
    }
    let before = profile.config.login_seq.load(Ordering::Acquire);
    profile.config.refresh_login.store(true, Ordering::Release);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if profile.config.login_seq.load(Ordering::Acquire) != before
            && let Status::Login { url, .. } = &*profile.status.lock().unwrap()
            && https(url)
        {
            return Ok(url.clone());
        }
        if Instant::now() >= deadline {
            return Err(messages::LOGIN.into());
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn profiles() -> Vec<Arc<Profile>> {
    REGISTRY
        .get()
        .map(|reg| reg.profiles.lock().unwrap().clone())
        .unwrap_or_default()
}

#[cfg(any(target_os = "ios", target_os = "tvos"))]
pub fn awaiting_login() -> bool {
    profiles().iter().any(|p| {
        !p.config.stop.load(Ordering::Acquire)
            && !p.removing.load(Ordering::Acquire)
            && matches!(*p.status.lock().unwrap(), Status::Login { .. })
    })
}

/// Only show these fields to the local user. A pending sign-in link may authorize this device.
pub fn status() -> String {
    #[cfg(not(target_os = "tvos"))]
    if let Some(reg) = REGISTRY.get() {
        reg.refresh_if_idle();
    }
    let list = profiles()
        .iter()
        .map(|p| {
            let status = p.display_status();
            let (state, detail) = match &status {
                Status::Connecting => ("connecting", String::new()),
                Status::Login { url, .. } if https(url) => ("login", url.clone()),
                Status::Login { again: true, .. } => ("login", String::new()),
                Status::Login { .. } => ("error", messages::LOGIN.into()),
                Status::ApprovalPending => ("approve", String::new()),
                Status::Approve(id) => ("approve", id.clone()),
                Status::Online(addr) => ("online", addr.ip().to_string()),
                Status::Error(msg) => ("error", msg.to_string()),
            };
            let mut row = json!({
                "id": p.id,
                "provider": p.provider,
                "network": p.config.network,
                "acceptRoutes": p.config.accept_routes.load(Ordering::Acquire),
                "state": state,
                "detail": detail,
            });
            if matches!(&status, Status::Login { again: true, .. }) {
                row["again"] = Value::Bool(true);
            }
            row
        })
        .collect();
    Value::Array(list).to_string()
}

/// Only profile selectors and private endpoints are shared over paired HTTPS.
pub fn destinations() -> Value {
    Value::Array(
        profiles()
            .iter()
            .filter(|p| !p.config.stop.load(Ordering::Acquire))
            .filter_map(|p| match *p.status.lock().unwrap() {
                Status::Online(address) => Some(json!({"id":p.id,"address":address})),
                _ => None,
            })
            .collect(),
    )
}

/// Increments whenever any provider membership comes online. Clients read the host's network
/// addresses again, and the host advertises this count so a client notices its networks coming online.
pub fn online_epoch() -> u64 {
    ONLINE_EPOCH.load(Ordering::Acquire)
}

/// IDs of active joined networks. A reply that keeps old addresses while networks are pending
/// uses this to let removed networks disappear.
pub fn joined_network_ids() -> Value {
    Value::Array(
        profiles()
            .iter()
            .filter(|p| {
                !p.config.stop.load(Ordering::Acquire) && !p.removing.load(Ordering::Acquire)
            })
            .map(|p| Value::String(p.id.clone()))
            .collect(),
    )
}

/// Whether any active joined network is still connecting or waiting for sign-in or approval.
pub fn destinations_pending() -> bool {
    profiles().iter().any(|p| {
        !p.config.stop.load(Ordering::Acquire)
            && !p.removing.load(Ordering::Acquire)
            && matches!(
                *p.status.lock().unwrap(),
                Status::Connecting
                    | Status::Login { .. }
                    | Status::Approve(_)
                    | Status::ApprovalPending
            )
    })
}
