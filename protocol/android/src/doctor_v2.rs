//! Stream Doctor 2.0's verdict for the app's `StreamDoctorController`
//! (`NightjarPolicyJni.doctorDiagnose`): one JSON request in, `{"ok": <Diagnosis>}` or
//! `{"error": "invalid", "detail": ...}` out, from `nightjar_policy::doctor_v2::diagnose`, the
//! code desktop Nightjar runs, so both apps reach the same finding.
//!
//! The request carries the report Android's `StreamHealth` made (`report`, its findings by their
//! Java names), the host's `GET /stream/doctor` answer while the host offers `stream.doctor_v2`
//! (`host`, else null), the stream's facts (`stream`), this device's (`device`: `constrained`,
//! `upscaler` `off|sgsr1|fsr1|vendor`, `receive_buffer` `[granted, asked]` bytes or null) and what
//! the stream can change now (`abilities`). The platform is Android. Android decodes packed full
//! chroma on the GPU, so a stream never copies it through memory here.
//!
//! [`problems`] is the Control Center's part of the same host answer
//! (`NightjarPolicyJni.streamProblems`): what the PC says is wrong right now.

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jlong, jstring};
use nightjar_core::http::native_api::doctor::DoctorSnapshot;
use nightjar_policy::channel_scan::Beat;
use nightjar_policy::doctor_v2::{
    Abilities, ActiveUpscaler, DeviceFacts, Diagnosis, Platform, StreamFacts, diagnose,
};
use nightjar_policy::health::{Finding, Report};
use nightjar_policy::stream_problems;
use serde::Deserialize;
use serde_json::json;

use crate::native_api;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportJson {
    findings: Vec<String>,
    samples: usize,
    recent: bool,
    worst_loss_percent: f32,
    worst_decode_ms: f32,
    worst_host_p95_ms: f32,
    worst_display_p95_ms: f32,
    #[serde(default)]
    stalls: usize,
    #[serde(default)]
    stall_period_ms: u64,
    #[serde(default)]
    host_includes_send: bool,
    #[serde(default)]
    late_samples: usize,
    #[serde(default)]
    channel_scan: Option<Beat>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StreamJson {
    width: u32,
    height: u32,
    fps: u32,
    #[serde(default)]
    hdr: bool,
    #[serde(default)]
    ten_bit: bool,
    #[serde(default)]
    pyrowave: bool,
    screen_width: u32,
    screen_height: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum UpscalerJson {
    Off,
    Sgsr1,
    Fsr1,
    Vendor,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeviceJson {
    #[serde(default = "constrained")]
    constrained: bool,
    upscaler: UpscalerJson,
    #[serde(default)]
    receive_buffer: Option<[u32; 2]>,
    #[serde(default)]
    wireless: bool,
    #[serde(default)]
    wifi_keepawake_active: bool,
}

/// A phone, handheld or TV: the lighter upscaler.
fn constrained() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AbilitiesJson {
    bitrate: bool,
    live_kbps: u32,
    resize: bool,
    #[serde(default)]
    wifi_keepawake: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    report: ReportJson,
    #[serde(default)]
    host: Option<DoctorSnapshot>,
    stream: StreamJson,
    device: DeviceJson,
    abilities: AbilitiesJson,
}

fn finding(name: &str) -> Result<Finding, String> {
    Finding::ALL
        .into_iter()
        .find(|f| f.name() == name)
        .ok_or_else(|| format!("unknown finding {name:?}"))
}

fn verdict(request: &str) -> Result<Diagnosis, String> {
    let r: Request = serde_json::from_str(request).map_err(|e| e.to_string())?;
    let report = Report {
        findings: r
            .report
            .findings
            .iter()
            .map(|name| finding(name))
            .collect::<Result<_, _>>()?,
        samples: r.report.samples,
        recent: r.report.recent,
        worst_loss_percent: r.report.worst_loss_percent,
        worst_decode_ms: r.report.worst_decode_ms,
        worst_host_p95_ms: r.report.worst_host_p95_ms,
        worst_display_p95_ms: r.report.worst_display_p95_ms,
        stalls: r.report.stalls,
        stall_period_ms: r.report.stall_period_ms,
        host_includes_send: r.report.host_includes_send,
        late_samples: r.report.late_samples,
        channel_scan: r.report.channel_scan,
    };
    let stream = StreamFacts {
        width: r.stream.width,
        height: r.stream.height,
        fps: r.stream.fps,
        hdr: r.stream.hdr,
        ten_bit: r.stream.ten_bit,
        pyrowave: r.stream.pyrowave,
        packed_from_memory: false,
        screen_width: r.stream.screen_width,
        screen_height: r.stream.screen_height,
    };
    let device = DeviceFacts {
        platform: Platform::Android,
        constrained: r.device.constrained,
        metalfx: false,
        upscaler: match r.device.upscaler {
            UpscalerJson::Off => ActiveUpscaler::Off,
            UpscalerJson::Sgsr1 => ActiveUpscaler::Sgsr1,
            UpscalerJson::Fsr1 => ActiveUpscaler::Fsr1,
            UpscalerJson::Vendor => ActiveUpscaler::Vendor,
        },
        receive_buffer: r
            .device
            .receive_buffer
            .map(|[granted, asked]| (granted, asked)),
        wireless: r.device.wireless,
        wifi_keepawake_active: r.device.wifi_keepawake_active,
    };
    let can = Abilities {
        bitrate: r.abilities.bitrate,
        live_kbps: r.abilities.live_kbps,
        resize: r.abilities.resize,
        wifi_keepawake: r.abilities.wifi_keepawake,
    };
    let mut diagnosis = diagnose(&report, r.host.as_ref(), &stream, &device, &can);
    crate::engine::with_session((), |session| {
        session.packet_diagnosis(&mut diagnosis, &report, device.wireless)
    });
    Ok(diagnosis)
}

/// The answer to one request: `{"ok": <Diagnosis>}`, or `{"error": "invalid", "detail"}`.
pub fn call(request: &str) -> String {
    match verdict(request) {
        Ok(diagnosis) => json!({ "ok": diagnosis }).to_string(),
        Err(detail) => json!({ "error": "invalid", "detail": detail }).to_string(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_doctorDiagnose(
    mut env: JNIEnv,
    _: JClass,
    request: JString,
) -> jstring {
    let answer = match native_api::string(&mut env, &request) {
        Some(request) => call(&request),
        None => json!({"error": "invalid", "detail": "the request is not a string"}).to_string(),
    };
    match env.new_string(answer) {
        Ok(answer) => answer.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

/// The problems to show of the host's `snapshot`, whether a reconnect helps, and the lines about
/// the picture's colours with what their button sends (`remedy` null without one):
/// `{"problems": [names], "reconnect": bool, "picture_gone": bool, "colour": [{"name", "display", "remedy", "undo",
/// "trial_id"}]}`. A snapshot that does not parse has none.
pub fn problems(snapshot: &str, uses: stream_problems::Uses) -> String {
    let snapshot = serde_json::from_str::<DoctorSnapshot>(snapshot).ok();
    let page = snapshot
        .as_ref()
        .map(|snapshot| stream_problems::page(snapshot, uses))
        .unwrap_or_default();
    let colour: Vec<_> = page
        .colour
        .iter()
        .map(|line| {
            let press = line.press();
            let trial = press
                .filter(|press| press.undo)
                .and_then(|press| stream_problems::undoable(snapshot.as_ref()?, press.remedy));
            json!({
                "name": line.key(),
                "display": line.display(),
                "remedy": press.map(|press| press.remedy),
                "undo": press.is_some_and(|press| press.undo),
                "trial_id": trial.map(|trial| trial.trial_id.as_str()),
            })
        })
        .collect();
    json!({
        "reconnect": page.reconnect,
        "picture_gone": stream_problems::picture_gone(&page.problems),
        "problems": page.problems.into_iter().map(stream_problems::key).collect::<Vec<_>>(),
        "colour": colour,
    })
    .to_string()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_streamProblems(
    mut env: JNIEnv,
    _: JClass,
    snapshot: JString,
    picture: jboolean,
    sound: jboolean,
    input: jboolean,
    controller: jboolean,
) -> jstring {
    let uses = stream_problems::Uses {
        picture: picture != 0,
        sound: sound != 0,
        input: input != 0,
        controller: controller != 0,
    };
    let snapshot = native_api::string(&mut env, &snapshot).unwrap_or_default();
    match env.new_string(problems(&snapshot, uses)) {
        Ok(answer) => answer.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[cfg(test)]
mod tests;

use nightjar_core::session::PacketPath;

static NEXT_PATH: std::sync::Mutex<Option<PacketPath>> = std::sync::Mutex::new(None);

pub(crate) fn take_path() -> Option<PacketPath> {
    NEXT_PATH.lock().unwrap().take()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_packetPath(
    mut env: JNIEnv,
    _: JClass,
    dir: JString,
    pc: JString,
    network: JString,
    link: jint,
    enabled: jboolean,
) {
    *NEXT_PATH.lock().unwrap() = (|| {
        if enabled == 0 {
            return None;
        }
        let dir = native_api::string(&mut env, &dir)?;
        let pc = native_api::string(&mut env, &pc)?;
        let network = native_api::string(&mut env, &network)?;
        Some(PacketPath::new(
            std::path::Path::new(&dir),
            &pc,
            network,
            link.max(0) as u32,
        ))
    })();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_packetGeneration(
    _: JNIEnv,
    _: JClass,
) -> jlong {
    crate::engine::with_session(0, |s| s.packet_generation() as i64)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_acceptPacketResult(
    _: JNIEnv,
    _: JClass,
    generation: jlong,
) -> jboolean {
    crate::engine::with_session(false, |s| s.accept_packet_result(generation as u64)) as jboolean
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarPolicyJni_packetOperation(
    _: JNIEnv,
    _: JClass,
    generation: jlong,
    kbps: jint,
    change: jboolean,
) -> jint {
    use nightjar_core::session::PacketAction;
    let action = crate::engine::with_session(PacketAction::Idle, |s| {
        if generation == 0 || s.packet_generation() != generation as u64 {
            PacketAction::Idle
        } else if change != 0 {
            s.packet_change()
        } else {
            s.sample_packets(generation as u64, kbps.max(0) as u32)
        }
    });
    match action {
        PacketAction::Idle => 0,
        PacketAction::Reconnect => 1,
        PacketAction::Write(write) => {
            // Neither ENGINE.session nor the trial mutex is held during sync_all.
            let ok = write.save();
            crate::engine::with_session(0, |s| {
                if s.packet_generation() != generation as u64 {
                    return 0;
                }
                i32::from(s.packet_written(write, ok)) | (i32::from(!ok) << 1)
            })
        }
    }
}
