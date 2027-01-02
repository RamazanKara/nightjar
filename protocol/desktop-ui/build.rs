//! Pack only the offline previews the target can display. The screenshot generator can
//! build even with no previous pictures, including for a newly contributed plugin.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn main() {
    println!("cargo:rerun-if-changed=../../plugins");
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap();
    let tv = os == "tvos" || (os == "linux" && env::var("CARGO_CFG_TARGET_ARCH").unwrap() == "arm");
    let mut entries = Vec::new();
    for dir in fs::read_dir("../../plugins").unwrap().flatten() {
        let shots = dir.path().join("shots");
        if !dir.file_type().unwrap().is_dir() || !shots.is_dir() || shots.is_symlink() {
            continue;
        }
        for shot in fs::read_dir(shots).unwrap().flatten() {
            let path = shot.path();
            let name = shot.file_name();
            let name = name.to_string_lossy();
            if !shot.file_type().unwrap().is_file()
                || !name.ends_with(".webp")
                || !matches!(
                    name.split('-').next(),
                    Some("desktop" | "tv" | "tablet" | "phone")
                )
            {
                continue;
            }
            let enabled = match name.split('-').next() {
                Some("tv") => tv,
                Some("tablet") => os == "ios",
                Some("desktop") => !tv && os != "ios",
                Some("phone") => !tv,
                _ => false,
            };
            let cfg = if enabled { "" } else { "#[cfg(test)] " };
            let key = format!("{}/{}", dir.file_name().to_string_lossy(), name);
            entries.push(format!(
                "{cfg}({key:?}, include_bytes!({:?}) as &[u8]),",
                path.canonicalize().unwrap()
            ));
        }
    }
    entries.sort();
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    write_if_changed(
        &out.join("previews.rs"),
        &format!("&[{}]", entries.join("\n")),
    );
    generate_design_tokens(&out);
}

fn write_if_changed(path: &Path, content: &str) {
    if fs::read(path).is_ok_and(|existing| existing == content.as_bytes()) {
        return;
    }
    fs::write(path, content).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
}

fn generate_design_tokens(out_dir: &Path) {
    let tokens_path = Path::new("../../design/tokens.json");
    let mark_path = Path::new("../../site/assets/nightjar.svg");
    println!("cargo:rerun-if-changed={}", tokens_path.display());
    println!("cargo:rerun-if-changed={}", mark_path.display());

    let tokens_raw = fs::read_to_string(tokens_path).expect("read client/design/tokens.json");
    let mark_raw = fs::read_to_string(mark_path).expect("read client/site/assets/nightjar.svg");
    let entries = parse_flat_json_object(&tokens_raw);
    let faces = parse_nightjar_svg(&mark_raw);

    let mut out = String::from("#[allow(dead_code)]\nmod values {\n    use egui::Color32;\n");
    emit_token_consts(&mut out, &entries, false, "    ");
    out.push_str(
        "\n    pub type Face = (Color32, &'static [(f32, f32)]);\n    pub const NIGHTJAR: &[Face] = &[\n",
    );
    for face in &faces {
        out.push_str(&format!(
            "        (Color32::from_rgb({}, {}, {}), &[",
            face.r, face.g, face.b
        ));
        for (i, (x, y)) in face.coords.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            out.push_str(&format!("({x}.0, {y}.0)"));
        }
        out.push_str("]),\n");
    }
    out.push_str("    ];\n}\n\n#[allow(dead_code)]\nmod looks {\n    use egui::Color32;\n");
    emit_token_consts(&mut out, &entries, true, "    ");
    out.push_str(
        "}\n\n#[allow(unused_imports)]\npub use looks::*;\n#[allow(unused_imports)]\npub use values::*;\n",
    );
    write_if_changed(&out_dir.join("design_tokens.rs"), &out);
}

enum JsonVal {
    Str(String),
    Num(String),
}

fn parse_flat_json_object(src: &str) -> Vec<(String, JsonVal)> {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let skip_ws = |i: &mut usize| {
        while *i < bytes.len() && bytes[*i].is_ascii_whitespace() {
            *i += 1;
        }
    };
    let read_str = |i: &mut usize| -> String {
        assert_eq!(bytes[*i], b'"', "expected '\"' in tokens.json at {i}");
        *i += 1;
        let mut s = String::new();
        while *i < bytes.len() {
            let b = bytes[*i];
            if b == b'"' {
                *i += 1;
                return s;
            }
            if b == b'\\' {
                *i += 1;
                match bytes[*i] {
                    b'"' => s.push('"'),
                    b'\\' => s.push('\\'),
                    b'/' => s.push('/'),
                    b'n' => s.push('\n'),
                    b'r' => s.push('\r'),
                    b't' => s.push('\t'),
                    other => panic!("unsupported escape \\{} in tokens.json", other as char),
                }
                *i += 1;
            } else {
                let ch = src[*i..].chars().next().unwrap();
                s.push(ch);
                *i += ch.len_utf8();
            }
        }
        panic!("unterminated string in tokens.json");
    };

    skip_ws(&mut i);
    assert_eq!(bytes[i], b'{', "tokens.json must be a JSON object");
    i += 1;
    let mut out = Vec::new();
    loop {
        skip_ws(&mut i);
        if bytes[i] == b'}' {
            break;
        }
        let key = read_str(&mut i);
        skip_ws(&mut i);
        assert_eq!(bytes[i], b':', "expected ':' after key {key:?}");
        i += 1;
        skip_ws(&mut i);
        let val = if bytes[i] == b'"' {
            JsonVal::Str(read_str(&mut i))
        } else {
            let start = i;
            while i < bytes.len() && !matches!(bytes[i], b',' | b'}' | b' ' | b'\t' | b'\r' | b'\n')
            {
                i += 1;
            }
            JsonVal::Num(src[start..i].to_owned())
        };
        if !key.starts_with('$') {
            out.push((key, val));
        }
        skip_ws(&mut i);
        if bytes[i] == b',' {
            i += 1;
        }
    }
    out
}

fn snake_upper(key: &str) -> String {
    let mut out = String::with_capacity(key.len() + 8);
    let mut prev: Option<char> = None;
    for ch in key.chars() {
        if ch == '.' {
            out.push('_');
            prev = Some('_');
            continue;
        }
        if ch.is_ascii_uppercase()
            && prev.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit())
        {
            out.push('_');
        }
        out.push(ch.to_ascii_uppercase());
        prev = Some(ch);
    }
    out
}

fn is_int_token(key: &str) -> bool {
    let last = key.rsplit('.').next().unwrap_or(key);
    matches!(
        last,
        "ms" | "navMaxMs"
            | "firstFeedbackFrames"
            | "frames"
            | "weight"
            | "bakedThumbW"
            | "bakedThumbH"
            | "settleMs"
            | "minBudgetHz"
    )
}

fn parse_rgba(value: &str) -> (u8, u8, u8, u8) {
    let hex = value
        .strip_prefix('#')
        .unwrap_or_else(|| panic!("invalid color {value:?}"));
    assert!(hex.len() == 6 || hex.len() == 8, "invalid color {value:?}");
    let byte = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).expect("hex byte");
    let a = if hex.len() == 8 { byte(6) } else { 255 };
    (byte(0), byte(2), byte(4), a)
}

fn premul_channel(c: u8, a: u8) -> u8 {
    // Match Python's round(c * a / 255) (round half to even).
    let num = u32::from(c) * u32::from(a);
    let q = num / 255;
    let rem = num % 255;
    let cmp = rem * 2;
    let rounded = if cmp > 255 || (cmp == 255 && q % 2 == 1) {
        q + 1
    } else {
        q
    };
    rounded as u8
}

fn emit_token_consts(out: &mut String, entries: &[(String, JsonVal)], looks: bool, indent: &str) {
    for (key, val) in entries {
        if key.starts_with("glass.") || key.starts_with("day.glass.") {
            continue;
        }
        let head = key.split('.').next().unwrap_or("");
        let is_look = matches!(head, "day" | "oled" | "hc");
        if is_look != looks {
            continue;
        }
        let name = snake_upper(key);
        match val {
            JsonVal::Str(s) if s.starts_with('#') => {
                let (r, g, b, a) = parse_rgba(s);
                let (pr, pg, pb) = (
                    premul_channel(r, a),
                    premul_channel(g, a),
                    premul_channel(b, a),
                );
                out.push_str(&format!(
                    "{indent}pub const {name}: Color32 = Color32::from_rgba_premultiplied({pr}, {pg}, {pb}, {a});\n"
                ));
            }
            JsonVal::Str(s) => {
                out.push_str(&format!("{indent}pub const {name}: &str = {s:?};\n"));
            }
            JsonVal::Num(n) if is_int_token(key) => {
                let v: u32 = n.parse().unwrap_or_else(|e| panic!("int {key}={n}: {e}"));
                out.push_str(&format!("{indent}pub const {name}: u32 = {v};\n"));
            }
            JsonVal::Num(n) => {
                let v: f64 = n.parse().unwrap_or_else(|e| panic!("float {key}={n}: {e}"));
                let mut repr = format!("{v}");
                if !repr.contains('.') && !repr.contains('e') && !repr.contains('E') {
                    repr.push_str(".0");
                }
                out.push_str(&format!("{indent}pub const {name}: f32 = {repr};\n"));
            }
        }
    }
}

struct SvgFace {
    r: u8,
    g: u8,
    b: u8,
    coords: Vec<(u32, u32)>,
}

fn parse_nightjar_svg(svg: &str) -> Vec<SvgFace> {
    assert!(
        svg.contains("viewBox=\"0 0 64 64\""),
        "nightjar.svg must have viewBox=\"0 0 64 64\""
    );
    let mut faces = Vec::new();
    for line in svg.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("<path ") {
            continue;
        }
        let fill = trimmed
            .split("fill=\"")
            .nth(1)
            .and_then(|s| s.split('"').next())
            .expect("path fill");
        let d = trimmed
            .split("d=\"")
            .nth(1)
            .and_then(|s| s.split('"').next())
            .expect("path d");
        let (r, g, b, _) = parse_rgba(fill);
        let body = d
            .strip_prefix('M')
            .and_then(|s| s.strip_suffix('Z'))
            .expect("M...Z path");
        let nums: Vec<u32> = body
            .split_whitespace()
            .map(|tok| tok.parse::<u32>().expect("svg coord"))
            .collect();
        assert!(
            nums.len() >= 6 && nums.len().is_multiple_of(2),
            "polygon coords"
        );
        let coords = nums
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[x, y]| (x, y))
            .collect();
        faces.push(SvgFace { r, g, b, coords });
    }
    assert!(!faces.is_empty(), "nightjar.svg has no paths");
    faces
}
