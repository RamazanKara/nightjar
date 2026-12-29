//! Exercise two independent registries with fake providers. Pipes synchronize
//! startup, concurrent writes and exit without sleeps or network traffic.

use super::*;
use std::{
    env,
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
};

const X: &str = "1122334455667788";
const Y: &str = "2233445566778899";
const ROOT: &str = "RUBYLIGHT_TEST_MEMBERSHIPS";
const PEER: &str = "RUBYLIGHT_TEST_MEMBERSHIP_PEER";

fn directory(root: &Path, network: &str) -> PathBuf {
    root.join("networks").join(selector("zerotier", network))
}

fn process(root: &Path) -> Command {
    let mut command = Command::new(env::current_exe().unwrap());
    command
        .args(["--exact", thread::current().name().unwrap(), "--nocapture"])
        .env(ROOT, root);
    command
}

fn isolated(check: impl FnOnce(&Path)) {
    if let Some(root) = env::var_os(ROOT) {
        let root = Path::new(&root);
        let role = env::var(PEER).ok();
        let writer = matches!(role.as_deref(), Some(X | Y));
        FAKE_PROVIDERS
            .set(if writer { pause_writer } else { || {} })
            .unwrap();
        if let Some(role) = role {
            NO_HARD_LINKS.store(role == "no-links", Ordering::Relaxed);
            init(root).unwrap();
            set_enabled(true);
            if writer {
                configure("zerotier", &role, role == X).unwrap();
                fs::write(directory(root, &role).join("node/identity"), &role).unwrap();
            }
            if role == "hold" {
                configure("zerotier", X, true).unwrap();
                fs::write(directory(root, X).join("node/identity"), "original").unwrap();
                set_enabled(false);
                assert_eq!(rows()[0]["detail"], messages::OFF);
            }
            let _guard = (role == "inventory")
                .then(|| lifecycle::lease(&root.join("networks"), "inventory").unwrap());
            println!("peer ready");
            let mut action = String::new();
            io::stdin().read_line(&mut action).unwrap();
            match action.trim() {
                "remove" => remove(&selector("zerotier", X)).unwrap(),
                "interrupt" => {
                    interrupt_removal();
                }
                winner @ (X | Y) => assert_enrolled(root, winner),
                "" => (),
                _ => panic!("unexpected action"),
            }
        } else {
            check(root);
        }
        return;
    }

    let root = env::temp_dir().join(format!(
        "memberships-{:x}",
        u64::from_ne_bytes(crypto::random())
    ));
    fs::create_dir(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let result = process(&root).output().unwrap();
    let ran = root.join("networks").is_dir();
    fs::remove_dir_all(root).unwrap();
    assert!(
        result.status.success() && ran,
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

struct Peer(Child);

impl Drop for Peer {
    fn drop(&mut self) {
        // wait() closes stdin before joining, even when the other role panics.
        let status = self.0.wait().unwrap();
        if !thread::panicking() {
            assert!(status.success());
        }
    }
}

impl Peer {
    fn wait_for(&mut self, event: &str) {
        let stdout = BufReader::new(self.0.stdout.as_mut().unwrap());
        // A peer waits for stdin after each event. Fail on the wrong one
        // instead of waiting for a line it cannot send until we reply.
        let line = stdout
            .lines()
            .map(Result::unwrap)
            .find(|line| line.contains("peer "));
        assert!(
            line.as_deref().is_some_and(|s| s.ends_with(event)),
            "expected {event}, got {line:?}"
        );
    }
}

fn peer(root: &Path, role: &str) -> Peer {
    let child = process(root)
        .env(PEER, role)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut peer = Peer(child);
    peer.wait_for(if matches!(role, X | Y) {
        "peer saving"
    } else {
        "peer ready"
    });
    peer
}

fn rows() -> Vec<Value> {
    serde_json::from_str(&status()).unwrap()
}

// Pause a removal at the same boundary as a worker that is still draining.
fn interrupt_removal() -> Arc<Profile> {
    let p = profiles().pop().unwrap();
    p.config.stop.store(true, Ordering::Release);
    let reg = REGISTRY.get().unwrap();
    assert_eq!(
        reg.remove(&p.id, Duration::ZERO).unwrap_err(),
        messages::PENDING
    );
    assert!(p.removing.load(Ordering::Acquire));
    p
}

fn assert_y_rejected(root: &Path) {
    assert_eq!(
        configure("zerotier", Y, false).unwrap_err(),
        messages::IN_USE
    );
    assert!(!directory(root, Y).exists());
}

fn assert_recovered(root: &Path) {
    assert_eq!(
        rows(),
        [json!({
            "id": selector("zerotier", X), "provider":"zerotier", "network":X,
            "acceptRoutes":true, "state":"approve", "detail":""
        })]
    );
    assert_eq!(
        fs::read(directory(root, X).join("node/identity")).unwrap(),
        b"original"
    );
    assert!(lifecycle::lease(&root.join("networks"), &selector("zerotier", X)).is_err());
}

#[test]
fn busy_membership_is_visible_and_refresh_can_take_ownership() {
    isolated(|root| {
        let owner = peer(root, "hold");
        init(root).unwrap();
        let busy = rows();
        assert_eq!(busy.len(), 1);
        assert_eq!(busy[0]["network"], X);
        assert_eq!(busy[0]["detail"], messages::IN_USE);
        set_enabled(true);
        assert_eq!(rows(), busy);
        assert_eq!(
            remove(&selector("zerotier", X)).unwrap_err(),
            messages::IN_USE
        );
        assert_eq!(destinations(), json!([]));
        drop(owner);
        assert_recovered(root);
    });
}

#[test]
fn busy_zerotier_blocks_another_network_and_reenable_recovers_without_refresh() {
    isolated(|root| {
        let owner = peer(root, "hold");
        init(root).unwrap();
        set_enabled(true);
        assert_y_rejected(root);
        set_enabled(false);
        drop(owner);
        set_enabled(true);
        assert!(lifecycle::lease(&root.join("networks"), &selector("zerotier", X)).is_err());
        assert_recovered(root);
    });
}

#[test]
fn an_already_open_profile_checks_later_saves_before_adding() {
    isolated(|root| {
        init(root).unwrap();
        set_enabled(true);
        // The holder picks up a legacy default selector after we opened the store.
        let legacy = saved(root, "tailscale", DEFAULT_CONTROL);
        fs::create_dir(&legacy).unwrap();
        fs::write(legacy.join("identity"), "legacy").unwrap();
        let owner = peer(root, "hold");
        assert_y_rejected(root);
        assert_eq!(
            configure("tailscale", "", false).unwrap_err(),
            messages::DUPLICATE
        );
        for i in 2..LIMIT {
            configure("tailscale", &format!("https://{i}.invalid"), true).unwrap();
        }
        assert_eq!(
            configure("tailscale", "https://extra.invalid", false).unwrap_err(),
            messages::LIMIT
        );
        assert_eq!(rows().len(), LIMIT);
        drop(owner);
        assert_eq!(
            rows().iter().filter(|v| v["state"] == "approve").count(),
            LIMIT
        );
        assert_eq!(fs::read(legacy.join("identity")).unwrap(), b"legacy");
    });
}

// The first provider check in configure runs after taking the inventory lock
// and before creating the node. Subsequent checks include worker startup.
fn pause_writer() {
    static FIRST: std::sync::Once = std::sync::Once::new();
    FIRST.call_once(|| {
        println!("peer saving");
        let mut action = String::new();
        io::stdin().read_line(&mut action).unwrap();
        assert_eq!(action.trim(), "publish");
    });
}

fn assert_enrolled(root: &Path, winner: &str) {
    let loser = if winner == X { Y } else { X };
    assert_eq!(
        configure("zerotier", winner, winner == X).unwrap_err(),
        messages::DUPLICATE
    );
    let dir = directory(root, winner);
    let expected = json!({"provider":"zerotier","network":winner,"acceptRoutes":winner == X});
    assert_eq!(
        fs::read(dir.join("profile.json")).unwrap(),
        expected.to_string().as_bytes()
    );
    assert_eq!(
        fs::read(dir.join("node/identity")).unwrap(),
        winner.as_bytes()
    );
    assert!(!dir.join("removing.json").exists());
    assert!(!directory(root, loser).exists());
    assert_eq!(
        rows(),
        [
            json!({"id":selector("zerotier", winner), "provider":"zerotier", "network":winner,
            "acceptRoutes":winner == X, "state":"approve", "detail":""})
        ]
    );
}

#[test]
fn competing_adds_to_an_empty_inventory_save_exactly_one_network() {
    isolated(|root| {
        init(root).unwrap();
        set_enabled(true);
        for (winner, loser) in [(X, Y), (Y, X)] {
            let mut writer = peer(root, winner);
            let started = Instant::now();
            assert_eq!(
                configure("zerotier", loser, loser == X).unwrap_err(),
                messages::IN_USE
            );
            assert!(started.elapsed() >= EDIT_WAIT);
            assert!(!directory(root, X).exists() && !directory(root, Y).exists());
            writeln!(writer.0.stdin.as_mut().unwrap(), "publish").unwrap();
            writer.wait_for("peer ready");
            // The inventory is available, but the writer still owns the node.
            assert_eq!(
                configure("zerotier", loser, loser == X).unwrap_err(),
                messages::IN_USE
            );
            let busy = rows();
            assert_eq!(busy.len(), 1);
            assert_eq!(busy[0]["network"], winner);
            assert_eq!(busy[0]["detail"], messages::IN_USE);
            drop(writer);

            // Reopen from disk in a fresh process before this one takes over.
            let mut reader = peer(root, "reopen");
            writeln!(reader.0.stdin.as_mut().unwrap(), "{winner}").unwrap();
            drop(reader);
            assert_enrolled(root, winner);
            remove(&selector("zerotier", winner)).unwrap();
            assert!(rows().is_empty());
        }
    });
}

#[test]
fn owner_removal_does_not_resurrect_a_stale_busy_record() {
    isolated(|root| {
        let mut owner = peer(root, "hold");
        init(root).unwrap();
        set_enabled(true);
        assert_eq!(rows()[0]["detail"], messages::IN_USE);
        writeln!(owner.0.stdin.as_mut().unwrap(), "remove").unwrap();
        drop(owner);
        configure("zerotier", Y, false).unwrap();
        assert_eq!(rows().len(), 1);
        assert_eq!(rows()[0]["network"], Y);
        assert!(!directory(root, X).exists());
    });
}

#[test]
fn confirmed_removal_clears_a_busy_conflict_despite_an_unreadable_neighbor() {
    isolated(|root| {
        let mut owner = peer(root, "hold");
        saved(root, "zerotier", Y);
        saved(root, "tailscale", "");
        let broken =
            saved(root, "tailscale", "https://broken.invalid").with_file_name("profile.json");
        fs::write(&broken, "{").unwrap();
        init(root).unwrap();
        set_enabled(true);
        let before = rows();
        assert!(
            before
                .iter()
                .any(|v| v["network"] == X && v["detail"] == messages::IN_USE)
        );
        assert!(
            before
                .iter()
                .any(|v| v["network"] == Y && v["state"] == "approve")
        );
        writeln!(owner.0.stdin.as_mut().unwrap(), "remove").unwrap();
        drop(owner);
        assert!(!directory(root, X).exists());
        let after = rows();
        assert_eq!(after.len(), 2);
        assert!(after.iter().any(|v| v["network"] == Y));
        assert!(after.iter().all(|v| v["state"] == "approve"));
        assert_eq!(
            configure("tailscale", "https://new.invalid", false).unwrap_err(),
            messages::SAVE
        );
        assert_eq!(fs::read(broken).unwrap(), b"{");
    });
}

fn saved(root: &Path, provider: &str, network: &str) -> PathBuf {
    let dir = root.join("networks").join(selector(provider, network));
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("profile.json"),
        json!({"provider":provider, "network":network}).to_string(),
    )
    .unwrap();
    dir.join("node")
}

#[test]
fn saved_memberships_resume_together() {
    isolated(|root| {
        drop(peer(root, "hold"));
        let node = saved(root, "zerotier", Y);
        fs::create_dir(&node).unwrap();
        fs::write(node.join("identity"), "other").unwrap();
        init(root).unwrap();
        set_enabled(true);
        let members = rows();
        assert_eq!(members.len(), 2);
        assert!(members.iter().all(|v| v["state"] == "approve"));
        assert_eq!(fs::read(node.join("identity")).unwrap(), b"other");
        remove(&selector("zerotier", Y)).unwrap();
        assert_recovered(root);
    });
}

#[test]
fn mixed_memberships_respect_the_total_limit() {
    isolated(|root| {
        for i in 0..7 {
            saved(root, "tailscale", &format!("https://{i}.invalid"));
        }
        saved(root, "zerotier", X);
        saved(root, "zerotier", Y);
        init(root).unwrap();
        set_enabled(true);
        for count in [7, 6] {
            let list = rows();
            assert_eq!(list.len(), count + 2);
            assert_eq!(
                list.iter().filter(|v| v["state"] == "approve").count(),
                LIMIT
            );
            assert_eq!(
                list.iter()
                    .filter(|v| v["detail"] == messages::LIMIT)
                    .count(),
                count + 2 - LIMIT
            );
            if count == 7 {
                remove(&selector("tailscale", "https://0.invalid")).unwrap();
            }
        }
        remove(&selector("zerotier", Y)).unwrap();
        assert!(rows().iter().all(|v| v["state"] == "approve"));
    });
}

#[test]
fn overflow_remains_visible_without_starting_extra_workers() {
    isolated(|root| {
        for i in 0..=LIMIT {
            saved(root, "tailscale", &format!("https://{i}.invalid"));
        }
        init(root).unwrap();
        set_enabled(true);
        let list = rows();
        assert_eq!(list.len(), LIMIT + 1);
        assert_eq!(
            list.iter().filter(|v| v["state"] == "approve").count(),
            LIMIT
        );
        assert!(list.iter().any(|v| v["detail"] == messages::LIMIT));
        let active = list.iter().find(|v| v["state"] == "approve").unwrap();
        remove(active["id"].as_str().unwrap()).unwrap();
        assert_eq!(rows().len(), LIMIT);
        assert!(rows().iter().all(|v| v["state"] == "approve"));
    });
}

#[test]
fn second_join_keeps_the_first_online_and_route_changes_are_per_network() {
    isolated(|root| {
        drop(peer(root, "hold"));
        init(root).unwrap();
        set_enabled(true);
        let p = profiles().pop().unwrap();
        *p.status.lock().unwrap() = Status::Online("192.0.2.1:47998".parse().unwrap());
        configure("zerotier", Y, false).unwrap();
        assert_eq!(rows().len(), 2);
        assert!(matches!(p.display_status(), Status::Online(_)));
        assert_eq!(rows()[0]["acceptRoutes"], true);
        assert_eq!(rows()[1]["acceptRoutes"], false);
        set_routes(&selector("zerotier", Y), true).unwrap();
        assert_eq!(rows()[1]["acceptRoutes"], true);
        assert!(
            read_record(
                &directory(root, Y).join("profile.json"),
                &selector("zerotier", Y)
            )
            .unwrap()
            .unwrap()
            .routes
        );
        assert_eq!(
            configure("zerotier", Y, false).unwrap_err(),
            messages::DUPLICATE
        );
        configure("tailscale", "", false).unwrap();
        for n in 1..=5 {
            configure("zerotier", &format!("{n:016x}"), false).unwrap();
        }
        assert_eq!(rows().len(), LIMIT);
        assert_eq!(
            configure("zerotier", "1234123412341234", false).unwrap_err(),
            messages::LIMIT
        );
        remove(&selector("zerotier", Y)).unwrap();
        assert!(Arc::ptr_eq(&p, &profiles()[0]));
        assert!(matches!(p.display_status(), Status::Online(_)));
    });
}

#[test]
fn failure_to_open_the_saved_node_cannot_bypass_the_limit() {
    isolated(|root| {
        let node = saved(root, "zerotier", X);
        fs::write(&node, "occupied").unwrap();
        init(root).unwrap();
        set_enabled(true);
        assert_y_rejected(root);
        assert_eq!(rows()[0]["detail"], messages::DIRECTORY);
        assert_eq!(fs::read(node).unwrap(), b"occupied");
    });
}

#[test]
fn malformed_metadata_is_not_replaced_by_another_save() {
    isolated(|root| {
        let dir = directory(root, X);
        fs::create_dir_all(dir.join("node")).unwrap();
        fs::write(dir.join("profile.json"), "unreadable").unwrap();
        fs::write(dir.join("node/identity"), "original").unwrap();
        init(root).unwrap();
        set_enabled(true);
        assert!(configure("zerotier", X, false).is_err());
        assert!(configure("zerotier", Y, false).is_err());
        assert!(!directory(root, Y).exists());
        assert_eq!(fs::read(dir.join("profile.json")).unwrap(), b"unreadable");
        assert_eq!(fs::read(dir.join("node/identity")).unwrap(), b"original");
    });
}

#[test]
fn unreadable_metadata_blocks_additions_without_hiding_healthy_nodes() {
    isolated(|root| {
        let bad = directory(root, X).join("profile.json");
        fs::create_dir_all(&bad).unwrap();
        let healthy = saved(root, "tailscale", "");
        fs::create_dir(&healthy).unwrap();
        fs::write(healthy.join("identity"), "original").unwrap();
        init(root).unwrap();
        set_enabled(true);
        assert_eq!(rows().len(), 1);
        assert_eq!(rows()[0]["state"], "approve");
        assert!(configure("zerotier", Y, false).is_err());
        assert!(configure("tailscale", "https://extra.invalid", false).is_err());
        assert!(!directory(root, Y).exists());
        assert!(bad.is_dir());
        fs::remove_dir(&bad).unwrap();
        saved(root, "zerotier", X);
        configure("tailscale", "https://extra.invalid", false).unwrap();
        assert_eq!(rows().len(), 3);
        assert_eq!(fs::read(healthy.join("identity")).unwrap(), b"original");
    });
}

#[test]
fn unreadable_metadata_keeps_a_known_busy_row_until_repair() {
    isolated(|root| {
        let owner = peer(root, "hold");
        init(root).unwrap();
        set_enabled(true);
        assert_eq!(rows()[0]["detail"], messages::IN_USE);
        drop(owner);
        let record = directory(root, X).join("profile.json");
        let original = fs::read(&record).unwrap();
        fs::write(&record, "{").unwrap();
        assert_eq!(rows()[0]["network"], X);
        assert!(configure("zerotier", Y, false).is_err());
        fs::write(&record, original).unwrap();
        assert_recovered(root);
    });
}

#[test]
fn conflicting_metadata_cannot_be_overwritten_by_remove() {
    isolated(|root| {
        drop(peer(root, "hold"));
        let dir = directory(root, X);
        let marker = dir.join("removing.json");
        fs::copy(dir.join("profile.json"), &marker).unwrap();
        init(root).unwrap();
        set_enabled(true);
        assert_eq!(rows()[0]["detail"], messages::REMOVING);
        assert!(remove(&selector("zerotier", X)).is_err());
        fs::remove_file(&marker).unwrap();
        assert_recovered(root);
        // A marker can also appear after we have acquired the lease.
        fs::write(&marker, "unknown").unwrap();
        assert!(remove(&selector("zerotier", X)).is_err());
        assert_eq!(fs::read(marker).unwrap(), b"unknown");
        assert_eq!(fs::read(dir.join("node/identity")).unwrap(), b"original");
        assert!(dir.join("profile.json").is_file());
    });
}

#[test]
fn interrupted_or_failed_first_save_can_retry_without_overwriting() {
    isolated(|root| {
        let dir = directory(root, X);
        let record = dir.join("profile.json");
        const INTERRUPT: &str = "RUBYLIGHT_TEST_INTERRUPT_SAVE";
        if env::var_os(INTERRUPT).is_some() {
            publish_new(&dir, &record, |file| {
                file.write_all(b"{")?;
                std::process::exit(86);
            })
            .unwrap();
        }
        fs::create_dir_all(dir.join("node")).unwrap();
        let outcome = process(root).env(INTERRUPT, "1").output().unwrap();
        assert_eq!(outcome.status.code(), Some(86));
        assert!(
            !record.exists(),
            "an interrupted write published partial metadata"
        );
        let failed = publish_new(&dir, &record, |file| {
            file.write_all(b"{")?;
            Err(io::Error::other("write failed"))
        });
        assert!(failed.is_err() && !record.exists());

        init(root).unwrap();
        set_enabled(true);
        configure("zerotier", X, true).unwrap();
        let original = fs::read(&record).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&original).unwrap()["network"],
            X
        );
        for unavailable in [false, true] {
            NO_HARD_LINKS.store(unavailable, Ordering::Relaxed);
            assert!(publish_new(&dir, &record, |file| file.write_all(b"replacement")).is_err());
            assert_eq!(fs::read(&record).unwrap(), original);
        }
    });
}

// Hold the guard until the call returns. The timeout releases it even on a
// blocking implementation, so the failing test can exit cleanly.
fn while_held<T>(guard: T, action: impl FnOnce() + Send) {
    let (done, wait) = std::sync::mpsc::channel();
    thread::scope(|scope| {
        let worker = scope.spawn(move || {
            action();
            let _ = done.send(());
        });
        let finished = wait.recv_timeout(Duration::from_secs(2));
        drop(guard);
        worker.join().unwrap();
        finished.expect("blocked on another editor");
    });
}

#[test]
fn suspended_writer_cannot_block_refresh_or_state_changes() {
    isolated(|root| {
        init(root).unwrap();
        set_enabled(true);
        configure("tailscale", "", false).unwrap();
        while_held(peer(root, "inventory"), || {
            set_enabled(true);
            assert_eq!(rows()[0]["state"], "approve");
            set_enabled(false);
            assert_eq!(rows()[0]["detail"], messages::OFF);
            set_enabled(true);
            assert_eq!(rows()[0]["state"], "approve");
        });
        let reg = REGISTRY.get().unwrap();
        while_held(reg.edits.lock().unwrap(), || set_enabled(true));
    });
}

#[test]
fn suspended_writer_defers_startup_until_the_next_unchanged_refresh() {
    isolated(|root| {
        saved(root, "zerotier", X);
        while_held(peer(root, "inventory"), || {
            init(root).unwrap();
            set_enabled(true);
        });
        set_enabled(true);
        assert!(lifecycle::lease(&root.join("networks"), &selector("zerotier", X)).is_err());
        assert_eq!(rows()[0]["state"], "approve");
    });
}

#[test]
fn suspended_writer_cannot_trap_an_edit_or_change_an_identity() {
    isolated(|root| {
        init(root).unwrap();
        set_enabled(true);
        configure("tailscale", "", false).unwrap();
        let id = selector("tailscale", "");
        while_held(peer(root, "inventory"), || {
            assert_eq!(
                configure("zerotier", Y, false).unwrap_err(),
                messages::IN_USE
            );
            assert_eq!(remove(&id).unwrap_err(), messages::IN_USE);
        });
        assert!(!directory(root, Y).exists());
        assert_eq!(rows()[0]["id"], id);
        configure("zerotier", Y, false).unwrap();
        remove(&id).unwrap();
    });
}

#[test]
fn cleanup_retries_after_both_worker_shutdown_and_inventory_release() {
    isolated(|root| {
        let node = saved(root, "zerotier", X);
        init(root).unwrap();
        let reg = REGISTRY.get().unwrap();
        let p = interrupt_removal();
        let dir = directory(root, X);
        assert!(dir.join("removing.json").is_file());
        assert_eq!(rows()[0]["detail"], messages::STOPPING);
        assert!(node.is_dir());
        while_held(peer(root, "inventory"), || {
            let _edit = reg.edits.lock().unwrap();
            reg.finish(&p);
            assert!(matches!(
                p.display_status(),
                Status::Error(messages::PENDING)
            ));
            assert!(node.is_dir());
        });
        assert!(rows().is_empty());
        assert!(!dir.exists());
    });
}

#[test]
fn interrupted_removal_finishes_on_retry_or_refresh_once_the_identity_is_gone() {
    isolated(|root| {
        for network in [X, Y] {
            let node = saved(root, "zerotier", network);
            let dir = directory(root, network);
            fs::rename(dir.join("profile.json"), dir.join("removing.json")).unwrap();
            // Hold cleanup at the node step, including on privileged test runs.
            fs::write(node, "busy").unwrap();
        }
        saved(root, "tailscale", "");
        init(root).unwrap();
        set_enabled(true);
        assert_eq!(rows().len(), 3);
        for network in [X, Y] {
            let dir = directory(root, network);
            assert!(
                lifecycle::lease(&root.join("networks"), &selector("zerotier", network)).is_err()
            );
            // Simulate recursive removal stopping after it unlinked the marker.
            fs::remove_file(dir.join("node")).unwrap();
            fs::remove_file(dir.join("removing.json")).unwrap();
        }
        let leftover = directory(root, Y).join("unrelated");
        fs::write(&leftover, "keep").unwrap();
        remove(&selector("zerotier", X)).unwrap();
        assert!(!directory(root, X).exists());
        let remaining = rows();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0]["provider"], "tailscale");
        assert_eq!(remaining[0]["state"], "approve");
        assert_eq!(fs::read(leftover).unwrap(), b"keep");
        for network in [X, Y] {
            assert!(
                lifecycle::lease(&root.join("networks"), &selector("zerotier", network)).is_ok()
            );
        }
    });
}

#[test]
fn interrupted_removal_preserves_an_unverified_node_or_reappearing_record() {
    isolated(|root| {
        let node = saved(root, "zerotier", X);
        let dir = directory(root, X);
        let marker = dir.join("removing.json");
        fs::rename(dir.join("profile.json"), &marker).unwrap();
        fs::write(&node, "original").unwrap();
        init(root).unwrap();
        fs::remove_file(marker).unwrap();
        assert_eq!(rows()[0]["detail"], messages::FORGET);
        assert_eq!(fs::read(&node).unwrap(), b"original");
        assert!(lifecycle::lease(&root.join("networks"), &selector("zerotier", X)).is_err());
        fs::remove_file(node).unwrap();
        saved(root, "zerotier", X);
        let record = dir.join("profile.json");
        let original = fs::read(&record).unwrap();
        assert_eq!(rows()[0]["detail"], messages::FORGET);
        assert_eq!(fs::read(record).unwrap(), original);
        assert!(lifecycle::lease(&root.join("networks"), &selector("zerotier", X)).is_err());
    });
}

#[test]
fn removal_preserves_siblings_and_rejoins_with_fresh_provider_state() {
    isolated(|root| {
        init(root).unwrap();
        set_enabled(true);
        for (provider, network, identity) in [
            ("tailscale", "", "tailscaled.state"),
            ("zerotier", X, "identity.secret"),
        ] {
            configure(provider, network, false).unwrap();
            let id = selector(provider, network);
            let dir = root.join("networks").join(&id);
            let node = dir.join("node");
            fs::write(node.join(identity), "old").unwrap();
            fs::create_dir(node.join("cache")).unwrap();
            fs::write(node.join("cache/entry"), "provider data").unwrap();
            fs::write(dir.join("notes"), "keep").unwrap();
            fs::write(dir.join("planet"), "custom roots").unwrap();
            remove(&id).unwrap();
            assert!(!node.exists());
            assert!(!dir.join("profile.json").exists());
            assert!(!dir.join("removing.json").exists());
            assert_eq!(fs::read(dir.join("notes")).unwrap(), b"keep");
            assert_eq!(fs::read(dir.join("planet")).unwrap(), b"custom roots");
            configure(provider, network, false).unwrap();
            assert!(!node.join(identity).exists());
            let p = profiles().into_iter().find(|p| p.id == id).unwrap();
            assert_eq!(
                p.config.planet,
                (provider == "zerotier").then(|| dir.join("planet"))
            );
        }
    });
}

#[test]
fn removal_after_a_blocked_node_preserves_files_beside_the_marker() {
    isolated(|root| {
        let node = saved(root, "zerotier", X);
        let dir = directory(root, X);
        fs::rename(dir.join("profile.json"), dir.join("removing.json")).unwrap();
        fs::write(&node, "busy").unwrap();
        init(root).unwrap();
        assert_eq!(rows()[0]["detail"], messages::FORGET);
        fs::remove_file(node).unwrap();
        fs::write(dir.join("planet"), "custom roots").unwrap();
        fs::create_dir(dir.join("unrelated")).unwrap();
        fs::write(dir.join("unrelated/notes"), "keep").unwrap();
        assert!(rows().is_empty());
        assert!(!dir.join("removing.json").exists());
        assert_eq!(fs::read(dir.join("planet")).unwrap(), b"custom roots");
        assert_eq!(fs::read(dir.join("unrelated/notes")).unwrap(), b"keep");
    });
}

#[test]
fn removal_under_a_legacy_marker_cannot_claim_restored_state() {
    isolated(|root| {
        let node = saved(root, "zerotier", X);
        let dir = directory(root, X);
        fs::rename(dir.join("profile.json"), dir.join("removing.json")).unwrap();
        fs::write(&node, "busy").unwrap();
        init(root).unwrap();
        fs::remove_file(&node).unwrap();
        fs::create_dir(&node).unwrap();
        fs::write(node.join("identity.secret"), "restored").unwrap();
        assert_eq!(rows()[0]["detail"], messages::FORGET);
        assert_eq!(fs::read(node.join("identity.secret")).unwrap(), b"restored");
        fs::rename(node, root.join("safe")).unwrap();
        assert!(rows().is_empty());
    });
}

#[test]
fn removal_cannot_claim_a_node_replaced_before_the_request() {
    isolated(|root| {
        init(root).unwrap();
        set_enabled(true);
        configure("tailscale", "", false).unwrap();
        let p = profiles().pop().unwrap();
        let node = &p.config.state;
        fs::rename(node, root.join("old")).unwrap();
        fs::create_dir(node).unwrap();
        fs::write(node.join("tailscaled.state"), "restored").unwrap();
        let reg = REGISTRY.get().unwrap();
        assert!(reg.remove(&p.id, Duration::ZERO).is_err());
        assert_eq!(
            fs::read(node.join("tailscaled.state")).unwrap(),
            b"restored"
        );
    });
}

#[test]
fn removal_does_not_consume_a_replacement_while_the_worker_drains() {
    isolated(|root| {
        drop(peer(root, "hold"));
        init(root).unwrap();
        let p = interrupt_removal();
        let node = &p.config.state;
        fs::rename(node, root.join("old")).unwrap();
        fs::create_dir(node).unwrap();
        fs::write(node.join("identity"), "restored").unwrap();
        let reg = REGISTRY.get().unwrap();
        {
            let _edit = reg.edits.lock().unwrap();
            reg.finish(&p);
        }
        assert_eq!(fs::read(node.join("identity")).unwrap(), b"restored");
        assert_eq!(rows()[0]["detail"], messages::FORGET);
        assert_eq!(
            reg.remove(&p.id, Duration::ZERO).unwrap_err(),
            messages::FORGET
        );
        assert_eq!(fs::read(node.join("identity")).unwrap(), b"restored");
        assert!(lifecycle::lease(&reg.root, &p.id).is_err());
        fs::rename(node, root.join("safe")).unwrap();
        assert!(rows().is_empty());
        assert_eq!(fs::read(root.join("safe/identity")).unwrap(), b"restored");
    });
}

fn leave_removal_pending(root: &Path) {
    let mut owner = peer(root, "hold");
    writeln!(owner.0.stdin.as_mut().unwrap(), "interrupt").unwrap();
    drop(owner);
    assert!(directory(root, X).join("removing.json").is_file());
}

#[test]
fn generation_survives_replacement_of_the_entire_ownership_pair() {
    isolated(|root| {
        leave_removal_pending(root);
        let dir = directory(root, X);
        let previous = root.join("original");
        fs::rename(dir.join("node"), &previous).unwrap();
        let owner = dir.join(".rubylight-node");
        if owner.exists() {
            fs::rename(&owner, root.join("original-owner")).unwrap();
        }
        // A second enrollment of the same network has a valid pair of its own.
        let backup = root.join("backup");
        drop(peer(&backup, "hold"));
        let replacement = directory(&backup, X);
        fs::rename(replacement.join("node"), dir.join("node")).unwrap();
        if replacement.join(".rubylight-node").exists() {
            fs::rename(replacement.join(".rubylight-node"), &owner).unwrap();
        } else {
            fs::hard_link(dir.join("node/.rubylight-node"), &owner).unwrap();
        }
        fs::write(dir.join("node/identity"), "replacement").unwrap();
        init(root).unwrap();
        set_enabled(true);
        assert_eq!(fs::read(dir.join("node/identity")).unwrap(), b"replacement");
        assert_eq!(rows()[0]["detail"], messages::FORGET);
        assert_eq!(
            remove(&selector("zerotier", X)).unwrap_err(),
            messages::FORGET
        );
        assert_y_rejected(root);

        for name in ["node", ".rubylight-node"] {
            fs::rename(dir.join(name), replacement.join(name)).unwrap();
        }
        fs::rename(previous, dir.join("node")).unwrap();
        if root.join("original-owner").exists() {
            fs::rename(root.join("original-owner"), owner).unwrap();
        }
        assert!(rows().is_empty());
        assert!(!dir.exists());
        assert_eq!(
            fs::read(replacement.join("node/identity")).unwrap(),
            b"replacement"
        );
    });
}

#[test]
fn generation_preserves_a_file_by_file_restore_inside_the_original_directory() {
    isolated(|root| {
        leave_removal_pending(root);
        let node = directory(root, X).join("node");
        let proof = node.join(".rubylight-node");
        let original = root.join("original-proof");
        fs::rename(&proof, &original).unwrap();
        fs::copy(&original, &proof).unwrap();
        fs::write(node.join("identity"), "restored").unwrap();
        init(root).unwrap();
        assert_eq!(fs::read(node.join("identity")).unwrap(), b"restored");
        assert_eq!(rows()[0]["detail"], messages::FORGET);
        fs::rename(node, root.join("safe")).unwrap();
        assert!(rows().is_empty());
    });
}

#[test]
fn generation_interrupted_before_the_marker_rename_keeps_the_profile_active() {
    isolated(|root| {
        leave_removal_pending(root);
        let dir = directory(root, X);
        fs::rename(dir.join("removing.json"), dir.join("profile.json")).unwrap();
        init(root).unwrap();
        set_enabled(true);
        assert_recovered(root);
        remove(&selector("zerotier", X)).unwrap();
        assert!(rows().is_empty());
        assert!(!dir.exists());
    });
}

#[test]
fn generation_is_fresh_when_enrollment_reuses_an_empty_node() {
    isolated(|root| {
        leave_removal_pending(root);
        let dir = directory(root, X);
        let marker = dir.join("removing.json");
        fs::rename(&marker, root.join("old-marker")).unwrap();
        fs::remove_file(dir.join("node/identity")).unwrap();
        // The previous removal stopped after deleting the payload. Keep both
        // directories and the token, then restore only its stale request.
        drop(peer(root, "hold"));
        fs::rename(dir.join("profile.json"), root.join("new-profile")).unwrap();
        fs::rename(root.join("old-marker"), marker).unwrap();
        init(root).unwrap();
        assert_eq!(fs::read(dir.join("node/identity")).unwrap(), b"original");
        assert_eq!(rows()[0]["detail"], messages::FORGET);
    });
}

#[test]
fn generation_copied_active_profile_can_open_and_be_explicitly_removed() {
    isolated(|root| {
        let node = saved(root, "zerotier", X);
        let dir = directory(root, X);
        fs::create_dir(&node).unwrap();
        // A file-by-file restore of the old hard-linked pair.
        let token = "rubylight-node-v1-0123456789abcdef0123456789abcdef";
        fs::write(dir.join(".rubylight-node"), token).unwrap();
        fs::write(node.join(".rubylight-node"), token).unwrap();
        fs::write(node.join("identity"), "backup").unwrap();
        init(root).unwrap();
        set_enabled(true);
        assert_eq!(rows()[0]["state"], "approve");
        assert_eq!(fs::read(node.join("identity")).unwrap(), b"backup");
        remove(&selector("zerotier", X)).unwrap();
        assert!(rows().is_empty());
        assert!(!node.exists());
        configure("zerotier", X, true).unwrap();
        assert!(!node.join("identity").exists());
    });
}

#[test]
fn generation_unavailable_proof_keeps_the_lease_and_active_identity() {
    isolated(|root| {
        let node = saved(root, "zerotier", X);
        let dir = directory(root, X);
        fs::create_dir_all(node.join(".rubylight-node")).unwrap();
        fs::write(node.join("identity"), "legacy").unwrap();
        init(root).unwrap();
        set_enabled(true);
        let id = selector("zerotier", X);
        assert_eq!(rows()[0]["state"], "approve");
        assert!(lifecycle::lease(&root.join("networks"), &id).is_err());
        assert_eq!(remove(&id).unwrap_err(), messages::REMOVE);
        assert!(dir.join("profile.json").is_file());
        assert!(!dir.join("removing.json").exists());
        assert_eq!(fs::read(node.join("identity")).unwrap(), b"legacy");
        assert_eq!(rows()[0]["state"], "approve");
    });
}

#[test]
fn generation_removal_resumes_after_restart_without_hard_links() {
    isolated(|root| {
        let node = saved(root, "zerotier", X);
        fs::create_dir(&node).unwrap();
        fs::write(node.join("identity"), "old").unwrap();
        let mut owner = peer(root, "no-links");
        writeln!(owner.0.stdin.as_mut().unwrap(), "interrupt").unwrap();
        drop(owner);
        let dir = directory(root, X);
        assert!(dir.join("removing.json").is_file());
        assert_eq!(fs::read(node.join("identity")).unwrap(), b"old");
        NO_HARD_LINKS.store(true, Ordering::Relaxed);
        init(root).unwrap();
        assert!(rows().is_empty());
        assert!(!dir.exists());
        set_enabled(true);
        configure("zerotier", X, true).unwrap();
        assert!(!node.join("identity").exists());
        assert_eq!(rows()[0]["state"], "approve");
    });
}

#[test]
fn generation_legacy_access_and_removal_do_not_require_hard_links() {
    isolated(|root| {
        NO_HARD_LINKS.store(true, Ordering::Relaxed);
        let node = saved(root, "tailscale", DEFAULT_CONTROL);
        fs::create_dir(&node).unwrap();
        fs::write(node.join("tailscaled.state"), "original").unwrap();
        let id = selector("tailscale", DEFAULT_CONTROL);
        init(root).unwrap();
        assert_eq!(rows()[0]["detail"], messages::OFF);
        set_enabled(true);
        assert_eq!(rows()[0]["state"], "approve");
        assert!(lifecycle::lease(&root.join("networks"), &id).is_err());
        assert_eq!(
            fs::read(node.join("tailscaled.state")).unwrap(),
            b"original"
        );
        remove(&id).unwrap();
        assert!(rows().is_empty());
        assert!(!node.exists());
        configure("tailscale", DEFAULT_CONTROL, true).unwrap();
        assert_eq!(rows()[0]["state"], "approve");
        remove(&selector("tailscale", "")).unwrap();
        assert!(rows().is_empty());
    });
}

#[test]
fn removal_after_restart_preserves_a_replacement_under_a_surviving_marker() {
    isolated(|root| {
        leave_removal_pending(root);
        let dir = directory(root, X);
        let node = dir.join("node");
        fs::rename(&node, root.join("old")).unwrap();
        fs::create_dir(&node).unwrap();
        fs::write(node.join("identity.secret"), "restored").unwrap();
        init(root).unwrap();
        set_enabled(true);
        assert_eq!(fs::read(node.join("identity.secret")).unwrap(), b"restored");
        assert_eq!(rows()[0]["detail"], messages::FORGET);
        assert!(dir.join("removing.json").is_file());
        assert_y_rejected(root);
        fs::rename(node, root.join("safe")).unwrap();
        assert!(rows().is_empty());
    });
}

#[test]
fn removal_after_restart_finishes_the_original_request() {
    isolated(|root| {
        leave_removal_pending(root);
        init(root).unwrap();
        assert!(rows().is_empty());
        assert!(!directory(root, X).exists());
    });
}

#[test]
fn removal_with_only_a_stale_binding_allows_a_fresh_enrollment() {
    isolated(|root| {
        leave_removal_pending(root);
        let dir = directory(root, X);
        fs::remove_dir_all(dir.join("node")).unwrap();
        fs::remove_file(dir.join("removing.json")).unwrap();
        fs::write(dir.join("planet"), "keep").unwrap();
        init(root).unwrap();
        set_enabled(true);
        configure("zerotier", X, false).unwrap();
        assert!(!dir.join("node/identity").exists());
        remove(&selector("zerotier", X)).unwrap();
        assert_eq!(fs::read(dir.join("planet")).unwrap(), b"keep");
    });
}

#[test]
fn removal_rejects_a_copied_node_even_if_its_files_are_restored_together() {
    isolated(|root| {
        leave_removal_pending(root);
        let node = directory(root, X).join("node");
        let old = root.join("old");
        fs::rename(&node, &old).unwrap();
        fs::create_dir(&node).unwrap();
        for entry in fs::read_dir(old).unwrap() {
            let entry = entry.unwrap();
            fs::copy(entry.path(), node.join(entry.file_name())).unwrap();
        }
        fs::write(node.join("identity"), "restored").unwrap();
        init(root).unwrap();
        assert_eq!(fs::read(node.join("identity")).unwrap(), b"restored");
        assert_eq!(rows()[0]["detail"], messages::FORGET);
    });
}

#[test]
fn removal_cannot_adopt_an_untracked_identity_through_a_new_enrollment() {
    isolated(|root| {
        let dir = directory(root, X);
        fs::create_dir_all(dir.join("node")).unwrap();
        fs::write(dir.join("node/identity.secret"), "restored").unwrap();
        init(root).unwrap();
        set_enabled(true);
        assert!(configure("zerotier", X, false).is_err());
        assert!(!dir.join("profile.json").exists());
        assert_eq!(
            fs::read(dir.join("node/identity.secret")).unwrap(),
            b"restored"
        );
    });
}

#[cfg(unix)]
#[test]
fn removal_rejects_a_membership_directory_replaced_by_a_link() {
    isolated(|root| {
        drop(peer(root, "hold"));
        init(root).unwrap();
        let dir = directory(root, X);
        let moved = root.join("moved");
        fs::rename(&dir, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, &dir).unwrap();
        assert!(
            REGISTRY
                .get()
                .unwrap()
                .remove(&selector("zerotier", X), Duration::ZERO)
                .is_err()
        );
        assert_eq!(fs::read(moved.join("node/identity")).unwrap(), b"original");
        assert!(moved.join("profile.json").is_file());
    });
}

#[test]
fn joined_networks_that_are_not_ready_yet_are_reported_pending() {
    isolated(|root| {
        saved(root, "tailscale", "");
        init(root).unwrap();
        set_enabled(true);
        assert!(destinations_pending());
        assert_eq!(destinations(), json!([]));
        let profile = profiles().pop().unwrap();
        assert_eq!(joined_network_ids(), json!([profile.id]));
        *profile.status.lock().unwrap() = Status::Online("192.0.2.1:47998".parse().unwrap());
        assert!(!destinations_pending());
        assert_eq!(destinations().as_array().unwrap().len(), 1);
        assert_eq!(joined_network_ids(), json!([profile.id]));
        *profile.status.lock().unwrap() = Status::Error(messages::COMPONENT);
        assert!(!destinations_pending());
        assert_eq!(joined_network_ids(), json!([profile.id]));
        *profile.status.lock().unwrap() = Status::Login {
            url: "https://example.invalid/login".into(),
            again: false,
        };
        assert!(destinations_pending());
        assert_eq!(joined_network_ids(), json!([profile.id]));
    });
}

#[test]
fn online_epoch_only_advances_when_a_membership_comes_online() {
    isolated(|root| {
        saved(root, "tailscale", "");
        init(root).unwrap();
        let profile = profiles().pop().unwrap();
        let before = online_epoch();
        profile.report(Status::Connecting);
        assert_eq!(online_epoch(), before);
        profile.report(Status::Online("192.0.2.1:47998".parse().unwrap()));
        assert_eq!(online_epoch(), before + 1);
        profile.report(Status::Online("192.0.2.1:47998".parse().unwrap()));
        assert_eq!(online_epoch(), before + 1);
    });
}

#[test]
fn an_expired_key_shows_sign_in_again_and_requests_a_fresh_link() {
    isolated(|root| {
        saved(root, "tailscale", "");
        init(root).unwrap();
        set_enabled(true);
        let profile = profiles().pop().unwrap();
        let old = "https://example.invalid/old";
        let fresh = "https://example.invalid/fresh";
        *profile.status.lock().unwrap() = Status::Login {
            url: old.into(),
            again: true,
        };
        let rows: Vec<Value> = serde_json::from_str(&status()).unwrap();
        assert_eq!(rows[0]["state"], "login");
        assert_eq!(rows[0]["detail"], old);
        assert_eq!(rows[0]["again"], true);
        let waiting = profile.clone();
        let waiter = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                if waiting.config.refresh_login.swap(false, Ordering::AcqRel) {
                    *waiting.status.lock().unwrap() = Status::Login {
                        url: "https://example.invalid/fresh".into(),
                        again: true,
                    };
                    waiting.config.login_seq.fetch_add(1, Ordering::AcqRel);
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("fresh login was not requested");
        });
        assert_eq!(login_again(&profile.id).unwrap(), fresh);
        waiter.join().unwrap();
        let rows: Vec<Value> = serde_json::from_str(&status()).unwrap();
        assert_eq!(rows[0]["state"], "login");
        assert_eq!(rows[0]["detail"], fresh);
        assert_eq!(rows[0]["again"], true);
    });
}
