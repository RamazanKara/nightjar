//! Desktop settings migrations, range deserializers, and cross-layer value normalization.

use serde::Deserialize;

use super::{
    DEADZONE, DISPLAY_SCALES, FramePacing, MIC_GAIN, MIC_GAIN_STEP, NativeDecoding, RENDER_SCALE,
    Settings,
};

pub(super) fn render_scale<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u32, D::Error> {
    Ok(u32::deserialize(deserializer)?.clamp(*RENDER_SCALE.start(), *RENDER_SCALE.end()))
}

pub(super) fn display_scale<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<u32, D::Error> {
    let percent = u32::deserialize(deserializer)?;
    Ok(if DISPLAY_SCALES.contains(&percent) {
        percent
    } else {
        0
    })
}

/// Migrate the installation only. A written choice always wins over obsolete keys.
fn migrate_assistant(values: &mut serde_json::Map<String, serde_json::Value>) {
    let control = values.remove("mcp_computer_use_enabled");
    let diagnostics = values.remove("mcp_troubleshooting_enabled");
    let approval = values.remove("mcp_require_session_approval");
    let cooldown = values.remove("mcp_human_takeover_cooldown_ms");
    let rate = values.remove("mcp_max_actions_per_sec");
    if values.contains_key("mcp_allow_requests") {
        return;
    }
    let control = control.and_then(|v| v.as_bool()).unwrap_or(false);
    let diagnostics = diagnostics.and_then(|v| v.as_bool()).unwrap_or(false);
    let bypass = approval.and_then(|v| v.as_bool()) == Some(false);
    let mut safety = super::AssistantSafety {
        cooldown_ms: cooldown
            .and_then(|v| v.as_u64())
            .unwrap_or(5000)
            .clamp(5000, 60_000) as u32,
        rate: rate.and_then(|v| v.as_u64()).unwrap_or(10).clamp(1, 10) as u32,
        notice: u8::from(control != diagnostics) + 2 * u8::from(bypass),
    };
    if let Some(saved) = values.get("assistant_safety")
        && let Ok(old) = serde_json::from_value::<super::AssistantSafety>(saved.clone())
    {
        safety.cooldown_ms = safety.cooldown_ms.max(old.cooldown_ms);
        safety.rate = safety.rate.min(old.rate);
        safety.notice |= old.notice;
    }
    values.insert("mcp_allow_requests".into(), (control && diagnostics).into());
    if !safety.is_default() {
        values.insert("assistant_safety".into(), serde_json::json!(safety));
    }
}

impl Settings {
    /// What every load does to settings saved by an earlier version. Idempotent.
    pub(crate) fn migrate(&mut self) {
        self.settings_version = self.settings_version.max(8);
        normalize_values(&mut SettingsValues(self));
    }
}

/// Applies raw JSON migrations for a main `settings.json` object before deserializing into
/// [`Settings`]: folds pre-7.2 retired keys (`adaptive_bitrate`/`client_hint_bitrate`/`keep_bitrate`
/// -> `lower_bitrate`, `experimental_packed_444` -> `prefer_yuv444`) and the overlay's opacity up to
/// 8.1.1 (`overlay_opacity` -> `overlay_panel_opacity`), runs one-time default
/// transitions (`auto_reconnect`, `ui_zoom` 100% -> Auto, `mouse_mode` Capture -> Automatic, and
/// `hide_connection_warnings` false -> true, `wifi_keepawake` true -> false, and on a Mac with Apple
/// silicon `pyrowave_decoder` Cpu -> Gpu, and on an Apple TV `games_outside` false -> true) using
/// `settings_version`, notes a Low latency frame pacing that may only be the old default, and drops
/// retired keys so old files load cleanly without `.bad` backups.
pub(super) fn migrate_raw_settings(values: &mut serde_json::Map<String, serde_json::Value>) {
    migrate_assistant(values);
    let version = values
        .get("settings_version")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    if version < 1 {
        if values
            .get("auto_reconnect_default_on")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
        {
            values.insert("auto_reconnect".to_owned(), true.into());
        }
        if values
            .get("ui_zoom_auto_migrated")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
            && values.get("ui_zoom").and_then(serde_json::Value::as_u64) == Some(100)
        {
            values.insert("ui_zoom".to_owned(), 0.into());
        }
        values.insert("settings_version".to_owned(), 1.into());
    }
    if version < 2 {
        // Captured was the default before Automatic: a saved Captured becomes Automatic once.
        // Desktop pointer stays, and so does a PC's, game's or profile's own mouse mode.
        if values
            .get("mouse_mode_automatic_default_on")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
            && values.get("mouse_mode").and_then(serde_json::Value::as_str) == Some("Capture")
        {
            values.insert("mouse_mode".to_owned(), "Automatic".into());
        }
        values.insert("settings_version".to_owned(), 2.into());
    }
    if version < 3 {
        // Automatic stream warnings/hints/stutter popups moved to opt-in (hide_connection_warnings
        // on by default) once on upgrade; turning them back on afterwards is kept.
        if values
            .get("hide_connection_warnings")
            .and_then(serde_json::Value::as_bool)
            == Some(false)
        {
            values.insert("hide_connection_warnings".to_owned(), true.into());
        }
        values.insert("settings_version".to_owned(), 3.into());
    }
    if version < 4 {
        // Balanced replaced Low latency as the default on Windows. Every save wrote all
        // settings, so a saved Low latency may be a choice or only the old default: it stays,
        // and the launcher asks once.
        if FramePacing::STANDARD != FramePacing::Latency && lowest_latency_unexplained(values) {
            values.insert("balanced_pacing_notice".to_owned(), true.into());
        }
        values.insert("settings_version".to_owned(), 4.into());
    }
    if version < 5 {
        // Keep Wi-Fi awake is off again unless it is turned on. 8.0.0 to 8.0.2 (versions 3 and 4)
        // had it on and saved that with all settings, so an "on" of theirs goes off once. One from
        // before was chosen: it was off by default then. A PC's, game's or profile's own stays.
        if version >= 3
            && values
                .get("wifi_keepawake")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
        {
            values.insert("wifi_keepawake".to_owned(), false.into());
        }
        values.insert("settings_version".to_owned(), 5.into());
    }
    if version < 6 {
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            pyrowave_on_the_gpu(values);
        }
        values.insert("settings_version".to_owned(), 6.into());
    }
    if version < 7 {
        if cfg!(target_os = "tvos") {
            games_on_the_top_shelf(values);
        }
        values.insert("settings_version".to_owned(), 7.into());
    }
    if version < 8 {
        values.insert("settings_version".to_owned(), 8.into());
    }
    // Every save wrote the switch, so an "off" beside an empty list is only the old default.
    if values
        .get("usb_auto")
        .is_none_or(|marked| marked == &serde_json::json!([]))
    {
        values.remove("usb_forwarding");
    }
    fold_earlier_keys(values);
    // A saved Off may be a deliberate opt-out. Only a missing choice gets the new default.
    let new_default = !values.contains_key("native_decoding");
    values
        .entry("native_decoding")
        .or_insert_with(|| serde_json::json!(NativeDecoding::Automatic));
    let tell = new_default && cfg!(target_os = "linux");
    values.entry("native_decoders_note").or_insert(tell.into());
}

/// Preserve the legacy switch in every layer. A saved three-way choice wins.
fn fold_native_decoders(values: &mut serde_json::Map<String, serde_json::Value>) {
    let saved = values.remove("native_decoders");
    if let Some(on) = saved.and_then(|value| value.as_bool()) {
        let choice = if on {
            NativeDecoding::On
        } else {
            NativeDecoding::Off
        };
        values
            .entry("native_decoding")
            .or_insert_with(|| serde_json::json!(choice));
    }
}

/// The CPU was a Mac's PyroWave decoder up to 8.1.2 and every save wrote it with all settings, so a
/// saved CPU becomes the GPU once. Where the GPU decoder cannot start, the CPU decodes as before.
/// A PC's, game's or profile's own decoder stays.
pub(super) fn pyrowave_on_the_gpu(values: &mut serde_json::Map<String, serde_json::Value>) {
    if let Some(decoder) = values.get_mut("pyrowave_decoder").filter(|d| *d == "Cpu") {
        *decoder = "Gpu".into();
    }
}

/// An Apple TV had no row for `games_outside` before the Top Shelf, but every save wrote it with all
/// settings, so a saved off was never chosen and becomes on once.
pub(super) fn games_on_the_top_shelf(values: &mut serde_json::Map<String, serde_json::Value>) {
    if let Some(shown) = values.get_mut("games_outside") {
        *shown = true.into();
    }
}

/// Whether the file holds Low latency without another setting that shows it was chosen: V-Sync
/// off, or a Stream smoothness other than Auto (Low delay writes Low latency; the others write
/// another pacing, so it was picked after them).
fn lowest_latency_unexplained(values: &serde_json::Map<String, serde_json::Value>) -> bool {
    let text = |key: &str| values.get(key).and_then(serde_json::Value::as_str);
    text("frame_pacing") == Some("Latency")
        && values.get("vsync").and_then(serde_json::Value::as_bool) != Some(false)
        && text("simple_smoothness").is_none_or(|smoothness| smoothness == "auto")
}

/// Brings a settings file another version may have written onto what this one saves, as a load does.
pub(super) fn tidy_settings(saved: &mut serde_json::Value) {
    if let Some(values) = saved.as_object_mut() {
        migrate_raw_settings(values);
        normalize_values(values);
    }
}

/// The same for a layer of settings: a profile's, a PC's or a game's.
pub(super) fn tidy_layer(saved: &mut serde_json::Value) {
    if let Some(values) = saved.as_object_mut() {
        fold_earlier_keys(values);
        normalize_values(values);
    }
}

/// Carries what earlier versions saved under other keys over to today's, in any layer: the main
/// settings, a profile's, a PC's, a game's or an import's. Then drops the keys nothing reads any more.
pub(super) fn fold_earlier_keys(values: &mut serde_json::Map<String, serde_json::Value>) {
    fold_sharp_color(values);
    fold_lower_bitrate(values);
    fold_overlay_opacity(values);
    fold_ultra(values);
    fold_native_decoders(values);
    fold_disable_rumble(values);
    fold_usb_forwarding(values);
    fold_siri_remote_pointer(values);
    drop_retired_keys(values);
}

/// `usb_forwarding` went with 8.3.1: the PC's Set up decides. Where it was off, the devices marked
/// Automatic go on staying here; a PC or game that turned it on goes on taking them.
fn fold_usb_forwarding(values: &mut serde_json::Map<String, serde_json::Value>) {
    match values
        .remove("usb_forwarding")
        .and_then(|value| value.as_bool())
    {
        Some(false) => {
            values.insert("usb_auto_forwarding".to_owned(), false.into());
        }
        Some(true) => {
            values.entry("usb_auto_forwarding").or_insert(true.into());
        }
        None => {}
    }
}

/// Folds retired `disable_rumble` into `rumble_feel` across every layer (matching Android's
/// `FoldedChoice.VIBRATION`). `disable_rumble: true` sets `rumble_feel = "off"`;
/// `disable_rumble: false` preserves any saved `rumble_feel` in the layer or defaults to
/// `"standard"` so an override re-enabling vibration overrides a global `Off`.
fn fold_disable_rumble(values: &mut serde_json::Map<String, serde_json::Value>) {
    match values
        .remove("disable_rumble")
        .and_then(|value| value.as_bool())
    {
        Some(true) => {
            values.insert("rumble_feel".to_owned(), serde_json::Value::from("off"));
        }
        Some(false) if !values.contains_key("rumble_feel") => {
            values.insert(
                "rumble_feel".to_owned(),
                serde_json::Value::from("standard"),
            );
        }
        _ => {}
    }
}

/// "Remote as mouse" was a switch before the remote had more than one use.
fn fold_siri_remote_pointer(values: &mut serde_json::Map<String, serde_json::Value>) {
    if values.remove("siri_remote_pointer") == Some(true.into()) {
        values
            .entry("siri_remote_use")
            .or_insert_with(|| "mouse".into());
    }
}

/// Beside a frame pacing of "Latency" in the files: it is Ultra low latency.
const ULTRA_KEY: &str = "frame_pacing_ultra";

fn fold_ultra(values: &mut serde_json::Map<String, serde_json::Value>) {
    let ultra = values.remove(ULTRA_KEY) == Some(true.into());
    if ultra && let Some(pacing) = values.get_mut("frame_pacing").filter(|p| *p == "Latency") {
        *pacing = "Ultra".into();
    }
}

/// The way back, for a layer of settings as the files hold it. A version before 8.1.3 knows no
/// "Ultra" and would go on with its default, Balanced on Windows. This way it reads "Latency".
pub(super) fn split_ultra(layer: &mut serde_json::Value) {
    let Some(values) = layer.as_object_mut() else {
        return;
    };
    values.remove(ULTRA_KEY);
    if let Some(pacing) = values.get_mut("frame_pacing").filter(|p| *p == "Ultra") {
        *pacing = "Latency".into();
        values.insert(ULTRA_KEY.to_owned(), true.into());
    }
}

/// Folds the retired `experimental_packed_444` key into `prefer_yuv444` (either key true -> true).
fn fold_sharp_color(values: &mut serde_json::Map<String, serde_json::Value>) {
    if let Some(packed) = values
        .remove("experimental_packed_444")
        .and_then(|v| v.as_bool())
    {
        let existing = values
            .get("prefer_yuv444")
            .and_then(serde_json::Value::as_bool);
        let merged = match existing {
            Some(yuv) => yuv || packed,
            None => packed,
        };
        values.insert("prefer_yuv444".to_owned(), merged.into());
    }
}

/// The Lower bitrate the three switches of earlier versions chose, a missing one read as off; `None`
/// when none was saved.
fn folded_lower_bitrate(
    switches: (Option<bool>, Option<bool>, Option<bool>),
) -> Option<nightjar_policy::choices::LowerBitrate> {
    let (busy, lost, keep) = switches;
    (busy.is_some() || lost.is_some() || keep.is_some()).then(|| {
        nightjar_policy::choices::LowerBitrate::from_saved(
            busy.unwrap_or(false),
            lost.unwrap_or(false),
            keep.unwrap_or(false),
        )
    })
}

/// A PC's, game's or profile's layer (an import too) saved with Lower bitrate's three switches holds
/// that choice as its own `lower_bitrate`; a value saved under the new key wins.
fn fold_lower_bitrate(values: &mut serde_json::Map<String, serde_json::Value>) {
    let mut take = |key: &str| values.remove(key).and_then(|value| value.as_bool());
    let switches = (
        take("adaptive_bitrate"),
        take("client_hint_bitrate"),
        take("keep_bitrate"),
    );
    if let Some(choice) = folded_lower_bitrate(switches) {
        values
            .entry("lower_bitrate")
            .or_insert_with(|| serde_json::Value::from(choice.as_str()));
    }
}

/// `overlay_opacity` was a share of the panel's own 80 % up to 8.1.1, so its 100 % still let the game
/// through. `overlay_panel_opacity` is what the panel really has: an earlier choice becomes the number
/// it looked like, once. A value saved under the new key wins.
fn fold_overlay_opacity(values: &mut serde_json::Map<String, serde_json::Value>) {
    let share = values
        .remove("overlay_opacity")
        .and_then(|value| value.as_u64())
        .and_then(|percent| u32::try_from(percent).ok());
    if let Some(share) = share {
        values
            .entry("overlay_panel_opacity")
            .or_insert_with(|| nightjar_policy::overlay::opacity_from_share(share).into());
    }
}

/// Drops retired desktop keys from an override layer so files from earlier versions load cleanly
/// without failing override application.
fn drop_retired_keys(values: &mut serde_json::Map<String, serde_json::Value>) {
    for entry in nightjar_policy::settings_catalog_gen::DESKTOP_RETIRED_KEYS {
        values.remove(entry.key);
    }
}

/// Removes the desktop-only client command keys from a layer where they must never be kept
/// (named profiles and shared files).
pub(super) fn strip_client_commands(layer: &mut serde_json::Value) {
    if let Some(values) = layer.as_object_mut() {
        for key in nightjar_policy::client_commands::KEYS {
            values.remove(key);
        }
    }
}

/// A settings layer's values, main or not, for [`normalize_values`].
pub(super) trait Values {
    fn u32(&self, key: &str) -> Option<u32>;
    fn set_u32(&mut self, key: &str, value: u32);
}

/// The main settings, which hold every key.
struct SettingsValues<'a>(&'a mut Settings);

impl Values for SettingsValues<'_> {
    fn u32(&self, key: &str) -> Option<u32> {
        match key {
            "native_scale" => Some(self.0.native_scale),
            "network_grace_ms" => Some(self.0.network_grace_ms),
            "quality_min_short_edge" => Some(self.0.quality_min_short_edge),
            "quality_min_fps" => Some(self.0.quality_min_fps),
            "mic_gain" => Some(self.0.mic_gain),
            "deadzone" => Some(self.0.deadzone),
            "stick_outer_deadzone" => Some(self.0.stick_outer_deadzone),
            "trigger_deadzone" => Some(self.0.trigger_deadzone),
            _ => None,
        }
    }
    fn set_u32(&mut self, key: &str, value: u32) {
        let s = &mut *self.0;
        match key {
            "native_scale" => s.native_scale = value,
            "network_grace_ms" => s.network_grace_ms = value,
            "quality_min_short_edge" => s.quality_min_short_edge = value,
            "quality_min_fps" => s.quality_min_fps = value,
            "mic_gain" => s.mic_gain = value,
            "deadzone" => s.deadzone = value,
            "stick_outer_deadzone" => s.stick_outer_deadzone = value,
            "trigger_deadzone" => s.trigger_deadzone = value,
            _ => {}
        }
    }
}

/// A PC's, game's or profile's own values, which hold only the keys they set.
impl Values for serde_json::Map<String, serde_json::Value> {
    fn u32(&self, key: &str) -> Option<u32> {
        self.get(key)
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
    }
    fn set_u32(&mut self, key: &str, value: u32) {
        self.insert(key.to_owned(), value.into());
    }
}

/// Brings a layer's saved values onto what this version offers. Every load of every layer runs it
/// (the main settings, profiles, PCs and games), and it changes nothing a second time:
/// - "Wait through network dropouts", "Minimum resolution" and "Minimum frame rate" read as the
///   nearest of the choices both clients offer (`nightjar_policy::recovery`, `::quality`).
/// - Microphone gain and the dead zones stay in their ranges.
pub(super) fn normalize_values(values: &mut impl Values) {
    use nightjar_policy::quality::{MIN_FPS_CHOICES, MIN_SHORT_EDGE_CHOICES, nearest_floor};
    let fixes: [(&str, &dyn Fn(u32) -> u32); 8] = [
        ("native_scale", &crate::stream_types::normalize_native_scale),
        (
            "network_grace_ms",
            &nightjar_policy::recovery::network_grace_ms,
        ),
        ("quality_min_short_edge", &|v: u32| {
            nearest_floor(&MIN_SHORT_EDGE_CHOICES, v)
        }),
        ("quality_min_fps", &|v: u32| {
            nearest_floor(&MIN_FPS_CHOICES, v)
        }),
        ("mic_gain", &|v: u32| {
            v.clamp(*MIC_GAIN.start(), *MIC_GAIN.end()) / MIC_GAIN_STEP * MIC_GAIN_STEP
        }),
        ("deadzone", &|v: u32| v.min(*DEADZONE.end())),
        ("stick_outer_deadzone", &|v: u32| {
            v.min(u32::from(crate::gamepad_types::MAX_STICK_OUTER_DEADZONE))
        }),
        ("trigger_deadzone", &|v: u32| {
            v.min(u32::from(crate::gamepad_types::MAX_TRIGGER_DEADZONE))
        }),
    ];
    for (key, fix) in fixes {
        if let Some(value) = values.u32(key) {
            let fixed = fix(value);
            if fixed != value {
                values.set_u32(key, fixed);
            }
        }
    }
}

#[cfg(test)]
mod assistant_tests {
    use super::*;
    #[test]
    fn assistant_mixed_settings_keep_the_stricter_limits() {
        let mut saved = serde_json::json!({"assistant_safety":{"cooldown_ms":25000,"rate":2,"notice":2},"mcp_troubleshooting_enabled":true});
        super::migrate_assistant(saved.as_object_mut().unwrap());
        assert_eq!(
            saved["assistant_safety"],
            serde_json::json!({"cooldown_ms":25000,"rate":2,"notice":3})
        );
        assert_eq!(saved["mcp_allow_requests"], false);
    }

    #[test]
    fn assistant_migration_requires_both_choices_and_preserves_stricter_limits_once() {
        for control in [false, true] {
            for diagnostics in [false, true] {
                for approval in [false, true] {
                    let mut value = serde_json::json!({
                        "mcp_computer_use_enabled": control, "mcp_troubleshooting_enabled": diagnostics,
                        "mcp_require_session_approval": approval,
                        "mcp_max_actions_per_sec": 3, "mcp_human_takeover_cooldown_ms": 18000
                    });
                    migrate_raw_settings(value.as_object_mut().unwrap());
                    let s: Settings = serde_json::from_value(value.clone()).unwrap();
                    let guard = s.mcp_guard_config();
                    assert_eq!(guard.enabled, control && diagnostics);
                    assert!(guard.require_session_approval);
                    assert_eq!(guard.max_actions_per_sec, 3);
                    assert_eq!(guard.human_takeover_cooldown_ms, 18000);
                    assert_eq!(
                        s.assistant_safety.notice,
                        u8::from(control != diagnostics) + 2 * u8::from(!approval)
                    );
                    value["mcp_max_actions_per_sec"] = 60.into();
                    value["mcp_computer_use_enabled"] = true.into();
                    migrate_raw_settings(value.as_object_mut().unwrap());
                    assert_eq!(s, serde_json::from_value(value).unwrap());
                }
            }
        }
    }
}
