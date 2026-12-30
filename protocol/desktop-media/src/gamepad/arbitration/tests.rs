//! SDL virtual gamepad tests for USB forwarding arbitration: a forwarded controller is paused
//! here and comes back on every way the forwarding ends.

use nightjar_core::control::HostCapabilities;
use nightjar_core::input::packets::button;

use super::super::*;
use crate::usb_arbitration::{Forwarded, Registry};

const DUALSENSE: (u16, u16) = (0x054c, 0x0ce6);
const XBOX: (u16, u16) = (0x045e, 0x0b12);

/// A virtual gamepad SDL reports with `vid:pid` and no path (so no busid).
unsafe fn virtual_pad((vid, pid): (u16, u16)) -> SDL_JoystickID {
    // SAFETY: the caller holds the SDL test lock.
    unsafe { virtual_pad_with_buttons((vid, pid), SDL_GAMEPAD_BUTTON_COUNT.0 as u16) }
}

unsafe fn virtual_pad_with_buttons((vid, pid): (u16, u16), count: u16) -> SDL_JoystickID {
    // SAFETY: the caller holds the SDL test lock; the descriptor outlives the attach.
    unsafe {
        let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
        desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
        desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
        desc.vendor_id = vid;
        desc.product_id = pid;
        desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
        desc.nbuttons = count;
        desc.button_mask = (1u32 << count) - 1;
        desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
        desc.name = c"Nightjar arbitration pad".as_ptr();
        let id = SDL_AttachVirtualJoystick(&desc);
        assert!(id.0 != 0, "{}", crate::sdl::error());
        id
    }
}

fn forwarded((vid, pid): (u16, u16)) -> Forwarded {
    Forwarded::new(vid, pid, "1-2")
}

/// A game's remap of the first paddle to X, for the controller model `key`.
fn paddle_as_x(key: &str) -> crate::controller_layers::MappingLayers {
    use nightjar_policy::controller::map_layers::Target;
    let mut layer = crate::controller_layers::ControlLayer::default();
    layer.set_button(16, Some(Target::To(i64::from(button::X))));
    crate::controller_layers::MappingLayers {
        game: std::collections::BTreeMap::from([(key.to_owned(), layer)]),
        ..Default::default()
    }
}

fn open_ids(pads: &Gamepads) -> Vec<u32> {
    pads.pads.iter().map(|p| p.id.0).collect()
}

/// Paused while forwarded, closed for SDL's re-adds too, and reopened by the claim's release
/// (a detach), by the end of the stream's panel, and never left paused once unplugged.
#[test]
fn a_forwarded_controller_pauses_and_comes_back_whenever_forwarding_stops() {
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let registry = Registry::new();
        let mut pads = Gamepads {
            arbitration: registry.clone(),
            ..Default::default()
        };
        let dualsense = virtual_pad(DUALSENSE);
        let xbox = virtual_pad(XBOX);
        pads.added(dualsense).unwrap();
        pads.added(xbox).unwrap();
        assert!(!pads.arbitration_due());
        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 0x03,
            ..Default::default()
        });
        pads.announce_all(&mut queue);

        // Detach: the claim is released.
        let claim = registry.claim(registry.owner(), forwarded(DUALSENSE));
        assert!(pads.arbitration_due());
        assert!(pads.arbitrate(Some(&mut queue), true).is_empty());
        assert!(!pads.arbitration_due());
        assert_eq!(
            open_ids(&pads),
            vec![xbox.0],
            "only the forwarded controller pauses"
        );
        assert_eq!(pads.paused_count(), 1);
        pads.added(dualsense).unwrap();
        assert_eq!(
            open_ids(&pads),
            vec![xbox.0],
            "SDL adding it again keeps it closed while forwarded"
        );
        claim.release();
        assert!(pads.arbitrate(Some(&mut queue), true).is_empty());
        assert_eq!(pads.paused_count(), 0);
        let back = pads
            .pads
            .iter()
            .find(|p| p.id == dualsense)
            .expect("reopened once forwarding stopped");
        assert!(back.announced, "the PC is told it arrived again");

        // The stream ends: its panel releases everything it claimed, whatever holds the devices.
        let owner = registry.owner();
        let held = registry.claim(owner, forwarded(DUALSENSE));
        pads.arbitrate(None, false);
        assert_eq!(open_ids(&pads), vec![xbox.0]);
        registry.release_owner(owner);
        pads.arbitrate(None, false);
        assert!(
            open_ids(&pads).contains(&dualsense.0),
            "back after the stream's end"
        );
        drop(held);

        // Unplugged while paused: nothing stays paused, and nothing fails to reopen.
        let claim = registry.claim(registry.owner(), forwarded(DUALSENSE));
        pads.arbitrate(None, false);
        assert_eq!(pads.paused_count(), 1);
        SDL_DetachVirtualJoystick(dualsense);
        assert_eq!(
            pads.removed(dualsense),
            None,
            "a paused controller has no slot to free"
        );
        assert_eq!(pads.paused_count(), 0);
        drop(claim);
        assert!(pads.arbitrate(None, false).is_empty());
        assert_eq!(open_ids(&pads), vec![xbox.0]);

        // The forwarded controller leaves SDL (its driver went to the forwarding), and another
        // of the model arrives meanwhile: it is opened, and later claims don't guess it either.
        let other_dualsense = virtual_pad(DUALSENSE);
        let claim = registry.claim(registry.owner(), forwarded(DUALSENSE));
        pads.arbitrate(None, false);
        pads.added(other_dualsense).unwrap();
        assert!(
            open_ids(&pads).contains(&other_dualsense.0),
            "a newcomer is never paused on a guess"
        );
        let _webcam = registry.claim(registry.owner(), forwarded((0x046d, 0x085e)));
        pads.arbitrate(None, false);
        assert!(
            open_ids(&pads).contains(&other_dualsense.0),
            "nor by the next claim's arbitration"
        );
        drop(claim);
        pads.arbitrate(None, false);
        pads.removed(other_dualsense);
        SDL_DetachVirtualJoystick(other_dualsense);

        // A forwarded device of another model leaves every controller alone.
        pads.arbitrate(None, false);
        assert_eq!(open_ids(&pads), vec![xbox.0]);

        pads.close_all();
        SDL_DetachVirtualJoystick(xbox);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

#[test]
fn poll_sc26_never_locks_or_wakes_input_queue_when_empty_or_idle() {
    use crate::steam_controller_2026::{HidBackend, HidDevice, HidDeviceInfo, Sc26Manager};
    use std::sync::Arc;

    struct EmptyBackend;
    impl HidBackend for EmptyBackend {
        fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
            Vec::new()
        }
        fn open(&self, _path: &str) -> Result<Box<dyn HidDevice>, String> {
            Err("no device".into())
        }
    }

    let mut pads = Gamepads {
        sc26: Sc26Manager::with_backend(Arc::new(EmptyBackend)),
        ..Default::default()
    };
    let mut queue_locks = 0usize;
    for _ in 0..5 {
        let _ = pads.poll_sc26_with(true, true, |_| {
            queue_locks += 1;
        });
    }
    assert_eq!(
        queue_locks, 0,
        "default path with no SC26 attached must never lock InputQueue or wake the control thread"
    );
}

#[test]
fn sc26_direct_hid_is_skipped_under_gamescope_or_steam_unless_overridden() {
    use SteamControllerDirect::{Automatic, Off, On};
    let allowed = super::super::sc26_direct_hid_allowed_for;
    assert!(allowed(false, false, None, Automatic));
    assert!(!allowed(true, false, None, Automatic));
    assert!(!allowed(false, true, None, Automatic));
    assert!(!allowed(true, true, None, Automatic));
    // The player's choice counts everywhere, and the environment wins over it.
    for (gamescope, in_steam) in [(false, false), (true, false), (false, true)] {
        assert!(allowed(gamescope, in_steam, None, On));
        assert!(!allowed(gamescope, in_steam, None, Off));
        for setting in [Automatic, On, Off] {
            assert!(allowed(gamescope, in_steam, Some("1"), setting));
            assert!(!allowed(gamescope, in_steam, Some("0"), setting));
        }
    }
    assert_eq!(
        crate::config::Settings::default().steam_controller_direct,
        Automatic
    );

    assert!(!super::super::launched_in_steam_for(None, None, None));
    assert!(!super::super::launched_in_steam_for(
        Some(""),
        Some("0"),
        Some("0")
    ));
    assert!(super::super::launched_in_steam_for(Some("480"), None, None));
    assert!(super::super::launched_in_steam_for(
        None,
        Some("1234567890"),
        None
    ));
    assert!(super::super::launched_in_steam_for(None, None, Some("1")));
}

#[test]
fn sc26_disabled_when_controllers_off_never_opens_hid_or_disables_lizard_mode() {
    use crate::steam_controller_2026::{HidBackend, HidDevice, HidDeviceInfo, Sc26Manager};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct CountingState {
        opens: usize,
        features: Vec<Vec<u8>>,
    }
    struct CountingDev(Arc<Mutex<CountingState>>);
    impl HidDevice for CountingDev {
        fn read_timeout(&mut self, _buf: &mut [u8], _timeout_ms: i32) -> Result<usize, String> {
            Ok(0)
        }
        fn write_output(&mut self, report: &[u8]) -> Result<usize, String> {
            Ok(report.len())
        }
        fn send_feature_report(&mut self, report: &[u8]) -> Result<usize, String> {
            self.0.lock().unwrap().features.push(report.to_vec());
            Ok(report.len())
        }
        fn get_feature_report(&mut self, _buf: &mut [u8]) -> Result<usize, String> {
            Ok(0)
        }
    }
    struct CountingBackend(Arc<Mutex<CountingState>>);
    impl HidBackend for CountingBackend {
        fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
            vec![HidDeviceInfo {
                path: "sc26-usb-0".into(),
                vid: 0x28DE,
                pid: 0x1302,
                usage_page: 0xFF00,
                interface_number: 2,
                busid: None,
            }]
        }
        fn open(&self, _path: &str) -> Result<Box<dyn HidDevice>, String> {
            self.0.lock().unwrap().opens += 1;
            Ok(crate::steam_controller_2026::reporting_for_test(
                CountingDev(Arc::clone(&self.0)),
            ))
        }
    }

    let state = Arc::new(Mutex::new(CountingState::default()));
    let mut pads = Gamepads {
        sc26: Sc26Manager::with_backend(Arc::new(CountingBackend(Arc::clone(&state)))),
        ..Default::default()
    };
    pads.configure(&crate::config::Settings {
        controllers: false,
        ..Default::default()
    });
    for _ in 0..3 {
        let _ = pads.poll_sc26(None, false);
    }
    assert_eq!(
        state.lock().unwrap().opens,
        0,
        "SC26 HID must not be opened when controllers=false"
    );
    assert!(
        state.lock().unwrap().features.is_empty(),
        "Lizard Mode disable report must not be sent when controllers=false"
    );
    assert!(!pads.has_sc26());

    // Turning controllers on opens SC26 on the next poll; turning it off closes it again.
    pads.configure(&crate::config::Settings {
        controllers: true,
        ..Default::default()
    });
    let _ = pads.poll_sc26(None, false);
    assert_eq!(state.lock().unwrap().opens, 1);
    assert!(pads.has_sc26());

    // Split screen's other side has them: closed, whatever this side's settings say, until this
    // side takes them back.
    let on = crate::config::Settings {
        controllers: true,
        ..Default::default()
    };
    pads.leave_sc26(true);
    pads.configure(&on);
    pads.prepare_sc26_announce();
    assert_eq!(state.lock().unwrap().opens, 1);
    assert!(!pads.has_sc26());
    pads.leave_sc26(false);
    pads.configure(&on);
    pads.prepare_sc26_announce();
    assert_eq!(state.lock().unwrap().opens, 2);
    assert!(pads.has_sc26());

    pads.configure(&crate::config::Settings {
        controllers: false,
        ..Default::default()
    });
    assert!(!pads.has_sc26());
}

#[test]
fn sc26_unplug_while_send_live_false_flushes_removal_and_cancelled_touches() {
    use crate::steam_controller_2026::{HidBackend, HidDevice, HidDeviceInfo, Sc26Manager};
    use nightjar_core::input::packets::magic;
    use nightjar_policy::sc26_hid::{INPUT_REPORT_ID, INPUT_REPORT_SIZE, sc26_btn};
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct MockSt {
        present: bool,
        fail_read: bool,
        reports: VecDeque<Vec<u8>>,
    }
    struct MockDev(Arc<Mutex<MockSt>>);
    impl HidDevice for MockDev {
        fn read_timeout(&mut self, buf: &mut [u8], _timeout_ms: i32) -> Result<usize, String> {
            let mut st = self.0.lock().unwrap();
            if st.fail_read {
                return Err("unplugged".into());
            }
            let Some(pkt) = st.reports.pop_front() else {
                return Ok(0);
            };
            let n = pkt.len().min(buf.len());
            buf[..n].copy_from_slice(&pkt[..n]);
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
    struct MockBackend(Arc<Mutex<MockSt>>);
    impl HidBackend for MockBackend {
        fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
            if self.0.lock().unwrap().present {
                vec![HidDeviceInfo {
                    path: "sc26-usb-0".into(),
                    vid: 0x28DE,
                    pid: 0x1302,
                    usage_page: 0xFF00,
                    interface_number: 2,
                    busid: None,
                }]
            } else {
                Vec::new()
            }
        }
        fn open(&self, _path: &str) -> Result<Box<dyn HidDevice>, String> {
            Ok(crate::steam_controller_2026::reporting_for_test(MockDev(
                Arc::clone(&self.0),
            )))
        }
    }

    let make_report = |seq: u8, buttons: u32| {
        let mut pkt = vec![0u8; INPUT_REPORT_SIZE];
        pkt[0] = INPUT_REPORT_ID;
        pkt[1] = seq;
        pkt[2..6].copy_from_slice(&buttons.to_le_bytes());
        pkt
    };

    let st = Arc::new(Mutex::new(MockSt {
        present: true,
        ..Default::default()
    }));
    let mut pads = Gamepads {
        sc26: Sc26Manager::with_backend(Arc::new(MockBackend(Arc::clone(&st)))),
        ..Default::default()
    };
    let mut queue = InputQueue::new(&HostCapabilities {
        app_version: [7, 1, 431, -1],
        feature_flags: 0x03 | nightjar_core::control::negotiation::feature::CONTROLLER_TOUCH_EVENTS,
        ..Default::default()
    });
    let drain_q = |q: &mut InputQueue| -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        q.poll(std::time::Instant::now(), false, &mut out);
        out.into_iter().map(|p| p.data).collect()
    };
    pads.prepare_sc26_announce();
    pads.announce_all(&mut queue);
    let _ = drain_q(&mut queue);

    // Touch down while live -> active trackpad contact on host.
    st.lock()
        .unwrap()
        .reports
        .push_back(make_report(1, sc26_btn::LEFT_PAD_TOUCH));
    let _ = pads.poll_sc26(Some(&mut queue), true);
    let live_packets = drain_q(&mut queue);
    assert!(!live_packets.is_empty());

    // While Control Center is open / Curtain is down (send_live = false):
    // live button presses must NOT lock or write to InputQueue, yet emit local synthetic events.
    st.lock()
        .unwrap()
        .reports
        .push_back(make_report(2, sc26_btn::LEFT_PAD_TOUCH | sc26_btn::A));
    let mut locks = 0usize;
    let _ = pads.poll_sc26_with(false, true, |f| {
        locks += 1;
        f(&mut queue);
    });
    assert_eq!(
        locks, 0,
        "live SC26 buttons with send_live=false must not lock InputQueue"
    );
    assert!(drain_q(&mut queue).is_empty());
    let local = pads.take_sc26_events();
    assert!(
        local.iter().any(|e| unsafe {
            SDL_EventType(e.r#type) == SDL_EVENT_GAMEPAD_BUTTON_DOWN
                && e.gbutton.button == SDL_GAMEPAD_BUTTON_SOUTH.0 as u8
        }),
        "expected synthetic local button-down event for A"
    );

    // Unplug while send_live = false -> cancelled touch AND send_removed MUST be flushed.
    {
        let mut guard = st.lock().unwrap();
        guard.present = false;
        guard.fail_read = true;
    }
    let _ = pads.poll_sc26(Some(&mut queue), false);
    let unplug_packets = drain_q(&mut queue);
    let has_touch_cancel = unplug_packets.iter().any(|p| {
        p.len() >= 8 && u32::from_le_bytes(p[4..8].try_into().unwrap()) == magic::CONTROLLER_TOUCH
    });
    let has_controller_clear = unplug_packets.iter().any(|p| {
        p.len() >= 14
            && u32::from_le_bytes(p[4..8].try_into().unwrap()) == magic::MULTI_CONTROLLER
            && u16::from_le_bytes(p[12..14].try_into().unwrap()) == 0
    });
    assert!(
        has_touch_cancel,
        "unplug under send_live=false must cancel active SC26 trackpad contacts"
    );
    assert!(
        has_controller_clear,
        "unplug under send_live=false must send_removed with active_mask=0"
    );
    assert!(!pads.has_sc26());
}

#[test]
fn sc26_local_nav_curtain_guide_hold_back_and_quit_chords() {
    use crate::steam_controller_2026::{
        HidBackend, HidDevice, HidDeviceInfo, Sc26Manager, sc26_joystick_id,
    };
    use nightjar_core::input::packets::{button, magic};
    use nightjar_policy::sc26_hid::{INPUT_REPORT_ID, INPUT_REPORT_SIZE, sc26_btn};
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    #[derive(Default)]
    struct MockSt {
        reports: VecDeque<Vec<u8>>,
    }
    struct MockDev(Arc<Mutex<MockSt>>);
    impl HidDevice for MockDev {
        fn read_timeout(&mut self, buf: &mut [u8], _timeout_ms: i32) -> Result<usize, String> {
            let Some(pkt) = self.0.lock().unwrap().reports.pop_front() else {
                return Ok(0);
            };
            let n = pkt.len().min(buf.len());
            buf[..n].copy_from_slice(&pkt[..n]);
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
    struct MockBackend(Arc<Mutex<MockSt>>);
    impl HidBackend for MockBackend {
        fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
            vec![HidDeviceInfo {
                path: "sc26-usb-0".into(),
                vid: 0x28DE,
                pid: 0x1302,
                usage_page: 0xFF00,
                interface_number: 2,
                busid: None,
            }]
        }
        fn open(&self, _path: &str) -> Result<Box<dyn HidDevice>, String> {
            Ok(crate::steam_controller_2026::reporting_for_test(MockDev(
                Arc::clone(&self.0),
            )))
        }
    }

    let make_report = |seq: u8, buttons: u32, lx: i16, ly: i16| {
        let mut pkt = vec![0u8; INPUT_REPORT_SIZE];
        pkt[0] = INPUT_REPORT_ID;
        pkt[1] = seq;
        pkt[2..6].copy_from_slice(&buttons.to_le_bytes());
        pkt[10..12].copy_from_slice(&lx.to_le_bytes());
        pkt[12..14].copy_from_slice(&ly.to_le_bytes());
        pkt
    };
    let host_buttons = |packets: &[Vec<u8>]| -> Vec<u32> {
        packets
            .iter()
            .filter(|p| {
                p.len() >= 34
                    && u32::from_le_bytes(p[4..8].try_into().unwrap()) == magic::MULTI_CONTROLLER
            })
            .map(|p| {
                let lo = u32::from(u16::from_le_bytes(p[16..18].try_into().unwrap()));
                let hi = u32::from(u16::from_le_bytes(p[30..32].try_into().unwrap())) << 16;
                lo | hi
            })
            .collect()
    };

    let st = Arc::new(Mutex::new(MockSt::default()));
    let mut pads = Gamepads {
        sc26: Sc26Manager::with_backend(Arc::new(MockBackend(Arc::clone(&st)))),
        ..Default::default()
    };
    pads.configure(&crate::config::Settings {
        controllers: true,
        guide_hold_ms: 1000,
        back_opens_menu: true,
        gamepad_quit_combo: crate::config::GamepadQuitCombo::StartSelectLbRb,
        ..Default::default()
    });
    let mut queue = InputQueue::new(&HostCapabilities {
        app_version: [7, 1, 431, -1],
        feature_flags: 0x03,
        ..Default::default()
    });
    let drain_q = |q: &mut InputQueue| -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        q.poll(Instant::now(), false, &mut out);
        out.into_iter().map(|p| p.data).collect()
    };
    pads.prepare_sc26_announce();
    pads.announce_all(&mut queue);
    let _ = drain_q(&mut queue);

    // 1. Launcher / Control Center local navigation events (D-pad Down + Left stick Up -> SDL -Y).
    let sc26_id = sc26_joystick_id(0);
    assert!(pads.real_pad_type(sc26_id) == Some(SDL_GAMEPAD_TYPE_XBOX360));
    st.lock()
        .unwrap()
        .reports
        .push_back(make_report(1, sc26_btn::DPAD_DOWN, 0, 30_000));
    let _ = pads.poll_sc26(Some(&mut queue), false);
    let nav_events = pads.take_sc26_events();
    assert!(nav_events.iter().any(|e| unsafe {
        SDL_EventType(e.r#type) == SDL_EVENT_GAMEPAD_BUTTON_DOWN
            && e.gbutton.which == sc26_id
            && e.gbutton.button == SDL_GAMEPAD_BUTTON_DPAD_DOWN.0 as u8
    }));
    assert!(nav_events.iter().any(|e| unsafe {
        SDL_EventType(e.r#type) == SDL_EVENT_GAMEPAD_AXIS_MOTION
            && e.gaxis.which == sc26_id
            && e.gaxis.axis == SDL_GAMEPAD_AXIS_LEFTY.0 as u8
            && e.gaxis.value == -30_000
    }));
    assert_eq!(
        pads.sc26_nav_held(sc26_id.0, Some(SDL_GAMEPAD_BUTTON_DPAD_DOWN.0 as u8), None),
        Some(true)
    );
    assert_eq!(
        pads.sc26_nav_held(
            sc26_id.0,
            None,
            Some((SDL_GAMEPAD_AXIS_LEFTY.0 as u8, false))
        ),
        Some(true)
    );

    // 2. Launch Curtain chords via synthetic SC26 events (Hold Guide + Back).
    let mut guide_down: SDL_Event = unsafe { std::mem::zeroed() };
    guide_down.gbutton = SDL_GamepadButtonEvent {
        r#type: SDL_EVENT_GAMEPAD_BUTTON_DOWN,
        which: sc26_id,
        button: SDL_GAMEPAD_BUTTON_GUIDE.0 as u8,
        down: true,
        ..Default::default()
    };
    assert!(pads.curtain_button_clean(sc26_id));
    assert_eq!(pads.handle_curtain(&guide_down), None);
    assert!(!pads.curtain_button_clean(sc26_id));
    assert!(pads.guide_waiting());
    assert!(pads.guide_tick_mode(
        Instant::now() + Duration::from_millis(1100),
        true,
        &mut queue
    ));
    let mut guide_up = guide_down;
    guide_up.r#type = SDL_EVENT_GAMEPAD_BUTTON_UP.0;
    guide_up.gbutton.down = false;
    assert_eq!(pads.handle_curtain(&guide_up), None);
    pads.clear_curtain_state();

    // Reset live button baseline before live stream chord checks.
    st.lock()
        .unwrap()
        .reports
        .push_back(make_report(2, 0, 0, 0));
    let _ = pads.poll_sc26(Some(&mut queue), true);
    let _ = pads.take_sc26_events();
    let _ = drain_q(&mut queue);

    // 3. Live stream Hold Guide suppresses host SPECIAL and opens menu after guide_hold_ms.
    st.lock()
        .unwrap()
        .reports
        .push_back(make_report(3, sc26_btn::STEAM, 0, 0));
    assert_eq!(pads.poll_sc26(Some(&mut queue), true), None);
    let pkts = drain_q(&mut queue);
    assert!(
        host_buttons(&pkts)
            .iter()
            .all(|&b| b & button::SPECIAL == 0)
    );
    assert!(pads.guide_waiting());
    assert!(pads.guide_tick_mode(
        Instant::now() + Duration::from_millis(1100),
        false,
        &mut queue
    ));
    st.lock()
        .unwrap()
        .reports
        .push_back(make_report(4, 0, 0, 0));
    let _ = pads.poll_sc26(Some(&mut queue), true);
    let _ = drain_q(&mut queue);

    // 4. Live stream Back button opens Control Center and strips BACK from host.
    st.lock()
        .unwrap()
        .reports
        .push_back(make_report(5, sc26_btn::MENU, 0, 0));
    assert_eq!(
        pads.poll_sc26(Some(&mut queue), true),
        Some(crate::gamepad::Action::Menu)
    );
    let pkts = drain_q(&mut queue);
    assert!(host_buttons(&pkts).iter().all(|&b| b & button::BACK == 0));
    st.lock()
        .unwrap()
        .reports
        .push_back(make_report(6, 0, 0, 0));
    let _ = pads.poll_sc26(Some(&mut queue), true);
    let _ = drain_q(&mut queue);

    // 5. Live stream Quit chord (Start + Back + LB + RB) returns Action::Quit and neutralizes host state.
    let quit_bits = sc26_btn::VIEW | sc26_btn::MENU | sc26_btn::L | sc26_btn::R;
    st.lock()
        .unwrap()
        .reports
        .push_back(make_report(7, quit_bits, 10_000, 10_000));
    assert_eq!(
        pads.poll_sc26(Some(&mut queue), true),
        Some(crate::gamepad::Action::Quit)
    );
    let pkts = drain_q(&mut queue);
    assert_eq!(host_buttons(&pkts).last().copied(), Some(0));
}

#[cfg(windows)]
#[test]
fn windows_opening_claim_suspends_and_restores_sdl_gamepad_subsystem() {
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls serialized under `TEST_LOCK` on the test thread.
    unsafe {
        assert!(
            SDL_Init(SDL_INIT_GAMEPAD | SDL_INIT_EVENTS),
            "{}",
            crate::sdl::error()
        );
        assert_ne!(SDL_WasInit(SDL_INIT_GAMEPAD).0, 0);

        let registry = Registry::new();
        let mut pads = Gamepads {
            arbitration: registry.clone(),
            ..Default::default()
        };
        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 0x03
                | nightjar_core::control::negotiation::feature::CONTROLLER_TOUCH_EVENTS,
            ..Default::default()
        });
        // Attach a bystander virtual pad with active touchpad contact and motion rates;
        // verify suspend releases touchpad contacts and captures motion_rates, `reset()` clears
        // suspended stream state, and dead paused IDs do not leak after resume.
        let bystander = virtual_pad(XBOX);
        pads.added(bystander).unwrap();
        pads.announce_all(&mut queue);
        pads.pads[0].motion_rates[0].set(125);
        pads.pads[0].motion_rates[1].set(250);
        pads.pads[0].touchpad_contacts.push((0, 7));
        let before_suspend_packets = queue.len();

        let claim =
            registry.claim_opening(registry.owner(), Forwarded::new(0x28de, 0x1304, "1-2.2"));
        assert!(pads.arbitrate(Some(&mut queue), false).is_empty());
        assert_eq!(
            SDL_WasInit(SDL_INIT_GAMEPAD).0,
            0,
            "SDL HIDAPI/DirectInput released for usbipd-win"
        );
        assert!(
            queue.len() > before_suspend_packets,
            "touchpad contact cancelled before closing bystander"
        );
        assert_eq!(pads.suspended_pads.len(), 1);
        assert_eq!(pads.suspended_pads[0].motion_rates, [125, 250]);

        // Stream end while suspended clears announced & motion_rates inside `suspended_pads`.
        pads.reset();
        assert!(!pads.suspended_pads[0].announced);
        assert_eq!(pads.suspended_pads[0].motion_rates, [0, 0]);

        claim.finish_opening();
        assert!(pads.arbitrate(Some(&mut queue), false).is_empty());
        assert_ne!(
            SDL_WasInit(SDL_INIT_GAMEPAD).0,
            0,
            "SDL gamepad subsystem restored after open"
        );
        assert_eq!(
            pads.paused_count(),
            0,
            "no stale pre-suspend SDL_JoystickIDs leaked"
        );

        claim.release();
        assert!(pads.arbitrate(None, false).is_empty());
        pads.close_all();
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

#[cfg(windows)]
#[test]
fn windows_resume_preserves_seen_for_fallback_busid_none_and_distinguishes_newcomers() {
    use super::{SuspendedPad, resolve_resume_identities};
    use crate::usb_arbitration::PadIdentity;

    let prior_paused = [PadIdentity {
        vid: DUALSENSE.0,
        pid: DUALSENSE.1,
        busid: None,
        seen: 0,
    }];
    let suspended = [SuspendedPad {
        key: "usb:045e:0b12".into(),
        usb_id: XBOX,
        index: 1,
        sent_as: 1,
        announced: true,
        refused: false,
        bt_audio_failed: false,
        motion_rates: [125, 250],
        seen: 0,
    }];
    let forwarded = [Forwarded {
        since: 1,
        ..Forwarded::new(DUALSENSE.0, DUALSENSE.1, "1-2")
    }];

    // Pre-suspend paused pad re-enumerated with a fresh SDL_JoystickID keeps `seen = 0`, so
    // `busid == None` fallback still pauses it rather than reopening a duplicate.
    let resumed_same = resolve_resume_identities(
        &[
            (SDL_JoystickID(99), DUALSENSE.0, DUALSENSE.1, None),
            (SDL_JoystickID(100), XBOX.0, XBOX.1, None),
        ],
        &prior_paused,
        &suspended,
        2,
    );
    let ids: Vec<PadIdentity> = resumed_same.iter().map(|(_, id)| id.clone()).collect();
    assert_eq!(ids[0].seen, 0);
    assert_eq!(ids[1].seen, 0);
    assert_eq!(
        crate::usb_arbitration::paused(&ids, &forwarded),
        vec![true, false]
    );

    // A brand-new controller of the same model arriving during open (no prior paused entry) gets
    // `seen = generation` (`2 >= 1`), so fallback arbitration never guesses it.
    let newcomer = resolve_resume_identities(
        &[(SDL_JoystickID(101), DUALSENSE.0, DUALSENSE.1, None)],
        &[],
        &[],
        2,
    );
    assert_eq!(newcomer[0].1.seen, 2);
    assert_eq!(
        crate::usb_arbitration::paused(&[newcomer[0].1.clone()], &forwarded),
        vec![false]
    );
}

#[cfg(windows)]
#[test]
fn windows_resume_restores_bystander_slots_without_collision_or_silent_rebind() {
    use super::{RestoredPadSlot, SuspendedPad, assign_restored_slots};

    let make_suspended = |key: &str, index: u8, rates: [u16; 2]| SuspendedPad {
        key: key.into(),
        usb_id: XBOX,
        index,
        sent_as: index,
        announced: true,
        refused: false,
        bt_audio_failed: false,
        motion_rates: rates,
        seen: 0,
    };

    // Case 1: Newcomer enumerates before bystander — bystander keeps slot 0 & motion rates,
    // newcomer takes free slot 1 with `announced = false`.
    let mut suspended = vec![make_suspended("usb:045e:0b12", 0, [125, 250])];
    let slots = assign_restored_slots(
        &["usb:054c:0ce6", "usb:045e:0b12"],
        &mut suspended,
        &[],
        false,
    );
    assert_eq!(
        slots,
        vec![
            RestoredPadSlot {
                index: 1,
                announced: false,
                bt_audio_failed: false,
                motion_rates: [0, 0]
            },
            RestoredPadSlot {
                index: 0,
                announced: true,
                bt_audio_failed: false,
                motion_rates: [125, 250]
            },
        ]
    );
    assert!(suspended.is_empty());

    // Case 2: SC26 took slot 0 during suspend — in multi-controller mode bystander moves to slot 1
    // with `announced = false` (so `announce_new` notifies the host instead of silently dropping it).
    let mut suspended = vec![
        make_suspended("usb:045e:0b12", 0, [125, 250]),
        make_suspended("usb:9999:0001", 2, [0, 0]),
    ];
    let slots = assign_restored_slots(&["usb:045e:0b12"], &mut suspended, &[0], false);
    assert_eq!(
        slots,
        vec![RestoredPadSlot {
            index: 1,
            announced: false,
            bt_audio_failed: false,
            motion_rates: [0, 0]
        }]
    );
    // Truly unplugged bystander remains in `suspended` for removal reporting.
    assert_eq!(suspended.len(), 1);
    assert_eq!(suspended[0].index, 2);

    // Case 3: Same slot conflict in `one_player` mode keeps `announced = true` and motion rates
    // because every controller maps to host slot 0.
    let mut suspended = vec![make_suspended("usb:045e:0b12", 0, [125, 250])];
    let slots = assign_restored_slots(&["usb:045e:0b12"], &mut suspended, &[0], true);
    assert_eq!(
        slots,
        vec![RestoredPadSlot {
            index: 1,
            announced: true,
            bt_audio_failed: false,
            motion_rates: [125, 250]
        }]
    );
}

#[test]
fn arbitrate_syncs_sc26_worker_even_after_sc26_disabled_toggle() {
    use crate::steam_controller_2026::{HidBackend, HidDevice, HidDeviceInfo, Sc26Manager};
    use nightjar_policy::sc26_hid::{HID_VENDOR_USAGE_PAGE, SC26_USB_PRODUCT_ID, VALVE_VENDOR_ID};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    #[derive(Default)]
    struct St {
        opens: usize,
        closes: usize,
    }
    struct Dev(Arc<Mutex<St>>);
    impl HidDevice for Dev {
        fn read_timeout(&mut self, _buf: &mut [u8], _timeout_ms: i32) -> Result<usize, String> {
            Ok(0)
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
    impl Drop for Dev {
        fn drop(&mut self) {
            self.0.lock().unwrap().closes += 1;
        }
    }
    struct Backend(Arc<Mutex<St>>);
    impl HidBackend for Backend {
        fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
            vec![HidDeviceInfo {
                path: "/dev/hidraw-sc26-disabled".into(),
                vid: VALVE_VENDOR_ID,
                pid: SC26_USB_PRODUCT_ID,
                usage_page: HID_VENDOR_USAGE_PAGE,
                interface_number: 2,
                busid: Some("1-10".into()),
            }]
        }
        fn open(&self, _path: &str) -> Result<Box<dyn HidDevice>, String> {
            self.0.lock().unwrap().opens += 1;
            Ok(crate::steam_controller_2026::reporting_for_test(Dev(
                Arc::clone(&self.0),
            )))
        }
    }

    let st = Arc::new(Mutex::new(St::default()));
    let registry = Registry::new();
    let mut pads = Gamepads {
        arbitration: registry.clone(),
        sc26: Sc26Manager::with_worker_backend(Arc::new(Backend(Arc::clone(&st)))),
        ..Default::default()
    };

    // Start the worker and wait until it has opened the SC26 handle.
    let _ = pads.poll_sc26(None, false);
    let deadline = Instant::now() + Duration::from_secs(2);
    while st.lock().unwrap().opens < 1 {
        assert!(Instant::now() < deadline, "SC26 worker did not open device");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(pads.sc26.has_worker());

    // Toggle controllers OFF (sends async `CloseAll`, clears `sc26.controllers` -> `is_empty() == true`)
    // and IMMEDIATELY claim the SC26 for USB forwarding + arbitrate.
    pads.configure(&crate::config::Settings {
        controllers: false,
        ..Default::default()
    });
    assert!(pads.sc26_disabled);
    assert!(pads.sc26.is_empty());
    assert!(pads.sc26.has_worker());

    let claim = registry.claim(
        registry.owner(),
        Forwarded::new(VALVE_VENDOR_ID, SC26_USB_PRODUCT_ID, "1-10"),
    );
    let _ = pads.arbitrate(None, false);
    let deadline = Instant::now() + Duration::from_secs(2);
    while pads.arbitration_due() {
        assert!(
            Instant::now() < deadline,
            "SC26 worker did not ack CloseAll/UpdateArbitration in time"
        );
        let _ = pads.arbitrate(None, false);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(claim.wait_applied(Duration::from_millis(20)));
    assert_eq!(
        st.lock().unwrap().closes,
        1,
        "Gamepads::arbitrate must wait for SC26 worker CloseAll/UpdateArbitration ack even when sc26_disabled"
    );
    pads.close_all();
}

#[test]
fn slow_sc26_worker_does_not_stall_main_thread_or_mark_applied_before_handle_closes() {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use crate::steam_controller_2026::{HidBackend, HidDevice, HidDeviceInfo, Sc26Manager};
    use nightjar_policy::sc26_hid::{HID_VENDOR_USAGE_PAGE, SC26_USB_PRODUCT_ID, VALVE_VENDOR_ID};

    #[derive(Default)]
    struct SlowState {
        opens: usize,
        closes: usize,
        allow_close: bool,
    }
    struct SlowDev(Arc<Mutex<SlowState>>);
    impl HidDevice for SlowDev {
        fn read_timeout(&mut self, _buf: &mut [u8], _timeout_ms: i32) -> Result<usize, String> {
            Ok(0)
        }
        fn write_output(&mut self, report: &[u8]) -> Result<usize, String> {
            Ok(report.len())
        }
        fn send_feature_report(&mut self, report: &[u8]) -> Result<usize, String> {
            // Simulate a slow lizard-mode restore on close/drop while `allow_close` is false.
            let deadline = Instant::now() + Duration::from_secs(30);
            while !self.0.lock().unwrap().allow_close && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(report.len())
        }
        fn get_feature_report(&mut self, _buf: &mut [u8]) -> Result<usize, String> {
            Ok(0)
        }
    }
    impl Drop for SlowDev {
        fn drop(&mut self) {
            self.0.lock().unwrap().closes += 1;
        }
    }
    struct SlowBackend(Arc<Mutex<SlowState>>);
    impl HidBackend for SlowBackend {
        fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
            vec![HidDeviceInfo {
                path: "/dev/hidraw98".into(),
                vid: VALVE_VENDOR_ID,
                pid: SC26_USB_PRODUCT_ID,
                usage_page: HID_VENDOR_USAGE_PAGE,
                interface_number: 2,
                busid: Some("1-11".into()),
            }]
        }
        fn open(&self, _path: &str) -> Result<Box<dyn HidDevice>, String> {
            self.0.lock().unwrap().opens += 1;
            Ok(crate::steam_controller_2026::reporting_for_test(SlowDev(
                Arc::clone(&self.0),
            )))
        }
    }

    let st = Arc::new(Mutex::new(SlowState {
        allow_close: true,
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut pads = Gamepads {
        arbitration: registry.clone(),
        sc26: Sc26Manager::with_worker_backend(Arc::new(SlowBackend(Arc::clone(&st)))),
        ..Default::default()
    };

    let _ = pads.poll_sc26(None, false);
    let deadline = Instant::now() + Duration::from_secs(2);
    while st.lock().unwrap().opens < 1 {
        assert!(Instant::now() < deadline, "SC26 worker did not open device");
        std::thread::sleep(Duration::from_millis(5));
    }

    // Hold the worker inside `restore_lizard_mode` (simulating a >250ms HID I/O stall).
    st.lock().unwrap().allow_close = false;
    // The first claim stalls the worker; the next two are for other devices, but each asks the
    // stalled worker again.
    let mut claims = Vec::new();
    let mut shortest = Duration::MAX;
    for (vid, pid, busid) in [
        (VALVE_VENDOR_ID, SC26_USB_PRODUCT_ID, "1-11"),
        (0x1234, 0x0001, "1-12"),
        (0x1234, 0x0002, "1-13"),
    ] {
        claims.push(registry.claim(registry.owner(), Forwarded::new(vid, pid, busid)));
        assert!(pads.arbitration_due());
        let started = Instant::now();
        let _ = pads.arbitrate(None, false);
        shortest = shortest.min(started.elapsed());
    }
    let claim = &claims[0];
    // An `arbitrate` that waited for the worker without a limit would return only after the
    // stall gave up and the device closed.
    assert_eq!(
        st.lock().unwrap().closes,
        0,
        "arbitrate must not block main thread waiting on slow SC26 worker"
    );
    // One that waited with a limit, 250 ms once, would take that long every time, while a busy
    // machine delays only some of the calls.
    assert!(
        shortest < Duration::from_millis(100),
        "every arbitrate waited for the slow SC26 worker, the shortest {shortest:?}"
    );
    assert!(
        pads.arbitration_due(),
        "arbitration_due must stay true until worker ACKs closing matching HID handles"
    );
    assert!(
        !claim.wait_applied(Duration::from_millis(30)),
        "Registry::applied must NOT advance while worker still holds the SC26 HID handle open"
    );
    assert_eq!(st.lock().unwrap().closes, 0);

    // Unblock worker close; polling arbitration_due -> arbitrate must then confirm and apply.
    st.lock().unwrap().allow_close = true;
    let deadline = Instant::now() + Duration::from_secs(2);
    while pads.arbitration_due() {
        assert!(
            Instant::now() < deadline,
            "arbitration did not settle after worker unblocked"
        );
        let _ = pads.arbitrate(None, false);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(st.lock().unwrap().closes, 1);
    assert!(
        claim.wait_applied(Duration::from_millis(20)),
        "Registry::applied must advance once worker closed the HID handle and ACKed"
    );
    pads.close_all();
}

#[test]
fn sc26_suppresses_steam_virtual_gamepad_and_reports_connected_names() {
    use std::sync::{Arc, Mutex};

    use crate::config::Settings;
    use crate::steam_controller_2026::{HidBackend, HidDevice, HidDeviceInfo, Sc26Manager};
    use nightjar_policy::sc26_hid::{
        HID_VENDOR_USAGE_PAGE, SC26_BLE_PRODUCT_ID, SC26_NEREID_PRODUCT_ID, SC26_PUCK_PRODUCT_ID,
        VALVE_VENDOR_ID,
    };

    const STEAM_VIRTUAL_PAD: (u16, u16) = (0x28DE, 0x11FF);

    struct MockDev;
    impl HidDevice for MockDev {
        fn read_timeout(&mut self, _buf: &mut [u8], _timeout_ms: i32) -> Result<usize, String> {
            Ok(0)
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
    struct MockBackend(Arc<Mutex<Vec<HidDeviceInfo>>>);
    impl HidBackend for MockBackend {
        fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
            self.0.lock().unwrap().clone()
        }
        fn open(&self, path: &str) -> Result<Box<dyn HidDevice>, String> {
            // A controller on its own handle sends state reports; an idle puck has none.
            Ok(if path.starts_with("puck") {
                Box::new(MockDev)
            } else {
                crate::steam_controller_2026::reporting_for_test(MockDev)
            })
        }
    }

    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; virtual joysticks are detached before teardown.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let devices = Arc::new(Mutex::new(Vec::<HidDeviceInfo>::new()));
        let steam_vpad = virtual_pad(STEAM_VIRTUAL_PAD);
        let xbox = virtual_pad(XBOX);

        // 1. With an idle wireless puck (no linked controller), 28de:11ff is NOT suppressed and
        //    connected_names/count do not list the idle puck.
        devices.lock().unwrap().push(HidDeviceInfo {
            path: "puck://idle".into(),
            vid: VALVE_VENDOR_ID,
            pid: SC26_PUCK_PRODUCT_ID,
            usage_page: HID_VENDOR_USAGE_PAGE,
            interface_number: 2,
            busid: None,
        });
        let mut pads = Gamepads {
            sc26: Sc26Manager::with_backend(Arc::new(MockBackend(Arc::clone(&devices)))),
            ..Default::default()
        };
        pads.prepare_sc26_announce();
        assert_eq!(pads.connected_count(), 0);
        assert!(pads.connected_names().is_empty());
        pads.added(steam_vpad).unwrap();
        assert_eq!(pads.pads.len(), 1, "idle puck must not suppress 28de:11ff");
        assert_eq!(pads.connected_count(), 1);
        #[cfg(target_os = "linux")]
        assert_eq!(
            pads.launcher_pad_source(steam_vpad),
            "Steam virtual gamepad"
        );
        pads.close_all();

        // 2. With a linked SC26 BLE controller, connected_names includes it, 28de:11ff is
        //    suppressed in added(), and non-virtual pads (Xbox) still open alongside it.
        *devices.lock().unwrap() = vec![HidDeviceInfo {
            path: "ble://sc26".into(),
            vid: VALVE_VENDOR_ID,
            pid: SC26_BLE_PRODUCT_ID,
            usage_page: HID_VENDOR_USAGE_PAGE,
            interface_number: -1,
            busid: None,
        }];
        let mut pads = Gamepads {
            sc26: Sc26Manager::with_backend(Arc::new(MockBackend(Arc::clone(&devices)))),
            ..Default::default()
        };
        pads.prepare_sc26_announce();
        assert!(pads.has_sc26());
        assert_eq!(pads.connected_count(), 1);
        assert_eq!(pads.connected_names(), vec!["Steam Controller (Bluetooth)"]);
        assert_eq!(pads.launch_mask(&Settings::default()), 0x1);

        pads.added(steam_vpad).unwrap();
        assert!(
            pads.pads.is_empty(),
            "Steam Virtual Gamepad (28de:11ff) must be suppressed while SC26 HID is active"
        );
        assert_eq!(pads.connected_count(), 1);
        assert_eq!(pads.launch_mask(&Settings::default()), 0x1);

        pads.added(xbox).unwrap();
        assert_eq!(pads.pads.len(), 1);
        assert_eq!(pads.connected_count(), 2);
        let names = pads.connected_names();
        assert!(names.contains(&"Steam Controller (Bluetooth)"));
        assert!(names.contains(&"Nightjar arbitration pad"));
        #[cfg(target_os = "linux")]
        {
            assert_eq!(pads.launcher_pad_source(xbox), "SDL gamepad");
            assert_eq!(
                pads.launcher_pad_source(crate::steam_controller_2026::sc26_joystick_id(0)),
                "direct HID"
            );
        }
        pads.close_all();

        // 3. If 28de:11ff arrived BEFORE SC26 opened, prepare_sc26_announce evicts the duplicate
        //    Steam Virtual Gamepad and keeps only the physical SC26 at slot 0.
        devices.lock().unwrap().clear();
        let mut pads = Gamepads {
            sc26: Sc26Manager::with_backend(Arc::new(MockBackend(Arc::clone(&devices)))),
            ..Default::default()
        };
        pads.added(steam_vpad).unwrap();
        assert_eq!(pads.pads.len(), 1);
        devices.lock().unwrap().push(HidDeviceInfo {
            path: "ble://sc26".into(),
            vid: VALVE_VENDOR_ID,
            pid: SC26_BLE_PRODUCT_ID,
            usage_page: HID_VENDOR_USAGE_PAGE,
            interface_number: -1,
            busid: None,
        });
        pads.prepare_sc26_announce();
        assert!(
            pads.pads.is_empty(),
            "existing 28de:11ff must be evicted once physical SC26 links"
        );
        assert_eq!(pads.connected_count(), 1);
        assert_eq!(pads.connected_names(), vec!["Steam Controller (Bluetooth)"]);
        assert_eq!(pads.active_mask(), 0x1);

        pads.close_all();

        // The Steam Machine also exposes a system gamepad for the same receiver. With
        // direct access it must not take another slot beside the linked HID controller.
        if sc26_direct_hid_allowed(SteamControllerDirect::Automatic) {
            devices.lock().unwrap().clear();
            let system = virtual_pad((VALVE_VENDOR_ID, SC26_NEREID_PRODUCT_ID));
            let mut pads = Gamepads {
                sc26: Sc26Manager::with_backend(Arc::new(MockBackend(Arc::clone(&devices)))),
                ..Default::default()
            };
            pads.added(steam_vpad).unwrap();
            pads.poll_sc26(None, false);
            assert_eq!(pads.pads.len(), 1);
            devices.lock().unwrap().push(HidDeviceInfo {
                path: "/dev/hidraw-nereid".into(),
                vid: VALVE_VENDOR_ID,
                pid: SC26_NEREID_PRODUCT_ID,
                usage_page: 0,
                interface_number: 2,
                busid: None,
            });
            pads.added(system).unwrap();
            pads.poll_sc26(None, false);
            assert!(pads.pads.is_empty());
            assert_eq!(pads.connected_names(), ["Steam Controller (Wireless Puck)"]);
            assert_eq!(pads.active_mask(), 1);
            pads.close_all();
            SDL_DetachVirtualJoystick(system);
        }
        SDL_DetachVirtualJoystick(steam_vpad);
        SDL_DetachVirtualJoystick(xbox);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

/// "Read Steam Controller (2026) directly" switches while Nightjar runs: a controller SDL shows is
/// played either through SDL or by Nightjar's own driver, never both and never neither.
#[test]
fn direct_steam_controller_reading_switches_without_a_restart() {
    use nightjar_policy::sc26_hid::{SC26_NEREID_PRODUCT_ID, VALVE_VENDOR_ID};

    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls serialized under `TEST_LOCK` on the test thread.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let steam_vpad = virtual_pad((VALVE_VENDOR_ID, 0x11ff));
        let system = virtual_pad((VALVE_VENDOR_ID, SC26_NEREID_PRODUCT_ID));
        let choose = |pads: &mut Gamepads, steam_controller_direct| {
            pads.configure(&crate::config::Settings {
                steam_controller_direct,
                ..Default::default()
            });
        };
        let open = |pads: &Gamepads| {
            let mut ids: Vec<u32> = pads.pads.iter().map(|p| p.id.0).collect();
            ids.sort_unstable();
            ids
        };
        let mut pads = Gamepads::default();
        choose(&mut pads, SteamControllerDirect::On);
        assert!(!pads.sc26_disabled);
        assert!(pads.pads.is_empty(), "a start opens nothing by itself");
        pads.added(system).unwrap();
        assert!(pads.pads.is_empty(), "Nightjar reads this one itself");

        // SDL announced both long ago and does not again.
        choose(&mut pads, SteamControllerDirect::Off);
        assert!(pads.sc26_disabled);
        assert_eq!(open(&pads), [steam_vpad.0, system.0]);
        choose(&mut pads, SteamControllerDirect::Off);
        assert_eq!(pads.pads.len(), 2, "nothing opens twice");

        // The virtual gamepad stays until the controller itself is linked.
        choose(&mut pads, SteamControllerDirect::On);
        assert!(!pads.sc26_disabled && pads.sc26_rescan);
        assert_eq!(open(&pads), [steam_vpad.0]);

        pads.close_all();
        SDL_ResetHint(SDL_HINT_JOYSTICK_HIDAPI_STEAM);
        SDL_DetachVirtualJoystick(steam_vpad);
        SDL_DetachVirtualJoystick(system);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

#[test]
fn motion_restore_respects_forced_xbox_ctype_override() {
    use crate::gamepad_types::{CTYPE_PS, CTYPE_UNKNOWN, CTYPE_XBOX};

    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls serialized under `TEST_LOCK` on the test thread.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let mut pads = Gamepads::default();
        let dualsense = virtual_pad(DUALSENSE);
        pads.added(dualsense).unwrap();
        let pad = &pads.pads[0];

        assert!(pad.exposes_motion_for(CTYPE_UNKNOWN));
        assert!(pad.exposes_motion_for(CTYPE_PS));
        assert!(!pad.exposes_motion_for(CTYPE_XBOX));

        pads.close_all();
        SDL_DetachVirtualJoystick(dualsense);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

#[test]
fn sdl_steam_hidapi_disabled_when_sc26_or_steam_input_owns_controller() {
    use super::super::should_disable_sdl_steam_hidapi_for;

    assert!(should_disable_sdl_steam_hidapi_for(
        true, false, false, None, None
    ));
    assert!(should_disable_sdl_steam_hidapi_for(
        false, true, false, None, None
    ));
    assert!(should_disable_sdl_steam_hidapi_for(
        false, false, true, None, None
    ));
    assert!(!should_disable_sdl_steam_hidapi_for(
        false, false, false, None, None
    ));
    assert!(!should_disable_sdl_steam_hidapi_for(
        true,
        true,
        true,
        Some("1"),
        None
    ));
    assert!(should_disable_sdl_steam_hidapi_for(
        true,
        false,
        false,
        Some(""),
        None
    ));
    assert!(!should_disable_sdl_steam_hidapi_for(
        false,
        true,
        true,
        None,
        Some("0"),
    ));
}

#[test]
fn steam_virtual_gamepad_guid_matches_even_when_usb_id_rewritten() {
    use super::super::is_steam_virtual_gamepad_guid_info;

    assert!(is_steam_virtual_gamepad_guid_info(0x28de, 0x11ff, 1, false));
    assert!(is_steam_virtual_gamepad_guid_info(0x28de, 0x11ff, 0, true));
    assert!(is_steam_virtual_gamepad_guid_info(0x045e, 0x028e, 0, true));
    assert!(!is_steam_virtual_gamepad_guid_info(
        0x045e, 0x028e, 0, false
    ));
    assert!(!is_steam_virtual_gamepad_guid_info(
        0x28de, 0x1302, 0, false
    ));
    assert!(!is_steam_virtual_gamepad_guid_info(
        0x28de, 0x1205, 0, false
    ));

    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls serialized under `TEST_LOCK` on the test thread.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let pad_id = virtual_pad(XBOX);
        let mut pads = Gamepads::default();
        pads.added(pad_id).unwrap();
        assert_eq!(pads.pads.len(), 1);
        // Simulate virtualgamepadinfo.txt replacing usb_id with physical SC26/Deck VID/PID while
        // the underlying pad was flagged via GUID as Steam Virtual Gamepad.
        pads.pads[0].usb_id = (0x28de, 0x1302);
        assert!(!pads.pads[0].is_steam_virtual());
        pads.pads[0].steam_virtual = true;
        assert!(pads.pads[0].is_steam_virtual());
        pads.close_all();
        SDL_DetachVirtualJoystick(pad_id);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

#[test]
fn steam_input_sc26_identity_reaches_automatic_without_inventing_native_controls() {
    use nightjar_core::input::packets::{capability, magic};
    use nightjar_policy::sc26_hid::{
        SC26_NEREID_PRODUCT_ID, SC26_PUCK_PRODUCT_ID, VALVE_VENDOR_ID,
    };
    use rubylight_protocol::controller_identity::ControllerIdentity;

    let arrival = |pads: &mut Gamepads, identity| {
        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 0x03,
            ..Default::default()
        });
        queue.set_controller_identity(identity);
        pads.announce_all(&mut queue);
        let mut out = Vec::new();
        queue.poll(std::time::Instant::now(), false, &mut out);
        let mut sent = None;
        for packet in out {
            let data = packet.data;
            if let Ok(id) = ControllerIdentity::decode(&data) {
                sent = Some((id.vendor, id.product));
            }
            if data[4..8] == magic::CONTROLLER_ARRIVAL.to_le_bytes() {
                assert_eq!(sent, identity.then_some(pads.pads[0].usb_id));
                let caps = u16::from_le_bytes(data[10..12].try_into().unwrap());
                let buttons = u32::from_le_bytes(data[12..16].try_into().unwrap());
                return (data[9], caps, buttons);
            }
        }
        panic!("no controller arrival");
    };

    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this thread, with the virtual pad detached before teardown.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        // Xbox layout through D-pad Right, without Share, paddles or touchpad click.
        let id = virtual_pad_with_buttons(XBOX, SDL_GAMEPAD_BUTTON_MISC1.0 as u16);
        let mut pads = Gamepads::default();
        pads.added(id).unwrap();
        let pad = &mut pads.pads[0];
        pad.steam_virtual = true;
        pad.name = "Steam Controller".into();
        let plain = arrival(&mut pads, true);
        assert_ne!(plain.0, CTYPE_STEAM, "a name alone cannot identify the pad");
        assert_eq!(plain.1, capability::ANALOG_TRIGGERS);
        assert_eq!(plain.2 & (button::PADDLE1 | button::TOUCHPAD), 0);

        // Steam's virtualgamepadinfo.txt can give SDL the real ID, but no extra inputs.
        for pid in [SC26_PUCK_PRODUCT_ID, SC26_NEREID_PRODUCT_ID] {
            pads.pads[0].usb_id = (VALVE_VENDOR_ID, pid);
            let launch = pads.launch_controllers(&Default::default(), &Default::default());
            assert_eq!(launch.split(':').nth(1), Some("1"), "no ID at launch");
            assert_eq!(arrival(&mut pads, false), plain);
            assert_eq!(arrival(&mut pads, true), (CTYPE_STEAM, plain.1, plain.2));
        }
        pads.pads[0].mapping.connect_as = CTYPE_XBOX;
        assert_eq!(arrival(&mut pads, true).0, CTYPE_XBOX);
        pads.forced_ctype = CTYPE_PS;
        assert_eq!(arrival(&mut pads, true).0, CTYPE_PS);
        pads.close_all();
        SDL_DetachVirtualJoystick(id);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

#[test]
fn unfocused_sdl_local_actions_and_clear_local_chords_prevent_stale_fire() {
    use nightjar_core::control::HostCapabilities;
    use nightjar_core::input::InputQueue;
    use std::time::{Duration, Instant};

    let mut pads = Gamepads::default();
    pads.configure(&crate::config::Settings {
        controllers: true,
        background_controllers: true,
        controller_mouse: true,
        guide_hold_ms: 500,
        gamepad_menu_combo: crate::config::GamepadMenuCombo::StartSelect,
        gamepad_quit_combo: crate::config::GamepadQuitCombo::StartSelectLbRb,
        ..Default::default()
    });
    pads.push_test_mouse_pad((0, 0), (0, 0));
    pads.pads[0].mouse.active = false;
    let pad_id = pads.pads[0].id;
    let mut queue = InputQueue::new(&HostCapabilities::default());

    let btn_event = |button: SDL_GamepadButton, down: bool| -> SDL_Event {
        let mut ev: SDL_Event = unsafe { std::mem::zeroed() };
        ev.gbutton = SDL_GamepadButtonEvent {
            r#type: if down {
                SDL_EVENT_GAMEPAD_BUTTON_DOWN
            } else {
                SDL_EVENT_GAMEPAD_BUTTON_UP
            },
            which: pad_id,
            button: button.0 as u8,
            down,
            ..Default::default()
        };
        ev
    };

    // Unfocused background forwarding: Start+Back menu chord must not fire or zero buttons.
    assert_eq!(
        pads.handle_with_local_actions(
            &btn_event(SDL_GAMEPAD_BUTTON_START, true),
            false,
            &mut queue
        ),
        None
    );
    assert_eq!(
        pads.handle_with_local_actions(
            &btn_event(SDL_GAMEPAD_BUTTON_BACK, true),
            false,
            &mut queue
        ),
        None
    );
    assert_ne!(
        pads.pads[0].raw_buttons, 0,
        "unfocused Start+Back must not wipe held gameplay buttons"
    );
    assert!(!pads.mouse_active());
    let _ = pads.handle_with_local_actions(
        &btn_event(SDL_GAMEPAD_BUTTON_START, false),
        false,
        &mut queue,
    );
    let _ = pads.handle_with_local_actions(
        &btn_event(SDL_GAMEPAD_BUTTON_BACK, false),
        false,
        &mut queue,
    );

    // Unfocused Guide press does not arm local Hold-Guide.
    assert_eq!(
        pads.handle_with_local_actions(
            &btn_event(SDL_GAMEPAD_BUTTON_GUIDE, true),
            false,
            &mut queue
        ),
        None
    );
    assert!(!pads.guide_waiting());
    let _ = pads.handle_with_local_actions(
        &btn_event(SDL_GAMEPAD_BUTTON_GUIDE, false),
        false,
        &mut queue,
    );

    // Focused Launch Curtain Guide hold cleared by focus loss (`clear_local_chords(true)`)
    // must not survive and trigger `guide_tick_mode` after refocus.
    assert!(pads.curtain_button_clean(pad_id));
    assert_eq!(
        pads.handle_curtain(&btn_event(SDL_GAMEPAD_BUTTON_GUIDE, true)),
        None
    );
    assert!(pads.guide_waiting());
    assert!(!pads.curtain_button_clean(pad_id));
    pads.clear_local_chords(true);
    assert!(!pads.guide_waiting());
    assert!(pads.curtain_button_clean(pad_id));
    assert!(!pads.guide_tick_mode(Instant::now() + Duration::from_secs(2), true, &mut queue,));
}

#[test]
fn unfocused_sc26_background_forwarding_skips_local_chords_and_clears_curtain_state() {
    use crate::steam_controller_2026::{
        HidBackend, HidDevice, HidDeviceInfo, Sc26Manager, sc26_joystick_id,
    };
    use nightjar_core::control::HostCapabilities;
    use nightjar_core::input::InputQueue;
    use nightjar_policy::sc26_hid::{INPUT_REPORT_ID, INPUT_REPORT_SIZE, sc26_btn};
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    #[derive(Default)]
    struct MockSt {
        reports: VecDeque<Vec<u8>>,
    }
    struct MockDev(Arc<Mutex<MockSt>>);
    impl HidDevice for MockDev {
        fn read_timeout(&mut self, buf: &mut [u8], _timeout_ms: i32) -> Result<usize, String> {
            let Some(pkt) = self.0.lock().unwrap().reports.pop_front() else {
                return Ok(0);
            };
            let n = pkt.len().min(buf.len());
            buf[..n].copy_from_slice(&pkt[..n]);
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
    struct MockBackend(Arc<Mutex<MockSt>>);
    impl HidBackend for MockBackend {
        fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
            vec![HidDeviceInfo {
                path: "/mock/sc26-focus".into(),
                vid: 0x28DE,
                pid: 0x1302,
                usage_page: 0xFF00,
                interface_number: 2,
                busid: None,
            }]
        }
        fn open(&self, _path: &str) -> Result<Box<dyn HidDevice>, String> {
            Ok(crate::steam_controller_2026::reporting_for_test(MockDev(
                Arc::clone(&self.0),
            )))
        }
    }

    let make_report = |seq: u8, buttons: u32| {
        let mut pkt = vec![0u8; INPUT_REPORT_SIZE];
        pkt[0] = INPUT_REPORT_ID;
        pkt[1] = seq;
        pkt[2..6].copy_from_slice(&buttons.to_le_bytes());
        pkt
    };
    let drain_buttons = |q: &mut InputQueue| -> Vec<u32> {
        let mut out = Vec::new();
        q.poll(Instant::now(), false, &mut out);
        out.into_iter()
            .filter(|p| {
                p.data.len() >= 34
                    && u32::from_le_bytes(p.data[4..8].try_into().unwrap())
                        == nightjar_core::input::packets::magic::MULTI_CONTROLLER
            })
            .map(|p| {
                let lo = u32::from(u16::from_le_bytes(p.data[16..18].try_into().unwrap()));
                let hi = u32::from(u16::from_le_bytes(p.data[30..32].try_into().unwrap())) << 16;
                lo | hi
            })
            .collect()
    };

    let st = Arc::new(Mutex::new(MockSt::default()));
    let mut pads = Gamepads {
        sc26: Sc26Manager::with_backend(Arc::new(MockBackend(Arc::clone(&st)))),
        ..Default::default()
    };
    pads.configure(&crate::config::Settings {
        controllers: true,
        background_controllers: true,
        guide_hold_ms: 500,
        gamepad_menu_combo: crate::config::GamepadMenuCombo::StartSelect,
        gamepad_quit_combo: crate::config::GamepadQuitCombo::StartSelectLbRb,
        ..Default::default()
    });
    let mut queue = InputQueue::new(&HostCapabilities {
        app_version: [7, 1, 431, -1],
        feature_flags: 0x03,
        ..Default::default()
    });
    pads.prepare_sc26_announce();
    pads.announce_all(&mut queue);
    let _ = drain_buttons(&mut queue);

    // 1. Unfocused live forwarding (send_live=true, local_actions=false) suppresses Start+Back and
    // Hold-Guide while keeping `prev_live_buttons` synchronized across refocus.
    st.lock()
        .unwrap()
        .reports
        .push_back(make_report(1, sc26_btn::MENU | sc26_btn::VIEW));
    assert_eq!(
        pads.poll_sc26_with_local_actions(Some(&mut queue), true, false),
        None
    );
    assert!(!pads.guide_waiting());
    // Refocus while Start+Back are still held does NOT trigger a phantom edge chord.
    st.lock()
        .unwrap()
        .reports
        .push_back(make_report(2, sc26_btn::MENU | sc26_btn::VIEW));
    assert_eq!(
        pads.poll_sc26_with_local_actions(Some(&mut queue), true, true),
        None
    );
    st.lock().unwrap().reports.push_back(make_report(3, 0));
    assert_eq!(
        pads.poll_sc26_with_local_actions(Some(&mut queue), true, true),
        None
    );
    let _ = drain_buttons(&mut queue);

    // 2. Short Guide tap started while focused keeps its synthetic SPECIAL press alive across
    // subsequent unfocused neutral reports until `guide_tick_mode` completes the 50 ms hold.
    st.lock()
        .unwrap()
        .reports
        .push_back(make_report(4, sc26_btn::STEAM));
    assert_eq!(
        pads.poll_sc26_with_local_actions(Some(&mut queue), true, true),
        None
    );
    st.lock().unwrap().reports.push_back(make_report(5, 0));
    assert_eq!(
        pads.poll_sc26_with_local_actions(Some(&mut queue), true, true),
        None
    );
    assert!(pads.guide_waiting());
    let _ = drain_buttons(&mut queue);
    pads.clear_local_chords(false);
    st.lock().unwrap().reports.push_back(make_report(6, 0));
    assert_eq!(
        pads.poll_sc26_with_local_actions(Some(&mut queue), true, false),
        None
    );
    let unfocused_tap_buttons = drain_buttons(&mut queue);
    assert!(
        unfocused_tap_buttons
            .iter()
            .any(|&b| b & nightjar_core::input::packets::button::SPECIAL != 0),
        "in-flight Guide::Tapped must stay held across unfocused HID reports: {unfocused_tap_buttons:?}"
    );
    assert!(!pads.guide_tick_mode(
        Instant::now() + Duration::from_millis(100),
        false,
        &mut queue,
    ));
    let _ = drain_buttons(&mut queue);

    // 3. `back_as_guide` preserves Back -> SPECIAL remapping while unfocused.
    pads.configure(&crate::config::Settings {
        controllers: true,
        background_controllers: true,
        back_as_guide: true,
        guide_hold_ms: 500,
        ..Default::default()
    });
    st.lock()
        .unwrap()
        .reports
        .push_back(make_report(7, sc26_btn::MENU));
    assert_eq!(
        pads.poll_sc26_with_local_actions(Some(&mut queue), true, false),
        None
    );
    let back_as_guide_buttons = drain_buttons(&mut queue);
    assert!(
        back_as_guide_buttons.iter().any(|&b| {
            b & nightjar_core::input::packets::button::SPECIAL != 0
                && b & nightjar_core::input::packets::button::BACK == 0
        }),
        "unfocused back_as_guide must send SPECIAL instead of BACK: {back_as_guide_buttons:?}"
    );
    st.lock().unwrap().reports.push_back(make_report(8, 0));
    assert_eq!(
        pads.poll_sc26_with_local_actions(Some(&mut queue), true, false),
        None
    );
    let _ = drain_buttons(&mut queue);

    // 4. `back_opens_menu`: holding Back unfocused and releasing after refocus must NOT leave
    // Back stuck in `raw_buttons` or break a subsequent focused Hold-Guide.
    pads.configure(&crate::config::Settings {
        controllers: true,
        background_controllers: true,
        back_opens_menu: true,
        guide_hold_ms: 500,
        ..Default::default()
    });
    st.lock()
        .unwrap()
        .reports
        .push_back(make_report(9, sc26_btn::MENU));
    assert_eq!(
        pads.poll_sc26_with_local_actions(Some(&mut queue), true, false),
        None
    );
    st.lock().unwrap().reports.push_back(make_report(10, 0));
    assert_eq!(
        pads.poll_sc26_with_local_actions(Some(&mut queue), true, true),
        None
    );
    st.lock()
        .unwrap()
        .reports
        .push_back(make_report(11, sc26_btn::STEAM));
    assert_eq!(
        pads.poll_sc26_with_local_actions(Some(&mut queue), true, true),
        None
    );
    assert!(
        pads.guide_waiting(),
        "stale Back from unfocused hold must not force Guide into Guide::Passed"
    );
    pads.clear_local_chords(true);
    st.lock().unwrap().reports.push_back(make_report(12, 0));
    assert_eq!(
        pads.poll_sc26_with_local_actions(Some(&mut queue), true, true),
        None
    );

    // 5. Focused Launch Curtain Guide hold on SC26 cleared by `clear_local_chords(true)`.
    let sc26_id = sc26_joystick_id(0);
    let mut guide_down: SDL_Event = unsafe { std::mem::zeroed() };
    guide_down.gbutton = SDL_GamepadButtonEvent {
        r#type: SDL_EVENT_GAMEPAD_BUTTON_DOWN,
        which: sc26_id,
        button: SDL_GAMEPAD_BUTTON_GUIDE.0 as u8,
        down: true,
        ..Default::default()
    };
    assert_eq!(pads.handle_curtain(&guide_down), None);
    assert!(pads.guide_waiting());
    pads.clear_local_chords(true);
    assert!(!pads.guide_waiting());
    assert!(pads.curtain_button_clean(sc26_id));
    assert!(!pads.guide_tick_mode(Instant::now() + Duration::from_secs(2), true, &mut queue,));
}

/// Forwarded over USB in the middle of a game and given back, a controller still has that game's
/// remaps; given back after the stream, the main ones.
#[test]
fn a_controller_back_from_forwarding_has_the_remaps_of_the_stream_that_runs() {
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let registry = Registry::new();
        let mut pads = Gamepads {
            arbitration: registry.clone(),
            ..Default::default()
        };
        let pad = virtual_pad(XBOX);
        pads.added(pad).unwrap();
        let key = pads.pads[0].key.clone();
        let mut main = Mapping::default();
        main.buttons[16] = Some(button::B);
        pads.apply_pad_mapping(&key, &main);
        pads.set_layers(paddle_as_x(&key));
        for (ends, to) in [(false, button::X), (true, button::B)] {
            let claim = registry.claim(registry.owner(), forwarded(XBOX));
            pads.arbitrate(None, false);
            assert!(pads.pads.is_empty(), "forwarded");
            if ends {
                pads.set_layers(Default::default());
            }
            claim.release();
            pads.arbitrate(None, false);
            assert_eq!(open_ids(&pads), [pad.0]);
            assert_eq!(pads.pads[0].mapping.buttons[16], Some(to), "ends: {ends}");
        }
        pads.close_all();
        SDL_DetachVirtualJoystick(pad);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

/// Windows closes every controller and SDL's gamepads while one is handed to USB forwarding. The
/// others come back as new ones, with the game's remaps.
#[cfg(windows)]
#[test]
fn windows_bystanders_keep_the_games_remaps_while_another_controller_is_forwarded() {
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls serialized under `TEST_LOCK` on the test thread. The joystick subsystem
    // stays up throughout, or the virtual controller would go with it.
    unsafe {
        assert!(
            SDL_Init(SDL_INIT_JOYSTICK | SDL_INIT_GAMEPAD | SDL_INIT_EVENTS),
            "{}",
            crate::sdl::error()
        );
        let registry = Registry::new();
        let mut pads = Gamepads {
            arbitration: registry.clone(),
            ..Default::default()
        };
        let pad = virtual_pad(XBOX);
        pads.added(pad).unwrap();
        let key = pads.pads[0].key.clone();
        let mut main = Mapping::default();
        main.buttons[16] = Some(button::B);
        pads.apply_pad_mapping(&key, &main);
        pads.set_layers(paddle_as_x(&key));
        let claim =
            registry.claim_opening(registry.owner(), Forwarded::new(0x28de, 0x1304, "1-2.2"));
        assert!(pads.arbitrate(None, false).is_empty());
        assert!(pads.pads.is_empty(), "closed while the other one is opened");
        claim.finish_opening();
        assert!(pads.arbitrate(None, false).is_empty());
        let back = pads.pads.iter().find(|p| p.key == key).expect("reopened");
        assert_eq!(back.mapping.buttons[16], Some(button::X));

        claim.release();
        pads.arbitrate(None, false);
        pads.close_all();
        SDL_DetachVirtualJoystick(pad);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
        SDL_QuitSubSystem(SDL_INIT_JOYSTICK);
    }
}

#[test]
fn partition_resumed_split_pads_restores_each_controller_to_its_owning_side() {
    // Two identical DualSense controllers (same VID:PID, different `seen` generations),
    // one owned by primary and one by the other split-screen side, plus a newly attached pad.
    let primary_suspended = [(0x054c, 0x0ce6, 1), (0x045e, 0x0b12, 3)];
    let other_suspended = [(0x054c, 0x0ce6, 2)];
    let resumed = [
        (0x054c, 0x0ce6, 2), // other's DualSense
        (0x054c, 0x0ce6, 1), // primary's DualSense
        (0x28de, 0x1305, 9), // brand-new controller attached during USB open
        (0x045e, 0x0b12, 3), // primary's Xbox controller
    ];
    assert_eq!(
        super::partition_resumed_split_pads(&resumed, &primary_suspended, &other_suspended),
        vec![true, false, false, false]
    );

    // Fallback by (vid, pid) when a controller gets a fresh generation on reconnect.
    let fallback_resumed = [(0x054c, 0x0ce6, 99), (0x045e, 0x0b12, 100)];
    assert_eq!(
        super::partition_resumed_split_pads(
            &fallback_resumed,
            &[(0x045e, 0x0b12, 3)],
            &[(0x054c, 0x0ce6, 2)],
        ),
        vec![true, false]
    );
}
