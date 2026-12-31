//! Direct input that survives packet loss: every direct-UDP datagram repeats everything the
//! host has not confirmed, so a lost one costs nothing once the next arrives.
//!
//! Input is two kinds of thing. A *transition* must arrive exactly once and in order: a button,
//! a key, a click, a stick back in the middle, a controller's arrival. A *state* is only worth
//! its newest value: a held stick, a pointer position, a finger on a touchpad.
//!
//! - Each transition gets the next number of its ENet channel. It travels over ENet as before,
//!   reliable and ordered, now in a [`INPUT_REPEAT_MESSAGE_TYPE`] message with its number, and
//!   also in a log at the front of every direct datagram until the host confirms it. The message
//!   leaves alone and the first datagram [`FIRST_COPY_MS`] later: Wi-Fi can hold two packets sent
//!   together back for some milliseconds, and the press with them.
//! - Each state carries how many transitions of its channel came before it. The host applies it
//!   only after exactly those, so an old state never undoes a release and a new one never
//!   overtakes a press. A repeated report is applied once: it names itself by a small count.
//! - Relative mouse motion travels as a running total. A lost datagram loses no motion, and a
//!   click carries the total at its time.
//!
//! [`Sender`] and [`Receiver`] are the two ends, without sockets, crypto or clocks. The host
//! confirms with one number, the highest datagram it applied completely: a datagram carries all
//! that is unconfirmed, so it stands for all before it.
//!
//! # Direct datagram
//!
//! The plaintext of a [`crate::direct_input`] datagram with
//! [`FLAG_REPEAT`](crate::direct_input::FLAG_REPEAT): `log: u8`, the number of transitions,
//! then that many entries, then states up to the end. An entry, little-endian:
//!
//! | Off | Len | Field |
//! |---|---|---|
//! | 0 | 1 | bytes after this one |
//! | 1 | 1 | channel, below [`CHANNELS`] |
//! | 2 | 4 | a transition's number (from 1), or the transitions before a state |
//! | 6 | 1 | bit 0 ([`FLAG_TOTAL`]): the mouse total is next; bits 1 to 7: a state's report, counted from 1 to 127 and again, 0 for transitions and one-shot states |
//! | 7 | 8 | with the flag: relative mouse total, x and y as wrapping i32 |
//! | .. | N | the `NV_INPUT_*` packet; empty only for a state that is the total alone |
//!
//! # Control message `0x5554`
//!
//! `version: u8 = 1`, `kind: u8`. Kind 1 (client to host, reliable, on the transition's own
//! channel) is one entry. Kind 2 (host to client, unreliable) is two reserved bytes and the
//! confirmed datagram's `seq: u32`. Trailing bytes are ignored.
//!
//! A host names it in serverinfo ([`SERVERINFO_FIELD`]) and lists the message in
//! `a=x-rl-control` for a launch that asked ([`LAUNCH_PARAMETER`]). A client uses it only then,
//! and only with direct input. Every other pair keeps [`crate::direct_input`] and plain `0x0206`
//! messages.

use alloc::collections::VecDeque;
use alloc::vec::Vec;

use crate::direct_input::{MAX_PAYLOAD_BYTES, StreamKey};

/// Control message type (`client/protocol/core/src/ids.rs`), both ways.
pub const INPUT_REPEAT_MESSAGE_TYPE: u16 = 0x5554;
/// Version of the control message.
pub const VERSION: u8 = 1;
/// Serverinfo element of a host that takes it.
pub const SERVERINFO_FIELD: &str = "InputRepeatVersion";
/// Its value.
pub const SERVERINFO_VERSION: u8 = 1;
/// The `/launch` and `/resume` parameter that asks for it (`rlInputRepeat=1`). Only such a
/// stream's DESCRIBE lists the message.
pub const LAUNCH_PARAMETER: &str = "rlInputRepeat";
/// ENet channels input travels on; one counter each.
pub const CHANNELS: usize = 0x30;
/// The mouse's channel: its entries carry the relative total.
pub const MOUSE_CHANNEL: u8 = 0x03;
/// The entry carries the relative mouse total.
pub const FLAG_TOTAL: u8 = 1 << 0;
/// From here a trigger counts as pulled, which is a transition like a button's.
pub const TRIGGER_PULLED: u8 = 128;
/// Below this it counts as let go. In between it stays what it was: one held near half pull
/// jitters by a step or two, and must not be pulled and let go all the time.
pub const TRIGGER_LET_GO: u8 = 96;
/// How long after a transition's message its first two copies follow, each after the one before.
/// A Retroid's Wi-Fi brought a message alone in 2 ms and one with a datagram right behind it in 6.
pub const FIRST_COPY_MS: u32 = 2;
/// The longest packet the log repeats; a longer transition travels over ENet alone.
pub const MAX_LOGGED_BYTES: usize = 48;
/// The longest packet a message can carry.
pub const MAX_EVENT_BYTES: usize = u8::MAX as usize - (ENTRY_BYTES - 1) - TOTAL_BYTES;
/// Unconfirmed transitions kept for repeating. Past them ENet alone delivers.
pub const LOG_ENTRIES: usize = 64;
/// The log's share of a datagram: 12 controller states or 24 keys. The rest is for states.
pub const LOG_BYTES: usize = 512;

/// An entry without total and packet.
const ENTRY_BYTES: usize = 7;
const TOTAL_BYTES: usize = 8;
const MAX_LOGGED_ENTRY: usize = ENTRY_BYTES + TOTAL_BYTES + MAX_LOGGED_BYTES;
const KIND_EVENT: u8 = 1;
const KIND_CONFIRMED: u8 = 2;
/// Length of a confirmation.
pub const CONFIRMED_BYTES: usize = 8;
/// Relative moves one entry may turn into. A total further ahead is not a hand's.
const MAX_MOVES: usize = 8;

/// Why a datagram or message was refused; nothing of it was applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// Cut short, or an entry's length does not hold its fields.
    Length,
    Version,
    Kind,
    /// A channel input does not use, a transition with number 0 or a report, or no packet where
    /// one belongs.
    Entry,
}

/// One transition or state as it is on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry<'a> {
    channel: u8,
    number: u32,
    /// Which report a state is, 1 to 127: the same in every repeat of it. 0 for a transition, a
    /// sensor reading, an optional controller refresh or the mouse total alone.
    report: u8,
    total: Option<(i32, i32)>,
    packet: &'a [u8],
}

impl<'a> Entry<'a> {
    fn wire_len(&self) -> usize {
        ENTRY_BYTES + self.total.map_or(0, |_| TOTAL_BYTES) + self.packet.len()
    }

    /// Appends the entry. The packet is at most [`MAX_EVENT_BYTES`].
    fn append(&self, out: &mut Vec<u8>) {
        out.push((self.wire_len() - 1) as u8);
        out.push(self.channel);
        out.extend_from_slice(&self.number.to_le_bytes());
        let total = if self.total.is_some() { FLAG_TOTAL } else { 0 };
        out.push(total | (self.report << 1));
        if let Some((x, y)) = self.total {
            out.extend_from_slice(&x.to_le_bytes());
            out.extend_from_slice(&y.to_le_bytes());
        }
        out.extend_from_slice(self.packet);
    }

    /// Takes the next entry off `bytes`.
    fn take(bytes: &mut &'a [u8]) -> Result<Self, DecodeError> {
        let (&len, rest) = bytes.split_first().ok_or(DecodeError::Length)?;
        let (entry, rest) = rest
            .split_at_checked(usize::from(len))
            .ok_or(DecodeError::Length)?;
        let (fields, mut packet) = entry
            .split_at_checked(ENTRY_BYTES - 1)
            .ok_or(DecodeError::Length)?;
        let channel = fields[0];
        let number = u32::from_le_bytes([fields[1], fields[2], fields[3], fields[4]]);
        let flags = fields[5];
        if usize::from(channel) >= CHANNELS {
            return Err(DecodeError::Entry);
        }
        let total = if flags & FLAG_TOTAL != 0 {
            let (total, after) = packet
                .split_at_checked(TOTAL_BYTES)
                .ok_or(DecodeError::Length)?;
            packet = after;
            Some((
                i32::from_le_bytes([total[0], total[1], total[2], total[3]]),
                i32::from_le_bytes([total[4], total[5], total[6], total[7]]),
            ))
        } else {
            None
        };
        *bytes = rest;
        Ok(Self {
            channel,
            number,
            report: flags >> 1,
            total,
            packet,
        })
    }

    fn transition(self) -> Result<Self, DecodeError> {
        if self.number == 0 || self.report != 0 || self.packet.is_empty() {
            return Err(DecodeError::Entry);
        }
        Ok(self)
    }

    fn state(self) -> Result<Self, DecodeError> {
        if self.packet.is_empty() && self.total.is_none() {
            return Err(DecodeError::Entry);
        }
        Ok(self)
    }
}

/// Whether a launch's [`LAUNCH_PARAMETER`] asks for numbered input.
pub fn requested(value: Option<&str>) -> bool {
    value.is_some_and(|value| value.trim() == "1")
}

/// Whether a trigger at `value` counts as pulled, when it did or did not `before`.
pub const fn trigger_pulled(value: u8, before: bool) -> bool {
    value
        >= if before {
            TRIGGER_LET_GO
        } else {
            TRIGGER_PULLED
        }
}

/// Encodes the host's confirmation of the datagram `seq`.
pub fn encode_confirmed(seq: u32) -> [u8; CONFIRMED_BYTES] {
    let mut out = [VERSION, KIND_CONFIRMED, 0, 0, 0, 0, 0, 0];
    out[4..].copy_from_slice(&seq.to_le_bytes());
    out
}

/// The datagram a confirmation names.
pub fn decode_confirmed(payload: &[u8]) -> Result<u32, DecodeError> {
    let bytes = payload.get(..CONFIRMED_BYTES).ok_or(DecodeError::Length)?;
    if bytes[0] != VERSION {
        return Err(DecodeError::Version);
    }
    if bytes[1] != KIND_CONFIRMED {
        return Err(DecodeError::Kind);
    }
    Ok(u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]))
}

/// How long a client waits before it repeats what is unconfirmed, after `repeats` datagrams
/// without anything new: 4 ms for transitions and 8 ms for states alone, which the next stick
/// report usually repeats sooner, then longer while the host stays silent.
pub const fn repeat_after_ms(repeats: u32, transitions: bool) -> u32 {
    match repeats {
        0..=5 if transitions => 4,
        0..=8 => 8,
        9..=12 => 16,
        13..=24 => 32,
        _ => 100,
    }
}

/// A transition in the log.
#[derive(Clone, Copy)]
struct Logged {
    bytes: [u8; MAX_LOGGED_ENTRY],
    len: u8,
    /// The first datagram that carried it, and every one since did; 0 for none.
    since: u32,
}

impl Logged {
    /// Its `NV_INPUT_*` packet.
    fn packet_mut(&mut self) -> &mut [u8] {
        let total = if self.bytes[ENTRY_BYTES - 1] & FLAG_TOTAL != 0 {
            TOTAL_BYTES
        } else {
            0
        };
        &mut self.bytes[ENTRY_BYTES + total..usize::from(self.len)]
    }
}

/// The newest value of one state the host has not confirmed.
struct State {
    key: StreamKey,
    channel: u8,
    number: u32,
    report: u8,
    packet: [u8; MAX_LOGGED_BYTES],
    len: u8,
    since: u32,
    /// Sent once and not repeated: a sensor's next reading replaces it anyway.
    once: bool,
}

impl State {
    fn entry(&self) -> Entry<'_> {
        Entry {
            channel: self.channel,
            number: self.number,
            report: self.report,
            total: None,
            packet: &self.packet[..usize::from(self.len)],
        }
    }
}

/// Whether the transition `packet` leaves nothing of the state `key` on its channel: a
/// controller packet is the whole pad, a touch event its own finger, a cancel every finger, and
/// an arrival is another controller.
fn replaces(packet: &[u8], key: StreamKey) -> bool {
    const ARRIVAL: [u8; 4] = 0x5500_0004u32.to_le_bytes();
    const TOUCH: [u8; 4] = 0x5500_0005u32.to_le_bytes();
    const CANCEL_ALL: u8 = 7;
    match packet.get(4..8) {
        Some(magic) if magic == ARRIVAL => true,
        Some(magic) if magic == TOUCH && packet.get(9) == Some(&CANCEL_ALL) => {
            matches!(key, StreamKey::ControllerTouch { .. })
        }
        _ => StreamKey::from_payload(packet) == key,
    }
}

/// The controller `packet` announces or moves, if it says that one is there.
fn joins(packet: &[u8]) -> Option<u8> {
    const ARRIVAL: [u8; 4] = 0x5500_0004u32.to_le_bytes();
    if packet.get(4..8) == Some(&ARRIVAL) {
        return packet.get(8).copied().filter(|id| *id < 16);
    }
    match StreamKey::from_payload(packet) {
        StreamKey::Controller(id) => {
            let mask = packet.get(12..14)?;
            (u16::from_le_bytes([mask[0], mask[1]]) & (1 << id) != 0).then_some(id)
        }
        _ => None,
    }
}

/// Names the controller `joined` in another one's `packet`, which is older. Its own last packet
/// stays as it is.
fn name(packet: &mut [u8], joined: u8) {
    if let StreamKey::Controller(id) = StreamKey::from_payload(packet)
        && id != joined
        && let Some(mask) = packet.get_mut(12..14)
    {
        mask[usize::from(joined / 8)] |= 1 << (joined % 8);
    }
}

/// The client's end: numbers transitions and writes the datagrams that repeat them.
pub struct Sender {
    counts: [u32; CHANNELS],
    log: VecDeque<Logged>,
    states: Vec<State>,
    /// Each pad has its own count. While a pad is idle, 126 reports from other
    /// devices must not make its next stick movement look like a retransmission.
    pad_reports: [u8; 16],
    refreshes_written: u16,
    report: u8,
    /// Relative mouse motion since the connection began.
    total: (i32, i32),
    /// The total has motion the host has not confirmed, and the first datagram that carried it.
    moved: bool,
    total_since: u32,
    /// Something was added since the last datagram.
    fresh: bool,
    /// Datagrams since then.
    repeats: u32,
    /// Copies still to come [`FIRST_COPY_MS`] apart.
    early: u8,
    scratch: Vec<u8>,
}

impl Default for Sender {
    fn default() -> Self {
        Self {
            counts: [0; CHANNELS],
            log: VecDeque::with_capacity(LOG_ENTRIES),
            states: Vec::with_capacity(8),
            pad_reports: [0; 16],
            refreshes_written: 0,
            report: 0,
            total: (0, 0),
            moved: false,
            total_since: 0,
            fresh: false,
            repeats: 0,
            early: 0,
            scratch: Vec::with_capacity(MAX_LOGGED_ENTRY),
        }
    }
}

impl Sender {
    /// Numbers a transition, puts it in the log and appends its control message payload to
    /// `message`. False, with nothing changed, for a channel or length input does not use.
    pub fn transition(&mut self, channel: u8, packet: &[u8], message: &mut Vec<u8>) -> bool {
        let slot = usize::from(channel);
        if slot >= CHANNELS || packet.is_empty() || packet.len() > MAX_EVENT_BYTES {
            return false;
        }
        self.counts[slot] += 1;
        let number = self.counts[slot];
        // A host unplugs the controllers a packet leaves out. What is repeated from before this
        // one joined may reach it later than this, on another channel, so it names it too.
        if let Some(joined) = joins(packet) {
            for logged in &mut self.log {
                name(logged.packet_mut(), joined);
            }
            for state in &mut self.states {
                name(&mut state.packet[..usize::from(state.len)], joined);
            }
        }
        let entry = Entry {
            channel,
            number,
            report: 0,
            total: (channel == MOUSE_CHANNEL).then_some(self.total),
            packet,
        };
        message.extend_from_slice(&[VERSION, KIND_EVENT]);
        entry.append(message);
        let logged = packet.len() <= MAX_LOGGED_BYTES && self.log_has_room();
        if logged {
            self.scratch.clear();
            entry.append(&mut self.scratch);
            let mut bytes = [0; MAX_LOGGED_ENTRY];
            bytes[..self.scratch.len()].copy_from_slice(&self.scratch);
            self.log.push_back(Logged {
                bytes,
                len: self.scratch.len() as u8,
                since: 0,
            });
        }
        // The channel's states the transition does not replace are still the newest, now after
        // it. A datagram on its way has them before it, and the host may already be past that,
        // so no earlier confirmation counts for them.
        self.states
            .retain(|state| state.channel != channel || !replaces(packet, state.key));
        for state in self.states.iter_mut().filter(|s| s.channel == channel) {
            state.number = number;
            state.since = 0;
        }
        if channel == MOUSE_CHANNEL {
            self.moved &= !logged;
            self.total_since = 0;
        }
        self.fresh = true;
        true
    }

    /// Sets the newest value of the state `packet` names. `repeat` keeps it in every datagram
    /// until the host confirms it. False for a packet that is not a state.
    pub fn state(&mut self, channel: u8, packet: &[u8], repeat: bool) -> bool {
        let key = StreamKey::from_payload(packet);
        if key == StreamKey::Other
            || usize::from(channel) >= CHANNELS
            || packet.len() > MAX_LOGGED_BYTES
        {
            return false;
        }
        let mut bytes = [0; MAX_LOGGED_BYTES];
        bytes[..packet.len()].copy_from_slice(packet);
        let report = if repeat {
            let last = match key {
                StreamKey::Controller(id) => &mut self.pad_reports[usize::from(id)],
                _ => &mut self.report,
            };
            *last = *last % 127 + 1;
            *last
        } else {
            0
        };
        let state = State {
            key,
            channel,
            number: self.counts[usize::from(channel)],
            report,
            packet: bytes,
            len: packet.len() as u8,
            since: 0,
            once: !repeat,
        };
        self.states.retain(|old| old.key != key);
        if !repeat && matches!(key, StreamKey::Controller(_)) {
            // An optional idle refresh must never displace a pending input.
            self.states.push(state);
        } else {
            self.states.insert(0, state);
        }
        self.fresh |= repeat;
        true
    }

    /// Takes a state back that could not be sent, so another path can carry it.
    pub fn withdraw(&mut self, packet: &[u8]) {
        let key = StreamKey::from_payload(packet);
        self.states.retain(|state| state.key != key);
    }

    /// Drops the states of a controller that left.
    pub fn forget(&mut self, channel: u8) {
        self.states.retain(|state| state.channel != channel);
    }

    /// Adds relative mouse motion.
    pub fn motion(&mut self, dx: i32, dy: i32) {
        self.total.0 = self.total.0.wrapping_add(dx);
        self.total.1 = self.total.1.wrapping_add(dy);
        self.moved = true;
        self.total_since = 0;
        self.fresh = true;
    }

    /// Whether the host still lacks the newest value of `key`.
    pub fn unconfirmed(&self, key: StreamKey) -> bool {
        self.states.iter().any(|state| state.key == key)
    }

    /// Whether anything waits for the host's confirmation.
    pub fn pending(&self) -> bool {
        !self.log.is_empty() || self.moved || self.states.iter().any(|state| !state.once)
    }

    /// Whether the next transition will be repeated, not left to ENet alone.
    pub fn log_has_room(&self) -> bool {
        self.log.len() < LOG_ENTRIES
    }

    /// Whether something was added that no datagram has carried.
    pub fn fresh(&self) -> bool {
        self.fresh
    }

    /// Whether the first copies of a transition are still to come.
    pub fn copies_follow(&self) -> bool {
        self.early != 0
    }

    /// The messages of the new transitions just left, so their copies can wait for
    /// [`Self::repeat_after_ms`]. False when there are none: what is new needs a datagram.
    pub fn left_in_messages(&mut self) -> bool {
        if !self.fresh || self.log.is_empty() {
            return false;
        }
        self.fresh = false;
        self.repeats = 0;
        self.early = 2;
        true
    }

    /// How long after the last datagram, or after [`Self::left_in_messages`], to send the next;
    /// None with nothing to repeat.
    pub fn repeat_after_ms(&self) -> Option<u32> {
        self.pending().then(|| {
            if self.copies_follow() {
                FIRST_COPY_MS
            } else {
                repeat_after_ms(self.repeats, !self.log.is_empty())
            }
        })
    }

    /// Frame Warp counts a one-shot pad refresh only if it fit in the last datagram.
    pub fn wrote_refresh(&self, controller: u16) -> bool {
        controller < 16 && self.refreshes_written & (1 << controller) != 0
    }

    /// Writes the plaintext of the datagram `seq`: the oldest unconfirmed transitions that fit,
    /// then the states. `seq` must be higher than in every call before. False, with `out`
    /// empty, when there is nothing to send.
    pub fn write(&mut self, seq: u32, out: &mut Vec<u8>) -> bool {
        out.clear();
        self.refreshes_written = 0;
        if self.log.is_empty() && self.states.is_empty() && !self.moved {
            return false;
        }
        out.push(0);
        // Channels with a transition that has to wait for the next datagram: their states come
        // after it, so they wait too.
        let mut later = 0u64;
        for logged in &mut self.log {
            let entry = &logged.bytes[..usize::from(logged.len)];
            if later != 0 || out.len() + entry.len() > LOG_BYTES {
                later |= 1 << entry[1];
                continue;
            }
            out.extend_from_slice(entry);
            out[0] += 1;
            if logged.since == 0 {
                logged.since = seq;
            }
        }
        if later & (1 << MOUSE_CHANNEL) != 0 {
            self.total_since = 0;
        } else if self.moved {
            Entry {
                channel: MOUSE_CHANNEL,
                number: self.counts[usize::from(MOUSE_CHANNEL)],
                report: 0,
                total: Some(self.total),
                packet: &[],
            }
            .append(out);
            if self.total_since == 0 {
                self.total_since = seq;
            }
        }
        for state in &mut self.states {
            if later & (1 << state.channel) != 0
                || out.len() + state.entry().wire_len() > MAX_PAYLOAD_BYTES
            {
                state.since = 0;
                continue;
            }
            state.entry().append(out);
            if state.once
                && let StreamKey::Controller(slot) = state.key
            {
                self.refreshes_written |= 1 << slot;
            }
            if state.since == 0 {
                state.since = seq;
            }
        }
        self.states.retain(|state| !state.once);
        // A stick report soon after a press brings one of its copies; the other still follows.
        if self.fresh {
            self.repeats = 0;
        } else if self.early == 0 {
            self.repeats = self.repeats.saturating_add(1);
        }
        self.early = self.early.saturating_sub(1);
        self.fresh = false;
        true
    }

    /// The host confirmed the datagram `seq`.
    pub fn confirmed(&mut self, seq: u32) {
        let held = |since: u32| since != 0 && since <= seq;
        while self.log.front().is_some_and(|logged| held(logged.since)) {
            self.log.pop_front();
        }
        if self.log.is_empty() {
            self.early = 0;
        }
        self.states.retain(|state| !held(state.since));
        if held(self.total_since) {
            self.moved = false;
            self.total_since = 0;
        }
    }
}

/// How soon the host should confirm after a datagram.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Confirm {
    /// It held sensor readings alone.
    No,
    /// States, or transitions the host already had: with the next few milliseconds' others.
    Soon,
    /// Transitions new since the last one, over either path: at once, so the client stops
    /// repeating them.
    Now,
}

/// The report of a state the host applied last.
#[derive(PartialEq, Eq)]
struct Applied {
    key: StreamKey,
    report: u8,
    packet: [u8; MAX_LOGGED_BYTES],
    len: u8,
}

/// The host's end: applies each transition once, in order, and only the newest states, each
/// report once.
pub struct Receiver {
    counts: [u32; CHANNELS],
    /// The newest datagram so far. It had every state the client still held on to, so one that
    /// comes after it with a lower number has none worth applying, sensors aside.
    newest: u32,
    /// The newest datagram with a reading of each sensor, by [`sensor_slot`].
    sensors: [u32; 32],
    /// The other states applied, one for each key.
    applied: Vec<Applied>,
    total: (i32, i32),
    confirmed: u32,
    /// A transition was applied since the last datagram with a log.
    owed: bool,
}

impl Default for Receiver {
    fn default() -> Self {
        Self {
            counts: [0; CHANNELS],
            newest: 0,
            sensors: [0; 32],
            applied: Vec::with_capacity(8),
            total: (0, 0),
            confirmed: 0,
            owed: false,
        }
    }
}

fn sensor_slot(key: StreamKey) -> Option<usize> {
    match key {
        StreamKey::ControllerMotion {
            controller,
            motion_type,
        } => Some(usize::from(controller) * 2 + usize::from(motion_type & 1)),
        _ => None,
    }
}

impl Receiver {
    /// Applies the direct datagram `seq`, which must be authentic and seen for the first time.
    /// `apply` gets `NV_INPUT_*` packets in order.
    pub fn datagram(
        &mut self,
        seq: u32,
        body: &[u8],
        mut apply: impl FnMut(&[u8]),
    ) -> Result<Confirm, DecodeError> {
        let (&log, entries) = body.split_first().ok_or(DecodeError::Length)?;
        let mut check = entries;
        for _ in 0..log {
            Entry::take(&mut check)?.transition()?;
        }
        while !check.is_empty() {
            Entry::take(&mut check)?.state()?;
        }

        let newest = seq > self.newest;
        self.newest = self.newest.max(seq);
        let mut confirm = if log == 0 { Confirm::No } else { Confirm::Soon };
        let mut complete = true;
        let mut rest = entries;
        for _ in 0..log {
            let entry = Entry::take(&mut rest)?;
            let count = self.counts[usize::from(entry.channel)];
            if count.checked_add(1) == Some(entry.number) {
                self.transition(&entry, &mut apply);
            } else if entry.number > count {
                // One in between was too long for the log, or the log was full: ENet has it.
                complete = false;
            }
        }
        while !rest.is_empty() {
            let entry = Entry::take(&mut rest)?;
            let key = StreamKey::from_payload(entry.packet);
            let sensor = sensor_slot(key);
            let count = self.counts[usize::from(entry.channel)];
            let fresh = match sensor {
                Some(slot) => seq > self.sensors[slot],
                None => {
                    if confirm == Confirm::No {
                        confirm = Confirm::Soon;
                    }
                    complete &= entry.number <= count;
                    newest
                }
            };
            if !fresh || entry.number != count {
                continue;
            }
            if let Some(slot) = sensor {
                self.sensors[slot] = seq;
            }
            if let Some(total) = entry.total {
                self.move_to(total, &mut apply);
            }
            if !entry.packet.is_empty() && !self.has_applied(key, &entry) {
                apply(entry.packet);
            }
        }
        // An older one may be complete only because ENet filled its gap since, with its states
        // passed over: the next datagram confirms them.
        if complete && newest {
            self.confirmed = seq;
        }
        if log != 0 && core::mem::take(&mut self.owed) {
            confirm = Confirm::Now;
        }
        Ok(confirm)
    }

    /// Applies a transition from its control message, unless a direct datagram was faster. ENet
    /// delivers each channel complete and in order, so a number above the next one means the
    /// client did not log the ones between.
    pub fn message(
        &mut self,
        payload: &[u8],
        mut apply: impl FnMut(&[u8]),
    ) -> Result<(), DecodeError> {
        let (head, mut entry) = payload.split_at_checked(2).ok_or(DecodeError::Length)?;
        if head[0] != VERSION {
            return Err(DecodeError::Version);
        }
        if head[1] != KIND_EVENT {
            return Err(DecodeError::Kind);
        }
        let entry = Entry::take(&mut entry)?.transition()?;
        if entry.number > self.counts[usize::from(entry.channel)] {
            self.transition(&entry, &mut apply);
        }
        Ok(())
    }

    /// Everything held was let go, as after a silence: a state the client still repeats is
    /// applied again.
    pub fn released(&mut self) {
        self.applied.clear();
    }

    /// Whether this report of the state `key` was applied before; notes it if not. The bytes are
    /// compared as well, as the count starts again after 127 reports.
    fn has_applied(&mut self, key: StreamKey, entry: &Entry<'_>) -> bool {
        let len = entry.packet.len();
        if entry.report == 0 || key == StreamKey::Other || len > MAX_LOGGED_BYTES {
            return false;
        }
        let mut packet = [0; MAX_LOGGED_BYTES];
        packet[..len].copy_from_slice(entry.packet);
        let state = Applied {
            key,
            report: entry.report,
            packet,
            len: len as u8,
        };
        match self.applied.iter_mut().find(|applied| applied.key == key) {
            Some(applied) if *applied == state => true,
            Some(applied) => {
                *applied = state;
                false
            }
            None => {
                self.applied.push(state);
                false
            }
        }
    }

    /// The highest datagram applied completely, for the confirmation; 0 before the first.
    pub fn confirmed(&self) -> u32 {
        self.confirmed
    }

    fn transition(&mut self, entry: &Entry<'_>, apply: &mut impl FnMut(&[u8])) {
        self.counts[usize::from(entry.channel)] = entry.number;
        self.owed = true;
        if let Some(total) = entry.total {
            self.move_to(total, apply);
        }
        apply(entry.packet);
    }

    /// Moves the mouse by what the total gained.
    fn move_to(&mut self, total: (i32, i32), apply: &mut impl FnMut(&[u8])) {
        let mut x = total.0.wrapping_sub(self.total.0);
        let mut y = total.1.wrapping_sub(self.total.1);
        self.total = total;
        for _ in 0..MAX_MOVES {
            if (x, y) == (0, 0) {
                return;
            }
            let part = |v: i32| v.clamp(i32::from(i16::MIN), i32::from(i16::MAX));
            let (dx, dy) = (part(x), part(y));
            apply(&relative_move(dx as i16, dy as i16));
            x -= dx;
            y -= dy;
        }
    }
}

/// A relative mouse move as its `NV_INPUT_*` packet.
pub fn relative_move(dx: i16, dy: i16) -> [u8; 12] {
    let mut packet = [0, 0, 0, 8, 7, 0, 0, 0, 0, 0, 0, 0];
    packet[8..10].copy_from_slice(&dx.to_be_bytes());
    packet[10..12].copy_from_slice(&dy.to_be_bytes());
    packet
}

#[cfg(test)]
mod tests;
