//! Page, store, demo, link, backdrop, and game-facts fixtures for launcher UI tests.

use super::*;

/// A paired PC whose library holds `count` installed games with distinct titles and ids.
pub(super) fn home_with_games(count: u32) -> Frames {
    use rubylight_native_api::library::{Artwork, Game, Library};
    let games = (0..count)
        .map(|n| Game {
            install_id: format!("install-{n}"),
            app_id: 1000 + n,
            title: format!("Game {n:02}"),
            game_id: Some(format!("steam:{n}")),
            store: None,
            installed: Some(true),
            running: false,
            artwork: Artwork {
                cover: None,
                hero: None,
                version: String::new(),
            },
            last_played: None,
            playtime_minutes: None,
            collections: Vec::new(),
            update: None,
        })
        .collect();
    let mut f = Frames::with(
        record("Desk", true, true),
        Reach::Online,
        Some(answer(true, 0)),
        Vec::new(),
    );
    f.hosts.list[0].native.library = Some(Arc::new(Library {
        revision: "r1".into(),
        games,
    }));
    f.l.go(Screen::Home);
    f.settle();
    f
}

/// A device with the player's key for SteamGridDB.
pub(super) struct OfferedArt;

impl crate::hosts::FactsSource for OfferedArt {
    fn offers_facts(&self) -> bool {
        false
    }
    fn offers_art(&self) -> bool {
        true
    }
    fn cached(&self, _: &str) -> Option<nightjar_policy::game_info::cache::Facts> {
        None
    }
}

/// A game's page on a PC, with profiles named `names` (ids from 1).
pub(super) fn game_page_with_profiles(names: &[&str]) -> Frames {
    let mut f = home_with_games(1);
    let pc = f.hosts.list[0].id;
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(vec![nightjar_policy::http::App {
        name: "Game 00".into(),
        uuid: "install-0".into(),
        ..game(1000)
    }]));
    f.l.profiles.entries = names
        .iter()
        .zip(1u64..)
        .map(|(name, id)| crate::config::Profile::new(id, *name, Default::default()))
        .collect();
    f.l.go(Screen::Game {
        host: pc,
        app: 1000,
    });
    f.settle();
    f
}

/// The last `text` drawn below the chrome: a popup's rows come after the page's.
pub(super) fn last_text_at(f: &Frames, text: &str) -> egui::Pos2 {
    f.placed
        .iter()
        .rfind(|(t, r, _)| t == text && r.top() > frame::bar_end(&f.ctx))
        .map(|p| p.1.center())
        .unwrap_or_else(|| panic!("{text} in {:?}", f.drawn))
}

/// Where the round Back shows, on a page that has one.
pub(super) fn back_rect(f: &Frames) -> Option<Rect> {
    f.ctx.read_response(Id::unique("back")).map(|r| r.rect)
}

/// Before any PC, Home and PCs both link How to connect under their main action, as Android's
/// empty discovery card does, and it opens the pairing guide.
/// Frames over a list with no PCs, on a network being searched.
pub(super) fn first_run_frames(records: Vec<crate::config::HostRecord>) -> Frames {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut l = launcher(true, false);
    l.identity_ready = true;
    let mut hosts = Hosts::without_discovery(records, Arc::new(|| {}));
    hosts.discovering = true;
    Frames::over(ctx, l, hosts)
}

/// The colours a galley of `text` is drawn in.
pub(super) fn galley_inks(shape: &egui::Shape, text: &str, out: &mut Vec<Color32>) {
    match shape {
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| galley_inks(s, text, out)),
        egui::Shape::Text(t) if t.galley.text() == text => out.push(t.fallback_color),
        _ => {}
    }
}

/// Home on its own, gathered as the page does.
pub(super) fn draw_home(
    l: &mut Launcher,
    ui: &mut Ui,
    view: &View<'_>,
    commands: &mut Vec<Command>,
) {
    let sources: Vec<Source> = view.hosts.list.iter().map(Source::of).collect();
    let data = home::HomeData::gather(l, &sources);
    l.home(ui, view, &sources, data, commands);
    glass::flush_deferred(ui);
}

/// The outlines of the glass meshes that hold `color`: glass paints meshes, not filled rects.
pub(super) fn meshes_holding(shapes: &[egui::epaint::ClippedShape], color: Color32) -> Vec<Rect> {
    fn walk(shape: &egui::Shape, color: Color32, out: &mut Vec<Rect>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, color, out)),
            egui::Shape::Mesh(mesh) if mesh.vertices.iter().any(|v| v.color == color) => {
                out.push(mesh.calc_bounds())
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    for clipped in shapes {
        walk(&clipped.shape, color, &mut found);
    }
    found
}

/// What each text shape shows on screen (a cut line ends in "…"), with where it landed.
pub(super) fn collect_visible(shape: &egui::Shape, out: &mut Vec<(String, Rect)>) {
    match shape {
        egui::Shape::Text(text) => {
            let shown: String = text.galley.rows.iter().map(|row| row.text()).collect();
            out.push((shown, text.galley.rect.translate(text.pos.to_vec2())));
        }
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect_visible(s, out)),
        _ => {}
    }
}

pub(super) fn visible(f: &Frames) -> Vec<(String, Rect)> {
    let mut shown = Vec::new();
    for clipped in &f.shapes {
        collect_visible(&clipped.shape, &mut shown);
    }
    shown
}

pub(super) fn hover_card(f: &mut Frames, card: Rect) {
    f.frame(vec![egui::Event::PointerMoved(card.center())]);
    for _ in 0..30 {
        f.frame(Vec::new());
    }
}

/// The card of the only PC, by its own id.
pub(super) fn pc_card_rect(f: &Frames) -> Rect {
    let id = f.hosts.list[0].id;
    f.ctx
        .read_response(Id::unique(("pc-card", id)))
        .expect("the card")
        .rect
}

/// A PC's page with `count` apps, some running.
pub(super) fn app_grid(count: i32, running: i32) -> Frames {
    let games: Vec<_> = (1..=count)
        .map(|id| nightjar_policy::http::App {
            name: format!("App {id}"),
            ..game(id)
        })
        .collect();
    let mut f = Frames::with(
        record("Den", true, true),
        Reach::Online,
        Some(answer(true, running)),
        games,
    );
    let id = f.hosts.list[0].id;
    f.size = vec2(1280.0, 800.0);
    f.l.go(Screen::Apps(id));
    f.settle();
    f
}

/// Where the control that has the focus stands.
pub(super) fn focused_rect(f: &Frames) -> Rect {
    f.ctx
        .memory(|m| m.focused())
        .and_then(|id| f.ctx.read_response(id))
        .expect("something has the focus")
        .rect
}

/// The top bar over Den's page, with Attic not paired and Cellar asleep. Ids in that order.
pub(super) fn three_pcs() -> (Frames, [u64; 3]) {
    let mut attic = record("Attic", false, false);
    attic.address = "192.0.2.77".into();
    let mut cellar = record("Cellar", true, true);
    cellar.address = "192.0.2.78".into();
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut l = launcher(false, false);
    l.go(Screen::Hosts);
    let mut hosts = Hosts::without_discovery(
        vec![record("Den", true, true), attic, cellar],
        Arc::new(|| {}),
    );
    for (host, reach) in hosts
        .list
        .iter_mut()
        .zip([Reach::Online, Reach::Online, Reach::Offline])
    {
        host.reach = reach;
    }
    hosts.list[0].apps = Apps::Loaded(Arc::new(vec![game(1)]));
    let ids = [hosts.list[0].id, hosts.list[1].id, hosts.list[2].id];
    let mut f = Frames::over(ctx, l, hosts);
    f.l.go(Screen::Apps(ids[0]));
    f.settle();
    (f, ids)
}

/// Where the bar's capsule is, by the name in it.
pub(super) fn capsule_at(f: &Frames, name: &str) -> Pos2 {
    f.placed
        .iter()
        .find(|(t, r, _)| t == name && r.top() < 68.0)
        .expect("the capsule names its PC")
        .1
        .center()
}

pub(super) fn focus_capsule(f: &mut Frames) {
    f.ctx.memory_mut(|m| m.request_focus(Id::unique("top-pc")));
    f.settle();
}

/// The name in the row that has the focus, if a row of the sheet has it.
pub(super) fn focused_row(f: &Frames) -> Option<String> {
    let rect = f
        .ctx
        .memory(|m| m.focused())
        .and_then(|id| f.ctx.read_response(id))?
        .rect;
    f.placed
        .iter()
        .find(|(t, r, _)| {
            rect.height() == 52.0
                && rect.contains_rect(*r)
                && ["Den", "Attic", "Cellar"].contains(&t.as_str())
        })
        .map(|(t, ..)| t.clone())
}

/// The demo library's cover art (the same covers the Android demo and README use).
pub(super) fn demo_art(ctx: &egui::Context, n: usize) -> Art {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../app/src/debug/assets/demo/art/{}.jpg", n + 1));
    let image = image::load_from_memory(&std::fs::read(&path).expect("the demo cover"))
        .expect("a JPEG")
        .to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    let color_image = egui::ColorImage::from_rgba_unmultiplied(size, &image);
    let tex = ctx.load_texture(
        format!("demo-art-{n}"),
        color_image.clone(),
        egui::TextureOptions::LINEAR,
    );
    crate::ambient::register_cover(ctx, tex.id(), &color_image);
    Art::Ready(tex)
}

/// The showcase library. Store keys as a host sends them (console.rs names them). Ten Steam games
/// overflow a row at both sizes, so Steam's ends in its All tile; one Epic game is not installed.
pub(super) const POLISH_GAMES: [(&str, &str); 19] = [
    ("Desktop", ""),
    ("Racing Game", "steam"),
    ("Open World", "steam"),
    ("Space Sim", "microsoft"),
    ("Puzzle Night", "gog"),
    ("Retro Arcade", "steam"),
    ("Strategy", "battlenet"),
    ("Music Studio", "steam"),
    ("Ocean Explorer", "steam"),
    ("Skybound", "steam"),
    ("Ashfall", "microsoft"),
    ("Brightwater", "steam"),
    ("Cinder Road", "steam"),
    ("Deep Field", "steam"),
    ("Ember Keep", "steam"),
    ("Frostline", "epic"),
    ("Glass Harbor", "battlenet"),
    ("Hollow Peak", "epic"),
    ("Iron Tide", ""),
];

/// Presses Down until focus lands on the widget drawn with `text` (a menu's value or item, a
/// field's number). False when it never does.
pub(super) fn focus_down_to(f: &mut Frames, text: &str) -> bool {
    for _ in 0..16 {
        f.press(Key::ArrowDown);
        let focused = f
            .ctx
            .memory(|m| m.focused())
            .and_then(|id| f.ctx.read_response(id))
            .map(|r| r.rect);
        let at = f
            .placed
            .iter()
            .find(|(t, ..)| t == text)
            .map(|p| p.1.center());
        if focused.zip(at).is_some_and(|(r, at)| r.contains(at)) {
            return true;
        }
    }
    false
}

/// An inherited game setting opened and chosen with the controller alone, its menu item picked
/// by A (keyboard Enter) or by a screen reader's action.
pub(super) fn pick_inherited_frame_rate(by_reader: bool) {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = vec2(1280.0, 4000.0);
    f.l.settings.fps = 120;
    let id = f.hosts.list[0].id;
    f.l.go(Screen::Apps(id));
    f.l.open_app_settings(id, &f.hosts.list[0], game(7));
    f.settle();
    assert!(
        focus_down_to(&mut f, "120 fps"),
        "Down reaches the inherited Frame rate menu"
    );
    f.press(Key::Enter);
    assert!(
        focus_down_to(&mut f, "60 fps"),
        "Down walks into the open menu: {:?}",
        f.drawn
    );
    assert!(
        f.l.edit_overrides.is_empty(),
        "walking the menu chooses nothing"
    );
    if by_reader {
        let item = f.ctx.memory(|m| m.focused()).unwrap();
        let click = egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Click,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: item.accesskit_id(),
            data: None,
        };
        f.frame(vec![egui::Event::AccessKitActionRequest(click)]);
        f.settle();
    } else {
        f.press(Key::Enter);
    }
    assert!(
        f.l.edit_overrides.has(&["fps"]),
        "the chosen item overrides the row"
    );
    assert_eq!(f.l.edit_overrides.apply(&f.l.inherited_settings).fps, 60);
    assert!(
        !shows(&f, "240 fps"),
        "choosing closes the menu: {:?}",
        f.drawn
    );
    assert!(
        focus_shows(&f, "60 fps"),
        "choosing returns to the edited row"
    );
    let commands = f.press(Key::Escape);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::SaveAppSettings(_))),
        "B leaves and saves"
    );
}

/// A paired PC whose library holds `games` (title, store key, installed), on Home.
pub(super) fn home_with_stores(games: &[(&str, &str, bool)]) -> Frames {
    use rubylight_native_api::library::{Artwork, Game, Library, Store};
    let games = games
        .iter()
        .enumerate()
        .map(|(n, (title, key, installed))| Game {
            install_id: format!("install-{n}"),
            app_id: 1000 + n as u32,
            title: (*title).into(),
            game_id: Some(format!(
                "{}:{n}",
                if key.is_empty() { "custom" } else { key }
            )),
            store: (!key.is_empty()).then(|| Store {
                source: (*key).into(),
                id: n.to_string(),
                name: String::new(),
            }),
            installed: Some(*installed),
            running: false,
            artwork: Artwork {
                cover: None,
                hero: None,
                version: String::new(),
            },
            last_played: None,
            playtime_minutes: None,
            collections: Vec::new(),
            update: None,
        })
        .collect();
    let mut f = Frames::with(
        record("Desk", true, true),
        Reach::Online,
        Some(answer(true, 0)),
        Vec::new(),
    );
    f.hosts.list[0].native.library = Some(Arc::new(Library {
        revision: "r1".into(),
        games,
    }));
    f.l.go(Screen::Home);
    f.settle();
    f
}

/// Twelve Steam games, two from Epic, Battle.net and Xbox each, one not installed, and an app of no store.
pub(super) fn store_mix() -> Frames {
    let mut games: Vec<(String, &str, bool)> = (0..12)
        .map(|n| (format!("Steam {n:02}"), "steam", true))
        .collect();
    games.extend([
        ("Fortnite".to_owned(), "epic", true),
        ("Alan Wake 2".to_owned(), "epic", false),
        ("Diablo IV".to_owned(), "battlenet", true),
        ("Overwatch 2".to_owned(), "battlenet", true),
        ("Halo Infinite".to_owned(), "microsoft", true),
        ("Forza Horizon 5".to_owned(), "microsoft", true),
        ("Desktop".to_owned(), "", true),
    ]);
    let borrowed: Vec<(&str, &str, bool)> =
        games.iter().map(|(t, k, i)| (t.as_str(), *k, *i)).collect();
    home_with_stores(&borrowed)
}

pub(super) fn in_collections(f: &mut Frames, games: &[(&str, &[&str])]) {
    f.hosts.list[0].native.collections = Arc::new(
        games
            .iter()
            .map(|(id, names)| {
                (
                    (*id).to_owned(),
                    names.iter().map(|n| (*n).to_owned()).collect(),
                )
            })
            .collect(),
    );
    f.settle();
}

/// The demo library in a window of this size, on Home.
pub(super) fn demo_frames(size: egui::Vec2) -> Frames {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut l = launcher(true, false);
    let mut hosts = Hosts::without_discovery(super::demo::records(), Arc::new(|| {}));
    super::demo::fill(&mut hosts, &mut l, &ctx);
    let mut f = Frames::over(ctx, l, hosts);
    f.size = size;
    f.settle();
    f
}

pub(super) fn demo_page(f: &mut Frames, page: super::demo::Page) {
    let waker: crate::hosts::Waker = Arc::new(|| {});
    let command = {
        let Frames { l, hosts, .. } = &mut *f;
        l.demo_page(page, hosts, waker)
    };
    if let Some(Command::ProfileSettings(id)) = command {
        f.l.go(Screen::ProfileSettings(id));
    }
    f.settle();
    f.settle();
}

pub(super) fn wheel(f: &mut Frames, at: Pos2, points: f32) {
    f.frame(vec![egui::Event::PointerMoved(at)]);
    f.frame(vec![egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, points),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    }]);
    for _ in 0..5 {
        f.settle();
    }
}

/// Where a destination of the top bar is drawn.
pub(super) fn destination_at(f: &Frames, name: &str) -> Rect {
    if let Some(response) = f.ctx.read_response(Id::unique(("nav", name))) {
        return response.rect;
    }
    f.placed
        .iter()
        .filter(|(t, ..)| t == name)
        .map(|p| p.1)
        .min_by(|a, b| a.top().total_cmp(&b.top()))
        .expect(name)
}

/// Drops egui's focus, as a click on blank space or Escape does.
pub(super) fn drop_focus(f: &mut Frames) {
    f.ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id)
        }
    });
    f.settle();
    assert_eq!(f.ctx.memory(|m| m.focused()), None);
}

/// A controller press as app/launcher.rs hands it to egui.
pub(super) fn pad_press(f: &mut Frames, key: Key) {
    let events = f.l.controller_key(&f.ctx, key);
    f.frame(events);
    f.settle();
}

/// A launcher on Settings → Latency benchmark, with this device's display and audio read.
pub(super) fn latency_benchmark_frames(high: bool) -> Frames {
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut l = launcher(false, false);
    l.settings.high_contrast = high;
    l.go(Screen::LatencyBenchmark);
    l.latency_bench.device = Some(crate::latency_bench::Device {
        panel_hz: Some(143.998),
        audio: Some((48_000, 480)),
        gpu: None,
    });
    let mut f = Frames::over(
        ctx,
        l,
        Hosts::without_discovery(Vec::new(), Arc::new(|| {})),
    );
    f.size = vec2(1280.0, 800.0);
    f
}

pub(super) fn opened_link(name: &str) -> rubylight_protocol::pairing_uri::PairingUri {
    rubylight_protocol::pairing_uri::PairingUri {
        host: "192.168.6.2".into(),
        port: 47989,
        otp: "4821".into(),
        passphrase: "hunter2".into(),
        unique_id: String::new(),
        cert_sha256: [7; 32],
        name: name.into(),
    }
}

pub(super) fn pairs(commands: &[Command]) -> bool {
    commands.iter().any(|c| matches!(c, Command::PairLink(_)))
}

pub(super) fn invite(name: &str, expires: u64) -> rubylight_protocol::invite_uri::ParsedInvite {
    rubylight_protocol::invite_uri::ParsedInvite::V1(rubylight_protocol::invite_uri::InviteUri {
        secret: [3; 32],
        unique_id: "HOST-1".into(),
        cert_sha256: [7; 32],
        name: name.into(),
        expires,
        permission: "controller".into(),
        ports: rubylight_protocol::invite_uri::InvitePorts {
            http: 47989,
            https: 47984,
            ..Default::default()
        },
        session: None,
        endpoints: Vec::new(),
        nat: String::new(),
        ipv6: Vec::new(),
        lan: Vec::new(),
        external_ipv4: None,
        mapped_ports: false,
    })
}

pub(super) fn redeems(commands: &[Command]) -> bool {
    commands
        .iter()
        .any(|c| matches!(c, Command::RedeemInvite(_)))
}

/// What a screen reader is told is on screen, with where.
pub(super) fn read_out(f: &Frames) -> Vec<(String, egui::accesskit::Rect)> {
    f.access
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .filter_map(|(_, n)| Some((n.label().or(n.value())?.to_owned(), n.bounds()?)))
        .collect()
}

/// The first full-window fill under the page, before any controls or dialogs.
pub(super) fn canvas_fill(f: &Frames) -> Color32 {
    f.shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(r)
                if r.rect == f.ctx.content_rect() && r.fill != Color32::TRANSPARENT =>
            {
                Some(r.fill)
            }
            _ => None,
        })
        .expect("opaque canvas")
}

/// The demo's PCs page: one running a game, one online, one asleep and one not paired.
pub(super) fn four_pcs() -> Frames {
    pcs_more(0)
}

/// [`four_pcs`] and `more` paired PCs after them.
pub(super) fn pcs_more(more: usize) -> Frames {
    let mut records = vec![
        record("Living Room PC", true, true),
        record("Studio PC", true, true),
        record("Office PC", true, true),
        record("Game Room PC", false, false),
    ];
    records.extend((0..more).map(|n| record(&format!("PC {n}"), true, false)));
    for (n, record) in records.iter_mut().enumerate() {
        record.address = format!("192.0.2.{}", 80 + n);
    }
    crate::theme::own_palette();
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    let mut l = launcher(false, false);
    l.go(Screen::Hosts);
    let mut hosts = Hosts::without_discovery(records, Arc::new(|| {}));
    for (host, reach) in
        hosts
            .list
            .iter_mut()
            .zip([Reach::Online, Reach::Online, Reach::Offline, Reach::Online])
    {
        host.reach = reach;
    }
    hosts.list[0].apps = Apps::Loaded(Arc::new(vec![game(1)]));
    Frames::over(ctx, l, hosts)
}

/// A small cover texture of this test's own.
pub(super) fn cover_texture(f: &Frames, name: &str) -> egui::TextureHandle {
    f.ctx.load_texture(
        name,
        egui::ColorImage::new([3, 4], vec![Color32::GRAY; 12]),
        egui::TextureOptions::LINEAR,
    )
}

/// A PC with one game in its list, and the launch of that game as app/launch.rs hands it to the scene.
pub(super) fn launching() -> (Frames, ConnectingView) {
    let mut f = Frames::with(
        record("Living Room PC", true, true),
        Reach::Online,
        Some(answer(true, 0)),
        vec![nightjar_policy::http::App {
            name: "Racing Game".into(),
            ..game(7)
        }],
    );
    let launch = ConnectingView {
        app: "Racing Game".into(),
        host: "Living Room PC".into(),
        stage: "Checking network profile".into(),
        host_id: f.hosts.list[0].id,
        app_id: 7,
        notice: None,
        hint: None,
    };
    f.connecting = Some(launch.clone());
    f.settle();
    (f, launch)
}

/// Clicks the last `text` drawn: a dialog's, over the page.
pub(super) fn click_in_dialog(f: &mut Frames, text: &str) -> Vec<Command> {
    let at = f
        .placed
        .iter()
        .rev()
        .find(|(t, ..)| t == text)
        .unwrap_or_else(|| panic!("{text:?} is not drawn: {:?}", f.drawn))
        .1
        .center();
    f.click_at(at, egui::PointerButton::Primary)
}

/// Where the control `id` stands. What is an icon has no words to find it by.
pub(super) fn at_id(f: &Frames, id: &str) -> egui::Rect {
    f.ctx.read_response(Id::unique(id)).expect(id).rect
}

/// Opens the menu under a stage's More, where what is done seldom is: the game page's or Home's.
pub(super) fn open_options(f: &mut Frames, id: &str) {
    let more = f.ctx.read_response(Id::unique(id)).expect(id).rect;
    f.click_at(more.center(), egui::PointerButton::Primary);
    f.settle();
    assert!(matches!(f.l.dialog, Dialog::GameMenu { .. }), "{id}");
}

pub(super) fn game_facts(
    genres: &[&str],
    themes: &[&str],
    normally_hours: u64,
) -> nightjar_policy::game_info::cache::Facts {
    nightjar_policy::game_info::cache::Facts {
        name: String::new(),
        genres: genres.iter().map(|g| (*g).to_owned()).collect(),
        themes: themes.iter().map(|t| (*t).to_owned()).collect(),
        hastily: Some(normally_hours * 3600 * 3 / 4),
        normally: Some(normally_hours * 3600),
        completely: Some(normally_hours * 3600 * 2),
        ..Default::default()
    }
}

/// The key the first PC's game `title` keeps its facts under, as the pages look it up.
pub(super) fn facts_key(f: &Frames, title: &str) -> String {
    let game = f.hosts.list[0]
        .library()
        .expect("a library")
        .games
        .iter()
        .find(|g| g.title == title)
        .expect(title);
    let looked_up = crate::hosts::game_of(&game.title, game.game_id.as_deref(), None);
    nightjar_policy::game_info::names::key(&looked_up.name, looked_up.steam)
}

/// Lets the first PC say which of its monitors a stream may start on, under these names, as this
/// app does once the PC answered.
pub(super) fn offer_monitors(f: &mut Frames, names: &[&str]) {
    use rubylight_native_api::launch_monitor::{LaunchDisplay, LaunchMonitor, LaunchMonitors};
    f.l.launch_monitors = true;
    let native = files::tests::native("\"session.launch_monitor\"", false, false);
    let pc = &mut f.hosts.list[0];
    let running = pc.info.as_ref().map_or(0, |info| info.current_game);
    let mut info = files::tests::native_answer();
    info.current_game = running;
    crate::hosts::merge_native(&mut info, Some(&native));
    pc.info = Some(info);
    let monitors = names
        .iter()
        .zip(1u8..)
        .map(|(name, index)| LaunchMonitor {
            id: format!("monitor-{index}"),
            index,
            name: format!(r"\\.\DISPLAY{index}"),
            friendly_name: (*name).into(),
            width: if index == 1 { 3840 } else { 2560 },
            height: if index == 1 { 2160 } else { 1440 },
            refresh_millihz: if index == 1 { 120_000 } else { 59_951 },
            primary: index == 1,
        })
        .collect();
    let read = &mut pc.native.launch_monitors;
    read.asked(std::time::Instant::now());
    read.answered(Ok(LaunchMonitors {
        monitors,
        display: LaunchDisplay::Monitor,
        apps: Vec::new(),
    }));
}
