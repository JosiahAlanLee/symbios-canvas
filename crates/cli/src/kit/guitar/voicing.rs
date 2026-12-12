//! Where a chord's notes sit on the neck, in standard tuning, E A D G B E from the low string up: its fingerings.
//!
//! A fingering gives each string, from the low E string up, a fret, 0 for the open string, or none for a muted one,
//! with the finger that holds each fretted note and the barre a finger lays across strings ([`Fingering`]). A chord's
//! fingerings ([`fingerings`]) are its open one, from a fixed table ([`OPEN`]), when the table has it, then the
//! movable barre shapes, the E shape with the root on the low E string ([`E_SHAPES`]) and the A shape with it on the A
//! string ([`A_SHAPES`]), each at the root's fret, lower on the neck first, one that sounds as another does given
//! once. A slash chord's are made from them, its bass the lowest note ([`over`]), those with fingers first; frets given
//! by hand get their fingers worked out ([`fingers_for`]).

use std::collections::BTreeSet;

use super::theory::{Chord, Degree, Quality};

/// What a tip calls each string, from the low E string up.
pub const STRING_NAMES: [&str; 6] = ["low E", "A", "D", "G", "B", "high E"];

/// The pitch class of each open string, from the low E string up.
pub const OPEN_PITCHES: [u8; 6] = [4, 9, 2, 7, 11, 4];

/// Each open string's note as a MIDI number, from the low E string up, so that a fingering's lowest note can be told:
/// E2 is 40.
const OPEN_NOTES: [u8; 6] = [40, 45, 50, 55, 59, 64];

/// The highest fret a fingering may name.
pub const MOST_FRET: u8 = 24;

/// The most frets a chord box shows: a fingering that spans more cannot be drawn.
pub const MOST_SHOWN: u8 = 5;

/// A string's number as guitarists count strings, 6 for the low E string to 1 for the high one, from its place from
/// the low E string up.
pub fn number(string: usize) -> usize {
    6 - string
}

/// A barre: one finger laid across the strings from `low` to `high`, places from the low E string up, at one fret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Barre {
    /// The finger, 1 to 4.
    pub finger: u8,
    /// The fret.
    pub fret: u8,
    /// The lowest string it holds, its place from the low E string up.
    pub low: usize,
    /// The highest string it holds, above `low`.
    pub high: usize,
}

/// Where a fingering comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// The table of open chords.
    Open,
    /// The E shape, the root on the low E string.
    E,
    /// The A shape, the root on the A string.
    A,
    /// Frets given by hand.
    Given,
}

impl Shape {
    /// Its name, as the answer gives it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::E => "E shape",
            Self::A => "A shape",
            Self::Given => "given",
        }
    }
}

/// A fingering: a fret for each string from the low E string up, `None` for a muted one and 0 for an open one, with
/// its fingers and its barre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingering {
    /// Each string's fret, from the low E string up.
    pub frets: [Option<u8>; 6],
    /// The finger, 1 to 4, of each fretted note, from the low E string up; `None` for the whole when it needs more
    /// than four fingers, and none are drawn.
    pub fingers: Option<[Option<u8>; 6]>,
    /// The barre, when a finger lies across strings.
    pub barre: Option<Barre>,
    /// Where it comes from.
    pub shape: Shape,
}

impl Fingering {
    /// The fingering of frets given by hand, with their fingers worked out ([`fingers_for`]).
    pub fn given(frets: [Option<u8>; 6]) -> Self {
        let (fingers, barre) = fingers_for(&frets);
        Self {
            frets,
            fingers,
            barre,
            shape: Shape::Given,
        }
    }

    /// The strings that sound, each with its fret, from the low E string up.
    pub fn sounding(&self) -> impl Iterator<Item = (usize, u8)> + '_ {
        self.frets
            .iter()
            .enumerate()
            .filter_map(|(string, fret)| fret.map(|fret| (string, fret)))
    }

    /// The pitch classes it sounds.
    pub fn pitches(&self) -> BTreeSet<u8> {
        self.sounding()
            .map(|(string, fret)| pitch(string, fret))
            .collect()
    }

    /// The string that sounds its lowest note, which is the lowest string that sounds unless an open string sounds
    /// under a fretted one below it; `None` when no string sounds.
    pub fn lowest(&self) -> Option<usize> {
        self.sounding()
            .min_by_key(|(string, fret)| (OPEN_NOTES[*string] + fret, *string))
            .map(|(string, _)| string)
    }

    /// Its frets as written: a character a string from the low E string up, `x` for a muted one, such as `x02020`;
    /// or, when a fret is past 9, the frets with dashes between them, such as `x-10-12-12-12-10`.
    pub fn frets_text(&self) -> String {
        let each: Vec<String> = self
            .frets
            .iter()
            .map(|fret| fret.map_or_else(|| "x".to_owned(), |fret| fret.to_string()))
            .collect();
        if self.frets.iter().flatten().any(|fret| *fret > 9) {
            each.join("-")
        } else {
            each.concat()
        }
    }

    /// Its fingers as written: a character a string from the low E string up, `-` for none, such as `--2-3-`; `None`
    /// when none are drawn.
    pub fn fingers_text(&self) -> Option<String> {
        self.fingers.map(|fingers| {
            fingers
                .iter()
                .map(|finger| finger.map_or('-', |finger| char::from(b'0' + finger)))
                .collect()
        })
    }

    /// The frets a box shows it with: the first, 1 when it starts at the nut, and how many, 4, or 5 when it needs
    /// them. A fingering whose notes reach no higher than the fourth fret starts at the nut; any other at its lowest
    /// fretted note. One that needs more than [`MOST_SHOWN`] cannot be drawn, and gives their count.
    pub fn shown(&self) -> (u8, u8) {
        let fretted = self.frets.iter().flatten().filter(|fret| **fret > 0);
        let (Some(low), Some(high)) = (fretted.clone().min(), fretted.max()) else {
            return (1, 4);
        };
        let first = if *high <= 4 { 1 } else { *low };
        (first, (high - first + 1).max(4))
    }

    /// The same fingering with every string below `string` muted, its fingers with them; a barre that held one of
    /// them holds the strings left at its fret, or is a single finger when one is left.
    fn muted_below(&self, string: usize) -> Self {
        let mut made = self.clone();
        for below in 0..string {
            made.frets[below] = None;
            if let Some(fingers) = &mut made.fingers {
                fingers[below] = None;
            }
        }
        if let Some(barre) = made.barre
            && barre.low < string
        {
            let held: Vec<usize> = (string..6)
                .filter(|at| {
                    made.frets[*at] == Some(barre.fret)
                        && made
                            .fingers
                            .is_some_and(|fingers| fingers[*at] == Some(barre.finger))
                })
                .collect();
            made.barre = match (held.first(), held.last()) {
                (Some(low), Some(high)) if low < high => Some(Barre {
                    low: *low,
                    high: *high,
                    ..barre
                }),
                _ => None,
            };
        }
        made
    }
}

/// The pitch class `string`, from the low E string up, sounds at `fret`.
pub fn pitch(string: usize, fret: u8) -> u8 {
    (OPEN_PITCHES[string] + fret % 12) % 12
}

/// A barre as [`OPEN`] writes it: the finger, the fret, and the strings from and to, numbered as guitarists number
/// them, 6 the low E string.
pub type WrittenBarre = (u8, u8, usize, usize);

/// The open fingerings, by chord: the frets from the low E string up, `x` for a muted string; the fingers likewise,
/// `-` for none; and the barre, when there is one ([`WrittenBarre`]).
pub const OPEN: [(&str, &str, &str, Option<WrittenBarre>); 33] = [
    ("C", "x32010", "-32-1-", None),
    ("C7", "x32310", "-3241-", None),
    ("Cmaj7", "x32000", "-32---", None),
    ("Cadd9", "x32030", "-21-3-", None),
    ("D", "xx0232", "---132", None),
    ("Dm", "xx0231", "---231", None),
    ("D7", "xx0212", "---213", None),
    ("Dm7", "xx0211", "---211", Some((1, 1, 2, 1))),
    ("Dmaj7", "xx0222", "---123", None),
    ("Dsus2", "xx0230", "---13-", None),
    ("Dsus4", "xx0233", "---134", None),
    ("E", "022100", "-231--", None),
    ("Em", "022000", "-23---", None),
    ("E7", "020100", "-2-1--", None),
    ("Em7", "020000", "-2----", None),
    ("Emaj7", "021100", "-312--", None),
    ("Esus4", "022200", "-234--", None),
    ("E7sus4", "020200", "-2-3--", None),
    ("F", "133211", "134211", Some((1, 1, 6, 1))),
    ("Fmaj7", "xx3210", "--321-", None),
    ("G", "320003", "21---3", None),
    ("G7", "320001", "32---1", None),
    ("Gmaj7", "320002", "32---1", None),
    ("G6", "320000", "32----", None),
    ("A", "x02220", "--123-", None),
    ("Am", "x02210", "--231-", None),
    ("A7", "x02020", "--2-3-", None),
    ("Am7", "x02010", "--2-1-", None),
    ("Amaj7", "x02120", "--213-", None),
    ("Asus2", "x02200", "--12--", None),
    ("Asus4", "x02230", "--123-", None),
    ("A6", "x02222", "--1111", Some((1, 2, 4, 1))),
    ("B7", "x21202", "-213-4", None),
];

/// A movable shape: its quality; its frets relative to the root's fret r, from the low E string up, separated by
/// spaces, `x` for a muted string; its fingers, `-` for none; and its barre, when it has one, as the finger, the fret
/// relative to r, and the strings from and to, numbered as guitarists number them.
#[derive(Debug)]
pub struct Movable {
    /// The quality it plays.
    pub quality: Quality,
    /// Its frets relative to the root's fret.
    frets: &'static str,
    /// Its fingers.
    fingers: &'static str,
    /// Its barre.
    barre: Option<(u8, i8, usize, usize)>,
}

/// A movable shape as the tables below write it.
const fn movable(
    quality: Quality,
    frets: &'static str,
    fingers: &'static str,
    barre: Option<(u8, i8, usize, usize)>,
) -> Movable {
    Movable {
        quality,
        frets,
        fingers,
        barre,
    }
}

/// The barre of most shapes: the first finger across every string from `from` to the high E string, at the root's fret.
const ACROSS_6: Option<(u8, i8, usize, usize)> = Some((1, 0, 6, 1));

/// The first finger across the A string to the high E string, at the root's fret.
const ACROSS_5: Option<(u8, i8, usize, usize)> = Some((1, 0, 5, 1));

/// The E shapes: the root at fret r on the low E string.
pub const E_SHAPES: [Movable; 11] = [
    movable(Quality::Major, "0 2 2 1 0 0", "134211", ACROSS_6),
    movable(Quality::Minor, "0 2 2 0 0 0", "134111", ACROSS_6),
    movable(Quality::Seventh, "0 2 0 1 0 0", "131211", ACROSS_6),
    movable(Quality::MinorSeventh, "0 2 0 0 0 0", "131111", ACROSS_6),
    movable(Quality::MajorSeventh, "0 x 1 1 0 x", "1-342-", None),
    movable(
        Quality::MinorSixth,
        "0 x -1 0 0 0",
        "2-1333",
        Some((3, 0, 3, 1)),
    ),
    movable(Quality::Sus4, "0 2 2 2 0 0", "123411", ACROSS_6),
    movable(Quality::SeventhSus4, "0 2 0 2 0 0", "131411", ACROSS_6),
    movable(Quality::HalfDiminished, "0 x 0 0 -1 x", "2-341-", None),
    movable(
        Quality::DiminishedSeventh,
        "0 x -1 0 -1 x",
        "2-131-",
        Some((1, -1, 4, 2)),
    ),
    movable(Quality::Power, "0 2 2 x x x", "134---", None),
];

/// The A shapes: the root at fret r on the A string.
pub const A_SHAPES: [Movable; 16] = [
    movable(Quality::Major, "x 0 2 2 2 0", "-12341", ACROSS_5),
    movable(Quality::Minor, "x 0 2 2 1 0", "-13421", ACROSS_5),
    movable(Quality::Seventh, "x 0 2 0 2 0", "-13141", ACROSS_5),
    movable(Quality::MinorSeventh, "x 0 2 0 1 0", "-13121", ACROSS_5),
    movable(Quality::MajorSeventh, "x 0 2 1 2 0", "-13241", ACROSS_5),
    movable(Quality::Sus2, "x 0 2 2 0 0", "-13411", ACROSS_5),
    movable(Quality::Sus4, "x 0 2 2 3 0", "-12341", ACROSS_5),
    movable(Quality::SeventhSus4, "x 0 2 0 3 0", "-13141", ACROSS_5),
    movable(Quality::Sixth, "x 0 2 2 2 2", "-13333", Some((3, 2, 4, 1))),
    movable(Quality::Ninth, "x 0 -1 0 0 0", "-21333", Some((3, 0, 3, 1))),
    movable(Quality::AddNine, "x 0 -1 x 0 0", "-21-34", None),
    movable(Quality::HalfDiminished, "x 0 1 0 1 x", "-1324-", None),
    movable(Quality::DiminishedSeventh, "x 0 1 -1 1 x", "-2314-", None),
    movable(Quality::Diminished, "x 0 1 2 1 x", "-1243-", None),
    movable(Quality::Augmented, "x 0 -1 -2 -2 x", "-4312-", None),
    movable(Quality::Power, "x 0 2 2 x x", "-134--", None),
];

/// Fingers as the tables write them, a character a string from the low E string up, `-` for none.
fn written_fingers(fingers: &str) -> [Option<u8>; 6] {
    let mut read = [None; 6];
    for (string, finger) in fingers.bytes().take(6).enumerate() {
        read[string] = finger.is_ascii_digit().then(|| finger - b'0');
    }
    read
}

/// The barre a table writes as the finger, the fret, and the strings from and to, numbered as guitarists number them.
fn written_barre((finger, fret, from, to): WrittenBarre) -> Barre {
    Barre {
        finger,
        fret,
        low: 6 - from,
        high: 6 - to,
    }
}

impl Movable {
    /// Its frets relative to the root's fret, from the low E string up.
    fn offsets(&self) -> [Option<i8>; 6] {
        let mut read = [None; 6];
        for (string, word) in self.frets.split(' ').take(6).enumerate() {
            read[string] = word.parse().ok();
        }
        read
    }

    /// It placed for the root of pitch class `root`, on the string `string`, from the low E string up, as `shape`: at
    /// the root's fret r from 1 to 12, or at r + 12 when one of its frets would be below the nut. A finger it puts on
    /// a string that is open there, as at r - 1 when r is 1, is no finger: its fingers are then worked out as given
    /// frets' are ([`fingers_for`]).
    fn at(&self, root: u8, string: usize, shape: Shape) -> Fingering {
        let offsets = self.offsets();
        let mut fret = i16::from((root + 12 - OPEN_PITCHES[string] + 11) % 12 + 1);
        if offsets
            .iter()
            .flatten()
            .any(|offset| fret + i16::from(*offset) < 0)
        {
            fret += 12;
        }
        let frets = offsets.map(|offset| offset.map(|offset| (fret + i16::from(offset)) as u8));
        let fingers = written_fingers(self.fingers);
        let barre = self.barre.map(|(finger, offset, from, to)| Barre {
            finger,
            fret: (fret + i16::from(offset)) as u8,
            low: 6 - from,
            high: 6 - to,
        });
        let open_held = (0..6).any(|at| frets[at] == Some(0) && fingers[at].is_some())
            || barre.is_some_and(|barre| barre.fret == 0);
        if open_held {
            return Fingering {
                shape,
                ..Fingering::given(frets)
            };
        }
        Fingering {
            frets,
            fingers: Some(fingers),
            barre,
            shape,
        }
    }
}

/// The frets a table writes, a character a string from the low E string up, `x` for a muted one.
fn written_frets(frets: &str) -> [Option<u8>; 6] {
    let mut read = [None; 6];
    for (string, fret) in frets.bytes().take(6).enumerate() {
        read[string] = fret.is_ascii_digit().then(|| fret - b'0');
    }
    read
}

/// The fingerings of the chord of root `root`, a pitch class, and quality `quality`, with no bass of its own: the open
/// one when [`OPEN`] has it, then the shapes, lower on the neck first, by the lowest fret each holds, the E shape
/// before the A shape at the same fret; one whose frets another before it has is given once.
fn plain(root: u8, quality: Quality) -> Vec<Fingering> {
    let mut all: Vec<Fingering> = OPEN
        .iter()
        .filter(|(name, ..)| {
            Chord::read(name)
                .is_ok_and(|chord| chord.root.pitch() == root && chord.quality == quality)
        })
        .map(|(_, frets, fingers, barre)| Fingering {
            frets: written_frets(frets),
            fingers: Some(written_fingers(fingers)),
            barre: barre.map(written_barre),
            shape: Shape::Open,
        })
        .collect();
    let mut shapes: Vec<Fingering> = E_SHAPES
        .iter()
        .filter(|shape| shape.quality == quality)
        .map(|shape| shape.at(root, 0, Shape::E))
        .chain(
            A_SHAPES
                .iter()
                .filter(|shape| shape.quality == quality)
                .map(|shape| shape.at(root, 1, Shape::A)),
        )
        .collect();
    shapes.sort_by_key(|fingering| {
        let lowest = fingering
            .frets
            .iter()
            .flatten()
            .filter(|fret| **fret > 0)
            .min()
            .copied();
        (lowest.unwrap_or(0), fingering.shape == Shape::A)
    });
    for shape in shapes {
        if all.iter().all(|fingering| fingering.frets != shape.frets) {
            all.push(shape);
        }
    }
    all
}

/// Every fingering the kit knows for `chord`, its first the one a box shows by default: for a chord with no bass, its
/// open one, then its shapes up the neck ([`plain`]); for a slash chord, the one [`over`] makes from each of those, in
/// their order, each once. Those with fingers come before those without, so that the default has fingers when one of
/// them has. None when the kit knows none, as for a slash chord whose bass no fingering can take.
pub fn fingerings(chord: &Chord) -> Vec<Fingering> {
    let plain = plain(chord.root.pitch(), chord.quality);
    if chord.bass.is_none() {
        return plain;
    }
    let mut all: Vec<Fingering> = Vec::new();
    for made in plain.iter().filter_map(|fingering| over(fingering, chord)) {
        if all.iter().all(|fingering| fingering.frets != made.frets) {
            all.push(made);
        }
    }
    // A stable sort: each part keeps its order.
    all.sort_by_key(|fingering| fingering.fingers.is_none());
    all
}

/// The lowest fret from the nut up at which `string`, its place from the low E string up, sounds the pitch class
/// `bass` within reach of the fretted notes `others`, no more than 3 frets from each, or open.
fn reach(string: usize, bass: u8, others: &[u8]) -> Option<u8> {
    (0..=MOST_FRET).find(|fret| {
        pitch(string, *fret) == bass
            && (*fret == 0 || others.iter().all(|other| other.abs_diff(*fret) <= 3))
    })
}

/// The fingering of the slash chord `chord` made from `fingering`, one of its chord's, by the first of three rules that
/// makes one:
///
/// 1. when the bass already sounds on a string with three sounding strings or more above it, the lowest such string,
///    with every string below it muted (G/B x20003, C/E xx2010, F/C x33211);
/// 2. else with the bass on a muted string below the lowest that sounds, the nearest first, at a fret within the
///    shape's reach, no more than 3 frets from each of its other fretted notes, or open (D/F# 2x0232, C/G 332010,
///    Am/G 302210);
/// 3. else with the bass put on a string that sounds, the lowest first while three sounding strings or more stay above
///    it, in place of its note, at a fret within reach of the fretted notes above it or open, every string below it
///    muted (Am/C x32210, F/A x03211, E/G# 422100, Bb/D xx0331).
///
/// The second and the third work its fingers out again ([`fingers_for`]). What each makes counts only when it sounds
/// the chord, its bass the lowest note ([`sounds`]); `None` when none does.
pub fn over(fingering: &Fingering, chord: &Chord) -> Option<Fingering> {
    let bass = chord.lowest();
    let sounding: Vec<usize> = fingering.sounding().map(|(string, _)| string).collect();
    let above = |string: usize| sounding.iter().filter(|above| **above > string).count();
    let held = sounding.iter().copied().find(|string| {
        fingering.frets[*string].is_some_and(|fret| pitch(*string, fret) == bass)
            && above(*string) >= 3
    });
    if let Some(string) = held {
        let made = fingering.muted_below(string);
        if sounds(chord, &made) {
            return Some(made);
        }
    }
    let made_of = |frets: [Option<u8>; 6]| Fingering {
        shape: fingering.shape,
        ..Fingering::given(frets)
    };
    let lowest = *sounding.first()?;
    let fretted: Vec<u8> = fingering
        .frets
        .iter()
        .flatten()
        .copied()
        .filter(|fret| *fret > 0)
        .collect();
    for string in (0..lowest).rev() {
        if let Some(fret) = reach(string, bass, &fretted) {
            let mut frets = fingering.frets;
            frets[string] = Some(fret);
            let made = made_of(frets);
            if sounds(chord, &made) {
                return Some(made);
            }
        }
    }
    for string in sounding
        .iter()
        .copied()
        .take_while(|string| above(*string) >= 3)
    {
        let others: Vec<u8> = fingering.frets[string + 1..]
            .iter()
            .flatten()
            .copied()
            .filter(|fret| *fret > 0)
            .collect();
        if let Some(fret) = reach(string, bass, &others) {
            let mut frets = fingering.frets;
            frets[..string].fill(None);
            frets[string] = Some(fret);
            let made = made_of(frets);
            if sounds(chord, &made) {
                return Some(made);
            }
        }
    }
    None
}

/// Whether `fingering` sounds `chord`: its lowest note the chord's, the bass of a slash chord or else the root; no
/// pitch class the chord lacks; and every one the chord has, but that a seventh or ninth chord may leave out its
/// perfect fifth when the fifth is not its bass ([`Quality::fifth_may_go`]).
pub fn sounds(chord: &Chord, fingering: &Fingering) -> bool {
    let heard = fingering.pitches();
    let needed = chord.pitches();
    let fifth = chord.root.up(Degree::FIFTH).pitch();
    let may_go =
        |pitch: u8| chord.quality.fifth_may_go() && pitch == fifth && chord.lowest() != fifth;
    let lowest = fingering
        .lowest()
        .and_then(|string| fingering.frets[string].map(|fret| pitch(string, fret)));
    lowest == Some(chord.lowest())
        && heard.is_subset(&needed)
        && needed
            .iter()
            .all(|pitch| heard.contains(pitch) || may_go(*pitch))
}

/// The fingers of frets given by hand, from the low E string up, and the barre among them: the first finger across
/// the strings at the lowest fret when two or more take it and every string between them is fretted there or higher;
/// then one finger a fret from there, a second note at one fret, from the low string up, taking the next finger. When
/// that needs a fifth finger, each note after the barre takes the next finger instead, by fret and then from the low
/// string up, as the A shape's x35553 takes -12341. Past four fingers even so, none: `None`, and no barre.
pub fn fingers_for(frets: &[Option<u8>; 6]) -> (Option<[Option<u8>; 6]>, Option<Barre>) {
    let mut fingers = [None; 6];
    let fretted: Vec<(usize, u8)> = frets
        .iter()
        .enumerate()
        .filter_map(|(string, fret)| fret.filter(|fret| *fret > 0).map(|fret| (string, fret)))
        .collect();
    let (Some(lowest), Some(highest)) = (
        fretted.iter().map(|(_, fret)| *fret).min(),
        fretted.iter().map(|(_, fret)| *fret).max(),
    ) else {
        return (Some(fingers), None);
    };
    let mut barre = None;
    let mut first = 1;
    let at_lowest: Vec<usize> = fretted
        .iter()
        .filter(|(_, fret)| *fret == lowest)
        .map(|(string, _)| *string)
        .collect();
    if let (Some(&low), Some(&high)) = (at_lowest.first(), at_lowest.last())
        && low < high
        && (low..=high).all(|string| frets[string].is_some_and(|fret| fret >= lowest))
    {
        barre = Some(Barre {
            finger: 1,
            fret: lowest,
            low,
            high,
        });
        for string in at_lowest {
            fingers[string] = Some(1);
        }
        first = 2;
    }
    let barred = fingers;
    // One finger a fret, and then, when that runs past four, the next finger each.
    for a_fret in [true, false] {
        fingers = barred;
        let mut next = first;
        for fret in lowest..=highest {
            for (string, _) in fretted.iter().filter(|(_, at)| *at == fret) {
                if fingers[*string].is_none() {
                    let finger = if a_fret {
                        next.max(1 + fret - lowest)
                    } else {
                        next
                    };
                    fingers[*string] = Some(finger);
                    next = finger + 1;
                }
            }
        }
        if fingers.iter().flatten().all(|finger| *finger <= 4) {
            return (Some(fingers), barre);
        }
    }
    (None, None)
}

/// The frets `text` gives, from the low E string up: six characters, a digit or `x` each, such as `x02210`; or six
/// frets with dashes between them, such as `x-10-12-12-12-10`, each a whole number up to [`MOST_FRET`] or `x`. What is
/// wrong with it otherwise.
pub fn read_frets(text: &str) -> Result<[Option<u8>; 6], String> {
    let parts: Vec<&str> = if text.contains('-') {
        text.split('-').collect()
    } else {
        text.char_indices()
            .map(|(at, character)| &text[at..at + character.len_utf8()])
            .collect()
    };
    if parts.len() != 6 {
        return Err(format!(
            "it gives {} strings, and a guitar has 6: give a fret or x for each, from the low E string up",
            parts.len()
        ));
    }
    let mut frets = [None; 6];
    for (string, part) in parts.into_iter().enumerate() {
        frets[string] = match part {
            "x" | "X" => None,
            digits if !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()) => {
                match digits.parse::<u8>() {
                    Ok(fret) if fret <= MOST_FRET => Some(fret),
                    _ => {
                        return Err(format!(
                            "its fret `{digits}` is past the {MOST_FRET}th, the last the kit draws"
                        ));
                    }
                }
            }
            other => return Err(format!("`{other}` is neither a fret nor x")),
        };
    }
    Ok(frets)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit::guitar::theory::Note;

    /// The chord `word` names.
    fn chord(word: &str) -> Chord {
        Chord::read(word).unwrap()
    }

    /// The frets of each fingering of the chord `word`, as written.
    fn frets(word: &str) -> Vec<String> {
        fingerings(&chord(word))
            .iter()
            .map(Fingering::frets_text)
            .collect()
    }

    /// What is wrong with `fingering` as a fingering of `chord`, by the rules every fingering keeps: it sounds the
    /// chord's pitch classes, a seventh or ninth chord's perfect fifth allowed out; its lowest note is the chord's
    /// lowest; its fingers are 1 to 4, one on each fretted note and none on an open or muted string; a finger holds two
    /// strings only as the barre at one fret, every string between fretted there or higher; and a box can draw it.
    /// Worked out here on its own, apart from [`sounds`].
    fn faults(chord: &Chord, fingering: &Fingering) -> Vec<String> {
        let mut faults = Vec::new();
        let name = format!("{} {}", chord.name(), fingering.frets_text());
        let heard: BTreeSet<u8> = fingering
            .sounding()
            .map(|(string, fret)| (OPEN_PITCHES[string] + fret) % 12)
            .collect();
        let mut needed: BTreeSet<u8> = chord.notes().iter().map(|note| note.pitch()).collect();
        needed.extend(chord.bass.map(Note::pitch));
        let fifth = (chord.root.pitch() + 7) % 12;
        let allowed: BTreeSet<u8> = needed
            .iter()
            .copied()
            .filter(|pitch| {
                !(*pitch == fifth
                    && chord.quality.fifth_may_go()
                    && chord.bass.is_none_or(|bass| bass.pitch() != fifth))
            })
            .collect();
        if !(heard.is_subset(&needed) && allowed.is_subset(&heard)) {
            faults.push(format!("{name} sounds {heard:?}, not {needed:?}"));
        }
        let notes: Vec<u8> = fingering
            .sounding()
            .map(|(string, fret)| OPEN_NOTES[string] + fret)
            .collect();
        let lowest = notes.iter().min().map(|note| note % 12);
        if lowest != Some(chord.bass.unwrap_or(chord.root).pitch()) {
            faults.push(format!("{name}: its lowest note is {lowest:?}"));
        }
        if fingering.shown().1 > MOST_SHOWN {
            faults.push(format!("{name}: spans {:?}", fingering.shown()));
        }
        // Only frets given by hand may need more than four fingers, and be drawn without them.
        let Some(fingers) = fingering.fingers else {
            if fingering.shape != Shape::Given {
                faults.push(format!("{name}: no fingers"));
            }
            return faults;
        };
        for (string, (finger, fret)) in fingers.into_iter().zip(fingering.frets).enumerate() {
            let fretted = fret.is_some_and(|fret| fret > 0);
            match finger {
                Some(finger) if !(1..=4).contains(&finger) => {
                    faults.push(format!("{name}: finger {finger}"));
                }
                Some(_) if !fretted => faults.push(format!("{name}: a finger on string {string}")),
                None if fretted => faults.push(format!("{name}: no finger on string {string}")),
                _ => {}
            }
        }
        for finger in 1..=4 {
            let held: Vec<usize> = (0..6).filter(|at| fingers[*at] == Some(finger)).collect();
            if held.len() < 2 {
                continue;
            }
            let Some(barre) = fingering.barre.filter(|barre| barre.finger == finger) else {
                faults.push(format!(
                    "{name}: finger {finger} holds {held:?} with no barre"
                ));
                continue;
            };
            let at_fret = held
                .iter()
                .all(|string| fingering.frets[*string] == Some(barre.fret));
            let between = (barre.low..=barre.high)
                .all(|string| fingering.frets[string].is_some_and(|fret| fret >= barre.fret));
            let ends = held.first() == Some(&barre.low) && held.last() == Some(&barre.high);
            if !(at_fret && between && ends) {
                faults.push(format!("{name}: barre {barre:?} over {held:?}"));
            }
        }
        if let Some(barre) = fingering.barre
            && (barre.low >= barre.high || fingers[barre.low] != Some(barre.finger))
        {
            faults.push(format!("{name}: barre {barre:?}"));
        }
        faults
    }

    /// Every root, spelled with sharps and with flats.
    const ROOTS: [&str; 17] = [
        "C", "C#", "Db", "D", "D#", "Eb", "E", "F", "F#", "Gb", "G", "G#", "Ab", "A", "A#", "Bb",
        "B",
    ];

    #[test]
    fn every_fingering_of_every_chord_sounds_it_from_its_root_with_four_fingers_at_most() {
        let mut found = Vec::new();
        let mut counted = 0;
        for root in ROOTS {
            for quality in Quality::ALL {
                let chord = chord(&format!("{root}{}", quality.suffix()));
                let all = fingerings(&chord);
                assert!(
                    (1..=3).contains(&all.len()),
                    "{} has {} fingerings",
                    chord.name(),
                    all.len()
                );
                for fingering in &all {
                    found.extend(faults(&chord, fingering));
                    counted += 1;
                }
                // The open one first, then lower on the neck first; none twice.
                let lowest: Vec<u8> = all
                    .iter()
                    .filter(|fingering| fingering.shape != Shape::Open)
                    .map(|fingering| {
                        let fretted = fingering.frets.iter().flatten().filter(|fret| **fret > 0);
                        fretted.min().copied().unwrap_or(0)
                    })
                    .collect();
                assert!(lowest.is_sorted(), "{}: {lowest:?}", chord.name());
                let open = all
                    .iter()
                    .position(|fingering| fingering.shape == Shape::Open);
                assert!(open.is_none_or(|at| at == 0), "{}", chord.name());
                for (at, fingering) in all.iter().enumerate() {
                    assert!(
                        all[..at]
                            .iter()
                            .all(|before| before.frets != fingering.frets),
                        "{}",
                        chord.name()
                    );
                }
            }
        }
        assert!(found.is_empty(), "{}", found.join("\n"));
        // Every quality has a shape at every root, and some chords an open fingering or two shapes besides.
        assert!(counted > 17 * 17 + 17 * 9, "{counted}");
    }

    #[test]
    fn slash_chords_over_each_of_their_notes_sound_them_from_the_bass() {
        // Of the slash chords over each note of these chords, the one the kit refuses, and the fingerings it draws
        // without fingers, as more than four would be needed: each after every fingering of its chord that has them.
        const REFUSED: [&str; 1] = ["Cmaj7/B"];
        const FINGERLESS: [(&str, &str); 7] = [
            ("G/B", "x25433"),
            ("D/F#", "x-9-12-11-10-10"),
            ("Am/C", "x-15-14-14-13-12"),
            ("Em/G", "x-10-9-9-8-7"),
            ("A7/C#", "x45655"),
            ("Bb/D", "x58766"),
            ("E7/G#", "x-11-12-13-12-12"),
        ];
        let mut found = Vec::new();
        let (mut made, mut refused, mut fingerless) = (0, Vec::new(), Vec::new());
        for name in [
            "C", "G", "D", "Am", "Em", "F", "A7", "Bb", "F#m", "Cmaj7", "E7", "Dm7",
        ] {
            for bass in chord(name).notes() {
                let slash = chord(&format!("{name}/{}", bass.name()));
                let all = fingerings(&slash);
                if all.is_empty() {
                    refused.push(slash.name());
                }
                assert!(
                    all.iter()
                        .map(|fingering| fingering.fingers.is_none())
                        .is_sorted(),
                    "{}: those with fingers first",
                    slash.name()
                );
                for fingering in &all {
                    let mut faults = faults(&slash, fingering);
                    if fingering.fingers.is_none() {
                        fingerless.push((slash.name(), fingering.frets_text()));
                        faults.retain(|fault| !fault.ends_with(": no fingers"));
                    }
                    found.extend(faults);
                    made += 1;
                }
            }
        }
        assert!(found.is_empty(), "{}", found.join("\n"));
        assert!(made > 70, "{made}");
        assert_eq!(refused, REFUSED);
        let fingerless: Vec<(&str, &str)> = fingerless
            .iter()
            .map(|(name, frets)| (name.as_str(), frets.as_str()))
            .collect();
        assert_eq!(fingerless, FINGERLESS);
        // The ones every guitarist knows, as the kit makes them first: by the bass that already sounds, by the bass
        // added below, and by the bass put on a string that sounds, the strings below it muted.
        for (name, first, fingers) in [
            ("G/B", "x20003", "-1---3"),
            ("C/E", "xx2010", "--2-1-"),
            ("F/C", "x33211", "-34211"),
            ("Am/E", "xx2210", "--231-"),
            ("Em/B", "x22000", "-23---"),
            ("D/F#", "2x0232", "1--243"),
            ("C/G", "332010", "342-1-"),
            ("Am/G", "302210", "4-231-"),
            ("A7/G", "302020", "3-1-2-"),
            ("Am/C", "x32210", "-4231-"),
            ("F/A", "x03211", "--3211"),
            ("A/C#", "x42220", "-3111-"),
            ("E/G#", "422100", "4231--"),
            ("Em/G", "322000", "211---"),
            ("Bb/D", "xx0331", "---341"),
            // C7/G's first by the rules, 332310, needs five fingers, so its E shape comes first.
            ("C7/G", "335353", "113141"),
        ] {
            let first_of = &fingerings(&chord(name))[0];
            assert_eq!(
                (first_of.frets_text(), first_of.fingers_text()),
                (first.to_owned(), Some(fingers.to_owned())),
                "{name}"
            );
        }
        assert_eq!(frets("C7/G"), ["335353", "x-10-8-9-8-8", "332310"]);
        // Every triad over its third or its fifth has a fingering.
        for root in ROOTS {
            for quality in ["", "m"] {
                let triad = chord(&format!("{root}{quality}"));
                for bass in &triad.notes()[1..] {
                    let slash = format!("{}/{}", triad.name(), bass.name());
                    assert!(!fingerings(&chord(&slash)).is_empty(), "{slash}");
                }
            }
        }
        // Basses with two accidentals, as the kit spells them.
        assert_eq!(frets("Cdim7/Bbb"), ["53424x"]);
        assert_eq!(frets("G#aug/D##"), ["0-11-10-9-9-x"]);
        // F/C keeps the barre across the strings it still holds at the first fret.
        let f_over_c = &fingerings(&chord("F/C"))[0];
        assert_eq!(
            f_over_c.barre,
            Some(Barre {
                finger: 1,
                fret: 1,
                low: 4,
                high: 5
            })
        );
        for slash in ["Am/G", "D/F#", "C/E", "G/B", "Am/C", "Bb/D", "Cdim7/Bbb"] {
            for fingering in fingerings(&chord(slash)) {
                assert!(sounds(&chord(slash), &fingering), "{slash}");
            }
        }
    }

    /// A movable shape as the design writes it: its frets relative to the root's fret r, its fingers, and its barre.
    fn shape_text(shape: &Movable) -> String {
        let frets: Vec<String> = shape
            .offsets()
            .iter()
            .map(|offset| match offset {
                None => "x".to_owned(),
                Some(0) => "r".to_owned(),
                Some(offset) => format!("r{offset:+}"),
            })
            .collect();
        let barre = shape.barre.map_or_else(
            || "no barre".to_owned(),
            |(finger, offset, from, to)| {
                let at = if offset == 0 {
                    "r".to_owned()
                } else {
                    format!("r{offset:+}")
                };
                format!("barre {finger} at {at} over {from}-{to}")
            },
        );
        let quality = match shape.quality {
            Quality::Major => "maj",
            quality => quality.suffix(),
        };
        format!("{quality} {} {}, {barre}", frets.join(" "), shape.fingers)
    }

    #[test]
    fn the_e_and_a_shapes_are_the_designs_shape_by_shape() {
        let e: Vec<String> = E_SHAPES.iter().map(shape_text).collect();
        assert_eq!(
            e.join("\n"),
            "maj r r+2 r+2 r+1 r r 134211, barre 1 at r over 6-1\n\
             m r r+2 r+2 r r r 134111, barre 1 at r over 6-1\n\
             7 r r+2 r r+1 r r 131211, barre 1 at r over 6-1\n\
             m7 r r+2 r r r r 131111, barre 1 at r over 6-1\n\
             maj7 r x r+1 r+1 r x 1-342-, no barre\n\
             m6 r x r-1 r r r 2-1333, barre 3 at r over 3-1\n\
             sus4 r r+2 r+2 r+2 r r 123411, barre 1 at r over 6-1\n\
             7sus4 r r+2 r r+2 r r 131411, barre 1 at r over 6-1\n\
             m7b5 r x r r r-1 x 2-341-, no barre\n\
             dim7 r x r-1 r r-1 x 2-131-, barre 1 at r-1 over 4-2\n\
             5 r r+2 r+2 x x x 134---, no barre"
        );
        let a: Vec<String> = A_SHAPES.iter().map(shape_text).collect();
        assert_eq!(
            a.join("\n"),
            "maj x r r+2 r+2 r+2 r -12341, barre 1 at r over 5-1\n\
             m x r r+2 r+2 r+1 r -13421, barre 1 at r over 5-1\n\
             7 x r r+2 r r+2 r -13141, barre 1 at r over 5-1\n\
             m7 x r r+2 r r+1 r -13121, barre 1 at r over 5-1\n\
             maj7 x r r+2 r+1 r+2 r -13241, barre 1 at r over 5-1\n\
             sus2 x r r+2 r+2 r r -13411, barre 1 at r over 5-1\n\
             sus4 x r r+2 r+2 r+3 r -12341, barre 1 at r over 5-1\n\
             7sus4 x r r+2 r r+3 r -13141, barre 1 at r over 5-1\n\
             6 x r r+2 r+2 r+2 r+2 -13333, barre 3 at r+2 over 4-1\n\
             9 x r r-1 r r r -21333, barre 3 at r over 3-1\n\
             add9 x r r-1 x r r -21-34, no barre\n\
             m7b5 x r r+1 r r+1 x -1324-, no barre\n\
             dim7 x r r+1 r-1 r+1 x -2314-, no barre\n\
             dim x r r+1 r+2 r+1 x -1243-, no barre\n\
             aug x r r-1 r-2 r-2 x -4312-, no barre\n\
             5 x r r+2 r+2 x x -134--, no barre"
        );
        // Typed as frets, G's shapes, the E shape's at the third fret and the A shape's at the tenth, get the fingers
        // and the barre the shape has; but for five, whose fingers no rule for frets given finds, as the A shape's 6
        // lays the third finger across four strings: their own are drawn, and frets typed get others or none.
        let others = [
            ("E", "m6"),
            ("A", "6"),
            ("A", "9"),
            ("A", "m7b5"),
            ("A", "aug"),
        ];
        for (kind, shapes, string) in [("E", &E_SHAPES[..], 0), ("A", &A_SHAPES[..], 1)] {
            for shape in shapes {
                let placed = shape.at(7, string, Shape::Given);
                let typed = Fingering::given(placed.frets);
                let same = (typed.fingers, typed.barre) == (placed.fingers, placed.barre);
                let other = others.contains(&(kind, shape.quality.suffix()));
                assert!(same != other, "{kind} {}", shape_text(shape));
            }
        }
    }

    #[test]
    fn the_open_table_is_the_designs_shape_by_shape() {
        let table: Vec<String> = OPEN
            .iter()
            .map(|(name, frets, fingers, barre)| {
                let barre = barre.map_or_else(String::new, |(finger, fret, from, to)| {
                    format!(", barre {finger} at {fret} over {from}-{to}")
                });
                format!("{name} {frets} {fingers}{barre}")
            })
            .collect();
        assert_eq!(
            table.join("\n"),
            "C x32010 -32-1-\nC7 x32310 -3241-\nCmaj7 x32000 -32---\nCadd9 x32030 -21-3-\nD xx0232 ---132\n\
             Dm xx0231 ---231\nD7 xx0212 ---213\nDm7 xx0211 ---211, barre 1 at 1 over 2-1\nDmaj7 xx0222 ---123\n\
             Dsus2 xx0230 ---13-\nDsus4 xx0233 ---134\nE 022100 -231--\nEm 022000 -23---\nE7 020100 -2-1--\n\
             Em7 020000 -2----\nEmaj7 021100 -312--\nEsus4 022200 -234--\nE7sus4 020200 -2-3--\n\
             F 133211 134211, barre 1 at 1 over 6-1\nFmaj7 xx3210 --321-\nG 320003 21---3\nG7 320001 32---1\n\
             Gmaj7 320002 32---1\nG6 320000 32----\nA x02220 --123-\nAm x02210 --231-\nA7 x02020 --2-3-\n\
             Am7 x02010 --2-1-\nAmaj7 x02120 --213-\nAsus2 x02200 --12--\nAsus4 x02230 --123-\n\
             A6 x02222 --1111, barre 1 at 2 over 4-1\nB7 x21202 -213-4"
        );
        // Each is the first fingering of its chord, as the table writes it, and sounds it.
        for (name, written, fingers, barre) in OPEN {
            let chord = chord(name);
            let first = &fingerings(&chord)[0];
            assert_eq!(first.shape, Shape::Open, "{name}");
            assert_eq!(first.frets_text(), written, "{name}");
            assert_eq!(first.fingers_text().as_deref(), Some(fingers), "{name}");
            assert_eq!(first.barre, barre.map(written_barre), "{name}");
            assert_eq!(faults(&chord, first), Vec::<String>::new());
        }
    }

    #[test]
    fn six_shapes_land_note_by_note_where_the_design_puts_them() {
        for (name, shape, frets, fingers, barre) in [
            // The E shape's major at r = 6, Bb on the low E string's sixth fret: 6 8 8 7 6 6, 134211.
            ("Bb", Shape::E, "688766", "134211", Some((1, 6, 6, 1))),
            // Its m6 at r = 5, A: 5 x 4 5 5 5, 2-1333, the third finger across the G string to the high E string.
            ("Am6", Shape::E, "5x4555", "2-1333", Some((3, 5, 3, 1))),
            // Its dim7 at r = 8, C: 8 x 7 8 7 x, 2-131-, the first finger across the D string to the B string.
            ("Cdim7", Shape::E, "8x787x", "2-131-", Some((1, 7, 4, 2))),
            // The A shape's minor at r = 2, B: x 2 4 4 3 2, -13421.
            ("Bm", Shape::A, "x24432", "-13421", Some((1, 2, 5, 1))),
            // Its 6 at r = 3, C: x 3 5 5 5 5, -13333, the third finger across the D string to the high E string.
            ("C6", Shape::A, "x35555", "-13333", Some((3, 5, 4, 1))),
            // Its aug at r = 4, C#: x 4 3 2 2 x, -4312-, the first and second fingers side by side at the second fret.
            ("C#aug", Shape::A, "x4322x", "-4312-", None),
        ] {
            let all = fingerings(&chord(name));
            let found = all
                .iter()
                .find(|fingering| fingering.shape == shape)
                .unwrap_or_else(|| panic!("{name}: no {shape:?}"));
            assert_eq!(found.frets_text(), frets, "{name}");
            assert_eq!(found.fingers_text().as_deref(), Some(fingers), "{name}");
            assert_eq!(found.barre, barre.map(written_barre), "{name}");
        }
        // Past the nut by 12: the A shape's aug at r = 1, Bb, would reach r - 2 below it, so it sits at 13.
        let bb_aug = fingerings(&chord("Bbaug"));
        assert_eq!(bb_aug[0].frets_text(), "x-13-12-11-11-x");
        // A shape whose finger falls on an open string, as the E shape's m6 at r = 1, F: its fingers are worked out.
        let fm6 = &fingerings(&chord("Fm6"))[0];
        assert_eq!(
            (fm6.frets_text(), fm6.fingers_text()),
            ("1x0111".to_owned(), Some("1--234".to_owned()))
        );
        // Every chord's first fingering: an open chord's own, else the lower shape.
        assert_eq!(frets("C"), ["x32010", "x35553", "8-10-10-9-8-8"]);
        assert_eq!(frets("E"), ["022100", "x79997", "12-14-14-13-12-12"]);
        assert_eq!(frets("F"), ["133211", "x-8-10-10-10-8"]);
        assert_eq!(frets("Bb7"), ["x13131", "686766"]);
    }

    #[test]
    fn given_frets_get_a_barre_at_the_lowest_fret_then_a_finger_a_fret() {
        let fingers = |text: &str| {
            let fingering = Fingering::given(read_frets(text).unwrap());
            (fingering.fingers_text(), fingering.barre)
        };
        assert_eq!(fingers("x02210"), (Some("--231-".to_owned()), None));
        assert_eq!(fingers("320003"), (Some("21---3".to_owned()), None));
        assert_eq!(fingers("x21202"), (Some("-213-4".to_owned()), None));
        assert_eq!(
            fingers("133211"),
            (
                Some("134211".to_owned()),
                Some(Barre {
                    finger: 1,
                    fret: 1,
                    low: 0,
                    high: 5
                })
            )
        );
        // An open string between the two at the lowest fret: no barre, and a finger each.
        assert_eq!(fingers("x-x-7-0-7-x"), (Some("--1-2-".to_owned()), None));
        // A muted one between them likewise: a barre would sound it.
        assert_eq!(fingers("3x3xxx"), (Some("1-2---".to_owned()), None));
        // A finger a fret, so a gap of a fret skips a finger.
        assert_eq!(fingers("x3x1xx"), (Some("-3-1--".to_owned()), None));
        // When a finger a fret would need a fifth, the next finger each after the barre: the A shape's major and sus4
        // and the E shape's sus4, typed as frets, get the fingers their shapes have.
        let across = |fret: u8, low: usize| {
            Some(Barre {
                finger: 1,
                fret,
                low,
                high: 5,
            })
        };
        assert_eq!(
            fingers("x-3-5-5-5-3"),
            (Some("-12341".to_owned()), across(3, 1))
        );
        assert_eq!(
            fingers("x-10-12-12-12-10"),
            (Some("-12341".to_owned()), across(10, 1))
        );
        assert_eq!(fingers("x35563"), (Some("-12341".to_owned()), across(3, 1)));
        assert_eq!(fingers("577755"), (Some("123411".to_owned()), across(5, 0)));
        // Past four fingers even so: none.
        assert_eq!(fingers("x-5-6-7-8-9"), (None, None));
        assert_eq!(fingers("332310"), (None, None));
        assert_eq!(fingers("000000"), (Some("------".to_owned()), None));
    }

    #[test]
    fn frets_read_as_six_characters_or_six_numbers_with_dashes() {
        assert_eq!(
            read_frets("x02210"),
            Ok([None, Some(0), Some(2), Some(2), Some(1), Some(0)])
        );
        assert_eq!(
            read_frets("X-10-12-12-12-10"),
            Ok([None, Some(10), Some(12), Some(12), Some(12), Some(10)])
        );
        for (text, says) in [
            ("x0221", "gives 5 strings"),
            ("x022100", "gives 7 strings"),
            ("x-1-2", "gives 3 strings"),
            ("x0221y", "`y` is neither"),
            ("x--2-2-1-0", "`` is neither"),
            ("x-0-2-2-1-25", "`25` is past the 24th"),
        ] {
            let error = read_frets(text).unwrap_err();
            assert!(error.contains(says), "{text}: {error}");
        }
        let given = Fingering::given(read_frets("x-10-12-12-12-10").unwrap());
        assert_eq!(given.frets_text(), "x-10-12-12-12-10");
        assert_eq!(given.shown(), (10, 4));
        assert_eq!(
            Fingering::given(read_frets("x35553").unwrap()).shown(),
            (3, 4)
        );
        assert_eq!(
            Fingering::given(read_frets("x24442").unwrap()).shown(),
            (1, 4)
        );
        assert_eq!(
            Fingering::given(read_frets("1xxxx5").unwrap()).shown(),
            (1, 5)
        );
        assert_eq!(
            Fingering::given(read_frets("1xxxx9").unwrap()).shown(),
            (1, 9)
        );
    }

    #[test]
    fn the_lowest_note_is_found_by_its_pitch_not_its_string() {
        // The low E string at the seventh fret, B2, under the open A string, A2.
        let fingering = Fingering::given(read_frets("70xxxx").unwrap());
        assert_eq!(fingering.lowest(), Some(1));
        assert_eq!(number(0), 6);
        assert_eq!(pitch(5, 12), 4);
    }
}
