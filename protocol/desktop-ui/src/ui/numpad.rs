//! Ergonomic controller numeric keypad popover and LT/RT trigger coarse-step shortcuts for
//! numeric settings in Desktop Settings (inspired by `Nonary/moonlight-qt` `daily.204`).
//!
//! When a numeric setting (`step_value` / `slider` / `log_slider` such as custom bitrate, FPS,
//! resolution, or dead zones) has focus:
//! - `LT` (`KEY_TRIGGER_LEFT` / `PageDown`) and `RT` (`KEY_TRIGGER_RIGHT` / `PageUp`) perform a
//!   coarse step (`10×` normal step) directly without leaving the row.
//! - Pressing gamepad `A` (`Enter` while a controller is the active input source) or `F2` opens a
//!   gamepad-friendly numeric keypad popover with digits `0–9`, optional `.`, backspace, LT/RT
//!   coarse stepping, Clear, Cancel (`B`/`Esc`), and Confirm (`Apply`).

use egui::{Context, Id, Key, Rect, RichText, Ui, UiBuilder, vec2};

use crate::menu_style::exit_button;
use crate::strings::{tr, trf};
use crate::theme::{ON_SURFACE, ON_SURFACE_VARIANT, bold, regular, space, text};
use crate::ui::{DIALOG_MARGIN, Size, Tone, dialog_width, dialogs, modal, pin_key};

/// Synthetic egui key emitted by the launcher when Left Trigger (LT) crosses its press threshold.
pub const KEY_TRIGGER_LEFT: Key = Key::F13;
/// Synthetic egui key emitted by the launcher when Right Trigger (RT) crosses its press threshold.
pub const KEY_TRIGGER_RIGHT: Key = Key::F14;

/// Maximum input length accepted in the numeric keypad buffer.
const MAX_DIGITS: usize = 10;

/// Computes the coarse step for LT/RT trigger shortcuts given a control's `[min, max]` range and
/// fine `step`.
pub fn coarse_step_for(min: f64, max: f64, step: f64) -> f64 {
    let span = (max - min).abs();
    let base = if step.is_finite() && step > 0.0 {
        step
    } else {
        1.0
    };
    let ten_x = base * 10.0;
    if span <= 0.0 {
        return base;
    }
    // Keep coarse step at most 25% of span so LT/RT always allows multiple stops across small ranges
    // (such as 0..50% dead zones -> 5% or 10% jumps) while staying >= 2x fine step.
    let capped = ten_x.min((span * 0.25).max(base));
    // Snap to a whole multiple of `base` so values remain aligned to the slider grid.
    let mult = (capped / base).round().max(1.0);
    mult * base
}

/// Pure state machine for the controller numeric keypad popover.
#[derive(Clone, Debug, PartialEq)]
pub struct NumpadState {
    pub owner: Id,
    pub buffer: String,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub coarse_step: f64,
    pub allow_decimal: bool,
    pub original: f64,
    /// True on the frame the popover opens so the first digit key requests focus once.
    pub just_opened: bool,
    /// True until the user types a digit/dot, so the first typed digit replaces the initial value
    /// cleanly instead of appending onto it.
    pub pristine: bool,
}

impl NumpadState {
    pub fn open(
        owner: Id,
        current: f64,
        min: f64,
        max: f64,
        step: f64,
        allow_decimal: bool,
    ) -> Self {
        let coarse_step = coarse_step_for(min, max, step);
        Self {
            owner,
            buffer: format_number(current, allow_decimal),
            min,
            max,
            step: if step.is_finite() && step > 0.0 {
                step
            } else {
                1.0
            },
            coarse_step,
            allow_decimal,
            original: current,
            just_opened: true,
            pristine: true,
        }
    }

    /// Appends a digit `'0'..='9'` or decimal separator `'.'` (when decimals are allowed). A comma
    /// is one too: it is what the number block of a German or French keyboard types.
    pub fn push_char(&mut self, ch: char) {
        if matches!(ch, '.' | ',') {
            if !self.allow_decimal {
                return;
            }
            if self.pristine {
                self.buffer = "0.".to_owned();
                self.pristine = false;
                return;
            }
            if !self.buffer.contains('.') && self.buffer.len() < MAX_DIGITS {
                if self.buffer.is_empty() {
                    self.buffer.push('0');
                }
                self.buffer.push('.');
            }
            return;
        }
        if !ch.is_ascii_digit() {
            return;
        }
        if self.pristine {
            self.buffer.clear();
            self.pristine = false;
        }
        if self.buffer == "0" {
            self.buffer.clear();
        }
        if self.buffer.len() < MAX_DIGITS {
            self.buffer.push(ch);
        }
    }

    /// Erases the trailing character.
    pub fn backspace(&mut self) {
        self.pristine = false;
        self.buffer.pop();
    }

    /// Clears the entry buffer completely.
    pub fn clear(&mut self) {
        self.pristine = false;
        self.buffer.clear();
    }

    /// Steps the current value by `direction * coarse_step`, clamped to `[min, max]`.
    pub fn apply_coarse_step(&mut self, direction: i32) {
        let base = self.parsed_raw().unwrap_or(self.original);
        let next = (base + f64::from(direction) * self.coarse_step).clamp(self.min, self.max);
        let aligned = if !self.allow_decimal {
            next.round()
        } else {
            (next * 10.0).round() / 10.0
        };
        self.buffer = format_number(aligned.clamp(self.min, self.max), self.allow_decimal);
        self.pristine = false;
    }

    /// Parses the buffer without clamping.
    pub fn parsed_raw(&self) -> Option<f64> {
        let trimmed = self.buffer.trim();
        if trimmed.is_empty() || trimmed == "." {
            return None;
        }
        trimmed.parse::<f64>().ok().filter(|v| v.is_finite())
    }

    /// Parses the buffer and clamps to `[min, max]`, falling back to `original` when empty/invalid.
    pub fn confirm(&self) -> f64 {
        self.parsed_raw()
            .map_or(self.original, |v| v.clamp(self.min, self.max))
    }

    /// Human-readable range line (e.g. `10 – 500` or `0.5 – 500.0`).
    pub fn range_label(&self) -> String {
        format!(
            "{} – {}",
            format_number(self.min, self.allow_decimal),
            format_number(self.max, self.allow_decimal)
        )
    }
}

fn format_number(value: f64, allow_decimal: bool) -> String {
    if !allow_decimal {
        format!("{}", value.round() as i64)
    } else if (value - value.round()).abs() < 1e-6 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

fn state_id() -> Id {
    Id::unique("nightjar-controller-numpad")
}

fn pad_active_id() -> Id {
    Id::unique("nightjar-controller-numpad-pad-active")
}

// Only one modal can commit a value between frames. Keep its owner with the value so closing
// the whole editor can discard it before another draft reuses the same field ID.
#[derive(Clone, Copy)]
struct Committed {
    owner: Id,
    value: f64,
}

/// Records whether a controller is the active input source for this frame.
pub fn set_pad_active(ctx: &Context, active: bool) {
    ctx.data_mut(|d| d.insert_temp(pad_active_id(), active));
}

/// Returns whether a controller is currently the active input source.
pub fn pad_active(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(pad_active_id()).unwrap_or(false))
}

/// Returns whether the numeric keypad popover is currently open.
pub fn is_open(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<NumpadState>(state_id()).is_some())
}

/// Consume Back without applying an edit, returning focus to the field that opened the pad.
pub fn dismiss(ctx: &Context) -> bool {
    let owner = ctx.data_mut(|d| {
        let owner = d.get_temp::<NumpadState>(state_id())?.owner;
        d.remove::<NumpadState>(state_id());
        Some(owner)
    });
    let Some(owner) = owner else {
        return false;
    };
    ctx.memory_mut(|m| m.request_focus(owner));
    ctx.request_repaint();
    true
}

/// The editor itself is gone. Nothing should restore focus or write into its next draft.
pub fn clear(ctx: &Context) {
    ctx.data_mut(|d| {
        d.remove::<NumpadState>(state_id());
        d.remove::<Committed>(state_id());
    });
}

/// Opens the numeric keypad popover for `owner`.
pub fn open(
    ctx: &Context,
    owner: Id,
    current: f64,
    min: f64,
    max: f64,
    step: f64,
    allow_decimal: bool,
) {
    let state = NumpadState::open(owner, current, min, max, step, allow_decimal);
    ctx.data_mut(|d| d.insert_temp(state_id(), state));
    ctx.request_repaint();
}

/// Takes any value committed by the numeric keypad popover for `owner`.
pub fn take_committed(ctx: &Context, owner: Id) -> Option<f64> {
    ctx.data_mut(|d| {
        let pending = d.get_temp::<Committed>(state_id())?;
        if pending.owner != owner {
            return None;
        }
        d.remove::<Committed>(state_id());
        Some(pending.value)
    })
}

/// A key's size, the space between two, and how wide and high the twelve digit keys are.
const KEY: egui::Vec2 = vec2(92.0, 52.0);
const KEY_GAP: f32 = space::S;
const KEYS_W: f32 = 3.0 * KEY.x + 2.0 * KEY_GAP;
const KEYS_H: f32 = 4.0 * KEY.y + 3.0 * KEY_GAP;
/// Between the value and the digits where they stand side by side, and the least width of each then.
const BESIDE_GAP: f32 = space::XL;
const LEAST_COLUMN: f32 = 180.0;
/// A window lower than this has no room for the digits under the value: a TV, a handheld on its side.
const LOW: f32 = 620.0;
/// What stays free between the pad and each edge of the window.
const EDGE: f32 = space::M;

/// How wide the value and the digits each are where they stand side by side; None where the window is
/// high enough for one under the other, or too narrow for two.
fn beside(window: egui::Vec2) -> Option<f32> {
    let room = window.x - 2.0 * (DIALOG_MARGIN + EDGE) - BESIDE_GAP;
    let column = (room / 2.0).floor().min(KEYS_W);
    (window.y < LOW && column >= LEAST_COLUMN).then_some(column)
}

/// What is set and the value so far.
fn value(ui: &mut Ui, state: &NumpadState) {
    ui.vertical_centered(|ui| {
        dialogs::dialog_title(ui, tr("Enter value"));
        ui.label(
            RichText::new(trf("Range: {}", &[&state.range_label()]))
                .font(regular(text::LABEL))
                .color(ON_SURFACE_VARIANT),
        );
        ui.add_space(space::S);
        let shown = if state.buffer.is_empty() {
            "—"
        } else {
            &state.buffer
        };
        ui.label(
            RichText::new(shown)
                .font(bold(text::LARGE_TITLE))
                .color(ON_SURFACE),
        );
    });
}

/// The digits, a dot or Clear, and Delete, across the page's width.
fn digits(ui: &mut Ui, state: &mut NumpadState, focus_first: bool) {
    let width = ((ui.available_width() - 2.0 * KEY_GAP) / 3.0).floor();
    let key = vec2(width, KEY.y);
    ui.spacing_mut().item_spacing = vec2(KEY_GAP, KEY_GAP);
    for row in [['1', '2', '3'], ['4', '5', '6'], ['7', '8', '9']] {
        ui.horizontal(|ui| {
            for digit in row {
                let label = digit.to_string();
                let pressed = pin_key(ui, None, &label, &label, Tone::Quiet, key);
                if focus_first && digit == '1' {
                    pressed.request_focus();
                }
                if pressed.clicked() {
                    state.push_char(digit);
                }
            }
        });
    }
    ui.horizontal(|ui| {
        if state.allow_decimal {
            if pin_key(ui, None, ".", ".", Tone::Quiet, key).clicked() {
                state.push_char('.');
            }
        } else if pin_key(ui, None, tr("Clear"), tr("Clear"), Tone::Quiet, key).clicked() {
            state.clear();
        }
        if pin_key(ui, None, "0", "0", Tone::Quiet, key).clicked() {
            state.push_char('0');
        }
        let delete = Some(crate::ui::Icon::Backspace);
        if pin_key(ui, delete, "", tr("Delete"), Tone::Quiet, key).clicked() {
            state.backspace();
        }
    });
}

/// The big steps, then Cancel and Apply. Some(true) to apply, Some(false) to cancel.
fn steps_and_answer(ui: &mut Ui, state: &mut NumpadState) -> Option<bool> {
    let coarse = format_number(state.coarse_step, state.allow_decimal);
    let (less, more) = (format!("LT −{coarse}"), format!("RT +{coarse}"));
    let mut steps = vec![(less.as_str(), -1), (more.as_str(), 1)];
    if state.allow_decimal {
        steps.push((tr("Clear"), 0));
    }
    ui.spacing_mut().item_spacing = vec2(KEY_GAP, KEY_GAP);
    let share = |ui: &Ui, count: usize| {
        let gaps = KEY_GAP * (count as f32 - 1.0);
        ((ui.available_width() - gaps) / count as f32).floor()
    };
    let width = share(ui, steps.len());
    ui.horizontal(|ui| {
        for (label, step) in steps {
            if !exit_button(ui, width, None, label, None, Tone::Quiet).clicked() {
                continue;
            }
            match step {
                0 => state.clear(),
                step => state.apply_coarse_step(step),
            }
        }
    });
    let width = share(ui, 2);
    ui.horizontal(|ui| {
        let cancel = exit_button(ui, width, None, tr("Cancel"), None, Tone::Quiet);
        let apply = exit_button(ui, width, None, tr("Apply"), None, Tone::Primary);
        if apply.clicked() {
            Some(true)
        } else {
            cancel.clicked().then_some(false)
        }
    })
    .inner
}

/// Draws the controller numeric keypad popover when open and handles trigger/keyboard shortcuts.
pub fn show(ctx: &Context) {
    let Some(mut state) = ctx.data(|d| d.get_temp::<NumpadState>(state_id())) else {
        return;
    };
    let mut close = false;
    let mut commit = false;

    // Handle direct keyboard/trigger shortcuts while the popover is open.
    ctx.input_mut(|i| {
        if i.consume_key(egui::Modifiers::NONE, Key::Escape) {
            close = true;
        }
        if i.consume_key(egui::Modifiers::NONE, Key::Backspace) {
            state.backspace();
        }
        if i.consume_key(egui::Modifiers::NONE, Key::Delete) {
            state.clear();
        }
        if i.consume_key(egui::Modifiers::NONE, KEY_TRIGGER_LEFT)
            || i.consume_key(egui::Modifiers::NONE, Key::PageDown)
        {
            state.apply_coarse_step(-1);
        }
        if i.consume_key(egui::Modifiers::NONE, KEY_TRIGGER_RIGHT)
            || i.consume_key(egui::Modifiers::NONE, Key::PageUp)
        {
            state.apply_coarse_step(1);
        }
        let mut typed = Vec::new();
        i.events.retain(|ev| match ev {
            egui::Event::Text(s) => {
                for ch in s.chars() {
                    if ch.is_ascii_digit() || matches!(ch, '.' | ',') {
                        typed.push(ch);
                    }
                }
                false
            }
            _ => true,
        });
        for ch in typed {
            state.push_char(ch);
        }
    });

    if !close {
        let focus_first = std::mem::take(&mut state.just_opened);
        modal(ctx, "controller-numpad-modal", |ui| {
            let answer = match beside(ui.ctx().content_rect().size()) {
                Some(column) => {
                    dialog_width(ui, 2.0 * column + BESIDE_GAP);
                    let (_, area) = ui.allocate_space(vec2(2.0 * column + BESIDE_GAP, KEYS_H));
                    let part = |left: f32, top: f32| {
                        let size = vec2(column, area.bottom() - top);
                        UiBuilder::new().max_rect(Rect::from_min_size(egui::pos2(left, top), size))
                    };
                    let right = area.right() - column;
                    let low = area.bottom() - 2.0 * Size::CONTROL.height - KEY_GAP;
                    ui.scope_builder(part(area.left(), area.top()), |ui| value(ui, &state));
                    ui.scope_builder(part(right, area.top()), |ui| {
                        digits(ui, &mut state, focus_first);
                    });
                    ui.scope_builder(part(area.left(), low), |ui| {
                        steps_and_answer(ui, &mut state)
                    })
                    .inner
                }
                None => {
                    dialog_width(ui, KEYS_W);
                    value(ui, &state);
                    ui.add_space(space::M);
                    ui.scope(|ui| digits(ui, &mut state, focus_first));
                    ui.add_space(space::S);
                    ui.scope(|ui| steps_and_answer(ui, &mut state)).inner
                }
            };
            if let Some(apply) = answer {
                (commit, close) = (apply, true);
            }
        });
    }

    if commit {
        let value = state.confirm();
        let owner = state.owner;
        ctx.data_mut(|d| {
            d.insert_temp(state_id(), Committed { owner, value });
            d.remove::<NumpadState>(state_id());
        });
        ctx.memory_mut(|m| m.request_focus(owner));
        ctx.request_repaint();
    } else if close {
        dismiss(ctx);
    } else {
        ctx.data_mut(|d| d.insert_temp(state_id(), state));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On a TV (960 x 540) and in small windows the pad kept no margin and lost its top edge.
    #[test]
    fn the_pad_stays_clear_of_every_edge() {
        crate::theme::own_palette();
        for (w, h) in [
            (960.0, 540.0),
            (720.0, 480.0),
            (640.0, 360.0),
            (1280.0, 720.0),
            (1920.0, 1080.0),
        ] {
            let ctx = Context::default();
            crate::theme::apply(&ctx);
            let window = Rect::from_min_size(egui::Pos2::ZERO, vec2(w, h));
            open(&ctx, Id::unique("pad"), 120.0, 10.0, 500.0, 0.5, true);
            for _ in 0..4 {
                let input = egui::RawInput {
                    screen_rect: Some(window),
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| show(ui.ctx()))
                    .textures_delta
                    .clear();
            }
            let pad = ctx
                .memory(|m| m.area_rect(Id::unique("controller-numpad-modal")))
                .expect("the pad shows");
            assert!(
                window.shrink(EDGE).contains_rect(pad) && pad.height() >= KEYS_H,
                "{pad:?} in {window:?}"
            );
        }
    }

    #[test]
    fn coarse_step_scales_cleanly_for_bitrate_fps_and_deadzones() {
        assert_eq!(coarse_step_for(0.0, 50.0, 1.0), 10.0);
        assert_eq!(coarse_step_for(10.0, 500.0, 1.0), 10.0);
        assert_eq!(coarse_step_for(0.5, 500.0, 0.5), 5.0);
        assert_eq!(coarse_step_for(320.0, 7680.0, 16.0), 160.0);
        // Small range caps at 25% of span instead of jumping end-to-end.
        assert_eq!(coarse_step_for(0.0, 20.0, 1.0), 5.0);
    }

    #[test]
    fn closing_the_editor_discards_a_committed_value_before_another_draft_can_read_it() {
        let ctx = Context::default();
        let owner = Id::unique("hold");
        let commit =
            || ctx.data_mut(|d| d.insert_temp(state_id(), Committed { owner, value: 80.0 }));
        commit();
        assert_eq!(take_committed(&ctx, Id::unique("wait")), None);
        assert_eq!(take_committed(&ctx, owner), Some(80.0));
        assert_eq!(take_committed(&ctx, owner), None);
        commit();
        clear(&ctx);
        assert_eq!(take_committed(&ctx, owner), None);
    }

    #[test]
    fn numpad_digits_decimal_backspace_clear_and_clamping() {
        let id = Id::unique("bitrate");
        let mut pad = NumpadState::open(id, 20.0, 0.5, 500.0, 0.5, true);
        assert_eq!(pad.buffer, "20");
        // First digit replaces pristine initial value.
        pad.push_char('8');
        pad.push_char('5');
        pad.push_char('.');
        pad.push_char('5');
        pad.push_char('.'); // duplicate decimal ignored
        assert_eq!(pad.buffer, "85.5");
        assert_eq!(pad.confirm(), 85.5);

        // A German number block types a comma: 8,5 is not 85.
        let mut comma = NumpadState::open(id, 20.0, 0.5, 500.0, 0.5, true);
        for ch in "8,5".chars() {
            comma.push_char(ch);
        }
        assert_eq!(comma.confirm(), 8.5);

        pad.backspace();
        pad.backspace();
        assert_eq!(pad.buffer, "85");

        // LT / RT coarse stepping by 5.0 Mbps.
        pad.apply_coarse_step(1);
        assert_eq!(pad.buffer, "90");
        pad.apply_coarse_step(-1);
        assert_eq!(pad.buffer, "85");

        // Out-of-range input clamps on confirm.
        pad.clear();
        assert_eq!(pad.confirm(), 20.0, "empty buffer falls back to original");
        for ch in "9999".chars() {
            pad.push_char(ch);
        }
        assert_eq!(pad.confirm(), 500.0);
    }

    #[test]
    fn integer_numpad_ignores_decimal_point_and_clamps_range() {
        let id = Id::unique("fps");
        let mut pad = NumpadState::open(id, 60.0, 10.0, 500.0, 1.0, false);
        pad.push_char('1');
        pad.push_char('4');
        pad.push_char('.');
        pad.push_char('4');
        assert_eq!(pad.buffer, "144");
        assert_eq!(pad.confirm(), 144.0);
        pad.apply_coarse_step(-1);
        assert_eq!(pad.buffer, "134");
        pad.clear();
        pad.push_char('2');
        assert_eq!(pad.confirm(), 10.0, "clamped to minimum");
    }

    #[test]
    fn popover_opens_handles_trigger_shortcuts_and_commits_value() {
        let ctx = Context::default();
        crate::theme::apply(&ctx);
        let owner = Id::unique("deadzone-field");
        open(&ctx, owner, 10.0, 0.0, 50.0, 1.0, false);
        assert!(is_open(&ctx));

        // Frame 1: RT (F14) coarse steps +10 -> 20.
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(800.0, 600.0),
            )),
            events: vec![egui::Event::Key {
                key: KEY_TRIGGER_RIGHT,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut out = ctx.run_ui(input.clone(), |ui| show(ui.ctx()));
        out.textures_delta.clear();
        let state = ctx.data(|d| d.get_temp::<NumpadState>(state_id())).unwrap();
        assert_eq!(state.buffer, "20");

        // Frame 2: Escape cancels and closes cleanly without committing.
        input.events = vec![egui::Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }];
        let mut out = ctx.run_ui(input, |ui| show(ui.ctx()));
        out.textures_delta.clear();
        assert!(!is_open(&ctx));
        assert_eq!(take_committed(&ctx, owner), None);
    }
}
