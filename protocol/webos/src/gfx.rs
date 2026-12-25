//! The window: an OpenGL ES 2 surface from LG's SDL, egui painted with egui_glow. The TV's
//! hardware video plane sits under the window, so a stream shows through wherever the window is
//! cleared to transparent.

use std::ffi::{CString, c_int};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use egui::{FontData, Pos2, Rect, Vec2, ViewportId, ViewportInfo};
use nightjar_desktop_config::strings::{Lang, translate};
use nightjar_desktop_ui::theme::{self, SystemFonts};

use crate::sdl::{self, GlContext, Sdl, Window};

/// The window's own scale: 1 for the TV's 1920×1080 interface plane. The interface's zoom
/// (its Interface size) multiplies it, as on the desktop.
const CANVAS_HEIGHT: f32 = 1080.0;

/// What [`Gfx::frame`] reports back to the main loop.
pub struct FrameOutcome {
    /// Focused text field and its rect, for the TV's on-screen keyboard.
    pub text_field: Option<(egui::Id, Rect)>,
    /// Delay until egui needs another repaint (`Duration::MAX` when idle).
    pub repaint_delay: Duration,
}

pub struct Gfx {
    window: *mut Window,
    context: *mut GlContext,
    painter: egui_glow::Painter,
    max_texture_side: usize,
    pub egui: egui::Context,
    start: Instant,
    last_swap_interval: c_int,
}

impl Gfx {
    pub fn new(sdl: &Sdl) -> Result<Self, String> {
        // SAFETY: SDL calls on the main thread with valid arguments; returned handles are checked.
        unsafe {
            (sdl.gl_set_attribute)(sdl::GL_CONTEXT_PROFILE_MASK, sdl::GL_CONTEXT_PROFILE_ES);
            (sdl.gl_set_attribute)(sdl::GL_CONTEXT_MAJOR_VERSION, 2);
            (sdl.gl_set_attribute)(sdl::GL_CONTEXT_MINOR_VERSION, 0);
            (sdl.gl_set_attribute)(sdl::GL_RED_SIZE, 8);
            (sdl.gl_set_attribute)(sdl::GL_GREEN_SIZE, 8);
            (sdl.gl_set_attribute)(sdl::GL_BLUE_SIZE, 8);
            (sdl.gl_set_attribute)(sdl::GL_ALPHA_SIZE, 8);
            (sdl.gl_set_attribute)(sdl::GL_DOUBLEBUFFER, 1);
            let title = CString::new("Nightjar").unwrap_or_default();
            let window = (sdl.create_window)(
                title.as_ptr(),
                0,
                0,
                1920,
                1080,
                sdl::WINDOW_OPENGL | sdl::WINDOW_SHOWN | sdl::WINDOW_FULLSCREEN_DESKTOP,
            );
            if window.is_null() {
                return Err(format!("The window could not be created: {}", sdl.error()));
            }
            let context = (sdl.gl_create_context)(window);
            if context.is_null() {
                let e = sdl.error();
                (sdl.destroy_window)(window);
                return Err(format!("OpenGL ES could not start: {e}"));
            }
            (sdl.gl_make_current)(window, context);
            (sdl.gl_set_swap_interval)(1);
            let get = sdl.gl_get_proc_address;
            let gl = glow::Context::from_loader_function(|name| {
                let name = CString::new(name).unwrap_or_default();
                get(name.as_ptr()).cast_const()
            });
            let gl = Arc::new(gl);
            let painter = match egui_glow::Painter::new(gl, "", None, false) {
                Ok(painter) => painter,
                Err(e) => {
                    (sdl.gl_delete_context)(context);
                    (sdl.destroy_window)(window);
                    return Err(format!("The interface could not start: {e}"));
                }
            };
            let max_texture_side = painter.max_texture_side().clamp(1024, 4096);
            let egui = egui::Context::default();
            theme::apply(&egui);
            egui.set_request_repaint_callback(|_| sdl::wake());
            Ok(Self {
                window,
                context,
                painter,
                max_texture_side,
                egui,
                start: Instant::now(),
                last_swap_interval: 1,
            })
        }
    }

    fn drawable_size(&self, sdl: &Sdl) -> (u32, u32) {
        let (mut w, mut h): (c_int, c_int) = (0, 0);
        // SAFETY: a live window and two writable ints.
        unsafe { (sdl.gl_get_drawable_size)(self.window, &mut w, &mut h) };
        (w.max(1) as u32, h.max(1) as u32)
    }

    /// The size the pointer's positions are measured against: the drawable's pixels, which the
    /// interface already maps the pointer by (its clicks land), and which the window's own size
    /// (`SDL_GetWindowSize`) need not equal.
    pub fn pointer_area(&self, sdl: &Sdl) -> (i32, i32) {
        let (w, h) = self.drawable_size(sdl);
        (w as i32, h as i32)
    }

    /// Draws one frame with `events` as its input. `transparent` clears the window so the video
    /// plane shows through. Returns the focused text field (if any) and egui's next repaint delay.
    pub fn frame(
        &mut self,
        sdl: &Sdl,
        transparent: bool,
        events: Vec<egui::Event>,
        mut draw: impl FnMut(&mut egui::Ui),
    ) -> FrameOutcome {
        let (w, h) = self.drawable_size(sdl);
        let native = h as f32 / CANVAS_HEIGHT;
        let ppp = native * self.egui.zoom_factor();
        let mut raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(w as f32 / ppp, h as f32 / ppp),
            )),
            time: Some(self.start.elapsed().as_secs_f64()),
            focused: true,
            events,
            max_texture_side: Some(self.max_texture_side),
            ..Default::default()
        };
        raw.viewports.insert(
            ViewportId::ROOT,
            ViewportInfo {
                native_pixels_per_point: Some(native),
                monitor_size: Some(Vec2::new(w as f32 / native, h as f32 / native)),
                focused: Some(true),
                ..Default::default()
            },
        );
        let focused_before = self.egui.memory(|m| m.focused());
        let mut output = self.egui.run_ui(raw, |ui| draw(ui));
        let focused_after = self.egui.memory(|m| m.focused());
        let mut repaint_delay = output
            .viewport_output
            .get(&ViewportId::ROOT)
            .map_or(Duration::MAX, |v| v.repaint_delay);
        if focused_before != focused_after {
            // egui::Focus::end_pass updates focus after widgets paint without scheduling a repaint;
            // draw immediately so the focus ring moves on the new widget instead of staying stale.
            repaint_delay = Duration::ZERO;
        }
        let primitives = self
            .egui
            .tessellate(std::mem::take(&mut output.shapes), output.pixels_per_point);
        let clear = if transparent {
            [0.0, 0.0, 0.0, 0.0]
        } else {
            let bg = *theme::NIGHT;
            [
                f32::from(bg.r()) / 255.0,
                f32::from(bg.g()) / 255.0,
                f32::from(bg.b()) / 255.0,
                1.0,
            ]
        };
        self.painter.clear([w, h], clear);
        self.painter.paint_and_update_textures(
            [w, h],
            output.pixels_per_point,
            &primitives,
            &mut output.textures_delta,
        );
        // Disable 60 Hz UI VSync while streaming (transparent overlay plane) so HUD/toast
        // repaints never block the main/input thread for up to 16.7 ms on 120 Hz OLED TVs.
        let swap_interval: c_int = if transparent { 0 } else { 1 };
        // SAFETY: the window owns the current context.
        unsafe {
            if swap_interval != self.last_swap_interval {
                (sdl.gl_set_swap_interval)(swap_interval);
                self.last_swap_interval = swap_interval;
            }
            (sdl.gl_swap_window)(self.window);
        }
        // A focused text field reports where its text goes (egui's IME output).
        let text_field = output
            .platform_output
            .ime
            .and_then(|ime| self.egui.memory(|m| m.focused()).map(|id| (id, ime.rect)));
        FrameOutcome {
            text_field,
            repaint_delay,
        }
    }

    pub fn destroy(&mut self, sdl: &Sdl) {
        self.painter.destroy();
        // SAFETY: handles created in `new`, released once at exit.
        unsafe {
            (sdl.gl_delete_context)(self.context);
            (sdl.destroy_window)(self.window);
        }
    }
}

pub(crate) fn webos_system_fonts(lang: Lang) -> SystemFonts {
    static FONT_FILES: OnceLock<Vec<PathBuf>> = OnceLock::new();
    let files = FONT_FILES.get_or_init(|| scan_font_dirs(&[Path::new("/usr/share/fonts")]));
    select_system_fonts(files, lang)
}

/// Whether the interface can be read in `lang` with this TV's fonts. Reads them, so call it on a
/// worker; they stay the same while Nightjar runs, so each language is asked once.
pub(crate) fn tv_can_draw(lang: Lang) -> bool {
    static ASKED: Mutex<Vec<(Lang, bool)>> = Mutex::new(Vec::new());
    let mut asked = ASKED.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((_, can)) = asked.iter().find(|(asked, _)| *asked == lang) {
        return *can;
    }
    let can = can_draw(lang, webos_system_fonts(lang));
    asked.push((lang, can));
    can
}

/// Whether Nightjar's fonts with `system` have the letters of `lang`: of its name and of words
/// on the way to the language setting, in both weights.
pub(crate) fn can_draw(lang: Lang, system: SystemFonts) -> bool {
    if !theme::needs_fallback(lang) {
        return true;
    }
    let mut fonts = egui::epaint::Fonts::new(
        egui::epaint::TextOptions::default(),
        theme::definitions(system),
    );
    let mut fonts = fonts.with_pixels_per_point(1.0);
    let words = ["Settings", "Language", "System default", "Cancel"];
    [theme::regular(16.0), theme::semibold(16.0)]
        .iter()
        .all(|font| {
            fonts.has_glyphs(font, lang.name())
                && words
                    .iter()
                    .all(|word| fonts.has_glyphs(font, translate(lang, word)))
        })
}

fn scan_font_dirs(roots: &[&Path]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for root in roots {
        collect_fonts(root, 0, &mut out);
    }
    out.sort();
    out
}

fn collect_fonts(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_fonts(&path, depth + 1, out);
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str())
            && matches!(ext.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc")
        {
            out.push(path);
        }
    }
}

pub(crate) fn select_system_fonts(files: &[PathBuf], lang: Lang) -> SystemFonts {
    let Some(ahead) = theme::fallback_ahead(lang) else {
        return SystemFonts::default();
    };
    let patterns: &[&str] = match lang {
        Lang::Ja => &[
            "notosanscjkjp",
            "notosansjp",
            "notosanscjk",
            "lgsmartui",
            "droidsansjapanese",
            "droidsansfallback",
        ],
        Lang::Ko => &[
            "notosanscjkkr",
            "notosanskr",
            "notosanscjk",
            "lgsmartgothic",
            "lgsmartui",
            "nanumgothic",
            "droidsansfallback",
        ],
        Lang::ZhHans => &[
            "notosanscjksc",
            "notosanssc",
            "notosanscjk",
            "lgsmartui",
            "droidsansfallback",
        ],
        Lang::ZhHant => &[
            "notosanscjktc",
            "notosanstc",
            "notosanscjk",
            "lgsmartui",
            "droidsansfallback",
        ],
        _ => &[
            "notosans",
            "lgsmartui",
            "lg_display",
            "lgdisplay",
            "dejavusans",
            "liberationsans",
            "roboto",
            "droidsans",
        ],
    };
    let regular = pick_font(files, patterns, lang, false);
    let semibold = pick_font(files, patterns, lang, true);
    SystemFonts {
        ahead,
        regular,
        semibold,
        emoji: None,
    }
}

fn pick_font(files: &[PathBuf], patterns: &[&str], lang: Lang, bold: bool) -> Option<FontData> {
    let mut best: Option<(i32, &PathBuf)> = None;
    for path in files {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if lower.contains("italic")
            || lower.contains("oblique")
            || lower.contains("mono")
            || lower.contains("emoji")
            || lower.contains("symbol")
            || lower.contains("condensed")
        {
            continue;
        }
        let Some(pat_idx) = patterns.iter().position(|pat| lower.contains(pat)) else {
            continue;
        };
        // Avoid picking a CJK-only file for Cyrillic/Latin-extended when NotoSans-Regular exists.
        if !matches!(lang, Lang::Ja | Lang::Ko | Lang::ZhHans | Lang::ZhHant) && lower.contains("cjk") {
            continue;
        }
        let is_bold = lower.contains("semibold")
            || lower.contains("demibold")
            || lower.contains("bold")
            || lower.contains("medium");
        let is_regular = lower.contains("regular") || lower.contains("book") || !is_bold;
        let weight_bonus = if bold {
            if lower.contains("semibold") || lower.contains("demibold") {
                30
            } else if lower.contains("bold") {
                25
            } else if lower.contains("medium") {
                15
            } else {
                0
            }
        } else if lower.contains("regular") {
            30
        } else if is_regular {
            20
        } else {
            -20
        };
        let score = (patterns.len() as i32 - pat_idx as i32) * 100 + weight_bonus;
        if best.is_none_or(|(best_score, _)| score > best_score) {
            best = Some((score, path));
        }
    }
    let (_, path) = best?;
    let bytes = std::fs::read(path).ok()?;
    let lower = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let index = preferred_ttc_index(&bytes, &lower, lang);
    let mut data = FontData::from_owned(bytes);
    data.index = index;
    is_usable_outline_face(&data).then_some(data)
}

/// Standard NotoSansCJK `.ttc` collections pack JP=0, KR=1, SC=2, TC=3; fall back to face 0
/// otherwise.
fn preferred_ttc_index(bytes: &[u8], lower_name: &str, lang: Lang) -> u32 {
    let Some(count) = ttc_face_count(bytes) else {
        return 0;
    };
    if !lower_name.contains("cjk") || count < 4 {
        return 0;
    }
    match lang {
        Lang::Ja => 0,
        Lang::Ko => 1,
        Lang::ZhHans => 2,
        Lang::ZhHant => 3,
        _ => 0,
    }
}

fn ttc_face_count(bytes: &[u8]) -> Option<u32> {
    if bytes.len() < 12 || &bytes[0..4] != b"ttcf" {
        return None;
    }
    Some(u32::from_be_bytes(bytes[8..12].try_into().ok()?))
}

/// Validates that `data` is a readable TrueType/OpenType outline face (`glyf`, `CFF `, or `CFF2`),
/// rejecting corrupt files, WOFF2, out-of-range TTC indices, and bitmap-only fonts (`sbix`/`CBDT`)
/// that egui cannot rasterize.
pub(crate) fn is_usable_outline_face(data: &FontData) -> bool {
    let bytes: &[u8] = (*data.font).as_ref();
    let offset: u32 = if bytes.starts_with(b"ttcf") {
        let Some(count) = ttc_face_count(bytes) else {
            return false;
        };
        if data.index >= count {
            return false;
        }
        let Some(table_off_u32) = data.index.checked_mul(4).and_then(|o| o.checked_add(12)) else {
            return false;
        };
        let Some(table_end_u32) = table_off_u32.checked_add(4) else {
            return false;
        };
        let (Ok(table_off), Ok(table_end)) = (usize::try_from(table_off_u32), usize::try_from(table_end_u32)) else {
            return false;
        };
        let Some(slice) = bytes.get(table_off..table_end) else {
            return false;
        };
        u32::from_be_bytes(slice.try_into().unwrap_or([0; 4]))
    } else if data.index == 0 {
        0
    } else {
        return false;
    };
    let Some(dir_start_u32) = offset.checked_add(12) else {
        return false;
    };
    let (Ok(header_start), Ok(dir_start)) = (usize::try_from(offset), usize::try_from(dir_start_u32)) else {
        return false;
    };
    let Some(header) = bytes.get(header_start..dir_start) else {
        return false;
    };
    let sfnt = &header[0..4];
    if sfnt != b"\x00\x01\x00\x00" && sfnt != b"OTTO" && sfnt != b"true" {
        return false;
    }
    let num_tables = u16::from_be_bytes([header[4], header[5]]);
    let Some(dir_len) = u32::from(num_tables).checked_mul(16) else {
        return false;
    };
    let Some(dir_end) = dir_start_u32
        .checked_add(dir_len)
        .and_then(|end| usize::try_from(end).ok())
    else {
        return false;
    };
    let Some(dir) = bytes.get(dir_start..dir_end) else {
        return false;
    };
    dir.as_chunks::<16>()
        .0
        .iter()
        .any(|rec| matches!(&rec[0..4], b"glyf" | b"CFF " | b"CFF2"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Mali-470's compiler rejects an `#if` on a name it doesn't define (nightjar#466), so the
    /// interface's shaders may only ask for the names egui_glow always writes above them.
    #[test]
    fn the_shaders_only_test_names_that_are_always_defined() {
        for source in [
            include_str!("../../vendor/egui_glow/src/shader/vertex.glsl"),
            include_str!("../../vendor/egui_glow/src/shader/fragment.glsl"),
        ] {
            for line in source.lines().map(str::trim) {
                if line.starts_with("#if ") || line.starts_with("#elif ") {
                    assert!(
                        matches!(line, "#if NEW_SHADER_INTERFACE" | "#if DITHERING"),
                        "{line}"
                    );
                }
            }
        }
    }

    fn sfnt_with_tables(tags: &[[u8; 4]]) -> Vec<u8> {
        let header_len = 12 + tags.len() * 16;
        let mut bytes = Vec::with_capacity(header_len + tags.len() * 4);
        bytes.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        bytes.extend_from_slice(&(tags.len() as u16).to_be_bytes());
        bytes.extend_from_slice(&[0u8; 6]);
        for (i, tag) in tags.iter().enumerate() {
            bytes.extend_from_slice(tag);
            bytes.extend_from_slice(&0u32.to_be_bytes());
            bytes.extend_from_slice(&((header_len + i * 4) as u32).to_be_bytes());
            bytes.extend_from_slice(&4u32.to_be_bytes());
        }
        bytes.resize(header_len + tags.len() * 4, 0);
        bytes
    }

    /// Figtree with a character map that gives every Hangul syllable a glyph, and nothing else.
    fn font_with_hangul() -> FontData {
        let mut bytes = theme::FIGTREE.to_vec();
        while !bytes.len().is_multiple_of(4) {
            bytes.push(0);
        }
        let at = bytes.len() as u32;
        let syllables = 0xAC00_u32..=0xD7A3;
        let groups = syllables.clone().count() as u32;
        let mut cmap = Vec::new();
        // One table, for Windows' full Unicode, 12 bytes in: format 12, a group per syllable.
        for short in [0_u16, 1, 3, 10] {
            cmap.extend_from_slice(&short.to_be_bytes());
        }
        cmap.extend_from_slice(&12_u32.to_be_bytes());
        for short in [12_u16, 0] {
            cmap.extend_from_slice(&short.to_be_bytes());
        }
        for long in [16 + 12 * groups, 0, groups] {
            cmap.extend_from_slice(&long.to_be_bytes());
        }
        for syllable in syllables {
            for long in [syllable, syllable, 1] {
                cmap.extend_from_slice(&long.to_be_bytes());
            }
        }
        bytes.extend_from_slice(&cmap);
        let tables = usize::from(u16::from_be_bytes([bytes[4], bytes[5]]));
        let record = (0..tables)
            .map(|table| 12 + 16 * table)
            .find(|&record| &bytes[record..record + 4] == b"cmap")
            .expect("a character map");
        bytes[record + 8..record + 12].copy_from_slice(&at.to_be_bytes());
        bytes[record + 12..record + 16].copy_from_slice(&(cmap.len() as u32).to_be_bytes());
        FontData::from_owned(bytes)
    }

    #[test]
    fn a_language_is_drawn_only_by_a_font_with_its_letters() {
        let with = |regular, semibold| SystemFonts {
            ahead: false,
            regular,
            semibold,
            emoji: None,
        };
        let figtree = || Some(FontData::from_static(theme::FIGTREE));
        for lang in [Lang::Ja, Lang::Ko, Lang::ZhHans, Lang::ZhHant] {
            assert!(!can_draw(lang, select_system_fonts(&[], lang)), "{lang:?}");
            // The file's name matched, but it is another script's.
            assert!(!can_draw(lang, with(figtree(), None)), "{lang:?}");
        }
        assert!(can_draw(Lang::Ko, with(Some(font_with_hangul()), None)));
        assert!(!can_draw(Lang::Ja, with(Some(font_with_hangul()), None)));
        // Headings are in the other weight.
        assert!(!can_draw(
            Lang::Ko,
            with(Some(font_with_hangul()), figtree())
        ));
        assert!(can_draw(Lang::En, SystemFonts::default()));
        assert!(can_draw(Lang::De, SystemFonts::default()));
    }

    #[test]
    fn outline_validator_accepts_outlines_and_rejects_bitmap_only() {
        for tag in [b"glyf", b"CFF ", b"CFF2"] {
            let data = FontData::from_owned(sfnt_with_tables(&[*tag]));
            assert!(is_usable_outline_face(&data), "expected {tag:?} to be valid");
        }
        for bad in [b"sbix", b"CBDT"] {
            let data = FontData::from_owned(sfnt_with_tables(&[*bad]));
            assert!(!is_usable_outline_face(&data), "expected {bad:?} to be rejected");
        }
        let garbage = FontData::from_owned(b"wOF2not-sfnt".to_vec());
        assert!(!is_usable_outline_face(&garbage));
    }

    #[test]
    fn outline_validator_rejects_overflowing_ttc_and_ttf_offsets() {
        // TTC with face 0 offset near u32::MAX (would overflow offset + 12 on 32-bit ARMv7).
        for bad_offset in [u32::MAX, u32::MAX - 4, u32::MAX - 11] {
            let mut ttc = Vec::new();
            ttc.extend_from_slice(b"ttcf");
            ttc.extend_from_slice(&0x0001_0000u32.to_be_bytes());
            ttc.extend_from_slice(&1u32.to_be_bytes());
            ttc.extend_from_slice(&bad_offset.to_be_bytes());
            let data = FontData::from_owned(ttc);
            assert!(
                !is_usable_outline_face(&data),
                "overflowing TTC offset {bad_offset:#x} must return false"
            );
        }

        // TTC with huge index (would overflow 12 + index * 4 on 32-bit ARMv7).
        let mut huge_idx = Vec::new();
        huge_idx.extend_from_slice(b"ttcf");
        huge_idx.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        huge_idx.extend_from_slice(&u32::MAX.to_be_bytes());
        huge_idx.extend_from_slice(&0u32.to_be_bytes());
        let mut data = FontData::from_owned(huge_idx);
        data.index = u32::MAX - 1;
        assert!(!is_usable_outline_face(&data));

        // TTC whose header fits before u32::MAX but whose table directory (num_tables * 16) overflows.
        let mut ttc_dir_overflow = Vec::new();
        ttc_dir_overflow.extend_from_slice(b"ttcf");
        ttc_dir_overflow.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        ttc_dir_overflow.extend_from_slice(&1u32.to_be_bytes());
        ttc_dir_overflow.extend_from_slice(&(u32::MAX - 16).to_be_bytes());
        let data = FontData::from_owned(ttc_dir_overflow);
        assert!(!is_usable_outline_face(&data));

        // Truncated TTF header claiming u16::MAX tables.
        let mut ttf = Vec::new();
        ttf.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        ttf.extend_from_slice(&u16::MAX.to_be_bytes());
        ttf.extend_from_slice(&[0u8; 6]);
        let data = FontData::from_owned(ttf);
        assert!(!is_usable_outline_face(&data));
    }

    #[test]
    fn font_scanner_discovers_cyrillic_and_cjk_faces() {
        let dir = std::env::temp_dir().join(format!(
            "nightjar-webos-fonts-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let sub = dir.join("noto");
        std::fs::create_dir_all(&sub).expect("create font dir");
        let valid = sfnt_with_tables(&[*b"glyf"]);
        std::fs::write(sub.join("NotoSans-Regular.ttf"), &valid).expect("write regular");
        std::fs::write(sub.join("NotoSans-SemiBold.ttf"), &valid).expect("write semibold");
        std::fs::write(sub.join("NotoSansCJKjp-Regular.otf"), &valid).expect("write jp");

        let files = scan_font_dirs(&[dir.as_path()]);
        let ru = select_system_fonts(&files, Lang::Ru);
        assert!(ru.ahead);
        assert!(ru.regular.is_some());
        assert!(ru.semibold.is_some());

        let ja = select_system_fonts(&files, Lang::Ja);
        assert!(!ja.ahead);
        assert!(ja.regular.is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
