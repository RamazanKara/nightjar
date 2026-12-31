//! The controller combos that send a saved keyboard shortcut: exactly what reaches the PC, from SDL
//! events and with the stream loop's tick.

use std::time::{Duration, Instant};

use nightjar_core::control::HostCapabilities;
use nightjar_core::input::packets::{button, magic};

use super::*;

const SELECT: i32 = SDL_GAMEPAD_BUTTON_BACK.0;
const X: i32 = SDL_GAMEPAD_BUTTON_WEST.0;
const LB: i32 = SDL_GAMEPAD_BUTTON_LEFT_SHOULDER.0;

struct Stream {
    pads: Gamepads,
    queue: InputQueue,
}

fn shortcut(id: &str, keys: &[&str]) -> crate::shortcuts::Shortcut {
    crate::shortcuts::Shortcut {
        steps: vec![],
        id: id.into(),
        name: id.into(),
        keys: keys.iter().map(|key| (*key).to_owned()).collect(),
    }
}

impl Stream {
    /// `count` controllers, with Select+X sending Win.
    fn new(count: usize) -> Self {
        let mut pads = Gamepads::default();
        for index in 0..count {
            pads.push_test_mouse_pad((0, 0), (0, 0));
            pads.pads[index].mouse.active = false;
            pads.pads[index].sent_as = index as u8;
        }
        pads.set_shortcuts(vec![(Combo::X, shortcut("win", &["WIN"]))]);
        let queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 0x03,
            ..Default::default()
        });
        Self { pads, queue }
    }

    fn event(&mut self, event: &SDL_Event, local: bool) -> Option<Action> {
        self.pads
            .handle_with_local_actions(event, local, &mut self.queue)
    }

    fn button(&mut self, pad: u32, button: i32, down: bool) -> Option<Action> {
        self.event(&press(pad, button, down), true)
    }

    fn down(&mut self, button: i32) -> Option<Action> {
        self.button(1, button, true)
    }

    fn up(&mut self, button: i32) -> Option<Action> {
        self.button(1, button, false)
    }

    fn stick(&mut self, pad: u32, value: i16) {
        self.axis(pad, SDL_GAMEPAD_AXIS_LEFTX, value);
    }

    fn axis(&mut self, pad: u32, axis: SDL_GamepadAxis, value: i16) {
        let event = SDL_Event {
            gaxis: SDL_GamepadAxisEvent {
                r#type: SDL_EVENT_GAMEPAD_AXIS_MOTION,
                which: SDL_JoystickID(pad),
                axis: axis.0 as u8,
                value,
                ..Default::default()
            },
        };
        self.event(&event, true);
    }

    /// The stream loop, `later` from now.
    fn tick(&mut self, later: u64) {
        let now = Instant::now() + Duration::from_millis(later);
        self.pads.guide_tick(now, &mut self.queue);
    }

    /// Buttons and right trigger of the first controller's reports, without repeats.
    fn sent_with_trigger(&mut self) -> Vec<(u32, bool)> {
        let mut out = Vec::new();
        self.queue.drain(Instant::now(), false, &mut out);
        let mut sent: Vec<_> = out
            .iter()
            .map(|packet| &packet.data)
            .filter(|d| {
                d.len() >= 20
                    && u32::from_le_bytes([d[4], d[5], d[6], d[7]]) == magic::MULTI_CONTROLLER
            })
            .map(|d| (u32::from(u16::from_le_bytes([d[16], d[17]])), d[19] > 30))
            .collect();
        sent.dedup();
        sent
    }

    /// The buttons of every controller report since the last call, as `(controller, buttons)`.
    fn reports(&mut self) -> Vec<(u16, u32)> {
        let mut out = Vec::new();
        self.queue.drain(Instant::now(), false, &mut out);
        out.iter()
            .map(|packet| &packet.data)
            .filter(|d| {
                d.len() >= 18
                    && u32::from_le_bytes([d[4], d[5], d[6], d[7]]) == magic::MULTI_CONTROLLER
            })
            .map(|d| {
                (
                    u16::from_le_bytes([d[10], d[11]]),
                    u32::from(u16::from_le_bytes([d[16], d[17]])),
                )
            })
            .collect()
    }

    /// The first controller's buttons, without the reports that repeat the one before.
    fn sent(&mut self) -> Vec<u32> {
        let mut buttons: Vec<u32> = self.reports().iter().map(|(_, buttons)| *buttons).collect();
        buttons.dedup();
        buttons
    }
}

fn press(pad: u32, button: i32, down: bool) -> SDL_Event {
    SDL_Event {
        gbutton: SDL_GamepadButtonEvent {
            r#type: if down {
                SDL_EVENT_GAMEPAD_BUTTON_DOWN
            } else {
                SDL_EVENT_GAMEPAD_BUTTON_UP
            },
            which: SDL_JoystickID(pad),
            button: button as u8,
            down,
            ..Default::default()
        },
    }
}

#[test]
fn radial_wheel_sdl_buttons_need_a_new_press_after_closing() {
    for button in [
        SDL_GAMEPAD_BUTTON_EAST,
        SDL_GAMEPAD_BUTTON_DPAD_RIGHT,
        SDL_GAMEPAD_BUTTON_RIGHT_STICK,
        SDL_GAMEPAD_BUTTON_TOUCHPAD,
    ] {
        let mut s = Stream::new(1);
        s.down(button.0);
        let _ = s.sent();
        // Opening releases the pad. While the wheel owns it, button downs aren't forwarded.
        s.pads.release(&mut s.queue);
        s.stick(1, 15000);
        assert_eq!(s.pads.pads[0].raw_buttons, 0);
        s.up(button.0);
        assert!(s.sent().iter().all(|b| *b == 0));
        s.down(button.0);
        assert_eq!(s.pads.pads[0].raw_buttons, 1 << button.0);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn game_mode_can_keep_steam_buttons_without_losing_back_as_guide() {
    let mut s = Stream::new(1);
    s.pads.pads[0].steam_virtual = true;
    s.pads.local_steam_buttons = true;
    s.pads.back_as_guide = true;
    for key in [SDL_GAMEPAD_BUTTON_GUIDE.0, SDL_GAMEPAD_BUTTON_MISC1.0] {
        s.down(key);
        s.up(key);
    }
    assert!(s.sent().iter().all(|buttons| *buttons == 0));
    s.down(SELECT);
    s.up(SELECT);
    assert!(s.sent().contains(&button::SPECIAL));
}

/// "Keep Steam buttons on this device": off by default, applied without a restart, and the
/// environment wins over it either way.
#[cfg(target_os = "linux")]
#[test]
fn the_setting_keeps_steam_buttons_here_at_once() {
    use crate::config::Settings;
    let mut s = Stream::new(1);
    s.pads.pads[0].steam_virtual = true;
    let guide = SDL_GAMEPAD_BUTTON_GUIDE.0;
    for local in [false, true, false] {
        s.pads.configure(&Settings {
            local_steam_buttons: local,
            guide_hold_ms: 0,
            ..Settings::default()
        });
        s.down(guide);
        s.up(guide);
        // A tapped Guide goes up on a later tick.
        s.tick(1000);
        let reached = s
            .sent()
            .iter()
            .any(|buttons| buttons & button::SPECIAL != 0);
        assert_eq!(reached, !local, "{local}");
    }
    assert!(!Settings::default().local_steam_buttons);
    for setting in [false, true] {
        assert_eq!(super::local_steam_buttons_for(None, setting), setting);
        assert_eq!(
            super::local_steam_buttons_for(Some("maybe"), setting),
            setting
        );
        assert!(super::local_steam_buttons_for(Some("1"), setting));
        assert!(!super::local_steam_buttons_for(Some("0"), setting));
    }
}

const FIRED: Option<Action> = Some(Action::Shortcut(Combo::X));

#[test]
fn without_a_combo_nothing_waits_and_no_gate_is_made() {
    let mut s = Stream::new(1);
    s.pads.set_shortcuts(Vec::new());
    assert_eq!((s.down(SELECT), s.down(X)), (None, None));
    s.stick(1, 20_000);
    assert_eq!((s.up(X), s.up(SELECT)), (None, None));
    assert_eq!(
        s.sent(),
        [button::BACK, button::BACK | button::X, button::BACK, 0]
    );
    assert!(s.pads.pads[0].shortcut_gate.is_none());
    assert!(!s.pads.guide_waiting());
}

#[test]
fn select_taps_holds_and_passes_on_in_order() {
    let mut s = Stream::new(1);
    s.down(SELECT);
    s.stick(1, 20_000);
    assert_eq!(s.sent(), [0], "a stick's report does not carry Select");
    assert!(s.pads.guide_waiting());
    s.up(SELECT);
    assert_eq!(s.sent(), [button::BACK]);
    s.stick(1, 10_000);
    assert_eq!(s.sent(), [button::BACK], "the tap lasts through it");
    s.tick(60);
    assert_eq!(s.sent(), [0]);
    assert!(!s.pads.guide_waiting());

    s.down(SELECT);
    s.tick(200);
    assert_eq!(s.sent(), [0]);
    s.tick(260);
    assert_eq!(s.sent(), [button::BACK]);
    assert_eq!(s.down(X), None, "held on, it is the game's");
    s.up(X);
    s.up(SELECT);
    s.tick(400);
    assert_eq!(s.sent(), [button::BACK | button::X, button::BACK, 0]);

    s.down(SELECT);
    s.down(LB);
    s.up(LB);
    s.up(SELECT);
    s.tick(60);
    assert_eq!(
        s.sent(),
        [0, button::BACK, button::BACK | button::LB, button::BACK, 0]
    );
}

#[test]
fn a_pulled_trigger_passes_select_on_first() {
    let rt = SDL_GAMEPAD_AXIS_RIGHT_TRIGGER;
    let mut s = Stream::new(1);
    s.down(SELECT);
    s.axis(1, rt, 1_000);
    assert_eq!(s.sent(), [0], "a resting trigger is no press");
    s.axis(1, rt, 32_767);
    let sent = s.sent_with_trigger();
    assert!(sent.iter().all(|(b, _)| *b == button::BACK), "{sent:?}");
    assert_eq!(sent.last(), Some(&(button::BACK, true)));
    assert_eq!(s.down(X), None, "Select is the game's now");

    // Held from before, it does not get in the way of a combo.
    let mut s = Stream::new(1);
    s.axis(1, rt, 32_767);
    s.down(SELECT);
    s.axis(1, rt, 30_000);
    assert_eq!(s.down(X), FIRED);

    // Pulled in Steam's menu and still held, it is up for the PC and no press either.
    let mut s = Stream::new(1);
    s.pads.pads[0].triggers_elsewhere[1] = pad::TriggerElsewhere::left_at(255);
    s.down(SELECT);
    s.axis(1, rt, 30_000);
    assert_eq!(s.down(X), FIRED);
}

#[test]
fn the_combo_fires_once_and_never_reaches_the_pc() {
    for select_first in [true, false] {
        let mut s = Stream::new(1);
        assert_eq!(s.down(SELECT), None);
        assert_eq!(s.down(X), FIRED);
        assert_eq!(
            s.pads.shortcut_of(Combo::X),
            Some(shortcut("win", &["WIN"]))
        );
        s.stick(1, 20_000);
        s.tick(1000);
        let (first, last) = if select_first {
            (SELECT, X)
        } else {
            (X, SELECT)
        };
        assert_eq!(s.up(first), None);
        assert_eq!(s.down(first), None, "not again under the other");
        s.up(first);
        s.stick(1, 0);
        s.up(last);
        s.tick(1000);
        assert_eq!(s.sent(), [0]);
        s.down(SELECT);
        assert_eq!(s.down(X), FIRED, "both were up");
    }
}

#[test]
fn the_other_button_first_is_no_combo() {
    let mut s = Stream::new(1);
    assert_eq!((s.down(X), s.down(SELECT)), (None, None));
    assert_eq!(s.sent(), [button::X, button::X | button::BACK]);
}

#[test]
fn two_controllers_of_one_player_keep_their_own_select() {
    let mut s = Stream::new(2);
    s.pads.one_player = true;
    s.pads.pads[1].sent_as = 0;
    s.button(1, SELECT, true);
    // The other controller's X is no combo with it, and its reports carry no Select.
    assert_eq!(s.button(2, X, true), None);
    s.stick(2, 20_000);
    assert!(s.reports().iter().all(|(_, b)| b & button::BACK == 0));
    assert_eq!(s.button(1, X, true), FIRED);
    s.button(2, X, false);
    assert_eq!(s.reports().last(), Some(&(0, 0)));
}

#[test]
fn a_remapped_select_or_x_counts_by_its_place() {
    let mut s = Stream::new(1);
    s.pads.pads[0].mapping.buttons[SELECT as usize] = Some(button::Y);
    s.pads.pads[0].mapping.buttons[X as usize] = Some(button::A);
    s.down(SELECT);
    assert_eq!(s.down(X), FIRED);
    s.up(X);
    s.up(SELECT);
    assert_eq!(s.sent(), [0]);
    s.down(SELECT);
    s.up(SELECT);
    s.tick(60);
    assert_eq!(
        s.sent(),
        [0, button::Y, 0],
        "a tap is what Select is mapped to"
    );
}

#[test]
fn back_as_guide_or_as_the_menu_button_is_no_select() {
    let mut s = Stream::new(1);
    s.pads.back_as_guide = true;
    assert_eq!((s.down(SELECT), s.down(X)), (None, None));
    assert_eq!(s.sent(), [button::SPECIAL, button::SPECIAL | button::X]);
    let mut s = Stream::new(1);
    s.pads.back_opens_menu = true;
    assert_eq!(s.down(SELECT), Some(Action::Menu));
    assert_eq!(s.down(X), None);
    assert_eq!(s.sent(), [button::X]);
}

#[test]
fn a_waiting_guide_goes_first_and_select_after_it() {
    let mut s = Stream::new(1);
    s.pads.guide_hold = Some(Duration::from_secs(1));
    let guide = SDL_GAMEPAD_BUTTON_GUIDE.0;
    s.down(guide);
    assert_eq!((s.down(SELECT), s.down(X)), (None, None));
    let sent = s.sent();
    assert_eq!(
        sent.last(),
        Some(&(button::SPECIAL | button::BACK | button::X))
    );
    // The other way round, Select is passed on before Guide.
    let mut s = Stream::new(1);
    s.pads.guide_hold = Some(Duration::from_secs(1));
    s.down(SELECT);
    s.down(guide);
    assert_eq!(s.sent(), [0, button::BACK, button::BACK | button::SPECIAL]);
}

#[test]
fn the_menu_and_quit_combos_with_select_still_work() {
    let mut s = Stream::new(1);
    s.pads.menu_combo = crate::config::GamepadMenuCombo::StartSelect;
    s.down(SELECT);
    assert_eq!(
        s.down(SDL_GAMEPAD_BUTTON_START.0),
        Some(Action::Menu),
        "Select waiting completes the menu's combo"
    );
    s.up(SELECT);
    s.up(SDL_GAMEPAD_BUTTON_START.0);
    assert_eq!(s.sent().last(), Some(&0));
    s.pads.quit_combo = crate::config::GamepadQuitCombo::SelectLbRbY;
    s.down(SELECT);
    s.down(LB);
    s.down(SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER.0);
    assert_eq!(s.down(SDL_GAMEPAD_BUTTON_NORTH.0), Some(Action::Quit));
}

#[test]
fn nothing_fires_or_turns_up_later_while_the_buttons_are_not_the_games() {
    // The menu opens over a waiting Select: the input is released, and its release says nothing.
    let mut s = Stream::new(1);
    s.down(SELECT);
    s.pads.release(&mut s.queue);
    s.up(SELECT);
    s.tick(1000);
    assert_eq!(s.sent(), [0]);

    // Without focus, or under an on-screen keyboard or the wheel.
    let mut s = Stream::new(1);
    s.event(&press(1, SELECT, true), false);
    assert_eq!(s.event(&press(1, X, true), false), None);
    assert_eq!(s.sent(), [button::BACK, button::BACK | button::X]);
    let mut s = Stream::new(1);
    s.pads.pause_shortcuts(true);
    assert_eq!((s.down(SELECT), s.down(X)), (None, None));

    // Fired, then the focus goes: both stay hidden until let go.
    let mut s = Stream::new(1);
    s.down(SELECT);
    assert_eq!(s.down(X), FIRED);
    s.pads.clear_local_chords(false);
    s.event(&press(1, LB, true), false);
    s.event(&press(1, X, false), false);
    s.event(&press(1, SELECT, false), false);
    assert_eq!(s.sent(), [0, button::LB]);

    // While the controller is the mouse, which its setting allows.
    let mut s = Stream::new(1);
    s.pads.mouse_emulation = true;
    s.pads.pads[0].mouse.active = true;
    assert_eq!((s.down(SELECT), s.down(X)), (None, None));
}

#[test]
fn unplugged_while_select_waits_nothing_is_left_to_do() {
    let mut s = Stream::new(1);
    s.down(SELECT);
    assert!(s.pads.guide_waiting());
    s.pads.pads.clear();
    assert!(!s.pads.guide_waiting());
    s.tick(1000);
    assert_eq!(s.sent(), [0]);
}

#[test]
fn a_steam_controller_read_directly_follows_the_same_rules() {
    use crate::steam_controller_2026::{HidBackend, HidDevice, HidDeviceInfo, Sc26Manager};
    use nightjar_policy::sc26_hid::{INPUT_REPORT_ID, INPUT_REPORT_SIZE, sc26_btn};
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    type Reports = Arc<Mutex<VecDeque<Vec<u8>>>>;
    struct Dev(Reports);
    impl HidDevice for Dev {
        fn read_timeout(&mut self, buf: &mut [u8], _timeout_ms: i32) -> Result<usize, String> {
            let Some(report) = self.0.lock().unwrap().pop_front() else {
                return Ok(0);
            };
            let n = report.len().min(buf.len());
            buf[..n].copy_from_slice(&report[..n]);
            Ok(n)
        }
        fn write_output(&mut self, report: &[u8]) -> Result<usize, String> {
            Ok(report.len())
        }
        fn send_feature_report(&mut self, report: &[u8]) -> Result<usize, String> {
            Ok(report.len())
        }
        fn get_feature_report(&mut self, _buf: &mut [u8]) -> Result<usize, String> {
            Ok(0)
        }
    }
    struct Backend(Reports);
    impl HidBackend for Backend {
        fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
            vec![HidDeviceInfo {
                path: "sc26-shortcut-0".into(),
                vid: 0x28DE,
                pid: 0x1302,
                usage_page: 0xFF00,
                interface_number: 2,
                busid: None,
            }]
        }
        fn open(&self, _path: &str) -> Result<Box<dyn HidDevice>, String> {
            Ok(crate::steam_controller_2026::reporting_for_test(Dev(
                Arc::clone(&self.0),
            )))
        }
    }

    let reports = Reports::default();
    let mut s = Stream::new(0);
    s.pads.sc26 = Sc26Manager::with_backend(Arc::new(Backend(Arc::clone(&reports))));
    s.pads.prepare_sc26_announce();
    s.pads.announce_all(&mut s.queue);
    s.sent();
    let mut seq = 0u8;
    let right_trigger = std::cell::Cell::new(0i16);
    let mut report = |s: &mut Stream, buttons: u32, local: bool| {
        seq += 1;
        let mut data = vec![0u8; INPUT_REPORT_SIZE];
        data[0] = INPUT_REPORT_ID;
        data[1] = seq;
        data[2..6].copy_from_slice(&buttons.to_le_bytes());
        data[8..10].copy_from_slice(&right_trigger.get().to_le_bytes());
        reports.lock().unwrap().push_back(data);
        s.pads
            .poll_sc26_with_local_actions(Some(&mut s.queue), true, local)
    };
    #[cfg(target_os = "linux")]
    {
        s.pads.local_steam_buttons = true;
        for local in [true, false] {
            report(&mut s, sc26_btn::STEAM | sc26_btn::QAM | sc26_btn::L, local);
            report(&mut s, 0, local);
            let sent = s.sent();
            assert!(sent.ends_with(&[button::LB, 0]), "{sent:?}");
        }
    }
    // MENU is Select.
    let (select, x, lb) = (sc26_btn::MENU, sc26_btn::X, sc26_btn::L);

    // Fires once, and neither button leaves in any order of letting go.
    for last in [select, x] {
        assert_eq!(report(&mut s, select, true), None);
        assert_eq!(report(&mut s, select | x, true), FIRED);
        assert_eq!(report(&mut s, last, true), None);
        assert_eq!(report(&mut s, select | x, true), None);
        report(&mut s, 0, true);
        s.tick(1000);
        assert!(s.sent().iter().all(|buttons| *buttons == 0));
    }

    // A tap, a hold, and Select before the button that passes it on.
    report(&mut s, select, true);
    report(&mut s, 0, true);
    s.tick(60);
    let sent = s.sent();
    assert!(sent.ends_with(&[button::BACK, 0]), "{sent:?}");
    report(&mut s, select, true);
    s.tick(260);
    assert_eq!(s.sent().last(), Some(&button::BACK));
    report(&mut s, 0, true);
    s.sent();
    report(&mut s, select, true);
    report(&mut s, select | lb, true);
    let sent = s.sent();
    assert!(
        sent.ends_with(&[button::BACK, button::BACK | button::LB]),
        "{sent:?}"
    );
    report(&mut s, 0, true);
    s.tick(60);
    s.sent();

    // A pulled trigger passes it on, too.
    report(&mut s, select, true);
    s.sent_with_trigger();
    right_trigger.set(i16::MAX);
    assert_eq!(report(&mut s, select, true), None);
    let sent = s.sent_with_trigger();
    assert!(sent.iter().all(|(b, _)| *b == button::BACK), "{sent:?}");
    assert_eq!(sent.last(), Some(&(button::BACK, true)));
    assert_eq!(report(&mut s, select | x, true), None);
    right_trigger.set(0);
    report(&mut s, 0, true);
    s.tick(60);
    s.sent();

    // Fired, then the focus goes: hidden until let go.
    report(&mut s, select, true);
    assert_eq!(report(&mut s, select | x, true), FIRED);
    report(&mut s, select | x, false);
    report(&mut s, x, false);
    report(&mut s, 0, false);
    assert!(s.sent().iter().all(|buttons| *buttons == 0));

    // Fired, then the menu opens and closes over the held buttons.
    report(&mut s, select, true);
    assert_eq!(report(&mut s, select | x, true), FIRED);
    s.pads.release(&mut s.queue);
    assert_eq!(report(&mut s, select | x, true), None);
    report(&mut s, x, true);
    report(&mut s, 0, true);
    assert!(s.sent().iter().all(|buttons| *buttons == 0));

    // Nothing assigned: as before.
    s.pads.set_shortcuts(Vec::new());
    report(&mut s, select, true);
    assert_eq!(report(&mut s, select | x, true), None);
    let sent = s.sent();
    assert!(
        sent.ends_with(&[button::BACK, button::BACK | button::X]),
        "{sent:?}"
    );

    // The profile also applies to direct HID, after the physical shortcut has been checked.
    let mut profile = Mapping::default();
    profile.buttons[X as usize] = Some(button::A);
    profile.axes.swap(4, 5);
    s.pads.apply_pad_mapping("usb:28de:1302", &profile);
    right_trigger.set(i16::MAX);
    report(&mut s, x, true);
    assert_eq!(s.sent_with_trigger().last(), Some(&(button::A, false)));
    report(&mut s, 0, false);
    report(&mut s, x, false);
    assert_eq!(s.sent_with_trigger().last(), Some(&(button::A, false)));
}
