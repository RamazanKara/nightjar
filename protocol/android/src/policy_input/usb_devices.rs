//! JNI for what the USB devices plugged in here are and how their rows read (`nightjar_policy::usb_devices`).

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::jstring;
use nightjar_policy::usb_devices::json;

use super::new_jstring;
use crate::string;

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_usbDevicesCall(
    mut env: JNIEnv,
    _: JClass,
    request: JString,
) -> jstring {
    let request = string(&mut env, &request).unwrap_or_default();
    new_jstring(&mut env, &json::call(&request))
}
