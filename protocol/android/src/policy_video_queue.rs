//! JNI bridge for `NightjarPolicyJni`: decoder queue policy (`DecoderQueuePolicy`), display
//! queue watch (`DisplayQueueWatch`), present scheduler lateness & counters
//! (`PresentSchedulerState`), recovery backoff (`DecoderRecoveryBackoff`), and pure decoder
//! hang/catch-up helpers (`MediaCodecDecoderRenderer`).

use jni::JNIEnv;
use jni::objects::{JClass, JLongArray, JString};
use jni::sys::{JNI_FALSE, jboolean, jdouble, jint, jlong, jstring};
use nightjar_policy::video_queue::{
    self, CompositorWatch, Debt, DecoderRecoveryBackoff, DisplayGate, DisplayQueueWatch,
    HungDecoderAction, InFlight, PresentSchedulerState, RecentLevel, Residency,
};

use crate::policy::jbool;
use crate::policy_recovery::new_jstring;
use crate::slab::MutexSlab;
use crate::string;

struct DebtSlot {
    inner: Debt,
    pending_event: Option<String>,
}

impl DebtSlot {
    fn new() -> Self {
        Self {
            inner: Debt::new(),
            pending_event: None,
        }
    }

    fn sync_event(&mut self) {
        if let Some(event) = self.inner.take_event() {
            self.pending_event = Some(event);
        }
    }
}

struct DisplayWatchSlot {
    inner: DisplayQueueWatch,
    pending_event: Option<String>,
}

impl DisplayWatchSlot {
    fn new() -> Self {
        Self {
            inner: DisplayQueueWatch::new(),
            pending_event: None,
        }
    }

    fn sync_event(&mut self) {
        if let Some(event) = self.inner.take_event() {
            self.pending_event = Some(event);
        }
    }
}

static RESIDENCY_SLAB: MutexSlab<Residency> = MutexSlab::new();
static DISPLAY_GATE_SLAB: MutexSlab<DisplayGate> = MutexSlab::new();
static RECENT_LEVEL_SLAB: MutexSlab<RecentLevel> = MutexSlab::new();
static DEBT_SLAB: MutexSlab<DebtSlot> = MutexSlab::new();
static IN_FLIGHT_SLAB: MutexSlab<InFlight> = MutexSlab::new();
static DISPLAY_WATCH_SLAB: MutexSlab<DisplayWatchSlot> = MutexSlab::new();
static PRESENT_SCHEDULER_SLAB: MutexSlab<PresentSchedulerState> = MutexSlab::new();
static RECOVERY_BACKOFF_SLAB: MutexSlab<DecoderRecoveryBackoff> = MutexSlab::new();
static COMPOSITOR_WATCH_SLAB: MutexSlab<CompositorWatch> = MutexSlab::new();

fn opt_jstring(env: &JNIEnv, text: Option<String>) -> jstring {
    match text {
        Some(s) => new_jstring(env, &s),
        None => std::ptr::null_mut(),
    }
}

// --- Slab Lifecycle (0=Residency, 1=DisplayGate, 2=RecentLevel, 3=Debt, 4=InFlight,
//                      5=DisplayQueueWatch, 6=PresentSchedulerState, 7=DecoderRecoveryBackoff,
//                      8=CompositorWatch) ---

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_queueSlabCreate(
    _: JNIEnv,
    _: JClass,
    kind: jint,
) -> jlong {
    match kind {
        0 => RESIDENCY_SLAB.insert(Residency::new()),
        1 => DISPLAY_GATE_SLAB.insert(DisplayGate::new()),
        2 => RECENT_LEVEL_SLAB.insert(RecentLevel::new()),
        3 => DEBT_SLAB.insert(DebtSlot::new()),
        4 => IN_FLIGHT_SLAB.insert(InFlight::new()),
        5 => DISPLAY_WATCH_SLAB.insert(DisplayWatchSlot::new()),
        6 => PRESENT_SCHEDULER_SLAB.insert(PresentSchedulerState::new()),
        7 => RECOVERY_BACKOFF_SLAB.insert(DecoderRecoveryBackoff::new()),
        _ => COMPOSITOR_WATCH_SLAB.insert(CompositorWatch::new()),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_queueSlabDestroy(
    _: JNIEnv,
    _: JClass,
    kind: jint,
    handle: jlong,
) {
    match kind {
        0 => _ = RESIDENCY_SLAB.remove(handle),
        1 => _ = DISPLAY_GATE_SLAB.remove(handle),
        2 => _ = RECENT_LEVEL_SLAB.remove(handle),
        3 => _ = DEBT_SLAB.remove(handle),
        4 => _ = IN_FLIGHT_SLAB.remove(handle),
        5 => _ = DISPLAY_WATCH_SLAB.remove(handle),
        6 => _ = PRESENT_SCHEDULER_SLAB.remove(handle),
        7 => _ = RECOVERY_BACKOFF_SLAB.remove(handle),
        _ => _ = COMPOSITOR_WATCH_SLAB.remove(handle),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_recoveryBackoffCreate(
    env: JNIEnv,
    _: JClass,
    delays_ms: JLongArray,
) -> jlong {
    let backoff = if let Some(len) = crate::bridge::array_len(&env, &delays_ms) {
        let mut buf = vec![0i64; len];
        if len > 0
            && crate::bridge::clear_err(&env, env.get_long_array_region(&delays_ms, 0, &mut buf))
                .is_none()
        {
            DecoderRecoveryBackoff::new()
        } else {
            DecoderRecoveryBackoff::with_delays(buf)
        }
    } else {
        DecoderRecoveryBackoff::new()
    };
    RECOVERY_BACKOFF_SLAB.insert(backoff)
}

// --- Stateless DecoderQueuePolicy ---

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_decoderOutputLimit(
    mut env: JNIEnv,
    _: JClass,
    decoder_name: JString,
    advertised_low_latency: jboolean,
    drop_late_frames: jboolean,
    recovered: jboolean,
) -> jint {
    let name = string(&mut env, &decoder_name).unwrap_or_default();
    video_queue::output_limit(
        &name,
        advertised_low_latency != JNI_FALSE,
        drop_late_frames != JNI_FALSE,
        recovered != JNI_FALSE,
    )
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_decoderWatchesDisplayQueue(
    mut env: JNIEnv,
    _: JClass,
    decoder_name: JString,
) -> jboolean {
    let name = string(&mut env, &decoder_name).unwrap_or_default();
    jbool(video_queue::watches_display_queue(&name))
}

// --- Residency / DisplayGate / RecentLevel / Debt / InFlight ---

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_residencyOp(
    _: JNIEnv,
    _: JClass,
    op: jint,
    handle: jlong,
    a: jlong,
    b: jlong,
) -> jlong {
    RESIDENCY_SLAB
        .with(handle, |r| match op {
            0 => r.on_output(a, b),
            1 => {
                r.track(a, b);
                0
            }
            2 => jlong::from(r.should_drop(a as i32)),
            3 => {
                r.on_dropped();
                0
            }
            _ => {
                r.reset();
                0
            }
        })
        .unwrap_or(0)
}

/// Consolidated per-frame residency update (`on_output` + `track` + `should_drop`) under one
/// JNI crossing and slab lock. Packs `(excess_ns << 1) | should_drop`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_residencyOnOutputAndTrack(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
    input_to_output_ns: jlong,
    now_ns: jlong,
    content_interval_ns: jlong,
    depth: jint,
) -> jlong {
    RESIDENCY_SLAB
        .with(handle, |r| {
            let excess = r.on_output(input_to_output_ns, now_ns).max(0);
            r.track(excess, content_interval_ns);
            let should_drop = r.should_drop(depth);
            (excess.min(i64::MAX >> 1) << 1) | i64::from(should_drop)
        })
        .unwrap_or(0)
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_displayGateOp(
    _: JNIEnv,
    _: JClass,
    op: jint,
    handle: jlong,
    a: jlong,
    b: jlong,
    c: jlong,
    fa: jboolean,
    fb: jboolean,
) -> jlong {
    DISPLAY_GATE_SLAB
        .with(handle, |g| match op {
            0 => {
                g.on_output(a, b, c, fa != JNI_FALSE, fb != JNI_FALSE);
                0
            }
            1 => jlong::from(g.held()),
            2 => {
                g.clear();
                0
            }
            _ => {
                g.reset();
                0
            }
        })
        .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_displayGateStillHeld(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
    min_buckets: jint,
    max_slope: jdouble,
) -> jboolean {
    jbool(
        DISPLAY_GATE_SLAB
            .with(handle, |g| g.still_held(min_buckets, max_slope))
            .unwrap_or(false),
    )
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_recentLevelOp(
    _: JNIEnv,
    _: JClass,
    op: jint,
    handle: jlong,
    a: jlong,
    b: jlong,
) -> jlong {
    RECENT_LEVEL_SLAB
        .with(handle, |rl| match op {
            0 => {
                rl.add(a, b);
                0
            }
            1 => rl.low_ns(),
            2 => rl.last_ns(),
            _ => {
                rl.reset();
                0
            }
        })
        .unwrap_or(0)
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_debtOp(
    _: JNIEnv,
    _: JClass,
    op: jint,
    handle: jlong,
    a: jlong,
    b: jlong,
    c: jlong,
    d: jlong,
    e: jint,
    flag: jboolean,
) -> jlong {
    DEBT_SLAB
        .with(handle, |slot| match op {
            0 => {
                slot.inner.watch_display(flag != JNI_FALSE);
                0
            }
            1 => jlong::from(slot.inner.watches_display()),
            2 => {
                let excess = slot.inner.on_output(a, b, c, d, e);
                slot.sync_event();
                excess
            }
            3 => jlong::from(slot.inner.should_drop()),
            4 => {
                slot.inner.on_dropped();
                slot.sync_event();
                jlong::from(slot.pending_event.is_some())
            }
            5 => {
                slot.inner.on_no_newer();
                slot.sync_event();
                jlong::from(slot.pending_event.is_some())
            }
            6 => {
                slot.inner.reset();
                slot.pending_event = None;
                0
            }
            // Coalesced per-frame output step: runs on_output + should_drop + event check
            // under a single JNI crossing and DEBT_SLAB lock.
            _ => {
                let excess = slot.inner.on_output(a, b, c, d, e);
                slot.sync_event();
                let should_drop = slot.inner.should_drop();
                let has_event = slot.pending_event.is_some();
                (excess.clamp(0, i64::MAX >> 2) << 2)
                    | (jlong::from(has_event) << 1)
                    | jlong::from(should_drop)
            }
        })
        .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_debtTakeEvent(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jstring {
    let event = DEBT_SLAB
        .with(handle, |slot| {
            slot.pending_event
                .take()
                .or_else(|| slot.inner.take_event())
        })
        .flatten();
    opt_jstring(&env, event)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_inFlightCountAndRelease(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
    now_ns: jlong,
    codec_pts_us: jlong,
    due_at_ns: jlong,
) -> jint {
    IN_FLIGHT_SLAB
        .with(handle, |inf| {
            let count = inf.count(now_ns);
            inf.on_released(codec_pts_us, due_at_ns);
            count
        })
        .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_inFlightOp(
    _: JNIEnv,
    _: JClass,
    op: jint,
    handle: jlong,
    a: jlong,
    b: jlong,
) -> jlong {
    IN_FLIGHT_SLAB
        .with(handle, |inf| match op {
            0 => {
                inf.on_released(a, b);
                0
            }
            1 => {
                inf.on_rendered(a);
                0
            }
            2 => jlong::from(inf.count(a)),
            3 => jlong::from(inf.full(a)),
            _ => {
                inf.reset();
                0
            }
        })
        .unwrap_or(0)
}

// --- DisplayQueueWatch ---

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_displayQueueApplies(
    _: JNIEnv,
    _: JClass,
    setting_on: jboolean,
    latency_or_balanced: jboolean,
    scheduled: jboolean,
    render_callbacks: jboolean,
    vrr: jboolean,
    stream_frame_rate_milli_hz: jint,
    refresh_ns: jlong,
) -> jboolean {
    jbool(DisplayQueueWatch::applies(
        setting_on != JNI_FALSE,
        latency_or_balanced != JNI_FALSE,
        scheduled != JNI_FALSE,
        render_callbacks != JNI_FALSE,
        vrr != JNI_FALSE,
        stream_frame_rate_milli_hz,
        refresh_ns,
    ))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_displayQueueOp(
    _: JNIEnv,
    _: JClass,
    op: jint,
    handle: jlong,
    a: jlong,
    b: jlong,
    c: jlong,
) -> jlong {
    DISPLAY_WATCH_SLAB
        .with(handle, |slot| match op {
            0 => {
                slot.inner.configure_mode(c != 0, a, b != 0);
                slot.sync_event();
                jlong::from(slot.pending_event.is_some())
            }
            1 => {
                slot.inner.on_rendered_waits(a, b, c);
                slot.sync_event();
                jlong::from(slot.pending_event.is_some())
            }
            _ => {
                let drop = slot.inner.take_drop(a);
                slot.sync_event();
                jlong::from(drop) | (jlong::from(slot.pending_event.is_some()) << 1)
            }
        })
        .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_displayQueueTakeEvent(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jstring {
    let event = DISPLAY_WATCH_SLAB
        .with(handle, |slot| {
            slot.pending_event
                .take()
                .or_else(|| slot.inner.take_event())
        })
        .flatten();
    opt_jstring(&env, event)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_compositorWatchOp(
    _: JNIEnv,
    _: JClass,
    op: jint,
    handle: jlong,
    a: jlong,
    b: jlong,
    flag: jboolean,
) -> jlong {
    COMPOSITOR_WATCH_SLAB
        .with(handle, |w| match op {
            0 => {
                w.reset_window();
                0
            }
            1 => {
                w.on_released(a.max(0) as u64, flag != JNI_FALSE);
                0
            }
            2 => {
                w.on_rendered(a.max(0) as u64, b.max(0) as u64, b.max(0) as u64);
                0
            }
            3 => jlong::from(w.poll(a.max(0) as u64, flag != JNI_FALSE, b != 0) as i32),
            // Above the refresh rate: its interval, negative while the player keeps the layer on.
            8 => {
                let interval = Some(b.unsigned_abs());
                let overlay = flag != JNI_FALSE;
                jlong::from(w.poll_for_refresh(a.max(0) as u64, overlay, b < 0, interval) as i32)
            }
            4 => i64::from(w.is_locked_on()),
            5 => i64::from(w.start_remembered_probe(a.max(0) as u64)),
            6 => i64::from(w.is_callback_recovery_locked()),
            7 => {
                w.on_untimed_callback(a.max(0) as u64);
                0
            }
            9 => i64::from(w.remembered_probe_failed()),
            10 => {
                w.keep_from_start();
                0
            }
            _ => 0,
        })
        .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_compositorWatchTakeEvent(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jstring {
    let event = COMPOSITOR_WATCH_SLAB
        .with(handle, |w| w.take_event())
        .flatten();
    opt_jstring(&env, event)
}

// --- PresentSchedulerState ---

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_presentSchedulerIsLate(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
    host_us: jlong,
    ready_ns: jlong,
    content_interval_ns: jlong,
) -> jboolean {
    jbool(
        PRESENT_SCHEDULER_SLAB
            .with(handle, |ps| {
                ps.is_late(host_us, ready_ns, content_interval_ns)
            })
            .unwrap_or(false),
    )
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_presentSchedulerOp(
    _: JNIEnv,
    _: JClass,
    op: jint,
    handle: jlong,
    flag: jboolean,
) -> jlong {
    PRESENT_SCHEDULER_SLAB
        .with(handle, |ps| match op {
            0 => {
                ps.reset();
                0
            }
            1 => {
                ps.on_planned(flag != JNI_FALSE);
                0
            }
            2 => {
                ps.on_late_dropped();
                0
            }
            3 => {
                ps.on_governor_dropped();
                0
            }
            4 => {
                ps.on_cap_dropped();
                0
            }
            5 => {
                ps.on_cap_held();
                0
            }
            6 => ps.late_dropped(),
            7 => ps.governor_dropped(),
            8 => ps.cap_dropped(),
            _ => ps.cap_held(),
        })
        .unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_presentSchedulerOverlayLine(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jstring {
    let line = PRESENT_SCHEDULER_SLAB
        .with(handle, |ps| ps.overlay_line())
        .flatten();
    opt_jstring(&env, line)
}

// --- DecoderRecoveryBackoff & Pure MediaCodecDecoderRenderer Helpers ---

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_recoveryBackoffOp(
    _: JNIEnv,
    _: JClass,
    op: jint,
    handle: jlong,
    frames_out: jint,
) -> jlong {
    RECOVERY_BACKOFF_SLAB
        .with(handle, |b| match op {
            0 => b.before_recovery(frames_out),
            _ => jlong::from(b.recoveries_without_frame()),
        })
        .unwrap_or(-1)
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_decoderRecoveryOp(
    _: JNIEnv,
    _: JClass,
    op: jint,
    has_vendor_keys: jboolean,
    has_decoder: jboolean,
    already_hung_with_keys: jboolean,
    attempts: jint,
    frames_out: jint,
    frames_out_at_last_recovery: jint,
    frames_out_at_hang_reset: jint,
    uptime_ms: jlong,
    uptime_at_last_recovery_ms: jlong,
    uptime_at_hang_reset_ms: jlong,
) -> jint {
    match op {
        0 => {
            let (left, refilled) = video_queue::recovery_attempts_left(
                attempts,
                frames_out,
                frames_out_at_last_recovery,
                uptime_ms,
                uptime_at_last_recovery_ms,
            );
            jint::from(left) | (jint::from(refilled) << 1)
        }
        1 => jint::from(video_queue::ran_well_since_hang_reset(
            frames_out,
            frames_out_at_hang_reset,
            uptime_ms,
            uptime_at_hang_reset_ms,
        )),
        _ => {
            let decision = video_queue::hung_decoder_decision(
                has_vendor_keys != JNI_FALSE,
                has_decoder != JNI_FALSE,
                already_hung_with_keys != JNI_FALSE,
                attempts,
                frames_out,
                frames_out_at_last_recovery,
                frames_out_at_hang_reset,
                uptime_ms,
                uptime_at_last_recovery_ms,
                uptime_at_hang_reset_ms,
            );
            let code = match decision.action {
                HungDecoderAction::GiveUp => 0,
                HungDecoderAction::ResetWithKeys => 1,
                HungDecoderAction::RebuildWithoutKeys => 2,
            };
            code | (jint::from(decision.refilled_attempts) << 2)
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn wants_catch_up_slab_miss_distinct_from_invalid_fps() {
        use super::{RESIDENCY_SLAB, Residency};
        use nightjar_policy::video_queue::{CatchUpReason as R, wants_catch_up as wcu};
        let f = |h, fps| RESIDENCY_SLAB.with(h, |r| wcu(3, 1, 1, fps, 0, 64, true, 1, 1, 0, r));
        let h = RESIDENCY_SLAB.insert(Residency::new());
        let got = (f(0, 60_000), f(h, 0), f(h, 60_000));
        assert_eq!(got, (None, Some(None), Some(Some(R::None))));
        assert!(RESIDENCY_SLAB.remove(h));
    }

    #[test]
    fn residency_on_output_and_track_matches_separate_calls() {
        use super::{RESIDENCY_SLAB, Residency};
        let combined_h = RESIDENCY_SLAB.insert(Residency::new());
        let mut separate = Residency::new();
        let frame_ns = 16_666_667_i64;
        for i in 0..120_i64 {
            let io_ns = if i < 30 { 2_000_000 } else { 22_000_000 };
            let now_ns = 1_000_000_000 + i * frame_ns;
            let expected = separate.on_output(io_ns, now_ns);
            separate.track(expected, frame_ns);
            let packed = RESIDENCY_SLAB
                .with(combined_h, |r| {
                    let excess = r.on_output(io_ns, now_ns).max(0);
                    r.track(excess, frame_ns);
                    (excess.min(i64::MAX >> 1) << 1) | i64::from(r.should_drop(1))
                })
                .unwrap();
            assert_eq!(packed >> 1, expected);
            assert_eq!((packed & 1) != 0, separate.should_drop(1));
        }
        assert!(RESIDENCY_SLAB.remove(combined_h));
    }

    #[test]
    fn debt_op7_packs_excess_event_and_should_drop_cleanly() {
        use super::{DEBT_SLAB, DebtSlot};
        use nightjar_policy::video_queue::Debt;
        let h = DEBT_SLAB.insert(DebtSlot::new());
        let mut separate = Debt::new();
        for i in 0..32_i64 {
            let i2o = if i < 6 { 2_000_000 } else { 25_000_000 };
            let expected_excess =
                separate.on_output(i2o, 0, 1_000_000 + i * 16_666_667, 16_666_667, 0);
            let packed = DEBT_SLAB
                .with(h, |slot| {
                    let excess =
                        slot.inner
                            .on_output(i2o, 0, 1_000_000 + i * 16_666_667, 16_666_667, 0);
                    slot.sync_event();
                    let sd = slot.inner.should_drop();
                    let ev = slot.pending_event.is_some();
                    (excess.clamp(0, i64::MAX >> 2) << 2) | (i64::from(ev) << 1) | i64::from(sd)
                })
                .unwrap();
            assert_eq!(packed >> 2, expected_excess);
            assert_eq!((packed & 1) != 0, separate.should_drop());
        }
        assert!(DEBT_SLAB.remove(h));
    }
}
