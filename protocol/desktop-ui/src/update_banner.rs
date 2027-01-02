//! Pure egui update availability / download progress banner, decoupled from HTTP and
//! `self_update` OS installers.

use crate::strings::{tr, trf};
use crate::theme::{MOON, bold, space, text};
use crate::ui::glass::Material;
use crate::ui::{
    Face, Size, Tone, button_in, design_tokens, glass_behind, page_foot, primary_button,
    quiet_button, safe_area,
};

/// Everything the banner needs to draw on one frame.
#[derive(Clone, Debug)]
pub struct UpdateBannerState {
    pub version: String,
    pub url: String,
    pub progress: Option<(u64, u64)>,
    pub failure_text: Option<String>,
    pub can_install: bool,
    /// Whether this device has a browser for the release's page: an Apple TV has none.
    pub opens_page: bool,
    pub held: bool,
    /// Optional one-line package install command (e.g. for Linux `.deb`/`.rpm` installs).
    pub install_command: Option<String>,
}

/// What the user clicked on the update banner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateBannerAction {
    UpdateNow,
    Cancel,
    OpenDownloadPage(String),
    CopyCommand(String),
    Close,
    SkipVersion,
}

/// The room around the notice's words and buttons.
const PAD: f32 = crate::theme::space::L;
const WIDTH: f32 = 380.0;

/// A choice that asks for nothing: words alone until pointed at.
fn plain_button(ui: &mut egui::Ui, words: &str) -> egui::Response {
    let words = tr(words);
    let face = Face::new(None, words, Tone::Plain, Size::CONTROL);
    let (_, rect) = ui.allocate_space(egui::vec2(face.width(ui), Size::CONTROL.height));
    let id = ui.scope_id().with(words);
    button_in(ui, rect, id, face, true)
}

/// Where the notice stands from the bottom-right corner, and how wide its words may run: clear of a
/// phone's destinations and home indicator, of the button hints and of a TV's overscan, and no wider
/// than an upright phone.
fn place(ctx: &egui::Context) -> (egui::Vec2, f32) {
    const MARGIN: f32 = 24.0;
    let safe = safe_area::safe_area(ctx);
    let foot = page_foot(ctx).max(safe.bottom);
    let room = ctx.content_rect().width() - safe.left - safe.right - 2.0 * (MARGIN + PAD);
    (
        -egui::vec2(safe.right + MARGIN, foot + MARGIN),
        room.clamp(1.0, WIDTH),
    )
}

/// Draws the update banner over the bottom-right corner of the launcher, returning any clicked action.
pub fn show(ctx: &egui::Context, state: &UpdateBannerState) -> Option<UpdateBannerAction> {
    let mut action = None;
    let (offset, width) = place(ctx);
    egui::Area::new(egui::Id::unique("update-notice"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::RIGHT_BOTTOM, offset)
        .show(ctx, |ui| {
            egui::Frame::new().inner_margin(PAD).show(ui, |ui| {
                let corner = crate::theme::plugin_metrics::surface(design_tokens::RADIUS_PANEL);
                glass_behind(ui, Material::Menu, corner, PAD, |ui| {
                    ui.set_max_width(width);
                    action = notice(ui, state);
                });
            });
        });
    action
}

fn notice(ui: &mut egui::Ui, state: &UpdateBannerState) -> Option<UpdateBannerAction> {
    let mut action = None;
    let title = |words: String| egui::RichText::new(words).font(bold(text::BODY));
    if let Some((received, size)) = state.progress {
        ui.label(title(trf("Downloading Nightjar {}", &[&state.version])));
        ui.add(
            egui::ProgressBar::new(received as f32 / size.max(1) as f32)
                .fill(*MOON)
                .show_percentage(),
        );
        if quiet_button(ui, "Cancel").clicked() {
            action = Some(UpdateBannerAction::Cancel);
        }
        return action;
    }
    ui.label(title(trf("Nightjar {} is available.", &[&state.version])));
    ui.weak(trf("You’re using version {}.", &[&crate::VERSION]));
    if let Some(failure) = &state.failure_text {
        ui.colored_label(ui.visuals().error_fg_color, failure);
    }
    if let Some(command) = &state.install_command {
        ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
        ui.label(egui::RichText::new(command).monospace().size(text::CAPTION));
    }
    ui.add_space(crate::theme::plugin_metrics::gap(space::S));
    // Neither on an Apple TV, and no empty line for them.
    if state.can_install || state.opens_page || state.install_command.is_some() {
        ui.horizontal_wrapped(|ui| {
            if state.can_install
                && ui
                    .add_enabled_ui(!state.held, |ui| primary_button(ui, "Update now"))
                    .inner
                    .clicked()
            {
                action = Some(UpdateBannerAction::UpdateNow);
            }
            if state.opens_page && quiet_button(ui, "Open download page").clicked() {
                action = Some(UpdateBannerAction::OpenDownloadPage(state.url.clone()));
            }
            if let Some(command) = &state.install_command
                && quiet_button(ui, "Copy").clicked()
            {
                action = Some(UpdateBannerAction::CopyCommand(command.clone()));
            }
        });
    }
    ui.horizontal_wrapped(|ui| {
        if plain_button(ui, "Not now").clicked() {
            action = Some(UpdateBannerAction::Close);
        }
        if plain_button(ui, "Skip this version").clicked() {
            action = Some(UpdateBannerAction::SkipVersion);
        }
    });
    action
}
