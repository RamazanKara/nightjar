//! Any page in any window, look and language as a picture, from a list of scenes, so another set of pictures
//! needs no new build:
//! `NIGHTJAR_SHOTS=<dir> cargo test -p nightjar-desktop-ui --lib scene_screenshots -- --ignored` reads
//! `<dir>/scenes.txt`, or without one the list beside this file, which has every page.
//!
//! A line is one picture: its name, its window with the scale it is drawn at, its look and whatever else it
//! has, then what the demo's driver does in it ([`super::demo::parse`]):
//!
//! ```text
//! home-night 1280x800@1.5 night | go home
//! game-tv-de 960x540@2 day tv input=remote lang=German art=cover | go game; key ArrowDown
//! phone 393x852@2 night safe=47,34 idle | go home; wheel -200
//! ```
//!
//! `open <title>` goes to the page of that game, `press <words>` stands for a click on what is called that,
//! `write <text>` for typing it, and `ask <dialog>` opens a dialog that only the app itself can:
//! `backup-save`, `backup-open`, `backup-review`, `moonlight` or `shortcut`. `ask pc-menu` opens the PC's menu.
//!
//! Looks are `night`, `day`, `oled` and `hc`. `art=cover` and `art=none` take the game on the stage or on the
//! page its wide art and all of it, `long` gives it a long title, `idle` ends it, `empty` leaves the PC without games and
//! `work` lets it offer Work, `moonlight` finds Moonlight on this computer, `usb` leaves the PC one step away from
//! USB devices. On the first page `settled` is a search that found no PC in its time, `offline` a device without a
//! network and `cellular` one on mobile data only. `tv`, `touch` and `safe=<top>,<bottom>` are the device's.
//! `half` puts a horizontal fold at the middle of a touch screen and reserves room for the navigation rail.
//! `profiles` brings three profiles of the player's own, the first of them in use.
//! `covers=` says what "Choose picture" finds (`list`, `none`, `nokey`, `offline`, `refused`), or that the game has a
//! picture somebody chose already (`chosen`) or Nightjar's own tile (`own`).
//! `monitors=<n>` is how many monitors the PC offers a stream to start on.
//! `games=<n>` is how many games the PC has, the one on the stage among them, `stars=<n>` how many of them are favourites, and
//! `wide=<file>` is another picture for the game on the stage.
//! `away` reaches the first PC over the internet and the second through Tailscale.
//! `plugin=<id>` gives the launcher the look of one of the bundled plugins, `plugin=<id>/<palette>` in one of its colours.
//! `pad=xbox`, `pad=playstation` or `pad=nintendo` connects a controller, and the step `play` holds some of its buttons.
//! `film` keeps every frame from the first step on, motion included, as `<name>-0000.png` and on, 20 to the second
//! or as many as `film=30` says; `wait <frames>` lets time pass in it, and `play <frames>` has the controller in use.
//!
//! `NIGHTJAR_SHOTS_BEHIND` names a picture to stand behind the stream menu in place of the Racing Game.

use std::time::{Duration, Instant};

use nightjar_policy::console::pictures::{Chosen, OWN_TILE, PcApp};
use nightjar_policy::game_info::job::{Reply, Request};
use nightjar_policy::internet_path::InternetPath;

use super::*;
use crate::config::{Language, Theme};
use crate::cover_choice::{CoverService, CoverSource, Listing, SearchState};
use crate::input_source::InputSource;
use crate::pads_view::{PadBrand, PadEntry};
use crate::ui::demo::{COVERS, GAMES, Page, Step, decoded, parse};
use crate::ui::safe_area::{MobileContext, SafeAreaInsets, set_mobile_context};

const LONG_TITLE: &str = "The Long Road Beyond the Northern Mountains: Anniversary Edition";

/// The PC's monitors with `monitors=`; the second is one that tells no name of its own.
const MONITORS: [&str; 3] = ["LG ULTRAGEAR+", "", "DELL U2720Q"];

/// One line of the list.
#[derive(Debug)]
struct Scene {
    name: String,
    size: Vec2,
    scale: f32,
    look: (Theme, bool),
    language: Language,
    /// The art of the game on the stage: wide art, a cover, or none.
    art: String,
    /// What "Choose picture" finds, or that somebody has chosen before.
    covers: String,
    /// The flags as they stand in the line.
    has: Vec<String>,
    safe: (f32, f32),
    input: Option<InputSource>,
    /// The controller that is connected.
    pad: Option<PadBrand>,
    /// The bundled plugin whose look the launcher has; None for Nightjar's own.
    plugin: Option<String>,
    /// How many monitors the PC offers; None from a PC that offers no choice.
    monitors: Option<usize>,
    games: Option<usize>,
    stars: usize,
    wide: Option<String>,
    /// The frames a second of a film.
    rate: f64,
    steps: Vec<Do>,
}

/// One thing that happens in a scene.
#[derive(Debug, PartialEq)]
enum Do {
    /// A step of the demo's driver.
    Demo(Step),
    /// The page of the game of this title.
    Open(String),
    /// A click on what is called this.
    Press(String),
    Write(String),
    /// A dialog the app opens in answer to a command.
    Ask(String),
    /// This many frames in which nothing is done.
    Wait(usize),
    /// Buttons and a stick of the connected controller go down.
    Play,
    /// This many frames of the controller in use. They end as they began.
    Played(usize),
}

fn scene(line: &str) -> Result<Scene, String> {
    let (head, steps) = line.split_once('|').unwrap_or((line, "go home"));
    let mut words = head.split_whitespace();
    let mut next = |what: &str| words.next().ok_or_else(|| format!("{line:?}: {what}?"));
    let name = next("a name")?.to_owned();
    let window = next("a window")?;
    let (size, scale) = window.split_once('@').unwrap_or((window, "1"));
    let number = |text: &str| {
        text.parse::<f32>()
            .map_err(|_| format!("{line:?}: {text:?} is no number"))
    };
    let (w, h) = size
        .split_once('x')
        .ok_or_else(|| format!("{line:?}: a window is 1280x800"))?;
    let look = match next("a look")? {
        "night" => (Theme::Dark, false),
        "day" => (Theme::Light, false),
        "oled" => (Theme::Oled, false),
        "hc" => (Theme::Dark, true),
        other => return Err(format!("{line:?}: no look is called {other:?}")),
    };
    let mut scene = Scene {
        name,
        size: vec2(number(w)?, number(h)?),
        scale: number(scale)?,
        look,
        language: Language::English,
        art: "wide".into(),
        covers: "list".into(),
        has: Vec::new(),
        safe: (0.0, 0.0),
        input: None,
        pad: None,
        plugin: None,
        monitors: None,
        games: None,
        stars: 0,
        wide: None,
        rate: 20.0,
        steps: Vec::new(),
    };
    for word in words {
        match word.split_once('=') {
            Some(("lang", name)) => {
                scene.language = Language::ALL
                    .into_iter()
                    .find(|l| format!("{l:?}") == name)
                    .ok_or_else(|| format!("{line:?}: no language is called {name:?}"))?;
            }
            Some(("art", art @ ("wide" | "cover" | "none"))) => scene.art = art.into(),
            Some((
                "covers",
                covers @ ("list" | "none" | "nokey" | "offline" | "refused" | "chosen" | "own"),
            )) => scene.covers = covers.into(),
            Some(("safe", insets)) => {
                let (top, bottom) = insets.split_once(',').unwrap_or((insets, "0"));
                scene.safe = (number(top)?, number(bottom)?);
            }
            Some(("input", "remote")) => scene.input = Some(InputSource::Remote),
            Some(("input", device)) => match parse(&format!("input {device}"))? {
                Step::Input(source) => scene.input = Some(source),
                _ => unreachable!("an input"),
            },
            None if [
                "long",
                "idle",
                "empty",
                "work",
                "tv",
                "touch",
                "half",
                "moonlight",
                "usb",
                "usbready",
                "profiles",
                "film",
                "settled",
                "offline",
                "cellular",
                "away",
            ]
            .contains(&word) =>
            {
                scene.has.push(word.to_owned());
            }
            Some(("film", rate)) => {
                scene.rate = number(rate)?.max(1.0).into();
                scene.has.push("film".into());
            }
            Some(("games", count)) => scene.games = Some(number(count)? as usize),
            Some(("stars", count)) => scene.stars = number(count)? as usize,
            Some(("wide", file)) => scene.wide = Some(file.into()),
            Some(("monitors", count)) => {
                scene.monitors = Some((number(count)? as usize).min(MONITORS.len()));
            }
            Some(("plugin", id)) => {
                let look = id.split('/').next().unwrap_or(id);
                if nightjar_policy::plugin::bundled(look).is_err() {
                    return Err(format!("{line:?}: no plugin is called {id:?}"));
                }
                scene.plugin = Some(id.into());
            }
            Some(("pad", brand)) => {
                scene.pad = Some(match brand {
                    "xbox" => PadBrand::Xbox,
                    "playstation" => PadBrand::PlayStation,
                    "nintendo" => PadBrand::Nintendo,
                    _ => return Err(format!("{line:?}: no controller is called {brand:?}")),
                });
            }
            _ => return Err(format!("{line:?}: {word:?} says nothing")),
        }
    }
    for step in steps.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        scene.steps.push(match step.split_once(' ') {
            Some(("open", title)) => {
                if !GAMES.iter().any(|(name, ..)| *name == title.trim()) {
                    return Err(format!("{line:?}: no game is called {title:?}"));
                }
                Do::Open(title.trim().to_owned())
            }
            Some(("press", name)) => Do::Press(name.trim().to_owned()),
            Some(("ask", name)) => {
                asked(name.trim(), 0)?;
                Do::Ask(name.trim().to_owned())
            }
            Some(("write", text)) => Do::Write(text.trim().to_owned()),
            Some(("wait", frames)) => Do::Wait(number(frames)? as usize),
            Some(("play", frames)) => Do::Played(number(frames)? as usize),
            None if step == "play" => Do::Play,
            _ => Do::Demo(parse(step)?),
        });
    }
    Ok(scene)
}

/// The languages Figtree has no letters for need one of the system's fonts.
pub(in crate::ui) fn load_cjk_font(ctx: &egui::Context) {
    let named = std::env::var_os("NIGHTJAR_SHOTS_JA_FONT").map(std::path::PathBuf::from);
    let known = [
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "C:\\Windows\\Fonts\\YuGothM.ttc",
        "C:\\Windows\\Fonts\\meiryo.ttc",
        "C:\\Windows\\Fonts\\msgothic.ttc",
    ]
    .map(std::path::PathBuf::from);
    let Some(bytes) = named
        .into_iter()
        .chain(known)
        .find_map(|path| std::fs::read(path).ok())
    else {
        return;
    };
    let font = egui::FontData::from_owned(bytes);
    ctx.data_mut(|d| d.insert_temp(crate::theme::fonts_key(), crate::strings::Lang::Ja));
    ctx.set_fonts(crate::theme::definitions(crate::theme::SystemFonts {
        regular: Some(font.clone()),
        semibold: Some(font),
        ..Default::default()
    }));
}

/// A made-up SteamGridDB: the demo's own covers under made-up names, as in the Android demo.
struct DemoCovers(String);

impl DemoCovers {
    fn service(state: &str) -> CoverService {
        let state = state.to_owned();
        CoverService {
            open: Arc::new(move || Arc::new(Self(state.clone()))),
            waker: Arc::new(|| {}),
        }
    }
}

impl CoverSource for DemoCovers {
    fn key(&self) -> String {
        if self.0 == "nokey" { "" } else { "demo" }.into()
    }

    fn ask(&self, request: &Request) -> Reply {
        let data = |json: serde_json::Value| Reply {
            status: 200,
            body: serde_json::json!({"success": true, "total": COVERS.len(), "data": json})
                .to_string(),
            retry_after: None,
        };
        if self.0 == "offline" || self.0 == "refused" {
            return Reply {
                status: if self.0 == "refused" { 401 } else { 0 },
                ..Reply::default()
            };
        }
        let path = request.url.split('?').next().unwrap_or_default();
        if path.contains("/grids/") {
            // Not in the order the library has them.
            let numbers = (0..COVERS.len()).map(|n| (n * 7 + 13) % COVERS.len());
            return data(
                numbers
                    .map(|n| {
                        serde_json::json!({
                            "id": n,
                            "url": format!("https://cdn2.steamgriddb.com/grid/{n}.jpg"),
                            "thumb": format!("https://cdn2.steamgriddb.com/thumb/{n}.jpg"),
                            "author": {"name": "Alex"},
                        })
                    })
                    .collect(),
            );
        }
        let words = path.rsplit('/').next().unwrap_or_default();
        let words = words.replace("%20", " ");
        let games = [
            ("", "", 2016),
            ("", " Quest", 2021),
            ("", " Builder", 2024),
            ("My Little ", "", 0),
        ];
        data(
            games
                .iter()
                .enumerate()
                // Every PC has a Desktop, and no game is called that.
                .filter(|(n, _)| self.0 != "none" && (*n > 0 || words != "Desktop"))
                .map(|(n, (before, after, year))| {
                    let released = if *year == 0 {
                        0
                    } else {
                        (year - 1970) * 31_556_952 + 15_000_000_i64
                    };
                    serde_json::json!({
                        "id": n + 1,
                        "name": format!("{before}{words}{after}"),
                        "release_date": released,
                    })
                })
                .collect(),
        )
    }

    fn small(&self, url: &str, _: u32) -> Option<egui::ColorImage> {
        let number = url.rsplit('/').next()?.strip_suffix(".jpg")?;
        Some(decoded(COVERS.get(number.parse::<usize>().ok()?)?))
    }
}

/// Frames until what "Choose picture" asked for has come.
fn come(f: &mut Frames) {
    let started = Instant::now();
    loop {
        let Dialog::Picture(choice) = &f.l.dialog else {
            return;
        };
        let searching = |s: &crate::cover_choice::Search| s.state == SearchState::Searching;
        if choice.listing != Listing::Searching
            && !choice.search.as_ref().is_some_and(searching)
            && !choice.covers.iter().any(|c| matches!(c.art, Art::Loading))
        {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "no covers came"
        );
        std::thread::sleep(Duration::from_millis(2));
        f.settle();
    }
}

/// The demo as `scene` wants it.
fn dressed(scene: &Scene) -> Frames {
    let has = |flag: &str| scene.has.iter().any(|h| h == flag);
    let first_run = scene.steps.iter().find_map(|step| match step {
        Do::Demo(Step::Go(page @ (Page::FirstRun | Page::FirstRunFound))) => Some(*page),
        _ => None,
    });
    let mut f = match first_run {
        Some(page) => {
            let found = |name: &str| record(name, false, false);
            let mut f = first_run_frames(if page == Page::FirstRunFound {
                vec![found("Game Room PC"), found("Studio PC")]
            } else {
                Vec::new()
            });
            for pc in &mut f.hosts.list {
                pc.reach = Reach::Online;
            }
            f
        }
        None if has("empty") => home_with_stores(&[]),
        None => demo_frames(scene.size),
    };
    f.size = scene.size;
    f.native_ppp = scene.scale;
    f.shots = true;
    if scene.steps.iter().any(|step| matches!(step, Do::Press(_))) {
        f.ctx.enable_accesskit();
    }
    f.pads.pads.extend(scene.pad.map(|brand| PadEntry {
        id: 1,
        index: 0,
        key: "scene".into(),
        name: "Controller".into(),
        brand,
        read_raw: Some(Arc::new(|| (0, [0; 6]))),
    }));
    f.l.tv = has("tv");
    f.l.ios = has("touch") && !has("tv");
    f.l.covers = Some(DemoCovers::service(&scene.covers));
    f.l.demo_video = crate::shot::behind(&f.ctx);
    f.l.settings.theme = scene.look.0;
    f.l.settings.high_contrast = scene.look.1;
    f.l.settings.language = scene.language;
    f.l.settings.reduce_motion = if has("film") {
        crate::config::ReduceMotion::Full
    } else {
        crate::config::ReduceMotion::Reduce
    };
    f.l.network.offline = has("offline");
    f.l.network.cellular = has("cellular");
    if has("settled") {
        let since = Instant::now().checked_sub(Duration::from_secs(60));
        let id = Id::unique("first-run-search-since");
        f.ctx.data_mut(|d| d.insert_temp(id, since));
    }
    if has("moonlight") {
        f.l.from_moonlight = Some(crate::ui::FromMoonlight {
            found: true,
            folder: None,
        });
    }
    if has("profiles") {
        f.l.profiles = Default::default();
        for (name, own) in [
            (
                "Quality",
                r#"{"width":3840,"height":2160,"native_scale":100,"fps":60,"bitrate_kbps":120000,"hdr":true}"#,
            ),
            ("Couch", r#"{"fps":120}"#),
            (
                "Hotel Wi-Fi",
                r#"{"width":1280,"height":720,"native_scale":100,"fps":60}"#,
            ),
        ] {
            let own = serde_json::from_str(own).expect("a profile's settings");
            let id = f.l.profiles.create(name, own).expect("a new name");
            f.l.profiles.active.get_or_insert(id);
        }
    }
    if let Some(source) = scene.input {
        f.l.input_source = source;
    }
    let mobile = MobileContext {
        safe: SafeAreaInsets {
            top: scene.safe.0,
            bottom: scene.safe.1,
            ..SafeAreaInsets::ZERO
        },
        touch_device: has("touch"),
        duo: has("half").then(|| crate::ui::safe_area::Duo {
            fold: Some(egui::Rect::from_min_size(
                egui::pos2(0., scene.size.y / 2. - 10.),
                egui::vec2(scene.size.x, 20.),
            )),
            ..Default::default()
        }),
        ..Default::default()
    };
    set_mobile_context(&f.ctx, mobile.with_rail_room(f.size, false));
    if matches!(
        scene.language,
        Language::Japanese
            | Language::Korean
            | Language::ChineseSimplified
            | Language::ChineseTraditional
    ) {
        load_cjk_font(&f.ctx);
    }
    if let Some(id) = &scene.plugin {
        let (id, palette) = id.split_once('/').unwrap_or((id, ""));
        let choice = nightjar_policy::plugin::Choice {
            id: id.into(),
            palette: palette.into(),
            ..Default::default()
        };
        f.l.select_plugin(&f.ctx, nightjar_policy::plugin::Event::Use { choice });
        // It has been on for a while: nothing says so any more.
        f.l.toast = None;
    }
    if has("away") {
        let paths = [InternetPath::Punched, InternetPath::Tailscale];
        for (pc, path) in f.hosts.list.iter_mut().zip(paths) {
            pc.path_override = Some(path);
        }
    }
    let Some(pc) = f.hosts.list.first_mut() else {
        return f;
    };
    // The game the scene is about: the one whose page it opens, else the one on Home's stage.
    let running = pc.info.as_ref().map_or(0, |info| info.current_game);
    let opened = scene.steps.iter().find_map(|step| match step {
        Do::Open(title) => Some(app_called(title)),
        _ => None,
    });
    let staged = if let Some(app) = opened {
        app as i32
    } else if has("idle") || scene.steps.contains(&Do::Demo(Step::Go(Page::Game))) {
        crate::ui::demo::PLAYED_GAME as i32
    } else {
        running
    };
    if let Some(file) = &scene.wide {
        let art = decoded(&std::fs::read(file).expect("the scene's picture"));
        let soft = crate::ambient::PreparedCover::from_wide(&art);
        let art = f
            .ctx
            .load_texture("scene-wide", art, egui::TextureOptions::LINEAR);
        crate::ambient::register_prepared(&f.ctx, art.id(), soft);
        Arc::make_mut(&mut pc.hero_art).insert(staged, Art::Ready(art));
    }
    if let (Some(count), Some(library)) = (scene.games, pc.native.library.as_mut()) {
        let library = Arc::make_mut(library);
        let (first, rest): (Vec<_>, Vec<_>) = library
            .games
            .drain(..)
            .partition(|game| game.app_id as i32 == staged);
        let mut own: Vec<_> = first.into_iter().chain(rest).collect();
        // The PC's own desktop comes after its games.
        own.sort_by_key(|game| game.title == "Desktop");
        for n in 0..count {
            let mut game = own[n % own.len()].clone();
            let was = game.app_id as i32;
            if n >= own.len() {
                let copy = n / own.len();
                game.app_id += 1000 * copy as u32;
                game.install_id.push_str(&format!("-{copy}"));
                game.game_id = None;
                game.title.push_str(&format!(" {}", copy + 1));
                let app = game.app_id as i32;
                if let Some(art) = pc.art.get(&was).cloned() {
                    Arc::make_mut(&mut pc.art).insert(app, art);
                }
                if let Some(art) = pc.hero_art.get(&was).cloned() {
                    Arc::make_mut(&mut pc.hero_art).insert(app, art);
                }
            }
            library.games.push(game);
        }
        library.revision.push_str("-count");
        let has = |app: u32| library.games.iter().any(|game| game.app_id == app);
        f.l.recents.retain(|recent| has(recent.app_id));
    }
    if scene.stars > 0
        && let Some(library) = pc.native.library.as_ref()
    {
        let starred = library.games.iter().filter(|g| g.title != "Desktop");
        f.l.favourites = starred
            .step_by(3)
            .take(scene.stars)
            .map(|game| crate::config::Favourite {
                host: pc.record.unique_id.clone(),
                install_id: game.install_id.clone(),
                app_id: game.app_id,
                title: game.title.clone(),
            })
            .collect();
    }
    if scene.art != "wide" {
        Arc::make_mut(&mut pc.hero_art).insert(staged, Art::Missing);
    }
    if scene.art == "none" {
        Arc::make_mut(&mut pc.art).insert(staged, Art::Missing);
    }
    if let picture @ ("chosen" | "own") = scene.covers.as_str() {
        let name = if picture == "own" {
            OWN_TILE
        } else {
            "0a0b0c0d-0000-8000-8000-000000000001"
        };
        pc.chosen = Arc::new(vec![Chosen {
            app: PcApp {
                host: pc.record.unique_id.clone(),
                app_id: staged as u32,
                ..PcApp::default()
            },
            picture: (picture == "chosen").then(|| name.to_owned()),
        }]);
        let shown = if picture == "own" {
            Art::Missing
        } else {
            Art::Ready(f.ctx.load_texture(
                "demo-chosen",
                decoded(COVERS[13]),
                egui::TextureOptions::LINEAR,
            ))
        };
        Arc::make_mut(&mut pc.art_versions).insert(staged, name.to_owned());
        let automatic = Arc::make_mut(&mut pc.art).insert(staged, shown);
        f.hosts.automatic_art = automatic.map(|art| (f.hosts.list[0].id, staged, art));
    }
    let Some(pc) = f.hosts.list.first_mut() else {
        return f;
    };
    if let Some(library) = pc.native.library.as_mut() {
        let library = Arc::make_mut(library);
        for game in &mut library.games {
            if has("long") && game.app_id as i32 == staged {
                game.title = LONG_TITLE.into();
            }
            game.running &= !has("idle");
        }
        library.revision.push_str("-scene");
    }
    if has("long") {
        for recent in &mut f.l.recents {
            if recent.app_id as i32 == staged {
                recent.title = LONG_TITLE.into();
            }
        }
    }
    if has("idle")
        && let Some(info) = pc.info.as_mut()
    {
        info.current_game = 0;
    }
    if has("work") {
        let native = files::tests::native(r#""workstation.workspaces.v1""#, false, false);
        if let Some(info) = pc.info.as_mut() {
            crate::hosts::merge_native(info, Some(&native));
        }
        pc.native.work_offered = true;
        pc.native.capabilities = Some(native);
    }
    if has("usb") {
        pc.native.capabilities = Some(usb_native(UsbHostState::NeedsSetup));
    }
    if has("usbready") {
        pc.native.capabilities = Some(usb_native(UsbHostState::Ready));
    }
    if let Some(count) = scene.monitors {
        offer_monitors(&mut f, &MONITORS[..count]);
    }
    f
}

/// The demo game of this title.
fn app_called(title: &str) -> u32 {
    let at = GAMES.iter().position(|(name, ..)| *name == title);
    crate::ui::demo::FIRST_APP + at.expect("read with the list") as u32
}

fn asked(name: &str, pc: u64) -> Result<Dialog, String> {
    Ok(match name {
        "pc-menu" => Dialog::HostOptions { host: pc },
        "backup-save" => Dialog::BackupSave {
            password: String::new(),
            pairings: false,
            error: None,
        },
        "backup-open" => Dialog::BackupOpen {
            password: String::new(),
            error: None,
        },
        "backup-review" => Dialog::BackupReview {
            pcs: 3,
            has_pairings: true,
            pairings: false,
            assistants: false,
        },
        "moonlight" => Dialog::FromMoonlight,
        "shortcut" => Dialog::Shortcut {
            steps: Default::default(),
            id: None,
            name: "Show the desktop".into(),
            chord: "Win + D".into(),
            combo: None,
            error: None,
        },
        _ => return Err(format!("no dialog is called {name:?}")),
    })
}

/// The middle of what a screen reader is told is called `name`: a control before a mere text.
fn middle_of(f: &Frames, name: &str) -> Option<Pos2> {
    let nodes = &f.access.as_ref()?.nodes;
    let mut called = nodes
        .iter()
        .filter(|(_, node)| node.label() == Some(name))
        .filter_map(|(_, node)| {
            let b = node.bounds()?;
            let area = Rect::from_min_max(
                pos2(b.x0 as f32, b.y0 as f32),
                pos2(b.x1 as f32, b.y1 as f32),
            );
            Some((node.role() == egui::Role::Label, area))
        })
        .collect::<Vec<_>>();
    // Words drawn last lie on top: a menu's entry, not the row of that name on the page behind it.
    let words = f.placed.iter().rfind(|(text, ..)| text == name);
    if let Some((_, words, _)) = words
        && called
            .iter()
            .any(|(label, area)| !label && area.contains(words.center()))
    {
        return Some(words.center());
    }
    called.sort_by_key(|(label, _)| *label);
    called.first().map(|(_, area)| area.center())
}

fn act(f: &mut Frames, step: &Do) {
    let step = match step {
        Do::Demo(step) => step,
        Do::Open(title) => {
            let (host, app) = (f.hosts.list[0].id, app_called(title));
            f.l.go(Screen::Game { host, app });
            f.settle();
            f.settle();
            return;
        }
        Do::Press(name) => {
            let at = middle_of(f, name)
                .unwrap_or_else(|| panic!("nothing is called {name:?} in {:?}", f.drawn));
            f.click_at(at, egui::PointerButton::Primary);
            f.settle();
            come(f);
            return;
        }
        Do::Ask(name) => {
            let pc = f.hosts.list[0].id;
            f.l.ask(asked(name, pc).expect("read with the list"));
            f.settle();
            return;
        }
        Do::Write(text) => {
            f.frame(vec![egui::Event::Text(text.clone())]);
            f.settle();
            return;
        }
        Do::Play => {
            // South, the right shoulder and D-pad up, the left stick and the right trigger.
            let held = 1 | 1 << 10 | 1 << 11;
            for pad in &mut f.pads.pads {
                pad.read_raw = Some(Arc::new(move || (held, [21_000, -14_000, 0, 0, 0, 24_000])));
            }
            f.settle();
            return;
        }
        Do::Played(frames) => {
            // The left stick goes round once, the right trigger is pulled twice, and the face buttons go down in turn.
            for n in 0..*frames {
                let turn = n as f32 / *frames as f32 * std::f32::consts::TAU;
                let stick = |v: f32| (v * 26_000.0) as i16;
                let pull = ((1.0 - (2.0 * turn).cos()) * 16_000.0) as i16;
                let axes = [stick(turn.sin()), stick(-turn.cos()), 0, 0, 0, pull];
                let quarter = n * 4 / *frames;
                let down = (n * 8 / *frames) % 2 == 1;
                let held = if down { 1 << [0, 1, 3, 2][quarter] } else { 0 };
                for pad in &mut f.pads.pads {
                    pad.read_raw = Some(Arc::new(move || (held, axes)));
                }
                f.frame(Vec::new());
            }
            return;
        }
        Do::Wait(frames) => {
            for _ in 0..*frames {
                f.frame(Vec::new());
            }
            return;
        }
    };
    match step {
        Step::Go(Page::FirstRun | Page::FirstRunFound) => {
            f.l.go(Screen::Hosts);
            f.settle();
        }
        Step::Go(page) => demo_page(f, *page),
        Step::Key(key) => {
            f.press(*key);
            come(f);
        }
        Step::Click(x, y) => {
            f.click_at(pos2(*x, *y), egui::PointerButton::Primary);
        }
        Step::Pointer(x, y) => {
            f.frame(vec![egui::Event::PointerMoved(pos2(*x, *y))]);
        }
        Step::Wheel(points) => {
            let middle = (f.size / 2.0).to_pos2();
            wheel(f, middle, *points);
            come(f);
        }
        Step::Input(source) => f.l.input_source = *source,
        Step::Contrast(on) => f.l.settings.high_contrast = *on,
        Step::Setting(key, value) => {
            let mut values = serde_json::to_value(&f.l.settings).expect("settings serialize");
            values[key.as_str()] = value.clone();
            f.l.settings = serde_json::from_value(values).expect("a setting of this kind");
        }
        other => panic!("a scene has no {other:?}"),
    }
}

#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn scene_screenshots() {
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    let list = std::fs::read_to_string(dir.join("scenes.txt"))
        .unwrap_or_else(|_| include_str!("scenes.txt").to_owned());
    let scenes: Vec<Scene> = list
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| scene(line).unwrap_or_else(|why| panic!("{why}")))
        .collect();
    let waiting = std::sync::Mutex::new(scenes.iter());
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get().min(6));
    std::thread::scope(|threads| {
        for _ in 0..workers {
            threads.spawn(|| {
                loop {
                    let next = waiting.lock().expect("no scene panicked").next();
                    let Some(scene) = next else { return };
                    let mut f = dressed(scene);
                    f.settle();
                    if scene.has.iter().any(|h| h == "film") {
                        let [w, h] =
                            [scene.size.x, scene.size.y].map(|v| (v * scene.scale) as usize);
                        f.film = Some(Film {
                            path: dir.join(&scene.name),
                            canvas: crate::shot::Canvas::new(w, h),
                            frames: 0,
                            rate: scene.rate,
                        });
                    }
                    for step in &scene.steps {
                        act(&mut f, step);
                    }
                    if f.film.is_some() {
                        continue;
                    }
                    // Past every fade and spring: what the page looks like at rest.
                    for _ in 0..6 {
                        f.settle();
                    }
                    f.shoot(&dir, &scene.name);
                    let edges = dir.join(format!("{}.edges.txt", scene.name));
                    crate::ui::tests::usb_devices_tests::write_edges(&f.ctx, &edges);
                }
            });
        }
    });
}

#[test]
#[ignore = "writes button-combinations sheet PNGs; set NIGHTJAR_PAD_COMBO_SHOTS"]
fn button_combos_sheet_screenshots() {
    use nightjar_policy::controller::pad_combo::{PadCombos, Reserved, Target};
    use nightjar_policy::gamepad_constants::button::{PADDLE1, PADDLE2, PADDLE3, PADDLE4};

    let Some(dir) = std::env::var_os("NIGHTJAR_PAD_COMBO_SHOTS").map(std::path::PathBuf::from)
    else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("create shots dir");

    let mut saved = PadCombos::default();
    saved
        .add(PADDLE1 | PADDLE2, Target::Guide, Reserved::default())
        .unwrap();
    saved
        .add(PADDLE3 | PADDLE4, Target::QuickAccess, Reserved::default())
        .unwrap();
    let encoded = saved.encode();

    let specs = [
        (
            "desktop-list",
            "desktop-list 1280x800@1.5 night pad=xbox | go settings",
            false,
            false,
            false,
        ),
        (
            "desktop-add",
            "desktop-add 1280x800@1.5 night pad=xbox | go settings",
            true,
            true,
            false,
        ),
        (
            "desktop-empty",
            "desktop-empty 1280x800@1.5 night pad=xbox | go settings",
            false,
            false,
            true,
        ),
    ];

    for (name, line, open_add, steam_pad, empty) in specs {
        let sc = scene(line).expect("valid scene");
        let mut f = dressed(&sc);
        if steam_pad {
            for pad in &mut f.pads.pads {
                pad.key = "usb:28de:1302".into();
                pad.name = "Steam Controller".into();
            }
        }
        f.l.settings.controller_button_combos = if empty {
            String::new()
        } else {
            encoded.clone()
        };
        f.l.go(Screen::ButtonCombos);
        if !empty {
            f.l.button_combos_editor
                .demo_recognise(PADDLE1 | PADDLE2, Target::Guide);
        }
        for _ in 0..4 {
            f.settle();
        }
        if open_add {
            f.l.button_combos_editor.demo_start_add(PADDLE1 | PADDLE2);
            f.l.restore_key = Some("combo-pick:0".into());
            for _ in 0..4 {
                f.settle();
            }
        }
        f.shoot(&dir, name);
    }
}

#[test]
fn a_scene_says_its_window_its_look_and_what_happens_in_it() {
    let line = "tv-de 960x540@2 day tv input=remote lang=German art=cover safe=10,20 | go game; key Tab; press Save a backup";
    let scene = scene(line).expect("a scene");
    assert_eq!((scene.name.as_str(), scene.scale), ("tv-de", 2.0));
    assert_eq!(scene.size, vec2(960.0, 540.0));
    assert_eq!(
        (scene.language, scene.safe),
        (Language::German, (10.0, 20.0))
    );
    assert_eq!(scene.input, Some(InputSource::Remote));
    assert_eq!((scene.art.as_str(), scene.has.len()), ("cover", 1));
    assert_eq!(
        scene.steps,
        [
            Do::Demo(Step::Go(Page::Game)),
            Do::Demo(Step::Key(Key::Tab)),
            Do::Press("Save a backup".into()),
        ]
    );
    for wrong in [
        "name",
        "name 1280",
        "name 1280x800 dusk",
        "name 1280x800 night neon",
        "name 1280x800 night monitors=two",
        "name 1280x800 night plugin=neon",
    ] {
        assert!(super::scene_shots::scene(wrong).is_err(), "{wrong}");
    }
}
