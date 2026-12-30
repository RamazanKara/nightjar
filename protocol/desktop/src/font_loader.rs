//! OS system-font discovery (`skrifa`, `core-text`, Windows Fonts, Linux `fc-match`) and OS
//! reduced-motion preference registered into `nightjar-desktop-ui::theme`.

use egui::FontData;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(any(target_os = "linux", test))]
use std::time::Instant;

use nightjar_desktop_config::strings::Lang;
use nightjar_desktop_ui::theme::{SystemFonts, fallback_ahead};

#[cfg(windows)]
pub fn os_reduces_motion() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };
    let mut animations = 1i32;
    // SAFETY: the pointer is to a live BOOL-sized integer, which this action writes.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut animations as *mut i32).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_ok() && animations == 0
}

#[cfg(target_os = "macos")]
pub fn os_reduces_motion() -> bool {
    // SAFETY: `NSWorkspace::sharedWorkspace()` returns the shared AppKit singleton and
    // `accessibilityDisplayShouldReduceMotion` is a read-only display preference query.
    unsafe {
        objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
    }
}

#[cfg(any(target_os = "ios", target_os = "tvos"))]
pub fn os_reduces_motion() -> bool {
    crate::ios_bridge::reduces_motion()
}

/// Whether `org.freedesktop.appearance` `reduced-motion` (`1` = reduce) asks to reduce motion.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub(crate) fn portal_reduces_motion(value: u32) -> bool {
    value == 1
}

#[cfg(target_os = "linux")]
pub fn os_reduces_motion() -> bool {
    if std::env::var_os("GTK_ENABLE_ANIMATIONS").is_some_and(|v| v == "0") {
        return true;
    }
    use std::time::Duration;
    use zbus::blocking::{Proxy, connection::Builder};
    use zbus::zvariant::OwnedValue;
    let read = (|| -> zbus::Result<OwnedValue> {
        let connection = Builder::session()?
            .method_timeout(Duration::from_millis(200))
            .build()?;
        let portal = Proxy::new_owned(
            connection,
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Settings",
        )?;
        portal.call("ReadOne", &("org.freedesktop.appearance", "reduced-motion"))
    })();
    read.ok()
        .and_then(|v| u32::try_from(v).ok())
        .is_some_and(portal_reduces_motion)
}

/// Validates a loaded font face with `skrifa` so egui never panics on WOFF2 or broken indices.
#[cfg(test)]
pub fn is_usable_face(data: &FontData) -> bool {
    skrifa::FontRef::from_index((*data.font).as_ref(), data.index).is_ok()
}

/// Validates a loaded font face with `skrifa` and requires outline glyph tables (`glyf`, `CFF `,
/// or `CFF2`), rejecting bitmap-only faces (`sbix`/`CBDT` such as `Apple Color Emoji`) that
/// `ab_glyph`/egui cannot draw.
pub fn is_usable_outline_face(data: &FontData) -> bool {
    use skrifa::raw::TableProvider;
    let Ok(font) = skrifa::FontRef::from_index((*data.font).as_ref(), data.index) else {
        return false;
    };
    font.data_for_tag(skrifa::Tag::new(b"glyf")).is_some()
        || font.data_for_tag(skrifa::Tag::new(b"CFF ")).is_some()
        || font.data_for_tag(skrifa::Tag::new(b"CFF2")).is_some()
}

/// Where a language's letters come from when Figtree has not got them.
struct Fallback {
    ahead: bool,
    regular: &'static [Face],
    semibold: &'static [Face],
    /// What to install, in [`faces::INSTALL`], when none is found.
    install: usize,
}

fn fallback(lang: Lang) -> Option<Fallback> {
    let (ahead, regular, semibold, install) = match lang {
        Lang::En | Lang::De | Lang::Es | Lang::Fr | Lang::It | Lang::PtBr => return None,
        Lang::Pl | Lang::Ru | Lang::Tr | Lang::Uk | Lang::Vi => (
            fallback_ahead(lang).unwrap_or(true),
            faces::SANS,
            faces::SANS_SEMIBOLD,
            0,
        ),
        Lang::Ja => (false, faces::JA, faces::JA_SEMIBOLD, 1),
        Lang::Ko => (false, faces::KO, faces::KO_SEMIBOLD, 1),
        Lang::ZhHans => (false, faces::ZH_HANS, faces::ZH_HANS_SEMIBOLD, 1),
        Lang::ZhHant => (false, faces::ZH_HANT, faces::ZH_HANT_SEMIBOLD, 1),
    };
    Some(Fallback {
        ahead,
        regular,
        semibold,
        install,
    })
}

fn load_emoji() -> Option<FontData> {
    static EMOJI: std::sync::OnceLock<Option<FontData>> = std::sync::OnceLock::new();
    EMOJI
        .get_or_init(|| {
            faces::EMOJI
                .iter()
                .find_map(|face| load(face).filter(is_usable_outline_face))
        })
        .clone()
}

/// The one missing-font notice queued for the launcher to show once, beside the log line:
/// a language whose letters no system font draws would otherwise only show boxes.
static MISSING_FONT_NOTICE: Mutex<Option<String>> = Mutex::new(None);
static MISSING_FONT_NOTICED: AtomicBool = AtomicBool::new(false);

/// Queues the missing-font notice once a run.
fn note_missing_font(lang_name: &str, install: &str) {
    if MISSING_FONT_NOTICED.swap(true, Ordering::Relaxed) {
        return;
    }
    if let Ok(mut slot) = MISSING_FONT_NOTICE.lock() {
        *slot = Some(format!(
            "No font on this system draws {lang_name}: its text may show as boxes. Install {install}"
        ));
    }
}

/// Takes the queued missing-font notice, once, so the launcher can show it as a toast.
pub fn take_missing_font_notice() -> Option<String> {
    MISSING_FONT_NOTICE
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
}

/// The system faces for `lang`'s letters (and outline emoji fallback across all languages),
/// the first found of each list. Says so in the log when a language that needs a text face
/// finds none: its text then shows in boxes or in a mix of weights.
pub fn system_fonts(lang: Lang) -> SystemFonts {
    let emoji = load_emoji();
    let Some(fallback) = fallback(lang) else {
        return SystemFonts {
            emoji,
            ..SystemFonts::default()
        };
    };
    let regular = fallback.regular.iter().find_map(load);
    let semibold = fallback.semibold.iter().find_map(load);
    if regular.is_none() {
        eprintln!(
            "nightjar: no system font draws {}; its text will show as boxes or in mixed weights. Install {}",
            lang.name(),
            faces::INSTALL[fallback.install]
        );
        note_missing_font(lang.name(), faces::INSTALL[fallback.install]);
    }
    SystemFonts {
        ahead: fallback.ahead,
        regular,
        semibold,
        emoji,
    }
}

/// A face in Windows' font folder: its file, and the family and style in its name table, which
/// pick it out of a collection (.ttc).
#[cfg(windows)]
type Face = (&'static str, &'static str, &'static str);

/// A fontconfig pattern and the family the match must have: fc-match answers every pattern with
/// some font.
#[cfg(target_os = "linux")]
type Face = (&'static str, &'static str);

/// Windows 10 and 11 ship Segoe UI, Yu Gothic, Malgun Gothic, YaHei and JhengHei; Meiryo
/// comes with the optional Japanese Supplemental Fonts, so it is only the second choice. The UI cuts (Yu Gothic UI, YaHei UI, JhengHei UI) have
/// the tighter line height menus want.
#[cfg(windows)]
mod faces {
    use super::Face;
    pub const SANS: &[Face] = &[("segoeui.ttf", "Segoe UI", "Regular")];
    pub const SANS_SEMIBOLD: &[Face] = &[("seguisb.ttf", "Segoe UI Semibold", "Regular")];
    pub const JA: &[Face] = &[
        ("YuGothM.ttc", "Yu Gothic UI", "Regular"),
        ("meiryo.ttc", "Meiryo UI", "Regular"),
        ("meiryo.ttc", "Meiryo", "Regular"),
    ];
    pub const JA_SEMIBOLD: &[Face] = &[
        ("YuGothB.ttc", "Yu Gothic UI Semibold", "Regular"),
        ("meiryob.ttc", "Meiryo UI", "Bold"),
        ("meiryob.ttc", "Meiryo", "Bold"),
    ];
    pub const KO: &[Face] = &[("malgun.ttf", "Malgun Gothic", "Regular")];
    pub const KO_SEMIBOLD: &[Face] = &[("malgunbd.ttf", "Malgun Gothic", "Bold")];
    pub const ZH_HANS: &[Face] = &[
        ("msyh.ttc", "Microsoft YaHei UI", "Regular"),
        ("msyh.ttc", "Microsoft YaHei", "Regular"),
    ];
    pub const ZH_HANS_SEMIBOLD: &[Face] = &[
        ("msyhbd.ttc", "Microsoft YaHei UI", "Bold"),
        ("msyhbd.ttc", "Microsoft YaHei", "Bold"),
    ];
    pub const ZH_HANT: &[Face] = &[
        ("msjh.ttc", "Microsoft JhengHei UI", "Regular"),
        ("msjh.ttc", "Microsoft JhengHei", "Regular"),
    ];
    pub const ZH_HANT_SEMIBOLD: &[Face] = &[
        ("msjhbd.ttc", "Microsoft JhengHei UI", "Bold"),
        ("msjhbd.ttc", "Microsoft JhengHei", "Bold"),
    ];
    pub const EMOJI: &[Face] = &[
        ("seguiemj.ttf", "Segoe UI Emoji", "Regular"),
        ("seguisym.ttf", "Segoe UI Symbol", "Regular"),
    ];
    pub const INSTALL: [&str; 2] = [
        "Segoe UI (Windows' own font).",
        "the language's supplemental fonts (Settings > Apps > Optional features).",
    ];
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
type Face = &'static str;

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
mod faces {
    use super::Face;
    pub const SANS: &[Face] = &["HelveticaNeue", "ArialMT"];
    pub const SANS_SEMIBOLD: &[Face] = &["HelveticaNeue-Medium", "Arial-BoldMT"];
    pub const JA: &[Face] = &["HiraginoSans-W3"];
    pub const JA_SEMIBOLD: &[Face] = &["HiraginoSans-W6"];
    pub const KO: &[Face] = &["AppleSDGothicNeo-Regular"];
    pub const KO_SEMIBOLD: &[Face] = &["AppleSDGothicNeo-SemiBold"];
    pub const ZH_HANS: &[Face] = &["PingFangSC-Regular", "STHeitiSC-Light"];
    pub const ZH_HANS_SEMIBOLD: &[Face] = &["PingFangSC-Semibold", "STHeitiSC-Medium"];
    pub const ZH_HANT: &[Face] = &["PingFangTC-Regular", "STHeitiTC-Light"];
    pub const ZH_HANT_SEMIBOLD: &[Face] = &["PingFangTC-Semibold", "STHeitiTC-Medium"];
    pub const EMOJI: &[Face] = &["NotoEmoji-Regular", "AppleSymbols"];
    pub const INSTALL: [&str; 2] = [
        "the system fonts in Font Book.",
        "the language's fonts in Font Book.",
    ];
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
fn load(&name: &Face) -> Option<FontData> {
    let font = named(name)?;
    // Without Extension A's rare Han and everything past U+FFFF, which would only take longer.
    let units = || (0x20..0x3400).chain(0x4E00..0xA000).chain(0xF900..0xFFF0);
    has_outlines(&font)
        .then(|| load_file(&font, name))
        .flatten()
        .or_else(|| load_outlines(&font, units().collect()))
}

/// The faces for `lang` with only the letters of its own texts, when the whole ones would come
/// from [`load_outlines`]: about a thousand characters instead of 22,000, so they are there for
/// the first frame.
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
pub fn first_letters(lang: Lang) -> Option<SystemFonts> {
    let fallback = fallback(lang)?;
    let font = fallback.regular.iter().find_map(|name| named(name))?;
    if has_outlines(&font) {
        return None;
    }
    let units: std::collections::BTreeSet<u16> = lang
        .texts()
        .chain([lang.name()])
        .flat_map(str::encode_utf16)
        .filter(|unit| *unit >= 0x20)
        .collect();
    let units: Vec<u16> = units.into_iter().collect();
    let semibold = fallback.semibold.iter().find_map(|name| named(name));
    Some(SystemFonts {
        ahead: fallback.ahead,
        semibold: semibold.and_then(|font| load_outlines(&font, units.clone())),
        regular: load_outlines(&font, units),
        emoji: None,
    })
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
fn named(name: &str) -> Option<core_text::font::CTFont> {
    // CoreText answers an unknown name with some other font.
    core_text::font::new_from_name(name, 14.0)
        .ok()
        .filter(|font| font.postscript_name() == name)
}

/// Whether `font` has outlines egui reads. iOS 18's PingFang has only Apple's `hvgl` ones: its
/// 60 MB file is of no use.
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
fn has_outlines(font: &core_text::font::CTFont) -> bool {
    [*b"glyf", *b"CFF ", *b"CFF2"]
        .into_iter()
        .any(|tag| font.has_table(u32::from_be_bytes(tag)))
}

/// The face called `name` in `font`'s own file.
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
fn load_file(font: &core_text::font::CTFont, name: &str) -> Option<FontData> {
    use skrifa::{MetadataProvider, string::StringId};
    let bytes = std::fs::read(font.url()?.to_path()?).ok()?;
    let index = skrifa::raw::FileRef::new(&bytes)
        .ok()?
        .fonts()
        .position(|face| {
            face.is_ok_and(|face| {
                face.localized_strings(StringId::POSTSCRIPT_NAME)
                    .any(|s| s.to_string() == name)
            })
        })?;
    face_data(bytes, index.try_into().ok()?)
}

/// `font` rebuilt from the outlines CoreText draws, for a file egui cannot read. `units` are the
/// characters it gets, in ascending order; surrogates are skipped.
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
fn load_outlines(font: &core_text::font::CTFont, units: Vec<u16>) -> Option<FontData> {
    use crate::outline_font::{Outline, OutlineFont};
    use core_graphics::{
        geometry::{CG_AFFINE_TRANSFORM_IDENTITY, CGSize},
        path::CGPathElementType,
    };
    // At this size a point is one font unit.
    let em = font.units_per_em();
    let font = font.clone_with_font_size(f64::from(em));
    let mut built = OutlineFont::new(
        u16::try_from(em).ok()?,
        font.ascent().round() as i16,
        -font.descent().round() as i16,
        font.leading().round() as i16,
    );
    let count = isize::try_from(units.len()).ok()?;
    let mut glyphs = vec![0u16; units.len()];
    let mut advances = vec![CGSize::new(0.0, 0.0); units.len()];
    // SAFETY: each array holds `count` items. The first call answers false when some characters
    // have no glyph and leaves 0 for those.
    unsafe {
        font.get_glyphs_for_characters(units.as_ptr(), glyphs.as_mut_ptr(), count);
        font.get_advances_for_glyphs(
            core_text::font_descriptor::kCTFontOrientationHorizontal,
            glyphs.as_ptr(),
            advances.as_mut_ptr(),
            count,
        );
    }
    for ((unit, glyph), advance) in units.into_iter().zip(glyphs).zip(advances) {
        let Some(c) = char::from_u32(unit.into()).filter(|_| glyph != 0) else {
            continue;
        };
        let outline = std::cell::RefCell::new(Outline::default());
        // A space has no path.
        if let Ok(path) = font.create_path_for_glyph(glyph, &CG_AFFINE_TRANSFORM_IDENTITY) {
            path.apply(&|element| {
                let p = |i: usize| (element.points()[i].x, element.points()[i].y);
                let mut outline = outline.borrow_mut();
                match element.element_type {
                    CGPathElementType::MoveToPoint => outline.move_to(p(0)),
                    CGPathElementType::AddLineToPoint => outline.line_to(p(0)),
                    CGPathElementType::AddQuadCurveToPoint => outline.quad_to(p(0), p(1)),
                    CGPathElementType::AddCurveToPoint => outline.cubic_to(p(0), p(1), p(2)),
                    CGPathElementType::CloseSubpath => {}
                }
            });
        }
        built.add(c, advance.width.round() as u16, outline.into_inner());
    }
    face_data(built.build()?, 0)
}

/// Noto ships in most distributions (fonts-noto-core, fonts-noto-cjk); DejaVu is the older default.
#[cfg(target_os = "linux")]
mod faces {
    use super::Face;
    pub const SANS: &[Face] = &[
        ("Noto Sans:style=Regular", "Noto Sans"),
        ("DejaVu Sans:style=Book", "DejaVu Sans"),
    ];
    pub const SANS_SEMIBOLD: &[Face] = &[
        ("Noto Sans:style=SemiBold", "Noto Sans"),
        ("DejaVu Sans:style=Bold", "DejaVu Sans"),
    ];
    pub const JA: &[Face] = &[
        ("Noto Sans CJK JP:style=Regular", "Noto Sans CJK JP"),
        ("Source Han Sans JP:style=Regular", "Source Han Sans JP"),
    ];
    pub const JA_SEMIBOLD: &[Face] = &[
        ("Noto Sans CJK JP:style=Bold", "Noto Sans CJK JP"),
        ("Source Han Sans JP:style=Bold", "Source Han Sans JP"),
    ];
    pub const KO: &[Face] = &[
        ("Noto Sans CJK KR:style=Regular", "Noto Sans CJK KR"),
        ("Source Han Sans KR:style=Regular", "Source Han Sans KR"),
    ];
    pub const KO_SEMIBOLD: &[Face] = &[
        ("Noto Sans CJK KR:style=Bold", "Noto Sans CJK KR"),
        ("Source Han Sans KR:style=Bold", "Source Han Sans KR"),
    ];
    pub const ZH_HANS: &[Face] = &[
        ("Noto Sans CJK SC:style=Regular", "Noto Sans CJK SC"),
        ("Source Han Sans SC:style=Regular", "Source Han Sans SC"),
    ];
    pub const ZH_HANS_SEMIBOLD: &[Face] = &[
        ("Noto Sans CJK SC:style=Bold", "Noto Sans CJK SC"),
        ("Source Han Sans SC:style=Bold", "Source Han Sans SC"),
    ];
    pub const ZH_HANT: &[Face] = &[
        ("Noto Sans CJK TC:style=Regular", "Noto Sans CJK TC"),
        ("Source Han Sans TC:style=Regular", "Source Han Sans TC"),
    ];
    pub const ZH_HANT_SEMIBOLD: &[Face] = &[
        ("Noto Sans CJK TC:style=Bold", "Noto Sans CJK TC"),
        ("Source Han Sans TC:style=Bold", "Source Han Sans TC"),
    ];
    pub const EMOJI: &[Face] = &[
        ("Noto Emoji:style=Regular", "Noto Emoji"),
        ("Symbola:style=Regular", "Symbola"),
    ];
    pub const INSTALL: [&str; 2] = [
        "Noto Sans or DejaVu Sans (fonts-noto-core, fonts-dejavu-core).",
        "Noto Sans CJK (fonts-noto-cjk, noto-fonts-cjk, google-noto-sans-cjk-fonts).",
    ];
}

#[cfg(windows)]
fn load(&(file, family, style): &Face) -> Option<FontData> {
    use skrifa::MetadataProvider;
    use skrifa::string::StringId;
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let bytes = std::fs::read(std::path::Path::new(&windows).join("Fonts").join(file)).ok()?;
    let name = |font: &skrifa::FontRef, id| {
        font.localized_strings(id)
            .english_or_first()
            .map(|s| s.to_string())
    };
    let index = skrifa::raw::FileRef::new(&bytes)
        .ok()?
        .fonts()
        .position(|font| {
            font.is_ok_and(|font| {
                name(&font, StringId::FAMILY_NAME).as_deref() == Some(family)
                    && name(&font, StringId::SUBFAMILY_NAME).as_deref() == Some(style)
            })
        })?;
    face_data(bytes, u32::try_from(index).ok()?)
}

#[cfg(target_os = "linux")]
fn load(&(pattern, family): &Face) -> Option<FontData> {
    let out = fc_match(pattern)?;
    let mut lines = out.lines();
    let (file, index, families) = (lines.next()?, lines.next()?, lines.next()?);
    if !families.split(',').any(|f| f == family) {
        return None;
    }
    face_data(std::fs::read(file).ok()?, index.parse().ok()?)
}

/// fc-match's answer for `pattern`, or None when it fails or takes over two seconds (a cold
/// font cache on a slow disk): the language then shows without its face rather than waiting.
#[cfg(target_os = "linux")]
fn fc_match(pattern: &str) -> Option<String> {
    use std::io::Read;
    let mut child =
        nightjar_desktop_media::amd_decode::for_child(&mut std::process::Command::new("fc-match"))
            .args(["--format=%{file}\n%{index}\n%{family}\n", pattern])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;
    let deadline = Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10))
            }
            Ok(None) => {
                eprintln!("nightjar: fc-match did not answer for {pattern:?} within 2 s");
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            _ => return None,
        }
    }
    let mut out = String::new();
    child.stdout.take()?.read_to_string(&mut out).ok()?;
    Some(out)
}

/// `bytes` as egui's font, or None when egui could not parse face `index` (it panics on one).
/// fontconfig gives a variable font's named instance in the upper 16 bits of the index,
/// `(instance + 1) << 16 | face`: the instance becomes the face's axis coordinates.
fn face_data(bytes: Vec<u8>, index: u32) -> Option<FontData> {
    use skrifa::MetadataProvider;
    let (face, instance) = (index & 0xFFFF, index >> 16);
    let font = skrifa::FontRef::from_index(&bytes, face).ok()?;
    let coords = instance
        .checked_sub(1)
        .and_then(|i| font.named_instances().get(usize::try_from(i).ok()?))
        .map(|named| {
            egui::epaint::text::VariationCoords::new(
                font.axes()
                    .iter()
                    .map(|axis| axis.tag())
                    .zip(named.user_coords()),
            )
        });
    let mut data = FontData::from_owned(bytes);
    data.index = face;
    if let Some(coords) = coords {
        data.tweak.coords = coords;
    }
    Some(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_desktop_ui::theme::{
        FIGTREE, FIGTREE_BOLD, FIGTREE_SEMIBOLD, LOADED, LOADING, apply, definitions, fonts_for,
        fonts_key, regular, semibold, text,
    };

    /// Whether the face at `index` in `bytes` maps `c` to a glyph.
    fn covers(bytes: &[u8], index: u32, c: char) -> bool {
        use skrifa::MetadataProvider;
        skrifa::FontRef::from_index(bytes, index).is_ok_and(|font| font.charmap().map(c).is_some())
    }

    fn figtree_covers(c: char) -> bool {
        covers(FIGTREE, 0, c) && covers(FIGTREE_SEMIBOLD, 0, c) && covers(FIGTREE_BOLD, 0, c)
    }

    /// Scripts written with spaces between words, where one word may not mix two faces.
    fn alphabetic_script(c: char) -> bool {
        matches!(u32::from(c), 0x0041..=0x024F | 0x0370..=0x052F | 0x1E00..=0x1EFF)
    }

    #[test]
    fn a_language_drawn_with_figtree_first_has_no_letter_figtree_lacks() {
        for lang in Lang::all() {
            let ahead = fallback(lang).is_some_and(|f| f.ahead);
            let lacking: std::collections::BTreeSet<char> = lang
                .texts()
                .flat_map(str::chars)
                .filter(|c| alphabetic_script(*c) && !figtree_covers(*c))
                .collect();
            if ahead {
                assert!(
                    !lacking.is_empty(),
                    "{lang:?} puts a system face ahead of Figtree without needing one"
                );
            } else {
                assert!(
                    lacking.is_empty(),
                    "{lang:?} needs a system face ahead of Figtree for {lacking:?}"
                );
            }
        }
    }

    #[test]
    fn every_text_of_every_language_has_its_glyphs() {
        crate::startup::register_hooks();
        let mut checked = 0;
        for lang in Lang::all() {
            let system = system_fonts(lang);
            if fallback(lang).is_some() && system.regular.is_none() {
                eprintln!("skipped {lang:?}: its system font is not installed here");
                continue;
            }
            if let Some(face) = system.regular.as_ref().filter(|_| system.ahead) {
                let bytes = (*face.font).as_ref();
                let lacking: std::collections::BTreeSet<char> = lang
                    .texts()
                    .flat_map(str::chars)
                    .filter(|c| c.is_alphabetic() && !covers(bytes, face.index, *c))
                    .collect();
                assert!(
                    lacking.is_empty(),
                    "{lang:?}'s system face lacks {lacking:?}"
                );
            }
            let ctx = egui::Context::default();
            ctx.set_fonts(definitions(system));
            ctx.run_ui(egui::RawInput::default(), |_| {})
                .textures_delta
                .clear();
            for font in [regular(text::BODY), semibold(text::BODY)] {
                let missing: std::collections::BTreeSet<char> = lang
                    .texts()
                    .chain([lang.name()])
                    .flat_map(str::chars)
                    .filter(|c| !c.is_control() && !ctx.fonts_mut(|f| f.has_glyph(&font, *c)))
                    .collect();
                assert!(
                    missing.is_empty(),
                    "{lang:?} draws {missing:?} as boxes in {font:?}"
                );
            }
            checked += 1;
        }
        assert!(checked >= Lang::all().filter(|l| fallback(*l).is_none()).count());
    }

    #[test]
    fn a_missing_font_notice_is_queued_once_and_taken_once() {
        // Other tests share the statics, so reset them first and keep the words distinct.
        *MISSING_FONT_NOTICE.lock().unwrap() = None;
        MISSING_FONT_NOTICED.store(false, Ordering::Relaxed);
        note_missing_font("Testish", "fonts-testish");
        note_missing_font("Testish", "fonts-testish");
        assert_eq!(
            take_missing_font_notice().as_deref(),
            Some(
                "No font on this system draws Testish: its text may show as boxes. Install fonts-testish"
            )
        );
        assert_eq!(take_missing_font_notice(), None, "taken once");
        note_missing_font("Testish", "fonts-testish");
        assert_eq!(take_missing_font_notice(), None, "queued once a run");
    }

    #[test]
    fn a_face_egui_cannot_read_is_dropped_instead_of_panicking() {
        crate::startup::register_hooks();
        let mut bad_index = FontData::from_static(FIGTREE);
        bad_index.index = 7;
        let system = SystemFonts {
            ahead: true,
            regular: Some(FontData::from_owned(b"not a font".to_vec())),
            semibold: Some(bad_index),
            emoji: None,
        };
        let ctx = egui::Context::default();
        ctx.set_fonts(definitions(system));
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
        assert!(ctx.fonts_mut(|f| {
            f.has_glyph(&regular(text::BODY), 'A') && f.has_glyph(&semibold(text::BODY), 'A')
        }));
    }

    #[test]
    fn fontconfig_s_named_instance_index_picks_the_face_and_its_axes() {
        assert_eq!(face_data(FIGTREE.to_vec(), 0).map(|d| d.index), Some(0));
        assert_eq!(
            face_data(FIGTREE.to_vec(), 1 << 16).map(|d| d.index),
            Some(0)
        );
        assert!(face_data(FIGTREE.to_vec(), 3).is_none());
        assert!(face_data(b"wOF2 not really".to_vec(), 0).is_none());
    }

    #[test]
    fn a_language_s_faces_load_off_the_ui_thread() {
        crate::startup::register_hooks();
        let ctx = egui::Context::default();
        apply(&ctx);
        let started = Instant::now();
        fonts_for(&ctx, Lang::Ja);
        while ctx.data(|d| d.get_temp::<Lang>(fonts_key())) != Some(Lang::Ja) {
            assert!(
                started.elapsed().as_secs() < 30,
                "the Japanese fonts never loaded"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
            fonts_for(&ctx, Lang::Ja);
        }
        let started = Instant::now();
        fonts_for(&ctx, Lang::En);
        while ctx.data(|d| d.get_temp::<Lang>(fonts_key())) != Some(Lang::En) {
            assert!(
                started.elapsed().as_secs() < 30,
                "the English emoji fallback never loaded"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
            fonts_for(&ctx, Lang::En);
        }
        assert!(!LOADED.lock().unwrap().iter().any(|e| e.0 == Lang::Ja));
        assert!(!LOADING.lock().unwrap().contains(&Lang::Ja));
        assert!(!LOADING.lock().unwrap().contains(&Lang::En));
    }

    fn sfnt_with_tables(tags: &[[u8; 4]]) -> FontData {
        let mut sorted = tags.to_vec();
        sorted.sort();
        let header_len = 12 + sorted.len() * 16;
        let payload_offset = header_len;
        let mut bytes = Vec::with_capacity(payload_offset + sorted.len() * 4);
        bytes.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        bytes.extend_from_slice(&(sorted.len() as u16).to_be_bytes());
        bytes.extend_from_slice(&[0; 6]);
        for (idx, tag) in sorted.iter().enumerate() {
            let offset = (payload_offset + idx * 4) as u32;
            bytes.extend_from_slice(tag);
            bytes.extend_from_slice(&0u32.to_be_bytes());
            bytes.extend_from_slice(&offset.to_be_bytes());
            bytes.extend_from_slice(&4u32.to_be_bytes());
        }
        bytes.resize(payload_offset + sorted.len() * 4, 0);
        FontData::from_owned(bytes)
    }

    #[test]
    fn outline_face_validation_rejects_bitmap_only_faces_and_accepts_outlines() {
        crate::startup::register_hooks();
        assert!(is_usable_outline_face(&FontData::from_static(FIGTREE)));
        for bitmap_tag in [b"sbix", b"CBDT"] {
            let bitmap = sfnt_with_tables(&[*bitmap_tag]);
            assert!(is_usable_face(&bitmap), "SFNT header parses cleanly");
            assert!(
                !is_usable_outline_face(&bitmap),
                "bitmap-only table {bitmap_tag:?} must be rejected"
            );
            let defs = definitions(SystemFonts {
                emoji: Some(bitmap),
                ..SystemFonts::default()
            });
            assert!(!defs.font_data.contains_key("system-emoji"));
        }
        for outline_tag in [b"glyf", b"CFF ", b"CFF2"] {
            let outline = sfnt_with_tables(&[*outline_tag]);
            assert!(
                is_usable_outline_face(&outline),
                "outline table {outline_tag:?} must be accepted"
            );
        }
    }

    #[test]
    fn emoji_fallback_loads_for_english_and_draws_brain_emoji() {
        crate::startup::register_hooks();
        let ctx = egui::Context::default();
        apply(&ctx);
        let started = Instant::now();
        fonts_for(&ctx, Lang::En);
        while ctx.data(|d| d.get_temp::<Lang>(fonts_key())) != Some(Lang::En) {
            assert!(
                started.elapsed().as_secs() < 30,
                "English emoji load timed out"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
            fonts_for(&ctx, Lang::En);
        }
        // Calling again stays cached and does not reload or panic.
        fonts_for(&ctx, Lang::En);
        assert_eq!(
            ctx.data(|d| d.get_temp::<Lang>(fonts_key())),
            Some(Lang::En)
        );
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
        if let Some(emoji) = load_emoji() {
            assert!(is_usable_outline_face(&emoji));
            if covers((*emoji.font).as_ref(), emoji.index, '🧠') {
                assert!(ctx.fonts_mut(|f| {
                    f.has_glyph(&regular(text::BODY), '🧠')
                        && f.has_glyph(&semibold(text::BODY), '🧠')
                }));
            }
        }
    }

    #[test]
    fn linux_portal_reduced_motion_value_maps_one_only() {
        assert!(!portal_reduces_motion(0));
        assert!(portal_reduces_motion(1));
        assert!(!portal_reduces_motion(2));
    }
}
