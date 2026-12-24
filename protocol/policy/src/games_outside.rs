//! Games outside the app: in the device's own search, on its home screen and under the app's icon.
//!
//! Names of games leave the app only while the player's switch is on and no PIN lock is
//! ([`allowed`]). This says which games a search of the system finds, typed or spoken ([`find`]),
//! and which few were played last ([`last_played`]). What a press on one does is `play_link`'s, or
//! the shortcut's own.

use serde::Deserialize;

/// How many of the games played last stand under the app's icon. Google asks for four entries at
/// most, and one PC has a place there too.
pub const ICON_GAMES: usize = 3;
/// How many stand in the TV's "Continue playing" channel.
pub const CHANNEL_GAMES: usize = 5;

/// Whether names of games may show outside the app. A PIN lock of any kind says no: whoever set
/// one does not want others to see what is played here.
pub fn allowed(wanted: bool, pin_lock: bool) -> bool {
    wanted && !pin_lock
}

/// A game this device knows, on one PC.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Known {
    pub pc: String,
    /// The PC's lasting id of the game, empty when it gives none.
    #[serde(default)]
    pub id: String,
    /// The game's number in the PC's list.
    #[serde(default)]
    pub number: i64,
    #[serde(default)]
    pub title: String,
}

impl Known {
    fn is(&self, other: &Self) -> bool {
        self.pc == other.pc
            && if self.id.is_empty() || other.id.is_empty() {
                self.number != 0 && self.number == other.number
            } else {
                self.id.eq_ignore_ascii_case(&other.id)
            }
    }
}

/// The places in `recents` (newest first) of the first `limit` games still to be found in `known`.
/// `known` has no hidden game and none of a PC that is gone. A PC in `unread` has no saved list
/// yet, so its games are taken as they are.
pub fn last_played(
    recents: &[Known],
    known: &[Known],
    unread: &[String],
    limit: usize,
) -> Vec<usize> {
    recents
        .iter()
        .enumerate()
        .filter(|(at, recent)| {
            !recent.title.trim().is_empty()
                && !recents[..*at].iter().any(|earlier| earlier.is(recent))
                && (unread.contains(&recent.pc) || known.iter().any(|game| game.is(recent)))
        })
        .map(|(at, _)| at)
        .take(limit)
        .collect()
}

/// "Play" in the app's languages, as the first word of a spoken search.
const PLAY: &[&str] = &[
    "play",
    "start",
    "launch",
    "open",
    "resume",
    "continue",
    "spiele",
    "spiel",
    "starte",
    "offne",
    "joue",
    "jouer",
    "lance",
    "lancer",
    "ouvre",
    "juega",
    "jugar",
    "inicia",
    "iniciar",
    "abre",
    "abrir",
    "gioca",
    "giocare",
    "avvia",
    "apri",
    "jogar",
    "jogue",
    "zagraj",
    "graj",
    "uruchom",
    "играть",
    "играи",
    "запусти",
    "открои",
    "грати",
    "запустити",
    "відкрии",
    "oyna",
    "baslat",
    "choi",
];
/// What may stand between that word and the game.
const LINK_WORDS: &[&str] = &["a", "al", "to", "the", "w", "в", "у"];

/// The places in `titles` that a search of the system finds, best first: titles that begin with the
/// words, then those with the words at the start of any of theirs; the order of `titles` decides
/// between equals. A spoken sentence ("play Hades on my PC") finds the game it names.
///
/// Stricter than the app's own search, which also finds letters inside a word: here the hits stand
/// between films and apps, for words that were often not about a game at all.
pub fn find(titles: &[&str], query: &str, limit: usize) -> Vec<usize> {
    let wanted = Words::of(query);
    if wanted.words.is_empty() {
        return Vec::new();
    }
    let titles: Vec<Words> = titles.iter().map(|title| Words::of(title)).collect();
    let mut hits = matching(&titles, &wanted.words);
    if hits.is_empty() {
        let spoken = wanted.after_play();
        if spoken.len() < wanted.words.len() && !spoken.is_empty() {
            hits = matching(&titles, spoken);
        }
    }
    if hits.is_empty() {
        // The longest name first: "play Portal 2" is not about Portal.
        let mut named: Vec<(usize, usize)> = titles
            .iter()
            .enumerate()
            .filter_map(|(at, title)| Some((at, title.named_in(&wanted)?)))
            .collect();
        named.sort_by_key(|(_, length)| std::cmp::Reverse(*length));
        hits = named.into_iter().map(|(at, _)| at).collect();
    }
    hits.truncate(limit);
    hits
}

fn matching(titles: &[Words], wanted: &[String]) -> Vec<usize> {
    let mut hits: Vec<(u8, usize)> = titles
        .iter()
        .enumerate()
        .filter_map(|(at, title)| Some((title.rank(wanted)?, at)))
        .collect();
    hits.sort_unstable();
    hits.into_iter().map(|(_, at)| at).collect()
}

/// `text` as it is compared: its words in lower case, without accents and punctuation, one space between them.
pub(crate) fn comparable(text: &str) -> String {
    Words::of(text).words.join(" ")
}

/// A text cut into words that can be compared: lower case, without accents and punctuation.
struct Words {
    words: Vec<String>,
    /// How many words come before the subtitle ("The Witcher 3: Wild Hunt").
    main: usize,
}

impl Words {
    fn of(text: &str) -> Self {
        let mut words: Vec<String> = Vec::new();
        let mut word = String::new();
        let mut main = None;
        for c in text.chars().take(MAX_TEXT) {
            // "Baldur's" and "Baldurs" are one word, however the sentence was written down.
            if matches!(c, '\'' | '’' | '‘' | '`' | '™' | '®' | '©') || is_mark(c) {
                continue;
            }
            if c.is_alphanumeric() {
                word.extend(c.to_lowercase().filter(|c| !is_mark(*c)).flat_map(plain));
                continue;
            }
            if !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
            if matches!(c, ':' | '–' | '—') && main.is_none() && !words.is_empty() {
                main = Some(words.len());
            }
        }
        if !word.is_empty() {
            words.push(word);
        }
        Self {
            main: main.unwrap_or(words.len()),
            words,
        }
    }

    /// How well the title fits: 0 when it begins with `wanted`, 1 when each of them begins a word.
    fn rank(&self, wanted: &[String]) -> Option<u8> {
        let fits = |have: &[String]| {
            wanted.len() <= have.len() && wanted.iter().zip(have).all(|(w, h)| begins(h, w))
        };
        if fits(&self.words)
            || self.words.first().is_some_and(|w| w == "the") && fits(&self.words[1..])
        {
            return Some(0);
        }
        wanted
            .iter()
            .all(|w| {
                self.words
                    .iter()
                    .any(|h| begins(h, w) || unspaced(w) && h.contains(w.as_str()))
            })
            .then_some(1)
    }

    /// What a spoken search asks for, without the "play" in front.
    fn after_play(&self) -> &[String] {
        let mut rest = self.words.as_slice();
        if rest.first().is_some_and(|w| PLAY.contains(&w.as_str())) {
            rest = &rest[1..];
            if rest.len() > 1 && LINK_WORDS.contains(&rest[0].as_str()) {
                rest = &rest[1..];
            }
        }
        rest
    }

    /// How long the part of this title is that `sentence` has word for word: the whole title or
    /// the part before its subtitle, either without "The".
    fn named_in(&self, sentence: &Self) -> Option<usize> {
        let letters = |words: &[String]| words.iter().map(|w| w.chars().count()).sum::<usize>();
        let whole = &self.words[..];
        let main = &self.words[..self.main];
        [whole, main]
            .into_iter()
            .map(|name| match name {
                [the, rest @ ..] if the == "the" && !rest.is_empty() => rest,
                name => name,
            })
            .find(|name| {
                let long = letters(name);
                let run = !name.is_empty()
                    && sentence
                        .words
                        .windows(name.len())
                        .any(|have| have.iter().zip(name.iter()).all(|(h, n)| same(h, n)));
                // Written without spaces, the whole sentence is one word.
                let inside = name.iter().any(|w| unspaced(w))
                    && sentence.words.concat().contains(&name.concat());
                run && long >= 3 || inside && long >= 2
            })
            .map(letters)
    }
}

/// More than any title or spoken search has.
const MAX_TEXT: usize = 200;

/// Accents that stand on their own (U+0300 to U+036F).
fn is_mark(c: char) -> bool {
    ('\u{300}'..='\u{36f}').contains(&c)
}

/// A lower-case letter without its accent, for the letters of the app's languages.
fn plain(c: char) -> impl Iterator<Item = char> {
    let (first, second) = match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' | 'ạ' | 'ả' | 'ấ' | 'ầ' | 'ẩ' | 'ẫ'
        | 'ậ' | 'ắ' | 'ằ' | 'ẳ' | 'ẵ' | 'ặ' => ('a', None),
        'ç' | 'ć' | 'č' => ('c', None),
        'ď' | 'đ' => ('d', None),
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' | 'ě' | 'ẹ' | 'ẻ' | 'ẽ' | 'ế' | 'ề' | 'ể' | 'ễ' | 'ệ' => {
            ('e', None)
        }
        'ğ' => ('g', None),
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ı' | 'ị' | 'ỉ' | 'ĩ' => ('i', None),
        'ł' => ('l', None),
        'ñ' | 'ń' | 'ň' => ('n', None),
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' | 'ơ' | 'ọ' | 'ỏ' | 'ố' | 'ồ' | 'ổ' | 'ỗ'
        | 'ộ' | 'ớ' | 'ờ' | 'ở' | 'ỡ' | 'ợ' => ('o', None),
        'ř' => ('r', None),
        'ś' | 'š' | 'ş' => ('s', None),
        'ß' => ('s', Some('s')),
        'ť' => ('t', None),
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' | 'ư' | 'ụ' | 'ủ' | 'ũ' | 'ứ' | 'ừ' | 'ử' | 'ữ'
        | 'ự' => ('u', None),
        'ý' | 'ÿ' | 'ỳ' | 'ỵ' | 'ỷ' | 'ỹ' => ('y', None),
        'ź' | 'ż' | 'ž' => ('z', None),
        'æ' => ('a', Some('e')),
        'œ' => ('o', Some('e')),
        'ё' => ('е', None),
        'й' => ('и', None),
        c => (c, None),
    };
    std::iter::once(first).chain(second)
}

/// Whether the word is of a script written without spaces, where a name starts anywhere.
fn unspaced(word: &str) -> bool {
    word.chars().any(|c| {
        matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}')
    })
}

fn begins(have: &str, wanted: &str) -> bool {
    have.starts_with(wanted) || number(have).is_some_and(|n| number(wanted) == Some(n))
}

fn same(have: &str, wanted: &str) -> bool {
    have == wanted || number(have).is_some_and(|n| number(wanted) == Some(n))
}

/// The number a word is, in digits or as titles write it: speech writes "Final Fantasy 7".
fn number(word: &str) -> Option<u32> {
    const ROMAN: [&str; 20] = [
        "i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x", "xi", "xii", "xiii", "xiv",
        "xv", "xvi", "xvii", "xviii", "xix", "xx",
    ];
    word.parse().ok().or_else(|| {
        ROMAN
            .iter()
            .position(|roman| *roman == word)
            .map(|at| at as u32 + 1)
    })
}

/// The one JSON call Android's app reaches this through.
pub mod json {
    use super::*;
    use serde_json::{Value, json};

    #[derive(Deserialize)]
    #[serde(tag = "op", rename_all = "snake_case")]
    enum Request {
        Allowed {
            wanted: bool,
            pin_lock: bool,
        },
        Find {
            titles: Vec<String>,
            query: String,
            limit: usize,
        },
        LastPlayed {
            recents: Vec<Known>,
            known: Vec<Known>,
            unread: Vec<String>,
            place: Place,
        },
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Place {
        Icon,
        Channel,
    }

    /// `{"ok": …}`. A request that cannot be read shows nothing: null.
    pub fn call(request: &str) -> String {
        let ok = match serde_json::from_str(request) {
            Ok(Request::Allowed { wanted, pin_lock }) => json!(allowed(wanted, pin_lock)),
            Ok(Request::Find {
                titles,
                query,
                limit,
            }) => {
                let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
                json!(find(&titles, &query, limit))
            }
            Ok(Request::LastPlayed {
                recents,
                known,
                unread,
                place,
            }) => {
                let limit = match place {
                    Place::Icon => ICON_GAMES,
                    Place::Channel => CHANNEL_GAMES,
                };
                json!(last_played(&recents, &known, &unread, limit))
            }
            Err(_) => Value::Null,
        };
        json!({ "ok": ok }).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TITLES: &[&str] = &[
        "Hades",
        "Hades II",
        "The Witcher 3: Wild Hunt",
        "Portal",
        "Portal 2",
        "Baldur's Gate 3",
        "FINAL FANTASY VII REMAKE",
        "Pokémon Showdown",
        "ハデス",
        "Resident Evil 4",
        "Desktop",
        "It",
    ];

    fn found(query: &str) -> Vec<&'static str> {
        find(TITLES, query, 10)
            .into_iter()
            .map(|at| TITLES[at])
            .collect()
    }

    #[test]
    fn a_pin_lock_wins_over_the_switch() {
        assert!(allowed(true, false));
        assert!(!allowed(true, true));
        assert!(!allowed(false, false));
        assert!(!allowed(false, true));
    }

    #[test]
    fn typing_finds_titles_by_the_start_of_their_words() {
        assert_eq!(found("had"), ["Hades", "Hades II"]);
        assert_eq!(found("witcher"), ["The Witcher 3: Wild Hunt"]);
        assert_eq!(found("wild wit"), ["The Witcher 3: Wild Hunt"]);
        assert_eq!(found("pokemon"), ["Pokémon Showdown"]);
        assert_eq!(found("baldurs gate"), ["Baldur's Gate 3"]);
        assert_eq!(found("Baldur’s Gate"), ["Baldur's Gate 3"]);
        assert_eq!(found("ハデ"), ["ハデス"]);
        // Letters inside a word are no hit here.
        assert!(found("ades").is_empty());
        assert!(found("").is_empty());
        assert!(found(" ?! ").is_empty());
    }

    #[test]
    fn a_title_that_begins_with_the_words_comes_first() {
        let titles = ["Super Hades", "Hades"];
        assert_eq!(find(&titles, "hades", 10), [1, 0]);
        assert_eq!(find(&titles, "hades", 1), [1]);
        assert!(find(&titles, "hades", 0).is_empty());
    }

    #[test]
    fn a_spoken_sentence_finds_the_game_it_names() {
        assert_eq!(found("play hades"), ["Hades", "Hades II"]);
        assert_eq!(found("Play Hades on my PC"), ["Hades"]);
        assert_eq!(found("Spiele Hades auf Nightjar"), ["Hades"]);
        assert_eq!(found("jouer à Hades"), ["Hades", "Hades II"]);
        assert_eq!(found("Hades oyna"), ["Hades"]);
        assert_eq!(found("ハデスをプレイ"), ["ハデス"]);
        assert_eq!(found("play the witcher 3"), ["The Witcher 3: Wild Hunt"]);
        assert_eq!(found("play the witcher three times"), Vec::<&str>::new());
        assert_eq!(found("play resident evil"), ["Resident Evil 4"]);
        assert_eq!(found("play portal 2 on nightjar"), ["Portal 2", "Portal"]);
    }

    #[test]
    fn numbers_are_found_however_they_are_written() {
        assert_eq!(found("final fantasy 7"), ["FINAL FANTASY VII REMAKE"]);
        assert_eq!(found("hades 2"), ["Hades II"]);
        assert_eq!(found("portal ii"), ["Portal 2"]);
    }

    #[test]
    fn a_search_about_something_else_finds_nothing() {
        for query in [
            "weather tomorrow",
            "is it raining",
            "gate",
            "a film with it",
        ] {
            let hits = found(query);
            assert!(hits.is_empty() || query == "gate", "{query} found {hits:?}");
        }
    }

    #[test]
    fn long_and_odd_texts_are_no_trouble() {
        let long = "play ".repeat(10_000);
        assert!(find(TITLES, &long, 10).is_empty());
        assert!(find(&["", ":", "–", "\u{301}", "™"], "the", 10).is_empty());
        assert!(find(&["The", "the the"], "play the", 10).len() <= 2);
    }

    fn game(pc: &str, id: &str, number: i64, title: &str) -> Known {
        Known {
            pc: pc.into(),
            id: id.into(),
            number,
            title: title.into(),
        }
    }

    #[test]
    fn hidden_and_removed_games_do_not_come_back_as_last_played() {
        let recents = [
            game("desk", "A", 1, "Hidden"),
            game("desk", "B", 2, "Hades"),
            game("old", "", 7, "By number"),
            game("new", "C", 3, "Its list is not read yet"),
            game("gone", "D", 4, "The PC was removed"),
            game("desk", "b", 9, "Hades, renumbered"),
            game("desk", "E", 5, " "),
        ];
        let known = [
            game("desk", "b", 22, "Hades"),
            game("old", "", 7, "By number"),
            game("desk", "E", 5, "Nameless"),
        ];
        let unread = ["new".to_owned()];
        assert_eq!(last_played(&recents, &known, &unread, 9), [1, 2, 3]);
        assert_eq!(last_played(&recents, &known, &unread, 2), [1, 2]);
    }

    #[test]
    fn a_number_of_nothing_is_no_game() {
        let recents = [game("desk", "", 0, "Unnumbered")];
        assert!(last_played(&recents, &[game("desk", "", 0, "Other")], &[], 3).is_empty());
    }

    #[test]
    fn the_call_answers_what_the_app_asks() {
        assert_eq!(
            json::call(r#"{"op":"allowed","wanted":true,"pin_lock":true}"#),
            r#"{"ok":false}"#
        );
        assert_eq!(
            json::call(
                r#"{"op":"find","titles":["Portal","Hades"],"query":"play hades","limit":5}"#
            ),
            r#"{"ok":[1]}"#
        );
        assert_eq!(
            json::call(
                r#"{"op":"last_played","place":"icon","unread":[],
                    "recents":[{"pc":"p","id":"x","number":1,"title":"Hades"}],
                    "known":[{"pc":"p","id":"X"}]}"#
            ),
            r#"{"ok":[0]}"#
        );
        assert_eq!(json::call("{}"), r#"{"ok":null}"#);
        assert_eq!(json::call("nonsense"), r#"{"ok":null}"#);
    }
}
