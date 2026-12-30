//! JNI bridge for the battery and heat rules of `nightjar_policy::power` and the mobile data notice
//! of `nightjar_policy::metered` in
//! `com.limelight.nvstream.jni.NightjarPolicyJni`; Java reads the device (`PowerMonitor.java`).

use jni::JNIEnv;
use jni::objects::JClass;
use jni::sys::{JNI_FALSE, jboolean, jint, jlong};
use nightjar_policy::metered;
use nightjar_policy::power::{Heat, HeatRest, HeatWatch, Meter, Reading};

use crate::policy::{jbool, non_neg_u32, non_neg_u64};
use crate::slab::MutexSlab;

#[derive(Default)]
struct Power {
    meter: Meter,
    heat: HeatWatch,
    rest: HeatRest,
}

static POWER_SLAB: MutexSlab<Power> = MutexSlab::new();

/// -1 for what is not known.
fn or_unknown(value: Option<u32>) -> jint {
    value
        .and_then(|value| jint::try_from(value).ok())
        .unwrap_or(-1)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_powerCreate(
    _: JNIEnv,
    _: JClass,
) -> jlong {
    POWER_SLAB.insert(Power::default())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_powerDestroy(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
) {
    POWER_SLAB.remove(handle);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_powerAdd(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
    now_ms: jlong,
    on_battery: jboolean,
    draw_mw: jint,
    left_mwh: jint,
) {
    let reading = Reading {
        on_battery: on_battery != JNI_FALSE,
        draw_mw: u32::try_from(draw_mw).ok(),
        left_mwh: u32::try_from(left_mwh).ok(),
        ..Reading::default()
    };
    POWER_SLAB.with(handle, |power| {
        power.meter.add(non_neg_u64(now_ms), reading)
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_powerDrawMw(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jint {
    or_unknown(
        POWER_SLAB
            .with(handle, |power| power.meter.draw_mw())
            .flatten(),
    )
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_powerMinutesLeft(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
) -> jint {
    or_unknown(
        POWER_SLAB
            .with(handle, |power| power.meter.minutes_left())
            .flatten(),
    )
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_powerHeatNotice(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
    now_ms: jlong,
    thermal_level: jint,
) -> jboolean {
    let heat = Heat::from_level(non_neg_u32(thermal_level));
    jbool(
        POWER_SLAB
            .with(handle, |power| power.heat.tick(non_neg_u64(now_ms), heat))
            .unwrap_or(false),
    )
}

/// Optional rendering work rests only after sustained heat, even with bitrate protection off.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_powerHeatRest(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
    now_ms: jlong,
    thermal_level: jint,
) -> jboolean {
    let heat = Heat::from_level(non_neg_u32(thermal_level));
    jbool(
        POWER_SLAB
            .with(handle, |power| {
                power.rest.tick(non_neg_u64(now_ms), heat);
                power.rest.resting()
            })
            .unwrap_or(false),
    )
}

/// What a stream's start says about a network that may charge for data: 0 nothing, 1 that it may,
/// 2 that and which setting limits how much, 3 that and that the bitrate is lower for it.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_meteredNotice(
    _: JNIEnv,
    _: JClass,
    metered: jboolean,
    on_mobile_data: jboolean,
    cap_kbps: jint,
    cap_shown: jboolean,
    lowered: jboolean,
    told_at_ms: jlong,
    now_ms: jlong,
    utc_offset_ms: jlong,
) -> jint {
    metered::at_start(metered::Start {
        metered: metered != JNI_FALSE,
        on_mobile_data: on_mobile_data != JNI_FALSE,
        cap_kbps,
        cap_shown: cap_shown != JNI_FALSE,
        lowered: lowered != JNI_FALSE,
        told_at_ms,
        now_ms,
        utc_offset_ms,
    })
    .map_or(0, |notice| notice as jint)
}

/// The bitrate a stream starts at on a metered network when nobody chose one, from its default.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_meteredAutomaticKbps(
    _: JNIEnv,
    _: JClass,
    kbps: jint,
    pyrowave: jboolean,
) -> jint {
    metered::automatic_kbps(non_neg_u32(kbps), true, pyrowave != JNI_FALSE) as jint
}
