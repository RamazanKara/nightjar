//! A Steam of files and a closure: what it is told, and what its log says about it.

use std::sync::{Arc, Mutex};

use super::*;
use crate::tests::Folder;

const OWN: u32 = 3_000_000_000;
const PORTAL: u32 = 620;
const DESKTOP: u32 = 413_080;
const BUTTONS: &str = "\"controller_mappings\" { \"binding\" \"xinput_button A, , \" }";
const ACTIONS: &str = "\"controller_mappings\" { \"binding\" \"game_action InGame jump, \" }";

/// Steam's folder, and every number it was told.
struct Desk {
    dir: Folder,
    told: Arc<Mutex<Vec<u32>>>,
}

impl Desk {
    fn new(layout: Option<&str>) -> Self {
        let dir = Folder::new("steam-layout");
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        std::fs::create_dir_all(dir.join("controller_base")).unwrap();
        let desk = Self {
            dir,
            told: Arc::default(),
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

    /// Follows links as Steam does: a game's layout is loaded at once, if there is one.
    fn steam(&self) -> Steam {
        let (told, dir) = (self.told.clone(), self.dir.to_path_buf());
        let link = move |app| {
            told.lock().unwrap().push(app);
            if app != 0 {
                log(
                    &dir,
                    &format!(
                        "\n[12:00:00] OnFocusWindowChanged URL Forcing to window type: k_EWindowTypeGame, {app}\n"
                    ),
                );
            }
            if app == PORTAL && dir.join("controller_base/portal.vdf").exists() {
                log(
                    &dir,
                    "[12:00:00] Loaded Config for Local Selection Path for App ID 620, Controller 0: controller_base/portal.vdf\n",
                );
            }
            Ok(())
        };
        Steam::at(Some(self.dir.to_path_buf()), Box::new(link))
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
        Worker::new(self.steam(), self.record(), Some(OWN), |_| {
            Err(io::ErrorKind::Unsupported.into())
        })
    }

    fn told(&self) -> Vec<u32> {
        std::mem::take(&mut self.told.lock().unwrap())
    }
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
    live(&mut second, playing());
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
    second.leave(Place::SteamMenu);
    assert_eq!(desk.told(), [769, 0]);
    assert_eq!(desk.saved().held, None);
}

#[test]
fn a_layout_without_buttons_goes_back_and_is_remembered_until_it_changes() {
    let desk = Desk::new(Some(ACTIONS));
    let mut worker = desk.worker();
    assert_eq!(live(&mut worker, playing()), [Outcome::NoButtons(PORTAL)]);
    assert_eq!(desk.told(), [PORTAL, OWN, 0]);
    drop(worker);
    // The next start doesn't try, and says nothing again.
    let mut worker = desk.worker();
    assert!(live(&mut worker, playing()).is_empty());
    assert!(desk.told().is_empty());
    // Another layout for it, which has buttons.
    desk.layout(&[BUTTONS, " "].concat());
    worker.layout.new_stream();
    assert!(live(&mut worker, playing()).is_empty());
    assert_eq!(desk.told(), [PORTAL]);
    assert!(Desk::saved_by(&worker).no_buttons.is_empty());
    // The player takes the first one again, while the stream runs.
    desk.layout(ACTIONS);
    desk.log("Loaded Config for Local Selection Path for App ID 620, Controller 0: controller_base/portal.vdf\n");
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
    desk.log("\nOnFocusWindowChanged URL Forcing to window type: k_EWindowTypeGame, 440\n");
    let mut worker = desk.worker();
    assert!(live(&mut worker, playing()).is_empty());
    assert!(desk.told().is_empty());
    worker.leave(Place::Desktop);
    assert!(desk.told().is_empty());
}

#[test]
fn a_nightjar_that_was_killed_leaves_nothing_behind() {
    let desk = Desk::new(Some(BUTTONS));
    let killed = |held: Option<u32>| {
        let record = Record {
            held,
            ..Record::default()
        };
        std::fs::write(desk.record(), serde_json::to_vec(&record).unwrap()).unwrap();
    };
    // The second Nightjar: the pipe ends without a word.
    killed(Some(PORTAL));
    guard(io::empty(), &desk.record(), &mut desk.steam());
    assert_eq!(desk.told().last(), Some(&0));
    assert_eq!(desk.saved().held, None);
    // One that ended well said so.
    killed(Some(PORTAL));
    guard(DONE, &desk.record(), &mut desk.steam());
    assert!(desk.told().is_empty());
    // The next start, when Steam still has the number and when it doesn't.
    for (forced, told) in [
        (Some(Some(PORTAL)), vec![OWN, 0]),
        (Some(None), vec![]),
        (None, vec![OWN, 0]),
    ] {
        killed(Some(PORTAL));
        let kept = Kept::take(&desk.record()).unwrap();
        kept.clear(&mut desk.steam(), forced, Place::Nightjar, Some(OWN));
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
