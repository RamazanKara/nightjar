//! Window bounds, scrim fades, localized widths, and open-play dialog tests.

use super::*;

#[test]
fn update_banner_shows_the_available_and_installed_versions() {
    use crate::update_banner::{UpdateBannerState, show};

    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let state = UpdateBannerState {
        version: "99.88.77".into(),
        url: String::new(),
        progress: None,
        failure_text: None,
        can_install: true,
        opens_page: true,
        held: false,
        install_command: None,
    };
    let mut placed = Vec::new();
    // Let the corner area measure itself before checking its final position.
    for frame in 0..4 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(720.0, 480.0))),
                time: Some(frame as f64 * 0.1),
                ..Default::default()
            },
            |ui| {
                show(ui.ctx(), &state);
            },
        );
        output.textures_delta.clear();
        placed.clear();
        for clipped in &output.shapes {
            collect_placed(&clipped.shape, clipped.clip_rect, &mut placed);
        }
    }
    for version in [state.version.as_str(), crate::VERSION] {
        assert!(
            placed
                .iter()
                .any(|(text, rect, clip)| text.contains(version) && clip.contains_rect(*rect)),
            "missing or clipped version {version} in {placed:?}"
        );
    }
}

/// An upright iPhone's notice stands above its tab bar and home indicator, and between its edges; an
/// Apple TV, which has no browser, is offered no page to open.
#[test]
fn update_banner_fits_an_iphone_and_an_apple_tv() {
    use crate::update_banner::{UpdateBannerState, show};
    use safe_area::{MobileContext, SafeAreaInsets, set_mobile_context};

    crate::theme::own_palette();
    let insets = |sides, bottom| SafeAreaInsets {
        top: bottom,
        bottom,
        left: sides,
        right: sides,
    };
    for (size, touch, safe, bar) in [
        (
            vec2(320.0, 568.0),
            true,
            insets(0.0, 0.0),
            design_tokens::SIZE_TAB_BAR_HEIGHT,
        ),
        (
            vec2(393.0, 852.0),
            true,
            insets(0.0, 34.0),
            design_tokens::SIZE_TAB_BAR_HEIGHT,
        ),
        (vec2(1920.0, 1080.0), false, insets(80.0, 60.0), 0.0),
    ] {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        set_mobile_context(
            &ctx,
            MobileContext {
                safe,
                touch_device: touch,
                ..MobileContext::default()
            },
        );
        let state = UpdateBannerState {
            version: "99.88.77".into(),
            url: String::new(),
            progress: None,
            failure_text: None,
            can_install: false,
            opens_page: touch,
            held: false,
            install_command: None,
        };
        let screen = Rect::from_min_size(Pos2::ZERO, size);
        let mut placed = Vec::new();
        for frame in 0..4 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(frame as f64 * 0.1),
                    ..Default::default()
                },
                |ui| {
                    show(ui.ctx(), &state);
                },
            );
            output.textures_delta.clear();
            placed.clear();
            for clipped in &output.shapes {
                collect_placed(&clipped.shape, clipped.clip_rect, &mut placed);
            }
        }
        let mut free = safe.inset_rect(screen);
        free.max.y -= bar;
        let banner = ctx
            .memory(|m| m.area_rect(Id::unique("update-notice")))
            .expect("the notice");
        assert!(
            free.contains_rect(banner),
            "{size:?}: {banner:?} in {free:?}"
        );
        assert_eq!(
            placed.iter().any(|(text, ..)| text == "Open download page"),
            touch,
            "{size:?}: {placed:?}"
        );
    }
}

#[test]
fn update_banner_shows_package_install_command_and_copy_button() {
    use crate::update_banner::{UpdateBannerState, show};

    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let command = "sudo apt install ./nightjar-desktop-99.88.77-linux-x86_64.deb";
    let state = UpdateBannerState {
        version: "99.88.77".into(),
        url: String::new(),
        progress: None,
        failure_text: None,
        can_install: false,
        opens_page: true,
        held: false,
        install_command: Some(command.into()),
    };
    let mut placed = Vec::new();
    for frame in 0..4 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(960.0, 540.0))),
                time: Some(frame as f64 * 0.1),
                ..Default::default()
            },
            |ui| {
                show(ui.ctx(), &state);
            },
        );
        output.textures_delta.clear();
        placed.clear();
        for clipped in &output.shapes {
            collect_placed(&clipped.shape, clipped.clip_rect, &mut placed);
        }
    }
    assert!(
        placed.iter().any(|(text, ..)| text.contains("sudo apt install")),
        "missing command in {placed:?}"
    );
    assert!(
        placed.iter().any(|(text, ..)| text == "Copy"),
        "missing Copy button in {placed:?}"
    );
}

#[test]
fn input_only_through_a_small_stream_needs_the_setting_and_leaves_a_running_game_alone() {
    use nightjar_policy::http::{App, AppControl};
    use nightjar_policy::launch::InputOnlyBlocker;
    let states = every_state();
    let by = |name: &str| {
        states
            .iter()
            .find(|s| s.name == name)
            .unwrap()
            .frames()
            .hosts
            .list
            .remove(0)
    };
    let busy = by("running a game");
    assert_eq!(
        small_stream_offer(&busy, &game(7), true, false),
        None,
        "the setting is off"
    );
    assert_eq!(
        small_stream_offer(&busy, &game(7), true, true),
        Some(Some(InputOnlyBlocker::ViewPermission)),
        "permission 1 allows neither viewing nor launching"
    );
    assert_eq!(
        small_stream_offer(&busy, &game(8), false, true),
        None,
        "another game runs: never replace it"
    );
    let mut allowed = by("running a game");
    allowed.info.as_mut().unwrap().permission = None;
    assert_eq!(
        small_stream_offer(&allowed, &game(7), true, true),
        Some(None),
        "joins the running game"
    );
    assert_eq!(
        small_stream_offer(
            &allowed,
            &App {
                control: AppControl::Resume,
                ..game(7)
            },
            true,
            true
        ),
        None,
        "only ordinary games"
    );
    allowed.apps = Apps::Loaded(Arc::new(vec![
        game(7),
        App {
            control: AppControl::Input,
            ..game(9)
        },
    ]));
    assert_eq!(
        small_stream_offer(&allowed, &game(7), true, true),
        None,
        "the host's own Input-only tile is used instead"
    );
    let mut idle = by("paired");
    idle.info.as_mut().unwrap().permission = None;
    assert_eq!(
        small_stream_offer(&idle, &game(8), false, true),
        Some(None),
        "starts the game on an idle PC"
    );
}

#[test]
fn f2_opens_the_options_for_the_focused_pc() {
    for State { name: state, .. } in every_state() {
        let mut f = every_state()
            .into_iter()
            .find(|s| s.name == state)
            .unwrap()
            .frames();
        assert!(!f.options_open(), "{state}");
        f.press(Key::F2);
        assert!(
            f.options_open(),
            "{state}: F2, which the controller's West button sends, opens the options"
        );
        f.press(Key::Escape);
        assert!(f.no_dialog(), "{state}: Escape closes them");
        f.press_with(Key::F10, egui::Modifiers::SHIFT);
        assert!(f.options_open(), "{state}: Shift+F10");
    }
}

#[test]
fn right_click_and_the_three_dots_open_the_options() {
    let mut f = Frames::new(record("Paired", true, false), Reach::Online);
    let (card, dots) = f.card_and_dots();
    let body = card.left_bottom() + vec2(20.0, -10.0);
    f.click_at(body, egui::PointerButton::Secondary);
    assert!(f.options_open(), "right-click");
    f.press(Key::Escape);
    f.click_at(dots.center(), egui::PointerButton::Primary);
    assert!(f.options_open(), "the visible dots");
    f.press(Key::Escape);
    let commands = f.click_at(body, egui::PointerButton::Primary);
    assert!(
        f.no_dialog(),
        "a plain click still takes the card's own action"
    );
    assert!(commands.iter().any(|c| matches!(c, Command::OpenApps(_))));
}

#[test]
fn every_option_is_reachable_with_the_keyboard() {
    let mut seen: Vec<HostOption> = Vec::new();
    for scenario in every_state() {
        let state = scenario.name;
        let frames = scenario.frames();
        let host = &frames.hosts.list[0];
        let main = host_options(host);
        let mut pages = vec![
            (None, main.clone()),
            (
                Some(HostOption::Manage),
                frames.l.menu_options(HostMenuPage::Manage, host),
            ),
        ];
        if main.contains(&HostOption::Power) {
            pages.push((Some(HostOption::Power), HostMenuPage::Power.options(host)));
        }
        for (opener, option) in pages
            .into_iter()
            .flat_map(|(opener, options)| options.into_iter().map(move |o| (opener, o)))
        {
            let mut f = scenario.frames();
            f.press(Key::F2);
            assert!(f.options_open(), "{state}");
            if let Some(group) = opener {
                f.select_pc_option(group);
                assert!(focus_shows(&f, "Back"), "{state}: {group:?}");
            }
            let commands = f.select_pc_option(option);
            if option.blocked(host).is_some() {
                assert!(
                    f.options_open() && commands.is_empty(),
                    "{state}: {option:?} is locked"
                );
                continue;
            }
            seen.push(option);
            let said = |what: fn(&Command) -> bool| commands.iter().any(what);
            let ok = match option {
                HostOption::Manage => {
                    f.options_open() && f.l.host_menu_page == HostMenuPage::Manage
                }
                HostOption::Power => f.options_open() && f.l.host_menu_page == HostMenuPage::Power,
                HostOption::Back => {
                    f.options_open() && focus_shows(&f, tr(opener.unwrap().label()))
                }
                HostOption::OpenLibrary => said(|c| matches!(c, Command::OpenApps(_))),
                HostOption::Resume => said(|c| {
                    matches!(
                        c,
                        Command::Launch {
                            app: 7,
                            resume: true,
                            ..
                        }
                    )
                }),
                HostOption::PairingHelp => matches!(f.l.dialog, Dialog::PairingHelp),
                HostOption::Pair => said(|c| matches!(c, Command::Pair(_))),
                HostOption::Wake => said(|c| matches!(c, Command::Wake(_))),
                HostOption::Sleep | HostOption::SleepBoth => {
                    let both = option == HostOption::SleepBoth;
                    said(|c| matches!(c, Command::SleepOffer { .. }))
                        && matches!(
                            f.l.dialog,
                            Dialog::ConfirmSleep {
                                offer: None,
                                both: b,
                                ..
                            } if b == both
                        )
                }
                HostOption::HibernatePc => {
                    said(|c| {
                        matches!(
                            c,
                            Command::PcPowerOffer {
                                action: PcPower::Hibernate,
                                ..
                            }
                        )
                    }) && matches!(
                        f.l.dialog,
                        Dialog::ConfirmPcPower {
                            action: PcPower::Hibernate,
                            offer: None,
                            ..
                        }
                    )
                }
                HostOption::RestartPc => {
                    said(|c| {
                        matches!(
                            c,
                            Command::PcPowerOffer {
                                action: PcPower::Restart,
                                ..
                            }
                        )
                    }) && matches!(
                        f.l.dialog,
                        Dialog::ConfirmPcPower {
                            action: PcPower::Restart,
                            offer: None,
                            ..
                        }
                    )
                }
                HostOption::ShutDownPc => {
                    said(|c| {
                        matches!(
                            c,
                            Command::PcPowerOffer {
                                action: PcPower::ShutDown,
                                ..
                            }
                        )
                    }) && matches!(
                        f.l.dialog,
                        Dialog::ConfirmPcPower {
                            action: PcPower::ShutDown,
                            offer: None,
                            ..
                        }
                    )
                }
                HostOption::UpdateHost => {
                    matches!(&f.l.dialog, Dialog::ConfirmUpdate { version, .. } if version == "3.4.0")
                }
                HostOption::UsbDevices => {
                    matches!(f.l.screen, Screen::UsbDevices(_)) && f.no_dialog()
                }
                HostOption::PairAnother => {
                    matches!(&f.l.dialog, Dialog::PairRequests { only: Some(_) })
                }
                HostOption::Files => said(|c| matches!(c, Command::OpenFiles(_))) && f.no_dialog(),
                HostOption::Settings => said(|c| matches!(c, Command::HostSettings(_))),
                HostOption::Details => {
                    matches!(f.l.screen, Screen::HostDetails(_)) && f.no_dialog()
                }
                HostOption::CheckAgain => said(|c| matches!(c, Command::Refresh(_))),
                HostOption::HideDevice => {
                    said(|c| matches!(c, Command::SetDeviceHidden { hidden: true, .. }))
                }
                HostOption::UnhideDevice => {
                    said(|c| matches!(c, Command::SetDeviceHidden { hidden: false, .. }))
                }
                HostOption::Rename => matches!(f.l.dialog, Dialog::Rename { .. }),
                HostOption::Unpair => matches!(f.l.dialog, Dialog::ConfirmUnpair { .. }),
                HostOption::Remove => matches!(f.l.dialog, Dialog::ConfirmRemove { .. }),
                HostOption::PairOtp => matches!(f.l.dialog, Dialog::Otp { .. }),
                HostOption::QuitApp => matches!(f.l.dialog, Dialog::ConfirmQuit { .. }),
                HostOption::SpeakersOnly => {
                    said(|c| matches!(c, Command::SpeakersOnly { .. })) && f.no_dialog()
                }
                HostOption::MicOnly => {
                    said(|c| matches!(c, Command::MicOnly { .. })) && f.no_dialog()
                }
            };
            assert!(ok, "{state}: {} by keys from {opener:?}", option.label());
        }
    }
    use HostOption::*;
    for option in [
        OpenLibrary,
        Resume,
        QuitApp,
        Pair,
        PairOtp,
        Wake,
        Sleep,
        HibernatePc,
        RestartPc,
        ShutDownPc,
        UpdateHost,
        UsbDevices,
        PairAnother,
        Files,
        Settings,
        Details,
        Rename,
        Unpair,
        PairingHelp,
        CheckAgain,
        Remove,
        MicOnly,
        SpeakersOnly,
        Manage,
        Power,
        Back,
    ] {
        assert!(
            seen.contains(&option),
            "no state reaches {}",
            option.label()
        );
    }
}

#[test]
fn speakers_only_needs_pairing_both_permissions_and_its_own_capability() {
    let offered = |paired, reach, info| {
        let f = Frames::with(record("PC", paired, false), reach, Some(info), Vec::new());
        host_options(&f.hosts.list[0]).contains(&HostOption::SpeakersOnly)
    };
    assert!(offered(
        true,
        Reach::Online,
        speakers_only_answer(true, true)
    ));
    assert!(!offered(
        false,
        Reach::Online,
        speakers_only_answer(true, true)
    ));
    assert!(!offered(
        true,
        Reach::Offline,
        speakers_only_answer(true, true)
    ));
    assert!(!offered(
        true,
        Reach::Online,
        speakers_only_answer(false, true)
    ));
    assert!(!offered(
        true,
        Reach::Online,
        speakers_only_answer(true, false)
    ));
    assert!(!offered(true, Reach::Online, mic_only_answer(true)));
}

#[test]
fn microphone_only_is_offered_only_where_the_pc_lets_this_device_start_it() {
    let offered = |reach, info| {
        let frames = Frames::with(record("Mic", true, false), reach, Some(info), Vec::new());
        host_options(&frames.hosts.list[0]).contains(&HostOption::MicOnly)
    };
    assert!(offered(Reach::Online, mic_only_answer(true)));
    // Without Launch apps, offline, or before the native read (and on stock hosts) it stays hidden.
    assert!(!offered(Reach::Online, mic_only_answer(false)));
    assert!(!offered(Reach::Offline, mic_only_answer(true)));
    assert!(!offered(Reach::Online, files::tests::native_answer()));
    assert!(!offered(Reach::Online, sleep_answer(true)));
}

/// An LG TV has no files to pick and no microphone; the PC offers both.
#[test]
fn a_tv_offers_neither_files_nor_microphone_only_on_a_pc() {
    let mut f = Frames::with(
        record("PC", true, false),
        Reach::Online,
        Some(mic_only_answer(true)),
        Vec::new(),
    );
    let main = crate::ui::dialogs::HostMenuPage::Main(None);
    let offered = |f: &Frames| {
        let options = f.l.menu_options(main, &f.hosts.list[0]);
        [HostOption::Files, HostOption::MicOnly].map(|o| options.contains(&o))
    };
    assert_eq!(offered(&f), [true; 2]);
    f.l.tv = true;
    assert_eq!(offered(&f), [false; 2]);
    assert!(
        f.l.menu_options(main, &f.hosts.list[0])
            .contains(&HostOption::OpenLibrary)
    );
}

// ---- A PC's details page. ----

/// The details page says what the remote test tells the user, not how it works, and has no
/// jargon about ports.
#[test]
fn the_details_page_says_what_the_remote_test_gives() {
    let f = details(Reach::Online, "SUNSHINE_SERVER_FREE", RUBYLIGHT);
    assert!(
        shows(
            &f,
            "Checks whether this PC answers from the network you are on now, for example away from home. It does not start a stream."
        ),
        "{:?}",
        f.drawn
    );
    assert!(
        !f.drawn
            .iter()
            .any(|t| t.contains("HTTPS requests") || t.contains("web UI port")),
        "{:?}",
        f.drawn
    );
}

#[test]
fn the_details_page_shows_what_the_pc_offers_not_its_brand() {
    let f = details(Reach::Online, "SUNSHINE_SERVER_FREE", RUBYLIGHT);
    // The address sits inside the web UI card, under its description.
    let in_card = f.drawn.iter().any(|t| {
        t.starts_with("Manage the PC’s apps")
            && t.ends_with(
                "
https://192.0.2.7:47990",
            )
    });
    assert!(
        shows(&f, "Rubylight 3.0.0") && shows(&f, "Open in browser") && in_card,
        "{:?}",
        f.drawn
    );
    assert!(shows(&f, "Test this PC"));
    let f = details(
        Reach::Online,
        "SUNSHINE_SERVER_FREE",
        "<Permission>1</Permission>",
    );
    assert!(
        shows(&f, "Apollo-compatible streaming app") && shows(&f, "Open in browser"),
        "a known host has a web UI: {:?}",
        f.drawn
    );
    // A stock host: the generic details and the check, no web UI.
    let f = details(Reach::Online, "MJOLNIR_STATE_FREE", "");
    assert!(
        shows(&f, "NVIDIA GameStream") && shows(&f, "Test this PC"),
        "{:?}",
        f.drawn
    );
    assert!(!shows(&f, "Open in browser"));
    let f = details(Reach::Online, "SUNSHINE_SERVER_FREE", "");
    assert!(
        shows(&f, "Moonlight-compatible streaming app") && !shows(&f, "Open in browser"),
        "an unknown host's web UI is not guessed"
    );
    let f = details(Reach::Offline, "SUNSHINE_SERVER_FREE", RUBYLIGHT);
    assert!(
        !shows(&f, "Open in browser"),
        "an offline PC's web UI cannot be reached"
    );
    // A saved address no browser opens: no button, and the page says why.
    let mut record = record("uid", true, false);
    record.address = "fe80::1%12".into();
    let mut f = Frames::with(
        record,
        Reach::Online,
        Some(host_answer("SUNSHINE_SERVER_FREE", RUBYLIGHT)),
        Vec::new(),
    );
    f.l.open(Screen::HostDetails(f.hosts.list[0].id));
    f.settle();
    assert!(
        !shows(&f, "Open in browser") && f.drawn.iter().any(|t| t.contains("zone ID (fe80::1%12)")),
        "{:?}",
        f.drawn
    );
    let commands = f.press(Key::Enter);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::RemoteCheck(_))),
        "the check is the first item then"
    );
}

#[test]
fn the_details_page_shows_shared_folders_and_co_op_once_the_native_read_offers_them() {
    use crate::hosts::tests::{
        NATIVE_EXTRAS, info_lands, native_caps, native_info, native_lands, stock_info,
    };
    let rows = |f: &Frames| {
        [
            shows(f, "Shared folders") && shows(f, "Browse"),
            shows(f, "Co-op") && shows(f, "Show sessions"),
        ]
    };
    let mut f = Frames::with(
        record("uid", true, false),
        Reach::Online,
        Some(native_info()),
        Vec::new(),
    );
    f.size = vec2(1280.0, 12000.0);
    let id = f.hosts.list[0].id;
    f.l.open(Screen::HostDetails(id));
    f.settle();
    assert_eq!(
        rows(&f),
        [false; 2],
        "nothing is offered before the native read: {:?}",
        f.drawn
    );
    native_lands(&mut f.hosts, id, native_caps(NATIVE_EXTRAS, true));
    f.settle();
    assert_eq!(rows(&f), [true; 2], "{:?}", f.drawn);
    info_lands(&mut f.hosts, id, native_info());
    f.settle();
    assert_eq!(rows(&f), [true; 2], "the next poll keeps them");
    f.l.tv = true;
    f.settle();
    assert_eq!(
        rows(&f),
        [false, true],
        "a TV has no files to share: {:?}",
        f.drawn
    );
    // A host without the native API: no rows, even with a native read from before.
    let mut f = Frames::with(
        record("uid", true, false),
        Reach::Online,
        Some(stock_info()),
        Vec::new(),
    );
    f.size = vec2(1280.0, 12000.0);
    let id = f.hosts.list[0].id;
    f.l.open(Screen::HostDetails(id));
    native_lands(&mut f.hosts, id, native_caps(NATIVE_EXTRAS, true));
    f.settle();
    assert!(
        shows(&f, "Test this PC"),
        "the page is drawn: {:?}",
        f.drawn
    );
    assert_eq!(rows(&f), [false; 2], "{:?}", f.drawn);
}

#[test]
fn the_details_page_lists_co_op_sessions_only_where_the_pc_offers_them_and_joins_a_free_slot() {
    use crate::coop_page::tests::{Fake, api, waker};
    use rubylight_native_api::error::ErrorCode;
    let native = "<NativeApiVersion>1</NativeApiVersion>";
    let mut f = details(Reach::Online, "SUNSHINE_SERVER_FREE", native);
    f.size = vec2(1280.0, 12000.0);
    f.settle();
    assert!(
        !shows(&f, "Co-op"),
        "a PC that has not said it offers co-op shows none: {:?}",
        f.drawn
    );
    let offer = |f: &mut Frames, coop_offered: bool| {
        let info = f.hosts.list[0].info.as_mut().unwrap();
        let evidence = info.capabilities.evidence().unwrap().clone();
        info.capabilities = nightjar_policy::http::HostCapabilities::from_evidence(
            nightjar_policy::http::Evidence {
                native_capabilities: true,
                coop_offered,
                ..evidence
            },
        );
        f.settle();
    };
    offer(&mut f, false);
    assert!(!shows(&f, "Co-op"), "a PC without co-op shows none");
    offer(&mut f, true);
    assert!(
        shows(&f, "Co-op") && shows(&f, "Show sessions"),
        "{:?}",
        f.drawn
    );
    let id = f.hosts.list[0].id;
    let commands = click_text(&mut f, "Show sessions");
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::Coop(h) if *h == id)),
        "Show sessions opens the list"
    );
    // The list as main opens it: the sessions, the free slot, then a join that launches.
    let fake = Arc::new(Fake {
        app_id: 1234567,
        ..Fake::default()
    });
    f.l.coop.open(id, fake.clone(), waker());
    // Frames until the answers are in, as the waker would bring them; what they asked for.
    let listed = |f: &mut Frames| {
        let mut commands = Vec::new();
        for _ in 0..500 {
            commands.extend(f.frame(Vec::new()));
            if f.l
                .coop
                .state_for(id)
                .is_some_and(|open| !open.loading && open.joining.is_none())
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        commands.extend(f.settle());
        commands
    };
    let mut commands = listed(&mut f);
    assert!(
        shows(&f, "Portal 2")
            && f.drawn.iter().any(|t| t.contains("Free slots: 1"))
            && shows(&f, "Player 1: Fold7")
            && shows(&f, "Player 2: Free"),
        "{:?}",
        f.drawn
    );
    assert!(shows(&f, "Portal 2 (Co-op)") && shows(&f, "Up to 2 players"));
    assert!(shows(
        &f,
        "The first device to join is Player 1. Use the first controller on this device. Keyboard and mouse stay on the PC."
    ));
    commands.extend(click_text(&mut f, "Join"));
    commands.extend(listed(&mut f));
    let launches: Vec<_> = commands
        .iter()
        .filter_map(|c| match c {
            Command::Launch { host, app, resume } => Some((*host, *app, *resume)),
            _ => None,
        })
        .collect();
    assert_eq!(
        launches,
        [(id, 1234567, false)],
        "the join launches the session's entry once"
    );
    assert!(
        shows(&f, "Player 2: This device")
            && shows(&f, "Resume")
            && shows(&f, "Joined Portal 2 as player 2. Starting the stream…"),
        "{:?}",
        f.drawn
    );
    // A refusal is drawn with the PC's own words, and launches nothing.
    let fake = Arc::new(Fake {
        refuse: Some(api(
            403,
            ErrorCode::PermissionRequired,
            "Turn on “Can join co-op games” for this device in the Rubylight console.",
        )),
        ..Fake::default()
    });
    f.l.coop.open(id, fake, waker());
    let mut commands = listed(&mut f);
    commands.extend(click_text(&mut f, "Join"));
    commands.extend(listed(&mut f));
    assert!(
        !commands.iter().any(|c| matches!(c, Command::Launch { .. })),
        "a refused join launches nothing"
    );
    assert!(
        shows(
            &f,
            "This device may not join co-op sessions on this PC.\nTurn on “Can join co-op games” for this device in the Rubylight console."
        ),
        "{:?}",
        f.drawn
    );
}

#[test]
fn a_sections_browser_takes_the_focus_of_the_button_that_opened_it_and_gives_it_back() {
    use crate::coop_page::tests::{Fake, waker};
    use crate::hosts::tests::{NATIVE_EXTRAS, native_caps, native_info, native_lands};
    let mut f = Frames::with(
        record("uid", true, false),
        Reach::Online,
        Some(native_info()),
        Vec::new(),
    );
    f.size = vec2(1280.0, 12000.0);
    f.l.input_source = crate::input_source::InputSource::Pad(crate::glyphs::Style::Xbox);
    let id = f.hosts.list[0].id;
    native_lands(&mut f.hosts, id, native_caps(NATIVE_EXTRAS, true));
    f.l.open(Screen::HostDetails(id));
    f.l.restore_key = Some("coop".into());
    f.settle();
    assert!(focus_shows(&f, "Show sessions"));
    let commands = f.press(Key::Enter);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::Coop(pc) if *pc == id))
    );
    f.l.coop.open(id, Arc::new(Fake::default()), waker());
    for _ in 0..500 {
        f.settle();
        if f.l.coop.state_for(id).is_some_and(|open| !open.loading) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    f.settle();
    assert!(focus_shows(&f, "Refresh"), "{:?}", f.l.focused_key);
    f.press(Key::ArrowRight);
    assert!(focus_shows(&f, "Close"));
    f.press(Key::Enter);
    assert!(focus_shows(&f, "Show sessions"), "{:?}", f.l.focused_key);
}

#[test]
fn focus_on_the_web_ui_moves_to_the_check_when_the_pc_goes_away() {
    let mut f = details(Reach::Online, "SUNSHINE_SERVER_FREE", RUBYLIGHT);
    let id = f.hosts.list[0].id;
    assert!(
        focus_shows(&f, "Open in browser"),
        "the web UI is the first item"
    );
    f.hosts.list[0].reach = Reach::Offline;
    f.settle();
    assert!(!shows(&f, "Open in browser"));
    assert!(
        focus_shows(&f, "Test this PC"),
        "the check has focus, not nothing"
    );
    assert!(
        f.press(Key::Enter)
            .iter()
            .any(|c| matches!(c, Command::RemoteCheck(h) if *h == id))
    );

    // Start, then Back: the page comes back without the item it remembers.
    let mut f = details(Reach::Online, "SUNSHINE_SERVER_FREE", RUBYLIGHT);
    f.l.open_settings();
    f.settle();
    assert_eq!(f.l.screen, Screen::Settings);
    f.hosts.list[0].reach = Reach::Unknown;
    f.frame(tap_key(Key::Escape).to_vec());
    assert_eq!(f.l.screen, Screen::HostDetails(id));
    assert!(
        focus_shows(&f, "Test this PC"),
        "the check takes focus on the frame Back lands, not one later"
    );
    f.settle();
    assert!(focus_shows(&f, "Test this PC"));
}

#[test]
fn view_details_opens_the_page_and_back_returns_to_the_card() {
    let mut f = Frames::with(
        record("uid", true, false),
        Reach::Online,
        Some(host_answer("SUNSHINE_SERVER_FREE", RUBYLIGHT)),
        Vec::new(),
    );
    let card = f.ctx.memory(|m| m.focused());
    f.press(Key::F2);
    f.select_pc_option(HostOption::Manage);
    f.select_pc_option(HostOption::Details);
    assert_eq!(f.l.screen, Screen::HostDetails(f.hosts.list[0].id));
    // The web UI is the first item; Enter opens it.
    let commands = f.press(Key::Enter);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::OpenWebUi(url) if url == "https://192.0.2.7:47990"))
    );
    f.press(Key::Escape);
    assert_eq!(f.l.screen, Screen::Hosts);
    assert_eq!(
        f.ctx.memory(|m| m.focused()),
        card,
        "the card that opened it has focus again"
    );
}

#[test]
fn the_remote_check_runs_shows_its_measurements_and_errors_verbatim() {
    let mut f = details(Reach::Online, "MJOLNIR_STATE_FREE", "");
    let id = f.hosts.list[0].id;
    // Without a web UI the check is the first item.
    let commands = f.press(Key::Enter);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::RemoteCheck(h) if *h == id)),
        "Test asks the app to start it"
    );
    let probe = FakeProbe::answering(relay_check());
    f.l.remote
        .start(id, probe.clone(), "uid".into(), Arc::new(|| {}));
    f.settle();
    assert!(
        shows(&f, "Checking your paired PC…") && shows(&f, "Cancel"),
        "{:?}",
        f.drawn
    );
    probe.release();
    finish_check(&mut f);
    assert!(
        f.drawn
            .iter()
            .any(|t| t.starts_with("The paired PC responded on this network.")),
        "{:?}",
        f.drawn
    );
    for text in ["Relay (DERP)", "12.0 ms", "2.0 ms", "20 %", "Test this PC"] {
        assert!(shows(&f, text), "{text}: {:?}", f.drawn);
    }

    // A failure says what the client said, word for word.
    let refused = std::io::Error::new(
        std::io::ErrorKind::ConnectionRefused,
        "No connection could be made (os error 10061)",
    );
    let probe = FakeProbe::answering(Ok(nightjar_policy::http::RemoteCheck {
        outcome: nightjar_policy::http::RemoteOutcome::Unreachable(
            nightjar_policy::http::Error::Io(refused),
        ),
        stats: Default::default(),
    }));
    f.l.remote
        .start(id, probe.clone(), "uid".into(), Arc::new(|| {}));
    probe.release();
    finish_check(&mut f);
    assert!(
        shows(&f, "No connection could be made (os error 10061)"),
        "{:?}",
        f.drawn
    );
    assert!(
        f.drawn
            .iter()
            .any(|t| t.starts_with("The paired PC could not be verified."))
    );
    assert!(!shows(&f, "Relay (DERP)"), "the last check's route is gone");
}

#[test]
fn a_pcs_page_says_before_leaving_home_whether_it_is_ready_for_playing_away() {
    use nightjar_policy::away::{Advice, Readiness};
    let mut f = details(Reach::Online, "MJOLNIR_STATE_FREE", "");
    let says = |f: &Frames, words: &str| f.drawn.iter().any(|t| t.contains(words));
    for (readiness, words) in [
        (Readiness::Ready, "Ready to play away from home"),
        (Readiness::TurnOnHere, "that’s off on this device"),
        (Readiness::TurnOnPc, "under Settings › Network"),
        (Readiness::ConnectAtHome, "once on your home network"),
        (Readiness::NotOffered, "such as Tailscale"),
        (
            Readiness::AddressChosen,
            "Set Connection address to Automatic",
        ),
    ] {
        f.hosts.list[0].away_readiness = Some(readiness);
        f.settle();
        assert!(says(&f, words), "{words}: {:?}", f.drawn);
    }
    // From another network what to do now comes first, but not the advice to open this page.
    f.hosts.list[0].reach = Reach::Offline;
    f.hosts.list[0].away_readiness = Some(Readiness::Ready);
    f.hosts.list[0].away_advice = Some(Advice::PcSilent);
    f.settle();
    assert!(says(&f, "didn’t answer over the internet") && !says(&f, "Ready to play"));
    f.hosts.list[0].away_readiness = Some(Readiness::TurnOnPc);
    f.hosts.list[0].away_advice = Some(Advice::SetUpAtHome);
    f.settle();
    assert!(says(&f, "under Settings › Network") && !says(&f, "Once you’re home"));
}

#[test]
fn a_check_over_the_internet_names_that_path_and_not_a_missing_vpn_route() {
    let mut f = details(Reach::Online, "MJOLNIR_STATE_FREE", "");
    let id = f.hosts.list[0].id;
    f.hosts.list[0].path_override = Some(nightjar_policy::internet_path::InternetPath::Punched);
    let probe = FakeProbe::answering(relay_check());
    f.l.remote
        .start(id, probe.clone(), "uid".into(), Arc::new(|| {}));
    probe.release();
    finish_check(&mut f);
    assert!(shows(&f, "Internet (direct path)"), "{:?}", f.drawn);
    assert!(!shows(&f, "Relay (DERP)") && !f.drawn.iter().any(|t| t.starts_with("Tailscale")));
}

/// With two PCs' pages on the trail (PC 1's details, PC 2's games, PC 2's details), Settings
/// over the newest keeps PC 2's check and Files page, not PC 1's.
#[test]
fn settings_over_the_newest_pc_page_keeps_that_pcs_check_and_files() {
    let mut f = details(Reach::Online, "MJOLNIR_STATE_FREE", "");
    let first = f.hosts.list[0].id;
    let second = first + 1;
    let probe = FakeProbe::answering(relay_check());
    f.l.remote
        .start(second, probe.clone(), "uid".into(), Arc::new(|| {}));
    let downloads = files::tests::Folder::new("newest-pc");
    f.l.files.page = Some(files::Page::new(
        second,
        files::tests::fake(true, true),
        Some(&files::tests::native_answer()),
        {
            let dir = downloads.0.clone();
            move || Ok(dir)
        },
        Arc::new(|| {}),
    ));
    f.l.trail.push((Screen::HostDetails(first), None));
    f.l.trail.push((Screen::Files(first), None));
    f.l.trail.push((Screen::Apps(second), None));
    f.l.trail.push((Screen::HostDetails(second), None));
    f.l.trail.push((Screen::Files(second), None));
    f.l.go(Screen::Settings);
    f.settle();
    assert_eq!(
        probe.cancels.load(Ordering::SeqCst),
        0,
        "PC 2's check was cancelled"
    );
    assert!(f.l.remote.running(), "PC 2's check is gone");
    assert!(
        f.l.files
            .page
            .as_ref()
            .is_some_and(|page| page.host == second),
        "PC 2's Files page is gone"
    );
}

#[test]
fn cancel_and_leaving_the_page_stop_the_check() {
    let mut f = details(Reach::Online, "MJOLNIR_STATE_FREE", "");
    let id = f.hosts.list[0].id;
    let probe = FakeProbe::answering(relay_check());
    f.l.remote
        .start(id, probe.clone(), "uid".into(), Arc::new(|| {}));
    f.settle();
    // The button with focus is Cancel now.
    let commands = f.press(Key::Enter);
    assert!(
        !commands
            .iter()
            .any(|c| matches!(c, Command::RemoteCheck(_)))
    );
    assert_eq!(
        probe.cancels.load(Ordering::SeqCst),
        1,
        "the requests in flight are cancelled"
    );
    assert!(
        shows(
            &f,
            "Test cancelled. No PC or network settings were changed."
        ),
        "{:?}",
        f.drawn
    );
    assert!(!f.l.remote.running());

    let probe = FakeProbe::answering(relay_check());
    f.l.remote
        .start(id, probe.clone(), "uid".into(), Arc::new(|| {}));
    f.settle();
    f.press(Key::Escape);
    assert_eq!(f.l.screen, Screen::Hosts);
    assert_eq!(
        probe.cancels.load(Ordering::SeqCst),
        1,
        "leaving the page cancels it"
    );
    assert!(!f.l.remote.running() && f.l.remote.state.is_none());
    f.l.open(Screen::HostDetails(id));
    f.settle();
    assert!(
        !shows(
            &f,
            "Test cancelled. No PC or network settings were changed."
        ),
        "the page opens fresh"
    );
}

#[test]
fn the_pin_screen_does_not_stop_checks_from_being_polled() {
    let mut f = details(Reach::Online, "MJOLNIR_STATE_FREE", "");
    let id = f.hosts.list[0].id;
    let probe = FakeProbe::answering(relay_check());
    f.l.remote
        .start(id, probe.clone(), "uid".into(), Arc::new(|| {}));
    f.settle();
    // The app locks with the check in flight, and the page under the lock screen is left.
    let dir = std::env::temp_dir().join(format!("nightjar-ui-pin-poll-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let store = crate::pin_ui::open_store(&dir);
    store.set_pin(b"1234").unwrap();
    store.set_mode(crate::pin_lock::Mode::App);
    store.flush();
    f.l.pin = Some(crate::pin_ui::PinLock::with_store(store));
    f.l.screen = Screen::Hosts;
    f.l.trail.clear();
    f.settle();
    assert!(f.l.pin.as_ref().unwrap().app_locked());
    assert_eq!(
        probe.cancels.load(Ordering::SeqCst),
        1,
        "leaving the page cancels its check under the lock too"
    );
    assert!(!f.l.remote.running());
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn settings_opened_over_the_page_keep_its_check() {
    let mut f = details(Reach::Online, "MJOLNIR_STATE_FREE", "");
    let id = f.hosts.list[0].id;
    let probe = FakeProbe::answering(relay_check());
    f.l.remote
        .start(id, probe.clone(), "uid".into(), Arc::new(|| {}));
    probe.release();
    finish_check(&mut f);
    assert!(shows(&f, "Relay (DERP)"), "{:?}", f.drawn);
    // Start, then Back: the result is still there.
    f.l.open_settings();
    f.settle();
    assert_eq!(f.l.screen, Screen::Settings);
    f.press(Key::Escape);
    assert_eq!(f.l.screen, Screen::HostDetails(id));
    assert!(
        shows(&f, "Relay (DERP)"),
        "the result survives Settings: {:?}",
        f.drawn
    );

    // A running check goes on meanwhile and reports on the page.
    let probe = FakeProbe::answering(relay_check());
    f.l.remote
        .start(id, probe.clone(), "uid".into(), Arc::new(|| {}));
    f.settle();
    f.l.open_settings();
    f.settle();
    assert!(
        f.l.remote.running() && probe.cancels.load(Ordering::SeqCst) == 0,
        "Settings do not cancel it"
    );
    f.press(Key::Escape);
    assert!(shows(&f, "Checking your paired PC…"), "{:?}", f.drawn);
    probe.release();
    finish_check(&mut f);
    assert!(shows(&f, "Relay (DERP)"), "{:?}", f.drawn);

    // Settings that replace the page (PCs from there) leave it: the check is cancelled.
    let probe = FakeProbe::answering(relay_check());
    f.l.remote
        .start(id, probe.clone(), "uid".into(), Arc::new(|| {}));
    f.l.open_settings();
    f.settle();
    f.l.switch(Screen::Hosts);
    f.settle();
    assert_eq!(probe.cancels.load(Ordering::SeqCst), 1);
    assert!(!f.l.remote.running() && f.l.remote.state.is_none());
}

#[test]
fn at_150_percent_in_german_the_details_page_fits_the_width() {
    let mut f = details(Reach::Online, "SUNSHINE_SERVER_FREE", RUBYLIGHT);
    fit_150(&mut f);
    let id = f.hosts.list[0].id;
    let mut failed = crate::host_page::report(Err(nightjar_policy::http::Error::NotPaired));
    failed.error = Some(
        "A rather long error the host gave, word for word, about why it did not answer".into(),
    );
    for state in [
        None,
        Some(CheckState::Running),
        Some(CheckState::Cancelled),
        Some(CheckState::Done(crate::host_page::report(relay_check()))),
        Some(CheckState::Done(failed)),
    ] {
        let name = format!("{state:?}");
        f.l.remote.state = state.map(|s| (id, s));
        f.settle();
        assert!(
            shows(&f, "Im Browser öffnen"),
            "German is in use: {:?}",
            f.drawn
        );
        assert_fits(&f, &format!("details page, {name}"), false);
    }
}

/// When the PC's sleep offer arrives, nothing moves: Cancel keeps its place and the focus, so
/// a click or Enter meant for Cancel never puts the PC to sleep.
#[test]
fn the_sleep_offer_arriving_moves_nothing_under_cancel() {
    let mut f = every_state()
        .into_iter()
        .find(|s| s.name == "can sleep")
        .unwrap()
        .frames();
    let id = f.hosts.list[0].id;
    f.l.dialog = Dialog::ConfirmSleep {
        host: id,
        ask: 1,
        name: "PC".into(),
        offer: None,
        both: false,
    };
    f.l.focus_dialog = true;
    f.settle();
    let state = |f: &Frames| {
        let cancel = f
            .placed
            .iter()
            .find(|(t, ..)| t == "Cancel")
            .map(|p| p.1)
            .expect("Cancel");
        let sleep = f
            .placed
            .iter()
            .find(|(t, ..)| t == "Sleep PC")
            .map(|p| p.1)
            .expect("Sleep PC is there from the start");
        let focus = f
            .ctx
            .memory(|m| m.focused())
            .and_then(|id| f.ctx.read_response(id))
            .map(|r| r.rect)
            .expect("a focus");
        (cancel, sleep, focus)
    };
    let (cancel, sleep, focus) = state(&f);
    assert!(
        focus.contains(cancel.center()),
        "Cancel has the focus: {focus:?} {cancel:?}"
    );
    f.l.sleep_answered(
        id,
        1,
        "PC",
        false,
        Ok(SleepStep::Offer {
            token: "tok".into(),
            at: Handed::now(),
        }),
    );
    f.settle();
    assert_eq!(
        state(&f),
        (cancel, sleep, focus),
        "Cancel, Sleep PC and the focus stay put"
    );
    f.frame(vec![egui::Event::PointerMoved(cancel.center())]);
    let commands = f.click_at(cancel.center(), egui::PointerButton::Primary);
    assert!(
        !commands.iter().any(|c| matches!(c, Command::Sleep { .. })) && f.no_dialog(),
        "the click cancels"
    );
}

/// Whichever of `lines` shows is in the warnings' colour, not the ink of the text around it.
fn assert_warns(f: &Frames, lines: &[&str]) {
    let inks: Vec<_> = f
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if lines.contains(&text.galley.text()) => {
                Some(text.galley.job.sections[0].format.color)
            }
            _ => None,
        })
        .collect();
    let shown = lines.iter().filter(|line| shows(f, line)).count();
    assert_eq!(inks, vec![*crate::theme::ERROR; shown]);
}

#[test]
fn power_confirmations_explain_when_this_device_cannot_wake_the_pc() {
    let off = "Wake-on-LAN is turned off in Settings.";
    let button = "Once off, this PC may only start with its power button.";
    let can_wake = "The PC sleeps only while no app or stream runs on it. Wake it with Wake up.";
    let condition = "The PC can sleep only when no app or stream is running.";
    for (mac, enabled) in [(true, true), (true, false), (false, true)] {
        let mut f = Frames::new(record("PC", true, mac), Reach::Online);
        f.l.settings.wake_on_lan = enabled;
        let host = f.hosts.list[0].id;
        f.l.ask(Dialog::ConfirmSleep {
            host,
            ask: 1,
            name: "PC".into(),
            offer: None,
            both: false,
        });
        f.settle();
        assert_eq!(shows(&f, can_wake), enabled && mac);
        assert_eq!(shows(&f, condition), !enabled || !mac);
        assert_eq!(shows(&f, off), !enabled);
        assert_eq!(shows(&f, button), !mac);
        assert_warns(&f, &[off, button]);
        assert!(focus_shows(&f, "Cancel"));
        for action in [PcPower::Hibernate, PcPower::ShutDown, PcPower::Restart] {
            f.l.ask(Dialog::ConfirmPcPower {
                host,
                ask: 2,
                name: "PC".into(),
                action,
                offer: None,
            });
            f.settle();
            let cancel = f
                .ctx
                .memory(|m| m.focused())
                .and_then(|id| f.ctx.read_response(id))
                .unwrap()
                .rect;
            f.l.pc_power_answered(
                host,
                2,
                "PC",
                action,
                false,
                Ok(PcPowerStep::Offer {
                    token: "tok".into(),
                    at: Handed::now(),
                    wake_from_off: true,
                }),
            );
            f.settle();
            assert!(focus_shows(&f, "Cancel"));
            assert_eq!(
                f.ctx
                    .memory(|m| m.focused())
                    .and_then(|id| f.ctx.read_response(id))
                    .unwrap()
                    .rect,
                cancel
            );
            assert_eq!(shows(&f, off), !enabled && action != PcPower::Restart);
            assert_eq!(shows(&f, button), !mac && action != PcPower::Restart);
            assert_warns(&f, &[off, button]);
            assert!(f.press(Key::Enter).is_empty() && f.no_dialog());
        }
    }
}

/// Restart PC and Shut down PC confirm as Sleep PC does: Cancel has the focus and keeps its
/// place when the offer arrives; a shutdown warns when the PC may not wake from off; only the
/// confirm button spends the token.
#[test]
fn restart_and_shut_down_wait_for_the_offer_keep_cancel_focused_and_warn_before_an_unwakeable_shutdown()
 {
    const NO_WAKE: &str = "Once off, this PC may only start with its power button.";
    for (action, label, wake_from_off) in [
        (PcPower::Restart, "Restart", false),
        (PcPower::ShutDown, "Shut down", true),
        (PcPower::ShutDown, "Shut down", false),
    ] {
        let mut f = every_state()
            .into_iter()
            .find(|s| s.name == "power")
            .unwrap()
            .frames();
        f.hosts.list[0].record.mac = record("Power", true, true).mac;
        let id = f.hosts.list[0].id;
        f.l.dialog = Dialog::ConfirmPcPower {
            host: id,
            ask: 1,
            name: "PC".into(),
            action,
            offer: None,
        };
        f.l.focus_dialog = true;
        f.settle();
        let place = |f: &Frames, text: &str| {
            f.placed
                .iter()
                .find(|(t, ..)| t == text)
                .map(|p| p.1)
                .unwrap_or_else(|| panic!("{text}"))
        };
        let cancel = place(&f, "Cancel");
        let go = place(&f, label);
        let focus = f
            .ctx
            .memory(|m| m.focused())
            .and_then(|id| f.ctx.read_response(id))
            .map(|r| r.rect)
            .expect("a focus");
        assert!(
            focus.contains(cancel.center()),
            "{label}: Cancel has the focus"
        );
        // Waiting: the button is off and a click on it does nothing.
        let commands = f.click_at(go.center(), egui::PointerButton::Primary);
        assert!(
            !commands
                .iter()
                .any(|c| matches!(c, Command::PcPower { .. })),
            "{label}: nothing to spend yet"
        );

        f.l.pc_power_answered(
            id,
            1,
            "PC",
            action,
            false,
            Ok(PcPowerStep::Offer {
                token: "tok".into(),
                at: Handed::now(),
                wake_from_off,
            }),
        );
        f.settle();
        assert_eq!(
            (place(&f, "Cancel"), place(&f, label)),
            (cancel, go),
            "{label}: nothing moves"
        );
        let warned = f.drawn.iter().any(|t| t == tr(NO_WAKE));
        assert_eq!(
            warned,
            action == PcPower::ShutDown && !wake_from_off,
            "{label}, wake from off {wake_from_off}"
        );
        let commands = f.click_at(go.center(), egui::PointerButton::Primary);
        assert!(
            commands.iter().any(|c| matches!(c, Command::PcPower { action: a, token, .. } if *a == action && token == "tok")) && f.no_dialog(),
            "{label}: confirmed spends the token"
        );
    }
    // A refusal arriving for the dialog shows the host's words.
    let mut f = every_state()
        .into_iter()
        .find(|s| s.name == "power")
        .unwrap()
        .frames();
    let id = f.hosts.list[0].id;
    f.l.dialog = Dialog::ConfirmPcPower {
        host: id,
        ask: 1,
        name: "PC".into(),
        action: PcPower::Restart,
        offer: None,
    };
    f.l.pc_power_answered(
        id,
        1,
        "PC",
        PcPower::Restart,
        false,
        Err("TV is streaming from this PC.".into()),
    );
    assert!(
        matches!(&f.l.dialog, Dialog::Message { body, .. } if body == "TV is streaming from this PC.")
    );
    // After the 202: Windows' refusal is a failure, a timeout only that the PC may still go.
    let late = |action, result| {
        let mut f = every_state()
            .into_iter()
            .find(|s| s.name == "power")
            .unwrap()
            .frames();
        let id = f.hosts.list[0].id;
        f.l.pc_power_answered(id, 1, "PC", action, true, result);
        match std::mem::replace(&mut f.l.dialog, Dialog::None) {
            Dialog::Message { title, body, .. } => (title, body),
            _ => panic!("a message"),
        }
    };
    let unanswered =
        "Windows did not confirm the request in time; the PC may still restart: process timed out";
    assert_eq!(
        late(
            PcPower::Restart,
            Ok(PcPowerStep::Unconfirmed(unanswered.into()))
        ),
        ("PC may still restart".into(), unanswered.into())
    );
    assert_eq!(
        late(
            PcPower::ShutDown,
            Ok(PcPowerStep::Unconfirmed(unanswered.into()))
        )
        .0,
        "PC may still shut down"
    );
    assert_eq!(
        late(
            PcPower::Restart,
            Err("Windows refused to restart the PC: no (exit code 1191)".into())
        )
        .0,
        "Could not restart PC"
    );
}

#[test]
fn connection_test_judges_configured_stream_mode_bitrate() {
    let mut f = Frames::new(record("Desk", true, false), Reach::Online);
    f.l.settings = Settings {
        width: 3840,
        height: 2160,
        fps: 120,
        bitrate_kbps: 0,
        ..Settings::default()
    };
    let expected = crate::stream_types::stream_mode(&f.l.settings, f.l.display).3;
    let baseline_1080p60 = crate::stream_types::stream_mode(
        &Settings {
            width: 1920,
            height: 1080,
            fps: 60,
            bitrate_kbps: 0,
            ..Settings::default()
        },
        f.l.display,
    )
    .3;
    assert_eq!(f.l.stream_bitrate_kbps(&f.hosts, None), expected);
    assert!(
        expected > baseline_1080p60,
        "4K120 bitrate ({expected}) must exceed 1080p60 ({baseline_1080p60})"
    );
}

/// One clip on the PC; deletions are counted.
#[derive(Default)]
struct OneClip {
    deleted: std::sync::Mutex<Vec<String>>,
    lists: std::sync::atomic::AtomicUsize,
    finished: std::sync::Mutex<Option<rubylight_native_api::dvr::ClipSummary>>,
}

impl DvrClipSource for OneClip {
    fn list(
        &self,
        _limit: u32,
        _cursor: Option<&str>,
    ) -> Result<rubylight_native_api::dvr::ClipList, String> {
        use rubylight_native_api::dvr::{ClipKind, ClipList, ClipSummary};
        self.lists.fetch_add(1, Ordering::SeqCst);
        let mut clips: Vec<_> = self.finished.lock().unwrap().clone().into_iter().collect();
        clips.push(ClipSummary {
            id: "clip-001".into(),
            app_title: "Racing Game".into(),
            created_unix_ms: 1_764_158_400_000,
            duration_ms: 30_000,
            width: 1920,
            height: 1080,
            fps: 60.0,
            codec: "hevc".into(),
            hdr: false,
            container: "mp4".into(),
            size_bytes: 42_000_000,
            kind: ClipKind::Replay,
            recovered: false,
        });
        Ok(ClipList {
            clips,
            next_cursor: None,
            quota_used_bytes: 42_000_000,
            quota_limit_bytes: 20_000_000_000,
        })
    }
    fn download(
        &self,
        _id: &str,
        dest: &std::path::Path,
        _progress: &mut dyn FnMut(u64, u64),
    ) -> Result<(std::path::PathBuf, u64), String> {
        Ok((dest.to_path_buf(), 42_000_000))
    }
    fn delete(&self, id: &str) -> Result<(), String> {
        self.deleted.lock().unwrap().push(id.to_owned());
        Ok(())
    }
    fn cancel(&self) {}
}

/// The host's page with [`OneClip`] listed.
fn clips_page() -> (Frames, u64, Arc<OneClip>) {
    use crate::hosts::tests::{native_caps, native_info_with, native_lands};
    let mut f = Frames::with(
        record("uid", true, false),
        Reach::Online,
        Some(native_info_with("<StreamDvrVersion>1</StreamDvrVersion>")),
        Vec::new(),
    );
    f.size = vec2(1280.0, 6000.0);
    let id = f.hosts.list[0].id;
    let mut caps = native_caps(&["stream.dvr", "stream.dvr.download"], false);
    caps.capabilities.permissions.host_control = true;
    native_lands(&mut f.hosts, id, caps);
    f.l.open(Screen::HostDetails(id));
    let clips = Arc::new(OneClip::default());
    f.l.dvr_clips.open(
        id,
        clips.clone(),
        Ok(std::path::PathBuf::from("clips")),
        Arc::new(|| {}),
    );
    settle_until(&mut f, "Racing Game");
    (f, id, clips)
}

/// The clips answer from a thread of their own.
fn settle_until(f: &mut Frames, text: &str) {
    for _ in 0..200 {
        f.settle();
        if shows(f, text) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("{text} in {:?}", f.drawn);
}

#[test]
fn returning_to_home_shares_one_confirmed_clip_only_after_a_press() {
    for ios in [true, false] {
        let (mut f, id, source) = clips_page();
        f.l.ios = ios;
        f.l.go(Screen::Home);
        f.l.remember_clips(
            id,
            &f.hosts.list[0].record,
            "Racing Game",
            &["clip-001".into()],
            None,
        );
        assert!(
            f.frame(Vec::new())
                .iter()
                .any(|c| matches!(c, Command::DvrClips(pc) if *pc == id))
        );
        f.l.dvr_clips
            .open(id, source, Ok("clips".into()), Arc::new(|| {}));
        settle_until(&mut f, "New clips");
        assert!(shows(&f, "Share"));
        assert!(!f.l.dvr_clips.downloading());
        assert!(f.l.dvr_clips.state_for(id).unwrap().saved.is_none());
        let mut commands = click_text(&mut f, "Share");
        for _ in 0..200 {
            commands.extend(f.settle());
            if !f.l.dvr_clips.downloading() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        commands.extend(f.settle());
        let shares: Vec<_> = commands
            .iter()
            .filter_map(|c| match c {
                Command::ShareFile(path) => Some(path.as_path()),
                _ => None,
            })
            .collect();
        assert_eq!(shares.len(), 1);
        assert!(shares[0].ends_with("Racing Game-clip-001.mp4"));
        click_text(&mut f, "Close");
        f.settle();
        assert!(!shows(&f, "New clips"));
    }
}

fn returning_during_save(ios: bool, confirmed: &[String]) -> (Frames, u64, Arc<OneClip>) {
    let (mut f, id, _) = clips_page();
    f.l.ios = ios;
    f.l.go(Screen::Home);
    f.l.remember_clips(
        id,
        &f.hosts.list[0].record,
        "Racing Game",
        confirmed,
        Some((std::time::Duration::from_secs(60), 1)),
    );
    assert!(
        f.frame(Vec::new())
            .iter()
            .any(|c| matches!(c, Command::DvrClips(pc) if *pc == id))
    );
    let source = Arc::new(OneClip::default());
    f.l.dvr_clips
        .open(id, source.clone(), Ok("clips".into()), Arc::new(|| {}));
    for _ in 0..200 {
        let _ = f.l.dvr_clips.poll(Some(id));
        if !f.l.dvr_clips.state_for(id).unwrap().loading {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!f.l.dvr_clips.state_for(id).unwrap().loading);
    f.time += 1.5;
    f.settle();
    assert!(!shows(&f, "New clips"));
    assert_eq!(source.lists.load(Ordering::SeqCst), 1);
    (f, id, source)
}

#[test]
fn returning_during_a_recording_shows_one_prompt_including_the_final_clip() {
    for ios in [true, false] {
        let (mut f, id, source) = returning_during_save(ios, &["clip-001".into()]);
        let mut final_clip = f.l.dvr_clips.state_for(id).unwrap().clips[0].clone();
        final_clip.id = "clip-002".into();
        final_clip.kind = rubylight_native_api::dvr::ClipKind::Manual;
        final_clip.created_unix_ms = home::unix_now() * 1000 + 3000;
        *source.finished.lock().unwrap() = Some(final_clip);
        f.time += 3.0;
        settle_until(&mut f, "New clips");
        assert!(matches!(&f.l.dialog, Dialog::NewClips { ids, .. }
            if ids == &["clip-002", "clip-001"]));
        assert!(!f.l.dvr_clips.downloading());
        click_text(&mut f, "Close");
        f.time += 20.0;
        assert!(
            !f.settle()
                .iter()
                .any(|c| matches!(c, Command::DvrClips(_) | Command::ShareFile(_)))
        );
        assert!(!shows(&f, "New clips"));
        assert_eq!(source.lists.load(Ordering::SeqCst), 2);
    }
}

#[test]
fn a_finishing_clip_checks_once_more_or_stops_when_the_selected_pc_changes() {
    for change in ["none", "pairing", "page"] {
        let (mut f, id, source) = returning_during_save(false, &[]);
        match change {
            "pairing" => f.hosts.list[0].record.server_certificate = Some("new-pairing".into()),
            "page" => f.l.go(Screen::Apps(id + 1)),
            _ => {}
        }
        f.time += 3.0;
        for _ in 0..200 {
            assert!(
                !f.settle()
                    .iter()
                    .any(|c| matches!(c, Command::DvrClips(_) | Command::ShareFile(_)))
            );
            if f.l.returned_clips.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(f.l.returned_clips.is_none());
        f.time += 20.0;
        f.settle();
        assert!(!shows(&f, "New clips"));
        assert_eq!(
            source.lists.load(Ordering::SeqCst),
            if change == "none" { 2 } else { 1 }
        );
    }
}

#[test]
fn returning_to_a_replaced_or_unpaired_pc_cannot_fetch_or_offer_clips() {
    for replaced in [true, false] {
        let (mut f, id, _) = clips_page();
        f.l.go(Screen::Home);
        f.l.remember_clips(
            id,
            &f.hosts.list[0].record,
            "Racing Game",
            &["clip-001".into()],
            None,
        );
        if replaced {
            f.hosts.list[0].record.unique_id = "another-pc".into();
        } else {
            f.hosts.list[0].record.server_certificate = None;
        }
        assert!(
            !f.settle()
                .iter()
                .any(|c| matches!(c, Command::DvrClips(_) | Command::ShareFile(_)))
        );
        assert!(f.l.returned_clips.is_none());
        assert!(!shows(&f, "New clips"));
    }
}

#[test]
fn closing_new_clips_or_losing_pairing_cancels_an_undelivered_share() {
    for close in [true, false] {
        let (mut f, id, _) = clips_page();
        f.l.ask(Dialog::NewClips {
            host: id,
            uid: "uid".into(),
            certificate: "pem".into(),
            ids: vec!["clip-001".into()],
        });
        f.l.dvr_clips.share_clip(id, "clip-001");
        assert!(f.l.dvr_clips.downloading());
        if close {
            f.l.close_dialog();
        } else {
            f.hosts.list[0].record.server_certificate = None;
        }
        for _ in 0..200 {
            assert!(
                !f.settle()
                    .iter()
                    .any(|c| matches!(c, Command::ShareFile(_)))
            );
            if !f.l.dvr_clips.downloading() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!f.l.dvr_clips.downloading());
        assert!(f.l.dvr_clips.take_share(id).is_none());
    }
}

#[test]
fn game_clips_are_scoped_to_the_pcs_current_game_title() {
    use crate::hosts::tests::{info_lands, native_caps, native_lands};
    let mut f = home_with_games(2);
    let pc = &mut f.hosts.list[0];
    let id = pc.id;
    Arc::make_mut(pc.native.library.as_mut().unwrap()).games[0].title = "Racing Game".into();
    let xml = r#"<root status_code="200"><hostname>Desk</hostname><uniqueid>Desk</uniqueid>
        <HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>1</PairStatus>
        <currentgame>0</currentgame><state>SUNSHINE_SERVER_FREE</state>
        <RustHostVersion>3.0.0</RustHostVersion><NativeApiVersion>1</NativeApiVersion>
        <StreamDvrVersion>1</StreamDvrVersion><Permission>4294967295</Permission></root>"#;
    info_lands(
        &mut f.hosts,
        id,
        nightjar_policy::http::ServerInfo::parse(xml, 47989).unwrap(),
    );
    native_lands(
        &mut f.hosts,
        id,
        native_caps(&["stream.dvr", "stream.dvr.download"], false),
    );
    f.l.go(Screen::Game {
        host: id,
        app: 1000,
    });
    assert!(
        f.settle()
            .iter()
            .any(|c| matches!(c, Command::DvrClips(pc) if *pc == id))
    );
    f.l.dvr_clips.open(
        id,
        Arc::new(OneClip::default()),
        Ok("clips".into()),
        Arc::new(|| {}),
    );
    settle_until(&mut f, "Share");
    f.l.go(Screen::Game {
        host: id,
        app: 1001,
    });
    f.settle();
    assert!(!shows(&f, "Share"), "a different game on the same PC");
}

/// A path is no use to a player: the saved clip's folder opens from there, where the device has a
/// file manager.
#[test]
fn a_saved_clip_offers_its_folder() {
    let (mut f, id, _) = clips_page();
    assert!(!shows(&f, "Open folder"));
    let clip = f.l.dvr_clips.state_for(id).unwrap().clips[0].clone();
    f.l.dvr_clips.save_clip(id, &clip);
    settle_until(&mut f, "Open folder");
    let button = f
        .placed
        .iter()
        .rfind(|(text, ..)| text == "Open folder")
        .map(|placed| placed.1)
        .unwrap();
    let commands = f.click_at(button.center(), egui::PointerButton::Primary);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::ShowFolder(dir) if dir == std::path::Path::new("clips")))
    );
    f.l.tv = true;
    f.settle();
    assert!(!shows(&f, "Open folder"), "a TV has no file manager");
}

/// iOS shows a saved clip in the Files app only: Share takes it to Photos or a message.
#[test]
fn a_saved_clip_can_be_shared_on_an_iphone_only() {
    for ios in [true, false] {
        let (mut f, ..) = clips_page();
        f.l.ios = ios;
        f.settle();
        assert!(!shows(&f, "Share"), "nothing is saved yet");
        click_text(&mut f, "Save to device");
        for _ in 0..200 {
            f.settle();
            if f.drawn.iter().any(|t| t.starts_with("Saved clip to ")) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(shows(&f, "Share"), ios, "{:?}", f.drawn);
        if ios {
            let commands = click_text(&mut f, "Share");
            assert!(
                matches!(&commands[..], [Command::ShareFile(path)]
                    if path.ends_with("Racing Game-clip-001.mp4")),
                "the saved file"
            );
        }
    }
}

/// An iPhone that locks itself suspends Nightjar: each kind of transfer keeps its screen on until it
/// is over, and no other device's.
#[test]
fn every_transfer_keeps_an_iphones_screen_on() {
    use crate::folders_page::{Place, tests as folders};
    let expect = |f: &mut Frames, needs: bool, what: &str| {
        for ios in [true, false] {
            f.l.ios = ios;
            assert_eq!(f.l.transfer_needs_screen(), needs && ios, "{what}");
        }
    };
    let (mut f, id, _) = clips_page();
    expect(&mut f, false, "nothing runs");

    // What a worker did counts only once it is polled, so each transfer still runs here.
    let clip = f.l.dvr_clips.state_for(id).unwrap().clips[0].clone();
    f.l.dvr_clips.save_clip(id, &clip);
    expect(&mut f, true, "a clip");
    for _ in 0..200 {
        let _ = f.l.dvr_clips.poll(Some(id));
        if !f.l.dvr_clips.downloading() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    expect(&mut f, false, "the clip is saved");

    let source = Arc::new(folders::Fake::default());
    f.l.folders.open(id, source, folders::waker());
    folders::settle(&mut f.l.folders, id);
    let place = Place::Dir {
        folder: f.l.folders.state_for(id).unwrap().folders[0].clone(),
        path: String::new(),
    };
    let to = std::env::temp_dir();
    assert!(f.l.folders.download(id, &place, "a.txt", 3, to));
    expect(&mut f, true, "a shared folder");
    folders::settle(&mut f.l.folders, id);
    expect(&mut f, false, "the shared folder's file is there");

    let (downloads, here) = (
        files::tests::Folder::new("screen"),
        files::tests::Folder::new("screen-here"),
    );
    f.l.files.page = Some(files::tests::sending(id, &downloads, &here));
    expect(&mut f, true, "an upload");
    f.l.files.page = None;
    expect(&mut f, false, "the page is gone");
}

#[test]
fn a_second_press_on_delete_does_not_lose_the_clip() {
    let (mut f, _, clips) = clips_page();
    f.ctx.enable_accesskit();
    f.settle();
    let delete = f
        .access
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Delete") && n.description() == Some("Racing Game"))
        .unwrap_or_else(|| panic!("Delete says which clip: {:?}", f.drawn))
        .0;
    f.frame(vec![egui::Event::AccessKitActionRequest(
        egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Focus,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: delete,
            data: None,
        },
    )]);
    f.settle();
    assert!(focus_shows(&f, "Delete"));
    f.press(Key::Enter);
    assert!(shows(&f, "Confirm delete") && focus_shows(&f, "Cancel"));
    f.press(Key::Enter);
    assert!(!shows(&f, "Confirm delete") && focus_shows(&f, "Delete"));
    assert!(clips.deleted.lock().unwrap().is_empty());
}

#[test]
fn a_double_click_on_delete_only_asks() {
    let (mut f, _, clips) = clips_page();
    f.settle();
    let at = |f: &Frames, label: &str| {
        let placed = f.placed.iter().find(|(text, ..)| text == label);
        placed.expect(label).1.center()
    };
    let pos = at(&f, "Delete");
    f.frame(vec![egui::Event::PointerMoved(pos)]);
    for pressed in [true, false, true, false] {
        f.frame(vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }]);
    }
    f.settle();
    assert!(shows(&f, "Confirm delete"), "{:?}", f.drawn);
    // A click of its own deletes.
    let yes = at(&f, "Confirm delete");
    f.settle();
    f.click_at(yes, egui::PointerButton::Primary);
    for _ in 0..200 {
        if !clips.deleted.lock().unwrap().is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(*clips.deleted.lock().unwrap(), ["clip-001"], "deleted once");
}

#[test]
fn access_notice_screenshots_and_dialog_actions() {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut l = launcher(false, false);
    l.go(Screen::Hosts);
    let mut hosts =
        Hosts::without_discovery(vec![record("Living room", true, false)], Arc::new(|| {}));
    hosts.list[0].reach = Reach::Online;
    let mut f = Frames::over(ctx, l, hosts);
    let output = std::env::var_os("NIGHTJAR_SHOTS");
    f.shots = output.is_some();
    f.l.access_ended();
    f.settle();
    assert!(matches!(f.l.dialog, Dialog::Message { .. }));
    assert!(f.drawn.iter().any(|text| text == "Access ended"));
    assert!(f.drawn.iter().any(|text| text == "OK"));
    assert!(
        !f.drawn
            .iter()
            .any(|text| text == "Retry" || text == "Reconnect")
    );
    if let Some(dir) = output {
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        f.shoot(&dir, "desktop-ended");
    }
}
