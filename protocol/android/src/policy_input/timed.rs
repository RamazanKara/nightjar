//! Compile portable steps into the same monotonic down/up deadlines the desktop pump uses.

use jni::{
    JNIEnv,
    objects::{JClass, JString},
    sys::jstring,
};
use nightjar_policy::shortcuts::{
    MAX_BYTES,
    timed::{Runner, binding},
};

fn schedule(text: &str) -> Option<String> {
    if text.len() > MAX_BYTES {
        return None;
    }
    let mut runner = Runner::new(serde_json::from_str(text).ok()?).ok()?;
    let mut deadlines = Vec::new();
    while let Some(at) = runner.deadline() {
        deadlines.push(runner.poll(at)?.at_ms);
    }
    Some(
        serde_json::json!({
            "steps": runner.steps(), "binding": binding(runner.steps()), "deadlines": deadlines
        })
        .to_string(),
    )
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_macroSchedule(
    mut env: JNIEnv,
    _: JClass,
    steps: JString,
) -> jstring {
    let result = crate::string(&mut env, &steps).and_then(|text| schedule(&text));
    super::new_jstring(&mut env, result.as_deref().unwrap_or(""))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compiled_edges_use_normalized_keys_and_absolute_time() {
        let result =
            schedule(r#"[{"keys":["c","ctrl"],"delay_ms":100},{"keys":["V"],"hold_ms":10}]"#)
                .unwrap();
        let data: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(data["deadlines"], serde_json::json!([0, 40, 140, 150]));
        assert_eq!(data["steps"][0]["keys"], serde_json::json!(["CTRL", "C"]));
        assert!(schedule(r#"[{"keys":["ESC"],"delay_ms":10001}]"#).is_none());
        assert!(schedule("[]").is_none());
    }
}
