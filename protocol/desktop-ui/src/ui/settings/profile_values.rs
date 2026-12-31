//! A profile's values on the main settings (nightjar#525): while a profile is in use, each row it sets
//! shows the value the next stream takes and names the profile. A change there is saved in the profile,
//! the layer that decides, as a change on a PC's or game's page is saved for that PC or game. The main
//! settings keep their own value under it, which shows again once the profile is off.

use super::*;

/// The profile in use, while the rows of the main settings are drawn on [`ProfileValues::shown`].
#[derive(Clone)]
pub(in crate::ui) struct ProfileValues {
    id: u64,
    /// "From profile Quality".
    pub(super) from: String,
    /// The main settings, without the profile.
    pub(super) main: Settings,
    /// What the profile sets, changed by the rows as they are drawn.
    pub(super) own: Overrides,
    before: Overrides,
}

impl ProfileValues {
    pub(super) fn new(profile: &crate::config::Profile, main: &Settings) -> Self {
        Self {
            id: profile.id,
            from: trf("From profile {}", &[&profile.name]),
            main: main.clone(),
            own: profile.settings.clone(),
            before: profile.settings.clone(),
        }
    }

    /// The settings the next stream takes, which the rows show and change.
    pub(super) fn shown(&self) -> Settings {
        self.own.apply(&self.main)
    }

    /// Whether the profile sets anything of the row `id`, whose own keys are `keys`.
    pub(super) fn sets(&self, id: &str, keys: &[&str]) -> bool {
        self.own.has(keys) || self.own.has(written_by(id))
    }

    /// The Quick settings row `id` writes several settings at once. Where it says that it is the profile's,
    /// all it changed in `shown` goes there, also what the profile left to the main settings before.
    pub(super) fn keep_row(&mut self, id: &'static str, shown: &Settings) {
        if !self.sets(id, &[id]) {
            return;
        }
        let before = self.shown();
        for key in written_by(id).iter().chain([&id]) {
            if before.field_differs(shown, key) {
                self.own.capture(shown, &[key]);
            }
        }
    }

    /// Takes what the rows left in `shown` apart again: what the profile sets goes into it, all else into
    /// the main settings, whose own values under the profile stay.
    fn split(&mut self, shown: &Settings) -> Settings {
        let applied = self.shown();
        let changed: Vec<String> = self
            .own
            .keys()
            .filter(|key| applied.field_differs(shown, key))
            .map(str::to_owned)
            .collect();
        for key in &changed {
            self.own.capture(shown, &[key.as_str()]);
        }
        let mut under: Vec<&str> = self.own.keys().chain(self.before.keys()).collect();
        // A size without a scale of its own is meant whole (`Overrides::apply`).
        if under.iter().any(|key| matches!(*key, "width" | "height")) {
            under.push("native_scale");
        }
        let mut kept = Overrides::default();
        kept.capture(&self.main, &under);
        kept.apply(shown)
    }
}

/// The settings a row without a setting of its own shows or writes.
pub(super) fn written_by(id: &str) -> &'static [&'static str] {
    match id {
        "simple_smoothness" => &[
            "frame_pacing",
            "vrr",
            "vrr_tear_free",
            "vsync",
            "fractional_vsync",
        ],
        "simple_picture" => &["codec", "bitrate_kbps", "lower_bitrate", "adaptive_quality"],
        "simple_hdr" => &["hdr"],
        "simple_screen" => &["width", "height", "native_scale", "fps"],
        _ => &[],
    }
}

impl Launcher {
    /// The profile in use, where the page shows the main settings.
    pub(super) fn profile_values(&self) -> Option<ProfileValues> {
        (self.screen == Screen::Settings)
            .then(|| self.active_profile())
            .flatten()
            .map(|profile| ProfileValues::new(profile, &self.settings))
    }

    /// Saves what the rows left: `shown` is the settings they were drawn on.
    pub(super) fn keep_profile_values(&mut self, mut values: ProfileValues, shown: &Settings) {
        self.settings = values.split(shown);
        if values.own != values.before
            && let Some(profile) = self.profiles.entries.iter_mut().find(|p| p.id == values.id)
        {
            profile.settings = values.own;
            self.settings_view.profile_changed = true;
        }
    }

    /// Writes the profile a row changed, once a slider is let go.
    pub(super) fn save_changed_profile(&mut self, ui: &Ui, commands: &mut Vec<Command>) {
        if self.settings_view.profile_changed && !ui.input(|i| i.pointer.any_down()) {
            self.settings_view.profile_changed = false;
            commands.push(Command::SaveProfiles);
        }
    }
}
