//! Nightjar's public TouchLayout JSON, plus the Android pad's custom_buttons for groups and wheel.
//! Keep the portable keyboard/mouse view useful to old readers. Never invent a fallback binding.

use super::{Binding, Button, KeepOpen, Layout, Preserve, Press};
use crate::shortcuts::{self, MAX_BYTES};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

const PORTABLE_KNOWN_KEYS: &[&str] = &[
    "id",
    "name",
    "type",
    "keys",
    "saved",
    "button",
    "toggle",
    "press",
    "keep_open",
    "group",
    "icon",
    "opacity",
    "x",
    "y",
    "width",
    "height",
];

const CUSTOM_KNOWN_KEYS: &[&str] = &[
    "id",
    "label",
    "binding_kind",
    "keys",
    "mouse_button",
    "scroll_direction",
    "close_after_press",
    "toggle",
    "press",
    "keep_open",
    "group",
    "icon",
    "opacity",
    "cx",
    "cy",
    "width_scale",
    "height_scale",
    "shape",
];

pub(super) const TOP_KNOWN_KEYS: &[&str] = &[
    "version",
    "name",
    "touch_mode",
    "buttons",
    "touch_zones",
    "custom_buttons",
    "macros",
    "order",
];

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
}

fn sanitize_name(raw: &str) -> String {
    let cleaned = raw
        .chars()
        .filter(|ch| !ch.is_control())
        .collect::<String>();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return "Layout".to_owned();
    }
    let mut used = 0usize;
    let out = trimmed
        .chars()
        .take_while(|ch| {
            used += ch.len_utf16();
            used <= shortcuts::MAX_NAME
        })
        .collect::<String>()
        .trim_end()
        .to_owned();
    if out.is_empty() {
        "Layout".to_owned()
    } else {
        out
    }
}

/// A newer app's way of pressing is kept as its name. Anything but a name is no layout.
fn parse_optional_press(v: &Value) -> Option<(Option<Press>, Option<Value>)> {
    match v.get("press") {
        None | Some(Value::Null) => Some((None, None)),
        Some(raw) => match serde_json::from_value::<Press>(raw.clone()) {
            Ok(press) => Some((Some(press), None)),
            Err(_) => raw.is_string().then(|| (None, Some(raw.clone()))),
        },
    }
}

/// A newer app's keep-open choice is kept as its name. Older files omit it.
fn parse_optional_keep_open(v: &Value) -> Option<(KeepOpen, Option<Value>)> {
    match v.get("keep_open") {
        None | Some(Value::Null) => Some((KeepOpen::Panel, None)),
        Some(raw) => match serde_json::from_value::<KeepOpen>(raw.clone()) {
            Ok(keep_open) => Some((keep_open, None)),
            Err(_) => raw
                .is_string()
                .then(|| (KeepOpen::Panel, Some(raw.clone()))),
        },
    }
}

fn collect_extra_fields(
    v: &Value,
    known: &[&str],
    unknown_press: Option<Value>,
    unknown_keep_open: Option<Value>,
    keep_non_rect_shape: bool,
) -> BTreeMap<String, Value> {
    let mut extra = BTreeMap::new();
    if let Some(obj) = v.as_object() {
        for (k, val) in obj {
            if k == "shape" && keep_non_rect_shape {
                if val.as_str() != Some("rect") {
                    extra.insert(k.clone(), val.clone());
                }
                continue;
            }
            if !known.contains(&k.as_str()) {
                extra.insert(k.clone(), val.clone());
            }
        }
    }
    if let Some(press) = unknown_press {
        extra.insert("press".to_owned(), press);
    }
    if let Some(keep_open) = unknown_keep_open {
        extra.insert("keep_open".to_owned(), keep_open);
    }
    extra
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
    if !super::label(&p.name) || !super::geometry(p.x, p.y, p.width, p.height) {
        return None;
    }
    let kind = v["type"].as_str()?;
    let binding = match kind {
        "keyboard" => {
            let keys = v["keys"]
                .as_str()?
                .split('+')
                .map(|s| s.trim().to_owned())
                .collect::<Vec<_>>();
            let keys = shortcuts::normalize_keys(&keys).ok()?;
            if let Some(saved) = v.get("saved") {
                let shortcut: shortcuts::Shortcut = serde_json::from_value(saved.clone()).ok()?;
                if !shortcut.steps.is_empty() || shortcut.keys != keys {
                    return None;
                }
                Binding::Saved(shortcut)
            } else {
                Binding::Keys(keys)
            }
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
    let (press, unknown_press) = parse_optional_press(&v)?;
    let (keep_open, unknown_keep_open) = parse_optional_keep_open(&v)?;
    let extra = collect_extra_fields(
        &v,
        PORTABLE_KNOWN_KEYS,
        unknown_press,
        unknown_keep_open,
        false,
    );
    if !extra.is_empty() {
        layout.preserve.button_fields.insert(p.id.clone(), extra);
    }
    layout.buttons.push(Button {
        id: p.id,
        name: p.name,
        icon: p.icon,
        group: p.group,
        press: behavior(&v, press)?,
        keep_open,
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
    cx: f64,
    cy: f64,
    width_scale: f64,
    height_scale: f64,
}

enum CustomItem {
    Shown(Button, BTreeMap<String, Value>),
    Unshown(String, Value),
}

fn valid_custom_bounds(c: &Custom) -> bool {
    c.opacity <= 100
        && (0.0..=1.0).contains(&c.cx)
        && (0.0..=1.0).contains(&c.cy)
        && (0.5..=100.0).contains(&c.width_scale)
        && (0.5..=100.0).contains(&c.height_scale)
}

fn custom(v: Value) -> Option<CustomItem> {
    let c: Custom = serde_json::from_value(v.clone()).ok()?;
    if !valid_custom_bounds(&c) {
        return None;
    }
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
        // Android pad controls that this device does not show are kept verbatim in the file.
        "gamepad_button" | "slider" | "switch_layout" if shortcuts::valid_id(&c.id) => {
            return Some(CustomItem::Unshown(c.id, v));
        }
        _ => return None,
    };
    let (press, unknown_press) = parse_optional_press(&v)?;
    let (keep_open, unknown_keep_open) = parse_optional_keep_open(&v)?;
    let extra = collect_extra_fields(
        &v,
        CUSTOM_KNOWN_KEYS,
        unknown_press,
        unknown_keep_open,
        true,
    );
    // Keep centre/scale calculations in f64. Rounding a centre to f32
    // before recovering the corner can reorder two buttons in the same row.
    let width = (c.width_scale * 0.1).clamp(0.04, 0.8);
    let height = (c.height_scale * 0.055).clamp(0.04, 0.8);
    Some(CustomItem::Shown(
        Button {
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
            press: behavior(&v, press)?,
            keep_open,
            x: (c.cx - width / 2.).clamp(0., 1. - width) as f32,
            y: (c.cy - height / 2.).clamp(0., 1. - height) as f32,
            width: width as f32,
            height: height as f32,
        },
        extra,
    ))
}

impl Layout {
    pub fn parse(json: &str, fallback_name: &str) -> Option<Self> {
        if json.len() > MAX_BYTES {
            return None;
        }
        let mut root: Map<String, Value> = serde_json::from_str(json).ok()?;
        let version: u8 = serde_json::from_value(root.get("version")?.clone()).ok()?;
        if !matches!(version, 1 | 2)
            || (!root.contains_key("buttons") && !root.contains_key("custom_buttons"))
        {
            return None;
        }
        let name = match root.remove("name") {
            Some(Value::String(s)) if !s.trim().is_empty() => s,
            Some(Value::String(_)) | Some(Value::Null) | None => sanitize_name(fallback_name),
            Some(_) => return None,
        };
        let mut preserve = Preserve::default();
        let touch_mode = match root.remove("touch_mode") {
            None | Some(Value::Null) => None,
            Some(val) => match serde_json::from_value::<crate::touch_modes::TouchMode>(val.clone())
            {
                Ok(mode) => Some(mode),
                Err(_) if !val.is_string() => return None,
                Err(_) => {
                    preserve.fields.insert("touch_mode".to_owned(), val);
                    None
                }
            },
        };
        if let Some(zones) = root.remove("touch_zones") {
            match zones.as_array() {
                Some(arr) if !arr.is_empty() => {
                    preserve.fields.insert("touch_zones".to_owned(), zones);
                }
                Some(_) => {}
                None => return None,
            }
        }
        let buttons_raw: Option<Vec<Value>> = match root.remove("buttons") {
            None | Some(Value::Null) => None,
            Some(v) => Some(serde_json::from_value(v).ok()?),
        };
        let custom_raw: Option<Vec<Value>> = match root.remove("custom_buttons") {
            None | Some(Value::Null) => None,
            Some(v) => Some(serde_json::from_value(v).ok()?),
        };
        let macros_raw: Option<Vec<Value>> = match root.remove("macros") {
            None | Some(Value::Null) => None,
            Some(v) => Some(serde_json::from_value(v).ok()?),
        };
        let order: Option<Vec<String>> = match root.remove("order") {
            None | Some(Value::Null) => None,
            Some(v) => Some(serde_json::from_value(v).ok()?),
        };
        for (k, val) in root {
            if !TOP_KNOWN_KEYS.contains(&k.as_str()) {
                preserve.fields.insert(k, val);
            }
        }
        let mut layout = Self {
            name,
            touch_mode,
            buttons: vec![],
            gamepad: vec![],
            preserve,
        };
        for v in buttons_raw.unwrap_or_default() {
            portable(v, version, &mut layout)?;
        }
        let portable_count = layout.buttons.len();
        let mut custom_ids = std::collections::HashSet::new();
        for v in custom_raw.unwrap_or_default() {
            match custom(v)? {
                CustomItem::Unshown(id, raw) => {
                    if !custom_ids.insert(id) {
                        return None;
                    }
                    layout.preserve.custom_buttons.push(raw);
                }
                CustomItem::Shown(item, extra) => {
                    if !custom_ids.insert(item.id.clone()) {
                        return None;
                    }
                    if !extra.is_empty() {
                        layout.preserve.custom_fields.insert(item.id.clone(), extra);
                    }
                    // A file can contain both Android views. Never let a conflicting second
                    // representation redirect an imported key, mouse button or group.
                    if let Some(other) = layout.buttons[..portable_count]
                        .iter_mut()
                        .find(|b| b.id == item.id)
                    {
                        let binding = match &other.binding {
                            Binding::Saved(s) => Binding::Keys(s.keys.clone()),
                            binding => binding.clone(),
                        };
                        if item.binding != binding
                            || item.group != other.group
                            || item.press != other.press
                            || (other.keep_open != KeepOpen::Panel
                                && item.keep_open != KeepOpen::Panel
                                && other.keep_open != item.keep_open)
                        {
                            return None;
                        }
                        if other.keep_open == KeepOpen::Panel {
                            other.keep_open = item.keep_open;
                        }
                    } else {
                        layout.buttons.push(item);
                    }
                }
            }
        }
        for v in macros_raw.unwrap_or_default() {
            let button: Button = serde_json::from_value(v).ok()?;
            if !matches!(button.binding, Binding::Saved(_)) {
                return None;
            }
            layout.buttons.push(button);
        }
        if !layout.valid() {
            return None;
        }
        if let Some(order) = order {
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
            if b.keep_open != KeepOpen::Panel {
                item["keep_open"] = json!(b.keep_open);
            }
            let mut pad = item.clone();
            pad["label"] = json!(b.name);
            pad["shape"] = json!("rect");
            pad["cx"] = json!(f64::from(b.x) + f64::from(b.width) / 2.);
            pad["cy"] = json!(f64::from(b.y) + f64::from(b.height) / 2.);
            pad["width_scale"] = json!((f64::from(b.width) / 0.1).max(0.5));
            pad["height_scale"] = json!(f64::from(b.height) / 0.055);
            let mut has_custom = false;
            match &b.binding {
                Binding::Saved(s) if !s.steps.is_empty() => {
                    macros.push(b);
                    continue;
                }
                Binding::Keys(keys) | Binding::Saved(shortcuts::Shortcut { keys, .. }) => {
                    let keys = shortcuts::normalize_keys(keys).ok()?;
                    item["type"] = json!("keyboard");
                    item["keys"] = json!(keys.join(" + "));
                    if let Binding::Saved(s) = &b.binding {
                        item["saved"] = json!(s);
                    }
                    // PadCustomButton has a four-key limit. Its reader would silently truncate.
                    if keys.len() <= 4 {
                        pad["binding_kind"] =
                            json!(if keys.len() == 1 { "key" } else { "key_chord" });
                        pad["keys"] = json!(
                            keys.iter()
                                .map(|name| shortcuts::key_code(name))
                                .collect::<Option<Vec<_>>>()?
                        );
                        has_custom = true;
                    }
                }
                Binding::Mouse(n) => {
                    item["type"] = json!("mouse");
                    item["button"] = json!(n);
                    pad["binding_kind"] = json!("mouse_button");
                    pad["mouse_button"] = json!(n);
                    has_custom = true;
                }
                Binding::Group { close_after_press } => {
                    pad["binding_kind"] = json!("group");
                    pad["close_after_press"] = json!(close_after_press);
                    if let (Some(obj), Some(extra)) =
                        (pad.as_object_mut(), self.preserve.custom_fields.get(&b.id))
                    {
                        for (k, v) in extra {
                            obj.insert(k.clone(), v.clone());
                        }
                    }
                    custom.push(pad);
                    continue;
                }
                Binding::Scroll(n) => {
                    pad["binding_kind"] = json!("mouse_scroll");
                    pad["scroll_direction"] = json!(n);
                    if let (Some(obj), Some(extra)) =
                        (pad.as_object_mut(), self.preserve.custom_fields.get(&b.id))
                    {
                        for (k, v) in extra {
                            obj.insert(k.clone(), v.clone());
                        }
                    }
                    custom.push(pad);
                    continue;
                }
            }
            if has_custom {
                if let (Some(obj), Some(extra)) =
                    (pad.as_object_mut(), self.preserve.custom_fields.get(&b.id))
                {
                    for (k, v) in extra {
                        obj.insert(k.clone(), v.clone());
                    }
                }
                custom.push(pad);
            }
            item["name"] = json!(b.name);
            item["x"] = json!(b.x);
            item["y"] = json!(b.y);
            item["width"] = json!(b.width);
            item["height"] = json!(b.height);
            if let (Some(obj), Some(extra)) =
                (item.as_object_mut(), self.preserve.button_fields.get(&b.id))
            {
                for (k, v) in extra {
                    obj.insert(k.clone(), v.clone());
                }
            }
            buttons.push(item);
        }
        buttons.extend(self.gamepad.iter().cloned());
        custom.extend(self.preserve.custom_buttons.iter().cloned());
        let mut data = json!({
            "version": if self.gamepad.is_empty() { 1 } else { 2 },
            "name": self.name,
            "touch_mode": self.touch_mode,
            "buttons": buttons,
            "touch_zones": [],
            "custom_buttons": custom,
            "macros": macros,
            "order": self.buttons.iter().map(|b| &b.id).collect::<Vec<_>>(),
        });
        if let Some(obj) = data.as_object_mut() {
            for (k, v) in &self.preserve.fields {
                if k == "touch_mode" && self.touch_mode.is_some() {
                    continue;
                }
                obj.insert(k.clone(), v.clone());
            }
        }
        let text = serde_json::to_string(&data).ok()?;
        (text.len() <= MAX_BYTES).then_some(text)
    }
}
