//! Unit tests for invites, sleep/power token handshakes, host updates and certificate mismatch handling.

use super::classic_and_links::{INFO, PEM};
use super::*;
use nightjar_policy::away::PathFailure;

const TOKEN_A: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const TOKEN_B: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

/// A reply as the PC sends it: supported, allowed and available, then the token.
fn power_reply(status: u16, message: &str, flags: [bool; 3], token: Option<&str>) -> PowerReply {
    PowerReply {
        status,
        message: message.into(),
        version: 1,
        sleep_supported: flags[0],
        sleep_allowed: flags[1],
        sleep_available: flags[2],
        active_session_policy: "idle-only".into(),
        token: token.map(Into::into),
        token_lifetime_seconds: 30,
        accepted: status == 202,
    }
}

/// A PC that hands out `tokens` in turn and answers each sleep request with `sleep`.
struct FakePc {
    tokens: std::cell::RefCell<Vec<&'static str>>,
    sleep: fn() -> Result<PowerReply, PowerError>,
    calls: std::cell::RefCell<Vec<String>>,
}

impl FakePc {
    fn new(tokens: &[&'static str], sleep: fn() -> Result<PowerReply, PowerError>) -> Self {
        Self {
            tokens: std::cell::RefCell::new(tokens.to_vec()),
            sleep,
            calls: Default::default(),
        }
    }
    fn calls(&self) -> Vec<String> {
        self.calls.borrow().clone()
    }
}

impl PowerHost for FakePc {
    fn power_capabilities(&self) -> Result<PowerReply, PowerError> {
        self.calls.borrow_mut().push("GET".into());
        let mut tokens = self.tokens.borrow_mut();
        let token = (!tokens.is_empty()).then(|| tokens.remove(0));
        Ok(power_reply(200, "", [true, true, token.is_some()], token))
    }
    fn sleep(&self, token: &str) -> Result<PowerReply, PowerError> {
        self.calls.borrow_mut().push(format!("POST {token}"));
        (self.sleep)()
    }
}

fn accepted() -> Result<PowerReply, PowerError> {
    Ok(power_reply(
        202,
        "Sleep request accepted; native completion is not confirmed",
        [true, true, false],
        None,
    ))
}

fn invite_link(name: &str) -> rubylight_protocol::invite_uri::ParsedInvite {
    rubylight_protocol::invite_uri::ParsedInvite::V1(rubylight_protocol::invite_uri::InviteUri {
        secret: [3; 32],
        unique_id: "HOST-1".into(),
        cert_sha256: [7; 32],
        name: name.into(),
        expires: 4_000_000_000,
        permission: "controller".into(),
        ports: rubylight_protocol::invite_uri::InvitePorts {
            http: 47989,
            https: 47984,
            ..Default::default()
        },
        session: None,
        endpoints: Vec::new(),
        nat: String::new(),
        ipv6: Vec::new(),
        lan: Vec::new(),
        external_ipv4: None,
        mapped_ports: false,
    })
}

#[test]
fn add_pc_reads_invites_and_refuses_a_broken_one_as_an_invite() {
    let invite = invite_link("Den");
    let pasted = format!(
        "  {}
",
        invite.to_uri()
    );
    assert_eq!(
        parse_entry(&pasted),
        Ok(Entry::Invite(Box::new(invite.clone())))
    );
    // Pasting the full two-line message from "Copy invite" (or single-line flattened paste) works.
    let copy_message = format!(
        "Join my game with Nightjar: open this link in Nightjar, or copy it and paste it under Add PC.\n{}",
        invite.to_uri()
    );
    assert_eq!(
        parse_entry(&copy_message),
        Ok(Entry::Invite(Box::new(invite.clone())))
    );
    let flattened = format!(
        "Join my game with Nightjar: open this link in Nightjar, or copy it and paste it under Add PC.{}",
        invite.to_uri()
    );
    assert_eq!(
        parse_entry(&flattened),
        Ok(Entry::Invite(Box::new(invite.clone())))
    );
    let broken = invite.to_uri().replace("&perm=controller", "&perm=admin");
    assert_eq!(parse_entry(&broken), Err(INVITE_INVALID));
    assert_eq!(INVITE_INVALID, nightjar_core::invite::NOT_AN_INVITE);
}

#[test]
fn the_engines_invite_errors_are_the_ones_translated() {
    for known in [
        nightjar_core::invite::NOT_AN_INVITE,
        nightjar_core::invite::EXPIRED,
        nightjar_core::invite::REFUSED,
        nightjar_core::invite::INTERNET_OFF,
    ] {
        crate::strings::with_lang(crate::strings::Lang::De, || {
            assert_ne!(
                invite_error(known, PathFailure::Unknown),
                known,
                "{known} has a German text"
            );
        });
    }
    assert_eq!(
        invite_error("the PC did not answer", PathFailure::Unknown),
        "the PC did not answer"
    );
    // The PC's own reason is quoted in the app's language, whatever it says about a path.
    let reason = "Pairing is turned off on this PC. Turn it on there, then try again.";
    let said = nightjar_policy::hosts::invite_refused_because(reason);
    crate::strings::with_lang(crate::strings::Lang::De, || {
        assert_eq!(
            invite_error(&said, PathFailure::PcSilent),
            format!("Der PC sagt: „{reason}“")
        );
    });
    // A friend whose invite did not reach the PC reads what to do, not every path that was tried.
    for reason in [
        nightjar_core::internet::path_failure(
            "a direct internet path: the PC did not answer in time",
        ),
        PathFailure::NetworkBlocks,
    ] {
        assert_ne!(reason, PathFailure::Unknown);
        let words = invite_error(
            "The PC could not be reached. Tried IPv6: no answer.",
            reason,
        );
        assert!(words.contains("It hasn’t been used up."), "{words}");
    }
}

/// The details page takes the engine's words apart: every reason it can give has its translation.
#[test]
fn the_engines_words_for_an_unreachable_pc_are_the_ones_translated() {
    use nightjar_core::internet::{InternetPath, Outcome, failure_message};
    use nightjar_desktop_ui::unreachable::unreachable_text;
    use rubylight_traverse::client::{
        BOTH_SYMMETRIC, PC_SILENT, RECORD_NOT_FOUND, RECORD_NOT_STORED, UDP_BLOCKED,
    };
    let reasons = [
        BOTH_SYMMETRIC,
        PC_SILENT,
        RECORD_NOT_FOUND,
        RECORD_NOT_STORED,
        UDP_BLOCKED,
    ];
    let tried = |lan: Outcome, punched: Outcome| {
        failure_message(&[
            (InternetPath::Lan, lan.clone()),
            (InternetPath::Ipv6, lan.clone()),
            (InternetPath::MappedIpv4, lan),
            (InternetPath::Punched, punched),
        ])
    };
    let mut all = vec![
        tried(Outcome::Unknown, Outcome::Unknown),
        tried(Outcome::NoAnswer, Outcome::NoAnswer),
    ];
    all.extend(reasons.map(|why| tried(Outcome::NoAnswer, Outcome::Failed(why.into()))));
    crate::strings::with_lang(crate::strings::Lang::De, || {
        for words in all {
            let shown = unreachable_text(&words);
            assert_eq!(shown.lines().count(), 4, "{shown}");
            for line in shown.lines() {
                let (_, outcome) = line.split_once(": ").unwrap();
                assert!(!words.contains(outcome), "{outcome} is still English");
            }
        }
    });
}

const OTHER_PEM: &str = "-----BEGIN CERTIFICATE-----
BAUG
-----END CERTIFICATE-----
";

fn redeemed_as(unique_id: &str, pem: &str) -> nightjar_core::invite::Redeemed {
    nightjar_core::invite::Redeemed {
        unique_id: unique_id.into(),
        name: "Den".into(),
        address: "203.0.113.9:47989".parse().unwrap(),
        path: nightjar_core::internet::InternetPath::MappedIpv4,
        https_port: 47984,
        server_certificate_pem: pem.into(),
        reply: "the invite's".into(),
    }
}

// A link anyone can write names the ID of a PC the player already paired, with the certificate of
// the PC it really leads to: the paired PC keeps its certificate and its internet details.
#[test]
fn an_invite_never_replaces_the_certificate_of_a_pc_paired_with_another_one() {
    let mut known = paired_record("HOST-1");
    known.server_certificate = Some(PEM.into());
    known.internet_play = Some("its own".into());
    known.https_port = 47984;
    let mut hosts = Hosts::without_discovery(vec![known], Arc::new(|| {}));

    // Before anything is sent: the link's certificate is not the one this PC is paired with.
    hosts.redeem_invite(invite_link("Den"));
    assert!(matches!(
        hosts.events.try_recv(),
        Ok(Event::Invited { result: Err(why), id: None }) if why == INVITE_KNOWN_PC
    ));

    // And once more where the PC is kept, whatever led there.
    assert_eq!(
        hosts.apply_invite(&redeemed_as("HOST-1", OTHER_PEM)),
        Err(INVITE_KNOWN_PC.to_owned())
    );
    assert_eq!(
        hosts.apply_invite(&redeemed_as("HOST-1", "not a certificate")),
        Err(INVITE_KNOWN_PC.to_owned())
    );
    assert_eq!(hosts.list.len(), 1);
    let record = &hosts.list[0].record;
    assert_eq!(record.server_certificate.as_deref(), Some(PEM));
    assert_eq!(record.internet_play.as_deref(), Some("its own"));
}

#[test]
fn a_punched_invite_keeps_the_lan_address_and_supersedes_an_old_internet_read() {
    let mut known = paired_record("HOST-1");
    known.server_certificate = Some(PEM.into());
    known.internet_play = Some("old".into());
    let lan = known.address.clone();
    let mut hosts = Hosts::without_discovery(vec![known], Arc::new(|| {}));
    let host = &mut hosts.list[0];
    host.native.loading = true;
    host.native.full_at = Some(std::time::Instant::now());
    host.hub_inflight = true;
    let direct_probe = host.internet_polls.clone();
    let persist = host
        .hub_persist_epoch
        .load(std::sync::atomic::Ordering::Acquire);
    let stale = Event::InternetPlay {
        id: host.id,
        epoch: host.native_epoch,
        unique_id: host.record.unique_id.clone(),
        result: Ok("old".into()),
    };
    let mut redeemed = redeemed_as("HOST-1", PEM);
    redeemed.path = nightjar_core::internet::InternetPath::Punched;
    redeemed.address = "127.78.1.2:48989".parse().unwrap();
    hosts.apply_invite(&redeemed).unwrap();
    hosts.sender.send(stale).unwrap();
    hosts.drain(&egui::Context::default());
    let host = &hosts.list[0];
    assert_eq!(host.record.address, lan);
    assert_eq!(host.record.http_port, 48989);
    assert_eq!(host.record.internet_play.as_ref(), Some(&redeemed.reply));
    assert_eq!(host.reach, Reach::Offline);
    assert!(direct_probe.is_cancelled());
    assert!(!host.internet_polls.is_cancelled());
    assert!(!host.native.loading);
    assert!(host.native.full_at.is_none());
    assert!(!host.hub_inflight);
    assert_ne!(
        host.hub_persist_epoch
            .load(std::sync::atomic::Ordering::Acquire),
        persist
    );
}

/// The library opens right after the invite, before the device's own tunnel is up.
#[test]
fn a_pc_reads_as_being_checked_right_after_a_punched_invite() {
    // Takes the connection and never answers, so the real check stays out.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    for listed in [false, true] {
        let mut known = paired_record("HOST-1");
        known.server_certificate = Some(PEM.into());
        known.address = "127.0.0.1".into();
        let records = if listed { vec![known] } else { Vec::new() };
        let mut hosts = Hosts::without_discovery(records, Arc::new(|| {}));
        hosts.identity = Some(Arc::new(ClientIdentity::generate().unwrap()));
        let mut redeemed = redeemed_as("HOST-1", PEM);
        redeemed.path = nightjar_core::internet::InternetPath::Punched;
        redeemed.address = silent.local_addr().unwrap();
        redeemed.https_port = redeemed.address.port();
        let id = hosts.apply_invite(&redeemed).unwrap();
        let host = hosts.get(id).unwrap();
        assert_eq!(hosts.list.len(), 1);
        assert_eq!(host.reach, Reach::Offline, "the first check may punch");
        assert!(host.checking, "listed before: {listed}");
        // Only this check's answer ends it.
        let (seq, address) = (host.poll_seq, host.record.address.clone());
        for (seq, checking) in [(seq - 1, true), (seq, false)] {
            let event = Event::Info {
                id,
                seq,
                address: address.clone(),
                path: InfoPath::Plain,
                result: Err("no answer".into()),
            };
            hosts.sender.send(event).unwrap();
            hosts.drain(&egui::Context::default());
            assert_eq!(hosts.get(id).unwrap().checking, checking);
        }
    }
}

#[test]
fn an_invite_answered_from_outside_keeps_the_home_address_first() {
    let away = [
        (InternetPath::Ipv6, "[2001:db8::9]:48989"),
        (InternetPath::MappedIpv4, "203.0.113.9:48989"),
    ];
    for (path, at) in away {
        let mut redeemed = redeemed_as("HOST-1", PEM);
        (redeemed.path, redeemed.address) = (path, at.parse().unwrap());
        let address = redeemed.address.ip().to_string();
        let mut known = paired_record("HOST-1");
        known.server_certificate = Some(PEM.into());
        let home = known.address.clone();
        let mut hosts = Hosts::without_discovery(vec![known.clone()], Arc::new(|| {}));
        for _ in 0..2 {
            hosts.apply_invite(&redeemed).unwrap();
            let host = &hosts.list[0];
            assert_eq!(
                (&host.record.address, host.record.http_port),
                (&home, 48989)
            );
            assert_eq!(
                poll_addresses(&host.record),
                [home.clone(), address.clone()]
            );
            // The library is read before the next poll, from where the PC answered.
            assert_eq!(host.connect_address(), address);
        }

        // Found by an earlier invite, and never at home.
        known.address = "198.51.100.7".into();
        known.set_remote_endpoint(known.address.clone(), 47989);
        let mut hosts = Hosts::without_discovery(vec![known.clone()], Arc::new(|| {}));
        hosts.apply_invite(&redeemed).unwrap();
        assert_eq!(hosts.list[0].record.address, address);

        // At home, the address it had there before is kept too.
        redeemed.path = InternetPath::Lan;
        redeemed.address = "192.0.2.44:48989".parse().unwrap();
        known.remote_address = None;
        known.address = home.clone();
        let mut hosts = Hosts::without_discovery(vec![known], Arc::new(|| {}));
        hosts.apply_invite(&redeemed).unwrap();
        let record = &hosts.list[0].record;
        assert_eq!(
            (&*record.address, &record.other_addresses[..]),
            ("192.0.2.44", &[home][..])
        );
    }
}

#[test]
fn an_invite_renews_the_pc_it_proved_and_adds_one_not_listed() {
    let mut known = paired_record("HOST-1");
    known.server_certificate = Some(PEM.into());
    known.internet_play = Some("its own".into());
    let mut hosts = Hosts::without_discovery(vec![known], Arc::new(|| {}));
    let id = hosts.list[0].id;

    // The same certificate: the PC itself, which gets the invite's details.
    assert_eq!(hosts.apply_invite(&redeemed_as("HOST-1", PEM)), Ok(id));
    assert_eq!(hosts.list.len(), 1);
    assert_eq!(
        hosts.list[0].record.internet_play.as_deref(),
        Some("the invite's")
    );

    // A PC not on the list is added with the certificate the invite proved.
    let added = hosts
        .apply_invite(&redeemed_as("HOST-2", OTHER_PEM))
        .unwrap();
    assert_ne!(added, id);
    assert_eq!(hosts.list.len(), 2);
    assert_eq!(
        hosts
            .get(added)
            .unwrap()
            .record
            .server_certificate
            .as_deref(),
        Some(OTHER_PEM)
    );

    // A PC found on the network and never paired has no certificate to keep.
    let mut found = paired_record("HOST-3");
    found.server_certificate = None;
    let mut hosts = Hosts::without_discovery(vec![found], Arc::new(|| {}));
    let id = hosts.list[0].id;
    assert_eq!(
        hosts.apply_invite(&redeemed_as("HOST-3", OTHER_PEM)),
        Ok(id)
    );
    assert_eq!(
        hosts.list[0].record.server_certificate.as_deref(),
        Some(OTHER_PEM)
    );
}

#[test]
fn add_pc_reads_addresses_and_pairing_links() {
    assert_eq!(
        parse_entry(" 192.168.1.20:48123 "),
        Ok(Entry::Address("192.168.1.20".into(), Some(48123)))
    );
    assert_eq!(parse_entry("[::1]"), Ok(Entry::Address("::1".into(), None)));
    assert_eq!(
        parse_entry("https://192.168.1.20:47990"),
        Ok(Entry::Address("192.168.1.20".into(), None))
    );
    assert_eq!(
        parse_entry("homepc:47990/"),
        Ok(Entry::Address("homepc".into(), None))
    );
    assert_eq!(
        parse_entry("https://[fe80::1]:47990/devices"),
        Ok(Entry::Address("fe80::1".into(), None))
    );
    assert_eq!(
        parse_entry("homepc:47989"),
        Ok(Entry::Address("homepc".into(), Some(47989)))
    );
    assert_eq!(
        parse_entry("http://192.168.1.20:47989/"),
        Ok(Entry::Address("192.168.1.20".into(), None))
    );
    for bad_host in [
        "not a host",
        "https://user@192.168.1.20:47990",
        "ftp://192.168.1.20",
        "ssh://homepc",
        "https://192.168.1.20:99999",
    ] {
        assert_eq!(parse_entry(bad_host), Err(ADDRESS_INVALID), "{bad_host}");
    }
    for bad_port in ["pc:port", "pc:0", "[::1]:65536"] {
        assert_eq!(parse_entry(bad_port), Err(PORT_INVALID));
    }
    let invitation = PairingUri {
        host: "192.168.6.2".into(),
        port: 48123,
        otp: "4821".into(),
        passphrase: "a&b=c d".into(),
        unique_id: "0123ABCD".into(),
        cert_sha256: [7; 32],
        name: "Wohnzimmer-PC".into(),
    };
    let pasted = format!("  {}\n", invitation.to_uri());
    assert_eq!(
        parse_entry(&pasted),
        Ok(Entry::Link(Box::new(invitation.clone())))
    );
    // As Windows' shell hands a link over; whoever copies it from there pastes this form.
    let from_shell = invitation.to_uri().replacen("pair?", "pair/?", 1);
    assert_eq!(
        parse_entry(&from_shell),
        Ok(Entry::Link(Box::new(invitation.clone())))
    );
    let v6 = PairingUri {
        host: "[fe80::1%eth0]".into(),
        ..invitation.clone()
    };
    let Ok(Entry::Link(link)) = parse_entry(&v6.to_uri()) else {
        panic!("an IPv6 link")
    };
    assert_eq!(
        link.host, "fe80::1%eth0",
        "kept without brackets, like a typed address"
    );
    // A broken link is refused as a link, never added as an address.
    let short = invitation
        .to_uri()
        .replace(&"07".repeat(32), &"07".repeat(31));
    assert_eq!(parse_entry(&short), Err(LINK_INVALID));
    assert_eq!(parse_entry("rubylight://pair?v=2"), Err(LINK_INVALID));
    assert_eq!(
        pair_error(&nightjar_core::http::Error::CertificateMismatch),
        PAIR_LINK_MISMATCH
    );
}

#[test]
fn sleep_spends_the_offered_token_and_the_answer_reaches_the_ui() {
    let pc = FakePc::new(&[TOKEN_A], accepted);
    let (token, at) = sleep_token(&pc).unwrap();
    assert_eq!(token, TOKEN_A);
    assert!(matches!(
        sleep_confirmed(&pc, token, at),
        Ok(SleepStep::Accepted)
    ));
    assert_eq!(
        pc.calls(),
        ["GET".to_owned(), format!("POST {TOKEN_A}")],
        "one offer, one request"
    );

    let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], Arc::new(|| {}));
    let id = hosts.list[0].id;
    hosts
        .sender
        .send(Event::Sleep {
            id,
            ask: 1,
            name: "PC".into(),
            confirmed: true,
            both: false,
            result: Ok(SleepStep::Accepted),
        })
        .unwrap();
    let (events, changed) = hosts.drain(&egui::Context::default());
    assert!(!changed);
    assert!(matches!(
        events[..],
        [Event::Sleep {
            confirmed: true,
            both: false,
            result: Ok(SleepStep::Accepted),
            ..
        }]
    ));
}

#[test]
fn sleep_both_calls_remote_first_and_local_only_after_acceptance() {
    use nightjar_core::http::{Error, Refusal};
    struct TracingPowerHost {
        trace: std::cell::RefCell<Vec<&'static str>>,
        reply: fn() -> Result<PowerReply, PowerError>,
    }
    impl PowerHost for TracingPowerHost {
        fn power_capabilities(&self) -> Result<PowerReply, PowerError> {
            self.trace.borrow_mut().push("remote_caps");
            Ok(power_reply(200, "", [true, true, true], Some(TOKEN_A)))
        }
        fn sleep(&self, token: &str) -> Result<PowerReply, PowerError> {
            assert_eq!(token, TOKEN_A);
            self.trace.borrow_mut().push("remote_sleep");
            (self.reply)()
        }
    }
    let run =
        |reply: fn() -> Result<PowerReply, PowerError>, local_offer: Option<()>, busy: bool| {
            let remote = TracingPowerHost {
                trace: std::cell::RefCell::new(Vec::new()),
                reply,
            };
            let (token, at) = sleep_token(&remote).expect("token");
            let remote_result = sleep_confirmed(&remote, token, at);
            let local_step = sleep_both_local_step(true, &remote_result, local_offer, busy, |()| {
                remote.trace.borrow_mut().push("local_sleep");
            });
            (remote.trace.into_inner(), remote_result, local_step)
        };

    // Accepted: remote called once first, then local called once.
    let (trace, remote_res, local_step) = run(accepted, Some(()), false);
    assert_eq!(trace, ["remote_caps", "remote_sleep", "local_sleep"]);
    assert!(matches!(remote_res, Ok(SleepStep::Accepted)));
    assert_eq!(local_step, Some(Ok(true)));

    // Denied/refused: local is never called.
    let refused = || {
        Err(PowerError::Refused {
            refusal: Refusal::Conflict,
            reply: power_reply(409, "Busy", [true, true, false], None),
        })
    };
    let (trace, remote_res, local_step) = run(refused, Some(()), false);
    assert_eq!(trace, ["remote_caps", "remote_sleep"]);
    assert_eq!(remote_res.err().as_deref(), Some("Busy"));
    assert_eq!(local_step, None);

    // Timed out / IO error: local is never called.
    let timed_out = || {
        Err(PowerError::Host(Error::Io(
            std::io::ErrorKind::TimedOut.into(),
        )))
    };
    let (trace, remote_res, local_step) = run(timed_out, Some(()), false);
    assert_eq!(trace, ["remote_caps", "remote_sleep"]);
    assert!(remote_res.is_err());
    assert_eq!(local_step, None);

    // Remote accepted but this computer has no sleep offer: local is never called.
    let (trace, remote_res, local_step) = run(accepted, None, false);
    assert_eq!(trace, ["remote_caps", "remote_sleep"]);
    assert!(matches!(remote_res, Ok(SleepStep::Accepted)));
    assert!(matches!(local_step, Some(Err(_))));

    // Remote accepted while another local power request is already active: no second call.
    let (trace, _, local_step) = run(accepted, Some(()), true);
    assert_eq!(trace, ["remote_caps", "remote_sleep"]);
    assert_eq!(local_step, Some(Ok(false)));

    // Unconfirmed offer step never triggers local sleep.
    let mut local_called = false;
    let step = sleep_both_local_step(false, &Ok(SleepStep::Accepted), Some(()), false, |()| {
        local_called = true
    });
    assert_eq!(step, None);
    assert!(!local_called);
}

#[test]
fn a_token_older_than_25_seconds_is_asked_for_again_before_it_is_spent() {
    let ago = |s| {
        let now = Handed::now();
        Handed {
            at: now.at.checked_sub(Duration::from_secs(s)).unwrap(),
            wall: now.wall - Duration::from_secs(s),
        }
    };
    let pc = FakePc::new(&[TOKEN_B], accepted);
    assert!(sleep_confirmed(&pc, TOKEN_A.into(), ago(24)).is_ok());
    assert_eq!(
        pc.calls(),
        [format!("POST {TOKEN_A}")],
        "a young token is spent as it is"
    );

    let pc = FakePc::new(&[TOKEN_B], accepted);
    assert!(sleep_confirmed(&pc, TOKEN_A.into(), ago(26)).is_ok());
    assert_eq!(
        pc.calls(),
        ["GET".to_owned(), format!("POST {TOKEN_B}")],
        "the fresh token is spent"
    );

    // A PC that no longer offers a token (busy by now) says so, and nothing is spent.
    let pc = FakePc::new(&[], accepted);
    assert_eq!(
        sleep_confirmed(&pc, TOKEN_A.into(), ago(26))
            .err()
            .as_deref(),
        Some(SLEEP_BUSY)
    );
    assert_eq!(pc.calls(), ["GET"]);
}

#[test]
fn a_token_is_as_old_as_either_clock_says_even_across_suspend() {
    let now = Handed::now();
    let secs = Duration::from_secs;
    // Suspended for a minute: the monotonic clock missed it, the wall clock did not.
    let suspended = Handed {
        at: now.at.checked_sub(secs(1)).unwrap(),
        wall: now.wall - secs(61),
    };
    let pc = FakePc::new(&[TOKEN_B], accepted);
    assert!(sleep_confirmed(&pc, TOKEN_A.into(), suspended).is_ok());
    assert_eq!(
        pc.calls(),
        ["GET".to_owned(), format!("POST {TOKEN_B}")],
        "the stale token is not spent"
    );
    // The wall clock set back: the monotonic age still counts.
    let set_back = Handed {
        at: now.at.checked_sub(secs(26)).unwrap(),
        wall: now.wall + secs(3600),
    };
    assert!(set_back.age() >= SLEEP_TOKEN_REFRESH);
    let fresh = Handed {
        at: now.at.checked_sub(secs(1)).unwrap(),
        wall: now.wall + secs(3600),
    };
    assert!(fresh.age() < SLEEP_TOKEN_REFRESH);
}

#[test]
fn a_refusal_shows_the_hosts_words_and_a_failed_request_says_what_failed() {
    use nightjar_core::http::{Error, Refusal};
    let busy = || {
        Err(PowerError::Refused {
            refusal: Refusal::Conflict,
            reply: power_reply(
                409,
                "End all applications and sessions before requesting sleep",
                [true, true, false],
                None,
            ),
        })
    };
    let pc = FakePc::new(&[TOKEN_A], busy);
    assert_eq!(
        sleep_confirmed(&pc, TOKEN_A.into(), Handed::now())
            .err()
            .as_deref(),
        Some("End all applications and sessions before requesting sleep"),
        "exactly as sent"
    );
    let silent = || {
        Err(PowerError::Refused {
            refusal: Refusal::Unauthorized,
            reply: power_reply(401, "", [false; 3], None),
        })
    };
    assert_eq!(
        sleep_confirmed(&FakePc::new(&[], silent), TOKEN_A.into(), Handed::now())
            .err()
            .as_deref(),
        Some("The PC refused with status 401.")
    );
    let timeout = || {
        Err(PowerError::Host(Error::Io(
            std::io::ErrorKind::TimedOut.into(),
        )))
    };
    assert_eq!(
        sleep_confirmed(&FakePc::new(&[], timeout), TOKEN_A.into(), Handed::now())
            .err()
            .as_deref(),
        Some("The PC did not answer.")
    );
}

/// A PC offering Restart and Shut down: hands out `tokens` in turn, answers a request with `post`.
struct FakePowerPc {
    tokens: std::cell::RefCell<Vec<&'static str>>,
    reason: Option<&'static str>,
    post: fn() -> Result<(), nightjar_core::http::Error>,
    calls: std::cell::RefCell<Vec<String>>,
}

impl PcPowerHost for FakePowerPc {
    fn pc_power(&self) -> Result<PcPowerOffer, nightjar_core::http::Error> {
        use nightjar_core::http::PowerAvailability;
        self.calls.borrow_mut().push("GET".into());
        let mut tokens = self.tokens.borrow_mut();
        let token = (!tokens.is_empty()).then(|| tokens.remove(0).to_owned());
        let available = PowerAvailability {
            available: token.is_some(),
            reason: self.reason.map(Into::into),
        };
        Ok(PcPowerOffer {
            restart: available.clone(),
            shutdown: available,
            token,
            token_lifetime_s: 30,
            ..Default::default()
        })
    }
    fn power_pc(&self, action: PcPower, token: &str) -> Result<(), nightjar_core::http::Error> {
        self.calls
            .borrow_mut()
            .push(format!("POST {} {token}", action.path()));
        (self.post)()
    }
}

fn power_pc(
    tokens: &[&'static str],
    reason: Option<&'static str>,
    post: fn() -> Result<(), nightjar_core::http::Error>,
) -> FakePowerPc {
    FakePowerPc {
        tokens: std::cell::RefCell::new(tokens.to_vec()),
        reason,
        post,
        calls: Default::default(),
    }
}

#[test]
fn restart_and_shut_down_spend_a_fresh_token_and_show_the_hosts_refusal() {
    use nightjar_core::http::{Error, native_api::error::ApiError};
    let ok = || Ok(());
    let pc = power_pc(&[TOKEN_A], None, ok);
    let Ok(PcPowerStep::Offer {
        token,
        at,
        wake_from_off: false,
    }) = pc_power_token(&pc, PcPower::Restart)
    else {
        panic!("an offer")
    };
    assert!(matches!(
        pc_power_confirmed(&pc, PcPower::Restart, token, at),
        Ok(PcPowerStep::Accepted)
    ));
    assert_eq!(
        *pc.calls.borrow(),
        ["GET".to_owned(), format!("POST power/restart {TOKEN_A}")]
    );

    // An old token is replaced before it is spent, as Sleep PC does.
    let now = Handed::now();
    let old = Handed {
        at: now.at.checked_sub(Duration::from_secs(26)).unwrap(),
        wall: now.wall - Duration::from_secs(26),
    };
    let pc = power_pc(&[TOKEN_B], None, ok);
    assert!(pc_power_confirmed(&pc, PcPower::ShutDown, TOKEN_A.into(), old).is_ok());
    assert_eq!(
        *pc.calls.borrow(),
        ["GET".to_owned(), format!("POST power/shutdown {TOKEN_B}")]
    );

    // A busy PC: its reason as it is, or ours when it gives none; nothing is spent.
    let pc = power_pc(&[], Some("TV is streaming from this PC."), ok);
    assert_eq!(
        pc_power_token(&pc, PcPower::ShutDown).err().as_deref(),
        Some("TV is streaming from this PC.")
    );
    assert_eq!(
        pc_power_token(&power_pc(&[], None, ok), PcPower::Restart)
            .err()
            .as_deref(),
        Some(PC_POWER_BUSY)
    );

    // A refused request shows the host's words.
    let refused = || {
        let error: ApiError = serde_json::from_str(
            r#"{"code":"host_in_use","message":"Desk is streaming from this PC.","setting":null,"retry_after_ms":null}"#,
        )
        .unwrap();
        Err(Error::Api {
            status: 409,
            error: Box::new(error),
        })
    };
    let pc = power_pc(&[TOKEN_A], None, refused);
    assert_eq!(
        pc_power_confirmed(&pc, PcPower::Restart, TOKEN_A.into(), Handed::now())
            .err()
            .as_deref(),
        Some("Desk is streaming from this PC.")
    );
}

/// A PC that answers `GET /power` with these refusals in turn, then stops answering; each
/// marked unconfirmed by the second field.
struct RefusingPc(std::cell::RefCell<Vec<Option<&'static str>>>, bool);

impl PcPowerHost for RefusingPc {
    fn pc_power(&self) -> Result<PcPowerOffer, nightjar_core::http::Error> {
        let mut answers = self.0.borrow_mut();
        if answers.is_empty() {
            return Err(nightjar_core::http::Error::NotFound("/power".into()));
        }
        Ok(PcPowerOffer {
            last_refusal: answers.remove(0).map(Into::into),
            last_refusal_unconfirmed: self.1,
            ..Default::default()
        })
    }
    fn power_pc(&self, _: PcPower, _: &str) -> Result<(), nightjar_core::http::Error> {
        panic!("the refusal check never asks again")
    }
}

#[test]
fn a_refusal_after_the_pc_took_the_request_is_shown() {
    let refusing = |answers: &[Option<&'static str>]| {
        RefusingPc(std::cell::RefCell::new(answers.to_vec()), false)
    };
    let windows = "Windows refused to restart the PC: Access is denied. (exit code 5)";
    assert_eq!(
        pc_power_refusal(&refusing(&[None, None, Some(windows)]), 10, || {}),
        Some(LateRefusal::Refused(windows.into()))
    );
    // Windows did not confirm it in time: the host says so, and it is no refusal.
    let unanswered =
        "Windows did not confirm the request in time; the PC may still restart: process timed out";
    let unconfirmed = RefusingPc(std::cell::RefCell::new(vec![None, Some(unanswered)]), true);
    assert_eq!(
        pc_power_refusal(&unconfirmed, 10, || {}),
        Some(LateRefusal::Unconfirmed(unanswered.into()))
    );
    // Going down: the PC stops answering, nothing to show.
    assert_eq!(pc_power_refusal(&refusing(&[None]), 10, || {}), None);
    // Never says within the reads.
    assert_eq!(
        pc_power_refusal(&refusing(&[None, None, None, Some(windows)]), 3, || {}),
        None
    );
}

/// A PC during an update: `GET /update` answers in turn (None: not answering), and
/// `/serverinfo` says `running` once the answers run out.
struct UpdatingPc {
    answers: std::cell::RefCell<Vec<Option<HostUpdate>>>,
    running: Option<&'static str>,
}

impl UpdateHost for UpdatingPc {
    fn host_update(&self) -> Result<HostUpdate, nightjar_core::http::Error> {
        let mut answers = self.answers.borrow_mut();
        match (!answers.is_empty()).then(|| answers.remove(0)).flatten() {
            Some(update) => Ok(update),
            None => Err(nightjar_core::http::Error::NotFound("/update".into())),
        }
    }
    fn running_version(&self) -> Option<String> {
        if self.answers.borrow().is_empty() {
            self.running.map(Into::into)
        } else {
            Some("3.3.0".into())
        }
    }
}

#[test]
fn an_update_fails_at_once_without_a_target_and_follows_the_pcs_phase_error_and_wait() {
    let update = |phase: &str, error: Option<&str>, waiting: Option<&str>| HostUpdate {
        current_version: "3.3.0".into(),
        latest_version: Some("v3.4.0".into()),
        phase: phase.into(),
        install_supported: true,
        error: error.map(Into::into),
        waiting_for: waiting.map(Into::into),
        install_now: false,
    };
    // The 202 offers nothing newer: no 15-minute wait for version "".
    let none = HostUpdate {
        latest_version: None,
        ..update("waiting", None, None)
    };
    assert_eq!(update_target(&none), Err(UPDATE_GONE.to_owned()));
    assert_eq!(
        update_target(&update("waiting", None, None)),
        Ok("3.4.0".to_owned())
    );
    let pc = |answers: Vec<Option<HostUpdate>>, running| UpdatingPc {
        answers: answers.into(),
        running,
    };
    let follow_most = |pc: &UpdatingPc, polls, most| {
        let mut said = Vec::new();
        let result = follow_update(pc, "3.4.0", polls, most, || {}, |step| said.push(step));
        (result, said)
    };
    let follow = |pc: &UpdatingPc, polls| follow_most(pc, polls, u32::MAX);
    // Back on the new version.
    let (result, said) = follow(
        &pc(
            vec![Some(update("downloading", None, None)), None],
            Some("3.4.0"),
        ),
        10,
    );
    assert_eq!(
        (result, said),
        (Ok(UpdateStep::Back("3.4.0".into())), vec![])
    );
    // The updater failed: its words, at once.
    let failed = update(
        "failed",
        Some("Installer verification failed; no files were installed"),
        None,
    );
    let (result, _) = follow(&pc(vec![Some(failed)], None), 10);
    assert_eq!(
        result,
        Err("Installer verification failed; no files were installed".into())
    );
    let (result, _) = follow(&pc(vec![Some(update("failed", None, None))], None), 10);
    assert_eq!(result, Err(UPDATE_FAILED.into()));
    // Gone, then back on the old version with nothing under way: setup gave up.
    let (result, _) = follow(
        &pc(
            vec![
                Some(update("installing", None, None)),
                None,
                Some(update("idle", None, None)),
            ],
            None,
        ),
        10,
    );
    assert!(
        result.as_ref().is_err_and(|e| e.contains("3.3.0")),
        "{result:?}"
    );
    // Waiting for another device's stream: said once, and not counted against the wait.
    let tv = "TV is streaming from this PC.";
    let waits = vec![Some(update("ready", None, Some(tv))); 5];
    let (result, said) = follow(&pc([waits, vec![None]].concat(), Some("3.4.0")), 2);
    assert_eq!(
        (result, said),
        (
            Ok(UpdateStep::Back("3.4.0".into())),
            vec![UpdateStep::Waiting(tv.into())]
        )
    );
    // Nothing ever comes back.
    let (result, _) = follow(
        &pc(vec![Some(update("installing", None, None)); 3], None),
        3,
    );
    assert_eq!(
        result,
        Err(trf(
            "The PC did not come back with version {} in time.",
            &[&"3.4.0"]
        ))
    );
    // Another device's stream holds it for `most` reads at most, then the wait gives up.
    let held = pc(
        vec![Some(update("ready", None, Some(tv))); 6],
        Some("3.4.0"),
    );
    let (result, said) = follow_most(&held, 2, 4);
    assert_eq!(
        result,
        Err(trf(
            "The PC did not come back with version {} in time.",
            &[&"3.4.0"]
        ))
    );
    assert_eq!(
        (said, held.answers.borrow().len()),
        (vec![UpdateStep::Waiting(tv.into())], 2)
    );
    assert_eq!(UPDATE_MAX_WAIT.as_secs(), 3 * 60 * 60);
}

/// The PC's last answer, with the power fields when `power` is (supported, allowed).
fn sleep_info(rubylight: bool, power: Option<(bool, bool)>) -> ServerInfo {
    let mut extra = String::new();
    if rubylight {
        extra.push_str("<RustHostVersion>3.0.0</RustHostVersion>");
    }
    if let Some((supported, allowed)) = power {
        extra.push_str(&format!(
            "<PowerActionVersion>1</PowerActionVersion><SleepSupported>{}</SleepSupported><SleepAllowed>{}</SleepAllowed>",
            u8::from(supported),
            u8::from(allowed)
        ));
    }
    ServerInfo::parse(&INFO.replace("</root>", &format!("{extra}</root>")), 47989).unwrap()
}

#[test]
fn sleep_is_offered_only_by_a_pc_that_says_so() {
    let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], Arc::new(|| {}));
    let host = &mut hosts.list[0];
    host.reach = Reach::Online;
    host.info = Some(sleep_info(false, None));
    assert_eq!(
        host.sleep_option(),
        None,
        "a stock host never shows Sleep PC"
    );
    host.info = Some(sleep_info(true, None));
    assert_eq!(
        host.sleep_option(),
        None,
        "nor a Rubylight without the power API"
    );
    host.info = Some(sleep_info(true, Some((false, true))));
    assert_eq!(host.sleep_option(), None, "nor a PC that cannot sleep");
    host.info = Some(sleep_info(false, Some((true, false))));
    assert_eq!(
        host.sleep_option(),
        Some(Err(SLEEP_NOT_ALLOWED)),
        "not for this device: shown with the reason"
    );
    host.info = Some(sleep_info(false, Some((true, true))));
    assert_eq!(host.sleep_option(), Some(Ok(())));
    host.reach = Reach::Offline;
    assert_eq!(
        host.sleep_option(),
        None,
        "a PC that does not answer is not asked"
    );
}

#[test]
fn an_offer_without_a_token_says_why() {
    let reply =
        |flags| move || -> Result<PowerReply, PowerError> { Ok(power_reply(200, "", flags, None)) };
    struct Offer(Box<dyn Fn() -> Result<PowerReply, PowerError>>);
    impl PowerHost for Offer {
        fn power_capabilities(&self) -> Result<PowerReply, PowerError> {
            (self.0)()
        }
        fn sleep(&self, _: &str) -> Result<PowerReply, PowerError> {
            unreachable!("nothing to spend")
        }
    }
    for (flags, why) in [
        ([false, true, false], SLEEP_UNSUPPORTED),
        ([true, false, false], SLEEP_NOT_ALLOWED),
        ([true, true, false], SLEEP_BUSY),
        ([true, true, true], SLEEP_BUSY),
    ] {
        assert_eq!(
            sleep_token(&Offer(Box::new(reply(flags)))).err().as_deref(),
            Some(why)
        );
    }
}

/// A paired PC comes back at a new address (a new DHCP lease, only new IPv6 addresses after a
/// reboot or a wake): the sighting there is polled over plain HTTP, where every host says "not
/// paired". It merges into the paired PC, which keeps its pairing and takes the new address; only
/// the pinned PC's own word (its refusal of this device) drops the pairing.
#[test]
fn a_paired_pc_at_a_new_address_keeps_its_pairing() {
    let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], Arc::new(|| {}));
    let id = hosts.list[0].id;
    info_lands(&mut hosts, id, native_info());
    assert!(hosts.list[0].paired());

    sight(&mut hosts, "PC", "192.0.2.50", 0);
    assert_eq!(
        hosts.list.len(),
        2,
        "a sighting at an address not listed is a new entry until it answers"
    );
    let sighted = hosts.list[1].id;
    send(
        &mut hosts,
        Event::Info {
            path: InfoPath::Plain,
            id: sighted,
            seq: 1,
            address: "192.0.2.50".into(),
            result: Ok(Box::new(native_info_of("uid", false))),
        },
    );
    assert_eq!(
        hosts.list.len(),
        1,
        "the same unique ID: merged into the paired PC"
    );
    let host = &hosts.list[0];
    assert_eq!(host.id, id);
    assert_eq!(
        host.record.server_certificate.as_deref(),
        Some("pem"),
        "the pairing survives an HTTP answer"
    );
    assert_eq!(
        host.record.address, "192.0.2.50",
        "the PC moves to the new address"
    );
    assert!(
        host.record
            .other_addresses
            .contains(&"192.0.2.1".to_owned()),
        "the old one is kept among its others"
    );
    assert!(host.paired(), "Nightjar does not ask for a PIN");

    // The poll over pinned HTTPS at the new address confirms it.
    info_lands(&mut hosts, id, native_info());
    assert!(hosts.list[0].paired() && hosts.list[0].reach == Reach::Online);

    // A poll that left over plain HTTP before a pairing ended lands after it: the new pin stays.
    let plain = Event::Info {
        path: InfoPath::Plain,
        id,
        seq: hosts.list[0].info_seq + 1,
        address: "192.0.2.50".into(),
        result: Ok(Box::new(native_info_of("uid", false))),
    };
    send(&mut hosts, plain);
    assert!(hosts.list[0].paired());

    // The pinned PC refusing this device (401 over pinned HTTPS) is the PC forgetting it.
    let refused = Event::Info {
        path: InfoPath::Refused,
        id,
        seq: hosts.list[0].info_seq + 1,
        address: "192.0.2.50".into(),
        result: Ok(Box::new(native_info_of("uid", false))),
    };
    send(&mut hosts, refused);
    assert!(
        hosts.list[0].record.server_certificate.is_none(),
        "the PC forgot this device: pair again"
    );
}

/// Another certificate at the PC's address (another PC took its lease, or a second streaming app
/// answers on the same ports): no HTTP answer of that one is taken. The PC keeps its pairing and
/// its unique ID, and reads as away with the reason.
#[test]
fn another_certificate_at_the_address_keeps_the_pairing_and_the_unique_id() {
    let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], Arc::new(|| {}));
    let id = hosts.list[0].id;
    info_lands(&mut hosts, id, native_info());
    let error = poll_error(&nightjar_core::http::Error::CertificateMismatch);
    assert_eq!(error, ANOTHER_PC_ANSWERS);
    // The PC's own web console, whose 401 says nothing about the pairing either.
    let console = nightjar_core::http::Error::Status {
        code: 401,
        message: "Unauthorized".into(),
    };
    assert_eq!(poll_error(&console), ANOTHER_PC_ANSWERS);
    let seq = hosts.list[0].info_seq + 1;
    send(
        &mut hosts,
        Event::Info {
            path: InfoPath::Plain,
            id,
            seq,
            address: "192.0.2.1".into(),
            result: Err(error),
        },
    );
    let host = &hosts.list[0];
    assert_eq!(
        host.record.server_certificate.as_deref(),
        Some("pem"),
        "the pin stays"
    );
    assert_eq!(
        host.record.unique_id, "uid",
        "the unique ID is not the other one's"
    );
    assert_eq!(host.reach, Reach::Offline);
    assert_eq!(host.error.as_deref(), Some(ANOTHER_PC_ANSWERS));
    // Other failures read as before.
    assert_eq!(
        poll_error(&nightjar_core::http::Error::NotPaired),
        describe(&nightjar_core::http::Error::NotPaired)
    );
}

/// Another certificate at the PC's first address and a timeout at the next (its IPv6 or remote
/// address): the PC reads as away with the reason the user can act on, not the last timeout.
#[test]
fn another_certificate_is_the_reason_over_a_later_paths_failure() {
    let mut failure = PollFailure::default();
    failure.failed(poll_error(&nightjar_core::http::Error::CertificateMismatch));
    failure.failed(describe(&nightjar_core::http::Error::Io(
        std::io::ErrorKind::TimedOut.into(),
    )));
    assert_eq!(failure.reason(), ANOTHER_PC_ANSWERS);
    let mut failure = PollFailure::default();
    failure.failed("timed out".into());
    assert_eq!(
        failure.reason(),
        "timed out",
        "otherwise the last failure, as before"
    );
    assert_eq!(PollFailure::default().reason(), "No address");
}

/// A plain answer for a paired PC (a poll that left before its pairing ended) is taken in for the
/// address only: the PC stays at Checking… for the pinned check that follows, and the flag that
/// asks for it is spent.
#[test]
fn a_late_plain_answer_leaves_checking_to_the_pinned_check() {
    let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], Arc::new(|| {}));
    let id = hosts.list[0].id;
    info_lands(&mut hosts, id, native_info());
    let host = hosts.get_mut(id).unwrap();
    (host.poll_seq, host.polling, host.checking) = (host.info_seq + 1, true, true);
    let seq = host.poll_seq;
    send(
        &mut hosts,
        Event::Info {
            path: InfoPath::Plain,
            id,
            seq,
            address: "192.0.2.1".into(),
            result: Ok(Box::new(native_info_of("uid", false))),
        },
    );
    let host = hosts.get(id).unwrap();
    assert!(host.paired());
    assert!(
        host.checking && host.polling,
        "the pinned check, not the plain answer, ends Checking…"
    );
    assert!(!host.pinned_check, "the check was asked for once");
}

#[test]
fn missing_identity_or_host_on_pair_or_invite_emits_error_and_wakes() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let wakes = Arc::new(AtomicUsize::new(0));
    let w = wakes.clone();
    let waker: Waker = Arc::new(move || {
        w.fetch_add(1, Ordering::SeqCst);
    });
    let mut hosts = Hosts::without_discovery(Vec::new(), waker);
    hosts.redeem_invite(invite_link("Den"));
    assert!(matches!(
        hosts.events.try_recv(),
        Ok(Event::Invited {
            result: Err(_),
            id: None
        })
    ));
    assert_eq!(wakes.load(Ordering::SeqCst), 1);

    hosts.pair(999, "1234".into(), None);
    assert!(matches!(
        hosts.events.try_recv(),
        Ok(Event::Paired {
            id: 999,
            result: Err(_),
            ..
        })
    ));
    assert_eq!(wakes.load(Ordering::SeqCst), 2);
}

/// Another window took over Moonlight's key while this one was open: whichever way a PC is paired
/// here, it gets to know the key the next start uses.
#[test]
fn every_way_to_pair_uses_the_key_that_is_saved() {
    use nightjar_core::hosts::{IdentityFile, IdentityStore};
    let dir = std::env::temp_dir().join(format!("nightjar-hosts-key-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let own = Arc::new(ClientIdentity::generate().unwrap());
    let taken = ClientIdentity::generate().unwrap();
    let store = IdentityStore::open(&dir);
    store
        .save_identity(&IdentityFile {
            unique_id: taken.unique_id().into(),
            certificate_pem: taken.certificate_pem().into(),
            private_key_pem: taken.private_key_pem().into(),
        })
        .unwrap();
    let link = PairingUri {
        host: "192.0.2.9".into(),
        port: DEFAULT_HTTP_PORT,
        otp: "4821".into(),
        passphrase: "hunter2".into(),
        unique_id: "den".into(),
        cert_sha256: [9; 32],
        name: "Den".into(),
    };
    // It ran out long ago, so nobody is asked.
    let invite = rubylight_protocol::invite_uri::ParsedInvite::V2(
        rubylight_protocol::invite_uri::InviteUriV2 {
            secret: [3; 32],
            cert_sha256: [7; 32],
            unique_id: "HOST-1".into(),
            name: "Den".into(),
            expires: 1,
            permission: "controller".into(),
            server: None,
        },
    );
    // None of them names a PC of the list: the key is looked at first.
    type Pair<'a> = &'a dyn Fn(&mut Hosts);
    let ways: [(&str, Pair); 4] = [
        ("PIN", &|hosts| hosts.pair(999, "1234".into(), None)),
        ("one-time PIN", &|hosts| {
            hosts.pair(999, "1234".into(), Some("hunter2".into()));
        }),
        ("link", &|hosts| hosts.pair_link(999, link.clone())),
        ("invite", &|hosts| hosts.redeem_invite(invite.clone())),
    ];
    for (way, pair) in ways {
        let mut hosts = Hosts::without_discovery(Vec::new(), Arc::new(|| {}));
        hosts.set_identity(own.clone());
        hosts.pair_with_key_of(store.clone());
        pair(&mut hosts);
        let used = hosts.identity().unwrap().certificate_pem();
        assert_eq!(used, taken.certificate_pem(), "{way}");
    }
    // No saved key, or one that can't be read, leaves the one in use.
    std::fs::write(dir.join("identity.json"), "{ damaged").unwrap();
    let mut hosts = Hosts::without_discovery(Vec::new(), Arc::new(|| {}));
    hosts.set_identity(own.clone());
    hosts.pair_with_key_of(store);
    hosts.pair(999, "1234".into(), None);
    assert!(Arc::ptr_eq(hosts.identity().unwrap(), &own));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn away_wake_keys_follow_native_offerings_unpair_and_remove() {
    use nightjar_core::http::native_api::wake_relay::{RelayCredential, WakeRelayBundle};
    let dir = std::env::temp_dir().join(format!("nightjar-hosts-wakerelay-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut hosts = Hosts::without_discovery(vec![paired_record("uid-1")], Arc::new(|| {}));
    hosts.load_wake_relay_keys(&dir);
    let id = hosts.list[0].id;
    let info = native_info_of("uid-1", true);
    info_lands(&mut hosts, id, info);

    let bundle = WakeRelayBundle {
        target_id: "uid-1".into(),
        epoch: 1,
        device: "a".repeat(64),
        relays: vec![RelayCredential {
            id: "r1".into(),
            name: "Home NUC".into(),
            secret: "b".repeat(64),
        }],
    };
    let epoch = hosts.get(id).unwrap().native_epoch;
    let read = NativeRead {
        pairing_requests: Vec::new(),
        capabilities: Some(native_caps(&[], false)),
        library: Some(library().into()),
        session: Ok(session("idle")),
        wake: None,
        wake_relay: Some(crate::hosts::wake_relay::WakeRelaySync::Offered(Some(
            bundle.clone(),
        ))),
        update: None,
        workstation_status: None,
    };
    send(
        &mut hosts,
        Event::Native {
            id,
            epoch,
            seq: 1,
            result: Ok(Box::new(read)),
        },
    );
    assert_eq!(
        hosts.wake_relay_keys.get("uid-1"),
        Some(crate::hosts::wake_relay::KeptEntry::Relays(bundle))
    );

    // Offline + not on home network selects away wake path and supports cancellation without touching live sockets.
    let started = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let saw_cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let started_bg = Arc::clone(&started);
    let finished_bg = Arc::clone(&finished);
    let saw_cancel_bg = Arc::clone(&saw_cancel);
    hosts.set_away_wake_runner(Arc::new(move |_bundle, _pc, cancel, _progress| {
        started_bg.store(true, std::sync::atomic::Ordering::Release);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                saw_cancel_bg.store(true, std::sync::atomic::Ordering::Release);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        finished_bg.store(true, std::sync::atomic::Ordering::Release);
        (crate::hosts::wake_relay::Outcome::Cancelled, Vec::new())
    }));

    hosts.list[0].reach = Reach::Offline;
    hosts.list[0].record.address = "198.51.100.42".into();
    match hosts.start_wake(id, 1) {
        WakeStart::Relay { initial_status } => assert!(initial_status.contains("Home NUC")),
        other => panic!(
            "expected Relay start, got {:?}",
            matches!(other, WakeStart::Lan)
        ),
    }
    let wait_deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !started.load(std::sync::atomic::Ordering::Acquire)
        && std::time::Instant::now() < wait_deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(hosts.wake_cancel.is_some());
    hosts.cancel_wake();
    assert!(hosts.wake_cancel.is_none());
    while !finished.load(std::sync::atomic::Ordering::Acquire)
        && std::time::Instant::now() < wait_deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(saw_cancel.load(std::sync::atomic::Ordering::Acquire));
    let mut events = Vec::new();
    while std::time::Instant::now() < wait_deadline {
        let (batch, _) = hosts.drain(&egui::Context::default());
        events.extend(batch);
        if matches!(
            events.last(),
            Some(Event::WakeRelayDone {
                outcome: crate::hosts::wake_relay::Outcome::Cancelled,
                ..
            })
        ) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(matches!(
        events.last(),
        Some(Event::WakeRelayDone {
            outcome: crate::hosts::wake_relay::Outcome::Cancelled,
            ..
        })
    ));

    // Dropping offer forgets cached bundle.
    let read_off = NativeRead {
        pairing_requests: Vec::new(),
        capabilities: Some(native_caps(&[], false)),
        library: None,
        session: Ok(session("idle")),
        wake: None,
        wake_relay: Some(crate::hosts::wake_relay::WakeRelaySync::NotOffered),
        update: None,
        workstation_status: None,
    };
    send(
        &mut hosts,
        Event::Native {
            id,
            epoch,
            seq: 2,
            result: Ok(Box::new(read_off)),
        },
    );
    assert_eq!(hosts.wake_relay_keys.get("uid-1"), None);

    // Re-store Offered(None) then test unpair / remove cleans it up.
    let read_no_relays = NativeRead {
        pairing_requests: Vec::new(),
        capabilities: Some(native_caps(&[], false)),
        library: None,
        session: Ok(session("idle")),
        wake: None,
        wake_relay: Some(crate::hosts::wake_relay::WakeRelaySync::Offered(None)),
        update: None,
        workstation_status: None,
    };
    send(
        &mut hosts,
        Event::Native {
            id,
            epoch,
            seq: 3,
            result: Ok(Box::new(read_no_relays)),
        },
    );
    assert_eq!(
        hosts.wake_relay_keys.get("uid-1"),
        Some(crate::hosts::wake_relay::KeptEntry::NoRelay)
    );
    assert!(matches!(hosts.start_wake(id, 2), WakeStart::NoRelay { .. }));
    // Subnet detection can miss the home LAN, for example on a routed Wi-Fi network.
    hosts.get_mut(id).unwrap().record.mac = Some("02:00:00:00:00:01".into());
    assert!(matches!(hosts.start_wake(id, 3), WakeStart::Lan));
    assert!(hosts.no_relay_hint(id).is_some());
    hosts.remove(id);
    assert_eq!(hosts.wake_relay_keys.get("uid-1"), None);

    let _ = std::fs::remove_dir_all(&dir);
}

/// The network of a device at `address`.
fn subnet(address: [u8; 4]) -> Vec<crate::hosts::wake_relay::Subnet> {
    vec![crate::hosts::wake_relay::Subnet {
        address: u32::from(std::net::Ipv4Addr::from(address)),
        prefix: 24,
    }]
}

/// From another network the signal rarely reaches the PC: the player hears that at once, with what
/// works, instead of after a minute. Retry still sends it, as a routed home network needs.
#[test]
fn a_wake_from_another_network_says_what_works_before_it_sends_anything() {
    let mut rec = paired_record("uid-away");
    rec.mac = Some("02:00:00:00:00:01".into());
    rec.address = "192.168.178.20".into();
    let mut hosts = Hosts::without_discovery(vec![rec], Arc::new(|| {}));
    let id = hosts.list[0].id;
    hosts.list[0].reach = Reach::Offline;
    let hotel = subnet([10, 20, 30, 5]);
    let away = |start: WakeStart| match start {
        WakeStart::Away { body } => Some(body),
        _ => None,
    };

    let body = away(hosts.start_wake_on(id, 1, &hotel)).expect("told first");
    assert!(body.contains("isn’t on the network of"), "{body}");
    assert!(body.contains("Retry"), "{body}");
    assert!(matches!(hosts.start_wake_on(id, 2, &hotel), WakeStart::Lan));

    // With a streaming app that has the relay, the words lead to it.
    hosts.wake_anyway = None;
    hosts.wake_relay_keys.apply(
        "uid-away",
        crate::hosts::wake_relay::WakeRelaySync::Offered(None),
    );
    let body = away(hosts.start_wake_on(id, 3, &hotel)).expect("told first");
    assert!(body.contains("Remote wake relay"), "{body}");

    // A friend's PC, known through an invite: nobody leaves that one on before going out.
    hosts.wake_anyway = None;
    let own_pc = hosts.list[0].record.clone();
    let record = &mut hosts.list[0].record;
    record.address = "203.0.113.5".into();
    record.manual = true;
    (record.local_endpoint, record.manual_endpoint) = (None, None);
    record.internet_play = Some(format!(
        r#"{{"version":1,"enabled":true,"secret":"{}","externalIpv4":"203.0.113.5","ports":{{"http":47989,"https":47984,"rtsp":48010,"video":47998,"audio":48000,"control":47999,"mic":48002}}}}"#,
        "ab".repeat(32)
    ));
    record.sync_slots_from_shared();
    let body = away(hosts.start_wake_on(id, 7, &hotel)).expect("told first");
    assert!(body.contains("Ask someone there"), "{body}");
    hosts.list[0].record = own_pc;

    // Nobody presses Retry on an automatic start.
    hosts.wake_anyway = None;
    hosts.wake_from_anywhere(id);
    assert!(matches!(hosts.start_wake_on(id, 4, &hotel), WakeStart::Lan));

    // At home, without a network, and where the player's router forwards it: sent at once.
    hosts.wake_anyway = None;
    for own in [subnet([192, 168, 178, 37]), Vec::new()] {
        assert!(matches!(hosts.start_wake_on(id, 5, &own), WakeStart::Lan));
    }
    hosts.list[0].record.manual = true;
    hosts.list[0].record.address = "home.example.org".into();
    hosts.list[0].record.other_addresses = vec!["192.168.178.20".into()];
    assert!(matches!(hosts.start_wake_on(id, 6, &hotel), WakeStart::Lan));
}

#[test]
fn wake_on_lan_disabled_globally_or_per_pc_blocks_start_wake_and_wake() {
    let mut rec = paired_record("uid-wol-gate");
    rec.mac = Some("aa:bb:cc:dd:ee:ff".into());
    rec.address = "192.168.178.20".into();
    rec.internet_play = Some(
        r#"{"version":1,"enabled":true,"mappedPorts":true,"externalIpv4":"198.51.100.7","ipv6":["2001:db8::9"],"ports":{"http":47989,"https":47984,"rtsp":48010,"video":47998,"audio":48000,"control":47999,"mic":48002}}"#.into(),
    );

    // Poll addresses respect `internet_enabled`: cached internet_play WAN entries are omitted when off.
    let with_internet = poll_addresses_for(&rec, true);
    assert!(with_internet.contains(&"2001:db8::9".to_owned()));
    assert!(with_internet.contains(&"198.51.100.7".to_owned()));
    let without_internet = poll_addresses_for(&rec, false);
    assert_eq!(without_internet, vec!["192.168.178.20"]);

    let mut hosts = Hosts::without_discovery(vec![rec], Arc::new(|| {}));
    let id = hosts.list[0].id;
    hosts.list[0].reach = Reach::Offline;

    // Default (global true, no per-PC override): start_wake proceeds.
    let home = subnet([192, 168, 178, 37]);
    assert!(matches!(hosts.start_wake_on(id, 1, &home), WakeStart::Lan));

    // Global wake_on_lan = false blocks start_wake, away-wake fallback, and direct wake().
    hosts.set_wake_on_lan(false);
    assert!(matches!(hosts.start_wake(id, 2), WakeStart::Disabled));
    assert!(hosts.start_away_wake_fallback(id, 2).is_none());
    hosts.wake(id, 2);
    let (events, _) = hosts.drain(&egui::Context::default());
    assert!(matches!(
        events.last(),
        Some(Event::Wake { id: ev_id, run: 2, result: Err(msg) })
            if *ev_id == id && msg.contains("Wake-on-LAN")
    ));

    // Per-PC override `wake_on_lan: true` re-enables waking this PC even when global is false.
    let mut enable_pc = crate::config::Overrides::default();
    let s_on = crate::config::Settings {
        wake_on_lan: true,
        ..crate::config::Settings::default()
    };
    enable_pc.capture(&s_on, &["wake_on_lan"]);
    hosts.list[0].record.settings = Some(enable_pc);
    assert!(matches!(hosts.start_wake_on(id, 3, &home), WakeStart::Lan));

    // Per-PC override `wake_on_lan: false` blocks waking this PC even when global is true.
    hosts.set_wake_on_lan(true);
    let mut disable_pc = crate::config::Overrides::default();
    let s_off = crate::config::Settings {
        wake_on_lan: false,
        ..crate::config::Settings::default()
    };
    disable_pc.capture(&s_off, &["wake_on_lan"]);
    hosts.list[0].record.settings = Some(disable_pc);
    assert!(matches!(hosts.start_wake(id, 4), WakeStart::Disabled));
    assert!(hosts.start_away_wake_fallback(id, 4).is_none());
}
