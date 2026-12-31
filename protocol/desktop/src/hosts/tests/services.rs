//! Discovery worker decisions through the desktop event queue and host store.

use super::classic_and_links::PEM;
use super::*;
use nightjar_core::hosts::poll::{PollIpError, PollIpSuccess};
use nightjar_policy::hosts::PollErrorKind;

const OLD: &str = "192.0.2.1";
const NEW: &str = "192.0.2.2";
const FIRST: u16 = DEFAULT_HTTP_PORT;
const SECOND: u16 = 48989;

fn saved(key: &str, port: u16) -> HostRecord {
    let mut record = paired_record("pc");
    record.set_host_key(key.into(), "pc");
    record.http_port = port;
    record.server_certificate = Some(PEM.into());
    record.set_alias(key);
    record
}

/// Only the network probe is simulated. Both services have the same server
/// certificate, so a successful pinned handshake alone cannot select one.
fn answer(hosts: &Hosts, id: u64, old_https: Option<u16>) -> Event {
    let host = hosts.get(id).unwrap();
    let event = Event::Info {
        id,
        seq: host.poll_seq + 1,
        address: host.record.address.clone(),
        path: InfoPath::Plain,
        result: Ok(Box::new(native_info_of("pc", false))),
    };
    hosts.selection(Some(host), host.record.server_id()).finish(
        event,
        host.record.manual,
        |server, probe, cert| {
            assert_eq!(server, "pc");
            if let Some(cert) = cert {
                assert_eq!(cert, [1, 2, 3]);
            }
            let mut info = native_info_of(server, cert.is_some());
            if probe.port == FIRST {
                assert_eq!(probe.address, OLD);
                info.https_port = old_https.ok_or_else(|| PollIpError {
                    candidate: probe.clone(),
                    kind: PollErrorKind::Unreachable,
                    message: None,
                })?;
            }
            Ok(PollIpSuccess {
                candidate: probe.clone(),
                info,
                path: if cert.is_some() {
                    InfoPath::Pinned
                } else {
                    InfoPath::Plain
                },
                should_clear_cert: false,
            })
        },
    )
}

#[test]
fn first_manual_tailnet_pair_keeps_its_address_and_pin_after_reopen() {
    for address in [
        "100.71.2.3",
        "fd7a:115c:a1e0::3",
        "my-pc",
        "my-pc.tail1234.ts.net",
    ] {
        let mut hosts = Hosts::without_discovery(Vec::new(), Arc::new(|| {}));
        let id = hosts.add_manual(address, Some(FIRST));
        assert!(hosts.apply_info(
            id,
            address.into(),
            InfoPath::Plain,
            Ok(Box::new(native_info_of("pc", false)))
        ));
        hosts.pairing_generation = 7;
        send(
            &mut hosts,
            Event::Paired {
                id,
                request: 7,
                result: Ok(PEM.into()),
            },
        );
        let (store, dir) = covers::art_store("tailnet-pair");
        store.save_hosts(&hosts.records()).unwrap();
        let saved = store.hosts();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].address, address);
        assert_eq!(saved[0].server_certificate.as_deref(), Some(PEM));
    }
}

#[test]
fn a_completed_ipv6_sighting_cannot_move_a_distinct_live_ipv4_service() {
    let v6 = "fd00::7";
    for (old_https, distinct) in [(Some(47983), true), (Some(47984), false), (None, false)] {
        let mut hosts = Hosts::without_discovery(vec![saved("pc", FIRST)], Arc::new(|| {}));
        sight(&mut hosts, "B", v6, SECOND);
        let id = hosts.list[1].id;
        // The worker can finish before the IPv4 part of the announcement.
        let event = answer(&hosts, id, old_https);
        send(&mut hosts, event);
        if distinct {
            assert_eq!(hosts.list[0].record, saved("pc", FIRST));
            let sibling = hosts.get(id).unwrap();
            assert_eq!(sibling.record.unique_id, "pc#48989");
            assert!(sibling.record.server_certificate.is_none());
            hosts.apply_discovery(
                "B".into(),
                vec![v6.parse().unwrap(), OLD.parse().unwrap()],
                SECOND,
            );
            assert_eq!(hosts.list.len(), 2);
            assert_eq!(hosts.list[0].record, saved("pc", FIRST));
        } else {
            // A live alias preserves the entire endpoint. An offline primary
            // can still move with the verified certificate.
            assert_eq!(hosts.list.len(), 1);
            assert_eq!(
                (
                    hosts.list[0].record.address.as_str(),
                    hosts.list[0].record.http_port
                ),
                if old_https.is_some() {
                    (OLD, FIRST)
                } else {
                    (v6, SECOND)
                }
            );
            assert_eq!(
                hosts.list[0].record.server_certificate.as_deref(),
                Some(PEM)
            );
        }
    }
}

#[test]
fn copied_pin_on_distinct_services_splits_and_survives_reopen() {
    let mut literal = saved("pc", 49989);
    literal.set_host_key("pc#48989".into(), "pc#48989");
    let mut hosts = Hosts::without_discovery(vec![saved("pc", FIRST), literal], Arc::new(|| {}));
    let id = hosts.add_manual(OLD, Some(SECOND));
    let event = answer(&hosts, id, Some(47983));
    send(&mut hosts, event);
    assert_eq!(hosts.list.len(), 3);
    let sibling = &hosts.get(id).unwrap().record;
    assert_eq!(sibling.server_id(), "pc");
    assert_eq!(sibling.unique_id, "pc#1");
    assert!(sibling.server_certificate.is_none());
    assert_eq!(
        hosts.list[0].record.server_certificate.as_deref(),
        Some(PEM)
    );
    assert!(hosts.list[0].record.other_http_ports.is_empty());

    let (store, dir) = covers::art_store("sibling-discovery");
    store.save_hosts(&hosts.records()).unwrap();
    let mut reopened = Hosts::without_discovery(store.hosts(), Arc::new(|| {}));
    std::fs::remove_dir_all(dir).unwrap();
    let id = reopened.add_manual(OLD, Some(SECOND));
    let event = answer(&reopened, id, None);
    send(&mut reopened, event);
    assert_eq!(reopened.get(id).unwrap().record.unique_id, "pc#1");
    assert_eq!(reopened.list[1].record.server_id(), "pc#48989");
    assert_eq!(reopened.list.len(), 3);
}

#[test]
fn a_live_alias_keeps_the_saved_port_and_a_move_preserves_overrides() {
    for (old_https, port, alternate) in [(Some(47984), FIRST, SECOND), (None, SECOND, FIRST)] {
        let mut hosts = Hosts::without_discovery(vec![saved("pc", FIRST)], Arc::new(|| {}));
        let known = hosts.list[0].id;
        let id = hosts.add_manual(OLD, Some(SECOND));
        let event = answer(&hosts, id, old_https);
        hosts.rename(known, "Keep this name");
        send(&mut hosts, event);
        assert_eq!(hosts.canonical_id(id), known);
        assert_eq!(hosts.list.len(), 1);
        let r = &hosts.list[0].record;
        assert_eq!(r.http_port, port);
        assert_eq!(r.other_http_ports, [alternate]);
        assert_eq!(r.server_certificate.as_deref(), Some(PEM));
        assert_eq!(r.alias.as_deref(), Some("Keep this name"));
    }
}

/// Two cards of one PC become one: the kept card's own controller remaps win scope by scope, and the
/// other card's fill in what it has none for.
#[test]
fn cards_that_become_one_keep_the_controller_remaps_of_both() {
    let remaps = |json| serde_json::from_value(json).unwrap();
    let mut mine = saved("pc", FIRST);
    mine.controller_maps = remaps(serde_json::json!({ "pc": { "usb:1": { "b16": 1 } } }));
    let mut hosts = Hosts::without_discovery(vec![mine], Arc::new(|| {}));
    let id = hosts.add_manual(OLD, Some(SECOND));
    let other = &mut hosts.get_mut(id).unwrap().record;
    other.controller_maps = remaps(serde_json::json!({
        "pc": { "usb:1": { "b16": 2 } },
        "uuid:game": { "usb:1": { "b17": 0 } },
    }));
    let event = answer(&hosts, id, Some(47984));
    send(&mut hosts, event);
    assert_eq!(hosts.list.len(), 1);
    let kept = remaps(serde_json::json!({
        "pc": { "usb:1": { "b16": 1 } },
        "uuid:game": { "usb:1": { "b17": 0 } },
    }));
    assert_eq!(hosts.list[0].record.controller_maps, kept);
}

#[test]
fn copied_pins_follow_established_ports_after_dhcp_and_reject_an_unknown_port() {
    let records = vec![saved("pc", FIRST), saved("pc#48989", SECOND)];
    let mut hosts = Hosts::without_discovery(records, Arc::new(|| {}));
    let id = hosts.add_manual(NEW, Some(SECOND));
    let event = answer(&hosts, id, None);
    send(&mut hosts, event);
    assert_eq!(hosts.canonical_id(id), hosts.list[1].id);
    assert_eq!(hosts.list[0].record.address, OLD);
    let moved = &hosts.list[1].record;
    assert_eq!(moved.address, NEW);
    assert!(moved.other_addresses.contains(&OLD.to_owned()));
    assert_eq!(moved.unique_id, "pc#48989");
    let before = hosts.records();
    let id = hosts.add_manual(NEW, Some(49989));
    let event = answer(&hosts, id, None);
    send(&mut hosts, event);
    assert_eq!(
        hosts.get(id).unwrap().error.as_deref(),
        Some(ANOTHER_PC_ANSWERS)
    );
    assert_eq!(&hosts.records()[..2], before);
}

#[test]
fn stale_discovery_pairing_and_unpair_cannot_change_a_new_selection() {
    let mut saved = saved("pc", FIRST);
    saved.other_addresses.push(NEW.into());
    let mut hosts = Hosts::without_discovery(vec![saved], Arc::new(|| {}));
    let known = hosts.list[0].id;
    let id = hosts.add_manual(OLD, Some(SECOND));
    let discovery = answer(&hosts, id, Some(47984));
    let unpair = hosts
        .selection(hosts.get(known), "pc")
        .checked(Event::Unpaired {
            id: known,
            result: Ok(()),
        });
    assert!(hosts.pin_address(known, Some(NEW)));
    send(&mut hosts, discovery);
    send(&mut hosts, unpair);
    assert_eq!(hosts.list.len(), 2);
    assert!(hosts.get(known).unwrap().paired());
    assert_eq!(hosts.get(known).unwrap().record.address, NEW);

    hosts.forget_pairing(known);
    let pair = hosts
        .selection(hosts.get(known), "pc")
        .checked(Event::Paired {
            id: known,
            request: hosts.pairing_generation,
            result: Ok(PEM.into()),
        });
    assert!(hosts.pin_address(known, None));
    send(&mut hosts, pair);
    assert!(!hosts.get(known).unwrap().paired());

    let discovery = answer(&hosts, id, None);
    let same = hosts.get(known).unwrap().record.clone();
    hosts.remove(known);
    let replacement = hosts.insert(same.clone());
    send(&mut hosts, discovery);
    assert_eq!(hosts.get(replacement).unwrap().record, same);
    assert!(hosts.get(id).unwrap().record.unique_id.is_empty());
}

#[test]
fn a_pending_pin_cannot_follow_a_selection_change_before_the_handshake() {
    let mut hosts = Hosts::without_discovery(Vec::new(), Arc::new(|| {}));
    let id = hosts.add_manual(OLD, Some(SECOND));
    let pending = hosts.get(id).unwrap().target();
    hosts.pending_pair = Some((Box::new(pending), Secret::Pin("1234".into())));
    hosts.get_mut(id).unwrap().record.address = NEW.into();
    hosts.sender.send(answer(&hosts, id, None)).unwrap();
    let (events, _) = hosts.drain(&egui::Context::default());
    assert!(
        matches!(events.as_slice(), [Event::Paired { result: Err(why), .. }] if why == PAIR_UNVERIFIED)
    );
    assert!(hosts.pending_pair.is_none());
    assert!(!hosts.get(id).unwrap().paired());
}

#[test]
fn a_sibling_key_is_not_a_wire_id_and_a_copied_pin_cannot_revoke_from_an_alternate() {
    let mut hosts = Hosts::without_discovery(
        vec![saved("pc", FIRST), saved("pc#48989", SECOND)],
        Arc::new(|| {}),
    );
    let id = hosts.list[1].id;
    for (address, wire, path) in [
        (OLD, "pc#48989", InfoPath::Pinned),
        (NEW, "pc", InfoPath::Refused),
    ] {
        let event = Event::Info {
            id,
            seq: hosts.list[1].info_seq + 1,
            address: address.into(),
            path,
            result: Ok(Box::new(native_info_of(wire, false))),
        };
        let checked =
            hosts
                .selection(hosts.get(id), "pc")
                .finish(event, false, |_, _, _| unreachable!());
        send(&mut hosts, checked);
        assert_eq!(hosts.list[1].error.as_deref(), Some(ANOTHER_PC_ANSWERS));
        assert_eq!(
            hosts.list[1].record.server_certificate.as_deref(),
            Some(PEM)
        );
        assert_eq!(hosts.list[1].record.address, OLD);
    }
}

/// A copy of the PC holds one of the PC's former addresses and answers a poll before the PC does.
/// The pairing ends only when the PC's own address no longer accepts this device.
#[test]
fn a_copy_at_a_former_address_cannot_end_the_pairing_of_a_pc_that_answers() {
    for path in [InfoPath::Refused, InfoPath::Pinned] {
        for accepts in [true, false] {
            let mut pc = saved("pc", FIRST);
            pc.other_addresses.push(NEW.into());
            let mut hosts = Hosts::without_discovery(vec![pc], Arc::new(|| {}));
            let id = hosts.list[0].id;
            let event = Event::Info {
                id,
                seq: 1,
                address: NEW.into(),
                path,
                result: Ok(Box::new(native_info_of("pc", false))),
            };
            let checked =
                hosts
                    .selection(hosts.get(id), "pc")
                    .finish(event, false, |server, probe, cert| {
                        assert_eq!((probe.address.as_str(), probe.port), (OLD, FIRST));
                        assert_eq!(cert, Some([1, 2, 3].as_slice()));
                        if !accepts {
                            return Err(PollIpError {
                                candidate: probe.clone(),
                                kind: PollErrorKind::Unreachable,
                                message: None,
                            });
                        }
                        Ok(PollIpSuccess {
                            candidate: probe.clone(),
                            info: native_info_of(server, true),
                            path: InfoPath::Pinned,
                            should_clear_cert: false,
                        })
                    });
            send(&mut hosts, checked);
            let host = hosts.get(id).unwrap();
            assert_eq!(host.reach, Reach::Online);
            assert_eq!(host.paired(), accepts);
            assert_eq!(host.record.server_certificate.is_some(), accepts);
            assert_eq!(host.record.address, if accepts { OLD } else { NEW });
        }
    }
}

/// Away from home the PC answers over the internet, while a copy of it in this network refuses
/// this device. The PC's own address is silent, or is the copy's here.
#[test]
fn a_copy_in_another_network_cannot_end_the_pairing_of_a_pc_connected_over_the_internet() {
    const REMOTE: &str = "203.0.113.5";
    // Where the copy answers, and whether it is a sighting or an answer to the card's own poll.
    for (copy, sighted) in [(NEW, false), (OLD, false), (NEW, true)] {
        for accepts in [true, false] {
            let case = format!("{copy} sighted={sighted} accepts={accepts}");
            let mut pc = saved("pc", FIRST);
            pc.remote_address = Some(REMOTE.into());
            let mut hosts = Hosts::without_discovery(vec![pc], Arc::new(|| {}));
            let known = hosts.list[0].id;
            let event = Event::Info {
                id: known,
                seq: 1,
                address: REMOTE.into(),
                path: InfoPath::Pinned,
                result: Ok(Box::new(native_info_of("pc", true))),
            };
            send(&mut hosts, event);
            assert_eq!(hosts.get(known).unwrap().connect_address(), REMOTE);

            let id = if sighted {
                sight(&mut hosts, "Copy", copy, FIRST);
                hosts.list[1].id
            } else {
                known
            };
            let event = Event::Info {
                id,
                seq: hosts.get(id).unwrap().info_seq + 1,
                address: copy.into(),
                path: if sighted {
                    InfoPath::Plain
                } else {
                    InfoPath::Refused
                },
                result: Ok(Box::new(native_info_of("pc", false))),
            };
            let checked = hosts
                .selection(hosts.get(id), if sighted { "" } else { "pc" })
                .finish(event, false, |server, probe, cert| {
                    assert_eq!(probe.port, FIRST);
                    assert_eq!(cert, Some([1, 2, 3].as_slice()));
                    let paired = accepts && probe.address == REMOTE;
                    if !paired && probe.address != copy {
                        return Err(PollIpError {
                            candidate: probe.clone(),
                            kind: PollErrorKind::Unreachable,
                            message: None,
                        });
                    }
                    Ok(PollIpSuccess {
                        candidate: probe.clone(),
                        info: native_info_of(server, paired),
                        path: if paired {
                            InfoPath::Pinned
                        } else {
                            InfoPath::Refused
                        },
                        should_clear_cert: !paired,
                    })
                });
            send(&mut hosts, checked);
            let host = hosts.get(known).unwrap();
            assert_eq!(host.paired(), accepts, "{case}");
            assert_eq!(host.record.server_certificate.is_some(), accepts, "{case}");
            let (address, connected) = if accepts { (OLD, REMOTE) } else { (copy, copy) };
            assert_eq!(host.record.address, address, "{case}");
            assert_eq!(host.connect_address(), connected, "{case}");
        }
    }
}

/// The PC did not answer while a copy's refusal was checked, but a poll found it before the
/// refusal was taken in: the sighting is checked again instead of ending the pairing.
#[test]
fn a_refusal_is_dropped_when_a_poll_found_the_pc_meanwhile() {
    for found in [false, true] {
        let mut hosts = Hosts::without_discovery(vec![saved("pc", FIRST)], Arc::new(|| {}));
        let known = hosts.list[0].id;
        let answers = |hosts: &mut Hosts| {
            let event = Event::Info {
                id: known,
                seq: hosts.get(known).unwrap().info_seq + 1,
                address: OLD.into(),
                path: InfoPath::Pinned,
                result: Ok(Box::new(native_info_of("pc", true))),
            };
            send(hosts, event);
        };
        // The later answer changes nothing saved, so only its arrival can matter.
        answers(&mut hosts);
        sight(&mut hosts, "Copy", NEW, FIRST);
        let sighted = hosts.list[1].id;
        let event = Event::Info {
            id: sighted,
            seq: 1,
            address: NEW.into(),
            path: InfoPath::Plain,
            result: Ok(Box::new(native_info_of("pc", false))),
        };
        let checked =
            hosts
                .selection(hosts.get(sighted), "")
                .finish(event, false, |server, probe, _| {
                    if probe.address == OLD {
                        return Err(PollIpError {
                            candidate: probe.clone(),
                            kind: PollErrorKind::Unreachable,
                            message: None,
                        });
                    }
                    Ok(PollIpSuccess {
                        candidate: probe.clone(),
                        info: native_info_of(server, false),
                        path: InfoPath::Refused,
                        should_clear_cert: true,
                    })
                });
        if found {
            let before = hosts.get(known).unwrap().record.clone();
            answers(&mut hosts);
            assert_eq!(hosts.get(known).unwrap().record, before);
            assert!(hosts.get(known).unwrap().paired());
        }
        send(&mut hosts, checked);
        let host = hosts.get(known).unwrap();
        assert_eq!(host.paired(), found);
        assert_eq!(host.record.address, if found { OLD } else { NEW });
    }
}

#[test]
fn former_ports_are_rechecked_for_both_manual_and_mdns_adds() {
    for manual in [true, false] {
        let mut pc = saved("pc", FIRST);
        pc.other_http_ports.push(SECOND);
        let mut hosts = Hosts::without_discovery(vec![pc], Arc::new(|| {}));
        let id = if manual {
            hosts.add_manual(OLD, Some(SECOND))
        } else {
            sight(&mut hosts, "B", OLD, SECOND);
            hosts.list[1].id
        };
        let event = answer(&hosts, id, Some(47983));
        send(&mut hosts, event);
        assert_eq!(hosts.get(id).unwrap().record.unique_id, "pc#48989");
        assert!(!hosts.get(id).unwrap().paired());
        assert_eq!(hosts.list[0].record.http_port, FIRST);
        assert_eq!(hosts.add_manual(OLD, Some(SECOND)), id);
    }
}

#[test]
fn ipv6_winning_mdns_checks_the_common_ipv4_for_copied_and_distinct_pins() {
    for (copied, incremental) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut hosts = Hosts::without_discovery(vec![saved("pc", FIRST)], Arc::new(|| {}));
        let v6 = "fd00::7";
        let both = vec![v6.to_owned(), OLD.to_owned()];
        hosts.apply_discovery(
            "B".into(),
            if incremental {
                vec![both[0].clone()]
            } else {
                both.clone()
            },
            SECOND,
        );
        let id = hosts.list[1].id;
        if incremental {
            hosts.list[1].asked_poll = Some(1);
            let stale = answer(&hosts, id, None);
            hosts.apply_discovery("B".into(), both.clone(), SECOND);
            send(&mut hosts, stale);
            assert_eq!(hosts.list[0].record, saved("pc", FIRST));
            assert!(hosts.get(id).unwrap().record.unique_id.is_empty());
            assert!(hosts.get(id).unwrap().asked_poll.is_none());
        }
        let event = Event::Info {
            id,
            seq: 1,
            address: v6.into(),
            path: InfoPath::Plain,
            result: Ok(Box::new(native_info_of("pc", false))),
        };
        let checked =
            hosts
                .selection(hosts.get(id), "")
                .finish(event, false, |server, probe, cert| {
                    assert_eq!(probe.address, OLD);
                    let mut info = native_info_of(server, cert.is_some());
                    if probe.port == FIRST {
                        info.https_port = 47983;
                    } else if cert.is_some() && !copied {
                        return Err(PollIpError {
                            candidate: probe.clone(),
                            kind: PollErrorKind::CertificateMismatch,
                            message: None,
                        });
                    }
                    Ok(PollIpSuccess {
                        candidate: probe.clone(),
                        info,
                        path: if cert.is_some() {
                            InfoPath::Pinned
                        } else {
                            InfoPath::Plain
                        },
                        should_clear_cert: false,
                    })
                });
        // A partial repeat and a reordered announcement must not
        // invalidate the worker which already has both candidates.
        hosts.apply_discovery("B".into(), vec![both[0].clone()], SECOND);
        hosts.apply_discovery("B".into(), vec![both[1].clone(), both[0].clone()], SECOND);
        send(&mut hosts, checked);
        assert_eq!(hosts.list[0].record, saved("pc", FIRST));
        let sibling = hosts.get(id).unwrap();
        assert_eq!(sibling.record.unique_id, "pc#48989");
        assert_eq!(sibling.record.address, OLD);
        assert!(sibling.record.other_addresses.iter().any(|a| a == v6));
        assert!(!sibling.paired());
    }
}

#[test]
fn pairing_survives_a_background_wan_lookup_but_not_a_pin_change() {
    for change_pin in [false, true] {
        let mut record = saved("pc", FIRST);
        record.server_certificate = None;
        let mut hosts = Hosts::without_discovery(vec![record], Arc::new(|| {}));
        let id = hosts.list[0].id;
        let checked = hosts.selection(hosts.get(id), "pc").checked(Event::Paired {
            id,
            request: 0,
            result: Ok(PEM.into()),
        });
        let r = &mut hosts.list[0].record;
        r.set_remote_endpoint("203.0.113.1".into(), FIRST);
        if change_pin {
            r.server_certificate = Some("replacement".into());
        }
        send(&mut hosts, checked);
        assert_eq!(
            hosts.list[0].record.server_certificate.as_deref(),
            Some(if change_pin { "replacement" } else { PEM })
        );
    }
}

#[test]
fn a_stale_punched_invite_does_not_replace_a_readded_pc() {
    let record = saved("pc", FIRST);
    let mut hosts = Hosts::without_discovery(vec![record.clone()], Arc::new(|| {}));
    let event = hosts.selection(None, "pc").checked(Event::Invited {
        id: None,
        result: Ok(Box::new(nightjar_core::invite::Redeemed {
            unique_id: "pc".into(),
            name: "Old".into(),
            address: "127.78.1.1:47989".parse().unwrap(),
            path: nightjar_core::internet::InternetPath::Punched,
            https_port: 47984,
            server_certificate_pem: PEM.into(),
            reply: "stale".into(),
        })),
    });
    hosts.remove(hosts.list[0].id);
    hosts.insert(record.clone());
    hosts.sender.send(event).unwrap();
    let (events, changed) = hosts.drain(&egui::Context::default());
    assert!(!changed);
    assert!(matches!(
        events.as_slice(),
        [Event::Invited { result: Err(why), .. }] if why == tr("This PC is no longer in your list.")
    ));
    assert_eq!(hosts.list[0].record, record);

    // A failure of its own is told as it came, whatever changed meanwhile.
    let selected = |hosts: &Hosts| hosts.selection(hosts.get(hosts.list[0].id), "pc");
    let invited = selected(&hosts).checked(Event::Invited {
        id: None,
        result: Err("expired".into()),
    });
    let paired = selected(&hosts).checked(Event::Paired {
        id: hosts.list[0].id,
        request: hosts.pairing_generation,
        result: Err(PAIR_PIN_WRONG.into()),
    });
    hosts.list[0].record.server_certificate = Some("replacement".into());
    hosts.sender.send(invited).unwrap();
    hosts.sender.send(paired).unwrap();
    let (events, _) = hosts.drain(&egui::Context::default());
    assert!(matches!(
        events.as_slice(),
        [Event::Invited { result: Err(invite), .. }, Event::Paired { result: Err(pin), .. }]
            if invite == "expired" && pin == PAIR_PIN_WRONG
    ));
}

#[test]
fn a_lan_invite_survives_a_background_wan_lookup() {
    let mut hosts = Hosts::without_discovery(vec![saved("pc", FIRST)], Arc::new(|| {}));
    let event = hosts.selection(None, "pc").checked(Event::Invited {
        id: None,
        result: Ok(Box::new(nightjar_core::invite::Redeemed {
            unique_id: "pc".into(),
            name: "PC".into(),
            address: (OLD.parse::<std::net::IpAddr>().unwrap(), FIRST).into(),
            path: nightjar_core::internet::InternetPath::Lan,
            https_port: 47984,
            server_certificate_pem: PEM.into(),
            reply: "renewed".into(),
        })),
    });
    hosts.list[0]
        .record
        .set_remote_endpoint("203.0.113.1".into(), FIRST);
    send(&mut hosts, event);
    let record = &hosts.list[0].record;
    assert_eq!(record.internet_play.as_deref(), Some("renewed"));
    assert_eq!(record.address, OLD);
    assert_eq!(record.remote_address.as_deref(), Some("203.0.113.1"));
}

/// The PC took a new address and forgot this device. Its refusal over the saved certificate
/// moves it and asks for a PIN, but only while no other saved PC has that certificate and the
/// saved address no longer accepts this device.
#[test]
fn a_moved_pc_that_forgot_this_device_asks_for_a_pin_again() {
    for (shared, copied) in [(false, false), (true, false), (false, true)] {
        let mut records = vec![saved("pc", FIRST)];
        if shared {
            let mut clone = saved("clone", FIRST);
            clone.set_host_key("clone".into(), "clone");
            clone.address = "192.0.2.3".into();
            records.push(clone);
        }
        let before = records.clone();
        let mut hosts = Hosts::without_discovery(records, Arc::new(|| {}));
        let known = hosts.list[0].id;
        sight(&mut hosts, "PC", NEW, FIRST);
        let sighted = hosts.list.last().unwrap().id;
        let event = Event::Info {
            id: sighted,
            seq: 1,
            address: NEW.into(),
            path: InfoPath::Plain,
            result: Ok(Box::new(native_info_of("pc", false))),
        };
        let checked =
            hosts
                .selection(hosts.get(sighted), "")
                .finish(event, false, |server, probe, _| {
                    if probe.address == OLD {
                        return if copied {
                            Ok(PollIpSuccess {
                                candidate: probe.clone(),
                                info: native_info_of(server, true),
                                path: InfoPath::Pinned,
                                should_clear_cert: false,
                            })
                        } else {
                            Err(PollIpError {
                                candidate: probe.clone(),
                                kind: PollErrorKind::Unreachable,
                                message: None,
                            })
                        };
                    }
                    assert_eq!(probe.address, NEW);
                    Ok(PollIpSuccess {
                        candidate: probe.clone(),
                        info: native_info_of(server, false),
                        path: InfoPath::Refused,
                        should_clear_cert: true,
                    })
                });
        send(&mut hosts, checked);
        if shared || copied {
            assert_eq!(&hosts.records()[..before.len()], before);
            assert_eq!(
                hosts.get(sighted).unwrap().error.as_deref(),
                Some(ANOTHER_PC_ANSWERS)
            );
            continue;
        }
        assert_eq!(hosts.list.len(), 1);
        let host = hosts.get(known).unwrap();
        assert_eq!(host.record.address, NEW);
        assert_eq!(host.record.alias.as_deref(), Some("pc"));
        assert!(!host.paired() && host.record.server_certificate.is_none());
        assert_eq!(host.reach, Reach::Online);
    }
}

/// A poll of an unpaired PC that answered at `address`, taken in as the worker sends it.
fn answers_at(hosts: &mut Hosts, id: u64, address: &str) {
    let event = Event::Info {
        id,
        seq: hosts.get(id).unwrap().info_seq + 1,
        address: address.into(),
        path: InfoPath::Plain,
        result: Ok(Box::new(native_info_of("pc", false))),
    };
    send(hosts, event);
}

#[test]
fn a_pin_typed_while_a_poll_finds_the_pcs_other_address_still_pairs() {
    // Alone, beside a second service of the same PC, and beside another PC with a copied ID.
    // The number in its key only tells the two apart; it is no port.
    let mut copy = saved("pc#48990", FIRST);
    copy.address = "192.0.2.3".into();
    for (other, kept) in [
        (None, true),
        (Some(saved("pc#48989", SECOND)), true),
        (Some(copy), false),
    ] {
        let mut record = saved("pc", FIRST);
        record.server_certificate = None;
        record.other_addresses.push(NEW.into());
        let mut records = vec![record];
        records.extend(other);
        let mut hosts = Hosts::without_discovery(records, Arc::new(|| {}));
        let id = hosts.list[0].id;
        answers_at(&mut hosts, id, OLD);
        let paired = hosts.selection(hosts.get(id), "pc").checked(Event::Paired {
            id,
            request: 0,
            result: Ok(PEM.into()),
        });
        // Wi-Fi was slow for a moment, so the PC's other adapter answered first.
        answers_at(&mut hosts, id, NEW);
        assert_eq!(hosts.get(id).unwrap().record.address, NEW);
        send(&mut hosts, paired);
        assert_eq!(
            hosts.get(id).unwrap().record.server_certificate.is_some(),
            kept,
            "only the route tells two PCs with one ID and port apart"
        );
    }
}

#[test]
fn an_accepted_invite_is_kept_when_polls_change_the_card_meanwhile() {
    let invited = |hosts: &Hosts| {
        hosts.selection(None, "pc").checked(Event::Invited {
            id: None,
            result: Ok(Box::new(nightjar_core::invite::Redeemed {
                unique_id: "pc".into(),
                name: "PC".into(),
                address: (OLD.parse::<std::net::IpAddr>().unwrap(), FIRST).into(),
                path: nightjar_core::internet::InternetPath::Lan,
                https_port: 47984,
                server_certificate_pem: PEM.into(),
                reply: "renewed".into(),
            })),
        })
    };
    // The guest's time was over: the first poll finds the old pairing gone.
    let mut expired = Hosts::without_discovery(vec![saved("pc", FIRST)], Arc::new(|| {}));
    let event = invited(&expired);
    let id = expired.list[0].id;
    info_lands(&mut expired, id, native_info_of("pc", false));
    assert!(expired.list[0].record.server_certificate.is_none());
    send(&mut expired, event);
    // The PC was found on this network while the invite was being opened.
    let mut found = Hosts::without_discovery(Vec::new(), Arc::new(|| {}));
    let event = invited(&found);
    sight(&mut found, "PC", OLD, FIRST);
    let id = found.list[0].id;
    answers_at(&mut found, id, OLD);
    send(&mut found, event);
    for hosts in [&expired, &found] {
        assert_eq!(hosts.list.len(), 1);
        let record = &hosts.list[0].record;
        assert_eq!(record.server_certificate.as_deref(), Some(PEM));
        assert_eq!(record.internet_play.as_deref(), Some("renewed"));
    }
}

#[test]
fn a_pin_and_an_invite_for_one_pc_both_finish_unless_another_pc_answered() {
    const OTHER_PEM: &str = "-----BEGIN CERTIFICATE-----\nBAUG\n-----END CERTIFICATE-----\n";
    for (invite_first, invite_pem) in [
        (true, PEM),
        (false, PEM),
        (true, OTHER_PEM),
        (false, OTHER_PEM),
    ] {
        let mut record = saved("pc", FIRST);
        record.server_certificate = None;
        let mut hosts = Hosts::without_discovery(vec![record], Arc::new(|| {}));
        let id = hosts.list[0].id;
        let pin = hosts.selection(hosts.get(id), "pc").checked(Event::Paired {
            id,
            request: 0,
            result: Ok(PEM.into()),
        });
        let invite = hosts.selection(None, "pc").checked(Event::Invited {
            id: None,
            result: Ok(Box::new(nightjar_core::invite::Redeemed {
                unique_id: "pc".into(),
                name: "PC".into(),
                address: (OLD.parse::<std::net::IpAddr>().unwrap(), FIRST).into(),
                path: nightjar_core::internet::InternetPath::Lan,
                https_port: 47984,
                server_certificate_pem: invite_pem.into(),
                reply: "the invite's".into(),
            })),
        });
        let (first, second) = if invite_first {
            (invite, pin)
        } else {
            (pin, invite)
        };
        hosts.sender.send(first).unwrap();
        hosts.sender.send(second).unwrap();
        let (events, _) = hosts.drain(&egui::Context::default());
        let results: Vec<_> = events
            .into_iter()
            .map(|event| match event {
                Event::Paired { result, .. } => result.map(|_| ()),
                Event::Invited { result, .. } => result.map(|_| ()),
                _ => unreachable!(),
            })
            .collect();
        let record = &hosts.list[0].record;
        if invite_pem == PEM {
            assert_eq!(results, [Ok(()), Ok(())]);
            assert_eq!(record.server_certificate.as_deref(), Some(PEM));
            assert_eq!(record.internet_play.as_deref(), Some("the invite's"));
        } else {
            // Two PCs with one ID: the first one stays, and the warning is right.
            let why = if invite_first {
                PAIR_UNVERIFIED
            } else {
                INVITE_KNOWN_PC
            };
            assert_eq!(results, [Ok(()), Err(why.to_owned())]);
            let kept = if invite_first { OTHER_PEM } else { PEM };
            assert_eq!(record.server_certificate.as_deref(), Some(kept));
        }
    }
}

#[test]
fn a_pin_waits_for_whichever_announced_address_answers() {
    let mut hosts = Hosts::without_discovery(Vec::new(), Arc::new(|| {}));
    // The first address belongs to an adapter of virtual machines that nothing here reaches.
    let addresses = vec![OLD.parse().unwrap(), NEW.parse().unwrap()];
    hosts.apply_discovery("PC".into(), addresses, FIRST);
    let id = hosts.list[0].id;
    let picked = hosts.get(id).unwrap().target();
    hosts.pending_pair = Some((Box::new(picked), Secret::Pin("1234".into())));
    let event = Event::Info {
        id,
        seq: 1,
        address: NEW.into(),
        path: InfoPath::Plain,
        result: Ok(Box::new(native_info_of("pc", false))),
    };
    hosts.sender.send(event).unwrap();
    let (events, _) = hosts.drain(&egui::Context::default());
    // It goes on to the handshake, which only lacks this test's missing key.
    assert!(
        matches!(events.as_slice(), [Event::Paired { result: Err(why), .. }] if why != PAIR_UNVERIFIED)
    );
    assert_eq!(hosts.get(id).unwrap().record.address, NEW);
}

#[test]
fn a_link_pairs_at_its_own_address_when_the_pc_is_listed_under_another() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut record = saved("pc", port);
    record.server_certificate = None;
    record.other_addresses.push("127.0.0.1".into());
    let mut hosts = Hosts::without_discovery(vec![record], Arc::new(|| {}));
    hosts.set_identity(Arc::new(ClientIdentity::generate().unwrap()));
    let id = hosts.list[0].id;
    let link = |host: &str| PairingUri {
        host: host.into(),
        port,
        otp: "4821".into(),
        passphrase: "hunter2".into(),
        unique_id: "pc".into(),
        cert_sha256: [9; 32],
        name: "PC".into(),
    };
    hosts.pair_link(id, link("127.0.0.1"));
    assert!(hosts.events.try_recv().is_err(), "not refused");
    let deadline = Instant::now() + Duration::from_secs(20);
    while listener.accept().is_err() {
        assert!(
            Instant::now() < deadline,
            "the link's address was not asked"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    // An address this PC was never known by is still not its link.
    hosts.pair_link(id, link(NEW));
    assert!(hosts.pairing.is_none());
    let refused = std::iter::from_fn(|| hosts.events.try_recv().ok())
        .any(|e| matches!(e, Event::Paired { result: Err(why), .. } if why == PAIR_LINK_MISMATCH));
    assert!(refused);
}

/// The card says that the PC may have been set up again only once it was asked, and a link can
/// start Nightjar.
#[test]
fn the_link_of_a_pc_that_was_set_up_again_gets_its_own_card() {
    let link = |id: &str, cert_sha256: [u8; 32]| PairingUri {
        host: OLD.into(),
        port: FIRST,
        otp: "4821".into(),
        passphrase: "hunter2".into(),
        unique_id: id.into(),
        cert_sha256,
        name: "PC".into(),
    };
    let pinned = nightjar_core::http::certificate_sha256(PEM).unwrap();
    for paired in [false, true] {
        let mut record = saved("pc", FIRST);
        // An unpaired PC is told apart by its ID, a paired one by its certificate.
        let (cert, other) = if paired {
            (pinned, link("pc", [9; 32]))
        } else {
            record.server_certificate = None;
            ([9; 32], link("new", [9; 32]))
        };
        let mut hosts = Hosts::without_discovery(vec![record.clone()], Arc::new(|| {}));
        let known = hosts.list[0].id;
        for id in ["pc", ""] {
            assert_eq!(hosts.add_linked(&link(id, cert)), known);
        }
        let id = hosts.add_linked(&other);
        assert_ne!(id, known, "paired: {paired}");
        assert_eq!(hosts.add_linked(&other), id, "one card");
        hosts.identity = Some(Arc::new(ClientIdentity::generate().unwrap()));
        hosts.pair_link(id, other);
        assert!(hosts.pending_pair.is_some(), "asked who is there");
        assert_eq!(hosts.get(known).unwrap().record, record);
    }
}
