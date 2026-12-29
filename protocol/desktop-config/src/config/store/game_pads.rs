//! Per-game touch presets. One atomic write includes both orientations and the selection.

use super::{BTreeMap, Deserialize, PadLayout, PathBuf, Serialize, Store, host_key, read_json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PadPreset {
    #[default]
    Default,
    Compact,
    Fps,
}

impl PadPreset {
    pub fn layout(self, portrait: bool) -> PadLayout {
        use nightjar_policy::onscreen_pad::ControlId::*;
        let mut layout = if portrait {
            PadLayout::default_portrait()
        } else {
            PadLayout::default_landscape()
        };
        match self {
            Self::Default => {}
            Self::Compact => {
                for control in layout.controls.values_mut() {
                    control.scale = 0.8;
                }
            }
            Self::Fps => {
                // Put aim opposite movement and enlarge the two trigger targets.
                let face = layout.controls[&FaceCluster];
                let aim = layout.controls[&RightStick];
                layout.controls.insert(RightStick, face);
                layout.controls.insert(FaceCluster, aim);
                for id in [Lt, Rt] {
                    layout.controls.get_mut(&id).unwrap().scale = 1.2;
                }
            }
        }
        layout
    }
}

type Pair = (PadLayout, PadLayout);

#[derive(Clone, Default, Serialize, Deserialize)]
struct Saved {
    selected: PadPreset,
    layouts: BTreeMap<PadPreset, Pair>,
}

#[derive(Clone)]
pub struct GamePads {
    path: PathBuf,
    saved: Saved,
}

impl GamePads {
    pub fn selected(&self) -> PadPreset {
        self.saved.selected
    }

    pub fn switch(&mut self, next: PadPreset, landscape: &mut PadLayout, portrait: &mut PadLayout) {
        if next == self.selected() {
            return;
        }
        let (land, port) = self
            .saved
            .layouts
            .remove(&next)
            .unwrap_or_else(|| (next.layout(false), next.layout(true)));
        self.saved.layouts.insert(
            self.selected(),
            (
                std::mem::replace(landscape, land),
                std::mem::replace(portrait, port),
            ),
        );
        self.saved.selected = next;
    }
}

impl Store {
    pub fn game_pads(
        &self,
        host: &str,
        app: i32,
        landscape: &mut PadLayout,
        portrait: &mut PadLayout,
    ) -> Option<GamePads> {
        let path = self
            .dir
            .join("osc")
            .join(host_key(host)?)
            .join(format!("{app}.json"));
        let mut saved: Saved = read_json(&path).unwrap_or_default();
        if let Some(pair) = saved.layouts.remove(&saved.selected) {
            (*landscape, *portrait) = pair;
        }
        Some(GamePads { path, saved })
    }

    pub fn save_game_pads(
        &self,
        mut pads: GamePads,
        landscape: PadLayout,
        portrait: PadLayout,
    ) -> std::io::Result<()> {
        if self.is_read_only() {
            return Ok(());
        }
        pads.saved
            .layouts
            .insert(pads.selected(), (landscape, portrait));
        std::fs::create_dir_all(pads.path.parent().unwrap())?;
        self.write(&pads.path, &pads.saved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_keep_both_orientations_and_do_not_leak_between_games_or_pcs() {
        let dir = std::env::temp_dir().join(format!("nightjar-game-pads-{}", std::process::id()));
        let store = Store::at(dir.clone()).unwrap();
        let (mut land, mut port) = store.osc_layouts();
        port.controls.values_mut().next().unwrap().scale = 1.1;
        let original = port.clone();
        let mut pads = store.game_pads("pc", 1, &mut land, &mut port).unwrap();
        pads.switch(PadPreset::Fps, &mut land, &mut port);
        assert_ne!(land, PadLayout::default_landscape());
        pads.switch(PadPreset::Compact, &mut land, &mut port);
        land.controls.values_mut().next().unwrap().scale = 1.3;
        let edited = land.clone();
        store.save_game_pads(pads, land, port).unwrap();
        let (mut land, mut port) = store.osc_layouts();
        for (host, app) in [("pc", 2), ("other", 1)] {
            assert_eq!(
                store
                    .game_pads(host, app, &mut land, &mut port)
                    .unwrap()
                    .selected(),
                PadPreset::Default
            );
        }
        let mut pads = store.game_pads("pc", 1, &mut land, &mut port).unwrap();
        assert_eq!(pads.selected(), PadPreset::Compact);
        assert_eq!(land, edited);
        pads.switch(PadPreset::Default, &mut land, &mut port);
        assert_eq!(port, original);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
