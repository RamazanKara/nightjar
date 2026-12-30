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

/// Only one automatic owner for a picker. A tip trial keeps its row until the book
/// settles or undoes it. A measured launch never owns HDR or Doctor's packet trial.
pub fn trial_row(book: &rubylight_native_api::advice::Book) -> Option<crate::measurement::Row> {
    use crate::measurement::Row;
    match book.checking()?.1 {
        Change::Codec { .. } => Some(Row::Codec),
        Change::Bitrate { .. } => Some(Row::Kbps),
        Change::FrameRate { .. } => Some(Row::Fps),
        Change::Pacing { .. } => Some(Row::Pacing),
        Change::Router | Change::Hdr { .. } => None,
    }
}

impl Auto {
    pub fn without_measured(mut self, rows: &[crate::measurement::Row]) -> Self {
        use crate::measurement::Row;
        self.codec &= !rows.contains(&Row::Codec);
        self.bitrate &= !rows.contains(&Row::Kbps);
        self.frame_rate &= !rows.contains(&Row::Fps);
        self.pacing &= !rows.contains(&Row::Pacing);
        self
    }
}
