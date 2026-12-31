use super::*;

fn args(list: &[&str]) -> Result<Parsed, String> {
    parse(list.iter().map(OsString::from))
}

fn launch(host: &str, app: Option<&str>, quit_on_exit: bool) -> Parsed {
    Parsed::Launch(Launch {
        host: host.into(),
        app: app.map(Into::into),
        quit_on_exit,
        keep_open: false,
        join: None,
        options: StreamOptions::default(),
        split: None,
    })
}

#[test]
fn no_arguments_open_the_launcher() {
    assert_eq!(args(&[]), Ok(Parsed::Gui));
}

#[test]
fn a_pairing_link_is_an_argument_of_its_own() {
    let link = "rubylight://pair?v=1&host=pc&port=1&otp=4821&pass=secret&fp=00";
    assert_eq!(args(&[link]), Ok(Parsed::Link(link.into())));
    // Whatever follows the scheme is the window's to refuse, never a usage error.
    for odd in ["RUBYLIGHT://pair?v=9", "rubylight:", "rubylight://other"] {
        assert_eq!(args(&[odd]), Ok(Parsed::Link(odd.into())));
    }
    let huge = format!("rubylight://pair?{}", "a".repeat(1024 * 1024));
    assert_eq!(args(&[huge.as_str()]), Ok(Parsed::Link(huge.clone())));
    // Any other positional argument stays the error it was.
    assert_eq!(args(&["ruby"]), Err("unknown argument ruby".into()));
    assert_eq!(
        args(&["rubylightning"]),
        Err("unknown argument rubylightning".into())
    );
}

#[test]
fn a_link_cannot_add_arguments_and_errors_do_not_repeat_it() {
    let link = "rubylight://pair?otp=4821&pass=secret";
    for line in [
        vec![link, "--host", "evil"],
        vec![link, "--check-pyrowave"],
        vec![link, link],
        vec!["--host", "pc", link],
        vec!["--quit-on-exit", link],
    ] {
        let error = args(&line).unwrap_err();
        assert_eq!(error, LINK_NOT_ALONE, "{line:?}");
    }
}

// Linux and macOS (POSIX/unix): construct non-UTF-8 OsString bytes via OsStringExt.
#[cfg(unix)]
#[test]
fn a_link_that_is_not_text_is_refused_without_being_repeated() {
    use std::os::unix::ffi::OsStringExt;
    let parsed = parse([OsString::from_vec(
        b"rubylight://pair?otp=4821\xff".to_vec(),
    )]);
    assert_eq!(parsed, Ok(Parsed::Link(String::new())));
}

#[test]
fn host_app_and_quit_parse_in_any_order_and_both_forms() {
    assert_eq!(
        args(&["--host", "Gaming PC"]),
        Ok(launch("Gaming PC", None, false))
    );
    assert_eq!(
        args(&[
            "--quit-on-exit",
            "--app",
            "Steam Big Picture",
            "--host",
            "pc"
        ]),
        Ok(launch("pc", Some("Steam Big Picture"), true))
    );
    assert_eq!(
        args(&["--host=pc", "--app=Desktop"]),
        Ok(launch("pc", Some("Desktop"), false))
    );
    assert_eq!(args(&["--host", " pc "]), Ok(launch("pc", None, false)));
    assert_eq!(args(&["--help"]), Ok(Parsed::Help));
    assert_eq!(args(&["--version"]), Ok(Parsed::Version));
}

#[test]
fn wrong_command_lines_are_errors() {
    assert!(args(&["--host"]).is_err());
    assert!(args(&["--host", "--app", "x"]).is_err());
    assert!(args(&["--host="]).is_err());
    assert!(args(&["--host", "a", "--host", "b"]).is_err());
    assert!(args(&["--app", "Desktop"]).is_err());
    assert!(args(&["--quit-on-exit"]).is_err());
    assert!(args(&["--host", "pc", "--fullscreen"]).is_err());
    assert!(args(&["--quit-on-exit=yes", "--host", "pc"]).is_err());
    assert!(args(&["pc"]).is_err());
    assert!(args(&["--version=1"]).is_err());
}

fn options_of(list: &[&str]) -> StreamOptions {
    match args(list) {
        Ok(Parsed::Launch(launch)) => launch.options,
        other => panic!("{list:?}: {other:?}"),
    }
}

/// MoonDeck's command line (its `moonlightproxy.py`): options first, then `stream`.
#[test]
fn moondecks_moonlight_qt_command_line_starts_the_stream_with_its_options() {
    let parsed = args(&[
        "--audio-config",
        "7.1-surround",
        "--resolution",
        "2560x1440",
        "--fps",
        "120",
        "--hdr",
        "--bitrate",
        "60000",
        "--no-quit-after",
        "--performance-overlay",
        "--no-vsync",
        "--frame-pacing",
        "--video-codec",
        "HEVC",
        "stream",
        "Gaming PC",
        "Steam Big Picture",
    ]);
    let launch = match parsed {
        Ok(Parsed::Launch(launch)) => launch,
        other => panic!("{other:?}"),
    };
    // moonlight-qt closes once its command-line stream ends.
    assert_eq!(
        (
            launch.host.as_str(),
            launch.app.as_deref(),
            launch.quit_on_exit
        ),
        ("Gaming PC", Some("Steam Big Picture"), true)
    );
    let wanted = StreamOptions {
        resolution: Some((2560, 1440)),
        fps: Some(120),
        bitrate_kbps: Some(60000),
        codec: Some(CodecPreference::Hevc),
        audio: Some(AudioChannels::Surround71),
        hdr: Some(true),
        vsync: Some(false),
        frame_pacing: Some(true),
        overlay: Some(true),
        quit_after: Some(false),
        ..Default::default()
    };
    assert_eq!(launch.options, wanted);
}

#[test]
fn moonlight_qt_options_follow_its_spelling_and_the_last_one_wins() {
    assert_eq!(
        options_of(&["stream", "pc", "app", "--hdr", "--no-hdr"]).hdr,
        Some(false)
    );
    assert_eq!(
        options_of(&["--no-hdr", "--hdr", "--host", "pc"]).hdr,
        Some(true)
    );
    assert_eq!(
        options_of(&["--1080", "stream", "pc", "app"]).resolution,
        Some((1920, 1080))
    );
    assert_eq!(
        options_of(&["--resolution=1280X800", "--4K", "stream", "pc", "app"]).resolution,
        Some((3840, 2160))
    );
    assert_eq!(
        options_of(&["--video-codec", "h.264", "stream", "pc", "app"]).codec,
        Some(CodecPreference::H264)
    );
    assert_eq!(
        options_of(&["--video-codec=AV1", "stream", "pc", "app"]).codec,
        Some(CodecPreference::Av1)
    );
    assert_eq!(
        options_of(&["--video-codec", "auto", "stream", "pc", "app"]).codec,
        Some(CodecPreference::Auto)
    );
    assert_eq!(
        options_of(&["--video-decoder", "hardware", "stream", "pc", "app"]).decoder,
        Some(DecoderPreference::Auto)
    );
    assert_eq!(
        options_of(&["--display-mode", "borderless", "stream", "pc", "app"]).window_mode,
        Some(WindowMode::Borderless)
    );
    assert_eq!(
        options_of(&["--capture-system-keys", "fullscreen", "stream", "pc", "app"]).system_keys,
        Some((true, true))
    );
    assert_eq!(
        options_of(&["--packet-size=8192", "stream", "pc", "app"]).packet_size,
        Some(8192)
    );
    assert_eq!(
        options_of(&["--mute-on-focus-loss", "stream", "pc", "app"]).mute_on_focus_loss,
        Some(true)
    );
    assert_eq!(
        options_of(&["--no-mute-on-focus-loss", "stream", "pc", "app"]).mute_on_focus_loss,
        Some(false)
    );
    // The action is found anywhere among the words, in any case, as moonlight-qt finds it.
    assert_eq!(
        args(&["STREAM", "pc", "Desktop"]),
        Ok(Parsed::Launch(launch_of("pc", "Desktop")))
    );
    // moonlight-qt's options Nightjar has no setting for are taken, so its command lines start.
    for unused in [
        "--keep-awake",
        "--no-mouse-buttons-swap",
        "--touchscreen-trackpad",
        "--reverse-scroll-direction",
    ] {
        assert_eq!(
            options_of(&[unused, "stream", "pc", "app"]),
            StreamOptions::default(),
            "{unused}"
        );
    }
}

#[test]
fn moonlight_qts_list_names_a_host_and_takes_only_verbose() {
    // MoonDeck's call (its moonlightproxy.py `get_apps`).
    assert_eq!(
        args(&["list", "Gaming PC"]),
        Ok(Parsed::List(List {
            host: "Gaming PC".into(),
            verbose: false
        }))
    );
    assert_eq!(
        args(&["--verbose", "LIST", "pc"]),
        Ok(Parsed::List(List {
            host: "pc".into(),
            verbose: true
        }))
    );
    assert_eq!(
        args(&["list", "pc", "extra"]),
        Ok(Parsed::List(List {
            host: "pc".into(),
            verbose: false
        }))
    );
    for wrong in [
        &["list"][..],
        &["list", " "],
        &["list", "pc", "--csv"],
        &["list", "pc", "--hdr"],
        &["--host", "pc", "list", "pc"],
        &["list", "pc", "--quit-on-exit"],
        &["--verbose", "stream", "pc", "app"],
        &["--verbose", "--host", "pc"],
        &["--verbose=1", "list", "pc"],
    ] {
        assert!(args(wrong).is_err(), "{wrong:?}");
    }
    assert!(!shows_usage_box(false, &["list", "pc", "--bogus"]));
}

#[test]
fn list_prints_one_app_name_a_line_without_host_actions() {
    let terminate = App {
        control: AppControl::Terminate,
        ..app(3, "E16C", "Terminate")
    };
    let apps = vec![
        app(1, "", "Desktop"),
        app(2, "5E1F-77", "Steam Big Picture"),
        terminate,
    ];
    assert_eq!(app_names(&apps), "Desktop\nSteam Big Picture\n");
    assert_eq!(app_names(&[]), "");
}

#[test]
fn list_errors_carry_moonlight_qts_exit_codes() {
    use nightjar_core::http::Error;
    let refused = Error::Io(std::io::Error::from(std::io::ErrorKind::ConnectionRefused));
    assert_eq!(
        list_error(&refused, "pc"),
        ("Failed to connect to pc".to_owned(), LIST_NO_PC)
    );
    assert_eq!(list_error(&Error::NotPaired, "pc").1, LIST_NO_PC);
    assert!(
        list_error(&Error::NotPaired, "pc")
            .0
            .starts_with("Computer pc has not been paired.")
    );
    assert_eq!(list_error(&Error::CertificateMismatch, "pc").1, LIST_FAILED);
}

fn launch_of(host: &str, app: &str) -> Launch {
    Launch {
        host: host.into(),
        app: Some(app.into()),
        quit_on_exit: true,
        keep_open: false,
        join: None,
        options: StreamOptions::default(),
        split: None,
    }
}

#[test]
fn wrong_moonlight_qt_command_lines_are_errors() {
    for wrong in [
        &["stream"][..],
        &["stream", "pc"],
        &["stream", "pc", "app", "more"],
        &["stream", " ", "app"],
        &["--host", "pc", "stream", "pc", "app"],
        &["--fps", "sixty", "stream", "pc", "app"],
        &["--fps", "0", "stream", "pc", "app"],
        &["--bitrate", "stream", "pc", "app"],
        &["--resolution", "1080p", "stream", "pc", "app"],
        &["--resolution", "0x1080", "stream", "pc", "app"],
        &["--video-codec", "VP9", "stream", "pc", "app"],
        &["--audio-config", "quad", "stream", "pc", "app"],
        &["--hdr=yes", "stream", "pc", "app"],
        &["--no-fps", "stream", "pc", "app"],
        &["--fps", "60"],
        &["--hdr"],
    ] {
        assert!(args(wrong).is_err(), "{wrong:?}");
    }
    // A link still stands alone after moonlight-qt's words or options.
    let link = "rubylight://pair?otp=4821&pass=secret";
    assert_eq!(args(&["stream", "pc", link]), Err(LINK_NOT_ALONE.into()));
    assert_eq!(args(&["--hdr", link]), Err(LINK_NOT_ALONE.into()));
}

#[test]
fn moonlight_qt_options_change_one_streams_settings_as_moonlight_qt_does() {
    let saved = Settings {
        width: 1920,
        height: 1080,
        fps: 60,
        bitrate_kbps: 40000,
        frame_pacing: FramePacing::Latency,
        ..Default::default()
    };
    let mut settings = saved.clone();
    StreamOptions::default().apply(&mut settings);
    assert_eq!(settings, saved);
    // A resolution or rate without a bitrate gets the bitrate for them.
    let mut settings = saved.clone();
    StreamOptions {
        fps: Some(120),
        ..Default::default()
    }
    .apply(&mut settings);
    assert_eq!((settings.fps, settings.bitrate_kbps), (120, 0));
    let mut settings = saved.clone();
    let options = StreamOptions {
        resolution: Some((2560, 1600)),
        bitrate_kbps: Some(80000),
        packet_size: Some(8192),
        hdr: Some(true),
        vsync: Some(false),
        frame_pacing: Some(true),
        overlay: Some(true),
        yuv444: Some(true),
        absolute_mouse: Some(true),
        system_keys: Some((true, false)),
        mute_on_focus_loss: Some(true),
        ..Default::default()
    };
    options.apply(&mut settings);
    assert!(settings.mute_on_focus_loss, "--mute-on-focus-loss");
    assert_eq!(
        (settings.width, settings.height, settings.bitrate_kbps),
        (2560, 1600, 80000)
    );
    assert_eq!(settings.packet_size, 8192, "the run's jumbo packet size");
    assert!(settings.hdr && !settings.vsync && settings.overlay);
    assert_eq!(settings.frame_pacing, FramePacing::Smoothness);
    assert!(settings.prefer_yuv444);
    assert_eq!(settings.mouse_mode, MouseMode::Absolute);
    assert!(settings.capture_system_keys && !settings.system_keys_fullscreen_only);
    // It asks for Smoothest video from the default too.
    let mut settings = Settings::default();
    StreamOptions {
        frame_pacing: Some(true),
        ..Default::default()
    }
    .apply(&mut settings);
    assert_eq!(settings.frame_pacing, FramePacing::Smoothness);
    // A pacing already chosen that waits for the refresh stays; off is the lowest latency.
    let mut settings = Settings {
        frame_pacing: FramePacing::CapFps,
        ..saved.clone()
    };
    StreamOptions {
        frame_pacing: Some(true),
        ..Default::default()
    }
    .apply(&mut settings);
    assert_eq!(settings.frame_pacing, FramePacing::CapFps);
    StreamOptions {
        frame_pacing: Some(false),
        ..Default::default()
    }
    .apply(&mut settings);
    assert_eq!(settings.frame_pacing, FramePacing::Latency);
    // Off leaves the other choice that waits for nothing, and on replaces it.
    for (asked, then) in [(false, FramePacing::Ultra), (true, FramePacing::Smoothness)] {
        settings.frame_pacing = FramePacing::Ultra;
        StreamOptions {
            frame_pacing: Some(asked),
            ..Default::default()
        }
        .apply(&mut settings);
        assert_eq!(settings.frame_pacing, then);
    }
}

#[test]
fn stream_options_never_set_or_clear_client_commands() {
    let saved = Settings {
        client_command_start: "taskkill /im steam.exe".into(),
        client_command_end: "\"C:\\Program Files (x86)\\Steam\\steam.exe\" -silent".into(),
        client_command_wait: true,
        ..Default::default()
    };
    let mut settings = saved.clone();
    options_of(&[
        "--host",
        "pc",
        "--resolution",
        "1280x720",
        "--fps",
        "60",
        "--bitrate",
        "10000",
        "--hdr",
        "--no-vsync",
    ])
    .apply(&mut settings);
    assert_eq!(
        (
            settings.client_command_start.as_str(),
            settings.client_command_end.as_str(),
            settings.client_command_wait
        ),
        (
            saved.client_command_start.as_str(),
            saved.client_command_end.as_str(),
            true
        )
    );
    for line in [
        &["--host", "pc", "--start-command", "calc.exe"][..],
        &["--host", "pc", "--client_command_start=calc.exe"][..],
        &["stream", "pc", "app", "--end-command", "calc.exe"][..],
    ] {
        assert!(args(line).is_err(), "{line:?}");
    }
}

fn entry<'a>(
    id: u64,
    unique_id: &'a str,
    name: &'a str,
    alias: Option<&'a str>,
    paired: bool,
) -> HostEntry<'a> {
    HostEntry {
        id,
        unique_id,
        name,
        alias,
        paired,
    }
}

#[test]
fn hosts_match_by_uuid_then_name_or_alias() {
    let hosts = || {
        vec![
            entry(1, "AAAA-1111", "DESKTOP-1", Some("Living room"), true),
            entry(2, "BBBB-2222", "aaaa-1111", None, true),
            entry(3, "", "Office", None, true),
        ]
    };
    assert_eq!(
        find_host(hosts(), "aaaa-1111"),
        Ok(1),
        "a UUID wins over a name"
    );
    assert_eq!(find_host(hosts(), "desktop-1"), Ok(1));
    assert_eq!(find_host(hosts(), "LIVING ROOM"), Ok(1));
    assert_eq!(find_host(hosts(), "office"), Ok(3));
    let abroad = || {
        vec![
            entry(4, "", "ГОСТИНАЯ", None, true),
            entry(5, "", "PC", Some("Büro Übergang"), true),
        ]
    };
    assert_eq!(find_host(abroad(), "Гостиная"), Ok(4));
    assert_eq!(find_host(abroad(), "büro übergang"), Ok(5));
    assert!(
        find_host(hosts(), "").is_err(),
        "an empty UUID matches nothing"
    );
    assert!(find_host(hosts(), "Garage").unwrap_err().contains("Garage"));
}

#[test]
fn cli_selects_the_exact_local_service_key() {
    let hosts = || {
        [
            entry(1, "pc", "PC", None, true),
            entry(2, "pc#123", "PC", None, true),
            entry(3, "PC#123", "PC", None, true),
        ]
    };
    assert_eq!(find_host(hosts(), "pc"), Ok(1));
    assert_eq!(find_host(hosts(), "PC#123"), Ok(3));
    assert!(find_host(hosts(), "Pc#123").is_err());
}

#[test]
fn ambiguous_and_unpaired_hosts_are_errors() {
    let twins = vec![
        entry(1, "a", "PC", None, true),
        entry(2, "b", "pc", None, true),
    ];
    assert!(find_host(twins, "pc").unwrap_err().contains("UUID"));
    let unpaired = vec![entry(1, "a", "PC", None, false)];
    assert!(
        find_host(unpaired, "PC")
            .unwrap_err()
            .contains("not paired")
    );
}

fn app(id: i32, uuid: &str, name: &str) -> App {
    App {
        name: name.into(),
        id,
        hdr_supported: false,
        uuid: uuid.into(),
        host_index: None,
        art_version: String::new(),
        desktop: false,
        control: AppControl::None,
        monitor_resume: false,
    }
}

fn found(apps: &[App], wanted: &str) -> Result<i32, String> {
    find_app(apps, wanted).map(|a| a.id)
}

#[test]
fn apps_match_by_uuid_then_name() {
    let apps = vec![
        app(1, "", "Desktop"),
        app(2, "5E1F-77", "Steam Big Picture"),
        app(3, "x", "Steam Big Picture"),
    ];
    assert_eq!(found(&apps, "desktop"), Ok(1));
    assert_eq!(found(&apps, "5e1f-77"), Ok(2));
    // Every alphabet has names typed in lower case.
    let apps_abroad = [app(4, "", "Ведьмак 3"), app(5, "", "ÖSTERREICH")];
    assert_eq!(found(&apps_abroad, "ведьмак 3"), Ok(4));
    assert_eq!(found(&apps_abroad, "österreich"), Ok(5));
    assert!(
        found(&apps, "steam big picture")
            .unwrap_err()
            .contains("UUID")
    );
    assert!(found(&apps, "Cyberpunk").unwrap_err().contains("Cyberpunk"));
}

#[test]
fn host_actions_are_no_apps_to_stream() {
    let terminate = App {
        control: AppControl::Terminate,
        ..app(9, "E16C", "Terminate")
    };
    let apps = vec![app(1, "", "Desktop"), terminate];
    assert!(
        found(&apps, "terminate")
            .unwrap_err()
            .contains("not an app to stream")
    );
    assert!(found(&apps, "e16c").is_err());
}

fn cli(app: Option<&str>, quit_on_exit: bool) -> CliLaunch {
    CliLaunch::resolved(
        Launch {
            host: "pc".into(),
            app: app.map(Into::into),
            quit_on_exit,
            keep_open: false,
            join: None,
            options: StreamOptions::default(),
            split: None,
        },
        7,
    )
}

fn seen(answered: bool, apps: AppsSeen) -> Seen {
    Seen {
        identity: true,
        host: Some(HostSeen {
            answered,
            paired: true,
            offline: None,
            can_wake: false,
            running: None,
            confirms_replacement: false,
            apps,
        }),
        message: None,
        waking: false,
        busy: false,
        confirming: false,
        usb: false,
    }
}

/// The PC as `seen` with the apps loaded and `running` running.
fn running(apps: Vec<App>, running: Option<(i32, Option<&str>)>, confirms: bool) -> Seen {
    let mut seen = seen(true, AppsSeen::Loaded(apps));
    let host = seen.host.as_mut().unwrap();
    host.running = running.map(|(id, uuid)| (id, uuid.map(Into::into)));
    host.confirms_replacement = confirms;
    seen
}

#[test]
fn an_app_is_loaded_and_launched_once() {
    let mut c = cli(Some("desktop"), false);
    assert_eq!(
        c.next(&Seen {
            identity: false,
            ..seen(false, AppsSeen::NotLoaded)
        }),
        Step::Wait
    );
    assert_eq!(c.next(&seen(false, AppsSeen::NotLoaded)), Step::Wait);
    assert_eq!(c.next(&seen(true, AppsSeen::NotLoaded)), Step::LoadApps(7));
    assert_eq!(c.next(&seen(true, AppsSeen::NotLoaded)), Step::Wait);
    assert_eq!(c.next(&seen(true, AppsSeen::Loading)), Step::Wait);
    let apps = || AppsSeen::Loaded(vec![app(1, "", "Steam"), app(5, "", "Desktop")]);
    assert_eq!(c.next(&seen(true, apps())), Step::Launch(7, 5, false));
    let busy = |s: Seen| Seen { busy: true, ..s };
    assert_eq!(c.next(&busy(seen(true, apps()))), Step::Wait);
}

/// The second screen of a first that joined another device's game joins it by its id: the PC
/// reports no running game to this device, and the name may name no listed app.
#[test]
fn a_join_resumes_the_game_by_its_id() {
    let mut c = cli(Some("Running game"), true);
    c.launch.join = Some(9);
    let apps = || AppsSeen::Loaded(vec![app(1, "", "Steam"), app(5, "", "Desktop")]);
    assert_eq!(c.next(&seen(true, apps())), Step::Launch(7, 9, true));
}

#[test]
fn a_list_that_drops_back_to_unloaded_is_asked_for_again() {
    let mut c = cli(Some("desktop"), false);
    assert_eq!(c.next(&seen(true, AppsSeen::NotLoaded)), Step::LoadApps(7));
    assert_eq!(c.next(&seen(true, AppsSeen::Loading)), Step::Wait);
    assert_eq!(c.next(&seen(true, AppsSeen::NotLoaded)), Step::LoadApps(7));
    assert_eq!(c.next(&seen(true, AppsSeen::NotLoaded)), Step::Wait);
}

#[test]
fn the_running_app_is_resumed_and_another_one_is_an_error() {
    let apps = || vec![app(1, "", "Steam"), app(5, "D-5", "Desktop")];
    let mut c = cli(Some("desktop"), false);
    assert_eq!(
        c.next(&running(apps(), Some((5, None)), false)),
        Step::Launch(7, 5, true)
    );
    // A UUID decides when both sides have one.
    let mut c = cli(Some("desktop"), false);
    assert_eq!(
        c.next(&running(apps(), Some((1, Some("D-5"))), false)),
        Step::Launch(7, 5, true)
    );
    let mut c = cli(Some("desktop"), false);
    assert_eq!(
        c.next(&running(apps(), Some((1, None)), false)),
        Step::Fail("the PC is running Steam; quit it first or start that app instead".into())
    );
    // A PC that asks its user before replacing the running app gets a plain launch.
    let mut c = cli(Some("desktop"), false);
    assert_eq!(
        c.next(&running(apps(), Some((1, None)), true)),
        Step::Launch(7, 5, false)
    );
    // Resume and the other special tiles are never resumed themselves.
    let resume_tile = App {
        control: AppControl::Resume,
        ..app(8, "", "Resume")
    };
    let mut c = cli(Some("resume"), false);
    assert_eq!(
        c.next(&running(vec![resume_tile], Some((1, None)), false)),
        Step::Launch(7, 8, false)
    );
}

/// A wheel that comes along holds the start until the PC has told what it takes, 2 seconds at most.
#[test]
fn a_start_waits_a_moment_for_the_pc_that_a_usb_device_comes_along_to() {
    let apps = || AppsSeen::Loaded(vec![app(5, "", "Desktop")]);
    let coming = |usb| Seen {
        usb,
        ..seen(true, apps())
    };
    let mut c = cli(Some("desktop"), false);
    assert_eq!(c.usb_left(), None);
    assert_eq!(c.next(&coming(false)), Step::Launch(7, 5, false));

    for keep_open in [false, true] {
        let start = || {
            let mut c = cli(Some("desktop"), false);
            c.launch.keep_open = keep_open;
            assert_eq!(c.next(&coming(true)), Step::Wait);
            assert!(c.usb_left().is_some_and(|left| left <= USB_LIMIT));
            c
        };
        let launch = if keep_open {
            Step::Play(7, 5)
        } else {
            Step::Launch(7, 5, false)
        };
        let mut told = start();
        assert_eq!(told.next(&coming(false)), launch);
        let mut silent = start();
        silent.usb_since = Some(Instant::now() - USB_LIMIT);
        assert_eq!(silent.usb_left().unwrap_or_default(), Duration::ZERO);
        assert_eq!(silent.next(&coming(true)), launch);
    }

    let mut c = cli(Some("desktop"), false);
    assert!(c.brings_usb());
    c.next(&coming(false));
    assert!(!c.brings_usb(), "launched");
    assert!(!cli(None, false).brings_usb(), "only the app list opens");
    let mut c = cli(Some("desktop"), false);
    c.launch.join = Some(9);
    assert!(!c.brings_usb(), "a second screen");
}

#[test]
fn a_launch_the_launcher_drops_ends_the_start() {
    let apps = || AppsSeen::Loaded(vec![app(1, "", "Steam")]);
    let launch =
        |c: &mut CliLaunch| assert_eq!(c.next(&seen(true, apps())), Step::Launch(7, 1, false));
    // Dropped without a message (the app vanished, no identity): an error.
    let mut c = cli(Some("Steam"), false);
    launch(&mut c);
    assert_eq!(
        c.next(&seen(true, apps())),
        Step::Fail("the stream did not start".into())
    );
    // Cancelled by the user: closed without an error.
    let mut c = cli(Some("Steam"), false);
    launch(&mut c);
    c.cancel();
    assert_eq!(c.next(&seen(true, apps())), Step::Close);
    // Still connecting after the backstop.
    let mut c = cli(Some("Steam"), false);
    launch(&mut c);
    c.started = Instant::now() - LAUNCH_LIMIT - Duration::from_secs(1);
    let busy = Seen {
        busy: true,
        ..seen(true, apps())
    };
    assert_eq!(
        c.next(&busy),
        Step::Fail("the stream did not start in time".into())
    );
}

#[test]
fn the_start_waits_for_the_replace_prompt_and_its_cancel_closes() {
    let apps = || vec![app(1, "", "Steam"), app(5, "", "Desktop")];
    let refused = || running(apps(), Some((1, None)), true);
    let confirming = || Seen {
        confirming: true,
        ..refused()
    };
    for confirm in [true, false] {
        let mut c = cli(Some("desktop"), false);
        assert_eq!(c.next(&refused()), Step::Launch(7, 5, false));
        // The PC refused the launch and the launcher asks, however long the user takes.
        c.started = Instant::now() - LAUNCH_LIMIT - Duration::from_secs(1);
        assert_eq!(c.next(&confirming()), Step::Wait);
        if confirm {
            // The launch with the answer gets the full limit.
            assert_eq!(
                c.next(&Seen {
                    busy: true,
                    ..refused()
                }),
                Step::Wait
            );
            c.streaming_began();
            assert_eq!(c.next(&refused()), Step::Wait);
        } else {
            // Cancelling the prompt cancels the start, without an error.
            c.cancel();
            assert_eq!(c.next(&refused()), Step::Close);
            assert!(c.failed.is_none());
        }
    }
}

#[test]
fn a_message_or_an_unreachable_pc_fails_the_start_at_once() {
    let mut c = cli(Some("Steam"), false);
    let message = Seen {
        message: Some("Nightjar's identity: could not be read".into()),
        ..seen(false, AppsSeen::NotLoaded)
    };
    assert_eq!(
        c.next(&message),
        Step::Fail("Nightjar's identity: could not be read".into())
    );
    let mut c = cli(Some("Steam"), false);
    let mut offline = seen(false, AppsSeen::NotLoaded);
    offline.host.as_mut().unwrap().offline = Some("connection refused".into());
    assert_eq!(
        c.next(&offline),
        Step::Fail("the PC pc cannot be reached: connection refused".into())
    );
}

/// The PC as [`seen`], asleep at an address it can be woken at.
fn asleep(waking: bool) -> Seen {
    let mut seen = seen(false, AppsSeen::NotLoaded);
    let host = seen.host.as_mut().unwrap();
    host.offline = Some("timed out".into());
    host.can_wake = true;
    seen.waking = waking;
    seen
}

#[test]
fn a_sleeping_pc_is_woken_once_and_the_app_starts_when_it_answers() {
    let mut c = cli(Some("Steam"), true);
    assert_eq!(c.next(&asleep(false)), Step::Wake(7));
    // Waking takes longer than an awake PC gets to answer; its own limit counts.
    c.started = Instant::now() - START_LIMIT - Duration::from_secs(1);
    assert_eq!(c.next(&asleep(true)), Step::Wait);
    assert_eq!(c.next(&seen(false, AppsSeen::NotLoaded)), Step::Wait);
    assert_eq!(c.next(&seen(true, AppsSeen::NotLoaded)), Step::LoadApps(7));
    let apps = AppsSeen::Loaded(vec![app(1, "", "Steam")]);
    assert_eq!(c.next(&seen(true, apps)), Step::Launch(7, 1, false));
}

#[test]
fn a_wake_that_fails_or_is_cancelled_ends_the_start() {
    let mut c = cli(Some("Steam"), true);
    assert_eq!(c.next(&asleep(false)), Step::Wake(7));
    let failed = Seen {
        message: Some("The PC did not wake up: no answer".into()),
        ..asleep(false)
    };
    assert_eq!(
        c.next(&failed),
        Step::Fail("The PC did not wake up: no answer".into())
    );
    // Without a word of its own, the PC still cannot be reached: it is not woken again.
    let mut c = cli(Some("Steam"), true);
    assert_eq!(c.next(&asleep(false)), Step::Wake(7));
    assert_eq!(
        c.next(&asleep(false)),
        Step::Fail("the PC pc cannot be reached: timed out".into())
    );
    let mut c = cli(Some("Steam"), true);
    assert_eq!(c.next(&asleep(false)), Step::Wake(7));
    assert_eq!(c.next(&asleep(true)), Step::Wait);
    c.cancel();
    assert_eq!(c.next(&asleep(false)), Step::Close);
}

/// A shortcut's start (`game_shortcut`) becomes the window's own once the PC answers: another
/// running game is the window's question there, not an error that closes it.
#[test]
fn a_shortcut_hands_the_game_to_the_window_also_beside_a_running_one() {
    let mut c = cli(Some("Steam"), false);
    c.launch.keep_open = true;
    assert_eq!(c.next(&asleep(false)), Step::Wake(7));
    let apps = vec![app(1, "", "Steam"), app(5, "", "Desktop")];
    assert_eq!(
        c.next(&running(apps, Some((5, None)), false)),
        Step::Play(7, 1)
    );
    let mut c = cli(Some("Gone"), false);
    c.launch.keep_open = true;
    let apps = vec![app(1, "", "Steam")];
    assert!(matches!(c.next(&running(apps, None, false)), Step::Fail(_)));
}

#[test]
fn keep_open_takes_a_pc_and_a_game_and_nothing_else() {
    let Ok(Parsed::Launch(start)) = args(&["--host", "pc", "--app", "Steam", "--keep-open"]) else {
        panic!("a shortcut's command line");
    };
    assert!(start.keep_open);
    // Nobody but the shortcut's box could say why Nightjar did not open.
    assert!(shows_error_box(Some(&start)));
    assert!(args(&["--keep-open"]).is_err());
    assert!(args(&["--host", "pc", "--keep-open", "--quit-on-exit"]).is_err());
    assert!(args(&["--host", "pc", "--keep-open", "--fps", "60"]).is_err());
    assert!(args(&["--keep-open", "stream", "pc", "app"]).is_err());
    let split = [
        "--host",
        "a",
        "--app",
        "x",
        "--split-host",
        "b",
        "--split-app",
        "y",
    ];
    assert!(args(&split).is_ok());
    assert!(args(&[&split[..], &["--keep-open"]].concat()).is_err());
}

#[test]
fn a_start_can_be_given_up_before_anything_was_asked_for() {
    let mut c = cli(Some("Steam"), true);
    assert!(c.waits(), "from its first moment");
    c.cancel();
    assert!(c.waits(), "the launcher has nothing to cancel yet");
    c.give_up();
    assert!(!c.waits());
    assert_eq!(c.next(&seen(false, AppsSeen::NotLoaded)), Step::Close);

    let mut c = cli(Some("Steam"), false);
    let loaded = AppsSeen::Loaded(vec![app(1, "", "Steam")]);
    assert_eq!(c.next(&seen(true, loaded)), Step::Launch(7, 1, false));
    assert!(c.waits());
    c.streaming_began();
    c.give_up();
    assert!(!c.waits() && !c.stream_ended(None));
}

#[test]
fn a_second_screen_never_wakes_the_pc_of_the_stream_it_joins() {
    let mut c = cli(Some("Running game"), true);
    c.launch.join = Some(9);
    assert_eq!(
        c.next(&asleep(false)),
        Step::Fail("the PC pc cannot be reached: timed out".into())
    );
}

#[test]
fn only_a_start_without_a_frontend_shows_an_error_box() {
    assert!(shows_error_box(None));
    let launch = Launch {
        host: "pc".into(),
        app: None,
        quit_on_exit: true,
        keep_open: false,
        join: None,
        options: StreamOptions::default(),
        split: None,
    };
    assert!(!shows_error_box(Some(&launch)));
}

#[test]
fn the_usage_is_boxed_only_without_a_console_and_never_for_a_frontend_start() {
    // A console prints it; a box on top would only be in the way.
    assert!(!shows_usage_box(true, &["--help"]));
    assert!(!shows_usage_box(true, &["--bogus"]));
    // Without one the box is the only place it shows.
    assert!(shows_usage_box(false, &["--help"]));
    assert!(shows_usage_box(false, &["--app", "Desktop"]));
    // A frontend's wrong command line ends at once, in stderr.
    assert!(!shows_usage_box(false, &["--host", "pc", "--bogus"]));
    assert!(!shows_usage_box(false, &["--bogus", "--host=pc"]));
    assert!(shows_usage_box(false, &["--hostname"]));
    assert!(!shows_usage_box(false, &["--bogus", "stream", "pc", "app"]));
}

#[test]
fn without_an_app_the_app_list_opens_once() {
    let mut c = cli(None, false);
    assert_eq!(c.next(&seen(false, AppsSeen::NotLoaded)), Step::OpenApps(7));
    assert_eq!(c.next(&seen(true, AppsSeen::NotLoaded)), Step::Wait);
}

#[test]
fn a_missing_app_a_failed_list_a_silent_pc_or_a_failed_start_are_errors() {
    let mut c = cli(Some("Cyberpunk"), false);
    assert!(matches!(
        c.next(&seen(true, AppsSeen::Loaded(vec![app(1, "", "Steam")]))),
        Step::Fail(_)
    ));
    let mut c = cli(Some("Steam"), false);
    assert!(matches!(
        c.next(&seen(true, AppsSeen::Failed("timeout".into()))),
        Step::Fail(_)
    ));
    let mut c = cli(Some("Steam"), false);
    assert!(matches!(
        c.next(&Seen {
            host: None,
            ..seen(true, AppsSeen::NotLoaded)
        }),
        Step::Fail(_)
    ));
    let mut c = cli(Some("Steam"), false);
    c.started = Instant::now() - START_LIMIT - Duration::from_secs(1);
    assert!(matches!(
        c.next(&seen(false, AppsSeen::NotLoaded)),
        Step::Fail(_)
    ));
    let mut c = cli(Some("Steam"), false);
    assert_eq!(
        c.next(&seen(true, AppsSeen::Loaded(vec![app(1, "", "Steam")]))),
        Step::Launch(7, 1, false)
    );
    let failed = Seen {
        message: Some("The stream could not start: no video".into()),
        ..seen(true, AppsSeen::NotLoaded)
    };
    assert_eq!(
        c.next(&failed),
        Step::Fail("The stream could not start: no video".into())
    );
}

#[test]
fn quit_on_exit_closes_after_the_stream_and_keeps_its_error() {
    let mut c = cli(Some("Steam"), true);
    assert!(!c.stream_ended(None), "no stream ran yet");
    c.streaming_began();
    assert!(c.stream_ended(None));
    assert_eq!(c.failed, None);
    let mut c = cli(Some("Steam"), true);
    c.streaming_began();
    assert!(c.stream_ended(Some("The stream ended: host error".into())));
    assert_eq!(c.failed.as_deref(), Some("The stream ended: host error"));
    let mut c = cli(Some("Steam"), false);
    c.streaming_began();
    assert!(
        !c.stream_ended(None),
        "without --quit-on-exit the launcher stays"
    );
}

#[test]
fn an_app_matches_its_name_without_the_legacy_ordering_prefix() {
    let apps = vec![
        app(1, "", "\u{200b}\u{200c}MoonDeckStream"),
        app(2, "", "Desktop"),
    ];
    assert_eq!(found(&apps, "MoonDeckStream"), Ok(1));
    assert_eq!(found(&apps, "\u{200b}Desktop"), Ok(2));
}

#[test]
fn the_second_screens_command_line_is_a_frontend_start_with_its_monitor() {
    use nightjar_desktop_media::second_screen::{args, split_flag, split_join};
    let args = args("PC-UUID", "Game, the sequel", (2560, -40), None);
    let (rest, join) = split_join(args);
    assert_eq!(join, Ok(None));
    let (rest, point) = split_flag(rest);
    assert_eq!(point, Ok(Some((2560, -40))));
    match crate::cli::parse(rest) {
        Ok(crate::cli::Parsed::Launch(launch)) => {
            assert_eq!(launch.host, "PC-UUID");
            assert_eq!(launch.app.as_deref(), Some("Game, the sequel"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_joined_game_goes_to_the_second_screen_by_its_id() {
    use nightjar_core::http::{App, AppControl};
    use nightjar_desktop_config::config::HostRecord;
    use nightjar_desktop_media::second_screen::{
        args, joined_running, split_flag, split_join, target,
    };
    let mk_app = |name: &str, id: i32, uuid: &str, control: AppControl| App {
        name: name.into(),
        id,
        hdr_supported: false,
        uuid: uuid.into(),
        host_index: None,
        art_version: String::new(),
        desktop: false,
        control,
        monitor_resume: false,
    };
    let os = |s: &[&str]| s.iter().map(std::ffi::OsString::from).collect::<Vec<_>>();
    let (rest, join) = split_join(args("PC-UUID", "GAME-UUID", (0, 0), Some(77)));
    assert_eq!(join, Ok(Some(77)));
    let (rest, point) = split_flag(rest);
    assert_eq!(point, Ok(Some((0, 0))));
    assert!(matches!(
        crate::cli::parse(rest),
        Ok(crate::cli::Parsed::Launch(_))
    ));
    for bad in [
        &["--second-screen-join=x"][..],
        &["--second-screen-join="],
        &["--second-screen-join=1", "--second-screen-join=2"],
    ] {
        let (rest, join) = split_join(os(bad));
        assert!(join.is_err() && rest.is_empty(), "{bad:?}");
    }
    let pc = HostRecord {
        unique_id: "PC-UUID".into(),
        ..HostRecord::default()
    };
    let resume = mk_app("Resume", 9, "RESUME-UUID", AppControl::Resume);
    let game = mk_app("Game", 77, "GAME-UUID", AppControl::None);
    assert_eq!(
        target(
            &pc,
            &resume,
            &[resume.clone(), game],
            joined_running(None, Some(77))
        ),
        Ok(("PC-UUID".into(), "GAME-UUID".into()))
    );
    assert_eq!(
        joined_running(Some((3, Some("X"))), Some(77)),
        Some((3, Some("X"))),
        "what the PC reports wins"
    );
}

#[test]
fn list_falls_back_through_candidate_host_addresses() {
    let candidates = vec!["192.0.2.1".to_owned(), "198.51.100.2".to_owned()];
    let mut tried = Vec::new();
    let apps = list_apps_from_addresses(&candidates, "192.0.2.1", |addr| {
        tried.push(addr.to_owned());
        if addr == "192.0.2.1" {
            Err(("timeout".into(), 1))
        } else {
            Ok(vec![app(1, "", "Desktop")])
        }
    })
    .unwrap();
    assert_eq!(tried, candidates);
    assert_eq!(app_names(&apps), "Desktop\n");
}

#[test]
fn disable_ui_gamepad_flag_splits_cleanly_for_gui_and_stream_launches() {
    let os = |slice: &[&str]| slice.iter().map(OsString::from).collect::<Vec<_>>();
    let (rest, disabled) = split_disable_ui_gamepad(os(&["--disable-ui-gamepad"]));
    assert!(disabled);
    assert_eq!(parse(rest), Ok(Parsed::Gui));

    let (rest, disabled) = split_disable_ui_gamepad(os(&[
        "--disable-ui-gamepad",
        "--host",
        "Office",
        "--app",
        "Desktop",
    ]));
    assert!(disabled);
    assert!(
        matches!(parse(rest), Ok(Parsed::Launch(l)) if l.host == "Office" && l.app.as_deref() == Some("Desktop"))
    );

    let (rest, disabled) = split_disable_ui_gamepad(os(&["--host", "Office"]));
    assert!(!disabled);
    assert!(matches!(parse(rest), Ok(Parsed::Launch(l)) if l.host == "Office"));

    // Pairing link stays standalone and untouched.
    let (rest, disabled) =
        split_disable_ui_gamepad(os(&["rubylight://pair?otp=1234", "--disable-ui-gamepad"]));
    assert!(!disabled);
    assert_eq!(rest.len(), 2);
}

#[test]
fn second_screen_join_launches_immediately_via_host_seen_without_waiting_for_applist() {
    use crate::hosts::{Apps, Hosts, Reach};
    use nightjar_desktop_config::config::HostRecord;
    use std::sync::Arc;

    for (apps, cli_app) in [
        (Apps::NotLoaded, Some("GAME-UUID".to_owned())),
        (
            Apps::Loaded(Arc::new(vec![app(77, "GAME-UUID", "Game")])),
            Some("GAME-UUID".to_owned()),
        ),
        (Apps::Loading, None),
    ] {
        let mut hosts = Hosts::without_discovery(
            vec![HostRecord {
                unique_id: "uid-1".into(),
                name: "PC".into(),
                server_certificate: Some("CERT".into()),
                ..Default::default()
            }],
            Arc::new(|| {}),
        );
        let id = hosts.list[0].id;
        let info_xml = r#"<?xml version="1.0" encoding="utf-8"?><root status_code="200"><hostname>PC</hostname><uniqueid>uid-1</uniqueid><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>1</PairStatus><state>SUNSHINE_SERVER_FREE</state></root>"#;
        hosts.list[0].reach = Reach::Online;
        hosts.list[0].info = Some(
            nightjar_core::http::ServerInfo::parse(info_xml, 47989).expect("valid host serverinfo"),
        );
        hosts.list[0].apps = apps;

        let mut c = CliLaunch::new(
            Launch {
                host: "uid-1".into(),
                app: cli_app,
                quit_on_exit: true,
                keep_open: false,
                join: Some(77),
                options: StreamOptions::default(),
                split: None,
            },
            &hosts,
        )
        .expect("paired saved host resolves");

        let host_seen = c.host_seen(&hosts).expect("host is visible");
        assert!(matches!(host_seen.apps, AppsSeen::NotLoaded));
        assert_eq!(
            c.next(&Seen {
                identity: true,
                host: Some(host_seen),
                message: None,
                waking: false,
                busy: false,
                confirming: false,
                usb: false,
            }),
            Step::Launch(id, 77, true),
            "--second-screen-join must launch immediately without stalling on LoadApps"
        );
    }
}

#[test]
fn split_mcp_bridge_defaults_dev_off_and_parses_opt_in_flag() {
    let (rest, cfg) = split_mcp_bridge(vec![
        OsString::from("--enable-mcp-bridge"),
        OsString::from("--host"),
        OsString::from("PC"),
    ])
    .unwrap();
    assert_eq!(rest, vec![OsString::from("--host"), OsString::from("PC")]);
    assert!(cfg.enabled);
    assert!(!cfg.allow_control);
    assert!(!cfg.allow_dev);

    let (rest, cfg) = split_mcp_bridge(vec![
        OsString::from("--enable-mcp-bridge"),
        OsString::from("--mcp-allow-control"),
        OsString::from("--mcp-allow-dev"),
        OsString::from("--mcp-socket=/tmp/nj.sock"),
    ])
    .unwrap();
    assert!(rest.is_empty());
    assert!(cfg.enabled);
    assert!(cfg.allow_control);
    assert!(cfg.allow_dev);
    assert_eq!(cfg.socket, Some(std::path::PathBuf::from("/tmp/nj.sock")));
}

#[test]
fn split_screen_names_a_second_pc_and_game() {
    use nightjar_policy::split_screen::Layout;
    let parsed = args(&[
        "--host",
        "pc-a",
        "--app",
        "Game A",
        "--split-host",
        "pc-b",
        "--split-app",
        "Game B",
        "--split-layout",
        "top-bottom",
        "--split-share=60",
        "--split-resolution",
        "3840x2160",
        "--split-bitrate",
        "1500000",
    ]);
    let Ok(Parsed::Launch(launch)) = parsed else {
        panic!("not a launch: {parsed:?}");
    };
    assert_eq!(
        launch.split,
        Some(SplitTarget {
            host: "pc-b".into(),
            app: "Game B".into(),
            layout: Layout::TopBottom,
            share: 60,
            resolution: Some((3840, 2160)),
            bitrate_kbps: 1_500_000,
        })
    );
    // Without the rest: side by side, an even share, the screen's own size, Automatic.
    let Ok(Parsed::Launch(launch)) = args(&[
        "--host",
        "a",
        "--app",
        "x",
        "--split-host",
        "b",
        "--split-app",
        "y",
    ]) else {
        panic!("not a launch");
    };
    let split = launch.split.expect("split screen");
    assert_eq!(
        (
            split.layout,
            split.share,
            split.resolution,
            split.bitrate_kbps
        ),
        (Layout::SideBySide, 50, None, 0)
    );
}

#[test]
fn split_screen_refuses_what_it_cannot_start() {
    let base = ["--host", "a", "--app", "x"];
    let with = |more: &[&str]| args(&base.iter().chain(more).copied().collect::<Vec<_>>());
    assert!(with(&["--split-host", "b"]).is_err(), "no second game");
    assert!(with(&["--split-app", "y"]).is_err(), "no second PC");
    assert!(
        with(&[
            "--split-layout",
            "diagonal",
            "--split-host",
            "b",
            "--split-app",
            "y"
        ])
        .is_err()
    );
    assert!(
        with(&[
            "--split-share",
            "95",
            "--split-host",
            "b",
            "--split-app",
            "y"
        ])
        .is_err()
    );
    assert!(
        with(&[
            "--split-share",
            "half",
            "--split-host",
            "b",
            "--split-app",
            "y"
        ])
        .is_err()
    );
    assert!(
        with(&[
            "--split-resolution",
            "big",
            "--split-host",
            "b",
            "--split-app",
            "y"
        ])
        .is_err()
    );
    assert!(
        with(&[
            "--split-bitrate",
            "lots",
            "--split-host",
            "b",
            "--split-app",
            "y"
        ])
        .is_err()
    );
    assert!(
        args(&["--host", "a", "--split-host", "b", "--split-app", "y"]).is_err(),
        "no first game"
    );
    assert!(
        args(&["--split-host", "b", "--split-app", "y"]).is_err(),
        "no first PC"
    );
}
