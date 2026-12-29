//! The platform backup (`config::set_backup`, tvOS) keeps copies of the files that matter and
//! puts them back when the config directory was emptied. Its own test binary: the backup is
//! process-wide, and other tests' stores must not see it.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use nightjar_core::hosts::{HostStore, IdentityFile, IdentityStore};
use nightjar_core::pin_lock::{Clock, Mode, Outcome, PinStore, RingPinCrypto};
use nightjar_desktop_config::config::{self, Backup, HostRecord, Settings, Store};
use nightjar_policy::console::{OpenGame, OpenPlayState};

static LOCKED: AtomicBool = AtomicBool::new(false);
static LOCKED_PIN: AtomicBool = AtomicBool::new(false);
static DENY_REMOVE: AtomicBool = AtomicBool::new(false);
static KEPT: Mutex<BTreeMap<String, Vec<u8>>> = Mutex::new(BTreeMap::new());

struct FixedClock;
impl Clock for FixedClock {
    fn elapsed(&self) -> i64 {
        1_000
    }
    fn boot(&self) -> i64 {
        42
    }
    fn is_this_boot(&self, stored: i64) -> bool {
        stored == 42
    }
}

fn save(name: &str, bytes: &[u8]) -> bool {
    KEPT.lock().unwrap().insert(name.to_owned(), bytes.to_vec());
    true
}

fn load(name: &str) -> std::io::Result<Option<Vec<u8>>> {
    if LOCKED.load(Ordering::Relaxed) && name == "identity.json" {
        return Err(std::io::Error::other("Keychain unavailable"));
    }
    if LOCKED_PIN.load(Ordering::Relaxed) && name == nightjar_core::pin_lock::FILE {
        return Err(std::io::Error::other("Keychain unavailable for PIN"));
    }
    Ok(KEPT.lock().unwrap().get(name).cloned())
}

fn remove(name: &str) -> bool {
    if DENY_REMOVE.load(Ordering::Relaxed) {
        return false;
    }
    KEPT.lock().unwrap().remove(name);
    true
}

#[test]
fn an_emptied_config_directory_gets_its_kept_files_back() {
    config::set_backup(Backup { save, load, remove });
    nightjar_core::hosts::io::set_backup_on_save(config::back_up_copy);
    nightjar_core::hosts::io::set_backup_on_remove(config::remove_backed_up_copy);
    let dir = std::env::temp_dir().join(format!("nightjar-config-backup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let store = Store::at(dir.clone()).unwrap();
    let mut settings = Settings {
        width: 1280,
        ..Settings::default()
    };
    store.save_settings(&settings).unwrap();
    // Production writes these through nightjar-core, not desktop-config.
    let identity = IdentityFile {
        unique_id: "example".into(),
        certificate_pem: "certificate".into(),
        private_key_pem: "test key".into(),
    };
    IdentityStore::open(&dir).save_identity(&identity).unwrap();
    let hosts = HostStore::open(&dir);
    hosts.save_records::<HostRecord>(&[]).unwrap();
    let record = HostRecord {
        unique_id: "pc".into(),
        name: "Living room".into(),
        address: "127.0.0.1".into(),
        http_port: 47989,
        ..HostRecord::default()
    };
    hosts.save_records(std::slice::from_ref(&record)).unwrap();
    store.save_recents(&[]).unwrap();
    // "A chosen game" of Startup screen is nothing without the game.
    let start = OpenPlayState {
        game: Some(OpenGame {
            host: "pc".into(),
            install_id: "steam:7".into(),
            app_id: 7,
            title: "Racing Game".into(),
        }),
        ..Default::default()
    };
    store.save_open_play(&start).unwrap();
    let kept: Vec<String> = KEPT.lock().unwrap().keys().cloned().collect();
    assert_eq!(
        kept,
        [
            "hosts.json",
            "identity.json",
            "open_play.json",
            "settings.json"
        ],
        "recents are not worth a copy"
    );

    // tvOS emptied Library/Caches while the app wasn't running.
    std::fs::remove_dir_all(&dir).unwrap();
    // A transient Keychain failure must not look like the app's first launch.
    LOCKED.store(true, Ordering::Relaxed);
    assert!(Store::at(dir.clone()).is_err());
    assert!(!dir.join("identity.json").exists());
    LOCKED.store(false, Ordering::Relaxed);
    let store = Store::at(dir.clone()).unwrap();
    assert_eq!(store.settings().width, 1280);
    assert_eq!(store.open_play().game, start.game);
    assert_eq!(
        IdentityStore::open(&dir).identity().unwrap(),
        Some(identity)
    );
    assert_eq!(
        HostStore::open(&dir).load_records::<HostRecord, _>(|_| {}),
        [record]
    );
    assert!(!dir.join("recent.json").exists());

    // A file that is there is never replaced by its copy.
    settings.width = 1920;
    std::fs::write(
        dir.join("settings.json"),
        serde_json::to_string(&settings).unwrap(),
    )
    .unwrap();
    let store = Store::at(dir.clone()).unwrap();
    assert_eq!(store.settings().width, 1920);

    // A file written before there was a copy (an older build) gets one when the store opens.
    KEPT.lock().unwrap().remove("hosts.json");
    Store::at(dir.clone()).unwrap();
    assert!(KEPT.lock().unwrap().contains_key("hosts.json"));

    // Forgetting the last PC must update the backup too.
    hosts.save_records::<HostRecord>(&[]).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    Store::at(dir.clone()).unwrap();
    assert!(hosts.load_records::<HostRecord, _>(|_| {}).is_empty());

    // PIN lock persists in Keychain across tvOS cache purges, migrates from file-only storage,
    // fails closed if Keychain is transiently unavailable, and clears cleanly on reset.
    let open_pin = || PinStore::new(&dir, Arc::new(FixedClock), Arc::new(RingPinCrypto));
    let pin = open_pin();
    pin.set_pin_with(b"2468", 1).unwrap();
    pin.set_mode(Mode::App);
    pin.set_grace_minutes(30);
    pin.flush();
    assert!(KEPT.lock().unwrap().contains_key("pin_lock.json"));
    // Failed tries persist into Keychain too so a cache purge cannot reset backoff state.
    assert!(matches!(pin.try_pin(b"0000"), Outcome::Wrong { .. }));
    drop(pin);

    // Purge Library/Caches while PIN is configured: transient Keychain error must fail closed.
    std::fs::remove_dir_all(&dir).unwrap();
    LOCKED_PIN.store(true, Ordering::Relaxed);
    assert!(Store::at(dir.clone()).is_err());
    assert!(!dir.join("pin_lock.json").exists());
    LOCKED_PIN.store(false, Ordering::Relaxed);

    // Once Keychain is readable, Store::at restores pin_lock.json before PinStore opens.
    Store::at(dir.clone()).unwrap();
    let restored_pin = open_pin();
    assert!(restored_pin.has_pin());
    assert_eq!(restored_pin.mode(), Mode::App);
    assert_eq!(restored_pin.grace_minutes(), 30);
    assert_eq!(restored_pin.try_pin(b"2468"), Outcome::Ok);
    drop(restored_pin);

    // Migration: a file-only pin_lock.json from an older build is migrated into Keychain on open.
    KEPT.lock().unwrap().remove("pin_lock.json");
    Store::at(dir.clone()).unwrap();
    assert!(KEPT.lock().unwrap().contains_key("pin_lock.json"));

    // If Keychain removal fails, local pin_lock.json must stay intact rather than diverging.
    DENY_REMOVE.store(true, Ordering::Relaxed);
    let pin = open_pin();
    pin.remove_pin();
    pin.flush();
    assert!(dir.join("pin_lock.json").exists());
    assert!(KEPT.lock().unwrap().contains_key("pin_lock.json"));
    drop(pin);
    DENY_REMOVE.store(false, Ordering::Relaxed);

    // Clean clear-on-reset removes both local pin_lock.json and its Keychain copy so a subsequent
    // cache purge never resurrects a deleted PIN.
    let pin = open_pin();
    pin.remove_pin();
    pin.flush();
    assert!(!dir.join("pin_lock.json").exists());
    assert!(!KEPT.lock().unwrap().contains_key("pin_lock.json"));
    drop(pin);

    std::fs::remove_dir_all(&dir).unwrap();
    Store::at(dir.clone()).unwrap();
    let after_clear = open_pin();
    assert!(!after_clear.has_pin());

    let _ = std::fs::remove_dir_all(&dir);
}
