//! `canvas guitar quiz`: a chord quiz that a helper runs ([`crate::kit::helper`]), with no agent turn between
//! questions (canvas #54).
//!
//! The command reads and checks every word ([`Settings::read`]), then works in a session of the helper's own, the
//! agent's with `-quiz` after it ([`helper_session`]): it refuses to start where a quiz already holds a watch, opens
//! its watch at the session's newest event so that no older one is answered, applies the board with its first
//! question, prints its first line, and then answers the person's events until the quiz ends ([`Quiz`]).
//!
//! The board is applied once, with the keys and the state every question uses, as a patch keeps a board's keys: keys 1
//! to 4 set `picked` and send `answer` with `q`, the number of the screen asked, and Space and Enter send `next` with
//! it; the answer buttons and boxes do as the keys do. Each question is then one patch, the screen's items with their
//! answers in their live properties; the marks after an answer are values of the state, `answered`, `chose` and
//! `score`, which make no revision; `q` follows each patch, so that an answer to a screen no longer asked, as from a
//! double click or a key pressed while a right answer shows, is read and passed over. A round's end is a patch, and
//! the end of the quiz an apply of a board without keys, so that no control is left that answers.
//!
//! The choices are random from a seed, by a small generator of the kit's own ([`Random`], splitmix64), and the same
//! seed gives the same quiz ([`Chooser`]).

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use symbios_canvas_protocol::{
    Answer, Call, Change, Code, Failure, Id, Listening, Request, State, socket_path,
};

use super::QUIZ_TAKES;
use super::chord::{self, Named, strings};
use super::circle::too_many_accidentals;
use super::picture::ChordBox;
use super::theory::{Chord, Key, Note, Quality};
use super::voicing::Fingering;
use crate::Env;
use crate::client::{self, Refusal};
use crate::commands::{Asks, Output, apply_read, session, whole};
use crate::document;
use crate::kit::helper::{self, Calls, Ended, Helps, Watch};
use crate::known;
use crate::words::{Words, refused};

/// The chords asked when none are given.
pub const DEFAULT_CHORDS: [&str; 8] = ["C", "A", "G", "E", "D", "Am", "Em", "Dm"];

/// The keys asked when none are given.
pub const DEFAULT_KEYS: [&str; 6] = ["C", "G", "D", "A", "E", "F"];

/// The fewest chords a quiz asks, and the most.
pub const CHORDS: (usize, usize) = (2, 24);

/// The most keys a quiz asks.
pub const MOST_KEYS: usize = 12;

/// A round's questions: the most, and how many when `--questions` gives none.
pub const QUESTIONS: (u32, u32) = (50, 10);

/// The minutes without an answer after which the quiz ends: the most, and how many when `--idle` gives none.
pub const IDLE_MINUTES: (u32, u32) = (1_440, 30);

/// How long a right answer shows before the next question comes by itself.
pub const RIGHT_PAUSE: Duration = Duration::from_millis(800);

/// How long a round's end holds once it is shown, before Again and Done count: a second Space or Enter pressed for the
/// answer before it, or to skip the pause after it, would otherwise pass over the score unseen.
pub const ROUND_HOLD: Duration = Duration::from_millis(500);

/// What goes after the agent's session to name the helper's, and how much of the agent's session it keeps, so that the
/// helper's is an id of at most 64 bytes.
const SUFFIX: (&str, usize) = ("-quiz", 59);

/// The title of the board's tab.
pub const TITLE: &str = "Chord quiz";

/// The values of the board's state: the screen asked, the answer a key or a button picked, the screen last answered,
/// the answer it took, and the round's score.
const Q: &str = "q";
const PICKED: &str = "picked";
const ANSWERED: &str = "answered";
const CHOSE: &str = "chose";
const SCORE: &str = "score";

/// What the board's `send` actions call their events: an answer, Next or Again, and Done.
const ANSWER: &str = "answer";
const NEXT: &str = "next";
const DONE: &str = "done";

/// The keys that answer, 1 to 4, as the board binds them.
const ANSWER_KEYS: [&str; 4] = ["Num1", "Num2", "Num3", "Num4"];

/// A kind of question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// Name the box: one bare box, and the chords' names to pick from.
    Name,
    /// Find the box: a chord's name, and bare boxes to pick from.
    Find,
    /// Chords of a key: a numeral of a key, and the chords' names to pick from.
    Key,
}

impl Kind {
    /// Every kind, in the order `--ask` names them.
    const ALL: [Self; 3] = [Self::Name, Self::Find, Self::Key];

    /// Its word, as `--ask` takes it.
    pub fn word(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Find => "find",
            Self::Key => "key",
        }
    }
}

/// What a quiz asks, read and checked from its words.
#[derive(Debug, Clone)]
pub struct Settings {
    /// The board.
    pub board: Id,
    /// The chords, with their fingerings: those given, or [`DEFAULT_CHORDS`].
    pub chords: Vec<Named>,
    /// The keys: those given, or [`DEFAULT_KEYS`].
    pub keys: Vec<Key>,
    /// The kinds of question asked, each once, in their order.
    pub ask: Vec<Kind>,
    /// A round's questions.
    pub questions: u32,
    /// The seed `--seed` gives, if it gives one.
    pub seed: Option<u64>,
    /// The minutes without an answer after which the quiz ends.
    pub idle_minutes: u32,
    /// Whether the boxes are mirrored.
    pub left_handed: bool,
}

impl Settings {
    /// What `words` ask, every word read and checked before anything is sent: a word the kit cannot read is refused at
    /// that word, with what the kit knows, as its other commands refuse one.
    pub fn read(words: &Words) -> Result<Self, Failure> {
        let board = super::board(words)?;
        let given = words.arguments_from(1);
        let mut ask = Vec::new();
        for word in words.values("ask") {
            let kind = Kind::ALL
                .into_iter()
                .find(|kind| kind.word() == word)
                .ok_or_else(|| {
                    refused(
                        &QUIZ_TAKES,
                        format!("`--ask` takes name, find or key, not `{word}`"),
                    )
                })?;
            if ask.contains(&kind) {
                return Err(refused(
                    &QUIZ_TAKES,
                    format!("`--ask {word}` is given twice"),
                ));
            }
            ask.push(kind);
        }
        let keys_given = !words.values("key").is_empty();
        if ask.is_empty() {
            ask = match (keys_given, given.is_empty()) {
                (true, true) => vec![Kind::Key],
                (true, false) => Kind::ALL.to_vec(),
                (false, _) => vec![Kind::Name, Kind::Find],
            };
        }
        ask.sort();
        let chord_kinds = ask.iter().any(|kind| *kind != Kind::Key);
        if !given.is_empty() && !chord_kinds {
            return Err(refused(
                &QUIZ_TAKES,
                format!(
                    "`{}` is a chord, and `--ask key` alone asks none: chords are asked by `--ask name` and `--ask \
                     find`",
                    given[0]
                ),
            ));
        }
        if keys_given && !ask.contains(&Kind::Key) {
            return Err(refused(
                &QUIZ_TAKES,
                "`--key` gives a key, and only `--ask key` asks one: add it, or leave out --ask"
                    .to_owned(),
            ));
        }
        Ok(Self {
            board,
            chords: read_chords(given)?,
            keys: read_keys(words.values("key"))?,
            ask,
            questions: number(words, "questions", 1, QUESTIONS)?,
            seed: words
                .value("seed")
                .map(|word| {
                    whole(word).ok_or_else(|| {
                        refused(
                            &QUIZ_TAKES,
                            format!(
                                "`--seed` is a whole number from 0 to {}, such as 7, not `{word}`",
                                u64::MAX
                            ),
                        )
                    })
                })
                .transpose()?,
            idle_minutes: number(words, "idle", 1, IDLE_MINUTES)?,
            left_handed: words.flag("left-handed"),
        })
    }

    /// The first line's account of it, beside the board, the session, the revision, the process and the seed.
    fn said(&self) -> Map<String, Value> {
        Map::from_iter([
            ("questions".to_owned(), json!(self.questions)),
            (
                "ask".to_owned(),
                json!(self.ask.iter().map(|kind| kind.word()).collect::<Vec<_>>()),
            ),
            (
                "chords".to_owned(),
                json!(
                    self.chords
                        .iter()
                        .map(|named| &named.name)
                        .collect::<Vec<_>>()
                ),
            ),
            (
                "keys".to_owned(),
                json!(self.keys.iter().map(Key::name).collect::<Vec<_>>()),
            ),
            ("idle_minutes".to_owned(), json!(self.idle_minutes)),
        ])
    }
}

/// The chords `given` name, each as `canvas guitar chord` reads one, without frets given, 2 to 24, all different by
/// their notes and by their boxes ([`same_box`]); or [`DEFAULT_CHORDS`] when none are given.
fn read_chords(given: &[String]) -> Result<Vec<Named>, Failure> {
    let (least, most) = CHORDS;
    let words: Vec<String> = if given.is_empty() {
        DEFAULT_CHORDS
            .iter()
            .map(|word| (*word).to_owned())
            .collect()
    } else {
        given.to_vec()
    };
    if words.len() < least || words.len() > most {
        return Err(refused(
            &QUIZ_TAKES,
            format!(
                "a quiz asks {least} to {most} chords, and was given {}: give more, or leave them out for {}",
                words.len(),
                DEFAULT_CHORDS.join(" ")
            ),
        ));
    }
    let mut chords: Vec<Named> = Vec::new();
    for word in &words {
        if word.contains('=') {
            return Err(Failure::new(
                Code::BadArguments,
                format!(
                    "`{word}` gives frets, and a quiz draws the kit's own fingering of each chord"
                ),
                "give the chord's name alone, such as Am, as `canvas guitar chord` reads one",
            ));
        }
        let named = chord::read(word)?;
        if let Some(same) = chords.iter().find(|other| other.name == named.name) {
            return Err(refused(
                &QUIZ_TAKES,
                format!(
                    "`{word}` is {}, which is given already: give each chord once",
                    same.name
                ),
            ));
        }
        if let Some(same) = chords.iter().find(|other| same_box(other, &named)) {
            let alike = if sound_alike(same, &named) {
                format!("sounds the same notes as {}", same.name)
            } else {
                format!("shows the same box as {}", same.name)
            };
            return Err(Failure::new(
                Code::BadArguments,
                format!("`{word}` is {}, which {alike}, given before it", named.name),
                format!(
                    "give one of {} and {}: a quiz could not tell them apart, and a question of both would have two \
                     right answers",
                    same.name, named.name
                ),
            ));
        }
        chords.push(named);
    }
    Ok(chords)
}

/// The keys `given` name, each as `canvas guitar circle` reads one, 1 to 12, all different; or [`DEFAULT_KEYS`] when
/// none are given.
fn read_keys(given: &[String]) -> Result<Vec<Key>, Failure> {
    if given.len() > MOST_KEYS {
        return Err(refused(
            &QUIZ_TAKES,
            format!(
                "a quiz asks at most {MOST_KEYS} keys, and was given {}",
                given.len()
            ),
        ));
    }
    if given.is_empty() {
        return Ok(DEFAULT_KEYS
            .iter()
            .filter_map(|word| Key::read(word))
            .collect());
    }
    let mut keys: Vec<Key> = Vec::new();
    for word in given {
        let key = Key::read(word).ok_or_else(|| {
            Failure::new(
                Code::BadArguments,
                format!(
                    "`{word}` is no key: a key is a root, a letter from A to G with # or b, then major or minor"
                ),
                format!(
                    "give a key such as A, Am, \"A minor\", \"F# major\" or Ebm, one each --key; run it as `{}`",
                    QUIZ_TAKES.usage
                ),
            )
        })?;
        if let Some(refused) = too_many_accidentals(word, &key) {
            return Err(refused);
        }
        if keys.iter().any(|other| other.name() == key.name()) {
            return Err(refused(
                &QUIZ_TAKES,
                format!(
                    "`--key {word}` is {}, which is given already: give each key once",
                    key.name()
                ),
            ));
        }
        keys.push(key);
    }
    Ok(keys)
}

/// The option `name`, a whole number from `least` to `range.0`, or `range.1` when it is not given.
fn number(words: &Words, name: &str, least: u32, range: (u32, u32)) -> Result<u32, Failure> {
    let (most, default) = range;
    let Some(word) = words.value(name) else {
        return Ok(default);
    };
    whole(word)
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| (least..=most).contains(value))
        .ok_or_else(|| {
            refused(
                &QUIZ_TAKES,
                format!("`--{name}` is a whole number from {least} to {most}, not `{word}`"),
            )
        })
}

/// The helper's session: `agent`'s, cut to 59 characters, with `-quiz` after it.
pub fn helper_session(agent: &Id) -> Id {
    let (suffix, keep) = SUFFIX;
    let cut = &agent.as_str()[..agent.as_str().len().min(keep)];
    // INTENTIONAL: an id of at most 59 ASCII characters, its start kept, with `-quiz` after it, is an id.
    Id::new(format!("{cut}{suffix}")).unwrap_or_else(|_| agent.clone())
}

/// A small generator of random numbers, splitmix64: the same seed gives the same numbers.
#[derive(Debug, Clone)]
pub struct Random(u64);

impl Random {
    /// A generator from `seed`.
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// The next number.
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    /// A number from 0 to below `count`, which is at least 1.
    pub fn below(&mut self, count: usize) -> usize {
        let count = count.max(1) as u128;
        ((u128::from(self.next()) * count) >> 64) as usize
    }

    /// An index of `weights`, each as likely as its weight; the weights hold one above 0.
    pub fn weighted(&mut self, weights: &[u32]) -> usize {
        let total: u32 = weights.iter().sum();
        let mut left = self.below(total as usize) as u32;
        for (index, weight) in weights.iter().enumerate() {
            if left < *weight {
                return index;
            }
            left -= weight;
        }
        weights.len() - 1
    }

    /// `list` in a random order.
    pub fn shuffle<T>(&mut self, list: &mut [T]) {
        for last in (1..list.len()).rev() {
            list.swap(last, self.below(last + 1));
        }
    }
}

/// What a question asks about: a chord of the quiz's, by its place, or a key's chord at a numeral, by the key's place
/// and the numeral's step, 0 for I.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Thing {
    /// A chord of the quiz's.
    Chord(usize),
    /// A key's chord at a numeral.
    Degree {
        /// The key's place.
        key: usize,
        /// The numeral's step, 0 for I to 6 for VII.
        step: usize,
    },
}

/// The answers a question offers.
#[derive(Debug, Clone, PartialEq)]
pub enum Answers {
    /// Chords of the quiz's, by their places: of a question that names or finds a box.
    Chords(Vec<usize>),
    /// Chords by their names: of a question of a key.
    Named(Vec<Chord>),
}

/// One question.
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    /// What kind it is.
    pub kind: Kind,
    /// What it asks about.
    pub thing: Thing,
    /// Its answers, in the order they are offered.
    pub answers: Answers,
    /// The right one's place among them.
    pub right: usize,
}

impl Question {
    /// How many answers it offers: 2 to 4.
    pub fn count(&self) -> usize {
        match &self.answers {
            Answers::Chords(chords) => chords.len(),
            Answers::Named(chords) => chords.len(),
        }
    }

    /// The names of its answers, in their order.
    pub fn names(&self, settings: &Settings) -> Vec<String> {
        match &self.answers {
            Answers::Chords(chords) => chords
                .iter()
                .map(|chord| settings.chords[*chord].name.clone())
                .collect(),
            Answers::Named(chords) => chords.iter().map(Chord::name).collect(),
        }
    }
}

/// The name of `thing` in a line and on the board: the chord's, or the numeral in its key, as "IV in D major".
pub fn thing_name(thing: Thing, settings: &Settings) -> String {
    match thing {
        Thing::Chord(chord) => settings.chords[chord].name.clone(),
        Thing::Degree { key, step } => {
            let key = &settings.keys[key];
            format!("{} in {}", key.chords()[step].0, key.name())
        }
    }
}

/// How many times more likely a thing missed is asked, until it is answered right once.
const MISSED_WEIGHT: u32 = 3;

/// The quiz's choices: each question's kind, its thing and its answers, random from a seed, weighted, and never the
/// thing asked just before.
#[derive(Debug, Clone)]
pub struct Chooser {
    random: Random,
    last: Option<Thing>,
    /// The things missed and not answered right since, which weigh [`MISSED_WEIGHT`] times as much.
    missed: BTreeSet<Thing>,
}

impl Chooser {
    /// The choices from `seed`.
    pub fn new(seed: u64) -> Self {
        Self {
            random: Random::new(seed),
            last: None,
            missed: BTreeSet::new(),
        }
    }

    /// Notes how `thing` was answered: a miss weighs it more until it is answered right once.
    pub fn answered(&mut self, thing: Thing, right: bool) {
        if right {
            self.missed.remove(&thing);
        } else {
            self.missed.insert(thing);
        }
    }

    /// The next question: a kind among those asked, then a thing of it, weighted, never the one asked just before;
    /// then its answers.
    pub fn next(&mut self, settings: &Settings) -> Question {
        let kind = settings.ask[self.random.below(settings.ask.len())];
        let things: Vec<Thing> = match kind {
            Kind::Name | Kind::Find => (0..settings.chords.len()).map(Thing::Chord).collect(),
            Kind::Key => (0..settings.keys.len())
                .flat_map(|key| (0..7).map(move |step| Thing::Degree { key, step }))
                .collect(),
        };
        let things: Vec<Thing> = things
            .into_iter()
            .filter(|thing| Some(*thing) != self.last)
            .collect();
        let weights: Vec<u32> = things
            .iter()
            .map(|thing| {
                if self.missed.contains(thing) {
                    MISSED_WEIGHT
                } else {
                    1
                }
            })
            .collect();
        let thing = things[self.random.weighted(&weights)];
        self.last = Some(thing);
        // The right answer comes first, and then goes to a random place among the others.
        let mut order: Vec<usize> = match thing {
            Thing::Chord(chord) => self.like_chords(chord, settings),
            Thing::Degree { .. } => (0..4).collect(),
        };
        let answers = match thing {
            Thing::Chord(_) => {
                self.random.shuffle(&mut order);
                Answers::Chords(order.clone())
            }
            Thing::Degree { key, step } => {
                let chords = self.key_chords(&settings.keys[key], step);
                self.random.shuffle(&mut order);
                Answers::Named(order.iter().map(|at| chords[*at]).collect())
            }
        };
        let right = match thing {
            Thing::Chord(chord) => order.iter().position(|at| *at == chord),
            Thing::Degree { .. } => order.iter().position(|at| *at == 0),
        }
        .unwrap_or(0);
        Question {
            kind,
            thing,
            answers,
            right,
        }
    }

    /// The chord `right`, by its place, and up to three other chords of the quiz's most like it: of its root, then of
    /// its quality on the nearest roots, then the others by how near their roots are, ties broken at random. None of
    /// them sounds the same notes or draws the same box as another, which would answer as well: [`read_chords`]
    /// refuses such a set.
    fn like_chords(&mut self, right: usize, settings: &Settings) -> Vec<usize> {
        let chord = |place: usize| &settings.chords[place];
        let mut others: Vec<(u32, u64, usize)> = (0..settings.chords.len())
            .filter(|other| *other != right)
            .map(|other| {
                (
                    likeness(chord(right), chord(other)),
                    self.random.next(),
                    other,
                )
            })
            .collect();
        others.sort_unstable();
        let mut chords = vec![right];
        chords.extend(others.into_iter().take(3).map(|(.., other)| other));
        chords
    }

    /// The chord at `step` of `key`, first, then three others of its quality, so that the numeral's case, which says
    /// the quality, gives no answer away: the key's other chords of that quality, in a random order, and then that
    /// quality on the roots outside the key's scale, the nearest the right root first, a semitone or a tone away,
    /// ties broken at random, each spelled as [`spelled_in`] spells it; none that sounds the same notes as another.
    fn key_chords(&mut self, key: &Key, step: usize) -> Vec<Chord> {
        let chords = key.chords();
        let right = chords[step].1;
        let mut own: Vec<Chord> = chords
            .iter()
            .enumerate()
            .filter(|(at, (_, chord))| *at != step && chord.quality == right.quality)
            .map(|(_, (_, chord))| *chord)
            .collect();
        self.random.shuffle(&mut own);
        let scale: BTreeSet<u8> = key.scale().iter().map(|note| note.pitch()).collect();
        let mut outside: Vec<(u8, u64, u8)> = (0..12)
            .filter(|pitch| !scale.contains(pitch))
            .map(|pitch| {
                let apart = (12 + pitch - right.root.pitch()) % 12;
                (apart.min(12 - apart), self.random.next(), pitch)
            })
            .collect();
        outside.sort_unstable();
        let near = outside
            .into_iter()
            .map(|(.., pitch)| spelled_in(key, pitch, right.quality));
        let mut answers = vec![right];
        for chord in own.into_iter().chain(near) {
            if answers.len() == 4 {
                break;
            }
            if answers
                .iter()
                .all(|other| other.pitches() != chord.pitches())
            {
                answers.push(chord);
            }
        }
        answers
    }
}

/// The chord of `quality` on the pitch class `pitch`, a root outside `key`'s scale, spelled as the key spells its
/// notes where it can: of its roots, a natural, a sharp or a flat, the one whose notes carry no double sharp or flat
/// and no accidental against the key's signature, sharps in a key of sharps, flats in a key of flats; else the one
/// whose notes carry the fewer accidentals; and between two alike, the sharp in a key of sharps or of none, the flat
/// in a key of flats.
fn spelled_in(key: &Key, pitch: u8, quality: Quality) -> Chord {
    let flats = key.signature() < 0;
    let signs = |note: &Note| {
        let name = note.name();
        let sharps = name.matches('#').count();
        (sharps, name.len() - 1 - sharps)
    };
    let alike = |chord: &Chord| {
        chord.notes().iter().all(|note| match signs(note) {
            (0, 0) => true,
            (1, 0) => key.signature() > 0,
            (0, 1) => flats,
            _ => false,
        })
    };
    let accidentals = |chord: &Chord| {
        chord
            .notes()
            .iter()
            .map(|note| {
                let (sharps, flats) = signs(note);
                sharps + flats
            })
            .sum::<usize>()
    };
    [false, true]
        .into_iter()
        .map(|flat| Chord {
            root: Note::of_pitch(pitch, flat),
            quality,
            bass: None,
        })
        .min_by_key(|chord| {
            (
                !alike(chord),
                accidentals(chord),
                chord.root.is_flat() != flats,
            )
        })
        .unwrap_or(Chord {
            root: Note::of_pitch(pitch, flats),
            quality,
            bass: None,
        })
}

/// Whether two chords would answer a question about a bare box alike: they sound the same notes, or their boxes
/// show the same frets.
fn same_box(one: &Named, other: &Named) -> bool {
    sound_alike(one, other) || one.fingerings[0].frets == other.fingerings[0].frets
}

/// Whether two chords sound the same notes, as pitch classes: C# and Db, Csus2 and Gsus4, C and C/E, Am7 and C6.
fn sound_alike(one: &Named, other: &Named) -> bool {
    matches!((one.chord, other.chord), (Some(one), Some(other)) if one.pitches() == other.pitches())
}

/// How unlike `other` is to `right`, the least first: 0 for the same root; the distance of their roots, 1 to 6, for
/// the same quality; 7 more than that for any other.
fn likeness(right: &Named, other: &Named) -> u32 {
    let (Some(right), Some(other)) = (right.chord, other.chord) else {
        return 20;
    };
    let apart = (12 + right.root.pitch() - other.root.pitch()) % 12;
    let apart = u32::from(apart.min(12 - apart));
    if apart == 0 {
        0
    } else if right.quality == other.quality {
        apart
    } else {
        7 + apart
    }
}

/// A bare box of `fingering`: the box as the kit draws it, without its name, the notes under the strings, the root's
/// colour, and any tip that names a note or a role, so that only its frets tell which chord it is.
pub fn bare_box(fingering: &Fingering, left_handed: bool) -> Value {
    let notes =
        std::array::from_fn(|string| fingering.frets[string].map(|_| (String::new(), false, None)));
    let drawn = ChordBox {
        name: "",
        fingering,
        notes,
        left_handed,
        names: false,
    };
    let mut content = drawn.content();
    if let Some(shapes) = content["shapes"].as_array_mut() {
        // The name on top, which is empty.
        shapes.retain(|shape| shape["text"] != "");
        for shape in shapes {
            // A dot's tip names its string and its fret, and the note after them, which is empty.
            if let Some(cut) = shape["tip"].as_str().and_then(|tip| tip.strip_suffix(": ")) {
                shape["tip"] = json!(cut);
            }
        }
    }
    content
}

/// The full box of `named`, as `canvas guitar chord` draws it, with its name and its notes, and the caption that names
/// it in words with its notes.
fn named_box(named: &Named, left_handed: bool) -> (Value, String) {
    let fingering = &named.fingerings[0];
    let drawn = ChordBox {
        name: &named.name,
        fingering,
        notes: strings(named, fingering),
        left_handed,
        names: true,
    };
    let caption = named.chord.map_or_else(
        || named.name.clone(),
        |chord| {
            let notes: Vec<String> = chord.notes().into_iter().map(|note| note.name()).collect();
            format!("{}: {}", chord.words(), notes.join(" "))
        },
    );
    (drawn.content(), caption)
}

/// `{"value": name}`.
fn value(name: &str) -> Value {
    json!({"value": name})
}

/// True while the screen `screen` is answered.
fn answered(screen: u32) -> Value {
    json!({"eq": [value(ANSWERED), screen]})
}

/// True while the answer taken is the `answer`th, from 1.
fn chose(answer: usize) -> Value {
    json!({"eq": [value(CHOSE), answer]})
}

/// What a key, a button or a box runs to answer with the `answer`th, from 1: `picked` set, and `answer` sent with the
/// screen asked.
fn answering(answer: usize) -> Value {
    json!([{"set": {PICKED: answer}}, {"send": ANSWER, "values": [Q, PICKED]}])
}

/// What Next, Again, Space and Enter run: `next` sent with the screen asked.
fn going_on() -> Value {
    json!([{"send": NEXT, "values": [Q]}])
}

/// A styled text of `spans`.
fn styled(spans: Value) -> Value {
    json!({"kind": "styled", "spans": spans})
}

/// A Markdown of `text`.
fn markdown(text: &str) -> Value {
    json!({"kind": "markdown", "markdown": text})
}

/// The quiet Done of a round: a small link that ends the quiz.
fn quiet_done() -> Value {
    json!({
        "id": "quit",
        "links": {"done": [{"send": DONE}]},
        "content": styled(json!([
            {"text": "Done", "link": "done", "color": "gray", "size": 0.9},
            {"text": " - end the quiz here", "color": "gray", "size": 0.9}
        ]))
    })
}

/// The words of the answer `answer`, from 1, of the screen `screen`, named `name`: `before` until the screen is
/// answered, and then whether it was picked and right or wrong, or the right one, or its name alone.
fn verdict(screen: u32, answer: usize, name: &str, right: bool, before: &str) -> Value {
    let after = if right {
        json!({"choose": [chose(answer), format!("{name}: right"), format!("{name}: the answer")]})
    } else {
        json!({"choose": [chose(answer), format!("{name}: wrong"), name]})
    };
    json!({"choose": [answered(screen), after, before]})
}

/// Whether the answer `answer`, from 1, is framed once the screen is answered: the right one, and the one picked.
fn framed(screen: u32, answer: usize, right: bool) -> Value {
    if right {
        answered(screen)
    } else {
        json!({"and": [answered(screen), chose(answer)]})
    }
}

/// A screen: its items and its layout.
#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    /// Its items.
    pub items: Vec<Value>,
    /// Its layout.
    pub layout: Value,
}

impl Screen {
    /// Its items' ids.
    fn ids(&self) -> Vec<String> {
        self.items
            .iter()
            .filter_map(|item| item["id"].as_str().map(str::to_owned))
            .collect()
    }
}

/// The screen of `question`, the `screen`th, the `number`th question of round `round`: a header with the round, the
/// question's number and the score so far, which follows the value `score`; the question; its picture and answers;
/// the line that says how the answer went; Next while a wrong answer waits; and a quiet Done.
pub fn question_screen(
    settings: &Settings,
    question: &Question,
    screen: u32,
    round: u32,
    number: u32,
) -> Screen {
    let names = question.names(settings);
    let right_name = &names[question.right];
    let right_at = question.right + 1;
    let head = format!(
        "**Round {round}**, question {number} of {}",
        settings.questions
    );
    let mut items = vec![json!({
        "id": "head",
        "content": markdown(&head),
        "live": {"markdown": {"format": [format!("{head}: {{}} right so far"), value(SCORE)]}}
    })];
    let mut column = vec![json!({"item": "head"}), json!({"item": "question"})];
    let answers: Vec<String> = (1..=names.len()).map(|at| format!("a{at}")).collect();
    let row = json!({"row": answers.iter().map(|id| json!({"item": id})).collect::<Vec<_>>()});
    let (asked, wrong_words) = match (question.kind, question.thing) {
        (Kind::Find, _) => {
            let chords = match &question.answers {
                Answers::Chords(chords) => chords.as_slice(),
                Answers::Named(_) => &[],
            };
            for (at, (id, name)) in answers.iter().zip(&names).enumerate() {
                let Some(chord) = chords.get(at) else {
                    break;
                };
                let answer = at + 1;
                let right = answer == right_at;
                items.push(json!({
                    "id": id,
                    "title": answer.to_string(),
                    "do": answering(answer),
                    "content": bare_box(&settings.chords[*chord].fingerings[0], settings.left_handed),
                    "live": {"caption": verdict(screen, answer, name, right, ""), "mark": framed(screen, answer, right)}
                }));
            }
            column.push(row);
            (
                format!("Find **{right_name}**: click its box, or press its number."),
                format!(" It is box {right_at}, {right_name}."),
            )
        }
        (kind, thing) => {
            if kind == Kind::Name
                && let Thing::Chord(chord) = thing
            {
                let named = &settings.chords[chord];
                let (content, caption) = named_box(named, settings.left_handed);
                items.push(json!({
                    "id": "box",
                    "content": bare_box(&named.fingerings[0], settings.left_handed),
                    "live": {"shown": {"not": answered(screen)}}
                }));
                items.push(json!({
                    "id": "named", "caption": caption, "content": content,
                    "live": {"shown": answered(screen)}
                }));
                column.push(json!({"item": "box"}));
                column.push(json!({"item": "named"}));
            }
            for (at, (id, name)) in answers.iter().zip(&names).enumerate() {
                let answer = at + 1;
                let right = answer == right_at;
                let label = format!("{answer} - {name}");
                items.push(json!({
                    "id": id,
                    "do": answering(answer),
                    "content": {"kind": "button", "label": label},
                    "live": {
                        "label": verdict(screen, answer, &label, right, &label),
                        "mark": framed(screen, answer, right)
                    }
                }));
            }
            column.push(row);
            match thing {
                Thing::Degree { key, step } => {
                    let key = &settings.keys[key];
                    let chords = key.chords();
                    let numeral = &chords[step].0;
                    let mut spans =
                        vec![json!({"text": format!("{}: ", key.name()), "strong": true})];
                    for (at, (each, chord)) in chords.iter().enumerate() {
                        let words = format!("{each} {}", chord.name());
                        spans.push(if at == step {
                            json!({"text": words, "strong": true, "color": "orange"})
                        } else {
                            json!({"text": words})
                        });
                        if at < 6 {
                            spans.push(json!({"text": "   "}));
                        }
                    }
                    items.push(json!({
                        "id": "chords", "content": styled(json!(spans)), "live": {"shown": answered(screen)}
                    }));
                    column.push(json!({"item": "chords"}));
                    (
                        format!("In **{}**, which chord is **{numeral}**?", key.name()),
                        format!(" It is {right_name}, the {numeral} of {}.", key.name()),
                    )
                }
                Thing::Chord(_) => (
                    "Which chord is this? Press its number, or click it.".to_owned(),
                    format!(" It is {right_name}."),
                ),
            }
        }
    };
    items.insert(1, json!({"id": "question", "content": markdown(&asked)}));
    let right_now = json!({"and": [answered(screen), chose(right_at)]});
    let wrong_now = json!({"and": [answered(screen), {"not": chose(right_at)}]});
    items.push(json!({
        "id": "right",
        "content": styled(json!([
            {"text": "Right.", "color": "green", "strong": true},
            {"text": " The next question comes by itself, or at once with Space or Enter."}
        ])),
        "live": {"shown": right_now}
    }));
    items.push(json!({
        "id": "wrong",
        "content": styled(json!([
            {"text": "Wrong.", "color": "red", "strong": true},
            {"text": format!("{wrong_words} Next, Space or Enter goes on.")}
        ])),
        "live": {"shown": wrong_now}
    }));
    items.push(json!({
        "id": "next", "do": going_on(), "content": {"kind": "button", "label": "Next"},
        "live": {"shown": wrong_now}
    }));
    items.push(quiet_done());
    for id in ["right", "wrong", "next", "quit"] {
        column.push(json!({"item": id}));
    }
    Screen {
        items,
        layout: json!({"column": column}),
    }
}

/// The screen of a round's end: the score, each thing missed with how often, Again, which Space and Enter press too,
/// and Done.
pub fn round_screen(round: u32, tally: &Tally) -> Screen {
    let head = format!(
        "**Round {round} done:** {} of {} right",
        tally.right, tally.of
    );
    let summary = if tally.missed.is_empty() {
        "Nothing missed.".to_owned()
    } else {
        let lines: Vec<String> = tally
            .missed
            .iter()
            .map(|(name, times)| format!("- {name}, {}", times_words(*times)))
            .collect();
        format!("Missed:\n\n{}", lines.join("\n"))
    };
    let summary = format!(
        "{summary}\n\nAgain, or Space or Enter, for another round, where what was missed comes back more often; Done \
         to end the quiz."
    );
    Screen {
        items: vec![
            json!({"id": "head", "content": markdown(&head)}),
            json!({"id": "summary", "content": markdown(&summary)}),
            json!({"id": "again", "do": going_on(), "content": {"kind": "button", "label": "Again"}}),
            json!({"id": "done", "do": [{"send": DONE}], "content": {"kind": "button", "label": "Done"}}),
        ],
        layout: json!({"column": [{"item": "head"}, {"item": "summary"},
            {"row": [{"item": "again"}, {"item": "done"}]}]}),
    }
}

/// How often, in words: once, twice, 3 times.
fn times_words(times: u32) -> String {
    match times {
        1 => "once".to_owned(),
        2 => "twice".to_owned(),
        more => format!("{more} times"),
    }
}

/// The board as the quiz leaves it once it ends: the totals, and that it has ended, after how long without an answer
/// when it ended idle, with no control and no key: a whole document, applied, so that nothing on it answers.
pub fn end_document(quiz: &Quiz, idle: Option<u32>) -> Value {
    let rounds = quiz.rounds.len();
    let head = match idle {
        Some(minutes) => format!(
            "**The quiz has ended**, after {minutes} minute{} without an answer.",
            if minutes == 1 { "" } else { "s" }
        ),
        None => "**The quiz has ended.**".to_owned(),
    };
    let missed = if quiz.total.missed.is_empty() {
        "Nothing missed.".to_owned()
    } else {
        let each: Vec<String> = quiz
            .total
            .missed
            .iter()
            .map(|(name, times)| format!("{name} {}", times_words(*times)))
            .collect();
        format!("Missed: {}.", each.join(", "))
    };
    let summary = format!(
        "{} right of {} answered, over {rounds} whole round{}. {missed}",
        quiz.total.right,
        quiz.total.of,
        if rounds == 1 { "" } else { "s" }
    );
    json!({
        "title": TITLE,
        "items": [
            {"id": "head", "content": markdown(&head)},
            {"id": "summary", "content": markdown(&summary)}
        ]
    })
}

/// The changes that make the board show `screen` in place of the items `shown`: those it lacks removed, its items put,
/// and its layout.
fn changes(shown: &[String], screen: &Screen) -> Vec<Value> {
    let ids = screen.ids();
    let mut changes: Vec<Value> = shown
        .iter()
        .filter(|id| !ids.contains(id))
        .map(|id| json!({"remove": id}))
        .collect();
    changes.extend(screen.items.iter().map(|item| json!({"put": item})));
    changes.push(json!({"layout": screen.layout}));
    changes
}

/// What a round, or the whole quiz, came to: the answers right, the answers in all, each thing missed with how often,
/// the reactions, and when it started.
#[derive(Debug, Clone)]
pub struct Tally {
    /// The answers right.
    pub right: u32,
    /// The answers in all.
    pub of: u32,
    /// Each thing missed, by its name, with how often.
    pub missed: BTreeMap<String, u32>,
    /// Each reaction, in milliseconds: from a press's event to the canvas's answer to the call that marked it.
    pub reactions: Vec<f64>,
    /// When it started.
    pub started: Instant,
}

impl Tally {
    /// A tally from `started`.
    pub fn new(started: Instant) -> Self {
        Self {
            right: 0,
            of: 0,
            missed: BTreeMap::new(),
            reactions: Vec::new(),
            started,
        }
    }

    /// Notes an answer to `name`.
    fn answer(&mut self, name: &str, right: bool) {
        self.of += 1;
        if right {
            self.right += 1;
        } else {
            *self.missed.entry(name.to_owned()).or_default() += 1;
        }
    }

    /// The line of round `round`, which ends at `now`.
    pub fn line(&self, round: u32, now: Instant) -> Value {
        let mut sorted = self.reactions.clone();
        sorted.sort_by(f64::total_cmp);
        let median = match sorted.len() {
            0 => 0.0,
            count if count % 2 == 0 => (sorted[count / 2 - 1] + sorted[count / 2]) / 2.0,
            count => sorted[count / 2],
        };
        let tenth = |value: f64| (value * 10.0).round() / 10.0;
        json!({
            "round": round,
            "right": self.right,
            "of": self.of,
            "missed": self.missed,
            "seconds": tenth(now.saturating_duration_since(self.started).as_secs_f64()),
            "reaction_ms": {"median": tenth(median), "max": tenth(sorted.last().copied().unwrap_or(0.0))}
        })
    }
}

/// Where the quiz stands.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    /// A question is asked, and not answered yet.
    Asking,
    /// It was answered right, and the next comes by itself at `due`.
    Right {
        /// When the next comes.
        due: Instant,
    },
    /// It was answered wrong, and waits for Next.
    Wrong,
    /// A round has ended, and waits for Again or Done.
    RoundEnd,
}

/// What a quiz changes on the canvas, and prints: the canvas itself ([`Live`]), or what a test records.
pub trait Canvas {
    /// Patches the board.
    fn patch(&mut self, changes: Vec<Value>) -> Result<(), Ended>;
    /// Sets values of its state.
    fn set(&mut self, values: Value) -> Result<(), Ended>;
    /// Asks whether the board is still there.
    fn check(&mut self) -> Result<(), Ended>;
    /// Prints a line.
    fn print(&mut self, line: &Value) -> Result<(), Ended>;
}

/// A quiz as it runs: its settings, its choices, the screen it shows, where it stands, and its tallies.
#[derive(Debug, Clone)]
pub struct Quiz {
    settings: Settings,
    chooser: Chooser,
    /// The screen shown: its number, which `q` holds once it is shown, and its items' ids.
    screen: u32,
    shown: Vec<String>,
    phase: Phase,
    question: Option<Question>,
    /// The round, from 1, and its question shown, from 1.
    round: u32,
    number: u32,
    tally: Tally,
    /// Each whole round's line.
    rounds: Vec<Value>,
    total: Tally,
    /// When the board showed the round's end, once the calls that show it were answered, in seconds since the Unix
    /// epoch, as an event's `time` counts: Again and Done count from [`ROUND_HOLD`] after it.
    round_shown: Option<f64>,
}

impl Quiz {
    /// A quiz of `settings`, its choices from `seed`, started at `now`, with its first question chosen: the board
    /// shows it once [`Quiz::first`] is applied.
    pub fn new(settings: Settings, seed: u64, now: Instant) -> Self {
        let mut chooser = Chooser::new(seed);
        let question = chooser.next(&settings);
        Self {
            settings,
            chooser,
            screen: 1,
            shown: Vec::new(),
            phase: Phase::Asking,
            question: Some(question),
            round: 1,
            number: 1,
            tally: Tally::new(now),
            rounds: Vec::new(),
            total: Tally::new(now),
            round_shown: None,
        }
    }

    /// The document the board starts as: its first question, the state every screen uses, and the keys.
    pub fn first(&mut self) -> Value {
        let screen = match &self.question {
            Some(question) => question_screen(&self.settings, question, 1, 1, 1),
            None => Screen {
                items: Vec::new(),
                layout: Value::Null,
            },
        };
        self.shown = screen.ids();
        let mut keys = Map::new();
        for (at, key) in ANSWER_KEYS.iter().enumerate() {
            keys.insert((*key).to_owned(), answering(at + 1));
        }
        keys.insert("Space".to_owned(), going_on());
        keys.insert("Enter".to_owned(), going_on());
        json!({
            "title": TITLE,
            "items": screen.items,
            "layout": screen.layout,
            "state": {Q: 1, PICKED: 0, ANSWERED: 0, CHOSE: 0, SCORE: 0},
            "keys": keys
        })
    }

    /// Answers one of the person's events: an answer to the screen asked, Next or Again on it, or Done; any other,
    /// and one for a screen no longer asked, is passed over, as are Again and Done pressed, by the event's own `time`,
    /// within [`ROUND_HOLD`] of a round's end shown, so that the score stays.
    pub fn heard(
        &mut self,
        event: &Value,
        canvas: &mut dyn Canvas,
        now: Instant,
    ) -> Result<Option<Ended>, Ended> {
        let payload = &event["payload"];
        let values = &payload["values"];
        let on_screen = values[Q].as_f64() == Some(f64::from(self.screen));
        let held = self.phase == Phase::RoundEnd
            && self.round_shown.is_some_and(|shown| {
                event["time"]
                    .as_f64()
                    .is_some_and(|time| time < shown + ROUND_HOLD.as_secs_f64())
            });
        match payload["what"].as_str() {
            Some(DONE) if held => {}
            Some(DONE) => return Ok(Some(Ended::Done)),
            Some(ANSWER) if on_screen && self.phase == Phase::Asking => {
                let count = self.question.as_ref().map_or(0, Question::count);
                let picked = values[PICKED].as_f64().filter(|picked| {
                    picked.fract() == 0.0 && *picked >= 1.0 && *picked <= count as f64
                });
                if let Some(picked) = picked {
                    let pressed = event["time"].as_f64();
                    self.answer(picked as usize, pressed, canvas, now)?;
                }
            }
            Some(NEXT) if on_screen => match self.phase {
                Phase::Right { .. } | Phase::Wrong => self.go_on(canvas, now)?,
                Phase::RoundEnd if !held => self.again(canvas, now)?,
                Phase::RoundEnd | Phase::Asking => {}
            },
            _ => {}
        }
        Ok(None)
    }

    /// When the next question comes by itself, after a right answer.
    pub fn due(&self) -> Option<Instant> {
        match self.phase {
            Phase::Right { due } => Some(due),
            _ => None,
        }
    }

    /// Moves on at its timer.
    pub fn wake(&mut self, canvas: &mut dyn Canvas, now: Instant) -> Result<(), Ended> {
        if matches!(self.phase, Phase::Right { due } if due <= now) {
            self.go_on(canvas, now)?;
        }
        Ok(())
    }

    /// Takes the answer `picked`, from 1, pressed at `pressed` in seconds since the Unix epoch: marks it with values,
    /// times the mark, and waits, by itself after a right one, for Next after a wrong one.
    fn answer(
        &mut self,
        picked: usize,
        pressed: Option<f64>,
        canvas: &mut dyn Canvas,
        now: Instant,
    ) -> Result<(), Ended> {
        let Some(question) = &self.question else {
            return Ok(());
        };
        let right = picked == question.right + 1;
        let name = thing_name(question.thing, &self.settings);
        self.chooser.answered(question.thing, right);
        self.tally.answer(&name, right);
        self.total.answer(&name, right);
        canvas.set(json!({ANSWERED: self.screen, CHOSE: picked, SCORE: self.tally.right}))?;
        if let Some(pressed) = pressed {
            let reaction = ((wall_clock() - pressed) * 1000.0).max(0.0);
            self.tally.reactions.push(reaction);
            self.total.reactions.push(reaction);
        }
        self.phase = if right {
            Phase::Right {
                due: now + RIGHT_PAUSE,
            }
        } else {
            Phase::Wrong
        };
        Ok(())
    }

    /// Moves on from an answer: to the round's next question, or to its end.
    fn go_on(&mut self, canvas: &mut dyn Canvas, now: Instant) -> Result<(), Ended> {
        if self.number >= self.settings.questions {
            return self.round_end(canvas, now);
        }
        self.ask(canvas, Map::new())
    }

    /// Shows the next question, as one patch, and then `q` with `values`.
    fn ask(&mut self, canvas: &mut dyn Canvas, values: Map<String, Value>) -> Result<(), Ended> {
        let question = self.chooser.next(&self.settings);
        self.number += 1;
        self.screen += 1;
        let screen = question_screen(
            &self.settings,
            &question,
            self.screen,
            self.round,
            self.number,
        );
        self.show(canvas, &screen, values)?;
        self.question = Some(question);
        self.phase = Phase::Asking;
        Ok(())
    }

    /// Shows `screen` in place of the one shown, as one patch, and then its number in `q`, with `values`.
    fn show(
        &mut self,
        canvas: &mut dyn Canvas,
        screen: &Screen,
        mut values: Map<String, Value>,
    ) -> Result<(), Ended> {
        canvas.patch(changes(&self.shown, screen))?;
        self.shown = screen.ids();
        values.insert(Q.to_owned(), json!(self.screen));
        canvas.set(Value::Object(values))
    }

    /// Ends the round: its screen, held for [`ROUND_HOLD`] from when it is shown, and its line printed.
    fn round_end(&mut self, canvas: &mut dyn Canvas, now: Instant) -> Result<(), Ended> {
        self.screen += 1;
        let screen = round_screen(self.round, &self.tally);
        self.show(canvas, &screen, Map::new())?;
        self.round_shown = Some(wall_clock());
        self.question = None;
        self.phase = Phase::RoundEnd;
        let line = self.tally.line(self.round, now);
        self.rounds.push(line.clone());
        canvas.print(&line)
    }

    /// Starts another round, with the weights kept, so that what was missed comes back more often.
    fn again(&mut self, canvas: &mut dyn Canvas, now: Instant) -> Result<(), Ended> {
        self.round += 1;
        self.number = 0;
        self.round_shown = None;
        self.tally = Tally::new(now);
        self.ask(canvas, Map::from_iter([(SCORE.to_owned(), json!(0))]))
    }

    /// The last line's result once the quiz has ended so: the word, each whole round's line, and the totals, the
    /// answers of a round cut short counted.
    pub fn summary(&self, ended: &Ended) -> Value {
        json!({
            "ended": ended.word(),
            "rounds": self.rounds,
            "right": self.total.right,
            "of": self.total.of,
            "missed": self.total.missed
        })
    }
}

/// A [`Quiz`] that runs on a [`Canvas`], as [`helper::run`] drives it.
struct Playing<'a> {
    quiz: &'a mut Quiz,
    canvas: &'a mut dyn Canvas,
}

impl Helps for Playing<'_> {
    fn heard(&mut self, event: &Value, now: Instant) -> Option<Ended> {
        self.quiz
            .heard(event, self.canvas, now)
            .unwrap_or_else(Some)
    }

    fn due(&self) -> Option<Instant> {
        self.quiz.due()
    }

    fn wake(&mut self, now: Instant) -> Option<Ended> {
        self.quiz.wake(self.canvas, now).err()
    }

    fn check(&mut self) -> Option<Ended> {
        self.canvas.check().err()
    }
}

/// The canvas a quiz runs on: its calls, and the command's output, where its lines go.
struct Live<'a> {
    calls: Calls,
    out: &'a mut dyn Write,
}

impl Canvas for Live<'_> {
    fn patch(&mut self, changes: Vec<Value>) -> Result<(), Ended> {
        let changes: Vec<Change> = serde_json::from_value(Value::Array(changes))
            .map_err(|error| Ended::Failed(Refusal::Made(bug(&error.to_string()))))?;
        self.calls
            .call(Request::BoardPatch {
                board: self.calls.board().clone(),
                changes,
                show: false,
            })
            .map(drop)
    }

    fn set(&mut self, values: Value) -> Result<(), Ended> {
        let values: State = serde_json::from_value(values)
            .map_err(|error| Ended::Failed(Refusal::Made(bug(&error.to_string()))))?;
        self.calls
            .call(Request::StateSet {
                board: self.calls.board().clone(),
                values,
            })
            .map(drop)
    }

    fn check(&mut self) -> Result<(), Ended> {
        self.calls.check()
    }

    fn print(&mut self, line: &Value) -> Result<(), Ended> {
        print(self.out, line).map_err(|failure| Ended::Failed(Refusal::Made(failure)))
    }
}

/// The failure of a document the quiz wrote that does not read: a bug.
fn bug(why: &str) -> Failure {
    Failure::new(
        Code::Internal,
        format!("a change the quiz wrote does not read: {why}"),
        "this is a bug in the command line: report it with the command",
    )
}

/// Prints `line` to `out`, flushed.
fn print(out: &mut dyn Write, line: &Value) -> Result<(), Failure> {
    writeln!(out, "{line}")
        .and_then(|()| out.flush())
        .map_err(|error| {
            Failure::new(
                Code::Io,
                format!("a line of the quiz could not be printed: {error}"),
                "keep reading the command's output while the quiz runs",
            )
        })
}

/// `canvas guitar quiz`: reads and checks its words, starts the quiz in the helper's session, prints its first line
/// to `out`, runs it until it ends, a line as each round ends, and answers its last line: the summary, or the failure
/// that ended it.
pub fn run(words: &Words, env: &Env, out: &mut dyn Write) -> Output {
    Output::from(start(words, env, out))
}

/// [`run`], its last line as a result.
fn start(words: &Words, env: &Env, out: &mut dyn Write) -> Result<Value, Refusal> {
    let settings = Settings::read(words)?;
    let board = settings.board.clone();
    let agent = session(words, env)?.ok_or_else(|| {
        Failure::new(
            Code::SessionRequired,
            "`guitar quiz` needs a session, and the command names none: its helper works in a session named after \
             the agent's",
            "pass --session with a name for this agent session, or set CANVAS_SESSION",
        )
    })?;
    let session = helper_session(&agent);
    let socket = socket_path(|name| env.var(name))?;
    let mut watch = open_watch(&socket, &session)?;
    let seed = settings.seed.unwrap_or_else(clock_seed);
    let idle = Duration::from_secs(u64::from(settings.idle_minutes) * 60);
    let mut said = settings.said();
    let mut quiz = Quiz::new(settings, seed, Instant::now());
    let mut document = document::read_text(&quiz.first().to_string(), env)?;
    document::by_hash(&mut document)?;
    let asks = Asks {
        show: true,
        reset_state: true,
    };
    let applied =
        apply_read(&socket, session.clone(), board.clone(), document, asks, env)?.into_result()?;
    let mut first = Map::from_iter([
        ("board".to_owned(), json!(board)),
        ("session".to_owned(), json!(session)),
        ("revision".to_owned(), applied["revision"].clone()),
        ("pid".to_owned(), json!(std::process::id())),
        ("seed".to_owned(), json!(seed)),
    ]);
    first.append(&mut said);
    print(out, &json!(Answer::Done(Value::Object(first))))?;
    let mut live = Live {
        calls: Calls::new(socket.clone(), session.clone(), board.clone()),
        out,
    };
    let ended = helper::run(
        &watch.lines,
        &board,
        &mut Playing {
            quiz: &mut quiz,
            canvas: &mut live,
        },
        idle,
        &Instant::now,
    );
    watch.close();
    let idle_minutes = match &ended {
        Ended::Failed(refusal) => return Err(refusal.clone()),
        Ended::Removed => return Ok(quiz.summary(&ended)),
        Ended::Idle(after) => Some(u32::try_from(after.as_secs() / 60).unwrap_or(u32::MAX)),
        Ended::Done => None,
    };
    let document = document::read_text(&end_document(&quiz, idle_minutes).to_string(), env)?;
    apply_read(&socket, session, board, document, Asks::default(), env)?.into_result()?;
    Ok(quiz.summary(&ended))
}

/// The quiz's watch of `session`, from its newest event ([`newest`]); refused when a quiz holds a watch there
/// already. Status says so before the watch opens, and, for two quizzes started together, which both saw none, after
/// it: with more than one watch of the session open, this one closes its own and is refused, before anything is
/// applied.
fn open_watch(socket: &Path, session: &Id) -> Result<Watch, Refusal> {
    let since = newest(socket, session)?;
    let mut watch = Watch::open(socket, session, since)?;
    if listening(socket, session)?.is_some_and(|each| each.watches > 1) {
        watch.close();
        return Err(runs_already(session));
    }
    Ok(watch)
}

/// The refusal of a quiz in `session`, where a quiz runs already.
fn runs_already(session: &Id) -> Refusal {
    Refusal::Made(Failure::new(
        Code::BadArguments,
        format!("a quiz runs in session `{session}` already, as a watch of it is open"),
        format!(
            "end that quiz with Done on its board, or remove its board, which `canvas board list --session \
             {session}` names, with `canvas board remove <board> --session {session}`; a quiz ends within 10 seconds \
             of its board's removal"
        ),
    ))
}

/// The number of `session`'s newest event, from which the quiz's watch starts, so that no older event is answered;
/// refused when a quiz holds a watch there already, or when the canvas is too old to say. A session whose log the
/// canvas does not hold yet is touched first, with a peek that reads nothing, so that its newest is known.
fn newest(socket: &Path, session: &Id) -> Result<u64, Refusal> {
    let mut found = listening(socket, session)?;
    if found.is_none() {
        client::call(
            socket,
            &Call::new(
                Some(session.clone()),
                Request::Events {
                    since: 0,
                    wait_secs: 0,
                    peek: true,
                    until: Some(0),
                },
            ),
        )?
        .into_result()?;
        found = listening(socket, session)?;
    }
    match found {
        Some(each) if each.watches > 0 => Err(runs_already(session)),
        Some(each) => Ok(each.newest),
        None => Ok(0),
    }
}

/// How `session` listens, as the status of the canvas on `socket` says, or `None` when its log is not held; refused
/// by a canvas too old to say.
fn listening(socket: &Path, session: &Id) -> Result<Option<Listening>, Refusal> {
    let status = client::call(socket, &Call::new(None, Request::Status))?.into_result()?;
    client::check_protocol(&status)?;
    let Some(listening) = status.get("listening") else {
        return Err(Refusal::Made(Failure::new(
            Code::OlderCanvas,
            "the running canvas is older than this command line, and its status does not say which sessions \
             listen, which a quiz needs",
            known::restart_hint(),
        )));
    };
    let listening: Vec<Listening> = serde_json::from_value(listening.clone()).unwrap_or_default();
    Ok(listening.into_iter().find(|each| each.session == *session))
}

/// The time now, in seconds since the Unix epoch, as an event's `time` counts.
fn wall_clock() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64())
}

/// A seed from the clock and the process, for a quiz that `--seed` gives none: under 2^53, so that the first line's
/// `seed` reads back as it was written in any JSON reader, also one that keeps numbers as doubles, as the protocol's
/// whole numbers do.
fn clock_seed() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    Random::new((nanos as u64) ^ (u64::from(std::process::id()) << 32)).next() >> 11
}

#[cfg(test)]
mod tests {
    use symbios_canvas_protocol::PROTOCOL_VERSION;

    use super::super::picture::ROOT;
    use super::super::theory::Numeral;
    use super::*;
    use crate::client::tests::TestDir;
    use crate::known::tests::canvas_by_command;

    /// `line` as `canvas guitar quiz` reads its words.
    fn words(line: &[&str]) -> Words {
        let line: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
        Words::read(&QUIZ_TAKES, &line).unwrap()
    }

    /// What `canvas guitar quiz` asks from `line`.
    fn settings(line: &[&str]) -> Settings {
        Settings::read(&words(line)).unwrap()
    }

    /// The failure of `line`.
    fn refusal(line: &[&str]) -> Failure {
        let line: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
        Words::read(&QUIZ_TAKES, &line)
            .and_then(|words| Settings::read(&words))
            .unwrap_err()
    }

    #[test]
    fn without_words_a_quiz_asks_name_and_find_of_eight_chords_in_rounds_of_ten_and_ends_after_30_idle_minutes()
     {
        let quiz = settings(&["quiz"]);

        assert_eq!(quiz.board.as_str(), "quiz");
        let names: Vec<&str> = quiz
            .chords
            .iter()
            .map(|named| named.name.as_str())
            .collect();
        assert_eq!(names, DEFAULT_CHORDS);
        let keys: Vec<String> = quiz.keys.iter().map(Key::name).collect();
        assert_eq!(
            keys,
            [
                "C major", "G major", "D major", "A major", "E major", "F major"
            ]
        );
        assert_eq!(quiz.ask, [Kind::Name, Kind::Find]);
        assert_eq!(
            (quiz.questions, quiz.idle_minutes, quiz.seed),
            (10, 30, None)
        );
        assert!(!quiz.left_handed);
        assert_eq!(
            Value::Object(quiz.said()),
            json!({
                "questions": 10, "ask": ["name", "find"], "chords": DEFAULT_CHORDS,
                "keys": ["C major", "G major", "D major", "A major", "E major", "F major"], "idle_minutes": 30
            })
        );

        // A key alone asks keys alone, and chords with a key all three kinds; --ask says which, in its own order.
        assert_eq!(settings(&["quiz", "--key", "D"]).ask, [Kind::Key]);
        assert_eq!(
            settings(&["quiz", "A", "E", "--key", "F# minor"]).ask,
            Kind::ALL
        );
        let asked = settings(&[
            "quiz",
            "C",
            "G",
            "--ask",
            "key",
            "--ask",
            "find",
            "--key",
            "Bb",
            "--questions",
            "50",
            "--seed",
            "7",
            "--idle",
            "1440",
            "--left-handed",
        ]);
        assert_eq!(asked.ask, [Kind::Find, Kind::Key]);
        assert_eq!(asked.keys[0].name(), "Bb major");
        assert_eq!(
            (asked.questions, asked.idle_minutes, asked.seed),
            (50, 1440, Some(7))
        );
        assert!(asked.left_handed);
        assert_eq!(settings(&["quiz", "--ask", "key"]).keys.len(), 6);
        let many: Vec<String> = [
            "C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B",
        ]
        .iter()
        .flat_map(|root| [(*root).to_owned(), format!("{root}m")])
        .collect();
        let mut line = vec!["quiz"];
        line.extend(many.iter().map(String::as_str));
        assert_eq!(settings(&line).chords.len(), 24);
    }

    #[test]
    fn every_word_a_quiz_cannot_take_is_refused_at_that_word_with_what_the_kit_knows() {
        let twenty_five: Vec<String> = (0..25)
            .map(|at| ["C", "D", "E", "F", "G"][at % 5].to_owned())
            .collect();
        let mut too_many = vec!["quiz"];
        too_many.extend(twenty_five.iter().map(String::as_str));
        let thirteen: Vec<&str> = [
            "C", "G", "D", "A", "E", "B", "F", "Bb", "Eb", "Ab", "Db", "Am", "Em",
        ]
        .to_vec();
        let mut keys = vec!["quiz"];
        for key in &thirteen {
            keys.extend(["--key", key]);
        }
        for (line, code, says) in [
            (
                vec!["quiz", "--ask", "chords"],
                Code::BadArguments,
                "`--ask` takes name, find or key, not `chords`",
            ),
            (
                vec!["quiz", "--ask", "name", "--ask", "name"],
                Code::BadArguments,
                "`--ask name` is given twice",
            ),
            (
                vec!["quiz", "C"],
                Code::BadArguments,
                "a quiz asks 2 to 24 chords, and was given 1",
            ),
            (
                too_many,
                Code::BadArguments,
                "a quiz asks 2 to 24 chords, and was given 25",
            ),
            (
                vec!["quiz", "Am", "C", "Amin"],
                Code::BadArguments,
                "`Amin` is Am, which is given already",
            ),
            (
                vec!["quiz", "C", "Am=x02210"],
                Code::BadArguments,
                "`Am=x02210` gives frets",
            ),
            (
                vec!["quiz", "C", "H7"],
                Code::BadArguments,
                "`H7` is no chord",
            ),
            (
                vec!["quiz", "C", "Cq"],
                Code::BadArguments,
                "`q` is no quality it reads after C",
            ),
            (
                vec!["quiz", "--key", "H"],
                Code::BadArguments,
                "`H` is no key",
            ),
            (
                vec!["quiz", "--key", "A#"],
                Code::BadArguments,
                "would need 10 sharps",
            ),
            (
                vec!["quiz", "--key", "D", "--key", "D major"],
                Code::BadArguments,
                "is D major, which is given already",
            ),
            (
                keys,
                Code::BadArguments,
                "a quiz asks at most 12 keys, and was given 13",
            ),
            (
                vec!["quiz", "C", "G", "--ask", "key"],
                Code::BadArguments,
                "`C` is a chord, and `--ask key` alone",
            ),
            (
                vec!["quiz", "--key", "D", "--ask", "name"],
                Code::BadArguments,
                "only `--ask key` asks one",
            ),
            (
                vec!["quiz", "--questions", "0"],
                Code::BadArguments,
                "`--questions` is a whole number from 1 to 50",
            ),
            (
                vec!["quiz", "--questions", "51"],
                Code::BadArguments,
                "not `51`",
            ),
            (
                vec!["quiz", "--questions", "ten"],
                Code::BadArguments,
                "not `ten`",
            ),
            (
                vec!["quiz", "--idle", "0"],
                Code::BadArguments,
                "`--idle` is a whole number from 1 to 1440",
            ),
            (
                vec!["quiz", "--idle", "1441"],
                Code::BadArguments,
                "not `1441`",
            ),
            (
                vec!["quiz", "--seed", "+7"],
                Code::BadArguments,
                "`--seed` is a whole number",
            ),
            (
                vec!["quiz", "--seed", "18446744073709551616"],
                Code::BadArguments,
                "not `18446744073709551616`",
            ),
            (vec!["-quiz"], Code::BadArguments, "has no option `-quiz`"),
            (
                vec!["quiz", "--all"],
                Code::BadArguments,
                "has no option `--all`",
            ),
            (vec!["qu iz"], Code::BadId, "the board `qu iz` is not an id"),
        ] {
            let failure = refusal(&line);
            assert_eq!(failure.code, code, "{line:?}: {failure:?}");
            assert!(
                failure.message.contains(says),
                "{line:?}: {}",
                failure.message
            );
            assert!(!failure.hint.is_empty(), "{line:?}");
        }
        // A chord the kit cannot read says what it knows for its root, as `guitar chord` does.
        assert!(
            refusal(&["quiz", "C", "Cq"])
                .hint
                .contains("for C the kit knows C, Cm, Cdim")
        );
        assert!(refusal(&["quiz", "--key", "A#"]).hint.contains("write Bb"));
    }

    #[test]
    fn the_helpers_session_is_the_agents_cut_to_59_characters_with_quiz_after_it() {
        assert_eq!(helper_session(&Id::new("s1").unwrap()).as_str(), "s1-quiz");
        let long = "a".repeat(64);
        let session = helper_session(&Id::new(long).unwrap());
        assert_eq!(session.as_str(), format!("{}-quiz", "a".repeat(59)));
        assert_eq!(session.as_str().len(), 64);
    }

    /// `count` questions of `settings` from `seed`.
    fn questions(settings: &Settings, seed: u64, count: usize) -> Vec<Question> {
        let mut chooser = Chooser::new(seed);
        (0..count).map(|_| chooser.next(settings)).collect()
    }

    #[test]
    fn a_seed_from_the_clock_stays_under_2_to_the_53_so_that_any_json_reader_reads_it_back() {
        for _ in 0..64 {
            let seed = clock_seed();
            assert!(seed < 1 << 53, "{seed}");
            // As a reader that keeps numbers as doubles reads it, it is still the same seed.
            assert_eq!(seed as f64 as u64, seed);
        }
    }

    #[test]
    fn the_same_seed_gives_the_same_questions_never_the_same_thing_twice_in_a_row() {
        let quiz = settings(&["quiz", "--key", "D", "C", "G", "Am", "Em", "D"]);

        let once = questions(&quiz, 7, 500);
        assert_eq!(once, questions(&quiz, 7, 500));
        assert_ne!(once, questions(&quiz, 8, 500));
        for pair in once.windows(2) {
            assert_ne!(pair[0].thing, pair[1].thing, "{pair:?}");
        }
        for kind in Kind::ALL {
            assert!(
                once.iter().any(|question| question.kind == kind),
                "{kind:?}"
            );
        }
        // Two chords alone take turns.
        let two = settings(&["quiz", "C", "G"]);
        for pair in questions(&two, 3, 50).windows(2) {
            assert_ne!(pair[0].thing, pair[1].thing);
        }
    }

    #[test]
    fn a_thing_missed_comes_three_times_as_often_until_it_is_answered_right() {
        let quiz = settings(&["quiz", "--ask", "name"]);
        let mut chooser = Chooser::new(11);
        chooser.answered(Thing::Chord(5), false);
        let mut counts = [0_u32; 8];
        for _ in 0..8000 {
            let Thing::Chord(chord) = chooser.next(&quiz).thing else {
                panic!("a chord");
            };
            counts[chord] += 1;
        }
        let others = counts
            .iter()
            .enumerate()
            .filter(|(at, _)| *at != 5)
            .map(|(_, count)| *count);
        let most_other = others.clone().max().unwrap();
        // Three times the weight of each other, held back only from following itself: well over twice as often.
        assert!(counts[5] > 2 * most_other, "{counts:?}");

        chooser.answered(Thing::Chord(5), true);
        let mut again = [0_u32; 8];
        for _ in 0..8000 {
            let Thing::Chord(chord) = chooser.next(&quiz).thing else {
                panic!("a chord");
            };
            again[chord] += 1;
        }
        assert!(
            again[5] < 2 * again.iter().copied().min().unwrap(),
            "{again:?}"
        );
    }

    /// Checks the answers of `question`: 2 to 4, `count`, all different, the right one the thing asked.
    fn check_answers(settings: &Settings, question: &Question, count: usize) {
        let names = question.names(settings);
        assert_eq!(names.len(), count, "{question:?}");
        assert_eq!(question.count(), count);
        let different: BTreeSet<&String> = names.iter().collect();
        assert_eq!(different.len(), count, "{names:?}");
        let right = &names[question.right];
        match question.thing {
            Thing::Chord(chord) => assert_eq!(right, &settings.chords[chord].name),
            Thing::Degree { key, step } => {
                assert_eq!(right, &settings.keys[key].chords()[step].1.name());
            }
        }
    }

    #[test]
    fn each_question_offers_up_to_four_different_answers_with_exactly_one_right_the_most_alike_first()
     {
        let line_of = |chords: &[&str], ask: &str| {
            let mut line = vec!["quiz", "--ask", ask];
            line.extend(chords);
            settings(&line)
        };
        let all: Vec<String> = [
            "C", "D", "E", "F", "G", "A", "B", "Bb", "Eb", "Ab", "Db", "F#",
        ]
        .iter()
        .flat_map(|root| [(*root).to_owned(), format!("{root}m")])
        .collect();
        let all: Vec<&str> = all.iter().map(String::as_str).collect();
        for ask in ["name", "find"] {
            for (chords, count) in [
                (&["C", "G"][..], 2),
                (&["C", "G", "Am"][..], 3),
                (&all[..], 4),
            ] {
                let quiz = line_of(chords, ask);
                for question in questions(&quiz, 5, 200) {
                    check_answers(&quiz, &question, count);
                }
            }
        }
        let keys = settings(&["quiz", "--key", "D", "--key", "Bbm"]);
        for question in questions(&keys, 5, 200) {
            check_answers(&keys, &question, 4);
            assert_eq!(question.kind, Kind::Key);
        }
        // Am among the eight: A of its root, and Em and Dm, of its quality five semitones off, before the rest.
        let quiz = settings(&["quiz"]);
        let am = questions(&quiz, 9, 400)
            .into_iter()
            .find(|question| question.thing == Thing::Chord(5))
            .unwrap();
        let mut names = am.names(&quiz);
        names.sort();
        assert_eq!(names, ["A", "Am", "Dm", "Em"]);
    }

    #[test]
    fn chords_that_sound_the_same_notes_or_show_the_same_box_are_refused_at_the_later_with_a_hint_naming_both()
     {
        for (line, later, earlier) in [
            (["quiz", "C#", "G", "Db"], "Db", "C#"),
            (["quiz", "Csus2", "Gsus4", "A"], "Gsus4", "Csus2"),
            (["quiz", "C", "C/E", "G"], "C/E", "C"),
            (["quiz", "Am7", "C6", "G"], "C6", "Am7"),
        ] {
            let failure = refusal(&line);
            assert_eq!(failure.code, Code::BadArguments, "{line:?}");
            assert!(
                failure.message.starts_with(&format!(
                    "`{later}` is {later}, which sounds the same notes as {earlier}, given before it"
                )),
                "{line:?}: {}",
                failure.message
            );
            assert!(
                failure
                    .hint
                    .starts_with(&format!("give one of {earlier} and {later}:")),
                "{line:?}: {}",
                failure.hint
            );
        }
        // Chords near each other, of one root or one quality, pass, and each question offers four.
        let near = settings(&["quiz", "C", "Cm", "C7", "Cmaj7", "Csus4", "Am", "Dm", "Em"]);
        assert_eq!(near.chords.len(), 8);
        for question in questions(&near, 4, 100) {
            check_answers(&near, &question, 4);
        }
    }

    #[test]
    fn key_questions_ask_each_triad_of_every_major_key_and_of_minor_keys_as_the_kits_theory_reads_their_numerals()
     {
        let majors = [
            "C", "G", "D", "A", "E", "B", "F#", "Db", "Ab", "Eb", "Bb", "F",
        ];
        let minors = ["Am", "Em", "Bm", "F#m", "C#m", "Dm", "Gm", "Cm", "Fm"];
        for key in majors.iter().chain(&minors) {
            let quiz = settings(&["quiz", "--key", key]);
            let key = quiz.keys[0];
            let mut seen = BTreeSet::new();
            for question in questions(&quiz, 21, 300) {
                check_answers(&quiz, &question, 4);
                let Thing::Degree { step, .. } = question.thing else {
                    panic!("a key question");
                };
                seen.insert(step);
                let (numeral, chord) = &key.chords()[step];
                let read = Numeral::read(numeral).unwrap().unwrap();
                assert_eq!(key.chord_of(&read), *chord, "{} {numeral}", key.name());
                let screen = question_screen(&quiz, &question, 4, 1, 4);
                let asked = screen.items[1]["content"]["markdown"].as_str().unwrap();
                assert_eq!(
                    asked,
                    format!("In **{}**, which chord is **{numeral}**?", key.name())
                );
            }
            assert_eq!(seen.len(), 7, "{}", key.name());
        }
        // A minor counts its own scale: VII is G, and ii° is Bdim.
        let a_minor = Key::read("Am").unwrap();
        let named: Vec<String> = a_minor
            .chords()
            .iter()
            .map(|(numeral, chord)| format!("{numeral} {}", chord.name()))
            .collect();
        assert_eq!(
            named,
            [
                "i Am",
                "ii° Bdim",
                "III C",
                "iv Dm",
                "v Em",
                "VI F",
                "VII G"
            ]
        );
    }

    #[test]
    fn key_answers_are_four_chords_of_the_right_ones_quality_all_different_by_their_notes_with_exactly_one_right()
     {
        let majors = [
            "C", "G", "D", "A", "E", "B", "F#", "Db", "Ab", "Eb", "Bb", "F",
        ];
        let minors = [
            "Am", "Em", "Bm", "F#m", "C#m", "Dm", "Gm", "Cm", "Fm", "Bbm",
        ];
        for word in majors.iter().chain(&minors) {
            let key = Key::read(word).unwrap();
            let chords = key.chords();
            let scale: BTreeSet<u8> = key.scale().iter().map(|note| note.pitch()).collect();
            for seed in 0..8 {
                let mut chooser = Chooser::new(seed);
                for (step, (numeral, right)) in chords.iter().enumerate() {
                    let answers = chooser.key_chords(&key, step);
                    let what = format!("{} {numeral}: {answers:?}", key.name());
                    assert_eq!(answers.len(), 4, "{what}");
                    assert!(
                        answers.iter().all(|chord| chord.quality == right.quality),
                        "{what}"
                    );
                    let notes: BTreeSet<BTreeSet<u8>> =
                        answers.iter().map(Chord::pitches).collect();
                    assert_eq!(notes.len(), 4, "{what}");
                    assert_eq!(
                        answers
                            .iter()
                            .filter(|chord| chord.pitches() == right.pitches())
                            .count(),
                        1,
                        "{what}"
                    );
                    assert_eq!(answers[0], *right, "{what}");
                    // The key's own chords of that quality come first; the others stand on roots outside the key,
                    // a tone away at most when the key has one of its quality besides; no name carries a double
                    // sharp or flat.
                    let own = chords
                        .iter()
                        .filter(|(_, chord)| chord.quality == right.quality)
                        .count()
                        - 1;
                    for (at, chord) in answers.iter().enumerate().skip(1) {
                        if at <= own {
                            assert!(chords.iter().any(|(_, each)| each == chord), "{what}");
                        } else {
                            assert!(!scale.contains(&chord.root.pitch()), "{what}");
                        }
                        assert!(
                            !chord.name().contains("##") && !chord.name()[1..].contains("bb"),
                            "{what}"
                        );
                    }
                    if own == 2 {
                        let outside = answers[3].root.pitch();
                        let apart = (12 + outside - right.root.pitch()) % 12;
                        assert!(apart.min(12 - apart) <= 2, "{what}");
                    }
                }
            }
        }
        // C major's vii°, Bdim, beside three other diminished chords, each spelled with the fewer accidentals: Bbdim
        // would be Bb Db Fb, A#dim is A# C# E.
        let c = Key::read("C").unwrap();
        let mut names: Vec<String> = Chooser::new(1)
            .key_chords(&c, 6)
            .iter()
            .map(Chord::name)
            .collect();
        names.sort();
        assert_eq!(names, ["A#dim", "Bdim", "C#dim", "G#dim"]);
        // In a key of flats, a flat where the chord's notes take one: F major's ii, Gm, beside Dm, Am, and Abm or
        // F#m, a semitone either side, F#m as Gbm would need a double flat.
        let f = Key::read("F").unwrap();
        for seed in 0..8 {
            let names: Vec<String> = Chooser::new(seed)
                .key_chords(&f, 1)
                .iter()
                .map(Chord::name)
                .collect();
            assert!(names[3] == "Abm" || names[3] == "F#m", "{names:?}");
        }
    }

    /// The shapes of a drawing's content.
    fn shapes(content: &Value) -> &Vec<Value> {
        content["shapes"].as_array().unwrap()
    }

    #[test]
    fn a_bare_box_shows_frets_and_fingers_and_hides_the_name_the_notes_the_roots_colour_and_every_tip_of_a_note()
     {
        let quiz = settings(&["quiz", "C", "F", "Bm", "D/F#"]);
        for named in &quiz.chords {
            let bare = bare_box(&named.fingerings[0], false);
            let (full, _) = named_box(named, false);
            for shape in shapes(&bare) {
                if let Some(text) = shape["text"].as_str() {
                    assert!(
                        text == "×"
                            || text.ends_with("fr")
                            || text.chars().all(|c| c.is_ascii_digit()),
                        "{}: {text}",
                        named.name
                    );
                }
                if let Some(tip) = shape["tip"].as_str() {
                    // A dot names its string and its fret, and no note; a cross, a string not played; a barre, its
                    // finger and its frets.
                    assert!(
                        !tip.contains(':')
                            || tip.ends_with(" string: not played")
                            || tip.starts_with("Barre: finger"),
                        "{}: {tip}",
                        named.name
                    );
                }
                assert_ne!(shape["fill"], ROOT, "{}: {shape}", named.name);
                assert_ne!(shape["stroke"], ROOT, "{}: {shape}", named.name);
            }
            // The full box names the chord on top and its notes under the strings.
            assert!(
                shapes(&full)
                    .iter()
                    .any(|shape| shape["text"] == named.name.as_str())
            );
            assert!(shapes(&bare).len() < shapes(&full).len());
            assert!(
                shapes(&full)
                    .iter()
                    .any(|shape| shape["fill"] == ROOT || shape["stroke"] == ROOT)
            );
            // Mirrored for a left-handed player.
            assert_ne!(bare_box(&named.fingerings[0], true), bare);
        }
        let c = bare_box(&quiz.chords[0].fingerings[0], false);
        let tips: Vec<&str> = shapes(&c)
            .iter()
            .filter_map(|shape| shape["tip"].as_str())
            .collect();
        assert!(tips.contains(&"A string, third fret"), "{tips:?}");
        assert!(tips.contains(&"Low E string: not played"), "{tips:?}");
    }

    /// The actions of the item `id` among `items`.
    fn item<'a>(items: &'a [Value], id: &str) -> &'a Value {
        items
            .iter()
            .find(|item| item["id"] == id)
            .unwrap_or_else(|| panic!("no item `{id}`"))
    }

    /// `changes` read as `canvas board patch` reads a patch.
    fn read_patch(changes: &[Value]) -> document::Patch {
        let env =
            Env::default().with_input(Value::Array(changes.to_vec()).to_string().into_bytes());
        document::read_patch(None, &env).unwrap_or_else(|failure| panic!("{failure:?}"))
    }

    #[test]
    fn the_board_binds_keys_1_to_4_space_and_enter_and_every_answer_sends_the_screen_asked() {
        let quiz = settings(&["quiz", "--key", "E", "C", "G", "D", "Am", "--left-handed"]);
        let mut playing = Quiz::new(quiz.clone(), 4, Instant::now());
        let first = playing.first();
        document::read_text(&first.to_string(), &Env::default()).unwrap();
        assert_eq!(first["title"], TITLE);
        assert_eq!(
            first["state"],
            json!({"q": 1, "picked": 0, "answered": 0, "chose": 0, "score": 0})
        );
        for (at, key) in ANSWER_KEYS.iter().enumerate() {
            assert_eq!(
                first["keys"][key],
                json!([{"set": {"picked": at + 1}}, {"send": "answer", "values": ["q", "picked"]}])
            );
        }
        for key in ["Space", "Enter"] {
            assert_eq!(
                first["keys"][key],
                json!([{"send": "next", "values": ["q"]}])
            );
        }

        // Every kind of screen: each answer runs what its key runs, and the patch that shows it reads.
        let mut seen = BTreeSet::new();
        let mut shown: Vec<String> = Vec::new();
        for (at, question) in questions(&quiz, 2, 30).iter().enumerate() {
            let number = u32::try_from(at).unwrap() + 2;
            let screen = question_screen(&quiz, question, number, 1, number);
            seen.insert(question.kind);
            for answer in 1..=question.count() {
                let id = format!("a{answer}");
                assert_eq!(item(&screen.items, &id)["do"], answering(answer), "{id}");
            }
            assert_eq!(item(&screen.items, "next")["do"], going_on());
            assert_eq!(
                item(&screen.items, "quit")["links"]["done"],
                json!([{"send": "done"}])
            );
            let marks =
                item(&screen.items, &format!("a{}", question.right + 1))["live"]["mark"].clone();
            assert_eq!(
                marks,
                answered(number),
                "the right one is framed once the screen is answered"
            );
            let patch = read_patch(&changes(&shown, &screen));
            assert_eq!(
                patch.changes.len(),
                screen.items.len()
                    + 1
                    + shown.iter().filter(|id| !screen.ids().contains(id)).count()
            );
            match question.kind {
                Kind::Name => {
                    assert_eq!(
                        item(&screen.items, "box")["live"]["shown"],
                        json!({"not": answered(number)})
                    );
                    assert_eq!(
                        item(&screen.items, "named")["live"]["shown"],
                        answered(number)
                    );
                }
                Kind::Find => {
                    let first = item(&screen.items, "a1");
                    assert_eq!(first["title"], "1");
                    assert_eq!(first["content"]["kind"], "draw");
                    assert_eq!(
                        first["live"]["caption"]["choose"][2], "",
                        "no name before the answer"
                    );
                }
                Kind::Key => assert_eq!(
                    item(&screen.items, "chords")["live"]["shown"],
                    answered(number)
                ),
            }
            shown = screen.ids();
        }
        assert_eq!(seen.len(), 3);
        let tally = Tally {
            right: 7,
            of: 10,
            missed: BTreeMap::from([("F".to_owned(), 2), ("IV in E major".to_owned(), 1)]),
            reactions: Vec::new(),
            started: Instant::now(),
        };
        let round = round_screen(2, &tally);
        read_patch(&changes(&shown, &round));
        let summary = item(&round.items, "summary")["content"]["markdown"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(
            summary.contains("- F, twice\n- IV in E major, once"),
            "{summary}"
        );
        assert_eq!(item(&round.items, "again")["do"], going_on());
        assert_eq!(item(&round.items, "done")["do"], json!([{"send": "done"}]));
    }

    /// What a quiz did on a canvas of a test's: each patch, each value set, each line printed.
    #[derive(Default)]
    struct Recorded {
        patches: Vec<Vec<Value>>,
        values: Vec<Value>,
        lines: Vec<Value>,
    }

    impl Canvas for Recorded {
        fn patch(&mut self, changes: Vec<Value>) -> Result<(), Ended> {
            self.patches.push(changes);
            Ok(())
        }

        fn set(&mut self, values: Value) -> Result<(), Ended> {
            self.values.push(values);
            Ok(())
        }

        fn check(&mut self) -> Result<(), Ended> {
            Ok(())
        }

        fn print(&mut self, line: &Value) -> Result<(), Ended> {
            self.lines.push(line.clone());
            Ok(())
        }
    }

    /// A `send` of the quiz's board by the stand-in, `what` with `values`, pressed now.
    fn sent(what: &str, values: Value) -> Value {
        sent_at(what, values, wall_clock())
    }

    /// A `send` of the quiz's board by the stand-in, `what` with `values`, pressed at `time`, in seconds since the
    /// Unix epoch.
    fn sent_at(what: &str, values: Value, time: f64) -> Value {
        json!({"seq": 9, "time": time, "session": "s1-quiz", "board": "quiz", "by": "stand_in", "kind": "send",
               "payload": {"what": what, "values": values, "key": "Num1"}})
    }

    /// A quiz of rounds of one question, at its first round's end, on a canvas of a test's, the round's end shown
    /// at the time it gives.
    fn at_round_end() -> (Quiz, Recorded, f64) {
        let quiz = settings(&["quiz", "C", "G", "--questions", "1"]);
        let mut playing = Quiz::new(quiz, 5, Instant::now());
        playing.first();
        let mut canvas = Recorded::default();
        let now = Instant::now();
        let right = playing.question.as_ref().unwrap().right + 1;
        playing
            .heard(
                &sent(ANSWER, json!({"q": 1, "picked": right})),
                &mut canvas,
                now,
            )
            .unwrap();
        playing.wake(&mut canvas, now + RIGHT_PAUSE).unwrap();
        assert_eq!(canvas.lines.len(), 1, "the round's line");
        let shown = playing.round_shown.unwrap();
        (playing, canvas, shown)
    }

    #[test]
    fn a_rounds_end_holds_for_half_a_second_after_it_is_shown_and_again_and_done_pressed_before_that_are_passed_over()
     {
        let now = Instant::now();
        let hold = ROUND_HOLD.as_secs_f64();
        assert!((hold - 0.5).abs() < 1e-9);

        // Again, by Space, Enter or its button, 0.1 seconds after the round's end was shown: the score stays.
        let (mut playing, mut canvas, shown) = at_round_end();
        let (patches, values) = (canvas.patches.len(), canvas.values.len());
        for early in [0.1, 0.0, -0.3, hold - 0.01] {
            let ended = playing
                .heard(
                    &sent_at(NEXT, json!({"q": 2}), shown + early),
                    &mut canvas,
                    now,
                )
                .unwrap();
            assert_eq!(ended, None);
        }
        assert_eq!(
            (canvas.patches.len(), canvas.values.len(), playing.round),
            (patches, values, 1),
            "the score stays"
        );
        // Done as early is passed over too.
        assert_eq!(
            playing
                .heard(&sent_at(DONE, json!({}), shown + 0.1), &mut canvas, now)
                .unwrap(),
            None
        );
        // 0.6 seconds after, Again starts the next round.
        playing
            .heard(
                &sent_at(NEXT, json!({"q": 2}), shown + 0.6),
                &mut canvas,
                now,
            )
            .unwrap();
        assert_eq!(playing.round, 2);
        assert_eq!(
            canvas.patches.len(),
            patches + 1,
            "the next round's question"
        );
        assert_eq!(canvas.values.last(), Some(&json!({"q": 3, "score": 0})));
        assert_eq!(playing.round_shown, None);
        // During a round, Done counts at once, as the quiet Done.
        assert_eq!(
            playing
                .heard(&sent(DONE, json!({})), &mut canvas, now)
                .unwrap(),
            Some(Ended::Done)
        );

        // Done 0.6 seconds after the round's end was shown ends the quiz.
        let (mut playing, mut canvas, shown) = at_round_end();
        assert_eq!(
            playing
                .heard(&sent_at(DONE, json!({}), shown + 0.1), &mut canvas, now)
                .unwrap(),
            None
        );
        assert_eq!(
            playing
                .heard(&sent_at(DONE, json!({}), shown + 0.6), &mut canvas, now)
                .unwrap(),
            Some(Ended::Done)
        );
    }

    #[test]
    fn a_round_marks_each_answer_moves_on_by_itself_after_a_right_one_waits_after_a_wrong_one_and_prints_its_line()
     {
        let quiz = settings(&["quiz", "C", "G", "D", "Am", "--questions", "2"]);
        let mut playing = Quiz::new(quiz, 3, Instant::now());
        playing.first();
        let mut canvas = Recorded::default();
        let now = Instant::now();
        let right = playing.question.as_ref().unwrap().right + 1;
        let wrong = right % 4 + 1;

        // A right answer to screen 1 is marked, and nothing more until its pause is over; a second press, and an
        // answer to another screen, are passed over.
        assert_eq!(
            playing.heard(
                &sent(ANSWER, json!({"q": 1, "picked": right})),
                &mut canvas,
                now
            ),
            Ok(None)
        );
        assert_eq!(
            canvas.values,
            [json!({"answered": 1, "chose": right, "score": 1})]
        );
        playing
            .heard(
                &sent(ANSWER, json!({"q": 1, "picked": wrong})),
                &mut canvas,
                now,
            )
            .unwrap();
        playing
            .heard(
                &sent(ANSWER, json!({"q": 2, "picked": right})),
                &mut canvas,
                now,
            )
            .unwrap();
        playing
            .heard(&sent(NEXT, json!({"q": 0})), &mut canvas, now)
            .unwrap();
        assert_eq!(canvas.values.len(), 1);
        assert_eq!(playing.due(), Some(now + RIGHT_PAUSE));
        playing
            .wake(&mut canvas, now + Duration::from_millis(500))
            .unwrap();
        assert!(canvas.patches.is_empty());
        playing.wake(&mut canvas, now + RIGHT_PAUSE).unwrap();
        assert_eq!(canvas.patches.len(), 1, "the next question, one patch");
        assert_eq!(canvas.values[1], json!({"q": 2}));

        // A key out of the answers' range, and an answer while none is asked, are passed over; a wrong answer waits
        // for Next, past any pause.
        playing
            .heard(
                &sent(ANSWER, json!({"q": 2, "picked": 5})),
                &mut canvas,
                now,
            )
            .unwrap();
        assert_eq!(canvas.values.len(), 2);
        let right = playing.question.as_ref().unwrap().right + 1;
        let wrong = right % 4 + 1;
        let missed = thing_name(playing.question.as_ref().unwrap().thing, &playing.settings);
        playing
            .heard(
                &sent(ANSWER, json!({"q": 2, "picked": wrong})),
                &mut canvas,
                now,
            )
            .unwrap();
        assert_eq!(
            canvas.values[2],
            json!({"answered": 2, "chose": wrong, "score": 1})
        );
        assert_eq!(playing.due(), None);
        playing
            .wake(&mut canvas, now + Duration::from_secs(60))
            .unwrap();
        assert_eq!(canvas.patches.len(), 1);
        assert!(canvas.lines.is_empty());

        // Next ends the round: its screen, `q` after it, and its line.
        playing
            .heard(&sent(NEXT, json!({"q": 2})), &mut canvas, now)
            .unwrap();
        assert_eq!(canvas.patches.len(), 2);
        assert_eq!(canvas.values[3], json!({"q": 3}));
        assert_eq!(canvas.lines.len(), 1);
        let line = canvas.lines[0].clone();
        assert_eq!(
            (&line["round"], &line["right"], &line["of"], &line["missed"]),
            (&json!(1), &json!(1), &json!(2), &json!({missed.clone(): 1}))
        );
        assert!(line["seconds"].as_f64().unwrap() >= 0.0);
        let reaction = &line["reaction_ms"];
        assert!(
            reaction["median"].as_f64().unwrap() <= reaction["max"].as_f64().unwrap(),
            "{line}"
        );
        assert!(reaction["max"].as_f64().unwrap() < 60_000.0, "{line}");

        // Again, once the round's end has held, starts round 2 with the score at 0; Done ends the quiz, with the
        // totals.
        let shown = playing.round_shown.unwrap();
        playing
            .heard(
                &sent_at(NEXT, json!({"q": 3}), shown + 0.6),
                &mut canvas,
                now,
            )
            .unwrap();
        assert_eq!(canvas.values[4], json!({"q": 4, "score": 0}));
        assert_eq!(playing.round, 2);
        let head = item(
            canvas.patches[2]
                .iter()
                .filter_map(|change| change.get("put"))
                .cloned()
                .collect::<Vec<_>>()
                .as_slice(),
            "head",
        )
        .clone();
        assert_eq!(head["content"]["markdown"], "**Round 2**, question 1 of 2");
        let ended = playing
            .heard(&sent(DONE, json!({})), &mut canvas, now)
            .unwrap();
        assert_eq!(ended, Some(Ended::Done));
        assert_eq!(
            playing.summary(&Ended::Done),
            json!({"ended": "done", "rounds": [line], "right": 1, "of": 2, "missed": {missed: 1}})
        );
        assert_eq!(playing.summary(&Ended::Removed)["ended"], "removed");
        assert_eq!(
            playing.summary(&Ended::Idle(Duration::from_secs(60)))["ended"],
            "idle"
        );
        let end = end_document(&playing, Some(30));
        document::read_text(&end.to_string(), &Env::default()).unwrap();
        assert!(end.get("keys").is_none() && end.get("state").is_none());
        assert!(
            end.to_string()
                .contains("after 30 minutes without an answer"),
            "{end}"
        );
        assert!(
            end.to_string()
                .contains("1 right of 2 answered, over 1 whole round."),
            "{end}"
        );
        assert!(
            !end_document(&playing, None)
                .to_string()
                .contains("without an answer")
        );
    }

    /// A stand-in canvas on `socket` for the start of a quiz in `s1-quiz`: status, which says of the session `watches`
    /// open, first `before` and then `after`, its newest event 5; and a watch, answered and then closed.
    fn starting(socket: &Path, before: u32, after: u32) -> std::thread::JoinHandle<Vec<Value>> {
        let statuses = std::sync::atomic::AtomicUsize::new(0);
        canvas_by_command(socket, 3, move |call| {
            if call["request"]["command"] == "watch" {
                return json!({"ok": true, "result": {"watching": "s1-quiz"}}).to_string();
            }
            let watches = if statuses.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                before
            } else {
                after
            };
            json!({"ok": true, "result": {"protocol": PROTOCOL_VERSION, "listening": [
                {"session": "s1-quiz", "watches": watches, "newest": 5}
            ]}})
            .to_string()
        })
    }

    #[test]
    fn of_two_quizzes_started_together_one_that_finds_another_watch_once_its_own_is_open_closes_it_and_is_refused()
     {
        let dir = TestDir::new("quiz-two");
        let session = Id::new("s1-quiz").unwrap();

        // Status saw no watch before this one opened, and two after: another quiz opened its own in between.
        let socket = dir.join("two.sock");
        let canvas = starting(&socket, 0, 2);
        let Err(refusal) = open_watch(&socket, &session) else {
            panic!("a second watch is refused");
        };
        let failure = refusal.failure();
        assert_eq!(failure.code, Code::BadArguments);
        assert!(
            failure
                .message
                .contains("a quiz runs in session `s1-quiz` already"),
            "{}",
            failure.message
        );
        assert!(
            failure
                .hint
                .contains("`canvas board remove <board> --session s1-quiz`"),
            "{}",
            failure.hint
        );
        let calls = canvas.join().unwrap();
        let commands: Vec<&Value> = calls
            .iter()
            .map(|call| &call["request"]["command"])
            .collect();
        assert_eq!(
            commands,
            [&json!("status"), &json!("watch"), &json!("status")],
            "nothing applied"
        );
        assert_eq!(calls[1]["request"]["since"], 5);
        assert_eq!(calls[1]["session"], "s1-quiz");

        // Its own watch alone: the quiz goes on.
        let socket = dir.join("one.sock");
        let canvas = starting(&socket, 0, 1);
        assert!(open_watch(&socket, &session).is_ok());
        assert_eq!(canvas.join().unwrap().len(), 3);
    }

    #[test]
    fn a_quiz_without_a_session_is_refused_as_a_quiz_not_as_the_request_it_sends() {
        let Err(refusal) = start(&words(&["quiz"]), &Env::default(), &mut Vec::new()) else {
            panic!("refused");
        };
        let failure = refusal.failure();
        assert_eq!(failure.code, Code::SessionRequired);
        assert!(
            failure
                .message
                .starts_with("`guitar quiz` needs a session, and the command names none"),
            "{}",
            failure.message
        );
        assert!(failure.hint.contains("CANVAS_SESSION"), "{}", failure.hint);
    }
}
