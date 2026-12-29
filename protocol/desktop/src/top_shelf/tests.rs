//! Top Shelf privacy, poster and publication tests.

use nightjar_policy::console::{ClassicApp, ClassicApps, classic_library};

use super::*;
use crate::config::HostRecord;

fn pc(id: &str, games: Option<&[i32]>) -> crate::hosts::Hosts {
    let record = HostRecord {
        unique_id: id.into(),
        server_certificate: Some("paired".into()),
        ..Default::default()
    };
    let mut hosts = crate::hosts::Hosts::without_discovery(vec![record], Arc::new(|| {}));
    hosts.list[0].classic = games.map(|games| {
        let apps = games.iter().map(|&id| ClassicApp {
            id,
            name: format!("Game {id}"),
            uuid: String::new(),
            art_version: "v1".into(),
        });
        let apps = ClassicApps {
            apps: apps.collect(),
            ..Default::default()
        };
        Arc::new(classic_library(&apps, None))
    });
    hosts
}

fn played(host: &str, app: u32, at: u64) -> Recent {
    Recent {
        host: host.into(),
        install_id: String::new(),
        app_id: app,
        title: format!("Game {app}"),
        at,
    }
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("nightjar-shelf-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn store(&self) -> Store {
        Store::at(self.0.clone()).unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_last_played_games_that_are_not_hidden_show() {
    let folder = Folder::new("hidden");
    let hosts = pc("pc", Some(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12])).ui_view();
    let recents: Vec<_> = (1..=12)
        .map(|app| played("pc", app, 100 - u64::from(app)))
        .collect();
    let shown = |hidden: &[Favourite]| -> Vec<String> {
        last_played(&hosts.list, &recents, hidden, &folder.store())
            .into_iter()
            .map(|game| game.title)
            .collect()
    };
    let games =
        |apps: &[u32]| -> Vec<String> { apps.iter().map(|app| format!("Game {app}")).collect() };
    let hide = |app_id: u32| Favourite {
        host: "pc".into(),
        install_id: String::new(),
        app_id,
        title: format!("Game {app_id}"),
    };
    assert_eq!(shown(&[]), games(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]));
    assert_eq!(
        shown(&[hide(1)]),
        games(&[2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12])
    );
    let all: Vec<_> = (1..=12).map(hide).collect();
    assert_eq!(shown(&all[..10]), games(&[11, 12]));
    assert!(shown(&all).is_empty());
}

#[test]
fn the_games_of_a_pc_without_its_list_are_left_out() {
    let folder = Folder::new("unread");
    let mut hosts = pc("read", Some(&[8, 9])).ui_view().list;
    hosts.extend(pc("unread", None).ui_view().list);
    hosts[1].id = hosts[0].id + 1;
    let recents = [
        played("unread", 7, 40),
        played("read", 9, 30),
        played("gone", 7, 20),
        played("read", 8, 10),
    ];
    let shown = |hidden: &[Favourite]| -> Vec<String> {
        last_played(&hosts, &recents, hidden, &folder.store())
            .into_iter()
            .map(|game| game.title)
            .collect()
    };
    assert_eq!(shown(&[]), ["Game 9", "Game 8"]);
    let hide = |app_id: u32| Favourite {
        host: "read".into(),
        install_id: String::new(),
        app_id,
        title: format!("Game {app_id}"),
    };
    assert_eq!(shown(&[hide(9)]), ["Game 8"], "a hidden game never stays");
    assert!(shown(&[hide(8), hide(9)]).is_empty());
}

#[test]
fn the_desktop_and_launchers_take_no_place() {
    let folder = Folder::new("desktop");
    let mut hosts = pc("pc", Some(&[1, 2, 3, 4, 5, 6, 7])).ui_view().list;
    let library = Arc::make_mut(hosts[0].classic.as_mut().unwrap());
    for (app, title) in [(1, "Desktop"), (2, "Steam Big Picture")] {
        let game = library.games.iter_mut().find(|game| game.app_id == app);
        game.unwrap().title = title.into();
    }
    let recents: Vec<_> = (1..=7)
        .map(|app| played("pc", app, 100 - u64::from(app)))
        .collect();
    let shown: Vec<_> = last_played(&hosts, &recents, &[], &folder.store())
        .into_iter()
        .map(|game| game.title)
        .collect();
    assert_eq!(shown, ["Game 3", "Game 4", "Game 5", "Game 6", "Game 7"]);
}

#[test]
fn a_cover_becomes_a_poster_and_a_game_without_one_gets_its_tile() {
    let folder = Folder::new("cover");
    let store = folder.store();
    let hosts = pc("pc", Some(&[7])).ui_view();
    let game = last_played(&hosts.list, &[played("pc", 7, 1)], &[], &store)
        .pop()
        .expect("a game");
    let (said, tile_name, tile) = game.entry().expect("a tile");
    assert_eq!(said["title"], "Game 7");
    assert_eq!(said["image"], tile_name.as_str());
    let link = said["link"].as_str().unwrap();
    assert!(rubylight_protocol::play_uri::PlayUri::is_link(link));

    let file = store.art_path("pc", 7, "v1");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    image::RgbImage::from_pixel(900, 900, image::Rgb([200, 30, 30]))
        .save_with_format(&file, image::ImageFormat::Png)
        .unwrap();
    let (_, cover_name, cover) = game.entry().expect("a cover");
    assert_ne!(cover_name, tile_name);
    for picture in [tile, cover] {
        let picture = image::load_from_memory(&picture).unwrap();
        assert_eq!((picture.width(), picture.height()), pictures::POSTER);
    }
}

#[test]
fn the_shelf_is_told_only_what_it_does_not_hold() {
    let mut shelf = TopShelf::default();
    // Also an empty one at a start: an earlier run may have left a game.
    assert!(shelf.tell(None));
    assert!(!shelf.tell(None));
    assert!(shelf.tell(Some(1)));
    assert!(!shelf.tell(Some(1)));
    assert!(shelf.tell(Some(2)));
    assert!(shelf.tell(None));
    let now = Instant::now();
    assert!(shelf.look(now));
    assert!(!shelf.look(now + Duration::from_millis(16)));
    assert!(shelf.look(now + LOOK_EVERY));
}
