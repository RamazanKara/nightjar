//! TV game mode, for Nightjar Root: the TV shows Game picture and sound while a stream runs, with
//! motion smoothing and noise reduction off, and gets its own settings back when it ends.
//!
//! webOS lets only root change them. It keeps one picture mode per range (SDR, HDR, Dolby Vision,
//! and with ALLM each once more), takes a range's mode only while the TV shows that range, and keeps
//! the processing settings per picture mode. So only what is on the screen can be read, changed or
//! put back; the rest waits in the file.
//!
//! The file has every original before the TV hears of a change, so a TV or an app that is switched
//! off in the middle loses nothing. What goes back is only what the TV still has as Nightjar set it:
//! anything else is the player's own choice since.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::homebrew::{Tv, luna_send, run_each, word};
use crate::logf;

const GET: &str = "luna://com.webos.settingsservice/getSystemSettings";
const SET: &str = "luna://com.webos.settingsservice/setSystemSettings";
const FILE: &str = "game_mode_restore.json";

/// A picture range, its Game picture mode and whether it is HDR. webOS 6 and later have a range of
/// its own for a source that asks for low latency (ALLM), which NDL's game mode does a moment after
/// the stream started. It has a picture mode of its own, and shares the processing of each mode with
/// the range it is named after.
#[derive(Debug, PartialEq, Eq)]
pub struct Range {
    name: &'static str,
    game: &'static str,
    pub hdr: bool,
}

const RANGES: [Range; 6] = [
    range("sdr", "game", false),
    range("sdrALLM", "game", false),
    range("hdr", "hdrGame", true),
    range("hdrALLM", "hdrGame", true),
    range("dolbyHdr", "dolbyHdrGame", true),
    range("dolbyHdrALLM", "dolbyHdrGame", true),
];
/// Where the TV goes back to once no decoder plays.
const SDR: &Range = &RANGES[0];

impl Range {
    pub fn low_latency(&self) -> bool {
        self.name.ends_with("ALLM")
    }
}

const fn range(name: &'static str, game: &'static str, hdr: bool) -> Range {
    Range { name, game, hdr }
}

/// What delays the picture or changes it between two frames, also inside Game picture mode. A TV
/// leaves out of its answer what it doesn't have (TruMotion's name differs between webOS versions,
/// OLED Motion is for OLEDs), and nobody touches those.
const PROCESSING: [&str; 7] = [
    "truMotionMode",
    "motionProOLED",
    "motionPro",
    "noiseReduction",
    "mpegNoiseReduction",
    "smoothGradation",
    "realCinema",
];
const OFF: &str = "off";
const GAME_SOUND: &str = "game";
/// The sound's name in [`GameMode::done`], beside those of ranges and picture modes.
const SOUND: &str = "sound";

/// What a command prints that found the TV in another range or mode and left it alone.
const SKIPPED: &str = r#"{"skipped":true}"#;

/// How long a change without an answer may still happen.
const DOUBT: Duration = Duration::from_secs(30);

/// The TV's own settings, for what Nightjar changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Saved {
    /// Picture mode by range.
    modes: BTreeMap<String, String>,
    /// Processing settings by the Game picture mode they belong to.
    processing: BTreeMap<String, BTreeMap<String, String>>,
    sound: Option<String>,
    /// The player said yes to putting back what an interrupted stream left, also where that has to
    /// wait for a stream that shows its range.
    agreed: bool,
}

impl Saved {
    fn is_empty(&self) -> bool {
        self.modes.is_empty() && self.processing.is_empty() && self.sound.is_none()
    }

    fn load(file: &Path) -> Self {
        let saved: Value = std::fs::read(file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        // Only names from the lists above and plain words ever come back out of the file.
        let words = |value: &Value| -> BTreeMap<String, String> {
            let mut words: BTreeMap<String, String> =
                serde_json::from_value(value.clone()).unwrap_or_default();
            words.retain(|_, value| word(value).is_some());
            words
        };
        let mut modes = words(&saved["modes"]);
        modes.retain(|name, _| RANGES.iter().any(|range| range.name == name));
        let mut processing = BTreeMap::new();
        for range in &RANGES {
            let mut settings = words(&saved["processing"][range.game]);
            settings.retain(|key, _| PROCESSING.contains(&key.as_str()));
            if !settings.is_empty() {
                processing.insert(range.game.to_owned(), settings);
            }
        }
        let sound = saved["sound"].as_str().and_then(word).map(str::to_owned);
        Self {
            modes,
            processing,
            sound,
            agreed: saved["agreed"] == json!(true),
        }
    }

    /// Writes the file whole or not at all, and only returns once it is on the TV's storage.
    fn store(&self, file: &Path) -> io::Result<()> {
        let folder = file.parent().unwrap_or(Path::new("."));
        if self.is_empty() {
            match std::fs::remove_file(file) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        } else {
            let new = file.with_extension("new");
            let text = json!({
                "modes": self.modes,
                "processing": self.processing,
                "sound": self.sound,
                "agreed": self.agreed,
            });
            let mut out = File::create(&new)?;
            out.write_all(text.to_string().as_bytes())?;
            out.sync_all()?;
            std::fs::rename(&new, file)?;
        }
        match File::open(folder)?.sync_all() {
            // Some file systems can't do this for a folder.
            Err(e) if e.kind() == io::ErrorKind::InvalidInput => Ok(()),
            done => done,
        }
    }

    fn forget(&mut self, change: &Change) {
        match change {
            Change::Mode { range, .. } => {
                self.modes.remove(*range);
            }
            Change::Processing { mode, to } => {
                if let Some(settings) = self.processing.get_mut(*mode) {
                    settings.retain(|key, _| !to.contains_key(key));
                }
                self.processing.retain(|_, settings| !settings.is_empty());
            }
            Change::Sound { .. } => self.sound = None,
        }
    }
}

/// One change of the TV's settings.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Change {
    Mode {
        range: &'static str,
        to: String,
    },
    Processing {
        mode: &'static str,
        to: BTreeMap<String, String>,
    },
    Sound {
        to: String,
    },
}

impl Change {
    fn command(&self) -> Option<String> {
        let set = |category: &str, settings: Value| {
            luna_send(SET, &json!({ "category": category, "settings": settings }))
        };
        // webOS sets a picture mode for whatever range is on, and the processing for whatever mode
        // is. The TV may have gone on to another since it was read, or the command comes late, so
        // it looks itself.
        let only_in = |key: &str, value: &str, settings: Value| {
            Some(format!(
                "case \"$({})\" in *'\"{key}\"'*'\"{value}\"'*) {} ;;*) echo '{SKIPPED}' ;;esac",
                picture_mode()?,
                set("picture", settings)?,
            ))
        };
        match self {
            Self::Mode { range, to } => {
                only_in("dynamicRange", range, json!({ "pictureMode": to }))
            }
            Self::Processing { mode, to } => only_in("pictureMode", mode, json!(to)),
            Self::Sound { to } => set("sound", json!({ "soundMode": to })),
        }
    }
}

/// What came of a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Done,
    /// The TV said no. Of several settings it may have taken some.
    Refused,
    /// Never sent: [`SKIPPED`].
    Skipped,
    /// Nobody knows, and it may still happen.
    Missing,
}

impl Answer {
    fn read(answer: Option<Value>) -> Self {
        let says = |key: &str| answer.as_ref()?.get(key)?.as_bool();
        match says("returnValue") {
            Some(true) => Self::Done,
            Some(false) => Self::Refused,
            None if says("skipped") == Some(true) => Self::Skipped,
            None => Self::Missing,
        }
    }
}

fn get(category: &str, keys: &[&str]) -> Option<String> {
    luna_send(GET, &json!({ "category": category, "keys": keys }))
}

fn picture_mode() -> Option<String> {
    get("picture", &["pictureMode"])
}

/// What the TV shows and plays with now; `None` where it did not say.
#[derive(Debug, Default)]
struct Seen {
    picture: Option<(&'static Range, String)>,
    /// The processing settings of that picture mode.
    processing: Option<BTreeMap<String, String>>,
    sound: Option<String>,
}

/// The range in an answer to [`picture_mode`].
fn range_in(answer: &Value) -> Option<&'static Range> {
    let shown = answer["dimension"]["dynamicRange"].as_str()?;
    RANGES.iter().find(|range| range.name == shown)
}

fn read(tv: &dyn Tv) -> Seen {
    let questions = [
        picture_mode(),
        get("picture", &PROCESSING),
        get("sound", &["soundMode"]),
    ];
    let answers = run_each(tv, &questions.map(Option::unwrap_or_default));
    let [mode, processing, sound] =
        [0, 1, 2].map(|at: usize| answers.get(at).cloned().flatten().unwrap_or_default());
    // A TV without some of the settings answers `returnValue: false` and names them, and still
    // gives the others. So only what it gives counts.
    let setting = |answer: &Value, key: &str| {
        answer["settings"][key]
            .as_str()
            .and_then(word)
            .map(str::to_owned)
    };
    Seen {
        picture: range_in(&mode).zip(setting(&mode, "pictureMode")),
        processing: processing["settings"].is_object().then(|| {
            PROCESSING
                .iter()
                .filter_map(|key| Some(((*key).to_owned(), setting(&processing, key)?)))
                .collect()
        }),
        sound: setting(&sound, "soundMode"),
    }
}

/// The TV's settings while games stream. Every call waits for the TV: for a thread that may.
pub struct GameMode {
    file: PathBuf,
    saved: Saved,
    /// The ranges, the processing of picture modes and the sound this stream has already changed:
    /// what the player picks on the TV after that stays.
    done: BTreeSet<&'static str>,
    doubt_until: Option<Instant>,
    /// What the TV showed when it was last read.
    shown: Option<&'static Range>,
    /// Whether something can only go back while the TV shows that, so that a decoder should wait.
    pub bound: Arc<AtomicBool>,
}

impl GameMode {
    pub fn new(folder: &Path) -> Self {
        let file = folder.join(FILE);
        Self {
            saved: Saved::load(&file),
            file,
            done: BTreeSet::new(),
            doubt_until: None,
            shown: None,
            bound: Arc::default(),
        }
    }

    /// Whether something still waits to be put back.
    pub fn owes(&self) -> bool {
        !self.saved.is_empty()
    }

    /// Whether a change went without an answer a short while ago, and may still happen.
    pub fn in_doubt(&self) -> bool {
        self.doubt_until.is_some_and(|until| Instant::now() < until)
    }

    /// The range the TV shows now. One short question.
    pub fn range(&mut self, tv: &dyn Tv) -> Option<&'static Range> {
        let range = range_in(run_each(tv, &[picture_mode()?]).first()?.as_ref()?)?;
        self.shown = Some(range);
        self.mark();
        Some(range)
    }

    fn look(&mut self, tv: &dyn Tv) -> Seen {
        let seen = read(tv);
        if let Some((range, _)) = seen.picture {
            self.shown = Some(range);
            self.mark();
        }
        seen
    }

    /// Turns Game picture and sound on for what the TV shows now. `go_on` is asked before each
    /// change.
    pub fn apply(&mut self, tv: &dyn Tv, go_on: &mut dyn FnMut() -> bool) {
        let mut seen = self.look(tv);
        // Before the file, too: an original of something that never changed must not get into it.
        if !go_on() {
            return;
        }
        // The file first. An original it still has from an earlier stream only counts while the TV
        // is as that stream left it.
        let mut saved = self.to_save();
        let mut changes = Vec::new();
        if let Some((range, mode)) = &seen.picture
            && self.done.insert(range.name)
        {
            logf!("game mode: the TV shows {} in {mode}", range.name);
            if mode != range.game {
                saved.modes.insert(range.name.to_owned(), mode.clone());
                changes.push(Change::Mode {
                    range: range.name,
                    to: range.game.to_owned(),
                });
            }
        }
        if let Some(sound) = &seen.sound
            && self.done.insert(SOUND)
            && sound != GAME_SOUND
        {
            saved.sound = Some(sound.clone());
            changes.push(Change::Sound {
                to: GAME_SOUND.to_owned(),
            });
        }
        if !changes.is_empty() {
            if !self.keep(saved) {
                return;
            }
            let answers = self.send(tv, &changes);
            seen = self.look(tv);
            self.forget_unchanged(&changes, &answers, &seen);
        }
        // The processing settings are those of the picture mode on the screen: only once that is
        // Game are they the right ones.
        let (Some((range, mode)), Some(processing)) = (seen.picture, seen.processing) else {
            return;
        };
        if mode != range.game || self.done.contains(range.game) || !go_on() {
            return;
        }
        self.done.insert(range.game);
        let on: BTreeMap<String, String> = processing
            .into_iter()
            .filter(|(_, value)| value != OFF)
            .collect();
        if on.is_empty() {
            return;
        }
        let to = on.keys().map(|key| (key.clone(), OFF.to_owned())).collect();
        let mut saved = self.to_save();
        saved.processing.entry(mode).or_default().extend(on);
        if self.keep(saved) {
            let changes = [Change::Processing {
                mode: range.game,
                to,
            }];
            let answers = self.send(tv, &changes);
            if answers != [Answer::Done] {
                let seen = self.look(tv);
                self.forget_unchanged(&changes, &answers, &seen);
            }
        }
    }

    /// What the file has, for a stream to add to. An earlier yes of the player's was not about that.
    fn to_save(&self) -> Saved {
        Saved {
            agreed: false,
            ..self.saved.clone()
        }
    }

    /// Takes the originals of what did not change out of the file again: the TV still has them, and
    /// what the player picks later must not pass for Nightjar's.
    fn forget_unchanged(&mut self, changes: &[Change], answers: &[Answer], seen: &Seen) {
        let mut left = self.saved.clone();
        for (change, answer) in changes.iter().zip(answers) {
            match (change, answer) {
                (_, Answer::Done | Answer::Missing) => {}
                (Change::Processing { mode, to }, Answer::Refused) => {
                    if let (Some((_, now)), Some(processing)) = (&seen.picture, &seen.processing)
                        && now == mode
                    {
                        let mut to = to.clone();
                        to.retain(|key, off| processing.get(key).is_some_and(|now| now != off));
                        left.forget(&Change::Processing { mode, to });
                    }
                }
                (_, Answer::Refused | Answer::Skipped) => left.forget(change),
            }
        }
        if left != self.saved {
            self.keep(left);
        }
    }

    /// Puts back what can be reached now and is still as Nightjar set it. Returns whether something
    /// is left for later.
    pub fn restore(&mut self, tv: &dyn Tv) -> bool {
        self.done.clear();
        if !self.owes() {
            return false;
        }
        let seen = self.look(tv);
        let (changes, mut left) = self.plan(&seen);
        if !changes.is_empty() {
            for (change, answer) in changes.iter().zip(self.send(tv, &changes)) {
                if answer == Answer::Done {
                    left.forget(change);
                }
            }
        }
        if left != self.saved {
            self.keep(left);
        }
        self.owes()
    }

    /// Whether there is something to ask the player about: what the TV has as Nightjar set it, and
    /// what only a stream that shows its range can tell. Forgets the rest.
    pub fn still_owes(&mut self, tv: &dyn Tv) -> bool {
        if self.owes() {
            let seen = self.look(tv);
            let (_, left) = self.plan(&seen);
            if left != self.saved {
                self.keep(left);
            }
        }
        self.owes()
    }

    /// The player wants the settings back, also those that have to wait for their range.
    pub fn agree(&mut self) {
        self.saved.agreed = true;
        self.keep(self.saved.clone());
    }

    pub fn agreed(&self) -> bool {
        self.saved.agreed
    }

    /// The player keeps the TV as it is.
    pub fn discard(&mut self) {
        self.keep(Saved::default());
    }

    /// What to change back, and what of the file is still of use: not what the player changed since.
    fn plan(&self, seen: &Seen) -> (Vec<Change>, Saved) {
        let mut changes = Vec::new();
        let mut left = self.saved.clone();
        // A change without an answer can still come after the TV was read, so an original that
        // looks untouched is kept for a while.
        let settled = |now: &str, was: &str| now != was || !self.in_doubt();
        if let Some((range, mode)) = &seen.picture {
            // The processing goes first: once the picture mode is another, it is out of reach.
            if let Some(saved) = self.saved.processing.get(mode)
                && let Some(now) = &seen.processing
            {
                let mut to = saved.clone();
                to.retain(|key, _| now.get(key).is_some_and(|value| value == OFF));
                let entry = left.processing.entry(mode.clone()).or_default();
                entry.retain(|key, was| {
                    now.get(key)
                        .is_none_or(|now| now == OFF || !settled(now, was))
                });
                left.processing.retain(|_, settings| !settings.is_empty());
                if !to.is_empty() {
                    changes.push(Change::Processing {
                        mode: range.game,
                        to,
                    });
                }
            }
            if let Some(was) = self.saved.modes.get(range.name) {
                if mode == range.game {
                    changes.push(Change::Mode {
                        range: range.name,
                        to: was.clone(),
                    });
                } else if settled(mode, was) {
                    left.modes.remove(range.name);
                }
            }
        }
        if let (Some(was), Some(now)) = (&self.saved.sound, &seen.sound) {
            if now == GAME_SOUND {
                changes.push(Change::Sound { to: was.clone() });
            } else if settled(now, was) {
                left.sound = None;
            }
        }
        (changes, left)
    }

    /// Whether the originals are safe on the TV's storage. Nothing may be changed before.
    fn keep(&mut self, saved: Saved) -> bool {
        match saved.store(&self.file) {
            Ok(()) => {
                self.saved = saved;
                self.mark();
                true
            }
            Err(e) => {
                logf!("game mode: {FILE} could not be written: {e}");
                false
            }
        }
    }

    /// Everything of SDR can wait until the decoder has stopped: its picture mode, and with that the
    /// processing of Game, where Nightjar left SDR in it. The TV shows any other range only as long
    /// as the decoder plays.
    fn mark(&self) {
        let Saved {
            modes, processing, ..
        } = &self.saved;
        let bound = self.shown.is_some_and(|range| {
            let later = range.game == SDR.game && modes.contains_key(SDR.name);
            range.name != SDR.name
                && (modes.contains_key(range.name) || processing.contains_key(range.game) && !later)
        });
        self.bound.store(bound, Ordering::Release);
    }

    /// Asks the TV for `changes` and returns what came of each.
    fn send(&mut self, tv: &dyn Tv, changes: &[Change]) -> Vec<Answer> {
        let Some(commands) = changes
            .iter()
            .map(Change::command)
            .collect::<Option<Vec<_>>>()
        else {
            return vec![Answer::Skipped; changes.len()];
        };
        let answers: Vec<Answer> = run_each(tv, &commands)
            .into_iter()
            .map(Answer::read)
            .collect();
        for (change, answer) in changes.iter().zip(&answers) {
            logf!("game mode: {change:?}: {answer:?}");
        }
        if answers.contains(&Answer::Missing) {
            self.doubt_until = Some(Instant::now() + DOUBT);
        }
        answers
    }
}

/// A TV for tests: settings as webOS keeps them, behind a Homebrew Channel that runs as root.
#[cfg(test)]
pub mod fake {
    use std::collections::VecDeque;
    use std::sync::{Mutex, MutexGuard};

    use super::*;

    /// What becomes of a command that changes something.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Fate {
        Done,
        /// All of it happens, and the answer gets lost.
        DoneUnheard,
        /// Neither happens.
        Lost,
        /// Nobody waits for it any more, and it runs later ([`FakeTv::catch_up`]).
        Late,
        /// The same after its first change.
        HalfLate,
    }

    pub struct Settings {
        /// Whether Homebrew Channel runs as root; `None` where the TV has none.
        pub root: Option<bool>,
        pub range: &'static str,
        pub modes: BTreeMap<String, String>,
        pub processing: BTreeMap<(String, String), String>,
        pub sound: String,
        /// For the next commands that change something, in order; then [`Fate::Done`].
        pub fates: VecDeque<Fate>,
        /// Settings the TV refuses to change; it takes those before them in the same request.
        pub refuses: Vec<&'static str>,
        /// The range the TV goes on to right before the next command that changes something.
        pub follows: Option<&'static str>,
        late: Vec<String>,
        pub commands: usize,
        pub changes: Vec<Value>,
        /// How long each command takes.
        pub takes: Duration,
        /// Questions and commands, counted as they come in.
        pub asked: usize,
        /// Asked with the settings before each change.
        pub on_change: Option<Box<dyn Fn() + Send>>,
    }

    /// Everything a player would notice: picture mode by range, processing by mode, and sound.
    #[derive(Debug, PartialEq, Eq)]
    pub struct All {
        modes: BTreeMap<String, String>,
        processing: BTreeMap<(String, String), String>,
        sound: String,
    }

    #[derive(Clone)]
    pub struct FakeTv(Arc<Mutex<Settings>>);

    impl FakeTv {
        /// In Cinema and Filmmaker, with noise reduction and OLED Motion on in Game. The ranges for
        /// low latency have picture modes of their own.
        pub fn new() -> Self {
            let owned = |(key, value): (&str, &str)| (key.to_owned(), value.to_owned());
            let modes = [
                ("sdr", "cinema"),
                ("sdrALLM", "vivid"),
                ("hdr", "hdrFilmMaker"),
                ("hdrALLM", "hdrFilmMaker"),
            ];
            let mut processing = BTreeMap::new();
            for mode in ["cinema", "vivid", "game", "hdrFilmMaker", "hdrGame"] {
                for key in PROCESSING.iter().filter(|key| **key != "truMotionMode") {
                    processing.insert(owned((mode, key)), OFF.to_owned());
                }
            }
            for (mode, key, value) in [
                ("game", "noiseReduction", "low"),
                ("game", "motionProOLED", "medium"),
                ("hdrGame", "smoothGradation", "low"),
                ("cinema", "realCinema", "on"),
                ("cinema", "noiseReduction", "high"),
                ("cinema", "motionProOLED", "low"),
            ] {
                processing.insert(owned((mode, key)), value.to_owned());
            }
            Self(Arc::new(Mutex::new(Settings {
                root: Some(true),
                range: "sdr",
                modes: modes.map(owned).into(),
                processing,
                sound: "standard".into(),
                fates: VecDeque::new(),
                refuses: Vec::new(),
                follows: None,
                late: Vec::new(),
                commands: 0,
                changes: Vec::new(),
                takes: Duration::ZERO,
                asked: 0,
                on_change: None,
            })))
        }

        pub fn now(&self) -> MutexGuard<'_, Settings> {
            self.0.lock().unwrap()
        }

        pub fn show(&self, range: &'static str) {
            self.now().range = range;
        }

        pub fn all(&self) -> All {
            let now = self.now();
            All {
                modes: now.modes.clone(),
                processing: now.processing.clone(),
                sound: now.sound.clone(),
            }
        }

        /// The late changes happen now.
        pub fn catch_up(&self) {
            let mut now = self.now();
            for command in std::mem::take(&mut now.late) {
                now.run(&command);
            }
        }

        /// Switched off and on again: SDR, and a change that never came never will.
        pub fn restart(&self) {
            let mut now = self.now();
            now.range = "sdr";
            now.late.clear();
        }
    }

    impl Settings {
        fn mode(&self) -> String {
            self.modes.get(self.range).cloned().unwrap_or_default()
        }

        /// As webOS 6 answers: what it doesn't know is named, and the rest is still there.
        fn read(&self, request: &Value) -> Value {
            let mut settings = serde_json::Map::new();
            let mut unknown = Vec::new();
            for key in request["keys"].as_array().expect("keys") {
                let key = key.as_str().expect("a key");
                let value = match key {
                    "pictureMode" => Some(self.mode()),
                    "soundMode" => Some(self.sound.clone()),
                    _ => self.processing.get(&(self.mode(), key.to_owned())).cloned(),
                };
                match value {
                    Some(value) => drop(settings.insert(key.to_owned(), json!(value))),
                    None => unknown.push(key),
                }
            }
            json!({
                "category": request["category"],
                "dimension": { "input": "default", "dynamicRange": self.range },
                "settings": settings,
                "errorKey": unknown,
                "returnValue": unknown.is_empty(),
            })
        }

        fn change(&mut self, request: &Value) -> bool {
            let settings = request["settings"].as_object().expect("settings");
            for (key, value) in settings {
                let value = value.as_str().expect("a word").to_owned();
                if self.refuses.contains(&key.as_str()) {
                    return false;
                }
                match key.as_str() {
                    "pictureMode" => {
                        // Only a mode of the range on the screen is one it knows.
                        let hdr = self.range.starts_with("hdr");
                        if value.starts_with("hdr") != hdr {
                            return false;
                        }
                        self.modes.insert(self.range.to_owned(), value);
                    }
                    "soundMode" => self.sound = value,
                    _ => {
                        let key = (self.mode(), key.clone());
                        if !self.processing.contains_key(&key) {
                            return false;
                        }
                        self.processing.insert(key, value);
                    }
                }
            }
            true
        }

        /// One `luna-send` as root, and what it prints.
        fn luna_send(&mut self, uri: &str, request: &Value) -> Value {
            if uri == GET {
                return self.read(request);
            }
            assert_eq!(uri, SET);
            if let Some(look) = &self.on_change {
                look();
            }
            self.changes.push(request.clone());
            json!({ "returnValue": self.change(request) })
        }

        /// What a shell would do with `command`, and print.
        fn run(&mut self, command: &str) -> String {
            let mut printed = String::new();
            for step in command.split("; ") {
                printed += &self.step(step);
                printed.push('\n');
            }
            printed
        }

        fn step(&mut self, step: &str) -> String {
            if let Some(send) = step.strip_prefix("luna-send -n 1 ") {
                let (uri, payload) = send.split_once(" '").expect("a quoted payload");
                let payload = payload.strip_suffix('\'').expect("the closing quote");
                let payload = serde_json::from_str(payload).expect("a JSON payload");
                self.luna_send(uri, &payload).to_string()
            } else if let Some(case) = step.strip_prefix("case \"$(") {
                let (look, rest) = case.split_once(")\" in *'\"").unwrap();
                let (key, rest) = rest.split_once("\"'*'\"").unwrap();
                let (value, rest) = rest.split_once("\"'*) ").unwrap();
                let (then, or) = rest.split_once(" ;;*) echo '").unwrap();
                let shown = self.step(look);
                if shown.contains(&format!("\"{key}\":\"{value}\"")) {
                    self.step(then)
                } else {
                    or.strip_suffix("' ;;esac").unwrap().to_owned()
                }
            } else if let Some(text) = step.strip_prefix("echo") {
                text.trim_start().to_owned()
            } else {
                assert_eq!(step, "true");
                String::new()
            }
        }

        /// One command for root and what it printed; `None` where the answer gets lost.
        fn exec(&mut self, command: &str) -> Option<String> {
            self.commands += 1;
            if !command.contains(SET) {
                return Some(self.run(command));
            }
            if let Some(range) = self.follows.take() {
                self.range = range;
            }
            match self.fates.pop_front().unwrap_or(Fate::Done) {
                Fate::Done => return Some(self.run(command)),
                Fate::DoneUnheard => drop(self.run(command)),
                Fate::Lost => {}
                Fate::Late => self.late.push(command.to_owned()),
                Fate::HalfLate => {
                    let first = command.find(SET).unwrap();
                    let cut = first + command[first..].find("; ").unwrap() + 2;
                    self.run(command[..cut].trim_end_matches("; "));
                    self.late.push(command[cut..].to_owned());
                }
            }
            None
        }
    }

    impl Tv for FakeTv {
        fn ask(&self, uri: &str, request: &str, _wait: Duration) -> Option<Vec<u8>> {
            let request: Value = serde_json::from_str(request).expect("a JSON request");
            let takes = {
                let mut now = self.now();
                now.asked += 1;
                now.takes
            };
            std::thread::sleep(takes);
            let mut now = self.now();
            let missing = json!({ "returnValue": false, "errorCode": -1 });
            if uri.ends_with("/getConfiguration") {
                let answer = now
                    .root
                    .map_or(missing, |root| json!({ "returnValue": true, "root": root }));
                return Some(answer.to_string().into_bytes());
            }
            assert!(uri.ends_with("/exec"), "{uri}");
            assert_eq!(now.root, Some(true), "a command for root without root");
            let printed = now.exec(request["command"].as_str().expect("a command"))?;
            Some(
                json!({ "returnValue": true, "stdoutString": printed })
                    .to_string()
                    .into_bytes(),
            )
        }
    }

    pub struct Folder(pub PathBuf);

    impl Folder {
        pub fn new(name: &str) -> Self {
            // In memory where there is such a folder: on a busy computer each write to the disk
            // takes seconds, and some tests measure how long the TV holds something up.
            let memory = Path::new("/dev/shm");
            let base = if memory.is_dir() {
                memory.to_owned()
            } else {
                std::env::temp_dir()
            };
            let folder = base.join(format!("nightjar-game-mode-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        pub fn file(&self) -> PathBuf {
            self.0.join(FILE)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{FakeTv, Fate, Folder};
    use super::*;

    fn play(game: &mut GameMode, tv: &FakeTv) {
        game.apply(tv, &mut || true);
    }

    fn processing(tv: &FakeTv, mode: &str, key: &str) -> String {
        tv.now().processing[&(mode.to_owned(), key.to_owned())].clone()
    }

    #[test]
    fn a_stream_gets_game_mode_and_the_player_everything_back() {
        for (range, game_mode) in [
            ("sdr", "game"),
            ("sdrALLM", "game"),
            ("hdr", "hdrGame"),
            ("hdrALLM", "hdrGame"),
        ] {
            let (folder, tv) = (Folder::new(&format!("back-{range}")), FakeTv::new());
            tv.show(range);
            let before = tv.all();
            let mut game = GameMode::new(&folder.0);
            play(&mut game, &tv);
            assert_eq!(tv.now().modes[range], game_mode);
            assert_eq!(tv.now().sound, "game");
            for key in ["noiseReduction", "motionProOLED", "smoothGradation"] {
                assert_eq!(processing(&tv, game_mode, key), OFF, "{range} {key}");
            }
            assert_eq!(
                processing(&tv, "cinema", "noiseReduction"),
                "high",
                "the player's"
            );
            assert!(folder.file().exists());
            assert!(!game.restore(&tv));
            assert_eq!(tv.all(), before, "{range}");
            assert!(!folder.file().exists());
        }
    }

    #[test]
    fn a_tv_that_is_set_for_games_is_left_alone() {
        let (folder, tv) = (Folder::new("set"), FakeTv::new());
        {
            let mut now = tv.now();
            now.modes.insert("sdr".into(), "game".into());
            now.sound = "game".into();
            now.processing
                .values_mut()
                .for_each(|value| *value = OFF.into());
        }
        let mut game = GameMode::new(&folder.0);
        play(&mut game, &tv);
        assert!(!game.restore(&tv));
        assert_eq!(tv.now().changes, Vec::<Value>::new());
        assert!(!folder.file().exists());
    }

    /// The app may be killed, or the TV unplugged, right after any single change.
    #[test]
    fn the_file_has_every_original_before_the_tv_hears_of_a_change() {
        let (folder, tv) = (Folder::new("before"), FakeTv::new());
        let before = tv.all();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (file, notes) = (folder.file(), std::sync::Arc::clone(&seen));
        tv.now().on_change = Some(Box::new(move || {
            notes.lock().unwrap().push(Saved::load(&file));
        }));
        play(&mut GameMode::new(&folder.0), &tv);
        tv.now().on_change = None;
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3, "picture mode, sound, processing");
        for saved in seen.iter() {
            assert_eq!(saved.modes["sdr"], "cinema");
            assert_eq!(saved.sound.as_deref(), Some("standard"));
        }
        assert_eq!(seen[2].processing["game"]["noiseReduction"], "low");
        assert_eq!(seen[2].processing["game"]["motionProOLED"], "medium");
        // The next run of the app has only the file.
        assert!(!GameMode::new(&folder.0).restore(&tv));
        assert_eq!(tv.all(), before);
    }

    #[test]
    fn nothing_changes_while_the_file_cannot_be_written() {
        let (folder, tv) = (Folder::new("full"), FakeTv::new());
        // A folder stands where the new file goes, so it can't be written, for root either.
        std::fs::create_dir(folder.file().with_extension("new")).unwrap();
        let mut game = GameMode::new(&folder.0);
        play(&mut game, &tv);
        assert_eq!(tv.now().changes, Vec::<Value>::new());
        assert!(!game.owes());
    }

    #[test]
    fn a_failed_write_keeps_the_file_there_was() {
        let folder = Folder::new("kept");
        let first = Saved {
            sound: Some("standard".into()),
            ..Saved::default()
        };
        first.store(&folder.file()).unwrap();
        std::fs::create_dir(folder.file().with_extension("new")).unwrap();
        let second = Saved {
            sound: Some("music".into()),
            ..Saved::default()
        };
        assert!(second.store(&folder.file()).is_err());
        assert_eq!(Saved::load(&folder.file()), first);
    }

    #[test]
    fn a_lost_answer_never_costs_the_player_a_setting() {
        for fate in [Fate::DoneUnheard, Fate::Lost, Fate::Late, Fate::HalfLate] {
            // Each command in turn: picture mode and sound, processing, and all of it back.
            for at in 0..3 {
                let (folder, tv) = (Folder::new(&format!("lost-{fate:?}-{at}")), FakeTv::new());
                let before = tv.all();
                let mut fates = vec![Fate::Done; at];
                fates.push(fate);
                tv.now().fates = fates.into();
                let mut game = GameMode::new(&folder.0);
                play(&mut game, &tv);
                game.restore(&tv);
                // A late change comes only after the stream ended, and is looked for that long.
                tv.catch_up();
                assert!(game.in_doubt(), "{fate:?} at {at}");
                game.restore(&tv);
                game.doubt_until = None;
                if game.restore(&tv) {
                    // Out of reach until the TV shows Game again: the next stream sees to it.
                    assert!(game.saved.modes.is_empty() && game.saved.sound.is_none());
                    assert_eq!(tv.now().modes["sdr"], "cinema");
                    play(&mut game, &tv);
                    assert!(!game.restore(&tv), "{fate:?} at {at}");
                }
                assert_eq!(tv.all(), before, "{fate:?} at {at}");
                assert!(!folder.file().exists(), "{fate:?} at {at}");
            }
        }
    }

    #[test]
    fn a_tv_that_does_not_say_what_it_shows_keeps_its_originals_in_the_file() {
        struct Silent;
        impl Tv for Silent {
            fn ask(&self, _: &str, _: &str, _: Duration) -> Option<Vec<u8>> {
                None
            }
        }
        let (folder, tv) = (Folder::new("silent"), FakeTv::new());
        let before = tv.all();
        let mut game = GameMode::new(&folder.0);
        play(&mut game, &tv);
        assert!(game.restore(&Silent));
        assert!(!game.restore(&tv));
        assert_eq!(tv.all(), before);
    }

    #[test]
    fn what_the_player_changes_during_the_stream_stays() {
        let (folder, tv) = (Folder::new("own"), FakeTv::new());
        let mut game = GameMode::new(&folder.0);
        play(&mut game, &tv);
        {
            let mut now = tv.now();
            let key = ("game".to_owned(), "noiseReduction".to_owned());
            now.processing.insert(key, "high".into());
            now.sound = "music".into();
        }
        // The same stream leaves it alone from here on.
        play(&mut game, &tv);
        assert_eq!(processing(&tv, "game", "noiseReduction"), "high");
        assert_eq!(tv.now().sound, "music");
        assert!(!game.restore(&tv));
        assert_eq!(processing(&tv, "game", "noiseReduction"), "high");
        assert_eq!(processing(&tv, "game", "motionProOLED"), "medium");
        assert_eq!(tv.now().sound, "music");
        assert_eq!(tv.now().modes["sdr"], "cinema");
    }

    /// Game's own processing can only be reached in Game. A player who leaves it by hand gets it
    /// back after the next stream, and keeps the mode they picked.
    #[test]
    fn processing_out_of_reach_goes_back_after_the_next_stream() {
        let (folder, tv) = (Folder::new("reach"), FakeTv::new());
        let mut game = GameMode::new(&folder.0);
        play(&mut game, &tv);
        tv.now().modes.insert("sdr".into(), "vivid".into());
        assert!(game.restore(&tv), "Game's processing is still off");
        assert_eq!(tv.now().modes["sdr"], "vivid");
        play(&mut game, &tv);
        assert_eq!(tv.now().modes["sdr"], "game");
        assert!(!game.restore(&tv));
        assert_eq!(
            tv.now().modes["sdr"],
            "vivid",
            "the newer choice, not the older"
        );
        assert_eq!(processing(&tv, "game", "noiseReduction"), "low");
        assert_eq!(processing(&tv, "game", "motionProOLED"), "medium");
    }

    #[test]
    fn hdr_in_the_middle_of_a_stream_gets_its_own_game_mode() {
        let (folder, tv) = (Folder::new("hdr"), FakeTv::new());
        let before = tv.all();
        let mut game = GameMode::new(&folder.0);
        play(&mut game, &tv);
        tv.show("hdr");
        play(&mut game, &tv);
        assert_eq!(tv.now().modes["hdr"], "hdrGame");
        assert_eq!(processing(&tv, "hdrGame", "smoothGradation"), OFF);
        // The end: HDR goes back while it is on, SDR once the decoder has stopped.
        assert!(game.restore(&tv));
        assert_eq!(tv.now().modes["hdr"], "hdrFilmMaker");
        assert_eq!(tv.now().modes["sdr"], "game");
        tv.show("sdr");
        assert!(!game.restore(&tv));
        assert_eq!(tv.all(), before);
    }

    /// The TV was switched off in an HDR stream. HDR settings can't be reached until HDR is on again.
    #[test]
    fn an_hdr_mode_left_behind_goes_back_after_the_next_hdr_stream() {
        let (folder, tv) = (Folder::new("behind"), FakeTv::new());
        let before = tv.all();
        tv.show("hdr");
        play(&mut GameMode::new(&folder.0), &tv);
        tv.restart();
        let mut game = GameMode::new(&folder.0);
        assert!(game.restore(&tv));
        assert_eq!(tv.now().sound, "standard", "the sound has no range");
        assert_eq!(tv.now().modes["hdr"], "hdrGame");
        tv.show("hdr");
        play(&mut game, &tv);
        assert!(!game.restore(&tv));
        assert_eq!(tv.all(), before);
    }

    /// The file still has the mode from before an interrupted stream, and the player has picked
    /// another one since.
    #[test]
    fn a_mode_the_player_picked_since_counts_more_than_the_saved_one() {
        let (folder, tv) = (Folder::new("since"), FakeTv::new());
        play(&mut GameMode::new(&folder.0), &tv);
        tv.now().modes.insert("sdr".into(), "vivid".into());
        let mut game = GameMode::new(&folder.0);
        play(&mut game, &tv);
        assert_eq!(tv.now().modes["sdr"], "game");
        assert!(!game.restore(&tv));
        assert_eq!(tv.now().modes["sdr"], "vivid");
    }

    /// NDL asks for low latency once it plays, and webOS 6 and later then go on to another range.
    /// It has a picture mode of its own, which may be Game already, and the processing of the range
    /// before it.
    #[test]
    fn the_range_for_low_latency_gives_both_ranges_back() {
        for own in ["game", "vivid"] {
            let (folder, tv) = (Folder::new(&format!("allm-{own}")), FakeTv::new());
            tv.now().modes.insert("sdrALLM".into(), own.into());
            let before = tv.all();
            let mut game = GameMode::new(&folder.0);
            play(&mut game, &tv);
            assert!(!game.range(&tv).unwrap().low_latency());
            tv.show("sdrALLM");
            assert!(game.range(&tv).unwrap().low_latency());
            play(&mut game, &tv);
            assert_eq!(tv.now().modes["sdrALLM"], "game", "{own}");
            assert_eq!(game.bound.load(Ordering::Acquire), own != "game", "{own}");
            // The end: only the mode from before low latency has to wait for its range.
            assert!(game.restore(&tv));
            assert_eq!(tv.now().modes["sdrALLM"], own);
            assert_eq!(processing(&tv, "game", "noiseReduction"), "low");
            assert_eq!(processing(&tv, "game", "motionProOLED"), "medium");
            assert_eq!(tv.now().sound, "standard");
            assert_eq!(tv.now().modes["sdr"], "game");
            assert!(!game.bound.load(Ordering::Acquire));
            tv.show("sdr");
            assert!(!game.restore(&tv));
            assert_eq!(tv.all(), before, "{own}");
            assert!(!folder.file().exists());
        }
    }

    /// The TV was in the range for low latency, and that in Game, before the stream looked. SDR is
    /// not in Game, so the processing of Game is out of reach once the decoder stops.
    #[test]
    fn the_end_waits_for_processing_that_only_the_range_on_the_screen_can_reach() {
        for (range, sdr, bound) in [
            ("sdrALLM", "cinema", true),
            ("hdrALLM", "cinema", true),
            ("sdr", "game", false),
        ] {
            let (folder, tv) = (Folder::new(&format!("bound-{range}")), FakeTv::new());
            for (range, mode) in [("sdr", sdr), ("sdrALLM", "game"), ("hdrALLM", "hdrGame")] {
                tv.now().modes.insert(range.into(), mode.into());
            }
            tv.show(range);
            let before = tv.all();
            let mut game = GameMode::new(&folder.0);
            play(&mut game, &tv);
            assert!(game.saved.modes.is_empty() && !game.saved.processing.is_empty());
            assert_eq!(game.bound.load(Ordering::Acquire), bound, "{range}");
            assert!(!game.restore(&tv));
            assert!(!game.bound.load(Ordering::Acquire), "{range}: all is back");
            assert_eq!(tv.all(), before, "{range}");
        }
    }

    #[test]
    fn the_end_waits_for_the_range_that_came_while_a_change_was_sent() {
        let (folder, tv) = (Folder::new("comes"), FakeTv::new());
        tv.now().modes.insert("hdrALLM".into(), "hdrGame".into());
        tv.now().follows = Some("hdrALLM");
        let mut game = GameMode::new(&folder.0);
        play(&mut game, &tv);
        assert_eq!(processing(&tv, "hdrGame", "smoothGradation"), OFF);
        assert!(game.bound.load(Ordering::Acquire));
        game.restore(&tv);
        assert_eq!(processing(&tv, "hdrGame", "smoothGradation"), "low");
        assert!(!game.bound.load(Ordering::Acquire));
    }

    /// What was never sent is not in the file, or it would lead to a question for nothing, or undo
    /// what the player sets later.
    #[test]
    fn a_command_that_found_another_range_or_mode_leaves_no_trace() {
        // The picture mode never goes out: the TV went on to a range that is in Game already.
        let (folder, tv) = (Folder::new("skipped-mode"), FakeTv::new());
        tv.now().modes.insert("sdrALLM".into(), "game".into());
        tv.now().follows = Some("sdrALLM");
        let mut game = GameMode::new(&folder.0);
        play(&mut game, &tv);
        assert_eq!(tv.now().modes["sdr"], "cinema");
        assert!(game.saved.modes.is_empty());
        // The processing never goes out: the player leaves Game right before it.
        let (folder, tv) = (Folder::new("skipped-processing"), FakeTv::new());
        tv.now().sound = GAME_SOUND.into();
        tv.now().modes.insert("sdr".into(), "game".into());
        tv.now().modes.insert("sdrALLM".into(), "cinema".into());
        tv.now().follows = Some("sdrALLM");
        let mut game = GameMode::new(&folder.0);
        play(&mut game, &tv);
        assert_eq!(processing(&tv, "game", "noiseReduction"), "low");
        assert!(!game.owes() && !folder.file().exists());
    }

    #[test]
    fn a_range_that_changes_right_before_a_command_keeps_its_own_mode() {
        let (folder, tv) = (Folder::new("moves"), FakeTv::new());
        let before = tv.all();
        let mut game = GameMode::new(&folder.0);
        tv.now().follows = Some("sdrALLM");
        play(&mut game, &tv);
        assert_eq!(tv.now().modes["sdrALLM"], "vivid", "not known yet");
        play(&mut game, &tv);
        assert_eq!(tv.now().modes["sdrALLM"], "game");
        // And back again, right before the mode of the first range would go into the second.
        tv.now().follows = Some("sdr");
        game.restore(&tv);
        assert_eq!(tv.now().modes["sdr"], "cinema");
        tv.show("sdrALLM");
        assert!(!game.restore(&tv));
        assert_eq!(tv.all(), before);
    }

    /// A sound mode the TV has no use for with a receiver on eARC, or a name another webOS has.
    #[test]
    fn what_the_tv_refused_is_the_players_own_from_then_on() {
        for refused in ["pictureMode", "soundMode", "noiseReduction"] {
            let (folder, tv) = (Folder::new(&format!("refuses-{refused}")), FakeTv::new());
            tv.now().refuses = vec![refused];
            let mut game = GameMode::new(&folder.0);
            play(&mut game, &tv);
            // The player picks by hand what the TV refused before.
            let mut now = tv.now();
            now.refuses.clear();
            let noise = ("game".to_owned(), "noiseReduction".to_owned());
            match refused {
                "pictureMode" => drop(now.modes.insert("sdr".into(), "game".into())),
                "soundMode" => now.sound = "game".into(),
                _ => drop(now.processing.insert(noise, OFF.into())),
            }
            drop(now);
            assert!(!game.restore(&tv), "{refused}");
            let mode = if refused == "pictureMode" {
                "game"
            } else {
                "cinema"
            };
            assert_eq!(tv.now().modes["sdr"], mode, "{refused}");
            let sound = if refused == "soundMode" {
                "game"
            } else {
                "standard"
            };
            assert_eq!(tv.now().sound, sound, "{refused}");
            let noise = if refused == "noiseReduction" {
                OFF
            } else {
                "low"
            };
            assert_eq!(processing(&tv, "game", "noiseReduction"), noise);
            // The TV took this one in the same request before it refused the other.
            assert_eq!(processing(&tv, "game", "motionProOLED"), "medium");
            assert!(!folder.file().exists(), "{refused}");
        }
    }

    #[test]
    fn a_range_webos_has_no_game_mode_for_only_changes_the_sound() {
        let (folder, tv) = (Folder::new("unknown"), FakeTv::new());
        tv.now()
            .modes
            .insert("technicolorHdr".into(), "technicolorHdrExpert".into());
        tv.show("technicolorHdr");
        let before = tv.all();
        let mut game = GameMode::new(&folder.0);
        assert!(game.range(&tv).is_none());
        play(&mut game, &tv);
        assert_eq!(tv.now().sound, "game");
        assert_eq!(tv.now().modes["technicolorHdr"], "technicolorHdrExpert");
        assert!(!game.restore(&tv));
        assert_eq!(tv.all(), before);
    }

    #[test]
    fn a_stream_that_ended_meanwhile_changes_no_more() {
        let (folder, tv) = (Folder::new("ended"), FakeTv::new());
        let mut game = GameMode::new(&folder.0);
        let mut left = 1;
        game.apply(&tv, &mut || {
            left -= 1;
            left >= 0
        });
        assert_eq!(tv.now().sound, "game", "the first change was made");
        assert_eq!(
            processing(&tv, "game", "noiseReduction"),
            "low",
            "the second was not"
        );
        assert!(
            game.saved.processing.is_empty(),
            "and the file has only what was"
        );
    }

    #[test]
    fn a_change_that_was_called_off_is_made_when_the_stream_goes_on() {
        let (folder, tv) = (Folder::new("off"), FakeTv::new());
        let mut game = GameMode::new(&folder.0);
        game.apply(&tv, &mut || false);
        assert!(tv.now().changes.is_empty());
        assert!(!game.owes() && !folder.file().exists());
        play(&mut game, &tv);
        assert_eq!(tv.now().modes["sdr"], "game");
        assert_eq!(tv.now().sound, "game");
    }

    #[test]
    fn only_known_names_and_plain_words_come_out_of_the_file() {
        let folder = Folder::new("file");
        let text = r#"{
            "modes": { "sdr": "cinema", "hdr": "x'; reboot; '", "other": "cinema" },
            "processing": {
                "game": { "noiseReduction": "low", "motionPro": "$(id)", "brightness": "100" },
                "cinema": { "noiseReduction": "low" }
            },
            "sound": "a b"
        }"#;
        std::fs::write(folder.file(), text).unwrap();
        let saved = Saved::load(&folder.file());
        let one = |key: &str, value: &str| BTreeMap::from([(key.to_owned(), value.to_owned())]);
        assert_eq!(saved.modes, one("sdr", "cinema"));
        let game = BTreeMap::from([("game".to_owned(), one("noiseReduction", "low"))]);
        assert_eq!(saved.processing, game);
        assert_eq!(saved.sound, None);
        for damaged in ["", "[1]", "7", r#"{"modes": 3}"#] {
            std::fs::write(folder.file(), damaged).unwrap();
            assert!(Saved::load(&folder.file()).is_empty(), "{damaged}");
        }
    }

    #[test]
    fn the_command_survives_a_real_shell() {
        use std::os::unix::fs::PermissionsExt;

        let folder = Folder::new("shell");
        let program = folder.0.join("luna-send");
        // Prints what it was given, as JSON that spans lines like the real one's, and that the
        // picture mode is Cinema.
        let script = "#!/bin/sh\nprintf '{\\n\"dynamicRange\": \"sdr\", \"pictureMode\": \"cinema\",\\n\"got\": %s\\n}\\n' \"$4\"\n";
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let tv = crate::homebrew::ShellTv {
            path: folder.0.clone(),
        };
        let low = BTreeMap::from([("noiseReduction".to_owned(), "low".to_owned())]);
        let changes = [
            Change::Mode {
                range: "sdr",
                to: "cinema".into(),
            },
            // Not the range or the mode that is on: nothing may happen.
            Change::Mode {
                range: "sdrALLM",
                to: "cinema".into(),
            },
            Change::Processing {
                mode: "game",
                to: low.clone(),
            },
            Change::Processing {
                mode: "cinema",
                to: low,
            },
        ];
        let answers = run_each(&tv, &changes.map(|change| change.command().unwrap()));
        let got = |settings: Value| {
            let sent = json!({ "category": "picture", "settings": settings });
            Some(json!({ "dynamicRange": "sdr", "pictureMode": "cinema", "got": sent }))
        };
        let skipped = Some(json!({ "skipped": true }));
        assert_eq!(
            answers,
            [
                got(json!({ "pictureMode": "cinema" })),
                skipped.clone(),
                skipped,
                got(json!({ "noiseReduction": "low" })),
            ]
        );
    }
}
