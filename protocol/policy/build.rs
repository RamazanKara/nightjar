//! Embed only reviewed plugin.json files and generate `settings_catalog_gen.rs` and
//! `defaults_gen.rs` from `settings.toml` (plus `settings.d/*.toml`) using the `toml` crate.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::{env, fs};
use toml::{Table, Value};

static SOURCES: OnceLock<Vec<(PathBuf, String)>> = OnceLock::new();

fn key_loc(t: &Table, key: &str) -> String {
    let ctx = t.get("key").and_then(Value::as_str);
    find_key_loc(SOURCES.get().map(Vec::as_slice).unwrap_or(&[]), key, ctx)
}

const BUILT_INS: [&str; 5] = ["showcase", "panorama", "almanac", "high-score", "ledger"];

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

fn parse_toml_file(path: &Path) -> (Table, String) {
    let raw = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let tbl = toml::from_str::<Table>(&raw).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    (tbl, raw)
}

fn merge_table(dst: &mut Table, src: Table, file: &Path) {
    for (k, v) in src {
        match (dst.get_mut(&k), v) {
            (Some(Value::Array(arr)), Value::Array(more)) => arr.extend(more),
            (Some(Value::Table(sub)), Value::Table(more)) => merge_table(sub, more, file),
            (Some(_), _) => panic!("{}: duplicate key {k:?}", file.display()),
            (None, val) => {
                dst.insert(k, val);
            }
        }
    }
}

fn find_key_loc(files: &[(PathBuf, String)], key: &str, context_key: Option<&str>) -> String {
    for (path, raw) in files {
        let mut in_context = context_key.is_none();
        for (idx, line) in raw.lines().enumerate() {
            let trimmed = line.trim_start();
            if let Some(ctx) = context_key
                && trimmed.starts_with("key =")
            {
                in_context = trimmed.contains(&format!("\"{ctx}\""));
            }
            if in_context
                && trimmed.starts_with(key)
                && trimmed[key.len()..].trim_start().starts_with('=')
            {
                return format!("{}:{}", path.display(), idx + 1);
            }
        }
    }
    files
        .first()
        .map(|(p, _)| format!("{}:1", p.display()))
        .unwrap_or_else(|| "settings.toml:1".to_owned())
}

fn load_split(base: &Path, dir: &Path) -> (Table, Vec<(PathBuf, String)>) {
    println!("cargo:rerun-if-changed={}", base.display());
    let (mut cat, base_raw) = parse_toml_file(base);
    let mut files = vec![(base.to_path_buf(), base_raw)];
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
            let (sub, raw) = parse_toml_file(&part);
            merge_table(&mut cat, sub, &part);
            files.push((part, raw));
        }
    }
    (cat, files)
}

fn req_table<'a>(t: &'a Table, key: &str) -> &'a Table {
    t.get(key)
        .and_then(Value::as_table)
        .unwrap_or_else(|| panic!("{}: expected table for key {key:?}", key_loc(t, key)))
}

fn req_array<'a>(t: &'a Table, key: &str) -> &'a [Value] {
    t.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_else(|| panic!("{}: expected array for key {key:?}", key_loc(t, key)))
}

fn req_tables<'a>(t: &'a Table, key: &str) -> Vec<&'a Table> {
    req_array(t, key)
        .iter()
        .map(|v| {
            v.as_table().unwrap_or_else(|| {
                panic!(
                    "{}: expected table in array {key:?}, got {v:?}",
                    key_loc(t, key)
                )
            })
        })
        .collect()
}

fn req_str<'a>(t: &'a Table, key: &str) -> &'a str {
    t.get(key)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{}: expected string for key {key:?}", key_loc(t, key)))
}

fn opt_str<'a>(t: &'a Table, key: &str) -> Option<&'a str> {
    match t.get(key) {
        None => None,
        Some(v) => Some(v.as_str().unwrap_or_else(|| {
            panic!(
                "{}: expected string for optional key {key:?}, got {v:?}",
                key_loc(t, key)
            )
        })),
    }
}

fn req_int(t: &Table, key: &str) -> i64 {
    t.get(key)
        .and_then(Value::as_integer)
        .unwrap_or_else(|| panic!("{}: expected integer for key {key:?}", key_loc(t, key)))
}

fn bool_or(t: &Table, key: &str, default: bool) -> bool {
    match t.get(key) {
        None => default,
        Some(v) => v.as_bool().unwrap_or_else(|| {
            panic!(
                "{}: expected bool for key {key:?}, got {v:?}",
                key_loc(t, key)
            )
        }),
    }
}

fn req_str_vec<'a>(t: &'a Table, key: &str) -> Vec<&'a str> {
    req_array(t, key)
        .iter()
        .map(|v| {
            v.as_str().unwrap_or_else(|| {
                panic!(
                    "{}: expected string in array {key:?}, got {v:?}",
                    key_loc(t, key)
                )
            })
        })
        .collect()
}

fn opt_str_vec<'a>(t: &'a Table, key: &str) -> Option<Vec<&'a str>> {
    t.get(key).map(|v| {
        v.as_array()
            .unwrap_or_else(|| {
                panic!(
                    "{}: expected array for key {key:?}, got {v:?}",
                    key_loc(t, key)
                )
            })
            .iter()
            .map(|item| {
                item.as_str().unwrap_or_else(|| {
                    panic!(
                        "{}: expected string in array {key:?}, got {item:?}",
                        key_loc(t, key)
                    )
                })
            })
            .collect()
    })
}

fn req_u32_vec(t: &Table, key: &str) -> Vec<u32> {
    req_array(t, key)
        .iter()
        .map(|v| {
            let n = v.as_integer().unwrap_or_else(|| {
                panic!(
                    "{}: expected integer in array {key:?}, got {v:?}",
                    key_loc(t, key)
                )
            });
            u32::try_from(n)
                .unwrap_or_else(|_| panic!("{}: u32 out of range in {key:?}: {n}", key_loc(t, key)))
        })
        .collect()
}

fn main() {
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
        table.push_str(&format!(r#"("{id}",include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/../../plugins/{id}/plugin.json"))),"#));
        table.push('\n');
    }
    table.push(']');
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    write_if_changed(&out_dir.join("plugins.rs"), &table);
    generate_settings_catalog(&out_dir);
}

fn generate_settings_catalog(out_dir: &Path) {
    let (cat, files) = load_split(Path::new("settings.toml"), Path::new("settings.d"));
    let _ = SOURCES.set(files);
    let c = req_table(&cat, "constants");
    let android_settings = req_tables(&cat, "android_setting");
    let desktop_settings = req_tables(&cat, "desktop_setting");

    // Validate unique keys and symmetric android_key <-> desktop_key mappings.
    let mut a_by_key: BTreeMap<&str, &Table> = BTreeMap::new();
    for s in &android_settings {
        let k = req_str(s, "key");
        assert!(
            a_by_key.insert(k, *s).is_none(),
            "duplicate android_setting {k:?}"
        );
    }
    let mut d_by_key: BTreeMap<&str, &Table> = BTreeMap::new();
    for s in &desktop_settings {
        let k = req_str(s, "key");
        assert!(
            d_by_key.insert(k, *s).is_none(),
            "duplicate desktop_setting {k:?}"
        );
    }
    for s in &android_settings {
        if let Some(dk) = opt_str(s, "desktop_key") {
            let back = opt_str(
                d_by_key
                    .get(dk)
                    .unwrap_or_else(|| panic!("unknown desktop_key {dk:?}")),
                "android_key",
            );
            assert_eq!(back, Some(req_str(s, "key")), "asymmetric desktop_key {dk:?}");
        }
    }
    for s in &desktop_settings {
        if let Some(ak) = opt_str(s, "android_key") {
            let back = opt_str(
                a_by_key
                    .get(ak)
                    .unwrap_or_else(|| panic!("unknown android_key {ak:?}")),
                "desktop_key",
            );
            assert_eq!(back, Some(req_str(s, "key")), "asymmetric android_key {ak:?}");
        }
    }

    let retired = req_tables(&cat, "retired");
    let renamed = req_tables(&cat, "renamed");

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
            req_int(c, "default_guide_menu_hold_ms")
        ),
    ];

    let push_u32_arr = |lines: &mut Vec<String>, name: &str, vals: Vec<u32>| {
        let items: Vec<String> = vals.iter().map(u32::to_string).collect();
        lines.push(format!(
            "pub const {name}: [u32; {}] = [{}];",
            vals.len(),
            items.join(", ")
        ));
    };
    push_u32_arr(&mut lines, "GUIDE_HOLD_MS", req_u32_vec(c, "guide_hold_ms"));
    push_u32_arr(&mut lines, "DISPLAY_SCALES", req_u32_vec(c, "display_scales"));
    push_u32_arr(&mut lines, "UI_ZOOM_STEPS", req_u32_vec(c, "ui_zoom_steps"));
    push_u32_arr(
        &mut lines,
        "CONTROL_CENTER_SCALE_STEPS",
        req_u32_vec(c, "control_center_scale_steps"),
    );
    lines.push(format!(
        "pub const CONTROL_CENTER_AUTOMATIC: u32 = {};",
        req_int(c, "control_center_automatic")
    ));
    push_u32_arr(
        &mut lines,
        "OVERLAY_SIZE_STEPS",
        req_u32_vec(c, "overlay_size_steps"),
    );
    lines.push(format!(
        "pub const OVERLAY_SIZE_AUTOMATIC: u32 = {};",
        req_int(c, "overlay_size_automatic")
    ));
    lines.push(format!(
        "pub const OVERLAY_SIZE_AUTOMATIC_DENSE: u32 = {};",
        req_int(c, "overlay_size_automatic_dense")
    ));
    let fec = req_u32_vec(c, "error_correction_percentages");
    let fec_items: Vec<String> = fec.iter().map(u32::to_string).collect();
    lines.push(format!(
        "pub const ERROR_CORRECTION_PERCENTAGES: [u8; {}] = [{}];",
        fec.len(),
        fec_items.join(", ")
    ));
    lines.push(format!(
        "pub const DECODE_QUEUE_FRAMES_DEFAULT: u32 = {};",
        req_int(c, "decode_queue_frames_default")
    ));
    push_u32_arr(
        &mut lines,
        "QUALITY_MIN_SHORT_EDGES",
        req_u32_vec(c, "quality_min_short_edges"),
    );
    push_u32_arr(&mut lines, "QUALITY_MIN_FPS", req_u32_vec(c, "quality_min_fps"));
    push_u32_arr(
        &mut lines,
        "NETWORK_GRACE_CHOICES_S",
        req_u32_vec(c, "network_grace_choices_s"),
    );
    push_u32_arr(
        &mut lines,
        "SCREEN_TIMEOUT_CHOICES_MIN",
        req_u32_vec(c, "screen_timeout_choices_min"),
    );
    lines.push(format!(
        "pub const RENDER_SCALE: RangeInclusive<u32> = {}..={};",
        req_int(c, "render_scale_min"),
        req_int(c, "render_scale_max")
    ));
    lines.push(format!(
        "pub const DEADZONE: RangeInclusive<u32> = {}..={};",
        req_int(c, "deadzone_min"),
        req_int(c, "deadzone_max")
    ));
    lines.push(format!(
        "pub const MIC_GAIN: RangeInclusive<u32> = {}..={};",
        req_int(c, "mic_gain_min"),
        req_int(c, "mic_gain_max")
    ));
    lines.push(format!(
        "pub const MIC_GAIN_STEP: u32 = {};",
        req_int(c, "mic_gain_step")
    ));
    let sc_d = req_str_vec(c, "sharp_color_desktop_keys");
    lines.push(format!(
        "pub const SHARP_COLOR_DESKTOP_KEYS: [&str; {}] = [{}];",
        sc_d.len(),
        sc_d.iter().map(|s| rs_str(s)).collect::<Vec<_>>().join(", ")
    ));
    let sc_a = req_str_vec(c, "sharp_color_android_keys");
    lines.push(format!(
        "pub const SHARP_COLOR_ANDROID_KEYS: [&str; {}] = [{}];",
        sc_a.len(),
        sc_a.iter().map(|s| rs_str(s)).collect::<Vec<_>>().join(", ")
    ));

    lines.extend([
        String::new(),
        "#[derive(Clone, Copy, Debug, PartialEq, Eq)]".to_owned(),
        "pub struct RetiredKey { pub key: &'static str, pub replacement: &'static str }".to_owned(),
        "#[derive(Clone, Copy, Debug, PartialEq, Eq)]".to_owned(),
        "pub struct SharedSetting { pub android_key: &'static str, pub desktop_key: &'static str, pub tier: &'static str, pub scope: &'static str }".to_owned(),
        "pub const ANDROID_RETIRED_KEYS: &[RetiredKey] = &[".to_owned(),
    ]);
    for r in retired.iter().filter(|r| req_str(r, "platform") == "android") {
        lines.push(format!(
            "    RetiredKey {{ key: {}, replacement: {} }},",
            rs_str(req_str(r, "key")),
            rs_str(req_str(r, "replacement"))
        ));
    }
    lines.push("];".to_owned());
    lines.push("pub const DESKTOP_RETIRED_KEYS: &[RetiredKey] = &[".to_owned());
    for r in retired.iter().filter(|r| req_str(r, "platform") == "desktop") {
        lines.push(format!(
            "    RetiredKey {{ key: {}, replacement: {} }},",
            rs_str(req_str(r, "key")),
            rs_str(req_str(r, "replacement"))
        ));
    }
    lines.push("];".to_owned());
    lines.push("pub const ANDROID_RENAMED_KEYS: &[(&str, &str)] = &[".to_owned());
    for r in renamed.iter().filter(|r| req_str(r, "platform") == "android") {
        lines.push(format!(
            "    ({}, {}),",
            rs_str(req_str(r, "old")),
            rs_str(req_str(r, "new"))
        ));
    }
    lines.push("];".to_owned());
    lines.push("pub const SHARED_SETTINGS: &[SharedSetting] = &[".to_owned());
    for s in &android_settings {
        if let Some(dk) = opt_str(s, "desktop_key") {
            lines.push(format!(
                "    SharedSetting {{ android_key: {}, desktop_key: {}, tier: {}, scope: {} }},",
                rs_str(req_str(s, "key")),
                rs_str(dk),
                rs_str(req_str(s, "tier")),
                rs_str(req_str(s, "scope"))
            ));
        }
    }
    lines.push("];".to_owned());

    let search = req_table(&cat, "search");
    lines.push("pub const SEARCH_FILLER: &[&str] = &[".to_owned());
    for w in req_str_vec(search, "filler") {
        lines.push(format!("    {},", rs_str(w)));
    }
    lines.push("];".to_owned());

    let mut android_search_order: Vec<(&str, Vec<&str>)> = Vec::new();
    let mut android_search_map: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for s in &android_settings {
        if let Some(words) = opt_str_vec(s, "search") {
            android_search_order.push((req_str(s, "key"), words.clone()));
            android_search_map.insert(req_str(s, "key"), words);
        }
    }
    let mut desktop_search_order: Vec<(&str, Vec<&str>)> = Vec::new();
    let mut desktop_search_seen: BTreeSet<&str> = BTreeSet::new();
    for s in &desktop_settings {
        let words = opt_str_vec(s, "search").or_else(|| {
            opt_str(s, "android_key").and_then(|ak| android_search_map.get(ak).cloned())
        });
        if let Some(words) = words {
            desktop_search_seen.insert(req_str(s, "key"));
            desktop_search_order.push((req_str(s, "key"), words));
        }
    }
    for (k, v) in req_table(search, "desktop_rows") {
        let words: Vec<&str> = v
            .as_array()
            .unwrap_or_else(|| panic!("expected array in search.desktop_rows.{k}"))
            .iter()
            .map(|item| {
                item.as_str()
                    .unwrap_or_else(|| panic!("expected string in search.desktop_rows.{k}"))
            })
            .collect();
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
        "    SoundPeriod, SteamControllerDirect, Theme, Upscaling, VideoScaling, WindowMode,".to_owned(),
        "};".to_owned(),
        "pub use nightjar_policy::settings_catalog_gen::{".to_owned(),
        "    CONTROL_CENTER_SCALE_STEPS, DEADZONE, DISPLAY_SCALES, GUIDE_HOLD_MS, MIC_GAIN,".to_owned(),
        "    MIC_GAIN_STEP, RENDER_SCALE, SHARP_COLOR_DESKTOP_KEYS as SHARP_COLOR_KEYS, UI_ZOOM_STEPS,".to_owned(),
        "};".to_owned(),
        "pub const DESKTOP_SETTING_KEYS: &[&str] = &[".to_owned(),
    ];
    for s in &desktop_settings {
        def_lines.push(format!("    {},", rs_str(req_str(s, "key"))));
    }
    def_lines.push("];".to_owned());
    def_lines.push("pub const DESKTOP_OVERRIDE_KEYS: &[&str] = &[".to_owned());
    for s in desktop_settings
        .iter()
        .filter(|s| bool_or(s, "override_allowed", false))
    {
        def_lines.push(format!("    {},", rs_str(req_str(s, "key"))));
    }
    def_lines.push("];".to_owned());
    def_lines.extend([
        "pub(super) fn default_settings() -> Settings {".to_owned(),
        "    Settings {".to_owned(),
        "        assistant_safety: Default::default(),".to_owned(),
    ]);
    for s in &desktop_settings {
        def_lines.push(format!(
            "        {}: {},",
            req_str(s, "key"),
            req_str(s, "default_expr")
        ));
    }
    def_lines.extend(["    }".to_owned(), "}".to_owned(), String::new()]);
    let defaults_path = out_dir.join("defaults_gen.rs");
    write_if_changed(&defaults_path, &def_lines.join("\n"));
    println!("cargo:defaults_rs={}", defaults_path.display());
}
