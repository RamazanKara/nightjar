//! The settings of the picture that change while the stream runs, for the Control Center's tuning line: the
//! live bitrate, where generated frames come from, and how the picture fills the screen. Each is set as its
//! card on the Picture page sets it; Undo sets back what the line changed.

use nightjar_desktop_ui::stream_overlay_widgets::{
    bitrate_label,
    live_bitrate::{Action, Editor},
};
use nightjar_desktop_ui::ui::control_center as center;
use nightjar_desktop_ui::ui::frame_generation::{Control, Sources, UnifiedAction};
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

/// How the line's settings stand.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Standing {
    bitrate: Bitrate,
    scaling: config::VideoScaling,
    /// Whether this device generates frames, and whether the PC does.
    device: config::FrameGeneration,
    pc: bool,
}

/// How the bitrate is chosen, and how much was asked for.
#[derive(Clone, Copy, Debug)]
struct Bitrate {
    mode: LiveBitrate,
    kbps: u32,
}

impl PartialEq for Bitrate {
    /// That it moves while Nightjar chooses it is not the player's doing.
    fn eq(&self, other: &Self) -> bool {
        self.mode == other.mode && (self.mode == LiveBitrate::Auto || self.kbps == other.kbps)
    }
}

impl Bitrate {
    fn of(s: &Streaming) -> Self {
        Self {
            mode: s.live_bitrate().selected,
            kbps: kbps(s),
        }
    }
}

impl Standing {
    fn of(s: &Streaming, pc: &Control) -> Self {
        Self {
            bitrate: Bitrate::of(s),
            scaling: s.video_scaling().0,
            device: s.settings.frame_generation,
            pc: pc.wanted(),
        }
    }
}

/// What the player changed on the line since it came up, each as it stood before: Undo sets that back, and
/// nothing that the PC or Nightjar changed, or that the PC told of only later.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Edits {
    bitrate: Option<Bitrate>,
    scaling: Option<config::VideoScaling>,
    device: Option<config::FrameGeneration>,
    pc: Option<bool>,
}

impl Edits {
    /// Those that still make a difference.
    fn left(self, now: &Standing) -> Self {
        Self {
            bitrate: self.bitrate.filter(|before| *before != now.bitrate),
            scaling: self.scaling.filter(|before| *before != now.scaling),
            device: self.device.filter(|before| *before != now.device),
            pc: self.pc.filter(|before| *before != now.pc),
        }
    }

    /// Whether Undo has something to set back now.
    pub(super) fn any_left(self, s: &Streaming, pc: &Control) -> bool {
        self.left(&Standing::of(s, pc)).doable(pc) != Self::default()
    }

    /// Without what the PC cannot change now, as while it answers the change before.
    fn doable(self, pc: &Control) -> Self {
        Self {
            pc: self.pc.filter(|before| pc.turned(*before).is_some()),
            ..self
        }
    }

    /// The bitrate was `before` and is `now`, by the player's hand.
    fn note_bitrate(&mut self, before: Bitrate, now: Bitrate) {
        let first = *self.bitrate.get_or_insert(before);
        self.bitrate = Some(first).filter(|first| *first != now);
    }

    /// Generated frames are about to change by `actions`.
    fn note_frames(&mut self, actions: &[UnifiedAction], now: config::FrameGeneration, pc: bool) {
        for action in actions {
            match action {
                UnifiedAction::Device(_) => {
                    self.device.get_or_insert(now);
                }
                UnifiedAction::Pc(_) => {
                    self.pc.get_or_insert(pc);
                }
                UnifiedAction::DeviceStep => {}
            }
        }
    }

    /// Sets all of it back and forgets it. What cannot be changed until the PC answers is kept for another try.
    fn undo(&mut self, s: &mut Streaming, pc: &mut Control) {
        let left = std::mem::take(self).left(&Standing::of(s, pc));
        if let Some(before) = left.bitrate {
            s.choose_live_bitrate(before.mode);
            let now = Bitrate::of(s);
            if now.mode != before.mode {
                self.bitrate = Some(before);
            } else if now != before {
                *asked_kbps(s) = before.kbps;
                send_bitrate(s);
            }
        }
        if let Some(before) = left.scaling {
            let (_, top) = s.video_scaling();
            s.set_video_scaling(before, top);
        }
        if let Some(before) = left.device {
            s.set_frame_generation(before);
        }
        if let Some(before) = left.pc {
            match pc.turned(before) {
                Some(request) => pages::generate_frames(s, pc, vec![UnifiedAction::Pc(request)]),
                None => self.pc = Some(before),
            }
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
                let before = Bitrate::of(self.s);
                match editor.on_line(ui, asked_kbps(self.s), focus_first) {
                    Some(Action::Mode(mode)) => return self.choose_bitrate(mode),
                    Some(Action::Change) => send_bitrate(self.s),
                    Some(Action::SaveStart) | None => {}
                }
                let now = Bitrate::of(self.s);
                if now != before {
                    self.edits.note_bitrate(before, now);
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
                    self.edits.scaling.get_or_insert(now);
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
                    let actions = sources.pick(at);
                    let device = self.s.settings.frame_generation;
                    let pc = self.frame_generation.wanted();
                    self.edits.note_frames(&actions, device, pc);
                    pages::generate_frames(self.s, self.frame_generation, actions);
                }
            }
            other => unreachable!("no control for the setting {other}"),
        }
    }

    /// Lets `mode` choose the bitrate, on the line or beside it.
    pub(super) fn choose_bitrate(&mut self, mode: LiveBitrate) {
        let before = Bitrate::of(self.s);
        self.s.choose_live_bitrate(mode);
        self.edits.note_bitrate(before, Bitrate::of(self.s));
    }

    /// Sets back what the player changed on the line.
    pub(super) fn undo(&mut self) {
        nightjar_desktop_ui::stream_overlay_widgets::take_pending_bitrate_slider(self.ctx);
        self.edits.undo(self.s, self.frame_generation);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_core::http::native_api::frame_generation::FrameGenerationStatus as Status;

    /// The PC answers how its generated frames stand: `on` or off, and free to change.
    fn answer(pc: &mut Control, on: bool) {
        let fixture = include_str!("../../../../native-api/tests/fixtures/frame_generation.json");
        let mut status: serde_json::Value = serde_json::from_str(fixture).unwrap();
        if !on {
            status["state"] = "off".into();
            status["enabled"] = false.into();
        }
        let status: Status = serde_json::from_value(status).unwrap();
        let (told, heard) = std::sync::mpsc::channel();
        pc.refresh(
            Box::new(move |_| Ok(status.clone())),
            std::sync::Arc::new(move || {
                let _ = told.send(());
            }),
        );
        heard
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the PC answers");
        assert!(pc.poll().is_some() && pc.wanted() == on);
    }

    fn manual(kbps: u32) -> Bitrate {
        Bitrate {
            mode: LiveBitrate::Manual,
            kbps,
        }
    }

    fn standing(pc: &Control) -> Standing {
        Standing {
            bitrate: manual(40_000),
            scaling: config::VideoScaling::Fit,
            device: config::FrameGeneration::Off,
            pc: pc.wanted(),
        }
    }

    /// The PC says how it stands only after the line came up: that is no change of the player's, so Undo does
    /// not offer to turn off the frames it generated all along.
    #[test]
    fn what_the_pc_tells_later_is_nothing_to_undo() {
        let mut pc = Control::default();
        let edits = Edits::default();
        assert_eq!(edits.left(&standing(&pc)), Edits::default());
        answer(&mut pc, true);
        assert_eq!(edits.left(&standing(&pc)), Edits::default());

        // Nor is it once the player changed something else.
        let mut edits = Edits::default();
        edits.note_bitrate(manual(40_000), manual(42_000));
        let now = Standing {
            bitrate: manual(42_000),
            ..standing(&pc)
        };
        let bitrate = Edits {
            bitrate: Some(manual(40_000)),
            ..Edits::default()
        };
        assert_eq!(edits.left(&now).doable(&pc), bitrate);
    }

    /// Generated frames go back to where the player took them from, on this device and on the PC.
    #[test]
    fn undo_sets_generated_frames_back_as_the_player_found_them() {
        let mut pc = Control::default();
        answer(&mut pc, true);
        let device = config::FrameGeneration::Off;
        let sources = pc.sources(Some(device.on())).unwrap();
        let off = sources.pick(0);
        let mut edits = Edits::default();
        edits.note_frames(&off, device, pc.wanted());
        assert_eq!((edits.device, edits.pc), (None, Some(true)));
        assert_eq!(edits.left(&standing(&pc)), Edits::default(), "still on");
        answer(&mut pc, false);
        let left = edits.left(&standing(&pc)).doable(&pc);
        assert_eq!((left.device, left.pc), (None, Some(true)));
        assert!(pc.turned(true).unwrap().enabled);

        // The PC cannot change it now: nothing to press, and nothing forgotten.
        pc.reset();
        assert_eq!(edits.left(&standing(&pc)).doable(&pc), Edits::default());
        assert_eq!(edits.pc, Some(true));
    }

    /// A bitrate the player moved and put back where it was is no change, and one that Nightjar chooses moves
    /// without the player.
    #[test]
    fn a_bitrate_put_back_by_hand_is_no_change() {
        let mut edits = Edits::default();
        edits.note_bitrate(manual(40_000), manual(42_000));
        edits.note_bitrate(manual(42_000), manual(44_000));
        assert_eq!(edits.bitrate, Some(manual(40_000)));
        edits.note_bitrate(manual(44_000), manual(40_000));
        assert_eq!(edits, Edits::default());
        let auto = |kbps| Bitrate {
            mode: LiveBitrate::Auto,
            kbps,
        };
        edits.note_bitrate(manual(40_000), auto(40_000));
        edits.note_bitrate(auto(30_000), auto(55_000));
        assert_eq!(edits.bitrate, Some(manual(40_000)));
    }
}
