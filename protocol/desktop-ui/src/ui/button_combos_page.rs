//! Settings → Controller → Controller shortcuts → Button combinations (`nightjar#471`).
//!
//! Lists saved button combinations (empty by default), lets the player add one by holding 2 to 4
//! buttons together on a controller (or picking them with a remote, mouse or touch) and choosing
//! what the PC receives (Guide, Quick Access, or any remappable button), lets them remove entries,
//! and shows a live test line whenever a saved combination is recognised.

use std::time::{Duration, Instant};

use nightjar_policy::controller::pad_combo::{
    ComboButton, Gate, MAX_BUTTONS, MAX_COMBOS, MIN_BUTTONS, PadCombos, PaddleNames, Reserved,
    Target, format_buttons_for, sdl_mask_to_moonlight,
};
use nightjar_policy::gamepad_constants::button as ml_button;

use super::*;
use crate::gamepad_types::{menu_also_mask, menu_combo_mask, quit_mask};
use crate::pads_view::PadsView;

const RULE_TEXT: &str = en(
    "Press 2 to 4 buttons together to hold the chosen button on the PC until you let go of any of them. Buttons not in any combination have no delay.",
);
const EMPTY_TEXT: &str = en(
    "No combinations yet. Choose Add combination to map 2 to 4 buttons to Guide, Quick Access or another controller button.",
);
const HOLD_PROMPT: &str =
    en("Hold 2 to 4 buttons together on your controller, or pick buttons below.");
const LISTENING_PROMPT: &str =
    en("Listening on your controller: hold 2 to 4 buttons together, then let go.");
const QUICK_ACCESS_NOTE: &str = en("Quick Access needs a Steam Controller on the PC.");
const TEST_IDLE: &str = en("Press a saved combination on your controller to test it.");

/// Buttons used for menu navigation on a controller (D-pad + South/East). When not in explicit
/// listening mode, holding 2+ non-navigation buttons (e.g. back paddles or bumpers) still captures
/// directly while leaving D-pad and A/B free to navigate the button chips.
const NAV_BUTTONS_ML: u32 = ml_button::UP
    | ml_button::DOWN
    | ml_button::LEFT
    | ml_button::RIGHT
    | ml_button::A
    | ml_button::B;

/// How long the last recognised combination stays highlighted after the buttons are let go.
const RECOGNISED_HOLD: Duration = Duration::from_millis(2500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Idle,
    /// Waiting for 2 to 4 buttons held together on a controller (or toggled manually).
    Capture {
        /// True when explicitly capturing every controller button (including A/B/D-pad).
        listening: bool,
        /// Union of buttons held during the current controller chord gesture.
        peak: u32,
        /// Whether a controller chord gesture is in progress (so releasing advances).
        saw_down: bool,
        /// Manual button mask toggled via controller, remote, mouse, touch, or keyboard.
        picked: u32,
        /// Buttons already held when Capture opened (ignored until released).
        baseline: u32,
        /// Validation refusal shown to the player.
        error: Option<&'static str>,
    },
    /// Choosing what the PC receives for `buttons`.
    ChooseTarget {
        buttons: u32,
        target: Target,
        error: Option<&'static str>,
    },
}

/// Interactive state for `Screen::ButtonCombos`.
pub(super) struct Editor {
    step: Step,
    /// True while testing saved combinations with a controller so tested buttons (including A/B/D-pad)
    /// never navigate away from the page or click Remove.
    testing: bool,
    /// Live recognition gate for the test line at the bottom of the page.
    test_gate: Gate,
    /// Last recognised combination: `(buttons_mask, target, still_held, at)`.
    last_recognised: Option<(u32, Target, bool, Instant)>,
    /// Epoch for converting `Instant` into `Gate` milliseconds.
    clock_start: Instant,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            step: Step::Idle,
            testing: false,
            test_gate: Gate::new(),
            last_recognised: None,
            clock_start: Instant::now(),
        }
    }
}

impl Editor {
    /// True while actively listening for arbitrary controller buttons, mid-chord, or testing saved
    /// combinations, so tested buttons never navigate away from the page.
    pub(super) fn capturing(&self) -> bool {
        self.testing
            || matches!(
                self.step,
                Step::Capture {
                    listening: true,
                    ..
                } | Step::Capture { saw_down: true, .. }
            )
    }

    /// Cancels an in-progress Add flow or live test capture; returns true if either was active.
    pub(super) fn cancel(&mut self) -> bool {
        if self.testing {
            self.testing = false;
            return true;
        }
        if self.step == Step::Idle {
            return false;
        }
        self.step = Step::Idle;
        true
    }

    /// Resets transient capture and test state when leaving the page.
    pub(super) fn reset(&mut self) {
        self.step = Step::Idle;
        self.testing = false;
        self.test_gate = Gate::new();
        self.last_recognised = None;
    }

    #[cfg(test)]
    pub(super) fn demo_recognise(&mut self, buttons: u32, target: Target) {
        self.last_recognised = Some((buttons, target, true, Instant::now()));
    }

    #[cfg(test)]
    pub(super) fn demo_start_add(&mut self, picked: u32) {
        self.step = Step::Capture {
            listening: false,
            peak: 0,
            saw_down: false,
            picked,
            baseline: 0,
            error: None,
        };
    }

    fn now_ms(&self, now: Instant) -> u64 {
        now.saturating_duration_since(self.clock_start).as_millis() as u64
    }
}

/// Detects controller-specific back-paddle names from the connected pads (Steam Deck / Steam
/// Controller → L4/R4/L5/R5; Xbox Elite → P1–P4; otherwise neutral Paddle 1–4).
fn paddle_names_of(pads: &PadsView) -> PaddleNames {
    pads.pads
        .iter()
        .map(|p| PaddleNames::of_key_and_name(&p.key, &p.name))
        .find(|n| *n != PaddleNames::Neutral)
        .unwrap_or(PaddleNames::Neutral)
}

/// Reads the union of currently held physical buttons (in Moonlight flags) across all connected pads.
fn live_buttons_ml(pads: &PadsView) -> u32 {
    let sdl = pads
        .pads
        .iter()
        .filter_map(|p| p.read_raw.as_ref())
        .fold(0u32, |mask, read| mask | read().0);
    sdl_mask_to_moonlight(sdl)
}

/// Formats `Target` in the controller's style and back-paddle names, translating English labels.
fn target_label(
    target: Target,
    style: nightjar_policy::input_glyphs::Style,
    paddles: PaddleNames,
) -> &'static str {
    tr(target.label_for(style, paddles))
}

/// Compact pill badge used for captured chords and quick target buttons.
fn chord_pill(ui: &mut Ui, text_str: &str, fill: Color32, ink: Color32) {
    egui::Frame::NONE
        .fill(fill)
        .corner_radius(CornerRadius::same(radius::SMALL))
        .inner_margin(egui::Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text_str)
                    .font(semibold(text::BODY))
                    .color(ink),
            );
        });
}

impl Launcher {
    pub(super) fn button_combos_capturing(&self) -> bool {
        self.screen == Screen::ButtonCombos && self.button_combos_editor.capturing()
    }

    fn reserved_button_combos(&self) -> Reserved {
        let menu = sdl_mask_to_moonlight(menu_combo_mask(
            self.settings.gamepad_menu_combo,
            self.settings.gamepad_quit_combo,
        ));
        let menu_also = sdl_mask_to_moonlight(menu_also_mask(
            self.settings.gamepad_menu_combo,
            self.settings.gamepad_quit_combo,
        ));
        let quit = sdl_mask_to_moonlight(quit_mask(self.settings.gamepad_quit_combo));
        let pad_shortcuts = self.pad_shortcuts.as_ref().map_or(0, |p| p.mask());
        Reserved {
            menu,
            menu_also,
            quit,
            pad_shortcuts,
        }
    }

    pub(super) fn button_combos_page(
        &mut self,
        ui: &mut Ui,
        pads: &PadsView,
        commands: &mut Vec<Command>,
    ) {
        let style: nightjar_policy::input_glyphs::Style = crate::glyphs::Style::of(pads).into();
        let paddles = paddle_names_of(pads);
        let reserved = self.reserved_button_combos();
        let before = PadCombos::parse_lenient(&self.settings.controller_button_combos);
        let mut combos = before.clone();
        let live_ml = live_buttons_ml(pads);
        let now = Instant::now();
        let mut focus_after: Option<String> = None;

        // Advance live capture or live test gate from connected controllers.
        match &mut self.button_combos_editor.step {
            Step::Capture {
                listening,
                peak,
                saw_down,
                baseline,
                error,
                ..
            } => {
                *baseline &= live_ml;
                let fresh = live_ml & !*baseline;
                let non_nav = fresh & !NAV_BUTTONS_ML;
                let start_or_continue = if *listening || *saw_down {
                    fresh != 0
                } else {
                    // Without explicit listening mode, holding 2+ non-navigation buttons (e.g. two
                    // paddles or LB+RB) captures automatically without blocking D-pad / A / B nav.
                    non_nav.count_ones() >= 2
                };
                if start_or_continue {
                    *saw_down = true;
                    *peak |= fresh;
                    *error = None;
                    ui.ctx().request_repaint();
                } else if *saw_down && *peak != 0 {
                    let captured = *peak;
                    match combos.validate(captured, reserved) {
                        Ok(mask) => {
                            self.button_combos_editor.step = Step::ChooseTarget {
                                buttons: mask,
                                target: Target::Guide,
                                error: None,
                            };
                            focus_after = Some("combo-quick-target:0".into());
                        }
                        Err(reason) => {
                            *peak = 0;
                            *saw_down = false;
                            *error = Some(reason.message());
                        }
                    }
                    ui.ctx().request_repaint();
                }
            }
            Step::Idle => {
                let rules = combos.rules();
                if !rules.is_empty() {
                    let ms = self.button_combos_editor.now_ms(now);
                    let step = self
                        .button_combos_editor
                        .test_gate
                        .step(live_ml, &rules, ms);
                    let _ = self.button_combos_editor.test_gate.tick(&rules, ms);
                    let out = self.button_combos_editor.test_gate.output(live_ml);
                    if let Some(flag) = step.activated
                        && let Some(entry) = combos.entries().iter().find(|e| {
                            e.target.wire_flag() == flag
                                && ((live_ml & e.buttons) == e.buttons || out.injected == flag)
                        })
                    {
                        self.button_combos_editor.last_recognised =
                            Some((entry.buttons, entry.target, out.injected != 0, now));
                    } else if let Some((_, target, held, at)) =
                        &mut self.button_combos_editor.last_recognised
                    {
                        *held = (out.injected & target.wire_flag()) != 0;
                        if *held {
                            *at = now;
                        }
                    }
                    if live_ml != 0 || self.button_combos_editor.test_gate.due_in(ms).is_some() {
                        ui.ctx().request_repaint();
                    }
                } else {
                    self.button_combos_editor.test_gate = Gate::new();
                    self.button_combos_editor.last_recognised = None;
                }
            }
            Step::ChooseTarget { .. } => {}
        }

        let mut remove_index: Option<usize> = None;
        let mut next_step: Option<Step> = None;
        let mut save_entry: Option<(u32, Target)> = None;

        column(ui, SETTINGS_W, |ui| {
            ui.label(
                RichText::new(tr(RULE_TEXT))
                    .font(regular(text::BODY))
                    .color(*ON_SURFACE_VARIANT),
            );
            ui.add_space(crate::theme::plugin_metrics::gap(space::M));

            // 1. Saved combinations list.
            if combos.entries().is_empty() {
                egui::Frame::NONE
                    .fill(*SURFACE_HIGH)
                    .stroke(Stroke::new(1.0, *OUTLINE_VARIANT))
                    .corner_radius(CornerRadius::same(radius::PANEL))
                    .inner_margin(egui::Margin::same(space::M as i8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(tr(EMPTY_TEXT))
                                .font(regular(text::BODY))
                                .color(*ON_SURFACE_VARIANT),
                        );
                    });
            } else {
                for (index, entry) in combos.entries().iter().enumerate() {
                    let chord = format_buttons_for(entry.buttons, style, paddles);
                    let target = target_label(entry.target, style, paddles);
                    let title = format!("{chord} → {target}");
                    let hint = if entry.target.needs_steam_controller() {
                        QUICK_ACCESS_NOTE
                    } else {
                        ""
                    };
                    let btn = row(ui, &title, hint, |ui| {
                        let remove = quiet_button(ui, "Remove");
                        name_for_readers(ui, &remove, &title, en("Remove"));
                        if remove.clicked() {
                            remove_index = Some(index);
                        }
                        remove
                    });
                    self.focus_item(&btn, &format!("combo-remove:{index}"), index == 0);
                }
            }

            ui.add_space(crate::theme::plugin_metrics::gap(space::M));

            // 2. Add combination flow (inline card for controller, remote, mouse and touch).
            match self.button_combos_editor.step {
                Step::Idle => {
                    let can_add = combos.entries().len() < MAX_COMBOS;
                    let add = ui
                        .add_enabled_ui(can_add, |ui| primary_button(ui, "Add combination"))
                        .inner;
                    name_for_readers(ui, &add, "Add combination", "");
                    self.focus_item(&add, "combo-add", combos.entries().is_empty());
                    if add.clicked() {
                        next_step = Some(Step::Capture {
                            listening: false,
                            peak: 0,
                            saw_down: false,
                            picked: 0,
                            baseline: live_ml,
                            error: None,
                        });
                        focus_after = Some("combo-pick:0".into());
                    }
                }
                Step::Capture {
                    mut listening,
                    mut peak,
                    mut saw_down,
                    mut picked,
                    mut baseline,
                    mut error,
                } => {
                    egui::Frame::NONE
                        .fill(*SURFACE_HIGH)
                        .stroke(Stroke::new(1.0, *OUTLINE_VARIANT))
                        .corner_radius(CornerRadius::same(radius::PANEL))
                        .inner_margin(egui::Margin::same(space::M as i8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(tr("Add combination"))
                                    .font(semibold(text::TITLE))
                                    .color(*ON_SURFACE),
                            );
                            ui.add_space(space::XS);
                            ui.label(
                                RichText::new(tr(if listening {
                                    LISTENING_PROMPT
                                } else {
                                    HOLD_PROMPT
                                }))
                                .font(regular(text::BODY))
                                .color(*ON_SURFACE_VARIANT),
                            );
                            ui.add_space(space::S);

                            let shown_mask = if peak != 0 { peak } else { picked };
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(space::S, space::XS);
                                if shown_mask == 0 {
                                    chord_pill(
                                        ui,
                                        tr("Waiting for buttons…"),
                                        *SURFACE_HIGHEST,
                                        *ON_SURFACE_VARIANT,
                                    );
                                } else {
                                    let label = format_buttons_for(shown_mask, style, paddles);
                                    chord_pill(ui, &label, *MOON_CONTAINER, *ON_MOON_CONTAINER);
                                }
                                let listen_label = if listening {
                                    tr("Stop holding")
                                } else {
                                    tr("Hold on controller")
                                };
                                let listen_btn = button_with(
                                    ui,
                                    Some(egui::Id::new("combo-listen")),
                                    None,
                                    listen_label,
                                    None,
                                    if listening {
                                        Tone::Selected
                                    } else {
                                        Tone::Quiet
                                    },
                                    Size::CONTROL,
                                );
                                self.focus_item(&listen_btn, "combo-listen", false);
                                if listen_btn.clicked() {
                                    listening = !listening;
                                    peak = 0;
                                    saw_down = false;
                                    baseline = live_ml;
                                    error = None;
                                }
                            });

                            if let Some(msg) = error {
                                ui.add_space(space::XS);
                                ui.label(
                                    RichText::new(tr(msg))
                                        .font(semibold(text::CAPTION))
                                        .color(*ERROR),
                                );
                            }

                            ui.add_space(space::S);
                            ui.label(
                                RichText::new(tr("Or pick buttons"))
                                    .font(semibold(text::CAPTION))
                                    .color(*ON_SURFACE_VARIANT),
                            );
                            ui.add_space(space::XS);

                            // Pressable button chips (Quiet when unpicked, Selected when picked)
                            // reachable with controller, remote, keyboard, mouse, and touch.
                            let picked_count = picked.count_ones() as usize;
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(space::S, space::S);
                                for (i, button) in
                                    ComboButton::display_order(paddles).into_iter().enumerate()
                                {
                                    let selected = picked & button.flag() != 0;
                                    let can_toggle = selected || picked_count < MAX_BUTTONS;
                                    let label = tr(button.label_for(style, paddles));
                                    let tone = if selected {
                                        Tone::Selected
                                    } else {
                                        Tone::Quiet
                                    };
                                    let chip = ui
                                        .add_enabled_ui(can_toggle, |ui| {
                                            button_with(
                                                ui,
                                                Some(egui::Id::new(("combo-pick", i))),
                                                None,
                                                label,
                                                None,
                                                tone,
                                                Size::CONTROL,
                                            )
                                        })
                                        .inner;
                                    self.focus_item(&chip, &format!("combo-pick:{i}"), i == 0);
                                    if chip.clicked() {
                                        listening = false;
                                        if selected {
                                            picked &= !button.flag();
                                        } else {
                                            picked |= button.flag();
                                        }
                                        error = None;
                                    }
                                }
                            });

                            ui.add_space(space::M);
                            button_line(ui, |ui| {
                                let candidate = if peak != 0 { peak } else { picked };
                                let count = candidate.count_ones() as usize;
                                let next = ui
                                    .add_enabled_ui(count >= MIN_BUTTONS, |ui| {
                                        primary_button(ui, "Next")
                                    })
                                    .inner;
                                self.focus_item(&next, "combo-next", false);
                                if next.clicked() {
                                    match combos.validate(candidate, reserved) {
                                        Ok(mask) => {
                                            next_step = Some(Step::ChooseTarget {
                                                buttons: mask,
                                                target: Target::Guide,
                                                error: None,
                                            });
                                            focus_after = Some("combo-quick-target:0".into());
                                        }
                                        Err(reason) => {
                                            error = Some(reason.message());
                                        }
                                    }
                                }
                                let cancel = quiet_button(ui, "Cancel");
                                self.focus_item(&cancel, "combo-cancel", false);
                                if cancel.clicked() {
                                    next_step = Some(Step::Idle);
                                    focus_after = Some("combo-add".into());
                                }
                            });
                        });
                    if next_step.is_none() {
                        next_step = Some(Step::Capture {
                            listening,
                            peak,
                            saw_down,
                            picked,
                            baseline,
                            error,
                        });
                    }
                }
                Step::ChooseTarget {
                    buttons,
                    mut target,
                    mut error,
                } => {
                    egui::Frame::NONE
                        .fill(*SURFACE_HIGH)
                        .stroke(Stroke::new(1.0, *OUTLINE_VARIANT))
                        .corner_radius(CornerRadius::same(radius::PANEL))
                        .inner_margin(egui::Margin::same(space::M as i8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let chord = format_buttons_for(buttons, style, paddles);
                            ui.horizontal_wrapped(|ui| {
                                chord_pill(ui, &chord, *MOON_CONTAINER, *ON_MOON_CONTAINER);
                                ui.label(
                                    RichText::new("→")
                                        .font(semibold(text::TITLE))
                                        .color(*ON_SURFACE_VARIANT),
                                );
                                chord_pill(
                                    ui,
                                    target_label(target, style, paddles),
                                    *SURFACE_HIGHEST,
                                    *ON_SURFACE,
                                );
                            });
                            ui.add_space(space::S);

                            // One-tap picks for the two primary targets (Guide and Quick Access).
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(space::S, space::S);
                                for (idx, quick) in
                                    [Target::Guide, Target::QuickAccess].into_iter().enumerate()
                                {
                                    let chosen = target == quick;
                                    let chip = button_with(
                                        ui,
                                        Some(egui::Id::new(("combo-quick-target", idx))),
                                        None,
                                        target_label(quick, style, paddles),
                                        None,
                                        if chosen { Tone::Selected } else { Tone::Quiet },
                                        Size::CONTROL,
                                    );
                                    self.focus_item(
                                        &chip,
                                        &format!("combo-quick-target:{idx}"),
                                        idx == 0,
                                    );
                                    if chip.clicked() {
                                        target = quick;
                                        error = None;
                                    }
                                }
                            });
                            ui.add_space(space::S);

                            let picker = row(
                                ui,
                                "What the PC gets",
                                if target.needs_steam_controller() {
                                    QUICK_ACCESS_NOTE
                                } else {
                                    ""
                                },
                                |ui| {
                                    Combo::from_id_salt("combo-target-picker")
                                        .width(220.0)
                                        .selected_text(target_label(target, style, paddles))
                                        .show_ui(ui, |ui| {
                                            for option in Target::ALL {
                                                ui.selectable_value(
                                                    &mut target,
                                                    option,
                                                    target_label(option, style, paddles),
                                                );
                                            }
                                        })
                                        .response
                                },
                            );
                            self.focus_item(&picker, "combo-target-picker", false);

                            if let Some(msg) = error {
                                ui.add_space(space::XS);
                                ui.label(
                                    RichText::new(tr(msg))
                                        .font(semibold(text::CAPTION))
                                        .color(*ERROR),
                                );
                            }

                            ui.add_space(space::M);
                            button_line(ui, |ui| {
                                let save = primary_button(ui, "Save");
                                self.focus_item(&save, "combo-save", false);
                                if save.clicked() {
                                    save_entry = Some((buttons, target));
                                }
                                let cancel = quiet_button(ui, "Cancel");
                                self.focus_item(&cancel, "combo-target-cancel", false);
                                if cancel.clicked() {
                                    next_step = Some(Step::Idle);
                                    focus_after = Some("combo-add".into());
                                }
                            });
                        });
                    if next_step.is_none() && save_entry.is_none() {
                        next_step = Some(Step::ChooseTarget {
                            buttons,
                            target,
                            error,
                        });
                    }
                }
            }

            // 3. Live test line at the bottom of the page.
            ui.add_space(crate::theme::plugin_metrics::gap(space::L));
            egui::Frame::NONE
                .fill(*SURFACE_LOW)
                .stroke(Stroke::new(1.0, *OUTLINE_VARIANT))
                .corner_radius(CornerRadius::same(radius::PANEL))
                .inner_margin(egui::Margin::same(space::M as i8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if combos.entries().is_empty() {
                        self.button_combos_editor.testing = false;
                    }
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(tr("Test combinations"))
                                .font(semibold(text::CAPTION))
                                .color(*ON_SURFACE_VARIANT),
                        );
                        if !combos.entries().is_empty() {
                            ui.add_space(space::S);
                            let testing = self.button_combos_editor.testing;
                            let toggle = button_with(
                                ui,
                                Some(egui::Id::new("combo-test-toggle")),
                                None,
                                tr(if testing {
                                    "Stop testing"
                                } else {
                                    "Test on controller"
                                }),
                                None,
                                if testing { Tone::Selected } else { Tone::Quiet },
                                Size::CONTROL,
                            );
                            self.focus_item(&toggle, "combo-test-toggle", false);
                            if toggle.clicked() {
                                self.button_combos_editor.testing = !testing;
                                if !testing {
                                    self.button_combos_editor.step = Step::Idle;
                                }
                            }
                        }
                    });
                    ui.add_space(space::XS);
                    let recent =
                        self.button_combos_editor
                            .last_recognised
                            .filter(|(_, _, held, at)| {
                                *held || now.saturating_duration_since(*at) < RECOGNISED_HOLD
                            });
                    if let Some((buttons, target, _, _)) = recent {
                        let chord = format_buttons_for(buttons, style, paddles);
                        let target_name = target_label(target, style, paddles);
                        let line = trf("Recognised: {} → {}", &[&chord, &target_name]);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("●").font(semibold(text::BODY)).color(*OK));
                            ui.label(
                                RichText::new(&line)
                                    .font(semibold(text::BODY))
                                    .color(*ON_SURFACE),
                            );
                        });
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new("●")
                                    .font(semibold(text::BODY))
                                    .color(shade::COLOR_OFFLINE.get()),
                            );
                            ui.label(
                                RichText::new(tr(TEST_IDLE))
                                    .font(regular(text::BODY))
                                    .color(*ON_SURFACE_VARIANT),
                            );
                        });
                    }
                });
        });

        if let Some(index) = remove_index {
            combos.remove(index);
            self.button_combos_editor.last_recognised = None;
            if combos.entries().is_empty() {
                focus_after = Some("combo-add".into());
            } else {
                let next = index.min(combos.entries().len() - 1);
                focus_after = Some(format!("combo-remove:{next}"));
            }
        }
        if let Some((buttons, target)) = save_entry {
            match combos.add(buttons, target, reserved) {
                Ok(()) => {
                    self.button_combos_editor.step = Step::Idle;
                    focus_after = Some("combo-add".into());
                }
                Err(reason) => {
                    self.button_combos_editor.step = Step::ChooseTarget {
                        buttons,
                        target,
                        error: Some(reason.message()),
                    };
                }
            }
        } else if let Some(step) = next_step {
            self.button_combos_editor.step = step;
        }
        if let Some(key) = focus_after {
            self.restore_key = Some(key);
            ui.ctx().request_repaint();
        }

        if combos != before {
            self.settings.controller_button_combos = combos.encode();
            commands.push(Command::SaveSettings);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pads_view::{PadBrand, PadEntry};
    use nightjar_policy::gamepad_constants::button::{
        BACK, PADDLE1, PADDLE2, PADDLE3, PADDLE4, PLAY,
    };

    fn launcher_on_page() -> Launcher {
        let mut l = Launcher::new(
            Settings::default(),
            Profiles::default(),
            crate::shortcuts::Shortcuts::default(),
            Display {
                width: 1920,
                height: 1080,
                refresh_hz: 60.0,
                refresh_reported: true,
            },
        );
        l.screen = Screen::ButtonCombos;
        l
    }

    fn pads_with(key: &str, name: &str, sdl_buttons: u32) -> PadsView {
        PadsView {
            stream_players: None,
            pads: vec![PadEntry {
                id: 1,
                index: 0,
                key: key.into(),
                name: name.into(),
                brand: PadBrand::Xbox,
                read_raw: Some(std::sync::Arc::new(move || (sdl_buttons, [0; 6]))),
            }],
            mappings: Default::default(),
            swap_face_buttons: false,
        }
    }

    fn pads_holding(sdl_buttons: u32) -> PadsView {
        pads_with("usb:28de:1302", "Steam Controller", sdl_buttons)
    }

    fn run_frame(l: &mut Launcher, pads: &PadsView) -> Vec<Command> {
        let ctx = egui::Context::default();
        let mut cmds = Vec::new();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                l.button_combos_page(ui, pads, &mut cmds);
            });
        });
        out.textures_delta.clear();
        cmds
    }

    #[test]
    fn hold_two_paddles_captures_and_advances_to_target_picker() {
        let mut l = launcher_on_page();
        l.button_combos_editor.demo_start_add(0);
        // Before pressing buttons, chips remain reachable via controller & remote navigation.
        assert!(!l.button_combos_capturing());
        let p1_p2 = ComboButton::Paddle1.sdl_bit() | ComboButton::Paddle2.sdl_bit();
        run_frame(&mut l, &pads_holding(p1_p2));
        assert!(l.button_combos_capturing());
        run_frame(&mut l, &pads_holding(0));
        assert!(!l.button_combos_capturing());
        assert_eq!(
            l.button_combos_editor.step,
            Step::ChooseTarget {
                buttons: PADDLE1 | PADDLE2,
                target: Target::Guide,
                error: None,
            }
        );
        assert_eq!(l.restore_key.as_deref(), Some("combo-quick-target:0"));
    }

    #[test]
    fn reserved_menu_combo_is_refused_during_capture() {
        let mut l = launcher_on_page();
        l.button_combos_editor.step = Step::Capture {
            listening: true,
            peak: 0,
            saw_down: false,
            picked: 0,
            baseline: 0,
            error: None,
        };
        assert!(l.button_combos_capturing());
        let start_select = ComboButton::Start.sdl_bit() | ComboButton::Back.sdl_bit();
        run_frame(&mut l, &pads_holding(start_select));
        run_frame(&mut l, &pads_holding(0));
        match l.button_combos_editor.step {
            Step::Capture { error, .. } => {
                assert_eq!(error, Some("Already used to open the Control Center."));
            }
            other => panic!("expected refusal in Capture, got {other:?}"),
        }
        assert_eq!(l.reserved_button_combos().menu, PLAY | BACK);
    }

    #[test]
    fn test_line_recognises_saved_combination_live() {
        let mut l = launcher_on_page();
        let mut saved = PadCombos::default();
        saved
            .add(PADDLE1 | PADDLE2, Target::QuickAccess, Reserved::default())
            .unwrap();
        l.settings.controller_button_combos = saved.encode();
        let p1_p2 = ComboButton::Paddle1.sdl_bit() | ComboButton::Paddle2.sdl_bit();
        run_frame(&mut l, &pads_holding(p1_p2));
        let recognised = l.button_combos_editor.last_recognised.expect("recognised");
        assert_eq!(recognised.0, PADDLE1 | PADDLE2);
        assert_eq!(recognised.1, Target::QuickAccess);
        assert!(recognised.2, "currently held");

        // Testing mode captures controller buttons so testing face/D-pad combos never navigates.
        assert!(!l.controllers_captured());
        l.button_combos_editor.testing = true;
        assert!(l.controllers_captured());
        assert!(l.button_combos_editor.cancel());
        assert!(!l.controllers_captured());
    }

    #[test]
    fn controller_specific_paddle_names_follow_connected_pad() {
        assert_eq!(
            paddle_names_of(&pads_with("usb:28de:1302", "Steam Controller", 0)),
            PaddleNames::Steam
        );
        assert_eq!(
            paddle_names_of(&pads_with("usb:045e:0b05", "Xbox Elite Series 2", 0)),
            PaddleNames::XboxElite
        );
        assert_eq!(
            paddle_names_of(&pads_with("usb:054c:0ce6", "DualSense", 0)),
            PaddleNames::Neutral
        );
        assert_eq!(paddle_names_of(&PadsView::default()), PaddleNames::Neutral);
    }

    #[test]
    fn remove_moves_focus_to_next_row_and_last_remove_focuses_add() {
        let mut saved = PadCombos::default();
        saved
            .add(PADDLE1 | PADDLE2, Target::Guide, Reserved::default())
            .unwrap();
        saved
            .add(PADDLE3 | PADDLE4, Target::QuickAccess, Reserved::default())
            .unwrap();

        let mut l = launcher_on_page();
        l.settings.controller_button_combos = saved.encode();
        let pads = PadsView::default();
        let ctx = egui::Context::default();
        let click_at = |l: &mut Launcher, pos: egui::Pos2| {
            let mut cmds = Vec::new();
            let mut input = egui::RawInput::default();
            input.events.push(egui::Event::PointerMoved(pos));
            input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            });
            let mut out = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    l.button_combos_page(ui, &pads, &mut cmds);
                });
            });
            out.textures_delta.clear();
            let mut input2 = egui::RawInput::default();
            input2.events.push(egui::Event::PointerMoved(pos));
            input2.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
            let mut out2 = ctx.run_ui(input2, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    l.button_combos_page(ui, &pads, &mut cmds);
                });
            });
            out2.textures_delta.clear();
        };

        // Render once with AccessKit enabled to find the first Remove button's bounds.
        ctx.enable_accesskit();
        let find_remove = |l: &mut Launcher| -> egui::Pos2 {
            let mut cmds = Vec::new();
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    l.button_combos_page(ui, &pads, &mut cmds);
                });
            });
            out.textures_delta.clear();
            let update = out.platform_output.accesskit_update.expect("accesskit");
            let (_, node) = update
                .nodes
                .iter()
                .find(|(_, n)| n.description() == Some("Remove"))
                .expect("Remove button");
            let b = node.bounds().expect("bounds");
            egui::pos2(((b.x0 + b.x1) * 0.5) as f32, ((b.y0 + b.y1) * 0.5) as f32)
        };

        let first_pos = find_remove(&mut l);
        click_at(&mut l, first_pos);
        assert_eq!(l.restore_key.as_deref(), Some("combo-remove:0"));
        assert_eq!(
            PadCombos::parse_lenient(&l.settings.controller_button_combos)
                .entries()
                .len(),
            1
        );

        let last_pos = find_remove(&mut l);
        click_at(&mut l, last_pos);
        assert_eq!(l.restore_key.as_deref(), Some("combo-add"));
        assert!(
            PadCombos::parse_lenient(&l.settings.controller_button_combos)
                .entries()
                .is_empty()
        );
    }
}
