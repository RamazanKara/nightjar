//! LG's NDL DirectMedia: the TV's hardware decoder fed with the stream's bitstream, drawn on
//! the video plane under Nightjar's window. On webOS 5 and later (API v2) audio and video share
//! one load and one clock, as in ss4s's `ndl-webos5` module that moonlight-tv streams with. TVs
//! whose library has no v2 load (webOS 4 and earlier, API v1) fall back to the legacy path at
//! the bottom of this file: H.264 video only, opened per stream, with audio elsewhere. One
//! package serves both: the library a TV has decides, not the package.
//!
//! The v2 declarations follow webosbrew's `NDL_directmedia_v2.h` and `NDL_directmedia_types.h`
//! after their correction of August 2026 (the sample rate order, the HDR struct's size and
//! `NDL_DirectMediaInit`'s single argument). The library is opened at run time, v2 first, so a
//! TV with v2 never takes the legacy path.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard};

use libloading::Library;

use crate::{logf, vdec_guard};

pub const VIDEO_H264: i32 = 1;
pub const VIDEO_H265: i32 = 2;
pub const VIDEO_AV1: i32 = 4;

const AUDIO_PCM: i32 = 1;
const AUDIO_OPUS: i32 = 3;
const PCM_RATE_48KHZ: i32 = 1;

/// At 120 Hz, normal timing jitter can queue two frames. Ask NDL v2 to drop stale
/// frames at three so brief two-frame queues don't cause drops (Rubylight #448).
const FRAME_DROP_THRESHOLD: c_int = 3;

/// Silent 6-channel Opus packet (4 streams, 2 coupled — standard 5.1 layout) used to prime NDL's
/// hardware Opus pipeline on load and conceal lost packets (matches ss4s `opus_empty_frame_642`).
pub const OPUS_EMPTY_642: [u8; 15] = [
    0xec, 0x02, 0xff, 0xfe, 0xec, 0x02, 0xff, 0xfe, 0xe8, 0x02, 0xff, 0xfe, 0xe8, 0xff, 0xfe,
];

/// Audio transport active in the current `NDL_DirectMediaLoad`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioMode {
    /// Decoded s16le 48 kHz PCM (default for stereo; fallback if Opus load is refused).
    Pcm { channels: u8 },
    /// Hardware Opus passthrough to NDL (required for true 5.1 surround over eARC/Pass Through
    /// on modern LG OLED TVs where 6-channel PCM is folded to stereo, nightjar#335).
    Opus { channels: u8 },
}

#[cfg(test)]
impl AudioMode {
    pub fn channels(self) -> u8 {
        match self {
            Self::Pcm { channels } | Self::Opus { channels } => channels,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VideoInfo {
    width: c_int,
    height: c_int,
    kind: c_int,
    unknown1: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PcmInfo {
    kind: c_int,
    unknown1: c_int,
    format: *const c_char,
    layout: *const c_char,
    channel_mode: *const c_char,
    sample_rate: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct OpusInfo {
    kind: c_int,
    unknown1: c_int,
    channels: c_int,
    unknown2: c_int,
    sample_rate: f64,
    stream_header: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
union AudioInfo {
    kind: c_int,
    pcm: PcmInfo,
    opus: OpusInfo,
    padding: [u8; 32],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct DataInfo {
    video: VideoInfo,
    audio: AudioInfo,
}

// The TV's ABI (32-bit ARM): 16 bytes of video, a 32-byte union aligned for its double.
#[cfg(target_pointer_width = "32")]
const _: () = assert!(std::mem::size_of::<DataInfo>() == 48);

/// `NDL_DIRECTVIDEO_HDR_INFO_T`, passed by value. Primaries in SMPTE ST 2086 order: green, blue,
/// red; the last three are H.265 VUI codes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HdrInfo {
    pub display_primaries_x0: u32,
    pub display_primaries_y0: u32,
    pub display_primaries_x1: u32,
    pub display_primaries_y1: u32,
    pub display_primaries_x2: u32,
    pub display_primaries_y2: u32,
    pub white_point_x: u32,
    pub white_point_y: u32,
    pub max_display_mastering_luminance: u32,
    pub min_display_mastering_luminance: u32,
    pub max_content_light_level: u32,
    pub max_pic_average_light_level: u32,
    pub transfer_characteristics: u32,
    pub color_primaries: u32,
    pub matrix_coeffs: u32,
}

const _: () = assert!(std::mem::size_of::<HdrInfo>() == 60);

type LoadCallback = extern "C" fn(c_int, i64, *const c_char);

struct Api {
    _lib: Option<Library>,
    init: unsafe extern "C" fn(*const c_char) -> c_int,
    quit: Option<unsafe extern "C" fn() -> c_int>,
    get_error: unsafe extern "C" fn() -> *const c_char,
    load: unsafe extern "C" fn(*mut DataInfo, Option<LoadCallback>) -> c_int,
    unload: unsafe extern "C" fn() -> c_int,
    video_play: unsafe extern "C" fn(*mut c_void, u32, i64) -> c_int,
    audio_play: unsafe extern "C" fn(*mut c_void, u32, i64) -> c_int,
    set_hdr_info: Option<unsafe extern "C" fn(HdrInfo) -> c_int>,
    /// Caps how many decoded frames NDL's video render queue holds before dropping late frames.
    set_frame_drop_threshold: Option<unsafe extern "C" fn(c_int) -> c_int>,
    /// How many decoded pictures wait in NDL's render buffer for their time (as ss4s reads it).
    render_buffer_length: Option<unsafe extern "C" fn(*mut c_int) -> c_int>,
    audio_support_multichannel: Option<unsafe extern "C" fn(*mut c_int) -> c_int>,
    has_register_callback: bool,
}

struct State {
    initialized: bool,
    /// The app id NDL was started with, to start it again.
    app_id: CString,
    loaded: bool,
    /// Monotonic generation incremented on every `load`, so an old stream's teardown cannot unload
    /// a newer stream.
    load_gen: u64,
    video: VideoInfo,
    requested_channels: u8,
    audio_mode: AudioMode,
    /// Active HDR10 metadata behind its own mutex so metadata updates run under the shared read
    /// lock without stalling concurrent `play_video`/`play_audio` calls.
    hdr: Mutex<Option<HdrInfo>>,
}

/// Only one render-depth IPC may be in flight, even when stale samples
/// restore the ordinary every-30th-frame probe. Never hold this mutex in IPC.
#[derive(Default)]
struct QueueRead {
    active: Option<u64>,
    unload_when_done: bool,
}

pub struct Ndl {
    queue_read: Mutex<QueueRead>,
    queue_idle: Condvar,
    api: Api,
    state: RwLock<State>,
    /// Serializes calls to `NDL_DirectMediaGetError` until the returned C string is copied,
    /// because NDL returns a pointer to an internal shared buffer.
    error_lock: Mutex<()>,
}

static FORMAT_S16LE: &CStr = c"S16LE";
static MODE_STEREO: &CStr = c"stereo";
static MODE_MONO: &CStr = c"mono";
static MODE_6CH: &CStr = c"6-channel";

/// The player's events Nightjar follows, as ss4s and Punktfunk's webOS client found them: the load
/// is ready (`LOADCOMPLETED`), and the player gave up.
const PLAYER_LOADED: c_int = 0x16;
const PLAYER_ERROR: c_int = 0x12;
const NO_ERROR: i64 = i64::MIN;

/// What the callback of the current load said. It gets no context to find its [`Ndl`] with, and
/// NDL has one load per process.
static LOAD_CONFIRMED: AtomicBool = AtomicBool::new(false);
static LAST_ERROR: AtomicI64 = AtomicI64::new(NO_ERROR);

/// NDL's player tells its events on a thread of its own, some from inside the load: no locks here.
extern "C" fn load_callback(kind: c_int, value: i64, _text: *const c_char) {
    match kind {
        PLAYER_LOADED => LOAD_CONFIRMED.store(true, Ordering::Release),
        PLAYER_ERROR => LAST_ERROR.store(value, Ordering::Release),
        _ => {}
    }
}

/// Which media path this TV's NDL library supports, decided once by the symbols it exports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaPath {
    /// API v2 (webOS 5 and later): one load for video and audio.
    DirectMedia,
    /// API v1 only (webOS 4 and earlier): no `NDL_DirectMediaLoad`, video opened on its own.
    Legacy,
    /// No usable NDL library on this device.
    Unavailable,
}

enum Opened {
    DirectMedia(Ndl),
    Legacy(LegacyNdl),
    Unavailable(String),
}

static OPENED: OnceLock<Opened> = OnceLock::new();

fn opened() -> &'static Opened {
    OPENED.get_or_init(Ndl::open)
}

/// The media path this TV takes; opens the library on first call.
pub fn media_path() -> MediaPath {
    match opened() {
        Opened::DirectMedia(_) => MediaPath::DirectMedia,
        Opened::Legacy(_) => MediaPath::Legacy,
        Opened::Unavailable(_) => MediaPath::Unavailable,
    }
}

/// The TV's NDL v2, opened once; `Err` on a legacy TV or one without NDL.
pub fn ndl() -> Result<&'static Ndl, String> {
    match opened() {
        Opened::DirectMedia(ndl) => Ok(ndl),
        Opened::Legacy(_) => Err("this TV has the legacy NDL v1, not DirectMedia v2".to_owned()),
        Opened::Unavailable(e) => Err(e.clone()),
    }
}

/// The TV's legacy NDL v1, where that is the path it takes.
pub fn legacy() -> Option<&'static LegacyNdl> {
    match opened() {
        Opened::Legacy(legacy) => Some(legacy),
        _ => None,
    }
}

/// Unloads and quits NDL if it was opened and initialised. Called on process exit before SDL tears
/// down.
pub fn shutdown() -> bool {
    match OPENED.get() {
        Some(Opened::DirectMedia(ndl)) => ndl.quit(),
        Some(Opened::Legacy(legacy)) => {
            legacy.close_video();
            true
        }
        _ => true,
    }
}

/// Selects the NDL ABI strictly from the v2 discriminator (`NDL_DirectMediaLoad`).
/// A library exporting `NDL_DirectMediaLoad` is a DirectMedia v2 library and must never fall back
/// to v1 signatures (which have incompatible parameter counts for `NDL_DirectMediaInit` and
/// `NDL_DirectVideoPlay`); an incomplete v2 library fails visibly instead.
enum SymbolClassification<V2, V1> {
    DirectMedia(V2),
    Legacy(V1),
    Failed(String),
}

fn classify_ndl_symbols<V2, V1>(
    has_v2_load: bool,
    bind_v2: impl FnOnce() -> Result<V2, String>,
    bind_v1: impl FnOnce() -> Result<V1, String>,
) -> SymbolClassification<V2, V1> {
    if has_v2_load {
        match bind_v2() {
            Ok(v2) => SymbolClassification::DirectMedia(v2),
            Err(e) => SymbolClassification::Failed(e),
        }
    } else {
        match bind_v1() {
            Ok(v1) => SymbolClassification::Legacy(v1),
            Err(e) => SymbolClassification::Failed(e),
        }
    }
}

impl Ndl {
    fn open() -> Opened {
        let mut last = String::new();
        for name in ["libNDL_directmedia.so.1", "libNDL_directmedia.so"] {
            // SAFETY: loading the TV's media library runs only its initialisers.
            let lib = match unsafe { Library::new(name) } {
                Ok(lib) => lib,
                Err(e) => {
                    last = e.to_string();
                    continue;
                }
            };
            // Probe the explicit v2 discriminator (`NDL_DirectMediaLoad`) before binding so an
            // incomplete v2 library never binds incompatible v1 function signatures.
            // SAFETY: symbol existence probe only; signature is bound below.
            let has_v2_load = unsafe {
                lib.get::<unsafe extern "C" fn()>(b"NDL_DirectMediaLoad\0")
                    .is_ok()
            };
            match classify_ndl_symbols(
                has_v2_load,
                || Self::bind_v2(&lib),
                || LegacyNdl::bind(&lib),
            ) {
                SymbolClassification::DirectMedia(mut api) => {
                    api._lib = Some(lib);
                    return Opened::DirectMedia(Self::from_api(api));
                }
                SymbolClassification::Legacy(mut legacy) => {
                    legacy._lib = Some(lib);
                    logf!("ndl: NDL_DirectMediaLoad absent; using the legacy v1 path");
                    return Opened::Legacy(legacy);
                }
                SymbolClassification::Failed(err) => {
                    last = err;
                }
            }
        }
        Opened::Unavailable(format!(
            "The TV's media library (NDL DirectMedia) could not be opened: {last}"
        ))
    }

    fn bind_v2(lib: &Library) -> Result<Api, String> {
        // SAFETY: the NDL DirectMedia v2 exports, with the signatures documented above.
        unsafe {
            macro_rules! need {
                ($sym:literal) => {
                    *lib.get($sym)
                        .map_err(|e| format!("NDL lacks {}: {e}", stringify!($sym)))?
                };
            }
            Ok(Api {
                init: need!(b"NDL_DirectMediaInit\0"),
                quit: lib.get(b"NDL_DirectMediaQuit\0").ok().map(|f| *f),
                get_error: need!(b"NDL_DirectMediaGetError\0"),
                load: need!(b"NDL_DirectMediaLoad\0"),
                unload: need!(b"NDL_DirectMediaUnload\0"),
                video_play: need!(b"NDL_DirectVideoPlay\0"),
                audio_play: need!(b"NDL_DirectAudioPlay\0"),
                set_hdr_info: lib.get(b"NDL_DirectVideoSetHDRInfo\0").ok().map(|f| *f),
                set_frame_drop_threshold: lib
                    .get(b"NDL_DirectVideoSetFrameDropThreshold\0")
                    .ok()
                    .map(|f| *f),
                render_buffer_length: lib
                    .get(b"NDL_DirectVideoGetRenderBufferLength\0")
                    .ok()
                    .map(|f| *f),
                audio_support_multichannel: lib
                    .get(b"NDL_DirectAudioSupportMultiChannel\0")
                    .ok()
                    .map(|f| *f),
                has_register_callback: lib
                    .get::<unsafe extern "C" fn()>(b"NDL_DirectAudioRegisterCallback\0")
                    .is_ok(),
                _lib: None,
            })
        }
    }

    fn from_api(api: Api) -> Self {
        Self {
            api,
            queue_read: Mutex::default(),
            queue_idle: Condvar::new(),
            state: RwLock::new(State {
                initialized: false,
                app_id: CString::default(),
                loaded: false,
                load_gen: 0,
                video: VideoInfo::default(),
                requested_channels: 2,
                audio_mode: AudioMode::Pcm { channels: 2 },
                hdr: Mutex::new(None),
            }),
            error_lock: Mutex::new(()),
        }
    }

    fn error(&self) -> String {
        let _guard = self.error_lock.lock().unwrap_or_else(|p| p.into_inner());
        // SAFETY: returns a NUL-terminated string owned by NDL, or null; `error_lock` serialises
        // copying the string so concurrent failures cannot overwrite NDL's shared error buffer
        // while `CStr::from_ptr` is reading it.
        let text = unsafe { (self.api.get_error)() };
        if text.is_null() {
            "unknown error".to_owned()
        } else {
            // SAFETY: as above.
            unsafe { CStr::from_ptr(text) }
                .to_string_lossy()
                .into_owned()
        }
    }

    fn read(&self) -> RwLockReadGuard<'_, State> {
        self.state.read().unwrap_or_else(|p| p.into_inner())
    }

    fn write(&self) -> RwLockWriteGuard<'_, State> {
        self.state.write().unwrap_or_else(|p| p.into_inner())
    }

    /// Never queue a writer behind a stuck sampler. A queued writer would also
    /// block new audio and video readers, including during session teardown.
    fn write_for_load(&self) -> Result<RwLockWriteGuard<'_, State>, String> {
        let query = self.queue_read.lock().unwrap_or_else(|p| p.into_inner());
        let (query, _) = self
            .queue_idle
            .wait_timeout_while(query, std::time::Duration::from_millis(100), |q| {
                q.active.is_some() && !q.unload_when_done
            })
            .unwrap_or_else(|p| p.into_inner());
        if query.active.is_some() {
            return Err("TV is still finishing the previous video query".to_owned());
        }
        // Exclude the next sample until the write lock is ours.
        let state = self.write();
        drop(query);
        Ok(state)
    }

    /// `NDL_DirectMediaInit` with the app id webOS gives the process (`APPID`).
    pub fn init(&self, app_id: &str) -> Result<(), String> {
        let mut state = self.write();
        if state.initialized {
            return Ok(());
        }
        let id = std::env::var("APPID").unwrap_or_else(|_| app_id.to_owned());
        state.app_id = CString::new(id).unwrap_or_default();
        // SAFETY: a valid C string; NDL copies it.
        if unsafe { (self.api.init)(state.app_id.as_ptr()) } != 0 {
            return Err(format!("NDL could not start: {}", self.error()));
        }
        state.initialized = true;
        Ok(())
    }

    /// Stops and starts NDL again, for a load it refused.
    fn restart(&self, state: &mut State) -> bool {
        let Some(quit) = self.api.quit else {
            return false;
        };
        // SAFETY: plain calls; `app_id` is a valid C string.
        unsafe {
            quit();
            if (self.api.init)(state.app_id.as_ptr()) != 0 {
                logf!("ndl: restart failed: {}", self.error());
                state.initialized = false;
                return false;
            }
        }
        state.initialized = true;
        true
    }

    /// Preferred NDL audio mode for `channels`: 6-channel surround uses NDL's hardware Opus plane
    /// (matching `ss4s/ndl-webos5`, which delivers true 5.1 LPCM over eARC/Pass Through on LG TVs
    /// where 6-channel PCM is silently folded to 2.0 stereo); stereo and mono use s16le PCM.
    pub fn preferred_audio_mode(channels: u8) -> AudioMode {
        if channels == 6 {
            AudioMode::Opus { channels: 6 }
        } else {
            AudioMode::Pcm { channels }
        }
    }

    /// Whether the TV's NDL library supports 6-channel PCM (webOS 7+ `NDL_DirectAudioRegisterCallback`).
    pub fn supports_pcm_6ch(&self) -> bool {
        self.api.has_register_callback
    }

    /// Whether the TV's NDL library exports `NDL_DirectVideoSetHDRInfo` for HDR10 signaling.
    pub fn supports_hdr_info(&self) -> bool {
        self.api.set_hdr_info.is_some()
    }

    /// Whether the TV can negotiate 5.1 surround sound (webOS 5+ NDL v2).
    ///
    /// Matches `ss4s/ndl-webos5`: do NOT gate 5.1 on `NDL_DirectAudioSupportMultiChannel == 3`
    /// at startup, because on webOS 24 TVs (e.g. LG B4 with Digital Sound Output = Pass Through)
    /// that query describes NDL's PCM path and frequently reports non-3 before load, causing 5.1
    /// to collapse silently to 2.0 stereo (nightjar#335). Log the probe result for diagnostics.
    pub fn multichannel(&self) -> bool {
        if let Some(query) = self.api.audio_support_multichannel {
            let mut supported: c_int = -1;
            // SAFETY: a writable int.
            let rc = unsafe { query(&mut supported) };
            logf!(
                "ndl: multichannel probe rc={rc} status={supported} pcm6ch={}",
                self.api.has_register_callback
            );
        }
        true
    }

    /// Currently active audio transport loaded into NDL.
    pub fn audio_mode(&self) -> AudioMode {
        self.read().audio_mode
    }

    /// Loads (or reloads) the media for a picture of this size and codec and `channels` of 48 kHz
    /// audio. Returns the monotonic load generation for [`Self::unload_generation`].
    pub fn load(&self, width: i32, height: i32, codec: i32, channels: u8) -> Result<u64, String> {
        let mut state = self.write_for_load()?;
        // Clear any HDR10 metadata left over from a previous stream before reloading.
        *state.hdr.get_mut().unwrap_or_else(|p| p.into_inner()) = None;
        state.video = VideoInfo {
            width,
            height,
            kind: codec,
            unknown1: 0,
        };
        state.requested_channels = channels;
        state.audio_mode = Self::preferred_audio_mode(channels);
        state.load_gen = state.load_gen.wrapping_add(1).max(1);
        let generation = state.load_gen;
        self.reload(&mut state)?;
        Ok(generation)
    }

    fn build_data_info(video: VideoInfo, audio_mode: AudioMode) -> DataInfo {
        let mut info = DataInfo {
            video,
            audio: AudioInfo { padding: [0; 32] },
        };
        match audio_mode {
            AudioMode::Pcm { channels } => {
                let mode = match channels {
                    1 => MODE_MONO,
                    6 => MODE_6CH,
                    _ => MODE_STEREO,
                };
                info.audio.pcm = PcmInfo {
                    kind: AUDIO_PCM,
                    unknown1: 0,
                    format: FORMAT_S16LE.as_ptr(),
                    layout: std::ptr::null(),
                    channel_mode: mode.as_ptr(),
                    sample_rate: PCM_RATE_48KHZ,
                };
            }
            AudioMode::Opus { channels } => {
                info.audio.opus = OpusInfo {
                    kind: AUDIO_OPUS,
                    unknown1: 0,
                    channels: c_int::from(channels),
                    unknown2: 0,
                    sample_rate: 48.0,
                    stream_header: std::ptr::null(),
                };
            }
        }
        info
    }

    /// Whether the player said that the current load is ready.
    pub fn load_confirmed(&self) -> bool {
        LOAD_CONFIRMED.load(Ordering::Acquire)
    }

    /// The error the player reported since the last call.
    pub fn take_player_error(&self) -> Option<i64> {
        if LAST_ERROR.load(Ordering::Relaxed) == NO_ERROR {
            return None;
        }
        let error = LAST_ERROR.swap(NO_ERROR, Ordering::AcqRel);
        (error != NO_ERROR).then_some(error)
    }

    fn load_once(&self, info: &mut DataInfo) -> c_int {
        LOAD_CONFIRMED.store(false, Ordering::Release);
        LAST_ERROR.store(NO_ERROR, Ordering::Release);
        if let Some(set) = self.api.set_frame_drop_threshold {
            // `NDL_DirectMediaUnload` clears the stored threshold and `restart` creates a fresh
            // player instance, so set it right before each load; refusal is non-fatal.
            // SAFETY: NDL was initialised before load; plain C call taking an integer threshold.
            let rc = unsafe { set(FRAME_DROP_THRESHOLD) };
            if rc != 0 {
                logf!(
                    "ndl: frame drop threshold {FRAME_DROP_THRESHOLD} refused ({rc}): {}",
                    self.error()
                );
            }
        }
        // SAFETY: `info` is a complete DataInfo; all pointers are 'static or null.
        unsafe { (self.api.load)(info, Some(load_callback)) }
    }

    fn try_load(&self, state: &mut State, info: &mut DataInfo) -> Result<(), String> {
        let mut rc = self.load_once(info);
        if rc != 0 {
            // NDL can refuse a load ("player is not loaded", as at the first stream); a
            // restarted NDL takes it.
            if self.restart(state) {
                rc = self.load_once(info);
            }
            if rc != 0 {
                return Err(format!(
                    "The TV's decoder refused the stream: {}",
                    self.error()
                ));
            }
        }
        Ok(())
    }

    fn reload(&self, state: &mut State) -> Result<(), String> {
        if state.loaded {
            // SAFETY: plain call; NDL tolerates an unload of what it loaded.
            unsafe { (self.api.unload)() };
            state.loaded = false;
        }
        let mut info = Self::build_data_info(state.video, state.audio_mode);
        if let Err(err) = self.try_load(state, &mut info) {
            let mut fallbacks: [Option<AudioMode>; 2] = [None, None];
            match state.audio_mode {
                AudioMode::Opus { channels } => {
                    if self.api.has_register_callback && channels == 6 {
                        fallbacks[0] = Some(AudioMode::Pcm { channels: 6 });
                        fallbacks[1] = Some(AudioMode::Pcm { channels: 2 });
                    } else {
                        fallbacks[0] = Some(AudioMode::Pcm { channels: 2 });
                    }
                }
                AudioMode::Pcm { channels } if channels > 2 => {
                    fallbacks[0] = Some(AudioMode::Pcm { channels: 2 });
                }
                AudioMode::Pcm { .. } => return Err(err),
            }
            let mut last_err = err;
            let mut loaded = false;
            for fallback in fallbacks.into_iter().flatten() {
                logf!(
                    "ndl: audio load {:?} failed ({last_err}); falling back to {fallback:?}",
                    state.audio_mode
                );
                state.audio_mode = fallback;
                let mut fallback_info = Self::build_data_info(state.video, state.audio_mode);
                match self.try_load(state, &mut fallback_info) {
                    Ok(()) => {
                        loaded = true;
                        break;
                    }
                    Err(next_err) => last_err = next_err,
                }
            }
            if !loaded {
                return Err(last_err);
            }
        }
        self.after_load(state);
        Ok(())
    }

    /// What a fresh load needs: a first silent packet, and the stream's HDR metadata.
    fn after_load(&self, state: &mut State) {
        state.loaded = true;
        // Prime the audio pipeline with one silent frame, as ss4s does.
        match state.audio_mode {
            AudioMode::Pcm { channels } => {
                let mut silence = vec![0u8; usize::from(channels) * 2];
                // SAFETY: a buffer of the stated size.
                unsafe {
                    (self.api.audio_play)(silence.as_mut_ptr().cast(), silence.len() as u32, 0)
                };
            }
            AudioMode::Opus { channels: 6 } => {
                let mut silence = OPUS_EMPTY_642;
                // SAFETY: a valid 15-byte silent 6-channel Opus packet.
                unsafe {
                    (self.api.audio_play)(silence.as_mut_ptr().cast(), silence.len() as u32, 0)
                };
            }
            AudioMode::Opus { .. } => {}
        }
        if let (Some(hdr), Some(set)) = (
            *state.hdr.get_mut().unwrap_or_else(|p| p.into_inner()),
            self.api.set_hdr_info,
        ) {
            // SAFETY: after a load, as the header asks.
            unsafe { set(hdr) };
        }
    }

    /// Loads the running stream's media once more, for a TV that stopped taking its frames: another
    /// app had the decoder. After an `Err` nothing is loaded and the next call tries again; `Ok(false)` when
    /// the stream of `generation` is over.
    pub fn load_again(&self, generation: u64, on_loaded: impl FnOnce()) -> Result<bool, String> {
        let mut state = self.write_for_load()?;
        if generation == 0 || state.load_gen != generation {
            return Ok(false);
        }
        self.reload_same(&mut state)?;
        on_loaded();
        Ok(true)
    }

    /// Loads the same picture and sound again. In a running stream the audio renderer keeps sending
    /// what the first load took, and Opus played as PCM is loud noise: no fallbacks here.
    fn reload_same(&self, state: &mut State) -> Result<(), String> {
        if state.loaded {
            // SAFETY: plain call; NDL tolerates an unload of what it loaded.
            unsafe { (self.api.unload)() };
            state.loaded = false;
        }
        let mut info = Self::build_data_info(state.video, state.audio_mode);
        self.try_load(state, &mut info)?;
        self.after_load(state);
        Ok(())
    }

    /// Reloads with another audio channel count when the stream's differs from the load's.
    #[cfg(test)]
    pub fn ensure_channels(&self, generation: u64, channels: u8) -> Result<bool, String> {
        self.ensure_channels_then(generation, channels, || {})
    }

    /// Reloads with the preferred audio mode for `channels` and runs `on_reloaded` while still
    /// holding the exclusive write lock so the video decoder sees `need_idr` before feeding a P-frame.
    pub fn ensure_channels_then(
        &self,
        generation: u64,
        channels: u8,
        on_reloaded: impl FnOnce(),
    ) -> Result<bool, String> {
        let mut state = self.write_for_load()?;
        if !state.loaded
            || generation == 0
            || state.load_gen != generation
            || state.requested_channels == channels
        {
            return Ok(false);
        }
        state.requested_channels = channels;
        state.audio_mode = Self::preferred_audio_mode(channels);
        self.reload(&mut state)?;
        on_reloaded();
        Ok(true)
    }

    /// Reloads into an explicit [`AudioMode`] (for example when falling back from Opus to PCM)
    /// while holding the exclusive write lock.
    pub fn ensure_audio_mode_then(
        &self,
        generation: u64,
        mode: AudioMode,
        on_reloaded: impl FnOnce(),
    ) -> Result<bool, String> {
        let mut state = self.write_for_load()?;
        if !state.loaded
            || generation == 0
            || state.load_gen != generation
            || state.audio_mode == mode
        {
            return Ok(false);
        }
        state.audio_mode = mode;
        self.reload(&mut state)?;
        on_reloaded();
        Ok(true)
    }

    #[cfg(test)]
    pub fn play_video(&self, data: &[u8]) -> Result<(), String> {
        self.play_video_checked(data, || true).map(|_| ())
    }

    /// Submits a video frame while holding the shared read lock, checking `allow` under the lock
    /// so a concurrent reload's `need_idr` flag cannot be bypassed by an in-flight P-frame.
    /// Returns `Ok(false)` when `allow` declines submission without touching NDL.
    pub fn play_video_checked(
        &self,
        data: &[u8],
        allow: impl FnOnce() -> bool,
    ) -> Result<bool, String> {
        // Hold the read lock across NDL_DirectVideoPlay so unload/reload cannot tear down NDL mid-call.
        let state = self.read();
        if !state.loaded {
            return Err("not loaded".into());
        }
        if !allow() {
            return Ok(false);
        }
        let Ok(len) = u32::try_from(data.len()) else {
            return Err("video frame too large".into());
        };
        // Pass pts = 0 (free-run immediate playback, as ss4s/ndl-webos5 does) so webOS uMediaServer
        // does not engage A/V sync buffering (40–120 ms of hidden queue lag at 4K120).
        // SAFETY: NDL reads `len` bytes and copies them before returning.
        let rc = unsafe { (self.api.video_play)(data.as_ptr().cast_mut().cast(), len, 0) };
        if rc != 0 {
            return Err(self.error());
        }
        Ok(true)
    }

    /// Whether this NDL runtime exposes `NDL_DirectVideoGetRenderBufferLength`.
    pub fn has_render_buffer(&self) -> bool {
        self.api.render_buffer_length.is_some()
    }

    /// The original statistics probe for streams without a phase sampler.
    pub fn render_buffer(&self) -> Option<i32> {
        self.query_render_buffer(&self.read())
    }

    fn query_render_buffer(&self, state: &RwLockReadGuard<'_, State>) -> Option<i32> {
        let get = self.api.render_buffer_length?;
        if !state.loaded {
            return None;
        }
        let mut length: c_int = 0;
        // SAFETY: NDL writes one int while the load stays pinned by the read lock.
        (unsafe { get(&mut length) } == 0).then_some(length.max(0))
    }

    /// The fallback probe and phase sampler never wait for each other.
    pub fn render_buffer_for(&self, generation: u64) -> Option<i32> {
        let mut query = self.queue_read.try_lock().ok()?;
        if query.active.is_some() {
            return None;
        }
        let state = self.state.try_read().ok()?;
        if !state.loaded || generation != state.load_gen {
            return None;
        }
        let id = state.load_gen;
        query.active = Some(id);
        drop(query);
        let result = self.query_render_buffer(&state);
        drop(state);
        let mut query = self.queue_read.lock().unwrap_or_else(|p| p.into_inner());
        query.active = None;
        self.queue_idle.notify_all();
        if std::mem::take(&mut query.unload_when_done) {
            drop(query);
            self.unload_generation(id);
            return None;
        }
        result
    }

    /// The sampler can be inside an uninterruptible TV call when stop times out.
    /// Leave that load pinned. Its last reader unloads it on return, unless superseded.
    pub fn unload_after_query(&self, generation: u64) {
        let mut query = self.queue_read.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(active) = query.active {
            if active == generation {
                query.unload_when_done = true;
            }
            return;
        }
        self.unload_generation(generation);
    }

    pub fn play_audio(&self, pcm: &[i16]) -> Result<(), String> {
        // Hold the read lock across NDL_DirectAudioPlay so unload/reload cannot tear down NDL mid-call.
        let state = self.read();
        if !state.loaded {
            return Err("not loaded".into());
        }
        let Ok(bytes) = u32::try_from(std::mem::size_of_val(pcm)) else {
            return Err("audio buffer too large".into());
        };
        // Pass pts = 0 to match video free-run playback without uMediaServer A/V sync buffering.
        // SAFETY: as in `play_video`.
        let rc = unsafe { (self.api.audio_play)(pcm.as_ptr().cast_mut().cast(), bytes, 0) };
        if rc != 0 {
            return Err(self.error());
        }
        Ok(())
    }

    /// Submits an encoded Opus audio packet to NDL's hardware Opus plane.
    pub fn play_audio_bytes(&self, data: &[u8]) -> Result<(), String> {
        let state = self.read();
        if !state.loaded {
            return Err("not loaded".into());
        }
        let Ok(len) = u32::try_from(data.len()) else {
            return Err("audio packet too large".into());
        };
        // SAFETY: NDL reads `len` bytes before returning.
        let rc = unsafe { (self.api.audio_play)(data.as_ptr().cast_mut().cast(), len, 0) };
        if rc != 0 {
            return Err(self.error());
        }
        Ok(())
    }

    /// HDR10 metadata for the picture, or `None` when the stream leaves HDR (which reloads).
    /// Ignored if `generation` does not match the currently loaded stream generation.
    pub fn set_hdr_generation(&self, generation: u64, hdr: Option<HdrInfo>) {
        let _ = self.set_hdr_generation_then(generation, hdr, || {});
    }

    /// As [`Self::set_hdr_generation`] for a picture that is nothing without HDR10: `Err` when the TV
    /// did not take the metadata for this load.
    pub fn start_hdr(&self, generation: u64, hdr: HdrInfo) -> Result<(), String> {
        self.set_hdr_generation(generation, Some(hdr));
        let state = self.read();
        let taken = *state.hdr.lock().unwrap_or_else(|p| p.into_inner());
        if self.supports_hdr_info() && state.load_gen == generation && taken == Some(hdr) {
            Ok(())
        } else {
            Err("the TV did not take the HDR10 metadata".to_owned())
        }
    }

    /// Applies HDR10 metadata (`Some`) under the shared read lock so `play_video`/`play_audio`
    /// never stall behind metadata updates. Leaving HDR (`None`) reloads NDL under the write lock
    /// and invokes `on_reloaded` before unlocking so `need_idr` is published atomically. `Err` when
    /// that reload was refused: nothing is loaded then, so no picture or sound plays any more.
    pub fn set_hdr_generation_then(
        &self,
        generation: u64,
        hdr: Option<HdrInfo>,
        on_reloaded: impl FnOnce(),
    ) -> Result<(), String> {
        if let Some(info) = hdr {
            let state = self.read();
            if !state.loaded || generation == 0 || state.load_gen != generation {
                return Ok(());
            }
            let mut current = state.hdr.lock().unwrap_or_else(|p| p.into_inner());
            if *current == Some(info) {
                return Ok(());
            }
            if let Some(set) = self.api.set_hdr_info {
                // SAFETY: after a load, pinned by the shared read lock.
                if unsafe { set(info) } != 0 {
                    logf!("ndl: the TV refused the HDR metadata: {}", self.error());
                    return Ok(());
                }
            }
            *current = Some(info);
            return Ok(());
        }
        let mut state = self.write_for_load()?;
        if generation == 0 || state.load_gen != generation {
            return Ok(());
        }
        let had = state
            .hdr
            .get_mut()
            .unwrap_or_else(|p| p.into_inner())
            .take()
            .is_some();
        // Without a load there is nothing to reload; `load_again` then starts without HDR.
        if had && state.loaded {
            self.reload_same(&mut state)?;
            on_reloaded();
        }
        Ok(())
    }

    /// Unloads NDL only if `generation` is still the active load generation, so an older
    /// session's teardown cannot unload a newly reconnected stream.
    pub fn unload_generation(&self, generation: u64) -> bool {
        let mut state = self.write();
        if generation == 0 || state.load_gen != generation {
            return false;
        }
        // The stream is over: nothing loads for its generation again.
        state.load_gen = state.load_gen.wrapping_add(1).max(1);
        *state.hdr.get_mut().unwrap_or_else(|p| p.into_inner()) = None;
        if state.loaded {
            // SAFETY: plain call.
            unsafe { (self.api.unload)() };
            state.loaded = false;
            return true;
        }
        false
    }

    /// Unloads any active media load and calls `NDL_DirectMediaQuit` if NDL was initialised.
    pub fn quit(&self) -> bool {
        // Process exit must never tear down SDL beneath an in-flight NDL call.
        let Ok(mut state) = self.state.try_write() else {
            return false;
        };
        state.load_gen = state.load_gen.wrapping_add(1).max(1);
        *state.hdr.get_mut().unwrap_or_else(|p| p.into_inner()) = None;
        if state.loaded {
            // SAFETY: plain call; unload before quitting NDL.
            unsafe { (self.api.unload)() };
            state.loaded = false;
        }
        if state.initialized {
            if let Some(quit) = self.api.quit {
                // SAFETY: plain call; called once on exit before SDL_Quit.
                unsafe { quit() };
            }
            state.initialized = false;
        }
        true
    }
}

/// The legacy NDL v1 path (webOS 4 and earlier): video only, H.264 up to what the TV's decoder
/// takes (`decoder_limit`), opened per stream and closed with it, as the webOS 4.4 fork streams.
/// Audio does not go through here; the legacy renderer decodes Opus in software and plays stereo
/// through SDL (`media.rs`).
///
/// Signatures follow the v1 exports the LG 65UK6500 (webOS 4.4.3) carries: init takes a
/// resource callback, video opens on its own with an area, and play takes no timestamp.
pub struct LegacyNdl {
    _lib: Option<Library>,
    init: unsafe extern "C" fn(*const c_char, Option<extern "C" fn(*const c_char)>) -> c_int,
    quit: unsafe extern "C" fn() -> c_int,
    get_error: unsafe extern "C" fn() -> *const c_char,
    set_app_state: Option<unsafe extern "C" fn(c_int) -> c_int>,
    video_open: unsafe extern "C" fn(*mut LegacyVideoInfo) -> c_int,
    video_close: unsafe extern "C" fn() -> c_int,
    video_set_area: unsafe extern "C" fn(c_int, c_int, c_int, c_int) -> c_int,
    video_play: unsafe extern "C" fn(*mut c_void, u32) -> c_int,
    /// Play that reports each picture back, as SS4S plays on webOS 4 (`webos4/ndl_video.c`).
    reports: Option<PictureReports>,
    /// Runs between NDL's start and each open of the video plane ([`vdec_guard::open`]).
    before_open: fn(Option<&Library>),
    state: Mutex<LegacyState>,
}

#[derive(Clone, Copy)]
struct PictureReports {
    set_callback: unsafe extern "C" fn(Option<extern "C" fn(u64)>) -> c_int,
    /// The number at the end comes back in the callback.
    play: unsafe extern "C" fn(*const c_void, u32, u64) -> c_int,
}

#[derive(Default)]
struct LegacyState {
    initialized: bool,
    picture: Option<LegacyPicture>,
    /// Monotonic token for the currently open legacy stream so a stale worker's
    /// cleanup or frame submission cannot interfere with a newer stream's video plane.
    owner: Option<u64>,
    next_owner: u64,
    /// This stream's pictures are played with [`PictureReports`].
    reporting: bool,
}

#[derive(Clone, Copy)]
struct LegacyPicture {
    width: i32,
    height: i32,
    area: (i32, i32, i32, i32),
}

#[repr(C)]
struct LegacyVideoInfo {
    width: c_int,
    height: c_int,
    /// 1 is H.264 (`NDL_VIDEO_TYPE_H264`) in the v1 header.
    source: c_int,
}

/// Set by NDL's resource callback when the TV takes the video plane away (another app, a
/// system overlay); the active legacy decoder surfaces a visible failure and closes its plane.
static RESOURCE_RELEASED: AtomicBool = AtomicBool::new(false);

extern "C" fn resource_released(_: *const c_char) {
    RESOURCE_RELEASED.store(true, Ordering::Release);
}

/// Negative while waiting, positive once shown. A callback can outlive its plane.
/// Only the lower half of its nonzero token is reliable, as in SS4S's callback.
static PICTURE_OWNER: AtomicI64 = AtomicI64::new(0);

extern "C" fn picture_shown(owner: u64) {
    let token = i64::from(owner as u32);
    let _ = PICTURE_OWNER.compare_exchange(-token, token, Ordering::Release, Ordering::Relaxed);
}

/// The app can check a reporting plane without waiting for a blocked video play call.
pub fn picture_reported(owner: u64) -> bool {
    PICTURE_OWNER.load(Ordering::Acquire) == i64::from(owner as u32)
}

impl LegacyNdl {
    fn bind(lib: &Library) -> Result<Self, String> {
        // SAFETY: the NDL v1 exports, with the signatures documented above.
        unsafe {
            macro_rules! need {
                ($sym:literal) => {
                    *lib.get($sym)
                        .map_err(|e| format!("NDL v1 lacks {}: {e}", stringify!($sym)))?
                };
            }
            Ok(Self {
                init: need!(b"NDL_DirectMediaInit\0"),
                quit: need!(b"NDL_DirectMediaQuit\0"),
                get_error: need!(b"NDL_DirectMediaGetError\0"),
                set_app_state: lib.get(b"NDL_DirectMediaSetAppState\0").ok().map(|f| *f),
                video_open: need!(b"NDL_DirectVideoOpen\0"),
                video_close: need!(b"NDL_DirectVideoClose\0"),
                video_set_area: need!(b"NDL_DirectVideoSetArea\0"),
                video_play: need!(b"NDL_DirectVideoPlay\0"),
                reports: lib
                    .get(b"NDL_DirectVideoSetCallback\0")
                    .and_then(|set| Ok((set, lib.get(b"NDL_DirectVideoPlayWithCallback\0")?)))
                    .ok()
                    .map(|(set_callback, play)| PictureReports {
                        set_callback: *set_callback,
                        play: *play,
                    }),
                before_open: vdec_guard::open,
                state: Mutex::new(LegacyState::default()),
                _lib: None,
            })
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, LegacyState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// NDL's own error text. Callers hold the state lock, so the shared buffer cannot be
    /// overwritten between the failing call and copying the string.
    fn error(&self) -> String {
        // SAFETY: returns a NUL-terminated string owned by NDL, or null.
        let text = unsafe { (self.get_error)() };
        if text.is_null() {
            "unknown error".to_owned()
        } else {
            // SAFETY: as above.
            unsafe { CStr::from_ptr(text) }
                .to_string_lossy()
                .into_owned()
        }
    }

    /// Whether the TV took the video plane away from `owner`'s running stream.
    pub fn resource_lost(&self, owner: u64) -> bool {
        let state = self.lock();
        state.owner == Some(owner) && RESOURCE_RELEASED.load(Ordering::Acquire)
    }

    /// Whether the TV can say that it shows a stream's pictures.
    pub fn reports_pictures(&self) -> bool {
        self.reports.is_some()
    }

    /// Whether the TV has reported a picture of `owner`'s stream; `None` if the stream was opened
    /// without `report` or the TV refused to report.
    pub fn shows_pictures(&self, owner: u64) -> Option<bool> {
        let state = self.lock();
        (state.owner == Some(owner) && state.reporting).then(|| picture_reported(owner))
    }

    /// Whether the TV opens a 1080p picture. Asked after it refused a larger one: if it opens
    /// neither, the size was not the reason.
    pub fn opens_1080p(&self, app_id: &str) -> bool {
        self.open_video(app_id, 1920, 1080, (0, 0, 1920, 1080), false)
            .inspect(|&owner| self.close_video_if_owner(owner))
            .is_ok()
    }

    /// Starts NDL v1 and opens the video plane for a picture of this size, drawn in `area`
    /// (x, y, width, height on the TV's 1920x1080 plane). One stream at a time: a previous
    /// open is closed first. With `report` the TV tells what it shows ([`Self::shows_pictures`]).
    /// Returns a unique ownership token for subsequent calls.
    pub fn open_video(
        &self,
        app_id: &str,
        width: i32,
        height: i32,
        area: (i32, i32, i32, i32),
        report: bool,
    ) -> Result<u64, String> {
        let picture = LegacyPicture {
            width,
            height,
            area,
        };
        self.open_locked(&mut self.lock(), app_id, picture, report)
    }

    /// Keep ownership checks and the entire restart under one lock. A late decoder worker
    /// must never close a newer plane or take back one the TV has reclaimed.
    pub fn reopen_video(&self, owner: u64, app_id: &str) -> Result<Option<u64>, String> {
        let mut state = self.lock();
        let Some(picture) = state.picture.filter(|_| state.owner == Some(owner)) else {
            return Ok(None);
        };
        if RESOURCE_RELEASED.load(Ordering::Acquire) {
            return Ok(None);
        }
        // Register the callback again for the new plane, even if the first registration failed.
        self.open_locked(&mut state, app_id, picture, true)
            .map(Some)
    }

    fn open_locked(
        &self,
        state: &mut LegacyState,
        app_id: &str,
        picture: LegacyPicture,
        report: bool,
    ) -> Result<u64, String> {
        self.close_locked(state);
        RESOURCE_RELEASED.store(false, Ordering::Release);
        let id = std::env::var("APPID").unwrap_or_else(|_| app_id.to_owned());
        let id = CString::new(id).unwrap_or_default();
        // SAFETY: a valid C string and a plain callback; NDL copies the id.
        if unsafe { (self.init)(id.as_ptr(), Some(resource_released)) } != 0 {
            return Err(format!("NDL v1 could not start: {}", self.error()));
        }
        state.initialized = true;
        if let Some(set_state) = self.set_app_state {
            // SAFETY: plain call; 0 is the foreground state the fork streams with.
            unsafe { set_state(0) };
        }
        (self.before_open)(self._lib.as_ref());
        let mut info = LegacyVideoInfo {
            width: picture.width,
            height: picture.height,
            source: 1,
        };
        // SAFETY: `info` is a complete v1 VideoInfo.
        if unsafe { (self.video_open)(&mut info) } != 0 {
            let message = format!("The TV's decoder refused the stream: {}", self.error());
            self.close_locked(state);
            return Err(message);
        }
        state.picture = Some(picture);
        state.next_owner = state.next_owner.wrapping_add(1);
        if state.next_owner as u32 == 0 {
            state.next_owner += 1;
        }
        let owner = state.next_owner;
        state.owner = Some(owner);
        state.reporting = false;
        if let Some(reports) = self.reports.filter(|_| report) {
            PICTURE_OWNER.store(-i64::from(owner as u32), Ordering::Release);
            // SAFETY: a plain callback that only stores a number; NDL v1 wants it after the open.
            state.reporting = unsafe { (reports.set_callback)(Some(picture_shown)) } == 0;
            if !state.reporting {
                logf!(
                    "ndl v1: DirectVideoSetCallback: {}; the TV can't say what it shows",
                    self.error()
                );
            }
        }
        let (x, y, w, h) = picture.area;
        // SAFETY: plain call with the area on the 1080p plane.
        if unsafe { (self.video_set_area)(x, y, w, h) } != 0 {
            logf!("ndl v1: DirectVideoSetArea: {}", self.error());
        }
        Ok(owner)
    }

    /// Hands one frame to the decoder if `owner` still owns the open plane. Holds the state lock
    /// across the call, which blocks while NDL is full, so a concurrent close cannot tear the
    /// plane down mid-frame.
    pub fn play_video(&self, owner: u64, data: &[u8]) -> Result<(), String> {
        let state = self.lock();
        if state.owner != Some(owner) {
            return Err("not open".into());
        }
        let (picture, size) = (data.as_ptr(), data.len() as u32);
        let rc = match self.reports.filter(|_| state.reporting) {
            // SAFETY: NDL reads `size` bytes and copies them before returning.
            Some(reports) => unsafe { (reports.play)(picture.cast(), size, owner) },
            // SAFETY: as above.
            None => unsafe { (self.video_play)(picture.cast_mut().cast(), size) },
        };
        if rc != 0 {
            return Err(self.error());
        }
        Ok(())
    }

    /// Closes the video plane only if `owner` is still the active stream, preventing a stale
    /// connect or teardown worker from closing a newer stream's video plane.
    pub fn close_video_if_owner(&self, owner: u64) {
        let mut state = self.lock();
        if state.owner == Some(owner) {
            self.close_locked(&mut state);
        }
    }

    /// Unconditionally closes the video plane and quits NDL v1 on process shutdown.
    pub fn close_video(&self) {
        let mut state = self.lock();
        self.close_locked(&mut state);
    }

    fn close_locked(&self, state: &mut LegacyState) {
        state.owner = None;
        if state.picture.take().is_some() {
            // SAFETY: plain call; the plane was opened by `open_video`.
            unsafe { (self.video_close)() };
        }
        if state.initialized {
            // SAFETY: plain call, once per init.
            unsafe { (self.quit)() };
            state.initialized = false;
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};

    pub static LOAD_CALLS: AtomicUsize = AtomicUsize::new(0);
    pub static LAST_AUDIO_TYPE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
    pub static REJECT_LOAD: AtomicBool = AtomicBool::new(false);
    pub static REJECT_OPUS_LOAD: AtomicBool = AtomicBool::new(false);
    pub static REJECT_PCM_6CH_LOAD: AtomicBool = AtomicBool::new(false);
    pub static UNLOAD_CALLS: AtomicUsize = AtomicUsize::new(0);
    pub static QUIT_CALLS: AtomicUsize = AtomicUsize::new(0);
    pub static HDR_CALLS: AtomicUsize = AtomicUsize::new(0);
    pub static REJECT_HDR: AtomicBool = AtomicBool::new(false);
    pub static FRAME_DROP_THRESHOLD_CALLS: AtomicUsize = AtomicUsize::new(0);
    pub static LAST_FRAME_DROP_THRESHOLD: AtomicI32 = AtomicI32::new(0);
    pub static LOADS_WITH_THRESHOLD: AtomicUsize = AtomicUsize::new(0);
    pub static REJECT_FRAME_DROP_THRESHOLD: AtomicBool = AtomicBool::new(false);
    pub static VIDEO_PLAY_CALLS: AtomicUsize = AtomicUsize::new(0);
    pub static VIDEO_FAIL: AtomicBool = AtomicBool::new(false);
    pub static VIDEO_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
    pub static UNLOAD_SAW_VIDEO_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
    pub static BLOCK_VIDEO: AtomicBool = AtomicBool::new(false);
    pub static RENDER_BUFFER_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
    pub static UNLOAD_SAW_RENDER_BUFFER_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
    pub static BLOCK_RENDER_BUFFER: AtomicBool = AtomicBool::new(false);
    pub static TIMED_PLAY: AtomicBool = AtomicBool::new(false);

    // Serialize tests that touch the static fake-NDL counters.
    pub static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    unsafe extern "C" fn fake_init(_id: *const c_char) -> c_int {
        0
    }
    unsafe extern "C" fn fake_quit() -> c_int {
        LAST_FRAME_DROP_THRESHOLD.store(0, Ordering::SeqCst);
        QUIT_CALLS.fetch_add(1, Ordering::SeqCst);
        0
    }
    unsafe extern "C" fn fake_get_error() -> *const c_char {
        c"fake error".as_ptr()
    }
    /// The TV's player tells `event` to the callback of the last load.
    pub fn player_says(event: c_int, value: i64) {
        let callback = *CALLBACK.lock().unwrap_or_else(|p| p.into_inner());
        callback.expect("no load")(event, value, c"".as_ptr());
    }
    static CALLBACK: std::sync::Mutex<Option<LoadCallback>> = std::sync::Mutex::new(None);

    unsafe extern "C" fn fake_load(info: *mut DataInfo, cb: Option<LoadCallback>) -> c_int {
        LOAD_CALLS.fetch_add(1, Ordering::SeqCst);
        // Consume the setting so a missed call can't hide behind an earlier load.
        if LAST_FRAME_DROP_THRESHOLD.swap(0, Ordering::SeqCst) == 3 {
            LOADS_WITH_THRESHOLD.fetch_add(1, Ordering::SeqCst);
        }
        *CALLBACK.lock().unwrap_or_else(|p| p.into_inner()) = cb;
        // SAFETY: `info` is a live `DataInfo` passed by `Ndl::try_load`.
        let audio_kind = unsafe { (*info).audio.kind };
        LAST_AUDIO_TYPE.store(audio_kind, Ordering::SeqCst);
        if REJECT_LOAD.load(Ordering::SeqCst) {
            return -1;
        }
        if REJECT_OPUS_LOAD.load(Ordering::SeqCst) && audio_kind == AUDIO_OPUS {
            return -1;
        }
        if REJECT_PCM_6CH_LOAD.load(Ordering::SeqCst) && audio_kind == AUDIO_PCM {
            // SAFETY: `audio_kind == AUDIO_PCM` selects the `pcm` union variant.
            let mode_ptr = unsafe { (*info).audio.pcm.channel_mode };
            if !mode_ptr.is_null() {
                // SAFETY: `channel_mode` is a static C string from `build_data_info`.
                if unsafe { CStr::from_ptr(mode_ptr) } == MODE_6CH {
                    return -1;
                }
            }
        }
        0
    }
    unsafe extern "C" fn fake_unload() -> c_int {
        if VIDEO_IN_FLIGHT.load(Ordering::SeqCst) > 0 {
            UNLOAD_SAW_VIDEO_IN_FLIGHT.store(true, Ordering::SeqCst);
        }
        if RENDER_BUFFER_IN_FLIGHT.load(Ordering::SeqCst) > 0 {
            UNLOAD_SAW_RENDER_BUFFER_IN_FLIGHT.store(true, Ordering::SeqCst);
        }
        // Real NDL's `DMPlayer::Unload` clears the stored frame-drop threshold.
        LAST_FRAME_DROP_THRESHOLD.store(0, Ordering::SeqCst);
        UNLOAD_CALLS.fetch_add(1, Ordering::SeqCst);
        0
    }
    unsafe extern "C" fn fake_video_play(_data: *mut c_void, _len: u32, pts: i64) -> c_int {
        TIMED_PLAY.fetch_or(pts != 0, Ordering::SeqCst);
        VIDEO_PLAY_CALLS.fetch_add(1, Ordering::SeqCst);
        VIDEO_IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
        while BLOCK_VIDEO.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        VIDEO_IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
        if VIDEO_FAIL.load(Ordering::SeqCst) {
            -1
        } else {
            0
        }
    }
    unsafe extern "C" fn fake_audio_play(_data: *mut c_void, _len: u32, pts: i64) -> c_int {
        TIMED_PLAY.fetch_or(pts != 0, Ordering::SeqCst);
        0
    }
    unsafe extern "C" fn fake_set_hdr(_hdr: HdrInfo) -> c_int {
        HDR_CALLS.fetch_add(1, Ordering::SeqCst);
        if REJECT_HDR.load(Ordering::SeqCst) {
            -1
        } else {
            0
        }
    }
    unsafe extern "C" fn fake_set_frame_drop_threshold(threshold: c_int) -> c_int {
        FRAME_DROP_THRESHOLD_CALLS.fetch_add(1, Ordering::SeqCst);
        if REJECT_FRAME_DROP_THRESHOLD.load(Ordering::SeqCst) {
            return -1;
        }
        LAST_FRAME_DROP_THRESHOLD.store(threshold, Ordering::SeqCst);
        0
    }
    unsafe extern "C" fn fake_render_buffer(out: *mut c_int) -> c_int {
        RENDER_BUFFER_IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
        while BLOCK_RENDER_BUFFER.load(Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        RENDER_BUFFER_IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
        // SAFETY: `out` points to a valid `c_int`.
        unsafe { *out = 2 };
        0
    }

    /// The widest picture the fake older TV opens; 0 opens none.
    pub static LEGACY_OPENS: AtomicI32 = AtomicI32::new(0);
    pub static LEGACY_PLAY_FAIL: AtomicBool = AtomicBool::new(false);

    pub fn report_picture(owner: u64) {
        picture_shown(owner);
    }

    pub fn legacy_without_reports() -> LegacyNdl {
        LegacyNdl {
            reports: None,
            ..fake_legacy(1920)
        }
    }

    unsafe extern "C" fn legacy_init(
        _: *const c_char,
        _: Option<extern "C" fn(*const c_char)>,
    ) -> c_int {
        0
    }
    unsafe extern "C" fn legacy_open(info: *mut LegacyVideoInfo) -> c_int {
        // SAFETY: `info` is a live `LegacyVideoInfo` passed by `LegacyNdl::open_video`.
        let width = unsafe { (*info).width };
        -c_int::from(width > LEGACY_OPENS.load(Ordering::SeqCst))
    }
    unsafe extern "C" fn legacy_close() -> c_int {
        0
    }
    unsafe extern "C" fn legacy_area(_: c_int, _: c_int, _: c_int, _: c_int) -> c_int {
        0
    }
    unsafe extern "C" fn legacy_play(_: *mut c_void, _: u32) -> c_int {
        -c_int::from(LEGACY_PLAY_FAIL.load(Ordering::SeqCst))
    }
    unsafe extern "C" fn legacy_set_callback(_: Option<extern "C" fn(u64)>) -> c_int {
        0
    }
    unsafe extern "C" fn legacy_reported_play(_: *const c_void, _: u32, _: u64) -> c_int {
        -c_int::from(LEGACY_PLAY_FAIL.load(Ordering::SeqCst))
    }

    /// An older TV that opens pictures up to [`LEGACY_OPENS`] wide and reports none of them.
    pub fn fake_legacy(opens: i32) -> LegacyNdl {
        LEGACY_OPENS.store(opens, Ordering::SeqCst);
        LEGACY_PLAY_FAIL.store(false, Ordering::SeqCst);
        LegacyNdl {
            _lib: None,
            init: legacy_init,
            quit: fake_quit,
            get_error: fake_get_error,
            set_app_state: None,
            video_open: legacy_open,
            video_close: legacy_close,
            video_set_area: legacy_area,
            video_play: legacy_play,
            reports: Some(PictureReports {
                set_callback: legacy_set_callback,
                play: legacy_reported_play,
            }),
            before_open: |_| {},
            state: Mutex::new(LegacyState::default()),
        }
    }

    pub fn fake_ndl() -> Ndl {
        LOAD_CALLS.store(0, Ordering::SeqCst);
        LAST_AUDIO_TYPE.store(0, Ordering::SeqCst);
        REJECT_LOAD.store(false, Ordering::SeqCst);
        REJECT_OPUS_LOAD.store(false, Ordering::SeqCst);
        REJECT_PCM_6CH_LOAD.store(false, Ordering::SeqCst);
        UNLOAD_CALLS.store(0, Ordering::SeqCst);
        QUIT_CALLS.store(0, Ordering::SeqCst);
        HDR_CALLS.store(0, Ordering::SeqCst);
        REJECT_HDR.store(false, Ordering::SeqCst);
        FRAME_DROP_THRESHOLD_CALLS.store(0, Ordering::SeqCst);
        LAST_FRAME_DROP_THRESHOLD.store(0, Ordering::SeqCst);
        LOADS_WITH_THRESHOLD.store(0, Ordering::SeqCst);
        REJECT_FRAME_DROP_THRESHOLD.store(false, Ordering::SeqCst);
        VIDEO_PLAY_CALLS.store(0, Ordering::SeqCst);
        VIDEO_FAIL.store(false, Ordering::SeqCst);
        VIDEO_IN_FLIGHT.store(0, Ordering::SeqCst);
        UNLOAD_SAW_VIDEO_IN_FLIGHT.store(false, Ordering::SeqCst);
        BLOCK_VIDEO.store(false, Ordering::SeqCst);
        RENDER_BUFFER_IN_FLIGHT.store(0, Ordering::SeqCst);
        UNLOAD_SAW_RENDER_BUFFER_IN_FLIGHT.store(false, Ordering::SeqCst);
        BLOCK_RENDER_BUFFER.store(false, Ordering::SeqCst);
        TIMED_PLAY.store(false, Ordering::SeqCst);
        Ndl::from_api(Api {
            _lib: None,
            init: fake_init,
            quit: Some(fake_quit),
            get_error: fake_get_error,
            load: fake_load,
            unload: fake_unload,
            video_play: fake_video_play,
            audio_play: fake_audio_play,
            set_hdr_info: Some(fake_set_hdr),
            set_frame_drop_threshold: Some(fake_set_frame_drop_threshold),
            render_buffer_length: Some(fake_render_buffer),
            audio_support_multichannel: None,
            has_register_callback: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Barrier};

    #[test]
    fn each_load_waits_for_its_own_answer() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let ndl = fake_ndl();
        ndl.load(1920, 1080, VIDEO_H265, 2).expect("load");
        assert!(!ndl.load_confirmed());
        // Other events are not the answer.
        player_says(0x17, 0);
        assert!(!ndl.load_confirmed());
        player_says(PLAYER_LOADED, 0);
        assert!(ndl.load_confirmed());
        player_says(PLAYER_ERROR, 600);
        assert_eq!(ndl.take_player_error(), Some(600));
        assert_eq!(ndl.take_player_error(), None);
        player_says(PLAYER_ERROR, 0);
        ndl.load(1920, 1080, VIDEO_H265, 2).expect("load");
        assert!(!ndl.load_confirmed());
        assert_eq!(ndl.take_player_error(), None);
    }

    #[test]
    fn stuck_query_defers_unload_and_cannot_reach_a_new_or_closed_load() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let ndl = std::sync::Arc::new(fake_ndl());
        ndl.init("test").unwrap();
        let id = ndl.load(1920, 1080, VIDEO_H265, 2).unwrap();
        BLOCK_RENDER_BUFFER.store(true, Ordering::SeqCst);
        let reader = ndl.clone();
        let worker = std::thread::spawn(move || reader.render_buffer_for(id));
        let start = std::time::Instant::now();
        while RENDER_BUFFER_IN_FLIGHT.load(Ordering::SeqCst) == 0 {
            assert!(start.elapsed() < std::time::Duration::from_secs(2));
            std::thread::yield_now();
        }
        assert_eq!(ndl.render_buffer_for(id), None);
        let before = std::time::Instant::now();
        assert!(
            ndl.load_again(id, || panic!("reloaded while pinned"))
                .is_err()
        );
        assert!(before.elapsed() < std::time::Duration::from_secs(2));
        ndl.unload_after_query(id);
        assert!(!ndl.quit());
        assert!(ndl.load(1920, 1080, VIDEO_H265, 2).is_err());
        assert_eq!(UNLOAD_CALLS.load(Ordering::SeqCst), 0);
        BLOCK_RENDER_BUFFER.store(false, Ordering::SeqCst);
        assert_eq!(worker.join().unwrap(), None);
        assert_eq!(UNLOAD_CALLS.load(Ordering::SeqCst), 1);
        let next = ndl.load(1920, 1080, VIDEO_H265, 2).unwrap();
        assert_eq!(ndl.render_buffer_for(id), None);
        assert_eq!(ndl.render_buffer_for(next), Some(2));
        assert!(ndl.quit());
        assert_eq!(ndl.render_buffer_for(next), None);
    }

    #[test]
    fn quit_unloads_active_media_and_calls_direct_media_quit_once() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let ndl = fake_ndl();
        ndl.init("com.butterpollo.nightjar").expect("init");
        let _gen = ndl.load(1920, 1080, VIDEO_H265, 2).expect("load");
        assert_eq!(QUIT_CALLS.load(Ordering::SeqCst), 0);

        ndl.quit();
        assert_eq!(UNLOAD_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(QUIT_CALLS.load(Ordering::SeqCst), 1);

        // Idempotent: a second quit must not double-unload or double-quit.
        ndl.quit();
        assert_eq!(UNLOAD_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(QUIT_CALLS.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn unload_generation_is_noop_for_stale_stream_and_unloads_current() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let ndl = fake_ndl();

        let gen1 = ndl.load(1920, 1080, VIDEO_H265, 2).expect("load gen1");
        let gen2 = ndl.load(3840, 2160, VIDEO_H265, 2).expect("load gen2");
        assert!(gen2 > gen1);

        let unloads_before = UNLOAD_CALLS.load(Ordering::SeqCst);
        // Stale session 1 teardown must NOT unload session 2.
        assert!(!ndl.unload_generation(gen1));
        assert_eq!(UNLOAD_CALLS.load(Ordering::SeqCst), unloads_before);
        assert!(ndl.play_video(&[0u8; 8]).is_ok());

        // Matching session 2 teardown unloads once.
        assert!(ndl.unload_generation(gen2));
        assert_eq!(UNLOAD_CALLS.load(Ordering::SeqCst), unloads_before + 1);
        assert!(ndl.play_video(&[0u8; 8]).is_err());
        assert_eq!(ndl.render_buffer(), None);
    }

    #[test]
    fn load_resets_stale_hdr_metadata_before_new_sdr_stream() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let ndl = fake_ndl();

        let gen1 = ndl
            .load(3840, 2160, VIDEO_H265, 2)
            .expect("load HDR stream");
        let hdr = HdrInfo {
            max_display_mastering_luminance: 10_000_000,
            transfer_characteristics: 16,
            color_primaries: 9,
            matrix_coeffs: 9,
            ..Default::default()
        };
        ndl.set_hdr_generation(gen1, Some(hdr));
        assert_eq!(HDR_CALLS.load(Ordering::SeqCst), 1);

        // Next stream loads without explicit unload (e.g. interrupted stream) — must NOT re-apply HDR.
        let gen2 = ndl
            .load(1920, 1080, VIDEO_H264, 2)
            .expect("load SDR stream");
        assert!(gen2 > gen1);
        assert_eq!(
            HDR_CALLS.load(Ordering::SeqCst),
            1,
            "stale HDR must not be re-applied on new load"
        );
        assert!(ndl.read().hdr.lock().unwrap().is_none());
    }

    #[test]
    fn play_video_read_lock_blocks_concurrent_unload_while_allowing_audio_hdr_and_render_buffer() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let ndl = Arc::new(fake_ndl());
        let generation = ndl.load(1920, 1080, VIDEO_H265, 2).expect("load");
        BLOCK_VIDEO.store(true, Ordering::SeqCst);

        let started = Arc::new(Barrier::new(2));
        let ndl_video = Arc::clone(&ndl);
        let started_video = Arc::clone(&started);
        let video_thread = std::thread::spawn(move || {
            started_video.wait();
            ndl_video.play_video(&[1u8; 16]).expect("play_video");
        });

        started.wait();
        while VIDEO_IN_FLIGHT.load(Ordering::SeqCst) == 0 {
            std::thread::yield_now();
        }

        // Concurrent read-lock callers (play_audio, HDR metadata update, and render_buffer)
        // proceed without blocking on an in-flight play_video call.
        assert!(ndl.play_audio(&[0i16; 8]).is_ok());
        assert_eq!(ndl.render_buffer(), Some(2));
        ndl.set_hdr_generation(
            generation,
            Some(HdrInfo {
                transfer_characteristics: 16,
                ..Default::default()
            }),
        );
        assert_eq!(HDR_CALLS.load(Ordering::SeqCst), 1);

        // Unload (write lock) must wait until play_video finishes.
        let ndl_unload = Arc::clone(&ndl);
        let unload_thread = std::thread::spawn(move || ndl_unload.unload_generation(generation));
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(
            UNLOAD_CALLS.load(Ordering::SeqCst),
            0,
            "unload must wait for in-flight play_video"
        );

        BLOCK_VIDEO.store(false, Ordering::SeqCst);
        video_thread.join().expect("video join");
        assert!(unload_thread.join().expect("unload join"));
        assert!(!UNLOAD_SAW_VIDEO_IN_FLIGHT.load(Ordering::SeqCst));
        assert_eq!(UNLOAD_CALLS.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn leaving_hdr_never_changes_the_sound_a_running_stream_sends() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let ndl = fake_ndl();
        let generation = ndl.load(3840, 2160, VIDEO_H265, 6).expect("load");
        let opus = AudioMode::Opus { channels: 6 };
        assert_eq!(ndl.audio_mode(), opus);
        ndl.set_hdr_generation(generation, Some(HdrInfo::default()));

        // The TV takes no Opus now: an error, never PCM behind the renderer's back.
        REJECT_OPUS_LOAD.store(true, Ordering::SeqCst);
        assert!(
            ndl.set_hdr_generation_then(generation, None, || {})
                .is_err()
        );
        assert_eq!(ndl.audio_mode(), opus);

        REJECT_OPUS_LOAD.store(false, Ordering::SeqCst);
        assert_eq!(ndl.load_again(generation, || {}), Ok(true));
        assert_eq!(ndl.audio_mode(), opus);
        assert!(ndl.play_video(&[0u8; 8]).is_ok());
    }

    #[test]
    fn generation_zero_is_rejected_by_set_hdr_and_ensure_channels() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let ndl = fake_ndl();

        let gen1 = ndl.load(3840, 2160, VIDEO_H265, 2).expect("load stream");
        assert!(gen1 > 0);
        let loads_after_open = LOAD_CALLS.load(Ordering::SeqCst);

        let hdr = HdrInfo {
            max_display_mastering_luminance: 10_000_000,
            transfer_characteristics: 16,
            color_primaries: 9,
            matrix_coeffs: 9,
            ..Default::default()
        };

        // generation == 0 must NOT act as a wildcard for HDR or channel reload.
        ndl.set_hdr_generation(0, Some(hdr));
        assert_eq!(HDR_CALLS.load(Ordering::SeqCst), 0);
        assert!(ndl.read().hdr.lock().unwrap().is_none());

        assert_eq!(ndl.ensure_channels(0, 6), Ok(false));
        assert_eq!(LOAD_CALLS.load(Ordering::SeqCst), loads_after_open);
        assert_eq!(ndl.read().audio_mode.channels(), 2);

        // Valid generation applies HDR; generation == 0 must not clear it or reload.
        ndl.set_hdr_generation(gen1, Some(hdr));
        assert_eq!(HDR_CALLS.load(Ordering::SeqCst), 1);
        assert!(ndl.read().hdr.lock().unwrap().is_some());

        ndl.set_hdr_generation(0, None);
        assert!(ndl.read().hdr.lock().unwrap().is_some());
        assert_eq!(LOAD_CALLS.load(Ordering::SeqCst), loads_after_open);

        // Valid generation reloads audio channels as expected (6ch picks hardware Opus).
        assert_eq!(ndl.ensure_channels(gen1, 6), Ok(true));
        assert_eq!(ndl.audio_mode(), AudioMode::Opus { channels: 6 });
        assert_eq!(LAST_AUDIO_TYPE.load(Ordering::SeqCst), AUDIO_OPUS);
        assert_eq!(LOAD_CALLS.load(Ordering::SeqCst), loads_after_open + 1);
    }

    #[test]
    fn multichannel_is_available_even_when_pcm_probe_returns_non_3_and_opus_falls_back_to_pcm() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        unsafe extern "C" fn probe_returns_two(out: *mut c_int) -> c_int {
            // SAFETY: valid writable int from `multichannel`.
            unsafe { *out = 2 };
            0
        }
        let mut ndl = fake_ndl();
        ndl.api.audio_support_multichannel = Some(probe_returns_two);
        ndl.api.has_register_callback = true;

        // Even when the PCM probe reports 2 (OutputNotPassthrough / pre-load), 5.1 stays enabled.
        assert!(ndl.multichannel());

        // 6-channel load chooses NDL Opus (`AUDIO_OPUS = 3`).
        let gen1 = ndl.load(3840, 2160, VIDEO_H265, 6).expect("load 5.1 opus");
        assert!(gen1 > 0);
        assert_eq!(ndl.audio_mode(), AudioMode::Opus { channels: 6 });
        assert_eq!(LAST_AUDIO_TYPE.load(Ordering::SeqCst), AUDIO_OPUS);
        assert!(ndl.play_audio_bytes(&OPUS_EMPTY_642).is_ok());

        // If a firmware refuses Opus load, NDL falls back cleanly to PCM without failing the stream.
        REJECT_OPUS_LOAD.store(true, Ordering::SeqCst);
        let gen2 = ndl
            .load(3840, 2160, VIDEO_H265, 6)
            .expect("fallback to pcm");
        assert!(gen2 > gen1);
        assert_eq!(ndl.audio_mode(), AudioMode::Pcm { channels: 6 });
        assert_eq!(LAST_AUDIO_TYPE.load(Ordering::SeqCst), AUDIO_PCM);

        // Calling ensure_channels(gen2, 6) after load already fell back must NOT restart NDL again.
        let loads_before = LOAD_CALLS.load(Ordering::SeqCst);
        assert_eq!(ndl.ensure_channels(gen2, 6), Ok(false));
        assert_eq!(LOAD_CALLS.load(Ordering::SeqCst), loads_before);

        // If webOS 7+ firmware refuses BOTH 5.1 Opus and 6ch PCM, NDL falls all the way back to 2ch PCM.
        REJECT_PCM_6CH_LOAD.store(true, Ordering::SeqCst);
        let gen3 = ndl
            .load(3840, 2160, VIDEO_H265, 6)
            .expect("fallback to stereo pcm");
        assert!(gen3 > gen2);
        assert_eq!(ndl.audio_mode(), AudioMode::Pcm { channels: 2 });
        assert_eq!(LAST_AUDIO_TYPE.load(Ordering::SeqCst), AUDIO_PCM);
    }

    /// A real timestamp makes the TV hold pictures back to match the sound: at 4K120 a large
    /// input delay that no statistic shows (Rubylight#248).
    #[test]
    fn picture_and_sound_play_at_once_without_a_timestamp() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let ndl = fake_ndl();
        ndl.load(3840, 2160, VIDEO_H265, 6).expect("load");
        for _ in 0..3 {
            ndl.play_video(&[1; 16]).expect("video");
            ndl.play_audio(&[0; 12]).expect("PCM");
            ndl.play_audio_bytes(&OPUS_EMPTY_642).expect("Opus");
        }
        assert_eq!(VIDEO_PLAY_CALLS.load(Ordering::SeqCst), 3);
        assert!(!TIMED_PLAY.load(Ordering::SeqCst));
    }

    #[test]
    fn frame_drop_threshold_is_applied_before_every_load_and_reload() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let ndl = fake_ndl();

        let generation = ndl.load(3840, 2160, VIDEO_H265, 2).expect("initial load");
        assert_eq!(ndl.load_again(generation, || {}), Ok(true));
        assert_eq!(UNLOAD_CALLS.load(Ordering::SeqCst), 1);
        ndl.set_hdr_generation(generation, Some(HdrInfo::default()));
        ndl.set_hdr_generation_then(generation, None, || {})
            .unwrap();
        assert_eq!(LOAD_CALLS.load(Ordering::SeqCst), 3);

        // Opus load, restart retry, then PCM fallback.
        REJECT_OPUS_LOAD.store(true, Ordering::SeqCst);
        ndl.load(3840, 2160, VIDEO_H265, 6)
            .expect("fallback to pcm");
        assert_eq!(LOAD_CALLS.load(Ordering::SeqCst), 6);
        assert_eq!(FRAME_DROP_THRESHOLD_CALLS.load(Ordering::SeqCst), 6);
        assert_eq!(LOADS_WITH_THRESHOLD.load(Ordering::SeqCst), 6);

        // Refusing the threshold must neither fail nor retry the load.
        REJECT_OPUS_LOAD.store(false, Ordering::SeqCst);
        REJECT_FRAME_DROP_THRESHOLD.store(true, Ordering::SeqCst);
        ndl.load(3840, 2160, VIDEO_H265, 2)
            .expect("load tolerates threshold refusal");
        assert_eq!(LOAD_CALLS.load(Ordering::SeqCst), 7);
        assert_eq!(FRAME_DROP_THRESHOLD_CALLS.load(Ordering::SeqCst), 7);
        assert_eq!(LOADS_WITH_THRESHOLD.load(Ordering::SeqCst), 6);

        // A library without the optional symbol still loads cleanly.
        let mut without_sym = fake_ndl();
        without_sym.api.set_frame_drop_threshold = None;
        without_sym
            .load(3840, 2160, VIDEO_H265, 2)
            .expect("load without optional symbol");
        assert_eq!(FRAME_DROP_THRESHOLD_CALLS.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn error_calls_serialize_shared_get_error_buffer_access() {
        static IN_FLIGHT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        static MAX_IN_FLIGHT: std::sync::atomic::AtomicUsize =
            std::sync::atomic::AtomicUsize::new(0);

        unsafe extern "C" fn slow_get_error() -> *const c_char {
            let now = IN_FLIGHT.fetch_add(1, Ordering::SeqCst) + 1;
            MAX_IN_FLIGHT.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(20));
            IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
            c"serialized error".as_ptr()
        }

        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        IN_FLIGHT.store(0, Ordering::SeqCst);
        MAX_IN_FLIGHT.store(0, Ordering::SeqCst);
        let mut ndl = fake_ndl();
        ndl.api.get_error = slow_get_error;
        let ndl = Arc::new(ndl);

        let barrier = Arc::new(Barrier::new(3));
        let mut handles = Vec::new();
        for _ in 0..3 {
            let ndl = Arc::clone(&ndl);
            let b = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                b.wait();
                ndl.error()
            }));
        }
        for handle in handles {
            assert_eq!(handle.join().unwrap(), "serialized error");
        }
        assert_eq!(MAX_IN_FLIGHT.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn failed_hdr_update_does_not_cache_metadata_and_suppress_retry() {
        use std::sync::atomic::AtomicBool;
        static HDR_FAIL: AtomicBool = AtomicBool::new(true);
        unsafe extern "C" fn maybe_fail_hdr(_hdr: HdrInfo) -> c_int {
            HDR_CALLS.fetch_add(1, Ordering::SeqCst);
            if HDR_FAIL.load(Ordering::SeqCst) {
                -1
            } else {
                0
            }
        }

        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        HDR_FAIL.store(true, Ordering::SeqCst);
        let mut ndl = fake_ndl();
        ndl.api.set_hdr_info = Some(maybe_fail_hdr);
        let generation = ndl.load(1920, 1080, VIDEO_H265, 2).expect("load");
        let hdr = HdrInfo {
            max_display_mastering_luminance: 10_000_000,
            transfer_characteristics: 16,
            color_primaries: 9,
            matrix_coeffs: 9,
            ..Default::default()
        };

        ndl.set_hdr_generation(generation, Some(hdr));
        assert_eq!(HDR_CALLS.load(Ordering::SeqCst), 1);
        assert!(ndl.read().hdr.lock().unwrap().is_none());

        // Retry after transient refusal must re-invoke `set_hdr_info` and cache on success.
        HDR_FAIL.store(false, Ordering::SeqCst);
        ndl.set_hdr_generation(generation, Some(hdr));
        assert_eq!(HDR_CALLS.load(Ordering::SeqCst), 2);
        assert_eq!(*ndl.read().hdr.lock().unwrap(), Some(hdr));

        // Identical metadata already applied is deduplicated.
        ndl.set_hdr_generation(generation, Some(hdr));
        assert_eq!(HDR_CALLS.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn symbol_classification_uses_v2_load_discriminator_and_rejects_incomplete_v2() {
        let mut v1_called = false;
        assert!(matches!(
            classify_ndl_symbols(
                true,
                || Ok::<_, String>("v2"),
                || {
                    v1_called = true;
                    Ok::<_, String>("v1")
                },
            ),
            SymbolClassification::DirectMedia("v2")
        ));
        assert!(!v1_called);

        // Incomplete v2 library (exports NDL_DirectMediaLoad but lacks another v2 symbol)
        // must fail visibly and never fall back to v1 signatures.
        let mut v1_fallback_called = false;
        assert!(matches!(
            classify_ndl_symbols(
                true,
                || Err::<&str, _>("NDL lacks NDL_DirectVideoPlay".to_owned()),
                || {
                    v1_fallback_called = true;
                    Ok::<_, String>("v1")
                },
            ),
            SymbolClassification::Failed(msg) if msg.contains("NDL_DirectVideoPlay")
        ));
        assert!(!v1_fallback_called);

        // Library without NDL_DirectMediaLoad binds v1 cleanly.
        assert!(matches!(
            classify_ndl_symbols(
                false,
                || Err::<&str, _>("unused".to_owned()),
                || Ok::<_, String>("v1")
            ),
            SymbolClassification::Legacy("v1")
        ));
    }

    /// The decoder library is there once NDL has started, and the open already runs its code.
    #[test]
    fn the_decoder_is_looked_at_between_every_start_and_open() {
        static STEPS: Mutex<Vec<&str>> = Mutex::new(Vec::new());
        fn step(name: &'static str) {
            STEPS.lock().unwrap().push(name);
        }
        fn steps() -> Vec<&'static str> {
            std::mem::take(&mut STEPS.lock().unwrap())
        }
        unsafe extern "C" fn init(
            _: *const c_char,
            _: Option<extern "C" fn(*const c_char)>,
        ) -> c_int {
            step("init");
            0
        }
        unsafe extern "C" fn no_init(
            _: *const c_char,
            _: Option<extern "C" fn(*const c_char)>,
        ) -> c_int {
            -1
        }
        unsafe extern "C" fn open(_: *mut LegacyVideoInfo) -> c_int {
            step("open");
            0
        }

        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let mut legacy = LegacyNdl {
            init,
            video_open: open,
            before_open: |_| step("look"),
            ..fake_legacy(1920)
        };
        let area = (0, 0, 1920, 1080);
        let owner = legacy.open_video("app", 1920, 1080, area, true).unwrap();
        assert_eq!(steps(), ["init", "look", "open"]);
        legacy.reopen_video(owner, "app").unwrap().unwrap();
        assert_eq!(steps(), ["init", "look", "open"]);
        assert!(legacy.opens_1080p("app"));
        assert_eq!(steps(), ["init", "look", "open"]);

        legacy.init = no_init;
        assert!(legacy.open_video("app", 1920, 1080, area, true).is_err());
        assert!(steps().is_empty());
    }

    #[test]
    fn legacy_ownership_prevents_stale_close_or_submit_and_tracks_resource_loss() {
        use std::sync::atomic::AtomicUsize;
        static CLOSE_CALLS: AtomicUsize = AtomicUsize::new(0);
        static PLAY_CALLS: AtomicUsize = AtomicUsize::new(0);
        static QUIT_CALLS: AtomicUsize = AtomicUsize::new(0);
        static REPORTED_PLAY_CALLS: AtomicUsize = AtomicUsize::new(0);
        static CALLBACK: Mutex<Option<extern "C" fn(u64)>> = Mutex::new(None);

        unsafe extern "C" fn ok_init(
            _: *const c_char,
            _: Option<extern "C" fn(*const c_char)>,
        ) -> c_int {
            0
        }
        unsafe extern "C" fn ok_quit() -> c_int {
            QUIT_CALLS.fetch_add(1, Ordering::SeqCst);
            0
        }
        unsafe extern "C" fn ok_err() -> *const c_char {
            c"ok".as_ptr()
        }
        unsafe extern "C" fn ok_open(_: *mut LegacyVideoInfo) -> c_int {
            0
        }
        unsafe extern "C" fn ok_close() -> c_int {
            CLOSE_CALLS.fetch_add(1, Ordering::SeqCst);
            0
        }
        unsafe extern "C" fn ok_area(_: c_int, _: c_int, _: c_int, _: c_int) -> c_int {
            0
        }
        unsafe extern "C" fn ok_play(_: *mut c_void, _: u32) -> c_int {
            PLAY_CALLS.fetch_add(1, Ordering::SeqCst);
            0
        }

        unsafe extern "C" fn ok_set_callback(callback: Option<extern "C" fn(u64)>) -> c_int {
            *CALLBACK.lock().unwrap() = callback;
            0
        }
        unsafe extern "C" fn no_set_callback(_: Option<extern "C" fn(u64)>) -> c_int {
            -1
        }
        unsafe extern "C" fn ok_reported_play(_: *const c_void, _: u32, owner: u64) -> c_int {
            REPORTED_PLAY_CALLS.fetch_add(1, Ordering::SeqCst);
            if let Some(callback) = *CALLBACK.lock().unwrap() {
                callback(owner);
            }
            0
        }

        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        CLOSE_CALLS.store(0, Ordering::SeqCst);
        PLAY_CALLS.store(0, Ordering::SeqCst);
        QUIT_CALLS.store(0, Ordering::SeqCst);

        let mut legacy = LegacyNdl {
            _lib: None,
            init: ok_init,
            quit: ok_quit,
            get_error: ok_err,
            set_app_state: None,
            video_open: ok_open,
            video_close: ok_close,
            video_set_area: ok_area,
            video_play: ok_play,
            reports: Some(PictureReports {
                set_callback: ok_set_callback,
                play: ok_reported_play,
            }),
            before_open: |_| {},
            state: Mutex::new(LegacyState::default()),
        };
        assert!(legacy.reports_pictures());

        let first = legacy
            .open_video("app", 1920, 1080, (0, 0, 1920, 1080), false)
            .unwrap();
        let second = legacy
            .open_video("app", 1920, 1080, (0, 0, 1920, 1080), false)
            .unwrap();
        assert_ne!(first, second);
        // Opening second closed first once.
        assert_eq!(CLOSE_CALLS.load(Ordering::SeqCst), 1);

        // Stale owner cannot submit frames or close the newer stream's video plane.
        assert!(legacy.play_video(first, &[1, 2, 3]).is_err());
        assert_eq!(legacy.reopen_video(first, "app"), Ok(None));
        assert_eq!(PLAY_CALLS.load(Ordering::SeqCst), 0);
        legacy.close_video_if_owner(first);
        assert_eq!(CLOSE_CALLS.load(Ordering::SeqCst), 1);

        // Active owner can still submit frames.
        assert!(legacy.play_video(second, &[1, 2, 3]).is_ok());
        assert_eq!(PLAY_CALLS.load(Ordering::SeqCst), 1);

        // Resource loss is reported only for the active owner and cleared on reopen.
        assert!(!legacy.resource_lost(second));
        resource_released(std::ptr::null());
        assert!(legacy.resource_lost(second));
        assert_eq!(legacy.reopen_video(second, "app"), Ok(None));
        assert!(!legacy.resource_lost(first));

        // Active owner closes cleanly; repeated close is a no-op.
        legacy.close_video_if_owner(second);
        assert_eq!(CLOSE_CALLS.load(Ordering::SeqCst), 2);
        legacy.close_video_if_owner(second);
        assert_eq!(CLOSE_CALLS.load(Ordering::SeqCst), 2);

        // A stream that asks for reports gets its own only.
        assert_eq!(REPORTED_PLAY_CALLS.load(Ordering::SeqCst), 0);
        let third = legacy
            .open_video("app", 3840, 2160, (0, 0, 1920, 1080), true)
            .unwrap();
        assert_eq!(legacy.shows_pictures(third), Some(false));
        assert!(legacy.play_video(third, &[1]).is_ok());
        assert_eq!(legacy.shows_pictures(third), Some(true));
        assert_eq!(PLAY_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(REPORTED_PLAY_CALLS.load(Ordering::SeqCst), 1);
        let fourth = legacy
            .open_video("app", 3840, 2160, (0, 0, 1920, 1080), true)
            .unwrap();
        assert_eq!(legacy.shows_pictures(fourth), Some(false));
        picture_shown(third);
        assert_eq!(legacy.shows_pictures(fourth), Some(false));
        // Only the lower half of the number that comes back counts.
        picture_shown(0xFFFF_FFFF_0000_0000 | fourth);
        assert_eq!(legacy.shows_pictures(fourth), Some(true));
        // A late completion from the closed plane cannot erase the new plane's report.
        picture_shown(third);
        assert_eq!(legacy.shows_pictures(fourth), Some(true));

        // A TV that refuses the callback can't say what it shows, and plays the picture plainly.
        legacy.reports.as_mut().unwrap().set_callback = no_set_callback;
        let fifth = legacy
            .open_video("app", 3840, 2160, (0, 0, 1920, 1080), true)
            .unwrap();
        assert_eq!(legacy.shows_pictures(fifth), None);
        assert!(legacy.play_video(fifth, &[1]).is_ok());
        assert_eq!(PLAY_CALLS.load(Ordering::SeqCst), 2);
        let next = legacy.reopen_video(fifth, "app").unwrap().unwrap();
        assert_eq!(legacy.shows_pictures(next), None);
        assert!(legacy.play_video(next, &[1]).is_ok());
        assert_eq!(PLAY_CALLS.load(Ordering::SeqCst), 3);
        legacy.close_video();
    }
}
