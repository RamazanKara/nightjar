//! Unit tests for USB forwarding device selection, libusb state transitions and labels.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use nightjar_core::usb::{wire, Reply};
use rusb::TransferType;
use rusb::constants::{LIBUSB_ERROR_NO_DEVICE, LIBUSB_ERROR_PIPE};

use super::libusb::*;
use super::*;

#[test]
fn a_device_the_helper_has_stays_in_the_list_though_libusb_leaves_it_out() {
    use crate::usb_macos::Node;
    let node = |pid: u16, location: u32, name: Option<&str>| Node { vid: 0x044f, pid, location, name: name.map(str::to_owned) };
    let nodes = [node(0xb10a, 0x0113_2000, Some("Thrustmaster T.16000M")), node(0xb687, 0x0113_4000, Some("A keyboard")), node(0x0001, 0x0100_0000, None)];
    let listed = [Local { busid: "1-1.3.4".into(), vid: 0x044f, pid: 0xb687, name: "A keyboard".into(), blocked: None, kernel: false, usbipd: UsbipdOffer::None }];
    let stick = |name: &str| Local { busid: "1-1.3.2".into(), vid: 0x044f, pid: 0xb10a, name: name.into(), blocked: None, kernel: false, usbipd: UsbipdOffer::None };
    // The helper has the stick: macOS hands Nightjar no handle to it, so libusb lists the
    // keyboard alone. The stick's row comes from macOS's registry, where the helper found it.
    assert_eq!(held_by_helper(&nodes, &["1-1.3.2".to_owned()], &listed), [stick("Thrustmaster T.16000M")]);
    // One libusb does list is not there twice, however often it is held.
    assert_eq!(held_by_helper(&nodes, &["1-1.3.4".to_owned(), "1-1.3.2".to_owned(), "1-1.3.2".to_owned()], &listed), [stick("Thrustmaster T.16000M")]);
    // Nothing the helper does not have is added: another program's device stays as libusb has it.
    assert_eq!(held_by_helper(&nodes, &[], &listed), []);
    // Unplugged while the helper had it: macOS no longer has it either.
    assert_eq!(held_by_helper(&nodes[1..], &["1-1.3.2".to_owned()], &listed), []);
    // One that reported no name is called as the list calls any such device.
    assert_eq!(held_by_helper(&[node(0xb10a, 0x0113_2000, None)], &["1-1.3.2".to_owned()], &listed), [stick("USB device 044f:b10a")]);
}

#[test]
fn busids_follow_linux() {
    assert_eq!(busid(1, &[2]), "1-2");
    assert_eq!(busid(3, &[1, 4, 2]), "3-1.4.2");
    assert!(wire::valid_busid(&busid(255, &[15, 15, 15, 15, 15, 15, 15])));
}

#[test]
fn a_device_is_named_by_its_vendor_and_product_strings() {
    let name = |maker: Option<&str>, product: Option<&str>| full_name(maker.map(str::to_owned), product.map(str::to_owned));
    assert_eq!(name(Some("Thrustmaster"), Some("T.16000M")).as_deref(), Some("Thrustmaster T.16000M"));
    // A product that names its vendor already is not given it twice.
    assert_eq!(name(Some("Wacom"), Some("Wacom Intuos Pro")).as_deref(), Some("Wacom Intuos Pro"));
    assert_eq!(name(None, Some("T.16000M")).as_deref(), Some("T.16000M"));
    assert_eq!(name(Some("Thrustmaster"), None).as_deref(), Some("Thrustmaster"));
    assert_eq!(name(None, None), None);
}

/// The PC takes at most 64 bytes of a device's name and refuses an attach with more. A device's
/// own vendor and product strings can be longer together, so the name is cut at a character
/// for the PC instead of failing the attach.
#[test]
fn a_name_too_long_for_the_pc_is_cut_at_a_character() {
    use nightjar_core::control::ClientMessage;
    use nightjar_core::usb::UsbMessage;
    use rubylight_protocol::usb::MAX_NAME_BYTES;

    let fits = |name: &str| ClientMessage::Usb(UsbMessage::AttachRequest { request_id: 1, vid: 0x044f, pid: 0xb10a, class: 0, speed: 2, busid: "1-1.3.2".to_owned(), name: name.to_owned() }).is_valid();
    assert_eq!(sent_name("Thrustmaster T.16000M"), "Thrustmaster T.16000M");
    let exact = "x".repeat(MAX_NAME_BYTES);
    assert_eq!(sent_name(&exact), exact);
    let long = full_name(Some("A Vendor With A Long Registered Company Name Ltd.".to_owned()), Some("Its Product With A Longer Descriptive Name Still".to_owned())).unwrap();
    assert!(long.len() > MAX_NAME_BYTES && !fits(&long), "as the device reported it, the PC refuses it");
    let sent = sent_name(&long);
    assert!(sent.len() <= MAX_NAME_BYTES && long.starts_with(sent) && !sent.ends_with(' '), "{sent:?}");
    assert!(fits(sent));
    // A character that lies across the limit is left out whole.
    let wide = format!("{}é and more", "x".repeat(MAX_NAME_BYTES - 1));
    assert_eq!(sent_name(&wide), "x".repeat(MAX_NAME_BYTES - 1));
    assert!(fits(sent_name(&wide)));
    assert_eq!(sent_name(""), "");
}

fn plugged(busid: &str, vid: u16, pid: u16, blocked: Option<Blocked>) -> Local {
    Local { busid: busid.into(), vid, pid, name: format!("{vid:04x}:{pid:04x}"), blocked, kernel: false, usbipd: UsbipdOffer::None }
}

#[test]
fn automatic_devices_attach_once_per_plug_in_on_any_port_and_retry_failures() {
    use std::time::{Duration, Instant};
    use super::auto::auto_due;

    assert_eq!(auto_key(0x28de, 0x1304), "28de:1304");
    let auto = vec![auto_key(0x28de, 0x1304), auto_key(0x045e, 0x0719)];
    let puck = plugged("1-2", 0x28de, 0x1304, None);
    let receiver = plugged("1-3", 0x045e, 0x0719, Some(Blocked::NoWinUsb("xusb22".into())));
    let tablet = plugged("1-4", 0x056a, 0x0374, None);
    let mut tried = HashMap::new();
    let local = [puck.clone(), receiver, tablet];
    let t0 = Instant::now();
    // Only the listed one that can be forwarded; not the unlisted tablet or the blocked receiver.
    assert_eq!(auto_due(&local, &auto, &[], &[], |_| false, &mut tried, t0), vec![(puck.clone(), Route::Direct)]);
    // Not again while it stays plugged in and attach succeeded / was user-detached.
    assert!(auto_due(&local, &auto, &[], &[], |_| false, &mut tried, t0 + Duration::from_secs(30)).is_empty());
    // Failed automatic attach retries after cooldown while staying plugged in.
    tried.insert("1-2".into(), Some(t0 + Duration::from_secs(10)));
    assert!(auto_due(&local, &auto, &[], &[], |_| false, &mut tried, t0 + Duration::from_secs(5)).is_empty());
    assert_eq!(auto_due(&local, &auto, &[], &[], |_| false, &mut tried, t0 + Duration::from_secs(10)), vec![(puck, Route::Direct)]);
    // Unplugged, then plugged into another port: attached again immediately.
    assert!(auto_due(&[], &auto, &[], &[], |_| false, &mut tried, t0).is_empty());
    let moved = plugged("2-1", 0x28de, 0x1304, None);
    assert_eq!(auto_due(std::slice::from_ref(&moved), &auto, &[], &[], |_| false, &mut tried, t0), vec![(moved.clone(), Route::Direct)]);
    // One the user attached already is left alone.
    let mut fresh = HashMap::new();
    assert!(auto_due(&[moved], &auto, &[], &[], |busid| busid == "2-1", &mut fresh, t0).is_empty());
}

#[test]
fn a_cancelled_password_prompt_stops_the_automatic_attach_until_the_user_acts() {
    use std::time::Instant;
    use super::auto::{auto_due, hushed_on_password_failure, note_password_failed};

    let quiet = Mutex::new(Vec::new());
    let deck = plugged("3-1", 0x28de, 0x1205, None);
    // Another failure leaves it to the retry cooldown, as before.
    assert!(hushed_on_password_failure::<()>(&quiet, &deck, || Err("busy".into())).is_err());
    assert!(quiet.lock().unwrap().is_empty());
    assert!(hushed_on_password_failure(&quiet, &deck, || Ok(())).is_ok());
    assert!(quiet.lock().unwrap().is_empty());
    // pkexec's prompt was cancelled during the open: hushed, once.
    for _ in 0..2 {
        let cancelled = hushed_on_password_failure::<()>(&quiet, &deck, || {
            note_password_failed();
            Err("cancelled".into())
        });
        assert_eq!(cancelled.unwrap_err(), "cancelled", "the user still hears why");
    }
    assert_eq!(*quiet.lock().unwrap(), vec![auto_key(0x28de, 0x1205)]);
    // The automatic attach leaves it alone, also after the cooldown or another plug-in.
    let hushed = quiet.lock().unwrap().clone();
    let auto = vec![auto_key(0x28de, 0x1205), auto_key(0x28de, 0x1304)];
    let puck = plugged("1-2", 0x28de, 0x1304, None);
    let mut tried = HashMap::new();
    let local = [deck.clone(), puck.clone()];
    assert_eq!(auto_due(&local, &auto, &[], &hushed, |_| false, &mut tried, Instant::now()), vec![(puck, Route::Direct)], "other devices still attach");
    assert!(auto_due(&[plugged("4-2", 0x28de, 0x1205, None)], &auto, &[], &hushed, |_| false, &mut HashMap::new(), Instant::now()).is_empty());
    // A user action (Attach, or Automatic ticked again) takes it off the list.
    quiet.lock().unwrap().retain(|k| *k != auto_key(deck.vid, deck.pid));
    assert_eq!(auto_due(std::slice::from_ref(&deck), &auto, &[], &quiet.lock().unwrap(), |_| false, &mut HashMap::new(), Instant::now()), vec![(deck, Route::Direct)]);
}

#[test]
fn an_answer_counts_for_the_model_at_the_port_alone() {
    let forwarder = Forwarder::new(|_| Ok(()), |_| Err("unused".into()), || {});
    let mut panel = Panel::new(forwarder, true, vec![], vec![]);
    let shown = plugged("1-2", 0x044f, 0xb10a, None);
    let next = plugged("1-3", 0x046d, 0xc24f, None);
    panel.found(vec![shown.clone(), next.clone()]);
    panel.keep_here("1-2", Kind::Stick);
    assert!(panel.answers(&auto_key(shown.vid, shown.pid)).keep);
    assert!(!panel.answers(&auto_key(next.vid, next.pid)).keep);
    assert_eq!(panel.take_ignored_change(), Some(vec![auto_key(shown.vid, shown.pid)]));
    // Nothing is plugged in at that port any more: nothing is answered.
    panel.keep_here("1-4", Kind::Wheel);
    assert_eq!(panel.take_ignored_change(), None);
}

/// A password that was not given, or a device that cannot be opened, is no yes for every stream after it.
#[test]
fn a_yes_counts_once_the_device_could_be_opened() {
    use nightjar_core::usb::{Blocking, fake::FakeDevice};
    let forwarder = Forwarder::new(|_| Ok(()), |_| Err("unused".into()), || {});
    let wheel = plugged("250-9", 0x046d, 0xc24f, None);
    let key = auto_key(wheel.vid, wheel.pid);
    let mut panel = Panel::new(forwarder, true, vec![], vec![key.clone()]);
    panel.found(vec![wheel.clone()]);
    // Nothing is plugged in at that port, so it cannot be opened.
    panel.use_on_pc("250-9", Kind::Wheel);
    let began = std::time::Instant::now();
    while panel.stand("250-9").0 == Stand::OnItsWay && began.elapsed() < Duration::from_secs(20) {
        assert_eq!(panel.take_auto_change(), None);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(panel.stand("250-9").0, Stand::Failed);
    assert_eq!(panel.take_auto_change(), None);
    assert_eq!(panel.answers(&key), Answers::default());

    panel.opening().busids.push("250-9".into());
    panel.said_yes.push((wheel, Kind::Wheel));
    assert_eq!(panel.take_auto_change(), None, "the system still asks");
    panel.forwarder.attach(Arc::new(Blocking::new(FakeDevice::new("250-9"))), "Wheel").unwrap();
    panel.opening().finish("250-9");
    assert_eq!(panel.take_auto_change(), Some(vec![key]));
}

#[test]
fn a_game_that_keeps_the_marked_devices_here_leaves_the_lists_alone() {
    let forwarder = Forwarder::new(|_| Ok(()), |_| Err("unused".into()), || {});
    let wheel = plugged("1-2", 0x046d, 0xc24f, None);
    let key = auto_key(wheel.vid, wheel.pid);
    let mut panel = Panel::new(forwarder, false, vec![key.clone()], vec![]);
    assert!(panel.auto_thread.is_none());
    panel.found(vec![wheel]);
    panel.bring_along("1-2", Kind::Wheel, true);
    panel.keep_here("1-2", Kind::Wheel);
    assert_eq!(panel.take_auto_change(), None);
    assert_eq!(panel.take_ignored_change(), None);
    assert!(!panel.answers(&key).along, "it stays here in this game");
    assert_eq!(*panel.auto(), [key]);
}

#[test]
fn attach_now_refuses_ended_forwarder_without_claiming_arbitration() {
    let forwarder = nightjar_core::usb::Forwarder::new(
        |_| Ok(()),
        |_| Err("unused".into()),
        || {},
    );
    assert!(!forwarder.is_ended());
    forwarder.end();
    assert!(forwarder.is_ended());
    let local = plugged("1-2", 0x28de, 0x1304, None);
    let err = attach_now(&forwarder, 9_999_999, Route::Direct, false, &local).unwrap_err();
    assert_eq!(err, attach_error(&AttachError::Ended));
}

/// A stream's panel whose messages to the PC the test sees, without a device of its own here.
fn panel_with(sent: &Arc<Mutex<Vec<nightjar_core::usb::UsbMessage>>>) -> Panel {
    let sent = sent.clone();
    let send = move |message| {
        let nightjar_core::control::ClientMessage::Usb(message) = message else {
            panic!("sent {message:?}")
        };
        sent.lock().unwrap().push(message);
        Ok(())
    };
    Panel::new(
        Forwarder::new(send, |_| Err("unused".into()), || {}),
        false,
        vec![],
        vec![],
    )
}

#[test]
fn a_device_the_pc_takes_after_its_sign_in_is_opened_again_or_says_why_not() {
    use nightjar_core::usb::{Blocking, UsbMessage, fake::FakeDevice};
    let sent = Arc::new(Mutex::new(Vec::new()));
    let panel = panel_with(&sent);
    let ask = |busid: &str| {
        panel
            .forwarder
            .attach(Arc::new(Blocking::new(FakeDevice::new(busid))), "Pad")
            .unwrap()
    };
    let ready = |request_id| UsbMessage::TunnelReady {
        request_id,
        token: [7; 16],
    };
    // Taken at once: nothing was given back, so nothing is opened again.
    let at_once = ask("250-1");
    assert_eq!(panel.on_message(ready(at_once)), None);

    let waited = ask("250-2");
    let locked = UsbMessage::Status {
        request_id: waited,
        state: UsbState::Waiting,
        reason: UsbReason::Locked,
    };
    assert_eq!(panel.on_message(locked), None);
    let again = panel
        .on_message(ready(waited))
        .expect("the PC takes it now");
    assert_eq!(
        (again.request_id, phase_label(&again.phase).as_str()),
        (waited, "Connecting")
    );
    assert_eq!(panel.on_message(ready(waited)), None, "once");

    // It is gone: the stream says so, and the PC waits for nothing.
    panel.open_again(again);
    let until = std::time::Instant::now() + Duration::from_secs(30);
    let why = loop {
        if let (Stand::Failed, Some(why)) = panel.stand("250-2") {
            break why;
        }
        assert!(std::time::Instant::now() < until, "nothing said");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(!why.is_empty());
    assert!(
        sent.lock()
            .unwrap()
            .contains(&UsbMessage::Detach { request_id: waited })
    );
    assert!(panel.attachments().iter().all(|a| !a.is_active() || a.busid != "250-2"));
}

#[test]
fn a_device_plugged_in_anew_by_its_return_gets_a_moment() {
    let calls = std::cell::Cell::new(0);
    let up_at = |up: u32| {
        calls.set(0);
        tried_again(
            Duration::ZERO,
            || calls.get() < 5,
            || {
                calls.set(calls.get() + 1);
                if calls.get() >= up {
                    Ok(calls.get())
                } else {
                    Err(format!("try {}", calls.get()))
                }
            },
        )
    };
    assert_eq!(up_at(1), Some(Ok(1)));
    assert_eq!(up_at(3), Some(Ok(3)));
    assert_eq!(
        up_at(9),
        Some(Err("try 3".into())),
        "then the user hears why"
    );
    // The PC gave up or the user detached it meanwhile: nothing is opened any more.
    assert_eq!(
        tried_again(
            Duration::ZERO,
            || false,
            || -> Result<(), String> { panic!("opened") }
        ),
        None
    );
}

/// The native answer with these features and the usb permission.
fn native(features: &str, usb: bool) -> NativeCapabilities {
    serde_json::from_str(&format!(
        "{{\"api_version\":1,\"host\":{{\"name\":\"PC\",\"version\":\"3.0.0\",\"unique_id\":\"uid\"}},\"features\":[{features}],\
         \"permissions\":{{\"list\":true,\"view\":true,\"launch\":true,\"host_control\":false,\"usb\":{usb}}}}}"
    ))
    .expect("the answer parses")
}

#[test]
fn the_stream_controls_offer_usb_devices_only_when_the_pc_does() {
    let info = |extra: &str| {
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><hostname>PC</hostname><uniqueid>uid</uniqueid>\
             <HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>1</PairStatus><currentgame>0</currentgame>\
             <state>SUNSHINE_SERVER_FREE</state>{extra}</root>"
        );
        nightjar_policy::http::ServerInfo::parse(&xml, 47989).unwrap().capabilities
    };
    let caps = info("<RustHostVersion>3.0.0</RustHostVersion><NativeApiVersion>1</NativeApiVersion>");
    let offered = |native| refusal(offer(&caps, Some(native)));
    assert_eq!(offered(Ok(native("\"usb\"", true))), None);
    assert_eq!(
        offered(Ok(native("\"usb\"", false))),
        Some("This PC has not allowed USB devices for this device. On the PC, open the web UI’s Devices page and allow USB devices for it.")
    );
    // The permission alone is no offer: an older host turned USB forwarding off. Nobody asked.
    let off = offer(&caps, Some(Ok(native("\"files.upload\"", true))));
    assert_eq!((off, refusal(off)), (Offer::NONE, None));
    assert_eq!(offered(Err("timed out".into())), Some("Could not ask the PC whether it forwards USB devices."));
    // A host without the native API is not asked, and offers nothing.
    let old = info("<RustHostVersion>2.6.4</RustHostVersion>");
    assert_eq!(refusal(offer(&old, None)), None);
    assert!(!old.has(Feature::NativeApi));
}

#[test]
fn a_pc_that_is_not_ready_says_what_is_missing() {
    let caps = nightjar_policy::http::ServerInfo::parse(
        "<root status_code=\"200\"><hostname>PC</hostname><uniqueid>uid</uniqueid><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort>\
         <PairStatus>1</PairStatus><currentgame>0</currentgame><state>SUNSHINE_SERVER_FREE</state><RustHostVersion>8.3.2</RustHostVersion>\
         <NativeApiVersion>1</NativeApiVersion></root>",
        47989,
    ).unwrap().capabilities;
    let told = |state, listed: bool, permission| {
        let mut native = native(if listed { "\"usb\"" } else { "" }, permission);
        native.capabilities.usb = Some(nightjar_core::http::native_api::usb::UsbHost { version: 2, state });
        offer(&caps, Some(Ok(native)))
    };
    let ready = told(UsbHostState::Ready, true, true);
    assert!(ready.availability.is_supported() && refusal(ready).is_none());
    let mut said = std::collections::HashSet::new();
    for state in [UsbHostState::NeedsSetup, UsbHostState::SettingUp, UsbHostState::NeedsRestart, UsbHostState::NeedsAdministrator, UsbHostState::Off] {
        let offer = told(state, state == UsbHostState::NeedsRestart, true);
        assert!(!offer.availability.is_supported(), "{state:?}");
        assert!(said.insert(refusal(offer).unwrap()), "{state:?} has words of its own");
    }
    assert!(refusal(told(UsbHostState::NotAllowed, true, false)).unwrap().contains("has not allowed"));
}

#[test]
fn a_locked_pc_and_the_pcs_new_reasons_have_words_of_their_own() {
    assert!(phase_label(&Phase::Waiting { reason: UsbReason::Locked }).contains("signs in"));
    assert!(!phase_failed(&Phase::Waiting { reason: UsbReason::Locked }));
    let refused = |reason| phase_label(&Phase::Ended { state: UsbState::Refused, reason, error: None });
    for reason in [UsbReason::Locked, UsbReason::NetworkAdapter, UsbReason::TooMany] {
        assert_ne!(refused(reason), refused(UsbReason::None), "{reason:?}");
    }
    // The first thing to do once the driver failed before Windows restarted.
    let failed = |reason| phase_label(&Phase::Ended { state: UsbState::Failed, reason, error: None });
    assert!(failed(UsbReason::Restart).starts_with("Restart the PC once"));
    assert_ne!(failed(UsbReason::Restart), failed(UsbReason::Driver));
}

#[test]
fn state_changing_requests_go_to_libusb() {
    assert_eq!(standard(&[0x00, 9, 1, 0, 0, 0, 0, 0]), Some(Standard::SetConfiguration(1)));
    assert_eq!(standard(&[0x01, 11, 1, 0, 2, 0, 0, 0]), Some(Standard::SetInterface { interface: 2, setting: 1 }));
    assert_eq!(standard(&[0x02, 1, 0, 0, 0x81, 0, 0, 0]), Some(Standard::ClearHalt(0x81)));
    assert_eq!(standard(&[0x23, 3, 4, 0, 1, 0, 0, 0]), Some(Standard::PortReset));
    // GET_DESCRIPTOR, a class request, CLEAR_FEATURE and SET_FEATURE of other features pass through.
    assert_eq!(standard(&[0x80, 6, 0, 1, 0, 0, 18, 0]), None);
    assert_eq!(standard(&[0x21, 9, 0, 2, 0, 0, 8, 0]), None);
    assert_eq!(standard(&[0x02, 1, 1, 0, 0x81, 0, 0, 0]), None);
    assert_eq!(standard(&[0x23, 3, 8, 0, 1, 0, 0, 0]), None);
}

/// A handle that logs what it is asked, and fails what the test says.
#[derive(Default)]
struct Fake {
    log: std::cell::RefCell<Vec<String>>,
    set: Option<rusb::Error>,
    /// Fails the next claim, once.
    claim: std::cell::Cell<Option<rusb::Error>>,
    reset: Option<rusb::Error>,
}

impl Fake {
    fn note(&self, call: String, result: Option<rusb::Error>) -> rusb::Result<()> {
        self.log.borrow_mut().push(call);
        result.map_or(Ok(()), Err)
    }
    fn calls(&self) -> Vec<String> {
        std::mem::take(&mut self.log.borrow_mut())
    }
}

impl Configure for Fake {
    fn claim_interface(&self, interface: u8) -> rusb::Result<()> { self.note(format!("claim {interface}"), self.claim.take()) }
    fn release_interface(&self, interface: u8) -> rusb::Result<()> { self.note(format!("release {interface}"), None) }
    fn set_auto_detach_kernel_driver(&self, on: bool) -> rusb::Result<()> { self.note(format!("detach {on}"), None) }
    fn attach_kernel_driver(&self, interface: u8) -> rusb::Result<()> { self.note(format!("attach {interface}"), None) }
    fn set_active_configuration(&self, value: u8) -> rusb::Result<()> { self.note(format!("set {value}"), self.set) }
    fn reset(&self) -> rusb::Result<()> { self.note("reset".into(), self.reset) }
}

/// In configuration 1 (interfaces 0 and 1, endpoint 0x81) with both claimed; 2 has interface 0
/// and endpoint 0x82.
fn configured() -> State {
    let config = |interfaces: &[u8], endpoint| Config { interfaces: interfaces.to_vec(), endpoints: HashMap::from([(endpoint, (TransferType::Interrupt, 8))]) };
    let configs = HashMap::from([(1, config(&[0, 1], 0x81)), (2, config(&[0], 0x82))]);
    State { configuration: 1, active: 1, claimed: vec![0, 1], endpoints: configs[&1].endpoints.clone(), configs, closed: false }
}

#[test]
fn a_configuration_the_device_refuses_leaves_the_old_one_claimed() {
    let (fake, mut state) = (Fake { set: Some(rusb::Error::Pipe), ..Fake::default() }, configured());
    assert_eq!(set_configuration(&fake, &mut state, 2, "1-1").status, wire::EPIPE);
    // The kernel's drivers stay off the interfaces in between.
    assert_eq!(fake.calls(), ["detach false", "release 0", "release 1", "set 2", "detach true", "claim 0", "claim 1"]);
    assert_eq!((state.configuration, state.active, &state.claimed[..]), (1, 1, &[0, 1][..]));
    assert!(state.endpoints.contains_key(&0x81));
}

#[test]
fn a_new_configuration_claims_its_own_interfaces() {
    let (fake, mut state) = (Fake::default(), configured());
    assert_eq!(set_configuration(&fake, &mut state, 2, "1-1").status, 0);
    assert_eq!(fake.calls(), ["detach false", "release 0", "release 1", "set 2", "detach true", "claim 0"]);
    assert_eq!((state.configuration, state.active, &state.claimed[..]), (2, 2, &[0][..]));
    assert!(state.endpoints.contains_key(&0x82) && !state.endpoints.contains_key(&0x81));
    // One the device doesn't have is refused before anything changes.
    assert_eq!(set_configuration(&fake, &mut state, 3, "1-1").status, wire::EINVAL);
    assert!(fake.calls().is_empty());
}

#[test]
fn a_claim_that_failed_is_tried_again_when_the_host_repeats_the_configuration() {
    let (fake, mut state) = (Fake::default(), configured());
    fake.claim.set(Some(rusb::Error::Busy));
    assert_ne!(set_configuration(&fake, &mut state, 2, "1-1").status, 0);
    assert!(state.claimed.is_empty());
    assert_eq!((state.active, state.configuration), (2, 0));
    assert!(state.endpoints.is_empty());
    fake.calls();
    assert_eq!(set_configuration(&fake, &mut state, 2, "1-1").status, 0);
    assert_eq!(fake.calls(), ["claim 0"]);
    assert!(state.endpoints.contains_key(&0x82));
    assert_eq!(&state.claimed[..], [0]);
    // With all of them held a repeat asks the device for nothing.
    assert_eq!(set_configuration(&fake, &mut state, 2, "1-1").status, 0);
    assert!(fake.calls().is_empty());
}

#[test]
fn unconfiguring_hides_the_configuration_until_the_host_sets_it_again() {
    let (fake, mut state) = (Fake::default(), configured());
    assert_eq!(set_configuration(&fake, &mut state, 0, "1-1").status, 0);
    assert_eq!((state.configuration, state.active, &state.claimed[..]), (0, 1, &[0, 1][..]));
    assert!(state.endpoints.is_empty());
    assert_eq!(set_configuration(&fake, &mut state, 1, "1-1").status, 0);
    assert_eq!(state.configuration, 1);
    assert!(state.endpoints.contains_key(&0x81));
    // The device never left configuration 1, and its interfaces stayed claimed.
    assert!(fake.calls().is_empty());
}

#[test]
fn a_port_reset_resets_the_device_and_claims_its_interfaces_again() {
    let (fake, mut state) = (Fake::default(), configured());
    assert_eq!(reset_port(&fake, &mut state, "1-1").status, 0);
    assert_eq!(fake.calls(), ["reset", "claim 0", "claim 1"]);
    assert_eq!(&state.claimed[..], [0, 1]);
    // A device that came back as another one is gone.
    let fake = Fake { reset: Some(rusb::Error::NotFound), ..Fake::default() };
    assert_eq!(reset_port(&fake, &mut state, "1-1").status, wire::ENODEV);
    assert_eq!(fake.calls(), ["reset"]);
}

#[test]
fn libusb_errors_become_usbip_ones() {
    assert_eq!(errno(LIBUSB_ERROR_PIPE), wire::EPIPE);
    assert_eq!(errno(LIBUSB_ERROR_NO_DEVICE), wire::ENODEV);
    assert_eq!(errno(rusb::constants::LIBUSB_ERROR_IO), wire::EPROTO);
    assert_eq!(rusb_errno(rusb::Error::Pipe), wire::EPIPE);
    assert_eq!(rusb_errno(rusb::Error::Timeout), wire::ETIMEDOUT);
}

#[test]
fn refusals_and_failures_say_why() {
    let ended = |state, reason| Phase::Ended { state, reason, error: None };
    let refused = ended(UsbState::Refused, UsbReason::Permission);
    assert_eq!(phase_label(&refused), "On the PC, open Devices and allow USB forwarding for this client.");
    assert!(phase_failed(&refused));
    assert!(phase_label(&ended(UsbState::Refused, UsbReason::Disabled)).contains("under Devices"));
    assert!(phase_label(&ended(UsbState::Refused, UsbReason::Driver)).contains("Troubleshoot"));
    assert!(phase_failed(&ended(UsbState::Failed, UsbReason::None)));
    assert!(phase_failed(&ended(UsbState::Detached, UsbReason::DeviceError)));
    let error = Phase::Ended { state: UsbState::Failed, reason: UsbReason::DeviceError, error: Some("the USB tunnel failed".into()) };
    assert_eq!(phase_label(&error), "Failed: the USB tunnel failed");
    // The user's own detach and the stream's end are no failures.
    assert!(!phase_failed(&ended(UsbState::Detached, UsbReason::None)));
    assert!(!phase_failed(&ended(UsbState::Detached, UsbReason::SessionEnd)));
    assert_eq!(attach_error(&AttachError::Send(SendError::Unsupported)), "The PC does not forward USB devices.");
}

#[test]
fn blocked_devices_say_why() {
    assert!(Blocked::NoWinUsb("USBSTOR".into()).message().contains("USBSTOR"));
}

#[test]
fn platform_backend_routing_never_blocks_isochronous_devices() {
    // Windows: WinUSB iso uses inbox winusb.dll; non-iso and libusbK use libusb.
    assert_eq!(select_backend(Platform::Windows { uses_winusb: true }, true), Backend::WinUsbIso);
    assert_eq!(select_backend(Platform::Windows { uses_winusb: true }, false), Backend::Libusb);
    assert_eq!(select_backend(Platform::Windows { uses_winusb: false }, true), Backend::Libusb);
    assert_eq!(select_backend(Platform::Windows { uses_winusb: false }, false), Backend::Libusb);
    // Linux: prefers usbip-host for iso when installed, falls back to libusb iso when missing.
    assert_eq!(select_backend(Platform::Linux { has_kernel_usbip: true }, true), Backend::LinuxKernel);
    assert_eq!(select_backend(Platform::Linux { has_kernel_usbip: false }, true), Backend::Libusb);
    assert_eq!(select_backend(Platform::Linux { has_kernel_usbip: true }, false), Backend::Libusb);
    // macOS: libusb serves both iso and non-iso.
    assert_eq!(select_backend(Platform::MacOs, true), Backend::Libusb);
    assert_eq!(select_backend(Platform::MacOs, false), Backend::Libusb);
}

#[test]
fn iso_plan_validates_packet_counts_lengths_and_out_payloads() {
    use nightjar_core::usb::{Direction, IsoPacket, Transfer};
    let make = |direction, length, iso: Vec<IsoPacket>, data: Vec<u8>| Transfer {
        seqnum: 1,
        endpoint: 1,
        direction,
        flags: 0,
        length,
        start_frame: 0,
        interval: 1,
        setup: [0; 8],
        data,
        iso,
    };
    let pkt = |offset, length| IsoPacket { offset, length, actual_length: 0, status: 0 };

    // Empty, zero-total-length, and over-cap packet lists are rejected.
    assert_eq!(super::iso::iso_plan(&make(Direction::In, 64, vec![], vec![])), Err(wire::EINVAL));
    assert_eq!(super::iso::iso_plan(&make(Direction::In, 64, vec![pkt(0, 0)], vec![])), Err(wire::EINVAL));
    let too_many: Vec<IsoPacket> = (0..super::iso::MAX_ISO_PACKETS + 1).map(|i| pkt(i as u32, 1)).collect();
    assert_eq!(super::iso::iso_plan(&make(Direction::In, 2048, too_many, vec![])), Err(wire::EINVAL));

    // Packet length sum exceeding transfer.length or overflowing is rejected.
    assert_eq!(
        super::iso::iso_plan(&make(Direction::In, 100, vec![pkt(0, 64), pkt(64, 64)], vec![])),
        Err(wire::EINVAL)
    );
    assert_eq!(
        super::iso::iso_plan(&make(Direction::In, u32::MAX, vec![pkt(0, u32::MAX), pkt(0, 1)], vec![])),
        Err(wire::EINVAL)
    );

    // Valid IN plan sums packet lengths.
    assert_eq!(
        super::iso::iso_plan(&make(Direction::In, 192, vec![pkt(0, 64), pkt(64, 128)], vec![])),
        Ok(192)
    );

    // OUT plan rejects truncated data and accepts matching or larger buffer.
    assert_eq!(
        super::iso::iso_plan(&make(Direction::Out, 128, vec![pkt(0, 64), pkt(64, 64)], vec![0; 100])),
        Err(wire::EINVAL)
    );
    assert_eq!(
        super::iso::iso_plan(&make(Direction::Out, 128, vec![pkt(0, 64), pkt(64, 64)], vec![0; 128])),
        Ok(128)
    );
}

#[test]
fn libusb_and_winusb_status_mappings_match_usbip_errnos() {
    use rusb::constants::*;
    assert_eq!(super::iso::libusb_transfer_status(LIBUSB_TRANSFER_COMPLETED), 0);
    assert_eq!(super::iso::libusb_transfer_status(LIBUSB_TRANSFER_STALL), wire::EPIPE);
    assert_eq!(super::iso::libusb_transfer_status(LIBUSB_TRANSFER_NO_DEVICE), wire::ENODEV);
    assert_eq!(super::iso::libusb_transfer_status(LIBUSB_TRANSFER_OVERFLOW), wire::EOVERFLOW);
    assert_eq!(super::iso::libusb_transfer_status(LIBUSB_TRANSFER_TIMED_OUT), wire::ETIMEDOUT);
    assert_eq!(super::iso::libusb_transfer_status(LIBUSB_TRANSFER_CANCELLED), wire::ECONNRESET);
    assert_eq!(super::iso::libusb_transfer_status(LIBUSB_TRANSFER_ERROR), wire::EPROTO);

    assert_eq!(super::winusb::usbd_status_to_errno(0x0000_0000), 0);
    assert_eq!(super::winusb::usbd_status_to_errno(0xC000_0004), wire::EPIPE);
    assert_eq!(super::winusb::usbd_status_to_errno(0xC000_0008), wire::EOVERFLOW);
    assert_eq!(super::winusb::usbd_status_to_errno(0xC000_000C), wire::EOVERFLOW);
    assert_eq!(super::winusb::usbd_status_to_errno(0xC000_6000), wire::ETIMEDOUT);
    assert_eq!(super::winusb::usbd_status_to_errno(0xC000_7000), wire::ENODEV);
    assert_eq!(super::winusb::usbd_status_to_errno(0xC001_0000), wire::ECONNRESET);
    assert_eq!(super::winusb::usbd_status_to_errno(0xC003_0000), wire::EPROTO);

    assert_eq!(super::winusb::win32_error_to_errno(995), wire::ECONNRESET);
    assert_eq!(super::winusb::win32_error_to_errno(121), wire::ETIMEDOUT);
    assert_eq!(super::winusb::win32_error_to_errno(1167), wire::ENODEV);
    assert_eq!(super::winusb::win32_error_to_errno(234), wire::EOVERFLOW);
    assert_eq!(super::winusb::win32_error_to_errno(31), wire::EPIPE);
    assert_eq!(super::winusb::win32_error_to_errno(87), wire::EINVAL);
    assert_eq!(super::winusb::win32_error_to_errno(5), wire::EPROTO);

    // Control transfer recipient routing for composite WinUSB devices.
    assert_eq!(super::winusb::control_target_interface(&[0x21, 0x01, 0, 0, 3, 0, 0, 0]), Some(3));
    assert_eq!(super::winusb::control_target_endpoint(&[0x21, 0x01, 0, 0, 3, 0, 0, 0]), None);
    assert_eq!(super::winusb::control_target_endpoint(&[0x22, 0x01, 0, 0, 0x81, 0, 0, 0]), Some(0x81));
    assert_eq!(super::winusb::control_target_interface(&[0x80, 0x06, 0, 1, 0, 0, 18, 0]), None);
}

#[test]
fn iso_reply_packing_for_libusb_and_winusb_satisfies_usbip_wire_invariants() {
    use nightjar_core::usb::{Direction, IsoPacket};
    use super::iso::{pack_iso_reply, CompletedPacket};
    use super::winusb::{pack_winusb_iso_in, pack_winusb_iso_out, UsbdIsoPacketDescriptor};

    let asked = [
        IsoPacket { offset: 0, length: 4, actual_length: 0, status: 0 },
        IsoPacket { offset: 4, length: 4, actual_length: 0, status: 0 },
        IsoPacket { offset: 8, length: 4, actual_length: 0, status: 0 },
    ];
    let mut buf = vec![0u8; 12];
    buf[0..3].copy_from_slice(&[10, 11, 12]);
    // Packet 1 failed with 0 bytes; packet 2 received 2 bytes starting at offset 8.
    buf[8..10].copy_from_slice(&[20, 21]);

    // 1. libusb IN packing compacts short/failed packets and preserves asked offsets/lengths.
    let completed = [
        CompletedPacket { offset: 0, actual_length: 3, status: 0 },
        CompletedPacket { offset: 4, actual_length: 0, status: wire::EPROTO },
        CompletedPacket { offset: 8, actual_length: 2, status: 0 },
    ];
    let reply = pack_iso_reply(Direction::In, 12, &asked, &completed, &buf);
    assert_eq!(reply.status, 0);
    assert_eq!(reply.error_count, 1);
    assert_eq!(reply.data, [10, 11, 12, 20, 21]);
    assert!(wire::iso_reply_fits(&asked, reply.iso.iter().copied(), reply.data.len() as u32));
    assert_eq!(reply.iso[0].actual_length, 3);
    assert_eq!((reply.iso[1].actual_length, reply.iso[1].status), (0, wire::EPROTO));
    assert_eq!(reply.iso[2].actual_length, 2);

    // 2. WinUSB IN packing respects driver-provided USBD_ISO_PACKET_DESCRIPTOR offsets and clamps overrun.
    let descs = [
        UsbdIsoPacketDescriptor { offset: 0, length: 99, status: 0 },
        UsbdIsoPacketDescriptor { offset: 4, length: 0, status: 0xC003_0000 },
        UsbdIsoPacketDescriptor { offset: 8, length: 2, status: 0 },
    ];
    let win_in = pack_winusb_iso_in(12, &asked, &descs, &buf);
    assert_eq!(win_in.error_count, 1);
    assert_eq!(win_in.data, [10, 11, 12, 0, 20, 21]);
    assert!(wire::iso_reply_fits(&asked, win_in.iso.iter().copied(), win_in.data.len() as u32));

    // 3. WinUSB OUT packing distributes total transferred bytes across asked packets.
    let win_out = pack_winusb_iso_out(12, &asked, 10);
    assert_eq!((win_out.status, win_out.sent, win_out.error_count), (0, 10, 0));
    assert!(win_out.data.is_empty());
    assert!(wire::iso_reply_fits(&asked, win_out.iso.iter().copied(), win_out.sent));
    assert_eq!(
        win_out.iso.iter().map(|p| p.actual_length).collect::<Vec<_>>(),
        vec![4, 4, 2]
    );
}

#[test]
fn winusb_iso_out_packet_table_validation_rejects_unexpressible_layouts() {
    use nightjar_core::usb::IsoPacket;
    use super::winusb::validate_winusb_iso_out_table;

    let pkt = |offset, length| IsoPacket { offset, length, actual_length: 0, status: 0 };

    // Expressible: single packet <= max_bytes_per_interval, or full chunks with optional trailing short packet.
    assert_eq!(validate_winusb_iso_out_table(&[pkt(0, 128)], 512), Ok(128));
    assert_eq!(validate_winusb_iso_out_table(&[pkt(0, 512), pkt(512, 512), pkt(1024, 192)], 512), Ok(1216));
    assert_eq!(validate_winusb_iso_out_table(&[pkt(0, 2048), pkt(2048, 256)], 2048), Ok(2304));

    // Unexpressible: interior short packet (UAC 48kHz audio in 256-byte pipe), zero-length gap,
    // oversized packet, non-contiguous offsets, or unknown pipe interval cap (0).
    assert_eq!(validate_winusb_iso_out_table(&[pkt(0, 192), pkt(192, 192)], 256), Err(wire::EINVAL));
    assert_eq!(validate_winusb_iso_out_table(&[pkt(0, 512), pkt(512, 128), pkt(640, 512)], 512), Err(wire::EINVAL));
    assert_eq!(validate_winusb_iso_out_table(&[pkt(0, 512), pkt(512, 0), pkt(512, 512)], 512), Err(wire::EINVAL));
    assert_eq!(validate_winusb_iso_out_table(&[pkt(0, 513)], 512), Err(wire::EINVAL));
    assert_eq!(validate_winusb_iso_out_table(&[pkt(0, 512), pkt(600, 512)], 512), Err(wire::EINVAL));
    assert_eq!(validate_winusb_iso_out_table(&[pkt(0, 512)], 0), Err(wire::EINVAL));
    assert_eq!(validate_winusb_iso_out_table(&[], 512), Err(wire::EINVAL));
}

#[test]
fn winusb_overlapped_cancel_preserves_econnreset_and_error_87_does_not_retry() {
    use std::sync::{Arc, Mutex};
    use super::winusb::iso_coord::{submit_pipelined, IsoEndpointState};
    use super::winusb::overlapped_error_to_errno;

    // R1-DM2: cancel must surface as ECONNRESET even if kernel completed abort with non-995 error.
    assert_eq!(overlapped_error_to_errno(995, None), wire::ECONNRESET);
    assert_eq!(overlapped_error_to_errno(995, Some(wire::ETIMEDOUT)), wire::ETIMEDOUT);
    assert_eq!(overlapped_error_to_errno(31, Some(wire::ECONNRESET)), wire::ECONNRESET);
    assert_eq!(overlapped_error_to_errno(1167, None), wire::ENODEV);
    assert_eq!(overlapped_error_to_errno(31, None), wire::EPIPE);

    let (sent, failed) = (Reply::sent(0), Reply::failed(wire::EPROTO));
    // Concurrent pipelined iso submissions start ContinueStream=false then true without gaps.
    let ep = Arc::new(Mutex::new(IsoEndpointState::default()));
    let submitted = Arc::new(Mutex::new(Vec::<bool>::new()));
    let gate = Arc::new(std::sync::Barrier::new(3));
    std::thread::scope(|s| {
        for _ in 0..3 {
            let (ep, submitted, gate, sent) = (ep.clone(), submitted.clone(), gate.clone(), sent.clone());
            s.spawn(move || {
                gate.wait();
                let (_, ticket) = submit_pipelined(&ep, |cont| {
                    submitted.lock().unwrap().push(cont);
                    Ok(())
                }).unwrap();
                ep.lock().unwrap().finish(ticket, &sent);
            });
        }
    });
    let flags = submitted.lock().unwrap();
    assert_eq!(flags.as_slice(), &[false, true, true], "only first submission resets ContinueStream; followers pipeline without gaps");

    // Lapse (21 or 59) retries with ContinueStream=false; ERROR_INVALID_PARAMETER (87) fails immediately (R1-DM1).
    let mut attempts = Vec::new();
    let (_, ticket_21) = submit_pipelined(&ep, |cont| {
        attempts.push(cont);
        if cont { Err((21, wire::EPROTO)) } else { Ok(()) }
    }).unwrap();
    assert_eq!(attempts, vec![true, false]);
    ep.lock().unwrap().finish(ticket_21, &sent);

    let mut attempts_87 = Vec::new();
    let err = submit_pipelined(&ep, |cont| -> Result<(), (u32, i32)> {
        attempts_87.push(cont);
        Err((87, wire::EINVAL))
    });
    assert_eq!(err, Err(wire::EINVAL));
    assert_eq!(attempts_87, vec![true], "error 87 must not be retried as stream lapse");

    // Stale completion failure from old reset epoch does not clear a reset/restarted stream.
    let (_, stale_ticket) = submit_pipelined(&ep, |_| Ok(())).unwrap();
    ep.lock().unwrap().reset();
    let (_, new_ticket) = submit_pipelined(&ep, |_| Ok(())).unwrap();
    ep.lock().unwrap().finish(stale_ticket, &failed);
    assert!(ep.lock().unwrap().is_streaming(), "stale completion must not reset active epoch");
    ep.lock().unwrap().finish(new_ticket, &failed);
    assert!(!ep.lock().unwrap().is_streaming());
}

/// A camera whose stream dies: from then on WinUSB completes every transfer that continues it,
/// with nothing but failed packets, and only a new stream brings pictures again.
#[test]
fn winusb_starts_a_new_stream_after_one_that_died() {
    use std::sync::Mutex;
    use nightjar_core::usb::IsoPacket;
    use super::winusb::iso_coord::{submit_pipelined, IsoEndpointState};
    use super::winusb::{pack_winusb_iso_in, UsbdIsoPacketDescriptor};

    const NOT_ACCESSED: u32 = 0xC002_0000;
    let asked = [0u32, 4].map(|offset| IsoPacket { offset, length: 4, actual_length: 0, status: 0 });
    let ep = Mutex::new(IsoEndpointState::default());
    let alive = std::cell::Cell::new(false);
    // One transfer: whether it continued the stream, and how many of its packets arrived. The
    // camera loses the first `lost` packets by itself.
    let transfer = |lost: usize| {
        let (continued, ticket) = submit_pipelined(&ep, |continued| {
            if !continued { alive.set(true); }
            Ok(continued)
        }).unwrap();
        let packets = [0u32, 1].map(|at| {
            let arrived = alive.get() && at as usize >= lost;
            UsbdIsoPacketDescriptor { offset: at * 4, length: if arrived { 4 } else { 0 }, status: if arrived { 0 } else { NOT_ACCESSED } }
        });
        let reply = pack_winusb_iso_in(8, &asked, &packets, &[7; 8]);
        assert_eq!(reply.status, 0, "WinUSB calls the transfer itself a success");
        ep.lock().unwrap().finish(ticket, &reply);
        (continued, reply.iso.iter().filter(|packet| packet.status == 0).count())
    };
    assert_eq!(transfer(0), (false, 2));
    assert_eq!(transfer(1), (true, 1));
    assert_eq!(transfer(0), (true, 2), "one bad packet does not break the stream off");
    alive.set(false);
    assert_eq!(transfer(0), (true, 0));
    assert_eq!(transfer(0), (false, 2), "a new stream after the dead one");
    assert_eq!(transfer(0), (true, 2));
}

#[test]
fn winusb_port_reset_restores_alt_zero_endpoints_and_resets_streams() {
    use std::sync::{Arc, Mutex};
    use super::winusb::iso_coord::{
        winusb_reset_port, EndpointInfo, IsoEndpointState, ResettableState, WinUsbPortReset,
    };

    struct FakePortReset {
        log: Mutex<Vec<String>>,
        fail_alt: bool,
        current_alt_zero: bool,
    }
    impl WinUsbPortReset for FakePortReset {
        fn reset_pipe(&self, interface: u8, endpoint: u8) -> Result<(), i32> {
            self.log.lock().unwrap().push(format!("reset_pipe({interface},{endpoint:#x})"));
            Ok(())
        }
        fn set_alt(&self, interface: u8, setting: u8) -> Result<(), i32> {
            self.log.lock().unwrap().push(format!("set_alt({interface},{setting})"));
            if self.fail_alt { Err(wire::EPIPE) } else { Ok(()) }
        }
        fn current_alt(&self, _interface: u8) -> Option<u8> {
            self.current_alt_zero.then_some(0)
        }
    }

    let alt0 = vec![(0x81u8, 64u16, 64u32)];
    let alt1 = vec![(0x81u8, 512u16, 1024u32), (0x02u8, 512u16, 512u32)];
    let resettable = Arc::new(Mutex::new(ResettableState {
        interfaces: vec![0, 1],
        endpoints: HashMap::from([
            (0x81, EndpointInfo { interface: 1, max_packet: 512, max_bytes_per_interval: 1024 }),
            (0x02, EndpointInfo { interface: 1, max_packet: 512, max_bytes_per_interval: 512 }),
        ]),
        alt_endpoints: HashMap::from([((0, 0), alt0.clone()), ((1, 0), vec![]), ((1, 1), alt1.clone())]),
    }));
    let stream = Arc::new(Mutex::new(IsoEndpointState::default()));
    let streams = Mutex::new(HashMap::from([(0x81u8, stream.clone())]));
    let _ = super::winusb::iso_coord::submit_pipelined(&stream, |_| Ok(())).unwrap();
    assert!(stream.lock().unwrap().is_streaming());

    let fake = FakePortReset { log: Mutex::new(Vec::new()), fail_alt: false, current_alt_zero: false };
    let reply = winusb_reset_port(&fake, &resettable, &streams);
    assert_eq!(reply.status, 0);
    assert!(!stream.lock().unwrap().is_streaming(), "iso stream cleared on port reset");
    {
        let guard = resettable.lock().unwrap();
        let endpoints = &guard.endpoints;
        assert_eq!(endpoints.get(&0x81).map(|e| (e.interface, e.max_packet)), Some((0, 64)));
        assert!(!endpoints.contains_key(&0x02), "alt > 0 endpoint removed after port reset");
    }
    let log = fake.log.lock().unwrap();
    assert!(!log.contains(&"set_alt(0,0)".to_owned()), "alt-0-only interface skips set_alt");
    assert!(log.contains(&"set_alt(1,0)".to_owned()));

    // Already at alt 0 via `current_alt` also skips `set_alt`.
    let already0 = FakePortReset { log: Mutex::new(Vec::new()), fail_alt: false, current_alt_zero: true };
    assert_eq!(winusb_reset_port(&already0, &resettable, &streams).status, 0);
    assert!(already0.log.lock().unwrap().iter().all(|entry| !entry.starts_with("set_alt(")));

    // Partial failure: interface 1 fails `set_alt`, interface 0 (already alt 0) still stays valid,
    // and interface 2's successful switch updates its endpoints before returning `EPIPE`.
    struct PartialFailReset;
    impl WinUsbPortReset for PartialFailReset {
        fn reset_pipe(&self, _interface: u8, _endpoint: u8) -> Result<(), i32> { Ok(()) }
        fn set_alt(&self, interface: u8, _setting: u8) -> Result<(), i32> {
            if interface == 1 { Err(wire::EPIPE) } else { Ok(()) }
        }
    }
    let partial_state = Arc::new(Mutex::new(ResettableState {
        interfaces: vec![1, 2],
        endpoints: HashMap::from([
            (0x81, EndpointInfo { interface: 1, max_packet: 512, max_bytes_per_interval: 1024 }),
            (0x02, EndpointInfo { interface: 2, max_packet: 512, max_bytes_per_interval: 512 }),
        ]),
        alt_endpoints: HashMap::from([
            ((1, 0), vec![]),
            ((1, 1), vec![(0x81, 512, 1024)]),
            ((2, 0), vec![(0x02, 64, 64)]),
            ((2, 1), vec![(0x02, 512, 512)]),
        ]),
    }));
    assert_eq!(winusb_reset_port(&PartialFailReset, &partial_state, &streams).status, wire::EPIPE);
    let p_guard = partial_state.lock().unwrap();
    assert_eq!(p_guard.endpoints.get(&0x81).map(|e| e.interface), Some(1));
    assert_eq!(p_guard.endpoints.get(&0x02).map(|e| e.max_packet), Some(64));

    let fail = FakePortReset { log: Mutex::new(Vec::new()), fail_alt: true, current_alt_zero: false };
    assert_eq!(winusb_reset_port(&fail, &resettable, &streams).status, wire::EPIPE);
}

#[test]
fn winusb_iso_pool_rejects_stale_slots_across_set_interface_and_reset_port() {
    use super::winusb::iso_coord::IsoPoolState;

    let mut pool = IsoPoolState::<&'static str>::default();
    let (ep0_gen, missing) = pool.take(0x81, 0, |_| true);
    assert_eq!(missing, None);
    let (ep1_gen, _) = pool.take(0x82, 1, |_| true);

    // Concurrent `set_interface(1)` invalidates interface 1 before & after updating alt endpoints.
    assert!(pool.release(0x81, 0, ep0_gen, "iface0-idle", 8).is_none());
    let (inflight_gen, _) = pool.take(0x82, 1, |_| true);
    assert!(pool.invalidate(Some(1)).is_empty());
    assert!(pool.invalidate(Some(1)).is_empty());

    // Pre-alt-switch slot returned after alt-0 repopulated `0x82` on interface 1 is rejected.
    assert_eq!(pool.release(0x82, 1, inflight_gen, "stale-pre-set-alt", 8), Some("stale-pre-set-alt"));
    assert_eq!(pool.release(0x82, 1, ep1_gen, "older-stale", 8), Some("older-stale"));
    // Unaffected interface 0 kept its idle slot until `reset_port`.
    assert_eq!(pool.take(0x81, 0, |_| true), (ep0_gen, Some("iface0-idle")));

    // Re-insert `0x81` before `reset_port` bumps the global epoch across every interface.
    let (before_reset_gen, _) = pool.take(0x81, 0, |_| true);
    assert!(pool.release(0x81, 0, before_reset_gen, "idle-before-reset", 8).is_none());
    let (inflight_reset_gen, taken) = pool.take(0x81, 0, |_| true);
    assert_eq!(taken, Some("idle-before-reset"));
    assert!(pool.invalidate(None).is_empty());
    assert!(pool.invalidate(None).is_empty());
    assert_eq!(pool.release(0x81, 0, inflight_reset_gen, "stale-pre-reset", 8), Some("stale-pre-reset"));

    let (post_reset_gen, empty) = pool.take(0x81, 0, |_| true);
    assert!(post_reset_gen > inflight_reset_gen);
    assert_eq!(empty, None);
    assert!(pool.release(0x81, 0, post_reset_gen, "fresh-post-reset", 8).is_none());
    assert_eq!(pool.take(0x81, 0, |_| true), (post_reset_gen, Some("fresh-post-reset")));
}

/// Track 8B: libusb refused permission (`EACCES`, no udev rule) hands the device to Linux's own
/// USB/IP server when it can run here; the udev advice stays when it can't, and follows the
/// fallback's own failure. Any other libusb answer never starts the fallback.
#[test]
fn a_refused_libusb_open_falls_back_to_the_kernel_server_and_keeps_the_udev_advice() {
    use std::cell::Cell;

    let access = open_error(rusb::Error::Access);
    let tried = Cell::new(0);
    let kernel_ok = || { tried.set(tried.get() + 1); Some(Ok("kernel")) };
    assert_eq!(open_or_kernel(Err(rusb::Error::Access), false, kernel_ok), Ok("kernel"));
    assert_eq!(tried.get(), 1, "the fallback runs once");

    assert_eq!(open_or_kernel::<&str>(Err(rusb::Error::Access), false, || None), Err(access.clone()), "nothing to fall back to: the advice alone");

    let failed = open_or_kernel::<&str>(Err(rusb::Error::Access), false, || Some(Err("The prompt was cancelled.".to_owned()))).unwrap_err();
    assert!(failed.starts_with("The prompt was cancelled."), "{failed}");
    assert!(failed.ends_with(&access), "the advice follows the fallback's failure: {failed}");

    let never = || -> Option<Result<&str, String>> { panic!("only EACCES falls back") };
    assert_eq!(open_or_kernel(Ok("libusb"), false, never), Ok("libusb"));
    assert_eq!(open_or_kernel::<&str>(Err(rusb::Error::Busy), false, never), Err(open_error(rusb::Error::Busy)));
    assert_eq!(open_or_kernel::<&str>(Err(rusb::Error::NoDevice), false, never), Err(open_error(rusb::Error::NoDevice)));
}

/// The automatic attach never brings up the kernel server's password prompt (polkit's
/// `auth_admin` asks every time): a device on the list without a udev rule keeps the advice and
/// is left to an attach by hand, instead of a prompt on every plug-in and every retry.
#[test]
fn the_automatic_attach_never_asks_for_the_password_and_leaves_the_device_to_the_user() {
    use super::auto::{auto_due, hushed_on_password_failure};
    use std::time::{Duration, Instant};

    let no_prompt = || -> Option<Result<&str, String>> { panic!("the automatic attach started the password prompt") };
    let quiet = Mutex::new(Vec::new());
    let webcam = plugged("2-3", 0x046d, 0x0825, None);
    let opened = hushed_on_password_failure(&quiet, &webcam, || open_or_kernel::<&str>(Err(rusb::Error::Access), true, no_prompt));
    assert_eq!(opened, Err(open_error(rusb::Error::Access)), "the udev advice");
    assert_eq!(*quiet.lock().unwrap(), vec![auto_key(0x046d, 0x0825)]);
    // Past the retry cooldown and after another plug-in: not tried again by itself.
    let auto = vec![auto_key(0x046d, 0x0825)];
    let mut tried = HashMap::from([("2-3".to_owned(), Some(Instant::now()))]);
    let later = Instant::now() + Duration::from_secs(60);
    assert!(auto_due(std::slice::from_ref(&webcam), &auto, &[], &quiet.lock().unwrap(), |_| false, &mut tried, later).is_empty());
    // Other answers on the automatic path stay with the retry cooldown, unhushed.
    let calm = Mutex::new(Vec::new());
    let busy = hushed_on_password_failure(&calm, &webcam, || open_or_kernel::<&str>(Err(rusb::Error::Busy), true, no_prompt));
    assert_eq!(busy, Err(open_error(rusb::Error::Busy)));
    assert!(calm.lock().unwrap().is_empty());
}

/// A webcam or audio device goes to Linux's USB/IP server first (`Local::kernel`), behind the
/// password: the automatic attach never starts it, not even after a prompt that went through
/// last time, says to press Attach and leaves the device to the user; an attach by hand does.
#[test]
fn the_automatic_attach_never_takes_a_device_to_the_kernel_server_behind_the_password() {
    use super::auto::{auto_due, hushed_on_password_failure};
    use std::time::{Duration, Instant};

    let webcam = plugged("2-4", 0x046d, 0x085e, None);
    let quiet = Mutex::new(Vec::new());
    let no_prompt = || -> Result<&str, String> { panic!("the automatic attach started the password prompt") };
    let opened = hushed_on_password_failure(&quiet, &webcam, || kernel_by_hand(true, no_prompt));
    let press_attach = tr("Linux asks for your password first. Choose “Use on PC”.");
    assert_eq!(opened, Err(press_attach.to_owned()));
    assert_eq!(*quiet.lock().unwrap(), vec![auto_key(0x046d, 0x085e)]);
    // Unplugged and plugged in again, past the cooldown: still left to the user.
    let auto = vec![auto_key(0x046d, 0x085e)];
    let later = Instant::now() + Duration::from_secs(60);
    assert!(auto_due(std::slice::from_ref(&webcam), &auto, &[], &quiet.lock().unwrap(), |_| false, &mut HashMap::new(), later).is_empty());
    // By hand the server takes it, behind its prompt.
    let calm = Mutex::new(Vec::new());
    assert_eq!(hushed_on_password_failure(&calm, &webcam, || kernel_by_hand(false, || Ok("kernel"))), Ok("kernel"));
    assert!(calm.lock().unwrap().is_empty());
}

/// When a local polkit rule lets Linux's USB/IP helper run without a password (`#218`),
/// automatic attach uses the kernel helper without hushing the device.
#[test]
fn the_automatic_attach_uses_kernel_server_when_polkit_allows_without_password() {
    use super::auto::hushed_on_password_failure;

    let dualsense = plugged("3-2", 0x054c, 0x0ce6, None);
    let quiet = Mutex::new(Vec::new());
    let needs_pw = unattended_requires_password(false, || true);
    assert!(!needs_pw);
    assert_eq!(
        hushed_on_password_failure(&quiet, &dualsense, || kernel_by_hand(needs_pw, || Ok("kernel"))),
        Ok("kernel")
    );
    assert_eq!(
        hushed_on_password_failure(&quiet, &dualsense, || open_or_kernel(Err(rusb::Error::Access), needs_pw, || Some(Ok("kernel")))),
        Ok("kernel")
    );
    assert!(quiet.lock().unwrap().is_empty());

    // When polkit requires authentication, unattended_requires_password remains true and hushes.
    let prompt_needed = unattended_requires_password(false, || false);
    assert!(prompt_needed);
    let err = hushed_on_password_failure(&quiet, &dualsense, || {
        kernel_by_hand::<&str>(prompt_needed, || panic!("must not prompt"))
    });
    assert!(err.is_err());
    assert_eq!(*quiet.lock().unwrap(), vec![auto_key(0x054c, 0x0ce6)]);
}

/// macOS's root helper ([`usb_macos_root`](crate::usb_macos_root)) takes a device libusb is
/// refused, for the automatic attach too. The administrator password that allows it a device
/// is asked for once, by itself as well. The prompt counts, so an attach that fails after it,
/// at the prompt or later, leaves the device to the user instead of asking again on every
/// retry; one the helper was allowed before asks for nothing and is retried like any other.
#[test]
fn macos_takes_a_refused_device_as_root_and_asks_by_itself_once() {
    use super::auto::{auto_due, hushed_on_password_failure, note_password_asked};
    use std::time::{Duration, Instant};

    let stick = plugged("1-1.3.2", 0x044f, 0xb10a, None);
    let key = auto_key(0x044f, 0xb10a);
    // As `open` puts them together on macOS: by hand or not, the helper opens it, and asks
    // for a device it was not allowed yet.
    let open = |root: fn() -> Result<&'static str, String>| open_or_kernel(Err(rusb::Error::Access), false, || Some(root()));
    let given = || {
        note_password_asked();
        Ok("root")
    };
    let refusal = open_error(rusb::Error::Access);
    // The password was given and the PC asked: nothing is hushed.
    let quiet = Mutex::new(Vec::new());
    assert_eq!(hushed_on_password_failure(&quiet, &stick, || open(given)), Ok("root"));
    assert!(quiet.lock().unwrap().is_empty());
    // Cancelled: the user hears why the password was needed, and the prompt stays away.
    let cancelled = hushed_on_password_failure(&quiet, &stick, || {
        open(|| {
            note_password_asked();
            Err("The prompt was cancelled.".to_owned())
        })
    });
    assert_eq!(cancelled, Err(format!("The prompt was cancelled. {refusal}")));
    assert_eq!(*quiet.lock().unwrap(), vec![key.clone()]);
    // The password given and the attach failing after it, as when the request does not reach
    // the PC: the same, or every retry would ask again.
    let calm = Mutex::new(Vec::new());
    let unsent = hushed_on_password_failure(&calm, &stick, || open(given).and_then(|_| Err::<&str, _>(tr("The stream ended.").to_owned())));
    assert_eq!(unsent, Err(tr("The stream ended.").to_owned()));
    assert_eq!(*calm.lock().unwrap(), vec![key.clone()]);
    // Past the retry cooldown and after another plug-in: not asked again by itself.
    let later = Instant::now() + Duration::from_secs(60);
    let mut tried = HashMap::from([("1-1.3.2".to_owned(), Some(Instant::now()))]);
    assert!(auto_due(std::slice::from_ref(&stick), std::slice::from_ref(&key), &[], &calm.lock().unwrap(), |_| false, &mut tried, later).is_empty());
    assert!(auto_due(std::slice::from_ref(&stick), std::slice::from_ref(&key), &[], &calm.lock().unwrap(), |_| false, &mut HashMap::new(), later).is_empty());
    // Allowed before: the helper takes it without a prompt, and what fails then is retried.
    let allowed = Mutex::new(Vec::new());
    let unsent = hushed_on_password_failure(&allowed, &stick, || open(|| Ok("root")).and_then(|_| Err::<&str, _>(tr("The stream ended.").to_owned())));
    assert_eq!(unsent, Err(tr("The stream ended.").to_owned()));
    assert!(allowed.lock().unwrap().is_empty());
    // A failure that asked for nothing (libusb's own) stays with the retry cooldown.
    let free = Mutex::new(Vec::new());
    let busy = hushed_on_password_failure(&free, &stick, || open_or_kernel::<&str>(Err(rusb::Error::Busy), false, || panic!("nothing to ask for")));
    assert_eq!(busy, Err(open_error(rusb::Error::Busy)));
    assert!(free.lock().unwrap().is_empty());
}

/// macOS brings a device its helper gives back up again as if it had been plugged in, and
/// attaching one may ask for the password. One that is attached has had its attach for this
/// plug-in, whoever started it: detaching it attaches nothing again and brings no prompt up,
/// also after the automatic attach's own prompt was cancelled and the user attached the device
/// by hand, or ticked Automatic for one that was attached already.
#[test]
fn manual_attach_counts_as_tried_for_this_plug_in() {
    use super::auto::{attached_have_been_tried, auto_due};
    use std::time::{Duration, Instant};

    let auto = vec![auto_key(0x044f, 0xb10a), auto_key(0x28de, 0x1304)];
    let stick = plugged("1-1.3.2", 0x044f, 0xb10a, None);
    let puck = plugged("1-2", 0x28de, 0x1304, None);
    let local = [stick.clone(), puck.clone()];
    let (t0, attached) = (Instant::now(), |busid: &str| busid == "1-1.3.2");
    // The automatic attach's prompt was cancelled (a retry time), then the user pressed Attach,
    // which takes the device off the hushed ones. Left at that, detaching it would attach it
    // again.
    let cancelled = HashMap::from([("1-1.3.2".to_owned(), Some(t0)), ("1-2".to_owned(), None)]);
    let later = t0 + Duration::from_secs(20);
    assert_eq!(auto_due(&local, &auto, &[], &[], |_| false, &mut cancelled.clone(), later), vec![(stick.clone(), Route::Direct)]);
    let mut tried = cancelled;
    attached_have_been_tried(&local, attached, &mut tried);
    assert!(auto_due(&local, &auto, &[], &[], attached, &mut tried, later).is_empty(), "attached");
    assert!(auto_due(&local, &auto, &[], &[], |_| false, &mut tried, later).is_empty(), "and detached");
    // Automatic ticked for a device the thread first sees attached.
    let mut fresh = HashMap::new();
    attached_have_been_tried(&local, attached, &mut fresh);
    assert_eq!(auto_due(&local, &auto, &[], &[], |_| false, &mut fresh, t0), vec![(puck.clone(), Route::Direct)], "only the one that is not attached");
    // Unplugged and plugged in again: attached again.
    assert!(auto_due(std::slice::from_ref(&puck), &auto, &[], &[], |_| false, &mut tried, later).is_empty());
    assert_eq!(auto_due(&local, &auto, &[], &[], |_| false, &mut tried, later), vec![(stick, Route::Direct)]);
}

/// Windows devices already shared in `usbipd-win` (`usbipd bind`) show the Automatic toggle,
/// trigger an on-demand `usbipd state` probe when listed in `usb_auto`, and route through
/// `Route::Usbipd` without an administrator prompt (`#213`).
#[test]
fn windows_usbipd_shared_devices_offer_automatic_and_route_without_prompting() {
    use std::time::{Duration, Instant};
    use crate::usb_windows::StateDevice;
    use super::auto::{auto_due, hushed_on_password_failure, needs_usbipd_probe};

    let state_dev = |bus_id: Option<&str>, guid: Option<&str>| StateDevice {
        bus_id: bus_id.map(str::to_owned),
        instance_id: r"USB\VID_28DE&PID_1304\1".into(),
        persisted_guid: guid.map(str::to_owned),
        ..Default::default()
    };
    assert_eq!(usbipd_offer_for(None), UsbipdOffer::None);
    assert_eq!(usbipd_offer_for(Some(&state_dev(None, Some("2f1e6a64-9b3c-4f0e-8d7a-0123456789ab")))), UsbipdOffer::None);
    assert_eq!(usbipd_offer_for(Some(&state_dev(Some("2-3"), None))), UsbipdOffer::Ready);
    assert_eq!(
        usbipd_offer_for(Some(&state_dev(Some("2-3"), Some("2f1e6a64-9b3c-4f0e-8d7a-0123456789ab")))),
        UsbipdOffer::Shared
    );

    let puck_with = |offer| Local { usbipd: offer, ..plugged("1-2.2", 0x28de, 0x1304, Some(Blocked::NoWinUsb("HidUsb".into()))) };
    let shared_puck = puck_with(UsbipdOffer::Shared);
    let ready_puck = puck_with(UsbipdOffer::Ready);
    let unlisted_puck = puck_with(UsbipdOffer::None);

    assert!(shared_puck.usbipd.available() && ready_puck.usbipd.available() && !unlisted_puck.usbipd.available());
    assert!(blocked_message(&shared_puck).is_some_and(|m| m.contains("usbipd-win")));

    // On-demand probe gate only fires for blocked devices on usb_auto that are neither hushed, busy, nor cooling down.
    let auto = vec![auto_key(0x28de, 0x1304)];
    let t0 = Instant::now();
    let mut tried = HashMap::new();
    assert!(!needs_usbipd_probe(std::slice::from_ref(&unlisted_puck), &[], &[], &[], |_| false, &tried, t0));
    assert!(needs_usbipd_probe(std::slice::from_ref(&unlisted_puck), &auto, &[], &[], |_| false, &tried, t0));
    assert!(!needs_usbipd_probe(std::slice::from_ref(&unlisted_puck), &auto, &auto, &[], |_| false, &tried, t0), "ignored skips probe");
    assert!(!needs_usbipd_probe(std::slice::from_ref(&unlisted_puck), &auto, &[], &auto, |_| false, &tried, t0), "hushed skips probe");
    assert!(!needs_usbipd_probe(std::slice::from_ref(&unlisted_puck), &auto, &[], &[], |b| b == "1-2.2", &tried, t0), "busy skips probe");

    // Unlisted blocked device backs off in `tried` so the auto loop doesn't re-probe every 2s.
    assert!(auto_due(std::slice::from_ref(&unlisted_puck), &auto, &[], &[], |_| false, &mut tried, t0).is_empty());
    assert!(!needs_usbipd_probe(std::slice::from_ref(&unlisted_puck), &auto, &[], &[], |_| false, &tried, t0 + Duration::from_secs(2)));
    assert!(needs_usbipd_probe(std::slice::from_ref(&unlisted_puck), &auto, &[], &[], |_| false, &tried, t0 + Duration::from_secs(10)));

    // Shared device routes through usbipd-win and is not re-probed while plugged in.
    let mut tried = HashMap::new();
    assert_eq!(
        auto_due(std::slice::from_ref(&shared_puck), &auto, &[], &[], |_| false, &mut tried, t0),
        vec![(shared_puck.clone(), Route::Usbipd)]
    );
    assert!(!needs_usbipd_probe(std::slice::from_ref(&shared_puck), &auto, &[], &[], |_| false, &tried, t0 + Duration::from_secs(30)));

    // Unshared usbipd-win device is hushed cleanly when refused unattended.
    let quiet = Mutex::new(Vec::new());
    let err = hushed_on_password_failure::<()>(&quiet, &ready_puck, || Err(usbipd_unattended_refusal())).unwrap_err();
    assert!(err.contains("administrator rights"), "{err}");
    assert_eq!(*quiet.lock().unwrap(), vec![auto_key(0x28de, 0x1304)]);
    assert!(auto_due(std::slice::from_ref(&ready_puck), &auto, &[], &quiet.lock().unwrap(), |_| false, &mut HashMap::new(), t0).is_empty());
}

#[test]
fn ignored_devices_are_skipped_by_auto_attach_and_usbipd_probe() {
    use std::time::Instant;
    use super::auto::{auto_due, needs_usbipd_probe};

    let key = auto_key(0x28de, 0x1304);
    let auto = vec![key.clone()];
    let ignored = vec![key];
    let puck = plugged("1-2", 0x28de, 0x1304, None);
    let blocked_puck = plugged("1-3", 0x28de, 0x1304, Some(Blocked::NoWinUsb("HidUsb".into())));
    let mut tried = HashMap::new();
    let t0 = Instant::now();

    assert!(auto_due(std::slice::from_ref(&puck), &auto, &ignored, &[], |_| false, &mut tried, t0).is_empty());
    assert!(!needs_usbipd_probe(std::slice::from_ref(&blocked_puck), &auto, &ignored, &[], |_| false, &tried, t0));
    // Once removed from ignored, automatic attach resumes.
    assert_eq!(
        auto_due(std::slice::from_ref(&puck), &auto, &[], &[], |_| false, &mut tried, t0),
        vec![(puck, Route::Direct)]
    );
}

#[test]
fn auto_handle_parks_and_wakes_without_spinning() {
    use super::auto::AutoHandle;
    let (handle, state) = AutoHandle::pair();
    let saw_wake = Arc::new(AtomicBool::new(false));
    let flag = saw_wake.clone();
    let worker = std::thread::spawn(move || {
        let woken = AutoHandle::park_until_woken_or_stopped(&state);
        flag.store(woken, Ordering::Release);
    });
    std::thread::sleep(Duration::from_millis(20));
    assert!(!saw_wake.load(Ordering::Acquire), "must stay parked while wanted is empty");
    handle.wake();
    worker.join().unwrap();
    assert!(saw_wake.load(Ordering::Acquire));

    let (handle2, state2) = AutoHandle::pair();
    let worker2 = std::thread::spawn(move || AutoHandle::park_until_woken_or_stopped(&state2));
    std::thread::sleep(Duration::from_millis(20));
    drop(handle2);
    assert!(!worker2.join().unwrap(), "dropping AutoHandle must wake and report stop");
}
