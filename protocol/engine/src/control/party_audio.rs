//! Couch Party Audio control helpers (`0x554C`) with 20 Hz slider coalescing.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use rubylight_protocol::party_audio::{
    DUCK_OFF_Q15, MAX_GAME_GAIN_Q15, MAX_PAN_Q15, MIN_DUCK_Q15, MIN_PAN_Q15, Opcode,
    PartyAudioCommand, UNITY_GAIN_Q15, flags,
};

/// Minimum interval between consecutive wire frames for continuous slider drags (20 Hz).
pub const SLIDER_COALESCE_INTERVAL: Duration = Duration::from_millis(50);

/// Builds a `SetOwnMix` command (`Opcode::SetOwnMix`).
pub fn own_mix_command(
    revision: u32,
    game_gain_q15: u16,
    voice_gain_q15: u16,
    duck_depth_q15: u16,
    ducking_enabled: bool,
    muted: bool,
) -> PartyAudioCommand {
    let mut cmd_flags = 0u16;
    if muted {
        cmd_flags |= flags::MUTED;
    }
    if ducking_enabled {
        cmd_flags |= flags::DUCKING_ENABLED;
    }
    PartyAudioCommand {
        opcode: Opcode::SetOwnMix,
        flags: cmd_flags,
        revision,
        game_gain_q15: game_gain_q15.min(MAX_GAME_GAIN_Q15),
        voice_gain_q15,
        duck_depth_q15: if ducking_enabled {
            duck_depth_q15.clamp(MIN_DUCK_Q15, DUCK_OFF_Q15)
        } else {
            DUCK_OFF_Q15
        },
        target_pan_q15: 0,
        target_slot_id: 0,
    }
}

/// Builds a `SetGuestSlot` command (`Opcode::SetGuestSlot`) for one remote participant slot.
pub fn guest_slot_command(
    revision: u32,
    slot_id: u32,
    muted_for_me: bool,
    gain_q15: u16,
    pan_q15: i16,
) -> PartyAudioCommand {
    PartyAudioCommand {
        opcode: Opcode::SetGuestSlot,
        flags: if muted_for_me { flags::MUTED } else { 0 },
        revision,
        game_gain_q15: UNITY_GAIN_Q15,
        voice_gain_q15: gain_q15,
        duck_depth_q15: DUCK_OFF_Q15,
        target_pan_q15: pan_q15.clamp(MIN_PAN_Q15, MAX_PAN_Q15),
        target_slot_id: slot_id,
    }
}

/// Builds a `SetHostOutput` command (`Opcode::SetHostOutput`, owner-only on host).
pub fn host_output_command(revision: u32, couch_mirror: bool) -> PartyAudioCommand {
    PartyAudioCommand {
        opcode: Opcode::SetHostOutput,
        flags: if couch_mirror {
            flags::HOST_COUCH_MIRROR
        } else {
            0
        },
        revision,
        game_gain_q15: UNITY_GAIN_Q15,
        voice_gain_q15: UNITY_GAIN_Q15,
        duck_depth_q15: DUCK_OFF_Q15,
        target_pan_q15: 0,
        target_slot_id: 0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Channel {
    OwnMix,
    GuestSlot(u32),
}

struct SlotThrottle {
    last_sent: Option<Instant>,
    pending: Option<PartyAudioCommand>,
}

/// Coalesces rapid `0x554C` slider drags to at most 20 Hz per control channel while preserving
/// immediate discrete toggles and flushing the final dragged value cleanly.
#[derive(Default)]
pub struct PartyAudioThrottle {
    channels: BTreeMap<Channel, SlotThrottle>,
}

impl PartyAudioThrottle {
    /// Submits a continuous slider update. Returns `Some(cmd)` immediately if the 50 ms budget
    /// allows sending now, otherwise stores it to coalesce until [`Self::poll_due`] or
    /// [`Self::flush_all`].
    pub fn push_slider(
        &mut self,
        now: Instant,
        cmd: PartyAudioCommand,
    ) -> Option<PartyAudioCommand> {
        let key = match cmd.opcode {
            Opcode::SetOwnMix => Channel::OwnMix,
            Opcode::SetGuestSlot => Channel::GuestSlot(cmd.target_slot_id),
            Opcode::SetHostOutput | Opcode::StateSync => return Some(cmd),
        };
        let entry = self.channels.entry(key).or_insert(SlotThrottle {
            last_sent: None,
            pending: None,
        });
        let ready = entry
            .last_sent
            .is_none_or(|last| now.saturating_duration_since(last) >= SLIDER_COALESCE_INTERVAL);
        if ready {
            entry.last_sent = Some(now);
            entry.pending = None;
            Some(cmd)
        } else {
            entry.pending = Some(cmd);
            None
        }
    }

    /// Records an immediately sent discrete edit (toggle, button, or slider release) for `cmd`'s
    /// channel: clears any stale queued continuous drag on that channel only and updates its
    /// `last_sent` timestamp without disturbing pending drags on other channels.
    pub fn record_discrete(&mut self, now: Instant, cmd: &PartyAudioCommand) {
        let key = match cmd.opcode {
            Opcode::SetOwnMix => Channel::OwnMix,
            Opcode::SetGuestSlot => Channel::GuestSlot(cmd.target_slot_id),
            Opcode::SetHostOutput | Opcode::StateSync => return,
        };
        let entry = self.channels.entry(key).or_insert(SlotThrottle {
            last_sent: None,
            pending: None,
        });
        entry.last_sent = Some(now);
        entry.pending = None;
    }

    /// Emits any coalesced commands whose 50 ms interval has elapsed by `now`.
    pub fn poll_due(&mut self, now: Instant) -> Vec<PartyAudioCommand> {
        let mut out = Vec::new();
        for entry in self.channels.values_mut() {
            if entry.pending.is_some()
                && entry.last_sent.is_none_or(|last| {
                    now.saturating_duration_since(last) >= SLIDER_COALESCE_INTERVAL
                })
                && let Some(cmd) = entry.pending.take()
            {
                entry.last_sent = Some(now);
                out.push(cmd);
            }
        }
        out
    }

    /// Flushes all pending coalesced slider updates immediately (e.g. when closing the sheet).
    pub fn flush_all(&mut self, now: Instant) -> Vec<PartyAudioCommand> {
        let mut out = Vec::new();
        for entry in self.channels.values_mut() {
            if let Some(cmd) = entry.pending.take() {
                entry.last_sent = Some(now);
                out.push(cmd);
            }
        }
        out
    }

    pub fn has_pending(&self) -> bool {
        self.channels.values().any(|entry| entry.pending.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_burst_coalesces_to_at_most_20_hz_and_flushes_final_value() {
        let mut throttle = PartyAudioThrottle::default();
        let start = Instant::now();
        let mut sent = Vec::new();
        // 100 drag steps over 100 ms (1 ms apart).
        for step in 0..100u16 {
            let now = start + Duration::from_millis(u64::from(step));
            let cmd = own_mix_command(
                u32::from(step),
                step * 300,
                UNITY_GAIN_Q15,
                DUCK_OFF_Q15,
                false,
                false,
            );
            if let Some(out) = throttle.push_slider(now, cmd) {
                sent.push(out);
            }
        }
        // In 100 ms at 50 ms spacing, at most 2-3 sends fire during the burst.
        assert!(
            sent.len() <= 3,
            "expected <= 3 throttled frames, got {}",
            sent.len()
        );
        assert!(throttle.has_pending());

        // Polling after 50 ms emits the exact final dragged value (step 99).
        let trailing = throttle.poll_due(start + Duration::from_millis(160));
        assert_eq!(trailing.len(), 1);
        assert_eq!(trailing[0].game_gain_q15, 99 * 300);
        assert!(!throttle.has_pending());
    }

    #[test]
    fn record_discrete_clears_only_matching_channel_pending_drag() {
        let mut throttle = PartyAudioThrottle::default();
        let t0 = Instant::now();
        let own_a = own_mix_command(1, 20_000, UNITY_GAIN_Q15, DUCK_OFF_Q15, false, false);
        let own_b = own_mix_command(2, 18_000, UNITY_GAIN_Q15, DUCK_OFF_Q15, false, false);
        let slot2_a = guest_slot_command(1, 2, false, 30_000, 0);
        let slot2_b = guest_slot_command(2, 2, false, 24_000, -10_000);

        // First drags send immediately; follow-up drags 5 ms later queue per channel.
        assert!(throttle.push_slider(t0, own_a).is_some());
        assert!(throttle.push_slider(t0 + Duration::from_millis(5), own_b).is_none());
        assert!(throttle.push_slider(t0, slot2_a).is_some());
        assert!(throttle.push_slider(t0 + Duration::from_millis(5), slot2_b).is_none());

        // Discrete own-mix toggle at t+10ms must cancel stale `own_b` while preserving `slot2_b`.
        let own_mute = own_mix_command(3, 18_000, UNITY_GAIN_Q15, DUCK_OFF_Q15, false, true);
        throttle.record_discrete(t0 + Duration::from_millis(10), &own_mute);

        let due = throttle.poll_due(t0 + Duration::from_millis(80));
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].opcode, Opcode::SetGuestSlot);
        assert_eq!(due[0].target_slot_id, 2);
        assert_eq!(due[0].voice_gain_q15, 24_000);
        assert!(!throttle.has_pending());
    }
}
