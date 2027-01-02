//! Dialogs and overlays: their drawing and buttons, a PC's options list, pairing and sleep
//! answers, and the waking and connecting cards.

use super::settings::{apply_preset, preset_label};
use super::*;
use nightjar_policy::http::{PairingRequest, valid_pairing_pin};
use rubylight_native_api::usb::UsbHostState;

/// What the PC needs first. The first run, its guide and Help say the same.
pub(super) const GET_THE_APP: &str = en(
    "On the PC with your games, open rubylight.de and install Rubylight. It’s free. Apollo, Sunshine and Vibepollo work too.",
);

/// From nothing to a game. Help shows all three, the in-app guide what comes before a game.
pub(super) const PAIRING_STEPS: [(&str, &str); 3] = [
    (en("Get the PC app"), GET_THE_APP),
    (
        en("Pair"),
        en("Choose your PC and select Pair. Nightjar shows a PIN; enter it on the PC."),
    ),
    (en("Play"), en("Open the PC’s library and choose a game.")),
];

/// For a PC that has the app and still doesn't show up.
pub(super) const PC_MISSING: (&str, &str) = (
    en("PC not here?"),
    en(
        "Stay off guest Wi-Fi and pause any VPN. Or choose Add PC and type the PC’s address, which Rubylight shows on the PC.",
    ),
);

/// What a PC's options list can hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostOption {
    OpenLibrary,
    Resume,
    QuitApp,
    Pair,
    PairOtp,
    Wake,
    Sleep,
    SleepBoth,
    HibernatePc,
    RestartPc,
    ShutDownPc,
    UpdateHost,
    PairAnother,
    Files,
    UsbDevices,
    Settings,
    Details,
    Rename,
    HideDevice,
    UnhideDevice,
    Unpair,
    PairingHelp,
    CheckAgain,
    Remove,
    MicOnly,
    SpeakersOnly,
    Manage,
    Power,
    Back,
}

impl HostOption {
    pub fn icon(self) -> Icon {
        match self {
            Self::OpenLibrary => Icon::Grid,
            Self::Resume => Icon::Play,
            Self::QuitApp => Icon::Stop,
            Self::Pair => Icon::Link,
            Self::PairOtp => Icon::Key,
            Self::Wake => Icon::Power,
            Self::Sleep => Icon::Moon,
            Self::SleepBoth => Icon::Moon,
            Self::HibernatePc => Icon::Moon,
            Self::RestartPc => Icon::Refresh,
            Self::ShutDownPc => Icon::Power,
            Self::UpdateHost => Icon::Gear,
            Self::PairAnother => Icon::Key,
            Self::Files => Icon::Folder,
            Self::UsbDevices => Icon::Usb,
            Self::Settings => Icon::Gear,
            Self::Details => Icon::Info,
            Self::Rename => Icon::Pencil,
            Self::HideDevice => Icon::EyeOff,
            Self::UnhideDevice => Icon::Eye,
            Self::Unpair => Icon::Unlink,
            Self::PairingHelp => Icon::Help,
            Self::CheckAgain => Icon::Refresh,
            Self::Remove => Icon::Trash,
            Self::MicOnly => Icon::Mic,
            Self::SpeakersOnly => Icon::Speaker,
            Self::Manage => Icon::Sliders,
            Self::Power => Icon::Power,
            Self::Back => Icon::Back,
        }
    }

    /// Destructive actions sit last, apart, in red. Each asks for confirmation.
    pub fn destructive(self) -> bool {
        matches!(
            self,
            Self::QuitApp | Self::ShutDownPc | Self::Unpair | Self::Remove
        )
    }

    pub(super) fn blocked(self, host: &Host) -> Option<&'static str> {
        match self {
            Self::CheckAgain if host.checking => return Some(en("Checking…")),
            Self::Sleep => host.sleep_option(),
            Self::SleepBoth => host.sleep_option(),
            Self::HibernatePc => host.pc_power_option(PcPower::Hibernate),
            Self::RestartPc => host.pc_power_option(PcPower::Restart),
            Self::ShutDownPc => host.pc_power_option(PcPower::ShutDown),
            Self::PairAnother => host.pair_another_option(),
            _ => None,
        }
        .and_then(Result::err)
    }

    fn row(self, host: &Host, enter: Option<Self>) -> MenuRow {
        let submenu = match self {
            Self::Manage => {
                let other = if host.reach == Reach::Online {
                    Self::Details
                } else {
                    Self::Remove
                };
                Some(format!(
                    "{} · {}",
                    tr(Self::Rename.label()),
                    tr(other.label())
                ))
            }
            Self::Power => {
                let locked = power_options(host)
                    .iter()
                    .all(|option| option.blocked(host).is_some());
                Some(if locked {
                    tr("Device permissions").to_owned()
                } else {
                    String::new()
                })
            }
            _ => None,
        };
        MenuRow {
            icon: self.icon(),
            label: match self {
                Self::QuitApp => host.quit_label(),
                _ => self.label(),
            },
            hint: (Some(self) == enter && self.blocked(host).is_none()).then_some(en("Enter")),
            destructive: self.destructive(),
            blocked: self.blocked(host),
            submenu,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::OpenLibrary => en("Open library"),
            Self::Resume => en("Resume"),
            Self::QuitApp => en("Quit game"),
            Self::Pair => en("Pair"),
            Self::PairOtp => en("Pair with one-time PIN"),
            Self::Wake => en("Wake up"),
            Self::Sleep => en("Sleep PC"),
            Self::SleepBoth => en("Sleep both"),
            Self::HibernatePc => en("Hibernate PC"),
            Self::RestartPc => en("Restart PC"),
            Self::ShutDownPc => en("Shut down PC"),
            Self::UpdateHost => en("Update the PC’s streaming app"),
            Self::PairAnother => en("Pair another device"),
            Self::Files => en("Files"),
            Self::UsbDevices => en("USB devices"),
            Self::Settings => en("Customize for this PC"),
            Self::Details => en("View details"),
            Self::Rename => en("Rename"),
            Self::HideDevice => en("Hide device"),
            Self::UnhideDevice => en("Unhide device"),
            Self::Unpair => en("Unpair"),
            Self::PairingHelp => en("Pairing help"),
            Self::CheckAgain => en("Check again"),
            Self::Remove => en("Remove PC"),
            Self::MicOnly => en("Microphone only"),
            Self::SpeakersOnly => en("Speakers only"),
            Self::Manage => en("Manage PC"),
            Self::Power => en("Power"),
            Self::Back => en("Back"),
        }
    }
}

/// Keep the same PC and anchor through both pages. On return, find the opener by
/// action, since a poll may have inserted or removed rows while it was away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HostMenuPage {
    Main(Option<HostOption>),
    Manage,
    Power,
}

impl HostMenuPage {
    fn opener(self) -> Option<HostOption> {
        match self {
            Self::Main(_) => None,
            Self::Manage => Some(HostOption::Manage),
            Self::Power => Some(HostOption::Power),
        }
    }

    pub(super) fn options(self, host: &Host) -> Vec<HostOption> {
        match self {
            Self::Main(_) => host_options(host),
            Self::Manage => {
                let mut options = vec![HostOption::Back, HostOption::Rename];
                if host.reach == Reach::Online {
                    options.extend([HostOption::Details, HostOption::CheckAgain]);
                }
                if host.update_offer().is_some() {
                    options.push(HostOption::UpdateHost);
                }
                // Unpairing asks the PC to forget this device, so the PC must be reachable. One that
                // was set up again never can be: this device lets go of it alone.
                if host.paired() && (host.reach == Reach::Online || pcs::replaced(host)) {
                    options.push(HostOption::Unpair);
                }
                options.push(HostOption::Remove);
                options
            }
            Self::Power => {
                let mut options = vec![HostOption::Back];
                options.extend(power_options(host));
                options
            }
        }
    }
}

impl Launcher {
    /// Files can be picked and saved here: on an LG TV only webOS's own apps do that.
    pub(super) fn has_files(&self) -> bool {
        crate::device::HAS_FILES && !self.tv
    }

    /// What this computer offers to do for sleep itself, if supported.
    pub fn local_sleep_offer(&self) -> Option<nightjar_desktop_config::power_types::Offer> {
        self.power
            .iter()
            .copied()
            .find(|offer| offer.action == nightjar_desktop_config::power_types::PowerAction::Sleep)
    }

    /// The options of `page`, without what a TV has no part for (files, a microphone).
    pub(super) fn menu_options(&self, page: HostMenuPage, host: &Host) -> Vec<HostOption> {
        let mut options = page.options(host);
        if page == HostMenuPage::Manage
            && self.screen == Screen::Hosts
            && !host.record.unique_id.is_empty()
        {
            options.insert(
                2,
                if !self.in_library(host) {
                    HostOption::UnhideDevice
                } else {
                    HostOption::HideDevice
                },
            );
        }
        if page == HostMenuPage::Power
            && !self.tv
            && self.local_sleep_offer().is_some()
            && host.sleep_option() == Some(Ok(()))
            && let Some(pos) = options.iter().position(|o| *o == HostOption::Sleep)
        {
            options.insert(pos + 1, HostOption::SleepBoth);
        }
        if self.tv {
            options.retain(|o| !matches!(o, HostOption::Files | HostOption::MicOnly));
        }
        if self.tv || !crate::device::HAS_USB_DEVICES {
            options.retain(|o| *o != HostOption::UsbDevices);
        }
        options
    }
}

/// A missing permission is explained once for Sleep/Hibernate and once for
/// Restart/Shut down. A PC that offers none of these has no Power page.
fn power_options(host: &Host) -> Vec<HostOption> {
    let mut options = Vec::new();
    if host.sleep_option().is_some() {
        options.push(HostOption::Sleep);
    }
    if host
        .pc_power_option(PcPower::Hibernate)
        .is_some_and(|o| o.is_ok() || host.sleep_option().is_none())
    {
        options.push(HostOption::HibernatePc);
    }
    if host.pc_power_option(PcPower::Restart).is_some() {
        options.push(HostOption::RestartPc);
    }
    if host
        .pc_power_option(PcPower::ShutDown)
        .is_some_and(|o| o.is_ok() || host.pc_power_option(PcPower::Restart).is_none())
    {
        options.push(HostOption::ShutDownPc);
    }
    options.sort_by_key(|o| o.blocked(host).is_some());
    options
}

/// Quick actions for this PC. Lead with recovery while it is unreachable,
/// keeping its saved library and connection details available.
pub fn host_options(host: &Host) -> Vec<HostOption> {
    let mut options = Vec::new();
    let online = host.reach == Reach::Online;
    let running =
        online && host.paired() && library::has_list_access(host) && host.running_app().is_some();
    if !online {
        if host.record.can_wake() {
            options.push(HostOption::Wake);
        }
        options.push(HostOption::CheckAgain);
    }
    if host.paired() {
        if running && resume_target(host).is_some() {
            options.push(HostOption::Resume);
        }
        options.push(HostOption::OpenLibrary);
    } else {
        if online {
            options.push(HostOption::Pair);
            if host.info.as_ref().is_some_and(|i| {
                i.capabilities
                    .has(nightjar_policy::http::Feature::OtpPairing)
            }) {
                options.push(HostOption::PairOtp);
            }
        }
        options.push(HostOption::PairingHelp);
    }
    options.push(HostOption::Settings);
    if !online {
        options.push(HostOption::Details);
    }
    if online
        && host.paired()
        && let Some(info) = &host.info
    {
        use nightjar_policy::http::Feature;
        if crate::device::HAS_MICROPHONE && info.capabilities.has(Feature::MicOnly) {
            options.push(HostOption::MicOnly);
        }
        if info.capabilities.has(Feature::SpeakersOnly) {
            options.push(HostOption::SpeakersOnly);
        }
    }
    if crate::device::HAS_FILES && files::offers_files(host) {
        options.push(HostOption::Files);
    }
    if host.usb_state().is_some() {
        options.push(HostOption::UsbDevices);
    }
    if host.pair_another_option().is_some() {
        options.push(HostOption::PairAnother);
    }
    options.push(HostOption::Manage);
    if !power_options(host).is_empty() {
        options.push(HostOption::Power);
    }
    if running && host.can_quit_running() {
        options.push(HostOption::QuitApp);
    }
    options
}

/// The option that selecting the PC's card does ([`host_clicked`]): its row shows Enter.
pub fn enter_option(host: &Host, quick_resume: bool) -> HostOption {
    if running_entry(host).is_some()
        && host.paired()
        && nightjar_policy::launch::resumes_on_pc_tap(quick_resume, true)
    {
        HostOption::Resume
    } else if host.paired() {
        HostOption::OpenLibrary
    } else if host.reach != Reach::Online {
        HostOption::CheckAgain
    } else {
        HostOption::Pair
    }
}

/// Which game a game menu is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GameTarget {
    /// A game of a PC's native library (Home, All games): `app` is its library id.
    /// `favourite` when opened on the Favourites row, where Delete takes the star off.
    Library { app: u32, favourite: bool },
    /// An entry of a PC's classic app list (its library page): `app` is the app id.
    Classic { app: i32 },
}

/// What a game menu offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameAction {
    /// The game's page (what selecting a library cover does).
    Open,
    Play,
    Resume,
    /// Choose the monitor of the PC, then play.
    PlayOn,
    End,
    Star,
    Unstar,
    /// Off Home and All games on this device.
    Hide,
    Unhide,
    Settings,
    /// The PC's own library page.
    Library,
    /// Make this game the one "When Nightjar opens" starts.
    OpenOnStart,
    /// It is that game: back to the PCs.
    StopOpenOnStart,
    /// Copy a link that opens its page.
    CopyLink,
    /// Another cover for it on this device.
    Picture,
}

impl GameAction {
    pub fn row(self, enter: bool, delete: bool) -> MenuRow {
        let (icon, label) = match self {
            Self::Open => (Icon::Info, en("Game details")),
            Self::Play => (Icon::Play, en("Play")),
            Self::Resume => (Icon::Play, en("Resume")),
            Self::PlayOn => (Icon::Monitor, en("Play on monitor…")),
            Self::End => (Icon::Power, en("Quit game")),
            Self::Star => (Icon::Star, en("Add to favourites")),
            Self::Unstar => (Icon::StarOff, en("Remove from favourites")),
            Self::Hide => (Icon::EyeOff, en("Hide game")),
            Self::Unhide => (Icon::Eye, en("Show game")),
            Self::Settings => (Icon::Sliders, en("Game settings")),
            Self::Library => (Icon::Grid, en("Open library")),
            Self::OpenOnStart => (Icon::Play, en("Open when Nightjar starts")),
            Self::StopOpenOnStart => (Icon::Stop, en("Stop opening this when Nightjar starts")),
            Self::CopyLink if cfg!(target_os = "ios") => (Icon::Link, en("Share")),
            Self::CopyLink => (Icon::Link, en("Copy link")),
            Self::Picture => (Icon::Picture, en("Choose picture")),
        };
        let hint = if enter {
            Some(en("Enter"))
        } else if delete {
            Some(en("Del"))
        } else {
            None
        };
        MenuRow {
            icon,
            label,
            hint,
            destructive: self == Self::End,
            blocked: None,
            submenu: None,
        }
    }
}

/// A caller without List or View is told that its stream moved, not where to.
pub(super) fn now_playing_title(device: &str) -> String {
    if device.is_empty() {
        tr("Now playing on another device").into()
    } else {
        trf("Now playing on {}", &[&device])
    }
}

/// Per-frame state threaded through dialog drawing helpers.
pub(super) struct DialogFlow {
    pub(super) close: bool,
    pub(super) next: Option<Dialog>,
    pub(super) leave: Option<Screen>,
    pub(super) focus_first: bool,
    pub(super) focused: bool,
    pub(super) bitrate_kbps: u32,
    pub(super) keys_on_screen: bool,
}

impl Launcher {
    pub(super) fn dialogs(
        &mut self,
        ctx: &egui::Context,
        view: &View<'_>,
        commands: &mut Vec<Command>,
    ) {
        // Release input and the sheet's contents immediately. Only its dimming
        // layer fades out, so a dismissed pairing PIN never lingers on screen.
        let dim = spring::glide(
            ctx,
            Id::unique("sheet-dim"),
            f32::from(self.centered_dialog()),
        );
        if matches!(self.dialog, Dialog::None) {
            self.picture_again();
        }
        if matches!(self.dialog, Dialog::None) {
            if dim > 0.0 {
                let layer = egui::LayerId::new(egui::Order::Foreground, Id::unique("sheet-out"));
                ctx.layer_painter(layer).rect_filled(
                    ctx.content_rect(),
                    0.0,
                    dialog_scrim().gamma_multiply(dim),
                );
            }
            if self.next_queued() {
                ctx.request_repaint();
            }
            return;
        }
        let tested = match &self.dialog {
            Dialog::ConnectionTest { host, .. } => Some(*host),
            _ => None,
        };
        let mut flow = DialogFlow {
            close: false,
            next: None,
            leave: None,
            focus_first: self.focus_dialog,
            focused: false,
            bitrate_kbps: self.stream_bitrate_kbps(view.hosts, tested),
            keys_on_screen: self.wants_text_pad(),
        };
        let mut dialog = std::mem::replace(&mut self.dialog, Dialog::None);
        if matches!(dialog, Dialog::ColorLut) {
            self.draw_color_lut_dialog(ctx, commands, &mut flow);
        } else if !matches!(dialog, Dialog::ConnectFailed { .. }) {
            let _ = self.draw_host_dialog(ctx, view, commands, &mut dialog, &mut flow)
                || self.draw_pair_dialog(ctx, view, commands, &mut dialog, &mut flow)
                || self.draw_backup_dialog(ctx, commands, &mut dialog, &mut flow)
                || self.draw_picture_dialog(ctx, view, commands, &mut dialog, &mut flow)
                || self.draw_session_dialog(ctx, view, commands, &mut dialog, &mut flow);
        }
        self.dialog = dialog;
        if flow.focused {
            self.focus_dialog = false;
        }
        if let Some(dialog) = flow.next {
            self.dialog = dialog;
            self.focus_dialog = true;
        } else if flow.close {
            // The card goes away with the PC, so only then is there nothing to give focus back
            // to; Cancel keeps it.
            if matches!(self.dialog, Dialog::ConfirmRemove { .. })
                && commands.iter().any(|c| matches!(c, Command::Remove(_)))
            {
                self.focused_key = None;
            }
            self.close_dialog();
        }
        if let Some(to) = flow.leave {
            self.leave_for(to, commands);
        }
    }

    /// Whether the stream hotkey dialog is waiting for keys.
    pub fn recording_hotkey(&self) -> bool {
        matches!(self.dialog, Dialog::StreamHotkey { .. })
    }

    /// A key pressed while the stream hotkey dialog records, straight from SDL: before the
    /// window's own F11 and F12, and for every key, where egui has no event for F3 to F9, Shift
    /// with a digit, most punctuation or the numpad. Escape alone cancels, a modifier alone waits,
    /// an arrow or Enter alone moves in the dialog ([`moves_in_hotkey_dialog`]), another key alone
    /// gets Ctrl+Alt+Shift; anything else is saved or its refusal shown. Returns the
    /// command to save the change.
    pub fn hotkey_input(&mut self, input: crate::platform_hooks::HotkeyInput) -> Option<Command> {
        use crate::platform_hooks::HotkeyInput;
        let Dialog::StreamHotkey { id, error } = &mut self.dialog else {
            return None;
        };
        let keys = match input {
            HotkeyInput::Cancel => {
                self.close_dialog();
                return None;
            }
            HotkeyInput::Navigate | HotkeyInput::ModifierOnly => return None,
            HotkeyInput::Unsupported { name } => {
                *error = Some(trf("Unsupported key: {}", &[&name]));
                return None;
            }
            HotkeyInput::Recorded(keys) => keys,
        };
        match crate::shortcuts::record_hotkey(id, &keys) {
            Ok(()) => {
                self.close_dialog();
                Some(Command::SaveHotkeys)
            }
            Err(message) => {
                *error = Some(message);
                None
            }
        }
    }

    /// Closes the dialog. Those opened from a PC's card or a page's row give focus back to it, the
    /// rest to the screen's first item.
    pub(super) fn close_dialog(&mut self) {
        if let Dialog::NewClips { host, .. } = self.dialog {
            self.dvr_clips.forget_share(host);
        }
        if matches!(self.dialog, Dialog::HostOptions { .. })
            && let Some(opener) = self.host_menu_page.opener()
        {
            self.host_menu_page = HostMenuPage::Main(Some(opener));
            self.focus_dialog = true;
            return;
        }
        // Back from its search page.
        if let Dialog::Picture(choice) = &mut self.dialog
            && choice.leave_search()
        {
            self.focus_dialog = true;
            return;
        }
        let settings_row = match self.dialog {
            Dialog::ConfirmStreamReset if self.settings_view.presets.lands_on_undo() => {
                Some("preset-undo")
            }
            Dialog::ConfirmStreamReset => Some(settings::STREAM_RESET_LINK),
            Dialog::ConfirmPreset(preset) => Some(settings::preset_key(preset)),
            Dialog::ColorLut => Some(settings::COLOR_LUT_LINK),
            Dialog::BackupSave { .. } => Some("backup_and_sync"),
            Dialog::BackupOpen { .. } | Dialog::BackupReview { .. } => Some("backup_restore"),
            Dialog::NetworkTest { calibrate, .. } => Some(if calibrate {
                settings::PACE_TEST_LINK
            } else {
                settings::CONNECTION_TEST_LINK
            }),
            Dialog::ConnectionTest { .. } => Some(settings::CONNECTION_TEST_LINK),
            _ => None,
        };
        if let Some(key) = settings_row
            && matches!(
                self.screen,
                Screen::Settings
                    | Screen::HostSettings(_)
                    | Screen::AppSettings(_)
                    | Screen::ProfileSettings(_)
            )
        {
            // Treat returning from this prompt like a settings subpage. Initial screen focus
            // would clear the search, collapse previews and jump to the first row.
            self.dialog = Dialog::None;
            self.focus_dialog = false;
            self.restore_key = Some(key.to_owned());
            return;
        }
        let from_item = matches!(
            self.dialog,
            Dialog::HostOptions { .. }
                | Dialog::PcSheet { .. }
                | Dialog::GameMenu { .. }
                | Dialog::GameProfile { .. }
                | Dialog::MonitorMenu { .. }
                | Dialog::Rename { .. }
                | Dialog::ConfirmRemove { .. }
                | Dialog::ConfirmUnpair { .. }
                | Dialog::ConfirmSleep { .. }
                | Dialog::ConfirmPcPower { .. }
                | Dialog::ConfirmUpdate { .. }
                | Dialog::ConfirmUsbSetup { .. }
                | Dialog::PairRequests { .. }
                | Dialog::ApprovePairing { .. }
                | Dialog::Otp { .. }
                | Dialog::AddHost { .. }
                | Dialog::FromMoonlight
                | Dialog::Pairing { .. }
                | Dialog::PairError { .. }
                | Dialog::PairingHelp
                | Dialog::HomeView
                | Dialog::ListView { .. }
                | Dialog::ConfirmExit
                | Dialog::ConfirmPower(_)
                | Dialog::HubConflict { .. }
                | Dialog::WakeAddresses { .. }
                | Dialog::Shortcut { .. }
                | Dialog::DeleteShortcut { .. }
                | Dialog::StreamHotkey { .. }
                | Dialog::ProfileName { .. }
                | Dialog::DeleteProfile { .. }
                | Dialog::Picture(_)
        ) || self.focused_key.as_deref() == Some(super::game::QUIT);
        self.dialog = Dialog::None;
        self.focus_dialog = false;
        // The first item takes the focus where the one it came from has gone (a deleted profile).
        self.focus_screen = true;
        if let Some(key) = self.focused_key.clone().filter(|_| from_item) {
            self.restore_key = Some(key);
        }
    }

    /// Acts on an entry of a PC's options; a dialog to ask first is returned.
    pub(super) fn choose_host_option(
        &mut self,
        host: &Host,
        option: HostOption,
        commands: &mut Vec<Command>,
    ) -> Option<Dialog> {
        let id = host.id;
        let name = host.display_name().to_owned();
        match option {
            HostOption::Manage | HostOption::Power | HostOption::Back => {
                self.host_menu_page = match option {
                    HostOption::Manage => HostMenuPage::Manage,
                    HostOption::Power => HostMenuPage::Power,
                    _ => HostMenuPage::Main(self.host_menu_page.opener()),
                };
                return Some(Dialog::HostOptions { host: id });
            }
            HostOption::OpenLibrary => commands.push(Command::OpenApps(id)),
            HostOption::Resume => {
                if let Some(app) = resume_target(host) {
                    commands.push(Command::Launch {
                        host: id,
                        app,
                        resume: true,
                    });
                }
            }
            HostOption::QuitApp => {
                return Some(Dialog::ConfirmQuit {
                    host: id,
                    start: None,
                    running: running_name(host),
                    resume: None,
                    named: host.running_app(),
                });
            }
            HostOption::Pair | HostOption::PairOtp => {
                if !host_options(host).contains(&option) {
                    return None;
                }
                if option == HostOption::PairOtp {
                    return Some(Dialog::Otp {
                        host: id,
                        pin: String::new(),
                        passphrase: String::new(),
                        error: None,
                    });
                }
                commands.push(Command::Pair(id));
            }
            HostOption::Wake => {
                if host.reach != Reach::Online && self.can_wake(host) {
                    commands.push(Command::Wake(id));
                }
            }
            HostOption::Sleep | HostOption::SleepBoth => {
                let both = option == HostOption::SleepBoth;
                if host.sleep_option() == Some(Ok(()))
                    && (!both || self.local_sleep_offer().is_some())
                {
                    self.sleep_asks += 1;
                    let ask = self.sleep_asks;
                    commands.push(Command::SleepOffer { host: id, ask });
                    return Some(Dialog::ConfirmSleep {
                        host: id,
                        ask,
                        name,
                        offer: None,
                        both,
                    });
                }
            }
            HostOption::HibernatePc | HostOption::RestartPc | HostOption::ShutDownPc => {
                let action = match option {
                    HostOption::HibernatePc => PcPower::Hibernate,
                    HostOption::RestartPc => PcPower::Restart,
                    _ => PcPower::ShutDown,
                };
                if host.pc_power_option(action) == Some(Ok(())) {
                    self.sleep_asks += 1;
                    let ask = self.sleep_asks;
                    commands.push(Command::PcPowerOffer {
                        host: id,
                        ask,
                        action,
                    });
                    return Some(Dialog::ConfirmPcPower {
                        host: id,
                        ask,
                        name,
                        action,
                        offer: None,
                    });
                }
            }
            HostOption::UpdateHost => {
                if let Some(version) = host.update_offer() {
                    return Some(Dialog::ConfirmUpdate {
                        host: id,
                        name,
                        version: version.to_owned(),
                    });
                }
            }
            HostOption::PairAnother => {
                if host.may_approve_pairing() {
                    return Some(Dialog::PairRequests { only: Some(id) });
                }
            }
            HostOption::Files => {
                if let Some(save) = self.screen.save_command() {
                    commands.push(save);
                }
                commands.push(Command::OpenFiles(id));
            }
            HostOption::Settings => {
                if let Some(save) = self.screen.save_command() {
                    commands.push(save);
                }
                commands.push(Command::HostSettings(id));
            }
            HostOption::UsbDevices => {
                if let Some(save) = self.screen.save_command() {
                    commands.push(save);
                }
                commands.push(Command::LookAtUsb);
                self.open(Screen::UsbDevices(id));
            }
            HostOption::Details => self.open(Screen::HostDetails(id)),
            HostOption::HideDevice | HostOption::UnhideDevice => {
                commands.push(Command::SetDeviceHidden {
                    key: host.record.unique_id.clone(),
                    hidden: option == HostOption::HideDevice,
                });
            }
            HostOption::Rename => {
                return Some(Dialog::Rename {
                    host: id,
                    text: host.rename_prefill().to_owned(),
                });
            }
            HostOption::Unpair => return Some(Dialog::ConfirmUnpair { host: id, name }),
            HostOption::PairingHelp => return Some(Dialog::PairingHelp),
            HostOption::CheckAgain => {
                if !host.checking {
                    commands.push(Command::Refresh(id));
                }
            }
            HostOption::Remove => return Some(Dialog::ConfirmRemove { host: id, name }),
            HostOption::MicOnly => commands.push(Command::MicOnly { host: id }),
            HostOption::SpeakersOnly => commands.push(Command::SpeakersOnly { host: id }),
        }
        None
    }

    /// Re-evaluate the exact title on this PC before offering or confirming Quit.
    pub(super) fn end_game_prompt(&self, host: &Host, target: GameTarget) -> Option<Dialog> {
        let GameTarget::Library { app, .. } = target else {
            return None;
        };
        if !host.paired() || host.reach != Reach::Online || host.native.acting {
            return None;
        }
        let game = host.library()?.games.iter().find(|g| g.app_id == app)?;
        let state = self.play_state(host, &Source::of(host), game);
        (state.detail.end != EndAction::None).then(|| Self::end_prompt(host, game, &state))
    }

    /// Acts on an entry of a game's menu; a dialog to ask first is returned.
    pub(super) fn choose_game_action(
        &mut self,
        host: &Host,
        game: GameTarget,
        action: GameAction,
        commands: &mut Vec<Command>,
    ) -> Option<Dialog> {
        let id = host.id;
        match (action, game) {
            (GameAction::Open, GameTarget::Library { app, .. }) => {
                self.open(Screen::Game { host: id, app })
            }
            (GameAction::Star | GameAction::Unstar, GameTarget::Library { app, .. }) => {
                let sources: Vec<Source> = std::iter::once(Source::of(host)).collect();
                // From the library, else the stored star of a favourite whose library is not known.
                let star = console::favourite_for(&sources, id, app)
                    .or_else(|| stored_favourite(host, app, &self.favourites).cloned());
                if let Some(star) = star {
                    commands.push(Command::ToggleFavourite(star));
                }
            }
            (GameAction::End, _) => return self.end_game_prompt(host, game),
            (GameAction::PlayOn, _) => {
                return Some(Dialog::MonitorMenu {
                    host: id,
                    game,
                    play: true,
                });
            }
            (GameAction::Library, _) => commands.push(Command::OpenApps(id)),
            (GameAction::OpenOnStart, _) => {
                if let Some(chosen) = open_game_of(host, game, &self.favourites) {
                    commands.push(Command::OpenOnStart(Some(chosen)));
                }
            }
            (GameAction::StopOpenOnStart, _) => commands.push(Command::OpenOnStart(None)),
            (GameAction::CopyLink, _) => {
                if let Some(chosen) = open_game_of(host, game, &self.favourites) {
                    commands.push(Command::CopyPlayLink(chosen));
                }
            }
            (GameAction::Settings, _) => {
                if let Some(app) = classic_of(host, game, &self.favourites) {
                    commands.push(Command::AppSettings {
                        host: id,
                        app: app.clone(),
                    });
                }
            }
            (GameAction::Play | GameAction::Resume, _) => {
                if let Some(app) = classic_of(host, game, &self.favourites) {
                    return self.start_app(host, app, commands);
                }
            }
            (
                GameAction::Open | GameAction::Star | GameAction::Unstar,
                GameTarget::Classic { .. },
            ) => {}
            // The caller has every PC's library, which a title's copies take.
            (GameAction::Hide | GameAction::Unhide | GameAction::Picture, _) => {}
        }
        None
    }

    /// Opens `dialog`, a menu, at `anchor`, with `key` (the card it belongs to) remembered so focus
    /// goes back to that card when it closes.
    pub(super) fn open_menu(&mut self, dialog: Dialog, anchor: Anchor, key: String) {
        self.focused_key = Some(key);
        self.menu_anchor = anchor;
        self.host_menu_page = HostMenuPage::Main(None);
        self.dialog = dialog;
        self.focus_dialog = true;
    }

    /// The PC answered a pairing request. Returns true when this device is now paired and the
    /// PIN dialog was still open. Pairing that was cancelled meanwhile says nothing: a failure
    /// the user walked away from is not shown as an error.
    pub fn pairing_finished(&mut self, host: u64, result: Result<(), String>) -> bool {
        let one_time = match &self.dialog {
            Dialog::Pairing { host: asked, pin } if *asked == host => pin.is_empty(),
            _ => return false,
        };
        match result {
            Ok(()) => {
                // Where the app stays on the page (a TV), the focus goes back to the PC.
                self.close_dialog();
                self.paired_notice = Some(host);
                true
            }
            Err(e) => {
                self.pair_failed(host, e, one_time);
                false
            }
        }
    }

    /// A Sleep PC step came back. The offer fills the confirmation that waits for it, matched by
    /// `ask`: after Cancel and Sleep PC again, the first request's late token (which the second
    /// request has replaced on the PC) is dropped. An offer or failure the user has walked away
    /// from says nothing. The confirmed request's answer is always shown, named after the PC,
    /// and waits for any other dialog the user is in (a PIN, a rename) to close.
    pub fn sleep_answered(
        &mut self,
        host: u64,
        ask: u64,
        name: &str,
        confirmed: bool,
        result: Result<SleepStep, String>,
    ) {
        self.sleep_answered_inner(host, ask, name, confirmed, false, result);
    }

    /// The PC answered a confirmed Sleep both request. `local_started` is true only when this
    /// computer's sleep was actually requested after the PC accepted.
    pub fn sleep_both_answered(
        &mut self,
        host: u64,
        ask: u64,
        name: &str,
        result: Result<SleepStep, String>,
        local_started: bool,
    ) {
        self.sleep_answered_inner(host, ask, name, true, local_started, result);
    }

    fn sleep_answered_inner(
        &mut self,
        host: u64,
        ask: u64,
        name: &str,
        confirmed: bool,
        both_started: bool,
        result: Result<SleepStep, String>,
    ) {
        let waiting = matches!(&self.dialog, Dialog::ConfirmSleep { host: h, ask: a, offer: None, .. } if *h == host && *a == ask);
        if !confirmed && !waiting {
            return;
        }
        match result {
            Ok(SleepStep::Offer { token, at }) => {
                if let Dialog::ConfirmSleep { offer, .. } = &mut self.dialog {
                    *offer = Some((token, at));
                    // The buttons moved: Cancel takes focus again.
                    self.focus_dialog = true;
                }
            }
            Ok(SleepStep::Accepted) if both_started => {
                self.sleep_toast(host, tr("Putting both computers to sleep").to_owned())
            }
            Ok(SleepStep::Accepted) => {
                self.sleep_toast(host, trf("{} is going to sleep", &[&name]))
            }
            Err(e) => self.sleep_message(host, trf("Could not put {} to sleep", &[&name]), e),
        }
    }

    /// A Restart PC or Shut down PC step came back; matched and shown as [`Self::sleep_answered`].
    pub fn pc_power_answered(
        &mut self,
        host: u64,
        ask: u64,
        name: &str,
        action: PcPower,
        confirmed: bool,
        result: Result<PcPowerStep, String>,
    ) {
        let waiting = matches!(&self.dialog, Dialog::ConfirmPcPower { host: h, ask: a, offer: None, .. } if *h == host && *a == ask);
        if !confirmed && !waiting {
            return;
        }
        match (result, action) {
            (
                Ok(PcPowerStep::Offer {
                    token,
                    at,
                    wake_from_off,
                }),
                _,
            ) => {
                if let Dialog::ConfirmPcPower { offer, .. } = &mut self.dialog {
                    *offer = Some((token, at, wake_from_off));
                    self.focus_dialog = true;
                }
            }
            (Ok(PcPowerStep::Accepted), PcPower::Restart) => {
                self.sleep_toast(host, trf("{} is restarting", &[&name]))
            }
            (Ok(PcPowerStep::Accepted), PcPower::ShutDown) => {
                self.sleep_toast(host, trf("{} is shutting down", &[&name]))
            }
            (Ok(PcPowerStep::Accepted), PcPower::Hibernate) => {
                self.sleep_toast(host, trf("{} is hibernating", &[&name]))
            }
            // The PC may still go down: no failure's title.
            (Ok(PcPowerStep::Unconfirmed(said)), PcPower::Restart) => {
                self.sleep_message(host, trf("{} may still restart", &[&name]), said)
            }
            (Ok(PcPowerStep::Unconfirmed(said)), PcPower::ShutDown) => {
                self.sleep_message(host, trf("{} may still shut down", &[&name]), said)
            }
            (Ok(PcPowerStep::Unconfirmed(said)), PcPower::Hibernate) => {
                self.sleep_message(host, trf("{} may still hibernate", &[&name]), said)
            }
            (Err(e), PcPower::Restart) => {
                self.sleep_message(host, trf("Could not restart {}", &[&name]), e)
            }
            (Err(e), PcPower::ShutDown) => {
                self.sleep_message(host, trf("Could not shut down {}", &[&name]), e)
            }
            (Err(e), PcPower::Hibernate) => {
                self.sleep_message(host, trf("Could not hibernate {}", &[&name]), e)
            }
        }
    }

    /// The PC's host update: started, waiting for another device's stream, back on the new
    /// version, or why not.
    /// What the PC said to an approval or a denial. A refusal is in its words, in a dialog; one
    /// that lands after the dialog was left still gets said.
    pub fn pairing_answered(
        &mut self,
        host: u64,
        request: &str,
        name: &str,
        denied: bool,
        result: Result<(), String>,
    ) {
        let asked = matches!(&self.dialog, Dialog::ApprovePairing { host: h, request: r, .. } if *h == host && r == request);
        if asked {
            self.close_dialog();
        }
        match result {
            Ok(()) if denied => {}
            Ok(()) => self.toast(trf("{} is paired", &[&name])),
            Err(reason) => self.notify(trf("{} wants to pair", &[&name]), reason),
        }
    }

    pub fn update_answered(&mut self, host: u64, name: &str, result: Result<UpdateStep, String>) {
        match result {
            Ok(UpdateStep::Started(_)) => self.sleep_toast(host, trf("Updating {}", &[&name])),
            Ok(UpdateStep::Waiting(reason)) => self.sleep_toast(
                host,
                trf("{} The update starts once that stream ends.", &[&reason]),
            ),
            Ok(UpdateStep::Back(version)) => {
                self.sleep_toast(host, trf("{} now runs version {}", &[&name, &version]))
            }
            Err(e) => self.sleep_message(host, trf("Could not update {}", &[&name]), e),
        }
    }

    /// The PC's answer to Set up for USB devices, and once more when an installation is through.
    pub fn usb_setup_answered(
        &mut self,
        host: u64,
        name: &str,
        result: Result<UsbHostState, String>,
    ) {
        if let Dialog::UsbQuestion(question) = &mut self.dialog
            && question.host == host
            && question.stage == usb_devices::Stage::SettingUp
        {
            // The card itself says how it goes on.
            if let Err(why) = result {
                question.stage = usb_devices::Stage::Failed(why);
            }
            return;
        }
        match result {
            Ok(UsbHostState::SettingUp) => {
                self.sleep_toast(host, trf("Setting up USB devices on {}", &[&name]));
            }
            Ok(UsbHostState::NeedsRestart) => self.sleep_message(
                host,
                trf("Restart {} once", &[&name]),
                tr("USB devices work on it after that.").to_owned(),
            ),
            Ok(_) => self.sleep_toast(host, trf("{} is ready for USB devices", &[&name])),
            Err(e) => {
                self.sleep_message(host, trf("Could not set up USB devices on {}", &[&name]), e)
            }
        }
    }

    /// A request the PC took: a notice that asks for nothing, closing only the question it answers.
    pub(super) fn sleep_toast(&mut self, host: u64, text: String) {
        if matches!(&self.dialog, Dialog::ConfirmSleep { host: asked, .. } | Dialog::ConfirmPcPower { host: asked, .. } if *asked == host)
        {
            self.close_dialog();
        }
        self.toast(text);
    }

    /// Shows a Sleep PC answer now when it replaces nothing but its own dialog, else after the
    /// dialog the user is in.
    pub(super) fn sleep_message(&mut self, host: u64, title: String, body: String) {
        match &self.dialog {
            Dialog::None => self.message(title, body),
            Dialog::ConfirmSleep { host: asked, .. }
            | Dialog::ConfirmPcPower { host: asked, .. }
                if *asked == host =>
            {
                self.message(title, body)
            }
            _ => self.queued.push_back(Dialog::Message { title, body }),
        }
    }

    /// Whether text fields get [`text_pad`]: a controller is in the hand and the system shows no
    /// keyboard on screen.
    pub(super) fn wants_text_pad(&self) -> bool {
        !self.screen_keyboard
            && matches!(self.input_source, crate::input_source::InputSource::Pad(_))
    }

    /// The bitrate a stream to PC `host` asks for, worked out as a launch does: the profile in use,
    /// then the PC's own settings. The one set, else the default for their size and rate (1080p
    /// and 60 when they follow the screen).
    pub(super) fn stream_bitrate_kbps(&self, hosts: &Hosts, host: Option<u64>) -> u32 {
        let mut s = self
            .profiles
            .settings(&self.settings, self.network.kind(&self.profiles.home_wifi));
        if let Some(host) = host.and_then(|id| hosts.get(id)) {
            s = host.record.settings(&s);
        }
        crate::stream_types::stream_mode(&s, self.display).3
    }

    /// Shows why pairing failed, with a way to try again.
    pub fn pair_failed(&mut self, host: u64, body: impl Into<String>, one_time: bool) {
        self.dialog = Dialog::PairError {
            host,
            body: body.into(),
            one_time,
        };
        self.focus_dialog = true;
    }
}

mod backup_dialogs;
pub(super) mod error_details;
mod host_dialogs;
mod menus;
mod monitor_menu;
mod pair_dialogs;
pub(super) mod pairing_panel;
mod parts;
mod picture_dialog;
mod session_dialogs;
mod shortcut_combo;

#[cfg(test)]
pub(super) use menus::menu_fill;
#[cfg(test)]
pub use menus::place;
pub use menus::{Anchor, MenuOutcome, MenuRow, pc_sheet};
pub(super) use menus::{
    ChoiceSearch, SheetChoice, approve_dialog, choice_sheet, classic_of, game_menu, hide_keys_of,
    hover_takes_focus, open_game_of, open_on_start_action, short_device_name, waking,
};
use menus::{
    PIN_LENGTH, PopoverOptions, invite_ends_in, next_of, pin_pad, pin_pad_len, popover,
    short_window, stored_favourite,
};
use monitor_menu::monitor_sheet;
use parts::{asking_line, choice_row, name_dialog, two_rows, waiting_line, waiting_width};
pub(super) use parts::{
    dialog_buttons, dialog_field, dialog_title, fit_width, ring_shapes, waiting_row,
};
pub(super) use picture_dialog::picture_of;
