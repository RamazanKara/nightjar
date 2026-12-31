//! Library filtering, loading placeholders, play-state resolution, and launch policy helpers.

use super::*;

/// The games of `pool` under `filter` whose title holds the lowercase `words`, in `sort`'s order.
#[cfg(test)]
pub(super) fn matching<'a>(
    pool: &'a [console::Entry],
    filter: &console::LibraryFilter,
    words: &str,
    sort: console::Sort,
    played: console::Played<'_>,
) -> Vec<&'a console::Entry> {
    let mut shown = console::filtered(pool, filter, sort, played);
    if !words.is_empty() {
        shown.retain(|entry| entry.title.to_lowercase().contains(words));
    }
    shown
}

/// Safe O(1) index of `entry` within its owning slice `pool`.
pub(in crate::ui) fn entry_index_in(pool: &[console::Entry], entry: &console::Entry) -> usize {
    let base = pool.as_ptr() as usize;
    let ptr = (entry as *const console::Entry) as usize;
    let idx = (ptr - base) / std::mem::size_of::<console::Entry>();
    debug_assert!(idx < pool.len() && std::ptr::eq(&pool[idx], entry));
    idx
}

/// A library entry as a facts lookup takes it, with the key its facts are kept under.
#[cfg(test)]
pub(in crate::ui) fn entry_game(
    entry: &console::Entry,
) -> (String, nightjar_policy::game_info::job::Game) {
    let steam = nightjar_policy::game_info::names::steam_id(entry.key.strip_prefix("game:"));
    let game = nightjar_policy::game_info::job::Game {
        name: entry.title.clone(),
        steam,
    };
    (
        nightjar_policy::game_info::names::key(&game.name, steam),
        game,
    )
}

/// A length bucket's name in the Length chip and its list.
pub(in crate::ui) fn length_name(
    length: nightjar_policy::game_info::library::Length,
) -> &'static str {
    use nightjar_policy::game_info::library::Length;
    match length {
        Length::Short => en("Under 5 hours"),
        Length::Medium => en("5 to 15 hours"),
        Length::Long => en("15 to 40 hours"),
        Length::VeryLong => en("Over 40 hours"),
    }
}

/// What each chip would show for the lowercase search `words`, computed in a single unsorted pass
/// over `entries` and `hidden` using precomputed lowercase titles.
pub(super) fn count_chips(
    chips: &mut [console::FilterChip],
    entries: &[console::Entry],
    entry_meta: &[console::EntryMeta],
    hidden: &[console::Entry],
    hidden_meta: &[console::EntryMeta],
    words: &str,
) {
    if words.is_empty() {
        return;
    }
    debug_assert_eq!(entries.len(), entry_meta.len());
    debug_assert_eq!(hidden.len(), hidden_meta.len());
    let matching = entries
        .iter()
        .zip(entry_meta)
        .filter_map(|(entry, meta)| meta.title_lower.contains(words).then_some(entry));
    let hidden_count = hidden_meta
        .iter()
        .filter(|meta| meta.title_lower.contains(words))
        .count();
    nightjar_policy::console::filters::recount_filters(chips, matching, hidden_count);
}

/// The places of `rows` lines of covers while the games are on their way, at least
/// `least` wide as the covers that will land there are, under one chip of `words` with a spinner. A
/// screen reader hears the words.
pub(in crate::ui) fn loading_covers(ui: &mut Ui, words: &str, rows: usize, least: f32) {
    let grid = CoverGrid::on(ui, least);
    let top = ui.cursor().min;
    let row_h = cover_height(grid.width) + Caption::name(grid.width).height();
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = grid.row_gap;
        for _ in 0..rows {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = grid.gap;
                for _ in 0..grid.columns {
                    cover_placeholder(ui, grid.width);
                }
            });
        }
    });
    let room = Rect::from_min_size(
        top,
        vec2(ui.available_width(), rows as f32 * (row_h + grid.row_gap)),
    );
    loading_chip(ui, room, words);
}

/// `words` with a spinner, over the middle of the places held for the covers.
fn loading_chip(ui: &mut Ui, room: Rect, words: &str) {
    const H: f32 = 40.0;
    const R: f32 = 8.0;
    let said = words.to_owned();
    let words = ui
        .painter()
        .layout_no_wrap(said.clone(), regular(text::LABEL), *ON_SURFACE);
    let rect = Rect::from_center_size(
        room.center(),
        vec2(14.0 + 2.0 * R + 10.0 + words.size().x + 18.0, H),
    );
    let mut out = Vec::new();
    glass::control(
        &mut out,
        ui.ctx(),
        rect,
        crate::theme::plugin_metrics::control(design_tokens::RADIUS_CONTROL),
    );
    ui.painter().extend(out);
    let spinning = Rect::from_min_size(
        pos2(rect.left() + 14.0, rect.center().y - R),
        Vec2::splat(2.0 * R),
    );
    ui.scope_builder(UiBuilder::new().max_rect(spinning), |ui| spinner(ui, R));
    ui.painter().galley(
        pos2(
            spinning.right() + 10.0,
            rect.center().y - words.size().y / 2.0,
        ),
        words,
        *ON_SURFACE,
    );
    ui.interact(rect, Id::unique(("loading-chip", &said)), Sense::hover())
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &said));
}

/// A game's cover as it should show now: what is known of it, and for a PC that is up and has yet to
/// be asked, on its way. A PC that is away sends none, so its covers without art are tiles.
pub(in crate::ui) fn shown_art<'a>(view: &'a View<'_>, host: u64, app: u32) -> Option<&'a Art> {
    let pc = view.hosts.get(host)?;
    match pc.art.get(&(app as i32)) {
        Some(art) => Some(art),
        None if pc.reach == Reach::Online => Some(&Art::Loading),
        None => None,
    }
}

/// [`shown_art`] gated on `has_cover`: when the PC reports no cover URL (`!has_cover`), an online
/// PC immediately shows its fallback gradient tile instead of waiting on a placeholder.
pub(in crate::ui) fn shown_cover_art<'a>(
    view: &'a View<'_>,
    host: u64,
    app: u32,
    has_cover: bool,
) -> Option<&'a Art> {
    let pc = view.hosts.get(host)?;
    match pc.art.get(&(app as i32)) {
        Some(art) => Some(art),
        None if has_cover && pc.reach == Reach::Online => Some(&Art::Loading),
        None => None,
    }
}

/// Whether a paired PC that is up and shares its library has not sent it yet.
pub(in crate::ui) fn library_loading(launcher: &Launcher, view: &View<'_>) -> bool {
    view.hosts.list.iter().any(|h| {
        launcher.in_library(h)
            && h.reach == Reach::Online
            && h.paired()
            && h.native_api()
            && h.native.library.is_none()
            && h.native.error.is_none()
    })
}

/// A Favourites card's focus key.
pub(in crate::ui) fn favourite_key(item: &console::Starred) -> String {
    format!("favourite:{}:{}", item.host, item.app_id)
}

/// The card to focus once favourite `index` loses its star: the next, else the previous; None
/// when it was the last.
pub(in crate::ui) fn favourite_neighbour(
    starred: &[console::Starred],
    index: usize,
) -> Option<String> {
    console::neighbour(starred.len(), index).map(|near| favourite_key(&starred[near]))
}

/// The card to focus once the game of card `key` leaves the screen: the next card of another game,
/// else the previous; None when there is none. `cards` are the screen's, in the order drawn, each
/// with its game: a game shown in several rows leaves all of them.
pub(in crate::ui) fn card_neighbour(cards: &[(String, String)], key: &str) -> Option<String> {
    let at = cards.iter().position(|(card, _)| card == key)?;
    let game = &cards[at].1;
    cards[at + 1..]
        .iter()
        .chain(cards[..at].iter().rev())
        .find(|(_, other)| other != game)
        .map(|(card, _)| card.clone())
}

/// A PC card can switch from opening the library to resuming a game during a click.
pub(in crate::ui) fn pc_card_clicked(response: &Response, host: &Host, quick_resume: bool) -> bool {
    let resume = quick_resume.then(|| running_target(host));
    let checking = pcs::card_checking(host);
    clicked_for(
        response,
        (
            host.id,
            &host.record.unique_id,
            host.paired(),
            host.reach == Reach::Online,
            checking,
            resume,
        ),
    ) && !checking
}

/// Quick resume: a paired PC running a game from its known library goes straight back into it.
pub(in crate::ui) fn host_clicked(host: &Host, quick_resume: bool, commands: &mut Vec<Command>) {
    let running = running_entry(host);
    if let Some(app) =
        running.filter(|_| nightjar_policy::launch::resumes_on_pc_tap(quick_resume, true))
    {
        commands.push(Command::Launch {
            host: host.id,
            app: app.id,
            resume: true,
        });
    } else if host.paired() {
        commands.push(Command::OpenApps(host.id));
    } else if host.reach == Reach::Online {
        commands.push(Command::Pair(host.id));
    } else if !host.checking {
        commands.push(Command::Refresh(host.id));
    }
}

/// Whether a game offers Input-only through a small stream, and what blocks it now: only an
/// ordinary game on a PC without its own Input-only mode, with the setting on, that leaves the
/// PC's running game alone.
pub(in crate::ui) fn small_stream_offer(
    host: &Host,
    app: &nightjar_policy::http::App,
    running: bool,
    any_host: bool,
) -> Option<Option<nightjar_policy::launch::InputOnlyBlocker>> {
    use nightjar_policy::launch::{self, InputOnlyMode};
    let lists_input_only = matches!(&host.apps, Apps::Loaded(apps) if apps.iter().any(|a| a.role(false) == nightjar_policy::http::AppRole::InputOnly));
    let tiles = host.info.as_ref().is_some_and(|i| {
        i.capabilities
            .has(nightjar_policy::http::Feature::RemoteSessionTiles)
    });
    let offered = app.control == nightjar_policy::http::AppControl::None
        && launch::keeps_running_game(host.running_app().is_some(), running)
        && launch::input_only_mode(any_host, tiles, lists_input_only) == InputOnlyMode::SmallStream;
    let permission = host.info.as_ref().and_then(|i| i.permission).map(u64::from);
    offered.then(|| launch::small_stream_blocker(host.paired(), permission))
}

/// The launch policy's names for an app's role and control tile.
pub fn policy_role(role: nightjar_policy::http::AppRole) -> nightjar_policy::launch::Role {
    use nightjar_policy::http::AppRole;
    use nightjar_policy::launch::Role;
    match role {
        AppRole::Stream => Role::Stream,
        AppRole::RemoteMonitor => Role::RemoteMonitor,
        AppRole::InputOnly => Role::InputOnly,
    }
}

pub(in crate::ui) fn policy_control(
    control: nightjar_policy::http::AppControl,
) -> nightjar_policy::launch::Control {
    use nightjar_policy::http::AppControl;
    use nightjar_policy::launch::Control;
    match control {
        AppControl::None => Control::None,
        AppControl::Resume => Control::Resume,
        AppControl::DisconnectMonitor => Control::DisconnectMonitor,
        AppControl::DisconnectInput => Control::DisconnectInput,
        AppControl::Terminate => Control::Terminate,
        AppControl::Monitor => Control::Monitor,
        AppControl::Input => Control::Input,
        AppControl::RunningGame => Control::RunningGame,
    }
}

/// A PC can reuse an app number or move an installation to another number.
pub(in crate::ui) fn is_running_entry(host: &Host, app: &nightjar_policy::http::App) -> bool {
    host.info.as_ref().is_some_and(|info| {
        info.current_game != 0
            && app.matches_running_app(info.current_game, info.current_game_uuid.as_deref())
    })
}

/// The library entry of the app the PC is running, when its library is known.
pub(in crate::ui) fn running_entry(host: &Host) -> Option<&nightjar_policy::http::App> {
    host.running_app()?;
    if availability::Availability::of(host, None) != availability::Availability::Ready {
        return None;
    }
    match &host.apps {
        Apps::Loaded(apps) => apps
            .iter()
            .find(|a| is_running_entry(host, a) && !a.is_control_action()),
        _ => None,
    }
}

/// Identify what Resume or Quit would affect even on PCs without a current-game UUID.
pub(in crate::ui) fn running_target(host: &Host) -> impl std::hash::Hash + '_ {
    let current = host
        .info
        .as_ref()
        .map(|info| (info.current_game, info.current_game_uuid.as_deref()));
    let entry = running_entry(host).map(|app| (app.id, &app.uuid, &app.name));
    (host.id, &host.record.unique_id, current, entry)
}

/// A name that starts a sentence: the stand-in "the running app" gets its capital, a game's own
/// name stays as it is spelled.
pub fn at_sentence_start(name: &str) -> String {
    if name != tr("the running app") {
        return name.to_owned();
    }
    let mut chars = name.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// A live, movable game. A reused number in either the saved library or the app list is not
/// enough to show another device's name. Wait for the list before accepting a press.
pub(super) fn other_player(
    host: &Host,
    game: &rubylight_native_api::library::Game,
    known: Option<&nightjar_policy::http::App>,
) -> Option<String> {
    use nightjar_policy::http::{Feature, session_held_by_other_device};
    let session = host.native.session.as_ref()?;
    let playing = session.playing_on.as_ref()?;
    if !session_held_by_other_device(session)
        || !session.game_running
        || !host.info.as_ref()?.capabilities.has(Feature::ContinueHere)
        || matches!(host.apps, Apps::Loaded(_) | Apps::Failed(_)) && known.is_none()
    {
        return None;
    }
    let app = &playing.app;
    let same = if !game.install_id.is_empty() && !app.install_id.is_empty() {
        game.install_id.eq_ignore_ascii_case(&app.install_id)
    } else {
        game.app_id == app.app_id
    };
    (same && known.is_none_or(|a| plays_this_game(Some(a), a.id, playing)))
        .then(|| playing.device.trim().to_owned())
}

/// The game's title and the device playing it, when selecting `app` asks first because another
/// device plays that very game. Never on a PC that does not offer moving the stream.
pub fn playing_elsewhere(
    host: &Host,
    app: i32,
    read: &nightjar_policy::http::StreamMove,
) -> Option<(String, String)> {
    let offered = host.info.as_ref().is_some_and(|info| {
        info.capabilities
            .availability(nightjar_policy::http::Feature::ContinueHere)
            == nightjar_policy::http::Availability::Supported
    });
    let playing = read.playing_on.as_ref();
    let known = match &host.apps {
        crate::hosts::Apps::Loaded(apps) => apps.iter().find(|known| known.id == app),
        _ => None,
    };
    let same = playing.is_some_and(|playing| plays_this_game(known, app, playing));
    if !nightjar_policy::continue_here::asks_on_select(offered, true, same) {
        return None;
    }
    playing.map(|playing| (playing.app.title.clone(), playing.device.clone()))
}

/// The app a join starts: `app`, or the game the PC says runs when `app` is a tile that only names
/// a way to reach it (a stream's Resume or Running Game).
pub fn join_target(
    known: Option<&nightjar_policy::http::App>,
    app: i32,
    playing: Option<&nightjar_policy::http::PlayingOn>,
) -> i32 {
    let tile = known.is_some_and(|known| known.control != nightjar_policy::http::AppControl::None);
    match playing {
        Some(playing) if tile => playing.app.app_id as i32,
        _ => app,
    }
}

/// What the prompt about another device's game starts when answered, app and resume: a tile that
/// only names a way to reach the game resumes the game itself, since the stream refuses a resume of
/// anything but the app the PC runs.
pub fn asked_start(
    known: Option<&nightjar_policy::http::App>,
    app: i32,
    resume: bool,
    playing: Option<&nightjar_policy::http::PlayingOn>,
) -> (i32, bool) {
    let target = join_target(known, app, playing);
    (target, resume || target != app)
}

/// The same game by its install id where both sides have one, as a stream's resume decides it: an
/// id alone can have been given to another game since the list was read. A tile that only names a
/// way to reach the game (a stream's Resume or Running Game) means whatever runs, as `join_target`
/// has it.
pub(in crate::ui) fn plays_this_game(
    known: Option<&nightjar_policy::http::App>,
    app: i32,
    playing: &nightjar_policy::http::PlayingOn,
) -> bool {
    use nightjar_policy::http::AppControl;
    match known {
        Some(known) if matches!(known.control, AppControl::Resume | AppControl::RunningGame) => {
            true
        }
        Some(known) => {
            known.matches_running_app(playing.app.app_id as i32, Some(&playing.app.install_id))
        }
        None => playing.app.app_id as i32 == app,
    }
}

pub fn running_name(host: &Host) -> String {
    running_entry(host).map_or_else(|| tr("the running app").into(), |app| app.name.clone())
}

/// The classic app id of the app the PC runs now, once the app list is loaded.
pub(in crate::ui) fn running_app_id(host: &Host) -> Option<i32> {
    running_entry(host).map(|app| app.id)
}

/// Whether a PC's page has the round Refresh in its head, and whether it is at work: for a list to
/// read again. A page with no list to show has that action in its middle.
pub(in crate::ui) fn head_refresh(host: &Host, refreshing_empty: Option<u64>) -> Option<bool> {
    match &host.apps {
        Apps::Loaded(apps) if !apps.is_empty() => Some(false),
        Apps::Loading if refreshing_empty != Some(host.id) => Some(true),
        _ => None,
    }
}

/// What a Resume names: the list's entry, else the id the PC reports, which is all a resume needs.
pub(in crate::ui) fn resume_target(host: &Host) -> Option<i32> {
    running_app_id(host).or_else(|| {
        let running = host.running_app()?;
        // A missing entry can resume by number. An entry with a conflicting UUID cannot.
        if let Apps::Loaded(apps) = &host.apps
            && apps
                .iter()
                .any(|a| a.id == running && !a.is_control_action() && !is_running_entry(host, a))
        {
            return None;
        }
        Some(running)
    })
}

/// Where the game page's stream size, rate and bitrate come from, for those not from the main
/// settings: a PC or profile override would otherwise hold them out of sight of the game's
/// settings ("Frame rate set for this PC").
pub(in crate::ui) fn summary_sources(
    profile: Option<&crate::config::Profile>,
    pc: Option<&Overrides>,
    game: Option<&Overrides>,
) -> Vec<String> {
    use crate::config::{Source as Layer, source};
    let rows: [(&str, &[&str]); 4] = [
        (en("Resolution"), &["width", "height", "native_scale"]),
        (en("Frame rate"), &["fps"]),
        (en("Bitrate"), &["bitrate_kbps"]),
        (en("Emulated controller"), &["emulated_controller"]),
    ];
    rows.into_iter()
        .filter_map(|(name, keys)| match source(keys, profile, pc, game) {
            Layer::Main => None,
            Layer::Game => Some(trf("{} set for this game", &[&tr(name)])),
            Layer::Pc => Some(trf("{} set for this PC", &[&tr(name)])),
            Layer::Profile(profile) => Some(trf("{} from profile {}", &[&tr(name), &profile])),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_entry(
        key: &str,
        title: &str,
        store: Option<&str>,
        installed: bool,
        collections: &[&str],
    ) -> console::Entry {
        console::Entry {
            key: key.to_owned(),
            title: title.to_owned(),
            copies: vec![console::Copy {
                host: 1,
                host_uid: "pc-1".to_owned(),
                host_name: "PC".to_owned(),
                title: title.to_owned(),
                index: 0,
                online: true,
                app_id: 1,
                install_id: key.to_owned(),
                running: false,
                installed,
                installed_raw: Some(installed),
                added: true,
                launchable: Some(installed),
                is_native: true,
                store: store.map(str::to_owned),
                store_name: store.map(str::to_owned),
                store_id: store.map(str::to_owned),
                game_id: None,
                has_cover: false,
                cover_path: None,
                cover_version: String::new(),
                hero_path: None,
                logo_path: None,
                landscape_path: None,
                last_played: None,
                playtime_minutes: None,
                collections: collections.iter().map(|s| (*s).to_owned()).collect(),
                update: None,
            }],
        }
    }

    #[test]
    fn count_chips_matches_exact_filtered_counts_without_sorting() {
        let entries = vec![
            test_entry(
                "game:steam:1145360",
                "Hades",
                Some("steam"),
                true,
                &["Action", "Faves"],
            ),
            test_entry(
                "game:steam:1145350",
                "Hades II",
                Some("steam"),
                false,
                &["Action"],
            ),
            test_entry(
                "game:epic:hades-demo",
                "Hades Demo",
                Some("epic"),
                true,
                &[],
            ),
            test_entry("app:custom:1", "Hades Helper", None, true, &[]),
            test_entry("game:gog:42", "Balatro", Some("gog"), false, &["Cards"]),
        ];
        let hidden = vec![
            test_entry(
                "game:steam:999",
                "Hades Test Build",
                Some("steam"),
                true,
                &[],
            ),
            test_entry("game:steam:888", "Other Hidden", Some("steam"), false, &[]),
        ];
        let entry_meta: Vec<_> = entries.iter().map(console::EntryMeta::of).collect();
        let hidden_meta: Vec<_> = hidden.iter().map(console::EntryMeta::of).collect();

        let make_chips = || {
            vec![
                console::FilterChip {
                    filter: console::LibraryFilter::All,
                    store_name: None,
                    count: 0,
                },
                console::FilterChip {
                    filter: console::LibraryFilter::Installed,
                    store_name: None,
                    count: 0,
                },
                console::FilterChip {
                    filter: console::LibraryFilter::NotInstalled,
                    store_name: None,
                    count: 0,
                },
                console::FilterChip {
                    filter: console::LibraryFilter::Store("steam".into()),
                    store_name: None,
                    count: 0,
                },
                console::FilterChip {
                    filter: console::LibraryFilter::Store("epic".into()),
                    store_name: None,
                    count: 0,
                },
                console::FilterChip {
                    filter: console::LibraryFilter::Games,
                    store_name: None,
                    count: 0,
                },
                console::FilterChip {
                    filter: console::LibraryFilter::Other,
                    store_name: None,
                    count: 0,
                },
                console::FilterChip {
                    filter: console::LibraryFilter::Collection("Action".into()),
                    store_name: None,
                    count: 0,
                },
                console::FilterChip {
                    filter: console::LibraryFilter::Collection("Cards".into()),
                    store_name: None,
                    count: 0,
                },
                console::FilterChip {
                    filter: console::LibraryFilter::NoCollection,
                    store_name: None,
                    count: 0,
                },
                console::FilterChip {
                    filter: console::LibraryFilter::Hidden,
                    store_name: None,
                    count: 0,
                },
            ]
        };

        for query in ["hades", "bal", "test", "nonexistent"] {
            let mut fast = make_chips();
            count_chips(
                &mut fast,
                &entries,
                &entry_meta,
                &hidden,
                &hidden_meta,
                query,
            );
            for chip in &fast {
                let pool = if chip.filter == console::LibraryFilter::Hidden {
                    &hidden
                } else {
                    &entries
                };
                let expected = matching(
                    pool,
                    &chip.filter,
                    query,
                    console::Sort::default(),
                    console::Played::default(),
                )
                .len();
                assert_eq!(
                    chip.count, expected,
                    "query={query:?} filter={:?}",
                    chip.filter
                );
            }
        }
    }

    #[test]
    fn entry_meta_matches_entry_game_normalization() {
        for entry in [
            test_entry("game:steam:1145360", "Hades", Some("steam"), true, &[]),
            test_entry("game:epic:fortnite", "Fortnite", Some("epic"), true, &[]),
            test_entry("app:custom:1", "Blender", None, true, &[]),
        ] {
            let meta = console::EntryMeta::of(&entry);
            let (expected_key, expected_game) = entry_game(&entry);
            assert_eq!(meta.facts_key, expected_key);
            assert_eq!(meta.steam_id, expected_game.steam);
            assert_eq!(meta.title_lower, entry.title.to_lowercase());
        }
    }
}
