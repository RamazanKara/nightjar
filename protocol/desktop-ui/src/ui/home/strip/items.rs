//! Home's flat strip. Keep the order and focus lookups for the lifetime of the
//! library projection. Only visible games and focus neighbours need CoverItems.
use super::*;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Debug)]
enum Slot {
    Playing {
        session: usize,
        hidden: Option<usize>,
    },
    Library(usize),
    Star(usize),
}

#[derive(Debug, Default)]
pub(in crate::ui::home) struct Index {
    rows: std::sync::Weak<HomeRowsCache>,
    slices: std::rc::Weak<console::HomeSlices>,
    starred: bool,
    slots: Vec<(String, Slot)>,
    keys: HashMap<Id, usize>,
    copies: HashMap<(u64, u32), usize>,
}

impl Index {
    pub(super) fn for_page(
        cached: &mut Option<Rc<Self>>,
        rows: &Arc<HomeRowsCache>,
        data: &HomeData,
        starred: bool,
    ) -> Rc<Self> {
        if let Some(hit) = cached
            && hit.starred == starred
            && hit.rows.ptr_eq(&Arc::downgrade(rows))
            && hit.slices.ptr_eq(&Rc::downgrade(&data.slices))
        {
            return hit.clone();
        }
        let mut index = Self {
            rows: Arc::downgrade(rows),
            slices: Rc::downgrade(&data.slices),
            starred,
            ..Default::default()
        };
        if starred {
            for (n, star) in data.slices.starred.iter().enumerate() {
                index.copies.insert((star.host, star.app_id), n);
                index.push(favourite_key(star), Slot::Star(n));
            }
        } else {
            // A hidden session has no shown entry, but must keep a way back to Resume.
            for (n, p) in data.slices.playing.iter().enumerate() {
                if data.library.shown_entry_for(p.host, p.app_id).is_none() {
                    index.copies.insert((p.host, p.app_id), index.slots.len());
                    // A hidden game can still supply its artwork. The session can also
                    // outlive the installation, in which case the title stands in for it.
                    let hidden = data.library.hidden().iter().position(|entry| {
                        entry
                            .copies
                            .iter()
                            .any(|c| (c.host, c.app_id) == (p.host, p.app_id))
                    });
                    index.push(
                        format!("continue:{}:{}", p.host, p.app_id),
                        Slot::Playing { session: n, hidden },
                    );
                }
            }
            if let Some(row) = rows.rows.first() {
                let entries = data.library.shown();
                for running in [true, false] {
                    for &n in &row.game_indices {
                        let entry = &entries[n];
                        if entry.running() != running {
                            continue;
                        }
                        for copy in &entry.copies {
                            index
                                .copies
                                .insert((copy.host, copy.app_id), index.slots.len());
                        }
                        index.push(format!("{}:game:{}", row.key, entry.key), Slot::Library(n));
                    }
                }
            }
        }
        let index = Rc::new(index);
        *cached = Some(index.clone());
        index
    }

    fn push(&mut self, key: String, slot: Slot) {
        self.keys.insert(Id::unique(key.as_str()), self.slots.len());
        self.slots.push((key, slot));
    }

    pub(super) fn named(&self, hero: &Hero) -> Option<usize> {
        self.copies.get(&(hero.host, hero.app)).copied()
    }

    fn item<'a>(&self, data: &'a HomeData, n: usize) -> CoverItem<'a> {
        let (key, slot) = &self.slots[n];
        match *slot {
            Slot::Library(i) => CoverItem::of(&data.library.shown()[i], key.clone()),
            Slot::Star(i) => CoverItem::starred(&data.slices.starred[i], &data.library),
            Slot::Playing { session, hidden } => {
                let p = &data.slices.playing[session];
                let entry = hidden.map(|i| &data.library.hidden()[i]);
                CoverItem {
                    host: p.host,
                    app: p.app_id,
                    title: &p.title,
                    entry,
                    this_copy: true,
                    badge: match p.playing {
                        console::Playing::Running => Badge::Running,
                        console::Playing::Suspended => Badge::Suspended,
                    },
                    key: key.clone(),
                    game: entry.map_or_else(|| key.clone(), |e| e.key.clone()),
                    star: None,
                }
            }
        }
    }
}

pub(in crate::ui::home) enum Items<'a> {
    Shelf(&'a [CoverItem<'a>]),
    Strip(&'a Index, &'a HomeData),
}

impl Items<'_> {
    pub(in crate::ui::home) fn len(&self) -> usize {
        match self {
            Self::Shelf(items) => items.len(),
            Self::Strip(index, _) => index.slots.len(),
        }
    }

    pub(in crate::ui::home) fn key(&self, n: usize) -> &str {
        match self {
            Self::Shelf(items) => &items[n].key,
            Self::Strip(index, _) => &index.slots[n].0,
        }
    }

    pub(in crate::ui::home) fn position(&self, key: &str) -> Option<usize> {
        match self {
            Self::Shelf(items) => items.iter().position(|item| item.key == key),
            Self::Strip(index, _) => index.keys.get(&Id::unique(key)).copied(),
        }
    }

    pub(in crate::ui::home) fn draw<T>(
        &self,
        n: usize,
        draw: impl FnOnce(&CoverItem<'_>) -> T,
    ) -> T {
        match self {
            Self::Shelf(items) => draw(&items[n]),
            Self::Strip(index, data) => draw(&index.item(data, n)),
        }
    }
}

#[cfg(test)]
impl Launcher {
    pub(in crate::ui) fn strip_projection(&self) -> (usize, usize) {
        let index = self.walk.strip.as_ref().unwrap();
        (index.slots.len(), Rc::as_ptr(index) as usize)
    }
}
