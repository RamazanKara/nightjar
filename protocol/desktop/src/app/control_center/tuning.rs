//! The settings of the picture that change while the stream runs, for the Control Center's tuning line: the
//! live bitrate, where generated frames come from, and how the picture fills the screen. Each is set as its
//! card on the Picture page sets it; Undo sets back what the line changed.

use nightjar_desktop_ui::stream_overlay_widgets::{
    bitrate_label,
    live_bitrate::{Action, Editor},
};
use nightjar_desktop_ui::ui::control_center as center;
use nightjar_desktop_ui::ui::frame_generation::{Control, Sources};
use nightjar_policy::control_center::{Dock, Module};
use nightjar_policy::stream_menu::LiveBitrate;

use super::pages::Host;
use super::*;

const BITRATE: &str = "bitrate";
const FRAME_GENERATION: &str = "frame_generation";
const SCALING: &str = "scaling";

const SCALINGS: [config::VideoScaling; 4] = [
    config::VideoScaling::Fit,
    config::VideoScaling::Fill,
    config::VideoScaling::Stretch,
    config::VideoScaling::Native,
];

/// Whether the PC takes another bitrate while it streams.
fn bitrate_changes(s: &Streaming) -> bool {
    let controls = s.menu_controls();
    controls.http_bitrate || controls.rate_change
}

/// The live bitrate as the menu's editors show it. `start` offers to begin the next stream with it.
pub(super) fn editor<'a>(s: &Streaming, start: Option<&'a str>) -> Editor<'a> {
    let rates = s.rate_change.as_ref();
    Editor {
        modes: s.live_bitrate(),
        max_kbps: s.most_kbps(),
        limit_kbps: s.plan.bitrate_limit_kbps,
        waiting: rates.is_some_and(|rates| rates.bitrate_locked()),
        busy: s.bitrate_busy || rates.is_some_and(|rates| rates.menu_busy()),
        start,
    }
}

/// The bitrate that was asked for last.
pub(super) fn asked_kbps(s: &mut Streaming) -> &mut u32 {
    match &mut s.rate_change {
        Some(rates) => &mut rates.menu_kbps,
        None => &mut s.bitrate_kbps,
    }
}

fn kbps(s: &Streaming) -> u32 {
    let rates = s.rate_change.as_ref();
    rates.map_or(s.bitrate_kbps, |rates| rates.menu_kbps)
}

/// What stands under Picture on the row: the bitrate, or that Nightjar chooses it.
pub(super) fn bitrate_standing(s: &Streaming) -> Option<String> {
    if bitrate_changes(s) {
        return Some(editor(s, None).standing(kbps(s)));
    }
    let now = u32::try_from(s.facts.bitrate_kbps).ok()?;
    (now > 0).then(|| bitrate_label(now))
}

/// Whether leaving the bitrate to Nightjar would be a change that can be made now.
pub(super) fn can_ease(s: &Streaming) -> bool {
    let editor = editor(s, None);
    let auto = editor.modes.auto && editor.modes.selected != LiveBitrate::Auto;
    bitrate_changes(s) && auto && !editor.busy
}

/// Where generated frames can come from, where there is a choice.
fn sources(s: &Streaming, pc: &Control) -> Option<Sources> {
    let device = s.facts.role == nightjar_core::http::AppRole::Stream;
    let on = s.settings.frame_generation.on();
    pc.sources(device.then_some(on))
        .filter(|sources| sources.names().len() > 1)
}

/// What the line can set on this stream, with the names it goes by.
pub(super) fn settings(
    s: &Streaming,
    pc: &Control,
    dock: &Dock,
) -> Vec<(&'static str, &'static str)> {
    let picture = dock.page(Module::Picture);
    let scales = picture.is_some_and(|page| page.rows.contains(&"picture"));
    [
        (bitrate_changes(s), BITRATE, tr("Bitrate")),
        (scales, SCALING, tr("Video scaling")),
        (
            sources(s, pc).is_some(),
            FRAME_GENERATION,
            tr("Frame generation"),
        ),
    ]
    .into_iter()
    .filter_map(|(offered, id, name)| offered.then_some((id, name)))
    .collect()
}

/// How the settings stood when the line came up.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Standing {
    mode: LiveBitrate,
    /// Nothing while Nightjar chooses the bitrate: that it moves is not the player's doing.
    kbps: Option<u32>,
    scaling: config::VideoScaling,
    device: config::FrameGeneration,
    source: Option<usize>,
}

impl Standing {
    pub(super) fn of(s: &Streaming, pc: &Control) -> Self {
        let mode = s.live_bitrate().selected;
        Self {
            mode,
            kbps: (mode != LiveBitrate::Auto).then(|| kbps(s)),
            scaling: s.video_scaling().0,
            device: s.settings.frame_generation,
            source: sources(s, pc).map(|sources| sources.chosen()),
        }
    }

    pub(super) fn changed(&self, s: &Streaming, pc: &Control) -> bool {
        *self != Self::of(s, pc)
    }

    /// Sets back what is not as it stood.
    fn restore(&self, s: &mut Streaming, pc: &mut Control) {
        if s.live_bitrate().selected != self.mode {
            s.choose_live_bitrate(self.mode);
        }
        if let Some(before) = self.kbps.filter(|before| *before != kbps(s)) {
            *asked_kbps(s) = before;
            send_bitrate(s);
        }
        let (scaling, top) = s.video_scaling();
        if scaling != self.scaling {
            s.set_video_scaling(self.scaling, top);
        }
        let now = sources(s, pc);
        if let (Some(now), Some(before)) = (&now, self.source)
            && now.chosen() != before
        {
            pages::generate_frames(s, pc, now.pick(before));
        }
        if s.settings.frame_generation != self.device {
            s.set_frame_generation(self.device);
        }
    }
}

/// Asks the PC for the bitrate the menu shows.
fn send_bitrate(s: &mut Streaming) {
    if s.rate_change.is_some() {
        s.change_rates();
    } else {
        s.set_bitrate(s.bitrate_kbps);
    }
}

impl Host<'_> {
    /// The control of one of [`settings`], across the line.
    pub(super) fn setting(&mut self, ui: &mut egui::Ui, id: &str, focus_first: bool) {
        match id {
            BITRATE => {
                self.slider_drawn = true;
                let editor = editor(self.s, None);
                match editor.on_line(ui, asked_kbps(self.s), focus_first) {
                    Some(Action::Mode(mode)) => self.s.choose_live_bitrate(mode),
                    Some(Action::Change) => send_bitrate(self.s),
                    Some(Action::SaveStart) | None => {}
                }
            }
            SCALING => {
                let (now, top) = self.s.video_scaling();
                let values = SCALINGS.map(|scaling| center::Value {
                    name: tr(scaling.label()),
                    enabled: true,
                });
                let at = SCALINGS.iter().position(|scaling| *scaling == now);
                // The picture shows each as the focus reaches it.
                let picked = center::values(ui, &values, at.unwrap_or(0), true, focus_first);
                if let Some(picked) = picked {
                    self.s.set_video_scaling(SCALINGS[picked], top);
                }
            }
            FRAME_GENERATION => {
                let Some(sources) = sources(self.s, self.frame_generation) else {
                    return;
                };
                let names = sources.names();
                let values: Vec<center::Value<'_>> = names
                    .iter()
                    .enumerate()
                    .map(|(at, name)| center::Value {
                        name,
                        enabled: sources.allows(at),
                    })
                    .collect();
                // Turning it on may ask the PC: only a press does.
                let chosen = sources.chosen();
                if let Some(at) = center::values(ui, &values, chosen, false, focus_first) {
                    pages::generate_frames(self.s, self.frame_generation, sources.pick(at));
                }
            }
            other => unreachable!("no control for the setting {other}"),
        }
    }

    /// Sets back what the line changed since it came up.
    pub(super) fn undo(&mut self, before: &Standing) {
        nightjar_desktop_ui::stream_overlay_widgets::take_pending_bitrate_slider(self.ctx);
        before.restore(self.s, self.frame_generation);
    }
}
