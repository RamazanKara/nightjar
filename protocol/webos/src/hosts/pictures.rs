//! The TV's cover worker keeps a card thumbnail on flash, never a stage picture on a card's behalf.
use super::*;

pub(super) enum Picture {
    Ready(image::RgbaImage),
    Missing,
    Transient,
}

trait Store {
    fn read(&self, job: &CoverJob) -> Option<Picture>;
    fn fetch(&self, job: &CoverJob) -> Picture;
    fn save(&mut self, job: &CoverJob, image: &Picture);
}

pub(super) struct Disk {
    root: std::path::PathBuf,
    bytes: u64,
}

impl Disk {
    pub(super) fn open(root: std::path::PathBuf) -> Self {
        let bytes = prune_cover_disk_cache(&root, COVER_DISK_BUDGET);
        Self { root, bytes }
    }

    fn file(&self, job: &CoverJob) -> std::path::PathBuf {
        self.root.join(safe_name(&job.uuid)).join(job.file_name())
    }
}

// 500 cards fit in the TV's 40 MiB cache, with room for covers and a few recent stage pictures.
const CARD_BYTES: usize = 60 * 1024;

fn encode_card(image: &image::RgbaImage) -> Option<Vec<u8>> {
    use image::codecs::jpeg::JpegEncoder;
    let mut rgb = image::DynamicImage::ImageRgba8(image.clone()).into_rgb8();
    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        JpegEncoder::new_with_quality(&mut bytes, 80)
            .encode_image(&rgb)
            .ok()?;
        if bytes.len() <= CARD_BYTES {
            return Some(bytes);
        }
        let unit = (rgb.width() * 3 / 64).max(1);
        rgb = image::imageops::thumbnail(&rgb, 16 * unit, 9 * unit);
    }
}

impl Store for Disk {
    fn read(&self, job: &CoverJob) -> Option<Picture> {
        let file = self.file(job);
        let cached = std::fs::read(&file).ok()?;
        if cached == NO_COVER {
            return Some(Picture::Missing);
        }
        if let Some(art) = thumbnail(&cached, job.bounds()) {
            return Some(Picture::Ready(art));
        }
        let _ = std::fs::remove_file(file);
        None
    }

    fn fetch(&self, job: &CoverJob) -> Picture {
        let Ok(client) = &job.client else {
            return Picture::Transient;
        };
        let result = if job.wide {
            client.hero_art(job.app_id)
        } else {
            client.box_art(job.app_id)
        };
        match result {
            Ok(bytes) if nightjar_core::http::is_placeholder_box_art(&bytes) => Picture::Missing,
            Ok(bytes) => thumbnail(&bytes, job.bounds()).map_or(Picture::Missing, Picture::Ready),
            Err(e) if e.to_string().starts_with("not found") => Picture::Missing,
            Err(e) => {
                logf!("cover {}: {e}", job.app_id);
                Picture::Transient
            }
        }
    }

    fn save(&mut self, job: &CoverJob, picture: &Picture) {
        let file = self.file(job);
        let Some(dir) = file.parent() else { return };
        let _ = std::fs::create_dir_all(dir);
        let part = file.with_extension("part");
        let wrote = match picture {
            Picture::Missing => std::fs::write(&part, NO_COVER).is_ok(),
            Picture::Ready(art) if job.card => {
                encode_card(art).is_some_and(|bytes| std::fs::write(&part, bytes).is_ok())
            }
            Picture::Ready(art) => art.save_with_format(&part, image::ImageFormat::Png).is_ok(),
            Picture::Transient => return,
        };
        if !wrote || std::fs::rename(&part, &file).is_err() {
            let _ = std::fs::remove_file(part);
            return;
        }
        let added = std::fs::metadata(&file).map_or(0, |m| m.len());
        let freed = remove_stale_cover_versions(dir, &job.prefix(), &file);
        self.bytes = self.bytes.saturating_sub(freed).saturating_add(added);
        if self.bytes > COVER_DISK_HIGH_WATER {
            self.bytes = prune_cover_disk_cache(&self.root, COVER_DISK_BUDGET);
        }
    }
}

impl CoverJob {
    fn bounds(&self) -> (u32, u32) {
        if self.wide { (1280, 720) } else { (360, 480) }
    }
    pub(super) fn prefix(&self) -> String {
        if self.card {
            format!("c{}-", self.app_id)
        } else {
            picture_prefix(self.app_id, self.wide)
        }
    }
}

/// Only one stage is on screen. Keep its card until the row asks, even across intervening cards.
/// If the card arrives first, a following stage can use the same decode.
#[derive(Default)]
pub(super) struct Pictures {
    stage: Option<(String, image::RgbaImage)>,
    card: Option<(String, image::RgbaImage)>,
}

impl Pictures {
    pub(super) fn load(&mut self, disk: &mut Disk, job: &CoverJob) -> Picture {
        self.get(disk, job)
    }

    fn get(&mut self, store: &mut impl Store, job: &CoverJob) -> Picture {
        if let Some(picture) = store.read(job) {
            if job.wide
                && !job.card
                && let Picture::Ready(art) = &picture
            {
                self.card = Some((job.key(), card_sized(art)));
            }
            return picture;
        }
        let picture = if job.wide {
            let key = job.key();
            let pending = if job.card {
                &mut self.card
            } else {
                &mut self.stage
            };
            if let Some((_, image)) = pending.take_if(|(id, _)| id == &key) {
                Picture::Ready(image)
            } else {
                match store.fetch(job) {
                    Picture::Ready(art) if job.card => {
                        let small = card_sized(&art);
                        self.stage = Some((key, art));
                        Picture::Ready(small)
                    }
                    Picture::Ready(art) => {
                        self.card = Some((key, card_sized(&art)));
                        Picture::Ready(art)
                    }
                    other => other,
                }
            }
        } else {
            store.fetch(job)
        };
        store.save(job, &picture);
        picture
    }
}

impl CoverJob {
    fn key(&self) -> String {
        format!("{}:{}:{}", self.uuid, self.app_id, self.version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[derive(Default)]
    struct Counting {
        files: HashMap<String, image::RgbaImage>,
        downloads: Cell<usize>,
        writes: usize,
    }

    impl Store for Counting {
        fn read(&self, job: &CoverJob) -> Option<Picture> {
            self.files
                .get(&job.file_name())
                .cloned()
                .map(Picture::Ready)
        }
        fn fetch(&self, _: &CoverJob) -> Picture {
            self.downloads.set(self.downloads.get() + 1);
            Picture::Ready(image::RgbaImage::new(32, 18))
        }
        fn save(&mut self, job: &CoverJob, image: &Picture) {
            let Picture::Ready(art) = image else {
                panic!("no art")
            };
            self.writes += 1;
            self.files.insert(job.file_name(), art.clone());
        }
    }

    #[test]
    fn wide_card_file_fits_the_flash_budget_even_with_noise() {
        let mut state = 17u32;
        let art = image::RgbaImage::from_fn(480, 270, |_, _| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            image::Rgba(state.to_le_bytes())
        });
        let file = encode_card(&art).unwrap();
        assert!(file.len() <= CARD_BYTES);
        let back = thumbnail(&file, (480, 270)).unwrap();
        assert_eq!(back.width() * 9, back.height() * 16);
    }

    #[test]
    fn wide_cards_share_the_stage_decode_and_stop_writing_after_one_pass() {
        let mut job = CoverJob {
            frame: 1,
            uuid: "pc".into(),
            app_id: 0,
            version: "one".into(),
            wide: true,
            card: true,
            no_game: false,
            client: Err("offline".into()),
        };
        let mut store = Counting::default();
        let mut worker = Pictures::default();
        for app in 0..500 {
            job.app_id = app;
            job.card = app != 0;
            worker.get(&mut store, &job);
            if app < 2 {
                job.card = !job.card;
                worker.get(&mut store, &job);
            }
        }
        job.card = true;
        for app in (0..500).rev().chain(0..500) {
            job.app_id = app;
            assert!(matches!(worker.get(&mut store, &job), Picture::Ready(_)));
        }
        assert_eq!(store.downloads.get(), 500);
        assert_eq!(store.writes, 502);
        assert!(store.files.len() as u64 * (CARD_BYTES as u64) < COVER_DISK_BUDGET);
    }
}
