//! Generated frames in the stream menu of the desktop and the TV: Lossless Scaling on the PC, on or
//! off for the running game, and the frame rate the PC holds the game at.
//!
//! What is offered and said is [`nightjar_policy::frame_generation`]'s, shared with Android. The PC
//! is asked on a thread of its own ([`Control::refresh`] as the menu opens, [`Control::change`]),
//! which looks again while Lossless Scaling starts, so the menu shows how that ended.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use egui::Ui;
use nightjar_policy::frame_generation::{self as rules, Source};
use nightjar_policy::quick_suspend::Words;
use rubylight_native_api::frame_generation::{
    FrameGenerationRequest as Request, FrameGenerationState as State,
    FrameGenerationStatus as Status,
};

use super::Combo;
use super::control_center_cards as cards;
use crate::config::FrameGeneration;
use crate::menu_style;
use crate::strings::{tr, trf};

/// What this device offers for the unified stream-menu Frame generation entry.
pub struct DeviceView<'a> {
    pub offered: bool,
    pub choice: FrameGeneration,
    /// Non-`Off` methods (`Automatic`, `Nightjar's own`, `Graphics chip's own`).
    pub methods: &'a [FrameGeneration],
    pub note: Option<&'a str>,
    pub action_label: Option<&'a str>,
}

/// What the player asked for in the unified stream-menu Frame generation entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnifiedAction {
    Device(FrameGeneration),
    DeviceStep,
    Pc(Request),
}

/// Pure transition planner for picking a [`Source`] in the unified entry.
pub fn plan_source_change(
    picked: Source,
    device_on: bool,
    pc_on: bool,
    pc_free: bool,
    pc_base_fps: Option<u32>,
) -> Vec<UnifiedAction> {
    let mut actions = Vec::new();
    match picked {
        Source::Off => {
            if device_on {
                actions.push(UnifiedAction::Device(FrameGeneration::Off));
            }
            if pc_on && pc_free {
                actions.push(UnifiedAction::Pc(Request {
                    enabled: false,
                    base_fps: pc_base_fps,
                }));
            }
        }
        Source::Device => {
            if !device_on {
                actions.push(UnifiedAction::Device(FrameGeneration::Automatic));
            }
            if pc_on && pc_free {
                actions.push(UnifiedAction::Pc(Request {
                    enabled: false,
                    base_fps: pc_base_fps,
                }));
            }
        }
        Source::Pc => {
            if !pc_on && pc_free {
                if device_on {
                    actions.push(UnifiedAction::Device(FrameGeneration::Off));
                }
                actions.push(UnifiedAction::Pc(Request {
                    enabled: true,
                    base_fps: pc_base_fps,
                }));
            } else if pc_on && device_on {
                actions.push(UnifiedAction::Device(FrameGeneration::Off));
            }
        }
    }
    actions
}

/// Where the generated frames can come from on this stream, by place, and where they come from now.
pub struct Sources {
    device_on: bool,
    pc_on: bool,
    pc_free: bool,
    pc_base_fps: Option<u32>,
    active: Source,
    offered: Vec<Source>,
}

impl Sources {
    pub fn names(&self) -> Vec<&'static str> {
        self.offered.iter().map(|s| source_text(*s)).collect()
    }

    /// The one the frames come from now.
    pub fn chosen(&self) -> usize {
        let at = self.offered.iter().position(|s| *s == self.active);
        at.unwrap_or(0)
    }

    /// Whether the one at `at` can be chosen now.
    pub fn allows(&self, at: usize) -> bool {
        self.offered.get(at).is_some_and(|source| match source {
            Source::Pc => self.pc_free || self.pc_on,
            Source::Device => true,
            Source::Off => !self.pc_on || self.pc_free,
        })
    }

    pub fn pick(&self, at: usize) -> Vec<UnifiedAction> {
        self.offered.get(at).map_or(Vec::new(), |source| {
            plan_source_change(
                *source,
                self.device_on,
                self.pc_on,
                self.pc_free,
                self.pc_base_fps,
            )
        })
    }
}

/// Lossless Scaling waits for the game's window, which can take a while to come: looked at this
/// often, for this long.
const LOOK_EVERY: Duration = Duration::from_secs(1);
const LOOKS: u32 = 120;

/// Asks the PC: with a request it changes the game, without one it only reads.
pub type Ask = Box<dyn FnMut(Option<Request>) -> Result<Status, String> + Send>;

struct Reply {
    generation: u64,
    result: Result<Status, String>,
}

/// The switch as the stream knows it, asked on a worker.
#[derive(Default)]
pub struct Control {
    status: Option<Status>,
    /// Sent and not answered.
    asked: Option<Request>,
    error: Option<String>,
    /// The newest question; older ones stop looking and are not heard any more.
    generation: Arc<AtomicU64>,
    channel: Option<(Sender<Reply>, Receiver<Reply>)>,
}

impl Control {
    /// Another stream, or none.
    pub fn reset(&mut self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        *self = Self {
            generation: self.generation.clone(),
            ..Self::default()
        };
    }

    /// Whether the menu has the row.
    pub fn shown(&self) -> bool {
        self.status.as_ref().is_some_and(rules::shown)
    }

    /// Whether the PC generates frames for the running game.
    pub fn on(&self) -> bool {
        self.status.as_ref().is_some_and(rules::is_on)
    }

    /// Whether it does, or was asked to.
    pub fn wanted(&self) -> bool {
        self.asked.as_ref().map_or(self.on(), |asked| asked.enabled)
    }

    /// What asks the PC to generate frames or to stop, where that is a change it can make now.
    pub fn turned(&self, on: bool) -> Option<Request> {
        let status = self.status.as_ref().filter(|status| status.can_change)?;
        (self.shown() && self.asked.is_none() && self.on() != on).then_some(Request {
            enabled: on,
            base_fps: status.base_fps,
        })
    }

    /// Reads how it stands, as the menu opens. Not while a change is on its way: its answer comes.
    pub fn refresh(&mut self, ask: Ask, wake: Arc<dyn Fn() + Send + Sync>) {
        if self.asked.is_none() {
            self.start(None, ask, wake);
        }
    }

    pub fn change(&mut self, request: Request, ask: Ask, wake: Arc<dyn Fn() + Send + Sync>) {
        if self.asked.is_none() {
            self.asked = Some(request.clone());
            self.error = None;
            self.start(Some(request), ask, wake);
        }
    }

    fn start(&mut self, request: Option<Request>, ask: Ask, wake: Arc<dyn Fn() + Send + Sync>) {
        let generation = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
        let newest = self.generation.clone();
        let (tx, _) = self.channel.get_or_insert_with(channel);
        let tx = tx.clone();
        let spawned = std::thread::Builder::new()
            .name("frame-generation".into())
            .spawn(move || {
                follow(request, ask, |result| {
                    let heard = newest.load(Ordering::Relaxed) == generation
                        && tx.send(Reply { generation, result }).is_ok();
                    wake();
                    heard.then_some(LOOK_EVERY)
                });
            });
        if let Err(error) = spawned {
            self.asked = None;
            self.error = Some(error.to_string());
        }
    }

    /// Takes what the PC answered. None without an answer, else what to say outside the menu, if
    /// anything.
    pub fn poll(&mut self) -> Option<Option<String>> {
        let (mut heard, mut toast) = (false, None);
        while let Some(reply) = self
            .channel
            .as_ref()
            .and_then(|(_, answers)| answers.try_recv().ok())
        {
            if reply.generation != self.generation.load(Ordering::Relaxed) {
                continue;
            }
            heard = true;
            let changed = self.asked.take().is_some();
            match reply.result {
                Ok(status) => {
                    let waited = changed
                        || self
                            .status
                            .as_ref()
                            .is_some_and(|before| before.state == State::Starting);
                    if waited && status.state == State::Failed {
                        toast = Some(say(rules::note(&status), &status));
                    }
                    self.status = Some(status);
                    self.error = None;
                }
                Err(error) if changed => {
                    toast = Some(error.clone());
                    self.error = Some(error);
                }
                // The row stays as it was last known.
                Err(error) => eprintln!("nightjar: generated frames: {error}"),
            }
        }
        heard.then_some(toast)
    }

    /// Where the frames can come from. `device` says whether this device generates them now, `None` where it
    /// cannot. `None` where the PC cannot either.
    pub fn sources(&self, device: Option<bool>) -> Option<Sources> {
        let status = self.status.as_ref().filter(|status| rules::shown(status));
        if device.is_none() && status.is_none() {
            return None;
        }
        let device_on = device == Some(true);
        let pc_on = status.is_some() && self.wanted();
        Some(Sources {
            device_on,
            pc_on,
            pc_free: status.is_some_and(|status| status.can_change && self.asked.is_none()),
            pc_base_fps: status.and_then(|status| status.base_fps),
            active: rules::active_source(device_on, pc_on),
            offered: rules::sources(device.is_some(), status.is_some()),
        })
    }

    /// Draws the unified Frame generation entry (`Off` / `This device` / `The PC`), with
    /// device method sub-choices when `This device` is active and `Game frame rate` only when
    /// `The PC` is active.
    pub fn show_unified(&self, ui: &mut Ui, device: &DeviceView<'_>) -> Vec<UnifiedAction> {
        let Some(sources) = self.sources(device.offered.then_some(device.choice.on())) else {
            return Vec::new();
        };
        let status = self.status.as_ref().filter(|status| rules::shown(status));
        let Sources {
            device_on,
            pc_on,
            pc_free,
            active,
            ..
        } = sources;
        let mut actions = Vec::new();
        let chosen = sources.chosen();
        let mut picked = chosen;
        menu_style::group(ui, |ui| {
            cards::choice(ui, tr("Frame generation"), |ui, width| {
                Combo::from_id_salt("stream-frame-generation-unified")
                    .width(width)
                    .selected_text(source_text(active))
                    .show_ui(ui, |ui| {
                        for (at, name) in sources.names().into_iter().enumerate() {
                            ui.add_enabled_ui(sources.allows(at), |ui| {
                                ui.selectable_value(&mut picked, at, name);
                            });
                        }
                    });
            });
            if picked != chosen {
                actions.extend(sources.pick(picked));
            }
            if device_on {
                let mut method = device.choice;
                cards::choice(ui, tr("This device"), |ui, width| {
                    Combo::from_id_salt("stream-frame-generation")
                        .width(width)
                        .selected_text(tr(method.label()))
                        .show_ui(ui, |ui| {
                            for &each in device.methods {
                                ui.selectable_value(&mut method, each, tr(each.label()));
                            }
                        });
                });
                if method != device.choice {
                    actions.push(UnifiedAction::Device(method));
                }
                if let Some(note) = device.note {
                    menu_style::note(ui, note);
                }
                if let Some(label) = device.action_label
                    && menu_style::button(ui, label).clicked()
                {
                    actions.push(UnifiedAction::DeviceStep);
                }
            }
            if rules::both_on(device_on, pc_on) {
                menu_style::note(
                    ui,
                    tr(
                        "The PC generates frames too. Small errors add up, so one of the two is usually enough.",
                    ),
                );
            }
            if let Some(status) = status {
                if status.state == State::Failed {
                    let note = say(rules::note(status), status);
                    menu_style::problem(ui, &note);
                    if let Some(why) = rules::why(status) {
                        menu_style::note(ui, &say(why, status));
                    }
                } else if pc_on {
                    menu_style::note(ui, &say(rules::note(status), status));
                }
                if rules::replaces(status) {
                    menu_style::note(ui, &say(rules::REPLACES, status));
                }
                if pc_on
                    && let Some(base) = base_rates(ui, status, pc_free)
                {
                    actions.push(UnifiedAction::Pc(Request {
                        enabled: true,
                        base_fps: base,
                    }));
                }
                if !status.can_change && (pc_on || !device.offered) {
                    menu_style::note(ui, &say(rules::NOT_ALLOWED, status));
                }
                if let Some(error) = &self.error {
                    menu_style::problem(ui, error);
                }
            }
        });
        actions
    }
}

fn source_text(source: Source) -> &'static str {
    match source {
        Source::Off => tr("Off"),
        Source::Device => tr("This device"),
        Source::Pc => tr("The PC"),
    }
}

/// The base rates to choose from; the one picked.
fn base_rates(ui: &mut Ui, status: &Status, free: bool) -> Option<Option<u32>> {
    let bases = rules::bases(status);
    if bases.is_empty() {
        return None;
    }
    let name = |base: Option<u32>| match base {
        None => say(rules::HALF, status),
        Some(fps) => trf("{} fps", &[&fps]),
    };
    let mut picked = None;
    ui.add_enabled_ui(free, |ui| {
        cards::choice(ui, &say(rules::BASE, status), |ui, width| {
            Combo::from_id_salt("frame-generation-base")
                .width(width)
                .selected_text(name(status.base_fps))
                .show_ui(ui, |ui| {
                    for base in bases {
                        let current = base == status.base_fps;
                        if ui.selectable_label(current, name(base)).clicked() && !current {
                            picked = Some(base);
                        }
                    }
                });
        });
    });
    menu_style::note(ui, &say(rules::BASE_HINT, status));
    picked
}

/// Asks, and asks again while Lossless Scaling starts. `tell` hears each answer and says how long
/// to wait for the next, or that nobody listens any more.
fn follow(
    request: Option<Request>,
    mut ask: Ask,
    mut tell: impl FnMut(Result<Status, String>) -> Option<Duration>,
) {
    let mut result = ask(request);
    for _ in 0..LOOKS {
        let starting = matches!(&result, Ok(status) if status.state == State::Starting);
        let Some(pause) = tell(result).filter(|_| starting) else {
            return;
        };
        std::thread::sleep(pause);
        result = ask(None);
    }
    tell(result);
}

/// The shared words in the player's language. Each English text is written out so the translation
/// tests find it in every table.
fn say(words: Words, status: &Status) -> String {
    match words.key {
        "title" => tr("Frame generation on the PC").to_owned(),
        "menu_title" => tr("Frame generation").to_owned(),
        "source_device" => tr("This device").to_owned(),
        "source_pc" => tr("The PC").to_owned(),
        "both" => tr(
            "The PC generates frames too. Small errors add up, so one of the two is usually enough.",
        )
        .to_owned(),
        "base" => tr("Game frame rate").to_owned(),
        "half" => trf("Half of the stream ({} fps)", &[&rules::half(status)]),
        "base_hint" => {
            tr("The PC holds the game at this frame rate. Lossless Scaling fills in the rest.")
                .to_owned()
        }
        "not_allowed" => {
            tr("To change this, allow Host control for this device in the Rubylight console.")
                .to_owned()
        }
        "off" => tr("Off").to_owned(),
        "starting" => tr("Lossless Scaling starts on the PC…").to_owned(),
        "on" => trf("Up to {} fps with Lossless Scaling", &[&status.target_fps]),
        "next_start" => tr("Applies the next time the game starts").to_owned(),
        "never_opened" => tr("Open Lossless Scaling once on the PC, then try again.").to_owned(),
        "no_hotkey" => tr("Set a hotkey in Lossless Scaling on the PC first.").to_owned(),
        "closed" => tr("It closed on the PC.").to_owned(),
        "not_in_front" => tr("The game has to be in front on the PC.").to_owned(),
        "replaces" => tr(
            "The game is set to generate its own frames. Turning this on replaces that until you turn it off again.",
        )
        .to_owned(),
        _ => {
            tr("Lossless Scaling isn’t running on the PC, so generated frames are off.").to_owned()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strings::{Lang, with_lang};
    use rubylight_native_api::frame_generation::FrameGenerationReason as Reason;
    use std::sync::Mutex;

    fn status(state: State) -> Status {
        Status {
            state,
            enabled: true,
            base_fps: Some(60),
            target_fps: 120,
            holds_base: true,
            replaces_game_frames: false,
            can_change: true,
            reason: (state == State::Failed).then_some(Reason::Closed),
            app: "Game".into(),
        }
    }

    /// Answers `states` one after another and keeps what was asked.
    fn pc<const N: usize>(states: [State; N]) -> (Ask, Arc<Mutex<Vec<Option<Request>>>>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (seen, mut left) = (asked.clone(), states.into_iter());
        let ask = move |request| {
            seen.lock().unwrap().push(request);
            left.next().map(status).ok_or_else(|| "gone".to_owned())
        };
        (Box::new(ask), asked)
    }

    fn told(control: &mut Control, state: State) -> Option<String> {
        let generation = control.generation.load(Ordering::Relaxed);
        let (tx, _) = control.channel.get_or_insert_with(channel);
        tx.send(Reply {
            generation,
            result: Ok(status(state)),
        })
        .unwrap();
        control.poll().expect("an answer")
    }

    #[test]
    fn a_change_is_followed_until_lossless_scaling_runs_or_does_not() {
        for end in [State::On, State::Failed] {
            let (ask, asked) = pc([State::Starting, State::Starting, end]);
            let request = Request {
                enabled: true,
                base_fps: None,
            };
            let mut heard = Vec::new();
            follow(Some(request.clone()), ask, |answer| {
                heard.push(answer.unwrap().state);
                Some(Duration::ZERO)
            });
            assert_eq!(heard, [State::Starting, State::Starting, end]);
            // Sent once; the rest only looks.
            assert_eq!(*asked.lock().unwrap(), [Some(request), None, None]);
        }
        // Nobody listens any more: the stream ended, or something newer was asked.
        let (ask, asked) = pc([State::Starting, State::On]);
        follow(None, ask, |_| None);
        assert_eq!(asked.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_start_that_failed_is_said_once_and_the_switch_stands_at_off() {
        let mut control = Control::default();
        // Failed long ago: the menu shows it, nothing pops up.
        assert_eq!(told(&mut control, State::Failed), None);
        assert_eq!(told(&mut control, State::Starting), None);
        let toast = with_lang(Lang::En, || told(&mut control, State::Failed));
        assert_eq!(
            toast.as_deref(),
            Some(rules::note(&status(State::Failed)).en)
        );
        assert_eq!(told(&mut control, State::Failed), None);
        assert!(control.shown() && !rules::is_on(control.status.as_ref().unwrap()));
    }

    #[test]
    fn an_older_answer_and_another_stream_change_nothing() {
        let mut control = Control::default();
        told(&mut control, State::On);
        let (tx, _) = control.channel.as_ref().unwrap();
        let old = Reply {
            generation: control.generation.load(Ordering::Relaxed),
            result: Ok(status(State::Off)),
        };
        tx.send(old).unwrap();
        control.generation.fetch_add(1, Ordering::Relaxed);
        assert_eq!(control.poll(), None);
        assert_eq!(control.status.as_ref().unwrap().state, State::On);
        control.reset();
        assert!(!control.shown());
    }

    #[test]
    fn the_desktop_and_the_tv_say_what_android_says() {
        for words in rules::WORDS {
            let status = status(State::On);
            let filled = words
                .en
                .replace("{}", if words.key == "half" { "60" } else { "120" });
            assert_eq!(with_lang(Lang::En, || say(words, &status)), filled);
            assert_ne!(
                with_lang(Lang::De, || say(words, &status)),
                filled,
                "{} has no German",
                words.key
            );
        }
    }

    #[test]
    fn unified_source_transitions_switch_cleanly_between_off_device_and_pc() {
        assert_eq!(
            plan_source_change(Source::Device, false, false, true, Some(60)),
            vec![UnifiedAction::Device(FrameGeneration::Automatic)]
        );
        assert_eq!(
            plan_source_change(Source::Pc, true, false, true, Some(60)),
            vec![
                UnifiedAction::Device(FrameGeneration::Off),
                UnifiedAction::Pc(Request {
                    enabled: true,
                    base_fps: Some(60),
                }),
            ]
        );
        assert_eq!(
            plan_source_change(Source::Device, false, true, true, Some(60)),
            vec![
                UnifiedAction::Device(FrameGeneration::Automatic),
                UnifiedAction::Pc(Request {
                    enabled: false,
                    base_fps: Some(60),
                }),
            ]
        );
        assert_eq!(
            plan_source_change(Source::Off, true, true, true, Some(60)),
            vec![
                UnifiedAction::Device(FrameGeneration::Off),
                UnifiedAction::Pc(Request {
                    enabled: false,
                    base_fps: Some(60),
                }),
            ]
        );
        // When PC cannot be changed (no host control), switching to Device keeps PC untouched
        // so the dual-on warning stays visible; switching from dual-on to Pc turns Device off.
        assert_eq!(
            plan_source_change(Source::Device, false, true, false, Some(60)),
            vec![UnifiedAction::Device(FrameGeneration::Automatic)]
        );
        assert_eq!(
            plan_source_change(Source::Pc, true, true, false, Some(60)),
            vec![UnifiedAction::Device(FrameGeneration::Off)]
        );
    }
}
