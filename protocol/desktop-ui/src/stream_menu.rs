//! The Control Center's cards and shortcut pages: offers sorted into modules by
//! `nightjar_policy::control_center` (the dock Android draws too), the Shortcuts page with the
//! built-in chords and the user's own, and the editor that saves a shortcut from the stream with
//! nothing but a controller.

pub mod favorites;

use crate::platform_hooks::MenuNavButton;
use crate::ui::control_center::{Ask, Item, Row};
use crate::ui::control_center_cards as cards;
use egui::{Response, RichText, Ui, vec2};
use nightjar_policy::control_center::{Dock, Gates, Module};
use nightjar_policy::http::HostPlatform;
use nightjar_policy::launch::Leaving;
use nightjar_policy::shortcuts::{self as format, Shortcut, Shortcuts};
use nightjar_policy::stream_menu::{self as model, Cell, Hotkey, Offer};

use crate::glyphs::Icon;
use crate::menu_style;
use crate::session_page::HostExit;
use crate::strings::{en, tr};
use crate::theme::{ERROR, ON_SURFACE, regular, semibold, space, text};
use crate::ui::{Face, Size, Tone, button_in};

fn pad_style_id() -> egui::Id {
    egui::Id::unique("stream-menu-pad-style")
}

/// Names the tiles' buttons as the controllers in hand carry them (a DualSense's △ □ L1 R1),
/// and none with no controller, since a remote or a keyboard can't press them. Until it is set
/// they read as an Xbox controller's.
pub fn set_pad_style(ctx: &egui::Context, style: Option<crate::glyphs::Style>) {
    ctx.data_mut(|d| d.insert_temp(pad_style_id(), style));
}

/// `key` as the controller in hand labels it, or None with no controller.
fn hotkey_cap(ctx: &egui::Context, key: Hotkey) -> Option<&'static str> {
    use nightjar_policy::input_glyphs::Face;
    let style = ctx
        .data(|d| d.get_temp(pad_style_id()))
        .unwrap_or(Some(crate::glyphs::Style::Xbox))?;
    Some(match key {
        Hotkey::Y => style.face(Face::North),
        Hotkey::X => style.face(Face::West),
        Hotkey::Lb => style.left_shoulder(),
        Hotkey::Rb => style.right_shoulder(),
    })
}

/// The page the stream menu shows; Escape or B goes from any other back to the grid.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Grid,
    Shortcuts,
    Commands,
    /// Couch Party Audio routing & spatial mix page.
    PartyAudio,
    /// Performance overlay, stutter diagnosis, and diagnostics export page.
    Overlay,
    /// The USB devices plugged in here (`ui::usb_devices::panel_list`).
    UsbDevices,
    Editor(Draft),
    /// Asks before a way out that ends the PC's session or game.
    Confirm(HostExit),
    /// Asks before Disconnect run from a controller button, so a stray press never ends the stream.
    ConfirmDisconnect,
    /// Asks before the way to Nightjar's settings, which leaves the stream.
    ConfirmSettings,
    /// Asks before triggering an in-app host update from the Control Center (ends stream & restarts host).
    ConfirmUpdateHost {
        version: String,
    },
}

impl Page {
    pub fn title(&self) -> &'static str {
        match self {
            Page::Grid => tr("Control Center"),
            Page::Shortcuts => tr("Shortcuts"),
            Page::Commands => tr("PC commands"),
            Page::PartyAudio => tr("Party audio"),
            Page::Overlay => tr("Overlay & diagnostics"),
            Page::UsbDevices => tr("USB devices"),
            Page::Editor(draft) if draft.id.is_some() => tr("Edit shortcut"),
            Page::Editor(_) => tr("New shortcut"),
            Page::Confirm(exit) => tr(exit.label()),
            Page::ConfirmDisconnect => tr("Leave"),
            Page::ConfirmSettings => tr("Settings"),
            Page::ConfirmUpdateHost { .. } => tr("Update host"),
        }
    }
}

/// What this stream offers now, as the menu's tiles need it.
#[derive(Clone, Debug, Default)]
pub struct Available {
    /// An on-screen keyboard types into the PC (the TV's or iOS native keyboard).
    pub keyboard: bool,
    /// Translucent On-Screen PC Keyboard overlay (Esc/F1–F12/Ctrl/Alt/Win/Arrows/QWERTY).
    pub pc_keyboard: bool,
    /// Whether the system keys go to the PC now; None where there are none to keep here.
    pub system_keys: Option<bool>,
    /// Cycle mobile touch input mode (`Trackpad` / `Touchpad` / `Direct` / `LocalCursor` / `MultiTouch` / `Off`).
    pub touch_mode: bool,
    /// Touch pinch-zoom state (`Some(zoomed)` when active/zoomed and resettable).
    pub zoom: Option<bool>,
    /// The magnifier, and whether it is open.
    pub magnifier: Option<bool>,
    /// Virtual on-screen touch gamepad toggle (`Some(visible)` on touch devices).
    pub onscreen_controls: Option<bool>,
    pub controls_below: bool,
    /// Interactive in-stream On-Screen Controls Layout Editor trigger.
    pub controls_layout: bool,
    /// 180° screen rotation toggle (`Some(flipped)` on touch devices).
    pub flip_screen: Option<bool>,
    /// iPhone and iPad with a monitor connected: whether the picture is on it.
    pub video_output: Option<bool>,
    /// iPhone and iPad: the Home Screen can be shown.
    pub home_screen: bool,
    /// Live Audio-to-Haptics toggle (`Some(enabled)` on touch devices).
    pub audio_haptics: Option<bool>,
    /// The controller mouse, and whether it is on.
    pub mouse: Option<bool>,
    /// Apple TV with a Siri Remote: whether its clickpad moves the PC's mouse.
    pub remote_pointer: Option<bool>,
    pub overlay: bool,
    /// Key chords reach the PC (not a remote monitor).
    pub shortcuts: bool,
    /// The microphone, and whether it is live.
    pub microphone: Option<bool>,
    /// Bitrate, frame rate, stream size or the stutter report.
    pub quality: bool,
    pub clipboard: bool,
    pub image_clipboard: bool,
    pub commands: bool,
    pub session: bool,
    pub host_audio: bool,
    pub controller_audio: bool,
    pub usb: bool,
    /// Settings' Controller section can open once the stream is left: false where Nightjar closes
    /// when the stream ends (a command-line start that quits on exit, an autostream run).
    pub controller_settings: bool,
    /// The PC can generate frames for the game this device plays (`session.frame_generation`).
    pub frame_generation: bool,
    /// This device manages the guests of its game (`session.guests`).
    pub guests: bool,
    /// Split screen's row: its sides, who plays where and the bitrate share
    /// (`ui::split_screen::show_section`).
    pub split_screen: bool,
    /// Quick Suspend, as the host offers it: Some(false) offers Suspend game, Some(true) Resume
    /// game while the game is paused on the PC.
    pub suspend: Option<bool>,
    /// Instant Replay, on a stream whose host offers Stream DVR: whether a recording runs. Its
    /// cards (Save clip, Start / Stop recording) are Control Center extras on Clips.
    pub dvr: Option<bool>,
    /// Couch Party Audio, on a stream whose host offers `Feature::PartyAudio`.
    pub party_audio: bool,
    /// Session-only 3D LUT A/B toggle, offered ONLY when a LUT-capable presenter has an eligible
    /// LUT loaded for the active display.
    pub color_lut: Option<bool>,
    /// The ways out that end the PC's session or game, beside Disconnect: End session (a More row)
    /// and Close or Quit game as the Session and graphics page offers them, Quit game on a PC
    /// without it.
    pub exits: Vec<HostExit>,
}

/// The tiles for what is offered; app/overlay.rs draws More's rows for these same IDs.
pub fn offers(a: &Available) -> Vec<Offer> {
    let mut offers = Vec::new();
    if a.keyboard {
        offers.push(Offer::action("keyboard"));
    }
    if a.pc_keyboard {
        offers.push(Offer::action("pc_keyboard"));
    }
    if let Some(to_pc) = a.system_keys {
        offers.push(Offer::switch("system_keys", to_pc));
    }
    if a.home_screen {
        offers.push(Offer::action("home_screen"));
    }
    if a.touch_mode {
        offers.push(Offer::action("touch_mode"));
    }
    if let Some(zoomed) = a.zoom {
        offers.push(Offer::switch("zoom", zoomed));
    }
    if let Some(open) = a.magnifier {
        offers.push(Offer::switch("magnifier", open));
    }
    if let Some(on) = a.onscreen_controls {
        offers.push(Offer::switch("onscreen_controls", on));
        if on {
            offers.push(Offer::switch("controls_below", a.controls_below));
        }
    }
    if a.controls_layout {
        offers.push(Offer::action("controls_layout"));
    }
    if let Some(flipped) = a.flip_screen {
        offers.push(Offer::switch("flip_screen", flipped));
    }
    if let Some(on) = a.video_output {
        offers.push(Offer::switch("video_output", on));
    }
    if let Some(haptics) = a.audio_haptics {
        offers.push(Offer::switch("audio_haptics", haptics));
    }
    if let Some(on) = a.mouse {
        offers.push(Offer::switch("controller_mouse", on));
    }
    if let Some(on) = a.remote_pointer {
        offers.push(Offer::switch("remote_pointer", on));
    }
    offers.push(Offer::switch("overlay", a.overlay));
    if a.shortcuts {
        offers.push(Offer::action("shortcuts"));
    }
    if let Some(live) = a.microphone {
        offers.push(Offer::switch("microphone", live));
    }
    if a.quality {
        offers.push(Offer::action("bitrate"));
    }
    if a.clipboard || a.image_clipboard {
        offers.push(Offer::action("clipboard_send"));
        offers.push(Offer::action("clipboard_receive"));
    }
    if a.commands {
        offers.push(Offer::action("server_commands"));
    }
    if a.session {
        offers.push(Offer::action("native_page"));
    }
    if let Some(paused) = a.suspend {
        offers.push(Offer::action(if paused {
            "resume_game"
        } else {
            "suspend_game"
        }));
    }
    // One level down: the picture's settings, the rest of the clipboard and the session's extras.
    offers.push(Offer::action("picture"));
    if let Some(on) = a.color_lut {
        offers.push(Offer::switch("color_lut", on));
    }
    if a.frame_generation {
        offers.push(Offer::action("frame_generation"));
    }
    if a.host_audio {
        // The PC's night mode and headphone surround draw as one group.
        offers.push(Offer::action("night_mode"));
    }
    if a.controller_audio {
        offers.push(Offer::action("controller_audio"));
    }
    if a.usb {
        offers.push(Offer::action("usb_devices"));
    }
    // Settings' Controller section, the controller editor; opening it leaves the stream.
    if a.controller_settings {
        offers.push(Offer::action("controller_settings"));
    }
    if a.guests {
        offers.push(Offer::action("guests"));
    }
    if a.split_screen {
        offers.push(Offer::action("split_screen"));
    }
    offers.push(Offer::action("overlay_page"));
    offers.push(Offer::action("help"));
    offers.push(Offer::action("reconnect"));
    offers.push(Offer::action("disconnect"));
    offers.extend(a.exits.iter().map(|exit| Offer::action(exit_id(*exit))));
    offers
}

/// The model's ID for a way out: Quit game's in the footer, End session's under More.
pub fn exit_id(exit: HostExit) -> &'static str {
    match exit {
        HostExit::End => "end_host_session",
        HostExit::CloseGame => "close_game",
        HostExit::QuitApp => "quit_game",
    }
}

/// What was chosen under the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leave {
    /// Return to stream.
    Close,
    Disconnect,
    /// Asked first ([`Page::Confirm`]).
    Exit(HostExit),
}

/// A footer ID as the desktop runs it; None for one it does not offer.
fn leave(id: &str) -> Option<Leave> {
    match id {
        model::CLOSE => Some(Leave::Close),
        "disconnect" => Some(Leave::Disconnect),
        _ => [HostExit::End, HostExit::CloseGame, HostExit::QuitApp]
            .into_iter()
            .find(|exit| exit_id(*exit) == id)
            .map(Leave::Exit),
    }
}

/// What the desktop's stream menu can give a controller button, for its setting: the ids and how
/// they read. A desktop has no OS touch controls, so those are left out; the built-in PC keyboard
/// is offered on every desktop stream.
pub const ASSIGNABLE: [(&str, &str); 14] = [
    ("pc_keyboard", en("PC keyboard")),
    ("controller_mouse", en("Mouse")),
    ("overlay", en("Overlay")),
    ("shortcuts", en("Shortcuts")),
    ("microphone", en("Microphone")),
    ("bitrate", en("Quality")),
    ("magnifier", en("Magnifier")),
    ("clipboard_send", en("Send clipboard")),
    ("clipboard_receive", en("Get clipboard")),
    ("server_commands", en("PC commands")),
    ("overlay_page", en("Diagnostics")),
    ("native_page", en("Session and graphics")),
    ("disconnect", en("Leave")),
    ("quit_game", en("Quit game")),
];

/// A grid tile's label.
pub fn label(id: &str) -> &'static str {
    match id {
        "keyboard" => tr("Keyboard"),
        "pc_keyboard" => tr("PC keyboard"),
        "system_keys" => tr("System keys"),
        "touch_mode" => tr("Touch mode"),
        "zoom" => tr("Zoom"),
        "magnifier" => tr("Magnifier"),
        "onscreen_controls" => tr("On-screen controls"),
        "controls_below" => tr("Controls below the picture"),
        "controls_layout" => tr("Controls layout"),
        "flip_screen" => tr("Flip screen"),
        "video_output" => tr("Video output"),
        "audio_haptics" => tr("Audio-to-haptics"),
        "controller_mouse" => tr("Mouse"),
        "overlay" => tr("Overlay"),
        "shortcuts" => tr("Shortcuts"),
        "microphone" => tr("Microphone"),
        "bitrate" => tr("Quality"),
        "clipboard_send" => tr("Send clipboard"),
        "clipboard_receive" => tr("Get clipboard"),
        "server_commands" => tr("PC commands"),
        "overlay_page" => tr("Diagnostics"),
        "native_page" => tr("Session and graphics"),
        "suspend_game" => tr("Pause"),
        "resume_game" => tr("Resume game"),
        "reconnect" => tr("Reconnect"),
        "save_clip" => tr("Save clip"),
        "record" => tr("Start recording"),
        "party_mix" => tr("Party audio"),
        other => unreachable!("grid tile {other} without a label"),
    }
}

pub fn icon(id: &str) -> Icon {
    match id {
        "keyboard" | "pc_keyboard" | "system_keys" => Icon::Keyboard,
        "touch_mode" => Icon::Touch,
        "controller_mouse" => Icon::Mouse,
        "zoom" | "flip_screen" | "video_output" => Icon::Screen,
        "magnifier" => Icon::Magnifier,
        "onscreen_controls" | "controls_below" | "controls_layout" => Icon::Controller,
        "audio_haptics" => Icon::Pulse,
        "overlay" => Icon::Overlay,
        "shortcuts" => Icon::Shortcut,
        "microphone" => Icon::Microphone,
        "bitrate" => Icon::Gauge,
        "reconnect" => Icon::Reconnect,
        "clipboard_send" => Icon::ClipboardUp,
        "clipboard_receive" => Icon::ClipboardDown,
        "server_commands" => Icon::Terminal,
        "native_page" => Icon::Sliders,
        "suspend_game" => Icon::Pause,
        "resume_game" => Icon::Play,
        "save_clip" => Icon::Download,
        "record" => Icon::Record,
        "party_mix" => Icon::Speaker,
        "disconnect" | "quit_game" => Icon::Leave,
        "overlay_page" => Icon::Pulse,
        _ => Icon::More,
    }
}

/// A built-in chord's name.
pub fn built_in_label(id: &str) -> &'static str {
    match id {
        "task_manager" => tr("Task Manager"),
        "switch_window" => tr("Switch window"),
        "close_window" => tr("Close window"),
        "start_menu" => tr("Start menu"),
        "show_desktop" => tr("Show desktop"),
        "game_bar" => tr("Game Bar"),
        "record_that" => tr("Record that"),
        "security_screen" => tr("Security screen"),
        other => unreachable!("built-in {other} without a label"),
    }
}

/// The button that runs a tile while the grid shows, by its place on the controller: Y on top,
/// X on the left, and the shoulders.
pub fn hotkey(button: MenuNavButton) -> Option<Hotkey> {
    match button {
        MenuNavButton::North => Some(Hotkey::Y),
        MenuNavButton::West => Some(Hotkey::X),
        MenuNavButton::LeftShoulder => Some(Hotkey::Lb),
        MenuNavButton::RightShoulder => Some(Hotkey::Rb),
        _ => None,
    }
}

/// The grid's button for `button`, when the grid gives it a tile or a way out (`offered`, the
/// dock's buttons): a button whose tile is not offered is not taken.
pub fn offered_hotkey(button: MenuNavButton, offered: &[Hotkey]) -> Option<Hotkey> {
    hotkey(button).filter(|key| offered.contains(key))
}

/// What was chosen on the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chosen {
    Tile(&'static str),
    Shortcut(usize),
    Add,
}

/// What a tile of the dock gives when it is chosen.
pub fn chosen(cell: &Cell) -> Chosen {
    match cell {
        Cell::Tile { id, .. } => Chosen::Tile(id),
        Cell::Shortcut(index) => Chosen::Shortcut(*index),
        Cell::Add => Chosen::Add,
    }
}

/// The Control Center for what is offered: tiles sorted into modules by
/// `nightjar_policy::control_center` (the dock Android draws too), with the extras `gates` allow.
pub fn dock(a: &Available, saved: usize, buttons: &model::Buttons, gates: &Gates) -> Dock {
    let mut offers = offers(a);
    if let Some(recording) = a.dvr {
        offers.push(Offer::action("save_clip"));
        offers.push(Offer::switch("record", recording));
    }
    if a.party_audio {
        offers.push(Offer::action("party_mix"));
    }
    nightjar_policy::control_center::dock(&offers, a.shortcuts.then_some(saved), buttons, gates)
        .expect("the desktop offers only tiles the model knows")
}

/// The way out in the Control Center's footer a controller button runs, when the user gave it one.
pub fn dock_button_leave(dock: &Dock, key: Hotkey) -> Option<Leave> {
    leave(dock.buttons.get(&key)?)
}

/// The tile the Control Center draws as its slider: the bitrate's track across the page. The app
/// draws it (it owns the stream), so [`tab_cards`] leaves it out.
pub const SLIDER: &str = "bitrate";

/// What opens a page one level down: a row under the tiles, not a tile that acts at once.
const LEADS: [&str; 5] = [
    "shortcuts",
    "party_mix",
    "server_commands",
    "native_page",
    "overlay_page",
];

/// A tile the app adds to a module's own, for what only it can do (a screenshot, the PC's curtain).
/// Choosing it gives [`Chosen::Tile`] with its `id`.
#[derive(Clone, Copy, Debug)]
pub struct AppTile<'a> {
    pub id: &'static str,
    pub icon: Icon,
    pub label: &'a str,
    pub state: Option<&'a str>,
    /// Some for a switch, and how it stands.
    pub on: Option<bool>,
    pub enabled: bool,
}

/// The tile of a row in the dock that does something at once, for the app to draw among the module's
/// tiles; None for a row that opens more or sets something, which stays a row.
pub fn row_tile(id: &str) -> Option<AppTile<'static>> {
    let (id, icon, label) = match id {
        "reconnect" => ("reconnect", Icon::Reconnect, tr("Reconnect")),
        "home_screen" => ("home_screen", Icon::Apps, tr("Home Screen")),
        "end_host_session" => ("end_host_session", Icon::Power, tr(HostExit::End.label())),
        _ => return None,
    };
    Some(AppTile {
        id,
        icon,
        label,
        state: None,
        on: None,
        enabled: true,
    })
}

/// The Siri Remote's switch: a row in the model, drawn among its module's tiles.
pub fn remote_pointer_tile(on: bool) -> AppTile<'static> {
    AppTile {
        id: "remote_pointer",
        icon: Icon::Mouse,
        label: tr("Remote as mouse"),
        state: Some(if on { tr("On") } else { tr("Off") }),
        on: Some(on),
        enabled: true,
    }
}

/// A card's own id, so the focus finds it again the next time the Control Center opens.
pub fn card_id(id: &str) -> egui::Id {
    egui::Id::unique(("control-center-card", id))
}

/// The chosen module's tiles two to a row, then the rows that lead one level down.
pub fn tab_cards(
    ui: &mut Ui,
    dock: &Dock,
    module: Module,
    saved: &Shortcuts,
    hotkey: Option<Hotkey>,
    focus_first: bool,
) -> Option<Chosen> {
    tab_cards_for_platform(
        ui,
        dock,
        module,
        saved,
        hotkey,
        focus_first,
        HostPlatform::Windows,
        &[],
    )
}

/// [`tab_cards`] with shortcuts named after the PC's own keys, and the app's tiles after the module's.
#[allow(clippy::too_many_arguments)]
pub fn tab_cards_for_platform(
    ui: &mut Ui,
    dock: &Dock,
    module: Module,
    saved: &Shortcuts,
    hotkey: Option<Hotkey>,
    focus_first: bool,
    platform: HostPlatform,
    app: &[AppTile<'_>],
) -> Option<Chosen> {
    let pressed = hotkey
        .and_then(|key| dock.hotkey(key))
        .and_then(|(module, index)| {
            dock.page(module)
                .and_then(|page| page.cards.get(index))
                .map(chosen)
        });
    let (leads, tiles): (Vec<&Cell>, Vec<&Cell>) = dock
        .page(module)
        .into_iter()
        .flat_map(|page| page.cards.iter())
        .filter(|cell| !matches!(cell, Cell::Tile { id, .. } if *id == SLIDER))
        .partition(|cell| matches!(cell, Cell::Tile { id, .. } if LEADS.contains(id)));
    let mut picked = None;
    let mut take = |index: usize, response: Response, choice: Chosen| {
        if focus_first && index == 0 {
            response.request_focus();
            response.ctx.request_repaint();
        }
        if response.clicked() {
            picked = Some(choice);
        }
    };
    let count = tiles.len() + app.len();
    cards::grid(ui, count, |ui, index, width| {
        if let Some(cell) = tiles.get(index) {
            let response = tile(ui, cell, saved, width, platform);
            take(index, response, chosen(cell));
        } else if let Some(own) = app.get(index - tiles.len()) {
            let card = cards::Card {
                icon: Some(own.icon),
                label: own.label,
                state: own.state,
                on: own.on,
                cap: None,
            };
            let response = ui
                .add_enabled_ui(own.enabled, |ui| {
                    cards::card(ui, card_id(own.id), width, &card)
                })
                .inner;
            take(index, response, Chosen::Tile(own.id));
        }
    });
    for (row, cell) in leads.into_iter().enumerate() {
        let Cell::Tile { id, hotkey, .. } = cell else {
            continue;
        };
        let cap = hotkey.and_then(|key| hotkey_cap(ui.ctx(), key));
        let text = if *id == "overlay_page" {
            tr("Overlay & diagnostics")
        } else {
            label(id)
        };
        let response = menu_style::lead(ui, card_id(id), text, cap, None);
        take(count + row, response, chosen(cell));
    }
    pressed.or(picked)
}

/// One of the module's own tiles.
fn tile(
    ui: &mut Ui,
    cell: &Cell,
    saved: &Shortcuts,
    width: f32,
    platform: HostPlatform,
) -> Response {
    match cell {
        Cell::Tile { id, on, hotkey } => {
            let (label, state) = card_text(id, *on);
            let glyph = if *id == "record" && *on == Some(true) {
                Icon::Stop
            } else {
                icon(id)
            };
            let card = cards::Card {
                icon: Some(glyph),
                label,
                state,
                on: *on,
                cap: hotkey.and_then(|key| hotkey_cap(ui.ctx(), key)),
            };
            cards::card(ui, card_id(id), width, &card)
        }
        Cell::Shortcut(n) => {
            let shortcut = &saved.data[*n];
            let keys = if shortcut.steps.is_empty() {
                keys_under_for_platform(&shortcut.name, &shortcut.keys, platform)
            } else {
                Some(shortcut.summary())
            };
            let id = egui::Id::unique(("control-center-shortcut", *n));
            shortcut_tile(ui, id, width, &shortcut.name, keys.as_deref())
        }
        Cell::Add => add_tile(ui, egui::Id::unique("control-center-add"), width),
    }
}

/// A chord to send: its name and its keys, no icon, so both keep their room.
fn shortcut_tile(
    ui: &mut Ui,
    id: egui::Id,
    width: f32,
    name: &str,
    keys: Option<&str>,
) -> Response {
    let card = cards::Card {
        icon: None,
        label: name,
        state: keys,
        on: None,
        cap: None,
    };
    let response = cards::card(ui, id, width, &card);
    if let Some(keys) = keys {
        let (enabled, said) = (ui.is_enabled(), format!("{name}, {keys}"));
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, &said));
    }
    response
}

fn add_tile(ui: &mut Ui, id: egui::Id, width: f32) -> Response {
    let card = cards::Card {
        icon: Some(Icon::Plus),
        label: tr("Add shortcut"),
        state: None,
        on: None,
        cap: None,
    };
    cards::card(ui, id, width, &card)
}

/// A card's label and the state under it. Recording says what pressing it does, lit while it runs.
pub fn card_text(id: &str, on: Option<bool>) -> (&'static str, Option<&'static str>) {
    match (id, on) {
        ("record", Some(true)) => (tr("Stop recording"), None),
        ("record", _) => (tr("Start recording"), None),
        _ => (
            label(id),
            on.map(|on| if on { tr("On") } else { tr("Off") }),
        ),
    }
}

/// How the row's tiles stand that only the app knows.
#[derive(Clone, Debug, Default)]
pub struct Now {
    /// This device plays the stream's sound: whether it is muted, and what stands under the tile.
    pub sound: Option<(bool, String)>,
    /// A picture of the stream can be taken and kept.
    pub screenshot: bool,
    /// What stands under Picture: the bitrate.
    pub picture: Option<String>,
}

/// The tile that turns the stream's sound off and on.
pub const MUTE_AUDIO: &str = "mute_audio";
pub const SCREENSHOT: &str = "screenshot";
/// The row's tiles that lead on.
pub const PICTURE: &str = "picture";
pub const MORE: &str = "more";

/// The Control Center's row for what `dock` offers: at the left of Return to stream what is switched while
/// playing, at its right the picture, the clipboard, More and the ways out. `back` returns to the stream too.
/// When the launch already requests a quit, Leave does it, and there is one way out. The PC's desktop
/// has no game to quit, so Leave is its one way out too.
pub fn row<'a>(
    ctx: &egui::Context,
    dock: &Dock,
    now: &'a Now,
    leaving: Leaving,
    back: Option<&'a str>,
    saved: &str,
) -> Row<'a> {
    let prefs = nightjar_policy::control_center::favorites::Favorites::parse(saved);
    let offered = |id: &str| {
        dock.pages
            .iter()
            .flat_map(|page| &page.cards)
            .find_map(|cell| match cell {
                Cell::Tile { id: tile, on, .. } if *tile == id => Some((*tile, *on)),
                _ => None,
            })
    };
    // The button the user gave it, if there is one.
    let cap = |id: &str| {
        let mut buttons = dock.buttons.iter();
        let (key, _) = buttons.find(|(_, tile)| **tile == id)?;
        hotkey_cap(ctx, *key)
    };
    let tile = |id: &str, yields: u8| {
        let (id, on) = offered(id)?;
        let (label, state) = card_text(id, on);
        Some(Item {
            state: state.map(Into::into),
            on,
            cap: cap(id),
            yields,
            ..Item::new(id, icon(id), label)
        })
    };
    let keyboard = tile("keyboard", 4).or_else(|| tile("pc_keyboard", 4));
    let screenshot = now.screenshot.then(|| Item {
        yields: 3,
        ..Item::new(SCREENSHOT, Icon::Camera, tr("Screenshot"))
    });
    let sound = now.sound.as_ref().map(|(muted, state)| Item {
        state: Some(state.as_str().into()),
        ..Item::new(
            MUTE_AUDIO,
            if *muted { Icon::Muted } else { Icon::Speaker },
            tr("Sound"),
        )
    });
    let defaults = [
        keyboard,
        screenshot,
        tile("overlay", 2),
        tile("microphone", 1),
        sound,
    ];
    let picture = Item {
        state: now.picture.as_deref().map(Into::into),
        cap: cap(SLIDER),
        ..Item::new(PICTURE, Icon::Picture, tr("Picture"))
    };
    let more = Item::new(MORE, Icon::More, tr("More"));
    let (left, mut right) = if prefs.automatic {
        let mut right = vec![picture];
        right.extend(tile("clipboard_send", 5));
        (defaults.into_iter().flatten().collect(), right)
    } else {
        let mut pins: Vec<_> = prefs
            .pins
            .iter()
            .filter_map(|&id| {
                if id == PICTURE {
                    return Some(picture.clone());
                }
                if let Some(item) = defaults.iter().flatten().find(|item| item.id == id) {
                    return Some(item.clone());
                }
                if let Some(item) = tile(id, 1) {
                    return Some(item);
                }
                let id = *dock
                    .pages
                    .iter()
                    .flat_map(|p| &p.rows)
                    .find(|each| **each == id)?;
                let glyph = match id {
                    "privacy_curtain" | "monitor_switch" | "color_lut" => Icon::Screen,
                    "stream_volume" | "night_mode" | "controller_audio" => Icon::Speaker,
                    "controller_settings" => Icon::Controller,
                    _ => row_tile(id).map_or(Icon::Sliders, |t| t.icon),
                };
                Some(Item::new(id, glyph, favorites::name(id)?))
            })
            .collect();
        for (i, item) in pins.iter_mut().enumerate() {
            item.yields = (i + 1) as u8;
        }
        let right = pins.split_off(
            (pins.len() + 1 + dock.footer.len().saturating_sub(1))
                .div_ceil(2)
                .min(pins.len()),
        );
        (pins, right)
    };
    right.push(more);
    right.extend(
        dock.footer
            .iter()
            .filter_map(|id| way_out(id, leaving))
            .map(|item| {
                // The button the user gave it stands for the keyboard's chord, as on a card.
                let cap = cap(item.id);
                let keys = item.keys.clone().filter(|_| cap.is_none());
                Item { cap, keys, ..item }
            }),
    );
    Row {
        left,
        compact: prefs.compact,
        custom: !prefs.automatic,
        right,
        back,
        ..Row::default()
    }
}

/// The tile of a way out of the stream.
fn way_out(id: &str, leaving: Leaving) -> Option<Item<'static>> {
    Some(match leave(id)? {
        Leave::Close => return None,
        Leave::Disconnect => {
            let (icon, label) = match leaving {
                Leaving::QuitsGame => (Icon::Power, tr("Quit game")),
                Leaving::Game | Leaving::Desktop => (Icon::Leave, tr("Leave")),
            };
            Item {
                keys: crate::shortcuts::chord_for(
                    crate::shortcuts::Scope::Stream,
                    crate::shortcuts::Action::Disconnect,
                )
                .map(crate::shortcuts::Chord::text),
                // The one way out is as easy to find as Quit game is beside Leave.
                danger: leaving != Leaving::Game,
                ..Item::new("disconnect", icon, label)
            }
        }
        Leave::Exit(HostExit::CloseGame | HostExit::QuitApp) if leaving != Leaving::Game => {
            return None;
        }
        Leave::Exit(exit) => Item {
            danger: true,
            ..Item::new(exit_id(exit), Icon::Power, tr(exit.label()))
        },
    })
}

/// The way out a tile of the [`row`] is.
pub fn row_leave(id: &str) -> Option<Leave> {
    leave(id).filter(|leave| *leave != Leave::Close)
}

/// What is asked before something that ends the stream or the game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub text: std::borrow::Cow<'static, str>,
    /// What goes on.
    pub yes: &'static str,
    pub icon: Icon,
}

impl Question {
    /// `back` is the key or button that goes back without doing it.
    pub fn ask<'a>(&'a self, back: Option<&'a str>) -> Ask<'a> {
        Ask {
            question: &self.text,
            yes: self.yes,
            icon: self.icon,
            back,
        }
    }
}

impl Page {
    /// The question this page is, in the words the Session and graphics page uses for a way out; None for a
    /// page that asks nothing. Leaving says what happens on the PC, where it ends the game too.
    pub fn question(&self, leaving: Leaving) -> Option<Question> {
        let (text, yes, icon) = match self {
            Page::Confirm(exit) => (
                tr(exit.confirm(leaving)).into(),
                tr(exit.label()),
                Icon::Power,
            ),
            Page::ConfirmDisconnect if leaving == Leaving::QuitsGame => (
                tr("This game is set to quit when you leave. Unsaved progress will be lost.").into(),
                tr("Quit game"),
                Icon::Power,
            ),
            Page::ConfirmDisconnect | Page::ConfirmSettings if leaving == Leaving::Desktop => (
                tr(crate::session_page::PROGRAMS_KEEP_RUNNING).into(),
                tr("Leave"),
                Icon::Leave,
            ),
            Page::ConfirmDisconnect => (
                tr("Nightjar won’t quit the game. You can resume if the PC keeps the session open.")
                    .into(),
                tr("Leave"),
                Icon::Leave,
            ),
            Page::ConfirmSettings => (
                tr("Ends the stream. The game keeps running on the PC.").into(),
                tr("Leave"),
                Icon::Leave,
            ),
            Page::ConfirmUpdateHost { version } => (
                crate::strings::trf(
                    "This ends your stream and restarts the PC’s streaming app to install version {}.",
                    &[version],
                )
                .into(),
                tr("Update"),
                Icon::Download,
            ),
            _ => return None,
        };
        Some(Question { text, yes, icon })
    }
}

/// What was chosen on the Shortcuts page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShortcutChoice {
    Send(Shortcut),
    Edit(usize),
    Add,
}

/// A shortcut's keys under its name, left out when the name already says them (Caps Lock, the
/// editor's default name), as on Android.
#[cfg_attr(not(test), allow(dead_code))]
fn keys_under(name: &str, keys: &[String]) -> Option<String> {
    keys_under_for_platform(name, keys, HostPlatform::Windows)
}

fn keys_under_for_platform(name: &str, keys: &[String], platform: HostPlatform) -> Option<String> {
    let chord = format::chord_label_for_platform(keys, platform);
    (chord != name).then_some(chord)
}

/// The Shortcuts page: the saved shortcuts in their order, the built-ins not saved under a name of
/// their own and Add as tiles that send at once, then each saved one to edit. The saved ones come
/// first so a new built-in never pushes them along (nightjar#61).
pub fn shortcuts_page(ui: &mut Ui, saved: &Shortcuts, focus_first: bool) -> Option<ShortcutChoice> {
    shortcuts_page_for_platform(ui, saved, focus_first, HostPlatform::Windows)
}

/// Platform-aware [`shortcuts_page`] that formats key hints and built-in chords for `platform`.
pub fn shortcuts_page_for_platform(
    ui: &mut Ui,
    saved: &Shortcuts,
    focus_first: bool,
    platform: HostPlatform,
) -> Option<ShortcutChoice> {
    let built = format::built_ins_for_platform(&saved.data, platform);
    let add = saved.data.len() < format::MAX_SHORTCUTS;
    let count = built.len() + saved.data.len() + usize::from(add);
    let mut picked = None;
    cards::grid(ui, count, |ui, index, width| {
        let id = egui::Id::unique(("stream-shortcut", index));
        let response = if let Some(s) = saved.data.get(index) {
            let keys = if s.steps.is_empty() {
                keys_under_for_platform(&s.name, &s.keys, platform)
            } else {
                Some(s.summary())
            };
            shortcut_tile(ui, id, width, &s.name, keys.as_deref())
        } else if let Some(b) = built.get(index - saved.data.len()) {
            let keys: Vec<String> = b.keys.iter().map(|k| k.to_string()).collect();
            let keys = format::chord_label_for_platform(&keys, platform);
            shortcut_tile(ui, id, width, built_in_label(b.id), Some(&keys))
        } else {
            add_tile(ui, id, width)
        };
        if focus_first && index == 0 {
            response.request_focus();
            ui.ctx().request_repaint();
        }
        if response.clicked() {
            picked = Some(index);
        }
    });
    let mut choice = picked.map(|index| {
        if let Some(s) = saved.data.get(index) {
            ShortcutChoice::Send(s.clone())
        } else if let Some(b) = built.get(index - saved.data.len()) {
            ShortcutChoice::Send(Shortcut {
                steps: vec![],
                id: b.id.into(),
                name: built_in_label(b.id).into(),
                keys: b.keys.iter().map(|k| k.to_string()).collect(),
            })
        } else {
            ShortcutChoice::Add
        }
    });
    if !saved.data.is_empty() {
        menu_style::caption(ui, tr("Edit shortcuts"));
        for (index, shortcut) in saved.data.iter().enumerate() {
            if menu_style::opens(
                ui,
                &shortcut.name,
                Some(&if shortcut.steps.is_empty() {
                    format::chord_label_for_platform(&shortcut.keys, platform)
                } else {
                    shortcut.summary()
                }),
            )
            .clicked()
            {
                choice = Some(ShortcutChoice::Edit(index));
            }
        }
    }
    choice
}

/// A shortcut being written in the stream: its name (the keys' text when left empty) and keys
/// picked from the grid of key caps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    /// The saved shortcut this edits; None for a new one.
    pub id: Option<String>,
    pub name: String,
    pub keys: Vec<String>,
    pub steps: crate::ui::macro_editor::MacroEditor,
    pub error: Option<String>,
}

impl Draft {
    pub fn edit(shortcut: &Shortcut) -> Self {
        Self {
            id: Some(shortcut.id.clone()),
            name: shortcut.name.clone(),
            steps: crate::ui::macro_editor::MacroEditor::edit(&shortcut.steps),
            keys: shortcut
                .steps
                .first()
                .map_or(&shortcut.keys, |step| &step.keys)
                .clone(),
            error: None,
        }
    }

    /// Picks a key, or puts it back when already picked. A chord holds at most eight.
    pub fn toggle(&mut self, key: &str) {
        self.error = None;
        if let Some(at) = self.keys.iter().position(|k| k == key) {
            self.keys.remove(at);
        } else if self.keys.len() < format::MAX_KEYS {
            self.keys.push(key.to_owned());
        }
    }

    /// Saves into `saved`; false with the reason kept for the page when refused.
    pub fn save(&mut self, saved: &mut Shortcuts) -> bool {
        self.save_for_platform(saved, HostPlatform::Windows)
    }

    /// Saves into `saved`, naming an unnamed chord with `platform`'s key labels.
    pub fn save_for_platform(&mut self, saved: &mut Shortcuts, platform: HostPlatform) -> bool {
        if self.keys.is_empty() {
            self.error = Some(crate::shortcuts::error_text(
                &format::ShortcutError::ChordLength,
            ));
            return false;
        }
        let name = if self.name.trim().is_empty() {
            format::chord_label_for_platform(&self.keys, platform)
        } else {
            self.name.clone()
        };
        match self
            .steps
            .steps(&self.keys.join(" + "))
            .and_then(|steps| saved.save_steps(self.id.as_deref(), &name, steps, "desktop"))
        {
            Ok(_) => true,
            Err(error) => {
                self.error = Some(crate::shortcuts::error_text(&error));
                false
            }
        }
    }
}

/// How the editor ended this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edited {
    Stay,
    /// Saved or deleted: `saved` changed and wants writing.
    Changed,
    Cancel,
}

/// Key caps in rows of at most this many.
const PICKER_COLUMNS: usize = 8;
/// Between a key cap's focus ring and the caps around it.
const RING_AIR: f32 = 1.0;
/// The air beside the widest key's name, both sides together.
const CAP_AIR: f32 = 12.0;

/// How many key caps fit in a row of `available` points, each `widest` wide plus its padding: at
/// most [`PICKER_COLUMNS`], fewer where the menu is narrow for its text (a TV's larger interface),
/// so a long cap such as Backspace never pushes its row past the menu's edge.
fn picker_columns(available: f32, widest: f32, padding: f32, gap: f32) -> usize {
    let per_cap = widest + padding + gap;
    (((available + gap) / per_cap).floor() as usize).clamp(1, PICKER_COLUMNS)
}

/// The draft's keys the key picker has no cap for, in their order.
fn extra_keys(keys: &[String]) -> Vec<String> {
    keys.iter()
        .filter(|key| !format::PICKER.contains(&key.as_str()))
        .cloned()
        .collect()
}

/// The editor: name, the chord so far, the key caps, then Save, Cancel and, for a saved
/// shortcut, Delete.
pub fn editor(ui: &mut Ui, draft: &mut Draft, saved: &mut Shortcuts, focus_first: bool) -> Edited {
    editor_for_platform(ui, draft, saved, focus_first, HostPlatform::Windows)
}

/// Platform-aware [`editor`] that labels key caps and chord previews for `platform`.
pub fn editor_for_platform(
    ui: &mut Ui,
    draft: &mut Draft,
    saved: &mut Shortcuts,
    focus_first: bool,
    platform: HostPlatform,
) -> Edited {
    let chord = format::chord_label_for_platform(&draft.keys, platform);
    let hint = if draft.keys.is_empty() {
        tr("Shortcut name").to_owned()
    } else {
        chord.clone()
    };
    let name = ui.add(
        egui::TextEdit::singleline(&mut draft.name)
            .hint_text(hint)
            .desired_width(f32::INFINITY)
            .min_size(vec2(0.0, Size::CONTROL.height))
            .margin(egui::Margin::symmetric(14, 12))
            .char_limit(format::MAX_NAME),
    );
    crate::ui::name_for_readers(ui, &name, tr("Shortcut name"), "");
    ui.add_space(space::M);
    let shown = if draft.keys.is_empty() {
        "—"
    } else {
        chord.as_str()
    };
    ui.label(
        RichText::new(shown)
            .font(semibold(text::SECTION))
            .color(*ON_SURFACE),
    );
    ui.add_space(space::S);
    let mut toggled = None;
    // Keys of an imported or older shortcut that the caps lack (F13) come first, picked, so they show and can be taken out.
    let extra = extra_keys(&draft.keys);
    let caps: Vec<&str> = extra
        .iter()
        .map(String::as_str)
        .chain(format::PICKER.iter().copied())
        .collect();
    let widest = caps
        .iter()
        .map(|key| {
            ui.painter()
                .layout_no_wrap(
                    format::key_label_for_platform(key, platform),
                    semibold(text::LABEL),
                    *ON_SURFACE,
                )
                .size()
                .x
        })
        .fold(0.0, f32::max);
    let available = ui.available_width();
    let gap = crate::ui::glass::focus_reach(ui.ctx()) + RING_AIR;
    let columns = picker_columns(available, widest, CAP_AIR, gap);
    let width = ((available - gap * (columns as f32 - 1.0)) / columns as f32).floor();
    let row_gap = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = gap;
    for row in caps.chunks(columns) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for key in row {
                let picked = draft.keys.iter().any(|k| k == key);
                let name = format::key_label_for_platform(key, platform);
                let tone = if picked { Tone::Selected } else { Tone::Quiet };
                let look = Size {
                    height: Size::COMPACT.height,
                    pad: 0.0,
                    font: text::LABEL,
                };
                let (id, rect) = ui.allocate_space(vec2(width, look.height));
                let face = Face::new(None, &name, tone, look);
                let response = button_in(ui, rect, id, face, true);
                response.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::Button, true, picked, &name)
                });
                if focus_first && *key == caps[0] {
                    response.request_focus();
                }
                if response.clicked() {
                    toggled = Some(key.to_string());
                }
            }
        });
    }
    ui.spacing_mut().item_spacing.y = row_gap;
    if let Some(key) = toggled {
        draft.toggle(&key);
    }
    let mut selected = draft.keys.join(" + ");
    let keypad = crate::ui::numpad::pad_active(ui.ctx()) || crate::ui::safe_area::is_tv(ui.ctx());
    draft.steps.show(ui, &mut selected, keypad);
    if crate::ui::numpad::is_open(ui.ctx()) {
        crate::ui::numpad::show(ui.ctx());
    }
    if selected != draft.keys.join(" + ") {
        draft.keys = selected
            .split(" + ")
            .filter(|key| !key.is_empty())
            .map(str::to_owned)
            .collect();
    }
    if let Some(error) = &draft.error {
        ui.add_space(space::S);
        ui.add(
            egui::Label::new(
                RichText::new(error)
                    .font(regular(text::LABEL))
                    .color(*ERROR),
            )
            .wrap(),
        );
    }
    ui.add_space(space::M);
    let mut edited = Edited::Stay;
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled_ui(!draft.keys.is_empty(), |ui| {
                menu_style::small_button(ui, tr("Save"), Tone::Primary)
            })
            .inner
            .clicked()
            && draft.save_for_platform(saved, platform)
        {
            edited = Edited::Changed;
        }
        if menu_style::button(ui, tr("Cancel")).clicked() {
            edited = Edited::Cancel;
        }
        if let Some(id) = draft.id.clone()
            && menu_style::small_button(ui, tr("Delete"), Tone::Danger).clicked()
        {
            match saved.remove(&id) {
                Ok(()) => edited = Edited::Changed,
                Err(error) => draft.error = Some(crate::shortcuts::error_text(&error)),
            }
        }
    });
    edited
}

/// The Instant Replay group under the grid.
pub mod dvr;

#[cfg(test)]
mod tests;
