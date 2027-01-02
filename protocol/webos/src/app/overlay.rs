//! Stream overlay state and rendering: performance HUD, toasts, launch curtain scene, and
//! Control Center pages (grid, shortcuts editor, PC commands, Stream Doctor, guests, audio).

use std::time::Instant;

use egui::{Align2, vec2};
use nightjar_desktop_config::strings::{en, tr, trf};
use nightjar_desktop_ui::glyphs::Icon;
use nightjar_desktop_ui::input_source::InputSource;
use nightjar_desktop_ui::menu_style;
use nightjar_desktop_ui::session_page::HostExit;
use nightjar_desktop_ui::stream_menu::{self, Chosen, Leave};
use nightjar_desktop_ui::stream_overlay_widgets::{
    bitrate_label, bitrate_on_line, bitrate_slider, take_pending_bitrate_slider,
};
use nightjar_desktop_ui::theme;
use nightjar_desktop_ui::ui::control_center as center;
use nightjar_desktop_ui::ui::control_center_cards as cards;
use nightjar_desktop_ui::ui::frame_generation::Control;
use nightjar_desktop_ui::ui::players;
use nightjar_desktop_ui::ui::{numpad, stream_hud};
use nightjar_policy::control_center::{Gates, Module, Surface};
use nightjar_policy::http::AppRole;
use nightjar_policy::overlay::Health;
use nightjar_policy::stream_menu::Cell;

use super::App;
use super::session::stream_controls_hint;

/// What the player changed on the tuning line since it came up, each as it stood before: Undo sets that back,
/// and nothing that the PC changed, or told of only later.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Edits {
    kbps: Option<u32>,
    /// Whether the PC generated frames.
    frames: Option<bool>,
}

impl Edits {
    /// The player moved the bitrate from `before` to `now`: no change once it is back where it began.
    fn note_bitrate(&mut self, before: u32, now: u32) {
        let first = self.kbps.unwrap_or(before);
        self.kbps = (first != now).then_some(first);
    }

    /// Those that still make a difference and can be set back now.
    fn left(self, kbps: u32, pc: &Control) -> Self {
        Self {
            kbps: self.kbps.filter(|before| *before != kbps),
            frames: self.frames.filter(|before| pc.turned(*before).is_some()),
        }
    }
}

const BITRATE: &str = "bitrate";
const FRAME_GENERATION: &str = "frame_generation";

/// The Control Center's page during a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MenuPage {
    Grid,
    Confirm(HostExit),
    /// Disconnect would also quit the game: asked about first.
    ConfirmDisconnect,
    /// The saved key shortcuts, to send one to the PC.
    Shortcuts,
    /// A shortcut being added or changed (`Overlay::draft`).
    Editor,
    /// The commands the PC offers, and one asked about before it runs.
    Commands,
    ConfirmCommand(usize),
    /// The Stream Doctor's card: why the stream stutters, and what to do.
    Doctor,
}

/// What a stream shows over its picture, from the settings it started with: the PC's and the game's
/// own over the main ones.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct StreamShows {
    pub(super) overlay: bool,
    pub(super) overlay_opacity: u32,
    pub(super) overlay_size: u32,
    pub(super) hide_warnings: bool,
}

impl StreamShows {
    pub(super) fn of(settings: &nightjar_desktop_config::config::Settings) -> Self {
        Self {
            overlay: settings.overlay,
            overlay_opacity: settings.overlay_panel_opacity,
            overlay_size: settings.overlay_size,
            hide_warnings: settings.hide_connection_warnings,
        }
    }
}

impl MenuPage {
    /// Where Back leads: the page this one was opened from, or out of the Control Center.
    pub(super) fn back(self) -> Option<MenuPage> {
        match self {
            MenuPage::Grid => None,
            MenuPage::Editor => Some(MenuPage::Shortcuts),
            MenuPage::ConfirmCommand(_) => Some(MenuPage::Commands),
            _ => Some(MenuPage::Grid),
        }
    }
}

pub(super) struct Overlay {
    pub(super) open: bool,
    pub(super) pointer: super::input::PointerHide,
    pub(super) center: center::State,
    pub(super) page: MenuPage,
    /// Focus the page's first control on the next frame (just opened or changed).
    pub(super) focus_first: bool,
    /// Last focused widget in the Control Center scroll area, so scrolling follows remote/pad focus.
    pub(super) menu_focus: Option<egui::Id>,
    /// LT/RT trigger hysteresis for stepping Control Center tabs.
    pub(super) triggers: crate::input::Triggers,
    pub(super) toast: Option<(String, Instant)>,
    pub(super) stats: Vec<(String, String)>,
    /// How the stream stands and its frame rate and delay, for the Control Center's pill.
    pub(super) standing: Option<(Health, String)>,
    /// What the player changed on the tuning line, for Undo.
    pub(super) edits: Edits,
    pub(super) sample: Option<(Instant, u64, u64)>,
    pub(super) timing: crate::media::Timing,
    pub(super) telemetry: Option<Box<crate::telemetry::Display>>,
    pub(super) poor: bool,
    /// The TV takes no frames, as last drawn (`MediaShared::stalled`).
    pub(super) stalled: bool,
    /// The bitrate the Picture card's slider shows, and a change on its way to the PC.
    pub(super) bitrate_kbps: u32,
    pub(super) bitrate_busy: bool,
    pub(super) rates: crate::extras::Rates,
    /// The player moved the slider: the bitrate on its way is the player's, not the Doctor's.
    pub(super) bitrate_by_hand: bool,
    /// Under a bitrate the player set: what the next stream starts with, in kbps.
    pub(super) next_start_kbps: Option<u32>,
    /// One shortcut on the stream's input queue, including keys still owed a release.
    pub(super) shortcut_held: Option<nightjar_core::input::shortcuts::Playback>,
    /// What the stream measured once a second, for the Stream Doctor.
    pub(super) health: nightjar_policy::health::StreamHealth,
    /// The same ticks over the whole stream, for the stream tips on Home.
    pub(super) tips: nightjar_policy::advice::Meter,
    pub(super) large: nightjar_policy::advice::LargePictures,
    pub(super) started: Instant,
    /// Consecutive 1-second ticks after startup grace where the TV decoder fell behind.
    pub(super) decoder_behind_ticks: u8,
    /// Once-per-stream guard for the live TV decoder warning toast (Rubylight #248).
    pub(super) decoder_behind_warned: bool,
    /// The bitrate before the Doctor's step down, for its Undo.
    pub(super) doctor_undo_kbps: Option<u32>,
    pub(super) auto_trial: nightjar_policy::health::BitrateTrial,
    pub(super) tried: bool,
    pub(super) reduction_announced: bool,
    /// The shortcut the Editor page writes.
    pub(super) draft: stream_menu::Draft,
    pub(super) health_drops: u64,
    pub(super) health_loss: nightjar_policy::stats::LossWindow,
    /// The launch curtain while it is down: the PC's desktop stays hidden until the game is in front.
    pub(super) curtain: Option<nightjar_policy::launch_curtain::Curtain>,
    /// The launcher's stage snapshot while Showcase's launch curtain is down.
    pub(super) curtain_kept: Option<nightjar_desktop_ui::ui::KeptStart>,
    /// The host lifts its own curtain when told (`dismiss_launch_curtain`).
    pub(super) curtain_native: bool,
    pub(super) suspend: crate::extras::QuickSuspend,
    pub(super) replay: crate::extras::InstantReplay,
    pub(super) host_audio: crate::extras::HostAudio,
    /// Generated frames of the running game.
    pub(super) frame_generation: nightjar_desktop_ui::ui::frame_generation::Control,
    /// Controller settings was chosen once: the page says the stream ends before it leaves for them.
    pub(super) settings_asked: bool,
    pub(super) guests: crate::guests::Guests,
    /// What the PC knows of this stream.
    pub(super) doctor: crate::doctor::Doctor,
    /// A join request came in: the Guests page opens on the next frame.
    pub(super) select_guests: bool,
}

impl Default for Overlay {
    fn default() -> Self {
        Self {
            open: false,
            pointer: Default::default(),
            center: center::State::default(),
            page: MenuPage::Grid,
            focus_first: true,
            menu_focus: None,
            triggers: crate::input::Triggers::default(),
            toast: None,
            stats: Vec::new(),
            standing: None,
            edits: Edits::default(),
            sample: None,
            timing: crate::media::Timing::default(),
            telemetry: None,
            poor: false,
            stalled: false,
            bitrate_kbps: 0,
            bitrate_busy: false,
            rates: crate::extras::Rates::default(),
            bitrate_by_hand: false,
            next_start_kbps: None,
            shortcut_held: None,
            health: nightjar_policy::health::StreamHealth::default(),
            tips: nightjar_policy::advice::Meter::default(),
            large: nightjar_policy::advice::LargePictures::default(),
            started: Instant::now(),
            decoder_behind_ticks: 0,
            decoder_behind_warned: false,
            doctor_undo_kbps: None,
            auto_trial: nightjar_policy::health::BitrateTrial::default(),
            tried: false,
            reduction_announced: false,
            draft: stream_menu::Draft::default(),
            health_drops: 0,
            health_loss: nightjar_policy::stats::LossWindow::default(),
            curtain: None,
            curtain_kept: None,
            curtain_native: false,
            suspend: crate::extras::QuickSuspend::default(),
            replay: crate::extras::InstantReplay::default(),
            host_audio: crate::extras::HostAudio::default(),
            frame_generation: Default::default(),
            settings_asked: false,
            guests: crate::guests::Guests::default(),
            doctor: crate::doctor::Doctor::default(),
            select_guests: false,
        }
    }
}

impl Overlay {
    /// The page was just opened or left: the focus goes back to what opened it on the Control Center, and is
    /// free on any other page, for that page's first control. What had it is gone, and would keep it unseen.
    fn refocus(&mut self, ctx: &egui::Context) {
        if !std::mem::take(&mut self.focus_first) {
            return;
        }
        if self.page == MenuPage::Grid {
            self.center.restore_focus(ctx);
        } else {
            ctx.memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(egui::Id::NULL)));
        }
    }

    /// The bitrate to send where the slider was left within the moment it waits for another step.
    fn unsent_bitrate(&mut self, ctx: &egui::Context) -> Option<u32> {
        take_pending_bitrate_slider(ctx).then(|| {
            self.bitrate_by_hand = true;
            self.bitrate_kbps
        })
    }

    /// Both the remote and a controller send Back here. Only Back at the root closes the menu.
    pub(super) fn back(&mut self, ctx: &egui::Context) -> bool {
        if numpad::dismiss(ctx) {
            return true;
        }
        match self.page.back() {
            // From a module to More or the row, and from the row to the stream.
            None => self.center.back(ctx),
            Some(page) => {
                self.page = page;
                self.focus_first = true;
                true
            }
        }
    }

    /// Closes the Control Center. Answers the bitrate that is still to be sent, if any.
    pub(super) fn close(&mut self, ctx: &egui::Context) -> Option<u32> {
        numpad::clear(ctx);
        self.open = false;
        self.center.closed();
        self.page = MenuPage::Grid;
        self.menu_focus = None;
        self.edits = Edits::default();
        self.unsent_bitrate(ctx)
    }
}

impl<'a> App<'a> {
    /// The launch curtain over the PC's desktop while the game starts.
    pub(super) fn draw_curtain(&mut self, ui: &mut egui::Ui) {
        let (Some(running), Some(c)) = (&self.running, self.overlay.curtain.as_ref()) else {
            return;
        };
        if !c.down() {
            return;
        }
        let (host_id, app_id) = self
            .running_launch
            .map_or((0, 0), |spec| (spec.host, spec.app));
        let host = self.model.get(host_id);
        let pc = host.map_or_else(String::new, |h| h.display_name().to_owned());
        let view = c.view();
        let swap = self.pads.swap_face_buttons();
        let go_hint = self.input_source.go(swap);
        let cancel_hint = self.input_source.back(swap);
        let kept = self.overlay.curtain_kept.as_ref();
        let pressed = nightjar_desktop_ui::ui::launch_curtain::show(
            ui,
            &nightjar_desktop_ui::ui::launch_curtain::Scene {
                game: &running.app_name,
                pc: &pc,
                host_id,
                app_id,
                art: host.and_then(|h| h.art.get(&app_id)),
                kept,
                wide: host.and_then(|h| h.hero_art.get(&app_id)),
                view: &view,
                go_hint: &go_hint,
                cancel_hint: &cancel_hint,
            },
        );
        match pressed {
            Some(nightjar_desktop_ui::ui::launch_curtain::Pressed::ShowScreen) => {
                self.curtain_show_screen()
            }
            Some(nightjar_desktop_ui::ui::launch_curtain::Pressed::Cancel) => self.curtain_cancel(),
            None => {}
        }
    }

    pub(super) fn draw_overlay(&mut self, ctx: &egui::Context) {
        let Some(running) = &self.running else {
            return;
        };
        let title = running.app_name.clone();
        let line = format!(
            "{}×{} · {} fps · {}",
            running.width, running.height, running.fps, running.codec
        );
        let runtime_bitrate = running.runtime_bitrate;
        let set_kbps = running.bitrate_kbps;
        let commands: Vec<String> = running.server_commands.clone();
        if self.stream_shows.overlay && !self.overlay.stats.is_empty() {
            stream_hud::stats(
                ctx,
                Align2::LEFT_TOP,
                vec2(24.0, 24.0),
                stream_hud::Stats::Lines {
                    title: &title,
                    lines: &self.overlay.stats,
                },
                stream_hud::StatsLook::sized(
                    self.stream_shows.overlay_opacity,
                    self.stream_shows.overlay_size,
                    nightjar_desktop_ui::ui::viewport_scale::overlay_size_here(ctx, true),
                    ctx,
                ),
            );
        }
        if running.role == AppRole::InputOnly && !self.overlay.open {
            let leave = stream_controls_hint(
                self.input_source,
                self.pads.start_back_count(),
                self.stream_capture_system_keys,
            );
            stream_hud::prompt(ctx, "input-only", |ui| {
                stream_hud::heading(ui, tr("Remote Input connected"));
                stream_hud::line(ui, &title);
                stream_hud::line(ui, tr("Keyboard, mouse and controllers control the PC."));
                stream_hud::line(ui, &leave);
            });
        }
        let problems = self.stream_problems();
        let problems_shown = self.overlay.open
            && self.overlay.page == MenuPage::Grid
            && match self.overlay.center.view() {
                center::View::Row | center::View::Tune => true,
                center::View::More => false,
                center::View::Module => self.overlay.center.tab == Module::Quick,
            };
        // The Control Center says it itself, over its row, and on Quick with Reconnect.
        if self.overlay.stalled && !problems_shown {
            stream_hud::toast(ctx, tr(DECODER_BUSY));
        } else if should_show_poor_connection_toast(
            self.overlay.poor,
            self.stream_shows.hide_warnings,
        ) {
            stream_hud::toast(ctx, tr("Poor connection to PC"));
        } else if let Some((text, _)) = &self.overlay.toast {
            stream_hud::toast(ctx, text);
        }
        if !self.overlay.open {
            return;
        }
        numpad::set_pad_active(ctx, matches!(self.input_source, InputSource::Pad(_)));
        // A remote monitor only shows: nothing goes to the PC.
        let sends = running.role != AppRole::RemoteMonitor;
        let can_change_players = self.can_change_players();
        let available = stream_menu::Available {
            keyboard: sends && self.sdl.has_screen_keyboard(),
            mouse: (sends && self.pads.sends() && self.pads.count() > 0)
                .then(|| self.pads.mouse_active()),
            overlay: self.stream_shows.overlay,
            shortcuts: sends,
            microphone: None,
            quality: runtime_bitrate,
            clipboard: false,
            image_clipboard: false,
            party_audio: false,
            commands: commands.iter().any(|c| !c.is_empty()),
            session: false,
            host_audio: self.overlay.host_audio.shown(),
            controller_audio: false,
            usb: false,
            controller_settings: true,
            frame_generation: self.overlay.frame_generation.shown(),
            guests: self.overlay.guests.shown(),
            suspend: self.overlay.suspend.tile(),
            dvr: self.overlay.replay.offer(),
            exits: self.exits(),
            ..Default::default()
        };
        let shortcuts = &self.launcher.shortcuts;
        // The editor works on a copy, kept when it saves or deletes.
        let mut edited_shortcuts =
            (self.overlay.page == MenuPage::Editor).then(|| shortcuts.clone());
        let mut draft = std::mem::take(&mut self.overlay.draft);
        let mut editor_done = None;
        let gates = Gates {
            stream_dvr: available.dvr.is_some(),
            quick_suspend: available.suspend.is_some(),
            ..Gates::default()
        };
        let dock = stream_menu::dock(
            &available,
            shortcuts.data.len(),
            &Default::default(),
            &gates,
        );
        let page = self.overlay.page;
        self.overlay.refocus(ctx);
        let heading = match page {
            MenuPage::Grid => match self.overlay.center.view() {
                center::View::More => tr("More").to_owned(),
                center::View::Module => center::tab_label(self.overlay.center.tab).to_owned(),
                center::View::Row | center::View::Tune => title.clone(),
            },
            MenuPage::Confirm(_) | MenuPage::ConfirmDisconnect => title.clone(),
            MenuPage::Shortcuts => tr("Keyboard shortcuts").to_owned(),
            MenuPage::Editor if draft.id.is_some() => tr("Edit shortcut").to_owned(),
            MenuPage::Editor => tr("New shortcut").to_owned(),
            MenuPage::Commands | MenuPage::ConfirmCommand(_) => tr("PC commands").to_owned(),
            MenuPage::Doctor => tr("Why did my stream stutter?").to_owned(),
        };
        // The Doctor's verdict, from what this stream measured.
        let (diagnosis, technical) = if page == MenuPage::Doctor {
            let report = self
                .overlay
                .health
                .report(self.overlay.started.elapsed().as_millis() as u64);
            let facts = nightjar_policy::doctor_v2::StreamFacts {
                width: running.width,
                height: running.height,
                fps: running.fps,
                hdr: running.media.hdr_active(),
                ten_bit: false,
                pyrowave: false,
                packed_from_memory: false,
                screen_width: self.launcher.display.width,
                screen_height: self.launcher.display.height,
            };
            let device = nightjar_policy::doctor_v2::DeviceFacts {
                platform: nightjar_policy::doctor_v2::Platform::Linux,
                constrained: true,
                metalfx: false,
                upscaler: nightjar_policy::doctor_v2::ActiveUpscaler::Off,
                receive_buffer: None,
                wireless: running.network.wireless(),
                wifi_keepawake_active: false,
            };
            let can = nightjar_policy::doctor_v2::Abilities {
                bitrate: self.overlay.doctor.lowers_bitrate(runtime_bitrate),
                live_kbps: match self.overlay.doctor.live_kbps() {
                    0 => self.overlay.bitrate_kbps,
                    kbps => kbps,
                },
                resize: false,
                wifi_keepawake: false,
            };
            let host = self.overlay.doctor.snapshot();
            let mut diagnosis =
                nightjar_policy::doctor_v2::diagnose(&report, host, &facts, &device, &can);
            running
                .session
                .packet_diagnosis(&mut diagnosis, &report, device.wireless);
            let technical = self
                .overlay
                .stats
                .iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect::<Vec<_>>()
                .join("\n");
            (Some(diagnosis), technical)
        } else {
            (None, String::new())
        };
        let doctor = &self.overlay.doctor;
        let doctor_busy = self.overlay.bitrate_busy || doctor.applying();
        let undo_bitrate = doctor.undo().is_some()
            || self.overlay.doctor_undo_kbps.is_some()
            || self.overlay.auto_trial.original_kbps() > 0;
        let mut doctor_action = None;
        let (health, line) = match &self.overlay.standing {
            Some((health, now)) => (*health, format!("{now} · {}", running.codec)),
            None => (Health::Unknown, line),
        };
        let vitals = center::Vitals::new(health, &problems.pc, None, false);
        let health_dot = match vitals.health {
            Health::Good => Some(*theme::OK),
            Health::Fair => Some(*theme::WARN),
            Health::Poor => Some(*theme::ERROR),
            Health::Unknown => None,
        };
        let frame = center::Frame {
            title: &heading,
            line: &line,
            telemetry_dot: health_dot.map(|dot| [dot.r(), dot.g(), dot.b()]),
            surface: Surface::Baked,
            input: self.input_source,
            sub_page: page != MenuPage::Grid,
            side: None,
            sides: None,
        };
        let (mut chosen, mut confirmed, mut leave) = (None, None, None::<Leave>);
        let mut disconnect_answer = None;
        let (mut send, mut run, mut next) = (None, None, None);
        let mut kbps = self.overlay.bitrate_kbps;
        let slider_enabled = !self.overlay.bitrate_busy;
        let (mut slid, mut slider_drawn) = (false, false);
        let next_start = self.overlay.next_start_kbps;
        let mut keep_bitrate = false;
        let overlay_on = self.stream_shows.overlay;
        let mut favorites_changed = false;
        let mut row_chosen: Option<&'static str> = None;
        let settings_asked = self.overlay.settings_asked;
        let leaving = self.leaving();
        let audio_switches = self.overlay.host_audio.switches();
        let audio_problem = self.overlay.host_audio.problem();
        let mut audio_set: Option<(&'static str, bool)> = None;
        let mut guest_actions: Vec<nightjar_desktop_ui::stream_overlay_widgets::GuestUiAction> =
            Vec::new();
        if std::mem::take(&mut self.overlay.select_guests) && page == MenuPage::Grid {
            // Who waits to join is on the Control Center's Guests page.
            self.overlay.center.select(ctx, Module::Guests);
        }
        let guests_read = self.overlay.guests.read().cloned();
        let may_invite = self.overlay.guests.may_invite();
        let invite = &self.overlay.guests.invite;
        let invite_view = || match invite {
            crate::guests::Invite::None => {
                nightjar_desktop_ui::stream_overlay_widgets::GuestsInviteView::None
            }
            crate::guests::Invite::Making => {
                nightjar_desktop_ui::stream_overlay_widgets::GuestsInviteView::Making
            }
            crate::guests::Invite::Made(made) => {
                nightjar_desktop_ui::stream_overlay_widgets::GuestsInviteView::Made(made)
            }
        };
        let back_hint = match self.input_source {
            InputSource::Pad(_) => {
                let spoken = nightjar_desktop_ui::glyphs::spoken(
                    &self.input_source.back(self.pads.swap_face_buttons()),
                );
                if spoken.is_empty() {
                    "BACK".to_owned()
                } else {
                    spoken
                }
            }
            _ => "BACK".to_owned(),
        };
        // The desktop's key combinations do nothing here, so no row names one.
        menu_style::set_keys_named(ctx, false);
        let mut generated = None;
        let frame_generation = &self.overlay.frame_generation;
        let sources = frame_generation
            .sources(None)
            .filter(|sources| sources.names().len() > 1);
        let favorites = &mut self.launcher.settings.control_center_favorites;
        let mut settings = Vec::new();
        if runtime_bitrate {
            settings.push((BITRATE, tr("Bitrate")));
        }
        if sources.is_some() {
            settings.push((FRAME_GENERATION, tr("Frame generation")));
        }
        let center = &mut self.overlay.center;
        if page == MenuPage::Grid && center.view() == center::View::Tune {
            if settings.is_empty() {
                center.back(ctx);
            }
        } else {
            self.overlay.edits = Edits::default();
        }
        let edits = &mut self.overlay.edits;
        let notice = problems.lines.first().map(String::as_str);
        let now = stream_menu::Now {
            picture: runtime_bitrate.then(|| bitrate_label(kbps)),
            ..Default::default()
        };
        let question = match page {
            MenuPage::Confirm(exit) => stream_menu::Page::Confirm(exit).question(leaving),
            MenuPage::ConfirmDisconnect => stream_menu::Page::ConfirmDisconnect.question(leaving),
            _ => None,
        };
        let back = Some(back_hint.as_str());
        // Which controller is which player. A remote monitor sends none.
        let player_rows = if can_change_players {
            self.pads.player_rows()
        } else {
            Vec::new()
        };
        let mut player_actions = Vec::new();
        let menu_focus = &mut self.overlay.menu_focus;
        let shown = match center.view() {
            _ if let Some(question) = &question => {
                let (shown, answer) = center::question(ctx, center, &frame, &question.ask(back));
                let yes = match answer {
                    Some(center::Answer::Yes) => Some(true),
                    Some(center::Answer::No) => Some(false),
                    Some(center::Answer::Resume) => {
                        leave = Some(Leave::Close);
                        None
                    }
                    None => None,
                };
                match page {
                    MenuPage::Confirm(exit) => confirmed = yes.map(|yes| (exit, yes)),
                    _ => disconnect_answer = yes,
                }
                shown
            }
            center::View::Row if page == MenuPage::Grid => {
                let mut row = stream_menu::row(ctx, &dock, &now, leaving, back, favorites);
                (row.notice, row.vitals) = (notice, vitals);
                center::row(ctx, center, &frame, &row)
            }
            center::View::Tune if page == MenuPage::Grid => {
                let undo = match self.input_source {
                    InputSource::Pad(style) => {
                        Some(style.face(nightjar_policy::input_glyphs::Face::West))
                    }
                    _ => None,
                };
                let tuning = center::Tuning {
                    settings: &settings,
                    can_undo: edits.left(kbps, frame_generation) != Edits::default(),
                    undo,
                    back,
                    notice,
                    vitals,
                };
                center::line(ctx, center, &frame, &tuning, |ui, id, focus_first| {
                    if id == BITRATE {
                        let most = nightjar_policy::bitrate::MAX_BITRATE_KBPS;
                        let enabled = slider_enabled;
                        let before = kbps;
                        slider_drawn = true;
                        (slid, _) =
                            bitrate_on_line(ui, &mut kbps, most, enabled, None, false, focus_first);
                        if kbps != before {
                            edits.note_bitrate(before, kbps);
                        }
                    } else if let Some(sources) = &sources {
                        let names = sources.names();
                        let values: Vec<_> = names
                            .iter()
                            .enumerate()
                            .map(|(at, name)| center::Value {
                                name,
                                enabled: sources.allows(at),
                            })
                            .collect();
                        let chosen = sources.chosen();
                        // Turning it on asks the PC: only a press does.
                        if let Some(at) = center::values(ui, &values, chosen, false, focus_first) {
                            generated = on_the_pc(sources.pick(at));
                            if generated.is_some() {
                                edits.frames.get_or_insert(frame_generation.wanted());
                            }
                        }
                    }
                })
            }
            center::View::More if page == MenuPage::Grid => {
                let mut opened = None;
                let shown = center::page(ctx, center, &dock, &frame, back, |ui, _| {
                    opened = center::grid(ui, &dock, false, |module| {
                        let bitrate = now.picture.as_deref().filter(|_| module == Module::Picture);
                        bitrate.map(Into::into)
                    });
                });
                if let Some(center::Opened::Module(module)) = opened {
                    center.select(ctx, module);
                }
                shown
            }
            _ => center::page(ctx, center, &dock, &frame, back, |ui, tab| {
                // A page that was opened by a card starts on its first control.
                let focus_first = ctx.memory(|m| m.focused().is_none());
                nightjar_desktop_ui::gui::follow_focus(ui, menu_focus);
                match page {
                    MenuPage::Grid => {
                        if tab == Module::Quick {
                            favorites_changed |=
                                stream_menu::favorites::quick_editor(ui, favorites);
                            for line in &problems.lines {
                                cards::notice_row(ui, line);
                                ui.add_space(cards::GAP);
                            }
                            if problems.reconnect {
                                if menu_style::action(ui, Icon::Reconnect, tr("Reconnect"), None)
                                    .clicked()
                                {
                                    row_chosen = Some("reconnect");
                                }
                                ui.add_space(cards::GAP);
                            }
                        }
                        chosen =
                            stream_menu::tab_cards(ui, &dock, tab, shortcuts, None, focus_first);
                        let page = dock.page(tab);
                        let slider = page.is_some_and(|p| {
                            p.cards.iter().any(|cell| {
                                matches!(cell, Cell::Tile { id, .. } if *id == stream_menu::SLIDER)
                            })
                        });
                        if slider && runtime_bitrate {
                            ui.add_space(cards::GAP);
                            slider_drawn = true;
                            cards::wide(ui, Icon::Gauge, tr("Quality"), None, |ui| {
                                slid = bitrate_slider(ui, &mut kbps, slider_enabled);
                            });
                            // The row stays once pressed and says what it did, so the focus keeps
                            // its place.
                            if let Some(next) = next_start {
                                let kept = next == set_kbps;
                                let label = if kept {
                                    trf("The next stream starts with {}", &[&bitrate_label(next)])
                                } else {
                                    tr("Start with this bitrate from now on").to_owned()
                                };
                                menu_style::group(ui, |ui| {
                                    keep_bitrate =
                                        menu_style::action(ui, Icon::Gauge, &label, None).clicked()
                                            && !kept;
                                });
                            }
                        }
                        if tab == Module::Picture && frame_generation.shown() {
                            ui.add_space(cards::GAP);
                            let device = nightjar_desktop_ui::ui::frame_generation::DeviceView {
                                offered: false,
                                choice: nightjar_desktop_config::config::FrameGeneration::Off,
                                methods: &[],
                                note: None,
                                action_label: None,
                            };
                            for action in frame_generation.show_unified(ui, &device) {
                                if let nightjar_desktop_ui::ui::frame_generation::UnifiedAction::Pc(req) = action {
                                    generated = Some(req);
                                }
                            }
                        }
                        // The page's rows, as the desktop draws them (app/control_center/pages.rs), for
                        // what a TV does: exporting statistics and Help are the desktop's.
                        let rows: Vec<&'static str> = page
                            .into_iter()
                            .flat_map(|p| p.rows.iter().copied())
                            .filter(|id| {
                                matches!(
                                    *id,
                                    "picture"
                                        | "reconnect"
                                        | "night_mode"
                                        | "guests"
                                        | "controller_settings"
                                )
                            })
                            .collect();
                        if tab == Module::Picture {
                            ui.add_space(cards::GAP);
                            if menu_style::lead(
                                ui,
                                stream_menu::card_id("doctor"),
                                tr("Why did my stream stutter?"),
                                None,
                                None,
                            )
                            .clicked()
                            {
                                next = Some(MenuPage::Doctor);
                            }
                        }
                        if tab == Module::Controller && !player_rows.is_empty() {
                            ui.add_space(cards::GAP);
                            menu_style::group(ui, |ui| {
                                player_actions = players::list(ui, &player_rows);
                            });
                        }
                        if !rows.is_empty() {
                            ui.add_space(cards::GAP);
                            menu_style::group(ui, |ui| {
                                for id in rows {
                                    if id == "guests" {
                                        match &guests_read {
                                            Some(read) => guest_actions.extend(
                                                nightjar_desktop_ui::stream_overlay_widgets::show_guests(
                                                    ui,
                                                    read,
                                                    may_invite,
                                                    invite_view(),
                                                ),
                                            ),
                                            None => {
                                                ui.weak(tr("Waiting for the PC…"));
                                            }
                                        }
                                        continue;
                                    }
                                    if id == "night_mode" {
                                        // The PC's night mode and headphone surround, as it answered
                                        // when the Control Center opened.
                                        for switch in &audio_switches {
                                            let mut on = switch.on;
                                            let label = crate::extras::audio_label(switch.id);
                                            let changed = ui
                                                .add_enabled_ui(switch.enabled, |ui| {
                                                    menu_style::switch(
                                                        ui,
                                                        Icon::Speaker,
                                                        label,
                                                        &mut on,
                                                    )
                                                })
                                                .inner
                                                .changed();
                                            if changed {
                                                audio_set = Some((switch.id, on));
                                            }
                                            if let Some(note) = &switch.note {
                                                menu_style::note(ui, note);
                                            }
                                        }
                                        if let Some(problem) = audio_problem {
                                            menu_style::note(ui, problem);
                                        }
                                        continue;
                                    }
                                    let clicked = match id {
                                        // The controller editor is Settings' Controller section, as on
                                        // the desktop: the first choice says that the stream ends and
                                        // the game keeps running, the second leaves for it.
                                        "controller_settings" if settings_asked => {
                                            menu_style::note(
                                                ui,
                                                tr(
                                                    "Opening controller settings leaves the stream; the game keeps running on the PC.",
                                                ),
                                            );
                                            menu_style::action(
                                                ui,
                                                Icon::Controller,
                                                tr("Leave and open controller settings"),
                                                None,
                                            )
                                            .clicked()
                                        }
                                        "controller_settings" => menu_style::lead(
                                            ui,
                                            stream_menu::card_id(id),
                                            tr("Controller settings"),
                                            None,
                                            None,
                                        )
                                        .clicked(),
                                        "picture" => {
                                            let mut on = overlay_on;
                                            menu_style::switch(
                                                ui,
                                                Icon::Overlay,
                                                tr("Performance overlay"),
                                                &mut on,
                                            )
                                            .changed()
                                        }
                                        _ => menu_style::action(
                                            ui,
                                            Icon::Reconnect,
                                            tr("Reconnect"),
                                            None,
                                        )
                                        .clicked(),
                                    };
                                    if clicked {
                                        row_chosen = Some(id);
                                    }
                                }
                            });
                        }
                    }
                    // Asked in the row's place.
                    MenuPage::Confirm(_) | MenuPage::ConfirmDisconnect => {}
                    MenuPage::Doctor => {
                        if let Some(diagnosis) = &diagnosis {
                            doctor_action = nightjar_desktop_ui::ui::doctor_card::show(
                                ui,
                                &nightjar_desktop_ui::ui::doctor_card::View {
                                    diagnosis,
                                    host: doctor.snapshot(),
                                    owner: doctor.owner(),
                                    upscaler: nightjar_policy::doctor_v2::ActiveUpscaler::Off,
                                    busy: doctor_busy,
                                    undo_bitrate,
                                    undo_wifi_keepawake: false,
                                    undo_resolution: false,
                                    replaced: doctor.replaced(),
                                    technical: &technical,
                                    extra_advice: &[],
                                    colour: &[],
                                },
                            );
                        }
                    }
                    MenuPage::Shortcuts => {
                        match stream_menu::shortcuts_page(ui, shortcuts, focus_first) {
                            Some(stream_menu::ShortcutChoice::Send(shortcut)) => {
                                send = Some(shortcut)
                            }
                            Some(stream_menu::ShortcutChoice::Edit(index)) => {
                                draft = stream_menu::Draft::edit(&shortcuts.data[index]);
                                next = Some(MenuPage::Editor);
                            }
                            Some(stream_menu::ShortcutChoice::Add) => {
                                draft = stream_menu::Draft::default();
                                next = Some(MenuPage::Editor);
                            }
                            None => {}
                        }
                    }
                    MenuPage::Editor => {
                        if let Some(saved) = edited_shortcuts.as_mut() {
                            match stream_menu::editor(ui, &mut draft, saved, focus_first) {
                                stream_menu::Edited::Stay => {}
                                done => editor_done = Some(done),
                            }
                        }
                    }
                    MenuPage::Commands => {
                        let mut focused_first = false;
                        for (index, name) in commands.iter().enumerate() {
                            if !name.is_empty() {
                                let resp = menu_style::opens(ui, name, None);
                                if focus_first && !focused_first {
                                    resp.request_focus();
                                    focused_first = true;
                                }
                                if resp.clicked() {
                                    next = Some(MenuPage::ConfirmCommand(index));
                                }
                            }
                        }
                    }
                    MenuPage::ConfirmCommand(index) => {
                        let name = commands.get(index).cloned().unwrap_or_default();
                        menu_style::question(ui, &trf("Run ‘{}’ on the PC?", &[&name]));
                        ui.horizontal(|ui| {
                            let yes = menu_style::button(ui, tr("Run command"));
                            let no = menu_style::button(ui, tr("Cancel"));
                            if focus_first {
                                no.request_focus();
                            }
                            if yes.clicked() {
                                run = Some(index);
                            }
                            if no.clicked() {
                                next = Some(MenuPage::Commands);
                            }
                        });
                    }
                }
            }),
        };
        let mut back_pressed = false;
        match shown.press {
            Some(center::Press::Resume) => leave = Some(Leave::Close),
            Some(center::Press::Back) => back_pressed = true,
            Some(center::Press::Health) => next = Some(MenuPage::Doctor),
            Some(center::Press::Notice) => center.select(ctx, Module::Quick),
            Some(center::Press::Undo) => {
                take_pending_bitrate_slider(ctx);
                let left = edits.left(kbps, frame_generation);
                if let Some(before) = left.kbps {
                    kbps = before;
                    slid = true;
                }
                edits.kbps = None;
                // What the PC cannot change until it has answered is kept for another try.
                if let Some(on) = left.frames {
                    generated = frame_generation.turned(on);
                    edits.frames = None;
                }
            }
            Some(center::Press::Item(stream_menu::PICTURE)) if settings.is_empty() => {
                center.select(ctx, Module::Picture);
            }
            Some(center::Press::Item(stream_menu::PICTURE)) => center.go(ctx, center::View::Tune),
            Some(center::Press::Item(stream_menu::MORE)) => center.go(ctx, center::View::More),
            Some(center::Press::Item(id @ ("controller_settings" | "reconnect"))) => {
                if id == "controller_settings" {
                    center.select(ctx, Module::Controller);
                }
                row_chosen = Some(id);
            }
            Some(center::Press::Item(
                id @ ("guests" | "night_mode" | "frame_generation" | "help" | "stream_volume"),
            )) => {
                if let Some(module) = nightjar_policy::control_center::module_of(id) {
                    center.select(ctx, module);
                }
            }
            Some(center::Press::Item(id)) => match stream_menu::row_leave(id) {
                Some(way) => leave = Some(way),
                None => chosen = Some(Chosen::Tile(id)),
            },
            // A TV's bitrate is never chosen by itself.
            Some(center::Press::AutoBitrate) | None => {}
        }
        let acted = slid
            || keep_bitrate
            || kbps != self.overlay.bitrate_kbps
            || doctor_action.is_some()
            || audio_set.is_some()
            || generated.is_some()
            || !guest_actions.is_empty()
            || !player_actions.is_empty()
            || row_chosen.is_some()
            || shown.scrim_clicked
            || shown.press.is_some()
            || chosen.is_some()
            || confirmed.is_some()
            || disconnect_answer.is_some()
            || leave.is_some()
            || send.is_some()
            || run.is_some()
            || next.is_some();
        if favorites_changed {
            self.save_settings();
        }
        self.overlay.bitrate_kbps = kbps;
        if slid {
            self.overlay.bitrate_by_hand = true;
            self.set_bitrate(kbps);
        } else if !slider_drawn && let Some(kbps) = self.overlay.unsent_bitrate(ctx) {
            // The slider left the screen with a change still waiting: it goes out now.
            self.set_bitrate(kbps);
        }
        if keep_bitrate {
            self.keep_start_bitrate();
            self.overlay.next_start_kbps = self.next_start_kbps();
        }
        match doctor_action {
            Some(nightjar_desktop_ui::ui::doctor_card::Action::ChangePackets) => {
                if self
                    .running
                    .as_ref()
                    .is_some_and(|r| r.session.change_packets())
                {
                    self.reconnect();
                }
            }
            Some(nightjar_desktop_ui::ui::doctor_card::Action::Apply(
                nightjar_policy::doctor_v2::Remedy::BitrateStepdown { on_host: true, .. },
            )) => self.doctor_step(None),
            Some(nightjar_desktop_ui::ui::doctor_card::Action::Apply(
                nightjar_policy::doctor_v2::Remedy::BitrateStepdown { target_kbps, .. },
            )) => {
                self.overlay.doctor_undo_kbps = Some(self.overlay.bitrate_kbps);
                self.overlay.bitrate_by_hand = false;
                self.set_bitrate(target_kbps);
            }
            Some(nightjar_desktop_ui::ui::doctor_card::Action::UndoBitrate) => {
                if let Some(trial) = self.overlay.doctor.undo().map(str::to_owned) {
                    self.doctor_step(Some(trial));
                } else if self.overlay.auto_trial.original_kbps() > 0 {
                    self.health_trial(true);
                } else if let Some(kbps) = self.overlay.doctor_undo_kbps.take() {
                    self.overlay.bitrate_by_hand = false;
                    self.set_bitrate(kbps);
                }
            }
            Some(_) => self.unavailable(),
            None => {}
        }
        if let Some((id, on)) = audio_set {
            self.set_host_audio(id, on);
        }
        if let Some(request) = generated {
            self.ask_frame_generation(Some(request));
        }
        for action in player_actions {
            self.player_action(action);
        }
        for action in guest_actions {
            use nightjar_desktop_ui::stream_overlay_widgets::GuestUiAction;
            match action {
                GuestUiAction::Guest(action) => self.guest_action(action),
                GuestUiAction::CreateInvite => self.create_invite(),
                GuestUiAction::ResetInvite => {
                    self.overlay.guests.invite = crate::guests::Invite::None
                }
                GuestUiAction::Toast(text) => self.toast(text.to_owned()),
            }
        }
        match row_chosen {
            Some("controller_settings") if !self.overlay.settings_asked => {
                self.overlay.settings_asked = true
            }
            Some("controller_settings") => {
                // Disconnect: the game keeps running on the PC.
                self.leave_stream(false);
                self.launcher.open_settings_section("Controller");
            }
            Some("picture") => self.menu_chosen(Chosen::Tile("overlay")),
            Some("reconnect") => self.reconnect(),
            _ => {}
        }
        if shown.scrim_clicked && question.is_none() {
            self.close_menu();
        } else if back_pressed {
            self.menu_back();
        }
        if let Some(Chosen::Tile("bitrate")) = chosen {
            self.overlay.center.select(ctx, Module::Picture);
        } else if let Some(chosen) = chosen {
            self.menu_chosen(chosen);
        }
        if let Some((exit, yes)) = confirmed {
            self.menu_confirmed(exit, yes);
        }
        if disconnect_answer.is_some() {
            self.menu_disconnect(disconnect_answer);
        }
        if let Some(leave) = leave {
            self.menu_leave(leave);
        }
        self.overlay.draft = draft;
        match editor_done {
            Some(stream_menu::Edited::Changed) => {
                if let Some(saved) = edited_shortcuts {
                    self.launcher.shortcuts = saved;
                    self.save_shortcuts();
                }
                next = Some(MenuPage::Shortcuts);
            }
            Some(_) => next = Some(MenuPage::Shortcuts),
            None => {}
        }
        if let Some(shortcut) = send {
            self.close_menu();
            self.send_shortcut(&shortcut);
        }
        if let Some(index) = run {
            self.run_command(index);
            self.overlay.page = MenuPage::Commands;
            self.overlay.focus_first = true;
        }
        if let Some(page) = next {
            self.overlay.page = page;
            self.overlay.focus_first = true;
        }
        if acted {
            self.dirty = true;
        }
    }
}

/// The change of the PC's generated frames in `actions`: a TV makes none itself.
fn on_the_pc(
    actions: Vec<nightjar_desktop_ui::ui::frame_generation::UnifiedAction>,
) -> Option<nightjar_core::http::native_api::frame_generation::FrameGenerationRequest> {
    use nightjar_desktop_ui::ui::frame_generation::UnifiedAction;
    actions.into_iter().find_map(|action| match action {
        UnifiedAction::Pc(request) => Some(request),
        _ => None,
    })
}

/// Shown for as long as the TV takes no frames (`MediaShared::stalled`).
pub(super) const DECODER_BUSY: &str = en(
    "The TV isn’t taking the picture. Another app may be using its video decoder. Nightjar keeps trying; Reconnect in the Control Center starts the stream anew.",
);

/// Whether the live `"Poor connection"` HUD toast should be drawn; suppressed by default while
/// `hide_connection_warnings` is enabled (the Stream Doctor still receives `poor_connection`).
pub(super) fn should_show_poor_connection_toast(poor: bool, hide_warnings: bool) -> bool {
    poor && !hide_warnings
}

#[cfg(test)]
mod tests;
