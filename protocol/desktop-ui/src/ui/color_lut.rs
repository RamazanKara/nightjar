//! Per-display 3D LUT color calibration settings summary and modal dialog (`Nightjar #356`).
//!
//! Surfaces the matched display name, distinct enabled vs active/inactive status, independent SDR
//! and HDR10 (PQ) `.cube` slots with grid dimensions (`33×33×33`), enable toggles, import/remove
//! actions, and plain-English parse or I/O errors.

use nightjar_policy::color_lut::{ColorLutStore, LutKind, LutSlot};

use super::*;

/// Concise summary shown beside the "Configure" button in Settings → Video.
#[must_use]
pub(super) fn summary_for_display(store: &ColorLutStore, display_id: &str) -> String {
    if display_id.trim().is_empty() {
        return tr("Off").to_owned();
    }
    let Some((entry, _, _)) = store.resolve_display(display_id) else {
        return tr("Off").to_owned();
    };
    let sdr_assigned = entry.sdr.is_some();
    let hdr_assigned = entry.hdr.is_some();
    let sdr_on = entry.sdr.as_ref().is_some_and(|s| s.enabled);
    let hdr_on = entry.hdr.as_ref().is_some_and(|s| s.enabled);
    match (sdr_on, hdr_on) {
        (true, true) => "SDR + HDR10".to_owned(),
        (true, false) => "SDR".to_owned(),
        (false, true) => "HDR10".to_owned(),
        (false, false) if sdr_assigned || hdr_assigned => tr("Disabled").to_owned(),
        (false, false) => tr("Off").to_owned(),
    }
}

/// Distinct enabled vs active/inactive status summary for the open modal dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum LutStatus {
    UnknownDisplay,
    Empty,
    Disabled,
    Active,
    MissingAsset,
    RendererUnavailable(String),
}

#[must_use]
pub(super) fn display_status(
    store: &ColorLutStore,
    display_id: &str,
    missing_assets: (bool, bool),
    renderer_note: Option<&str>,
) -> LutStatus {
    if display_id.trim().is_empty() {
        return LutStatus::UnknownDisplay;
    }
    let entry = store.resolve_display(display_id).map(|(e, _, _)| e);
    let sdr = entry.and_then(|e| e.sdr.as_ref());
    let hdr = entry.and_then(|e| e.hdr.as_ref());
    let any_assigned = sdr.is_some() || hdr.is_some();
    let sdr_on = sdr.is_some_and(|s| s.enabled);
    let hdr_on = hdr.is_some_and(|s| s.enabled);
    let any_enabled = sdr_on || hdr_on;

    if let Some(note) = renderer_note
        && !note.is_empty()
    {
        return LutStatus::RendererUnavailable(note.to_owned());
    }
    if (sdr_on && missing_assets.0) || (hdr_on && missing_assets.1) {
        return LutStatus::MissingAsset;
    }
    if any_enabled {
        LutStatus::Active
    } else if any_assigned {
        LutStatus::Disabled
    } else {
        LutStatus::Empty
    }
}

impl Launcher {
    /// Draws the Settings → Video "3D LUT color calibration" modal dialog.
    pub(super) fn draw_color_lut_dialog(
        &self,
        ctx: &egui::Context,
        commands: &mut Vec<Command>,
        flow: &mut DialogFlow,
    ) {
        let focus_first = flow.focus_first;
        let mut close = false;
        let mut focused = false;
        let display_known = !self.current_display_id.trim().is_empty();
        let display_id = self.current_display_id.clone();
        let display_name = if self.current_display_name.trim().is_empty() {
            tr("Current display").to_owned()
        } else {
            self.current_display_name.clone()
        };
        let entry = if display_known {
            self.color_lut_store
                .resolve_display(&display_id)
                .map(|(e, _, _)| e)
        } else {
            None
        };
        let sdr_slot = entry.and_then(|e| e.sdr.as_ref());
        let hdr_slot = entry.and_then(|e| e.hdr.as_ref());
        let status = display_status(
            &self.color_lut_store,
            &self.current_display_id,
            self.color_lut_missing_assets,
            self.color_lut_renderer_note.as_deref(),
        );

        modal(ctx, "color-lut", |ui| {
            ui.set_width(520.0);
            dialogs::dialog_title(ui, tr("3D LUT color calibration"));
            ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
            ui.label(
                RichText::new(trf("Display: {}", &[&display_name]))
                    .font(regular(text::BODY))
                    .color(*ON_SURFACE_VARIANT),
            );
            ui.add_space(crate::theme::plugin_metrics::gap(space::XS));

            let (status_text, status_color) = match &status {
                LutStatus::UnknownDisplay => (
                    tr("This display could not be identified; move the window to a named monitor to assign a 3D LUT.").to_owned(),
                    *ON_SURFACE_VARIANT,
                ),
                LutStatus::Empty => (
                    tr("No 3D LUT assigned for this display.").to_owned(),
                    *ON_SURFACE_VARIANT,
                ),
                LutStatus::Disabled => (
                    tr("Configured for this display (currently disabled).").to_owned(),
                    *ON_SURFACE_VARIANT,
                ),
                LutStatus::Active => (
                    tr("Active on matching streams. HLG and Dolby Vision streams are bypassed automatically.").to_owned(),
                    *ON_SURFACE,
                ),
                LutStatus::MissingAsset => (
                    tr("An enabled 3D LUT file is missing on disk. Re-import the .cube file or remove the slot.").to_owned(),
                    *ERROR,
                ),
                LutStatus::RendererUnavailable(note) => (note.clone(), *ERROR),
            };
            ui.label(
                RichText::new(status_text)
                    .font(regular(text::LABEL))
                    .color(status_color),
            );

            ui.add_space(crate::theme::plugin_metrics::gap(space::M));
            draw_lut_slot(
                ui,
                &display_id,
                &display_name,
                display_known,
                LutKind::Sdr,
                tr("SDR color LUT"),
                tr("Applied to SDR streams, 10-bit SDR, and HDR streams tone-mapped to SDR."),
                sdr_slot,
                self.color_lut_missing_assets.0,
                commands,
            );

            ui.add_space(crate::theme::plugin_metrics::gap(space::M));
            draw_lut_slot(
                ui,
                &display_id,
                &display_name,
                display_known,
                LutKind::Hdr,
                tr("HDR10 color LUT (PQ)"),
                tr("Applied to HDR10 (PQ) streams. HLG and Dolby Vision streams are bypassed."),
                hdr_slot,
                self.color_lut_missing_assets.1,
                commands,
            );

            if let Some(error) = &self.color_lut_error {
                ui.add_space(crate::theme::plugin_metrics::gap(space::M));
                ui.label(RichText::new(error).font(regular(text::LABEL)).color(ERROR));
            }

            ui.add_space(crate::theme::plugin_metrics::gap(space::M));
            dialog_buttons(ui, |ui| {
                let done = primary_button(ui, "Done");
                if focus_first {
                    done.request_focus();
                    focused = true;
                }
                if done.clicked() {
                    close = true;
                }
            });
        });

        flow.close |= close;
        flow.focused |= focused;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_lut_slot(
    ui: &mut Ui,
    display_id: &str,
    display_name: &str,
    display_known: bool,
    kind: LutKind,
    heading: &str,
    description: &str,
    slot: Option<&LutSlot>,
    asset_missing: bool,
    commands: &mut Vec<Command>,
) {
    ui.push_id(kind.as_str(), |ui| {
        // Part of the dialog's own surface, a hairline apart from what stands above it.
        let line = ui.cursor().top();
        ui.painter().hline(
            ui.max_rect().x_range(),
            line,
            Stroke::new(1.0, *OUTLINE_VARIANT),
        );
        ui.add_space(crate::theme::plugin_metrics::gap(space::M));
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(heading)
                        .font(semibold(text::BODY))
                        .color(*ON_SURFACE),
                );
                if let Some(slot) = slot {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let mut enabled = slot.enabled;
                        if ui
                            .add_enabled_ui(display_known, |ui| toggle(ui, &mut enabled))
                            .inner
                            .changed()
                        {
                            commands.push(Command::SetColorLutEnabled {
                                display_id: display_id.to_owned(),
                                kind,
                                enabled,
                            });
                        }
                        ui.label(
                            RichText::new(if slot.enabled {
                                tr("Enabled")
                            } else {
                                tr("Disabled")
                            })
                            .font(regular(text::LABEL))
                            .color(*ON_SURFACE_VARIANT),
                        );
                    });
                }
            });
            ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
            ui.label(
                RichText::new(description)
                    .font(regular(text::LABEL))
                    .color(*ON_SURFACE_VARIANT),
            );

            ui.add_space(crate::theme::plugin_metrics::gap(space::S));

            match slot {
                Some(slot) => {
                    let grid = format!("{}×{}×{}", slot.size, slot.size, slot.size);
                    ui.label(
                        RichText::new(format!("{} ({grid})", slot.label))
                            .font(regular(text::BODY))
                            .color(*ON_SURFACE),
                    );
                    if asset_missing {
                        ui.label(
                            RichText::new(tr("File missing — re-import or remove."))
                                .font(regular(text::LABEL))
                                .color(ERROR),
                        );
                    }
                    ui.add_space(crate::theme::plugin_metrics::gap(space::S));
                    ui.horizontal(|ui| {
                        ui.add_enabled_ui(display_known, |ui| {
                            if quiet_button(ui, "Replace .cube").clicked() {
                                commands.push(Command::ImportColorLut {
                                    display_id: display_id.to_owned(),
                                    display_name: display_name.to_owned(),
                                    kind,
                                });
                            }
                            if danger_button(ui, "Remove").clicked() {
                                commands.push(Command::RemoveColorLut {
                                    display_id: display_id.to_owned(),
                                    kind,
                                });
                            }
                        });
                    });
                }
                None => {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(tr("None"))
                                .font(regular(text::BODY))
                                .color(*ON_SURFACE_VARIANT),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add_enabled_ui(display_known, |ui| {
                                    quiet_button(ui, "Import .cube")
                                })
                                .inner
                                .clicked()
                            {
                                commands.push(Command::ImportColorLut {
                                    display_id: display_id.to_owned(),
                                    display_name: display_name.to_owned(),
                                    kind,
                                });
                            }
                        });
                    });
                }
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_slot(id: &str, label: &str, size: u32, enabled: bool) -> LutSlot {
        LutSlot::new(id, label, size, enabled).unwrap()
    }

    #[test]
    fn summary_and_status_distinguish_off_disabled_active_missing_and_renderer() {
        let mut store = ColorLutStore::default();
        assert_eq!(summary_for_display(&store, "mon-1"), "Off");
        assert_eq!(
            display_status(&store, "mon-1", (false, false), None),
            LutStatus::Empty
        );

        let sdr = sample_slot("0123456789abcdef0123456789abcdef", "Rec709.cube", 33, false);
        store.set_slot("mon-1", "Monitor 1", LutKind::Sdr, sdr);
        assert_eq!(summary_for_display(&store, "mon-1"), "Disabled");
        assert_eq!(
            display_status(&store, "mon-1", (false, false), None),
            LutStatus::Disabled
        );

        store.set_enabled("mon-1", LutKind::Sdr, true);
        assert_eq!(summary_for_display(&store, "mon-1"), "SDR");
        assert_eq!(
            display_status(&store, "mon-1", (false, false), None),
            LutStatus::Active
        );
        assert_eq!(
            display_status(&store, "mon-1", (true, false), None),
            LutStatus::MissingAsset
        );
        assert_eq!(
            display_status(&store, "mon-1", (false, false), Some("OpenGL unsupported")),
            LutStatus::RendererUnavailable("OpenGL unsupported".into())
        );

        let hdr = sample_slot("fedcba9876543210fedcba9876543210", "PQ.cube", 65, true);
        store.set_slot("mon-1", "Monitor 1", LutKind::Hdr, hdr);
        assert_eq!(summary_for_display(&store, "mon-1"), "SDR + HDR10");

        store.set_enabled("mon-1", LutKind::Sdr, false);
        assert_eq!(summary_for_display(&store, "mon-1"), "HDR10");
        assert_eq!(summary_for_display(&store, ""), "Off");
        assert_eq!(
            display_status(&store, "", (false, false), None),
            LutStatus::UnknownDisplay
        );
    }

    #[test]
    fn settings_video_row_opens_color_lut_modal_and_emits_commands() {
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
        launcher.current_display_id = "dell u2723qe".into();
        launcher.current_display_name = "Dell U2723QE".into();
        launcher.color_lut_store.set_slot(
            "dell u2723qe",
            "Dell U2723QE",
            LutKind::Sdr,
            sample_slot("0123456789abcdef0123456789abcdef", "Rec709.cube", 33, true),
        );
        launcher.color_lut_error = Some("Sample error message".into());
        launcher.screen = Screen::Settings;
        launcher.settings_view.section = en("Video");
        launcher.settings_view.more[1] = true;

        let hosts = Hosts::without_discovery(Vec::new(), std::sync::Arc::new(|| {}));
        let pads = crate::pads_view::PadsView::default();
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input.clone(), |ui| {
            let _ = launcher.ui(
                ui,
                View {
                    hosts: &hosts,
                    pads: &pads,
                    connecting: None,
                    waking: None,
                },
            );
        });
        out.textures_delta.clear();
        assert!(
            launcher
                .settings_view
                .drawn
                .iter()
                .any(|&(id, _)| id == "color_lut"),
            "color_lut row must be drawn in Settings -> Video"
        );

        // Layered settings (e.g. per-host) must NOT draw display-global color_lut.
        launcher.screen = Screen::HostSettings(1);
        launcher.settings_view.section = en("Video");
        let mut out = ctx.run_ui(input.clone(), |ui| {
            let _ = launcher.ui(
                ui,
                View {
                    hosts: &hosts,
                    pads: &pads,
                    connecting: None,
                    waking: None,
                },
            );
        });
        out.textures_delta.clear();
        assert!(
            !launcher
                .settings_view
                .drawn
                .iter()
                .any(|&(id, _)| id == "color_lut"),
            "color_lut row must be hidden in layered settings"
        );

        // Open the ColorLut modal and render it cleanly without panic.
        launcher.screen = Screen::Settings;
        launcher.dialog = Dialog::ColorLut;
        let mut out = ctx.run_ui(input, |ui| {
            let _ = launcher.ui(
                ui,
                View {
                    hosts: &hosts,
                    pads: &pads,
                    connecting: None,
                    waking: None,
                },
            );
        });
        out.textures_delta.clear();
        assert!(matches!(launcher.dialog, Dialog::ColorLut));
    }

    #[test]
    #[ignore = "writes visual UX review PNGs when NIGHTJAR_LUT_SHOTS is set"]
    fn render_visual_ux_review_shots() {
        let Ok(out_dir) = std::env::var("NIGHTJAR_LUT_SHOTS") else {
            return;
        };
        let out_dir = std::path::PathBuf::from(out_dir);
        std::fs::create_dir_all(&out_dir).unwrap();

        let render_case = |name: &str,
                           theme: crate::config::Theme,
                           lang: crate::strings::Lang,
                           language: crate::config::Language,
                           size: [f32; 2],
                           open_modal: bool,
                           both_slots: bool,
                           missing_hdr: bool,
                           error: Option<&str>| {
            crate::strings::with_lang(lang, || {
                let settings = Settings {
                    theme,
                    language,
                    ..Default::default()
                };
                let mut launcher = Launcher::new(
                    settings,
                    Profiles::default(),
                    crate::shortcuts::Shortcuts::default(),
                    Display {
                        width: size[0] as u32,
                        height: size[1] as u32,
                        refresh_hz: 60.0,
                        refresh_reported: true,
                    },
                );
                launcher.current_display_id = "dell u2723qe".into();
                launcher.current_display_name = "Dell U2723QE".into();
                launcher.color_lut_store.set_slot(
                    "dell u2723qe",
                    "Dell U2723QE",
                    LutKind::Sdr,
                    sample_slot(
                        "0123456789abcdef0123456789abcdef",
                        "Rec709_D65_Calibrated.cube",
                        33,
                        true,
                    ),
                );
                if both_slots {
                    launcher.color_lut_store.set_slot(
                        "dell u2723qe",
                        "Dell U2723QE",
                        LutKind::Hdr,
                        sample_slot(
                            "fedcba9876543210fedcba9876543210",
                            "PQ_HDR10_OLED_65.cube",
                            65,
                            true,
                        ),
                    );
                }
                launcher.color_lut_missing_assets = (false, missing_hdr);
                launcher.color_lut_error = error.map(str::to_owned);
                launcher.screen = Screen::Settings;
                launcher.settings_view.section = en("Video");
                launcher.settings_view.more[1] = true;
                if open_modal {
                    launcher.dialog = Dialog::ColorLut;
                    launcher.focus_dialog = true;
                }

                let hosts = Hosts::without_discovery(Vec::new(), std::sync::Arc::new(|| {}));
                let pads = crate::pads_view::PadsView::default();
                let ctx = egui::Context::default();
                crate::theme::apply(&ctx);
                crate::theme::set_theme_look(
                    &ctx,
                    crate::theme::Look::of(theme, false, false),
                    true,
                );
                crate::theme::fonts_for(&ctx, lang);
                if lang == crate::strings::Lang::Ja {
                    for _ in 0..30 {
                        crate::theme::fonts_for(&ctx, lang);
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                }
                let mut canvas = crate::shot::Canvas::new(size[0] as usize, size[1] as usize);
                let mut last_shapes = Vec::new();
                for step in 0..5 {
                    let input = egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(size[0], size[1]))),
                        time: Some(step as f64 * 0.5),
                        ..Default::default()
                    };
                    let mut out = ctx.run_ui(input, |ui| {
                        let _ = launcher.ui(
                            ui,
                            View {
                                hosts: &hosts,
                                pads: &pads,
                                connecting: None,
                                waking: None,
                            },
                        );
                    });
                    canvas.update_textures(&out.textures_delta);
                    out.textures_delta.clear();
                    last_shapes = out.shapes;
                }
                let primitives = ctx.tessellate(last_shapes, 1.0);
                canvas.paint(&primitives, 1.0);
                canvas.save(&out_dir.join(format!("{name}.png")));
            });
        };

        render_case(
            "color_lut_settings_dark_en",
            crate::config::Theme::Dark,
            crate::strings::Lang::En,
            crate::config::Language::English,
            [1280.0, 800.0],
            false,
            false,
            false,
            None,
        );
        render_case(
            "color_lut_modal_dark_en",
            crate::config::Theme::Dark,
            crate::strings::Lang::En,
            crate::config::Language::English,
            [1280.0, 800.0],
            true,
            false,
            false,
            None,
        );
        render_case(
            "color_lut_modal_light_de",
            crate::config::Theme::Light,
            crate::strings::Lang::De,
            crate::config::Language::German,
            [1280.0, 800.0],
            true,
            true,
            true,
            Some("Die 3D-LUT-Datei konnte nicht gelesen werden."),
        );
        render_case(
            "color_lut_modal_oled_ja",
            crate::config::Theme::Oled,
            crate::strings::Lang::Ja,
            crate::config::Language::Japanese,
            [1280.0, 720.0],
            true,
            true,
            false,
            None,
        );
    }
}
