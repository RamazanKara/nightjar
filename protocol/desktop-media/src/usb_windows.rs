//! USB forwarding through usbipd-win, for a Windows device another driver holds (a HID
//! controller, a fightstick, storage, a Bluetooth dongle, a class-driver composite): Windows
//! keeps its own driver on it, and usbipd-win lends the device only while it is attached.
//!
//! The user asks for it per device ("Use on PC"). A device the user already shared
//! (`usbipd bind`) attaches and detaches without an administrator prompt. Sharing one
//! (`usbipd bind`) needs administrator rights, one Windows prompt, and leaves the
//! device's driver alone: usbipd-win takes the device only while a client has imported it and
//! gives it back when that connection closes. Nightjar imports it on loopback ([`LOOPBACK`], never
//! another address), checks that usbipd-win answered with the device the user picked (busid,
//! vendor and product), and relays the tunnel to that connection as it does for Linux's usbip-host
//! ([`nightjar_core::usb::UsbDevice::relay`]).
//!
//! Only what Nightjar shared is ever unshared: a device the user had shared already stays as it
//! was. Before `usbipd bind` the device goes into a journal in Nightjar's config directory
//! ([`Journal`]), and the share's GUID follows once bound. The attachment's end unshares it by
//! that GUID (`usbipd unbind --guid`, a second prompt) and forgets it. After a crash, the next
//! start finds what the journal still lists without a prompt ([`check`]), and the launcher asks
//! once whether to give it back ([`recover`]); the USB devices section offers it after that.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use nightjar_core::usb::{Completion, TcpTunnel, Transfer, Tunnel, UsbDevice, wire};
use serde::{Deserialize, Serialize};

use crate::strings::{tr, trf};

#[cfg(windows)]
mod cli;
#[cfg(windows)]
pub use cli::{
    Cli, check_in_background, give_back_in_background, giving_back, leftovers, set_prompt_window,
    take_given_back, take_start_notice,
};

/// usbipd-win's USB/IP port, on this computer only.
pub const LOOPBACK: SocketAddr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 3240));
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// How long usbipd-win may take to answer the import (it restarts the device first).
const IMPORT_TIMEOUT: Duration = Duration::from_secs(15);

/// One device as `usbipd state` lists it (usbipd-win's `Usbipd.Automation.Device`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct StateDevice {
    /// usbipd-win's busid (`2-3`: its hub and port, not Linux's); None while unplugged.
    #[serde(default)]
    pub bus_id: Option<String>,
    /// The client it is attached to, if any.
    #[serde(default, rename = "ClientIPAddress")]
    pub client_ip_address: Option<serde_json::Value>,
    #[serde(default)]
    pub description: Option<String>,
    /// Windows' device instance id.
    pub instance_id: String,
    #[serde(default)]
    pub is_forced: bool,
    /// Set while it is shared (bound).
    #[serde(default)]
    pub persisted_guid: Option<String>,
}

impl StateDevice {
    pub fn shared(&self) -> bool {
        self.persisted_guid.is_some()
    }

    pub fn attached(&self) -> bool {
        self.client_ip_address
            .as_ref()
            .is_some_and(|ip| !ip.is_null())
    }

    /// The busid usbipd-win imports it by: plugged in, behind a hub it supports.
    pub fn busid(&self) -> Option<&str> {
        self.bus_id.as_deref().filter(|busid| valid_busid(busid))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct State {
    devices: Vec<StateDevice>,
}

/// What `usbipd state` printed.
pub fn parse_state(json: &str) -> Result<Vec<StateDevice>, String> {
    serde_json::from_str::<State>(json)
        .map(|state| state.devices)
        .map_err(|e| state_error(&e))
}

fn state_error(e: &dyn std::fmt::Display) -> String {
    trf(
        "usbipd-win’s device list could not be read: {}",
        &[&e.to_string()],
    )
}

/// usbipd-win's `x-y` busid (`Usbipd.Automation.BusId`), the only form passed to it.
pub fn valid_busid(busid: &str) -> bool {
    let number = |s: &str| {
        !s.is_empty()
            && s.len() <= 5
            && !s.starts_with('0')
            && s.bytes().all(|b| b.is_ascii_digit())
    };
    busid
        .split_once('-')
        .is_some_and(|(bus, port)| number(bus) && number(port))
}

/// A GUID as usbipd-win prints it, the only form passed to it.
pub fn valid_guid(guid: &str) -> bool {
    let bare = guid.trim_start_matches('{').trim_end_matches('}');
    bare.len() == 36
        && bare.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

/// The device usbipd-win lists for `instance_id` (Windows' device instance id, any case).
pub fn find<'a>(state: &'a [StateDevice], instance_id: &str) -> Option<&'a StateDevice> {
    state
        .iter()
        .find(|device| device.instance_id.eq_ignore_ascii_case(instance_id))
}

/// Where usbipd-win's installer puts usbipd.exe (`%ProgramW6432%`, `%ProgramFiles%`), the only
/// places Nightjar runs it from: never the working directory or another PATH entry, as it runs
/// with administrator rights. Absolute paths only.
pub fn install_candidates(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for name in ["ProgramW6432", "ProgramFiles"] {
        let Some(dir) = var(name).map(PathBuf::from).filter(|dir| dir.is_absolute()) else {
            continue;
        };
        let exe = dir.join("usbipd-win").join("usbipd.exe");
        if !out.contains(&exe) {
            out.push(exe);
        }
    }
    out
}

/// usbipd-win, as Nightjar runs it: `usbipd state`, and `usbipd bind` and `unbind` through
/// Windows' administrator prompt. A fake stands in for it in tests.
pub trait Usbipd: Send + Sync {
    fn state(&self) -> Result<Vec<StateDevice>, String>;
    /// `usbipd bind --busid <busid>`: shares it, leaving its driver as it is.
    fn bind(&self, busid: &str) -> Result<(), BindError>;
    /// `usbipd unbind --guid <guid>`: unshares that share, ending an attachment of it.
    fn unbind(&self, guid: &str) -> Result<(), String>;
}

/// One device Nightjar shared: `guid` is None between the journal's write and the bind's end.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Entry {
    pub instance_id: String,
    pub busid: String,
    #[serde(default)]
    pub guid: Option<String>,
    /// The launcher asked the user to give it back after Nightjar stopped ([`check`]): a start
    /// asks no more, and the USB devices section offers it instead.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asked: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct JournalFile {
    version: u32,
    entries: Vec<Entry>,
}

/// One read-modify-write of a journal at a time in this process.
static JOURNAL: Mutex<()> = Mutex::new(());

/// The devices Nightjar shared through usbipd-win and has not unshared yet
/// (`usbipd-journal.json`). Written, and flushed to disk, before each change it records.
#[derive(Clone, Debug)]
pub struct Journal {
    path: PathBuf,
}

impl Journal {
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The journal in Nightjar's config directory.
    pub fn real() -> Result<Self, String> {
        crate::config::config_dir()
            .map(|dir| Self::at(dir.join("usbipd-journal.json")))
            .map_err(|e| journal_error(&e))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What it lists: nothing when there is no journal. One that can't be read is an error,
    /// never taken as empty.
    pub fn entries(&self) -> Result<Vec<Entry>, String> {
        let _held = JOURNAL.lock().unwrap_or_else(PoisonError::into_inner);
        self.read()
    }

    fn read(&self) -> Result<Vec<Entry>, String> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => serde_json::from_str::<JournalFile>(&text)
                .map(|file| file.entries)
                .map_err(|e| journal_error(&e)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(journal_error(&e)),
        }
    }

    /// Writes `entries` whole (a temporary file, flushed, then renamed over the journal); no
    /// journal at all once nothing is left.
    fn write(&self, entries: &[Entry]) -> Result<(), String> {
        if entries.is_empty() {
            return match std::fs::remove_file(&self.path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(journal_error(&e)),
                _ => Ok(()),
            };
        }
        let file = JournalFile {
            version: 1,
            entries: entries.to_vec(),
        };
        let text = serde_json::to_string_pretty(&file).map_err(|e| journal_error(&e))?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| journal_error(&e))?;
        }
        let temporary = self.path.with_extension("json.tmp");
        let written = std::fs::File::create(&temporary).and_then(|mut out| {
            out.write_all(text.as_bytes())?;
            out.sync_all()
        });
        let renamed = written.and_then(|()| std::fs::rename(&temporary, &self.path));
        if renamed.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        renamed.map_err(|e| journal_error(&e))
    }

    /// Records `entry`, replacing what it had for the same device.
    pub fn record(&self, entry: Entry) -> Result<(), String> {
        let _held = JOURNAL.lock().unwrap_or_else(PoisonError::into_inner);
        let mut entries = self.read()?;
        entries.retain(|e| !e.instance_id.eq_ignore_ascii_case(&entry.instance_id));
        entries.push(entry);
        self.write(&entries)
    }

    /// Marks these devices' entries asked about ([`Entry::asked`]).
    pub fn mark_asked(&self, instance_ids: &[String]) -> Result<(), String> {
        let _held = JOURNAL.lock().unwrap_or_else(PoisonError::into_inner);
        let mut entries = self.read()?;
        for entry in &mut entries {
            entry.asked |= instance_ids
                .iter()
                .any(|id| id.eq_ignore_ascii_case(&entry.instance_id));
        }
        self.write(&entries)
    }

    /// Forgets the device: Nightjar shares it no longer.
    pub fn forget(&self, instance_id: &str) -> Result<(), String> {
        let _held = JOURNAL.lock().unwrap_or_else(PoisonError::into_inner);
        let mut entries = self.read()?;
        let before = entries.len();
        entries.retain(|e| !e.instance_id.eq_ignore_ascii_case(instance_id));
        if entries.len() == before {
            return Ok(());
        }
        self.write(&entries)
    }
}

fn journal_error(e: &dyn std::fmt::Display) -> String {
    trf(
        "Nightjar’s record of the devices it shared through usbipd-win can’t be used: {}",
        &[&e.to_string()],
    )
}

/// How the device came to be shared for an attachment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Share {
    /// Nightjar shared it, and unshares it afterwards.
    Ours { instance_id: String, guid: String },
    /// The user had shared it already: it stays shared.
    Theirs,
}

/// Why `usbipd bind` did not report success.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BindError {
    /// It ended without sharing the device (or never ran: the prompt was cancelled).
    Failed(String),
    /// It may still be running: whether it shares the device is not known.
    Unfinished(String),
}

impl BindError {
    pub fn message(&self) -> &str {
        match self {
            Self::Failed(why) | Self::Unfinished(why) => why,
        }
    }
}

/// How often the bind's share is looked for while Windows' prompt is up.
const BIND_POLL: Duration = Duration::from_millis(250);
const BIND_POLLS_PER_STATE: u32 = 4;

/// The GUID of `instance_id`'s share, if it has one now.
fn guid_of(usbipd: &dyn Usbipd, instance_id: &str) -> Option<String> {
    usbipd
        .state()
        .ok()?
        .iter()
        .find(|d| d.instance_id.eq_ignore_ascii_case(instance_id))
        .and_then(|d| d.persisted_guid.clone())
        .filter(|guid| valid_guid(guid))
}

/// The client `device` is attached to, when that is not this computer (Nightjar's own
/// attachment may still show for a moment after it closed).
fn attached_elsewhere(device: &StateDevice) -> bool {
    let Some(ip) = device
        .client_ip_address
        .as_ref()
        .and_then(serde_json::Value::as_str)
    else {
        return device.attached();
    };
    let ip = ip
        .trim()
        .trim_start_matches("::ffff:")
        .trim_start_matches("::FFFF:");
    !ip.parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
}

/// Shares `device` for an attachment. One the user shared already is used as it is; otherwise
/// it is journaled, then bound (Windows asks for administrator rights), and the share's GUID is
/// journaled as soon as usbipd-win lists it, while the prompt may still be up.
pub fn share(
    usbipd: &dyn Usbipd,
    journal: &Journal,
    device: &StateDevice,
) -> Result<Share, String> {
    share_for(usbipd, journal, device, true)
}

/// `(journal_path, instance_id)` entries currently inside [`share_for`]'s journaled bind window
/// so concurrent [`check`] / [`recover`] runs never treat a live UAC bind as an orphan crash leftover.
static IN_FLIGHT_SHARES: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());

struct InFlightShareGuard {
    journal: PathBuf,
    instance_id: String,
}

impl InFlightShareGuard {
    fn enter(journal: &Journal, instance_id: &str) -> Self {
        let mut active = IN_FLIGHT_SHARES
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        active.push((journal.path.clone(), instance_id.to_owned()));
        Self {
            journal: journal.path.clone(),
            instance_id: instance_id.to_owned(),
        }
    }
}

impl Drop for InFlightShareGuard {
    fn drop(&mut self) {
        let mut active = IN_FLIGHT_SHARES
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(pos) = active
            .iter()
            .position(|(j, id)| j == &self.journal && id == &self.instance_id)
        {
            active.swap_remove(pos);
        }
    }
}

fn is_share_in_flight(journal: &Journal, instance_id: &str) -> bool {
    IN_FLIGHT_SHARES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .any(|(j, id)| j == &journal.path && id.eq_ignore_ascii_case(instance_id))
}

/// Shares `device` for an attachment (`by_hand = true`). When `by_hand` is false (automatic
/// attach), only a device already shared in usbipd-win is used; never asks Windows for
/// administrator rights unattended.
pub fn share_for(
    usbipd: &dyn Usbipd,
    journal: &Journal,
    device: &StateDevice,
    by_hand: bool,
) -> Result<Share, String> {
    let busid = device.busid().ok_or_else(not_listed)?;
    if device.attached() {
        return Err(tr("Another computer has this device attached through usbipd-win.").to_owned());
    }
    if device.shared() {
        return Ok(Share::Theirs);
    }
    if !by_hand {
        return Err(crate::usb::usbipd_unattended_refusal());
    }
    let instance_id = device.instance_id.clone();
    let _in_flight = InFlightShareGuard::enter(journal, &instance_id);
    let entry = |guid: Option<String>| Entry {
        instance_id: instance_id.clone(),
        busid: busid.to_owned(),
        guid,
        asked: false,
    };
    journal.record(entry(None))?;
    let (bound, mut guid) = std::thread::scope(|scope| {
        let bind = scope.spawn(|| usbipd.bind(busid));
        let (mut guid, mut polls) = (None, 0);
        while !bind.is_finished() {
            std::thread::sleep(BIND_POLL);
            polls += 1;
            if guid.is_none()
                && polls % BIND_POLLS_PER_STATE == 0
                && let Some(found) = guid_of(usbipd, &instance_id)
            {
                if let Err(e) = journal.record(entry(Some(found.clone()))) {
                    eprintln!("nightjar: USB: {e}");
                }
                guid = Some(found);
            }
        }
        (
            bind.join()
                .unwrap_or_else(|_| Err(BindError::Unfinished("usbipd bind".into()))),
            guid,
        )
    });
    if guid.is_none() {
        guid = guid_of(usbipd, &instance_id);
    }
    match (bound, guid) {
        (Ok(()), Some(guid)) => {
            if let Err(e) = journal.record(entry(Some(guid.clone()))) {
                eprintln!("nightjar: USB: {e}");
                if let Err(ue) = unshare(usbipd, journal, &instance_id, &guid) {
                    eprintln!("nightjar: USB: {ue}");
                }
                return Err(e);
            }
            eprintln!("nightjar: USB: shared {instance_id} through usbipd-win ({guid})");
            Ok(Share::Ours { instance_id, guid })
        }
        (Ok(()), None) => Err(trf(
            "usbipd-win could not share the device: {}",
            &[&"no share after the bind"],
        )),
        // A share the failed bind made anyway is journaled with its GUID, so it is undone.
        (Err(why), Some(guid)) => {
            journal.record(entry(Some(guid.clone())))?;
            if let Err(e) = unshare(usbipd, journal, &instance_id, &guid) {
                eprintln!("nightjar: USB: {e}");
            }
            Err(why.message().to_owned())
        }
        (Err(BindError::Failed(why)), None) => {
            journal.forget(&instance_id)?;
            Err(why)
        }
        // Still running: the entry stays without a GUID, and nothing unbinds a share it can't
        // prove is Nightjar's.
        (Err(BindError::Unfinished(why)), None) => Err(why),
    }
}

/// Unshares what [`share`] shared, by its GUID, and forgets it. Nothing is unbound when that
/// share is gone already (the user unshared it, or shared it again under another GUID), is
/// forced (Nightjar never forces), or has another computer attached since.
pub fn unshare(
    usbipd: &dyn Usbipd,
    journal: &Journal,
    instance_id: &str,
    guid: &str,
) -> Result<(), String> {
    let state = usbipd.state()?;
    match state.iter().find(|d| {
        d.persisted_guid
            .as_deref()
            .is_some_and(|g| g.eq_ignore_ascii_case(guid))
    }) {
        Some(device) if device.is_forced => eprintln!(
            "nightjar: USB: {instance_id} is shared forced now, which Nightjar never does; leaving it"
        ),
        Some(device) if attached_elsewhere(device) => {
            eprintln!(
                "nightjar: USB: another computer attached {instance_id} meanwhile; unsharing it at the next start instead"
            );
            return Ok(());
        }
        Some(_) => {
            usbipd.unbind(guid)?;
            eprintln!(
                "nightjar: USB: unshared {instance_id} ({guid}); Windows has it with its own driver"
            );
        }
        None => {}
    }
    journal.forget(instance_id)
}

/// What a journal entry needs, by usbipd-win's list.
#[derive(Debug, PartialEq, Eq)]
enum Needs {
    /// Nothing more: its share is gone or forced (never Nightjar's), or it has no GUID, and
    /// Nightjar can't tell its share from one the user made since.
    Forget,
    /// Another client has it attached: it waits for a later start.
    Wait,
    /// Unbinding this GUID gives it back.
    Unbind(String),
}

fn needs(state: &[StateDevice], entry: &Entry) -> Needs {
    let Some(guid) = entry.guid.as_deref().filter(|guid| valid_guid(guid)) else {
        if find(state, &entry.instance_id).is_some_and(StateDevice::shared) {
            eprintln!(
                "nightjar: USB: {} is shared, but Nightjar never learnt whether that share is its own; leaving it",
                entry.instance_id
            );
        }
        return Needs::Forget;
    };
    match state.iter().find(|d| {
        d.persisted_guid
            .as_deref()
            .is_some_and(|g| g.eq_ignore_ascii_case(guid))
    }) {
        None => Needs::Forget,
        Some(device) if device.is_forced => Needs::Forget,
        Some(device) if device.attached() => Needs::Wait,
        Some(_) => Needs::Unbind(guid.to_owned()),
    }
}

/// The shares Nightjar left behind when it stopped (a crash, a cancelled prompt), as a start
/// finds them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Leftovers {
    /// To give back, and not asked about yet.
    pub unasked: usize,
    /// To give back, asked about or not.
    pub all: usize,
}

/// Reads the journal against usbipd-win's list, without administrator rights: forgets the
/// entries that need nothing more ([`Needs`]) and counts the shares to give back. With `mark`,
/// those not asked about yet are marked asked ([`Entry::asked`]).
pub fn check(usbipd: &dyn Usbipd, journal: &Journal, mark: bool) -> Result<Leftovers, String> {
    let entries = journal.entries()?;
    if entries.is_empty() {
        return Ok(Leftovers::default());
    }
    let state = usbipd.state()?;
    let (mut found, mut unasked) = (Leftovers::default(), Vec::new());
    for entry in entries {
        if is_share_in_flight(journal, &entry.instance_id) {
            continue;
        }
        match needs(&state, &entry) {
            Needs::Forget => journal.forget(&entry.instance_id)?,
            Needs::Wait => {}
            Needs::Unbind(_) => {
                found.all += 1;
                if !entry.asked {
                    unasked.push(entry.instance_id);
                }
            }
        }
    }
    found.unasked = unasked.len();
    if mark && !unasked.is_empty() {
        journal.mark_asked(&unasked)?;
    }
    Ok(found)
}

/// Gives back what Nightjar left shared (the user asked): unbinds each share the journal lists
/// by its GUID, as [`check`] sorts them; one attached elsewhere stays journaled. An entry whose
/// unbind fails stays too, and the first such failure is the answer. The number unshared, or
/// why the journal or usbipd-win's list could not be read.
pub fn recover(usbipd: &dyn Usbipd, journal: &Journal) -> Result<usize, String> {
    let entries = journal.entries()?;
    if entries.is_empty() {
        return Ok(0);
    }
    let state = usbipd.state()?;
    let (mut unshared, mut failed) = (0, None);
    for entry in entries {
        if is_share_in_flight(journal, &entry.instance_id) {
            continue;
        }
        match needs(&state, &entry) {
            Needs::Forget => journal.forget(&entry.instance_id)?,
            Needs::Wait => eprintln!(
                "nightjar: USB: {} is attached elsewhere; giving it back later",
                entry.instance_id
            ),
            Needs::Unbind(guid) => match usbipd.unbind(&guid) {
                Ok(()) => {
                    eprintln!(
                        "nightjar: USB: unshared {} ({guid}), left shared by Nightjar before it stopped",
                        entry.instance_id
                    );
                    journal.forget(&entry.instance_id)?;
                    unshared += 1;
                }
                Err(why) => {
                    eprintln!(
                        "nightjar: USB: {} stays shared through usbipd-win: {why}",
                        entry.instance_id
                    );
                    failed.get_or_insert(why);
                }
            },
        }
    }
    failed.map_or(Ok(unshared), Err)
}

fn not_listed() -> String {
    tr("usbipd-win doesn’t list this device. Unplug it and plug it in again.").to_owned()
}

/// Imports `busid` from usbipd-win at `addr`, which must be on this computer: the connection,
/// after usbipd-win answered with the device whose `vid:pid` the user picked, and that device.
pub fn import(
    addr: SocketAddr,
    busid: &str,
    vid: u16,
    pid: u16,
) -> Result<(TcpStream, wire::Device), String> {
    if !addr.ip().is_loopback() {
        return Err(trf(
            "usbipd-win could not share the device: {}",
            &[&format!("{addr} is not on this computer")],
        ));
    }
    let request = wire::import_request(busid).ok_or_else(not_listed)?;
    let stream =
        TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).map_err(|e| match e.kind() {
            std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::TimedOut => {
                tr("usbipd-win isn’t running: start its service, then retry.").to_owned()
            }
            _ => trf(
                "usbipd-win could not share the device: {}",
                &[&e.to_string()],
            ),
        })?;
    let failed = |e: std::io::Error| {
        trf(
            "usbipd-win could not share the device: {}",
            &[&e.to_string()],
        )
    };
    if !stream.peer_addr().map_err(failed)?.ip().is_loopback() {
        return Err(trf(
            "usbipd-win could not share the device: {}",
            &[&"not on this computer"],
        ));
    }
    stream
        .set_read_timeout(Some(IMPORT_TIMEOUT))
        .map_err(failed)?;
    stream
        .set_write_timeout(Some(IMPORT_TIMEOUT))
        .map_err(failed)?;
    (&stream).write_all(&request).map_err(failed)?;
    let mut header = [0; wire::OP_HEADER_BYTES];
    (&stream).read_exact(&mut header).map_err(failed)?;
    let header = wire::OpHeader::decode(&header);
    if header.version != wire::VERSION || header.code != wire::OP_REP_IMPORT {
        return Err(trf(
            "usbipd-win could not share the device: {}",
            &[&format!(
                "unexpected reply {:04x}/{:04x}",
                header.version, header.code
            )],
        ));
    }
    if header.status != 0 {
        // USB/IP's ST_DEV_BUSY: Windows could not take the device from what holds it.
        if header.status == 2 {
            return Err(tr("A program on this computer holds the device, so usbipd-win can’t take it. Close that program, then retry.").to_owned());
        }
        return Err(trf(
            "usbipd-win refused the device (status {}).",
            &[&header.status],
        ));
    }
    let mut device = [0; wire::DEVICE_BYTES];
    (&stream).read_exact(&mut device).map_err(failed)?;
    let device = wire::Device::decode(&device).ok_or_else(|| {
        tr("usbipd-win answered for another device, so Nightjar did not use it.").to_owned()
    })?;
    if device.busid != busid || (device.vendor, device.product) != (vid, pid) {
        eprintln!(
            "nightjar: USB: usbipd-win answered {} {:04x}:{:04x} for {busid} {vid:04x}:{pid:04x}",
            device.busid, device.vendor, device.product
        );
        return Err(
            tr("usbipd-win answered for another device, so Nightjar did not use it.").to_owned(),
        );
    }
    stream.set_read_timeout(None).map_err(failed)?;
    stream.set_write_timeout(None).map_err(failed)?;
    Ok((stream, device))
}

/// Whether usbipd-win's service answers at `addr` (on this computer only).
fn reachable(addr: SocketAddr) -> Result<(), String> {
    if !addr.ip().is_loopback() {
        return Err(trf(
            "usbipd-win could not share the device: {}",
            &[&format!("{addr} is not on this computer")],
        ));
    }
    TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
        .map(drop)
        .map_err(|_| tr("usbipd-win isn’t running: start its service, then retry.").to_owned())
}

/// What the user picked, as [`open_with`] needs it.
#[derive(Clone, Debug)]
pub struct Picked {
    /// Nightjar's busid for it (Linux's form), which the attachment goes by.
    pub busid: String,
    pub vid: u16,
    pub pid: u16,
    /// Windows' device instance id, which usbipd-win lists it by.
    pub instance_id: String,
    /// bDeviceClass, or the first interface's class when that is 0.
    pub class: u8,
}

/// Shares `picked` through `usbipd` when the user hadn't, and imports it from `addr`. A share
/// Nightjar made is undone at once when the import fails.
pub fn open_with(
    usbipd: Arc<dyn Usbipd>,
    journal: Journal,
    addr: SocketAddr,
    picked: &Picked,
) -> Result<Arc<Shared>, String> {
    open_with_for(usbipd, journal, addr, picked, true)
}

/// Shares `picked` through `usbipd` (only when `by_hand` is true and it isn't shared already)
/// and imports it from `addr`. When `by_hand` is false (automatic attach), an unshared device is
/// refused without prompting for administrator rights or touching the journal.
pub fn open_with_for(
    usbipd: Arc<dyn Usbipd>,
    journal: Journal,
    addr: SocketAddr,
    picked: &Picked,
    by_hand: bool,
) -> Result<Arc<Shared>, String> {
    let state = usbipd.state()?;
    let device = find(&state, &picked.instance_id).ok_or_else(not_listed)?;
    let theirs = device.busid().ok_or_else(not_listed)?.to_owned();
    if !by_hand && !device.shared() && !device.attached() {
        return Err(crate::usb::usbipd_unattended_refusal());
    }
    // Nothing is shared for an import that can't happen: usbipd-win's service must answer.
    reachable(addr)?;
    let share = share_for(&*usbipd, &journal, device, by_hand)?;
    let undo = |share: &Share| {
        if let Share::Ours { instance_id, guid } = share
            && let Err(e) = unshare(&*usbipd, &journal, instance_id, guid)
        {
            eprintln!(
                "nightjar: USB: unsharing {instance_id} after the failed import failed: {e}; the next start retries"
            );
        }
    };
    let (stream, mut described) = match import(addr, &theirs, picked.vid, picked.pid) {
        Ok(imported) => imported,
        Err(why) => {
            undo(&share);
            return Err(why);
        }
    };
    // The attachment goes by Nightjar's own busid; usbipd-win's numbers stay for its USB/IP.
    described.busid = picked.busid.clone();
    let connection = match TcpTunnel::new(stream) {
        Ok(connection) => Arc::new(connection),
        Err(e) => {
            undo(&share);
            return Err(trf(
                "usbipd-win could not share the device: {}",
                &[&e.to_string()],
            ));
        }
    };
    let ours = match share {
        Share::Ours { instance_id, guid } => Some(Unshare {
            usbipd,
            journal,
            instance_id,
            guid,
        }),
        Share::Theirs => None,
    };
    eprintln!(
        "nightjar: USB {}: imported from usbipd-win as {theirs}",
        picked.busid
    );
    Ok(Arc::new(Shared {
        described,
        class: picked.class,
        connection,
        relayed: AtomicBool::new(false),
        ours: Mutex::new(ours),
    }))
}

/// A share to undo once the attachment ends.
struct Unshare {
    usbipd: Arc<dyn Usbipd>,
    journal: Journal,
    instance_id: String,
    guid: String,
}

impl Unshare {
    fn run(self) {
        if let Err(why) = unshare(&*self.usbipd, &self.journal, &self.instance_id, &self.guid) {
            eprintln!(
                "nightjar: USB: {} stays shared through usbipd-win until the next start: {why}",
                self.instance_id
            );
        }
    }
}

/// A device usbipd-win lends, served to the host on the connection the tunnel is relayed to.
pub struct Shared {
    described: wire::Device,
    class: u8,
    connection: Arc<TcpTunnel>,
    relayed: AtomicBool,
    ours: Mutex<Option<Unshare>>,
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shared")
            .field("busid", &self.described.busid)
            .finish_non_exhaustive()
    }
}

impl Shared {
    /// Gives the device back: closing the connection ends usbipd-win's attachment, which gives
    /// Windows the device back, and a share Nightjar made is undone. `wait` waits for that
    /// (tests); else a thread does it, as it waits for Windows' prompt.
    pub fn release(&self, wait: bool) {
        self.connection.close();
        let Some(unshare) = self
            .ours
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return;
        };
        if wait {
            return unshare.run();
        }
        if let Err(e) = std::thread::Builder::new()
            .name("usbipd-unbind".into())
            .spawn(move || unshare.run())
        {
            eprintln!("nightjar: USB: no thread to unshare the device ({e}); the next start does");
        }
    }
}

impl UsbDevice for Shared {
    fn describe(&self) -> wire::Device {
        self.described.clone()
    }

    fn class(&self) -> u8 {
        self.class
    }

    fn submit(&self, _: Transfer, done: Completion) {
        // Never called: the server relays the tunnel to usbipd-win instead.
        done.complete(nightjar_core::usb::Reply::failed(wire::EPROTO));
    }

    fn unlink(&self, _: u32) {}

    fn close(&self) {
        self.release(false);
    }

    fn relay(&self) -> Option<std::io::Result<Arc<dyn Tunnel>>> {
        if self.relayed.swap(true, Ordering::SeqCst) {
            return Some(Err(std::io::Error::other(
                "the device was served once already",
            )));
        }
        Some(Ok(self.connection.clone()))
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        self.release(false);
    }
}

#[cfg(test)]
mod tests;
