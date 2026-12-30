//! What the Siri Remote is to the PC in a stream (Apple TV).

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Use {
    /// As before: the remote controls only Nightjar, Play/Pause opens the Control Center.
    #[default]
    Default,
    /// The clickpad is the PC's mouse.
    Mouse,
    /// Directions, Select, Back and Play go to the app as keys.
    TvRemote,
}

impl Use {
    pub const ALL: [Self; 3] = [Self::Default, Self::Mouse, Self::TvRemote];
}
