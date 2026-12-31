//! The stream's automatic attach: the devices on the `usb_auto` list are attached whenever they
//! are plugged in, and retried after a cooldown when that fails. Linux's USB/IP server needs
//! root, behind a password prompt: the automatic attach never brings one up for a device libusb
//! is refused (`usb::open_or_kernel`), and one whose prompt was cancelled or refused, or whose
//! helper failed after it, is left alone until the user attaches it by hand or ticks Automatic
//! again. The prompt never comes back by itself. Only before the launch, while the launcher is in
//! front, may it come up for a device that comes along ([`super::ahead`]).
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
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct AutoWakeState {
    stop: bool,
    wake: bool,
}

/// Drops with [`Panel`] to signal `usb-auto` to exit, and wakes a parked thread when the user
/// adds an automatic entry after the list had emptied.
pub(super) struct AutoHandle {
    state: Arc<(Mutex<AutoWakeState>, Condvar)>,
}

impl AutoHandle {
    pub(super) fn pair() -> (Self, Arc<(Mutex<AutoWakeState>, Condvar)>) {
        let state = Arc::new((Mutex::new(AutoWakeState::default()), Condvar::new()));
        (Self { state: Arc::clone(&state) }, state)
    }

    pub(super) fn wake(&self) {
        let (lock, cv) = &*self.state;
        lock.lock().unwrap_or_else(PoisonError::into_inner).wake = true;
        cv.notify_one();
    }

    /// Parks indefinitely until either woken by [`wake`] (`true`) or dropped (`false`).
    pub(super) fn park_until_woken_or_stopped(state: &(Mutex<AutoWakeState>, Condvar)) -> bool {
        let (lock, cv) = state;
        let guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut guard = cv
            .wait_while(guard, |st| !st.stop && !st.wake)
            .unwrap_or_else(PoisonError::into_inner);
        if guard.stop {
            return false;
        }
        guard.wake = false;
        true
    }
}

impl Drop for AutoHandle {
    fn drop(&mut self) {
        let (lock, cv) = &*self.state;
        lock.lock().unwrap_or_else(PoisonError::into_inner).stop = true;
        cv.notify_one();
    }
}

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

/// A manual attach also counts for this plug-in. Otherwise enabling Automatic
/// while attached or recovering from a failed attempt can undo a later Detach.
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

/// Whether `local` has any Windows non-WinUSB device on `auto` (not ignored, hushed, busy, or cooling
/// down) that needs `offer_usbipd` (`usbipd state`) before deciding whether it can attach
/// automatically.
#[cfg(any(windows, test))]
pub(super) fn needs_usbipd_probe(
    local: &[Local],
    auto: &[String],
    ignored: &[String],
    quiet: &[String],
    busy: impl Fn(&str) -> bool,
    tried: &HashMap<String, Option<Instant>>,
    now: Instant,
) -> bool {
    local.iter().any(|device| {
        if !matches!(device.blocked, Some(super::Blocked::NoWinUsb(_))) { return false; }
        let key = auto_key(device.vid, device.pid);
        if !auto.contains(&key) || ignored.contains(&key) || quiet.contains(&key) || busy(&device.busid) { return false; }
        match tried.get(&device.busid) {
            Some(None) => false,
            Some(Some(retry_at)) if now < *retry_at => false,
            _ => true,
        }
    })
}

/// The devices of `local` to attach automatically now, with their route: on the list and not on
/// `ignored` or `quiet`, forwardable (directly or through usbipd-win), not attached or being opened, and either
/// unseen since plug-in (`tried` has no entry) or past their failed retry cooldown
/// (`Some(retry_at) <= now`). `tried` forgets unplugged devices and backs off blocked devices
/// usbipd-win does not offer so Windows does not re-probe `usbipd state` on every poll tick.
pub(super) fn auto_due(
    local: &[Local],
    auto: &[String],
    ignored: &[String],
    quiet: &[String],
    busy: impl Fn(&str) -> bool,
    tried: &mut HashMap<String, Option<Instant>>,
    now: Instant,
) -> Vec<(Local, Route)> {
    tried.retain(|busid, _| local.iter().any(|l| l.busid == *busid));
    let mut due = Vec::new();
    for device in local {
        let key = auto_key(device.vid, device.pid);
        if !auto.contains(&key) || ignored.contains(&key) || quiet.contains(&key) { continue; }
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
    pub(super) fn auto(&self) -> MutexGuard<'_, Vec<String>> {
        self.auto.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn ignored(&self) -> MutexGuard<'_, Vec<String>> {
        self.ignored.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lets the automatic attach try `local` again: the user acted on it.
    pub(super) fn unhush(&self, local: &Local) {
        let key = auto_key(local.vid, local.pid);
        self.quiet.lock().unwrap_or_else(PoisonError::into_inner).retain(|k| *k != key);
    }

    /// "Bring it along by itself", switched on: `local`'s model goes on the automatic list and off the one that
    /// stays here, and the thread attaches it. A game that keeps the marked devices here leaves the lists alone.
    pub(super) fn set_auto(&mut self, local: &Local) {
        if !self.auto_enabled { return; }
        let key = auto_key(local.vid, local.pid);
        self.unhush(local);
        self.no_longer_kept(&key);
        {
            let mut auto = self.auto();
            if auto.contains(&key) { return; }
            auto.push(key);
        }
        self.auto_changed = true;
        self.start_auto();
    }

    /// The automatic list after the user changed it, once, for saving.
    pub fn take_auto_change(&mut self) -> Option<Vec<String>> {
        self.remember_opened();
        std::mem::take(&mut self.auto_changed).then(|| self.auto().clone())
    }

    /// The ignore list after the user changed it, once, for saving.
    pub fn take_ignored_change(&mut self) -> Option<Vec<String>> {
        std::mem::take(&mut self.ignored_changed).then(|| self.ignored().clone())
    }

    /// Starts the thread that attaches the automatic list's devices, while the list has any.
    pub(super) fn start_auto(&mut self) {
        // What was chosen for this stream alone comes along also where nothing does by itself.
        let nothing = (!self.auto_enabled || self.auto().is_empty()) && self.once().is_empty();
        if nothing { return; }
        if let Some(handle) = &self.auto_thread { return handle.wake(); }
        let (stop, wake_state) = AutoHandle::pair();
        let (enabled, once, prompts) = (self.auto_enabled, self.once.clone(), self.prompts.clone());
        let (forwarder, opening, auto, ignored, quiet, owner) = (
            self.forwarder.clone(),
            self.opening.clone(),
            self.auto.clone(),
            self.ignored.clone(),
            self.quiet.clone(),
            self.owner,
        );
        let spawned = std::thread::Builder::new().name("usb-auto".into()).spawn(move || {
            let mut tried = HashMap::new();
            let mut context: Option<rusb::Context> = None;
            let is_stopped = || wake_state.0.lock().unwrap_or_else(PoisonError::into_inner).stop;
            loop {
                if is_stopped() || forwarder.is_ended() {
                    return;
                }
                let wants = || {
                    let mut all = once.lock().unwrap_or_else(PoisonError::into_inner).clone();
                    if enabled {
                        all.extend(auto.lock().unwrap_or_else(PoisonError::into_inner).iter().cloned());
                    }
                    all
                };
                let wanted = wants();
                if wanted.is_empty() {
                    if !AutoHandle::park_until_woken_or_stopped(&wake_state) {
                        return;
                    }
                    continue;
                }
                let hidden = ignored.lock().unwrap_or_else(PoisonError::into_inner).clone();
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
                            let stream_ended = || is_stopped() || forwarder.is_ended();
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
                            }
                            let current = forwarder.list();
                            attached_have_been_tried(&local, |id| current.iter().any(|a| a.is_active() && a.busid == id), &mut tried);
                            #[cfg(windows)]
                            if needs_usbipd_probe(&local, &wanted, &hidden, &hushed, busy, &tried, now) {
                                super::offer_usbipd(&mut local);
                                if stream_ended() {
                                    return;
                                }
                            }
                            let due = auto_due(&local, &wanted, &hidden, &hushed, busy, &mut tried, now);
                            // A launch waits for all of them, not only for the one whose turn it is.
                            opening.lock().unwrap_or_else(PoisonError::into_inner).due =
                                Some(due.iter().map(|(device, _)| device.busid.clone()).collect());
                            for (device, route) in due {
                                if stream_ended() {
                                    return;
                                }
                                let key = auto_key(device.vid, device.pid);
                                // The list or a previous open may have taken seconds. Recheck
                                // consent before starting, and allow a later opt-in to retry.
                                if !wants().contains(&key)
                                    || ignored.lock().unwrap_or_else(PoisonError::into_inner).contains(&key)
                                {
                                    tried.remove(&device.busid);
                                    opening.lock().unwrap_or_else(PoisonError::into_inner).is_next(&device.busid);
                                    continue;
                                }
                                let starts = {
                                    let mut opening = opening.lock().unwrap_or_else(PoisonError::into_inner);
                                    opening.is_next(&device.busid);
                                    opening.try_start(&device.busid)
                                };
                                if !starts {
                                    continue;
                                }
                                eprintln!("nightjar: USB {}: attaching {} automatically", device.busid, device.name);
                                let may_ask = prompts.load(std::sync::atomic::Ordering::Acquire);
                                if !attach_tracked(&forwarder, owner, (route, may_ask), &opening, &quiet, &device) {
                                    tried.insert(device.busid, Some(Instant::now() + AUTO_RETRY_COOLDOWN));
                                } else if ignored.lock().unwrap_or_else(PoisonError::into_inner).contains(&key) {
                                    // User hid this model while open/attach was in flight: detach it immediately.
                                    for active in forwarder
                                        .list()
                                        .into_iter()
                                        .filter(|a| a.is_active() && auto_key(a.vid, a.pid) == key)
                                    {
                                        let _ = forwarder.detach(active.request_id);
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            eprintln!("nightjar: USB: {e}");
                            context = None;
                        }
                    }
                }
                let (lock, cv) = &*wake_state;
                let mut guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
                if !guard.stop && !guard.wake {
                    let (g, _) = cv
                        .wait_timeout(guard, AUTO_POLL)
                        .unwrap_or_else(PoisonError::into_inner);
                    guard = g;
                }
                if guard.stop {
                    return;
                }
                guard.wake = false;
            }
        });
        match spawned {
            Ok(_) => self.auto_thread = Some(stop),
            Err(e) => self.error = Some(trf("USB devices can't be attached automatically: {}", &[&e])),
        }
    }
}
