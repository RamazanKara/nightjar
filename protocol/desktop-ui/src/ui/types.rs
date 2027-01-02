//! Public UI command, screen, dialog, and frame view types shared across launcher pages.

use rubylight_native_api::mcp_ipc::assist::proposals::{Proposal, Refusal, State};
use rubylight_native_api::mcp_ipc::assist::{AssistRight, AssistSnapshot};

use super::*;

/// Where Nightjar's guides live, the pages Android's help opens.
pub const GUIDES: &str = "https://github.com/RamazanKara/nightjar/blob/main/docs/";

/// Choice offered when a synced profile was edited on two devices at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HubConflictChoice {
    KeepMine,
    UseHost,
    SaveAsCopy,
}

pub enum Command {
    /// The player's answer to Home's stream tip.
    Tip(super::TipAction),
    /// The game a cold start goes on to, chosen in its menu; None takes it back.
    OpenOnStart(Option<crate::config::OpenGame>),
    /// "Start Nightjar when I sign in".
    SetSignIn(bool),
    /// Copy a link that opens this game's page.
    CopyPlayLink(crate::config::OpenGame),
    /// Put a shortcut that starts this game on the desktop or in the app menu.
    CreateShortcut {
        host: u64,
        app: nightjar_policy::http::App,
    },
    /// The SteamGridDB and IGDB keys of Settings → Advanced, to keep and use.
    SetGameInfoKeys(nightjar_policy::game_info::job::Keys),
    /// Look up the facts of these games (only the ones not asked for yet are).
    WantFacts(Vec<nightjar_policy::game_info::job::Game>),
    /// `fetch` requires a press on this Steam game. Otherwise read the local cache only.
    StoreFacts {
        id: u32,
        fetch: bool,
    },
    /// A press asks IGDB about this game and puts what it knows first.
    IgdbFacts(nightjar_policy::game_info::job::Game),
    Launch {
        host: u64,
        app: i32,
        resume: bool,
    },
    /// A launch with nobody to ask: without [`Command::Launch`]'s read of who plays.
    LaunchUnasked {
        host: u64,
        app: i32,
        resume: bool,
    },
    /// Input-only through a small ordinary stream, on a PC without its own Input-only mode.
    LaunchInputOnly {
        host: u64,
        app: i32,
        resume: bool,
    },
    /// Only this device's microphone, on a PC that offers it (`Feature::MicOnly`).
    MicOnly {
        host: u64,
    },
    /// Play only the PC's sound on this device.
    SpeakersOnly {
        host: u64,
    },
    /// Local navigation only. No stream or session action accompanies this choice.
    RememberHome {
        host: u64,
        work: bool,
    },
    /// Read which monitors of this PC a stream may start on: a game's page or menu opened.
    ReadLaunchMonitors(u64),
    /// Start this device's streams of the PC on this monitor; None is the PC's own choice.
    PickMonitor {
        host: u64,
        monitor: Option<String>,
    },
    RenameGameProfile {
        id: u64,
        old: String,
        name: String,
    },
    SetGameProfile {
        host: u64,
        app: nightjar_policy::http::App,
        profile: Option<u64>,
    },
    SetQuitOnLeave {
        host: u64,
        uuid: String,
        id: i32,
        enabled: bool,
    },
    QuitApp {
        host: u64,
        named: Option<i32>,
    },
    ControlAction {
        host: u64,
        app: i32,
    },
    /// `named` is the app the prompt said would be closed; it is checked again before closing.
    QuitAndLaunch {
        host: u64,
        app: i32,
        named: Option<i32>,
    },
    /// Start the app the PC refused again, closing the one it runs: the answer to its prompt.
    ConfirmReplace,
    /// Keep the other game open, only with the offer still held by the pending launch.
    PauseAndPlay,
    /// Move the stream of the running game to this device, then resume it.
    ContinueHere {
        host: u64,
        app: i32,
    },
    /// Start a stream beside the other device's, as a start without the prompt does.
    StreamHereToo {
        host: u64,
        app: i32,
        resume: bool,
    },
    /// Stream here too on "did not move": the answer may be old, so it asks who plays first.
    StreamTooAfterFailedMove {
        host: u64,
        app: i32,
    },
    Pair(u64),
    /// Pair with the PC that answers in this one's place now, and put it there if it is the same
    /// PC, set up again.
    PairAgain(u64),
    PairOtp {
        host: u64,
        pin: String,
        passphrase: String,
    },
    /// Add and pair the PC of a link the user confirmed.
    PairLink(Box<rubylight_protocol::pairing_uri::PairingUri>),
    /// Open an invite the user confirmed: reach the PC over the internet and pair as a guest.
    RedeemInvite(Box<rubylight_protocol::invite_uri::ParsedInvite>),
    ApprovePairing {
        host: u64,
        request: String,
        name: String,
        pin: String,
    },
    DenyPairing {
        host: u64,
        request: String,
        name: String,
    },
    Wake(u64),
    /// Stop waking the PC ("Waking <PC>…").
    CancelWake,
    /// Ask the PC for a sleep token, which the confirmation then spends. `ask` numbers the
    /// request, so a late answer to an earlier one is not taken for it.
    SleepOffer {
        host: u64,
        ask: u64,
    },
    /// Put the PC to sleep with the token it handed out at `at`. `both`: also put this computer
    /// to sleep after the PC accepts.
    Sleep {
        host: u64,
        ask: u64,
        token: String,
        at: Handed,
        both: bool,
    },
    /// Ask the PC for a Restart PC or Shut down PC token, as `SleepOffer`.
    PcPowerOffer {
        host: u64,
        ask: u64,
        action: PcPower,
    },
    /// Restart or shut down the PC with the token it handed out at `at`.
    PcPower {
        host: u64,
        ask: u64,
        action: PcPower,
        token: String,
        at: Handed,
    },
    /// Install the PC's host update and wait for it to come back.
    InstallUpdate {
        host: u64,
    },
    /// Press Set up for USB devices on the PC and wait until it is ready.
    SetUpUsb {
        host: u64,
    },
    /// Give back the USB devices Nightjar left shared in usbipd-win when it stopped (Windows).
    GiveUsbDevicesBack,
    /// Restore saved webOS TV Game Mode settings after an interruption (explicit user choice).
    RestoreWebosGameMode,
    /// Discard a stale webOS TV Game Mode restore snapshot without writing TV settings.
    DiscardWebosGameModeRestore,
    /// Name a PC on this device only; empty brings back the PC's own name.
    Rename {
        host: u64,
        alias: String,
    },
    /// Always connect to the PC through this known address; None brings back the automatic pick.
    PinAddress {
        host: u64,
        address: Option<String>,
    },
    /// The MACs the user added to wake the PC by (`wol::parse_macs`); empty removes them.
    WakeAddresses {
        host: u64,
        macs: Vec<String>,
    },
    HostSettings(u64),
    SaveHostSettings(u64),
    AppSettings {
        host: u64,
        app: nightjar_policy::http::App,
    },
    SaveAppSettings(u64),
    ProfileSettings(u64),
    SaveProfile(u64),
    SaveProfiles,
    NetworkTest {
        host: u64,
        calibrate: bool,
    },
    CancelNetworkTest,
    ClearPace(u64),
    /// Full chroma was switched on a settings page: every PC that refused it is asked again, and
    /// a start without it says so again (Android's `HostPackedModes.clearRefusals`).
    AskFullChromaAgain,
    ControllerSettings,
    EditController {
        key: String,
        name: String,
    },
    SaveControllerMapping,
    Shortcuts,
    SaveShortcuts,
    /// Settings → Controls → Stream hotkeys.
    StreamHotkeys,
    /// Save the stream hotkeys as `shortcuts::hotkey_bindings` holds them now.
    SaveHotkeys,
    #[cfg(target_os = "ios")]
    ImportShortcutLayout(
        std::sync::mpsc::Sender<Result<Option<nightjar_policy::shortcut_panel::Layout>, ()>>,
    ),
    #[cfg(target_os = "ios")]
    ExportShortcutLayout(String),
    ImportShortcuts,
    ExportShortcuts,
    /// Show the folder a saved clip went to in the file manager.
    ShowFolder(std::path::PathBuf),
    /// Settings → App → Save a backup: asks for a password first.
    Backup,
    /// Save the backup under this password, where the system's file dialog says.
    SaveBackup {
        password: String,
        pairings: bool,
    },
    /// Settings → App → Restore a backup: the system's file dialog finds it.
    ChooseBackup,
    /// Open the chosen backup with this password.
    OpenBackup {
        password: String,
    },
    /// Restore the opened backup and close Nightjar, which takes it over when it opens again.
    RestoreBackup {
        pairings: bool,
    },
    /// Show the folder with Nightjar's log files in the file manager.
    OpenLogs,
    /// Settings → App → Check for updates now: GitHub's latest release, asked once, now.
    CheckUpdatesNow,
    /// Settings → Display & image → Restart now (macOS): Nightjar quits and opens again, so a
    /// change to or from Own Space takes effect.
    RestartNightjar,
    /// Settings → Controller → Steam Controller access (macOS): the app answers with
    /// [`Dialog::InputMonitoring`] for the access it has now. It asks macOS for nothing by itself.
    #[cfg(target_os = "macos")]
    ShowInputMonitoringHelp,
    #[cfg(target_os = "macos")]
    RequestInputMonitoring,
    #[cfg(target_os = "macos")]
    OpenInputMonitoring,
    #[cfg(target_os = "macos")]
    RevealNightjar,
    /// Settings → App → Report a problem: the redacted logs saved as one report in the logs folder,
    /// which then opens (Android's `ProblemReport`, which shares it instead).
    ReportProblem,
    /// About's Source and licenses: Nightjar's repository in the default browser.
    OpenSource,
    /// Only these two install links can be generated by the local app.
    ConnectAssistant(AssistantEditor),
    /// Settings → Advanced → Export latency CSV: the last stream's measurements, saved where the
    /// system's file dialog says.
    ExportLatencyCsv,
    /// Settings → AI assistant → Retry: attempt to start the local MCP IPC bridge.
    RetryMcpBridge,
    /// Settings → AI assistant: the player's answer to an assistant.
    Assist(AssistClick),
    /// Settings → Controller → Controller Studio Rumble Test: fire one short bounded hardware
    /// rumble pulse on the selected connected controller.
    TestControllerRumble {
        pad_key: Option<String>,
    },
    /// The list of players asks for a controller's short rumble, or for its new place.
    Player(super::players::PlayerAction),
    /// The latency benchmark page's Start: the 10-second timing test and the decoder benchmark.
    StartLatencyBenchmark,
    /// The latency benchmark page's Stop, or leaving the page.
    StopLatencyBenchmark,
    /// Save the calibrated HDR display luminance volume for the current display.
    SaveHdrCalibration(nightjar_policy::hdr_calibration::HdrCalibrationVolume),
    /// Remove any saved HDR calibration for the current display.
    ClearHdrCalibration,
    /// Open the system `.cube` file picker and import a 3D LUT into the captured display's slot.
    ImportColorLut {
        display_id: String,
        display_name: String,
        kind: nightjar_policy::color_lut::LutKind,
    },
    /// Enable or disable the captured display's SDR or HDR10 3D LUT slot without deleting it.
    SetColorLutEnabled {
        display_id: String,
        kind: nightjar_policy::color_lut::LutKind,
        enabled: bool,
    },
    /// Remove only the exact `(display_id, kind)` 3D LUT slot and GC unreferenced assets.
    RemoveColorLut {
        display_id: String,
        kind: nightjar_policy::color_lut::LutKind,
    },
    /// Check that the PC answers at its saved address (the details page's remote access test).
    RemoteCheck(u64),
    /// Read a PC's app list if it was never read: Home's Play starts from it.
    LoadApps(u64),
    /// Start split screen with this setup (`split_screen`).
    StartSplit(Box<super::split_screen::SplitSetup>),
    /// Open a PC's web UI in the default browser.
    OpenWebUi(String),
    /// Open one of Nightjar's guides (a page under [`GUIDES`]) in the default browser.
    OpenGuide(&'static str),
    /// Open the system's settings at this app's permissions (`crate::device::HAS_APP_SETTINGS`).
    OpenAppSettings,
    /// Open the details page's browser of the folders a PC shares with this device.
    SharedFolders(u64),
    /// Open the details page's browser of saved Stream DVR clips on this PC.
    DvrClips(u64),
    /// Choose a folder here and download the file `name` of the listed directory into it.
    FolderDownload {
        host: u64,
        name: String,
        size: u64,
    },
    /// Choose a file here and upload it into the listed directory.
    FolderUpload(u64),
    /// Open the details page's list of a PC's Nucleus Co-op sessions.
    Coop(u64),
    CancelPair,
    /// An address, or a QR pairing link to add and pair with (see `hosts::parse_entry`).
    AddHost(String),
    /// Take over the PCs from the Moonlight on this computer.
    FromMoonlight,
    /// The same from a file of Moonlight's the player chooses.
    ChooseMoonlightFile,
    /// Add PC from a pairing link on the clipboard.
    AddFromClipboard,
    /// iPhone and iPad: add PC from a QR code the camera reads. Add PC stays open behind it.
    ScanQr,
    Unpair(u64),
    Remove(u64),
    Refresh(u64),
    /// Reads the PC's app list again, also one that came without the game.
    ReadAppsAgain(u64),
    OpenApps(u64),
    /// Fetch a cover that scrolled into view (a new `version` fetches again).
    RequestArt {
        host: u64,
        app: i32,
        version: String,
    },
    /// Fetch what an app with a chosen picture would show without it, for the dialog that offers both:
    /// the PC's cover at `version`, else the one looked up.
    RequestAutomaticArt {
        host: u64,
        app: i32,
        version: String,
    },
    /// Show what was picked in dialog `ask` for these copies of a game from now on.
    ChoosePicture {
        ask: u64,
        copies: Vec<nightjar_policy::console::pictures::PcApp>,
        picked: crate::cover_choice::Picked,
    },
    /// Fetch wide hero key art when the host library advertises `artwork.hero` (or SteamGridDB has one cached).
    RequestHeroArt {
        host: u64,
        app: i32,
        version: String,
    },
    /// As [`Command::RequestHeroArt`], for the small copy of it in a wide card.
    RequestCardArt {
        host: u64,
        app: i32,
        version: String,
    },
    /// Close the running game through the PC's native API.
    CloseGame(u64),
    /// Ask the game's store on the PC to update it, without starting a stream.
    UpdateGame {
        host: u64,
        app: u32,
    },
    SaveSettings,
    /// Look at the USB devices plugged in here again.
    LookAtUsb,
    /// macOS: have the system allow the device at this port now, before it is needed in a stream.
    PrepareUsb {
        at: String,
    },
    CancelConnect,
    /// The first run: start looking for PCs on the network again, after it could not start.
    SearchAgain,
    /// The failed start's card: the same start again.
    RetryLaunch,
    /// The card of a start refused for want of HDR: the same start, this once in SDR.
    RetryLaunchInSdr,
    /// The failed start's card: test whether this network lets a stream's ports out.
    TestConnection,
    /// Star the game, or take its star off.
    ToggleFavourite(crate::config::Favourite),
    /// Save a local visibility choice without changing the host registry.
    SetDeviceHidden {
        key: String,
        hidden: bool,
    },
    /// Hides these games on this device, or shows them again.
    SetHidden {
        games: Vec<crate::config::Favourite>,
        hidden: bool,
    },
    /// Open a PC's Files page.
    OpenFiles(u64),
    /// Show the system's file dialog for files to send from the open Files page.
    ChooseFiles,
    /// iPhone and iPad: offer a file saved here to other apps (the system's share sheet).
    ShareFile(std::path::PathBuf),
    /// The PIN screen let a start through (or unlocked the app): the start that waited goes on.
    PinPassed,
    /// The PIN screen for a stream start was cancelled: the start that waited is dropped.
    PinCancelled,
    /// Close Nightjar (the app lock's way out).
    Quit,
    /// Shut down, restart or sleep this PC, once confirmed (`Dialog::ConfirmPower`).
    Power(crate::power_types::Offer),
    /// Ask the in-process LAN wake relay to re-enroll with PCs that previously refused it.
    WakeRelayReenroll,
    /// Leave all PCs this LAN wake relay enrolled with and delete saved assignments.
    WakeRelayLeave,
    /// Resolve a Host Hub Sync profile edit conflict (`Dialog::HubConflict`).
    ResolveHubConflict {
        host: u64,
        choice: HubConflictChoice,
    },
}

/// Whose controller remaps the controller page edits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ControllerScope {
    /// Every stream's (`controllers.json`).
    #[default]
    Main,
    /// A PC's own.
    Pc(u64),
    /// Those of the game of this PC whose settings are open (`Launcher::editing_app`).
    Game(u64),
}

impl ControllerScope {
    /// Saves what the page changed, for a PC or game with its other settings. None: the main mapping.
    pub fn save_command(self) -> Option<Command> {
        match self {
            Self::Main => None,
            Self::Pc(id) => Some(Command::SaveHostSettings(id)),
            Self::Game(id) => Some(Command::SaveAppSettings(id)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Screen {
    /// Games to continue, the merged library and the PCs.
    Home,
    /// Every game of every PC, filtered by store or by what is installed.
    AllGames,
    /// One game on one PC (`app` is the native library's app id).
    Game {
        host: u64,
        app: u32,
    },
    Hosts,
    Apps(u64),
    /// A PC's host software, web UI and remote access check.
    HostDetails(u64),
    /// A PC's transfer folder: send, list, download (Experimental).
    Files(u64),
    /// The USB devices plugged in here, for a PC (`usb_devices`).
    UsbDevices(u64),
    Settings,
    HostSettings(u64),
    AppSettings(u64),
    Profiles,
    ProfileSettings(u64),
    Controllers,
    Shortcuts,
    StreamHotkeys,
    /// What sits in each place of the Hold Start wheel.
    WheelPlaces,
    /// User-defined controller button combinations (`nightjar#471`).
    ButtonCombos,
    /// Getting started, the keyboard and controller shortcuts, sharing and common problems.
    Help,
    /// Settings → App → About: the version, the licence and the credits (`about`).
    About,
    Plugins,
    Plugin(usize),
    /// Settings → Advanced → Latency benchmark: this device's display, input, timer and decoder
    /// timing without a PC (`latency_bench`).
    LatencyBenchmark,
    /// Settings → Video → HDR display calibration: interactive 3-step PQ/HDR clip patterns.
    HdrCalibration,
    /// Split screen's setup: two PCs' games on one screen (`split_screen`).
    SplitScreen,
}

impl Screen {
    /// The top-level destination this page belongs to, marked in the top bar.
    pub fn destination(self) -> Screen {
        match self {
            Self::Home | Self::AllGames | Self::Game { .. } | Self::SplitScreen => Self::Home,
            Self::Hosts
            | Self::Apps(_)
            | Self::HostDetails(_)
            | Self::Files(_)
            | Self::UsbDevices(_)
            | Self::HostSettings(_)
            | Self::AppSettings(_) => Self::Hosts,
            Self::Settings
            | Self::Profiles
            | Self::ProfileSettings(_)
            | Self::Controllers
            | Self::Shortcuts
            | Self::StreamHotkeys
            | Self::WheelPlaces
            | Self::ButtonCombos
            | Self::Plugins
            | Self::Plugin(_)
            | Self::About
            | Self::LatencyBenchmark
            | Self::HdrCalibration => Self::Settings,
            Self::Help => Self::Help,
        }
    }

    /// How often the network is read while this page is open. Every page takes its profile from
    /// the kind of network, which the system tells of when it changes; these two also show the
    /// link's speed or keep it with a test's result, and a Wi-Fi link's speed moves on its own.
    pub fn network_pace(self) -> crate::network::Pace {
        match self {
            Self::Profiles | Self::HostSettings(_) => crate::network::Pace::Live,
            Self::Home
            | Self::AllGames
            | Self::Game { .. }
            | Self::SplitScreen
            | Self::Hosts
            | Self::Apps(_)
            | Self::HostDetails(_)
            | Self::Files(_)
            | Self::UsbDevices(_)
            | Self::Settings
            | Self::AppSettings(_)
            | Self::ProfileSettings(_)
            | Self::Controllers
            | Self::Shortcuts
            | Self::StreamHotkeys
            | Self::WheelPlaces
            | Self::ButtonCombos
            | Self::Help
            | Self::Plugins
            | Self::Plugin(_)
            | Self::About
            | Self::LatencyBenchmark
            | Self::HdrCalibration => crate::network::Pace::Idle,
        }
    }

    pub fn save_command(self) -> Option<Command> {
        match self {
            Self::Settings => Some(Command::SaveSettings),
            Self::HostSettings(id) => Some(Command::SaveHostSettings(id)),
            Self::AppSettings(id) => Some(Command::SaveAppSettings(id)),
            Self::ProfileSettings(id) => Some(Command::SaveProfile(id)),
            Self::Controllers => Some(Command::SaveControllerMapping),
            _ => None,
        }
    }
}

/// What [`Dialog::InputMonitoring`] offers, by the access macOS reports.
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputMonitoringHelp {
    /// macOS has not been asked yet and can still show its own prompt.
    Request,
    /// Only System Settings can grant or restore access.
    Settings,
    /// Access is on; reached by asking for the help in Settings.
    Granted,
}

pub enum Dialog {
    None,
    /// Just the new confirmed clips for this return. The PC must still allow the download.
    NewClips {
        host: u64,
        uid: String,
        certificate: String,
        ids: Vec<String>,
    },
    /// Another cover for a game on this device.
    Picture(Box<crate::cover_choice::CoverChoice>),
    /// "Why?" of Home's stream tip (`home::tip`).
    TipReason,
    AddHost {
        text: String,
        error: Option<String>,
    },
    /// Add PC → From Moonlight: what it does, and where from.
    FromMoonlight,
    Pairing {
        host: u64,
        pin: String,
    },
    /// A pairing link the system opened with Nightjar: any web page can open one, so nothing is
    /// added or paired until Pair is chosen here. `shown` is when it first appeared (egui's time):
    /// Pair stays off for a moment, so a click meant for what was there before cannot land on it.
    ConfirmLink {
        link: Box<rubylight_protocol::pairing_uri::PairingUri>,
        shown: Option<f64>,
    },
    /// An invite to play over the internet the system opened, or one pasted: asked about the same
    /// way, since any web page or message can carry one.
    ConfirmInvite {
        link: Box<rubylight_protocol::invite_uri::ParsedInvite>,
        shown: Option<f64>,
    },
    /// An invite being opened: waits for the PC and (for v2 invites) shows the 6-digit visual
    /// confirmation code as soon as `PAKE_START` answers.
    Inviting {
        name: String,
        code: Option<String>,
    },
    /// A network test running: Connection test, or PyroWave's frame-pace calibration with
    /// `calibrate`. `stage` is in English; the dialog translates it.
    NetworkTest {
        stage: String,
        calibrate: bool,
    },
    /// Connection test's result (`network_test::Connection`): the delay, the speed or why it was
    /// not measured, and Try again.
    ConnectionTest {
        host: u64,
        result: crate::network_test::Connection,
    },
    /// Settings' Presets: this preset replaces the stream settings it sets, once confirmed.
    ConfirmPreset(nightjar_policy::presets::Preset),
    /// The password for a new backup, and whether the pairings go along.
    BackupSave {
        password: String,
        pairings: bool,
        error: Option<String>,
    },
    /// The password of the backup to restore.
    BackupOpen {
        password: String,
        error: Option<String>,
    },
    /// What the opened backup holds, before it replaces what is here.
    BackupReview {
        pcs: usize,
        /// The backup's device let AI assistants in; the restored one does not.
        assistants: bool,
        has_pairings: bool,
        pairings: bool,
    },
    /// Restore the main streaming profile without changing navigation or any PC/game overrides.
    ConfirmStreamReset,
    Otp {
        host: u64,
        pin: String,
        passphrase: String,
        error: Option<String>,
    },
    /// A USB device was plugged in, or needs an answer (`usb_devices`).
    UsbQuestion(super::usb_devices::Question),
    Message {
        title: String,
        body: String,
    },
    /// An away-wake attempt ended with an error where retrying may succeed.
    WakeFailed {
        host: u64,
        title: String,
        body: String,
    },
    /// The countdown of an automatic start (`open_play`): closing it any way cancels the start.
    OpenPlay {
        game: String,
        pc: String,
        left: u64,
    },
    /// Quit the running app, then start `start`. `resume` is the running app's id when the
    /// dialog can offer to carry on with it instead.
    ConfirmQuit {
        host: u64,
        start: Option<(i32, String)>,
        running: String,
        resume: Option<i32>,
        named: Option<i32>,
    },
    ConfirmAction {
        host: u64,
        app: i32,
        name: String,
    },
    /// The PC refused to start `app` until the user confirms closing `running`. Closing the
    /// dialog any other way than confirming cancels the launch.
    ConfirmReplace {
        app: String,
        running: String,
        /// The device `running` plays on, when that is another one.
        played_on: Option<String>,
        /// The PC currently offers a guarded start. Its generation stays out of the UI.
        can_pause: bool,
    },
    /// `name` runs on `device`: move it here, stream it here too, or neither. `join`: the PC makes
    /// the second stream a guest of `device`, which lets it in first, so the button says Join.
    ContinueHere {
        host: u64,
        app: i32,
        resume: bool,
        name: String,
        device: String,
        join: bool,
    },
    /// This device's stream moved to `device`.
    NowPlaying {
        host: u64,
        app: i32,
        device: String,
    },
    /// The move failed while "Now playing on ..." was open: the game is this device's again.
    GameCameBack {
        host: u64,
        app: i32,
    },
    /// The move failed while "Now playing on ..." was open, and the game is another device's.
    MoveFailed {
        host: u64,
        app: i32,
    },
    ConfirmClose {
        host: u64,
        name: String,
    },
    ProfileName {
        id: Option<u64>,
        name: String,
        settings: Overrides,
        error: Option<String>,
    },
    DeleteProfile {
        id: u64,
        name: String,
    },
    Shortcut {
        id: Option<String>,
        name: String,
        chord: String,
        steps: super::macro_editor::MacroEditor,
        combo: Option<nightjar_policy::controller::pad_shortcut::Combo>,
        error: Option<String>,
    },
    DeleteShortcut {
        id: String,
        name: String,
    },
    /// Records the next chord pressed for the stream hotkey `id`; `error` says why the last was refused.
    StreamHotkey {
        id: &'static str,
        error: Option<String>,
    },
    ImportShortcuts(crate::shortcuts::Shortcuts),
    /// A PC's actions, including its management and power pages.
    HostOptions {
        host: u64,
    },
    /// The PCs, from the top bar's capsule with two or more: `current` is the one it shows.
    PcSheet {
        current: u64,
    },
    /// The stream profile beside Play on Home.
    GameProfile {
        host: u64,
        app: nightjar_policy::http::App,
    },
    /// A game's actions: its page, favourites, its settings, starting it.
    GameMenu {
        host: u64,
        game: GameTarget,
    },
    /// The monitors of the PC a stream can start on, from the button beside Play or, with `play`,
    /// from the game's menu: choosing one then starts it.
    MonitorMenu {
        host: u64,
        game: GameTarget,
        play: bool,
    },
    Rename {
        host: u64,
        text: String,
    },
    /// The PC's own wake addresses being edited; `invalid` once Save found one that is not a MAC.
    WakeAddresses {
        host: u64,
        text: String,
        invalid: bool,
    },
    ConfirmRemove {
        host: u64,
        name: String,
    },
    ConfirmUnpair {
        host: u64,
        name: String,
    },
    /// Sleep PC (or Sleep both when `both` is true): waiting for the PC's token (`offer` None),
    /// then asking to confirm. `ask` is the number of the token request this dialog waits for.
    ConfirmSleep {
        host: u64,
        ask: u64,
        name: String,
        offer: Option<(String, Handed)>,
        both: bool,
    },
    /// Restart PC or Shut down PC, as `ConfirmSleep`; the offer also says whether the PC can
    /// be woken from off.
    ConfirmPcPower {
        host: u64,
        ask: u64,
        name: String,
        action: PcPower,
        offer: Option<(String, Handed, bool)>,
    },
    /// Update the PC's host to `version`.
    ConfirmUpdate {
        host: u64,
        name: String,
        version: String,
    },
    /// Set up USB devices on the PC.
    ConfirmUsbSetup {
        host: u64,
        name: String,
    },
    /// Devices waiting to pair: on one PC from its menu, on all from Home's banner.
    PairRequests {
        only: Option<u64>,
    },
    /// The PIN a waiting device shows, or a friend-invite approval card. `busy` while the PC
    /// finishes that device's handshake.
    ApprovePairing {
        host: u64,
        request: String,
        name: String,
        address: String,
        pc: String,
        pin: String,
        busy: bool,
        invite: Option<Box<nightjar_policy::http::PairingInviteInfo>>,
    },
    /// Pairing did not work: what to do about it, and a way to try again.
    PairError {
        host: u64,
        body: String,
        one_time: bool,
    },
    /// What to do about the Steam Controller's Input Monitoring access (macOS).
    #[cfg(target_os = "macos")]
    InputMonitoring {
        help: InputMonitoringHelp,
    },
    /// After a crash: Nightjar left `count` USB devices shared in usbipd-win. Give back asks
    /// Windows for administrator rights; Not now leaves them to the stream menu's USB section.
    ConfirmUsbGiveBack {
        count: usize,
    },
    /// Rooted LG webOS TVs: a saved TV Game Mode snapshot needs explicit confirmation before
    /// restoring (for example when TV game mode is off or recovery is uncertain).
    ConfirmWebosGameModeRestore,
    /// Once after an update: frame pacing was Low latency when Balanced became the default.
    BalancedPacing,
    /// How to pair, for a PC that is not paired yet.
    PairingHelp,
    /// Home's View, under its button: layout, grouping and card size, each changed in place.
    HomeView,
    /// A PC's page or All games View, under its button: the sort and order chosen for Home,
    /// which the list follows, each changed in place (`host: None` for All games).
    ListView {
        host: Option<u64>,
    },
    /// Home or PCs in the top bar would leave a page whose transfers still run, which cancels
    /// them: asked first.
    ConfirmLeave {
        to: Screen,
    },
    /// Back where Back ends (Home, or the PCs without Home): a controller's way to close Nightjar,
    /// or to shut down, restart or sleep this PC.
    ConfirmExit,
    /// Shut down, restart or sleep this PC? Asked once more from `ConfirmExit`.
    ConfirmPower(crate::power_types::Offer),
    /// A stream that could not start, or ended with an error: the launch scene's card, with the
    /// stream's settings in a line and the network test it offers (`launch_scene`).
    ConnectFailed {
        launch: ConnectingView,
        failure: launch_scene::Failure,
        body: String,
        settings: Option<String>,
        test: launch_scene::CardTest,
    },
    /// A synced Hub profile changed on two devices and needs user choice.
    HubConflict {
        host: u64,
        conflict: Box<nightjar_policy::hub_sync::ProfileConflict>,
    },
    /// Settings → Video → 3D LUT color calibration modal for the current display.
    ColorLut,
}

/// The launch scene's content: the game, its PC and the stage the start is at. The PC's id and the
/// app's id in its list find the cover.
#[derive(Clone)]
pub struct ConnectingView {
    pub app: String,
    pub host: String,
    pub stage: String,
    pub host_id: u64,
    pub app_id: i32,
    /// Optional non-blocking pre-launch warning (such as Steam Performance Overlay off with VRR).
    pub notice: Option<String>,
    /// How to open the Control Center, until it was opened once on this device.
    pub hint: Option<String>,
}

/// The launcher's local Wake action needs both a usable address and permission
/// from the active settings. Power confirmations and automatic start explain
/// the same reason when it is unavailable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WakeAvailability {
    Ready,
    Disabled,
    NoAddress,
}

/// What the waking dialog shows while a PC is woken on the LAN or from away through a relay.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct WakingView {
    pub host: String,
    /// Live status line while contacting/asking a wake relay; empty shows default LAN WoL copy.
    pub status: String,
}

impl WakingView {
    pub fn new(host: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            status: String::new(),
        }
    }
}

/// Live status of the desktop LAN wake relay shown in Settings -> Streaming.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct WakeRelayView {
    pub running: bool,
    pub paused_for_stream: bool,
    pub conflict: bool,
    pub targets: usize,
    pub devices: usize,
    pub refused: usize,
    pub last_wake: Option<String>,
    pub hard_to_reach: bool,
    pub error: Option<String>,
    pub has_saved: bool,
    pub busy: bool,
}

/// Live status of the local MCP IPC bridge, shown in the AI assistant page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum McpBridgeStatus {
    /// Bridge listener is not running.
    #[default]
    Stopped,
    /// Bridge listener is active and accepting local MCP connections.
    Ready,
    /// Bridge listener failed to bind or start; carries the actual error message.
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssistantEditor {
    Cursor,
    VsCode,
}

impl AssistantEditor {
    pub fn install_link(self) -> Option<String> {
        use rubylight_native_api::mcp_ipc::{McpTarget, setup::Setup};
        let setup = Setup::installed(McpTarget::Nightjar)?;
        Some(match self {
            Self::Cursor => setup.cursor,
            Self::VsCode => setup.vscode,
        })
    }
}

/// What the AI troubleshooting card shows: who asks, who has access and what was suggested.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AssistView {
    /// None while the bridge does not run.
    pub access: Option<AssistSnapshot>,
    /// Newest first.
    pub proposals: Vec<Proposal>,
}

/// A click on the AI troubleshooting card, with the ID it was drawn for: a late one never
/// answers something newer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AssistClick {
    Allow(String),
    /// One more right for the access with that ID, on or off.
    Right(String, AssistRight, bool),
    Deny(String),
    End,
    Apply(String),
    Decline(String),
    Undo(String),
}

impl AssistView {
    fn asking(&self) -> Option<&str> {
        Some(self.access.as_ref()?.pending.as_ref()?.id.as_str())
    }

    fn suggested(&self) -> Option<&str> {
        self.proposals
            .iter()
            .find(|proposal| proposal.state == State::Waiting)
            .map(|proposal| proposal.id.as_str())
    }

    /// The notice for what waits for the player now and did not in `before` (English; the
    /// caller translates).
    pub fn new_since(&self, before: &Self) -> Option<&'static str> {
        if self.asking().is_some() && self.asking() != before.asking() {
            Some(en(
                "An AI assistant is asking for access in Settings → AI assistant.",
            ))
        } else if self.suggested().is_some() && self.suggested() != before.suggested() {
            Some(en(
                "Review the AI assistant’s suggestion in Settings → AI assistant.",
            ))
        } else {
            None
        }
    }
}

/// Why a click on a proposal did nothing, for the player.
pub fn assist_refusal(refusal: &Refusal) -> String {
    match refusal {
        Refusal::Gone => tr("This is no longer open.").to_owned(),
        Refusal::Changed(label) => trf(
            "“{}” was changed since, so nothing was touched.",
            &[&tr(label)],
        ),
        Refusal::Failed(why) => trf("The settings were not saved: {}", &[why]),
    }
}

/// Live state of manual update checking surfaced in Settings -> App and About.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub enum UpdateCheckStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(String),
    /// Why is in the log: GitHub's and the network's own words mean nothing to the player.
    Failed,
}

/// What the launcher shows, borrowed from the app each frame.
pub struct View<'a> {
    pub hosts: &'a Hosts,
    pub pads: &'a crate::pads_view::PadsView,
    pub connecting: Option<ConnectingView>,
    /// The PC being woken and its live status.
    pub waking: Option<WakingView>,
}
