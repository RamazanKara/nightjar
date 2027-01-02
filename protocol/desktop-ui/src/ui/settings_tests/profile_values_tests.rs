//! The main settings while a profile is in use: its values stand at the settings it sets, and a change
//! there is the profile's (nightjar#525).

use super::*;
use crate::ui::settings::{DrawnRow, page_offers, written_by};

/// The main settings with `own` as the profile Quality in use, every fold open.
fn with_quality(main: Settings, own: &str) -> (Frames, u64) {
    let mut f = settings_with(main);
    let own = serde_json::from_str(own).unwrap();
    let quality = f.l.profiles.create("Quality", own).unwrap();
    f.l.profiles.active = Some(quality);
    open_folds(&mut f);
    (f, quality)
}

fn own(f: &Frames) -> serde_json::Value {
    serde_json::to_value(&f.l.profiles.entries[0].settings).unwrap()
}

#[test]
fn the_values_of_the_profile_in_use_stand_at_their_settings() {
    let main = Settings {
        bitrate_kbps: 0,
        ..Settings::default()
    };
    let (mut f, _) = with_quality(
        main.clone(),
        r#"{"width":1920,"height":1200,"native_scale":100,"fps":90,"codec":"Av1","hdr":true}"#,
    );
    let screen = f.l.display;
    let native = format!("Native ({} × {})", screen.width, screen.height);
    assert!(
        row_words(&f, "Resolution").contains(&"1920 × 1200"),
        "{:?}",
        f.drawn
    );
    assert!(row_words(&f, "Frame rate").contains(&"90 fps"));
    assert!(shows(
        &f,
        &format!("Otherwise {native} · Changes here are saved in the profile.")
    ));
    let from = |f: &Frames| {
        f.drawn
            .iter()
            .filter(|t| *t == "From profile Quality")
            .count()
    };
    assert_eq!(from(&f), 3, "resolution, frame rate and HDR: {:?}", f.drawn);
    in_section(&mut f, "Expert");
    assert!(
        row_words(&f, "Video codec").contains(&"AV1"),
        "{:?}",
        f.drawn
    );
    assert_eq!(from(&f), 1);
    in_section(&mut f, "Quick settings");
    assert!(shows(&f, "Custom · 1920 × 1200 at 90 fps"), "{:?}", f.drawn);
    assert_eq!(from(&f), 3, "picture, screen and HDR: {:?}", f.drawn);
    // Looking changes nothing, and off shows the old values.
    assert_eq!(f.l.settings, main);
    f.l.profiles.choose(None);
    in_section(&mut f, "Video");
    assert_eq!(from(&f), 0);
    assert!(row_words(&f, "Resolution").contains(&native.as_str()));
    assert_eq!(f.l.settings, main);
}

/// Settings that bring the rows that depend on another one.
fn everything() -> Settings {
    Settings {
        bitrate_kbps: 30_000,
        adaptive_quality: crate::config::QualityMode::Motion,
        upscaling: crate::config::Upscaling::Fsr1,
        virtual_display: true,
        controller_mouse: true,
        gamepad_radial_wheel: true,
        microphone: true,
        overlay: true,
        overlay_mode: crate::config::OverlayMode::Compact,
        client_roaming: true,
        dual_screen: true,
        ..Settings::default()
    }
}

/// Every row a profile's own page draws says on the main settings that the profile sets it.
#[test]
fn every_row_a_profile_can_hold_names_it() {
    let everything = everything();
    let (mut named, mut left_out) = (0, 0);
    for (at, section) in SETTINGS_SECTIONS.iter().enumerate() {
        for keys in SECTION_KEYS[at] {
            if !page_offers(Screen::ProfileSettings(1), keys[0]) {
                continue;
            }
            let (mut f, id) = with_quality(everything.clone(), "{}");
            let mut own = Overrides::default();
            own.capture(&everything, keys);
            // On its own page first: what this system or another setting leaves out is not missed here.
            (f.l.inherited_settings, f.l.edit_settings) = (everything.clone(), everything.clone());
            f.l.edit_overrides = own.clone();
            f.l.go(Screen::ProfileSettings(id));
            f.settle();
            in_section(&mut f, section);
            if !shows(&f, "In this profile") {
                continue;
            }
            f.l.go(Screen::Settings);
            f.settle();
            in_section(&mut f, section);
            // One that has no effect now and holds its default is left out, with the profile as without.
            if !setting_keys(&f).contains(&keys[0]) {
                left_out += 1;
                continue;
            }
            f.l.profiles.entries[0].settings = own;
            f.settle();
            named += 1;
            assert!(shows(&f, "From profile Quality"), "{keys:?}: {:?}", f.drawn);
        }
    }
    assert!(named > 10 * left_out, "{named} named, {left_out} left out");
}

#[test]
fn a_change_there_is_saved_in_the_profile_and_all_else_in_the_main_settings() {
    let main = Settings {
        native_scale: 75,
        ..Settings::default()
    };
    let (mut f, _) = with_quality(main.clone(), r#"{"width":1920,"height":1200}"#);
    click_value(&mut f, "Resolution", "1920 × 1200");
    f.settle();
    let commands = click_last(&mut f, "1280 × 720");
    assert!(
        commands.iter().any(|c| matches!(c, Command::SaveProfiles)),
        "{}",
        own(&f)
    );
    assert_eq!(
        own(&f),
        serde_json::json!({"width":1280,"height":720,"native_scale":100})
    );
    assert_eq!(f.l.settings, main);
    // The frame rate is not the profile's.
    let rate = row_words(&f, "Frame rate")[0].to_owned();
    click_value(&mut f, "Frame rate", &rate);
    f.settle();
    click_last(&mut f, "30 fps");
    f.settle();
    assert_eq!(
        f.l.settings,
        Settings {
            fps: 30,
            ..main.clone()
        }
    );
    assert!(!f.l.profiles.entries[0].settings.has(&["fps"]));
    // Back to the main settings' own value: the profile lets the row go.
    click_text(&mut f, "Use default");
    f.settle();
    assert!(f.l.profiles.entries[0].settings.is_empty(), "{}", own(&f));
    assert!(!shows(&f, "From profile Quality"), "{:?}", f.drawn);
    assert_eq!(f.l.settings, Settings { fps: 30, ..main });
}

/// A choice of Quick settings writes several settings. Where the row says that it is saved in the profile,
/// all of them are, and the main settings stay as they are.
#[test]
fn a_quick_choice_of_the_profile_leaves_the_main_settings_alone() {
    let main = Settings {
        lower_bitrate: LowerBitrate::WhenFramesLost,
        ..Settings::default()
    };
    let (mut f, _) = with_quality(main, r#"{"bitrate_kbps":80000,"adaptive_quality":"Off"}"#);
    let main = f.l.settings.clone();
    in_section(&mut f, "Quick settings");
    click_value(&mut f, "Picture quality", "Custom");
    f.settle();
    click_last(&mut f, "Auto (recommended)");
    f.settle();
    assert_eq!(
        own(&f),
        serde_json::json!({"bitrate_kbps":0,"adaptive_quality":"Off","lower_bitrate":"pc"})
    );
    assert_eq!(f.l.settings, main);
    assert!(!row_words(&f, "Picture quality").contains(&"Custom"));
    // A choice whose name the main settings do not hold is named by its values.
    click_value(&mut f, "Picture quality", "Auto (recommended)");
    f.settle();
    click_last(&mut f, "Best");
    f.settle();
    assert_eq!(f.l.settings, main);
    assert!(own(&f).get("simple_picture").is_none(), "{}", own(&f));
    assert!(row_words(&f, "Picture quality").contains(&"Best"));
}

/// The same for each of these rows, chosen or reset; a row the profile sets nothing of stays the main
/// settings'.
#[test]
fn each_quick_row_saves_what_it_changes_in_one_place() {
    let main = Settings {
        frame_pacing: crate::config::FramePacing::Smoothness,
        simple_smoothness: simple::Smoothness::Smoothest,
        ..Settings::default()
    };
    let quick = |own: &str| {
        let (mut f, _) = with_quality(main.clone(), own);
        f.l.hdr_display = true;
        f.l.settings_view.hdr_probed = true;
        in_section(&mut f, "Quick settings");
        f
    };
    let mut f = quick(r#"{"vsync":false}"#);
    click_stop(&mut f, "Stream smoothness", "Balanced");
    f.settle();
    assert_eq!(f.l.settings, main);
    let kept = f.l.profiles.entries[0].settings.apply(&main);
    assert_eq!(kept.frame_pacing, crate::config::FramePacing::Balanced);
    assert_eq!(
        marked_stop(&mut f, "Stream smoothness").as_deref(),
        Some("Balanced")
    );
    assert!(shows(
        &f,
        "Otherwise Smoothest · Changes here are saved in the profile."
    ));
    assert!(reset_line(&mut f, "Stream smoothness"));
    f.settle();
    assert_eq!(f.l.settings, main);
    assert_eq!(own(&f), serde_json::json!({}));
    assert_eq!(
        marked_stop(&mut f, "Stream smoothness").as_deref(),
        Some("Smoothest")
    );
    // A profile holds HDR on or off, not Auto.
    let mut f = quick(r#"{"hdr":true}"#);
    click_value(&mut f, "HDR", "On");
    f.settle();
    click_last(&mut f, "Off");
    f.settle();
    assert_eq!(f.l.settings, main);
    assert_eq!(own(&f), serde_json::json!({"hdr":false}));
    assert!(row_words(&f, "HDR").contains(&"Off"));
    let mut f = quick(r#"{"fps":90}"#);
    click_stop(&mut f, "Stream smoothness", "Balanced");
    f.settle();
    assert_eq!(own(&f), serde_json::json!({"fps":90}));
    assert_ne!(f.l.settings, main);
}

/// The four buttons of the Control Center are one setting with a row and a Reset each: Reset goes back to
/// the main settings' button, and the last one takes the setting out of the profile.
#[test]
fn a_buttons_reset_goes_back_to_the_main_settings_one() {
    use nightjar_policy::stream_menu::{Hotkey, NO_TILE};
    let mut main = Settings::default();
    let tile = crate::stream_menu::ASSIGNABLE[0];
    main.stream_menu_buttons
        .insert(Hotkey::X, tile.0.to_owned());
    let mut set = Overrides::default();
    let mut buttons = main.clone();
    buttons
        .stream_menu_buttons
        .insert(Hotkey::X, NO_TILE.into());
    buttons
        .stream_menu_buttons
        .insert(Hotkey::Y, NO_TILE.into());
    set.capture(&buttons, &["stream_menu_buttons"]);
    let set = serde_json::to_string(&set).unwrap();
    let (mut f, _) = with_quality(main.clone(), &set);
    in_section(&mut f, "Controller");
    let otherwise = format!(
        "Otherwise {} · Changes here are saved in the profile.",
        tr(tile.1)
    );
    assert!(shows(&f, &otherwise), "{otherwise}: {:?}", f.drawn);
    click_value(&mut f, "X in the Control Center", "Reset");
    f.settle();
    let kept = f.l.profiles.entries[0].settings.apply(&main);
    assert_eq!(
        kept.stream_menu_buttons.get(&Hotkey::X).map(String::as_str),
        Some(tile.0)
    );
    assert_eq!(
        kept.stream_menu_buttons.get(&Hotkey::Y).map(String::as_str),
        Some(NO_TILE)
    );
    assert_eq!(f.l.settings, main);
    click_value(&mut f, "Y in the Control Center", "Reset");
    f.settle();
    assert!(f.l.profiles.entries[0].settings.is_empty(), "{}", own(&f));
    assert_eq!(f.l.settings, main);
    // A profile that holds the same buttons as the main settings can let go of them too.
    f.l.profiles.entries[0]
        .settings
        .capture(&main, &["stream_menu_buttons"]);
    f.settle();
    click_value(&mut f, "LB in the Control Center", "Reset");
    f.settle();
    assert!(f.l.profiles.entries[0].settings.is_empty(), "{}", own(&f));
    assert_eq!(f.l.settings, main);
}

#[test]
fn reset_all_keeps_the_profile_in_use() {
    let (mut f, _) = with_quality(
        Settings {
            fps: 30,
            ..Settings::default()
        },
        r#"{"fps":90,"hdr":true}"#,
    );
    in_section(&mut f, "App");
    click_text(&mut f, "Reset all…");
    f.settle();
    click_text(&mut f, "Reset all");
    f.settle();
    assert_eq!(f.l.settings.fps, Settings::default().fps);
    assert_eq!(own(&f), serde_json::json!({"fps":90,"hdr":true}));
}

/// Beside a wide control the note takes a line of its own under the row, not a tall narrow column.
#[test]
fn a_wide_control_leaves_the_note_its_line() {
    let (mut f, _) = with_quality(Settings::default(), r#"{"bitrate_kbps":120000}"#);
    f.l.tv = true;
    f.l.input_source = crate::input_source::InputSource::Remote;
    f.size = vec2(1280.0, 2000.0);
    for section in ["Quick settings", "Video"] {
        in_section(&mut f, section);
        let note = f
            .placed
            .iter()
            .find(|(t, ..)| t.starts_with("Otherwise Auto"))
            .unwrap_or_else(|| panic!("{section}: {:?}", f.drawn));
        assert!(note.1.height() < 30.0, "{section}: {:?}", note.1);
    }
}

/// Where the rows are looked for: on Quick settings or a section's page, or by their name in the search.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Page,
    Search,
}

fn drawn_rows(f: &mut Frames) -> Vec<DrawnRow> {
    f.ctx
        .data_mut(|d| d.remove::<Vec<DrawnRow>>(DrawnRow::store()));
    f.frame(Vec::new());
    f.ctx
        .data(|d| d.get_temp(DrawnRow::store()))
        .unwrap_or_default()
}

/// The controls of the last frame: role, whether it is marked, and place.
fn controls(f: &Frames) -> Vec<(egui::accesskit::NodeId, egui::Role, Option<bool>, Rect)> {
    let nodes = &f.access.as_ref().expect("AccessKit is on").nodes;
    let controls = nodes.iter().filter_map(|(id, node)| {
        let at = node.bounds()?;
        let at = Rect::from_min_max(
            pos2(at.x0 as f32, at.y0 as f32),
            pos2(at.x1 as f32, at.y1 as f32),
        );
        let on = node.toggled().map(|t| t == egui::accesskit::Toggled::True);
        (!node.is_disabled()).then_some((*id, node.role(), on, at))
    });
    controls.collect()
}

/// Changes the value of `row` through its control, whatever kind it is. False where it has none that a
/// click changes: a page's link, a text field.
fn change(f: &mut Frames, row: &DrawnRow) -> bool {
    use egui::Role;
    let before = (f.l.settings.clone(), own(f));
    let changed = |f: &Frames| (f.l.settings.clone(), own(f)) != before;
    let click = |f: &mut Frames, at: Pos2| {
        f.click_at(at, egui::PointerButton::Primary);
        f.settle();
    };
    let id = row.control.accesskit_id();
    let all = controls(f);
    let Some(&(_, role, _, at)) = all.iter().find(|c| c.0 == id) else {
        return false;
    };
    match role {
        Role::Switch | Role::CheckBox => click(f, at.center()),
        Role::ComboBox => {
            let shut: Vec<_> = all.iter().map(|c| c.0).collect();
            click(f, at.center());
            let mut choices: Vec<_> = controls(f)
                .into_iter()
                .filter(|c| !shut.contains(&c.0) && c.2 == Some(false))
                .collect();
            choices.sort_by(|a, b| a.3.top().total_cmp(&b.3.top()));
            for choice in choices {
                // One that needs more, such as Custom…, closes the list and may move the rows.
                let place = |f: &Frames, id| {
                    let now = controls(f);
                    now.into_iter().find(|c| c.0 == id).map(|c| c.3.center())
                };
                if place(f, choice.0).is_none() {
                    let list = place(f, id).expect("the row stays");
                    click(f, list);
                }
                // A long list scrolls: what is out of its sight would be a click on another row.
                let in_sight = |at: &Pos2| {
                    let layer = f.ctx.layer_id_at(*at);
                    layer.is_some_and(|layer| layer.order == egui::Order::Foreground)
                };
                if let Some(at) = place(f, choice.0).filter(in_sight) {
                    click(f, at);
                }
                if changed(f) {
                    break;
                }
            }
        }
        _ => {
            // A line of stops, or a rail with a number field.
            let near = |c: &(_, Role, Option<bool>, Rect)| {
                c.3.intersects(at) || (c.3.center().y - at.center().y).abs() < 30.0
            };
            for (_, role, on, at) in all.into_iter().filter(near) {
                match role {
                    // Choices side by side in one control are buttons, of which one is pressed.
                    Role::RadioButton | Role::Button if on == Some(false) => click(f, at.center()),
                    Role::Slider => {
                        click(f, at.left_center() + vec2(at.width() * 0.2, 0.0));
                        if !changed(f) {
                            click(f, at.left_center() + vec2(at.width() * 0.8, 0.0));
                        }
                    }
                    _ => continue,
                }
                if changed(f) {
                    break;
                }
            }
        }
    }
    changed(f)
}

const HIRES_SOUND_PC: &str = "<root status_code=\"200\"><hostname>PC</hostname><uniqueid>uid</uniqueid><HttpsPort>47984</HttpsPort><PairStatus>1</PairStatus><currentgame>0</currentgame><state>SUNSHINE_SERVER_FREE</state><AudioHiResPcmVersion>2</AudioHiResPcmVersion><AudioHiResPcmMaxRate>192000</AudioHiResPcmMaxRate></root>";

/// Tries every row of `sections`: a change goes where the row says, whatever else of its group the profile
/// sets, and what the profile holds can be let go of on the same row. The rows that no click changes.
fn try_rows(sections: &[&'static str], place: Place) -> (usize, Vec<&'static str>) {
    let main = everything();
    let start = |own: &Overrides, section: &'static str, query: &str| {
        let (mut f, id) = with_quality(main.clone(), "{}");
        f.ctx.enable_accesskit();
        // Room for the longest section, whose last rows a click has to reach.
        f.size.y = 8000.0;
        f.l.hdr_display = true;
        f.l.settings_view.hdr_probed = true;
        f.l.tearing_supported = true;
        f.l.profiles.entries[0].settings = own.clone();
        // A PC that offers the higher sound rates, without which Linux shows that row greyed.
        f.hosts.list[0].info = Some(
            nightjar_policy::http::ServerInfo::parse(HIRES_SOUND_PC, 47989).unwrap(),
        );
        in_section(&mut f, section);
        f.l.settings_view.query = query.into();
        f.settle();
        let main = f.l.settings.clone();
        (f, id, main)
    };
    let offered = |key: &&str| {
        crate::config::DESKTOP_OVERRIDE_KEYS.contains(key)
            && page_offers(Screen::ProfileSettings(1), key)
    };
    let (mut tried, mut left) = (0, Vec::new());
    for section in sections {
        let mut found = drawn_rows(&mut start(&Overrides::default(), section, "").0);
        found.retain(|row| !row.id.is_empty() && !ACTION_ROWS.contains(&row.id));
        found.dedup_by_key(|row| row.id);
        for DrawnRow { id: key, label, .. } in found {
            let query = match place {
                Place::Page => "",
                Place::Search => label.as_str(),
            };
            let listed = SECTION_KEYS.iter().flat_map(|rows| rows.iter());
            let keys: Vec<&str> = listed
                .filter(|keys| keys[0] == key)
                .flat_map(|keys| keys.iter())
                .chain(written_by(key))
                .copied()
                .filter(offered)
                .collect();
            // The profile sets nothing, all but this row, this row, and each of its settings alone.
            let mut sets: Vec<Vec<&str>> = vec![Vec::new()];
            let others = crate::config::DESKTOP_OVERRIDE_KEYS.iter().copied();
            sets.push(others.filter(|k| offered(k) && !keys.contains(k)).collect());
            if !keys.is_empty() {
                sets.push(keys.clone());
            }
            if keys.len() > 1 {
                sets.extend(keys.iter().map(|key| vec![*key]));
            }
            for set in sets {
                let of_profile = set.iter().any(|k| keys.contains(k));
                let mut own_before = Overrides::default();
                own_before.capture(&main, &set);
                let (mut f, _, main) = start(&own_before, section, query);
                let kept = |f: &Frames| f.l.profiles.entries[0].settings.clone();
                let what = format!(
                    "{section}, {place}: {key} with {held} in the profile",
                    held = if set.len() > 20 {
                        "all else".to_owned()
                    } else {
                        format!("{set:?}")
                    },
                    place = if query.is_empty() { "page" } else { "search" }
                );
                let rows = drawn_rows(&mut f);
                let row = rows.iter().find(|row| row.id == key);
                let row = row.unwrap_or_else(|| panic!("{what} is not drawn: {:?}", f.drawn));
                assert_eq!(row.of_profile, of_profile, "{what}");
                assert_eq!(
                    (&f.l.settings, kept(&f)),
                    (&main, own_before.clone()),
                    "{what}: looking"
                );
                if !change(&mut f, row) {
                    left.push(key);
                    break;
                }
                tried += 1;
                if !of_profile {
                    let kept = kept(&f);
                    let other = |key: &&&str| kept.value(key) != own_before.value(key);
                    let moved = crate::config::DESKTOP_OVERRIDE_KEYS.iter().filter(other);
                    let moved: Vec<_> = moved.collect();
                    assert!(
                        moved.is_empty(),
                        "{what}: the row is the main settings', not {moved:?}"
                    );
                    assert_ne!(f.l.settings, main, "{what}");
                    continue;
                }
                assert_eq!(f.l.settings, main, "{what}: the row is the profile's");
                let own = kept(&f);
                assert!(own.keys().all(|k| offered(&k)), "{what}: {own:?}");
                // Its button lets go of it.
                let rows = drawn_rows(&mut f);
                let row = rows.iter().find(|row| row.id == key).expect("still drawn");
                assert!(row.of_profile, "{what}");
                let actions = &f.l.settings_view.actions;
                let button = actions.iter().find(|(_, control)| *control == row.control);
                let button = button.unwrap_or_else(|| panic!("{what} has no way back")).0;
                let at = controls(&f)
                    .into_iter()
                    .find(|c| c.0 == button.accesskit_id())
                    .unwrap_or_else(|| panic!("{what}: the button is off"))
                    .3;
                f.click_at(at.center(), egui::PointerButton::Primary);
                f.settle();
                assert!(!kept(&f).has(&keys), "{what}: {:?}", kept(&f));
                assert_eq!(f.l.settings, main, "{what}: let go");
            }
        }
    }
    (tried, left)
}

/// Rows that no click changes: text fields, editors, and lists that hold the one device of this system.
const NO_CLICK: [&str; 8] = [
    "radial_wheel_slots",
    "controller_button_combos",
    "control_center_favorites",
    "mic_input_device",
    "mic_input_channel",
    "audio_output_device",
    "client_command_start",
    "client_command_end",
];

fn all_rows(sections: &[&'static str], place: Place) {
    let (tried, left) = try_rows(sections, place);
    let missed: Vec<_> = left.iter().filter(|key| !NO_CLICK.contains(key)).collect();
    assert!(missed.is_empty(), "no click changes {missed:?}");
    assert!(tried > 100, "{tried} tried");
}

/// A change goes where its row says, a profile never holds what its own page cannot show, and the row that
/// shows a profile's value can let go of it: every row of Quick settings and the sections.
#[test]
fn every_rows_change_goes_where_the_row_says() {
    all_rows(&SETTINGS_SECTIONS, Place::Page);
}

/// The same for the rows a search finds, which are drawn in several rounds.
#[test]
fn a_found_rows_change_goes_where_the_row_says() {
    all_rows(&SETTINGS_SECTIONS[..4], Place::Search);
}

#[test]
fn a_found_rows_change_goes_where_the_row_says_in_the_later_sections() {
    all_rows(&SETTINGS_SECTIONS[4..], Place::Search);
}
