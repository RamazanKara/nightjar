//! Couch Party Audio panel inside the Desktop Control Center (Item 10).
//!
//! Plain rows on the panel, no backdrop blur while video decodes and presents. Every slider takes a
//! drag and steps of 5 % from the arrow keys or the D-pad.

use egui::{Sense, Ui, vec2};
use nightjar_policy::party_audio::{enablement, pan_short_label, slot_controls_editable};
use rubylight_native_api::party_audio::{DuckingLevel, HostOutputMode, PartyAudioState, SlotMix};

use super::Combo;
use super::control_center_cards as cards;
use crate::glyphs::Icon;
use crate::menu_style;
use crate::strings::tr;
use crate::theme::{self, ACCENT_TEXT, OK, ON_SURFACE_VARIANT, regular, semibold, text};

/// Action emitted by one frame of [`show`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    SetOwnMix {
        game_volume_pct: u16,
        voice_volume_pct: u16,
        ducking: DuckingLevel,
        muted: bool,
        continuous: bool,
    },
    SetGuestSlot {
        slot_id: u32,
        muted_for_me: bool,
        volume_pct: u16,
        pan: i16,
        continuous: bool,
    },
    SetHostOutput {
        couch_mirror: bool,
    },
}

/// Draws the Party Audio page inside the Control Center dock and returns any user edits.
pub fn show(
    ui: &mut Ui,
    state: Option<&PartyAudioState>,
    loading: bool,
    error: Option<&str>,
    focus_first: bool,
) -> Vec<Action> {
    let mut actions = Vec::new();
    let Some(state) = state else {
        if let Some(err) = error {
            menu_style::problem(ui, err);
        } else if loading {
            menu_style::note(ui, tr("Loading party audio…"));
        } else {
            menu_style::note(ui, tr("Waiting for the PC…"));
        }
        return actions;
    };

    let perms = enablement(state);

    // 1. Own mix: game volume, voice volume, ducking preset, and mute voices toggle.
    menu_style::group(ui, |ui| {
        let mut game_pct = state.own_mix.game_volume_pct;
        let mut voice_pct = state.own_mix.voice_volume_pct;
        let mut ducking = state.own_mix.ducking;
        let mut muted = state.own_mix.muted;
        let mut changed_slider = false;
        let mut changed_discrete = false;

        let game_res = percent_slider(
            ui,
            "party-game-vol",
            tr("Game volume"),
            &mut game_pct,
            0..=100,
            perms.own_mix_editable,
            focus_first,
        );
        changed_slider |= game_res.0;
        changed_discrete |= game_res.1;

        let voice_res = percent_slider(
            ui,
            "party-voice-vol",
            tr("Voice volume"),
            &mut voice_pct,
            0..=200,
            perms.own_mix_editable,
            false,
        );
        changed_slider |= voice_res.0;
        changed_discrete |= voice_res.1;

        ui.add_enabled_ui(perms.own_mix_editable, |ui| {
            cards::choice(ui, tr("Voice ducking"), |ui, width| {
                let levels = [
                    (DuckingLevel::Off, tr("Off")),
                    (DuckingLevel::Subtle, tr("Subtle (-6 dB)")),
                    (DuckingLevel::Clear, tr("Clear (-12 dB)")),
                ];
                let shown = levels
                    .iter()
                    .find(|(level, _)| *level == ducking)
                    .map_or("", |(_, label)| *label);
                Combo::from_id_salt("party-ducking")
                    .width(width)
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        for (level, label) in levels {
                            if ui.selectable_label(ducking == level, label).clicked()
                                && ducking != level
                            {
                                ducking = level;
                                changed_discrete = true;
                            }
                        }
                    });
            });
        });

        if ui
            .add_enabled_ui(perms.own_mix_editable, |ui| {
                menu_style::switch(ui, Icon::Speaker, tr("Mute party voices"), &mut muted)
            })
            .inner
            .changed()
        {
            changed_discrete = true;
        }

        if changed_discrete || changed_slider {
            actions.push(Action::SetOwnMix {
                game_volume_pct: game_pct,
                voice_volume_pct: voice_pct,
                ducking,
                muted,
                continuous: changed_slider && !changed_discrete,
            });
        }
    });

    // 2. Participants: who speaks or listens, and per guest mute, volume and stereo pan.
    if !state.slots.is_empty() {
        menu_style::caption(ui, tr("Participants"));
        for slot in &state.slots {
            show_slot(ui, slot, perms.own_mix_editable, &mut actions);
        }
    }

    // 3. Host PC speaker output toggle (owner-only).
    menu_style::caption(ui, tr("PC speaker output"));
    menu_style::group(ui, |ui| {
        let mut mirror = state.host_output.mode == HostOutputMode::CouchMirror;
        let toggle = ui
            .add_enabled_ui(perms.host_output_editable, |ui| {
                menu_style::switch(ui, Icon::Speaker, tr("Play on PC speakers"), &mut mirror)
            })
            .inner;
        if toggle.changed() {
            actions.push(Action::SetHostOutput {
                couch_mirror: mirror,
            });
        }
        if let Some(ep) = &state.host_output.endpoint_name
            && perms.host_output_editable
        {
            menu_style::note(ui, ep);
        }
        if let Some(msg) = &state.host_output.message {
            menu_style::note(ui, msg);
        } else if perms.host_output_owner_only_note {
            menu_style::note(
                ui,
                tr("Only the device hosting this session can change PC speaker output."),
            );
        } else if perms.host_output_unavailable_note {
            menu_style::note(
                ui,
                tr(
                    "Could not play on PC speakers while streaming (device busy or disconnected). Headphones and remote devices continue normally.",
                ),
            );
        }
    });

    if let Some(err) = error {
        menu_style::problem(ui, err);
    }
    actions
}

/// A participant's name with a dot for its microphone, and one quiet line of what is so about it.
fn participant(ui: &mut Ui, slot: &SlotMix) {
    const DOT: f32 = 4.5;
    let (ink, quiet) = cards::inks();
    let mut facts = Vec::new();
    if slot.is_owner {
        facts.push(tr("Host"));
    }
    if slot.is_self {
        facts.push(tr("You"));
    }
    if slot.speaking {
        facts.push(tr("Speaking"));
    } else if !slot.mic_active {
        facts.push(tr("No microphone active"));
    }
    let left = menu_style::PAD + 2.0 * DOT + 10.0;
    let width = ui.available_width();
    let room = width - left - menu_style::PAD;
    let name = cards::line(ui, &slot.device_name, semibold(text::BODY), ink, room);
    let facts = cards::line(ui, &facts.join(" · "), regular(text::LABEL), quiet, room);
    let height =
        name.size().y + facts.size().y + 2.0 * crate::theme::plugin_metrics::gap(theme::space::S);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let dot = if slot.speaking {
        *OK
    } else if slot.mic_active {
        *ACCENT_TEXT
    } else {
        ON_SURFACE_VARIANT.gamma_multiply(0.45)
    };
    let at = rect.min + vec2(left, crate::theme::plugin_metrics::gap(theme::space::S));
    let middle = egui::pos2(
        rect.left() + menu_style::PAD + DOT,
        at.y + name.size().y / 2.0,
    );
    ui.painter().circle_filled(middle, DOT, dot);
    let said = format!("{}, {}", slot.device_name, facts.text());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &said));
    let under = at + vec2(0.0, name.size().y);
    ui.painter().galley(at, name, ink);
    ui.painter().galley(under, facts, quiet);
}

fn show_slot(ui: &mut Ui, slot: &SlotMix, can_edit: bool, actions: &mut Vec<Action>) {
    participant(ui, slot);
    if !slot_controls_editable(can_edit, slot) {
        return;
    }
    let mut muted = slot.muted_for_me;
    let mut vol = slot.volume_pct;
    let mut pan = slot.pan;
    let mut changed_slider = false;
    let mut changed_discrete = false;

    ui.add_enabled_ui(can_edit, |ui| {
        if menu_style::switch(ui, Icon::Speaker, tr("Mute for me"), &mut muted).changed() {
            changed_discrete = true;
        }
        let vol_res = percent_slider(
            ui,
            ("party-slot-vol", slot.slot_id),
            tr("Voice volume"),
            &mut vol,
            0..=200,
            !muted,
            false,
        );
        changed_slider |= vol_res.0;
        changed_discrete |= vol_res.1;

        let pan_res = pan_slider(
            ui,
            ("party-slot-pan", slot.slot_id),
            tr("Stereo pan"),
            &mut pan,
            !muted,
        );
        changed_slider |= pan_res.0;
        changed_discrete |= pan_res.1;
    });

    if changed_discrete || changed_slider {
        actions.push(Action::SetGuestSlot {
            slot_id: slot.slot_id,
            muted_for_me: muted,
            volume_pct: vol,
            pan,
            continuous: changed_slider && !changed_discrete,
        });
    }
}

/// Returns `(changed_continuous, changed_discrete)`.
fn percent_slider(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    value: &mut u16,
    range: std::ops::RangeInclusive<u16>,
    enabled: bool,
    focus: bool,
) -> (bool, bool) {
    row_slider(ui, id, label, None, enabled, focus, |ui| {
        theme::column_slider(
            ui,
            value,
            range,
            5.0,
            theme::percent,
            |rail| rail.step_by(5.0),
            |field| field.suffix("%"),
        )
    })
}

/// Returns `(changed_continuous, changed_discrete)`.
fn pan_slider(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    pan: &mut i16,
    enabled: bool,
) -> (bool, bool) {
    let badge = pan_short_label(*pan);
    row_slider(ui, id, label, Some(&badge), enabled, false, |ui| {
        theme::column_slider(
            ui,
            pan,
            -100..=100,
            5.0,
            |pan| pan_short_label(pan as i16),
            |rail| rail.step_by(5.0),
            |field| field,
        )
    })
}

/// A slider under its name. A drag is one change that goes on until the pointer lets go; a step or a
/// typed value stands at once.
fn row_slider(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    value: Option<&str>,
    enabled: bool,
    focus: bool,
    add: impl FnOnce(&mut Ui) -> egui::Response,
) -> (bool, bool) {
    ui.add_enabled_ui(enabled, |ui| {
        let response = cards::wide(ui, Icon::Speaker, label, value, |ui| {
            ui.push_id(id, add).inner
        });
        if focus {
            response.request_focus();
        }
        let dragging = response.dragged() && !response.drag_stopped();
        let changed = response.changed();
        (
            changed && dragging,
            response.drag_stopped() || (changed && !dragging),
        )
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Key;
    use rubylight_native_api::party_audio::{HostOutputState, OwnMix};

    #[test]
    fn party_audio_panel_renders_owner_and_guests_without_panic() {
        let state = PartyAudioState {
            revision: 3,
            active: true,
            reason: None,
            caller_slot_id: 1,
            caller_is_owner: true,
            host_output: HostOutputState {
                mode: HostOutputMode::RemoteOnly,
                configurable: true,
                endpoint_name: Some("Speakers (Realtek)".into()),
                reason: None,
                message: None,
            },
            own_mix: OwnMix {
                game_volume_pct: 85,
                voice_volume_pct: 120,
                ducking: DuckingLevel::Subtle,
                muted: false,
            },
            slots: vec![
                SlotMix {
                    slot_id: 1,
                    device_name: "Living Room PC".into(),
                    is_owner: true,
                    is_self: true,
                    mic_active: true,
                    speaking: false,
                    muted_for_me: false,
                    volume_pct: 100,
                    pan: 0,
                },
                SlotMix {
                    slot_id: 2,
                    device_name: "Retroid Pocket".into(),
                    is_owner: false,
                    is_self: false,
                    mic_active: true,
                    speaking: true,
                    muted_for_me: false,
                    volume_pct: 110,
                    pan: -45,
                },
                SlotMix {
                    slot_id: 3,
                    device_name: "Guest Phone".into(),
                    is_owner: false,
                    is_self: false,
                    mic_active: false,
                    speaking: false,
                    muted_for_me: true,
                    volume_pct: 100,
                    pan: 35,
                },
            ],
        };
        for size in [vec2(452.0, 720.0), vec2(360.0, 480.0)] {
            let ctx = egui::Context::default();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let actions = show(ui, Some(&state), false, None, true);
                assert!(actions.is_empty());
            });
            out.textures_delta.clear();
        }
    }

    fn key_press_input(key: Key) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(452.0, 480.0),
            )),
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn volume_and_pan_sliders_step_by_exactly_five_per_arrow_press() {
        let run = |ctx: &egui::Context, input: egui::RawInput, f: &mut dyn FnMut(&mut Ui)| {
            let mut out = ctx.run_ui(input, f);
            out.textures_delta.clear();
        };

        let ctx = egui::Context::default();
        let mut vol = 85u16;
        // Frame 1: focus the volume slider.
        run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(452.0, 480.0),
                )),
                ..Default::default()
            },
            &mut |ui| {
                let res =
                    percent_slider(ui, "test-vol", "Game volume", &mut vol, 0..=100, true, true);
                assert_eq!(res, (false, false));
            },
        );
        // Frame 2: single ArrowRight steps 85 -> 90 discretely (not 95).
        run(&ctx, key_press_input(Key::ArrowRight), &mut |ui| {
            let res = percent_slider(
                ui,
                "test-vol",
                "Game volume",
                &mut vol,
                0..=100,
                true,
                false,
            );
            assert_eq!(res, (false, true));
        });
        assert_eq!(vol, 90);
        // Frame 3: single ArrowLeft steps 90 -> 85 discretely (not 80).
        run(&ctx, key_press_input(Key::ArrowLeft), &mut |ui| {
            let res = percent_slider(
                ui,
                "test-vol",
                "Game volume",
                &mut vol,
                0..=100,
                true,
                false,
            );
            assert_eq!(res, (false, true));
        });
        assert_eq!(vol, 85);

        let pan_ctx = egui::Context::default();
        let mut pan = 0i16;
        // Frame 1: draw pan slider; Frame 2: Tab focuses the sole slider.
        for input in [
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(452.0, 480.0),
                )),
                ..Default::default()
            },
            key_press_input(Key::Tab),
        ] {
            run(&pan_ctx, input, &mut |ui| {
                let res = pan_slider(ui, "test-pan", "Stereo pan", &mut pan, true);
                assert_eq!(res, (false, false));
            });
        }
        // Frame 3: single ArrowRight steps 0 -> +5 discretely (not +10).
        run(&pan_ctx, key_press_input(Key::ArrowRight), &mut |ui| {
            let res = pan_slider(ui, "test-pan", "Stereo pan", &mut pan, true);
            assert_eq!(res, (false, true));
        });
        assert_eq!(pan, 5);
        // Frame 4: single ArrowLeft steps +5 -> 0 discretely (not -5).
        run(&pan_ctx, key_press_input(Key::ArrowLeft), &mut |ui| {
            let res = pan_slider(ui, "test-pan", "Stereo pan", &mut pan, true);
            assert_eq!(res, (false, true));
        });
        assert_eq!(pan, 0);
    }
}
