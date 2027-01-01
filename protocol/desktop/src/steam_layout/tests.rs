//! A Steam of files and a closure: what it is told, and what its log says about it. The second
//! Nightjar is a thread.

use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use super::*;
use crate::tests::Folder;

const OWN: u32 = 3_000_000_000;
const PORTAL: u32 = 620;
const DESKTOP: u32 = 413_080;
const FORCED: &str = "OnFocusWindowChanged URL Forcing to window type: k_EWindowTypeGame, ";
const LOADED: &str = "Loaded Config for Local Selection Path for App ID 620, Controller 0: ";
const BUTTONS: &str = "\"controller_mappings\" { \"binding\" \"xinput_button A, , \" }";
const ACTIONS: &str = "\"controller_mappings\" { \"binding\" \"game_action InGame jump, \" }";

/// Steam's folder, and every number it was told.
struct Desk {
    dir: Folder,
    told: Arc<Mutex<Vec<u32>>>,
    guards: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

impl Desk {
    fn new(layout: Option<&str>) -> Self {
        let dir = Folder::new("steam-layout");
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        std::fs::create_dir_all(dir.join("controller_base")).unwrap();
        let desk = Self {
            dir,
            told: Arc::default(),
            guards: Arc::default(),
        };
        // Another program's app, long given back, and a line that Steam still writes.
        desk.log("OnFocusWindowChanged URL Forcing to window type: k_EWindowTypeGame, 440\n");
        desk.log("OnFocusWindowChanged to game window type: AppID 3000000000, Nightjar\nLoaded");
        if let Some(text) = layout {
            desk.layout(text);
        }
        desk
    }

    fn layout(&self, text: &str) {
        std::fs::write(self.dir.join("controller_base/portal.vdf"), text).unwrap();
    }

    fn log(&self, text: &str) {
        log(&self.dir, text);
    }

    fn steam(&self) -> Steam {
        steam(&self.dir, &self.told)
    }

    fn record(&self) -> PathBuf {
        self.dir.join(RECORD)
    }

    fn saved(&self) -> Record {
        serde_json::from_slice(&std::fs::read(self.record()).unwrap()).unwrap()
    }

    /// The same while `worker` has the lock, through which alone Windows lets anybody read.
    fn saved_by(worker: &Worker) -> Record {
        let mut file = worker.kept.as_ref().unwrap().file.try_clone().unwrap();
        file.seek(SeekFrom::Start(0)).unwrap();
        serde_json::from_reader(file).unwrap()
    }

    fn worker(&self) -> Worker {
        let (dir, told) = (self.dir.to_path_buf(), self.told.clone());
        let guards = self.guards.clone();
        let start = move |record: &Path| {
            let (waits, pipe) = io::pipe()?;
            let (record, mut steam) = (record.to_path_buf(), steam(&dir, &told));
            let second = move || guard(waits, &record, Place::SteamMenu, &mut steam);
            guards.lock().unwrap().push(std::thread::spawn(second));
            Ok(pipe)
        };
        Worker::new(self.steam(), self.record(), Some(OWN), Box::new(start))
    }

    /// How many second Nightjars there were, once all have ended.
    fn guards(&self) -> usize {
        let guards = std::mem::take(&mut *self.guards.lock().unwrap());
        guards
            .into_iter()
            .map(|guard| guard.join().unwrap())
            .count()
    }

    /// The note of a Nightjar that was killed while Steam had `held`.
    fn killed(&self, held: u32) {
        let record = Record {
            held: Some(held),
            ..Record::default()
        };
        std::fs::write(self.record(), serde_json::to_vec(&record).unwrap()).unwrap();
    }

    fn told(&self) -> Vec<u32> {
        std::mem::take(&mut self.told.lock().unwrap())
    }
}

/// The folder goes only after everybody who writes to it.
impl Drop for Desk {
    fn drop(&mut self) {
        self.guards();
    }
}

/// Follows links as Steam does: a game's layout is loaded at once, if there is one.
fn steam(dir: &Path, told: &Arc<Mutex<Vec<u32>>>) -> Steam {
    let (told, folder) = (told.clone(), dir.to_path_buf());
    let link = move |app| {
        told.lock().unwrap().push(app);
        if app != 0 {
            log(&folder, &format!("\n{FORCED}{app}\n"));
        }
        if app == PORTAL && folder.join("controller_base/portal.vdf").exists() {
            log(&folder, &format!("{LOADED}controller_base/portal.vdf\n"));
        }
        Ok(())
    };
    Steam::at(Some(dir.to_path_buf()), Box::new(link))
}

fn log(dir: &Path, text: &str) {
    let path = dir.join("logs/controller_ui.txt");
    let mut file = File::options()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

fn playing() -> Now {
    Now {
        on: true,
        place: Place::Stream,
        game: Some(PORTAL),
        steam_pad: true,
    }
}

/// Two seconds of the worker's life with `now`, and what it said to the player.
fn live(worker: &mut Worker, now: Now) -> Vec<Outcome> {
    worker.now = now;
    let at = Instant::now();
    (0..20)
        .flat_map(|tick| worker.pass(at + TICK * tick))
        .collect()
}

#[test]
fn steam_is_told_the_game_and_has_its_choice_back_when_the_stream_leaves_the_front() {
    let desk = Desk::new(Some(BUTTONS));
    let mut worker = desk.worker();
    assert!(live(&mut worker, playing()).is_empty());
    assert_eq!(desk.told(), [PORTAL]);
    assert_eq!(
        Desk::saved_by(&worker).held,
        Some(PORTAL),
        "noted for a crash"
    );
    // Another window of Nightjar leaves Steam alone meanwhile.
    let mut second = desk.worker();
    assert_eq!(live(&mut second, playing()), [Outcome::Unavailable(PORTAL)]);
    assert!(desk.told().is_empty());

    let behind = Now {
        place: Place::Desktop,
        ..playing()
    };
    live(&mut worker, behind);
    assert_eq!(desk.told(), [DESKTOP, 0]);
    assert_eq!(desk.saved().held, None);
    live(&mut second, playing());
    assert_eq!(desk.told(), [PORTAL]);
    // Both quit, or are killed: the second Nightjar of the one that had Steam's ear does it.
    drop((worker, second));
    assert_eq!(desk.guards(), 2);
    assert_eq!(desk.told(), [769, 0]);
    assert_eq!(desk.saved().held, None);
}

#[test]
fn a_second_nightjar_waits_for_as_long_as_the_stream_and_is_replaced_when_it_is_gone() {
    let desk = Desk::new(Some(BUTTONS));
    let mut worker = desk.worker();
    let nightjar = Now {
        place: Place::Nightjar,
        ..playing()
    };
    for now in [playing(), nightjar, playing()] {
        live(&mut worker, now);
    }
    assert_eq!(desk.told(), [PORTAL, OWN, 0, PORTAL]);
    // The stream is over, and nothing waits any more.
    live(
        &mut worker,
        Now {
            game: None,
            ..nightjar
        },
    );
    assert_eq!(desk.guards(), 1);
    assert_eq!(desk.told(), [OWN, 0]);
    // One that somebody ended.
    worker.guard = Some(io::pipe().unwrap().1);
    live(&mut worker, playing());
    drop(worker);
    assert_eq!(desk.guards(), 1);
    assert_eq!(desk.told(), [PORTAL, 769, 0]);
}

#[test]
fn steam_is_told_of_no_game_when_nobody_could_give_its_choice_back() {
    let desk = Desk::new(Some(BUTTONS));
    let mut worker = desk.worker();
    worker.start_guard = Box::new(|_| Err(io::ErrorKind::NotFound.into()));
    assert_eq!(live(&mut worker, playing()), [Outcome::Unavailable(PORTAL)]);
    assert!(desk.told().is_empty());
}

#[test]
fn a_stream_first_gives_back_what_a_crash_left() {
    let desk = Desk::new(Some(BUTTONS));
    desk.killed(730);
    desk.log(&format!("\n{FORCED}730\n"));
    let mut worker = desk.worker();
    worker.now = playing();
    worker.pass(Instant::now());
    assert_eq!(desk.told(), [OWN, 0]);
    assert_eq!(Desk::saved_by(&worker).held, None);
    live(&mut worker, playing());
    assert_eq!(desk.told(), [PORTAL]);
}

#[test]
fn a_layout_out_of_reach_is_steams_word() {
    let desk = Desk::new(None);
    let mut worker = desk.worker();
    worker.now = playing();
    let at = Instant::now();
    worker.pass(at);
    worker.pass(at + Duration::from_millis(300));
    desk.log(&format!("{LOADED}/home/a/Steam/userdata/1/mine.vdf\n"));
    assert!(live(&mut worker, playing()).is_empty());
    assert_eq!(desk.told(), [PORTAL]);
}

#[test]
fn a_layout_without_buttons_goes_back_and_is_remembered_until_it_changes() {
    let desk = Desk::new(Some(ACTIONS));
    let mut worker = desk.worker();
    assert_eq!(live(&mut worker, playing()), [Outcome::NoButtons(PORTAL)]);
    assert_eq!(desk.told(), [PORTAL, OWN, 0]);
    drop(worker);
    desk.guards();
    // The next start explains the cached refusal once, without trying again.
    let mut worker = desk.worker();
    assert_eq!(live(&mut worker, playing()), [Outcome::NoButtons(PORTAL)]);
    assert!(live(&mut worker, playing()).is_empty());
    assert!(desk.told().is_empty());
    // Another layout for it, which has buttons.
    desk.layout(&[BUTTONS, " "].concat());
    let over = Now {
        game: None,
        ..playing()
    };
    live(&mut worker, over);
    assert!(live(&mut worker, playing()).is_empty());
    assert_eq!(desk.told(), [PORTAL]);
    assert!(Desk::saved_by(&worker).no_buttons.is_empty());
    // The player takes the first one again, while the stream runs.
    desk.layout(ACTIONS);
    desk.log(&format!("{LOADED}controller_base/portal.vdf\n"));
    assert_eq!(live(&mut worker, playing()), [Outcome::NoButtons(PORTAL)]);
    assert_eq!(desk.told(), [OWN, 0]);
}

#[test]
fn without_an_answer_from_steam_nightjars_layout_comes_back() {
    let desk = Desk::new(None);
    assert_eq!(
        live(&mut desk.worker(), playing()),
        [Outcome::Unknown(PORTAL)]
    );
    desk.guards();
    assert_eq!(desk.told(), [PORTAL, OWN, 0]);
    // A log that can't be read is no answer either.
    std::fs::remove_dir_all(desk.dir.join("logs")).unwrap();
    std::fs::write(desk.dir.join("logs"), "").unwrap();
    let mut worker = desk.worker();
    worker.steam.link = Box::new(|_| Ok(()));
    assert_eq!(live(&mut worker, playing()), [Outcome::Unknown(PORTAL)]);
    assert_eq!(worker.layout.held(), None);
}

#[test]
fn an_app_another_program_named_is_left_alone() {
    let desk = Desk::new(Some(BUTTONS));
    desk.log(&format!("\n{FORCED}440\n"));
    let mut worker = desk.worker();
    assert_eq!(live(&mut worker, playing()), [Outcome::Unavailable(PORTAL)]);
    drop(worker);
    desk.guards();
    assert!(desk.told().is_empty());
    // Named while the game's layout is on, just before the stream ends.
    std::fs::remove_file(desk.dir.join("logs/controller_ui.txt")).unwrap();
    let mut worker = desk.worker();
    live(&mut worker, playing());
    assert_eq!(desk.told(), [PORTAL]);
    desk.log(&format!("{FORCED}440\n"));
    let off = Now {
        on: false,
        ..playing()
    };
    live(&mut worker, off);
    drop(worker);
    desk.guards();
    assert!(desk.told().is_empty());
}

#[test]
fn a_nightjar_that_was_killed_leaves_nothing_behind() {
    let desk = Desk::new(Some(BUTTONS));
    // The next start, when Steam still has the number, when its log says nothing of one, and when
    // another program named an app since.
    for (forced, told) in [
        (Some(PORTAL), vec![OWN, 0]),
        (None, vec![OWN, 0]),
        (Some(440), vec![]),
    ] {
        desk.killed(PORTAL);
        let mut kept = Kept::take(&desk.record()).unwrap();
        kept.give_back(&mut desk.steam(), forced, Place::Nightjar, Some(OWN));
        drop(kept);
        assert_eq!(desk.told(), told);
        assert_eq!(desk.saved().held, None);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn the_link_goes_only_to_a_steam_that_runs() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;

    let dir = Folder::new("steam-pipe");
    let pipe = dir.join("steam.pipe");
    assert!(write_link(&pipe, PORTAL).is_err());
    // An ordinary file stays as it is.
    std::fs::write(&pipe, "theirs").unwrap();
    assert!(write_link(&pipe, PORTAL).is_err());
    assert_eq!(std::fs::read(&pipe).unwrap(), b"theirs");
    std::fs::remove_file(&pipe).unwrap();

    let name = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
    // SAFETY: a NUL-terminated path in a folder of this test.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    // Steam's pipe stays when Steam ends. Nobody reads it, so writing must not wait.
    assert!(write_link(&pipe, PORTAL).is_err());
    let mut steam = File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&pipe)
        .unwrap();
    write_link(&pipe, PORTAL).unwrap();
    let mut read = String::new();
    steam.read_to_string(&mut read).unwrap();
    assert_eq!(read, "'steam' 'steam://forceinputappid/620'\n");
}

#[test]
fn a_failed_reset_leaves_the_record_for_the_guard() {
    let desk = Desk::new(Some(BUTTONS));
    let mut worker = desk.worker();
    live(&mut worker, playing());
    worker.steam.link = Box::new(|_| Err(io::ErrorKind::BrokenPipe.into()));
    live(
        &mut worker,
        Now {
            on: false,
            ..playing()
        },
    );
    drop(worker);
    desk.guards();
    assert_eq!(desk.told(), [PORTAL, 769, 0]);
    assert_eq!(desk.saved().held, None);
}

#[test]
fn a_missing_game_or_pad_is_explained_once_after_startup_and_never_while_off() {
    let dir = Folder::new("steam-layout-notice");
    let mut follow = SteamLayout::default();
    let no_game = Now {
        game: None,
        ..playing()
    };
    let no_pad = Now {
        steam_pad: false,
        ..playing()
    };
    let off = Now {
        on: false,
        ..no_pad
    };
    assert!(missing(playing(), true, true).is_none());
    assert!(missing(playing(), true, false).is_some());
    assert!(missing(no_game, true, true).is_some());
    assert_ne!(missing(no_game, true, true), missing(no_pad, true, true));
    assert_ne!(missing(no_game, false, true), missing(no_game, true, true));
    assert!(follow.follow(no_game, true, &dir).is_none());
    follow.pending.as_mut().unwrap().0 = Instant::now();
    assert!(follow.follow(no_game, true, &dir).is_some());
    assert!(follow.follow(no_game, true, &dir).is_none());
    assert!(follow.follow(no_pad, true, &dir).is_none());
    follow.pending.as_mut().unwrap().0 = Instant::now();
    assert!(follow.follow(off, true, &dir).is_none());
    assert!(follow.pending.is_none());
    assert!(follow.worker.is_none());
}
