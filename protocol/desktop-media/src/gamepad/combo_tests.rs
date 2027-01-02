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
            Target::Guide,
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
}
