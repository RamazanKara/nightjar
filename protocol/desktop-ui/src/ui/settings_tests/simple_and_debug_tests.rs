//! Settings tests for display layers, decoder queue, simple profile, debug visibility, and vibration.

use super::*;

#[test]
fn display_arrangement_holds_virtual_display_and_a_pick_writes_both_keys() {
    use crate::config::HostDisplay;
    let row = "PC display mode";
    // A pair the old rows could leave: shown as it streams, and left as it is until a pick.
    let saved = Settings {
        host_display: HostDisplay::Physical,
        virtual_display: true,
        ..Settings::default()
    };
    let mut f = settings_with(saved.clone());
    f.l.settings_view.section = "Display & image";
    f.l.settings_view.more = [true; crate::ui::settings::SECTION_COUNT];
    f.settle();
    assert_eq!(
        row_words(&f, row),
        ["Physical display", "Reset"],
        "Reset puts both keys back"
    );
    assert!(
        !shows(&f, "PC render resolution"),
        "Physical display has no virtual display: {:?}",
        f.drawn
    );
    assert_eq!(f.l.settings, saved, "drawing it changes nothing");
    click_value(&mut f, row, "Physical display");
    for choice in DISPLAY_CHOICES {
        assert!(
            shows(&f, display_choice_name(choice)),
            "{choice:?} is offered: {:?}",
            f.drawn
        );
    }
    click_last(&mut f, "Virtual display");
    f.settle();
    assert_eq!(
        (f.l.settings.host_display, f.l.settings.virtual_display),
        (HostDisplay::HostDefault, true)
    );
    assert!(shows(&f, "PC render resolution"));
    click_value(&mut f, row, "Virtual display");
    click_last(&mut f, "Virtual display only");
    f.settle();
    assert_eq!(
        (f.l.settings.host_display, f.l.settings.virtual_display),
        (HostDisplay::Exclusive, true)
    );
    click_value(&mut f, row, "Virtual display only");
    click_last(&mut f, "Use PC setting");
    f.settle();
    assert_eq!(
        (f.l.settings.host_display, f.l.settings.virtual_display),
        (HostDisplay::HostDefault, false)
    );
    assert!(
        !shows(&f, "Virtual display"),
        "no row of its own: {:?}",
        f.drawn
    );
}

#[test]
fn a_pc_without_display_modes_offers_only_the_virtual_display_switch() {
    use crate::config::HostDisplay;
    let xml = "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><hostname>PC</hostname><uniqueid>uid</uniqueid><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>1</PairStatus><currentgame>0</currentgame><state>SUNSHINE_SERVER_FREE</state><Permission>1</Permission></root>";
    let info = nightjar_policy::http::ServerInfo::parse(xml, 47989).expect("the answer parses");
    // Settings ask for Exclusive, which this PC never receives: its page shows what it streams.
    let mut f = Frames::with(
        record("PC", true, false),
        Reach::Online,
        Some(info),
        Vec::new(),
    );
    f.size = vec2(1280.0, 12000.0);
    f.l.settings = Settings {
        host_display: HostDisplay::Exclusive,
        virtual_display: false,
        ..Settings::default()
    };
    f.l.settings_view.section = "Display & image";
    f.l.settings_view.more = [true; crate::ui::settings::SECTION_COUNT];
    let id = f.hosts.list[0].id;
    f.l.open_host_settings(id, &f.hosts.list[0]);
    f.settle();
    let row = "PC display mode";
    let note = "This PC doesn’t take display arrangements: it streams as shown here, not as Virtual display only";
    assert_eq!(row_words(&f, row), ["Use PC setting", "Keep this value"]);
    assert!(shows(&f, note), "the row says why: {:?}", f.drawn);
    click_value(&mut f, row, "Keep this value");
    let kept = f.l.edit_overrides.apply(&Settings {
        virtual_display: true,
        ..f.l.settings.clone()
    });
    assert_eq!(
        (kept.host_display, kept.virtual_display),
        (HostDisplay::HostDefault, false)
    );
    assert_eq!(row_words(&f, row), ["Use PC setting", "Use default"]);
    click_value(&mut f, row, "Use default");
    assert_eq!(f.l.edit_settings.host_display, HostDisplay::Exclusive);
    click_value(&mut f, row, "Use PC setting");
    assert!(
        shows(&f, "Virtual display") && !shows(&f, "Virtual display only"),
        "two choices: {:?}",
        f.drawn
    );
    click_last(&mut f, "Virtual display");
    f.settle();
    assert_eq!(row_words(&f, row), ["Virtual display", "Use default"]);
    assert!(!shows(&f, note), "a choice made here clears it");
}

#[test]
fn a_layer_holding_one_key_of_a_row_keeps_it_alone_until_a_value_is_chosen() {
    use crate::config::HostDisplay;
    // As the separate Virtual display row saved it: the PC's own switch, its arrangement inherited.
    let mut pc = record("PC", true, false);
    pc.settings = Some(serde_json::from_str(r#"{"virtual_display":true}"#).unwrap());
    let mut f = Frames::new(pc, Reach::Online);
    f.size = vec2(1280.0, 12000.0);
    f.l.settings = Settings {
        host_display: HostDisplay::Exclusive,
        ..Settings::default()
    };
    f.l.settings_view.section = "Display & image";
    f.l.settings_view.more = [true; crate::ui::settings::SECTION_COUNT];
    let id = f.hosts.list[0].id;
    f.l.open_host_settings(id, &f.hosts.list[0]);
    f.settle();
    f.settle();
    let row = "PC display mode";
    assert!(
        row_words(&f, row).contains(&"Virtual display only"),
        "it streams the inherited arrangement: {:?}",
        row_words(&f, row)
    );
    assert!(
        !f.l.edit_overrides.has(&["host_display"]),
        "drawing the page adds nothing to the PC's layer"
    );
    assert!(f.l.edit_overrides.has(&["virtual_display"]));
    // A pick writes both keys into the PC's layer.
    click_value(&mut f, row, "Virtual display only");
    click_last(&mut f, "Virtual display");
    f.settle();
    assert!(
        f.l.edit_overrides.has(&["host_display"]) && f.l.edit_overrides.has(&["virtual_display"])
    );
    assert_eq!(
        (
            f.l.edit_settings.host_display,
            f.l.edit_settings.virtual_display
        ),
        (HostDisplay::HostDefault, true)
    );
}

#[test]
fn an_arrangement_picked_on_a_pcs_page_leaves_its_virtual_display_switch_to_the_settings() {
    use crate::config::HostDisplay;
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = vec2(1280.0, 12000.0);
    f.l.settings_view.section = "Display & image";
    f.l.settings_view.more = [true; crate::ui::settings::SECTION_COUNT];
    let id = f.hosts.list[0].id;
    f.l.open_host_settings(id, &f.hosts.list[0]);
    f.settle();
    let row = "PC display mode";
    // An arrangement: only host_display goes into the PC's settings, so Remote Monitor there keeps
    // following the main settings' switch, as before the merge.
    click_value(&mut f, row, "Use PC setting");
    click_last(&mut f, "Extend");
    f.settle();
    assert_eq!(f.l.edit_settings.host_display, HostDisplay::Extended);
    assert!(f.l.edit_overrides.has(&["host_display"]));
    assert!(
        !f.l.edit_overrides.has(&["virtual_display"]),
        "the switch stays the main settings'"
    );
    // Virtual display and the PC's own setting set the switch too, as on Android.
    click_value(&mut f, row, "Extend");
    click_last(&mut f, "Virtual display");
    f.settle();
    assert!(
        f.l.edit_overrides.has(&["host_display"]) && f.l.edit_overrides.has(&["virtual_display"])
    );
    assert_eq!(
        (
            f.l.edit_settings.host_display,
            f.l.edit_settings.virtual_display
        ),
        (HostDisplay::HostDefault, true)
    );
}

#[test]
fn the_simple_layer_writes_and_reads_the_settings_it_stands_for() {
    let display = Display {
        width: 2560,
        height: 1440,
        refresh_hz: 120.0,
        refresh_reported: true,
    };
    let caps = simple_caps(&display, false, true);
    let mut s = Settings::default();
    let recommended = simple::recommended(&caps);
    simple_apply(&mut s, &display, &caps, recommended);
    assert_eq!(
        (s.width, s.height, s.fps),
        (0, 0, 0),
        "the screen's own size and rate"
    );
    assert_eq!(s.frame_pacing, FramePacing::STANDARD);
    assert!(s.vrr);
    assert_eq!(s.bitrate_kbps, 0, "the bitrate for the size and rate");
    assert!(!s.hdr);
    let (choices, custom) = simple_state(&s, &display, &caps, true);
    assert!(!custom);
    assert_eq!(choices, recommended);
    // One changed advanced setting reads as Custom.
    s.frame_pacing = FramePacing::CapFps;
    assert!(simple_state(&s, &display, &caps, true).1);
    // Save data lowers the bitrate and lets it fall when the link struggles, whatever "Never" was.
    s.lower_bitrate = LowerBitrate::Keep;
    simple_apply(
        &mut s,
        &display,
        &caps,
        simple::Choices {
            picture: simple::Picture::SaveData,
            ..recommended
        },
    );
    assert!(
        s.lower_bitrate == LowerBitrate::WhenFramesLost
            && s.adaptive_quality == crate::config::QualityMode::Battery,
        "Save data is never overridden by an old Never"
    );
    assert!(s.bitrate_kbps > 0 && s.bitrate_kbps < stream_mode(&Settings::default(), display).3);
    let (choices, custom) = simple_state(&s, &display, &caps, true);
    assert!(!custom && choices.picture == simple::Picture::SaveData);
    // A saved PyroWave codec does not make Best store PyroWave's own bitrate.
    let mut pyro = Settings {
        codec: CodecPreference::PyroWave,
        ..Settings::default()
    };
    simple_apply(
        &mut pyro,
        &display,
        &caps,
        simple::Choices {
            picture: simple::Picture::Best,
            ..recommended
        },
    );
    assert_eq!(pyro.codec, CodecPreference::Auto);
    assert!(
        pyro.bitrate_kbps < 100_000,
        "Best uses the conventional codec's bitrate, not PyroWave's {}",
        pyro.bitrate_kbps
    );
    assert!(!simple_state(&pyro, &display, &caps, true).1);
}

#[test]
fn changing_one_recommended_row_never_wipes_manual_bitrate_or_mode() {
    use crate::ui::settings::{SimpleRow, simple_apply_row};
    let display = Display {
        width: 2560,
        height: 1440,
        refresh_hz: 165.0,
        refresh_reported: true,
    };
    let caps = simple_caps(&display, true, true);
    let mut s = Settings {
        width: 2560,
        height: 1440,
        fps: 165,
        bitrate_kbps: 150_000,
        codec: CodecPreference::Hevc,
        ..Settings::default()
    };
    let (choices, _) = simple_state(&s, &display, &caps, true);
    // Toggling HDR must keep manual bitrate, resolution, FPS, and codec intact (Rubylight #184).
    simple_apply_row(
        &mut s,
        &display,
        &caps,
        simple::Choices {
            hdr: simple::Hdr::Auto,
            ..choices
        },
        SimpleRow::Hdr,
    );
    assert!(s.hdr);
    assert_eq!(
        (s.width, s.height, s.fps, s.bitrate_kbps, s.codec),
        (2560, 1440, 165, 150_000, CodecPreference::Hevc)
    );
    // Changing Stream smoothness must also keep manual bitrate, resolution, FPS, codec, and HDR intact,
    // while turning VRR off for Balanced and turning V-Sync + fractional V-Sync off for Low delay.
    simple_apply_row(
        &mut s,
        &display,
        &caps,
        simple::Choices {
            smoothness: simple::Smoothness::Balanced,
            ..choices
        },
        SimpleRow::Smoothness,
    );
    assert_eq!(
        (s.frame_pacing, s.vrr, s.vsync, s.fractional_vsync),
        (FramePacing::Balanced, false, true, true)
    );
    assert_eq!(
        (s.width, s.height, s.fps, s.bitrate_kbps, s.codec, s.hdr),
        (2560, 1440, 165, 150_000, CodecPreference::Hevc, true)
    );
    simple_apply_row(
        &mut s,
        &display,
        &caps,
        simple::Choices {
            smoothness: simple::Smoothness::LowestDelay,
            ..choices
        },
        SimpleRow::Smoothness,
    );
    assert_eq!(
        (s.frame_pacing, s.vrr, s.vsync, s.fractional_vsync),
        (FramePacing::Latency, false, false, false)
    );
    assert_eq!(
        (s.width, s.height, s.fps, s.bitrate_kbps, s.codec, s.hdr),
        (2560, 1440, 165, 150_000, CodecPreference::Hevc, true)
    );
}

#[test]
fn recommended_rows_remove_static_preview_strip_and_contextualize_details_on_interaction() {
    use crate::ui::settings::{SimpleRow, simple_row_custom};
    let mut f = settings_with(Settings {
        bitrate_kbps: 150_000,
        ..Settings::default()
    });
    f.l.tearing_supported = true;
    f.l.hdr_display = true;
    f.l.settings_view.hdr_probed = true;
    f.l.settings_view.section = "Quick settings";
    f.settle();

    // No static top preview strip duplicating Pacing / Video fit / HDR above the controls.
    assert!(
        !shows(&f, "Pacing") && !shows(&f, "Video fit"),
        "no duplicate static strip: {:?}",
        f.drawn
    );
    assert!(
        shows(&f, "Show details"),
        "previewable Recommended rows offer contextual details: {:?}",
        f.drawn
    );
    assert!(
        !shows(&f, "Frames shown") && !shows(&f, "What the game draws"),
        "diagrams stay collapsed until interaction: {:?}",
        f.drawn
    );

    let caps = simple_caps(&f.l.display, true, true);
    // Manual bitrate makes Picture quality Custom, while Smoothness and HDR stay non-Custom.
    assert!(!simple_row_custom(
        &f.l.settings,
        &f.l.display,
        &caps,
        true,
        SimpleRow::Smoothness
    ));
    assert!(simple_row_custom(
        &f.l.settings,
        &f.l.display,
        &caps,
        true,
        SimpleRow::Picture
    ));
    assert!(!simple_row_custom(
        &f.l.settings,
        &f.l.display,
        &caps,
        true,
        SimpleRow::Hdr
    ));
    assert!(
        row_words(&f, "Picture quality").contains(&"Custom"),
        "{:?}",
        row_words(&f, "Picture quality")
    );
    assert_eq!(
        marked_stop(&mut f, "Stream smoothness").as_deref(),
        Some("Auto (recommended)")
    );
    assert!(
        row_words(&f, "HDR").contains(&"Off"),
        "{:?}",
        row_words(&f, "HDR")
    );

    // Picking Stream smoothness -> Smoothest reveals its contextual pacing diagram with the new value.
    click_stop(&mut f, "Stream smoothness", "Smoothest");
    f.settle();
    assert_eq!(f.l.settings.bitrate_kbps, 150_000);
    assert!(!simple_row_custom(
        &f.l.settings,
        &f.l.display,
        &caps,
        true,
        SimpleRow::Smoothness
    ));
    assert!(simple_row_custom(
        &f.l.settings,
        &f.l.display,
        &caps,
        true,
        SimpleRow::Picture
    ));
    assert_eq!(
        marked_stop(&mut f, "Stream smoothness").as_deref(),
        Some("Smoothest")
    );
    assert!(
        row_words(&f, "Picture quality").contains(&"Custom"),
        "{:?}",
        row_words(&f, "Picture quality")
    );
    assert!(
        shows(&f, "Frames shown") && shows(&f, "Hide details"),
        "changing smoothness contextualizes pacing diagram: {:?}",
        f.drawn
    );

    // Picking HDR -> Auto (recommended) reveals its contextual tone ramp diagram, and Off updates it live.
    click_value(&mut f, "HDR", "Off");
    click_last(&mut f, "Auto (recommended)");
    f.settle();
    assert!(f.l.settings.hdr);
    assert_eq!(f.l.settings.bitrate_kbps, 150_000);
    assert!(
        row_words(&f, "HDR").contains(&"Auto (recommended)"),
        "{:?}",
        row_words(&f, "HDR")
    );
    assert!(
        shows(&f, "What the game draws"),
        "changing HDR contextualizes tone ramp diagram: {:?}",
        f.drawn
    );

    click_value(&mut f, "HDR", "Auto (recommended)");
    click_last(&mut f, "Off");
    f.settle();
    assert!(!f.l.settings.hdr);
    assert_eq!(f.l.settings.bitrate_kbps, 150_000);
    assert!(
        row_words(&f, "HDR").contains(&"Off"),
        "{:?}",
        row_words(&f, "HDR")
    );

    // Screen's Details action jumps straight into Video without persisting More settings.
    f.l.settings_view.rail_more = false;
    f.l.settings.settings_more_open = false;
    click_value(&mut f, "Screen", "Details");
    assert_eq!(f.l.settings_view.section, "Video");
    assert!(
        shows(&f, "Resolution") && !f.l.settings.settings_more_open,
        "{:?}",
        f.drawn
    );
}

#[test]
fn a_non_vrr_first_launch_reads_auto_not_custom() {
    let display = Display {
        width: 1920,
        height: 1080,
        refresh_hz: 60.0,
        refresh_reported: true,
    };
    let caps = simple_caps(&display, false, false);
    let s = Settings::default();
    let (choices, custom) = simple_state(&s, &display, &caps, false);
    assert!(
        !custom,
        "a saved VRR the swap chain cannot tear is not Custom"
    );
    assert_eq!(choices.smoothness, simple::Smoothness::Auto);
}

#[test]
fn the_hdr_row_value_reads_off_until_the_switch_is_on() {
    let display = Display {
        width: 1920,
        height: 1080,
        refresh_hz: 120.0,
        refresh_reported: true,
    };
    let value = |s: &Settings| value_text("simple_hdr", s, &display, crate::glyphs::Style::Xbox);
    assert_eq!(
        value(&Settings::default()),
        "Off",
        "a fresh install streams SDR"
    );
    assert_eq!(
        value(&Settings {
            hdr: true,
            ..Settings::default()
        }),
        "Auto (recommended)"
    );
    assert_eq!(
        value(&Settings {
            simple_hdr: simple::Hdr::Auto,
            ..Settings::default()
        }),
        "Off",
        "the stored Auto does not make the row claim HDR while the switch is off"
    );
}

#[test]
fn a_fresh_hdr_screen_reads_hdr_off_like_the_stream() {
    let display = Display {
        width: 1920,
        height: 1080,
        refresh_hz: 120.0,
        refresh_reported: true,
    };
    let caps = simple_caps(&display, true, true);
    let s = Settings::default();
    assert!(
        !s.hdr,
        "the stream stays SDR: the HDR switch is at its app default"
    );
    let (choices, custom) = simple_state(&s, &display, &caps, true);
    assert!(!custom, "the row shows what the stream does, not Custom");
    assert_eq!(
        choices.hdr,
        simple::Hdr::Off,
        "a fresh install streams SDR, so the row reads Off"
    );
    // A pick in another row keeps HDR off (it writes the whole profile from the rows).
    let mut picked = s.clone();
    simple_apply(
        &mut picked,
        &display,
        &caps,
        simple::Choices {
            smoothness: simple::Smoothness::Balanced,
            ..choices
        },
    );
    assert!(!picked.hdr, "a pick in another row must not turn HDR on");
    assert_eq!(
        simple_state(&picked, &display, &caps, true).0.hdr,
        simple::Hdr::Off
    );
    // The HDR row's own Auto turns it on, and a later pick elsewhere leaves it on.
    simple_apply(
        &mut picked,
        &display,
        &caps,
        simple::Choices {
            hdr: simple::Hdr::Auto,
            ..choices
        },
    );
    assert!(picked.hdr);
    let (after, custom) = simple_state(&picked, &display, &caps, true);
    assert!(!custom);
    assert_eq!(after.hdr, simple::Hdr::Auto);
    simple_apply(
        &mut picked,
        &display,
        &caps,
        simple::Choices {
            picture: simple::Picture::Best,
            ..after
        },
    );
    assert!(picked.hdr, "a pick in another row must not turn HDR off");
}

#[test]
fn a_custom_row_elsewhere_still_carries_the_streams_own_hdr() {
    // The rest of the settings match no profile, so the rows read Custom; their choices still carry
    // the stream's HDR state, so a pick in one row cannot flip it.
    let display = Display {
        width: 1920,
        height: 1080,
        refresh_hz: 120.0,
        refresh_reported: true,
    };
    let caps = simple_caps(&display, true, true);
    let mut off = Settings {
        frame_pacing: FramePacing::CapFps,
        ..Settings::default()
    };
    let (choices, custom) = simple_state(&off, &display, &caps, true);
    assert!(custom);
    assert_eq!(choices.hdr, simple::Hdr::Off);
    simple_apply(
        &mut off,
        &display,
        &caps,
        simple::Choices {
            picture: simple::Picture::Best,
            ..choices
        },
    );
    assert!(!off.hdr, "a pick in another row must not turn HDR on");
    let mut on = Settings {
        frame_pacing: FramePacing::CapFps,
        hdr: true,
        ..Settings::default()
    };
    let (choices, custom) = simple_state(&on, &display, &caps, true);
    assert!(custom);
    assert_eq!(choices.hdr, simple::Hdr::Auto);
    simple_apply(
        &mut on,
        &display,
        &caps,
        simple::Choices {
            picture: simple::Picture::Best,
            ..choices
        },
    );
    assert!(on.hdr, "a pick in another row must not turn HDR off");
}

#[test]
fn a_hand_change_that_equals_another_profile_reads_as_custom() {
    let display = Display {
        width: 1920,
        height: 1080,
        refresh_hz: 120.0,
        refresh_reported: true,
    };
    let caps = simple_caps(&display, false, true);
    let mut s = Settings::default();
    simple_apply(&mut s, &display, &caps, simple::recommended(&caps));
    // Auto writes the default pacing with VRR; Balanced's pacing + VRR off matches the Balanced
    // profile, but the stored choice is still Auto, so the rows must not claim Balanced.
    s.frame_pacing = FramePacing::Balanced;
    s.vrr = false;
    assert!(
        simple_state(&s, &display, &caps, true).1,
        "a hand change equal to another profile is Custom"
    );
}

/// An install from before Balanced was the default keeps Low latency, and its row still reads Auto.
#[test]
fn a_lowest_latency_kept_from_before_reads_as_auto() {
    use crate::ui::settings::{SimpleRow, simple_row_custom};
    let display = Display {
        width: 1920,
        height: 1080,
        refresh_hz: 120.0,
        refresh_reported: true,
    };
    let caps = simple::Capabilities {
        standard_pacing: simple::Pacing::Balanced,
        ..simple_caps(&display, false, true)
    };
    let mut s = Settings::default();
    simple_apply(&mut s, &display, &caps, simple::recommended(&caps));
    for (pacing, custom) in [
        (FramePacing::Balanced, false),
        (FramePacing::Latency, false),
        (FramePacing::Smoothness, true),
        (FramePacing::CapFps, true),
    ] {
        s.frame_pacing = pacing;
        let row = simple_row_custom(&s, &display, &caps, true, SimpleRow::Smoothness);
        assert_eq!(row, custom, "the row with {pacing:?}");
        assert_eq!(
            simple_state(&s, &display, &caps, true).1,
            custom,
            "{pacing:?}"
        );
    }
    // Another choice than Auto has its own pacing only.
    s.simple_smoothness = simple::Smoothness::Smoothest;
    s.frame_pacing = FramePacing::Latency;
    assert!(simple_row_custom(
        &s,
        &display,
        &caps,
        true,
        SimpleRow::Smoothness
    ));
}

/// NJ#522: the Screen row says what the next stream asks for, on a 2560x1440 screen with 144 Hz.
#[test]
fn the_screen_row_shows_what_the_next_stream_asks_for() {
    let mut f = settings_with(Settings::default());
    f.l.display = Display {
        width: 2560,
        height: 1440,
        refresh_hz: 144.0,
        refresh_reported: true,
    };
    let row = |f: &mut Frames, change: fn(&mut Settings)| {
        f.l.settings = Settings::default();
        change(&mut f.l.settings);
        f.l.settings_view.section = "Quick settings";
        f.settle();
        let words = row_words(f, "Screen");
        let value = words.iter().find(|w| w.contains('×'));
        (*value.unwrap_or_else(|| panic!("{words:?} at {}: {:?}", f.size, f.drawn))).to_owned()
    };
    let own = "2560 × 1440 at 144 Hz";
    assert_eq!(row(&mut f, |_| {}), own);
    // The same values chosen by hand.
    let same: fn(&mut Settings) = |s| (s.width, s.height, s.fps) = (2560, 1440, 144);
    assert_eq!(row(&mut f, same), own);
    let chosen: fn(&mut Settings) = |s| (s.width, s.height, s.fps) = (1920, 1080, 60);
    assert_eq!(row(&mut f, chosen), "Custom · 1920 × 1080 at 60 fps");
    assert_eq!(
        row(&mut f, |s| s.native_scale = 50),
        "Custom · 1280 × 720 at 144 fps"
    );
    assert_eq!(
        row(&mut f, |s| s.fps = 240),
        "Custom · 2560 × 1440 at 240 fps"
    );
    // The profile a stream on this network uses goes over them, as at the start.
    let travel = serde_json::from_value(serde_json::json!({"fps": 30})).unwrap();
    f.l.profiles.active = Some(f.l.profiles.create("Travel", travel).unwrap());
    assert_eq!(row(&mut f, chosen), "Custom · 1920 × 1080 at 30 fps");
    f.l.profiles.active = None;
    assert_eq!(row(&mut f, chosen), "Custom · 1920 × 1080 at 60 fps");
    // In a narrow window they stand under the row's words: the whole line and Details still have room.
    f.size = vec2(420.0, 4000.0);
    f.settle();
    for text in ["Custom · 1920 × 1080 at 60 fps", "Details"] {
        let at = f.placed.iter().find(|(t, ..)| t == text);
        let (_, at, clip) = at.unwrap_or_else(|| panic!("no {text}: {:?}", f.drawn));
        assert!(clip.contains_rect(*at), "{text} at {at:?} in {clip:?}");
        assert!(at.left() >= 0.0 && at.right() <= 420.0, "{text} at {at:?}");
    }
}

#[test]
fn the_setup_section_shows_the_simple_layer_and_back_applies_it() {
    let mut f = settings_with(Settings::default());
    f.l.tearing_supported = true;
    f.l.settings_view.section = "Quick settings";
    f.settle();
    for row in [
        "Stream smoothness",
        "Picture quality",
        "Screen",
        "HDR",
        "Bitrate",
        "Reset stream settings",
    ] {
        assert!(shows(&f, row), "{row} is not drawn: {:?}", f.drawn);
    }
    assert_eq!(
        marked_stop(&mut f, "Stream smoothness").as_deref(),
        Some("Auto (recommended)")
    );
    assert!(!shows(&f, "Custom"), "{:?}", f.drawn);
    f.l.settings.frame_pacing = FramePacing::CapFps;
    assert!(
        simple_state(
            &f.l.settings,
            &f.l.display,
            &simple_caps(&f.l.display, false, true),
            true
        )
        .1
    );
    f.settle();
    assert!(shows(&f, "Custom"), "{:?}", f.drawn);
    assert_eq!(marked_stop(&mut f, "Stream smoothness"), None);
    // Picking the stored choice while Custom applies the profile.
    let _ = click_stop(&mut f, "Stream smoothness", "Auto (recommended)");
    f.settle();
    assert_eq!(FramePacing::STANDARD, f.l.settings.frame_pacing);
    f.l.settings.frame_pacing = FramePacing::CapFps;
    f.settle();
    let before = f.l.settings.clone();
    let _ = click_value(&mut f, "Reset stream settings", "Reset");
    f.settle();
    assert!(
        matches!(f.l.dialog, Dialog::ConfirmStreamReset) && shows(&f, "Reset stream settings?")
    );
    assert!(f.l.settings == before);
    let cancelled = f.press(Key::Enter);
    f.settle();
    assert!(
        matches!(f.l.dialog, Dialog::None) && f.l.settings == before,
        "Cancel must have initial focus"
    );
    assert!(!cancelled.iter().any(|c| matches!(c, Command::SaveSettings)));
    assert_eq!(
        f.l.focused_key.as_deref(),
        Some(settings::STREAM_RESET_LINK)
    );
    let _ = click_value(&mut f, "Reset stream settings", "Reset");
    f.settle();
    let saved = click_last(&mut f, "Reset");
    assert!(saved.iter().any(|c| matches!(c, Command::SaveSettings)));
    f.settle();
    assert_eq!(f.l.settings.frame_pacing, FramePacing::STANDARD);
    assert_eq!(
        marked_stop(&mut f, "Stream smoothness").as_deref(),
        Some("Auto (recommended)")
    );
    assert!(!shows(&f, "Custom"), "{:?}", f.drawn);
}

#[test]
fn cancelling_stream_reset_keeps_settings_search_and_returns_to_the_action() {
    let mut f = settings_with(Settings::default());
    f.l.settings_view.query = "Reset stream settings".into();
    f.settle();
    assert!(shows(&f, "Reset stream settings"));
    let before = f.l.settings.clone();
    let _ = click_value(&mut f, "Reset stream settings", "Reset");
    f.settle();
    assert!(matches!(f.l.dialog, Dialog::ConfirmStreamReset));
    let _ = f.press(Key::Escape);
    f.settle();
    assert!(matches!(f.l.dialog, Dialog::None) && f.l.settings == before);
    assert_eq!(f.l.settings_view.query, "Reset stream settings");
    assert_eq!(
        f.l.focused_key.as_deref(),
        Some(settings::STREAM_RESET_LINK)
    );
}

#[test]
fn custom_recommended_rows_reset_independently_even_when_auto_was_last_chosen() {
    let mut f = settings_with(Settings {
        frame_pacing: FramePacing::CapFps,
        bitrate_kbps: 33_000,
        fps: 90,
        ..Settings::default()
    });
    f.l.settings_view.section = "Quick settings";
    f.settle();
    let customs = f.drawn.iter().filter(|t| *t == "Custom").count();
    assert_eq!(customs, 3, "the presets and each row say it: {:?}", f.drawn);
    assert_eq!(marked_stop(&mut f, "Stream smoothness"), None);
    assert!(row_words(&f, "Picture quality").contains(&"Reset"));
    click_value(&mut f, "Picture quality", "Reset");
    f.settle();
    assert_eq!(f.l.settings.bitrate_kbps, 0);
    assert_eq!(f.l.settings.frame_pacing, FramePacing::CapFps);
    assert!(reset_line(&mut f, "Stream smoothness"));
    f.settle();
    assert_eq!(f.l.settings.frame_pacing, FramePacing::STANDARD);
    assert_eq!(f.l.settings.fps, 90);
}

#[test]
fn recommended_row_reset_reapplies_simple_profile_without_corrupting_to_custom() {
    let mut f = settings_with(Settings::default());
    f.l.tearing_supported = true;
    f.l.hdr_display = true;
    f.l.settings_view.hdr_probed = true;
    f.l.settings_view.section = "Quick settings";
    f.settle();

    // Pick Smoothest, then click per-row Reset on Stream smoothness.
    click_stop(&mut f, "Stream smoothness", "Smoothest");
    f.settle();
    assert_eq!(f.l.settings.frame_pacing, FramePacing::Smoothness);
    assert!(reset_line(&mut f, "Stream smoothness"), "{:?}", f.drawn);
    f.settle();
    assert_eq!(f.l.settings.simple_smoothness, simple::Smoothness::Auto);
    assert_eq!(f.l.settings.frame_pacing, FramePacing::STANDARD);
    assert_eq!(
        marked_stop(&mut f, "Stream smoothness").as_deref(),
        Some("Auto (recommended)")
    );
    assert!(!shows(&f, "Custom"), "{:?}", f.drawn);
    assert!(
        !reset_line(&mut f, "Stream smoothness"),
        "nothing left to reset: {:?}",
        f.drawn
    );

    // Pick Save data, then click per-row Reset on Picture quality.
    click_value(&mut f, "Picture quality", "Auto (recommended)");
    click_last(&mut f, "Save data");
    f.settle();
    assert_eq!(
        f.l.settings.adaptive_quality,
        crate::config::QualityMode::Battery
    );
    click_value(&mut f, "Picture quality", "Reset");
    f.settle();
    assert_eq!(f.l.settings.simple_picture, simple::Picture::Auto);
    assert_eq!(f.l.settings.bitrate_kbps, 0);
    assert_eq!(
        f.l.settings.adaptive_quality,
        crate::config::QualityMode::Off
    );
    assert!(
        !row_words(&f, "Picture quality").contains(&"Custom"),
        "{:?}",
        row_words(&f, "Picture quality")
    );

    // Enable HDR via Recommended, then click per-row Reset on HDR.
    click_value(&mut f, "HDR", "Off");
    click_last(&mut f, "Auto (recommended)");
    f.settle();
    assert!(f.l.settings.hdr);
    assert!(
        row_words(&f, "HDR").contains(&"Reset"),
        "{:?}",
        row_words(&f, "HDR")
    );
    click_value(&mut f, "HDR", "Reset");
    f.settle();
    assert!(!f.l.settings.hdr, "HDR per-row Reset must turn HDR off");
    assert_eq!(f.l.settings.simple_hdr, simple::Hdr::Off);
    assert!(
        !row_words(&f, "HDR").contains(&"Reset"),
        "{:?}",
        row_words(&f, "HDR")
    );
}

/// Straight to the display, HDR at Auto goes on in SDR where HDR cannot be shown; HDR turned on
/// under Video is refused with the reason, so the switch must leave Auto.
#[test]
fn hdr_turned_on_under_video_is_not_recommendeds_auto() {
    use crate::ui::settings::{SimpleRow, simple_apply_row, simple_effective_hdr};
    let press_hdr = |f: &mut Frames| {
        let bounds = f
            .access
            .as_ref()
            .expect("AccessKit is on")
            .nodes
            .iter()
            .find(|(_, n)| n.role() == egui::Role::Switch && n.label() == Some("HDR"))
            .map(|(_, n)| n.bounds().expect("laid out"))
            .expect("the row's switch");
        let at = pos2(
            ((bounds.x0 + bounds.x1) / 2.0) as f32,
            ((bounds.y0 + bounds.y1) / 2.0) as f32,
        );
        f.click_at(at, egui::PointerButton::Primary);
        f.settle();
    };
    let mut f = settings_read_with(Settings::default());
    assert_eq!(f.l.settings.simple_hdr, simple::Hdr::Auto);
    press_hdr(&mut f);
    assert!(f.l.settings.hdr);
    assert_eq!(f.l.settings.simple_hdr, simple::Hdr::Off);
    // Recommended still shows what the stream does, and choosing Auto there is Auto again.
    let display = Display {
        width: 1920,
        height: 1080,
        refresh_hz: 60.0,
        refresh_reported: true,
    };
    let caps = simple_caps(&display, true, false);
    assert_eq!(simple_effective_hdr(&f.l.settings), simple::Hdr::Auto);
    let auto = simple::Choices::default();
    simple_apply_row(&mut f.l.settings, &display, &caps, auto, SimpleRow::Hdr);
    assert!(f.l.settings.hdr);
    assert_eq!(f.l.settings.simple_hdr, simple::Hdr::Auto);
}

#[test]
fn settings_search_finds_recommended_rows_from_any_section_only_on_main_settings() {
    let mut f = settings_with(Settings::default());
    f.l.settings_view.section = "Video";
    f.l.settings_view.query = "smoothness".into();
    f.settle();
    assert!(
        shows(&f, "Stream smoothness"),
        "search from Video finds Recommended rows: {:?}",
        f.drawn
    );
    assert!(
        f.l.settings_view.found[0] > 0,
        "Recommended section reports search matches: {:?}",
        f.l.settings_view.found
    );

    f.l.settings_view.query.clear();
    in_section(&mut f, "App");
    assert!(shows(&f, "Startup screen"));
    assert!(!shows(&f, "Console mode"));
    f.l.settings_view.query = "console mode".into();
    f.settle();
    assert!(
        shows(&f, "Startup screen"),
        "legacy search finds the picker"
    );
    // Scoped settings have neither Quick settings nor App. Search respects those limits.
    let id = f.hosts.list[0].id;
    f.l.open_host_settings(id, &f.hosts.list[0]);
    f.l.settings_view.query = "console mode".into();
    f.settle();
    assert!(
        !shows(&f, "Startup screen"),
        "layered search must not leak App rows: {:?}",
        f.drawn
    );
    assert_eq!(f.l.settings_view.found[0], 0);
}

#[test]
fn resolution_offers_native_aspect_scales_and_windowed_launcher_saves_live() {
    let mut f = settings_read_with(Settings::default());
    f.l.display = Display {
        width: 3024,
        height: 1964,
        refresh_hz: 120.0,
        refresh_reported: true,
    };
    f.l.settings_view.section = "Video";
    f.settle();
    click_value(&mut f, "Resolution", "Native (3024 × 1964)");
    assert!(shows(&f, "Native 75% (2268 × 1474)"), "{:?}", f.drawn);
    assert!(shows(&f, "Native 50% (1512 × 982)"), "{:?}", f.drawn);
    click_last(&mut f, "Native 75% (2268 × 1474)");
    f.settle();
    assert_eq!(
        (
            f.l.settings.width,
            f.l.settings.height,
            f.l.settings.native_scale
        ),
        (0, 0, 75)
    );
    assert_eq!(
        value_text(
            "width",
            &f.l.settings,
            &f.l.display,
            crate::glyphs::Style::Xbox
        ),
        "Native 75% (2268 × 1474)"
    );
    assert!(
        simple_state(
            &f.l.settings,
            &f.l.display,
            &simple_caps(&f.l.display, false, true),
            true
        )
        .1
    );

    // Windowed launcher lives in App (behind More App settings) and saves immediately when toggled.
    f.l.settings_view.section = "App";
    open_folds(&mut f);
    f.settle();
    assert!(shows(&f, "Windowed launcher"), "{:?}", f.drawn);
    let before = f.l.settings.windowed_launcher;
    click_live_switch(&mut f, "Windowed launcher");
    assert_eq!(f.l.settings.windowed_launcher, !before);
}

#[test]
fn private_networks_see_internet_play_changes_before_leaving_settings() {
    let mut f = settings_read_with(Settings::default());
    f.l.settings_view.section = "Streaming";
    open_folds(&mut f);
    for _ in 0..2 {
        f.settle();
        let before = f.l.settings.internet_play;
        click_live_switch(&mut f, "Play over the internet");
        assert_eq!(f.l.settings.internet_play, !before);
    }
}

fn click_live_switch(f: &mut Frames, label: &str) {
    let bounds = f
        .access
        .as_ref()
        .expect("AccessKit is on")
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some(label) && n.toggled().is_some())
        .map(|(_, n)| n.bounds().expect("laid out"))
        .unwrap_or_else(|| panic!("missing switch: {label}"));
    let at = Pos2::new(
        ((bounds.x0 + bounds.x1) / 2.0) as f32,
        ((bounds.y0 + bounds.y1) / 2.0) as f32,
    );
    let commands = f.click_at(at, egui::PointerButton::Primary);
    assert!(
        commands.iter().any(|c| matches!(c, Command::SaveSettings)),
        "toggling {label} saves live ({} commands)",
        commands.len()
    );
}

/// Which rows the main settings show at their defaults with every fold open, per section listed
/// ("More settings" chosen): compared against the exact sorted list of `(section, id)` entries so
/// any accidental extra or dropped row fails immediately while an intentional row adds one line
/// in `DEFAULT_ROWS` without integer-counter merge conflicts. `--nocapture` prints them by section.
#[test]
fn row_counts_at_defaults() {
    let mut f = settings_with(Settings::default());
    f.size = vec2(1280.0, 20000.0);
    open_folds(&mut f);
    let listed: Vec<String> = rail_entries(&f).into_iter().map(str::to_owned).collect();
    let mut actual: Vec<(&str, &str)> = Vec::new();
    for section in SETTINGS_SECTIONS {
        if !listed.iter().any(|l| l == section) {
            println!("{section:18} not listed");
            continue;
        }
        in_section(&mut f, section);
        let rows = f.l.settings_view.drawn.len();
        assert!(
            f.l.settings_view.drawn.iter().all(|(id, _)| !matches!(
                *id,
                "steamgriddb_key" | "igdb_client_id" | "igdb_client_secret"
            )),
            "a first visit should not request developer credentials"
        );
        for (id, _) in &f.l.settings_view.drawn {
            actual.push((section, *id));
        }
        println!(
            "{section:18} {rows:3} {:?}",
            f.l.settings_view
                .drawn
                .iter()
                .map(|(id, _)| *id)
                .collect::<Vec<_>>()
        );
    }
    println!("total {}", actual.len());
    actual.sort_unstable();
    let mut expected = expected_default_rows();
    expected.sort_unstable();
    assert_eq!(
        actual,
        expected,
        "rows shown at the defaults changed (actual {}, expected {})",
        actual.len(),
        expected.len()
    );
}

/// Exact `(section, row_id)` list shown at defaults across Linux, Windows, and macOS (including
/// Quick settings' borrowed rows with every fold open). SteamGridDB and IGDB credentials stay
/// hidden until requested or saved. Platform-specific rows are appended in `expected_default_rows`.
const DEFAULT_ROWS: &[(&str, &str)] = &[
    ("AI assistant", "mcp_allow_requests"),
    ("App", "about_app"),
    ("App", "backup_and_sync"),
    ("App", "backup_restore"),
    ("App", "help"),
    ("App", "high_contrast"),
    ("App", "home_artwork"),
    ("App", "home_card_size"),
    ("App", "language"),
    ("App", "logs"),
    ("App", "minimize_to_tray"),
    ("App", "open_on_start"),
    ("App", "pin_lock"),
    ("App", "plugins"),
    ("App", "quick_resume"),
    ("App", "reduce_motion"),
    ("App", "report_problem"),
    ("App", "reset_all"),
    ("App", "show_debug_settings"),
    ("App", "theme"),
    ("App", "ui_sounds"),
    ("App", "ui_zoom"),
    ("App", "windowed_launcher"),
    ("Audio", "audio"),
    ("Audio", "audio_output_device"),
    ("Audio", "audio_passthrough"),
    ("Audio", "microphone"),
    ("Audio", "mute_on_focus_loss"),
    ("Audio", "play_audio_on_host"),
    ("Audio", "sound_buffer"),
    ("Audio", "spatial_sound"),
    ("Controller", "controller_button_combos"),
    ("Controller", "analog_scrolling"),
    ("Controller", "back_opens_menu"),
    ("Controller", "background_controllers"),
    ("Controller", "control_center_favorites"),
    ("Controller", "control_center_scale"),
    ("Controller", "controller_audio"),
    ("Controller", "controller_buttons"),
    ("Controller", "controller_combos"),
    ("Controller", "controller_motion"),
    ("Controller", "controller_mouse"),
    ("Controller", "controller_shortcuts_help"),
    ("Controller", "controller_test"),
    ("Controller", "controllers"),
    ("Controller", "deadzone"),
    ("Controller", "disable_ui_gamepad"),
    ("Controller", "emulated_controller"),
    ("Controller", "gamepad_menu_combo"),
    ("Controller", "gamepad_quit_combo"),
    ("Controller", "gamepad_radial_wheel"),
    ("Controller", "gamepad_touchpad_as_mouse"),
    ("Controller", "guide_hold_ms"),
    ("Controller", "gyro_button"),
    ("Controller", "mouse_emulation_sensitivity"),
    ("Controller", "mouse_fixed_step"),
    ("Controller", "rumble_feel"),
    ("Controller", "steam_controller_direct"),
    ("Controller", "stick_outer_deadzone"),
    ("Controller", "stream_menu_buttons"),
    ("Controller", "stream_menu_buttons"),
    ("Controller", "stream_menu_buttons"),
    ("Controller", "stream_menu_buttons"),
    ("Controller", "swap_face_buttons"),
    ("Controller", "trigger_deadzone"),
    ("Controller", "usb_ask"),
    ("Controller", "usb_auto_forwarding"),
    ("Display & image", "align_video_top"),
    ("Display & image", "frame_pacing"),
    ("Display & image", "full_range"),
    ("Display & image", "host_display"),
    ("Display & image", "phase_lock"),
    ("Display & image", "screen_timeout_minutes"),
    ("Display & image", "upscaling"),
    ("Display & image", "video_scaling"),
    ("Display & image", "virtual_display_dpi"),
    ("Display & image", "vsync"),
    ("Display & image", "window_mode"),
    ("Expert", "codec"),
    ("Expert", "prefer_yuv444"),
    ("Expert", "sdr_10bit"),
    ("Mouse & keyboard", "capture_system_keys"),
    ("Mouse & keyboard", "clipboard_sync"),
    ("Mouse & keyboard", "keyboard_follows_text_fields"),
    ("Mouse & keyboard", "keyboard_shortcuts"),
    ("Mouse & keyboard", "mouse_mode"),
    ("Mouse & keyboard", "mouse_nav_buttons"),
    ("Mouse & keyboard", "mouse_speed"),
    ("Mouse & keyboard", "native_touchpad"),
    ("Mouse & keyboard", "pc_keyboard_function_keys"),
    ("Mouse & keyboard", "pc_keyboard_navigation_keys"),
    ("Mouse & keyboard", "pc_keyboard_number_row"),
    ("Mouse & keyboard", "pointer_region_lock"),
    ("Mouse & keyboard", "right_alt_as_meta"),
    ("Mouse & keyboard", "right_drag_camera"),
    ("Mouse & keyboard", "scroll_speed"),
    ("Mouse & keyboard", "stream_hotkeys"),
    ("Mouse & keyboard", "work_shortcut_mode"),
    ("Quick settings", "audio"),
    ("Quick settings", "bitrate_kbps"),
    ("Quick settings", "controllers"),
    ("Quick settings", "microphone"),
    ("Quick settings", "simple_back"),
    ("Quick settings", "simple_hdr"),
    ("Quick settings", "simple_picture"),
    ("Quick settings", "simple_screen"),
    ("Quick settings", "simple_smoothness"),
    ("Streaming", "auto_reconnect"),
    ("Streaming", "client_command_end"),
    ("Streaming", "client_command_start"),
    ("Streaming", "client_roaming"),
    ("Streaming", "connection_test"),
    ("Streaming", "dual_screen"),
    ("Streaming", "floating_stream_button"),
    ("Streaming", "hide_connection_warnings"),
    ("Streaming", "input_only_any_host"),
    ("Streaming", "internet_play"),
    ("Streaming", "network_grace_ms"),
    ("Streaming", "overlay"),
    ("Streaming", "stream_tips"),
    ("Streaming", "wake_on_lan"),
    ("Streaming", "wake_relay"),
    ("Streaming", "wifi_keepawake"),
    ("Video", "adaptive_quality"),
    ("Video", "bitrate_kbps"),
    ("Video", "color_lut"),
    ("Video", "fps"),
    ("Video", "frame_generation"),
    ("Video", "frame_warp"),
    ("Video", "hdr"),
    ("Video", "hdr_calibration"),
    ("Video", "motion_cover"),
    ("Video", "quality_min_fps"),
    ("Video", "quality_min_short_edge"),
    ("Video", "width"),
];

fn expected_default_rows() -> Vec<(&'static str, &'static str)> {
    let mut rows = DEFAULT_ROWS.to_vec();
    if cfg!(not(target_os = "macos")) {
        rows.push(("Display & image", "fractional_vsync"));
        rows.push(("Expert", "native_decoding"));
    }
    if cfg!(any(windows, target_os = "linux")) {
        rows.push(("Audio", "sound_period"));
    }
    if cfg!(target_os = "linux") {
        rows.push(("Audio", "sound_quality"));
        rows.push(("Controller", "local_steam_buttons"));
        rows.push(("Expert", "display_output"));
        rows.push(("Expert", "renderer"));
    }
    if cfg!(windows) {
        rows.push(("App", "beta_releases"));
        rows.push(("App", "check_updates"));
        rows.push(("App", "check_updates_now"));
    }
    if cfg!(target_os = "macos") {
        rows.push(("Controller", "steam_controller_access"));
        rows.push(("Mouse & keyboard", "macos_command_key"));
        rows.push(("Mouse & keyboard", "raw_mouse"));
        rows.push(("Mouse & keyboard", "shift_wheel_vertical"));
        rows.push(("Mouse & keyboard", "swap_macos_modifiers"));
    }
    rows
}

/// Debug is listed only with "Show debug settings", while one of its settings is changed, while it
/// is open or while a search runs; its rows keep their values and search finds them.
#[test]
fn debug_is_listed_on_request_or_while_a_debug_setting_is_changed() {
    let mut f = settings_with(Settings::default());
    assert!(
        !rail_entries(&f).contains(&"Debug"),
        "not by default: {:?}",
        rail_entries(&f)
    );
    f.l.settings.show_debug_settings = true;
    f.settle();
    assert_eq!(
        rail_entries(&f).last(),
        Some(&"Debug"),
        "with the switch, last"
    );
    f.l.settings.show_debug_settings = false;
    f.l.settings.decoder = crate::config::DecoderPreference::Software;
    f.settle();
    assert!(
        rail_entries(&f).contains(&"Debug"),
        "a changed Debug setting keeps it in sight"
    );
    f.l.settings.decoder = crate::config::DecoderPreference::Auto;
    f.settle();
    assert!(!rail_entries(&f).contains(&"Debug"));
    // The advice of a start PyroWave stopped leads to its decoder there.
    let codec = std::mem::replace(
        &mut f.l.settings.codec,
        crate::config::CodecPreference::PyroWave,
    );
    f.settle();
    assert!(rail_entries(&f).contains(&"Debug"));
    f.l.settings.codec = codec;
    f.settle();
    assert!(!rail_entries(&f).contains(&"Debug"));
    // A search looks everywhere, Debug included.
    f.l.settings_view.query = "error correction".into();
    f.settle();
    assert!(
        shows(&f, "Error correction (FEC)") && rail_entries(&f).contains(&"Debug"),
        "{:?}",
        f.drawn
    );
    // A link that leads into it keeps it listed while it shows.
    f.l.settings_view.query.clear();
    f.l.settings_view.section = "Debug";
    f.settle();
    assert!(rail_entries(&f).contains(&"Debug") && shows(&f, "Error correction (FEC)"));
}

/// A PC's settings list Debug by the same rule, and while the PC sets one of its settings.
#[test]
fn a_pcs_settings_list_debug_by_the_same_rule() {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = vec2(1280.0, 4000.0);
    let id = f.hosts.list[0].id;
    f.l.open_host_settings(id, &f.hosts.list[0]);
    f.settle();
    assert!(
        !rail_entries(&f).contains(&"Debug"),
        "{:?}",
        rail_entries(&f)
    );
    f.l.edit_overrides = serde_json::from_str(r#"{"decoder":"Software"}"#).unwrap();
    f.settle();
    assert!(
        rail_entries(&f).contains(&"Debug"),
        "the PC sets one: {:?}",
        rail_entries(&f)
    );
}

/// "Show debug settings" is an App row behind its fold, off by default, and its value is kept in
/// settings.json.
#[test]
fn show_debug_settings_is_an_app_row_and_its_value_is_kept() {
    assert!(!Settings::default().show_debug_settings);
    assert!(!main_row("show_debug_settings"), "behind App's fold");
    let saved = serde_json::to_string(&Settings {
        show_debug_settings: true,
        ..Settings::default()
    })
    .unwrap();
    let read: Settings = serde_json::from_str(&saved).unwrap();
    assert!(read.show_debug_settings, "read back");
    let older: Settings = serde_json::from_str("{}").unwrap();
    assert!(
        !older.show_debug_settings,
        "off for settings saved before it"
    );
    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    in_section(&mut f, "App");
    assert!(shows(&f, "Show debug settings"), "{:?}", f.drawn);
}

/// A row that belongs to a mode comes with it and goes with it. One set by hand stays and says why it
/// does nothing, and search finds every one of them.
#[test]
fn rows_of_a_mode_come_and_go_with_it() {
    type Change = fn(&mut Settings);
    let rows: [(&str, &str, &str, Change); 3] = [
        (
            "Display & image",
            "Upscaling sharpness",
            "Not used with Bilinear",
            |s| s.upscaling = crate::config::Upscaling::Fsr1,
        ),
        (
            "Streaming",
            "Overlay position",
            "Not used without Performance overlay",
            |s| s.overlay = true,
        ),
        (
            "Streaming",
            "Second screen resolution",
            "Not used without Dual screen mode",
            |s| s.dual_screen = true,
        ),
    ];
    for (section, label, reason, on) in rows {
        let base = Settings {
            upscaling: crate::config::Upscaling::Bilinear,
            rumble_feel: nightjar_policy::rumble::RumbleFeel::Off,
            ..Settings::default()
        };
        let mut f = settings_with(base);
        open_folds(&mut f);
        in_section(&mut f, section);
        assert!(
            !shows(&f, label) && !shows(&f, reason),
            "{label} does nothing yet: {:?}",
            f.drawn
        );
        on(&mut f.l.settings);
        f.settle();
        assert!(
            shows(&f, label) && !shows(&f, reason),
            "{label} acts now: {:?}",
            f.drawn
        );
        let mut f = settings_with(Settings {
            upscaling: crate::config::Upscaling::Bilinear,
            ..Settings::default()
        });
        f.l.settings_view.query = label.to_lowercase();
        f.settle();
        assert!(
            shows(&f, label) && shows(&f, reason),
            "search finds {label}, saying why: {:?}",
            f.drawn
        );
    }
}

/// The Control Center turns Adaptive quality on for one stream, which then keeps to these minimums:
/// they always stand there, and say why while the settings leave them nothing to do.
#[test]
fn the_quality_minimums_stay_without_adaptive_quality() {
    let reason = "Not used without Adaptive quality";
    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    in_section(&mut f, "Video");
    for label in ["Minimum resolution", "Minimum frame rate"] {
        assert!(
            shows(&f, label) && shows(&f, reason),
            "{label}: {:?}",
            f.drawn
        );
    }
    f.l.settings.adaptive_quality = crate::config::QualityMode::Motion;
    f.settle();
    assert!(
        shows(&f, "Minimum resolution") && !shows(&f, reason),
        "{:?}",
        f.drawn
    );
}

#[test]
fn a_changed_row_stays_when_its_mode_goes() {
    let mut f = settings_with(Settings {
        overlay: false,
        overlay_position: crate::config::OverlayCorner::BottomRight,
        ..Settings::default()
    });
    open_folds(&mut f);
    in_section(&mut f, "Streaming");
    assert!(
        shows(&f, "Overlay position") && shows(&f, "Not used without Performance overlay"),
        "{:?}",
        f.drawn
    );
}

/// The IGDB client secret does nothing until the client ID is set: it is left out until then, comes
/// back on the next frame, stays with a secret of its own saying why, and search finds it.
#[test]
fn the_igdb_secret_is_left_out_until_the_client_id_is_set() {
    let (label, reason) = ("IGDB client secret", "Not used without IGDB client ID");
    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    in_section(&mut f, "Expert");
    assert!(
        !shows(&f, label) && !shows(&f, "IGDB client ID") && !shows(&f, "SteamGridDB API key"),
        "{:?}",
        f.drawn
    );
    f.l.game_info_keys.igdb_client_id = "id".into();
    f.settle();
    assert!(shows(&f, label), "{:?}", f.drawn);
    let mut f = settings_with(Settings::default());
    f.l.game_info_keys.igdb_client_secret = "secret".into();
    open_folds(&mut f);
    in_section(&mut f, "Expert");
    assert!(shows(&f, label) && shows(&f, reason), "{:?}", f.drawn);
    let mut f = settings_with(Settings::default());
    f.l.settings_view.query = "game info".into();
    f.settle();
    assert!(!shows(&f, label) && !shows(&f, "IGDB client ID") && !shows(&f, "SteamGridDB API key"));
    f.l.settings_view.query = label.to_lowercase();
    f.settle();
    assert!(
        shows(&f, label) && shows(&f, reason),
        "search finds it: {:?}",
        f.drawn
    );
}

/// A row shown only because it holds a value stays while its own control is in use: clearing the
/// IGDB client secret (client ID empty) keeps the row under the caret until the field loses focus.
#[test]
fn a_row_set_back_to_its_default_stays_while_its_field_has_focus() {
    use egui::accesskit::Role;
    let label = "IGDB client secret";
    let mut f = settings_with(Settings::default());
    f.ctx.enable_accesskit();
    f.l.game_info_keys.igdb_client_secret = "secret".into();
    open_folds(&mut f);
    in_section(&mut f, "Expert");
    assert!(shows(&f, label), "held by its secret: {:?}", f.drawn);
    let field = f
        .access
        .as_ref()
        .expect("AccessKit is on")
        .nodes
        .iter()
        .find(|(_, n)| n.role() == Role::PasswordInput && n.label() == Some(label))
        .map(|(_, n)| n.bounds().expect("laid out"))
        .expect("the secret's field");
    f.click_at(
        Pos2::new(
            ((field.x0 + field.x1) / 2.0) as f32,
            ((field.y0 + field.y1) / 2.0) as f32,
        ),
        egui::PointerButton::Primary,
    );
    assert!(f.ctx.text_edit_focused(), "the field has focus");
    // Cleared while it keeps focus: the row stays, the caret with it.
    let mut commands = Vec::new();
    for _ in 0..12 {
        commands.extend(f.press(egui::Key::Backspace));
    }
    assert!(
        f.l.game_info_keys.igdb_client_secret.is_empty(),
        "{:?}",
        f.l.game_info_keys.igdb_client_secret
    );
    assert!(
        f.ctx.text_edit_focused() && shows(&f, label),
        "kept while in use: {:?}",
        f.drawn
    );
    // The opt-out is saved while the empty field still has focus.
    assert!(commands.iter().any(
        |c| matches!(c, Command::SetGameInfoKeys(keys) if keys.igdb_client_secret.is_empty())
    ));
    f.press(egui::Key::Escape);
    assert!(!f.ctx.text_edit_focused());
    assert!(!shows(&f, label), "gone once focus left: {:?}", f.drawn);
}
/// Vibration is a single stored choice (`rumble_feel`: Off, Subtle, Standard, Strong); legacy
/// `disable_rumble: true` folds into `rumble_feel = "off"`.
#[test]
fn vibration_is_one_choice_over_the_two_stored_fields() {
    use nightjar_policy::rumble::RumbleFeel;
    let s = Settings::default();
    assert_eq!(s.rumble_feel, RumbleFeel::Standard);
    // An override layer saved before the fold with `disable_rumble: true` reads Off.
    let old: crate::config::Overrides =
        serde_json::from_str(r#"{"disable_rumble":true,"rumble_feel":"subtle"}"#).unwrap();
    assert_eq!(old.apply(&Settings::default()).rumble_feel, RumbleFeel::Off);
    assert_eq!(
        RumbleFeel::ALL.map(crate::config::rumble_feel_label),
        ["Off", "Subtle", "Standard", "Strong"]
    );
    // One row in the controller editor, and the old rows are gone.
    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    in_section(&mut f, "Controller");
    assert!(
        shows(&f, "Vibration") && !shows(&f, "Turn off vibration") && !shows(&f, "Rumble feel"),
        "{:?}",
        f.drawn
    );
}

#[test]
fn reset_all_disables_sign_in_when_signed_in_enabled() {
    let mut f = settings_with(Settings {
        fps: 120,
        ..Settings::default()
    });
    f.l.sign_in = Some(true);
    open_folds(&mut f);
    in_section(&mut f, "App");
    click_text(&mut f, "Reset all…");
    let commands = click_text(&mut f, "Reset all");
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::SetSignIn(false))),
        "Reset all must also reset sign-in"
    );
}

#[test]
fn displayed_refresh_rate_matches_stream_mode_for_every_preset_and_high_refresh_panel() {
    for hz in [60.0_f32, 120.0, 240.0, 360.0, 480.0] {
        let display = Display {
            width: 1920,
            height: 1080,
            refresh_hz: hz,
            refresh_reported: true,
        };
        let s = Settings {
            fps: 0,
            ..Settings::default()
        };
        let (_, _, fps, _) = crate::stream_types::stream_mode(&s, display);
        assert_eq!(
            fps,
            hz.round() as u32,
            "Display({hz}) asks for matching rate"
        );
        assert!(
            value_text("fps", &s, &display, crate::glyphs::Style::Xbox).contains(&format!("{fps}")),
            "Settings value label reflects {fps} Hz"
        );
    }
}

#[test]
fn quick_smoothness_guide_follows_the_details_disclosure_on_phones() {
    use crate::config::Language;
    for language in [Language::English, Language::German, Language::Japanese] {
        let mut f = fresh_settings(412.0);
        f.ctx.enable_accesskit();
        f.l.settings.language = language;
        f.l.open_settings_section("Quick settings");
        f.settle();
        let explanation = f
            .access
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .filter_map(|(_, node)| node.description())
            .find(|description| description.contains("VRR") && description.contains("V-Sync"))
            .expect("smoothness choices remain available to screen readers")
            .to_owned();
        assert!(shows(&f, tr("Stream smoothness")) && shows(&f, tr("Auto (recommended)")));
        assert!(!shows(&f, &explanation));
        click_text(&mut f, tr("Show details"));
        f.settle();
        assert!(
            shows(&f, &explanation) && shows(&f, tr("Frames shown")),
            "{language:?}: {:?}",
            f.drawn
        );
        click_text(&mut f, tr("Hide details"));
        f.settle();
        assert!(!shows(&f, &explanation) && !shows(&f, tr("Frames shown")));
    }
}

#[test]
fn inactive_computer_use_limits_remain_read_only_and_survive_reenabling() {
    let mut saved = Settings::default();
    saved.assistant_safety.rate = 3;
    saved.assistant_safety.cooldown_ms = 8500;
    let mut f = settings_with(saved.clone());
    in_section(&mut f, "AI assistant");
    for on in [false, true, false] {
        f.l.settings.mcp_allow_requests = on;
        f.settle();
        for row in [
            "Require session approval",
            "Human takeover cooldown",
            "Max agent actions per second",
        ] {
            assert!(!shows(&f, row));
        }
        let guard = f.l.settings.mcp_guard_config();
        assert_eq!(guard.enabled, on);
        assert!(guard.require_session_approval);
        assert_eq!(guard.max_actions_per_sec, 3);
        assert_eq!(guard.human_takeover_cooldown_ms, 8500);
    }
    assert_eq!(f.l.settings, saved);
}

#[test]
fn inactive_video_choices_follow_the_effective_display_and_codec() {
    use crate::config::{HostDisplay, PyroWaveDecoder, VideoScaling};
    let saved = Settings {
        codec: CodecPreference::PyroWave444,
        decoder: DecoderPreference::Software,
        pyrowave_decoder: match PyroWaveDecoder::default() {
            PyroWaveDecoder::Cpu => PyroWaveDecoder::Gpu,
            PyroWaveDecoder::Gpu => PyroWaveDecoder::Cpu,
        },
        sdr_10bit: true,
        prefer_yuv444: true,
        hdr_format: nightjar_policy::video_codec::hdr::HdrFormatChoice::Hdr10,
        video_scaling: VideoScaling::Fill,
        align_video_top: true,
        host_display: HostDisplay::Physical,
        virtual_display: true,
        virtual_display_scale: 125,
        frame_pacing: FramePacing::Smoothness,
        vrr: true,
        ..Settings::default()
    };
    let mut f = settings_with(saved.clone());
    f.l.tearing_supported = true;
    for (section, row, value, reason) in [
        ("Expert", "HDR format", "HDR10 only", "Not used without HDR"),
        ("Expert", "4:4:4 full color", "On", "Not used with PyroWave"),
        ("Expert", "10-bit SDR color", "On", "Not used with PyroWave"),
        (
            "Debug",
            "Video decoding",
            "Software",
            "Not used with PyroWave",
        ),
        (
            "Display & image",
            "Video position",
            "Top",
            "Not used with Fill",
        ),
        (
            "Display & image",
            "PC render resolution",
            "125%",
            "Not used without Virtual display",
        ),
        (
            "Display & image",
            "Frame pacing",
            FramePacing::Smoothness.label(),
            "Not used with Variable refresh rate",
        ),
    ] {
        in_section(&mut f, section);
        assert!(
            f.drawn.iter().any(|text| text.starts_with(reason)),
            "{row}: {:?}",
            f.drawn
        );
        assert!(row_words(&f, row).contains(&"Reset"));
        click_value(&mut f, row, value);
        assert!(!egui::Popup::is_any_open(&f.ctx));
        assert_eq!(f.l.settings, saved);
    }
    f.l.settings.codec = CodecPreference::Auto;
    f.l.settings.hdr = true;
    in_section(&mut f, "Debug");
    assert!(shows(&f, "Not used without PyroWave"));
    assert!(row_words(&f, "PyroWave decoder").contains(&"Reset"));
    in_section(&mut f, "Expert");
    assert!(shows(&f, "Not used with HDR"));
    assert!(!shows(&f, "Not used without HDR"));
    assert_eq!(f.l.settings.hdr_format, saved.hdr_format);
    assert!(f.l.settings.sdr_10bit);
    f.l.settings.video_scaling = VideoScaling::Fit;
    f.l.settings.host_display = HostDisplay::HostDefault;
    f.l.tearing_supported = false;
    in_section(&mut f, "Display & image");
    assert!(!shows(&f, "Not used without Virtual display"));
    assert!(!shows(&f, "Not used with Variable refresh rate"));
    assert_eq!(f.l.settings.frame_pacing, saved.frame_pacing);
    assert_eq!(
        f.l.settings.virtual_display_scale,
        saved.virtual_display_scale
    );
}

#[test]
fn the_screens_hdr_switch_shows_only_where_windows_can_switch_it() {
    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    let id = f.hosts.list[0].id;
    for (switchable, screen, shown) in [
        (false, Screen::Settings, false),
        (true, Screen::Settings, true),
        (true, Screen::HostSettings(id), false),
    ] {
        f.l.hdr_switchable = switchable;
        f.l.go(screen);
        in_section(&mut f, "Video");
        assert_eq!(
            setting_keys(&f).contains(&"hdr_screen_switch"),
            shown,
            "{switchable} {screen:?}"
        );
    }
    assert!(f.l.settings.hdr_screen_switch, "on by itself");
}

#[test]
fn inactive_search_obeys_device_eligibility_even_with_overrides() {
    let mut f = settings_with(Settings {
        hdr_max_brightness: true,
        hdr_white_nits: 110,
        hdr_desktop_brightness: true,
        usb_auto_forwarding: false,
        ..Settings::default()
    });
    for (ios, tv, apple_tv) in [
        (true, false, false),
        (false, true, true),
        (false, true, false),
        (false, false, false),
    ] {
        (f.l.ios, f.l.tv, f.l.apple_tv) = (ios, tv, apple_tv);
        // Keep focus in the search as the user types. A TV recovers a missing row's focus
        // by reopening the page, which clears a query injected while that row had focus.
        f.press_with(Key::F, egui::Modifiers::COMMAND);
        for (query, key, eligible) in [
            ("Max brightness in HDR", "hdr_max_brightness", ios),
            ("HDR white level", "hdr_white_nits", ios),
            (
                "Automatic USB forwarding",
                "usb_auto_forwarding",
                !ios && !tv,
            ),
            ("Allow requests", "mcp_allow_requests", !ios && !tv),
            ("HDR format", "hdr_format", !tv || apple_tv),
        ] {
            f.l.settings_view.query = query.into();
            f.settle();
            assert_eq!(
                setting_keys(&f).contains(&key),
                eligible,
                "{key} iOS={ios} TV={tv} Apple TV={apple_tv}: {:?}",
                f.drawn
            );
            if matches!(key, "hdr_max_brightness" | "hdr_white_nits") && eligible {
                assert!(shows(&f, "Not used without HDR"));
            }
        }
    }
    #[cfg(target_os = "linux")]
    for wayland in [false, true] {
        f.l.wayland = wayland;
        f.l.settings_view.query = "Match desktop HDR brightness".into();
        f.settle();
        assert_eq!(
            setting_keys(&f).contains(&"hdr_desktop_brightness"),
            wayland
        );
    }
}

/// Settings → Controller → More keeps the way to the Input Monitoring help, with controllers off
/// and none connected, and asking for it turns the reminders back on. It asks macOS for nothing.
#[cfg(target_os = "macos")]
#[test]
fn steam_controller_access_brings_the_help_and_its_reminders_back() {
    const ROW: &str = "Steam Controller access";
    for (hidden, label) in [(false, "Show help"), (true, "Show help and reminders")] {
        let mut f = settings_with(Settings {
            controllers: false,
            input_monitoring_help_hidden: hidden,
            ..Settings::default()
        });
        f.size = vec2(1280.0, 4000.0);
        in_section(&mut f, "Controller");
        assert!(!shows(&f, ROW), "behind the fold: {:?}", f.drawn);
        open_folds(&mut f);
        in_section(&mut f, "Controller");
        assert!(shows(&f, ROW) && shows(&f, label), "{:?}", f.drawn);
        let noted = f
            .drawn
            .iter()
            .any(|t| t.contains("Automatic reminders are off."));
        assert_eq!(noted, hidden, "{:?}", f.drawn);
        let commands = click_text(&mut f, label);
        if hidden {
            assert!(matches!(
                commands.as_slice(),
                [Command::SaveSettings, Command::ShowInputMonitoringHelp]
            ));
        } else {
            assert!(matches!(
                commands.as_slice(),
                [Command::ShowInputMonitoringHelp]
            ));
        }
        assert!(!f.l.settings.input_monitoring_help_hidden);
    }
    let mut f = settings_with(Settings::default());
    f.l.settings_view.query = "steam controller access".into();
    f.settle();
    assert!(shows(&f, ROW), "{:?}", f.drawn);
}

/// The access help is the main settings' alone.
#[cfg(target_os = "macos")]
#[test]
fn a_pcs_settings_have_no_steam_controller_access_row() {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = vec2(1280.0, 4000.0);
    let id = f.hosts.list[0].id;
    f.l.open_host_settings(id, &f.hosts.list[0]);
    f.l.settings_view.query = "steam controller access".into();
    f.settle();
    assert!(
        f.l.settings_view
            .drawn
            .iter()
            .all(|(id, _)| *id != "steam_controller_access"),
        "{:?}",
        f.l.settings_view.drawn
    );
}
