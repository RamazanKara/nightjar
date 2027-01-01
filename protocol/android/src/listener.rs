//! Connection callbacks: stages, start and termination, and every control event, forwarded
//! to MoonBridge's `bridgeCl*` callbacks with the arguments `callbacks.c` passes.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use jni::objects::GlobalRef;
use nightjar_core::control::clipboard_sync::{ClipboardItem, Received, Refused};
use nightjar_core::control::{ConnectionStatus, ControlEvent, haptics};
use nightjar_core::roaming::RoamEvent;
use nightjar_core::session::{Listener, Stage};
use rubylight_protocol::control::{
    HOST_TIMING_EXTENDED_MAX_RECORDS, HOST_TIMING_EXTRA_BYTES, HOST_TIMING_HEADER_BYTES,
    HOST_TIMING_MAX_RECORDS, HOST_TIMING_RECORD_BYTES, HostTiming, HostTimingExtra, LinkNotice,
    LinkState,
};
use rubylight_protocol::rate_change::RateChangeResult;
use rubylight_protocol::steam_controller::SteamSettings;
use rubylight_protocol::text_input::{InputType, NoticeKind, TextInputNotice};

use crate::bridge::{self, Bridge};
use crate::extras::{self, cursor_shape_message, hdr_metadata_bytes};
use crate::{engine, platform};

struct TerminationGate {
    published: bool,
    held: Option<i32>,
}

impl TerminationGate {
    const fn new() -> Self {
        Self {
            published: false,
            held: None,
        }
    }

    fn on_terminated(&mut self, error: i32) -> Option<i32> {
        if !self.published {
            self.held.get_or_insert(error);
            None
        } else {
            Some(error)
        }
    }

    fn publish(&mut self) -> Option<i32> {
        self.published = true;
        self.held.take()
    }
}

#[derive(Default)]
struct ScratchByteArray {
    array: Option<GlobalRef>,
    len: usize,
}

/// Target allocation size for a scratch `byte[]`, or `None` when the cached array can be reused.
/// `exact` requires `current_len == needed` for receivers that inspect `array.length` directly;
/// grow-only reuses any buffer with `current_len >= needed` for self-delimited payloads.
fn scratch_alloc_size(
    needed: usize,
    current_len: usize,
    has_array: bool,
    exact: bool,
) -> Option<usize> {
    if exact {
        if has_array && current_len == needed {
            None
        } else {
            Some(needed.min(i32::MAX as usize))
        }
    } else if has_array && current_len >= needed {
        None
    } else {
        Some(
            needed
                .max(current_len.saturating_add(current_len / 2))
                .min(i32::MAX as usize),
        )
    }
}

impl ScratchByteArray {
    fn fill<'a>(
        &'a mut self,
        env: &mut jni::JNIEnv,
        bytes: &[u8],
        exact: bool,
    ) -> jni::errors::Result<&'a GlobalRef> {
        if let Some(size) = scratch_alloc_size(bytes.len(), self.len, self.array.is_some(), exact) {
            let array = env.new_byte_array(size as i32)?;
            self.array = Some(env.new_global_ref(array)?);
            self.len = size;
        }
        let array = self.array.as_ref().expect("allocated above");
        if !bytes.is_empty() {
            env.set_byte_array_region(bridge::byte_array(array), 0, bridge::jbytes(bytes))?;
        }
        Ok(array)
    }
}

#[derive(Default)]
struct HostTimingScratch {
    payload: Vec<u8>,
    array: ScratchByteArray,
}

#[derive(Default)]
struct SpeakerScratch {
    payload: Vec<u8>,
    array: ScratchByteArray,
}

/// Encodes a 0x5533 controller speaker PCM block in place into `out` without steady-state
/// heap allocation, matching `nightjar_core::control::haptics::encode` byte for byte.
fn encode_speaker_pcm_into(
    controller: u16,
    sequence: u32,
    samples: &[u8],
    out: &mut Vec<u8>,
) -> bool {
    let frames = samples.len() / haptics::FRAME_BYTES;
    if controller >= 16
        || !samples.len().is_multiple_of(haptics::FRAME_BYTES)
        || !(1..=haptics::MAX_FRAMES).contains(&frames)
    {
        return false;
    }
    let needed = haptics::HEADER_BYTES + samples.len();
    out.clear();
    if out.capacity() < needed {
        out.reserve(needed);
    }
    let ctrl = controller.to_le_bytes();
    let seq = sequence.to_le_bytes();
    let frame_count = (frames as u16).to_le_bytes();
    out.extend_from_slice(&[
        1,
        1,
        ctrl[0],
        ctrl[1],
        seq[0],
        seq[1],
        seq[2],
        seq[3],
        frame_count[0],
        frame_count[1],
        0,
        0,
    ]);
    out.extend_from_slice(samples);
    true
}

const MAX_SCRATCH_LEAD: usize = 3;

fn call_with_lead(
    bridge: &Bridge,
    env: &mut jni::JNIEnv,
    method: jni::objects::JStaticMethodID,
    lead: &[jni::sys::jvalue],
    tail: jni::sys::jvalue,
) {
    if lead.len() <= MAX_SCRATCH_LEAD {
        let mut stack = [jni::sys::jvalue {
            l: std::ptr::null_mut(),
        }; MAX_SCRATCH_LEAD + 1];
        stack[..lead.len()].copy_from_slice(lead);
        stack[lead.len()] = tail;
        bridge.void(env, method, &stack[..=lead.len()]);
    } else {
        let mut args = Vec::with_capacity(lead.len() + 1);
        args.extend_from_slice(lead);
        args.push(tail);
        bridge.void(env, method, &args);
    }
}

pub struct Events {
    bridge: Arc<Bridge>,
    session_id: u64,
    /// `connection_started` arrived; forwarded once the session is stored, so Java can use
    /// it from the callback as the former C engine did.
    pub started: AtomicBool,
    /// Holds any `connection_terminated` that fires before `ENGINE.session` is published and
    /// `connection_started` has posted, and gates late callbacks against `session_id`.
    termination: Mutex<TerminationGate>,
    /// Reusable `byte[]` buffers for high-rate (200-250 Hz / per-frame) control callbacks whose
    /// Java receivers copy or parse synchronously before returning.
    haptics_scratch: Mutex<ScratchByteArray>,
    speaker_scratch: Mutex<SpeakerScratch>,
    steam_haptic_scratch: Mutex<ScratchByteArray>,
    host_timing_scratch: Mutex<HostTimingScratch>,
}

impl Events {
    pub fn new(bridge: Arc<Bridge>, session_id: u64) -> Self {
        Self {
            bridge,
            session_id,
            started: AtomicBool::new(false),
            termination: Mutex::new(TerminationGate::new()),
            haptics_scratch: Mutex::new(ScratchByteArray::default()),
            speaker_scratch: Mutex::new(SpeakerScratch::default()),
            steam_haptic_scratch: Mutex::new(ScratchByteArray::default()),
            host_timing_scratch: Mutex::new(HostTimingScratch::default()),
        }
    }

    /// Marks the session published in `ENGINE` and flushes any termination held during start.
    pub fn publish_and_flush_termination(&self) {
        let held = self
            .termination
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .publish();
        if let Some(error) = held
            && engine::is_current_session(self.session_id)
        {
            platform::info(&format!("Connection terminated: {error}"));
            self.bridge
                .post(self.bridge.m.connection_terminated, &[bridge::int(error)]);
        }
    }

    fn bytes_callback(
        &self,
        method: jni::objects::JStaticMethodID,
        lead: Option<jni::sys::jvalue>,
        bytes: &[u8],
    ) {
        let b = &self.bridge;
        b.with_env(|env| {
            let array = env.byte_array_from_slice(bytes)?;
            let tail = bridge::object(&array);
            match lead {
                Some(first) => b.void(env, method, &[first, tail]),
                None => b.void(env, method, &[tail]),
            }
            Ok(())
        });
    }

    fn scratch_bytes_callback(
        &self,
        scratch: &Mutex<ScratchByteArray>,
        exact: bool,
        method: jni::objects::JStaticMethodID,
        lead: &[jni::sys::jvalue],
        bytes: &[u8],
    ) {
        let b = &self.bridge;
        let mut guard = scratch.lock().unwrap_or_else(|e| e.into_inner());
        b.with_env(|env| {
            let array = guard.fill(env, bytes, exact)?;
            call_with_lead(b, env, method, lead, bridge::object(array.as_obj()));
            Ok(())
        });
    }

    fn host_timing_callback(&self, records: &[(HostTiming, Option<HostTimingExtra>)]) {
        let b = &self.bridge;
        let mut guard = self
            .host_timing_scratch
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let HostTimingScratch { payload, array } = &mut *guard;
        encode_host_timing_payload_into(records, payload);
        b.with_env(|env| {
            let arr = array.fill(env, payload, false)?;
            b.void(env, b.m.host_timing, &[bridge::object(arr.as_obj())]);
            Ok(())
        });
    }

    fn speaker_callback(&self, controller: u16, sequence: u32, samples: &[u8]) {
        let b = &self.bridge;
        let mut guard = self
            .speaker_scratch
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let SpeakerScratch { payload, array } = &mut *guard;
        if !encode_speaker_pcm_into(controller, sequence, samples, payload) {
            return;
        }
        b.with_env(|env| {
            let arr = array.fill(env, payload, true)?;
            b.void(
                env,
                b.m.controller_audio,
                &[bridge::int(0x5533), bridge::object(arr.as_obj())],
            );
            Ok(())
        });
    }
}

/// The `triples` of `bridgeClSteamSettings`: `count` (register, lo, hi) triples back to back.
fn steam_settings_triples(settings: &SteamSettings) -> Vec<u8> {
    settings.triples().concat()
}

/// The arguments of `bridgeClLinkNotice(state, ceilingKbps, currentKbps)`: the state as the
/// wire has it (0 full, 1 limited, 2 floor) and both bitrates in kbps.
fn link_notice_args(notice: &LinkNotice) -> (i32, i32, i32) {
    let state = match notice.state {
        LinkState::Full => 0,
        LinkState::Limited => 1,
        LinkState::Floor => 2,
    };
    let kbps = |value: u32| i32::try_from(value).unwrap_or(i32::MAX);
    (state, kbps(notice.ceiling_kbps), kbps(notice.current_kbps))
}

/// The arguments of `bridgeClRateChange(serial, bitrateKbps, fpsMillihz, bitrateStatus,
/// bitrateReason, fpsStatus, fpsReason, ownKbps)`: the serial's bits, the stream's bitrate and rate after
/// the request, and each status (0 unchanged, 1 applied, 2 clamped, 3 refused) and reason as
/// the wire has them, then the stream's own bitrate (0 from an older host).
fn rate_change_args(result: &RateChangeResult) -> [i32; 8] {
    let value = |value: u32| i32::try_from(value).unwrap_or(i32::MAX);
    [
        result.serial as i32,
        value(result.bitrate_kbps),
        value(result.fps_millihz),
        result.bitrate.status as i32,
        result.bitrate.reason as i32,
        result.fps.status as i32,
        result.fps.reason as i32,
        value(result.own_kbps),
    ]
}

/// `bridgeClClipboardSyncRefused(reason)`: `MoonBridge.CLIPBOARD_REFUSED_IMAGE` (1) for an
/// image, which the sync here does not carry, else `CLIPBOARD_REFUSED_OTHER` (2).
fn clipboard_refused_code(refused: &Refused) -> i32 {
    match refused {
        Refused::Images => 1,
        _ => 2,
    }
}

/// The arguments of `bridgeClTextInput(kind, inputType, flags, element, left, top, right, bottom)`:
/// kind 0 lower, 1 raise, 2 update; the input type in `InputType` order (0 text to 8 multiline);
/// flags 1 sensitive, 2 no autocorrect, 4 no autocapitalize, 8 enter submits; element id's bits
/// (0 when absent); normalized stream rect coordinates in `0..=65535`, or `-1` when absent.
fn text_input_args(notice: &TextInputNotice) -> [i32; 8] {
    let kind = match notice.kind {
        NoticeKind::Lower => 0,
        NoticeKind::Raise => 1,
        NoticeKind::Update => 2,
    };
    let input_type = match notice.input_type {
        InputType::Text => 0,
        InputType::Number => 1,
        InputType::Decimal => 2,
        InputType::Phone => 3,
        InputType::Email => 4,
        InputType::Url => 5,
        InputType::Password => 6,
        InputType::Search => 7,
        InputType::Multiline => 8,
    };
    let flags = [
        notice.sensitive,
        notice.no_autocorrect,
        notice.no_autocapitalize,
        notice.enter_action,
    ]
    .iter()
    .enumerate()
    .filter(|(_, set)| **set)
    .fold(0, |flags, (bit, _)| flags | 1 << bit);
    let (left, top, right, bottom) = match notice.rect {
        Some(r) => (
            i32::from(r.left),
            i32::from(r.top),
            i32::from(r.right),
            i32::from(r.bottom),
        ),
        None => (-1, -1, -1, -1),
    };
    [
        kind,
        input_type,
        flags,
        notice.element as i32,
        left,
        top,
        right,
        bottom,
    ]
}

/// An extension no record can fit (`capture_us + convert_us` above any `queue_us`), which Java
/// drops for its record as the decoder did, so one bad record leaves the others' extensions.
const UNUSABLE_EXTRA: HostTimingExtra = HostTimingExtra {
    presented_at_us: 0,
    capture_us: u32::MAX,
    convert_us: u32::MAX,
};

const HOST_TIMING_WIRE_VERSION: u8 = 1;

/// The 0x5536 payload `bridgeClHostTiming` hands to Java, encoded in place into `out` without
/// intermediate heap allocations in steady state.
fn encode_host_timing_payload_into(
    records: &[(HostTiming, Option<HostTimingExtra>)],
    out: &mut Vec<u8>,
) {
    out.clear();
    if records.iter().any(|(_, extra)| extra.is_some()) {
        let slice = &records[..records.len().min(HOST_TIMING_EXTENDED_MAX_RECORDS)];
        let needed = HOST_TIMING_HEADER_BYTES
            + slice.len() * (HOST_TIMING_RECORD_BYTES + HOST_TIMING_EXTRA_BYTES);
        if out.capacity() < needed {
            out.reserve(needed - out.len());
        }
        out.extend_from_slice(&[
            HOST_TIMING_WIRE_VERSION,
            slice.len() as u8,
            HOST_TIMING_EXTRA_BYTES as u8,
            0,
        ]);
        for (r, _) in slice {
            for word in [r.frame, r.host_us, r.queue_us, r.encode_us, r.send_us] {
                out.extend_from_slice(&word.to_le_bytes());
            }
        }
        for (_, extra) in slice {
            let x = extra.unwrap_or(UNUSABLE_EXTRA);
            out.extend_from_slice(&x.presented_at_us.to_le_bytes());
            out.extend_from_slice(&x.capture_us.to_le_bytes());
            out.extend_from_slice(&x.convert_us.to_le_bytes());
        }
    } else {
        let slice = &records[..records.len().min(HOST_TIMING_MAX_RECORDS)];
        let needed = HOST_TIMING_HEADER_BYTES + slice.len() * HOST_TIMING_RECORD_BYTES;
        if out.capacity() < needed {
            out.reserve(needed - out.len());
        }
        out.extend_from_slice(&[HOST_TIMING_WIRE_VERSION, slice.len() as u8, 0, 0]);
        for (r, _) in slice {
            for word in [r.frame, r.host_us, r.queue_us, r.encode_us, r.send_us] {
                out.extend_from_slice(&word.to_le_bytes());
            }
        }
    }
}

#[cfg(test)]
fn host_timing_payload(records: &[(HostTiming, Option<HostTimingExtra>)]) -> Vec<u8> {
    let mut out = Vec::new();
    encode_host_timing_payload_into(records, &mut out);
    out
}

impl Listener for Events {
    fn stage_starting(&self, stage: Stage) {
        self.bridge
            .post(self.bridge.m.stage_starting, &[bridge::int(stage as i32)]);
    }

    fn stage_complete(&self, stage: Stage) {
        self.bridge
            .post(self.bridge.m.stage_complete, &[bridge::int(stage as i32)]);
    }

    fn stage_failed(&self, stage: Stage, error: i32) {
        self.bridge.post(
            self.bridge.m.stage_failed,
            &[bridge::int(stage as i32), bridge::int(error)],
        );
    }

    fn host_control_messages(&self, messages: &[u16]) {
        engine::announce_host_messages(messages);
        // Without 0x5548 the curtain the launch asked for lifts now.
        crate::launch_curtain::offered(&self.bridge, messages);
    }

    fn host_packed444_modes(&self, modes: u8) {
        engine::announce_host_packed444_modes(modes);
    }

    fn host_dolby(&self, codecs: u8) {
        engine::announce_host_dolby(codecs);
    }

    fn announced_hdr_format(&self, format: u8) {
        engine::announce_hdr_format(format);
    }

    fn capture_timing(&self, enabled: bool) {
        engine::set_capture_timing(enabled);
    }

    fn connection_started(&self) {
        self.started.store(true, Ordering::SeqCst);
    }

    fn connection_terminated(&self, error: i32) {
        let Some(error) = self
            .termination
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .on_terminated(error)
        else {
            return;
        };
        if !engine::is_current_session(self.session_id) {
            return;
        }
        platform::info(&format!("Connection terminated: {error}"));
        self.bridge
            .post(self.bridge.m.connection_terminated, &[bridge::int(error)]);
    }

    fn control_event(&self, event: ControlEvent) {
        let b = &self.bridge;
        let m = &b.m;
        match event {
            ControlEvent::Rumble {
                controller,
                low_frequency,
                high_frequency,
            } => b.post(
                m.rumble,
                &[
                    bridge::short(controller),
                    bridge::short(low_frequency),
                    bridge::short(high_frequency),
                ],
            ),
            ControlEvent::RumbleTriggers {
                controller,
                left,
                right,
            } => b.post(
                m.rumble_triggers,
                &[
                    bridge::short(controller),
                    bridge::short(left),
                    bridge::short(right),
                ],
            ),
            ControlEvent::SetMotionEventState {
                controller,
                motion_type,
                report_rate_hz,
            } => b.post(
                m.motion_state,
                &[
                    bridge::short(controller),
                    bridge::byte(motion_type),
                    bridge::short(report_rate_hz),
                ],
            ),
            ControlEvent::SetControllerLed {
                controller,
                r,
                g,
                b: blue,
            } => b.post(
                m.controller_led,
                &[
                    bridge::short(controller),
                    bridge::byte(r),
                    bridge::byte(g),
                    bridge::byte(blue),
                ],
            ),
            ControlEvent::AdaptiveTriggers {
                controller,
                event_flags,
                type_left,
                type_right,
                left,
                right,
            } => {
                b.with_env(|env| {
                    let left = env.byte_array_from_slice(&left)?;
                    let right = env.byte_array_from_slice(&right)?;
                    b.void(
                        env,
                        m.adaptive_triggers,
                        &[
                            bridge::short(controller),
                            bridge::byte(event_flags),
                            bridge::byte(type_left),
                            bridge::byte(type_right),
                            bridge::object(&left),
                            bridge::object(&right),
                        ],
                    );
                    Ok(())
                });
            }
            ControlEvent::HdrMode { enabled, metadata } => {
                b.with_env(|env| {
                    // Metadata only with HDR on, as LiGetHdrMetadata answers.
                    let array = match metadata.filter(|_| enabled) {
                        Some(metadata) => {
                            env.byte_array_from_slice(&hdr_metadata_bytes(&metadata))?
                        }
                        None => jni::objects::JByteArray::default(),
                    };
                    b.void(
                        env,
                        m.hdr_mode,
                        &[
                            jni::objects::JValue::Bool(u8::from(enabled)).as_jni(),
                            bridge::object(&array),
                        ],
                    );
                    Ok(())
                });
            }
            ControlEvent::ControllerHaptics(pcm) => {
                self.scratch_bytes_callback(
                    &self.haptics_scratch,
                    true,
                    m.controller_haptics,
                    &[
                        bridge::short(pcm.controller),
                        bridge::int(pcm.sequence as i32),
                    ],
                    &pcm.samples,
                );
            }
            ControlEvent::ControllerSpeaker(pcm) => {
                self.speaker_callback(pcm.controller, pcm.sequence, &pcm.samples);
            }
            ControlEvent::ControllerAudioControl(payload) => {
                self.bytes_callback(m.controller_audio, Some(bridge::int(0x5535)), &payload);
            }
            ControlEvent::HostTiming(records) => {
                self.host_timing_callback(&records);
            }
            ControlEvent::LinkNotice(notice) => {
                let (state, ceiling_kbps, current_kbps) = link_notice_args(&notice);
                b.post(
                    m.link_notice,
                    &[
                        bridge::int(state),
                        bridge::int(ceiling_kbps),
                        bridge::int(current_kbps),
                    ],
                );
            }
            // Android doesn't ask for the host's pipeline rates yet.
            ControlEvent::PipelineRates(_) => {}
            ControlEvent::RateChange(result) => {
                let args = rate_change_args(&result).map(bridge::int);
                b.post(m.rate_change, &args);
            }
            ControlEvent::ScreenChange(outcome) => {
                let args = extras::screen_change_args(&outcome).map(bridge::int);
                b.post(m.screen_change, &args);
            }
            ControlEvent::ClockSync { reply, received } => {
                engine::clock_sync(&reply, platform::monotonic_us_at(received));
            }
            ControlEvent::CaptureClock { reply, received } => {
                engine::capture_clock_reply(&reply, platform::monotonic_us_at(received));
            }
            ControlEvent::CursorShape(shape) => {
                self.bytes_callback(m.cursor_shape, None, &cursor_shape_message(&shape));
            }
            ControlEvent::CursorPosition(pos) => b.post(
                m.cursor_position,
                &[
                    jni::objects::JValue::Bool(u8::from(pos.visible)).as_jni(),
                    bridge::int(i32::from(pos.x_norm)),
                    bridge::int(i32::from(pos.y_norm)),
                    bridge::int(pos.seq as i32),
                ],
            ),
            // Automatic mouse mode: flags (1 visible, 2 clipped, 4 composited), position, clip
            // (inclusive, 0 without the clipped flag) and seq, normalized like the wire.
            ControlEvent::CursorState(state) => {
                let clip = state.clip.unwrap_or_default();
                let flags = i32::from(state.visible)
                    | if state.clip.is_some() { 2 } else { 0 }
                    | if state.composited { 4 } else { 0 };
                b.post(
                    m.cursor_state,
                    &[
                        bridge::int(flags),
                        bridge::int(i32::from(state.x_norm)),
                        bridge::int(i32::from(state.y_norm)),
                        bridge::int(i32::from(clip[0])),
                        bridge::int(i32::from(clip[1])),
                        bridge::int(i32::from(clip[2])),
                        bridge::int(i32::from(clip[3])),
                        bridge::int(state.seq as i32),
                    ],
                )
            }
            ControlEvent::CursorShapeRejected(reason) => {
                platform::warn(&format!("Dropping a cursor shape message: {reason}"));
            }
            // The session has already handed the model to the stream's FrameWarp; the renderers
            // and the overlay read it from there.
            ControlEvent::FrameWarpModel(model) => {
                platform::info(&crate::frame_warp::model_line(&model));
            }
            ControlEvent::SteamHaptic(haptic) => {
                self.scratch_bytes_callback(
                    &self.steam_haptic_scratch,
                    true,
                    m.steam_haptic,
                    &[bridge::short(haptic.controller)],
                    haptic.report(),
                );
            }
            ControlEvent::SteamSettings(settings) => {
                b.with_env(|env| {
                    let triples = env.byte_array_from_slice(&steam_settings_triples(&settings))?;
                    b.void(
                        env,
                        m.steam_settings,
                        &[
                            bridge::short(settings.controller),
                            bridge::byte(settings.command),
                            bridge::object(&triples),
                        ],
                    );
                    Ok(())
                });
            }
            ControlEvent::SteamRejected {
                message_type,
                error,
            } => {
                platform::warn(&format!(
                    "Dropping Steam Controller message {message_type:#06x}: {error:?}"
                ));
            }
            ControlEvent::ConnectionStatus(status) => {
                let code = match status {
                    ConnectionStatus::Okay => 0,
                    ConnectionStatus::Poor => 1,
                };
                b.post(m.connection_status, &[bridge::int(code)]);
            }
            ControlEvent::Roam(event @ RoamEvent::Failed { .. }) => {
                platform::warn(&event.to_string());
            }
            ControlEvent::Roam(event) => platform::info(&event.to_string()),
            ControlEvent::TextInput(notice) => {
                let args = text_input_args(&notice);
                b.post(
                    m.text_input,
                    &[
                        bridge::int(args[0]),
                        bridge::int(args[1]),
                        bridge::int(args[2]),
                        bridge::int(args[3]),
                        bridge::int(args[4]),
                        bridge::int(args[5]),
                        bridge::int(args[6]),
                        bridge::int(args[7]),
                    ],
                );
            }
            ControlEvent::Usb(message) => crate::usb::on_message(message),
            ControlEvent::ClipboardSync(frame) => {
                let refused = match engine::clipboard_sync_received(frame) {
                    Some(Received::Apply(ClipboardItem::Text(text))) => {
                        b.with_env(|env| {
                            let text = env.new_string(text)?;
                            b.void(env, m.clipboard_sync, &[bridge::object(text.as_ref())]);
                            Ok(())
                        });
                        return;
                    }
                    Some(Received::Apply(ClipboardItem::Png(png))) => {
                        b.with_env(|env| {
                            let bytes = env.byte_array_from_slice(&png)?;
                            b.void(
                                env,
                                m.clipboard_sync_image,
                                &[
                                    bridge::object(bytes.as_ref()),
                                    bridge::object(jni::objects::JObject::null().as_ref()),
                                ],
                            );
                            Ok(())
                        });
                        return;
                    }
                    Some(Received::Apply(ClipboardItem::TextAndPng { text, png })) => {
                        b.with_env(|env| {
                            let bytes = env.byte_array_from_slice(&png)?;
                            let text = env.new_string(text)?;
                            b.void(
                                env,
                                m.clipboard_sync_image,
                                &[
                                    bridge::object(bytes.as_ref()),
                                    bridge::object(text.as_ref()),
                                ],
                            );
                            Ok(())
                        });
                        return;
                    }
                    Some(Received::Apply(ClipboardItem::BlobRef {
                        reference,
                        compound_text,
                    })) => {
                        b.with_env(|env| {
                            let id = env.new_string(&reference.id)?;
                            let mime = env.new_string(&reference.mime)?;
                            let text_obj = match compound_text {
                                Some(t) => jni::objects::JObject::from(env.new_string(t)?),
                                None => jni::objects::JObject::null(),
                            };
                            b.void(
                                env,
                                m.clipboard_sync_blob_ref,
                                &[
                                    bridge::object(id.as_ref()),
                                    bridge::object(mime.as_ref()),
                                    bridge::long(reference.size as i64),
                                    bridge::object(text_obj.as_ref()),
                                ],
                            );
                            Ok(())
                        });
                        return;
                    }
                    Some(Received::Apply(
                        ClipboardItem::Files(_) | ClipboardItem::FileChunkRequest(_),
                    )) => Refused::Files,
                    Some(Received::Refused(refused)) => refused,
                    Some(Received::Nothing) => return,
                    None => {
                        platform::warn(
                            "Clipboard sync: dropped a copy from the host, the sync is off",
                        );
                        return;
                    }
                };
                platform::warn(&format!(
                    "Clipboard sync: refused the host's copy: {}",
                    refused.reason()
                ));
                b.post(
                    m.clipboard_sync_refused,
                    &[bridge::int(clipboard_refused_code(&refused))],
                );
            }
            ControlEvent::ClipboardSyncRejected(bytes) => {
                platform::warn(&format!(
                    "Clipboard sync: dropped a {bytes}-byte message that is not a clipboard frame"
                ));
                b.post(m.clipboard_sync_refused, &[bridge::int(2)]);
            }
            ControlEvent::QuickSuspend(state) => {
                let (ints, since_ms) = extras::quick_suspend_args(&state);
                let args = [
                    bridge::int(ints[0]),
                    bridge::int(ints[1]),
                    bridge::int(ints[2]),
                    bridge::int(ints[3]),
                    bridge::long(since_ms),
                ];
                b.post(m.quick_suspend, &args);
            }
            ControlEvent::StreamDvrState(state) => {
                let (ints, longs) = extras::dvr_state_args(&state);
                let args = [
                    bridge::int(ints[0]),
                    bridge::int(ints[1]),
                    bridge::int(ints[2]),
                    bridge::int(ints[3]),
                    bridge::int(ints[4]),
                    bridge::int(ints[5]),
                    bridge::long(longs[0]),
                    bridge::long(longs[1]),
                ];
                b.post(m.dvr_state, &args);
            }
            ControlEvent::StreamDvrClip(clip) => {
                let (ints, bytes) = extras::dvr_clip_args(&clip);
                let args = [
                    bridge::int(ints[0]),
                    bridge::int(ints[1]),
                    bridge::int(ints[2]),
                    bridge::int(ints[3]),
                    bridge::long(bytes),
                ];
                b.post(m.dvr_clip, &args);
            }
            ControlEvent::AccessNotice(notice) => {
                let seconds = match notice {
                    rubylight_protocol::access::Notice::Ending(left) => left as i32,
                    rubylight_protocol::access::Notice::Ended => 0,
                };
                b.post(m.access_notice, &[bridge::int(seconds)])
            }
            ControlEvent::GuestsChanged => b.post(m.guests_changed, &[]),
            // Android doesn't ask for it: no Steam runs there.
            ControlEvent::RunningGame(_) => {}
            // The curtain's rules run here (launch_curtain.rs); Java reads the result.
            ControlEvent::LaunchCurtain(state) => crate::launch_curtain::heard(b, state),
            ControlEvent::PartyAudio(state) => {
                if let Some(bytes) = state.encode() {
                    self.bytes_callback(m.party_audio, None, &bytes);
                }
            }
            // The session reports terminations through connection_terminated.
            ControlEvent::Terminated { .. } => {}
        }
    }

    fn log(&self, message: &str) {
        platform::info(message);
    }

    fn warn(&self, message: &str) {
        platform::warn(message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timing(frame: u32) -> HostTiming {
        HostTiming {
            frame,
            host_us: 900,
            queue_us: 300,
            encode_us: 200,
            send_us: 100,
        }
    }

    const EXTRA: HostTimingExtra = HostTimingExtra {
        presented_at_us: 7_000_000_001,
        capture_us: 100,
        convert_us: 150,
    };

    #[test]
    fn a_refused_clipboard_copy_reaches_java_as_image_or_other() {
        assert_eq!(clipboard_refused_code(&Refused::Images), 1);
        for other in [Refused::Reference, Refused::Text, Refused::Kind(9)] {
            assert_eq!(clipboard_refused_code(&other), 2);
        }
    }

    #[test]
    fn steam_settings_reach_java_as_count_triples() {
        use rubylight_protocol::steam_controller::{
            STEAM_SETTINGS_LOAD_DEFAULTS, STEAM_SETTINGS_SET_VALUES,
        };
        let write = SteamSettings::new(0, STEAM_SETTINGS_SET_VALUES, &[[0x30, 1, 2], [0x31, 3, 4]])
            .unwrap();
        assert_eq!(steam_settings_triples(&write), [0x30, 1, 2, 0x31, 3, 4]);
        let defaults = SteamSettings::new(0, STEAM_SETTINGS_LOAD_DEFAULTS, &[]).unwrap();
        assert!(steam_settings_triples(&defaults).is_empty());
    }

    #[test]
    fn a_link_notice_reaches_java_as_state_and_bitrates() {
        use rubylight_protocol::control::LinkReason;
        let notice = |state, reason| LinkNotice {
            state,
            reason,
            ceiling_kbps: 150_000,
            current_kbps: 75_000,
        };
        assert_eq!(
            link_notice_args(&notice(LinkState::Full, LinkReason::None)),
            (0, 150_000, 75_000)
        );
        assert_eq!(
            link_notice_args(&notice(LinkState::Limited, LinkReason::Network)),
            (1, 150_000, 75_000)
        );
        assert_eq!(
            link_notice_args(&notice(LinkState::Floor, LinkReason::Network)).0,
            2
        );
        let huge = LinkNotice {
            ceiling_kbps: u32::MAX,
            ..notice(LinkState::Limited, LinkReason::Network)
        };
        assert_eq!(link_notice_args(&huge).1, i32::MAX);
    }

    #[test]
    fn a_rate_change_result_reaches_java_as_its_wire_values() {
        use rubylight_protocol::rate_change::{Outcome, Reason};
        let result = RateChangeResult {
            serial: u32::MAX,
            bitrate_kbps: 150_000,
            fps_millihz: 60_000,
            bitrate: Outcome::clamped(Reason::HostLimit),
            fps: Outcome::refused(Reason::Other),
            own_kbps: 200_000,
        };
        assert_eq!(
            rate_change_args(&result),
            [-1, 150_000, 60_000, 2, 4, 3, 255, 200_000]
        );
        let huge = RateChangeResult {
            bitrate_kbps: u32::MAX,
            bitrate: Outcome::APPLIED,
            fps: Outcome::UNCHANGED,
            own_kbps: 0,
            ..result
        };
        assert_eq!(
            rate_change_args(&huge),
            [-1, i32::MAX, 60_000, 1, 0, 0, 0, 0]
        );
    }

    #[test]
    fn a_text_input_notice_reaches_java_as_its_wire_values() {
        let raise = TextInputNotice {
            kind: NoticeKind::Raise,
            input_type: InputType::Password,
            sensitive: true,
            no_autocorrect: false,
            no_autocapitalize: true,
            enter_action: true,
            serial: 7,
            selection_start: 0,
            selection_end: 0,
            text: String::new(),
            element: 0,
            rect: None,
        };
        assert_eq!(
            text_input_args(&raise),
            [1, 6, 1 | 4 | 8, 0, -1, -1, -1, -1]
        );
        // The element id's bits, the top one too, plus normalized field rect when present.
        let high = TextInputNotice {
            element: 0x8000_0001,
            rect: Some(rubylight_protocol::text_input::FieldRect {
                left: 1000,
                top: 2000,
                right: 30000,
                bottom: 50000,
            }),
            ..raise.clone()
        };
        assert_eq!(
            text_input_args(&high),
            [
                1,
                6,
                1 | 4 | 8,
                0x8000_0001_u32 as i32,
                1000,
                2000,
                30000,
                50000
            ]
        );
        let kinds = [NoticeKind::Lower, NoticeKind::Raise, NoticeKind::Update];
        let types = [
            InputType::Text,
            InputType::Number,
            InputType::Decimal,
            InputType::Phone,
            InputType::Email,
            InputType::Url,
            InputType::Password,
            InputType::Search,
            InputType::Multiline,
        ];
        for kind in kinds {
            for input_type in types {
                for flags in 0..16 {
                    let notice = TextInputNotice {
                        kind,
                        input_type,
                        sensitive: flags & 1 != 0,
                        no_autocorrect: flags & 2 != 0,
                        no_autocapitalize: flags & 4 != 0,
                        enter_action: flags & 8 != 0,
                        ..raise.clone()
                    };
                    // Java reads what the host wrote: kind, type and flags bytes.
                    let wire = notice.encode().unwrap();
                    let expected = [
                        i32::from(wire[1]),
                        i32::from(wire[2]),
                        i32::from(wire[3]),
                        0,
                        -1,
                        -1,
                        -1,
                        -1,
                    ];
                    assert_eq!(text_input_args(&notice), expected, "{notice:?}");
                }
            }
        }
    }

    #[test]
    fn host_timing_extension_reaches_java() {
        let records: Vec<_> = (0..17).map(|n| (timing(n), Some(EXTRA))).collect();
        let payload = host_timing_payload(&records);
        assert_eq!(payload.len(), 4 + 17 * 36);
        assert_eq!(
            HostTiming::decode_report_with(&payload).unwrap(),
            records,
            "the decoder (and Java, which follows it) sees every extension"
        );
    }

    #[test]
    fn host_timing_without_an_extension_stays_a_v1_report() {
        let records = vec![(timing(1), None), (timing(2), None)];
        let payload = host_timing_payload(&records);
        assert_eq!(payload, HostTiming::encode_report(&[timing(1), timing(2)]));
    }

    #[test]
    fn one_record_without_an_extension_keeps_the_others() {
        let mixed = vec![
            (timing(1), Some(EXTRA)),
            (timing(2), None),
            (timing(3), Some(EXTRA)),
        ];
        let payload = host_timing_payload(&mixed);
        assert_eq!(
            HostTiming::decode_report_with(&payload).unwrap(),
            mixed,
            "the middle record is read without an extension, as Java reads it"
        );
    }

    #[test]
    fn termination_gate_holds_early_error_until_publish_and_rejects_inactive_sessions() {
        let mut gate = TerminationGate::new();
        assert_eq!(gate.on_terminated(-100), None);
        // Subsequent errors before publish do not overwrite the first held error.
        assert_eq!(gate.on_terminated(-200), None);
        assert_eq!(gate.publish(), Some(-100));
        // Publishing a second time returns nothing; errors after publish pass through directly.
        assert_eq!(gate.publish(), None);
        assert_eq!(gate.on_terminated(-300), Some(-300));
        // Without a published session in ENGINE, no session id is current (id 0 is never current).
        assert!(!engine::is_current_session(0));
        assert!(!engine::is_current_session(42));
    }

    #[test]
    fn scratch_alloc_size_reuses_exact_for_haptics_and_grows_for_host_timing() {
        // Exact mode: allocates initially, reuses when length matches, reallocates on size change.
        assert_eq!(scratch_alloc_size(192, 0, false, true), Some(192));
        assert_eq!(scratch_alloc_size(192, 192, true, true), None);
        assert_eq!(scratch_alloc_size(384, 192, true, true), Some(384));
        assert_eq!(scratch_alloc_size(192, 384, true, true), Some(192));

        // Grow-only mode: reuses when capacity >= needed, grows by 1.5x when exceeded.
        assert_eq!(scratch_alloc_size(40, 0, false, false), Some(40));
        assert_eq!(scratch_alloc_size(24, 40, true, false), None);
        assert_eq!(scratch_alloc_size(40, 40, true, false), None);
        assert_eq!(scratch_alloc_size(44, 40, true, false), Some(60));
        assert_eq!(scratch_alloc_size(200, 60, true, false), Some(200));
    }

    #[test]
    fn host_timing_payload_into_reuses_capacity_and_matches_protocol_encoders() {
        let base_only = vec![(timing(1), None), (timing(2), None)];
        let extended = vec![(timing(1), Some(EXTRA)), (timing(2), Some(EXTRA))];
        let mut buf = Vec::with_capacity(1024);
        let ptr_before = buf.as_ptr();
        let cap_before = buf.capacity();

        encode_host_timing_payload_into(&base_only, &mut buf);
        assert_eq!(buf, HostTiming::encode_report(&[timing(1), timing(2)]));
        assert_eq!(buf.as_ptr(), ptr_before);
        assert_eq!(buf.capacity(), cap_before);

        encode_host_timing_payload_into(&extended, &mut buf);
        assert_eq!(
            buf,
            HostTiming::encode_report_with(&[(timing(1), EXTRA), (timing(2), EXTRA)])
        );
        assert_eq!(buf.as_ptr(), ptr_before);
        assert_eq!(buf.capacity(), cap_before);
    }

    #[test]
    fn encode_speaker_pcm_into_matches_haptics_encode_and_reuses_capacity() {
        let samples = vec![0x3Au8; haptics::MAX_FRAMES * haptics::FRAME_BYTES];
        let mut buf = Vec::with_capacity(haptics::MAX_PAYLOAD);
        let ptr_before = buf.as_ptr();
        let cap_before = buf.capacity();

        assert!(encode_speaker_pcm_into(3, 98_765, &samples, &mut buf));
        assert_eq!(buf, haptics::encode(3, 98_765, &samples).unwrap());
        assert_eq!(buf.as_ptr(), ptr_before);
        assert_eq!(buf.capacity(), cap_before);

        assert!(encode_speaker_pcm_into(0, 1, &[1, 2, 3, 4], &mut buf));
        assert_eq!(buf, haptics::encode(0, 1, &[1, 2, 3, 4]).unwrap());
        assert_eq!(buf.as_ptr(), ptr_before);
        assert_eq!(buf.capacity(), cap_before);

        // Invalid inputs match haptics::encode rejection.
        assert!(!encode_speaker_pcm_into(16, 0, &[0; 4], &mut buf));
        assert!(!encode_speaker_pcm_into(0, 0, &[], &mut buf));
        assert!(!encode_speaker_pcm_into(0, 0, &[0; 5], &mut buf));
        assert!(!encode_speaker_pcm_into(
            0,
            0,
            &vec![0u8; (haptics::MAX_FRAMES + 1) * haptics::FRAME_BYTES],
            &mut buf
        ));
    }
}
