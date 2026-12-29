//! Keeping inherited values, switching profile sources and returning to the right editor.

use super::*;

fn action(f: &Frames, label: &str) -> Rect {
    let node = f
        .access
        .as_ref()
        .expect("AccessKit enabled")
        .nodes
        .iter()
        .find(|(_, node)| node.role() == egui::Role::Button && node.label() == Some(label))
        .unwrap_or_else(|| panic!("missing {label} in {:?}", f.drawn));
    let bounds = node.1.bounds().expect("action laid out");
    Rect::from_min_max(
        pos2(bounds.x0 as f32, bounds.y0 as f32),
        pos2(bounds.x1 as f32, bounds.y1 as f32),
    )
}

#[test]
fn keeping_hdr_persists_the_current_choice_only_in_the_open_scope() {
    for (width, scope) in [
        (1280.0, "For this PC"),
        (720.0, "Custom for this game"),
        (410.0, "In this profile"),
    ] {
        let mut f = settings_with(Settings {
            hdr: false,
            ..Default::default()
        });
        f.size = vec2(width, 3600.0);
        f.ctx.enable_accesskit();
        f.settle();
        assert!(!shows(&f, "Keep this value"));
        let pc = f.hosts.list[0].id;
        let profile = f.l.profiles.create("Couch", Overrides::default()).unwrap();
        match scope {
            "For this PC" => f.l.open_host_settings(pc, &f.hosts.list[0]),
            "Custom for this game" => f.l.open_app_settings(pc, &f.hosts.list[0], game(7)),
            _ => {
                f.l.inherited_settings = f.l.settings.clone();
                f.l.edit_settings = f.l.settings.clone();
                f.l.go(Screen::ProfileSettings(profile));
            }
        }
        f.settle();
        open_page(&mut f, "Video");
        let keep = action(&f, &format!("Keep this value, HDR, Off, {scope}"));
        assert!(
            keep.height() >= 36.0 && keep.left() >= 0.0 && keep.right() <= width,
            "{keep:?}"
        );
        f.click_at(keep.center(), egui::PointerButton::Primary);
        assert!(
            shows(&f, "1 setting is set here.") && shows(&f, scope),
            "{:?}",
            f.drawn
        );
        assert!(!f.l.edit_settings.hdr && !f.l.settings.hdr);
        let saved = serde_json::to_value(&f.l.edit_overrides).unwrap();
        assert_eq!(saved, serde_json::json!({"hdr":false}));
        let saved: Overrides = serde_json::from_value(saved).unwrap();
        assert!(
            !saved
                .apply(&Settings {
                    hdr: true,
                    ..Default::default()
                })
                .hdr
        );
        if f.l.settings_view.stacked {
            assert!(f.press(Key::Escape).is_empty(), "first back to the list");
        }
        let back = f.press(Key::Escape);
        assert!(back.iter().any(|command| match command {
            Command::SaveHostSettings(id) => scope == "For this PC" && *id == pc,
            Command::SaveAppSettings(id) => scope == "Custom for this game" && *id == pc,
            Command::SaveProfile(id) => scope == "In this profile" && *id == profile,
            _ => false,
        }));
    }
}

#[test]
fn controller_keeps_then_resets_a_whole_choice_without_losing_focus() {
    for width in [1280.0, 720.0, 410.0] {
        let mut f = settings_with(Settings::default());
        f.size = vec2(width, 3000.0);
        let pc = f.hosts.list[0].id;
        f.l.open_host_settings(pc, &f.hosts.list[0]);
        f.settle();
        open_page(&mut f, "Video");
        f.press(if width < 520.0 {
            Key::ArrowRight
        } else {
            Key::ArrowLeft
        });
        let id = f.ctx.memory(|m| m.focused()).expect("Keep this value");
        let focused_on = |f: &Frames, text: &str| {
            let rect = f.ctx.read_response(id).unwrap().rect;
            f.ctx.memory(|m| m.has_focus(id))
                && f.placed
                    .iter()
                    .any(|(t, r, _)| t == text && rect.contains(r.center()))
        };
        assert!(focused_on(&f, "Keep this value"), "at {width}");
        f.press(Key::Enter);
        assert!(focused_on(&f, "Use default"), "at {width}");
        for field in ["width", "height", "native_scale"] {
            assert!(f.l.edit_overrides.has(&[field]), "{field} at {width}");
        }
        assert!(shows(&f, "1 setting is set here."), "{:?}", f.drawn);
        f.press(Key::Enter);
        assert!(focused_on(&f, "Keep this value") && f.l.edit_overrides.is_empty());
        assert!(shows(&f, "Using main settings"));
    }
}

#[test]
fn controller_can_reset_the_value_it_just_selected_in_each_scope() {
    for (width, scope) in [
        (1280.0, "Custom for this game"),
        (720.0, "For this PC"),
        (410.0, "In this profile"),
    ] {
        let mut f = settings_with(Settings {
            fps: 120,
            ..Settings::default()
        });
        f.size = vec2(width, 720.0);
        f.l.input_source = crate::input_source::InputSource::Pad(crate::glyphs::Style::Xbox);
        let pc = f.hosts.list[0].id;
        match scope {
            "Custom for this game" => f.l.open_app_settings(pc, &f.hosts.list[0], game(7)),
            "For this PC" => f.l.open_host_settings(pc, &f.hosts.list[0]),
            _ => {
                let id = f.l.profiles.create("Desk", Overrides::default()).unwrap();
                f.l.edit_name = "Desk settings".into();
                f.l.inherited_settings = f.l.settings.clone();
                f.l.edit_settings = f.l.settings.clone();
                f.l.go(Screen::ProfileSettings(id));
            }
        }
        f.settle();
        open_page(&mut f, "Video");
        pad_press(&mut f, Key::ArrowDown);
        assert!(
            focus_shows(&f, "120 fps"),
            "{scope}: focused {:?}, rows {:?}",
            f.ctx
                .memory(|m| m.focused())
                .and_then(|id| f.ctx.read_response(id))
                .map(|r| r.rect),
            f.placed
                .iter()
                .filter(|(t, ..)| t.contains("Native") || t.contains("Keep") || t.contains("fps"))
                .collect::<Vec<_>>()
        );
        for key in [Key::Enter, Key::ArrowDown, Key::ArrowDown, Key::Enter] {
            pad_press(&mut f, key);
        }
        f.settle();
        assert_eq!(f.l.edit_overrides.apply(&f.l.inherited_settings).fps, 60);
        let assert_visible = |f: &Frames, label: &str| {
            let rect = f
                .ctx
                .memory(|m| m.focused())
                .and_then(|id| f.ctx.read_response(id))
                .expect("focused control")
                .rect;
            assert!(
                rect.top() >= frame::page_top(&f.ctx) - 0.5 && rect.bottom() <= f.size.y + 0.5,
                "{scope} {label} at {rect:?}"
            );
            assert!(
                focus_shows(f, label),
                "{scope} expected {label} at {rect:?}"
            );
        };
        assert!(shows(&f, scope));
        assert_visible(&f, "60 fps");
        let reset = if width < 520.0 {
            Key::ArrowRight
        } else {
            Key::ArrowLeft
        };
        pad_press(&mut f, reset);
        assert_visible(&f, "Use default");
        pad_press(&mut f, Key::Enter);
        f.settle();
        assert_visible(&f, "Keep this value");
        assert!(f.l.edit_overrides.is_empty());
        assert_eq!(f.l.edit_settings.fps, 120);
    }
}

#[test]
fn clear_all_starts_on_cancel_and_back_preserves_the_search() {
    let mut f = settings_with(Settings::default());
    f.l.input_source = crate::input_source::InputSource::Pad(crate::glyphs::Style::Xbox);
    let pc = f.hosts.list[0].id;
    f.hosts.list[0].record.settings = Some(serde_json::from_str(r#"{"fps":120}"#).unwrap());
    f.l.open_host_settings(pc, &f.hosts.list[0]);
    f.settle();
    pad_press(&mut f, Key::ArrowUp);
    assert!(focus_shows(&f, "Use defaults"));
    pad_press(&mut f, Key::Enter);
    assert!(focus_shows(&f, "Cancel"));
    pad_press(&mut f, Key::Enter);
    assert!(focus_shows(&f, "Use defaults") && f.l.edit_overrides.has(&["fps"]));
    f.l.settings_view.query = "frame rate".into();
    f.settle();
    pad_press(&mut f, Key::Enter);
    assert!(focus_shows(&f, "Cancel"));
    pad_press(&mut f, Key::Escape);
    assert!(focus_shows(&f, "Use defaults") && f.l.edit_overrides.has(&["fps"]));
    assert_eq!(f.l.settings_view.query, "frame rate");
    for key in [Key::Enter, Key::ArrowLeft, Key::Enter] {
        pad_press(&mut f, key);
    }
    assert!(f.l.edit_overrides.is_empty() && f.ctx.memory(|m| m.focused()).is_some());
    pad_press(&mut f, Key::Escape);
    assert_eq!(f.l.screen, Screen::HostSettings(pc));
    assert!(f.l.settings_view.query.is_empty() && f.ctx.memory(|m| m.focused()).is_some());
}

#[test]
fn a_game_keeps_the_pc_choice_over_a_profile_and_reset_follows_it_again() {
    let mut f = settings_with(Settings {
        fps: 60,
        ..Default::default()
    });
    let travel =
        f.l.profiles
            .create(
                "Travel",
                serde_json::from_value(serde_json::json!({"fps":90,"hdr":true})).unwrap(),
            )
            .unwrap();
    f.l.profiles.active = Some(travel);
    let pc = f.hosts.list[0].id;
    f.hosts.list[0].record.settings =
        Some(serde_json::from_value(serde_json::json!({"fps":120})).unwrap());
    f.l.open_app_settings(pc, &f.hosts.list[0], game(7));
    f.settle();
    assert!(
        shows(&f, "Using defaults")
            && shows(&f, "Set for this PC")
            && shows(&f, "From profile Travel"),
        "{:?}",
        f.drawn
    );
    click_value(&mut f, "Frame rate", "Keep this value");
    assert_eq!(f.l.edit_overrides.apply(&f.l.settings).fps, 120);
    click_text(&mut f, "Clear all for this game");
    click_value(&mut f, "Frame rate", "Use default");
    assert_eq!(f.l.edit_settings.fps, 120);
    assert!(
        f.l.edit_settings.hdr && f.l.edit_overrides.is_empty() && !f.l.settings_view.confirm_reset
    );
    assert_eq!(f.l.settings.fps, 60);
    assert_eq!(
        f.l.profiles.entries[0].settings.apply(&f.l.settings).fps,
        90
    );
    assert_eq!(f.hosts.list[0].record.settings(&f.l.settings).fps, 120);
}

fn with_profiles(width: f32) -> (Frames, u64, u64) {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.ctx.enable_accesskit();
    f.size = vec2(width, 2800.0);
    f.l.network.wifi = true;
    f.l.network.ssid = Some("Studio".into());
    let desk = f.l.profiles.create("Desk", Overrides::default()).unwrap();
    let travel = f.l.profiles.create("Travel", Overrides::default()).unwrap();
    f.l.profiles.active = Some(desk);
    f.l.profiles.wifi = Some(travel);
    f.l.profiles.screen =
        nightjar_policy::display_profile::DisplayMatcher::new("desk", "Desk monitor");
    f.l.go(Screen::Settings);
    f.l.open(Screen::Profiles);
    f.settle();
    (f, desk, travel)
}

#[test]
fn tv_profiles_offer_manual_selection_without_network_rules() {
    let (mut f, _, _) = with_profiles(1280.0);
    f.l.tv = true;
    f.settle();
    assert!(shows(&f, "Active profile"));
    assert!(!shows(&f, "Network choices"));
    assert!(!shows(&f, "Mobile data bitrate limit"));
    f.l.go(Screen::Settings);
    f.settle();
    f.l.settings_view.query = "Home Wi-Fi".into();
    f.settle();
    assert_eq!(f.l.settings_view.query, "Home Wi-Fi");
    assert!(!shows(&f, "Manage profiles"));
}

#[test]
fn home_wifi_rules_need_a_platform_that_reports_wifi_names() {
    let (mut f, desk, travel) = with_profiles(1280.0);
    f.l.profiles.automatic = true;
    f.l.profiles.home = Some(desk);
    f.l.network.ssid = None;
    f.l.ssid_supported = true;
    f.settle();
    assert!(shows(&f, "Home Wi-Fi"));
    f.l.ssid_supported = false;
    for ios in [false, true] {
        f.l.ios = ios;
        f.settle();
        assert!(!shows(&f, "Home Wi-Fi"));
        assert!(shows(&f, "Other Wi-Fi"));
        assert_eq!(f.l.profiles.home, Some(desk));
        assert_eq!(f.l.active_profile().unwrap().id, travel);
        if ios {
            assert!(shows(
                &f,
                "Wi-Fi name unavailable; using the other Wi-Fi profile."
            ));
        }
    }
}

#[test]
fn profiles_surface_the_effective_choice_and_keep_inactive_rules() {
    for width in [1280.0, 420.0] {
        let (mut f, desk, travel) = with_profiles(width);
        let next = |f: &Frames, name: &str| {
            assert!(
                shows(
                    f,
                    &format!("Your next stream uses {name} with any custom PC and game settings.")
                ),
                "{:?}",
                f.drawn
            );
            let edit = action(f, &format!("Edit, {name}"));
            assert!(
                edit.left() >= 0. && edit.right() <= width && edit.height() >= 40.,
                "{edit:?}"
            );
            let network = f
                .placed
                .iter()
                .find(|(t, ..)| t == "Network choices")
                .unwrap()
                .1;
            assert!(edit.bottom() < network.top());
        };
        let toggle = |f: &mut Frames| {
            let switch = f
                .access
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|(_, n)| {
                    n.role() == egui::Role::Switch && n.label() == Some("Choose automatically")
                })
                .unwrap()
                .1
                .bounds()
                .unwrap();
            let at = pos2(
                ((switch.x0 + switch.x1) * 0.5) as f32,
                ((switch.y0 + switch.y1) * 0.5) as f32,
            );
            assert!(
                f.click_at(at, egui::PointerButton::Primary)
                    .iter()
                    .any(|c| matches!(c, Command::SaveProfiles))
            );
        };
        next(&f, "Desk");
        let rule = "An unset rule follows your active profile.";
        assert!(!shows(&f, rule) && shows(&f, "Mobile data bitrate limit"));
        toggle(&mut f);
        assert!(shows(&f, rule));
        next(&f, "Travel");
        let monitor = f.l.profiles.screen.clone();
        f.l.profiles.keep_for_screen(desk, monitor.as_ref());
        f.settle();
        next(&f, "Desk");
        assert!(shows(&f, "Active for new streams · Kept for Desk monitor"));
        f.l.profiles.keep_for_screen(desk, None);
        f.settle();
        toggle(&mut f);
        assert!(!shows(&f, rule) && shows(&f, "Mobile data bitrate limit"));
        assert_eq!(f.l.profiles.wifi, Some(travel));
    }
}

#[test]
fn profile_pickers_keep_names_and_save_only_the_selected_rule() {
    let (mut f, desk, travel) = with_profiles(420.0);
    f.l.profiles.automatic = true;
    f.settle();
    click_text(&mut f, "Follow the network choices");
    let commands = click_last(&mut f, "Desk");
    assert!(commands.iter().any(|c| matches!(c, Command::SaveProfiles)));
    assert_eq!(f.l.profiles.for_screen(), Some(desk));
    assert_eq!(f.l.profiles.wifi, Some(travel));
    assert!(shows(
        &f,
        "Your next stream uses Desk with any custom PC and game settings."
    ));
    let at = action(&f, "More, Desk").center();
    f.click_at(at, egui::PointerButton::Primary);
    let commands = click_text(&mut f, "Forget screen");
    assert!(commands.iter().any(|c| matches!(c, Command::SaveProfiles)));
    assert_eq!(f.l.profiles.for_screen(), None);
    assert_eq!(f.l.profiles.active, Some(desk));
    assert!(shows(
        &f,
        "Your next stream uses Travel with any custom PC and game settings."
    ));

    f.l.settings.language = Language::German;
    f.l.profiles.entries[0].name = "Settings".into();
    f.l.profiles.entries[1].name = "Thirty-two-character-long-choice".into();
    f.l.network.ssid = None;
    f.settle();
    let label = format!("{}, Settings", tr("Edit"));
    let at = action(&f, &label);
    assert!(at.right() <= f.size.x && shows(&f, "Settings"));
    assert!(shows(
        &f,
        &format!("{} · {}", tr("Other Wi-Fi"), tr("Wi-Fi name unavailable"))
    ));
    let commands = f.click_at(at.center(), egui::PointerButton::Primary);
    assert!(
        commands
            .iter()
            .any(|cmd| matches!(cmd, Command::ProfileSettings(id) if *id == desk))
    );
}

#[test]
fn custom_bitrate_has_one_action_and_no_pins_on_the_main_page() {
    let mut f = settings_with(Settings {
        bitrate_kbps: 40_000,
        ..Default::default()
    });
    f.ctx.enable_accesskit();
    let pc = f.hosts.list[0].id;
    f.l.open_host_settings(pc, &f.hosts.list[0]);
    f.settle();
    assert!(shows(&f, "Custom · 40 Mbps") && shows(&f, "Bitrate"));
    assert!(!shows(&f, "Automatic bitrate") && !shows(&f, "Adaptive bitrate"));
    let count = |f: &Frames| {
        f.access
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .filter(|(_, n)| {
                n.label().is_some_and(|s| {
                    s.starts_with("Keep this value, ") && s.to_lowercase().contains("bitrate,")
                })
            })
            .count()
    };
    assert_eq!(count(&f), 1);
    click_value(&mut f, "Bitrate", "Keep this value");
    assert_eq!(count(&f), 0);
    assert_eq!(
        f.l.edit_overrides.apply(&Settings::default()).bitrate_kbps,
        40_000
    );
    assert!(shows(&f, "1 setting is set here."));
    f.l.go(Screen::Settings);
    f.settle();
    assert_eq!(count(&f), 0);
}

#[test]
fn edit_then_back_restores_the_named_profile_and_its_actions() {
    let (mut f, _, travel) = with_profiles(720.0);
    let at = action(&f, "Edit, Travel").center();
    let commands = f.click_at(at, egui::PointerButton::Primary);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::ProfileSettings(id) if *id == travel))
    );
    f.l.go(Screen::ProfileSettings(travel));
    f.settle();
    f.press(Key::Escape);
    assert_eq!(f.l.screen, Screen::Profiles);
    let focused = f
        .ctx
        .memory(|m| m.focused())
        .and_then(|id| f.ctx.read_response(id))
        .expect("Edit has focus");
    assert!(focused.rect.contains(action(&f, "Edit, Travel").center()));
    let at = action(&f, "More, Travel").center();
    f.click_at(at, egui::PointerButton::Primary);
    click_text(&mut f, "Rename");
    assert!(matches!(f.l.dialog, Dialog::ProfileName { id: Some(id), .. } if id == travel));
}

#[test]
fn back_from_network_profiles_returns_to_the_game_and_its_profile_row() {
    let mut f = game_page_with_profiles(&["Desk", "Travel"]);
    click_text(&mut f, "Stream settings");
    f.ctx.enable_accesskit();
    f.l.network.wifi = true;
    f.l.profiles.automatic = true;
    f.l.profiles.active = Some(1);
    f.l.profiles.wifi = Some(2);
    f.settle();
    let game = f.l.screen;
    for header in [false, true] {
        let at = last_text_at(&f, "Active profile");
        f.click_at(at, egui::PointerButton::Primary);
        assert_eq!(f.l.screen, Screen::Profiles);
        assert!(shows(&f, "Active for new streams · Other Wi-Fi"));
        if header {
            let back = action(&f, "Back");
            f.click_at(back.center(), egui::PointerButton::Primary);
        } else {
            f.press(Key::Escape);
        }
        assert_eq!(f.l.screen, game);
        let focused = f
            .ctx
            .memory(|m| m.focused())
            .and_then(|id| f.ctx.read_response(id))
            .expect("profile row");
        assert!(
            focused.rect.contains(last_text_at(&f, "Active profile")),
            "header={header}, focused={:?}",
            focused.rect
        );
        assert_eq!(f.l.profiles.active, Some(1));
    }
}

#[test]
fn essentials_and_search_link_to_profiles_and_back() {
    for width in [1280.0, 720.0, 410.0] {
        let mut f = fresh_settings(width);
        assert!(!f.l.settings_view.rail_more);
        click_text(&mut f, "All PCs and games");
        click_text(&mut f, "Manage profiles");
        assert_eq!(f.l.screen, Screen::Profiles);
        assert!(!shows(&f, "Saved profiles"));
        f.press(Key::Enter);
        assert!(matches!(f.l.dialog, Dialog::ProfileName { id: None, .. }));
        f.press(Key::Escape);
        f.press(Key::Escape);
        assert_eq!(f.l.screen, Screen::Settings);
        let train = f.l.profiles.create("Train", Overrides::default()).unwrap();
        for query in ["profiles", "network choices", "train"] {
            f.l.settings_view.query = query.into();
            f.settle();
            assert!(shows(&f, "Manage profiles") && shows(&f, "Clear search"));
            assert!(!shows(&f, &format!("No settings match “{query}”")));
            click_text(&mut f, "Manage profiles");
            assert_eq!(f.l.screen, Screen::Profiles);
            if query == "train" {
                let edit = click_text(&mut f, "Edit");
                assert!(
                    edit.iter()
                        .any(|c| matches!(c, Command::ProfileSettings(id) if *id == train))
                );
                f.l.go(Screen::ProfileSettings(train));
                f.settle();
                assert!(f.l.settings_view.query.is_empty());
                f.l.settings_view.query = "hdr".into();
                f.settle();
                f.press(Key::Escape);
                f.press(Key::Escape);
                assert_eq!(f.l.screen, Screen::Profiles);
                let back = back_rect(&f).expect("Back to Settings");
                f.click_at(back.center(), egui::PointerButton::Primary);
            } else {
                f.press(Key::Escape);
            }
            assert_eq!(f.l.screen, Screen::Settings);
            assert_eq!(f.l.settings_view.query, query);
        }
    }
}

#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn scoped_profiles_screenshots() {
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    for (width, height, suffix) in [
        (1280., 800., "desk"),
        (640., 860., "narrow"),
        (400., 900., "small"),
        (720., 900., "contrast"),
        (650., 940., "german"),
    ] {
        let (mut f, _, _) = with_profiles(width);
        f.size = vec2(width, height);
        f.shots = true;
        f.l.settings.high_contrast = suffix == "contrast";
        if suffix == "german" {
            f.l.settings.language = Language::German;
            f.l.profiles.entries[0].name = "Video".into();
            f.l.profiles.entries[1].name = "Thirty-two-character-long-choice".into();
        }
        let shoot = |f: &mut Frames, page: &str| {
            f.settle();
            f.settle();
            f.shoot(&dir, &format!("{page}-{suffix}"));
        };
        shoot(&mut f, "profiles");
        f.l.profiles.automatic = true;
        shoot(&mut f, "network");
        let pc = f.hosts.list[0].id;
        f.hosts.list[0].record.settings =
            Some(serde_json::from_value(serde_json::json!({"fps":120})).unwrap());
        f.l.open_host_settings(pc, &f.hosts.list[0]);
        shoot(&mut f, "pc");
        f.l.open_app_settings(pc, &f.hosts.list[0], game(7));
        shoot(&mut f, "game");
        f.l.profiles = Profiles::default();
        f.l.go(Screen::Settings);
        shoot(&mut f, "recommended");
        f.l.open(Screen::Profiles);
        shoot(&mut f, "first");
    }
}

#[test]
fn manual_bitrate_is_reachable_at_narrow_and_wide_widths_without_rounding() {
    for width in [375.0, 720.0, 1280.0] {
        let mut f = fresh_settings(width);
        f.ctx.enable_accesskit();
        f.l.settings.bitrate_kbps = 23_456;
        f.l.settings.lower_bitrate = LowerBitrate::Keep;
        open_page(&mut f, "Quick settings");
        f.settle();
        let tree = f.access.as_ref().unwrap();
        let slider = tree.nodes.iter().find_map(|(_, node)| {
            (node.role() == egui::Role::Slider && node.label() == Some("Bitrate"))
                .then(|| node.bounds().unwrap())
        });
        let rail = slider.unwrap_or_else(|| panic!("missing bitrate slider at {width}"));
        assert!(rail.x0 >= 0.0 && rail.x1 <= f64::from(width), "{rail:?}");
        // DragValue paints its number and suffix separately.
        let parts = f
            .placed
            .windows(2)
            .find(|pair| pair[0].0 == "23.456" && pair[1].0 == " Mbps")
            .unwrap_or_else(|| panic!("missing exact value at {width}: {:?}", f.drawn));
        let value = parts[0].1.union(parts[1].1);
        assert!(value.left() >= 0.0 && value.right() <= width, "{value:?}");
        assert_eq!(unnamed(&f), Vec::<String>::new(), "at {width}");
        assert_eq!(f.l.settings.bitrate_kbps, 23_456);
        let at = pos2(rail.x0 as f32 + 3.0, ((rail.y0 + rail.y1) / 2.0) as f32);
        f.click_at(at, egui::PointerButton::Primary);
        f.settle();
        assert!(f.l.settings.bitrate_kbps < 23_456, "slider at {width}");
        assert_eq!(f.l.settings.lower_bitrate, LowerBitrate::Keep);
    }
}

#[test]
fn the_bitrate_picker_preserves_custom_rates_until_a_different_mode_is_chosen() {
    use nightjar_policy::choices::LowerBitrate::{Keep, Off, WhenFramesLost};
    let mut f = settings_with(Settings {
        bitrate_kbps: 23_456,
        lower_bitrate: WhenFramesLost,
        ..Settings::default()
    });
    let saved = f.l.settings.clone();
    click_value(&mut f, "Bitrate", "Custom · 23.456 Mbps");
    f.settle();
    assert!(shows(&f, "Adjust sooner") && shows(&f, "Manual"));
    f.press(Key::Escape);
    f.settle();
    assert_eq!(f.l.settings, saved);
    click_value(&mut f, "Bitrate", "Custom · 23.456 Mbps");
    click_last(&mut f, "Manual");
    f.settle();
    assert_eq!(
        (f.l.settings.bitrate_kbps, f.l.settings.lower_bitrate),
        (23_456, Keep)
    );
    click_last(&mut f, "Manual");
    click_last(&mut f, "Adjust sooner");
    f.settle();
    assert_eq!(
        (f.l.settings.bitrate_kbps, f.l.settings.lower_bitrate),
        (0, WhenFramesLost)
    );
    // The slider can leave the selector below its label on a narrow row.
    click_last(&mut f, "Adjust sooner");
    click_last(&mut f, "Auto");
    f.settle();
    assert_eq!(
        (f.l.settings.bitrate_kbps, f.l.settings.lower_bitrate),
        (0, Off)
    );
    for query in ["automatic bitrate", "adaptive bitrate", "bitrate"] {
        f.l.settings_view.query = query.into();
        f.settle();
        let drawn = setting_keys(&f);
        assert_eq!(
            drawn.iter().filter(|&&key| key == "bitrate_kbps").count(),
            1
        );
        assert!(!drawn.contains(&"lower_bitrate"));
    }
}

#[test]
fn external_profile_picker_sets_a_rule_and_keeps_the_saved_active_profile() {
    let (mut f, desk, travel) = with_profiles(420.0);
    assert!(shows(&f, "External display profile (HDMI)"));
    click_text(&mut f, "Off");
    let commands = click_last(&mut f, "Travel");
    assert!(commands.iter().any(|c| matches!(c, Command::SaveProfiles)));
    assert_eq!(f.l.profiles.external, Some(travel));
    assert_eq!(f.l.active_profile().unwrap().id, desk);
    f.l.profiles.external_session.update(true);
    f.settle();
    assert!(shows(
        &f,
        "Your next stream uses Travel with any custom PC and game settings."
    ));
    assert_eq!(f.l.profiles.active, Some(desk));
    f.l.profiles.external_session.update(false);
    f.settle();
    assert_eq!(f.l.active_profile().unwrap().id, desk);
}
