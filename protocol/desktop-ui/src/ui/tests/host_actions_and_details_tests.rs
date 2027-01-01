//! Host menus, wake/sleep/power flows, and host details page tests.

use super::*;

const RESET: &str = "Connection reset by peer (os error 104)";
const OFFLINE_STEP: &str = "Check the PC’s address and make sure its streaming app is running.";

fn unreachable_manual_pc() -> Frames {
    let mut f = Frames::new(record("", false, false), Reach::Offline);
    f.hosts.list[0].error = Some(RESET.into());
    f.hosts.discovering = true;
    f.ctx.enable_accesskit();
    f.settle();
    f
}

#[test]
fn a_manual_retry_announces_a_fast_refusal_once_even_without_a_checking_frame() {
    for action in ["button", "card", "menu"] {
        let mut f = unreachable_manual_pc();
        let id = f.hosts.list[0].id;
        let retry = Id::unique(("pc-action", id));
        let body = Id::unique(("pc-card", id));
        assert!(shows(&f, OFFLINE_STEP) && shows(&f, "View details"));
        assert!(!shows(&f, RESET) && !shows(&f, "Pair") && !shows(&f, "Still offline"));
        let commands = if action == "menu" {
            f.press(Key::F2);
            assert!(focus_shows(&f, "Check again"));
            f.press(Key::Enter)
        } else {
            let rect = f
                .ctx
                .read_response(if action == "card" { body } else { retry })
                .unwrap()
                .rect;
            f.click_at(rect.center(), egui::PointerButton::Primary)
        };
        assert!(
            matches!(commands.as_slice(), [Command::Refresh(pc)] if *pc == id),
            "{action}"
        );
        // The worker has already answered by the first redraw and the error hasn't changed.
        f.l.pc_recheck_started(id, "");
        assert!(f.settle().is_empty());
        let answer = "192.0.2.7 is still offline.";
        assert!(
            shows(&f, "Still offline") && shows(&f, answer),
            "{action} {:?}",
            f.drawn
        );
        assert!(f.access.as_ref().unwrap().nodes.iter().any(|(_, n)| {
            n.live() == Some(egui::accesskit::Live::Polite) && n.value() == Some(answer)
        }));
        assert!(f.no_dialog() && !shows(&f, RESET));
        // The next background poll, even with a different error, makes no new announcement.
        f.time += 6.;
        f.hosts.list[0].error = Some("timeout".into());
        f.settle();
        assert!(shows(&f, "Offline") && !shows(&f, "Still offline") && !shows(&f, answer));
        assert!(!shows(&f, "timeout"));
        f.hosts.list[0].reach = Reach::Online;
        f.settle();
        assert!(shows(&f, "Pair") && !shows(&f, "192.0.2.7 is online."));
    }
}

#[test]
fn a_pending_retry_cannot_repeat_or_activate_pair_as_the_pc_returns() {
    let mut f = unreachable_manual_pc();
    let id = f.hosts.list[0].id;
    f.l.pc_recheck_started(id, "");
    f.hosts.list[0].checking = true;
    f.settle();
    assert!(shows(&f, "Checking…") && !shows(&f, "Still offline"));
    let tree = f.access.as_ref().unwrap();
    let retry = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
    assert!(retry.1.is_disabled() && !retry.1.supports_action(egui::accesskit::Action::Click));
    assert!(f.press(Key::Enter).is_empty());
    let body = f
        .ctx
        .read_response(Id::unique(("pc-card", id)))
        .unwrap()
        .rect;
    assert!(
        f.click_at(body.center(), egui::PointerButton::Primary)
            .is_empty()
    );
    f.ctx
        .memory_mut(|m| m.request_focus(Id::unique(("pc-action", id))));
    f.press(Key::F2);
    assert!(focus_shows(&f, "Check again"));
    assert!(f.press(Key::Enter).is_empty() && f.options_open());
    // A manually added PC only just learned its name and unique ID.
    let pc = &mut f.hosts.list[0];
    pc.checking = false;
    pc.reach = Reach::Online;
    pc.record.name = "Studio".into();
    pc.record.unique_id = "uid".into();
    pc.error = None;
    assert!(
        f.press(Key::Enter).is_empty(),
        "the old row may now say Pair"
    );
    assert!(f.options_open());
    f.press(Key::Escape);
    assert!(shows(&f, "Studio is online.") && shows(&f, "Pair"));
    assert!(matches!(f.press(Key::Enter).as_slice(), [Command::Pair(pc)] if *pc == id));
}

#[test]
fn recheck_results_do_not_follow_a_replaced_or_removed_pc_or_outlive_recovery() {
    for gone in [false, true] {
        let mut f = Frames::new(record("Den", true, false), Reach::Offline);
        let id = f.hosts.list[0].id;
        f.l.pc_recheck_started(id, "Den");
        f.hosts.list[0].checking = true;
        f.settle();
        let body = f
            .ctx
            .read_response(Id::unique(("pc-card", id)))
            .unwrap()
            .rect;
        let commands = f.click_at(body.center(), egui::PointerButton::Primary);
        assert!(matches!(commands.as_slice(), [Command::OpenApps(pc)] if *pc == id));
        if gone {
            f.hosts.list.clear();
        } else {
            f.hosts.list[0].record = record("Another", true, false);
            f.hosts.list[0].checking = false;
        }
        f.settle();
        assert!(f.l.pc_rechecks.is_empty() && !shows(&f, "Still offline"));
    }
    let mut f = unreachable_manual_pc();
    f.l.pc_recheck_started(f.hosts.list[0].id, "");
    f.settle();
    assert!(shows(&f, "Still offline"));
    f.hosts.list[0].reach = Reach::Online;
    f.settle();
    assert!(f.l.pc_rechecks.is_empty() && !shows(&f, "192.0.2.7 is still offline."));
}

#[test]
fn an_unreachable_pc_only_exposes_diagnostics_in_details_and_keeps_recovery() {
    let mut f = unreachable_manual_pc();
    let id = f.hosts.list[0].id;
    // A cached answer with one-time pairing must not enable either pairing action.
    f.hosts.list[0].info = Some(answer(false, 0));
    f.press(Key::F2);
    assert!(f.options_open() && focus_shows(&f, "Check again"));
    for label in [
        "Check again",
        "Customize for this PC",
        "View details",
        "Pairing help",
        "Manage PC",
    ] {
        assert!(shows(&f, label), "{label} {:?}", f.drawn);
    }
    for label in ["Pair", "Pair with one-time PIN", RESET] {
        assert!(!shows(&f, label));
    }
    let mut commands = Vec::new();
    for option in [HostOption::Pair, HostOption::PairOtp] {
        assert!(
            f.l.choose_host_option(&f.hosts.list[0], option, &mut commands)
                .is_none()
        );
    }
    assert!(commands.is_empty());
    assert!(!f.access.as_ref().unwrap().nodes.iter().any(|(_, n)| {
        [n.label(), n.value(), n.description()]
            .into_iter()
            .flatten()
            .any(|s| s.contains(RESET))
    }));
    f.select_pc_option(HostOption::Details);
    assert_eq!(f.l.screen, Screen::HostDetails(id));
    assert!(shows(&f, RESET));
    assert!(f.access.as_ref().unwrap().nodes.iter().any(|(_, n)| {
        [n.label(), n.value()]
            .into_iter()
            .flatten()
            .any(|s| s.contains(RESET))
    }));
    f.press(Key::Escape);
    assert_eq!(f.l.screen, Screen::Hosts);
    assert!(focus_shows(&f, "Try again") && !shows(&f, RESET));
    f.press(Key::F2);
    f.select_pc_option(HostOption::Manage);
    assert!(shows(&f, "Remove PC") && shows(&f, "Rename"));
}

#[test]
fn offline_recovery_is_readable_on_a_handheld_and_when_zoomed() {
    for size in [
        vec2(320., 520.),
        vec2(720., 400.),
        vec2(1280. / 1.5, 720. / 1.5),
    ] {
        let mut f = unreachable_manual_pc();
        f.size = size;
        f.l.settings.language = Language::German;
        f.l.settings.reduce_motion = ReduceMotion::Reduce;
        if size.x > 800. {
            f.l.settings.ui_zoom = 150;
        }
        let id = f.hosts.list[0].id;
        f.l.pc_recheck_started(id, "");
        f.settle();
        // The page may scroll on to its last line; the card and what to do are in the window.
        assert_fits(&f, "handheld retry", false);
        let retry = f
            .ctx
            .read_response(Id::unique(("pc-action", id)))
            .unwrap()
            .rect;
        let more = f
            .ctx
            .read_response(Id::unique(("pc-action", id)).with("options"))
            .unwrap()
            .rect;
        assert!(retry.height() >= 48. && more.width() >= 48. && !more.intersects(retry));
        let advice = f.placed.iter().find(|(t, ..)| t == tr(OFFLINE_STEP));
        let advice = advice.expect("what to do").1;
        assert!(
            retry.bottom() <= size.y && advice.bottom() <= size.y,
            "{retry:?} {advice:?}"
        );
        let page: Vec<String> = f.drawn.clone();
        f.press(Key::F2);
        assert_fits(&f, "handheld recovery menu", false);
        // The page goes on under the window's edge as before; the menu over it is whole.
        let screen = Rect::from_min_size(Pos2::ZERO, size);
        let menu = |t: &str| !t.trim().is_empty() && !page.iter().any(|was| was == t);
        for (text, rect, clip) in f.placed.iter().filter(|(t, ..)| menu(t)) {
            assert!(
                !must_stay_in_window(*rect, *clip, screen)
                    || screen.expand(1.0).contains_rect(*rect),
                "{text:?} leaves the window: {rect:?} in {screen:?}"
            );
        }
        assert!(areas_past_window(&f.ctx, screen).is_empty());
        assert!(focus_shows(&f, tr("Check again")) && !shows(&f, tr("Pair")));
        f.select_pc_option(HostOption::Details);
        assert_eq!(f.l.screen, Screen::HostDetails(id));
        assert!(shows(&f, RESET));
    }
}

#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn pc_recheck_screenshots() {
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    for (name, width, height, language) in [
        ("night", 1280., 800., Language::English),
        ("small", 320., 520., Language::German),
        ("landscape", 720., 400., Language::English),
    ] {
        let mut f = unreachable_manual_pc();
        f.shots = true;
        f.size = vec2(width, height);
        f.l.settings.language = language;
        f.l.settings.theme = if name == "small" {
            crate::config::Theme::Light
        } else {
            crate::config::Theme::Dark
        };
        f.l.settings.reduce_motion = ReduceMotion::Reduce;
        f.l.input_source = crate::input_source::InputSource::Keyboard;
        f.l.pc_recheck_started(f.hosts.list[0].id, "");
        f.settle();
        f.shoot(&dir, &format!("retry-{name}"));
        f.press(Key::F2);
        f.settle();
        f.shoot(&dir, &format!("recovery-{name}"));
        if name == "night" {
            f.select_pc_option(HostOption::Details);
            f.settle();
            f.shoot(&dir, "details");
        }
    }
}

#[test]
fn freshly_paired_pc_options_prioritise_the_library_and_hide_locked_power_details_until_opened() {
    use HostOption::*;
    let mut f = paired_menu_state(false).frames();
    f.ctx.enable_accesskit();
    f.size = vec2(1280.0, 720.0);
    f.settle();
    let options = host_options(&f.hosts.list[0]);
    assert_eq!(
        options,
        [
            OpenLibrary,
            Settings,
            MicOnly,
            Files,
            PairAnother,
            Manage,
            Power
        ]
    );
    f.press(Key::F2);
    assert!(focus_shows(&f, "Open library"));
    assert!(shows(&f, "Device permissions"));
    for action in options {
        let (_, text, clip) = f
            .placed
            .iter()
            .rfind(|(t, ..)| t == tr(action.label()))
            .unwrap();
        assert!(
            clip.contains_rect(*text),
            "{action:?} fits without scrolling"
        );
    }
    for action in [HibernatePc, RestartPc, ShutDownPc, Remove, Unpair, Rename] {
        assert!(
            !shows(&f, tr(action.label())),
            "{action:?} belongs on a subpage"
        );
    }

    f.select_pc_option(Power);
    assert!(focus_shows(&f, "Back"));
    let power = HostMenuPage::Power.options(&f.hosts.list[0]);
    assert_eq!(power, [Back, HibernatePc, RestartPc]);
    for option in [HibernatePc, RestartPc] {
        f.press(Key::ArrowDown);
        let reason = option.blocked(&f.hosts.list[0]).unwrap();
        assert_eq!(f.drawn.iter().filter(|s| *s == tr(reason)).count(), 1);
        assert!(focus_shows(&f, tr(option.label())));
        let tree = f.access.as_ref().unwrap();
        let node = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
        let label = format!("{}, {}", tr(option.label()), tr(reason));
        assert_eq!(node.1.label(), Some(label.as_str()));
        assert!(node.1.is_disabled());
        assert!(!node.1.supports_action(egui::accesskit::Action::Click));
        assert!(f.press(Key::Enter).is_empty() && f.options_open());
    }
}

/// The hint offers Options on the card's smaller buttons too, so F2, X and a held OK open them there.
#[test]
fn a_pcs_options_open_from_its_gear_and_its_update_button() {
    let offered = every_state()
        .into_iter()
        .find(|s| s.name == "power")
        .unwrap()
        .frames();
    for (mut f, button) in [
        (paired_menu_state(false).frames(), "settings"),
        (offered, "update-host"),
    ] {
        let button = Id::unique(("pc-action", f.hosts.list[0].id)).with(button);
        assert!(f.ctx.read_response(button).is_some(), "{:?}", f.drawn);
        f.ctx.memory_mut(|m| m.request_focus(button));
        f.settle();
        assert!(crate::ui::focus_has_options(&f.ctx));
        f.press(Key::F2);
        assert!(f.options_open(), "{:?}", f.drawn);
    }
}

#[test]
fn power_and_management_go_back_to_the_opener_even_after_a_poll() {
    for opener in [HostOption::Power, HostOption::Manage] {
        let mut f = paired_menu_state(false).frames();
        f.l.tv = true;
        f.l.input_source = crate::input_source::InputSource::Remote;
        f.size = vec2(1280.0, 720.0);
        f.settle();
        let card = f.ctx.memory(|m| m.focused());
        f.press(Key::F2);
        f.select_pc_option(opener);
        assert!(focus_shows(&f, "Back"));
        assert!(!shows(&f, "Enter"));
        // A game starts as we go Back, moving the opener down one row.
        f.hosts.list[0].begin_art(7, "");
        f.hosts.list[0].info.as_mut().unwrap().current_game = 7;
        assert!(
            f.press(Key::Enter).is_empty(),
            "a second OK on the page goes Back"
        );
        // On a short TV, the new position of the opener can be below the fold.
        // Let the scroll finish before comparing its painted and focus rectangles.
        f.settle();
        f.settle();
        assert!(
            focus_shows(&f, tr(opener.label())),
            "{opener:?} {:?}",
            f.drawn
        );
        f.press(Key::Enter);
        assert!(focus_shows(&f, "Back"));
        pad_press(&mut f, Key::Escape);
        f.settle();
        f.settle();
        assert!(focus_shows(&f, tr(opener.label())));
        pad_press(&mut f, Key::Escape);
        assert!(f.no_dialog());
        assert_eq!(f.ctx.memory(|m| m.focused()), card);
    }
}

#[test]
fn a_long_offline_error_leaves_room_to_recover_without_a_wake_address() {
    let mut f = Frames::new(record("Studio PC", true, false), Reach::Offline);
    f.hosts.list[0].error = Some("Verbindung fehlgeschlagen. ".repeat(120));
    fit_150(&mut f);
    f.press(Key::F2);
    assert!(f.options_open());
    assert_fits(&f, "offline recovery", true);
    assert!(focus_shows(&f, tr("Check again")));
    assert!(matches!(
        f.press(Key::Enter).as_slice(),
        [Command::Refresh(_)]
    ));
}

#[test]
fn offline_home_and_game_actions_follow_wake_settings_and_ignore_a_changed_target() {
    // Where the words fit, the button also says that the game starts.
    const WAKES: [&str; 2] = ["Wake up the PC and play", "Wake up"];
    for (home, width) in [(true, 1280.0), (false, 1280.0), (false, 500.0)] {
        let mut f = if home {
            home_with_games(1)
        } else {
            game_page_with_profiles(&[])
        };
        let pc = f.hosts.list[0].id;
        let play = Id::unique(if home { "hero-play" } else { "game-play" });
        f.size = vec2(width, 800.);
        f.hosts.list[0].reach = Reach::Offline;
        f.l.settings.wake_on_lan = false;
        f.settle();
        f.ctx.memory_mut(|m| m.request_focus(play));
        f.settle();
        assert!(
            focus_shows(&f, "Try again") && !WAKES.iter().any(|w| shows(&f, w)),
            "{home} {width} {:?}",
            f.drawn
        );
        assert!(
            f.press(Key::Enter)
                .iter()
                .any(|c| matches!(c, Command::Refresh(id) if *id == pc))
        );
        // A newly enabled Wake up must never run on the press aimed at Try again.
        f.hosts.list[0].record.settings =
            Some(serde_json::from_str(r#"{"wake_on_lan":true}"#).unwrap());
        assert!(
            !f.press(Key::Enter)
                .iter()
                .any(|c| matches!(c, Command::Wake(_)))
        );
        assert!(
            WAKES.iter().any(|w| focus_shows(&f, w)),
            "{home} {width} {:?}",
            f.drawn
        );
        assert!(
            f.press(Key::Enter)
                .iter()
                .any(|c| matches!(c, Command::Wake(id) if *id == pc))
        );
    }
}

#[test]
fn power_rechecks_permissions_and_keeps_the_selected_pc_through_discovery() {
    let mut f = paired_menu_state(true).frames();
    let host = f.hosts.list[0].id;
    f.hosts.list[0].begin_art(7, "");
    f.press(Key::F2);
    f.select_pc_option(HostOption::Power);
    f.press(Key::ArrowDown);
    assert!(focus_shows(&f, "Hibernate PC"));
    f.hosts.list[0]
        .native
        .capabilities
        .as_mut()
        .unwrap()
        .files
        .sleep = false;
    assert!(
        f.press(Key::Enter).is_empty(),
        "the row now shows Restart PC"
    );
    assert_eq!(f.l.host_menu_page, HostMenuPage::Power);
    assert!(shows(&f, crate::hosts::SLEEP_NOT_ALLOWED));
    // The full list disappears and a different PC takes the first slot.
    let mut other = paired_menu_state(true).frames().hosts.list.remove(0);
    other.id = host + 1;
    other.begin_art(7, "");
    f.hosts.list[0] = other;
    assert!(f.press(Key::Enter).is_empty());
    assert!(f.no_dialog());
}

#[test]
fn pc_options_navigation_replaces_a_vanished_power_page_with_recovery() {
    let mut f = paired_menu_state(false).frames();
    let host = f.hosts.list[0].id;
    f.press(Key::F2);
    f.select_pc_option(HostOption::Power);
    assert!(f.press(Key::ArrowLeft).is_empty() && focus_shows(&f, "Power"));
    assert!(f.press(Key::ArrowRight).is_empty() && focus_shows(&f, "Back"));
    f.hosts.list[0].reach = Reach::Offline;
    f.hosts.list[0].info = None;
    assert!(
        f.press(Key::Enter).is_empty(),
        "a poll is never a request to wake or check a PC"
    );
    assert!(focus_shows(&f, "Check again"));
    assert!(shows(&f, "Wake up") && shows(&f, "View details"));
    assert!(!shows(&f, "Power"));
    assert!(matches!(f.press(Key::Enter).as_slice(), [Command::Refresh(id)] if *id == host));
}

#[test]
fn pc_switcher_discovery_during_a_press_cannot_target_another_pc() {
    let (mut f, [den, ..]) = three_pcs();
    focus_capsule(&mut f);
    f.press(Key::Enter);
    assert_eq!(focused_row(&f).as_deref(), Some("Den"));
    f.hosts.list.swap(0, 1);
    let commands = f.press(Key::Enter);
    assert!(!commands.iter().any(|c| matches!(
        c,
        Command::OpenApps(_) | Command::Pair(_) | Command::Wake(_) | Command::Launch { .. }
    )));
    assert!(matches!(f.l.dialog, Dialog::PcSheet { current } if current == den));
}

#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn pc_menu_screenshots() {
    use crate::config::Theme;
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    for (name, theme, lang, size, tv, running) in [
        (
            "night",
            Theme::Dark,
            Language::English,
            vec2(1280., 800.),
            false,
            false,
        ),
        (
            "day-de",
            Theme::Light,
            Language::German,
            vec2(1280., 720.),
            false,
            false,
        ),
        (
            "oled-ja",
            Theme::Oled,
            Language::Japanese,
            vec2(1280., 720.),
            false,
            true,
        ),
        (
            "hc-tv",
            Theme::Dark,
            Language::English,
            vec2(1920., 1080.),
            true,
            true,
        ),
        (
            "4k-tv-de",
            Theme::Dark,
            Language::German,
            vec2(1920., 1080.),
            true,
            false,
        ),
        (
            "narrow-de",
            Theme::Light,
            Language::German,
            vec2(360., 720.),
            false,
            false,
        ),
    ] {
        let mut f = paired_menu_state(running).frames();
        f.shots = true;
        f.size = size;
        f.native_ppp = if name.starts_with("4k") { 2.0 } else { 1.0 };
        f.l.settings.theme = theme;
        f.l.settings.language = lang;
        f.l.settings.high_contrast = name == "hc-tv";
        f.l.tv = tv;
        f.l.input_source = if tv {
            crate::input_source::InputSource::Remote
        } else {
            crate::input_source::InputSource::Keyboard
        };
        let pc = &mut f.hosts.list[0];
        pc.apps = Apps::Loaded(Arc::new(vec![
            nightjar_policy::http::App {
                name: "Desktop".into(),
                ..game(7)
            },
            nightjar_policy::http::App {
                name: "Remote Monitor".into(),
                control: nightjar_policy::http::AppControl::Monitor,
                ..game(2)
            },
        ]));
        f.l.go(Screen::Apps(pc.id));
        f.settle();
        if lang == Language::Japanese {
            let Some(path) = std::env::var_os("NIGHTJAR_SHOTS_JA_FONT") else {
                continue;
            };
            let font = egui::FontData::from_owned(std::fs::read(path).unwrap());
            f.ctx
                .data_mut(|d| d.insert_temp(crate::theme::fonts_key(), crate::strings::Lang::Ja));
            f.ctx
                .set_fonts(crate::theme::definitions(crate::theme::SystemFonts {
                    regular: Some(font.clone()),
                    semibold: Some(font),
                    ..Default::default()
                }));
            f.settle();
        }
        if size.x < 480. {
            f.l.open_menu(
                Dialog::HostOptions {
                    host: f.hosts.list[0].id,
                },
                Anchor::Center,
                "top-pc".into(),
            );
        } else {
            focus_capsule(&mut f);
            f.press(Key::Enter);
        }
        f.settle();
        assert!(f.options_open());
        f.shoot(&dir, &format!("pc-{name}"));
        f.select_pc_option(HostOption::Power);
        f.settle();
        f.shoot(&dir, &format!("power-{name}"));
        if matches!(name, "night" | "day-de") {
            f.press(Key::Escape);
            f.press(Key::ArrowUp);
            f.press(Key::Enter);
            f.settle();
            f.shoot(&dir, &format!("manage-{name}"));
            let host = f.hosts.list[0].id;
            f.l.settings.wake_on_lan = name == "day-de";
            if name == "day-de" {
                f.hosts.list[0].record.mac = None;
            }
            f.l.ask(Dialog::ConfirmSleep {
                host,
                ask: 1,
                name: "Studio PC".into(),
                offer: Some(("test".into(), Handed::now())),
                both: false,
            });
            f.settle();
            f.settle();
            f.shoot(&dir, &format!("sleep-warning-{name}"));
            f.l.ask(Dialog::ConfirmPcPower {
                host,
                ask: 2,
                name: "Studio PC".into(),
                action: PcPower::Hibernate,
                offer: Some(("test".into(), Handed::now(), false)),
            });
            f.settle();
            f.settle();
            f.shoot(&dir, &format!("hibernate-warning-{name}"));
        }
    }
}

#[test]
fn pair_another_device_is_listed_where_offered_and_says_what_it_needs() {
    let f = every_state()
        .into_iter()
        .find(|s| s.name == "paired")
        .unwrap()
        .frames();
    assert!(
        !host_options(&f.hosts.list[0]).contains(&HostOption::PairAnother),
        "an older host"
    );
    let mut f = approving_frames(false);
    assert!(
        host_options(&f.hosts.list[0]).contains(&HostOption::PairAnother),
        "no permission"
    );
    assert_eq!(
        f.hosts.list[0].pair_another_option(),
        Some(Err(crate::hosts::PAIRING_NOT_ALLOWED))
    );
    assert!(tr(crate::hosts::PAIRING_NOT_ALLOWED).contains("Approve new devices"));
    assert!(!f.hosts.list[0].may_approve_pairing());
    // The permission alone is enough, as Host control is.
    f.hosts.list[0]
        .native
        .capabilities
        .as_mut()
        .unwrap()
        .files
        .pairing_approve = true;
    assert_eq!(f.hosts.list[0].pair_another_option(), Some(Ok(())));
    let mut f = approving_frames(true);
    assert_eq!(f.hosts.list[0].pair_another_option(), Some(Ok(())));
    // Requests read before Host control went away are not offered.
    f.hosts.list[0].native.pairing_requests = vec![tv_request("a1")];
    assert_eq!(f.hosts.list[0].waiting_to_pair().len(), 1);
    f.hosts.list[0]
        .native
        .capabilities
        .as_mut()
        .unwrap()
        .capabilities
        .permissions
        .host_control = false;
    assert!(f.hosts.list[0].waiting_to_pair().is_empty());
}

#[test]
fn an_empty_request_list_says_what_to_do_on_the_new_device() {
    let mut f = approving_frames(true);
    let id = f.hosts.list[0].id;
    f.l.dialog = Dialog::PairRequests { only: Some(id) };
    f.l.focus_dialog = true;
    f.settle();
    assert!(
        f.placed
            .iter()
            .any(|(t, ..)| t.contains("Nightjar or Moonlight")),
        "{:?}",
        f.placed.iter().map(|p| &p.0).collect::<Vec<_>>()
    );
    f.l.dialog = Dialog::PairRequests { only: None };
    f.settle();
    assert!(
        f.placed
            .iter()
            .any(|(t, ..)| t.contains("select this PC in Nightjar or Moonlight")),
        "{:?}",
        f.drawn
    );
}

#[test]
fn the_pin_pad_is_an_even_grid_under_its_pin_line() {
    let mut f = approving_frames(true);
    f.hosts.list[0].native.pairing_requests = vec![tv_request("a1")];
    f.l.dialog = dialogs::approve_dialog(
        &f.hosts.list[0],
        &f.hosts.list[0].native.pairing_requests[0].clone(),
    );
    f.settle();
    let at = |text: &str| {
        f.placed
            .iter()
            .find(|(t, ..)| t == text)
            .map(|p| p.1.center())
            .unwrap_or_else(|| panic!("{text}"))
    };
    for (a, b) in [
        ("1", "4"),
        ("4", "7"),
        ("2", "5"),
        ("5", "8"),
        ("8", "0"),
        ("3", "6"),
        ("6", "9"),
    ] {
        assert!((at(a).x - at(b).x).abs() < 1.0, "{a} above {b}");
    }
    let (left, right) = (at("2").x - at("1").x, at("3").x - at("2").x);
    assert!(
        (left - right).abs() < 1.0,
        "even columns: {left} and {right}"
    );
    assert!(
        (at("2").x - f.size.x / 2.0).abs() < 1.0,
        "the middle column is the dialog's middle, as its slots are"
    );
}

#[test]
fn the_pin_dialog_works_with_a_controller_and_with_the_keyboard() {
    let mut f = approving_frames(true);
    let id = f.hosts.list[0].id;
    f.hosts.list[0].native.pairing_requests = vec![tv_request("a1")];
    f.l.dialog = dialogs::approve_dialog(
        &f.hosts.list[0],
        &f.hosts.list[0].native.pairing_requests[0].clone(),
    );
    f.l.focus_dialog = true;
    f.settle();
    // The pad opens focused on 1, and Enter (a controller's A) presses it; 2 is one step right.
    f.press(Key::Enter);
    f.press(Key::ArrowRight);
    f.press(Key::Enter);
    let pin = |f: &Frames| match &f.l.dialog {
        Dialog::ApprovePairing { pin, .. } => pin.clone(),
        other => panic!("{:?}", std::mem::discriminant(other)),
    };
    assert_eq!(pin(&f), "12");
    // Approve stays off until the PIN is whole: Backspace keeps it so.
    f.press(Key::Backspace);
    assert_eq!(pin(&f), "1");
    if let Dialog::ApprovePairing { pin, .. } = &mut f.l.dialog {
        "123".clone_into(pin);
    }
    f.settle();
    // The last digit moves the focus to Approve, so Enter sends it.
    let four = f
        .placed
        .iter()
        .find(|(t, ..)| t == "4")
        .map(|p| p.1)
        .expect("4");
    f.click_at(four.center(), egui::PointerButton::Primary);
    assert_eq!(pin(&f), "1234");
    f.settle();
    let commands = f.press(Key::Enter);
    assert!(commands.iter().any(|c| matches!(c, Command::ApprovePairing { host, request, pin, .. } if *host == id && request == "a1" && pin == "1234")), "Enter on Approve");
    assert!(matches!(
        &f.l.dialog,
        Dialog::ApprovePairing { busy: true, .. }
    ));
    // While the PC answers, nothing more goes out.
    let commands = f.press(Key::Enter);
    assert!(!commands.iter().any(|c| matches!(
        c,
        Command::ApprovePairing { .. } | Command::DenyPairing { .. }
    )));
}

#[test]
fn approve_needs_all_four_digits_and_deny_needs_none() {
    let mut f = approving_frames(true);
    let id = f.hosts.list[0].id;
    f.hosts.list[0].native.pairing_requests = vec![tv_request("a1")];
    f.l.dialog = dialogs::approve_dialog(
        &f.hosts.list[0],
        &f.hosts.list[0].native.pairing_requests[0].clone(),
    );
    f.settle();
    let approve = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Approve")
        .map(|p| p.1)
        .expect("Approve");
    let commands = f.click_at(approve.center(), egui::PointerButton::Primary);
    assert!(
        !commands
            .iter()
            .any(|c| matches!(c, Command::ApprovePairing { .. })),
        "no PIN yet"
    );
    let deny = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Deny")
        .map(|p| p.1)
        .expect("Deny");
    let commands = f.click_at(deny.center(), egui::PointerButton::Primary);
    assert!(commands.iter().any(|c| matches!(c, Command::DenyPairing { host, request, .. } if *host == id && request == "a1")));
}

#[test]
fn a_refusal_shows_the_hosts_words_and_a_success_a_toast() {
    let mut f = approving_frames(true);
    let id = f.hosts.list[0].id;
    f.hosts.list[0].native.pairing_requests = vec![tv_request("a1")];
    f.l.dialog = dialogs::approve_dialog(
        &f.hosts.list[0],
        &f.hosts.list[0].native.pairing_requests[0].clone(),
    );
    f.l.pairing_answered(
        id,
        "a1",
        "TV",
        false,
        Err("That is not the PIN TV shows.".into()),
    );
    assert!(
        matches!(&f.l.dialog, Dialog::Message { body, .. } if body == "That is not the PIN TV shows.")
    );
    f.l.dialog = dialogs::approve_dialog(
        &f.hosts.list[0],
        &f.hosts.list[0].native.pairing_requests[0].clone(),
    );
    f.l.pairing_answered(id, "a1", "TV", true, Ok(()));
    assert!(f.no_dialog(), "a denial says nothing more");
}

#[test]
fn home_shows_who_waits_and_opens_their_pin() {
    let mut f = approving_frames(true);
    f.l.screen = Screen::Home;
    f.hosts.list[0].native.pairing_requests = vec![tv_request("a1")];
    f.settle();
    let banner = f
        .placed
        .iter()
        .find(|(t, ..)| t == "TV wants to pair")
        .map(|p| p.1)
        .expect("the banner");
    f.click_at(banner.center(), egui::PointerButton::Primary);
    assert!(matches!(&f.l.dialog, Dialog::ApprovePairing { request, .. } if request == "a1"));
    f.l.dialog = Dialog::None;
    f.hosts.list[0]
        .native
        .pairing_requests
        .push(tv_request("a2"));
    f.settle();
    let banner = f
        .placed
        .iter()
        .find(|(t, ..)| t == "2 devices want to pair")
        .map(|p| p.1)
        .expect("the count");
    f.click_at(banner.center(), egui::PointerButton::Primary);
    assert!(matches!(&f.l.dialog, Dialog::PairRequests { only: None }));
}

#[test]
fn update_the_pcs_host_is_offered_with_host_control_and_confirmed_with_cancel_focused() {
    let offered = |name| {
        let f = every_state()
            .into_iter()
            .find(|s| s.name == name)
            .unwrap()
            .frames();
        HostMenuPage::Manage
            .options(&f.hosts.list[0])
            .contains(&HostOption::UpdateHost)
    };
    assert!(offered("power"));
    assert!(!offered("power not allowed"), "not without Host control");
    // Not again while it installs or is queued as an Install now, as after a tap: no second
    // update.started. An automatic update waiting for an idle PC, as while streaming, still
    // takes Install now.
    for phase in ["waiting", "downloading", "ready", "installing"] {
        for install_now in [false, true] {
            let mut f = every_state()
                .into_iter()
                .find(|s| s.name == "power")
                .unwrap()
                .frames();
            let update = f.hosts.list[0].native.update.as_mut().unwrap();
            (update.phase, update.install_now) = (phase.into(), install_now);
            let shown = HostMenuPage::Manage
                .options(&f.hosts.list[0])
                .contains(&HostOption::UpdateHost);
            assert_eq!(
                shown,
                phase != "installing" && !install_now,
                "{phase} {install_now}"
            );
        }
    }
    assert!(!offered("paired"), "not where the PC does not list it");
    // Not allowed: one row says so for both.
    let locked = every_state()
        .into_iter()
        .find(|s| s.name == "power not allowed")
        .unwrap()
        .frames();
    let options = HostMenuPage::Power.options(&locked.hosts.list[0]);
    assert!(
        options.contains(&HostOption::RestartPc) && !options.contains(&HostOption::ShutDownPc),
        "{options:?}"
    );
    let mut f = every_state()
        .into_iter()
        .find(|s| s.name == "power")
        .unwrap()
        .frames();
    let id = f.hosts.list[0].id;
    f.l.dialog = Dialog::ConfirmUpdate {
        host: id,
        name: "PC".into(),
        version: "3.4.0".into(),
    };
    f.l.focus_dialog = true;
    f.settle();
    let commands = f.press(Key::Enter);
    assert!(
        !commands
            .iter()
            .any(|c| matches!(c, Command::InstallUpdate { .. }))
            && f.no_dialog(),
        "Enter on the focused Cancel"
    );
    f.l.dialog = Dialog::ConfirmUpdate {
        host: id,
        name: "PC".into(),
        version: "3.4.0".into(),
    };
    f.settle();
    let update = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Update")
        .map(|p| p.1)
        .expect("Update");
    let commands = f.click_at(update.center(), egui::PointerButton::Primary);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::InstallUpdate { host } if *host == id))
    );
    // Done is a notice, not a dialog to dismiss.
    f.l.update_answered(id, "PC", Ok(UpdateStep::Back("3.4.0".into())));
    assert!(f.no_dialog());
    assert!(
        f.l.toast
            .as_ref()
            .is_some_and(|(text, _)| text.contains("3.4.0"))
    );
}

#[test]
fn a_pc_that_takes_usb_devices_lists_them_and_its_one_step() {
    let frames = |state| {
        let mut f = every_state()
            .into_iter()
            .find(|s| s.name == "usb setup")
            .unwrap()
            .frames();
        f.hosts.list[0].native.capabilities = Some(usb_native(state));
        f
    };
    let row = |f: &Frames| {
        f.l.menu_options(HostMenuPage::Main(None), &f.hosts.list[0])
            .contains(&HostOption::UsbDevices)
    };
    use UsbHostState::*;
    // The page says what the PC waits for, or why it takes none.
    for state in [
        Ready,
        NeedsSetup,
        SettingUp,
        NeedsRestart,
        NeedsAdministrator,
        Off,
        NotAllowed,
    ] {
        assert!(row(&frames(state)), "{state:?}");
    }
    // A PC from before it says nothing; one that is off cannot be asked.
    let mut old = frames(NeedsSetup);
    let native = old.hosts.list[0].native.capabilities.as_mut().unwrap();
    native.capabilities.usb = None;
    assert!(!row(&old));
    let mut off = frames(NeedsSetup);
    off.hosts.list[0].reach = Reach::Offline;
    assert!(!row(&off));
    // A TV app hands over no USB devices.
    let mut tv = frames(NeedsSetup);
    tv.l.tv = true;
    assert!(!row(&tv));

    let mut f = frames(NeedsSetup);
    let id = f.hosts.list[0].id;
    let ask = || Dialog::ConfirmUsbSetup {
        host: id,
        name: "PC".into(),
    };
    f.l.dialog = ask();
    f.l.focus_dialog = true;
    f.settle();
    let commands = f.press(Key::Enter);
    assert!(
        !commands
            .iter()
            .any(|c| matches!(c, Command::SetUpUsb { .. }))
            && f.no_dialog(),
        "Enter on the focused Cancel"
    );
    f.l.dialog = ask();
    f.settle();
    let button = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Set up")
        .map(|p| p.1)
        .expect("Set up");
    let commands = f.click_at(button.center(), egui::PointerButton::Primary);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::SetUpUsb { host } if *host == id))
    );
    // Under way and ready are notices; a restart or a failure stays until it is read.
    for state in [SettingUp, Ready] {
        f.l.usb_setup_answered(id, "PC", Ok(state));
        assert!(f.no_dialog() && f.l.toast.is_some());
    }
    for result in [
        Ok(NeedsRestart),
        Err("The driver did not start.".to_owned()),
    ] {
        f.l.dialog = Dialog::None;
        f.l.usb_setup_answered(id, "PC", result);
        assert!(matches!(f.l.dialog, Dialog::Message { .. }));
    }
}

#[test]
fn pc_card_update_pill_opens_confirmation_directly_and_hides_without_permission() {
    let mut f = every_state()
        .into_iter()
        .find(|s| s.name == "power")
        .unwrap()
        .frames();
    let id = f.hosts.list[0].id;
    f.size = vec2(1280.0, 800.0);
    f.settle();
    let pill = f
        .placed
        .iter()
        .find(|(text, ..)| text == "Update to 3.4.0")
        .map(|(_, rect, _)| *rect)
        .expect("PC card shows one-click Update to 3.4.0 pill");
    assert!(pill.width() > 60.0);
    f.click_at(pill.center(), egui::PointerButton::Primary);
    assert!(
        matches!(&f.l.dialog, Dialog::ConfirmUpdate { host, version, .. } if *host == id && version == "3.4.0"),
        "clicking PC card update pill opens ConfirmUpdate directly"
    );

    // Without Host control permission, no update pill is rendered on the PC card.
    let mut locked = every_state()
        .into_iter()
        .find(|s| s.name == "power not allowed")
        .unwrap()
        .frames();
    locked.size = vec2(1280.0, 800.0);
    locked.settle();
    assert!(
        !locked.drawn.iter().any(|text| text.contains("Update to")),
        "update pill must stay hidden when host_control is false"
    );
}

/// Visual review screenshots for PC card host-update pill and polished Controller Studio:
/// `NIGHTJAR_SHOTS=<dir> cargo test -p nightjar-desktop-ui --lib ux_polish_screenshots -- --ignored`.
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn ux_polish_screenshots() {
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("the folder for the screenshots");
    let capture_pcs =
        |name: &str, theme: crate::config::Theme, hc: bool, language: crate::config::Language| {
            let mut f = every_state()
                .into_iter()
                .find(|s| s.name == "power")
                .unwrap()
                .frames();
            f.shots = true;
            f.size = vec2(1280.0, 800.0);
            f.l.settings.theme = theme;
            f.l.settings.high_contrast = hc;
            f.l.settings.language = language;
            f.hosts.list[0].record.name = "Living Room PC".into();
            f.hosts.list[0]
                .native
                .update
                .as_mut()
                .unwrap()
                .latest_version = Some("7.0.1".into());
            f.settle();
            f.shoot(&dir, name);
            crate::theme::own_palette();
        };
    capture_pcs(
        "pcs-host-update-night",
        crate::config::Theme::Dark,
        false,
        crate::config::Language::English,
    );
    capture_pcs(
        "pcs-host-update-day-de",
        crate::config::Theme::Light,
        false,
        crate::config::Language::German,
    );
    capture_pcs(
        "pcs-host-update-hc",
        crate::config::Theme::Dark,
        true,
        crate::config::Language::English,
    );

    let capture_settings = |name: &str,
                            section: &'static str,
                            rail_more: bool,
                            theme: crate::config::Theme,
                            language: crate::config::Language| {
        let mut f = every_state()
            .into_iter()
            .find(|s| s.name == "paired")
            .unwrap()
            .frames();
        f.shots = true;
        f.size = vec2(1280.0, 800.0);
        f.l.settings.theme = theme;
        f.l.settings.language = language;
        f.l.settings_view.rail_more = rail_more;
        f.l.open_settings_section(section);
        f.settle();
        f.shoot(&dir, name);
        crate::theme::own_palette();
    };
    capture_settings(
        "settings-controller-night",
        crate::strings::en("Controller"),
        true,
        crate::config::Theme::Dark,
        crate::config::Language::English,
    );
    capture_settings(
        "settings-mouse-keyboard-night",
        crate::strings::en("Mouse & keyboard"),
        false,
        crate::config::Theme::Dark,
        crate::config::Language::English,
    );
    capture_settings(
        "settings-controller-de",
        crate::strings::en("Controller"),
        false,
        crate::config::Theme::Dark,
        crate::config::Language::German,
    );
    let mut f = every_state()
        .into_iter()
        .find(|s| s.name == "paired")
        .unwrap()
        .frames();
    f.shots = true;
    f.size = vec2(1280.0, 800.0);
    f.l.settings.theme = crate::config::Theme::Dark;
    f.l.settings.deadzone = 19;
    f.l.settings.stick_outer_deadzone = 9;
    f.pads.pads.push(crate::pads_view::PadEntry {
        id: 1,
        index: 0,
        key: "studio-pad".into(),
        name: "Xbox".into(),
        brand: crate::pads_view::PadBrand::Xbox,
        read_raw: Some(std::sync::Arc::new(|| {
            (1 | (1 << 10), [16000, -13000, 0, 0, 14000, 31000])
        })),
    });
    f.l.open_settings_section(crate::strings::en("Controller"));
    f.settle();
    f.shoot(&dir, "controller-live");
    crate::theme::own_palette();
}

#[test]
fn sleep_pc_waits_for_the_offer_and_spends_it_only_when_confirmed() {
    let mut f = every_state()
        .into_iter()
        .find(|s| s.name == "can sleep")
        .unwrap()
        .frames();
    let id = f.hosts.list[0].id;
    let at = Handed::now();
    let offer = || {
        Ok(SleepStep::Offer {
            token: "tok".into(),
            at,
        })
    };
    let sleeps = |commands: &[Command]| commands.iter().any(|c| matches!(c, Command::Sleep { .. }));
    let waiting = || Dialog::ConfirmSleep {
        host: id,
        ask: 1,
        name: "PC".into(),
        offer: None,
        both: false,
    };

    // Cancelled while the PC is asked: its offer, or its failure, says nothing afterwards.
    f.l.dialog = waiting();
    f.l.focus_dialog = true;
    f.settle();
    assert!(!sleeps(&f.press(Key::Enter)), "Cancel has focus");
    assert!(f.no_dialog());
    f.l.sleep_answered(id, 1, "Gaming PC", false, offer());
    f.l.sleep_answered(
        id,
        1,
        "Gaming PC",
        false,
        Err("The PC did not answer.".into()),
    );
    assert!(f.no_dialog(), "the user walked away from it");

    // The offer fills the confirmation; one for another PC does not.
    f.l.dialog = waiting();
    f.l.focus_dialog = true;
    f.settle();
    f.l.sleep_answered(id + 1, 1, "Gaming PC", false, offer());
    assert!(matches!(
        f.l.dialog,
        Dialog::ConfirmSleep { offer: None, .. }
    ));
    f.l.sleep_answered(id, 1, "Gaming PC", false, offer());
    assert!(
        matches!(&f.l.dialog, Dialog::ConfirmSleep { offer: Some((token, _)), .. } if token == "tok")
    );
    f.settle();
    assert!(
        !sleeps(&f.press(Key::Enter)),
        "Cancel still has focus once the offer is in"
    );
    f.l.dialog = waiting();
    f.l.sleep_answered(id, 1, "Gaming PC", false, offer());
    f.settle();
    f.press(Key::ArrowRight);
    let commands = f.press(Key::Enter);
    assert!(commands.iter().any(|c| matches!(c, Command::Sleep { host, ask: 1, token, at: when, both: false } if *host == id && token == "tok" && *when == at)));
    assert!(f.no_dialog());

    // The answers to the confirmed request are shown, the host's refusal word for word.
    // A request the PC took is a notice; nothing waits for OK.
    f.l.sleep_answered(id, 1, "Gaming PC", true, Ok(SleepStep::Accepted));
    assert!(f.no_dialog());
    assert!(matches!(&f.l.toast, Some((text, _)) if text == "Gaming PC is going to sleep"));
    let refusal = "End all applications and sessions before requesting sleep";
    f.l.sleep_answered(id, 1, "Gaming PC", true, Err(refusal.into()));
    assert!(
        matches!(&f.l.dialog, Dialog::Message { title, body } if title == "Could not put Gaming PC to sleep" && body == refusal)
    );
    // A failed offer the user still waits for is shown too.
    f.l.dialog = waiting();
    f.l.sleep_answered(
        id,
        1,
        "Gaming PC",
        false,
        Err(crate::hosts::SLEEP_BUSY.into()),
    );
    assert!(
        matches!(&f.l.dialog, Dialog::Message { body, .. } if body == crate::hosts::SLEEP_BUSY)
    );
}

#[test]
fn a_sleep_pc_answer_waits_for_the_dialog_the_user_is_in() {
    let mut f = every_state()
        .into_iter()
        .find(|s| s.name == "can sleep")
        .unwrap()
        .frames();
    let id = f.hosts.list[0].id;
    let other = id + 1;
    f.l.dialog = Dialog::Rename {
        host: other,
        text: "Living r".into(),
    };
    f.settle();
    f.l.sleep_answered(id, 1, "Gaming PC", true, Ok(SleepStep::Accepted));
    f.l.sleep_answered(
        id,
        2,
        "Gaming PC",
        true,
        Err("The PC did not answer.".into()),
    );
    f.settle();
    assert!(
        matches!(&f.l.dialog, Dialog::Rename { text, .. } if text == "Living r"),
        "the rename keeps its text"
    );
    assert!(
        matches!(&f.l.toast, Some((text, _)) if text == "Gaming PC is going to sleep"),
        "a taken request is a notice over it"
    );
    f.l.dialog = Dialog::None;
    f.settle();
    assert!(
        matches!(&f.l.dialog, Dialog::Message { title, .. } if title == "Could not put Gaming PC to sleep"),
        "the failure waits for it"
    );
    f.l.dialog = Dialog::None;
    f.settle();
    assert!(f.no_dialog(), "each once");
}

#[test]
fn a_late_offer_from_a_cancelled_sleep_pc_is_not_taken_for_the_new_one() {
    let mut f = every_state()
        .into_iter()
        .find(|s| s.name == "can sleep")
        .unwrap()
        .frames();
    let id = f.hosts.list[0].id;
    let at = Handed::now();
    let offer = |token: &str| {
        Ok(SleepStep::Offer {
            token: token.into(),
            at,
        })
    };
    let ask = |f: &mut Frames| {
        let mut commands = Vec::new();
        f.l.dialog =
            f.l.choose_host_option(&f.hosts.list[0], HostOption::Sleep, &mut commands)
                .unwrap();
        match commands[..] {
            [Command::SleepOffer { host, ask }] if host == id => ask,
            _ => panic!("Sleep PC asks the PC for a token"),
        }
    };
    let first = ask(&mut f);
    f.l.dialog = Dialog::None;
    let second = ask(&mut f);
    assert_ne!(first, second);

    // The first request's token comes back after the second request replaced it on the PC.
    f.l.sleep_answered(id, first, "Gaming PC", false, offer("old"));
    assert!(
        matches!(f.l.dialog, Dialog::ConfirmSleep { offer: None, .. }),
        "the old token is dropped"
    );
    f.l.sleep_answered(id, second, "Gaming PC", false, offer("new"));
    assert!(
        matches!(&f.l.dialog, Dialog::ConfirmSleep { offer: Some((token, _)), .. } if token == "new")
    );
    f.l.focus_dialog = true;
    f.settle();
    f.press(Key::ArrowRight);
    let commands = f.press(Key::Enter);
    assert!(commands.iter().any(
        |c| matches!(c, Command::Sleep { token, ask, .. } if token == "new" && *ask == second)
    ));
    // A failure of the cancelled request is not shown over the new one either.
    f.l.dialog = Dialog::ConfirmSleep {
        host: id,
        ask: second,
        name: "PC".into(),
        offer: None,
        both: false,
    };
    f.l.sleep_answered(
        id,
        first,
        "Gaming PC",
        false,
        Err("The PC did not answer.".into()),
    );
    assert!(matches!(
        f.l.dialog,
        Dialog::ConfirmSleep { offer: None, .. }
    ));
}

#[test]
fn sleep_pc_not_allowed_is_listed_with_the_reason_and_does_nothing() {
    let mut f = every_state()
        .into_iter()
        .find(|s| s.name == "sleep not allowed")
        .unwrap()
        .frames();
    f.ctx.enable_accesskit();
    assert!(
        HostMenuPage::Power
            .options(&f.hosts.list[0])
            .contains(&HostOption::Sleep)
    );
    f.press(Key::F2);
    assert!(shows(&f, "Device permissions") && !shows(&f, crate::hosts::SLEEP_NOT_ALLOWED));
    f.select_pc_option(HostOption::Power);
    assert!(
        f.drawn.iter().any(|t| t == crate::hosts::SLEEP_NOT_ALLOWED),
        "the reason is shown"
    );
    // And heard: the row's name carries the reason, not only the painted line.
    let sleep = HostOption::Sleep.label();
    let said = format!("{}, {}", tr(sleep), tr(crate::hosts::SLEEP_NOT_ALLOWED));
    let labels: Vec<&str> = f
        .access
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .filter_map(|(_, n)| n.label())
        .collect();
    assert!(labels.contains(&said.as_str()), "{said} in {labels:?}");
    let mut commands = Vec::new();
    let next =
        f.l.choose_host_option(&f.hosts.list[0], HostOption::Sleep, &mut commands);
    assert!(
        next.is_none() && commands.is_empty(),
        "nothing is asked of the PC"
    );
    // A stock host never lists it.
    let stock = every_state()
        .into_iter()
        .find(|s| s.name == "paired")
        .unwrap()
        .frames();
    assert!(!host_options(&stock.hosts.list[0]).contains(&HostOption::Power));
}

#[test]
fn sleep_both_sits_beside_sleep_pc_and_asks_once_with_cancel_focused() {
    let mut f = every_state()
        .into_iter()
        .find(|s| s.name == "can sleep")
        .unwrap()
        .frames();
    let id = f.hosts.list[0].id;
    let name = f.hosts.list[0].display_name().to_owned();
    // Not offered when this computer has no sleep support or on a TV.
    f.l.power = nightjar_desktop_config::power_types::windows_offers(false);
    assert!(
        !f.l.menu_options(HostMenuPage::Power, &f.hosts.list[0])
            .contains(&HostOption::SleepBoth)
    );
    f.l.power = nightjar_desktop_config::power_types::windows_offers(true);
    f.l.tv = true;
    assert!(
        !f.l.menu_options(HostMenuPage::Power, &f.hosts.list[0])
            .contains(&HostOption::SleepBoth)
    );
    f.l.tv = false;
    // Right after Sleep PC when this computer can sleep and the PC allows sleep.
    let options = f.l.menu_options(HostMenuPage::Power, &f.hosts.list[0]);
    let sleep_pos = options.iter().position(|o| *o == HostOption::Sleep).unwrap();
    assert_eq!(options.get(sleep_pos + 1), Some(&HostOption::SleepBoth));

    // Not offered when the PC forbids sleep.
    let mut locked = every_state()
        .into_iter()
        .find(|s| s.name == "sleep not allowed")
        .unwrap()
        .frames();
    locked.l.power = nightjar_desktop_config::power_types::windows_offers(true);
    assert!(
        !locked
            .l
            .menu_options(HostMenuPage::Power, &locked.hosts.list[0])
            .contains(&HostOption::SleepBoth)
    );

    // Selecting Sleep both emits SleepOffer and opens the confirmation with Cancel focused.
    let mut commands = Vec::new();
    let dialog = f
        .l
        .choose_host_option(&f.hosts.list[0], HostOption::SleepBoth, &mut commands)
        .expect("Sleep both asks once");
    let ask = match commands.as_slice() {
        [Command::SleepOffer { host: h, ask }] if *h == id => *ask,
        _ => panic!("expected one SleepOffer command"),
    };
    f.l.ask(dialog);
    f.settle();
    assert!(shows(&f, "Put both computers to sleep?"));
    assert!(shows(
        &f,
        &trf(
            "This computer will sleep once {} accepts the request.",
            &[&name]
        )
    ));
    assert!(!f.press(Key::Enter).iter().any(|c| matches!(c, Command::Sleep { .. })));
    assert!(f.no_dialog(), "Enter activates Cancel");

    // Reopen, deliver the offer, confirm Cancel keeps focus, then choose Sleep both.
    let mut commands = Vec::new();
    let dialog = f
        .l
        .choose_host_option(&f.hosts.list[0], HostOption::SleepBoth, &mut commands)
        .unwrap();
    let ask2 = match commands.as_slice() {
        [Command::SleepOffer { host: h, ask }] if *h == id => *ask,
        _ => panic!("expected one SleepOffer command"),
    };
    assert_ne!(ask, ask2);
    f.l.ask(dialog);
    f.settle();
    let at = Handed::now();
    // Late offer from the cancelled request is ignored.
    f.l.sleep_answered(
        id,
        ask,
        &name,
        false,
        Ok(SleepStep::Offer {
            token: "stale".into(),
            at,
        }),
    );
    assert!(matches!(
        f.l.dialog,
        Dialog::ConfirmSleep {
            offer: None,
            both: true,
            ..
        }
    ));
    f.l.sleep_answered(
        id,
        ask2,
        &name,
        false,
        Ok(SleepStep::Offer {
            token: "fresh".into(),
            at,
        }),
    );
    f.settle();
    f.press(Key::ArrowRight);
    let commands = f.press(Key::Enter);
    assert!(commands.iter().any(|c| matches!(
        c,
        Command::Sleep {
            host: h,
            ask: a,
            token,
            at: when,
            both: true
        } if *h == id && *a == ask2 && token == "fresh" && *when == at
    )));
    assert!(f.no_dialog());

    // Toast wording reflects whether local sleep actually started.
    f.l.sleep_both_answered(id, ask2, "Studio PC", Ok(SleepStep::Accepted), true);
    assert!(matches!(
        &f.l.toast,
        Some((text, _)) if text == "Putting both computers to sleep"
    ));
    f.l.sleep_both_answered(id, ask2, "Studio PC", Ok(SleepStep::Accepted), false);
    assert!(matches!(
        &f.l.toast,
        Some((text, _)) if text == "Studio PC is going to sleep"
    ));
    f.l.sleep_both_answered(id, ask2, "Studio PC", Err("Refused".into()), false);
    assert!(matches!(
        &f.l.dialog,
        Dialog::Message { title, body } if title == "Could not put Studio PC to sleep" && body == "Refused"
    ));
}

#[test]
#[ignore]
fn sleep_both_screenshots() {
    let dir = std::path::PathBuf::from(
        std::env::var_os("NIGHTJAR_SHOTS").expect("set NIGHTJAR_SHOTS"),
    );
    std::fs::create_dir_all(&dir).expect("create shots dir");
    let mut f = every_state()
        .into_iter()
        .find(|s| s.name == "can sleep")
        .unwrap()
        .frames();
    f.l.power = nightjar_desktop_config::power_types::windows_offers(true);
    f.hosts.list[0].record.alias = Some("Studio PC".into());
    let id = f.hosts.list[0].id;
    f.press(Key::F2);
    f.select_pc_option(HostOption::Power);
    f.settle();
    f.settle();
    f.shoot(&dir, "sleep-both-menu");
    f.l.close_dialog();
    f.l.ask(Dialog::ConfirmSleep {
        host: id,
        ask: 1,
        name: "Studio PC".into(),
        offer: Some(("tok".into(), Handed::now())),
        both: true,
    });
    f.settle();
    f.settle();
    f.shoot(&dir, "sleep-both-confirm");
}

#[test]
fn the_replace_prompt_starts_on_resume_else_cancel_never_on_the_button_that_quits() {
    for (resume, name) in [
        (Some(7), "with something to resume"),
        (None, "with nothing to resume"),
    ] {
        let mut f = Frames::with(
            record("Paired", true, false),
            Reach::Online,
            Some(answer(true, 7)),
            vec![game(7), game(9)],
        );
        f.l.dialog = Dialog::ConfirmQuit {
            host: f.hosts.list[0].id,
            start: Some((9, "Zelda".into())),
            running: "Portal".into(),
            resume,
            named: Some(7),
        };
        f.l.focus_dialog = true;
        f.settle();
        let commands = f.press(Key::Enter);
        assert!(
            !commands
                .iter()
                .any(|c| matches!(c, Command::QuitAndLaunch { .. })),
            "{name}: Enter must not quit"
        );
        assert_eq!(
            commands.iter().any(|c| matches!(
                c,
                Command::Launch {
                    app: 7,
                    resume: true,
                    ..
                }
            )),
            resume.is_some(),
            "{name}: Enter resumes, or cancels when there is nothing to resume"
        );
        assert!(f.no_dialog(), "{name}");
    }
}

/// What an automatic start goes through (`open_play`): the PC's own report asks, whatever else is known.
#[test]
fn starting_over_a_game_the_pc_reports_asks_first() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?><root status_code="200"><hostname>PC</hostname><uniqueid>uid</uniqueid><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>1</PairStatus><currentgame>7</currentgame><state>SUNSHINE_SERVER_BUSY</state><Permission>1</Permission></root>"#;
    let info = nightjar_policy::http::ServerInfo::parse(xml, 47989).expect("the answer parses");
    let mut f = Frames::with(
        record("Paired", true, false),
        Reach::Online,
        Some(info),
        vec![game(9)],
    );
    assert!(
        f.hosts.list[0].native.session.is_none(),
        "no session was read"
    );
    let mut commands = Vec::new();
    let asked = f.l.start_app(&f.hosts.list[0], &game(9), &mut commands);
    assert!(
        matches!(asked, Some(Dialog::ConfirmQuit { .. })),
        "the running game is not in the list either"
    );
    assert!(commands.is_empty());
}

#[test]
fn a_pc_that_confirms_replacement_starts_without_the_client_prompt() {
    let info = |extension: &str| {
        let xml = format!(
            r#"<?xml version="1.0" encoding="utf-8"?><root status_code="200"><hostname>PC</hostname><uniqueid>uid</uniqueid><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>1</PairStatus><currentgame>7</currentgame><state>SUNSHINE_SERVER_BUSY</state><Permission>{}</Permission>{extension}</root>"#,
            nightjar_policy::http::PERMISSION_LIST | nightjar_policy::http::PERMISSION_LAUNCH,
        );
        nightjar_policy::http::ServerInfo::parse(&xml, 47989).expect("the answer parses")
    };
    for (extension, confirms) in [
        ("", false),
        ("<RustHostVersion>3.0.0</RustHostVersion>", true),
    ] {
        let mut f = Frames::with(
            record("Paired", true, false),
            Reach::Online,
            Some(info(extension)),
            vec![game(7), game(9)],
        );
        assert_eq!(f.hosts.list[0].confirms_replacement(), confirms);
        let id = f.hosts.list[0].id;
        f.l.go(Screen::Apps(id));
        f.settle();
        // The running game has focus first; the next poster is the other game.
        f.press(Key::ArrowRight);
        let commands = f.press(Key::Enter);
        let launched = commands.iter().any(|c| {
            matches!(
                c,
                Command::Launch {
                    app: 9,
                    resume: false,
                    ..
                }
            )
        });
        assert_eq!(launched, confirms, "{extension}");
        assert_eq!(
            matches!(f.l.dialog, Dialog::ConfirmQuit { .. }),
            !confirms,
            "{extension}"
        );
    }
}

/// With a controller and no keyboard from the system, Add PC and Rename get keys on screen that
/// type into the field, the focus on them; with a mouse they don't.
#[test]
fn a_controller_alone_can_type_in_add_pc_and_rename() {
    let mut f = Frames::new(record("Den", true, false), Reach::Online);
    let host = f.hosts.list[0].id;
    f.l.screen_keyboard = false;
    f.l.input_source = crate::input_source::InputSource::Pad(crate::glyphs::Style::Xbox);
    f.l.ask(Dialog::AddHost {
        text: String::new(),
        error: None,
    });
    f.settle();
    assert!(shows(&f, "q") && shows(&f, "Space"), "{:?}", f.drawn);
    // A on the focused first key types it.
    f.press(Key::Enter);
    for key in [".", "2"] {
        let at = f
            .placed
            .iter()
            .find(|(t, ..)| t == key)
            .map(|p| p.1.center())
            .unwrap_or_else(|| panic!("{key}: {:?}", f.drawn));
        f.click_at(at, egui::PointerButton::Primary);
    }
    assert!(
        matches!(&f.l.dialog, Dialog::AddHost { text, .. } if text == "1.2"),
        "typed"
    );
    f.l.ask(Dialog::Rename {
        host,
        text: String::new(),
    });
    f.settle();
    let at = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Aa")
        .map(|p| p.1.center())
        .expect("Shift");
    f.click_at(at, egui::PointerButton::Primary);
    let at = f
        .placed
        .iter()
        .find(|(t, ..)| t == "D")
        .map(|p| p.1.center())
        .expect("a capital once Shift is down");
    f.click_at(at, egui::PointerButton::Primary);
    let at = f
        .placed
        .iter()
        .find(|(t, ..)| t == "e")
        .map(|p| p.1.center())
        .expect("Shift holds for one letter");
    f.click_at(at, egui::PointerButton::Primary);
    assert!(matches!(&f.l.dialog, Dialog::Rename { text, .. } if text == "De"));
    // A mouse in the hand: the field alone.
    f.l.input_source = crate::input_source::InputSource::None;
    f.l.ask(Dialog::AddHost {
        text: String::new(),
        error: None,
    });
    f.settle();
    assert!(!shows(&f, "Space"), "{:?}", f.drawn);
}

/// Quitting a game loses unsaved progress, so its questions start on Cancel: A twice (the
/// action, then A again) leaves the game running.
#[test]
fn quit_game_questions_open_with_focus_on_cancel() {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    let host = f.hosts.list[0].id;
    for dialog in [
        Dialog::ConfirmClose {
            host,
            name: "Racing Game".into(),
        },
        Dialog::ConfirmQuit {
            host,
            start: None,
            running: "Racing Game".into(),
            resume: None,
            named: None,
        },
        Dialog::ConfirmQuit {
            host,
            start: Some((8, "Hades".into())),
            running: "Racing Game".into(),
            resume: None,
            named: None,
        },
    ] {
        f.l.ask(dialog);
        f.settle();
        assert!(shows(&f, "Quit game"), "{:?}", f.drawn);
        assert!(
            !shows(&f, "Quit app"),
            "one name for the action: {:?}",
            f.drawn
        );
        let commands = f.press(Key::Enter);
        assert!(
            !commands.iter().any(|c| matches!(
                c,
                Command::CloseGame(_) | Command::QuitApp { .. } | Command::QuitAndLaunch { .. }
            )),
            "Cancel has focus"
        );
        assert!(f.no_dialog(), "Enter on the focused Cancel");
    }
}

#[test]
fn removing_a_pc_asks_first() {
    let mut f = Frames::new(record("Paired", true, false), Reach::Online);
    let open_remove = |f: &mut Frames, round: &str| {
        f.press(Key::F2);
        f.select_pc_option(HostOption::Manage);
        let commands = f.select_pc_option(HostOption::Remove);
        assert!(
            matches!(f.l.dialog, Dialog::ConfirmRemove { .. }),
            "{round}: the confirmation opens"
        );
        assert!(
            !removes(&commands),
            "{round}: choosing Remove does not remove"
        );
    };
    // Cancel has focus: Enter and Escape both leave the PC alone.
    open_remove(&mut f, "enter");
    let commands = f.press(Key::Enter);
    assert!(f.no_dialog());
    assert!(!removes(&commands));
    assert!(f.l.focused_key.is_some(), "Cancel keeps the card's focus");
    assert!(
        f.ctx.memory(|m| m.focused()).is_some(),
        "and the card has it again"
    );
    open_remove(&mut f, "escape");
    let commands = f.press(Key::Escape);
    assert!(f.no_dialog());
    assert!(!removes(&commands));
    assert!(f.l.focused_key.is_some());
    // Only the Remove button does it.
    open_remove(&mut f, "confirm");
    f.press(Key::ArrowRight);
    let commands = f.frame(tap_key(Key::Enter).to_vec());
    assert!(removes(&commands));
    assert!(f.l.focused_key.is_none(), "the card goes with the PC");
}

#[test]
fn hidden_library_does_not_open_home_but_a_live_game_can_resume() {
    let mut f = home_with_games(2);
    f.hosts.list[0].info = Some(files::tests::native_answer());
    assert!(console::opens_on_home(true, &f.l.library_sources(&f.hosts)));
    f.l.hidden_devices.insert("Desk".into());
    assert!(!console::opens_on_home(
        true,
        &f.l.library_sources(&f.hosts)
    ));
    let native = &mut f.hosts.list[0].native;
    native.library_live = true;
    Arc::make_mut(native.library.as_mut().unwrap()).games[0].running = true;
    let sources = f.l.library_sources(&f.hosts);
    assert_eq!(console::continue_playing(&sources).len(), 1);
    assert!(console::merge_library(&sources).is_empty());
}

#[test]
fn hidden_device_with_only_a_running_uuid_still_supplies_resume() {
    let mut info = answer(true, 0);
    info.current_game_uuid = Some("game".into());
    let mut f = Frames::with(record("PC", true, false), Reach::Online, Some(info), vec![]);
    f.l.hidden_devices.insert("PC".into());
    let sources = f.l.library_sources(&f.hosts);
    assert_eq!(sources.len(), 1);
    assert!(sources[0].resume_only);
}

#[test]
fn hide_device_preserves_discovery_when_hidden_and_revealed() {
    let mut f = Frames::new(record("Desk", false, false), Reach::Online);
    f.size = vec2(1920.0, 1080.0);
    f.l.identity_ready = true;
    f.hosts.discovering = true;
    f.hosts.list[0].record.manual = false;
    for (offset, name) in [(1, "Office"), (2, "Laptop")] {
        let mut pc = Host::new(f.hosts.list[0].id + offset, record(name, false, false));
        pc.record.address = format!("192.0.2.{offset}");
        pc.record.manual = false;
        pc.reach = Reach::Online;
        f.hosts.list.push(pc);
    }
    f.settle();
    f.l.saved_device_visibility(["Laptop".into()].into());
    for reveal in [false, true, false] {
        f.settle();
        let sees = |text: &str| f.drawn.iter().any(|s| s.contains(text));
        assert!(sees("Choose your PC") && sees("192.0.2.7"), "{:?}", f.drawn);
        assert!(sees("Office") && sees("192.0.2.1"));
        assert_eq!(sees("Laptop"), reveal);
        assert_eq!(sees("192.0.2.2"), reveal);
        assert_eq!(sees("Hidden ·"), reveal);
        assert!(sees(if reveal { "Show fewer" } else { "Show hidden" }));
        f.press(Key::Enter);
    }
}

#[test]
fn hide_device_keeps_the_last_pc_reachable_and_follows_its_key() {
    for paired in [true, false] {
        let mut pc = record("Laptop", paired, false);
        pc.manual = paired;
        let mut f = Frames::new(pc, Reach::Online);
        f.press(Key::F2);
        f.select_pc_option(HostOption::Manage);
        let commands = f.select_pc_option(HostOption::HideDevice);
        assert!(
            commands.iter().any(
                |c| matches!(c, Command::SetDeviceHidden {key, hidden: true} if key == "Laptop")
            )
        );
        f.l.saved_device_visibility(["Laptop".into()].into());
        f.hosts.list[0].record.name = "Renamed".into();
        f.hosts.list[0].record.address = "192.0.2.21".into();
        f.settle();
        assert_eq!(f.l.hidden_count(&f.hosts), 1);
        assert!(f.l.library_sources(&f.hosts).is_empty());
        assert!(!f.drawn.iter().any(|s| s.contains("Renamed")));
        assert!(
            f.drawn.iter().any(|s| s.contains("Show hidden")),
            "{:?}",
            f.drawn
        );
        f.press(Key::Enter);
        f.settle();
        assert!(f.l.show_hidden_devices, "{:?}", f.l.focused_key);
        assert!(f.l.library_sources(&f.hosts).is_empty());
        assert!(f.drawn.iter().any(|s| s.contains("Renamed")));
        assert_eq!(f.hosts.list[0].record.server_certificate.is_some(), paired);
        f.press(Key::ArrowDown);
        f.press(Key::F2);
        f.select_pc_option(HostOption::Manage);
        let commands = f.select_pc_option(HostOption::UnhideDevice);
        assert!(commands.iter().any(
            |c| matches!(c, Command::SetDeviceHidden {key, hidden: false} if key == "Laptop")
        ));
        f.l.saved_device_visibility(Default::default());
        f.settle();
        assert_eq!(f.l.library_sources(&f.hosts).len(), 1);
        assert!(!f.l.show_hidden_devices);
    }
}

#[test]
fn rename_keeps_the_name_on_this_device() {
    let mut f = Frames::new(record("Gaming PC", true, false), Reach::Online);
    f.press(Key::F2);
    f.select_pc_option(HostOption::Manage);
    f.select_pc_option(HostOption::Rename);
    let Dialog::Rename { text, .. } = &mut f.l.dialog else {
        panic!("the rename dialog")
    };
    assert_eq!(text, "Gaming PC", "prefilled with the name shown");
    *text = "  Living room  ".into();
    let commands = f.press(Key::Enter);
    let alias = commands.iter().find_map(|c| match c {
        Command::Rename { alias, .. } => Some(alias.clone()),
        _ => None,
    });
    assert_eq!(alias.as_deref(), Some("  Living room  "));
    let id = f.hosts.list[0].id;
    assert!(f.hosts.rename(id, "  Living room  "));
    assert_eq!(f.hosts.list[0].display_name(), "Living room");
    assert!(f.hosts.rename(id, ""));
    assert_eq!(
        f.hosts.list[0].display_name(),
        "Gaming PC",
        "empty brings the PC's own name back"
    );
    assert!(f.hosts.rename(id, "Gaming PC"));
    assert_eq!(
        f.hosts.list[0].record.alias, None,
        "the PC's own name is not stored as an alias"
    );
}

#[test]
fn a_pc_that_never_reported_a_name_starts_the_rename_empty() {
    let mut unnamed = record("x", true, false);
    unnamed.name = String::new();
    let mut f = Frames::new(unnamed, Reach::Online);
    let id = f.hosts.list[0].id;
    assert_eq!(
        f.hosts.list[0].display_name(),
        "192.0.2.7",
        "the card falls back to the address"
    );
    f.press(Key::F2);
    f.select_pc_option(HostOption::Manage);
    f.select_pc_option(HostOption::Rename);
    let Dialog::Rename { text, .. } = &f.l.dialog else {
        panic!("the rename dialog")
    };
    assert_eq!(text, "", "the address is not offered as a name");
    // Saving the address back, or nothing, leaves no alias.
    assert!(f.hosts.rename(id, "192.0.2.7"));
    assert_eq!(f.hosts.list[0].record.alias, None);
    assert!(f.hosts.rename(id, ""));
    assert_eq!(f.hosts.list[0].record.alias, None);
}

/// The bar is the same on every page: the destinations beside the brand, then Search, the PC and the tools
/// at the right edge, each one stop for Tab, in the order they are read.
#[test]
fn tab_walks_the_same_bar_on_every_page() {
    let bar = [
        Id::unique(("nav", "Games")),
        Id::unique(("nav", "PCs")),
        Id::unique(("nav", "Settings")),
        Id::unique("top-search-button"),
        Id::unique("top-pc"),
        Id::unique(("nav", "Help")),
        Id::unique("top-power"),
    ];
    for screen in [Screen::Hosts, Screen::Home] {
        let mut f = Frames::new(record("Paired", true, false), Reach::Online);
        f.l.go(screen);
        f.settle();
        let stops = header_stops(&mut f);
        assert_eq!(
            stops,
            bar.map(|id| f.ctx.read_response(id).expect("in the bar").rect),
            "{screen:?}: one stop per tool, in reading order"
        );
        assert!(
            stops.windows(2).all(|w| w[0].right() <= w[1].left()),
            "{screen:?}: {stops:?}"
        );
        assert!(
            stops[2].right() < 640.0,
            "the destinations sit at the left: {stops:?}"
        );
        assert!(
            1280.0 - stops[6].right() < 80.0,
            "Power is at the right edge: {stops:?}"
        );
        assert!(stops.iter().all(|r| r.height() >= 48.0), "{stops:?}");
    }
}

/// The page shown marks its destination in the top bar, below the top level too: a PC's library
/// marks PCs, a Settings page Settings.
#[test]
fn the_top_bar_marks_the_destination_of_the_page_shown() {
    assert_eq!(Screen::Apps(1).destination(), Screen::Hosts);
    assert_eq!(Screen::HostDetails(1).destination(), Screen::Hosts);
    assert_eq!(Screen::AppSettings(1).destination(), Screen::Hosts);
    assert_eq!(Screen::Game { host: 1, app: 2 }.destination(), Screen::Home);
    assert_eq!(Screen::AllGames.destination(), Screen::Home);
    assert_eq!(Screen::Profiles.destination(), Screen::Settings);
    for screen in [Screen::Home, Screen::Hosts, Screen::Settings, Screen::Help] {
        assert_eq!(screen.destination(), screen, "a destination marks itself");
    }
    // Drawn: the marked destination is filled, the others are not.
    let mut f = Frames::new(record("Desk", true, true), Reach::Online);
    let id = f.hosts.list[0].id;
    f.l.open(Screen::HostDetails(id));
    f.settle();
    let tab = |f: &Frames, name: &str| {
        f.placed
            .iter()
            .find(|(t, r, _)| t == name && r.center().y < 60.0)
            .map(|p| p.1)
            .expect(name)
    };
    let pcs = tab(&f, "PCs");
    let settings = tab(&f, "Settings");
    let filled = |f: &Frames, at: Rect| {
        meshes_holding(&f.shapes, shade::TINT_SELECTED_FILL.get())
            .iter()
            .any(|r| r.contains_rect(at))
    };
    assert!(filled(&f, pcs), "PCs is marked on a PC's page");
    assert!(!filled(&f, settings), "Settings is not");
}

/// An install from before the setup card that never saved its settings keeps leaving the stream with
/// Start+Select+LB+RB, the default it had. A saved choice stays, and a new install starts with Off.
#[test]
fn an_old_install_without_saved_settings_keeps_its_exit_shortcut() {
    use crate::config::GamepadQuitCombo as Quit;
    let mut l = launcher(true, true);
    assert_eq!(l.settings.gamepad_quit_combo, Quit::Off);
    assert!(l.paired_before_setup_card(true), "to be saved");
    assert_eq!(l.settings.gamepad_quit_combo, Quit::StartSelectLbRb);
    // Turned off afterwards, it stays off.
    l.settings.gamepad_quit_combo = Quit::Off;
    assert!(!l.paired_before_setup_card(true));
    assert_eq!(l.settings.gamepad_quit_combo, Quit::Off);

    for saved in [Quit::Off, Quit::LbRbAB] {
        let mut l = launcher(true, true);
        l.settings.gamepad_quit_combo = saved;
        assert!(l.paired_before_setup_card(false));
        assert_eq!(l.settings.gamepad_quit_combo, saved);
    }
    let mut l = launcher(true, true);
    assert!(l.offer_setup_card(5, 1));
    assert_eq!(l.settings.gamepad_quit_combo, Quit::Off);
}

/// The first pairing on an install offers Home's setup card for that PC; a later pairing, or an
/// install that offered it before, does not. A PC whose last answer predates the pairing counts.
#[test]
fn the_first_pairing_offers_the_setup_card_once() {
    let mut l = launcher(true, true);
    assert!(
        l.offer_setup_card(5, 2),
        "a second paired PC is no first pairing, but a pairing seen, to be saved"
    );
    assert!(l.settings.setup_card_seen && l.settings.setup_card_host.is_none());
    assert!(!l.offer_setup_card(6, 1), "and no later pairing offers it");
    assert_eq!(l.settings.setup_card_host, None);
    // An install from before the card starts with its PC paired: pairing it again offers nothing.
    let mut l = launcher(true, true);
    assert!(l.paired_before_setup_card(false), "to be saved");
    assert!(!l.paired_before_setup_card(false));
    assert!(!l.offer_setup_card(5, 1) && l.settings.setup_card_host.is_none());
    let mut l = launcher(true, true);
    assert!(
        l.offer_setup_card(5, 1),
        "the first pairing offers it, to be saved"
    );
    assert_eq!(
        (l.settings.setup_card_host, l.settings.setup_card_seen),
        (Some(5), true)
    );
    l.settings.setup_card_host = None;
    assert!(
        !l.offer_setup_card(6, 1),
        "offered once on an install, even after every PC is unpaired"
    );
    assert_eq!(l.settings.setup_card_host, None);
    // The PC's last answer still says unpaired when the pairing lands: it counts all the same.
    let f = Frames::with(
        record("Desk", true, true),
        Reach::Online,
        Some(answer(false, 0)),
        Vec::new(),
    );
    let id = f.hosts.list[0].id;
    assert!(!f.hosts.list[0].paired());
    assert_eq!(f.hosts.paired_with(id), 1);
}

#[test]
fn multiple_copies_on_same_or_other_pc_get_distinct_click_targets_and_labels() {
    use rubylight_native_api::library::{Artwork, Game, Library, Store};
    let lib_game = |app_id: u32, title: &str, store: (&str, &str)| Game {
        install_id: format!("install-{app_id}"),
        app_id,
        title: title.into(),
        game_id: Some("steam:same-game".into()),
        store: Some(Store {
            source: store.0.into(),
            id: "same".into(),
            name: store.1.into(),
        }),
        installed: Some(true),
        running: false,
        artwork: Artwork {
            cover: None,
            hero: None,
            version: String::new(),
        },
        last_played: None,
        playtime_minutes: None,
        collections: Vec::new(),
        update: None,
    };
    let mut f = home_with_games(1);
    let mut hosts = Hosts::without_discovery(
        vec![record("Desk", true, false), record("Den", true, false)],
        Arc::new(|| {}),
    );
    for host in &mut hosts.list {
        host.reach = Reach::Online;
        host.info = f.hosts.list[0].info.clone();
    }
    hosts.list[0].native.library = Some(std::sync::Arc::new(Library {
        revision: "r1".into(),
        games: vec![
            lib_game(100, "Game A", ("steam", "Steam")),
            lib_game(101, "Game A (Epic)", ("epic", "Epic Games")),
        ],
    }));
    hosts.list[1].native.library = Some(std::sync::Arc::new(Library {
        revision: "r2".into(),
        games: vec![
            lib_game(201, "Game A", ("steam", "Steam")),
            lib_game(202, "Game A (GOG)", ("gog", "GOG")),
        ],
    }));
    f.hosts = hosts;
    // Every copy is in the window, to be clicked.
    f.size = vec2(1280.0, 1400.0);
    let pc0 = f.hosts.list[0].id;
    let pc1 = f.hosts.list[1].id;
    f.l.go(Screen::Game {
        host: pc0,
        app: 100,
    });
    f.settle();
    assert!(shows(&f, "Another copy"), "{:?}", f.drawn);
    assert!(shows(&f, "Epic Games"), "{:?}", f.drawn);
    assert!(!shows(&f, "Also on Desk"), "{:?}", f.drawn);

    // Clicking the first copy on Den and then the second copy on Den must open their own app ids cleanly.
    let targets: Vec<_> = f
        .placed
        .iter()
        .filter(|(t, ..)| t == "Den")
        .map(|p| p.1.center())
        .collect();
    assert_eq!(
        targets.len(),
        2,
        "two separate Den copy rows: {:?}",
        f.drawn
    );
    assert_ne!(
        Id::unique(("game-row", format!("copy:{pc1}:201"))),
        Id::unique(("game-row", format!("copy:{pc1}:202")))
    );
    f.click_at(targets[0], egui::PointerButton::Primary);
    assert_eq!(
        f.l.screen,
        Screen::Game {
            host: pc1,
            app: 201
        }
    );
    f.l.go(Screen::Game {
        host: pc0,
        app: 100,
    });
    f.settle();
    let targets: Vec<_> = f
        .placed
        .iter()
        .filter(|(t, ..)| t == "Den")
        .map(|p| p.1.center())
        .collect();
    f.click_at(targets[1], egui::PointerButton::Primary);
    assert_eq!(
        f.l.screen,
        Screen::Game {
            host: pc1,
            app: 202
        }
    );
}

/// The page of the second of two games whose PC's app list is here, in a window of `size`.
fn listed_game_page(size: Vec2) -> (Frames, u64, Screen) {
    let mut f = home_with_games(2);
    f.size = size;
    let pc = f.hosts.list[0].id;
    let page = Screen::Game {
        host: pc,
        app: 1001,
    };
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(
        (0..2)
            .map(|n| nightjar_policy::http::App {
                name: format!("Game {n:02}"),
                uuid: format!("install-{n}"),
                ..game(1000 + n)
            })
            .collect(),
    ));
    f.l.go(page);
    f.settle();
    assert!(!shows(&f, "Controller"));
    click_text(&mut f, "Stream settings");
    f.settle();
    assert!(shows(&f, "Controller"), "{:?}", f.drawn);
    (f, pc, page)
}

/// The Controller row of a game's page opens that game's settings at their Controller section, on a wide
/// window and on a phone, where it goes past the list of sections. One Back returns to the row: with the
/// focus on Play another press would start the game.
#[test]
fn a_games_page_opens_that_games_controller_settings() {
    for (size, pointer) in [
        (vec2(1280.0, 1600.0), true),
        (vec2(1280.0, 1600.0), false),
        (vec2(390.0, 1600.0), true),
        (vec2(390.0, 1600.0), false),
    ] {
        let (mut f, pc, page) = listed_game_page(size);
        if pointer {
            click_text(&mut f, "Controller");
        } else {
            f.l.restore_key = Some("controller-editor".into());
            f.settle();
            f.press(Key::Enter);
        }
        f.settle();
        assert_eq!(f.l.screen, Screen::AppSettings(pc), "{size:?}");
        assert_eq!(
            f.l.editing_app.as_ref().map(|app| app.uuid.as_str()),
            Some("install-1")
        );
        assert_eq!(f.l.settings_view.section, "Controller");
        assert!(
            shows(&f, "Stick dead zone"),
            "{size:?}: its rows show: {:?}",
            f.drawn
        );
        f.press(Key::Escape);
        assert_eq!(f.l.screen, page, "{size:?}: one Back");
        assert_eq!(f.l.focused_key.as_deref(), Some("controller-editor"));
        let commands = f.press(Key::Enter);
        assert!(!commands.iter().any(|c| matches!(c, Command::Launch { .. })));
        assert_eq!(f.l.screen, Screen::AppSettings(pc), "the row again");
    }
}

/// Stream settings go the same way back, from the list of sections on a phone, also after another
/// game's Controller section was open.
#[test]
fn back_from_a_games_stream_settings_returns_to_their_row() {
    for size in [vec2(1280.0, 1600.0), vec2(390.0, 1600.0)] {
        let (mut f, pc, page) = listed_game_page(size);
        click_text(&mut f, "Controller");
        f.settle();
        f.press(Key::Escape);
        f.l.restore_key = Some("play".into());
        f.settle();
        let row = last_text_at(&f, "Game settings");
        let commands = f.click_at(row, egui::PointerButton::Primary);
        let app = commands
            .into_iter()
            .find_map(|c| match c {
                Command::AppSettings { app, .. } => Some(app),
                _ => None,
            })
            .expect("the row asks for the game's settings");
        f.l.open_app_settings(pc, &f.hosts.list[0], app);
        f.settle();
        assert_eq!(f.l.settings_view.page_open, size.x > 500.0, "{size:?}");
        f.press(Key::Escape);
        assert_eq!(f.l.screen, page);
        assert_eq!(f.l.focused_key.as_deref(), Some("settings"), "{size:?}");
    }
}

/// Leaving a linked section closes it: on a phone the main settings then open on their list.
#[test]
fn the_main_settings_open_on_their_list_after_a_games_controller_settings() {
    let (mut f, pc, page) = listed_game_page(vec2(390.0, 844.0));
    // The expanded controller row sits below the artwork and game details.
    f.scroll_to_end();
    f.settle();
    let row = last_text_at(&f, "Controller");
    assert!((0.0..f.size.y).contains(&row.y), "{row:?}");
    f.click_at(row, egui::PointerButton::Primary);
    f.settle();
    assert_eq!(f.l.screen, Screen::AppSettings(pc));
    f.press(Key::Escape);
    assert_eq!(f.l.screen, page);
    f.l.go(Screen::Settings);
    f.settle();
    assert!(!f.l.settings_view.page_open);
}

/// The page opens at its top, whatever the window's height, and its way back is there and names the game.
#[test]
fn a_games_controller_settings_open_at_the_top_with_the_way_back_to_the_game() {
    for size in [
        vec2(1210.0, 834.0),
        vec2(1280.0, 800.0),
        vec2(1280.0, 720.0),
        vec2(700.0, 700.0),
        vec2(390.0, 700.0),
    ] {
        let (mut f, _, page) = listed_game_page(size);
        f.l.restore_key = Some("controller-editor".into());
        f.settle();
        f.press(Key::Enter);
        for _ in 0..30 {
            f.frame(Vec::new());
        }
        assert_eq!(f.l.page_scrolled, 0.0, "{size:?}");
        let back = back_rect(&f).unwrap_or_else(|| panic!("{size:?}: a way back"));
        assert!(back.top() >= 0.0 && back.bottom() < size.y, "{size:?}");
        if size.x > 500.0 {
            let words = f
                .placed
                .iter()
                .find(|(_, r, _)| back.contains(r.center()))
                .map(|(t, ..)| t.as_str());
            assert_eq!(words, Some("Game 01"), "{size:?}");
        }
        assert!(
            f.ctx.memory(|m| m.focused()).is_some(),
            "{size:?}: a controller has somewhere to start"
        );
        f.click_at(back.center(), egui::PointerButton::Primary);
        f.settle();
        assert_eq!(f.l.screen, page, "{size:?}");
    }
}

/// Leaving a stream for Controller settings opens them, though a game's settings showed since the main
/// ones were on another section.
#[test]
fn a_link_to_a_section_of_the_main_settings_holds_after_a_games() {
    let (mut f, _, page) = listed_game_page(vec2(1280.0, 1600.0));
    f.l.open_settings_section("Audio");
    f.settle();
    f.l.go(page);
    f.settle();
    click_text(&mut f, "Controller");
    f.settle();
    f.press(Key::Escape);
    f.l.open_settings_section("Controller");
    f.settle();
    assert_eq!(f.l.screen, Screen::Settings);
    assert_eq!(f.l.settings_view.section, "Controller");
}

/// While the PC's app list does not identify the game its Controller row is off, as Stream settings is:
/// the main settings would change every game.
#[test]
fn an_unknown_games_controller_row_opens_nothing() {
    let (mut f, _, page) = listed_game_page(vec2(1280.0, 1600.0));
    f.hosts.list[0].apps = Apps::NotLoaded;
    f.settle();
    for row in ["Controller", "Game settings"] {
        let at = last_text_at(&f, row);
        let commands = f.click_at(at, egui::PointerButton::Primary);
        f.settle();
        let opens = |c: &Command| matches!(c, Command::AppSettings { .. });
        assert!(!commands.iter().any(opens), "{row}");
        assert_eq!(f.l.screen, page, "{row}");
    }
}

/// The row's line says whose controller settings the game plays with; what is no controller setting
/// does not count.
#[test]
fn a_games_controller_row_says_whose_settings_apply() {
    use crate::config::{Overrides, Settings};
    let set = |key: &str| {
        let mut values = Overrides::default();
        values.capture(&Settings::default(), &[key]);
        values
    };
    let remapped = || {
        let mut maps = crate::controller_layers::ScopeMaps::new();
        maps.entry("pad".into()).or_default().set_button(
            0,
            Some(nightjar_policy::controller::map_layers::Target::To(0)),
        );
        maps
    };
    let mut f = home_with_games(1);
    f.size = vec2(1280.0, 1600.0);
    let pc = f.hosts.list[0].id;
    f.l.go(Screen::Game {
        host: pc,
        app: 1000,
    });
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(vec![nightjar_policy::http::App {
        name: "Game 00".into(),
        uuid: "install-0".into(),
        ..game(1000)
    }]));
    f.settle();
    click_text(&mut f, "Stream settings");
    let says = |f: &mut Frames, line: &str| {
        f.settle();
        // The whole line. The Game settings row goes on after it.
        assert!(shows(f, line), "{line}: {:?}", f.drawn);
    };
    says(&mut f, "Use default");
    let profile = f.l.profiles.create("Couch", set("deadzone")).unwrap();
    f.l.profiles.active = Some(profile);
    says(&mut f, "From profile Couch");
    f.l.profiles.active = None;
    f.hosts.list[0].record.settings = Some(set("fps"));
    says(&mut f, "Use default");
    f.hosts.list[0].record.settings = Some(set("deadzone"));
    says(&mut f, "Uses settings for this PC");
    f.hosts.list[0].record.settings = None;
    f.hosts.list[0].record.save_pc_maps(remapped());
    says(&mut f, "Uses settings for this PC");
    let record = &mut f.hosts.list[0].record;
    record.save_app_settings("install-0", 1000, set("fps"));
    says(&mut f, "Uses settings for this PC");
    let record = &mut f.hosts.list[0].record;
    record.save_app_settings("install-0", 1000, set("deadzone"));
    says(&mut f, "Custom for this game");
    let record = &mut f.hosts.list[0].record;
    record.save_app_settings("install-0", 1000, Overrides::default());
    record.save_game_maps("install-0", 1000, remapped());
    says(&mut f, "Custom for this game");
}

#[test]
fn top_bar_power_button_opens_confirm_exit_across_desktop_screens_and_hides_on_ios_and_tv() {
    let power_rect = |f: &Frames| f.ctx.read_response(Id::unique("top-power")).map(|r| r.rect);

    // Home, PCs, and Settings all offer the 48×48 touch-sized power capsule opening ConfirmExit.
    for screen in [Screen::Home, Screen::Hosts, Screen::Settings] {
        let mut f = Frames::new(record("Paired", true, false), Reach::Online);
        f.l.go(screen);
        f.settle();
        let rect = power_rect(&f).unwrap_or_else(|| panic!("{screen:?}: power button is drawn"));
        assert!(
            rect.width() >= 48.0 && rect.height() >= 48.0,
            "{screen:?}: touch target {rect:?}"
        );
        let commands = f.click_at(rect.center(), egui::PointerButton::Primary);
        assert!(
            commands.is_empty(),
            "{screen:?}: tapping power asks before quitting"
        );
        assert!(
            matches!(f.l.dialog, Dialog::ConfirmExit),
            "{screen:?}: opens ConfirmExit"
        );
        assert!(
            shows(&f, "Close Nightjar?") && shows(&f, "Close Nightjar"),
            "{:?}",
            f.drawn
        );
        // Confirming Close Nightjar emits Command::Quit.
        let quit = f.press(Key::Enter);
        assert!(
            quit.iter().any(|c| matches!(c, Command::Quit)),
            "{screen:?}: confirms quit"
        );
    }

    // First-run PCs screen also keeps the power button reachable.
    let mut f = first_run_frames(Vec::new());
    f.l.go(Screen::Hosts);
    f.settle();
    let rect = power_rect(&f).expect("first-run PCs power button");
    f.click_at(rect.center(), egui::PointerButton::Primary);
    assert!(matches!(f.l.dialog, Dialog::ConfirmExit));

    // Keyboard/gamepad activation opens ConfirmExit and Escape restores focus to top-power.
    let mut f = Frames::new(record("Paired", true, false), Reach::Online);
    f.l.go(Screen::Home);
    f.settle();
    f.ctx
        .memory_mut(|m| m.request_focus(Id::unique("top-power")));
    f.settle();
    assert_eq!(f.ctx.memory(|m| m.focused()), Some(Id::unique("top-power")));
    f.press(Key::Enter);
    assert!(matches!(f.l.dialog, Dialog::ConfirmExit));
    f.press(Key::Escape);
    assert!(f.no_dialog());
    assert_eq!(f.ctx.memory(|m| m.focused()), Some(Id::unique("top-power")));

    // Narrow 150%-zoom window in German keeps the power button separated from the PC capsule.
    let mut f = Frames::new(
        record("Wohnzimmer-PC mit Radeon RX 7900 XT 20GB", true, false),
        Reach::Online,
    );
    fit_150(&mut f);
    f.l.go(Screen::Home);
    f.settle();
    assert_fits(&f, "Home at 150% with power button", false);
    let power = power_rect(&f).expect("power button at 150%");
    let pc = f
        .ctx
        .read_response(Id::unique("top-pc"))
        .expect("pc capsule at 150%")
        .rect;
    assert!(
        pc.right() < power.left(),
        "PC capsule {pc:?} clears power button {power:?}"
    );

    // Hidden on iOS and TV, where quitting via a top-bar button is not platform convention.
    for (ios, tv) in [(true, false), (false, true)] {
        let mut f = Frames::new(record("Paired", true, false), Reach::Online);
        f.l.ios = ios;
        f.l.tv = tv;
        f.l.go(Screen::Home);
        f.settle();
        assert!(
            power_rect(&f).is_none(),
            "ios={ios} tv={tv}: power button stays hidden"
        );
    }
}
