//! Steam on this device uses the controller layout of the streamed game. The rules are
//! `nightjar_policy::steam_layout`. Here Steam is told and its log read, on a thread of its own, as
//! both may take a moment.
//!
//! Only for a Nightjar that Steam started: no other one gets Steam's virtual controller. Steam is
//! never started and nothing is opened: without a running Steam the link goes nowhere.
//!
//! In Game Mode Steam's own menus don't take a controller with a game's layout. So Steam is only told
//! of a game while a second Nightjar waits for the end of this one ([`guard`]). However this one
//! ends, that one then gives Steam its choice back. Who has the lock on the note of what is held does
//! it: where the second one was ended too, that is the next stream or the next start ([`mend`]).

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, PipeWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant, UNIX_EPOCH};

use nightjar_policy::steam_layout::{
    Layout, Line, Now, Outcome, Place, Record, own_app, read_line, sends_input, still_forced,
};

use crate::App;
use crate::handheld::{gamescope, overlay};
use crate::strings::{en, tr};

/// What Nightjar remembers beyond its own end, beside the settings. A lock on it says which window
/// Steam listens to, and goes with that window however it ends.
const RECORD: &str = "steam-layout.json";
/// How often the worker looks at Steam's log and the clock while something is due.
const TICK: Duration = Duration::from_millis(100);
/// How often it looks after that: the player may choose another layout, another program may name a
/// game, and another window of Nightjar may end.
const WATCH: Duration = Duration::from_millis(500);
/// The end of Steam's log that says what holds now.
const TAIL: u64 = 64 * 1024;
const MAX_LAYOUT: u64 = 4 * 1024 * 1024;
/// `nightjar --give-steam-back <record> [game-mode]`: the second Nightjar.
const GUARD: &str = "--give-steam-back";

/// Nightjar's number in the Steam that started it.
fn own() -> Option<u32> {
    let value = |name| std::env::var(name).ok();
    own_app(
        value("SteamAppId").as_deref(),
        value("SteamGameId").as_deref(),
    )
}

/// The app's side: what is in front goes to the worker, and its words for the player come back.
#[derive(Default)]
pub(crate) struct SteamLayout {
    worker: Option<(Sender<Now>, Receiver<Outcome>)>,
    told: Option<(Now, bool, bool)>,
    launched: Option<bool>,
    shown: Vec<(&'static str, Option<u32>)>,
    /// Give the controller and the first running-game message time to arrive.
    pending: Option<(Instant, &'static str)>,
}

const START_STEAM: &str = en(
    "To use the game's layout, start Nightjar through Steam with Steam Input on and connect a controller.",
);
const UNAVAILABLE: &str = en(
    "Nightjar couldn't switch the Steam controller layout. Check that Steam is running and no other stream is using it.",
);

/// The first answer and controller can arrive after the stream opens.
fn missing(now: Now, single: bool, launched: bool) -> Option<&'static str> {
    if !now.on || now.place != Place::Stream {
        return None;
    }
    if !single {
        Some(en(
            "To use the game's Steam layout, turn on Controllers and play one stream at a time.",
        ))
    } else if !launched || !now.steam_pad {
        Some(START_STEAM)
    } else if now.game.is_none() {
        Some(en(
            "Nightjar can't tell which Steam game is running on the PC. Its controller layout will stay on for now.",
        ))
    } else {
        None
    }
}

impl SteamLayout {
    pub(crate) fn begin_stream(&mut self) {
        self.told = None;
        self.pending = None;
        self.shown
            .retain(|&(why, _)| why == START_STEAM && self.launched == Some(false));
        if let Some((_, replies)) = &self.worker {
            replies.try_iter().for_each(drop);
        }
    }

    fn once(&mut self, why: &'static str, game: Option<u32>) -> Option<&'static str> {
        let key = (why, game.filter(|_| why == UNAVAILABLE));
        if self.shown.contains(&key) {
            return None;
        }
        self.shown.push(key);
        eprintln!("nightjar: Steam layout: {why}");
        Some(tr(why))
    }

    /// Follows the state of this pass. Returns what the player should read.
    fn follow(
        &mut self,
        now: Now,
        single: bool,
        no_game: bool,
        dir: &Path,
        at: Instant,
    ) -> Option<&'static str> {
        let state = (now, single, no_game);
        if self.told.replace(state) != Some(state) {
            let launched = *self
                .launched
                .get_or_insert_with(crate::gamepad::launched_in_steam);
            self.pending = missing(now, single, launched)
                .filter(|_| !no_game)
                .map(|why| (at + Duration::from_secs(5), why));
            if now.on && (now.place == Place::Stream || single) {
                eprintln!(
                    "nightjar: Steam layout: focus={:?}, app ID={:?}, PC reported no game={no_game}, Steam Input pad={}, launched by Steam={launched}, single stream with controllers={single}",
                    now.place, now.game, now.steam_pad
                );
                if now.place == Place::Stream
                    && now.game.is_some()
                    && self.pending.is_none()
                    && self.worker.is_none()
                {
                    self.worker = start(dir);
                    if self.worker.is_none() {
                        return self.once(UNAVAILABLE, now.game);
                    }
                }
            }
            if let Some((tell, _)) = &self.worker
                && tell.send(now).is_err()
            {
                self.worker = None;
                eprintln!("nightjar: Steam layout: worker stopped");
                if now.on && now.place == Place::Stream && now.game.is_some() {
                    return self.once(UNAVAILABLE, now.game);
                }
            }
        }
        if self.pending.is_some_and(|(due, _)| at >= due) {
            let (_, why) = self.pending.take()?;
            return self.once(why, now.game);
        }
        if !now.on || now.place != Place::Stream {
            return None;
        }
        let outcome = self.worker.as_ref()?.1.try_recv().ok()?;
        let (Outcome::Unavailable(app) | Outcome::NoButtons(app) | Outcome::Unknown(app)) = outcome;
        if now.game != Some(app) {
            return None;
        }
        self.once(notice(outcome), now.game)
    }
}

fn start(dir: &Path) -> Option<(Sender<Now>, Receiver<Outcome>)> {
    let (tell, messages) = channel();
    let (say, notices) = channel();
    let record = dir.join(RECORD);
    std::thread::Builder::new()
        .name("steam-layout".into())
        .spawn(move || {
            let guards = Box::new(start_guard);
            let own = own();
            #[cfg(target_os = "linux")]
            eprintln!(
                "nightjar: Steam layout: Linux steam.pipe, Flatpak={}, Gamescope={}, shortcut ID={own:?}",
                Path::new("/.flatpak-info").exists(), gamescope()
            );
            Worker::new(Steam::here(), record, own, guards).run(&messages, &say);
        })
        .inspect_err(|e| eprintln!("nightjar: Steam layout: worker did not start: {e}"))
        .ok()?;
    Some((tell, notices))
}

/// Gives back what an earlier Nightjar left behind. As good as always there is nothing, and then
/// nothing runs and nothing of Steam's is read.
pub(crate) fn mend(dir: &Path) {
    let record = dir.join(RECORD);
    if !record.exists() {
        return;
    }
    let Some(mut kept) = Kept::take(&record).filter(|kept| kept.record.held.is_some()) else {
        return;
    };
    let mending = move || {
        let mut steam = Steam::here();
        let (forced, own) = (steam.forced_now(), own());
        let place = own.map_or_else(behind, |_| Place::Nightjar);
        kept.give_back(&mut steam, forced, place, own);
    };
    if let Err(e) = std::thread::Builder::new()
        .name("steam-layout".into())
        .spawn(mending)
    {
        eprintln!("nightjar: Steam may still use the last game's controller layout: {e}");
    }
}

/// Runs the second Nightjar, if this is one. True when it is, and it has done its work.
pub(crate) fn guard_requested() -> bool {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(OsStr::new(GUARD)) {
        return false;
    }
    // Linux and macOS: Steam ends a game with all it started, and this has to outlive the first
    // Nightjar.
    #[cfg(unix)]
    for signal in [libc::SIGHUP, libc::SIGINT, libc::SIGTERM] {
        // SAFETY: before any other thread, and no handler of ours runs.
        unsafe { libc::signal(signal, libc::SIG_IGN) };
    }
    if let Some(record) = args.next() {
        let place = args.next().map_or(Place::Desktop, |_| Place::SteamMenu);
        let first = io::stdin().lock();
        guard(first, record.as_ref(), place, &mut Steam::here());
    }
    true
}

/// Waits until `first`, the other Nightjar's end of the pipe, closes, however that one ended.
fn guard(mut first: impl Read, record: &Path, place: Place, steam: &mut Steam) {
    let _ = io::copy(&mut first, &mut io::sink());
    // The lock may go a moment after the pipe. If it stays, another window has it by now, and a
    // second Nightjar of its own.
    for _ in 0..20 {
        if let Some(mut kept) = Kept::take(record) {
            // Not by Steam's log, which may not have the last number yet.
            return kept.give_back(steam, None, place, None);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Starts the second Nightjar, which waits for the end of what this returns.
fn start_guard(record: &Path) -> io::Result<PipeWriter> {
    let (waits, pipe) = io::pipe()?;
    let program = std::env::current_exe()?;
    let mut args = vec![OsString::from(GUARD), record.into()];
    args.extend(gamescope().then(|| "game-mode".into()));
    #[cfg(target_os = "linux")]
    if Path::new("/.flatpak-info").exists() {
        return start_outside(&program, &args, waits).map(|()| pipe);
    }
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(waits)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0);
    }
    let mut second = command.spawn()?;
    // Only so that nothing of it stays in the system's list once it has ended.
    let _ = std::thread::Builder::new().spawn(move || second.wait());
    Ok(pipe)
}

/// Starts it in a sandbox of its own, as an app may ask of Flatpak. A sandbox that is ended by force
/// takes everything in it along.
#[cfg(target_os = "linux")]
fn start_outside(program: &Path, args: &[OsString], waits: io::PipeReader) -> io::Result<()> {
    use std::collections::HashMap;
    use std::os::{fd::OwnedFd, unix::ffi::OsStrExt};
    use zbus::zvariant::{Fd, Value};

    let text = |text: &OsStr| [text.as_bytes(), b"\0"].concat();
    let command: Vec<Vec<u8>> = std::iter::once(program.as_os_str())
        .chain(args.iter().map(OsString::as_os_str))
        .map(text)
        .collect();
    let folder = text(OsStr::new("/"));
    let files = HashMap::from([(0u32, Fd::from(OwnedFd::from(waits)))]);
    let environment = HashMap::<&str, &str>::new();
    let options = HashMap::<&str, Value<'_>>::new();
    zbus::blocking::connection::Builder::session()
        .and_then(|bus| bus.method_timeout(Duration::from_secs(3)).build())
        .and_then(|bus| {
            bus.call_method(
                Some("org.freedesktop.portal.Flatpak"),
                "/org/freedesktop/portal/Flatpak",
                Some("org.freedesktop.portal.Flatpak"),
                "Spawn",
                &(folder, command, files, environment, 0u32, options),
            )
        })
        .map(drop)
        .map_err(io::Error::other)
}

/// What the controller is for without Nightjar.
fn behind() -> Place {
    if gamescope() {
        Place::SteamMenu
    } else {
        Place::Desktop
    }
}

impl App {
    /// Tells Steam whose layout to use, on every pass.
    pub(crate) fn follow_steam_layout(&mut self) {
        let streaming = self.streaming.as_ref().map(|(streaming, _)| streaming);
        let game = streaming.and_then(crate::stream::Streaming::steam_game);
        let single = self.split.is_none()
            && streaming.is_some_and(crate::stream::Streaming::sends_controllers);
        let now = Now {
            // Between two streams nobody turned it off.
            on: streaming.is_none_or(|s| s.settings.steam_game_layout),
            place: if overlay::has_controllers() {
                Place::SteamMenu
            } else if !self.controllers_focused() {
                behind()
            } else if streaming.is_some() {
                Place::Stream
            } else {
                Place::Nightjar
            },
            // Two games at once have no layout in common.
            game: game.flatten().filter(|_| single),
            steam_pad: self.pads.has_steam_virtual(),
        };
        let notice = self.steam_layout.follow(
            now,
            single,
            game == Some(None),
            self.store.dir(),
            Instant::now(),
        );
        if let Some((notice, (streaming, _))) = notice.zip(self.streaming.as_mut()) {
            streaming.add_toast(notice);
        }
    }
}

/// The [`Record`] on the disk, while this window has it.
struct Kept {
    file: File,
    record: Record,
}

impl Kept {
    /// None while another window of Nightjar has it, or without a place to write.
    fn take(path: &Path) -> Option<Self> {
        let mut file = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)
            .ok()?;
        file.try_lock().ok()?;
        let mut text = String::new();
        let _ = file.read_to_string(&mut text);
        let record = serde_json::from_str(&text).unwrap_or_default();
        Some(Self { file, record })
    }

    fn save(&mut self) {
        let written = serde_json::to_vec(&self.record)
            .map_err(io::Error::from)
            .and_then(|text| {
                self.file.seek(SeekFrom::Start(0))?;
                self.file.set_len(0)?;
                self.file.write_all(&text)
            });
        if let Err(e) = written {
            eprintln!("nightjar: Steam's controller layout is not noted: {e}");
        }
    }

    /// Gives back what the Nightjar before held. `forced` is what Steam's log says.
    fn give_back(
        &mut self,
        steam: &mut Steam,
        forced: Option<u32>,
        place: Place,
        own: Option<u32>,
    ) {
        let left = self.record.left_over(forced, place, own);
        if !left.is_empty() {
            eprintln!("nightjar: Steam chooses the controller layout again after Nightjar's end");
        }
        for app in left {
            if !steam.name(app) && app == 0 {
                // Leave the note for the next start.
                return;
            }
        }
        if self.record.held.take().is_some() {
            self.save();
        }
    }
}

type StartGuard = Box<dyn FnMut(&Path) -> io::Result<PipeWriter> + Send>;

struct Worker {
    steam: Steam,
    path: PathBuf,
    own: Option<u32>,
    start_guard: StartGuard,
    layout: Layout,
    now: Now,
    /// While the stream is in front, so that another window may have its turn. Goes before the
    /// guard, which needs the lock.
    kept: Option<Kept>,
    /// From a stream's first game until the end of the stream.
    guard: Option<PipeWriter>,
    waiting_for_lock: bool,
}

impl Worker {
    fn new(steam: Steam, path: PathBuf, own: Option<u32>, start_guard: StartGuard) -> Self {
        Self {
            steam,
            path,
            own,
            start_guard,
            layout: Layout::new(own),
            now: Now::default(),
            kept: None,
            guard: None,
            waiting_for_lock: false,
        }
    }

    fn run(mut self, messages: &Receiver<Now>, say: &Sender<Outcome>) {
        loop {
            let message = if self.layout.waits() {
                messages.recv_timeout(TICK)
            } else if self.layout.held().is_some() || self.wanted().is_some() && self.kept.is_none()
            {
                messages.recv_timeout(WATCH)
            } else {
                messages.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            match message {
                Ok(now) => self.now = now,
                Err(RecvTimeoutError::Timeout) => {}
                // Nightjar quits, and the second one does the rest.
                Err(RecvTimeoutError::Disconnected) => return,
            }
            for outcome in self.pass(Instant::now()) {
                let _ = say.send(outcome);
            }
        }
    }

    /// The game whose layout may be of use right now.
    fn wanted(&self) -> Option<u32> {
        let Now {
            on,
            place,
            game,
            steam_pad,
        } = self.now;
        game.filter(|_| on && steam_pad && place == Place::Stream)
    }

    fn pass(&mut self, at: Instant) -> Vec<Outcome> {
        // First what Steam wrote: a number that another program named since stays.
        let foreign = self.layout.foreign();
        let mut outcomes = self.read_log();
        if let Some(app) = self.wanted().filter(|app| self.layout.held() != Some(*app)) {
            outcomes.extend(self.prepare(app));
        }
        if !foreign
            && self.layout.foreign()
            && let Some(app) = self.wanted()
        {
            eprintln!("nightjar: Steam layout: another program controls Steam Input");
            outcomes.push(Outcome::Unavailable(app));
        }
        let mut now = self.now;
        // Another window of Nightjar has Steam's ear.
        now.on &= self.kept.is_some();
        let links = self.layout.update(now, at);
        self.name(&links);
        let (links, outcome) = self.layout.overdue(at);
        self.name(&links);
        if let Some(outcome) = outcome {
            eprintln!(
                "nightjar: Steam layout: no matching layout in controller_ui.txt ({outcome:?})"
            );
            outcomes.push(outcome);
        }
        self.note_held();
        if self.layout.held().is_none() {
            if self.wanted().is_none() {
                self.kept = None;
                self.waiting_for_lock = false;
            }
            if self.now.game.is_none() || !self.now.on {
                self.guard = None;
            }
        }
        outcomes
    }

    fn read_log(&mut self) -> Vec<Outcome> {
        let mut outcomes = Vec::new();
        if self.kept.is_none() {
            return outcomes;
        }
        for line in self.steam.new_lines() {
            match read_line(&line) {
                Some(Line::Forced(app)) => {
                    eprintln!("nightjar: Steam layout: Steam forced app ID={app}");
                    self.layout.forced(app);
                }
                Some(Line::Loaded { app, file }) if self.layout.held() == Some(app) => {
                    let sends = self.steam.sends_input(file);
                    eprintln!(
                        "nightjar: Steam layout: Steam loaded app ID={app}, sends input={sends:?}"
                    );
                    let (links, outcome) = self.layout.loaded(app, sends);
                    if let Some(sends) = sends {
                        self.remember(app, file, sends);
                    }
                    self.name(&links);
                    outcomes.extend(outcome);
                }
                Some(Line::Loaded { app, .. }) if self.layout.held().is_some() => {
                    eprintln!("nightjar: Steam layout: Steam loaded a different app ID={app}");
                }
                Some(Line::Chosen) if self.layout.held().is_some() => {
                    eprintln!("nightjar: Steam layout: Steam chose its own layout");
                }
                _ => {}
            }
        }
        outcomes
    }

    /// Before Steam is told of `app`: the record for this window, with what it knows of the game,
    /// and a second Nightjar. Without that one nobody might give Steam its choice back.
    fn prepare(&mut self, app: u32) -> Option<Outcome> {
        if self.kept.is_none() {
            let Some(mut kept) = Kept::take(&self.path) else {
                if std::mem::replace(&mut self.waiting_for_lock, true) {
                    return None;
                }
                eprintln!("nightjar: Steam layout: record busy or inaccessible, waiting");
                return Some(Outcome::Unavailable(app));
            };
            self.waiting_for_lock = false;
            eprintln!(
                "nightjar: Steam layout: controller_ui.txt readable={}",
                self.steam.log().is_some()
            );
            let forced = self.steam.forced_now();
            if let Some(other) = forced.filter(|app| kept.record.held != Some(*app)) {
                self.layout.forced(other);
            }
            kept.give_back(&mut self.steam, forced, self.now.place, self.own);
            // What Steam wrote before is not about this game.
            self.steam.skip_log();
            self.kept = Some(kept);
        }
        if self.layout.foreign() || self.layout.refuses(app) {
            return None;
        }
        let record = &self.kept.as_ref()?.record;
        if record.refuses(app, |file| self.steam.state(file)) {
            self.layout.refuse(app);
            eprintln!(
                "nightjar: Steam layout: cached layout for app ID={app} has no gamepad buttons"
            );
            return Some(Outcome::NoButtons(app));
        }
        if self
            .guard
            .as_mut()
            .is_none_or(|pipe| pipe.write_all(b".").is_err())
        {
            // There was none yet, or somebody ended it.
            match (self.start_guard)(&self.path) {
                Ok(guard) => {
                    eprintln!("nightjar: Steam layout: started recovery process");
                    self.guard = Some(guard);
                }
                Err(e) => {
                    eprintln!(
                        "nightjar: Steam layout: could not start the process to restore the layout: {e}"
                    );
                    self.layout.refuse(app);
                    return Some(Outcome::Unavailable(app));
                }
            }
        }
        None
    }

    fn name(&mut self, links: &[u32]) {
        if links.is_empty() {
            return;
        }
        // Before Steam has it. Its end is noted once Steam chooses again.
        if self.layout.held().is_some() {
            self.note_held();
        }
        for app in links {
            if !self.steam.name(*app) && *app == 0 {
                // The reset failed. Release the lock before waking the guard so it can retry.
                self.kept = None;
                self.guard = None;
            }
        }
        // On Windows a link takes a second.
        self.layout.asked(Instant::now());
    }

    fn note_held(&mut self) {
        let held = self.layout.held();
        if let Some(kept) = self.kept.as_mut().filter(|kept| kept.record.held != held) {
            kept.record.held = held;
            kept.save();
        }
    }

    /// Keeps a game's layout without buttons in mind until the player chooses another one.
    fn remember(&mut self, app: u32, file: &str, sends: bool) {
        let Some(kept) = &mut self.kept else {
            return;
        };
        let known = &mut kept.record.no_buttons;
        let new = (!sends).then(|| (file.to_owned(), self.steam.state(file)));
        let old = match new.clone() {
            Some(found) => known.insert(app, found),
            None => known.remove(&app),
        };
        if old != new {
            kept.save();
        }
    }
}

fn notice(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Unavailable(_) => UNAVAILABLE,
        Outcome::NoButtons(_) => en(
            "This game's Steam layout has no gamepad buttons, so Nightjar's layout stays on. Choose a gamepad layout for the game in Steam to use it here.",
        ),
        Outcome::Unknown(_) => {
            en("Steam didn't load this game's controller layout, so Nightjar's layout stays on.")
        }
    }
}

/// The Steam of this device.
struct Steam {
    root: Option<PathBuf>,
    link: Box<dyn FnMut(u32) -> io::Result<()> + Send>,
    /// Where the unread part of its log begins, and a line it has not finished.
    read_to: u64,
    rest: Vec<u8>,
}

impl Steam {
    fn here() -> Self {
        Self::at(root(), Box::new(follow_link))
    }

    fn at(root: Option<PathBuf>, link: Box<dyn FnMut(u32) -> io::Result<()> + Send>) -> Self {
        Self {
            root,
            link,
            read_to: 0,
            rest: Vec::new(),
        }
    }

    fn name(&mut self, app: u32) -> bool {
        match (self.link)(app) {
            Ok(()) => {
                eprintln!("nightjar: Steam layout: sent forceinputappid/{app}");
                true
            }
            Err(e) => {
                eprintln!("nightjar: Steam layout: failed to send forceinputappid/{app}: {e}");
                false
            }
        }
    }

    fn log(&self) -> Option<File> {
        File::open(self.root.as_ref()?.join("logs").join("controller_ui.txt")).ok()
    }

    /// [`still_forced`] of its log.
    fn forced_now(&self) -> Option<u32> {
        let mut log = self.log()?;
        let length = log.metadata().ok()?.len();
        log.seek(SeekFrom::Start(length.saturating_sub(TAIL)))
            .ok()?;
        let mut text = Vec::new();
        log.take(TAIL).read_to_end(&mut text).ok()?;
        still_forced(&String::from_utf8_lossy(&text))
    }

    /// Only what Steam writes from here on counts.
    fn skip_log(&mut self) {
        let length = self.log().and_then(|log| log.metadata().ok());
        self.read_to = length.map_or(0, |meta| meta.len());
        self.rest.clear();
    }

    /// The whole lines that Steam wrote since the last look.
    fn new_lines(&mut self) -> VecDeque<String> {
        let mut lines = VecDeque::new();
        let Some(mut log) = self.log() else {
            return lines;
        };
        let length = log.metadata().map_or(0, |meta| meta.len());
        if length < self.read_to {
            // Steam began a new log.
            self.read_to = 0;
            self.rest.clear();
        }
        if length == self.read_to || log.seek(SeekFrom::Start(self.read_to)).is_err() {
            return lines;
        }
        let read = log
            .take(MAX_LAYOUT)
            .read_to_end(&mut self.rest)
            .unwrap_or_default();
        self.read_to += read as u64;
        while let Some(end) = self.rest.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.rest.drain(..=end).collect();
            lines.push_back(String::from_utf8_lossy(&line).trim_end().to_owned());
        }
        lines
    }

    /// A file from the log. Steam names its own by their place in its folder.
    fn file(&self, name: &str) -> Option<PathBuf> {
        Some(self.root.as_ref()?.join(name))
    }

    /// [`sends_input`] of a layout file. One that is out of reach is taken as it is, since Steam says
    /// that it loaded it: in a Flatpak those are the layouts in the player's own Steam folder.
    fn sends_input(&self, name: &str) -> Option<bool> {
        let Some(file) = self.file(name).and_then(|path| File::open(path).ok()) else {
            eprintln!("nightjar: Steam layout: layout file inaccessible, relying on Steam's log");
            return Some(true);
        };
        let mut text = Vec::new();
        file.take(MAX_LAYOUT).read_to_end(&mut text).ok()?;
        sends_input(&String::from_utf8_lossy(&text))
    }

    /// When this layout and the players' choices of layouts were last written: another state is
    /// worth another try.
    fn state(&self, name: &str) -> String {
        let choices = self.root.iter().flat_map(|root| {
            let users = root.join("steamapps/common/Steam Controller Configs");
            let users = std::fs::read_dir(users).into_iter().flatten().flatten();
            users.flat_map(|user| {
                let files = std::fs::read_dir(user.path().join("config"));
                files.into_iter().flatten().flatten().filter_map(|file| {
                    let name = file.file_name();
                    name.to_string_lossy()
                        .starts_with("configset_")
                        .then(|| file.path())
                })
            })
        });
        let written = |path: PathBuf| {
            let meta = std::fs::metadata(path).ok()?;
            let at = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            Some(format!("{}.{}", at.as_millis(), meta.len()))
        };
        let mut state: Vec<String> = self
            .file(name)
            .into_iter()
            .chain(choices)
            .filter_map(written)
            .collect();
        state.sort_unstable();
        state.join(" ")
    }
}

#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
const LINK: &str = "steam://forceinputappid/";

/// Steam's folder, whose log says which layout it loaded.
#[cfg(target_os = "linux")]
fn root() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    [".local/share/Steam", ".steam/steam", ".steam/root"]
        .into_iter()
        .map(|dir| home.join(dir))
        .find(|dir| dir.join("logs").is_dir())
}

/// What Steam's own command writes for a link while Steam runs. That command would start a Steam
/// that doesn't.
#[cfg(target_os = "linux")]
fn follow_link(app: u32) -> io::Result<()> {
    let home = std::env::var_os("HOME").ok_or(io::ErrorKind::NotFound)?;
    write_link(&Path::new(&home).join(".steam/steam.pipe"), app)
}

#[cfg(target_os = "linux")]
fn write_link(pipe: &Path, app: u32) -> io::Result<()> {
    use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
    // Fails at once when no Steam reads.
    let mut pipe = File::options()
        .write(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(pipe)?;
    if !pipe.metadata()?.file_type().is_fifo() {
        return Err(io::Error::other("Steam's pipe is an ordinary file"));
    }
    pipe.write_all(format!("'steam' '{LINK}{app}'\n").as_bytes())?;
    // One command for each time Steam reads.
    std::thread::sleep(Duration::from_millis(50));
    Ok(())
}

#[cfg(windows)]
fn root() -> Option<PathBuf> {
    steam_value(windows::core::w!("SteamPath"))
}

/// Asks Steam's own program, which hands the link to the Steam that runs.
#[cfg(windows)]
fn follow_link(app: u32) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    use windows::Win32::System::Threading::CREATE_NO_WINDOW;

    if !crate::gamepad::local_steam_running() {
        return Err(io::Error::other("Steam does not run"));
    }
    let steam = steam_value(windows::core::w!("SteamExe")).ok_or(io::ErrorKind::NotFound)?;
    Command::new(steam)
        .args(["-ifrunning", &format!("{LINK}{app}")])
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .and_then(wait_a_little)
}

/// A path that Steam notes for the player's own account.
#[cfg(windows)]
fn steam_value(name: windows::core::PCWSTR) -> Option<PathBuf> {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};

    let mut text = [0u16; 1024];
    let mut size = std::mem::size_of_val(&text) as u32;
    // SAFETY: NUL-terminated names, and a buffer of the size that is passed with it.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            windows::core::w!(r"Software\Valve\Steam"),
            name,
            RRF_RT_REG_SZ,
            None,
            Some(text.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    let end = text.iter().position(|unit| *unit == 0)?;
    let path = String::from_utf16(&text[..end]).ok()?;
    (status == ERROR_SUCCESS && !path.is_empty()).then(|| PathBuf::from(path))
}

#[cfg(target_os = "macos")]
fn root() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    Some(home.join("Library/Application Support/Steam"))
}

/// `open` hands the link to the Steam that runs, and `-g` leaves Nightjar in front. It has no way to
/// leave a Steam alone that ended since the look.
#[cfg(target_os = "macos")]
fn follow_link(app: u32) -> io::Result<()> {
    let runs = Command::new("/usr/bin/pgrep")
        .args(["-x", "steam_osx"])
        .stdout(Stdio::null())
        .status()?;
    if !runs.success() {
        return Err(io::Error::other("Steam does not run"));
    }
    Command::new("/usr/bin/open")
        .args(["-g", &format!("{LINK}{app}")])
        .spawn()
        .and_then(wait_a_little)?;
    // It is back before Steam has the link, and the next one must not come first.
    std::thread::sleep(Duration::from_millis(100));
    Ok(())
}

/// For programs that end in about a second unless something is wrong.
#[cfg(any(windows, target_os = "macos"))]
fn wait_a_little(mut child: std::process::Child) -> io::Result<()> {
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!(
                    "Steam link handler exited with {status}"
                )))
            };
        }
        if Instant::now() >= until {
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The iPhone, iPad and Apple TV have no Steam that could start Nightjar.
#[cfg(any(target_os = "ios", target_os = "tvos"))]
fn root() -> Option<PathBuf> {
    None
}

#[cfg(any(target_os = "ios", target_os = "tvos"))]
fn follow_link(_app: u32) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests;
