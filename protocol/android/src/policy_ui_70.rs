//! JNI bridge for `NightjarUiPolicyJni`: the 7.0 interface's decisions, from `nightjar-policy`,
//! the same code desktop Nightjar asks. The surface tier and stored crash guard
//! (`glass_probe`), the interface's size (`viewport_scale`), the Resolution picker's steps
//! (`resolution_scale`), the hints' button names (`input_glyphs`), touch feedback
//! (`ui_feedback_contract`) and the Control Center (`control_center`, JSON in and out like the
//! stream menu's call).
//!
//! Each export is a thin wrapper over a pure function here, which the tests below pin. Tiers,
//! form factors, sources, hints and events cross as their stable string keys.

mod control_center;

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{JNI_FALSE, jboolean, jfloat, jfloatArray, jint, jintArray, jlong, jstring};
use nightjar_policy::glass_probe::{self, Device, Tier};
use nightjar_policy::input_glyphs::{self, Glyph, Hint, Source, Style};
use nightjar_policy::resolution_scale;
use nightjar_policy::ui_feedback_contract::{self, Event, Feedback, Gate, Haptic, Limiter, Sound};
use nightjar_policy::viewport_scale::{self, FormFactor, Viewport};

use crate::native_api;
use crate::policy::{int_array, non_neg_u32, non_neg_u64};
use crate::policy_recovery::new_jstring;
use crate::slab::MutexSlab;

// --- Surface tier (glass_probe) ---

/// Where a device lands: the tier's key. `stored` is the probe's last verdict, or null.
pub fn tier_land(device: Device, stored: Option<&str>) -> &'static str {
    glass_probe::land(&device, stored.and_then(Tier::parse)).key()
}

// --- Interface size (viewport_scale) ---

/// The form factor of its key (`phone`, `handheld`, `tv`, `desktop`); anything else is a phone.
pub fn form(key: &str) -> FormFactor {
    control_center::form_factor(key).unwrap_or(FormFactor::Phone)
}

/// `viewport_scale::scale` as nine floats: ui, density, type scale, margin, hero height, columns,
/// smallest target, stage width and text width (sizes in design dp).
pub fn viewport(
    width_dp: f32,
    height_dp: f32,
    dpi: f32,
    form_key: &str,
    user_pct: u32,
    tv_compact: bool,
) -> [f32; 9] {
    let viewport = Viewport {
        width_dp,
        height_dp,
        dpi,
        form: form(form_key),
        user_scale_pct: user_pct,
        tv_compact,
    };
    let s = viewport_scale::scale(&viewport);
    [
        s.ui,
        s.density,
        s.type_scale,
        s.margin_dp,
        s.hero_height,
        s.columns as f32,
        s.touch_min_dp,
        s.stage_max_width_dp,
        s.text_max_width_dp,
    ]
}

// --- Resolution steps (resolution_scale) ---

/// This screen's steps, flattened: percent, width, height for each, largest first.
pub fn resolution_choices(width: u32, height: u32) -> Vec<i32> {
    resolution_scale::choices(width, height)
        .into_iter()
        .flat_map(|(pct, (w, h))| [pct as i32, w as i32, h as i32])
        .collect()
}

// --- Hints (input_glyphs) ---

fn source(key: &str, vendor: u16) -> Option<Source> {
    Some(match key {
        "touch" => Source::Touch,
        "mouse" => Source::Mouse,
        "keyboard" => Source::Keyboard,
        "remote" => Source::Remote,
        "pad" => Source::Pad(Style::of_vendor(vendor)),
        _ => return None,
    })
}

fn hint(key: &str) -> Option<Hint> {
    Some(match key {
        "go" => Hint::Go,
        "more" => Hint::More,
        "back" => Hint::Back,
        _ => return None,
    })
}

/// The key a hint names: `[glyph key, English text]`, or `None` for no hint (a finger, a mouse,
/// or a name this version does not know). The app translates the words of a remote and a keyboard.
pub fn glyph(
    source_key: &str,
    vendor: u16,
    hint_key: &str,
    swap: bool,
) -> Option<[&'static str; 2]> {
    let glyph: Glyph = input_glyphs::glyph(source(source_key, vendor)?, hint(hint_key)?, swap)?;
    Some([glyph.key(), glyph.en()])
}

// --- Feedback (ui_feedback_contract) ---

pub fn haptic_key(haptic: Haptic) -> &'static str {
    match haptic {
        Haptic::Tick => "tick",
        Haptic::Click => "click",
        Haptic::Press => "press",
        Haptic::Double => "double",
        Haptic::Rise => "rise",
    }
}

pub fn sound_key(sound: Sound) -> &'static str {
    match sound {
        Sound::Tick => "tick",
        Sound::Select => "select",
        Sound::Back => "back",
        Sound::Toggle => "toggle",
        Sound::Snap => "snap",
        Sound::Reject => "reject",
        Sound::Launch => "launch",
    }
}

fn feedback_keys(feedback: Feedback) -> [Option<&'static str>; 2] {
    [
        feedback.haptic.map(haptic_key),
        feedback.sound.map(sound_key),
    ]
}

/// What `event` answers with, `[haptic, sound]`; nothing for an unknown event.
pub fn feedback(event: &str, gate: Gate) -> [Option<&'static str>; 2] {
    Event::parse(event).map_or([None, None], |event| {
        feedback_keys(ui_feedback_contract::feedback(event, gate))
    })
}

/// [`feedback`] through a rate limiter.
pub fn feedback_limited(
    limiter: &mut Limiter,
    event: &str,
    gate: Gate,
    now_ms: u64,
) -> [Option<&'static str>; 2] {
    Event::parse(event).map_or([None, None], |event| {
        feedback_keys(limiter.feedback(event, gate, now_ms))
    })
}

static LIMITER_SLAB: MutexSlab<Limiter> = MutexSlab::new();

// --- JNI helpers ---

fn float_array(env: &mut JNIEnv, values: &[f32]) -> jfloatArray {
    crate::bridge::new_float_array(env, values)
}

/// `[haptic, sound]` as the app reads it: `haptic|sound`, an empty side for none.
pub fn pair(answer: [Option<&str>; 2]) -> String {
    format!(
        "{}|{}",
        answer[0].unwrap_or_default(),
        answer[1].unwrap_or_default()
    )
}

fn text(env: &mut JNIEnv, value: &JString) -> Option<String> {
    if value.is_null() {
        return None;
    }
    native_api::string(env, value)
}

fn gate(stream_active: jboolean, haptics: jboolean, sounds: jboolean) -> Gate {
    Gate {
        stream_active: stream_active != 0,
        haptics: haptics != 0,
        sounds: sounds != 0,
    }
}

// --- Exports ---

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarUiPolicyJni_tierLand(
    mut env: JNIEnv,
    _: JClass,
    live: jboolean,
    low_ram: jboolean,
    power_save: jboolean,
    thermal_severe: jboolean,
    high_contrast: jboolean,
    crash_guard_tripped: jboolean,
    stored: JString,
) -> jstring {
    let device = Device {
        live: live != 0,
        low_ram: low_ram != 0,
        power_save: power_save != 0,
        thermal_severe: thermal_severe != 0,
        high_contrast: high_contrast != 0,
        crash_guard_tripped: crash_guard_tripped != 0,
    };
    let stored = text(&mut env, &stored);
    new_jstring(&env, tier_land(device, stored.as_deref()))
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarUiPolicyJni_viewportScale(
    mut env: JNIEnv,
    _: JClass,
    width_dp: jfloat,
    height_dp: jfloat,
    dpi: jfloat,
    form_key: JString,
    user_pct: jint,
    tv_compact: jboolean,
) -> jfloatArray {
    let form_key = text(&mut env, &form_key).unwrap_or_default();
    let scale = viewport(
        width_dp,
        height_dp,
        dpi,
        &form_key,
        non_neg_u32(user_pct),
        tv_compact != 0,
    );
    float_array(&mut env, &scale)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarUiPolicyJni_resolutionChoices(
    mut env: JNIEnv,
    _: JClass,
    width: jint,
    height: jint,
) -> jintArray {
    int_array(
        &mut env,
        &resolution_choices(non_neg_u32(width), non_neg_u32(height)),
    )
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarUiPolicyJni_inputGlyph(
    mut env: JNIEnv,
    _: JClass,
    source_key: JString,
    vendor_id: jint,
    hint_key: JString,
    swap: jboolean,
) -> jstring {
    let source_key = text(&mut env, &source_key).unwrap_or_default();
    let hint_key = text(&mut env, &hint_key).unwrap_or_default();
    let vendor = u16::try_from(vendor_id).unwrap_or(0);
    match glyph(&source_key, vendor, &hint_key, swap != 0) {
        Some([key, en]) => new_jstring(&env, &format!("{key}:{en}")),
        None => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarUiPolicyJni_feedbackLimiterCreate(
    _: JNIEnv,
    _: JClass,
) -> jlong {
    LIMITER_SLAB.insert(Limiter::default())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarUiPolicyJni_feedbackLimiterDestroy(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
) {
    LIMITER_SLAB.remove(handle);
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarUiPolicyJni_feedbackLimited(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    event: JString,
    stream_active: jboolean,
    haptics: jboolean,
    sounds: jboolean,
    now_ms: jlong,
) -> jstring {
    let event = text(&mut env, &event).unwrap_or_default();
    let gate = gate(stream_active, haptics, sounds);
    let answer = LIMITER_SLAB
        .with(handle, |limiter| {
            feedback_limited(limiter, &event, gate, non_neg_u64(now_ms))
        })
        // A destroyed limiter limits nothing; the gate still holds.
        .unwrap_or_else(|| feedback(&event, gate));
    new_jstring(&env, &pair(answer))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarUiPolicyJni_controlCenterCall(
    mut env: JNIEnv,
    _: JClass,
    request: JString,
) -> jstring {
    let answer = match text(&mut env, &request) {
        Some(request) => control_center::call(&request),
        None => serde_json::json!({"error": "invalid", "detail": "the request is not a string"})
            .to_string(),
    };
    new_jstring(&env, &answer)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarUiPolicyJni_workBrowserAddress(
    mut env: JNIEnv,
    _: JClass,
    host: JString,
    port: jint,
) -> jstring {
    text(&mut env, &host)
        .and_then(|host| {
            nightjar_policy::workstation::browser::address(&host, port.try_into().ok()?)
        })
        .map_or(std::ptr::null_mut(), |s| new_jstring(&env, &s))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarUiPolicyJni_workBrowserChoices(
    env: JNIEnv,
    _: JClass,
    code_expiry: jboolean,
) -> jintArray {
    let choices = nightjar_policy::workstation::browser::visit_choices(code_expiry != JNI_FALSE);
    let choices: Vec<_> = choices.iter().map(|seconds| *seconds as jint).collect();
    crate::bridge::new_int_array(&env, &choices)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarUiPolicyJni_workBrowserSeconds(
    _: JNIEnv,
    _: JClass,
    saved: jint,
    code_expiry: jboolean,
) -> jint {
    let saved = saved.try_into().unwrap_or(0);
    nightjar_policy::workstation::browser::visit_seconds(saved, code_expiry != JNI_FALSE) as jint
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarUiPolicyJni_workBrowserCodeSeconds(
    _: JNIEnv,
    _: JClass,
) -> jint {
    nightjar_policy::workstation::browser::CODE_SECONDS as jint
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarUiPolicyJni_workBrowserTimeLeft(
    env: JNIEnv,
    _: JClass,
    remaining_ms: jlong,
) -> jintArray {
    let remaining = std::time::Duration::from_millis(remaining_ms.try_into().unwrap_or(0));
    let left = nightjar_policy::workstation::browser::TimeLeft::of(remaining);
    let parts = [left.days, left.hours, left.minutes];
    crate::bridge::new_int_array(&env, &parts.map(|part| part as jint))
}

#[cfg(test)]
mod tests;
