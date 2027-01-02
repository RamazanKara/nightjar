//! "Your games": what was played last, then the favourites, then what else was played, in one row with each game once.
use super::*;
use std::collections::{HashMap, HashSet};

/// How many of the games played last stand before the favourites.
const LAST_PLAYED: usize = 3;

/// One row of `played`, the last one first, and the favourites, those played last first. `at` tells when a game was played.
pub(super) fn one_row<'a>(
    played: Vec<CoverItem<'a>>,
    mut starred: Vec<CoverItem<'a>>,
    at: impl Fn(&CoverItem<'a>) -> Option<u64>,
) -> Vec<CoverItem<'a>> {
    starred.sort_by_cached_key(|item| std::cmp::Reverse(at(item)));
    let mut stars = HashMap::new();
    for item in &mut starred {
        stars.entry(item.game.clone()).or_insert(item.star);
        // A game keeps its focus key when its star comes or goes.
        item.key = format!("recent:{}:{}", item.host, item.app);
    }
    let mut there = HashSet::new();
    let mut last: Vec<_> = played
        .into_iter()
        .filter(|item| there.insert(item.game.clone()))
        .collect();
    let others = last.split_off(last.len().min(LAST_PLAYED));
    let mut there: HashSet<_> = last.iter().map(|item| item.game.clone()).collect();
    let more = starred.into_iter().chain(others);
    last.extend(more.filter(|item| there.insert(item.game.clone())));
    for item in &mut last {
        item.star = stars.get(&item.game).copied().flatten();
    }
    last
}

/// Where the focus on card `key` goes as the row changes from `was` to `now`, both as focus keys with their games: it stays
/// with its game, else it goes to the next one that is still there, else to the one before. None for a card of no such row.
fn stays(was: &[(String, String)], now: &[(String, String)], key: &str) -> Option<String> {
    let at = was.iter().position(|(card, _)| card == key)?;
    let (before, after) = was.split_at(at);
    after
        .iter()
        .chain(before.iter().rev())
        .find_map(|(_, game)| now.iter().find(|(_, other)| other == game))
        .map(|(card, _)| card.clone())
}

impl Launcher {
    /// A game that got or lost its star, or was played, has moved in the row or left it: the focus goes with it.
    pub(super) fn keep_row_focus(&mut self, ui: &Ui, row: &mut [CoverItem<'_>]) {
        let stars = row.iter().filter(|item| item.star.is_some()).count();
        let toggled = std::mem::replace(&mut self.walk.stars, stars) != stars;
        let old = &self.walk.yours;
        if old.len() == row.len() {
            if old
                .iter()
                .zip(row.iter())
                .all(|((key, game), item)| *key == item.key && *game == item.game)
            {
                return;
            }
            // A recency update from a PC must not move cards under a player walking the row.
            // Apply the new order on leaving it. A star change or a new running game takes effect at once.
            if !toggled && let Some(key) = self.walk.at(&self.focused_key) {
                let rank: HashMap<_, _> = old
                    .iter()
                    .enumerate()
                    .map(|(i, (k, _))| (k.as_str(), i))
                    .collect();
                if rank.contains_key(key)
                    && row.iter().all(|item| rank.contains_key(item.key.as_str()))
                {
                    row.sort_by_key(|item| rank[item.key.as_str()]);
                    return;
                }
            }
        }
        let now: Vec<_> = row
            .iter()
            .map(|item| (item.key.clone(), item.game.clone()))
            .collect();
        let was = std::mem::replace(&mut self.walk.yours, now);
        let now = &self.walk.yours;
        let moved = |key: &Option<String>| stays(&was, now, key.as_deref()?);
        let (focused, came) = (moved(&self.focused_key), moved(&self.walk.came));
        let sent = moved(&self.walk.sent);
        let restored = moved(&self.restore_key);
        let pressed = moved(&self.pressed.from);
        if restored.is_some() {
            self.restore_key = restored;
        } else if self.restore_key.is_none() && ui.memory(|m| m.focused().is_some()) {
            self.restore_key = sent.or_else(|| focused.clone());
        }
        if focused.is_some() {
            self.focused_key = focused;
        }
        self.pressed.from = pressed;
        if came.is_some() {
            self.walk.came = came;
        }
    }
}
