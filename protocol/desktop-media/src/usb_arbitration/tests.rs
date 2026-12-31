//! Unit tests for USB forwarding arbitration: claims and their release paths, the pause rule,
//! and the busid behind a sysfs path.

use std::sync::atomic::AtomicU32;

use super::*;

/// A device claimed at generation 1.
fn device(busid: &str, vid: u16, pid: u16) -> Forwarded {
    Forwarded { since: 1, ..Forwarded::new(vid, pid, busid) }
}

/// A pad open since before any claim.
fn pad(vid: u16, pid: u16, busid: Option<&str>) -> PadIdentity {
    PadIdentity { vid, pid, busid: busid.map(str::to_owned), seen: 0 }
}

fn busids(registry: &Registry) -> Vec<String> {
    registry.forwarded().into_iter().map(|d| d.busid).collect()
}

#[test]
fn a_claim_is_released_once_by_release_or_drop() {
    let registry = Registry::new();
    let start = registry.generation();
    let claim = registry.claim(1, device("1-2", 0x054c, 0x0ce6));
    assert_eq!(busids(&registry), vec!["1-2"]);
    assert_eq!(registry.forwarded()[0].since, registry.generation(), "the claim's own generation");
    assert_eq!(registry.generation(), start + 1);
    claim.release();
    assert!(registry.forwarded().is_empty());
    assert_eq!(registry.generation(), start + 2);
    claim.release();
    drop(claim);
    assert_eq!(registry.generation(), start + 2, "released once: no more changes");

    {
        let _dropped = registry.claim(1, device("1-3", 1, 2));
        assert_eq!(registry.forwarded().len(), 1);
    }
    assert!(registry.forwarded().is_empty(), "a dropped claim lets go");
}

#[test]
fn the_end_of_a_stream_releases_its_claims_and_no_other() {
    let registry = Registry::new();
    let (ours, theirs) = (registry.owner(), registry.owner());
    assert_ne!(ours, theirs);
    let a = registry.claim(ours, device("1-2", 1, 2));
    let _b = registry.claim(ours, device("1-3", 1, 2));
    let _c = registry.claim(theirs, device("2-1", 3, 4));
    registry.release_owner(ours);
    assert_eq!(busids(&registry), vec!["2-1"]);
    let generation = registry.generation();
    a.release();
    registry.release_owner(ours);
    assert_eq!(registry.generation(), generation, "nothing left to release changes nothing");
}

/// A device that counts how often it was closed.
#[derive(Default)]
struct Counted {
    closes: AtomicU32,
    /// Not given back while the PC is locked.
    stays: bool,
}

impl UsbDevice for Counted {
    fn describe(&self) -> wire::Device {
        wire::Device { busid: "1-2".into(), ..Default::default() }
    }

    fn submit(&self, _: Transfer, done: Completion) {
        done.complete(nightjar_core::usb::Reply::failed(wire::EPROTO));
    }

    fn unlink(&self, _: u32) {}

    fn close(&self) {
        self.closes.fetch_add(1, Ordering::SeqCst);
    }

    fn give_back(&self) -> bool {
        if !self.stays {
            self.close();
        }
        !self.stays
    }
}

#[test]
fn a_controller_plays_in_the_stream_while_the_pc_is_locked() {
    let registry = Registry::new();
    let counted = Arc::new(Counted::default());
    let waiting = Arbitrated::wrap(counted.clone(), registry.claim(1, device("1-2", 1, 2)));
    assert!(waiting.give_back());
    assert_eq!(counted.closes.load(Ordering::SeqCst), 1);
    assert!(
        registry.forwarded().is_empty(),
        "nothing pauses it any more"
    );
    // Opened again for the PC. What ends with the attachment then leaves the new claim alone.
    let again = Arbitrated::wrap(
        Arc::new(Counted::default()),
        registry.claim(1, device("1-2", 1, 2)),
    );
    waiting.close();
    assert_eq!(registry.forwarded().len(), 1);
    drop(again);

    let headset = Arbitrated::wrap(
        Arc::new(Counted {
            stays: true,
            ..Default::default()
        }),
        registry.claim(1, device("1-3", 1, 2)),
    );
    assert!(!headset.give_back());
    assert_eq!(registry.forwarded().len(), 1, "still the PC's");
}

#[test]
fn closing_or_dropping_a_forwarded_device_releases_its_claim() {
    let registry = Registry::new();
    let counted = Arc::new(Counted::default());
    let device = Arbitrated::wrap(counted.clone(), registry.claim(1, self::device("1-2", 1, 2)));
    assert_eq!(device.describe().busid, "1-2");
    device.close();
    assert_eq!(counted.closes.load(Ordering::SeqCst), 1, "the device let go");
    assert!(registry.forwarded().is_empty(), "the close released the claim");
    // The forwarder keeps ended attachments' devices: the claim is gone all the same.
    drop(device);

    let held = Arbitrated::wrap(Arc::new(Counted::default()), registry.claim(1, self::device("1-3", 1, 2)));
    assert_eq!(registry.forwarded().len(), 1);
    drop(held);
    assert!(registry.forwarded().is_empty(), "a device dropped without a close releases its claim too");
}

#[test]
fn waiting_for_the_gamepads_ends_at_once_unwatched_and_at_the_limit_otherwise() {
    let registry = Registry::new();
    let claim = registry.claim(1, device("1-2", 1, 2));
    assert!(claim.wait_applied(Duration::from_secs(5)), "nobody watches: no wait");
    registry.watch();
    let started = Instant::now();
    assert!(!claim.wait_applied(Duration::from_millis(30)));
    assert!(started.elapsed() < Duration::from_secs(2));
    registry.applied(registry.generation());
    assert!(claim.wait_applied(Duration::from_millis(30)));
}

#[test]
fn a_pad_pauses_only_while_a_claim_matches_it() {
    let dualsense = (0x054c, 0x0ce6);
    // Known busid: exactly that port.
    let forwarded = [device("1-2", dualsense.0, dualsense.1)];
    let pads = [pad(dualsense.0, dualsense.1, Some("1-2")), pad(dualsense.0, dualsense.1, Some("1-3"))];
    assert_eq!(paused(&pads, &forwarded), vec![true, false]);
    assert_eq!(paused(&pads, &[]), vec![false, false], "no forwarding: nothing paused");
    assert_eq!(paused(&[pad(0x045e, 0x0b12, Some("1-2"))], &forwarded), vec![false], "another model on that port");

    // Unknown busid: only the one pad of the model, with one such device forwarded.
    assert_eq!(paused(&[pad(dualsense.0, dualsense.1, None)], &forwarded), vec![true]);
    let twins = [pad(dualsense.0, dualsense.1, None), pad(dualsense.0, dualsense.1, None)];
    assert_eq!(paused(&twins, &forwarded), vec![false, false], "two of a model: no guess");
    let two_forwarded = [device("1-2", dualsense.0, dualsense.1), device("1-3", dualsense.0, dualsense.1)];
    assert_eq!(paused(&[pad(dualsense.0, dualsense.1, None)], &two_forwarded), vec![false]);
    assert_eq!(paused(&[pad(0, 0, None)], &[device("1-2", 0, 0)]), vec![false], "no vendor or product: no guess");
    // A busid-known pad of the model accounts for the claim; the unknown one stays.
    let mixed = [pad(dualsense.0, dualsense.1, Some("1-2")), pad(dualsense.0, dualsense.1, None)];
    assert_eq!(paused(&mixed, &forwarded), vec![true, false]);
    // One that arrived after the claim (another of the model waking up) is never guessed.
    let newcomer = PadIdentity { seen: 1, ..pad(dualsense.0, dualsense.1, None) };
    assert_eq!(paused(&[newcomer], &forwarded), vec![false]);
    let unknown_since = PadIdentity { seen: u64::MAX, ..pad(dualsense.0, dualsense.1, None) };
    assert_eq!(paused(&[unknown_since], &forwarded), vec![false]);
}

#[test]
fn the_plan_pauses_open_pads_and_resumes_paused_ones_when_their_claim_ends() {
    let forwarded = [device("1-2", 1, 2)];
    let open = [(10, pad(1, 2, Some("1-2"))), (11, pad(3, 4, Some("1-3")))];
    assert_eq!(plan(&open, &[], &forwarded), Plan { pause: vec![10], resume: vec![] });
    let paused_pads = [(10, pad(1, 2, Some("1-2")))];
    let still = plan(&open[1..], &paused_pads, &forwarded);
    assert_eq!(still, Plan { pause: vec![], resume: vec![] }, "still forwarded: stays paused");
    assert_eq!(plan(&open[1..], &paused_pads, &[]), Plan { pause: vec![], resume: vec![10] }, "forwarding stopped: reopened");
    assert_eq!(plan(&open[1..], &paused_pads, &[device("1-5", 1, 2)]).resume, vec![10], "another port's claim doesn't hold it");
}

#[test]
fn the_busid_is_the_step_before_the_first_interface() {
    let event = "/sys/devices/pci0000:00/0000:00:14.0/usb1/1-2/1-2:1.0/0003:054C:0CE6.0005/input/input20/event5";
    assert_eq!(busid_in_sysfs_path(event).as_deref(), Some("1-2"));
    let behind_hub = "/sys/devices/pci0000:00/0000:00:14.0/usb3/3-1/3-1.4/3-1.4:1.3/0003:054C:0CE6.0007/hidraw/hidraw3";
    assert_eq!(busid_in_sysfs_path(behind_hub).as_deref(), Some("3-1.4"));
    assert_eq!(busid_in_sysfs_path("/sys/devices/virtual/input/input9/event9"), None, "not USB");
    assert_eq!(busid_in_sysfs_path("/sys/devices/platform/i8042/serio0/input/input3/event3"), None);
    assert_eq!(busid_in_sysfs_path("/sys/devices/pci0000:00/0000:00:14.0/usb1/1-2"), None, "no interface below");
}

#[test]
fn opening_claims_stay_marked_until_finish_opening_or_drop() {
    let registry = Registry::new();
    let start = registry.generation();
    let claim = registry.claim_opening(1, device("1-2.2", 0x28de, 0x1304));
    assert!(registry.any_opening());
    assert_eq!(registry.generation(), start + 1);
    claim.finish_opening();
    assert!(!registry.any_opening());
    assert_eq!(registry.generation(), start + 2);
    claim.finish_opening();
    assert_eq!(registry.generation(), start + 2, "idempotent once finished");
    drop(claim);
    assert!(!registry.any_opening());

    let dropped = registry.claim_opening(1, device("1-2.3", 0x054c, 0x0ce6));
    assert!(registry.any_opening());
    drop(dropped);
    assert!(!registry.any_opening());
}

#[test]
fn windows_device_path_extracts_pnp_instance_id() {
    let puck_col = r"\\?\HID#VID_28DE&PID_1304&MI_02&Col03#8&1234abcd&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
    assert_eq!(
        windows_instance_id_from_device_path(puck_col).as_deref(),
        Some(r"HID\VID_28DE&PID_1304&MI_02&Col03\8&1234abcd&0&0000")
    );
    assert_eq!(windows_instance_id_from_device_path("/dev/hidraw3"), None);
}

/// A forwarded controller's presses are not seen here, so the screen's timer has to know of it.
#[test]
fn a_forwarded_controller_counts_as_input_as_long_as_it_is_forwarded() {
    struct Classed(u16, u8);
    impl UsbDevice for Classed {
        fn describe(&self) -> wire::Device {
            wire::Device { vendor: self.0, ..Default::default() }
        }
        fn class(&self) -> u8 {
            self.1
        }
        fn submit(&self, _: Transfer, _: Completion) {}
        fn unlink(&self, _: u32) {}
        fn close(&self) {}
    }
    for (vendor, class, input) in [
        (0x1234, 0x03, true),  // HID
        (0x045E, 0xFF, true),  // An Xbox controller
        (0x054C, 0x01, true),  // A DualSense, whose first interface is its sound
        (0x1234, 0x00, true),  // Not told
        (0x1234, 0x01, false), // A headset
        (0x1234, 0x08, false), // A drive
        (0x1234, 0x0E, false), // A camera
    ] {
        let registry = Registry::new();
        let done = crate::screen_rest::done_so_far();
        let device = Arbitrated::wrap(
            Arc::new(Classed(vendor, class)),
            registry.claim(1, self::device("1-2", vendor, 2)),
        );
        assert_eq!(registry.takes_input(), input, "{vendor:04x} {class:02x}");
        assert_eq!(crate::screen_rest::done_so_far() != done, input, "attaching it");
        device.close();
        assert!(!registry.takes_input());
    }
}
