//! Spatial sound in a stream (`nightjar_policy::spatial_sound` decides): what this device says
//! about its output, what the launch asks the PC for, and what happens when the output changes.
//!
//! Windows' spatial sound and Apple's spatial mixer place surround themselves. On Linux nothing
//! does that Nightjar could ask, so the PC's headphone surround does it.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use nightjar_core::http::native_api::audio::{Audio, HEADPHONE_SURROUND};
use nightjar_core::http::native_api::radeon::{ControlState, Value};
use nightjar_core::http::{AppRole, Feature, HostCapabilities};
use nightjar_policy::spatial_sound::{self as policy, By, Device, Pc, Plan, State, Surround};

use super::Streaming;
use super::menu_extras::audio_write;
use super::output_watch::{self, OutputWatch};
use super::pipeline::Notice;
use crate::config::Settings;
use crate::strings::en;

/// How long outputs may come and go before the system is asked: it lists several at once, and
/// moves the sound a moment later.
const SETTLES: Duration = Duration::from_millis(500);

/// What a stream started with, part of its `Facts`.
#[derive(Clone, Debug, Default)]
pub struct Start {
    on: bool,
    pc: Pc,
    device: Device,
    pub plan: Plan,
    /// The channels the stream has.
    channels: u8,
    output_device: String,
}

impl Start {
    fn asked(settings: &Settings, role: AppRole) -> bool {
        settings.spatial_sound && !settings.mute_audio && role == AppRole::Stream
    }

    /// The PC's own list of what it can has to be read before [`Start::of`]: headphone surround
    /// is in no other. `known`: it has been read, as it mostly has when a game is picked.
    pub fn needs_the_list(
        settings: &Settings,
        role: AppRole,
        capabilities: &HostCapabilities,
        known: bool,
    ) -> bool {
        !known && Self::asked(settings, role) && capabilities.has(Feature::NativeApi)
    }

    /// Asks the device and decides, before the launch. Off, and for a stream without sound of its
    /// own, nothing is asked and nothing changes.
    pub fn of(settings: &Settings, role: AppRole, capabilities: &HostCapabilities) -> Self {
        Self::asking(settings, role, capabilities, probe)
    }

    fn asking(
        settings: &Settings,
        role: AppRole,
        capabilities: &HostCapabilities,
        probe: impl FnOnce(&str) -> Device,
    ) -> Self {
        if !Self::asked(settings, role) {
            return Self::default();
        }
        let pc = Pc {
            headphone_surround: capabilities.has(Feature::HeadphoneSurround),
            layout_714: capabilities.has(Feature::Surround714),
        };
        let start = Self {
            output_device: settings.audio_output_device.clone(),
            ..Self::with(probe(&settings.audio_output_device), pc)
        };
        eprintln!("nightjar: spatial sound: {}", start.line());
        start
    }

    fn with(device: Device, pc: Pc) -> Self {
        Self {
            on: true,
            pc,
            device,
            plan: policy::plan(true, device, pc),
            ..Self::default()
        }
    }

    fn line(&self) -> String {
        let Device {
            output, renders, ..
        } = self.device;
        let who = match (self.plan.by, self.plan.channels) {
            (By::Device, Some(channels)) => format!("this device places {channels} channels"),
            (By::Pc, _) => "the PC renders for headphones".into(),
            _ if self.pc.headphone_surround => "nobody places it, as on any stream".into(),
            _ => "nobody places it, and the PC offers no headphone surround".into(),
        };
        format!("output {output:?}, places surround itself: {renders}; {who}")
    }

    /// Told once the stream's channels are settled.
    pub fn plays(mut self, channels: u8) -> Self {
        self.channels = channels;
        self
    }

    /// The stream's own output places the channels.
    pub fn on_device(&self) -> bool {
        self.plan.by == By::Device
    }

    /// Somebody places the sound, so it comes in the form that side takes.
    pub fn placed(&self) -> bool {
        self.plan.by != By::Nobody
    }
}

/// What this device says about the output named `wanted` (empty is the default one).
fn probe(wanted: &str) -> Device {
    #[cfg(windows)]
    {
        super::wasapi::probe(wanted)
    }
    #[cfg(target_vendor = "apple")]
    {
        super::coreaudio::probe(wanted)
    }
    #[cfg(target_os = "linux")]
    {
        super::pactl::probe(wanted)
    }
    #[cfg(not(any(windows, target_vendor = "apple", target_os = "linux")))]
    {
        let _ = wanted;
        Device::default()
    }
}

/// What a look at the output while the stream runs came to.
pub struct Look {
    device: Device,
    /// The output the PC's rendering now fits; the old one when the PC couldn't be told.
    followed: Device,
    /// The PC's last word, when it was asked.
    audio: Option<Audio>,
}

/// The output as it is now.
#[derive(Debug)]
pub struct Live {
    device: Device,
    followed: Device,
    watch: Option<OutputWatch>,
    /// The last `audio_devices_changed` generation looked at.
    generation: u64,
    due: Option<Instant>,
    busy: bool,
}

impl Live {
    /// Due at once: a game can take long to start, and the output may be another one by now.
    pub fn new(start: &Start, generation: u64, now: Instant) -> Self {
        Self {
            device: start.device,
            followed: start.device,
            watch: None,
            generation,
            due: start.on.then_some(now),
            busy: false,
        }
    }

    /// Has the system tell of another output for as long as this lives, with the setting on.
    pub fn watched(mut self, start: &Start, changed: impl Fn() + Send + 'static) -> Self {
        if start.on {
            self.watch = output_watch::start(&start.output_device, changed);
        }
        self
    }

    /// Whether to look now; every change of the outputs puts it off until they have settled.
    fn due(&mut self, generation: u64, now: Instant) -> bool {
        if generation != self.generation {
            self.generation = generation;
            self.due = Some(now + SETTLES);
        }
        if self.busy || self.due.is_none_or(|at| now < at) {
            return false;
        }
        self.due = None;
        true
    }

    fn looked(&mut self, look: &Look) {
        self.busy = false;
        self.device = look.device;
        self.followed = look.followed;
    }

    /// What the player reads. `placing`: the output places the channels right now. `surround`:
    /// what the PC says of its headphone surround; `None` before it answered.
    fn state(&self, start: &Start, placing: bool, surround: Option<Surround>) -> State {
        if start.on && start.channels > 2 && self.device.renders && !placing {
            // An output that was to do it and doesn't is no promise for the next stream.
            return if start.on_device() {
                State::NotHere
            } else {
                State::NextStream
            };
        }
        let surround = surround.unwrap_or(Surround::of(start.plan.by == By::Pc, None));
        policy::state(start.on, start.channels, self.device, start.pc, surround)
    }
}

/// What the player reads, in English; empty with the setting off.
fn text(state: State) -> &'static str {
    match state {
        State::Off => "",
        State::Device => en("Spatial sound: this device does it"),
        State::DeviceHeadTracking => en("Spatial sound: this device does it, with head tracking"),
        State::Pc => en("Spatial sound: your PC does it"),
        State::NotHere => en("Spatial sound: not on this output"),
        State::NextStream => en("Spatial sound: from the next stream"),
    }
}

/// The PC's headphone surround in its answer: whether it is on, where it can be switched.
fn switchable(audio: &Audio) -> Option<bool> {
    let setting = audio.settings.iter().find(|s| s.id == HEADPHONE_SURROUND)?;
    (setting.state == ControlState::Configurable)
        .then_some(setting.value == Some(Value::Bool(true)))
}

/// Has the PC's rendering fit the output `device` describes, for a stream the PC renders.
fn follow(
    by: By,
    was: Device,
    device: Device,
    read: impl FnOnce() -> Result<Audio, String>,
    write: impl FnOnce(bool) -> Result<Audio, String>,
) -> Look {
    let mut look = Look {
        device,
        followed: was,
        audio: None,
    };
    if by != By::Pc {
        look.followed = device;
        return look;
    }
    let answer = read().and_then(|audio| {
        let ends = audio.changes_end_with_stream;
        let wanted = switchable(&audio).and_then(|on| policy::follow(by, was, device, on, ends));
        look.audio = Some(audio);
        let Some(on) = wanted else { return Ok(()) };
        eprintln!(
            "nightjar: spatial sound: the output changed; the PC's headphone surround goes {}",
            if on { "on" } else { "off" }
        );
        look.audio = Some(write(on)?);
        Ok(())
    });
    match answer {
        Ok(()) => look.followed = device,
        Err(error) => {
            eprintln!("nightjar: spatial sound: the PC's headphone surround stays: {error}");
        }
    }
    look
}

impl Streaming {
    /// The player picked another output during the stream: it is the one watched and asked about
    /// from now on, and looked at once it has settled.
    pub(super) fn output_picked(&mut self, name: &str) {
        let start = &mut self.facts.spatial_sound;
        if !start.on {
            return;
        }
        start.output_device = name.to_owned();
        let shared = self.shared.clone();
        self.spatial_sound.watch = output_watch::start(name, move || {
            shared.audio_devices_changed.fetch_add(1, Ordering::AcqRel);
        });
        self.spatial_sound.due = Some(Instant::now() + SETTLES);
    }

    /// Looks at the output again after a change, on a thread; called with the notices.
    pub(super) fn poll_spatial_sound(&mut self) {
        if !self.facts.spatial_sound.on {
            return;
        }
        let generation = self.shared.audio_devices_changed.load(Ordering::Acquire);
        if self.spatial_sound.due(generation, Instant::now()) {
            self.look_at_output();
        }
    }

    /// Asks the device about its output, and the PC to follow it. Also as the stream controls
    /// open, whose line it is.
    pub(super) fn look_at_output(&mut self) {
        let start = &self.facts.spatial_sound;
        if !start.on || self.spatial_sound.busy {
            return;
        }
        let (by, was) = (start.plan.by, self.spatial_sound.followed);
        let (shared, client) = (self.shared.clone(), self.audio_client());
        let wanted = start.output_device.clone();
        self.spatial_sound.busy = true;
        if let Err(error) = std::thread::Builder::new()
            .name("spatial-sound".into())
            .spawn(move || {
                let device = probe(&wanted);
                let no_client = || "the PC can't be asked".to_owned();
                let look = follow(
                    by,
                    was,
                    device,
                    || {
                        let client = client.as_ref().ok_or_else(no_client)?;
                        client.audio().map_err(|e| e.to_string())
                    },
                    |on| {
                        let client = client.as_ref().ok_or_else(no_client)?;
                        client
                            .write_audio(&audio_write(HEADPHONE_SURROUND, on))
                            .map_err(|e| e.to_string())
                    },
                );
                shared.notify(Notice::SpatialSound(look));
            })
        {
            self.spatial_sound.busy = false;
            eprintln!("nightjar: could not look at the audio output: {error}");
        }
    }

    pub(super) fn looked_at_output(&mut self, look: Look) {
        self.spatial_sound.looked(&look);
        if let Some(audio) = look.audio {
            self.host_audio.now(audio);
        }
        self.needs_redraw = true;
    }

    /// The stream menu's line, for `tr`; empty with the setting off.
    pub fn spatial_sound_text(&self) -> &'static str {
        text(self.spatial_sound.state(
            &self.facts.spatial_sound,
            self.shared.sound_placed.load(Ordering::Acquire),
            self.host_audio.headphone_surround(),
        ))
    }

    /// This device was asked to place the sound, so the PC's headphone surround isn't offered.
    pub fn device_places_sound(&self) -> bool {
        self.facts.spatial_sound.on_device()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_policy::spatial_sound::Output;

    const RUBYLIGHT: Pc = Pc {
        headphone_surround: true,
        layout_714: true,
    };

    fn device(output: Output, renders: bool) -> Device {
        Device {
            output,
            renders,
            height: renders,
            head_tracking: false,
        }
    }

    fn answer(on: bool, state: &str) -> Audio {
        serde_json::from_value(serde_json::json!({
            "revision": 3,
            "changes_end_with_stream": true,
            "settings": [{ "id": "audio.headphone_surround", "group": "sound", "kind": "toggle",
                "state": state, "value": on }],
        }))
        .unwrap()
    }

    #[test]
    fn a_stream_without_the_setting_or_without_sound_asks_for_nothing() {
        let capabilities = HostCapabilities::UNKNOWN;
        let mut settings = Settings::default();
        assert!(!settings.spatial_sound, "off by default");
        let untouched = |settings: &Settings, role| {
            let start = Start::of(settings, role, &capabilities);
            !start.on && start.plan == Plan::default()
        };
        assert!(untouched(&settings, AppRole::Stream));
        settings.spatial_sound = true;
        assert!(untouched(&settings, AppRole::InputOnly));
        settings.mute_audio = true;
        assert!(untouched(&settings, AppRole::Stream));
    }

    #[test]
    fn a_run_of_changes_is_looked_at_once_after_it_settled() {
        let start = Start::with(device(Output::Headphones, false), RUBYLIGHT);
        let now = Instant::now();
        assert!(!Live::new(&Start::default(), 4, now).due(4, now), "off");
        let mut live = Live::new(&start, 4, now);
        assert!(live.due(4, now), "the launch took its time");
        assert!(!live.due(4, now + SETTLES * 10), "nothing changed");
        assert!(!live.due(5, now));
        assert!(!live.due(6, now + SETTLES / 2), "another one puts it off");
        assert!(!live.due(6, now + SETTLES));
        assert!(live.due(6, now + SETTLES * 2));
        assert!(!live.due(6, now + SETTLES * 3), "once");
        // A change while a look runs is looked at after it.
        live.busy = true;
        assert!(!live.due(7, now + SETTLES * 4));
        assert!(!live.due(7, now + SETTLES * 6));
        live.busy = false;
        assert!(live.due(7, now + SETTLES * 6));
    }

    #[test]
    fn headphones_pulled_out_switch_the_pcs_rendering_off() {
        let look = follow(
            By::Pc,
            device(Output::Headphones, false),
            device(Output::Speakers, false),
            || Ok(answer(true, "configurable")),
            |on| {
                assert!(!on);
                Ok(answer(on, "configurable"))
            },
        );
        assert_eq!(look.followed.output, Output::Speakers);
        assert_eq!(look.audio.as_ref().and_then(switchable), Some(false));
    }

    /// Rubylight up to 8.0.2: whatever is written last starts the game's next stream.
    #[test]
    fn a_pc_that_keeps_live_changes_is_read_but_never_written_to() {
        let headphones = device(Output::Headphones, false);
        for now in [
            device(Output::Speakers, false),
            device(Output::Headphones, true),
        ] {
            let older = Audio {
                changes_end_with_stream: false,
                hires_status: None,
                ..answer(true, "configurable")
            };
            let look = follow(
                By::Pc,
                headphones,
                now,
                || Ok(older),
                |_| panic!("its setting stays"),
            );
            assert_eq!(look.followed, now);
            assert_eq!(look.audio.as_ref().and_then(switchable), Some(true));
        }
    }

    #[test]
    fn a_pc_that_refuses_or_is_silent_is_asked_again_after_the_next_change() {
        let speakers = device(Output::Speakers, false);
        let silent = follow(
            By::Pc,
            device(Output::Headphones, false),
            speakers,
            || Err("timed out".into()),
            |_| panic!("nothing is written unread"),
        );
        assert_eq!(silent.followed.output, Output::Headphones);
        assert!(silent.audio.is_none());
        let refused = follow(
            By::Pc,
            device(Output::Headphones, false),
            speakers,
            || Ok(answer(true, "configurable")),
            |_| Err("refused".into()),
        );
        assert_eq!(refused.followed.output, Output::Headphones);
        assert_eq!(refused.audio.as_ref().and_then(switchable), Some(true));
        let locked = follow(
            By::Pc,
            device(Output::Headphones, false),
            speakers,
            || Ok(answer(true, "read_only")),
            |_| panic!("the PC doesn't let it be switched"),
        );
        assert_eq!(locked.followed.output, Output::Speakers);
    }

    #[test]
    fn the_pc_is_never_asked_for_a_stream_it_does_not_render() {
        for by in [By::Nobody, By::Device] {
            let look = follow(
                by,
                device(Output::Headphones, false),
                device(Output::Speakers, false),
                || panic!("not asked"),
                |_| panic!("not written"),
            );
            assert_eq!(look.followed.output, Output::Speakers);
        }
    }

    #[test]
    fn the_menu_says_what_the_output_does_not_what_was_planned() {
        let now = Instant::now();
        let can = device(Output::Headphones, true);
        let start = Start::with(can, RUBYLIGHT).plays(12);
        assert_eq!(start.plan.channels, Some(12));
        let live = Live::new(&start, 0, now);
        assert_eq!(live.state(&start, true, None), State::Device);
        assert_eq!(live.state(&start, false, None), State::NotHere);
        // The player's own 7.1, started on speakers; headphones came later.
        let own = Start::with(device(Output::Speakers, false), RUBYLIGHT).plays(8);
        let mut live = Live::new(&own, 0, now);
        assert_eq!(live.state(&own, false, None), State::NotHere);
        live.device = can;
        assert_eq!(live.state(&own, false, None), State::NextStream);
        // The PC renders: so it was asked, until it says otherwise.
        let pc = Start::with(device(Output::Unknown, false), RUBYLIGHT).plays(2);
        let live = Live::new(&pc, 0, now);
        assert_eq!(live.state(&pc, false, None), State::Pc);
        assert_eq!(live.state(&pc, false, Some(Surround::Active)), State::Pc);
        assert_eq!(
            live.state(&pc, false, Some(Surround::Later)),
            State::NextStream
        );
        let off = Start::default().plays(2);
        assert_eq!(Live::new(&off, 0, now).state(&off, false, None), State::Off);
    }

    #[test]
    fn every_state_but_off_says_something() {
        for state in State::ALL {
            assert_eq!(text(state).is_empty(), state == State::Off);
        }
    }

    #[test]
    fn headphones_the_device_places_for_end_the_pcs_rendering() {
        let look = follow(
            By::Pc,
            device(Output::Headphones, false),
            device(Output::Headphones, true),
            || Ok(answer(true, "configurable")),
            |on| Ok(answer(on, "configurable")),
        );
        assert_eq!(look.audio.as_ref().and_then(switchable), Some(false));
    }

    #[test]
    fn the_pcs_list_is_read_first_where_it_matters() {
        let native = HostCapabilities::from_server_info_xml(include_str!(
            "../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml"
        ))
        .unwrap();
        let settings = Settings {
            spatial_sound: true,
            ..Settings::default()
        };
        let needs = |settings: &Settings, role, capabilities, known| {
            Start::needs_the_list(settings, role, capabilities, known)
        };
        assert!(needs(&settings, AppRole::Stream, &native, false));
        assert!(!needs(&settings, AppRole::Stream, &native, true));
        assert!(!needs(&settings, AppRole::InputOnly, &native, false));
        let unknown = HostCapabilities::UNKNOWN;
        assert!(!needs(&settings, AppRole::Stream, &unknown, false));
        assert!(!needs(
            &Settings::default(),
            AppRole::Stream,
            &native,
            false
        ));
    }

    #[test]
    fn the_launch_uses_the_headphone_mixer_even_with_the_microphone_on() {
        let capabilities = |features: &str| {
            let native = format!(
                r#"{{"api_version":1,"host":{{"name":"RL","version":"8.1.0","unique_id":"rl"}},"features":[{features}],"permissions":{{"list":true,"view":true,"launch":true,"host_control":false}}}}"#
            );
            HostCapabilities::from_server_info_xml(include_str!(
                "../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml"
            ))
            .unwrap()
            .with_native(&serde_json::from_str(&native).unwrap())
        };
        let settings = Settings {
            spatial_sound: true,
            microphone: true,
            audio_output_device: "Buds".into(),
            ..Settings::default()
        };
        let ios = |wanted: &str| {
            assert_eq!(wanted, "Buds");
            device(Output::Headphones, true)
        };
        let start = |settings: &Settings, features| {
            Start::asking(settings, AppRole::Stream, &capabilities(features), ios)
        };
        let surround = r#""audio.headphone_surround""#;
        let pc = start(&settings, surround);
        assert_eq!(pc.plan.by, By::Device);
        let alone = start(&settings, "");
        assert_eq!(alone.plan.by, By::Device);
        let silent = Settings {
            microphone: false,
            ..settings
        };
        assert_eq!(start(&silent, surround).plan.by, By::Device);
    }
}
