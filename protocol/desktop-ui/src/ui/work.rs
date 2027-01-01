//! Nightjar's Work page: the workstation's state and actions ([`head`]), then its sections as quiet
//! tabs (Overview, Applications, Displays, Devices, Files, Performance), the stream's compact toolbar,
//! and the questions before anything that ends or shares work.
//!
//! The sections are rows on one surface ([`rows`]). Every user action emits a typed [`WorkIntent`]
//! without performing network or platform I/O directly.

#![deny(clippy::undocumented_unsafe_blocks)]

pub mod apps;
mod bar;
pub mod browser;
pub mod devices;
pub mod dialogs;
pub mod displays;
pub mod files;
pub mod head;
pub mod model;
pub mod overview;
mod page;
pub mod performance;
pub(crate) mod rows;
pub mod toolbar;
pub mod webauthn;

use egui::{Id, Key, Rect, Sense, Ui, vec2};

use nightjar_policy::workstation::webauthn::CeremonyState;

use crate::hosts::Host;
use crate::strings::tr;
use crate::theme::space;
use crate::ui::design_tokens as t;
use crate::ui::frame::Form;
use crate::ui::glass;
use crate::ui::widgets::{self, Face, Size, Tone, button_in};

pub use dialogs::{WorkDialog, WorkDialogState};
pub use model::*;
pub use toolbar::{NO_WINDOW_OPEN, WorkToolbar, WorkToolbarState};
pub use webauthn::{WebAuthnBannerAction, show_banner as show_webauthn_banner};

/// Persistent UI state for the 8.0 Work destination page.
#[derive(Clone, Debug, Default)]
pub struct WorkUiState {
    pub tab: WorkTab,
    pub app_search: String,
    viewers: overview::ViewerPicker,
    browser: browser::Panel,
    /// How long the next browser visit may last, as the settings remember it.
    pub(crate) browser_seconds: u32,
    pub dialog: WorkDialogState,
    active_host: Option<u64>,
    /// Live attachment identity synchronized by `WorkCoordinator` (B2).
    active_attachment: Option<WorkAttachmentTag>,
    /// Immutable attachment identity captured at the moment `self.dialog` opened (B2).
    dialog_attachment: Option<WorkAttachmentTag>,
    display_draft_key: Option<(u64, u64)>,
    last_confirmed_displays: Vec<WorkDisplayEntry>,
    pub(crate) display_draft: Vec<WorkDisplayEntry>,
    caps_draft_key: Option<(u64, u64)>,
    pub(crate) custom_caps_draft: CustomResourceCaps,
    focus_active_tab: bool,
    webauthn_state: CeremonyState,
    last_webauthn_action: Option<WebAuthnBannerAction>,
    /// A row's menu or a workspace's question is open.
    overlay_open: bool,
    /// The way to the PC's own page was used.
    details_asked: bool,
}

impl WorkUiState {
    /// Clears transient drafts, search text, and open confirmation dialogs (e.g. on host change
    /// or Work revocation).
    pub fn reset(&mut self) {
        self.tab = WorkTab::Overview;
        self.app_search.clear();
        self.viewers = overview::ViewerPicker::default();
        self.browser.collapse();
        self.dialog.close();
        self.dialog_attachment = None;
        self.active_host = None;
        self.display_draft_key = None;
        self.last_confirmed_displays.clear();
        self.display_draft.clear();
        self.caps_draft_key = None;
        self.custom_caps_draft = CustomResourceCaps::default();
        self.focus_active_tab = false;
        self.webauthn_state = CeremonyState::Idle;
        self.last_webauthn_action = None;
        self.overlay_open = false;
        self.details_asked = false;
    }

    /// Whether the way to the PC's own page was used since the last call.
    pub(crate) fn take_details(&mut self) -> bool {
        std::mem::take(&mut self.details_asked)
    }

    pub fn webauthn_state(&self) -> &CeremonyState {
        &self.webauthn_state
    }

    pub fn set_webauthn_state(&mut self, state: CeremonyState) {
        self.webauthn_state = state;
    }

    pub fn take_webauthn_action(&mut self) -> Option<WebAuthnBannerAction> {
        self.last_webauthn_action.take()
    }

    /// A question or a menu lies over the page: Escape closes it and stays on the page.
    pub fn has_open_dialog(&self) -> bool {
        self.dialog.is_open() || self.overlay_open
    }

    /// Synchronizes the active attachment identity from `WorkCoordinator` and immediately
    /// closes any open confirmation dialog whose captured attachment no longer matches (B2).
    pub fn set_active_attachment(&mut self, attachment: Option<WorkAttachmentTag>) {
        if self.active_attachment != attachment {
            self.active_attachment = attachment;
            self.viewers = overview::ViewerPicker::default();
            self.browser = browser::Panel::default();
            if self.dialog.is_open() && self.dialog_attachment != attachment {
                self.dialog.close();
                self.dialog_attachment = None;
            }
        }
    }

    pub fn active_attachment(&self) -> Option<WorkAttachmentTag> {
        self.active_attachment
    }

    /// Only the active controller sees an invite. No code goes into saved host state.
    pub fn set_browser_invite(&mut self, invite: Option<browser::Invite>) -> bool {
        self.browser
            .update(invite.filter(|i| Some(i.attachment) == self.active_attachment))
    }

    pub fn dialog_attachment(&self) -> Option<WorkAttachmentTag> {
        self.dialog_attachment
    }

    /// Opens a Work confirmation dialog bound to the current active attachment identity (B2).
    pub fn open_dialog(&mut self, dialog: WorkDialog) {
        self.dialog.open(dialog);
        self.dialog_attachment = self.active_attachment;
    }

    /// Closes any open Work confirmation dialog and clears its captured attachment binding (B2).
    pub fn close_dialog(&mut self) {
        self.dialog.close();
        self.dialog_attachment = None;
    }

    pub fn select_tab(&mut self, tab: WorkTab) {
        if self.tab != tab {
            self.tab = tab;
            self.focus_active_tab = true;
        }
    }

    /// Renders the full 8.0 Work destination for a PC whose `native.work` state is live,
    /// returning [`HostWorkIntent`]s bound to their exact [`WorkAttachmentTag`] (B2).
    /// Restoring or viewing this page NEVER auto-starts a stream.
    pub fn show_bound(
        &mut self,
        ui: &mut Ui,
        pc: &Host,
        work: &WorkHostState,
        workspace_panel: &mut crate::workspaces::WorkspacePanel,
        tv: bool,
    ) -> Vec<HostWorkIntent> {
        if self.active_host != Some(pc.id) {
            self.reset();
            self.active_host = Some(pc.id);
        }

        let current_tag = self.active_attachment.filter(|t| t.host_id == pc.id);
        // B2: Close any confirmation modal whose captured attachment binding no longer matches
        // BEFORE drawing so no stale Confirm button can render or fire!
        if self.dialog.is_open() && self.dialog_attachment != current_tag {
            self.dialog.close();
            self.dialog_attachment = None;
        }
        let was_open = self.dialog.is_open();
        let open_dialog_tag = self.dialog_attachment;

        // M1: Sync display draft whenever host revision advances OR confirmed display state updates.
        let rev_key = (pc.id, work.revision);
        if self.display_draft_key != Some(rev_key) || self.last_confirmed_displays != work.displays
        {
            self.display_draft = work.displays.clone();
            if !work.capabilities.multi_display
                && let Some(primary) = self
                    .display_draft
                    .iter()
                    .find(|d| d.primary)
                    .or_else(|| self.display_draft.first())
                    .cloned()
            {
                let mut single = primary;
                single.normalize_single_panel();
                self.display_draft = vec![single];
            }
            self.last_confirmed_displays = work.displays.clone();
            self.display_draft_key = Some(rev_key);
        }
        if self.caps_draft_key != Some(rev_key) {
            self.custom_caps_draft = work.custom_caps;
            self.caps_draft_key = Some(rev_key);
        }

        let mut subview_intents = Vec::new();
        ui.spacing_mut().item_spacing.y = 0.0;
        let low = Form::of(ui.ctx()).is_low();
        head::show(self, ui, pc, work, &mut subview_intents);
        if !matches!(self.webauthn_state, CeremonyState::Idle) {
            ui.add_space(crate::theme::plugin_metrics::gap(space::XL));
            if let Some(action) = webauthn::show_banner(ui, &self.webauthn_state, tv) {
                self.last_webauthn_action = Some(action);
            }
            widgets::flush_group_run(ui.ctx());
        }
        // Without a workstation the sections have nothing to show but its workspaces.
        let tab = if matches!(
            work.phase,
            WorkSessionPhase::Active | WorkSessionPhase::Detached | WorkSessionPhase::Blocked
        ) {
            ui.add_space(if low {
                crate::theme::plugin_metrics::gap(space::L)
            } else {
                crate::theme::plugin_metrics::gap(space::XXL)
            });
            self.show_tabs(ui);
            ui.add_space(if low {
                crate::theme::plugin_metrics::gap(space::S)
            } else {
                crate::theme::plugin_metrics::gap(space::XL)
            });
            self.tab
        } else {
            ui.add_space(if low {
                crate::theme::plugin_metrics::gap(space::L)
            } else {
                crate::theme::plugin_metrics::gap(space::XXXL)
            });
            WorkTab::Overview
        };
        if tab != WorkTab::Overview {
            self.browser.collapse();
        }

        match tab {
            WorkTab::Overview => {
                overview::show(self, ui, pc, work, workspace_panel, &mut subview_intents);
            }
            WorkTab::Applications => apps::show(self, ui, work, &mut subview_intents),
            WorkTab::Displays => displays::show(self, ui, work, &mut subview_intents),
            WorkTab::Devices => devices::show(ui, work, &mut subview_intents),
            WorkTab::Files => files::show(ui, work, &mut subview_intents),
            WorkTab::Performance => performance::show(self, ui, work, &mut subview_intents),
        }
        widgets::flush_group_run(ui.ctx());
        self.overlay_open = rows::menu_is_open(ui.ctx()) || workspace_panel.is_asking();

        if !was_open && self.dialog.is_open() && self.dialog_attachment.is_none() {
            self.dialog_attachment = current_tag;
        }
        let effective_dialog_tag = if was_open {
            open_dialog_tag
        } else {
            self.dialog_attachment
        };

        let mut dialog_intents = Vec::new();
        self.dialog.show(ui.ctx(), &mut dialog_intents);
        if !self.dialog.is_open() {
            self.dialog_attachment = None;
        }

        let mut bound = Vec::with_capacity(subview_intents.len() + dialog_intents.len());
        for intent in subview_intents {
            bound.push(HostWorkIntent {
                host: pc.id,
                attachment: current_tag,
                intent,
            });
        }
        for intent in dialog_intents {
            bound.push(HostWorkIntent {
                host: pc.id,
                attachment: effective_dialog_tag,
                intent,
            });
        }
        bound
    }

    /// Renders the full 8.0 Work destination for a PC whose `native.work` state is live.
    /// Restoring or viewing this page NEVER auto-starts a stream.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        pc: &Host,
        work: &WorkHostState,
        workspace_panel: &mut crate::workspaces::WorkspacePanel,
        tv: bool,
    ) -> Vec<WorkIntent> {
        self.show_bound(ui, pc, work, workspace_panel, tv)
            .into_iter()
            .map(|h| h.intent)
            .collect()
    }

    /// The sections as quiet tabs in one line, which scrolls sideways where it has no room.
    fn show_tabs(&mut self, ui: &mut Ui) {
        let mut bring_into_view = std::mem::take(&mut self.focus_active_tab);
        let focus_active = bring_into_view;
        let focused = ui.ctx().memory(|m| m.focused());
        let focused_idx = WorkTab::ALL
            .iter()
            .position(|tab| focused == Some(Id::unique(tab.key())));

        // Keyboard / D-pad Left/Right moves smoothly across Work sub-tabs when one is focused.
        if let Some(idx) = focused_idx
            && !self.has_open_dialog()
            && !ui.ctx().text_edit_focused()
        {
            if ui
                .ctx()
                .input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowRight))
            {
                let next = WorkTab::ALL[(idx + 1) % WorkTab::ALL.len()];
                self.tab = next;
                bring_into_view = true;
                ui.ctx().memory_mut(|m| {
                    m.request_focus(Id::unique(next.key()));
                    m.move_focus(egui::FocusDirection::None);
                });
            } else if ui
                .ctx()
                .input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowLeft))
            {
                let prev = WorkTab::ALL[(idx + WorkTab::ALL.len() - 1) % WorkTab::ALL.len()];
                self.tab = prev;
                bring_into_view = true;
                ui.ctx().memory_mut(|m| {
                    m.request_focus(Id::unique(prev.key()));
                    m.move_focus(egui::FocusDirection::None);
                });
            }
        }

        const GAP: f32 = 2.0;
        let size = Size {
            pad: 14.0,
            ..Size::CONTROL
        };
        let faces = WorkTab::ALL.map(|tab| {
            let tone = if self.tab == tab {
                Tone::Selected
            } else {
                Tone::Plain
            };
            Face::new(None, tr(tab.label()), tone, size)
        });
        let widths = faces.each_ref().map(|face| face.width(ui));
        let line = widths.iter().sum::<f32>() + GAP * (faces.len() - 1) as f32;
        // The focus ring stands out of its tab: the line keeps room for it on every side.
        let reach = glass::focus_reach(ui.ctx());
        let room = ui.available_width();
        let (area, _) = ui.allocate_exact_size(vec2(room, t::SIZE_TOUCH_MIN), Sense::hover());
        let mut strip = ui.new_child(egui::UiBuilder::new().max_rect(area.expand(reach)));
        let out = egui::ScrollArea::horizontal()
            .id_salt("work-tabs")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(&mut strip, |ui| {
                let (whole, _) = ui.allocate_exact_size(
                    vec2(line, t::SIZE_TOUCH_MIN) + egui::Vec2::splat(2.0 * reach),
                    Sense::hover(),
                );
                let mut x = whole.left() + reach;
                for ((tab, face), width) in WorkTab::ALL.into_iter().zip(faces).zip(widths) {
                    let selected = self.tab == tab;
                    let place = Rect::from_min_size(
                        egui::pos2(x, whole.top() + reach),
                        vec2(width, t::SIZE_TOUCH_MIN),
                    );
                    x += width + GAP;
                    let response = button_in(ui, place, Id::unique(tab.key()), face, true);
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(egui::Role::Tab, true, selected, tr(tab.label()))
                    });
                    if focus_active && selected {
                        response.request_focus();
                    }
                    if (bring_into_view && selected) || response.gained_focus() {
                        ui.scroll_to_rect(
                            place.expand2(vec2(crate::theme::plugin_metrics::gap(space::XXL), 0.0)),
                            None,
                        );
                    }
                    if response.clicked() {
                        self.tab = tab;
                    }
                }
            });
        super::coast::note_row(ui, &out);
        widgets::scroll_right_fade(ui, &out);
    }
}
