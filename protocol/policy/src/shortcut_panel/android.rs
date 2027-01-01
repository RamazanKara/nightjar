//! Nightjar's public TouchLayout JSON, plus the Android pad's custom_buttons for groups and wheel.
//! Keep the portable keyboard/mouse view useful to old readers. Never invent a fallback binding.

use super::{Binding, Button, Layout, Press};
use crate::shortcuts::{self, MAX_BYTES};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
struct Document {
    version: u8,
    name: Option<String>,
    touch_mode: Option<crate::touch_modes::TouchMode>,
    buttons: Option<Vec<Value>>,
    custom_buttons: Option<Vec<Value>>,
    macros: Option<Vec<Value>>,
    order: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct Portable {
    id: String,
    name: String,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    #[serde(default)]
    group: String,
    #[serde(default)]
    icon: String,
    opacity: Option<u8>,
    press: Option<Press>,
}

fn behavior(v: &Value, press: Option<Press>) -> Option<Press> {
    match v.get("toggle")?.as_bool()? {
        true if press.is_none_or(|p| p == Press::Toggle) => Some(Press::Toggle),
        false if press != Some(Press::Toggle) => Some(press.unwrap_or(Press::Hold)),
        _ => None,
    }
}

fn portable(v: Value, version: u8, layout: &mut Layout) -> Option<()> {
    let p: Portable = serde_json::from_value(v.clone()).ok()?;
    let kind = v["type"].as_str()?;
    let binding = match kind {
        "keyboard" => {
            let keys = v["keys"]
                .as_str()?
                .split('+')
                .map(|s| s.trim().to_owned())
                .collect::<Vec<_>>();
            Binding::Keys(shortcuts::normalize_keys(&keys).ok()?)
        }
        "mouse" => Binding::Mouse(serde_json::from_value(v["button"].clone()).ok()?),
        "gamepad" | "trigger" | "wasd" | "stick" | "dpad" if version == 2 => {
            if !valid_control(&v, kind) {
                return None;
            }
            layout.gamepad.push(v);
            return Some(());
        }
        _ => return None,
    };
    layout.buttons.push(Button {
        id: p.id,
        name: p.name,
        icon: p.icon,
        group: p.group,
        press: behavior(&v, p.press)?,
        opacity: p.opacity.unwrap_or(90),
        binding,
        x: p.x,
        y: p.y,
        width: p.width,
        height: p.height,
    });
    Some(())
}

fn valid_control(v: &Value, kind: &str) -> bool {
    let side = matches!(v["side"].as_str(), Some("left" | "right"));
    let stick = v["floating"].is_boolean()
        && v["deadzone"]
            .as_f64()
            .is_some_and(|n| (0.0..=0.5).contains(&n));
    match kind {
        "gamepad" => {
            v["toggle"].is_boolean()
                && matches!(
                    v["button"].as_str(),
                    Some(
                        "A" | "B"
                            | "X"
                            | "Y"
                            | "LB"
                            | "RB"
                            | "LS"
                            | "RS"
                            | "BACK"
                            | "START"
                            | "GUIDE"
                    )
                )
        }
        "trigger" => side && v["toggle"].is_boolean(),
        "stick" => side && stick,
        "wasd" => {
            stick
                && v["diagonal"]
                    .as_f64()
                    .is_some_and(|n| (0.0..=90.0).contains(&n))
                && shortcuts::normalize_keys(
                    &["up", "left", "down", "right"].map(|k| v[k].as_str().unwrap_or("").into()),
                )
                .is_ok()
        }
        "dpad" => true,
        _ => false,
    }
}

#[derive(Deserialize)]
struct Custom {
    id: String,
    label: String,
    binding_kind: String,
    #[serde(default)]
    group: String,
    #[serde(default)]
    icon: String,
    opacity: u8,
    cx: f32,
    cy: f32,
    width_scale: f32,
    height_scale: f32,
    press: Option<Press>,
}

fn custom(v: Value) -> Option<Button> {
    let c: Custom = serde_json::from_value(v.clone()).ok()?;
    let binding = match c.binding_kind.as_str() {
        "key" | "key_chord" => {
            let raw = v["keys"].as_array()?;
            if !(1..=4).contains(&raw.len()) || (c.binding_kind == "key" && raw.len() != 1) {
                return None;
            }
            let keys = raw
                .iter()
                .map(|n| shortcuts::try_key_name(u16::try_from(n.as_u64()?).ok()?))
                .collect::<Option<Vec<_>>>()?;
            Binding::Keys(shortcuts::normalize_keys(&keys).ok()?)
        }
        "mouse_button" => Binding::Mouse(serde_json::from_value(v["mouse_button"].clone()).ok()?),
        "mouse_scroll" => {
            Binding::Scroll(serde_json::from_value(v["scroll_direction"].clone()).ok()?)
        }
        "group" => Binding::Group {
            close_after_press: v["close_after_press"].as_bool()?,
        },
        _ => return None,
    };
    if !(0.0..=1.0).contains(&c.cx)
        || !(0.0..=1.0).contains(&c.cy)
        || !(0.5..=100.0).contains(&c.width_scale)
        || !(0.5..=100.0).contains(&c.height_scale)
    {
        return None;
    }
    let width = (c.width_scale * 0.1).clamp(0.04, 0.8);
    let height = (c.height_scale * 0.055).clamp(0.04, 0.8);
    Some(Button {
        name: if c.label.trim().is_empty() {
            c.id.clone()
        } else {
            c.label
        },
        id: c.id,
        binding,
        group: c.group,
        icon: if c.icon == "none" {
            String::new()
        } else {
            c.icon
        },
        opacity: c.opacity,
        press: behavior(&v, c.press)?,
        x: (c.cx - width / 2.).clamp(0., 1. - width),
        y: (c.cy - height / 2.).clamp(0., 1. - height),
        width,
        height,
    })
}

impl Layout {
    pub fn parse(json: &str, fallback_name: &str) -> Option<Self> {
        if json.len() > MAX_BYTES {
            return None;
        }
        let doc: Document = serde_json::from_str(json).ok()?;
        if !matches!(doc.version, 1 | 2) || doc.buttons.is_none() && doc.custom_buttons.is_none() {
            return None;
        }
        let mut layout = Self {
            name: doc.name.unwrap_or_else(|| fallback_name.into()),
            touch_mode: doc.touch_mode,
            buttons: vec![],
            gamepad: vec![],
        };
        for v in doc.buttons.unwrap_or_default() {
            portable(v, doc.version, &mut layout)?;
        }
        for v in doc.custom_buttons.unwrap_or_default() {
            layout.buttons.push(custom(v)?);
        }
        for v in doc.macros.unwrap_or_default() {
            let button: Button = serde_json::from_value(v).ok()?;
            if !matches!(button.binding, Binding::Saved(_)) {
                return None;
            }
            layout.buttons.push(button);
        }
        if !layout.valid() {
            return None;
        }
        if let Some(order) = doc.order {
            layout.buttons.sort_by_key(|b| {
                order
                    .iter()
                    .position(|id| id == &b.id)
                    .unwrap_or(usize::MAX)
            });
        }
        Some(layout)
    }

    pub fn encode(&self) -> Option<String> {
        if !self.valid() {
            return None;
        }
        let mut buttons = vec![];
        let mut custom = vec![];
        let mut macros = vec![];
        for b in &self.buttons {
            let mut item = json!({"id":b.id,"toggle":b.press==Press::Toggle,"opacity":b.opacity,
                "press":b.press,"group":b.group,"icon":b.icon});
            match &b.binding {
                Binding::Keys(keys) | Binding::Saved(crate::shortcuts::Shortcut { keys, .. })
                    if !matches!(&b.binding,Binding::Saved(s) if !s.steps.is_empty()) =>
                {
                    item["type"] = json!("keyboard");
                    item["keys"] = json!(shortcuts::normalize_keys(keys).ok()?.join(" + "));
                }
                Binding::Mouse(n) => {
                    item["type"] = json!("mouse");
                    item["button"] = json!(n);
                }
                Binding::Saved(_) => {
                    macros.push(b);
                    continue;
                }
                Binding::Group { .. } | Binding::Scroll(_) => {
                    if let Binding::Group { close_after_press } = b.binding {
                        item["binding_kind"] = json!("group");
                        item["close_after_press"] = json!(close_after_press);
                    } else if let Binding::Scroll(n) = b.binding {
                        item["binding_kind"] = json!("mouse_scroll");
                        item["scroll_direction"] = json!(n);
                    }
                    item["label"] = json!(b.name);
                    item["shape"] = json!("rect");
                    item["cx"] = json!(b.x + b.width / 2.);
                    item["cy"] = json!(b.y + b.height / 2.);
                    item["width_scale"] = json!(b.width / 0.1);
                    item["height_scale"] = json!(b.height / 0.055);
                    custom.push(item);
                    continue;
                }
                Binding::Keys(_) => return None,
            }
            item["name"] = json!(b.name);
            item["x"] = json!(b.x);
            item["y"] = json!(b.y);
            item["width"] = json!(b.width);
            item["height"] = json!(b.height);
            buttons.push(item);
        }
        buttons.extend(self.gamepad.iter().cloned());
        let data = json!({"version":if self.gamepad.is_empty(){1}else{2},"name":self.name,
            "touch_mode":self.touch_mode,"buttons":buttons,"custom_buttons":custom,
            "macros":macros,"order":self.buttons.iter().map(|b|&b.id).collect::<Vec<_>>()});
        let text = serde_json::to_string(&data).ok()?;
        (text.len() <= MAX_BYTES).then_some(text)
    }
}
