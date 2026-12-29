//! Console projections built atop merged libraries: Continue playing, Recents, Starred,
//! game detail state, host lines, stream summaries, and classic-app reconciliation.

use super::hidden::{HiddenGames, MatchBy, install_key, is_hidden, not_hidden, saved_games};
use super::merge::{Entry, Source};
use super::{Favourite, Recent, same_install};
use crate::http::native_api::library::Game;
use crate::http::native_api::session::{ActionId, Owner, Session, State};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Whether a [`Continue`] item is actively streaming or suspended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Playing {
    Running,
    Suspended,
}

/// An active or suspended running game offered in "Continue playing".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Continue {
    pub host: u64,
    pub host_uid: String,
    pub host_name: String,
    pub app_id: u32,
    pub install_id: String,
    pub title: String,
    pub playing: Playing,
    pub suspended: bool,
    pub other_device: Option<String>,
    pub cover_path: Option<String>,
    pub cover_version: String,
}

/// Active/suspended games across online paired sources for "Continue playing".
pub fn continue_playing(sources: &[Source<'_>]) -> Vec<Continue> {
    let mut out = Vec::new();
    for source in sources {
        if !source.paired || !source.online {
            continue;
        }
        if let Some(session) = source.session
            && matches!(
                session.state,
                State::Preparing | State::Launching | State::Streaming | State::Suspended
            )
        {
            let suspended = session.state == State::Suspended;
            let playing = if suspended {
                Playing::Suspended
            } else {
                Playing::Running
            };
            if let Some(app) = &session.app {
                let (cover_path, cover_version) =
                    cover_for_app(source, &app.install_id, app.app_id);
                let other_device = match session.owner {
                    Owner::OtherDevice => session
                        .playing_on
                        .as_ref()
                        .map(|p| p.device.clone())
                        .or_else(|| Some(String::new())),
                    _ => None,
                };
                out.push(Continue {
                    host: source.id,
                    host_uid: source.unique_id.to_owned(),
                    host_name: source.name.to_owned(),
                    app_id: app.app_id,
                    install_id: app.install_id.clone(),
                    title: app.title.clone(),
                    playing,
                    suspended,
                    other_device,
                    cover_path,
                    cover_version,
                });
                continue;
            }
            if let Some(playing_on) = &session.playing_on {
                let app = &playing_on.app;
                let (cover_path, cover_version) =
                    cover_for_app(source, &app.install_id, app.app_id);
                out.push(Continue {
                    host: source.id,
                    host_uid: source.unique_id.to_owned(),
                    host_name: source.name.to_owned(),
                    app_id: app.app_id,
                    install_id: app.install_id.clone(),
                    title: app.title.clone(),
                    playing,
                    suspended,
                    other_device: Some(playing_on.device.clone()),
                    cover_path,
                    cover_version,
                });
                continue;
            }
        }
        if let Some(lib) = source.library {
            for game in &lib.games {
                if game.running {
                    out.push(Continue {
                        host: source.id,
                        host_uid: source.unique_id.to_owned(),
                        host_name: source.name.to_owned(),
                        app_id: game.app_id,
                        install_id: game.install_id.clone(),
                        title: game.title.clone(),
                        playing: Playing::Running,
                        suspended: false,
                        other_device: None,
                        cover_path: game.artwork.cover.clone(),
                        cover_version: game.artwork.version.clone(),
                    });
                }
            }
        }
    }
    out.sort_by_key(|c| c.playing != Playing::Running);
    out
}

fn cover_for_app(source: &Source<'_>, install_id: &str, app_id: u32) -> (Option<String>, String) {
    source
        .library
        .and_then(|l| {
            l.games.iter().find(|g| {
                (!install_id.is_empty() && g.install_id.eq_ignore_ascii_case(install_id))
                    || (app_id != 0 && g.app_id == app_id)
            })
        })
        .map_or((None, String::new()), |g| {
            (g.artwork.cover.clone(), g.artwork.version.clone())
        })
}

/// A recently played game item resolved against current sources.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recently {
    pub host: u64,
    pub host_uid: String,
    pub host_name: String,
    pub online: bool,
    pub app_id: u32,
    pub install_id: String,
    pub title: String,
    pub at: u64,
}

/// Resolves `recents` against live `sources`, skipping games already in `playing` or `hidden`.
pub fn recently_shown(
    sources: &[Source<'_>],
    recents: &[Recent],
    playing: &[Continue],
    hidden: &[Favourite],
    limit: usize,
) -> Vec<Recently> {
    let mut out: Vec<Recently> = Vec::new();
    for recent in recents {
        let Some(source) = sources.iter().find(|s| {
            !s.resume_only && s.paired && !s.unique_id.is_empty() && s.unique_id == recent.host
        }) else {
            continue;
        };
        let Some(g) = source.library.and_then(|l| {
            l.games
                .iter()
                .find(|g| recent.matches_install(&g.install_id, g.app_id))
        }) else {
            continue;
        };
        if !g.installed.unwrap_or(true) {
            continue;
        }
        let (app_id, install_id, title) = (g.app_id, g.install_id.clone(), g.title.clone());
        if is_hidden(source, &install_id, app_id, hidden) {
            continue;
        }
        let already_playing = playing.iter().any(|p| {
            p.host == source.id
                && ((!install_id.is_empty() && p.install_id.eq_ignore_ascii_case(&install_id))
                    || (app_id != 0 && p.app_id == app_id))
        });
        if already_playing
            || out.iter().any(|r| {
                r.host == source.id
                    && ((!install_id.is_empty() && r.install_id.eq_ignore_ascii_case(&install_id))
                        || (app_id != 0 && r.app_id == app_id))
            })
        {
            continue;
        }
        out.push(Recently {
            host: source.id,
            host_uid: source.unique_id.to_owned(),
            host_name: source.name.to_owned(),
            online: source.online,
            app_id,
            install_id,
            title,
            at: recent.at,
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// A starred game resolved against `sources`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Starred {
    pub host: u64,
    pub host_name: String,
    pub online: bool,
    pub app_id: u32,
    pub title: String,
    pub favourite: Favourite,
}

/// Key to bookmark `(source, game)` in favourites.
pub fn favourite_of(source: &Source<'_>, game: &Game) -> Option<Favourite> {
    if source.unique_id.is_empty() {
        return None;
    }
    Some(Favourite {
        host: source.unique_id.to_owned(),
        install_id: game.install_id.clone(),
        app_id: game.app_id,
        title: game.title.clone(),
    })
}

/// Key to bookmark `(host, app_id)` from `sources`.
pub fn favourite_for(sources: &[Source<'_>], host: u64, app_id: u32) -> Option<Favourite> {
    let source = sources.iter().find(|s| s.id == host)?;
    let game = source.library?.games.iter().find(|g| g.app_id == app_id)?;
    favourite_of(source, game)
}

/// Whether `(source, game)` is in `favourites`.
pub fn is_starred(source: &Source<'_>, game: &Game, favourites: &[Favourite]) -> bool {
    !source.unique_id.is_empty()
        && favourites.iter().any(|f| {
            f.host == source.unique_id
                && same_install(&f.install_id, &game.install_id, f.app_id == game.app_id)
        })
}

/// Resolves stored `favourites` against `sources`, updating app_id/title from live libraries.
pub fn favourite_games(sources: &[Source<'_>], favourites: &[Favourite]) -> Vec<Starred> {
    let games = saved_games(favourites, sources, MatchBy::Starred);
    let mut out = Vec::with_capacity(favourites.len());
    // Compare each saved key with the resolved keys already shown, as in
    // Favourite::same_game. Two different install IDs can share an app number.
    let mut seen_ids = HashSet::new();
    let mut seen_apps = HashMap::new();
    for (fav, game) in favourites.iter().zip(games) {
        let host = fav.host.as_str();
        let Some(source) = sources
            .iter()
            .find(|s| !s.resume_only && MatchBy::Starred.accepts(s) && s.unique_id == host)
        else {
            continue;
        };
        if seen_apps
            .get(&(host, fav.app_id))
            .is_some_and(|&bare| bare || fav.install_id.is_empty())
            || (!fav.install_id.is_empty()
                && seen_ids.contains(&(host, install_key(&fav.install_id))))
        {
            continue;
        }
        let (app_id, title, install_id) = match game {
            Some(g) if g.installed != Some(false) => (g.app_id, &g.title, &g.install_id),
            None if source.library.is_none() => (fav.app_id, &fav.title, &fav.install_id),
            _ => continue,
        };
        *seen_apps.entry((host, app_id)).or_default() |= install_id.is_empty();
        if !install_id.is_empty() {
            seen_ids.insert((host, install_key(install_id)));
        }
        let resolved = Favourite {
            host: fav.host.clone(),
            install_id: install_id.clone(),
            app_id,
            title: title.clone(),
        };
        out.push(Starred {
            host: source.id,
            host_name: source.name.to_owned(),
            online: source.online,
            app_id,
            title: title.clone(),
            favourite: resolved,
        });
    }
    out
}

/// Starred row on Home. Match hidden games against the first live app with that
/// number, just like `not_hidden`, even when multiple installs share a number.
pub fn favourites_shown(
    sources: &[Source<'_>],
    favourites: &[Favourite],
    hidden: &[Favourite],
) -> Vec<Starred> {
    let mut shown = favourite_games(sources, favourites);
    if hidden.is_empty() {
        return shown;
    }
    // Building both library indexes costs more than a few dozen direct app lookups.
    if shown.len() <= 64 {
        shown.retain(|s| not_hidden(sources, s.host, s.app_id, hidden));
        return shown;
    }
    let mut lookups = HashMap::new();
    shown.retain(|star| {
        let Some(source) = sources.iter().find(|s| s.id == star.host) else {
            return true;
        };
        let (keys, first_ids) = lookups.entry(star.host).or_insert_with(|| {
            let keys = HiddenGames::new(source, hidden);
            let mut first_ids = HashMap::new();
            if let Some(lib) = source.library
                && hidden.iter().any(|h| h.host == source.unique_id)
            {
                first_ids.reserve(lib.games.len());
                for game in &lib.games {
                    first_ids
                        .entry(game.app_id)
                        .or_insert(game.install_id.as_str());
                }
            }
            (keys, first_ids)
        });
        !keys.contains(
            first_ids.get(&star.app_id).copied().unwrap_or(""),
            star.app_id,
        )
    });
    shown
}

/// Looks up the merged entry key owning `(host, app_id)`.
pub fn entry_key_of(entries: &[Entry], host: u64, app_id: u32) -> Option<&String> {
    entries
        .iter()
        .find(|e| {
            e.copies
                .iter()
                .any(|c| c.host == host && c.app_id == app_id)
        })
        .map(|e| &e.key)
}

/// Best known unix timestamp (seconds) when `entry` was last played across stores and local recents.
pub fn last_played(entry: &Entry, sources: &[Source<'_>], recents: &[Recent]) -> Option<u64> {
    let mut latest = entry.last_played();
    for recent in recents {
        if latest.is_some_and(|at| at >= recent.at) {
            continue;
        }
        if entry.copies.iter().any(|copy| {
            recent.matches_install(&copy.install_id, copy.app_id)
                && (copy.host_uid == recent.host
                    || sources
                        .iter()
                        .find(|s| s.id == copy.host)
                        .is_some_and(|s| s.unique_id == recent.host))
        }) {
            latest = Some(recent.at);
        }
    }
    latest
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameState {
    Idle,
    Running,
    Suspended,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndAction {
    None,
    CloseGame,
    Quit,
}

/// Derived state for launching/resuming/stopping `(source, app_id)` on a game detail screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Detail {
    pub state: GameState,
    pub can_start: bool,
    pub installed: bool,
    pub end: EndAction,
    pub other_running: Option<String>,
    pub held_by_other: bool,
}

impl Detail {
    pub fn resumes(&self) -> bool {
        !self.held_by_other && matches!(self.state, GameState::Running | GameState::Suspended)
    }
}

/// Computes detail action state for `(source, app_id)`.
pub fn detail(source: &Source<'_>, app_id: u32, native: bool) -> Detail {
    let game = source
        .library
        .and_then(|l| l.games.iter().find(|g| g.app_id == app_id));
    let installed = game.and_then(|g| g.installed).unwrap_or(true);
    if !source.paired || !source.online {
        return Detail {
            state: GameState::Idle,
            can_start: false,
            installed,
            end: EndAction::None,
            other_running: None,
            held_by_other: false,
        };
    }
    let session = source.session;
    let active_session = session.is_some_and(|s| {
        matches!(
            s.state,
            State::Preparing | State::Launching | State::Streaming | State::Suspended
        )
    });
    let session_matches_game = session.and_then(|s| s.app.as_ref()).is_some_and(|a| {
        a.app_id == app_id
            || game.is_some_and(|g| {
                !g.install_id.is_empty()
                    && !a.install_id.is_empty()
                    && a.install_id.eq_ignore_ascii_case(&g.install_id)
            })
    });
    let game_running = game.is_some_and(|g| g.running);
    let close_game_allowed = session.is_none_or(|s| {
        s.actions
            .iter()
            .find(|a| a.id == ActionId::CloseGame)
            .is_some_and(|a| a.allowed)
    });
    let end_for_owner = if native && source.host_control && close_game_allowed {
        EndAction::CloseGame
    } else {
        EndAction::Quit
    };

    let (state, end, other_running, held_by_other) = if active_session && session_matches_game {
        let s = session.expect("active_session");
        match s.owner {
            Owner::OtherDevice => (
                GameState::Running,
                if native && source.host_control && close_game_allowed {
                    EndAction::CloseGame
                } else {
                    EndAction::None
                },
                None,
                true,
            ),
            _ if s.state == State::Suspended => (GameState::Suspended, end_for_owner, None, false),
            _ => (GameState::Running, end_for_owner, None, false),
        }
    } else if active_session {
        let other_title = session
            .and_then(|s| s.app.as_ref().map(|a| a.title.clone()))
            .or_else(|| session.and_then(|s| s.playing_on.as_ref().map(|p| p.app.title.clone())));
        (GameState::Idle, EndAction::None, other_title, false)
    } else if game_running {
        (GameState::Running, end_for_owner, None, false)
    } else {
        let other_flag = source
            .library
            .and_then(|l| l.games.iter().find(|g| g.running && g.app_id != app_id))
            .map(|g| g.title.clone());
        (GameState::Idle, EndAction::None, other_flag, false)
    };

    let resumes = !held_by_other && matches!(state, GameState::Running | GameState::Suspended);
    let can_start = !held_by_other && (installed || resumes);
    Detail {
        state,
        can_start,
        installed,
        end,
        other_running,
        held_by_other,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostLine {
    Games(usize),
    SavedGames(usize),
    Offline,
    NoLibrary,
}

pub fn host_line(source: &Source<'_>) -> HostLine {
    match (source.online, source.library) {
        (true, Some(lib)) => HostLine::Games(lib.games.len()),
        (false, Some(lib)) => HostLine::SavedGames(lib.games.len()),
        (false, None) => HostLine::Offline,
        (true, None) => HostLine::NoLibrary,
    }
}

/// Whether `session` is currently active (`Preparing`, `Launching`, `Streaming`, or `Suspended`).
pub fn live(session: &Session) -> bool {
    crate::http::session_is_active(session)
}

/// Whether `source` has a live native library loaded (used by UI refresh gating).
pub fn has_live_library(source: &Source<'_>) -> bool {
    source.paired && !source.classic && source.library.is_some()
}

/// Whether `source` represents an active running session.
pub fn active(source: &Source<'_>) -> bool {
    source.online
        && source.session.is_some_and(|s| {
            matches!(
                s.state,
                State::Preparing | State::Launching | State::Streaming | State::Suspended
            )
        })
}

/// Formats a compact stream summary (`1920 × 1080, 60 FPS, 20 Mbps`). A line never breaks between a number
/// and its unit: the spaces there are the kind that holds them together.
pub fn stream_summary(width: u32, height: u32, fps: u32, bitrate_kbps: u32) -> String {
    let mbps = bitrate_kbps as f32 / 1000.0;
    let decimals = usize::from((mbps - mbps.round()).abs() >= 0.05);
    format!("{width}\u{a0}\u{d7}\u{a0}{height}, {fps}\u{a0}FPS, {mbps:.decimals$}\u{a0}Mbps")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Running {
    Same,
    Changed,
    Gone,
}

/// Compares what a user thought was running (`named`) against what is running `now`.
pub fn recheck_running(named: Option<i32>, now: Option<i32>) -> Running {
    match (named, now) {
        (Some(a), Some(b)) if a == b => Running::Same,
        (Some(_), Some(_)) => Running::Changed,
        (None, Some(_)) => Running::Same,
        _ => Running::Gone,
    }
}

/// [`recheck_running`] for a confirmed Quit game. A prompt opened for a game only the library
/// marks running names nothing (`named` None, serverinfo shows it to its owner alone), and the
/// PC still runs it while the library says so: the quit goes ahead rather than doing nothing.
pub fn recheck_quit(named: Option<i32>, now: Option<i32>, library_running: bool) -> Running {
    match recheck_running(named, now) {
        Running::Gone if named.is_none() && library_running => Running::Same,
        running => running,
    }
}

/// Whether `app_id` runs on the PC for another device only: the library marks the PC's current
/// game running whoever owns it, while serverinfo names it only to its owner. With serverinfo read
/// (`serverinfo_running` Some) and nothing in it for this device, and no session of the game here,
/// there is nothing of this device's to resume: a `/resume` is refused as no longer running.
pub fn runs_for_another_device(
    source: &Source<'_>,
    app_id: u32,
    serverinfo_running: Option<Option<i32>>,
) -> bool {
    let Some(None) = serverinfo_running else {
        return false;
    };
    let library_running = source
        .library
        .and_then(|l| l.games.iter().find(|g| g.app_id == app_id))
        .is_some_and(|g| g.running);
    let session_active = source.session.is_some_and(|s| {
        matches!(
            s.state,
            State::Preparing | State::Launching | State::Streaming | State::Suspended
        )
    });
    source.online && source.paired && library_running && !session_active
}

/// Adjacent index when removing an item at `index` from a list of length `len`.
pub fn neighbour(len: usize, index: usize) -> Option<usize> {
    if len <= 1 || index >= len {
        None
    } else if index + 1 < len {
        Some(index + 1)
    } else {
        Some(index - 1)
    }
}

/// Matches a native/library `(install_id, app_id)` against a live classic app list `(id, uuid)`.
pub fn classic_app(apps: &[(i32, &str)], install_id: &str, app_id: u32) -> Option<i32> {
    if !install_id.is_empty()
        && let Some((id, _)) = apps
            .iter()
            .find(|(_, uuid)| !uuid.is_empty() && uuid.eq_ignore_ascii_case(install_id))
    {
        return Some(*id);
    }
    let id = i32::try_from(app_id).ok().filter(|&id| id > 0)?;
    apps.iter().find(|(cid, _)| *cid == id).map(|(cid, _)| *cid)
}

/// Matches against a saved classic app list: if `install_id` is non-empty and the entry in `apps`
/// has a non-empty UUID that doesn't match `install_id`, refuses the `app_id` fallback.
pub fn saved_classic_app(apps: &[(i32, &str)], install_id: &str, app_id: u32) -> Option<i32> {
    if !install_id.is_empty()
        && let Some((id, _)) = apps
            .iter()
            .find(|(_, uuid)| !uuid.is_empty() && uuid.eq_ignore_ascii_case(install_id))
    {
        return Some(*id);
    }
    let id = i32::try_from(app_id).ok().filter(|&id| id > 0)?;
    apps.iter()
        .find(|(cid, uuid)| *cid == id && (install_id.is_empty() || uuid.is_empty()))
        .map(|(cid, _)| *cid)
}
