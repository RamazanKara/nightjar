//! The in-stream Control Center on both clients. The first page links to a few actions from
//! the full menu under More. Both use the same offered tiles, states and controller buttons.
//! Return to stream and the ways out stand under every page.
//!
//! The controller's four menu buttons (Y, X, LB, RB) stay the user's own choices; the triggers
//! step through the modules. What a later PC feature adds ([`Extra`]) shows only when the PC says
//! it has that feature ([`Gates`], filled from `HostCapabilities`, never from a PC's brand).
//!
//! [`surface`] decides what the open Control Center is drawn on. Closed, it is nothing at all: no
//! window, no blur pass, no surface.

pub mod favorites;

use std::collections::BTreeMap;

use serde::Serialize;

use crate::glass_probe::Tier;
use crate::stream_menu::{self, Buttons, Cell, Hotkey, Label, Offer, UnknownTile};
use crate::viewport_scale::FormFactor;

/// A page of the Control Center.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Module {
    /// Immediate input and overlay controls, plus the shortcut library.
    Quick,
    /// Quality, the picture and how it is shown.
    Picture,
    /// The microphone and where sound plays.
    Audio,
    /// Saved clips and recording.
    Clips,
    /// The PC: its session, its graphics, its commands and files.
    Pc,
    /// On-screen controls, their layout and attached devices.
    Controller,
    /// Who else plays.
    Guests,
    /// Reconnecting and ending the PC's session.
    Power,
    /// Split screen: who plays where, the bitrate share, and a second PC beside this stream.
    Split,
}

impl Module {
    pub const ALL: [Module; 9] = [
        Module::Quick,
        Module::Picture,
        Module::Audio,
        Module::Clips,
        Module::Pc,
        Module::Controller,
        Module::Guests,
        Module::Power,
        Module::Split,
    ];

    /// The name under its icon on the rail: `key` names Android's `control_center_<key>` string
    /// and `en` is the English text the desktop translates. One short word or two, so four
    /// fit side by side on a phone.
    pub fn label(self) -> Label {
        let (key, en) = match self {
            Module::Quick => ("quick", "Quick"),
            Module::Picture => ("picture", "Picture"),
            Module::Audio => ("audio", "Audio"),
            Module::Clips => ("clips", "Clips"),
            Module::Pc => ("pc", "PC"),
            Module::Controller => ("controller", "Controller"),
            Module::Guests => ("guests", "Guests"),
            Module::Power => ("power", "Power"),
            Module::Split => ("split", "Split screen"),
        };
        Label { key, en }
    }

    /// A stable name for the JNI, icons and tests.
    pub fn key(self) -> &'static str {
        self.label().key
    }

    pub fn parse(key: &str) -> Option<Module> {
        Module::ALL.into_iter().find(|module| module.key() == key)
    }
}

/// The module a stream menu tile belongs to. The ways out that sit under every page
/// ([`FOOTER`]) and the menu's own More and Close have none.
pub fn module_of(tile: &str) -> Option<Module> {
    Some(match tile {
        "keyboard" | "controller_mouse" | "overlay" | "shortcuts" | "touch_mode" | "help" => {
            Module::Quick
        }
        // Beside the everyday actions: a game is left for a moment, not ended.
        "home_screen" => Module::Quick,
        "bitrate"
        | "rate_change"
        | "video_output"
        | "overlay_page"
        | "picture"
        | "color_lut"
        | "video_scaling"
        | "automatic_quality"
        | "automatic_bitrate"
        | "stream_size"
        | "frame_generation"
        | "monitor_switch"
        | "picture_position"
        | "flip_screen"
        | "zoom"
        | "magnifier"
        | "picture_in_picture" => Module::Picture,
        // Local stream volume and the PC's night mode / headphone surround sit beside the microphone.
        "stream_volume" | "microphone" | "mic_button" | "mic_input_device" | "night_mode"
        | "headphone_surround" | "audio_haptics" | "controller_audio" => Module::Audio,
        "native_page"
        | "server_commands"
        | "host_menu"
        | "privacy_curtain"
        | "files"
        | "host_web_ui"
        | "host_status"
        | "clipboard_send"
        | "clipboard_receive" => Module::Pc,
        "onscreen_controls"
        | "controls_below"
        | "controls_layout"
        | "cover_controls"
        | "menu_button"
        | "game_controls"
        | "usb_devices"
        | "waveform_haptics"
        | "controller_settings"
        | "pc_keyboard"
        | "mouse_cursor"
        | "keyboard_keys"
        | "remote_pointer"
        | "system_keys" => Module::Controller,
        "guests" => Module::Guests,
        "split_screen" => Module::Split,
        // Quick Suspend: the host offers one of the two, as its game runs or waits paused.
        "suspend_game" | "resume_game" | "reconnect" | "end_host_session" | "end_session" => {
            Module::Power
        }
        _ => return None,
    })
}

/// The ways out under every page, after Return to stream: leaving, then quitting the game. A
/// stream offers one of the two Quit game tiles.
pub const FOOTER: [&str; 3] = ["disconnect", "close_game", "quit_game"];

/// What the PC says it can do, as the Control Center needs it. Each is a `HostCapabilities`
/// feature of a later part of 7.0; until that part lands every client passes `false`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Gates {
    pub stream_dvr: bool,
    pub hdr_sdr_tone_map: bool,
    pub frame_warp: bool,
    pub party_audio: bool,
    pub input_deck: bool,
    pub quick_suspend: bool,
}

/// A card a later PC feature adds to a module. A client offers it like a tile; it shows only
/// when the PC has the feature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extra {
    pub id: &'static str,
    pub module: Module,
    gate: Gate,
}

/// The PC feature a gated card waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gate {
    StreamDvr,
    HdrSdrToneMap,
    FrameWarp,
    PartyAudio,
    InputDeck,
    QuickSuspend,
}

impl Extra {
    pub fn allowed(&self, gates: &Gates) -> bool {
        match self.gate {
            Gate::StreamDvr => gates.stream_dvr,
            Gate::HdrSdrToneMap => gates.hdr_sdr_tone_map,
            Gate::FrameWarp => gates.frame_warp,
            Gate::PartyAudio => gates.party_audio,
            Gate::InputDeck => gates.input_deck,
            Gate::QuickSuspend => gates.quick_suspend,
        }
    }
}

/// Every gated card, in the order its module shows them, after the module's tiles.
pub const EXTRAS: &[Extra] = &[
    Extra {
        id: "tone_map",
        module: Module::Picture,
        gate: Gate::HdrSdrToneMap,
    },
    Extra {
        id: "frame_warp",
        module: Module::Picture,
        gate: Gate::FrameWarp,
    },
    Extra {
        id: "party_mix",
        module: Module::Audio,
        gate: Gate::PartyAudio,
    },
    Extra {
        id: "save_clip",
        module: Module::Clips,
        gate: Gate::StreamDvr,
    },
    Extra {
        id: "record",
        module: Module::Clips,
        gate: Gate::StreamDvr,
    },
    Extra {
        id: "input_deck",
        module: Module::Controller,
        gate: Gate::InputDeck,
    },
    Extra {
        id: "quick_suspend",
        module: Module::Power,
        gate: Gate::QuickSuspend,
    },
];

pub fn extra(id: &str) -> Option<&'static Extra> {
    EXTRAS.iter().find(|extra| extra.id == id)
}

/// One module's page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Page {
    pub module: Module,
    /// The module's tiles followed by gated extras. Clients without a dedicated Shortcuts page
    /// can still expose individual shortcuts here.
    pub cards: Vec<Cell>,
    /// Its rows under the cards: what the menu kept one level down.
    pub rows: Vec<&'static str>,
}

impl Page {
    /// How many things can take focus on it.
    pub fn len(&self) -> usize {
        self.cards.len() + self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The Control Center for what a client offers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Dock {
    /// Shortcuts to the most useful actions on this stream, followed in the UI by More.
    pub primary: Vec<Cell>,
    /// The full menu under More. Quick is always there.
    pub pages: Vec<Page>,
    /// Return to stream, then the ways out: under every page.
    pub footer: Vec<&'static str>,
    /// What each controller button runs now: only what is offered.
    pub buttons: BTreeMap<Hotkey, &'static str>,
}

/// Three cards plus Return to stream, Leave and (where allowed) Quit game make at most
/// six actions. A restricted stream fills only from what it can do. Never offer an extra
/// keyboard or a second bitrate editor to fill a space.
fn primary(pages: &[Page]) -> Vec<Cell> {
    let card = |id: &str| {
        pages
            .iter()
            .flat_map(|page| &page.cards)
            .find(|cell| matches!(cell, Cell::Tile { id: tile, .. } if *tile == id))
    };
    let pause = card("resume_game").or_else(|| card("suspend_game"));
    let keyboard = card("keyboard").or_else(|| card("pc_keyboard"));
    let mut actions: Vec<_> = [
        keyboard.or_else(|| card("overlay")),
        card("rate_change").or_else(|| card("bitrate")),
        pause,
        keyboard.and_then(|_| card("overlay")),
        card("shortcuts"),
        card("controller_mouse"),
        card("microphone"),
        card("overlay_page"),
        card("onscreen_controls"),
        card("magnifier"),
        card("native_page"),
        card("server_commands"),
    ]
    .into_iter()
    .flatten()
    .take(3)
    .cloned()
    .collect();
    // An input-only connection can have no input permission. Use only rows that
    // already exist for this stream, and put the harmless status page first.
    for id in ["host_status", "reconnect", "controller_settings"] {
        if actions.len() >= 2 {
            break;
        }
        if pages.iter().any(|page| page.rows.contains(&id)) {
            actions.push(Cell::Tile {
                id,
                on: None,
                hotkey: None,
            });
        }
    }
    actions
}

impl Dock {
    pub fn page(&self, module: Module) -> Option<&Page> {
        self.pages.iter().find(|page| page.module == module)
    }

    /// The module a step along the rail lands on from `from`: the triggers and the rail's own
    /// arrows. It stops at both ends, so a held trigger does not spin.
    pub fn step(&self, from: Module, forward: bool) -> Module {
        let Some(at) = self.pages.iter().position(|page| page.module == from) else {
            return self.pages.first().map_or(Module::Quick, |page| page.module);
        };
        let to = if forward {
            (at + 1).min(self.pages.len() - 1)
        } else {
            at.saturating_sub(1)
        };
        self.pages[to].module
    }

    /// Where a controller button's tile is: its module, and its card there. A way out under the
    /// pages has no card.
    pub fn hotkey(&self, key: Hotkey) -> Option<(Module, usize)> {
        let id = *self.buttons.get(&key)?;
        self.pages.iter().find_map(|page| {
            let at = page
                .cards
                .iter()
                .position(|cell| matches!(cell, Cell::Tile { id: tile, .. } if *tile == id))?;
            Some((page.module, at))
        })
    }
}

/// The Control Center for these offers: [`stream_menu::TILES`] sorted directly into modules.
/// `shortcuts` is `None` where shortcuts cannot be sent. An offer may also name an
/// [`Extra`]; it shows only when `gates` allows it.
pub fn dock(
    offers: &[Offer],
    shortcuts: Option<usize>,
    buttons: &Buttons,
    gates: &Gates,
) -> Result<Dock, UnknownTile> {
    let (extras, mut tiles): (Vec<Offer>, Vec<Offer>) = offers
        .iter()
        .cloned()
        .partition(|offer| extra(&offer.id).is_some());
    // A gate alone never offers Pause. It also takes the PC's current ready/paused
    // state, and a live rate-change channel supersedes the older HTTP bitrate path.
    let offered = |id: &str| offers.iter().any(|offer| offer.id == id);
    tiles.retain(|tile| match tile.id.as_str() {
        "suspend_game" => gates.quick_suspend && !offered("resume_game"),
        "resume_game" => gates.quick_suspend,
        "bitrate" => !offered("rate_change"),
        // Older callers also offer a separate switch. A bitrate editor owns its mode.
        "automatic_bitrate" => !offered("bitrate") && !offered("rate_change"),
        "quit_game" => !offered("close_game"),
        _ => true,
    });
    let resolved_buttons = stream_menu::resolve_buttons(&tiles, buttons)?;
    let mut pages: Vec<Page> = Module::ALL
        .into_iter()
        .map(|module| Page {
            module,
            cards: Vec::new(),
            rows: Vec::new(),
        })
        .collect();
    let mut footer = vec![stream_menu::CLOSE];
    for tile in stream_menu::TILES {
        let Some(offer) = tiles.iter().find(|o| o.id == tile.id) else {
            continue;
        };
        match tile.place {
            stream_menu::Place::Grid => {
                let Some(module) = module_of(tile.id) else {
                    return Err(UnknownTile(tile.id.to_owned()));
                };
                // A tile with two buttons shows the first.
                let hotkey = Hotkey::ALL
                    .into_iter()
                    .find(|key| resolved_buttons.get(key) == Some(&tile.id));
                push_card(
                    &mut pages,
                    module,
                    Cell::Tile {
                        id: tile.id,
                        on: offer.on,
                        hotkey,
                    },
                );
            }
            stream_menu::Place::More => {
                let Some(module) = module_of(tile.id) else {
                    return Err(UnknownTile(tile.id.to_owned()));
                };
                if let Some(page) = pages.iter_mut().find(|page| page.module == module) {
                    page.rows.push(tile.id);
                }
            }
            stream_menu::Place::Footer => match module_of(tile.id) {
                // Ending the PC's session is no everyday way out: it sits in Power.
                Some(module) => {
                    push_card(
                        &mut pages,
                        module,
                        Cell::Tile {
                            id: tile.id,
                            on: offer.on,
                            hotkey: None,
                        },
                    );
                }
                None => footer.push(tile.id),
            },
        }
    }
    for gated in EXTRAS {
        let Some(offer) = extras.iter().find(|offer| offer.id == gated.id) else {
            continue;
        };
        if gated.allowed(gates) {
            push_card(
                &mut pages,
                gated.module,
                Cell::Tile {
                    id: gated.id,
                    on: offer.on,
                    hotkey: None,
                },
            );
        }
    }
    // Both apps have a dedicated page for running and editing shortcuts. Expanding it again
    // here would displace live controls and put destructive keystrokes next to common toggles.
    if let Some(count) = shortcuts.filter(|_| !tiles.iter().any(|tile| tile.id == "shortcuts")) {
        for idx in 0..count.min(crate::shortcuts::MAX_SHORTCUTS) {
            push_card(&mut pages, Module::Quick, Cell::Shortcut(idx));
        }
        if count < crate::shortcuts::MAX_SHORTCUTS {
            push_card(&mut pages, Module::Quick, Cell::Add);
        }
    }
    pages.retain(|page| page.module == Module::Quick || !page.is_empty());
    Ok(Dock {
        primary: primary(&pages),
        pages,
        footer,
        buttons: resolved_buttons,
    })
}

fn push_card(pages: &mut [Page], module: Module, cell: Cell) {
    if let Some(page) = pages.iter_mut().find(|page| page.module == module) {
        page.cards.push(cell);
    }
}

/// Where the Control Center sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    /// A sheet from the bottom edge with the rail across its top: a phone held upright.
    Sheet,
    /// A dock at the right edge with the rail down its left side: everything wide.
    Dock,
}

/// Where the Control Center sits on this screen. Only a phone held upright is too narrow for a
/// side dock; a phone on its side, a handheld, a TV and a desktop window all get the dock, so the
/// rail is where the thumb or the D-pad expects it on each.
pub fn placement(form: FormFactor, width_dp: f32, height_dp: f32) -> Placement {
    match form {
        FormFactor::Phone if width_dp < DOCK_MIN_WINDOW_DP && height_dp > width_dp => {
            Placement::Sheet
        }
        // A desktop window dragged narrower than a dock and a margin of the game.
        FormFactor::Desktop if width_dp < DOCK_MIN_WINDOW_DP && height_dp > width_dp => {
            Placement::Sheet
        }
        _ => Placement::Dock,
    }
}

/// The narrowest upright desktop window that still gets the side dock.
pub const DOCK_MIN_WINDOW_DP: f32 = 560.0;

/// What the open Control Center is drawn on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Surface {
    /// The game blurred behind it: one blur window on Android, one blur pass on the desktop.
    Blurred,
    /// An opaque tinted panel: no blur anywhere.
    Baked,
    /// Black with a rim: high contrast.
    Solid,
}

/// What the device allows this moment. All of it can change while the Control Center is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Live {
    /// The tier the interface landed on ([`crate::glass_probe`]).
    pub tier: Tier,
    /// The system composes blur between windows now (Android's `isCrossWindowBlurEnabled`; on
    /// the desktop, the renderer can sample the video).
    pub blur_available: bool,
    pub power_save: bool,
    pub thermal_severe: bool,
    pub high_contrast: bool,
}

/// What the Control Center is drawn on: `None` while it is closed, which costs nothing. Open, it
/// blurs only where the interface's own tier does and the system allows it right now; battery
/// saver, heat or blur switched off drop it to the baked panel at once. That drop is for this
/// moment only and never changes the stored tier.
pub fn surface(open: bool, live: &Live) -> Option<Surface> {
    if !open {
        return None;
    }
    Some(if live.high_contrast || live.tier == Tier::Solid {
        Surface::Solid
    } else if live.tier == Tier::Live
        && live.blur_available
        && !live.power_save
        && !live.thermal_severe
    {
        Surface::Blurred
    } else {
        Surface::Baked
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream_menu::{CLOSE, Place, TILES};

    fn everything() -> Vec<Offer> {
        TILES.iter().map(|tile| Offer::action(tile.id)).collect()
    }

    fn ids(page: &Page) -> Vec<&'static str> {
        page.cards
            .iter()
            .filter_map(|cell| {
                if let Cell::Tile { id, .. } = cell {
                    Some(*id)
                } else {
                    None
                }
            })
            .collect()
    }

    #[test]
    fn every_tile_of_the_menu_has_one_place() {
        for tile in TILES {
            let module = module_of(tile.id);
            assert_eq!(module.is_none(), FOOTER.contains(&tile.id), "{}", tile.id);
        }
        for tile in TILES {
            // Even the mutually exclusive variants (rate change/HTTP, pause/resume,
            // native/classic quit) must each have one home when offered.
            let dock = dock(
                &[Offer::action(tile.id)],
                None,
                &Buttons::new(),
                &Gates {
                    quick_suspend: true,
                    ..Gates::default()
                },
            )
            .unwrap();
            let cards = dock
                .pages
                .iter()
                .filter(|page| ids(page).contains(&tile.id))
                .count();
            let rows = dock
                .pages
                .iter()
                .filter(|page| page.rows.contains(&tile.id))
                .count();
            let footer = dock.footer.iter().filter(|id| **id == tile.id).count();
            assert_eq!(cards + rows + footer, 1, "{}", tile.id);
            // What the menu showed on its first page stays a card; its More rows stay rows.
            match tile.place {
                Place::Grid => assert_eq!(cards, 1, "{}", tile.id),
                Place::More => assert_eq!(rows, 1, "{}", tile.id),
                Place::Footer => assert_eq!(rows, 0, "{}", tile.id),
            }
        }
        let all = dock(&everything(), Some(2), &Buttons::new(), &Gates::default()).unwrap();
        assert_eq!(all.footer, [CLOSE, "disconnect", "close_game"]);
        let picture = ids(all.page(Module::Picture).unwrap());
        assert!(picture.contains(&"rate_change") && !picture.contains(&"bitrate"));
        assert!(
            !all.page(Module::Picture)
                .unwrap()
                .rows
                .contains(&"automatic_bitrate")
        );
    }

    #[test]
    fn primary_links_to_four_to_six_existing_actions_including_the_footer() {
        for offers in [
            everything(),
            // A monitor on a TV has no input and can have no bitrate control.
            vec![
                Offer::switch("overlay", false),
                Offer::action("overlay_page"),
                Offer::action("disconnect"),
            ],
            // A controller-only connection has no picture controls.
            vec![
                Offer::action("pc_keyboard"),
                Offer::action("shortcuts"),
                Offer::action("disconnect"),
            ],
            vec![
                Offer::action("host_status"),
                Offer::action("reconnect"),
                Offer::action("disconnect"),
            ],
        ] {
            let dock = dock(&offers, None, &Buttons::new(), &Gates::default()).unwrap();
            assert!((4..=6).contains(&(dock.primary.len() + dock.footer.len())));
            for cell in &dock.primary {
                assert!(dock.pages.iter().any(|page| page.cards.contains(cell)
                    || matches!(cell, Cell::Tile { id, .. } if page.rows.contains(id))));
                assert_eq!(
                    dock.primary.iter().filter(|other| *other == cell).count(),
                    1
                );
            }
        }
    }

    #[test]
    fn pause_needs_both_a_capability_and_live_state_and_never_appears_with_resume() {
        for (supported, state, expected) in [
            (false, Some("suspend_game"), None),
            (false, Some("resume_game"), None),
            (true, None, None),
            (true, Some("suspend_game"), Some("suspend_game")),
            (true, Some("resume_game"), Some("resume_game")),
        ] {
            let mut offers = vec![
                Offer::action("keyboard"),
                Offer::action("bitrate"),
                Offer::switch("overlay", true),
            ];
            offers.extend(state.map(Offer::action));
            let dock = dock(
                &offers,
                None,
                &Buttons::new(),
                &Gates {
                    quick_suspend: supported,
                    ..Gates::default()
                },
            )
            .unwrap();
            assert_eq!(
                dock.page(Module::Power).map(ids).unwrap_or_default(),
                expected.into_iter().collect::<Vec<_>>()
            );
            assert_eq!(dock.primary.len(), 3);
            assert!(
                matches!(dock.primary[2], Cell::Tile { id, .. } if id == expected.unwrap_or("overlay"))
            );
        }
        let all = dock(
            &everything(),
            None,
            &Buttons::new(),
            &Gates {
                quick_suspend: true,
                ..Gates::default()
            },
        )
        .unwrap();
        assert!(ids(all.page(Module::Power).unwrap()).contains(&"resume_game"));
        assert!(!ids(all.page(Module::Power).unwrap()).contains(&"suspend_game"));
    }

    #[test]
    fn modules_follow_the_rail_and_empty_ones_do_not_show() {
        let full = dock(&everything(), None, &Buttons::new(), &Gates::default()).unwrap();
        let modules: Vec<Module> = full.pages.iter().map(|page| page.module).collect();
        assert_eq!(
            modules,
            [
                Module::Quick,
                Module::Picture,
                Module::Audio,
                Module::Pc,
                Module::Controller,
                Module::Guests,
                Module::Power,
                Module::Split
            ]
        );
        assert!(
            full.page(Module::Clips).is_none(),
            "nothing saves clips yet"
        );
        let bare = dock(
            &[Offer::action("disconnect")],
            None,
            &Buttons::new(),
            &Gates::default(),
        )
        .unwrap();
        assert_eq!(bare.pages.len(), 1, "Quick is always there");
        assert!(bare.pages[0].is_empty());
        assert_eq!(bare.footer, [CLOSE, "disconnect"]);
    }

    #[test]
    fn quick_keeps_a_single_entry_point_for_all_saved_shortcuts() {
        for count in [0, 1, crate::shortcuts::MAX_SHORTCUTS] {
            let dock = dock(
                &everything(),
                Some(count),
                &Buttons::new(),
                &Gates::default(),
            )
            .unwrap();
            let quick = dock.page(Module::Quick).unwrap();
            assert_eq!(
                ids(quick),
                [
                    "keyboard",
                    "controller_mouse",
                    "overlay",
                    "shortcuts",
                    "touch_mode",
                    "home_screen"
                ]
            );
            assert_eq!(quick.cards.len(), 6);
            assert_eq!(quick.rows, ["help"]);
            assert_eq!(dock.hotkey(Hotkey::Lb), Some((Module::Quick, 3)));
        }
    }

    #[test]
    fn inline_shortcuts_are_reachable_if_the_client_lacks_a_shortcuts_page() {
        let inline = dock(
            &[Offer::action("keyboard")],
            Some(2),
            &Buttons::new(),
            &Gates::default(),
        )
        .unwrap();
        let quick = inline.page(Module::Quick).unwrap();
        assert_eq!(
            quick.cards[1..],
            [Cell::Shortcut(0), Cell::Shortcut(1), Cell::Add]
        );
        let none = dock(
            &[Offer::action("keyboard")],
            None,
            &Buttons::new(),
            &Gates::default(),
        )
        .unwrap();
        assert_eq!(none.page(Module::Quick).unwrap().cards.len(), 1);
    }

    #[test]
    fn related_actions_travel_together_and_assigned_buttons_follow_them() {
        let mut buttons = Buttons::new();
        buttons.insert(Hotkey::X, "clipboard_send".into());
        let d = dock(&everything(), Some(0), &buttons, &Gates::default()).unwrap();
        for id in ["clipboard_send", "clipboard_receive"] {
            assert_eq!(module_of(id), Some(Module::Pc));
        }
        for id in [
            "pc_keyboard",
            "mouse_cursor",
            "keyboard_keys",
            "controls_below",
        ] {
            assert_eq!(module_of(id), Some(Module::Controller));
        }
        for id in ["zoom", "magnifier", "picture_in_picture", "overlay_page"] {
            assert_eq!(module_of(id), Some(Module::Picture));
        }
        let (module, index) = d.hotkey(Hotkey::X).unwrap();
        assert_eq!(module, Module::Pc);
        assert_eq!(ids(d.page(module).unwrap())[index], "clipboard_send");
    }

    #[test]
    fn the_pcs_sound_switches_are_on_audio() {
        for tile in ["night_mode", "headphone_surround", "microphone"] {
            assert_eq!(module_of(tile), Some(Module::Audio), "{tile}");
        }
    }

    #[test]
    fn the_buttons_stay_the_users() {
        let mut buttons = Buttons::new();
        buttons.insert(Hotkey::Y, "microphone".into());
        let dock = dock(&everything(), None, &buttons, &Gates::default()).unwrap();
        assert_eq!(dock.buttons.get(&Hotkey::Y), Some(&"microphone"));
        assert_eq!(dock.hotkey(Hotkey::Y), Some((Module::Audio, 0)));
        assert_eq!(
            dock.hotkey(Hotkey::X).map(|(module, _)| module),
            Some(Module::Quick)
        );
        let audio = dock.page(Module::Audio).unwrap();
        assert_eq!(
            audio.cards[0],
            Cell::Tile {
                id: "microphone",
                on: None,
                hotkey: Some(Hotkey::Y)
            }
        );
    }

    #[test]
    fn a_switch_keeps_its_state() {
        let offers = [
            Offer::switch("microphone", true),
            Offer::switch("overlay", false),
            Offer::switch("end_session", false),
        ];
        let dock = dock(&offers, None, &Buttons::new(), &Gates::default()).unwrap();
        assert_eq!(
            dock.page(Module::Audio).unwrap().cards,
            [Cell::Tile {
                id: "microphone",
                on: Some(true),
                hotkey: None
            }]
        );
        assert_eq!(
            dock.page(Module::Power).unwrap().cards,
            [Cell::Tile {
                id: "end_session",
                on: Some(false),
                hotkey: None
            }]
        );
        assert_eq!(dock.footer, [CLOSE]);
    }

    #[test]
    fn a_gated_card_needs_the_pcs_feature() {
        let offers = [
            Offer::action("keyboard"),
            Offer::action("save_clip"),
            Offer::action("quick_suspend"),
        ];
        let closed = dock(&offers, None, &Buttons::new(), &Gates::default()).unwrap();
        assert!(closed.page(Module::Clips).is_none() && closed.page(Module::Power).is_none());
        let open = dock(
            &offers,
            None,
            &Buttons::new(),
            &Gates {
                stream_dvr: true,
                ..Gates::default()
            },
        )
        .unwrap();
        assert_eq!(ids(open.page(Module::Clips).unwrap()), ["save_clip"]);
        assert!(
            open.page(Module::Power).is_none(),
            "one feature opens only its own cards"
        );
        // A gate alone shows nothing: the client has to offer the card too.
        let unoffered = dock(
            &[Offer::action("keyboard")],
            None,
            &Buttons::new(),
            &Gates {
                stream_dvr: true,
                ..Gates::default()
            },
        )
        .unwrap();
        assert!(unoffered.page(Module::Clips).is_none());
        for gated in EXTRAS {
            assert!(!gated.allowed(&Gates::default()), "{}", gated.id);
            assert!(
                stream_menu::tile(gated.id).is_none(),
                "{} is also a tile",
                gated.id
            );
        }
    }

    #[test]
    fn an_unknown_offer_is_an_error() {
        assert_eq!(
            dock(
                &[Offer::action("warp_drive")],
                None,
                &Buttons::new(),
                &Gates::default()
            ),
            Err(UnknownTile("warp_drive".into()))
        );
    }

    #[test]
    fn the_rail_stops_at_its_ends() {
        let dock = dock(&everything(), None, &Buttons::new(), &Gates::default()).unwrap();
        assert_eq!(dock.step(Module::Quick, true), Module::Picture);
        assert_eq!(dock.step(Module::Quick, false), Module::Quick);
        assert_eq!(
            dock.step(Module::Audio, true),
            Module::Pc,
            "Clips is skipped while it has nothing"
        );
        assert_eq!(dock.step(Module::Power, true), Module::Split);
        assert_eq!(dock.step(Module::Split, true), Module::Split);
        assert_eq!(
            dock.step(Module::Clips, true),
            Module::Quick,
            "a module that is not shown starts over"
        );
    }

    #[test]
    fn module_names_are_stable_and_short() {
        for module in Module::ALL {
            assert_eq!(Module::parse(module.key()), Some(module));
            assert!(module.label().en.chars().count() <= 12, "{module:?}");
        }
        assert_eq!(Module::parse("more"), None);
    }

    #[test]
    fn only_an_upright_phone_gets_the_sheet() {
        assert_eq!(placement(FormFactor::Phone, 393.0, 852.0), Placement::Sheet);
        assert_eq!(placement(FormFactor::Phone, 322.0, 792.0), Placement::Sheet);
        assert_eq!(placement(FormFactor::Phone, 673.0, 841.0), Placement::Dock);
        assert_eq!(placement(FormFactor::Phone, 841.0, 673.0), Placement::Dock);
        assert_eq!(placement(FormFactor::Phone, 852.0, 393.0), Placement::Dock);
        assert_eq!(
            placement(FormFactor::Handheld, 1280.0, 720.0),
            Placement::Dock
        );
        assert_eq!(placement(FormFactor::Tv, 960.0, 540.0), Placement::Dock);
        assert_eq!(
            placement(FormFactor::Desktop, 1280.0, 800.0),
            Placement::Dock
        );
        assert_eq!(
            placement(FormFactor::Desktop, 480.0, 900.0),
            Placement::Sheet
        );
    }

    #[test]
    fn closed_costs_nothing_and_open_blurs_only_when_allowed() {
        let live = Live {
            tier: Tier::Live,
            blur_available: true,
            power_save: false,
            thermal_severe: false,
            high_contrast: false,
        };
        assert_eq!(surface(false, &live), None);
        assert_eq!(surface(true, &live), Some(Surface::Blurred));
        for dropped in [
            Live {
                blur_available: false,
                ..live
            },
            Live {
                power_save: true,
                ..live
            },
            Live {
                thermal_severe: true,
                ..live
            },
            Live {
                tier: Tier::Baked,
                ..live
            },
        ] {
            assert_eq!(surface(true, &dropped), Some(Surface::Baked), "{dropped:?}");
            assert_eq!(surface(false, &dropped), None);
        }
        assert_eq!(
            surface(
                true,
                &Live {
                    high_contrast: true,
                    ..live
                }
            ),
            Some(Surface::Solid)
        );
        assert_eq!(
            surface(
                true,
                &Live {
                    tier: Tier::Solid,
                    ..live
                }
            ),
            Some(Surface::Solid)
        );
    }

    #[test]
    fn the_stream_volume_keeps_audio_on_a_pc_without_a_microphone_or_sound_of_its_own() {
        let dock = dock(
            &[
                Offer::action("stream_volume"),
                Offer::action("monitor_switch"),
                Offer::action("privacy_curtain"),
                Offer::action("disconnect"),
            ],
            None,
            &Buttons::new(),
            &Gates::default(),
        )
        .unwrap();
        let shown: Vec<Module> = dock.pages.iter().map(|page| page.module).collect();
        // Quick is always there: its tiles are the player's own to add.
        assert_eq!(
            shown,
            [Module::Quick, Module::Picture, Module::Audio, Module::Pc]
        );
    }
}
