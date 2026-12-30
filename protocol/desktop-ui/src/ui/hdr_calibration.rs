//! Full-screen interactive 3-step HDR display calibration HUD (`Screen::HdrCalibration`).
//!
//! Draws a minimal translucent control bar pinned to the bottom of the window so the
//! centered PQ/scRGB test pattern rendered underneath by SDL3 remains unobstructed.
//! Navigable by controller (D-pad / stick, LB/RB coarse, A next/save, B back, X reset),
//! keyboard (Arrows, Shift+Arrows / PageUp / PageDown coarse, Enter, Escape, R), and
//! mouse/touch controls.

use nightjar_policy::hdr_calibration::{CalibrationStep, format_volume_summary};

use super::*;

/// Notice shown under the calibration badge when true HDR output is not active.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HdrCalibrationNotice {
    /// True HDR10 / scRGB output is active (no SDR preview fallback notice).
    #[default]
    None,
    /// Desktop / compositor HDR output is off in OS display settings.
    OsHdrOff,
    /// Direct Linux tty/KMS HDR output is unavailable (display EDID lacks PQ, no 10-bit +
    /// overlay plane available, or forced GPU renderer blocked on KMS).
    KmsHdrUnavailable,
    /// The TV has no HDR10, or did not say that it has.
    TvWithoutHdr,
    /// The TV's HDR picture could not start, or stopped.
    TvHdrFailed,
}

/// Picks the SDR-preview fallback notice from whether HDR output is active and whether Nightjar
/// is running straight to the display over Linux KMS (`kms::active()`).
#[must_use]
pub const fn calibration_notice(output_hdr: bool, kms_active: bool) -> HdrCalibrationNotice {
    if output_hdr {
        HdrCalibrationNotice::None
    } else if kms_active {
        HdrCalibrationNotice::KmsHdrUnavailable
    } else {
        HdrCalibrationNotice::OsHdrOff
    }
}

/// The notice the page shows. An LG TV (`tv`) has no system setting that turns HDR on, and one that has
/// not said why there is no HDR picture yet is still about to show it.
const fn shown_notice(
    output_hdr: bool,
    notice: HdrCalibrationNotice,
    tv: bool,
) -> HdrCalibrationNotice {
    match notice {
        _ if output_hdr => HdrCalibrationNotice::None,
        HdrCalibrationNotice::OsHdrOff if tv => HdrCalibrationNotice::TvHdrFailed,
        HdrCalibrationNotice::None if !tv => HdrCalibrationNotice::OsHdrOff,
        notice => notice,
    }
}

/// Translated notice copy for `notice`, or `None` when true HDR output is active.
pub fn notice_text(notice: HdrCalibrationNotice) -> Option<&'static str> {
    match notice {
        HdrCalibrationNotice::None => None,
        HdrCalibrationNotice::OsHdrOff => Some(tr(
            "HDR output is off on this display — showing SDR preview. Turn on HDR in your OS display settings for accurate clip patterns.",
        )),
        HdrCalibrationNotice::KmsHdrUnavailable => Some(tr(
            "Direct KMS HDR output is unavailable on this display — showing SDR preview. Check that the display supports HDR10 (PQ) and use the Automatic or OpenGL renderer.",
        )),
        HdrCalibrationNotice::TvWithoutHdr => Some(tr(
            "Nightjar found no HDR10 on this TV, so you only see a preview.",
        )),
        HdrCalibrationNotice::TvHdrFailed => Some(tr(
            "HDR couldn’t be started right now, so you only see a preview. Go back and open this page again.",
        )),
    }
}

/// The words over the test pattern, in every look.
const HUD_INK: Color32 = design_tokens::SURFACE_HUD_LABEL;

impl Launcher {
    /// Initializes an interactive calibration session for the current display and opens the
    /// full-screen calibration page.
    pub fn open_hdr_calibration(&mut self) {
        if !(crate::platform_hooks::hooks().hdr_calibration_supported)() {
            return;
        }
        let existing = self.hdr_calibration_store.get(&self.current_display_id);
        self.hdr_calibration = nightjar_policy::hdr_calibration::CalibrationSession::new(existing);
        self.open(Screen::HdrCalibration);
    }

    /// Full-screen calibration overlay: handles keyboard/controller stepping and paints the
    /// translucent step header + bottom control strip over the SDL3 HDR test pattern.
    pub(super) fn hdr_calibration_overlay(
        &mut self,
        ctx: &egui::Context,
        commands: &mut Vec<Command>,
    ) {
        let slider_id_key = Id::unique("hdr-cal-slider-id");
        let focused = ctx.memory(|m| m.focused());
        let slider_id = ctx.data(|d| d.get_temp::<Id>(slider_id_key));
        // When a HUD button (Cancel / Previous / Reset step / Clear saved / Next / Save) holds
        // keyboard focus, let that button handle Enter/Space alone instead of double-firing with
        // the global step-advance shortcut.
        let button_focused = focused.is_some() && focused != slider_id;
        let mut fine_delta = 0i32;
        let mut coarse_delta = 0i32;
        let mut activate = false;
        let mut back = false;
        let mut reset = false;
        let tv = self.tv;
        // Consume handled calibration keys before drawing HUD widgets so arrows never fight
        // `egui::Slider` and global Enter/Space never double-fires on buttons.
        ctx.input_mut(|i| {
            let shift = i.modifiers.shift;
            i.events.retain(|event| {
                let egui::Event::Key {
                    key, pressed: true, ..
                } = event
                else {
                    return true;
                };
                match key {
                    Key::ArrowLeft | Key::Minus => {
                        if shift {
                            coarse_delta -= 1;
                        } else {
                            fine_delta -= 1;
                        }
                        false
                    }
                    Key::ArrowRight | Key::Plus | Key::Equals => {
                        if shift {
                            coarse_delta += 1;
                        } else {
                            fine_delta += 1;
                        }
                        false
                    }
                    Key::ArrowDown | Key::PageDown => {
                        coarse_delta -= 1;
                        false
                    }
                    Key::ArrowUp | Key::PageUp => {
                        coarse_delta += 1;
                        false
                    }
                    Key::Enter | Key::Space if !button_focused => {
                        activate = true;
                        false
                    }
                    Key::Escape | Key::Backspace => {
                        back = true;
                        false
                    }
                    Key::R | Key::F2 => {
                        reset = true;
                        false
                    }
                    // Select held on a TV's remote, which has no X.
                    Key::F if tv => {
                        reset = true;
                        false
                    }
                    _ => true,
                }
            });
        });
        if fine_delta != 0 || coarse_delta != 0 {
            // egui has read the arrows already: they change the value, not which button Enter presses.
            ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        }
        if fine_delta != 0 {
            self.hdr_calibration.step_fine(fine_delta);
            ctx.request_repaint();
        }
        if coarse_delta != 0 {
            self.hdr_calibration.step_coarse(coarse_delta);
            ctx.request_repaint();
        }
        if reset {
            self.hdr_calibration.reset_current();
            ctx.request_repaint();
        }
        let mut save_and_close = false;
        let mut clear_saved = false;
        let mut exit_calibration = false;

        if activate {
            if !self.hdr_calibration.next_step() {
                save_and_close = true;
            }
            ctx.request_repaint();
        } else if back {
            if !self.hdr_calibration.prev_step() {
                exit_calibration = true;
            }
            ctx.request_repaint();
        }

        let step = self.hdr_calibration.step;
        let volume = self.hdr_calibration.volume();
        let pattern = self.hdr_calibration.pattern();
        let has_saved = self
            .hdr_calibration_store
            .get(&self.current_display_id)
            .is_some();

        let (step_title, instruction, readout, pq10) = match step {
            CalibrationStep::MinLuminance => (
                tr("Step 1 of 3 — Minimum luminance"),
                tr(
                    "Adjust until the inner dark pattern barely disappears into the black background (0.000 nits on OLED).",
                ),
                trf("{} nits", &[&format!("{:.3}", volume.min_nits())]),
                pattern.outer_patch.pq10,
            ),
            CalibrationStep::PeakLuminance => (
                tr("Step 2 of 3 — Peak luminance"),
                tr("Raise until the inner pattern disappears into the centered white square."),
                trf("{} nits", &[&volume.peak_nits]),
                pattern.outer_patch.pq10,
            ),
            CalibrationStep::MaxFullFrame => (
                tr("Step 3 of 3 — Full-frame brightness"),
                tr("Adjust until the inner pattern disappears into the full-screen white field."),
                trf("{} nits", &[&volume.max_fall_nits]),
                pattern.outer_patch.pq10,
            ),
        };

        // As everything that stays over a picture: flat, translucent and readable on any of it.
        let hud = |pad: Margin| {
            Frame::NONE
                .fill(design_tokens::SURFACE_HUD_FILL)
                .stroke(if high_contrast() {
                    Stroke::new(2.0, HUD_INK)
                } else {
                    Stroke::new(1.0, design_tokens::SURFACE_HUD_RIM)
                })
                .corner_radius(CornerRadius::same(radius::PANEL))
                .inner_margin(pad)
        };
        let muted = |words: &str| {
            RichText::new(words)
                .font(regular(text::LABEL))
                .color(if high_contrast() {
                    HUD_INK
                } else {
                    HUD_INK.gamma_multiply(0.78)
                })
        };
        let display_label = if self.current_display_name.is_empty() {
            tr("Current display").to_owned()
        } else {
            self.current_display_name.clone()
        };

        // Top-left compact badge: display name + SDR preview warning when OS HDR is off.
        egui::Area::new(Id::unique("hdr-cal-top"))
            .anchor(Align2::LEFT_TOP, vec2(20.0, 20.0))
            .show(ctx, |ui| {
                hud(Margin::symmetric(18, 12)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(tr("HDR display calibration"))
                                .font(semibold(text::BODY))
                                .color(HUD_INK),
                        );
                        ui.label(muted(&display_label));
                    });
                    let notice = shown_notice(
                        self.hdr_calibration_output_hdr,
                        self.hdr_calibration_notice,
                        tv && !self.apple_tv,
                    );
                    if let Some(text) = notice_text(notice) {
                        ui.add_space(4.0);
                        ui.label(RichText::new(text).font(regular(text::LABEL)).color(*WARN));
                    }
                });
            });

        // Bottom floating control bar leaving the central pattern completely unobstructed.
        egui::Area::new(Id::unique("hdr-cal-bottom"))
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -24.0))
            .show(ctx, |ui| {
                hud(Margin::symmetric(20, 16))
                    .show(ui, |ui| {
                        ui.set_max_width(780.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(step_title)
                                    .font(semibold(text::CARD_TITLE))
                                    .color(HUD_INK),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    muted(&trf("PQ 10-bit: {}", &[&pq10])),
                                );
                                ui.add_space(10.0);
                                ui.label(
                                    RichText::new(&readout)
                                        .font(semibold(text::CARD_TITLE))
                                        .color(HUD_INK),
                                );
                            });
                        });
                        ui.add_space(4.0);
                        ui.label(
                            muted(instruction),
                        );
                        ui.add_space(10.0);
                        let (lo, hi) = self.hdr_calibration.current_bounds();
                        let mut raw = self.hdr_calibration.current_raw();
                        ui.horizontal(|ui| {
                            if button(ui, None, "−−", Tone::Quiet, Size::CONTROL).clicked() {
                                self.hdr_calibration.step_coarse(-1);
                            }
                            if button(ui, None, "−", Tone::Quiet, Size::CONTROL).clicked() {
                                self.hdr_calibration.step_fine(-1);
                            }
                            let slider = ui.add(
                                egui::Slider::new(&mut raw, lo..=hi)
                                    .show_value(false)
                                    .trailing_fill(true),
                            );
                            ctx.data_mut(|d| d.insert_temp(slider_id_key, slider.id));
                            if slider.changed() {
                                self.hdr_calibration.set_current_raw(raw);
                            }
                            if button(ui, None, "+", Tone::Quiet, Size::CONTROL).clicked() {
                                self.hdr_calibration.step_fine(1);
                            }
                            if button(ui, None, "++", Tone::Quiet, Size::CONTROL).clicked() {
                                self.hdr_calibration.step_coarse(1);
                            }
                        });
                        ui.add_space(10.0);
                        let back_label = if step == CalibrationStep::MinLuminance {
                            en("Cancel")
                        } else {
                            en("Previous")
                        };
                        let next_label = if step == CalibrationStep::MaxFullFrame {
                            en("Save calibration")
                        } else {
                            en("Next")
                        };
                        ui.horizontal(|ui| {
                            let back_btn = quiet_button(ui, back_label);
                            #[cfg(test)]
                            ctx.data_mut(|d| {
                                d.insert_temp(Id::unique("hdr-cal-back-id"), back_btn.id)
                            });
                            if back_btn.clicked() && !self.hdr_calibration.prev_step() {
                                exit_calibration = true;
                            }
                            let reset_btn = quiet_button(ui, "Reset step");
                            #[cfg(test)]
                            ctx.data_mut(|d| {
                                d.insert_temp(Id::unique("hdr-cal-reset-id"), reset_btn.id)
                            });
                            if reset_btn.clicked() {
                                self.hdr_calibration.reset_current();
                            }
                            if has_saved && quiet_button(ui, "Clear saved").clicked() {
                                clear_saved = true;
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let next_btn = primary_button(ui, next_label);
                                #[cfg(test)]
                                ctx.data_mut(|d| {
                                    d.insert_temp(Id::unique("hdr-cal-next-id"), next_btn.id)
                                });
                                if next_btn.clicked() && !self.hdr_calibration.next_step() {
                                    save_and_close = true;
                                }
                                ui.add_space(12.0);
                                ui.label(
                                    muted(&format_volume_summary(volume)),
                                );
                            });
                        });
                        ui.add_space(6.0);
                        if tv && self.input_source == crate::input_source::InputSource::Remote {
                            let remote = self.input_source;
                            ui.horizontal_wrapped(|ui| {
                                ui.label(muted("← −   → +   ↑ ++   ↓ −−"));
                                for (keys, action) in [
                                    (remote.go(false), next_label),
                                    (remote.back(false), back_label),
                                    (remote.more(false), en("Reset step")),
                                ] {
                                    crate::glyphs::show(ui, &keys);
                                    ui.label(muted(tr(action)));
                                }
                            });
                        } else {
                            ui.label(
                                muted(tr("Left/Right: fine adjust • Up/Down or LB/RB: coarse adjust • Enter/A: next or save • Esc/B: back • R/X: reset")),
                            );
                        }
                    });
            });

        if save_and_close {
            let vol = self.hdr_calibration.volume();
            self.hdr_calibration_store.set(
                &self.current_display_id,
                &self.current_display_name,
                vol,
            );
            commands.push(Command::SaveHdrCalibration(vol));
            self.leave_subpage();
        } else if clear_saved {
            self.hdr_calibration_store.remove(&self.current_display_id);
            commands.push(Command::ClearHdrCalibration);
            self.leave_subpage();
        } else if exit_calibration {
            self.leave_subpage();
        }
    }
}

/// Summary text shown beside the "HDR display calibration" action row in Settings → Video.
pub(super) fn summary_for_display(
    store: &nightjar_policy::hdr_calibration::CalibrationStore,
    display_id: &str,
) -> String {
    match store.get(display_id) {
        Some(vol) => format_volume_summary(vol),
        None => tr("Not calibrated").to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Profiles, Settings};
    use crate::stream_types::Display;
    use nightjar_policy::hdr_calibration::HdrCalibrationVolume;

    #[test]
    fn summary_formats_saved_and_uncalibrated_displays() {
        let mut store = nightjar_policy::hdr_calibration::CalibrationStore::default();
        assert_eq!(summary_for_display(&store, "external:tv"), "Not calibrated");
        store.set(
            "external:tv",
            "OLED TV",
            HdrCalibrationVolume {
                min_millinits: 0,
                peak_nits: 1400,
                max_fall_nits: 350,
            },
        );
        assert_eq!(
            summary_for_display(&store, "external:tv"),
            "0.000 / 1400 / 350 nits"
        );
    }

    #[test]
    fn open_hdr_calibration_loads_saved_display_volume_and_sets_screen() {
        let mut launcher = Launcher::new(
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
        launcher.current_display_id = "external:oled".into();
        launcher.current_display_name = "OLED TV".into();
        let saved = HdrCalibrationVolume {
            min_millinits: 5,
            peak_nits: 1600,
            max_fall_nits: 420,
        };
        launcher
            .hdr_calibration_store
            .set("external:oled", "OLED TV", saved);
        launcher.open_hdr_calibration();
        assert_eq!(launcher.screen, Screen::HdrCalibration);
        assert_eq!(launcher.hdr_calibration.volume(), saved);
        assert_eq!(launcher.hdr_calibration.step, CalibrationStep::MinLuminance);
    }

    fn run_overlay_frame(
        ctx: &egui::Context,
        launcher: &mut Launcher,
        events: Vec<egui::Event>,
    ) -> Vec<Command> {
        let mut commands = Vec::new();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            let ctx = ui.ctx();
            if launcher.tv {
                launcher.keep_tv_focus(ctx, ctx.memory(|m| m.focused()));
            }
            launcher.hdr_calibration_overlay(ctx, &mut commands);
        });
        out.textures_delta.clear();
        commands
    }

    fn key_press(key: Key) -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]
    }

    #[test]
    fn enter_and_arrows_never_double_fire_with_focused_hud_widgets() {
        let ctx = egui::Context::default();
        let mut launcher = Launcher::new(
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
        launcher.current_display_id = "external:oled".into();
        launcher.current_display_name = "OLED TV".into();
        launcher.open_hdr_calibration();

        // Initial layout pass with no focus.
        run_overlay_frame(&ctx, &mut launcher, vec![]);
        assert_eq!(launcher.hdr_calibration.step, CalibrationStep::MinLuminance);

        // Single Enter with no focused button advances exactly one step (Step 1 -> Step 2).
        run_overlay_frame(&ctx, &mut launcher, key_press(Key::Enter));
        assert_eq!(
            launcher.hdr_calibration.step,
            CalibrationStep::PeakLuminance
        );

        // Focus the slider and press ArrowRight: must apply exact policy fine step (+10 nits on
        // Step 2: 1000 -> 1010), never overwritten by egui::Slider's own keyboard stepping.
        let slider_id = ctx
            .data(|d| d.get_temp::<Id>(Id::unique("hdr-cal-slider-id")))
            .expect("slider id recorded");
        ctx.memory_mut(|m| m.request_focus(slider_id));
        run_overlay_frame(&ctx, &mut launcher, vec![]);
        assert_eq!(ctx.memory(|m| m.focused()), Some(slider_id));
        run_overlay_frame(&ctx, &mut launcher, key_press(Key::ArrowRight));
        assert_eq!(launcher.hdr_calibration.volume().peak_nits, 1010);

        // Focus "Next" button and press Enter: must advance exactly one step (Step 2 -> Step 3),
        // never double-firing into save-and-close.
        let next_id = ctx
            .data(|d| d.get_temp::<Id>(Id::unique("hdr-cal-next-id")))
            .expect("next button id recorded");
        ctx.memory_mut(|m| m.request_focus(next_id));
        run_overlay_frame(&ctx, &mut launcher, vec![]);
        assert_eq!(ctx.memory(|m| m.focused()), Some(next_id));
        let cmds = run_overlay_frame(&ctx, &mut launcher, key_press(Key::Enter));
        assert_eq!(launcher.hdr_calibration.step, CalibrationStep::MaxFullFrame);
        assert_eq!(launcher.screen, Screen::HdrCalibration);
        assert!(
            cmds.is_empty(),
            "must not double-fire into SaveHdrCalibration"
        );

        // Raise MaxFullFrame (400 -> 410), focus "Reset step", and press Enter: must reset
        // MaxFullFrame back to 400 WITHOUT saving or closing calibration.
        run_overlay_frame(&ctx, &mut launcher, key_press(Key::ArrowRight));
        assert_eq!(launcher.hdr_calibration.volume().max_fall_nits, 410);
        let reset_id = ctx
            .data(|d| d.get_temp::<Id>(Id::unique("hdr-cal-reset-id")))
            .expect("reset button id recorded");
        ctx.memory_mut(|m| m.request_focus(reset_id));
        run_overlay_frame(&ctx, &mut launcher, vec![]);
        assert_eq!(ctx.memory(|m| m.focused()), Some(reset_id));
        let cmds = run_overlay_frame(&ctx, &mut launcher, key_press(Key::Enter));
        assert_eq!(launcher.hdr_calibration.volume().max_fall_nits, 400);
        assert_eq!(launcher.screen, Screen::HdrCalibration);
        assert!(cmds.is_empty(), "Reset step must not save or close");

        // On Step 1, focusing "Cancel" and pressing Enter must exit calibration without advancing
        // or saving.
        launcher.open_hdr_calibration();
        run_overlay_frame(&ctx, &mut launcher, vec![]);
        let cancel_id = ctx
            .data(|d| d.get_temp::<Id>(Id::unique("hdr-cal-back-id")))
            .expect("cancel button id recorded");
        ctx.memory_mut(|m| m.request_focus(cancel_id));
        run_overlay_frame(&ctx, &mut launcher, vec![]);
        assert_eq!(ctx.memory(|m| m.focused()), Some(cancel_id));
        let cmds = run_overlay_frame(&ctx, &mut launcher, key_press(Key::Enter));
        assert_ne!(launcher.screen, Screen::HdrCalibration);
        assert!(cmds.is_empty(), "Cancel must not save");
    }

    #[test]
    fn a_controller_adjusts_and_advances_as_the_page_says() {
        let ctx = egui::Context::default();
        let mut launcher = Launcher::new(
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
        launcher.open_hdr_calibration();
        run_overlay_frame(&ctx, &mut launcher, vec![]);
        let press = |launcher: &mut Launcher, key| {
            let events = launcher.controller_key(&ctx, key);
            run_overlay_frame(&ctx, launcher, events)
        };
        // A goes on to the next step, not to the first button of the strip.
        press(&mut launcher, Key::Enter);
        assert_eq!(
            launcher.hdr_calibration.step,
            CalibrationStep::PeakLuminance
        );
        press(&mut launcher, Key::ArrowRight);
        press(&mut launcher, Key::ArrowRight);
        assert_eq!(launcher.hdr_calibration.volume().peak_nits, 1020);
        press(&mut launcher, Key::Enter);
        assert_eq!(launcher.hdr_calibration.step, CalibrationStep::MaxFullFrame);
        press(&mut launcher, Key::Escape);
        assert_eq!(
            launcher.hdr_calibration.step,
            CalibrationStep::PeakLuminance
        );
        // With a button focused by Tab, the arrows leave Enter on that button.
        let next = ctx
            .data(|d| d.get_temp::<Id>(Id::unique("hdr-cal-next-id")))
            .expect("next button id recorded");
        ctx.memory_mut(|m| m.request_focus(next));
        run_overlay_frame(&ctx, &mut launcher, vec![]);
        run_overlay_frame(&ctx, &mut launcher, key_press(Key::ArrowLeft));
        assert_eq!(ctx.memory(|m| m.focused()), Some(next));
    }

    fn tv_calibration(ctx: &egui::Context) -> Launcher {
        let mut launcher = Launcher::new(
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
        // Open before setting the TV layout, which otherwise means webOS on test machines.
        launcher.open_hdr_calibration();
        launcher.tv = true;
        run_overlay_frame(ctx, &mut launcher, vec![]);
        launcher
    }

    #[test]
    fn a_tv_leaves_a_controllers_a_to_the_calibration() {
        let ctx = egui::Context::default();
        let mut launcher = tv_calibration(&ctx);
        for step in [
            CalibrationStep::PeakLuminance,
            CalibrationStep::MaxFullFrame,
        ] {
            let events = launcher.controller_key(&ctx, Key::Enter);
            run_overlay_frame(&ctx, &mut launcher, events);
            assert_eq!(launcher.hdr_calibration.step, step);
        }
    }

    #[test]
    fn a_tvs_remote_goes_through_the_calibration_and_resets_a_step() {
        let ctx = egui::Context::default();
        let mut launcher = tv_calibration(&ctx);
        launcher.input_source = crate::input_source::InputSource::Remote;
        let press =
            |launcher: &mut Launcher, key| run_overlay_frame(&ctx, launcher, key_press(key));
        let before = launcher.hdr_calibration.volume();
        press(&mut launcher, Key::ArrowRight);
        assert_ne!(launcher.hdr_calibration.volume(), before);
        // Held Select (the launcher's F) puts the step back.
        press(&mut launcher, Key::F);
        assert_eq!(launcher.hdr_calibration.volume(), before);
        press(&mut launcher, Key::Enter);
        press(&mut launcher, Key::Enter);
        assert_eq!(launcher.hdr_calibration.step, CalibrationStep::MaxFullFrame);
        let commands = press(&mut launcher, Key::Enter);
        assert!(matches!(commands[..], [Command::SaveHdrCalibration(_)]));
    }

    #[test]
    fn a_tv_is_never_sent_to_a_computers_display_settings() {
        use HdrCalibrationNotice as Notice;
        for notice in [
            Notice::None,
            Notice::OsHdrOff,
            Notice::TvWithoutHdr,
            Notice::TvHdrFailed,
        ] {
            assert_eq!(shown_notice(true, notice, true), Notice::None);
            let shown = notice_text(shown_notice(false, notice, true));
            assert!(shown.is_none_or(|text| !text.contains("settings")));
        }
        // Still waiting for the decoder: nothing to say yet.
        assert_eq!(shown_notice(false, Notice::None, true), Notice::None);
        assert_ne!(
            notice_text(Notice::TvWithoutHdr),
            notice_text(Notice::TvHdrFailed)
        );
        // A computer says what it said.
        assert_eq!(shown_notice(false, Notice::None, false), Notice::OsHdrOff);
        assert_eq!(
            shown_notice(false, Notice::OsHdrOff, false),
            Notice::OsHdrOff
        );
    }

    #[test]
    fn kms_fallback_notice_distinguishes_tty_kms_from_os_display_settings() {
        assert_eq!(calibration_notice(true, false), HdrCalibrationNotice::None);
        assert_eq!(calibration_notice(true, true), HdrCalibrationNotice::None);
        assert_eq!(
            calibration_notice(false, false),
            HdrCalibrationNotice::OsHdrOff
        );
        assert_eq!(
            calibration_notice(false, true),
            HdrCalibrationNotice::KmsHdrUnavailable
        );

        assert_eq!(notice_text(HdrCalibrationNotice::None), None);
        let os_copy = notice_text(HdrCalibrationNotice::OsHdrOff).expect("OS notice");
        assert!(os_copy.contains("OS display settings"));

        let kms_copy = notice_text(HdrCalibrationNotice::KmsHdrUnavailable).expect("KMS notice");
        assert!(
            !kms_copy.contains("OS display settings"),
            "tty/KMS fallback must not tell users to toggle OS display settings: {kms_copy}"
        );
        assert!(kms_copy.contains("KMS"));
        assert!(kms_copy.contains("HDR10 (PQ)"));
        assert!(kms_copy.contains("Automatic") && kms_copy.contains("OpenGL"));
    }
}
