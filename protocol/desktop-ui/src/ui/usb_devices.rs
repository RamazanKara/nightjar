//! USB devices plugged in here, as one list on every surface: an icon, a name with one state line, one
//! action column as wide as the longest action word, and "…" for the rest. The same row stands on the
//! PC's page ([`Launcher::usb_page`]) and in the Control Center ([`panel_list`]); [`Question`] is the one
//! card that asks, waits and explains, and nothing in it moves while it changes. What a device is and
//! what its row says is decided in `nightjar_policy::usb_devices`, for every app alike.

use super::widgets::*;
use super::*;
use nightjar_policy::usb_devices as table;
use rubylight_native_api::usb::UsbHostState;
use std::collections::HashMap;
pub use table::{Act, Answers, Kind, Stand, Weight};

/// The least the words keep beside the action, at the usual text size. With less the action goes under
/// them, for every row of the list alike. Android's list has the same number (`UsbDeviceList.java`).
pub const WORDS_LEAST: f32 = 120.0;

/// A device plugged in here, as the app found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plugged {
    /// The port it sits at.
    pub at: String,
    pub vid: u16,
    pub pid: u16,
    pub known: table::Device,
    /// What has to be done here first, once, in the player's words.
    pub needs: Option<String>,
    /// What the system asks when it is lent, in the player's words.
    pub asks: Option<String>,
}

impl Plugged {
    pub fn key(&self) -> String {
        table::key(self.vid, self.pid)
    }
}

/// What the launcher knows about the devices plugged in here.
#[derive(Clone, Debug, Default)]
pub struct UsbDevices {
    /// None until the app has looked.
    pub plugged: Option<Vec<Plugged>>,
    /// The models that come along once, by the PC whose next stream they were chosen for.
    pub once: HashMap<u64, Vec<String>>,
}

impl UsbDevices {
    /// The models that come along with the next stream from `host` only.
    pub fn once(&self, host: u64) -> &[String] {
        self.once.get(&host).map_or(&[], Vec::as_slice)
    }
}

/// One row of the list, in the player's language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    icon: Icon,
    pub name: String,
    pub state: String,
    pub weight: Weight,
    pub act: Option<Press>,
    /// What "…" opens under the row.
    more: Option<More>,
    /// The port, by which the row keeps its "…" open and its focus.
    pub at: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct More {
    notes: Vec<String>,
    /// "Bring it along by itself", and whether it is on.
    along: Option<bool>,
    /// "Use on PC" stands here, because the row itself does not offer it.
    lend: bool,
    id: String,
}

/// What was pressed in a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Act(Act),
    /// The PC's own row, while it has never been set up.
    SetUp,
    Along(bool),
}

impl Press {
    const ACTIONS: [Press; 4] = [
        Press::Act(Act::Use),
        Press::Act(Act::GiveBack),
        Press::Act(Act::Keep),
        Press::SetUp,
    ];

    /// Short, so the column fits in every language; the state line has the rest.
    fn words(self) -> &'static str {
        match self {
            Press::Act(Act::Use) => en("Use on PC"),
            Press::Act(Act::GiveBack) => en("Give back"),
            Press::Act(Act::Keep) => en("Keep here"),
            Press::SetUp => en("Set up"),
            Press::Along(_) => en("Bring it along by itself"),
        }
    }
}

fn icon(kind: Kind) -> Icon {
    match kind {
        Kind::Wheel | Kind::Pedals => Icon::Wheel,
        Kind::Stick | Kind::Throttle => Icon::Stick,
        Kind::Tablet => Icon::Pencil,
        Kind::SecurityKey => Icon::Key,
        Kind::Drive => Icon::FlashDrive,
        Kind::Camera => Icon::Camera,
        Kind::Sound => Icon::Speaker,
        Kind::Controller => Icon::Gamepad,
        Kind::Keyboard => Icon::Keyboard,
        Kind::Mouse => Icon::Mouse,
        Kind::Receiver | Kind::Network | Kind::Hub | Kind::Other => Icon::Usb,
    }
}

/// The row of `device`, answered about with `answers`, standing at `stand`; `why` is what it waits for or
/// what went wrong. `playing`: the list is the Control Center's. None for a device that is not in the list.
pub fn line(
    device: &Plugged,
    answers: Answers,
    stand: Stand,
    why: Option<&str>,
    playing: bool,
) -> Option<Line> {
    use table::{State, Way};
    let table::Device {
        kind,
        way,
        ref name,
    } = device.known;
    if !table::listed(way, answers, stand) {
        return None;
    }
    let row = table::row(way, answers, stand, playing);
    let (mut weight, mut act) = (row.weight, row.act);
    let mut state = match row.state {
        State::ComesAlong => tr("Comes along by itself"),
        State::ComesOnce => tr("Comes along next time"),
        State::StaysHere => tr("Stays here"),
        State::InStream => tr("Works in the stream"),
        State::OnItsWay => tr("On its way…"),
        State::OnPc => tr("On the PC"),
        State::Waiting | State::Failed => why.unwrap_or(tr("It did not work")),
    };
    let mut notes = Vec::new();
    if stand == Stand::Failed || stand == Stand::Waiting {
        notes.extend(why.map(str::to_owned));
    }
    if stand == Stand::Here
        && let Some(needs) = &device.needs
    {
        notes.push(needs.clone());
        if way != Way::Stays && matches!(row.state, State::ComesAlong | State::ComesOnce) {
            (state, weight) = (tr("Needs one step"), Weight::Warn);
            act = Some(Act::Use);
        }
    }
    match (kind, way) {
        _ if kind.stops_here() => notes.push(tr("It stops working here while the PC has it.").into()),
        (Kind::Network, _) => notes.push(tr("Network adapters stay here. The PC takes them only with “Allow USB network adapters” on in its Settings.").into()),
        (Kind::Drive, _) => notes.push(tr("Eject it on the PC before you give it back, or files can be lost.").into()),
        (_, Way::Stream) => notes.push(tr("It works in the stream already. Lend it only for a game that needs the device itself.").into()),
        _ => {}
    }
    if stand != Stand::OnPc {
        notes.extend(device.asks.clone());
    }
    Some(Line {
        icon: icon(kind),
        name: name.clone(),
        state: state.to_owned(),
        weight,
        act: act.map(Press::Act),
        more: Some(More {
            notes,
            along: (answers.along || kind.may_come_along())
                .then_some(answers.along && !answers.keep),
            lend: act.is_none(),
            id: format!("USB {:04x}:{:04x} · {}", device.vid, device.pid, device.at),
        }),
        at: device.at.clone(),
    })
}

impl Line {
    /// Without "Bring it along by itself": the game's settings keep such devices here.
    pub fn never_along(mut self) -> Self {
        if let Some(more) = &mut self.more {
            more.along = None;
        }
        self
    }
}

/// What a PC says about itself first in the list, while it takes no USB devices yet.
pub fn pc_line(pc: &str, state: UsbHostState) -> Option<Line> {
    let (says, act) = match state {
        UsbHostState::Ready | UsbHostState::Unknown => return None,
        UsbHostState::NeedsSetup => (en("Needs one step"), Some(Press::SetUp)),
        UsbHostState::SettingUp => (en("Being set up on the PC…"), None),
        UsbHostState::NeedsRestart => (en("Restart the PC once"), None),
        UsbHostState::NeedsAdministrator => (en("The PC’s web UI shows how, under Devices"), None),
        UsbHostState::Off => (en("USB devices are turned off on this PC"), None),
        UsbHostState::NotAllowed => (en("Not allowed for this device"), None),
    };
    let weight = if state == UsbHostState::SettingUp {
        Weight::Quiet
    } else {
        Weight::Warn
    };
    Some(Line {
        icon: Icon::Monitor,
        name: pc.to_owned(),
        state: tr(says).to_owned(),
        weight,
        act,
        more: None,
        at: String::new(),
    })
}

/// How a surface spaces a row; every value is the surface's own.
#[derive(Clone, Copy)]
struct Fit {
    pad: f32,
    icon: f32,
    icon_gap: f32,
    size: Size,
    air: f32,
}

impl Fit {
    /// How far the box of "…" reaches past the margin, so that its dots end where the row's words may.
    fn more_out(self) -> f32 {
        (self.size.height - self.icon) / 2.0
    }
}

/// The page's: a settings row's margins.
const PAGE: Fit = Fit {
    pad: 18.0,
    icon: 24.0,
    icon_gap: space::M,
    size: Size::CONTROL,
    air: 10.0,
};

/// How the list shares its width, once for all its rows.
#[derive(Clone, Copy, Debug)]
struct Columns {
    words: f32,
    act: f32,
    /// The action stands under the words.
    under: bool,
}

fn columns(ui: &Ui, fit: Fit, width: f32) -> Columns {
    let act = Press::ACTIONS
        .into_iter()
        .map(|act| fit.size.width(ui, false, tr(act.words())))
        .fold(0.0, f32::max)
        .ceil();
    let room = width - 2.0 * fit.pad - fit.icon - fit.icon_gap - fit.size.height + fit.more_out();
    let beside = room - act - space::M;
    let under = beside < WORDS_LEAST;
    Columns {
        words: if under { room - space::S } else { beside },
        act,
        under,
    }
}

/// Where the parts were drawn in this pass, in their order, for the tests that measure the pictures.
#[cfg(test)]
pub(crate) type Drawn = (u64, Vec<(&'static str, Rect)>);

#[cfg(test)]
pub(crate) fn drawn_id() -> Id {
    Id::unique("usb-drawn")
}

#[cfg(test)]
fn drawn(ui: &Ui, part: &'static str, at: Rect) {
    let pass = ui.ctx().cumulative_pass_nr();
    ui.data_mut(|d| {
        let (last, parts) = d.get_temp_mut_or_default::<Drawn>(drawn_id());
        if std::mem::replace(last, pass) != pass {
            parts.clear();
        }
        parts.push((part, at));
    });
}

/// The app itself measures nothing.
#[cfg(not(test))]
fn drawn(_: &Ui, _: &'static str, _: Rect) {}

/// Whether the "…" of the row at `at` is open, on whichever surface the list stands.
pub(super) fn open_id() -> Id {
    Id::unique("usb-row-open")
}

/// Draws one row at `rect`, which is as high as [`row_height`] says, and adds its buttons to `buttons`,
/// each with the key the page remembers the focus by.
fn row_in(
    ui: &mut Ui,
    rect: Rect,
    fit: Fit,
    columns: Columns,
    line: &Line,
    buttons: &mut Vec<(Response, String)>,
) -> Option<Press> {
    let words_x = rect.left() + fit.pad + fit.icon + fit.icon_gap;
    let ink = match line.weight {
        Weight::Quiet => *ON_SURFACE_VARIANT,
        Weight::Full => *ON_SURFACE,
        Weight::Warn => *WARN,
    };
    // Without an action its room is the words'.
    let words_w = match line.act {
        None if !columns.under => columns.words + space::M + columns.act,
        _ => columns.words,
    };
    let name =
        control_center_cards::line(ui, &line.name, semibold(text::BODY), *ON_SURFACE, words_w);
    let state = control_center_cards::line(ui, &line.state, regular(text::LABEL), ink, words_w);
    let words_h = name.size().y + 2.0 + state.size().y;
    let line_h = words_h.max(fit.size.height);
    // The name, its state and "…" stay where they are; only the action goes under them.
    let middle = if columns.under {
        rect.top() + fit.air + line_h / 2.0
    } else {
        rect.center().y
    };
    let icon = Rect::from_center_size(
        pos2(rect.left() + fit.pad + fit.icon / 2.0, middle),
        Vec2::splat(fit.icon),
    );
    icons::paint(ui.painter(), line.icon, icon, *ON_SURFACE);
    let top = middle - words_h / 2.0;
    let name_at = Rect::from_min_size(pos2(words_x, top), name.size());
    let state_at = Rect::from_min_size(pos2(words_x, name_at.bottom() + 2.0), state.size());
    let label = ui.interact(
        name_at.union(state_at),
        ui.unique_id().with(("usb-words", &line.at)),
        Sense::hover(),
    );
    let said = format!("{}, {}", line.name, line.state);
    label.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &said));
    ui.painter().galley(name_at.min, name, *ON_SURFACE);
    ui.painter().galley(state_at.min, state, ink);
    for (part, at) in [
        ("row", rect),
        ("icon", icon),
        ("name", name_at),
        ("state", state_at),
    ] {
        drawn(ui, part, at);
    }

    let more_at = Rect::from_center_size(
        pos2(rect.right() - fit.pad - fit.icon / 2.0, middle),
        Vec2::splat(fit.size.height),
    );
    let act_at = if columns.under {
        let top = rect.top() + fit.air + line_h + space::S;
        Rect::from_min_size(pos2(words_x, top), vec2(columns.act, fit.size.height))
    } else {
        Rect::from_min_size(
            pos2(more_at.left() - columns.act, middle - fit.size.height / 2.0),
            vec2(columns.act, fit.size.height),
        )
    };
    let mut pressed = None;
    if let Some(act) = line.act {
        let said = format!("{}: {}", line.name, tr(act.words()));
        let face = Face::new(None, tr(act.words()), Tone::Quiet, fit.size).said(&said);
        let id = ui.unique_id().with(("usb-act", &line.at));
        let button = button_in(ui, act_at, id, face, true);
        // Only the action that was pressed: the row may offer another by the time the finger is up.
        if clicked_for(&button, (&line.at, act.words())) {
            pressed = Some(act);
        }
        drawn(ui, "act", act_at);
        buttons.push((button, format!("usb-act-{}", line.at)));
    }
    if line.more.is_some() {
        let said = format!("{}: {}", line.name, tr("More"));
        let face = Face::new(Some(Icon::Dots), "", Tone::Bare, fit.size).said(&said);
        let id = ui.unique_id().with(("usb-more", &line.at));
        let button = button_in(ui, more_at, id, face, true);
        if button.clicked() {
            ui.data_mut(|d| {
                let open = d.get_temp_mut_or_default::<String>(open_id());
                *open = if *open == line.at {
                    String::new()
                } else {
                    line.at.clone()
                };
            });
        }
        drawn(ui, "more", more_at);
        buttons.push((button, format!("usb-more-{}", line.at)));
    }
    pressed
}

/// One height for every row of a list. Where the actions stand under the words, a row without one ends
/// after its words instead of leaving a hole.
fn row_height(ui: &Ui, fit: Fit, columns: Columns, line: &Line) -> f32 {
    let high = |font: egui::FontId| {
        ui.painter()
            .layout_no_wrap("X".to_owned(), font, Color32::PLACEHOLDER)
            .size()
            .y
    };
    let words = high(semibold(text::BODY)) + 2.0 + high(regular(text::LABEL));
    let first = words.max(fit.size.height);
    let under = if columns.under && line.act.is_some() {
        space::S + fit.size.height
    } else {
        0.0
    };
    (first + under + 2.0 * fit.air).round()
}

/// What "…" opens: the words that explain, the switch, and the device's number for who needs it. The
/// parts stand where the names do. Without `draw` it only measures.
fn more_in(
    ui: &mut Ui,
    rect: Rect,
    fit: Fit,
    line: &Line,
    more: &More,
    mut draw: Option<&mut Vec<(Response, String)>>,
) -> (f32, Option<Press>) {
    let left = rect.left() + fit.pad + fit.icon + fit.icon_gap;
    let width = (rect.right() - fit.pad - left).max(1.0);
    let (mut y, mut pressed) = (rect.top(), None);
    let quiet = *ON_SURFACE_VARIANT;
    let lay = |ui: &Ui, words: &str, ink, width: f32| {
        ui.painter()
            .layout(words.to_owned(), regular(text::LABEL), ink, width)
    };
    for note in &more.notes {
        let words = lay(ui, note, quiet, width);
        let high = words.size().y;
        if draw.is_some() {
            ui.painter().galley(pos2(left, y), words, quiet);
        }
        y += high + space::S;
    }
    if let Some(on) = more.along {
        let track = vec2(design_tokens::SIZE_SWITCH_W, design_tokens::SIZE_SWITCH_H);
        let words = ui.painter().layout(
            tr(Press::Along(on).words()).to_owned(),
            regular(text::BODY),
            *ON_SURFACE,
            (width - track.x - space::M).max(40.0),
        );
        let high = words.size().y.max(fit.size.height);
        if let Some(buttons) = &mut draw {
            let row = Rect::from_min_size(pos2(left, y), vec2(width, high));
            let id = ui.unique_id().with(("usb-along", &line.at));
            let button = ui
                .interact(row, id, Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let said = format!("{}: {}", line.name, words.text());
            let enabled = ui.is_enabled();
            button
                .widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, enabled, on, &said));
            let at = pos2(left, row.center().y - words.size().y / 2.0);
            ui.painter().galley(at, words, *ON_SURFACE);
            let middle = pos2(row.right() - track.x / 2.0, row.center().y);
            let track = Rect::from_center_size(middle, track);
            let mut shapes = Vec::new();
            let along = switch_along(ui.ctx(), id, on);
            switch_shapes(&mut shapes, ui.ctx(), track, along);
            ui.painter().extend(shapes);
            focus_ring(ui, track, &button, (track.height() / 2.0) as u8);
            if button.clicked() {
                pressed = Some(Press::Along(!on));
            }
            buttons.push((button, format!("usb-along-{}", line.at)));
        }
        y += high + space::S;
    }
    if more.lend {
        let lend = Press::Act(Act::Use);
        if let Some(buttons) = &mut draw {
            let said = format!("{}: {}", line.name, tr(lend.words()));
            let face = Face::new(None, tr(lend.words()), Tone::Quiet, fit.size).said(&said);
            let size = vec2(face.width(ui).min(width), fit.size.height);
            let id = ui.unique_id().with(("usb-lend", &line.at));
            let button = button_in(ui, Rect::from_min_size(pos2(left, y), size), id, face, true);
            if button.clicked() {
                pressed = Some(lend);
            }
            buttons.push((button, format!("usb-lend-{}", line.at)));
        }
        y += fit.size.height + space::S;
    }
    let id = lay(ui, &more.id, quiet, width);
    let high = id.size().y;
    if draw.is_some() {
        ui.painter().galley(pos2(left, y), id, quiet);
    }
    (y + high + fit.air + space::XS - rect.top(), pressed)
}

/// Draws the rows with what `place` gives each, and answers the row that was pressed.
fn rows(
    ui: &mut Ui,
    fit: Fit,
    lines: &[Line],
    buttons: &mut Vec<(Response, String)>,
    place: impl Fn(&mut Ui, f32) -> Rect,
) -> Option<(usize, Press)> {
    let width = ui.available_width();
    let columns = columns(ui, fit, width);
    let open = ui.data(|d| d.get_temp::<String>(open_id()));
    let mut pressed = None;
    for (index, line) in lines.iter().enumerate() {
        let head = row_height(ui, fit, columns, line);
        let more = line
            .more
            .as_ref()
            .filter(|_| open.as_ref() == Some(&line.at));
        let within = Rect::from_min_size(ui.cursor().min, vec2(width, 0.0));
        let tail = more.map_or(0.0, |more| more_in(ui, within, fit, line, more, None).0);
        let rect = place(ui, head + tail);
        let (top, rest) = rect.split_top_bottom_at_y(rect.top() + head);
        let act = row_in(ui, top, fit, columns, line, buttons);
        let more = more.and_then(|more| more_in(ui, rest, fit, line, more, Some(buttons)).1);
        pressed = pressed.or(act.or(more).map(|press| (index, press)));
    }
    pressed
}

/// The list on a page: one card, its lines starting where the names do.
pub(super) fn page_list(
    ui: &mut Ui,
    lines: &[Line],
    buttons: &mut Vec<(Response, String)>,
) -> Option<(usize, Press)> {
    rows(ui, PAGE, lines, buttons, |ui, height| {
        surface_row(ui, height, PAGE.pad + PAGE.icon + PAGE.icon_gap)
    })
}

/// The list on a page of the Control Center: rows straight on the panel, with its icons and its height.
/// Answers the row that was pressed, and what.
pub fn panel_list(ui: &mut Ui, lines: &[Line], focus_first: bool) -> Option<(usize, Press)> {
    let close = control_center::is_close(ui.ctx());
    let fit = Fit {
        pad: crate::menu_style::PAD,
        icon: control_center_cards::ICON,
        icon_gap: control_center_cards::ICON_GAP,
        size: if close { Size::COMPACT } else { Size::CONTROL },
        air: space::S,
    };
    let mut buttons = Vec::new();
    let pressed = ui
        .scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            rows(ui, fit, lines, &mut buttons, |ui, height| {
                let width = ui.available_width();
                ui.allocate_exact_size(vec2(width, height), Sense::hover())
                    .0
            })
        })
        .inner;
    if focus_first && let Some((first, _)) = buttons.first() {
        first.request_focus();
    }
    pressed
}

/// What the card stands at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Plugged in: use it on the PC?
    Ask,
    /// Said yes; the system asks for permission or the device is on its way.
    Working,
    /// The PC has never been set up for USB.
    SetUp,
    /// The PC is being set up.
    SettingUp,
    /// The PC is set up and has to restart once.
    Restart,
    /// The PC's administrator has to set it up (Linux).
    Administrator,
    /// This computer needs something first ([`Plugged::needs`]).
    Here,
    /// Why it did not work, in one line.
    Failed(String),
}

/// The card about one device: who it is about, and where it stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub device: Plugged,
    pub host: u64,
    pub pc: String,
    pub stage: Stage,
    /// "Automatic USB forwarding" is off: a yes is for the next stream alone.
    pub once: bool,
}

/// How the card was answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The main button: use it, set up, or try again.
    Yes,
    /// Keep here.
    No,
}

/// What a card's stage says: the line under the name, what it means, and the main button.
struct Says {
    state: String,
    text: String,
    yes: &'static str,
    working: bool,
}

impl Question {
    /// The stages this card can come to say, whose words it keeps the room for.
    pub(super) fn stages(&self) -> Vec<Stage> {
        let mut all = vec![
            Stage::Ask,
            Stage::Working,
            Stage::SetUp,
            Stage::SettingUp,
            Stage::Restart,
            Stage::Administrator,
        ];
        all.extend(self.device.needs.is_some().then_some(Stage::Here));
        all
    }

    /// What a yes leads to: from then on by itself, or with the next stream.
    fn comes(&self, by_itself: bool) -> String {
        let name = &self.device.known.name;
        if by_itself {
            trf("{} comes along when you play", &[name])
        } else {
            trf("{} comes along next time you play", &[name])
        }
    }

    fn says(&self, stage: &Stage) -> Says {
        let pc = &self.pc;
        let asks = self.device.asks.as_deref();
        let says = |state: String, text: &str, yes, working| Says {
            state,
            text: text.to_owned(),
            yes,
            working,
        };
        match stage {
            Stage::Ask => {
                let (after, gap) = if self.once {
                    (self.comes(false), "\n")
                } else {
                    let lasts = tr("From then on it comes along by itself when you play.");
                    (lasts.to_owned(), " ")
                };
                let text = asks.map_or(after.clone(), |asks| format!("{after}{gap}{asks}"));
                says(trf("Use it on {}?", &[pc]), &text, en("Use on PC"), false)
            }
            Stage::Working => {
                let text = asks.unwrap_or(tr("This takes a moment."));
                says(trf("On its way to {}…", &[pc]), text, en("Use on PC"), true)
            }
            Stage::SetUp => {
                let text = tr("USB is set up there once. Nobody may be streaming meanwhile.");
                says(trf("{} needs one step", &[pc]), text, en("Set up"), false)
            }
            Stage::SettingUp => {
                let text = tr("USB is set up there once. Nobody may be streaming meanwhile.");
                says(
                    trf("Setting up USB devices on {}", &[pc]),
                    text,
                    en("Set up"),
                    true,
                )
            }
            Stage::Restart => {
                let text = tr("USB devices work on it after that.");
                says(trf("Restart {} once", &[pc]), text, en("Try again"), false)
            }
            Stage::Administrator => {
                let text = tr(
                    "The PC’s administrator has to install its USB driver first. The PC’s web UI shows how, under Devices.",
                );
                says(
                    trf("{} needs one step", &[pc]),
                    text,
                    en("Try again"),
                    false,
                )
            }
            Stage::Here => {
                let text = self.device.needs.as_deref().unwrap_or_default();
                says(
                    tr("Needs one step").to_owned(),
                    text,
                    en("Try again"),
                    false,
                )
            }
            Stage::Failed(why) => says(
                tr("It did not work").to_owned(),
                why,
                en("Try again"),
                false,
            ),
        }
    }
}

/// When the press began that this frame ends, on the clock of egui, or None when a held key only repeats.
fn press_began(ctx: &egui::Context) -> Option<f64> {
    let id = Id::unique("usb-card-press");
    let (now, down, pressed, released, repeats) = ctx.input(|i| {
        let key = |again: bool| {
            i.events.iter().any(|event| {
                matches!(event, egui::Event::Key { key: egui::Key::Enter | egui::Key::Space, pressed: true, repeat, .. } if *repeat == again)
            })
        };
        let pointer = &i.pointer;
        (i.time, pointer.press_start_time(), pointer.any_pressed(), pointer.any_released(), key(true) && !key(false))
    });
    let began = down.or(pressed.then_some(now));
    if let Some(began) = began {
        ctx.data_mut(|d| d.insert_temp(id, began));
    }
    if released {
        ctx.data(|d| d.get_temp(id))
    } else {
        (!repeats).then_some(now)
    }
}

/// Whether the press this frame ends counts: not one that began right after the card came up, nor right
/// after the window changed its shape.
fn settled(ctx: &egui::Context, about: &str) -> bool {
    let id = Id::unique("usb-card-still");
    let ms = |seconds: f64| (seconds.max(0.0) * 1000.0) as u64;
    let began = press_began(ctx);
    let now = ms(ctx.input(|i| i.time));
    let shape = ctx.content_rect().size();
    let pass = ctx.cumulative_pass_nr();
    let still = ctx.data_mut(|d| {
        let mut still = d
            .get_temp::<(table::Stillness, String, u64)>(id)
            .filter(|(_, was, last)| was == about && last + 2 >= pass)
            .map_or_else(Default::default, |(still, ..)| still);
        still.drawn(now, (shape.x as i32, shape.y as i32));
        d.insert_temp(id, (still, about.to_owned(), pass));
        still
    });
    let left = still.left(now);
    if left > 0 {
        ctx.request_repaint_after(std::time::Duration::from_millis(left));
    }
    began.is_some_and(|began| still.takes(ms(began)))
}

/// How wide the card is where there is room.
const CARD_WIDTH: f32 = 420.0;

/// The card as a dialog. What a press answers is the caller's to do. `chosen` is the button that takes
/// the focus now, if the caller moves it.
pub fn question_card(
    ctx: &egui::Context,
    question: &Question,
    chosen: Option<Answer>,
) -> Option<Answer> {
    let takes = settled(ctx, &question.device.at);
    let mut answer = None;
    modal(ctx, "usb-question", |ui| {
        fit_width(ui, CARD_WIDTH);
        answer = card(ui, question, chosen, takes);
    });
    answer
}

/// The same card over a stream: at the foot of the picture, which stays in full light.
pub fn question_over_stream(
    ctx: &egui::Context,
    question: &Question,
    chosen: Option<Answer>,
) -> Option<Answer> {
    let takes = settled(ctx, &question.device.at);
    let mut answer = None;
    let room = ctx.content_rect().shrink(space::L);
    egui::Area::new(Id::unique("usb-question-stream"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_BOTTOM)
        // The glass reaches past what stands on it by its margin.
        .fixed_pos(room.center_bottom() - vec2(0.0, DIALOG_MARGIN))
        .constrain_to(room)
        .show(ctx, |ui| {
            glass_behind(
                ui,
                glass::Material::Panel,
                crate::theme::plugin_metrics::surface(design_tokens::RADIUS_SHEET),
                DIALOG_MARGIN,
                |ui| {
                    ui.set_width(CARD_WIDTH.min(room.width() - 2.0 * DIALOG_MARGIN));
                    answer = card(ui, question, chosen, takes);
                },
            );
        });
    answer
}

/// What stands on the card. `takes`: a press that ends in this frame counts.
fn card(ui: &mut Ui, question: &Question, chosen: Option<Answer>, takes: bool) -> Option<Answer> {
    let mut answer = None;
    let width = ui.available_width();
    let title = dialog_title(ui, question.device.known.name.as_str());
    drawn(ui, "card.title", title.rect);
    let says = question.says(&question.stage);
    let ink = *ON_SURFACE;
    let state = control_center_cards::line(ui, &says.state, semibold(text::BODY), ink, width);
    let state = ui.label(state);
    drawn(ui, "card.state", state.rect);
    ui.add_space(space::XS);
    // As high as the longest of what this card may come to say, so the buttons stay in place; a
    // reason that is longer than that is whole behind the device's "…".
    let stages: Vec<Says> = question.stages().iter().map(|s| question.says(s)).collect();
    let (font, ink) = (regular(text::BODY), *ON_SURFACE_VARIANT);
    let (height, most) = stages
        .iter()
        .map(|says| {
            let galley = ui
                .painter()
                .layout(says.text.clone(), font.clone(), ink, width);
            (galley.size().y, galley.rows.len())
        })
        .fold((0.0_f32, 1), |(h, r), (y, rows)| (h.max(y), r.max(rows)));
    let shown = control_center_cards::lines(ui, &says.text, font, ink, width, most);
    let rest = (height - shown.size().y).max(0.0);
    let text = ui.label(shown);
    drawn(ui, "card.text", text.rect);
    ui.add_space(rest);
    let size = Size::CONTROL;
    let keep = Press::Act(Act::Keep).words();
    let least = stages
        .iter()
        .map(|says| says.yes)
        .chain([keep, en("Try again")])
        .map(|words| size.width(ui, true, tr(words)))
        .fold(0.0, f32::max);
    // Two equal halves of the card, or one over the other where the longest word of any stage needs more.
    let half = (width - space::M) / 2.0;
    let stacked = least > half;
    ui.add_space(space::L);
    let high = if stacked {
        2.0 * size.height + space::M
    } else {
        size.height
    };
    let (area, _) = ui.allocate_exact_size(vec2(width, high), Sense::hover());
    let each = vec2(if stacked { width } else { half }, size.height);
    let top = Rect::from_min_size(area.min, each);
    let end = Rect::from_min_size(area.max - each, each);
    let (yes_at, no_at) = if stacked { (top, end) } else { (end, top) };
    drawn(ui, "card.yes", yes_at);
    drawn(ui, "card.no", no_at);
    let icon = says.working.then_some(Icon::Refresh);
    let face = Face::new(icon, tr(says.yes), Tone::Primary, size).working(says.working);
    let main = button_in(ui, yes_at, Id::unique("usb-card-yes"), face, !says.working);
    let face = Face::new(None, tr(keep), Tone::Quiet, size);
    let out = button_in(ui, no_at, Id::unique("usb-card-no"), face, true);
    let focus = match chosen {
        Some(Answer::Yes) if !says.working => Some(&main),
        Some(_) => Some(&out),
        // The button that had it does nothing for now.
        None => (says.working && main.has_focus()).then_some(&out),
    };
    if let Some(focus) = focus.filter(|button| !button.has_focus()) {
        focus.request_focus();
    }
    if main.clicked() && takes {
        answer = Some(Answer::Yes);
    } else if out.clicked() && takes {
        answer = Some(Answer::No);
    }
    answer
}

impl Launcher {
    /// What was said about a model, for a stream from `host`.
    fn usb_answers(&self, device: &Plugged, host: u64) -> Answers {
        let (settings, key) = (&self.settings, device.key());
        let once = self.usb.once(host);
        let mut said = table::answers(&key, &settings.usb_auto, once, &settings.usb_ignored);
        said.along &= settings.usb_auto_forwarding;
        said
    }

    /// Remembers what was said about a model on the page or in the card of `host`.
    fn usb_answer(&mut self, device: &Plugged, host: u64, yes: bool, commands: &mut Vec<Command>) {
        let automatic = self.settings.usb_auto_forwarding;
        let (along, keep) = (&mut self.settings.usb_auto, &mut self.settings.usb_ignored);
        let before = (along.clone(), keep.clone());
        let once = self.usb.once.entry(host).or_default();
        let (kind, key) = (device.known.kind, device.key());
        table::answer(kind, &key, yes, automatic, along, once, keep);
        if before != (along.clone(), keep.clone()) {
            commands.push(Command::SaveSettings);
        }
    }

    /// Where a device that is to come along stands: what has to be done first, or None when it will.
    fn usb_step(&self, device: &Plugged, pc: Option<UsbHostState>) -> Option<Stage> {
        match pc {
            Some(UsbHostState::NeedsSetup) => Some(Stage::SetUp),
            Some(UsbHostState::SettingUp) => Some(Stage::SettingUp),
            Some(UsbHostState::NeedsRestart) => Some(Stage::Restart),
            Some(UsbHostState::NeedsAdministrator) => Some(Stage::Administrator),
            _ if device.needs.is_some() => Some(Stage::Here),
            // macOS asks for its password once for a model, best while nobody plays.
            _ if cfg!(target_os = "macos") && device.asks.is_some() => Some(Stage::Working),
            _ => None,
        }
    }

    /// The page "USB devices" of a PC.
    pub(super) fn usb_page(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        id: u64,
        commands: &mut Vec<Command>,
    ) {
        let Some(host) = view.hosts.get(id) else {
            return;
        };
        let (pc, state) = (host.display_name().to_owned(), host.usb_state());
        let takes = table::takes(state);
        let plugged = self.usb.plugged.clone();
        let mut lines: Vec<Line> = state
            .and_then(|state| pc_line(&pc, state))
            .into_iter()
            .collect();
        let before = lines.len();
        let mut shown = Vec::new();
        for device in plugged.iter().flatten() {
            let answers = self.usb_answers(device, id);
            let Some(mut line) = line(device, answers, Stand::Here, None, false) else {
                continue;
            };
            if !self.settings.usb_auto_forwarding {
                line = line.never_along();
            }
            if !takes && line.act == Some(Press::Act(Act::Use)) {
                line.act = None;
            }
            if !takes && let Some(more) = &mut line.more {
                more.lend = false;
            }
            lines.push(line);
            shown.push(device.clone());
        }
        let (mut pressed, mut buttons) = (None, Vec::new());
        column(ui, design_tokens::LAYOUT_SETTINGS_MAX_WIDTH, |ui| {
            pressed = page_list(ui, &lines, &mut buttons);
            if shown.is_empty() {
                let words = match plugged {
                    None => tr("Looking for USB devices…"),
                    Some(_) => tr("No USB devices are plugged in here."),
                };
                ui.label(
                    RichText::new(words)
                        .font(regular(text::BODY))
                        .color(ON_SURFACE_VARIANT),
                );
            }
        });
        for (at, (button, key)) in buttons.iter().enumerate() {
            self.focus_item(button, key, at == 0);
        }
        let Some((index, press)) = pressed else {
            return;
        };
        if press == Press::SetUp {
            return self.ask(Dialog::ConfirmUsbSetup { host: id, name: pc });
        }
        let device = shown.swap_remove(index - before);
        match press {
            Press::Along(true) => {
                let (key, kept) = (device.key(), &mut self.settings.usb_ignored);
                kept.retain(|k| *k != key);
                self.usb.once.entry(id).or_default().retain(|k| *k != key);
                self.settings.usb_auto.push(key);
                commands.push(Command::SaveSettings);
            }
            Press::Act(Act::Use) => match self.usb_step(&device, state) {
                Some(stage) => self.usb_open(device, id, pc, stage, commands),
                None => self.usb_answer(&device, id, true, commands),
            },
            _ => self.usb_answer(&device, id, false, commands),
        }
    }

    fn usb_open(
        &mut self,
        device: Plugged,
        host: u64,
        pc: String,
        stage: Stage,
        commands: &mut Vec<Command>,
    ) {
        if stage == Stage::Working {
            commands.push(Command::PrepareUsb {
                at: device.at.clone(),
            });
        }
        self.ask(Dialog::UsbQuestion(Question {
            device,
            host,
            pc,
            stage,
            once: !self.settings.usb_auto_forwarding,
        }));
    }

    /// The PC a question would be about: the page's, else the one played last, else the first that takes
    /// USB devices.
    fn usb_host<'a>(&self, hosts: &'a crate::hosts::Hosts) -> Option<&'a Host> {
        let page = match self.screen {
            Screen::Apps(id)
            | Screen::HostDetails(id)
            | Screen::UsbDevices(id)
            | Screen::Game { host: id, .. } => Some(id),
            _ => self.hero.as_ref().map(|hero| hero.host),
        };
        let takes = |host: &&Host| table::takes(host.usb_state());
        page.and_then(|id| hosts.get(id))
            .filter(takes)
            .or_else(|| hosts.list.iter().find(takes))
    }

    /// Whether anybody would be asked about a device plugged in now.
    pub fn usb_may_ask(&self, hosts: &crate::hosts::Hosts) -> bool {
        crate::device::HAS_USB_DEVICES
            && !self.tv
            && self.settings.usb_ask
            && self.usb_host(hosts).is_some()
    }

    /// Whether a model comes along by itself with a stream from a PC that takes it.
    pub fn usb_comes_along(&self, hosts: &crate::hosts::Hosts) -> bool {
        crate::device::HAS_USB_DEVICES
            && !self.tv
            && (self.usb.once.values().any(|once| !once.is_empty())
                || self.settings.usb_auto_forwarding && !self.settings.usb_auto.is_empty())
            && self.usb_host(hosts).is_some()
    }

    /// Whether the list of what is plugged in is on the screen.
    pub fn usb_shown(&self) -> bool {
        matches!(self.screen, Screen::UsbDevices(_))
            || matches!(self.dialog, Dialog::UsbQuestion(_))
    }

    /// Asks about the first plugged-in device that is due (`ready`), unless something else is open.
    /// Answers the port it asked about.
    pub fn usb_ask(
        &mut self,
        hosts: &crate::hosts::Hosts,
        ready: impl Fn(&str) -> bool,
    ) -> Option<String> {
        if !matches!(self.dialog, Dialog::None)
            || !self.queued.is_empty()
            || !self.usb_may_ask(hosts)
        {
            return None;
        }
        let (host, pc) = self
            .usb_host(hosts)
            .map(|host| (host.id, host.display_name().to_owned()))?;
        let device = self.usb.plugged.iter().flatten().find(|device| {
            let said = self.usb_answers(device, host);
            table::asks(device.known.way, said, true, true) && ready(&device.at)
        })?;
        let (device, at) = (device.clone(), device.at.clone());
        self.ask(Dialog::UsbQuestion(Question {
            device,
            host,
            pc,
            stage: Stage::Ask,
            once: !self.settings.usb_auto_forwarding,
        }));
        Some(at)
    }

    /// What macOS said about the device the card waits for.
    pub fn usb_prepared(&mut self, at: &str, result: Result<(), String>) {
        if let Dialog::UsbQuestion(question) = &mut self.dialog
            && question.device.at == at
            && question.stage == Stage::Working
        {
            match result {
                Ok(()) => question.device.asks = None,
                Err(why) => question.stage = Stage::Failed(why),
            }
        }
    }

    /// The question as the launcher's dialog. Answers whether it is done.
    pub(super) fn usb_question(
        &mut self,
        ctx: &egui::Context,
        question: &mut Question,
        view: &View<'_>,
        focus_first: bool,
        commands: &mut Vec<Command>,
    ) -> bool {
        // Unplugged: there is nothing left to answer. What it needs here may be done meanwhile.
        let Some(now) = self.usb.plugged.iter().flatten().find(|device| {
            device.at == question.device.at && device.key() == question.device.key()
        }) else {
            return true;
        };
        question.device.needs.clone_from(&now.needs);
        let state = view.hosts.get(question.host).and_then(Host::usb_state);
        let answer = question_card(ctx, question, focus_first.then_some(Answer::Yes));
        let go_on = match (&question.stage, answer) {
            (_, Some(Answer::No)) => {
                self.usb_answer(&question.device, question.host, false, commands);
                return true;
            }
            (Stage::SetUp, Some(Answer::Yes)) => {
                commands.push(Command::SetUpUsb {
                    host: question.host,
                });
                question.stage = Stage::SettingUp;
                false
            }
            (_, Some(Answer::Yes)) => {
                if question.stage == Stage::Here {
                    commands.push(Command::LookAtUsb);
                }
                true
            }
            // What it waited for is done.
            (Stage::SettingUp, None) => !matches!(
                state,
                None | Some(UsbHostState::NeedsSetup | UsbHostState::SettingUp)
            ),
            (Stage::Here, None) => question.device.needs.is_none(),
            (Stage::Working, None) => question.device.asks.is_none(),
            _ => false,
        };
        if !go_on {
            return false;
        }
        match self.usb_step(&question.device, state) {
            Some(stage) => {
                if stage == Stage::Working && question.stage != stage {
                    let at = question.device.at.clone();
                    commands.push(Command::PrepareUsb { at });
                }
                question.stage = stage;
                false
            }
            // Nothing is missing any more: from here on the yes counts.
            None => {
                self.usb_answer(&question.device, question.host, true, commands);
                let said = self.usb_answers(&question.device, question.host);
                self.toast(question.comes(said.along));
                true
            }
        }
    }
}

/// What the demo has plugged in: one of each way, described as the systems do.
#[cfg(any(test, feature = "demo-library"))]
pub fn demo_plugged() -> Vec<Plugged> {
    const PAD: (u8, u8, u8) = (3, 0, 0);
    let device = |at: &str, (vid, pid), name: &str, interface| {
        let facts = table::Facts {
            vid,
            pid,
            name: name.to_owned(),
            interfaces: vec![interface],
            gamepad: vid == 0x045e,
            ..table::Facts::default()
        };
        let known = table::device(&facts);
        Plugged {
            at: at.to_owned(),
            vid,
            pid,
            known,
            needs: None,
            asks: None,
        }
    };
    let mut all = vec![
        device(
            "1-1",
            (0x046d, 0xc24f),
            "G29 Driving Force Racing Wheel",
            PAD,
        ),
        device("1-2", (0x0781, 0x5581), "SanDisk Ultra", (8, 6, 80)),
        device("1-3", (0x044f, 0xb10a), "T.16000M", PAD),
        device("1-4", (0x046d, 0x082d), "Logitech C920", (14, 1, 0)),
        device(
            "1-5",
            (0x045e, 0x0b12),
            "Xbox Wireless Controller",
            (255, 71, 208),
        ),
    ];
    all[0].asks = Some(tr("Linux asks for your password each time.").into());
    all
}

/// The demo's devices as the Control Center lists them, a wheel and a drive on the PC.
#[cfg(any(test, feature = "demo-library"))]
pub fn demo_playing() -> Vec<Line> {
    let busy = tr("Another driver or program holds the device.");
    let row = |device: &Plugged| {
        let (stand, why) = match device.at.as_str() {
            "1-1" | "1-2" => (Stand::OnPc, None),
            "1-4" => (Stand::Failed, Some(busy)),
            _ => (Stand::Here, None),
        };
        line(device, Answers::default(), stand, why, true)
    };
    demo_plugged().iter().filter_map(row).collect()
}
