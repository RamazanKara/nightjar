//! The Android demo's 36-game library for the real launcher on the real SDL path, for captures of
//! the README, the stores and the trailer. No network and no host: the PCs are records with their
//! answers filled in, and no client identity exists, so nothing can ask anybody. Built with the
//! `demo-library` feature only (and for tests); a default build holds none of this.

use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use nightjar_policy::http::{
    App, AppControl, Error, FileError, FileList, NativeCapabilities, RemoteFile, ServerInfo,
    TransferCancel, Uploaded,
};
use rubylight_native_api::library::{Artwork, Game, Library, Store};

use super::files::FileHost;
use super::{Launcher, Screen};
use crate::config::{HostRecord, Language, Profile, Recent};
use crate::hosts::{Apps, Art, Hosts, Reach};

/// Title, store, installed: `DemoConsole.LIBRARY` in the Android demo.
pub(crate) const GAMES: [(&str, Option<&str>, bool); 36] = [
    (crate::strings::en("Desktop"), None, true),
    ("Racing Game", Some("steam"), true),
    ("Open World", Some("steam"), true),
    ("Space Sim", Some("epic"), true),
    ("Puzzle Night", Some("gog"), true),
    ("Retro Arcade", Some("steam"), true),
    ("Strategy", Some("microsoft"), true),
    ("Music Studio", None, true),
    ("Ocean Explorer", Some("epic"), true),
    ("Skybound", Some("steam"), true),
    ("Ashfall", Some("steam"), true),
    ("Brightwater", Some("steam"), true),
    ("Cinder Road", Some("steam"), false),
    ("Deep Field", Some("steam"), true),
    ("Ember Keep", Some("steam"), true),
    ("Frostline", Some("steam"), true),
    ("Glass Harbor", Some("steam"), false),
    ("Hollow Peak", Some("steam"), true),
    ("Iron Tide", Some("steam"), true),
    ("Jade Circuit", Some("steam"), true),
    ("Kite Season", Some("steam"), true),
    ("Lantern Row", Some("steam"), false),
    ("Moss and Stone", Some("steam"), true),
    ("Night Courier", Some("steam"), true),
    ("Orbit Garden", Some("steam"), true),
    ("Paper Fleet", Some("steam"), true),
    ("Quiet Engine", Some("steam"), false),
    ("Red Mesa", Some("steam"), true),
    ("Salt Flats Rally", Some("steam"), true),
    ("Tidebreaker", Some("epic"), true),
    ("Under Ice", Some("epic"), false),
    ("Vector Bloom", Some("epic"), true),
    ("Wild Meridian", Some("gog"), true),
    ("Xeno Farm", Some("gog"), false),
    ("Yard Sale Hero", Some("microsoft"), true),
    ("Zero Gravity Golf", Some("microsoft"), true),
];

macro_rules! covers {
    ($($n:literal),* $(,)?) => {
        [$(include_bytes!(concat!("../../../../app/src/debug/assets/demo/art/", $n, ".jpg")) as &[u8]),*]
    };
}

/// Each game's cover, at its place in [`GAMES`].
pub(crate) const COVERS: [&[u8]; 36] = covers!(
    "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16", "17",
    "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30", "31", "32", "33",
    "34", "35", "36",
);

macro_rules! wide {
    ($($n:literal),* $(,)?) => {
        [$(($n - 1, include_bytes!(concat!("../../../../app/src/debug/assets/demo/wide/", $n, ".jpg")) as &[u8])),*]
    };
}

/// Wide art, drawn by `client/scripts/demo/covers_wide.mjs`.
const WIDE: [(usize, &[u8]); 4] = wide!(2, 3, 4, 9);

const RUNNING: usize = 1;
/// What Continue holds, as in the design's Home: a game's place and the days since it was played.
const RECENTS: [(usize, u64); 6] = [(2, 1), (8, 3), (3, 8), (11, 12), (29, 20), (32, 45)];
/// The first of [`RECENTS`]: what Home continues when nothing runs, and whose page the demo opens.
pub(super) const PLAYED_GAME: u32 = 1002;
pub(super) const FIRST_APP: u32 = 1000;
const PROFILE: u64 = 1;
pub const PAD: &str = "054c:0ce6";

/// The PCs: the library's, one up and idle, one asleep, one not paired yet.
pub fn records() -> Vec<HostRecord> {
    let pc = |name: &str, address: &str, paired: bool, mac: bool| HostRecord {
        unique_id: format!("demo-{name}"),
        name: name.into(),
        address: address.into(),
        server_certificate: paired.then(|| "demo".into()),
        mac: mac.then(|| "00:1a:2b:3c:4d:5e".into()),
        manual: true,
        ..Default::default()
    };
    vec![
        pc("Living Room PC", "192.0.2.10", true, true),
        pc("Studio PC", "192.0.2.13", true, true),
        pc("Office PC", "192.0.2.11", true, true),
        pc("Game Room PC", "192.0.2.12", false, false),
    ]
}

fn answer(paired: bool, running: i32) -> ServerInfo {
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><hostname>PC</hostname><uniqueid>uid</uniqueid><HttpsPort>47984</HttpsPort>\
         <ExternalPort>47989</ExternalPort><PairStatus>{}</PairStatus><currentgame>{running}</currentgame><state>SUNSHINE_SERVER_{}</state>\
         <RustHostVersion>3.0.0</RustHostVersion><NativeApiVersion>1</NativeApiVersion></root>",
        u8::from(paired),
        if running == 0 { "FREE" } else { "BUSY" },
    );
    ServerInfo::parse(&xml, 47989).expect("the demo answer parses")
}

/// Puts the library, its covers, what was played and a profile where the real answers land.
pub fn fill(hosts: &mut Hosts, launcher: &mut Launcher, ctx: &egui::Context) {
    hosts.discovering = true;
    let games: Vec<Game> = GAMES
        .iter()
        .enumerate()
        .map(|(n, (title, store, installed))| Game {
            install_id: format!("install-{n}"),
            app_id: FIRST_APP + n as u32,
            title: (*title).into(),
            game_id: store.map(|store| format!("{store}:{n}")),
            store: store.map(|store| Store {
                source: store.into(),
                id: n.to_string(),
                name: String::new(),
            }),
            installed: Some(*installed),
            running: n == RUNNING,
            artwork: Artwork {
                cover: Some(format!("/cover/{n}")),
                hero: Some(format!("/hero/{n}")),
                version: "1".into(),
            },
            last_played: None,
            playtime_minutes: None,
            collections: Vec::new(),
            update: None,
        })
        .collect();
    let apps: Vec<App> = games
        .iter()
        .map(|g| App {
            name: g.title.clone(),
            id: g.app_id as i32,
            hdr_supported: false,
            uuid: g.install_id.clone(),
            host_index: None,
            art_version: String::new(),
            desktop: false,
            control: AppControl::None,
            monitor_resume: false,
        })
        .collect();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let library_host = hosts.list[0].record.unique_id.clone();
    launcher.recents = RECENTS
        .iter()
        .map(|&(n, days)| Recent {
            host: library_host.clone(),
            install_id: format!("install-{n}"),
            app_id: FIRST_APP + n as u32,
            title: GAMES[n].0.into(),
            at: now - days * 86_400,
        })
        .collect();
    for (name, chord) in [
        (crate::strings::en("Task Manager"), "Ctrl+Shift+Esc"),
        (crate::strings::en("Game Bar"), "Win+G"),
        ("Next window", "Alt+Tab"),
        (crate::strings::en("Close window"), "Alt+F4"),
        (crate::strings::en("Fullscreen"), "F11"),
        (crate::strings::en("Desktop"), "Win+D"),
        (crate::strings::en("Screenshot"), "Win+PrintScreen"),
    ] {
        if let Err(why) = crate::shortcuts::save(&mut launcher.shortcuts, None, name, chord) {
            eprintln!("nightjar: demo shortcut {name}: {why}");
        }
    }
    launcher.profiles.entries = vec![Profile::new(PROFILE, "Couch", Default::default())];
    let pc = &mut hosts.list[0];
    pc.reach = Reach::Online;
    pc.info = Some(answer(true, FIRST_APP as i32 + RUNNING as i32));
    pc.native.library = Some(Arc::new(Library {
        revision: "demo".into(),
        games,
    }));
    let playtimes: std::collections::BTreeMap<String, u64> = [
        ("install-1", 1450_u64),
        ("install-2", 2520_u64),
        ("install-3", 510_u64),
        ("install-4", 185_u64),
        ("install-8", 740_u64),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    pc.native.playtime_minutes = Arc::new(playtimes);
    pc.apps = Apps::Loaded(Arc::new(apps));
    covers(hosts, ctx);
    fill_demo_facts(hosts);
    let idle = &mut hosts.list[1];
    idle.reach = Reach::Online;
    idle.info = Some(answer(true, 0));
    idle.native.library = Some(Arc::new(Library {
        revision: "demo".into(),
        games: Vec::new(),
    }));
    idle.apps = Apps::Loaded(Arc::new(Vec::new()));
    hosts.list[2].reach = Reach::Offline;
    hosts.list[3].reach = Reach::Online;
    hosts.list[3].info = Some(answer(false, 0));
    launcher.identity_ready = true;
    launcher.settings.console_home = true;
    // What the captures show, whatever this PC's language.
    launcher.settings.language = Language::English;
    launcher.go(Screen::Home);
}

/// The demo covers on the library PC: at the start, and again on a new renderer
/// (Linux's switch to the GPU renderer), as the art cache does for a real PC.
pub fn covers(hosts: &mut Hosts, ctx: &egui::Context) {
    let pc = &mut hosts.list[0];
    let Apps::Loaded(apps) = &pc.apps else { return };
    let ids: Vec<i32> = apps.iter().map(|app| app.id).collect();
    for (n, app) in ids.into_iter().enumerate() {
        let (image, hero_img, hero_soft) = pictures(n);
        let art_tex = ctx.load_texture(
            format!("demo-cover-{n}"),
            image.clone(),
            egui::TextureOptions::LINEAR,
        );
        let hero_tex = ctx.load_texture(
            format!("demo-hero-{n}"),
            hero_img,
            egui::TextureOptions::LINEAR,
        );
        crate::ambient::register_cover(ctx, art_tex.id(), &image);
        crate::ambient::register_prepared(ctx, hero_tex.id(), hero_soft);
        Arc::make_mut(&mut pc.art).insert(app, Art::Ready(art_tex));
        pc.card_art.land(app, Some(hero_tex.clone()), None);
        Arc::make_mut(&mut pc.hero_art).insert(app, Art::Ready(hero_tex));
    }
}

/// A demo cover, its wide art and the backdrop made from that.
type Pictures = (
    egui::ColorImage,
    egui::ColorImage,
    crate::ambient::PreparedCover,
);

fn made_pictures(n: usize) -> Pictures {
    let image = decoded(COVERS[n]);
    let hero = wide_art(n).unwrap_or_else(|| synthesize_hero_banner(&image));
    let soft = crate::ambient::PreparedCover::from_wide(&hero);
    (image, hero, soft)
}

#[cfg(not(test))]
fn pictures(n: usize) -> Pictures {
    made_pictures(n)
}

/// Kept for the next window: decoding and resampling them was most of the time it takes to make
/// one, and some tests make dozens.
#[cfg(test)]
fn pictures(n: usize) -> Pictures {
    static KEPT: [std::sync::OnceLock<Pictures>; COVERS.len()] =
        [const { std::sync::OnceLock::new() }; COVERS.len()];
    KEPT[n].get_or_init(|| made_pictures(n)).clone()
}

pub(super) fn decoded(jpeg: &[u8]) -> egui::ColorImage {
    let image = image::load_from_memory(jpeg)
        .expect("a demo picture")
        .to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    egui::ColorImage::from_rgba_unmultiplied(size, &image)
}

/// The wide art of a game Home continues with, by its place in [`GAMES`].
fn wide_art(n: usize) -> Option<egui::ColorImage> {
    let (_, jpeg) = WIDE.iter().find(|(at, _)| *at == n)?;
    Some(decoded(jpeg))
}

/// The running game's wide art, standing in for a stream's video.
pub(crate) fn video_still(ctx: &egui::Context) -> egui::TextureHandle {
    let art = wide_art(RUNNING).expect("the running game has wide art");
    ctx.load_texture("demo-video", art, egui::TextureOptions::LINEAR)
}

/// Fills the window with `still`, cut to its shape as a game fills it.
pub(crate) fn paint_still(
    ctx: &egui::Context,
    painter: &egui::Painter,
    still: &egui::TextureHandle,
) {
    let full = ctx.content_rect();
    let fill = full.aspect_ratio() / still.aspect_ratio();
    let uv = egui::Rect::from_center_size(
        egui::pos2(0.5, 0.5),
        egui::vec2(fill.min(1.0), (1.0 / fill).min(1.0)),
    );
    painter.image(still.id(), full, uv, egui::Color32::WHITE);
}

/// Builds a crisp 16:9 widescreen hero banner (`640x360`) from a demo cover's upper-middle
/// key artwork band using high-quality Lanczos3 resampling (zero muddy blur).
fn synthesize_hero_banner(cover: &egui::ColorImage) -> egui::ColorImage {
    let [w, h] = cover.size;
    if w == 0 || h == 0 {
        return egui::ColorImage::filled([16, 9], egui::Color32::from_rgb(16, 19, 28));
    }
    let bytes: Vec<u8> = cover.pixels.iter().flat_map(|p| p.to_array()).collect();
    let Some(rgba) = image::RgbaImage::from_raw(w as u32, h as u32, bytes) else {
        return cover.clone();
    };
    // Crop a clean 16:9 focal band from the lower-middle illustrated artwork (below cover title text),
    // preserving crisp full-bleed horizon detail with zero clipped cover typography.
    let crop_w = w as u32;
    let crop_h = ((crop_w as f32 * 9.0 / 16.0).round() as u32).clamp(1, h as u32);
    let max_y = (h as u32).saturating_sub(crop_h);
    let crop_y = ((max_y as f32 * 0.66).round() as u32).min(max_y);
    let cropped = image::imageops::crop_imm(&rgba, 0, crop_y, crop_w, crop_h).to_image();
    let banner = image::imageops::resize(&cropped, 640, 360, image::imageops::FilterType::Lanczos3);
    egui::ColorImage::from_rgba_unmultiplied([640, 360], banner.as_raw())
}

/// Populates realistic editorial summaries, IGDB ratings, publishers, release years, genres, and
/// time-to-beat data for the demo library so detail screens and filters showcase real metadata.
fn fill_demo_facts(hosts: &mut Hosts) {
    use nightjar_policy::game_info::cache::Facts;
    use nightjar_policy::game_info::names;

    struct DemoFact {
        index: usize,
        summary: &'static str,
        rating: u8,
        rating_count: u32,
        critic: u8,
        critic_count: u32,
        year: u16,
        publisher: &'static str,
        genres: &'static [&'static str],
        themes: &'static [&'static str],
        hours: [u64; 3],
    }

    const ITEMS: &[DemoFact] = &[
        DemoFact {
            index: 1,
            summary: "Tear across sunlit alpine circuits, coastal highways, and rain-slicked neon city grids in a high-precision motorsport festival built for 120 fps couch play.",
            rating: 87,
            rating_count: 142_800,
            critic: 91,
            critic_count: 58,
            year: 2025,
            publisher: "Apex Horizon Interactive",
            genres: &["Racing", "Arcade"],
            themes: &["Action", "Open world"],
            hours: [12, 28, 64],
        },
        DemoFact {
            index: 2,
            summary: "Explore a sprawling archipelago of sunken citadels and storm-swept highlands. Forge alliances, master fluid blade-and-glider traversal, and uncover the ruins beneath the tide.",
            rating: 93,
            rating_count: 394_200,
            critic: 94,
            critic_count: 84,
            year: 2024,
            publisher: "Meridian Works",
            genres: &["Action RPG", "Adventure"],
            themes: &["Fantasy", "Open world"],
            hours: [26, 52, 110],
        },
        DemoFact {
            index: 3,
            summary: "Chart uncharted nebulae, refit modular freighters, and negotiate frontier trade routes across a persistent star cluster simulated in real time.",
            rating: 81,
            rating_count: 48_900,
            critic: 85,
            critic_count: 42,
            year: 2024,
            publisher: "Helios Foundry",
            genres: &["Simulator", "Strategy"],
            themes: &["Science fiction", "Sandbox"],
            hours: [18, 45, 95],
        },
        DemoFact {
            index: 4,
            summary: "Unwind with handcrafted architectural dioramas and tactile light-refraction puzzles designed for relaxed late-night sessions.",
            rating: 89,
            rating_count: 19_400,
            critic: 86,
            critic_count: 31,
            year: 2023,
            publisher: "Lantern Press",
            genres: &["Puzzle", "Indie"],
            themes: &["Mystery"],
            hours: [5, 9, 16],
        },
        DemoFact {
            index: 5,
            summary: "Chain razor-sharp parries and bullet-time dashes through a hand-pixelated synthwave tower with instant-restart boss gauntlets.",
            rating: 85,
            rating_count: 61_300,
            critic: 82,
            critic_count: 39,
            year: 2023,
            publisher: "CRT Collective",
            genres: &["Arcade", "Action"],
            themes: &["Action"],
            hours: [6, 14, 30],
        },
        DemoFact {
            index: 6,
            summary: "Command grand tactical formations across shifting seasonal fronts with deep supply logistics and paused-time planning.",
            rating: 79,
            rating_count: 33_100,
            critic: 85,
            critic_count: 46,
            year: 2022,
            publisher: "Ironclad Games",
            genres: &["Strategy", "Tactical"],
            themes: &["Historical"],
            hours: [22, 48, 120],
        },
        DemoFact {
            index: 8,
            summary: "Dive into bioluminescent trenches aboard a nimble research submersible, cataloguing abyssal ecosystems and ancient wrecks.",
            rating: 86,
            rating_count: 27_500,
            critic: 88,
            critic_count: 37,
            year: 2025,
            publisher: "Pelagic Studio",
            genres: &["Adventure", "Indie"],
            themes: &["Survival", "Mystery"],
            hours: [10, 19, 34],
        },
    ];

    let facts_map = Arc::make_mut(&mut hosts.facts);
    let asked_map = Arc::make_mut(&mut hosts.facts_asked);
    for item in ITEMS {
        let (title, store, _) = GAMES[item.index];
        let game_id = store.map(|s| format!("{s}:{}", item.index));
        let store_ref = store.map(|s| (s, item.index.to_string()));
        let store_pair = store_ref.as_ref().map(|(s, id)| (*s, id.as_str()));
        let facts = Facts {
            steam_id: None,
            name: title.to_owned(),
            genres: item.genres.iter().map(|s| (*s).to_owned()).collect(),
            themes: item.themes.iter().map(|s| (*s).to_owned()).collect(),
            hastily: Some(item.hours[0] * 3600),
            normally: Some(item.hours[1] * 3600),
            completely: Some(item.hours[2] * 3600),
            summary: Some(item.summary.to_owned()),
            rating: Some(item.rating),
            rating_count: Some(item.rating_count),
            aggregated_rating: Some(item.critic),
            aggregated_rating_count: Some(item.critic_count),
            release_year: Some(item.year),
            publisher: Some(item.publisher.to_owned()),
            ..Default::default()
        };
        let steam = names::steam_of(game_id.as_deref(), store_pair);
        let key_with_steam = names::key(title, steam);
        facts_map.insert(key_with_steam.clone(), facts.clone());
        asked_map.insert(key_with_steam);
        // Also key by normalized title alone so lookups without store id always match.
        let key_by_title = names::key(title, None);
        facts_map.entry(key_by_title.clone()).or_insert(facts);
        asked_map.insert(key_by_title);
    }
}

/// The Files page's answers, so that page opens with no PC behind it.
struct DemoFiles;

impl FileHost for DemoFiles {
    fn capabilities(&self) -> Result<NativeCapabilities, Error> {
        Ok(serde_json::from_str(
            "{\"api_version\":1,\"host\":{\"name\":\"PC\",\"version\":\"3.0.0\",\"unique_id\":\"uid\"},\"features\":[\"files.upload\",\"files.download\"],\
             \"permissions\":{\"list\":true,\"view\":true,\"launch\":true,\"host_control\":false,\"file_upload\":true,\"file_download\":true}}",
        )
        .expect("the demo capabilities parse"))
    }

    fn list(&self) -> Result<FileList, FileError> {
        let file = |name: &str, size: u64, modified_unix_ms: u64| RemoteFile {
            name: name.into(),
            size,
            modified_unix_ms,
        };
        Ok(FileList {
            folder: "C:\\Users\\Player\\Downloads\\Rubylight".into(),
            free_bytes: 412_000_000_000,
            max_file_bytes: 8_000_000_000,
            files: vec![
                file("Salt Flats lap.mp4", 482_000_000, 1_761_300_000_000),
                file("Night Courier save.zip", 12_400_000, 1_761_200_000_000),
                file("Controller layout.png", 860_000, 1_761_100_000_000),
            ],
        })
    }

    fn upload(
        &self,
        _: &str,
        _: &mut dyn Read,
        _: u64,
        _: &mut dyn FnMut(u64, u64),
        _: &TransferCancel,
    ) -> Result<Uploaded, FileError> {
        Err(FileError::Local(std::io::Error::other(
            "the demo library has no PC to send to",
        )))
    }

    fn download(
        &self,
        _: &str,
        _: u64,
        _: &Path,
        _: &mut dyn FnMut(u64, u64),
        _: &TransferCancel,
    ) -> Result<u64, FileError> {
        Err(FileError::Local(std::io::Error::other(
            "the demo library has no PC to fetch from",
        )))
    }
}

mod driver;
pub use driver::{DemoDialog, DemoMenu, Page, Step, parse};

/// Catalogue previews have a fixed, fictitious PC and only our own artwork. Space Sim
/// is running, so the first action is Resume on every device. No real store or provider.
#[cfg(test)]
pub(super) fn preview_library(hosts: &mut Hosts, launcher: &mut Launcher, ctx: &egui::Context) {
    let pc = &mut hosts.list[0];
    let running = FIRST_APP + 3;
    pc.record.name = "Living-room PC".into();
    pc.info = Some(answer(true, running as i32));
    let library = Arc::make_mut(pc.native.library.as_mut().unwrap());
    for game in &mut library.games {
        game.running = game.app_id == running;
        game.store = None;
        game.game_id = None;
    }
    let host = pc.id;
    launcher.recents.retain(|entry| entry.app_id != running);
    let sources = launcher.library_sources(hosts);
    launcher.favourites = [2, 6, 8, 10, 12, 14]
        .into_iter()
        .filter_map(|n| crate::console::favourite_for(&sources, host, FIRST_APP + n))
        .collect();
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("catalogue-demo"), true));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real launcher's library is the one the Android demo, the README and the covers share:
    /// `art/N.jpg` carries the title of place N.
    #[test]
    fn the_demo_library_is_the_android_demos_library() {
        let java = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../app/src/debug/java/com/limelight/demo/DemoConsole.java"),
        )
        .expect("the demo library");
        let library = java
            .split("LIBRARY = {")
            .nth(1)
            .expect("the list")
            .split("};")
            .next()
            .expect("its end");
        let lines: Vec<&str> = library
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with("{\""))
            .collect();
        for (n, (title, store, installed)) in GAMES.iter().enumerate() {
            let fields: Vec<&str> = lines[n]
                .trim_matches(|c| "{},".contains(c))
                .split(", ")
                .collect();
            assert_eq!(fields[0].trim_matches('"'), *title, "place {n}");
            assert_eq!(
                fields[1],
                store.map_or("null".to_string(), |s| format!("\"{s}\"")),
                "{title}'s store"
            );
            assert_eq!(fields[2] == "\"1\"", *installed, "{title} installed");
        }
    }

    #[test]
    fn every_cover_is_a_picture_of_its_own() {
        let mut seen = std::collections::HashSet::new();
        for (n, cover) in COVERS.iter().enumerate() {
            image::load_from_memory(cover).expect("a JPEG");
            assert!(seen.insert(*cover), "cover {} repeats another", n + 1);
        }
    }

    /// The demo stays out of what ships: the feature is off unless asked for by name.
    #[test]
    fn the_demo_library_is_not_a_default_feature() {
        let manifest: &str = include_str!("../../Cargo.toml");
        assert!(
            manifest.lines().any(|line| line.trim() == "default = []"),
            "no default features"
        );
        let feature = r#"demo-library = ["nightjar-desktop-config/demo-library", "image/bmp", "image/png", "image/jpeg"]"#;
        assert!(
            manifest.lines().any(|line| line.trim() == feature),
            "the feature adds only desktop-config's demo-library and image formats"
        );
        let workflow = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .join(".github/workflows/nightjar-android.yml");
        if let Ok(text) = std::fs::read_to_string(workflow) {
            assert!(
                !text.contains("--all-features") && !text.contains("demo-library"),
                "CI builds the demo"
            );
        }
    }

    #[test]
    fn the_driver_reads_each_step_and_refuses_the_rest() {
        assert_eq!(parse("go all-games"), Ok(Step::Go(Page::AllGames)));
        assert_eq!(parse("zoom 150"), Ok(Step::Zoom(150)));
        assert_eq!(parse("size 1280 800"), Ok(Step::Size(1280, 800)));
        assert_eq!(parse("pointer 640.5 400"), Ok(Step::Pointer(640.5, 400.0)));
        assert_eq!(parse("wheel -120"), Ok(Step::Wheel(-120.0)));
        assert_eq!(
            parse("scroll 80 -6"),
            Ok(Step::Scroll {
                frames: 80,
                delta: -6.0
            })
        );
        assert_eq!(parse("key ArrowDown"), Ok(Step::Key(egui::Key::ArrowDown)));
        assert_eq!(
            parse("capture C:\\a b\\c.png"),
            Ok(Step::Capture {
                chain: false,
                path: "C:\\a b\\c.png".into()
            })
        );
        assert_eq!(
            parse("capture chain C:\\a b\\c.png"),
            Ok(Step::Capture {
                chain: true,
                path: "C:\\a b\\c.png".into()
            })
        );
        assert_eq!(parse("contrast on"), Ok(Step::Contrast(true)));
        assert_eq!(parse("work-offer on"), Ok(Step::WorkOffer(true)));
        assert_eq!(parse("work-offer off"), Ok(Step::WorkOffer(false)));
        assert!(parse("work-offer start").is_err());
        assert_eq!(
            parse("stats C:\\s.txt"),
            Ok(Step::Stats("C:\\s.txt".into()))
        );
        assert_eq!(parse("quit"), Ok(Step::Quit));
        assert_eq!(
            parse("setting renderer \"Gpu\""),
            Ok(Step::Setting("renderer".into(), serde_json::json!("Gpu")))
        );
        assert_eq!(parse("launch"), Ok(Step::Launch));
        for bad in [
            "setting hdr",
            "setting hdr maybe",
            "go nowhere",
            "zoom big",
            "size 1280",
            "key Nope",
            "capture",
            "fly",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
