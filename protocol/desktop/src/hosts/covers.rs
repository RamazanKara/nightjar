//! Box art: the workers that load covers, the size each is kept at, and dropping the ones out of sight.

use super::*;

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

#[cfg(test)]
pub use nightjar_desktop_ui::hosts_model::cover_used;
pub use nightjar_desktop_ui::hosts_model::covers_noted;

impl Hosts {
    /// As [`Self::spawn`], for a cover: on one of the few threads covers load on.
    fn load_art(&self, work: impl FnOnce() -> Option<Event> + Send + 'static) {
        if cfg!(feature = "demo-library") {
            return;
        }
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        self.art_pool.run(move || {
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
        // Only a cover that was given up for room is asked for while its PC is away, for its file.
        let away = host.reach != Reach::Online;
        let record = host.connect_record();
        let cache = store.art_path(&record.unique_id, app, &version);
        let files = self.art_files.clone();
        let scale = self.art_scale;
        self.load_art(move || {
            let cached = std::fs::read(&cache).ok().and_then(|bytes| {
                if nightjar_core::http::is_placeholder_box_art(&bytes) {
                    Some((bytes, None))
                } else if let Some(image) = decode_image(&bytes) {
                    Some((bytes, Some(image)))
                } else {
                    let _ = std::fs::remove_file(&cache);
                    None
                }
            });
            if cached.is_none() && away {
                return Some(Event::ArtAway { id, app, version });
            }
            let (bytes, decoded) = match cached {
                Some((bytes, image)) => (Some(bytes), image),
                None => match client_for(&identity, &record, &record.address).and_then(|c| c.box_art(app).map_err(|e| e.to_string())) {
                    Ok(bytes) => {
                        let decoded = if nightjar_core::http::is_placeholder_box_art(&bytes) {
                            None
                        } else if let Some(image) = decode_image(&bytes) {
                            Some(image)
                        } else {
                            eprintln!("nightjar: box art for app {app}: invalid image data");
                            return Some(Event::ArtFailed { id, app, version });
                        };
                        if let Some(dir) = cache.parent() {
                            let _ = std::fs::create_dir_all(dir);
                        }
                        let part = cache.with_extension("part");
                        if std::fs::write(&part, &bytes).is_ok() {
                            if std::fs::rename(&part, &cache).is_ok() {
                                files.lock().unwrap_or_else(std::sync::PoisonError::into_inner).saved(&cache, app);
                            } else {
                                let _ = std::fs::remove_file(&part);
                            }
                        }
                        (Some(bytes), decoded)
                    }
                    // Hosts answer 404 for apps without art.
                    Err(e) if e.starts_with("not found") => (None, None),
                    Err(e) => {
                        eprintln!("nightjar: box art for app {app}: {e}");
                        return Some(Event::ArtFailed { id, app, version });
                    }
                },
            };
            // The PC's own cover wins; SteamGridDB's only stands in for none (a 404 or the
            // placeholder, never a failed load), fetched on its own worker and landing as a later
            // cover of the same version.
            let real = bytes.as_deref().is_some_and(|b| !nightjar_core::http::is_placeholder_box_art(b));
            if let Some(fallback) = fallback.filter(|_| !real) {
                return fallback.fill(id, app, version, scale, bytes);
            }
            let (image, ambient, prepared, sized) = match decoded {
                Some(image) => bake_art_and_ambient(image, scale),
                None => (None, None, None, None),
            };
            Some(Event::Art { id, app, version, image, ambient, prepared, sized })
        });
    }

    /// Fetches wide hero key art once per app when the library advertises `artwork.hero` or
    /// SteamGridDB art is configured. Prefers local host hero cache/endpoint first, falling back
    /// to SteamGridDB hero art (cached or fetched) when the host has none.
    pub fn request_hero_art(&mut self, id: u64, app: i32, version: &str, store: &Store) {
        let Some(identity) = self.identity.clone() else {
            return;
        };
        let (has_host_hero, library_known, sgd_hero) = match self.get(id) {
            Some(host) => {
                let library = host.library();
                let game = library.and_then(|l| l.games.iter().find(|g| g.app_id as i32 == app));
                let has_host_hero = game.is_some_and(|g| g.artwork.hero.is_some());
                let sgd = self.game_info.clone().filter(|i| i.keys().art()).and_then(|info| {
                    let game = game?;
                    let store_ref = game.store.as_ref().map(|s| (s.source.as_str(), s.id.as_str()));
                    let lookup = crate::game_info::game_of(&game.title, game.game_id.as_deref(), store_ref);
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
        let Some(version) = host.begin_hero_art(app, version) else {
            return;
        };
        let away = host.reach != Reach::Online;
        let record = host.connect_record();
        let hero_ver = if version.is_empty() {
            "hero".to_owned()
        } else {
            format!("hero-{version}")
        };
        let cache = store.art_path(&record.unique_id, app, &hero_ver);
        let files = self.art_files.clone();
        self.load_art(move || {
            if let Ok(bytes) = std::fs::read(&cache) {
                if let Some(img) = decode_image(&bytes) {
                    return Some(Event::HeroArt {
                        id,
                        app,
                        version,
                        image: Some(hero_sized(img)),
                    });
                }
                let _ = std::fs::remove_file(&cache);
            }
            if let Some((info, lookup)) = sgd_hero.as_ref()
                && let Some(bytes) = info.kept_hero(lookup)
                && let Some(img) = decode_image(&bytes)
            {
                return Some(Event::HeroArt {
                    id,
                    app,
                    version,
                    image: Some(hero_sized(img)),
                });
            }
            if has_host_hero {
                if away {
                    return Some(Event::HeroArtAway { id, app, version });
                }
                match client_for(&identity, &record, &record.address)
                    .and_then(|c| c.hero_art(app).map_err(|e| e.to_string()))
                {
                    Ok(bytes) => {
                        let Some(img) = decode_image(&bytes) else {
                            return Some(Event::HeroArtFailed { id, app, version });
                        };
                        if let Some(dir) = cache.parent() {
                            let _ = std::fs::create_dir_all(dir);
                        }
                        let part = cache.with_extension("part");
                        if std::fs::write(&part, &bytes).is_ok() {
                            if std::fs::rename(&part, &cache).is_ok() {
                                // Hero versions prune like box art versions do.
                                files.lock().unwrap_or_else(std::sync::PoisonError::into_inner).saved(&cache, app);
                            } else {
                                let _ = std::fs::remove_file(&part);
                            }
                        }
                        return Some(Event::HeroArt {
                            id,
                            app,
                            version,
                            image: Some(hero_sized(img)),
                        });
                    }
                    Err(e) if e.starts_with("not found") => {}
                    Err(e) => {
                        eprintln!("nightjar: hero art for app {app}: {e}");
                        return Some(Event::HeroArtFailed { id, app, version });
                    }
                }
            }
            if let Some((info, lookup)) = sgd_hero
                && let Some(img) = info.hero(&lookup)
            {
                return Some(Event::HeroArt {
                    id,
                    app,
                    version,
                    image: Some(hero_sized(color_image(img))),
                });
            }
            Some(Event::HeroArt {
                id,
                app,
                version,
                image: None,
            })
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
        let used = covers_noted(ctx);
        for texture in used {
            self.art_used.insert(texture, self.art_frame);
        }
        let scale = ctx.pixels_per_point();
        let grew = scale > self.art_scale;
        self.art_scale = scale;
        if grew || self.art_landed {
            self.sharpen_covers(store);
        }
        if std::mem::take(&mut self.art_landed) {
            self.drop_covers(COVER_BUDGET);
            let mut live = std::collections::HashSet::new();
            for host in &self.list {
                // An ambient pins its prepared thumbnail only while the cover it was
                // baked for is held ready: keying the retained set on the ambients
                // themselves kept every ambient (and its prepared thumb) forever.
                for (app, handle) in host.ambient.iter() {
                    if matches!(host.art.get(app), Some(Art::Ready(_))) {
                        live.insert(handle.id());
                    }
                }
                for art in host.art.values() {
                    if let Art::Ready(texture) = art {
                        live.insert(texture.id());
                    }
                }
                for art in host.hero_art.values() {
                    if let Art::Ready(texture) = art {
                        live.insert(texture.id());
                    }
                }
            }
            crate::ambient::retain_covers(ctx, |id| live.contains(&id));
        }
    }

    /// Loads again, from their files, the covers that were made smaller for fewer pixels per
    /// point than the window has now.
    fn sharpen_covers(&mut self, store: &Store) {
        let scale = self.art_scale;
        let mut jobs = Vec::new();
        for host in &mut self.list {
            let updates: Vec<_> = host
                .art_sized
                .iter()
                .filter(|&(&app, &sized)| sized < scale && matches!(host.art.get(&app), Some(Art::Ready(_))))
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
                jobs.push((host.id, app, version.clone(), store.art_path(&host.record.unique_id, app, &version)));
            }
        }
        for (id, app, version, cache) in jobs {
            // A cover SteamGridDB filled in has no file of the PC's: its worker sizes it again.
            let fallback = self.get(id).and_then(|host| self.cover_fallback(host, app));
            self.load_art(move || {
                let file = std::fs::read(&cache).ok();
                let real = file.as_deref().is_some_and(|b| !nightjar_core::http::is_placeholder_box_art(b));
                if let Some(fallback) = fallback.filter(|_| !real) {
                    fallback.sharpen(id, app, version, scale);
                    return None;
                }
                // Only from its file: the cover that shows is good enough to keep if that is gone.
                let image = art_image(file)?;
                let (image, sized) = cover_sized(image, scale);
                Some(Event::ArtSharper { id, app, version, image, sized })
            });
        }
    }

    /// Gives up cover textures until they hold no more than `budget` bytes: the ones longest off
    /// screen first, and never one that was drawn or asked for in the frame just shown, so a
    /// cover on screen cannot be dropped and loaded in turns. A dropped cover's ambient and
    /// glow go with it (they are rebaked when the cover loads again), so ambients stay bounded
    /// by the same budget instead of pinning a prepared thumbnail per cover ever shown; the
    /// cover on screen keeps its backdrop because it is never dropped.
    pub(super) fn drop_covers(&mut self, budget: usize) {
        // The demo's covers are drawn into textures and have no file to come back from.
        if cfg!(feature = "demo-library") {
            return;
        }
        let mut covers = Vec::new();
        let mut heroes = Vec::new();
        let mut held = 0;
        for (at, host) in self.list.iter().enumerate() {
            for (&app, art) in host.art.iter() {
                if let Art::Ready(texture) = art {
                    held += texture.byte_size();
                    covers.push((self.art_used.get(&texture.id()).copied().unwrap_or(0), at, app, texture.id(), texture.byte_size()));
                }
            }
            for (&app, art) in host.hero_art.iter() {
                if let Art::Ready(texture) = art {
                    heroes.push((self.art_used.get(&texture.id()).copied().unwrap_or(0), at, app, texture.id()));
                }
            }
        }
        // The textures that are gone (dropped here, replaced, their PC removed) need no stamp.
        let live: std::collections::HashSet<egui::TextureId> = covers
            .iter()
            .map(|cover| cover.3)
            .chain(heroes.iter().map(|hero| hero.3))
            .collect();
        self.art_used.retain(|texture, _| live.contains(texture));
        if held > budget {
            covers.sort_unstable_by_key(|&(used, at, app, ..)| (used, at, app));
            for (used, at, app, texture, bytes) in covers {
                if held <= budget || used >= self.art_frame {
                    break;
                }
                let host = &mut self.list[at];
                Arc::make_mut(&mut host.art).insert(app, Art::Dropped);
                Arc::make_mut(&mut host.art_sized).remove(&app);
                Arc::make_mut(&mut host.ambient).remove(&app);
                Arc::make_mut(&mut host.ambient_glow).remove(&app);
                self.art_used.remove(&texture);
                held -= bytes;
            }
        }
        if heroes.len() > HERO_ART_CAP {
            let mut live_heroes = heroes.len();
            heroes.sort_unstable_by_key(|&(used, at, app, _)| (used, at, app));
            for (used, at, app, texture) in heroes {
                if live_heroes <= HERO_ART_CAP || used >= self.art_frame {
                    break;
                }
                let host = &mut self.list[at];
                Arc::make_mut(&mut host.hero_art).insert(app, Art::Dropped);
                self.art_used.remove(&texture);
                live_heroes -= 1;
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
    pub(super) waiting: std::collections::VecDeque<ArtJob>,
    pub(super) workers: usize,
}

/// Loads covers in the order they were asked for. A worker lives while covers wait and ends with
/// the last one, so an idle launcher keeps no thread.
#[derive(Clone, Default)]
pub(super) struct ArtPool(Arc<Mutex<ArtQueue>>);

impl ArtPool {
    pub(super) fn queue(&self) -> std::sync::MutexGuard<'_, ArtQueue> {
        // Held only to move a job: a cover that panics does so outside it.
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn run(&self, job: impl FnOnce() + Send + 'static) {
        let mut queue = self.queue();
        queue.waiting.push_back(Box::new(job));
        if queue.workers == ART_WORKERS {
            return;
        }
        queue.workers += 1;
        drop(queue);
        let pool = self.clone();
        if std::thread::Builder::new().name("boxart".into()).spawn(move || pool.work()).is_err() {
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
                match queue.waiting.pop_front() {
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

/// An app's cover from its box art bytes. A host's grey placeholder is no cover, so the card shows the title.
pub(super) fn art_image(bytes: Option<Vec<u8>>) -> Option<egui::ColorImage> {
    bytes.filter(|b| !nightjar_core::http::is_placeholder_box_art(b)).and_then(|b| decode_image(&b))
}

/// Worker-prepared cover image, Night ambient backdrop, precomputed hero wash/thumbnail, and
/// resize scale factor (`None` when kept at source dimensions).
pub(super) type BakedArt = (
    Option<egui::ColorImage>,
    Option<egui::ColorImage>,
    Option<crate::ambient::PreparedCover>,
    Option<f32>,
);

/// A cover, its ambient, and its precomputed hero wash/thumbnail, all off the UI thread: the first
/// draw only uploads finished textures without cloning or blurring on the UI thread.
pub(super) fn art_and_ambient(bytes: Option<Vec<u8>>, scale: f32) -> BakedArt {
    let Some(image) = art_image(bytes) else { return (None, None, None, None) };
    bake_art_and_ambient(image, scale)
}

pub(super) fn bake_art_and_ambient(image: egui::ColorImage, scale: f32) -> BakedArt {
    let ambient = crate::ambient::bake(&image);
    let prepared = crate::ambient::PreparedCover::from_cover(&image);
    let (image, sized) = cover_sized(image, scale);
    (Some(image), Some(ambient), Some(prepared), sized)
}

/// Converts an already-decoded [`image::DynamicImage`] to [`egui::ColorImage`] without re-decoding.
pub(super) fn color_image(decoded: image::DynamicImage) -> egui::ColorImage {
    let image = decoded.to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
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
    let Some([w, h]) = cover_size(image.size, scale) else { return (image, None) };
    let [from_w, from_h] = image.size;
    let bytes: Vec<u8> = image.pixels.iter().flat_map(|pixel| pixel.to_array()).collect();
    let Some(full) = image::RgbaImage::from_raw(from_w as u32, from_h as u32, bytes) else {
        return (image, None);
    };
    let small = image::imageops::resize(&full, w as u32, h as u32, image::imageops::FilterType::Lanczos3);
    (egui::ColorImage::from_rgba_premultiplied([w, h], small.as_raw()), Some(scale))
}

/// What a cover may be before it is decoded: covers are drawn at most 420 by 630 points, so
/// anything far past that is a bad or hostile file, not a cover. Four art workers decode at
/// once, so the caps also bound what they can allocate between them.
const MAX_COVER_BYTES: usize = 32 << 20;
const MAX_COVER_DIMENSION: u32 = 8192;
const MAX_COVER_PIXELS: u64 = 40_000_000;

static COVER_LIMIT_WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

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

/// Caps a wide hero banner to 1920 px wide so 4K banners stay sharp without wasting VRAM.
fn hero_sized(image: egui::ColorImage) -> egui::ColorImage {
    const MAX_W: usize = 1920;
    let [w, h] = image.size;
    if w <= MAX_W || w == 0 || h == 0 {
        return image;
    }
    let scale = MAX_W as f32 / w as f32;
    let nw = MAX_W;
    let nh = ((h as f32 * scale).round() as usize).max(1);
    let bytes: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
    let Some(full) = image::RgbaImage::from_raw(w as u32, h as u32, bytes) else {
        return image;
    };
    let small = image::imageops::resize(&full, nw as u32, nh as u32, image::imageops::FilterType::Lanczos3);
    egui::ColorImage::from_rgba_premultiplied([nw, nh], small.as_raw())
}

#[cfg(test)]
mod decode_limit_tests {
    use super::decode_image;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbImage::from_pixel(width, height, image::Rgb([200, 20, 20]));
        let mut bytes = std::io::Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).expect("a PNG");
        bytes.into_inner()
    }

    #[test]
    fn oversized_covers_are_rejected_before_decode() {
        assert!(decode_image(&png(8192, 1)).is_some(), "at the limit decodes");
        assert!(decode_image(&png(8193, 1)).is_none(), "past the dimension limit does not");
        let mut huge = png(30, 40);
        huge.resize(32 << 20 | 1, 0);
        assert!(decode_image(&huge).is_none(), "past the byte limit does not");
    }
}
