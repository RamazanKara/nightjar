//! JNI exports for `nightjar_policy::controller::player_order`. The order is the whole app's: it
//! outlives a stream and ends with the process.

use std::sync::{Mutex, MutexGuard, PoisonError};

use jni::JNIEnv;
use jni::objects::{JClass, JIntArray, JObjectArray, JString};
use jni::sys::{jboolean, jint, jintArray, jstring};
use nightjar_policy::controller::player_order::{
    DWELL_MS, HELLO_MS, HELLO_STRENGTH, PlayerOrder, Who, change, short_name,
};

use crate::policy::jbool;

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_playersAllowed(
    _: JNIEnv,
    _: JClass,
    sends: jboolean,
    separate: jboolean,
    joined: jboolean,
    controllers_only: jboolean,
) -> jboolean {
    jbool(nightjar_policy::controller::player_order::can_change(
        sends != 0,
        separate != 0,
        joined != 0,
        controllers_only != 0,
    ))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_playersNeedUnplug(
    mut env: JNIEnv,
    _: JClass,
    version: JString,
) -> jboolean {
    let version = text(&mut env, &version);
    jbool(version.is_empty() || nightjar_core::rtsp::parse_app_version(&version)[3] < 0)
}

static ORDER: Mutex<PlayerOrder> = Mutex::new(PlayerOrder::new());

fn order() -> MutexGuard<'static, PlayerOrder> {
    ORDER.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The text, empty for null.
fn text(env: &mut JNIEnv, value: &JString) -> String {
    if value.is_null() {
        return String::new();
    }
    env.get_string(value).map(Into::into).unwrap_or_default()
}

fn whos(env: &mut JNIEnv, models: &JObjectArray, units: &JObjectArray) -> Vec<Who> {
    let count = env.get_array_length(models).unwrap_or(0);
    (0..count)
        .map(|i| {
            let mut at = |array: &JObjectArray| {
                let value = env.get_object_array_element(array, i).unwrap_or_default();
                let value = JString::from(value);
                let out = text(env, &value);
                let _ = env.delete_local_ref(value);
                out
            };
            Who::new(at(models), at(units))
        })
        .collect()
}

fn ints(env: &mut JNIEnv, values: &[jint]) -> jintArray {
    let Ok(out) = env.new_int_array(values.len() as i32) else {
        return std::ptr::null_mut();
    };
    super::write_ints(env, &out, values);
    out.into_raw()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_playersChosen(
    _: JNIEnv,
    _: JClass,
) -> jboolean {
    jbool(order().is_chosen())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_playersChoose(
    mut env: JNIEnv,
    _: JClass,
    models: JObjectArray,
    units: JObjectArray,
    numbers: JIntArray,
) {
    let present = whos(&mut env, &models, &units);
    let mut at = vec![0; present.len()];
    if env.get_int_array_region(&numbers, 0, &mut at).is_err() {
        let _ = env.exception_clear();
        return;
    }
    let now: Vec<_> = (present.into_iter().zip(at))
        .filter_map(|(who, number)| Some((who, u8::try_from(number).ok()?)))
        .collect();
    order().choose(&now);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_playersSeat(
    mut env: JNIEnv,
    _: JClass,
    model: JString,
    unit: JString,
    taken: jint,
) -> jint {
    let who = Who::new(text(&mut env, &model), text(&mut env, &unit));
    order().seat(&who, taken as u16).map_or(-1, i32::from)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_playersArrange(
    mut env: JNIEnv,
    _: JClass,
    models: JObjectArray,
    units: JObjectArray,
) -> jintArray {
    let present = whos(&mut env, &models, &units);
    let places: Vec<_> = (order().arrange(&present).into_iter())
        .map(|at| at as jint)
        .collect();
    ints(&mut env, &places)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_playersChange(
    _: JNIEnv,
    _: JClass,
    mine: jint,
    first: jint,
) -> jint {
    let number = |value: jint| u8::try_from(value).ok();
    (number(mine).zip(number(first)))
        .and_then(|(mine, first)| change(mine, first))
        .map_or(-1, i32::from)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_playersName(
    mut env: JNIEnv,
    _: JClass,
    name: JString,
) -> jstring {
    let name = text(&mut env, &name);
    env.new_string(short_name(&name))
        .map_or(std::ptr::null_mut(), |short| short.into_raw())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_playersHello(
    mut env: JNIEnv,
    _: JClass,
) -> jintArray {
    ints(
        &mut env,
        &[
            DWELL_MS as jint,
            jint::from(HELLO_STRENGTH),
            HELLO_MS as jint,
        ],
    )
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_playersResetForTests(
    _: JNIEnv,
    _: JClass,
) {
    *order() = PlayerOrder::new();
}
