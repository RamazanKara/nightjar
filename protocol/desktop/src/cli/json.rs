//! `nightjar json <request>`: this device's PCs, their games, the open stream and the stream
//! settings for other programs, one JSON object a line on stdout. `client/docs/json-interface.md`
//! is what those programs are promised: fields are added, never renamed or given another meaning.
//!
//! It opens no window and pairs with nothing. PCs, games and settings come from Nightjar's own files
//! and the PCs themselves, the stream from the windows that are open (`control_channel`). A changed
//! setting goes into the file from here, and the open windows take it into what they hold. The app
//! lock's PIN closes all of it except the stream's state, leaving the stream and quitting its game.

use std::ffi::OsString;
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use nightjar_core::console::pictures::{Choice, ChosenPictures};
use nightjar_core::http::native_api::session::GameTarget;
use nightjar_core::http::{ClientIdentity, ServerInfo};
use nightjar_policy::console::{ClassicApps, Favourite};
use serde_json::{Map, Value, json};

use super::{find_record, saved_identity, saved_pcs};
use crate::config::{HostRecord, Store};
use crate::control_channel::{
    Answer, Heard, Question, SettingsChange, StreamState, ask_all, is_game,
};

/// Grows only when a program written for an older number could go wrong.
const INTERFACE: u32 = 1;

/// How long the PCs get to answer: a connection's own limit, and a little.
const PROBE_LIMIT: Duration = Duration::from_millis(3500);
/// Pause between readiness probes during `json wake <host> --wait <seconds>`.
const WAKE_POLL: Duration = Duration::from_secs(2);
/// Upper limit for `json wake <host> --wait <seconds>`.
const WAKE_WAIT_MAX_SECS: u64 = 300;
/// No cover's download starts after this.
const COVERS_LIMIT: Duration = Duration::from_secs(15);
/// Covers loaded at once, as few as the launcher's.
const COVER_WORKERS: usize = 4;

const USAGE: &str = "json needs one of: hosts, games <host> [--covers], wake <host> [--wait <seconds>], state [--watch], settings, disconnect, quit [<host> [<game>]]";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Hosts,
    Games {
        host: String,
        covers: bool,
    },
    Wake {
        host: String,
        wait_secs: Option<u64>,
    },
    State {
        watch: bool,
    },
    Settings(SettingsChange),
    Disconnect,
    /// The one stream's game.
    Quit,
    /// The game a PC runs, if it is `game`.
    QuitOn {
        host: String,
        game: Option<String>,
    },
}

/// A request that could not be done: a word for programs, and one line for people.
#[derive(Debug, PartialEq, Eq)]
struct Refusal {
    code: &'static str,
    message: String,
}

fn refuse<T>(code: &'static str, message: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal {
        code,
        message: message.into(),
    })
}

/// Reads what follows `json` on the command line.
pub(super) fn parse(args: impl Iterator<Item = OsString>) -> Result<Request, String> {
    let mut words = Vec::new();
    let mut flags = Vec::new();
    let mut change = SettingsChange::default();
    let mut wait_secs = None;
    let mut args = args;
    while let Some(arg) = args.next() {
        let arg = arg
            .into_string()
            .map_err(|a| format!("{} is not valid text", a.to_string_lossy()))?;
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_owned())),
            _ => (arg.as_str(), None),
        };
        match flag {
            "--resolution" | "--fps" | "--bitrate" => {
                let value = inline
                    .or_else(|| args.next().and_then(|v| v.into_string().ok()))
                    .ok_or_else(|| format!("{flag} needs a value"))?;
                set_value(&mut change, flag, &value)
                    .ok_or_else(|| format!("{flag} cannot be {value}"))?;
                flags.push(flag.to_owned());
            }
            "--wait" => {
                let value = inline
                    .or_else(|| args.next().and_then(|v| v.into_string().ok()))
                    .ok_or_else(|| "--wait needs a value in seconds".to_owned())?;
                let secs = value
                    .parse::<u64>()
                    .ok()
                    .filter(|secs| (1..=WAKE_WAIT_MAX_SECS).contains(secs))
                    .ok_or_else(|| format!("--wait must be 1 to {WAKE_WAIT_MAX_SECS} seconds"))?;
                wait_secs = Some(secs);
                flags.push(flag.to_owned());
            }
            "--hdr" | "--no-hdr" if inline.is_none() => {
                change.hdr = Some(flag == "--hdr");
                flags.push(flag.to_owned());
            }
            "--covers" | "--watch" if inline.is_none() => flags.push(flag.to_owned()),
            _ if flag.starts_with("--") => return Err(format!("unknown argument {flag}")),
            _ => words.push(arg),
        }
    }
    let words: Vec<&str> = words.iter().map(|word| word.trim()).collect();
    let (request, own): (Request, &[&str]) = match words.as_slice() {
        ["hosts"] => (Request::Hosts, &[]),
        ["games", host] if !host.is_empty() => (
            Request::Games {
                host: (*host).to_owned(),
                covers: flags.iter().any(|flag| flag == "--covers"),
            },
            &["--covers"],
        ),
        ["wake", host] if !host.is_empty() => (
            Request::Wake {
                host: (*host).to_owned(),
                wait_secs,
            },
            &["--wait"],
        ),
        ["state"] => (
            Request::State {
                watch: !flags.is_empty(),
            },
            &["--watch"],
        ),
        ["settings"] => (
            Request::Settings(change),
            &["--resolution", "--fps", "--bitrate", "--hdr", "--no-hdr"],
        ),
        ["disconnect"] => (Request::Disconnect, &[]),
        ["quit"] => (Request::Quit, &[]),
        ["quit", host, game @ ..] if game.len() <= 1 && !host.is_empty() && !game.contains(&"") => {
            let game = game.first().map(|game| (*game).to_owned());
            let host = (*host).to_owned();
            (Request::QuitOn { host, game }, &[])
        }
        _ => return Err(USAGE.into()),
    };
    match flags.iter().find(|flag| !own.contains(&flag.as_str())) {
        Some(flag) => Err(format!("json {} does not take {flag}", words[0])),
        None => Ok(request),
    }
}

/// One setting from its text, in the ranges the settings page offers.
fn set_value(change: &mut SettingsChange, flag: &str, value: &str) -> Option<()> {
    let within = |text: &str, range: std::ops::RangeInclusive<u32>| {
        text.parse::<u32>().ok().filter(|n| range.contains(n))
    };
    match (flag, value) {
        ("--resolution", "native") => change.resolution = Some((0, 0)),
        ("--resolution", size) => {
            let (width, height) = size.split_once('x')?;
            change.resolution = Some((within(width, 320..=7680)?, within(height, 240..=4320)?));
        }
        ("--fps", "display") => change.fps = Some(0),
        ("--fps", fps) => change.fps = Some(within(fps, 10..=500)?),
        ("--bitrate", "auto") => change.bitrate_kbps = Some(0),
        (_, kbps) => {
            let most = nightjar_policy::bitrate::MAX_BITRATE_KBPS;
            change.bitrate_kbps = Some(within(kbps, 500..=most)?);
        }
    }
    Some(())
}

/// Prints the answer and says what the process exits with: 0, or 1 when it could not be done.
pub fn run(request: &Request) -> i32 {
    if *request == (Request::State { watch: true }) {
        // Until the reader is gone.
        loop {
            let seen = ask(&Question::State).map(state);
            let failed = seen.is_err();
            if !print(&reply(seen)) {
                return 0;
            }
            if failed {
                // No channel now is none in a second.
                return 1;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    let result = answer(request);
    let failed = result.is_err();
    print(&reply(result));
    i32::from(failed)
}

fn print(value: &Value) -> bool {
    let mut out = std::io::stdout();
    writeln!(out, "{value}").and_then(|()| out.flush()).is_ok()
}

/// The object every answer is: what it is written for, whether it went well, and its own fields.
fn reply(result: Result<Value, Refusal>) -> Value {
    let mut object = Map::new();
    object.insert("interface".into(), INTERFACE.into());
    object.insert("nightjar".into(), crate::VERSION.into());
    object.insert("ok".into(), result.is_ok().into());
    match result {
        Ok(Value::Object(fields)) => object.extend(fields),
        Ok(_) => {}
        Err(Refusal { code, message }) => {
            object.insert("error".into(), json!({ "code": code, "message": message }));
        }
    }
    Value::Object(object)
}

/// Asks the open windows.
fn ask(question: &Question) -> Result<Vec<Heard>, Refusal> {
    ask_all(question).map_or_else(
        || {
            refuse(
                "no_channel",
                "Nightjar's windows cannot be asked from here; on Linux that needs XDG_RUNTIME_DIR",
            )
        },
        Ok,
    )
}

fn answer(request: &Request) -> Result<Value, Refusal> {
    // What works without Nightjar's files.
    match request {
        Request::State { .. } => return ask(&Question::State).map(state),
        Request::Disconnect => return left(ask(&Question::Disconnect)?),
        Request::Quit => {
            let stream = only_stream(ask(&Question::State)?)?;
            return left(ask(&quit_of(&stream))?);
        }
        _ => {}
    }
    let store = match Store::open() {
        Ok(store) => store,
        Err(e) => return refuse("no_config", format!("no config directory: {e}")),
    };
    if let Request::QuitOn { host, game } = request {
        return quit(&store, host, game.as_deref());
    }
    if app_locked(&store) {
        return locked();
    }
    match request {
        Request::Hosts => {
            let records = saved_pcs(&store);
            let seen = match saved_identity(&store) {
                Ok(identity) => probe_all(&records, PROBE_LIMIT, move |record, address| {
                    ask_pc(&identity, record, address)
                }),
                // Nothing was ever paired: the list says so for each PC.
                Err(_) => records.iter().map(|_| None).collect(),
            };
            let hosts: Vec<Value> = records
                .iter()
                .zip(&seen)
                .map(|(record, seen)| {
                    host_json(record, seen.as_ref(), &saved_games(&store, record))
                })
                .collect();
            Ok(json!({ "hosts": hosts }))
        }
        Request::Games { host, covers } => games(&store, host, *covers),
        Request::Wake { host, wait_secs } => {
            let records = saved_pcs(&store);
            let record = named(&records, host)?;
            let Some(seconds) = *wait_secs else {
                if !record.can_wake() {
                    return refuse(
                        "cannot_wake",
                        "Nightjar knows no network card to wake this PC by",
                    );
                }
                return match crate::wol::wake(record) {
                    Ok(()) => Ok(json!({})),
                    Err(why) => refuse("failed", why),
                };
            };
            let identity = saved_identity(&store).or_else(|why| refuse("no_identity", why))?;
            wake_and_wait(
                record,
                Duration::from_secs(seconds),
                WAKE_POLL,
                crate::wol::wake,
                |r, limit| {
                    let asking = identity.clone();
                    probe_all(std::slice::from_ref(r), limit, move |rec, address| {
                        ask_pc(&asking, rec, address)
                    })
                    .pop()
                    .flatten()
                },
                std::thread::sleep,
            )
        }
        Request::Settings(change) => {
            settings(&store, change, || ask(&Question::Settings(change.clone())))
        }
        Request::State { .. } | Request::Disconnect | Request::Quit | Request::QuitOn { .. } => {
            Ok(json!({}))
        }
    }
}

fn locked<T>() -> Result<T, Refusal> {
    refuse(
        "locked",
        "not available while the PIN locks the whole of Nightjar (Settings, PIN lock)",
    )
}

fn app_locked(store: &Store) -> bool {
    let pin = crate::pin_clock::open_store(store.dir());
    pin.has_pin() && pin.mode() == nightjar_policy::pin::Mode::App
}

/// Wakes `record` and waits up to `limit` for it to answer as ready.
///
/// An already-reachable PC returns immediately without sending a wake packet. If it does not
/// answer yet, `send_wake` is called once (unless `record` has no wake card), then `probe` runs
/// until the PC answers or `limit` expires.
fn wake_and_wait(
    record: &HostRecord,
    limit: Duration,
    poll: Duration,
    send_wake: impl FnOnce(&HostRecord) -> Result<(), String>,
    mut probe: impl FnMut(&HostRecord, Duration) -> Option<Seen>,
    mut pause: impl FnMut(Duration),
) -> Result<Value, Refusal> {
    let ready = |seen: &Seen| -> Result<Value, Refusal> {
        if seen.paired == Some(false) {
            return refuse(
                "unpaired",
                format!(
                    "{} no longer knows this device; pair it again in Nightjar",
                    name_of(record)
                ),
            );
        }
        let state = if seen.info.current_game != 0 {
            "playing"
        } else {
            "on"
        };
        Ok(json!({ "ready": true, "state": state }))
    };
    let timeout = || {
        refuse(
            "timeout",
            format!(
                "{} did not answer within {} seconds",
                name_of(record),
                limit.as_secs()
            ),
        )
    };
    let deadline = Instant::now() + limit;
    if let Some(seen) = probe(record, PROBE_LIMIT.min(limit)) {
        return ready(&seen);
    }
    if !record.can_wake() {
        return refuse(
            "cannot_wake",
            "Nightjar knows no network card to wake this PC by",
        );
    }
    if let Err(why) = send_wake(record) {
        return refuse("failed", why);
    }
    let mut probed_after_wake = false;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            if !probed_after_wake && let Some(seen) = probe(record, PROBE_LIMIT.min(limit)) {
                return ready(&seen);
            }
            return timeout();
        }
        // When less than one poll period remains, sleep half of it so at least one probe runs
        // inside the deadline even for `--wait 1`.
        let step = if !probed_after_wake && left <= poll {
            left / 2
        } else {
            poll.min(left)
        };
        if !step.is_zero() {
            pause(step);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() && probed_after_wake {
            return timeout();
        }
        probed_after_wake = true;
        if let Some(seen) = probe(record, PROBE_LIMIT.min(left)) {
            return ready(&seen);
        }
    }
}

/// The paired PC a program names.
fn named<'a>(records: &'a [HostRecord], host: &str) -> Result<&'a HostRecord, Refusal> {
    find_record(records, host).or_else(|why| refuse("no_such_host", why))
}

/// A PC's answer, and the address it came from.
#[derive(Clone, Debug)]
struct Seen {
    address: String,
    /// Whether the PC still knows this device; None when it did not say so in a way that counts.
    paired: Option<bool>,
    info: ServerInfo,
}

fn ask_pc(identity: &Arc<ClientIdentity>, record: &HostRecord, address: &str) -> Option<Seen> {
    use nightjar_core::http::InfoPath;
    let client = crate::hosts::client_for(identity, record, address).ok()?;
    let (info, path) = client.server_info_polled(false).ok()?;
    record.check_server_id(&info.unique_id).ok()?;
    Some(Seen {
        address: address.to_owned(),
        paired: match path {
            InfoPath::Pinned => Some(info.paired),
            InfoPath::Refused => Some(false),
            _ => None,
        },
        info,
    })
}

/// Asks every PC at each of its addresses at once and keeps each one's first answer. A PC that is
/// off costs `limit` once, however many of them there are.
fn probe_all<T: Send + 'static>(
    records: &[HostRecord],
    limit: Duration,
    probe: impl Fn(&HostRecord, &str) -> Option<T> + Send + Sync + 'static,
) -> Vec<Option<T>> {
    let probe = Arc::new(probe);
    let (sender, answers) = channel();
    let mut waiting = vec![0_usize; records.len()];
    let mut seen: Vec<Option<T>> = records.iter().map(|_| None).collect();
    for (index, record) in records.iter().enumerate() {
        for address in crate::hosts::poll_addresses(record) {
            let (probe, sender, record) = (probe.clone(), sender.clone(), record.clone());
            let asked = std::thread::Builder::new()
                .name("json-probe".into())
                .spawn(move || {
                    let _ = sender.send((index, probe(&record, &address)));
                });
            waiting[index] += usize::from(asked.is_ok());
        }
    }
    let deadline = Instant::now() + limit;
    while (0..records.len()).any(|i| seen[i].is_none() && waiting[i] > 0) {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok((index, answer)) = answers.recv_timeout(left) else {
            break;
        };
        waiting[index] -= 1;
        if seen[index].is_none() {
            seen[index] = answer;
        }
    }
    seen
}

/// A game as Nightjar's files or the PC list it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Game {
    id: i32,
    uuid: String,
    name: String,
    /// The version its cover is kept under ([`Store::art_path`]).
    art: String,
}

impl Game {
    fn is(&self, id: i32, uuid: Option<&str>) -> bool {
        match uuid.filter(|uuid| !uuid.is_empty() && !self.uuid.is_empty()) {
            Some(uuid) => self.uuid.eq_ignore_ascii_case(uuid),
            None => self.id == id,
        }
    }
}

/// The PC's games as it last listed them.
fn saved_games(store: &Store, record: &HostRecord) -> Vec<Game> {
    games_with_art(store, record, None)
}

/// The launcher prefers the native library's versions. A saved classic app list is
/// only for an offline PC: its ArtVersion may predate the live list's.
fn games_with_art(store: &Store, record: &HostRecord, live: Option<Vec<Game>>) -> Vec<Game> {
    let Some(library) = store.library(&record.unique_id) else {
        if let Some(live) = live {
            return live;
        }
        let saved = store
            .classic_apps(&record.unique_id)
            .unwrap_or(ClassicApps {
                version: 0,
                apps: Vec::new(),
            });
        return listed(saved);
    };
    let saved: Vec<Game> = library
        .library
        .games
        .iter()
        .enumerate()
        .filter(|(index, _)| {
            let extra = library.extra_for(*index);
            extra.added && extra.launchable != Some(false)
        })
        .map(|(_, game)| Game {
            id: game.app_id as i32,
            uuid: game.install_id.clone(),
            name: game.title.clone(),
            art: game.artwork.version.clone(),
        })
        .collect();
    match live {
        Some(live) => with_saved_art(live, &saved),
        None => saved,
    }
}

fn listed(apps: ClassicApps) -> Vec<Game> {
    let apps = apps.apps.into_iter();
    apps.map(|app| Game {
        id: app.id,
        uuid: app.uuid,
        name: app.name,
        art: app.art_version,
    })
    .collect()
}

/// The PC's name on this device.
fn name_of(record: &HostRecord) -> &str {
    let alias = record.alias.as_deref().unwrap_or_default();
    [alias, record.name.as_str(), record.address.as_str()]
        .into_iter()
        .find(|name| !name.is_empty())
        .unwrap_or_default()
}

/// The UUID of the game a PC runs: the PC's word, else that of the list it sent.
fn running_uuid<'a>(info: &'a ServerInfo, games: &'a [Game]) -> &'a str {
    let said = info.current_game_uuid.as_deref();
    let game = games.iter().find(|game| game.is(info.current_game, said));
    said.or(game.map(|game| game.uuid.as_str()))
        .unwrap_or_default()
}

fn host_json(record: &HostRecord, seen: Option<&Seen>, games: &[Game]) -> Value {
    let paired = record.server_certificate.is_some() && seen.and_then(|s| s.paired).unwrap_or(true);
    let running = seen.map(|s| &s.info).filter(|info| info.current_game != 0);
    let state = match (paired, seen.is_some(), running.is_some()) {
        (false, ..) => "unpaired",
        (_, false, _) => "away",
        (_, _, true) => "playing",
        _ => "on",
    };
    json!({
        "id": record.unique_id,
        "name": name_of(record),
        "state": state,
        "can_wake": record.can_wake(),
        "running": running.map(|info| {
            let uuid = info.current_game_uuid.as_deref();
            let game = games.iter().find(|game| game.is(info.current_game, uuid));
            json!({
                "id": info.current_game,
                "uuid": running_uuid(info, games),
                "name": game.map(|game| game.name.as_str()),
            })
        }),
    })
}

fn games(store: &Store, host: &str, covers: bool) -> Result<Value, Refusal> {
    let records = saved_pcs(store);
    let record = named(&records, host)?;
    let identity = saved_identity(store).or_else(|why| refuse("no_identity", why))?;
    let asking = identity.clone();
    let seen = probe_all(
        std::slice::from_ref(record),
        PROBE_LIMIT,
        move |r, address| ask_pc(&asking, r, address),
    )
    .pop()
    .flatten();
    if seen.as_ref().is_some_and(|seen| seen.paired == Some(false)) {
        return refuse(
            "unpaired",
            format!(
                "{} no longer knows this device; pair it again in Nightjar",
                name_of(record)
            ),
        );
    }
    let client = seen
        .as_ref()
        .and_then(|seen| crate::hosts::client_for(&identity, record, &seen.address).ok());
    let live = match (&client, &seen) {
        (Some(client), Some(seen)) => match client.app_list(&seen.info.capabilities) {
            Ok(apps) => Some(listed(ClassicApps::of(&apps))),
            Err(e) => return refuse("failed", crate::hosts::describe(&e)),
        },
        _ => None,
    };
    let away = live.is_none();
    let list = games_with_art(store, record, live);
    if let Some(client) = client.as_ref().filter(|_| covers) {
        fetch_covers(store, record, &list, |id| client.box_art(id).ok());
    }
    let running = seen
        .as_ref()
        .map(|s| &s.info)
        .filter(|info| info.current_game != 0);
    let can_quit = running.is_some_and(|info| {
        let game = info.current_game as u32;
        info.capabilities.confirmed_quit(game).is_ok()
    });
    let marks = Marks::of(store, record);
    let games: Vec<Value> = list
        .iter()
        .map(|game| {
            let running = running
                .is_some_and(|info| game.is(info.current_game, info.current_game_uuid.as_deref()));
            let mut told = game_json(store, record, game, running, &marks);
            told["can_quit"] = json!(running && can_quit);
            told
        })
        .collect();
    Ok(json!({ "host": record.unique_id, "live": !away, "games": games }))
}

/// The library's cover versions for the games it lists too, as the launcher asks for them.
fn with_saved_art(mut live: Vec<Game>, saved: &[Game]) -> Vec<Game> {
    for game in &mut live {
        if let Some(known) = saved.iter().find(|known| known.id == game.id)
            && !known.art.is_empty()
        {
            game.art.clone_from(&known.art);
        }
    }
    live
}

/// What the player did with the games of one PC on this device.
struct Marks {
    favourites: Vec<Favourite>,
    hidden: Vec<Favourite>,
    played: Vec<(Favourite, u64)>,
}

impl Marks {
    fn of(store: &Store, record: &HostRecord) -> Self {
        let here = |list: Vec<Favourite>| {
            let list = list.into_iter();
            list.filter(|f| f.host == record.unique_id).collect()
        };
        let recents = store.recents().into_iter();
        Self {
            favourites: here(store.favourites()),
            hidden: here(store.hidden_games()),
            played: recents
                .filter(|recent| recent.host == record.unique_id)
                .map(|recent| {
                    let game = Favourite {
                        host: recent.host,
                        install_id: recent.install_id,
                        app_id: recent.app_id,
                        title: recent.title,
                    };
                    (game, recent.at)
                })
                .collect(),
        }
    }
}

fn game_json(
    store: &Store,
    record: &HostRecord,
    game: &Game,
    running: bool,
    marks: &Marks,
) -> Value {
    let this = Favourite {
        host: record.unique_id.clone(),
        install_id: game.uuid.clone(),
        app_id: game.id as u32,
        title: game.name.clone(),
    };
    let marked = |list: &[Favourite]| list.iter().any(|f| f.same_game_or_bare(&this));
    let played = marks
        .played
        .iter()
        .filter(|(f, _)| f.same_game_or_bare(&this));
    json!({
        "id": game.id,
        "uuid": game.uuid,
        "name": game.name,
        "running": running,
        "favourite": marked(&marks.favourites),
        "hidden": marked(&marks.hidden),
        "last_played": played.map(|(_, at)| *at).max(),
        "cover": cover_file(store, game, this),
    })
}

/// The cover Nightjar shows of `game`: the picture chosen for it on this device, else the PC's kept
/// one, unless that is the grey stand-in for none.
fn cover_file(store: &Store, game: &Game, this: Favourite) -> Option<String> {
    let pictures = ChosenPictures::open(store.dir());
    let pcs = store.art_path(&this.host, game.id, &game.art);
    let path = match pictures.of(&this.into()) {
        Some(Choice::Picture(name)) => pictures.path(&name),
        Some(Choice::OwnTile) => return None,
        None => pcs,
    };
    let file = std::fs::File::open(&path).ok()?;
    let meta = file.metadata().ok()?;
    (meta.is_file() && real_cover(meta.len(), file))
        .then(|| path.into_os_string().into_string().ok())
        .flatten()
}

/// Decky asks for the whole library, even when only the first twelve covers are on screen.
/// Only a file the size of a built-in picture needs a content check.
fn real_cover(size: u64, mut file: impl std::io::Read) -> bool {
    if !nightjar_policy::game_info::built_in::BUILT_IN
        .iter()
        .any(|picture| picture.bytes == size)
    {
        return true;
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).is_ok() && !nightjar_core::http::is_placeholder_box_art(&bytes)
}

/// Loads the covers that are not kept yet into the launcher's cache, a few at once.
fn fetch_covers(
    store: &Store,
    record: &HostRecord,
    games: &[Game],
    load: impl Fn(i32) -> Option<Vec<u8>> + Sync,
) {
    let missing: Vec<(i32, std::path::PathBuf)> = games
        .iter()
        .map(|game| {
            (
                game.id,
                store.art_path(&record.unique_id, game.id, &game.art),
            )
        })
        .filter(|(_, path)| !path.exists())
        .collect();
    let next = AtomicUsize::new(0);
    let began = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..COVER_WORKERS.min(missing.len()) {
            scope.spawn(|| {
                while began.elapsed() < COVERS_LIMIT
                    && let Some((id, path)) = missing.get(next.fetch_add(1, Ordering::Relaxed))
                {
                    if let Some(bytes) = load(*id).filter(|bytes| crate::hosts::is_cover(bytes)) {
                        crate::hosts::keep_cover(path, &bytes);
                    }
                }
            });
        }
    });
}

/// The one stream of all windows, for a request that names none.
fn only_stream(windows: Vec<Heard>) -> Result<Box<StreamState>, Refusal> {
    if windows.contains(&Heard::Silent) {
        return busy();
    }
    let mut streams = windows.into_iter().filter_map(|heard| match heard {
        Heard::Answer(Answer::State { stream, .. }) => stream,
        _ => None,
    });
    match (streams.next(), streams.next()) {
        (Some(stream), None) => Ok(stream),
        (None, _) => refuse("no_stream", "Nightjar is not streaming"),
        _ => refuse(
            "several_streams",
            "more than one Nightjar window streams; name the PC and its game",
        ),
    }
}

/// Quits exactly this stream's game.
fn quit_of(stream: &StreamState) -> Question {
    Question::Quit {
        host: stream.host.clone(),
        game: Some(stream.game_id.to_string()),
    }
}

/// The game a PC runs, to quit it: it runs one, it is the one named, and this device may quit it. A PC
/// that names its game for Quit names it only to the device that may; an older PC decides when asked.
fn may_quit(
    record: &HostRecord,
    info: &ServerInfo,
    games: &[Game],
    named: Option<&str>,
) -> Result<Option<GameTarget>, Refusal> {
    if info.current_game == 0 {
        return refuse("not_running", format!("{} runs no game", name_of(record)));
    }
    if named.is_some_and(|named| !is_game(named, info.current_game, running_uuid(info, games))) {
        return other_game();
    }
    match info.capabilities.confirmed_quit(info.current_game as u32) {
        Ok(target) => Ok(target),
        Err(_) if info.capabilities.quit_target().is_some() => other_game(),
        Err(_) => other_device(),
    }
}

fn other_device<T>() -> Result<T, Refusal> {
    refuse("other_device", "the game belongs to another device")
}

fn other_game<T>() -> Result<T, Refusal> {
    refuse("other_game", "another game runs now; nothing was quit")
}

/// Quits the PC's game, if it is `game`: through the window that streams it, else by asking the PC.
fn quit(store: &Store, host: &str, game: Option<&str>) -> Result<Value, Refusal> {
    let records = saved_pcs(store);
    let locked_app = app_locked(store);
    let record = match named(&records, host) {
        Err(_) if locked_app => return locked(),
        found => found?,
    };
    let windows = ask(&Question::Quit {
        host: record.unique_id.clone(),
        game: game.map(ToOwned::to_owned),
    })?;
    match left(windows) {
        // No window streams from it.
        Err(refusal) if refusal.code == "no_stream" => {}
        come_to => return come_to,
    }
    if locked_app {
        return locked();
    }
    let identity = saved_identity(store).or_else(|why| refuse("no_identity", why))?;
    let asking = identity.clone();
    let seen = probe_all(
        std::slice::from_ref(record),
        PROBE_LIMIT,
        move |r, address| ask_pc(&asking, r, address),
    );
    let Some(Some(seen)) = seen.first() else {
        return refuse("away", format!("{} does not answer", name_of(record)));
    };
    let target = may_quit(record, &seen.info, &saved_games(store, record), game)?;
    let quit = crate::hosts::client_for(&identity, record, &seen.address)
        .or_else(|why| refuse("failed", why))?
        .cancel_game(target.as_ref());
    match quit {
        Ok(true) => Ok(json!({})),
        Ok(false) => refuse("failed", "the PC declined to quit the game"),
        Err(nightjar_core::http::Error::Status { code: 599, .. }) => other_device(),
        // It changed since the PC was asked what it runs.
        Err(nightjar_core::http::Error::Status { code: 409, .. }) if target.is_some() => {
            other_game()
        }
        Err(e) => refuse("failed", crate::hosts::describe(&e)),
    }
}

/// What the windows stream: `open` is whether there is one at all.
fn state(windows: Vec<Heard>) -> Value {
    let open = !windows.is_empty();
    let mut starting = false;
    let mut shown: Option<Box<StreamState>> = None;
    for heard in windows {
        if let Heard::Answer(Answer::State {
            starting: s,
            stream,
        }) = heard
        {
            starting |= s;
            shown = shown.or(stream);
        }
    }
    json!({ "open": open, "starting": starting && shown.is_none(), "stream": shown })
}

/// What leaving a stream came to, from every window's word.
fn left(windows: Vec<Heard>) -> Result<Value, Refusal> {
    let any = |answer: &Answer| {
        let mut heard = windows.iter();
        heard.any(|heard| matches!(heard, Heard::Answer(a) if a == answer))
    };
    if any(&Answer::Done) {
        Ok(json!({}))
    } else if any(&Answer::OtherGame) {
        other_game()
    } else if any(&Answer::Locked) {
        window_locked()
    } else if windows.contains(&Heard::Silent) {
        busy()
    } else {
        refuse("no_stream", "Nightjar is not streaming")
    }
}

fn busy<T>() -> Result<T, Refusal> {
    refuse("busy", "Nightjar's window did not answer; try again")
}

/// Nightjar's window asks for its PIN right now.
fn window_locked<T>() -> Result<T, Refusal> {
    refuse(
        "locked",
        "Nightjar asks for its PIN; unlock it in its window",
    )
}

/// The settings as their file has them, after the change. The windows take the change into what they
/// hold first: one that did not would undo it with its next save. The file is read just before it is
/// written, so only the change is new in it.
fn settings(
    store: &Store,
    change: &SettingsChange,
    tell_windows: impl FnOnce() -> Result<Vec<Heard>, Refusal>,
) -> Result<Value, Refusal> {
    let changes = *change != SettingsChange::default();
    if changes {
        for heard in tell_windows()? {
            match heard {
                Heard::Answer(Answer::Done) => {}
                Heard::Answer(Answer::Locked) => return window_locked(),
                _ => return busy(),
            }
        }
    }
    let mut settings = store.settings();
    if changes {
        change.apply(&mut settings);
        // Saved is what is in the file: a save that waits for a window can still fail.
        let saved = store.save_settings(&settings);
        if let Err(e) = saved.and_then(|()| store.finish_saves()) {
            return refuse("failed", format!("the settings could not be saved: {e}"));
        }
    }
    Ok(json!({ "settings": {
        "width": settings.width,
        "height": settings.height,
        "native_scale": settings.native_scale,
        "fps": settings.fps,
        "bitrate_kbps": settings.bitrate_kbps,
        "hdr": settings.hdr,
    } }))
}

#[cfg(test)]
mod tests;
