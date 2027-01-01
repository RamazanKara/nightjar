//! `nightjar json`: its command line, and the objects other programs are promised.

use super::*;
use crate::cli::{Parsed, parse as command_line};
use nightjar_core::http::NativeLibrary;
use nightjar_core::http::native_api::library::{Artwork, Game as Listed, Library};
use nightjar_policy::console::ClassicApp;

const CERTIFICATE: &str = "-----BEGIN CERTIFICATE-----";

fn args(line: &[&str]) -> Result<Request, String> {
    match command_line(line.iter().map(OsString::from))? {
        Parsed::Json(request) => Ok(request),
        other => panic!("{other:?}"),
    }
}

fn pc(id: &str) -> HostRecord {
    HostRecord {
        unique_id: id.into(),
        name: "GAMING-PC".into(),
        address: "192.0.2.10".into(),
        server_certificate: Some(CERTIFICATE.into()),
        mac: Some("02:00:00:00:00:01".into()),
        ..Default::default()
    }
}

fn seen(paired: Option<bool>, extra: &str) -> Seen {
    let xml = format!(
        "<root status_code=\"200\"><hostname>GAMING-PC</hostname><uniqueid>u1</uniqueid><PairStatus>1</PairStatus>{extra}</root>"
    );
    Seen {
        address: "192.0.2.10".into(),
        paired,
        info: ServerInfo::parse(&xml, 47989).expect("serverinfo"),
    }
}

fn game(id: i32, uuid: &str, name: &str, art: &str) -> Game {
    Game {
        id,
        uuid: uuid.into(),
        name: name.into(),
        art: art.into(),
    }
}

struct Folder(std::path::PathBuf, Store);

impl Folder {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("nightjar-json-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::at(dir.clone()).expect("a settings folder");
        Self(dir, store)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn every_request_reads_from_the_command_line() {
    assert_eq!(args(&["json", "hosts"]), Ok(Request::Hosts));
    assert_eq!(
        args(&["json", "games", "Gaming PC", "--covers"]),
        Ok(Request::Games {
            host: "Gaming PC".into(),
            covers: true
        })
    );
    assert_eq!(
        args(&["json", "wake", "u1"]),
        Ok(Request::Wake {
            host: "u1".into(),
            wait_secs: None,
        })
    );
    assert_eq!(
        args(&["json", "wake", "u1", "--wait", "30"]),
        Ok(Request::Wake {
            host: "u1".into(),
            wait_secs: Some(30),
        })
    );
    assert_eq!(
        args(&["json", "wake", "u1", "--wait=1"]),
        Ok(Request::Wake {
            host: "u1".into(),
            wait_secs: Some(1),
        })
    );
    assert_eq!(
        args(&["json", "wake", "u1", "--wait", "300"]),
        Ok(Request::Wake {
            host: "u1".into(),
            wait_secs: Some(300),
        })
    );
    assert_eq!(
        args(&["json", "state", "--watch"]),
        Ok(Request::State { watch: true })
    );
    assert_eq!(args(&["json", "disconnect"]), Ok(Request::Disconnect));
    assert_eq!(args(&["json", "quit"]), Ok(Request::Quit));
    for (line, game) in [
        (&["json", "quit", "u1"][..], None),
        (&["json", "quit", "u1", "app-7"], Some("app-7".to_owned())),
    ] {
        let host = "u1".to_owned();
        assert_eq!(args(line), Ok(Request::QuitOn { host, game }));
    }
    assert_eq!(
        args(&["json", "settings"]),
        Ok(Request::Settings(SettingsChange::default()))
    );
    assert_eq!(
        args(&[
            "json",
            "settings",
            "--resolution",
            "1280x800",
            "--fps=90",
            "--bitrate",
            "30000",
            "--no-hdr"
        ]),
        Ok(Request::Settings(SettingsChange {
            resolution: Some((1280, 800)),
            fps: Some(90),
            bitrate_kbps: Some(30_000),
            hdr: Some(false),
        }))
    );
    assert_eq!(
        args(&[
            "json",
            "settings",
            "--resolution=native",
            "--fps=display",
            "--bitrate=auto"
        ]),
        Ok(Request::Settings(SettingsChange {
            resolution: Some((0, 0)),
            fps: Some(0),
            bitrate_kbps: Some(0),
            hdr: None,
        }))
    );
}

#[test]
fn a_wrong_request_is_an_error_and_never_a_window() {
    for line in [
        &["json"][..],
        &["json", "dance"],
        &["json", "games"],
        &["json", "games", " "],
        &["json", "hosts", "u1"],
        &["json", "hosts", "--covers"],
        &["json", "wake", "u1", "--watch"],
        &["json", "wake", "u1", "--wait"],
        &["json", "wake", "u1", "--wait", "0"],
        &["json", "wake", "u1", "--wait", "301"],
        &["json", "wake", "u1", "--wait", "-1"],
        &["json", "wake", "u1", "--wait", "soon"],
        &["json", "hosts", "--wait", "5"],
        &["json", "settings", "--fps", "9000"],
        &["json", "settings", "--fps"],
        &["json", "settings", "--resolution", "0x0"],
        &["json", "settings", "--bitrate", "1"],
        &["json", "settings", "--start-command", "calc.exe"],
        &["json", "state", "--hdr"],
        &["json", "hosts", "--kiosk"],
        // A program whose game has no name must not quit whatever runs.
        &["json", "quit", "u1", ""],
        &["json", "quit", "u1", "7", "8"],
    ] {
        assert!(args(line).is_err(), "{line:?}");
        assert!(!crate::cli::shows_usage_box(false, line), "{line:?}");
    }
    assert!(
        !matches!(
            command_line(["stream", "json", "Desktop"].map(OsString::from)),
            Ok(Parsed::Json(_))
        ),
        "a PC may be called json"
    );
}

#[test]
fn every_answer_says_what_it_is_and_whether_it_went_well() {
    let good = reply(Ok(json!({ "hosts": [] })));
    assert_eq!(
        good,
        json!({ "interface": 1, "nightjar": crate::VERSION, "ok": true, "hosts": [] })
    );
    let bad = reply(refuse("no_such_host", "no saved PC is named x"));
    assert_eq!(bad["ok"], false);
    assert_eq!(
        bad["error"],
        json!({ "code": "no_such_host", "message": "no saved PC is named x" })
    );
    assert!(!good.to_string().contains('\n'), "one object a line");
}

#[test]
fn a_pc_is_on_playing_away_or_unpaired() {
    let games = [game(7, "app-7", "Seven", "")];
    let state = |record: &HostRecord, seen: Option<&Seen>| host_json(record, seen, &games);
    let busy = seen(
        Some(true),
        "<state>SUNSHINE_SERVER_BUSY</state><currentgame>7</currentgame>",
    );
    let free = seen(Some(true), "<state>SUNSHINE_SERVER_FREE</state>");

    assert_eq!(
        state(&pc("u1"), Some(&busy)),
        json!({
            "id": "u1", "name": "GAMING-PC", "state": "playing", "can_wake": true,
            "running": { "id": 7, "uuid": "app-7", "name": "Seven" },
        })
    );
    assert_eq!(state(&pc("u1"), Some(&free))["state"], "on");
    assert_eq!(state(&pc("u1"), None)["state"], "away");
    assert_eq!(state(&pc("u1"), None)["running"], Value::Null);
    let forgotten = seen(Some(false), "<state>SUNSHINE_SERVER_FREE</state>");
    assert_eq!(state(&pc("u1"), Some(&forgotten))["state"], "unpaired");
    let never = HostRecord {
        server_certificate: None,
        alias: Some("Den".into()),
        mac: None,
        ..pc("u2")
    };
    let never = state(&never, Some(&free));
    assert_eq!(
        (&never["state"], &never["name"]),
        (&json!("unpaired"), &json!("Den"))
    );
    assert_eq!(never["can_wake"], false);
}

#[test]
fn the_first_address_to_answer_speaks_for_its_pc_and_a_silent_one_does_not_hold_the_rest() {
    let two = HostRecord {
        other_addresses: vec!["192.0.2.11".into()],
        ..pc("u1")
    };
    let silent = HostRecord {
        address: "192.0.2.12".into(),
        ..pc("u2")
    };
    let began = Instant::now();
    let seen = probe_all(
        &[two, silent],
        Duration::from_millis(300),
        |_, address| match address {
            "192.0.2.10" => None,
            "192.0.2.12" => {
                std::thread::sleep(Duration::from_secs(5));
                None
            }
            other => Some(other.to_owned()),
        },
    );
    assert_eq!(seen, [Some("192.0.2.11".to_owned()), None]);
    assert!(began.elapsed() < Duration::from_secs(4));
}

#[test]
fn a_saved_list_names_the_games_of_a_pc_that_is_away() {
    let folder = Folder::new("saved");
    let store = &folder.1;
    assert!(saved_games(store, &pc("u1")).is_empty());
    store
        .save_classic_apps(
            "u1",
            &ClassicApps {
                version: 1,
                apps: vec![ClassicApp {
                    id: 3,
                    name: "Three".into(),
                    uuid: String::new(),
                    art_version: "a".into(),
                }],
            },
        )
        .unwrap();
    assert_eq!(saved_games(store, &pc("u1")), [game(3, "", "Three", "a")]);

    let live = vec![game(3, "", "Three", "b")];
    assert_eq!(
        games_with_art(store, &pc("u1"), Some(live.clone())),
        live,
        "an older classic list cannot hide a new cover"
    );

    let library = NativeLibrary::from(Library {
        revision: "r1".into(),
        games: vec![Listed {
            install_id: "app-7".into(),
            app_id: 7,
            title: "Seven".into(),
            game_id: None,
            store: None,
            installed: None,
            running: false,
            artwork: Artwork {
                cover: None,
                hero: None,
                version: "v2".into(),
            },
            last_played: None,
            playtime_minutes: None,
            collections: Vec::new(),
            update: None,
        }],
    });
    store.save_library("u1", &library).unwrap();
    assert_eq!(
        saved_games(store, &pc("u1")),
        [game(7, "app-7", "Seven", "v2")],
        "the library, where the PC has one"
    );
    assert_eq!(
        games_with_art(
            store,
            &pc("u1"),
            Some(vec![
                game(7, "app-7", "Seven", "v1"),
                game(8, "", "Eight", "x")
            ]),
        ),
        [game(7, "app-7", "Seven", "v2"), game(8, "", "Eight", "x")]
    );
}

#[test]
fn a_game_carries_the_players_marks_and_its_kept_cover() {
    let folder = Folder::new("marks");
    let store = &folder.1;
    let record = pc("u1");
    let seven = game(7, "app-7", "Seven", "v1");
    let mark = |host: &str| Favourite {
        host: host.into(),
        install_id: "app-7".into(),
        app_id: 7,
        title: "Seven".into(),
    };
    store.save_favourites(&[mark("u1")]).unwrap();
    store.save_hidden_games(&[mark("another-pc")]).unwrap();
    let show = || game_json(store, &record, &seven, true, &Marks::of(store, &record));
    assert_eq!(
        show(),
        json!({
            "id": 7, "uuid": "app-7", "name": "Seven", "running": true, "favourite": true,
            "hidden": false, "last_played": null, "cover": null,
        })
    );
    let path = store.art_path("u1", 7, "v1");
    assert!(crate::hosts::keep_cover(&path, b"picture"));
    assert_eq!(show()["cover"], path.to_str().unwrap());

    // What was chosen for it on this device shows here too.
    let pictures = ChosenPictures::open(store.dir());
    let Ok(Choice::Picture(name)) = pictures.choose(mark("u1").into(), Some(b"chosen")) else {
        panic!("no picture");
    };
    assert_eq!(show()["cover"], pictures.path(&name).to_str().unwrap());
    pictures.choose(mark("u1").into(), None).unwrap();
    assert_eq!(show()["cover"], Value::Null, "Nightjar's own tile");
    pictures.automatic(&mark("u1").into()).unwrap();
    assert_eq!(show()["cover"], path.to_str().unwrap());
}

#[test]
fn listing_games_reads_only_possible_placeholder_covers() {
    let mut ordinary = &b"picture"[..];
    assert!(real_cover(ordinary.len() as u64, &mut ordinary));
    assert_eq!(ordinary, b"picture");

    let size = nightjar_policy::game_info::built_in::BUILT_IN[0].bytes;
    let other = vec![0; size as usize];
    let mut candidate = other.as_slice();
    assert!(real_cover(size, &mut candidate));
    assert!(candidate.is_empty(), "a matching size needs a digest");
}

#[test]
fn only_missing_covers_are_loaded_and_only_pictures_are_kept() {
    let folder = Folder::new("covers");
    let store = &folder.1;
    let record = pc("u1");
    let games: Vec<Game> = (1..=9).map(|id| game(id, "", "Game", "")).collect();
    crate::hosts::keep_cover(&store.art_path("u1", 1, ""), b"kept");
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(3, 4)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let asked = std::sync::Mutex::new(Vec::new());
    fetch_covers(store, &record, &games, |id| {
        asked.lock().unwrap().push(id);
        match id {
            2 => None,
            3 => Some(b"<html>".to_vec()),
            _ => Some(png.get_ref().clone()),
        }
    });
    let mut asked = asked.into_inner().unwrap();
    asked.sort_unstable();
    assert_eq!(asked, [2, 3, 4, 5, 6, 7, 8, 9]);
    let kept = |id| store.art_path("u1", id, "").exists();
    assert!(kept(4) && kept(9) && !kept(2) && !kept(3));
}

#[test]
fn the_window_that_streams_speaks_for_all_of_them() {
    let idle = || {
        Heard::Answer(Answer::State {
            starting: false,
            stream: None,
        })
    };
    let streaming = Heard::Answer(Answer::State {
        starting: false,
        stream: Some(Box::new(StreamState {
            host: "u1".into(),
            ..Default::default()
        })),
    });
    assert_eq!(
        state(Vec::new()),
        json!({ "open": false, "starting": false, "stream": null })
    );
    assert_eq!(state(vec![Heard::Silent])["open"], true);
    let shown = state(vec![idle(), streaming]);
    assert_eq!(shown["stream"]["host"], "u1");
    assert_eq!(shown["stream"]["live"]["shown_fps"], Value::Null);

    let done = || Heard::Answer(Answer::Done);
    let none = || Heard::Answer(Answer::NoStream);
    assert!(left(vec![none(), done()]).is_ok());
    for (heard, code) in [
        (vec![], "no_stream"),
        (vec![none()], "no_stream"),
        (vec![none(), Heard::Silent], "busy"),
        (vec![Heard::Answer(Answer::Locked), none()], "locked"),
    ] {
        assert_eq!(left(heard).unwrap_err().code, code);
    }
}

#[test]
fn a_quit_without_a_name_needs_exactly_one_stream() {
    let window = |host: Option<&str>| {
        Heard::Answer(Answer::State {
            starting: false,
            stream: host.map(|host| {
                Box::new(StreamState {
                    host: host.into(),
                    game_id: 7,
                    ..Default::default()
                })
            }),
        })
    };
    let one = only_stream(vec![window(None), window(Some("u1"))]).unwrap();
    assert_eq!(
        quit_of(&one),
        Question::Quit {
            host: "u1".into(),
            game: Some("7".into())
        }
    );
    for (windows, code) in [
        (vec![], "no_stream"),
        (vec![window(None)], "no_stream"),
        (
            vec![window(Some("u1")), window(Some("u2"))],
            "several_streams",
        ),
        (vec![window(Some("u1")), Heard::Silent], "busy"),
    ] {
        assert_eq!(only_stream(windows).unwrap_err().code, code);
    }
}

#[test]
fn a_pc_that_runs_another_game_by_now_keeps_it() {
    let games = [game(7, "app-7", "Seven", ""), game(8, "app-8", "Eight", "")];
    let eight = seen(
        Some(true),
        "<state>SUNSHINE_SERVER_BUSY</state><currentgame>8</currentgame>",
    );
    let quit = |seen: &Seen, named| {
        may_quit(&pc("u1"), &seen.info, &games, named)
            .map(|target| assert!(target.is_none(), "an older PC names no game"))
            .map_err(|refusal| refusal.code)
    };
    for named in [Some("7"), Some("app-7"), Some("unknown")] {
        assert_eq!(quit(&eight, named), Err("other_game"), "{named:?}");
    }
    // Its UUID comes from the saved list, where `hosts` has it from too.
    for named in [None, Some("8"), Some("app-8")] {
        assert_eq!(quit(&eight, named), Ok(()), "{named:?}");
    }
    let free = seen(Some(true), "<state>SUNSHINE_SERVER_FREE</state>");
    assert_eq!(quit(&free, Some("8")), Err("not_running"));
    // A PC that names its game for Quit: only to the device that may quit it, and this very run.
    let run = "8.321cc676-7410-4bdf-bd40-ad077d399d11.0";
    let targeted = |target: &str| {
        let eight = "<state>SUNSHINE_SERVER_BUSY</state><currentgame>8</currentgame>";
        let seen = seen(
            Some(true),
            &format!("{eight}<GameQuitTarget>{target}</GameQuitTarget>"),
        );
        let target = may_quit(&pc("u1"), &seen.info, &games, Some("app-8"));
        target
            .map(|target| target.expect("never an unscoped quit").to_string())
            .map_err(|refusal| refusal.code)
    };
    assert_eq!(targeted(run), Ok(run.to_owned()));
    assert_eq!(targeted("none"), Err("other_device"));
    assert_eq!(
        targeted("9.321cc676-7410-4bdf-bd40-ad077d399d11.0"),
        Err("other_game")
    );
    assert_eq!(
        left(vec![Heard::Answer(Answer::OtherGame)])
            .unwrap_err()
            .code,
        "other_game"
    );
}

#[test]
fn a_changed_setting_is_all_that_changes_in_the_file() {
    let folder = Folder::new("settings");
    let store = &folder.1;
    // What a stream window holds since its start; the launcher saved another choice meanwhile.
    let mut held = store.settings();
    store
        .save_settings(&crate::config::Settings {
            fps: 90,
            ..held.clone()
        })
        .unwrap();
    let no_hdr = SettingsChange {
        hdr: Some(false),
        ..Default::default()
    };
    let shown = settings(store, &no_hdr, || {
        no_hdr.apply(&mut held);
        Ok(vec![Heard::Answer(Answer::Done)])
    });
    let shown = shown.unwrap();
    assert_eq!(
        (&shown["settings"]["fps"], &shown["settings"]["hdr"]),
        (&json!(90), &json!(false))
    );
    let saved = store.settings();
    assert_eq!((saved.fps, saved.hdr), (90, false));
}

/// The save waits for a window that writes, and fails when it gets its turn.
#[test]
fn a_setting_that_did_not_reach_the_file_is_no_success() {
    let folder = Folder::new("not-written");
    let store = &folder.1;
    let path = folder.0.join("settings.json");
    let change = SettingsChange {
        fps: Some(90),
        ..Default::default()
    };
    let lock = std::fs::File::create(folder.0.join("nightjar.lock")).unwrap();
    lock.lock().unwrap();
    let writer = std::thread::spawn({
        let path = path.clone();
        move || {
            // Longer than a save waits, shorter than the end of the program does.
            std::thread::sleep(std::time::Duration::from_millis(300));
            std::fs::create_dir(path).unwrap();
            drop(lock);
        }
    });
    let refused = settings(store, &change, || Ok(Vec::new())).unwrap_err();
    writer.join().unwrap();
    assert_eq!(refused.code, "failed");
    std::fs::remove_dir(path).unwrap();
}

#[test]
fn settings_never_carry_or_return_client_commands() {
    let folder = Folder::new("commands");
    let store = &folder.1;
    store
        .save_settings(&crate::config::Settings {
            client_command_start: "run-secret".into(),
            client_command_end: "undo-secret".into(),
            client_command_wait: true,
            ..Default::default()
        })
        .unwrap();
    let change: SettingsChange = serde_json::from_str(
        r#"{"fps":90,"client_command_start":"foreign","client_command_end":"foreign","client_command_wait":false}"#,
    ).unwrap();
    assert!(
        !serde_json::to_string(&change)
            .unwrap()
            .contains("client_command")
    );
    let shown = settings(store, &change, || Ok(vec![Heard::Answer(Answer::Done)])).unwrap();
    let text = shown.to_string();
    assert!(!text.contains("run-secret") && !text.contains("undo-secret"));
    assert!(shown["settings"].get("client_command_start").is_none());
    assert!(shown["settings"].get("client_command_end").is_none());
    let saved = store.settings();
    assert_eq!(
        (
            saved.fps,
            saved.client_command_start.as_str(),
            saved.client_command_end.as_str(),
            saved.client_command_wait
        ),
        (90, "run-secret", "undo-secret", true)
    );
}

#[test]
fn settings_are_not_written_under_a_window_that_did_not_take_them() {
    let folder = Folder::new("under");
    let store = &folder.1;
    let change = SettingsChange {
        fps: Some(90),
        ..Default::default()
    };
    let before = store.settings().fps;
    assert_ne!(before, 90);
    let done = || Heard::Answer(Answer::Done);
    for (windows, code) in [
        (Ok(vec![done(), Heard::Silent]), "busy"),
        (Ok(vec![Heard::Answer(Answer::Locked), done()]), "locked"),
        (refuse("no_channel", ""), "no_channel"),
    ] {
        let refused = settings(store, &change, || windows).unwrap_err();
        assert_eq!(refused.code, code);
        assert_eq!(store.settings().fps, before, "{code}");
    }
    let read = settings(store, &SettingsChange::default(), || {
        panic!("reading them asks no window")
    });
    assert_eq!(read.unwrap()["settings"]["fps"], before);

    assert!(settings(store, &change, || Ok(Vec::new())).is_ok());
    assert_eq!(store.settings().fps, 90);
}

#[test]
fn wake_without_wait_keeps_the_existing_reply_shape() {
    let ok = reply(Ok(json!({})));
    assert_eq!(ok["ok"], json!(true));
    assert!(ok.get("ready").is_none());
    assert!(ok.get("state").is_none());
}

#[test]
fn wake_and_wait_probes_then_wakes_once_and_reports_timeout() {
    use std::cell::RefCell;
    // Already ready: returns immediately without sending a wake packet.
    let trace = RefCell::new(Vec::new());
    let res = wake_and_wait(
        &pc("u1"),
        Duration::from_secs(5),
        Duration::from_millis(10),
        |_| {
            trace.borrow_mut().push("wake");
            Ok(())
        },
        |_, _| {
            trace.borrow_mut().push("probe");
            Some(seen(
                Some(true),
                "<state>SUNSHINE_SERVER_BUSY</state><currentgame>7</currentgame>",
            ))
        },
        |_| trace.borrow_mut().push("pause"),
    );
    assert_eq!(*trace.borrow(), ["probe"]);
    assert_eq!(res.unwrap(), json!({ "ready": true, "state": "playing" }));

    // Already ready without a saved wake card still succeeds.
    let mut no_mac = pc("u1");
    no_mac.mac = None;
    let res = wake_and_wait(
        &no_mac,
        Duration::from_secs(5),
        Duration::from_millis(10),
        |_| panic!("must not wake"),
        |_, _| Some(seen(Some(true), "<state>SUNSHINE_SERVER_FREE</state>")),
        |_| panic!("must not pause"),
    );
    assert_eq!(res.unwrap(), json!({ "ready": true, "state": "on" }));

    // Asleep then wakes up: probe -> wake once -> poll -> ready.
    let trace = RefCell::new(Vec::new());
    let mut probes = 0;
    let res = wake_and_wait(
        &pc("u1"),
        Duration::from_secs(5),
        Duration::from_millis(1),
        |_| {
            trace.borrow_mut().push("wake");
            Ok(())
        },
        |_, _| {
            trace.borrow_mut().push("probe");
            probes += 1;
            (probes >= 3).then(|| seen(Some(true), "<state>SUNSHINE_SERVER_FREE</state>"))
        },
        |_| trace.borrow_mut().push("pause"),
    );
    assert_eq!(
        *trace.borrow(),
        ["probe", "wake", "pause", "probe", "pause", "probe"]
    );
    assert_eq!(res.unwrap(), json!({ "ready": true, "state": "on" }));

    // Asleep and no wake card: refuses with cannot_wake without sending.
    let res = wake_and_wait(
        &no_mac,
        Duration::from_secs(5),
        Duration::from_millis(1),
        |_| panic!("must not wake"),
        |_, _| None,
        |_| panic!("must not pause"),
    );
    assert_eq!(res.unwrap_err().code, "cannot_wake");

    // Asleep and never answers: wakes once and returns timeout refusal.
    let mut wakes = 0;
    let mut probes = 0;
    let res = wake_and_wait(
        &pc("u1"),
        Duration::from_millis(40),
        Duration::from_millis(15),
        |_| {
            wakes += 1;
            Ok(())
        },
        |_, _| {
            probes += 1;
            None
        },
        std::thread::sleep,
    );
    let err = res.unwrap_err();
    assert_eq!(wakes, 1);
    assert!(probes >= 2, "probed before and after wake: {probes}");
    assert_eq!(err.code, "timeout");
    let json_err = reply(Err(err));
    assert_eq!(json_err["ok"], json!(false));
    assert_eq!(json_err["error"]["code"], json!("timeout"));

    // Wakes up as unpaired: refuses with unpaired.
    let res = wake_and_wait(
        &pc("u1"),
        Duration::from_secs(5),
        Duration::from_millis(1),
        |_| Ok(()),
        |_, _| Some(seen(Some(false), "<state>SUNSHINE_SERVER_FREE</state>")),
        |_| {},
    );
    assert_eq!(res.unwrap_err().code, "unpaired");
}
