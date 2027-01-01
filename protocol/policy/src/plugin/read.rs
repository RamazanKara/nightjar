//! Bound the file before parsing. Only known, typed fields reach a renderer.

use super::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    TooLarge,
    Invalid,
    Format,
    Needs,
    Missing,
    Crashes,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Palette {
    pub id: String,
    pub name: String,
    pub night: Swatch,
    pub day: Option<Swatch>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Texts {
    summary: Option<String>,
    description: Option<String>,
    palettes: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
pub struct Plugin {
    format: u32,
    pub id: String,
    pub version: u32,
    #[serde(default)]
    pub needs: u32,
    pub name: String,
    author: String,
    license: String,
    idea: Option<String>,
    #[serde(default)]
    best: Vec<String>,
    summary: String,
    description: String,
    pub palettes: Vec<Palette>,
    #[serde(default)]
    texts: BTreeMap<String, Texts>,
    #[serde(skip)]
    parts: [Parts; 4],
    #[serde(skip)]
    size: usize,
}

#[derive(Debug, Serialize)]
pub struct Card<'a> {
    pub id: &'a str,
    pub version: u32,
    pub name: &'a str,
    pub author: &'a str,
    pub idea: Option<&'a str>,
    pub best: &'a [String],
    pub summary: &'a str,
    pub description: &'a str,
    pub size: usize,
    pub needs: u32,
    pub available: bool,
    pub palettes: Vec<Chip<'a>>,
    pub changes_home: bool,
    pub changes_sounds: bool,
}

#[derive(Debug, Serialize)]
pub struct Chip<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub accent: Rgb,
    pub day: bool,
}

impl Plugin {
    pub fn parts(&self, form: Form) -> &Parts {
        &self.parts[form as usize]
    }

    pub fn card(&self, form: Form, language: &str) -> Card<'_> {
        let lang = language.to_ascii_lowercase().replace('-', "_");
        let base = lang.split('_').next().unwrap_or_default();
        let regional = match base {
            "zh" if lang.starts_with("zh_hant")
                || matches!(lang.as_str(), "zh_tw" | "zh_hk" | "zh_mo") =>
            {
                "zh_hant"
            }
            "zh" => "zh_hans",
            "pt" => "pt_br",
            _ => base,
        };
        let text = self
            .texts
            .get(&lang)
            .or_else(|| self.texts.get(regional))
            .or_else(|| self.texts.get(base));
        let parts = self.parts(form);
        Card {
            id: &self.id,
            version: self.version,
            name: &self.name,
            author: &self.author,
            idea: self.idea.as_deref(),
            best: &self.best,
            summary: text
                .and_then(|t| t.summary.as_deref())
                .unwrap_or(&self.summary),
            description: text
                .and_then(|t| t.description.as_deref())
                .unwrap_or(&self.description),
            size: self.size,
            needs: self.needs,
            available: self.needs <= PARTS,
            palettes: self
                .palettes
                .iter()
                .map(|p| Chip {
                    id: &p.id,
                    name: text.and_then(|t| t.palettes.get(&p.id)).unwrap_or(&p.name),
                    accent: p.night.accent,
                    day: p.day.is_some(),
                })
                .collect(),
            changes_home: parts.home.stage != Stage::Side
                || parts.game.stage != Stage::Side
                || parts.home.library != Library::Rows
                || parts.home.covers != Covers::Poster
                || parts.home.names != Names::Under
                || parts.home.rows != [Row::Recent, Row::Favourites, Row::Stores]
                || parts.game.blocks != [Block::Stream, Block::About]
                || parts.game.facts != Facts::Line,
            changes_sounds: parts.sounds != Sounds::default(),
        }
    }
}

pub(super) fn id(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub(super) fn label(s: &str, limit: usize) -> bool {
    !s.trim().is_empty()
        && s.chars().count() <= limit
        && !s.chars().any(|c| {
            c.is_control()
                || matches!(c, '<'|'>'|'/'|'\\'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        && !s.to_ascii_lowercase().contains("www.")
}

fn valid(p: &Plugin) -> bool {
    id(&p.id)
        && !matches!(p.id.as_str(), "nightjar" | "own")
        && p.version > 0
        && p.license == "CC0-1.0"
        && label(&p.name, 32)
        && label(&p.author, 48)
        && p.idea.as_deref().is_none_or(|s| label(s, 48))
        && label(&p.summary, 100)
        && label(&p.description, 420)
        && p.best.len() <= 5
        && (1..=MAX_PALETTES).contains(&p.palettes.len())
        && p.palettes.iter().enumerate().all(|(i, a)| {
            id(&a.id) && label(&a.name, 24) && p.palettes[..i].iter().all(|b| a.id != b.id)
        })
        && p.texts.iter().all(|(lang, t)| {
            !lang.is_empty()
                && lang.len() <= 16
                && lang.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
                && t.summary.as_deref().is_none_or(|s| label(s, 100))
                && t.description.as_deref().is_none_or(|s| label(s, 420))
                && t.palettes
                    .iter()
                    .all(|(k, s)| label(s, 24) && p.palettes.iter().any(|a| a.id == *k))
        })
}

/// Per-form fields override the base one field at a time, never metadata or actions.
fn parts(root: &Value, form: &str) -> Result<Parts, Reason> {
    let mut v = json!({});
    for key in [
        "shape",
        "type",
        "background",
        "focus",
        "home",
        "game",
        "space",
        "motion",
        "sounds",
    ] {
        let group = &root[key];
        let specific = &root[form][key];
        if group.is_null() && specific.is_null() {
            continue;
        }
        if matches!(key, "space" | "motion" | "sounds") {
            v[key] = if specific.is_null() { group } else { specific }.clone();
        } else {
            v[key] = json!({});
            for layer in [group, &group[form], specific] {
                if layer.is_null() {
                    continue;
                }
                for (field, val) in layer.as_object().ok_or(Reason::Invalid)? {
                    if !matches!(field.as_str(), "phone" | "tablet" | "desktop" | "tv") {
                        v[key][field] = val.clone();
                    }
                }
            }
        }
    }
    let control = &v["shape"]["control"];
    if control == "round" {
        v["shape"]["control"] = json!(ROUND);
    } else if control.is_string()
        || (control.is_number() && !control.as_u64().is_some_and(|r| r <= 26))
    {
        v["shape"]["control"] = json!(Shape::default().control);
    }
    for (page, list, default, known) in [
        (
            "home",
            "rows",
            json!(["recent", "favourites", "stores"]),
            &["recent", "favourites", "stores", "yours", "all", "library"][..],
        ),
        (
            "game",
            "blocks",
            json!(["stream", "about"]),
            &["stream", "about", "ratings", "time", "alike"][..],
        ),
    ] {
        if let Some(value) = v[page].get_mut(list) {
            let items = value.as_array_mut().ok_or(Reason::Invalid)?;
            if !items.iter().all(Value::is_string) {
                return Err(Reason::Invalid);
            }
            items.retain(|x| known.contains(&x.as_str().unwrap_or_default()));
            if items.len() > known.len()
                || items
                    .iter()
                    .enumerate()
                    .any(|(i, a)| items[..i].contains(a))
            {
                return Err(Reason::Invalid);
            }
            if !items.is_empty() {
                continue;
            }
        }
        v[page][list] = default;
    }
    // A game's page has no library switch. Treat Home-only stage names like any unknown part here.
    if v["game"]["stage"] == "foot" {
        v["game"]["stage"] = json!("side");
    }
    let parts: Parts = serde_json::from_value(v).map_err(|_| Reason::Invalid)?;
    if parts.shape.line > 2
        || parts.shape.surface > 32
        || parts.shape.cover > 26
        || !(1.0..=1.06).contains(&parts.focus.grow)
    {
        return Err(Reason::Invalid);
    }
    Ok(parts)
}

pub fn read(bytes: &[u8]) -> Result<Plugin, Reason> {
    if bytes.len() > MAX_BYTES {
        return Err(Reason::TooLarge);
    }
    let root: Value = serde_json::from_slice(bytes).map_err(|_| Reason::Invalid)?;
    if root
        .get("format")
        .is_some_and(|v| v.as_u64() != Some(FORMAT.into()))
    {
        return Err(Reason::Format);
    }
    let mut p: Plugin = serde_json::from_value(root.clone()).map_err(|_| Reason::Invalid)?;
    p.best.retain(|s| {
        matches!(
            s.as_str(),
            "desktop" | "tv" | "handheld" | "tablet" | "phone"
        )
    });
    if p.format != FORMAT || !valid(&p) {
        return Err(Reason::Invalid);
    }
    p.size = bytes.len();
    // A future recipe still has a format-1 card. Its parts may have entirely new types.
    if p.needs > PARTS {
        return Ok(p);
    }
    p.parts = [
        parts(&root, "phone")?,
        parts(&root, "tablet")?,
        parts(&root, "desktop")?,
        parts(&root, "tv")?,
    ];
    Ok(p)
}

#[test]
fn the_five_files_and_the_tv_override() {
    let ids: Vec<&str> = BUNDLED.iter().map(|&(id, _)| id).collect();
    assert_eq!(
        ids,
        ["showcase", "panorama", "almanac", "high-score", "ledger"]
    );
    for &(id, _) in BUNDLED {
        assert!(bundled(id).unwrap().card(Form::Desktop, "en").available);
    }
    let showcase = bundled("showcase").unwrap();
    assert_eq!(showcase.version, 3);
    assert_eq!(showcase.parts(Form::Tv).home.bar, Bar::Hidden);
    assert_eq!(showcase.parts(Form::Tv).game.bar, Bar::Hidden);
    assert_eq!(showcase.parts(Form::Tv).home.stage, Stage::Center);
    assert_eq!(showcase.parts(Form::Tv).home.covers, Covers::Wide);
    assert_eq!(showcase.parts(Form::Phone).home.bar, Bar::Visible);
    // Thanks for the idea (nightjar#507); the look itself stays its author's.
    let card = showcase.card(Form::Tv, "de");
    assert_eq!((card.author, card.idea), ("RamazanKara", Some("freender")));

    let panorama = bundled("panorama").unwrap();
    assert_eq!(panorama.version, 1);
    assert_eq!(panorama.parts(Form::Tv).home.bar, Bar::Visible);
    assert_eq!(panorama.parts(Form::Tv).game.bar, Bar::Hidden);
    assert_eq!(panorama.parts(Form::Tv).home.stage, Stage::Foot);
    assert_eq!(panorama.parts(Form::Tv).home.covers, Covers::Poster);
    assert_eq!(panorama.parts(Form::Phone).home.bar, Bar::Visible);
    let card = panorama.card(Form::Tv, "de");
    assert_eq!(card.name, "Panorama");
    assert_eq!((card.author, card.idea), ("RamazanKara", Some("ludipraxa")));
    assert_eq!(card.best, ["tv", "handheld", "desktop"]);
}

#[test]
fn foot_is_only_a_home_stage_and_old_center_recipes_still_work() {
    let mut v: Value = serde_json::from_slice(BUNDLED[0].1).unwrap();
    v["home"]["stage"] = json!("center");
    v["home"]["tv"] = json!({"bar":"hidden"});
    v["game"]["stage"] = json!("foot");
    let p = read(v.to_string().as_bytes()).unwrap();
    let tv = p.parts(Form::Tv);
    assert!(!tv.art_is_page());
    assert_eq!(tv.home.stage, Stage::Center);
    assert_eq!(tv.home.bar, Bar::Hidden);
    assert_eq!(tv.game.stage, Stage::Side);
}

#[test]
fn format_one_keeps_unknown_parts_local() {
    let mut v: Value = serde_json::from_slice(BUNDLED[0].1).unwrap();
    v["home"]["stage"] = json!("future");
    v["home"]["rows"] = json!(["future"]);
    v["tablet"] = json!({"type":{"text":"mono"},"space":"compact","future":1});
    let p = read(v.to_string().as_bytes()).unwrap();
    assert!(p.card(Form::Tv, "en").available);
    assert_eq!(p.parts(Form::Tv).home.stage, Stage::Side);
    assert_eq!(
        p.parts(Form::Tv).home.rows,
        [Row::Recent, Row::Favourites, Row::Stores]
    );
    assert_eq!(p.parts(Form::Tv).game.stage, Stage::Center);
    assert_eq!(p.parts(Form::Tablet).faces.text, Face::Mono);
    assert_eq!(p.parts(Form::Tablet).space, Space::Compact);
    assert_eq!(p.parts(Form::Tv).space, Space::Roomy);
}

#[test]
fn unknown_list_entries_do_not_discard_known_neighbors() {
    let mut v: Value = serde_json::from_slice(BUNDLED[0].1).unwrap();
    v["home"]["rows"] = json!(["all", "future", "recent"]);
    v["game"]["blocks"] = json!(["new", "time", "other", "about"]);
    v["tv"] = json!({"game":{"blocks":[]},"home":{"rows":["unknown"]}});
    let p = read(v.to_string().as_bytes()).unwrap();
    assert_eq!(p.parts(Form::Phone).home.rows, [Row::All, Row::Recent]);
    assert_eq!(
        p.parts(Form::Phone).game.blocks,
        [Block::Time, Block::About]
    );
    assert_eq!(
        p.parts(Form::Tv).home.rows,
        [Row::Recent, Row::Favourites, Row::Stores]
    );
    assert_eq!(p.parts(Form::Tv).game.blocks, [Block::Stream, Block::About]);
}

#[test]
fn localized_cards_cover_each_shipped_palette_and_android_region_tags() {
    for id in ["showcase", "panorama", "almanac", "high-score", "ledger"] {
        let p = bundled(id).unwrap();
        assert!(p.description.chars().count() <= 190, "{id} en");
        for locale in [
            "de", "es", "fr", "it", "ja", "ko", "pl", "pt_br", "ru", "tr", "uk", "vi", "zh_hans",
            "zh_hant",
        ] {
            let t = &p.texts[locale];
            let card = p.card(Form::Desktop, locale);
            assert_eq!(Some(card.summary), t.summary.as_deref());
            assert_eq!(Some(card.description), t.description.as_deref());
            assert!(card.description.chars().count() <= 190, "{id} {locale}");
            for chip in card.palettes {
                assert_eq!(chip.name, t.palettes[chip.id]);
            }
        }
        for (locale, target) in [
            ("de-DE", "de"),
            ("pt-BR", "pt_br"),
            ("pt", "pt_br"),
            ("zh-CN", "zh_hans"),
            ("zh-TW", "zh_hant"),
            ("zh-Hant-HK", "zh_hant"),
        ] {
            assert_eq!(
                p.card(Form::Phone, locale).description,
                p.card(Form::Phone, target).description
            );
        }
        assert_eq!(p.card(Form::Desktop, "xx").description, p.description);
    }
}
