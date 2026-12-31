//! Demo capture driver: script step parser, page/dialog navigation, and stream-menu preview.

use std::path::PathBuf;

use super::super::files::Page as FilesPage;
use super::super::{Command, Dialog};
use super::*;
use crate::hosts::Waker;
use nightjar_policy::launch::Leaving;

/// A page of the stream menu the demo shows, and over what.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DemoMenu {
    Grid,
    /// The grid over a white picture, the worst case for its words.
    White,
    Quality,
    More,
    Confirm,
}

/// Where the question about a USB device stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DemoUsb {
    Ask,
    Working,
    SetUp,
    Failed,
}

/// Every page the driver can open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Home,
    AllGames,
    Game,
    Pcs,
    Apps,
    AppsEmpty,
    Pc,
    Files,
    /// The USB devices of the first PC, and the question about one of them over Home.
    Usb,
    UsbQuestion(DemoUsb),
    Settings,
    PcSettings,
    GameSettings,
    Profiles,
    ProfileSettings,
    Controllers,
    Shortcuts,
    Hotkeys,
    Help,
    Search,
    /// The first run: the driver keeps the PCs off the list for these two.
    FirstRun,
    FirstRunFound,
    /// A dialog over the PC list.
    Dialog(DemoDialog),
    /// The PIN screen: starting a stream, and choosing a PIN.
    PinStream,
    PinChoose,
    /// The PIN lock settings page, with a PIN and this mode or with none.
    PinLock(Option<crate::pin_lock::Mode>),
    /// The real stream menu's pages over a still standing in for the video.
    StreamMenu(DemoMenu),
    /// Home with a toast up.
    Toast,
}

/// The dialogs the demo can open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DemoDialog {
    Remove,
    Unpair,
    Rename,
    Add,
    Pairing,
    Approve,
    QuitGame,
    Message,
    PcMenu,
}

impl Page {
    /// A dialog or the PIN screen: what's under it doesn't scroll.
    #[cfg(test)]
    pub(crate) fn covers_the_page(self) -> bool {
        matches!(
            self,
            Page::Dialog(_)
                | Page::UsbQuestion(_)
                | Page::PinStream
                | Page::PinChoose
                | Page::PinLock(_)
                | Page::StreamMenu(_)
        )
    }

    pub const ALL: [(&'static str, Page); 45] = [
        ("home", Page::Home),
        ("all-games", Page::AllGames),
        ("game", Page::Game),
        ("pcs", Page::Pcs),
        ("apps", Page::Apps),
        ("apps-empty", Page::AppsEmpty),
        ("pc", Page::Pc),
        ("files", Page::Files),
        ("usb", Page::Usb),
        ("usb-ask", Page::UsbQuestion(DemoUsb::Ask)),
        ("usb-working", Page::UsbQuestion(DemoUsb::Working)),
        ("usb-set-up", Page::UsbQuestion(DemoUsb::SetUp)),
        ("usb-failed", Page::UsbQuestion(DemoUsb::Failed)),
        ("settings", Page::Settings),
        ("pc-settings", Page::PcSettings),
        ("game-settings", Page::GameSettings),
        ("profiles", Page::Profiles),
        ("profile-settings", Page::ProfileSettings),
        ("controllers", Page::Controllers),
        ("shortcuts", Page::Shortcuts),
        ("hotkeys", Page::Hotkeys),
        ("help", Page::Help),
        ("search", Page::Search),
        ("first-run", Page::FirstRun),
        ("first-run-found", Page::FirstRunFound),
        ("dialog-remove", Page::Dialog(DemoDialog::Remove)),
        ("dialog-unpair", Page::Dialog(DemoDialog::Unpair)),
        ("dialog-rename", Page::Dialog(DemoDialog::Rename)),
        ("dialog-add", Page::Dialog(DemoDialog::Add)),
        ("dialog-pairing", Page::Dialog(DemoDialog::Pairing)),
        ("dialog-approve", Page::Dialog(DemoDialog::Approve)),
        ("dialog-quit", Page::Dialog(DemoDialog::QuitGame)),
        ("dialog-message", Page::Dialog(DemoDialog::Message)),
        ("dialog-pc-menu", Page::Dialog(DemoDialog::PcMenu)),
        ("pin-stream", Page::PinStream),
        ("pin-choose", Page::PinChoose),
        ("pin-page-empty", Page::PinLock(None)),
        ("pin-page", Page::PinLock(Some(crate::pin_lock::Mode::App))),
        (
            "pin-page-selected",
            Page::PinLock(Some(crate::pin_lock::Mode::Selected)),
        ),
        ("stream-menu", Page::StreamMenu(DemoMenu::Grid)),
        ("stream-menu-white", Page::StreamMenu(DemoMenu::White)),
        ("stream-menu-quality", Page::StreamMenu(DemoMenu::Quality)),
        ("stream-menu-more", Page::StreamMenu(DemoMenu::More)),
        ("stream-menu-confirm", Page::StreamMenu(DemoMenu::Confirm)),
        ("toast", Page::Toast),
    ];
}

/// One line from the driver on stdin.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Go(Page),
    Zoom(u32),
    Size(i32, i32),
    Pointer(f32, f32),
    /// The left button pressed and let go there.
    Click(f32, f32),
    /// One wheel event, in points.
    Wheel(f32),
    /// A wheel event on each of the next `frames` frames.
    Scroll {
        frames: u32,
        delta: f32,
    },
    Key(egui::Key),
    /// Saves the next frame. `chain`: with the blur chain run again, as on a moving frame.
    Capture {
        chain: bool,
        path: PathBuf,
    },
    Contrast(bool),
    /// Advertise or withdraw workspace support on the demo library PC, without attaching.
    WorkOffer(bool),
    Input(crate::input_source::InputSource),
    /// Writes the frames presented so far.
    Stats(PathBuf),
    /// Sets one main setting as the settings page would: its key and a JSON value.
    Setting(String, serde_json::Value),
    /// Starts the first game of the first PC with a game list, as its Play does, as far as a demo
    /// PC goes: the stream's checks run (and Linux's renderer switch), no PC is asked.
    Launch,
    Quit,
}

/// Reads a driver line. What it can't read is said loudly by the caller.
pub fn parse(line: &str) -> Result<Step, String> {
    let line = line.trim();
    let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
    let rest = rest.trim();
    let number = |text: &str| {
        text.parse::<f32>()
            .map_err(|_| format!("{line:?}: {text:?} is no number"))
    };
    let pair = || {
        rest.split_once(' ')
            .map(|(a, b)| (a, b.trim()))
            .ok_or_else(|| format!("{line:?}: two values"))
    };
    let path = || {
        if rest.is_empty() {
            Err(format!("{line:?}: a path"))
        } else {
            Ok(PathBuf::from(rest))
        }
    };
    Ok(match word {
        "go" => Step::Go(
            Page::ALL
                .iter()
                .find(|(name, _)| *name == rest)
                .map(|(_, page)| *page)
                .ok_or_else(|| format!("{line:?}: no such page"))?,
        ),
        "zoom" => Step::Zoom(number(rest)? as u32),
        "size" => {
            let (w, h) = pair()?;
            Step::Size(number(w)? as i32, number(h)? as i32)
        }
        "pointer" => {
            let (x, y) = pair()?;
            Step::Pointer(number(x)?, number(y)?)
        }
        "click" => {
            let (x, y) = pair()?;
            Step::Click(number(x)?, number(y)?)
        }
        "wheel" => Step::Wheel(number(rest)?),
        "scroll" => {
            let (frames, delta) = pair()?;
            Step::Scroll {
                frames: number(frames)? as u32,
                delta: number(delta)?,
            }
        }
        "key" => {
            Step::Key(egui::Key::from_name(rest).ok_or_else(|| format!("{line:?}: no such key"))?)
        }
        "capture" => match rest.strip_prefix("chain ") {
            Some(chained) => Step::Capture {
                chain: true,
                path: PathBuf::from(chained.trim()),
            },
            None => Step::Capture {
                chain: false,
                path: path()?,
            },
        },
        "contrast" => Step::Contrast(rest == "on"),
        "work-offer" => Step::WorkOffer(match rest {
            "on" => true,
            "off" => false,
            _ => return Err(format!("{line:?}: expected on or off")),
        }),
        "input" => Step::Input(match rest {
            "keyboard" => crate::input_source::InputSource::Keyboard,
            "pad" => crate::input_source::InputSource::Pad(crate::glyphs::Style::Xbox),
            "sony" => crate::input_source::InputSource::Pad(crate::glyphs::Style::PlayStation),
            "none" => crate::input_source::InputSource::None,
            _ => return Err(format!("{line:?}: no such input")),
        }),
        "stats" => Step::Stats(path()?),
        "setting" => {
            let (key, value) = pair()?;
            Step::Setting(
                key.to_owned(),
                serde_json::from_str(value).map_err(|e| format!("{line:?}: {e}"))?,
            )
        }
        "launch" => Step::Launch,
        "quit" => Step::Quit,
        _ => return Err(format!("{line:?}: no such step")),
    })
}

impl Launcher {
    /// Opens a page the way its own control does. A page app/command.rs opens comes back as its command.
    pub fn demo_page(&mut self, page: Page, hosts: &Hosts, waker: Waker) -> Option<Command> {
        self.dialog = Dialog::None;
        self.pin = None;
        self.demo_menu = None;
        if matches!(page, Page::FirstRun | Page::FirstRunFound) {
            self.go(Screen::Hosts);
            return None;
        }
        let pc = &hosts.list[0];
        let id = pc.id;
        match page {
            Page::FirstRun | Page::FirstRunFound => {}
            Page::Home => self.go(Screen::Home),
            Page::AllGames => self.go(Screen::AllGames),
            Page::Game => self.go(Screen::Game {
                host: id,
                app: PLAYED_GAME,
            }),
            Page::Pcs => self.go(Screen::Hosts),
            Page::Apps => self.go(Screen::Apps(id)),
            Page::AppsEmpty => self.go(Screen::Apps(hosts.list[1].id)),
            Page::Pc => self.go(Screen::HostDetails(id)),
            Page::Files => {
                let base = pc
                    .info
                    .as_ref()
                    .map_or(nightjar_policy::http::HostCapabilities::UNKNOWN, |i| {
                        i.capabilities.clone()
                    });
                self.files.page = Some(FilesPage::new(
                    id,
                    Arc::new(DemoFiles),
                    base,
                    Ok(std::env::temp_dir()),
                    waker,
                ));
                self.open(Screen::Files(id));
            }
            Page::Usb | Page::UsbQuestion(_) => {
                use crate::ui::usb_devices::{Question, Stage, demo_plugged};
                let devices = demo_plugged();
                let wheel = devices[0].clone();
                self.settings.usb_auto = vec![wheel.key()];
                self.usb.plugged = Some(devices);
                let stage = match page {
                    Page::UsbQuestion(stage) => stage,
                    _ => {
                        self.go(Screen::HostDetails(id));
                        self.open(Screen::UsbDevices(id));
                        return None;
                    }
                };
                self.go(Screen::Home);
                self.ask(Dialog::UsbQuestion(Question {
                    device: wheel,
                    host: id,
                    pc: pc.display_name().to_owned(),
                    stage: match stage {
                        DemoUsb::Ask => Stage::Ask,
                        DemoUsb::Working => Stage::Working,
                        DemoUsb::SetUp => Stage::SetUp,
                        DemoUsb::Failed => Stage::Failed(
                            crate::strings::tr("Another driver or program holds the device.")
                                .to_owned(),
                        ),
                    },
                    once: false,
                }));
            }
            Page::Settings => self.go(Screen::Settings),
            Page::PcSettings => self.open_host_settings(id, pc),
            Page::GameSettings => {
                if let Apps::Loaded(apps) = &pc.apps {
                    self.open_app_settings(
                        id,
                        pc,
                        apps[(PLAYED_GAME - FIRST_APP) as usize].clone(),
                    );
                }
            }
            Page::Profiles => self.go(Screen::Profiles),
            Page::ProfileSettings => return Some(Command::ProfileSettings(PROFILE)),
            Page::Controllers => {
                self.controller_key = PAD.into();
                self.controller_mapping = crate::gamepad_types::Mapping {
                    name: "DualSense Wireless Controller".into(),
                    ..Default::default()
                };
                self.go(Screen::Controllers);
            }
            Page::Shortcuts => self.go(Screen::Shortcuts),
            Page::Hotkeys => self.go(Screen::StreamHotkeys),
            Page::Help => self.go(Screen::Help),
            Page::Dialog(dialog) => {
                self.go(Screen::Hosts);
                self.dialog = match dialog {
                    DemoDialog::Remove => Dialog::ConfirmRemove {
                        host: id,
                        name: pc.display_name().to_owned(),
                    },
                    DemoDialog::Unpair => Dialog::ConfirmUnpair {
                        host: id,
                        name: pc.display_name().to_owned(),
                    },
                    DemoDialog::Rename => Dialog::Rename {
                        host: id,
                        text: pc.display_name().to_owned(),
                    },
                    DemoDialog::Add => Dialog::AddHost {
                        text: String::new(),
                        error: None,
                    },
                    DemoDialog::Pairing => Dialog::Pairing {
                        host: id,
                        pin: "4821".to_owned(),
                    },
                    DemoDialog::Approve => Dialog::ApprovePairing {
                        host: id,
                        request: String::new(),
                        name: "Living room TV".to_owned(),
                        address: "192.168.1.40".to_owned(),
                        pc: pc.display_name().to_owned(),
                        pin: "48".to_owned(),
                        busy: false,
                    },
                    DemoDialog::QuitGame => Dialog::ConfirmClose {
                        host: id,
                        name: "Racing Game".to_owned(),
                    },
                    DemoDialog::Message => Dialog::Message {
                        title: "Can’t reach this PC".to_owned(),
                        body: "It didn’t answer on the network.".to_owned(),
                    },
                    DemoDialog::PcMenu => Dialog::HostOptions { host: id },
                };
            }
            Page::PinStream | Page::PinChoose => {
                self.go(Screen::Hosts);
                let dir = std::env::temp_dir().join("nightjar-demo-pin");
                self.pin = Some(crate::pin_ui::PinLock::demo(
                    &dir,
                    page == Page::PinChoose,
                    pc.display_name(),
                ));
            }
            Page::StreamMenu(menu) => {
                self.go(Screen::Hosts);
                self.demo_menu = Some(menu);
            }
            Page::PinLock(mode) => {
                self.go(Screen::Hosts);
                let dir = std::env::temp_dir().join("nightjar-demo-pin-page");
                self.pin = Some(crate::pin_ui::PinLock::demo_page(&dir, mode));
            }
            Page::Toast => {
                self.go(Screen::Home);
                self.toast(crate::strings::trf(
                    "Quitting {} on the PC…",
                    &[&"Racing Game"],
                ));
            }
            Page::Search => {
                self.go(Screen::Home);
                self.open_search();
                self.library_query = "ocean".into();
            }
        }
        None
    }
}

impl Launcher {
    /// The Control Center over a still of the Racing Game, as `draw_overlay` draws it: the real row, tuning
    /// line and pages, with what a stream offers as a literal.
    pub fn demo_stream_menu(&mut self, ui: &mut egui::Ui, menu: DemoMenu) {
        use crate::session_page::HostExit;
        use crate::stream_menu;
        use crate::stream_overlay_widgets::live_bitrate::{Action, Editor};
        use crate::strings::tr;
        use crate::ui::control_center as center;
        use nightjar_policy::control_center::{Gates, Module, Surface};
        use nightjar_policy::overlay::Health;
        use nightjar_policy::stream_menu::{BitrateEditor, LiveBitrate};
        let ctx = ui.ctx().clone();
        let full = ctx.content_rect();
        if menu == DemoMenu::White {
            ui.painter().rect_filled(full, 0.0, egui::Color32::WHITE);
        } else {
            let still = self.demo_video.get_or_insert_with(|| video_still(&ctx));
            paint_still(&ctx, ui.painter(), still);
        }
        let available = stream_menu::Available {
            pc_keyboard: true,
            mouse: Some(true),
            overlay: true,
            shortcuts: true,
            microphone: Some(false),
            quality: true,
            clipboard: true,
            image_clipboard: true,
            host_audio: true,
            commands: true,
            session: true,
            usb: true,
            controller_settings: true,
            guests: true,
            suspend: Some(false),
            dvr: Some(false),
            // Leave and Quit game are on the row. Leave and restore PC is under Power.
            exits: vec![HostExit::End, HostExit::QuitApp],
            ..Default::default()
        };
        let dock = stream_menu::dock(
            &available,
            self.shortcuts.data.len(),
            &Default::default(),
            &Gates {
                stream_dvr: true,
                quick_suspend: available.suspend.is_some(),
                ..Gates::default()
            },
        );
        // A fresh State on every frame restarts the entrance fade and loses focus.
        let state_id = egui::Id::unique("demo-control-center");
        let mut state = match ctx.data(|d| d.get_temp::<(DemoMenu, center::State)>(state_id)) {
            Some((shown, state)) if shown == menu => state,
            _ => {
                let mut state = center::State::default();
                match menu {
                    DemoMenu::Quality => state.go(&ctx, center::View::Tune),
                    DemoMenu::More => state.go(&ctx, center::View::More),
                    DemoMenu::Grid | DemoMenu::White | DemoMenu::Confirm => {}
                }
                state
            }
        };
        let more = menu == DemoMenu::More;
        let frame = center::Frame {
            title: if more {
                tr("More")
            } else {
                "Racing Game · DEMO"
            },
            line: "120 fps · 4 ms · HEVC 10-bit",
            telemetry_dot: Some([0x45, 0xE0, 0xA0]),
            surface: Surface::Baked,
            input: crate::input_source::InputSource::Pad(crate::glyphs::Style::Xbox),
            sub_page: false,
            side: None,
            sides: None,
        };
        let vitals = center::Vitals {
            health: Health::Good,
            battery: Some(76),
            can_ease: false,
        };
        let bitrate_id = egui::Id::unique("demo-live-bitrate");
        let (mut kbps, mut mode) = ctx
            .data(|d| d.get_temp(bitrate_id))
            .unwrap_or((80_000, LiveBitrate::Manual));
        let editor = Editor {
            modes: BitrateEditor::new(
                true,
                mode == LiveBitrate::Auto,
                Some(mode == LiveBitrate::Keep),
            ),
            max_kbps: nightjar_policy::bitrate::MAX_BITRATE_KBPS,
            limit_kbps: 0,
            waiting: false,
            busy: false,
            start: None,
        };
        match menu {
            DemoMenu::Grid | DemoMenu::White => {
                let now = stream_menu::Now {
                    sound: Some((false, "80%".to_owned())),
                    screenshot: true,
                    picture: Some(editor.standing(kbps)),
                };
                let row = center::Row {
                    vitals,
                    ..stream_menu::row(&ctx, &dock, &now, Leaving::Game, Some("B"), "")
                };
                center::row(&ctx, &mut state, &frame, &row);
            }
            DemoMenu::Quality => {
                let tuning = center::Tuning {
                    settings: &[
                        ("bitrate", tr("Bitrate")),
                        ("scaling", tr("Video scaling")),
                        ("frame_generation", tr("Frame generation")),
                    ],
                    can_undo: true,
                    undo: Some("X"),
                    back: Some("B"),
                    notice: None,
                    vitals,
                };
                center::line(&ctx, &mut state, &frame, &tuning, |ui, id, focus_first| {
                    let named = |name| center::Value {
                        name,
                        enabled: true,
                    };
                    match id {
                        "bitrate" => {
                            if let Some(Action::Mode(choice)) =
                                editor.on_line(ui, &mut kbps, focus_first)
                            {
                                mode = choice;
                            }
                        }
                        "scaling" => {
                            let names = [tr("Fit"), tr("Fill (crop)"), tr("Stretch")].map(named);
                            center::values(ui, &names, 0, true, focus_first);
                        }
                        _ => {
                            let names = [tr("Off"), tr("This device"), tr("The PC")].map(named);
                            center::values(ui, &names, 1, false, focus_first);
                        }
                    }
                });
            }
            DemoMenu::More => {
                center::page(&ctx, &mut state, &dock, &frame, Some("B"), |ui, _| {
                    center::grid(ui, &dock, false, |module| match module {
                        Module::Picture => Some(editor.standing(kbps).into()),
                        Module::Audio => Some("80%".into()),
                        _ => None,
                    });
                });
            }
            DemoMenu::Confirm => {
                let page = stream_menu::Page::Confirm(HostExit::QuitApp);
                if let Some(question) = page.question(Leaving::Game) {
                    center::question(&ctx, &mut state, &frame, &question.ask(Some("B")));
                }
            }
        }
        ctx.data_mut(|d| {
            d.insert_temp(bitrate_id, (kbps, mode));
            d.insert_temp(state_id, (menu, state));
        });
    }
}
