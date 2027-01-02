//! The launcher: PCs, pairing, apps, settings, and launch card. Collects [`Command`]s for `App::command`.

mod about;
mod button_combos_page;
mod cards;
mod chrome;
mod coast;
mod color_lut;
pub mod control_center;
pub mod control_center_cards;
mod controller_remaps;
mod controller_studio;
mod covers;
#[cfg(any(feature = "demo-library", test))]
pub mod demo;
#[allow(
    dead_code,
    reason = "generated from client/design/tokens.json in build.rs: every token is listed"
)]
pub(crate) mod design_tokens {
    include!(concat!(env!("OUT_DIR"), "/design_tokens.rs"));
}
mod destinations;
mod dialogs;
pub mod doctor_card;
pub mod feedback_hook;
pub mod files;
mod first_run;
pub(crate) mod frame;
pub mod frame_generation;
mod from_moonlight;
mod game;
mod game_clips;
pub mod glass;
mod hdr_calibration;
mod help;
mod home;
mod host_details_limiter;
pub mod hub_conflict;
mod icons;
mod latency_bench;
pub mod launch_curtain;
mod launch_scene;
mod library;
pub mod macro_editor;
mod navigation;
pub mod numpad;
pub mod onscreen_pad;
mod pages;
pub mod party_audio;
pub mod pc_keyboard;
pub(crate) mod pcs;
pub mod viewport_scale;
pub use pcs::{DvrClipSource, DvrClips};
pub mod players;
mod plugins;
pub use plugins::hold_settings_key;
mod popover;
pub mod radial_wheel;
pub mod safe_area;
mod search;
mod settings;
pub mod shortcut_panel;
pub use settings::ios::touch_mode_name;
pub use settings::shortcut_panel::Editor as ShortcutEditor;
pub use settings::{sound_destination_name, sound_destination_segments};
mod settings_previews;
pub mod split_screen;
mod spring;
mod stage;
mod store_badges;
pub mod stream_hud;
pub mod transition;
mod types;
pub mod usb_devices;
mod wheel_page;
mod widgets;
pub mod work;

use egui::{
    Align, Align2, Color32, CornerRadius, Frame, Id, Key, Layout, Margin, Pos2, Rect, Response,
    RichText, Sense, Stroke, StrokeKind, TextureHandle, Ui, UiBuilder, Vec2, pos2, vec2,
};

use crate::config::{
    AudioChannels, CONTROL_CENTER_SCALE_STEPS, CardSize, CodecPreference, DecoderPreference,
    ErrorCorrection, HomeEnumLabel, HomeGroup, HomeLayout, HomeOrder, HostDisplay, Language,
    MouseMode, Overrides, Profiles, ReduceMotion, Settings, UI_ZOOM_STEPS, WindowMode, step_zoom,
};
use crate::console::{self, EndAction, GameState, Source};
use crate::hosts::{Apps, Art, Handed, Host, Hosts, PcPowerStep, Reach, SleepStep, UpdateStep};
use crate::stream_types::{
    Display, pyrowave_bitrate_warning, stream_mode, stream_mode_default_bitrate,
};
use crate::strings::{en, tr, trf};
use crate::theme::plugin::in_grid;
use crate::theme::*;
pub use about::SOURCE as ABOUT_SOURCE;
pub use cards::focus_has_options;
use cards::*;
pub(crate) use chrome::BACK_SIZE;
use covers::*;
pub use covers::{is_no_game, tile_ends};
#[cfg(any(target_os = "ios", test))]
pub use dialogs::MenuOutcome;
use dialogs::*;
pub(crate) use frame::page_foot;
pub use from_moonlight::FromMoonlight;
pub use hdr_calibration::{HdrCalibrationNotice, calibration_notice};
pub use home::tip::{TipAction, TipSays, TipView};
pub use home::tip_flow::{TipPc, TipStream};
pub use launch_scene::{Failure, front::Kept as KeptStart, settings_line};
use library::*;
pub use library::{
    asked_start, at_sentence_start, join_target, playing_elsewhere, policy_role, quit_question,
    replacement_text, running_name,
};
use nightjar_policy::http::PcPower;
pub use settings::{DISPLAY_CHOICES, overlay_metrics_list, overlay_size_list, pick_display_choice};
pub use stage::release_art as release_stage_art;
use widgets::*;
pub use widgets::{Combo, Tone, field_name};
pub(crate) use widgets::{
    DIALOG_MARGIN, Face, Size, ToTop, button_in, clicked_for, column, face_in, focus_ring,
    focus_ring_around, glass_behind, group_row, lift_shapes, name_for_readers, page_scroll_from,
    pin_key, pin_slots, primary_button, quiet_button, round_button, row, section, switch_shapes,
    toggle,
};
pub(crate) use widgets::{name_field, slider_field};
/// The TV's warning for a stream above what its decoder is known to keep up with.
pub mod tv_stream {
    pub use super::settings::{
        decoder_falling_behind_warning, fall_behind_warning, stream_may_fall_behind,
    };
}
pub(crate) use icons::Icon;
use navigation::page_area;
#[cfg(target_os = "macos")]
pub use types::InputMonitoringHelp;
pub use types::{
    AssistClick, AssistView, AssistantEditor, Command, ConnectingView, ControllerScope, Dialog,
    GUIDES, HubConflictChoice, McpBridgeStatus, Screen, UpdateCheckStatus, View, WakeAvailability,
    WakeRelayView, WakingView, assist_refusal,
};

pub struct Launcher {
    plugins: plugins::Plugins,
    pub screen: Screen,
    pub dialog: Dialog,
    /// The current connection attempt is recovering a stream that was already running.
    pub reconnecting: bool,
    pub settings: Settings,
    pub profiles: Profiles,
    /// The split screen setup page's choices, kept while Nightjar runs.
    pub split_draft: split_screen::SplitDraft,
    /// The USB devices plugged in here.
    pub usb: usb_devices::UsbDevices,
    /// The setup page's row whose choices are open, and the side the focus was last on.
    split_pick: Option<split_screen::Pick>,
    split_pick_opened: bool,
    /// What is typed over the open list of games.
    split_query: String,
    split_pick_closed: Option<split_screen::Pick>,
    /// The setup page's bitrate field.
    split_field: Option<Id>,
    split_types: bool,
    split_column: nightjar_policy::split_screen::Side,
    pub network: crate::network_types::Network,
    pub ssid_supported: bool,
    home_wifi_name: String,
    /// Every PC's library merged, kept while the PCs and the hidden games are what it was made from.
    pub(crate) library: console::LibraryMemo,
    pub edit_settings: Settings,
    pub inherited_settings: Settings,
    pub edit_overrides: Overrides,
    /// The layers under the one being edited that can give an unchecked row its value, from the
    /// top, with what the row then says: the PC and the profile in use for a game, the profile
    /// for a PC, none for a profile.
    pub inherited_from: Vec<(Overrides, String)>,
    pub editing_app: Option<nightjar_policy::http::App>,
    pub edit_name: String,
    pub settings_dirty: bool,
    /// The settings page's open section, search and pending Reset all.
    settings_view: settings::SettingsView,
    /// The settings page where Custom… was chosen for the resolution and for the frame rate: its
    /// row shows there even at a preset, until a preset is chosen.
    custom_size: Option<Screen>,
    custom_fps: Option<Screen>,
    pub controller_key: String,
    /// Drawn on a TV (the webOS and Apple TV apps): Settings leaves out what only the desktop app
    /// does (`settings::tv`).
    pub tv: bool,
    /// On Apple TV, the Siri Remote's Back on the first page goes to the Home Screen.
    pub back_goes_home: bool,
    /// Back would leave from what was drawn last: tvOS takes it then (`back_goes_home` only).
    pub back_leaves: bool,
    /// On an Apple TV, whose Siri Remote can be the PC's mouse.
    pub apple_tv: bool,
    /// Which of `presets::TvPreset::ALL` the connected TV can show. None anywhere but on an Apple TV.
    pub tv_presets: [bool; 2],
    /// The size Interface scale's Auto stands for, in percent, where the app knows it better than
    /// the screen's size tells: webOS on a TV or Dynamic Type on iOS. None: `viewport_scale::auto_percent`.
    pub auto_zoom: Option<u32>,
    /// Drawn on iOS / iPadOS: Settings hides desktop-only rows and exposes mobile touch,
    /// orientation, on-screen controls, and haptics settings (`settings::ios`).
    pub ios: bool,
    pub controller_mapping: crate::gamepad_types::Mapping,
    /// While it runs, controllers only show in the Controller Studio (`Self::controllers_captured`).
    controller_test: controller_studio::ControllerTest,
    /// Whose remaps the controller page edits: the main ones (`controller_mapping`), or the PC's or
    /// game's in `edit_maps`.
    pub controller_scope: ControllerScope,
    /// The controller remaps of the PC or game whose settings are open, saved with them.
    pub edit_maps: crate::controller_layers::ScopeMaps,
    /// Those of the PC under the game's.
    pub inherited_maps: crate::controller_layers::ScopeMaps,
    /// The buttons each controller (by its index) held when the controller page was last drawn, to tell
    /// a new press.
    controller_held: std::collections::BTreeMap<u8, u32>,
    /// The button pressed on a controller the page is yet to show, and that controller's key.
    controller_find: Option<(String, usize)>,
    /// Two presses on the controller picture, scoped to this page and model.
    controller_editor: controller_remaps::Editor,
    button_combos_editor: button_combos_page::Editor,
    /// The device in the hand: what the button hints name.
    pub input_source: crate::input_source::InputSource,
    /// A controller's button went down since the last frame, whatever it does here.
    pub pad_pressed: bool,
    pub shortcuts: crate::shortcuts::Shortcuts,
    /// The controller combos of the saved shortcuts; None hides their row (webOS has none).
    pub pad_shortcuts: Option<nightjar_policy::shortcuts::pad::PadShortcuts>,
    /// Games streamed before, latest first.
    pub recents: Vec<crate::config::Recent>,
    /// Starred games, newest star first.
    pub favourites: Vec<crate::config::Favourite>,
    /// The game chosen for "Startup screen".
    pub open_game: Option<crate::config::OpenGame>,
    /// Whether Nightjar starts at sign-in; None hides the row (no way to set it here).
    pub sign_in: Option<bool>,
    /// Whether this system has a desktop or an app menu to put a game's shortcut in.
    pub game_shortcuts: bool,
    /// Whether links to a game can be copied here: a system clipboard, and links that open Nightjar.
    pub play_links: bool,
    /// Whether a stream's monitor can be chosen before it starts: this app names it to the PC.
    pub launch_monitors: bool,
    /// Whether the desktop-only client commands rows are offered here (not in a Flatpak, on a
    /// phone or on a TV).
    pub client_commands: bool,
    /// What "Choose picture" gets covers with; None hides it.
    pub covers: Option<crate::cover_choice::CoverService>,
    /// The last such dialog's number.
    picture_asks: u64,
    /// The page and the game of one that sent its player to Settings for a key.
    picture_waits: Option<(Screen, crate::cover_choice::PictureOf)>,
    /// Local host keys, including devices known only through discovery.
    pub hidden_devices: std::collections::BTreeSet<String>,
    show_hidden_devices: bool,
    /// The games hidden on this device (hidden-games.json).
    pub hidden_games: Vec<crate::config::Favourite>,
    /// A PC's library page lists its hidden games too.
    show_hidden_apps: bool,
    logo: Option<TextureHandle>,
    focus_screen: bool,
    focus_dialog: bool,
    /// This frame's Escape came from a controller's B, which alone asks to close Nightjar where Back ends.
    pad_back: bool,
    /// The last Sleep PC token request's number.
    sleep_asks: u64,
    /// Messages that came while the user was busy with another dialog, shown once it closes.
    queued: std::collections::VecDeque<Dialog>,
    /// What Add a PC held when "Paste link" closed it, for when the clipboard has no link.
    typed_address: String,
    settings_return: navigation::SettingsReturn,
    /// Where Back goes: the screens left by moving forward, with the item that had focus.
    trail: Vec<(Screen, Option<String>)>,
    /// The item with focus on the current screen, by its key.
    focused_key: Option<String>,
    /// Where the open menu (PC options, a game's menu) is anchored.
    menu_anchor: Anchor,
    host_menu_page: HostMenuPage,
    /// The All games page's filter.
    library_filter: console::LibraryFilter,
    /// All games' genre and length filters, from IGDB's facts; None shows every game.
    genre_filter: Option<String>,
    length_filter: Option<nightjar_policy::game_info::library::Length>,
    /// Currently open inverted filter/sort popover on All games, if any.
    pub(crate) library_popover: Option<LibraryPopover>,
    /// What a library page's head has beside its title stands on a line of its own: All games' drop-downs, a
    /// PC's running game.
    tools_below: bool,
    /// The SteamGridDB and IGDB keys as Settings → Advanced edits them; taken in when a field is left.
    pub game_info_keys: nightjar_policy::game_info::job::Keys,
    /// The item to focus when the screen is drawn again after Back.
    restore_key: Option<String>,
    /// The item pressed this frame. A finger or the mouse moves no focus, so what it opens has Back
    /// return here and not to the item that last had it.
    pressed_key: Option<String>,
    /// The finger that came down at the window's left edge, and where: moved in from there it goes back.
    edge_finger: Option<(egui::TouchId, Pos2)>,
    /// All active contacts, including ones away from the edge or over a dialog.
    swipe_contacts: Vec<egui::TouchId>,
    /// The cards a menu's Hide can take off this frame's screen, in the order drawn, with their game.
    cards: Vec<(String, String)>,
    /// Some PC has games to show, so Home has something on it: a native library, or the app list
    /// of a PC without one.
    home_ready: bool,
    /// No PC is known yet: Home is the PCs' first run (`Launcher::ui`).
    no_pcs: bool,
    /// Resolve the successful pairing's name from the current PC list on arrival.
    paired_notice: Option<u64>,
    /// Some PC has a native library: Home is where Back ends. App lists alone leave that to the
    /// list of PCs, as on Android.
    home_root: bool,
    /// The width the header's actions took last frame, to keep them at the right edge.
    header_width: f32,
    /// The game Home is about; the bar's PC picker speaks of its PC.
    hero: Option<home::Hero>,
    /// The game a stage follows the player to.
    follow: home::Follow,
    /// Where the arrow keys go between Home's stage and its games.
    walk: home::Walk,
    /// What a press on a game of Home left.
    pressed: home::cover_play::Pressed,
    /// Current, eligible Work page only. The local preference lives on the PC record.
    work_host: Option<u64>,
    /// Only a check requested here should keep the Work action busy during a native read.
    work_check: Option<u64>,
    /// The selected PC while it offers Work: the bar then has that destination. Resolved on every
    /// frame, so a controller's step between two never goes by a remembered offer.
    work_offer: Option<u64>,
    /// Games (false) or Work (true) was chosen from another page: which side Home opens on.
    side_asked: Option<bool>,
    workspace_panel: crate::workspaces::WorkspacePanel,
    /// Nightjar 8.0 Work destination state (sub-tabs, search, drafts, confirmation dialogs).
    pub work_ui: work::WorkUiState,
    /// Typed Work intents emitted by `work_ui` for `nightjar-desktop` to dispatch.
    work_intents: Vec<work::HostWorkIntent>,
    /// The top bar's search field is open on All games, with these words.
    search_open: bool,
    /// The bar has a field for it, which is the one to type in.
    search_in_bar: bool,
    search_focus: bool,
    /// All games was opened for the search, so leaving the search leaves it too.
    search_pushed: bool,
    library_query: String,
    /// How far under the bar this page's content scrolls: an item revealed rests below it.
    scroll_inset: f32,
    /// How far the page has scrolled, for the ground under the bar.
    page_scrolled: f32,
    /// The stage with a round Play that was drawn last, for a start that keeps it.
    before_start: Option<launch_scene::front::Before>,
    /// The stream menu's demo page, over its still.
    #[cfg(any(test, feature = "demo-library"))]
    pub demo_menu: Option<demo::DemoMenu>,
    #[cfg(any(test, feature = "demo-library"))]
    demo_video: Option<egui::TextureHandle>,
    /// The focus went up into the chrome: Home goes back to its start beneath it.
    page_to_top: ToTop,
    /// Back was used on the page header this frame.
    back_pressed: bool,
    /// The PC whose empty list is being read again: its page holds still until the answer.
    refreshing_empty: Option<u64>,
    /// Where Moonlight's PCs can be taken over from; None on devices without Moonlight's settings
    /// (a TV, a phone).
    pub from_moonlight: Option<FromMoonlight>,
    /// The first run shows a found PC: when it first does, its Pair takes the focus.
    found_shown: bool,
    /// Play pressed before the PC's app list arrived: it starts when the list lands.
    pending_play: Option<library::PendingPlay>,
    /// The display's tearing support, for the VRR setting's note.
    pub tearing_supported: bool,
    /// A stream since the start was paced by Low latency, so its display runs at a fixed refresh
    /// whatever the VRR setting says.
    pub lowest_latency_paced: bool,
    /// A display of this computer shows HDR, read once when SDL starts (`sdl::any_display_hdr`).
    /// The simple layer's HDR Auto turns HDR on only when this is true; a test's launcher has none.
    pub hdr_display: bool,
    /// Windows can switch HDR on for the screen this window is on (`hdr_switch`): "Turn on this
    /// screen's HDR for HDR streams" shows.
    pub hdr_switchable: bool,
    /// Re-reads `hdr_display` when the settings page opens (SDL is live; a test leaves this None).
    pub hdr_display_probe: Option<fn() -> bool>,
    /// `hdr_display` was read again for Home's setup card, once a run.
    setup_card_probed: bool,
    /// Where focus was when Up or Down was last pressed with the setup card on Home: a move from
    /// there across the card stops on its close button.
    setup_card_from: Option<Rect>,
    /// The focus is on a card between Home's stage and its shelves, with nothing of the card below it:
    /// Down goes to the first game.
    leaves_card: bool,
    /// The stream tip on Home, put here by the app.
    pub tip: Option<TipView>,
    /// The renderer's Direct3D 11 device, which the PyroWave GPU decoder's settings probe runs on.
    pub gpu_device: Option<usize>,
    pub display: Display,
    /// The display's fullscreen modes in SDL's order, for fractional V-Sync's note (Windows' Fullscreen takes one); empty when unknown.
    pub fullscreen_modes: Vec<settings::FullscreenMode>,
    pub identity_ready: bool,
    /// Why this device's pairing key could not be read, when it could not: the first-run page says
    /// it instead of waiting for a key that will not come.
    pub identity_error: Option<String>,
    /// What this PC's power allows (`power::probe`): the Close Nightjar question offers these.
    /// Empty until known.
    pub power: Vec<crate::power_types::Offer>,
    /// The system's preferred languages, for the Language setting's default.
    pub system_languages: Vec<String>,
    /// Non-Latin-1 scripts required by shown PC names, game titles and collections, cached by host/library signature.
    title_scripts: (u64, crate::theme::ScriptSet),
    /// The look and motion egui's style was last built for.
    look: Option<(crate::theme::Look, bool)>,
    /// Whether the system asks for light apps (`sdl::system_light`), for the System theme: the main
    /// loop keeps it current.
    pub system_light: bool,
    /// SDL can show an on-screen keyboard here (`SDL_HasScreenKeyboardSupport`), for Keyboard follows
    /// text fields' note; the main loop sets it.
    pub screen_keyboard: bool,
    /// This device has a touch screen (Windows and Linux), for the finger taps' rows; the main loop
    /// sets it.
    pub touch_screen: bool,
    /// The launcher's last input was a finger, for the way to the Control Center a stream names.
    pub finger: bool,
    /// The launcher's last press was a mouse's or a finger's: what has the focus draws no ring.
    pub clicked: bool,
    /// The system keeps three- and four-finger touches for itself (Windows 11's own gestures).
    pub taps_kept: bool,
    /// SDL runs on a Wayland desktop, for HDR brightness follows the desktop's note.
    pub wayland: bool,
    /// The details page's remote access check.
    pub remote: crate::host_page::RemoteAccess,
    /// The details page's shared folder browser.
    pub folders: crate::folders_page::SharedFolders,
    /// The details page's Stream DVR clips browser (list, save to device, delete).
    pub dvr_clips: pcs::DvrClips,
    returned_clips: Option<game_clips::Returned>,
    /// The details page's list of Nucleus Co-op sessions.
    pub coop: crate::coop_page::CoopSessions,
    /// The Files page and its transfers.
    pub files: files::Files,
    /// The latency benchmark page's test and results (`crate::latency_bench`); app/launcher.rs feeds it.
    pub latency_bench: crate::latency_bench_state::Bench,
    /// Per-display HDR calibration store (`hdr-calibration.json`).
    pub hdr_calibration_store: nightjar_policy::hdr_calibration::CalibrationStore,
    /// Per-display 3D LUT color calibration store (`color-luts.json`).
    pub color_lut_store: nightjar_policy::color_lut::ColorLutStore,
    /// Last plain-English `.cube` import/save error displayed inside the Color LUT modal.
    pub color_lut_error: Option<String>,
    /// Whether the active display's `(sdr, hdr)` assigned `.njlut` asset file is missing on disk.
    pub color_lut_missing_assets: (bool, bool),
    /// Renderer/mode note shown when 3D LUT calibration cannot run on the active renderer.
    pub color_lut_renderer_note: Option<String>,
    /// Active 3-step interactive HDR calibration wizard state.
    pub hdr_calibration: nightjar_policy::hdr_calibration::CalibrationSession,
    /// Normalized display id (`DisplayMatcher::id`) for the window's active monitor.
    pub current_display_id: String,
    /// Human-readable display name for the window's active monitor.
    pub current_display_name: String,
    /// True while SDL or direct KMS HDR planes are presenting true HDR output for `Screen::HdrCalibration`.
    pub hdr_calibration_output_hdr: bool,
    /// Fallback notice shown under the calibration badge when `hdr_calibration_output_hdr` is false.
    pub hdr_calibration_notice: HdrCalibrationNotice,
    /// A short notice over the launcher, such as the game quitting after leaving its stream.
    toast: Option<(String, std::time::Instant)>,
    /// Only explicit checks of an unreachable PC get a result, even if they finish between frames.
    pc_rechecks: Vec<pcs::Recheck>,
    /// The PIN lock; None in tests that do not look at it.
    pub pin: Option<crate::pin_ui::PinLock>,
    /// Live status of the desktop LAN wake relay, fed by `App`.
    pub wake_relay: WakeRelayView,
    /// Live status of the local MCP IPC bridge, fed by `App`.
    pub mcp_bridge_status: McpBridgeStatus,
    /// AI troubleshooting's access and proposals, fed by `App`.
    pub assist: AssistView,
    /// Per-pad hardware rumble capability (`pad.key -> supported`), fed by `App` for Controller Studio.
    pub pad_rumble_support: std::collections::BTreeMap<String, bool>,
    /// Live status of manual/automatic update checks, fed by `App`.
    pub update_status: UpdateCheckStatus,
}

/// Seconds a pairing link's question shows before Pair can be chosen.
const PAIR_LINK_DELAY: f64 = 1.0;
/// The column of settings rows takes what the page gives it up to this, so that on a very wide
/// window a row's label and its control stay in one glance. No window under about 1400 reaches it.
pub(crate) const SETTINGS_W: f32 = 1300.0;

/// The monitor's height in egui points, with the OS scale divided out (`gui::Gui` fills
/// `monitor_size` from the window's display), and that scale. Where the platform reports none, the
/// window's own screen rect stands in; with neither, Auto stays at 100 %.
pub(in crate::ui) fn monitor_height(ctx: &egui::Context) -> (Option<f32>, f32) {
    ctx.input(|i| {
        let viewport = i.viewport();
        let height = viewport
            .monitor_size
            .or_else(|| viewport.outer_rect.map(|rect| rect.size()))
            .map(|size| size.y);
        (height, viewport.native_pixels_per_point.unwrap_or(1.0))
    })
}

/// The window's size in egui points at 100 %, as `gui::Gui` reports it; a TV app reports none.
pub(in crate::ui) fn window_size(ctx: &egui::Context) -> Option<Vec2> {
    ctx.input(|i| i.viewport().inner_rect.map(|rect| rect.size()))
}

impl Launcher {
    /// Whether this platform and display offer VRR in the settings UI: matches `startup.rs`,
    /// where Linux checks DRM `vrr_capable`, Windows queries the DXGI swap chain, macOS asks for a
    /// display that refreshes at any moment, and iOS leaves `tearing_supported` off.
    pub(in crate::ui) fn vrr_offered_for(tearing_supported: bool) -> bool {
        tearing_supported
    }

    /// Whether the current display actually supports VRR right now.
    pub(in crate::ui) fn vrr_capable(&self) -> bool {
        Self::vrr_offered_for(self.tearing_supported)
    }

    pub fn new(
        settings: Settings,
        profiles: Profiles,
        shortcuts: crate::shortcuts::Shortcuts,
        display: Display,
    ) -> Self {
        let more_settings = settings.settings_more_open;
        let more_sections = settings.settings_more_sections.clone();
        Self {
            screen: Screen::Hosts,
            dialog: Dialog::None,
            settings,
            profiles,
            network: crate::network_types::Network::default(),
            ssid_supported: crate::network_types::SSID_SUPPORTED,
            home_wifi_name: String::new(),
            library: console::LibraryMemo::default(),
            edit_settings: Settings::default(),
            inherited_settings: Settings::default(),
            edit_overrides: Overrides::default(),
            inherited_from: Vec::new(),
            editing_app: None,
            edit_name: String::new(),
            settings_dirty: false,
            settings_view: settings::SettingsView::remembered(more_settings, &more_sections),
            custom_size: None,
            custom_fps: None,
            controller_key: String::new(),
            tv: cfg!(target_os = "tvos"),
            back_goes_home: cfg!(target_os = "tvos"),
            back_leaves: false,
            apple_tv: cfg!(target_os = "tvos"),
            tv_presets: [false; 2],
            auto_zoom: None,
            ios: cfg!(target_os = "ios"),
            controller_mapping: crate::gamepad_types::Mapping::default(),
            controller_test: Default::default(),
            controller_scope: ControllerScope::Main,
            edit_maps: Default::default(),
            inherited_maps: Default::default(),
            controller_held: Default::default(),
            controller_find: None,
            controller_editor: Default::default(),
            button_combos_editor: Default::default(),
            // The remote is in the hand before its first press, whose hints would resize Home.
            input_source: if cfg!(target_os = "tvos") {
                crate::input_source::InputSource::Remote
            } else {
                crate::input_source::InputSource::None
            },
            pad_pressed: false,
            shortcuts,
            pad_shortcuts: None,
            recents: Vec::new(),
            favourites: Vec::new(),
            open_game: None,
            sign_in: None,
            game_shortcuts: false,
            play_links: false,
            launch_monitors: false,
            client_commands: true,
            covers: None,
            picture_asks: 0,
            picture_waits: None,
            hidden_devices: Default::default(),
            show_hidden_devices: false,
            hidden_games: Vec::new(),
            show_hidden_apps: false,
            logo: None,
            focus_screen: true,
            focus_dialog: false,
            reconnecting: false,
            pad_back: false,
            sleep_asks: 0,
            queued: Default::default(),
            typed_address: String::new(),
            settings_return: navigation::SettingsReturn {
                screen: Screen::Hosts,
                row: None,
            },
            trail: Vec::new(),
            focused_key: None,
            menu_anchor: Anchor::Center,
            host_menu_page: HostMenuPage::Main(None),
            library_filter: console::LibraryFilter::All,
            genre_filter: None,
            length_filter: None,
            library_popover: None,
            tools_below: false,
            game_info_keys: Default::default(),
            restore_key: None,
            pressed_key: None,
            edge_finger: None,
            swipe_contacts: Vec::new(),
            cards: Vec::new(),
            home_ready: false,
            no_pcs: false,
            split_draft: Default::default(),
            usb: Default::default(),
            split_pick: None,
            split_pick_opened: false,
            split_query: String::new(),
            split_pick_closed: None,
            split_field: None,
            split_types: false,
            split_column: nightjar_policy::split_screen::Side::First,
            paired_notice: None,
            home_root: false,
            header_width: 0.0,
            hero: None,
            follow: Default::default(),
            walk: Default::default(),
            pressed: Default::default(),
            work_host: None,
            work_check: None,
            work_offer: None,
            side_asked: None,
            workspace_panel: Default::default(),
            work_ui: Default::default(),
            work_intents: Vec::new(),
            search_open: false,
            search_in_bar: false,
            search_focus: false,
            search_pushed: false,
            library_query: String::new(),
            scroll_inset: 0.0,
            page_scrolled: 0.0,
            before_start: None,
            #[cfg(any(test, feature = "demo-library"))]
            demo_menu: None,
            #[cfg(any(test, feature = "demo-library"))]
            demo_video: None,
            page_to_top: ToTop::No,
            back_pressed: false,
            refreshing_empty: None,
            from_moonlight: None,
            found_shown: false,
            pending_play: None,
            tearing_supported: false,
            lowest_latency_paced: false,
            hdr_display: false,
            hdr_switchable: false,
            hdr_display_probe: None,
            setup_card_probed: false,
            setup_card_from: None,
            leaves_card: false,
            tip: None,
            gpu_device: None,
            display,
            fullscreen_modes: Vec::new(),
            identity_ready: false,
            identity_error: None,
            power: Vec::new(),
            system_languages: Vec::new(),
            plugins: plugins::Plugins::default(),
            title_scripts: (0, crate::theme::ScriptSet::default()),
            look: None,
            system_light: false,
            screen_keyboard: false,
            touch_screen: false,
            finger: false,
            clicked: false,
            taps_kept: false,
            wayland: false,
            remote: Default::default(),
            folders: Default::default(),
            dvr_clips: Default::default(),
            returned_clips: None,
            coop: Default::default(),
            files: Default::default(),
            latency_bench: Default::default(),
            hdr_calibration_store: Default::default(),
            color_lut_store: Default::default(),
            color_lut_error: None,
            color_lut_missing_assets: (false, false),
            color_lut_renderer_note: None,
            hdr_calibration: Default::default(),
            current_display_id: "default".into(),
            current_display_name: String::new(),
            hdr_calibration_output_hdr: false,
            hdr_calibration_notice: HdrCalibrationNotice::None,
            toast: None,
            pc_rechecks: Vec::new(),
            pin: None,
            wake_relay: WakeRelayView::default(),
            mcp_bridge_status: McpBridgeStatus::Stopped,
            assist: AssistView::default(),
            pad_rumble_support: std::collections::BTreeMap::new(),
            update_status: UpdateCheckStatus::Idle,
        }
    }

    fn keep_tv_focus(&mut self, ctx: &egui::Context, focus_before: Option<Id>) {
        // Its keys act on the measurement itself, with nothing focused (as in `controller_key`).
        if self.screen == Screen::HdrCalibration
            || egui::Popup::is_any_open(ctx)
            || self.library_popover.is_some()
            || self.split_pick.is_some()
            || numpad::is_open(ctx)
            || self.work_ui.has_open_dialog()
        {
            return;
        }
        let last_id = Id::unique("tv-last-focus");
        let live_focus = focus_before.and_then(|id| {
            ctx.read_response(id)
                .filter(|r| r.enabled() && r.sense.is_focusable())
                .map(|r| (id, r.layer_id.order))
        });
        match live_focus {
            // A page's or the chrome's live item, not a list's option or a menu's row: those are
            // gone once it closes, and focus goes back to what opened it. Never record a covered
            // page widget while a dialog is up over the page.
            Some((id, order))
                if order <= egui::Order::Middle && matches!(self.dialog, Dialog::None) =>
            {
                ctx.data_mut(|d| d.insert_temp(last_id, id));
            }
            Some(_) => {}
            None => {
                // Clear any dead or newly disabled focus id so `tv_focus` and egui never stay
                // pinned to a vanished or non-interactive control.
                if let Some(dead) = focus_before {
                    ctx.memory_mut(|m| m.surrender_focus(dead));
                }
                // Respect an explicit screen, dialog or search focus transition already queued.
                if self.focus_screen
                    || self.restore_key.is_some()
                    || self.search_focus
                    || (!matches!(self.dialog, Dialog::None) && self.focus_dialog)
                {
                    return;
                }
                let pressed = ctx.input(|i| {
                    i.events.iter().any(|e| {
                        matches!(
                            e,
                            egui::Event::Key {
                                key: Key::ArrowUp
                                    | Key::ArrowDown
                                    | Key::ArrowLeft
                                    | Key::ArrowRight
                                    | Key::Enter,
                                pressed: true,
                                ..
                            }
                        )
                    })
                });
                // While a dialog is up, never steal focus back to a covered page widget.
                if !matches!(self.dialog, Dialog::None) {
                    self.focus_dialog = true;
                    if pressed {
                        ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter));
                    }
                    return;
                }
                let last = ctx.data(|d| d.get_temp::<Id>(last_id)).filter(|id| {
                    ctx.read_response(*id).is_some_and(|r| {
                        r.layer_id.order <= egui::Order::Middle
                            && r.enabled()
                            && r.sense.is_focusable()
                    })
                });
                // Back at once on what opened the list or menu that closed; if that widget is
                // gone or disabled (e.g. removed PC, hidden game, controller disconnect, wake),
                // recover immediately to the page's first live item.
                match last {
                    Some(id) => ctx.memory_mut(|m| {
                        m.request_focus(id);
                        m.move_focus(egui::FocusDirection::None);
                    }),
                    None => {
                        ctx.data_mut(|d| d.remove::<Id>(last_id));
                        self.focus_screen = true;
                    }
                }
                if pressed {
                    ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter));
                }
            }
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, view: View<'_>) -> Vec<Command> {
        let mut commands = Vec::new();
        let ctx = ui.ctx().clone();
        self.back_leaves = false;
        safe_area::set_tv(&ctx, self.tv);
        feedback_hook::set_sounds_enabled(&ctx, self.settings.ui_sounds);
        numpad::set_pad_active(
            &ctx,
            matches!(self.input_source, crate::input_source::InputSource::Pad(_)),
        );
        if self.zoom_keys(&ctx) {
            commands.push(Command::SaveSettings);
        }
        self.sync_look(ui, view.hosts);
        self.drop_presses_for_the_game(&ctx, &view);
        self.follow_controller_test(&ctx, &view);
        // What had focus before this frame: a TV's arrows go from it (`gui::tv_focus`).
        let focus_before = ctx.memory(|m| m.focused());
        // A TV never leaves nothing focused, or the remote has nothing to move from: egui drops
        // focus on Escape (an Apple TV's Menu) and with a list's option when the list closes. Focus
        // goes back at once to the page's item it was last on (what opened the list or menu); with
        // that gone, focus recovers immediately to the page's or dialog's first item.
        if self.apple_tv
            && view.connecting.is_none()
            && view.waking.is_none()
            && !self.pin.as_ref().is_some_and(crate::pin_ui::PinLock::up)
        {
            self.keep_tv_focus(&ctx, focus_before);
        }
        if self.screen == Screen::HdrCalibration {
            self.hdr_calibration_overlay(&ctx, &mut commands);
            self.draw_toast(&ctx);
            return commands;
        }
        #[cfg(any(test, feature = "demo-library"))]
        if let Some(menu) = self.demo_menu {
            self.demo_stream_menu(ui, menu);
            return commands;
        }
        // A check whose page was left is cancelled here. Settings opened over the page does not
        // leave it: Back returns to the page and its check.
        // The newest page is the one Back returns to: the trail ends with the latest.
        let page = std::iter::once(&self.screen)
            .chain(self.trail.iter().rev().map(|(screen, _)| screen))
            .find_map(|screen| match screen {
                Screen::HostDetails(id) => Some(*id),
                _ => None,
            });
        self.remote.poll(page);
        self.folders.poll(page);
        self.poll_game_clips(&ctx, &view, page, &mut commands);
        // A co-op join that went through streams its slot: the session's entry, launched as any.
        if let Some((host, app)) = self.coop.poll(page) {
            commands.push(Command::Launch {
                host,
                app,
                resume: false,
            });
        }
        // Likewise a Files page that was left goes, once its transfers are done and a failure among
        // them has been shown.
        let files = std::iter::once(&self.screen)
            .chain(self.trail.iter().rev().map(|(screen, _)| screen))
            .find_map(|screen| match screen {
                Screen::Files(id) => Some(*id),
                _ => None,
            });
        self.files.poll(files);
        // Files dropped onto a stream that has ended since.
        if let Some(said) = self.files.take_said() {
            self.toast(said);
        }
        // The PIN screen and the PIN lock page cover the launcher while they are up. The polls
        // above run under them, so a check, transfer or join in flight still ends or is cancelled.
        if let Some(pin) = &mut self.pin {
            let pcs: Vec<(String, String)> = view
                .hosts
                .list
                .iter()
                .map(|h| (h.record.unique_id.clone(), h.display_name().to_owned()))
                .collect();
            if pin.up() {
                ui.painter().rect_filled(ctx.content_rect(), 0.0, *NIGHT);
            }
            if crate::theme::plugin::original_in(ui, |ui| pin.ui(ui, &pcs, &mut commands)) {
                return commands;
            }
        }
        self.update_pc_rechecks(&ctx, view.hosts);
        if let Some(pc) = self.paired_notice.take().and_then(|id| view.hosts.get(id)) {
            self.toast(trf("Paired with {}", &[&pc.display_name()]));
        }
        let sources = self.library_sources(view.hosts);
        self.home_ready = console::has_library(&sources);
        self.no_pcs = view.hosts.list.is_empty();
        self.home_root = console::has_native_library(&sources);
        // With a menu, inverted popover, or controller numpad open, Escape (B) only closes it.
        if self.screen != Screen::AllGames {
            self.library_popover = None;
        }
        if self.screen != Screen::SplitScreen {
            self.split_pick = None;
        }
        let menu_open = egui::Popup::is_any_open(&ctx);
        let popover_open = self.library_popover.is_some() || self.split_pick.is_some();
        let numpad_open = numpad::is_open(&ctx);
        let work_dialog_open = self.work_ui.has_open_dialog();
        let escape = ctx.input(|i| i.key_pressed(Key::Escape))
            && !menu_open
            && !popover_open
            && !numpad_open
            && !work_dialog_open;
        let escape = if escape
            && self.screen == Screen::Settings
            && self.settings_view.section == "AI assistant"
            && let Some(request) = self.assist.access.as_ref().and_then(|a| a.pending.as_ref())
        {
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Escape));
            commands.push(Command::Assist(AssistClick::Deny(request.id.clone())));
            false
        } else {
            escape
        };
        let pad = std::mem::take(&mut self.pad_back);
        // From Play until the stream takes the window, or a failed start's card: the launch scene
        // covers the launcher whole.
        if self.scene_up(&view) {
            self.launch_scene(ui, &view, escape, &mut commands);
            self.draw_toast(&ctx);
            return commands;
        }
        // A keyboard's Escape or a remote's Back ends the controller test, and only that.
        let escape = if escape && self.controller_test.running() {
            self.controller_test.finish_here();
            false
        } else {
            escape
        };
        let escape = if view.waking.is_some() {
            if escape && self.trial_active() {
                commands.push(Command::CancelWake);
            }
            false
        } else {
            self.trial_keys(&ctx);
            escape && !self.plugin_escape(&ctx)
        };
        // On a settings page and on All games, Escape leaves the search before the page.
        if escape
            && view.connecting.is_none()
            && view.waking.is_none()
            && !(matches!(self.dialog, Dialog::None)
                && (self.escape_search() || self.escape_library_search()))
        {
            feedback_hook::report(&ctx, nightjar_policy::ui_feedback_contract::Event::Back);
            self.back(&mut commands, pad);
        } else if view.connecting.is_none() && view.waking.is_none() {
            self.help_keys(&ctx, &mut commands);
        }
        if self.screen == Screen::Hosts
            && matches!(self.dialog, Dialog::None)
            && view.connecting.is_none()
            && view.waking.is_none()
            && ctx.input(|i| i.modifiers.command && i.key_pressed(Key::N))
        {
            self.add_host_dialog();
        }
        let logo = self.logo(&ctx);
        let full = ui.max_rect();
        // Home's game is known before anything is drawn: the bar speaks of its PC.
        let mut home_data =
            (self.screen == Screen::Home).then(|| home::HomeData::gather(self, &sources));
        if let Some(data) = &home_data {
            self.hero.clone_from(&data.hero);
        }
        // Home has nothing to say with no PCs: the first run is on PCs, where they are found.
        if self.screen == Screen::Home && view.hosts.list.is_empty() {
            self.go(Screen::Hosts);
        }
        self.sync_destination(ui, &view, &mut commands);
        // Nothing has options before a PC is there, and the first steps need the room.
        let first_steps = self.screen == Screen::Hosts && view.hosts.list.is_empty();
        frame::keep_hints(&ctx, self.wants_hints() && !first_steps);
        frame::let_bar_slide(&ctx, self.lets_bar_slide());
        ui.painter().rect_filled(full, 0.0, frame::canvas(&ctx));
        if matches!(self.screen, Screen::Home | Screen::Game { .. })
            && let Some(image) = &self.plugins.background
        {
            ui.painter().image(
                image.id(),
                full,
                self.plugins
                    .background_uv(matches!(self.screen, Screen::Game { .. })),
                Color32::WHITE,
            );
        }
        let works = self
            .destination_pc(&view)
            .is_some_and(|pc| self.work_host == Some(pc.id));
        if self.screen != Screen::Home || works {
            frame::clear_dock(&ctx);
        }
        let (left, right) = frame::margins(&ctx);
        let content = Rect::from_min_max(
            Pos2::new(full.left() + left, full.top() + frame::page_top(&ctx)),
            Pos2::new(
                full.right() - right,
                (frame::page_rect(&ctx).bottom() - 16.0).max(full.top() + 1.0),
            ),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(content)
                .layout(Layout::top_down(Align::Min)),
        );
        let ui = &mut child;
        self.cards.clear();
        self.pressed_key = None;
        let blocked = self.plugin_modal()
            || self.centered_dialog()
            || numpad_open
            || view.connecting.is_some()
            || view.waking.is_some();
        // Screens take focus only when nothing covers them.
        let held_focus = self.focus_screen;
        if blocked {
            self.focus_screen = false;
        }
        // What stands over the page dims all of it once: it does not fade as switched off besides.
        cover_page(&ctx, blocked);
        self.top_bar(ui, &view, logo, blocked, &mut commands);
        self.swipe_back(
            &ctx,
            blocked || menu_open || popover_open || work_dialog_open,
        );
        self.settle_play(&ctx, &view, &sources, &mut commands);
        // Every page scrolls whole beneath the bar, so whatever is revealed rests below it.
        self.scroll_inset = frame::room_top(&ctx) + crate::theme::plugin_metrics::gap(space::S);
        let drawn_screen = self.screen;
        if drawn_screen != Screen::Home
            && let Some(tip) = &mut self.tip
        {
            tip.late = false;
        }
        let wanted = self.restore_key.clone();
        let faded = std::mem::replace(&mut ui.visuals_mut().disabled_alpha, 1.0);
        // A stream's Control Center has gone with its stream.
        transition::gone(&ctx);
        ui.add_enabled_ui(!blocked, |ui| {
            ui.visuals_mut().disabled_alpha = faded;
            let work = self
                .destination_pc(&view)
                .filter(|pc| self.work_host == Some(pc.id));
            let shown = Id::unique((drawn_screen, work.map(|pc| pc.id)));
            let t = transition::turned(&ctx, Id::unique("launcher-page"), shown);
            // A page with a stage goes up behind the bar, and its picture stands still.
            let staged = work.is_none()
                && match drawn_screen {
                    Screen::Home | Screen::Game { .. } => true,
                    Screen::AllGames => self.all_games_empty(&view),
                    Screen::Apps(id) => self.library_staged(&view, id),
                    _ => false,
                };
            let from = if staged {
                egui::Vec2::ZERO
            } else {
                egui::vec2(0.0, transition::PAGE)
            };
            transition::set_arriving(&ctx, t < 1.0);
            let arrival = transition::Arrival::start(ui, t, from);
            if let Some(pc) = work {
                let to_top = self.chrome_to_top();
                self.page_scrolled = page_scroll(ui, ("work", self.screen, pc.id), to_top, |ui| {
                    if self.screen == Screen::Home
                        && frame::Form::of(ui.ctx()) == frame::Form::Phone
                    {
                        let top = ui.cursor().top() - frame::page_top(ui.ctx());
                        self.phone_row(ui, &view, top);
                        ui.add_space(
                            design_tokens::SIZE_TOUCH_MIN
                                + crate::theme::plugin_metrics::gap(space::L),
                        );
                    }
                    self.header(ui, &view, &mut commands);
                    self.work_page(ui, pc, &mut commands);
                });
            } else {
                match self.screen {
                    Screen::Home => {
                        let data = home_data
                            .take()
                            .unwrap_or_else(|| home::HomeData::gather(self, &sources));
                        self.home(ui, &view, &sources, data, &mut commands)
                    }
                    Screen::Settings
                    | Screen::HostSettings(_)
                    | Screen::AppSettings(_)
                    | Screen::ProfileSettings(_) => self.settings_page(ui, &view, &mut commands),
                    // Its stage goes up behind the bar.
                    Screen::Game { host, app } => {
                        let to_top = self.chrome_to_top();
                        let area = page_area(self.screen);
                        self.page_scrolled = stage_scroll(ui, area, to_top, |ui| {
                            self.game(ui, &view, host, app, &mut commands);
                        });
                    }
                    Screen::AllGames if self.all_games_empty(&view) => {
                        let to_top = self.chrome_to_top();
                        let area = page_area(self.screen);
                        self.page_scrolled = stage_scroll(ui, area, to_top, |ui| {
                            self.no_games(ui, &view, Some(tr("All games")), &mut commands);
                        });
                    }
                    Screen::Apps(id) if self.library_staged(&view, id) => {
                        let to_top = self.chrome_to_top();
                        let area = page_area(self.screen);
                        self.page_scrolled = stage_scroll(ui, area, to_top, |ui| {
                            in_grid(|| self.apps(ui, &view, id, &mut commands));
                        });
                    }
                    screen => {
                        let to_top = self.chrome_to_top();
                        self.page_scrolled = page_scroll(ui, page_area(screen), to_top, |ui| {
                            self.header(ui, &view, &mut commands);
                            match screen {
                                Screen::AllGames => {
                                    in_grid(|| self.all_games(ui, &view, &mut commands))
                                }
                                Screen::Hosts => self.hosts(ui, &view, &mut commands),
                                Screen::Apps(id) => {
                                    in_grid(|| self.apps(ui, &view, id, &mut commands))
                                }
                                Screen::HostDetails(id) => {
                                    self.host_details(ui, &view, id, &mut commands)
                                }
                                Screen::Files(id) => self.files_page(ui, &view, id, &mut commands),
                                Screen::UsbDevices(id) => {
                                    self.usb_page(ui, &view, id, &mut commands)
                                }
                                Screen::Profiles => self.profiles_page(ui, &mut commands),
                                Screen::Controllers => {
                                    self.controllers_page(ui, view.pads, &mut commands)
                                }
                                Screen::Shortcuts => self.shortcuts_page(ui, &mut commands),
                                Screen::StreamHotkeys => {
                                    self.stream_hotkeys_page(ui, &mut commands)
                                }
                                Screen::WheelPlaces => self.wheel_page(ui, &mut commands),
                                Screen::ButtonCombos => {
                                    self.button_combos_page(ui, view.pads, &mut commands)
                                }
                                Screen::Help => self.help_page(ui, &view, &mut commands),
                                Screen::About => self.about_page(ui, &mut commands),
                                Screen::Plugins | Screen::Plugin(_) => self.plugin_pages(ui),
                                Screen::LatencyBenchmark => {
                                    self.latency_benchmark_page(ui, &view, &mut commands)
                                }
                                Screen::SplitScreen => self.split_page(ui, &view, &mut commands),
                                Screen::Home
                                | Screen::Game { .. }
                                | Screen::Settings
                                | Screen::HostSettings(_)
                                | Screen::AppSettings(_)
                                | Screen::ProfileSettings(_)
                                | Screen::HdrCalibration => {}
                            }
                        });
                    }
                }
            }
            arrival.end(ui);
            transition::set_arriving(&ctx, false);
            // Back, once the page it leaves is drawn: the next one starts in its own scroll area.
            if std::mem::take(&mut self.back_pressed) {
                feedback_hook::report(&ctx, nightjar_policy::ui_feedback_contract::Event::Back);
                if !self.escape_library_search() {
                    self.back(&mut commands, false);
                }
            }
            // What rose over its neighbours, under the bar and whatever covers the page.
            glass::flush_deferred(ui);
        });
        cover_page(&ctx, false);
        self.paint_ground(ui);
        self.paint_hints(ui, &view);
        if blocked {
            self.focus_screen = held_focus;
        } else if self.restore_key.is_some() {
            // Header Back runs after the old page draws, and a page may name the next target while it
            // draws. Only discard a missing one after its own page has had a pass to draw it, then
            // fall back to the first item.
            if self.screen == drawn_screen && self.restore_key == wanted {
                self.restore_key = None;
            }
            ctx.request_repaint();
        }
        // Main-menu tab switching uses shoulder bumpers (`LB`/`RB` -> `step_destination`) rather
        // than analog triggers, so Steam Deck / Steam Controller mouse layouts that bind `LT`/`RT`
        // to clicks never switch tabs out from under a click (`nightjar#418`). Focused numeric
        // sliders and the open numeric keypad still consume `KEY_TRIGGER_LEFT`/`KEY_TRIGGER_RIGHT`
        // for 10x coarse stepping.
        if commands
            .iter()
            .any(|c| matches!(c, Command::Launch { .. } | Command::LaunchInputOnly { .. }))
        {
            feedback_hook::report(
                &ctx,
                nightjar_policy::ui_feedback_contract::Event::LaunchStart,
            );
        }
        // A or a screen reader's click in an open menu closes it as a mouse click does (egui only
        // closes on the pointer), so the next B leaves the page rather than closing a used menu.
        let activated = ctx.input(|i| i.key_pressed(Key::Enter)
            || i.events.iter().any(|e| matches!(e, egui::Event::AccessKitActionRequest(r) if r.action == egui::accesskit::Action::Click)));
        if menu_open
            && activated
            && egui::Popup::is_any_open(&ctx)
            && !widgets::list_of_many_open(&ctx)
        {
            egui::Popup::close_all(&ctx);
        }
        // A page action may just have opened a dialog, after the input check above.
        let centered = self.centered_dialog();
        crate::theme::plugin::original(&ctx, || self.dialogs(&ctx, &view, &mut commands));
        self.wake_again(&ctx, &commands);
        numpad::show(&ctx);
        // Disabled controls are still readable. Hide the page and its navigation together.
        // The numpad gives focus back to its owner in the very pass that closes it.
        if centered || view.waking.is_some() || numpad::is_open(&ctx) {
            ctx.accesskit_node_builder(ui.unique_id(), egui::accesskit::Node::set_hidden);
        }
        if let Some(waking_view) = &view.waking {
            waking(&ctx, waking_view, &mut commands);
        }
        if frame::has_bottom_bar(&ctx) {
            self.bottom_bar(ui, blocked, &mut commands);
        } else if let Some(duo) = safe_area::duo(&ctx) {
            self.side_rail(ui, duo, blocked, &mut commands);
        }
        // A Files page left while it transfers: its transfers go on, and this opens it again. One
        // that failed meanwhile keeps it until the page shows the failure.
        let files_shown = match self.screen {
            Screen::Files(id) => Some(id),
            _ => None,
        };
        if let Some((host, away)) = self.files.running_away(files_shown)
            && files::running_button(&ctx, away)
        {
            if let Some(save) = self.screen.save_command() {
                commands.push(save);
            }
            commands.push(Command::OpenFiles(host));
        }
        self.back_leaves = self.back_goes_home
            && !self.plugin_modal()
            && !self.trial_active()
            && self.on_first_page()
            && !self.panel_is_up(&view)
            && !egui::Popup::is_any_open(&ctx)
            && self.library_popover.is_none()
            && self.split_pick.is_none()
            && !numpad::is_open(&ctx)
            && !self.controller_test.running();
        // On Apple TV and in every TV trial, navigate by row and column. The
        // fixed trial prompt must never compete with the next row of games.
        if (self.apple_tv || (self.tv && self.trial_active()))
            && !self.panel_is_up(&view)
            && !egui::Popup::is_any_open(&ctx)
            && self.library_popover.is_none()
            && self.split_pick.is_none()
            && !numpad::is_open(&ctx)
            && let Some(last) = crate::gui::tv_focus(&ctx, focus_before)
        {
            self.trial_page_end(last);
        }
        if !self.panel_is_up(&view) && self.toast.is_none() {
            self.draw_pc_recheck(&ctx, view.hosts);
        }
        self.draw_toast(&ctx);
        if view.connecting.is_none() && view.waking.is_none() && !numpad::is_open(&ctx) {
            self.plugin_bar(&ctx);
        }
        if let Some(access) = &self.assist.access
            && (access.grant.is_some() || access.pending.is_some())
            && !(self.screen == Screen::Settings
                && self.settings_view.section == "AI assistant"
                && (!self.settings_view.stacked || self.settings_view.page_open))
            && !self.pin.as_ref().is_some_and(crate::pin_ui::PinLock::up)
        {
            let (review, end) =
                stream_hud::measurement_notice(&ctx, access.grant.as_ref(), None, 12.0).0;
            if end {
                commands.push(Command::Assist(AssistClick::End));
            }
            if review {
                self.open_settings_section(en("AI assistant"));
            }
        }
        feedback_hook::report_taps(&ctx);
        commands
    }

    /// Drains all typed Work intents emitted since the last call.
    pub fn take_work_intents(&mut self) -> Vec<work::HostWorkIntent> {
        std::mem::take(&mut self.work_intents)
    }

    /// Inspects queued Work intents without draining them.
    pub fn work_intents(&self) -> &[work::HostWorkIntent] {
        &self.work_intents
    }

    /// Enqueues a typed Work intent (used by coordinator tests exercising stale-dialog guards).
    pub fn push_work_intent(&mut self, intent: work::HostWorkIntent) {
        self.work_intents.push(intent);
    }

    /// B2: Discards any queued launcher confirmation intents whose captured attachment binding
    /// does not match `current_attachment` so stale dialogs can never fire after transport loss
    /// or attachment replacement.
    pub fn discard_stale_work_confirmation_intents(
        &mut self,
        current_attachment: Option<work::WorkAttachmentTag>,
    ) {
        self.work_intents.retain(|item| {
            !item.intent.is_confirmation()
                || (item.attachment.is_some()
                    && item.attachment == current_attachment
                    && item.attachment.is_some_and(|tag| tag.host_id == item.host))
        });
    }

    /// A dialog or a connecting or waking card is over the page.
    fn panel_is_up(&self, view: &View<'_>) -> bool {
        !matches!(self.dialog, Dialog::None)
            || self.work_ui.has_open_dialog()
            || view.connecting.is_some()
            || view.waking.is_some()
    }

    /// A menu by its card leaves the page visible. A centered sheet dims it like a dialog.
    fn centered_dialog(&self) -> bool {
        match self.dialog {
            Dialog::None => false,
            Dialog::HostOptions { .. }
            | Dialog::PcSheet { .. }
            | Dialog::GameMenu { .. }
            | Dialog::GameProfile { .. }
            | Dialog::MonitorMenu { .. }
            | Dialog::HomeView
            | Dialog::ListView { .. } => self.menu_anchor == Anchor::Center,
            _ => true,
        }
    }

    /// Whether the bar scrolls away with the page: a TV's games have the whole screen once the focus is down
    /// among them. Going back up brings the bar again.
    fn lets_bar_slide(&self) -> bool {
        self.tv
            && self.work_host.is_none()
            && matches!(self.screen, Screen::Home | Screen::AllGames)
    }

    /// Focus that went up into the chrome brings the page back to its top.
    fn chrome_to_top(&mut self) -> ToTop {
        std::mem::replace(&mut self.page_to_top, ToTop::No)
    }
}

/// [`Launcher::inherited_from`] for a game (`pc` is its PC's own settings) or a PC (`pc` None).
pub fn inherited_from(
    pc: Option<&Overrides>,
    profile: Option<&crate::config::Profile>,
) -> Vec<(Overrides, String)> {
    let pc = pc.map(|o| (o.clone(), tr("Set for this PC").to_owned()));
    let profile = profile.map(|p| (p.settings.clone(), trf("From profile {}", &[&p.name])));
    pc.into_iter().chain(profile).collect()
}

#[cfg(test)]
mod design_tokens_tests {
    use super::design_tokens;

    #[test]
    fn generated_tokens_cover_colors_scalars_and_mark() {
        // Values match client/design/tokens.json ("color.moon": "#CE1E49", "motion.fade.ms": 120,
        // "radius.panel": 18) and client/site/assets/nightjar.svg.
        assert_eq!(
            design_tokens::COLOR_MOON,
            egui::Color32::from_rgb(206, 30, 73)
        );
        assert_eq!(design_tokens::MOTION_FADE_MS, 120u32);
        assert_eq!(design_tokens::RADIUS_PANEL, 18.0f32);
        assert!(!design_tokens::NIGHTJAR.is_empty());
    }
}
#[cfg(test)]
mod glass_shots;
#[cfg(test)]
use settings::*;
#[cfg(test)]
mod tests;
pub use settings::FullscreenMode;
