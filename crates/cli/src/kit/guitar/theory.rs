//! The music of the guitar boards, on paper: notes and how they are spelled, the degrees chords and scales are made
//! of, chord names, scales and keys. Where a note sits on the neck is [`super::voicing`]'s.
//!
//! A note is a letter and an accidental ([`Note`]). A chord, a scale and a key are a root and degrees ([`Degree`]),
//! each spelled from the root: its letter is the root's moved by the degree's number, and its accidental what the
//! semitones need ([`Note::up`]), so that A major is A C# E and Ebdim7 is Eb Gb Bbb Dbb. A key also gives its chords
//! by their numerals ([`Key::chords`]), spells any degree of itself ([`Key::note`]), and spells the chord a song's
//! Roman numeral stands for ([`Numeral`], [`Key::chord_of`]) and the numeral of a chord ([`Key::numeral_of`]).

use std::collections::BTreeSet;

/// The pitch class of each letter's natural, C to B.
const NATURALS: [u8; 7] = [0, 2, 4, 5, 7, 9, 11];

/// The letters, C to B.
const LETTERS: [char; 7] = ['C', 'D', 'E', 'F', 'G', 'A', 'B'];

/// The semitones of each degree of the major scale above its root, 1 to 7.
const MAJOR_STEPS: [u8; 7] = [0, 2, 4, 5, 7, 9, 11];

/// A note as it is spelled: a letter and an accidental, such as C#, Bb or Bbb.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Note {
    /// Its letter, 0 for C to 6 for B.
    letter: u8,
    /// Its accidental: the sharps above 0, the flats below.
    accidental: i8,
}

impl Note {
    /// Its pitch class, 0 for C to 11 for B.
    pub fn pitch(self) -> u8 {
        let natural = i16::from(NATURALS[usize::from(self.letter)]);
        (natural + i16::from(self.accidental)).rem_euclid(12) as u8
    }

    /// Its name, its letter and its accidental: C, C#, Bb, Bbb, F##.
    pub fn name(self) -> String {
        let mut name = LETTERS[usize::from(self.letter)].to_string();
        let sign = if self.accidental > 0 { "#" } else { "b" };
        name.push_str(&sign.repeat(usize::from(self.accidental.unsigned_abs())));
        name
    }

    /// Its name in words, as a caption says it: C, C sharp, B flat, E double flat.
    pub fn words(self) -> String {
        let letter = LETTERS[usize::from(self.letter)];
        match self.accidental {
            0 => letter.to_string(),
            1 => format!("{letter} sharp"),
            -1 => format!("{letter} flat"),
            2 => format!("{letter} double sharp"),
            -2 => format!("{letter} double flat"),
            more if more > 0 => format!("{letter} {more} times sharp"),
            more => format!("{letter} {} times flat", more.unsigned_abs()),
        }
    }

    /// The note a word begins with, and the rest of the word: a letter from A to G, in either case, then up to two
    /// accidentals of one kind, `#` or `b` (or `♯` or `♭`), as the kit writes them: C, C#, Bb, Bbb, D##.
    pub fn read_start(word: &str) -> Option<(Self, &str)> {
        let first = word.chars().next()?;
        let letter = match first.to_ascii_uppercase() {
            'C' => 0,
            'D' => 1,
            'E' => 2,
            'F' => 3,
            'G' => 4,
            'A' => 5,
            'B' => 6,
            _ => return None,
        };
        let mut rest = &word[first.len_utf8()..];
        let step = match rest.chars().next() {
            Some('#' | '♯') => 1,
            Some('b' | '♭') => -1,
            _ => 0,
        };
        let mut accidental: i8 = 0;
        while accidental.abs() < 2 {
            let Some(sign) = rest.chars().next() else {
                break;
            };
            let same = match sign {
                '#' | '♯' => step == 1,
                'b' | '♭' => step == -1,
                _ => false,
            };
            if !same {
                break;
            }
            accidental += step;
            rest = &rest[sign.len_utf8()..];
        }
        Some((Self { letter, accidental }, rest))
    }

    /// The note a word is, and nothing more, as [`Note::read_start`] reads one.
    pub fn read(word: &str) -> Option<Self> {
        Self::read_start(word).and_then(|(note, rest)| rest.is_empty().then_some(note))
    }

    /// The note of pitch class `pitch` with no key to spell it in: a natural, or a sharp, or with `flats` a flat.
    pub fn of_pitch(pitch: u8, flats: bool) -> Self {
        let pitch = pitch % 12;
        if let Some(letter) = NATURALS.iter().position(|natural| *natural == pitch) {
            return Self {
                letter: letter as u8,
                accidental: 0,
            };
        }
        let (from, accidental) = if flats {
            ((pitch + 1) % 12, -1)
        } else {
            ((pitch + 11) % 12, 1)
        };
        let letter = NATURALS
            .iter()
            .position(|natural| *natural == from)
            .unwrap_or(0) as u8;
        Self { letter, accidental }
    }

    /// The note `degree` above this one, spelled from it: its letter this one's moved by the degree's number, its
    /// accidental what the degree's semitones need.
    pub fn up(self, degree: Degree) -> Self {
        let letter = (self.letter + (degree.number - 1) % 7) % 7;
        let pitch = (self.pitch() + degree.semitones()) % 12;
        let mut accidental =
            (i16::from(pitch) - i16::from(NATURALS[usize::from(letter)])).rem_euclid(12);
        if accidental > 6 {
            accidental -= 12;
        }
        Self {
            letter,
            accidental: accidental as i8,
        }
    }

    /// Whether its accidental is a flat, so that a note with no key to spell it in follows it ([`Note::of_pitch`]).
    pub fn is_flat(self) -> bool {
        self.accidental < 0
    }

    /// Its letter, 0 for C to 6 for B.
    fn letter(self) -> u8 {
        self.letter
    }

    /// Its accidental: the sharps above 0, the flats below.
    fn accidental(self) -> i8 {
        self.accidental
    }
}

/// A degree of a chord or a scale: a number from 1, the root, and an accidental, such as 3, b3, #4 or bb7, counted
/// from the major scale of the root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Degree {
    /// The number, 1 to 9.
    number: u8,
    /// The accidental: the sharps above 0, the flats below.
    accidental: i8,
}

/// A degree as the tables below write it.
const fn d(number: u8, accidental: i8) -> Degree {
    Degree { number, accidental }
}

impl Degree {
    /// The root.
    pub const ROOT: Self = d(1, 0);

    /// The perfect fifth.
    pub const FIFTH: Self = d(5, 0);

    /// Its semitones above the root, 0 to 11.
    pub fn semitones(self) -> u8 {
        let step = i16::from(MAJOR_STEPS[usize::from((self.number - 1) % 7)]);
        (step + i16::from(self.accidental)).rem_euclid(12) as u8
    }

    /// Its name, as a fretboard shows it with `--degrees`: 1, b3, #4, bb7, 9.
    pub fn name(self) -> String {
        let sign = if self.accidental > 0 { "#" } else { "b" };
        format!(
            "{}{}",
            sign.repeat(usize::from(self.accidental.unsigned_abs())),
            self.number
        )
    }

    /// What it is in words, as a dot's tip says it: the root, the minor third, the fifth.
    pub fn words(self) -> &'static str {
        match (self.number, self.accidental) {
            (1, 0) => "the root",
            (2, -1) => "the minor second",
            (2, 0) => "the second",
            (3, -1) => "the minor third",
            (3, 0) => "the major third",
            (4, 0) => "the fourth",
            (4, 1) => "the augmented fourth",
            (5, -1) => "the diminished fifth",
            (5, 0) => "the fifth",
            (5, 1) => "the augmented fifth",
            (6, -1) => "the minor sixth",
            (6, 0) => "the sixth",
            (7, -2) => "the diminished seventh",
            (7, -1) => "the minor seventh",
            (7, 0) => "the major seventh",
            (9, 0) => "the ninth",
            _ => "a degree",
        }
    }
}

/// A chord's quality: what is built on its root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Quality {
    /// 1 3 5.
    Major,
    /// 1 b3 5.
    Minor,
    /// 1 b3 b5.
    Diminished,
    /// 1 3 #5.
    Augmented,
    /// 1 2 5.
    Sus2,
    /// 1 4 5.
    Sus4,
    /// 1 5, a power chord.
    Power,
    /// 1 3 5 6.
    Sixth,
    /// 1 b3 5 6.
    MinorSixth,
    /// 1 3 5 b7.
    Seventh,
    /// 1 3 5 7.
    MajorSeventh,
    /// 1 b3 5 b7.
    MinorSeventh,
    /// 1 b3 b5 b7.
    HalfDiminished,
    /// 1 b3 b5 bb7.
    DiminishedSeventh,
    /// 1 4 5 b7.
    SeventhSus4,
    /// 1 3 5 9.
    AddNine,
    /// 1 3 5 b7 9.
    Ninth,
}

impl Quality {
    /// Every quality, in the order `canvas help` lists them.
    pub const ALL: [Self; 17] = [
        Self::Major,
        Self::Minor,
        Self::Diminished,
        Self::Augmented,
        Self::Sus2,
        Self::Sus4,
        Self::Power,
        Self::Sixth,
        Self::MinorSixth,
        Self::Seventh,
        Self::MajorSeventh,
        Self::MinorSeventh,
        Self::HalfDiminished,
        Self::DiminishedSeventh,
        Self::SeventhSus4,
        Self::AddNine,
        Self::Ninth,
    ];

    /// Its degrees, from the root.
    pub fn degrees(self) -> &'static [Degree] {
        match self {
            Self::Major => const { &[d(1, 0), d(3, 0), d(5, 0)] },
            Self::Minor => const { &[d(1, 0), d(3, -1), d(5, 0)] },
            Self::Diminished => const { &[d(1, 0), d(3, -1), d(5, -1)] },
            Self::Augmented => const { &[d(1, 0), d(3, 0), d(5, 1)] },
            Self::Sus2 => const { &[d(1, 0), d(2, 0), d(5, 0)] },
            Self::Sus4 => const { &[d(1, 0), d(4, 0), d(5, 0)] },
            Self::Power => const { &[d(1, 0), d(5, 0)] },
            Self::Sixth => const { &[d(1, 0), d(3, 0), d(5, 0), d(6, 0)] },
            Self::MinorSixth => const { &[d(1, 0), d(3, -1), d(5, 0), d(6, 0)] },
            Self::Seventh => const { &[d(1, 0), d(3, 0), d(5, 0), d(7, -1)] },
            Self::MajorSeventh => const { &[d(1, 0), d(3, 0), d(5, 0), d(7, 0)] },
            Self::MinorSeventh => const { &[d(1, 0), d(3, -1), d(5, 0), d(7, -1)] },
            Self::HalfDiminished => const { &[d(1, 0), d(3, -1), d(5, -1), d(7, -1)] },
            Self::DiminishedSeventh => const { &[d(1, 0), d(3, -1), d(5, -1), d(7, -2)] },
            Self::SeventhSus4 => const { &[d(1, 0), d(4, 0), d(5, 0), d(7, -1)] },
            Self::AddNine => const { &[d(1, 0), d(3, 0), d(5, 0), d(9, 0)] },
            Self::Ninth => const { &[d(1, 0), d(3, 0), d(5, 0), d(7, -1), d(9, 0)] },
        }
    }

    /// How it is written after the root, the way the kit writes it first: "", m, dim, maj7.
    pub fn spellings(self) -> &'static [&'static str] {
        match self {
            Self::Major => &["", "maj", "M", "Maj"],
            Self::Minor => &["m", "min", "-", "mi"],
            Self::Diminished => &["dim", "°", "o"],
            Self::Augmented => &["aug", "+"],
            Self::Sus2 => &["sus2"],
            Self::Sus4 => &["sus4", "sus"],
            Self::Power => &["5"],
            Self::Sixth => &["6"],
            Self::MinorSixth => &["m6", "mi6"],
            Self::Seventh => &["7"],
            // U+2206, the increment sign, is drawn as the delta and typed for it.
            Self::MajorSeventh => &["maj7", "M7", "Δ", "Δ7", "∆", "∆7", "Maj7"],
            Self::MinorSeventh => &["m7", "min7", "-7", "mi7"],
            Self::HalfDiminished => &["m7b5", "ø", "ø7", "mi7b5"],
            Self::DiminishedSeventh => &["dim7", "°7", "o7"],
            Self::SeventhSus4 => &["7sus4", "7sus"],
            Self::AddNine => &["add9"],
            Self::Ninth => &["9"],
        }
    }

    /// How the kit writes it after the root.
    pub fn suffix(self) -> &'static str {
        self.spellings()[0]
    }

    /// What it is in words, after the root's name: major, minor, dominant seventh.
    pub fn words(self) -> &'static str {
        match self {
            Self::Major => "major",
            Self::Minor => "minor",
            Self::Diminished => "diminished",
            Self::Augmented => "augmented",
            Self::Sus2 => "suspended second",
            Self::Sus4 => "suspended fourth",
            Self::Power => "power chord",
            Self::Sixth => "major sixth",
            Self::MinorSixth => "minor sixth",
            Self::Seventh => "dominant seventh",
            Self::MajorSeventh => "major seventh",
            Self::MinorSeventh => "minor seventh",
            Self::HalfDiminished => "half-diminished seventh",
            Self::DiminishedSeventh => "diminished seventh",
            Self::SeventhSus4 => "seventh suspended fourth",
            Self::AddNine => "major added ninth",
            Self::Ninth => "dominant ninth",
        }
    }

    /// The quality written as `text` after a root, case as written: `M7` is maj7, `m7` is m7, and `Maj7` maj7.
    pub fn read(text: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|quality| quality.spellings().contains(&text))
    }

    /// Whether a fingering may leave out its fifth: a seventh chord's, a ninth chord's among them, when the fifth is a
    /// perfect one. An added ninth is no seventh chord, and keeps its fifth.
    pub fn fifth_may_go(self) -> bool {
        self.degrees().iter().any(|degree| degree.number == 7) && self.degrees().contains(&d(5, 0))
    }
}

/// A chord: a root, a quality and, for a slash chord, the bass under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    /// Its root.
    pub root: Note,
    /// What is built on the root.
    pub quality: Quality,
    /// The bass of a slash chord, such as the F# of D/F#: its lowest note.
    pub bass: Option<Note>,
}

/// Why a word is no chord the kit reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unread {
    /// It does not begin with a root.
    Root,
    /// Its root reads, and what follows it is no quality.
    Quality(Note, String),
    /// Its root and quality read, and what follows the `/` is no note.
    Bass(Note, String),
}

impl Chord {
    /// The chord `word` names: a root, a quality as [`Quality::read`] reads it, and optionally `/` and a bass.
    pub fn read(word: &str) -> Result<Self, Unread> {
        let (named, bass) = match word.split_once('/') {
            Some((named, bass)) => (named, Some(bass)),
            None => (word, None),
        };
        let (root, rest) = Note::read_start(named).ok_or(Unread::Root)?;
        let quality = Quality::read(rest).ok_or_else(|| Unread::Quality(root, rest.to_owned()))?;
        let bass = bass
            .map(|bass| Note::read(bass).ok_or_else(|| Unread::Bass(root, bass.to_owned())))
            .transpose()?;
        Ok(Self {
            root,
            quality,
            bass,
        })
    }

    /// Its name as the kit writes it: A7, Bbmaj7, D/F#.
    pub fn name(&self) -> String {
        let mut name = format!("{}{}", self.root.name(), self.quality.suffix());
        if let Some(bass) = self.bass {
            name.push('/');
            name.push_str(&bass.name());
        }
        name
    }

    /// Its name in words: A minor, B flat dominant seventh, D major over F sharp.
    pub fn words(&self) -> String {
        let mut words = format!("{} {}", self.root.words(), self.quality.words());
        if let Some(bass) = self.bass {
            words.push_str(" over ");
            words.push_str(&bass.words());
        }
        words
    }

    /// Its notes, the root first, each spelled by its degree; a slash chord's bass is not among them.
    pub fn notes(&self) -> Vec<Note> {
        self.quality
            .degrees()
            .iter()
            .map(|degree| self.root.up(*degree))
            .collect()
    }

    /// The pitch classes it must sound: its notes', and a slash chord's bass.
    pub fn pitches(&self) -> BTreeSet<u8> {
        self.notes()
            .iter()
            .chain(&self.bass)
            .map(|note| note.pitch())
            .collect()
    }

    /// The pitch class of its lowest note: the bass of a slash chord, else the root.
    pub fn lowest(&self) -> u8 {
        self.bass.unwrap_or(self.root).pitch()
    }

    /// A sounding pitch class as this chord spells it, with what it is to the chord: a degree of it, or its bass; any
    /// other spelled as the root is, with sharps or flats ([`Note::of_pitch`]), and nothing to the chord.
    pub fn spell(&self, pitch: u8) -> (Note, Role) {
        let pitch = pitch % 12;
        if let Some(degree) = self
            .quality
            .degrees()
            .iter()
            .find(|degree| self.root.up(**degree).pitch() == pitch)
        {
            return (self.root.up(*degree), Role::Degree(*degree));
        }
        match self.bass {
            Some(bass) if bass.pitch() == pitch => (bass, Role::Bass),
            _ => (Note::of_pitch(pitch, self.root.is_flat()), Role::None),
        }
    }
}

/// What a sounding note is to its chord or scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// One of its degrees, the root among them.
    Degree(Degree),
    /// The bass of a slash chord that is none of the chord's own notes.
    Bass,
    /// Nothing the kit can name: a note of frets given that is not the named chord's.
    None,
}

impl Role {
    /// Whether it is the root.
    pub fn is_root(self) -> bool {
        self == Self::Degree(Degree::ROOT)
    }

    /// What it is in words, as a tip says it: the root, the fifth, the bass; none for [`Role::None`].
    pub fn words(self) -> Option<&'static str> {
        match self {
            Self::Degree(degree) => Some(degree.words()),
            Self::Bass => Some("the bass"),
            Self::None => None,
        }
    }
}

/// A scale the kit knows: its name, the other names it answers to, and its degrees.
#[derive(Debug)]
pub struct Scale {
    /// Its name in words, as a caption says it: minor pentatonic.
    pub name: &'static str,
    /// The names it answers to, as its words are joined ([`Scale::read`]): its own first.
    names: &'static [&'static str],
    /// Its degrees, from the root.
    pub degrees: &'static [Degree],
}

/// The scales the kit knows, in the order `canvas help` lists them.
pub const SCALES: [Scale; 13] = [
    Scale {
        name: "major",
        names: &["major", "ionian"],
        degrees: &[
            d(1, 0),
            d(2, 0),
            d(3, 0),
            d(4, 0),
            d(5, 0),
            d(6, 0),
            d(7, 0),
        ],
    },
    Scale {
        name: "minor",
        names: &["minor", "natural-minor", "aeolian"],
        degrees: &[
            d(1, 0),
            d(2, 0),
            d(3, -1),
            d(4, 0),
            d(5, 0),
            d(6, -1),
            d(7, -1),
        ],
    },
    Scale {
        name: "harmonic minor",
        names: &["harmonic-minor"],
        degrees: &[
            d(1, 0),
            d(2, 0),
            d(3, -1),
            d(4, 0),
            d(5, 0),
            d(6, -1),
            d(7, 0),
        ],
    },
    Scale {
        name: "melodic minor",
        names: &["melodic-minor"],
        degrees: &[
            d(1, 0),
            d(2, 0),
            d(3, -1),
            d(4, 0),
            d(5, 0),
            d(6, 0),
            d(7, 0),
        ],
    },
    Scale {
        name: "dorian",
        names: &["dorian"],
        degrees: &[
            d(1, 0),
            d(2, 0),
            d(3, -1),
            d(4, 0),
            d(5, 0),
            d(6, 0),
            d(7, -1),
        ],
    },
    Scale {
        name: "phrygian",
        names: &["phrygian"],
        degrees: &[
            d(1, 0),
            d(2, -1),
            d(3, -1),
            d(4, 0),
            d(5, 0),
            d(6, -1),
            d(7, -1),
        ],
    },
    Scale {
        name: "lydian",
        names: &["lydian"],
        degrees: &[
            d(1, 0),
            d(2, 0),
            d(3, 0),
            d(4, 1),
            d(5, 0),
            d(6, 0),
            d(7, 0),
        ],
    },
    Scale {
        name: "mixolydian",
        names: &["mixolydian"],
        degrees: &[
            d(1, 0),
            d(2, 0),
            d(3, 0),
            d(4, 0),
            d(5, 0),
            d(6, 0),
            d(7, -1),
        ],
    },
    Scale {
        name: "locrian",
        names: &["locrian"],
        degrees: &[
            d(1, 0),
            d(2, -1),
            d(3, -1),
            d(4, 0),
            d(5, -1),
            d(6, -1),
            d(7, -1),
        ],
    },
    Scale {
        name: "major pentatonic",
        names: &["major-pentatonic", "pentatonic"],
        degrees: &[d(1, 0), d(2, 0), d(3, 0), d(5, 0), d(6, 0)],
    },
    Scale {
        name: "minor pentatonic",
        names: &["minor-pentatonic"],
        degrees: &[d(1, 0), d(3, -1), d(4, 0), d(5, 0), d(7, -1)],
    },
    Scale {
        name: "blues",
        names: &["blues", "minor-blues"],
        degrees: &[d(1, 0), d(3, -1), d(4, 0), d(5, -1), d(5, 0), d(7, -1)],
    },
    Scale {
        name: "major blues",
        names: &["major-blues"],
        degrees: &[d(1, 0), d(2, 0), d(3, -1), d(3, 0), d(5, 0), d(6, 0)],
    },
];

impl Scale {
    /// The scale `words` name, joined: lowercase, each run of spaces, hyphens and underscores one hyphen, so that
    /// "Minor Pentatonic", "minor-pentatonic" and two words alike name it. No words is major.
    pub fn read(words: &[String]) -> Option<&'static Self> {
        let joined = joined(words);
        let name = if joined.is_empty() { "major" } else { &joined };
        SCALES.iter().find(|scale| scale.names.contains(&name))
    }

    /// The names it answers to, its own first.
    pub fn names(&self) -> &'static [&'static str] {
        self.names
    }

    /// Its notes from `root`, each spelled by its degree.
    pub fn notes(&self, root: Note) -> Vec<Note> {
        self.degrees.iter().map(|degree| root.up(*degree)).collect()
    }
}

/// `words` as a scale's name is matched: lowercase, joined by single hyphens at their spaces, hyphens and underscores.
pub fn joined(words: &[String]) -> String {
    words
        .iter()
        .flat_map(|word| word.split(|c: char| c.is_whitespace() || c == '-' || c == '_'))
        .filter(|part| !part.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join("-")
}

/// A key: its tonic, and whether it is minor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    /// Its tonic, the root of its scale.
    pub tonic: Note,
    /// Whether it is a minor key, of the natural minor scale; a major key otherwise.
    pub minor: bool,
}

/// The order of the sharps of a key signature, by letter: F C G D A E B.
const SHARPS_ORDER: [u8; 7] = [3, 0, 4, 1, 5, 2, 6];

/// The order of the flats of a key signature, by letter: B E A D G C F.
const FLATS_ORDER: [u8; 7] = [6, 2, 5, 1, 4, 0, 3];

/// The numerals of the degrees of a scale, 1 to 7.
const NUMERALS: [&str; 7] = ["I", "II", "III", "IV", "V", "VI", "VII"];

/// The most sharps or flats a key's signature holds: C# major's seven sharps, Cb major's seven flats.
pub const MOST_ACCIDENTALS: i32 = 7;

impl Key {
    /// The key `text` names: a root, then major or minor, as A, Am, A minor, F# major or Ebm; `M`, `maj` and `major`
    /// are major as nothing is, and `m`, `min`, `minor` and `-` minor, the words in any case.
    pub fn read(text: &str) -> Option<Self> {
        let (tonic, rest) = Note::read_start(text.trim())?;
        let rest = rest.trim();
        let minor = match rest {
            "" | "M" => false,
            "m" | "-" => true,
            _ => match rest.to_lowercase().as_str() {
                "maj" | "major" => false,
                "min" | "minor" => true,
                _ => return None,
            },
        };
        Some(Self { tonic, minor })
    }

    /// Its name: A major, F# minor.
    pub fn name(&self) -> String {
        format!(
            "{} {}",
            self.tonic.name(),
            if self.minor { "minor" } else { "major" }
        )
    }

    /// The notes of its scale from its tonic, each degree spelled as [`Key::note`] spells it: the major scale's, or the
    /// natural minor's.
    pub fn scale(&self) -> Vec<Note> {
        SCALES[usize::from(self.minor)]
            .degrees
            .iter()
            .map(|degree| self.note(*degree))
            .collect()
    }

    /// The note `degree` names in it, spelled from its tonic, counted from the major scale as a chord's degrees are:
    /// in A, 4 is D and b7 is G.
    pub fn note(&self, degree: Degree) -> Note {
        self.tonic.up(degree)
    }

    /// Its signature: how many sharps, above 0, or flats, below, its scale's notes carry, a double sharp or flat
    /// counted twice.
    pub fn signature(&self) -> i32 {
        self.scale()
            .iter()
            .map(|note| i32::from(note.accidental()))
            .sum()
    }

    /// Its signature in words, with its sharps or flats in the order a signature writes them: no sharps or flats, 1
    /// flat (Bb), 3 sharps (F# C# G#).
    pub fn signature_words(&self) -> String {
        let count = self.signature();
        if count == 0 {
            return "no sharps or flats".to_owned();
        }
        let (order, word) = if count > 0 {
            (SHARPS_ORDER, "sharp")
        } else {
            (FLATS_ORDER, "flat")
        };
        let scale = self.scale();
        let marked: Vec<String> = order
            .iter()
            .filter_map(|letter| {
                scale
                    .iter()
                    .find(|note| note.letter() == *letter && note.accidental() != 0)
                    .map(|note| note.name())
            })
            .collect();
        format!(
            "{} {word}{} ({})",
            count.unsigned_abs(),
            if count.unsigned_abs() == 1 { "" } else { "s" },
            marked.join(" ")
        )
    }

    /// The key it sounds as when its signature would need more than [`MOST_ACCIDENTALS`] sharps or flats, as A# major
    /// would need ten sharps and sounds as Bb major: of the tonics of the same pitch, the one whose key needs the
    /// fewest, major or minor as this one is. `None` for a key of seven or fewer.
    pub fn respelled(&self) -> Option<Self> {
        if self.signature().abs() <= MOST_ACCIDENTALS {
            return None;
        }
        (0..7)
            .flat_map(|letter| (-2..=2).map(move |accidental| Note { letter, accidental }))
            .filter(|tonic| tonic.pitch() == self.tonic.pitch())
            .map(|tonic| Self {
                tonic,
                minor: self.minor,
            })
            .min_by_key(|key| key.signature().abs())
    }

    /// Its seven chords, the triads of its scale, each with its numeral: uppercase for a major chord, lowercase for a
    /// minor one, and lowercase with ° for a diminished one, so that A major's are I A, ii Bm, iii C#m, IV D, V E,
    /// vi F#m and vii° G#dim, and A minor's i Am, ii° Bdim, III C, iv Dm, v Em, VI F and VII G.
    pub fn chords(&self) -> Vec<(String, Chord)> {
        let scale = self.scale();
        (0..7)
            .map(|step| {
                let [root, third, fifth] = [0, 2, 4].map(|up| scale[(step + up) % 7]);
                let above = |note: Note| (12 + note.pitch() - root.pitch()) % 12;
                let quality = match (above(third), above(fifth)) {
                    (3, 7) => Quality::Minor,
                    (3, 6) => Quality::Diminished,
                    (4, 8) => Quality::Augmented,
                    _ => Quality::Major,
                };
                let numeral = match quality {
                    Quality::Minor => NUMERALS[step].to_lowercase(),
                    Quality::Diminished => format!("{}°", NUMERALS[step].to_lowercase()),
                    _ => NUMERALS[step].to_owned(),
                };
                let chord = Chord {
                    root,
                    quality,
                    bass: None,
                };
                (numeral, chord)
            })
            .collect()
    }

    /// The degree of its scale a numeral or a degree bass counts, `step` from 0 for I or 1, moved by `shift`, the
    /// accidental before it: the major scale's for a major key and the natural minor's for a minor one, as
    /// [`Key::chords`] numbers them. In a minor key a flat before III, VI or VII, or before the bass 3, 6 or 7, names
    /// the natural minor's degree as the numeral alone does, as songs write bIII, bVI and bVII for it; and with
    /// `raised`, the seventh is the raised one, a semitone under the tonic, where vii°, vii°7 and viiø7 stand.
    fn degree(&self, step: u8, shift: i8, raised: bool) -> Degree {
        let natural = SCALES[usize::from(self.minor)].degrees[usize::from(step)];
        if !self.minor || !matches!(step, 2 | 5 | 6) {
            return d(natural.number, natural.accidental + shift);
        }
        if raised {
            return d(natural.number, shift);
        }
        d(natural.number, natural.accidental + shift.max(0))
    }

    /// The accidental a numeral or a degree bass writes for `note` on the degree `step`, as [`Key::degree`] reads it
    /// back: the semitones from the scale's note, or from the raised seventh with `raised`, and in a minor key one
    /// flat more under III, VI and VII, whose one flat names the scale's own note; then the sharps or the flats.
    fn accidental_of(&self, note: Note, step: u8, raised: bool) -> String {
        let scale = self.note(self.degree(step, 0, raised));
        let mut shift = (i16::from(note.pitch()) - i16::from(scale.pitch())).rem_euclid(12);
        if shift > 6 {
            shift -= 12;
        }
        if self.minor && !raised && matches!(step, 2 | 5 | 6) && shift < 0 {
            shift -= 1;
        }
        let sign = if shift > 0 { "#" } else { "b" };
        sign.repeat(usize::from(shift.unsigned_abs()))
    }

    /// The chord `numeral` stands for in it: its root the degree of the key's scale the numeral counts, moved by the
    /// numeral's accidental, and its bass the degree its bass counts, as [`Key::degree`] spells them; so that in A,
    /// IV is D, iii C#m, bVII G and IV/6 D/F#, and in A minor, III and bIII are C, vii° G#dim and i/3 Am/C.
    pub fn chord_of(&self, numeral: &Numeral) -> Chord {
        let raised = numeral.step == 6 && raised(numeral.quality);
        Chord {
            root: self.note(self.degree(numeral.step, numeral.shift, raised)),
            quality: numeral.quality,
            bass: numeral
                .bass
                .map(|(step, shift)| self.note(self.degree(step, shift, false))),
        }
    }

    /// The numeral of `chord` in it, as [`Numeral::read`] reads one back and [`Key::chord_of`] spells it: the degree
    /// of its root's letter counted from the tonic's, an accidental where the root is not the scale's note
    /// ([`Key::accidental_of`]), lowercase for a chord of a minor third, then its quality, and a slash chord's bass as
    /// a degree of the key: A7 is I7 in A, Bm7 ii7, G bVII, G#dim vii° and A/C# I/3; in A minor G is VII and G#dim
    /// vii°.
    pub fn numeral_of(&self, chord: &Chord) -> String {
        let step = (chord.root.letter() + 7 - self.tonic.letter()) % 7;
        let mut numeral = self.accidental_of(chord.root, step, step == 6 && raised(chord.quality));
        let minor = chord.quality.degrees().contains(&d(3, -1));
        let upper = NUMERALS[usize::from(step)];
        if minor {
            numeral.push_str(&upper.to_lowercase());
        } else {
            numeral.push_str(upper);
        }
        numeral.push_str(match chord.quality {
            Quality::Minor => "",
            Quality::MinorSixth => "6",
            Quality::MinorSeventh => "7",
            Quality::Diminished => "°",
            Quality::HalfDiminished => "ø7",
            Quality::DiminishedSeventh => "°7",
            Quality::Augmented => "+",
            other => other.suffix(),
        });
        if let Some(bass) = chord.bass {
            let step = (bass.letter() + 7 - self.tonic.letter()) % 7;
            numeral.push('/');
            numeral.push_str(&self.accidental_of(bass, step, false));
            numeral.push_str(&(step + 1).to_string());
        }
        numeral
    }
}

/// Whether a chord of `quality` on the seventh degree of a minor key stands on the raised seventh: vii°, vii°7 and
/// viiø7, the leading tone's chords of the harmonic minor.
fn raised(quality: Quality) -> bool {
    matches!(
        quality,
        Quality::Diminished | Quality::DiminishedSeventh | Quality::HalfDiminished
    )
}

/// A Roman numeral as a song writes a chord with a key: an accidental, `b` or `#`, when the chord's root is not the
/// key's, the numeral of the degree, I to VII, then its quality as after a root, and for a slash chord `/` and the
/// bass as a degree of the key, 1 to 7, with `b` or `#` before it when it is not the key's note, so that a song in
/// numerals moves with its key: `IV/6` is D/F# in A. An uppercase numeral is major and a lowercase one minor: `ii7` is
/// a minor seventh, `vii°` a diminished chord and `bVII` a major one; a lowercase numeral takes only a quality of a
/// minor third. The key spells it ([`Key::chord_of`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Numeral {
    /// The degree it counts, 0 for I to 6 for VII.
    step: u8,
    /// Its accidental: the sharps above 0, the flats below.
    shift: i8,
    /// The chord's quality.
    quality: Quality,
    /// The bass of a slash chord: the degree of the key it counts, 0 for 1 to 6 for 7, and its accidental.
    bass: Option<(u8, i8)>,
}

impl Numeral {
    /// The numeral `word` is; `None` for a word that does not begin as one, an accidental and then I or V in either
    /// case, which may still be a chord's name; or what is wrong with a word that begins as a numeral and is none.
    pub fn read(word: &str) -> Option<Result<Self, String>> {
        let (named, bass) = match word.split_once('/') {
            Some((named, bass)) => (named, Some(bass)),
            None => (word, None),
        };
        let (shift, after) = match named.chars().next()? {
            'b' | '♭' => (-1, &named[named.chars().next()?.len_utf8()..]),
            '#' | '♯' => (1, &named[named.chars().next()?.len_utf8()..]),
            _ => (0, named),
        };
        let upper = after.starts_with(['I', 'V']);
        if !upper && !after.starts_with(['i', 'v']) {
            return None;
        }
        // The letters of the numeral, all of one case, and the longest numeral they begin with.
        let letters: String = after
            .chars()
            .take_while(|letter| {
                if upper {
                    matches!(letter, 'I' | 'V')
                } else {
                    matches!(letter, 'i' | 'v')
                }
            })
            .collect();
        let Some((step, length)) = (1..=letters.len()).rev().find_map(|length| {
            NUMERALS
                .iter()
                .position(|numeral| numeral.eq_ignore_ascii_case(&letters[..length]))
                .map(|step| (step, length))
        }) else {
            return Some(Err(format!("`{letters}` is no numeral from I to VII")));
        };
        let rest = &after[length..];
        let quality = if upper {
            Quality::read(rest)
        } else {
            Quality::read(&format!("m{rest}")).or_else(|| {
                Quality::read(rest).filter(|quality| quality.degrees().contains(&d(3, -1)))
            })
        };
        let Some(quality) = quality else {
            return Some(Err(match Quality::read(rest) {
                Some(quality) if !upper && quality.degrees().contains(&d(3, 0)) => format!(
                    "a lowercase numeral is minor, and `{rest}` is a quality of a major third: write the numeral in \
                     uppercase"
                ),
                Some(_) if !upper => format!(
                    "a lowercase numeral is minor, and `{rest}` is a quality with no minor third, which a minor chord \
                     needs: write the numeral in uppercase"
                ),
                _ => format!("`{rest}` is no quality the kit reads after a numeral"),
            }));
        };
        let bass = match bass {
            None => None,
            Some(bass) => match read_degree(bass) {
                Some(degree) => Some(degree),
                None if Note::read(bass).is_some() => {
                    return Some(Err(format!(
                        "`{bass}` after the / is a note, and the bass after a numeral is a degree of the key, 1 to 7 \
                         with b or # before it, so that the song moves with its key: write IV/6 for D/F# in A"
                    )));
                }
                None => {
                    return Some(Err(format!(
                        "`{bass}` after the / is no degree of the key, 1 to 7 with b or # before it, such as IV/6"
                    )));
                }
            },
        };
        Some(Ok(Self {
            step: step as u8,
            shift,
            quality,
            bass,
        }))
    }
}

/// The degree a numeral's bass names, `text`: 1 to 7, with `b` or `#` (or `♭` or `♯`) before it, as the degree from 0
/// and its accidental.
fn read_degree(text: &str) -> Option<(u8, i8)> {
    let (shift, number) = match text.chars().next()? {
        'b' | '♭' => (-1, &text[text.chars().next()?.len_utf8()..]),
        '#' | '♯' => (1, &text[text.chars().next()?.len_utf8()..]),
        _ => (0, text),
    };
    let step = match number {
        "1" => 0,
        "2" => 1,
        "3" => 2,
        "4" => 3,
        "5" => 4,
        "6" => 5,
        "7" => 6,
        _ => return None,
    };
    Some((step, shift))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names of `notes`, joined by spaces.
    fn named(notes: &[Note]) -> String {
        notes
            .iter()
            .map(|note| note.name())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The notes of the chord `word`, as [`named`] writes them.
    fn spelled(word: &str) -> String {
        named(&Chord::read(word).unwrap().notes())
    }

    /// The notes of the scale `name` from `root`, as [`named`] writes them.
    fn scale(root: &str, name: &str) -> String {
        let scale = Scale::read(&[name.to_owned()]).unwrap();
        named(&scale.notes(Note::read(root).unwrap()))
    }

    #[test]
    fn notes_are_spelled_by_their_degrees_from_the_root() {
        assert_eq!(spelled("A"), "A C# E");
        assert_eq!(spelled("Bb7"), "Bb D F Ab");
        assert_eq!(spelled("F#m7b5"), "F# A C E");
        assert_eq!(spelled("Ebdim7"), "Eb Gb Bbb Dbb");
        assert_eq!(spelled("G#aug"), "G# B# D##");
        assert_eq!(spelled("C9"), "C E G Bb D");
        assert_eq!(spelled("Dbadd9"), "Db F Ab Eb");
        assert_eq!(scale("C#", "major blues"), "C# D# E E# G# A#");
        assert_eq!(scale("F", "lydian"), "F G A B C D E");
        assert_eq!(scale("Gb", "locrian"), "Gb Abb Bbb Cb Dbb Ebb Fb");
        assert_eq!(scale("A", "minor pentatonic"), "A C D E G");
        assert_eq!(scale("E", "blues"), "E G A Bb B D");
        // A note with no key to spell it in is a natural, a sharp or a flat.
        let pitches: Vec<String> = (0..12)
            .map(|pitch| Note::of_pitch(pitch, true).name())
            .collect();
        assert_eq!(
            pitches,
            [
                "C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B"
            ]
        );
        assert_eq!(Note::of_pitch(6, false).name(), "F#");
        assert_eq!(Note::read("Fb").unwrap().pitch(), 4);
        assert_eq!(Note::read("B#").unwrap().pitch(), 0);
        assert_eq!(Note::read("E♭").unwrap().name(), "Eb");
        assert_eq!(
            Note::read("bb").unwrap().words(),
            "B flat",
            "a lowercase letter, then its flat"
        );
        assert_eq!(Note::read("H"), None);
        assert_eq!(Note::read("C#x"), None);
        // Up to two accidentals of one kind, as the kit writes them: Bbb and D## read back.
        for (word, name, pitch) in [
            ("Bbb", "Bbb", 9),
            ("D##", "D##", 4),
            ("e♭♭", "Ebb", 2),
            ("F♯#", "F##", 7),
        ] {
            let note = Note::read(word).unwrap();
            assert_eq!(
                (note.name(), note.pitch()),
                (name.to_owned(), pitch),
                "{word}"
            );
        }
        for word in ["Cbbb", "C###", "C#b", "Cb#"] {
            assert_eq!(Note::read(word), None, "{word}");
        }
    }

    #[test]
    fn every_spelling_of_every_quality_reads_as_it_and_names_it_with_the_kits_own() {
        let mut read = 0;
        for quality in Quality::ALL {
            for spelling in quality.spellings() {
                let chord = Chord::read(&format!("Bb{spelling}")).unwrap();
                assert_eq!(chord.quality, quality, "Bb{spelling}");
                assert_eq!(chord.name(), format!("Bb{}", quality.suffix()));
                read += 1;
            }
        }
        assert_eq!(read, 43);
        // Case as written: M7 is a major seventh, m7 a minor one; M alone is major.
        assert_eq!(Chord::read("CM7").unwrap().quality, Quality::MajorSeventh);
        assert_eq!(Chord::read("Cm7").unwrap().quality, Quality::MinorSeventh);
        assert_eq!(Chord::read("CM").unwrap().quality, Quality::Major);
        assert_eq!(Chord::read("C-7").unwrap().quality, Quality::MinorSeventh);
        // The other common spellings: Maj as maj, mi as m, 7sus as 7sus4.
        for (word, name) in [
            ("CMaj", "C"),
            ("CMaj7", "Cmaj7"),
            ("Cmi", "Cm"),
            ("Cmi6", "Cm6"),
            ("Cmi7", "Cm7"),
            ("Cmi7b5", "Cm7b5"),
            ("C7sus", "C7sus4"),
        ] {
            assert_eq!(
                Chord::read(word).map(|chord| chord.name()),
                Ok(name.to_owned()),
                "{word}"
            );
        }
        // A root and a bass with two accidentals, as the kit writes them in its captions.
        for (word, words) in [
            ("Cdim7/Bbb", "C diminished seventh over B double flat"),
            ("G#aug/D##", "G sharp augmented over D double sharp"),
            ("Ebbm", "E double flat minor"),
        ] {
            assert_eq!(
                Chord::read(word).map(|chord| chord.words()),
                Ok(words.to_owned()),
                "{word}"
            );
        }
        // A slash chord's bass is a note of its own; the root's letter may be lowercase.
        let slash = Chord::read("d/f#").unwrap();
        assert_eq!(
            (slash.name(), slash.words()),
            ("D/F#".to_owned(), "D major over F sharp".to_owned())
        );
        assert_eq!(
            Chord::read("Bbm7b5").unwrap().words(),
            "B flat half-diminished seventh"
        );
        let a = Note::read("A").unwrap();
        for (word, unread) in [
            ("H7", Unread::Root),
            ("", Unread::Root),
            ("Amaj9", Unread::Quality(a, "maj9".to_owned())),
            ("Am7b9", Unread::Quality(a, "m7b9".to_owned())),
            ("A/H", Unread::Bass(a, "H".to_owned())),
            ("A6/9", Unread::Bass(a, "9".to_owned())),
        ] {
            assert_eq!(Chord::read(word), Err(unread), "{word}");
        }
    }

    #[test]
    fn a_seventh_or_ninth_chords_perfect_fifth_may_go_and_no_other_fifth() {
        let may: Vec<&str> = Quality::ALL
            .into_iter()
            .filter(|quality| quality.fifth_may_go())
            .map(Quality::suffix)
            .collect();
        assert_eq!(may, ["7", "maj7", "m7", "7sus4", "9"]);
    }

    #[test]
    fn a_sounding_note_is_spelled_as_its_chord_spells_it_with_what_it_is_to_the_chord() {
        let chord = Chord::read("Am/G").unwrap();
        assert_eq!(chord.pitches(), BTreeSet::from([0, 4, 7, 9]));
        assert_eq!(chord.lowest(), 7);
        let (note, role) = chord.spell(4);
        assert_eq!(
            (note.name(), role.words()),
            ("E".to_owned(), Some("the fifth"))
        );
        let (note, role) = chord.spell(7);
        assert_eq!((note.name(), role), ("G".to_owned(), Role::Bass));
        let (note, role) = Chord::read("Bb").unwrap().spell(3);
        assert_eq!((note.name(), role), ("Eb".to_owned(), Role::None));
        assert!(Chord::read("A").unwrap().spell(9).1.is_root());
    }

    #[test]
    fn scales_answer_to_their_names_in_any_case_and_joined_any_way() {
        let name = |words: &[&str]| {
            let words: Vec<String> = words.iter().map(|word| (*word).to_owned()).collect();
            Scale::read(&words).map(|scale| scale.name)
        };
        assert_eq!(name(&[]), Some("major"));
        assert_eq!(name(&["minor", "pentatonic"]), Some("minor pentatonic"));
        assert_eq!(name(&["Minor-Pentatonic"]), Some("minor pentatonic"));
        assert_eq!(name(&["natural minor"]), Some("minor"));
        assert_eq!(name(&["AEOLIAN"]), Some("minor"));
        assert_eq!(name(&["pentatonic"]), Some("major pentatonic"));
        assert_eq!(name(&["minor_blues"]), Some("blues"));
        assert_eq!(name(&["ionian"]), Some("major"));
        assert_eq!(name(&["hungarian", "minor"]), None);
        for scale in &SCALES {
            assert_eq!(scale.names()[0], scale.name.replace(' ', "-"));
        }
    }

    #[test]
    fn keys_read_as_a_root_and_major_or_minor_and_give_their_signatures_and_chords() {
        for (text, name) in [
            ("A", "A major"),
            ("Am", "A minor"),
            ("A minor", "A minor"),
            ("F# major", "F# major"),
            ("Ebm", "Eb minor"),
            ("bb MINOR", "Bb minor"),
            ("C-", "C minor"),
            ("DM", "D major"),
        ] {
            assert_eq!(
                Key::read(text).map(|key| key.name()).as_deref(),
                Some(name),
                "{text}"
            );
        }
        for text in ["", "H", "A dorian", "Amaj7", "A m m"] {
            assert_eq!(Key::read(text), None, "{text}");
        }
        let words = |text: &str| Key::read(text).unwrap().signature_words();
        assert_eq!(words("C"), "no sharps or flats");
        assert_eq!(words("Am"), "no sharps or flats");
        assert_eq!(words("A"), "3 sharps (F# C# G#)");
        assert_eq!(words("F#m"), "3 sharps (F# C# G#)");
        assert_eq!(words("F"), "1 flat (Bb)");
        assert_eq!(words("Ebm"), "6 flats (Bb Eb Ab Db Gb Cb)");
        assert_eq!(words("C#"), "7 sharps (F# C# G# D# A# E# B#)");
        assert_eq!(Key::read("G#").unwrap().signature(), 8);
        // A key past seven sharps or flats sounds as the key of fewer, major or minor as it is; one of seven or fewer
        // is itself.
        let respelled = |text: &str| Key::read(text).unwrap().respelled().map(|key| key.name());
        assert_eq!(respelled("A#").as_deref(), Some("Bb major"));
        assert_eq!(Key::read("A#").unwrap().signature(), 10);
        assert_eq!(respelled("G#").as_deref(), Some("Ab major"));
        assert_eq!(respelled("Fb").as_deref(), Some("E major"));
        assert_eq!(respelled("Fbm").as_deref(), Some("E minor"));
        assert_eq!(respelled("D##m").as_deref(), Some("E minor"));
        for text in ["C#", "Cb", "A#m", "Abm", "F#", "Gb", "C"] {
            assert_eq!(respelled(text), None, "{text}");
        }
        let chords = |text: &str| {
            Key::read(text)
                .unwrap()
                .chords()
                .iter()
                .map(|(numeral, chord)| format!("{numeral} {}", chord.name()))
                .collect::<Vec<_>>()
                .join(", ")
        };
        assert_eq!(
            chords("A"),
            "I A, ii Bm, iii C#m, IV D, V E, vi F#m, vii° G#dim"
        );
        assert_eq!(
            chords("Am"),
            "i Am, ii° Bdim, III C, iv Dm, v Em, VI F, VII G"
        );
        let a = Key::read("A").unwrap();
        assert_eq!(a.note(d(4, 0)).name(), "D");
        assert_eq!(a.note(d(7, -1)).name(), "G");
    }

    /// The chord the numeral `word` stands for in the key `key`, by its name.
    fn chord_of(key: &str, word: &str) -> String {
        let Some(Ok(numeral)) = Numeral::read(word) else {
            panic!("{word} reads as no numeral");
        };
        Key::read(key).unwrap().chord_of(&numeral).name()
    }

    /// The numeral of the chord `name` in the key `key`.
    fn numeral_of(key: &str, name: &str) -> String {
        Key::read(key)
            .unwrap()
            .numeral_of(&Chord::read(name).unwrap())
    }

    #[test]
    fn a_minor_keys_flat_three_six_and_seven_are_its_own_and_vii_diminished_stands_on_the_raised_seventh()
     {
        // A flat before III, VI or VII names the natural minor's degree, as the numeral alone does; a sharp raises it.
        for (word, name) in [
            ("i", "Am"),
            ("III", "C"),
            ("bIII", "C"),
            ("#III", "C#"),
            ("VI", "F"),
            ("bVI", "F"),
            ("VII", "G"),
            ("bVII", "G"),
            ("bVII7", "G7"),
            ("#VII", "G#"),
            ("vii", "Gm"),
            ("vii7", "Gm7"),
            ("V", "E"),
            ("V7", "E7"),
            ("ii°", "Bdim"),
            // The leading tone's chords stand on the raised seventh; a flat before them names the natural one.
            ("vii°", "G#dim"),
            ("vii°7", "G#dim7"),
            ("viiø7", "G#m7b5"),
            ("bvii°", "Gdim"),
        ] {
            assert_eq!(chord_of("Am", word), name, "{word} in A minor");
        }
        // A major key's flats are flats: bIII is C in A, bVII G, and vii° G#dim.
        assert_eq!(chord_of("A", "bIII"), "C");
        assert_eq!(chord_of("A", "III"), "C#");
        assert_eq!(chord_of("A", "vii°"), "G#dim");
        // And back: the numeral the board writes under a chord.
        for (name, word) in [
            ("G", "VII"),
            ("G#dim", "vii°"),
            ("G#dim7", "vii°7"),
            ("G#m7b5", "viiø7"),
            ("G#", "#VII"),
            ("Gm", "vii"),
            ("Gdim", "bvii°"),
            ("C", "III"),
            ("F", "VI"),
            ("E7", "V7"),
            ("Dm", "iv"),
        ] {
            assert_eq!(numeral_of("Am", name), word, "{name} in A minor");
        }
        // A named chord a semitone under the natural minor's III, VI or VII takes two flats, as one names the scale's
        // note: shown, not read.
        assert_eq!(numeral_of("Am", "Cb"), "bbIII");
        // Left as it is: a named chord two semitones off its letter's note in a major key.
        assert_eq!(numeral_of("C", "Ebbm"), "bbiii");
    }

    #[test]
    fn a_numerals_bass_is_a_degree_of_the_key_spelled_from_it() {
        for (key, word, name) in [
            ("A", "IV/6", "D/F#"),
            ("A", "I/3", "A/C#"),
            ("A", "V/7", "E/G#"),
            ("A", "IV/b6", "D/F"),
            ("A", "I/5", "A/E"),
            ("Am", "i/3", "Am/C"),
            ("Am", "i/b3", "Am/C"),
            ("Am", "i/#3", "Am/C#"),
            ("Am", "iv/b6", "Dm/F"),
            ("Am", "V/7", "E/G"),
            ("Am", "V/#7", "E/G#"),
            ("E", "IV/6", "A/C#"),
            ("Eb", "I/3", "Eb/G"),
        ] {
            assert_eq!(chord_of(key, word), name, "{word} in {key}");
        }
        for (key, name, word) in [
            ("A", "A/C#", "I/3"),
            ("A", "D/F#", "IV/6"),
            ("A", "A/C", "I/b3"),
            ("A", "E/G#", "V/7"),
            ("Am", "Am/C", "i/3"),
            ("Am", "Am/C#", "i/#3"),
            ("Am", "E/G#", "V/#7"),
        ] {
            assert_eq!(numeral_of(key, name), word, "{name} in {key}");
        }
        // A note name after a numeral is refused, as it would not move with the key, with a degree to write instead.
        for (word, says) in [
            ("I/C#", "`C#` after the / is a note"),
            ("IV/F#", "write IV/6"),
            ("I/9", "`9` after the / is no degree of the key"),
            ("I/bb3", "`bb3` after the / is no degree"),
        ] {
            match Numeral::read(word) {
                Some(Err(why)) => assert!(why.contains(says), "{word}: {why}"),
                other => panic!("{word}: {other:?}"),
            }
        }
    }

    #[test]
    fn a_lowercase_numeral_with_a_quality_of_no_third_or_a_major_one_is_refused_for_what_it_lacks()
    {
        for (word, says) in [
            ("iisus4", "`sus4` is a quality with no minor third"),
            ("ii5", "`5` is a quality with no minor third"),
            ("ii7sus4", "`7sus4` is a quality with no minor third"),
            ("iimaj7", "`maj7` is a quality of a major third"),
            ("ii+", "`+` is a quality of a major third"),
            ("IIq", "`q` is no quality"),
            ("iiq", "`q` is no quality"),
        ] {
            match Numeral::read(word) {
                Some(Err(why)) => assert!(why.contains(says), "{word}: {why}"),
                other => panic!("{word}: {other:?}"),
            }
        }
        assert!(matches!(Numeral::read("IIsus4"), Some(Ok(_))));
    }

    #[test]
    fn every_numeral_in_every_key_reads_back_from_the_numeral_of_its_chord() {
        let keys: Vec<Key> = (0..7)
            .flat_map(|letter| (-1..=1).map(move |accidental| Note { letter, accidental }))
            .flat_map(|tonic| [false, true].map(|minor| Key { tonic, minor }))
            .filter(|key| key.signature().abs() <= MOST_ACCIDENTALS)
            .collect();
        assert_eq!(keys.len(), 30);
        let mut checked = 0;
        for key in &keys {
            for step in 0..7 {
                for shift in -1..=1 {
                    for quality in Quality::ALL {
                        let basses = if quality == Quality::Major {
                            (0..7)
                                .flat_map(|step| (-1..=1).map(move |shift| Some((step, shift))))
                                .chain([None])
                                .collect()
                        } else {
                            vec![None]
                        };
                        for bass in basses {
                            let numeral = Numeral {
                                step,
                                shift,
                                quality,
                                bass,
                            };
                            let chord = key.chord_of(&numeral);
                            let written = key.numeral_of(&chord);
                            let Some(Ok(read)) = Numeral::read(&written) else {
                                panic!(
                                    "{written}, of {numeral:?} in {}, reads as no numeral",
                                    key.name()
                                );
                            };
                            assert_eq!(key.chord_of(&read), chord, "{written} in {}", key.name());
                            // The same numeral, but where a flat in a minor key names the scale's own III, VI or VII
                            // (or its bass 3, 6 or 7), which reads back without it.
                            let alias = |step: u8, shift: i8, raised: bool| {
                                key.minor && !raised && matches!(step, 2 | 5 | 6) && shift == -1
                            };
                            let same = Numeral {
                                shift: if alias(step, shift, step == 6 && raised(quality)) {
                                    0
                                } else {
                                    shift
                                },
                                bass: bass.map(|(step, shift)| {
                                    (step, if alias(step, shift, false) { 0 } else { shift })
                                }),
                                ..numeral
                            };
                            assert_eq!(read, same, "{written} in {}", key.name());
                            checked += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(checked, 30 * 7 * 3 * (16 + 22));
    }
}
