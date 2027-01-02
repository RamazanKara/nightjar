//! Embed only reviewed plugin.json files and generate `settings_catalog_gen.rs` and
//! `defaults_gen.rs` from `settings.toml` (plus `settings.d/*.toml`) using `toml` and `serde`.

use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::{env, fs};
use toml::{Spanned, Value};

const BUILT_INS: [&str; 5] = ["showcase", "panorama", "almanac", "high-score", "ledger"];

#[derive(Clone)]
struct Loc {
    file: PathBuf,
    line: usize,
}

impl fmt::Display for Loc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.file.display(), self.line)
    }
}

fn line_of(raw: &str, offset: usize) -> usize {
    raw[..offset.min(raw.len())]
        .bytes()
        .filter(|&b| b == b'\n')
        .count()
        + 1
}

fn loc_of<T>(path: &Path, raw: &str, spanned: &Spanned<T>) -> Loc {
    Loc {
        file: path.to_path_buf(),
        line: line_of(raw, spanned.span().start),
    }
}

fn parse_toml<T: serde::de::DeserializeOwned>(path: &Path) -> (T, String) {
    let raw = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let parsed = toml::from_str::<T>(&raw).unwrap_or_else(|e| {
        if let Some(span) = e.span() {
            panic!("{}:{}: {e}", path.display(), line_of(&raw, span.start));
        }
        panic!("{}: {e}", path.display());
    });
    (parsed, raw)
}

// A new submission has no shots yet. Count the generated files, including
// the stamp, whenever they are present in a maintainer's build.
fn preview_bytes(dir: &Path) -> u64 {
    let shots = dir.join("shots");
    if !shots.exists() {
        return 0;
    }
    assert!(
        shots.is_dir() && !shots.is_symlink(),
        "Invalid preview directory {}",
        shots.display()
    );
    let mut bytes = 0;
    for entry in fs::read_dir(&shots).expect("read plugin previews") {
        let path = entry.expect("read preview entry").path();
        let meta = fs::symlink_metadata(&path).expect("read preview size");
        assert!(meta.is_file(), "Invalid preview {}", path.display());
        bytes += meta.len();
    }
    assert!(bytes <= 245_000, "{} exceeds 245 KB", shots.display());
    bytes
}

fn write_if_changed(path: &Path, content: &str) {
    if fs::read(path).is_ok_and(|existing| existing == content.as_bytes()) {
        return;
    }
    fs::write(path, content).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
}

fn rs_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Ordered map of `key = ["word", ...]` preserving TOML insertion order and validating value types.
struct OrderedStringLists(Vec<(String, Vec<String>)>);

impl<'de> Deserialize<'de> for OrderedStringLists {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MapVisitor;
        impl<'de> serde::de::Visitor<'de> for MapVisitor {
            type Value = OrderedStringLists;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a table mapping keys to string arrays")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut rows = Vec::new();
                while let Some((k, v)) = map.next_entry::<String, Vec<String>>()? {
                    rows.push((k, v));
                }
                Ok(OrderedStringLists(rows))
            }
        }
        deserializer.deserialize_map(MapVisitor)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct BaseCatalog {
    constants: Constants,
    android: AndroidSection,
    search: SearchSection,
    #[serde(default)]
    retired: Vec<Retired>,
    #[serde(default)]
    renamed: Vec<Renamed>,
    #[serde(default)]
    android_const: Vec<AndroidConst>,
    #[serde(default)]
    android_setting: Vec<AndroidSetting>,
    #[serde(default)]
    desktop_setting: Vec<DesktopSetting>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct TopicFile {
    #[serde(default)]
    retired: Vec<Retired>,
    #[serde(default)]
    renamed: Vec<Renamed>,
    #[serde(default)]
    android_const: Vec<AndroidConst>,
    #[serde(default)]
    android_setting: Vec<AndroidSetting>,
    #[serde(default)]
    desktop_setting: Vec<DesktopSetting>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct Constants {
    default_guide_menu_hold_ms: u32,
    guide_hold_ms: Vec<u32>,
    display_scales: Vec<u32>,
    ui_zoom_steps: Vec<u32>,
    control_center_scale_steps: Vec<u32>,
    control_center_automatic: u32,
    overlay_size_steps: Vec<u32>,
    overlay_size_automatic: u32,
    overlay_size_automatic_dense: u32,
    error_correction_percentages: Vec<u8>,
    decode_queue_frames_default: u32,
    quality_min_short_edges: Vec<u32>,
    quality_min_fps: Vec<u32>,
    network_grace_choices_s: Vec<u32>,
    screen_timeout_choices_min: Vec<u32>,
    render_scale_min: u32,
    render_scale_max: u32,
    deadzone_min: u32,
    deadzone_max: u32,
    mic_gain_min: u32,
    mic_gain_max: u32,
    mic_gain_step: u32,
    sharp_color_desktop_keys: Vec<String>,
    sharp_color_android_keys: Vec<String>,
    removed_auto_bitrate_limit_android_keys: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct AndroidSection {
    default_touchscreen_trackpad: bool,
    small_icon_min_sw_dp: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchSection {
    filler: Vec<String>,
    desktop_rows: OrderedStringLists,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct Retired {
    key: String,
    platform: String,
    replacement: String,
    reason: Option<String>,
    in_android_retired_set: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct Renamed {
    old: String,
    new: String,
    platform: String,
    reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct AndroidConst {
    name: String,
    #[serde(rename = "type")]
    ty: String,
    value: Value,
    vis: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct AndroidSetting {
    key: Spanned<String>,
    desktop_key: Option<Spanned<String>>,
    tier: String,
    scope: String,
    search: Option<Vec<String>>,
    advice: Option<String>,
    always_listed: Option<String>,
    category: Option<String>,
    kind: Option<String>,
    picker: Option<Value>,
    shown_only: Option<String>,
    shown_while: Option<Value>,
    xml_default: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct DesktopSetting {
    key: Spanned<String>,
    android_key: Option<Spanned<String>>,
    default_expr: String,
    #[serde(default)]
    override_allowed: bool,
    search: Option<Vec<String>>,
    rust_type: Option<String>,
    scope: Option<String>,
}

struct Entry<T> {
    item: T,
    file: PathBuf,
    raw: String,
    loc: Loc,
}

impl<T> Entry<T> {
    fn span_loc<U>(&self, sp: &Spanned<U>) -> Loc {
        loc_of(&self.file, &self.raw, sp)
    }
}

struct LoadedCatalog {
    cat: BaseCatalog,
    retired: Vec<Retired>,
    renamed: Vec<Renamed>,
    android_settings: Vec<Entry<AndroidSetting>>,
    desktop_settings: Vec<Entry<DesktopSetting>>,
}

fn load_catalog(base: &Path, dir: &Path) -> LoadedCatalog {
    println!("cargo:rerun-if-changed={}", base.display());
    let (mut cat, base_raw) = parse_toml::<BaseCatalog>(base);
    let mut retired = std::mem::take(&mut cat.retired);
    let mut renamed = std::mem::take(&mut cat.renamed);
    let mut android_settings = Vec::new();
    let mut desktop_settings = Vec::new();
    let push_entries = |file: &Path,
                        raw: &str,
                        a_list: Vec<AndroidSetting>,
                        d_list: Vec<DesktopSetting>,
                        a_out: &mut Vec<Entry<AndroidSetting>>,
                        d_out: &mut Vec<Entry<DesktopSetting>>| {
        for item in a_list {
            let loc = loc_of(file, raw, &item.key);
            a_out.push(Entry {
                item,
                file: file.to_path_buf(),
                raw: raw.to_owned(),
                loc,
            });
        }
        for item in d_list {
            let loc = loc_of(file, raw, &item.key);
            d_out.push(Entry {
                item,
                file: file.to_path_buf(),
                raw: raw.to_owned(),
                loc,
            });
        }
    };
    push_entries(
        base,
        &base_raw,
        std::mem::take(&mut cat.android_setting),
        std::mem::take(&mut cat.desktop_setting),
        &mut android_settings,
        &mut desktop_settings,
    );
    if dir.is_dir() {
        println!("cargo:rerun-if-changed={}", dir.display());
        let mut parts: Vec<PathBuf> = fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("read dir {}: {e}", dir.display()))
            .map(|e| e.expect("read dir entry").path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|ext| ext == "toml"))
            .collect();
        parts.sort();
        for part in parts {
            println!("cargo:rerun-if-changed={}", part.display());
            let (topic, raw) = parse_toml::<TopicFile>(&part);
            retired.extend(topic.retired);
            renamed.extend(topic.renamed);
            push_entries(
                &part,
                &raw,
                topic.android_setting,
                topic.desktop_setting,
                &mut android_settings,
                &mut desktop_settings,
            );
        }
    }
    LoadedCatalog {
        cat,
        retired,
        renamed,
        android_settings,
        desktop_settings,
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let dir = Path::new("../../plugins");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut ids = Vec::new();
    let mut total = 0;
    let mut built_in = 0;
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let bytes = preview_bytes(&entry.path());
            total += bytes;
            if id == "own" || BUILT_INS.contains(&id.as_str()) {
                built_in += bytes;
            }
            if id == "own"
                || id == "nightjar"
                || id.len() > 32
                || !id.starts_with(|c: char| c.is_ascii_lowercase())
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            {
                continue;
            }
            let path = entry.path().join("plugin.json");
            if fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() <= 16 * 1024) {
                ids.push(id);
            }
        }
    }
    assert!(
        built_in <= 1_500_000,
        "Built-in plugin previews exceed 1.5 MB"
    );
    assert!(total <= 3_000_000, "Plugin previews exceed 3 MB");
    for id in BUILT_INS {
        assert!(
            ids.iter().any(|entry| entry == id),
            "Nightjar needs client/plugins/{id}/plugin.json as a regular file of at most 16384 bytes"
        );
    }
    ids.sort();
    ids.sort_by_key(|s| {
        BUILT_INS
            .iter()
            .position(|&id| s == id)
            .unwrap_or(BUILT_INS.len())
    });
    let mut table = String::from("&[\n");
    for id in ids {
        table.push_str(&format!(
            r#"("{id}",include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/../../plugins/{id}/plugin.json"))),"#
        ));
        table.push('\n');
    }
    table.push(']');
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    write_if_changed(&out_dir.join("plugins.rs"), &table);
    generate_settings_catalog(&out_dir);
}

fn generate_settings_catalog(out_dir: &Path) {
    let LoadedCatalog {
        cat,
        retired,
        renamed,
        android_settings,
        desktop_settings,
    } = load_catalog(Path::new("settings.toml"), Path::new("settings.d"));
    let c = &cat.constants;

    // Validate unique keys and symmetric android_key <-> desktop_key mappings with exact file:line.
    let mut a_by_key: BTreeMap<&str, &Entry<AndroidSetting>> = BTreeMap::new();
    for entry in &android_settings {
        let k = entry.item.key.get_ref().as_str();
        if let Some(prev) = a_by_key.insert(k, entry) {
            panic!(
                "{}: duplicate android_setting {k:?} (first defined at {})",
                entry.loc, prev.loc
            );
        }
    }
    let mut d_by_key: BTreeMap<&str, &Entry<DesktopSetting>> = BTreeMap::new();
    for entry in &desktop_settings {
        let k = entry.item.key.get_ref().as_str();
        if let Some(prev) = d_by_key.insert(k, entry) {
            panic!(
                "{}: duplicate desktop_setting {k:?} (first defined at {})",
                entry.loc, prev.loc
            );
        }
    }
    for entry in &android_settings {
        if let Some(dk_sp) = &entry.item.desktop_key {
            let dk = dk_sp.get_ref().as_str();
            let loc = entry.span_loc(dk_sp);
            let target = d_by_key
                .get(dk)
                .unwrap_or_else(|| panic!("{loc}: unknown desktop_key {dk:?}"));
            let back = target.item.android_key.as_ref().map(|s| s.get_ref().as_str());
            assert_eq!(
                back,
                Some(entry.item.key.get_ref().as_str()),
                "{loc}: asymmetric desktop_key {dk:?} (target at {})",
                target.loc
            );
        }
    }
    for entry in &desktop_settings {
        if let Some(ak_sp) = &entry.item.android_key {
            let ak = ak_sp.get_ref().as_str();
            let loc = entry.span_loc(ak_sp);
            let target = a_by_key
                .get(ak)
                .unwrap_or_else(|| panic!("{loc}: unknown android_key {ak:?}"));
            let back = target.item.desktop_key.as_ref().map(|s| s.get_ref().as_str());
            assert_eq!(
                back,
                Some(entry.item.key.get_ref().as_str()),
                "{loc}: asymmetric android_key {ak:?} (target at {})",
                target.loc
            );
        }
    }

    let mut lines = vec![
        "use std::ops::RangeInclusive;".to_owned(),
        String::new(),
        format!(
            "pub const ANDROID_SETTING_COUNT: usize = {};",
            android_settings.len()
        ),
        format!(
            "pub const DESKTOP_SETTING_COUNT: usize = {};",
            desktop_settings.len()
        ),
        String::new(),
        format!(
            "pub const DEFAULT_GUIDE_MENU_HOLD_MS: u32 = {};",
            c.default_guide_menu_hold_ms
        ),
    ];

    let push_u32_arr = |lines: &mut Vec<String>, name: &str, vals: &[u32]| {
        let items: Vec<String> = vals.iter().map(u32::to_string).collect();
        lines.push(format!(
            "pub const {name}: [u32; {}] = [{}];",
            vals.len(),
            items.join(", ")
        ));
    };
    push_u32_arr(&mut lines, "GUIDE_HOLD_MS", &c.guide_hold_ms);
    push_u32_arr(&mut lines, "DISPLAY_SCALES", &c.display_scales);
    push_u32_arr(&mut lines, "UI_ZOOM_STEPS", &c.ui_zoom_steps);
    push_u32_arr(
        &mut lines,
        "CONTROL_CENTER_SCALE_STEPS",
        &c.control_center_scale_steps,
    );
    lines.push(format!(
        "pub const CONTROL_CENTER_AUTOMATIC: u32 = {};",
        c.control_center_automatic
    ));
    push_u32_arr(&mut lines, "OVERLAY_SIZE_STEPS", &c.overlay_size_steps);
    lines.push(format!(
        "pub const OVERLAY_SIZE_AUTOMATIC: u32 = {};",
        c.overlay_size_automatic
    ));
    lines.push(format!(
        "pub const OVERLAY_SIZE_AUTOMATIC_DENSE: u32 = {};",
        c.overlay_size_automatic_dense
    ));
    let fec_items: Vec<String> = c
        .error_correction_percentages
        .iter()
        .map(u8::to_string)
        .collect();
    lines.push(format!(
        "pub const ERROR_CORRECTION_PERCENTAGES: [u8; {}] = [{}];",
        c.error_correction_percentages.len(),
        fec_items.join(", ")
    ));
    lines.push(format!(
        "pub const DECODE_QUEUE_FRAMES_DEFAULT: u32 = {};",
        c.decode_queue_frames_default
    ));
    push_u32_arr(
        &mut lines,
        "QUALITY_MIN_SHORT_EDGES",
        &c.quality_min_short_edges,
    );
    push_u32_arr(&mut lines, "QUALITY_MIN_FPS", &c.quality_min_fps);
    push_u32_arr(
        &mut lines,
        "NETWORK_GRACE_CHOICES_S",
        &c.network_grace_choices_s,
    );
    push_u32_arr(
        &mut lines,
        "SCREEN_TIMEOUT_CHOICES_MIN",
        &c.screen_timeout_choices_min,
    );
    lines.push(format!(
        "pub const RENDER_SCALE: RangeInclusive<u32> = {}..={};",
        c.render_scale_min, c.render_scale_max
    ));
    lines.push(format!(
        "pub const DEADZONE: RangeInclusive<u32> = {}..={};",
        c.deadzone_min, c.deadzone_max
    ));
    lines.push(format!(
        "pub const MIC_GAIN: RangeInclusive<u32> = {}..={};",
        c.mic_gain_min, c.mic_gain_max
    ));
    lines.push(format!(
        "pub const MIC_GAIN_STEP: u32 = {};",
        c.mic_gain_step
    ));
    lines.push(format!(
        "pub const SHARP_COLOR_DESKTOP_KEYS: [&str; {}] = [{}];",
        c.sharp_color_desktop_keys.len(),
        c.sharp_color_desktop_keys
            .iter()
            .map(|s| rs_str(s))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    lines.push(format!(
        "pub const SHARP_COLOR_ANDROID_KEYS: [&str; {}] = [{}];",
        c.sharp_color_android_keys.len(),
        c.sharp_color_android_keys
            .iter()
            .map(|s| rs_str(s))
            .collect::<Vec<_>>()
            .join(", ")
    ));

    lines.extend([
        String::new(),
        "#[derive(Clone, Copy, Debug, PartialEq, Eq)]".to_owned(),
        "pub struct RetiredKey { pub key: &'static str, pub replacement: &'static str }".to_owned(),
        "#[derive(Clone, Copy, Debug, PartialEq, Eq)]".to_owned(),
        "pub struct SharedSetting { pub android_key: &'static str, pub desktop_key: &'static str, pub tier: &'static str, pub scope: &'static str }".to_owned(),
        "pub const ANDROID_RETIRED_KEYS: &[RetiredKey] = &[".to_owned(),
    ]);
    for r in retired.iter().filter(|r| r.platform == "android") {
        lines.push(format!(
            "    RetiredKey {{ key: {}, replacement: {} }},",
            rs_str(&r.key),
            rs_str(&r.replacement)
        ));
    }
    lines.push("];".to_owned());
    lines.push("pub const DESKTOP_RETIRED_KEYS: &[RetiredKey] = &[".to_owned());
    for r in retired.iter().filter(|r| r.platform == "desktop") {
        lines.push(format!(
            "    RetiredKey {{ key: {}, replacement: {} }},",
            rs_str(&r.key),
            rs_str(&r.replacement)
        ));
    }
    lines.push("];".to_owned());
    lines.push("pub const ANDROID_RENAMED_KEYS: &[(&str, &str)] = &[".to_owned());
    for r in renamed.iter().filter(|r| r.platform == "android") {
        lines.push(format!("    ({}, {}),", rs_str(&r.old), rs_str(&r.new)));
    }
    lines.push("];".to_owned());
    lines.push("pub const SHARED_SETTINGS: &[SharedSetting] = &[".to_owned());
    for entry in &android_settings {
        if let Some(dk) = &entry.item.desktop_key {
            lines.push(format!(
                "    SharedSetting {{ android_key: {}, desktop_key: {}, tier: {}, scope: {} }},",
                rs_str(entry.item.key.get_ref()),
                rs_str(dk.get_ref()),
                rs_str(&entry.item.tier),
                rs_str(&entry.item.scope)
            ));
        }
    }
    lines.push("];".to_owned());

    lines.push("pub const SEARCH_FILLER: &[&str] = &[".to_owned());
    for w in &cat.search.filler {
        lines.push(format!("    {},", rs_str(w)));
    }
    lines.push("];".to_owned());

    let mut android_search_order: Vec<(&str, Vec<&str>)> = Vec::new();
    let mut android_search_map: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for entry in &android_settings {
        if let Some(words) = &entry.item.search {
            let ws: Vec<&str> = words.iter().map(String::as_str).collect();
            let key = entry.item.key.get_ref().as_str();
            android_search_order.push((key, ws.clone()));
            android_search_map.insert(key, ws);
        }
    }
    let mut desktop_search_order: Vec<(&str, Vec<&str>)> = Vec::new();
    let mut desktop_search_seen: BTreeSet<&str> = BTreeSet::new();
    for entry in &desktop_settings {
        let words = entry
            .item
            .search
            .as_ref()
            .map(|ws| ws.iter().map(String::as_str).collect())
            .or_else(|| {
                entry
                    .item
                    .android_key
                    .as_ref()
                    .and_then(|ak| android_search_map.get(ak.get_ref().as_str()).cloned())
            });
        if let Some(words) = words {
            let key = entry.item.key.get_ref().as_str();
            desktop_search_seen.insert(key);
            desktop_search_order.push((key, words));
        }
    }
    for (k, v) in &cat.search.desktop_rows.0 {
        let words: Vec<&str> = v.iter().map(String::as_str).collect();
        if let Some(existing) = desktop_search_order
            .iter_mut()
            .find(|(ek, _)| ek == &k.as_str())
        {
            existing.1 = words;
        } else {
            desktop_search_order.push((k.as_str(), words));
        }
    }

    let push_words = |lines: &mut Vec<String>, name: &str, entries: &[(&str, Vec<&str>)]| {
        lines.push(format!("pub const {name}: &[(&str, &[&str])] = &["));
        for (k, words) in entries {
            let ws: Vec<String> = words.iter().map(|w| rs_str(w)).collect();
            lines.push(format!("    ({}, &[{}]),", rs_str(k), ws.join(", ")));
        }
        lines.push("];".to_owned());
    };
    push_words(&mut lines, "ANDROID_SEARCH_WORDS", &android_search_order);
    push_words(&mut lines, "DESKTOP_SEARCH_WORDS", &desktop_search_order);

    lines.extend([
        "pub fn is_android_retired(key: &str) -> bool {".to_owned(),
        "    ANDROID_RETIRED_KEYS.iter().any(|r| r.key == key)".to_owned(),
        "}".to_owned(),
        "pub fn is_desktop_retired(key: &str) -> bool {".to_owned(),
        "    DESKTOP_RETIRED_KEYS.iter().any(|r| r.key == key)".to_owned(),
        "}".to_owned(),
        String::new(),
    ]);
    write_if_changed(&out_dir.join("settings_catalog_gen.rs"), &lines.join("\n"));

    // Emit desktop defaults from the same parse so nightjar-desktop-config does not compile or
    // run TOML parsing a second time on the client critical path.
    let mut def_lines = vec![
        "use super::{".to_owned(),
        "    AmdLowLatencyDecode, AnalogScrolling, AudioChannels, CardSize, CodecPreference,".to_owned(),
        "    DecoderPreference, DisplayOutput, ErrorCorrection, FrameGeneration, FramePacing,".to_owned(),
        "    GamepadMenuCombo, GamepadQuitCombo, GraphicsCard, HomeGroup, HomeLayout, HomeOrder,".to_owned(),
        "    HomeSort, HostDisplay, Language, MicEcho, MouseMode, NativeDecoding, OpenOnStart,".to_owned(),
        "    OverlayCorner, OverlayMode, PyroWaveDecoder, QualityMode, ReduceMotion, Renderer, Settings,".to_owned(),
        "    SoundPeriod, SoundQuality, SteamControllerDirect, Theme, Upscaling, VideoScaling, WindowMode,".to_owned(),
        "};".to_owned(),
        "pub use nightjar_policy::settings_catalog_gen::{".to_owned(),
        "    CONTROL_CENTER_SCALE_STEPS, DEADZONE, DISPLAY_SCALES, GUIDE_HOLD_MS, MIC_GAIN,".to_owned(),
        "    MIC_GAIN_STEP, RENDER_SCALE, SHARP_COLOR_DESKTOP_KEYS as SHARP_COLOR_KEYS, UI_ZOOM_STEPS,".to_owned(),
        "};".to_owned(),
        "pub const DESKTOP_SETTING_KEYS: &[&str] = &[".to_owned(),
    ];
    for entry in &desktop_settings {
        def_lines.push(format!("    {},", rs_str(entry.item.key.get_ref())));
    }
    def_lines.push("];".to_owned());
    def_lines.push("pub const DESKTOP_OVERRIDE_KEYS: &[&str] = &[".to_owned());
    for entry in desktop_settings.iter().filter(|e| e.item.override_allowed) {
        def_lines.push(format!("    {},", rs_str(entry.item.key.get_ref())));
    }
    def_lines.push("];".to_owned());
    def_lines.extend([
        "pub(super) fn default_settings() -> Settings {".to_owned(),
        "    Settings {".to_owned(),
        "        assistant_safety: Default::default(),".to_owned(),
    ]);
    for entry in &desktop_settings {
        def_lines.push(format!(
            "        {}: {},",
            entry.item.key.get_ref(),
            entry.item.default_expr
        ));
    }
    def_lines.extend(["    }".to_owned(), "}".to_owned(), String::new()]);
    let defaults_path = out_dir.join("defaults_gen.rs");
    write_if_changed(&defaults_path, &def_lines.join("\n"));
    println!("cargo:defaults_rs={}", defaults_path.display());
}
