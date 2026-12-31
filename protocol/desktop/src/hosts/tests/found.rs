//! The limits for found PCs on a network with very many of them.

use super::poll::WAN_ADDRESS_KEPT;
use super::*;
use crate::hosts::found::*;

fn announce(hosts: &mut Hosts, address: &str, port: u16) {
    hosts.apply_discovery("PC".into(), vec![address.parse().unwrap()], port);
}

fn no_answer(hosts: &mut Hosts, id: u64) {
    let seq = hosts.get(id).unwrap().poll_seq;
    let result = Err("The PC did not answer.".into());
    let (address, path) = (String::new(), InfoPath::Plain);
    send(
        hosts,
        Event::Info {
            id,
            seq,
            address,
            path,
            result,
        },
    );
}

#[test]
fn a_network_with_very_many_pcs_lists_only_so_many() {
    let (mut paired, mut typed) = (paired_record("paired"), paired_record("typed"));
    (paired.manual, typed.server_certificate) = (false, None);
    let saved = vec![paired, typed];
    let mut hosts = Hosts::without_discovery(saved, Arc::new(|| {}));
    let mine: Vec<u64> = hosts.list.iter().map(|h| h.id).collect();

    // A home with twenty PCs is listed in full.
    for n in 1..=20 {
        announce(&mut hosts, &format!("198.51.100.{n}"), 0);
    }
    assert_eq!(hosts.list.len(), 22);
    for id in hosts.list[2..].iter().map(|h| h.id).collect::<Vec<_>>() {
        info_lands(&mut hosts, id, native_info_of(&format!("pc-{id}"), false));
    }

    for n in 1..=200 {
        announce(&mut hosts, &format!("203.0.113.{n}"), 0);
        announce(&mut hosts, "192.0.2.77", 1000 + n);
    }
    let count = |hosts: &Hosts, at: &str| {
        let there = |h: &&Host| h.record.address.starts_with(at);
        hosts.list.iter().filter(there).count()
    };
    assert_eq!(hosts.list.len(), 2 + MOST_FOUND);
    assert_eq!(count(&hosts, "192.0.2.77"), MOST_AT_ONE_ADDRESS);

    // One that never answered leaves for the next. The home's PCs and the saved ones stay.
    let silent = hosts.list.last().unwrap().id;
    no_answer(&mut hosts, silent);
    announce(&mut hosts, "198.51.100.21", 0);
    assert!(hosts.get(silent).is_none());
    assert_eq!(count(&hosts, "198.51.100."), 21);
    assert!(mine.iter().all(|id| hosts.get(*id).is_some()));
    assert_eq!(hosts.list.len(), 2 + MOST_FOUND);

    // At one address too, where only one of that address leaves.
    let there = |h: &&Host| h.record.address == "192.0.2.77";
    let silent = hosts.list.iter().find(there).unwrap().id;
    no_answer(&mut hosts, silent);
    announce(&mut hosts, "192.0.2.77", 3000);
    assert!(hosts.get(silent).is_none());
    assert_eq!(count(&hosts, "192.0.2.77"), MOST_AT_ONE_ADDRESS);
    assert_eq!(hosts.list.len(), 2 + MOST_FOUND);

    // What the user adds always has a place.
    let added = hosts.add_typed("198.51.100.200", None);
    assert!(hosts.get(added).is_some());
}

#[test]
fn found_pcs_are_asked_a_few_at_a_time_and_saved_ones_at_once() {
    let mut paired = paired_record("paired");
    paired.manual = false;
    let mut hosts = Hosts::without_discovery(vec![paired], Arc::new(|| {}));
    let paired = hosts.list[0].id;
    hosts.identity = Some(Arc::new(ClientIdentity::generate().unwrap()));
    for host in 1..=30u8 {
        let address = format!("198.51.100.{host}");
        hosts.insert(HostRecord {
            address,
            ..Default::default()
        });
    }
    let now = Instant::now();
    let first = hosts.due(now, true, None);
    assert_eq!(first.len(), 1 + MOST_FOUND_CHECKS);
    assert!(first.contains(&paired));
    for id in &first {
        let host = hosts.get_mut(*id).unwrap();
        (host.last_poll, host.background_poll) = (Some(now), Some(1));
    }
    let later = now + POLL_INTERVAL;
    assert_eq!(hosts.due(later, true, None), Vec::<u64>::new());
    assert_eq!(hosts.next_poll_in(later, true, None), None, "no busy wait");
    let waking = hosts.list.last().unwrap().id;
    assert!(hosts.due(later, true, Some(waking)).contains(&waking));

    // The others come before one that was asked already.
    for id in &first {
        hosts.get_mut(*id).unwrap().background_poll = None;
    }
    assert_eq!(hosts.next_poll_in(later, true, None), Some(Duration::ZERO));
    let second = hosts.due(later, true, None);
    let new = second.iter().filter(|id| !first.contains(id)).count();
    assert_eq!((second.len(), new), (1 + MOST_FOUND_CHECKS, 14));
    assert!(second.contains(&paired));
}

#[test]
fn only_so_many_addresses_of_one_announcement_are_taken() {
    let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], Arc::new(|| {}));
    let id = hosts.list[0].id;
    let many: Vec<String> = (1..=200).map(|n| format!("198.51.100.{n}")).collect();
    hosts.apply_discovery("PC".into(), many.clone(), 0);
    assert!(hosts.get(id).unwrap().announced.is_empty());
    let found = &hosts.list[1];
    assert_eq!(found.record.other_addresses.len(), MOST_ADDRESSES - 1);
    let found = found.id;
    // Announced again with the same first address and new others, before it answered.
    let mut others = many[100..].to_vec();
    others.insert(0, many[0].clone());
    hosts.apply_discovery("PC".into(), others, 0);
    let host = hosts.get(found).unwrap();
    assert!(host.announced.len() + host.record.other_addresses.len() <= MOST_ADDRESSES);
}

#[test]
fn many_new_pcs_share_one_stun_request() {
    let found = |n: u8| HostRecord {
        address: format!("198.51.100.{n}"),
        ..Default::default()
    };
    let mut hosts = Hosts::without_discovery((1..=20).map(found).collect(), Arc::new(|| {}));
    let ids: Vec<u64> = hosts.list.iter().map(|h| h.id).collect();
    let asked = std::cell::Cell::new(0);
    let ask = |_: &Hosts| {
        asked.set(asked.get() + 1);
        true
    };
    for id in &ids {
        assert!(!hosts.wan_address_for(*id, ask));
    }
    assert_eq!(asked.get(), 1);
    let answer = |hosts: &mut Hosts, result| {
        let id = ids[0];
        send(hosts, Event::Remote { id, result });
    };
    let wan = Ipv4Addr::new(93, 184, 216, 34);
    answer(&mut hosts, Ok(Some(wan)));
    let known = |h: &Host| h.record.remote_address.as_deref() == Some("93.184.216.34");
    assert!(hosts.list.iter().all(known));

    // The next one takes the answer that is there, until it is old.
    let next = hosts.insert(found(21));
    assert!(hosts.wan_address_for(next, ask));
    assert!(known(hosts.get(next).unwrap()));
    assert_eq!(asked.get(), 1);
    hosts.wan = hosts.wan.map(|(at, wan)| (at - WAN_ADDRESS_KEPT, wan));
    let last = hosts.insert(found(22));
    assert!(!hosts.wan_address_for(last, ask));
    assert_eq!(asked.get(), 2);
    // No answer is not asked for again at once either.
    answer(&mut hosts, Ok(None));
    assert!(!hosts.wan_address_for(last, ask));
    assert_eq!(asked.get(), 2);
}
