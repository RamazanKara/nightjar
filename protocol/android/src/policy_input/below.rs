//! Shared picture, pad and thumb geometry. Called only on window or layout changes.
use jni::JNIEnv;
use jni::objects::{JClass, JFloatArray, JIntArray};
use jni::sys::{jboolean, jfloat, jint};
use nightjar_policy::onscreen_pad::{ControlId, below};
use nightjar_policy::panel_follow::{Insets, Rect, controls_below, controls_below_size};

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_controlsBelow(
    mut env: JNIEnv,
    _: JClass,
    width: jint,
    height: jint,
    left: jint,
    top: jint,
    right: jint,
    bottom: jint,
    hinge_top: jint,
    hinge_bottom: jint,
    video_width: jint,
    video_height: jint,
    per_mm: jfloat,
    out: JFloatArray,
) -> jboolean {
    let safe = Insets {
        left: left as f32,
        top: top as f32,
        right: right as f32,
        bottom: bottom as f32,
    };
    let fold = (hinge_top >= 0).then(|| Rect {
        x: 0.,
        y: hinge_top as f32,
        w: width as f32,
        h: (hinge_bottom - hinge_top) as f32,
    });
    let Some((video, pad)) = controls_below(
        (width as f32, height as f32),
        safe,
        fold,
        (video_width as f32, video_height as f32),
        per_mm,
    ) else {
        return super::jbool(false);
    };
    super::write_floats(
        &mut env,
        &out,
        &[
            video.x, video.y, video.w, video.h, pad.x, pad.y, pad.w, pad.h,
        ],
    );
    super::jbool(true)
}

/// `sideways` is 1 or 0 for the way the window is about to turn, -1 when it stays.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_controlsBelowSize(
    mut env: JNIEnv,
    _: JClass,
    width: jint,
    height: jint,
    left: jint,
    top: jint,
    right: jint,
    bottom: jint,
    sideways: jint,
    per_mm: jfloat,
    pixels: jfloat,
    out: JIntArray,
) -> jboolean {
    let safe = Insets {
        left: left as f32,
        top: top as f32,
        right: right as f32,
        bottom: bottom as f32,
    };
    let sideways = (sideways >= 0).then_some(sideways == 1);
    let window = (width as f32, height as f32);
    let Some((w, h)) = controls_below_size(window, safe, None, sideways, per_mm, pixels) else {
        return super::jbool(false);
    };
    super::write_ints(&mut env, &out, &[w as i32, h as i32]);
    super::jbool(true)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_belowButtons(
    mut env: JNIEnv,
    _: JClass,
    width: jfloat,
    height: jfloat,
    per_mm: jfloat,
    out: JFloatArray,
) {
    let mut boxes = [0.; 4 * ControlId::ALL.len()];
    for (id, dst) in ControlId::ALL.into_iter().zip(boxes.chunks_exact_mut(4)) {
        let r = below::button(id, width, height, per_mm);
        dst.copy_from_slice(&[r.x, r.y, r.w, r.h]);
    }
    super::write_floats(&mut env, &out, &boxes);
}
