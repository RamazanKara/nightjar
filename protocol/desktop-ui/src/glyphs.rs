//! Button names in hints follow the connected controller's layout: Xbox by default, PlayStation
//! symbols or Switch labels when such a controller is attached. Ported from Moonlight V+
//! (streaming/input/gamepadglyphs.h and SdlGamepadKeyNavigation::detectUiStyle); the label
//! tables of that port now live in nightjar-policy (`input_glyphs.rs`), shared with Android.
//!
//! Also how shortcuts are drawn (keycaps and controller buttons, [`Piece`]) and the icons of the
//! stream controls and the Help page ([`icon`]): the launcher's line set, and a few more in its hand.

use crate::pads_view::{PadBrand, PadsView};
use egui::{Color32, FontId, Pos2, Rect, Shape, Stroke, Ui, pos2, vec2};

use crate::config::{GamepadMenuCombo, GamepadQuitCombo};
pub use crate::shortcuts::Press;
use crate::shortcuts::{Action, Button, Chord, PadBinding};
use crate::strings::tr;
use crate::theme::{
    ON_SURFACE, ON_SURFACE_VARIANT, OUTLINE, SURFACE_HIGHEST, high_contrast, radius, regular,
    semibold, text,
};
use crate::ui::{Icon as Line, control_center_cards::line_icon, glass};

use nightjar_policy::input_glyphs as shared;
/// A face button by its position, as SDL names them (shared with Android in nightjar-policy).
pub use nightjar_policy::input_glyphs::Face;

/// The labels a controller carries. The labels themselves (`face`, `start`, `select`, the
/// shoulders, `chord`, `mouse_clicks`) are nightjar-policy's `input_glyphs::Style`, which Android
/// uses too, reached through `Deref`; this wrapper adds the desktop's drawing on top.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct Style(pub shared::Style);

#[allow(non_upper_case_globals)]
impl Style {
    pub const Xbox: Style = Style(shared::Style::Xbox);
    pub const PlayStation: Style = Style(shared::Style::PlayStation);
    pub const Nintendo: Style = Style(shared::Style::Nintendo);
}

impl std::fmt::Debug for Style {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::ops::Deref for Style {
    type Target = shared::Style;
    fn deref(&self) -> &shared::Style {
        &self.0
    }
}

impl From<shared::Style> for Style {
    fn from(style: shared::Style) -> Style {
        Style(style)
    }
}

impl From<Style> for shared::Style {
    fn from(style: Style) -> shared::Style {
        style.0
    }
}

impl Style {
    /// The first PlayStation or Switch controller sets the style; anything else reads as Xbox.
    pub fn of_brands(brands: impl IntoIterator<Item = PadBrand>) -> Style {
        Style(shared::Style::of_styles(brands.into_iter().map(
            |brand| match brand {
                PadBrand::PlayStation => shared::Style::PlayStation,
                PadBrand::Nintendo => shared::Style::Nintendo,
                PadBrand::Xbox => shared::Style::Xbox,
            },
        )))
    }

    /// The style of the controllers attached now.
    pub fn of(pads: &PadsView) -> Style {
        Style::of_brands(pads.pads.iter().map(|pad| pad.brand))
    }

    /// A quit combo in this controller's names. Its face buttons are positions (A is south, as
    /// `gamepad::quit_mask` reads them), so a Switch controller's south button shows as B.
    pub fn quit_combo(self, combo: GamepadQuitCombo) -> String {
        let (lb, rb) = (self.left_shoulder(), self.right_shoulder());
        let buttons = match combo {
            GamepadQuitCombo::Off => return tr("Off").to_owned(),
            GamepadQuitCombo::StartSelectLbRb => [self.start(), self.select(), lb, rb],
            GamepadQuitCombo::SelectLbRbY => [self.select(), lb, rb, self.face(Face::North)],
            GamepadQuitCombo::StartLbRbA => [self.start(), lb, rb, self.face(Face::South)],
            GamepadQuitCombo::StartLbRbB => [self.start(), lb, rb, self.face(Face::East)],
            GamepadQuitCombo::LbRbXY => [lb, rb, self.face(Face::West), self.face(Face::North)],
            GamepadQuitCombo::LbRbAB => [lb, rb, self.face(Face::South), self.face(Face::East)],
        };
        self.chord(&buttons)
    }
}

/// One piece of a drawn shortcut: a keycap, a controller button, or the small words between.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    /// A key with its name on it.
    Key(String),
    /// A round face button.
    Face(&'static str),
    /// A pill: a shoulder, Start or Select.
    Pill(&'static str),
    DPad,
    Stick,
    /// "+" between keys held together.
    Plus,
    /// "or" between alternatives.
    Or,
    /// A quiet word before the rest ("Hold").
    Word(String),
}

/// The height of a drawn shortcut.
pub const HEIGHT: f32 = 26.0;

impl Style {
    /// The pieces that draw one controller button in this style.
    pub fn piece(self, button: Button) -> Piece {
        match button {
            Button::South => Piece::Face(self.face(Face::South)),
            Button::East => Piece::Face(self.face(Face::East)),
            Button::West => Piece::Face(self.face(Face::West)),
            Button::North => Piece::Face(self.face(Face::North)),
            Button::Start => Piece::Pill(self.start()),
            Button::Back => Piece::Pill(self.select()),
            Button::LeftShoulder => Piece::Pill(self.left_shoulder()),
            Button::RightShoulder => Piece::Pill(self.right_shoulder()),
            Button::DPad => Piece::DPad,
            Button::LeftStick => Piece::Stick,
        }
    }

    /// A press's pieces: the buttons with "+" between those held together and "or" between
    /// alternatives. `quit` is the quit combo the settings chose.
    pub fn press(self, press: Press, quit: GamepadQuitCombo) -> Vec<Piece> {
        let together = |buttons: &[Button]| -> Vec<Piece> {
            let mut pieces = Vec::new();
            for (n, button) in buttons.iter().enumerate() {
                if n > 0 {
                    pieces.push(Piece::Plus);
                }
                pieces.push(self.piece(*button));
            }
            pieces
        };
        match press {
            Press::Any(buttons) => {
                let mut pieces = Vec::new();
                for (n, button) in buttons.iter().enumerate() {
                    if n > 0 {
                        pieces.push(Piece::Or);
                    }
                    pieces.push(self.piece(*button));
                }
                pieces
            }
            Press::Together(buttons) => together(buttons),
            Press::Hold(button) => vec![Piece::Word(tr("Hold").to_owned()), self.piece(button)],
            Press::QuitCombo if quit == GamepadQuitCombo::Off => {
                vec![Piece::Word(tr("Off").to_owned())]
            }
            Press::QuitCombo => together(&crate::shortcuts::quit_buttons(quit)),
        }
    }

    /// A stream binding's pieces: its press and, with "Back opens the stream menu" on
    /// (`back_opens`), Select besides for the stream menu. The shortcut sheet and the Help
    /// page both list it so.
    pub fn stream_press(
        self,
        binding: &PadBinding,
        quit: GamepadQuitCombo,
        back_opens: bool,
    ) -> Vec<Piece> {
        self.stream_press_with(binding, quit, back_opens, GamepadMenuCombo::StartSelect)
    }

    /// [`Self::stream_press`] with the chosen "Buttons to show/hide the Control Center" (`menu`), which
    /// the Control Center binding shows in place of Start+Select: another combination, or Off.
    pub fn stream_press_with(
        self,
        binding: &PadBinding,
        quit: GamepadQuitCombo,
        back_opens: bool,
        menu: GamepadMenuCombo,
    ) -> Vec<Piece> {
        let controls = binding.action == Action::StreamControls;
        // No combo opens it when Unset, or when the exit shortcut took the chosen one (the exit wins).
        let off = controls && (menu == GamepadMenuCombo::Unset || menu.quit() == Some(quit));
        let mut pieces = match (controls, menu.quit()) {
            _ if off => Vec::new(),
            (true, Some(combo)) => self.press(crate::shortcuts::Press::QuitCombo, combo),
            _ => self.press(binding.press, quit),
        };
        if controls && back_opens {
            if !pieces.is_empty() {
                pieces.push(Piece::Or);
            }
            pieces.push(self.piece(Button::Back));
        }
        if pieces.is_empty() {
            pieces.push(Piece::Word(tr("Off").to_owned()));
        }
        pieces
    }

    /// A press as a screen reader says it: "Start+Select", "Hold Start", "D-pad or Left stick".
    /// The Help page's tests read the page through it.
    #[cfg(any(test, feature = "test-support"))]
    pub fn press_text(self, press: Press, quit: GamepadQuitCombo) -> String {
        spoken(&self.press(press, quit))
    }
}

/// A chord's pieces; `without_nightjar_keys` leaves out Ctrl+Alt+Shift where a heading says them once.
pub fn chord(chord: Chord, without_nightjar_keys: bool) -> Vec<Piece> {
    let caps = chord.caps();
    let skip = if without_nightjar_keys && chord.is_nightjar() {
        caps.len() - 1
    } else {
        0
    };
    let mut pieces = Vec::new();
    for cap in &caps[skip..] {
        if !pieces.is_empty() {
            pieces.push(Piece::Plus);
        }
        pieces.push(Piece::Key(Chord::keycap(cap).to_owned()));
    }
    pieces
}

/// Alternative chords, "or" between them.
pub fn chords(list: &[Chord], without_nightjar_keys: bool) -> Vec<Piece> {
    let mut pieces = Vec::new();
    for c in list {
        if !pieces.is_empty() {
            pieces.push(Piece::Or);
        }
        pieces.extend(chord(*c, without_nightjar_keys));
    }
    pieces
}

/// Pieces as words, for screen readers and tests: "Ctrl+N or F2", "Hold Start".
pub fn spoken(pieces: &[Piece]) -> String {
    let mut text = String::new();
    for piece in pieces {
        let word = match piece {
            Piece::Plus => {
                text.push('+');
                continue;
            }
            Piece::Or => tr("or"),
            Piece::Key(name) | Piece::Word(name) => name.as_str(),
            Piece::Face(name) | Piece::Pill(name) => name,
            Piece::DPad => tr("D-pad"),
            Piece::Stick => tr("Left stick"),
        };
        if !text.is_empty() && !text.ends_with('+') {
            text.push(' ');
        }
        text.push_str(word);
    }
    text
}

fn galley(ui: &Ui, text: &str, font: FontId, color: Color32) -> std::sync::Arc<egui::Galley> {
    ui.painter().layout_no_wrap(text.to_owned(), font, color)
}

/// How wide a piece is drawn, and its galley.
fn measure(ui: &Ui, piece: &Piece) -> (f32, Option<std::sync::Arc<egui::Galley>>) {
    let cap = semibold(text::CAPTION);
    match piece {
        Piece::Key(name) => {
            let g = galley(ui, name, cap, *ON_SURFACE);
            ((g.size().x + 16.0).max(HEIGHT), Some(g))
        }
        Piece::Face(name) => (HEIGHT, Some(galley(ui, name, cap, *ON_SURFACE))),
        Piece::Pill(name) => {
            let g = galley(ui, name, semibold(text::CAPTION), *ON_SURFACE);
            ((g.size().x + 18.0).max(HEIGHT + 8.0), Some(g))
        }
        Piece::DPad | Piece::Stick => (HEIGHT, None),
        Piece::Plus => {
            let g = galley(ui, "+", regular(text::CAPTION), *ON_SURFACE_VARIANT);
            (g.size().x + 8.0, Some(g))
        }
        Piece::Or => {
            let g = galley(ui, tr("or"), regular(text::CAPTION), *ON_SURFACE_VARIANT);
            (g.size().x + 16.0, Some(g))
        }
        Piece::Word(word) => {
            let g = galley(ui, word, regular(text::CAPTION), *ON_SURFACE_VARIANT);
            (g.size().x + 8.0, Some(g))
        }
    }
}

/// How wide `pieces` are drawn.
pub fn width(ui: &Ui, pieces: &[Piece]) -> f32 {
    pieces.iter().map(|p| measure(ui, p).0).sum()
}

/// Where to draw `g` so it sits in the middle of a cap centred on `at`. A text box keeps room for
/// accents above and descenders below, so ○ × □ △, capitals and digits centred by their box sit
/// high in a round or square cap: those are centred on their ink instead (across too, for one
/// glyph). Text with lowercase letters keeps its box, so a descender does not lift the word.
pub fn centred_on_ink(g: &egui::Galley, at: Pos2) -> Pos2 {
    let ink = g.mesh_bounds;
    let box_pos = at - g.size() / 2.0;
    if !ink.is_finite() || ink.height() <= 0.0 || g.text().chars().any(char::is_lowercase) {
        return box_pos;
    }
    let x = if g.text().chars().count() == 1 {
        at.x - ink.center().x
    } else {
        box_pos.x
    };
    pos2(x, at.y - ink.center().y)
}

/// Draws `pieces` left to right from `left`, centred on its height.
pub fn paint(ui: &Ui, left: Pos2, pieces: &[Piece]) {
    paint_measured(ui, left, pieces, pieces.iter().map(|p| measure(ui, p)));
}

/// Draws `pieces` as one small flat key from `left`, centred on its height, for a line of hints. Returns how
/// wide it is.
pub fn paint_hint(ui: &Ui, left: Pos2, pieces: &[Piece]) -> f32 {
    const CAP: egui::Vec2 = vec2(22.0, 20.0);
    const PAD: f32 = 7.0;
    let words = galley(ui, &spoken(pieces), semibold(text::CAPTION), *ON_SURFACE);
    let size = vec2((words.size().x + 2.0 * PAD).max(CAP.x), CAP.y);
    let cap = Rect::from_min_size(left - vec2(0.0, CAP.y / 2.0), size);
    let mut shapes = Vec::new();
    crate::ui::glass::control(
        &mut shapes,
        ui.ctx(),
        cap,
        f32::from(crate::theme::plugin_metrics::inset_u8(radius::SMALL)) - 2.0,
    );
    ui.painter().extend(shapes);
    let at = centred_on_ink(&words, cap.center());
    ui.painter().galley(at, words, *ON_SURFACE);
    size.x
}

/// The flat fill of a key or a button; high contrast draws its edge.
fn cap(ui: &Ui, rect: Rect, r: f32) {
    let mut shapes = Vec::new();
    glass::solid(&mut shapes, ui.ctx(), rect, r, *SURFACE_HIGHEST);
    if high_contrast() {
        glass::rim(&mut shapes, ui.ctx(), rect, r, 1.0, &|_| *OUTLINE);
    }
    ui.painter().extend(shapes);
}

fn paint_measured(
    ui: &Ui,
    left: Pos2,
    pieces: &[Piece],
    measured: impl IntoIterator<Item = (f32, Option<std::sync::Arc<egui::Galley>>)>,
) {
    let painter = ui.painter();
    let mut x = left.x;
    for (piece, (w, g)) in pieces.iter().zip(measured) {
        let rect = Rect::from_min_size(pos2(x, left.y - HEIGHT / 2.0), vec2(w, HEIGHT));
        let c = rect.center();
        let ink = match piece {
            Piece::Plus | Piece::Or | Piece::Word(_) => *ON_SURFACE_VARIANT,
            _ => *ON_SURFACE,
        };
        match piece {
            Piece::Key(_) => cap(
                ui,
                rect,
                f32::from(crate::theme::plugin_metrics::inset_u8(radius::SMALL)),
            ),
            Piece::Face(_) => cap(ui, rect, HEIGHT / 2.0),
            Piece::Pill(_) => cap(ui, rect.shrink2(vec2(0.0, 2.0)), HEIGHT / 2.0 - 2.0),
            Piece::DPad => {
                cap(ui, rect, HEIGHT / 2.0);
                // A plus of four arms, the way a D-pad looks from above.
                for size in [vec2(14.0, 5.0), vec2(5.0, 14.0)] {
                    painter.rect_filled(Rect::from_center_size(c, size), 1.0, ink);
                }
            }
            Piece::Stick => {
                cap(ui, rect, HEIGHT / 2.0);
                painter.circle_stroke(c, HEIGHT / 4.0, Stroke::new(1.75, ink));
            }
            Piece::Plus | Piece::Or | Piece::Word(_) => {}
        }
        if let Some(g) = g {
            painter.galley(centred_on_ink(&g, c), g, ink);
        }
        x += w;
    }
}

/// Allocates room for `pieces` where the layout puts the next widget, and draws them there.
pub fn show(ui: &mut Ui, pieces: &[Piece]) -> Rect {
    let measured: Vec<_> = pieces.iter().map(|p| measure(ui, p)).collect();
    let total_w = measured.iter().map(|(w, _)| *w).sum();
    let (rect, _) = ui.allocate_exact_size(vec2(total_w, HEIGHT), egui::Sense::hover());
    paint_measured(ui, rect.left_center(), pieces, measured);
    rect
}

/// [`show`] in a wrapped row: it may go on to the next line after an "or", so a long shortcut never
/// makes a narrow page wider.
pub fn show_wrapped(ui: &mut Ui, pieces: &[Piece]) {
    ui.spacing_mut().item_spacing.x = 0.0;
    for way in pieces.split_inclusive(|piece| matches!(piece, Piece::Or)) {
        show(ui, way);
    }
}

/// The icons of the stream controls and the Help page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Play,
    Pause,
    /// Start recording: the record mark.
    Record,
    /// Stop recording.
    Stop,
    Overlay,
    Corner,
    Screen,
    Microphone,
    Mouse,
    Touch,
    Speaker,
    Download,
    ClipboardUp,
    ClipboardDown,
    Image,
    Keyboard,
    Shortcut,
    Gauge,
    Pulse,
    Sliders,
    Help,
    Reconnect,
    Power,
    Usb,
    Terminal,
    Controller,
    Folder,
    File,
    Plus,
    More,
    Back,
    Leave,
    /// The device's own apps: its Home Screen.
    Apps,
    Magnifier,
    Camera,
    Muted,
    /// The Control Center's modules without an icon among the others.
    Quick,
    Picture,
    Clips,
    Guests,
    Split,
}

/// The launcher's icon for `icon`, for all but a few that only a stream needs.
pub(crate) fn shared_line(icon: Icon) -> Option<Line> {
    Some(match icon {
        Icon::Play => Line::Play,
        Icon::Stop => Line::Stop,
        Icon::Overlay => Line::Stats,
        Icon::Screen => Line::Monitor,
        Icon::Microphone => Line::Mic,
        Icon::Mouse => Line::Mouse,
        Icon::Touch => Line::Touch,
        Icon::Speaker => Line::Speaker,
        Icon::Download => Line::Download,
        Icon::Keyboard => Line::Keyboard,
        Icon::Sliders => Line::Sliders,
        Icon::Help => Line::Help,
        Icon::Reconnect => Line::Refresh,
        Icon::Power => Line::Power,
        Icon::Terminal => Line::Terminal,
        Icon::Controller => Line::Controller,
        Icon::Folder => Line::Folder,
        Icon::Plus => Line::Plus,
        Icon::More => Line::Dots,
        Icon::Back => Line::Back,
        Icon::Leave => Line::Exit,
        Icon::Apps => Line::Grid,
        Icon::Camera => Line::Camera,
        Icon::Muted => Line::SpeakerOff,
        Icon::Quick => Line::Bolt,
        Icon::Picture => Line::Picture,
        Icon::Clips => Line::Video,
        Icon::Guests => Line::Guests,
        Icon::Split => Line::Split,
        Icon::Pause
        | Icon::Record
        | Icon::Corner
        | Icon::ClipboardUp
        | Icon::ClipboardDown
        | Icon::Image
        | Icon::Shortcut
        | Icon::Gauge
        | Icon::Pulse
        | Icon::Usb
        | Icon::Magnifier
        | Icon::File => return None,
    })
}

/// Draws `icon` centred in `rect` in `color`.
pub fn icon(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    if let Some(shared) = shared_line(icon) {
        line_icon(painter, shared, rect, color);
        return;
    }
    // The launcher's set stands on 24 units and leaves a margin; these are drawn from their middle.
    let s = rect.width().min(rect.height()) / 24.0;
    let p = |x: f32, y: f32| rect.center() + vec2(x, y) * s;
    let stroke = Stroke::new((1.75 * s).max(1.2), color);
    let dot = |at: Pos2, r: f32| {
        painter.circle_filled(at, r * s, color);
    };
    // A line with round ends, as the launcher's.
    let line = |points: &[Pos2]| {
        for end in [points.first(), points.last()].into_iter().flatten() {
            painter.circle_filled(*end, stroke.width / 2.0, color);
        }
        painter.add(Shape::line(points.to_vec(), stroke));
    };
    let block = |x0: f32, y0: f32, x1: f32, y1: f32, r: f32| {
        painter.rect_filled(Rect::from_min_max(p(x0, y0), p(x1, y1)), r * s, color);
    };
    let frame = |x0: f32, y0: f32, x1: f32, y1: f32, r: f32| {
        painter.rect_stroke(
            Rect::from_min_max(p(x0, y0), p(x1, y1)),
            r * s,
            stroke,
            egui::StrokeKind::Middle,
        );
    };
    match icon {
        Icon::Pause => {
            block(-6.0, -7.0, -2.0, 7.0, 1.3);
            block(2.0, -7.0, 6.0, 7.0, 1.3);
        }
        Icon::Record => {
            painter.circle_stroke(p(0.0, 0.0), 8.7 * s, stroke);
            dot(p(0.0, 0.0), 4.2);
        }
        Icon::Corner => {
            frame(-9.0, -7.5, 9.0, 7.5, 2.4);
            block(-5.8, -4.4, -0.6, -0.8, 1.0);
        }
        Icon::ClipboardUp | Icon::ClipboardDown => {
            frame(-6.8, -6.4, 6.8, 8.8, 2.4);
            block(-3.4, -8.9, 3.4, -4.6, 1.3);
            let (tail, tip, wing) = if icon == Icon::ClipboardUp {
                (5.4, -1.4, 1.5)
            } else {
                (-1.4, 5.4, 2.5)
            };
            line(&[p(0.0, tail), p(0.0, tip)]);
            line(&[p(-2.9, wing), p(0.0, tip), p(2.9, wing)]);
        }
        Icon::Image => {
            frame(-9.0, -7.5, 9.0, 7.5, 2.4);
            line(&[
                p(-8.0, 5.0),
                p(-2.8, -0.2),
                p(1.6, 4.0),
                p(4.0, 1.7),
                p(8.0, 5.4),
            ]);
            dot(p(4.0, -3.0), 1.6);
        }
        Icon::Shortcut => {
            frame(-9.2, -4.4, -3.6, 4.4, 1.8);
            frame(3.6, -4.4, 9.2, 4.4, 1.8);
            line(&[p(-1.4, 0.0), p(1.4, 0.0)]);
            line(&[p(0.0, -1.4), p(0.0, 1.4)]);
        }
        Icon::Gauge => {
            let arc: Vec<Pos2> = (0..=28)
                .map(|i| {
                    let a = std::f32::consts::PI * (0.88 + 1.24 * i as f32 / 28.0);
                    p(8.6 * a.cos(), 2.6 + 8.6 * a.sin())
                })
                .collect();
            line(&arc);
            line(&[p(0.0, 2.6), p(3.9, -2.2)]);
            dot(p(0.0, 2.6), 1.5);
        }
        Icon::Pulse => line(&[
            p(-9.0, 0.0),
            p(-4.6, 0.0),
            p(-2.2, -6.4),
            p(1.8, 6.4),
            p(4.2, 0.0),
            p(9.0, 0.0),
        ]),
        Icon::Usb => {
            line(&[p(0.0, 7.0), p(0.0, -8.6)]);
            line(&[p(-2.7, -5.9), p(0.0, -8.8), p(2.7, -5.9)]);
            line(&[p(0.0, 3.8), p(-5.0, 0.8), p(-5.0, -2.0)]);
            line(&[p(0.0, 1.4), p(5.0, -1.6), p(5.0, -4.2)]);
            dot(p(0.0, 8.0), 1.9);
        }
        // A screen with a small window over it that shows more.
        Icon::Magnifier => {
            line(&[
                p(-2.6, 6.4),
                p(-9.0, 6.4),
                p(-9.0, -7.5),
                p(9.0, -7.5),
                p(9.0, -2.4),
            ]);
            frame(0.2, 0.2, 9.0, 8.6, 1.8);
            line(&[p(4.6, 2.3), p(4.6, 6.5)]);
            line(&[p(2.5, 4.4), p(6.7, 4.4)]);
        }
        Icon::File => {
            line(&[
                p(1.6, -8.8),
                p(-6.4, -8.8),
                p(-6.4, 8.8),
                p(6.4, 8.8),
                p(6.4, -4.0),
                p(1.6, -8.8),
            ]);
            line(&[p(1.6, -8.8), p(1.6, -4.0), p(6.4, -4.0)]);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_playstation_or_switch_controller_sets_the_style() {
        assert_eq!(Style::of_brands([]), Style::Xbox);
        assert_eq!(
            Style::of_brands([PadBrand::Xbox, PadBrand::Xbox]),
            Style::Xbox
        );
        assert_eq!(
            Style::of_brands([PadBrand::Xbox, PadBrand::PlayStation]),
            Style::PlayStation
        );
        assert_eq!(
            Style::of_brands([PadBrand::PlayStation]),
            Style::PlayStation
        );
        assert_eq!(
            Style::of_brands([PadBrand::Nintendo, PadBrand::PlayStation]),
            Style::Nintendo
        );
        assert_eq!(Style::of_brands([PadBrand::Nintendo]), Style::Nintendo);
    }

    #[test]
    fn labels_follow_each_layout() {
        let west = [Style::Xbox, Style::PlayStation, Style::Nintendo].map(|s| s.face(Face::West));
        assert_eq!(west, ["X", "□", "Y"]);
        let south = [Style::Xbox, Style::PlayStation, Style::Nintendo].map(|s| s.face(Face::South));
        assert_eq!(south, ["A", "×", "B"]);
        assert_eq!(Style::PlayStation.face(Face::East), "○");
        assert_eq!(Style::PlayStation.face(Face::North), "△");
        assert_eq!(
            (Style::Nintendo.start(), Style::Nintendo.select()),
            ("+", "−")
        );
    }

    #[test]
    fn quit_combos_and_mouse_clicks_name_the_buttons_where_they_are() {
        let xbox = GamepadQuitCombo::ALL.map(|combo| Style::Xbox.quit_combo(combo));
        assert_eq!(
            xbox,
            [
                "Start+Select+LB+RB",
                "Select+LB+RB+Y",
                "Start+LB+RB+A",
                "Start+LB+RB+B",
                "LB+RB+X+Y",
                "LB+RB+A+B"
            ]
        );
        assert_eq!(Style::Xbox.quit_combo(GamepadQuitCombo::Off), tr("Off"));
        assert_eq!(
            Style::Xbox.press_text(Press::QuitCombo, GamepadQuitCombo::Off),
            tr("Off")
        );
        assert_eq!(
            Style::PlayStation.quit_combo(GamepadQuitCombo::StartSelectLbRb),
            "Options+Share+L1+R1"
        );
        assert_eq!(
            Style::PlayStation.quit_combo(GamepadQuitCombo::LbRbXY),
            "L1+R1+□+△"
        );
        // The south button of a Switch controller is its B.
        assert_eq!(
            Style::Nintendo.quit_combo(GamepadQuitCombo::StartLbRbA),
            "+ + L + R + B"
        );
        assert_eq!(
            Style::Nintendo.chord(&[Style::Nintendo.start(), Style::Nintendo.select()]),
            "+ + −"
        );
        assert_eq!(Style::Xbox.mouse_clicks(false), ("A", "B"));
        assert_eq!(Style::Xbox.mouse_clicks(true), ("B", "A"));
        assert_eq!(Style::PlayStation.mouse_clicks(false), ("×", "○"));
        // With the Nintendo layout on, a Switch controller clicks with A (east) and B (south).
        assert_eq!(Style::Nintendo.mouse_clicks(true), ("A", "B"));
    }

    #[test]
    fn the_control_center_binding_says_off_when_no_combo_opens_it() {
        use crate::config::GamepadMenuCombo;
        let binding = crate::shortcuts::pad_in(crate::shortcuts::Scope::Stream)
            .find(|b| b.action == Action::StreamControls)
            .expect("the Control Center has a controller binding");
        let say = |menu, quit, back_opens| {
            spoken(&Style::Xbox.stream_press_with(binding, quit, back_opens, menu))
        };
        let quit = GamepadQuitCombo::StartSelectLbRb;
        assert_eq!(
            say(GamepadMenuCombo::LbRbAB, quit, false),
            spoken(&Style::Xbox.press(Press::QuitCombo, GamepadQuitCombo::LbRbAB))
        );
        assert_eq!(say(GamepadMenuCombo::Unset, quit, false), tr("Off"));
        // The exit shortcut took the chosen combo, so nothing opens the Control Center with it.
        assert_eq!(
            say(GamepadMenuCombo::StartSelectLbRb, quit, false),
            tr("Off")
        );
        // Back still opens it: only Back is listed, not "Off or Back".
        let back = spoken(&[Style::Xbox.piece(Button::Back)]);
        assert_eq!(say(GamepadMenuCombo::Unset, quit, true), back);
        assert_eq!(say(GamepadMenuCombo::StartSelectLbRb, quit, true), back);
    }

    #[test]
    fn the_fonts_draw_every_label() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        // The fonts load with the first frame; its textures are let go like the other tests do.
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
        for style in [Style::Xbox, Style::PlayStation, Style::Nintendo] {
            let labels = [Face::South, Face::East, Face::West, Face::North]
                .map(|f| style.face(f))
                .join(" ")
                + &[
                    style.start(),
                    style.select(),
                    style.left_shoulder(),
                    style.right_shoulder(),
                ]
                .join(" ");
            for font in [crate::theme::regular(12.0), crate::theme::semibold(12.0)] {
                let missing: String = labels
                    .chars()
                    .filter(|c| !ctx.fonts_mut(|f| f.has_glyph(&font, *c)))
                    .collect();
                assert!(
                    missing.is_empty(),
                    "{missing:?} of {labels:?} missing in {font:?}"
                );
            }
        }
    }
}
