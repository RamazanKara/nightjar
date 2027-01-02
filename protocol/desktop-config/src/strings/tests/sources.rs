//! Auto-discovered source inventories for desktop localization tests (`sources` and `marked_only`).
//!
//! Walks `client/protocol/{desktop-ui,desktop,desktop-media,desktop-config,webos,policy,traverse}/src`
//! at test runtime so adding a new UI or stream file never requires editing a hand-kept file list.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Non-UI files inside UI/app trees that are scanned for `tr()`/`trf()`/`en()` and `show_toast()`
/// rather than every bare egui widget literal.
const MARKED_ONLY_OVERRIDES: &[&str] = &[
    "desktop-ui/src/ui/demo/driver.rs",
    "desktop-ui/src/ui/stream_hud/shots.rs",
    "desktop/src/app/launch_probe.rs",
    "desktop/src/app/launcher/helpers.rs",
    "desktop/src/assist.rs",
    "desktop/src/autostream.rs",
    "desktop/src/network_test.rs",
    "desktop/src/power.rs",
    "desktop/src/update_net.rs",
];

/// Top-level `desktop-config` modules whose user-visible strings receive full bare-literal checks.
const CONFIG_FULL_UI: &[&str] = &[
    "desktop-config/src/app_types.rs",
    "desktop-config/src/clips.rs",
    "desktop-config/src/config.rs",
    "desktop-config/src/failure_text.rs",
    "desktop-config/src/gamepad_types.rs",
    "desktop-config/src/performance.rs",
    "desktop-config/src/shortcuts.rs",
    "desktop-config/src/strings.rs",
];

/// Media files that draw overlays, diagnostics, or USB prompts directly and receive full UI checks.
const MEDIA_FULL_UI: &[&str] = &[
    "desktop-media/src/client_commands.rs",
    "desktop-media/src/full_chroma.rs",
    "desktop-media/src/gamepad.rs",
    "desktop-media/src/stream/doctor.rs",
    "desktop-media/src/stream/doctor_v2.rs",
    "desktop-media/src/stream/overlay.rs",
    "desktop-media/src/stream/split.rs",
    "desktop-media/src/stream/stats.rs",
    "desktop-media/src/usb.rs",
    "desktop-media/src/usb/ahead.rs",
    "desktop-media/src/usb/auto.rs",
    "desktop-media/src/usb/plugged.rs",
    "desktop-media/src/usb_linux.rs",
    "desktop-media/src/usb_macos_root.rs",
    "desktop-media/src/usb_windows.rs",
    "desktop-media/src/usb_windows/cli.rs",
];

/// Low-level webOS driver/logging modules that emit diagnostic strings rather than UI prose.
const WEBOS_SKIP_PROSE: &[&str] = &[
    "webos/src/decoder_limit.rs",
    "webos/src/gfx.rs",
    "webos/src/hdr_calibration.rs",
    "webos/src/homebrew.rs",
    "webos/src/input.rs",
    "webos/src/load_watch.rs",
    "webos/src/locale.rs",
    "webos/src/log.rs",
    "webos/src/ndl.rs",
    "webos/src/network.rs",
    "webos/src/phase.rs",
    "webos/src/root_hdr.rs",
    "webos/src/sdl.rs",
    "webos/src/service.rs",
    "webos/src/starfish.rs",
    "webos/src/storage.rs",
    "webos/src/tv_queue.rs",
    "webos/src/video_pipeline.rs",
];

fn is_test_path(rel: &str) -> bool {
    if rel.ends_with("/network_test.rs") {
        return false;
    }
    rel.ends_with("/tests.rs")
        || rel.ends_with("_tests.rs")
        || rel.ends_with("_test.rs")
        || rel.contains("/tests/")
        || rel.contains("_tests/")
        || rel.contains("/strings/")
        || rel == "desktop/src/app/control_center/journey.rs"
        || rel.ends_with("/defaults_gen.rs")
        || rel.ends_with("/settings_catalog_gen.rs")
}

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

fn short_label(crate_name: &str, inside_src: &str) -> String {
    match crate_name {
        "webos" => format!("webos/{inside_src}"),
        "policy" => format!("policy/{inside_src}"),
        "traverse" => format!("traverse/{inside_src}"),
        _ => inside_src.to_owned(),
    }
}

fn has_call_token(source: &str, token: &str) -> bool {
    let mut from = 0;
    while let Some(at) = source[from..].find(token) {
        let start = from + at;
        from = start + token.len();
        let before = source[..start].chars().next_back();
        if !before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') {
            return true;
        }
    }
    false
}

fn has_translation_call(source: &str) -> bool {
    has_call_token(source, "tr(")
        || has_call_token(source, "trf(")
        || has_call_token(source, "en(")
        || has_call_token(source, "show_toast(")
}

fn has_egui_widget_call(source: &str) -> bool {
    source.contains("ui.label(")
        || source.contains("ui.heading(")
        || source.contains("ui.button(")
        || source.contains("ui.checkbox(")
        || source.contains("ui.selectable_label(")
        || source.contains("ui.selectable_value(")
        || source.contains("ui.small(")
        || source.contains("ui.strong(")
        || source.contains("ui.colored_label(")
        || source.contains("egui::Window::new(")
        || source.contains("Window::new(")
}

fn is_full_ui_source(rel: &str, source: &str) -> bool {
    if MARKED_ONLY_OVERRIDES.contains(&rel) {
        return false;
    }
    if MEDIA_FULL_UI.contains(&rel) || CONFIG_FULL_UI.contains(&rel) {
        return true;
    }
    if rel.starts_with("desktop-ui/src/") {
        return true;
    }
    if rel.starts_with("desktop/src/") {
        if rel.starts_with("desktop/src/workstation")
            || rel.starts_with("desktop/src/gui/")
            || rel.starts_with("desktop/src/cli/")
            || rel.starts_with("desktop/src/assist/")
            || rel.starts_with("desktop/src/startup/")
        {
            return false;
        }
        return rel.starts_with("desktop/src/app/")
            || rel.starts_with("desktop/src/hosts/")
            || has_translation_call(source)
            || has_egui_widget_call(source);
    }
    if rel.starts_with("desktop-media/src/") || rel.starts_with("desktop-config/src/") {
        return has_egui_widget_call(source);
    }
    false
}

struct Discovered {
    sources: Vec<(String, String)>,
    marked_only: Vec<(String, String)>,
}

fn discover() -> &'static Discovered {
    static CACHE: OnceLock<Discovered> = OnceLock::new();
    CACHE.get_or_init(|| {
        let proto = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("client/protocol parent");
        let mut sources = Vec::new();
        let mut marked_only = Vec::new();
        for crate_name in [
            "desktop-ui",
            "desktop",
            "desktop-media",
            "desktop-config",
            "webos",
            "policy",
            "traverse",
        ] {
            let src_dir = proto.join(crate_name).join("src");
            let mut files = Vec::new();
            collect_rs(&src_dir, &mut files);
            for path in files {
                let rel = path
                    .strip_prefix(proto)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                if is_test_path(&rel) {
                    continue;
                }
                let Ok(content) = fs::read_to_string(&path) else {
                    continue;
                };
                let inside = rel
                    .strip_prefix(&format!("{crate_name}/src/"))
                    .unwrap_or(&rel);
                let label = short_label(crate_name, inside);
                if is_full_ui_source(&rel, &content) {
                    sources.push((label, content));
                } else if crate_name == "webos" {
                    if !WEBOS_SKIP_PROSE.contains(&rel.as_str()) {
                        marked_only.push((label, content));
                    }
                } else if has_translation_call(&content) {
                    marked_only.push((label, content));
                }
            }
        }
        Discovered {
            sources,
            marked_only,
        }
    })
}

pub(super) fn sources() -> &'static [(String, String)] {
    &discover().sources
}

pub(super) fn marked_only() -> &'static [(String, String)] {
    &discover().marked_only
}
