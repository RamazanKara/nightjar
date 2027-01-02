//! Stream-level tests for user-defined button combinations (`nightjar#471`): SDL and direct SC26
//! HID input, zero-combinations byte-exactness, `local_steam_buttons`, single-button remapping,
//! Guide-hold, Control Center/Quit/mouse/wheel precedence, disconnect, focus loss, and menu open.

use std::time::{Duration, Instant};

use nightjar_core::control::HostCapabilities;
use nightjar_core::input::packets::{button, magic};
use nightjar_policy::controller::pad_combo::{PadCombos, Reserved, Rule, Target};

use super::*;

const P1: i32 = SDL_GAMEPAD_BUTTON_RIGHT_PADDLE1.0;
const P2: i32 = SDL_GAMEPAD_BUTTON_LEFT_PADDLE1.0;
const P3: i32 = SDL_GAMEPAD_BUTTON_RIGHT_PADDLE2.0;
const P4: i32 = SDL_GAMEPAD_BUTTON_LEFT_PADDLE2.0;
const RB: i32 = SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER.0;
const SELECT: i32 = SDL_GAMEPAD_BUTTON_BACK.0;
const START: i32 = SDL_GAMEPAD_BUTTON_START.0;
const A_BTN: i32 = SDL_GAMEPAD_BUTTON_SOUTH.0;

struct Stream {
    pads: Gamepads,
    queue: InputQueue,
}

impl Stream {
    fn new(rules: Vec<Rule>) -> Self {
        let mut pads = Gamepads::default();
        pads.push_test_mouse_pad((0, 0), (0, 0));
        pads.pads[0].mouse.active = false;
        pads.pads[0].sent_as = 0;
        pads.set_button_combos(rules);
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

    fn down(&mut self, btn: i32) -> Option<Action> {
        self.event(&press(1, btn, true), true)
    }

    fn up(&mut self, btn: i32) -> Option<Action> {
        self.event(&press(1, btn, false), true)
    }

    fn axis(&mut self, axis: SDL_GamepadAxis, value: i16) {
        let event = SDL_Event {
            gaxis: SDL_GamepadAxisEvent {
                r#type: SDL_EVENT_GAMEPAD_AXIS_MOTION,
                which: SDL_JoystickID(1),
                axis: axis.0 as u8,
                value,
                ..Default::default()
            },
        };
        self.event(&event, true);
    }

    fn tick(&mut self, later_ms: u64) {
        let now = Instant::now() + Duration::from_millis(later_ms);
        self.pads.guide_tick(now, &mut self.queue);
    }

    fn raw_packets(&mut self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        self.queue.drain(Instant::now(), false, &mut out);
        out.into_iter().map(|p| p.data).collect()
    }

    /// Full 32-bit Moonlight button word (low 16 at 16..18, high 16 at 28..30) per controller packet.
    fn sent_buttons(&mut self) -> Vec<u32> {
        let mut out = Vec::new();
        self.queue.drain(Instant::now(), false, &mut out);
        let mut buttons: Vec<u32> = out
            .iter()
            .map(|p| &p.data)
            .filter(|d| {
                d.len() >= 32
                    && u32::from_le_bytes([d[4], d[5], d[6], d[7]]) == magic::MULTI_CONTROLLER
            })
            .map(|d| {
                let lo = u32::from(u16::from_le_bytes([d[16], d[17]]));
                let hi = u32::from(u16::from_le_bytes([d[30], d[31]]));
                lo | (hi << 16)
            })
            .collect();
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

/// Without saved combinations, a stream creates no combo gate, never arms a timer, and emits
/// byte-for-byte identical wire packets at the exact same times as an unmodified stream.
#[test]
fn stream_without_combinations_sends_exact_same_bytes() {
    let run = |configure_empty: bool| {
        let mut s = Stream::new(Vec::new());
        if configure_empty {
            s.pads.configure(&crate::config::Settings::default());
            s.pads.pads[0].mouse.active = false;
        }
        assert!(s.pads.pads[0].combo_gate.is_none());
        s.down(P1);
        s.down(P2);
        s.axis(SDL_GAMEPAD_AXIS_LEFTX, 18_000);
        s.axis(SDL_GAMEPAD_AXIS_RIGHT_TRIGGER, 24_000);
        s.down(A_BTN);
        s.up(P1);
        s.up(P2);
        s.up(A_BTN);
        s.axis(SDL_GAMEPAD_AXIS_RIGHT_TRIGGER, 0);
        assert!(s.pads.pads[0].combo_gate.is_none());
        assert!(!s.pads.guide_waiting());
        s.raw_packets()
    };

    let baseline = run(false);
    let configured = run(true);
    assert!(!baseline.is_empty());
    assert_eq!(configured, baseline);
}

#[test]
fn paddles_hold_guide_and_quick_access_even_with_local_steam_buttons_and_remaps() {
    let mut combos = PadCombos::default();
    combos
        .add(
            button::PADDLE1 | button::PADDLE2,
            Target::GUIDE,
            Reserved::default(),
        )
        .unwrap();
    combos
        .add(
            button::PADDLE3 | button::PADDLE4,
            Target::QuickAccess,
            Reserved::default(),
        )
        .unwrap();
    let mut s = Stream::new(combos.rules());
    s.pads.guide_hold = Some(Duration::from_secs(1));
    // Disable Paddle 1 in single-button remapping and swap A/B: physical buttons still trigger
    // the combination, and the injected target is never remapped or caught by Guide-hold.
    s.pads.pads[0].mapping.buttons[P1 as usize] = Some(0);
    s.pads.swap_face_buttons = true;
    #[cfg(target_os = "linux")]
    {
        s.pads.pads[0].steam_virtual = true;
        s.pads.local_steam_buttons = true;
    }

    // Physical Guide/Misc stay local on Linux.
    #[cfg(target_os = "linux")]
    {
        s.down(SDL_GAMEPAD_BUTTON_GUIDE.0);
        s.up(SDL_GAMEPAD_BUTTON_GUIDE.0);
        s.down(SDL_GAMEPAD_BUTTON_MISC1.0);
        s.up(SDL_GAMEPAD_BUTTON_MISC1.0);
        assert!(s.sent_buttons().iter().all(|b| *b == 0));
    }

    // Paddle 1 + Paddle 2 -> Guide held for > 1 s (must NOT open Control Center!).
    assert_eq!(s.down(P1), None);
    assert_eq!(s.down(P2), None);
    assert!(
        !s.pads
            .guide_tick(Instant::now() + Duration::from_secs(2), &mut s.queue)
    );
    // Pressing RB while holding P1+P2 sends Guide+RB (Steam chord).
    s.down(RB);
    s.up(RB);
    // Lifting P1 lifts Guide while P2 stays swallowed.
    s.up(P1);
    s.down(P1);
    s.up(P1);
    s.up(P2);
    assert_eq!(
        s.sent_buttons(),
        [
            0,
            button::SPECIAL,
            button::SPECIAL | button::RB,
            button::SPECIAL,
            0
        ]
    );

    // Paddle 3 + Paddle 4 -> Quick Access (MISC = 0x20_0000).
    s.down(P3);
    s.down(P4);
    s.up(P3);
    s.up(P4);
    assert_eq!(s.sent_buttons(), [0, button::MISC, 0]);
}

#[test]
fn menu_open_focus_loss_and_disconnect_always_release_held_target() {
    let rules = vec![Rule {
        buttons: button::PADDLE1 | button::PADDLE2,
        target: button::SPECIAL,
    }];

    // 1. Menu opened while held (`release`): Guide is let go.
    let mut s = Stream::new(rules.clone());
    s.down(P1);
    s.down(P2);
    assert_eq!(s.sent_buttons().last(), Some(&button::SPECIAL));
    s.pads.release(&mut s.queue);
    assert_eq!(s.sent_buttons().last(), Some(&0));

    // 2. Focus lost with background_controllers (`release_active_combos` + `local_actions=false`):
    // Guide is immediately released and held paddles stay hidden until released.
    let mut s = Stream::new(rules.clone());
    s.down(P1);
    s.down(P2);
    assert_eq!(s.sent_buttons().last(), Some(&button::SPECIAL));
    s.pads.release_active_combos(&mut s.queue);
    assert_eq!(s.sent_buttons().last(), Some(&0));
    s.event(&press(1, P2, false), false);
    s.event(&press(1, P1, false), false);
    assert!(s.sent_buttons().iter().all(|b| *b == 0));

    // 3. Control Center combo wins over button combinations (even if the same buttons are in a rule
    // or a combo using Start is pending).
    let mut s = Stream::new(vec![Rule {
        buttons: button::PLAY | button::BACK,
        target: button::SPECIAL,
    }]);
    assert_eq!(s.down(START), None);
    assert_eq!(s.down(SELECT), Some(Action::Menu));
    assert_eq!(s.sent_buttons().last(), Some(&0));

    // 4. Controller disconnects while holding a combo: `send_removed` clears the slot on the PC.
    let mut s = Stream::new(rules);
    s.down(P1);
    s.down(P2);
    assert_eq!(s.sent_buttons().last(), Some(&button::SPECIAL));
    let slot = s.pads.pads.remove(0).slot().unwrap();
    s.pads.send_removed(slot, &mut s.queue);
    assert_eq!(s.sent_buttons().last(), Some(&0));
    assert!(!s.pads.guide_waiting());
}

#[test]
fn direct_sc26_paddles_trigger_quick_access_and_release_on_focus_loss() {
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
                path: "sc26-combo-0".into(),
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
    let mut s = Stream::new(vec![Rule {
        buttons: button::PADDLE1 | button::PADDLE2,
        target: button::MISC,
    }]);
    s.pads.pads.clear();
    s.pads.sc26 = Sc26Manager::with_backend(Arc::new(Backend(Arc::clone(&reports))));
    s.pads.prepare_sc26_announce();
    s.pads.announce_all(&mut s.queue);
    #[cfg(target_os = "linux")]
    {
        s.pads.local_steam_buttons = true;
    }
    s.sent_buttons();

    let mut seq = 0u8;
    let mut report = |s: &mut Stream, buttons: u32, local: bool| {
        seq += 1;
        let mut data = vec![0u8; INPUT_REPORT_SIZE];
        data[0] = INPUT_REPORT_ID;
        data[1] = seq;
        data[2..6].copy_from_slice(&buttons.to_le_bytes());
        reports.lock().unwrap().push_back(data);
        s.pads
            .poll_sc26_with_local_actions(Some(&mut s.queue), true, local)
    };

    // SC26 R4 = PADDLE1, L4 = PADDLE2.
    report(&mut s, sc26_btn::R4, true);
    assert_eq!(s.sent_buttons(), [0]);
    report(&mut s, sc26_btn::R4 | sc26_btn::L4, true);
    assert_eq!(s.sent_buttons().last(), Some(&button::MISC));
    // Focus loss immediately drops Quick Access.
    s.pads.release_active_combos(&mut s.queue);
    assert_eq!(s.sent_buttons().last(), Some(&0));
    report(&mut s, 0, true);
    s.tick(100);
    assert!(s.sent_buttons().iter().all(|b| *b == 0));

    // Finding #10: SC26 `back_opens_menu = true` with Back in a combo never leaks `button::BACK`
    // via a short tap, and SC26 80 ms solo hold passes R4 through on guide_tick.
    let mut s_back = Stream::new(vec![
        Rule {
            buttons: button::BACK | button::A,
            target: button::SPECIAL,
        },
        Rule {
            buttons: button::PADDLE1 | button::PADDLE2,
            target: button::MISC,
        },
    ]);
    s_back.pads.pads.clear();
    s_back.pads.back_opens_menu = true;
    let reports2 = Reports::default();
    s_back.pads.sc26 = Sc26Manager::with_backend(Arc::new(Backend(Arc::clone(&reports2))));
    s_back.pads.prepare_sc26_announce();
    s_back.pads.announce_all(&mut s_back.queue);
    s_back.sent_buttons();
    let mut seq2 = 0u8;
    let mut report2 = |s: &mut Stream, buttons: u32| {
        seq2 += 1;
        let mut data = vec![0u8; INPUT_REPORT_SIZE];
        data[0] = INPUT_REPORT_ID;
        data[1] = seq2;
        data[2..6].copy_from_slice(&buttons.to_le_bytes());
        reports2.lock().unwrap().push_back(data);
        s.pads
            .poll_sc26_with_local_actions(Some(&mut s.queue), true, true)
    };
    // Pressing Back with `back_opens_menu` opens Menu and never leaks Back on release.
    let act = report2(&mut s_back, sc26_btn::MENU);
    assert_eq!(act, Some(Action::Menu));
    report2(&mut s_back, 0);
    assert!(
        s_back
            .sent_buttons()
            .iter()
            .all(|b| (*b & button::BACK) == 0)
    );

    // Solo R4 hold on SC26 passes through after 80 ms tick.
    report2(&mut s_back, sc26_btn::R4);
    assert_eq!(s_back.sent_buttons(), [0]);
    s_back.tick(100);
    assert_eq!(s_back.sent_buttons().last(), Some(&button::PADDLE1));
    report2(&mut s_back, 0);
}

/// Finding #9: Focus loss with `background_controllers` must clear an in-flight 50 ms physical tap,
/// not only an injected target.
#[test]
fn focus_loss_with_background_controllers_clears_inflight_physical_tap() {
    let mut s = Stream::new(vec![Rule {
        buttons: button::PADDLE1 | button::PADDLE2,
        target: button::SPECIAL,
    }]);
    // Quick-tap Paddle 1 (< 80 ms) -> `tap_physical = PADDLE1` is down on the PC for 50 ms.
    s.down(P1);
    s.up(P1);
    assert_eq!(s.sent_buttons().last(), Some(&button::PADDLE1));
    // Window loses focus with `background_controllers` on before 50 ms elapses.
    s.pads.release_active_combos(&mut s.queue);
    assert_eq!(s.sent_buttons().last(), Some(&0));
    assert!(!s.pads.guide_waiting());
}

/// Finding #8: Opening the PC keyboard overlay or OSC layout editor pauses combos and releases any
/// active target or in-flight tap immediately.
#[test]
fn pause_shortcuts_and_release_active_combos_clears_held_target_and_tap() {
    let mut s = Stream::new(vec![Rule {
        buttons: button::PADDLE1 | button::PADDLE2,
        target: button::SPECIAL,
    }]);
    s.down(P1);
    s.down(P2);
    assert_eq!(s.sent_buttons().last(), Some(&button::SPECIAL));
    assert!(!s.pads.shortcuts_paused());
    s.pads.release_active_combos(&mut s.queue);
    s.pads.pause_shortcuts(true);
    assert!(s.pads.shortcuts_paused());
    assert_eq!(s.sent_buttons().last(), Some(&0));
}

/// Finding #11: SDL `combo_gate` + `shortcut_gate` must return a keyboard shortcut fired on the
/// leading `before` report, and pulling a trigger must flush BOTH gates without short-circuiting.
#[test]
fn sdl_combo_and_select_shortcut_interaction_fires_shortcut_and_flushes_both_on_trigger() {
    use nightjar_policy::controller::pad_shortcut::Combo as ShortcutCombo;

    let mut s = Stream::new(vec![Rule {
        buttons: button::PADDLE1 | button::X,
        target: button::SPECIAL,
    }]);
    s.pads.set_shortcuts(vec![(
        ShortcutCombo::X,
        crate::shortcuts::Shortcut {
            id: "s1".into(),
            name: "Win".into(),
            keys: vec!["WIN".into()],
            steps: vec![],
        },
    )]);
    let x_btn = SDL_GAMEPAD_BUTTON_WEST.0;

    // 1. Hold Select (waiting in shortcut_gate), press X (pending in combo_gate), then A (< 80 ms):
    // combo_gate flushes `before = {Select | X}` into shortcut_gate -> MUST return Action::Shortcut(X).
    assert_eq!(s.down(SELECT), None);
    assert_eq!(s.down(x_btn), None);
    assert_eq!(s.down(A_BTN), Some(Action::Shortcut(ShortcutCombo::X)));
    s.up(A_BTN);
    s.up(x_btn);
    s.up(SELECT);
    s.tick(60);
    s.sent_buttons();

    // 2. Hold Select (waiting in shortcut_gate) AND Paddle 1 (waiting in combo_gate), then pull RT:
    // BOTH gates must flush before the trigger report (no `||` short-circuit).
    s.down(SELECT);
    s.down(P1);
    s.sent_buttons();
    s.axis(SDL_GAMEPAD_AXIS_RIGHT_TRIGGER, 24_000);
    let sent = s.sent_buttons();
    assert!(
        sent.iter()
            .any(|b| (*b & (button::BACK | button::PADDLE1)) == (button::BACK | button::PADDLE1)),
        "expected both Select and Paddle 1 flushed on trigger pull, got {sent:?}"
    );
}

/// B1 (zero combos): holding a Steam Deck hidraw grip, moving a stick / pressing an SDL button,
/// and releasing the grip must release it cleanly through `send_state` with a real `DeckImu`
/// (identical bytes to release, never baking `deck_extra_sdl` into `pad.buttons`).
#[test]
fn steam_deck_hidraw_zero_combos_never_sticks_grip_on_release() {
    let mut s = Stream::new(vec![]);
    let imu = super::steam_deck_imu::DeckImu::new(std::path::PathBuf::new());
    s.pads.pads[0].deck_imu = Some(imu);

    // 1. Hold L4 via real DeckImu hidraw reader and settle past DeckGrips' 40 ms HOLD_US -> PC.
    s.pads.pads[0]
        .deck_imu
        .as_ref()
        .unwrap()
        .push_test_extra_at(button::PADDLE2, 1_000_000);
    s.pads.flush_deck_extra_buttons_at(&mut s.queue, 1_000_000);
    s.pads.flush_deck_extra_buttons_at(&mut s.queue, 1_050_000);
    assert_eq!(s.sent_buttons().last().copied(), Some(button::PADDLE2));
    assert!(s.pads.pads[0].combo_gate.is_none());
    assert_eq!(s.pads.pads[0].deck_extra_sdl, 0);

    // 2. While L4 is held, press A and move a stick via SDL.
    s.down(A_BTN);
    s.axis(SDL_GAMEPAD_AXIS_LEFTX, 16_000);
    assert_eq!(
        s.sent_buttons().last().copied(),
        Some(button::A | button::PADDLE2)
    );

    // 3. Release L4 via hidraw: must release PADDLE2 immediately, leaving only A!
    s.pads.pads[0]
        .deck_imu
        .as_ref()
        .unwrap()
        .push_test_extra_at(0, 1_100_000);
    s.pads.flush_deck_extra_buttons_at(&mut s.queue, 1_100_000);
    assert_eq!(
        s.sent_buttons().last().copied(),
        Some(button::A),
        "releasing hidraw L4 after SDL input must not leave PADDLE2 stuck"
    );
    s.axis(SDL_GAMEPAD_AXIS_LEFTX, 0);
    assert_eq!(s.sent_buttons().last().copied(), Some(button::A));
    assert_eq!(s.pads.pads[0].deck_extra_sdl, 0);
}

/// B2 (Finding #4 through real `DeckImu` + `send_state`): Steam Deck Game Mode hidraw grips
/// (`L4/R4/L5/R5`) trigger combinations through `flush_deck_extra_buttons` -> `protocol::send_state`
/// without leaking raw paddles via `send_state`'s `deck_imu.extra_buttons()`.
#[test]
fn steam_deck_hidraw_extra_buttons_trigger_combos_without_leaking() {
    let mut s = Stream::new(vec![Rule {
        buttons: button::PADDLE1 | button::PADDLE2,
        target: button::MISC,
    }]);
    let imu = super::steam_deck_imu::DeckImu::new(std::path::PathBuf::new());
    s.pads.pads[0].deck_imu = Some(imu);

    // 1. L4 alone via real DeckImu (settled past DeckGrips HOLD_US) -> withheld inside 80 ms
    // combo window, send_state MUST send 0 (never OR raw deck_imu.extra_buttons()).
    s.pads.pads[0]
        .deck_imu
        .as_ref()
        .unwrap()
        .push_test_extra_at(button::PADDLE2, 1_000_000);
    s.pads.flush_deck_extra_buttons_at(&mut s.queue, 1_000_000);
    s.pads.flush_deck_extra_buttons_at(&mut s.queue, 1_050_000);
    assert_eq!(
        s.pads.pads[0].deck_imu.as_ref().unwrap().extra_buttons(),
        button::PADDLE2
    );
    assert_eq!(
        s.sent_buttons().last().copied(),
        Some(0),
        "L4 alone must wait in gate and send_state must not OR raw deck_imu.extra_buttons()"
    );

    // 2. R4 joins -> Quick Access (MISC) ONLY, never MISC | PADDLE1 | PADDLE2!
    s.pads.pads[0]
        .deck_imu
        .as_ref()
        .unwrap()
        .push_test_extra_at(button::PADDLE1 | button::PADDLE2, 1_060_000);
    s.pads.flush_deck_extra_buttons_at(&mut s.queue, 1_060_000);
    s.pads.flush_deck_extra_buttons_at(&mut s.queue, 1_110_000);
    assert_eq!(
        s.sent_buttons().last().copied(),
        Some(button::MISC),
        "L4+R4 from real DeckImu must send Quick Access ONLY without leaking raw paddles"
    );

    // 3. Release L4 -> Quick Access clears immediately and R4 remains hidden.
    s.pads.pads[0]
        .deck_imu
        .as_ref()
        .unwrap()
        .push_test_extra_at(button::PADDLE1, 1_120_000);
    s.pads.flush_deck_extra_buttons_at(&mut s.queue, 1_120_000);
    assert_eq!(s.sent_buttons().last().copied(), Some(0));
}

/// S1 + SC26 empty-list byte-exactness: Direct SC26 releasing a pending combo button and pulling a
/// trigger in the exact same 1 ms HID report must still flush that button in the leading `passed`
/// report before the trigger; with an empty list, no combo gate is created and bytes stay identical.
#[test]
fn direct_sc26_simultaneous_release_and_trigger_flushes_pending_button() {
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
        fn write_output(&mut self, report: &[u8]) -> Result<usize, String> { Ok(report.len()) }
        fn send_feature_report(&mut self, report: &[u8]) -> Result<usize, String> { Ok(report.len()) }
        fn get_feature_report(&mut self, _buf: &mut [u8]) -> Result<usize, String> { Ok(0) }
    }
    struct Backend(Reports);
    impl HidBackend for Backend {
        fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
            vec![HidDeviceInfo {
                path: "sc26-s1-0".into(),
                vid: 0x28DE,
                pid: 0x1302,
                usage_page: 0xFF00,
                interface_number: 2,
                busid: None,
            }]
        }
        fn open(&self, _path: &str) -> Result<Box<dyn HidDevice>, String> {
            Ok(crate::steam_controller_2026::reporting_for_test(Dev(Arc::clone(&self.0))))
        }
    }

    let make_sc = |rules: Vec<Rule>| {
        let reports = Reports::default();
        let mut s = Stream::new(rules);
        s.pads.pads.clear();
        s.pads.sc26 = Sc26Manager::with_backend(Arc::new(Backend(Arc::clone(&reports))));
        s.pads.prepare_sc26_announce();
        s.pads.announce_all(&mut s.queue);
        s.raw_packets();
        (s, reports)
    };
    let send_hid = |s: &mut Stream, reports: &Reports, seq: u8, buttons: u32, rt: i16| {
        let mut data = vec![0u8; INPUT_REPORT_SIZE];
        data[0] = INPUT_REPORT_ID;
        data[1] = seq;
        data[2..6].copy_from_slice(&buttons.to_le_bytes());
        data[8..10].copy_from_slice(&rt.to_le_bytes());
        reports.lock().unwrap().push_back(data);
        s.pads.poll_sc26_with_local_actions(Some(&mut s.queue), true, true);
    };

    // Empty list: zero combo_gate created and immediate raw paddles pass through unchanged.
    let (mut empty_s, empty_r) = make_sc(vec![]);
    send_hid(&mut empty_s, &empty_r, 1, sc26_btn::R4, 0);
    assert_eq!(empty_s.sent_buttons(), [button::PADDLE1]);
    assert!(
        empty_s
            .pads
            .sc26
            .controllers_mut()
            .iter()
            .all(|c| c.chord.combo_gate.is_none())
    );

    // S1: hold R4 (PADDLE1, pending inside 80 ms), then release R4 and pull RT in the SAME 1 ms report.
    let (mut s, reports) = make_sc(vec![Rule {
        buttons: button::PADDLE1 | button::PADDLE2,
        target: button::SPECIAL,
    }]);
    send_hid(&mut s, &reports, 1, sc26_btn::R4, 0);
    assert_eq!(s.sent_buttons(), [0]);
    send_hid(&mut s, &reports, 2, 0, i16::MAX);
    let sent = s.sent_buttons();
    assert!(
        sent.contains(&button::PADDLE1),
        "simultaneous release+trigger on SC26 must flush PADDLE1 in leading report, got {sent:?}"
    );
}

/// S2: `guide_tick_mode` expiring a pending button combo that completes a `Select + X` keyboard
/// shortcut must surface the shortcut via `take_tick_shortcut()` instead of discarding it.
#[test]
fn guide_tick_surfaces_shortcut_fired_when_pending_combo_expires() {
    use nightjar_policy::controller::pad_shortcut::Combo as ShortcutCombo;

    let mut s = Stream::new(vec![Rule {
        buttons: button::PADDLE1 | button::X,
        target: button::SPECIAL,
    }]);
    s.pads.set_shortcuts(vec![(
        ShortcutCombo::X,
        crate::shortcuts::Shortcut {
            id: "s1".into(),
            name: "Win".into(),
            keys: vec!["WIN".into()],
            steps: vec![],
        },
    )]);
    let x_btn = SDL_GAMEPAD_BUTTON_WEST.0;

    assert_eq!(s.down(SELECT), None);
    assert_eq!(s.down(x_btn), None);
    // Wait 90 ms for X's combo chord window to expire while Select is still waiting in shortcut_gate.
    s.tick(90);
    assert_eq!(
        s.pads.take_tick_shortcut(),
        Some(ShortcutCombo::X),
        "combo timeout releasing X while Select waits must fire Select+X shortcut"
    );
}

/// S3: Toggling controller mouse mode on via 750 ms Start-hold while a combination targeting `A` is
/// active must release the combo target and send zero stray left-mouse clicks.
#[test]
fn start_hold_mouse_toggle_releases_combo_target_without_stray_click() {
    use nightjar_policy::controller::pad_combo::ComboButton;

    let mut s = Stream::new(vec![Rule {
        buttons: button::PADDLE1 | button::PADDLE2,
        target: button::A,
    }]);
    let mut saved = PadCombos::default();
    saved
        .add(
            button::PADDLE1 | button::PADDLE2,
            Target::Button(ComboButton::A),
            Reserved::default(),
        )
        .unwrap();
    let cfg = crate::config::Settings {
        controller_mouse: true,
        controller_button_combos: saved.encode(),
        ..Default::default()
    };
    s.pads.configure(&cfg);

    // Hold P1 + P2 -> injects A.
    s.down(P1);
    s.down(P2);
    assert_eq!(s.sent_buttons().last().copied(), Some(button::A));

    // Hold Start for 750 ms (simulate elapsed start time directly on pad.mouse) and release Start.
    s.down(START);
    s.pads.pads[0]
        .mouse
        .backdate_start_for_test(Duration::from_millis(800));
    s.raw_packets();
    let act = s.up(START);
    assert_eq!(act, Some(Action::Mouse(true)));
    let packets = s.raw_packets();
    // Ensure zero mouse button press packets were sent on the toggle-on frame!
    let mouse_clicks = packets.iter().filter(|p| {
        p.len() >= 8 && u32::from_le_bytes(p[4..8].try_into().unwrap()) == 0x0000_0008
    });
    assert_eq!(
        mouse_clicks.count(),
        0,
        "toggling mouse mode on while P1+P2->A is held must not send a stray left click"
    );
}

/// Two controllers in Single player mode never cross-combine.
#[test]
fn two_controllers_never_cross_combine() {
    let mut s = Stream::new(vec![Rule {
        buttons: button::PADDLE1 | button::PADDLE2,
        target: button::SPECIAL,
    }]);
    s.pads.push_test_mouse_pad((0, 0), (0, 0));
    s.pads.pads[1].id = SDL_JoystickID(2);
    s.pads.pads[1].mouse.active = false;
    s.pads.pads[1].sent_as = 0;

    s.event(&press(1, P1, true), true);
    s.event(&press(2, P2, true), true);
    assert!(
        s.sent_buttons().iter().all(|b| (*b & button::SPECIAL) == 0),
        "Pad 1 holding P1 + Pad 2 holding P2 must never cross-combine"
    );
}

/// I6: A Split Screen second side (`Gamepads::for_second_side`) with a pending combo or tap reports
/// `guide_waiting() == true` so the presenting side wakes on time instead of sleeping 500 ms.
#[test]
fn split_screen_second_side_pending_combo_reports_guide_waiting() {
    let mut saved = PadCombos::default();
    saved
        .add(button::PADDLE1 | button::PADDLE2, Target::GUIDE, Reserved::default())
        .unwrap();
    let cfg = crate::config::Settings {
        controller_button_combos: saved.encode(),
        ..Default::default()
    };
    let primary = Gamepads::default();
    let mut second = primary.for_second_side(&cfg);
    second.push_test_mouse_pad((0, 0), (0, 0));
    second.pads[0].mouse.active = false;
    let mut queue = InputQueue::new(&HostCapabilities {
        app_version: [7, 1, 431, -1],
        feature_flags: 0x03,
        ..Default::default()
    });
    assert!(!second.guide_waiting());
    second.handle(&press(1, P1, true), &mut queue);
    assert!(
        second.guide_waiting(),
        "I6: Split Screen second side holding a combo member must report guide_waiting"
    );
}
