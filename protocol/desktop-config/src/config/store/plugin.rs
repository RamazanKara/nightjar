//! Per-device launcher choices. Guard state never enters a backup and trial state never hits disk.

use super::{Store, read_json};
use crate::config::{CardSize, HomeGroup, HomeLayout, HomeOrder, HomeSort};
use nightjar_policy::plugin::{Choice, Guard, State};
use serde::{Deserialize, Serialize};
use std::io;

pub(crate) const CHOICE: &str = "plugin.json";
pub(crate) const VIEW: &str = "plugin-views.json";
const GUARD: &str = "plugin-guard.json";

pub(crate) type View = std::collections::BTreeMap<String, PluginView>;

/// The View menu is local to the look, independent of palette and device theme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginView {
    pub layout: HomeLayout,
    pub group: HomeGroup,
    pub sort: HomeSort,
    pub order: HomeOrder,
    pub size: CardSize,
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
        self.save_plugin_guard(&state.guard)?;
        self.save_plugin_choice(&state.saved)
    }

    /// The launcher's guard belongs only to its first window. An Exit in that
    /// window must not undo a choice subsequently saved from another one.
    pub fn save_plugin_guard(&self, guard: &Guard) -> io::Result<()> {
        if self.read_only {
            return Ok(());
        }
        let path = self.dir.join(GUARD);
        self.files.check_writable(&path)?;
        if guard.started_ms.is_none() && guard.failures == 0 {
            // No outstanding launch or failure to remember. Unlinking the marker
            // keeps sync_all off the normal handoff to a stream.
            return match std::fs::remove_file(path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                result => result,
            };
        }
        // This marker is never a backup. Prepare the clean version alongside a
        // repeated start so even a stream after one crash only needs a rename.
        let clean = self.dir.join("plugin-guard-clean.json");
        if guard.failures > 0 {
            if guard.started_ms.is_none() {
                return super::put_in_place(&clean, &path);
            }
            let mut closed = guard.clone();
            closed.started_ms = None;
            super::write_private(&clean, &serde_json::to_vec(&closed)?)?;
        }
        super::write_private(&path, &serde_json::to_vec(guard)?)
    }

    pub fn save_plugin_choice(&self, choice: &Choice) -> io::Result<()> {
        let file = self.dir.join(CHOICE);
        if read_json::<Choice>(&file).as_ref() != Some(choice) {
            self.write(&file, choice)?;
        }
        Ok(())
    }

    pub fn plugin_view(&self, id: &str) -> Option<PluginView> {
        read_json::<View>(&self.dir.join(VIEW))?.get(id).copied()
    }

    pub fn save_plugin_view(&self, id: &str, view: PluginView) -> io::Result<()> {
        let path = self.dir.join(VIEW);
        let mut views = read_json::<View>(&path).unwrap_or_default();
        views.insert(id.into(), view);
        self.write(&path, &views)
    }
}

#[test]
fn plugin_stream_handoff_never_syncs_its_guard() {
    use super::FILE_SYNCS;
    let dir = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("nightjar-stream-guard-{}", std::process::id()));
    let store = Store::at(dir.clone()).unwrap();
    for failures in [0, 1] {
        let mut guard = Guard {
            id: "ledger".into(),
            failures,
            started_ms: Some(0),
        };
        let before = FILE_SYNCS.get();
        store.save_plugin_guard(&guard).unwrap();
        let armed = FILE_SYNCS.get();
        assert!(armed > before);
        guard.started_ms = None;
        store.save_plugin_guard(&guard).unwrap();
        let saved = store.plugin_state().guard;
        assert_eq!(saved.failures, failures);
        assert!(saved.started_ms.is_none());
        assert_eq!(FILE_SYNCS.get(), armed);
    }
    std::fs::remove_dir_all(dir).unwrap();
}
