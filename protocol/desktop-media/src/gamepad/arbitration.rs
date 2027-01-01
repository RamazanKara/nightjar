//! Gamepads and USB forwarding ([`crate::usb_arbitration`]): a controller forwarded over USB to
//! the host is closed here, so the host does not get it twice, and reopened as soon as the
//! forwarding stops.

use std::cell::RefCell;
use std::sync::Mutex;

use nightjar_core::input::InputQueue;
use nightjar_core::session::InputHandle;
use sdl3_sys::everything::*;

use super::{Gamepads, NotOpened};
use crate::usb_arbitration::{self, PadIdentity};

/// Snapshot of currently known/attached SDL gamepad `(vid, pid)` pairs for USB arbitration
/// classification on background threads (updated lazily on the main thread when pads change).
static ATTACHED_PAD_IDS: Mutex<Vec<(u16, u16)>> = Mutex::new(Vec::new());

thread_local! {
    static LAST_ATTACHED_PAD_IDS: RefCell<Vec<(u16, u16)>> = const { RefCell::new(Vec::new()) };
}

#[cfg(windows)]
pub(super) struct SuspendedPad {
    key: String,
    usb_id: (u16, u16),
    index: u8,
    sent_as: u8,
    announced: bool,
    refused: bool,
    bt_audio_failed: bool,
    motion_rates: [u16; 2],
    seen: u64,
}

#[cfg(windows)]
impl SuspendedPad {
    pub(super) fn reset_stream_state(&mut self) {
        self.announced = false;
        self.refused = false;
        self.bt_audio_failed = false;
        self.motion_rates = [0, 0];
    }
}

/// Decides which split-screen side owns each resumed pad after a coordinated Windows
/// `SDL_QuitSubSystem(SDL_INIT_GAMEPAD)` / `SDL_InitSubSystem(SDL_INIT_GAMEPAD)` cycle.
///
/// Matches each enumerated `(vid, pid, seen)` against `other_suspended` vs `primary_suspended`
/// (preferring exact `(vid, pid, seen)` before `(vid, pid)` fallback) so every returning pad goes
/// back to the split-screen side that owned it before suspend, while brand-new pads default to
/// `primary`. Returns `true` for pads that belong to `other`, `false` for `primary`.
#[cfg(any(windows, test))]
fn partition_resumed_split_pads(
    resumed: &[(u16, u16, u64)],
    primary_suspended: &[(u16, u16, u64)],
    other_suspended: &[(u16, u16, u64)],
) -> Vec<bool> {
    let mut rem_primary: Vec<(u16, u16, u64)> = primary_suspended.to_vec();
    let mut rem_other: Vec<(u16, u16, u64)> = other_suspended.to_vec();
    let mut assignments: Vec<Option<bool>> = vec![None; resumed.len()];

    // Pass 1: exact `(vid, pid, seen)` matches preserve ownership even when both sides hold
    // identical controller models.
    for (slot, &(vid, pid, seen)) in assignments.iter_mut().zip(resumed) {
        if let Some(pos) = rem_other.iter().position(|&e| e == (vid, pid, seen)) {
            rem_other.remove(pos);
            *slot = Some(true);
        } else if let Some(pos) = rem_primary.iter().position(|&e| e == (vid, pid, seen)) {
            rem_primary.remove(pos);
            *slot = Some(false);
        }
    }

    // Pass 2: fallback by `(vid, pid)` for any remaining suspended pads, else default to primary.
    for (slot, &(vid, pid, _)) in assignments.iter_mut().zip(resumed) {
        if slot.is_some() {
            continue;
        }
        if let Some(pos) = rem_other
            .iter()
            .position(|&(v, p, _)| (v, p) == (vid, pid))
        {
            rem_other.remove(pos);
            *slot = Some(true);
        } else if let Some(pos) = rem_primary
            .iter()
            .position(|&(v, p, _)| (v, p) == (vid, pid))
        {
            rem_primary.remove(pos);
            *slot = Some(false);
        } else {
            *slot = Some(false);
        }
    }

    assignments.into_iter().map(|a| a.unwrap_or(false)).collect()
}

/// Resolves `PadIdentity` for each newly enumerated Windows gamepad after `SDL_InitSubSystem`,
/// preserving pre-suspend `seen` generations from `prior_paused` and `suspended` so `busid == None`
/// fallback arbitration still recognizes controllers that existed before the claim (`#213`).
#[cfg(windows)]
fn resolve_resume_identities(
    enumerated: &[(SDL_JoystickID, u16, u16, Option<String>)],
    prior_paused: &[PadIdentity],
    suspended: &[SuspendedPad],
    generation: u64,
) -> Vec<(SDL_JoystickID, PadIdentity)> {
    let mut unused_paused: Vec<PadIdentity> = prior_paused.to_vec();
    let mut unused_suspended: Vec<(u16, u16, u64)> = suspended
        .iter()
        .map(|sp| (sp.usb_id.0, sp.usb_id.1, sp.seen))
        .collect();
    enumerated
        .iter()
        .map(|(id, vid, pid, busid)| {
            let seen = if let Some(pos) = unused_paused.iter().position(|p| {
                (p.vid, p.pid) == (*vid, *pid)
                    && match (busid, &p.busid) {
                        (Some(a), Some(b)) => a == b,
                        (None, None) => true,
                        _ => false,
                    }
            }) {
                unused_paused.remove(pos).seen
            } else if let Some(pos) = unused_suspended
                .iter()
                .position(|(v, p, _)| (*v, *p) == (*vid, *pid))
            {
                unused_suspended.remove(pos).2
            } else {
                generation
            };
            (
                *id,
                PadIdentity {
                    vid: *vid,
                    pid: *pid,
                    busid: busid.clone(),
                    seen,
                },
            )
        })
        .collect()
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RestoredPadSlot {
    index: u8,
    announced: bool,
    bt_audio_failed: bool,
    motion_rates: [u16; 2],
}

/// Two-pass slot restoration after Windows `SDL_InitSubSystem(SDL_INIT_GAMEPAD)`:
/// matches every returning bystander to its original host slot before placing moved bystanders
/// and newcomers, so a newcomer enumerating first cannot steal a bystander's slot and a slot
/// taken by another driver (e.g. SC26) clears `announced` in multi-controller mode (`#213`).
#[cfg(windows)]
fn assign_restored_slots(
    keys: &[&str],
    suspended: &mut Vec<SuspendedPad>,
    sc26_used: &[u8],
    one_player: bool,
) -> Vec<RestoredPadSlot> {
    let mut claimed = [false; crate::gamepad_types::MAX_PADS];
    for &idx in sc26_used {
        if let Some(slot) = claimed.get_mut(usize::from(idx)) {
            *slot = true;
        }
    }
    let matched: Vec<Option<SuspendedPad>> = keys
        .iter()
        .map(|key| {
            suspended
                .iter()
                .position(|sp| sp.key == *key)
                .map(|pos| suspended.remove(pos))
        })
        .collect();
    let mut placed: Vec<Option<RestoredPadSlot>> = vec![None; keys.len()];
    let mut pending_meta: Vec<(bool, bool, [u16; 2])> = Vec::with_capacity(keys.len());
    for (slot_out, maybe_sp) in placed.iter_mut().zip(&matched) {
        let Some(sp) = maybe_sp else {
            pending_meta.push((false, false, [0, 0]));
            continue;
        };
        let slot_idx = usize::from(sp.index);
        if claimed.get(slot_idx).is_some_and(|taken| !*taken) {
            claimed[slot_idx] = true;
            *slot_out = Some(RestoredPadSlot {
                index: sp.index,
                announced: sp.announced,
                bt_audio_failed: sp.bt_audio_failed,
                motion_rates: if sp.announced {
                    sp.motion_rates
                } else {
                    [0, 0]
                },
            });
            pending_meta.push((false, false, [0, 0]));
        } else {
            // Original slot was taken (e.g., by an SC26 pad); keep `announced = false` unless
            // `one_player` maps every controller to slot 0, so `announce_new` notifies the host.
            let announced = sp.announced && one_player;
            pending_meta.push((
                announced,
                sp.bt_audio_failed,
                if announced { sp.motion_rates } else { [0, 0] },
            ));
        }
    }
    let mut results = Vec::with_capacity(keys.len());
    for (slot_out, (announced, bt_audio_failed, motion_rates)) in
        placed.into_iter().zip(pending_meta)
    {
        if let Some(restored) = slot_out {
            results.push(restored);
        } else {
            let index = claimed
                .iter()
                .position(|taken| !*taken)
                .map(|free| {
                    claimed[free] = true;
                    free as u8
                })
                .unwrap_or(0);
            results.push(RestoredPadSlot {
                index,
                announced,
                bt_audio_failed,
                motion_rates,
            });
        }
    }
    results
}

enum QueueSink<'a> {
    None,
    Direct(&'a mut InputQueue),
    Handle(&'a InputHandle),
}

impl QueueSink<'_> {
    fn with(&mut self, f: impl FnOnce(&mut InputQueue)) {
        match self {
            Self::None => {}
            Self::Direct(queue) => f(queue),
            Self::Handle(handle) => handle.input(f),
        }
    }
}

/// What SDL tells of a gamepad before it is opened: vendor, product and the busid behind its
/// path; `seen`, when it was opened here.
fn pad_identity(id: SDL_JoystickID, seen: u64) -> PadIdentity {
    // SAFETY: SDL queries by instance id on the main thread; the path is copied at once.
    unsafe {
        let path = SDL_GetGamepadPathForID(id);
        let path = (!path.is_null()).then(|| {
            std::ffi::CStr::from_ptr(path)
                .to_string_lossy()
                .into_owned()
        });
        PadIdentity {
            vid: SDL_GetGamepadVendorForID(id),
            pid: SDL_GetGamepadProductForID(id),
            busid: path.as_deref().and_then(usb_arbitration::busid_of_path),
            seen,
        }
    }
}

impl Gamepads {
    /// Records that `id` opened now.
    pub(super) fn note_opened(&mut self, id: SDL_JoystickID) {
        let now = self.arbitration.generation();
        self.opened_at.retain(|(opened, _)| *opened != id);
        self.opened_at.push((id, now));
    }

    pub(super) fn forget_opened(&mut self) {
        self.opened_at.clear();
    }

    /// The open pads with what SDL tells of them.
    fn open_identities(&self) -> Vec<(SDL_JoystickID, PadIdentity)> {
        let seen = |id| {
            self.opened_at
                .iter()
                .find(|(opened, _)| *opened == id)
                .map_or(u64::MAX, |(_, at)| *at)
        };
        self.pads
            .iter()
            .map(|pad| (pad.id, pad_identity(pad.id, seen(pad.id))))
            .collect()
    }

    /// Whether `id`, being added, is a controller forwarded over USB: it is kept paused and
    /// left closed. One paused already keeps when it was opened; a newcomer counts as opened
    /// now, so no claim made before it pauses it on a guess.
    pub(super) fn forwarded_here(&mut self, id: SDL_JoystickID) -> bool {
        let forwarded = self.arbitration.forwarded();
        if forwarded.is_empty() {
            return false;
        }
        let seen = self.paused.iter().find(|(p, _)| *p == id).map_or_else(
            || self.arbitration.generation(),
            |(_, identity)| identity.seen,
        );
        let identity = pad_identity(id, seen);
        let mut open = self.open_identities();
        open.push((id, identity.clone()));
        let paused: Vec<_> = self
            .paused
            .iter()
            .filter(|(p, _)| *p != id)
            .cloned()
            .collect();
        if !usb_arbitration::plan(&open, &paused, &forwarded)
            .pause
            .contains(&id)
        {
            return false;
        }
        eprintln!(
            "nightjar: controller {}: forwarded over USB to the PC; not read here until that stops",
            id.0
        );
        self.paused.retain(|(p, _)| *p != id);
        self.paused.push((id, identity));
        true
    }

    /// Whether `(vid, pid)` matches a gamepad currently known/attached to SDL on this client.
    #[cfg_attr(any(target_os = "ios", target_os = "tvos"), allow(dead_code))]
    pub(crate) fn is_attached_usb_id(vid: u16, pid: u16) -> bool {
        if (vid, pid) == (0, 0) {
            return false;
        }
        ATTACHED_PAD_IDS
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(&(vid, pid))
    }

    fn sync_attached_usb_ids(&self) {
        LAST_ATTACHED_PAD_IDS.with(|cache| {
            let mut last = cache.borrow_mut();
            let count = self.pads.len() + self.paused.len() + {
                #[cfg(windows)]
                {
                    self.suspended_pads.len()
                }
                #[cfg(not(windows))]
                {
                    0
                }
            };
            let matches = last.len() == count && {
                let mut iter = last.iter().copied();
                let pads_ok = self.pads.iter().all(|p| iter.next() == Some(p.usb_id));
                let paused_ok = pads_ok
                    && self
                        .paused
                        .iter()
                        .all(|(_, id)| iter.next() == Some((id.vid, id.pid)));
                #[cfg(windows)]
                let susp_ok = paused_ok
                    && self
                        .suspended_pads
                        .iter()
                        .all(|sp| iter.next() == Some(sp.usb_id));
                #[cfg(not(windows))]
                let susp_ok = paused_ok;
                susp_ok
            };
            if matches {
                return;
            }
            last.clear();
            last.reserve(count);
            for p in &self.pads {
                last.push(p.usb_id);
            }
            for (_, id) in &self.paused {
                last.push((id.vid, id.pid));
            }
            #[cfg(windows)]
            for sp in &self.suspended_pads {
                last.push(sp.usb_id);
            }
            *ATTACHED_PAD_IDS.lock().unwrap_or_else(|p| p.into_inner()) = last.clone();
        });
    }

    /// Whether USB forwarding changed since [`Self::arbitrate`] last ran or an SC26 worker ACK is
    /// still pending: atomic loads only. Calling it each loop tells claims that the gamepads look
    /// ([`usb_arbitration::Registry::watch`]).
    pub fn arbitration_due(&self) -> bool {
        self.sync_attached_usb_ids();
        self.arbitration.watch();
        self.arbitration.generation() != self.arbitrated || self.sc26.has_pending_arbitration()
    }

    /// Pauses the open controllers that are now forwarded over USB and reopens the paused ones
    /// that no longer are. `queue`, during a stream that sends controllers, gets each paused
    /// one's release and removal and the reopened ones' arrival; with `audio` (a stream that
    /// plays controller audio) a reopened controller gets its audio back first, as one plugged
    /// in does. What could not be reopened, for the user.
    pub fn arbitrate(&mut self, queue: Option<&mut InputQueue>, audio: bool) -> Vec<NotOpened> {
        self.arbitrate_inner(queue.map_or(QueueSink::None, QueueSink::Direct), audio)
    }

    /// Same as [`Self::arbitrate`], locking `input` only around queue writes so closing a pad or
    /// joining its Steam Deck IMU worker never runs while the session's `InputQueue` mutex is held.
    pub fn arbitrate_handle(&mut self, input: Option<&InputHandle>, audio: bool) -> Vec<NotOpened> {
        self.arbitrate_inner(input.map_or(QueueSink::None, QueueSink::Handle), audio)
    }

    /// Coordinates USB forwarding arbitration across both Split Screen [`Gamepads`] instances so
    /// Windows `SDL_QuitSubSystem(SDL_INIT_GAMEPAD)` never runs while the other side still holds
    /// open `SDL_Gamepad*` handles, and `SDL_InitSubSystem(SDL_INIT_GAMEPAD)` restores each pad
    /// back to the split-screen side that owned it.
    ///
    /// Returns `(primary_failed, other_failed, resumed_from_suspend)`.
    pub fn arbitrate_split_handle(
        primary: &mut Self,
        primary_input: Option<&InputHandle>,
        primary_audio: bool,
        other: &mut Self,
        other_input: Option<&InputHandle>,
        other_audio: bool,
    ) -> (Vec<NotOpened>, Vec<NotOpened>, bool) {
        #[cfg(not(windows))]
        {
            let primary_failed = if primary.arbitration_due() {
                primary.arbitrate_handle(primary_input, primary_audio)
            } else {
                Vec::new()
            };
            let other_failed = if other.arbitration_due() {
                other.arbitrate_handle(other_input, other_audio)
            } else {
                Vec::new()
            };
            (primary_failed, other_failed, false)
        }
        #[cfg(windows)]
        {
            if !primary.arbitration_due() && !other.arbitration_due() {
                return (Vec::new(), Vec::new(), false);
            }
            let mut primary_sink = primary_input.map_or(QueueSink::None, QueueSink::Handle);
            let mut other_sink = other_input.map_or(QueueSink::None, QueueSink::Handle);
            let generation = primary.arbitration.generation();
            let opening = primary.arbitration.any_opening();
            if opening || primary.sdl_suspended || other.sdl_suspended {
                let mut primary_failed = Vec::new();
                let mut other_failed = Vec::new();
                primary.arbitrated = generation;
                other.arbitrated = generation;
                let forwarded = primary.arbitration.forwarded();
                primary.pause_forwarded_pads(&forwarded, &mut primary_sink);
                other.pause_forwarded_pads(&forwarded, &mut other_sink);

                let mut resumed_from_suspend = false;
                if !opening && (primary.sdl_suspended || other.sdl_suspended) {
                    Self::resume_pair_after_usb_open(
                        primary,
                        &mut primary_sink,
                        primary_audio,
                        &mut primary_failed,
                        other,
                        &mut other_sink,
                        other_audio,
                        &mut other_failed,
                        &forwarded,
                    );
                    resumed_from_suspend = true;
                }

                primary.finish_sc26_arbitration(generation, opening, &mut primary_sink);
                other.finish_sc26_arbitration(generation, opening, &mut other_sink);

                if opening && (!primary.sdl_suspended || !other.sdl_suspended) {
                    Self::suspend_pair_for_usb_open(
                        primary,
                        &mut primary_sink,
                        other,
                        &mut other_sink,
                    );
                }
                if primary.sc26.poll_arbitration_applied() {
                    primary.arbitration.applied(generation);
                }
                if other.sc26.poll_arbitration_applied() {
                    other.arbitration.applied(generation);
                }
                return (primary_failed, other_failed, resumed_from_suspend);
            }
            let primary_failed = if primary.arbitration_due() {
                primary.arbitrate_handle(primary_input, primary_audio)
            } else {
                Vec::new()
            };
            let other_failed = if other.arbitration_due() {
                other.arbitrate_handle(other_input, other_audio)
            } else {
                Vec::new()
            };
            (primary_failed, other_failed, false)
        }
    }

    #[cfg(windows)]
    fn pause_forwarded_pads(
        &mut self,
        forwarded: &[usb_arbitration::Forwarded],
        sink: &mut QueueSink<'_>,
    ) {
        let open = self.open_identities();
        let plan = usb_arbitration::plan(&open, &self.paused, forwarded);
        for id in plan.pause {
            let Some((_, identity)) = open.iter().find(|(p, _)| *p == id).cloned() else {
                continue;
            };
            eprintln!(
                "nightjar: controller {}: forwarded over USB to the PC; paused here",
                id.0
            );
            sink.with(|q| self.release_mouse(id, q));
            let slot = self.removed(id);
            if let Some(slot) = slot {
                sink.with(|q| self.send_removed(slot, q));
            }
            self.paused.push((id, identity));
        }
    }

    #[cfg(windows)]
    fn finish_sc26_arbitration(
        &mut self,
        _generation: u64,
        opening: bool,
        sink: &mut QueueSink<'_>,
    ) {
        let sdl_used: Vec<u8> = self.pads.iter().map(|p| p.index).collect();
        let one_player = self.one_player;
        let limit = self.controller_limit();
        let (sc26_cancelled, sc26_removed) =
            if self.sc26_disabled && self.sc26.is_empty() && !self.sc26.has_worker() {
                (Vec::new(), Vec::new())
            } else {
                let res = self
                    .sc26
                    .arbitrate_hid(&self.arbitration, &sdl_used, one_player, limit);
                if !opening && !self.sc26_disabled {
                    self.sc26.probe_needed();
                }
                res
            };
        self.assign_slots();
        if !sc26_cancelled.is_empty()
            || !sc26_removed.is_empty()
            || (!opening && self.has_unannounced())
        {
            sink.with(|q| {
                for (slot, ev) in &sc26_cancelled {
                    let _ = q.send_controller_touch(
                        *slot,
                        ev.event,
                        ev.touchpad,
                        ev.pointer_id,
                        0.0,
                        0.0,
                        0.0,
                    );
                }
                for &slot in &sc26_removed {
                    self.send_removed(slot, q);
                }
                if !opening && self.has_unannounced() {
                    self.announce_new(q);
                }
            });
        }
    }

    fn arbitrate_inner(&mut self, mut sink: QueueSink<'_>, audio: bool) -> Vec<NotOpened> {
        let generation = self.arbitration.generation();
        if generation == self.arbitrated {
            if self.sc26.poll_arbitration_applied() {
                self.arbitration.applied(generation);
            }
            return Vec::new();
        }
        self.arbitrated = generation;
        let forwarded = self.arbitration.forwarded();
        let open = self.open_identities();
        let plan = usb_arbitration::plan(&open, &self.paused, &forwarded);
        for id in plan.pause {
            let Some((_, identity)) = open.iter().find(|(p, _)| *p == id).cloned() else {
                continue;
            };
            eprintln!(
                "nightjar: controller {}: forwarded over USB to the PC; paused here",
                id.0
            );
            sink.with(|q| self.release_mouse(id, q));
            let slot = self.removed(id);
            if let Some(slot) = slot {
                sink.with(|q| self.send_removed(slot, q));
            }
            self.paused.push((id, identity));
        }
        let mut failed = Vec::new();
        let opening = cfg!(windows) && self.arbitration.any_opening();

        if !opening {
            #[cfg(windows)]
            let resumed = if self.sdl_suspended {
                self.resume_after_usb_open(&forwarded, &mut sink, audio, &mut failed);
                false
            } else {
                self.resume_paused_pads(&plan.resume, &mut failed)
            };
            #[cfg(not(windows))]
            let resumed = self.resume_paused_pads(&plan.resume, &mut failed);
            // Pausing dropped its USB audio (`removed`): it comes back before the arrival goes.
            if resumed && audio {
                self.auto_audio();
            }
        }

        let sdl_used: Vec<u8> = self.pads.iter().map(|p| p.index).collect();
        let one_player = self.one_player;
        let limit = self.controller_limit();
        // Close yielded SC26 handles and rescan resumed ones completely outside InputQueue locks.
        // Keep arbitrating whenever the background SC26 worker is alive (even if `sc26_disabled`
        // was just toggled or `Opened` events have not been drained yet) so `Registry::applied`
        // never races with handles still open on `nightjar-sc26`.
        let (sc26_cancelled, sc26_removed) =
            if self.sc26_disabled && self.sc26.is_empty() && !self.sc26.has_worker() {
                (Vec::new(), Vec::new())
            } else {
                let res = self
                    .sc26
                    .arbitrate_hid(&self.arbitration, &sdl_used, one_player, limit);
                if !opening && !self.sc26_disabled {
                    self.sc26.probe_needed();
                }
                res
            };
        self.assign_slots();
        if !sc26_cancelled.is_empty()
            || !sc26_removed.is_empty()
            || (!opening && self.has_unannounced())
        {
            sink.with(|q| {
                for (slot, ev) in &sc26_cancelled {
                    let _ = q.send_controller_touch(
                        *slot,
                        ev.event,
                        ev.touchpad,
                        ev.pointer_id,
                        0.0,
                        0.0,
                        0.0,
                    );
                }
                for &slot in &sc26_removed {
                    self.send_removed(slot, q);
                }
                if !opening && self.has_unannounced() {
                    self.announce_new(q);
                }
            });
        }
        #[cfg(windows)]
        if opening && !self.sdl_suspended {
            self.suspend_for_usb_open(&mut sink);
        }
        if self.sc26.poll_arbitration_applied() {
            self.arbitration.applied(generation);
        }
        failed
    }

    fn resume_paused_pads(
        &mut self,
        resume: &[SDL_JoystickID],
        failed: &mut Vec<NotOpened>,
    ) -> bool {
        let mut resumed = false;
        for &id in resume {
            self.paused.retain(|(p, _)| *p != id);
            // SAFETY: an SDL query by instance id. One unplugged meanwhile has nothing to reopen.
            if !unsafe { SDL_IsGamepad(id) } {
                continue;
            }
            eprintln!(
                "nightjar: controller {}: no longer forwarded over USB; reading it here again",
                id.0
            );
            resumed = true;
            if let Err(why) = self.added(id) {
                failed.push(why);
            }
        }
        resumed
    }

    /// Closes every open `SDL_Gamepad*` handle in `self.pads` and records its pre-suspend metadata
    /// without calling `SDL_QuitSubSystem(SDL_INIT_GAMEPAD)` yet. Callers must hold
    /// `begin_gamepad_subsystem_suspend()` and quit `SDL_INIT_GAMEPAD` only after every live
    /// `Gamepads` instance has drained its handles.
    #[cfg(windows)]
    fn drain_handles_for_usb_open(&mut self, sink: &mut QueueSink<'_>) {
        let forced_ctype = self.forced_ctype;
        for mut pad in self.pads.drain(..) {
            let neutral_slot = (pad.announced && !pad.refused).then_some(pad.sent_as);
            sink.with(|q| {
                pad.mouse.release(q);
                pad.touchpad.release(q);
                pad.cancel_touchpad_contacts_for(forced_ctype, q);
                if let Some(slot) = neutral_slot {
                    let _ = q.send_controller(u16::from(slot), 0, 0, 0, 0, (0, 0), (0, 0));
                }
            });
            if let Some(audio) = &pad.audio {
                audio.reset(pad.handle);
            }
            drop(pad.audio);
            pad.bt_audio = None;
            pad.deck_imu = None;
            let bt_audio_failed = self.bt_audio_failed.contains(&pad.id);
            let seen = self
                .opened_at
                .iter()
                .find(|(opened, _)| *opened == pad.id)
                .map_or(u64::MAX, |(_, at)| *at);
            let motion_rates = [pad.motion_rates[0].get(), pad.motion_rates[1].get()];
            // SAFETY: `pad.handle` is an open gamepad owned by `Pad`, and `SDL_INIT_GAMEPAD` is
            // still initialized until every live `Gamepads` instance finishes draining.
            unsafe { SDL_CloseGamepad(pad.handle) };
            self.suspended_pads.push(SuspendedPad {
                key: pad.key,
                usb_id: pad.usb_id,
                index: pad.index,
                sent_as: pad.sent_as,
                announced: pad.announced,
                refused: pad.refused,
                bt_audio_failed,
                motion_rates,
                seen,
            });
        }
        self.bt_audio_failed.clear();
        self.opened_at.clear();
        self.local_outputs.clear();
        self.output_checks = Default::default();
        self.sdl_suspended = true;
    }

    /// Windows SDL3 HIDAPI/DirectInput backends can hold HID collections and calibration keys
    /// open even after `SDL_CloseGamepad` (and when Controllers is off), causing `usbipd-win`
    /// to fail with `ST_DEV_BUSY` (`#213`). Tearing down `SDL_INIT_GAMEPAD` while `opening`
    /// releases every handle cleanly without sending spurious disconnects for bystander pads.
    #[cfg(windows)]
    fn suspend_for_usb_open(&mut self, sink: &mut QueueSink<'_>) {
        // SAFETY: SDL subsystem state check on the main thread.
        if unsafe { SDL_WasInit(SDL_INIT_GAMEPAD).0 == 0 } {
            return;
        }
        // Guarantee `DirectMotion`'s `nightjar-controllers` thread has exited
        // `SDL_UpdateJoysticks()` and cannot re-enter while `SDL_INIT_GAMEPAD` is torn down.
        crate::stream::direct_motion::begin_gamepad_subsystem_suspend();
        self.drain_handles_for_usb_open(sink);
        // SAFETY: quitting `SDL_INIT_GAMEPAD` on the main thread after closing every `SDL_Gamepad`
        // handle releases SDL's Windows HIDAPI/DirectInput backends cleanly.
        unsafe {
            SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
        }
        crate::stream::direct_motion::flush_gamepad_events();
    }

    #[cfg(windows)]
    fn suspend_pair_for_usb_open(
        primary: &mut Self,
        primary_sink: &mut QueueSink<'_>,
        other: &mut Self,
        other_sink: &mut QueueSink<'_>,
    ) {
        // SAFETY: SDL subsystem state check on the main thread.
        if unsafe { SDL_WasInit(SDL_INIT_GAMEPAD).0 == 0 } {
            primary.sdl_suspended = true;
            other.sdl_suspended = true;
            return;
        }
        crate::stream::direct_motion::begin_gamepad_subsystem_suspend();
        primary.drain_handles_for_usb_open(primary_sink);
        other.drain_handles_for_usb_open(other_sink);
        // SAFETY: every open `SDL_Gamepad*` across both Split Screen instances was closed above.
        unsafe {
            SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
        }
        crate::stream::direct_motion::flush_gamepad_events();
    }

    #[cfg(windows)]
    fn finish_restored_pads(&mut self, sink: &mut QueueSink<'_>, audio: bool) {
        let sc26_used: Vec<u8> = self.sc26.used_indices().collect();
        let keys: Vec<&str> = self.pads.iter().map(|p| p.key.as_str()).collect();
        let restored =
            assign_restored_slots(&keys, &mut self.suspended_pads, &sc26_used, self.one_player);
        let mut restore_motion: Vec<(SDL_JoystickID, [u16; 2])> = Vec::new();
        for (pad, slot) in self.pads.iter_mut().zip(restored) {
            pad.index = slot.index;
            pad.announced = slot.announced;
            if slot.bt_audio_failed && !self.bt_audio_failed.contains(&pad.id) {
                self.bt_audio_failed.push(pad.id);
            }
            if slot.motion_rates != [0, 0] {
                restore_motion.push((pad.id, slot.motion_rates));
            }
        }
        self.assign_slots();

        // Re-enable SDL gyro/accel sensors on restored bystander pads whose host never re-sends
        // `set_motion` because `announced` stayed true.
        if self.motion {
            for (id, rates) in restore_motion {
                let Some(pad) = self.pads.iter().find(|p| p.id == id) else {
                    continue;
                };
                if pad.refused || !pad.exposes_motion_for(self.forced_ctype) {
                    continue;
                }
                for (slot, sensor, rate) in [
                    (0usize, SDL_SENSOR_ACCEL, rates[0]),
                    (1usize, SDL_SENSOR_GYRO, rates[1]),
                ] {
                    if rate == 0 {
                        continue;
                    }
                    // SAFETY: `pad.handle` is an open gamepad owned by `Pad`.
                    unsafe {
                        if SDL_GamepadHasSensor(pad.handle, sensor) {
                            if SDL_SetGamepadSensorEnabled(pad.handle, sensor, true) {
                                pad.motion_rates[slot].set(rate);
                            } else {
                                eprintln!(
                                    "nightjar: gamepad {} ({}) sensor re-enable ({rate} Hz) failed: {}",
                                    pad.sent_as,
                                    pad.name,
                                    crate::sdl::error()
                                );
                            }
                        }
                    }
                }
            }
        }

        let active = self.active_mask();
        for sp in std::mem::take(&mut self.suspended_pads) {
            let slot_bit = 1u16.checked_shl(u32::from(sp.sent_as)).unwrap_or(0);
            if sp.announced && !sp.refused && (active & slot_bit) == 0 {
                sink.with(|q| self.send_removed(sp.sent_as, q));
            }
        }
        if audio {
            self.auto_audio();
        }
    }

    #[cfg(windows)]
    #[allow(clippy::too_many_arguments)]
    fn resume_pair_after_usb_open(
        primary: &mut Self,
        primary_sink: &mut QueueSink<'_>,
        primary_audio: bool,
        primary_failed: &mut Vec<NotOpened>,
        other: &mut Self,
        other_sink: &mut QueueSink<'_>,
        other_audio: bool,
        other_failed: &mut Vec<NotOpened>,
        forwarded: &[usb_arbitration::Forwarded],
    ) {
        crate::stream::direct_motion::begin_gamepad_subsystem_suspend();
        let _resume_poller = crate::stream::direct_motion::ResumeGamepadPollerGuard;
        primary.sdl_suspended = false;
        other.sdl_suspended = false;

        let primary_prior_paused: Vec<PadIdentity> =
            primary.paused.drain(..).map(|(_, id)| id).collect();
        let other_prior_paused: Vec<PadIdentity> =
            other.paused.drain(..).map(|(_, id)| id).collect();
        let mut combined_paused =
            Vec::with_capacity(primary_prior_paused.len() + other_prior_paused.len());
        combined_paused.extend(primary_prior_paused.iter().cloned());
        combined_paused.extend(other_prior_paused.iter().cloned());

        let primary_suspended_ids: Vec<(u16, u16, u64)> = primary
            .suspended_pads
            .iter()
            .map(|sp| (sp.usb_id.0, sp.usb_id.1, sp.seen))
            .collect();
        let other_suspended_ids: Vec<(u16, u16, u64)> = other
            .suspended_pads
            .iter()
            .map(|sp| (sp.usb_id.0, sp.usb_id.1, sp.seen))
            .collect();
        let primary_paused_ids: Vec<(u16, u16, u64)> = primary_prior_paused
            .iter()
            .map(|id| (id.vid, id.pid, id.seen))
            .collect();
        let other_paused_ids: Vec<(u16, u16, u64)> = other_prior_paused
            .iter()
            .map(|id| (id.vid, id.pid, id.seen))
            .collect();

        // SAFETY: re-initializing `SDL_INIT_GAMEPAD` once on the main thread after `open` /
        // `open_usbipd` has finished lets SDL re-enumerate local non-forwarded gamepads.
        let ids: Vec<SDL_JoystickID> = unsafe {
            if !SDL_InitSubSystem(SDL_INIT_GAMEPAD) {
                eprintln!(
                    "nightjar: SDL gamepad re-init failed: {}",
                    crate::sdl::error()
                );
                return;
            }
            SDL_PumpEvents();
            let mut count = 0i32;
            let list = SDL_GetGamepads(&mut count);
            if list.is_null() {
                Vec::new()
            } else {
                let slice = std::slice::from_raw_parts(list, count.max(0) as usize).to_vec();
                SDL_free(list.cast());
                slice
            }
        };

        let direct_allowed = primary.sc26_direct_allowed();
        let enumerated: Vec<(SDL_JoystickID, u16, u16, Option<String>)> = ids
            .into_iter()
            .filter(|&id| !(primary.skip_output(id) && other.skip_output(id)))
            .filter_map(|id| {
                // SAFETY: read-only SDL query by live joystick instance id.
                let (vid, pid) = unsafe {
                    (
                        SDL_GetGamepadVendorForID(id),
                        SDL_GetGamepadProductForID(id),
                    )
                };
                if nightjar_policy::sc26_hid::is_sc26(vid, pid) && direct_allowed {
                    return None;
                }
                let raw = pad_identity(id, 0);
                Some((id, raw.vid, raw.pid, raw.busid))
            })
            .collect();

        let mut combined_suspended: Vec<(u16, u16, u64)> =
            Vec::with_capacity(primary_suspended_ids.len() + other_suspended_ids.len());
        combined_suspended.extend_from_slice(&primary_suspended_ids);
        combined_suspended.extend_from_slice(&other_suspended_ids);
        let resolved: Vec<(SDL_JoystickID, PadIdentity)> = {
            let mut unused_paused = combined_paused;
            let mut unused_suspended = combined_suspended;
            let generation = primary.arbitration.generation();
            enumerated
                .iter()
                .map(|(id, vid, pid, busid)| {
                    let seen = if let Some(pos) = unused_paused.iter().position(|p| {
                        (p.vid, p.pid) == (*vid, *pid)
                            && match (busid, &p.busid) {
                                (Some(a), Some(b)) => a == b,
                                (None, None) => true,
                                _ => false,
                            }
                    }) {
                        unused_paused.remove(pos).seen
                    } else if let Some(pos) = unused_suspended
                        .iter()
                        .position(|(v, p, _)| (*v, *p) == (*vid, *pid))
                    {
                        unused_suspended.remove(pos).2
                    } else {
                        generation
                    };
                    (
                        *id,
                        PadIdentity {
                            vid: *vid,
                            pid: *pid,
                            busid: busid.clone(),
                            seen,
                        },
                    )
                })
                .collect()
        };

        let identities: Vec<PadIdentity> = resolved.iter().map(|(_, id)| id.clone()).collect();
        let pause_flags = usb_arbitration::paused(&identities, forwarded);

        let mut paused_entries: Vec<(SDL_JoystickID, PadIdentity)> = Vec::new();
        let mut active_entries: Vec<(SDL_JoystickID, PadIdentity)> = Vec::new();
        for (entry, should_pause) in resolved.into_iter().zip(pause_flags) {
            if should_pause {
                paused_entries.push(entry);
            } else {
                active_entries.push(entry);
            }
        }

        let paused_keys: Vec<(u16, u16, u64)> = paused_entries
            .iter()
            .map(|(_, id)| (id.vid, id.pid, id.seen))
            .collect();
        let paused_to_other =
            partition_resumed_split_pads(&paused_keys, &primary_paused_ids, &other_paused_ids);
        for ((id, identity), to_other) in paused_entries.into_iter().zip(paused_to_other) {
            eprintln!(
                "nightjar: controller {}: forwarded over USB to the PC; not read here until that stops",
                id.0
            );
            if to_other {
                other.paused.push((id, identity));
            } else {
                primary.paused.push((id, identity));
            }
        }

        let active_keys: Vec<(u16, u16, u64)> = active_entries
            .iter()
            .map(|(_, id)| (id.vid, id.pid, id.seen))
            .collect();
        let active_to_other = partition_resumed_split_pads(
            &active_keys,
            &primary_suspended_ids,
            &other_suspended_ids,
        );
        let mut primary_seen: Vec<(SDL_JoystickID, u64)> = Vec::new();
        let mut other_seen: Vec<(SDL_JoystickID, u64)> = Vec::new();
        for ((id, identity), to_other) in active_entries.into_iter().zip(active_to_other) {
            let (target, failed, seen_list) = if to_other {
                (&mut *other, &mut *other_failed, &mut other_seen)
            } else {
                (&mut *primary, &mut *primary_failed, &mut primary_seen)
            };
            let before = target.pads.len();
            if let Err(why) = target.added(id) {
                failed.push(why);
                continue;
            }
            if target.pads.len() > before {
                seen_list.push((id, identity.seen));
            }
        }
        for (id, seen) in primary_seen {
            primary.opened_at.retain(|(opened, _)| *opened != id);
            primary.opened_at.push((id, seen));
        }
        for (id, seen) in other_seen {
            other.opened_at.retain(|(opened, _)| *opened != id);
            other.opened_at.push((id, seen));
        }

        primary.finish_restored_pads(primary_sink, primary_audio);
        other.finish_restored_pads(other_sink, other_audio);
        crate::stream::direct_motion::flush_gamepad_events();
    }

    #[cfg(windows)]
    fn resume_after_usb_open(
        &mut self,
        forwarded: &[usb_arbitration::Forwarded],
        sink: &mut QueueSink<'_>,
        audio: bool,
        failed: &mut Vec<NotOpened>,
    ) {
        // Keep `nightjar-controllers` out of `SDL_UpdateJoysticks()` across `SDL_InitSubSystem`,
        // initial enumeration, and event flush; the guard resumes polling on any return path.
        crate::stream::direct_motion::begin_gamepad_subsystem_suspend();
        let _resume_poller = crate::stream::direct_motion::ResumeGamepadPollerGuard;
        self.sdl_suspended = false;
        // `SDL_QuitSubSystem` invalidated every prior `SDL_JoystickID`; keep only their
        // `(vid, pid, busid, seen)` metadata to feed fallback arbitration for freshly issued IDs.
        let prior_paused: Vec<PadIdentity> = self.paused.drain(..).map(|(_, id)| id).collect();

        // SAFETY: re-initializing `SDL_INIT_GAMEPAD` on the main thread after `open` / `open_usbipd`
        // has finished lets SDL re-enumerate only local non-forwarded gamepads.
        let ids: Vec<SDL_JoystickID> = unsafe {
            if !SDL_InitSubSystem(SDL_INIT_GAMEPAD) {
                eprintln!(
                    "nightjar: SDL gamepad re-init failed: {}",
                    crate::sdl::error()
                );
                return;
            }
            SDL_PumpEvents();
            let mut count = 0i32;
            let list = SDL_GetGamepads(&mut count);
            if list.is_null() {
                Vec::new()
            } else {
                let slice = std::slice::from_raw_parts(list, count.max(0) as usize).to_vec();
                SDL_free(list.cast());
                slice
            }
        };

        let direct_allowed = self.sc26_direct_allowed();
        let enumerated: Vec<(SDL_JoystickID, u16, u16, Option<String>)> = ids
            .into_iter()
            .filter(|&id| !self.skip_output(id))
            .filter_map(|id| {
                // SAFETY: read-only SDL query by live joystick instance id.
                let (vid, pid) = unsafe {
                    (
                        SDL_GetGamepadVendorForID(id),
                        SDL_GetGamepadProductForID(id),
                    )
                };
                if nightjar_policy::sc26_hid::is_sc26(vid, pid) && direct_allowed {
                    return None;
                }
                let raw = pad_identity(id, 0);
                Some((id, raw.vid, raw.pid, raw.busid))
            })
            .collect();
        let resolved = resolve_resume_identities(
            &enumerated,
            &prior_paused,
            &self.suspended_pads,
            self.arbitration.generation(),
        );
        let identities: Vec<PadIdentity> = resolved.iter().map(|(_, id)| id.clone()).collect();
        let pause_flags = usb_arbitration::paused(&identities, forwarded);

        let mut added_seen: Vec<(SDL_JoystickID, u64)> = Vec::new();
        for ((id, identity), should_pause) in resolved.into_iter().zip(pause_flags) {
            if should_pause {
                eprintln!(
                    "nightjar: controller {}: forwarded over USB to the PC; not read here until that stops",
                    id.0
                );
                self.paused.push((id, identity));
                continue;
            }
            let before = self.pads.len();
            if let Err(why) = self.added(id) {
                failed.push(why);
                continue;
            }
            if self.pads.len() > before {
                added_seen.push((id, identity.seen));
            }
        }
        for (id, seen) in added_seen {
            self.opened_at.retain(|(opened, _)| *opened != id);
            self.opened_at.push((id, seen));
        }
        self.finish_restored_pads(sink, audio);
        // Drain initial enumeration events already processed synchronously above and reset
        // `DirectMotion`'s queued-pad count so discarded events never leak `queued`.
        crate::stream::direct_motion::flush_gamepad_events();
    }

    /// The controllers paused while forwarded over USB.
    pub fn paused_count(&self) -> usize {
        self.paused.len() + self.sc26.paused_count()
    }
}

#[cfg(test)]
mod tests;
