//! The pictures of the guitar boards, as drawings ([`symbios_canvas_protocol::Drawing`]): a chord box ([`ChordBox`]), a
//! fretboard ([`Fretboard`]) and the circle of fifths ([`circle`]).
//!
//! The colours read on the dark theme and on the light one. A word drawn on a dot needs a dot whose colour stays as it
//! is on both themes, as the word on it does: so the dots and bands that carry words are given as `#rrggbb`. The
//! root's orange ([`ROOT`]) and the other notes' blue ([`NOTE`]) are at a contrast of about 4 to 1 against both themes'
//! grounds and against the white words on them. The light orange of a marked key's other chords on the circle,
//! `#ffa94d`, is at about 9 to 1 against the dark ground but under 2 to 1 against the light one, where the circle's
//! lines round it and its near-black words, at 8 to 1 on it, tell it apart. The strings, the frets and the inlays are
//! `gray`, which the canvas shades for its theme, and every other word is in the theme's own colour, as a shape with
//! neither stroke nor fill is drawn.
//!
//! Each picture is drawn at [`SCALE`] points a unit, and keeps few shapes: a box's strings and its frets are one
//! polyline each, so that a box takes at most 23 shapes and 44 points, and the compact box of a progression's strip,
//! without the notes' names under the strings, at most 17 shapes and 39 points, so that the strips of many boxes keep
//! within the shapes one call carries.

use serde_json::{Value, json};

use super::theory::{Chord, Key, Note, Quality};
use super::voicing::{Fingering, STRING_NAMES, number};

/// The fill of the root's dots, and of the band of a key marked on the circle: a deep orange.
pub const ROOT: &str = "#d9480f";

/// The fill of the other notes' dots: a mid blue.
pub const NOTE: &str = "#1c7ed6";

/// The colour of the words on a dot or a marked band.
const ON_DOT: &str = "#ffffff";

/// The fill of a barre: a mid gray, under the dots it holds.
pub const BARRE: &str = "#868e96";

/// The fill of the bands of a marked key's other chords on the circle: a light orange.
const NEAR: &str = "#ffa94d";

/// The colour of the words on such a band: near black.
const ON_NEAR: &str = "#212529";

/// The colour of the strings, the frets, the inlays and the circle's lines, which the canvas shades for its theme.
pub const LINES: &str = "gray";

/// Points a unit: each picture's size is its view's this many times over.
pub const SCALE: f64 = 1.5;

/// `value` rounded to a hundredth, so that a document holds no long tails of digits.
pub fn at(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// A fret's place in words, as a tip says it: open, first fret, twenty-fourth fret.
pub fn fret_words(fret: u8) -> String {
    const ORDINALS: [&str; 25] = [
        "open",
        "first",
        "second",
        "third",
        "fourth",
        "fifth",
        "sixth",
        "seventh",
        "eighth",
        "ninth",
        "tenth",
        "eleventh",
        "twelfth",
        "thirteenth",
        "fourteenth",
        "fifteenth",
        "sixteenth",
        "seventeenth",
        "eighteenth",
        "nineteenth",
        "twentieth",
        "twenty-first",
        "twenty-second",
        "twenty-third",
        "twenty-fourth",
    ];
    match ORDINALS.get(usize::from(fret)) {
        Some(&"open") => "open".to_owned(),
        Some(ordinal) => format!("{ordinal} fret"),
        None => format!("fret {fret}"),
    }
}

/// The tip of a note on `string`, its place from the low E string up, at `fret`: the string, the fret, the note and
/// what it is to its chord or scale, as "D string, second fret: E, the fifth".
pub fn tip(string: usize, fret: u8, note: &str, role: Option<&str>) -> String {
    let role = role.map_or_else(String::new, |role| format!(", {role}"));
    format!(
        "{} string, {}: {note}{role}",
        tip_name(string),
        fret_words(fret)
    )
}

/// The name a tip gives the string `string`, its place from the low E string up, at its start: Low E, A, High E.
fn tip_name(string: usize) -> String {
    let mut name = STRING_NAMES[string].to_owned();
    if let Some(first) = name.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    name
}

/// The id of a note's shape on `string`, its place from the low E string up, at `fret`, as the strings are numbered:
/// `s5f2` for the A string's second fret, `s5f0` for it open.
pub fn dot_id(string: usize, fret: u8) -> String {
    format!("s{}f{fret}", number(string))
}

/// A note a box or a fretboard draws: where, its colour, the words on it, and its tip.
#[derive(Debug, Clone, PartialEq)]
pub struct Dot {
    /// Its string, its place from the low E string up.
    pub string: usize,
    /// Its fret, 0 for the open string.
    pub fret: u8,
    /// Whether it is the root, drawn in [`ROOT`] rather than [`NOTE`].
    pub root: bool,
    /// The words on it: a finger, or a note's name or degree; none for a dot with no words.
    pub words: Option<String>,
    /// Its tip ([`tip`]).
    pub tip: String,
}

impl Dot {
    /// Its fill.
    fn fill(&self) -> &'static str {
        if self.root { ROOT } else { NOTE }
    }
}

/// A chord box: the name on top, the nut or the first fret's number, 4 or 5 frets, a dot with its finger for each
/// fretted note, a barre as one rounded bar under the dots it holds, a ring over each open string and a cross over
/// each muted one, and each string's note under it; or, compact, as a progression's strip draws it, without the notes
/// under the strings, which the tips and the caption name.
pub struct ChordBox<'a> {
    /// The name on top.
    pub name: &'a str,
    /// The fingering it shows.
    pub fingering: &'a Fingering,
    /// Each string's note, from the low E string up: its name, whether it is the root, and what it is to the chord,
    /// for its tip; `None` for a muted string.
    pub notes: [Option<(String, bool, Option<&'static str>)>; 6],
    /// Whether it is mirrored for a left-handed player, the low E string on the right.
    pub left_handed: bool,
    /// Whether each string's note is named under it: `false` for the compact box of a progression's strip.
    pub names: bool,
}

/// A box's units: the room between two strings.
const STRING_GAP: f64 = 16.0;

/// The room between two frets.
const FRET_GAP: f64 = 20.0;

/// Where the low E string is across, leaving room for the first fret's number at its left.
const FIRST_STRING: f64 = 32.0;

/// A box's width.
pub const BOX_WIDTH: f64 = 126.0;

/// Where the nut is down, the top of the first fret.
const NUT: f64 = 46.0;

/// Where the rings over the open strings and the crosses over the muted ones are down.
const MARKS: f64 = 36.0;

/// A dot's radius in a box.
const BOX_DOT: f64 = 6.5;

impl ChordBox<'_> {
    /// Where the middle of a box's strings is across, under its name: mirrored for a left-handed player.
    pub fn middle(left_handed: bool) -> f64 {
        let middle = FIRST_STRING + STRING_GAP * 2.5;
        if left_handed {
            BOX_WIDTH - middle
        } else {
            middle
        }
    }

    /// Where the string `string`, its place from the low E string up, is across: mirrored for a left-handed player.
    fn x(&self, string: usize) -> f64 {
        let x = FIRST_STRING + STRING_GAP * string as f64;
        if self.left_handed { BOX_WIDTH - x } else { x }
    }

    /// Its width and its height in its units, for the frets it shows: room under them for the notes' names, or a
    /// little for a compact box.
    pub fn units(&self) -> [f64; 2] {
        let (_, frets) = self.fingering.shown();
        let under = if self.names { 22.0 } else { 6.0 };
        [BOX_WIDTH, NUT + FRET_GAP * f64::from(frets) + under]
    }

    /// Its shapes, in its units from its top left corner, each note's id after `prefix` ([`dot_id`]), so that boxes
    /// side by side in one drawing give their ids apart.
    pub fn shapes(&self, prefix: &str) -> Vec<Value> {
        let (first, frets) = self.fingering.shown();
        let bottom = NUT + FRET_GAP * f64::from(frets);
        let (left, right) = (self.x(0), self.x(5));
        let middle = (left + right) / 2.0;
        let row = |fret: u8| NUT + FRET_GAP * (f64::from(fret - first) + 0.5);
        let mut shapes = Vec::new();
        // The frets and the strings, a polyline each, back and forth: the parts that join them lie on the outer
        // strings and on the top and bottom frets.
        let fret_lines: Vec<[f64; 2]> = (0..=frets)
            .flat_map(|fret| {
                let y = NUT + FRET_GAP * f64::from(fret);
                if fret % 2 == 0 {
                    [[left, y], [right, y]]
                } else {
                    [[right, y], [left, y]]
                }
            })
            .collect();
        let string_lines: Vec<[f64; 2]> = (0..6)
            .flat_map(|string| {
                let x = self.x(string);
                if string % 2 == 0 {
                    [[x, NUT], [x, bottom]]
                } else {
                    [[x, bottom], [x, NUT]]
                }
            })
            .collect();
        shapes.push(json!({"polyline": fret_lines, "stroke": LINES}));
        shapes.push(json!({"polyline": string_lines, "stroke": LINES}));
        if first == 1 {
            shapes.push(json!({"line": [left, NUT, right, NUT], "stroke_width": 4}));
        } else {
            let (x, align) = if self.left_handed {
                (left + 8.0, "left")
            } else {
                (left - 8.0, "right")
            };
            shapes.push(json!({
                "text": format!("{first}fr"), "at": [x, row(first)], "size": 10, "align": align
            }));
        }
        if let Some(barre) = self.fingering.barre {
            let (low, high) = (self.x(barre.low), self.x(barre.high));
            let y = row(barre.fret);
            shapes.push(json!({
                "rect": [at(low.min(high) - BOX_DOT), at(y - BOX_DOT), at((high - low).abs() + 2.0 * BOX_DOT),
                         2.0 * BOX_DOT],
                "radius": BOX_DOT, "fill": BARRE,
                "tip": format!(
                    "Barre: finger {} across the strings from the {} string to the {} string, {}",
                    barre.finger, STRING_NAMES[barre.low], STRING_NAMES[barre.high], fret_words(barre.fret)
                )
            }));
        }
        for (string, fret) in self.fingering.sounding() {
            let Some((note, root, role)) = &self.notes[string] else {
                continue;
            };
            let dot = Dot {
                string,
                fret,
                root: *root,
                words: self
                    .fingering
                    .fingers
                    .and_then(|fingers| fingers[string])
                    .map(|finger| finger.to_string()),
                tip: tip(string, fret, note, *role),
            };
            let x = self.x(string);
            let id = format!("{prefix}{}", dot_id(string, fret));
            if fret == 0 {
                shapes.push(json!({
                    "id": id, "circle": [x, MARKS, 3.6], "stroke": dot.fill(), "stroke_width": 1.6, "tip": dot.tip
                }));
                continue;
            }
            let y = row(fret);
            shapes.push(json!({"id": id, "circle": [x, at(y), BOX_DOT], "fill": dot.fill(), "tip": dot.tip}));
            if let Some(words) = dot.words {
                shapes.push(
                    json!({"text": words, "at": [x, at(y + 0.6)], "size": 9.5, "fill": ON_DOT}),
                );
            }
        }
        for string in (0..6).filter(|string| self.fingering.frets[*string].is_none()) {
            shapes.push(json!({
                "text": "×", "at": [self.x(string), MARKS], "size": 15,
                "tip": format!("{} string: not played", tip_name(string))
            }));
        }
        for (string, note) in self.notes.iter().enumerate().filter(|_| self.names) {
            if let Some((note, ..)) = note {
                // A name of three letters, as Bbb, is drawn smaller, to keep apart from the next string's.
                let size = if note.chars().count() > 2 { 7.5 } else { 9.0 };
                shapes.push(
                    json!({"text": note, "at": [self.x(string), bottom + 11.0], "size": size}),
                );
            }
        }
        // A long name, as frets given may carry, is drawn smaller to keep within the box.
        let characters = self.name.chars().count().max(1) as f64;
        let size = at((BOX_WIDTH - 8.0) / (0.62 * characters)).min(16.0);
        shapes.push(json!({"text": self.name, "at": [middle, 16.0], "size": size}));
        shapes
    }

    /// The box as the content of an item: a drawing of its shapes, drawn at [`SCALE`] points a unit.
    pub fn content(&self) -> Value {
        let [width, height] = self.units();
        json!({
            "kind": "draw",
            "view": [0.0, 0.0, width, height],
            "size": [at(width * SCALE), at(height * SCALE)],
            "shapes": self.shapes(""),
        })
    }
}

/// A fretboard: the strings across, the high E string on top as in tab, the nut on the left, frets from it to `last`,
/// the inlays and the fret numbers, and the notes as dots with their words, the open strings' left of the nut. The
/// inlays are drawn as the dots on the side of a neck, under the low E string, where no note's dot covers them.
pub struct Fretboard {
    /// The last fret it shows, 1 to 24.
    pub last: u8,
    /// The notes it shows.
    pub dots: Vec<Dot>,
    /// Whether it is mirrored for a left-handed player, the nut on the right.
    pub left_handed: bool,
}

/// A fretboard's units: the room between two strings.
const BOARD_STRING_GAP: f64 = 20.0;

/// The room between two frets.
const BOARD_FRET_GAP: f64 = 34.0;

/// Where the nut is across.
const BOARD_NUT: f64 = 58.0;

/// Where the high E string is down.
const BOARD_TOP: f64 = 14.0;

/// A dot's radius on a fretboard.
const BOARD_DOT: f64 = 8.5;

/// The frets that have an inlay; the twelfth and the twenty-fourth have two.
const INLAYS: [u8; 10] = [3, 5, 7, 9, 12, 15, 17, 19, 21, 24];

/// How far under the low E string the inlays are, clear of its dots.
const INLAYS_BELOW: f64 = 13.0;

/// How far under the low E string the fret numbers are, under the inlays.
const NUMBERS_BELOW: f64 = 26.0;

/// The strings' names a fretboard gives at its left, from the low E string up, the high one in lowercase as in tab.
const BOARD_NAMES: [&str; 6] = ["E", "A", "D", "G", "B", "e"];

impl Fretboard {
    /// Its width in its units.
    fn width(&self) -> f64 {
        BOARD_NUT + BOARD_FRET_GAP * f64::from(self.last) + 12.0
    }

    /// Where something at `x` from its left, as drawn for a right-handed player, is across: mirrored for a
    /// left-handed one.
    fn x(&self, x: f64) -> f64 {
        if self.left_handed {
            self.width() - x
        } else {
            x
        }
    }

    /// Where the note at `fret` is across: in the middle of its fret, or left of the nut for the open string.
    fn fret_x(&self, fret: u8) -> f64 {
        if fret == 0 {
            self.x(BOARD_NUT - 18.0)
        } else {
            self.x(BOARD_NUT + BOARD_FRET_GAP * (f64::from(fret) - 0.5))
        }
    }

    /// Where the string `string`, its place from the low E string up, is down: the high E string on top.
    fn y(string: usize) -> f64 {
        BOARD_TOP + BOARD_STRING_GAP * (5 - string) as f64
    }

    /// Its shapes, in its units.
    pub fn shapes(&self) -> Vec<Value> {
        let (top, bottom) = (Self::y(5), Self::y(0));
        let (nut, end) = (
            self.x(BOARD_NUT),
            self.x(BOARD_NUT + BOARD_FRET_GAP * f64::from(self.last)),
        );
        let mut shapes = Vec::new();
        let y = bottom + INLAYS_BELOW;
        let inlays: Vec<Value> = INLAYS
            .iter()
            .filter(|fret| **fret <= self.last)
            .flat_map(|fret| {
                let x = self.fret_x(*fret);
                if fret % 12 == 0 {
                    vec![
                        json!({"circle": [x - 5.0, y, 2.5]}),
                        json!({"circle": [x + 5.0, y, 2.5]}),
                    ]
                } else {
                    vec![json!({"circle": [x, y, 2.5]})]
                }
            })
            .collect();
        if !inlays.is_empty() {
            shapes.push(json!({"group": inlays, "fill": LINES}));
        }
        let fret_lines: Vec<[f64; 2]> = (1..=self.last)
            .flat_map(|fret| {
                let x = self.x(BOARD_NUT + BOARD_FRET_GAP * f64::from(fret));
                if fret % 2 == 1 {
                    [[x, top], [x, bottom]]
                } else {
                    [[x, bottom], [x, top]]
                }
            })
            .collect();
        let string_lines: Vec<[f64; 2]> = (0..6)
            .flat_map(|string| {
                let y = Self::y(string);
                if string % 2 == 0 {
                    [[nut, y], [end, y]]
                } else {
                    [[end, y], [nut, y]]
                }
            })
            .collect();
        if fret_lines.len() >= 2 {
            shapes.push(json!({"polyline": fret_lines, "stroke": LINES}));
        }
        shapes.push(json!({"polyline": string_lines, "stroke": LINES}));
        shapes.push(json!({"line": [nut, top, nut, bottom], "stroke_width": 4}));
        let names: Vec<Value> = BOARD_NAMES
            .iter()
            .enumerate()
            .map(|(string, name)| json!({"text": name, "at": [self.x(14.0), Self::y(string)], "size": 11}))
            .collect();
        shapes.push(json!({"group": names}));
        let numbers: Vec<Value> = (1..=self.last)
            .map(|fret| {
                json!({"text": fret.to_string(), "at": [self.fret_x(fret), bottom + NUMBERS_BELOW], "size": 10})
            })
            .collect();
        shapes.push(json!({"group": numbers}));
        for dot in &self.dots {
            let (x, y) = (self.fret_x(dot.fret), Self::y(dot.string));
            shapes.push(json!({
                "id": dot_id(dot.string, dot.fret), "circle": [x, y, BOARD_DOT], "fill": dot.fill(), "tip": dot.tip
            }));
            if let Some(words) = &dot.words {
                let size = match words.chars().count() {
                    0..=2 => 9.5,
                    3 => 8.0,
                    _ => 6.5,
                };
                shapes.push(
                    json!({"text": words, "at": [x, at(y + 0.5)], "size": size, "fill": ON_DOT}),
                );
            }
        }
        shapes
    }

    /// The fretboard as the content of an item: a drawing of its shapes, drawn at [`SCALE`] points a unit.
    pub fn content(&self) -> Value {
        let (width, height) = (self.width(), Self::y(0) + NUMBERS_BELOW + 8.0);
        json!({
            "kind": "draw",
            "view": [0.0, 0.0, width, height],
            "size": [at(width * SCALE), at(height * SCALE)],
            "shapes": self.shapes(),
        })
    }
}

/// The circle's bands, majors outside and their relative minors inside, from the top clockwise: each one's words and
/// the end of its shape's id, `major-<end>` or `minor-<end>`. The three bands at the bottom of each ring hold keys of
/// two names, as both are written, and name both, the sharp one first.
pub const BANDS: [[(&str, &str); 2]; 12] = [
    [("C", "c"), ("Am", "a")],
    [("G", "g"), ("Em", "e")],
    [("D", "d"), ("Bm", "b")],
    [("A", "a"), ("F#m", "f-sharp")],
    [("E", "e"), ("C#m", "c-sharp")],
    [("B/Cb", "b"), ("G#m/Abm", "g-sharp")],
    [("F#/Gb", "f-sharp"), ("D#m/Ebm", "d-sharp")],
    [("C#/Db", "d-flat"), ("A#m/Bbm", "b-flat")],
    [("Ab", "a-flat"), ("Fm", "f")],
    [("Eb", "e-flat"), ("Cm", "c")],
    [("Bb", "b-flat"), ("Gm", "g")],
    [("F", "f"), ("Dm", "d")],
];

/// The id of the band of the major keys at `place`, 0 at the top, or of the minor ones inside it.
pub fn band_id(place: usize, minor: bool) -> String {
    let kind = if minor { "minor" } else { "major" };
    format!("{kind}-{}", BANDS[place % 12][usize::from(minor)].1)
}

/// The place on the circle, 0 at the top to 11, of the band of the key of tonic `tonic`, major or `minor`: by its
/// relative major's fifths from C.
pub fn band_place(tonic: Note, minor: bool) -> usize {
    let major = if minor {
        (tonic.pitch() + 3) % 12
    } else {
        tonic.pitch()
    };
    usize::from(major * 7 % 12)
}

/// The circle's units: the outer ring's outer radius.
const OUTER: f64 = 124.0;

/// The radius between the rings.
const BETWEEN: f64 = 82.0;

/// The inner ring's inner radius.
const INNER: f64 = 44.0;

/// Whether the band of `chord` is inside, as a minor chord's, or outside, as a major one's; `None` for any other
/// chord, which has no band.
fn inside(chord: &Chord) -> Option<bool> {
    match chord.quality {
        Quality::Major => Some(false),
        Quality::Minor => Some(true),
        _ => None,
    }
}

/// The id of the band of `chord`, a major or a minor chord, on the circle: the band of the key it is the tonic chord
/// of. None for any other chord, such as a key's diminished one.
pub fn chord_band(chord: &Chord) -> Option<String> {
    let minor = inside(chord)?;
    Some(band_id(band_place(chord.root, minor), minor))
}

/// The circle of fifths as the content of an item: the twelve major keys' bands outside and their relative minors'
/// inside, each with its id ([`band_id`]), its words, and its key signature as its tip. With `key`, its band is
/// [`ROOT`] and the bands of its other major and minor chords ([`Key::chords`]) lighter, each naming its chord as the
/// key spells it, with its numeral, and the key and its signature are in the middle.
pub fn circle(key: Option<&Key>) -> Value {
    // Each band of the key's chords: its place, whether it is inside, the chord as the key spells it, its numeral,
    // and whether it is the key's own.
    let mut marked: Vec<(usize, bool, String, String, bool)> = Vec::new();
    if let Some(key) = key {
        for (numeral, chord) in key.chords() {
            let Some(minor) = inside(&chord) else {
                continue;
            };
            let own = chord.root == key.tonic;
            marked.push((
                band_place(chord.root, minor),
                minor,
                chord.name(),
                numeral,
                own,
            ));
        }
    }
    let mut bands = Vec::new();
    let mut words = Vec::new();
    for (place, pair) in BANDS.iter().enumerate() {
        let middle = -90.0 + 30.0 * place as f64;
        for (minor, (name, _)) in pair.iter().enumerate() {
            let minor = minor == 1;
            let (outer, inner) = if minor {
                (BETWEEN, INNER)
            } else {
                (OUTER, BETWEEN)
            };
            let mark = marked
                .iter()
                .find(|(spot, inside, ..)| *spot == place && *inside == minor);
            let tips: Vec<String> = name
                .split('/')
                .filter_map(Key::read)
                .map(|key| format!("{}: {}", key.name(), key.signature_words()))
                .collect();
            let mut band = json!({
                "id": band_id(place, minor), "arc": [0, 0, outer, middle - 15.0, middle + 15.0], "inner": inner,
                "tip": tips.join("; ")
            });
            let ink = match mark {
                Some((.., true)) => {
                    band["fill"] = json!(ROOT);
                    Some(ON_DOT)
                }
                Some(_) => {
                    band["fill"] = json!(NEAR);
                    Some(ON_NEAR)
                }
                None => {
                    band["fill"] = json!(LINES);
                    band["opacity"] = json!(0.16);
                    None
                }
            };
            bands.push(band);
            // The words stacked in the band's middle: its keys, one a line; or, on a band of the key's chords, the
            // chord as the key spells it, Abm on the band of G#m in Eb minor, then its numeral.
            let radius = (outer + inner) / 2.0;
            let (x, y) = (
                radius * middle.to_radians().cos(),
                radius * middle.to_radians().sin(),
            );
            let single = if minor { 11.0 } else { 14.0 };
            let lines: Vec<(String, f64)> = match mark {
                Some((_, _, chord, numeral, _)) => {
                    vec![(chord.clone(), single), (numeral.clone(), 10.0)]
                }
                None if name.contains('/') => {
                    let size = if minor { 9.0 } else { 11.0 };
                    name.split('/')
                        .map(|part| (part.to_owned(), size))
                        .collect()
                }
                None => vec![((*name).to_owned(), single)],
            };
            let height: f64 = lines.iter().map(|(_, size)| size * 1.1).sum();
            let mut top = y - height / 2.0;
            for (line, size) in lines {
                let mut text =
                    json!({"text": line, "at": [at(x), at(top + size * 0.55)], "size": size});
                if let Some(ink) = ink {
                    text["fill"] = json!(ink);
                }
                words.push(text);
                top += size * 1.1;
            }
        }
    }
    // The lines between the bands: the rings' three circles, and a spoke between each two bands.
    let mut lines: Vec<Value> = [OUTER, BETWEEN, INNER]
        .iter()
        .map(|radius| json!({"circle": [0, 0, radius]}))
        .collect();
    for place in 0..12 {
        let angle = (-105.0 + 30.0 * f64::from(place)).to_radians();
        let (cos, sin) = (angle.cos(), angle.sin());
        lines.push(
            json!({"line": [at(INNER * cos), at(INNER * sin), at(OUTER * cos), at(OUTER * sin)]}),
        );
    }
    let mut shapes = bands;
    shapes.push(json!({"group": lines, "stroke": LINES, "stroke_width": 1.2}));
    shapes.extend(words);
    if let Some(key) = key {
        let count = key.signature();
        let signature = match count {
            0 => "no sharps or flats".to_owned(),
            1 => "1 sharp".to_owned(),
            -1 => "1 flat".to_owned(),
            more if more > 0 => format!("{more} sharps"),
            more => format!("{} flats", more.unsigned_abs()),
        };
        shapes.push(json!({"text": key.name(), "at": [0, -7], "size": 13}));
        shapes.push(json!({"text": signature, "at": [0, 10], "size": 8.5}));
    }
    let side = 2.0 * (OUTER + 6.0);
    json!({
        "kind": "draw",
        "view": [-side / 2.0, -side / 2.0, side, side],
        "size": [side * SCALE, side * SCALE],
        "shapes": shapes,
    })
}
