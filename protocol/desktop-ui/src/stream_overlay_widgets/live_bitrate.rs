//! The live bitrate editor, shared by the stream, the demo and the menu previews.

use super::{
    Combo, Ui, bitrate_label, bitrate_on_line, bitrate_slider_bar_for, menu_style, slider_ceiling,
    take_pending_bitrate_slider, tr,
};
use crate::glyphs::Icon;
use crate::ui::control_center_cards as cards;
use nightjar_policy::stream_menu::{BitrateEditor, LiveBitrate};

pub struct Editor<'a> {
    pub modes: BitrateEditor,
    pub max_kbps: u32,
    pub limit_kbps: u32,
    /// The PC has yet to say what unit it counts the stream in.
    pub waiting: bool,
    /// An outgoing change can finish before Auto starts. Keep and Stop still work.
    pub busy: bool,
    /// Shown only for an accepted rate that the PC can reproduce at launch.
    pub start: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Mode(LiveBitrate),
    Change,
    SaveStart,
}

fn label(mode: LiveBitrate) -> &'static str {
    match mode {
        LiveBitrate::Auto => tr("Auto"),
        LiveBitrate::Manual => tr("Manual"),
        LiveBitrate::Keep => tr("Keep my bitrate"),
    }
}

impl Editor<'_> {
    /// How it stands, for the tile that opens it: the bitrate, or that it is chosen by itself.
    pub fn standing(&self, kbps: u32) -> String {
        match self.modes.selected {
            LiveBitrate::Auto => tr("Auto").to_owned(),
            _ => bitrate_label(kbps),
        }
    }

    /// The slider on the Control Center's tuning line, with Auto beside it where the stream can have it.
    pub fn on_line(&self, ui: &mut Ui, kbps: &mut u32, focus_first: bool) -> Option<Action> {
        let ceiling = slider_ceiling(ui.ctx(), self.max_kbps, *kbps);
        let auto = self.modes.selected == LiveBitrate::Auto;
        if auto {
            take_pending_bitrate_slider(ui.ctx());
        }
        let (send, toggled) = bitrate_on_line(
            ui,
            kbps,
            ceiling,
            !auto && !self.waiting,
            self.modes.auto.then_some(auto),
            auto || !self.busy,
            focus_first,
        );
        if toggled {
            take_pending_bitrate_slider(ui.ctx());
            let mode = if auto {
                LiveBitrate::Manual
            } else {
                LiveBitrate::Auto
            };
            Some(Action::Mode(mode))
        } else {
            send.then_some(Action::Change)
        }
    }

    pub fn show(&self, ui: &mut Ui, kbps: &mut u32, focus_first: bool) -> Option<Action> {
        menu_style::group(ui, |ui| {
            let mut selected = self.modes.selected;
            let picker = self.modes.auto || self.modes.keep;
            if picker {
                cards::choice(ui, tr("Bitrate"), |ui, width| {
                    let response = Combo::from_id_salt("live-bitrate-mode")
                        .width(width)
                        .selected_text(label(selected))
                        .show_ui(ui, |ui| {
                            for mode in self.modes.choices() {
                                let enabled = mode != LiveBitrate::Auto || !self.busy;
                                if ui
                                    .add_enabled(
                                        enabled,
                                        egui::Button::selectable(selected == mode, label(mode)),
                                    )
                                    .clicked()
                                {
                                    selected = mode;
                                }
                            }
                        })
                        .response;
                    ui.ctx().accesskit_node_builder(response.id, |node| {
                        node.set_label(tr("Bitrate"));
                        node.set_value(label(self.modes.selected));
                    });
                    if focus_first {
                        response.request_focus();
                    }
                });
            } else {
                cards::status_row(ui, tr("Bitrate"), "");
            }
            let changed_mode = selected != self.modes.selected;
            let manual = selected != LiveBitrate::Auto;
            if changed_mode || !manual {
                take_pending_bitrate_slider(ui.ctx());
            }
            let ceiling = slider_ceiling(ui.ctx(), self.max_kbps, *kbps);
            let changed = bitrate_slider_bar_for(
                ui,
                kbps,
                ceiling,
                manual && !self.waiting && !changed_mode,
                focus_first && !picker,
            );
            if self.waiting {
                menu_style::note(ui, tr("Waiting for the PC…"));
            }
            if self.limit_kbps > 0 {
                let limit = bitrate_label(self.limit_kbps);
                menu_style::note(ui, &format!("{}: {limit}", tr("Mobile data bitrate cap")));
            }
            // The same button reports a successful save, keeping controller focus.
            let save = manual
                && self
                    .start
                    .is_some_and(|text| menu_style::action(ui, Icon::Gauge, text, None).clicked());
            if changed_mode {
                Some(Action::Mode(selected))
            } else if changed {
                Some(Action::Change)
            } else {
                save.then_some(Action::SaveStart)
            }
        })
    }
}
