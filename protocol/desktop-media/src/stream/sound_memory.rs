//! What "Sound buffer: Automatic" settled on in this PC's earlier streams, for the output this
//! stream's sound goes to (`nightjar_policy::audio_memory`). What the stream settles on goes into
//! the PC's record at once ([`Streaming::keep_sound_memory`]) and to disk with it when the stream
//! ends or the app is suspended: writing a file costs a frame.

use nightjar_policy::audio_memory::{Memory, Network, Settled, Sound};

use super::{Streaming, lock};
use crate::config::HostRecord;

/// [`Sound`] with the system's clock. Belongs to the audio thread.
#[derive(Debug, Default)]
pub struct SoundMemory(Sound);

impl SoundMemory {
    /// `kept` with the PC, and the network as it is toward it.
    pub fn new(kept: Memory, network: &crate::network::Network) -> Self {
        let network = if network.cellular {
            Network::Mobile
        } else if network.wifi {
            Network::Wifi
        } else {
            Network::Cable
        };
        Self(Sound::new(kept, network))
    }

    /// [`Sound::level_at`].
    pub fn level_at(&mut self, output: &str) -> u32 {
        self.0.level_at(output, now_secs())
    }

    /// [`Sound::is_at`].
    #[cfg(target_vendor = "apple")]
    pub fn is_at(&self, output: &str) -> bool {
        self.0.is_at(output)
    }

    /// [`Sound::settled`].
    pub fn settled(&mut self, settled: Settled) -> Option<(String, Settled)> {
        self.0.settled(settled, now_secs())
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

impl Streaming {
    /// Keeps what the sound settled on in its PC's record.
    pub fn keep_sound_memory(&mut self, record: &mut HostRecord) {
        let Some((way, settled)) = lock(&self.shared.sound_settled).take() else {
            return;
        };
        if record.sound_memory.settled(&way, settled, now_secs()) {
            self.sound_unsaved = true;
            // A reconnect starts from this plan.
            self.plan.record.sound_memory = record.sound_memory.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What one stream leaves in `hosts.json` starts the next one there, and an older record
    /// without it still loads.
    #[test]
    fn a_saved_pc_brings_its_level_to_the_next_stream() {
        let wifi = crate::network::Network {
            wifi: true,
            ..Default::default()
        };
        let mut record: HostRecord = serde_json::from_str(r#"{"name":"PC"}"#).unwrap();
        let mut first = SoundMemory::new(record.sound_memory.clone(), &wifi);
        assert_eq!(first.level_at("Speakers"), 0);
        assert!(
            !serde_json::to_string(&record)
                .unwrap()
                .contains("sound_memory"),
            "nothing is written for a PC whose streams are fine"
        );
        let (way, settled) = first.settled(Settled::Long(75_000)).unwrap();
        assert!(record.sound_memory.settled(&way, settled, now_secs()));

        let saved = serde_json::to_string(&record).unwrap();
        let loaded: HostRecord = serde_json::from_str(&saved).unwrap();
        let level = |network: &crate::network::Network| {
            SoundMemory::new(loaded.sound_memory.clone(), network).level_at("Speakers")
        };
        assert_eq!(level(&wifi), 75_000);
        assert_eq!(level(&Default::default()), 0, "by cable");
    }
}
