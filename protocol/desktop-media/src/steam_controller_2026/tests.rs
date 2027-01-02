//! Unit and worker-thread integration tests for the physical Steam Controller (2026) driver.

use super::*;
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nightjar_core::control::negotiation::{HostCapabilities, feature};
use nightjar_core::input::InputQueue;
use nightjar_core::input::packets::{magic, motion_type};
use nightjar_policy::sc26_hid::{
    ATTR_BOARD_REVISION, ATTR_BOOTLOADER_BUILD_TIME, ATTR_FIRMWARE_BUILD_TIME, BATTERY_REPORT_ID,
    BATTERY_REPORT_SIZE, CHARGE_CHARGING, CMD_GET_ATTRIBUTES_VALUES, CMD_GET_DEVICE_INFO,
    CMD_GET_STRING_ATTRIBUTE, FEATURE_REPORT_SIZE, FEATURES_REPORT_ID, HID_VENDOR_USAGE_PAGE,
    INPUT_REPORT_ID, INPUT_REPORT_SIZE, SC26_NEREID_PRODUCT_ID, SC26_PUCK_PRODUCT_ID,
    SC26_USB_PRODUCT_ID, SETTING_IMU_MODE, SETTING_LIZARD_MODE, STRING_ATTR_BOARD_SERIAL,
    VALVE_VENDOR_ID, sc26_btn,
};
use rubylight_protocol::controller_identity::ControllerIdentity;
use rubylight_protocol::steam_controller::{
    LEFT_GRIP_TOUCH_FLAG, LI_CCAP_STEAM_ATTRIBUTES, LI_CTYPE_STEAM, LI_SCATTR_TRANSPORT_PUCK,
    LI_SCATTR_TRANSPORT_USB, STEAM_SETTINGS_SET_VALUES, SteamAttributes, SteamHaptic,
    SteamSettings,
};

use crate::gamepad_types::MAX_PADS;
use crate::usb_arbitration::{self, Registry};

use super::hid::{
    OpenFailureOutcome, OpenFailureTracker, collect_sc26_candidate,
    is_linux_hidraw_permission_error, is_sc26_hid_ids_for_os,
};

#[derive(Default)]
struct MockState {
    devices: Vec<HidDeviceInfo>,
    open_count: usize,
    close_count: usize,
    in_reports: VecDeque<Vec<u8>>,
    written_outputs: Vec<Vec<u8>>,
    written_at: Vec<Instant>,
    sent_features: Vec<Vec<u8>>,
    next_feature_reply: Option<[u8; FEATURE_REPORT_SIZE]>,
    fw_build_time: u32,
    unit_serial: &'static str,
    /// The controllers send nothing by themselves: asleep, or gone without a word.
    silent: bool,
    /// State to send on each blocking read when no queued report is waiting.
    streaming_report: Option<Vec<u8>>,
}

/// The state report of a controller nobody touches. Its firmware sends one every 4 ms, and the
/// first is what says that a controller is there.
fn idle_state_report() -> Vec<u8> {
    let mut report = vec![0u8; INPUT_REPORT_SIZE];
    report[0] = INPUT_REPORT_ID;
    report
}

struct MockHidDevice {
    state: Arc<Mutex<MockState>>,
}

impl HidDevice for MockHidDevice {
    fn read_timeout(&mut self, buf: &mut [u8], timeout_ms: i32) -> Result<usize, String> {
        let mut st = self.state.lock().unwrap();
        let pkt = if let Some(pkt) = st.in_reports.pop_front() {
            pkt
        } else if timeout_ms > 0
            && let Some(pkt) = st.streaming_report.clone()
        {
            // Only the first read can wait for a future report. Sleeping on each
            // zero-timeout drain can stall rumble for a whole batch of timer ticks.
            drop(st);
            std::thread::sleep(Duration::from_millis(1));
            pkt
        } else {
            return Ok(0);
        };
        let len = pkt.len().min(buf.len());
        buf[..len].copy_from_slice(&pkt[..len]);
        Ok(len)
    }

    fn write_output(&mut self, report: &[u8]) -> Result<usize, String> {
        let mut st = self.state.lock().unwrap();
        st.written_outputs.push(report.to_vec());
        st.written_at.push(Instant::now());
        Ok(report.len())
    }

    fn send_feature_report(&mut self, report: &[u8]) -> Result<usize, String> {
        let mut st = self.state.lock().unwrap();
        st.sent_features.push(report.to_vec());
        if report.len() >= 3 && report[0] == FEATURES_REPORT_ID {
            let mut reply = [0u8; FEATURE_REPORT_SIZE];
            reply[0] = FEATURES_REPORT_ID;
            reply[1] = report[1];
            match report[1] {
                CMD_GET_ATTRIBUTES_VALUES => {
                    reply[2] = 15;
                    reply[3] = ATTR_FIRMWARE_BUILD_TIME;
                    reply[4..8].copy_from_slice(&st.fw_build_time.to_le_bytes());
                    reply[8] = ATTR_BOOTLOADER_BUILD_TIME;
                    reply[9..13].copy_from_slice(&0x68D2_F92Eu32.to_le_bytes());
                    reply[13] = ATTR_BOARD_REVISION;
                    reply[14..18].copy_from_slice(&74u32.to_le_bytes());
                    st.next_feature_reply = Some(reply);
                }
                CMD_GET_DEVICE_INFO => {
                    reply[2] = 41;
                    reply[3] = 0;
                    reply[12..24].copy_from_slice(b"26e1f7ef1955");
                    let serial = st.unit_serial.as_bytes();
                    reply[28..28 + serial.len()].copy_from_slice(serial);
                    st.next_feature_reply = Some(reply);
                }
                CMD_GET_STRING_ATTRIBUTE => {
                    let tag = report[3];
                    reply[2] = 20;
                    reply[3] = tag;
                    let text = if tag == STRING_ATTR_BOARD_SERIAL {
                        b"BOARD01".as_slice()
                    } else {
                        st.unit_serial.as_bytes()
                    };
                    reply[4..4 + text.len()].copy_from_slice(text);
                    st.next_feature_reply = Some(reply);
                }
                _ => {}
            }
        }
        Ok(report.len())
    }

    fn get_feature_report(&mut self, buf: &mut [u8]) -> Result<usize, String> {
        let mut st = self.state.lock().unwrap();
        let Some(reply) = st.next_feature_reply.take() else {
            return Ok(0);
        };
        let len = reply.len().min(buf.len());
        buf[..len].copy_from_slice(&reply[..len]);
        Ok(len)
    }
}

impl Drop for MockHidDevice {
    fn drop(&mut self) {
        self.state.lock().unwrap().close_count += 1;
    }
}

struct MockBackend(Arc<Mutex<MockState>>);

impl HidBackend for MockBackend {
    fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
        self.0
            .lock()
            .unwrap()
            .devices
            .iter()
            .filter(|d| is_sc26_hid_interface(d))
            .cloned()
            .collect()
    }

    fn open(&self, path: &str) -> Result<Box<dyn HidDevice>, String> {
        let mut st = self.0.lock().unwrap();
        st.open_count += 1;
        // A controller on its own handle is sending state reports when the handle opens, unless
        // the test says it is silent. A puck's handle has none until a controller links.
        let own_handle = st
            .devices
            .iter()
            .any(|d| d.path == path && !nightjar_policy::sc26_hid::is_sc26_puck(d.vid, d.pid));
        let device = MockHidDevice {
            state: Arc::clone(&self.0),
        };
        // A stream supplies its own first report in the format of its transport.
        if own_handle && !st.silent && st.streaming_report.is_none() {
            return Ok(reporting_for_test(device));
        }
        Ok(Box::new(device))
    }
}

fn sunshine_queue() -> InputQueue {
    let caps = HostCapabilities {
        app_version: [7, 1, 431, -1],
        feature_flags: feature::CONTROLLER_TOUCH_EVENTS,
        ..Default::default()
    };
    let mut q = InputQueue::new(&caps);
    q.set_controller_identity(true);
    let _ = drain(&mut q);
    q
}

fn drain(q: &mut InputQueue) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    q.poll(Instant::now(), false, &mut out);
    out.into_iter().map(|p| p.data).collect()
}

fn pkt_magic(pkt: &[u8]) -> u32 {
    u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]])
}

fn sc26_info(pid: u16, busid: &str) -> HidDeviceInfo {
    HidDeviceInfo {
        path: format!("/dev/hidraw-{pid:04x}"),
        vid: VALVE_VENDOR_ID,
        pid,
        usage_page: HID_VENDOR_USAGE_PAGE,
        interface_number: 2,
        busid: Some(busid.to_owned()),
    }
}

#[test]
fn connects_sends_attributes_before_arrival_and_resends_on_reconnect() {
    let state = Arc::new(Mutex::new(MockState {
        devices: vec![
            // Lizard mouse interface must be ignored.
            HidDeviceInfo {
                path: "/dev/hidraw-mouse".into(),
                vid: VALVE_VENDOR_ID,
                pid: SC26_USB_PRODUCT_ID,
                usage_page: 0x0001,
                interface_number: 0,
                busid: Some("1-2".into()),
            },
            sc26_info(SC26_USB_PRODUCT_ID, "1-2"),
        ],
        fw_build_time: 0x6A4D_85E3,
        unit_serial: "FXA001",
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state.clone())));
    let mut q = sunshine_queue();

    assert!(mgr.scan(&registry, &[], false, 16, true).is_empty());
    assert_eq!(mgr.count(), 1);
    assert_eq!(
        mgr.controllers[0].arrival_line(),
        format!(
            "controller {}: {:?} 28de:1302, type steam, read by Nightjar's own driver",
            sc26_joystick_id(0).0,
            nightjar_policy::sc26_hid::product_name(SC26_USB_PRODUCT_ID)
        )
    );
    let probes_after_scan = state.lock().unwrap().sent_features.len();
    mgr.probe_needed();
    mgr.announce_all(mgr.active_mask(), true, &mut q);
    assert_eq!(
        state.lock().unwrap().sent_features.len(),
        probes_after_scan,
        "initial announce must not duplicate init_and_probe"
    );

    let pkts = drain(&mut q);
    let id = ControllerIdentity::decode(&pkts[0]).expect("controller identity first");
    assert_eq!(
        (id.vendor, id.product),
        (VALVE_VENDOR_ID, SC26_USB_PRODUCT_ID)
    );
    let attrs = SteamAttributes::decode(&pkts[1]).expect("0x5500_0008 before arrival");
    assert_eq!(attrs.controller, 0);
    assert_eq!(attrs.transport, LI_SCATTR_TRANSPORT_USB);
    assert_eq!(attrs.firmware_build_time, 0x6A4D_85E3);
    assert_eq!(&attrs.unit_serial[..6], b"FXA001");
    assert_eq!(pkt_magic(&pkts[2]), magic::CONTROLLER_ARRIVAL);
    assert_eq!(pkts[2][8], 0);
    assert_eq!(pkts[2][9], LI_CTYPE_STEAM);
    let caps = u16::from_le_bytes([pkts[2][10], pkts[2][11]]);
    assert_ne!(caps & LI_CCAP_STEAM_ATTRIBUTES, 0);

    // Simulate reconnect: reset marks needs_probe, probe_needed re-queries outside InputQueue lock,
    // and announce_all re-sends updated 0x5500_0008 before arrival.
    mgr.reset();
    state.lock().unwrap().fw_build_time = 0x6B00_0001;
    mgr.probe_needed();
    mgr.announce_all(mgr.active_mask(), true, &mut q);
    let reconnected = drain(&mut q);
    let attrs2 = SteamAttributes::decode(&reconnected[1]).expect("reconnect attributes");
    assert_eq!(attrs2.firmware_build_time, 0x6B00_0001);
    assert_eq!(pkt_magic(&reconnected[2]), magic::CONTROLLER_ARRIVAL);
    assert_eq!(reconnected[2][9], LI_CTYPE_STEAM);
}

#[test]
fn streams_input_dual_trackpad_battery_motion_and_forwards_0x5504_0x5505() {
    check_receiver_stream(SC26_PUCK_PRODUCT_ID, INPUT_REPORT_SIZE);
}

#[test]
fn nereid_streams_compact_state_and_forwards_haptics_and_settings() {
    check_receiver_stream(
        SC26_NEREID_PRODUCT_ID,
        nightjar_policy::sc26_hid::INPUT_REPORT_WIRELESS_SIZE,
    );
}

fn check_receiver_stream(pid: u16, report_size: usize) {
    use nightjar_policy::sc26_hid::{WIRELESS_EVENT_CONNECT, WIRELESS_EVENT_REPORT_ID};

    let state = Arc::new(Mutex::new(MockState {
        devices: vec![sc26_info(pid, "1-3")],
        in_reports: VecDeque::from([vec![WIRELESS_EVENT_REPORT_ID, WIRELESS_EVENT_CONNECT]]),
        fw_build_time: 0x6A4D_85E3,
        unit_serial: "PUCK99",
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state.clone())));
    let mut q = sunshine_queue();

    mgr.scan(&registry, &[], false, 16, true);
    assert_eq!(mgr.count(), 1);
    mgr.announce_all(mgr.active_mask(), true, &mut q);
    let init_pkts = drain(&mut q);
    let id = ControllerIdentity::decode(&init_pkts[0]).expect("receiver identity");
    assert_eq!((id.vendor, id.product), (VALVE_VENDOR_ID, pid));
    assert!(id.is_steam_controller_2026());
    let attrs = SteamAttributes::decode(&init_pkts[1]).expect("puck attributes");
    assert_eq!(attrs.transport, LI_SCATTR_TRANSPORT_PUCK);

    // Enable gyro + accel motion (host 0x5501 at 250 Hz).
    mgr.set_motion(0, motion_type::ACCEL, 250, true);
    mgr.set_motion(0, motion_type::GYRO, 250, true);
    assert!(state.lock().unwrap().sent_features.iter().any(|f| {
        f.len() >= 6
            && f[0] == FEATURES_REPORT_ID
            && f[1] == 0x87
            && f[3] == SETTING_IMU_MODE
            && f[4] == 0x18
    }));

    // Push an input report (left grip touch 0x40_0000 + both trackpads + gyro) and battery report.
    let mut input = vec![0u8; report_size];
    input[0] = INPUT_REPORT_ID;
    let bits = sc26_btn::A
        | sc26_btn::L4
        | sc26_btn::LEFT_GRIP_TOUCH
        | sc26_btn::LEFT_PAD_TOUCH
        | sc26_btn::RIGHT_PAD_TOUCH;
    input[2..6].copy_from_slice(&bits.to_le_bytes());
    input[22..24].copy_from_slice(&20000u16.to_le_bytes());
    input[28..30].copy_from_slice(&25000u16.to_le_bytes());
    input[40..42].copy_from_slice(&16384i16.to_le_bytes());

    let mut battery = vec![0u8; BATTERY_REPORT_SIZE];
    battery[0] = BATTERY_REPORT_ID;
    battery[1] = CHARGE_CHARGING;
    battery[2] = 88;
    {
        let mut st = state.lock().unwrap();
        st.in_reports.push_back(input);
        st.in_reports.push_back(battery);
    }

    assert!(
        mgr.poll_all(Some(&mut q), mgr.active_mask(), true)
            .is_empty()
    );
    let pkts = drain(&mut q);
    assert!(pkts.iter().any(|p| {
        if pkt_magic(p) != magic::MULTI_CONTROLLER || p.len() < 34 {
            return false;
        }
        let lo = u16::from_le_bytes([p[16], p[17]]) as u32;
        let hi = u16::from_le_bytes([p[30], p[31]]) as u32;
        let expected = LEFT_GRIP_TOUCH_FLAG | nightjar_policy::gamepad_constants::button::PADDLE2;
        ((hi << 16) | lo) & expected == expected
    }));
    assert!(
        pkts.iter()
            .any(|p| pkt_magic(p) == magic::CONTROLLER_TOUCH && p[9] == 1 && p[11] == 0)
    );
    assert!(
        pkts.iter()
            .any(|p| pkt_magic(p) == magic::CONTROLLER_TOUCH && p[9] == 1 && p[11] == 1)
    );
    assert!(
        pkts.iter()
            .any(|p| pkt_magic(p) == magic::CONTROLLER_MOTION && p[9] == motion_type::GYRO)
    );
    assert!(
        pkts.iter()
            .any(|p| pkt_magic(p) == magic::CONTROLLER_BATTERY && p[9] == 3 && p[10] == 88)
    );

    // The Control Center opens: its reports stop, so the last turn ends with a zero.
    mgr.release(mgr.active_mask(), 0, &mut q);
    assert!(drain(&mut q).iter().any(|p| {
        pkt_magic(p) == magic::CONTROLLER_MOTION
            && p[9] == motion_type::GYRO
            && p[12..24].iter().all(|byte| *byte == 0)
    }));

    // Forward 0x5504 haptic and 0x5505 settings back to hardware.
    let haptic = SteamHaptic::new(0, &[0x82, 0, 2, 0xFA]).unwrap();
    assert!(mgr.handle_haptic(&haptic));
    let settings = SteamSettings::new(0, STEAM_SETTINGS_SET_VALUES, &[[45, 0x34, 0x12]]).unwrap();
    assert!(mgr.handle_settings(&settings));

    let st = state.lock().unwrap();
    assert_eq!(
        st.written_outputs.last().map(Vec::as_slice),
        Some([0x82, 0, 2, 0xFA].as_slice())
    );
    assert!(
        st.sent_features.last().is_some_and(|f| f[0] == 0x01
            && f[1] == 0x87
            && f[2] == 3
            && f[3..6] == [45, 0x34, 0x12])
    );
}

/// The settings triples of a `0x87` feature report.
fn written_settings(feature: &[u8]) -> &[[u8; 3]] {
    if feature.len() < 3 || feature[1] != STEAM_SETTINGS_SET_VALUES {
        return &[];
    }
    feature[3..3 + usize::from(feature[2])].as_chunks::<3>().0
}

/// A host's `0x5505` write of every setting the link owns, and one of a setting it does not.
fn link_owned_and_mixed_settings() -> (SteamSettings, SteamSettings) {
    use nightjar_policy::sc26_hid::{
        SETTING_LEFT_TRACKPAD_CLICK_PRESSURE, SETTING_RIGHT_TRACKPAD_CLICK_PRESSURE,
        SETTING_STEAM_WATCHDOG_ENABLE, SETTING_WIRELESS_PACKET_VERSION,
    };
    let owned = SteamSettings::new(
        0,
        STEAM_SETTINGS_SET_VALUES,
        &[
            [SETTING_LIZARD_MODE, 1, 0],
            [SETTING_IMU_MODE, 0, 0],
            [SETTING_STEAM_WATCHDOG_ENABLE, 0, 0],
            [SETTING_WIRELESS_PACKET_VERSION, 2, 0],
            [SETTING_LEFT_TRACKPAD_CLICK_PRESSURE, 0xFF, 0xFF],
            [SETTING_RIGHT_TRACKPAD_CLICK_PRESSURE, 0xFF, 0xFF],
        ],
    )
    .unwrap();
    let mixed = SteamSettings::new(
        0,
        STEAM_SETTINGS_SET_VALUES,
        &[
            [SETTING_LIZARD_MODE, 1, 0],
            [45, 0x34, 0x12],
            [SETTING_IMU_MODE, 0, 0],
        ],
    )
    .unwrap();
    (owned, mixed)
}

#[test]
fn usb_and_puck_keep_the_links_settings_from_host_writes_resets_and_in_the_keepalive() {
    // What the link sets for itself stays the link's on a cable and on the puck as over Bluetooth:
    // a host that could write lizard mode or the IMU mode brought the firmware's mouse and
    // keyboard back, or stopped the gyro, under the stream.
    use nightjar_policy::sc26_hid::{
        SETTING_STEAM_WATCHDOG_ENABLE, WIRELESS_EVENT_CONNECT, WIRELESS_EVENT_REPORT_ID,
    };
    use rubylight_protocol::steam_controller::STEAM_SETTINGS_LOAD_DEFAULTS;

    for pid in [SC26_USB_PRODUCT_ID, SC26_PUCK_PRODUCT_ID] {
        let state = Arc::new(Mutex::new(MockState {
            devices: vec![sc26_info(pid, "1-12")],
            // A puck has no controller until one links.
            in_reports: if pid == SC26_PUCK_PRODUCT_ID {
                VecDeque::from([vec![WIRELESS_EVENT_REPORT_ID, WIRELESS_EVENT_CONNECT]])
            } else {
                VecDeque::new()
            },
            ..Default::default()
        }));
        let registry = Registry::new();
        let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state.clone())));
        let mut q = sunshine_queue();
        mgr.scan(&registry, &[], false, 16, true);
        assert_eq!(mgr.count(), 1, "{pid:04x}");
        mgr.announce_all(mgr.active_mask(), true, &mut q);
        let t0 = Instant::now();
        let sent_from = |from: usize| state.lock().unwrap().sent_features[from..].to_vec();
        let sent_len = || state.lock().unwrap().sent_features.len();
        let lizard_off = [[SETTING_LIZARD_MODE, 0, 0]];
        let lizard_off_imu_on = [[SETTING_LIZARD_MODE, 0, 0], [SETTING_IMU_MODE, 0x18, 0]];

        // No motion wanted: the keep-alive is lizard mode off alone, and a reset is followed by
        // lizard mode off with the IMU off.
        let before = sent_len();
        let _ = mgr.drain_reports_at(true, t0 + Duration::from_secs(2));
        let keepalive = sent_from(before);
        assert_eq!(keepalive.len(), 1, "{pid:04x}");
        assert_eq!(written_settings(&keepalive[0]), lizard_off, "{pid:04x}");

        let defaults = SteamSettings::new(0, STEAM_SETTINGS_LOAD_DEFAULTS, &[]).unwrap();
        let before = sent_len();
        assert!(mgr.handle_settings(&defaults));
        let reset = sent_from(before);
        assert_eq!(reset.len(), 2, "{pid:04x}");
        assert_eq!(reset[0][1], STEAM_SETTINGS_LOAD_DEFAULTS);
        assert_eq!(
            written_settings(&reset[1]),
            [[SETTING_LIZARD_MODE, 0, 0], [SETTING_IMU_MODE, 0, 0]],
            "{pid:04x}"
        );

        // The host asks for motion: the IMU is on.
        mgr.set_motion(0, motion_type::GYRO, 250, true);

        // A host's write of what the link owns never reaches the controller.
        let (owned, mixed) = link_owned_and_mixed_settings();
        let before = sent_len();
        assert!(mgr.handle_settings(&owned));
        assert_eq!(sent_len(), before, "{pid:04x}");
        assert!(mgr.handle_settings(&mixed));
        let kept = sent_from(before);
        assert_eq!(kept.len(), 1, "{pid:04x}");
        assert_eq!(written_settings(&kept[0]), [[45, 0x34, 0x12]], "{pid:04x}");

        // A reset is followed at once by the link's own settings, the IMU mode among them.
        let before = sent_len();
        assert!(mgr.handle_settings(&defaults));
        let reset = sent_from(before);
        assert_eq!(reset.len(), 2, "{pid:04x}");
        assert_eq!(reset[0][1], STEAM_SETTINGS_LOAD_DEFAULTS);
        assert_eq!(written_settings(&reset[1]), lizard_off_imu_on, "{pid:04x}");

        // And the keep-alive carries the IMU mode while motion is wanted, never the watchdog.
        let before = sent_len();
        state
            .lock()
            .unwrap()
            .in_reports
            .push_back(state_report(pid, 0));
        let _ = mgr.drain_reports_at(true, t0 + Duration::from_secs(4));
        let keepalive = sent_from(before);
        assert_eq!(keepalive.len(), 1, "{pid:04x}");
        assert_eq!(
            written_settings(&keepalive[0]),
            lizard_off_imu_on,
            "{pid:04x}"
        );
        assert!(
            sent_from(0)
                .iter()
                .flat_map(|f| written_settings(f).to_vec())
                .all(|t| t[0] != SETTING_STEAM_WATCHDOG_ENABLE),
            "{pid:04x}: the watchdog setting is written only when the controller is let go"
        );
    }
}

#[test]
fn worker_keeps_the_links_settings_over_usb_from_host_writes_resets_and_in_the_keepalive() {
    use rubylight_protocol::steam_controller::STEAM_SETTINGS_LOAD_DEFAULTS;

    let state = Arc::new(Mutex::new(MockState {
        devices: vec![sc26_info(SC26_USB_PRODUCT_ID, "1-13")],
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_worker_backend_intervals(
        Arc::new(MockBackend(Arc::clone(&state))),
        Duration::from_millis(20),
        Duration::from_millis(25),
    );
    let mut q = sunshine_queue();
    let wait_for = |what: &str, done: &mut dyn FnMut() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    wait_for("open", &mut || {
        let _ = mgr.scan(&registry, &[], false, 16, false);
        mgr.count() == 1
    });
    mgr.announce_all(mgr.active_mask(), true, &mut q);
    let settings_sent = || -> Vec<Vec<[u8; 3]>> {
        let st = state.lock().unwrap();
        st.sent_features
            .iter()
            .filter(|f| f[1] == STEAM_SETTINGS_SET_VALUES)
            .map(|f| written_settings(f).to_vec())
            .collect()
    };
    let lizard_off = vec![[SETTING_LIZARD_MODE, 0, 0]];
    let lizard_off_imu_on = vec![[SETTING_LIZARD_MODE, 0, 0], [SETTING_IMU_MODE, 0x18, 0]];

    // No motion wanted: the keep-alive is lizard mode off alone.
    wait_for("keep-alive without motion", &mut || {
        settings_sent().iter().filter(|s| **s == lizard_off).count() >= 2
    });
    assert!(!settings_sent().contains(&lizard_off_imu_on));

    // The host asks for motion: the keep-alive carries the IMU mode from then on.
    mgr.set_motion(0, motion_type::GYRO, 250, true);
    wait_for("keep-alive with motion", &mut || {
        settings_sent()
            .iter()
            .filter(|s| **s == lizard_off_imu_on)
            .count()
            >= 2
    });

    // A host's write of what the link owns is absorbed, the rest of it goes through.
    let (owned, mixed) = link_owned_and_mixed_settings();
    assert!(mgr.handle_settings(&owned));
    assert!(mgr.handle_settings(&mixed));
    wait_for("host setting", &mut || {
        settings_sent().contains(&vec![[45, 0x34, 0x12]])
    });

    // A reset is followed at once by the link's own settings.
    let defaults = SteamSettings::new(0, STEAM_SETTINGS_LOAD_DEFAULTS, &[]).unwrap();
    assert!(mgr.handle_settings(&defaults));
    wait_for("reset", &mut || {
        let st = state.lock().unwrap();
        st.sent_features
            .iter()
            .position(|f| f[1] == STEAM_SETTINGS_LOAD_DEFAULTS)
            .is_some_and(|at| {
                st.sent_features
                    .get(at + 1)
                    .is_some_and(|next| written_settings(next) == lizard_off_imu_on)
            })
    });

    // Nothing the host sent switched lizard mode on, the IMU off, or touched the other settings
    // the link owns.
    let allowed = [
        lizard_off.clone(),
        lizard_off_imu_on.clone(),
        vec![[SETTING_LIZARD_MODE, 0, 0], [SETTING_IMU_MODE, 0, 0]],
        vec![[SETTING_IMU_MODE, 0x18, 0]],
        vec![[45, 0x34, 0x12]],
    ];
    for sent in settings_sent() {
        assert!(allowed.contains(&sent), "{sent:?}");
    }
    mgr.shutdown();
}

#[test]
fn yields_hid_handle_on_usb_forward_claim_and_resumes_with_fresh_attributes() {
    let state = Arc::new(Mutex::new(MockState {
        devices: vec![sc26_info(SC26_USB_PRODUCT_ID, "1-4")],
        fw_build_time: 0x6A4D_85E3,
        unit_serial: "FXA777",
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state.clone())));
    let mut q = sunshine_queue();

    mgr.scan(&registry, &[], false, 16, true);
    mgr.announce_all(mgr.active_mask(), true, &mut q);
    let _ = drain(&mut q);
    assert_eq!(state.lock().unwrap().open_count, 1);
    assert_eq!(state.lock().unwrap().close_count, 0);

    // Claim for USB forwarding: HID handle closes immediately and slot 0 is reported removed.
    let owner = registry.owner();
    let claim = registry.claim(
        owner,
        usb_arbitration::Forwarded::new(VALVE_VENDOR_ID, SC26_USB_PRODUCT_ID, "1-4"),
    );
    let removed = mgr.arbitrate(&registry, &[], false, 16, Some(&mut q));
    assert_eq!(removed, vec![0]);
    assert_eq!(mgr.count(), 0);
    assert_eq!(mgr.paused_count(), 1);
    assert_eq!(state.lock().unwrap().close_count, 1);

    // Release USB forwarding (detach / stream end): resumes HID and re-sends 0x5500_0008 + arrival.
    drop(claim);
    let removed = mgr.arbitrate(&registry, &[], false, 16, Some(&mut q));
    assert!(removed.is_empty());
    assert_eq!(mgr.count(), 1);
    assert_eq!(mgr.paused_count(), 0);
    assert_eq!(state.lock().unwrap().open_count, 2);

    mgr.announce_new(mgr.active_mask(), true, &mut q);
    let resumed = drain(&mut q);
    assert!(
        resumed
            .iter()
            .any(|p| SteamAttributes::decode(p).is_ok_and(|a| a.controller == 0))
    );
    assert!(
        resumed
            .iter()
            .any(|p| pkt_magic(p) == magic::CONTROLLER_ARRIVAL && p[9] == LI_CTYPE_STEAM)
    );
}

#[test]
fn linux_usage_page_zero_deduplicates_and_unannounced_vanish_emits_no_removal() {
    let state = Arc::new(Mutex::new(MockState {
        devices: vec![
            // Boot mouse & keyboard interfaces with usage_page == 0 must be ignored.
            HidDeviceInfo {
                path: "/dev/hidraw0".into(),
                vid: VALVE_VENDOR_ID,
                pid: SC26_USB_PRODUCT_ID,
                usage_page: 0,
                interface_number: 0,
                busid: Some("1-5".into()),
            },
            HidDeviceInfo {
                path: "/dev/hidraw1".into(),
                vid: VALVE_VENDOR_ID,
                pid: SC26_USB_PRODUCT_ID,
                usage_page: 0,
                interface_number: 1,
                busid: Some("1-5".into()),
            },
            // Two vendor interfaces on the same physical device collapse to one controller slot.
            HidDeviceInfo {
                path: "/dev/hidraw2".into(),
                vid: VALVE_VENDOR_ID,
                pid: SC26_USB_PRODUCT_ID,
                usage_page: 0,
                interface_number: 2,
                busid: Some("1-5".into()),
            },
            HidDeviceInfo {
                path: "/dev/hidraw3".into(),
                vid: VALVE_VENDOR_ID,
                pid: SC26_USB_PRODUCT_ID,
                usage_page: 0,
                interface_number: 3,
                busid: Some("1-5".into()),
            },
        ],
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state.clone())));
    assert!(mgr.scan(&registry, &[], false, 16, true).is_empty());
    assert_eq!(
        mgr.count(),
        1,
        "only one slot for multi-interface Linux pad"
    );

    // Unplugging before announcement must not emit a bogus removal slot.
    state.lock().unwrap().devices.clear();
    assert!(mgr.scan(&registry, &[], false, 16, true).is_empty());
    assert_eq!(mgr.count(), 0);
}

#[test]
fn puck_opens_one_handle_per_paired_controller_and_yields_them_together() {
    check_receiver_interfaces(SC26_PUCK_PRODUCT_ID);
}

#[test]
fn nereid_opens_only_the_four_controller_interfaces_and_yields_them_together() {
    check_receiver_interfaces(SC26_NEREID_PRODUCT_ID);
}

fn check_receiver_interfaces(pid: u16) {
    let node = |path: &str, usage_page: u16, interface_number: i32| HidDeviceInfo {
        path: path.into(),
        vid: VALVE_VENDOR_ID,
        pid,
        usage_page,
        interface_number,
        busid: Some("1-6".into()),
    };
    let interfaces = |devices: &[HidDeviceInfo]| -> Vec<i32> {
        select_sc26_interfaces(devices.to_vec())
            .iter()
            .map(|d| d.interface_number)
            .collect()
    };
    // Linux: hidraw nodes without a usage page; interface 6 belongs to the puck, not a controller.
    let linux = [
        node("/dev/hidraw9", 0, 6),
        node("/dev/hidraw4", 0, 2),
        node("/dev/hidraw5", 0, 3),
        node("/dev/hidraw6", 0, 4),
        node("/dev/hidraw7", 0, 5),
    ];
    assert_eq!(interfaces(&linux), [2, 3, 4, 5]);
    // During hotplug a receiver can list only its own interface before the controller
    // interfaces appear. Even without a bus ID it must never be opened as a controller.
    for number in [0, 1, 6] {
        let mut other = node("other", 0, number);
        other.busid = None;
        assert!(interfaces(&[other]).is_empty());
    }
    // Windows: one interface can list its vendor collection twice.
    let windows = [
        node("mi_02&col03", HID_VENDOR_USAGE_PAGE, 2),
        node("mi_02&col04", HID_VENDOR_USAGE_PAGE, 2),
        node("mi_03&col03", HID_VENDOR_USAGE_PAGE, 3),
    ];
    assert_eq!(interfaces(&windows), [2, 3]);
    // Without interface numbers the entries cannot be told apart, so one stays open as before.
    let unnumbered = [
        node("a", HID_VENDOR_USAGE_PAGE, -1),
        node("b", HID_VENDOR_USAGE_PAGE, -1),
    ];
    assert_eq!(interfaces(&unnumbered).len(), 1);

    let state = Arc::new(Mutex::new(MockState {
        devices: linux.to_vec(),
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(Arc::clone(&state))));
    assert!(mgr.scan(&registry, &[], false, 16, true).is_empty());
    assert_eq!((mgr.open_count(), mgr.count()), (4, 0));

    // Forwarding the puck to the PC needs every one of its interfaces.
    let claim = registry.claim(
        registry.owner(),
        usb_arbitration::Forwarded::new(VALVE_VENDOR_ID, pid, "1-6"),
    );
    let _ = mgr.arbitrate(&registry, &[], false, 16, None);
    assert_eq!((mgr.open_count(), mgr.paused_count()), (0, 4));
    assert_eq!(state.lock().unwrap().close_count, 4);
    drop(claim);
    let _ = mgr.arbitrate(&registry, &[], false, 16, None);
    assert_eq!((mgr.open_count(), mgr.paused_count()), (4, 0));
}

#[test]
fn skips_empty_attributes_probe_and_paces_motion_below_250hz() {
    struct EmptyProbeBackend(Arc<Mutex<MockState>>);
    struct EmptyProbeDev(Arc<Mutex<MockState>>);
    impl HidDevice for EmptyProbeDev {
        fn read_timeout(&mut self, buf: &mut [u8], _timeout_ms: i32) -> Result<usize, String> {
            let mut st = self.0.lock().unwrap();
            let Some(pkt) = st.in_reports.pop_front() else {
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
            Err("probe unavailable".into())
        }
    }
    impl HidBackend for EmptyProbeBackend {
        fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
            self.0.lock().unwrap().devices.clone()
        }
        fn open(&self, _path: &str) -> Result<Box<dyn HidDevice>, String> {
            Ok(reporting_for_test(EmptyProbeDev(Arc::clone(&self.0))))
        }
    }

    let state = Arc::new(Mutex::new(MockState {
        devices: vec![sc26_info(SC26_USB_PRODUCT_ID, "1-6")],
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_backend(Arc::new(EmptyProbeBackend(state.clone())));
    let mut q = sunshine_queue();

    mgr.scan(&registry, &[], false, 16, true);
    mgr.announce_all(mgr.active_mask(), true, &mut q);
    let init = drain(&mut q);
    assert!(
        init.iter().all(|p| pkt_magic(p) != magic::STEAM_ATTRIBUTES),
        "empty probe (valid_mask == 0) must not emit 0x5500_0008"
    );
    assert!(
        init.iter()
            .any(|p| pkt_magic(p) == magic::CONTROLLER_ARRIVAL)
    );

    // Request 100 Hz gyro (10 ms interval): three reports spaced 4 ms apart emit twice (t=0, t=12ms).
    mgr.set_motion(0, motion_type::GYRO, 100, true);
    let mut report = vec![0u8; INPUT_REPORT_SIZE];
    report[0] = INPUT_REPORT_ID;
    report[40..42].copy_from_slice(&16384i16.to_le_bytes());
    let t0 = Instant::now();
    let mut gyro_count = 0usize;
    for step in [0u64, 4, 8, 12] {
        state.lock().unwrap().in_reports.push_back(report.clone());
        let drained = mgr.drain_reports_at(true, t0 + Duration::from_millis(step));
        Sc26Manager::flush_drained(drained, mgr.active_mask(), true, &mut q);
        gyro_count += drain(&mut q)
            .iter()
            .filter(|p| pkt_magic(p) == magic::CONTROLLER_MOTION && p[9] == motion_type::GYRO)
            .count();
    }
    assert_eq!(
        gyro_count, 2,
        "100 Hz pacing must throttle 4 ms HID cadence"
    );
}

#[test]
fn ble_enumerates_streams_0x45_0x47_keepalive_filters_settings_and_restores_lizard_on_close() {
    use nightjar_policy::sc26_hid::{
        CMD_CLEAR_DIGITAL_MAPPINGS, CMD_SET_DEFAULT_DIGITAL_MAPPINGS, INPUT_REPORT_TIMESTAMPED_ID,
        INPUT_REPORT_WIRELESS_ID, INPUT_REPORT_WIRELESS_SIZE, SC26_BLE_PRODUCT_ID,
        SETTING_STEAM_WATCHDOG_ENABLE, WIRELESS_EVENT_DISCONNECT, WIRELESS_EVENT_REPORT_ID,
    };
    use rubylight_protocol::steam_controller::{
        LI_SCATTR_TRANSPORT_BLE, STEAM_SETTINGS_LOAD_DEFAULTS,
    };

    let state = Arc::new(Mutex::new(MockState {
        devices: vec![
            // Lizard keyboard/mouse collection on Windows must be ignored; on macOS,
            // BLE 28de:1303 exposes a single IOHIDUserDevice with primary usage page
            // 0x0001 (nightjar#324, covered by `macos_ble_hid_enumeration_accepts_primary_usage_page_0x0001`).
            #[cfg(not(target_os = "macos"))]
            HidDeviceInfo {
                path: "ble://kbd".into(),
                vid: VALVE_VENDOR_ID,
                pid: SC26_BLE_PRODUCT_ID,
                usage_page: 0x0001,
                interface_number: -1,
                busid: None,
            },
            // Duplicate collection on Linux hidraw path collapses to the 0xFF00 entry.
            HidDeviceInfo {
                path: "/dev/hidraw-ble0".into(),
                vid: VALVE_VENDOR_ID,
                pid: SC26_BLE_PRODUCT_ID,
                usage_page: 0,
                interface_number: -1,
                busid: None,
            },
            HidDeviceInfo {
                path: "/dev/hidraw-ble0".into(),
                vid: VALVE_VENDOR_ID,
                pid: SC26_BLE_PRODUCT_ID,
                usage_page: HID_VENDOR_USAGE_PAGE,
                interface_number: -1,
                busid: None,
            },
        ],
        fw_build_time: 0x6A4D_85E3,
        unit_serial: "BLE001",
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state.clone())));
    let mut q = sunshine_queue();

    assert!(mgr.scan(&registry, &[], false, 16, true).is_empty());
    assert_eq!(
        mgr.count(),
        1,
        "BLE collections on one path collapse to one slot"
    );
    mgr.announce_all(mgr.active_mask(), true, &mut q);
    let init_pkts = drain(&mut q);
    let id = ControllerIdentity::decode(&init_pkts[0]).expect("BLE identity");
    assert_eq!(
        (id.vendor, id.product),
        (VALVE_VENDOR_ID, SC26_BLE_PRODUCT_ID)
    );
    let attrs = SteamAttributes::decode(&init_pkts[1]).expect("BLE 0x5500_0008");
    assert_eq!(attrs.transport, LI_SCATTR_TRANSPORT_BLE);
    assert_eq!(&attrs.unit_serial[..6], b"BLE001");

    // Feed a 46-byte 0x45 report and a 46-byte 0x47 timestamped report.
    let mut r45 = vec![0u8; INPUT_REPORT_WIRELESS_SIZE];
    r45[0] = INPUT_REPORT_WIRELESS_ID;
    r45[2..6].copy_from_slice(&(sc26_btn::A | sc26_btn::LEFT_PAD_TOUCH).to_le_bytes());
    r45[22..24].copy_from_slice(&20000u16.to_le_bytes());
    let mut r47 = vec![0u8; INPUT_REPORT_WIRELESS_SIZE];
    r47[0] = INPUT_REPORT_TIMESTAMPED_ID;
    r47[2..6].copy_from_slice(&(sc26_btn::B | sc26_btn::RIGHT_PAD_TOUCH).to_le_bytes());
    r47[30..32].copy_from_slice(&22000u16.to_le_bytes());
    {
        let mut st = state.lock().unwrap();
        st.in_reports.push_back(r45);
        st.in_reports.push_back(r47);
    }
    let t0 = Instant::now();
    let drained = mgr.drain_reports_at(true, t0);
    assert_eq!(drained.events.len(), 2);
    Sc26Manager::flush_drained(drained, mgr.active_mask(), true, &mut q);
    let pkts = drain(&mut q);
    assert!(
        pkts.iter()
            .any(|p| pkt_magic(p) == magic::CONTROLLER_TOUCH && p[11] == 0)
    );
    assert!(
        pkts.iter()
            .any(|p| pkt_magic(p) == magic::CONTROLLER_TOUCH && p[11] == 1)
    );

    // 1 s later, keep-alive refreshes clear-mappings + lizard=0 without disabling watchdog 71.
    let before_ka = state.lock().unwrap().sent_features.len();
    let _ = mgr.drain_reports_at(true, t0 + Duration::from_secs(2));
    {
        let st = state.lock().unwrap();
        let added = &st.sent_features[before_ka..];
        assert!(added.iter().any(|f| f[1] == CMD_CLEAR_DIGITAL_MAPPINGS));
        assert!(added.iter().any(|f| {
            f[1] == STEAM_SETTINGS_SET_VALUES
                && f[2] == 6
                && f[3] == SETTING_LIZARD_MODE
                && f[4] == 0
                && f[3..3 + usize::from(f[2])]
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .all(|t| t[0] != SETTING_STEAM_WATCHDOG_ENABLE)
        }));
    }

    // Host 0x5505 with only reserved IDs is absorbed without touching hardware.
    let before_res = state.lock().unwrap().sent_features.len();
    let reserved_only = SteamSettings::new(
        0,
        STEAM_SETTINGS_SET_VALUES,
        &[
            [SETTING_LIZARD_MODE, 1, 0],
            [SETTING_STEAM_WATCHDOG_ENABLE, 1, 0],
        ],
    )
    .unwrap();
    assert!(mgr.handle_settings(&reserved_only));
    assert_eq!(state.lock().unwrap().sent_features.len(), before_res);

    // Host 0x5505 with mixed reserved + non-reserved forwards only the non-reserved triple.
    let mixed = SteamSettings::new(
        0,
        STEAM_SETTINGS_SET_VALUES,
        &[[SETTING_LIZARD_MODE, 1, 0], [45, 0x34, 0x12]],
    )
    .unwrap();
    assert!(mgr.handle_settings(&mixed));
    assert!(
        state
            .lock()
            .unwrap()
            .sent_features
            .last()
            .is_some_and(|f| f[1] == STEAM_SETTINGS_SET_VALUES && f[2] == 3 && f[3] == 45)
    );

    // Host 0x8E (load defaults) sends 0x8E then immediately re-applies link settings.
    let defaults = SteamSettings::new(0, STEAM_SETTINGS_LOAD_DEFAULTS, &[]).unwrap();
    assert!(mgr.handle_settings(&defaults));
    {
        let st = state.lock().unwrap();
        let n = st.sent_features.len();
        assert_eq!(st.sent_features[n - 2][1], STEAM_SETTINGS_LOAD_DEFAULTS);
        assert_eq!(st.sent_features[n - 1][1], STEAM_SETTINGS_SET_VALUES);
        assert_eq!(st.sent_features[n - 1][3], SETTING_LIZARD_MODE);
        assert_eq!(st.sent_features[n - 1][4], 0);
    }

    // Wireless disconnect event (0x46, 1) drops the controller and restores lizard mode on Drop.
    state
        .lock()
        .unwrap()
        .in_reports
        .push_back(vec![WIRELESS_EVENT_REPORT_ID, WIRELESS_EVENT_DISCONNECT]);
    let drained = mgr.drain_reports_at(true, t0 + Duration::from_secs(2));
    assert_eq!(drained.removed_slots, vec![0]);
    assert_eq!(mgr.count(), 0);
    let st = state.lock().unwrap();
    assert!(
        st.sent_features
            .iter()
            .any(|f| f[1] == CMD_SET_DEFAULT_DIGITAL_MAPPINGS)
    );
    assert!(st.sent_features.last().is_some_and(|f| {
        f[1] == STEAM_SETTINGS_SET_VALUES
            && f[2] == 9
            && f[3] == SETTING_LIZARD_MODE
            && f[4] == 1
            && f[9] == SETTING_STEAM_WATCHDOG_ENABLE
            && f[10] == 1
    }));
}

#[test]
fn enumerate_filters_non_sc26_valve_and_lizard_before_busid_lookup() {
    use nightjar_policy::sc26_hid::SC26_BLE_PRODUCT_ID;

    let mut found = Vec::new();
    let mut busid_lookups: Vec<String> = Vec::new();
    let candidates: &[(u16, u16, u16, i32, &str)] = &[
        // Non-SC26 Valve devices must never trigger CfgMgr32 / rusb busid scans.
        (
            VALVE_VENDOR_ID,
            0x1205,
            HID_VENDOR_USAGE_PAGE,
            2,
            "steam-deck",
        ),
        (
            VALVE_VENDOR_ID,
            0x11FF,
            HID_VENDOR_USAGE_PAGE,
            0,
            "steam-virtual-pad",
        ),
        (
            VALVE_VENDOR_ID,
            0x1102,
            HID_VENDOR_USAGE_PAGE,
            2,
            "og-steam-controller",
        ),
        (
            VALVE_VENDOR_ID,
            0x1142,
            HID_VENDOR_USAGE_PAGE,
            2,
            "og-sc-dongle",
        ),
        (
            VALVE_VENDOR_ID,
            0x2101,
            HID_VENDOR_USAGE_PAGE,
            0,
            "valve-index",
        ),
        // SC26 lizard mouse/keyboard boot collections must also be rejected before busid lookup.
        (
            VALVE_VENDOR_ID,
            SC26_USB_PRODUCT_ID,
            0x0001,
            0,
            "sc26-lizard-mouse",
        ),
        (
            VALVE_VENDOR_ID,
            SC26_USB_PRODUCT_ID,
            0,
            1,
            "sc26-lizard-kbd",
        ),
        // SC26 BLE vendor interface has no USB busid and skips busid lookup.
        (
            VALVE_VENDOR_ID,
            SC26_BLE_PRODUCT_ID,
            HID_VENDOR_USAGE_PAGE,
            -1,
            "sc26-ble-0",
        ),
        // SC26 USB & Puck vendor interfaces DO resolve busid once; duplicate path is skipped.
        (
            VALVE_VENDOR_ID,
            SC26_USB_PRODUCT_ID,
            HID_VENDOR_USAGE_PAGE,
            2,
            "sc26-usb-0",
        ),
        (
            VALVE_VENDOR_ID,
            SC26_USB_PRODUCT_ID,
            HID_VENDOR_USAGE_PAGE,
            2,
            "sc26-usb-0",
        ),
        (VALVE_VENDOR_ID, SC26_PUCK_PRODUCT_ID, 0, 2, "sc26-puck-0"),
    ];

    for &(vid, pid, usage_page, iface, path) in candidates {
        collect_sc26_candidate(
            &mut found,
            vid,
            pid,
            usage_page,
            iface,
            || Some(path.to_owned()),
            |p| {
                busid_lookups.push(p.to_owned());
                Some(format!("bus:{p}"))
            },
        );
    }

    assert_eq!(
        busid_lookups,
        vec!["sc26-usb-0".to_owned(), "sc26-puck-0".to_owned()],
        "only unique USB/puck SC26 vendor interfaces may invoke busid_of_path"
    );
    assert_eq!(found.len(), 3);
    assert_eq!(found[0].path, "sc26-ble-0");
    assert_eq!(found[0].busid, None);
    assert_eq!(found[1].path, "sc26-usb-0");
    assert_eq!(found[1].busid.as_deref(), Some("bus:sc26-usb-0"));
    assert_eq!(found[2].path, "sc26-puck-0");
    assert_eq!(found[2].busid.as_deref(), Some("bus:sc26-puck-0"));
}

#[test]
fn worker_repeats_standard_rumble_until_zero_and_drops_it_for_steam_haptics() {
    // nightjar#298: a host that emulates another controller sends standard rumble, and only when
    // it changes. The firmware stops by itself, so the worker has to repeat the report.
    let state = Arc::new(Mutex::new(MockState {
        devices: vec![sc26_info(SC26_USB_PRODUCT_ID, "1-8")],
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_worker_backend_intervals(
        Arc::new(MockBackend(Arc::clone(&state))),
        Duration::from_millis(20),
        Duration::from_millis(1000),
    );
    let wait_for = |what: &str, done: &mut dyn FnMut() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    wait_for("open", &mut || {
        let _ = mgr.scan(&registry, &[], false, 16, false);
        mgr.count() == 1
    });
    let written = |report: &[u8]| {
        let st = state.lock().unwrap();
        st.written_outputs.iter().filter(|w| *w == report).count()
    };
    let on = [0x80, 0, 0xFF, 0xFF, 0x34, 0x12, 0, 0xCD, 0xAB, 0];
    let off = [0x80, 0, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0];

    mgr.rumble(Some(1), 0x1234, 0xABCD);
    mgr.rumble(Some(0), 0x1234, 0xABCD);
    wait_for("repeated rumble", &mut || written(&on) >= 12);
    // The controller stops by itself after about 50 ms. The median leaves out a busy machine's gaps.
    assert!(super::worker::RUMBLE_REFRESH < Duration::from_millis(50));
    let mut gaps: Vec<Duration> = {
        let st = state.lock().unwrap();
        st.written_at.windows(2).map(|w| w[1] - w[0]).collect()
    };
    gaps.sort_unstable();
    let median = gaps[gaps.len() / 2];
    assert!(median < Duration::from_millis(80), "{median:?}");

    mgr.rumble(None, 0, 0);
    wait_for("stop", &mut || written(&off) == 1);
    let after_stop = written(&on);
    std::thread::sleep(Duration::from_millis(250));
    assert_eq!((written(&on), written(&off)), (after_stop, 1));

    // Controller Studio's test ends by itself and reaches only the controller asked for.
    let studio = Duration::from_millis(150);
    assert!(!mgr.rumble_pulse(Some("usb:045e:028e"), 0x5555, 0x6666, studio));
    let key = mgr.pad_entries()[0].key.clone();
    assert!(mgr.rumble_pulse(Some(&key), 0x5555, 0x6666, studio));
    wait_for("pulse end", &mut || written(&off) == 2);
    assert!(written(&[0x80, 0, 0xFF, 0xFF, 0x55, 0x55, 0, 0x66, 0x66, 0]) >= 1);

    // Steam haptics replace standard rumble, which would otherwise play a second time.
    let haptic = [0x82, 0, 2, 0xFA];
    assert!(mgr.handle_haptic(&SteamHaptic::new(0, &haptic).unwrap()));
    mgr.rumble(Some(0), 0x1234, 0xABCD);
    wait_for("haptic", &mut || written(&haptic) == 1);
    std::thread::sleep(Duration::from_millis(250));
    assert_eq!(written(&on), after_stop);
    mgr.shutdown();
}

#[test]
fn worker_runs_hid_io_keepalive_arbitration_and_ble_drop_off_main_thread() {
    use nightjar_policy::sc26_hid::{
        CMD_CLEAR_DIGITAL_MAPPINGS, CMD_SET_DEFAULT_DIGITAL_MAPPINGS, INPUT_REPORT_WIRELESS_ID,
        INPUT_REPORT_WIRELESS_SIZE, SC26_BLE_PRODUCT_ID,
    };
    use std::thread::ThreadId;

    #[derive(Default)]
    struct WorkerMockState {
        devices: Vec<HidDeviceInfo>,
        in_reports: VecDeque<Vec<u8>>,
        written_outputs: Vec<Vec<u8>>,
        sent_features: Vec<Vec<u8>>,
        next_feature_reply: Option<[u8; FEATURE_REPORT_SIZE]>,
        io_threads: Vec<(ThreadId, Option<String>)>,
        open_count: usize,
        close_count: usize,
    }

    impl WorkerMockState {
        fn note_thread(&mut self) {
            let cur = std::thread::current();
            self.io_threads
                .push((cur.id(), cur.name().map(str::to_owned)));
        }
    }

    struct WorkerMockDev(Arc<Mutex<WorkerMockState>>);
    impl HidDevice for WorkerMockDev {
        fn read_timeout(&mut self, buf: &mut [u8], _timeout_ms: i32) -> Result<usize, String> {
            let mut st = self.0.lock().unwrap();
            st.note_thread();
            let Some(pkt) = st.in_reports.pop_front() else {
                return Ok(0);
            };
            let len = pkt.len().min(buf.len());
            buf[..len].copy_from_slice(&pkt[..len]);
            Ok(len)
        }
        fn write_output(&mut self, report: &[u8]) -> Result<usize, String> {
            let mut st = self.0.lock().unwrap();
            st.note_thread();
            st.written_outputs.push(report.to_vec());
            Ok(report.len())
        }
        fn send_feature_report(&mut self, report: &[u8]) -> Result<usize, String> {
            let mut st = self.0.lock().unwrap();
            st.note_thread();
            st.sent_features.push(report.to_vec());
            if report.len() >= 3
                && report[0] == FEATURES_REPORT_ID
                && report[1] == CMD_GET_ATTRIBUTES_VALUES
            {
                let mut reply = [0u8; FEATURE_REPORT_SIZE];
                reply[0] = FEATURES_REPORT_ID;
                reply[1] = CMD_GET_ATTRIBUTES_VALUES;
                reply[2] = 5;
                reply[3] = ATTR_FIRMWARE_BUILD_TIME;
                reply[4..8].copy_from_slice(&0x6A4D_85E3u32.to_le_bytes());
                st.next_feature_reply = Some(reply);
            }
            Ok(report.len())
        }
        fn get_feature_report(&mut self, buf: &mut [u8]) -> Result<usize, String> {
            let mut st = self.0.lock().unwrap();
            st.note_thread();
            let Some(reply) = st.next_feature_reply.take() else {
                return Ok(0);
            };
            let len = reply.len().min(buf.len());
            buf[..len].copy_from_slice(&reply[..len]);
            Ok(len)
        }
    }
    impl Drop for WorkerMockDev {
        fn drop(&mut self) {
            let mut st = self.0.lock().unwrap();
            st.note_thread();
            st.close_count += 1;
        }
    }

    struct WorkerMockBackend(Arc<Mutex<WorkerMockState>>);
    impl HidBackend for WorkerMockBackend {
        fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
            let mut st = self.0.lock().unwrap();
            st.note_thread();
            st.devices.clone()
        }
        fn open(&self, _path: &str) -> Result<Box<dyn HidDevice>, String> {
            let mut st = self.0.lock().unwrap();
            st.note_thread();
            st.open_count += 1;
            Ok(reporting_for_test(WorkerMockDev(Arc::clone(&self.0))))
        }
    }

    let main_tid = std::thread::current().id();
    let state = Arc::new(Mutex::new(WorkerMockState {
        devices: vec![
            sc26_info(SC26_USB_PRODUCT_ID, "1-8"),
            HidDeviceInfo {
                path: "ble://sc26-0".into(),
                vid: VALVE_VENDOR_ID,
                pid: SC26_BLE_PRODUCT_ID,
                usage_page: HID_VENDOR_USAGE_PAGE,
                interface_number: -1,
                busid: None,
            },
        ],
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_worker_backend_intervals(
        Arc::new(WorkerMockBackend(Arc::clone(&state))),
        Duration::from_millis(20),
        Duration::from_millis(25),
    );
    let mut q = sunshine_queue();

    // Wait for async discovery + init_and_probe on the `nightjar-sc26` thread.
    let deadline = Instant::now() + Duration::from_secs(2);
    while mgr.count() < 2 {
        assert!(
            Instant::now() < deadline,
            "worker did not open both SC26 devices in time"
        );
        let _ = mgr.scan(&registry, &[], false, 16, false);
        std::thread::sleep(Duration::from_millis(5));
    }
    mgr.announce_all(mgr.active_mask(), true, &mut q);
    let init_pkts = drain(&mut q);
    assert!(
        init_pkts
            .iter()
            .any(|p| SteamAttributes::decode(p)
                .is_ok_and(|a| a.firmware_build_time == 0x6A4D_85E3)),
        "probed attributes must arrive from the background worker"
    );

    // Queue a BLE wireless report and wait for worker delivery + keep-alive.
    let mut r45 = vec![0u8; INPUT_REPORT_WIRELESS_SIZE];
    r45[0] = INPUT_REPORT_WIRELESS_ID;
    r45[2..6].copy_from_slice(&sc26_btn::A.to_le_bytes());
    state.lock().unwrap().in_reports.push_back(r45);

    let mut got_input = false;
    let deadline = Instant::now() + Duration::from_secs(2);
    while !got_input {
        assert!(
            Instant::now() < deadline,
            "worker did not deliver input report"
        );
        let drained = mgr.drain_reports(true);
        got_input = !drained.events.is_empty();
        std::thread::sleep(Duration::from_millis(5));
    }

    // Send haptic output report asynchronously off main thread.
    let haptic = SteamHaptic::new(0, &[0x82, 0, 2, 0xFA]).unwrap();
    assert!(mgr.handle_haptic(&haptic));
    let deadline = Instant::now() + Duration::from_secs(2);
    while state
        .lock()
        .unwrap()
        .written_outputs
        .iter()
        .all(|w| w.as_slice() != [0x82, 0, 2, 0xFA])
    {
        assert!(
            Instant::now() < deadline,
            "worker did not write haptic output"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    // Wait for at least one periodic BLE keep-alive on the worker thread.
    let ka_before = state
        .lock()
        .unwrap()
        .sent_features
        .iter()
        .filter(|f| f.get(1) == Some(&CMD_CLEAR_DIGITAL_MAPPINGS))
        .count();
    let deadline = Instant::now() + Duration::from_secs(2);
    while state
        .lock()
        .unwrap()
        .sent_features
        .iter()
        .filter(|f| f.get(1) == Some(&CMD_CLEAR_DIGITAL_MAPPINGS))
        .count()
        <= ka_before
    {
        assert!(
            Instant::now() < deadline,
            "BLE keep-alive did not run on worker thread"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    // USB forwarding arbitration closes the claimed USB handle on the worker without blocking
    // the main thread and only reports applied after the worker confirms closure.
    let claim = registry.claim(
        registry.owner(),
        usb_arbitration::Forwarded::new(VALVE_VENDOR_ID, SC26_USB_PRODUCT_ID, "1-8"),
    );
    let close_before = state.lock().unwrap().close_count;
    let removed = mgr.arbitrate(&registry, &[], false, 16, Some(&mut q));
    assert_eq!(removed, vec![0]);
    let deadline = Instant::now() + Duration::from_secs(2);
    while !mgr.poll_arbitration_applied() {
        assert!(
            Instant::now() < deadline,
            "worker did not ack UpdateArbitration in time"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        state.lock().unwrap().close_count,
        close_before + 1,
        "arbitrate must wait for worker ack before Registry::applied"
    );
    drop(claim);
    let _ = mgr.arbitrate(&registry, &[], false, 16, Some(&mut q));
    let deadline = Instant::now() + Duration::from_secs(2);
    while mgr.count() < 2 {
        assert!(
            Instant::now() < deadline,
            "resumed USB SC26 did not reopen asynchronously"
        );
        let _ = mgr.scan(&registry, &[], false, 16, false);
        std::thread::sleep(Duration::from_millis(5));
    }

    // Shutdown joins worker and restores BLE lizard mode on the worker thread.
    mgr.shutdown();
    let st = state.lock().unwrap();
    assert!(
        st.sent_features
            .iter()
            .any(|f| f.get(1) == Some(&CMD_SET_DEFAULT_DIGITAL_MAPPINGS)),
        "BLE lizard restore must run on worker shutdown"
    );
    assert!(!st.io_threads.is_empty());
    assert!(
        st.io_threads
            .iter()
            .all(|(tid, name)| *tid != main_tid && name.as_deref() == Some("nightjar-sc26")),
        "every HID operation must execute exclusively on the `nightjar-sc26` worker thread"
    );
}

#[test]
fn worker_arbitrate_closes_undrained_opened_handle_synchronously_before_applied() {
    let state = Arc::new(Mutex::new(MockState {
        devices: vec![sc26_info(SC26_USB_PRODUCT_ID, "1-9")],
        fw_build_time: 0x6A4D_85E3,
        unit_serial: "FXA909",
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_worker_backend_intervals(
        Arc::new(MockBackend(Arc::clone(&state))),
        Duration::from_millis(15),
        Duration::from_secs(60),
    );

    // Spawn the worker with a single scan, then wait for the worker to open the HID handle
    // WITHOUT draining `WorkerEvent::Opened` into `mgr.controllers` (`mgr.count() == 0`).
    let _ = mgr.scan(&registry, &[], false, 16, false);
    let deadline = Instant::now() + Duration::from_secs(2);
    while state.lock().unwrap().open_count < 1 {
        assert!(
            Instant::now() < deadline,
            "worker did not open SC26 handle in time"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        mgr.count(),
        0,
        "Opened event must still be undrained on main thread"
    );
    assert_eq!(state.lock().unwrap().close_count, 0);

    // Claim the SC26 for USB forwarding and run `arbitrate_hid`: it must return immediately
    // without blocking, and `poll_arbitration_applied` stays false until the worker actually
    // closes the undrained handle.
    let claim = registry.claim(
        registry.owner(),
        usb_arbitration::Forwarded::new(VALVE_VENDOR_ID, SC26_USB_PRODUCT_ID, "1-9"),
    );
    let _ = mgr.arbitrate_hid(&registry, &[], false, 16);
    let deadline = Instant::now() + Duration::from_secs(2);
    while !mgr.poll_arbitration_applied() {
        assert!(
            Instant::now() < deadline,
            "worker did not ack UpdateArbitration in time"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        state.lock().unwrap().close_count,
        1,
        "UpdateArbitration ack must close undrained worker HID handle before Registry::applied"
    );
    assert_eq!(mgr.count(), 0);

    // Release the claim BEFORE draining the earlier `Opened`/`Paused` events, arbitrate again,
    // and ensure the worker cleanly unpauses & reopens with no zombie/duplicate controller.
    drop(claim);
    let _ = mgr.arbitrate_hid(&registry, &[], false, 16);
    let deadline = Instant::now() + Duration::from_secs(2);
    while mgr.count() != 1 || state.lock().unwrap().open_count < 2 {
        assert!(
            Instant::now() < deadline,
            "worker did not reopen SC26 after releasing claim (count={}, opens={})",
            mgr.count(),
            state.lock().unwrap().open_count
        );
        let _ = mgr.scan(&registry, &[], false, 16, false);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(mgr.count(), 1);
    assert_eq!(mgr.paused_count(), 0);
    mgr.shutdown();
}

#[test]
fn worker_set_waker_notifies_on_empty_to_non_empty_and_multi_device_blocking() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let state = Arc::new(Mutex::new(MockState {
        devices: vec![
            HidDeviceInfo {
                path: "/dev/hidraw-sc26-waker-1".into(),
                ..sc26_info(SC26_USB_PRODUCT_ID, "1-10")
            },
            HidDeviceInfo {
                path: "/dev/hidraw-sc26-waker-2".into(),
                ..sc26_info(SC26_USB_PRODUCT_ID, "1-11")
            },
        ],
        fw_build_time: 0x6A4D_85E3,
        unit_serial: "FXA777",
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_worker_backend_intervals(
        Arc::new(MockBackend(Arc::clone(&state))),
        Duration::from_millis(200),
        Duration::from_millis(60),
    );
    let wakes = Arc::new(AtomicUsize::new(0));
    let wakes_cb = Arc::clone(&wakes);
    mgr.set_waker(Some(Arc::new(move || {
        wakes_cb.fetch_add(1, Ordering::SeqCst);
    })));

    // Start async scan: worker opens both devices concurrently and wakes when outbox becomes non-empty.
    let _ = mgr.scan(&registry, &[], false, 16, false);
    let deadline = Instant::now() + Duration::from_secs(2);
    while wakes.load(Ordering::SeqCst) == 0 || mgr.count() < 2 {
        assert!(
            Instant::now() < deadline,
            "waker or multi-device open did not complete in time (wakes={}, count={})",
            wakes.load(Ordering::SeqCst),
            mgr.count()
        );
        let _ = mgr.scan(&registry, &[], false, 16, false);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(mgr.count(), 2);
    let mut q = sunshine_queue();
    mgr.announce_all(mgr.active_mask(), true, &mut q);
    let _ = drain(&mut q);

    // Clearing and re-installing waker while events arrive fires cleanly once on empty->non-empty,
    // and installing a waker when events are already pending wakes immediately.
    let wakes2 = Arc::new(AtomicUsize::new(0));
    let wakes2_cb = Arc::clone(&wakes2);
    mgr.set_waker(Some(Arc::new(move || {
        wakes2_cb.fetch_add(1, Ordering::SeqCst);
    })));
    let _ = mgr.drain_reports(true);
    let before = wakes2.load(Ordering::SeqCst);
    let mut pkt = vec![0u8; INPUT_REPORT_SIZE];
    pkt[0] = INPUT_REPORT_ID;
    pkt[2..6].copy_from_slice(&sc26_btn::B.to_le_bytes());
    state.lock().unwrap().in_reports.push_back(pkt);
    let deadline = Instant::now() + Duration::from_secs(2);
    while wakes2.load(Ordering::SeqCst) == before {
        assert!(
            Instant::now() < deadline,
            "waker did not fire on input report"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    // Re-setting waker while an unread event sits in the outbox invokes it synchronously.
    let immediate = Arc::new(AtomicUsize::new(0));
    let immediate_cb = Arc::clone(&immediate);
    mgr.set_waker(Some(Arc::new(move || {
        immediate_cb.fetch_add(1, Ordering::SeqCst);
    })));
    assert!(immediate.load(Ordering::SeqCst) >= 1);

    let drained = mgr.drain_reports(true);
    assert!(!drained.events.is_empty());
    mgr.shutdown();
}

#[test]
fn linux_hidraw_uevent_and_ioctl_helpers_parse_sc26_entries() {
    let uevent = "DRIVER=hid-generic\nHID_ID=0003:000028DE:00001302\nHID_NAME=Steam Controller\n";
    assert_eq!(
        parse_hid_id_uevent(uevent),
        Some((VALVE_VENDOR_ID, SC26_USB_PRODUCT_ID))
    );
    let (vid, pid) = parse_hid_id_uevent("HID_ID=0003:000028DE:00001305\n").unwrap();
    assert_eq!((vid, pid), (VALVE_VENDOR_ID, SC26_NEREID_PRODUCT_ID));
    assert!(is_sc26_hid_ids(
        vid,
        pid,
        0,
        parse_hex_interface("05\n").unwrap()
    ));
    assert_eq!(parse_hid_id_uevent("HID_NAME=NoId\n"), None);
    assert_eq!(parse_hex_interface("02\n"), Some(2));
    assert_eq!(parse_hex_interface("0a"), Some(10));
    assert_eq!(parse_hex_interface(""), None);
    assert_eq!(linux_hidiocsfeature(65), 0xC041_4806);
    assert_eq!(linux_hidiocgfeature(65), 0xC041_4807);
}

/// The report descriptor of a Steam Controller (2026) on its cable (`28de:1302`, firmware
/// `0x0307`), 372 bytes from its one USB interface, number 0: a mouse, a keyboard and the vendor
/// collection. Captured for `Nonary/libvirtualgamepad` (`captures/sc26-report-descriptor-1.hex`).
const WIRED_REPORT_DESCRIPTOR_HEX: &str = concat!(
    "05010902a10185400901a10005091901290215002501750195028102750695018101050109300931",
    "1581257f750895028106950109388106050c0a380295018106c0c005010906a1018541050719e029",
    "e71500250175019508810281011900296515002565750895068100c00600ff0901a1018542150026",
    "ff0075089535094281028544150026ff0075089505094481028579150026ff007508950109798102",
    "8543150026ff007508950e09438102857b150026ff007508950c097b81028545150026ff00750895",
    "2d094581028580150026ff0075089509098091028581150026ff0075089507098191028582150026",
    "ff0075089503098291028583150026ff0075089509098391028584150026ff007508950809849102",
    "8585150026ff0075089503098591028586150026ff0075089503098691028587150026ff00750895",
    "3f098791028589150026ff007508953f098991028588150026ff007508953f098891028501953f09",
    "01b1028502953f0901b102c0",
);

fn hex_bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn report_descriptor_scan_finds_only_a_top_level_vendor_collection() {
    let wired = hex_bytes(WIRED_REPORT_DESCRIPTOR_HEX);
    assert_eq!(wired.len(), 372);
    assert!(report_descriptor_has_vendor_collection(&wired));
    assert_eq!(
        linux_hidraw_usage_page(Some(&wired)),
        Some(HID_VENDOR_USAGE_PAGE)
    );

    // Its mouse and keyboard collections alone (the first 108 bytes) are not the controller.
    assert!(!report_descriptor_has_vendor_collection(&wired[..108]));
    assert_eq!(linux_hidraw_usage_page(Some(&wired[..108])), None);
    // Cut off inside the vendor collection's Usage Page item: nothing found, nothing read past
    // the end.
    assert!(!report_descriptor_has_vendor_collection(&wired[..110]));
    assert!(report_descriptor_has_vendor_collection(&wired[..115]));
    for len in 0..wired.len() {
        let _ = report_descriptor_has_vendor_collection(&wired[..len]);
    }

    // A vendor page inside a keyboard collection does not make the node a controller.
    let nested = [
        0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, // Generic Desktop, Keyboard, Collection
        0x06, 0x00, 0xFF, 0x09, 0x01, 0xA1, 0x00, // Vendor 0xFF00, Usage 1, Collection
        0xC0, 0xC0,
    ];
    assert!(!report_descriptor_has_vendor_collection(&nested));
    // After that collection closes, the page still in effect makes the next one a vendor one.
    let mut then_top_level = nested.to_vec();
    then_top_level.extend_from_slice(&[0x09, 0x01, 0xA1, 0x01, 0xC0]);
    assert!(report_descriptor_has_vendor_collection(&then_top_level));

    // Pop brings back the page that Push saved.
    let popped = [
        0x05, 0x01, 0xA4, // Generic Desktop, Push
        0x06, 0x00, 0xFF, 0xB4, // Vendor 0xFF00, Pop
        0x09, 0x02, 0xA1, 0x01, 0xC0, // Mouse, Collection
    ];
    assert!(!report_descriptor_has_vendor_collection(&popped));
    // A four-byte Usage names its own page; a long item is stepped over.
    let extended = [
        0x05, 0x01, // Generic Desktop
        0xFE, 0x02, 0x10, 0xA1, 0x01, // long item whose data looks like a Collection
        0x0B, 0x01, 0x00, 0x00, 0xFF, 0xA1, 0x01, 0xC0, // Usage 0xFF00:1, Collection
    ];
    assert!(report_descriptor_has_vendor_collection(&extended));
    // Only the first Usage before a Collection names it.
    let second_usage = [
        0x05, 0x01, 0x09, 0x02, // Generic Desktop, Mouse
        0x0B, 0x01, 0x00, 0x00, 0xFF, 0xA1, 0x01, 0xC0, // Usage 0xFF00:1, Collection
    ];
    assert!(!report_descriptor_has_vendor_collection(&second_usage));
    // Changing the page after the mouse Usage cannot turn it into a vendor Usage.
    assert!(!report_descriptor_has_vendor_collection(&[
        0x05, 0x01, 0x09, 0x02, 0x06, 0x00, 0xFF, 0xA1, 0x01, 0xC0,
    ]));

    assert!(!report_descriptor_has_vendor_collection(&[]));
    assert_eq!(linux_hidraw_usage_page(None), Some(0));
    assert_eq!(linux_hidraw_usage_page(Some(&[])), Some(0));
}

#[cfg(target_os = "linux")]
#[test]
fn linux_accepts_a_wired_controller_on_its_only_interface() {
    const WIRED: u16 = SC26_USB_PRODUCT_ID;
    const BLE: u16 = 0x1303;
    const PUCK: u16 = SC26_PUCK_PRODUCT_ID;
    let linux = |pid: u16, usage_page: u16, interface_number: i32| {
        is_sc26_hid_ids_for_os(VALVE_VENDOR_ID, pid, usage_page, interface_number, false)
    };
    let macos = |pid: u16, usage_page: u16, interface_number: i32| {
        is_sc26_hid_ids_for_os(VALVE_VENDOR_ID, pid, usage_page, interface_number, true)
    };
    let wired_descriptor = hex_bytes(WIRED_REPORT_DESCRIPTOR_HEX);
    let read = linux_hidraw_usage_page(Some(&wired_descriptor)).unwrap();
    let unread = linux_hidraw_usage_page(None).unwrap();
    // A keyboard-only node: read, and not the controller.
    let keyboard = linux_hidraw_usage_page(Some(&wired_descriptor[67..108]));
    assert_eq!((read, unread, keyboard), (HID_VENDOR_USAGE_PAGE, 0, None));
    assert!(!keyboard.is_some_and(|page| linux(WIRED, page, 0)));
    assert!(!macos(WIRED, unread, 0));

    // The controller on its cable has one interface, number 0.
    assert!(linux(WIRED, read, 0));
    assert!(linux(WIRED, unread, 0));
    assert!(linux(WIRED, unread, -1));
    assert!(!linux(WIRED, unread, 1));
    // What was accepted before still is.
    assert!(linux(WIRED, unread, 2));

    // A puck's interfaces 0 and 1 are not controllers, 2 to 5 are.
    for interface_number in [-1, 0, 1] {
        assert!(!linux(PUCK, unread, interface_number));
        assert!(!keyboard.is_some_and(|page| linux(PUCK, page, interface_number)));
    }
    for interface_number in 2..=5 {
        assert!(linux(PUCK, unread, interface_number));
        assert!(linux(PUCK, read, interface_number));
    }

    // Bluetooth is as before: one node without a USB interface.
    assert!(linux(BLE, unread, -1));
    assert!(linux(BLE, unread, 0));
    assert!(!linux(BLE, unread, 1));
    assert!(linux(BLE, read, -1));

    // Windows and macOS name each collection's page: only the vendor one is the controller.
    for interface_number in [-1, 0, 2] {
        assert!(linux(WIRED, HID_VENDOR_USAGE_PAGE, interface_number));
        assert!(macos(WIRED, HID_VENDOR_USAGE_PAGE, interface_number));
        assert!(!linux(WIRED, 0x0001, interface_number));
        assert!(!macos(WIRED, 0x0001, interface_number));
        assert!(!linux(PUCK, 0x0001, interface_number));
        assert!(!macos(PUCK, 0x0001, interface_number));
    }
    assert!(!linux(BLE, 0x0001, -1));
    assert!(macos(BLE, 0x0001, -1));
    // Other Valve devices never match.
    assert!(!linux(0x1205, unread, 0));
    assert!(!linux(0x1205, read, 0));
}

#[cfg(target_os = "linux")]
#[test]
fn linux_wired_controller_on_interface_0_opens_as_one_controller() {
    let wired_descriptor = hex_bytes(WIRED_REPORT_DESCRIPTOR_HEX);
    for usage_page in [
        linux_hidraw_usage_page(Some(&wired_descriptor)).unwrap(),
        linux_hidraw_usage_page(None).unwrap(),
    ] {
        let state = Arc::new(Mutex::new(MockState {
            devices: vec![HidDeviceInfo {
                path: "/dev/hidraw3".into(),
                vid: VALVE_VENDOR_ID,
                pid: SC26_USB_PRODUCT_ID,
                usage_page,
                interface_number: 0,
                busid: Some("1-5".into()),
            }],
            ..Default::default()
        }));
        let registry = Registry::new();
        let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state.clone())));
        let _ = mgr.scan(&registry, &[], false, 16, true);
        assert_eq!(
            (mgr.open_count(), mgr.count()),
            (1, 1),
            "usage page {usage_page:#06x}"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn interface_0_without_a_usage_page_is_the_last_choice_on_a_wired_controller() {
    let node = |path: &str, usage_page: u16, interface_number: i32| HidDeviceInfo {
        path: path.into(),
        vid: VALVE_VENDOR_ID,
        pid: SC26_USB_PRODUCT_ID,
        usage_page,
        interface_number,
        busid: Some("1-5".into()),
    };
    let chosen = |devices: &[HidDeviceInfo]| -> Vec<String> {
        select_sc26_interfaces(devices.to_vec())
            .into_iter()
            .map(|d| d.path)
            .collect()
    };
    // Alone, it is the controller.
    assert_eq!(chosen(&[node("/dev/hidraw0", 0, 0)]), ["/dev/hidraw0"]);
    // A node that was chosen before interface 0 counted stays chosen, in either order.
    let numbered = [node("/dev/hidraw0", 0, 0), node("/dev/hidraw2", 0, 2)];
    assert_eq!(chosen(&numbered), ["/dev/hidraw2"]);
    let reversed = [node("/dev/hidraw2", 0, 2), node("/dev/hidraw0", 0, 0)];
    assert_eq!(chosen(&reversed), ["/dev/hidraw2"]);
    let vendor = [
        node("/dev/hidraw0", 0, 0),
        node("/dev/hidraw2", HID_VENDOR_USAGE_PAGE, 2),
    ];
    assert_eq!(chosen(&vendor), ["/dev/hidraw2"]);
    // Interface 0 with the vendor collection read from its descriptor is no last choice.
    let read = [
        node("/dev/hidraw0", HID_VENDOR_USAGE_PAGE, 0),
        node("/dev/hidraw2", 0, 2),
    ];
    assert_eq!(chosen(&read), ["/dev/hidraw0"]);
}

#[test]
fn assign_slots_avoids_sdl_collisions_and_enforces_host_limit() {
    let state = Arc::new(Mutex::new(MockState {
        devices: (0..3)
            .map(|i| HidDeviceInfo {
                path: format!("/dev/hidraw-sc26-{i}"),
                vid: VALVE_VENDOR_ID,
                pid: SC26_USB_PRODUCT_ID,
                usage_page: HID_VENDOR_USAGE_PAGE,
                interface_number: 2,
                busid: Some(format!("1-{i}")),
            })
            .collect(),
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state)));
    let _ = mgr.scan(&registry, &[], false, 16, false);
    assert_eq!(mgr.count(), 3);
    assert_eq!(mgr.used_indices().collect::<Vec<_>>(), vec![0, 1, 2]);

    // SDL already owns slots 0 and 1; host limit is 4. SC26 controllers at 0 and 1 must move
    // into free slot 3 (slot 2 stays held by SC26 #2), leaving the third refused.
    let mut sdl_taken = [false; MAX_PADS];
    sdl_taken[0] = true;
    sdl_taken[1] = true;
    mgr.assign_slots(&sdl_taken, false, 4);

    let accepted: Vec<u8> = mgr
        .controllers
        .iter()
        .filter(|c| !c.refused)
        .map(|c| c.sent_as)
        .collect();
    assert_eq!(accepted.len(), 2);
    assert!(accepted.contains(&2));
    assert!(accepted.contains(&3));
    assert_eq!(mgr.refused_count(), 1);
    assert_eq!(mgr.active_mask(), (1 << 2) | (1 << 3));

    // Lowering host limit to 2 when SDL holds 0 and 1 refuses all SC26 controllers.
    mgr.assign_slots(&sdl_taken, false, 2);
    assert_eq!(mgr.refused_count(), 3);
    assert_eq!(mgr.active_mask(), 0);
}

#[test]
fn assign_slots_gives_distinct_local_indices_to_multiple_over_limit_refused_pads() {
    use nightjar_policy::sc26_hid::{WIRELESS_EVENT_CONNECT, WIRELESS_EVENT_REPORT_ID};

    let state = Arc::new(Mutex::new(MockState {
        devices: vec![
            HidDeviceInfo {
                path: "/dev/hidraw-puck-0".into(),
                vid: VALVE_VENDOR_ID,
                pid: SC26_PUCK_PRODUCT_ID,
                usage_page: HID_VENDOR_USAGE_PAGE,
                interface_number: 2,
                busid: Some("1-20".into()),
            },
            HidDeviceInfo {
                path: "/dev/hidraw-puck-1".into(),
                vid: VALVE_VENDOR_ID,
                pid: SC26_PUCK_PRODUCT_ID,
                usage_page: HID_VENDOR_USAGE_PAGE,
                interface_number: 2,
                busid: Some("1-21".into()),
            },
        ],
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state.clone())));
    let _ = mgr.scan(&registry, &[], false, 1, false);
    assert_eq!(mgr.open_count(), 2);
    assert_eq!(mgr.count(), 0);

    // SDL already owns slot 0 and host limit is 1, so any linking SC26 is over-limit (refused).
    let mut sdl_taken = [false; MAX_PADS];
    sdl_taken[0] = true;
    mgr.assign_slots(&sdl_taken, false, 1);

    // Link puck #0 first while over-limit -> gets synthetic local index 1.
    mgr.controllers[0].linked = true;
    mgr.assign_slots(&sdl_taken, false, 1);
    assert!(mgr.controllers[0].refused);
    assert_eq!(mgr.controllers[0].index, 1);

    // Link puck #1 while over-limit -> must get a distinct synthetic local index (2), not collide on 1.
    state
        .lock()
        .unwrap()
        .in_reports
        .push_back(vec![WIRELESS_EVENT_REPORT_ID, WIRELESS_EVENT_CONNECT]);
    mgr.controllers[1].linked = true;
    mgr.assign_slots(&sdl_taken, false, 1);

    assert!(mgr.controllers[0].refused);
    assert!(mgr.controllers[1].refused);
    assert_eq!(mgr.refused_count(), 2);
    assert_eq!(mgr.active_mask(), 0);
    assert_ne!(
        mgr.controllers[0].index, mgr.controllers[1].index,
        "multiple over-limit refused SC26 pads must never collide on synthetic local indices"
    );
    assert_eq!(mgr.controllers[0].index, 1);
    assert_eq!(mgr.controllers[1].index, 2);

    // When SDL releases slot 0, the first refused pad promotes into slot 0 and the second keeps a distinct refused index.
    sdl_taken[0] = false;
    mgr.assign_slots(&sdl_taken, false, 1);
    assert!(!mgr.controllers[0].refused);
    assert_eq!(mgr.controllers[0].index, 0);
    assert!(mgr.controllers[1].refused);
    assert_eq!(mgr.controllers[1].index, 2);
    assert_eq!(mgr.active_mask(), 1 << 0);
}

#[test]
fn idle_puck_stays_open_without_slot_until_controller_links_and_handles_disconnect() {
    use nightjar_policy::sc26_hid::{
        INPUT_REPORT_WIRELESS_ID, INPUT_REPORT_WIRELESS_SIZE, WIRELESS_EVENT_ALT_REPORT_ID,
        WIRELESS_EVENT_CONNECT, WIRELESS_EVENT_DISCONNECT, WIRELESS_EVENT_REPORT_ID,
    };

    let state = Arc::new(Mutex::new(MockState {
        devices: vec![sc26_info(SC26_PUCK_PRODUCT_ID, "1-10")],
        fw_build_time: 0x6A4D_85E3,
        unit_serial: "PUCK10",
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state.clone())));
    let mut q = sunshine_queue();

    // Idle puck alone: handle stays open, no probes sent, zero slots/masks/arrivals.
    assert!(mgr.scan(&registry, &[], false, 16, true).is_empty());
    assert_eq!(mgr.open_count(), 1);
    assert_eq!(mgr.count(), 0);
    assert_eq!(mgr.launch_mask(), 0);
    assert_eq!(mgr.active_mask(), 0);
    assert!(mgr.used_indices().next().is_none());
    assert!(mgr.pad_entries().is_empty());
    assert!(!mgr.has_unannounced());
    assert!(
        state.lock().unwrap().sent_features.is_empty(),
        "idle puck must not send lizard-disable or attribute probes before a controller links"
    );
    mgr.announce_all(mgr.active_mask(), true, &mut q);
    assert!(
        drain(&mut q).is_empty(),
        "idle puck must announce 0 controllers"
    );

    // Stray battery report or disconnect event while idle must keep puck idle and silent.
    let mut batt = vec![0u8; BATTERY_REPORT_SIZE];
    batt[0] = BATTERY_REPORT_ID;
    batt[1] = CHARGE_CHARGING;
    batt[2] = 50;
    {
        let mut st = state.lock().unwrap();
        st.in_reports.push_back(batt);
        st.in_reports
            .push_back(vec![WIRELESS_EVENT_REPORT_ID, WIRELESS_EVENT_DISCONNECT]);
    }
    let idle_drained = mgr.drain_reports(true);
    assert!(idle_drained.is_empty());
    assert!(!idle_drained.linked_any);
    assert_eq!(mgr.count(), 0);
    assert_eq!(mgr.open_count(), 1);
    assert_eq!(state.lock().unwrap().close_count, 0);

    // Real gamepad already owns slot 0 (`sdl_taken[0] == true`): controller links on the open
    // puck via wireless 0x45 input report -> takes next free slot (slot 1) and probes/announces.
    let mut sdl_taken = [false; MAX_PADS];
    sdl_taken[0] = true;
    mgr.assign_slots(&sdl_taken, false, 16);
    assert_eq!(mgr.active_mask(), 0);

    let mut r45 = vec![0u8; INPUT_REPORT_WIRELESS_SIZE];
    r45[0] = INPUT_REPORT_WIRELESS_ID;
    r45[2..6].copy_from_slice(&sc26_btn::A.to_le_bytes());
    state.lock().unwrap().in_reports.push_back(r45.clone());
    let linked_drained = mgr.drain_reports(true);
    assert!(linked_drained.linked_any);
    assert_eq!(mgr.count(), 1);
    assert_eq!(mgr.used_indices().collect::<Vec<_>>(), vec![1]);
    assert_eq!(mgr.active_mask(), 1 << 1);
    assert_eq!(mgr.launch_mask(), 1 << 1);
    assert!(mgr.has_unannounced());

    mgr.announce_new(0x3, true, &mut q);
    let announced = drain(&mut q);
    let id = ControllerIdentity::decode(&announced[0]).expect("puck identity");
    assert_eq!(
        (id.controller, id.vendor, id.product),
        (1, VALVE_VENDOR_ID, SC26_PUCK_PRODUCT_ID)
    );
    let attrs = SteamAttributes::decode(&announced[1]).expect("puck attributes on link");
    assert_eq!(attrs.controller, 1);
    assert_eq!(attrs.transport, LI_SCATTR_TRANSPORT_PUCK);
    assert_eq!(&attrs.unit_serial[..6], b"PUCK10");
    assert_eq!(pkt_magic(&announced[2]), magic::CONTROLLER_ARRIVAL);
    assert_eq!(announced[2][8], 1);
    assert_eq!(announced[2][9], LI_CTYPE_STEAM);

    // Wireless disconnect event (0x46, 1) unlinks the controller and emits removal for slot 1
    // while keeping the USB puck HID handle open.
    state
        .lock()
        .unwrap()
        .in_reports
        .push_back(vec![WIRELESS_EVENT_REPORT_ID, WIRELESS_EVENT_DISCONNECT]);
    let unlinked = mgr.drain_reports(true);
    assert_eq!(unlinked.removed_slots, vec![1]);
    assert_eq!(mgr.count(), 0);
    assert_eq!(mgr.open_count(), 1, "puck HID handle must stay open");
    assert_eq!(mgr.active_mask(), 0);
    assert_eq!(mgr.launch_mask(), 0);
    assert_eq!(state.lock().unwrap().close_count, 0);

    // Controller powers back on (0x79, 2): re-links, gets next free slot, and announces cleanly.
    state
        .lock()
        .unwrap()
        .in_reports
        .push_back(vec![WIRELESS_EVENT_ALT_REPORT_ID, WIRELESS_EVENT_CONNECT]);
    let relinked = mgr.drain_reports(true);
    assert!(relinked.linked_any);
    assert_eq!(mgr.count(), 1);
    assert_eq!(mgr.active_mask(), 1 << 1);
    assert!(mgr.has_unannounced());
    mgr.announce_new(0x3, true, &mut q);
    let reannounced = drain(&mut q);
    assert!(
        reannounced
            .iter()
            .any(|p| pkt_magic(p) == magic::CONTROLLER_ARRIVAL
                && p[8] == 1
                && p[9] == LI_CTYPE_STEAM)
    );
}

#[test]
fn worker_idle_puck_links_on_input_and_unlinks_without_closing_handle() {
    check_worker_link(SC26_PUCK_PRODUCT_ID);
}

#[test]
fn nereid_worker_waits_for_a_controller_and_keeps_the_receiver_on_disconnect() {
    check_worker_link(SC26_NEREID_PRODUCT_ID);
}

fn check_worker_link(pid: u16) {
    use nightjar_policy::sc26_hid::{WIRELESS_EVENT_DISCONNECT, WIRELESS_EVENT_REPORT_ID};

    let state = Arc::new(Mutex::new(MockState {
        devices: vec![sc26_info(pid, "1-11")],
        fw_build_time: 0x6A4D_85E3,
        unit_serial: "PUCK11",
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_worker_backend_intervals(
        Arc::new(MockBackend(Arc::clone(&state))),
        Duration::from_millis(15),
        Duration::from_secs(60),
    );
    let mut q = sunshine_queue();

    // Wait for worker to open the idle puck handle.
    let deadline = Instant::now() + Duration::from_secs(2);
    while mgr.open_count() < 1 {
        assert!(Instant::now() < deadline, "worker did not open idle puck");
        let _ = mgr.scan(&registry, &[0], false, 16, false);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        mgr.count(),
        0,
        "idle puck must not count as a linked controller"
    );
    assert_eq!(mgr.launch_mask(), 0);
    assert_eq!(mgr.active_mask(), 0);
    mgr.announce_all(mgr.active_mask(), true, &mut q);
    assert!(drain(&mut q).is_empty());

    // Deliver a wireless input report: worker probes off main thread and manager assigns slot 1.
    state
        .lock()
        .unwrap()
        .in_reports
        .push_back(state_report(pid, sc26_btn::B));

    let deadline = Instant::now() + Duration::from_secs(2);
    while mgr.count() < 1 {
        assert!(
            Instant::now() < deadline,
            "puck did not link on input report"
        );
        let _ = mgr.scan(&registry, &[0], false, 16, false);
        let _ = mgr.drain_reports(true);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(mgr.active_mask(), 1 << 1);
    mgr.announce_new(0x3, true, &mut q);
    let pkts = drain(&mut q);
    let attrs = SteamAttributes::decode(&pkts[1]).expect("worker puck attributes");
    assert_eq!(attrs.controller, 1);
    assert_eq!(attrs.transport, LI_SCATTR_TRANSPORT_PUCK);

    // Wireless disconnect unlinks while keeping the worker's HID handle open.
    state
        .lock()
        .unwrap()
        .in_reports
        .push_back(vec![WIRELESS_EVENT_REPORT_ID, WIRELESS_EVENT_DISCONNECT]);
    let mut removed = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(2);
    while removed.is_empty() {
        assert!(
            Instant::now() < deadline,
            "puck did not unlink on 0x46 disconnect"
        );
        let _ = mgr.scan(&registry, &[0], false, 16, false);
        let drained = mgr.drain_reports(true);
        removed.extend(drained.removed_slots);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(removed, vec![1]);
    assert_eq!(mgr.count(), 0);
    assert_eq!(mgr.open_count(), 1);
    assert_eq!(state.lock().unwrap().close_count, 0);

    // A compact 0x42 is also a state report. It must restore the link on this same handle.
    let mut compact = state_report(pid, sc26_btn::L4);
    compact[0] = INPUT_REPORT_ID;
    state.lock().unwrap().in_reports.push_back(compact);
    let deadline = Instant::now() + Duration::from_secs(2);
    while mgr.count() == 0 {
        assert!(Instant::now() < deadline, "no link on compact state");
        let _ = mgr.scan(&registry, &[0], false, 16, false);
        let _ = mgr.drain_reports(true);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(mgr.active_mask(), 1 << 1);
    assert_eq!(state.lock().unwrap().open_count, 1);
    mgr.shutdown();
}

/// A state report with `buttons` held, as it comes over the connection of product `pid`.
fn state_report(pid: u16, buttons: u32) -> Vec<u8> {
    use nightjar_policy::sc26_hid::{INPUT_REPORT_WIRELESS_ID, INPUT_REPORT_WIRELESS_SIZE};

    let mut report = if pid == SC26_USB_PRODUCT_ID {
        idle_state_report()
    } else {
        let mut report = vec![0u8; INPUT_REPORT_WIRELESS_SIZE];
        report[0] = INPUT_REPORT_WIRELESS_ID;
        report
    };
    report[2..6].copy_from_slice(&buttons.to_le_bytes());
    // Where the finger is on the left pad, for a report that says it is touched.
    report[22..24].copy_from_slice(&20000u16.to_le_bytes());
    report
}

/// The time the shared rule gives a silent controller.
fn state_silence_of_the_rule() -> Duration {
    Duration::from_millis(u64::from(
        nightjar_policy::sc26_hid::STATE_SILENCE_TIMEOUT_MS,
    ))
}

#[test]
fn a_controller_that_stops_reporting_is_released_and_announced_again_when_it_reports() {
    use nightjar_policy::sc26_hid::SC26_BLE_PRODUCT_ID;
    use rubylight_protocol::steam_controller::LI_SCATTR_TRANSPORT_BLE;

    assert_eq!(state_silence_of_the_rule(), Duration::from_secs(3));
    for (pid, transport) in [
        (SC26_USB_PRODUCT_ID, LI_SCATTR_TRANSPORT_USB),
        (SC26_BLE_PRODUCT_ID, LI_SCATTR_TRANSPORT_BLE),
        (SC26_PUCK_PRODUCT_ID, LI_SCATTR_TRANSPORT_PUCK),
        (SC26_NEREID_PRODUCT_ID, LI_SCATTR_TRANSPORT_PUCK),
    ] {
        let state = Arc::new(Mutex::new(MockState {
            devices: vec![sc26_info(pid, "1-20")],
            fw_build_time: 0x6A4D_85E3,
            unit_serial: "QUIET1",
            ..Default::default()
        }));
        let push = |report: Vec<u8>| state.lock().unwrap().in_reports.push_back(report);
        let registry = Registry::new();
        let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state.clone())));
        let mut q = sunshine_queue();
        mgr.scan(&registry, &[], false, 16, true);
        let mut now = Instant::now();

        // Its state reports arrive: it is announced, then A is held and a finger is on the left
        // pad.
        push(state_report(pid, 0));
        let _ = mgr.drain_reports_at(true, now);
        assert_eq!(mgr.count(), 1, "{pid:#06x}");
        mgr.announce_new(mgr.active_mask(), true, &mut q);
        let held = sc26_btn::A | sc26_btn::LEFT_PAD_TOUCH;
        now += Duration::from_millis(4);
        push(state_report(pid, held));
        let first = mgr.drain_reports_at(true, now);
        Sc26Manager::flush_drained(first, mgr.active_mask(), true, &mut q);
        let pkts = drain(&mut q);
        assert!(
            pkts.iter()
                .any(|p| pkt_magic(p) == magic::CONTROLLER_ARRIVAL && p[8] == 0),
            "{pid:#06x}"
        );
        assert!(
            pkts.iter()
                .any(|p| pkt_magic(p) == magic::CONTROLLER_TOUCH && p[8] == 0),
            "{pid:#06x}: the finger reached the PC"
        );

        // Ten seconds and more of a stream that is read at an uneven pace: it stays.
        for step in 0..100 {
            now += Duration::from_millis(if step % 10 == 0 { 900 } else { 40 });
            push(state_report(pid, held));
            let drained = mgr.drain_reports_at(true, now);
            assert!(drained.removed_slots.is_empty(), "{pid:#06x} step {step}");
            assert!(!drained.linked_any, "{pid:#06x} step {step}");
            assert_eq!(mgr.count(), 1, "{pid:#06x} step {step}");
        }

        // The reports stop, and nothing says why. Until three seconds have passed it stays.
        for wait_ms in [1000, 1000, 999] {
            now += Duration::from_millis(wait_ms);
            let drained = mgr.drain_reports_at(true, now);
            assert!(drained.removed_slots.is_empty(), "{pid:#06x}");
            assert_eq!(mgr.count(), 1, "{pid:#06x}");
        }
        // Then it is released as if unplugged: its slot is free, its finger is lifted, and the
        // handle stays open for its next report.
        now += Duration::from_millis(1);
        let released = mgr.drain_reports_at(true, now);
        assert_eq!(released.removed_slots, vec![0], "{pid:#06x}");
        assert!(
            released
                .cancelled_touches
                .iter()
                .any(|(slot, _)| *slot == 0),
            "{pid:#06x}: the finger on the pad is lifted"
        );
        assert_eq!(mgr.count(), 0, "{pid:#06x}");
        assert_eq!(mgr.active_mask(), 0, "{pid:#06x}");
        assert_eq!(mgr.launch_mask(), 0, "{pid:#06x}");
        assert!(mgr.used_indices().next().is_none(), "{pid:#06x}");
        assert_eq!(mgr.open_count(), 1, "{pid:#06x}");
        assert_eq!(state.lock().unwrap().close_count, 0, "{pid:#06x}");
        assert_eq!(
            Sc26Manager::flush_drained(released, mgr.active_mask(), true, &mut q),
            vec![0],
            "{pid:#06x}"
        );
        let _ = drain(&mut q);

        // An open handle without a controller needs no watchdog traffic.
        let features_before = state.lock().unwrap().sent_features.len();
        now += Duration::from_secs(600);
        let quiet = mgr.drain_reports_at(true, now);
        assert!(quiet.is_empty(), "{pid:#06x}");
        assert!(quiet.removed_slots.is_empty(), "{pid:#06x}");
        assert!(!mgr.has_unannounced(), "{pid:#06x}");
        assert_eq!(state.lock().unwrap().sent_features.len(), features_before);

        // Its next state report brings it back the way a new controller arrives: set up again,
        // then identity, attributes and arrival.
        now += Duration::from_millis(4);
        push(state_report(pid, sc26_btn::B));
        let back = mgr.drain_reports_at(true, now);
        assert!(back.linked_any, "{pid:#06x}");
        assert_eq!(mgr.count(), 1, "{pid:#06x}");
        assert_eq!(mgr.active_mask(), 1, "{pid:#06x}");
        assert!(mgr.has_unannounced(), "{pid:#06x}");
        assert!(
            state.lock().unwrap().sent_features[features_before..]
                .iter()
                .any(|f| f.len() >= 4 && f[1] == 0x87 && f[3] == SETTING_LIZARD_MODE),
            "{pid:#06x}: lizard mode is turned off again"
        );
        mgr.announce_new(mgr.active_mask(), true, &mut q);
        let pkts = drain(&mut q);
        let id = ControllerIdentity::decode(&pkts[0]).expect("identity first");
        assert_eq!(
            (id.controller, id.vendor, id.product),
            (0, VALVE_VENDOR_ID, pid)
        );
        let attrs = SteamAttributes::decode(&pkts[1]).expect("attributes before the arrival");
        assert_eq!(attrs.transport, transport, "{pid:#06x}");
        assert_eq!(&attrs.unit_serial[..6], b"QUIET1", "{pid:#06x}");
        assert_eq!(pkt_magic(&pkts[2]), magic::CONTROLLER_ARRIVAL, "{pid:#06x}");
        assert_eq!((pkts[2][8], pkts[2][9]), (0, LI_CTYPE_STEAM), "{pid:#06x}");
    }
}

#[test]
fn one_late_read_does_not_release_a_controller() {
    let state = Arc::new(Mutex::new(MockState {
        devices: vec![sc26_info(SC26_USB_PRODUCT_ID, "1-21")],
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state.clone())));
    mgr.scan(&registry, &[], false, 16, true);
    assert_eq!(mgr.count(), 1);
    let mut now = Instant::now();
    // Start the simulated clock with a real report, excluding time spent opening the handle.
    state
        .lock()
        .unwrap()
        .in_reports
        .push_back(idle_state_report());
    let _ = mgr.drain_reports_at(true, now);

    // Nothing was read for a minute: the computer slept, or the app stood still. That read
    // counts as half of the three seconds at most, however late it is.
    now += Duration::from_secs(60);
    assert!(mgr.drain_reports_at(true, now).removed_slots.is_empty());
    now += Duration::from_millis(1499);
    let _ = mgr.drain_reports_at(true, now);
    assert_eq!(mgr.count(), 1);

    // A state report starts the count again.
    now += Duration::from_millis(4);
    state
        .lock()
        .unwrap()
        .in_reports
        .push_back(state_report(SC26_USB_PRODUCT_ID, sc26_btn::A));
    let _ = mgr.drain_reports_at(true, now);
    for wait_ms in [1500, 1499] {
        now += Duration::from_millis(wait_ms);
        let _ = mgr.drain_reports_at(true, now);
        assert_eq!(mgr.count(), 1);
    }
    now += Duration::from_millis(1);
    let _ = mgr.drain_reports_at(true, now);
    assert_eq!(mgr.count(), 0);
    assert_eq!(mgr.open_count(), 1);
}

#[test]
fn a_puck_still_says_at_once_that_its_controller_left_or_came_back() {
    use nightjar_policy::sc26_hid::{
        WIRELESS_EVENT_ALT_REPORT_ID, WIRELESS_EVENT_CONNECT, WIRELESS_EVENT_DISCONNECT,
        WIRELESS_EVENT_REPORT_ID,
    };

    let state = Arc::new(Mutex::new(MockState {
        devices: vec![sc26_info(SC26_PUCK_PRODUCT_ID, "1-22")],
        ..Default::default()
    }));
    let push = |report: Vec<u8>| state.lock().unwrap().in_reports.push_back(report);
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state.clone())));
    let mut q = sunshine_queue();
    mgr.scan(&registry, &[], false, 16, true);
    let now = Instant::now();

    push(state_report(SC26_PUCK_PRODUCT_ID, sc26_btn::A));
    let _ = mgr.drain_reports_at(true, now);
    assert_eq!(mgr.count(), 1);
    mgr.announce_new(mgr.active_mask(), true, &mut q);

    // No time passes at all between the reads.
    for event_report in [WIRELESS_EVENT_REPORT_ID, WIRELESS_EVENT_ALT_REPORT_ID] {
        push(vec![event_report, WIRELESS_EVENT_DISCONNECT]);
        let left = mgr.drain_reports_at(true, now);
        assert_eq!(left.removed_slots, vec![0], "{event_report:#04x}");
        assert_eq!(mgr.count(), 0, "{event_report:#04x}");

        push(vec![event_report, WIRELESS_EVENT_CONNECT]);
        let back = mgr.drain_reports_at(true, now);
        assert!(back.linked_any, "{event_report:#04x}");
        assert_eq!(mgr.count(), 1, "{event_report:#04x}");
        mgr.announce_new(mgr.active_mask(), true, &mut q);
    }

    // A stalled poll may read held buttons, a disconnect and a new connection
    // all together. No stale presses or contacts may reach the new occupant.
    push(state_report(
        SC26_PUCK_PRODUCT_ID,
        sc26_btn::A | sc26_btn::LEFT_PAD_TOUCH,
    ));
    let held = mgr.drain_reports_at(true, now);
    Sc26Manager::flush_drained(held, mgr.active_mask(), true, &mut q);
    push(state_report(
        SC26_PUCK_PRODUCT_ID,
        sc26_btn::B | sc26_btn::RIGHT_PAD_TOUCH,
    ));
    let mut battery = vec![0; BATTERY_REPORT_SIZE];
    battery[0] = BATTERY_REPORT_ID;
    push(battery);
    push(vec![WIRELESS_EVENT_REPORT_ID, WIRELESS_EVENT_DISCONNECT]);
    push(vec![WIRELESS_EVENT_REPORT_ID, WIRELESS_EVENT_CONNECT]);
    let replaced = mgr.drain_reports_at(true, now);
    assert!(replaced.linked_any);
    assert_eq!(replaced.removed_slots, vec![0]);
    assert!(replaced.events.is_empty());
    assert_eq!(replaced.cancelled_touches.len(), 2);
    assert!(
        replaced
            .cancelled_touches
            .iter()
            .all(|(slot, ev)| *slot == 0
                && ev.event == nightjar_policy::sc26_hid::touch_event::CANCEL_ALL)
    );
    assert_eq!(mgr.controllers()[0].last_input.buttons, 0);
    mgr.announce_new(mgr.active_mask(), true, &mut q);

    // A controller its puck announced, which then never sends a state report, is released too.
    let mut later = now;
    for wait_ms in [1500, 1499] {
        later += Duration::from_millis(wait_ms);
        assert!(mgr.drain_reports_at(true, later).removed_slots.is_empty());
    }
    later += Duration::from_millis(1);
    assert_eq!(mgr.drain_reports_at(true, later).removed_slots, vec![0]);
    assert_eq!(mgr.open_count(), 1);
}

#[test]
fn a_listed_controller_is_not_announced_before_its_first_state_report() {
    use nightjar_policy::sc26_hid::SC26_BLE_PRODUCT_ID;

    // The system lists a paired Bluetooth controller that sleeps, and a handle may open before
    // the controller behind it sends anything.
    for pid in [SC26_USB_PRODUCT_ID, SC26_BLE_PRODUCT_ID] {
        let state = Arc::new(Mutex::new(MockState {
            devices: vec![sc26_info(pid, "1-23")],
            fw_build_time: 0x6A4D_85E3,
            unit_serial: "SLEEP1",
            silent: true,
            ..Default::default()
        }));
        let registry = Registry::new();
        let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state.clone())));
        let mut q = sunshine_queue();
        mgr.scan(&registry, &[], false, 16, true);
        let mut now = Instant::now();
        for _ in 0..4 {
            now += Duration::from_secs(5);
            let drained = mgr.drain_reports_at(true, now);
            assert!(drained.is_empty(), "{pid:#06x}");
            assert!(drained.removed_slots.is_empty(), "{pid:#06x}");
        }
        assert_eq!(mgr.open_count(), 1, "{pid:#06x}");
        assert_eq!(mgr.count(), 0, "{pid:#06x}");
        assert_eq!(mgr.launch_mask(), 0, "{pid:#06x}");
        assert_eq!(mgr.active_mask(), 0, "{pid:#06x}");
        assert!(mgr.pad_entries().is_empty(), "{pid:#06x}");
        assert!(!mgr.has_unannounced(), "{pid:#06x}");
        mgr.announce_all(mgr.active_mask(), true, &mut q);
        assert!(drain(&mut q).is_empty(), "{pid:#06x}");

        state
            .lock()
            .unwrap()
            .in_reports
            .push_back(state_report(pid, sc26_btn::A));
        let woke = mgr.drain_reports_at(true, now);
        assert!(woke.linked_any, "{pid:#06x}");
        assert_eq!(mgr.count(), 1, "{pid:#06x}");
        mgr.announce_new(mgr.active_mask(), true, &mut q);
        let pkts = drain(&mut q);
        let attrs = SteamAttributes::decode(&pkts[1]).expect("attributes before the arrival");
        assert_eq!(&attrs.unit_serial[..6], b"SLEEP1", "{pid:#06x}");
        assert_eq!(pkt_magic(&pkts[2]), magic::CONTROLLER_ARRIVAL, "{pid:#06x}");
    }
}

#[test]
fn streaming_mock_drains_only_reports_that_are_already_waiting() {
    let queued = state_report(SC26_USB_PRODUCT_ID, sc26_btn::A);
    let mut device = MockHidDevice {
        state: Arc::new(Mutex::new(MockState {
            in_reports: VecDeque::from([queued.clone()]),
            streaming_report: Some(idle_state_report()),
            ..Default::default()
        })),
    };
    let mut buf = [0; FEATURE_REPORT_SIZE];
    let len = device.read_timeout(&mut buf, 0).unwrap();
    assert_eq!(&buf[..len], queued);
    assert_eq!(device.read_timeout(&mut buf, 0), Ok(0));
    let len = device.read_timeout(&mut buf, 8).unwrap();
    assert_eq!(&buf[..len], idle_state_report());
    assert_eq!(device.read_timeout(&mut buf, 0), Ok(0));
}

fn first_rumble_refresh_in_time(requested_at: Instant, writes: &[Instant]) -> bool {
    matches!(writes, [first, second, ..]
        if *first >= requested_at && *second <= requested_at + Duration::from_millis(600))
}

#[test]
fn first_rumble_refresh_is_timed_from_the_request() {
    let request = Instant::now();
    let at = |ms| request + Duration::from_millis(ms);
    let on_time = |writes: &[Instant]| first_rumble_refresh_in_time(request, writes);

    // All three sequences span at least 600 ms. Only the first repeats by the deadline.
    assert!(on_time(&[at(10), at(600), at(710)]));
    assert!(!on_time(&[at(10), at(601), at(710)]));
    assert!(!on_time(&[at(10), at(710)]));
}

#[test]
fn worker_releases_a_controller_that_stops_reporting_and_takes_it_back() {
    use nightjar_policy::sc26_hid::{SC26_BLE_PRODUCT_ID, build_rumble_report};
    use rubylight_protocol::steam_controller::LI_SCATTR_TRANSPORT_BLE;

    for (pid, transport) in [
        (SC26_USB_PRODUCT_ID, LI_SCATTR_TRANSPORT_USB),
        (SC26_BLE_PRODUCT_ID, LI_SCATTR_TRANSPORT_BLE),
    ] {
        let state = Arc::new(Mutex::new(MockState {
            devices: vec![sc26_info(pid, "1-24")],
            fw_build_time: 0x6A4D_85E3,
            unit_serial: "QUIET1",
            streaming_report: Some(state_report(pid, 0)),
            ..Default::default()
        }));
        let registry = Registry::new();
        // A short time for the test. The rule's own three seconds are in the tests above.
        let silence = Duration::from_millis(150);
        let mut mgr = Sc26Manager::with_worker_backend_intervals(
            Arc::new(MockBackend(Arc::clone(&state))),
            Duration::from_millis(15),
            Duration::from_secs(60),
        )
        .with_state_silence(silence);
        let mut q = sunshine_queue();
        let mut removed = Vec::new();
        let poll = |mgr: &mut Sc26Manager, removed: &mut Vec<u8>| {
            let _ = mgr.scan(&registry, &[], false, 16, false);
            removed.extend(mgr.drain_reports(true).removed_slots);
            std::thread::sleep(Duration::from_millis(5));
        };
        let check_arrival = |q: &mut InputQueue, serial: &[u8]| {
            let pkts = drain(q);
            let attrs = SteamAttributes::decode(&pkts[1]).expect("attributes before the arrival");
            assert_eq!(attrs.transport, transport, "{pid:#06x}");
            assert_eq!(&attrs.unit_serial[..serial.len()], serial, "{pid:#06x}");
            assert_eq!(pkt_magic(&pkts[2]), magic::CONTROLLER_ARRIVAL, "{pid:#06x}");
        };

        let deadline = Instant::now() + Duration::from_secs(2);
        while mgr.count() < 1 {
            assert!(Instant::now() < deadline, "{pid:#06x}: not linked");
            poll(&mut mgr, &mut removed);
        }
        mgr.announce_all(mgr.active_mask(), true, &mut q);
        check_arrival(&mut q, b"QUIET1");
        let requested_at = Instant::now();
        mgr.rumble(Some(0), 0x4000, 0x4000);

        // Observe actual writes across four silence intervals. A delayed test thread
        // cannot count time spent waiting for the worker as time spent rumbling.
        let deadline = Instant::now() + Duration::from_secs(2);
        while !matches!(
            state.lock().unwrap().written_at.as_slice(),
            [first, .., last] if *last - *first >= silence * 4
        ) {
            assert!(
                Instant::now() < deadline,
                "{pid:#06x}: rumble did not repeat"
            );
            poll(&mut mgr, &mut removed);
        }
        assert!(removed.is_empty(), "{pid:#06x}");
        assert_eq!(mgr.count(), 1, "{pid:#06x}");
        let on = build_rumble_report(0x4000, 0x4000);
        {
            let st = state.lock().unwrap();
            assert!(st.written_outputs.len() >= 2, "{pid:#06x}");
            assert!(st.written_outputs.iter().all(|w| w == &on), "{pid:#06x}");
            assert!(
                first_rumble_refresh_in_time(requested_at, &st.written_at),
                "{pid:#06x}: second rumble write after {:?}, expected within 600 ms of the request",
                st.written_at[1] - requested_at
            );
        }

        // Its reports stop: released, handle open, and the rumble is not written any more.
        state.lock().unwrap().streaming_report = None;
        let deadline = Instant::now() + Duration::from_secs(2);
        while removed.is_empty() {
            assert!(Instant::now() < deadline, "{pid:#06x}: not released");
            poll(&mut mgr, &mut removed);
        }
        assert_eq!(removed, vec![0], "{pid:#06x}");
        assert_eq!(mgr.count(), 0, "{pid:#06x}");
        assert_eq!(mgr.open_count(), 1, "{pid:#06x}");
        assert_eq!(state.lock().unwrap().close_count, 0, "{pid:#06x}");
        let written = state.lock().unwrap().written_outputs.len();
        mgr.rumble(None, 0x1234, 0xABCD);
        let quiet_until = Instant::now() + silence;
        while Instant::now() < quiet_until {
            poll(&mut mgr, &mut removed);
        }
        assert_eq!(
            state.lock().unwrap().written_outputs.len(),
            written,
            "{pid:#06x}"
        );
        assert_eq!(mgr.count(), 0, "{pid:#06x}");

        // Its reports come back: announced again with fresh attributes.
        {
            let mut st = state.lock().unwrap();
            st.unit_serial = "QUIET2";
            st.streaming_report = Some(state_report(pid, 0));
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while mgr.count() < 1 {
            assert!(Instant::now() < deadline, "{pid:#06x}: not linked again");
            poll(&mut mgr, &mut removed);
        }
        assert!(mgr.has_unannounced(), "{pid:#06x}");
        mgr.announce_new(mgr.active_mask(), true, &mut q);
        check_arrival(&mut q, b"QUIET2");
        assert_eq!(removed, vec![0], "{pid:#06x}");
        assert_eq!(state.lock().unwrap().open_count, 1, "{pid:#06x}");
        assert_eq!(
            state.lock().unwrap().written_outputs.len(),
            written,
            "{pid:#06x}"
        );

        mgr.shutdown();
    }
}

#[test]
fn direct_profile_preserves_native_buttons_and_trigger_precision_and_maps_gyro() {
    use crate::gamepad_types::{CTYPE_PS, CTYPE_XBOX};
    use nightjar_core::input::packets::button;
    use nightjar_policy::sc26_hid;
    let state = Arc::new(Mutex::new(MockState {
        devices: vec![sc26_info(SC26_USB_PRODUCT_ID, "1-2")],
        ..Default::default()
    }));
    let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state)));
    mgr.scan(&Registry::new(), &[], false, 16, true);
    let sc = &mut mgr.controllers_mut()[0];
    sc.mapping.connect_as = CTYPE_PS;
    sc.mapping.gyro_axes = [-2, 1, 3];
    sc.mapping.gyro_pitch = 150;
    sc.mapping.buttons[0] = Some(button::TOUCHPAD);
    sc.mapping.deadzone = 20;
    for value in 0..=255 {
        let mut input = sc26_hid::InputReport {
            buttons: button::A | LEFT_GRIP_TOUCH_FLAG,
            left_trigger: value,
            left_stick: (100, 200),
            gyro_dps: [1.0, 2.0, 3.0],
            ..Default::default()
        };
        sc.map_input(&mut input);
        assert_eq!(input.buttons, button::TOUCHPAD | LEFT_GRIP_TOUCH_FLAG);
        assert_eq!(input.left_trigger, value);
        assert_eq!(input.left_stick, (0, 0));
        assert_eq!(input.gyro_dps, [-3.0, 1.0, 3.0]);
    }
    use rubylight_protocol::steam_controller::{LEFT_TRIGGER_CLICK_FLAG, RIGHT_TRIGGER_CLICK_FLAG};
    sc.mapping.axes.swap(4, 5);
    let mut click = sc26_hid::InputReport {
        buttons: RIGHT_TRIGGER_CLICK_FLAG,
        right_trigger: 255,
        ..Default::default()
    };
    sc.map_input(&mut click);
    assert_eq!(
        (click.buttons, click.left_trigger),
        (LEFT_TRIGGER_CLICK_FLAG, 255)
    );
    assert_eq!(sc.arrival_spec(CTYPE_XBOX, true).0, CTYPE_XBOX);
    assert_eq!(mgr.launch_playstation_mask(&Default::default()), 1);
}

#[test]
fn emulated_controller_override_retypes_sc26_and_scopes_capabilities() {
    use crate::config::Settings;
    use crate::gamepad_types::{CTYPE_UNKNOWN, CTYPE_XBOX};
    use nightjar_core::input::packets::capability;
    use rubylight_protocol::steam_controller::{
        LI_CCAP_STEAM_ATTRIBUTES, LI_CCAP_STEAM_HAPTIC, LI_CCAP_STEAM_SETTINGS,
    };

    let state = Arc::new(Mutex::new(MockState {
        devices: vec![sc26_info(SC26_USB_PRODUCT_ID, "1-2")],
        fw_build_time: 0x6A4D_85E3,
        unit_serial: "FXA001",
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state)));
    assert!(mgr.scan(&registry, &[], false, 16, true).is_empty());

    let entries = |mgr: &Sc26Manager, settings: &Settings| {
        let mut snapshot = crate::gamepad::LaunchControllers::default();
        snapshot.add_steam(mgr, settings, 0, &Default::default());
        let list = snapshot.list(settings, &Default::default());
        list.split(',').map(str::to_owned).collect::<Vec<_>>()
    };
    // Under "auto", SC26 keeps LI_CTYPE_STEAM and Steam attributes/capabilities.
    let auto = Settings::default();
    let auto_entries = entries(&mgr, &auto);
    assert_eq!(auto_entries.len(), 1);
    assert_eq!(auto_entries[0].split(':').nth(1).unwrap(), "4");
    assert_eq!(mgr.launch_playstation_mask(&auto), 0);

    // Under Xbox override, SC26 announces as Xbox without SteamAttributes or motion/touchpad caps.
    let xbox = Settings {
        emulated_controller: "vhf_xbox_one".into(),
        ..Settings::default()
    };
    let xbox_entries = entries(&mgr, &xbox);
    let xbox_parts: Vec<&str> = xbox_entries[0].split(':').collect();
    assert_eq!(xbox_parts[1], "1");
    let xbox_caps: u16 = xbox_parts[2].parse().unwrap();
    assert_eq!(
        xbox_caps
            & (LI_CCAP_STEAM_ATTRIBUTES
                | LI_CCAP_STEAM_HAPTIC
                | LI_CCAP_STEAM_SETTINGS
                | capability::ACCEL
                | capability::GYRO
                | capability::TOUCHPAD
                | capability::DUAL_TOUCHPAD),
        0
    );
    assert_eq!(mgr.launch_playstation_mask(&xbox), 0);

    let mut q = sunshine_queue();
    mgr.set_forced_ctype(CTYPE_XBOX);
    mgr.announce_all(mgr.active_mask(), true, &mut q);
    let xbox_pkts = drain(&mut q);
    assert!(
        xbox_pkts
            .iter()
            .all(|p| SteamAttributes::decode(p).is_err()),
        "non-Steam override must not send SteamAttributes"
    );
    let arrival = xbox_pkts
        .iter()
        .find(|p| pkt_magic(p) == magic::CONTROLLER_ARRIVAL)
        .expect("Xbox arrival");
    assert_eq!(arrival[9], CTYPE_XBOX);
    assert_eq!(u16::from_le_bytes([arrival[10], arrival[11]]), xbox_caps);

    // Under PlayStation override, SC26 sets psmap and clears 0x4000 (not a PS speaker) + Steam caps.
    let ps = Settings {
        emulated_controller: "vhf_ds4".into(),
        ..Settings::default()
    };
    let ps_entries = entries(&mgr, &ps);
    let ps_parts: Vec<&str> = ps_entries[0].split(':').collect();
    assert_eq!(ps_parts[1], "2");
    let ps_caps: u16 = ps_parts[2].parse().unwrap();
    assert_eq!(
        ps_caps & (LI_CCAP_STEAM_ATTRIBUTES | LI_CCAP_STEAM_HAPTIC | LI_CCAP_STEAM_SETTINGS),
        0
    );
    assert_eq!(mgr.launch_playstation_mask(&ps), 1);

    mgr.reset();
    assert_eq!(mgr.forced_ctype(), CTYPE_UNKNOWN);
}

#[test]
fn macos_ble_hid_enumeration_accepts_primary_usage_page_0x0001() {
    assert!(is_sc26_hid_ids_for_os(
        VALVE_VENDOR_ID,
        0x1303,
        0x0001,
        -1,
        true
    ));
    assert!(is_sc26_hid_ids_for_os(
        VALVE_VENDOR_ID,
        0x1303,
        0x0001,
        0,
        true
    ));
    assert!(!is_sc26_hid_ids_for_os(
        VALVE_VENDOR_ID,
        0x1303,
        0x0001,
        1,
        true
    ));
    assert!(!is_sc26_hid_ids_for_os(
        VALVE_VENDOR_ID,
        0x1303,
        0x0001,
        -1,
        false
    ));
    assert!(!is_sc26_hid_ids_for_os(
        VALVE_VENDOR_ID,
        0x1302,
        0x0001,
        -1,
        true
    ));
}

#[test]
fn sc26_macos_hid_permission_error_detection() {
    assert!(is_macos_hid_permission_error(
        "IOHIDDeviceOpen failed: (0xE00002E2) not permitted"
    ));
    assert!(is_macos_hid_permission_error("HID open failed: 0xe00002e2"));
    assert!(is_macos_hid_permission_error("Operation Not Permitted"));
    assert!(!is_macos_hid_permission_error(
        "HID device disconnected (0xe00002c0)"
    ));
    assert!(!is_macos_hid_permission_error(""));
}

#[test]
fn sc26_open_failure_notifies_once_and_rearms_only_on_a_granted_open() {
    use std::sync::atomic::AtomicUsize;

    struct PermissionBackendState {
        present: bool,
        fail_error: Option<String>,
        missing_access: bool,
        open_calls: usize,
    }

    struct PermissionBackend {
        state: Mutex<PermissionBackendState>,
        request_calls: AtomicUsize,
    }

    impl HidBackend for PermissionBackend {
        fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
            let st = self.state.lock().unwrap();
            if !st.present {
                return Vec::new();
            }
            vec![HidDeviceInfo {
                path: "/macos/ble/sc26".into(),
                vid: VALVE_VENDOR_ID,
                pid: 0x1303,
                usage_page: HID_VENDOR_USAGE_PAGE,
                interface_number: -1,
                busid: None,
            }]
        }

        fn open(&self, _path: &str) -> Result<Box<dyn HidDevice>, String> {
            let mut st = self.state.lock().unwrap();
            st.open_calls += 1;
            if let Some(err) = &st.fail_error {
                return Err(err.clone());
            }
            Ok(reporting_for_test(MockHidDevice {
                state: Arc::new(Mutex::new(MockState::default())),
            }))
        }

        fn checks_input_monitoring(&self) -> bool {
            true
        }

        fn input_monitoring_missing(&self) -> bool {
            self.state.lock().unwrap().missing_access
        }

        fn input_monitoring_access_raw(&self) -> i32 {
            // Use the fake permission state even on a real Mac.
            i32::from(self.input_monitoring_missing())
        }

        fn request_input_monitoring(&self) {
            self.request_calls.fetch_add(1, Ordering::AcqRel);
        }
    }

    let backend = Arc::new(PermissionBackend {
        state: Mutex::new(PermissionBackendState {
            present: true,
            fail_error: Some("IOHIDDeviceOpen failed: (0xe00002e2)".into()),
            missing_access: true,
            open_calls: 0,
        }),
        request_calls: AtomicUsize::new(0),
    });

    // 1. Direct tracker check: the first failure explains (notice) without prompting;
    // the next failed attempt prompts once. Repeated same-error failures do neither again.
    let mut tracker = OpenFailureTracker::default();
    let first = tracker.note_failed(
        "/macos/ble/sc26",
        "IOHIDDeviceOpen failed: (0xe00002e2)",
        backend.as_ref(),
    );
    assert_eq!(
        first,
        OpenFailureOutcome {
            logged: true,
            emit_permission_notice: true,
            emit_hidraw_permission_notice: false,
        }
    );
    assert_eq!(
        backend.request_calls.load(Ordering::Acquire),
        0,
        "explained first, prompt deferred"
    );

    let repeat = tracker.note_failed(
        "/macos/ble/sc26",
        "IOHIDDeviceOpen failed: (0xe00002e2)",
        backend.as_ref(),
    );
    assert_eq!(
        repeat,
        OpenFailureOutcome {
            logged: false,
            emit_permission_notice: false,
            emit_hidraw_permission_notice: false,
        }
    );
    assert_eq!(
        backend.request_calls.load(Ordering::Acquire),
        1,
        "prompted on the next attempt"
    );

    // Device vanish re-arms only the log line: the permission notice and prompt are
    // process-sticky (the OS prompt never re-appears), so they must not repeat.
    tracker.retain_present(&[]);
    let after_vanish = tracker.note_failed(
        "/macos/ble/sc26",
        "IOHIDDeviceOpen failed: (0xe00002e2)",
        backend.as_ref(),
    );
    assert!(after_vanish.logged, "a reappearing device logs again");
    assert!(
        !after_vanish.emit_permission_notice,
        "but the notice does not repeat"
    );
    assert_eq!(backend.request_calls.load(Ordering::Acquire), 1);

    // A successful open while permission is still missing does not re-arm either.
    tracker.note_opened("/macos/ble/sc26", backend.as_ref());
    let after_ungranted_open = tracker.note_failed(
        "/macos/ble/sc26",
        "IOHIDDeviceOpen failed: (0xe00002e2)",
        backend.as_ref(),
    );
    assert!(after_ungranted_open.logged);
    assert!(!after_ungranted_open.emit_permission_notice);
    assert_eq!(backend.request_calls.load(Ordering::Acquire), 1);

    // Once an open succeeds with permission granted, the flags re-arm.
    backend.state.lock().unwrap().missing_access = false;
    tracker.note_opened("/macos/ble/sc26", backend.as_ref());
    backend.state.lock().unwrap().missing_access = true;
    let after_granted_open = tracker.note_failed(
        "/macos/ble/sc26",
        "IOHIDDeviceOpen failed: (0xe00002e2)",
        backend.as_ref(),
    );
    assert!(after_granted_open.logged && after_granted_open.emit_permission_notice);
    assert_eq!(
        backend.request_calls.load(Ordering::Acquire),
        1,
        "re-armed sequence explains first again"
    );
    let _ = tracker.note_failed(
        "/macos/ble/sc26",
        "IOHIDDeviceOpen failed: (0xe00002e2)",
        backend.as_ref(),
    );
    assert_eq!(
        backend.request_calls.load(Ordering::Acquire),
        2,
        "and prompts on the next attempt"
    );

    // 2. End-to-end sync Sc26Manager check.
    backend.request_calls.store(0, Ordering::Release);
    let reg = Registry::default();
    let mut mgr = Sc26Manager::with_backend(Arc::clone(&backend) as Arc<dyn HidBackend>);
    mgr.scan(&reg, &[], false, 4, true);
    let notice = mgr
        .take_permission_notice()
        .expect("first denied open emits permission notice");
    assert!(notice.contains("Input Monitoring"), "{notice}");
    assert!(
        notice.contains("remove the entry with − and add this copy with +"),
        "{notice}"
    );
    assert_eq!(
        backend.request_calls.load(Ordering::Acquire),
        0,
        "notice first, prompt deferred"
    );

    // Repeated forced rescans prompt once (on the second scan) and do not re-emit the notice.
    mgr.scan(&reg, &[], false, 4, true);
    mgr.scan(&reg, &[], false, 4, true);
    assert_eq!(mgr.take_permission_notice(), None);
    assert_eq!(backend.request_calls.load(Ordering::Acquire), 1);

    // Once open succeeds, controller links cleanly and no stale notice remains.
    {
        let mut st = backend.state.lock().unwrap();
        st.fail_error = None;
        st.missing_access = false;
    }
    mgr.scan(&reg, &[], false, 4, true);
    assert_eq!(mgr.count(), 1);
    assert_eq!(mgr.take_permission_notice(), None);

    // 3. End-to-end async worker Sc26Manager check.
    backend.request_calls.store(0, Ordering::Release);
    {
        let mut st = backend.state.lock().unwrap();
        st.present = true;
        st.fail_error = Some("IOHIDDeviceOpen failed: not permitted".into());
        st.missing_access = true;
        st.open_calls = 0;
    }
    let mut async_mgr = Sc26Manager::with_worker_backend_intervals(
        Arc::clone(&backend) as Arc<dyn HidBackend>,
        Duration::from_millis(10),
        Duration::from_secs(1),
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut worker_notice = None;
    while Instant::now() < deadline {
        async_mgr.scan(&reg, &[], false, 4, false);
        if let Some(n) = async_mgr.take_permission_notice() {
            worker_notice = Some(n);
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        worker_notice
            .as_deref()
            .is_some_and(|n| n.contains("Input Monitoring")),
        "worker must emit permission notice once: {worker_notice:?}"
    );
    // The second failure prompts. Wait for a further retry to finish,
    // even when a busy runner schedules the worker late.
    let deadline = Instant::now() + Duration::from_secs(2);
    while backend.state.lock().unwrap().open_calls < 4 {
        assert!(
            Instant::now() < deadline,
            "worker did not retry the denied open"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    async_mgr.scan(&reg, &[], false, 4, true);
    assert_eq!(async_mgr.take_permission_notice(), None);
    assert_eq!(backend.request_calls.load(Ordering::Acquire), 1);

    // Allow open to succeed and verify the controller opens cleanly on the worker.
    {
        let mut st = backend.state.lock().unwrap();
        st.fail_error = None;
        st.missing_access = false;
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && async_mgr.count() == 0 {
        async_mgr.scan(&reg, &[], false, 4, true);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(async_mgr.count(), 1);
    assert_eq!(async_mgr.take_permission_notice(), None);
    async_mgr.shutdown();
}

#[test]
fn linux_hidraw_permission_denial_notifies_once_without_prompting() {
    use std::sync::atomic::AtomicUsize;

    assert!(is_linux_hidraw_permission_error(
        "hidraw open /dev/hidraw4 failed: Permission denied (os error 13)"
    ));
    assert!(is_linux_hidraw_permission_error(
        "hidraw open /dev/hidraw4 failed: Operation not permitted (os error 1)"
    ));
    assert!(is_linux_hidraw_permission_error("PERMISSION DENIED"));
    assert!(is_linux_hidraw_permission_error(
        "open failed (os error 13)"
    ));
    assert!(is_linux_hidraw_permission_error("open failed (os error 1)"));
    assert!(!is_linux_hidraw_permission_error(
        "hidraw open /dev/hidraw4 failed: No such device or address (os error 19)"
    ));
    assert!(!is_linux_hidraw_permission_error(
        "hidraw open /dev/hidraw4 failed: Device or resource busy (os error 16)"
    ));
    assert!(!is_linux_hidraw_permission_error(
        "open failed (os error 10)"
    ));
    assert!(!is_linux_hidraw_permission_error(
        "open failed (os error 11)"
    ));
    assert!(!is_linux_hidraw_permission_error(
        "open failed (os error 130)"
    ));
    assert!(!is_linux_hidraw_permission_error(
        "hidraw open /dev/hidraw4 failed: No such file or directory (os error 2)"
    ));

    struct LinuxPermissionBackendState {
        fail_error: Option<String>,
        open_calls: usize,
    }

    struct LinuxPermissionBackend {
        state: Mutex<LinuxPermissionBackendState>,
        request_calls: AtomicUsize,
    }

    impl HidBackend for LinuxPermissionBackend {
        fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
            vec![HidDeviceInfo {
                path: "/dev/hidraw4".into(),
                vid: VALVE_VENDOR_ID,
                pid: SC26_PUCK_PRODUCT_ID,
                usage_page: 0,
                interface_number: 2,
                busid: Some("3-3".into()),
            }]
        }

        fn open(&self, _path: &str) -> Result<Box<dyn HidDevice>, String> {
            let mut st = self.state.lock().unwrap();
            st.open_calls += 1;
            if let Some(err) = &st.fail_error {
                return Err(err.clone());
            }
            Ok(reporting_for_test(MockHidDevice {
                state: Arc::new(Mutex::new(MockState::default())),
            }))
        }

        fn checks_input_monitoring(&self) -> bool {
            false
        }

        fn checks_hidraw_permission(&self) -> bool {
            true
        }

        fn input_monitoring_missing(&self) -> bool {
            false
        }

        fn request_input_monitoring(&self) {
            self.request_calls.fetch_add(1, Ordering::AcqRel);
        }
    }

    let backend = Arc::new(LinuxPermissionBackend {
        state: Mutex::new(LinuxPermissionBackendState {
            fail_error: Some(
                "hidraw open /dev/hidraw4 failed: Permission denied (os error 13)".into(),
            ),
            open_calls: 0,
        }),
        request_calls: AtomicUsize::new(0),
    });

    // 1. Direct tracker check: non-permission errors do not emit a notice; EACCES notifies once
    // without calling macOS request_input_monitoring().
    let mut tracker = OpenFailureTracker::default();
    let other_err = tracker.note_failed(
        "/dev/hidraw4",
        "hidraw open /dev/hidraw4 failed: No such device or address (os error 19)",
        backend.as_ref(),
    );
    assert_eq!(
        other_err,
        OpenFailureOutcome {
            logged: true,
            emit_permission_notice: false,
            emit_hidraw_permission_notice: false,
        }
    );

    let first = tracker.note_failed(
        "/dev/hidraw4",
        "hidraw open /dev/hidraw4 failed: Permission denied (os error 13)",
        backend.as_ref(),
    );
    assert_eq!(
        first,
        OpenFailureOutcome {
            logged: true,
            emit_permission_notice: false,
            emit_hidraw_permission_notice: true,
        }
    );
    let repeat = tracker.note_failed(
        "/dev/hidraw4",
        "hidraw open /dev/hidraw4 failed: Permission denied (os error 13)",
        backend.as_ref(),
    );
    assert_eq!(
        repeat,
        OpenFailureOutcome {
            logged: false,
            emit_permission_notice: false,
            emit_hidraw_permission_notice: false,
        }
    );
    tracker.retain_present(&[]);
    let after_vanish = tracker.note_failed(
        "/dev/hidraw4",
        "hidraw open /dev/hidraw4 failed: Permission denied (os error 13)",
        backend.as_ref(),
    );
    assert!(after_vanish.logged);
    assert!(!after_vanish.emit_hidraw_permission_notice);
    assert!(!after_vanish.emit_permission_notice);
    assert_eq!(backend.request_calls.load(Ordering::Acquire), 0);

    // Once an open succeeds, the tracker re-arms for a future denial.
    tracker.note_opened("/dev/hidraw4", backend.as_ref());
    let after_ok = tracker.note_failed(
        "/dev/hidraw4",
        "hidraw open /dev/hidraw4 failed: Operation not permitted (os error 1)",
        backend.as_ref(),
    );
    assert!(after_ok.logged && after_ok.emit_hidraw_permission_notice);
    assert!(!after_ok.emit_permission_notice);
    assert_eq!(backend.request_calls.load(Ordering::Acquire), 0);

    // 2. End-to-end sync Sc26Manager check.
    let reg = Registry::default();
    let mut mgr = Sc26Manager::with_backend(Arc::clone(&backend) as Arc<dyn HidBackend>);
    mgr.scan(&reg, &[], false, 4, true);
    let notice = mgr
        .take_permission_notice()
        .expect("first denied Linux hidraw open emits notice");
    assert!(notice.contains("/dev/hidraw4"), "{notice}");
    assert!(
        notice.contains("70-nightjar-steam-controller.rules"),
        "{notice}"
    );
    assert!(notice.contains("input"), "{notice}");
    assert!(!notice.contains("Input Monitoring"), "{notice}");

    mgr.scan(&reg, &[], false, 4, true);
    mgr.scan(&reg, &[], false, 4, true);
    assert_eq!(mgr.take_permission_notice(), None);
    assert_eq!(backend.request_calls.load(Ordering::Acquire), 0);

    backend.state.lock().unwrap().fail_error = None;
    mgr.scan(&reg, &[], false, 4, true);
    assert_eq!(mgr.open_count(), 1);
    assert_eq!(mgr.take_permission_notice(), None);

    // 3. End-to-end async worker Sc26Manager check.
    {
        let mut st = backend.state.lock().unwrap();
        st.fail_error =
            Some("hidraw open /dev/hidraw4 failed: Permission denied (os error 13)".into());
        st.open_calls = 0;
    }
    let mut async_mgr = Sc26Manager::with_worker_backend_intervals(
        Arc::clone(&backend) as Arc<dyn HidBackend>,
        Duration::from_millis(10),
        Duration::from_secs(1),
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut worker_notice = None;
    while Instant::now() < deadline {
        async_mgr.scan(&reg, &[], false, 4, false);
        if let Some(n) = async_mgr.take_permission_notice() {
            worker_notice = Some(n);
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        worker_notice
            .as_deref()
            .is_some_and(|n| n.contains("/dev/hidraw4")
                && n.contains("70-nightjar-steam-controller.rules")
                && !n.contains("Input Monitoring")),
        "worker must emit Linux hidraw permission notice once: {worker_notice:?}"
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    while backend.state.lock().unwrap().open_calls < 3 {
        assert!(
            Instant::now() < deadline,
            "worker did not retry the denied open"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    async_mgr.scan(&reg, &[], false, 4, true);
    assert_eq!(async_mgr.take_permission_notice(), None);
    assert_eq!(backend.request_calls.load(Ordering::Acquire), 0);

    backend.state.lock().unwrap().fail_error = None;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && async_mgr.open_count() == 0 {
        async_mgr.scan(&reg, &[], false, 4, true);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(async_mgr.open_count(), 1);
    assert_eq!(async_mgr.take_permission_notice(), None);
    async_mgr.shutdown();
}

#[test]
fn sc26_flush_orders_trackpad_move_and_up_before_controller_state_and_down_after() {
    use nightjar_policy::sc26_hid;

    let mut q = sunshine_queue();
    let make_input =
        |left_stick_x: i16, touches: [Option<sc26_hid::TrackpadEvent>; 2]| Sc26Drained {
            events: vec![Sc26QueuedEvent::Input {
                radial_tap: 0,
                connect_as: 0,
                index: 0,
                slot: 0,
                decoded: sc26_hid::InputReport {
                    left_stick: (left_stick_x, 0),
                    ..Default::default()
                },
                touches,
                send_accel: false,
                send_gyro: false,
            }],
            ..Default::default()
        };

    // 1. DOWN follows controller state so initial pad state precedes the contact.
    Sc26Manager::flush_drained(
        make_input(
            0,
            [
                None,
                Some(sc26_hid::TrackpadEvent {
                    touchpad: 1,
                    event: sc26_hid::touch_event::DOWN,
                    pointer_id: 1,
                    x: 0.4,
                    y: 0.5,
                    pressure: 0.5,
                }),
            ],
        ),
        1,
        true,
        &mut q,
    );
    let down_pkts = drain(&mut q);
    assert_eq!(down_pkts.len(), 2);
    assert_eq!(pkt_magic(&down_pkts[0]), magic::MULTI_CONTROLLER);
    assert_eq!(pkt_magic(&down_pkts[1]), magic::CONTROLLER_TOUCH);
    assert_eq!(down_pkts[1][9], sc26_hid::touch_event::DOWN);

    // 2. MOVE precedes controller state (prevents stale-coord pre-report velocity spike).
    Sc26Manager::flush_drained(
        make_input(
            4000,
            [
                None,
                Some(sc26_hid::TrackpadEvent {
                    touchpad: 1,
                    event: sc26_hid::touch_event::MOVE,
                    pointer_id: 1,
                    x: 0.6,
                    y: 0.5,
                    pressure: 0.5,
                }),
            ],
        ),
        1,
        true,
        &mut q,
    );
    let move_pkts = drain(&mut q);
    assert_eq!(move_pkts.len(), 2);
    assert_eq!(pkt_magic(&move_pkts[0]), magic::CONTROLLER_TOUCH);
    assert_eq!(move_pkts[0][9], sc26_hid::touch_event::MOVE);
    assert_eq!(pkt_magic(&move_pkts[1]), magic::MULTI_CONTROLLER);

    // 3. UP precedes controller state while simultaneous DOWN on the other pad follows it.
    Sc26Manager::flush_drained(
        make_input(
            6000,
            [
                Some(sc26_hid::TrackpadEvent {
                    touchpad: 0,
                    event: sc26_hid::touch_event::DOWN,
                    pointer_id: 0,
                    x: 0.3,
                    y: 0.5,
                    pressure: 0.4,
                }),
                Some(sc26_hid::TrackpadEvent {
                    touchpad: 1,
                    event: sc26_hid::touch_event::UP,
                    pointer_id: 1,
                    x: 0.6,
                    y: 0.5,
                    pressure: 0.0,
                }),
            ],
        ),
        1,
        true,
        &mut q,
    );
    let up_pkts = drain(&mut q);
    assert_eq!(up_pkts.len(), 3);
    assert_eq!(pkt_magic(&up_pkts[0]), magic::CONTROLLER_TOUCH);
    assert_eq!(up_pkts[0][9], sc26_hid::touch_event::UP);
    assert_eq!(up_pkts[0][11], 1);
    assert_eq!(pkt_magic(&up_pkts[1]), magic::MULTI_CONTROLLER);
    assert_eq!(pkt_magic(&up_pkts[2]), magic::CONTROLLER_TOUCH);
    assert_eq!(up_pkts[2][9], sc26_hid::touch_event::DOWN);
    assert_eq!(up_pkts[2][11], 0);
}

#[test]
fn sc26_puck_preview_raw_maps_buttons_and_sticks_to_sdl_convention_for_controller_test() {
    use crate::gamepad_types::{Mapping, PadSettings, sdl_button_index};
    use nightjar_policy::gamepad_constants::button;

    let state = Arc::new(Mutex::new(MockState {
        devices: vec![sc26_info(SC26_PUCK_PRODUCT_ID, "1-4")],
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(Arc::clone(&state))));
    assert!(mgr.scan(&registry, &[], false, 16, true).is_empty());

    let push_puck_report =
        |seq: u8, raw_bits: u32, ls: (i16, i16), rs: (i16, i16), lt: i16, rt: i16| {
            let mut r45 = vec![0u8; nightjar_policy::sc26_hid::INPUT_REPORT_WIRELESS_SIZE];
            r45[0] = nightjar_policy::sc26_hid::INPUT_REPORT_WIRELESS_ID;
            r45[1] = seq;
            r45[2..6].copy_from_slice(&raw_bits.to_le_bytes());
            r45[6..8].copy_from_slice(&lt.to_le_bytes());
            r45[8..10].copy_from_slice(&rt.to_le_bytes());
            r45[10..12].copy_from_slice(&ls.0.to_le_bytes());
            r45[12..14].copy_from_slice(&ls.1.to_le_bytes());
            r45[14..16].copy_from_slice(&rs.0.to_le_bytes());
            r45[16..18].copy_from_slice(&rs.1.to_le_bytes());
            state.lock().unwrap().in_reports.push_back(r45);
        };

    let map = Mapping::default();
    let settings = PadSettings::default();

    // Regression for nightjar#417: each physical SC26 button on wireless puck 28de:1304 must
    // light up its exact matching control after Mapping::apply (never shifted by Moonlight flags).
    let cases = [
        (sc26_btn::A, button::A, 0usize),
        (sc26_btn::B, button::B, 1),
        (sc26_btn::X, button::X, 2),
        (sc26_btn::Y, button::Y, 3),
        (sc26_btn::MENU, button::BACK, 4),
        (sc26_btn::STEAM, button::SPECIAL, 5),
        (sc26_btn::VIEW, button::PLAY, 6),
        (sc26_btn::L3, button::LS_CLK, 7),
        (sc26_btn::R3, button::RS_CLK, 8),
        (sc26_btn::L, button::LB, 9),
        (sc26_btn::R, button::RB, 10),
        (sc26_btn::DPAD_UP, button::UP, 11),
        (sc26_btn::DPAD_DOWN, button::DOWN, 12),
        (sc26_btn::DPAD_LEFT, button::LEFT, 13),
        (sc26_btn::DPAD_RIGHT, button::RIGHT, 14),
        (sc26_btn::QAM, button::MISC, 15),
        (sc26_btn::R4, button::PADDLE1, 16),
        (sc26_btn::L4, button::PADDLE2, 17),
        (sc26_btn::R5, button::PADDLE3, 18),
        (sc26_btn::L5, button::PADDLE4, 19),
    ];
    for (i, (raw_bit, expected_moonlight, expected_sdl_idx)) in cases.into_iter().enumerate() {
        push_puck_report((i + 1) as u8, raw_bit, (0, 0), (0, 0), 0, 0);
        let _ = mgr.drain_reports(false);
        let entries = mgr.pad_entries();
        assert_eq!(entries.len(), 1);
        let (sdl_buttons, _) = entries[0].read_raw.as_ref().unwrap()();
        assert_eq!(
            sdl_buttons,
            1u32 << expected_sdl_idx,
            "raw_bit 0x{raw_bit:08x} must map to SDL bit {expected_sdl_idx}"
        );
        let report = map.apply(sdl_buttons, [0; 6], settings);
        assert_eq!(
            report.buttons, expected_moonlight,
            "Mapping::apply for raw_bit 0x{raw_bit:08x} must report 0x{expected_moonlight:08x}"
        );
    }

    // Hold-East (`stop_test`) must match physical B (bit 1), not D-pad Down (Moonlight 0x0002).
    push_puck_report(30, sc26_btn::DPAD_DOWN, (0, 0), (0, 0), 0, 0);
    let _ = mgr.drain_reports(false);
    let (dpad_down_raw, _) = mgr.pad_entries()[0].read_raw.as_ref().unwrap()();
    assert_eq!(dpad_down_raw & (1 << sdl_button_index::EAST), 0);

    push_puck_report(31, sc26_btn::B, (0, 0), (0, 0), 0, 0);
    let _ = mgr.drain_reports(false);
    let (b_raw, _) = mgr.pad_entries()[0].read_raw.as_ref().unwrap()();
    assert_ne!(b_raw & (1 << sdl_button_index::EAST), 0);

    // Capacitive touch-only bits must not pollute SDL button bits, and Y-up sticks must invert to
    // SDL Y-down in preview_raw so Mapping::apply restores Moonlight Y-up (+20000 = up).
    push_puck_report(
        32,
        sc26_btn::LEFT_GRIP_TOUCH | sc26_btn::RIGHT_PAD_TOUCH,
        (10_000, 20_000),
        (-12_000, -18_000),
        32_767,
        16_384,
    );
    let _ = mgr.drain_reports(false);
    let (raw_buttons, raw_axes) = mgr.pad_entries()[0].read_raw.as_ref().unwrap()();
    assert_eq!(raw_buttons, 0);
    assert_eq!(raw_axes[0], 10_000);
    assert_eq!(raw_axes[1], -20_000);
    assert_eq!(raw_axes[2], -12_000);
    assert_eq!(raw_axes[3], 18_000);
    let report = map.apply(raw_buttons, raw_axes, settings);
    assert_eq!(report.ls, (10_000, 20_000));
    assert_eq!(report.rs, (-12_000, -18_000));
    assert_eq!(report.lt, 255);
    assert!((i32::from(report.rt) - 128).abs() <= 1);
}

#[test]
fn sc26_puck_trackpads_emit_local_menu_pointer_and_suppress_during_live_stream() {
    let state = Arc::new(Mutex::new(MockState {
        devices: vec![sc26_info(SC26_PUCK_PRODUCT_ID, "1-5")],
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(Arc::clone(&state))));
    assert!(mgr.scan(&registry, &[], false, 16, true).is_empty());

    let push_pad_report =
        |seq: u8, bits: u32, left: Option<(i16, i16)>, right: Option<(i16, i16)>| {
            let mut r45 = vec![0u8; nightjar_policy::sc26_hid::INPUT_REPORT_WIRELESS_SIZE];
            r45[0] = nightjar_policy::sc26_hid::INPUT_REPORT_WIRELESS_ID;
            r45[1] = seq;
            let mut raw_bits = bits;
            if let Some((lx, ly)) = left {
                raw_bits |= sc26_btn::LEFT_PAD_TOUCH;
                r45[18..20].copy_from_slice(&lx.to_le_bytes());
                r45[20..22].copy_from_slice(&ly.to_le_bytes());
                r45[22..24].copy_from_slice(&8000u16.to_le_bytes());
            }
            if let Some((rx, ry)) = right {
                raw_bits |= sc26_btn::RIGHT_PAD_TOUCH;
                r45[24..26].copy_from_slice(&rx.to_le_bytes());
                r45[26..28].copy_from_slice(&ry.to_le_bytes());
                r45[28..30].copy_from_slice(&8000u16.to_le_bytes());
            }
            r45[2..6].copy_from_slice(&raw_bits.to_le_bytes());
            state.lock().unwrap().in_reports.push_back(r45);
        };

    // 1. Initial right-pad touch seeds position without jumping the cursor.
    push_pad_report(1, 0, None, Some((0, 0)));
    let d1 = mgr.drain_reports_with_local_pointer(false, true);
    assert!(
        d1.local_pointer.is_empty(),
        "first contact must not emit a jump"
    );

    // 2. Sliding right (+x) and down (-y raw -> +y unit) emits a positive menu pointer delta.
    push_pad_report(2, 0, None, Some((16_384, -16_384)));
    let d2 = mgr.drain_reports_with_local_pointer(false, true);
    assert_eq!(d2.local_pointer.len(), 1);
    match d2.local_pointer[0] {
        Sc26PointerEvent::Move { dx, dy } => {
            assert!((dx - 0.25).abs() < 0.002, "expected +0.25 dx, got {dx}");
            assert!((dy - 0.25).abs() < 0.002, "expected +0.25 dy, got {dy}");
        }
        other => panic!("expected Move, got {other:?}"),
    }

    // 3. Releasing right pad emits no fling delta; touching left pad independently moves cursor.
    push_pad_report(3, 0, None, None);
    push_pad_report(4, 0, Some((0, 0)), None);
    push_pad_report(5, 0, Some((-16_384, 16_384)), None);
    let d3 = mgr.drain_reports_with_local_pointer(false, true);
    assert_eq!(d3.local_pointer.len(), 1);
    match d3.local_pointer[0] {
        Sc26PointerEvent::Move { dx, dy } => {
            assert!((dx + 0.25).abs() < 0.002, "expected -0.25 dx, got {dx}");
            assert!((dy + 0.25).abs() < 0.002, "expected -0.25 dy, got {dy}");
        }
        other => panic!("expected Move, got {other:?}"),
    }

    // 4. Right pad click -> primary (left) button, left pad click -> secondary (right) button.
    push_pad_report(6, sc26_btn::RIGHT_PAD_CLICK, None, Some((0, 0)));
    push_pad_report(7, sc26_btn::LEFT_PAD_CLICK, Some((0, 0)), None);
    let d4 = mgr.drain_reports_with_local_pointer(false, true);
    assert_eq!(
        d4.local_pointer,
        vec![
            Sc26PointerEvent::Button {
                primary: true,
                down: true,
            },
            Sc26PointerEvent::Button {
                primary: true,
                down: false,
            },
            Sc26PointerEvent::Button {
                primary: false,
                down: true,
            },
        ]
    );

    // 5. Entering live stream (emit_local_pointer = false) releases held click and stops emitting
    // local pointer deltas while still forwarding trackpads to the host.
    let mut q = sunshine_queue();
    mgr.announce_all(mgr.active_mask(), false, &mut q);
    let _ = drain(&mut q);
    push_pad_report(8, 0, None, Some((8_000, 0)));
    push_pad_report(9, 0, None, Some((16_000, 0)));
    let d5 = mgr.drain_reports_with_local_pointer(false, false);
    assert_eq!(
        d5.local_pointer,
        vec![Sc26PointerEvent::Button {
            primary: false,
            down: false,
        }]
    );
    assert_eq!(
        d5.events.len(),
        2,
        "live stream still receives full HID reports"
    );
    // Steady-state live stream trackpad slides produce zero local pointer events.
    push_pad_report(10, 0, None, Some((24_000, 0)));
    let d6 = mgr.drain_reports_with_local_pointer(false, false);
    assert!(d6.local_pointer.is_empty());
}

#[test]
fn sc26_menu_click_filters_jitter_but_preserves_small_swipes_and_slow_drags() {
    use Sc26PointerEvent::{Button, Move};
    use nightjar_policy::sc26_hid::{InputReport, TrackpadState};
    use rubylight_protocol::steam_controller::{LEFT_PAD_CLICK_FLAG, RIGHT_PAD_CLICK_FLAG};

    let state = MockState {
        devices: vec![sc26_info(SC26_USB_PRODUCT_ID, "1-5")],
        ..Default::default()
    };
    let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(Arc::new(Mutex::new(state)))));
    mgr.scan(&Registry::new(), &[], false, 16, true);
    let touch = |x| TrackpadState {
        touched: true,
        x,
        y: 0.5,
        ..Default::default()
    };
    let mut report = |buttons, left: Option<f32>, right: Option<f32>, local| {
        let input = InputReport {
            buttons,
            left_pad: left.map(touch).unwrap_or_default(),
            right_pad: right.map(touch).unwrap_or_default(),
            ..Default::default()
        };
        let mut drained = Sc26Drained::default();
        mgr.controllers_mut()[0].apply_input_report(
            input,
            false,
            local,
            Instant::now(),
            &mut drained,
        );
        drained.local_pointer
    };
    let step = 1.0 / 256.0;
    let motion = |dx| Move { dx, dy: 0.0 };
    let button = |primary, down| Button { primary, down };
    let right = RIGHT_PAD_CLICK_FLAG;
    let left = LEFT_PAD_CLICK_FLAG;
    assert!(report(0, None, Some(0.5), true).is_empty());
    assert_eq!(
        report(right, None, Some(0.5 + step), true),
        [button(true, true)]
    );
    assert!(report(right, None, Some(0.5 - step), true).is_empty());
    assert_eq!(
        report(0, None, Some(0.5 + step), true),
        [button(true, false)]
    );
    // The release sample becomes the next baseline. The other pad can move independently.
    assert_eq!(
        report(left, Some(0.5), Some(0.5 + 2.0 * step), true),
        [motion(step), button(false, true)]
    );
    assert!(report(left, Some(0.5 + step), None, true).is_empty());
    assert!(report(left, Some(0.5 + 2.0 * step), None, true).is_empty());
    assert_eq!(
        report(left, Some(0.5 + 3.0 * step), None, true),
        [motion(3.0 * step)]
    );
    assert_eq!(
        report(left, Some(0.5 + 4.0 * step), None, true),
        [motion(step)]
    );
    // A small release shift is ignored even after a drag. A large swipe still reaches
    // the cursor before a simultaneous press, preserving the original event order.
    assert_eq!(
        report(0, Some(0.5 + 3.0 * step), None, true),
        [button(false, false)]
    );
    assert_eq!(
        report(left, Some(0.75 + 3.0 * step), None, true),
        [motion(0.25), button(false, true)]
    );
    assert!(report(left, Some(0.75 + 4.0 * step), None, true).is_empty());
    assert_eq!(
        report(left, Some(0.5 + 3.0 * step), None, true),
        [motion(-0.25)]
    );
    // Lift, then touch again while still pressed. Neither the old delta nor drag state survives.
    assert!(report(left, None, None, true).is_empty());
    assert!(report(left, Some(0.25), None, true).is_empty());
    assert!(report(left, Some(0.25 + step), None, true).is_empty());
    assert_eq!(report(0, Some(0.75), None, false), [button(false, false)]);
    assert!(report(0, Some(0.5), None, true).is_empty());
    assert_eq!(report(0, Some(0.5 + step), None, true), [motion(step)]);
}

#[test]
fn sc26_menu_cursor_scales_clamps_and_syncs_with_physical_mouse_without_warp_echo() {
    let mut cursor = Sc26MenuCursor::default();
    let tv_4k = (3840.0, 2160.0);

    // Without a physical mouse (or SDL_GetMouseState at (0,0) on KMS), seed from window center.
    let first = cursor
        .apply(
            Sc26PointerEvent::Move { dx: 0.1, dy: -0.05 },
            tv_4k,
            Some((0.0, 0.0)),
        )
        .expect("initial move");
    // span = 2160 * 1.2 = 2592 px/pad -> dx = +259.2, dy = -129.6 from (1920, 1080).
    match first {
        Sc26MenuMouseAction::Motion { x, y, xrel, yrel } => {
            assert!((x - 2179.2).abs() < 0.1);
            assert!((y - 950.4).abs() < 0.1);
            assert!((xrel - 259.2).abs() < 0.1);
            assert!((yrel + 129.6).abs() < 0.1);
        }
        other => panic!("expected Motion, got {other:?}"),
    }

    // Echo from our own SDL_WarpMouseInWindow must not pull the cursor backward.
    let second = cursor
        .apply(Sc26PointerEvent::Move { dx: 0.05, dy: 0.0 }, tv_4k, None)
        .expect("second move");
    let Sc26MenuMouseAction::Motion { x: x2, y: y2, .. } = second else {
        panic!("expected Motion");
    };
    cursor.sync(x2.round(), y2.round());
    assert_eq!(cursor.position(), Some((x2, y2)));

    // A genuinely moved physical mouse updates the shared cursor origin cleanly.
    cursor.sync(400.0, 300.0);
    let click = cursor
        .apply(
            Sc26PointerEvent::Button {
                primary: true,
                down: true,
            },
            tv_4k,
            None,
        )
        .expect("click");
    assert_eq!(
        click,
        Sc26MenuMouseAction::Button {
            x: 400.0,
            y: 300.0,
            primary: true,
            down: true,
        }
    );

    // Clamping to window bounds prevents off-screen coordinates and suppresses zero-motion edge spam.
    let edge = cursor
        .apply(Sc26PointerEvent::Move { dx: -5.0, dy: 5.0 }, tv_4k, None)
        .expect("move to bottom-left corner");
    assert_eq!(
        edge,
        Sc26MenuMouseAction::Motion {
            x: 0.0,
            y: 2159.0,
            xrel: -400.0,
            yrel: 1859.0,
        }
    );
    assert_eq!(
        cursor.apply(Sc26PointerEvent::Move { dx: -0.2, dy: 0.2 }, tv_4k, None),
        None
    );

    // Cancel propagates cleanly even when window dimensions are degenerate (e.g. minimized).
    assert_eq!(
        cursor.apply(Sc26PointerEvent::Cancel, tv_4k, None),
        Some(Sc26MenuMouseAction::Cancel)
    );
    assert_eq!(
        cursor.apply(Sc26PointerEvent::Cancel, (0.0, 0.0), None),
        Some(Sc26MenuMouseAction::Cancel)
    );
}

#[test]
fn sc26_held_local_pad_click_is_suppressed_in_gameplay_until_physically_released() {
    use nightjar_policy::gamepad_constants::button;
    use rubylight_protocol::steam_controller::{LEFT_PAD_CLICK_FLAG, RIGHT_PAD_CLICK_FLAG};

    let state = Arc::new(Mutex::new(MockState {
        devices: vec![sc26_info(SC26_PUCK_PRODUCT_ID, "1-12")],
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(Arc::clone(&state))));
    let mut q = sunshine_queue();
    assert!(mgr.scan(&registry, &[], false, 16, true).is_empty());

    let push_puck_buttons = |seq: u8, raw_bits: u32| {
        let mut r45 = vec![0u8; nightjar_policy::sc26_hid::INPUT_REPORT_WIRELESS_SIZE];
        r45[0] = nightjar_policy::sc26_hid::INPUT_REPORT_WIRELESS_ID;
        r45[1] = seq;
        r45[2..6].copy_from_slice(&raw_bits.to_le_bytes());
        state.lock().unwrap().in_reports.push_back(r45);
    };

    let last_controller_buttons = |q: &mut InputQueue| -> u32 {
        let pkts = drain(q);
        let pkt = pkts
            .iter()
            .rev()
            .find(|p| pkt_magic(p) == magic::MULTI_CONTROLLER && p.len() >= 34)
            .expect("expected MULTI_CONTROLLER packet");
        let lo = u16::from_le_bytes([pkt[16], pkt[17]]) as u32;
        let hi = u16::from_le_bytes([pkt[30], pkt[31]]) as u32;
        (hi << 16) | lo
    };

    // Link controller while in local menu mode and announce for stream.
    push_puck_buttons(1, 0);
    let _ = mgr.drain_reports_with_local_pointer(false, true);
    mgr.announce_all(mgr.active_mask(), false, &mut q);
    let _ = drain(&mut q);

    // 1. User presses & holds BOTH right-pad and left-pad clicks inside a local menu.
    push_puck_buttons(2, sc26_btn::RIGHT_PAD_CLICK | sc26_btn::LEFT_PAD_CLICK);
    let d_menu = mgr.drain_reports_with_local_pointer(false, true);
    assert_eq!(
        d_menu.local_pointer,
        vec![
            Sc26PointerEvent::Button {
                primary: true,
                down: true,
            },
            Sc26PointerEvent::Button {
                primary: false,
                down: true,
            },
        ]
    );
    Sc26Manager::flush_drained_mode(d_menu, mgr.active_mask(), false, false, &mut q);
    assert!(drain(&mut q).is_empty(), "menu mode must not send gameplay");

    // 2. Return to live gameplay (even if 0 HID reports arrive on the first live tick, then
    //    reports arrive while both pad clicks are STILL held alongside A): neither locally
    //    initiated pad-click bit may leak into the remote InputQueue!
    let d_idle_transition = mgr.drain_reports_with_local_pointer(false, false);
    assert_eq!(d_idle_transition.local_pointer.len(), 2);
    push_puck_buttons(
        3,
        sc26_btn::RIGHT_PAD_CLICK | sc26_btn::LEFT_PAD_CLICK | sc26_btn::A,
    );
    let d_held = mgr.drain_reports_with_local_pointer(false, false);
    Sc26Manager::flush_drained_mode(d_held, mgr.active_mask(), false, true, &mut q);
    let buttons = last_controller_buttons(&mut q);
    assert_ne!(
        buttons & button::A,
        0,
        "other gameplay buttons must forward"
    );
    assert_eq!(
        buttons & (RIGHT_PAD_CLICK_FLAG | LEFT_PAD_CLICK_FLAG),
        0,
        "held locally initiated pad clicks must be suppressed in gameplay until released"
    );

    // 3. Releasing ONLY left-pad click clears left suppression while right-pad click stays
    //    suppressed; a fresh left-pad click then forwards while original right-pad stays masked.
    push_puck_buttons(4, sc26_btn::RIGHT_PAD_CLICK);
    let d_rel_left = mgr.drain_reports_with_local_pointer(false, false);
    Sc26Manager::flush_drained_mode(d_rel_left, mgr.active_mask(), false, true, &mut q);
    assert_eq!(last_controller_buttons(&mut q) & RIGHT_PAD_CLICK_FLAG, 0);

    push_puck_buttons(5, sc26_btn::RIGHT_PAD_CLICK | sc26_btn::LEFT_PAD_CLICK);
    let d_fresh_left = mgr.drain_reports_with_local_pointer(false, false);
    Sc26Manager::flush_drained_mode(d_fresh_left, mgr.active_mask(), false, true, &mut q);
    let buttons = last_controller_buttons(&mut q);
    assert_ne!(
        buttons & LEFT_PAD_CLICK_FLAG,
        0,
        "fresh left-pad click after release must forward normally"
    );
    assert_eq!(
        buttons & RIGHT_PAD_CLICK_FLAG,
        0,
        "still-held right-pad click must remain suppressed"
    );

    // 4. Releasing right-pad click clears suppression; a subsequent fresh right-pad click forwards!
    push_puck_buttons(6, 0);
    let d_rel_right = mgr.drain_reports_with_local_pointer(false, false);
    Sc26Manager::flush_drained_mode(d_rel_right, mgr.active_mask(), false, true, &mut q);
    assert_eq!(last_controller_buttons(&mut q) & RIGHT_PAD_CLICK_FLAG, 0);

    push_puck_buttons(7, sc26_btn::RIGHT_PAD_CLICK);
    let d_fresh_right = mgr.drain_reports_with_local_pointer(false, false);
    Sc26Manager::flush_drained_mode(d_fresh_right, mgr.active_mask(), false, true, &mut q);
    assert_ne!(
        last_controller_buttons(&mut q) & RIGHT_PAD_CLICK_FLAG,
        0,
        "fresh right-pad click after physical release must forward normally"
    );
}

#[test]
fn sc26_removal_and_usb_arbitration_pause_emit_pointer_cancel_without_click() {
    use nightjar_policy::sc26_hid::{
        SC26_BLE_PRODUCT_ID, WIRELESS_EVENT_DISCONNECT, WIRELESS_EVENT_REPORT_ID,
    };

    // 1. Sync disconnect while holding a local pad click emits `Cancel` (never `Button { down: false }`).
    let sync_state = Arc::new(Mutex::new(MockState {
        devices: vec![HidDeviceInfo {
            path: "/dev/hidraw-ble-cancel".into(),
            vid: VALVE_VENDOR_ID,
            pid: SC26_BLE_PRODUCT_ID,
            usage_page: HID_VENDOR_USAGE_PAGE,
            interface_number: -1,
            busid: None,
        }],
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut sync_mgr = Sc26Manager::with_backend(Arc::new(MockBackend(Arc::clone(&sync_state))));
    assert!(sync_mgr.scan(&registry, &[], false, 16, true).is_empty());

    let mut r45 = vec![0u8; nightjar_policy::sc26_hid::INPUT_REPORT_WIRELESS_SIZE];
    r45[0] = nightjar_policy::sc26_hid::INPUT_REPORT_WIRELESS_ID;
    r45[2..6].copy_from_slice(&sc26_btn::RIGHT_PAD_CLICK.to_le_bytes());
    sync_state.lock().unwrap().in_reports.push_back(r45);
    let d_down = sync_mgr.drain_reports_with_local_pointer(false, true);
    assert_eq!(
        d_down.local_pointer,
        vec![Sc26PointerEvent::Button {
            primary: true,
            down: true,
        }]
    );

    sync_state
        .lock()
        .unwrap()
        .in_reports
        .push_back(vec![WIRELESS_EVENT_REPORT_ID, WIRELESS_EVENT_DISCONNECT]);
    let d_disc = sync_mgr.drain_reports_with_local_pointer(false, true);
    assert_eq!(
        d_disc.local_pointer,
        vec![Sc26PointerEvent::Cancel],
        "controller disconnect must emit Cancel instead of an on-button release click"
    );
    assert!(
        d_disc
            .local_events
            .iter()
            .any(
                |ev| sdl3_sys::everything::SDL_EventType(unsafe { ev.r#type })
                    == sdl3_sys::everything::SDL_EVENT_GAMEPAD_REMOVED
            )
    );

    // 2. Async worker USB arbitration pause (`WorkerEvent::Paused`) while holding a local pad
    //    click emits `removed_indices` + `Sc26PointerEvent::Cancel` (zero on-button release click),
    //    and cleanly reopens when the USB claim ends.
    let async_state = Arc::new(Mutex::new(MockState {
        devices: vec![sc26_info(SC26_USB_PRODUCT_ID, "1-13")],
        fw_build_time: 0x6A4D_85E3,
        unit_serial: "FXA113",
        ..Default::default()
    }));
    let mut async_mgr = Sc26Manager::with_worker_backend_intervals(
        Arc::new(MockBackend(Arc::clone(&async_state))),
        Duration::from_millis(15),
        Duration::from_secs(60),
    );
    let wait_open = |mgr: &mut Sc26Manager, reg: &Registry| {
        let deadline = Instant::now() + Duration::from_secs(2);
        while mgr.count() < 1 {
            assert!(
                Instant::now() < deadline,
                "worker did not open USB SC26 in time"
            );
            let _ = mgr.scan(reg, &[], false, 16, true);
            let _ = mgr.drain_reports_with_local_pointer(false, true);
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let press_and_hold_right_pad = |mgr: &mut Sc26Manager, reg: &Registry| {
        let mut usb_click = vec![0u8; INPUT_REPORT_SIZE];
        usb_click[0] = INPUT_REPORT_ID;
        usb_click[2..6].copy_from_slice(&sc26_btn::RIGHT_PAD_CLICK.to_le_bytes());
        async_state.lock().unwrap().in_reports.push_back(usb_click);
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let _ = mgr.scan(reg, &[], false, 16, false);
            let d = mgr.drain_reports_with_local_pointer(false, true);
            if d.local_pointer.contains(&Sc26PointerEvent::Button {
                primary: true,
                down: true,
            }) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("worker did not deliver local pad-click press in time");
    };

    wait_open(&mut async_mgr, &registry);
    press_and_hold_right_pad(&mut async_mgr, &registry);

    // Trigger worker-side USB arbitration pause (`UpdateArbitration` -> `WorkerEvent::Paused`).
    let claim = registry.claim(
        registry.owner(),
        usb_arbitration::Forwarded::new(VALVE_VENDOR_ID, SC26_USB_PRODUCT_ID, "1-13"),
    );
    if let super::manager::Sc26Driver::Async {
        worker: Some(w), ..
    } = &async_mgr.driver
    {
        w.send(super::worker::WorkerCmd::UpdateArbitration {
            seq: 1,
            arbitration: registry.clone(),
        });
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_removed_index = false;
    let mut saw_cancel = false;
    while !saw_cancel {
        assert!(
            Instant::now() < deadline,
            "USB arbitration WorkerEvent::Paused did not emit Sc26PointerEvent::Cancel in time"
        );
        let (_, removed_indices, _) = async_mgr.scan_ex(&registry, &[], false, 16, false);
        if removed_indices.contains(&0) {
            saw_removed_index = true;
        }
        let d = async_mgr.drain_reports_with_local_pointer(false, true);
        assert!(
            !d.local_pointer
                .iter()
                .any(|ev| matches!(ev, Sc26PointerEvent::Button { down: false, .. })),
            "USB arbitration pause must never synthesize an on-button release click"
        );
        if d.local_pointer.contains(&Sc26PointerEvent::Cancel) {
            saw_cancel = true;
        } else {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(
        saw_removed_index,
        "WorkerEvent::Paused must also emit removed_indices for SDL_EVENT_GAMEPAD_REMOVED cleanup"
    );

    // Release the USB claim and confirm the controller cleanly reopens.
    drop(claim);
    let _ = async_mgr.arbitrate_hid(&registry, &[], false, 16);
    wait_open(&mut async_mgr, &registry);

    // 3. Async worker physical unplug (`WorkerEvent::Vanished`) while holding a local pad click
    //    emits `removed_indices` + `Sc26PointerEvent::Cancel` (zero on-button release click),
    //    and re-attaching the same path later reopens cleanly without getting killed by the cancel.
    press_and_hold_right_pad(&mut async_mgr, &registry);
    let saved_devices = std::mem::take(&mut async_state.lock().unwrap().devices);
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_vanish_cancel = false;
    let mut saw_vanish_removed = false;
    while !saw_vanish_cancel {
        assert!(
            Instant::now() < deadline,
            "WorkerEvent::Vanished did not emit Sc26PointerEvent::Cancel in time"
        );
        let (_, removed_indices, _) = async_mgr.scan_ex(&registry, &[], false, 16, true);
        if removed_indices.contains(&0) {
            saw_vanish_removed = true;
        }
        let d = async_mgr.drain_reports_with_local_pointer(false, true);
        assert!(
            !d.local_pointer
                .iter()
                .any(|ev| matches!(ev, Sc26PointerEvent::Button { down: false, .. })),
            "controller unplug must never synthesize an on-button release click"
        );
        if d.local_pointer.contains(&Sc26PointerEvent::Cancel) {
            saw_vanish_cancel = true;
        } else {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(saw_vanish_removed);
    assert_eq!(async_mgr.count(), 0);

    async_state.lock().unwrap().devices = saved_devices;
    wait_open(&mut async_mgr, &registry);
    async_mgr.shutdown();
}

#[test]
fn sc26_guide_tap_and_release_never_leak_suppressed_pad_clicks() {
    use nightjar_policy::gamepad_constants::button;
    use rubylight_protocol::steam_controller::{LEFT_PAD_CLICK_FLAG, RIGHT_PAD_CLICK_FLAG};

    let state = Arc::new(Mutex::new(MockState {
        devices: vec![sc26_info(SC26_PUCK_PRODUCT_ID, "1-14")],
        ..Default::default()
    }));
    let registry = Registry::new();
    let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(Arc::clone(&state))));
    let mut q = sunshine_queue();
    assert!(mgr.scan(&registry, &[], false, 16, true).is_empty());

    let push_puck_buttons = |seq: u8, raw_bits: u32| {
        let mut r45 = vec![0u8; nightjar_policy::sc26_hid::INPUT_REPORT_WIRELESS_SIZE];
        r45[0] = nightjar_policy::sc26_hid::INPUT_REPORT_WIRELESS_ID;
        r45[1] = seq;
        r45[2..6].copy_from_slice(&raw_bits.to_le_bytes());
        state.lock().unwrap().in_reports.push_back(r45);
    };

    let last_controller_buttons = |q: &mut InputQueue| -> u32 {
        let pkts = drain(q);
        let pkt = pkts
            .iter()
            .rev()
            .find(|p| pkt_magic(p) == magic::MULTI_CONTROLLER && p.len() >= 34)
            .expect("expected MULTI_CONTROLLER packet");
        let lo = u16::from_le_bytes([pkt[16], pkt[17]]) as u32;
        let hi = u16::from_le_bytes([pkt[30], pkt[31]]) as u32;
        (hi << 16) | lo
    };

    // Link controller in local menu mode and announce for live stream.
    push_puck_buttons(1, 0);
    let _ = mgr.drain_reports_with_local_pointer(false, true);
    let mask = mgr.active_mask();
    mgr.announce_all(mask, false, &mut q);
    let _ = drain(&mut q);

    // 1. User presses & holds BOTH right-pad and left-pad clicks inside a local menu.
    push_puck_buttons(2, sc26_btn::RIGHT_PAD_CLICK | sc26_btn::LEFT_PAD_CLICK);
    let d_menu = mgr.drain_reports_with_local_pointer(false, true);
    Sc26Manager::flush_drained_mode(d_menu, mask, false, false, &mut q);
    assert!(drain(&mut q).is_empty());

    // 2. Leave local menu for live gameplay while BOTH pad clicks stay physically held.
    let _ = mgr.drain_reports_with_local_pointer(false, false);
    assert_eq!(
        mgr.controllers()[0].last_input.buttons & (RIGHT_PAD_CLICK_FLAG | LEFT_PAD_CLICK_FLAG),
        0,
        "leaving local menu must sanitize suppressed pad-click bits out of last_input immediately"
    );

    // 3. Perform a short Guide tap during gameplay while locally initiated pad clicks stay
    //    physically held (with A also held):
    //    3a. Guide down (`STEAM` pressed while pad clicks remain held).
    push_puck_buttons(
        3,
        sc26_btn::RIGHT_PAD_CLICK | sc26_btn::LEFT_PAD_CLICK | sc26_btn::STEAM | sc26_btn::A,
    );
    let d_guide_down = mgr.drain_reports_with_local_pointer(false, false);
    assert_eq!(
        mgr.controllers()[0].last_input.buttons & (RIGHT_PAD_CLICK_FLAG | LEFT_PAD_CLICK_FLAG),
        0,
        "last_input must never retain suppressed pad-click bits during live gameplay"
    );
    Sc26Manager::flush_drained_mode(d_guide_down, mask, false, true, &mut q);
    let down_buttons = last_controller_buttons(&mut q);
    assert_ne!(down_buttons & button::A, 0);
    assert_eq!(
        down_buttons & (RIGHT_PAD_CLICK_FLAG | LEFT_PAD_CLICK_FLAG),
        0,
        "Guide press packet must never leak suppressed pad-click bits"
    );

    //    3b. Guide released quickly (short Guide tap): tap packet sets `button::SPECIAL`.
    push_puck_buttons(
        4,
        sc26_btn::RIGHT_PAD_CLICK | sc26_btn::LEFT_PAD_CLICK | sc26_btn::A,
    );
    let mut d_guide_tap = mgr.drain_reports_with_local_pointer(false, false);
    for ev in &mut d_guide_tap.events {
        if let Sc26QueuedEvent::Input { decoded, .. } = ev {
            decoded.buttons |= button::SPECIAL;
        }
    }
    Sc26Manager::flush_drained_mode(d_guide_tap, mask, false, true, &mut q);
    let tap_buttons = last_controller_buttons(&mut q);
    assert_ne!(tap_buttons & button::SPECIAL, 0);
    assert_ne!(tap_buttons & button::A, 0);
    assert_eq!(
        tap_buttons & (RIGHT_PAD_CLICK_FLAG | LEFT_PAD_CLICK_FLAG),
        0,
        "short Guide tap packet must never leak suppressed pad-click bits"
    );

    //    3c. Guide release (`guide_tick` reconstructs from `last_input` and calls
    //        `send_buttons_override`): zero leaked pad clicks!
    let reconstructed = mgr.controllers()[0].last_input.buttons & !button::SPECIAL;
    assert_eq!(
        reconstructed & (RIGHT_PAD_CLICK_FLAG | LEFT_PAD_CLICK_FLAG),
        0
    );
    mgr.send_buttons_override(0, mask, false, reconstructed, Default::default(), &mut q);
    let rel_buttons = last_controller_buttons(&mut q);
    assert_eq!(rel_buttons & button::SPECIAL, 0);
    assert_ne!(rel_buttons & button::A, 0);
    assert_eq!(
        rel_buttons & (RIGHT_PAD_CLICK_FLAG | LEFT_PAD_CLICK_FLAG),
        0,
        "Guide release override packet must never leak suppressed pad-click bits"
    );

    //    3d. Defense-in-depth: even if `send_buttons_override` is given raw unmasked pad-click
    //        bits while `suppressed_pad_clicks` is set, it MUST still mask them out!
    mgr.send_buttons_override(
        0,
        mask,
        false,
        button::A | RIGHT_PAD_CLICK_FLAG | LEFT_PAD_CLICK_FLAG,
        Default::default(),
        &mut q,
    );
    let raw_override_buttons = last_controller_buttons(&mut q);
    assert_ne!(raw_override_buttons & button::A, 0);
    assert_eq!(
        raw_override_buttons & (RIGHT_PAD_CLICK_FLAG | LEFT_PAD_CLICK_FLAG),
        0,
        "send_buttons_override must always enforce suppressed_pad_clicks"
    );

    // 4. Physically release both pad clicks, then press a fresh right-pad click: both live
    //    reports and Guide-release `send_buttons_override` now forward it normally!
    push_puck_buttons(5, 0);
    let d_rel = mgr.drain_reports_with_local_pointer(false, false);
    Sc26Manager::flush_drained_mode(d_rel, mask, false, true, &mut q);
    let _ = drain(&mut q);

    push_puck_buttons(6, sc26_btn::RIGHT_PAD_CLICK);
    let d_fresh = mgr.drain_reports_with_local_pointer(false, false);
    Sc26Manager::flush_drained_mode(d_fresh, mask, false, true, &mut q);
    assert_ne!(
        last_controller_buttons(&mut q) & RIGHT_PAD_CLICK_FLAG,
        0,
        "fresh pad click after physical release must forward normally"
    );

    let fresh_reconstructed = mgr.controllers()[0].last_input.buttons & !button::SPECIAL;
    mgr.send_buttons_override(
        0,
        mask,
        false,
        fresh_reconstructed,
        Default::default(),
        &mut q,
    );
    assert_ne!(
        last_controller_buttons(&mut q) & RIGHT_PAD_CLICK_FLAG,
        0,
        "Guide release after fresh gameplay pad click must preserve the legitimate pad click"
    );
}

/// The controller's mapping changes what the PC gets and hears of, never what the trackpads, grip
/// touches and the launcher see.
#[test]
fn sc26_plays_with_its_mapping() {
    use crate::gamepad_types::{CTYPE_XBOX, DeadZones, Mapping, PadSettings};
    use nightjar_core::input::packets::button;
    use nightjar_policy::sc26_hid::InputReport;

    let state = Arc::new(Mutex::new(MockState {
        devices: vec![sc26_info(SC26_USB_PRODUCT_ID, "1-2")],
        ..Default::default()
    }));
    let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state)));
    mgr.scan(&Registry::new(), &[], false, 16, true);
    let sc = &mut mgr.controllers_mut()[0];
    let apply = |sc: &Sc26Controller, mut report: InputReport| {
        sc.map_input(&mut report);
        report
    };

    let mut mapping = Mapping::default();
    mapping.buttons[16] = Some(button::A);
    mapping.buttons[17] = Some(button::TOUCHPAD);
    mapping.buttons[18] = Some(0);
    sc.mapping = mapping.clone();
    sc.settings = true.into();
    let (kind, _, sent) = sc.arrival_spec(0, true);
    assert_eq!(kind, LI_CTYPE_STEAM);
    assert_eq!(sent & button::TOUCHPAD, button::TOUCHPAD);
    assert_eq!(
        sent & (button::PADDLE1 | button::PADDLE2 | button::PADDLE3),
        0
    );
    assert_eq!(sent & LEFT_GRIP_TOUCH_FLAG, LEFT_GRIP_TOUCH_FLAG);

    let report = InputReport {
        buttons: button::PADDLE1
            | button::PADDLE2
            | button::PADDLE3
            | button::PADDLE4
            | button::X
            | LEFT_GRIP_TOUCH_FLAG,
        left_trigger: 1,
        right_trigger: 200,
        left_stick: (i16::MIN, i16::MIN),
        right_stick: (100, -7),
        ..Default::default()
    };
    let got = apply(sc, report);
    let expected =
        button::A | button::TOUCHPAD | button::PADDLE4 | button::Y | LEFT_GRIP_TOUCH_FLAG;
    assert_eq!(got.buttons, expected);
    let untouched = InputReport {
        buttons: report.buttons,
        ..got
    };
    // Y turns around for the mapping and back, which has no -32768: its end is sent as -32767.
    let report = InputReport {
        left_stick: (i16::MIN, -i16::MAX),
        ..report
    };
    assert_eq!(untouched, report, "sticks and triggers nothing maps");

    mapping.axes = [3, 4, 1, 2, 6, 5];
    mapping.connect_as = CTYPE_XBOX;
    sc.mapping = mapping;
    sc.settings = PadSettings::default();
    assert_eq!(sc.arrival_spec(0, true).0, CTYPE_XBOX);
    let got = apply(sc, report);
    assert_eq!((got.left_trigger, got.right_trigger), (200, 1));
    assert_eq!(got.left_stick, (100, -7));
    for v in 0..=255 {
        let report = InputReport {
            left_trigger: v,
            ..Default::default()
        };
        assert_eq!(apply(sc, report).right_trigger, v);
    }
    let zones = DeadZones {
        stick: 50,
        ..Default::default()
    };
    sc.mapping = Mapping::default();
    sc.settings.dead_zones = zones;
    assert_eq!(apply(sc, report).right_stick, (0, 0));
}

/// Its reports pass SDL and the main loop by, and come all the time.
#[test]
fn a_steam_controller_counts_as_a_person_only_when_it_is_used() {
    use crate::screen_rest::done_so_far;
    let state = Arc::new(Mutex::new(MockState {
        devices: vec![sc26_info(SC26_USB_PRODUCT_ID, "1-6")],
        ..Default::default()
    }));
    let mut mgr = Sc26Manager::with_backend(Arc::new(MockBackend(state.clone())));
    let mut q = sunshine_queue();
    mgr.scan(&Registry::new(), &[], false, 16, true);
    mgr.announce_all(mgr.active_mask(), true, &mut q);
    let mut report = vec![0u8; INPUT_REPORT_SIZE];
    report[0] = INPUT_REPORT_ID;
    // What happened, the byte it changes with its new value, whether that is the player, and whether
    // the controller is held as it is afterwards.
    for (what, at, value, person, held) in [
        ("at rest", 1, 1, false, false),
        ("its motion sensor", 41, 0x40, false, false),
        ("a stick's drift", 11, 0x08, false, false),
        ("a hand on a grip", 5, 0x10, false, false),
        ("a press", 2, 0x01, true, true),
        ("held on", 1, 2, false, true),
        ("the release", 2, 0, true, false),
        ("a stick pushed", 11, 0x60, true, true),
        ("a stick back", 11, 0, false, false),
        ("the other stick pushed", 17, 0x60, true, true),
        ("back too", 17, 0, false, false),
    ] {
        report[at] = value;
        let done = done_so_far();
        state.lock().unwrap().in_reports.push_back(report.clone());
        let _ = mgr.drain_reports_at(true, Instant::now());
        assert_eq!(done_so_far() != done, person, "{what}");
        assert_eq!(mgr.held(), held, "{what}");
    }
}
