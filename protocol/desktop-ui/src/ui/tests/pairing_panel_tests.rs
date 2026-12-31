//! Guided pairing on the selected PC, cancellation, recovery and arrival on its library.

use super::*;

const WHERE: &str = "No message? Open the streaming app’s web page there and select PIN.";
const DEVICES: &str = "No message? Open the streaming app there and select Devices.";
const ENTER_PIN: &str =
    "On the PC, a message about this device has appeared. Click it and enter the PIN above.";
const WHY: &str = crate::hosts::PAIR_OTP_PIN_WRONG;

/// The panel waiting for the PC with `pin` to type there, past its fade-in.
fn pairing(pin: &str) -> Frames {
    let mut f = Frames::new(record("Studio", false, false), Reach::Online);
    let id = f.hosts.list[0].id;
    f.l.ask(Dialog::Pairing {
        host: id,
        pin: pin.into(),
    });
    for _ in 0..4 {
        f.settle();
    }
    f
}

fn with_guide(version: &str) -> nightjar_policy::http::ServerInfo {
    let mut info = answer(false, 0);
    info.capabilities = nightjar_policy::http::HostCapabilities::from_server_info_xml(
        &format!(r#"<root status_code="200"><PairStatus>0</PairStatus><Permission>0</Permission><PairingGuide>{version}</PairingGuide></root>"#)
    ).unwrap();
    info
}

#[test]
fn devices_requires_this_pcs_explicit_pre_pairing_guide_and_a_displayed_pin() {
    let mut f = pairing("4071");
    f.ctx.enable_accesskit();
    for (info, guided) in [
        (None, false),
        (Some(answer(false, 0)), false),
        (Some(with_guide("0")), false),
        (Some(with_guide("1")), true),
        (Some(with_guide("2")), false),
        (Some(with_guide("bad")), false),
    ] {
        f.hosts.list[0].info = info;
        assert!(f.settle().is_empty());
        assert_eq!(shows(&f, DEVICES), guided);
        assert_eq!(shows(&f, WHERE), !guided);
        assert!(shows(&f, ENTER_PIN) && shows(&f, "Pair with Studio"));
        let nodes = &f.access.as_ref().unwrap().nodes;
        assert_eq!(
            nodes
                .iter()
                .filter(|(_, node)| node.role() == egui::accesskit::Role::Label
                    && node.value() == Some("4071"))
                .count(),
            1
        );
        assert!(focused(&f).contains(at(&f, "Cancel").center()));
    }
    let id = f.hosts.list[0].id;
    f.hosts.list[0].info = Some(with_guide("1"));
    f.hosts.list[0].reach = Reach::Offline;
    f.settle();
    assert!(shows(&f, WHERE) && !shows(&f, DEVICES));
    f.hosts.list[0].reach = Reach::Online;
    f.l.ask(Dialog::Pairing {
        host: id,
        pin: String::new(),
    });
    f.settle();
    assert!(!shows(&f, DEVICES) && !shows(&f, WHERE) && !shows(&f, ENTER_PIN));
}

#[test]
fn controller_can_read_the_last_help_step_and_reopening_starts_at_the_first() {
    let mut f = first_run_frames(Vec::new());
    f.size = vec2(320., 520.);
    f.l.go(Screen::Hosts);
    f.l.settings.language = Language::German;
    f.l.settings.reduce_motion = ReduceMotion::Reduce;
    f.l.input_source = crate::input_source::InputSource::Pad(crate::glyphs::Style::Xbox);
    f.l.ask(Dialog::PairingHelp);
    f.settle();
    let title = at(&f, tr("Connect to your PC"));
    let first = at(&f, tr(PAIRING_STEPS[0].0));
    assert!(title.bottom() < first.top());
    for _ in 0..3 {
        pad_press(&mut f, Key::ArrowDown);
    }
    let last = at(&f, tr(PC_MISSING.1));
    let done = at(&f, tr("Got it"));
    assert!(
        last.top() > title.top() && last.bottom() < done.top(),
        "{last:?} {done:?}"
    );
    pad_press(&mut f, Key::Escape);
    assert!(f.no_dialog());
    f.l.ask(Dialog::PairingHelp);
    f.settle();
    assert_eq!(at(&f, tr(PAIRING_STEPS[0].0)), first);
}

#[test]
fn narrow_found_card_keeps_the_address_visible_and_attached_to_the_right_pc() {
    let mut f = first_run_frames(vec![record("Studio", false, false)]);
    f.size = vec2(360., 720.);
    f.ctx.enable_accesskit();
    f.l.go(Screen::Hosts);
    f.l.settings.language = Language::German;
    f.l.settings.reduce_motion = ReduceMotion::Reduce;
    f.hosts.list[0].reach = Reach::Online;
    f.settle();
    let name = at(&f, "Studio");
    let address = f.hosts.list[0].connect_address();
    // Whole beside how the PC stands where both fit.
    let addr = at(&f, &format!("{} · {address}", tr("Not paired")));
    let pair = at(&f, tr("Pair"));
    assert!(name.bottom() <= addr.top() + 1.0 && addr.bottom() < pair.top());
    assert!(f.access.as_ref().unwrap().nodes.iter().any(|(_, node)| {
        node.label()
            .is_some_and(|label| label.contains("Studio") && label.contains(address))
    }));
    let id = f.hosts.list[0].id;
    assert!(
        matches!(f.click_at(addr.center(), egui::PointerButton::Primary).as_slice(), [Command::Pair(pc)] if *pc == id)
    );
}

#[test]
fn narrow_controller_address_entry_keeps_the_focused_key_and_cancel_in_reach() {
    let mut f = first_run_frames(Vec::new());
    f.size = vec2(360., 520.);
    f.l.go(Screen::Hosts);
    f.l.settings.reduce_motion = ReduceMotion::Reduce;
    f.l.input_source = crate::input_source::InputSource::Pad(crate::glyphs::Style::Xbox);
    f.l.screen_keyboard = false;
    f.l.add_host_dialog();
    f.settle();
    assert!(focused(&f).contains(at(&f, "1").center()));
    for digit in ["2", "3", "4", "5", "6", "7", "8", "9", "0"] {
        pad_press(&mut f, Key::ArrowRight);
        let dialog = f
            .ctx
            .memory(|m| m.area_rect(Id::unique("add-host")))
            .unwrap();
        let key = focused(&f);
        assert!(
            key.contains(at(&f, digit).center()) && dialog.contains_rect(key),
            "{digit} {key:?} {dialog:?}"
        );
        assert!(
            Rect::from_min_size(Pos2::ZERO, f.size).contains_rect(dialog),
            "{dialog:?}"
        );
        assert!(dialog.contains_rect(at(&f, "Cancel")));
    }
    pad_press(&mut f, Key::Enter);
    assert!(matches!(&f.l.dialog, Dialog::AddHost { text, .. } if text == "0"));
    pad_press(&mut f, Key::Escape);
    assert!(f.no_dialog());
}

#[test]
fn pairing_retry_rechecks_an_unreachable_pc_and_never_resends_a_pin() {
    for otp in [false, true] {
        let (mut f, id) = failed(otp);
        f.hosts.list[0].reach = Reach::Offline;
        assert!(
            f.press(Key::Enter).is_empty(),
            "ignore activation as the retry target changes"
        );
        for _ in 0..2 {
            assert!(focus_shows(&f, "Check again"));
            let commands = f.press(Key::Enter);
            assert!(matches!(commands.as_slice(), [Command::Refresh(pc)] if *pc == id));
            f.hosts.list[0].checking = true;
            assert!(f.settle().is_empty());
            assert!(focus_shows(&f, "Checking…"));
            assert!(f.press(Key::Enter).is_empty());
            f.hosts.list[0].checking = false;
            assert!(f.settle().is_empty());
        }
        f.hosts.list[0].reach = Reach::Online;
        assert!(f.settle().is_empty());
        assert!(focus_shows(&f, "Try again"));
        let commands = f.press(Key::Enter);
        if otp {
            assert!(commands.is_empty());
            assert!(
                matches!(&f.l.dialog, Dialog::Otp { host, pin, passphrase, error: None }
                if *host == id && pin.is_empty() && passphrase.is_empty())
            );
        } else {
            assert!(matches!(commands.as_slice(), [Command::Pair(pc)] if *pc == id));
            assert!(f.no_dialog());
        }
    }
}

#[test]
fn back_leaves_a_pending_check_and_a_missing_host_cannot_retry() {
    let (mut f, _) = failed(false);
    f.hosts.list[0].reach = Reach::Offline;
    f.hosts.list[0].checking = true;
    f.settle();
    assert!(f.ctx.read_response(Id::unique("error-close")).is_some());
    pad_press(&mut f, Key::Escape);
    assert!(f.no_dialog());

    let (mut f, _) = failed(true);
    f.hosts.list.clear();
    f.settle();
    assert!(focus_shows(&f, "OK"));
    assert!(f.press(Key::Enter).is_empty());
    assert!(f.no_dialog());
}

#[test]
fn one_time_pairing_cannot_send_to_an_offline_or_replaced_pc() {
    let mut f = Frames::new(record("Studio", false, false), Reach::Online);
    let host = f.hosts.list[0].id;
    f.l.ask(Dialog::Otp {
        host,
        pin: "1234".into(),
        passphrase: "test".into(),
        error: None,
    });
    f.settle();
    f.hosts.list[0].reach = Reach::Offline;
    f.settle();
    assert!(shows(&f, "The PC is not online."));
    assert!(click_in_dialog(&mut f, "Pair").is_empty());
    f.hosts.list[0].record = record("Another", false, false);
    f.hosts.list[0].reach = Reach::Online;
    f.settle();
    assert!(shows(&f, crate::hosts::ANOTHER_PC_ANSWERS));
    assert!(click_in_dialog(&mut f, "Pair").is_empty());
    assert!(matches!(&f.l.dialog, Dialog::Otp { .. }));
    f.press(Key::Escape);
    assert!(f.no_dialog());
}

#[test]
fn one_time_pin_retry_starts_at_the_pin_even_after_the_passphrase_had_focus() {
    let (mut f, id) = failed(true);
    f.l.input_source = crate::input_source::InputSource::Pad(crate::glyphs::Style::Xbox);
    f.l.screen_keyboard = false;
    f.ctx
        .data_mut(|d| d.insert_temp(Id::unique("otp-pad-target"), 1u8));
    pad_press(&mut f, Key::Enter);
    assert!(
        matches!(&f.l.dialog, Dialog::Otp { host, pin, passphrase, .. } if *host == id && pin.is_empty() && passphrase.is_empty())
    );
    assert!(shows(&f, "Studio") && shows(&f, "Pair with one-time PIN"));
    pad_press(&mut f, Key::Enter);
    assert!(
        matches!(&f.l.dialog, Dialog::Otp { host, pin, passphrase, .. } if *host == id && pin == "1" && passphrase.is_empty())
    );
    pad_press(&mut f, Key::Escape);
    assert!(f.no_dialog());
}

#[test]
fn controller_can_fill_both_otp_fields_and_go_back_to_correct_the_pin() {
    let mut f = Frames::new(record("Studio", false, false), Reach::Online);
    let host = f.hosts.list[0].id;
    f.size = vec2(360., 520.);
    f.l.settings.reduce_motion = ReduceMotion::Reduce;
    f.l.input_source = crate::input_source::InputSource::Pad(crate::glyphs::Style::Xbox);
    f.l.screen_keyboard = false;
    f.l.ask(Dialog::Otp {
        host,
        pin: String::new(),
        passphrase: String::new(),
        error: None,
    });
    f.settle();
    for _ in 0..4 {
        pad_press(&mut f, Key::Enter);
    }
    pad_press(&mut f, Key::ArrowRight);
    for _ in 0..4 {
        pad_press(&mut f, Key::Enter);
    }
    assert!(
        matches!(&f.l.dialog, Dialog::Otp { pin, passphrase, .. } if pin == "1111" && passphrase == "2222")
    );
    assert!(!shows(&f, "2222"), "the passphrase stays hidden");
    // Both text editors are reachable from the pad without trapping the arrows.
    pad_press(&mut f, Key::ArrowUp);
    pad_press(&mut f, Key::ArrowUp);
    assert!(focused(&f).contains(at(&f, "1111").center()));
    pad_press(&mut f, Key::Enter);
    assert!(focused(&f).contains(at(&f, "1").center()));
    assert_eq!(
        f.ctx
            .data(|d| d.get_temp::<u8>(Id::unique("otp-pad-target"))),
        Some(0)
    );
    let commands = click_in_dialog(&mut f, "Pair");
    assert!(
        matches!(commands.as_slice(), [Command::PairOtp { host: pc, pin, passphrase }] if *pc == host && pin == "1111" && passphrase == "2222")
    );
    assert!(f.no_dialog());
}

#[test]
fn cancelling_returns_to_the_selected_pc_and_ignores_a_late_success() {
    let mut f = first_run_frames(vec![
        record("Studio", false, false),
        record("Office", false, false),
    ]);
    f.l.go(Screen::Hosts);
    f.ctx.enable_accesskit();
    for pc in &mut f.hosts.list {
        pc.reach = Reach::Online;
    }
    f.hosts.list[0].info = Some(with_guide("1"));
    f.settle();
    let id = f.hosts.list[1].id;
    let second = Id::unique(("found-card", id)).with("pair");
    for label in ["Pair with Studio", "Pair with Office"] {
        assert!(
            f.access
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .any(|(_, node)| node.label() == Some(label))
        );
    }
    // Over the first card's options to the card beside it.
    f.press(Key::ArrowRight);
    f.press(Key::ArrowRight);
    assert_eq!(f.ctx.memory(|m| m.focused()), Some(second));
    assert!(matches!(f.press(Key::Enter).as_slice(), [Command::Pair(pc)] if *pc == id));
    f.l.ask(Dialog::Pairing {
        host: id,
        pin: "1234".into(),
    });
    f.settle();
    assert!(shows(&f, "Pair with Office") && shows(&f, WHERE) && !shows(&f, DEVICES));
    assert!(matches!(
        f.press(Key::Escape).as_slice(),
        [Command::CancelPair]
    ));
    assert_eq!(f.ctx.memory(|m| m.focused()), Some(second));
    assert!(!f.l.pairing_finished(id, Ok(())));
    f.settle();
    assert!(!shows(&f, "Paired with Office") && f.no_dialog());
    // A pointer press on the other card changes the target and owns the return focus.
    let id = f.hosts.list[0].id;
    let card = f
        .ctx
        .read_response(Id::unique(("found-card", id)))
        .expect("its card")
        .rect;
    // The bar names a PC too.
    let name = f
        .placed
        .iter()
        .find(|(t, r, _)| t == "Studio" && card.contains_rect(*r))
        .map(|p| p.1)
        .expect("the card's name");
    let commands = f.click_at(name.center(), egui::PointerButton::Primary);
    assert!(matches!(commands.as_slice(), [Command::Pair(pc)] if *pc == id));
    f.l.ask(Dialog::Pairing {
        host: id,
        pin: "0938".into(),
    });
    f.settle();
    assert!(shows(&f, "Pair with Studio") && shows(&f, DEVICES) && !shows(&f, WHERE));
    assert!(matches!(
        click_in_dialog(&mut f, "Cancel").as_slice(),
        [Command::CancelPair]
    ));
    f.settle();
    assert_eq!(
        f.ctx.memory(|m| m.focused()),
        Some(Id::unique(("found-card", id)).with("pair"))
    );
}

#[test]
fn a_wrong_pin_retries_the_same_pc_and_only_its_success_names_the_arrival() {
    let mut f = pairing("4071");
    let id = f.hosts.list[0].id;
    assert!(!f.l.pairing_finished(id, Err(crate::hosts::PAIR_PIN_WRONG.into())));
    f.settle();
    assert!(shows(&f, "Pairing with Studio failed") && shows(&f, crate::hosts::PAIR_PIN_WRONG));
    assert!(!shows(&f, ENTER_PIN));
    assert!(matches!(f.press(Key::Enter).as_slice(), [Command::Pair(target)] if *target == id));
    f.l.ask(Dialog::Pairing {
        host: id,
        pin: "2583".into(),
    });
    f.settle();
    assert!(!f.l.pairing_finished(id + 1, Ok(())));
    f.settle();
    assert!(shows(&f, "Pair with Studio") && f.l.toast.is_none());
    f.hosts.list[0].record.server_certificate = Some("pem".into());
    f.hosts.list[0].info = Some(answer(true, 0));
    assert!(f.l.pairing_finished(id, Ok(())));
    f.l.open(Screen::Apps(id));
    f.settle();
    assert!(shows(&f, "Paired with Studio") && f.no_dialog());
    f.l.toast = None;
    f.settle();
    assert!(!shows(&f, "Paired with Studio"));
}

#[test]
fn pairing_actions_fit_small_windows_in_every_language() {
    let mut f = pairing("4071");
    f.size = vec2(320., 520.);
    f.hosts.list[0].info = Some(with_guide("1"));
    f.hosts.list[0].record.alias = Some("A very long workstation display name".to_owned());
    f.l.settings.high_contrast = true;
    f.l.settings.reduce_motion = ReduceMotion::Reduce;
    let host = f.hosts.list[0].id;
    for language in Language::ALL.into_iter().skip(1) {
        f.l.settings.language = language;
        for (area, dialog, button) in [
            (
                "pairing",
                Dialog::Pairing {
                    host,
                    pin: "4071".into(),
                },
                "Cancel",
            ),
            (
                "pair-error",
                Dialog::PairError {
                    host,
                    body: WHY.into(),
                    one_time: true,
                },
                "Try again",
            ),
            ("pairing-help", Dialog::PairingHelp, "Got it"),
            (
                "confirm-link",
                Dialog::ConfirmLink {
                    link: Box::new(opened_link("A very long workstation display name")),
                    shown: None,
                },
                "Cancel",
            ),
        ] {
            f.l.ask(dialog);
            f.settle();
            let rect = f.ctx.memory(|m| m.area_rect(Id::unique(area))).unwrap();
            assert!(
                Rect::from_min_size(Pos2::ZERO, f.size).contains_rect(rect),
                "{language:?} {area} {rect:?}"
            );
            let focus = focused(&f);
            assert!(
                focus.contains(at(&f, tr(button)).center())
                    && rect.contains_rect(focus)
                    && focus.height() >= 48.,
                "{language:?} {area} {focus:?}"
            );
            if area == "pair-error" {
                f.hosts.list[0].reach = Reach::Offline;
                for (checking, label) in [(false, "Check again"), (true, "Checking…")] {
                    f.hosts.list[0].checking = checking;
                    f.settle();
                    let rect = f.ctx.memory(|m| m.area_rect(Id::unique(area))).unwrap();
                    assert!(Rect::from_min_size(Pos2::ZERO, f.size).contains_rect(rect));
                    assert!(
                        focused(&f).contains_rect(at(&f, tr(label))),
                        "{language:?} {label}"
                    );
                }
                f.hosts.list[0].reach = Reach::Online;
                f.hosts.list[0].checking = false;
            }
        }
        for (area, dialog) in [
            (
                "add-host",
                Dialog::AddHost {
                    text: String::new(),
                    error: None,
                },
            ),
            (
                "otp",
                Dialog::Otp {
                    host,
                    pin: String::new(),
                    passphrase: String::new(),
                    error: None,
                },
            ),
        ] {
            f.l.ask(dialog);
            f.settle();
            let rect = f.ctx.memory(|m| m.area_rect(Id::unique(area))).unwrap();
            assert!(
                Rect::from_min_size(Pos2::ZERO, f.size).contains_rect(rect),
                "{language:?} {area} {rect:?}"
            );
            assert!(rect.contains_rect(at(&f, tr("Cancel"))));
        }
    }
}

#[test]
fn retrying_discovery_keeps_found_pcs_and_closing_help_returns_to_the_action() {
    let mut f = first_run_frames(vec![record("Studio", false, false)]);
    f.l.go(Screen::Hosts);
    f.hosts.list[0].reach = Reach::Online;
    f.hosts.discovering = false;
    f.settle();
    assert!(shows(&f, "Pair") && shows(&f, "Studio"));
    assert!(!shows(&f, "Searching for PCs…"));
    let commands = f.click_at(
        at(&f, "Search again").center(),
        egui::PointerButton::Primary,
    );
    assert!(matches!(commands.as_slice(), [Command::SearchAgain]));
    f.hosts.discovering = true;
    // Its network gone for a moment does not make a PC that was found one that was not.
    f.l.network.offline = true;
    f.settle();
    assert!(shows(&f, "Searching for PCs…") && !shows(&f, "Search again"));
    assert!(shows(&f, "Pair") && shows(&f, "Studio"));
    let commands = f.click_at(
        at(&f, "How to connect").center(),
        egui::PointerButton::Primary,
    );
    assert!(commands.is_empty() && matches!(f.l.dialog, Dialog::PairingHelp));
    f.press(Key::Enter);
    assert!(f.no_dialog() && focused(&f).contains(at(&f, "How to connect").center()));
}

#[test]
#[ignore = "writes PNGs with fixture data to NIGHTJAR_SHOTS"]
fn pairing_journey_screenshots() {
    use crate::config::Theme;
    let dir = std::path::PathBuf::from(std::env::var_os("NIGHTJAR_SHOTS").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    for (name, width, height, theme, language) in [
        ("discovery", 1280., 720., Theme::Dark, Language::English),
        ("manual", 720., 820., Theme::Dark, Language::English),
        ("found", 720., 820., Theme::Dark, Language::English),
        ("found-de", 360., 720., Theme::Light, Language::German),
        ("help", 720., 820., Theme::Dark, Language::English),
        ("help-small", 320., 520., Theme::Dark, Language::German),
        ("help-end", 320., 520., Theme::Dark, Language::German),
        ("add", 360., 720., Theme::Light, Language::German),
        ("add-pad", 360., 520., Theme::Dark, Language::English),
        ("confirm-link", 320., 520., Theme::Light, Language::German),
        ("pin", 720., 820., Theme::Dark, Language::English),
        ("pin-guide", 1280., 720., Theme::Light, Language::English),
        ("pin-small", 320., 520., Theme::Oled, Language::German),
        ("pin-wide", 853., 480., Theme::Dark, Language::German),
        ("pin-error", 720., 820., Theme::Dark, Language::English),
        ("otp", 720., 820., Theme::Dark, Language::English),
        ("otp-entry", 360., 720., Theme::Light, Language::English),
        ("otp-pad", 360., 520., Theme::Dark, Language::German),
        ("success", 720., 820., Theme::Light, Language::English),
    ] {
        let empty = matches!(
            name,
            "discovery"
                | "manual"
                | "help"
                | "help-small"
                | "help-end"
                | "add"
                | "add-pad"
                | "confirm-link"
        );
        let records = if empty {
            Vec::new()
        } else {
            vec![record("Studio PC", false, false)]
        };
        let mut f = first_run_frames(records);
        f.size = vec2(width, height);
        f.l.go(Screen::Hosts);
        f.l.settings.language = language;
        f.l.settings.theme = theme;
        f.l.settings.high_contrast = name == "pin-small";
        f.l.settings.reduce_motion = ReduceMotion::Reduce;
        f.hosts.discovering = !matches!(name, "manual" | "found" | "add");
        if let Some(pc) = f.hosts.list.first_mut() {
            pc.reach = Reach::Online;
            pc.info = Some(if name == "pin" {
                answer(false, 0)
            } else {
                with_guide("1")
            });
        }
        f.settle();
        match name {
            "help" | "help-small" => f.l.ask(Dialog::PairingHelp),
            "help-end" => {
                f.l.ask(Dialog::PairingHelp);
                f.settle();
                for _ in 0..3 {
                    pad_press(&mut f, Key::ArrowDown);
                }
            }
            "add" => f.l.add_host_dialog(),
            "add-pad" => {
                f.l.input_source =
                    crate::input_source::InputSource::Pad(crate::glyphs::Style::Xbox);
                f.l.screen_keyboard = false;
                f.l.add_host_dialog();
                f.settle();
                for _ in 0..9 {
                    pad_press(&mut f, Key::ArrowRight);
                }
            }
            "confirm-link" => {
                let mut link = opened_link("Studio PC");
                link.host = "192.0.2.7".to_owned();
                f.l.ask(Dialog::ConfirmLink {
                    link: Box::new(link),
                    shown: None,
                });
            }
            "otp-entry" | "otp-pad" => {
                let pad = name == "otp-pad";
                if pad {
                    f.l.input_source =
                        crate::input_source::InputSource::Pad(crate::glyphs::Style::Xbox);
                    f.l.screen_keyboard = false;
                }
                f.l.ask(Dialog::Otp {
                    host: f.hosts.list[0].id,
                    pin: String::new(),
                    passphrase: String::new(),
                    error: pad.then(|| tr("Enter four PIN digits and a passphrase of at least four characters.").to_owned()),
                });
            }
            "discovery" | "manual" | "found" | "found-de" => {}
            _ => {
                let host = f.hosts.list[0].id;
                let pin = if name == "otp" { "" } else { "4071" };
                f.l.ask(Dialog::Pairing {
                    host,
                    pin: pin.into(),
                });
                f.settle();
                if name == "pin-error" {
                    f.l.pairing_finished(host, Err(crate::hosts::PAIR_PIN_WRONG.into()));
                } else if name == "success" {
                    f.hosts.list[0].record.server_certificate = Some("pem".into());
                    f.hosts.list[0].info = Some(answer(true, 0));
                    assert!(f.l.pairing_finished(host, Ok(())));
                    f.l.open(Screen::Apps(host));
                }
            }
        }
        f.settle();
        f.settle();
        f.shoot(&dir, name);
    }
}

/// The panel of a pairing that failed with [`WHY`], and the PC's id.
fn failed(one_time: bool) -> (Frames, u64) {
    let mut f = Frames::new(record("Studio", false, false), Reach::Online);
    let id = f.hosts.list[0].id;
    f.l.pair_failed(id, WHY, one_time);
    for _ in 0..4 {
        f.settle();
    }
    (f, id)
}

fn at(f: &Frames, text: &str) -> Rect {
    f.placed
        .iter()
        .rev()
        .find(|(t, ..)| t == text)
        .map(|p| p.1)
        .unwrap_or_else(|| panic!("{text} in {:?}", f.drawn))
}

fn focused(f: &Frames) -> Rect {
    f.ctx
        .memory(|m| m.focused())
        .and_then(|id| f.ctx.read_response(id))
        .expect("something has the focus")
        .rect
}

/// The colour each galley of `text` is drawn in: its own, else the one it is painted with.
fn own_inks(f: &Frames, text: &str) -> Vec<Color32> {
    fn walk(shape: &egui::Shape, text: &str, out: &mut Vec<Color32>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, text, out)),
            egui::Shape::Text(t) if t.galley.text() == text => {
                out.extend(t.galley.job.sections.first().map(|s| match s.format.color {
                    Color32::PLACEHOLDER => t.fallback_color,
                    own => own,
                }))
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in &f.shapes {
        walk(&clipped.shape, text, &mut out);
    }
    out
}

#[test]
fn the_pin_stands_in_big_even_digits_between_the_pcs_name_and_where_it_goes() {
    let f = pairing("4071");
    let panel = f
        .ctx
        .memory(|m| m.area_rect(Id::unique("pairing")))
        .expect("the panel");
    let inner = panel.shrink(DIALOG_MARGIN);
    let title = at(&f, "Pair with Studio");
    let digits: Vec<Rect> = ["4", "0", "7", "1"].iter().map(|d| at(&f, d)).collect();
    // The same step from one digit's middle to the next, whatever the digit's own width.
    let step = inner.width() / 4.0;
    assert!(
        digits
            .windows(2)
            .all(|w| (w[1].center().x - w[0].center().x - step).abs() < 1.0
                && (w[1].center().y - w[0].center().y).abs() < 0.5),
        "{digits:?}"
    );
    assert!(
        digits.iter().all(|d| d.height() > 2.5 * title.height()),
        "read from across a room: {digits:?}"
    );
    let middle = (digits[0].center().x + digits[3].center().x) / 2.0;
    assert!(
        (middle - f.size.x / 2.0).abs() < 1.5 && (inner.center().x - middle).abs() < 1.5,
        "the panel in the window's middle, the PIN in the panel's: {middle}"
    );
    let (line, page, waiting, cancel) = (
        at(&f, ENTER_PIN),
        at(&f, WHERE),
        at(&f, "Waiting for the PC\u{2026}"),
        at(&f, "Cancel"),
    );
    for (what, rect) in [("the PC's name", title), ("where", line), ("else", page)] {
        assert!(
            (rect.left() - inner.left()).abs() < 1.5,
            "{what} starts at the panel's start: {rect:?}"
        );
    }
    assert!(
        title.bottom() <= digits[0].top() && digits[0].bottom() <= line.top(),
        "{title:?} {digits:?} {line:?}"
    );
    assert!(
        line.bottom() <= page.top() && page.bottom() < cancel.top(),
        "{line:?} {page:?} {cancel:?}"
    );
    assert_eq!(own_inks(&f, ENTER_PIN), vec![Color32::from(ON_SURFACE)]);
    assert_eq!(
        own_inks(&f, WHERE),
        vec![Color32::from(ON_SURFACE_VARIANT)],
        "quieter: only for whoever missed the message"
    );
    assert!(
        (waiting.center().y - cancel.center().y).abs() < 1.5 && waiting.right() < cancel.left(),
        "one line at the foot: {waiting:?} {cancel:?}"
    );
    assert!(
        line.width() <= inner.width() && line.height() > 30.0,
        "one line of words, wrapped in the panel's column: {line:?}"
    );
}

#[test]
fn cancel_has_the_focus_and_stops_the_pairing() {
    let mut f = pairing("4071");
    assert!(
        focused(&f).contains(at(&f, "Cancel").center()),
        "Cancel has the focus"
    );
    let commands = f.press(Key::Enter);
    assert!(
        commands.iter().any(|c| matches!(c, Command::CancelPair)),
        "Enter cancels the request"
    );
    assert!(f.no_dialog());
    let mut f = pairing("4071");
    let commands = click_in_dialog(&mut f, "Cancel");
    assert!(
        commands.iter().any(|c| matches!(c, Command::CancelPair)),
        "a click does too"
    );
    assert!(f.no_dialog());
}

/// A one-time PIN was typed here: there is none to show, and nothing says to enter one.
#[test]
fn a_pairing_with_no_pin_to_show_waits_with_the_pcs_name_alone() {
    let f = pairing("");
    for words in ["Pair with Studio", "Waiting for the PC\u{2026}", "Cancel"] {
        assert!(shows(&f, words), "{words}: {:?}", f.drawn);
    }
    assert!(
        !shows(&f, WHERE) && !shows(&f, ENTER_PIN) && !shows(&f, DEVICES),
        "{:?}",
        f.drawn
    );
    assert!(focused(&f).contains(at(&f, "Cancel").center()));
}

#[test]
fn a_failed_pairing_says_what_to_do_in_the_error_colour() {
    let (mut f, id) = failed(false);
    let (title, why) = (at(&f, "Pairing with Studio failed"), at(&f, WHY));
    assert_eq!(
        own_inks(&f, WHY),
        vec![Color32::from(ERROR)],
        "the app's own message, in the error colour"
    );
    assert!(
        why.width() <= 440.0 && title.bottom() <= why.top(),
        "whole, wrapped under the heading: {title:?} {why:?}"
    );
    let retry = at(&f, "Try again");
    let close = f
        .ctx
        .read_response(Id::unique("error-close"))
        .expect("Close in title")
        .rect;
    assert!(why.bottom() <= retry.top() && close.right() > title.right());
    assert!(!shows(&f, "Details"), "nothing is kept back");
    // Try again has the focus.
    let ring = focused(&f);
    assert!(ring.contains(retry.center()), "{ring:?} {retry:?}");
    assert_eq!(
        own_inks(&f, "Try again"),
        vec![glass::on_play()],
        "the words of a primary button"
    );
    // A report of the PC's waits under Details, which the keys reach.
    f.l.pair_failed(id, "The PC refused.\n\nIts whole report.", false);
    for _ in 0..4 {
        f.settle();
    }
    assert!(shows(&f, "The PC refused.") && !shows(&f, "Its whole report."));
    f.press(Key::ArrowUp);
    assert!(focus_shows(&f, "Details"));
    f.press(Key::Enter);
    f.settle();
    assert!(shows(&f, "Its whole report.") && focus_shows(&f, "Hide details"));
    f.press(Key::ArrowDown);
    assert!(focus_shows(&f, "Try again"));
    let commands = f.press(Key::Enter);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::Pair(host) if *host == id)),
        "Try again pairs again"
    );
    assert!(f.no_dialog());
}

/// The panel keeps the primary button's white label in the light theme too.
#[test]
fn try_again_keeps_white_words_on_ruby_by_day() {
    use crate::theme::obsidian_ruby as ob;
    let (mut f, _) = failed(false);
    f.l.settings.theme = crate::config::Theme::Light;
    f.settle();
    assert_eq!(
        Color32::from(ON_SURFACE),
        ob::DAY_ON_SURFACE,
        "the day look is on"
    );
    assert_eq!(own_inks(&f, "Try again"), vec![ob::RUBY_ON_FILL]);
    assert_eq!(
        own_inks(&f, WHY),
        vec![ob::DAY_ERROR],
        "and the reason in the day's error colour"
    );
}

#[test]
fn close_leaves_a_failed_pairing_and_a_one_time_pin_is_typed_again() {
    let (mut f, _) = failed(false);
    let close = f.ctx.read_response(Id::unique("error-close")).unwrap().rect;
    let commands = f.click_at(close.center(), egui::PointerButton::Primary);
    assert!(
        commands.is_empty() && f.no_dialog(),
        "Close asks for nothing: {} commands",
        commands.len()
    );
    let (mut f, id) = failed(true);
    let commands = click_in_dialog(&mut f, "Try again");
    assert!(
        !commands.iter().any(|c| matches!(c, Command::Pair(_))),
        "a one-time PIN is not sent again"
    );
    assert!(
        matches!(&f.l.dialog, Dialog::Otp { host, pin, .. } if *host == id && pin.is_empty()),
        "back to the PIN form"
    );
}

/// A short window has smaller digits. The largest interface size in
/// German keeps every word of both panels in the window.
#[test]
fn the_panels_fit_a_short_window_and_the_largest_interface_size() {
    let mut f = pairing("4071");
    let digit = |f: &Frames| at(f, "4").height();
    let large = digit(&f);
    // Both sizes leave the space over the PIN for the PC name.
    let over_the_name = |f: &Frames| {
        at(f, "Pair with Studio").top()
            - f.ctx
                .memory(|m| m.area_rect(Id::unique("pairing")))
                .expect("the panel")
                .top()
    };
    assert!(over_the_name(&f) < 40.0, "{}", over_the_name(&f));
    f.size = vec2(720.0, 480.0);
    f.settle();
    assert!(
        digit(&f) < 0.75 * large,
        "smaller digits: {} of {large}",
        digit(&f)
    );
    assert!(
        over_the_name(&f) < 40.0,
        "no mark over the name: {}",
        over_the_name(&f)
    );
    assert_fits(&f, "pairing in the smallest window", true);
    let mut f = Frames::new(
        record("A long name for a gaming PC", false, false),
        Reach::Online,
    );
    fit_150(&mut f);
    let id = f.hosts.list[0].id;
    for dialog in [
        Dialog::Pairing {
            host: id,
            pin: "1234".into(),
        },
        Dialog::PairError {
            host: id,
            body: WHY.into(),
            one_time: true,
        },
    ] {
        let name = format!("{:?}", std::mem::discriminant(&dialog));
        f.l.dialog = dialog;
        f.settle();
        assert_fits(&f, &format!("{name} at 150 %"), true);
    }
}

/// On iPhone Duo a tap on the side rail, or folding the phone, leaves a waiting PIN where it is:
/// the PC would keep the request and refuse the next one.
#[test]
fn neither_the_rail_nor_a_fold_ends_a_waiting_pairing_on_a_duo() {
    use super::super::safe_area::{
        Duo, MobileContext, nav_rail_rect, safe_area, set_mobile_context,
    };
    let mut f = pairing("4071");
    let duo = Duo::default();
    set_mobile_context(
        &f.ctx,
        MobileContext {
            touch_device: true,
            duo: Some(duo),
            ..MobileContext::default()
        },
    );
    for size in [vec2(951.0, 669.0), vec2(466.0, 678.0), vec2(951.0, 669.0)] {
        f.size = size;
        let mut sent = f.settle();
        sent.extend(f.settle());
        let rail = nav_rail_rect(f.ctx.content_rect(), safe_area(&f.ctx), duo, 4);
        for tab in 0..4 {
            let at = Pos2::new(
                rail.center().x,
                rail.top() + rail.height() * (tab as f32 + 0.5) / 4.0,
            );
            sent.extend(f.click_at(at, egui::PointerButton::Primary));
            sent.extend(f.settle());
        }
        assert!(
            !sent.iter().any(|c| matches!(c, Command::CancelPair)),
            "{size:?} cancelled the pairing"
        );
        assert!(
            matches!(&f.l.dialog, Dialog::Pairing { pin, .. } if pin == "4071"),
            "{size:?} closed the PIN"
        );
        assert!(shows(&f, "Pair with Studio"), "{size:?} hides the PIN");
    }
}
