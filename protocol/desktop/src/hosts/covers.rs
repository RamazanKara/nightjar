//! Box art: the workers that load covers, the size each is kept at, and dropping the ones out of sight.

use super::*;
use nightjar_core::console::pictures::ChosenPictures;
use nightjar_core::http::is_placeholder_box_art;
use nightjar_desktop_ui::cover_queue::CoverQueue;

/// The largest a cover is drawn, in points: the game page's. Every card, Home's hero and a PC's
/// screen are smaller.
pub const COVER_POINTS: [f32; 2] = [420.0, 630.0];

/// The pixels of a cover kept for each pixel of the largest place it is drawn in. Kept at
/// exactly that place's size, a cover shows soft wherever it is drawn a little smaller, as the
/// game page does in a narrow window: the renderer then reads between its pixels. With half as
/// many again it shows as sharp there as a store's 600 by 900 cover always has, which stays as
/// it is on a plain screen.
const COVER_DETAIL: f32 = 1.5;

/// A cover is made smaller only when that takes it under this share of its side: one already
/// near what is kept would lose a little sharpness for a little memory.
const COVER_SHRINK_BELOW: f32 = 0.9;

/// How much the cover textures may hold, in bytes of pixels. Past it the ones longest off screen
/// are given up and load again from their files when they come back; the ones on screen stay
/// whatever they add up to. A few hundred covers fit, so a long list scrolls back and forth
/// without reloading, and a library of thousands no longer keeps every cover it ever showed.
const COVER_BUDGET: usize = 256 << 20;

/// Maximum number of wide hero key-art textures kept live in GPU VRAM across all hosts.
/// At 1920x1080 RGBA8 (~8 MB each), 8 textures caps hero VRAM well under 64 MB while keeping
/// rapid back-and-forth game detail browsing instant; evicted entries reload from disk cache.
pub(super) const HERO_ART_CAP: usize = 8;
/// How much they may hold together, in bytes of pixels: five of a 4K window's.
const HERO_ART_BUDGET: usize = 96 << 20;
/// The least and the most pixels a wide picture is kept wide, whatever the window: a full HD screen's and a 4K one's.
pub(super) const HERO_WIDTHS: (usize, usize) = (1920, 3840);

/// Keep a little detail for focus magnification, up to 720 pixels on a dense screen.
pub(super) const CARD_MOST: usize = 720;
const CARD_DETAIL: f32 = 1.12;

/// What wide art is asked for: a stage's picture, or the small copy in a card, at most so many pixels wide.
#[derive(Clone, Copy)]
enum Wide {
    Stage(usize),
    Card(usize),
}

#[cfg(test)]
pub use nightjar_desktop_ui::hosts_model::cover_used;
use nightjar_desktop_ui::hosts_model::stamp_covers;

/// SDL reports physical RAM in MiB. An unknown size is no reason to evict the cache.
pub(crate) fn trim_stream_art(ram_mib: i32) -> bool {
    (1..=4096).contains(&ram_mib)
}

impl Hosts {
    /// As [`Self::spawn`], for a cover: on one of the few threads covers load on.
    pub(super) fn load_art(&self, work: impl FnOnce() -> Option<Event> + Send + 'static) {
        if cfg!(feature = "demo-library") {
            return;
        }
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        self.art_pool.run(self.art_frame, move || {
            if let Some(event) = work() {
                let _ = sender.send(event);
                waker();
            }
        });
    }

    /// Fetches box art once per app, from the disk cache when present. `version` is the cover's
    /// version ([`Host::cover_version`], empty when the PC gives none); a new one fetches again,
    /// and none keeps the cover that is known. At most [`ART_WORKERS`] covers load at once.
    pub fn request_art(&mut self, id: u64, app: i32, version: &str, store: &Store) {
        if is_chosen(version) {
            return self.request_chosen_art(id, app, version, store);
        }
        let Some(identity) = self.identity.clone() else {
            return;
        };
        // SteamGridDB fills a gap the PC leaves: no cover, or its grey placeholder.
        let fallback = self.get(id).and_then(|host| self.cover_fallback(host, app));
        let Some(host) = self.get_mut(id) else {
            return;
        };
        let Some(version) = host.begin_art(app, version) else {
            return;
        };
        let games = host.library().map_or(&[][..], |library| &library.games);
        let mut lists_cover = games.iter().filter(|g| g.artwork.cover.is_some());
        let lists_cover = lists_cover.any(|g| g.app_id as i32 == app);
        // A saved library or an evicted texture can ask while the PC is away. Read only from disk.
        let record = (host.reach == Reach::Online).then(|| host.connect_record());
        let cache = store.art_path(&host.record.unique_id, app, &version);
        let job = host.library_jobs.clone();
        let files = self.art_files.clone();
        let scale = self.art_scale;
        self.load_art(move || {
            let _job = job;
            let (bytes, decoded) = match pc_cover(&identity, record.as_ref(), &cache, &files, app) {
                PcCover::Here(bytes, image) => (bytes, image),
                // It may have a cover of its own that is not here. Where it lists none, the one found earlier
                // stands in at once.
                PcCover::Away => {
                    let fallback = fallback.filter(|_| !lists_cover);
                    let kept = fallback.and_then(|f| f.kept(id, app, &version, scale));
                    return Some(kept.unwrap_or(Event::ArtAway { id, app, version }));
                }
                PcCover::Failed => return Some(Event::ArtFailed { id, app, version }),
            };
            // The PC's own cover wins; SteamGridDB's only stands in for none (a 404 or the
            // placeholder, never a failed load), fetched on its own worker and landing as a later
            // cover of the same version.
            if let Some(fallback) = fallback.filter(|_| decoded.is_none()) {
                return fallback.fill(id, app, version, scale, bytes);
            }
            let (image, prepared, sized) = match decoded {
                Some(image) => prepare_cover(image, scale),
                None => (None, None, None),
            };
            Some(Event::Art {
                id,
                app,
                version,
                image,
                prepared,
                sized,
            })
        });
    }

    /// Fetches wide hero key art once per app when the library advertises `artwork.hero` or
    /// SteamGridDB art is configured. Prefers local host hero cache/endpoint first, falling back
    /// to SteamGridDB hero art (cached or fetched) when the host has none or cannot be asked.
    pub fn request_hero_art(&mut self, id: u64, app: i32, version: &str, store: &Store) {
        self.request_wide(id, app, version, store, Wide::Stage(self.hero_width));
    }

    /// As [`Self::request_hero_art`], for the small copy in a wide card.
    pub fn request_card_art(&mut self, id: u64, app: i32, version: &str, store: &Store) {
        self.request_wide(id, app, version, store, Wide::Card(self.card_width));
    }

    fn request_wide(&mut self, id: u64, app: i32, version: &str, store: &Store, wide: Wide) {
        let Some(identity) = self.identity.clone() else {
            return;
        };
        let card = matches!(wide, Wide::Card(_));
        let (has_host_hero, library_known, sgd_hero) = match self.get(id) {
            Some(host) => {
                // Both sizes use the same file. Leave the second request pending in the UI
                // until the first worker wakes it with the file ready to read.
                let busy = if card {
                    matches!(host.hero_art.get(&app), Some(Art::Loading))
                        && host
                            .hero_art_versions
                            .get(&app)
                            .is_some_and(|v| v == version)
                } else {
                    matches!(host.card_art.art.get(&app), Some(Art::Loading))
                        && host.card_art.awaits(app, version)
                };
                if busy {
                    return;
                }
                let library = host.library();
                let game = library.and_then(|l| l.games.iter().find(|g| g.app_id as i32 == app));
                let has_host_hero = game.is_some_and(|g| g.artwork.hero.is_some());
                let sgd = self
                    .game_info
                    .clone()
                    .filter(|i| i.keys().art())
                    .and_then(|info| {
                        let game = game?;
                        let store_ref = game
                            .store
                            .as_ref()
                            .map(|s| (s.source.as_str(), s.id.as_str()));
                        let lookup = crate::game_info::game_of(
                            &game.title,
                            game.game_id.as_deref(),
                            store_ref,
                        );
                        Some((info, lookup))
                    });
                (has_host_hero, library.is_some(), sgd)
            }
            None => return,
        };
        if library_known && !has_host_hero && sgd_hero.is_none() {
            return;
        }
        let Some(host) = self.get_mut(id) else {
            return;
        };
        let begun = if card {
            let online = host.reach == Reach::Online;
            host.card_art.begin(app, version, online)
        } else {
            host.begin_hero_art(app, version)
        };
        let Some(version) = begun else {
            return;
        };
        let away = host.reach != Reach::Online;
        let record = host.connect_record();
        let cache = store.art_path(&record.unique_id, app, &hero_version(&version));
        let job = host.library_jobs.clone();
        let files = self.art_files.clone();
        self.load_art(move || {
            let _job = job;
            if let Ok(bytes) = std::fs::read(&cache) {
                if let Some(img) = decode_image(&bytes) {
                    return Some(wide_event(wide, id, app, version, false, Some(img)));
                }
                let _ = std::fs::remove_file(&cache);
            }
            // The PC's own comes first: one found on SteamGridDB earlier must not stand in for the
            // picture the PC has since. That one only fills in while the PC cannot be asked.
            let mut unasked = None;
            if has_host_hero && away {
                unasked = Some(false);
            } else if has_host_hero {
                match client_for(&identity, &record, &record.address)
                    .and_then(|c| c.hero_art(app).map_err(|e| e.to_string()))
                {
                    Ok(bytes) => {
                        let Some(img) = decode_image(&bytes) else {
                            return Some(Event::HeroArtFailed {
                                card,
                                id,
                                app,
                                version,
                            });
                        };
                        if keep_cover(&cache, &bytes) {
                            // Hero versions prune like box art versions do.
                            files
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .saved(&cache, app);
                        }
                        return Some(wide_event(wide, id, app, version, false, Some(img)));
                    }
                    Err(e) if e.starts_with("not found") => {}
                    Err(e) => {
                        eprintln!("nightjar: hero art for app {app}: {e}");
                        unasked = Some(true);
                    }
                }
            }
            if let Some((info, lookup)) = sgd_hero.as_ref()
                && let Some(bytes) = info.kept_hero(lookup)
                && let Some(img) = decode_image(&bytes)
            {
                return Some(wide_event(
                    wide,
                    id,
                    app,
                    version,
                    unasked.is_some(),
                    Some(img),
                ));
            }
            match unasked {
                Some(false) => {
                    return Some(Event::HeroArtAway {
                        card,
                        id,
                        app,
                        version,
                    });
                }
                Some(true) => {
                    return Some(Event::HeroArtFailed {
                        card,
                        id,
                        app,
                        version,
                    });
                }
                None => {}
            }
            if let Some((info, lookup)) = sgd_hero
                && let Some(img) = info.hero(&lookup)
            {
                return Some(wide_event(
                    wide,
                    id,
                    app,
                    version,
                    false,
                    Some(color_image(img)),
                ));
            }
            Some(wide_event(wide, id, app, version, false, None))
        });
    }

    /// What the frame just drawn means for the covers. Call it after each launcher frame.
    ///
    /// The window's pixels per point are what covers are sized for from here on, and when they
    /// grew (a larger text size, a window moved to a denser screen) the covers made smaller for
    /// fewer are loaded again, each showing as it is until the sharper one lands. Then, when
    /// the cover textures hold more than their budget, the ones longest off screen are given up.
    pub fn covers_shown(&mut self, ctx: &egui::Context, store: &Store) {
        self.art_frame += 1;
        let points = stamp_covers(ctx, &mut self.art_used, self.art_frame);
        let scale = ctx.pixels_per_point();
        let grew = scale > self.art_scale;
        self.art_scale = scale;
        if grew || self.art_landed {
            self.sharpen_covers(store);
        }
        let window = ctx.content_rect().size().max_elem() * scale;
        let width = (window.ceil() as usize).clamp(HERO_WIDTHS.0, HERO_WIDTHS.1);
        // A window dragged larger comes by here in every frame: a tenth more is worth another read.
        let grew =
            width * 10 >= self.hero_width * 11 || width == HERO_WIDTHS.1 && width > self.hero_width;
        if grew || width < self.hero_width {
            self.hero_width = width;
        }
        if grew {
            self.sharpen_wide(store, Wide::Stage(width));
        }
        if points > 0. {
            let card = (points * scale * CARD_DETAIL).ceil() as usize;
            let card = card.min(CARD_MOST);
            let grew =
                card * 10 >= self.card_width * 11 || card == CARD_MOST && card > self.card_width;
            if grew || card < self.card_width {
                self.card_width = card;
            }
            if grew {
                self.sharpen_wide(store, Wide::Card(card));
            }
        }
        if nightjar_desktop_ui::hosts_model::wide_goes(ctx) {
            self.trim_art(COVER_BUDGET, 0);
            self.art_landed = true;
        }
        if std::mem::take(&mut self.art_landed) {
            self.drop_covers(COVER_BUDGET);
            let mut live = std::collections::HashSet::new();
            for host in &self.list {
                for art in host.art.values() {
                    if let Art::Ready(texture) = art {
                        live.insert(texture.id());
                    }
                }
                for art in host.hero_art.values().chain(host.card_art.art.values()) {
                    if let Art::Ready(texture) = art {
                        live.insert(texture.id());
                    }
                }
            }
            // Replaced textures and removed PCs need neither a stamp nor an ambient copy.
            self.art_used.retain(|texture, _| live.contains(texture));
            crate::ambient::retain_covers(ctx, |id| live.contains(&id));
        }
    }

    /// Loads the wide art again that was made smaller for a smaller window. Each shows as it is until then.
    fn sharpen_wide(&mut self, store: &Store, wide: Wide) {
        let cut = match wide {
            Wide::Stage(_) => &mut self.hero_cut,
            Wide::Card(_) => &mut self.card_cut,
        };
        for (id, app) in std::mem::take(cut) {
            let Some(host) = self.get(id) else { continue };
            let version = match (wide, host.hero_art.get(&app)) {
                (Wide::Card(_), _) => host.card_art.version(app),
                (Wide::Stage(_), Some(Art::Ready(_))) => {
                    host.hero_art_versions.get(&app).map(String::as_str)
                }
                _ => None,
            };
            let Some(version) = version.map(str::to_owned) else {
                continue;
            };
            let cache = store.art_path(&host.record.unique_id, app, &hero_version(&version));
            self.load_art(move || {
                let image = decode_image(&std::fs::read(&cache).ok()?)?;
                Some(wide_event(wide, id, app, version, false, Some(image)))
            });
        }
    }

    /// Loads again, from their files, the covers that were made smaller for fewer pixels per
    /// point than the window has now.
    fn sharpen_covers(&mut self, store: &Store) {
        let scale = self.art_scale;
        let chosen = ChosenPictures::open(store.dir());
        let mut jobs = Vec::new();
        for host in &mut self.list {
            let updates: Vec<_> = host
                .art_sized
                .iter()
                .filter(|&(&app, &sized)| {
                    sized < scale && matches!(host.art.get(&app), Some(Art::Ready(_)))
                })
                .filter_map(|(&app, _)| {
                    let version = host.art_versions.get(&app)?.clone();
                    Some((app, version))
                })
                .collect();
            if updates.is_empty() {
                continue;
            }
            let art_sized = Arc::make_mut(&mut host.art_sized);
            for (app, version) in updates {
                // Taken as sized for the new scale from here, so it is asked for once.
                art_sized.insert(app, scale);
                let file = if is_chosen(&version) {
                    chosen.path(&version)
                } else {
                    store.art_path(&host.record.unique_id, app, &version)
                };
                jobs.push((host.id, app, version, file));
            }
        }
        for (id, app, version, cache) in jobs {
            // A cover SteamGridDB filled in has no file of the PC's: its worker sizes it again.
            let fallback = self
                .get(id)
                .filter(|_| !is_chosen(&version))
                .and_then(|host| self.cover_fallback(host, app));
            self.load_art(move || {
                let file = std::fs::read(&cache).ok();
                let real = file.as_deref().is_some_and(|b| !is_placeholder_box_art(b));
                if let Some(fallback) = fallback.filter(|_| !real) {
                    fallback.sharpen(id, app, version, scale);
                    return None;
                }
                // Only from its file: the cover that shows is good enough to keep if that is gone.
                let image = art_image(file)?;
                let (image, sized) = cover_sized(image, scale);
                Some(Event::ArtSharper {
                    id,
                    app,
                    version,
                    image,
                    sized,
                })
            });
        }
    }

    /// Gives up cover textures until they hold no more than `budget` bytes: the ones longest off
    /// screen first, and never one that was drawn or asked for in the frame just shown, so a
    /// cover on screen cannot be dropped and loaded in turns.
    pub(super) fn drop_covers(&mut self, budget: usize) {
        self.trim_art(budget, HERO_ART_CAP);
    }

    /// Keep the last launcher page ready for Back, and the playing game's poster
    /// for the curtain even when the stream started from another page. With `wide` its
    /// wide art stays as well, until [`Self::release_wide`].
    pub(crate) fn trim_for_stream(
        &mut self,
        ctx: &egui::Context,
        host: u64,
        app: i32,
        wide: bool,
    ) {
        let mut kept = Vec::new();
        if let Some(host) = self.get(host) {
            let wide = host.hero_art.get(&app).filter(|_| wide);
            for art in host.art.get(&app).into_iter().chain(wide) {
                if let Art::Ready(texture) = art {
                    kept.push((texture.id(), self.art_frame));
                }
            }
        }
        self.art_used.extend(kept);
        self.trim_art(0, 0);
        crate::ambient::retain_covers(ctx, |id| self.art_used.contains_key(&id));
        nightjar_desktop_ui::ui::release_stage_art(ctx);
    }

    /// The curtain has lifted: gives up the wide art it stood on, also what is still on its way.
    pub(crate) fn release_wide(&mut self, ctx: &egui::Context, host: u64, app: i32) {
        nightjar_desktop_ui::ui::release_stage_art(ctx);
        let Some(host) = self.get_mut(host) else {
            return;
        };
        let Some(art) = Arc::make_mut(&mut host.hero_art).get_mut(&app) else {
            return;
        };
        if let Art::Ready(texture) = art {
            let id = texture.id();
            crate::ambient::retain_covers(ctx, |kept| kept != id);
        } else if !matches!(art, Art::Loading) {
            return;
        }
        *art = Art::Dropped;
    }

    fn trim_art(&mut self, budget: usize, hero_cap: usize) {
        // The demo's covers are drawn into textures and have no file to come back from.
        if cfg!(feature = "demo-library") {
            return;
        }
        let mut covers = Vec::new();
        let mut heroes = Vec::new();
        let mut held = 0;
        let mut held_heroes = 0;
        for (at, host) in self.list.iter().enumerate() {
            let own = host.art.iter().map(|art| (false, art));
            let cards = host.card_art.art.iter().map(|art| (true, art));
            for (card, (&app, art)) in own.chain(cards) {
                if let Art::Ready(texture) = art {
                    let bytes = texture.byte_size();
                    held += bytes;
                    covers.push((
                        self.art_used.get(&texture.id()).copied().unwrap_or(0),
                        at,
                        app,
                        texture.id(),
                        bytes,
                        card,
                    ));
                }
            }
            for (&app, art) in host.hero_art.iter() {
                if let Art::Ready(texture) = art {
                    let bytes = texture.byte_size();
                    held_heroes += bytes;
                    heroes.push((
                        self.art_used.get(&texture.id()).copied().unwrap_or(0),
                        at,
                        app,
                        texture.id(),
                        bytes,
                    ));
                }
            }
        }
        if held > budget {
            covers.sort_unstable_by_key(|&(used, at, app, ..)| (used, at, app));
            for (used, at, app, texture, bytes, card) in covers {
                if held <= budget || used >= self.art_frame {
                    break;
                }
                let host = &mut self.list[at];
                if card {
                    Arc::make_mut(&mut host.card_art.art).insert(app, Art::Dropped);
                } else {
                    Arc::make_mut(&mut host.art).insert(app, Art::Dropped);
                    Arc::make_mut(&mut host.art_sized).remove(&app);
                }
                self.art_used.remove(&texture);
                held -= bytes;
            }
        }
        let mut live_heroes = heroes.len();
        let over = |live: usize, held: usize| live > hero_cap || held > HERO_ART_BUDGET;
        if over(live_heroes, held_heroes) {
            heroes.sort_unstable_by_key(|&(used, at, app, ..)| (used, at, app));
            for (used, at, app, texture, bytes) in heroes {
                if !over(live_heroes, held_heroes) || used >= self.art_frame {
                    break;
                }
                let host = &mut self.list[at];
                Arc::make_mut(&mut host.hero_art).insert(app, Art::Dropped);
                self.art_used.remove(&texture);
                live_heroes -= 1;
                held_heroes -= bytes;
            }
        }
    }
}

/// How many covers load at once. A long list asks for its covers together, and each one is a
/// thread and a TLS handshake with the PC; the rest wait their turn.
pub(super) const ART_WORKERS: usize = 4;

pub(super) type ArtJob = Box<dyn FnOnce() + Send>;

/// The covers waiting to load and the threads loading them, at most [`ART_WORKERS`].
#[derive(Default)]
pub(super) struct ArtQueue {
    pub(super) waiting: CoverQueue<ArtJob>,
    pub(super) workers: usize,
}

/// Loads the covers asked for last first ([`CoverQueue`]). A worker lives while covers wait and
/// ends with the last one, so an idle launcher keeps no thread.
#[derive(Clone, Default)]
pub(super) struct ArtPool(Arc<Mutex<ArtQueue>>);

impl ArtPool {
    pub(super) fn queue(&self) -> std::sync::MutexGuard<'_, ArtQueue> {
        // Held only to move a job: a cover that panics does so outside it.
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Queues what the launcher asked for in its frame number `frame`.
    pub(super) fn run(&self, frame: u64, job: impl FnOnce() + Send + 'static) {
        let mut queue = self.queue();
        queue.waiting.push(frame, Box::new(job));
        if queue.workers == ART_WORKERS {
            return;
        }
        queue.workers += 1;
        drop(queue);
        let pool = self.clone();
        if std::thread::Builder::new()
            .name("boxart".into())
            .spawn(move || pool.work())
            .is_err()
        {
            // The covers stay queued for the workers there are, or the next one that starts.
            self.queue().workers -= 1;
        }
    }

    pub(super) fn work(&self) {
        loop {
            // The seat is given up under the lock that found nothing waiting, so a cover queued
            // right after starts a worker of its own.
            let job = {
                let mut queue = self.queue();
                match queue.waiting.pop() {
                    Some(job) => job,
                    None => {
                        queue.workers -= 1;
                        return;
                    }
                }
            };
            // A cover that panics takes neither the worker nor the covers behind it.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
        }
    }
}

/// What a PC has for a cover.
pub(super) enum PcCover {
    /// The file, none when the PC has none for the app, and the picture in it, none when it is only
    /// the PC's stand-in.
    Here(Option<Vec<u8>>, Option<egui::ColorImage>),
    /// It is not on this device, and the PC is away.
    Away,
    /// The PC gave no good answer.
    Failed,
}

/// The PC's cover of `app`: the file `cache`, else what the PC sends where `record` says how to
/// reach it, which is then kept there.
pub(super) fn pc_cover(
    identity: &Arc<ClientIdentity>,
    record: Option<&HostRecord>,
    cache: &std::path::Path,
    files: &Mutex<crate::config::ArtFiles>,
    app: i32,
) -> PcCover {
    if let Ok(bytes) = std::fs::read(cache) {
        if is_placeholder_box_art(&bytes) {
            return PcCover::Here(Some(bytes), None);
        }
        if let Some(image) = decode_image(&bytes) {
            return PcCover::Here(Some(bytes), Some(image));
        }
        let _ = std::fs::remove_file(cache);
    }
    let Some(record) = record else {
        return PcCover::Away;
    };
    let bytes = match client_for(identity, record, &record.address)
        .and_then(|c| c.box_art(app).map_err(|e| e.to_string()))
    {
        Ok(bytes) => bytes,
        // Hosts answer 404 for apps without art.
        Err(e) if e.starts_with("not found") => return PcCover::Here(None, None),
        Err(e) => {
            eprintln!("nightjar: box art for app {app}: {e}");
            return PcCover::Failed;
        }
    };
    let image = if is_placeholder_box_art(&bytes) {
        None
    } else if let Some(image) = decode_image(&bytes) {
        Some(image)
    } else {
        eprintln!("nightjar: box art for app {app}: invalid image data");
        return PcCover::Failed;
    };
    if keep_cover(cache, &bytes) {
        files
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .saved(cache, app);
    }
    PcCover::Here(Some(bytes), image)
}

/// An app's cover from its box art bytes. A host's grey placeholder is no cover, so the card shows the title.
pub(super) fn art_image(bytes: Option<Vec<u8>>) -> Option<egui::ColorImage> {
    bytes
        .filter(|b| !is_placeholder_box_art(b))
        .and_then(|b| decode_image(&b))
}

/// A cover, what its worker prepared beside it, and the scale it was made smaller for (`None` when
/// kept at its own size).
pub(super) type PreparedArt = (
    Option<egui::ColorImage>,
    Option<crate::ambient::PreparedCover>,
    Option<f32>,
);

/// [`prepare_cover`] of a file's bytes: nothing when they hold no cover.
pub(super) fn cover_from(bytes: Option<Vec<u8>>, scale: f32) -> PreparedArt {
    let Some(image) = art_image(bytes) else {
        return (None, None, None);
    };
    prepare_cover(image, scale)
}

/// A cover as it is uploaded and its thumbnail, both off the UI thread.
pub(super) fn prepare_cover(image: egui::ColorImage, scale: f32) -> PreparedArt {
    let prepared = crate::ambient::PreparedCover::from_cover(&image);
    let (image, sized) = cover_sized(image, scale);
    (Some(image), Some(prepared), sized)
}

/// Converts an already-decoded [`image::DynamicImage`] to [`egui::ColorImage`] without re-decoding.
pub(super) fn color_image(decoded: image::DynamicImage) -> egui::ColorImage {
    let size = [decoded.width() as usize, decoded.height() as usize];
    if let image::DynamicImage::ImageRgb8(rgb) = decoded {
        return egui::ColorImage::from_rgb(size, rgb.as_raw());
    }
    let image = decoded.into_rgba8();
    egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw())
}

/// The size a cover of `size` pixels is kept at for a window of `scale` pixels per point, or None
/// to keep it as it is. A cover fills its place and is cut to it (`cards::cover_uv`), so it is
/// the side that needs the most that decides, and what shows keeps [`COVER_DETAIL`] of its
/// pixels for each of the screen's.
pub(super) fn cover_size(size: [usize; 2], scale: f32) -> Option<[usize; 2]> {
    let [w, h] = size;
    if w == 0 || h == 0 {
        return None;
    }
    let detail = scale * COVER_DETAIL;
    let share = (COVER_POINTS[0] * detail / w as f32).max(COVER_POINTS[1] * detail / h as f32);
    // Up to the next pixel, less what the arithmetic is off by (900 by 0.7 is not to become 631).
    let side = |from: usize| ((from as f32 * share - 0.01).ceil() as usize).clamp(1, from);
    (share < COVER_SHRINK_BELOW).then(|| [side(w), side(h)])
}

/// A cover no larger than a window of `scale` pixels per point needs, and that scale when it
/// was made smaller. Its pixels are already multiplied by their alpha, which is what resampling
/// wants: a clear pixel's colour does not bleed into the ones beside it.
pub(super) fn cover_sized(image: egui::ColorImage, scale: f32) -> (egui::ColorImage, Option<f32>) {
    let small = cover_size(image.size, scale).and_then(|size| shrunk(&image, size));
    match small {
        Some(small) => (small, Some(scale)),
        None => (image, None),
    }
}

fn shrunk(image: &egui::ColorImage, [w, h]: [usize; 2]) -> Option<egui::ColorImage> {
    let [from_w, from_h] = image.size;
    let bytes: Vec<u8> = image
        .pixels
        .iter()
        .flat_map(|pixel| pixel.to_array())
        .collect();
    let full = image::RgbaImage::from_raw(from_w as u32, from_h as u32, bytes)?;
    let small = image::imageops::resize(
        &full,
        w as u32,
        h as u32,
        image::imageops::FilterType::Lanczos3,
    );
    Some(egui::ColorImage::from_rgba_premultiplied(
        [w, h],
        small.as_raw(),
    ))
}

/// The cover in `bytes` for a frame of 2:3 that is `width` pixels wide, no larger than it needs.
pub(crate) fn small_cover(bytes: &[u8], width: u32) -> Option<egui::ColorImage> {
    let image = decode_image(bytes)?;
    let [w, h] = image.size.map(|side| side.max(1) as f32);
    let share = (width as f32 / w).max(width as f32 * 1.5 / h);
    if share >= 1.0 {
        return Some(image);
    }
    let size = image
        .size
        .map(|side| ((side as f32 * share).round() as usize).max(1));
    shrunk(&image, size)
}

/// What a cover may be before it is decoded: covers are drawn at most 420 by 630 points, so
/// anything far past that is a bad or hostile file, not a cover. Four art workers decode at
/// once, so the caps also bound what they can allocate between them.
const MAX_COVER_BYTES: usize = 32 << 20;
const MAX_COVER_DIMENSION: u32 = 8192;
const MAX_COVER_PIXELS: u64 = 40_000_000;

static COVER_LIMIT_WARNED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn cover_rejected(why: &str) {
    if !COVER_LIMIT_WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        eprintln!("nightjar: cover image rejected: {why}");
    }
}

pub(super) fn decode_image(bytes: &[u8]) -> Option<egui::ColorImage> {
    if bytes.len() > MAX_COVER_BYTES {
        cover_rejected("over the byte limit");
        return None;
    }
    // The header alone settles oversized dimensions, before any pixel buffer exists.
    // into_dimensions() consumes its reader, so the decode below opens a fresh one.
    let dimensions = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions();
    if let Ok((width, height)) = dimensions
        && (width > MAX_COVER_DIMENSION
            || height > MAX_COVER_DIMENSION
            || u64::from(width) * u64::from(height) > MAX_COVER_PIXELS)
    {
        cover_rejected("over the dimension limit");
        return None;
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_COVER_DIMENSION);
    limits.max_image_height = Some(MAX_COVER_DIMENSION);
    limits.max_alloc = Some(MAX_COVER_PIXELS * 4);
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    reader.limits(limits);
    reader.decode().ok().map(color_image)
}

/// The version a game's wide art has among the files of its covers.
fn hero_version(version: &str) -> String {
    if version.is_empty() {
        "hero".to_owned()
    } else {
        format!("hero-{version}")
    }
}

/// Wide art as it lands, None when nobody has any, made for what asked for it.
fn wide_event(
    wide: Wide,
    id: u64,
    app: i32,
    version: String,
    retry: bool,
    image: Option<egui::ColorImage>,
) -> Event {
    let width = match wide {
        Wide::Stage(width) => return hero_event(id, app, version, retry, image, width),
        Wide::Card(width) => width,
    };
    let image = image.map(card_cut);
    Event::CardArt {
        retry,
        id,
        app,
        version,
        cut: image.as_ref().is_some_and(|image| image.size[0] > width),
        image: image.map(|image| hero_sized(image, width)),
    }
}

/// The part of wide art that a card shows.
fn card_cut(image: egui::ColorImage) -> egui::ColorImage {
    let [w, h] = image.size;
    if w == 0 || h == 0 {
        return image;
    }
    let part = nightjar_desktop_ui::hosts_model::card_part([w as u32, h as u32]);
    let [left, top, wide, high] = part.map(|side| side as usize);
    let rows = image.pixels.chunks_exact(w).skip(top).take(high);
    let pixels = rows.flat_map(|row| &row[left..left + wide]).copied();
    egui::ColorImage::new([wide, high], pixels.collect())
}

/// Wide art as it lands, None when nobody has any: at most `width` pixels wide, with the soft copy a stage puts behind it.
fn hero_event(
    id: u64,
    app: i32,
    version: String,
    retry: bool,
    image: Option<egui::ColorImage>,
    width: usize,
) -> Event {
    let cut = image.as_ref().is_some_and(|image| image.size[0] > width);
    let image = image.map(|image| hero_sized(image, width));
    let prepared = image.as_ref().map(crate::ambient::PreparedCover::from_wide);
    Event::HeroArt {
        retry,
        id,
        app,
        version,
        image,
        cut,
        prepared,
    }
}

/// Wide art no wider than the window can show, so that a small one keeps no 4K picture in its memory.
fn hero_sized(image: egui::ColorImage, width: usize) -> egui::ColorImage {
    let [w, h] = image.size;
    if w <= width || w == 0 || h == 0 {
        return image;
    }
    let scale = width as f32 / w as f32;
    let nw = width;
    let nh = ((h as f32 * scale).round() as usize).max(1);
    let bytes: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
    let Some(full) = image::RgbaImage::from_raw(w as u32, h as u32, bytes) else {
        return image;
    };
    let small = image::imageops::resize(
        &full,
        nw as u32,
        nh as u32,
        image::imageops::FilterType::Lanczos3,
    );
    egui::ColorImage::from_rgba_premultiplied([nw, nh], small.as_raw())
}

static COVER_PART_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Builds a collision-free sibling temp path by appending `.<pid>.<seq>.part` to the full filename
/// rather than replacing the final extension.
pub(super) fn cover_part_path(cache: &std::path::Path) -> std::path::PathBuf {
    let seq = COVER_PART_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut name = cache.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.{seq}.part", std::process::id()));
    cache.with_file_name(name)
}

/// Writes a cover to its place in the cache in one step, so nobody reads half of one.
pub(crate) fn keep_cover(cache: &std::path::Path, bytes: &[u8]) -> bool {
    if let Some(dir) = cache.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let part = cover_part_path(cache);
    let kept = std::fs::write(&part, bytes).is_ok() && std::fs::rename(&part, cache).is_ok();
    if !kept {
        let _ = std::fs::remove_file(&part);
    }
    kept
}

/// Whether these bytes are a picture that can be shown.
pub(crate) fn is_cover(bytes: &[u8]) -> bool {
    decode_image(bytes).is_some()
}

#[cfg(test)]
mod decode_limit_tests {
    use super::{cover_part_path, decode_image};

    #[test]
    fn cover_part_path_appends_unique_suffix_without_replacing_extension() {
        let dir = std::path::Path::new("/tmp/covers");
        let a = dir.join("123-1.0.img");
        let b = dir.join("123-1.0.png");
        let pa = cover_part_path(&a);
        let pb = cover_part_path(&b);
        assert_ne!(pa, pb);
        let pa2 = cover_part_path(&a);
        assert_ne!(pa, pa2);
        assert!(pa.to_string_lossy().contains("123-1.0.img."));
        assert!(pa.to_string_lossy().ends_with(".part"));
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbImage::from_pixel(width, height, image::Rgb([200, 20, 20]));
        let mut bytes = std::io::Cursor::new(Vec::new());
        image
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("a PNG");
        bytes.into_inner()
    }

    #[test]
    fn oversized_covers_are_rejected_before_decode() {
        assert!(
            decode_image(&png(8192, 1)).is_some(),
            "at the limit decodes"
        );
        assert!(
            decode_image(&png(8193, 1)).is_none(),
            "past the dimension limit does not"
        );
        let mut huge = png(30, 40);
        huge.resize(32 << 20 | 1, 0);
        assert!(
            decode_image(&huge).is_none(),
            "past the byte limit does not"
        );
    }
}
