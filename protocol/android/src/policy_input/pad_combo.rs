//! JNI for user-defined controller button combinations (`nightjar#471`): one physical controller's
//! gate (`nightjar_policy::controller::pad_combo::Gate`), saved list management, validation against
//! reserved combos, and controller-style button/target formatting.

use jni::JNIEnv;
use jni::objects::{JClass, JIntArray, JString};
use jni::sys::{jboolean, jint, jintArray, jlong, jstring};
use nightjar_policy::controller::pad_combo::{
    ComboButton, Gate, MAX_COMBOS, PadCombos, PaddleNames, Reserved, Rule, Target,
    format_buttons_for,
};
use nightjar_policy::input_glyphs::Style;

use super::{new_jstring, write_ints};
use crate::string;

const STEP: i32 = 0;
const TICK: i32 = 1;
const OFF: i32 = 2;
const PASS: i32 = 3;

fn parse_rules_into<'a>(flat: &[i32], out: &'a mut [Rule; MAX_COMBOS]) -> &'a [Rule] {
    let mut n = 0;
    for pair in flat.as_chunks::<2>().0 {
        if n >= MAX_COMBOS {
            break;
        }
        out[n] = Rule {
            buttons: pair[0] as u32,
            target: pair[1] as u32,
        };
        n += 1;
    }
    &out[..n]
}

fn gate_op(state: &mut [i32; 15], op: i32, held: u32, rules: &[Rule], now_ms: u64) -> [i32; 6] {
    let mut gate = Gate::unpack(state.map(|v| v as u32));
    let step = match op {
        STEP => gate.step(held, rules, now_ms),
        TICK => {
            gate.tick(rules, now_ms);
            Default::default()
        }
        PASS => {
            gate.pass_on(rules, now_ms);
            Default::default()
        }
        _ => {
            debug_assert_eq!(op, OFF);
            gate.off(held);
            Default::default()
        }
    };
    *state = gate.pack().map(|v| v as i32);
    let out = gate.output(held);
    let (has_before, before_phys, before_inj) = match step.before {
        Some(before) => (1, before.physical as i32, before.injected as i32),
        None => (0, 0, 0),
    };
    [
        out.physical as i32,
        out.injected as i32,
        has_before,
        before_phys,
        before_inj,
        gate.due_in(now_ms)
            .map_or(-1, |ms| i32::try_from(ms).unwrap_or(i32::MAX)),
    ]
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_padComboGate(
    mut env: JNIEnv,
    _: JClass,
    state: JIntArray,
    op: jint,
    held: jint,
    rules: JIntArray,
    now_ms: jlong,
    out: JIntArray,
) {
    let mut raw = [0i32; 15];
    if !crate::bridge::read_ints(&env, &state, &mut raw) {
        write_ints(&mut env, &out, &[held, 0, 0, 0, 0, -1]);
        return;
    }
    let mut flat_buf = [0i32; MAX_COMBOS * 2];
    let mut flat_len = 0usize;
    if !rules.is_null() {
        let len = crate::bridge::clear_err(&env, env.get_array_length(&rules))
            .map(|n| n.max(0) as usize)
            .unwrap_or(0);
        let take = len.min(flat_buf.len());
        if take > 0
            && crate::bridge::clear_err(&env, env.get_int_array_region(&rules, 0, &mut flat_buf[..take]))
                .is_some()
        {
            flat_len = take;
        }
    }
    let mut rule_buf = [Rule {
        buttons: 0,
        target: 0,
    }; MAX_COMBOS];
    let parsed_rules = parse_rules_into(&flat_buf[..flat_len], &mut rule_buf);
    let answer = gate_op(
        &mut raw,
        op,
        held as u32,
        parsed_rules,
        u64::try_from(now_ms).unwrap_or(0),
    );
    write_ints(&mut env, &state, &raw);
    write_ints(&mut env, &out, &answer);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_padComboRules(
    mut env: JNIEnv,
    _: JClass,
    text: JString,
) -> jintArray {
    let text = string(&mut env, &text).unwrap_or_default();
    let rules = PadCombos::parse_lenient(&text).rules();
    let mut flat = [0i32; MAX_COMBOS * 2];
    let mut len = 0usize;
    for rule in rules.into_iter().take(MAX_COMBOS) {
        flat[len] = rule.buttons as i32;
        flat[len + 1] = rule.target as i32;
        len += 2;
    }
    let Some(arr) = crate::bridge::clear_err(&env, env.new_int_array(len as i32)) else {
        return std::ptr::null_mut();
    };
    if len > 0
        && crate::bridge::clear_err(&env, env.set_int_array_region(&arr, 0, &flat[..len])).is_none()
    {
        return std::ptr::null_mut();
    }
    arr.into_raw()
}

#[allow(clippy::too_many_arguments)]
fn edit_json(
    text: &str,
    op: &str,
    buttons: u32,
    target_idx: i32,
    remove_idx: i32,
    reserved: Reserved,
    vendor: i32,
    paddle_style: i32,
) -> serde_json::Value {
    let style = Style::of_vendor(u16::try_from(vendor).unwrap_or(0));
    let paddles = PaddleNames::from_code(paddle_style);
    let read = PadCombos::parse(text);
    let unreadable = read.is_err() && !text.trim().is_empty();
    let mut combos = read.unwrap_or_default();
    let mut ok = true;
    let mut error: Option<&'static str> = None;
    let mut error_code: Option<&'static str> = None;

    match op {
        "validate" => {
            if let Err(reason) = combos.validate(buttons, reserved) {
                ok = false;
                error = Some(reason.message());
                error_code = Some(reason.code());
            }
        }
        "add" => {
            let target = usize::try_from(target_idx)
                .ok()
                .and_then(Target::from_index)
                .unwrap_or(Target::GUIDE);
            if let Err(reason) = combos.add(buttons, target, reserved) {
                ok = false;
                error = Some(reason.message());
                error_code = Some(reason.code());
            }
        }
        "remove" => {
            ok = usize::try_from(remove_idx)
                .ok()
                .is_some_and(|idx| combos.remove(idx));
        }
        _ => {}
    }

    let encoded = if !combos.is_empty() {
        Some(combos.encode())
    } else if unreadable && op == "list" {
        Some(text.to_owned())
    } else {
        None
    };

    let entries: Vec<serde_json::Value> = combos
        .entries()
        .iter()
        .map(|entry| {
            serde_json::json!({
                "buttons": entry.buttons as i32,
                "buttonsLabel": format_buttons_for(entry.buttons, style, paddles),
                "target": entry.target.index(),
                "targetFlag": entry.target.wire_flag() as i32,
                "targetLabel": entry.target.label_for(style, paddles),
                "needsSteam": entry.target.needs_steam_controller(),
            })
        })
        .collect();

    let mut result = serde_json::json!({
        "ok": ok,
        "error": error,
        "errorCode": error_code,
        "text": encoded,
        "buttonsLabel": format_buttons_for(buttons, style, paddles),
        "entries": entries,
    });
    if op == "list" {
        let targets: Vec<serde_json::Value> = Target::ALL
            .iter()
            .map(|target| {
                serde_json::json!({
                    "index": target.index(),
                    "label": target.label_for(style, paddles),
                    "needsSteam": target.needs_steam_controller(),
                })
            })
            .collect();
        let pickable: Vec<serde_json::Value> = ComboButton::display_order(paddles)
            .into_iter()
            .map(|button| {
                serde_json::json!({
                    "flag": button.flag() as i32,
                    "label": button.label_for(style, paddles),
                })
            })
            .collect();
        result["targets"] = serde_json::Value::Array(targets);
        result["pickable"] = serde_json::Value::Array(pickable);
    }
    result
}

#[allow(clippy::too_many_arguments)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_padComboEdit(
    mut env: JNIEnv,
    _: JClass,
    text: JString,
    op: JString,
    buttons: jint,
    target_idx: jint,
    remove_idx: jint,
    menu_mask: jint,
    menu_also_mask: jint,
    quit_mask: jint,
    shortcut_mask: jint,
    vendor: jint,
    paddle_style: jint,
) -> jstring {
    let text = string(&mut env, &text).unwrap_or_default();
    let op = string(&mut env, &op).unwrap_or_default();
    let reserved = Reserved {
        menu: menu_mask as u32,
        menu_also: menu_also_mask as u32,
        quit: quit_mask as u32,
        pad_shortcuts: shortcut_mask as u8,
    };
    let answer = edit_json(
        &text,
        &op,
        buttons as u32,
        target_idx,
        remove_idx,
        reserved,
        vendor,
        paddle_style,
    );
    new_jstring(&mut env, &answer.to_string())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_padComboFormat(
    mut env: JNIEnv,
    _: JClass,
    mask: jint,
    vendor: jint,
    paddle_style: jint,
) -> jstring {
    let style = Style::of_vendor(u16::try_from(vendor).unwrap_or(0));
    let paddles = PaddleNames::from_code(paddle_style);
    new_jstring(&mut env, &format_buttons_for(mask as u32, style, paddles))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_padComboPaddleStyle(
    mut env: JNIEnv,
    _: JClass,
    vendor: jint,
    product: jint,
    name: JString,
) -> jint {
    let name = string(&mut env, &name).unwrap_or_default();
    PaddleNames::detect(
        u16::try_from(vendor).unwrap_or(0),
        u16::try_from(product).unwrap_or(0),
        &name,
    )
    .code()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarInputJni_padComboButtonFlag(
    _: JNIEnv,
    _: JClass,
    key_code: jint,
    scan_code: jint,
    has_paddles: jboolean,
) -> jint {
    nightjar_policy::controller::mapping::key_code_to_controller_flag(
        key_code,
        scan_code,
        has_paddles != 0,
    ) as jint
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_policy::gamepad_constants::button::{BACK, MISC, PADDLE1, PADDLE2, PLAY, SPECIAL};

    #[test]
    fn packed_gate_holds_and_releases_target() {
        let mut state = [0i32; 15];
        let rules = [Rule {
            buttons: PADDLE1 | PADDLE2,
            target: SPECIAL,
        }];
        // First paddle waits 80 ms.
        assert_eq!(
            gate_op(&mut state, STEP, PADDLE1, &rules, 100),
            [0, 0, 0, 0, 0, 80]
        );
        // Second paddle activates Guide immediately.
        assert_eq!(
            gate_op(&mut state, STEP, PADDLE1 | PADDLE2, &rules, 130),
            [0, SPECIAL as i32, 0, 0, 0, -1]
        );
        // First lifts -> Guide lifts, remaining paddle swallowed.
        assert_eq!(
            gate_op(&mut state, STEP, PADDLE2, &rules, 200),
            [0, 0, 0, 0, 0, -1]
        );
        // OFF while active releases target.
        gate_op(&mut state, STEP, 0, &rules, 220);
        gate_op(&mut state, STEP, PADDLE1 | PADDLE2, &rules, 300);
        assert_eq!(
            gate_op(&mut state, OFF, PADDLE1 | PADDLE2, &rules, 310),
            [0, 0, 0, 0, 0, -1]
        );
    }

    #[test]
    fn edit_json_validates_adds_and_removes() {
        let reserved = Reserved {
            menu: PLAY | BACK,
            menu_also: 0,
            quit: 0,
            pad_shortcuts: 0,
        };
        let refused = edit_json("", "add", PLAY | BACK, 0, -1, reserved, 0, 0);
        assert_eq!(refused["ok"], false);
        assert_eq!(refused["error"], "Already used to open the Control Center.");

        let added = edit_json("", "add", PADDLE1 | PADDLE2, 1, -1, reserved, 0, 0);
        assert_eq!(added["ok"], true);
        assert_eq!(added["entries"][0]["buttonsLabel"], "Paddle 1 + Paddle 2");
        assert_eq!(added["entries"][0]["targetLabel"], "Quick Access");
        assert_eq!(added["entries"][0]["targetFlag"], MISC as i32);
        assert_eq!(added["entries"][0]["needsSteam"], true);

        let text = added["text"].as_str().unwrap();
        let steam_list = edit_json(text, "list", 0, 0, -1, reserved, 0x28DE, 1);
        assert_eq!(steam_list["entries"][0]["buttonsLabel"], "L4 + R4");
        assert_eq!(steam_list["pickable"][0]["label"], "L4");
        let elite_list = edit_json(text, "list", 0, 0, -1, reserved, 0x045E, 2);
        assert_eq!(elite_list["entries"][0]["buttonsLabel"], "P1 + P3");
        assert_eq!(elite_list["pickable"][0]["label"], "P1");
        assert_eq!(elite_list["pickable"][1]["label"], "P2");

        let removed = edit_json(text, "remove", 0, 0, 0, reserved, 0, 0);
        assert_eq!(removed["ok"], true);
        assert!(removed["text"].is_null());
    }
}
