//! 7.1.4 to the chosen output (the default output when none is picked) through WASAPI in shared
//! mode. SDL opens at most 8 channels,
//! so a 12-channel stream plays here and every other stream stays on SDL. It runs as SDL's WASAPI
//! backend does: event driven, one device period written per wake into a buffer of the same size,
//! at the same thread priority, so it adds no latency over SDL. What runs dry between packets is
//! concealed from the playout, as SDL's request callback does.
//!
//! With Spatial sound on, 7.1 and 7.1.4 go through Windows' own rendering instead ([`spatial`]),
//! and come back here while that is switched off or refused.

#[cfg(test)]
mod delay_tests;
mod spatial;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rubylight_protocol::audio_ext::{CHANNEL_MASK_714, CHANNELS_714};
use windows::Win32::Foundation::{
    CloseHandle, E_UNEXPECTED, HANDLE, PROPERTYKEY, WAIT_EVENT, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE,
    DEVICE_STATE_ACTIVE, EDataFlow, ERole, IAudioClient, IAudioClient3, IAudioRenderClient,
    IMMDevice, IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl,
    MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0, eConsole,
    eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW, GetCurrentThread,
    SetEvent, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL, WaitForMultipleObjects,
    WaitForSingleObject,
};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::core::{GUID, Interface, PCWSTR, implement};

use super::output_watch::Signal;
use super::pipeline::lock;
use super::pull_queue::{Queue, fill};
use crate::config::SoundPeriod;
pub use spatial::probe;

/// 7.1.4's channels, in the stream's order FL FR FC LFE BL BR SL SR TFL TFR TBL TBR. Windows
/// interleaves by mask bit, so `CHANNEL_MASK_714` puts them where they belong as they are.
pub const CHANNELS: usize = CHANNELS_714 as usize;
const RATE: u32 = 48_000;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const SUBTYPE_IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
/// How long the offer's probe of the output is trusted.
const OFFER_FOR: Duration = Duration::from_secs(2);
pub(super) const LOW_PERIOD_ENV: &str = "NIGHTJAR_WASAPI_LOW_PERIOD";

/// Whether this output asks for its shortest period: yes unless the setting is Normal, for a driver
/// that crackles. `NIGHTJAR_WASAPI_LOW_PERIOD` (`1` or `0`) wins over it.
fn low_period_enabled(setting: SoundPeriod) -> bool {
    setting.is_short(std::env::var(LOW_PERIOD_ENV).ok().as_deref(), true)
}

fn select_low_period(min_period: u32, default_period: u32) -> Option<u32> {
    (min_period > 0 && min_period < default_period).then_some(min_period)
}

/// Returns true when `mix` matches our 48 kHz float format of `channels` directly, so
/// `IAudioClient3::InitializeSharedAudioStream` can open without `AUTOCONVERTPCM`.
///
/// # Safety
/// `mix` must be null or point to a readable `WAVEFORMATEX` (and full `WAVEFORMATEXTENSIBLE`
/// when `wFormatTag == WAVE_FORMAT_EXTENSIBLE` and `cbSize >= 22`).
unsafe fn mix_matches(mix: *const WAVEFORMATEX, channels: usize) -> bool {
    if mix.is_null() {
        return false;
    }
    // SAFETY: caller guarantees `mix` points to a readable WAVEFORMATEX.
    let header = unsafe { std::ptr::read_unaligned(mix) };
    if header.wFormatTag != WAVE_FORMAT_EXTENSIBLE
        || header.cbSize < 22
        || header.nChannels != channels as u16
        || header.nSamplesPerSec != RATE
        || header.wBitsPerSample != 32
        || header.nBlockAlign != (channels * 4) as u16
    {
        return false;
    }
    // SAFETY: `wFormatTag == WAVE_FORMAT_EXTENSIBLE` and `cbSize >= 22` verified above.
    let ext = unsafe { std::ptr::read_unaligned(mix.cast::<WAVEFORMATEXTENSIBLE>()) };
    // SAFETY: `Samples` union is read as `wValidBitsPerSample` on an extensible PCM/float format.
    let valid_bits = unsafe { ext.Samples.wValidBitsPerSample };
    let mask = ext.dwChannelMask;
    let subformat = ext.SubFormat;
    valid_bits == 32 && mask == channel_mask(channels) && subformat == SUBTYPE_IEEE_FLOAT
}

/// Where Windows puts the channels: 7.1.4, or its first eight, 7.1 (`KSAUDIO_SPEAKER_7POINT1_SURROUND`).
fn channel_mask(channels: usize) -> u32 {
    if channels == CHANNELS {
        CHANNEL_MASK_714
    } else {
        0x63F
    }
}

/// The stream's format: float channels at 48 kHz in 7.1.4's or 7.1's mask. Windows converts it to
/// the output's own format (`AUTOCONVERTPCM`), as it converts SDL's rate.
pub(super) fn format(channels: usize) -> WAVEFORMATEXTENSIBLE {
    let block = (channels * 4) as u16;
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE,
            nChannels: channels as u16,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * u32::from(block),
            nBlockAlign: block,
            wBitsPerSample: 32,
            cbSize: (size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()) as u16,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: 32,
        },
        dwChannelMask: channel_mask(channels),
        SubFormat: SUBTYPE_IEEE_FLOAT,
    }
}

/// COM on this thread for as long as it lives.
struct Com(bool);

impl Com {
    fn init() -> Self {
        // SAFETY: paired with CoUninitialize in drop when it succeeded.
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: initialised in init on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

struct WakeHandle(Option<HANDLE>);

// SAFETY: Only mutated by the render thread (cleared before closing the event); `SetEvent` is thread-safe.
unsafe impl Send for WakeHandle {}
unsafe impl Sync for WakeHandle {}

fn poke(reopen: &AtomicBool, wake: &Mutex<WakeHandle>) {
    reopen.store(true, Ordering::Release);
    if let Some(handle) = lock(wake).0 {
        // SAFETY: `Device::render` clears `wake` before dropping its `Event`.
        let _ = unsafe { SetEvent(handle) };
    }
}

fn matches_named_device(target_id: &str, changed_id: &str) -> bool {
    changed_id.is_empty() || target_id.eq_ignore_ascii_case(changed_id)
}

#[implement(IMMNotificationClient)]
struct DefaultDeviceWatch {
    reopen: Arc<AtomicBool>,
    wake: Arc<Mutex<WakeHandle>>,
    /// A named output is in use: only its own removal/state change (or a missing target ID while
    /// waiting for it to return) triggers a reopen, avoiding dropouts from unrelated endpoints.
    named: bool,
    target_id: Arc<Mutex<Option<String>>>,
}

impl DefaultDeviceWatch {
    fn should_reopen_for(&self, id: &PCWSTR) -> bool {
        if !self.named {
            return false;
        }
        let Some(target) = lock(&self.target_id).clone() else {
            return true;
        };
        // SAFETY: Windows passes a valid NUL-terminated string pointer (or null) during callback.
        let changed = unsafe {
            if id.is_null() {
                String::new()
            } else {
                id.to_string().unwrap_or_default()
            }
        };
        matches_named_device(&target, &changed)
    }
}

impl IMMNotificationClient_Impl for DefaultDeviceWatch_Impl {
    fn OnDeviceStateChanged(&self, id: &PCWSTR, _: DEVICE_STATE) -> windows::core::Result<()> {
        if self.should_reopen_for(id) {
            poke(&self.reopen, &self.wake);
        }
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, id: &PCWSTR) -> windows::core::Result<()> {
        if self.should_reopen_for(id) {
            poke(&self.reopen, &self.wake);
        }
        Ok(())
    }
    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        if !self.named && flow == eRender && role == eConsole {
            poke(&self.reopen, &self.wake);
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Passes on that Windows' outputs or their properties changed, for Spatial sound.
#[implement(IMMNotificationClient)]
struct SignalSender(mpsc::Sender<Signal>);

impl SignalSender {
    fn look(&self) -> windows::core::Result<()> {
        // Nobody listens any more as the stream ends.
        let _ = self.0.send(Signal::Look);
        Ok(())
    }
}

impl IMMNotificationClient_Impl for SignalSender_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows::core::Result<()> {
        self.look()
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows::core::Result<()> {
        self.look()
    }
    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        if flow == eRender && role == eConsole {
            self.look()
        } else {
            Ok(())
        }
    }
    // Windows' own spatial sound switched on or off for an output is one, too.
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> windows::core::Result<()> {
        self.look()
    }
}

/// Windows' word on its outputs for as long as this lives, on the thread that made it.
pub struct OutputSignals {
    // Unregistered before COM goes.
    _registration: NotificationRegistration,
    _com: Com,
}

impl OutputSignals {
    pub(super) fn register(signals: mpsc::Sender<Signal>) -> Option<Self> {
        let com = Com::init();
        Some(Self {
            _registration: NotificationRegistration::of(SignalSender(signals).into())?,
            _com: com,
        })
    }
}

struct NotificationRegistration {
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
}

impl NotificationRegistration {
    fn install(
        reopen: Arc<AtomicBool>,
        wake: Arc<Mutex<WakeHandle>>,
        named: bool,
        target_id: Arc<Mutex<Option<String>>>,
    ) -> Option<Self> {
        let client: IMMNotificationClient = DefaultDeviceWatch {
            reopen,
            wake,
            named,
            target_id,
        }
        .into();
        Self::of(client)
    }

    fn of(client: IMMNotificationClient) -> Option<Self> {
        // SAFETY: COM is initialized on the calling thread; paired with unregister on drop.
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            enumerator
                .RegisterEndpointNotificationCallback(&client)
                .ok()?;
            Some(Self { enumerator, client })
        }
    }
}

impl Drop for NotificationRegistration {
    fn drop(&mut self) {
        // SAFETY: registered above on the same enumerator.
        let _ = unsafe {
            self.enumerator
                .UnregisterEndpointNotificationCallback(&self.client)
        };
    }
}

/// The endpoint's friendly name (`PKEY_Device_FriendlyName`): the name the audio output
/// picker shows, as SDL lists it.
fn friendly_name(device: &IMMDevice) -> String {
    // SAFETY: COM is initialised by the callers (`client_for` and the render thread).
    let store = unsafe { device.OpenPropertyStore(STGM_READ) };
    let Ok(store) = store else {
        return String::new();
    };
    // PKEY_Device_FriendlyName, built here: its module (Win32::Devices::FunctionDiscovery)
    // is not an enabled feature of this crate, and the key is the same one
    // DEVPKEY_Device_FriendlyName names in Win32::Devices::Properties.
    let key = PROPERTYKEY {
        fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
        pid: 14,
    };
    // SAFETY: `key` outlives the call; the returned `value` owns its string data.
    let value = unsafe { store.GetValue(&key) };
    let Ok(value) = value else {
        return String::new();
    };
    // SAFETY: `value` owns the property; with `vt == VT_LPWSTR` its `pwszVal` is a valid
    // null-terminated wide string for as long as `value` lives, and it is copied out here.
    unsafe {
        if value.Anonymous.Anonymous.vt != VT_LPWSTR {
            return String::new();
        }
        let name = value.Anonymous.Anonymous.Anonymous.pwszVal;
        if name.is_null() {
            return String::new();
        }
        name.to_string().unwrap_or_default()
    }
}

fn client_for(wanted: &str) -> windows::core::Result<(IAudioClient, Option<String>)> {
    let (device, id) = endpoint(wanted)?;
    // SAFETY: COM is initialised on the calling thread.
    Ok((unsafe { device.Activate(CLSCTX_ALL, None) }?, id))
}

/// The render endpoint named `wanted` (the picker's device name) and its ID, or the default
/// output when `wanted` is empty or no active endpoint has that name (said in the log).
fn endpoint(wanted: &str) -> windows::core::Result<(IMMDevice, Option<String>)> {
    // SAFETY: COM is initialised on the calling thread.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let wanted = wanted.trim();
        if !wanted.is_empty() {
            let all = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            for index in 0..all.GetCount()? {
                let device = all.Item(index)?;
                if friendly_name(&device) == wanted {
                    let id = device.GetId().ok().and_then(|ptr| {
                        let s = ptr.to_string().ok();
                        CoTaskMemFree(Some(ptr.0.cast_const().cast()));
                        s
                    });
                    return Ok((device, id));
                }
            }
            eprintln!(
                "nightjar: audio: output device {wanted:?} not found through WASAPI; using the default output"
            );
        }
        Ok((enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?, None))
    }
}

/// The mix format of the output named `wanted` (empty: the default one) has 12 or more channels,
/// on the current COM-initialized thread.
fn check_714(wanted: &str) -> bool {
    let _com = Com::init();
    let Ok((client, _)) = client_for(wanted) else {
        return false;
    };
    // SAFETY: the mix format is read and freed once.
    let channels = unsafe {
        let Ok(mix) = client.GetMixFormat() else {
            return false;
        };
        let channels = (*mix).nChannels;
        CoTaskMemFree(Some(mix.cast_const().cast()));
        channels
    };
    usize::from(channels) >= CHANNELS
}

/// [`check_714`] for the output a stream plays on. Run on a thread of its own so the caller's
/// COM apartment is never touched.
pub fn plays_714(wanted: &str) -> bool {
    let wanted = wanted.to_owned();
    let Ok(thread) = std::thread::Builder::new()
        .name("wasapi-714".into())
        .spawn(move || check_714(&wanted))
    else {
        return false;
    };
    thread.join().unwrap_or(false)
}

struct Offer {
    /// The output the answer is about.
    output: String,
    plays: bool,
    checked: Option<Instant>,
    probing: bool,
}

impl Offer {
    fn plays_on(&self, wanted: &str) -> bool {
        self.output == wanted && self.plays
    }
}

static OFFER: Mutex<Offer> = Mutex::new(Offer {
    output: String::new(),
    plays: false,
    checked: None,
    probing: false,
});

/// [`plays_714`] for the audio setting, which asks every frame it is shown: the last answer for
/// this output, probed again in the background once it is older than `OFFER_FOR`.
pub fn offered(wanted: &str) -> bool {
    let mut offer = lock(&OFFER);
    let other = offer.output != wanted;
    if !offer.probing && (other || offer.checked.is_none_or(|at| at.elapsed() >= OFFER_FOR)) {
        offer.probing = true;
        let output = wanted.to_owned();
        if let Err(error) = std::thread::Builder::new()
            .name("wasapi-offer".into())
            .spawn(move || {
                let plays = check_714(&output);
                *lock(&OFFER) = Offer {
                    output,
                    plays,
                    checked: Some(Instant::now()),
                    probing: false,
                };
            })
        {
            offer.probing = false;
            offer.checked = Some(Instant::now());
            eprintln!("nightjar: could not spawn 7.1.4 audio offer check: {error}");
        }
    }
    offer.plays_on(wanted)
}

struct Event(HANDLE);

// SAFETY: Win32 event handles created via `CreateEventW` are kernel objects valid across threads.
unsafe impl Send for Event {}
unsafe impl Sync for Event {}

impl Event {
    fn new(manual_reset: bool) -> windows::core::Result<Self> {
        // SAFETY: creating a plain unnamed event owned by `Event`.
        unsafe { CreateEventW(None, manual_reset, false, PCWSTR::null()) }.map(Self)
    }

    fn raw(&self) -> HANDLE {
        self.0
    }

    fn signal(&self) {
        // SAFETY: `self.0` is a live Win32 event handle owned by `Event`.
        let _ = unsafe { SetEvent(self.0) };
    }

    fn wait(&self, timeout_ms: u32) -> bool {
        // SAFETY: `self.0` is a live Win32 event handle owned by `Event`.
        unsafe { WaitForSingleObject(self.0, timeout_ms) == WAIT_OBJECT_0 }
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: created in Event::new and closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Frames written per wake from WASAPI's default period (100 ns units) and buffer size.
/// Returns `None` when the device reports a zero-frame buffer.
fn compute_period(default_period_100ns: i64, buffer: u32) -> Option<u32> {
    if buffer == 0 {
        return None;
    }
    let frames = (default_period_100ns.max(0) as f64 / 10_000.0 * f64::from(RATE) / 1000.0).ceil();
    let frames = if frames.is_finite() && frames > 0.0 {
        frames.min(f64::from(buffer)) as u32
    } else {
        1
    };
    Some(frames.clamp(1, buffer))
}

/// Frames to write on a render wake: zero when more than a period is already queued or no buffer
/// space remains, avoiding `GetBuffer(0)` (which may return `S_OK` with a null pointer).
fn render_frames(period: u32, buffer: u32, padding: u32) -> u32 {
    if padding > period {
        return 0;
    }
    period.min(buffer.saturating_sub(padding))
}

struct Device {
    // Field drop order releases COM clients before closing the event handle set on `client`.
    render: IAudioRenderClient,
    client: IAudioClient,
    event: Event,
    /// Frames written per wake: the device period, as SDL's WASAPI backend writes.
    period: u32,
    buffer: u32,
    channels: usize,
    target_id: Option<String>,
}

impl Device {
    fn open(wanted: &str, channels: usize, period: SoundPeriod) -> windows::core::Result<Self> {
        // Declared before `client` so any `?` after `SetEventHandle` drops `client` first.
        let event = Event::new(false)?;
        let (mut client, mut target_id) = client_for(wanted)?;
        let format = format(channels);
        let format_ptr = (&raw const format).cast::<WAVEFORMATEX>();
        // SAFETY: COM is initialised on this thread; `format` outlives the calls and `GetMixFormat`
        // allocations are freed once.
        unsafe {
            let mut low_period = None;
            if low_period_enabled(period) {
                let matches = client.GetMixFormat().ok().is_some_and(|mix| {
                    let ok = mix_matches(mix, channels);
                    CoTaskMemFree(Some(mix.cast_const().cast()));
                    ok
                });
                if matches && let Ok(client3) = client.cast::<IAudioClient3>() {
                    let (
                        mut default_period,
                        mut fundamental_period,
                        mut min_period,
                        mut max_period,
                    ) = (0, 0, 0, 0);
                    if client3
                        .GetSharedModeEnginePeriod(
                            format_ptr,
                            &mut default_period,
                            &mut fundamental_period,
                            &mut min_period,
                            &mut max_period,
                        )
                        .is_ok()
                        && let Some(selected) = select_low_period(min_period, default_period)
                    {
                        let init = client3
                            .InitializeSharedAudioStream(
                                AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                                selected,
                                format_ptr,
                                None,
                            )
                            .and_then(|()| client.SetEventHandle(event.raw()));
                        if init.is_ok() {
                            low_period = Some(selected);
                        } else {
                            // COM IAudioClient cannot be Initialized twice after a failed Initialize*.
                            drop(client3);
                            (client, target_id) = client_for(wanted)?;
                        }
                    }
                }
            }
            let mut default_period = 0i64;
            if low_period.is_none() {
                client.GetDevicePeriod(Some(&raw mut default_period), None)?;
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    0,
                    0,
                    format_ptr,
                    None,
                )?;
                client.SetEventHandle(event.raw())?;
            }
            let buffer = client.GetBufferSize()?;
            let period = match low_period {
                Some(frames) => (buffer > 0).then(|| frames.clamp(1, buffer)),
                None => compute_period(default_period, buffer),
            }
            .ok_or_else(|| {
                windows::core::Error::new(E_UNEXPECTED, "WASAPI audio buffer size is zero")
            })?;
            let render = client.GetService::<IAudioRenderClient>()?;
            Ok(Self {
                render,
                client,
                event,
                period,
                buffer,
                channels,
                target_id,
            })
        }
    }

    /// Plays until `stop`, `reopen` (default audio endpoint changed), or device failure.
    fn render(
        &self,
        queue: &Mutex<Queue>,
        stop: &AtomicBool,
        reopen: &AtomicBool,
        wake: &Mutex<WakeHandle>,
        stop_event: &Event,
    ) -> windows::core::Result<bool> {
        // SAFETY: the client and render client are this device's; the buffer WASAPI hands out
        // holds `frames` frames of the stream's format until it is released.
        unsafe {
            let _wake_guard = register_wake(wake, self.event.raw());
            self.client.Start()?;
            let mut switch = false;
            let played = (|| {
                let handles = [self.event.raw(), stop_event.raw()];
                while !stop.load(Ordering::Acquire) {
                    if reopen.swap(false, Ordering::AcqRel) {
                        switch = true;
                        break;
                    }
                    let waited = WaitForMultipleObjects(&handles, false, 200);
                    if reopen.swap(false, Ordering::AcqRel) {
                        switch = true;
                        break;
                    }
                    if stop.load(Ordering::Acquire) || waited == WAIT_EVENT(WAIT_OBJECT_0.0 + 1) {
                        break;
                    }
                    if waited == WAIT_TIMEOUT {
                        continue;
                    }
                    if waited != WAIT_OBJECT_0 {
                        return Err(windows::core::Error::from_thread());
                    }
                    let padding = self.client.GetCurrentPadding()?;
                    let frames = render_frames(self.period, self.buffer, padding);
                    if frames == 0 {
                        continue;
                    }
                    let data = self.render.GetBuffer(frames)?;
                    if data.is_null() {
                        return Err(windows::core::Error::new(
                            E_UNEXPECTED,
                            "WASAPI GetBuffer returned null",
                        ));
                    }
                    let out = std::slice::from_raw_parts_mut(
                        data.cast::<f32>(),
                        frames as usize * self.channels,
                    );
                    fill(&mut lock(queue), out);
                    self.render.ReleaseBuffer(frames, 0)?;
                }
                Ok(switch)
            })();
            let _ = self.client.Stop();
            played
        }
    }
}

/// An open output: the plain one, or Windows' spatial sound.
enum Opened {
    Plain(Device),
    Placed(spatial::Bed),
}

impl Opened {
    /// Windows' spatial sound where `place` asks for it and it is on, else the plain output.
    fn open(
        wanted: &str,
        channels: usize,
        place: bool,
        period: SoundPeriod,
    ) -> windows::core::Result<Self> {
        if place {
            match spatial::Bed::open(wanted, channels) {
                Ok(Some(bed)) => return Ok(Self::Placed(bed)),
                Ok(None) => eprintln!(
                    "nightjar: audio: Windows' spatial sound is off for this output; playing the channels as they are"
                ),
                Err(e) => eprintln!(
                    "nightjar: audio: Windows' spatial sound did not open ({e}); playing the channels as they are"
                ),
            }
        }
        Device::open(wanted, channels, period).map(Self::Plain)
    }

    fn period(&self) -> u32 {
        match self {
            Self::Plain(device) => device.period,
            Self::Placed(bed) => bed.period,
        }
    }

    fn target_id(&self) -> Option<String> {
        match self {
            Self::Plain(device) => device.target_id.clone(),
            Self::Placed(bed) => bed.target_id.clone(),
        }
    }

    fn render(
        &self,
        queue: &Mutex<Queue>,
        stop: &AtomicBool,
        reopen: &AtomicBool,
        wake: &Mutex<WakeHandle>,
        stop_event: &Event,
    ) -> windows::core::Result<bool> {
        match self {
            Self::Plain(device) => device.render(queue, stop, reopen, wake, stop_event),
            Self::Placed(bed) => bed.render(queue, stop, reopen, wake, stop_event),
        }
    }
}

/// Registers `handle` as the active wake event for `DefaultDeviceWatch` and guarantees clearing it
/// on return (including early `?` failures in `IAudioClient::Start` before `Event::drop`).
struct WakeGuard<'a>(&'a Mutex<WakeHandle>);

impl Drop for WakeGuard<'_> {
    fn drop(&mut self) {
        lock(self.0).0 = None;
    }
}

fn register_wake(wake: &Mutex<WakeHandle>, handle: HANDLE) -> WakeGuard<'_> {
    lock(wake).0 = Some(handle);
    WakeGuard(wake)
}

/// The render thread and what it plays.
pub struct Output {
    pub queue: Arc<Mutex<Queue>>,
    stop: Arc<AtomicBool>,
    stop_event: Arc<Event>,
    thread: Option<JoinHandle<()>>,
    /// Frames the active device takes at once, at 48 kHz (updated on device reopen).
    period_frames: Arc<AtomicUsize>,
}

impl Output {
    /// Opens the default output and starts playing silence until the queue has some.
    /// Test-only: production opens through [`Output::open_named`].
    #[cfg(test)]
    pub fn open() -> Result<Self, String> {
        Self::open_named("", CHANNELS, None, SoundPeriod::Automatic)
    }

    /// Opens the output named `device` (the picker's name; empty is the default output) for 7.1
    /// or 7.1.4 and starts playing silence until the queue has some. With `placed`, Windows'
    /// spatial sound places the channels where it can, and the flag says whether it does.
    pub fn open_named(
        device: &str,
        channels: usize,
        placed: Option<Arc<AtomicBool>>,
        period: SoundPeriod,
    ) -> Result<Self, String> {
        let queue = Arc::new(Mutex::new(Queue::new(channels)));
        let stop = Arc::new(AtomicBool::new(false));
        let stop_event = Arc::new(Event::new(true).map_err(|e| e.to_string())?);
        let period_frames = Arc::new(AtomicUsize::new(0));
        let (opened, first) = mpsc::channel();
        let thread = {
            let (queue, stop, stop_event, period_frames) = (
                queue.clone(),
                stop.clone(),
                stop_event.clone(),
                period_frames.clone(),
            );
            let wanted = Wanted {
                device: device.trim().to_owned(),
                channels,
                placed,
                period,
            };
            std::thread::Builder::new()
                .name("nightjar-wasapi".into())
                .spawn(move || run(&queue, &stop, &stop_event, &period_frames, opened, wanted))
                .map_err(|e| e.to_string())?
        };
        match first.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(_period)) => Ok(Self {
                queue,
                stop,
                stop_event,
                thread: Some(thread),
                period_frames,
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Ask the thread to stop and let it go: joining could wait as long as it is stuck.
                stop.store(true, Ordering::Release);
                stop_event.signal();
                Err(
                    "the WASAPI output thread (nightjar-wasapi) did not open an output within 10 s"
                        .into(),
                )
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err("the WASAPI output thread ended before opening an output".into())
            }
        }
    }

    pub fn period_frames(&self) -> usize {
        self.period_frames.load(Ordering::Acquire)
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.stop_event.signal();
        if let Some(thread) = self.thread.take() {
            // It owns or shares all it uses, so one stuck in the audio service may outlive this.
            nightjar_core::hang::join_within(
                thread,
                "the WASAPI output thread (nightjar-wasapi)",
                nightjar_core::hang::SLOW_PART,
                |line| eprintln!("nightjar: {line}"),
            );
        }
    }
}

/// What the render thread opens, each time.
struct Wanted {
    device: String,
    channels: usize,
    placed: Option<Arc<AtomicBool>>,
    period: SoundPeriod,
}

/// The render thread: opens the default output, and opens it again immediately when the default
/// endpoint changes or mid-stream errors occur, updating `period_frames` and the playout cushion.
fn run(
    queue: &Mutex<Queue>,
    stop: &AtomicBool,
    stop_event: &Event,
    period_frames: &AtomicUsize,
    opened: mpsc::Sender<Result<u32, String>>,
    wanted: Wanted,
) {
    let mut place = wanted.placed.is_some();
    let mut patience = spatial::Patience::default();
    let says_placed = |on: bool| {
        if let Some(placed) = &wanted.placed {
            placed.store(on, Ordering::Release);
        }
    };
    let _com = Com::init();
    let reopen = Arc::new(AtomicBool::new(false));
    let wake = Arc::new(Mutex::new(WakeHandle(None)));
    let target_id = Arc::new(Mutex::new(None));
    let _watch = NotificationRegistration::install(
        reopen.clone(),
        wake.clone(),
        !wanted.device.is_empty(),
        target_id.clone(),
    );
    // As SDL's audio threads: the Pro Audio task, or time-critical priority without it.
    let mut task_index = 0;
    // SAFETY: the task name is a static string; the handle is reverted below on this thread.
    let task =
        unsafe { AvSetMmThreadCharacteristicsW(windows::core::w!("Pro Audio"), &mut task_index) };
    if task.is_err() {
        // SAFETY: this thread's own pseudo handle.
        let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
    }
    let mut opened = Some(opened);
    let mut failing = false;
    while !stop.load(Ordering::Acquire) {
        let mut switch_now = false;
        reopen.store(false, Ordering::Release);
        match Opened::open(&wanted.device, wanted.channels, place, wanted.period) {
            Ok(device) => {
                let period = device.period();
                let placed = matches!(device, Opened::Placed(_));
                let since = Instant::now();
                says_placed(placed);
                if placed {
                    eprintln!(
                        "nightjar: audio: Windows' spatial sound places {} channels, up to {period} frames a wake",
                        wanted.channels
                    );
                }
                *lock(&target_id) = device.target_id();
                period_frames.store(period as usize, Ordering::Release);
                if let Some(playout) = lock(queue).playout.clone() {
                    lock(&playout).set_device_frames(period as usize);
                }
                match opened.take() {
                    Some(tx) => {
                        let _ = tx.send(Ok(period));
                    }
                    None => eprintln!(
                        "nightjar: audio: surround output open again ({period} frames a period)"
                    ),
                }
                failing = false;
                match device.render(queue, stop, &reopen, &wake, stop_event) {
                    Ok(true) => {
                        eprintln!("nightjar: audio: default surround output changed; switching");
                        switch_now = true;
                    }
                    Ok(false) => {}
                    Err(e) => {
                        eprintln!(
                            "nightjar: audio: the surround output failed ({e}); opening the output again"
                        );
                        if placed {
                            place = patience.failed_after(since.elapsed(), Instant::now());
                            if !place {
                                eprintln!(
                                    "nightjar: audio: Windows' spatial sound keeps ending; this stream goes on without it"
                                );
                            }
                            // The output is most likely there: no gap longer than it has to be.
                            switch_now = true;
                        }
                    }
                }
            }
            Err(e) => {
                says_placed(false);
                if let Some(tx) = opened.take() {
                    let _ = tx.send(Err(e.to_string()));
                    break;
                }
                if !failing {
                    eprintln!("nightjar: audio: no surround output ({e}); trying again");
                    failing = true;
                }
            }
        }
        if switch_now {
            continue;
        }
        // Not straight back at a device that just failed.
        for _ in 0..5 {
            if stop.load(Ordering::Acquire)
                || reopen.load(Ordering::Acquire)
                || stop_event.wait(100)
            {
                break;
            }
        }
    }
    says_placed(false);
    if let Ok(task) = task {
        // SAFETY: set above on this thread.
        let _ = unsafe { AvRevertMmThreadCharacteristics(task) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Media::Audio::{eCapture, eCommunications};

    #[test]
    fn a_new_default_output_or_property_is_a_signal_and_a_microphone_is_none() {
        let (signals, seen) = mpsc::channel();
        let client: IMMNotificationClient = SignalSender(signals).into();
        let id = PCWSTR::null();
        let key = PROPERTYKEY::default();
        // SAFETY: the client reads none of what it is given.
        unsafe {
            client
                .OnDefaultDeviceChanged(eRender, eConsole, id)
                .unwrap();
            assert_eq!(seen.try_recv(), Ok(Signal::Look));
            client.OnPropertyValueChanged(id, key).unwrap();
            assert_eq!(seen.try_recv(), Ok(Signal::Look));
            client
                .OnDefaultDeviceChanged(eCapture, eConsole, id)
                .unwrap();
            client
                .OnDefaultDeviceChanged(eRender, eCommunications, id)
                .unwrap();
            assert!(seen.try_recv().is_err());
            drop(seen);
            client
                .OnDefaultDeviceChanged(eRender, eConsole, id)
                .unwrap();
        }
    }

    #[test]
    fn the_format_is_twelve_float_channels_in_7_1_4_order() {
        let format = format(CHANNELS);
        let header = format.Format;
        assert_eq!({ header.wFormatTag }, WAVE_FORMAT_EXTENSIBLE);
        assert_eq!(usize::from(header.nChannels), CHANNELS);
        assert_eq!({ header.nBlockAlign }, 48);
        assert_eq!({ header.nAvgBytesPerSec }, 48_000 * 48);
        assert_eq!({ header.cbSize }, 22);
        assert_eq!({ format.SubFormat }, SUBTYPE_IEEE_FLOAT);
        // Windows interleaves by mask bit: FL FR FC LFE BL BR SL SR TFL TFR TBL TBR, the
        // stream's order (KSAUDIO_SPEAKER_7POINT1POINT4).
        let order = [
            0x1, 0x2, 0x4, 0x8, 0x10, 0x20, 0x200, 0x400, 0x1000, 0x4000, 0x8000, 0x20000,
        ];
        let mask = { format.dwChannelMask };
        let bits: Vec<u32> = (0..32)
            .map(|bit| 1u32 << bit)
            .filter(|bit| mask & bit != 0)
            .collect();
        assert_eq!(bits, order);
        // 7.1 is the first eight of them.
        let surround = super::format(8);
        assert_eq!({ surround.Format.nBlockAlign }, 32);
        assert_eq!(
            { surround.dwChannelMask },
            order[..8].iter().sum::<u32>(),
            "KSAUDIO_SPEAKER_7POINT1_SURROUND"
        );
    }

    #[test]
    fn compute_period_and_render_frames_reject_zero_buffer_and_prevent_zero_frame_writes() {
        // Zero buffer is rejected instead of panicking in clamp(1, 0).
        assert_eq!(compute_period(100_000, 0), None);
        assert_eq!(compute_period(0, 0), None);
        // Normal periods (10 ms = 100_000 * 100ns => 480 frames at 48 kHz) and edge clamping.
        assert_eq!(compute_period(100_000, 960), Some(480));
        assert_eq!(compute_period(101_587, 960), Some(488));
        assert_eq!(
            compute_period(100_000, 240),
            Some(240),
            "clamped to buffer size"
        );
        assert_eq!(
            compute_period(0, 960),
            Some(1),
            "non-positive period clamps to 1"
        );
        assert_eq!(compute_period(-10_000, 960), Some(1));
        assert_eq!(compute_period(i64::MAX, 960), Some(960));
        // Render frame count guards against GetBuffer(0) and padding > buffer underflow.
        assert_eq!(render_frames(480, 960, 0), 480);
        assert_eq!(render_frames(480, 960, 480), 480);
        assert_eq!(render_frames(480, 600, 300), 300);
        assert_eq!(
            render_frames(480, 960, 481),
            0,
            "padding above period waits"
        );
        assert_eq!(
            render_frames(480, 480, 480),
            0,
            "padding == buffer == period never calls GetBuffer(0)"
        );
        assert_eq!(
            render_frames(480, 480, 500),
            0,
            "padding > buffer never underflows"
        );
        assert_eq!(
            render_frames(500, 480, 490),
            0,
            "padding > buffer even when padding <= period"
        );
    }

    #[test]
    fn wake_registration_clears_handle_even_on_early_error() {
        fn run_with_start_error(
            wake: &Mutex<WakeHandle>,
            dummy: HANDLE,
        ) -> windows::core::Result<()> {
            let _guard = register_wake(wake, dummy);
            assert!(lock(wake).0.is_some());
            Err(windows::core::Error::new(
                E_UNEXPECTED,
                "simulated Start failure",
            ))?;
            Ok(())
        }
        let wake = Mutex::new(WakeHandle(None));
        let dummy = HANDLE(std::ptr::dangling_mut());
        assert!(run_with_start_error(&wake, dummy).is_err());
        assert!(
            lock(&wake).0.is_none(),
            "wake handle must not outlive early error return"
        );
    }

    #[test]
    fn low_period_compatibility_and_period_selection() {
        let exact = format(CHANNELS);
        assert!(unsafe { mix_matches((&raw const exact).cast(), CHANNELS) });
        assert!(unsafe { !mix_matches((&raw const exact).cast(), 8) });
        assert!(unsafe { !mix_matches(std::ptr::null(), CHANNELS) });

        let mut wrong_channels = exact;
        wrong_channels.Format.nChannels = 8;
        assert!(unsafe { !mix_matches((&raw const wrong_channels).cast(), CHANNELS) });

        let mut wrong_rate = exact;
        wrong_rate.Format.nSamplesPerSec = 44_100;
        assert!(unsafe { !mix_matches((&raw const wrong_rate).cast(), CHANNELS) });

        let mut wrong_mask = exact;
        wrong_mask.dwChannelMask = 0x3F;
        assert!(unsafe { !mix_matches((&raw const wrong_mask).cast(), CHANNELS) });

        let mut wrong_subtype = exact;
        wrong_subtype.SubFormat = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
        assert!(unsafe { !mix_matches((&raw const wrong_subtype).cast(), CHANNELS) });

        let mut wrong_bits = exact;
        wrong_bits.Samples.wValidBitsPerSample = 24;
        assert!(unsafe { !mix_matches((&raw const wrong_bits).cast(), CHANNELS) });

        let mut plain_tag = exact;
        plain_tag.Format.wFormatTag = 3;
        plain_tag.Format.cbSize = 0;
        assert!(unsafe { !mix_matches((&raw const plain_tag).cast(), CHANNELS) });

        assert_eq!(select_low_period(0, 480), None);
        assert_eq!(select_low_period(480, 480), None);
        assert_eq!(select_low_period(960, 480), None);
        assert_eq!(select_low_period(96, 480), Some(96));
        assert_eq!(select_low_period(128, 480), Some(128));

        assert!(low_period_enabled(SoundPeriod::Automatic));
        assert!(low_period_enabled(SoundPeriod::Short));
        assert!(!low_period_enabled(SoundPeriod::Normal));
    }

    #[test]
    fn named_device_watch_filters_unrelated_endpoint_ids() {
        assert!(matches_named_device(
            "{0.0.0.00000000}.{abc-123}",
            "{0.0.0.00000000}.{ABC-123}"
        ));
        assert!(matches_named_device("{0.0.0.00000000}.{abc-123}", ""));
        assert!(!matches_named_device(
            "{0.0.0.00000000}.{abc-123}",
            "{0.0.0.00000000}.{other-999}"
        ));
    }

    #[test]
    fn stop_event_wakes_wait_immediately() {
        let audio = Event::new(false).unwrap();
        let stop = Arc::new(Event::new(true).unwrap());
        let waiter_stop = stop.clone();
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            let handles = [audio.raw(), waiter_stop.raw()];
            // SAFETY: both event handles stay alive until after WaitForMultipleObjects returns.
            let rc = unsafe { WaitForMultipleObjects(&handles, false, 5_000) };
            let _ = tx.send(rc == WAIT_EVENT(WAIT_OBJECT_0.0 + 1));
        });
        stop.signal();
        assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap());
        assert!(stop.wait(0), "manual-reset stop event remains signaled");
        handle.join().unwrap();
    }

    #[test]
    fn an_answer_about_another_output_offers_nothing() {
        let offer = Offer {
            output: "Receiver".into(),
            plays: true,
            checked: Some(Instant::now()),
            probing: false,
        };
        assert!(offer.plays_on("Receiver"));
        assert!(!offer.plays_on("Headphones"));
    }

    /// Opens this PC's default output with the 7.1.4 format and plays silence for a moment.
    #[test]
    #[ignore = "needs an audio output"]
    fn the_default_output_takes_the_7_1_4_format() {
        eprintln!("plays 7.1.4: {}", plays_714(""));
        let output = Output::open().expect("the default output opens");
        assert!(
            output.period_frames() > 0 && output.period_frames() <= 4800,
            "{}",
            output.period_frames()
        );
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            output.thread.as_ref().is_some_and(|t| !t.is_finished()),
            "still rendering"
        );
        drop(output);
    }
}
