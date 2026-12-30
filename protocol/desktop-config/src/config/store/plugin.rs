//! Per-device launcher choices. Guard state never enters a backup and trial state never hits disk.

use super::{Store, read_json};
use nightjar_policy::plugin::{Choice, Guard, Library, State};
use serde::{Deserialize, Serialize};
use std::io;

pub(crate) const CHOICE: &str = "plugin.json";
pub(crate) const VIEW: &str = "plugin-view.json";
const GUARD: &str = "plugin-guard.json";

#[derive(Serialize, Deserialize)]
pub(crate) struct View {
    library: Option<Library>,
}

impl Store {
    pub fn plugin_state(&self) -> State {
        State {
            saved: read_json::<Choice>(&self.dir.join(CHOICE)).unwrap_or_default(),
            guard: read_json::<Guard>(&self.dir.join(GUARD)).unwrap_or_default(),
            trial: None,
        }
    }

    pub fn save_plugin_state(&self, state: &State) -> io::Result<()> {
        // A guard for a different choice is ignored on startup. Arm before the
        // new choice can be seen, including a failure before the first frame.
        self.write(&self.dir.join(GUARD), &state.guard)?;
        let file = self.dir.join(CHOICE);
        if read_json::<Choice>(&file).as_ref() != Some(&state.saved) {
            self.write(&file, &state.saved)?;
        }
        Ok(())
    }

    pub fn plugin_library(&self) -> Option<Library> {
        read_json::<View>(&self.dir.join(VIEW))?.library
    }

    pub fn save_plugin_library(&self, library: Option<Library>) -> io::Result<()> {
        self.write(&self.dir.join(VIEW), &View { library })
    }
}
