//! The monitors a stream may start on: when the PC is asked for them, which answers count, and
//! what becomes of the user's pick when the PC changes.

use super::*;
use nightjar_core::http::native_api::launch_monitor::LaunchMonitors;

fn monitors() -> LaunchMonitors {
    serde_json::from_str(include_str!(
        "../../../../native-api/tests/fixtures/launch_monitors.json"
    ))
    .unwrap()
}

/// A PC that answers, with `features` beside those of every Rubylight.
fn online(features: &[&str]) -> (Hosts, u64) {
    let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], Arc::new(|| {}));
    let id = hosts.list[0].id;
    info_lands(&mut hosts, id, native_info());
    native_lands(&mut hosts, id, native_caps(features, false));
    (hosts, id)
}

fn lands(hosts: &mut Hosts, id: u64, epoch: u64, result: Result<LaunchMonitors, String>) {
    send(hosts, Event::LaunchMonitors { id, epoch, result });
}

fn listed(hosts: &Hosts, id: u64) -> usize {
    let read = &hosts.get(id).unwrap().native.launch_monitors;
    read.list.as_ref().map_or(0, |list| list.monitors.len())
}

fn goes_away(hosts: &mut Hosts, id: u64) {
    let host = hosts.get(id).unwrap();
    let lost = Event::Info {
        path: InfoPath::Pinned,
        id,
        seq: host.info_seq + 1,
        address: host.record.address.clone(),
        result: Err("offline".into()),
    };
    send(hosts, lost);
}

#[test]
fn only_a_pc_that_lists_its_monitors_is_asked_and_once_at_a_time() {
    let (mut hosts, id) = online(&[]);
    hosts.identity = Some(Arc::new(ClientIdentity::generate().expect("a key")));
    hosts.read_launch_monitors(id);
    let read = |hosts: &Hosts| hosts.get(id).unwrap().native.launch_monitors.clone();
    assert!(!read(&hosts).loading && read(&hosts).at.is_none());

    // The record's certificate is none, so the read fails before it reaches a network.
    native_lands(
        &mut hosts,
        id,
        native_caps(&[feature::LAUNCH_MONITOR], false),
    );
    hosts.read_launch_monitors(id);
    let asked = read(&hosts).at;
    assert!(read(&hosts).loading && asked.is_some());
    hosts.read_launch_monitors(id);
    assert_eq!(read(&hosts).at, asked, "one read at a time");
    let deadline = Instant::now() + Duration::from_secs(10);
    while read(&hosts).loading {
        assert!(Instant::now() < deadline, "the read never ended");
        std::thread::sleep(Duration::from_millis(5));
        hosts.drain(&egui::Context::default());
    }
    assert!(read(&hosts).list.is_none());
}

#[test]
fn an_answer_counts_only_for_the_pc_it_was_asked_from_and_while_it_is_there() {
    let (mut hosts, id) = online(&[feature::LAUNCH_MONITOR]);
    let epoch = hosts.get(id).unwrap().native_epoch;
    lands(&mut hosts, id, epoch, Ok(monitors()));
    assert_eq!(listed(&hosts, id), 2);
    // A PC that fails to answer offers none, and streams start where they did.
    lands(&mut hosts, id, epoch, Err("no answer".into()));
    assert_eq!(listed(&hosts, id), 0);
    lands(&mut hosts, id, epoch, Ok(monitors()));

    // It may come back with other monitors, so what was known goes with it.
    goes_away(&mut hosts, id);
    assert_eq!(listed(&hosts, id), 0);
    lands(&mut hosts, id, epoch, Ok(monitors()));
    assert_eq!(listed(&hosts, id), 0, "it is offline");
    info_lands(&mut hosts, id, native_info());
    hosts.get_mut(id).unwrap().invalidate_identity();
    lands(&mut hosts, id, epoch, Ok(monitors()));
    assert_eq!(
        listed(&hosts, id),
        0,
        "another PC may have been asked there"
    );
    let epoch = hosts.get(id).unwrap().native_epoch;
    lands(&mut hosts, id, epoch, Ok(monitors()));
    assert_eq!(listed(&hosts, id), 2);
}

#[test]
fn the_pick_stays_with_the_pc_and_goes_when_another_one_answers() {
    let (mut hosts, id) = online(&[feature::LAUNCH_MONITOR]);
    hosts.get_mut(id).unwrap().record.launch_monitor = Some("mon-b".into());
    goes_away(&mut hosts, id);
    info_lands(&mut hosts, id, native_info());
    let picked = |hosts: &Hosts| hosts.get(id).unwrap().record.launch_monitor.clone();
    assert_eq!(picked(&hosts).as_deref(), Some("mon-b"));
    info_lands(&mut hosts, id, native_info_of("another", false));
    assert_eq!(picked(&hosts), None);
}

#[test]
fn a_pc_set_up_again_keeps_the_pick_unless_it_has_one() {
    for (since, expected) in [(None, "before"), (Some("since"), "since")] {
        let mut records = [paired_record("a"), paired_record("b")];
        records[1].address = "192.0.2.2".into();
        records[0].launch_monitor = Some("before".into());
        records[1].launch_monitor = since.map(str::to_owned);
        let mut hosts = Hosts::without_discovery(records.to_vec(), Arc::new(|| {}));
        let (old, new) = (hosts.list[0].id, hosts.list[1].id);
        let gone = hosts.get_mut(old).unwrap();
        gone.reach = Reach::Offline;
        gone.error = Some(ANOTHER_PC_ANSWERS.into());
        assert!(hosts.take_over(old, new).is_some());
        let record = &hosts.get(new).unwrap().record;
        assert_eq!(record.launch_monitor.as_deref(), Some(expected));
    }
}
