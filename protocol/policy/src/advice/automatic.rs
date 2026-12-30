//! Which of the measured changes a client may make when its Home card can offer Undo.
//! Each field belongs to its own picker. An automatic codec does not make the bitrate automatic.

use rubylight_native_api::advice::{Change, Codec, Finding, Link, Pacing};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct Auto {
    pub codec: bool,
    pub bitrate: bool,
    pub frame_rate: bool,
    pub pacing: bool,
    pub hdr: bool,
}

impl Auto {
    pub fn accepts(self, finding: &Finding) -> bool {
        if finding.missed {
            return false;
        }
        match finding.change {
            Change::Bitrate { from, to } => {
                self.bitrate
                    && to > 0
                    && (to < from || matches!(finding.place.link, Link::Wired | Link::Wifi))
            }
            Change::Codec { to, .. } => {
                self.codec && matches!(to, Codec::H264 | Codec::Hevc | Codec::Av1)
            }
            Change::FrameRate { to, .. } => self.frame_rate && to > 0,
            Change::Pacing { to, .. } => self.pacing && to != Pacing::Other,
            Change::Hdr { .. } => self.hdr,
            Change::Router => false,
        }
    }
}
