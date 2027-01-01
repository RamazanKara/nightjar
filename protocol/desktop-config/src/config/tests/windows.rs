//! Two Nightjar windows on one config folder: each has a store of its own, as two processes do, and
//! neither loses what the other saved. The last tests start processes of their own.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::*;
use crate::config::files::{Files, Kind, LOCK_FILE};
use crate::config::merge::Rule;
use crate::config::store::PAD_SHORTCUTS_FILE;

/// A new folder with the stores of two windows.
fn windows(name: &str) -> (PathBuf, Store, Store) {
    let dir = std::env::temp_dir().join(format!("nightjar-windows-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let open = || Store::at(dir.clone()).unwrap();
    (dir.clone(), open(), open())
}

fn read(dir: &std::path::Path, name: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(dir.join(name)).unwrap()).unwrap()
}

#[test]
fn a_setting_changed_in_one_window_survives_a_save_in_the_other() {
    let (dir, launcher, stream) = windows("settings");
    let (mut ours, mut theirs) = (launcher.settings(), stream.settings());
    ours.fps = 90;
    launcher.save_settings(&ours).unwrap();
    theirs.overlay_panel_opacity = 40;
    stream.save_settings(&theirs).unwrap();
    // Both go on with what they have; a change back to the old value is a change too.
    ours.hdr = !ours.hdr;
    launcher.save_settings(&ours).unwrap();
    theirs.overlay_panel_opacity = Settings::default().overlay_panel_opacity;
    theirs.mute_audio = true;
    stream.save_settings(&theirs).unwrap();

    let saved = Store::at(dir.clone()).unwrap().settings();
    let expected = Settings {
        fps: 90,
        hdr: ours.hdr,
        mute_audio: true,
        ..Settings::default()
    };
    assert_eq!(saved, expected);
    std::fs::remove_dir_all(dir).ok();
}

/// `nightjar json` tells the open windows its change and writes the file itself.
#[test]
fn a_setting_taken_over_from_another_program_is_no_change_of_this_window() {
    let (dir, launcher, stream) = windows("taken-over");
    let (mut ours, mut theirs) = (launcher.settings(), stream.settings());
    ours.fps = 90;
    launcher.take_over_settings(|seen| seen.fps = 90);
    let program = Store::at(dir.clone()).unwrap();
    let mut settings = program.settings();
    settings.fps = 90;
    program.save_settings(&settings).unwrap();
    // Another window chooses a frame rate after that; then this one saves something else.
    theirs.fps = 120;
    stream.save_settings(&theirs).unwrap();
    ours.mute_audio = true;
    launcher.save_settings(&ours).unwrap();
    let saved = Store::at(dir.clone()).unwrap().settings();
    assert_eq!((saved.fps, saved.mute_audio), (120, true));
    std::fs::remove_dir_all(dir).ok();
}

/// Ultra low latency came with 8.1.3. Older versions, and older ones that read a backup, find the
/// frame pacing it comes closest to; a value they do not know would give them Balanced on Windows.
#[test]
fn ultra_low_latency_is_kept_so_that_an_older_version_reads_low_latency() {
    let (dir, launcher, stream) = windows("ultra");
    let (mut ours, mut theirs) = (launcher.settings(), stream.settings());
    ours.frame_pacing = FramePacing::Ultra;
    launcher.save_settings(&ours).unwrap();
    let file = read(&dir, "settings.json");
    assert_eq!(file["frame_pacing"], "Latency");
    assert_eq!(file["frame_pacing_ultra"], true);
    assert_eq!(launcher.settings().frame_pacing, FramePacing::Ultra);
    // A window that saves something else keeps it, and so does one that has not read it yet.
    theirs.fps = 90;
    stream.save_settings(&theirs).unwrap();
    let saved = Store::at(dir.clone()).unwrap().settings();
    assert_eq!((saved.frame_pacing, saved.fps), (FramePacing::Ultra, 90));
    // Another choice leaves nothing of it behind.
    for other in [FramePacing::Latency, FramePacing::Smoothness] {
        let mut settings = launcher.settings();
        settings.frame_pacing = FramePacing::Ultra;
        launcher.save_settings(&settings).unwrap();
        settings.frame_pacing = other;
        launcher.save_settings(&settings).unwrap();
        assert_eq!(read(&dir, "settings.json").get("frame_pacing_ultra"), None);
        let saved = Store::at(dir.clone()).unwrap().settings();
        assert_eq!(saved.frame_pacing, other);
    }
    // An older version's own choice counts, though it leaves the key it doesn't know.
    let mut file = read(&dir, "settings.json");
    file["frame_pacing"] = json!("Balanced");
    file["frame_pacing_ultra"] = json!(true);
    std::fs::write(dir.join("settings.json"), file.to_string()).unwrap();
    let saved = Store::at(dir.clone()).unwrap().settings();
    assert_eq!(saved.frame_pacing, FramePacing::Balanced);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_pcs_a_games_and_a_profiles_ultra_low_latency_read_as_low_latency_in_an_older_version() {
    let (dir, launcher, _) = windows("ultra-layers");
    let own = || -> Overrides { serde_json::from_value(json!({"frame_pacing": "Ultra"})).unwrap() };
    let host = HostRecord {
        unique_id: "a".into(),
        settings: Some(own()),
        app_settings: [("7".to_owned(), own())].into_iter().collect(),
        ..HostRecord::default()
    };
    launcher.save_hosts(&[host]).unwrap();
    let file = read(&dir, "hosts.json");
    for layer in [&file[0]["settings"], &file[0]["app_settings"]["7"]] {
        assert_eq!(
            layer,
            &json!({"frame_pacing": "Latency", "frame_pacing_ultra": true})
        );
    }
    let hosts = Store::at(dir.clone()).unwrap().hosts();
    for layer in [
        hosts[0].settings.as_ref().unwrap(),
        &hosts[0].app_settings["7"],
    ] {
        let applied = layer.apply(&Settings::default());
        assert_eq!(applied.frame_pacing, FramePacing::Ultra);
    }

    let profiles: Profiles = serde_json::from_value(json!({
        "entries": [{"id": 1, "name": "Fast", "settings": {"frame_pacing": "Ultra"}}]
    }))
    .unwrap();
    launcher.save_profiles(&profiles).unwrap();
    let text = std::fs::read_to_string(dir.join("profiles.json")).unwrap();
    assert!(
        text.contains("\"Latency\"") && !text.contains("\"Ultra\""),
        "{text}"
    );
    assert_eq!(Store::at(dir.clone()).unwrap().profiles(), profiles);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn an_unreadable_or_newer_settings_file_is_not_replaced() {
    let (dir, old, newer) = windows("newer");
    let path = dir.join("settings.json");
    let mut settings = old.settings();
    old.save_settings(&settings).unwrap();
    // An update runs beside the window from before it, with a value and a key that one cannot read.
    let mut file = read(&dir, "settings.json");
    file["settings_version"] = json!(99);
    file["codec"] = json!("a newer version's codec");
    file["from_a_newer_version"] = json!(1);
    std::fs::write(&path, file.to_string()).unwrap();
    settings.fps = 90;
    old.save_settings(&settings).unwrap();
    file["fps"] = json!(90);
    assert_eq!(read(&dir, "settings.json"), file);

    // Not readable at all: the save says so, in a window that has not read the file yet as well.
    for (store, bytes) in [(&old, [0xff, 0xfe]), (&newer, [0xfe, 0xff])] {
        std::fs::write(&path, bytes).unwrap();
        assert!(store.save_settings(&settings).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
    // No JSON any more: what it held is kept beside it.
    std::fs::write(&path, "{ cut off").unwrap();
    old.save_settings(&settings).unwrap();
    let copy = std::fs::read_to_string(dir.join("settings.json.bad")).unwrap();
    assert_eq!(copy, "{ cut off");
    std::fs::remove_dir_all(dir).ok();
}

/// A window in the middle of a write holds the lock; the other's save neither waits for it for long
/// nor is lost.
#[test]
fn a_save_that_waits_for_another_window_is_written_later() {
    let (dir, launcher, stream) = windows("lock");
    let mut settings = stream.settings();
    launcher.save_settings(&Settings::default()).unwrap();
    let hold = || {
        let lock = std::fs::File::options()
            .write(true)
            .open(dir.join(LOCK_FILE))
            .unwrap();
        lock.lock().unwrap();
        lock
    };

    let held = hold();
    settings.fps = 30;
    stream.save_settings(&settings).unwrap();
    settings.fps = 90;
    stream.save_settings(&settings).unwrap();
    assert_eq!(read(&dir, "settings.json")["fps"], 0, "not written yet");
    // The one that has the lock saves meanwhile.
    let mut file = read(&dir, "settings.json");
    file["overlay_panel_opacity"] = json!(40);
    std::fs::write(dir.join("settings.json"), file.to_string()).unwrap();
    drop(held);
    let until = Instant::now() + Duration::from_secs(20);
    while read(&dir, "settings.json")["fps"] != 90 {
        assert!(Instant::now() < until, "the waiting save is written");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(read(&dir, "settings.json")["overlay_panel_opacity"], 40);

    // Even a single write that takes longer than a second must not be overtaken.
    let held = hold();
    assert_eq!(
        stream.alone(|| Ok(())).unwrap_err().kind(),
        std::io::ErrorKind::TimedOut
    );
    settings.fps = 120;
    stream.save_settings(&settings).unwrap();
    std::thread::scope(|scope| {
        let saving = scope.spawn(|| stream.finish_saves());
        std::thread::sleep(Duration::from_millis(1200));
        let mut file = read(&dir, "settings.json");
        assert_eq!(file["fps"], 90);
        file["overlay_panel_opacity"] = json!(60);
        std::fs::write(dir.join("settings.json"), file.to_string()).unwrap();
        drop(held);
        saving.join().unwrap().unwrap();
    });
    let saved = read(&dir, "settings.json");
    assert_eq!(saved["fps"], 120);
    assert_eq!(saved["overlay_panel_opacity"], 60);
    std::fs::remove_dir_all(dir).ok();
}

/// The disk is full, or the file is held: the player is told although the save counted as done, and
/// it is written once it can be.
#[test]
fn a_waiting_save_that_fails_is_told_and_not_lost() {
    use std::sync::atomic::{AtomicU32, Ordering};
    let (dir, _, stream) = windows("late");
    let mut settings = stream.settings();
    let told = std::sync::Arc::new(AtomicU32::new(0));
    stream.on_late_failure({
        let told = told.clone();
        move || {
            told.fetch_add(1, Ordering::SeqCst);
        }
    });
    let lock = std::fs::File::create(dir.join(LOCK_FILE)).unwrap();
    lock.lock().unwrap();
    settings.fps = 90;
    stream.save_settings(&settings).unwrap();
    assert!(!stream.failed_late());
    // Nothing can be read there or put in its place.
    let path = dir.join("settings.json");
    std::fs::create_dir(&path).unwrap();
    drop(lock);
    let until = Instant::now() + Duration::from_secs(20);
    while told.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < until, "the failure is told");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(stream.failed_late() && !stream.failed_late(), "once");
    assert!(stream.finish_saves().is_err());
    std::fs::remove_dir(&path).unwrap();
    stream.finish_saves().unwrap();
    assert_eq!(read(&dir, "settings.json")["fps"], 90);
    // A later save is the newer one: the end does not write the old one over it.
    settings.fps = 120;
    stream.save_settings(&settings).unwrap();
    stream.finish_saves().unwrap();
    assert_eq!(read(&dir, "settings.json")["fps"], 120);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn windows_that_save_at_the_same_time_lose_nothing() {
    let (dir, launcher, stream) = windows("same-time");
    let (mut ours, mut theirs) = (launcher.settings(), stream.settings());
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for fps in 31..=50 {
                ours.fps = fps;
                launcher.save_settings(&ours).unwrap();
            }
        });
        scope.spawn(|| {
            for opacity in 31..=50 {
                theirs.overlay_panel_opacity = opacity;
                stream.save_settings(&theirs).unwrap();
            }
        });
    });
    launcher.finish_saves().unwrap();
    stream.finish_saves().unwrap();
    let saved = Store::at(dir.clone()).unwrap().settings();
    assert_eq!((saved.fps, saved.overlay_panel_opacity), (50, 50));
    std::fs::remove_dir_all(dir).ok();
}

fn layer(text: &str) -> Overrides {
    serde_json::from_str(text).unwrap()
}

#[test]
fn profiles_made_and_changed_in_two_windows_are_all_kept() {
    let (dir, launcher, stream) = windows("profiles");
    let mut ours = launcher.profiles();
    let couch = ours.create("Couch", layer(r#"{"fps":60}"#)).unwrap();
    let desk = ours.create("Desk", layer("{}")).unwrap();
    launcher.save_profiles(&ours).unwrap();

    let mut theirs = stream.profiles();
    assert_eq!(theirs, ours);
    // Here a new profile, one that goes and the one in use; there a new one and the bitrate a
    // stream started to keep in the profile in use.
    let travel = ours.create("Travel", layer(r#"{"hdr":false}"#)).unwrap();
    ours.delete(desk);
    ours.active = Some(couch);
    launcher.save_profiles(&ours).unwrap();
    std::thread::sleep(Duration::from_millis(5));
    let guest = theirs.create("Guest", layer("{}")).unwrap();
    theirs.entries[0].settings = layer(r#"{"fps":60,"bitrate_kbps":5000}"#);
    stream.save_profiles(&theirs).unwrap();

    let saved = Store::at(dir.clone()).unwrap().profiles();
    let ids: Vec<u64> = saved.entries.iter().map(|profile| profile.id).collect();
    assert_eq!(ids, [couch, guest, travel]);
    assert_eq!(saved.active, Some(couch));
    assert_eq!(saved.entries[0].settings, theirs.entries[0].settings);
    std::fs::remove_dir_all(dir).ok();
}

fn pc(id: &str, certificate: Option<&str>) -> HostRecord {
    HostRecord {
        unique_id: id.into(),
        name: id.into(),
        address: format!("{id}.example"),
        server_certificate: certificate.map(Into::into),
        ..HostRecord::default()
    }
}

#[test]
fn the_pc_list_keeps_what_both_windows_did_to_it() {
    let (dir, launcher, stream) = windows("hosts");
    let first = [
        pc("den", Some("den's")),
        pc("attic", Some("attic's")),
        // Added by its address; nothing has answered there yet.
        HostRecord {
            manual: true,
            ..pc("", None)
        },
    ];
    launcher.save_hosts(&first).unwrap();
    let (mut ours, mut theirs) = (launcher.hosts(), stream.hosts());

    // Here one PC gets a name and a game setting, one is removed and one is paired.
    ours[0].alias = Some("Living room".into());
    ours[0].quit_on_leave.insert("id:1".into());
    ours[0].save_app_profile(
        "",
        1,
        "Game",
        Some(&Profile::new(11, "Desk", Overrides::default())),
    );
    let game = ours[0].app_settings.entry("id:1".into()).or_default();
    *game = layer(r#"{"fps":60}"#);
    ours.remove(1);
    ours.push(pc("new", Some("new's")));
    launcher.save_hosts(&ours).unwrap();
    // There a stream writes what its poll brought, a setting of the same PC and of another game.
    theirs[0].address = "den.other.example".into();
    theirs[0].settings = Some(layer(r#"{"hdr":false}"#));
    theirs[0].quit_on_leave.insert("id:2".into());
    theirs[0].save_app_profile(
        "",
        2,
        "Game",
        Some(&Profile::new(22, "Desk", Overrides::default())),
    );
    let game = theirs[0].app_settings.entry("id:2".into()).or_default();
    *game = layer(r#"{"fps":30}"#);
    theirs[1].address = "attic.other.example".into();
    theirs[2].unique_id = "found".into();
    stream.save_hosts(&theirs).unwrap();

    let saved = Store::at(dir.clone()).unwrap().hosts();
    let ids: Vec<&str> = saved.iter().map(|pc| pc.unique_id.as_str()).collect();
    assert_eq!(ids, ["den", "found", "new"], "the removed PC stays away");
    let expected = HostRecord {
        address: "den.other.example".into(),
        settings: theirs[0].settings.clone(),
        quit_on_leave: BTreeSet::from(["id:1".to_owned(), "id:2".to_owned()]),
        app_profiles: BTreeMap::from([
            (
                "id:1:Game".to_owned(),
                ours[0].app_profiles["id:1:Game"].clone(),
            ),
            (
                "id:2:Game".to_owned(),
                theirs[0].app_profiles["id:2:Game"].clone(),
            ),
        ]),
        app_settings: BTreeMap::from([
            ("id:1".to_owned(), layer(r#"{"fps":60}"#)),
            ("id:2".to_owned(), layer(r#"{"fps":30}"#)),
        ]),
        ..ours[0].clone()
    };
    assert_eq!(saved[0], expected);

    // Pairing the removed PC again in the window that still lists it brings it back.
    theirs[1].server_certificate = Some("attic's new one".into());
    stream.save_hosts(&theirs).unwrap();
    let saved = Store::at(dir.clone()).unwrap().hosts();
    assert!(saved.contains(&theirs[1]));
    std::fs::remove_dir_all(dir).ok();
}

/// A PC typed in by its address, before anything answered there.
fn typed() -> HostRecord {
    HostRecord {
        name: "192.0.2.7".into(),
        address: "192.0.2.7".into(),
        manual: true,
        ..HostRecord::default()
    }
}

/// The same PC after its first answer, which came from another of its addresses.
fn answered() -> HostRecord {
    HostRecord {
        unique_id: "den".into(),
        name: "DEN-PC".into(),
        address: "192.0.2.8".into(),
        other_addresses: vec!["192.0.2.7".into()],
        ..typed()
    }
}

/// [`answered`], paired and set up in one window.
fn set_up() -> HostRecord {
    HostRecord {
        server_certificate: Some("den's".into()),
        internet_play: Some("den's way in".into()),
        alias: Some("Living room".into()),
        settings: Some(layer(r#"{"fps":60}"#)),
        app_settings: BTreeMap::from([("id:1".to_owned(), layer(r#"{"hdr":false}"#))]),
        ..answered()
    }
}

/// A window that was minimized meanwhile gets the PC's first answer after the other paired it.
#[test]
fn a_pc_paired_in_one_window_stays_paired_when_the_other_first_hears_from_it() {
    let (dir, launcher, stream) = windows("first-answer");
    launcher.save_hosts(&[typed()]).unwrap();
    assert_eq!(stream.hosts(), [typed()]);
    launcher.save_hosts(&[set_up()]).unwrap();
    stream.save_hosts(&[answered()]).unwrap();
    let restarted = Store::at(dir.clone()).unwrap();
    assert_eq!(restarted.hosts(), [set_up()]);
    // The window goes on with a list that has no pairing: its next polls do not take it either.
    let found = HostRecord {
        mac: Some("02:00:00:00:00:01".into()),
        ..answered()
    };
    stream.save_hosts(std::slice::from_ref(&found)).unwrap();
    let expected = HostRecord {
        mac: found.mac.clone(),
        ..set_up()
    };
    assert_eq!(restarted.hosts(), [expected]);
    std::fs::remove_dir_all(dir).ok();
}

/// The one that has not heard from the PC yet changes something: it is still one PC.
#[test]
fn a_change_to_a_pc_that_answered_in_the_other_window_is_kept() {
    let (dir, launcher, stream) = windows("named-before");
    launcher.save_hosts(&[typed()]).unwrap();
    assert_eq!(stream.hosts().len(), 1);
    let paired = HostRecord {
        alias: None,
        ..set_up()
    };
    launcher.save_hosts(&[paired]).unwrap();
    let named = HostRecord {
        alias: Some("Living room".into()),
        ..typed()
    };
    stream.save_hosts(&[named]).unwrap();
    assert_eq!(Store::at(dir.clone()).unwrap().hosts(), [set_up()]);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_pc_typed_in_in_both_windows_keeps_the_pairing_of_one() {
    for heard_before_saving in [false, true] {
        let (dir, launcher, stream) = windows("typed-twice");
        assert!(launcher.hosts().is_empty() && stream.hosts().is_empty());
        launcher.save_hosts(&[typed()]).unwrap();
        launcher.save_hosts(&[set_up()]).unwrap();
        if !heard_before_saving {
            stream.save_hosts(&[typed()]).unwrap();
        }
        stream.save_hosts(&[answered()]).unwrap();
        let saved = Store::at(dir.clone()).unwrap().hosts();
        assert_eq!(saved, [set_up()], "{heard_before_saving}");
        std::fs::remove_dir_all(dir).ok();
    }
}

#[test]
fn a_pc_removed_before_it_answered_stays_away_when_the_other_window_hears_from_it() {
    let (dir, launcher, stream) = windows("removed-early");
    launcher.save_hosts(&[typed(), pc("attic", None)]).unwrap();
    assert_eq!(stream.hosts().len(), 2);
    launcher.save_hosts(&[pc("attic", None)]).unwrap();
    stream.save_hosts(&[answered(), pc("attic", None)]).unwrap();
    let restarted = Store::at(dir.clone()).unwrap();
    assert_eq!(restarted.hosts(), [pc("attic", None)]);
    // Pairing it there is a choice again.
    stream.save_hosts(&[set_up(), pc("attic", None)]).unwrap();
    assert!(restarted.hosts().contains(&set_up()));
    std::fs::remove_dir_all(dir).ok();
}

/// A PC set up anew answers with another ID and is paired again in one window. The other one still
/// has the certificate from before, or has dropped it.
#[test]
fn a_pairing_with_a_pc_set_up_anew_is_not_undone_by_the_old_one() {
    for dropped in [false, true] {
        let (dir, launcher, stream) = windows("set-up-anew");
        launcher.save_hosts(&[set_up()]).unwrap();
        assert_eq!(stream.hosts(), [set_up()]);
        let anew = |certificate: Option<&str>| HostRecord {
            unique_id: "den-2".into(),
            server_certificate: certificate.map(Into::into),
            ..set_up()
        };
        launcher.save_hosts(&[anew(Some("new"))]).unwrap();
        let theirs = anew((!dropped).then_some("den's"));
        stream.save_hosts(&[theirs]).unwrap();
        let saved = Store::at(dir.clone()).unwrap().hosts();
        assert_eq!(saved, [anew(Some("new"))], "{dropped}");
        // Unpaired by the one that has it: gone.
        launcher.save_hosts(&[anew(None)]).unwrap();
        assert_eq!(Store::at(dir.clone()).unwrap().hosts(), [anew(None)]);
        std::fs::remove_dir_all(dir).ok();
    }
}

/// The address of a PC that was typed in goes to another PC before the second window asks there.
#[test]
fn two_pcs_that_answered_at_one_address_stay_two() {
    let (dir, launcher, stream) = windows("moved-address");
    launcher.save_hosts(&[typed()]).unwrap();
    assert_eq!(stream.hosts(), [typed()]);
    let at_the_address = |id: &str, certificate: Option<&str>| HostRecord {
        unique_id: id.into(),
        name: id.into(),
        server_certificate: certificate.map(Into::into),
        ..typed()
    };
    let first = at_the_address("first", Some("first's"));
    launcher.save_hosts(std::slice::from_ref(&first)).unwrap();
    stream
        .save_hosts(&[at_the_address("second", None)])
        .unwrap();
    let second = at_the_address("second", Some("second's"));
    stream.save_hosts(std::slice::from_ref(&second)).unwrap();
    let saved = Store::at(dir.clone()).unwrap().hosts();
    assert_eq!(saved.len(), 2);
    assert!(saved.contains(&first) && saved.contains(&second));
    std::fs::remove_dir_all(dir).ok();
}

/// Taking over Moonlight's key asks this: a PC paired in any window knows only Nightjar's own.
#[test]
fn a_pc_paired_in_the_other_window_counts_as_paired() {
    let (dir, launcher, stream) = windows("paired-there");
    assert!(!launcher.has_paired_pc_saved(), "no list yet");
    launcher.save_hosts(&[typed()]).unwrap();
    assert!(!launcher.has_paired_pc_saved());
    stream.save_hosts(&[set_up()]).unwrap();
    assert!(launcher.has_paired_pc_saved());
    std::fs::write(dir.join("hosts.json"), "{ cut off").unwrap();
    assert!(launcher.has_paired_pc_saved(), "it may hold one");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn shortcuts_added_in_two_windows_are_all_kept_up_to_the_limit() {
    use crate::shortcuts::save;
    let (dir, launcher, stream) = windows("shortcuts");
    let mut ours = launcher.shortcuts();
    save(&mut ours, None, "Tasks", "CTRL + SHIFT + ESC").unwrap();
    save(&mut ours, None, "Desktop", "WIN + D").unwrap();
    launcher.save_shortcuts(&ours).unwrap();

    // The settings page sorts and adds; the stream menu of the other window deletes and adds.
    let mut theirs = stream.shortcuts();
    let (tasks, desktop) = (ours.data[0].id.clone(), ours.data[1].id.clone());
    ours.move_to(&desktop, 0).unwrap();
    save(&mut ours, None, "Capture", "PRINTSCREEN").unwrap();
    launcher.save_shortcuts(&ours).unwrap();
    std::thread::sleep(Duration::from_millis(5));
    theirs.remove(&tasks).unwrap();
    save(&mut theirs, None, "Close", "ALT + F4").unwrap();
    save(&mut theirs, None, "Lock", "WIN + L").unwrap();
    stream.save_shortcuts(&theirs).unwrap();
    let names = |store: &Store| -> Vec<String> {
        let saved = store.shortcuts().data.into_iter();
        saved.map(|shortcut| shortcut.name).collect()
    };
    let restarted = Store::at(dir.clone()).unwrap();
    assert_eq!(names(&restarted), ["Desktop", "Close", "Lock", "Capture"]);

    // A window looks at the list from before its change on every save. That is its own list, and
    // looking does not turn the other window's shortcuts into ones it deleted.
    let before = stream.shortcuts_before_change().data;
    assert_eq!(before.len(), theirs.data.len());
    assert!(before.iter().all(|shortcut| shortcut.name != "Capture"));
    theirs.data[0].name = "Show desktop".into();
    stream.save_shortcuts(&theirs).unwrap();
    let kept = ["Show desktop", "Close", "Lock", "Capture"];
    assert_eq!(names(&restarted), kept);

    // Together they may be more than the file takes: the save says so and the file stays.
    for n in 0..29 {
        save(&mut ours, None, &format!("Mine {n}"), "F1").unwrap();
    }
    assert!(launcher.save_shortcuts(&ours).is_err());
    assert_eq!(names(&restarted), kept);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn controller_combos_given_in_two_windows_are_all_kept() {
    use nightjar_policy::controller::pad_shortcut::Combo;
    use nightjar_policy::shortcuts::pad::Target;
    let (dir, launcher, stream) = windows("combos");
    let keys = ["WIN".to_owned()];
    let target = |id| Target { id, keys: &keys };
    let mut ours = launcher.pad_shortcuts();
    assert!(ours.assign(target("a"), Some(Combo::X)));
    assert!(ours.assign(target("b"), Some(Combo::A)));
    launcher.save_pad_shortcuts(&ours).unwrap();

    // One window gives a third shortcut a combo, the other takes one away and moves nothing else.
    let mut theirs = stream.pad_shortcuts();
    assert!(ours.assign(target("c"), Some(Combo::B)));
    launcher.save_pad_shortcuts(&ours).unwrap();
    theirs.assign(target("a"), None);
    stream.save_pad_shortcuts(&theirs).unwrap();
    let saved = Store::at(dir.clone()).unwrap().pad_shortcuts();
    let combos = ["a", "b", "c"].map(|id| saved.combo_of(target(id)));
    assert_eq!(combos, [None, Some(Combo::A), Some(Combo::B)]);

    // Both give the same shortcut a combo: the file holds one of them, not two.
    let (mut ours, mut theirs) = (launcher.pad_shortcuts(), stream.pad_shortcuts());
    assert!(ours.assign(target("a"), Some(Combo::X)));
    launcher.save_pad_shortcuts(&ours).unwrap();
    assert!(theirs.assign(target("a"), Some(Combo::Up)));
    stream.save_pad_shortcuts(&theirs).unwrap();
    let file = read(&dir, PAD_SHORTCUTS_FILE);
    let entries = file["data"].as_array().unwrap();
    assert_eq!(entries.iter().filter(|e| e["id"] == "a").count(), 1);

    // A newer version wrote it since: it is left as it is, and the save says so.
    let newer = json!({"version": 2, "data": []});
    std::fs::write(dir.join(PAD_SHORTCUTS_FILE), newer.to_string()).unwrap();
    theirs.assign(target("b"), None);
    assert!(stream.save_pad_shortcuts(&theirs).is_err());
    assert_eq!(read(&dir, PAD_SHORTCUTS_FILE), newer);
    std::fs::remove_dir_all(dir).ok();
}

/// A restore is carried out by a new start while another window is still open, and that window goes
/// on saving what it does.
#[test]
fn a_restored_backup_stays_restored_beside_an_open_window() {
    use crate::config::backup::{Contents, apply_pending, collect};
    let (old, saved, _) = windows("restore-from");
    let settings = Settings {
        fps: 90,
        ..Settings::default()
    };
    saved.save_settings(&settings).unwrap();
    saved.save_hosts(&[pc("restored", None)]).unwrap();
    let backup = collect(&old, false, "8.0.3", 1).unwrap();

    let (dir, open, _) = windows("restore-to");
    let mut theirs = open.settings();
    open.save_settings(&theirs).unwrap();
    open.save_hosts(&[pc("before", None)]).unwrap();
    let contents = Contents::parse(&backup, |_| true).unwrap();
    contents.stage(&dir, false).unwrap();
    assert!(apply_pending(&dir).unwrap());

    // The open window changes a setting, and its poll finds the PC it knew under another name.
    theirs.mute_audio = true;
    open.save_settings(&theirs).unwrap();
    let renamed = HostRecord {
        name: "New name".into(),
        ..pc("before", None)
    };
    open.save_hosts(&[renamed]).unwrap();

    let restarted = Store::at(dir.clone()).unwrap();
    let now = restarted.settings();
    assert_eq!((now.fps, now.mute_audio), (90, true));
    let pcs: Vec<String> = restarted.hosts().into_iter().map(|h| h.unique_id).collect();
    assert_eq!(pcs, ["restored"]);
    for dir in [old, dir] {
        std::fs::remove_dir_all(dir).ok();
    }
}

#[test]
fn stream_hotkeys_changed_in_two_windows_are_all_kept() {
    let (dir, launcher, stream) = windows("hotkeys");
    let bindings = |list: &[(&str, &str)]| -> nightjar_policy::shortcuts::HotkeyBindings {
        let all = list.iter();
        all.map(|(id, keys)| (id.to_string(), keys.to_string()))
            .collect()
    };
    let first = bindings(&[("quit", "CTRL+F9"), ("overlay", "off")]);
    launcher.save_hotkeys(&first).unwrap();
    assert_eq!(launcher.hotkeys(), stream.hotkeys());

    let ours = bindings(&[("quit", "CTRL+F10"), ("overlay", "off")]);
    launcher.save_hotkeys(&ours).unwrap();
    let theirs = bindings(&[("quit", "CTRL+F9"), ("capture", "CTRL+F8")]);
    stream.save_hotkeys(&theirs).unwrap();
    let expected = bindings(&[("quit", "CTRL+F10"), ("capture", "CTRL+F8")]);
    assert_eq!(Store::at(dir.clone()).unwrap().hotkeys(), expected);

    // A newer version wrote the file since: its version and what only it reads stay.
    let newer = json!({"version": 2, "bindings": {"quit": "CTRL+F10", "overlay": {"keys": []}}});
    std::fs::write(dir.join(HOTKEYS_FILE), newer.to_string()).unwrap();
    launcher.save_hotkeys(&first).unwrap();
    let saved = json!({"version": 2, "bindings": {"quit": "CTRL+F9", "overlay": {"keys": []}}});
    assert_eq!(read(&dir, HOTKEYS_FILE), saved);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn controllers_mapped_in_two_windows_are_all_kept() {
    use crate::gamepad_types::Mapping;
    let (dir, launcher, stream) = windows("controllers");
    let mapping = |deadzone| Mapping {
        name: "Pad".into(),
        deadzone,
        ..Mapping::default()
    };
    let mut ours = launcher.controller_mappings();
    ours.insert("usb:1234:0001".into(), mapping(5));
    ours.insert("usb:1234:0002".into(), mapping(5));
    launcher.save_controller_mappings(&ours).unwrap();

    let mut theirs = stream.controller_mappings();
    ours.insert("usb:1234:0001".into(), mapping(9));
    launcher.save_controller_mappings(&ours).unwrap();
    theirs.remove("usb:1234:0002");
    theirs.insert("usb:1234:0003".into(), mapping(7));
    stream.save_controller_mappings(&theirs).unwrap();
    let expected = BTreeMap::from([
        ("usb:1234:0001".to_owned(), mapping(9)),
        ("usb:1234:0003".to_owned(), mapping(7)),
    ]);
    let restarted = Store::at(dir.clone()).unwrap();
    assert_eq!(restarted.controller_mappings(), expected);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn games_remapped_in_two_windows_are_all_kept() {
    use crate::controller_layers::{ControlLayer, ScopeMaps};
    let (dir, launcher, stream) = windows("controller-maps");
    let maps = |json: serde_json::Value| -> ScopeMaps {
        let layer: ControlLayer = serde_json::from_value(json).unwrap();
        BTreeMap::from([("usb:1532:0717".to_owned(), layer)])
    };
    let pc = HostRecord {
        unique_id: "pc".into(),
        address: "10.0.0.2".into(),
        ..HostRecord::default()
    };
    launcher.save_hosts(std::slice::from_ref(&pc)).unwrap();
    let (mut ours, mut theirs) = (launcher.hosts(), stream.hosts());
    ours[0].save_game_maps("a", 1, maps(json!({"b16": 1})));
    launcher.save_hosts(&ours).unwrap();
    theirs[0].save_pc_maps(maps(json!({"b17": 2})));
    stream.save_hosts(&theirs).unwrap();
    let saved = &Store::at(dir.clone()).unwrap().hosts()[0];
    let scopes: Vec<&str> = saved.controller_maps.keys().map(String::as_str).collect();
    assert_eq!(scopes, ["id:1", "pc", "uuid:a"]);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_controller_remapped_in_one_window_stays_when_the_other_resets_its_last_one() {
    use crate::controller_layers::{ControlLayer, ScopeMaps};
    let (dir, launcher, stream) = windows("controller-maps-reset");
    let layer = |to: u32| -> ControlLayer { serde_json::from_value(json!({"b16": to})).unwrap() };
    let maps = |entries: &[(&str, u32)]| -> ScopeMaps {
        let entries = entries.iter();
        entries
            .map(|(k, to)| ((*k).to_owned(), layer(*to)))
            .collect()
    };
    let mut pc = HostRecord {
        unique_id: "pc".into(),
        address: "10.0.0.2".into(),
        ..HostRecord::default()
    };
    pc.save_pc_maps(maps(&[("kishi", 1)]));
    pc.save_game_maps("a", 1, maps(&[("kishi", 1)]));
    launcher.save_hosts(std::slice::from_ref(&pc)).unwrap();
    let (mut ours, mut theirs) = (launcher.hosts(), stream.hosts());
    theirs[0].save_pc_maps(maps(&[("kishi", 1), ("elite", 2)]));
    theirs[0].save_game_maps("a", 1, maps(&[("kishi", 1), ("elite", 2)]));
    stream.save_hosts(&theirs).unwrap();
    // Every scope loses its last controller here, so the record holds no remaps at all.
    ours[0].save_pc_maps(ScopeMaps::new());
    ours[0].save_game_maps("a", 1, ScopeMaps::new());
    launcher.save_hosts(&ours).unwrap();
    let saved = &Store::at(dir.clone()).unwrap().hosts()[0];
    let elite = maps(&[("elite", 2)]);
    assert_eq!(saved.pc_maps(), Some(&elite));
    assert_eq!(saved.game_maps("a", 1), Some(&elite));
    assert_eq!(saved.game_maps("", 1), Some(&elite));

    // The other window resets that one too: nothing is left.
    let mut theirs = stream.hosts();
    theirs[0].save_pc_maps(ScopeMaps::new());
    theirs[0].save_game_maps("a", 1, ScopeMaps::new());
    stream.save_hosts(&theirs).unwrap();
    let saved = &Store::at(dir.clone()).unwrap().hosts()[0];
    assert!(
        saved.controller_maps.is_empty(),
        "{:?}",
        saved.controller_maps
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn games_starred_and_hidden_in_two_windows_are_all_kept() {
    let (dir, launcher, stream) = windows("games");
    let titles = |games: Vec<Favourite>| -> Vec<String> {
        games.into_iter().map(|game| game.install_id).collect()
    };
    type Read = fn(&Store) -> Vec<Favourite>;
    type Save = fn(&Store, &[Favourite]) -> std::io::Result<()>;
    let lists: [(Read, Save); 2] = [
        (Store::favourites, Store::save_favourites),
        (Store::hidden_games, Store::save_hidden_games),
    ];
    for (games, save) in lists {
        let first = [star("pc", "A", 1), star("pc", "B", 2), star("pc", "C", 3)];
        save(&launcher, &first).unwrap();
        let (mut ours, mut theirs) = (games(&launcher), games(&stream));
        // A new one goes first; both windows also take one off.
        toggle_favourite(&mut ours, star("pc", "D", 4));
        toggle_favourite(&mut ours, star("pc", "b", 2));
        save(&launcher, &ours).unwrap();
        toggle_favourite(&mut theirs, star("other", "A", 1));
        toggle_favourite(&mut theirs, star("pc", "C", 3));
        save(&stream, &theirs).unwrap();
        let restarted = Store::at(dir.clone()).unwrap();
        assert_eq!(titles(games(&restarted)), ["A", "D", "A"]);
    }
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn games_played_in_two_windows_are_all_recent_the_latest_first() {
    let (dir, launcher, stream) = windows("recents");
    let mut ours = launcher.recents();
    for n in 1..=11 {
        remember(&mut ours, recent("pc", &format!("G{n}"), n, u64::from(n)));
    }
    launcher.save_recents(&ours).unwrap();
    let mut theirs = stream.recents();
    remember(&mut ours, recent("pc", "Here", 90, 30));
    launcher.save_recents(&ours).unwrap();
    // One game both know, played again there, and one more.
    remember(&mut theirs, recent("pc", "g5", 5, 40));
    remember(&mut theirs, recent("pc", "There", 91, 20));
    stream.save_recents(&theirs).unwrap();

    let saved = Store::at(dir.clone()).unwrap().recents();
    let played: Vec<u64> = saved.iter().map(|recent| recent.at).collect();
    assert_eq!(played, [40, 30, 20, 11, 10, 9, 8, 7, 6, 4, 3, 2]);
    assert_eq!(played.len(), RECENT_LIMIT);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn displays_calibrated_in_two_windows_are_all_kept() {
    use nightjar_policy::hdr_calibration::HdrCalibrationVolume;
    let (dir, launcher, stream) = windows("hdr");
    let volume = |peak_nits| HdrCalibrationVolume {
        peak_nits,
        ..HdrCalibrationVolume::default()
    };
    let (mut ours, mut theirs) = (launcher.hdr_calibrations(), stream.hdr_calibrations());
    assert!(ours.set("tv", "TV", volume(800)));
    launcher.save_hdr_calibrations(&ours).unwrap();
    assert!(theirs.set("desk", "Desk", volume(600)));
    stream.save_hdr_calibrations(&theirs).unwrap();
    let saved = Store::at(dir.clone()).unwrap().hdr_calibrations();
    assert!(ours.set("desk", "Desk", volume(600)));
    assert_eq!(saved, ours);

    // A newer version's file is left as it is.
    let newer = r#"{"version": 99, "displays": {}}"#;
    std::fs::write(dir.join("hdr-calibration.json"), newer).unwrap();
    assert!(launcher.save_hdr_calibrations(&ours).is_err());
    let kept = std::fs::read_to_string(dir.join("hdr-calibration.json")).unwrap();
    assert_eq!(kept, newer);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn color_luts_imported_in_two_windows_keep_their_files() {
    use nightjar_policy::color_lut::{LutKind, parse_cube_bytes};
    let (dir, launcher, stream) = windows("luts");
    let cube = |name: &str| {
        let mut text = format!("TITLE \"{name}\"\nLUT_3D_SIZE 2\n");
        for n in 0..8 {
            text += &format!("{}.0 {}.0 {}.0\n", n & 1, (n >> 1) & 1, n >> 2);
        }
        let path = dir.join(format!("{name}.cube"));
        std::fs::write(&path, text).unwrap();
        path
    };
    let import = |store: &Store, luts: &mut _, display: &str, kind, name: &str| {
        store
            .import_color_lut(display, display, kind, &cube(name), luts)
            .unwrap()
    };
    let (mut ours, mut theirs) = (launcher.color_luts(), stream.color_luts());
    let tv = import(&launcher, &mut ours, "tv", LutKind::Sdr, "One");
    // The other window has written the file of an import whose list it saves next.
    let parsed = parse_cube_bytes(&std::fs::read(cube("Next")).unwrap()).unwrap();
    let next = "0123456789abcdef0123456789abcdef";
    stream.write_color_lut_asset(next, &parsed).unwrap();
    let hdr = import(&stream, &mut theirs, "tv", LutKind::Hdr, "Two");
    let desk = import(&launcher, &mut ours, "desk", LutKind::Sdr, "Three");
    let named = [&tv, &hdr, &desk].map(|slot| slot.file_id.as_str());
    for file in named.into_iter().chain([next]) {
        assert!(stream.color_lut_asset_exists(file), "{file}");
    }

    // One turns the LUT off that the other replaces: the new file stays, turned off.
    let (mut ours, mut theirs) = (launcher.color_luts(), stream.color_luts());
    let new = import(&stream, &mut theirs, "tv", LutKind::Hdr, "Four");
    assert!(ours.set_enabled("tv", LutKind::Hdr, false));
    launcher.save_color_luts(&ours).unwrap();
    let saved = Store::at(dir.clone()).unwrap().color_luts();
    let entry = saved.get_exact("tv").unwrap();
    assert_eq!(entry.sdr.as_ref(), Some(&tv));
    let slot = entry.hdr.as_ref().unwrap();
    assert_eq!((&slot.file_id, slot.enabled), (&new.file_id, false));
    assert!(launcher.color_lut_asset_exists(&new.file_id));
    assert!(!launcher.color_lut_asset_exists(&hdr.file_id));
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn on_screen_controls_moved_in_two_windows_all_stay_moved() {
    use nightjar_policy::onscreen_pad::{ControlId, PadLayout};
    let (dir, launcher, stream) = windows("osc");
    let (mut ours, portrait) = launcher.osc_layouts();
    let (mut theirs, mut theirs_upright) = stream.osc_layouts();
    assert_eq!(ours, PadLayout::default_landscape());
    let place = |layout: &mut PadLayout, id: ControlId, cx: f32| {
        layout.controls.get_mut(&id).unwrap().cx = cx;
    };
    place(&mut ours, ControlId::Dpad, 0.4);
    launcher.save_osc_layouts(&ours, &portrait).unwrap();
    place(&mut theirs, ControlId::L3, 0.3);
    place(&mut theirs_upright, ControlId::R3, 0.6);
    stream.save_osc_layouts(&theirs, &theirs_upright).unwrap();

    place(&mut ours, ControlId::L3, 0.3);
    let restarted = Store::at(dir.clone()).unwrap();
    assert_eq!(restarted.osc_layouts(), (ours, theirs_upright));
    std::fs::remove_dir_all(dir).ok();
}

/// What a process started by [`another_window`] does, and the folder it does it in.
const PART: &str = "NIGHTJAR_TEST_WINDOW_PART";
const FOLDER: &str = "NIGHTJAR_TEST_WINDOW_FOLDER";
/// How many saves each of two windows makes at the same time.
const SAVES: u32 = 40;

/// Not a test by itself: this program run once more, as another window of the folder.
#[test]
fn another_window_of_a_test() {
    let (Ok(part), Some(dir)) = (std::env::var(PART), std::env::var_os(FOLDER)) else {
        return;
    };
    let dir = PathBuf::from(dir);
    let store = Store::at(dir.clone()).unwrap();
    let (mut settings, mut hosts) = (store.settings(), store.hosts());
    let _held = (part == "hold").then(|| {
        let lock = std::fs::File::create(dir.join(LOCK_FILE)).unwrap();
        lock.lock().unwrap();
        lock
    });
    std::fs::write(dir.join(format!("{part}.ready")), "").unwrap();
    // The one that holds the lock is killed here; nothing creates its "go".
    wait_for(&dir.join(if part == "hold" { "never" } else { "go" }));
    for n in 1..=SAVES {
        match part.as_str() {
            "a" => settings.fps = 60 + n,
            _ => settings.overlay_panel_opacity = 10 + n,
        }
        store.save_settings(&settings).unwrap();
        hosts.push(pc(&format!("{part}{n}"), Some("paired")));
        store.save_hosts(&hosts).unwrap();
    }
    store.finish_saves().unwrap();
}

fn wait_for(path: &std::path::Path) {
    let until = Instant::now() + Duration::from_secs(60);
    while !path.exists() {
        assert!(Instant::now() < until, "{} appears", path.display());
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A process that ends with the test, also with one that fails.
struct Window(std::process::Child);

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts [`another_window_of_a_test`] on `dir` and waits until it has read the files.
fn another_window(dir: &std::path::Path, part: &str) -> Window {
    let (_, module) = module_path!().split_once("::").unwrap();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .arg(format!("{module}::another_window_of_a_test"))
        .arg("--exact")
        .env(PART, part)
        .env(FOLDER, dir)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let window = Window(child);
    wait_for(&dir.join(format!("{part}.ready")));
    window
}

#[test]
fn two_processes_that_save_at_the_same_time_lose_nothing() {
    let (dir, store, _) = windows("processes");
    let mut started = ["a", "b"].map(|part| another_window(&dir, part));
    std::fs::write(dir.join("go"), "").unwrap();
    for window in &mut started {
        assert!(window.0.wait().unwrap().success());
    }
    let settings = store.settings();
    let last = (settings.fps, settings.overlay_panel_opacity);
    assert_eq!(last, (60 + SAVES, 10 + SAVES));
    let saved: BTreeSet<String> = store.hosts().into_iter().map(|pc| pc.unique_id).collect();
    let of = |part| (1..=SAVES).map(move |n| format!("{part}{n}"));
    let all: BTreeSet<String> = of("a").chain(of("b")).collect();
    assert_eq!(saved, all);
    std::fs::remove_dir_all(dir).ok();
}

/// The other window's saves follow each other without a pause, on a disk slow enough that they go on
/// for longer than the end of Nightjar waits. The one that ends gets its turn between two of them:
/// writing beside them would cost a change of one or the other.
#[test]
fn a_window_that_ends_gets_its_turn_beside_one_that_keeps_saving() {
    static SLOW: Kind = Kind {
        name: "slow.json",
        rule: Rule::Fields {
            named: &[],
            together: &[],
        },
        tidy: None,
        keep: None,
        // Between reading the file and replacing it.
        stored: Some(|_| std::thread::sleep(Duration::from_millis(250))),
        check: None,
    };
    let (dir, _, _) = windows("turns");
    let [busy, ends] = [(); 2].map(|()| {
        let files = std::sync::Arc::new(Files::new(dir.clone()));
        files.has_read(&SLOW, &json!({}), None);
        files
    });
    std::thread::scope(|scope| {
        scope.spawn(|| {
            for n in 1..=8 {
                busy.save(&SLOW, json!({ "busy": n })).unwrap();
            }
            busy.finish().unwrap();
        });
        wait_for(&dir.join(SLOW.name));
        ends.save(&SLOW, json!({ "ends": 1 })).unwrap();
        ends.finish().unwrap();
    });
    assert_eq!(read(&dir, SLOW.name), json!({ "busy": 8, "ends": 1 }));
    std::fs::remove_dir_all(dir).ok();
}

/// A virus scanner that has the lock file for itself for a moment doesn't make it a folder without
/// locks, where a save would not wait for the other window.
#[cfg(windows)]
#[test]
fn a_lock_file_that_a_program_holds_is_waited_for() {
    use std::os::windows::fs::OpenOptionsExt;
    let (dir, launcher, _) = windows("lock-held");
    let mut settings = launcher.settings();
    let held = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .share_mode(0)
        .open(dir.join(LOCK_FILE))
        .unwrap();
    settings.fps = 90;
    launcher.save_settings(&settings).unwrap();
    assert!(!dir.join("settings.json").exists(), "it waits");
    drop(held);
    launcher.finish_saves().unwrap();
    assert_eq!(read(&dir, "settings.json")["fps"], 90);
    std::fs::remove_dir_all(dir).ok();
}

/// A window that crashes in the middle of a save holds up nobody: the system lets go of its lock.
#[test]
fn a_window_that_was_killed_does_not_keep_the_lock() {
    let (dir, store, _) = windows("killed");
    let mut settings = store.settings();
    let holding = another_window(&dir, "hold");
    settings.fps = 90;
    store.save_settings(&settings).unwrap();
    assert!(!dir.join("settings.json").exists(), "it waits its turn");
    drop(holding);
    let until = Instant::now() + Duration::from_secs(20);
    while !dir.join("settings.json").exists() {
        assert!(Instant::now() < until, "the waiting save is written");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(read(&dir, "settings.json")["fps"], 90);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn settings_that_cannot_be_copied_are_not_replaced() {
    // No JSON, and JSON with a value this version cannot read.
    for text in [
        "{ cut off",
        r#"{"fps":90,"codec":"a newer version's codec"}"#,
    ] {
        let (dir, store, _) = windows("no-copy");
        let path = dir.join("settings.json");
        std::fs::write(&path, text).unwrap();
        // A folder where the copy belongs: it cannot be written.
        std::fs::create_dir(dir.join("settings.json.bad")).unwrap();
        let mut settings = store.settings();
        settings.fps = 75;
        assert!(store.save_settings(&settings).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        std::fs::remove_dir_all(dir).ok();
    }
}
