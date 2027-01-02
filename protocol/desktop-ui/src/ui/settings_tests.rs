//! The settings page as people use it: sections and their folds, search, reset to default and the
//! PC and game layers, driven through whole frames like the launcher's other tests.

use super::*;
use crate::config::FramePacing;
use crate::ui::settings::{simple_apply, simple_caps, simple_state};
use nightjar_policy::choices::LowerBitrate;
use nightjar_policy::presets::{self, Preset};
use nightjar_policy::simple_profile as simple;

/// Main settings at their defaults but `changed`, on a tall window where a section never scrolls,
/// with "More settings" chosen and Video open: the whole list of sections and the rows most of
/// these tests are about. `fresh_settings` is the page as a first visit finds it.
fn settings_with(changed: Settings) -> Frames {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = vec2(1280.0, 4000.0);
    f.l.settings = changed;
    f.l.settings_view.rail_more = true;
    f.l.settings_view.section = "Video";
    f.l.go(Screen::Settings);
    f.settle();
    f
}

/// Main settings as a first visit finds them, at `width`.
fn fresh_settings(width: f32) -> Frames {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = vec2(width, 4000.0);
    f.l.go(Screen::Settings);
    f.settle();
    f
}

/// On a narrow window the list of sections comes first: opens `section` from it. Beside the rows it is
/// open already.
fn open_page(f: &mut Frames, section: &str) {
    if f.l.settings_view.stacked && !f.l.settings_view.page_open {
        click_text(f, section);
        assert!(f.l.settings_view.page_open, "{section} opens its page");
    }
}

/// The entries of the list of sections, beside the rows or a page of its own, top to bottom: the
/// sections, Profiles and "More settings". The page's own title is not one of them.
fn rail_entries(f: &Frames) -> Vec<&str> {
    let named = |t: &str| SETTINGS_SECTIONS.contains(&t) || t == "Profiles" || t == "More settings";
    let small = f
        .placed
        .iter()
        .filter(|(t, ..)| named(t))
        .map(|p| p.1.height())
        .fold(f32::MAX, f32::min);
    // The title is the open section's name again, in the page title's size.
    let mut entries: Vec<(&str, Rect)> = f
        .placed
        .iter()
        .filter(|(t, r, _)| named(t) && r.height() < small * 1.3)
        .map(|(t, r, _)| (t.as_str(), *r))
        .collect();
    entries.sort_by(|a, b| {
        (a.1.top(), a.1.left())
            .partial_cmp(&(b.1.top(), b.1.left()))
            .unwrap()
    });
    entries.dedup_by(|a, b| a.0 == b.0);
    entries.into_iter().map(|e| e.0).collect()
}

const RAIL_SIMPLE: [&str; 7] = [
    "Quick settings",
    "Controller",
    "Mouse & keyboard",
    "Audio",
    "App",
    "AI assistant",
    "More settings",
];
/// The list unfolded at the defaults: Debug is listed only on request
/// (`debug_is_listed_on_request_or_while_a_debug_setting_is_changed`).
const RAIL_ALL: [&str; 12] = [
    "Quick settings",
    "Controller",
    "Mouse & keyboard",
    "Audio",
    "App",
    "AI assistant",
    "More settings",
    "Profiles",
    "Video",
    "Display & image",
    "Streaming",
    "Expert",
];

/// Opens every section's fold, as its "More … settings" row does.
/// The pointer goes over a row, which says its hint then.
fn point_at(f: &mut Frames, row: &str) {
    let at = f
        .placed
        .iter()
        .find(|(text, ..)| text == row)
        .unwrap_or_else(|| panic!("no row {row}: {:?}", f.drawn))
        .1;
    f.frame(vec![egui::Event::PointerMoved(at.center())]);
    f.settle();
}

fn open_folds(f: &mut Frames) {
    f.l.settings_view.more = [true; crate::ui::settings::SECTION_COUNT];
    f.settle();
}

/// The open section's fold row as the last frame wrote it, if it has one.
fn fold_words(f: &Frames) -> Option<String> {
    f.drawn
        .iter()
        .find(|t| {
            (t.starts_with("More ") || t.starts_with("Fewer "))
                && t.contains(" settings")
                && *t != "More settings"
        })
        .cloned()
}

/// The rows the last frame drew that hold a setting, by their first key (action rows left out).
fn setting_keys(f: &Frames) -> Vec<&'static str> {
    f.l.settings_view
        .drawn
        .iter()
        .map(|(key, _)| *key)
        .filter(|key| !ACTION_ROWS.contains(key))
        .collect()
}

/// The words right of the row labelled `label`: its control's, and nothing of another row.
/// The words drawn to the right of the setting row labelled `label` (its control value / Reset).
/// Picks the last matching label that carries controls to its right so visual preview chips above
/// the rows (such as `HDR`) do not shadow the setting row underneath.
fn row_words<'f>(f: &'f Frames, label: &str) -> Vec<&'f str> {
    let words_for = |at: Rect| -> Vec<&'f str> {
        f.placed
            .iter()
            .filter(|(t, r, _)| t != label && in_row(f, at, *r))
            .map(|(t, ..)| t.as_str())
            .collect()
    };
    let matches: Vec<Rect> = f
        .placed
        .iter()
        .filter(|(t, ..)| t == label)
        .map(|(_, r, _)| *r)
        .collect();
    assert!(!matches.is_empty(), "{label} is not drawn: {:?}", f.drawn);
    matches
        .iter()
        .rev()
        .map(|&at| words_for(at))
        .find(|w| !w.is_empty())
        .unwrap_or_default()
}

/// Where the words of the row labelled at `label` have their middle: the control stands level with all of
/// them, the hint, the note and where the value is from included.
fn row_middle(f: &Frames, label: Rect) -> f32 {
    let mut words = label;
    let mut lines: Vec<Rect> = f
        .placed
        .iter()
        .map(|p| p.1)
        .filter(|r| (r.left() - label.left()).abs() < 1.0 && r.top() >= label.bottom() - 1.0)
        .collect();
    lines.sort_by(|a, b| a.top().total_cmp(&b.top()));
    for line in lines {
        if line.top() > words.bottom() + 4.0 {
            break;
        }
        words = words.union(line);
    }
    words.center().y
}

/// Whether `value` stands in the row labelled at `label`.
fn in_row(f: &Frames, label: Rect, value: Rect) -> bool {
    let y = value.center().y;
    value.left() > label.right()
        && ((y - label.center().y).abs() < 32.0 || (y - row_middle(f, label)).abs() < 24.0)
}

/// Clicks `text` in the row labelled `label`: its value, which opens its list.
fn click_value(f: &mut Frames, label: &str, text: &str) -> Vec<Command> {
    let rows: Vec<Rect> = f
        .placed
        .iter()
        .filter(|(t, ..)| t == label)
        .map(|(_, r, _)| *r)
        .collect();
    assert!(!rows.is_empty(), "{label} is not drawn: {:?}", f.drawn);
    let at = rows
        .iter()
        .rev()
        .find_map(|row| {
            f.placed
                .iter()
                .find(|(t, r, _)| t == text && in_row(f, *row, *r))
                .map(|(_, r, _)| r.center())
        })
        .unwrap_or_else(|| panic!("{text:?} is not in {label}: {:?}", row_words(f, label)));
    f.click_at(at, egui::PointerButton::Primary)
}

/// Clicks the last `text` drawn: an open list's entry rather than a row's value.
fn click_last(f: &mut Frames, text: &str) -> Vec<Command> {
    let at = f
        .placed
        .iter()
        .rev()
        .find(|(t, ..)| t == text)
        .unwrap_or_else(|| panic!("{text:?} is not drawn: {:?}", f.drawn))
        .1
        .center();
    f.click_at(at, egui::PointerButton::Primary)
}

/// The stops of the line in the row labelled `label`: their words, whether each is the marked one, and
/// where they are.
fn stops(f: &mut Frames, label: &str) -> Vec<(String, bool, Rect)> {
    f.ctx.enable_accesskit();
    f.frame(Vec::new());
    let name = format!("{label}: ");
    let nodes = &f.access.as_ref().expect("AccessKit is on").nodes;
    nodes
        .iter()
        .filter(|(_, node)| node.role() == egui::Role::RadioButton)
        .filter_map(|(_, node)| {
            let words = node.label()?.strip_prefix(&name)?;
            let at = node.bounds().expect("laid out");
            let at = Rect::from_min_max(
                pos2(at.x0 as f32, at.y0 as f32),
                pos2(at.x1 as f32, at.y1 as f32),
            );
            let on = node.toggled() == Some(egui::accesskit::Toggled::True);
            Some((words.to_owned(), on, at))
        })
        .collect()
}

/// The marked stop of the line in the row labelled `label`; None while the settings match none.
fn marked_stop(f: &mut Frames, label: &str) -> Option<String> {
    let stops = stops(f, label);
    assert!(!stops.is_empty(), "{label} has no line: {:?}", f.drawn);
    let mut marked = stops.into_iter().filter(|(_, on, _)| *on);
    let first = marked.next().map(|(words, ..)| words);
    assert!(marked.next().is_none(), "{label}: one stop at most");
    first
}

/// Clicks the stop `words` of the line in the row labelled `label`.
fn click_stop(f: &mut Frames, label: &str, words: &str) -> Vec<Command> {
    let stops = stops(f, label);
    let at = stops
        .iter()
        .find(|(name, ..)| name == words)
        .unwrap_or_else(|| panic!("{words:?} is not on {label}: {stops:?}"))
        .2
        .center();
    f.click_at(at, egui::PointerButton::Primary)
}

/// Clicks the Reset of the row labelled `label` whose line stands under its name; false where it has none.
fn reset_line(f: &mut Frames, label: &str) -> bool {
    let stops = stops(f, label);
    let line = stops
        .iter()
        .map(|(.., at)| *at)
        .reduce(|a, b| a | b)
        .unwrap_or_else(|| panic!("{label} has no line: {:?}", f.drawn));
    let at = f
        .placed
        .iter()
        .find(|(t, at, _)| t == "Reset" && line.y_range().contains(at.center().y))
        .map(|(_, at, _)| at.center());
    if let Some(at) = at {
        f.click_at(at, egui::PointerButton::Primary);
    }
    at.is_some()
}

/// Presses `key` until focus lands on the widget drawn with `text`. False when it never does.
fn focus_to(f: &mut Frames, key: Key, text: &str) -> bool {
    for _ in 0..16 {
        f.press(key);
        let focused = f
            .ctx
            .memory(|m| m.focused())
            .and_then(|id| f.ctx.read_response(id))
            .map(|r| r.rect);
        let at = f
            .placed
            .iter()
            .find(|(t, ..)| t == text)
            .map(|p| p.1.center());
        if focused.zip(at).is_some_and(|(r, at)| r.contains(at)) {
            return true;
        }
    }
    false
}

/// Main settings like `settings_with`, with the AccessKit tree on.
fn settings_read_with(changed: Settings) -> Frames {
    let mut f = settings_with(changed);
    f.ctx.enable_accesskit();
    f.settle();
    f
}

/// These PCs, each paired or not and answering or not, every one with both network tests.
fn network_test_pcs(pcs: &[(&str, bool, Reach)]) -> Hosts {
    let answer = nightjar_policy::http::ServerInfo::parse("<root status_code=\"200\"><uniqueid>uid</uniqueid><state>SUNSHINE_SERVER_FREE</state>\
        <PairStatus>1</PairStatus><RustHostVersion>3.0.0</RustHostVersion><MaxVideoPacket>8192</MaxVideoPacket><PyroWaveBandwidthProbeBytes>33554432</PyroWaveBandwidthProbeBytes>\
        <PyroWaveUdpProbeVersion>1</PyroWaveUdpProbeVersion><PyroWaveUdpHandshakeVersion>1</PyroWaveUdpHandshakeVersion>\
        <PyroWaveUdpProbeBurstVersion>1</PyroWaveUdpProbeBurstVersion><PyroWaveWireBudgetVersion>1</PyroWaveWireBudgetVersion></root>", 47989).expect("the answer parses");
    let mut hosts = Hosts::without_discovery(
        pcs.iter()
            .map(|(name, paired, _)| record(name, *paired, false))
            .collect(),
        Arc::new(|| {}),
    );
    for (host, (.., reach)) in hosts.list.iter_mut().zip(pcs) {
        (host.reach, host.info) = (*reach, Some(answer.clone()));
    }
    hosts
}

/// The main settings with `pcs` (see `network_test_pcs`), every fold open, on a tall window.
fn settings_with_pcs(pcs: &[(&str, bool, Reach)]) -> Frames {
    let mut f = settings_read_with(Settings::default());
    f.hosts = network_test_pcs(pcs);
    open_folds(&mut f);
    f
}

fn in_section(f: &mut Frames, section: &'static str) {
    f.l.settings_view.section = section;
    f.settle();
}

fn click_customized(f: &mut Frames) {
    click_text(f, "Customized only");
}

/// The Graphics card row is drawn only on a Windows PC with two GPUs.
fn graphics_card_here() -> bool {
    #[cfg(windows)]
    {
        (crate::platform_hooks::hooks().gpu_pair)().is_some()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[path = "settings_tests/compact_metrics_tests.rs"]
mod compact_metrics_tests;
#[path = "settings_tests/controller_layers_tests.rs"]
mod controller_layers_tests;
#[path = "settings_tests/controller_test_tests.rs"]
mod controller_test_tests;
#[path = "settings_tests/interactive_limits_tests.rs"]
mod interactive_limits_tests;
#[path = "settings_tests/interactive_shots.rs"]
mod interactive_shots;
#[path = "settings_tests/interactive_tests.rs"]
mod interactive_tests;
#[path = "settings_tests/mac_keys_mic.rs"]
mod mac_keys_mic;
#[path = "settings_tests/network_and_layout_tests.rs"]
mod network_and_layout_tests;
#[path = "settings_tests/overrides_and_vrr_tests.rs"]
mod overrides_and_vrr_tests;
#[path = "settings_tests/own_preset_tests.rs"]
mod own_preset_tests;
#[path = "settings_tests/presets_and_display_tests.rs"]
mod presets_and_display_tests;
#[path = "settings_tests/preview_tests.rs"]
mod preview_tests;
#[path = "settings_tests/profile_values_tests.rs"]
mod profile_values_tests;
#[path = "settings_tests/scoped_profiles_tests.rs"]
mod scoped_profiles_tests;
#[path = "settings_tests/screen_rest_tests.rs"]
mod screen_rest_tests;
#[path = "settings_tests/simple_and_debug_tests.rs"]
mod simple_and_debug_tests;
#[path = "settings_tests/customized_and_assistant_tests.rs"]
mod customized_and_assistant_tests;
#[path = "settings_tests/rail_and_folds_tests.rs"]
mod rail_and_folds_tests;
#[path = "settings_tests/scopes_and_navigation_tests.rs"]
mod scopes_and_navigation_tests;
#[path = "settings_tests/search_and_hints_tests.rs"]
mod search_and_hints_tests;
#[path = "settings_tests/tv_and_overlay_tests.rs"]
mod tv_and_overlay_tests;
