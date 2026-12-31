//! Stream Doctor 2.0 on the desktop, for one stream: reads the host's doctor
//! (`GET /stream/doctor`) on a worker thread about once a second, only while the doctor's card is
//! open and only from a host that offers `stream.doctor_v2`, and keeps the last answer; tells the
//! Control Center's first page what that host says is wrong right now, from the same reads every
//! few seconds while the page is open (`nightjar_policy::stream_problems`), and runs the PC's
//! remedies for the picture's colours from there and from the card; puts what
//! the stream knows of itself and this device into `nightjar_policy::doctor_v2::diagnose`; and
//! runs the remedy the player picks on the card: the host's bitrate step-down and its undo, the
//! classic bitrate trial elsewhere (`Streaming::health_trial`), or a resolution step-down through
//! the stream size's own mode change, whose undo lasts this stream only (a reconnect starts a new
//! [`DoctorV2`]). A refused step shows the PC's own words and changes nothing. No saved setting
//! changes here, and the upscaler the doctor names is advice for the next stream: nothing
//! switches the renderer.

use nightjar_policy::doctor_v2::{
    self as policy, Abilities, ActiveUpscaler, DeviceFacts, Diagnosis, Platform, Remedy,
    StreamFacts,
};
use nightjar_policy::stream_problems::{self, Colour, Page, Press, Uses};
use rubylight_native_api::doctor::{DoctorAction, DoctorSnapshot, RemedyId};

use super::*;

mod state;

pub use state::{DoctorV2, POLL_EVERY, PROBLEMS_EVERY, Pick, Poll, Step};

/// What a worker brings back.
pub enum Answer {
    /// A read of `GET /stream/doctor`; the error is for the log.
    Snapshot(Result<DoctorSnapshot, String>),
    /// The host's answer to its remedy apply or undo; the error is the PC's own words.
    Applied {
        remedy: RemedyId,
        undo: bool,
        result: Result<DoctorSnapshot, String>,
    },
}

/// Whether VRR is actually active for Stream Doctor overlay warnings: requires the launch plan's
/// effective VRR flag, no runtime VRR fallback, and fullscreen/Gamescope/KMS presentation.
pub(crate) fn doctor_vrr_active(
    plan_vrr: bool,
    fell_back: bool,
    window_mode: config::WindowMode,
    gamescope: bool,
    kms: bool,
) -> bool {
    plan_vrr && !fell_back && (window_mode != config::WindowMode::Windowed || gamescope || kms)
}

/// The platform this build runs on.
pub fn platform() -> Platform {
    if cfg!(target_os = "macos") {
        Platform::MacOs
    } else if cfg!(any(target_os = "ios", target_os = "tvos")) {
        Platform::Ios
    } else if cfg!(target_os = "linux") {
        Platform::Linux
    } else {
        Platform::Windows
    }
}

/// The upscaler a setting runs, as the doctor judges it. MetalFX runs only on macOS.
pub fn active_upscaler(upscaling: config::Upscaling, macos: bool) -> ActiveUpscaler {
    match upscaling {
        config::Upscaling::Bilinear => ActiveUpscaler::Off,
        config::Upscaling::Fsr1 => ActiveUpscaler::Fsr1,
        config::Upscaling::Sgsr1 => ActiveUpscaler::Sgsr1,
        config::Upscaling::Ai => ActiveUpscaler::Vendor,
        config::Upscaling::MetalFx if macos => ActiveUpscaler::MetalFx,
        config::Upscaling::MetalFx => ActiveUpscaler::Off,
    }
}

/// Why this device plays none of the stream's sound: no output, or the player turned it off here.
pub(crate) fn sound_problem(no_output: bool, muted: bool, volume: f32) -> Option<&'static str> {
    if no_output {
        Some(tr(pipeline::NO_OUTPUT))
    } else if muted || volume <= 0.0 {
        Some(tr(
            "The stream’s sound is turned off on this device. Turn it back on under Audio.",
        ))
    } else {
        None
    }
}

/// The notice that Controllers is Off here while `connected` controllers wait, where the stream
/// could take them: a view-only monitor sends none whatever the setting.
pub(crate) fn controllers_off(
    settings: &config::Settings,
    from: &crate::app_types::ControllersFrom,
    role: AppRole,
    connected: usize,
) -> Option<String> {
    (role != AppRole::RemoteMonitor)
        .then(|| crate::app_types::controllers_notice(settings, from, connected))
        .flatten()
}

/// The text of an error the PC answered: its own plain words when it gave them.
fn plain(error: &HttpError) -> String {
    match error {
        HttpError::Api { error, .. } => error.message.clone(),
        other => other.to_string(),
    }
}

/// What the card shows for one frame (`doctor_card::View`).
pub struct Look {
    pub diagnosis: Diagnosis,
    pub host: Option<DoctorSnapshot>,
    pub owner: bool,
    pub upscaler: ActiveUpscaler,
    pub busy: bool,
    pub undo_bitrate: bool,
    pub undo_wifi_keepawake: bool,
    pub undo_resolution: bool,
    pub replaced: bool,
    pub technical: String,
    pub extra_advice: Vec<String>,
    /// What the PC says about the picture's colours, each with its button.
    pub colour: Vec<Colour>,
}

impl Streaming {
    /// Start or undo the path-specific trial before requesting a resume.
    pub fn change_packets(&self) -> bool {
        self.session.change_packets()
    }

    /// The host offers its doctor for this stream.
    fn doctor_offered(&self) -> bool {
        self.facts.role != AppRole::InputOnly
            && self.plan.info.capabilities.has(Feature::StreamDoctorV2)
    }

    /// Reads the host's doctor on a worker, if the last read is `every` ago.
    fn read_doctor(&mut self, every: Duration, offered: bool) {
        let shared = &self.shared;
        let read = || {
            let Some(client) = lock(&shared.host_client).clone() else {
                shared.notify(Notice::Doctor(Answer::Snapshot(
                    Err("not connected".into()),
                )));
                return;
            };
            let shared = shared.clone();
            std::thread::spawn(move || {
                let result = client.stream_doctor().map_err(|e| e.to_string());
                shared.notify(Notice::Doctor(Answer::Snapshot(result)));
            });
        };
        self.doctor_v2
            .poll
            .read_every(every, offered, Instant::now(), read);
    }

    /// What this device itself knows keeps sound or a controller from working, for the same place
    /// as [`Self::pc_problems`]. The toasts for these are hidden by default.
    pub fn problems_here(&self, pads: &Gamepads) -> Vec<String> {
        let no_output = self
            .shared
            .counters
            .audio_no_output
            .load(std::sync::atomic::Ordering::Relaxed);
        let sound = self
            .local_audio_available()
            .then(|| sound_problem(no_output, self.stream_muted(), self.stream_volume()))
            .flatten();
        let off = self.controllers_off_here(pads);
        let refused = self
            .sends_controllers()
            .then(|| pads.refused_text())
            .flatten();
        [sound.map(str::to_owned), off, refused]
            .into_iter()
            .flatten()
            .collect()
    }

    /// Why the controllers connected here do nothing, while [`Self::turn_on_controllers`] helps.
    pub fn controllers_off_here(&self, pads: &Gamepads) -> Option<String> {
        controllers_off(
            &self.settings,
            &self.plan.controllers_from,
            self.facts.role,
            pads.connected_count(),
        )
    }

    /// Sends the controllers connected here from now on, though Controllers is Off: the PC takes
    /// one that arrives during a stream. It lasts for this stream and its reconnects; the setting
    /// stays. Vibration through a controller's own speaker or haptics is agreed at a stream's
    /// start, so it joins with the next one.
    pub fn turn_on_controllers(&mut self, pads: &mut Gamepads) {
        if self.audio_only()
            || self.settings.controllers
            || self.facts.role == AppRole::RemoteMonitor
        {
            return;
        }
        eprintln!("nightjar: controllers turned on for this stream");
        self.settings.controllers = true;
        self.plan.settings.controllers = true;
        // As at a stream's start.
        pads.set_layers(self.plan.controller_layers());
        pads.configure(&self.settings);
        pads.prepare_audio(self.controller_audio_available());
        pads.set_limit(self.facts.controller_limit);
        pads.prepare_sc26_announce();
        self.session.input(|q| pads.announce_all(q));
        self.needs_redraw = true;
    }

    /// What the PC says is wrong with this stream right now, of the parts this device uses. Call
    /// it only while the page that shows it is drawn: it reads the PC every [`PROBLEMS_EVERY`].
    pub fn pc_problems(&mut self, pads: &Gamepads) -> Page {
        let offered =
            !self.audio_only() && self.plan.info.capabilities.has(Feature::StreamDoctorV2);
        self.read_doctor(PROBLEMS_EVERY, offered);
        if !offered {
            return Page::default();
        }
        let role = self.facts.role;
        let uses = Uses {
            picture: role != AppRole::InputOnly,
            sound: self.local_audio_available(),
            input: role != AppRole::RemoteMonitor,
            controller: self.sends_controllers()
                && (pads.connected_count() > 0 || self.onscreen_pad_shown(pads)),
        };
        self.doctor_v2.problems(uses, Instant::now())
    }

    /// The card for this frame, with the window's size in pixels: reads the host's doctor when
    /// a read is due. Call it only while the card is drawn, so a closed card asks nothing.
    pub fn doctor_look(&mut self, screen: (u32, u32)) -> Look {
        let offered = self.doctor_offered();
        self.read_doctor(POLL_EVERY, offered);
        let report = self
            .doctor
            .report(self.started.elapsed().as_millis() as u64);
        let trial = self.trial_offer(&report);
        let busy = self.bitrate_busy || self.doctor_v2.applying;
        let resize = self.facts.reconfigure && self.quality_policy.is_none();
        let stream_kbps = self.facts.bitrate_kbps.max(0) as u32;
        let can =
            self.doctor_v2
                .abilities(trial, self.automatic_bitrate(), busy, stream_kbps, resize);
        let format = self.facts.format;
        let hdr = present::hdr_negotiated(self.settings.hdr, format);
        let packed = *lock(&self.shared.packed_from_memory);
        let stream = StreamFacts {
            width: self.facts.width.max(0) as u32,
            height: self.facts.height.max(0) as u32,
            fps: self.facts.fps.max(0) as u32,
            hdr,
            ten_bit: !hdr && format & VIDEO_FORMAT_MASK_10BIT != 0,
            pyrowave: format & VIDEO_FORMAT_MASK_PYROWAVE != 0,
            packed_from_memory: packed.is_some(),
            screen_width: screen.0,
            screen_height: screen.1,
        };
        // MetalFX is offered where its probe passed and nothing but the stream's size held it back.
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        let metalfx = metalfx_supported()
            && !self.upscale_failed
            && self
                .metalfx_blocked
                .is_none_or(|why| why == "no upscale needed");
        #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
        let metalfx = false;
        let bytes = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        let device = DeviceFacts {
            platform: platform(),
            constrained: crate::handheld::gamescope()
                || cfg!(any(target_os = "ios", target_os = "tvos")),
            metalfx,
            upscaler: active_upscaler(
                self.settings.upscaling,
                cfg!(any(
                    target_os = "macos",
                    target_os = "ios",
                    target_os = "tvos"
                )),
            ),
            receive_buffer: self
                .doctor
                .receive_buffer
                .map(|b| (bytes(b.granted), bytes(b.asked))),
            wireless: self.facts.wireless,
            wifi_keepawake_active: self.facts.wifi_keepawake_active
                || self.doctor_v2.host_keepawake_trial().is_some(),
        };
        let vrr_active = doctor_vrr_active(
            self.plan.vrr,
            self.vrr.fell_back,
            self.settings.window_mode,
            crate::handheld::gamescope(),
            crate::kms::active(),
        );
        let steamos_vrr_hint = self.doctor_v2.cached_vrr_overlay_warning(
            vrr_active,
            Instant::now(),
            steamos_vrr::overlay_warning::live_vrr_overlay_warning,
        );
        let host = self.doctor_v2.snapshot.as_ref().filter(|_| offered);
        let still_ms = self
            .last_arrival
            .map(|(_, at)| session::now_us().saturating_sub(at) / 1000);
        let mut diagnosis = policy::frozen(still_ms)
            .unwrap_or_else(|| policy::diagnose(&report, host, &stream, &device, &can));
        self.session
            .packet_diagnosis(&mut diagnosis, &report, device.wireless);
        let mut technical = doctor::report_text(&report);
        let wlan_hint = self.doctor.wlan_streaming_hint();
        let hints = [
            doctor::packed_hint(&report, packed),
            self.doctor.receive_buffer_hint(),
            steamos_vrr_hint.clone(),
        ];
        for hint in hints.into_iter().flatten() {
            technical.push_str("\n\n");
            technical.push_str(&hint);
        }
        let extra_advice: Vec<String> = [wlan_hint, steamos_vrr_hint]
            .into_iter()
            .flatten()
            .collect();
        Look {
            diagnosis,
            // A guest only while the PC knows the stream and names another device its owner.
            owner: host.is_none_or(|host| !host.session_active || host.caller_is_owner),
            host: host.cloned(),
            upscaler: device.upscaler,
            busy,
            undo_bitrate: self.doctor_v2.host_trial().is_some() || trial == TrialOffer::Undo,
            undo_wifi_keepawake: self.doctor_v2.host_keepawake_trial().is_some(),
            undo_resolution: self.doctor_v2.resize_undo(self.quality_ceiling).is_some(),
            replaced: self.doctor_v2.replaced(),
            technical,
            extra_advice,
            colour: host.map(stream_problems::colour).unwrap_or_default(),
        }
    }

    /// Runs what the player picked on the card or beside a problem on the first page, if it still
    /// applies.
    pub fn doctor_pick(&mut self, pick: Pick) {
        let report = self
            .doctor
            .report(self.started.elapsed().as_millis() as u64);
        let trial = self.trial_offer(&report);
        let Some(step) = self.doctor_v2.step(pick, self.quality_ceiling, trial) else {
            return;
        };
        match step {
            Step::HostApply(remedy) => self.doctor_host(DoctorAction::Apply, remedy, None),
            Step::HostUndo(remedy, id) => self.doctor_host(DoctorAction::Undo, remedy, Some(id)),
            Step::Trial(offer) => self.health_trial(offer),
            Step::Mode(request) => {
                // As the stream size's own Apply, which automatic quality holds.
                if self.quality_policy.is_some() {
                    return;
                }
                let before = self.quality_ceiling;
                if !self.set_mode(request) {
                    return;
                }
                if pick == Pick::UndoResolution {
                    self.doctor_v2.resize_undone();
                } else {
                    self.doctor_v2.resized(before, request);
                }
            }
        }
    }

    /// A host remedy apply or undo, on a worker: the host's answer comes back as a notice.
    fn doctor_host(&mut self, action: DoctorAction, remedy: RemedyId, trial_id: Option<String>) {
        if self.doctor_v2.applying || (remedy == RemedyId::BitrateStepdown && self.bitrate_busy) {
            return;
        }
        let Some(client) = lock(&self.shared.host_client).clone() else {
            return;
        };
        let shared = self.shared.clone();
        let undo = action == DoctorAction::Undo;
        self.doctor_v2.applying = true;
        if remedy == RemedyId::BitrateStepdown {
            self.bitrate_busy = true;
        }
        std::thread::spawn(move || {
            let result = client
                .stream_doctor_apply(action, remedy, trial_id)
                .map_err(|e| plain(&e));
            shared.notify(Notice::Doctor(Answer::Applied {
                remedy,
                undo,
                result,
            }));
        });
    }

    /// A worker's answer: a read is kept; a step that went through moves the stream's bitrate
    /// or Wi-Fi keep-awake state to the PC's, and one refused leaves it as it was, with the PC's
    /// words as a toast. The PC's answer to a step shows at once, before the next read, and a read
    /// that was on its way meanwhile is dropped: it may say how things were before.
    pub(super) fn doctor_answer(&mut self, answer: Answer) {
        match answer {
            Answer::Snapshot(Ok(snapshot)) => {
                self.doctor_v2.read_error = None;
                if self.doctor_v2.poll.answered() {
                    self.doctor_v2.hear(snapshot, Instant::now());
                }
            }
            Answer::Snapshot(Err(error)) => {
                self.doctor_v2.poll.answered();
                if self.doctor_v2.read_error.as_ref() != Some(&error) {
                    eprintln!("nightjar: stream doctor: the PC's doctor did not answer: {error}");
                }
                self.doctor_v2.read_error = Some(error);
            }
            Answer::Applied {
                remedy,
                undo,
                result,
            } => {
                self.doctor_v2.applying = false;
                if remedy == RemedyId::BitrateStepdown {
                    self.bitrate_busy = false;
                }
                if result.is_ok() {
                    self.doctor_v2.poll.overtaken();
                }
                match result {
                    Ok(snapshot) => match remedy {
                        RemedyId::BitrateStepdown => {
                            let kbps = if undo {
                                snapshot.encoder.as_ref().map_or(0, |e| e.live_bitrate_kbps)
                            } else {
                                let trials = &snapshot.active_trials;
                                let trial = trials
                                    .iter()
                                    .find(|t| t.remedy == RemedyId::BitrateStepdown);
                                trial.map_or(0, |t| t.applied_value)
                            };
                            self.doctor_v2.hear(snapshot, Instant::now());
                            if kbps > 0 {
                                self.facts.bitrate_kbps = i32::try_from(kbps).unwrap_or(i32::MAX);
                                super::adaptation::show_doctors_bitrate(
                                    &mut self.bitrate_kbps,
                                    self.bitrate_again,
                                    self.adaptive_bitrate,
                                    kbps,
                                );
                                let now = self.started.elapsed().as_millis() as u64;
                                if let Some(rates) = &mut self.rate_change {
                                    rates.bitrate_set(kbps, now);
                                }
                                let mbps = doctor::number(f64::from(kbps) / 1000.0, 1);
                                self.show_toast(trf("PC applied {} Mbps", &[&mbps]));
                            }
                        }
                        RemedyId::WifiKeepAwake => {
                            self.session.set_wifi_keepawake_uplink(!undo);
                            self.doctor_v2.hear(snapshot, Instant::now());
                            self.show_toast(if undo {
                                tr("Keep Wi-Fi awake turned off").to_owned()
                            } else {
                                tr("Keep Wi-Fi awake turned on for this stream").to_owned()
                            });
                        }
                        // The line at the problem says what is in force now.
                        RemedyId::Hdr10Picture
                        | RemedyId::HdrDisplay
                        | RemedyId::XinputPad
                        | RemedyId::Unknown => {
                            self.doctor_v2.hear(snapshot, Instant::now());
                            self.needs_redraw = true;
                        }
                    },
                    Err(message) => {
                        eprintln!(
                            "nightjar: stream doctor: the PC refused the {}: {message}",
                            if undo { "undo" } else { "remedy" }
                        );
                        self.show_toast(message);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
