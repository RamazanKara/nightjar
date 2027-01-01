//! Compact, auto-hiding opaque stream toolbar for Nightjar 8.0 Workstation Mode: one line over the work,
//! with what is seldom used under More. Over a single window of a program it waits as a small arrow.
//!
//! Draws strictly on one neutral opaque surface with hairlines and one ruby action
//! (**zero stream-time blur**). Remains reachable by keyboard, pointer, and controller at all
//! times, including an always-usable local input release action.

use egui::{
    Align2, Area, Color32, Context, CornerRadius, CursorIcon, Frame, Id, Key, Margin, Order, Pos2,
    Rect, RichText, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};

use crate::strings::{en, tr, trf};
use crate::theme::{
    ERROR, OK, ON_SURFACE, ON_SURFACE_VARIANT, OUTLINE, OUTLINE_VARIANT, SURFACE_LOW,
    SURFACE_LOWEST, WARN, high_contrast, regular, semibold, space, text,
};
use crate::ui::design_tokens as t;
use crate::ui::glass;
use crate::ui::popover::{PopoverItem, PopoverLeading};
use crate::ui::widgets::{Size, Tone, button_with, focus_ring_inside, paint_lift};
use crate::ui::{Icon, icons};

use super::bar::{self, Button, Choice, Do, Mark, Part, State, step};
use super::dialogs::{WorkDialog, WorkDialogState};
use super::model::{
    PresentationMode, WorkDisplayEntry, WorkHostState, WorkIntent, WorkMember, WorkRole,
    WorkSessionPhase, WorkTab,
};
use super::rows::{self, Act};

pub const TOOLBAR_AREA_ID: &str = "work-stream-toolbar";
pub const TOOLBAR_REVEAL_ID: &str = "work-toolbar-reveal";
pub const TOOLBAR_RELEASE_INPUT_ID: &str = "work-toolbar-release-input";
pub const TOOLBAR_MODE_DESKTOP_ID: &str = "work-toolbar-mode-desktop";
pub const TOOLBAR_MODE_APPS_ID: &str = "work-toolbar-mode-apps";
pub const TOOLBAR_MIC_MUTE_ID: &str = "work-toolbar-mic-mute";
pub const TOOLBAR_FILES_ID: &str = "work-toolbar-files";
pub const TOOLBAR_CLIPBOARD_ID: &str = "work-toolbar-clipboard";
pub const TOOLBAR_VIEWERS_ID: &str = "work-toolbar-viewers";
pub const TOOLBAR_HANDOFF_ID: &str = "work-toolbar-handoff";
pub const TOOLBAR_HANDOFF_MODAL_ID: &str = "work-toolbar-handoff-modal";
pub const TOOLBAR_HANDOFF_CANCEL_ID: &str = "work-toolbar-handoff-cancel";
pub const TOOLBAR_HANDOFF_CONFIRM_ID: &str = "work-toolbar-handoff-confirm";
pub const TOOLBAR_DISCONNECT_ID: &str = "work-toolbar-disconnect";
pub const TOOLBAR_RESTART_ID: &str = "work-toolbar-restart";
pub const TOOLBAR_END_ID: &str = "work-toolbar-end";
pub const TOOLBAR_MORE_ID: &str = "work-toolbar-more";
pub const TOOLBAR_PIN_ID: &str = "work-toolbar-pin";

const TOP_EDGE_HOTZONE_PX: f32 = 14.0;
const DEFAULT_AUTO_HIDE_SECS: f64 = 3.5;

const ARROW_AREA_ID: &str = "work-stream-arrow";
/// Lower than a title bar of Windows (31 pixels), also on a device that shows two pixels as one point.
const ARROW_HEIGHT: f32 = 14.0;
const ARROW_WIDTH: f32 = 36.0;
/// The icon's box, and how wide the arrow in it is.
const ARROW_ICON: f32 = 20.0;
const ARROW_INK: f32 = 9.0;
const ARROW_DOT: f32 = 6.0;
/// Three of Windows' window buttons, half the arrow with a dot, and some air.
const WINDOW_BUTTONS: f32 = 174.0;

/// Which AI agent supervision bridge owns the projected [`WorkAgentHud`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorkAgentOrigin {
    /// Nightjar Desktop's local MCP computer-use bridge.
    Local,
    /// The remote Work host's `/api/native/v1/workstation/agent` bridge.
    Remote,
}

impl WorkAgentOrigin {
    /// Stable egui scope [`Id`] for origin-bound agent banner controls so a mid-click origin
    /// switch changes widget IDs and never cross-authorizes an unseen second agent.
    pub fn banner_scope_id(self) -> Id {
        Id::unique(("work-agent-origin", self))
    }

    /// Exact egui widget [`Id`] for an origin-scoped agent banner button
    /// (`agent-banner-approve`, `agent-banner-deny`, `agent-banner-reset`,
    /// `agent-banner-feed-toggle`).
    pub fn banner_button_id(self, base: &'static str) -> Id {
        crate::ui::stream_hud::agent_banner_button_id(base, Some(self.banner_scope_id()))
    }
}

/// Projected AI agent HUD snapshot tagged with its authoritative origin so actions triggered from
/// the banner (`Approve`, `Deny`, `Reset`) never cross-authorize an unseen second agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkAgentHud {
    pub origin: WorkAgentOrigin,
    pub snapshot: rubylight_native_api::mcp_ipc::AgentHudSnapshot,
}

/// Target for an AI agent supervision action from the Work toolbar or panic shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkAgentActionTarget {
    /// Route exclusively to the single agent origin that was displayed when clicked.
    Origin(WorkAgentOrigin),
    /// Global emergency stop/pause targeting both local and remote agents simultaneously.
    All,
}

impl WorkAgentActionTarget {
    pub const fn includes_local(self) -> bool {
        matches!(self, Self::Origin(WorkAgentOrigin::Local) | Self::All)
    }

    pub const fn includes_remote(self) -> bool {
        matches!(self, Self::Origin(WorkAgentOrigin::Remote) | Self::All)
    }
}

/// An AI agent banner or panic-shortcut action paired with its authoritative routing target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkAgentAction {
    pub action: crate::ui::stream_hud::AgentBannerAction,
    pub target: WorkAgentActionTarget,
}

/// Shown instead of a picture, and on the Work page, while Work has no window.
pub const NO_WINDOW_OPEN: &str = en("No window open on the second desktop");

/// A short message on an opaque surface of its own.
fn show_note(
    ctx: &Context,
    id: &str,
    (anchor, offset): (Align2, Vec2),
    (message, size): (&str, f32),
    ink: Color32,
) {
    Area::new(Id::unique(id))
        .order(Order::Foreground)
        .interactable(false)
        .fade_in(false)
        .anchor(anchor, offset)
        .show(ctx, |ui| {
            ui.set_max_width((ctx.content_rect().width() - 64.0).clamp(160.0, 640.0));
            opaque_bar_surface(ui, Margin::symmetric(14, 8), |ui| {
                ui.label(RichText::new(message).font(semibold(size)).color(ink));
            });
        });
}

/// Live snapshot consumed by [`WorkToolbar`] during an active workstation stream.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkToolbarState {
    pub generation: u64,
    pub revision: u64,
    pub role: WorkRole,
    pub can_control: bool,
    pub can_handoff: bool,
    pub desktop_presentation: bool,
    pub multi_app: bool,
    pub presentation: PresentationMode,
    pub active_display_id: Option<u64>,
    pub displays: Vec<WorkDisplayEntry>,
    pub viewers: Vec<WorkMember>,
    pub running_apps: Vec<String>,
    pub input_release_shortcut: String,
    pub sharing_active: bool,
    pub recording_active: bool,
    pub playback_active: bool,
    pub mic_active: bool,
    pub mic_muted: bool,
    pub clipboard_active: bool,
    pub active_transfers: usize,
    pub agent_hud: Option<WorkAgentHud>,
    pub agent_feed_open: bool,
    /// Optional status/error feedback from a remote host agent control action `(message, is_error)`.
    pub agent_feedback: Option<(String, bool)>,
    /// Why no picture shows, such as [`NO_WINDOW_OPEN`].
    pub picture_note: Option<&'static str>,
    /// That something typed or clicked didn't reach the PC.
    pub typing_note: Option<&'static str>,
}

impl Default for WorkToolbarState {
    fn default() -> Self {
        Self {
            generation: 0,
            revision: 0,
            role: WorkRole::None,
            can_control: false,
            can_handoff: false,
            desktop_presentation: false,
            multi_app: false,
            presentation: PresentationMode::Desktop,
            active_display_id: None,
            displays: Vec::new(),
            viewers: Vec::new(),
            running_apps: Vec::new(),
            input_release_shortcut: "Ctrl+Alt+Shift+R".to_owned(),
            sharing_active: false,
            recording_active: false,
            playback_active: false,
            mic_active: false,
            mic_muted: false,
            clipboard_active: false,
            active_transfers: 0,
            agent_hud: None,
            agent_feed_open: false,
            agent_feedback: None,
            picture_note: None,
            typing_note: None,
        }
    }
}

impl From<&WorkHostState> for WorkToolbarState {
    fn from(work: &WorkHostState) -> Self {
        let role = if work.self_is_controller() {
            WorkRole::Control
        } else if work.self_is_viewer() {
            WorkRole::Viewer
        } else {
            WorkRole::None
        };
        let clipboard_active = (work.grants.can_clipboard_read()
            && work.device_settings.clipboard_read_enabled)
            || (work.grants.can_clipboard_write() && work.device_settings.clipboard_write_enabled);
        Self {
            generation: work.generation,
            revision: work.revision,
            role,
            can_control: work.grants.can_control() && role == WorkRole::Control,
            can_handoff: work.grants.can_control()
                && role != WorkRole::Viewer
                && work.phase == WorkSessionPhase::Active,
            desktop_presentation: work.capabilities.desktop_presentation,
            multi_app: work.capabilities.multi_app,
            presentation: work.presentation,
            active_display_id: work.active_display_id,
            displays: work.displays.clone(),
            viewers: work.viewers.clone(),
            running_apps: work.running_app_names(),
            input_release_shortcut: work.input_release_shortcut.clone(),
            sharing_active: work.sharing_active || !work.viewers.is_empty(),
            recording_active: work.any_recording_active(),
            playback_active: work.playback_attached(),
            mic_active: work.microphone_attached(),
            mic_muted: work.device_settings.mic_muted,
            clipboard_active,
            active_transfers: work.active_transfer_count(),
            agent_hud: None,
            agent_feed_open: false,
            agent_feedback: None,
            picture_note: None,
            typing_note: None,
        }
    }
}

/// Auto-hiding opaque Work toolbar with integrated lifecycle confirmation dialogs.
#[derive(Clone, Debug)]
pub struct WorkToolbar {
    pub pinned: bool,
    pub auto_hide_delay_secs: f64,
    last_activity_secs: Option<f64>,
    viewers_open: bool,
    more_open: bool,
    /// More was opened with keys or a controller, which go on from its button.
    more_by_focus: bool,
    focus_first: bool,
    last_area_rect: Option<egui::Rect>,
    last_agent_banner_rect: Option<egui::Rect>,
    agent_feed_open_local: bool,
    agent_feed_open_remote: bool,
    last_agent_origin: Option<WorkAgentOrigin>,
    last_agent_action: Option<WorkAgentAction>,
    dialog: WorkDialogState,
    handoff_confirm_open: bool,
    focus_handoff_cancel: bool,
    /// It lies over a single window of a program, where it waits as the arrow.
    over_one_window: bool,
    /// Something on it was used that it needn't stay open for.
    used_up: bool,
}

impl Default for WorkToolbar {
    fn default() -> Self {
        Self {
            pinned: false,
            auto_hide_delay_secs: DEFAULT_AUTO_HIDE_SECS,
            last_activity_secs: None,
            viewers_open: false,
            more_open: false,
            more_by_focus: false,
            focus_first: false,
            last_area_rect: None,
            last_agent_banner_rect: None,
            agent_feed_open_local: false,
            agent_feed_open_remote: false,
            last_agent_origin: None,
            last_agent_action: None,
            dialog: WorkDialogState::default(),
            handoff_confirm_open: false,
            focus_handoff_cancel: false,
            over_one_window: false,
            used_up: false,
        }
    }
}

impl WorkToolbar {
    /// Explicitly reveals the full toolbar (e.g. from keyboard/controller shortcut) and focuses
    /// the always-usable input release control on the next frame.
    pub fn reveal(&mut self, now_secs: f64) {
        self.last_activity_secs = Some(now_secs);
        self.focus_first = true;
    }

    /// The person let go of the PC with the keyboard. Over a single window the keys are the toolbar's now.
    pub fn offer_keys(&mut self) {
        self.focus_first |= self.over_one_window;
    }

    /// The person goes on in the program: over a single window the keys are the PC's again, and an open
    /// toolbar becomes the arrow. Answers whether that changes anything.
    pub fn make_room(&mut self, ctx: &Context) -> bool {
        if !self.over_one_window || self.has_open_dialog() || self.more_open {
            return false;
        }
        let asked = std::mem::take(&mut self.focus_first);
        let focused = ctx.memory(|m| m.focused());
        if let Some(focused) = focused {
            ctx.memory_mut(|m| m.surrender_focus(focused));
        }
        let mut closed = false;
        if !self.pinned {
            closed = self.last_activity_secs.take().is_some();
            self.viewers_open = false;
        }
        asked || focused.is_some() || closed
    }

    /// Whether the toolbar takes a move, a press or the wheel at `pos`, or the program does.
    pub fn takes_pointer(&self, ctx: &Context, pos: Pos2) -> bool {
        self.hit_test_point(pos)
            || if self.over_one_window {
                // Where the pointer was in the last frame says nothing about a finger's press now.
                ctx.egui_is_using_pointer()
            } else {
                ctx.egui_wants_pointer_input()
            }
    }

    /// Whether it lies over a single window of a program, as drawn last.
    pub fn over_one_window(&self) -> bool {
        self.over_one_window
    }

    /// Toggles pinned visibility (disables auto-hide while pinned).
    pub fn toggle_pin(&mut self) {
        self.pinned = !self.pinned;
    }

    /// Returns whether the expanded toolbar is currently visible at `now_secs`.
    pub fn is_expanded(&self, now_secs: f64) -> bool {
        if self.pinned
            || (self.viewers_open && !self.over_one_window)
            || self.more_open
            || self.dialog.is_open()
            || self.handoff_confirm_open
        {
            return true;
        }
        self.last_activity_secs
            .is_some_and(|last| (now_secs - last) < self.auto_hide_delay_secs)
    }

    pub fn has_open_dialog(&self) -> bool {
        self.dialog.is_open() || self.handoff_confirm_open
    }

    pub fn active_dialog(&self) -> Option<&WorkDialog> {
        self.dialog.active()
    }

    pub fn close_dialog(&mut self) {
        self.dialog.close();
        self.handoff_confirm_open = false;
        self.focus_handoff_cancel = false;
    }

    /// Opens a confirmation dialog explicitly (used by coordinator tests and callers).
    pub fn open_dialog(&mut self, dialog: WorkDialog) {
        self.handoff_confirm_open = false;
        self.focus_handoff_cancel = false;
        self.dialog.open(dialog);
    }

    /// Resets transient confirmation dialogs and popovers when an attachment is invalidated (B2).
    pub fn reset_for_attachment(&mut self) {
        self.dialog.close();
        self.handoff_confirm_open = false;
        self.focus_handoff_cancel = false;
        self.viewers_open = false;
        self.more_open = false;
        self.focus_first = false;
        self.last_area_rect = None;
        self.last_agent_banner_rect = None;
        self.agent_feed_open_local = false;
        self.agent_feed_open_remote = false;
        self.last_agent_origin = None;
        self.last_agent_action = None;
    }

    /// Consumes the latest action clicked on the non-auto-hiding AI agent HUD banner, tagged
    /// with its routing target (`Origin(origin)` for Approve/Deny/Reset/ToggleFeed; `All` for
    /// emergency Pause/TakeOver).
    pub fn take_agent_action(&mut self) -> Option<WorkAgentAction> {
        self.last_agent_action.take()
    }

    /// Returns whether the currently projected AI agent banner's last-5 actions mini-feed is
    /// expanded.
    pub fn agent_feed_open(&self) -> bool {
        self.last_agent_origin
            .is_some_and(|origin| self.agent_feed_open_for(origin))
    }

    /// Returns whether the last-5 actions mini-feed is expanded for a specific agent `origin`.
    pub fn agent_feed_open_for(&self, origin: WorkAgentOrigin) -> bool {
        match origin {
            WorkAgentOrigin::Local => self.agent_feed_open_local,
            WorkAgentOrigin::Remote => self.agent_feed_open_remote,
        }
    }

    /// Returns the exact egui logical point rect of the rendered toolbar / popover area from
    /// the last frame, if drawn (H3).
    pub fn last_area_rect(&self) -> Option<egui::Rect> {
        self.last_area_rect
    }

    /// Top-edge auto-reveal hotzone height in egui logical points (H3).
    pub const fn top_edge_hotzone_pts() -> f32 {
        TOP_EDGE_HOTZONE_PX
    }

    /// Deterministic hit-test in egui logical points (H3): returns true if `pos` targets an
    /// open confirmation modal or menu, the last rendered toolbar/popover rect (collapsed or expanded),
    /// the clickable AI agent badge/feed (never the 2 px perimeter border), or the scaled
    /// top-edge reveal hotzone, which a single window doesn't have. Never relies on
    /// previous-frame egui pointer state!
    pub fn hit_test_point(&self, pos: egui::Pos2) -> bool {
        // A press beside the open menu closes it and goes no further.
        if self.dialog.is_open() || self.handoff_confirm_open || self.more_open {
            return true;
        }
        if pos.y <= TOP_EDGE_HOTZONE_PX && !self.over_one_window {
            return true;
        }
        self.last_area_rect.is_some_and(|rect| rect.contains(pos))
            || self
                .last_agent_banner_rect
                .is_some_and(|rect| rect.contains(pos))
    }

    /// Draws the opaque Work toolbar (and any open lifecycle confirmation dialog) and returns all
    /// [`WorkIntent`]s triggered on this frame.
    pub fn show(&mut self, ctx: &Context, state: &WorkToolbarState) -> Vec<WorkIntent> {
        let mut intents = Vec::new();
        let now = ctx.input(|i| i.time);
        self.over_one_window = matches!(state.presentation, PresentationMode::AppWindows);

        // Pointer approaching the top edge wakes the auto-hiding toolbar.
        if let Some(pointer) = ctx.input(|i| i.pointer.hover_pos())
            && pointer.y <= TOP_EDGE_HOTZONE_PX
            && !self.over_one_window
        {
            self.last_activity_secs = Some(now);
        }

        // Keyboard focus anywhere inside the toolbar keeps it open while navigating.
        let toolbar_focused = self.any_toolbar_control_focused(ctx, state);
        if toolbar_focused {
            self.last_activity_secs = Some(now);
        }

        // Escape collapses viewer strip or auto-hides the unpinned toolbar (when no modal is open).
        if !self.dialog.is_open()
            && !self.handoff_confirm_open
            && !self.more_open
            && ctx.input(|i| i.key_pressed(Key::Escape))
            && (self.viewers_open || ((toolbar_focused || self.over_one_window) && !self.pinned))
        {
            if self.viewers_open {
                self.viewers_open = false;
            } else {
                self.last_activity_secs = None;
            }
        }
        if self.over_one_window && self.focus_first {
            // The shortcut doesn't know the time of this frame.
            self.last_activity_secs = Some(now);
        }

        if !self.more_open {
            // What it was open for may be gone, such as the attachment.
            rows::close_menu(ctx, Id::unique(TOOLBAR_MORE_ID));
        }
        let expanded = self.is_expanded(now);
        let focus_first = std::mem::take(&mut self.focus_first);

        let arrow = self.over_one_window && !expanded;
        let area = Area::new(Id::unique(if arrow {
            ARROW_AREA_ID
        } else {
            TOOLBAR_AREA_ID
        }))
        .order(Order::Foreground)
        .fade_in(false);
        let area = if arrow {
            area.pivot(Align2::CENTER_TOP)
                .fixed_pos(arrow_place(ctx.content_rect()))
        } else {
            area.anchor(Align2::CENTER_TOP, vec2(0.0, 8.0))
        };
        let area_resp = area.show(ctx, |ui| {
            if arrow {
                self.viewers_open = false;
                self.show_arrow(ui, state, now);
            } else if expanded {
                self.show_expanded(ui, state, now, focus_first, &mut intents);
            } else {
                self.show_collapsed_handle(ui, state, now, &mut intents);
            }
        });
        self.last_area_rect = Some(area_resp.response.rect);

        if self.over_one_window {
            if std::mem::take(&mut self.used_up) {
                self.make_room(ctx);
                if !self.pinned {
                    self.last_activity_secs = None;
                }
            } else if expanded
                && !self.has_open_dialog()
                && ctx
                    .input(|i| i.pointer.hover_pos())
                    .is_some_and(|pointer| area_resp.response.rect.contains(pointer))
            {
                self.last_activity_secs = Some(now);
            }
        } else if area_resp.response.hovered() {
            self.last_activity_secs = Some(now);
        }

        // Non-auto-hiding AI agent safety HUD sits OUTSIDE `show_expanded` so auto-hide never
        // suppresses the perimeter border, pinned badge, or Pause/Take over controls.
        let mut feedback_y = (area_resp.response.rect.bottom() + 8.0).max(12.0);
        if let Some(projected) = state.agent_hud.as_ref().filter(|projected| {
            let h = &projected.snapshot;
            h.active
                || h.paused
                || matches!(
                    h.state,
                    rubylight_native_api::mcp_ipc::AgentState::AwaitingApproval
                        | rubylight_native_api::mcp_ipc::AgentState::Killed
                )
        }) {
            self.last_agent_origin = Some(projected.origin);
            let origin_feed_open = match projected.origin {
                WorkAgentOrigin::Local => &mut self.agent_feed_open_local,
                WorkAgentOrigin::Remote => &mut self.agent_feed_open_remote,
            };
            let mut feed_open = *origin_feed_open || state.agent_feed_open;
            let y_offset = feedback_y;
            let (action, rect) = crate::ui::stream_hud::agent_banner_with_rect_scoped(
                ctx,
                &projected.snapshot,
                &mut feed_open,
                y_offset,
                Some(projected.origin.banner_scope_id()),
            );
            self.last_agent_banner_rect = rect;
            *origin_feed_open = feed_open;
            if let Some(banner_rect) = rect {
                feedback_y = banner_rect.bottom() + 6.0;
            }
            if let Some(action) = action {
                let target = match action {
                    // Emergency stop/pause stays global across local + remote bridges.
                    crate::ui::stream_hud::AgentBannerAction::TakeOver
                    | crate::ui::stream_hud::AgentBannerAction::PauseAgent => {
                        WorkAgentActionTarget::All
                    }
                    // Approval, denial, reset, and feed toggles apply exclusively to the
                    // displayed agent's origin so clicking one never mutates an unseen second.
                    crate::ui::stream_hud::AgentBannerAction::Approve
                    | crate::ui::stream_hud::AgentBannerAction::Deny
                    | crate::ui::stream_hud::AgentBannerAction::Reset
                    | crate::ui::stream_hud::AgentBannerAction::ToggleFeed => {
                        WorkAgentActionTarget::Origin(projected.origin)
                    }
                };
                self.last_agent_action = Some(WorkAgentAction { action, target });
            }
        } else {
            self.last_agent_banner_rect = None;
            self.last_agent_origin = None;
        }
        if let Some((message, is_error)) = state
            .agent_feedback
            .as_ref()
            .filter(|(msg, _)| !msg.trim().is_empty())
        {
            let ink = if *is_error { *ERROR } else { *ON_SURFACE };
            show_note(
                ctx,
                "work-agent-feedback",
                (Align2::CENTER_TOP, vec2(0.0, feedback_y)),
                (message, text::LABEL),
                ink,
            );
        }

        if let Some(note) = state.picture_note {
            show_note(
                ctx,
                "work-no-picture",
                (Align2::CENTER_CENTER, Vec2::ZERO),
                (tr(note), text::BODY),
                *ON_SURFACE,
            );
        }
        if let Some(note) = state.typing_note {
            show_note(
                ctx,
                "work-lost-input",
                (Align2::CENTER_BOTTOM, vec2(0.0, -24.0)),
                (tr(note), text::BODY),
                *ON_SURFACE,
            );
        }

        // Lifecycle confirmation dialogs render above everything with Cancel focused by default.
        self.dialog.show(ctx, &mut intents);
        if !self.dialog.is_open() && self.handoff_confirm_open {
            self.show_handoff_confirm(ctx, state, &mut intents);
        }

        intents
    }

    fn show_handoff_confirm(
        &mut self,
        ctx: &Context,
        state: &WorkToolbarState,
        intents: &mut Vec<WorkIntent>,
    ) {
        if !state.can_handoff {
            self.handoff_confirm_open = false;
            self.focus_handoff_cancel = false;
            return;
        }
        let focus_cancel = std::mem::take(&mut self.focus_handoff_cancel);
        let (title, body, confirm_label) = if state.role == WorkRole::Control {
            (
                tr("Hand off control"),
                tr(
                    "Give up control of the second desktop? Another approved device can take over while your apps keep running on the PC.",
                ),
                tr("Hand off control"),
            )
        } else {
            (
                tr("Continue here"),
                tr(
                    "Take control of the second desktop on this device? The other device will stop sending input.",
                ),
                tr("Continue here"),
            )
        };
        let mut answer = None;
        let should_close = rows::question(ctx, TOOLBAR_HANDOFF_MODAL_ID, |ui| {
            rows::asks(ui, title);
            rows::body(ui, body, *ON_SURFACE);
            let acts = [
                Act::new(Id::unique(TOOLBAR_HANDOFF_CANCEL_ID), tr("Cancel")),
                Act::new(Id::unique(TOOLBAR_HANDOFF_CONFIRM_ID), confirm_label).tone(Tone::Primary),
            ];
            answer = rows::answers(ui, &acts, focus_cancel);
        });
        if answer == Some(1) {
            intents.push(WorkIntent::Handoff);
        }
        if answer.is_some() || should_close {
            self.handoff_confirm_open = false;
        }
    }

    /// The toolbar over a single window until it is used: a small tab on the upper edge. It opens with a
    /// press, never by itself.
    fn show_arrow(&mut self, ui: &mut Ui, state: &WorkToolbarState, now: f64) {
        let mut says = tr("Second desktop toolbar").to_owned();
        let dot = running_now(state);
        if let Some((_, words)) = dot {
            says = format!("{says}\n{words}");
        }
        let aside = if dot.is_some() {
            ARROW_DOT + crate::theme::plugin_metrics::gap(space::XS)
        } else {
            0.0
        };
        let (rect, _) =
            ui.allocate_exact_size(vec2(ARROW_WIDTH + aside, ARROW_HEIGHT), Sense::hover());
        let response = ui
            .interact(rect, Id::unique(TOOLBAR_REVEAL_ID), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &says));

        let (fill, width, edge) = bar_colors();
        let round = CornerRadius {
            nw: 0,
            ne: 0,
            sw: 6,
            se: 6,
        };
        let mut shapes = vec![
            Shape::rect_filled(rect, round, fill),
            Shape::rect_stroke(rect, round, Stroke::new(width, edge), StrokeKind::Inside),
        ];
        let feel = glass::feel(ui.ctx(), &response, 1.0, 1.0);
        paint_lift(&mut shapes, ui.ctx(), rect, 6.0, feel.lift);
        let icon = Rect::from_center_size(
            rect.center() + vec2(aside / 2.0, 0.0),
            vec2(ARROW_ICON, ARROW_ICON),
        );
        if let Some((ink, _)) = dot {
            let left = icon.center().x
                - ARROW_INK / 2.0
                - crate::theme::plugin_metrics::gap(space::XS)
                - ARROW_DOT / 2.0;
            let middle = pos2(left, rect.center().y);
            shapes.push(Shape::circle_filled(middle, ARROW_DOT / 2.0, ink));
        }
        shapes.extend(icons::shapes(Icon::Down, icon, *ON_SURFACE));
        ui.painter().extend(shapes);
        if response.has_focus() {
            focus_ring_inside(ui.painter(), rect, 6);
        }

        if response.clicked() {
            self.last_activity_secs = Some(now);
            // Opened with the pointer it leaves the keys to the PC.
            self.focus_first = response.has_focus();
        }
        let release = release_words(state).unwrap_or_else(|| tr("Release input").to_owned());
        let _ = response.on_hover_text(format!("{says}\n{release}"));
    }

    fn show_collapsed_handle(
        &mut self,
        ui: &mut Ui,
        state: &WorkToolbarState,
        now: f64,
        intents: &mut Vec<WorkIntent>,
    ) {
        const MARGIN: i8 = 6;
        let release = release_words(state);
        // Always-usable local input release stays one action away even when collapsed.
        let line = [vec![
            Part::States(
                running_now(state)
                    .into_iter()
                    .map(|(dot, words)| State {
                        dot,
                        words,
                        words_to: 0,
                    })
                    .collect(),
            ),
            Part::Button(Button {
                words_to: step::ICONS,
                ..Button::new(
                    Do::Reveal,
                    TOOLBAR_REVEAL_ID,
                    Mark::Icon(Icon::Down),
                    tr("Second desktop toolbar"),
                )
            }),
            Part::Button(release_button(&release)),
        ]];
        let room = bar_room(ui, MARGIN);
        opaque_bar_surface(ui, Margin::same(MARGIN), |ui| {
            match bar::show(ui, room, &line).used {
                Some(Do::Reveal) => self.reveal(now),
                Some(Do::Release) => intents.push(WorkIntent::ReleaseInput),
                _ => {}
            }
        });
    }

    fn show_expanded(
        &mut self,
        ui: &mut Ui,
        state: &WorkToolbarState,
        now: f64,
        focus_first: bool,
        intents: &mut Vec<WorkIntent>,
    ) {
        const MARGIN: i8 = 8;
        let room = bar_room(ui, MARGIN);
        opaque_bar_surface(ui, Margin::same(MARGIN), |ui| {
            let drawn = self.show_line(ui, state, room);
            // The first stop for keyboard and controller.
            if focus_first {
                let release = Id::unique(TOOLBAR_RELEASE_INPUT_ID);
                ui.ctx().memory_mut(|m| m.request_focus(release));
            }
            if let Some(what) = drawn.used {
                self.run(what, state, now, intents);
            }
            let opened = drawn.used == Some(Do::More);
            if let Some(what) = self.show_more(ui.ctx(), state, &drawn.left_out, opened) {
                self.run(what, state, now, intents);
            }
            if self.viewers_open {
                ui.set_max_width(drawn.width.max(300.0_f32.min(room)));
                ui.add_space(crate::theme::plugin_metrics::gap(space::S));
                ui.separator();
                ui.add_space(crate::theme::plugin_metrics::gap(space::S));
                self.show_viewer_management(ui, state, now, intents);
            }
        });
    }

    /// The one line of the open toolbar: input first, then the view, what is used all the time, what is
    /// the case at the moment, and the ways to leave at the end.
    fn show_line(&self, ui: &mut Ui, state: &WorkToolbarState, room: f32) -> bar::Drawn {
        let release = release_words(state);
        let lit = |on: bool| if on { Tone::Selected } else { Tone::Bare };

        let mut quick = Vec::new();
        if state.mic_active && state.can_control {
            let (mark, words) = if state.mic_muted {
                (Mark::MicOff, tr("Unmute mic"))
            } else {
                (Mark::Icon(Icon::Mic), tr("Mute mic"))
            };
            quick.push(Part::Button(Button {
                tone: lit(state.mic_muted),
                stays_to: step::LAST,
                ..Button::new(Do::Mic, TOOLBAR_MIC_MUTE_ID, mark, words)
            }));
        }
        let files = files_words(state);
        quick.push(Part::Button(Button {
            count: state.active_transfers,
            tone: lit(state.active_transfers > 0),
            stays_to: step::FILES,
            ..Button::new(
                Do::Files,
                TOOLBAR_FILES_ID,
                Mark::Icon(Icon::Folder),
                &files,
            )
        }));
        quick.push(Part::Button(Button {
            long: state.clipboard_active.then(|| tr("Clipboard · On")),
            tone: lit(state.clipboard_active),
            stays_to: step::FILES,
            ..Button::new(
                Do::Clipboard,
                TOOLBAR_CLIPBOARD_ID,
                Mark::Clipboard,
                tr("Clipboard"),
            )
        }));
        let audience = audience_words(state);
        quick.push(Part::Button(Button {
            count: state.viewers.len(),
            tone: lit(self.viewers_open),
            stays_to: step::AUDIENCE,
            ..Button::new(
                Do::Audience,
                TOOLBAR_VIEWERS_ID,
                Mark::Icon(Icon::Eye),
                &audience,
            )
        }));

        let mut leave = vec![
            Part::Button(Button {
                words_to: 0,
                ..Button::new(
                    Do::More,
                    TOOLBAR_MORE_ID,
                    Mark::Icon(Icon::Dots),
                    tr("More"),
                )
            }),
            Part::Button(Button {
                hint: Some(tr("Leaves the second desktop running on the PC.")),
                words_to: step::LEAVE,
                ..Button::new(
                    Do::Disconnect,
                    TOOLBAR_DISCONNECT_ID,
                    Mark::Icon(Icon::Exit),
                    tr("Leave"),
                )
            }),
        ];
        if state.can_control {
            leave.push(Part::Button(Button {
                hint: Some(tr("Ends the second desktop and discards unsaved changes.")),
                tone: Tone::Danger,
                words_to: step::LEAVE,
                stays_to: step::END,
                ..Button::new(
                    Do::End,
                    TOOLBAR_END_ID,
                    Mark::Icon(Icon::Power),
                    tr("End second desktop"),
                )
            }));
        }

        let line = [
            vec![Part::Button(release_button(&release))],
            vec![Part::Switch(view_choices(state))],
            quick,
            vec![Part::States(states_now(state))],
            leave,
        ];
        bar::show(ui, room, &line)
    }

    /// What More holds: what had no room on the line, then the displays and what is seldom used.
    /// Answers what was picked.
    fn show_more(
        &mut self,
        ctx: &Context,
        state: &WorkToolbarState,
        left_out: &[Do],
        opened: bool,
    ) -> Option<Do> {
        let more = Id::unique(TOOLBAR_MORE_ID);
        if opened {
            self.more_by_focus = ctx.memory(|m| m.has_focus(more));
        }
        let entries = self.more_entries(state, left_out);
        let items: Vec<PopoverItem> = entries.iter().map(|(_, item)| item.clone()).collect();
        let picked = rows::menu_of(ctx, more, opened, &items);
        let open = rows::menu_is_open(ctx);
        if self.more_open && !open && !self.more_by_focus {
            // The menu gives the focus to its button. After a press that would keep the keys from the PC.
            ctx.memory_mut(|m| m.surrender_focus(more));
        }
        self.more_open = open;
        picked.map(|n| entries[n].0)
    }

    fn more_entries(&self, state: &WorkToolbarState, left_out: &[Do]) -> Vec<(Do, PopoverItem)> {
        let entry = |what: Do, id: String, icon: Icon, label: String, selected: bool| {
            let item = PopoverItem {
                id,
                label,
                count: None,
                selected,
                leading: PopoverLeading::Icon(icon),
            };
            (what, item)
        };
        let mut entries = Vec::new();
        for choice in view_choices(state) {
            if left_out.contains(&choice.what) {
                entries.push(entry(
                    choice.what,
                    choice.words.to_owned(),
                    choice.icon,
                    choice.words.to_owned(),
                    choice.current,
                ));
            }
        }
        let mut plain = |what: Do, id: &str, icon: Icon, label: String| {
            entries.push(entry(what, id.to_owned(), icon, label, false));
        };
        let missing = |what: Do| left_out.contains(&what);
        if missing(Do::Mic) {
            let words = if state.mic_muted {
                tr("Unmute mic")
            } else {
                tr("Mute mic")
            };
            plain(Do::Mic, TOOLBAR_MIC_MUTE_ID, Icon::Mic, words.to_owned());
        }
        if missing(Do::Files) {
            plain(
                Do::Files,
                TOOLBAR_FILES_ID,
                Icon::Folder,
                files_words(state),
            );
        }
        if missing(Do::Clipboard) {
            let words = if state.clipboard_active {
                tr("Clipboard · On")
            } else {
                tr("Clipboard")
            };
            plain(
                Do::Clipboard,
                TOOLBAR_CLIPBOARD_ID,
                Icon::Link,
                words.to_owned(),
            );
        }
        if missing(Do::Audience) {
            plain(
                Do::Audience,
                TOOLBAR_VIEWERS_ID,
                Icon::Eye,
                audience_words(state),
            );
        }
        if state.displays.len() > 1 && can_show_desktop(state) {
            for (n, display) in state.displays.iter().enumerate() {
                let label = if display.label.is_empty() {
                    trf("Display {}", &[&(n + 1).to_string()])
                } else {
                    display.label.clone()
                };
                let current = state.active_display_id == Some(display.id)
                    || matches!(
                        state.presentation,
                        PresentationMode::SingleMonitor { display_id } if display_id == display.id
                    );
                entries.push(entry(
                    Do::Display(display.id),
                    format!("work-toolbar-display-{}", display.id),
                    Icon::Monitor,
                    label,
                    current,
                ));
            }
        }
        let mut plain = |what: Do, id: &str, icon: Icon, words: &str| {
            entries.push(entry(what, id.to_owned(), icon, words.to_owned(), false));
        };
        if state.can_handoff {
            let words = if state.role == WorkRole::Control {
                tr("Hand off control")
            } else {
                tr("Continue here")
            };
            plain(Do::Handoff, TOOLBAR_HANDOFF_ID, Icon::Link, words);
        }
        if state.can_control {
            plain(
                Do::Restart,
                TOOLBAR_RESTART_ID,
                Icon::Refresh,
                tr("Restart second desktop"),
            );
        }
        if self.pinned {
            plain(Do::Pin, TOOLBAR_PIN_ID, Icon::EyeOff, tr("Auto-hide"));
        } else {
            plain(Do::Pin, TOOLBAR_PIN_ID, Icon::Lock, tr("Pin"));
        }
        if missing(Do::End) {
            plain(Do::End, TOOLBAR_END_ID, Icon::Power, tr("End second desktop"));
        }
        entries
    }

    /// Does what was used on the line or picked from More.
    fn run(&mut self, what: Do, state: &WorkToolbarState, now: f64, intents: &mut Vec<WorkIntent>) {
        self.last_activity_secs = Some(now);
        // The microphone's button shows what it did, and the others open something on the toolbar.
        self.used_up = !matches!(
            what,
            Do::Reveal | Do::More | Do::Mic | Do::Audience | Do::Pin
        );
        match what {
            Do::Reveal | Do::More => {}
            Do::Release => intents.push(WorkIntent::ReleaseInput),
            Do::Desktop => {
                if !can_show_desktop(state)
                    || matches!(state.presentation, PresentationMode::Desktop)
                {
                    return;
                }
                if !self.ask_about_sharing(state, PresentationMode::Desktop) {
                    intents.push(WorkIntent::SwitchPresentation(PresentationMode::Desktop));
                }
            }
            Do::Apps => {
                if can_show_apps(state)
                    && !matches!(state.presentation, PresentationMode::AppWindows)
                {
                    intents.push(WorkIntent::SwitchPresentation(PresentationMode::AppWindows));
                }
            }
            Do::Display(display_id) => {
                if !can_show_desktop(state) {
                    return;
                }
                let target = PresentationMode::SingleMonitor { display_id };
                let shows_more = matches!(state.presentation, PresentationMode::AppWindows);
                if !(shows_more && self.ask_about_sharing(state, target)) {
                    intents.push(WorkIntent::SelectActiveDisplay { display_id });
                }
            }
            Do::Mic => intents.push(WorkIntent::ToggleMicrophoneMute),
            Do::Files => intents.push(WorkIntent::OpenWorkTab(WorkTab::Files)),
            Do::Clipboard => intents.push(WorkIntent::OpenWorkTab(WorkTab::Devices)),
            Do::Audience => self.viewers_open = !self.viewers_open,
            Do::Handoff => {
                self.handoff_confirm_open = true;
                self.focus_handoff_cancel = true;
            }
            Do::Restart => self.dialog.open(WorkDialog::RestartWorkstation {
                expected_generation: state.generation,
                expected_revision: state.revision,
                affected_apps: state.running_apps.clone(),
            }),
            Do::Pin => self.pinned = !self.pinned,
            Do::Disconnect => intents.push(WorkIntent::Disconnect),
            Do::End => self.dialog.open(WorkDialog::EndWorkstation {
                expected_generation: state.generation,
                expected_revision: state.revision,
                running_apps: state.running_apps.clone(),
            }),
        }
    }

    /// Asks before others who watch see more than they do now. Answers whether anybody does.
    fn ask_about_sharing(&mut self, state: &WorkToolbarState, target: PresentationMode) -> bool {
        let others: Vec<&WorkMember> = state.viewers.iter().filter(|v| !v.is_self).collect();
        if others.is_empty() {
            return false;
        }
        self.dialog.open(WorkDialog::ConfirmDesktopSharing {
            expected_generation: state.generation,
            expected_revision: state.revision,
            target,
            viewer_visit_ids: others.iter().map(|v| v.visit_id).collect(),
            viewer_count: others.len(),
            viewer_names: others.iter().map(|v| v.device.clone()).collect(),
        });
        true
    }

    fn show_viewer_management(
        &mut self,
        ui: &mut Ui,
        state: &WorkToolbarState,
        now: f64,
        intents: &mut Vec<WorkIntent>,
    ) {
        ui.label(
            RichText::new(tr("Current audience"))
                .font(semibold(text::LABEL))
                .color(*ON_SURFACE),
        );
        ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
        if state.viewers.is_empty() {
            ui.label(
                RichText::new(tr("No paired viewers are currently watching."))
                    .font(regular(text::CAPTION))
                    .color(*ON_SURFACE_VARIANT),
            );
            return;
        }
        for viewer in &state.viewers {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = crate::theme::plugin_metrics::gap(space::S);
                ui.label(
                    RichText::new(&viewer.device)
                        .font(semibold(text::LABEL))
                        .color(*ON_SURFACE),
                );
                if !viewer.since_label.is_empty() {
                    ui.label(
                        RichText::new(tr(&viewer.since_label))
                            .font(regular(text::CAPTION))
                            .color(*ON_SURFACE_VARIANT),
                    );
                }
                if state.can_control && !viewer.is_self && viewer.visit_id != 0 {
                    let remove = compact_button(
                        ui,
                        Id::unique(("work-toolbar-remove-viewer", viewer.visit_id)),
                        Some(Icon::Close),
                        tr("Remove"),
                        Tone::Danger,
                    );
                    if remove.clicked() {
                        self.last_activity_secs = Some(now);
                        intents.push(WorkIntent::RemoveViewer {
                            visit_id: viewer.visit_id,
                        });
                    }
                }
            });
        }
    }

    fn any_toolbar_control_focused(&self, ctx: &Context, state: &WorkToolbarState) -> bool {
        let Some(focused) = ctx.memory(|m| m.focused()) else {
            return false;
        };
        let fixed = [
            Id::unique(TOOLBAR_REVEAL_ID),
            Id::unique(TOOLBAR_RELEASE_INPUT_ID),
            Id::unique(TOOLBAR_MODE_DESKTOP_ID),
            Id::unique(TOOLBAR_MODE_APPS_ID),
            Id::unique(TOOLBAR_MIC_MUTE_ID),
            Id::unique(TOOLBAR_FILES_ID),
            Id::unique(TOOLBAR_CLIPBOARD_ID),
            Id::unique(TOOLBAR_VIEWERS_ID),
            Id::unique(TOOLBAR_MORE_ID),
            Id::unique(TOOLBAR_DISCONNECT_ID),
            Id::unique(TOOLBAR_END_ID),
        ];
        if fixed.contains(&focused) {
            return true;
        }
        state
            .viewers
            .iter()
            .any(|v| Id::unique(("work-toolbar-remove-viewer", v.visit_id)) == focused)
    }
}

/// The middle of the arrow's upper side in a single window. The PC sends the program's own title bar, and a
/// program has nothing that is used less here, because this device moves the window by its own frame. The
/// title or tabs start on the left, a search field is in the middle (Office, Teams, Visual Studio Code) and
/// the window buttons are on the right. What lies between the last two is free.
fn arrow_place(window: Rect) -> Pos2 {
    let width = window.width();
    let free = (width * 0.75).min(width - WINDOW_BUTTONS);
    pos2(window.left() + free.max(width * 0.5), window.top())
}

/// What nobody may miss while the toolbar is closed.
fn running_now(state: &WorkToolbarState) -> Option<(Color32, &'static str)> {
    if state.recording_active {
        Some((*ERROR, tr("Recording active")))
    } else if state.sharing_active {
        Some((*OK, tr("Sharing active")))
    } else {
        None
    }
}

/// How wide the toolbar's line can be inside a surface with this margin.
fn bar_room(ui: &Ui, margin: i8) -> f32 {
    ui.ctx().content_rect().width() - 24.0 - 2.0 * f32::from(margin)
}

fn release_words(state: &WorkToolbarState) -> Option<String> {
    (!state.input_release_shortcut.is_empty())
        .then(|| trf("Release input ({})", &[&state.input_release_shortcut]))
}

fn release_button(long: &Option<String>) -> Button<'_> {
    Button {
        long: long.as_deref(),
        tone: Tone::Primary,
        words_to: step::ICONS,
        ..Button::new(
            Do::Release,
            TOOLBAR_RELEASE_INPUT_ID,
            Mark::Icon(Icon::Keyboard),
            tr("Release input"),
        )
    }
}

fn files_words(state: &WorkToolbarState) -> String {
    if state.active_transfers > 0 {
        trf("Files ({})", &[&state.active_transfers.to_string()])
    } else {
        tr("Files").to_owned()
    }
}

fn audience_words(state: &WorkToolbarState) -> String {
    if state.viewers.is_empty() {
        tr("Audience (0)").to_owned()
    } else {
        trf("Audience ({})", &[&state.viewers.len().to_string()])
    }
}

fn is_controller(state: &WorkToolbarState) -> bool {
    state.can_control && state.role == WorkRole::Control
}

fn can_show_desktop(state: &WorkToolbarState) -> bool {
    is_controller(state) && state.desktop_presentation
}

fn can_show_apps(state: &WorkToolbarState) -> bool {
    is_controller(state) && state.multi_app
}

/// The two views of a workstation, if there is another one to go to from here.
fn view_choices(state: &WorkToolbarState) -> Vec<Choice<'static>> {
    let desktop = matches!(state.presentation, PresentationMode::Desktop);
    let apps = matches!(state.presentation, PresentationMode::AppWindows);
    let (to_desktop, to_apps) = (
        can_show_desktop(state) && !desktop,
        can_show_apps(state) && !apps,
    );
    let mut choices = Vec::new();
    if !to_desktop && !to_apps {
        return choices;
    }
    if to_desktop || desktop {
        choices.push(Choice {
            what: Do::Desktop,
            id: Id::unique(TOOLBAR_MODE_DESKTOP_ID),
            icon: Icon::Monitor,
            words: tr("Desktop"),
            current: desktop,
        });
    }
    if to_apps || apps {
        choices.push(Choice {
            what: Do::Apps,
            id: Id::unique(TOOLBAR_MODE_APPS_ID),
            icon: Icon::App,
            words: tr("App windows"),
            current: apps,
        });
    }
    choices
}

/// What is the case at the moment and worth a dot.
fn states_now(state: &WorkToolbarState) -> Vec<State<'static>> {
    let viewer = state.role == WorkRole::Viewer;
    [
        (
            viewer,
            *WARN,
            tr("View · You can watch but can’t send input"),
        ),
        (state.sharing_active, *OK, tr("Sharing")),
        (state.recording_active, *ERROR, tr("Recording")),
        (state.playback_active, *OK, tr("Audio")),
    ]
    .into_iter()
    .filter(|(on, ..)| *on)
    .map(|(_, dot, words)| State {
        dot,
        words,
        words_to: step::STATES,
    })
    .collect()
}

/// The fill, the width of the edge and its ink. Opaque over the video, with a hairline: nothing is blurred
/// while a stream runs.
fn bar_colors() -> (Color32, f32, Color32) {
    if high_contrast() {
        (*SURFACE_LOWEST, 2.0, *OUTLINE)
    } else {
        (*SURFACE_LOW, 1.0, *OUTLINE_VARIANT)
    }
}

fn opaque_bar_surface(ui: &mut Ui, margin: Margin, add: impl FnOnce(&mut Ui)) {
    let place = ui.painter().add(Shape::Noop);
    let rect = Frame::new()
        .inner_margin(margin)
        .show(ui, add)
        .response
        .rect;
    let (fill, width, ink) = bar_colors();
    let mut shapes = Vec::new();
    glass::solid(
        &mut shapes,
        ui.ctx(),
        rect,
        crate::theme::plugin_metrics::surface(t::RADIUS_PANEL),
        fill,
    );
    glass::rim(
        &mut shapes,
        ui.ctx(),
        rect,
        crate::theme::plugin_metrics::surface(t::RADIUS_PANEL),
        width,
        &|_| ink,
    );
    ui.painter().set(place, Shape::Vec(shapes));
}

fn compact_button(
    ui: &mut Ui,
    id: Id,
    icon: Option<Icon>,
    label: &str,
    tone: Tone,
) -> egui::Response {
    let size = Size {
        height: t::SIZE_TOUCH_MIN,
        pad: 10.0,
        font: text::LABEL,
    };
    button_with(ui, Some(id), icon, label, None, tone, size)
}

#[cfg(test)]
mod agent_hud_tests {
    use super::*;
    use crate::theme;
    use rubylight_native_api::mcp_ipc::{
        AgentActionEntry, AgentActionOutcome, AgentHudSnapshot, AgentState, DEFAULT_PANIC_HOTKEY,
    };

    #[test]
    fn agent_banner_stays_visible_when_toolbar_auto_hides_and_hit_tests_only_badge() {
        crate::strings::with_lang(crate::strings::Lang::En, || {
            let ctx = Context::default();
            theme::own_look(theme::Look::Night);
            theme::apply(&ctx);
            theme::set_over_video(&ctx, true);

            let mut toolbar = WorkToolbar::default();
            toolbar.reveal(0.0);
            let state = WorkToolbarState {
                agent_hud: Some(WorkAgentHud {
                    origin: WorkAgentOrigin::Local,
                    snapshot: AgentHudSnapshot {
                        enabled: true,
                        active: true,
                        paused: false,
                        state: AgentState::Active,
                        takeover_hotkey: DEFAULT_PANIC_HOTKEY.to_owned(),
                        cooldown_remaining_ms: 0,
                        recent_actions: vec![AgentActionEntry {
                            timestamp_ms: 1000,
                            tool: "mouse_click".to_owned(),
                            summary: "left click".to_owned(),
                            outcome: AgentActionOutcome::Allowed,
                        }],
                    },
                }),
                ..WorkToolbarState::default()
            };

            // Run past DEFAULT_AUTO_HIDE_SECS without focus on the toolbar so it collapses.
            let mut out_shapes = Vec::new();
            for time in [0.0, 10.0, 10.1] {
                if time == 10.0 {
                    ctx.memory_mut(|m| m.surrender_focus(Id::unique(TOOLBAR_RELEASE_INPUT_ID)));
                }
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        time: Some(time),
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(1280.0, 720.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        let _ = toolbar.show(ui.ctx(), &state);
                    },
                );
                out.textures_delta.clear();
                out_shapes = out.shapes;
            }
            assert!(
                !toolbar.is_expanded(10.1),
                "toolbar must collapse after auto-hide timeout"
            );
            let badge_rect = toolbar
                .last_agent_banner_rect
                .expect("agent badge must remain rendered while collapsed");
            assert!(
                toolbar.hit_test_point(badge_rect.center()),
                "clickable badge must hit-test true"
            );
            assert!(
                !toolbar.hit_test_point(egui::pos2(1.0, 360.0)),
                "2 px perimeter border must NOT intercept stream pointer input"
            );

            let mut saw_blur = false;
            let mut saw_label = false;
            fn walk(shape: &Shape, saw_blur: &mut bool, saw_label: &mut bool) {
                match shape {
                    Shape::Vec(v) => v.iter().for_each(|s| walk(s, saw_blur, saw_label)),
                    Shape::Rect(r) if r.blur_width > 0.0 => *saw_blur = true,
                    Shape::Text(t) if t.galley.text().contains("AI AGENT ACTIVE") => {
                        *saw_label = true
                    }
                    _ => {}
                }
            }
            out_shapes
                .iter()
                .for_each(|c| walk(&c.shape, &mut saw_blur, &mut saw_label));
            assert!(saw_label, "AI AGENT ACTIVE badge must stay visible");
            assert!(!saw_blur, "Work toolbar agent HUD must be zero-blur");

            // Clicking Pause through WorkToolbar records PauseAgent on take_agent_action().
            let pause_pos = ctx
                .read_response(Id::unique("agent-banner-pause"))
                .unwrap()
                .rect
                .center();
            for events in [
                vec![
                    egui::Event::PointerMoved(pause_pos),
                    egui::Event::PointerButton {
                        pos: pause_pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Default::default(),
                    },
                ],
                vec![egui::Event::PointerButton {
                    pos: pause_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                }],
            ] {
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        time: Some(10.2),
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(1280.0, 720.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        let _ = toolbar.show(ui.ctx(), &state);
                    },
                );
                out.textures_delta.clear();
            }
            assert_eq!(
                toolbar.take_agent_action(),
                Some(WorkAgentAction {
                    action: crate::ui::stream_hud::AgentBannerAction::PauseAgent,
                    target: WorkAgentActionTarget::All,
                })
            );
            theme::own_palette();
        });
    }

    #[test]
    fn agent_banner_emits_all_five_actions_and_renders_zero_blur_feedback() {
        crate::strings::with_lang(crate::strings::Lang::En, || {
            let click_button = |state: &WorkToolbarState, button_id: &'static str| {
                let ctx = Context::default();
                theme::own_look(theme::Look::Night);
                theme::apply(&ctx);
                theme::set_over_video(&ctx, true);
                let mut toolbar = WorkToolbar::default();
                for settle_time in [0.0, 0.03, 0.06, 0.09] {
                    let mut out = ctx.run_ui(
                        egui::RawInput {
                            time: Some(settle_time),
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                vec2(1280.0, 720.0),
                            )),
                            ..Default::default()
                        },
                        |ui| {
                            let _ = toolbar.show(ui.ctx(), state);
                        },
                    );
                    out.textures_delta.clear();
                }
                let resolved_id = match button_id {
                    "agent-banner-approve"
                    | "agent-banner-deny"
                    | "agent-banner-reset"
                    | "agent-banner-feed-toggle" => state
                        .agent_hud
                        .as_ref()
                        .expect("expected agent_hud for origin-scoped button")
                        .origin
                        .banner_button_id(button_id),
                    _ => Id::unique(button_id),
                };
                let pos = ctx
                    .read_response(resolved_id)
                    .unwrap_or_else(|| panic!("missing button {button_id}"))
                    .rect
                    .center();
                let mut shapes = Vec::new();
                for (time, events) in [
                    (0.10, vec![egui::Event::PointerMoved(pos)]),
                    (
                        0.15,
                        vec![
                            egui::Event::PointerMoved(pos),
                            egui::Event::PointerButton {
                                pos,
                                button: egui::PointerButton::Primary,
                                pressed: true,
                                modifiers: Default::default(),
                            },
                        ],
                    ),
                    (
                        0.20,
                        vec![egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed: false,
                            modifiers: Default::default(),
                        }],
                    ),
                ] {
                    let mut out = ctx.run_ui(
                        egui::RawInput {
                            time: Some(time),
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                vec2(1280.0, 720.0),
                            )),
                            events,
                            ..Default::default()
                        },
                        |ui| {
                            let _ = toolbar.show(ui.ctx(), state);
                        },
                    );
                    out.textures_delta.clear();
                    shapes = out.shapes;
                }
                let mut saw_blur = false;
                fn check_blur(shape: &Shape, saw_blur: &mut bool) {
                    match shape {
                        Shape::Vec(v) => v.iter().for_each(|s| check_blur(s, saw_blur)),
                        Shape::Rect(r) if r.blur_width > 0.0 => *saw_blur = true,
                        _ => {}
                    }
                }
                shapes
                    .iter()
                    .for_each(|c| check_blur(&c.shape, &mut saw_blur));
                assert!(!saw_blur, "zero blur required for {button_id}");
                toolbar.take_agent_action()
            };

            let awaiting = WorkToolbarState {
                agent_hud: Some(WorkAgentHud {
                    origin: WorkAgentOrigin::Remote,
                    snapshot: AgentHudSnapshot {
                        enabled: true,
                        active: false,
                        paused: false,
                        state: AgentState::AwaitingApproval,
                        takeover_hotkey: DEFAULT_PANIC_HOTKEY.to_owned(),
                        cooldown_remaining_ms: 0,
                        recent_actions: Vec::new(),
                    },
                }),
                agent_feedback: Some(("Turn on Host control for this device.".to_owned(), true)),
                ..WorkToolbarState::default()
            };
            assert_eq!(
                click_button(&awaiting, "agent-banner-approve"),
                Some(WorkAgentAction {
                    action: crate::ui::stream_hud::AgentBannerAction::Approve,
                    target: WorkAgentActionTarget::Origin(WorkAgentOrigin::Remote),
                })
            );
            assert_eq!(
                click_button(&awaiting, "agent-banner-deny"),
                Some(WorkAgentAction {
                    action: crate::ui::stream_hud::AgentBannerAction::Deny,
                    target: WorkAgentActionTarget::Origin(WorkAgentOrigin::Remote),
                })
            );

            let active = WorkToolbarState {
                agent_hud: Some(WorkAgentHud {
                    origin: WorkAgentOrigin::Local,
                    snapshot: AgentHudSnapshot {
                        enabled: true,
                        active: true,
                        paused: false,
                        state: AgentState::Active,
                        takeover_hotkey: DEFAULT_PANIC_HOTKEY.to_owned(),
                        cooldown_remaining_ms: 0,
                        recent_actions: Vec::new(),
                    },
                }),
                ..WorkToolbarState::default()
            };
            assert_eq!(
                click_button(&active, "agent-banner-pause"),
                Some(WorkAgentAction {
                    action: crate::ui::stream_hud::AgentBannerAction::PauseAgent,
                    target: WorkAgentActionTarget::All,
                })
            );
            assert_eq!(
                click_button(&active, "agent-banner-takeover"),
                Some(WorkAgentAction {
                    action: crate::ui::stream_hud::AgentBannerAction::TakeOver,
                    target: WorkAgentActionTarget::All,
                })
            );

            let killed = WorkToolbarState {
                agent_hud: Some(WorkAgentHud {
                    origin: WorkAgentOrigin::Local,
                    snapshot: AgentHudSnapshot {
                        enabled: true,
                        active: false,
                        paused: false,
                        state: AgentState::Killed,
                        takeover_hotkey: DEFAULT_PANIC_HOTKEY.to_owned(),
                        cooldown_remaining_ms: 0,
                        recent_actions: Vec::new(),
                    },
                }),
                ..WorkToolbarState::default()
            };
            assert_eq!(
                click_button(&killed, "agent-banner-reset"),
                Some(WorkAgentAction {
                    action: crate::ui::stream_hud::AgentBannerAction::Reset,
                    target: WorkAgentActionTarget::Origin(WorkAgentOrigin::Local),
                })
            );
            theme::own_palette();
        });
    }

    #[test]
    fn mid_click_origin_switch_cannot_cross_authorize_approve_deny_reset_or_feed_toggle() {
        crate::strings::with_lang(crate::strings::Lang::En, || {
            for base in [
                "agent-banner-approve",
                "agent-banner-deny",
                "agent-banner-reset",
                "agent-banner-feed-toggle",
            ] {
                assert_ne!(
                    WorkAgentOrigin::Local.banner_button_id(base),
                    WorkAgentOrigin::Remote.banner_button_id(base),
                    "{base} widget ID must differ between Local and Remote origins"
                );
            }

            let make_state = |origin: WorkAgentOrigin, state: AgentState| WorkToolbarState {
                agent_hud: Some(WorkAgentHud {
                    origin,
                    snapshot: AgentHudSnapshot {
                        enabled: true,
                        active: state == AgentState::Active,
                        paused: false,
                        state,
                        takeover_hotkey: DEFAULT_PANIC_HOTKEY.to_owned(),
                        cooldown_remaining_ms: 0,
                        recent_actions: Vec::new(),
                    },
                }),
                ..WorkToolbarState::default()
            };

            let run_mid_click_switch =
                |from: WorkAgentOrigin,
                 to: WorkAgentOrigin,
                 agent_state: AgentState,
                 button_base: &'static str| {
                    let ctx = Context::default();
                    theme::own_look(theme::Look::Night);
                    theme::apply(&ctx);
                    theme::set_over_video(&ctx, true);
                    let mut toolbar = WorkToolbar::default();
                    let before = make_state(from, agent_state);
                    let after = make_state(to, agent_state);
                    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 720.0));

                    for t in [0.0, 0.03, 0.06, 0.09] {
                        let mut out = ctx.run_ui(
                            egui::RawInput {
                                time: Some(t),
                                screen_rect: Some(screen),
                                ..Default::default()
                            },
                            |ui| {
                                let _ = toolbar.show(ui.ctx(), &before);
                            },
                        );
                        out.textures_delta.clear();
                    }
                    let pos = ctx
                        .read_response(from.banner_button_id(button_base))
                        .unwrap_or_else(|| panic!("missing {button_base} for {from:?}"))
                        .rect
                        .center();

                    // Frame A: press pointer on `from` origin's button.
                    let mut out = ctx.run_ui(
                        egui::RawInput {
                            time: Some(0.12),
                            screen_rect: Some(screen),
                            events: vec![
                                egui::Event::PointerMoved(pos),
                                egui::Event::PointerButton {
                                    pos,
                                    button: egui::PointerButton::Primary,
                                    pressed: true,
                                    modifiers: Default::default(),
                                },
                            ],
                            ..Default::default()
                        },
                        |ui| {
                            let _ = toolbar.show(ui.ctx(), &before);
                        },
                    );
                    out.textures_delta.clear();
                    assert_eq!(toolbar.take_agent_action(), None);

                    // Frame B: remote poll flips projected origin to `to` before pointer release!
                    let mut out = ctx.run_ui(
                        egui::RawInput {
                            time: Some(0.16),
                            screen_rect: Some(screen),
                            events: vec![egui::Event::PointerButton {
                                pos,
                                button: egui::PointerButton::Primary,
                                pressed: false,
                                modifiers: Default::default(),
                            }],
                            ..Default::default()
                        },
                        |ui| {
                            let _ = toolbar.show(ui.ctx(), &after);
                        },
                    );
                    out.textures_delta.clear();
                    (toolbar.take_agent_action(), toolbar)
                };

            // Press Approve on Local -> switch to Remote -> release: ZERO approval emitted!
            let (action, _) = run_mid_click_switch(
                WorkAgentOrigin::Local,
                WorkAgentOrigin::Remote,
                AgentState::AwaitingApproval,
                "agent-banner-approve",
            );
            assert_eq!(
                action, None,
                "Local->Remote mid-click switch on Approve must emit ZERO approval"
            );

            // Reverse: press Approve on Remote -> switch to Local -> release: ZERO approval emitted!
            let (action, _) = run_mid_click_switch(
                WorkAgentOrigin::Remote,
                WorkAgentOrigin::Local,
                AgentState::AwaitingApproval,
                "agent-banner-approve",
            );
            assert_eq!(
                action, None,
                "Remote->Local mid-click switch on Approve must emit ZERO approval"
            );

            // Deny, Reset, and ToggleFeed also reject mid-click origin switches without side effects.
            let (action, _) = run_mid_click_switch(
                WorkAgentOrigin::Local,
                WorkAgentOrigin::Remote,
                AgentState::AwaitingApproval,
                "agent-banner-deny",
            );
            assert_eq!(action, None);

            let (action, _) = run_mid_click_switch(
                WorkAgentOrigin::Remote,
                WorkAgentOrigin::Local,
                AgentState::Killed,
                "agent-banner-reset",
            );
            assert_eq!(action, None);

            let (action, toolbar) = run_mid_click_switch(
                WorkAgentOrigin::Local,
                WorkAgentOrigin::Remote,
                AgentState::Active,
                "agent-banner-feed-toggle",
            );
            assert_eq!(action, None);
            assert!(!toolbar.agent_feed_open_for(WorkAgentOrigin::Local));
            assert!(!toolbar.agent_feed_open_for(WorkAgentOrigin::Remote));
            theme::own_palette();
        });
    }

    #[test]
    fn agent_feed_visibility_is_scoped_per_origin() {
        crate::strings::with_lang(crate::strings::Lang::En, || {
            let ctx = Context::default();
            theme::own_look(theme::Look::Night);
            theme::apply(&ctx);
            theme::set_over_video(&ctx, true);

            let make_active = |origin: WorkAgentOrigin, tool: &str| WorkToolbarState {
                agent_hud: Some(WorkAgentHud {
                    origin,
                    snapshot: AgentHudSnapshot {
                        enabled: true,
                        active: true,
                        paused: false,
                        state: AgentState::Active,
                        takeover_hotkey: DEFAULT_PANIC_HOTKEY.to_owned(),
                        cooldown_remaining_ms: 0,
                        recent_actions: vec![AgentActionEntry {
                            timestamp_ms: 2000,
                            tool: tool.to_owned(),
                            summary: "private details".to_owned(),
                            outcome: AgentActionOutcome::Allowed,
                        }],
                    },
                }),
                ..WorkToolbarState::default()
            };

            let local_state = make_active(WorkAgentOrigin::Local, "keyboard_type");
            let remote_state = make_active(WorkAgentOrigin::Remote, "screen_capture");
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 720.0));
            let mut toolbar = WorkToolbar::default();

            let pump = |toolbar: &mut WorkToolbar,
                        state: &WorkToolbarState,
                        time: f64,
                        events: Vec<egui::Event>| {
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        time: Some(time),
                        screen_rect: Some(screen),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        let _ = toolbar.show(ui.ctx(), state);
                    },
                );
                out.textures_delta.clear();
                out.shapes
            };

            fn shapes_contain_text(shapes: &[egui::epaint::ClippedShape], needle: &str) -> bool {
                fn walk(shape: &Shape, needle: &str) -> bool {
                    match shape {
                        Shape::Vec(v) => v.iter().any(|s| walk(s, needle)),
                        Shape::Text(t) => t.galley.text().contains(needle),
                        _ => false,
                    }
                }
                shapes.iter().any(|c| walk(&c.shape, needle))
            }

            // Settle Local active banner and open Local's feed.
            for t in [0.0, 0.03, 0.06, 0.09] {
                let _ = pump(&mut toolbar, &local_state, t, Vec::new());
            }
            let local_toggle_pos = ctx
                .read_response(WorkAgentOrigin::Local.banner_button_id("agent-banner-feed-toggle"))
                .expect("missing Local feed toggle")
                .rect
                .center();
            let _ = pump(
                &mut toolbar,
                &local_state,
                0.12,
                vec![
                    egui::Event::PointerMoved(local_toggle_pos),
                    egui::Event::PointerButton {
                        pos: local_toggle_pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Default::default(),
                    },
                ],
            );
            let local_shapes = pump(
                &mut toolbar,
                &local_state,
                0.15,
                vec![egui::Event::PointerButton {
                    pos: local_toggle_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                }],
            );
            assert_eq!(
                toolbar.take_agent_action(),
                Some(WorkAgentAction {
                    action: crate::ui::stream_hud::AgentBannerAction::ToggleFeed,
                    target: WorkAgentActionTarget::Origin(WorkAgentOrigin::Local),
                })
            );
            assert!(toolbar.agent_feed_open());
            assert!(toolbar.agent_feed_open_for(WorkAgentOrigin::Local));
            assert!(!toolbar.agent_feed_open_for(WorkAgentOrigin::Remote));
            assert!(shapes_contain_text(&local_shapes, "Typed text"));

            // Switch projected origin to Remote: Local's open feed MUST NOT carry over!
            let remote_shapes = pump(&mut toolbar, &remote_state, 0.20, Vec::new());
            assert!(
                !toolbar.agent_feed_open(),
                "Remote feed must stay closed when switching from Local"
            );
            assert!(toolbar.agent_feed_open_for(WorkAgentOrigin::Local));
            assert!(!toolbar.agent_feed_open_for(WorkAgentOrigin::Remote));
            assert!(
                !shapes_contain_text(&remote_shapes, "Looked at the screen"),
                "Remote feed entries must NOT render while Remote feed is closed"
            );
            assert!(!shapes_contain_text(&remote_shapes, "Typed text"));

            // Opening Remote's feed toggles only Remote and renders Remote entries.
            let remote_toggle_pos = ctx
                .read_response(WorkAgentOrigin::Remote.banner_button_id("agent-banner-feed-toggle"))
                .expect("missing Remote feed toggle")
                .rect
                .center();
            let _ = pump(
                &mut toolbar,
                &remote_state,
                0.24,
                vec![
                    egui::Event::PointerMoved(remote_toggle_pos),
                    egui::Event::PointerButton {
                        pos: remote_toggle_pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Default::default(),
                    },
                ],
            );
            let remote_open_shapes = pump(
                &mut toolbar,
                &remote_state,
                0.28,
                vec![egui::Event::PointerButton {
                    pos: remote_toggle_pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                }],
            );
            assert_eq!(
                toolbar.take_agent_action(),
                Some(WorkAgentAction {
                    action: crate::ui::stream_hud::AgentBannerAction::ToggleFeed,
                    target: WorkAgentActionTarget::Origin(WorkAgentOrigin::Remote),
                })
            );
            assert!(toolbar.agent_feed_open());
            assert!(toolbar.agent_feed_open_for(WorkAgentOrigin::Remote));
            assert!(shapes_contain_text(
                &remote_open_shapes,
                "Looked at the screen"
            ));

            assert!(!shapes_contain_text(&remote_open_shapes, "Typed text"));
            assert!(!shapes_contain_text(&remote_open_shapes, "private details"));
            assert!(!shapes_contain_text(&local_shapes, "private details"));

            // reset_for_attachment clears both origins cleanly.
            toolbar.reset_for_attachment();
            assert!(!toolbar.agent_feed_open());
            assert!(!toolbar.agent_feed_open_for(WorkAgentOrigin::Local));
            assert!(!toolbar.agent_feed_open_for(WorkAgentOrigin::Remote));
            theme::own_palette();
        });
    }
}
