use super::*;

pub(super) fn launch_plan() -> LaunchPlan {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?><root status_code="200"><hostname>PC</hostname><uniqueid>uid</uniqueid><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>1</PairStatus><currentgame>7</currentgame><state>SUNSHINE_SERVER_BUSY</state><RustHostVersion>3.0.0</RustHostVersion></root>"#;
    LaunchPlan {
        host_id: 1,
        profile_id: None,
        record: Default::default(),
        host_name: "PC".into(),
        info: ServerInfo::parse(xml, 47989).expect("the answer parses"),
        native: None,
        listed: true,
        app: nightjar_core::http::App {
            name: "Zelda".into(),
            id: 9,
            hdr_supported: false,
            uuid: String::new(),
            host_index: None,
            art_version: String::new(),
            desktop: false,
            control: nightjar_core::http::AppControl::None,
            monitor_resume: false,
        },
        resume: false,
        launch_monitor: None,
        reconnecting: false,
        pyrowave_fallback_shown: false,
        full_color_lost_shown: false,
        negotiated_packet_size: 0,
        join: false,
        joined: false,
        small_stream_input_only: false,
        above_pad: false,
        audio_only: None,
        settings: Settings::default(),
        identity: Arc::new(ClientIdentity::generate().expect("an identity")),
        display: Display {
            width: 1920,
            height: 1080,
            refresh_hz: 60.0,
            refresh_reported: true,
        },
        hardware: Hardware::None,
        device: Default::default(),
        dmabuf: false,
        kms_planes: false,
        metal_renderer: false,
        gpu_renderer: false,
        gpu_decoder: None,
        packed_modes: 0,
        without_444: None,
        color_decodable: (0, String::new()),
        base_decodable: color_probe::Base::software(),
        pacing: PacingMode::Immediate,
        vrr: false,
        gamepad_mask: 0,
        launch_controllers: Default::default(),
        controllers_from: Default::default(),
        microphone_muted: false,
        bitrate_limit_kbps: 0,
        network: Default::default(),
        pace: None,
        host_link_mbps: 0,
        recovery: None,
        video_shown: false,
        confirm_replace: false,
        pause_and_play: None,
        display_luminance: None,
        hdr_calibration: None,
        color_lut_store: Default::default(),
        lut_assets_dir: std::path::PathBuf::new(),
        display_id: String::new(),
        display_name: String::new(),
        bitrate_before_manual: None,
        start_or_resume: false,
        resume_bitrate_kbps: None,
        resume_quality: None,
        client_commands: Default::default(),
        usb: Default::default(),
    }
}

#[test]
fn turning_off_native_decoding_survives_manual_and_automatic_rejoin() {
    use crate::config::NativeDecoding::{Automatic, Off, On};

    let mut plan = launch_plan();
    plan.profile_id = Some(22);
    plan.settings.native_decoding = Automatic;
    plan.settings.native_decoders_note = true;
    let mut live = plan.settings.clone();
    let mut main = plan.settings.clone();
    let file = plan.turn_off_native(&mut live, None, &mut Default::default(), &mut main);
    assert_eq!(file, None);
    assert_eq!(main.native_decoding, Off);
    assert_eq!(live.native_decoding, Off);
    let menu = MenuSettings::of(&live);
    for mut next in [
        rejoin(plan.clone(), AppRole::Stream).unwrap(),
        automatic_rejoin(&plan, AppRole::Stream, true, false, 60_000, false, true).unwrap(),
    ] {
        menu.apply(&mut next.settings);
        assert_eq!(next.profile_id, plan.profile_id);
        assert_eq!(next.settings.native_decoding, Off);
    }
    // Saving other menu settings must leave another game's override alone.
    let mut other = Settings {
        native_decoding: On,
        ..Settings::default()
    };
    menu.apply(&mut other);
    assert_eq!(other.native_decoding, On);
}

/// A PC that asks for the controllers with the launch, and lets this device use them.
const PREPARES_CONTROLLERS: &str = r#"<?xml version="1.0" encoding="utf-8"?><root status_code="200"><hostname>PC</hostname><uniqueid>uid</uniqueid><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>1</PairStatus><currentgame>7</currentgame><state>SUNSHINE_SERVER_BUSY</state><RustHostVersion>3.0.0</RustHostVersion><Permission>119480064</Permission><ControllerPreparation>1</ControllerPreparation></root>"#;

#[test]
fn client_commands_belong_to_one_launch_across_reconnects() {
    let first = launch_plan();
    let resized = rejoin(first.clone(), AppRole::Stream).unwrap();
    let retry =
        automatic_rejoin(&resized, AppRole::Stream, true, false, 60000, true, true).unwrap();
    assert!(Arc::ptr_eq(&first.client_commands, &retry.client_commands));
    assert!(!Arc::ptr_eq(
        &first.client_commands,
        &launch_plan().client_commands
    ));
}

// The PC says on the connecting thread that it runs another game than the launch thought: what the
// launch tells it about the controllers is that game's too, and nothing where it is not asked.
#[test]
fn the_launch_describes_the_controllers_of_the_game_the_pc_runs() {
    use crate::controller_layers::{ControlLayer, ScopeMaps};
    let mut plan = launch_plan();
    for (game, to) in [(7, 0x1000), (9, 0x2000)] {
        let layer: ControlLayer =
            serde_json::from_value(serde_json::json!({ "b16": to })).expect("a layer");
        let maps = ScopeMaps::from([("usb:1532:0717".to_owned(), layer)]);
        plan.record.save_game_maps("", game, maps);
    }
    plan.app.control = nightjar_core::http::AppControl::Resume;
    // Thousands of unrelated game maps never enter the launch metadata. Even a One player
    // stream can start without a pad, then get the right mappings when one connects.
    for game in 100..2100 {
        let layer: ControlLayer =
            serde_json::from_value(serde_json::json!({ "b16": game })).expect("a layer");
        plan.record
            .save_game_maps("", game, ScopeMaps::from([("another".to_owned(), layer)]));
    }
    let described = |plan: &LaunchPlan, role| {
        let mut request = LaunchRequest::default();
        run::describe_controllers(&mut request, plan, role);
        (request.playstation_mask, request.prepared_controllers)
    };
    let without = plan.info.clone();
    plan.info = ServerInfo::parse(PREPARES_CONTROLLERS, 47989).expect("the answer parses");
    assert_eq!(described(&plan, AppRole::Stream), (0, String::new()));
    plan.settings.controllers = false;
    assert!(plan.controller_layers().is_empty());
    plan.settings.controllers = true;
    assert!(!plan.controller_layers().is_empty(), "a pad can join later");
    plan.launch_controllers = crate::gamepad::LaunchControllers::for_test("usb:1532:0717", 1 << 16);
    for (running, buttons) in [
        (7, 0x1000),
        (9, 0x2000),
        (8, nightjar_core::input::packets::button::PADDLE1),
    ] {
        plan.info.current_game = running;
        let list = format!("0:2:0:{buttons}");
        assert_eq!(described(&plan, AppRole::Stream), (1, list), "{running}");
    }
    assert_eq!(described(&plan, AppRole::RemoteMonitor).1, "");
    plan.info = without;
    assert_eq!(described(&plan, AppRole::Stream).1, "", "not a host's");
}

// From hosts.json to the wire on every desktop system: a game's page saved remaps, a "Resume" tile
// starts the stream, and only the connecting thread hears which game the PC runs. The launch's
// controller list, the controller's arrival and its paddles all follow that game.
#[test]
fn a_saved_games_remaps_reach_the_pc_from_the_launch_to_the_button() {
    use crate::gamepad::Gamepads;
    use crate::gamepad_types::Mapping;
    use nightjar_core::control::HostCapabilities;
    use nightjar_core::input::{InputQueue, packets::button};
    use sdl3_sys::everything::*;
    const PADDLES: [i32; 3] = [16, 17, 18];
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attach.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
        desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
        desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
        desc.vendor_id = 0x1532;
        desc.product_id = 0x0717;
        desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
        desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
        desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
        desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
        desc.name = c"Nightjar test pad".as_ptr();
        let id = SDL_AttachVirtualJoystick(&desc);
        assert!(id.0 != 0, "{}", crate::sdl::error());
        let mut pads = Gamepads::default();
        pads.added(id).unwrap();
        let key = pads.pads[0].key.clone();
        let mut main = Mapping::default();
        main.buttons[16] = Some(button::A);
        main.buttons[17] = Some(button::A);
        main.buttons[18] = Some(button::A);
        pads.apply_pad_mapping(&key, &main);

        // The PC changes the first two paddles; game 7 gives the second back and turns the third off.
        let mut plan = launch_plan();
        plan.record = serde_json::from_value(serde_json::json!({
            "unique_id": "uid", "name": "PC", "address": "192.0.2.1",
            "controller_maps": {
                "pc": { key.clone(): { "b16": button::B, "b17": button::B } },
                "id:7": { key.clone(): { "b17": "own", "b18": 0 } },
                "id:9": { key.clone(): { "b16": button::X } },
            },
        }))
        .expect("a saved PC");
        plan.app.control = nightjar_core::http::AppControl::Resume;
        plan.info = ServerInfo::parse(PREPARES_CONTROLLERS, 47989).expect("the answer parses");
        plan.info.current_game = 9;
        plan.launch_controllers = pads.launch_snapshot(&plan.settings);
        plan.info.current_game = 7;

        let mut request = LaunchRequest::default();
        run::describe_controllers(&mut request, &plan, AppRole::Stream);
        let listed = request.prepared_controllers.rsplit(':').next().unwrap();
        let listed: u32 = listed.parse().expect("a list with one controller");
        let paddles = button::PADDLE1 | button::PADDLE2 | button::PADDLE3;
        assert_eq!(listed & paddles, button::PADDLE2, "the launch's list");

        pads.set_layers(plan.controller_layers());
        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 0x03,
            ..Default::default()
        });
        pads.announce_all(&mut queue);
        let sent = |queue: &mut InputQueue| {
            let mut out = Vec::new();
            queue.poll(std::time::Instant::now(), false, &mut out);
            out.into_iter().map(|p| p.data).collect::<Vec<_>>()
        };
        let arrival = sent(&mut queue);
        assert!(
            arrival.iter().any(|p| p
                .windows(4)
                .any(|bytes| bytes == listed.to_le_bytes().as_slice())),
            "the controller arrives with the buttons the launch announced"
        );

        let joystick = SDL_GetGamepadJoystick(pads.pads[0].handle);
        let mut held = Vec::new();
        for paddle in PADDLES {
            for down in [true, false] {
                SDL_SetJoystickVirtualButton(joystick, paddle, down);
                SDL_UpdateJoysticks();
                let mut event: SDL_Event = std::mem::zeroed();
                while SDL_PollEvent(&mut event) {
                    pads.handle(&event, &mut queue);
                }
                if down {
                    let state = sent(&mut queue).into_iter().rfind(|p| p.len() >= 34);
                    held.push(state.map_or(0, |p| {
                        let half = |at: usize| u32::from(u16::from_le_bytes([p[at], p[at + 1]]));
                        half(16) | half(30) << 16
                    }));
                }
            }
            sent(&mut queue);
        }
        assert_eq!(held, [button::B, button::PADDLE2, 0], "what the game gets");

        pads.close_all();
        SDL_DetachVirtualJoystick(id);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

// The review's regression: video showed, the network dropped, and the first reconnect had no
// picture yet when it dropped too. The chain carries its video, so the next attempt follows
// within the budget; a chain that never showed video still stops at once.
#[test]
fn a_reconnect_without_a_picture_yet_keeps_the_chain_going_after_a_real_drop() {
    use nightjar_core::session::error;
    let plan = launch_plan();
    let first =
        automatic_rejoin(&plan, AppRole::Stream, true, false, 60_000, false, true).expect("a plan");
    assert!(first.video_shown, "the drop came after video");
    // Attempt 1 connects but shows nothing before it drops: no picture of its own.
    let second = automatic_rejoin(&first, AppRole::Stream, true, false, 5_000, false, false)
        .expect("a plan");
    assert!(
        second.video_shown,
        "still the chain of a stream that had video"
    );
    assert!(Exit::Terminated(error::NO_VIDEO_TRAFFIC).retryable(first.video_shown));
    // Never any video: nothing to carry.
    let never =
        automatic_rejoin(&plan, AppRole::Stream, true, false, 5_000, false, false).expect("a plan");
    assert!(!never.video_shown);
    assert!(!Exit::Terminated(error::NO_VIDEO_TRAFFIC).retryable(never.video_shown));
}

// The review's regression: roamed is false, but the same address came back (DHCP gave it
// again) or there is no route yet. The connection resumes in place, so the stream goes on;
// only a return it cannot carry on over reconnects, with the desktop's default settings too.
#[test]
fn only_a_network_back_the_connection_cannot_carry_on_over_reconnects_at_once() {
    let defaults = Settings::default();
    assert_eq!(
        defaults.network_grace_ms, 3000,
        "below the connection's own timeout: no tolerance"
    );
    assert!(!reconnects_on_return(
        NetworkChange::CarriesOn,
        false,
        &defaults,
        true
    ));
    assert!(!reconnects_on_return(
        NetworkChange::Roamed,
        false,
        &defaults,
        true
    ));
    assert!(reconnects_on_return(
        NetworkChange::CannotContinue,
        false,
        &defaults,
        true
    ));
    // Not when it would not reconnect on its own (minimized, not a game stream, budget used).
    assert!(!reconnects_on_return(
        NetworkChange::CannotContinue,
        false,
        &defaults,
        false
    ));
    // Mobile data only with "Continue on mobile data".
    assert!(!reconnects_on_return(
        NetworkChange::CannotContinue,
        true,
        &defaults,
        true
    ));
    let mobile = Settings {
        roaming_metered: true,
        ..Settings::default()
    };
    assert!(reconnects_on_return(
        NetworkChange::CannotContinue,
        true,
        &mobile,
        true
    ));
    // A tolerance above the timeout holds the connection and decides; so does the user.
    let tolerant = Settings {
        network_grace_ms: 20_000,
        ..Settings::default()
    };
    assert!(!reconnects_on_return(
        NetworkChange::CannotContinue,
        false,
        &tolerant,
        true
    ));
    let manual = Settings {
        auto_reconnect: false,
        ..Settings::default()
    };
    assert!(!reconnects_on_return(
        NetworkChange::CannotContinue,
        false,
        &manual,
        true
    ));
    // The exit it takes reconnects, once the stream had video.
    assert!(Exit::NetworkReturned.retryable(true));
    assert!(!Exit::NetworkReturned.retryable(false));
}

#[test]
fn a_vpn_route_streams_as_remote_with_small_packets() {
    assert_eq!(
        location_for_route(Location::Auto, true),
        (Location::Remote, 1024)
    );
    assert_eq!(
        location_for_route(Location::Auto, false),
        (Location::Auto, 1392)
    );
    // A forced packet size above stock asks for jumbo; the setting alone does too.
    assert!(asks_for_jumbo(8192, false));
    assert!(asks_for_jumbo(0, true));
    assert!(!asks_for_jumbo(1392, false));
    assert!(!asks_for_jumbo(0, false));
    // The candidate is the PC's offer, or the run's own size no larger than the PC's offer
    // and the version's cap.
    assert_eq!(jumbo_config_size(8192, 0), Some(8192));
    assert_eq!(jumbo_config_size(8192, 9000), Some(8192));
    assert_eq!(jumbo_config_size(8192, 4096), Some(4096));
    assert_eq!(jumbo_config_size(4096, 8192), Some(4096));
    assert_eq!(jumbo_config_size(4096, 0), Some(4096));
    assert_eq!(jumbo_config_size(1400, 8192), None);
    assert_eq!(jumbo_config_size(0, 8192), None);
    // NIGHTJAR_STREAM_LOCATION decides over the route.
    assert_eq!(
        location_for_route(Location::Local, true),
        (Location::Local, 1392)
    );
    assert_eq!(
        location_for_route(Location::Remote, false),
        (Location::Remote, 1392)
    );
}

#[test]
fn jumbo_is_probed_only_on_a_local_route_and_only_when_the_pc_offers_it() {
    use std::net::IpAddr;
    let private: IpAddr = "192.168.1.20".parse().unwrap();
    let public: IpAddr = "203.0.113.5".parse().unwrap();
    assert_eq!(
        jumbo_preflight(Location::Local, None, 8192, true, 0, true, false),
        JumboPreflight::Probe { candidate: 8192 }
    );
    // Auto follows the session: a private address is local, a public one is remote.
    assert_eq!(
        jumbo_preflight(Location::Auto, Some(private), 8192, true, 0, true, false),
        JumboPreflight::Probe { candidate: 8192 }
    );
    assert_eq!(
        jumbo_preflight(Location::Auto, Some(public), 8192, true, 0, true, false),
        JumboPreflight::Skip(JumboSkip::Remote)
    );
    assert_eq!(
        jumbo_preflight(Location::Remote, Some(private), 8192, true, 0, true, false),
        JumboPreflight::Skip(JumboSkip::Remote)
    );
    // The setting alone, the PC's offer and a probe-capable PC are all required.
    assert_eq!(
        jumbo_preflight(Location::Local, None, 8192, true, 0, false, false),
        JumboPreflight::Skip(JumboSkip::NotAsked)
    );
    assert_eq!(
        jumbo_preflight(Location::Local, None, 0, true, 0, true, false),
        JumboPreflight::Skip(JumboSkip::NotOffered)
    );
    assert_eq!(
        jumbo_preflight(Location::Local, None, 8192, false, 0, true, false),
        JumboPreflight::Skip(JumboSkip::NoProbe)
    );
    // A forced size is capped at the PC's offer, not probed above it.
    assert_eq!(
        jumbo_preflight(Location::Local, None, 4096, true, 8192, false, false),
        JumboPreflight::Probe { candidate: 4096 }
    );
    // An automatic reconnect keeps the packets the running session negotiated: the PC refuses a
    // probe while it runs (#126), so a probe there only delayed the reconnect and fell back.
    assert_eq!(
        jumbo_preflight(Location::Local, None, 8192, true, 0, true, true),
        JumboPreflight::Skip(JumboSkip::Resume)
    );
    assert_eq!(
        jumbo_preflight(Location::Local, None, 8192, true, 8192, false, true),
        JumboPreflight::Skip(JumboSkip::Resume)
    );
    // A manual resume of a running game is not an automatic reconnect and probes as before.
    assert_eq!(
        jumbo_preflight(Location::Local, None, 8192, true, 0, true, false),
        JumboPreflight::Probe { candidate: 8192 }
    );
    // The resume's ANNOUNCE carries the negotiated size; an unknown one falls back to the route.
    assert_eq!(resume_packet_size(8160, 1392, 0), 8160);
    assert_eq!(resume_packet_size(8160, 1392, 1024), 8160);
    assert_eq!(resume_packet_size(0, 1392, 8192), 1392);
    assert_eq!(resume_packet_size(0, 1392, 1024), 1024);
    // A failed pre-flight hands a forced jumbo size back to the route, but keeps a stock run.
    assert_eq!(reset_packet_size(1024, 8192), 1024);
    assert_eq!(reset_packet_size(1392, 8192), 1392);
    assert_eq!(reset_packet_size(1392, 0), 1392);
    assert_eq!(reset_packet_size(1392, 1024), 1024);
}

// #126: the PC refuses the probe while a stream or a launch is pending, so a pre-flight sent
// after the launch always fell back to normal packets. The probe must finish before the launch,
// and the launch must carry the packet size it chose.
#[test]
fn the_jumbo_pre_flight_asks_the_pc_before_the_launch() {
    let order = std::cell::RefCell::new(Vec::new());
    let packet_size = std::cell::Cell::new(i32::from(
        rubylight_protocol::video_packet::STOCK_MAX_VIDEO_PACKET,
    ));
    let launched = preflight_then_launch(
        || {
            order.borrow_mut().push("pre-flight");
            packet_size.set(8192);
        },
        || {
            order.borrow_mut().push("launch");
            packet_size.get()
        },
    );
    assert_eq!(
        launched, 8192,
        "the launch asks for the size the pre-flight chose"
    );
    assert_eq!(*order.borrow(), ["pre-flight", "launch"]);
}

// A blocked media port: the stream never shows a picture and its error shows at once, not after
// five reconnects and a minute (Moonlight V+ PC 6792aeed).
#[test]
fn a_stream_that_never_showed_video_does_not_reconnect() {
    use nightjar_core::session::error;
    for code in [error::NO_VIDEO_TRAFFIC, error::NO_VIDEO_FRAME, -1, 10054] {
        assert!(!Exit::Terminated(code).retryable(false), "{code}");
        assert!(Exit::Terminated(code).retryable(true), "{code}");
    }
    assert!(!Exit::Terminated(error::GRACEFUL).retryable(true));
    assert!(
        !Exit::Reconnect.retryable(true),
        "the user's own reconnect is not an automatic one"
    );
}

#[test]
fn a_wired_route_says_wired_with_its_speed_or_that_it_is_unknown() {
    use crate::network::{Fallback, Toward};
    // NUC Flatpak: eno1 at 1000 Mbps was logged as "wired or unknown (from the route)".
    let wired = Ok(Toward {
        wireless: false,
        link_mbps: 1000,
    });
    assert_eq!(
        route_line(wired, false, 1000, 1000),
        "wired (from the route), link 1000 Mbps"
    );
    assert_eq!(
        route_line(
            Ok(Toward {
                wireless: false,
                link_mbps: 0
            }),
            false,
            0,
            0
        ),
        "wired (from the route), link speed unknown"
    );
    assert_eq!(
        route_line(
            Ok(Toward {
                wireless: true,
                link_mbps: 0
            }),
            true,
            0,
            0
        ),
        "wireless (from the route), adapter rate unknown, no link speed used on a wireless route"
    );
    // Issue 77: a 2161 Mbps Wi-Fi 7 link was logged as "link 0 Mbps", the hint a wireless route never sends.
    assert_eq!(
        route_line(
            Ok(Toward {
                wireless: true,
                link_mbps: 0
            }),
            true,
            0,
            2161
        ),
        "wireless (from the route), adapter rate 2161 Mbps, not used as the link speed on a wireless route"
    );
    assert_eq!(
        route_line(Err(Fallback::NotTelling), false, 0, 0),
        "wired or unknown (from the internet connection, interface does not say), link speed unknown"
    );
    assert_eq!(
        route_line(Err(Fallback::Route), true, 0, 866),
        "wireless (from the internet connection, route lookup failed), adapter rate 866 Mbps, not used as the link speed on a wireless route"
    );
}

#[test]
fn the_lost_network_notice_promises_a_reconnect_only_when_one_follows() {
    let defaults = Settings::default();
    assert_eq!(lost_notice(&defaults, true), NETWORK_LOST_RECONNECTING);
    assert_eq!(lost_notice(&defaults, false), NETWORK_LOST);
    let tolerant = Settings {
        network_grace_ms: 20_000,
        ..Settings::default()
    };
    assert_eq!(lost_notice(&tolerant, true), NETWORK_LOST);
}

#[test]
fn a_network_return_rejoins_without_a_delay_and_only_on_its_own() {
    let mut plan = launch_plan();
    plan.app.control = nightjar_core::http::AppControl::None;
    let now = recovery::now_ms();
    // The first attempt never waits; this drop follows one that already reconnected.
    let mut begun = recovery::Backoff::default();
    assert_eq!(begun.next_delay(now), Some(0));
    plan.recovery = Some(begun);
    let mut rejoined =
        automatic_rejoin(&plan, AppRole::Stream, true, false, 0, true, true).expect("a plan");
    assert!(rejoined.resume);
    let budget = rejoined.recovery.as_mut().expect("a budget");
    assert!(budget.allows_attempt(now));
    assert_eq!(
        budget.next_delay(now),
        Some(0),
        "no delay, but it spends an attempt"
    );
    assert_eq!(budget.attempts(), 2);
    // Without retry_now the usual delay.
    let mut usual = automatic_rejoin(&plan, AppRole::Stream, true, false, 0, false, true)
        .unwrap()
        .recovery
        .unwrap();
    assert_eq!(usual.next_delay(now), Some(2000));
    // Minimized, off, or a stream that is not a game: the user decides.
    assert!(automatic_rejoin(&plan, AppRole::Stream, true, true, 0, true, true).is_none());
    assert!(automatic_rejoin(&plan, AppRole::Stream, false, false, 0, true, true).is_none());
    assert!(automatic_rejoin(&plan, AppRole::RemoteMonitor, true, false, 0, true, true).is_none());
    // A used-up budget allows no attempt, so the notice promises none.
    let mut spent = recovery::Backoff::default();
    while spent.next_delay(now).is_some() {}
    plan.recovery = Some(spent);
    let rejoined = automatic_rejoin(&plan, AppRole::Stream, true, false, 0, true, true).unwrap();
    assert!(!rejoined.recovery.unwrap().allows_attempt(now));
}

#[test]
fn a_refused_join_says_what_happened_in_our_words() {
    let gone = "no application or remote monitor to resume";
    assert_eq!(resume_refused(true, 503, gone).as_deref(), Some(APP_GONE));
    assert_eq!(
        resume_refused(false, 503, gone),
        None,
        "a resume keeps the PC's words and its recovery"
    );
    assert_eq!(
        resume_refused(true, 409, "The game running on this PC changed").as_deref(),
        Some(APP_GONE)
    );
    let browser =
        resume_refused(true, 409, "Another device is streaming over WebRTC").expect("our words");
    assert!(browser.contains("browser"), "{browser}");
    assert_eq!(resume_refused(true, 503, "Encoder failure"), None);
}

#[test]
fn a_refusal_while_the_old_stream_is_open_is_retried_and_named_when_the_recovery_gives_up() {
    use nightjar_policy::recovery::{HOST_STILL_CLOSING, HOST_STREAM_LIMIT};
    let other = retried_refusal("refused".into(), 503, "Encoder failure");
    assert!(!other.retryable && other.cause.is_none());
    for (pc_says, words) in [
        (HOST_STILL_CLOSING, STILL_CLOSING),
        (HOST_STREAM_LIMIT, STREAM_LIMIT),
    ] {
        let open = retried_refusal("refused".into(), 503, pc_says);
        assert!(open.retryable);
        // What a start without a recovery shows.
        assert_eq!(open.message, "refused");
        assert_eq!(
            recovery_gave_up(open.cause.map(tr)),
            format!("{words}\n\n{RECOVERY_STOPPED}")
        );
    }
}

#[test]
fn a_join_goes_to_the_pc_whatever_it_hides_and_a_plain_resume_does_not() {
    use nightjar_core::http::{Error, StreamMove};
    // The PC reports no game to a device that does not own it, and its note still says moved.
    check_resume(true, true, false, true, || panic!("a join asks nothing"))
        .unwrap_or_else(|e| panic!("{}", e.message));
    // Unpaired stays refused.
    let unpaired =
        check_resume(true, false, false, true, || panic!("not asked")).expect_err("refused");
    assert!(
        unpaired.message.contains("no longer running"),
        "{}",
        unpaired.message
    );

    let moved: StreamMove =
        serde_json::from_str(r#"{"moved_to":{"device":"TV","since_unix_ms":1}}"#).unwrap();
    let refused = check_resume(false, true, false, true, || Ok(moved)).expect_err("the move");
    assert_eq!(refused.moved_to.as_deref(), Some("TV"));
    let gone =
        check_resume(false, true, false, true, || Ok(StreamMove::default())).expect_err("no game");
    assert!(
        gone.message.contains("no longer running"),
        "{}",
        gone.message
    );
    let unanswered =
        check_resume(false, true, false, true, || Err(Error::Cancelled)).expect_err("no verdict");
    assert!(unanswered.retryable);
    assert!(check_resume(false, true, true, true, || panic!("not asked")).is_ok());
}

#[test]
fn a_reconnect_of_a_join_never_joins() {
    let mut plan = launch_plan();
    plan.resume = true;
    plan.join = true;
    plan.joined = true;
    plan.app.control = nightjar_core::http::AppControl::None;
    let again = rejoin(plan.clone(), AppRole::Stream).expect("a plan");
    assert!(!again.join);
    // The card of a reconnect that failed still knows that only joining leads back.
    assert!(again.joined);
    assert!(
        !automatic_rejoin(&plan, AppRole::Stream, true, false, 0, false, true)
            .expect("a plan")
            .join
    );
}

#[test]
fn pause_and_play_reads_only_an_eligible_host_and_requires_the_same_offer_at_launch() {
    use nightjar_core::http::HostCapabilities;
    use nightjar_core::http::native_api::quick_suspend::{QuickSuspendStatus, SuspendState};

    let mut plan = launch_plan();
    let no_read = || panic!("ordinary hosts are not asked");
    assert!(run::pause_offer(&plan, no_read).is_none());
    let xml =
        include_str!("../../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml")
            .replace(
                "</root>",
                "<QuickSuspendVersion>1</QuickSuspendVersion></root>",
            );
    plan.info.capabilities = HostCapabilities::from_server_info_xml(&xml).unwrap();
    let native: NativeCapabilities = serde_json::from_str(
        r#"{
        "api_version":1,"host":{"name":"PC","version":"8.1.6","unique_id":"uid"},
        "features":["session.quick_suspend","session.pause_and_play"],
        "permissions":{"list":true,"view":true,"launch":true,"host_control":false}
    }"#,
    )
    .unwrap();
    crate::hosts_types::merge_native(&mut plan.info, Some(&native));
    let status: QuickSuspendStatus = serde_json::from_str(
        r#"{
        "state":"ready","reason":"none","app_title":"Running","suspended_count":0,
        "pause_and_play":"10672b53-d060-48bd-a9e2-72c543257acd"
    }"#,
    )
    .unwrap();
    let offer = run::pause_offer(&plan, || Some(status.clone())).unwrap();
    plan.pause_and_play = Some(offer.clone());
    let mut request = LaunchRequest::default();
    let mut changed = offer.clone();
    changed.generation = "fa0b0e47-7b35-4327-aea4-5c0eed13198f".into();
    assert!(run::check_pause(&plan, &mut request, || Some(changed)).is_err());
    let mut paused = status.clone();
    paused.state = SuspendState::Suspended;
    paused.suspended_count = 1;
    let restored = run::pause_offer(&plan, || Some(paused.clone())).unwrap();
    assert!(run::check_pause(&plan, &mut request, || Some(restored.clone())).is_err());
    assert!(run::check_pause(&plan, &mut request, || None).is_err());
    assert!(request.pause_and_play.is_none());
    plan.resume = true;
    assert!(run::pause_offer(&plan, no_read).is_none());
    assert!(run::check_pause(&plan, &mut request, || panic!("no resume")).is_err());
    plan.resume = false;
    request.confirm_replace = true;
    assert!(run::check_pause(&plan, &mut request, || panic!("no quit")).is_err());
    request.confirm_replace = false;
    run::check_pause(&plan, &mut request, || Some(offer)).unwrap();
    assert_eq!(request.pause_and_play, status.pause_and_play);
    assert!(!request.confirm_replace);

    // After the second game quits, a fresh choice can leave the first one paused again.
    plan.pause_and_play = Some(restored);
    let mut next = LaunchRequest::default();
    run::check_pause(&plan, &mut next, || {
        run::pause_offer(&plan, || Some(paused))
    })
    .unwrap();
    assert_eq!(next.pause_and_play, status.pause_and_play);
    assert!(!next.confirm_replace);
}

#[test]
fn only_the_launch_the_user_answered_confirms_the_replace() {
    use nightjar_core::http::Error;
    let prompt = Error::Status {
        code: 410,
        message: "An app is already running. Launch this app again within 60 seconds to confirm that you want to close it.".into(),
    };
    let mut plan = launch_plan();
    assert!(asks_replace(&plan, AppRole::Stream, &prompt));
    // Another 410, a role that replaces nothing, or a resume is no prompt to answer.
    assert!(!asks_replace(
        &plan,
        AppRole::Stream,
        &Error::Status {
            code: 410,
            message: "Gone".into()
        }
    ));
    assert!(!asks_replace(&plan, AppRole::InputOnly, &prompt));
    // A launch that already confirmed is not asked again: the refusal is shown.
    plan.confirm_replace = true;
    assert!(!asks_replace(&plan, AppRole::Stream, &prompt));
    let confirmed = rejoin(plan.clone(), AppRole::Stream).expect("a plan");
    assert!(confirmed.resume && !confirmed.confirm_replace);
    plan.confirm_replace = false;
    plan.pause_and_play = Some(nightjar_policy::quick_suspend::PauseOffer {
        state: nightjar_core::http::native_api::quick_suspend::SuspendState::Ready,
        title: "Game".into(),
        generation: "10672b53-d060-48bd-a9e2-72c543257acd".into(),
    });
    assert!(!asks_replace(&plan, AppRole::Stream, &prompt));
    // A reconnect resumes and never carries either answer.
    let rejoined = rejoin(plan.clone(), AppRole::Stream).expect("a plan");
    assert!(rejoined.resume && !rejoined.confirm_replace && rejoined.pause_and_play.is_none());
    assert!(!asks_replace(&rejoined, AppRole::Stream, &prompt));
    let monitor = rejoin(plan, AppRole::RemoteMonitor).expect("a plan");
    assert!(!monitor.resume && !monitor.confirm_replace && monitor.pause_and_play.is_none());
}

#[test]
fn manual_monitor_and_input_only_rejoins_still_require_a_live_server_check() {
    let plan = launch_plan();
    assert!(!plan.reconnecting);
    for role in [AppRole::RemoteMonitor, AppRole::InputOnly] {
        let next = rejoin(plan.clone(), role).unwrap();
        assert!(next.reconnecting);
        assert!(!next.resume);
        assert!(next.recovery.is_none());
    }
}

#[test]
fn conventional_auto_uses_measurements_only_for_a_new_picture_stream() {
    let mut plan = launch_plan();
    plan.settings.stream_tips = true;
    let may = |plan: &LaunchPlan| run::fresh_auto_start(plan, AppRole::Stream, false);
    assert!(may(&plan));
    plan.settings.stream_tips = false;
    assert!(may(&plan), "a wired port needs no saved Stream tips");
    assert!(!run::fresh_auto_start(&plan, AppRole::Stream, true));
    for role in [AppRole::RemoteMonitor, AppRole::InputOnly] {
        assert!(!run::fresh_auto_start(&plan, role, false));
    }
    for change in [
        |p: &mut LaunchPlan| p.settings.bitrate_kbps = 20_000,
        |p: &mut LaunchPlan| {
            p.settings.lower_bitrate = nightjar_policy::choices::LowerBitrate::Keep
        },
        |p: &mut LaunchPlan| p.app.control = nightjar_core::http::AppControl::Resume,
        |p: &mut LaunchPlan| p.resume = true,
        |p: &mut LaunchPlan| p.reconnecting = true,
        |p: &mut LaunchPlan| p.recovery = Some(recovery::Backoff::default()),
        |p: &mut LaunchPlan| p.start_or_resume = true,
        |p: &mut LaunchPlan| p.resume_bitrate_kbps = Some(8_000),
        |p: &mut LaunchPlan| p.bitrate_before_manual = Some(9_000),
        |p: &mut LaunchPlan| p.join = true,
        |p: &mut LaunchPlan| p.joined = true,
    ] {
        let mut other = plan.clone();
        change(&mut other);
        assert!(!may(&other));
    }
}

#[test]
fn auto_only_trusts_the_port_on_the_route_to_the_pc() {
    use crate::network::{Fallback, Route, Toward};
    let mut route = Route {
        adapter: String::new(),
        toward: Ok(Toward {
            wireless: false,
            link_mbps: 100,
        }),
        vpn: false,
    };
    assert_eq!(run::wired_port_mbps(&route, false), 100);
    assert_eq!(run::wired_port_mbps(&route, true), 0);
    route.vpn = true;
    assert_eq!(run::wired_port_mbps(&route, false), 0);
    route.vpn = false;
    route.toward.as_mut().unwrap().wireless = true;
    assert_eq!(run::wired_port_mbps(&route, false), 0);
    route.toward = Err(Fallback::NotTelling);
    assert_eq!(run::wired_port_mbps(&route, false), 0);
}

#[test]
fn only_a_new_start_tests_the_path_for_the_automatic_bitrate() {
    let mut plan = launch_plan();
    plan.display.width = 3840;
    plan.display.height = 2160;
    plan.display.refresh_hz = 120.0;
    let start = run::path_start(&plan, AppRole::Stream, 2_500, 1_700).expect("automatic");
    assert!(start.may_test && !start.reconnects);
    assert_eq!((start.port_mbps, start.pace_mbps), (2_500, 1_700));
    assert_eq!(start.automatic_kbps, 2_250_000);
    assert!(start.least_kbps < start.automatic_kbps);
    // The player's own reconnect, which has no recovery budget, and an automatic one.
    let again = rejoin(plan.clone(), AppRole::Stream).expect("a plan");
    assert!(again.recovery.is_none());
    let again = run::path_start(&again, AppRole::Stream, 2_500, 0).expect("automatic");
    assert!(again.reconnects);
    assert!(run::path_start(&plan, AppRole::InputOnly, 2_500, 0).is_none());
    plan.bitrate_limit_kbps = 1_000_000;
    let limited = run::path_start(&plan, AppRole::Stream, 2_500, 0).expect("automatic");
    assert_eq!(limited.automatic_kbps, 1_000_000);
    assert!(!limited.may_test, "mobile data is limited");
    plan.settings.bitrate_kbps = 2_000_000;
    assert!(run::path_start(&plan, AppRole::Stream, 2_500, 0).is_none());
}

#[test]
fn sibling_launch_keeps_the_local_key_but_rejects_it_as_a_server_id() {
    let mut plan = launch_plan();
    plan.record.set_host_key("uid#123".into(), "uid");
    assert_eq!(recent_game(&plan).unwrap().host, "uid#123");
    plan.info.unique_id = "uid#123".into();
    let shared = Shared::new(Arc::new(|| {}), 2);
    let Err(error) = connect(&mut plan, shared, &Interrupt::default()) else {
        panic!("a different PC cannot start the stream");
    };
    assert!(!error.retryable);
    assert_eq!(
        error.message,
        tr("A different PC answered at this address.")
    );
}

#[test]
fn audio_only_reconnects_minimized_and_is_no_recent_game() {
    use crate::stream::AudioOnly;
    let mut plan = launch_plan();
    plan.record.unique_id = "uid".into();
    assert!(recent_game(&plan).is_some());
    plan.listed = false;
    assert!(
        recent_game(&plan).is_none(),
        "a resume with no name to list is no game to continue"
    );
    plan.listed = true;
    for direction in [AudioOnly::Microphone, AudioOnly::Speakers] {
        plan.audio_only = Some(direction);
        assert!(recent_game(&plan).is_none());
        assert_eq!(plan.role(), AppRole::InputOnly);
        let rejoined = automatic_rejoin(&plan, plan.role(), true, true, 60_000, false, false)
            .expect("an audio-only session reconnects even when minimized");
        assert_eq!(rejoined.audio_only, Some(direction));
        assert_eq!(rejoined.mic_only(), direction == AudioOnly::Microphone);
        assert_eq!(rejoined.speakers_only(), direction == AudioOnly::Speakers);
        assert!(!rejoined.resume);
        assert!(
            automatic_rejoin(&plan, plan.role(), false, false, 60_000, false, false).is_none(),
            "the setting is off"
        );
    }
}

#[test]
fn a_dropped_stream_reconnects_without_focus_but_not_minimized() {
    // L4 on the laptop: a system dialog held the focus, so the drop never reconnected.
    assert!(reconnects_automatically(true, false, AppRole::Stream));
    assert!(
        !reconnects_automatically(true, true, AppRole::Stream),
        "minimized or hidden waits for the user"
    );
    assert!(
        !reconnects_automatically(false, false, AppRole::Stream),
        "the setting is off"
    );
    assert!(!reconnects_automatically(true, false, AppRole::InputOnly));
    assert!(!reconnects_automatically(
        true,
        false,
        AppRole::RemoteMonitor
    ));
}

type ConnectResult = Result<(Session, Facts, LaunchPlan), ConnectError>;

pub(super) fn connecting(
    result: Receiver<ConnectResult>,
    worker: Option<std::thread::JoinHandle<()>>,
) -> Connecting {
    let plan = launch_plan();
    Connecting {
        shared: Shared::new(Arc::new(|| {}), 2),
        interrupt: Interrupt::default(),
        stage: String::new(),
        app_name: plan.app.name.clone(),
        host_name: plan.host_name.clone(),
        host_id: plan.host_id,
        pacing: plan.pacing,
        settings: plan.settings.clone(),
        plan,
        result,
        progress: Instant::now(),
        worker,
        audio_session: None,
    }
}

// Quitting while connecting destroyed the renderer's GPU device while the connect thread could
// still be making a decoder on it: the launch is cancelled and ends first.
#[test]
fn leaving_cancels_the_launch_and_tears_down_only_after_its_worker_ended() {
    let (sender, result) = channel::<ConnectResult>();
    let interrupt = Interrupt::default();
    let ended = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (worker_interrupt, worker_ended) = (interrupt.clone(), ended.clone());
    let worker = std::thread::spawn(move || {
        while !worker_interrupt.is_interrupted() {
            std::thread::sleep(Duration::from_millis(5));
        }
        // Still busy for a while after the cancel, as a decoder being made on the GPU is.
        std::thread::sleep(Duration::from_millis(100));
        let _ = sender.send(Err("Cancelled.".into()));
        std::thread::sleep(Duration::from_millis(50));
        worker_ended.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    let mut connecting = connecting(result, Some(worker));
    connecting.interrupt = interrupt;
    let mut torn_down = false;
    assert!(end_before(
        Some(connecting),
        Duration::from_secs(10),
        || {
            assert!(
                ended.load(std::sync::atomic::Ordering::SeqCst),
                "the renderer goes only after the worker ended"
            );
            torn_down = true;
        }
    ));
    assert!(torn_down);
    // Nothing connecting: straight to the teardown.
    let mut torn_down = false;
    assert!(end_before(None, Duration::ZERO, || torn_down = true));
    assert!(torn_down);
}

#[test]
fn a_launch_that_does_not_end_keeps_the_renderer_alive() {
    let (_sender, result) = channel::<ConnectResult>();
    let (release, held) = channel::<()>();
    // Deaf to the cancel until the test lets it go.
    let worker = std::thread::spawn(move || {
        let _ = held.recv();
    });
    let started = Instant::now();
    assert!(!end_before(
        Some(connecting(result, Some(worker))),
        Duration::from_millis(100),
        || panic!("torn down under a running launch")
    ));
    assert!(
        started.elapsed() < Duration::from_secs(30), // a busy PC needs its time to start the thread
        "the wait is bounded"
    );
    let _ = release.send(());

    // A worker that sent its result but has not returned yet is still waited for.
    let (sender, result) = channel::<ConnectResult>();
    let (release, held) = channel::<()>();
    let worker = std::thread::spawn(move || {
        let _ = sender.send(Err("refused".into()));
        let _ = held.recv();
    });
    assert!(!end_before(
        Some(connecting(result, Some(worker))),
        Duration::from_millis(100),
        || panic!("torn down before the worker returned")
    ));
    let _ = release.send(());
}

#[test]
fn a_replace_prompt_hands_back_the_plan_to_launch_again() {
    for asks_replace in [true, false] {
        let (sender, result) = channel();
        let mut connecting = connecting(result, None);
        let read: nightjar_core::http::StreamMove = serde_json::from_str(
            r#"{"playing_on":{"device":"TV","app":{"install_id":"a","app_id":1,"title":"Hades"}}}"#,
        )
        .unwrap();
        *lock(&connecting.shared.replaces) = read.playing_on;
        *lock(&connecting.shared.pause_offer) = Some(nightjar_policy::quick_suspend::PauseOffer {
            state: nightjar_core::http::native_api::quick_suspend::SuspendState::Ready,
            title: "Hades".into(),
            generation: "10672b53-d060-48bd-a9e2-72c543257acd".into(),
        });
        sender
            .send(Err(ConnectError {
                message: "refused".into(),
                asks_replace,
                ..ConnectError::default()
            }))
            .unwrap();
        match connecting.poll() {
            Err(ConnectFailed::ConfirmReplace { plan, played }) => {
                assert!(asks_replace);
                assert_eq!(played.map(|played| played.device).as_deref(), Some("TV"));
                assert_eq!(plan.pause_and_play.as_ref().unwrap().title, "Hades");
                assert!(lock(&connecting.shared.pause_offer).is_none());
                assert!(plan.app.id == 9 && !plan.resume && !plan.confirm_replace);
            }
            Err(ConnectFailed::Message(message)) => {
                assert!(!asks_replace);
                assert_eq!(message, "refused");
            }
            Err(
                ConnectFailed::Moved { .. }
                | ConnectFailed::PackedRefused(_)
                | ConnectFailed::AppMissing(_),
            )
            | Ok(_) => {
                panic!("the launch failed")
            }
        }
    }
}

#[test]
fn only_a_missing_game_changes_the_action_on_a_launch_404() {
    for (reason, missing, guarded) in [
        ("application not found", true, false),
        ("application not found", true, true),
        ("Endpoint not found", false, false),
        ("Endpoint not found", false, true),
    ] {
        let (sender, result) = channel();
        let mut pending = connecting(result, None);
        sender
            .send(Err(ConnectError::host_refused(404, reason, guarded)))
            .unwrap();
        let body = match pending.poll() {
            Err(ConnectFailed::AppMissing(body)) if missing => body,
            Err(ConnectFailed::Message(body)) if !missing => body,
            _ => panic!("unexpected action for {reason}"),
        };
        if guarded && !missing {
            assert_eq!(body, pause_unavailable_text());
        } else {
            assert!(body.contains(reason) && body.contains("404"));
        }
    }
}

#[test]
fn a_stream_that_moved_stops_its_recovery_and_says_where_it_went() {
    use nightjar_core::http::{Error, StreamMove};
    let moved: StreamMove =
        serde_json::from_str(r#"{"moved_to":{"device":"TV","since_unix_ms":1}}"#).unwrap();
    let device = |asked: Result<Option<String>, ConnectError>| asked.ok().expect("an answer");
    assert_eq!(
        device(resume_moved_to(true, false, true, || Ok(moved.clone()))).as_deref(),
        Some("TV")
    );
    assert_eq!(
        device(resume_moved_to(true, false, true, || Ok(
            StreamMove::default()
        ))),
        None
    );
    // An old PC is not even asked.
    assert_eq!(
        device(resume_moved_to(true, false, false, || panic!("not asked"))),
        None
    );
    // One that cannot answer is asked by the next attempt: its game may only have moved, so
    // this is not "the original app is no longer running".
    let unanswered =
        resume_moved_to(true, false, true, || Err(Error::Cancelled)).expect_err("no verdict");
    assert!(unanswered.retryable && !unanswered.asks_replace && unanswered.moved_to.is_none());
    assert!(
        !unanswered.message.contains("no longer running"),
        "{}",
        unanswered.message
    );
    // A resume that goes on costs no extra request: the PC reports the game to its owner only.
    assert_eq!(
        device(resume_moved_to(true, true, true, || panic!("not asked"))),
        None
    );
    assert_eq!(
        device(resume_moved_to(false, false, true, || panic!("not asked"))),
        None
    );

    // The refusal is final: not retried, and it wins over the end of the recovery window.
    let refusal = ConnectError {
        message: String::new(),
        moved_to: Some("TV".into()),
        ..ConnectError::default()
    };
    assert!(!refusal.retryable);
    let (sender, result) = channel();
    let mut connecting = connecting(result, None);
    sender.send(Err(refusal)).unwrap();
    match connecting.poll() {
        Err(ConnectFailed::Moved { app, device, .. }) => {
            assert_eq!((app, device.as_str()), (9, "TV"))
        }
        _ => panic!("the recovery must stop on the move"),
    }
}

/// The PC refused full chroma in the handshake (-106), after its launch: the plan comes back
/// to start once more without it, not as a failure. Any other failure stays one.
#[test]
fn a_full_chroma_refusal_after_the_launch_hands_back_the_plan_to_start_again() {
    use nightjar_core::full_chroma::restarts_without;
    use nightjar_core::session::error::PACKED_444_REFUSED;
    for (asked, code) in [
        (true, PACKED_444_REFUSED),
        (false, PACKED_444_REFUSED),
        (true, -100),
    ] {
        let (sender, result) = channel();
        let mut connecting = connecting(result, None);
        let packed_refused = restarts_without(asked, code);
        sender
            .send(Err(ConnectError {
                message: "Could not start the stream".into(),
                packed_refused,
                ..ConnectError::default()
            }))
            .unwrap();
        match connecting.poll() {
            Err(ConnectFailed::PackedRefused(plan)) => {
                assert!(asked && code == PACKED_444_REFUSED);
                assert_eq!(plan.app.id, 9);
            }
            Err(ConnectFailed::Message(message)) => {
                assert!(!(asked && code == PACKED_444_REFUSED), "{message}");
            }
            _ => panic!("the launch failed"),
        }
    }
}

#[test]
fn recovery_checks_the_bitrate_after_mobile_limits_and_reconnect_cuts() {
    let mut plan = launch_plan();
    plan.settings.bitrate_kbps = 40_000;
    plan.bitrate_limit_kbps = 10_000;
    assert_eq!(plan.trial_bitrate_kbps(), 10_000);
    plan.bitrate_limit_kbps = 50_000;
    assert_eq!(plan.trial_bitrate_kbps(), 40_000);
    plan.bitrate_limit_kbps = 0;
    assert_eq!(plan.trial_bitrate_kbps(), 40_000);
    plan.resume_bitrate_kbps = Some(8_000);
    assert_eq!(plan.trial_bitrate_kbps(), 8_000);
    plan.settings.bitrate_kbps = 0;
    assert_eq!(plan.trial_bitrate_kbps(), 0);
}

#[test]
fn confirmed_local_playback_failure_can_only_resume_once_and_never_switches_a_codec() {
    let (_sender, result) = channel();
    let mut failed = connecting(result, None);
    failed.settings.auto_reconnect = true;
    failed.plan.settings.auto_reconnect = true;
    failed.plan.settings.width = 0;
    failed.plan.settings.height = 0;
    failed.plan.settings.hdr = true;
    failed.plan.settings.bitrate_kbps = 17_000;
    failed.plan.settings.prefer_yuv444 = true;
    failed.plan.settings.native_decoding = crate::config::NativeDecoding::On;
    failed.plan.confirm_replace = true;
    failed.plan.start_or_resume = true;
    assert!(failed.failed_video_rejoin(false).is_none());
    failed
        .shared
        .notify(Notice::DecoderFailed("local decoder".into()));
    assert!(failed.failed_video_rejoin(true).is_none());
    let resume = failed.failed_video_rejoin(false).expect("a running game");
    assert!(resume.resume && !resume.start_or_resume && !resume.confirm_replace);
    assert!(resume.pause_and_play.is_none());
    let mut retry = resume.recover_video(|_| true).expect("one attempt");
    assert_eq!((retry.settings.width, retry.settings.height), (1280, 720));
    assert_eq!(retry.settings.codec, failed.plan.settings.codec);
    assert_eq!(retry.settings.bitrate_kbps, 17_000);
    assert!(
        !retry.settings.hdr
            && !retry.settings.prefer_yuv444
            && retry.settings.native_decoding == crate::config::NativeDecoding::Off
    );
    assert!(
        failed.plan.settings.hdr
            && failed.plan.settings.native_decoding == crate::config::NativeDecoding::On
    );
    let budget = retry.recovery.as_mut().unwrap();
    assert_eq!(budget.take_video_restored(), Some(true));
    assert_eq!(budget.take_video_restored(), None);
    budget.reset_after(90_000);
    assert!(
        retry
            .recover_video(|_| panic!("the trial was already undone"))
            .is_none()
    );
    failed.cancel();
    assert!(failed.failed_video_rejoin(false).is_none());
}

/// A launch that fails because no decoder could be set up shows the decoder's reason on the
/// failed start, not the session's generic failure, which the toast leaving with it used to hide.
#[test]
fn a_launch_that_failed_on_its_decoder_says_why() {
    let (sender, result) = channel();
    let mut failed = connecting(result, None);
    failed.shared.notify(Notice::DecoderFailed(
        "No video decoder on this device can play this stream.".into(),
    ));
    sender
        .send(Err(ConnectError {
            message: "Could not start the stream".into(),
            ..ConnectError::default()
        }))
        .unwrap();
    match failed.poll() {
        Err(ConnectFailed::Message(message)) => assert_eq!(
            message,
            "No video decoder on this device can play this stream."
        ),
        _ => panic!("the launch failed"),
    }
    // Without a decoder's reason the session's own stays.
    let (sender, result) = channel();
    let mut plain = connecting(result, None);
    sender
        .send(Err(ConnectError {
            message: "Could not start the stream".into(),
            ..ConnectError::default()
        }))
        .unwrap();
    assert!(
        matches!(plain.poll(), Err(ConnectFailed::Message(message)) if message == "Could not start the stream")
    );
}

#[test]
fn a_render_device_lost_notice_is_kept_across_connect_poll() {
    let (sender, result) = channel();
    let mut pending = connecting(result, None);
    pending
        .shared
        .notify(Notice::RenderDeviceLost("DXGI reset".into()));
    assert!(matches!(pending.poll(), Ok(None)));
    let kept = std::mem::take(&mut *pending.shared.notices.lock().unwrap());
    assert!(
        matches!(kept.as_slice(), [Notice::RenderDeviceLost(reason)] if reason == "DXGI reset")
    );
    pending
        .shared
        .notify(Notice::RenderDeviceLost("DXGI reset".into()));
    sender
        .send(Err(ConnectError {
            message: "Could not start the stream".into(),
            ..ConnectError::default()
        }))
        .unwrap();
    assert!(
        matches!(pending.poll(), Err(ConnectFailed::Message(message)) if message == "DXGI reset")
    );
}

// An automatic reconnect still tests the route first: a remote, VPN or tunnelled path uses the
// route's stock size and never the size a local session negotiated.
#[test]
fn a_remote_route_keeps_only_stock_packets_even_on_a_reconnect() {
    use std::net::IpAddr;
    let public: IpAddr = "203.0.113.5".parse().unwrap();
    assert_eq!(
        jumbo_preflight(Location::Remote, None, 8192, true, 0, true, true),
        JumboPreflight::Skip(JumboSkip::Remote)
    );
    assert_eq!(
        jumbo_preflight(Location::Auto, Some(public), 8192, true, 0, true, true),
        JumboPreflight::Skip(JumboSkip::Remote)
    );
    assert_eq!(
        jumbo_preflight(Location::Local, None, 8192, true, 0, true, true),
        JumboPreflight::Skip(JumboSkip::Resume)
    );
}

// Three encrypted reconnects ask for the same whole packet size: the ANNOUNCE takes its 32-byte
// header off each time, and the session's facts keep what was asked, not the reduced size.
#[test]
fn three_encrypted_reconnects_keep_the_requested_packet_size() {
    for (whole, announced) in [(8192i32, 8160i32), (1424, 1392)] {
        let mut requested = whole;
        for _ in 0..3 {
            let announced_now = nightjar_core::sdp::announced_packet_size(requested, 8192, true);
            assert_eq!(announced_now, announced, "the ANNOUNCE's size for {whole}");
            // The session's facts keep the whole request, and the next reconnect carries it.
            let next =
                resume_packet_size(facts_packet_size(requested, announced_now) as u32, 1392, 0);
            assert_eq!(
                next, whole,
                "the reconnect after {requested} asks for {next}"
            );
            requested = next;
        }
    }
}

#[test]
fn the_pyrowave_start_line_names_a_link_only_when_there_is_one() {
    assert_eq!(
        pyrowave_start_line(796_000, 1920, 1080, 120, 2500),
        "PyroWave: starting at 796000 kbps, its default for 1920x1080 at 120 fps and a 2500 Mbps link"
    );
    // Issue 77: on Wi-Fi the line said "a 0 Mbps link".
    assert_eq!(
        pyrowave_start_line(796_000, 1920, 1080, 120, 0),
        "PyroWave: starting at 796000 kbps, its default for 1920x1080 at 120 fps and no link speed to stay within"
    );
}

#[test]
fn a_reconnect_with_another_shape_leaves_the_old_ones_bitrate_behind() {
    use crate::stream::split::Shape;
    let mut plan = launch_plan();
    plan.resume_bitrate_kbps = Some(8_000);
    plan.settings.bitrate_kbps = 20_000;
    plan.bitrate_before_manual = Some(30_000);
    let set_by_the_player = Shape::of_plan(&plan);
    let whole = Shape::new((3840, 2160), 80_000, config::WindowMode::Borderless);
    plan.take_shape(whole);
    assert_eq!(Shape::of(&plan.settings), whole);
    assert_eq!(plan.resume_bitrate_kbps, None);
    assert_eq!(
        plan.bitrate_before_manual, None,
        "automatic bitrate may lower the new one"
    );
    // Back to a stream whose bitrate the player had set: it holds again.
    plan.take_shape(set_by_the_player);
    assert_eq!(plan.settings.bitrate_kbps, 20_000);
    assert_eq!(plan.bitrate_before_manual, Some(30_000));
}

#[test]
fn pyrowave_fallback_is_told_once_per_launch_across_reconnects() {
    use crate::config::CodecPreference;
    let mut launch = launch_plan();
    launch
        .record
        .claim_notice(crate::config::NOTICE_PYROWAVE_FALLBACK);
    for codec in [CodecPreference::Auto, CodecPreference::Hevc] {
        launch.settings.codec = codec;
        assert_eq!(launch.pyrowave_notice(Some("HEVC")), None);
    }
    launch.settings.codec = CodecPreference::PyroWave;
    let mut first = launch.clone();
    assert_eq!(first.pyrowave_notice(Some("HEVC")), Some("HEVC"));
    let mut retry = rejoin(first, AppRole::Stream).unwrap();
    assert_eq!(retry.pyrowave_notice(Some("HEVC")), None);
    let mut next = launch.clone();
    assert_eq!(next.pyrowave_notice(Some("AV1")), Some("AV1"));
    assert_eq!(launch.pyrowave_notice(None), None);
    let mut retry = rejoin(launch, AppRole::Stream).unwrap();
    assert_eq!(retry.pyrowave_notice(Some("AV1")), Some("AV1"));
}
