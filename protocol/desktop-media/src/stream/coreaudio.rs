//! Stereo to the default output on macOS, iOS and tvOS through an output AudioUnit. SDL plays
//! through an AudioQueue, which keeps 25 ms of filled buffers ahead of the device. Here the
//! device's own callback takes its period straight from the playout's queue, and nothing waits
//! but what the network needs. Other rates and a chosen output stay on SDL, and so does everything
//! when this output does not open or stops asking (`direct_output`
//! in `pipeline/audio.rs`).
//!
//! Spatial sound's 7.1 and 7.1.4 play here too, through the system's own spatial mixer in front of
//! the output ([`Output::open_placed`]): it renders for headphones, or folds the channels down for
//! the speakers the output turned into. Any other surround is SDL's. The height channels follow
//! Moonlight V+ PC's `app/streaming/audio/renderers/coreaudiospatial.cpp`
//! (<https://github.com/qiin2333/moonlight-qt>, pull request 351, commit 5e602f6e) by sirius128,
//! qiin2333 and contributors, GPL-3.0, since 2026-12-31.
//!
//! On macOS the unit follows the default output by itself. On iOS and tvOS the audio session owns
//! the route, and the caller opens a new output when it changes.

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use nightjar_core::session::now_us;
use nightjar_policy::spatial_sound::{Device as Answer, Output as Kind};

use super::pipeline::lock;
use super::pull_queue::{Queue, fill};

pub const CHANNELS: usize = 2;
/// 7.1 in the stream's order, FL FR FC LFE BL BR SL SR.
const SURROUND_71: usize = 8;
/// 7.1.4: the same and TFL TFR TBL TBR above.
const SURROUND_714: usize = 12;
/// The stream's channel behind each of the mixer's, which has the sides before the back
/// (`kAudioChannelLayoutTag_Atmos_7_1_4`: L R C LFE Ls Rs Rls Rrs Vhl Vhr Ltr Rtr; the first
/// eight are `kAudioChannelLayoutTag_MPEG_7_1_C`'s).
const PLACED_ORDER: [usize; SURROUND_714] = [0, 1, 2, 3, 6, 7, 4, 5, 8, 9, 10, 11];
pub const RATE: u32 = 48_000;
/// What the device should take at once: 5 ms, the period the audio session asks for on iOS.
const PERIOD_FRAMES: u32 = 240;
/// The most the system may ask for at once (iOS does, with the screen locked).
const MOST_FRAMES: u32 = 4096;

type OSStatus = i32;
type AudioComponent = *mut c_void;
type AudioUnit = *mut c_void;

/// Apple's four-character codes.
const fn code(text: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*text)
}

const TYPE_OUTPUT: u32 = code(b"auou");
#[cfg(target_os = "macos")]
const SUBTYPE_OUTPUT: u32 = code(b"def ");
#[cfg(not(target_os = "macos"))]
const SUBTYPE_OUTPUT: u32 = code(b"rioc");
const TYPE_MIXER: u32 = code(b"aumx");
const SUBTYPE_SPATIAL_MIXER: u32 = code(b"3dem");
const MANUFACTURER_APPLE: u32 = code(b"appl");
const FORMAT_LINEAR_PCM: u32 = code(b"lpcm");
/// `kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked`.
const FLOAT_PACKED: u32 = 1 | 8;

/// `kAudioFormatFlagIsNonInterleaved`: one buffer per channel.
const FLOAT_APART: u32 = FLOAT_PACKED | 32;
/// `kAudioChannelLayoutTag_Stereo`, `_MPEG_7_1_C` and `_Atmos_7_1_4`.
const LAYOUT_STEREO: u32 = (101 << 16) | 2;
const LAYOUT_7_1: u32 = (128 << 16) | 8;
const LAYOUT_7_1_4: u32 = (192 << 16) | 12;

const PROPERTY_MAKE_CONNECTION: u32 = 1;
const PROPERTY_STREAM_FORMAT: u32 = 8;
const PROPERTY_LATENCY: u32 = 12;
const PROPERTY_MAXIMUM_FRAMES_PER_SLICE: u32 = 14;
const PROPERTY_CHANNEL_LAYOUT: u32 = 19;
const PROPERTY_SET_RENDER_CALLBACK: u32 = 23;
/// `kAudioUnitProperty_SpatializationAlgorithm`, here `kSpatializationAlgorithm_UseOutputType`.
const PROPERTY_SPATIALIZATION: u32 = 3000;
const USE_OUTPUT_TYPE: u32 = 7;
/// `kAudioUnitProperty_SpatialMixerSourceMode`, here `kSpatialMixerSourceMode_AmbienceBed`: the
/// channels stand around the listener.
const PROPERTY_SOURCE_MODE: u32 = 3005;
const AMBIENCE_BED: u32 = 3;
/// `kAudioUnitProperty_SpatialMixerOutputType`.
const PROPERTY_OUTPUT_TYPE: u32 = 3100;
/// `kAudioDevicePropertyBufferFrameSize`, which an output unit passes on to its device.
#[cfg(target_os = "macos")]
const PROPERTY_BUFFER_FRAME_SIZE: u32 = code(b"fsiz");
const SCOPE_GLOBAL: u32 = 0;
const SCOPE_INPUT: u32 = 1;
const SCOPE_OUTPUT: u32 = 2;

#[repr(C)]
struct AudioComponentDescription {
    component_type: u32,
    component_sub_type: u32,
    component_manufacturer: u32,
    component_flags: u32,
    component_flags_mask: u32,
}

#[repr(C)]
struct AudioStreamBasicDescription {
    sample_rate: f64,
    format_id: u32,
    format_flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels_per_frame: u32,
    bits_per_channel: u32,
    reserved: u32,
}

/// `AudioChannelLayout` with a tag and no descriptions; Apple's own type has room for one.
#[repr(C)]
struct AudioChannelLayout {
    tag: u32,
    bitmap: u32,
    number_descriptions: u32,
    description: [u32; 5],
}

#[repr(C)]
struct AudioUnitConnection {
    source: AudioUnit,
    source_output: u32,
    destination_input: u32,
}

#[repr(C)]
struct AudioBuffer {
    number_channels: u32,
    data_byte_size: u32,
    data: *mut c_void,
}

/// `AudioBufferList` with the one buffer an interleaved format has; one per channel follows it
/// where the channels are apart.
#[repr(C)]
struct AudioBufferList {
    number_buffers: u32,
    buffers: [AudioBuffer; 1],
}

type AURenderCallback = unsafe extern "C" fn(
    refcon: *mut c_void,
    flags: *mut u32,
    time_stamp: *const c_void,
    bus: u32,
    frames: u32,
    data: *mut AudioBufferList,
) -> OSStatus;

#[repr(C)]
struct AURenderCallbackStruct {
    input_proc: AURenderCallback,
    input_proc_ref_con: *mut c_void,
}

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioComponentFindNext(
        component: AudioComponent,
        description: *const AudioComponentDescription,
    ) -> AudioComponent;
    fn AudioComponentInstanceNew(component: AudioComponent, unit: *mut AudioUnit) -> OSStatus;
    fn AudioComponentInstanceDispose(unit: AudioUnit) -> OSStatus;
    fn AudioUnitInitialize(unit: AudioUnit) -> OSStatus;
    fn AudioUnitUninitialize(unit: AudioUnit) -> OSStatus;
    fn AudioUnitSetProperty(
        unit: AudioUnit,
        property: u32,
        scope: u32,
        element: u32,
        data: *const c_void,
        size: u32,
    ) -> OSStatus;
    fn AudioUnitGetProperty(
        unit: AudioUnit,
        property: u32,
        scope: u32,
        element: u32,
        data: *mut c_void,
        size: *mut u32,
    ) -> OSStatus;
    fn AudioOutputUnitStart(unit: AudioUnit) -> OSStatus;
    fn AudioOutputUnitStop(unit: AudioUnit) -> OSStatus;
}

unsafe extern "C" {
    fn nj_audio_unit_copy_workgroup(audio_unit: *mut c_void) -> *mut c_void;
    fn nj_audio_workgroup_release(wg: *mut c_void);
    fn nj_audio_workgroup_join(wg: *mut c_void) -> *mut c_void;
    fn nj_audio_workgroup_leave(join: *mut c_void);
}

/// Owned `+1` retained CoreAudio `os_workgroup_t` queried from an initialized output `AudioUnit`.
struct Workgroup(*mut c_void);

// SAFETY: `os_workgroup_t` is thread-safe to retain, pass across threads, join from any thread,
// and release from any thread.
unsafe impl Send for Workgroup {}
// SAFETY: as above.
unsafe impl Sync for Workgroup {}

impl Workgroup {
    fn from_unit(unit: &Unit) -> Option<Self> {
        // SAFETY: `unit.0` is an initialized output AudioUnit; bridge returns a +1 retained
        // `os_workgroup_t` or null.
        let raw = unsafe { nj_audio_unit_copy_workgroup(unit.0) };
        (!raw.is_null()).then_some(Self(raw))
    }

    fn as_ptr(&self) -> *mut c_void {
        self.0
    }
}

impl Drop for Workgroup {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: releases the +1 reference returned by `nj_audio_unit_copy_workgroup`.
            unsafe { nj_audio_workgroup_release(self.0) };
            self.0 = std::ptr::null_mut();
        }
    }
}

/// Thread-local active membership in a CoreAudio `os_workgroup_t`. Leaving always runs on the
/// exact thread that joined (on output switch, fallback to SDL, or thread exit).
struct JoinedWorkgroup {
    group_ptr: usize,
    join_token: *mut c_void,
}

impl Drop for JoinedWorkgroup {
    fn drop(&mut self) {
        if !self.join_token.is_null() {
            // SAFETY: `JoinedWorkgroup` lives in `thread_local!`, so `Drop` always executes on
            // the exact thread that called `nj_audio_workgroup_join`.
            unsafe { nj_audio_workgroup_leave(self.join_token) };
            self.join_token = std::ptr::null_mut();
        }
    }
}

thread_local! {
    static AUDIO_WORKGROUP_JOINED: RefCell<Option<JoinedWorkgroup>> = const { RefCell::new(None) };
}

/// Leaves any CoreAudio real-time workgroup the calling thread previously joined.
pub fn leave_current_thread_workgroup() {
    let _ = AUDIO_WORKGROUP_JOINED.try_with(|slot| {
        slot.borrow_mut().take();
    });
}

/// What the render callback reaches.
struct Render {
    channels: usize,
    queue: Mutex<Queue>,
    /// Samples per channel the device took last; 0 before the first time.
    period: AtomicUsize,
    /// When it took them.
    asked_us: AtomicU64,
    /// Interleaved samples on their way to a buffer per channel; empty for stereo.
    mixed: Mutex<Vec<f32>>,
}

impl Render {
    fn new(channels: usize) -> Self {
        Self {
            channels,
            queue: Mutex::new(Queue::new(channels)),
            period: AtomicUsize::new(0),
            asked_us: AtomicU64::new(now_us()),
            mixed: Mutex::new(if channels == CHANNELS {
                Vec::new()
            } else {
                vec![0.0; MOST_FRAMES as usize * channels]
            }),
        }
    }

    /// Fills `out` (interleaved) and learns the device's period from it.
    fn take(&self, out: &mut [f32]) {
        let mut queue = lock(&self.queue);
        let frames = out.len() / queue.channels;
        if self.period.swap(frames, Ordering::Relaxed) != frames
            && let Some(playout) = &queue.playout
        {
            lock(playout).set_device_frames(frames);
        }
        fill(&mut queue, out);
        self.asked_us.store(now_us(), Ordering::Relaxed);
    }
}

/// What the sound comes out of, as far as the system says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Route {
    Headphones,
    /// Bluetooth and USB carry headphones and speakers alike. The player switched spatial sound
    /// on, so they count as headphones.
    Either,
    BuiltInSpeakers,
    OtherSpeakers,
    #[cfg(any(target_os = "ios", test))]
    HandsFree,
}

/// The kind of output the sound comes out of now, as a name for `SoundMemory`.
pub(super) fn output_kind() -> &'static str {
    match Route::now() {
        Route::Headphones => "headphones",
        Route::Either => "bluetooth or usb",
        Route::BuiltInSpeakers => "built-in speakers",
        Route::OtherSpeakers => "other speakers",
        #[cfg(any(target_os = "ios", test))]
        Route::HandsFree => "bluetooth hands-free",
    }
}

impl Route {
    fn kind(self) -> Kind {
        match self {
            Self::Headphones => Kind::Headphones,
            Self::Either => Kind::Unknown,
            Self::BuiltInSpeakers | Self::OtherSpeakers => Kind::Speakers,
            #[cfg(any(target_os = "ios", test))]
            Self::HandsFree => Kind::Speakers,
        }
    }

    fn for_headphones(self) -> bool {
        self.kind() != Kind::Speakers
    }

    /// `AUSpatialMixerOutputType`.
    fn mixer_output(self) -> u32 {
        match self {
            Self::Headphones | Self::Either => 1,
            Self::BuiltInSpeakers => 2,
            Self::OtherSpeakers => 3,
            #[cfg(any(target_os = "ios", test))]
            Self::HandsFree => 3,
        }
    }

    /// The first output of the audio session's route.
    #[cfg(not(target_os = "macos"))]
    fn now() -> Self {
        Self::mobile(crate::ios_bridge::audio_route())
    }

    #[cfg(any(not(target_os = "macos"), test))]
    fn mobile(route: i32) -> Self {
        match route {
            1 => Self::Headphones,
            2 => Self::BuiltInSpeakers,
            3 => Self::OtherSpeakers,
            #[cfg(any(target_os = "ios", test))]
            4 => Self::HandsFree,
            _ => Self::Either,
        }
    }

    /// The default output device.
    #[cfg(target_os = "macos")]
    pub(super) fn now() -> Self {
        const SYSTEM: u32 = 1;
        let Some(device) = hal::read(SYSTEM, code(b"dOut"), code(b"glob")) else {
            return Self::Either;
        };
        Self::of(
            hal::read(device, code(b"tran"), code(b"glob")).unwrap_or(0),
            hal::read(device, code(b"ssrc"), code(b"outp")).unwrap_or(0),
        )
    }

    /// From `kAudioDevicePropertyTransportType` and the built-in output's data source.
    #[cfg(any(target_os = "macos", test))]
    fn of(transport: u32, source: u32) -> Self {
        const BUILT_IN: u32 = code(b"bltn");
        const HDMI: u32 = code(b"hdmi");
        const DISPLAY_PORT: u32 = code(b"dprt");
        const AIRPLAY: u32 = code(b"airp");
        match transport {
            BUILT_IN if source == code(b"hdpn") => Self::Headphones,
            BUILT_IN => Self::BuiltInSpeakers,
            HDMI | DISPLAY_PORT | AIRPLAY => Self::OtherSpeakers,
            _ => Self::Either,
        }
    }
}

/// What CoreAudio's hardware layer says about a device.
#[cfg(target_os = "macos")]
mod hal {
    use super::{OSStatus, c_void};

    #[repr(C)]
    struct Address {
        selector: u32,
        scope: u32,
        element: u32,
    }

    #[link(name = "CoreAudio", kind = "framework")]
    unsafe extern "C" {
        fn AudioObjectGetPropertyData(
            object: u32,
            address: *const Address,
            qualifier_size: u32,
            qualifier: *const c_void,
            size: *mut u32,
            data: *mut c_void,
        ) -> OSStatus;
    }

    /// A 32-bit property of `object`; None when it has none.
    pub(super) fn read(object: u32, selector: u32, scope: u32) -> Option<u32> {
        let address = Address {
            selector,
            scope,
            element: 0,
        };
        let (mut value, mut size) = (0u32, size_of::<u32>() as u32);
        // SAFETY: the address and both out-pointers outlive the call, and `size` is `value`'s.
        let status = unsafe {
            AudioObjectGetPropertyData(
                object,
                &address,
                0,
                std::ptr::null(),
                &mut size,
                (&raw mut value).cast(),
            )
        };
        (status == 0 && size == size_of::<u32>() as u32).then_some(value)
    }
}

/// `NIGHTJAR_AUDIO_UNIT=0` leaves all sound to SDL.
pub fn switched_off() -> bool {
    std::env::var("NIGHTJAR_AUDIO_UNIT").is_ok_and(|v| v.trim() == "0")
}

/// What this device says about its output, for Spatial sound. SDL plays a picked output.
pub fn probe(wanted: &str) -> Answer {
    if !wanted.trim().is_empty() {
        return Answer::default();
    }
    let route = Route::now();
    let renders = !switched_off()
        && route.for_headphones()
        && Unit::find(TYPE_MIXER, SUBTYPE_SPATIAL_MIXER).is_ok();
    Answer {
        output: route.kind(),
        renders,
        // All the way: a mixer may take the layout and still not start with it.
        height: renders
            && Unit::spatial_mixer(route, SURROUND_714)
                .and_then(|mixer| mixer.initialize())
                .is_ok(),
        head_tracking: false,
    }
}

/// Whether the spatial mixer takes a stream of so many channels.
pub fn places(channels: usize) -> bool {
    matches!(channels, SURROUND_71 | SURROUND_714)
}

/// How the spatial mixer renders.
#[derive(Clone, Copy, Debug)]
pub struct Placed {
    route: Route,
    /// What the mixer says it adds.
    latency_ms: f64,
}

impl Placed {
    /// For headphones; else the mixer only folds the channels down.
    pub fn around_the_player(self) -> bool {
        self.route.for_headphones()
    }

    /// The sound comes out of another kind of output than the mixer renders for.
    pub fn outdated(self) -> bool {
        self.route != Route::now()
    }
}

impl std::fmt::Display for Placed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}, adds {:.1} ms", self.route, self.latency_ms)
    }
}

/// An audio unit, disposed of with it.
struct Unit(AudioUnit);

impl Unit {
    fn find(component_type: u32, component_sub_type: u32) -> Result<AudioComponent, String> {
        let description = AudioComponentDescription {
            component_type,
            component_sub_type,
            component_manufacturer: MANUFACTURER_APPLE,
            component_flags: 0,
            component_flags_mask: 0,
        };
        // SAFETY: the description outlives the call, and null starts the search.
        let component = unsafe { AudioComponentFindNext(std::ptr::null_mut(), &description) };
        if component.is_null() {
            Err("no such AudioUnit".into())
        } else {
            Ok(component)
        }
    }

    fn new(component_type: u32, component_sub_type: u32) -> Result<Self, String> {
        let component = Self::find(component_type, component_sub_type)?;
        let mut unit = std::ptr::null_mut();
        // SAFETY: `component` was found above; `unit` is a valid out-pointer.
        check("AudioComponentInstanceNew", unsafe {
            AudioComponentInstanceNew(component, &mut unit)
        })?;
        Ok(Self(unit))
    }

    fn set<T>(&self, what: &str, property: u32, scope: u32, value: &T) -> Result<(), String> {
        // SAFETY: a live unit; `value` is the property's own C type and outlives the call.
        let status = unsafe {
            AudioUnitSetProperty(
                self.0,
                property,
                scope,
                0,
                (&raw const *value).cast(),
                size_of::<T>() as u32,
            )
        };
        check(what, status)
    }

    fn set_layout(&self, what: &str, scope: u32, tag: u32) -> Result<(), String> {
        self.set(
            what,
            PROPERTY_CHANNEL_LAYOUT,
            scope,
            &AudioChannelLayout {
                tag,
                bitmap: 0,
                number_descriptions: 0,
                description: [0; 5],
            },
        )
    }

    /// The system's spatial mixer, set to render `channels` for `route` as stereo.
    fn spatial_mixer(route: Route, channels: usize) -> Result<Self, String> {
        let layout = match channels {
            SURROUND_71 => LAYOUT_7_1,
            SURROUND_714 => LAYOUT_7_1_4,
            _ => return Err(format!("no layout for the mixer's {channels} channels")),
        };
        let mixer = Self::new(TYPE_MIXER, SUBTYPE_SPATIAL_MIXER)
            .map_err(|error| format!("the spatial mixer: {error}"))?;
        mixer.set(
            "the mixer's output format",
            PROPERTY_STREAM_FORMAT,
            SCOPE_OUTPUT,
            &format(CHANNELS, true),
        )?;
        mixer.set_layout("the mixer's output layout", SCOPE_OUTPUT, LAYOUT_STEREO)?;
        mixer.set(
            "the mixer's surround format",
            PROPERTY_STREAM_FORMAT,
            SCOPE_INPUT,
            &format(channels, true),
        )?;
        mixer.set_layout("the mixer's surround layout", SCOPE_INPUT, layout)?;
        mixer.set(
            "the mixer's kind of output",
            PROPERTY_OUTPUT_TYPE,
            SCOPE_GLOBAL,
            &route.mixer_output(),
        )?;
        mixer.set(
            "the mixer's algorithm",
            PROPERTY_SPATIALIZATION,
            SCOPE_INPUT,
            &USE_OUTPUT_TYPE,
        )?;
        mixer.set(
            "the mixer's source mode",
            PROPERTY_SOURCE_MODE,
            SCOPE_INPUT,
            &AMBIENCE_BED,
        )?;
        mixer.set(
            "the mixer's most frames at once",
            PROPERTY_MAXIMUM_FRAMES_PER_SLICE,
            SCOPE_GLOBAL,
            &MOST_FRAMES,
        )?;
        Ok(mixer)
    }

    fn initialize(&self) -> Result<(), String> {
        // SAFETY: a live unit, configured by the caller.
        check("AudioUnitInitialize", unsafe {
            AudioUnitInitialize(self.0)
        })
    }

    /// What the unit says it holds the sound back, in milliseconds.
    fn latency_ms(&self) -> f64 {
        let (mut seconds, mut size) = (0.0f64, size_of::<f64>() as u32);
        // SAFETY: a live unit and valid out-pointers; the property is a Float64.
        let status = unsafe {
            AudioUnitGetProperty(
                self.0,
                PROPERTY_LATENCY,
                SCOPE_GLOBAL,
                0,
                (&raw mut seconds).cast(),
                &mut size,
            )
        };
        if status == 0 { seconds * 1000.0 } else { 0.0 }
    }
}

impl Drop for Unit {
    fn drop(&mut self) {
        // SAFETY: a live unit this one owns, disposed of once. Uninitializing one that never was
        // is allowed.
        unsafe {
            AudioUnitUninitialize(self.0);
            AudioComponentInstanceDispose(self.0);
        }
    }
}

/// 48 kHz float: one buffer of all channels, or a buffer per channel.
fn format(channels: usize, apart: bool) -> AudioStreamBasicDescription {
    let frame_bytes = (if apart { 1 } else { channels } * size_of::<f32>()) as u32;
    AudioStreamBasicDescription {
        sample_rate: f64::from(RATE),
        format_id: FORMAT_LINEAR_PCM,
        format_flags: if apart { FLOAT_APART } else { FLOAT_PACKED },
        bytes_per_packet: frame_bytes,
        frames_per_packet: 1,
        bytes_per_frame: frame_bytes,
        channels_per_frame: channels as u32,
        bits_per_channel: 32,
        reserved: 0,
    }
}

pub struct Output {
    // Dropped in this order: the output pulls from the mixer.
    unit: Unit,
    _mixer: Option<Unit>,
    render: Arc<Render>,
    started: bool,
    placed: Option<Placed>,
    workgroup: Option<Workgroup>,
}

// SAFETY: an AudioUnit may be used from any thread; `Output` never uses it from two at once.
unsafe impl Send for Output {}

impl Output {
    /// Opens the default output for stereo and starts it. It plays silence until the queue has some.
    pub fn open() -> Result<Self, String> {
        let unit = Unit::new(TYPE_OUTPUT, SUBTYPE_OUTPUT)?;
        let shared = Arc::new(Render::new(CHANNELS));
        unit.set(
            "the stream format",
            PROPERTY_STREAM_FORMAT,
            SCOPE_INPUT,
            &format(CHANNELS, false),
        )?;
        Self::feed(&unit, render, &shared)?;
        Self::start(unit, None, shared, None)
    }

    /// Opens the default output for 7.1 or 7.1.4 ([`places`]), which the system's spatial mixer
    /// renders for what the output is now. The caller opens another one when that changes.
    pub fn open_placed(channels: usize) -> Result<Self, String> {
        let route = Route::now();
        let mixer = Unit::spatial_mixer(route, channels)?;
        let shared = Arc::new(Render::new(channels));
        Self::feed(&mixer, render_apart, &shared)?;
        mixer.initialize()?;
        let placed = Placed {
            route,
            latency_ms: mixer.latency_ms(),
        };
        let unit = Unit::new(TYPE_OUTPUT, SUBTYPE_OUTPUT)?;
        unit.set(
            "the stream format",
            PROPERTY_STREAM_FORMAT,
            SCOPE_INPUT,
            &format(CHANNELS, true),
        )?;
        unit.set(
            "the way from the mixer to the output",
            PROPERTY_MAKE_CONNECTION,
            SCOPE_INPUT,
            &AudioUnitConnection {
                source: mixer.0,
                source_output: 0,
                destination_input: 0,
            },
        )?;
        Self::start(unit, Some(mixer), shared, Some(placed))
    }

    /// Has `unit` take its sound from `shared`. `Output` stops the units before it lets go of it.
    fn feed(unit: &Unit, callback: AURenderCallback, shared: &Arc<Render>) -> Result<(), String> {
        unit.set(
            "the render callback",
            PROPERTY_SET_RENDER_CALLBACK,
            SCOPE_INPUT,
            &AURenderCallbackStruct {
                input_proc: callback,
                input_proc_ref_con: Arc::as_ptr(shared).cast_mut().cast(),
            },
        )
    }

    fn start(
        unit: Unit,
        mixer: Option<Unit>,
        render: Arc<Render>,
        placed: Option<Placed>,
    ) -> Result<Self, String> {
        // From here on `Drop` stops the unit first.
        let mut output = Self {
            unit,
            _mixer: mixer,
            render,
            started: false,
            placed,
            workgroup: None,
        };
        output.unit.set(
            "the most frames at once",
            PROPERTY_MAXIMUM_FRAMES_PER_SLICE,
            SCOPE_GLOBAL,
            &MOST_FRAMES,
        )?;
        // A device that cannot go this low keeps its own period; the playout learns it.
        #[cfg(target_os = "macos")]
        if let Err(error) = output.unit.set(
            "the period",
            PROPERTY_BUFFER_FRAME_SIZE,
            SCOPE_GLOBAL,
            &PERIOD_FRAMES,
        ) {
            eprintln!("nightjar: audio: {error}; keeping the output's own");
        }
        output.unit.initialize()?;
        output.workgroup = Workgroup::from_unit(&output.unit);
        output.started = true;
        // SAFETY: initialized above.
        check("AudioOutputUnitStart", unsafe {
            AudioOutputUnitStart(output.unit.0)
        })?;
        Ok(output)
    }

    /// Joins the calling thread (the audio decode/feeder thread) to this output unit's real-time
    /// CoreAudio `os_workgroup_t` so XNU co-schedules it with the HAL I/O deadline and avoids
    /// priority inversion across the shared queue mutex. Cheap pointer-compare fast path once joined.
    pub fn join_current_thread(&self) {
        let Some(wg) = self.workgroup.as_ref() else {
            leave_current_thread_workgroup();
            return;
        };
        let target = wg.as_ptr() as usize;
        let _ = AUDIO_WORKGROUP_JOINED.try_with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.as_ref().is_some_and(|j| j.group_ptr == target) {
                return;
            }
            // Leave any prior workgroup on this thread before joining the new one.
            slot.take();
            // SAFETY: `wg.as_ptr()` is a live retained `os_workgroup_t`.
            let join_token = unsafe { nj_audio_workgroup_join(wg.as_ptr()) };
            if !join_token.is_null() {
                *slot = Some(JoinedWorkgroup {
                    group_ptr: target,
                    join_token,
                });
            }
        });
    }

    /// How the spatial mixer renders; None for stereo.
    pub fn placed(&self) -> Option<Placed> {
        self.placed
    }

    /// What `play` feeds, locked.
    pub fn queue(&self) -> std::sync::MutexGuard<'_, Queue> {
        lock(&self.render.queue)
    }

    /// Samples per channel the device takes at once, as far as it is known.
    pub fn period_frames(&self) -> usize {
        match self.render.period.load(Ordering::Relaxed) {
            0 => PERIOD_FRAMES as usize,
            frames => frames,
        }
    }

    /// When the device last asked for sound, or the output opened.
    pub fn asked_us(&self) -> u64 {
        self.render.asked_us.load(Ordering::Relaxed)
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        if self.started {
            // SAFETY: a live unit. Stopping waits for a callback that is running, so none can
            // reach `render` afterwards; the caller holds no queue lock.
            unsafe { AudioOutputUnitStop(self.unit.0) };
        }
    }
}

fn check(what: &str, status: OSStatus) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        Err(format!("{what} failed ({status})"))
    }
}

/// The device wants `frames` samples per channel. Runs on CoreAudio's real-time thread; the
/// queue's lock is held elsewhere only while one packet is decoded.
unsafe extern "C" fn render(
    refcon: *mut c_void,
    _flags: *mut u32,
    _time_stamp: *const c_void,
    _bus: u32,
    frames: u32,
    data: *mut AudioBufferList,
) -> OSStatus {
    // SAFETY: `refcon` is the `Render` of the `Output`, which stops this callback before it goes;
    // `data` is CoreAudio's list for this call, with one buffer for an interleaved format.
    let (render, buffer) = unsafe { (&*refcon.cast::<Render>(), &mut (*data).buffers[0]) };
    if buffer.data.is_null() {
        return 0;
    }
    let samples =
        (buffer.data_byte_size as usize / size_of::<f32>()).min(frames as usize * CHANNELS);
    // SAFETY: CoreAudio's buffer holds `data_byte_size` bytes of our float format.
    render.take(unsafe { std::slice::from_raw_parts_mut(buffer.data.cast::<f32>(), samples) });
    0
}

/// The spatial mixer wants `frames` samples per channel, each channel in a buffer of its own.
/// Runs on CoreAudio's real-time thread, as [`render`].
unsafe extern "C" fn render_apart(
    refcon: *mut c_void,
    _flags: *mut u32,
    _time_stamp: *const c_void,
    _bus: u32,
    frames: u32,
    data: *mut AudioBufferList,
) -> OSStatus {
    // SAFETY: `refcon` is the `Render` of the `Output`, which stops this callback before it goes;
    // `data` is CoreAudio's list for this call, `number_buffers` long.
    let (render, buffers) = unsafe {
        let first = data
            .cast::<u8>()
            .add(std::mem::offset_of!(AudioBufferList, buffers));
        (
            &*refcon.cast::<Render>(),
            std::slice::from_raw_parts_mut(
                first.cast::<AudioBuffer>(),
                (*data).number_buffers as usize,
            ),
        )
    };
    let mut mixed = lock(&render.mixed);
    let samples = (frames as usize * render.channels).min(mixed.len());
    render.take(&mut mixed[..samples]);
    let mixed = &mixed[..samples];
    for (channel, buffer) in buffers.iter().enumerate() {
        if buffer.data.is_null() {
            continue;
        }
        // SAFETY: CoreAudio's buffer holds `data_byte_size` bytes of our float format.
        let out = unsafe {
            std::slice::from_raw_parts_mut(
                buffer.data.cast::<f32>(),
                buffer.data_byte_size as usize / size_of::<f32>(),
            )
        };
        out.fill(0.0);
        if channel < render.channels {
            let from = PLACED_ORDER[channel];
            let frames = mixed.chunks_exact(render.channels);
            for (sample, frame) in out.iter_mut().zip(frames) {
                *sample = frame[from];
            }
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_c_structs_are_as_long_as_apples() {
        assert_eq!(size_of::<AudioComponentDescription>(), 20);
        assert_eq!(size_of::<AudioStreamBasicDescription>(), 40);
        assert_eq!(size_of::<AudioBufferList>(), 24);
        assert_eq!(size_of::<AURenderCallbackStruct>(), 16);
        assert_eq!(size_of::<AudioChannelLayout>(), 32);
        assert_eq!(size_of::<AudioUnitConnection>(), 16);
        assert_eq!(code(b"auou"), 0x6175_6f75);
    }

    /// The callback without a device: queued sound comes out in order, and silence after it.
    #[test]
    fn the_callback_plays_the_queue_and_then_silence() {
        let shared = Render::new(CHANNELS);
        lock(&shared.queue).pcm.extend([0.1, 0.2, 0.3, 0.4]);
        let mut out = [9.0f32; 8];
        let mut list = AudioBufferList {
            number_buffers: 1,
            buffers: [AudioBuffer {
                number_channels: CHANNELS as u32,
                data_byte_size: size_of_val(&out) as u32,
                data: out.as_mut_ptr().cast(),
            }],
        };
        // SAFETY: `shared` and `list` outlive the call, as CoreAudio's do.
        let status = unsafe {
            render(
                (&raw const shared).cast_mut().cast(),
                std::ptr::null_mut(),
                std::ptr::null(),
                0,
                4,
                &mut list,
            )
        };
        assert_eq!(status, 0);
        assert_eq!(out, [0.1, 0.2, 0.3, 0.4, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(shared.period.load(Ordering::Relaxed), 4);
    }

    /// The mixer's callback without a device: every channel in its own buffer, sides before back.
    #[test]
    fn the_mixer_gets_each_channel_apart_in_its_own_order() {
        let shared = Render::new(SURROUND_714);
        // Two frames; a sample is its frame times twenty plus its channel in the stream.
        lock(&shared.queue)
            .pcm
            .extend((0..2).flat_map(|frame| (0..12).map(move |c| (frame * 20 + c) as f32)));
        let mut out = [[9.0f32; 3]; SURROUND_714];
        #[repr(C)]
        struct List {
            number: u32,
            buffers: [AudioBuffer; SURROUND_714],
        }
        let mut list = List {
            number: SURROUND_714 as u32,
            buffers: std::array::from_fn(|channel| AudioBuffer {
                number_channels: 1,
                data_byte_size: 12,
                data: out[channel].as_mut_ptr().cast(),
            }),
        };
        // SAFETY: `shared` and `list` outlive the call; `List` is `AudioBufferList` with 12 buffers.
        let status = unsafe {
            render_apart(
                (&raw const shared).cast_mut().cast(),
                std::ptr::null_mut(),
                std::ptr::null(),
                0,
                3,
                (&raw mut list).cast(),
            )
        };
        assert_eq!(status, 0);
        assert_eq!(out[0], [0.0, 20.0, 0.0], "front left, then silence");
        assert_eq!(out[4], [6.0, 26.0, 0.0], "side left");
        assert_eq!(out[6], [4.0, 24.0, 0.0], "back left");
        assert_eq!(out[11], [11.0, 31.0, 0.0], "top back right");
        assert_eq!(shared.period.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn hands_free_folds_surround_until_stereo_returns() {
        for (port, headphones) in [(0, true), (4, false), (0, true), (1, true), (2, false)] {
            let route = Route::mobile(port);
            assert_eq!(route.for_headphones(), headphones);
            assert_eq!(route.mixer_output() == 1, headphones);
        }
    }

    #[test]
    fn only_known_speakers_are_no_headphones() {
        let built_in = code(b"bltn");
        assert_eq!(Route::of(built_in, code(b"hdpn")), Route::Headphones);
        assert_eq!(Route::of(built_in, code(b"ispk")), Route::BuiltInSpeakers);
        assert_eq!(Route::of(built_in, 0), Route::BuiltInSpeakers);
        assert_eq!(Route::of(code(b"hdmi"), 0), Route::OtherSpeakers);
        for either in [code(b"blue"), code(b"usb "), 0] {
            assert_eq!(Route::of(either, 0), Route::Either);
        }
        for route in [
            Route::Headphones,
            Route::Either,
            Route::BuiltInSpeakers,
            Route::OtherSpeakers,
        ] {
            assert_eq!(route.for_headphones(), route.mixer_output() == 1);
        }
        assert_eq!(probe("A picked output"), Answer::default());
    }

    /// The spatial mixer takes 7.1 and 7.1.4 on this machine's default output where there is one.
    #[test]
    fn the_spatial_mixer_opens_and_closes() {
        for channels in [SURROUND_71, SURROUND_714] {
            assert!(places(channels));
            match Output::open_placed(channels) {
                Ok(output) => eprintln!("spatial mixer: {}", output.placed().unwrap()),
                // Without an output the mixer itself still has to take the format.
                Err(error) => assert!(!error.contains("mixer"), "{error}"),
            }
        }
        assert!(!places(6) && Output::open_placed(6).is_err());
    }

    /// Height is asked for where the mixer places it, which it does for headphones: a sound above
    /// is another one than the same sound in front.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_spatial_mixer_places_the_height_channels() {
        #[link(name = "AudioToolbox", kind = "framework")]
        unsafe extern "C" {
            fn AudioUnitRender(
                unit: AudioUnit,
                flags: *mut u32,
                time_stamp: *const c_void,
                bus: u32,
                frames: u32,
                data: *mut AudioBufferList,
            ) -> OSStatus;
        }
        #[repr(C)]
        struct List {
            number: u32,
            buffers: [AudioBuffer; CHANNELS],
        }
        const FRAMES: usize = 1024;
        let heard = |channel: usize| {
            let mixer = Unit::spatial_mixer(Route::Headphones, SURROUND_714).unwrap();
            let shared = Arc::new(Render::new(SURROUND_714));
            let mut pcm = [0.0; FRAMES * SURROUND_714];
            pcm[channel] = 1.0;
            lock(&shared.queue).pcm.extend(pcm);
            Output::feed(&mixer, render_apart, &shared).unwrap();
            mixer.initialize().unwrap();
            assert!(mixer.latency_ms() < 1.0, "{} ms", mixer.latency_ms());
            let mut out = [[0.0f32; FRAMES]; CHANNELS];
            let mut list = List {
                number: CHANNELS as u32,
                buffers: std::array::from_fn(|ear| AudioBuffer {
                    number_channels: 1,
                    data_byte_size: size_of_val(&out[ear]) as u32,
                    data: out[ear].as_mut_ptr().cast(),
                }),
            };
            // `AudioTimeStamp` with the sample time 0, the one part that is valid.
            let mut time = [0u64; 8];
            time[7] = 1;
            let mut flags = 0;
            // SAFETY: `List` is `AudioBufferList` with 2 buffers; all pointers outlive the call.
            let status = unsafe {
                let (time, list) = ((&raw const time).cast(), (&raw mut list).cast());
                AudioUnitRender(mixer.0, &mut flags, time, 0, FRAMES as u32, list)
            };
            assert_eq!(status, 0);
            out
        };
        let loud = |out: &[[f32; FRAMES]; CHANNELS]| {
            out.each_ref().map(|ear| ear.iter().map(|s| s * s).sum::<f32>())
        };
        let (front, above) = (heard(0), heard(8));
        let [left, right] = loud(&above);
        assert!(left > right * 4.0, "top front left: {left} {right}");
        let apart: f32 = front[0].iter().zip(&above[0]).map(|(a, b)| (a - b).powi(2)).sum();
        assert!(apart > left / 20.0, "above sounds like in front: {apart} of {left}");
    }

    /// Opens the machine's default output where there is one; CI machines may have none.
    #[test]
    fn a_default_output_opens_and_closes() {
        match Output::open() {
            Ok(output) => {
                assert!(output.period_frames() > 0);
                // Joining twice is an idempotent fast path; leaving releases cleanly on this thread.
                output.join_current_thread();
                output.join_current_thread();
                leave_current_thread_workgroup();
            }
            Err(error) => eprintln!("no default output here: {error}"),
        }
    }
}
