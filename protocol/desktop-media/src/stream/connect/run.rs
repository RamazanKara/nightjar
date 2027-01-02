//! Single-attempt desktop stream launch, preflight, session start, and `Facts` assembly,
//! extracted from `stream::connect` to keep module size bounded while keeping all i18n
//! string literals in `connect.rs`.

use std::sync::Arc;

use super::super::*;
use super::failure_text;
use super::{
    ConnectError, JumboPreflight, JumboSkip, Location, asks_replace, audio_configuration,
    check_resume, frame_warp_for, hint_env, http_cause, input_only_small_refused_text,
    jumbo_fallback_text, jumbo_preflight, keep_roam_watch, link_hints, location_for_route,
    location_override, not_paired_text, placed_audio, plays_714, preflight_then_launch,
    pyrowave_link_text, pyrowave_start_line, reset_packet_size, resume_packet_size, resume_refused,
    roam_watch, route_line, session_config, start_cause, tells_host_wireless,
};
use super::{EARLY_NO_RECORDS, EarlyState, early_decode, early_state, video_capabilities};
use nightjar_core::connect::{
    jumbo_memory::JumboPath,
    launch as core_launch,
    path_speed::{self, PATH_SPEED},
    preflight as core_preflight,
};

use nightjar_policy::quick_suspend::PauseOffer;

/// Only ask when this host explicitly offers a guarded start to this client. An old cached
/// feature cannot turn a failed read into consent to close a running game.
pub(super) fn pause_offer(
    plan: &LaunchPlan,
    read: impl FnOnce() -> Option<nightjar_core::http::native_api::quick_suspend::QuickSuspendStatus>,
) -> Option<PauseOffer> {
    let offered = plan.info.capabilities.has(Feature::PauseAndPlay);
    if !offered
        || plan.resume
        || plan.reconnecting
        || plan.recovery.is_some()
        || plan.join
        || plan.confirm_replace
        || plan.role() != AppRole::Stream
        || plan.app.id <= 0
        || plan.app.control != nightjar_core::http::AppControl::None
    {
        return None;
    }
    PauseOffer::from_status(offered, read()?)
}

/// The worker sends a guarded launch only if a fresh read still names the offered game.
/// On any mismatch there is no request, especially no ordinary launch or resume.
pub(super) fn check_pause(
    plan: &LaunchPlan,
    request: &mut LaunchRequest,
    read: impl FnOnce() -> Option<PauseOffer>,
) -> Result<(), String> {
    if let Some(expected) = &plan.pause_and_play {
        if plan.start_or_resume
            || plan.resume
            || request.confirm_replace
            || read().as_ref() != Some(expected)
        {
            return Err(super::pause_unavailable_text());
        }
        request.pause_and_play = Some(expected.generation.clone());
    }
    Ok(())
}

/// What the automatic PyroWave bitrate has to know to count on the path behind this port; None for a
/// chosen bitrate and without a picture.
pub(super) fn path_start(
    plan: &LaunchPlan,
    role: AppRole,
    port_mbps: u32,
    pace_mbps: u32,
) -> Option<path_speed::Start> {
    let settings = &plan.settings;
    if settings.bitrate_kbps != 0 || role == AppRole::InputOnly {
        return None;
    }
    let (width, height, fps, _) = stream_mode(settings, plan.display);
    let automatic = |link_mbps| {
        let kbps = start_bitrate(settings, width, height, fps, true, link_mbps);
        capped_bitrate(kbps, plan.bitrate_limit_kbps)
    };
    Some(path_speed::Start {
        port_mbps,
        automatic_kbps: automatic(port_mbps),
        least_kbps: automatic(1),
        pace_mbps,
        reconnects: plan.reconnecting,
        may_test: plan.bitrate_limit_kbps == 0,
    })
}

/// A split, a rejoin and a recovery already have their own budget, as does PyroWave.
pub(super) fn fresh_auto_start(plan: &LaunchPlan, role: AppRole, pyrowave: bool) -> bool {
    !pyrowave
        && role == AppRole::Stream
        && plan.app.control == nightjar_core::http::AppControl::None
        && plan.settings.bitrate_kbps == 0
        && !plan.settings.lower_bitrate.keeps()
        && !plan.resume
        && !plan.reconnecting
        && plan.recovery.is_none()
        && !plan.start_or_resume
        && !plan.join
        && !plan.joined
        && !crate::second_screen::this_process()
        && plan.bitrate_before_manual.is_none()
        && plan.resume_bitrate_kbps.is_none()
}

/// Only the port toward this PC counts. The default route and PyroWave overrides can differ.
pub(super) fn wired_port_mbps(route: &crate::network::Route, punched: bool) -> u32 {
    match route.toward {
        Ok(path) if !path.wireless && !route.vpn && !punched => path.link_mbps,
        _ => 0,
    }
}

/// Reads the PC's own list of what it can before a stream that may ask for its headphone
/// surround, where nobody has yet. Without an answer the stream starts as if the PC had none.
pub(super) fn read_the_list(
    plan: &mut LaunchPlan,
    role: AppRole,
    read: impl FnOnce() -> Result<NativeCapabilities, nightjar_core::http::Error>,
) -> Result<(), String> {
    let known = plan.native.is_some();
    let capabilities = &plan.info.capabilities;
    if !spatial_sound::Start::needs_the_list(&plan.settings, role, capabilities, known) {
        return Ok(());
    }
    match read() {
        Ok(native) => {
            plan.record
                .check_server_id(&native.capabilities.host.unique_id)?;
            plan.native = Some(native);
            crate::hosts_types::merge_native(&mut plan.info, plan.native.as_ref());
        }
        Err(error) => eprintln!(
            "nightjar: spatial sound: the PC's list of features couldn't be read: {error}"
        ),
    }
    Ok(())
}

/// Tells the PC about the controllers as they will play, once it is known which game that is.
pub(super) fn describe_controllers(request: &mut LaunchRequest, plan: &LaunchPlan, role: AppRole) {
    let capabilities = &plan.info.capabilities;
    request.playstation_mask = plan.launch_controllers.playstation_mask;
    if !plan.launch_controllers.is_empty()
        && role != AppRole::RemoteMonitor
        && capabilities.has(Feature::ControllerPreparation)
        && capabilities.has_permission(nightjar_core::http::PERMISSION_CONTROLLER)
    {
        request.prepared_controllers = plan
            .launch_controllers
            .list(&plan.settings, &plan.controller_layers());
    }
}

pub(crate) fn connect(
    plan: &mut LaunchPlan,
    shared: Arc<Shared>,
    interrupt: &Interrupt,
) -> Result<(Session, Facts), ConnectError> {
    let timeline = Arc::new(nightjar_core::session::Timeline::default());
    #[cfg(windows)]
    crate::stream::direct::compile_ahead();
    plan.record.check_server_id(&plan.info.unique_id)?;
    if let Some(native) = &plan.native {
        plan.record
            .check_server_id(&native.capabilities.host.unique_id)?;
    }
    let settings = &plan.settings;
    let role = plan.role();
    let (width, height, fps, _) = stream_mode(settings, plan.display);
    if plan.info.access_ended() {
        return Err(tr(nightjar_desktop_config::failure_text::ACCESS_ENDED)
            .to_owned()
            .into());
    }
    if plan.record.server_certificate.is_none() {
        return Err(not_paired_text().into());
    }
    let client = super::host_client_for(&plan.identity, &plan.record, &plan.record.address)?
        .with_https_port(plan.info.https_port);
    let client = Arc::new(client);
    *lock(&shared.host_client) = Some(client.clone());
    if interrupt.is_interrupted() {
        client.cancel_pending_requests();
        return Err("Cancelled.".into());
    }
    read_the_list(plan, role, || client.native_capabilities_with_files())?;
    crate::hosts_types::merge_native(&mut plan.info, plan.native.as_ref());
    let settings = &plan.settings;
    // Asked again on a reconnect: the output may be another one by then.
    let spatial_sound = spatial_sound::Start::of(settings, role, &plan.info.capabilities);
    let audio = match spatial_sound.plan.channels {
        Some(channels) => placed_audio(channels),
        None => audio_configuration(
            settings.audio,
            plan.info.capabilities.has(Feature::Surround714),
            settings.audio == AudioChannels::Surround714
                && plays_714(&settings.audio_output_device),
        ),
    };
    let spatial_sound = spatial_sound.plays(audio.channel_count);
    let ri_key: [u8; 16] = random_bytes();
    let key_id_bytes: [u8; 4] = random_bytes();
    let ri_key_id = i32::from_be_bytes(key_id_bytes) & 0x7FFF_FFFF;
    let refresh_x100 = (plan.display.refresh_hz * 100.0).round() as u32;
    let (rl_gamepad, _) = nightjar_policy::controller::resolve_emulated_controller(
        &settings.emulated_controller,
        plan.info.capabilities.has(Feature::GamepadOverride),
    );
    let in_steam = crate::gamepad::launched_in_steam();
    let running_game = settings.steam_game_layout && in_steam && role == AppRole::Stream;
    if settings.steam_game_layout || in_steam {
        eprintln!(
            "nightjar: Steam layout: enabled={}, launched by Steam={in_steam}, role={role:?}, asked PC for running game={running_game}",
            settings.steam_game_layout
        );
    }
    let mut request = LaunchRequest {
        app_id: plan.app.id,
        app_uuid: plan.app.uuid.clone(),
        role,
        width,
        height,
        fps,
        client_refresh_rate_x100: refresh_x100,
        vrr: plan.vrr,
        hdr: settings.hdr,
        audio,
        ri_key,
        ri_key_id,
        play_local_audio: settings.play_audio_on_host,
        sops: false,
        gamepad_mask: plan.gamepad_mask,
        persist_gamepads: crate::gamepad::one_player(settings),
        confirm_replace: plan.confirm_replace,
        virtual_display: settings.virtual_display,
        virtual_display_scale: settings.virtual_display_scale,
        virtual_display_dpi: settings.virtual_display_dpi,
        host_display: settings.host_display.into(),
        launch_monitor: plan.launch_monitor.clone(),
        fec: Some(settings.error_correction.into()),
        small_stream_input_only: plan.small_stream_input_only,
        mic_only: plan.mic_only(),
        speakers_only: plan.speakers_only(),
        rate_change: rate_change::asked_at_launch(role),
        clipboard_sync: settings.clipboard_sync && role != AppRole::RemoteMonitor,
        display_luminance: plan.display_luminance,
        hdr_calibration: plan.hdr_calibration,
        rtx_hdr: settings.rtx_hdr,
        rtx_video: settings.rtx_video,
        hdr_static_only: settings.hdr_format.static_metadata_only(),
        gamepad: (settings.controllers
            && plan.audio_only.is_none()
            && role != AppRole::RemoteMonitor)
            .then_some(rl_gamepad)
            .flatten()
            .map(str::to_owned),
        // Asked only of a host that follows a game's start, for a stream with a picture; its own
        // setting decides whether the stream's DESCRIBE offers the curtain. Dual screen's second
        // screen shows the same start without one: the curtain is the main screen's.
        launch_curtain: plan.audio_only.is_none() && !crate::second_screen::this_process(),
        party_audio: role == AppRole::Stream && plan.info.capabilities.party_audio_control(),
        motion_cover: settings.motion_cover,
        running_game,
        headphone_surround: spatial_sound.plan.headphone_surround,
        ..Default::default()
    };
    let http_port = plan.http_port();
    // Input-only and monitor recovery can reconnect without resuming an app.
    if plan.resume || plan.reconnecting || plan.start_or_resume {
        let info = timeline
            .step("serverinfo", || client.server_info_https())
            .map_err(|e| ConnectError {
                retryable: recovery::transient_http(&e),
                cause: http_cause(&e),
                message: {
                    eprintln!("nightjar: the request to the PC failed: {e}");
                    failure_text::request_text(&e)
                },
                ..ConnectError::default()
            })?;
        plan.record.check_server_id(&info.unique_id)?;
        let automatic = plan.recovery.is_some();
        if let Some(text) = failure_text::guest_stays_out(automatic, info.last_failure.as_deref()) {
            return Err(text.into());
        }
        plan.info = info;
        crate::hosts_types::merge_native(&mut plan.info, plan.native.as_ref());
    }
    describe_controllers(&mut request, plan, role);
    if plan.start_or_resume {
        plan.resume = plan.app.matches_running_app(
            plan.info.current_game,
            plan.info.current_game_uuid.as_deref(),
        );
    }
    if plan.resume {
        let running = plan.app.matches_running_app(
            plan.info.current_game,
            plan.info.current_game_uuid.as_deref(),
        );
        let offered =
            plan.info.capabilities.availability(Feature::ContinueHere) == Availability::Supported;
        check_resume(plan.join, plan.info.paired, running, offered, || {
            client.stream_move().map(|read| {
                core_launch::name_new_player(read, |id, uuid| {
                    plan.app.matches_running_app(id, uuid)
                })
            })
        })?;
        let (rl_gamepad, _) = nightjar_policy::controller::resolve_emulated_controller(
            &settings.emulated_controller,
            plan.info.capabilities.has(Feature::GamepadOverride),
        );
        request.gamepad =
            (settings.controllers && plan.audio_only.is_none() && role != AppRole::RemoteMonitor)
                .then_some(rl_gamepad)
                .flatten()
                .map(str::to_owned);
    }
    let scm = plan
        .info
        .capabilities
        .trusted_codec_mode_support(plan.info.server_codec_mode_support);
    let packed444 = plan.packed_modes != 0;
    let offer = offered_formats_decoding(
        settings,
        scm,
        &plan.color_decodable,
        plan.base_decodable.decodable,
        packed444,
    );
    request.ten_bit_sdr = launches_ten_bit_sdr(settings, &offer);
    let route = crate::network::route(&plan.record.address);
    let toward = route.toward;
    let network = plan.network.toward(toward);
    let supports_wireless_hint = plan.info.capabilities.supports_client_wireless_hint();
    let client_wireless = tells_host_wireless(true, supports_wireless_hint, network.wireless());
    let routed_link_mbps = network.wired_link_mbps();
    if network.wireless() && !client_wireless {
        eprintln!(
            "nightjar: not telling the PC the route is wireless: the PC does not support the wireless-route hint"
        );
    }
    eprintln!(
        "nightjar: route to the PC: {}",
        route_line(
            toward,
            network.wireless(),
            routed_link_mbps,
            network.link_mbps
        )
    );
    let measured_pace = plan
        .pace
        .as_ref()
        .map_or(0, |pace| pace.for_network(&network, plan.host_link_mbps));
    let link_override = hint_env("NIGHTJAR_PYROWAVE_LINK_MBPS");
    let LinkHints {
        link_mbps,
        sent_link_mbps,
        pace_mbps,
    } = link_hints(
        true,
        routed_link_mbps,
        link_override,
        measured_pace,
        hint_env("NIGHTJAR_PYROWAVE_PACE_MBPS"),
    );
    let pyrowave = offers_pyrowave(offer.formats, scm);
    let counts_on_path = pyrowave && link_override.is_none();
    let link_mbps = path_start(plan, role, link_mbps, pace_mbps)
        .filter(|_| counts_on_path)
        .map_or(link_mbps, |start| {
            PATH_SPEED.toward(&plan.record.address, start, Instant::now(), || {
                timeline.step("path test", || client.probe_path(&plan.info))
            })
        });
    let (mut bitrate, bitrate_lowered) = launch_bitrate(
        settings,
        (width, height, fps),
        pyrowave,
        link_mbps,
        plan.bitrate_limit_kbps,
        network.cellular || network.metered,
    );
    if pyrowave && settings.bitrate_kbps == 0 {
        eprintln!(
            "nightjar: {}",
            pyrowave_start_line(bitrate, width, height, fps, link_mbps)
        );
    }
    let punched = plan
        .record
        .address
        .parse()
        .is_ok_and(nightjar_core::internet::is_tunnel);
    if fresh_auto_start(plan, role, pyrowave) {
        bitrate = super::auto_rate::with_limits(
            &plan.record, &network, settings, bitrate, wired_port_mbps(&route, punched),
        );
        request.auto_rate = super::auto_rate::launch(plan, &route, bitrate, sent_link_mbps);
    }
    if interrupt.is_interrupted() {
        client.cancel_pending_requests();
        return Err("Cancelled.".into());
    }
    let (location, route_packet_size) =
        location_for_route(location_override(), route.vpn || punched);
    let mut packet_size = route_packet_size;
    let mut jumbo_fallback = None;
    let mut jumbo_passed = false;
    if settings.packet_size > 0 {
        packet_size = settings.packet_size as i32;
        eprintln!("nightjar: --packet-size {packet_size}");
    }
    let auto_reconnect = plan.resume && plan.recovery.is_some();
    let preflight = jumbo_preflight(
        location,
        plan.record.address.parse::<std::net::IpAddr>().ok(),
        plan.info.capabilities.max_video_packet(),
        plan.info.pyrowave_burst_probe,
        settings.packet_size,
        settings.jumbo_frames,
        auto_reconnect,
    );
    let mut jumbo_path = crate::config::config_dir().ok().and_then(|dir| {
        let wired_mbps = if network.wireless() {
            0
        } else {
            network.link_mbps
        };
        JumboPath::new(
            &dir,
            plan.record.server_id(),
            &plan.record.address,
            wired_mbps,
        )
    });
    check_pause(plan, &mut request, || {
        pause_offer(plan, || client.quick_suspend().ok())
    })?;
    // What comes along should be there when the game looks for it. A game that runs already
    // gets it in the stream.
    let brings = role == AppRole::Stream && !plan.resume && !plan.reconnecting;
    let usb_began = Instant::now();
    let usb_start = format!("{:016x}", u64::from_be_bytes(random_bytes()));
    let native = plan.native.as_ref();
    let usb = brings
        .then(|| crate::usb::Panel::ahead(&client, &usb_start, native, settings, &plan.usb))
        .flatten();
    request.usb_start = usb.is_some().then_some(usb_start);
    let launched = preflight_then_launch(
        || match preflight {
            JumboPreflight::Probe { candidate } => {
                let outcome = timeline.step("jumbo test", || {
                    core_preflight::run_jumbo_probe_with_client(
                        &client,
                        jumbo_path.as_mut(),
                        candidate,
                        route_packet_size,
                        settings.packet_size,
                        settings.jumbo_frames,
                    )
                });
                packet_size = outcome.packet_size;
                jumbo_passed = outcome.passed;
                if outcome.fallback_notice {
                    jumbo_fallback = Some(jumbo_fallback_text());
                }
            }
            JumboPreflight::Skip(JumboSkip::NotAsked) => {}
            JumboPreflight::Skip(reason) => {
                eprintln!(
                    "nightjar: jumbo video packets {}; streaming normal packets",
                    reason.reason()
                );
                packet_size = if auto_reconnect && reason == JumboSkip::Resume {
                    resume_packet_size(
                        plan.negotiated_packet_size,
                        route_packet_size,
                        settings.packet_size,
                    )
                } else {
                    reset_packet_size(route_packet_size, settings.packet_size)
                };
            }
        },
        || {
            if interrupt.is_interrupted() {
                return Err(HttpError::Cancelled);
            }
            if !plan.reconnecting {
                plan.client_commands.start_before_launch(&shared, interrupt);
            }
            if let Some(usb) = &usb {
                let missing = timeline.step("usb devices", || {
                    usb.settle(&plan.usb.devices, usb_began, &|| interrupt.is_interrupted())
                });
                for text in missing {
                    eprintln!("nightjar: USB: {text}");
                    shared.notify(Notice::UsbMissing(text));
                }
            }
            if interrupt.is_interrupted() {
                return Err(HttpError::Cancelled);
            }
            let told = shared.clone();
            timeline.step("launch request", || {
                nightjar_core::connect::join_wait::saying_a_wait(
                    &client,
                    &plan.info.capabilities,
                    move |wait| told.notify(Notice::StartWaits(wait)),
                    || {
                        if plan.resume {
                            match client.resume(&request, &plan.info) {
                                Err(HttpError::Status { code, message })
                                    if plan.start_or_resume
                                        && nightjar_policy::continue_here::nothing_to_resume(
                                            code, &message,
                                        ) =>
                                {
                                    eprintln!(
                                        "nightjar: the game closed before it could be resumed ({code}): starting it"
                                    );
                                    client.launch(&request, &plan.info)
                                }
                                answer => answer,
                            }
                        } else {
                            client.launch(&request, &plan.info)
                        }
                    },
                )
            })
        },
    );
    if interrupt.is_interrupted() {
        return Err("Cancelled.".into());
    }
    let refused = |why: String| -> ConnectError {
        if plan.small_stream_input_only {
            input_only_small_refused_text(&why).into()
        } else {
            why.into()
        }
    };
    let launched = match launched {
        Err(e) if asks_replace(plan, role, &e) => {
            if plan.info.capabilities.availability(Feature::ContinueHere) == Availability::Supported
            {
                // The question goes without the name when the PC cannot say who plays.
                *lock(&shared.replaces) =
                    client.stream_move().ok().and_then(|read| read.playing_on);
            }
            if !interrupt.is_interrupted() {
                let offer = pause_offer(plan, || client.quick_suspend().ok());
                let offer = offer.filter(|offer| {
                    lock(&shared.replaces)
                        .as_ref()
                        .is_none_or(|p| p.app.title == offer.title)
                });
                *lock(&shared.pause_offer) = offer;
            }
            return Err(ConnectError {
                message: e.to_string(),
                asks_replace: true,
                ..ConnectError::default()
            });
        }
        Err(HttpError::Status { code, message }) if plan.pause_and_play.is_some() => {
            return Err(ConnectError::host_refused(code, &message, true));
        }
        Err(HttpError::Status { code, message })
            if nightjar_policy::recovery::host_still_closing(code, &message) =>
        {
            eprintln!("nightjar: the PC still has a stream open ({code}): {message}");
            let refusal = refused(failure_text::refused_text(code, &message));
            return Err(super::retried_refusal(refusal, code, &message));
        }
        Ok(Some(mut launched)) => {
            *lock(&shared.game_target) = (launched.targeted_quit, launched.game_target.take());
            shared.desktop.store(launched.desktop, Ordering::Relaxed);
            // Shown once the stream runs; an automatic reconnect does not show it again.
            if let Some(warning) = launched.warning.take().filter(|_| !auto_reconnect) {
                shared.notify(crate::stream::pipeline::Notice::LaunchWarning(warning));
            }
            launched
        }
        Ok(None) => return Err(refused(failure_text::declined_text())),
        Err(nightjar_core::http::Error::Status { code, message }) => {
            if let Some(why) = plan
                .resume
                .then(|| resume_refused(plan.join, code, &message))
                .flatten()
            {
                return Err(why.into());
            }
            eprintln!("nightjar: the PC refused the start ({code}): {message}");
            let mut error = ConnectError::host_refused(code, &message, false);
            if plan.small_stream_input_only {
                error.message = input_only_small_refused_text(&error.message);
            }
            return Err(error);
        }
        Err(e) => {
            return Err(ConnectError {
                retryable: recovery::transient_http(&e),
                cause: http_cause(&e),
                message: {
                    eprintln!("nightjar: the request to the PC failed: {e}");
                    failure_text::request_text(&e)
                },
                ..ConnectError::default()
            });
        }
    };
    if interrupt.is_interrupted() {
        return Err("Cancelled.".into());
    }
    // Never carry an accepted offer into the session or a reconnect.
    plan.pause_and_play = None;
    let early = early_decode(false);
    if punched && location == Location::Remote {
        eprintln!(
            "nightjar: streaming over a direct internet path: remote with {packet_size} byte packets"
        );
    } else if route.vpn && location == Location::Remote {
        eprintln!(
            "nightjar: the route to the PC is a VPN: streaming as remote with {packet_size} byte packets"
        );
    }
    let mut iv = [0u8; 16];
    iv[..4].copy_from_slice(&ri_key_id.to_be_bytes());
    let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
    let video_capabilities = video_capabilities(
        &plan.base_decodable,
        plan.hardware == Hardware::None,
        super::env_flag("NIGHTJAR_DESKTOP_RFI").unwrap_or(true),
        super::early::software_slices(
            offer.formats,
            cores,
            super::env_flag("NIGHTJAR_DESKTOP_SLICES"),
        ),
        cores,
    );
    let stream = StreamConfig {
        width: width as i32,
        height: height as i32,
        fps: fps as i32,
        bitrate_kbps: bitrate as i32,
        packet_size,
        audio,
        supported_video_formats: offer.formats,
        experimental_packed_444: packed444,
        packed444_modes: plan.packed_modes,
        client_refresh_rate_x100: refresh_x100 as i32,
        screen_rate_x100: screen_rate_x100(
            settings,
            plan.display,
            plan.kms_planes || cfg!(target_os = "tvos"),
        ),
        color_space: if settings.hdr {
            COLORSPACE_REC_2020
        } else {
            COLORSPACE_REC_709
        },
        color_range: if settings.full_range {
            COLOR_RANGE_FULL
        } else {
            COLOR_RANGE_LIMITED
        },
        microphone: !plan.speakers_only() && settings.microphone && role != AppRole::RemoteMonitor,
        #[cfg(target_os = "linux")]
        audio_passthrough: {
            let hires = settings.sound_quality.pcm_format().is_some()
                && settings.audio == crate::config::AudioChannels::Stereo
                && !spatial_sound.placed()
                && !settings.mute_audio;
            pipeline::passthrough_codecs(
                (settings.audio_passthrough && !spatial_sound.placed()) || hires,
                settings.mute_audio,
            )
        },
        #[cfg(not(target_os = "linux"))]
        audio_passthrough: pipeline::passthrough_codecs(
            settings.audio_passthrough && !spatial_sound.placed(),
            settings.mute_audio,
        ),
        #[cfg(target_os = "linux")]
        audio_pcm_format: (settings.audio == crate::config::AudioChannels::Stereo
            && !spatial_sound.placed()
            && !settings.mute_audio)
            .then(|| settings.sound_quality.pcm_format())
            .flatten(),
        #[cfg(target_os = "linux")]
        audio_force_pcm_for_hires: settings.sound_quality.pcm_format().is_some()
            && settings.audio == crate::config::AudioChannels::Stereo
            && !spatial_sound.placed()
            && !settings.mute_audio
            && !settings.audio_passthrough,
        haptics_pcm: !cfg!(any(target_os = "ios", target_os = "tvos"))
            && plan.audio_only.is_none()
            && settings.controllers
            && settings.controller_audio
            && role != AppRole::RemoteMonitor,
        ps_speaker_pcm: !cfg!(any(target_os = "ios", target_os = "tvos"))
            && plan.audio_only.is_none()
            && settings.controllers
            && settings.controller_audio
            && role != AppRole::RemoteMonitor,
        pyrowave_link_mbps: sent_link_mbps as i32,
        pyrowave_pace_mbps: pace_mbps as i32,
        client_wireless,
        wifi_keepawake: settings.wifi_keepawake && network.wifi && role != AppRole::InputOnly,
        pyrowave_records_supported: plan.info.capabilities.has(Feature::PyroWaveRecords),
        pyrowave_row_order: false,
        encryption_flags: ENCFLG_ALL,
        remote_input_aes_key: ri_key,
        remote_input_aes_iv: iv,
        video_capabilities,
        audio_capabilities: CAPABILITY_DIRECT_SUBMIT,
        video_fec: settings.error_correction.into(),
        hdr_format: asked_hdr_format(settings_hdr_format(
            settings,
            plan.info
                .capabilities
                .evidence()
                .map_or(-1, |evidence| evidence.hdr_formats),
            offer.formats,
            reads_dolby_vision(),
            packed444,
        )),
        // The draw pass takes only peaks from the RPUs, so it takes 8.1 full range where the host
        // offers it; the ANNOUNCE asks only then (sdp).
        dolby_vision_full_range: settings.full_range,
        // The unpacking shader tone maps by the picture's own peak (`packed444::tone`).
        packed_hdr10_plus: settings.hdr && !settings.hdr_format.static_metadata_only(),
        ..Default::default()
    };
    let controllers_only = launched.controllers_only;
    let address = launched
        .stream_address
        .unwrap_or_else(|| plan.record.address.clone());
    let host = launched.ticket.host_info(address, &plan.info, scm);
    let watch = roam_watch(settings, &host.address, &shared);
    let roam_shared = shared.clone();
    let usb_ask_started =
        !settings.no_usb_devices && plan.info.capabilities.has(Feature::NativeApi);
    if usb.is_some() {
        // It takes them: it just did. The stream goes on with the devices at once.
        *lock(&shared.usb_native) = plan.native.clone().map(Ok);
    } else if usb_ask_started {
        let usb_client = client.clone();
        let usb_shared = shared.clone();
        if let Err(err) = std::thread::Builder::new()
            .name("usb-caps".into())
            .spawn(move || {
                let res = usb_client
                    .native_capabilities_with_files()
                    .map_err(|e| e.to_string());
                *lock(&usb_shared.usb_native) = Some(res);
                usb_shared.wake();
            })
        {
            *lock(&shared.usb_native) = Some(Err(format!("usb-caps thread failed: {err}")));
            shared.wake();
        }
    }
    let passthrough = stream.audio_passthrough;
    let frame_warp = frame_warp_for(settings, role, &plan.info.capabilities);
    let mut config = session_config(
        settings,
        role,
        stream,
        location,
        watch.is_some() && settings.client_roaming,
    );
    config.speakers_only = plan.speakers_only();
    config.first_video_wait = plan.first_video_wait();
    config.frame_warp = frame_warp.clone();
    config.cursor_shape_large = plan.info.capabilities.cursor_shape_large();
    config.cursor_state = plan.info.capabilities.cursor_state();
    let jumbo_untested = jumbo_path.as_ref().is_some_and(JumboPath::untested);
    config.jumbo_path = jumbo_path;
    if settings.packet_size == 0
        && !settings.jumbo_frames
        && !pyrowave
        && let Ok(dir) = crate::config::config_dir()
    {
        config.packet_path = Some(nightjar_core::session::PacketPath::new(
            &dir,
            &plan.record.unique_id,
            nightjar_desktop_config::tips::network_mark(&network, &plan.record.address),
            network.link_mbps,
        ));
    }
    config.timeline = timeline;
    let decoder = pipeline::Decoder::new(shared.clone(), plan.hardware)
        .with_early_decode(early)
        .with_native_decoding(plan.settings.native_decoding)
        .with_gpu_decoder(plan.gpu_decoder)
        .with_dmabuf(plan.dmabuf)
        .with_kms_planes(plan.kms_planes)
        .with_metal_renderer(plan.metal_renderer)
        .with_gpu_renderer(plan.gpu_renderer)
        .with_device(plan.device.clone());
    #[cfg(target_os = "linux")]
    let decoder = decoder.with_stable_clocks(plan.settings.amd_stable_clocks);
    #[cfg(target_os = "linux")]
    let requested_hires_rate = if settings.audio == crate::config::AudioChannels::Stereo
        && !settings.mute_audio
    {
        settings
            .sound_quality
            .pcm_format()
            .map_or(0, |fmt| fmt.rate_hz)
    } else {
        0
    };
    #[cfg(not(target_os = "linux"))]
    let requested_hires_rate = 0u32;
    let audio_init_hires_rate = if requested_hires_rate > 48_000 && spatial_sound.placed() {
        shared.notify(Notice::HiResFallback {
            requested_hz: requested_hires_rate,
            actual_hz: 48_000,
            opus: true,
        });
        0
    } else {
        requested_hires_rate
    };
    let session = Session::start(
        &host,
        config,
        Box::new(decoder),
        pipeline::audio_renderer_with_hires(
            shared.clone(),
            passthrough,
            settings,
            spatial_sound.on_device(),
            sound_memory::SoundMemory::new(plan.record.sound_memory.clone(), &network),
            audio_init_hires_rate,
        ),
        Arc::new(pipeline::Events::new(shared.clone())),
        interrupt,
    )
    .map_err(|e| {
        if e.video_abandoned {
            lock(&shared.teardowns).push(crate::stream::Teardown::abandoned());
        }
        let host_failure = ((plan.recovery.is_none() || (packed444 && e.code == 400))
            && nightjar_policy::launch::refused_in_handshake(Some(e.stage.name())))
        .then(|| {
            client
                .server_info(false)
                .ok()
                .filter(|info| info.unique_id == plan.record.server_id())
                .and_then(|info| info.last_failure)
        })
        .flatten();
        eprintln!("nightjar: could not start the stream: {e}");
        let packed_refused = nightjar_core::full_chroma::restarts_without(packed444, e.code)
            || packed_refused_by_host_failure(packed444, e.stage, e.code, host_failure.as_deref());
        ConnectError {
            retryable: !e.video_abandoned && recovery::transient_start(e.stage, e.code),
            cause: start_cause(e.stage),
            message: failure_text::stage_failed_text(e.stage, e.code, http_port, || {
                plan.recovery.is_none().then_some(host_failure).flatten()
            }),
            packed_refused,
            ..ConnectError::default()
        }
    })?;
    if let Some(usb) = usb {
        usb.join(&session);
        *lock(&shared.usb_ahead) = Some(usb);
    }
    let outcome = session.outcome();
    let (stream_width, stream_height, stream_fps) = (
        outcome.config.width as u32,
        outcome.config.height as u32,
        outcome.config.fps.max(1) as u32,
    );
    let link = nightjar_policy::pyrowave::link_notice(
        stream_width,
        stream_height,
        stream_fps,
        link_mbps,
        capped_bitrate(settings.bitrate_kbps, plan.bitrate_limit_kbps),
    )
    .map(|notice| pyrowave_link_text(&notice, stream_width, stream_height, stream_fps));
    let minimum = pyrowave_minimum_notice(
        outcome.config.bitrate_kbps as u32,
        stream_width,
        stream_height,
        stream_fps,
    );
    let (pyrowave_link, pyrowave_minimum) =
        pyrowave_notices_if_stream(outcome.negotiated_video_format, link, minimum);
    if jumbo_fallback.is_none()
        && jumbo_passed
        && outcome.config.packet_size
            <= i32::from(rubylight_protocol::video_packet::STOCK_MAX_VIDEO_PACKET)
        && settings.jumbo_frames
    {
        jumbo_fallback = Some(jumbo_fallback_text());
    }
    keep_roam_watch(&roam_shared, watch);
    session.watch_host(plan.info.https_port, gateway::toward);
    let frame_warp = frame_warp.filter(|warp| warp.keep_offered(&outcome.host_control_messages));
    let warps = frame_warp.as_ref().is_some_and(|warp| warp.warps());
    let frame_warp_refused = if settings.frame_warp && role == AppRole::Stream && !warps {
        super::super::frame_warp_v2::Refusal::of(
            plan.info.capabilities.availability(Feature::FrameWarp),
        )
    } else {
        super::super::frame_warp_v2::Refusal::None
    };
    let mut facts = Facts {
        spatial_sound,
        frame_warp,
        frame_warp_refused,
        wireless: network.wifi,
        wifi_keepawake_active: outcome.wifi_keepawake_ms > 0,
        wlan_streaming: wlan::should_enable(network.wireless(), network.error.is_some()),
        role,
        controllers_only,
        width: outcome.config.width,
        height: outcome.config.height,
        fps: outcome.config.fps,
        bitrate_kbps: outcome.config.bitrate_kbps,
        bitrate_lowered,
        packet_size: if session.uses_small_packets() {
            nightjar_policy::doctor_v2::packets::SMALL
        } else {
            super::facts_packet_size(packet_size, outcome.config.packet_size)
        },
        format: outcome.negotiated_video_format,
        host_timing: outcome
            .host_control_messages
            .contains(&HOST_TIMING_MESSAGE_TYPE),
        link_notice: outcome
            .host_control_messages
            .contains(&LINK_NOTICE_MESSAGE_TYPE),
        pipeline_rates: outcome
            .host_control_messages
            .contains(&PIPELINE_RATES_MESSAGE_TYPE),
        clock_sync: outcome
            .host_control_messages
            .contains(&CLOCK_SYNC_MESSAGE_TYPE),
        capture_timing: outcome.capture_timing,
        quick_suspend: outcome
            .host_control_messages
            .contains(&rubylight_protocol::quick_suspend::QUICK_SUSPEND_MESSAGE_TYPE),
        guests_changed: outcome
            .host_control_messages
            .contains(&rubylight_protocol::guests_changed::GUESTS_CHANGED_MESSAGE_TYPE),
        running_game: outcome
            .host_control_messages
            .contains(&rubylight_protocol::running_game::RUNNING_GAME_MESSAGE_TYPE),
        launch_curtain: outcome
            .host_control_messages
            .contains(&rubylight_protocol::launch_curtain::LAUNCH_CURTAIN_STATE_MESSAGE_TYPE),
        display_caps: outcome
            .host_control_messages
            .contains(&rubylight_protocol::control::DISPLAY_CAPS_MESSAGE_TYPE),
        cursor_shapes: plan.info.capabilities.has(Feature::CursorShape)
            && outcome.host_control_messages.contains(&0x5540),
        cursor_position: outcome
            .host_control_messages
            .contains(&rubylight_protocol::cursor_shape::CURSOR_POSITION_MESSAGE_TYPE),
        text_input: plan.info.capabilities.has(Feature::TextInput)
            && outcome
                .host_control_messages
                .contains(&rubylight_protocol::text_input::TEXT_INPUT_MESSAGE_TYPE)
            && role != AppRole::RemoteMonitor,
        controller_limit: session.input(|q| q.max_controllers()),
        keyboard_layout: plan.info.capabilities.has(Feature::ClientKeyboardLayout)
            && outcome
                .host_control_messages
                .contains(&rubylight_protocol::keyboard_layout::KEYBOARD_LAYOUT_MESSAGE_TYPE)
            && role != AppRole::RemoteMonitor,
        clipboard: plan.info.capabilities.has(Feature::Clipboard) && role != AppRole::RemoteMonitor,
        clipboard_sync: settings.clipboard_sync
            && outcome
                .host_control_messages
                .contains(&rubylight_protocol::clipboard_sync::CLIPBOARD_SYNC_MESSAGE_TYPE)
            && role != AppRole::RemoteMonitor,
        image_clipboard: plan.info.capabilities.has(Feature::ImageClipboard)
            && role != AppRole::RemoteMonitor,
        server_commands: if plan.info.capabilities.has(Feature::ServerCommands)
            && role != AppRole::RemoteMonitor
        {
            plan.info
                .server_commands
                .iter()
                .take(256)
                .cloned()
                .collect()
        } else {
            Vec::new()
        },
        runtime_bitrate: plan.info.capabilities.has(Feature::RuntimeBitrate)
            && role != AppRole::InputOnly,
        reconfigure: outcome
            .host_control_messages
            .contains(&RECONFIGURE_MESSAGE_TYPE)
            && !outcome.config.experimental_packed_444
            && outcome.negotiated_video_format & VIDEO_FORMAT_MASK_PYROWAVE == 0
            && role == AppRole::Stream,
        rate_change: rate_change::offered(&outcome.host_control_messages, role),
        stream_dvr: plan.info.capabilities.has(Feature::StreamDvr)
            && outcome
                .host_control_messages
                .contains(&rubylight_protocol::stream_dvr::DVR_STATE_MESSAGE_TYPE)
            && role == AppRole::Stream,
        party_audio: plan.info.capabilities.has(Feature::PartyAudio) && role == AppRole::Stream,
        party_audio_control: outcome
            .host_control_messages
            .contains(&rubylight_protocol::party_audio::PARTY_AUDIO_CONTROL_MESSAGE_TYPE),
        usb: if !usb_ask_started {
            crate::usb::Offer::NONE
        } else if let Some(native) = lock(&shared.usb_native).take() {
            crate::usb::offer(&plan.info.capabilities, Some(native))
        } else {
            // Defer waiting on slow/stalled hosts to Streaming::pump so connect readiness never blocks on USB metadata.
            shared
                .usb_pending
                .store(true, std::sync::atomic::Ordering::Release);
            crate::usb::Offer::NONE
        },
        touch: outcome.host_pen_touch && role != AppRole::RemoteMonitor,
        phase_lock: settings.phase_lock
            && outcome
                .host_control_messages
                .contains(&rubylight_protocol::phase_lock::REPORT_MESSAGE_TYPE),
        early_decode: early_state(
            early,
            outcome.negotiated_video_format & VIDEO_FORMAT_MASK_PYROWAVE != 0,
            outcome.pyrowave_records_enabled,
        ) == EarlyState::On,
        early_without_records: early_state(
            early,
            outcome.negotiated_video_format & VIDEO_FORMAT_MASK_PYROWAVE != 0,
            outcome.pyrowave_records_enabled,
        ) == EarlyState::NoRecords,
        hdr_lost: hdr_notice(settings, outcome.negotiated_video_format),
        packed_hdr10_plus: super::super::packed444::tone::Hdr10Plus::of(
            settings.hdr
                && outcome.config.experimental_packed_444
                && outcome.negotiated_video_format & VIDEO_FORMAT_MASK_10BIT != 0,
            settings.hdr_format.static_metadata_only(),
            outcome.packed_hdr10_plus,
        ),
        color_notice: color_notice(&offer, outcome.negotiated_video_format),
        pyrowave_fallback: None,
        pyrowave_link,
        pyrowave_minimum,
        jumbo_fallback,
        jumbo_untested,
        codec_fallback: None,
        app_name: plan.app.name.clone(),
        host_name: plan.host_name.clone(),
        host_platform: plan.info.host_platform,
        host_diagnostics: HostDiagnostics {
            version: plan
                .native
                .as_ref()
                .map(|n| n.capabilities.host.version.clone())
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    let app_version = &plan.info.game_stream().app_version;
                    app_version.clone().filter(|s| !s.is_empty())
                }),
            os: plan
                .native
                .as_ref()
                .and_then(|n| n.capabilities.host.os.clone()),
            gpu: plan
                .native
                .as_ref()
                .and_then(|n| n.capabilities.host.gpu.clone()),
            gpu_driver: plan
                .native
                .as_ref()
                .and_then(|n| n.capabilities.host.gpu_driver.clone()),
            git_commit: plan
                .native
                .as_ref()
                .and_then(|n| n.capabilities.host.git_commit.clone()),
        },
    };
    let reported = plan.info.server_codec_mode_support;
    if let Some((log, notice)) = pyrowave_fallback(
        settings.codec,
        (scm, reported),
        offer.formats,
        outcome.negotiated_video_format,
    ) {
        eprintln!("{log}");
        facts.pyrowave_fallback = Some(notice);
    }
    if let Some((log, notice)) = codec_fallback(
        settings,
        scm,
        plan.base_decodable.decodable,
        plan.color_decodable.0,
        outcome.negotiated_video_format,
        packed444,
    ) {
        eprintln!("{log}");
        facts.codec_fallback = Some(notice);
    }
    if facts.early_without_records {
        eprintln!("{EARLY_NO_RECORDS}");
    }
    let pen_barrel_roll = plan.info.capabilities.has(Feature::PenBarrelRoll)
        && session.outcome().host_pen_barrel_roll;
    session.input(|q| q.set_pen_barrel_roll(pen_barrel_roll));
    let controller_identity = plan.info.capabilities.has(Feature::ControllerIdentity);
    let replaces = plan.info.capabilities.has(Feature::ControllerPreparation);
    session.input(|q| {
        q.set_controller_identity(controller_identity);
        q.set_replaces_controllers(replaces);
        q.set_gyro_button(settings.gyro_button);
    });
    Ok((session, facts))
}

pub(crate) fn recent_game(plan: &LaunchPlan) -> Option<config::Recent> {
    let record = &plan.record;
    if record.unique_id.is_empty()
        || plan.audio_only.is_some()
        || !plan.listed
        || plan.app.id < 0
        || plan.app.control != nightjar_core::http::AppControl::None
    {
        return None;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    Some(config::Recent {
        host: record.unique_id.clone(),
        install_id: plan.app.uuid.clone(),
        app_id: plan.app.id as u32,
        title: plan.app.name.clone(),
        at: now,
    })
}

/// Older Rubylight hosts answered RTSP ANNOUNCE packed 4:4:4 refusals with generic
/// `400 Bad Request` while recording the packed-encoder reason in `/serverinfo`
/// `last_failure`. Treat those as packed refusals too so the client retries in 4:2:0.
pub(super) fn packed_refused_by_host_failure(
    packed444: bool,
    stage: Stage,
    code: i32,
    host_failure: Option<&str>,
) -> bool {
    packed444
        && stage == Stage::RtspHandshake
        && code == 400
        && host_failure.is_some_and(|reason| reason.to_ascii_lowercase().contains("packed"))
}

#[cfg(test)]
mod packed_refusal_tests {
    use super::*;

    #[test]
    fn recognizes_legacy_host_400_packed_failure_from_serverinfo() {
        assert!(packed_refused_by_host_failure(
            true,
            Stage::RtspHandshake,
            400,
            Some("packed 2560x2880 at 240 fps exceeds AMD encoder throughput"),
        ));
        assert!(!packed_refused_by_host_failure(
            false,
            Stage::RtspHandshake,
            400,
            Some("packed 2560x2880 at 240 fps exceeds AMD encoder throughput"),
        ));
        assert!(!packed_refused_by_host_failure(
            true,
            Stage::RtspHandshake,
            400,
            Some("encoder failed to open"),
        ));
        assert!(!packed_refused_by_host_failure(
            true,
            Stage::ControlStreamInit,
            400,
            Some("packed 2560x2880 at 240 fps exceeds AMD encoder throughput"),
        ));
    }
}
