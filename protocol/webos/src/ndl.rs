//! LG's NDL DirectMedia: the TV's hardware decoder fed with the stream's bitstream, drawn on
//! the video plane under Nightjar's window. On webOS 5 and later (API v2) audio and video share
//! one load and one clock, as in ss4s's `ndl-webos5` module that moonlight-tv streams with. TVs
//! whose library has no v2 load (webOS 4 and earlier, API v1) fall back to the legacy path at
//! the bottom of this file: H.264 video only, opened per stream, with audio elsewhere.
//!
//! The v2 declarations follow webosbrew's `NDL_directmedia_v2.h` and `NDL_directmedia_types.h`
//! after their correction of August 2026 (the sample rate order, the HDR struct's size and
//! `NDL_DirectMediaInit`'s single argument). The library is opened at run time, v2 first, so a
//! TV with v2 never takes the legacy path.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard};

use libloading::Library;

use crate::logf;

pub const VIDEO_H264: i32 = 1;
pub const VIDEO_H265: i32 = 2;
pub const VIDEO_AV1: i32 = 4;

const AUDIO_PCM: i32 = 1;
const AUDIO_OPUS: i32 = 3;
const PCM_RATE_48KHZ: i32 = 1;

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

pub struct Ndl {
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

/// NDL's load takes a callback for its player's events; Nightjar acts on none of them.
extern "C" fn load_callback(_kind: c_int, _value: i64, _text: *const c_char) {}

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
        Opened::Legacy(_) => {
            Err("this TV has the legacy NDL v1, not DirectMedia v2".to_owned())
        }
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
pub fn shutdown() {
    match OPENED.get() {
        Some(Opened::DirectMedia(ndl)) => ndl.quit(),
        Some(Opened::Legacy(legacy)) => legacy.close_video(),
        _ => {}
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
            // v2 first, exactly as before: a TV that binds it never sees the legacy path.
            match Self::bind_v2(&lib) {
                Ok(mut api) => {
                    api._lib = Some(lib);
                    return Opened::DirectMedia(Self::from_api(api));
                }
                Err(v2_error) => match LegacyNdl::bind(&lib) {
                    Ok(mut legacy) => {
                        legacy._lib = Some(lib);
                        logf!("ndl: no DirectMedia v2 ({v2_error}); using the legacy v1 path");
                        return Opened::Legacy(legacy);
                    }
                    Err(_) => last = v2_error,
                },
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
                    *lib.get($sym).map_err(|e| format!("NDL lacks {}: {e}", stringify!($sym)))?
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
        let mut state = self.write();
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

    fn try_load(&self, state: &mut State, info: &mut DataInfo) -> Result<(), String> {
        // SAFETY: `info` is a complete DataInfo; all pointers are 'static or null.
        let mut rc = unsafe { (self.api.load)(info, Some(load_callback)) };
        if rc != 0 {
            // NDL can refuse a load ("player is not loaded", as at the first stream); a
            // restarted NDL takes it.
            if self.restart(state) {
                // SAFETY: as above.
                rc = unsafe { (self.api.load)(info, Some(load_callback)) };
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
        let mut state = self.write();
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
        let mut state = self.write();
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

    /// The pictures waiting in NDL's render buffer, where this NDL tells.
    pub fn render_buffer(&self) -> Option<i32> {
        let get = self.api.render_buffer_length?;
        let state = self.read();
        if !state.loaded {
            return None;
        }
        let mut length: c_int = 0;
        // SAFETY: NDL writes one int while the load stays pinned by the read lock.
        (unsafe { get(&mut length) } == 0).then_some(length.max(0))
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
        self.set_hdr_generation_then(generation, hdr, || {});
    }

    /// Applies HDR10 metadata (`Some`) under the shared read lock so `play_video`/`play_audio`
    /// never stall behind metadata updates. Leaving HDR (`None`) reloads NDL under the write lock
    /// and invokes `on_reloaded` before unlocking so `need_idr` is published atomically.
    pub fn set_hdr_generation_then(
        &self,
        generation: u64,
        hdr: Option<HdrInfo>,
        on_reloaded: impl FnOnce(),
    ) {
        if let Some(info) = hdr {
            let state = self.read();
            if !state.loaded || generation == 0 || state.load_gen != generation {
                return;
            }
            let mut current = state.hdr.lock().unwrap_or_else(|p| p.into_inner());
            if *current == Some(info) {
                return;
            }
            if let Some(set) = self.api.set_hdr_info {
                // SAFETY: after a load, pinned by the shared read lock.
                if unsafe { set(info) } != 0 {
                    logf!("ndl: the TV refused the HDR metadata: {}", self.error());
                    return;
                }
            }
            *current = Some(info);
            return;
        }
        let mut state = self.write();
        if !state.loaded || generation == 0 || state.load_gen != generation {
            return;
        }
        let had = state
            .hdr
            .get_mut()
            .unwrap_or_else(|p| p.into_inner())
            .take()
            .is_some();
        if had {
            if let Err(e) = self.reload(&mut state) {
                logf!("ndl: reload after HDR: {e}");
            } else {
                on_reloaded();
            }
        }
    }

    /// Unloads NDL only if `generation` is still the active load generation, so an older
    /// session's teardown cannot unload a newly reconnected stream.
    pub fn unload_generation(&self, generation: u64) -> bool {
        let mut state = self.write();
        if generation == 0 || state.load_gen != generation {
            return false;
        }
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
    pub fn quit(&self) {
        let mut state = self.write();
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
    }
}

/// The legacy NDL v1 path (webOS 4 and earlier): video only, H.264 through 1080p, opened per
/// stream and closed with it, as the webOS 4.4 fork streams. Audio does not go through here;
/// the legacy renderer decodes Opus in software and plays stereo through SDL (`media.rs`).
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
    state: Mutex<LegacyState>,
}

#[derive(Default)]
struct LegacyState {
    initialized: bool,
    video_open: bool,
}

#[repr(C)]
struct LegacyVideoInfo {
    width: c_int,
    height: c_int,
    /// 1 is the network source, as the v1 header names it.
    source: c_int,
}

/// Set by NDL's resource callback when the TV takes the video plane away (another app, a
/// system overlay); frames are dropped until the next stream opens.
static RESOURCE_RELEASED: AtomicBool = AtomicBool::new(false);

extern "C" fn resource_released(_: *const c_char) {
    RESOURCE_RELEASED.store(true, Ordering::Relaxed);
}

impl LegacyNdl {
    fn bind(lib: &Library) -> Result<Self, String> {
        // SAFETY: the NDL v1 exports, with the signatures documented above.
        unsafe {
            macro_rules! need {
                ($sym:literal) => {
                    *lib.get($sym).map_err(|e| format!("NDL v1 lacks {}: {e}", stringify!($sym)))?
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
            unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
        }
    }

    /// Whether the TV took the video plane away from the running stream.
    pub fn resource_lost(&self) -> bool {
        RESOURCE_RELEASED.load(Ordering::Relaxed)
    }

    /// Starts NDL v1 and opens the video plane for a picture of this size, drawn in `area`
    /// (x, y, width, height on the TV's 1920x1080 plane). One stream at a time: a previous
    /// open is closed first.
    pub fn open_video(
        &self,
        app_id: &str,
        width: i32,
        height: i32,
        area: (i32, i32, i32, i32),
    ) -> Result<(), String> {
        let mut state = self.lock();
        self.close_locked(&mut state);
        RESOURCE_RELEASED.store(false, Ordering::Relaxed);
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
        let mut info = LegacyVideoInfo { width, height, source: 1 };
        // SAFETY: `info` is a complete v1 VideoInfo.
        if unsafe { (self.video_open)(&mut info) } != 0 {
            let message = format!("The TV's decoder refused the stream: {}", self.error());
            self.close_locked(&mut state);
            return Err(message);
        }
        state.video_open = true;
        let (x, y, w, h) = area;
        // SAFETY: plain call with the area on the 1080p plane.
        if unsafe { (self.video_set_area)(x, y, w, h) } != 0 {
            logf!("ndl v1: DirectVideoSetArea: {}", self.error());
        }
        Ok(())
    }

    /// Hands one frame to the decoder. Holds the state lock across the call, which blocks
    /// while NDL is full, so a concurrent close cannot tear the plane down mid-frame.
    pub fn play_video(&self, data: &[u8]) -> Result<(), String> {
        let state = self.lock();
        if !state.video_open {
            return Err("not open".into());
        }
        // SAFETY: NDL reads `data.len()` bytes and copies them before returning.
        let rc = unsafe { (self.video_play)(data.as_ptr().cast_mut().cast(), data.len() as u32) };
        if rc != 0 {
            return Err(self.error());
        }
        Ok(())
    }

    /// Closes the video plane and quits NDL v1, ready for the next stream to open it again.
    pub fn close_video(&self) {
        let mut state = self.lock();
        self.close_locked(&mut state);
    }

    fn close_locked(&self, state: &mut LegacyState) {
        if state.video_open {
            // SAFETY: plain call; the plane was opened by `open_video`.
            unsafe { (self.video_close)() };
            state.video_open = false;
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
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    pub static LOAD_CALLS: AtomicUsize = AtomicUsize::new(0);
    pub static LAST_AUDIO_TYPE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
    pub static REJECT_OPUS_LOAD: AtomicBool = AtomicBool::new(false);
    pub static REJECT_PCM_6CH_LOAD: AtomicBool = AtomicBool::new(false);
    pub static UNLOAD_CALLS: AtomicUsize = AtomicUsize::new(0);
    pub static QUIT_CALLS: AtomicUsize = AtomicUsize::new(0);
    pub static HDR_CALLS: AtomicUsize = AtomicUsize::new(0);
    pub static VIDEO_PLAY_CALLS: AtomicUsize = AtomicUsize::new(0);
    pub static VIDEO_FAIL: AtomicBool = AtomicBool::new(false);
    pub static VIDEO_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
    pub static UNLOAD_SAW_VIDEO_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
    pub static BLOCK_VIDEO: AtomicBool = AtomicBool::new(false);

    // Serialize tests that touch the static fake-NDL counters.
    pub static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    unsafe extern "C" fn fake_init(_id: *const c_char) -> c_int {
        0
    }
    unsafe extern "C" fn fake_quit() -> c_int {
        QUIT_CALLS.fetch_add(1, Ordering::SeqCst);
        0
    }
    unsafe extern "C" fn fake_get_error() -> *const c_char {
        c"fake error".as_ptr()
    }
    unsafe extern "C" fn fake_load(info: *mut DataInfo, _cb: Option<LoadCallback>) -> c_int {
        LOAD_CALLS.fetch_add(1, Ordering::SeqCst);
        // SAFETY: `info` is a live `DataInfo` passed by `Ndl::try_load`.
        let audio_kind = unsafe { (*info).audio.kind };
        LAST_AUDIO_TYPE.store(audio_kind, Ordering::SeqCst);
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
        UNLOAD_CALLS.fetch_add(1, Ordering::SeqCst);
        0
    }
    unsafe extern "C" fn fake_video_play(_data: *mut c_void, _len: u32, _pts: i64) -> c_int {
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
    unsafe extern "C" fn fake_audio_play(_data: *mut c_void, _len: u32, _pts: i64) -> c_int {
        0
    }
    unsafe extern "C" fn fake_set_hdr(_hdr: HdrInfo) -> c_int {
        HDR_CALLS.fetch_add(1, Ordering::SeqCst);
        0
    }
    unsafe extern "C" fn fake_render_buffer(out: *mut c_int) -> c_int {
        // SAFETY: `out` points to a valid `c_int`.
        unsafe { *out = 2 };
        0
    }

    pub fn fake_ndl() -> Ndl {
        LOAD_CALLS.store(0, Ordering::SeqCst);
        LAST_AUDIO_TYPE.store(0, Ordering::SeqCst);
        REJECT_OPUS_LOAD.store(false, Ordering::SeqCst);
        REJECT_PCM_6CH_LOAD.store(false, Ordering::SeqCst);
        UNLOAD_CALLS.store(0, Ordering::SeqCst);
        QUIT_CALLS.store(0, Ordering::SeqCst);
        HDR_CALLS.store(0, Ordering::SeqCst);
        VIDEO_PLAY_CALLS.store(0, Ordering::SeqCst);
        VIDEO_FAIL.store(false, Ordering::SeqCst);
        VIDEO_IN_FLIGHT.store(0, Ordering::SeqCst);
        UNLOAD_SAW_VIDEO_IN_FLIGHT.store(false, Ordering::SeqCst);
        BLOCK_VIDEO.store(false, Ordering::SeqCst);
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
}
