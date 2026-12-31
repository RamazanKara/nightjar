//! What a node remembers of the DHT between lookups, and when it may ask it again. No IO.
//!
//! A home router keeps an entry, and behind many providers one of a home's few hundred or
//! thousand ports, for every address a datagram goes to, for minutes. So a lookup starts at the
//! nodes that answered closest to its key before, and one that was made lately asks those
//! again, which the router still knows. Nodes that keep silent are left alone for a while,
//! a service that runs for days starts lookups of new keys one after another, and while nobody
//! answers it hardly asks at all.

use crate::{
    Millis,
    dht::{Id, Lookup, Node, closer},
};
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
};

/// Nodes that answered, kept to start later lookups from: enough for some dozen devices' keys.
const KEPT_NODES: usize = 512;
/// How many of them a lookup starts with, the closest to its key first.
const SEEDS: usize = 32;
/// A node that did not answer while others did is not asked again for this long. For one that
/// answered before that takes two lookups, one after the other: once, the connection may have
/// been gone for a moment, and the nodes closest to a key, asked first, keep its record.
const FAILED_FOR: Millis = 5 * 60_000;
const KEPT_FAILED: usize = 1024;
/// A key looked up this lately costs the router nothing new: it keeps an entry that long.
const FAMILIAR_FOR: Millis = 2 * 60_000;
/// About how many new addresses the first lookup of a key asks. What it did ask counts once it
/// ends.
const LOOKUP_COST: u64 = 16;
/// How many new addresses may come at once: enough for the first lookups of ten devices, whose
/// addresses the router has to hold in the end anyway,
const BURST: u64 = 16 * LOOKUP_COST;
/// and how many a second after that. However many keys there are, a router that keeps each for
/// two minutes never holds more than some seven hundred ports for them.
const PER_SECOND: u64 = 4;
/// What a look for a device leaves for a publication, or the other way round, whichever has to
/// wait.
pub(crate) const SPARE: u64 = LOOKUP_COST;
/// While nobody answers, lookups wait this long at first, then twice as long each time,
const QUIET_MIN: Millis = 5_000;
/// up to this: once the internet is back a device is still found in time ([`crate::host`]).
pub(crate) const QUIET_MAX: Millis = 20_000;
/// A lookup nobody answers gives up after this many queries,
const UNANSWERED: usize = 12;
/// and after this many while the last ones went unanswered too.
const UNANSWERED_QUIET: usize = 4;

struct Known {
    node: Node,
    answered: Millis,
}

struct Failed {
    at: Millis,
    twice: bool,
}

/// Nobody answered the last lookup.
struct Quiet {
    next: Millis,
    wait: Millis,
}

#[derive(Default)]
pub(crate) struct Directory {
    known: Vec<Known>,
    failed: HashMap<SocketAddr, Failed>,
    /// The keys whose closest nodes answered, and when.
    familiar: HashMap<Id, Millis>,
    quiet: Option<Quiet>,
    /// New addresses asked and not yet made up for by time, in thousandths, as of `at`.
    spent: u64,
    at: Millis,
    /// The keys whose lookups count as [`LOOKUP_COST`] in that so far.
    estimated: HashSet<Id>,
}

impl Directory {
    /// Sets out towards `target`, from the nodes known and then the `bootstrap` addresses.
    pub(crate) fn lookup(&self, target: Id, bootstrap: &[SocketAddr], now: Millis) -> Lookup {
        let mut known: Vec<&Known> = self.known.iter().collect();
        known.sort_by(|a, b| closer(&target, &a.node.id, &b.node.id));
        let avoid: HashSet<SocketAddr> = self
            .failed
            .iter()
            .filter(|(_, failed)| failed.twice && now.saturating_sub(failed.at) < FAILED_FOR)
            .map(|(address, _)| *address)
            .collect();
        // Any node will do to learn that the internet is back: two of them, and the bootstrap.
        let (seeds, unanswered) = match self.quiet {
            None => (SEEDS, UNANSWERED),
            Some(_) => (UNANSWERED_QUIET / 2, UNANSWERED_QUIET),
        };
        let nodes = known.iter().take(seeds).map(|known| known.node);
        let mut lookup = Lookup::from_nodes(target, nodes, bootstrap, avoid, unanswered);
        lookup.began = now;
        lookup
    }

    /// Learns from a lookup that ended, whether by itself or because it was `cancelled`.
    pub(crate) fn learn(&mut self, lookup: &mut Lookup, cancelled: bool, now: Millis) {
        if self.estimated.remove(lookup.target()) {
            let counted = self.spent.saturating_sub(LOOKUP_COST * 1_000);
            self.spent = counted + lookup.asked() as u64 * 1_000;
        }
        let answered = lookup.answered();
        if answered.is_empty() {
            // That may be the connection or the nodes: others get their turn next time.
            let failed: Vec<SocketAddr> = lookup.failed().map(|(address, _)| address).collect();
            self.known
                .retain(|known| !failed.contains(&known.node.address));
            if cancelled || lookup.asked() == 0 {
                return;
            }
            // Those that failed just before may have done so for the same reason.
            self.failed.retain(|_, failed| failed.twice);
            if self.quiet.is_none() {
                self.quiet = Some(Quiet {
                    next: now + QUIET_MIN,
                    wait: 2 * QUIET_MIN,
                });
            }
            return;
        }
        self.failed
            .retain(|_, failed| now.saturating_sub(failed.at) < FAILED_FOR);
        for (address, answered_before) in lookup.failed() {
            let first = self.failed.entry(address).or_insert(Failed {
                at: now,
                twice: false,
            });
            // Lookups that run at once fail at the same moment of the connection.
            if !answered_before || first.at <= lookup.began {
                *first = Failed {
                    at: now,
                    twice: true,
                };
                self.known.retain(|known| known.node.address != address);
            }
        }
        for node in answered {
            self.failed.remove(&node.address);
            self.known
                .retain(|known| known.node.address != node.address && known.node.id != node.id);
            self.known.push(Known {
                node,
                answered: now,
            });
        }
        self.known.sort_by_key(|known| known.answered);
        let excess = self.known.len().saturating_sub(KEPT_NODES);
        self.known.drain(..excess);
        if self.failed.len() > KEPT_FAILED {
            self.failed.clear();
        }
        self.familiar
            .retain(|_, at| now.saturating_sub(*at) < FAMILIAR_FOR);
        if !cancelled && lookup.done() {
            self.familiar.insert(*lookup.target(), now);
        }
    }

    /// Somebody on the internet answered.
    pub(crate) fn heard(&mut self) {
        self.quiet = None;
    }

    pub(crate) fn is_quiet(&self) -> bool {
        self.quiet.is_some()
    }

    /// Whether a service may look `targets` up now, leaving `spare` new addresses to others;
    /// it then has to.
    pub(crate) fn may_ask(&mut self, targets: &[Id], spare: u64, now: Millis) -> bool {
        if let Some(quiet) = &mut self.quiet {
            if now < quiet.next {
                return false;
            }
            quiet.next = now + quiet.wait;
            quiet.wait = (2 * quiet.wait).min(QUIET_MAX);
            return true;
        }
        self.spent = self
            .spent
            .saturating_sub(now.saturating_sub(self.at) * PER_SECOND);
        self.at = now;
        let familiar = |target: &&Id| {
            let at = self.familiar.get(*target);
            at.is_some_and(|at| now.saturating_sub(*at) < FAMILIAR_FOR)
        };
        let new: Vec<Id> = targets.iter().filter(|t| !familiar(t)).copied().collect();
        let cost = new.len() as u64 * LOOKUP_COST;
        if cost > 0 && self.spent + (cost + spare) * 1_000 > BURST * 1_000 {
            return false;
        }
        self.spent += cost * 1_000;
        self.estimated.extend(new);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dht::Reply;

    fn node(byte: u8) -> Node {
        Node {
            id: [byte; 20],
            address: SocketAddr::from(([11, 0, 0, byte], 4222)),
        }
    }

    /// Runs a lookup of `target` in which `alive` nodes answer; the addresses it asked.
    fn run(directory: &mut Directory, target: Id, alive: &[u8], now: Millis) -> Vec<SocketAddr> {
        let bootstrap = [node(200).address];
        let mut lookup = directory.lookup(target, &bootstrap, now);
        let mut asked = Vec::new();
        let mut time = now;
        while !lookup.done() {
            for (to, tid) in lookup.poll(time) {
                asked.push(to);
                let Some(&byte) = alive.iter().find(|&&byte| node(byte).address == to) else {
                    continue;
                };
                directory.heard();
                let reply = Reply {
                    id: Some(node(byte).id),
                    nodes: (1..=12).map(node).collect(),
                    ..Reply::default()
                };
                assert!(lookup.on_reply(tid, to, &reply));
            }
            time += 500;
        }
        directory.learn(&mut lookup, false, time);
        asked
    }

    #[test]
    fn a_second_lookup_asks_only_the_nodes_that_answered_the_first() {
        let alive = [1, 2, 3, 5, 6, 7, 9, 10, 11, 12, 200];
        let mut directory = Directory::default();
        let first = run(&mut directory, [0; 20], &alive, 0);
        assert!(first.contains(&node(4).address), "{first:?}");
        let second = run(&mut directory, [0; 20], &alive, 10_000);
        let closest: Vec<SocketAddr> = [1, 2, 3, 5, 6, 7, 9, 10].map(|n| node(n).address).into();
        assert_eq!(second.len(), closest.len(), "{second:?}");
        assert!(closest.iter().all(|address| second.contains(address)));
        // The one that did not answer gets another chance later.
        let later = run(&mut directory, [0; 20], &alive, FAILED_FOR + 60_000);
        assert!(later.contains(&node(4).address), "{later:?}");
    }

    #[test]
    fn a_node_that_answered_before_is_left_alone_once_it_failed_twice() {
        let all: Vec<u8> = (1..=12).chain([200]).collect();
        let but_3: Vec<u8> = all.iter().copied().filter(|&byte| byte != 3).collect();
        let mut directory = Directory::default();
        let mut asks_3 =
            |alive: &[u8], now| run(&mut directory, [0; 20], alive, now).contains(&node(3).address);
        assert!(asks_3(&all, 0));
        // One packet got lost.
        assert!(asks_3(&but_3, 10_000));
        assert!(asks_3(&all, 20_000));
        // It is gone.
        assert!(asks_3(&but_3, 30_000));
        assert!(asks_3(&but_3, 40_000));
        assert!(!asks_3(&but_3, 50_000));
    }

    /// The nodes closest to a key keep its record: those must not be left alone because the
    /// connection was gone for a moment, in however many lookups at once or one after the other.
    #[test]
    fn a_connection_that_drops_out_loses_no_nodes() {
        let all: Vec<u8> = (1..=12).chain([200]).collect();
        let far = &all[8..];
        let mut directory = Directory::default();
        run(&mut directory, [0; 20], &all, 0);
        // Three lookups at once, whose first eight nodes time out until the others answer, twice.
        let bootstrap = [node(200).address];
        for began in [10_000, 20_000] {
            let mut lookups: Vec<Lookup> = (0..3)
                .map(|_| directory.lookup([0; 20], &bootstrap, began))
                .collect();
            for lookup in &mut lookups {
                let mut time = began;
                while !lookup.done() {
                    for (to, tid) in lookup.poll(time) {
                        if let Some(&byte) = far.iter().find(|&&byte| node(byte).address == to) {
                            let id = Some(node(byte).id);
                            assert!(lookup.on_reply(
                                tid,
                                to,
                                &Reply {
                                    id,
                                    ..Reply::default()
                                }
                            ));
                        }
                    }
                    time += 500;
                }
                assert!(lookup.interrupted());
                directory.learn(lookup, false, time);
            }
        }
        let next = run(&mut directory, [0; 20], &all, 30_000);
        let closest = (1..=8).map(|byte| node(byte).address);
        assert!(closest.clone().all(|to| next.contains(&to)), "{next:?}");
        assert_eq!(next.len(), closest.count(), "{next:?}");
    }

    #[test]
    fn new_keys_are_looked_up_a_few_at_once_and_known_ones_always() {
        let mut directory = Directory::default();
        run(&mut directory, [0; 20], &[1, 2, 200], 0);
        let now = 10_000;
        let started = (1..=20)
            .filter(|&key| directory.may_ask(&[[key; 20]], 0, now))
            .count() as u64;
        assert_eq!(started, BURST / LOOKUP_COST);
        assert!(directory.may_ask(&[[0; 20]], 0, now));
        assert!(!directory.may_ask(&[[0; 20], [99; 20]], 0, now));
        // The one that waits leaves room for the other.
        let later = now + LOOKUP_COST * 1_000 / PER_SECOND;
        assert!(!directory.may_ask(&[[99; 20]], SPARE, later));
        assert!(directory.may_ask(&[[99; 20]], 0, later));
    }

    #[test]
    fn while_nobody_answers_few_are_asked_and_ever_less_often() {
        let mut directory = Directory::default();
        run(&mut directory, [0; 20], &[1, 2, 3, 5, 6, 200], 0);
        let mut now = 10_000;
        assert!(run(&mut directory, [0; 20], &[], now).len() <= UNANSWERED);
        assert!(directory.is_quiet());
        let mut waits = Vec::new();
        let mut last = now;
        while waits.len() < 5 {
            now += 500;
            if directory.may_ask(&[[0; 20]], 0, now) {
                assert!(!directory.may_ask(&[[1; 20]], 0, now), "one at a time");
                assert!(run(&mut directory, [0; 20], &[], now).len() <= UNANSWERED_QUIET);
                waits.push(now - last);
                last = now;
            }
        }
        assert!(waits.is_sorted(), "{waits:?}");
        assert_eq!(waits.last(), Some(&QUIET_MAX));
        // Any answer ends it.
        run(&mut directory, [0; 20], &[200], now);
        assert!(!directory.is_quiet());
        assert!(directory.may_ask(&[[0; 20]], 0, now));
        assert!(directory.may_ask(&[[1; 20]], 0, now));
    }
}
