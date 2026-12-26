//! The controller test: while it runs, controllers only show in the studio and move nothing in the
//! menus. The settings' studio card and the Controllers page share this one state. The app asks
//! [`Launcher::controllers_captured`](crate::ui::Launcher::controllers_captured) before a controller
//! may navigate; mouse, touch, keyboard and a TV's remote are never held back.
//!
//! The press that starts the test and the one that ends it belong to neither side: controllers stay
//! captured, and show nothing yet, until everything on them is let go.

use super::BUTTON_H;
use crate::gamepad_types::sdl_button_index::{EAST, SOUTH};
use crate::glyphs::{Face as FaceButton, Style};
use crate::pads_view::{PadEntry, PadsView};
use crate::strings::tr;
use crate::theme::{ON_SURFACE, ON_SURFACE_VARIANT, regular, semibold, space, text};
use crate::ui::design_tokens::SIZE_SLIDER_TRACK;
use crate::ui::widgets::{Face, Size, Tone, button_in};
use crate::ui::work::rows::progress;
use egui::text::{LayoutJob, TextFormat};
use egui::{Galley, Id, Rect, Ui, UiBuilder, pos2, vec2};
use std::sync::Arc;
use std::time::Duration;

/// How long Back is held to finish, as on Android's test page.
pub(in crate::ui) const HOLD_SECS: f64 = 1.0;
/// A button that is stuck, or a stick that drifts far, may not keep the controllers for good.
const SETTLE_SECS: f64 = 3.0;
/// Sticks and triggers count as let go below this: the least travel at which the menus let go.
const AT_REST: u16 = 8_000;
/// Beside the button the words need this much room, else they stand below it.
const WORDS_BESIDE: f32 = 220.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Phase {
    #[default]
    Off,
    /// Asked for, with the press that asked still down, since when.
    Starting(Option<f64>),
    On,
    /// Over for the player, with what ended it still down, since when.
    Ending(Option<f64>),
}

#[derive(Debug, Default)]
pub(in crate::ui) struct ControllerTest {
    phase: Phase,
    /// The controller whose Back is held, and since when.
    hold: Option<(u8, f64)>,
    /// How much of the hold is done.
    held_for: f32,
    /// The controller used last, which the studio shows.
    pad: Option<u8>,
    had_pads: bool,
    /// The studio was drawn since the last [`Self::step`].
    drawn: bool,
    /// The button that starts the test takes the focus in this frame.
    focus: bool,
}

impl ControllerTest {
    pub fn start(&mut self) {
        if !self.running() {
            *self = Self {
                phase: Phase::Starting(None),
                drawn: true,
                ..Self::default()
            };
        }
    }

    /// The menus get the controllers back once everything on them is let go.
    pub fn finish(&mut self) {
        if self.running() {
            *self = Self {
                phase: Phase::Ending(None),
                ..Self::default()
            };
        }
    }

    /// As [`Self::finish`], from the page itself: the next press starts at the test's button.
    pub fn finish_here(&mut self) {
        self.finish();
        self.focus = true;
    }

    /// Over at once: a stream takes the controllers, held buttons included.
    pub fn cancel(&mut self) {
        *self = Self::default();
    }

    /// The player tests: the studio says how to stop.
    pub fn running(&self) -> bool {
        matches!(self.phase, Phase::Starting(_) | Phase::On)
    }

    /// Controllers move nothing in the menus.
    pub fn captures(&self) -> bool {
        self.phase != Phase::Off
    }

    /// Follows the controllers once a frame, before the page is drawn. `covered` says that something
    /// stands over the page. True when holding Back ended the test.
    pub fn step(
        &mut self,
        ctx: &egui::Context,
        pads: &PadsView,
        swap: bool,
        covered: bool,
    ) -> bool {
        self.focus = false;
        if !self.captures() {
            return false;
        }
        let (now, focused) = ctx.input(|i| (i.time, i.focused));
        let drawn = std::mem::take(&mut self.drawn);
        let unplugged = self.had_pads && pads.pads.is_empty();
        self.had_pads = !pads.pads.is_empty();
        if unplugged || covered || !focused || !drawn {
            self.finish();
        }
        let used = |pad: &&PadEntry| in_use(pad);
        // The one in use stays while it is used, else the first that is.
        if let Some(pad) = pads
            .pads
            .iter()
            .filter(|pad| Some(pad.index) == self.pad)
            .chain(&pads.pads)
            .find(used)
        {
            self.pad = Some(pad.index);
        }
        let resting = !pads.pads.iter().any(in_use);
        // Whether that wait is over, and since when it lasts.
        let settled = |since: Option<f64>| {
            let since = since.unwrap_or(now);
            let left = SETTLE_SECS - (now - since);
            if resting || left <= 0.0 {
                return Ok(());
            }
            ctx.request_repaint_after(Duration::from_secs_f64(left));
            Err(Some(since))
        };
        match self.phase {
            Phase::Starting(since) => match settled(since) {
                Ok(()) => self.phase = Phase::On,
                Err(since) => self.phase = Phase::Starting(since),
            },
            Phase::Ending(since) => match settled(since) {
                Ok(()) => self.cancel(),
                Err(since) => self.phase = Phase::Ending(since),
            },
            Phase::On => return self.follow_hold(ctx, pads, swap, now),
            Phase::Off => {}
        }
        false
    }

    /// Short presses of Back are only shown. One continuous hold on the same controller ends the
    /// test, even where its map disables or reassigns that button.
    fn follow_hold(&mut self, ctx: &egui::Context, pads: &PadsView, swap: bool, now: f64) -> bool {
        let back = 1 << if swap { SOUTH } else { EAST };
        let mut held = pads.pads.iter().filter(|pad| raw(pad).0 & back != 0);
        let same = held
            .clone()
            .find(|pad| self.hold.is_some_and(|(id, _)| id == pad.index));
        self.hold = match (same, self.hold) {
            (Some(_), hold) => hold,
            _ => held.next().map(|pad| (pad.index, now)),
        };
        let elapsed = self.hold.map_or(0.0, |(_, since)| now - since);
        self.held_for = (elapsed / HOLD_SECS).clamp(0.0, 1.0) as f32;
        if elapsed >= HOLD_SECS {
            self.finish_here();
            return true;
        }
        if self.hold.is_some() {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        false
    }

    /// The studio stands on the page: the test goes on only while it does.
    pub fn drawn(&mut self) {
        self.drawn = true;
    }

    /// The controller the test shows: the one used last.
    pub fn shown<'a>(&self, pads: &'a PadsView) -> Option<&'a PadEntry> {
        pads.pads
            .iter()
            .find(|pad| self.running() && Some(pad.index) == self.pad)
            .or_else(|| pads.pads.first())
    }

    /// `pad` as the studio reads it: at rest while the press that started the test is still down.
    pub fn as_read(&self, pad: &PadEntry) -> PadEntry {
        let mut pad = pad.clone();
        if matches!(self.phase, Phase::Starting(_)) {
            pad.read_raw = None;
        }
        pad
    }
}

fn raw(pad: &PadEntry) -> (u32, [i16; 6]) {
    pad.read_raw.as_ref().map_or((0, [0; 6]), |read| read())
}

fn in_use(pad: &PadEntry) -> bool {
    let (buttons, axes) = raw(pad);
    buttons != 0 || axes.iter().any(|axis| axis.unsigned_abs() > AT_REST)
}

/// "Hold B for a second to finish" with the name that `pad` has for the menus' Back.
fn how_to_finish(pad: Option<&PadEntry>, swap: bool) -> LayoutJob {
    let back = if swap {
        FaceButton::South
    } else {
        FaceButton::East
    };
    let button = Style::of_brands(pad.map(|pad| pad.brand)).face(back);
    let quiet = TextFormat::simple(regular(text::LABEL), *ON_SURFACE_VARIANT);
    let strong = TextFormat::simple(semibold(text::LABEL), *ON_SURFACE);
    let line = tr("Hold {} for a second to finish");
    let (before, after) = line.split_once("{}").unwrap_or((line, ""));
    let mut job = LayoutJob::default();
    job.append(before, 0.0, quiet.clone());
    job.append(button, 0.0, strong);
    job.append(after, 0.0, quiet);
    job
}

fn plain(words: &str) -> LayoutJob {
    LayoutJob::simple(
        words.to_owned(),
        regular(text::LABEL),
        *ON_SURFACE_VARIANT,
        f32::INFINITY,
    )
}

fn wrapped(ui: &Ui, mut job: LayoutJob, width: f32) -> Arc<Galley> {
    job.wrap.max_width = width;
    ui.painter().layout_job(job)
}

/// The row that starts the test and says how to stop it. Its room is the same before and during the
/// test, so nothing moves when it starts.
pub(super) struct Row {
    button_w: f32,
    beside: bool,
    words: Arc<Galley>,
    words_h: f32,
    pub height: f32,
}

impl Row {
    pub fn new(ui: &Ui, width: f32, test: &ControllerTest, pads: &PadsView, swap: bool) -> Self {
        let button_w = [tr("Test controller"), tr("Done")]
            .map(|words| face(words).width(ui))
            .into_iter()
            .fold(0.0, f32::max)
            .min(width);
        let left = width - button_w - space::L;
        let beside = left >= WORDS_BESIDE;
        let room = if beside { left } else { width };
        let idle = if pads.pads.is_empty() {
            tr("Connect a controller and press any button.")
        } else {
            tr("Try every button without moving the menus.")
        };
        let idle = wrapped(ui, plain(idle), room);
        let running = wrapped(ui, how_to_finish(test.shown(pads), swap), room);
        let words_h = idle.size().y.max(running.size().y);
        let under_button = words_h + space::S + SIZE_SLIDER_TRACK;
        Self {
            button_w,
            beside,
            words: if test.running() { running } else { idle },
            words_h,
            height: if beside {
                under_button.max(BUTTON_H)
            } else {
                BUTTON_H + space::S + under_button
            },
        }
    }

    pub fn show(self, ui: &mut Ui, rect: Rect, test: &mut ControllerTest, pads: &PadsView) {
        let running = test.running();
        let button = Rect::from_min_size(
            if self.beside {
                pos2(rect.left(), rect.center().y - BUTTON_H / 2.0)
            } else {
                rect.min
            },
            vec2(self.button_w, BUTTON_H),
        );
        let words = if running {
            tr("Done")
        } else {
            tr("Test controller")
        };
        let id = Id::unique("controller-test-button");
        let enabled = running || !pads.pads.is_empty();
        let response = button_in(ui, button, id, face(words), enabled);
        if std::mem::take(&mut test.focus) && enabled {
            response.request_focus();
        }
        let left = if self.beside {
            button.right() + space::L
        } else {
            rect.left()
        };
        let block = if running {
            self.words.size().y + space::S + SIZE_SLIDER_TRACK
        } else {
            self.words.size().y
        };
        let top = if self.beside {
            rect.center().y - block / 2.0
        } else {
            button.bottom() + space::S
        };
        let said = self.words.text().to_owned();
        let size = vec2(rect.right() - left, self.words.size().y.min(self.words_h));
        let at = Rect::from_min_size(pos2(left, top), size);
        words_at(ui, at, self.words);
        if running {
            hold_line(ui, at, test.held_for, &said);
        }
        if response.clicked() {
            if running {
                test.finish();
            } else {
                test.start();
            }
            ui.ctx().request_repaint();
        }
    }
}

const fn face(words: &str) -> Face<'_> {
    Face::new(None, words, Tone::Primary, Size::CONTROL)
}

fn words_at(ui: &mut Ui, at: Rect, words: Arc<Galley>) {
    let mut ui = ui.new_child(UiBuilder::new().max_rect(at));
    ui.add(egui::Label::new(words).selectable(false));
}

/// How far the hold has come, under the words that ask for it.
fn hold_line(ui: &mut Ui, words: Rect, held_for: f32, said: &str) {
    let from = pos2(words.left(), words.bottom() + space::S);
    let line = Rect::from_min_size(from, vec2(words.width(), SIZE_SLIDER_TRACK));
    progress(
        &mut ui.new_child(UiBuilder::new().max_rect(line)),
        held_for,
        said,
    );
}

/// The Controllers page's line over its rows, where a switch starts and stops the test.
pub(in crate::ui) fn page_line(
    ui: &mut Ui,
    test: &mut ControllerTest,
    pads: &PadsView,
    swap: bool,
) {
    test.drawn();
    let width = ui.available_width().min(crate::ui::SETTINGS_W);
    let words = wrapped(ui, how_to_finish(test.shown(pads), swap), width);
    let height = words.size().y + space::S + SIZE_SLIDER_TRACK;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
    let said = words.text().to_owned();
    let at = Rect::from_min_size(rect.min, vec2(width, words.size().y));
    words_at(ui, at, words);
    hold_line(ui, at, test.held_for, &said);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pads_view::PadBrand;
    use egui::{Pos2, RawInput};
    use std::sync::Mutex;

    type Raw = Arc<Mutex<(u32, [i16; 6])>>;

    /// The test with controllers a test can press, and an egui to count its time.
    struct Bench {
        ctx: egui::Context,
        test: ControllerTest,
        pads: PadsView,
        raw: Vec<Raw>,
        time: f64,
        focused: bool,
        covered: bool,
        drawn: bool,
        swap: bool,
    }

    impl Bench {
        fn new(brands: &[PadBrand]) -> Self {
            crate::theme::own_palette();
            let raw: Vec<Raw> = brands.iter().map(|_| Raw::default()).collect();
            let pads = brands
                .iter()
                .zip(&raw)
                .enumerate()
                .map(|(n, (brand, raw))| {
                    let raw = Arc::clone(raw);
                    PadEntry {
                        index: n as u8,
                        key: format!("pad-{n}"),
                        name: format!("Pad {n}"),
                        brand: *brand,
                        read_raw: Some(Arc::new(move || *raw.lock().unwrap())),
                    }
                });
            Self {
                ctx: egui::Context::default(),
                test: ControllerTest::default(),
                pads: PadsView {
                    pads: pads.collect(),
                    ..PadsView::default()
                },
                raw,
                time: 1.0,
                focused: true,
                covered: false,
                drawn: true,
                swap: false,
            }
        }

        fn hold(&self, pad: usize, buttons: u32) {
            self.raw[pad].lock().unwrap().0 = buttons;
        }

        fn axis(&self, pad: usize, axis: usize, value: i16) {
            self.raw[pad].lock().unwrap().1[axis] = value;
        }

        /// One frame `after` seconds later; whether holding Back ended the test in it, and when egui
        /// wants the next one.
        fn frame(&mut self, after: f64) -> (bool, Duration) {
            self.time += after;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 200.0))),
                time: Some(self.time),
                focused: self.focused,
                ..RawInput::default()
            };
            let mut ended = false;
            let mut out = self.ctx.run_ui(input, |ui| {
                ended |= self
                    .test
                    .step(ui.ctx(), &self.pads, self.swap, self.covered);
                if self.drawn {
                    self.test.drawn();
                }
            });
            out.textures_delta.clear();
            let next = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            (ended, next)
        }

        fn on(brands: &[PadBrand]) -> Self {
            let mut bench = Self::new(brands);
            bench.test.start();
            bench.frame(0.02);
            assert_eq!(bench.test.phase, Phase::On);
            bench
        }
    }

    const A: u32 = 1 << SOUTH;
    const B: u32 = 1 << EAST;

    #[test]
    fn the_press_that_starts_it_is_no_part_of_the_test() {
        let mut bench = Bench::new(&[PadBrand::Xbox]);
        bench.hold(0, A);
        bench.frame(0.02);
        assert!(!bench.test.captures());
        bench.test.start();
        for _ in 0..5 {
            bench.frame(0.1);
            assert!(bench.test.captures() && bench.test.running());
            let shown = bench.test.shown(&bench.pads).unwrap();
            assert_eq!(
                raw(&bench.test.as_read(shown)).0,
                0,
                "A is still the menu's"
            );
        }
        bench.hold(0, 0);
        bench.frame(0.02);
        bench.hold(0, A);
        bench.frame(0.02);
        let shown = bench.test.shown(&bench.pads).unwrap();
        assert_eq!(
            raw(&bench.test.as_read(shown)).0,
            A,
            "the first tested press"
        );
    }

    #[test]
    fn short_presses_only_show_and_one_hold_ends_it_after_release() {
        let mut bench = Bench::on(&[PadBrand::Xbox]);
        // Everything but Back, held for ever, ends nothing.
        bench.hold(0, !B & 0x1f_ffff);
        assert!(!bench.frame(5.0).0 && bench.test.running());
        // Two presses that are too short on their own do not add up.
        for _ in 0..2 {
            bench.hold(0, B);
            bench.frame(0.02);
            assert!(!bench.frame(0.8).0);
            assert!(bench.test.held_for > 0.7 && bench.test.held_for < 1.0);
            bench.hold(0, 0);
            bench.frame(0.02);
            assert_eq!(bench.test.held_for, 0.0);
        }
        assert!(bench.test.running());
        bench.hold(0, B);
        bench.frame(0.02);
        assert!(bench.frame(HOLD_SECS + 0.01).0, "held for a second");
        assert!(!bench.test.running() && bench.test.captures());
        assert!(bench.test.focus, "the next press starts at the button");
        bench.frame(0.5);
        assert!(bench.test.captures(), "B is still down");
        bench.hold(0, 0);
        bench.frame(0.02);
        assert!(!bench.test.captures());
    }

    #[test]
    fn a_held_stick_or_trigger_keeps_the_menus_waiting_and_a_stuck_one_not_for_good() {
        for (axis, value) in [(0, 20_000), (1, -20_000), (5, 30_000)] {
            let mut bench = Bench::on(&[PadBrand::Xbox]);
            bench.axis(0, axis, value);
            bench.test.finish();
            let (_, next) = bench.frame(0.02);
            assert!(bench.test.captures(), "axis {axis}");
            assert!(next <= Duration::from_secs_f64(SETTLE_SECS), "{next:?}");
            bench.frame(SETTLE_SECS + 0.01);
            assert!(!bench.test.captures(), "axis {axis} is stuck");
        }
        let mut bench = Bench::new(&[PadBrand::Xbox]);
        bench.hold(0, A);
        bench.test.start();
        bench.frame(0.02);
        bench.frame(SETTLE_SECS + 0.01);
        assert_eq!(bench.test.phase, Phase::On, "a stuck A is a thing to see");
    }

    #[test]
    fn it_ends_without_controllers_focus_or_its_page() {
        let ends = |change: fn(&mut Bench)| {
            let mut bench = Bench::on(&[PadBrand::Xbox]);
            change(&mut bench);
            bench.frame(0.02);
            bench.frame(0.02);
            assert!(!bench.test.captures());
        };
        ends(|bench| bench.pads.pads.clear());
        ends(|bench| bench.focused = false);
        ends(|bench| bench.covered = true);
        ends(|bench| bench.drawn = false);
        // One of two that goes ends nothing.
        let mut bench = Bench::on(&[PadBrand::Xbox, PadBrand::PlayStation]);
        bench.pads.pads.remove(0);
        bench.frame(0.02);
        assert!(bench.test.running());
        bench.test.cancel();
        assert!(!bench.test.captures(), "a stream has them at once");
    }

    #[test]
    fn the_controller_in_use_is_shown_and_named() {
        let mut bench = Bench::on(&[PadBrand::Xbox, PadBrand::PlayStation]);
        let name = |bench: &Bench| {
            how_to_finish(bench.test.shown(&bench.pads), bench.swap)
                .text
                .clone()
        };
        assert_eq!(name(&bench), "Hold B for a second to finish");
        bench.hold(1, A);
        bench.frame(0.02);
        assert_eq!(name(&bench), "Hold ○ for a second to finish");
        bench.hold(1, 0);
        bench.frame(0.02);
        assert_eq!(bench.test.shown(&bench.pads).unwrap().index, 1);
        // Back is the south button with the Nintendo layout on.
        bench.swap = true;
        assert_eq!(name(&bench), "Hold × for a second to finish");
        bench.hold(1, B);
        bench.frame(0.02);
        assert!(!bench.frame(2.0).0);
        bench.hold(1, A);
        bench.frame(0.02);
        assert!(bench.frame(HOLD_SECS + 0.01).0);
        let bench = Bench::on(&[PadBrand::Nintendo]);
        assert_eq!(name(&bench), "Hold A for a second to finish");
    }

    #[test]
    fn it_draws_on_its_own_only_while_back_is_held() {
        let mut bench = Bench::on(&[PadBrand::Xbox]);
        let mut next = Duration::ZERO;
        for _ in 0..6 {
            next = bench.frame(0.05).1;
        }
        assert!(next > Duration::from_secs(1), "{next:?}");
        bench.hold(0, B);
        let mut ended = false;
        for _ in 0..100 {
            let (done, next) = bench.frame(0.016);
            if done {
                ended = true;
                break;
            }
            assert!(next <= Duration::from_millis(20), "{next:?}");
        }
        assert!(ended, "without another event");
    }
}
