//! Exercise the live drawer over a synthetic stream. Only the effects that need a session
//! (the clipboard, commands, shortcuts, the picture's settings and exits) stop at the test boundary.

use super::*;
use egui::{Event, Key, Modifiers, accesskit};
use nightjar_policy::control_center::Module;
use nightjar_policy::stream_menu::{Buttons, Hotkey};
use pages::{Choice, Controls};
use session_page::HostExit;
use stream_menu::{Chosen, Leave, Page};

const LONG: &str =
    "Restore the living room display layout and switch the game back to the main monitor";

struct Menu {
    ctx: egui::Context,
    overlay: StreamOverlay,
    swap: bool,
    dock: nightjar_policy::control_center::Dock,
    shortcuts: shortcuts::Shortcuts,
    commands: Vec<String>,
    pending: Option<usize>,
    /// The one setting of the tuning line, on its first value until a test changes it.
    scaling: usize,
    /// A PC without anything to tune while it streams has no tuning line.
    tunes: bool,
    /// More has the way to Nightjar's settings, as on an iPhone.
    app_settings: bool,
    actions: Vec<Choice>,
    exits: Vec<Leave>,
    /// How often the PC was asked how it stands.
    asked: usize,
    tree: Option<accesskit::TreeUpdate>,
}

impl Menu {
    fn new(leaving: Leaving) -> Self {
        theme::own_palette();
        shortcuts::isolate_thread_hotkeys_for_test();
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        theme::set_over_video(&ctx, true);
        ctx.enable_accesskit();
        let mut shortcuts = shortcuts::Shortcuts::default();
        shortcuts
            .save(None, "Map", &["M".to_string()], "desktop")
            .unwrap();
        let available = stream_menu::Available {
            shortcuts: true,
            microphone: Some(false),
            quality: true,
            clipboard: true,
            commands: true,
            exits: vec![HostExit::QuitApp],
            ..Default::default()
        };
        let buttons = Buttons::from([
            (Hotkey::Y, "disconnect".into()),
            (Hotkey::X, "quit_game".into()),
            (Hotkey::Lb, "clipboard_send".into()),
            (Hotkey::Rb, "server_commands".into()),
        ]);
        let dock = stream_menu::dock(
            &available,
            shortcuts.data.len(),
            &buttons,
            &Gates::default(),
        );
        let mut overlay = StreamOverlay::default();
        overlay.leaving = leaving;
        let mut menu = Self {
            ctx,
            overlay,
            swap: false,
            dock,
            shortcuts,
            commands: vec!["Mute".into(), String::new(), LONG.into()],
            pending: None,
            scaling: 0,
            tunes: true,
            app_settings: false,
            actions: Vec::new(),
            exits: Vec::new(),
            asked: 0,
            tree: None,
        };
        menu.settle();
        menu
    }

    fn frame(&mut self, events: Vec<Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            events,
            ..Default::default()
        };
        let overlay = &mut self.overlay;
        self.asked += usize::from(overlay.menu.asks());
        let mut output = self.ctx.run_ui(input, |ui| {
            let frame = center::Frame {
                title: overlay.menu.title(overlay.leaving),
                line: "Demo",
                telemetry_dot: None,
                surface: surface(ui.ctx()),
                input: overlay.input,
                sub_page: overlay.menu.page != Page::Grid,
                side: None,
                sides: None,
            };
            let settings: &[_] = if self.tunes {
                &[("scaling", "Video scaling")]
            } else {
                &[]
            };
            let around = Around {
                favorites: String::new(),
                curtain: None,
                now: stream_menu::Now::default(),
                vitals: center::Vitals::default(),
                app_settings: self.app_settings,
                notice: None,
                settings,
                can_undo: self.scaling != 0,
                swap: self.swap,
                leaving: overlay.leaving,
            };
            let mut choice = Choice::Stay;
            let done = drawer(
                ui.ctx(),
                &self.dock,
                &frame,
                &mut overlay.menu,
                &around,
                |ui, part| match part {
                    Part::Page(input) => {
                        choice = Controls {
                            platform: nightjar_policy::http::HostPlatform::Windows,
                            shortcuts: &mut self.shortcuts,
                            commands: &self.commands,
                            tiles: &[],
                            pending_command: &mut self.pending,
                            command_focus: &mut overlay.command_focus,
                        }
                        .page(ui, input);
                    }
                    Part::Setting(id, focus_first) => {
                        assert_eq!(id, "scaling");
                        let values = ["Fit", "Fill", "Stretch"].map(|name| center::Value {
                            name,
                            enabled: true,
                        });
                        let now = self.scaling;
                        if let Some(at) = center::values(ui, &values, now, false, focus_first) {
                            self.scaling = at;
                        }
                    }
                },
            );
            match done.act {
                Some(Act::Card(chosen)) => choice = Choice::of(chosen),
                Some(Act::Undo) => self.scaling = 0,
                Some(act) => panic!("nothing here asks for {act:?}"),
                None => {}
            }
            if done.back {
                overlay.menu.back_from_page(ui.ctx(), &mut self.pending);
            }
            match choice {
                Choice::Stay => {}
                Choice::Open(next) => overlay.menu.change(ui.ctx(), next),
                action => self.actions.push(action),
            }
            self.exits.extend(done.leave);
        });
        output.textures_delta.clear();
        self.tree = output.platform_output.accesskit_update;
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.frame(Vec::new());
        }
    }

    fn node(&self, label: &str) -> &(accesskit::NodeId, accesskit::Node) {
        let tree = self.tree.as_ref().unwrap();
        tree.nodes
            .iter()
            .find(|(_, n)| {
                n.label().is_some_and(|s| {
                    s == label
                        || s.strip_prefix(label)
                            .is_some_and(|tail| tail.starts_with(", "))
                })
            })
            .unwrap_or_else(|| {
                panic!(
                    "missing {label} in {:?}",
                    tree.nodes
                        .iter()
                        .filter_map(|(_, n)| n.label())
                        .collect::<Vec<_>>()
                )
            })
    }

    fn shows(&self, label: &str) -> bool {
        let nodes = &self.tree.as_ref().unwrap().nodes;
        nodes.iter().any(|(_, node)| {
            node.label()
                .is_some_and(|name| name.split(", ").next() == Some(label))
        })
    }

    #[track_caller]
    fn focus(&self, label: &str) {
        let tree = self.tree.as_ref().unwrap();
        let actual = tree
            .nodes
            .iter()
            .find(|(id, _)| *id == tree.focus)
            .and_then(|(_, n)| n.label());
        assert_eq!(
            tree.focus,
            self.node(label).0,
            "expected {label} to have focus, got {actual:?}"
        );
    }

    fn click(&mut self, label: &str) {
        let bounds = self.node(label).1.bounds().unwrap();
        let pos = egui::pos2(
            (bounds.x0 + bounds.x1) as f32 * 0.5,
            (bounds.y0 + bounds.y1) as f32 * 0.5,
        );
        self.overlay.input = input_source::InputSource::None;
        self.frame(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.frame(vec![Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        self.settle();
    }

    /// Turns the wheel over `label` until its page is at the end.
    fn wheel_down(&mut self, label: &str) {
        let bounds = self.node(label).1.bounds().unwrap();
        let over = egui::pos2(bounds.x0 as f32 + 8.0, bounds.y0 as f32 + 8.0);
        self.overlay.input = input_source::InputSource::None;
        self.frame(vec![Event::PointerMoved(over)]);
        self.frame(vec![Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -2000.0),
            phase: egui::TouchPhase::Move,
            modifiers: Modifiers::NONE,
            source: egui::MouseWheelSource::Unknown,
        }]);
        for _ in 0..10 {
            self.settle();
        }
    }

    fn key(&mut self, key: Key, mods: Modifiers) {
        self.overlay.input = input_source::InputSource::Keyboard;
        self.frame(
            gui::tap(key)
                .into_iter()
                .map(|mut event| {
                    if let Event::Key { modifiers, .. } = &mut event {
                        *modifiers = mods;
                    }
                    event
                })
                .collect(),
        );
        self.settle();
    }

    fn handle_back(&mut self, event: &SDL_Event) -> bool {
        self.overlay.input = input_source::of(event, |_| Some(SDL_GAMEPAD_TYPE_XBOXONE)).unwrap();
        let back = overlay::menu_back(event, self.swap);
        let step = menu_step(
            None,
            back,
            false,
            false,
            false,
            self.overlay.menu.is_nested(),
        );
        if step == MenuStep::Pass {
            return false;
        }
        assert_eq!(step, MenuStep::ClosePage);
        self.overlay
            .menu
            .back_from_page(&self.ctx, &mut self.pending);
        self.settle();
        true
    }

    fn escape(&mut self) {
        let mut event = SDL_Event::default();
        event.key.r#type = SDL_EVENT_KEY_DOWN;
        event.key.which = SDL_KeyboardID(1);
        event.key.down = true;
        event.key.scancode = SDL_SCANCODE_ESCAPE;
        assert!(self.handle_back(&event));
    }

    fn button(&mut self, button: SDL_GamepadButton) {
        let mut event = SDL_Event::default();
        event.gbutton.r#type = SDL_EVENT_GAMEPAD_BUTTON_DOWN;
        event.gbutton.down = true;
        event.gbutton.button = button.0 as u8;
        if self.handle_back(&event) {
            return;
        }
        assert!(self.overlay.menu.button(button));
        self.settle();
    }

    fn access(&mut self, label: &str, action: accesskit::Action) {
        let target_node = self.node(label).0;
        self.frame(vec![Event::AccessKitActionRequest(
            accesskit::ActionRequest {
                action,
                target_tree: accesskit::TreeId::ROOT,
                target_node,
                data: None,
            },
        )]);
        self.settle();
    }
}

#[test]
fn more_is_one_level_down_and_returns_to_its_opener() {
    let mut menu = Menu::new(Leaving::Game);
    for label in [
        "Microphone",
        "Overlay",
        "Return to stream",
        "Picture",
        "Send clipboard",
        "More",
        "Leave",
        "Quit game",
    ] {
        menu.node(label);
    }
    menu.focus("Return to stream");
    for label in ["Quick", "PC", "Power"] {
        assert!(!menu.shows(label), "hidden on the row: {label}");
    }
    menu.click("More");
    menu.click("PC");
    assert_eq!(menu.overlay.menu.center.tab, Module::Pc);
    assert!(menu.shows("Get clipboard"));
    menu.click("Back");
    menu.focus("PC");
    menu.click("Back");
    menu.focus("More");
    menu.key(Key::Enter, Modifiers::NONE);
    menu.focus("Quick");
    menu.key(Key::Enter, Modifiers::NONE);
    assert_eq!(menu.overlay.menu.center.tab, Module::Quick);
    menu.escape();
    menu.focus("Quick");
    menu.escape();
    menu.focus("More");
    assert!(menu.actions.is_empty() && menu.exits.is_empty());
}

/// The PC is asked about its displays, its curtain and its game's frames once as the menu opens. Split
/// screen's other side is another PC under the menu that stays open where it was: that one is asked too.
#[test]
fn each_side_of_split_screen_is_asked_for_its_own_controls() {
    let mut menu = Menu::new(Leaving::Game);
    assert_eq!(menu.asked, 1);
    menu.click("More");
    menu.click("PC");
    assert_eq!(menu.asked, 1, "the menu only turned a page");
    for side in 2..4 {
        // As `split_show_side` does.
        let center = menu.overlay.menu.center.clone();
        menu.overlay.menu.closed();
        menu.overlay.menu.center = center;
        menu.overlay.forget_pc();
        assert!(menu.overlay.menu.center.is_open());
        menu.settle();
        assert_eq!(menu.asked, side);
        assert!(menu.shows("Get clipboard"), "the page stays");
    }
    menu.overlay.menu.closed();
    menu.settle();
    assert_eq!(menu.asked, 4, "opened again");
}

#[test]
fn keyboard_pointer_and_accessibility_reach_both_clipboard_directions() {
    let mut menu = Menu::new(Leaving::Game);
    menu.focus("Return to stream");
    menu.key(Key::Tab, Modifiers::CTRL);
    assert_eq!(menu.overlay.menu.center.tab, Module::Quick);
    menu.key(Key::Tab, Modifiers::CTRL);
    assert_eq!(menu.overlay.menu.center.tab, Module::Picture);
    menu.key(Key::Tab, Modifiers::CTRL);
    assert_eq!(menu.overlay.menu.center.tab, Module::Audio);
    menu.focus("Microphone");
    menu.key(Key::Tab, Modifiers::CTRL);
    assert_eq!(menu.overlay.menu.center.tab, Module::Pc);
    menu.click("Send clipboard");
    menu.access("Get clipboard", accesskit::Action::Focus);
    menu.focus("Get clipboard");
    menu.access("Get clipboard", accesskit::Action::Click);
    assert!(
        matches!(
            menu.actions.as_slice(),
            [
                Choice::Card(Chosen::Tile("clipboard_send")),
                Choice::Card(Chosen::Tile("clipboard_receive"))
            ]
        ),
        "{:?}",
        menu.actions
    );
    menu.key(Key::Tab, Modifiers::CTRL | Modifiers::SHIFT);
    assert_eq!(menu.overlay.menu.center.tab, Module::Audio);
    // The keyboard went past More, so one step back is the row.
    menu.escape();
    menu.focus("Return to stream");
    menu.actions.clear();
    menu.click("Send clipboard");
    assert!(matches!(
        menu.actions.as_slice(),
        [Choice::Card(Chosen::Tile("clipboard_send"))]
    ));
    assert!(menu.exits.is_empty());
}

#[test]
fn controller_commands_cancel_back_and_restore_the_chosen_row() {
    let mut menu = Menu::new(Leaving::Game);
    menu.button(SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER);
    assert_eq!(menu.overlay.menu.page, Page::Commands);
    assert_eq!(menu.node("Back").1.label(), Some("Back, B"));
    menu.focus("Mute");
    menu.key(Key::ArrowDown, Modifiers::NONE);
    menu.focus(LONG);
    menu.key(Key::Enter, Modifiers::NONE);
    assert_eq!(menu.pending, Some(2));
    menu.focus("Cancel");
    menu.key(Key::Enter, Modifiers::NONE);
    assert!(menu.pending.is_none());
    menu.focus(LONG);
    menu.click(LONG);
    assert_eq!(menu.node("Back").1.label(), Some("Back"));
    menu.escape();
    menu.focus(LONG);
    menu.click("Mute");
    menu.click("Back");
    menu.focus("Mute");
    menu.button(SDL_GAMEPAD_BUTTON_BACK);
    menu.focus("Return to stream");
    menu.click("More");
    menu.click("PC");
    menu.click("PC commands");
    menu.escape();
    menu.focus("PC commands");
    assert!(menu.actions.is_empty() && menu.exits.is_empty());
}

/// Nothing on a sub-page ends the stream, so neither an open question nor a half-written shortcut is lost to
/// a way out, and the controller's buttons for one wait until the page is left.
#[test]
fn a_sub_page_has_no_way_out_beside_what_it_asks() {
    for leaving in [Leaving::Game, Leaving::QuitsGame, Leaving::Desktop] {
        let mut menu = Menu::new(leaving);
        let leaves = |menu: &mut Menu| {
            for label in ["Leave", "Quit game"] {
                assert!(
                    !menu.shows(label),
                    "{label} beside {:?}",
                    menu.overlay.menu.page
                );
            }
            let page = menu.overlay.menu.page.clone();
            menu.button(SDL_GAMEPAD_BUTTON_NORTH);
            menu.button(SDL_GAMEPAD_BUTTON_WEST);
            assert_eq!(menu.overlay.menu.page, page);
            assert!(menu.exits.is_empty());
        };
        menu.click("More");
        menu.click("PC");
        menu.click("PC commands");
        menu.click(LONG);
        menu.focus("Cancel");
        leaves(&mut menu);
        assert_eq!(menu.pending, Some(2));
        menu.focus("Cancel");
        for label in ["Cancel", "Run command"] {
            let rect = menu.node(label).1.bounds().unwrap();
            assert!(rect.y1 - rect.y0 >= 48.0);
        }
        menu.click("Run command");
        assert!(matches!(menu.actions.as_slice(), [Choice::Run(2)]));
        assert!(menu.pending.is_none());
        menu.focus(LONG);
        menu.escape();
        menu.focus("PC commands");
        menu.escape();
        menu.focus("PC");

        menu.actions.clear();
        menu.click("Quick");
        menu.click("Shortcuts");
        menu.access("Add shortcut", accesskit::Action::Click);
        assert!(matches!(menu.overlay.menu.page, Page::Editor(_)));
        menu.access("Shortcut name", accesskit::Action::Focus);
        menu.frame(vec![Event::Text("Quick chat".to_owned())]);
        menu.settle();
        let draft = menu.overlay.menu.page.clone();
        assert!(matches!(&draft, Page::Editor(draft) if draft.name == "Quick chat"));
        leaves(&mut menu);
        menu.escape();
        assert_eq!(menu.overlay.menu.page, Page::Shortcuts);
        menu.swap = true;
        menu.button(SDL_GAMEPAD_BUTTON_SOUTH);
        menu.focus("Shortcuts");
        assert!(menu.actions.is_empty() && menu.exits.is_empty());
    }
}

#[test]
fn clicking_shortcuts_then_escape_or_back_restores_the_card() {
    let mut menu = Menu::new(Leaving::Game);
    menu.click("More");
    menu.click("Quick");
    menu.click("Shortcuts");
    menu.focus("Map");
    menu.escape();
    menu.focus("Shortcuts");
    menu.key(Key::Enter, Modifiers::NONE);
    // Back stays in the header, however far the page is scrolled.
    menu.wheel_down("Map");
    menu.click("Back");
    menu.focus("Shortcuts");
    assert!(menu.actions.is_empty() && menu.exits.is_empty());
}

/// The PC's desktop has no game to quit: Leave is the one way out, and it is direct.
#[test]
fn the_desktop_is_left_by_leave_alone() {
    let mut menu = Menu::new(Leaving::Desktop);
    assert!(menu.shows("Leave") && !menu.shows("Quit game"));
    menu.click("Leave");
    assert_eq!(menu.exits, [Leave::Disconnect]);
}

#[test]
fn ordinary_disconnect_is_direct_but_quit_requires_an_explicit_confirmation() {
    let mut menu = Menu::new(Leaving::Game);
    menu.click("Leave");
    assert_eq!(menu.exits, [Leave::Disconnect]);
    // A press too many returns to the game, as it does on the row.
    let mut menu = Menu::new(Leaving::Game);
    menu.click("Quit game");
    menu.focus("Return to stream");
    menu.key(Key::Enter, Modifiers::NONE);
    assert_eq!(menu.exits, [Leave::Close]);
    let mut menu = Menu::new(Leaving::Game);
    menu.click("Quit game");
    menu.click("Cancel");
    assert!(menu.exits.is_empty());
    assert_eq!(menu.overlay.menu.page, Page::Grid);
    menu.focus("Quit game");
    menu.button(SDL_GAMEPAD_BUTTON_WEST);
    menu.focus("Return to stream");
    menu.key(Key::ArrowRight, Modifiers::NONE);
    menu.focus("Quit game");
    menu.key(Key::Enter, Modifiers::NONE);
    assert_eq!(menu.exits, [Leave::Exit(HostExit::QuitApp)]);
}

#[test]
fn quitting_cannot_be_confirmed_after_the_session_withdraws_that_action() {
    let mut menu = Menu::new(Leaving::Game);
    menu.click("Quit game");
    menu.key(Key::ArrowRight, Modifiers::NONE);
    menu.focus("Quit game");
    menu.dock.footer.retain(|id| *id != "quit_game");
    menu.key(Key::Enter, Modifiers::NONE);
    assert!(menu.exits.is_empty());
    assert_eq!(menu.overlay.menu.page, Page::Grid);
    // The button binding still names the old action. It cannot reopen the question.
    menu.overlay.menu.hotkey = Some(Hotkey::X);
    menu.frame(Vec::new());
    assert_eq!(menu.overlay.menu.page, Page::Grid);
    assert!(menu.exits.is_empty());
}

#[test]
fn controller_disconnect_and_quit_on_leave_never_bypass_the_question() {
    for leaving in [Leaving::Game, Leaving::QuitsGame] {
        let auto_quit = leaving == Leaving::QuitsGame;
        let mut menu = Menu::new(leaving);
        let way_out = if auto_quit { "Quit game" } else { "Leave" };
        if auto_quit {
            assert!(menu.shows("Quit game") && !menu.shows("Leave"));
            let nodes = &menu.tree.as_ref().unwrap().nodes;
            let exits = nodes.iter().filter_map(|(_, node)| node.label());
            let exits = exits.filter(|name| name.split(", ").next() == Some("Quit game"));
            assert_eq!(exits.count(), 1);
            // A separately assigned Quit button is still bound, and still asks first.
            menu.button(SDL_GAMEPAD_BUTTON_WEST);
            menu.focus("Return to stream");
            menu.escape();
            assert!(menu.exits.is_empty());
        }
        menu.button(SDL_GAMEPAD_BUTTON_NORTH);
        assert_eq!(menu.overlay.menu.title(leaving), way_out);
        assert!(menu.shows("Cancel"));
        menu.button(SDL_GAMEPAD_BUTTON_EAST);
        assert_eq!(menu.overlay.menu.page, Page::Grid);
        menu.focus("Return to stream");
        if auto_quit {
            menu.click("Quit game");
        } else {
            menu.button(SDL_GAMEPAD_BUTTON_NORTH);
        }
        menu.focus("Return to stream");
        menu.key(Key::Tab, Modifiers::CTRL);
        assert_eq!(menu.overlay.menu.page, Page::ConfirmDisconnect);
        menu.click("Cancel");
        assert_eq!(menu.overlay.menu.page, Page::Grid);
        assert!(menu.exits.is_empty());
        menu.button(SDL_GAMEPAD_BUTTON_NORTH);
        menu.access(way_out, accesskit::Action::Click);
        assert_eq!(menu.exits, [Leave::Disconnect]);
    }
}

/// Settings under More leaves the stream, so it asks first, and Cancel goes back to More.
#[test]
fn the_way_to_the_settings_asks_before_it_leaves_the_stream() {
    let mut menu = Menu::new(Leaving::Game);
    menu.app_settings = true;
    menu.click("More");
    menu.click("Settings");
    assert_eq!(menu.overlay.menu.page, Page::ConfirmSettings);
    assert!(menu.shows("Cancel"));
    menu.focus("Return to stream");
    menu.click("Cancel");
    assert_eq!(menu.overlay.menu.page, Page::Grid);
    assert_eq!(menu.overlay.menu.center.view(), center::View::More);
    assert!(menu.actions.is_empty() && menu.exits.is_empty());
    menu.click("Settings");
    menu.access("Leave", accesskit::Action::Click);
    assert!(
        matches!(
            menu.actions[..],
            [Choice::Card(Chosen::Tile(center::SETTINGS))]
        ),
        "{:?}",
        menu.actions
    );
}

/// The question comes back to the page it was asked on, with the focus where it was.
#[test]
fn a_question_asked_on_a_module_returns_to_it() {
    let mut menu = Menu::new(Leaving::Game);
    menu.key(Key::Tab, Modifiers::CTRL);
    menu.key(Key::Tab, Modifiers::CTRL);
    menu.key(Key::Tab, Modifiers::CTRL);
    menu.focus("Microphone");
    menu.button(SDL_GAMEPAD_BUTTON_NORTH);
    assert_eq!(menu.overlay.menu.page, Page::ConfirmDisconnect);
    menu.button(SDL_GAMEPAD_BUTTON_EAST);
    assert_eq!(menu.overlay.menu.page, Page::Grid);
    assert_eq!(menu.overlay.menu.center.view(), center::View::Module);
    menu.focus("Microphone");
    assert!(menu.exits.is_empty());
}

#[test]
fn a_controller_trigger_steps_groups_and_a_hotkey_selects_the_clipboard_card() {
    let mut menu = Menu::new(Leaving::Game);
    // One step for each pull, however long it is held: on the row from group to group.
    for (value, label) in [
        (20000, "Picture"),
        (32000, "Picture"),
        (0, "Picture"),
        (17000, "Quit game"),
        (0, "Quit game"),
    ] {
        menu.overlay.menu.trigger(true, value, false);
        menu.settle();
        menu.focus(label);
    }
    menu.key(Key::Tab, Modifiers::CTRL);
    for (value, tab) in [
        (20000, Module::Picture),
        (32000, Module::Picture),
        (0, Module::Picture),
        (17000, Module::Audio),
    ] {
        menu.overlay.menu.trigger(true, value, false);
        menu.settle();
        assert_eq!(menu.overlay.menu.center.tab, tab);
    }
    menu.button(SDL_GAMEPAD_BUTTON_LEFT_SHOULDER);
    menu.focus("Send clipboard");
    assert!(matches!(
        menu.actions.as_slice(),
        [Choice::Card(Chosen::Tile("clipboard_send"))]
    ));
    menu.click("Return to stream");
    assert_eq!(menu.exits, [Leave::Close]);
}

/// Picture opens its line over the game; the controller's left button takes the changes back there and
/// never runs what it is assigned to on the row.
#[test]
fn the_picture_is_tuned_on_its_line_and_undone_with_one_button() {
    let mut menu = Menu::new(Leaving::Game);
    menu.click("Picture");
    assert_eq!(menu.overlay.menu.center.view(), center::View::Tune);
    menu.click("Fill");
    assert_eq!(menu.scaling, 1);
    menu.button(SDL_GAMEPAD_BUTTON_WEST);
    assert_eq!((menu.scaling, &menu.overlay.menu.page), (0, &Page::Grid));
    assert_eq!(menu.overlay.menu.center.view(), center::View::Tune);
    menu.button(SDL_GAMEPAD_BUTTON_EAST);
    menu.focus("Picture");
    assert_eq!(menu.overlay.menu.center.view(), center::View::Row);
    assert!(menu.actions.is_empty() && menu.exits.is_empty());

    // Where nothing can be tuned while it plays, Picture is its page.
    menu.tunes = false;
    menu.click("Picture");
    assert_eq!(menu.overlay.menu.center.view(), center::View::Module);
    assert_eq!(menu.overlay.menu.center.tab, Module::Picture);
}
