//! Launch-only bridge to the shared measurement decision.
use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::jstring;

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeMeasurementCall(
    mut env: JNIEnv,
    _: JClass,
    request: JString,
) -> jstring {
    let request = crate::native_api::string(&mut env, &request);
    let answer = nightjar_policy::measurement::call(request.as_deref().unwrap_or_default());
    env.new_string(answer)
        .map_or(std::ptr::null_mut(), |s| s.into_raw())
}
