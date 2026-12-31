//! Windows: the screen's own HDR for an HDR stream. A screen that can show HDR and has it off in
//! Windows is switched on before the stream and back afterwards, and only what Nightjar switched is
//! switched back. What it switched is noted on disk first, so a crash or a power cut is made good
//! at the next start. Everything that waits for Windows runs on a worker; the calls themselves are
//! behind [`Screens`] (`windows.rs`), so the decisions are tested everywhere.

#[cfg(windows)]
pub mod windows;

use std::fs::{self, File, TryLockError};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

/// How long Windows may take to show a screen's changed HDR.
const CHANGE_WAIT: Duration = Duration::from_secs(4);
/// How long SDL may take to report the HDR a screen has, once Windows shows it.
const SEEN_WAIT: Duration = Duration::from_secs(3);
/// Windows gives a freshly switched screen its brightness values a moment after the mode. Longer
/// than [`REREAD_EVERY`], so SDL has read them once more when the stream starts.
const SETTLE: Duration = Duration::from_millis(300);
const REREAD_EVERY: Duration = Duration::from_millis(200);
/// A screen that is unplugged, or a locked PC that lets nobody switch it, is tried again.
const RETRY_EVERY: Duration = Duration::from_secs(10);
/// While the card of a failed or dropped stream offers to start again, HDR stays this long, so
/// that another try does not switch the screen twice.
const KEPT_FOR_RETRY: Duration = Duration::from_secs(10);
/// A mode change can show HDR off in passing: only what still is off then was the player.
const PLAYER_CHANGED_AFTER: Duration = Duration::from_millis(1500);
/// How long leaving Nightjar waits for the screen.
const LEAVE_WAIT: Duration = Duration::from_secs(6);

/// One screen's HDR as Windows reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScreenHdr {
    pub supported: bool,
    /// Windows keeps it off: a system policy, or saving power on battery.
    pub by_policy: bool,
    /// Shown now. Wide-gamut SDR (automatic color management) is not.
    pub on: bool,
    /// The "Use HDR" switch, which can be on while Windows shows SDR.
    pub asked: bool,
}

/// What this needs of Windows. A screen is named by its device path, which outlives restarts; it
/// goes into the note on disk and never into the log.
pub trait Screens: Send + Sync {
    /// None: the screen is not connected.
    fn state(&self, screen: &str) -> Result<Option<ScreenHdr>, String>;
    fn set(&self, screen: &str, on: bool) -> Result<(), String>;
    fn remote_session(&self) -> bool;
    fn on_battery(&self) -> bool;
    /// Lets time pass between two looks.
    fn pause(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// Why the screen stays without HDR.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    NoHdr,
    Policy,
    RemoteDesktop,
    /// Windows did not follow, and runs on battery, where it can be set to keep HDR off.
    Battery,
    /// Windows did not follow; with what it said, for the log.
    NotChanged(String),
}

impl Refusal {
    /// For the log.
    pub fn says(&self) -> String {
        match self {
            Self::NoHdr => "Windows reports no HDR support for this screen".to_owned(),
            Self::Policy => "a system policy keeps HDR off on this screen".to_owned(),
            Self::RemoteDesktop => "a Remote Desktop session has no HDR".to_owned(),
            Self::Battery => "Windows did not switch HDR on, and this PC runs on battery".to_owned(),
            Self::NotChanged(why) => format!("Windows did not switch HDR on: {why}"),
        }
    }
}

/// The screens Nightjar switched on, a file each, and who streams on them. Several Nightjar windows
/// share the folder: each holds a shared lock on a screen's lock file while it streams there, and
/// only who gets the lock alone switches back, so the last one does. The system drops the locks of
/// a process that is gone. Who looks at a screen's state to change it holds [`Self::change`].
#[derive(Clone, Debug)]
struct Notes {
    dir: PathBuf,
}

impl Notes {
    fn path(&self, screen: &str, kind: &str) -> PathBuf {
        let digest = Sha256::digest(screen.to_lowercase().as_bytes());
        let name: String = digest.iter().take(8).map(|byte| format!("{byte:02x}")).collect();
        self.dir.join(format!("{name}.{kind}"))
    }

    fn open(&self, path: PathBuf) -> io::Result<File> {
        fs::create_dir_all(&self.dir)?;
        File::options().read(true).write(true).create(true).truncate(false).open(path)
    }

    fn lock_file(&self, screen: &str) -> io::Result<File> {
        self.open(self.path(screen, "lock"))
    }

    /// One change at a time over all Nightjar windows, until the file is dropped: nobody sees a
    /// screen halfway through another's switch, or its note without the switch.
    fn change(&self) -> io::Result<File> {
        let file = self.open(self.dir.join("change.lock"))?;
        file.lock()?;
        Ok(file)
    }

    /// Streams on `screen` from now on, until the file is dropped.
    fn hold(&self, screen: &str) -> io::Result<File> {
        let file = self.lock_file(screen)?;
        file.lock_shared()?;
        Ok(file)
    }

    /// Nobody streams on `screen`, and nobody starts to while the file is kept. None: somebody does.
    fn alone(&self, screen: &str) -> io::Result<Option<File>> {
        let file = self.lock_file(screen)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    /// On the disk before the screen changes, and whole from the first moment: [`Self::all`] of
    /// another window takes a half-written note for a torn one.
    fn write(&self, screen: &str) -> io::Result<()> {
        let part = self.path(screen, "tmp");
        let mut file = File::create(&part)?;
        file.write_all(screen.as_bytes())?;
        file.sync_all()?;
        fs::rename(part, self.path(screen, "note"))
    }

    fn has(&self, screen: &str) -> bool {
        self.path(screen, "note").exists()
    }

    fn remove(&self, screen: &str) {
        if let Err(error) = fs::remove_file(self.path(screen, "note"))
            && error.kind() != io::ErrorKind::NotFound
        {
            eprintln!("nightjar: HDR switch: the note of a switched screen could not be removed: {error}");
        }
    }

    /// The screens noted. A note cut short by a power cut names no screen and goes.
    fn all(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(&self.dir) else { return Vec::new() };
        let mut screens = Vec::new();
        for path in entries.flatten().map(|entry| entry.path()) {
            if path.extension().is_none_or(|extension| extension != "note") {
                continue;
            }
            match fs::read_to_string(&path) {
                Ok(screen) if self.path(&screen, "note") == path => screens.push(screen),
                Ok(_) => drop(fs::remove_file(&path)),
                Err(error) => eprintln!("nightjar: HDR switch: a note could not be read: {error}"),
            }
        }
        screens
    }
}

/// A screen this process streams on in HDR.
struct Held {
    screen: String,
    _in_use: File,
}

/// Looks at `screen` until `done` says so, for at most [`CHANGE_WAIT`]. The last state seen.
fn wait_for(screens: &dyn Screens, screen: &str, done: impl Fn(&ScreenHdr) -> bool) -> (bool, Option<ScreenHdr>) {
    const LOOK: Duration = Duration::from_millis(50);
    let mut seen = None;
    for _ in 0..CHANGE_WAIT.as_millis() / LOOK.as_millis() {
        // A mode change can make the query fail in passing.
        if let Ok(Some(state)) = screens.state(screen) {
            seen = Some(state);
            if done(&state) {
                return (true, seen);
            }
        }
        screens.pause(LOOK);
    }
    (false, seen)
}

fn turn_on(screens: &dyn Screens, notes: &Notes, screen: String) -> Result<Held, Refusal> {
    let unkept = |error: io::Error| Refusal::NotChanged(format!("it could not be noted for the way back: {error}"));
    let _change = notes.change().map_err(unkept)?;
    let in_use = notes.hold(&screen).map_err(unkept)?;
    let before = screens
        .state(&screen)
        .and_then(|state| state.ok_or_else(|| "the screen is gone".to_owned()))
        .map_err(Refusal::NotChanged)?;
    if before.on {
        return Ok(Held { screen, _in_use: in_use });
    }
    if screens.remote_session() {
        return Err(Refusal::RemoteDesktop);
    }
    if !before.supported {
        return Err(Refusal::NoHdr);
    }
    if before.by_policy {
        return Err(if screens.on_battery() { Refusal::Battery } else { Refusal::Policy });
    }
    let refused = |why: &str| {
        if screens.on_battery() { Refusal::Battery } else { Refusal::NotChanged(why.to_owned()) }
    };
    if before.asked {
        // The player's own switch is on and Windows shows SDR: nothing here to switch, or to undo.
        return Err(refused("\"Use HDR\" is on, and Windows shows SDR"));
    }
    notes.write(&screen).map_err(unkept)?;
    if let Err(error) = screens.set(&screen, true) {
        notes.remove(&screen);
        return Err(refused(&error));
    }
    let (on, seen) = wait_for(screens, &screen, |state| state.on);
    if on {
        eprintln!("nightjar: HDR switch: the screen's HDR is on for this stream, and goes off again after it");
        return Ok(Held { screen, _in_use: in_use });
    }
    // No request stays behind that Windows might follow later.
    if seen.is_some_and(|state| !state.asked) || screens.set(&screen, false).is_ok() {
        notes.remove(&screen);
    }
    Err(refused("the screen stayed in SDR"))
}

#[derive(Debug, PartialEq, Eq)]
enum PutBack {
    /// Not Nightjar's doing.
    NotNoted,
    /// Another Nightjar window streams there: it switches back.
    InUse,
    Done,
    /// The player switched HDR off meanwhile.
    PlayersNow,
    /// Not connected: the note waits for it.
    Away,
    /// The note stays for the next start.
    Failed(String),
}

fn put_back(screens: &dyn Screens, notes: &Notes, screen: &str) -> PutBack {
    let _change = match notes.change() {
        Ok(change) => change,
        Err(error) => return PutBack::Failed(error.to_string()),
    };
    let _alone = match notes.alone(screen) {
        Ok(Some(alone)) => alone,
        Ok(None) => return PutBack::InUse,
        Err(error) => return PutBack::Failed(error.to_string()),
    };
    if !notes.has(screen) {
        return PutBack::NotNoted;
    }
    let state = match screens.state(screen) {
        Ok(Some(state)) => state,
        Ok(None) => return PutBack::Away,
        Err(error) => return PutBack::Failed(error),
    };
    if !state.asked {
        notes.remove(screen);
        return PutBack::PlayersNow;
    }
    if let Err(error) = screens.set(screen, false) {
        return PutBack::Failed(error);
    }
    // The note goes with the request, not with the picture: leaving in between must not leave a
    // note behind that later takes the player's own HDR for Nightjar's.
    if !wait_for(screens, screen, |state| !state.asked).0 {
        return PutBack::Failed("the screen stayed in HDR".to_owned());
    }
    notes.remove(screen);
    wait_for(screens, screen, |state| !state.on);
    PutBack::Done
}

/// What putting back came to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Undone {
    /// A screen went back to SDR.
    any: bool,
    /// A screen is still to do.
    left: bool,
}

/// `again`: a try that found the same before says nothing new.
fn put_all_back(screens: &dyn Screens, notes: &Notes, again: bool) -> Undone {
    let mut undone = Undone::default();
    for screen in notes.all() {
        let result = put_back(screens, notes, &screen);
        undone.any |= result == PutBack::Done;
        undone.left |= matches!(result, PutBack::Away | PutBack::Failed(_));
        match result {
            PutBack::NotNoted => {}
            PutBack::Done => eprintln!("nightjar: HDR switch: the screen's HDR is off again, as before the stream"),
            PutBack::PlayersNow => eprintln!("nightjar: HDR switch: HDR was switched off by hand meanwhile, nothing to put back"),
            _ if again => {}
            PutBack::InUse => eprintln!("nightjar: HDR switch: the screen's HDR stays on, another Nightjar window streams there"),
            PutBack::Away => eprintln!("nightjar: HDR switch: the screen is not connected, its HDR is put back once it is"),
            PutBack::Failed(why) => eprintln!("nightjar: HDR switch: the screen's HDR could not be put back yet, Nightjar keeps trying: {why}"),
        }
    }
    undone
}

/// What the window shows of its screen's HDR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seen {
    /// DXGI has the screen in SDR.
    Sdr,
    /// In HDR, and SDL does not say so, or the peak is not above the SDR white. The values can still
    /// be coming; some screens never have better ones (`handheld::ScreenLevels`).
    Hdr,
    /// In HDR, with SDL's report and brightness above the SDR white.
    Lit,
}

/// What a stream's start does now.
#[derive(Debug, PartialEq, Eq)]
pub enum Start {
    Go,
    /// Come back with the next frame. `reread`: SDL should read its displays again first.
    Wait { reread: bool },
    Refused(Refusal),
}

enum Phase {
    Idle,
    TurningOn(Receiver<Result<Held, Refusal>>),
    /// `lit`: since when the window shows the screen's HDR. `seen`: long enough, the stream started.
    Held { held: Held, since: Instant, lit: Option<Instant>, seen: bool },
    /// `late`: not right after its stream, so the player hears of it.
    PuttingBack { done: Receiver<Undone>, late: bool },
}

/// The screen's HDR over this process' streams.
pub struct HdrSwitch {
    screens: Arc<dyn Screens>,
    notes: Notes,
    wake: Arc<dyn Fn() + Send + Sync>,
    phase: Phase,
    /// Kept for the start it happened in ([`Self::new_start`]).
    refused: Option<Refusal>,
    /// The start changes the screen, rather than joining another window's change.
    switching: bool,
    reread_at: Option<Instant>,
    put_back_at: Option<Instant>,
    /// When to look for screens still to put back: at once for what an earlier run left behind.
    sweep_at: Option<Instant>,
    /// The sweep follows one that left a screen.
    again: bool,
    /// A screen was put back late ([`Self::take_late_notice`]).
    late_notice: bool,
    looking: Arc<AtomicBool>,
}

impl HdrSwitch {
    /// `dir`: where the notes are kept, for all of the player's Nightjar windows.
    pub fn new(dir: PathBuf, screens: Arc<dyn Screens>, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            screens,
            notes: Notes { dir },
            wake,
            phase: Phase::Idle,
            refused: None,
            switching: false,
            reread_at: None,
            put_back_at: None,
            sweep_at: Some(Instant::now()),
            again: false,
            late_notice: false,
            looking: Arc::default(),
        }
    }

    fn work<T: Send + 'static>(&self, run: impl FnOnce(&dyn Screens, &Notes) -> T + Send + 'static) -> Receiver<T> {
        let (sender, receiver) = channel();
        let (screens, notes, wake) = (self.screens.clone(), self.notes.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let _ = sender.send(run(&*screens, &notes));
            wake();
        });
        receiver
    }

    /// Takes a worker's answer.
    fn poll(&mut self, now: Instant) {
        match &self.phase {
            Phase::TurningOn(done) => match done.try_recv() {
                Ok(Ok(held)) => self.phase = Phase::Held { held, since: now, lit: None, seen: false },
                Ok(Err(refusal)) => {
                    self.refused = Some(refusal);
                    self.phase = Phase::Idle;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.refused = Some(Refusal::NotChanged("the worker stopped".to_owned()));
                    self.phase = Phase::Idle;
                }
            },
            Phase::PuttingBack { done, late } => {
                let undone = match done.try_recv() {
                    Err(TryRecvError::Empty) => return,
                    answer => answer.unwrap_or_default(),
                };
                self.late_notice |= *late && undone.any;
                self.again = undone.left;
                self.sweep_at = undone.left.then(|| now + RETRY_EVERY);
                self.phase = Phase::Idle;
            }
            Phase::Idle | Phase::Held { .. } => {}
        }
    }

    fn begin_put_back(&mut self, late: bool) {
        self.put_back_at = None;
        // The lock goes first: `put_back` wants it alone.
        self.phase = Phase::Idle;
        let again = late && self.again;
        self.phase = Phase::PuttingBack { done: self.work(move |screens, notes| put_all_back(screens, notes, again)), late };
    }

    /// Puts back what an earlier stream left, if it is time to look for that.
    fn sweep(&mut self, now: Instant) {
        if self.sweep_at.is_none_or(|at| now < at) {
            return;
        }
        self.sweep_at = None;
        if self.something_noted() {
            self.begin_put_back(true);
        }
    }

    /// Whether a screen was put back that an earlier stream had left in HDR: said once.
    pub fn take_late_notice(&mut self) -> bool {
        std::mem::take(&mut self.late_notice)
    }

    /// The player starts a stream: an earlier start's refusal is over.
    pub fn new_start(&mut self) {
        self.refused = None;
    }

    pub fn refusal(&self) -> Option<&Refusal> {
        self.refused.as_ref()
    }

    /// Whether a start waits for the screen it switches.
    pub fn turning_on(&self) -> bool {
        self.switching && matches!(self.phase, Phase::TurningOn(_) | Phase::Held { seen: false, .. })
    }

    /// Whether [`Self::step`] has something to do soon.
    pub fn busy(&self) -> bool {
        self.put_back_at.is_some() || !matches!(self.phase, Phase::Idle | Phase::Held { seen: true, .. })
    }

    /// An HDR stream starts on the screen `look` finds, with what Windows says of it. Asked again
    /// with each frame until it no longer says to wait. `shown`: what the window itself shows of
    /// that screen's HDR now. SDL's report alone does not say so: a window keeps the HDR of the
    /// screen it opened on.
    pub fn start(&mut self, look: impl FnOnce() -> Option<(String, ScreenHdr)>, shown: impl FnOnce() -> Seen, now: Instant) -> Start {
        self.poll(now);
        self.put_back_at = None;
        if let Some(refusal) = &self.refused {
            return Start::Refused(refusal.clone());
        }
        if matches!(self.phase, Phase::TurningOn(_) | Phase::PuttingBack { .. }) {
            return Start::Wait { reread: false };
        }
        let Some((screen, state)) = look() else { return Start::Go };
        if let Phase::Held { held, since, lit: lit_since, seen } = &mut self.phase {
            if held.screen != screen {
                // The window moved to another screen since: that one's turn, once this one is back.
                self.begin_put_back(false);
                return Start::Wait { reread: false };
            }
            if state.on {
                let shown = shown();
                *lit_since = if shown == Seen::Lit { lit_since.or(Some(now)) } else { None };
                if *seen && lit_since.is_some() || lit_since.is_some_and(|at| now.duration_since(at) >= SETTLE) {
                    *seen = true;
                    return Start::Go;
                }
                if lit_since.is_some() || now.duration_since(*since) < SEEN_WAIT {
                    let reread = self.reread_at.is_none_or(|at| now >= at);
                    if reread {
                        self.reread_at = Some(now + REREAD_EVERY);
                    }
                    return Start::Wait { reread };
                }
                if shown == Seen::Hdr {
                    // It names no better brightness: the stream starts with what there is.
                    *seen = true;
                    return Start::Go;
                }
                let refusal = Refusal::NotChanged("its picture stayed in SDR".to_owned());
                self.begin_put_back(false);
                self.refused = Some(refusal.clone());
                return Start::Refused(refusal);
            }
            // Switched off since the last stream: on again for this one.
            self.phase = Phase::Idle;
        } else if state.on && state.asked && !self.notes.has(&screen) {
            // The player's own HDR: nothing to switch, to wait for or to put back.
            return Start::Go;
        }
        // On and no longer asked for: another window is just switching it off, and it is on again
        // for this one after that.
        self.switching = !(state.on && state.asked);
        self.reread_at = None;
        self.phase = Phase::TurningOn(self.work(move |screens, notes| turn_on(screens, notes, screen)));
        Start::Wait { reread: false }
    }

    /// A stream starts that does not want the screen switched. True: it waits, what an earlier
    /// stream switched goes back first.
    pub fn start_without(&mut self, now: Instant) -> bool {
        self.poll(now);
        match self.phase {
            Phase::Held { .. } => self.begin_put_back(false),
            Phase::Idle => self.sweep(now),
            Phase::TurningOn(_) | Phase::PuttingBack { .. } => {}
        }
        !matches!(self.phase, Phase::Idle)
    }

    /// Between streams, with each frame of the launcher. `idle`: nothing streams, starts or
    /// reconnects. `may_retry`: a card offers to start the last stream again.
    pub fn step(&mut self, idle: bool, may_retry: bool, now: Instant) {
        self.poll(now);
        if !idle {
            self.put_back_at = None;
            return;
        }
        match self.phase {
            Phase::Held { .. } => {
                let at = *self.put_back_at.get_or_insert(now + KEPT_FOR_RETRY);
                if !may_retry || now >= at {
                    self.begin_put_back(false);
                }
            }
            Phase::Idle => self.sweep(now),
            Phase::TurningOn(_) | Phase::PuttingBack { .. } => {}
        }
    }

    /// SDL reports another HDR state while a screen is held: if the player switched it off, it is
    /// theirs from here on, whatever they do next.
    pub fn screen_changed(&self) {
        let Phase::Held { held, seen: true, .. } = &self.phase else { return };
        if self.looking.swap(true, Ordering::AcqRel) {
            return;
        }
        let screen = held.screen.clone();
        let (screens, notes, looking) = (self.screens.clone(), self.notes.clone(), self.looking.clone());
        std::thread::spawn(move || {
            screens.pause(PLAYER_CHANGED_AFTER);
            looking.store(false, Ordering::Release);
            let Ok(_change) = notes.change() else { return };
            if notes.has(&screen) && matches!(screens.state(&screen), Ok(Some(state)) if !state.asked) {
                notes.remove(&screen);
                eprintln!("nightjar: HDR switch: HDR was switched off by hand during the stream, it stays as the player leaves it");
            }
        });
    }

    /// Whether a screen is in HDR for any Nightjar window, or waits to go back.
    pub fn something_noted(&self) -> bool {
        !self.notes.all().is_empty()
    }

    /// Nightjar closes: every screen goes back before the process does, also one an earlier try left.
    pub fn finish(&mut self) {
        self.finish_within(LEAVE_WAIT);
    }

    /// `wait`: for the change under way, and again for the way back.
    fn finish_within(&mut self, wait: Duration) {
        match &self.phase {
            // Dropped with its lock; the note says what to put back.
            Phase::TurningOn(done) => drop(done.recv_timeout(wait)),
            Phase::PuttingBack { done, .. } => {
                // What it had to leave can go back by now: another window is gone, the PC unlocked.
                if done.recv_timeout(wait).is_err() || !self.something_noted() {
                    self.phase = Phase::Idle;
                    return;
                }
            }
            Phase::Idle if !self.something_noted() => return,
            Phase::Idle | Phase::Held { .. } => {}
        }
        self.begin_put_back(false);
        if let Phase::PuttingBack { done, .. } = &self.phase
            && done.recv_timeout(wait).is_err()
        {
            eprintln!("nightjar: HDR switch: the screen did not answer while leaving; the next start puts it back");
        }
        self.phase = Phase::Idle;
    }
}

#[cfg(test)]
mod tests;
