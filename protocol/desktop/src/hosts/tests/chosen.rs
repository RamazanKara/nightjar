//! Unit tests for the pictures chosen on this device: they show in place of a PC's covers.

use nightjar_core::console::pictures::{ChosenPictures, PcApp};
use nightjar_policy::game_info::job::{Keys, Request};

use super::covers::{
    art_store, cover_file, cover_pixels, end_pass, png_of, telling_waker, test_client_identity,
};
use super::*;

struct Fixture {
    ctx: egui::Context,
    store: Store,
    dir: std::path::PathBuf,
    hosts: Hosts,
    woken: Receiver<()>,
}

impl Fixture {
    /// The page with app 7 on it draws once: its cover is asked for where it is wanted, and lands.
    fn draw(&mut self) {
        let pc = &self.hosts.list[0];
        let (id, view) = (pc.id, pc_view(&self.hosts));
        let Some(version) = view.cover_request(7).map(str::to_owned) else {
            return;
        };
        self.hosts.request_art(id, 7, &version, &self.store);
        if matches!(self.hosts.list[0].art.get(&7), Some(Art::Loading)) {
            self.land();
        }
    }

    fn land(&mut self) {
        self.woken
            .recv_timeout(Duration::from_secs(20))
            .expect("the cover is read");
        self.hosts.drain(&self.ctx);
    }

    fn choose(&mut self, picture: Option<&[u8]>) {
        let pictures = ChosenPictures::open(self.store.dir());
        pictures.choose(app_seven(), picture).unwrap();
        self.hosts.set_chosen(pictures.list());
    }

    fn automatic_again(&mut self) {
        let pictures = ChosenPictures::open(self.store.dir());
        pictures.automatic(&app_seven()).unwrap();
        self.hosts.set_chosen(pictures.list());
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        end_pass(&self.ctx);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn pc_view(hosts: &Hosts) -> nightjar_desktop_ui::hosts_model::Host {
    hosts.ui_view().list.remove(0)
}

fn app_seven() -> PcApp {
    PcApp {
        host: "uid".into(),
        app_id: 7,
        title: "Desktop".into(),
        ..PcApp::default()
    }
}

/// A PC that is away, with app 7 in its list. Its cover has `version` there and lies on this device.
fn away_pc(name: &str, version: &str) -> Fixture {
    let (store, dir) = art_store(name);
    let (waker, woken) = telling_waker();
    let mut hosts = Hosts::without_discovery(vec![paired_record("uid")], waker);
    hosts.set_identity(test_client_identity());
    let pc = &mut hosts.list[0];
    pc.reach = Reach::Offline;
    pc.apps = Apps::Loaded(Arc::new(vec![App {
        name: "Desktop".into(),
        id: 7,
        hdr_supported: false,
        uuid: String::new(),
        host_index: None,
        art_version: version.into(),
        desktop: false,
        control: AppControl::None,
        monitor_resume: false,
    }]));
    let cover = cover_file(&store, 7, &png_of([30, 40], [20, 200, 20]));
    std::fs::rename(cover, store.art_path("uid", 7, version)).unwrap();
    Fixture {
        ctx: egui::Context::default(),
        store,
        dir,
        hosts,
        woken,
    }
}

#[test]
fn a_chosen_picture_shows_in_place_of_the_pcs_cover_and_automatic_brings_that_back() {
    // Sunshine gives its covers no version: nothing but the choice says that another one shows.
    for version in ["v1", ""] {
        let mut now = away_pc(&format!("chosen-{version}"), version);
        now.choose(Some(&png_of([20, 30], [200, 20, 20])));
        now.draw();
        assert_eq!(cover_pixels(&now.hosts.list[0], 7), Some([20, 30]));
        assert_eq!(pc_view(&now.hosts).cover_request(7), None, "drawn once");

        now.choose(Some(&png_of([22, 33], [20, 20, 200])));
        assert_eq!(cover_pixels(&now.hosts.list[0], 7), None);
        now.draw();
        assert_eq!(cover_pixels(&now.hosts.list[0], 7), Some([22, 33]));

        now.choose(None);
        now.draw();
        assert!(matches!(now.hosts.list[0].art.get(&7), Some(Art::Missing)));
        assert!(now.woken.try_recv().is_err(), "there is no file to read");

        now.automatic_again();
        now.hosts.list[0].reach = Reach::Online;
        now.draw();
        assert_eq!(cover_pixels(&now.hosts.list[0], 7), Some([30, 40]));
    }
}

/// Its file may be gone. The PC and the lookup have no say in a choice then either.
#[test]
fn a_chosen_picture_that_is_gone_asks_nobody() {
    let mut now = away_pc("chosen-gone", "v1");
    now.choose(Some(&png_of([20, 30], [200, 20, 20])));
    now.hosts.list[0].reach = Reach::Online;
    std::fs::remove_dir_all(now.dir.join("console").join("pictures")).unwrap();
    now.draw();
    assert!(matches!(now.hosts.list[0].art.get(&7), Some(Art::Missing)));
}

#[test]
fn the_dialog_sees_what_automatic_would_show() {
    let mut now = away_pc("chosen-automatic", "v1");
    let id = now.hosts.list[0].id;
    let automatic = |hosts: &Hosts| match hosts.ui_view().automatic_cover(id, 7) {
        Some(Art::Ready(texture)) => Some(texture.size()),
        _ => None,
    };
    now.choose(Some(&png_of([20, 30], [200, 20, 20])));
    now.draw();
    assert!(now.hosts.ui_view().automatic_cover(id, 7).is_none());
    let store = Store::at(now.dir.clone()).unwrap();
    now.hosts.request_automatic_art(id, 7, "v1", &store);
    now.hosts.request_automatic_art(id, 7, "v1", &store);
    now.land();
    assert_eq!(automatic(&now.hosts), Some([30, 40]));
    assert!(now.woken.try_recv().is_err(), "asked for once");
    assert_eq!(
        cover_pixels(&now.hosts.list[0], 7),
        Some([20, 30]),
        "the page keeps the chosen one"
    );
    // Without a choice the page's own cover is the automatic one.
    now.automatic_again();
    assert!(now.hosts.ui_view().automatic_cover(id, 7).is_none());
    now.hosts.list[0].reach = Reach::Online;
    now.draw();
    assert_eq!(automatic(&now.hosts), Some([30, 40]));
}

/// With a key SteamGridDB may have what the PC has not: the dialog's Automatic is asked for again.
#[test]
fn a_new_key_asks_again_what_automatic_would_show() {
    struct Nobody;
    impl crate::game_info::Http for Nobody {
        fn send(&self, _: &Request) -> crate::game_info::Answer {
            panic!("nothing is asked in this test")
        }
    }
    let mut now = away_pc("chosen-key", "v1");
    let info = crate::game_info::GameInfo::new(&now.dir, Keys::default(), Box::new(Nobody));
    now.hosts.game_info = Some(Arc::new(info));
    std::fs::remove_file(now.store.art_path("uid", 7, "v1")).unwrap();
    now.choose(None);
    let id = now.hosts.list[0].id;
    now.hosts.request_automatic_art(id, 7, "v1", &now.store);
    now.land();
    let shown = now.hosts.ui_view();
    assert!(matches!(shown.automatic_cover(id, 7), Some(Art::Missing)));
    now.hosts.set_game_info_keys(Keys {
        steamgriddb: "key".into(),
        ..Keys::default()
    });
    assert!(now.hosts.ui_view().automatic_cover(id, 7).is_none());
}
