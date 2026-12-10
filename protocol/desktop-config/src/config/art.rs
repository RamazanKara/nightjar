//! Cached directory index of game cover art files to prune superseded versions.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The cover files of the art folders, by app. A folder is read once, when the first cover is
/// saved into it, and kept up from then on: filling a library saves a cover per game, and reading
/// the folder for each of them reads every cover saved so far again.
#[derive(Default)]
pub struct ArtFiles {
    folders: HashMap<PathBuf, HashMap<i32, Vec<PathBuf>>>,
    #[cfg(test)]
    pub(super) folders_read: usize,
}

impl ArtFiles {
    /// After a cover is saved at `keep` (`<app>.img` or `<app>-<version>.img`), removes the other
    /// files of the same app and kind in that folder: older versions of the cover are never asked
    /// for again. Box art and hero key art (`<app>-hero<version>.img`) are different kinds and
    /// never prune each other.
    pub fn saved(&mut self, keep: &Path, app_id: i32) {
        let Some(dir) = keep.parent() else { return };
        if !self.folders.contains_key(dir) {
            self.folders.insert(dir.to_owned(), art_files(dir));
            #[cfg(test)]
            {
                self.folders_read += 1;
            }
        }
        let Some(apps) = self.folders.get_mut(dir) else { return };
        let files = apps.entry(app_id).or_default();
        let hero = is_hero_art(keep);
        let mut kept: Vec<PathBuf> = Vec::with_capacity(files.len() + 1);
        for old in files.drain(..) {
            if is_hero_art(&old) == hero {
                if old != keep {
                    let _ = std::fs::remove_file(&old);
                } else {
                    kept.push(old);
                }
            } else {
                kept.push(old);
            }
        }
        if !kept.iter().any(|old| old == keep) {
            kept.push(keep.to_owned());
        }
        *files = kept;
    }
}

/// The cover files in `dir`, by the app each is of.
fn art_files(dir: &Path) -> HashMap<i32, Vec<PathBuf>> {
    let mut apps: HashMap<i32, Vec<PathBuf>> = HashMap::new();
    let Ok(entries) = std::fs::read_dir(dir) else { return apps };
    for entry in entries.flatten() {
        let path = entry.path();
        if let Some(app_id) = path.file_name().and_then(|n| n.to_str()).and_then(art_app) {
            apps.entry(app_id).or_default().push(path);
        }
    }
    apps
}

/// The app a cover file is of, by its name: `<app>.img` or `<app>-<version>.img` ([`super::Store::art_path`]).
/// Hero files (`<app>-hero<version>.img`) are of their app too, by the leading id.
pub(super) fn art_app(name: &str) -> Option<i32> {
    let stem = name.strip_suffix(".img")?;
    stem.parse()
        .ok()
        .or_else(|| stem.split('-').next().and_then(|head| head.parse().ok()))
        .or_else(|| stem.rsplit_once('-').and_then(|(head, _)| head.parse().ok()))
}

/// Whether `path` is hero key art rather than box art, by its file name.
fn is_hero_art(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
    name.strip_suffix(".img")
        .and_then(|stem| stem.split_once('-'))
        .is_some_and(|(_, rest)| rest.starts_with("hero"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nightjar-art-files-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, b"cover").unwrap();
        path
    }

    #[test]
    fn a_hero_save_prunes_only_older_hero_versions() {
        let dir = temp_dir("hero");
        let old_hero = write(&dir, "7-herov1.img");
        let box_art = write(&dir, "7-v1.img");
        let new_hero = write(&dir, "7-herov2.img");
        let mut files = ArtFiles::default();
        files.saved(&new_hero, 7);
        assert!(!old_hero.exists(), "the older hero version goes");
        assert!(new_hero.exists());
        assert!(box_art.exists(), "the box art is another kind and stays");
        // A later box save prunes the old box version but not the hero.
        let new_box = write(&dir, "7-v2.img");
        files.saved(&new_box, 7);
        assert!(!box_art.exists(), "the older box version goes");
        assert!(new_hero.exists(), "the hero is another kind and stays");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hero_file_names_are_of_their_app() {
        assert_eq!(art_app("7-herov2.img"), Some(7));
        assert_eq!(art_app("7-hero.img"), Some(7));
        assert_eq!(art_app("7-v1.img"), Some(7));
        assert_eq!(art_app("7.img"), Some(7));
        assert_eq!(art_app("cover.img"), None);
    }
}
