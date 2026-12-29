//! Apple GameController and direct HID handoff on macOS.
use super::*;
use nightjar_core::control::HostCapabilities;

fn mock_sc26_manager(
    devices: &std::sync::Arc<std::sync::Mutex<Vec<crate::steam_controller_2026::HidDeviceInfo>>>,
) -> crate::steam_controller_2026::Sc26Manager {
    use crate::steam_controller_2026::{HidBackend, HidDevice, HidDeviceInfo, Sc26Manager};
    use std::sync::{Arc, Mutex};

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
        fn open(&self, _path: &str) -> Result<Box<dyn HidDevice>, String> {
            Ok(crate::steam_controller_2026::reporting_for_test(MockDev))
        }
    }

    Sc26Manager::with_backend(Arc::new(MockBackend(Arc::clone(devices))))
}

#[test]
fn macos_puck_match_requires_the_apple_driver_and_exact_identity() {
    use super::is_apple_puck;
    let name = "Steam Controller Puck";
    assert!(is_apple_puck(name, 0x05ac, 4, b'm'));
    assert!(!is_apple_puck(name, 0x05ac, 4, b'v'));
    assert!(!is_apple_puck(name, 0x28de, 0x1304, b'm'));
    assert!(!is_apple_puck("Other pad", 0x05ac, 4, b'm'));
}

#[test]
fn macos_puck_has_one_player_per_link_in_either_arrival_order() {
    use crate::steam_controller_2026::HidDeviceInfo;
    use nightjar_policy::sc26_hid::{HID_VENDOR_USAGE_PAGE, SC26_PUCK_PRODUCT_ID, VALVE_VENDOR_ID};
    use std::sync::{Arc, Mutex};

    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL runs under the test lock and both virtual pads are detached before teardown.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let apple = (0x05ac, 0x0004);
        let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
        desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
        desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
        desc.vendor_id = apple.0;
        desc.product_id = apple.1;
        desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
        desc.button_mask = (1u32 << desc.nbuttons) - 1;
        desc.name = c"Steam Controller Puck".as_ptr();
        let alias = SDL_AttachVirtualJoystick(&desc);
        assert_ne!(alias.0, 0, "{}", crate::sdl::error());
        desc.name = c"Other Apple controller".as_ptr();
        let other = SDL_AttachVirtualJoystick(&desc);
        assert_ne!(other.0, 0, "{}", crate::sdl::error());
        let linked = |interface_number| HidDeviceInfo {
            path: format!("linked/{interface_number}"),
            vid: VALVE_VENDOR_ID,
            pid: SC26_PUCK_PRODUCT_ID,
            usage_page: HID_VENDOR_USAGE_PAGE,
            interface_number,
            busid: Some("one-puck".into()),
        };
        for (apple_first, launch, links) in [
            (true, true, 1),
            (true, false, 1),
            (false, true, 1),
            (true, true, 2),
        ] {
            let devices = Arc::new(Mutex::new(Vec::new()));
            let mut pads = Gamepads {
                sc26: mock_sc26_manager(&devices),
                ..Default::default()
            };
            if apple_first {
                pads.added(alias).unwrap();
                pads.prepare_sc26_announce();
                assert_eq!(
                    pads.connected_names(),
                    ["Steam Controller Puck"],
                    "no HID access"
                );
            }
            let mut queue = InputQueue::new(&HostCapabilities {
                app_version: [7, 1, 431, -1],
                feature_flags: 0x03,
                ..Default::default()
            });
            let drain = |q: &mut InputQueue| {
                let mut out = Vec::new();
                q.poll(std::time::Instant::now(), false, &mut out);
                out.into_iter().map(|p| p.data).collect::<Vec<_>>()
            };
            if !launch {
                pads.announce_all(&mut queue);
                let _ = drain(&mut queue);
            }
            devices.lock().unwrap().extend((2..2 + links).map(linked));
            if launch {
                pads.prepare_sc26_announce();
            } else {
                use nightjar_core::input::packets::magic;
                pads.sc26_rescan = true;
                pads.poll_sc26(Some(&mut queue), true);
                let packets = drain(&mut queue);
                let kind = |p: &[u8]| u32::from_le_bytes(p[4..8].try_into().unwrap());
                let removed = packets
                    .iter()
                    .position(|p| kind(p) == magic::MULTI_CONTROLLER && p[10..14] == [0; 4])
                    .expect("release Apple slot");
                let arrived = packets
                    .iter()
                    .position(|p| kind(p) == magic::CONTROLLER_ARRIVAL && p[8] == 0)
                    .expect("direct player one");
                assert!(removed < arrived);
                assert!(
                    pads.take_sc26_events().iter().any(
                        |e| e.r#type == SDL_EVENT_GAMEPAD_REMOVED.0 && e.gdevice.which == alias
                    )
                );
            }
            pads.added(alias).unwrap();
            let mut guide: SDL_Event = std::mem::zeroed();
            guide.gbutton = SDL_GamepadButtonEvent {
                r#type: SDL_EVENT_GAMEPAD_BUTTON_DOWN,
                which: alias,
                button: SDL_GAMEPAD_BUTTON_GUIDE.0 as u8,
                down: true,
                ..Default::default()
            };
            assert!(pads.suppresses_puck_event(&guide));
            guide.gbutton.which = other;
            assert!(!pads.suppresses_puck_event(&guide));
            assert_eq!(
                pads.connected_names(),
                vec!["Steam Controller (Wireless Puck)"; links as usize]
            );
            assert_eq!(pads.active_mask(), (1 << links) - 1);
            assert_eq!(
                pads.launch_mask(&crate::config::Settings::default()),
                (1 << links) - 1
            );
            pads.added(other).unwrap();
            assert_eq!(
                pads.pads.iter().map(|p| p.id.0).collect::<Vec<_>>(),
                [other.0]
            );
            if !launch {
                devices.lock().unwrap().clear();
                pads.sc26_rescan = true;
                pads.poll_sc26(None, false);
                pads.apple_puck.gone_since = Some(std::time::Instant::now() - super::RETURN_AFTER);
                pads.poll_sc26(None, false);
                assert!(pads.pads.iter().any(|p| p.id == alias));
                assert!(!pads.is_suppressed_puck(alias));
            }
            pads.close_all();
        }
        SDL_DetachVirtualJoystick(other);
        SDL_DetachVirtualJoystick(alias);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

#[test]
fn only_the_direct_reader_releases_the_puck_on_split_screen() {
    let mut owner = Gamepads::default();
    let settings = crate::config::Settings::default();
    owner.apple_puck.direct.store(true, Ordering::Relaxed);
    let mut other = owner.for_second_side(&settings);
    assert!(other.direct_puck_linked());
    other.close_all();
    assert!(
        other.direct_puck_linked(),
        "closing the second side must leave the reader alone"
    );

    owner.configure(&crate::config::Settings {
        controllers: false,
        ..settings
    });
    assert!(
        !other.direct_puck_linked(),
        "the second side may use the fallback"
    );
    owner.apple_puck.direct.store(true, Ordering::Relaxed);
    owner.close_all();
    assert!(!other.direct_puck_linked());
}
