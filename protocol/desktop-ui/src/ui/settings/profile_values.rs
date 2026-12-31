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
    /// What the rows were last given to show.
    last: Settings,
}

impl ProfileValues {
    pub(super) fn new(profile: &crate::config::Profile, main: &Settings) -> Self {
        Self {
            id: profile.id,
            from: trf("From profile {}", &[&profile.name]),
            main: main.clone(),
            own: profile.settings.clone(),
            before: profile.settings.clone(),
            last: profile.settings.apply(main),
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

    /// Whether the profile sets anything of the Quick settings row `id`.
    pub(super) fn sets_quick(&self, id: &str) -> bool {
        self.sets(id, &[id])
    }

    /// A row that writes several settings gives them all back to the main settings.
    pub(super) fn release(&mut self, id: &str, shown: &mut Settings) {
        self.own.clear(written_by(id));
        *shown = self.shown();
    }

    /// Takes over all a row changed in `shown`: into the profile where the row says that it is the
    /// profile's (`of_profile`), else into the main settings, also where the profile sets the same. What
    /// the profile's own page has no row for stays out of it, such as the names of the quick choices.
    pub(super) fn settle(&mut self, of_profile: bool, shown: &mut Settings) {
        if *shown == self.last {
            return;
        }
        let before = self.shown();
        let changed = |key: &str| before.field_differs(shown, key);
        if of_profile {
            for key in crate::config::DESKTOP_OVERRIDE_KEYS {
                if changed(key) && super::rows::page_offers(Screen::ProfileSettings(self.id), key) {
                    self.own.capture(shown, &[key]);
                }
            }
        } else {
            let mut under: Vec<&str> = self.own.keys().collect();
            // A size without a scale of its own is meant whole (`Overrides::apply`).
            if self.own.has(&["width", "height"]) {
                under.push("native_scale");
            }
            under.retain(|key| !changed(key));
            let mut kept = Overrides::default();
            kept.capture(&self.main, &under);
            self.main = kept.apply(shown);
        }
        *shown = self.shown();
        self.last = shown.clone();
    }
}

/// The settings a row without a setting of its own shows or writes.
pub(in crate::ui) fn written_by(id: &str) -> &'static [&'static str] {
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

    /// Saves what the rows changed.
    pub(super) fn keep_profile_values(&mut self, values: ProfileValues) {
        self.settings = values.main;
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
