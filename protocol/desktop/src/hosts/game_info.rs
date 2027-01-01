//! Artwork and facts from SteamGridDB and IGDB for the PCs' games ([`crate::game_info`]): the
//! worker that looks facts up for the library's filters and game pages, and what the pages read.

use nightjar_policy::game_info::cache::{Facts, Outcome, Record, shown};
use nightjar_policy::game_info::job::{Game, Keys};

use super::*;

/// A cover the PC left out, for the SteamGridDB worker: it lands as the cover of `app` at
/// `version`, sized for `scale`. Without a version the app shows another picture, and what is found
/// stands beside that one ([`Event::AutomaticArt`]); this alone is answered when nothing is found.
pub struct CoverJob {
    pub id: u64,
    pub app: i32,
    pub version: Option<String>,
    pub game: Game,
    pub scale: f32,
}

/// What a cover worker needs to fill a gap the PC left with SteamGridDB's cover.
pub(super) struct CoverFallback {
    info: crate::game_info::Shared,
    offline: bool,
    worker: Sender<CoverJob>,
    events: Sender<Event>,
    waker: Waker,
    game: Game,
}

impl CoverFallback {
    /// SteamGridDB's cover from disk, as the cover of `app` at `version`. None when it was never found, or
    /// its file is gone.
    pub(super) fn kept(&self, id: u64, app: i32, version: &str, scale: f32) -> Option<Event> {
        let kept = self.info.kept_cover(&self.game)?;
        let (image, prepared, sized) = super::covers::cover_from(Some(kept), scale);
        image.is_some().then(|| Event::Art {
            id,
            app,
            version: version.to_owned(),
            image,
            prepared,
            sized,
        })
    }

    /// Fills the gap for `app` at `version`: SteamGridDB's cover from disk when it is there, as the
    /// cover itself; else the PC's answer (`pc`, no cover) now and the cover from the SteamGridDB
    /// worker after it, in that order, so the PC's empty answer never lands over it.
    pub(super) fn fill(
        self,
        id: u64,
        app: i32,
        version: String,
        scale: f32,
        pc: Option<Vec<u8>>,
    ) -> Option<Event> {
        if let Some(kept) = self.kept(id, app, &version, scale) {
            return Some(kept);
        }
        if self.offline {
            return Some(Event::ArtAway { id, app, version });
        }
        let (image, prepared, sized) = super::covers::cover_from(pc, scale);
        if self
            .events
            .send(Event::Art {
                id,
                app,
                version: version.clone(),
                image,
                prepared,
                sized,
            })
            .is_ok()
        {
            (self.waker)();
        }
        let _ = self.worker.send(CoverJob {
            id,
            app,
            version: Some(version),
            game: self.game,
            scale,
        });
        None
    }

    /// SteamGridDB's cover for `app`, which shows another picture: from disk, else from the
    /// SteamGridDB worker.
    pub(super) fn preview(self, id: u64, app: i32, scale: f32) -> Option<Event> {
        let kept = self.info.kept_cover(&self.game);
        let (image, ..) = super::covers::cover_from(kept, scale);
        if image.is_none() && !self.offline {
            let _ = self.worker.send(CoverJob {
                id,
                app,
                version: None,
                game: self.game,
                scale,
            });
            return None;
        }
        Some(Event::AutomaticArt { id, app, image })
    }

    /// Asks the SteamGridDB worker for the cover again, sized for `scale`.
    pub(super) fn sharpen(self, id: u64, app: i32, version: String, scale: f32) {
        if !self.offline {
            let _ = self.worker.send(CoverJob {
                id,
                app,
                version: Some(version),
                game: self.game,
                scale,
            });
        }
    }
}

impl Hosts {
    /// Starts looking games up with `info`: a worker for facts and one for SteamGridDB covers,
    /// apart from the cover workers, which never wait on the services.
    pub fn set_game_info(&mut self, info: crate::game_info::Shared) {
        let (covers, jobs) = channel::<CoverJob>();
        let events = self.sender.clone();
        let waker = self.waker.clone();
        let worker = info.clone();
        let started = std::thread::Builder::new()
            .name("nightjar-game-art".into())
            .spawn(move || {
                for CoverJob {
                    id,
                    app,
                    version,
                    game,
                    scale,
                } in jobs
                {
                    let (image, prepared, sized) = match worker.cover(&game) {
                        Some(found) => {
                            super::covers::prepare_cover(super::covers::color_image(found), scale)
                        }
                        None => (None, None, None),
                    };
                    let event = match version {
                        None => Event::AutomaticArt { id, app, image },
                        Some(_) if image.is_none() => continue,
                        Some(version) => Event::Art {
                            id,
                            app,
                            version,
                            image,
                            prepared,
                            sized,
                        },
                    };
                    if events.send(event).is_err() {
                        return;
                    }
                    waker();
                }
            });
        if started.is_ok() {
            self.cover_worker = Some(covers);
        }
        let (sender, games) = channel::<Game>();
        let events = self.sender.clone();
        let waker = self.waker.clone();
        let worker = info.clone();
        let started = std::thread::Builder::new()
            .name("nightjar-game-info".into())
            .spawn(move || {
                for game in games {
                    // What Steam gave shows at once; IGDB may take a while or not answer.
                    let steam = game.steam.and_then(|id| u32::try_from(id).ok());
                    if steam.is_some_and(|id| worker.store_facts(id, false).is_some()) {
                        let key = nightjar_policy::game_info::names::key(&game.name, game.steam);
                        let early = Record {
                            facts: worker.kept(&key).and_then(|r| r.facts),
                            key,
                            ..Default::default()
                        };
                        if events.send(Event::GameInfo(Box::new(early))).is_err() {
                            return;
                        }
                        waker();
                    }
                    let Some(record) = worker.record(&game, false) else {
                        continue;
                    };
                    if events.send(Event::GameInfo(Box::new(record))).is_err() {
                        return;
                    }
                    waker();
                }
            });
        if started.is_ok() {
            self.facts_worker = Some(sender);
        }
        self.store_lookup = StoreLookup::Ready;
        self.igdb_lookup = IgdbLookup::Ready;
        self.game_info = Some(info);
    }

    /// The keys in use, empty without any.
    pub fn game_info_keys(&self) -> Keys {
        self.game_info
            .as_ref()
            .map(|i| i.keys())
            .unwrap_or_default()
    }

    /// Takes new keys: covers that found none are asked for again, and so are facts.
    pub fn set_game_info_keys(&mut self, keys: Keys) {
        let Some(info) = &self.game_info else { return };
        if info.keys() == keys {
            return;
        }
        info.set_keys(keys);
        Arc::make_mut(&mut self.facts_asked).clear();
        Arc::make_mut(&mut self.igdb_missing).clear();
        self.igdb_lookup = IgdbLookup::Ready;
        if !info.keys().info() {
            // Without IGDB only what Steam gave stays, without what IGDB filled in.
            Arc::make_mut(&mut self.facts).retain(|_, f| {
                let steam = f.steam_id.and_then(|id| info.store_facts(id, false));
                steam.map(|steam| *f = steam).is_some()
            });
        }
        for host in &mut self.list {
            Arc::make_mut(&mut host.art).retain(|_, art| !matches!(art, Art::Missing));
            Arc::make_mut(&mut host.hero_art).retain(|_, art| !matches!(art, Art::Missing));
            Arc::make_mut(&mut host.hero_art_retry).clear();
            host.card_art.look_again();
        }
        self.automatic = None;
    }

    /// Whether facts can be looked up: IGDB has its keys.
    pub fn facts_offered(&self) -> bool {
        self.game_info.as_ref().is_some_and(|i| i.keys().info())
    }

    /// Whether SteamGridDB artwork (covers & cached hero banners) is enabled.
    pub fn art_offered(&self) -> bool {
        self.game_info.as_ref().is_some_and(|i| i.keys().art())
    }

    /// Asks for the facts of `games` that were not asked for yet: from disk when kept, else from
    /// IGDB, one at a time on the worker.
    pub fn want_facts(&mut self, games: Vec<Game>) {
        if !self.facts_offered() {
            return;
        }
        let Some(worker) = &self.facts_worker else {
            return;
        };
        for game in games {
            let key = nightjar_policy::game_info::names::key(&game.name, game.steam);
            if Arc::make_mut(&mut self.facts_asked).insert(key.clone())
                && worker.send(game).is_err()
            {
                Arc::make_mut(&mut self.facts_asked).remove(&key);
                return;
            }
        }
    }

    /// Opening a page checks only the local cache. One explicit press queues at most one GET.
    pub(crate) fn store_lookup(&mut self, id: u32, fetch: bool) {
        if id == 0 || matches!(self.store_lookup, StoreLookup::Pending(_)) {
            return;
        }
        // A store request should not wait behind IGDB retries for the entire library.
        // Pending limits these short-lived workers to one at a time.
        let Some(info) = self.game_info.clone() else {
            return;
        };
        self.store_lookup = if self.spawn("nightjar-game-store", move || {
            Some(Event::StoreFacts {
                id,
                fetch,
                facts: info.store_facts(id, fetch).map(Box::new),
            })
        }) {
            StoreLookup::Pending(id)
        } else {
            StoreLookup::Unavailable
        };
    }

    pub(super) fn store_facts_landed(&mut self, id: u32, fetch: bool, facts: Option<Box<Facts>>) {
        if self.store_lookup != StoreLookup::Pending(id) {
            return;
        }
        self.store_lookup = StoreLookup::Ready;
        let key = nightjar_policy::game_info::names::key("", Some(id.into()));
        Arc::make_mut(&mut self.facts_asked).insert(key.clone());
        if let Some(facts) = facts.filter(|f| f.steam_id == Some(id)) {
            let igdb = self.kept_igdb(&key);
            if let Some(facts) = shown(Some(*facts), igdb) {
                Arc::make_mut(&mut self.facts).insert(key, facts);
            }
        } else if fetch {
            self.store_lookup = StoreLookup::Failed(id);
        }
    }

    /// What is kept from IGDB for the game of `key`, while IGDB is set up.
    fn kept_igdb(&self, key: &str) -> Option<Facts> {
        let info = self.game_info.as_ref().filter(|i| i.keys().info())?;
        info.kept(key)?.facts
    }

    /// What Steam gave for the game of `key`, with the player's last choice between the two.
    fn kept_steam(&self, key: &str) -> Option<Facts> {
        let id = nightjar_policy::game_info::names::steam_id(Some(key))?;
        self.game_info
            .as_ref()?
            .store_facts(u32::try_from(id).ok()?, false)
    }

    /// One press asks IGDB about `game` and puts what it knows first.
    pub(crate) fn igdb_lookup(&mut self, game: Game) {
        if !self.facts_offered() || matches!(self.igdb_lookup, IgdbLookup::Pending(_)) {
            return;
        }
        let Some(info) = self.game_info.clone() else {
            return;
        };
        let key = nightjar_policy::game_info::names::key(&game.name, game.steam);
        let asked = key.clone();
        if self.spawn("nightjar-game-igdb", move || {
            Some(Event::IgdbFacts {
                key: asked,
                result: info.choose_igdb(&game),
            })
        }) {
            self.igdb_lookup = IgdbLookup::Pending(key);
        }
    }

    pub(super) fn igdb_facts_landed(&mut self, key: String, result: Result<(), bool>) {
        // Other keys since: this answer is not theirs.
        if self.igdb_lookup != IgdbLookup::Pending(key.clone()) {
            return;
        }
        if let Err(refused) = result {
            self.igdb_lookup = IgdbLookup::Failed { key, refused };
            return;
        }
        self.igdb_lookup = IgdbLookup::Ready;
        if let Some(facts) = shown(self.kept_steam(&key), self.kept_igdb(&key)) {
            Arc::make_mut(&mut self.igdb_missing).remove(&key);
            Arc::make_mut(&mut self.facts_asked).insert(key.clone());
            Arc::make_mut(&mut self.facts).insert(key, facts);
        }
    }

    /// Takes in a record a worker finished.
    pub(super) fn game_info_landed(&mut self, record: Record) {
        let retry = record.info == Outcome::Failed;
        let key = record.key;
        // A late background answer must not undo an opt-out.
        if !self.facts_offered() {
            return;
        }
        let igdb = record.facts.filter(|f| !f.is_empty());
        let mut first = false;
        if igdb.is_some() {
            Arc::make_mut(&mut self.igdb_missing).remove(&key);
        } else if record.info != Outcome::Skipped {
            first = Arc::make_mut(&mut self.igdb_missing).insert(key.clone());
        }
        // Nor the player's choice of Steam: which comes first is read now, not when it was asked.
        match shown(self.kept_steam(&key), igdb) {
            Some(facts) => {
                Arc::make_mut(&mut self.facts).insert(key, facts);
            }
            None => {
                Arc::make_mut(&mut self.facts).remove(&key);
                // Asked once more, and then on a press: the kept failure answers at once, and
                // each answer draws the page that asks. Changing the account clears the history.
                // A Steam game has the store's button instead.
                if retry
                    && first
                    && nightjar_policy::game_info::names::steam_id(Some(&key)).is_none()
                {
                    Arc::make_mut(&mut self.facts_asked).remove(&key);
                }
            }
        }
    }

    /// What a cover worker needs to fill a gap with SteamGridDB's cover for `app` on `host`:
    /// None without its key, or for an app the PC's list does not name.
    pub(super) fn cover_fallback(&self, host: &Host, app: i32) -> Option<CoverFallback> {
        let info = self.game_info.clone().filter(|i| i.keys().art())?;
        let worker = self.cover_worker.clone()?;
        let game = host
            .library()?
            .games
            .iter()
            .find(|g| g.app_id as i32 == app)?;
        let store = game
            .store
            .as_ref()
            .map(|s| (s.source.as_str(), s.id.as_str()));
        Some(CoverFallback {
            info,
            offline: host.reach != Reach::Online,
            worker,
            events: self.sender.clone(),
            waker: self.waker.clone(),
            game: crate::game_info::game_of(&game.title, game.game_id.as_deref(), store),
        })
    }
}
