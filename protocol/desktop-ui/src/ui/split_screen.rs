//! Split screen's setup page and its screen selector (`docs/split-screen.md`): a PC and a game for
//! each side, how the screen is cut, the whole screen's resolution and bitrate, which the sides
//! share, the bitrate share, and each side's profile, sound output and microphone.
//! The page only draws and returns [`Command::StartSplit`]; the app starts the streams.

use super::*;

mod setup;
pub(super) use setup::Pick;

use nightjar_policy::split_screen::{
    self as policy, Input, Layout, SHARE_EVEN, SHARE_MAX, SHARE_MIN, SHARE_STEP, Side,
};

/// Split screen is for computers: nobody has tried it on an iPhone, iPad or Apple TV yet.
pub const OFFERED: bool = !cfg!(any(target_os = "ios", target_os = "tvos"));

/// What one side streams, ready to start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SideSetup {
    pub host: u64,
    pub app: i32,
    /// The profile for this side's own settings; None: the profile a stream would use now.
    pub profile: Option<u64>,
    /// The sound output's name; empty: the system's default.
    pub audio_output: String,
    /// The microphone's name; empty: the system's default.
    pub microphone: String,
}

/// What split screen starts with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitSetup {
    pub layout: Layout,
    /// The first side's share of the bitrate, in percent.
    pub share: u8,
    /// The whole screen's resolution, which each side streams half of; None: the screen's own.
    pub resolution: Option<(u32, u32)>,
    /// The whole screen's bitrate in Kbps, which the sides share; 0: Automatic, what a stream of
    /// the whole screen would start at.
    pub bitrate_kbps: u32,
    pub sides: [SideSetup; 2],
}

/// One side as the page edits it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SideDraft {
    pub host: Option<u64>,
    pub app: Option<i32>,
    pub profile: Option<u64>,
    pub audio_output: String,
    pub microphone: String,
}

/// The page's choices, kept while Nightjar runs so a second split screen starts where the first
/// was set up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitDraft {
    pub layout: Layout,
    pub share: u8,
    pub resolution: Option<(u32, u32)>,
    pub bitrate_kbps: u32,
    pub sides: [SideDraft; 2],
}

impl Default for SplitDraft {
    fn default() -> Self {
        Self {
            layout: Layout::SideBySide,
            share: SHARE_EVEN,
            resolution: None,
            bitrate_kbps: 0,
            sides: Default::default(),
        }
    }
}

impl SplitDraft {
    /// The setup, once both sides have a PC and a game on two different PCs; else what is missing.
    pub fn setup(&self) -> Result<SplitSetup, &'static str> {
        policy::check_pair(self.sides[0].host.as_ref(), self.sides[1].host.as_ref())
            .map_err(policy::PairRefusal::en)?;
        let side = |d: &SideDraft| -> Result<SideSetup, &'static str> {
            Ok(SideSetup {
                host: d
                    .host
                    .ok_or(policy::PairRefusal::Missing(Side::First).en())?,
                app: d
                    .app
                    .ok_or(policy::PairRefusal::Missing(Side::First).en())?,
                profile: d.profile,
                audio_output: d.audio_output.clone(),
                microphone: d.microphone.clone(),
            })
        };
        Ok(SplitSetup {
            layout: self.layout,
            share: policy::normalize_share(self.share),
            resolution: self.resolution,
            bitrate_kbps: self.bitrate_kbps,
            sides: [side(&self.sides[0])?, side(&self.sides[1])?],
        })
    }

    /// Two paired PCs start one on each side, the first two of the list.
    fn fill_hosts(&mut self, paired: &[u64]) {
        for (index, side) in self.sides.iter_mut().enumerate() {
            if side.host.is_some_and(|h| !paired.contains(&h)) {
                *side = SideDraft::default();
            }
            if side.host.is_none() {
                side.host = paired.get(index).copied();
            }
        }
    }
}

/// The resolutions the page offers for the whole screen, after the screen's own.
pub const RESOLUTIONS: [(u32, u32); 4] = [(3840, 2160), (2560, 1440), (1920, 1080), (1280, 720)];

/// What a stream of the whole screen starts at with the sides' settings: the higher of the two,
/// where Automatic is turned off from.
fn whole_screen_kbps(bases: &[Settings; 2], draft: &SplitDraft, screen: Display) -> u32 {
    let (width, height) = draft.resolution.unwrap_or((screen.width, screen.height));
    bases
        .iter()
        .map(|base| {
            let mut whole = base.clone();
            (whole.width, whole.height, whole.native_scale) = (width, height, 100);
            stream_mode_default_bitrate(&whole, screen)
        })
        .max()
        .unwrap_or_default()
}

/// The words of a layout, as both clients show them.
pub fn layout_label(layout: Layout) -> &'static str {
    match layout {
        Layout::SideBySide => en("Side by side"),
        Layout::TopBottom => en("Top and bottom"),
    }
}

/// The words of a side for this layout.
pub fn side_label(side: Side, layout: Layout) -> &'static str {
    match (layout, side) {
        (Layout::SideBySide, Side::First) => en("Left"),
        (Layout::SideBySide, Side::Second) => en("Right"),
        (Layout::TopBottom, Side::First) => en("Top"),
        (Layout::TopBottom, Side::Second) => en("Bottom"),
    }
}

/// The share slider's words: each side's percent.
pub fn share_line(layout: Layout, share: u8) -> String {
    let share = policy::normalize_share(share);
    format!(
        "{} {share} % · {} {} %",
        tr(side_label(Side::First, layout)),
        tr(side_label(Side::Second, layout)),
        100 - share
    )
}

/// One input on the screen selector: what it is called and where it plays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectorInput {
    pub input: Input,
    pub name: String,
    pub side: Side,
}

/// What the screen selector shows: the layout, each side's game and PC, and every input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectorView {
    pub layout: Layout,
    pub sides: [String; 2],
    pub inputs: Vec<SelectorInput>,
}

/// Draws the screen selector over the stream: a column for each side with the inputs that play
/// there, and how to move them. Returns whether Done was clicked.
pub fn selector(ctx: &egui::Context, view: &SelectorView) -> bool {
    let mut done = false;
    let screen = ctx.content_rect();
    egui::Area::new(egui::Id::unique("split-selector"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.painter()
                .rect_filled(screen, CornerRadius::ZERO, Color32::from_black_alpha(170));
            let rects = policy::side_rects(
                (screen.width().round() as i32, screen.height().round() as i32),
                view.layout,
            );
            for side in Side::BOTH {
                let r = rects[side.index()];
                let area = Rect::from_min_size(
                    screen.min + vec2(r.x as f32, r.y as f32),
                    vec2(r.w as f32, r.h as f32),
                )
                .shrink(crate::theme::plugin_metrics::gap(space::L));
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
                child.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(tr(side_label(side, view.layout)))
                            .font(bold(t_section()))
                            .color(Color32::WHITE),
                    );
                    ui.label(
                        RichText::new(&view.sides[side.index()])
                            .font(regular(text::BODY))
                            .color(Color32::from_gray(210)),
                    );
                    ui.add_space(crate::theme::plugin_metrics::gap(space::M));
                    let here: Vec<_> = view.inputs.iter().filter(|i| i.side == side).collect();
                    if here.is_empty() {
                        ui.label(
                            RichText::new(tr("Nothing plays here yet"))
                                .font(regular(text::LABEL))
                                .color(Color32::from_gray(170)),
                        );
                    }
                    for input in here {
                        let icon = match input.input {
                            Input::KeyboardMouse => Icon::Keyboard,
                            Input::Pad(_) => Icon::Controller,
                        };
                        // Icon and name as one row, centred under the side's name.
                        let galley = ui.painter().layout_no_wrap(
                            input.name.clone(),
                            semibold(text::BODY),
                            Color32::WHITE,
                        );
                        let size = vec2(22.0 + crate::theme::plugin_metrics::gap(space::S) + galley.size().x, 28.0);
                        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                        let icon_rect = Rect::from_min_size(
                            pos2(rect.left(), rect.center().y - 11.0),
                            Vec2::splat(22.0),
                        );
                        icons::paint(ui.painter(), icon, icon_rect, Color32::WHITE);
                        let text_pos = pos2(
                            icon_rect.right() + crate::theme::plugin_metrics::gap(space::S),
                            rect.center().y - galley.size().y / 2.0,
                        );
                        ui.painter().galley(text_pos, galley, Color32::WHITE);
                    }
                });
            }
            let hint = match view.layout {
                Layout::SideBySide => tr("Press left or right on a controller to move it. Arrow keys move the keyboard and mouse."),
                Layout::TopBottom => tr("Press up or down on a controller to move it. Arrow keys move the keyboard and mouse."),
            };
            let bottom = Rect::from_min_max(
                pos2(screen.left(), screen.bottom() - 96.0),
                screen.max,
            );
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(bottom));
            child.vertical_centered(|ui| {
                ui.label(
                    RichText::new(hint)
                        .font(regular(text::BODY))
                        .color(Color32::WHITE),
                );
                ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
                done = primary_button(ui, tr("Done")).clicked();
            });
        });
    done
}

/// An answer to a [`QuestionView`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Close what the PC runs and start the side's game.
    Replace,
    /// The PC can keep the running game open while starting this side.
    PauseAndPlay,
    /// Play what the PC runs on this side instead.
    Resume(i32),
    /// Leave the side out.
    Cancel,
}

/// What a side's PC asks before the side's game can start, shown in its empty half while the
/// other side plays: the PC runs another game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionView {
    pub title: String,
    pub body: String,
    /// The answers in their order, with their buttons' words.
    pub answers: Vec<(Answer, String)>,
    /// The answer a controller or the keyboard stands on.
    pub chosen: Answer,
}

/// The answers for a PC that runs `running`, and the one the question starts on: the game that
/// runs where it can be resumed, else Cancel, never the one that closes it.
pub fn answers(host: &Host, running: &str, replace: &str) -> (Vec<(Answer, String)>, Answer) {
    let resume = resume_target(host);
    let mut out = vec![(Answer::Replace, tr(replace).to_owned())];
    out.extend(resume.map(|app| (Answer::Resume(app), trf("Resume {}", &[&running]))));
    out.push((Answer::Cancel, tr("Cancel").to_owned()));
    (out, resume.map_or(Answer::Cancel, Answer::Resume))
}

impl QuestionView {
    /// The answer `by` places after the chosen one, which stays at either end.
    pub fn step(&self, by: i32) -> Answer {
        let at = self.answers.iter().position(|(a, _)| *a == self.chosen);
        let last = self.answers.len().saturating_sub(1) as i32;
        let to = (at.unwrap_or(0) as i32 + by).clamp(0, last);
        self.answers.get(to as usize).map_or(self.chosen, |a| a.0)
    }
}

/// Draws the question in `area`, the side's half. Returns the answer clicked.
pub fn question(ctx: &egui::Context, area: Rect, view: &QuestionView) -> Option<Answer> {
    let id = egui::Id::unique("split-question");
    // A row of buttons where they fit, else one under the other, as in a tall half.
    let width =
        (area.width() - 2.0 * crate::theme::plugin_metrics::gap(space::XL)).clamp(200.0, 460.0);
    let mut clicked = None;
    egui::Area::new(id)
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_CENTER)
        .fixed_pos(area.center())
        .constrain_to(area)
        .show(ctx, |ui| {
            widgets::glass_behind(
                ui,
                glass::Material::Panel,
                crate::theme::plugin_metrics::surface(design_tokens::RADIUS_SHEET),
                crate::theme::plugin_metrics::gap(space::L),
                |ui| {
                    ui.set_width(width);
                    ui.add(
                        egui::Label::new(
                            RichText::new(&view.title)
                                .font(bold(text::TITLE))
                                .color(ON_SURFACE),
                        )
                        .wrap(),
                    );
                    ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
                    ui.label(RichText::new(&view.body).color(ON_SURFACE_VARIANT));
                    ui.add_space(crate::theme::plugin_metrics::gap(space::M));
                    ui.horizontal_wrapped(|ui| {
                        for (answer, words) in &view.answers {
                            let button = match answer {
                                Answer::Replace => danger_button(ui, words),
                                Answer::PauseAndPlay => primary_button(ui, words),
                                _ => quiet_button(ui, words),
                            };
                            if *answer == view.chosen {
                                button.request_focus();
                            }
                            if button.clicked() {
                                clicked = Some(*answer);
                            }
                        }
                    });
                },
            );
        });
    clicked
}

/// Split screen in the one Control Center both sides share: which side it shows, each side's
/// game, and what can change during the stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardView {
    pub layout: Layout,
    /// The side the Control Center acts on now.
    pub current: Side,
    /// Each side's game.
    pub sides: [String; 2],
    /// The first side's share of the bitrate, in percent.
    pub share: u8,
    /// The shown side's sound output, by its name (empty: the system's default); None while it
    /// plays no sound here.
    pub audio_output: Option<String>,
    /// The shown side's microphone the same way; None with the microphone off for its PC.
    pub microphone: Option<String>,
}

impl CardView {
    /// The switch between the sides, over the Control Center's modules.
    pub fn switch(&self) -> super::control_center::SideSwitch<'_> {
        super::control_center::SideSwitch {
            sides: Side::BOTH.map(|side| {
                (
                    tr(side_label(side, self.layout)),
                    self.sides[side.index()].as_str(),
                )
            }),
            current: self.current,
        }
    }
}

/// What the Control Center's split screen row asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardAction {
    /// Show this side: the Control Center then acts on it.
    ShowSide(Side),
    /// Open the screen selector.
    Selector,
    /// A new bitrate share.
    Share(u8),
    /// Cut the screen the other way: each side reconnects in its new half.
    Layout(Layout),
    /// The shown side's sound goes to this output (empty: the system's default).
    AudioOutput(String),
    /// The shown side's PC hears this microphone (empty: the system's default).
    Microphone(String),
    /// End this side's stream; the other takes the whole screen.
    EndSide(Side),
    /// Turn the stream into split screen's first side, with this PC's game on the second.
    Add { host: u64, app: i32, layout: Layout },
}

/// A PC the Control Center can add as split screen's second side, with its games once read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddHost {
    pub id: u64,
    pub name: String,
    pub games: Option<Vec<(i32, String)>>,
}

/// The Control Center's form for adding a second PC to a stream: the PCs, and what is chosen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddView {
    pub hosts: Vec<AddHost>,
    pub host: Option<u64>,
    pub app: Option<i32>,
    pub layout: Layout,
    /// The PC asked again what it runs now, since it was picked.
    pub asked: Option<u64>,
    /// What is typed over the open list of games.
    pub query: String,
}

/// Draws the form for adding a second PC to the stream: the layout, a PC and a game.
pub fn show_add_section(ui: &mut Ui, view: &mut AddView) -> Option<CardAction> {
    use crate::glyphs::Icon as G;
    use crate::menu_style;
    use control_center_cards as cards;
    if view.hosts.is_empty() {
        menu_style::note(ui, tr("Split screen needs another paired PC."));
        return None;
    }
    menu_style::note(
        ui,
        tr("Play a second PC's game beside this one: this stream keeps its half."),
    );
    cards::choice(ui, tr("Layout"), |ui, width| {
        Combo::from_id_salt("split-add-layout")
            .width(width)
            .selected_text(tr(layout_label(view.layout)))
            .show_ui(ui, |ui| {
                for layout in [Layout::SideBySide, Layout::TopBottom] {
                    ui.selectable_value(&mut view.layout, layout, tr(layout_label(layout)));
                }
            })
    });
    let before = view.host;
    cards::choice(ui, tr("PC"), |ui, width| {
        let shown = view
            .host
            .and_then(|id| view.hosts.iter().find(|h| h.id == id))
            .map_or_else(|| tr("Pick a PC").to_owned(), |h| h.name.clone());
        Combo::from_id_salt("split-add-pc")
            .width(width)
            .selected_text(shown)
            .show_ui(ui, |ui| {
                for host in &view.hosts {
                    ui.selectable_value(&mut view.host, Some(host.id), &host.name);
                }
            })
    });
    if view.host != before {
        view.app = None;
    }
    let games = view
        .host
        .and_then(|id| view.hosts.iter().find(|h| h.id == id))
        .map(|h| h.games.clone());
    match games {
        Some(Some(games)) => {
            cards::choice(ui, tr("Game"), |ui, width| {
                let shown = view
                    .app
                    .and_then(|id| games.iter().find(|(g, _)| *g == id))
                    .map_or_else(|| tr("Pick a game").to_owned(), |(_, name)| name.clone());
                let list = Combo::from_id_salt("split-add-game")
                    .width(width)
                    .selected_text(shown);
                if games.len() < policy::SEARCH_FROM {
                    return list.show_ui(ui, |ui| {
                        for (id, name) in &games {
                            ui.selectable_value(&mut view.app, Some(*id), name);
                        }
                    });
                }
                let titles: Vec<&str> = games.iter().map(|(_, name)| name.as_str()).collect();
                let shown = list.show_search_ui(ui, &mut view.query, |ui, words| {
                    let found = policy::find_games(&titles, words);
                    if found.is_empty() {
                        menu_style::note(ui, tr("No games match your search."));
                    }
                    for (id, name) in found.into_iter().map(|n| &games[n]) {
                        let option = ui.selectable_value(&mut view.app, Some(*id), name);
                        if option.clicked() {
                            ui.close();
                        }
                    }
                });
                if shown.inner.is_none() {
                    view.query.clear();
                }
                shown
            });
        }
        Some(None) => menu_style::note(ui, tr("Reading the PC's games…")),
        None => {}
    }
    let ready = view.host.zip(view.app);
    let start = ui
        .add_enabled_ui(ready.is_some(), |ui| {
            menu_style::action(ui, G::Plus, tr("Start split screen"), None)
        })
        .inner;
    match ready {
        Some((host, app)) if start.clicked() => Some(CardAction::Add {
            host,
            app,
            layout: view.layout,
        }),
        _ => None,
    }
}

/// A list of this computer's sound outputs or microphones beside its name. Returns the one picked.
fn device_choice(
    ui: &mut Ui,
    label: &str,
    now: &str,
    devices: impl FnOnce() -> Vec<String>,
) -> Option<String> {
    let mut picked = now.to_owned();
    control_center_cards::choice(ui, tr(label), |ui, width| {
        Combo::from_id_salt(("split-device", label))
            .width(width)
            .selected_text(setup::device_label(now))
            .show_ui(ui, |ui| {
                let devices = devices();
                ui.selectable_value(&mut picked, String::new(), setup::device_label(""));
                // A device stays chosen while it is unplugged.
                if !now.is_empty() && !devices.iter().any(|name| name == now) {
                    let gone = trf("{} (disconnected)", &[&now]);
                    ui.selectable_value(&mut picked, now.to_owned(), gone);
                }
                for name in devices {
                    ui.selectable_value(&mut picked, name.clone(), name);
                }
            })
    });
    (picked != now).then_some(picked)
}

/// Draws split screen's page in the Control Center: a tile for what happens at once, then the
/// share, then the shown side's sound output and microphone.
pub fn show_section(ui: &mut Ui, view: &CardView) -> Option<CardAction> {
    use crate::glyphs::Icon as G;
    use control_center_cards as cards;
    let (other, words) = match view.layout {
        Layout::SideBySide => (Layout::TopBottom, tr("Switch to top and bottom")),
        Layout::TopBottom => (Layout::SideBySide, tr("Switch to side by side")),
    };
    let tiles = [
        (G::Controller, tr("Who plays where"), CardAction::Selector),
        (G::Screen, words, CardAction::Layout(other)),
        (G::Leave, tr("Leave"), CardAction::EndSide(view.current)),
    ];
    let mut out = None;
    cards::grid(ui, tiles.len(), |ui, n, width| {
        let (icon, label, action) = tiles[n].clone();
        let tile = cards::Card {
            icon: Some(icon),
            label,
            state: None,
            on: None,
            cap: None,
        };
        if cards::card(ui, egui::Id::unique(("split-tile", n)), width, &tile).clicked() {
            out = Some(action);
        }
    });
    ui.add_space(cards::GAP);
    let mut share = view.share;
    let line = share_line(view.layout, share);
    cards::wide(ui, G::Sliders, tr("Bitrate share"), Some(&line), |ui| {
        let width = ui.available_width();
        let response = crate::theme::bare_slider(
            ui,
            egui::Id::unique("split-share"),
            &mut share,
            SHARE_MIN..=SHARE_MAX,
            f64::from(SHARE_STEP),
            width,
            true,
        );
        // The card's title stands beside the bar: a screen reader hears it with the bar itself.
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_label(tr("Bitrate share"));
            node.set_value(line.as_str());
        });
        // The PCs hear of a new share once the slider settles, not at every step of a drag.
        if share != view.share && (!response.dragged() || response.drag_stopped()) {
            out = Some(CardAction::Share(share));
        }
    });
    let hooks = crate::platform_hooks::hooks();
    if let Some(now) = &view.audio_output {
        let picked = device_choice(ui, en("Sound output"), now, hooks.audio_playback_devices);
        out = out.or(picked.map(CardAction::AudioOutput));
    }
    match &view.microphone {
        Some(now) => {
            let picked = device_choice(ui, en("Microphone"), now, hooks.audio_recording_devices);
            out = out.or(picked.map(CardAction::Microphone));
        }
        None => {
            cards::status_row(ui, tr("Microphone"), tr("Off"));
        }
    }
    out
}

fn t_section() -> f32 {
    super::design_tokens::TYPE_SECTION_SIZE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_starts_only_with_two_pcs_and_two_games() {
        let mut draft = SplitDraft::default();
        assert!(draft.setup().is_err());
        draft.fill_hosts(&[1, 2, 3]);
        assert_eq!(
            (draft.sides[0].host, draft.sides[1].host),
            (Some(1), Some(2))
        );
        assert!(draft.setup().is_err(), "no games yet");
        draft.sides[0].app = Some(10);
        draft.sides[1].app = Some(20);
        let setup = draft.setup().expect("ready");
        assert_eq!((setup.sides[0].host, setup.sides[1].app), (1, 20));
        draft.sides[1].host = Some(1);
        assert_eq!(draft.setup(), Err(policy::PairRefusal::SamePc.en()));
    }

    /// Drives the form by keys as a controller does, one frame at a time.
    struct Form {
        ctx: egui::Context,
        view: AddView,
    }

    impl Form {
        fn new() -> Self {
            let games = |names: &[&str]| {
                Some(
                    (1..)
                        .zip(names)
                        .map(|(id, n)| (id, (*n).to_owned()))
                        .collect(),
                )
            };
            let host = |id, name: &str, games| AddHost {
                id,
                name: name.to_owned(),
                games,
            };
            let ctx = egui::Context::default();
            crate::theme::own_palette();
            crate::theme::apply(&ctx);
            let hosts = vec![
                host(1, "Office", games(&["Racing", "Puzzle"])),
                host(2, "Attic", games(&["Shooter"])),
            ];
            let view = AddView {
                hosts,
                ..AddView::default()
            };
            let mut form = Self { ctx, view };
            form.frame(Vec::new());
            form
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 600.0))),
                events,
                ..Default::default()
            };
            let view = &mut self.view;
            let mut out = self.ctx.run_ui(input, |ui| {
                show_add_section(ui, view);
            });
            out.textures_delta.clear();
        }

        fn press(&mut self, key: Key) {
            let event = |pressed| egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(vec![event(true)]);
            self.frame(vec![event(false)]);
            self.frame(Vec::new());
        }

        fn open(&self) -> bool {
            egui::Popup::is_any_open(&self.ctx)
        }
    }

    #[test]
    fn a_pick_in_the_control_centers_form_closes_its_list() {
        let mut form = Form::new();
        // Layout, then PC.
        form.press(Key::Tab);
        form.press(Key::Enter);
        assert!(form.open());
        form.press(Key::ArrowDown);
        form.press(Key::Enter);
        assert_eq!(form.view.layout, Layout::TopBottom);
        assert!(!form.open(), "the layout's list");
        form.press(Key::ArrowDown);
        form.press(Key::Enter);
        assert!(form.open());
        form.press(Key::Enter);
        assert_eq!(form.view.host, Some(1));
        assert!(!form.open(), "the PC's list");
        form.press(Key::ArrowDown);
        form.press(Key::Enter);
        assert!(form.open());
        form.press(Key::ArrowDown);
        form.press(Key::Enter);
        assert_eq!(form.view.app, Some(2));
        assert!(!form.open(), "the game's list");
    }

    #[test]
    fn a_long_list_of_games_in_the_control_center_has_a_search() {
        let mut form = Form::new();
        let games = (1..=12).map(|n| match n {
            7 => (7, "Café Showdown".to_owned()),
            n => (n, format!("Game {n}")),
        });
        form.view.hosts[0].games = Some(games.collect());
        form.view.host = Some(1);
        form.frame(Vec::new());
        // Layout, PC, then the games.
        for _ in 0..3 {
            form.press(Key::Tab);
        }
        form.press(Key::Enter);
        assert!(form.open());
        assert!(!form.ctx.text_edit_focused(), "it starts on the games");
        form.press(Key::ArrowUp);
        assert!(form.ctx.text_edit_focused());
        for text in ["cafe", " ", "show"] {
            form.frame(vec![egui::Event::Text(text.into())]);
        }
        assert_eq!(form.view.query, "cafe show");
        assert!(form.open(), "typing leaves the list open");
        form.press(Key::Enter);
        assert!(
            form.open() && form.view.app.is_none(),
            "on to what it found"
        );
        form.press(Key::Enter);
        assert_eq!(form.view.app, Some(7));
        form.frame(Vec::new());
        assert!(!form.open());
        assert_eq!(form.view.query, "", "whole again the next time");
    }

    /// The bar has no words of its own: the card's title names it for a screen reader.
    #[test]
    fn the_share_bar_says_what_it_sets() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::theme::own_palette();
        crate::theme::apply(&ctx);
        let view = CardView {
            layout: Layout::SideBySide,
            current: Side::First,
            sides: ["Racing".to_owned(), "Puzzle".to_owned()],
            share: 60,
            audio_output: None,
            microphone: None,
        };
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 600.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            show_section(ui, &view);
        });
        out.textures_delta.clear();
        let update = out.platform_output.accesskit_update.expect("nodes");
        let bars: Vec<_> = update
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == egui::accesskit::Role::Slider)
            .map(|(_, node)| (node.label(), node.value()))
            .collect();
        let line = share_line(Layout::SideBySide, 60);
        assert_eq!(bars, [(Some(tr("Bitrate share")), Some(line.as_str()))]);
    }

    fn asking(resume: Option<i32>) -> QuestionView {
        let mut answers = vec![(Answer::Replace, "Quit game".to_owned())];
        answers.extend(resume.map(|app| (Answer::Resume(app), "Resume Racing".to_owned())));
        answers.push((Answer::Cancel, "Cancel".to_owned()));
        QuestionView {
            title: "Close Racing and start Puzzle?".to_owned(),
            body: "Unsaved progress in it is lost.".to_owned(),
            answers,
            chosen: resume.map_or(Answer::Cancel, Answer::Resume),
        }
    }

    #[test]
    fn a_questions_answers_are_walked_from_end_to_end() {
        let mut view = asking(Some(7));
        assert_eq!(view.step(-1), Answer::Replace);
        assert_eq!(view.step(1), Answer::Cancel);
        view.chosen = Answer::Cancel;
        assert_eq!(view.step(1), Answer::Cancel, "it stays at the end");
        let without = asking(None);
        assert_eq!(without.step(-1), Answer::Replace, "nothing to resume");
    }

    /// The question stands in its side's half, whichever that is, and a click gives its answer.
    #[test]
    fn a_question_is_asked_and_answered_in_its_half() {
        for half in [
            Rect::from_min_size(pos2(480.0, 0.0), vec2(480.0, 540.0)),
            Rect::from_min_size(pos2(0.0, 270.0), vec2(960.0, 270.0)),
        ] {
            let ctx = egui::Context::default();
            crate::theme::own_palette();
            crate::theme::apply(&ctx);
            let view = asking(Some(7));
            let frame = |events| {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(960.0, 540.0))),
                    events,
                    ..Default::default()
                };
                let mut answer = None;
                let mut out = ctx.run_ui(input, |ui| answer = question(ui.ctx(), half, &view));
                out.textures_delta.clear();
                answer
            };
            for _ in 0..3 {
                assert_eq!(frame(Vec::new()), None);
            }
            let id = egui::Id::unique("split-question");
            let panel = ctx.memory(|m| m.area_rect(id)).expect("the question");
            assert!(
                half.expand(1.0).contains_rect(panel),
                "{panel:?} in {half:?}"
            );
            // Clicks along its row of buttons, from the right: the first to answer is the last button.
            let clicked = (0..panel.width() as i32).rev().step_by(4).find_map(|x| {
                let pos = pos2(panel.left() + x as f32, panel.bottom() - space::L - 16.0);
                let button = |pressed| egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                frame(vec![egui::Event::PointerMoved(pos)]);
                frame(vec![button(true)]);
                frame(vec![button(false)])
            });
            assert_eq!(clicked, Some(Answer::Cancel), "{half:?}");
        }
    }

    #[test]
    fn an_unpaired_pc_leaves_the_draft() {
        let mut draft = SplitDraft::default();
        draft.fill_hosts(&[1, 2]);
        draft.sides[1].app = Some(5);
        draft.fill_hosts(&[1, 3]);
        assert_eq!(draft.sides[1].host, Some(3));
        assert_eq!(draft.sides[1].app, None);
    }

    #[test]
    fn the_share_reads_as_both_sides() {
        assert_eq!(share_line(Layout::SideBySide, 60), "Left 60 % · Right 40 %");
        assert_eq!(share_line(Layout::TopBottom, 3), "Top 10 % · Bottom 90 %");
    }
}
