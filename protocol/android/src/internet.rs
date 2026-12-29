//! Play over the internet for the app's `com.limelight.computers.InternetPlay`: the same paths,
//! tunnel and words desktop Nightjar uses (`nightjar_core::internet`), one JSON call at a time.

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jstring};
use nightjar_core::internet::networks;
use nightjar_policy::away::{self, Setup};

use crate::native_api;

fn network_result(env: &mut JNIEnv, result: Result<(), String>) -> jstring {
    env.new_string(result.err().unwrap_or_default())
        .map_or(std::ptr::null_mut(), |s| s.into_raw())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_privateNetworksInit(
    mut env: JNIEnv,
    _: JClass,
    root: JString,
    device: JString,
    tailscale: jboolean,
    zerotier: jboolean,
) -> jstring {
    rubylight_traverse::overlay::set_android_libraries(tailscale != 0, zerotier != 0);
    let device = native_api::string(&mut env, &device);
    let result = native_api::string(&mut env, &root)
        .ok_or_else(|| "Missing storage directory".to_owned())
        .and_then(|path| networks::init_with_name(std::path::Path::new(&path), device.as_deref()));
    network_result(&mut env, result)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_privateNetworksEnabled(
    _: JNIEnv,
    _: JClass,
    enabled: jboolean,
) {
    networks::set_enabled(enabled != 0);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_privateNetworksConfigure(
    mut env: JNIEnv,
    _: JClass,
    provider: JString,
    network: JString,
    routes: jboolean,
) -> jstring {
    let result = native_api::string(&mut env, &provider)
        .zip(native_api::string(&mut env, &network))
        .ok_or_else(|| "Missing provider or network".to_owned())
        .and_then(|(p, n)| networks::configure(&p, &n, routes != 0));
    network_result(&mut env, result)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_privateNetworksSetRoutes(
    mut env: JNIEnv,
    _: JClass,
    id: JString,
    routes: jboolean,
) -> jstring {
    let result = native_api::string(&mut env, &id)
        .ok_or_else(|| "Missing membership ID".to_owned())
        .and_then(|id| networks::set_routes(&id, routes != 0));
    network_result(&mut env, result)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_privateNetworksRemove(
    mut env: JNIEnv,
    _: JClass,
    id: JString,
) -> jstring {
    let result = native_api::string(&mut env, &id)
        .ok_or_else(|| "Missing membership ID".to_owned())
        .and_then(|id| networks::remove(&id));
    network_result(&mut env, result)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_privateNetworksStatus(
    env: JNIEnv,
    _: JClass,
) -> jstring {
    env.new_string(networks::status())
        .map_or(std::ptr::null_mut(), |s| s.into_raw())
}

fn network_login(id: Option<String>, login: impl FnOnce(&str) -> Result<String, String>) -> String {
    id.ok_or_else(|| "Missing membership ID".to_owned())
        .and_then(|id| login(&id))
        .unwrap_or_else(|error| error)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_privateNetworksLogin(
    mut env: JNIEnv,
    _: JClass,
    id: JString,
) -> jstring {
    let reply = network_login(native_api::string(&mut env, &id), networks::login_again);
    env.new_string(reply)
        .map_or(std::ptr::null_mut(), |s| s.into_raw())
}

pub fn call(request: Option<&str>) -> String {
    match request {
        Some(request) => nightjar_core::internet::json::call(request),
        None => serde_json::json!({"error": "the request is not a string"}).to_string(),
    }
}

/// Blocks up to `nightjar_core::internet::PUNCH_WAIT` for `connect`: call it off the main thread.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeInternetPlayCall(
    mut env: JNIEnv,
    _: JClass,
    request: JString,
) -> jstring {
    let request = native_api::string(&mut env, &request);
    match env.new_string(call(request.as_deref())) {
        Ok(answer) => answer.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

/// Java's number for a PC whose capabilities are not known.
const VERSION_UNKNOWN: jint = jint::MIN;

/// `pinned` is left out: a PC with a chosen address gets no advice, and `awayReadiness` sets it.
fn setup(on_here: jboolean, host_version: jint, key: jboolean) -> Setup {
    Setup {
        on_here: on_here != 0,
        host_version: (host_version != VERSION_UNKNOWN).then_some(host_version),
        key: key != 0,
        pinned: false,
    }
}

/// The ordinal of `away::Readiness`, or -1 while nothing is known.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_awayReadiness(
    _: JNIEnv,
    _: JClass,
    own_way: jboolean,
    on_here: jboolean,
    host_version: jint,
    key: jboolean,
    pinned: jboolean,
) -> jint {
    let setup = Setup {
        pinned: pinned != 0,
        ..setup(on_here, host_version, key)
    };
    away::readiness(own_way != 0, setup).map_or(-1, |readiness| readiness as jint)
}

/// The ordinal of `away::Advice` for a PC that was not reached, or -1 for none. `words` are the
/// engine's for the paths it tried, or null.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_awayAdvice(
    mut env: JNIEnv,
    _: JClass,
    is_away: jboolean,
    own_way: jboolean,
    on_here: jboolean,
    host_version: jint,
    key: jboolean,
    words: JString,
) -> jint {
    let failure = native_api::string(&mut env, &words).map_or_else(Default::default, |words| {
        nightjar_core::internet::path_failure(&words)
    });
    away::advice(
        is_away != 0,
        own_way != 0,
        setup(on_here, host_version, key),
        failure,
    )
    .map_or(-1, |advice| advice as jint)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pc_nothing_is_known_of_is_told_apart_from_one_without_internet_play() {
        assert_eq!(setup(1, VERSION_UNKNOWN, 0).host_version, None);
        assert_eq!(setup(1, -1, 0).host_version, Some(-1));
        assert_eq!(
            setup(0, 1, 1),
            Setup {
                on_here: false,
                host_version: Some(1),
                key: true,
                pinned: false,
            }
        );
    }

    #[test]
    fn a_request_reaches_the_shared_calls_and_a_missing_one_is_an_error() {
        let reply = r#"{"version":1,"enabled":true,"ipv6":["2001:db8::5"],
            "ports":{"http":47989,"https":47984,"rtsp":48010,"video":47998,"audio":48000,"control":47999,"mic":48002}}"#;
        let request = serde_json::json!({"op": "addresses", "reply": reply}).to_string();
        let answer: serde_json::Value = serde_json::from_str(&call(Some(&request))).unwrap();
        assert_eq!(answer["ok"]["ipv6"][0], "2001:db8::5");
        assert!(answer["ok"]["mapped"].is_null());
        let missing: serde_json::Value = serde_json::from_str(&call(None)).unwrap();
        assert!(missing["error"].is_string());
    }

    #[test]
    fn private_network_login_propagates_errors_instead_of_returning_empty() {
        assert_eq!(
            network_login(Some("a".into()), |id| {
                assert_eq!(id, "a");
                Ok("https://example.invalid/fresh".into())
            }),
            "https://example.invalid/fresh"
        );
        assert_eq!(
            network_login(Some("a".into()), |_| Err("Invalid sign-in address".into())),
            "Invalid sign-in address"
        );
        assert_eq!(
            network_login(None, |_| panic!("should not invoke login without id")),
            "Missing membership ID"
        );
    }
}
