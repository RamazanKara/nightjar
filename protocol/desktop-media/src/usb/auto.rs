//! The stream's automatic attach: the devices on the `usb_auto` list are attached whenever they
//! are plugged in, and retried after a cooldown when that fails. Linux's USB/IP server needs
//! root, behind a password prompt: the automatic attach never brings one up for a device libusb
//! is refused (`usb::open_or_kernel`), and one whose prompt was cancelled or refused, or whose
//! helper failed after it, is left alone until the user attaches it by hand or ticks Automatic
//! again. The prompt never comes back by itself.
//!
//! macOS's helper for a device one of its drivers keeps
//! ([`usb_macos_root`](crate::usb_macos_root)) takes a device an administrator allowed it
//! without a prompt. The password that allows it one is asked for once, and there the automatic
//! attach brings the prompt up: for a device that has had none, and never again by itself after
//! an attach that failed behind it ([`note_password_asked`]). Giving such a device back to
//! macOS looks like unplugging it and plugging it in again, which the thread waits out
//! ([`list_in_flux`]), and a device that is attached has had its attach for this plug-in,
//! whoever started it ([`attached_have_been_tried`]). One that is unplugged while the helper
//! has it is forgotten at once, should it be back before the next look.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::{attach_tracked, list_with, Local, Panel, Route};
use crate::strings::trf;

/// How often the automatic attach looks for newly plugged-in devices.
const AUTO_POLL: Duration = Duration::from_secs(2);
/// Wait before retrying an automatic attach that failed while still plugged in.
pub(super) const AUTO_RETRY_COOLDOWN: Duration = Duration::from_secs(10);

/// What the automatic list remembers a device by: its vendor and product id, so that it
/// matches on any port (Android's UsbForwarding.autoKey writes the same).
pub fn auto_key(vid: u16, pid: u16) -> String {
    format!("{vid:04x}:{pid:04x}")
}

thread_local! {
    /// Opens on this thread that needed the password and did not get through.
    static PASSWORD_FAILED: Cell<u64> = const { Cell::new(0) };
}

/// Counts an open on this thread that needed the password and did not get through: the prompt
/// cancelled or refused (pkexec's exit 126 or 127), the helper failing after it, or the prompt
/// the automatic attach does not bring up.
pub(crate) fn note_password_failed() {
    PASSWORD_FAILED.with(|failed| failed.set(failed.get() + 1));
}

/// Counts a password prompt an open on this thread brings up (macOS's helper, which asks once
/// for a device, and for the automatic attach too). An attach that fails after it, however far
/// it got, leaves the device alone like one whose password did not go through
/// ([`hushed_on_password_failure`]), so that no retry brings the prompt back.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub(crate) fn note_password_asked() {
    note_password_failed();
}

/// How many opens on this thread needed the password or administrator rights and did not get
/// through, for tests of unattended USB forwarding.
#[cfg(test)]
pub(crate) fn password_failures() -> u64 {
    PASSWORD_FAILED.with(Cell::get)
}

/// Runs `open` for `local`. When it needed the password and did not get through, `local` goes
/// on `quiet`: the automatic attach doesn't ask for it again, so a helper that keeps failing
/// after the password was given, or a PC that keeps refusing the device macOS's helper took,
/// never brings the prompt back every retry.
pub(super) fn hushed_on_password_failure<T>(quiet: &Mutex<Vec<String>>, local: &Local, open: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let before = PASSWORD_FAILED.with(Cell::get);
    let result = open();
    if result.is_err() && PASSWORD_FAILED.with(Cell::get) != before {
        let key = auto_key(local.vid, local.pid);
        eprintln!("nightjar: USB {}: forwarding it needs the password and did not get through; not attaching {key} automatically until it is attached by hand", local.busid);
        let mut quiet = quiet.lock().unwrap_or_else(PoisonError::into_inner);
        if !quiet.contains(&key) { quiet.push(key); }
    }
    result
}

/// Whether the list of devices is in flux: macOS is bringing a device back up that its helper
/// gave back ([`usb_macos_root`](crate::usb_macos_root)), which unplugs it for a moment. The
/// automatic attach waits that out, or it would take the device for one that was plugged in
/// again and attach it by itself right after it was detached.
fn list_in_flux() -> bool {
    #[cfg(target_os = "macos")]
    {
        crate::usb_macos_root::coming_back()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// macOS: giving a device back looks like plugging it in, and attaching one may ask for the
/// password, so one of `local` that is `attached` has had its attach for this plug-in, whoever
/// started it. Detaching it then, also after the automatic attach failed and the user attached
/// it by hand, does not attach it again or bring the prompt up by itself: only plugging it in
/// again does.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub(super) fn attached_have_been_tried(local: &[Local], attached: impl Fn(&str) -> bool, tried: &mut HashMap<String, Option<Instant>>) {
    for device in local {
        if attached(&device.busid) { tried.insert(device.busid.clone(), None); }
    }
}

/// How the automatic attach opens `device`, or `None` when it cannot be forwarded automatically.
pub(super) fn auto_route(device: &Local) -> Option<Route> {
    if device.blocked.is_none() {
        Some(Route::Direct)
    } else if device.usbipd.available() {
        Some(Route::Usbipd)
    } else {
        None
    }
}

/// Whether `local` has any Windows non-WinUSB device on `auto` (not hushed, busy, or cooling
/// down) that needs `offer_usbipd` (`usbipd state`) before deciding whether it can attach
/// automatically.
#[cfg(any(windows, test))]
pub(super) fn needs_usbipd_probe(
    local: &[Local],
    auto: &[String],
    quiet: &[String],
    busy: impl Fn(&str) -> bool,
    tried: &HashMap<String, Option<Instant>>,
    now: Instant,
) -> bool {
    local.iter().any(|device| {
        if !matches!(device.blocked, Some(super::Blocked::NoWinUsb(_))) { return false; }
        let key = auto_key(device.vid, device.pid);
        if !auto.contains(&key) || quiet.contains(&key) || busy(&device.busid) { return false; }
        match tried.get(&device.busid) {
            Some(None) => false,
            Some(Some(retry_at)) if now < *retry_at => false,
            _ => true,
        }
    })
}

/// The devices of `local` to attach automatically now, with their route: on the list and not on
/// `quiet`, forwardable (directly or through usbipd-win), not attached or being opened, and either
/// unseen since plug-in (`tried` has no entry) or past their failed retry cooldown
/// (`Some(retry_at) <= now`). `tried` forgets unplugged devices and backs off blocked devices
/// usbipd-win does not offer so Windows does not re-probe `usbipd state` on every poll tick.
pub(super) fn auto_due(
    local: &[Local],
    auto: &[String],
    quiet: &[String],
    busy: impl Fn(&str) -> bool,
    tried: &mut HashMap<String, Option<Instant>>,
    now: Instant,
) -> Vec<(Local, Route)> {
    tried.retain(|busid, _| local.iter().any(|l| l.busid == *busid));
    let mut due = Vec::new();
    for device in local {
        let key = auto_key(device.vid, device.pid);
        if !auto.contains(&key) || quiet.contains(&key) { continue; }
        if busy(&device.busid) { continue; }
        match tried.get(&device.busid) {
            Some(None) => continue,
            Some(Some(retry_at)) if now < *retry_at => continue,
            _ => {}
        }
        let Some(route) = auto_route(device) else {
            tried.insert(device.busid.clone(), Some(now + AUTO_RETRY_COOLDOWN));
            continue;
        };
        tried.insert(device.busid.clone(), None);
        due.push((device.clone(), route));
    }
    due
}

impl Panel {
    fn auto(&self) -> MutexGuard<'_, Vec<String>> {
        self.auto.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lets the automatic attach try `local` again: the user acted on it.
    pub(super) fn unhush(&self, local: &Local) {
        let key = auto_key(local.vid, local.pid);
        self.quiet.lock().unwrap_or_else(PoisonError::into_inner).retain(|k| *k != key);
    }

    /// Whether `local` is attached automatically when it is plugged in.
    pub fn is_auto(&self, local: &Local) -> bool {
        self.auto().contains(&auto_key(local.vid, local.pid))
    }

    /// Adds `local` to the automatic list or takes it off; the thread attaches an added one.
    pub fn set_auto(&mut self, local: &Local, on: bool) {
        let key = auto_key(local.vid, local.pid);
        if on { self.unhush(local); }
        {
            let mut auto = self.auto();
            if on == auto.contains(&key) { return; }
            if on { auto.push(key); } else { auto.retain(|k| *k != key); }
        }
        self.auto_changed = true;
        if on { self.start_auto(); }
    }

    /// The automatic list after the user changed it, once, for saving.
    pub fn take_auto_change(&mut self) -> Option<Vec<String>> {
        std::mem::take(&mut self.auto_changed).then(|| self.auto().clone())
    }

    /// Starts the thread that attaches the automatic list's devices, while the list has any.
    pub(super) fn start_auto(&mut self) {
        if self.auto_thread.is_some() || self.auto().is_empty() { return; }
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let (forwarder, opening, auto, quiet, owner) = (self.forwarder.clone(), self.opening.clone(), self.auto.clone(), self.quiet.clone(), self.owner);
        let spawned = std::thread::Builder::new().name("usb-auto".into()).spawn(move || {
            let mut tried = HashMap::new();
            let mut context: Option<rusb::Context> = None;
            loop {
                let wanted = auto.lock().unwrap_or_else(PoisonError::into_inner).clone();
                let hushed = quiet.lock().unwrap_or_else(PoisonError::into_inner).clone();
                if context.is_none() {
                    match rusb::Context::new() {
                        Ok(c) => context = Some(c),
                        Err(e) => eprintln!("nightjar: USB: {}", trf("USB devices could not be listed: {}", &[&e])),
                    }
                }
                if let Some(ctx) = context.as_ref().filter(|_| !list_in_flux()) {
                    match list_with(ctx) {
                        #[allow(unused_mut)]
                        Ok(mut local) => {
                            let attached = |busid: &str| forwarder.list().iter().any(|a| a.is_active() && a.busid == busid);
                            let busy = |busid: &str| {
                                opening.lock().unwrap_or_else(PoisonError::into_inner).busids.iter().any(|b| b == busid) || attached(busid)
                            };
                            let stream_ended = || {
                                !matches!(stopped.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty))
                                    || forwarder.is_ended()
                            };
                            if stream_ended() {
                                return;
                            }
                            let now = Instant::now();
                            #[cfg(target_os = "macos")]
                            {
                                // Unplugged while macOS's helper had it: it may be plugged in
                                // again before it was seen missing here, and is one to attach.
                                for busid in crate::usb_macos_root::take_unplugged() {
                                    tried.remove(&busid);
                                }
                                attached_have_been_tried(&local, attached, &mut tried);
                            }
                            #[cfg(windows)]
                            if needs_usbipd_probe(&local, &wanted, &hushed, busy, &tried, now) {
                                super::offer_usbipd(&mut local);
                                if stream_ended() {
                                    return;
                                }
                            }
                            for (device, route) in auto_due(&local, &wanted, &hushed, busy, &mut tried, now) {
                                if stream_ended() {
                                    return;
                                }
                                if !opening.lock().unwrap_or_else(PoisonError::into_inner).try_start(&device.busid) {
                                    continue;
                                }
                                eprintln!("nightjar: USB {}: attaching {} automatically", device.busid, device.name);
                                if !attach_tracked(&forwarder, owner, (route, false), &opening, &quiet, &device) {
                                    tried.insert(device.busid, Some(Instant::now() + AUTO_RETRY_COOLDOWN));
                                }
                            }
                        }
                        Err(e) => {
                            eprintln!("nightjar: USB: {e}");
                            context = None;
                        }
                    }
                }
                // The channel closes with the panel: the stream ended.
                if !matches!(stopped.recv_timeout(AUTO_POLL), Err(std::sync::mpsc::RecvTimeoutError::Timeout)) { return; }
            }
        });
        match spawned {
            Ok(_) => self.auto_thread = Some(stop),
            Err(e) => self.error = Some(trf("USB devices can't be attached automatically: {}", &[&e])),
        }
    }
}
