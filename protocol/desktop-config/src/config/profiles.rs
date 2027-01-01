//! Per-PC/per-game setting overrides, named profiles, and untrusted scan-sync displays.

use nightjar_policy::display_profile::ExternalSession;
use serde::{Deserialize, Serialize};

pub use nightjar_policy::display_profile::DisplayMatcher;

use super::Settings;
use super::labels;
use super::migrate::{fold_earlier_keys, normalize_values};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Overrides(pub(super) serde_json::Map<String, serde_json::Value>);

impl<'de> Deserialize<'de> for Overrides {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut values = serde_json::Map::deserialize(deserializer)?;
        fold_earlier_keys(&mut values);
        serde_json::from_value::<Settings>(serde_json::Value::Object(values.clone()))
            .map_err(serde::de::Error::custom)?;
        normalize_values(&mut values);
        Ok(Self(values))
    }
}

impl Overrides {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    pub fn has(&self, keys: &[&str]) -> bool {
        keys.iter().any(|key| self.0.contains_key(*key))
    }

    pub fn capture(&mut self, settings: &Settings, keys: &[&str]) {
        for key in keys {
            self.0.insert(
                (*key).to_owned(),
                super::override_fields::capture_field(settings, key),
            );
        }
    }

    pub fn clear(&mut self, keys: &[&str]) {
        for key in keys {
            self.0.remove(*key);
        }
    }

    /// The value this layer sets for `key`, as the file spells it.
    pub fn value(&self, key: &str) -> Option<&serde_json::Value> {
        self.0.get(key)
    }

    /// Sets `key`, or leaves it to the layer below again.
    pub fn set(&mut self, key: &str, value: Option<serde_json::Value>) {
        match value {
            Some(value) => self.0.insert(key.to_owned(), value),
            None => self.0.remove(key),
        };
    }

    /// Drops the desktop-only client commands from a layer where they must never come from
    /// (named profiles, restored backups and shared files).
    pub fn clear_client_commands(&mut self) {
        self.clear(&nightjar_policy::client_commands::KEYS);
    }

    /// Whether this layer sets either command, which makes it win as a whole over lower layers.
    pub fn has_client_command_layer(&self) -> bool {
        nightjar_policy::client_commands::replaces_pair(
            self.value("client_command_start").and_then(|v| v.as_str()),
            self.value("client_command_end").and_then(|v| v.as_str()),
        )
    }

    pub fn apply(&self, base: &Settings) -> Settings {
        self.apply_layer(base, true)
    }

    fn apply_layer(&self, base: &Settings, local: bool) -> Settings {
        if self.0.is_empty() {
            return base.clone();
        }
        let mut applied = base.clone();
        let mut applied_width_or_height = false;
        if local && self.has_client_command_layer() {
            applied.client_command_start.clear();
            applied.client_command_end.clear();
            applied.client_command_wait = false;
        }
        for (key, value) in &self.0 {
            if !local && nightjar_policy::client_commands::is_key(key) {
                continue;
            }
            match super::override_fields::apply_field(&mut applied, key, value) {
                Ok(()) => {
                    if key == "width" || key == "height" {
                        applied_width_or_height = true;
                    }
                }
                Err(_) if nightjar_policy::client_commands::is_key(key) => continue,
                Err(e) => {
                    // Skip only the unreadable entry so valid overrides in the same layer survive
                    // (matching `store::keep_readable_settings`): a file from a newer Nightjar or a
                    // hand edit costs only its bad entry.
                    eprintln!(
                        "nightjar: ignoring settings override '{key}' this version cannot read: {e}"
                    );
                    continue;
                }
            }
        }
        // Resolution spans `width`, `height`, and `native_scale`: pre-6.4.1 layers that set pixel
        // dimensions without `native_scale` must keep full 100% scale rather than inheriting main's.
        if applied_width_or_height && !self.0.contains_key("native_scale") {
            applied.native_scale = 100;
        }
        applied
    }

    pub fn needs_gpu(&self) -> bool {
        self.apply(&Settings::default()).needs_gpu()
    }
}

/// A profile's settings as read: client commands are desktop-only per PC and game, never part of a
/// named or shared profile.
fn profile_settings<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Overrides, D::Error> {
    let mut settings = Overrides::deserialize(deserializer)?;
    settings.clear_client_commands();
    Ok(settings)
}

fn write_profile_settings<S: serde::Serializer>(
    settings: &Overrides,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_map(
        settings
            .0
            .iter()
            .filter(|(key, _)| !nightjar_policy::client_commands::is_key(key)),
    )
}

/// The additional file that needs saving after the stream menu disables native decoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecoderOverrideFile {
    Hosts,
    Profiles,
}

/// Keep the global opt-out and change only the highest override for this stream.
pub fn turn_off_native(
    app: (&str, i32),
    pc: Option<&mut super::HostRecord>,
    profile: Option<&mut Profile>,
    main: &mut Settings,
) -> Option<DecoderOverrideFile> {
    const KEY: &[&str] = &["native_decoding"];
    main.native_decoding = super::NativeDecoding::Off;
    if let Some(pc) = pc {
        if let Some(mut own) = pc
            .app_settings(app.0, app.1)
            .filter(|own| own.has(KEY))
            .cloned()
        {
            own.capture(main, KEY);
            pc.save_app_settings(app.0, app.1, own);
            return Some(DecoderOverrideFile::Hosts);
        }
        if let Some(own) = pc.settings.as_mut().filter(|own| own.has(KEY)) {
            own.capture(main, KEY);
            return Some(DecoderOverrideFile::Hosts);
        }
    }
    if let Some(profile) = profile.filter(|profile| profile.settings.has(KEY)) {
        profile.settings.capture(main, KEY);
        return Some(DecoderOverrideFile::Profiles);
    }
    None
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: u64,
    pub name: String,
    #[serde(
        deserialize_with = "profile_settings",
        serialize_with = "write_profile_settings"
    )]
    pub settings: Overrides,
    /// The resolution scale in percent this profile keeps, plain data for the stream settings'
    /// scale control; None (every profile saved before 7.0) leaves the resolution to `settings`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution_scale_pct: Option<u8>,
    /// The screen this profile is kept for: a stream started there picks it (`Profiles::selected`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_matcher: Option<DisplayMatcher>,
}

impl Profile {
    pub fn apply(&self, base: &Settings) -> Settings {
        self.settings.apply_layer(base, false)
    }

    pub fn new(id: u64, name: impl Into<String>, mut settings: Overrides) -> Self {
        settings.clear_client_commands();
        Self {
            id,
            name: name.into(),
            settings,
            resolution_scale_pct: None,
            display_matcher: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profiles {
    pub active: Option<u64>,
    /// Optional rule for any connected external display. The undocked choice stays in active.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external: Option<u64>,
    #[serde(skip)]
    pub external_session: ExternalSession<u64>,
    pub entries: Vec<Profile>,
    pub automatic: bool,
    pub mobile: Option<u64>,
    pub home: Option<u64>,
    pub wifi: Option<u64>,
    pub home_wifi: Vec<String>,
    pub mobile_limit_kbps: u32,
    /// The screen Nightjar's window is on now, set by the app as the window moves; never saved.
    /// None (not known yet) leaves the choice to the network and the profile in use.
    #[serde(skip)]
    pub screen: Option<DisplayMatcher>,
}

impl Profiles {
    fn using_external(&self) -> bool {
        self.external.is_some() && self.external_session != ExternalSession::Disconnected
    }

    pub fn bind_external(&mut self, id: Option<u64>) {
        self.external = id;
        if self.external_session != ExternalSession::Disconnected {
            self.external_session = ExternalSession::Connected;
        }
    }

    /// The choice shown by the manual picker, including Main settings.
    pub fn active_choice(&self) -> Option<u64> {
        self.external_session.select(self.external, || self.active)
    }

    pub fn choose(&mut self, id: Option<u64>) {
        if self.using_external() {
            self.external_session = ExternalSession::Manual(id);
        } else {
            self.active = id;
        }
    }

    pub fn selected(&self, network: crate::network_types::Kind) -> Option<u64> {
        self.automatic_choice(network)
            .or_else(|| self.active_choice())
    }

    /// Screen and network rules send the quick picker to Profiles. While docked the
    /// player can pick directly, overriding the external rule for this connection.
    pub fn automatic_choice(&self, network: crate::network_types::Kind) -> Option<u64> {
        if self.using_external() {
            return None;
        }
        if let Some(id) = self.for_screen() {
            return Some(id);
        }
        if self.automatic {
            match network {
                crate::network_types::Kind::Mobile => self.mobile,
                crate::network_types::Kind::HomeWifi => self.home,
                crate::network_types::Kind::Wifi => self.wifi,
                crate::network_types::Kind::Other => None,
            }
        } else {
            None
        }
    }

    /// The profile kept for the screen the window is on now, which a stream there uses ahead of
    /// the network choice and the profile in use.
    pub fn for_screen(&self) -> Option<u64> {
        nightjar_policy::display_profile::pick(
            self.entries
                .iter()
                .map(|p| (p.id, p.display_matcher.as_ref())),
            self.screen.as_ref(),
        )
    }

    /// Keeps profile `id` for `screen`, or for no screen with None. A screen calls up one profile,
    /// so another profile kept for the same screen lets it go.
    pub fn keep_for_screen(&mut self, id: u64, screen: Option<&DisplayMatcher>) {
        for profile in &mut self.entries {
            if profile.id == id {
                profile.display_matcher = screen.cloned();
            } else if let (Some(screen), Some(kept)) = (screen, &profile.display_matcher)
                && kept.matches(screen)
            {
                profile.display_matcher = None;
            }
        }
    }

    pub fn settings(&self, base: &Settings, network: crate::network_types::Kind) -> Settings {
        self.profile(network)
            .map_or_else(|| base.clone(), |p| p.apply(base))
    }

    /// The profile a stream on `network` uses, None for the main settings.
    pub fn profile(&self, network: crate::network_types::Kind) -> Option<&Profile> {
        let selected = self.selected(network)?;
        self.entries.iter().find(|p| p.id == selected)
    }

    /// A one-start selection wins. A deleted game choice silently resumes the usual rules.
    pub fn for_game(
        &self,
        game: Option<&super::GameProfile>,
        once: Option<u64>,
        network: crate::network_types::Kind,
    ) -> Option<&Profile> {
        if let Some(id) = once {
            return self.entries.iter().find(|p| p.id == id);
        }
        self.game_choice(game).or_else(|| self.profile(network))
    }

    /// The button is absent with fewer than two profiles. Never apply an invisible choice.
    pub fn game_choice(&self, game: Option<&super::GameProfile>) -> Option<&Profile> {
        let choice = game.filter(|_| self.entries.len() > 1)?;
        self.entries
            .iter()
            .find(|p| p.id == choice.id && p.name == choice.name)
    }

    pub fn profile_mut(&mut self, network: crate::network_types::Kind) -> Option<&mut Profile> {
        let selected = self.selected(network)?;
        self.entries.iter_mut().find(|p| p.id == selected)
    }

    /// What a stream on `network` may use at most, 0 for no limit: on mobile data the lower of the
    /// limit here and the stream settings' own (`mobile_bitrate_kbps`, iPhone and iPad).
    pub fn bitrate_limit(&self, network: crate::network_types::Kind, settings: &Settings) -> u32 {
        if network != crate::network_types::Kind::Mobile {
            return 0;
        }
        [self.mobile_limit_kbps, settings.mobile_bitrate_kbps]
            .into_iter()
            .filter(|kbps| *kbps > 0)
            .min()
            .unwrap_or(0)
    }

    pub fn check_name(&self, name: &str, except: Option<u64>) -> Result<(), &'static str> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 32 {
            return Err(labels::PROFILE_NAME_LEN);
        }
        if self
            .entries
            .iter()
            .any(|p| Some(p.id) != except && p.name.to_lowercase() == name.to_lowercase())
        {
            return Err(labels::PROFILE_NAME_TAKEN);
        }
        Ok(())
    }

    pub fn create(&mut self, name: &str, settings: Overrides) -> Result<u64, &'static str> {
        self.check_name(name, None)?;
        if self.entries.len() >= 50 {
            return Err(labels::PROFILE_LIMIT);
        }
        let next = self
            .entries
            .iter()
            .map(|p| p.id)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(labels::PROFILE_NO_IDS)?;
        // The time where that is higher: another window may give the next number to a profile of its
        // own before either sees the other's, and the two would be one in the file.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as u64);
        let id = next.max(now);
        self.entries.push(Profile::new(id, name.trim(), settings));
        Ok(id)
    }

    pub fn delete(&mut self, id: u64) {
        self.entries.retain(|p| p.id != id);
        if self.external == Some(id) {
            self.bind_external(None);
        } else if self.external_session == ExternalSession::Manual(Some(id)) {
            self.external_session = ExternalSession::Connected;
        }
        if self.active == Some(id) {
            self.active = None;
        }
        for rule in [&mut self.mobile, &mut self.home, &mut self.wifi] {
            if *rule == Some(id) {
                *rule = None;
            }
        }
    }
}

/// The displays whose presents a stream found not starting their scans (`stream::scan_sync`),
/// by the monitor's device interface path (`\\?\DISPLAY#...#{...}`, its hardware ID and instance,
/// rather than the output name `\.\DISPLAY1` that another monitor can take over), kept in
/// `scan_untrusted.json`: Whole frames under VRR Automatic starts on Windows V-Sync on them from
/// the next run.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScanUntrusted {
    pub displays: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overrides_apply_skips_only_unreadable_entries_and_keeps_valid_ones() {
        let base = Settings {
            fps: 60,
            bitrate_kbps: 20_000,
            hdr: false,
            native_scale: 75,
            ..Default::default()
        };
        let overrides = Overrides(serde_json::Map::from_iter([
            ("fps".to_owned(), serde_json::json!("not-a-number")),
            ("width".to_owned(), serde_json::json!("bad-width")),
            (
                "future_unknown_key".to_owned(),
                serde_json::json!({ "nested": true }),
            ),
            ("bitrate_kbps".to_owned(), serde_json::json!(45_000)),
            ("hdr".to_owned(), serde_json::json!(true)),
        ]));
        let applied = overrides.apply(&base);
        assert_eq!(applied.fps, 60, "malformed fps must keep base value");
        assert_eq!(
            applied.width, base.width,
            "malformed width must keep base value"
        );
        assert_eq!(
            applied.native_scale, 75,
            "malformed width must not reset inherited native_scale"
        );
        assert_eq!(
            applied.bitrate_kbps, 45_000,
            "valid bitrate override must survive"
        );
        assert!(applied.hdr, "valid hdr override must survive");
    }

    #[test]
    fn a_named_profile_never_carries_client_commands() {
        use crate::network_types::Kind;
        let saved = r#"{"entries":[{"id":1,"name":"Couch","settings":{"fps":90,"client_command_start":"taskkill /im steam.exe","client_command_end":"steam.exe","client_command_wait":true}}]}"#;
        let mut profiles: Profiles = serde_json::from_str(saved).unwrap();
        assert_eq!(
            profiles.entries[0].settings.keys().collect::<Vec<_>>(),
            ["fps"]
        );
        let base = Settings {
            client_command_start: "keep".into(),
            client_command_end: "cleanup".into(),
            client_command_wait: true,
            ..Settings::default()
        };
        let applied = profiles.settings(&base, Kind::Other);
        assert_eq!(
            (
                applied.client_command_start.as_str(),
                applied.client_command_end.as_str(),
                applied.client_command_wait
            ),
            ("keep", "cleanup", true)
        );

        let forged: Overrides =
            serde_json::from_str(r#"{"client_command_start":"forged"}"#).unwrap();
        let id = profiles.create("Forged", forged).unwrap();
        assert!(
            !profiles
                .entries
                .iter()
                .find(|profile| profile.id == id)
                .unwrap()
                .settings
                .has_client_command_layer()
        );

        let dir =
            std::env::temp_dir().join(format!("nightjar-profile-commands-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = super::super::Store::at(dir.clone()).unwrap();
        let mut dirty = profiles.clone();
        dirty.entries[0]
            .settings
            .set("client_command_end", Some(serde_json::json!("sneaky")));
        assert!(
            !serde_json::to_string(&dirty)
                .unwrap()
                .contains("client_command")
        );
        dirty.active = Some(dirty.entries[0].id);
        assert_eq!(
            dirty.settings(&base, Kind::Other).client_command_end,
            "cleanup"
        );
        store.save_profiles(&dirty).unwrap();
        let text = std::fs::read_to_string(dir.join("profiles.json")).unwrap();
        assert!(!text.contains("client_command"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
