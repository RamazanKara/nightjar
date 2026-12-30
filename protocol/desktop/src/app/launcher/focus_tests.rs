//! Focus changes between the SDL event pump and the next launcher frame.

use super::helpers::window_input_focused;
use super::{
    dispatch_launcher_focus, launcher_focus_after_stream, launcher_gamepad_input_allowed,
    needs_launcher_focus,
};
use crate::gui::{self, Gui, Scale};
use egui::{Key, Pos2, Rect, Vec2};
use sdl3_sys::everything::*;

const SCALE: Scale = Scale {
    pixels_per_point: 1.0,
    density: 1.0,
    size: Vec2::new(1280.0, 720.0),
};

fn dispatch(gui: &mut Gui, kind: SDL_EventType) {
    // SAFETY: zero is valid for this SDL union and the keyboard payload.
    let mut event: SDL_Event = unsafe { std::mem::zeroed() };
    event.r#type = kind.0;
    if kind == SDL_EVENT_KEY_DOWN {
        event.key.which = SDL_KeyboardID(1);
        event.key.key = SDLK_RETURN;
        event.key.down = true;
    } else if matches!(
        kind,
        SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_BUTTON_UP
    ) {
        event.button.which = SDL_MouseID(1);
        event.button.button = SDL_BUTTON_LEFT as u8;
        event.button.down = kind == SDL_EVENT_MOUSE_BUTTON_DOWN;
    }
    if !dispatch_launcher_focus(gui, &event) {
        gui.handle(&event, SCALE);
    }
}

#[test]
fn unfocused_launcher_rejects_mouse_and_trackpad_clicks_before_same_batch_gain() {
    use nightjar_desktop_media::steam_controller_2026::Sc26PointerEvent;
    let mut gui = Gui::new();
    dispatch(&mut gui, SDL_EVENT_WINDOW_FOCUS_LOST);
    dispatch(&mut gui, SDL_EVENT_MOUSE_BUTTON_DOWN);
    dispatch(&mut gui, SDL_EVENT_MOUSE_BUTTON_UP);
    // The queried window flags can already reflect the later focus gain.
    let press = Sc26PointerEvent::Button {
        primary: true,
        down: true,
    };
    let routed = super::route_sc26_launcher_pointer(&[press], true, SCALE, &mut gui, |_, _| {
        panic!("an unfocused trackpad press reached the launcher")
    });
    assert!(!routed.user_pointer_active);
    dispatch(&mut gui, SDL_EVENT_WINDOW_FOCUS_GAINED);
    assert!(
        !gui.take_events()
            .iter()
            .any(|e| matches!(e, egui::Event::PointerButton { .. }))
    );
    dispatch(&mut gui, SDL_EVENT_MOUSE_BUTTON_DOWN);
    assert!(
        gui.take_events()
            .iter()
            .any(|e| matches!(e, egui::Event::PointerButton { pressed: true, .. }))
    );
}

/// After a fold iPhone Duo can leave the app in front without the focus, and nothing in the launcher
/// takes it back: 8.0.1 went on taking taps there.
#[test]
fn an_iphone_launcher_takes_taps_without_the_focus() {
    for kind in [
        SDL_EVENT_FINGER_DOWN,
        SDL_EVENT_FINGER_MOTION,
        SDL_EVENT_FINGER_UP,
        SDL_EVENT_MOUSE_BUTTON_DOWN,
        SDL_EVENT_KEY_DOWN,
    ] {
        assert!(!needs_launcher_focus(kind, true), "{:#x}", kind.0);
        assert!(needs_launcher_focus(kind, false), "{:#x}", kind.0);
    }
}

/// The player reads the list beside another window and turns the wheel over it.
#[test]
fn an_unfocused_launcher_still_scrolls_under_the_pointer() {
    let mut gui = Gui::new();
    dispatch(&mut gui, SDL_EVENT_WINDOW_FOCUS_LOST);
    dispatch(&mut gui, SDL_EVENT_MOUSE_WHEEL);
    assert!(!gui.window_focused());
    assert!(
        gui.take_events()
            .iter()
            .any(|e| matches!(e, egui::Event::MouseWheel { .. }))
    );
}

#[test]
fn launcher_focus_cancels_queued_keys_until_gain() {
    let mut gui = Gui::new();
    for _ in 0..2 {
        dispatch(&mut gui, SDL_EVENT_KEY_DOWN);
        for event in gui::tap(egui::Key::ArrowDown) {
            gui.push(event);
        }
        dispatch(&mut gui, SDL_EVENT_WINDOW_FOCUS_LOST);
        assert!(!gui.window_focused());
        dispatch(&mut gui, SDL_EVENT_KEY_DOWN);
        dispatch(&mut gui, SDL_EVENT_WINDOW_FOCUS_GAINED);
        assert!(gui.window_focused());
    }
    let events = gui.take_events();
    assert!(!events.iter().any(|e| matches!(e, egui::Event::Key { .. })));
    let focus: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            egui::Event::WindowFocused(focused) => Some(*focused),
            _ => None,
        })
        .collect();
    assert_eq!(focus, [false, true, false, true]);
    dispatch(&mut gui, SDL_EVENT_KEY_DOWN);
    assert!(gui.take_events().iter().any(|e| matches!(
        e,
        egui::Event::Key {
            key: egui::Key::Enter,
            pressed: true,
            ..
        }
    )));
}

/// Escape, Enter or Space still held as the stream drops: its repeats come up under the reconnecting
/// scene, where egui would take the first one for a new press.
#[test]
fn a_key_held_since_the_game_presses_nothing() {
    for key in [SDLK_ESCAPE, SDLK_RETURN, SDLK_SPACE] {
        let mut gui = Gui::new();
        for (repeat, arrives) in [(true, false), (false, true)] {
            // SAFETY: zero is valid for this SDL union and the keyboard payload.
            let mut event: SDL_Event = unsafe { std::mem::zeroed() };
            event.r#type = SDL_EVENT_KEY_DOWN.0;
            event.key.which = SDL_KeyboardID(1);
            event.key.key = key;
            event.key.down = true;
            event.key.repeat = repeat;
            gui.handle(&event, SCALE);
            let pressed = gui
                .take_events()
                .iter()
                .any(|e| matches!(e, egui::Event::Key { pressed: true, .. }));
            assert_eq!(pressed, arrives, "{:#x} repeat {repeat}", key.0);
        }
    }
}

/// The Enter that closed the Control Center is released into the game. Held for egui, the next one
/// would be a repeat, which a reconnect takes for a key still down from the game.
#[test]
fn a_key_the_game_saw_released_is_fresh_after_the_stream() {
    let mut gui = Gui::new();
    let enter = |gui: &mut Gui| {
        dispatch(gui, SDL_EVENT_KEY_DOWN);
        frame(gui, |_| {});
        gui.ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Key { repeat, .. } => Some(*repeat),
                _ => None,
            })
        })
    };
    assert_eq!(enter(&mut gui), Some(false));
    gui.launcher_after_stream(true);
    assert!(gui.window_focused());
    frame(&mut gui, |_| {});
    assert_eq!(enter(&mut gui), Some(false));
}

#[test]
fn restoring_during_a_stream_unpauses_plugins_without_a_pin() {
    let mut launcher = crate::ui::Launcher::new(
        Default::default(),
        Default::default(),
        Default::default(),
        crate::stream_types::Display {
            width: 1280,
            height: 720,
            refresh_hz: 60.,
            refresh_reported: true,
        },
    );
    assert!(launcher.pin.is_none());
    for (hidden, visible) in [
        (SDL_EVENT_WINDOW_HIDDEN, SDL_EVENT_WINDOW_SHOWN),
        (SDL_EVENT_WINDOW_MINIMIZED, SDL_EVENT_WINDOW_RESTORED),
    ] {
        launcher.plugin_background(true);
        let mut track = |kind: SDL_EventType, window| {
            // SAFETY: a zeroed event with the window member of `kind` filled in.
            let mut event: SDL_Event = unsafe { std::mem::zeroed() };
            event.window.r#type = kind;
            event.window.windowID = SDL_WindowID(window);
            super::track_visibility(&mut launcher, &event, SDL_WindowID(1));
            launcher.plugins_backgrounded()
        };
        assert!(!track(visible, 1));
        assert!(
            !track(hidden, 2),
            "a Work window went, the launcher is still there"
        );
        assert!(track(hidden, 1));
        assert!(
            track(visible, 2),
            "a Work window came, the launcher is still hidden"
        );
    }
}

/// A reconnect waits until no button came for a second: X and Start too, which do nothing there.
#[test]
fn the_launcher_hears_of_every_controller_button() {
    for button in [SDL_GAMEPAD_BUTTON_SOUTH, SDL_GAMEPAD_BUTTON_WEST] {
        let mut launcher = crate::ui::Launcher::new(
            Default::default(),
            Default::default(),
            Default::default(),
            crate::stream_types::Display {
                width: 1280,
                height: 720,
                refresh_hz: 60.,
                refresh_reported: true,
            },
        );
        // SAFETY: zero is valid for this SDL union and the gamepad payload.
        let mut event: SDL_Event = unsafe { std::mem::zeroed() };
        event.gbutton.button = button.0 as u8;
        // SAFETY: written just above.
        let press = unsafe { &event.gbutton };
        let heard = super::launcher_button(&mut launcher, press);
        assert!(heard == button, "{} for {}", heard.0, button.0);
        assert!(launcher.pad_pressed);
    }
}

#[test]
fn launcher_focus_after_stream_follows_the_window_without_another_gain_event() {
    let mut gui = Gui::new();
    dispatch(&mut gui, SDL_EVENT_WINDOW_FOCUS_LOST);
    for flags in [SDL_WINDOW_INPUT_FOCUS, SDL_WindowFlags(0)] {
        gui.set_launcher_focus(window_input_focused(flags));
        dispatch(&mut gui, SDL_EVENT_KEY_DOWN);
        let focused = flags == SDL_WINDOW_INPUT_FOCUS;
        assert_eq!(
            gui.window_focused() && launcher_gamepad_input_allowed(false, false, flags),
            focused
        );
        let events = gui.take_events();
        assert_eq!(
            events
                .iter()
                .any(|e| matches!(e, egui::Event::Key { pressed: true, .. })),
            focused
        );
        assert!(events.contains(&egui::Event::WindowFocused(focused)));
    }
}

/// A Wayland seat without a keyboard never focuses the window, and never says so either.
#[test]
fn a_touch_screen_without_a_keyboard_still_works_the_launcher_after_a_stream() {
    let away = SDL_WindowFlags(0);
    assert!(!launcher_focus_after_stream(away, true));
    assert!(launcher_focus_after_stream(SDL_WINDOW_INPUT_FOCUS, true));
    let mut gui = Gui::new();
    gui.set_launcher_focus(launcher_focus_after_stream(away, false));
    dispatch(&mut gui, SDL_EVENT_MOUSE_BUTTON_DOWN);
    assert!(
        gui.take_events()
            .iter()
            .any(|e| matches!(e, egui::Event::PointerButton { pressed: true, .. }))
    );
}

fn frame(gui: &mut Gui, ui: impl FnMut(&mut egui::Ui)) {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SCALE.size)),
        events: gui.take_events(),
        focused: gui.window_focused(),
        ..Default::default()
    };
    gui.ctx.run_ui(input, ui).textures_delta.clear();
}

#[test]
fn launcher_focus_cancels_mouse_presses_and_drags_without_clicking() {
    let mut gui = Gui::new();
    let button = |button: i32, down| SDL_Event {
        button: SDL_MouseButtonEvent {
            r#type: if down {
                SDL_EVENT_MOUSE_BUTTON_DOWN
            } else {
                SDL_EVENT_MOUSE_BUTTON_UP
            },
            which: SDL_MouseID(1),
            button: button as u8,
            down,
            x: 100.,
            y: 50.,
            ..Default::default()
        },
    };
    let draw = |gui: &mut Gui| {
        let mut clicked = false;
        frame(gui, |ui| {
            let response = ui.interact(
                Rect::from_min_size(Pos2::ZERO, SCALE.size),
                ui.scope_id().with("drag"),
                egui::Sense::click_and_drag(),
            );
            clicked |=
                response.clicked() || response.secondary_clicked() || response.middle_clicked();
        });
        clicked
    };
    assert!(!draw(&mut gui));
    for drag in [false, true] {
        gui.handle(&button(SDL_BUTTON_LEFT, true), SCALE);
        assert!(!draw(&mut gui));
        assert!(gui.ctx.input(|i| i.pointer.primary_down()));
        if drag {
            gui.handle(
                &SDL_Event {
                    motion: SDL_MouseMotionEvent {
                        r#type: SDL_EVENT_MOUSE_MOTION,
                        which: SDL_MouseID(1),
                        x: 150.,
                        y: 50.,
                        ..Default::default()
                    },
                },
                SCALE,
            );
            assert!(!draw(&mut gui));
            assert!(gui.ctx.dragged_id().is_some());
        } else {
            // These presses are still in the SDL batch when focus leaves.
            gui.handle(&button(SDL_BUTTON_RIGHT, true), SCALE);
            gui.handle(&button(SDL_BUTTON_MIDDLE, true), SCALE);
        }
        dispatch(&mut gui, SDL_EVENT_WINDOW_FOCUS_LOST);
        dispatch(&mut gui, SDL_EVENT_WINDOW_FOCUS_GAINED);
        assert!(!draw(&mut gui));
        assert!(
            gui.ctx
                .input(|i| !i.pointer.any_down() && !i.pointer.any_click())
        );
        assert!(gui.ctx.dragged_id().is_none());
    }
    gui.handle(&button(SDL_BUTTON_LEFT, true), SCALE);
    assert!(!draw(&mut gui));
    gui.handle(&button(SDL_BUTTON_LEFT, false), SCALE);
    assert!(draw(&mut gui));
}

#[test]
fn launcher_focus_cancels_only_controller_focus_requests() {
    use crate::ui::{Launcher, Screen, View};
    let mut gui = Gui::new();
    crate::theme::own_palette();
    crate::theme::apply(&gui.ctx);
    let mut launcher = Launcher::new(
        Default::default(),
        Default::default(),
        Default::default(),
        crate::stream_types::Display {
            width: 1280,
            height: 720,
            refresh_hz: 60.,
            refresh_reported: true,
        },
    );
    launcher.go(Screen::Hosts);
    let hosts = crate::hosts_model::Hosts::without_discovery(
        vec![crate::config::HostRecord {
            name: "Desk".into(),
            address: "192.0.2.7".into(),
            manual: true,
            ..Default::default()
        }],
        std::sync::Arc::new(|| {}),
    );
    let settle = |gui: &mut Gui, launcher: &mut Launcher| {
        gui.apply_launcher_nav(launcher);
        for _ in 0..3 {
            frame(gui, |ui| {
                launcher.ui(
                    ui,
                    View {
                        hosts: &hosts,
                        pads: &Default::default(),
                        connecting: None,
                        waking: None,
                    },
                );
            });
        }
        gui.ctx.memory(|m| m.focused())
    };
    for dialog in [false, true] {
        if dialog {
            launcher.message("Test", "Message");
        }
        // Opening a page or dialog still focuses its first control across focus loss.
        dispatch(&mut gui, SDL_EVENT_WINDOW_FOCUS_LOST);
        dispatch(&mut gui, SDL_EVENT_WINDOW_FOCUS_GAINED);
        let first = settle(&mut gui, &mut launcher).unwrap();
        gui.ctx.memory_mut(|m| m.surrender_focus(first));
        gui.queue_launcher_nav(Key::ArrowDown);
        dispatch(&mut gui, SDL_EVENT_WINDOW_FOCUS_LOST);
        dispatch(&mut gui, SDL_EVENT_WINDOW_FOCUS_GAINED);
        assert_eq!(settle(&mut gui, &mut launcher), None);
        gui.queue_launcher_nav(Key::Enter);
        assert_eq!(settle(&mut gui, &mut launcher), Some(first));
    }

    // Deferred taps keep their place among keyboard events in the same frame.
    gui.queue_launcher_nav(Key::ArrowDown);
    dispatch(&mut gui, SDL_EVENT_KEY_DOWN);
    gui.queue_launcher_nav(Key::ArrowUp);
    gui.apply_launcher_nav(&mut launcher);
    let keys: Vec<_> = gui
        .take_events()
        .into_iter()
        .filter_map(|event| match event {
            egui::Event::Key {
                key, pressed: true, ..
            } => Some(key),
            _ => None,
        })
        .collect();
    assert_eq!(keys, [Key::ArrowDown, Key::Enter, Key::ArrowUp]);

    // Connection completed before the launcher drew. A stream can end with
    // no overlay frame to drain the pending Back button.
    gui.queue_launcher_nav(Key::Escape);
    gui.cancel_launcher_nav();
    gui.set_launcher_focus(true);
    gui.apply_launcher_nav(&mut launcher);
    assert!(
        !gui.take_events()
            .iter()
            .any(|e| matches!(e, egui::Event::Key { .. }))
    );
}
