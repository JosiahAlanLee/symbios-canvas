//! `canvas guitar chord`: a board of chord boxes, one for each chord named, or with `--all` one for each fingering the
//! kit knows of each chord, in rows ([`super::voicing`] for the fingerings, [`ChordBox`] for the box).
//!
//! Every word is read before anything is written: a word that is no chord the kit reads, a chord it knows no fingering
//! for, and frets given that no box can show are each refused with [`Code::BadArguments`] at that word, with a hint
//! that says what the kit knows for that root and how to give frets.
//!
//! Frets given under a name, `<name>=<frets>`, are drawn as given, the name their label. When the name is a chord the
//! frets sound, by the rules every fingering of the kit keeps ([`voicing::sounds`]), the chord names the notes, the
//! caption's words and what each note is to it; otherwise the notes are those the frets sound, as for a name that is
//! no chord.

use serde_json::{Map, Value, json};
use symbios_canvas_protocol::{Code, Failure};

use super::picture::ChordBox;
use super::theory::{Chord, Note, Quality, Unread};
use super::voicing::{self, Fingering, MOST_SHOWN, pitch, read_frets};
use super::{CHORD_TAKES, row_lengths};
use crate::kit::Written;
use crate::words::{Words, refused};

/// The most chords one board holds.
pub const MOST_CHORDS: usize = 24;

/// The most boxes one board holds, with `--all`.
pub const MOST_BOXES: usize = 48;

/// The most boxes a row holds.
const ROW: usize = 6;

/// How to give a chord's frets, as a hint says it.
const FRETS_HINT: &str = "give a chord's frets as <name>=<frets>, a fret or x for each string from the low E string \
                          up, such as Am=x02210, or with dashes when a fret is past 9, such as Bm=x-14-16-16-15-14";

/// A chord as its word gives it, ready to be drawn: here, and on a progression's strips ([`super::progression`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Named {
    /// The name its box shows: the chord's as the kit writes it, or the label of frets given.
    pub name: String,
    /// The chord it is, when its name reads as one and, for frets given, they sound it.
    pub chord: Option<Chord>,
    /// Its fingerings, the first the one a box shows without `--all`.
    pub fingerings: Vec<Fingering>,
}

/// What `canvas guitar chord` writes from its words: a box for each chord, the items `chord-1` and on, in rows of up
/// to six, as even as they can be; with `--all`, a box for each fingering the kit knows, a row for each chord; the
/// boxes mirrored with `--left-handed`; the board titled `--title`, or with the chords' names; its tab brought to the
/// front with `--show`; and `chords` added to the answer, each box's item, chord, frets, fingers and notes.
pub fn write(words: &Words) -> Result<Written, Failure> {
    let given = words.arguments_from(1);
    if given.len() > MOST_CHORDS {
        return Err(refused(
            &CHORD_TAKES,
            format!(
                "`guitar chord` takes at most {MOST_CHORDS} chords, and was given {}: put the others on a board of \
                 their own",
                given.len()
            ),
        ));
    }
    let chords = given
        .iter()
        .map(|word| read(word))
        .collect::<Result<Vec<_>, _>>()?;
    let all = words.flag("all");
    let boxes: usize = chords
        .iter()
        .map(|named| if all { named.fingerings.len() } else { 1 })
        .sum();
    if boxes > MOST_BOXES {
        return Err(refused(
            &CHORD_TAKES,
            format!(
                "`--all` gives {boxes} boxes for these {} chords, and a board holds at most {MOST_BOXES}: give fewer \
                 chords",
                chords.len()
            ),
        ));
    }
    let left_handed = words.flag("left-handed");
    let (mut items, mut answered, mut runs) = (Vec::new(), Vec::new(), Vec::new());
    for named in &chords {
        let shown = if all {
            &named.fingerings[..]
        } else {
            &named.fingerings[..1]
        };
        let mut run = Vec::new();
        for fingering in shown {
            let id = format!("chord-{}", items.len() + 1);
            let (item, answer) = boxed(&id, named, fingering, left_handed);
            items.push(item);
            answered.push(answer);
            run.push(json!({"item": id}));
        }
        runs.push(run);
    }
    // Without --all, the boxes are one run, laid out in rows together.
    if !all {
        runs = vec![runs.concat()];
    }
    let mut rows = Vec::new();
    for run in runs {
        let mut nodes = run.into_iter();
        for length in row_lengths(nodes.len(), ROW) {
            rows.push(json!({"row": nodes.by_ref().take(length).collect::<Vec<_>>()}));
        }
    }
    let title = words.value("title").map_or_else(
        || {
            chords
                .iter()
                .map(|named| named.name.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        },
        str::to_owned,
    );
    Ok(Written {
        document: json!({"title": title, "items": items, "layout": {"column": rows}}),
        show: words.flag("show"),
        reset_state: false,
        wait: None,
        adds: Map::from_iter([("chords".to_owned(), Value::Array(answered))]),
    })
}

/// The chord `word` gives, with its fingerings: a chord's name, or a name and frets given, `<name>=<frets>`; or why
/// the kit can draw no box for it.
pub(super) fn read(word: &str) -> Result<Named, Failure> {
    if let Some((label, frets)) = word.split_once('=') {
        let wrong = |problem: String| {
            Failure::new(
                Code::BadArguments,
                format!("`{word}` {problem}"),
                FRETS_HINT,
            )
        };
        if label.is_empty() {
            return Err(wrong(
                "gives frets with no name: write the name before the =".to_owned(),
            ));
        }
        let frets = read_frets(frets)
            .map_err(|why| wrong(format!("gives frets the kit cannot read: {why}")))?;
        let fingering = Fingering::given(frets);
        if fingering.sounding().next().is_none() {
            return Err(wrong(
                "sounds no string: give a fret to one string at least".to_owned(),
            ));
        }
        let (_, frets) = fingering.shown();
        if frets > MOST_SHOWN {
            return Err(wrong(format!(
                "reaches over {frets} frets, and a box shows at most {MOST_SHOWN}"
            )));
        }
        // The name's chord names the notes only when the frets sound it, as every fingering the kit gives does.
        let chord = Chord::read(label)
            .ok()
            .filter(|chord| voicing::sounds(chord, &fingering));
        return Ok(Named {
            name: label.to_owned(),
            chord,
            fingerings: vec![fingering],
        });
    }
    let chord = Chord::read(word).map_err(|unread| match unread {
        Unread::Root => no_chord(
            word,
            "is no chord: it does not begin with a root, a letter from A to G",
            None,
        ),
        Unread::Quality(root, rest) => no_chord(
            word,
            &format!(
                "is no chord the kit knows: `{rest}` is no quality it reads after {}",
                root.name()
            ),
            Some(root),
        ),
        Unread::Bass(root, bass) => no_chord(
            word,
            &format!("is no chord the kit knows: `{bass}` after the / is no note"),
            Some(root),
        ),
    })?;
    named(word, chord)
}

/// `chord`, which `word` names, with its fingerings; or, when the kit knows none, why, with a hint at what it knows
/// for its root and at how to give frets.
pub(super) fn named(word: &str, chord: Chord) -> Result<Named, Failure> {
    let fingerings = voicing::fingerings(&chord);
    if fingerings.is_empty() {
        let plain = Chord {
            bass: None,
            ..chord
        };
        let bass = chord.bass.map_or_else(String::new, Note::name);
        return Err(no_chord(
            word,
            &format!(
                "is a chord the kit knows no fingering for: no fingering of {} it knows takes {bass} under it, as \
                 its lowest note",
                plain.name()
            ),
            Some(chord.root),
        ));
    }
    Ok(Named {
        name: chord.name(),
        chord: Some(chord),
        fingerings,
    })
}

/// The failure for the word `word`, which `problem` says is no chord the kit can draw, with a hint at what it knows for
/// `root`, when the word begins with one, and at how to give frets.
fn no_chord(word: &str, problem: &str, root: Option<Note>) -> Failure {
    let known = match root {
        Some(root) => {
            let mut names: Vec<String> = Quality::ALL
                .iter()
                .map(|quality| format!("{}{}", root.name(), quality.suffix()))
                .collect();
            let last = names.pop().unwrap_or_default();
            // A slash chord the kit has a fingering for: the major chord over its third, or else over its fifth.
            let major = Chord {
                root,
                quality: Quality::Major,
                bass: None,
            };
            let example = major.notes()[1..]
                .iter()
                .map(|bass| Chord {
                    bass: Some(*bass),
                    ..major
                })
                .find(|slash| !voicing::fingerings(slash).is_empty())
                .map_or_else(String::new, |slash| format!(", such as {}", slash.name()));
            format!(
                "for {} the kit knows {} and {last}, and many over a bass{example}",
                root.name(),
                names.join(", "),
            )
        }
        None => "a chord is a root, a letter from A to G with # or b, then its quality, such as A, Am, F#m7b5 or \
                 Bb7, and for a slash chord / and its bass, such as D/F#"
            .to_owned(),
    };
    Failure::new(
        Code::BadArguments,
        format!("`{word}` {problem}"),
        format!("{known}; or {FRETS_HINT}"),
    )
}

/// Each string's note as a box of `fingering` of `named` names it, from the low E string up: its name, whether it is
/// the root, and what it is to the chord; `None` for a muted string ([`ChordBox::notes`]).
pub(super) fn strings(
    named: &Named,
    fingering: &Fingering,
) -> [Option<(String, bool, Option<&'static str>)>; 6] {
    std::array::from_fn(|string| {
        let fret = fingering.frets[string]?;
        let sounded = pitch(string, fret);
        Some(match &named.chord {
            Some(chord) => {
                let (note, role) = chord.spell(sounded);
                (note.name(), role.is_root(), role.words())
            }
            None => (Note::of_pitch(sounded, false).name(), false, None),
        })
    })
}

/// The item of the box with id `id` that shows `fingering` of `named`, and what the answer says of it.
fn boxed(id: &str, named: &Named, fingering: &Fingering, left_handed: bool) -> (Value, Value) {
    let strings = strings(named, fingering);
    let notes: Vec<String> = match &named.chord {
        Some(chord) => {
            let mut notes = chord.notes();
            if let Some(bass) = chord.bass
                && notes.iter().all(|note| note.pitch() != bass.pitch())
            {
                notes.push(bass);
            }
            notes.into_iter().map(Note::name).collect()
        }
        // Frets given under a name that is no chord, or not the chord they sound: the notes they sound, each once,
        // from the lowest up by how far above it each is, so that x02220 gives A C# E.
        None => {
            let lowest = fingering
                .lowest()
                .and_then(|string| fingering.frets[string].map(|fret| pitch(string, fret)))
                .unwrap_or(0);
            let mut sounded: Vec<u8> = fingering
                .sounding()
                .map(|(string, fret)| pitch(string, fret))
                .collect();
            sounded.sort_by_key(|sounded| (sounded + 12 - lowest) % 12);
            sounded.dedup();
            sounded
                .into_iter()
                .map(|sounded| Note::of_pitch(sounded, false).name())
                .collect()
        }
    };
    let words = named
        .chord
        .map_or_else(|| named.name.clone(), |chord| chord.words());
    let drawn = ChordBox {
        name: &named.name,
        fingering,
        notes: strings.clone(),
        left_handed,
        names: true,
    };
    let item = json!({
        "id": id,
        "caption": format!("{words}: {}", notes.join(" ")),
        "content": drawn.content(),
    });
    let answer = json!({
        "item": id,
        "chord": named.name,
        "frets": fingering.frets_text(),
        "fingers": fingering.fingers_text(),
        "notes": notes,
        "strings": strings.iter().map(|string| string.as_ref().map(|(name, ..)| name)).collect::<Vec<_>>(),
        "shape": fingering.shape.name(),
        "first_fret": fingering.shown().0,
    });
    (item, answer)
}

#[cfg(test)]
mod tests {
    use super::super::picture::{BARRE, NOTE, ROOT};
    use super::*;
    use crate::Env;
    use crate::document;

    /// `line` as `canvas guitar chord` reads its words.
    fn words(line: &[&str]) -> Words {
        let line: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
        Words::read(&CHORD_TAKES, &line).unwrap()
    }

    /// What `canvas guitar chord` writes from `line`, its document read as `board apply` reads a file's.
    fn written(line: &[&str]) -> Written {
        let written = write(&words(line)).unwrap();
        let read = document::read_text(&written.document.to_string(), &Env::default());
        assert!(read.is_ok(), "{line:?}: {read:?}");
        written
    }

    /// The shape with id `id` among `shapes`.
    fn shape<'a>(shapes: &'a Value, id: &str) -> &'a Value {
        shapes
            .as_array()
            .unwrap()
            .iter()
            .find(|shape| shape["id"] == id)
            .unwrap_or_else(|| panic!("no shape `{id}` in {shapes}"))
    }

    #[test]
    fn a_box_for_each_chord_in_a_row_and_the_answer_names_each_boxs_item_chord_frets_fingers_and_notes()
     {
        let written = written(&["song", "A7", "D7", "E7"]);
        let document = &written.document;

        assert_eq!(document["title"], "A7 D7 E7");
        assert_eq!(
            document["layout"],
            json!({"column": [{"row": [{"item": "chord-1"}, {"item": "chord-2"}, {"item": "chord-3"}]}]})
        );
        let items = document["items"].as_array().unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0]["id"], "chord-1");
        assert_eq!(items[0]["caption"], "A dominant seventh: A C# E G");
        assert_eq!(items[0]["content"]["kind"], "draw");
        assert!(!written.show && !written.reset_state && written.wait.is_none());
        assert_eq!(
            written.adds["chords"][0],
            json!({
                "item": "chord-1", "chord": "A7", "frets": "x02020", "fingers": "--2-3-",
                "notes": ["A", "C#", "E", "G"], "strings": [null, "A", "E", "G", "C#", "E"], "shape": "open",
                "first_fret": 1
            })
        );
        let chords: Vec<(&Value, &Value)> = written.adds["chords"]
            .as_array()
            .unwrap()
            .iter()
            .map(|chord| (&chord["chord"], &chord["frets"]))
            .collect();
        assert_eq!(
            chords,
            [
                (&json!("A7"), &json!("x02020")),
                (&json!("D7"), &json!("xx0212")),
                (&json!("E7"), &json!("020100"))
            ]
        );
        assert_eq!(written.adds.len(), 1);
    }

    #[test]
    fn a_boxs_dots_sit_on_their_strings_and_frets_the_roots_orange_with_their_fingers_and_tips() {
        let written = written(&["song", "A7"]);
        let shapes = &written.document["items"][0]["content"]["shapes"];

        // The A string's open A, the root: a ring over the nut, orange; the open G and E rings blue.
        let root = shape(shapes, "s5f0");
        assert_eq!(root["circle"], json!([48.0, 36.0, 3.6]));
        assert_eq!(
            (&root["stroke"], &root["fill"]),
            (&json!(ROOT), &Value::Null)
        );
        assert_eq!(root["tip"], "A string, open: A, the root");
        for (id, x) in [("s3f0", 80.0), ("s1f0", 112.0)] {
            assert_eq!(shape(shapes, id)["circle"], json!([x, 36.0, 3.6]), "{id}");
            assert_eq!(shape(shapes, id)["stroke"], NOTE, "{id}");
        }
        // The D string's E and the B string's C# at the second fret, filled blue, under their fingers.
        let fifth = shape(shapes, "s4f2");
        assert_eq!(fifth["circle"], json!([64.0, 76.0, 6.5]));
        assert_eq!(fifth["fill"], NOTE);
        assert_eq!(fifth["tip"], "D string, second fret: E, the fifth");
        assert_eq!(
            shape(shapes, "s2f2")["tip"],
            "B string, second fret: C#, the major third"
        );
        let texts: Vec<&Value> = shapes
            .as_array()
            .unwrap()
            .iter()
            .filter(|shape| shape["text"].is_string())
            .map(|shape| &shape["text"])
            .collect();
        for text in ["2", "3", "×", "A7", "A", "E", "G", "C#"] {
            assert!(texts.contains(&&json!(text)), "{text}: {texts:?}");
        }
        // The nut, and no first fret's number.
        assert!(
            shapes
                .as_array()
                .unwrap()
                .iter()
                .any(|shape| shape["line"] == json!([32.0, 46.0, 112.0, 46.0])
                    && shape["stroke_width"] == 4)
        );
        assert!(
            !texts
                .iter()
                .any(|text| text.as_str().unwrap().ends_with("fr"))
        );
    }

    #[test]
    fn a_barre_is_one_bar_under_its_dots_and_a_box_higher_up_names_its_first_fret() {
        let written = written(&["song", "F", "A", "--all"]);
        let items = written.document["items"].as_array().unwrap();
        let fingerings: Vec<(&Value, &Value, &Value)> = written.adds["chords"]
            .as_array()
            .unwrap()
            .iter()
            .map(|chord| (&chord["frets"], &chord["shape"], &chord["first_fret"]))
            .collect();

        assert_eq!(
            fingerings,
            [
                (&json!("133211"), &json!("open"), &json!(1)),
                (&json!("x-8-10-10-10-8"), &json!("A shape"), &json!(8)),
                (&json!("x02220"), &json!("open"), &json!(1)),
                (&json!("577655"), &json!("E shape"), &json!(5)),
                (&json!("x-12-14-14-14-12"), &json!("A shape"), &json!(12)),
            ]
        );
        // A row for each chord.
        assert_eq!(
            written.document["layout"]["column"],
            json!([
                {"row": [{"item": "chord-1"}, {"item": "chord-2"}]},
                {"row": [{"item": "chord-3"}, {"item": "chord-4"}, {"item": "chord-5"}]}
            ])
        );
        // F: the barre across all six strings at the first fret, under the dots of the low E, B and high E strings.
        let f = &items[0]["content"]["shapes"];
        let bars: Vec<&Value> = f
            .as_array()
            .unwrap()
            .iter()
            .filter(|shape| shape["rect"].is_array())
            .collect();
        assert_eq!(bars.len(), 1);
        assert_eq!(bars[0]["rect"], json!([25.5, 49.5, 93.0, 13.0]));
        assert_eq!(bars[0]["fill"], BARRE);
        let at = |wanted: &Value| {
            f.as_array()
                .unwrap()
                .iter()
                .position(|other| other == wanted)
        };
        for id in ["s6f1", "s2f1", "s1f1"] {
            assert!(at(bars[0]) < at(shape(f, id)), "{id} over the bar");
        }
        assert_eq!(shape(f, "s6f1")["fill"], ROOT);
        assert_eq!(shape(f, "s4f3")["fill"], ROOT);
        assert_eq!(shape(f, "s5f3")["fill"], NOTE);
        // The E shape of A from the fifth fret: no nut, and "5fr" beside its first fret.
        let e_shape = &items[3]["content"]["shapes"];
        let numbers: Vec<&Value> = e_shape
            .as_array()
            .unwrap()
            .iter()
            .filter(|shape| {
                shape["text"]
                    .as_str()
                    .is_some_and(|text| text.ends_with("fr"))
            })
            .collect();
        assert_eq!(numbers.len(), 1);
        assert_eq!(numbers[0]["text"], "5fr");
        assert_eq!(numbers[0]["at"], json!([24.0, 56.0]));
        assert_eq!(numbers[0]["align"], "right");
        assert!(
            !e_shape
                .as_array()
                .unwrap()
                .iter()
                .any(|shape| shape["stroke_width"] == 4)
        );
        // The A shape at the twelfth fret names it with dashes.
        assert_eq!(items[4]["caption"], "A major: A C# E");
    }

    #[test]
    fn frets_given_get_their_fingers_and_a_name_that_is_no_chord_is_only_a_label() {
        let written = written(&[
            "song",
            "Am=x02210",
            "Hendrix=x76780",
            "Low=x-12-14-14-13-12",
        ]);
        let chords = written.adds["chords"].as_array().unwrap();

        assert_eq!(
            chords[0],
            json!({
                "item": "chord-1", "chord": "Am", "frets": "x02210", "fingers": "--231-",
                "notes": ["A", "C", "E"], "strings": [null, "A", "E", "A", "C", "E"], "shape": "given",
                "first_fret": 1
            })
        );
        assert_eq!(
            (&chords[1]["notes"], &chords[1]["fingers"]),
            (&json!(["E", "G", "G#", "D"]), &json!("-2134-"))
        );
        assert_eq!(written.document["items"][1]["caption"], "Hendrix: E G G# D");
        // The name that reads as a chord marks its root; the label marks none.
        let items = written.document["items"].as_array().unwrap();
        assert_eq!(
            shape(&items[0]["content"]["shapes"], "s5f0")["stroke"],
            ROOT
        );
        assert_eq!(shape(&items[1]["content"]["shapes"], "s5f7")["fill"], NOTE);
        assert_eq!(chords[2]["first_fret"], 12);
        assert_eq!(written.document["title"], "Am Hendrix Low");

        // Frets under the name of a chord they do not sound: the notes are the frets', and the name only the label.
        let other = self::written(&["song", "Am=x02220"]);
        let item = &other.document["items"][0];
        assert_eq!(item["caption"], "Am: A C# E");
        assert_eq!(
            (
                &other.adds["chords"][0]["chord"],
                &other.adds["chords"][0]["notes"]
            ),
            (&json!("Am"), &json!(["A", "C#", "E"]))
        );
        let shapes = &item["content"]["shapes"];
        assert_eq!(shape(shapes, "s2f2")["tip"], "B string, second fret: C#");
        assert_eq!(shape(shapes, "s5f0")["tip"], "A string, open: A");
        assert_eq!(shape(shapes, "s5f0")["stroke"], NOTE);
        // The kit's own shapes, typed as frets under their names, are their chords, with the shapes' fingers.
        let typed = self::written(&["song", "C=x-3-5-5-5-3", "Asus4=577755", "G7=320001"]);
        let typed: Vec<(&Value, &Value)> = typed.adds["chords"]
            .as_array()
            .unwrap()
            .iter()
            .map(|chord| (&chord["fingers"], &chord["notes"]))
            .collect();
        assert_eq!(
            typed,
            [
                (&json!("-12341"), &json!(["C", "E", "G"])),
                (&json!("123411"), &json!(["A", "D", "E"])),
                (&json!("32---1"), &json!(["G", "B", "D", "F"]))
            ]
        );
    }

    #[test]
    fn a_word_that_is_no_chord_or_no_fingering_or_frets_that_no_box_shows_are_refused_at_that_word()
    {
        for (word, says, hints) in [
            (
                "H7",
                "`H7` is no chord: it does not begin with a root",
                "such as A, Am",
            ),
            (
                "Amaj9",
                "`maj9` is no quality it reads after A",
                "for A the kit knows A, Am, Adim, Aaug, Asus2, Asus4, A5, A6, Am6, A7, Amaj7, Am7, Am7b5, Adim7, \
                 A7sus4, Aadd9 and A9, and many over a bass, such as A/C#",
            ),
            (
                "Bbm/H",
                "`H` after the / is no note",
                "for Bb the kit knows Bb, Bbm",
            ),
            (
                "Cmaj7/B",
                "`Cmaj7/B` is a chord the kit knows no fingering for: no fingering of Cmaj7 it knows takes B under it",
                "Am=x02210",
            ),
            (
                "Am=x0221",
                "it gives 5 strings, and a guitar has 6",
                "x-14-16-16-15-14",
            ),
            ("Am=x0221y", "`y` is neither a fret nor x", "Am=x02210"),
            (
                "Q=0-1-2-3-4-25",
                "its fret `25` is past the 24th",
                "Am=x02210",
            ),
            ("=x02210", "gives frets with no name", "Am=x02210"),
            ("X=xxxxxx", "sounds no string", "Am=x02210"),
            (
                "Wide=1x8xxx",
                "reaches over 8 frets, and a box shows at most 5",
                "Am=x02210",
            ),
        ] {
            let failure = write(&words(&["song", "C", word])).unwrap_err();
            assert_eq!(failure.code, Code::BadArguments, "{word}");
            assert!(
                failure.message.contains(says),
                "{word}: {}",
                failure.message
            );
            assert!(failure.hint.contains(hints), "{word}: {}", failure.hint);
        }
        // The slash chord a hint gives as its example is one the kit draws, for every root.
        for root in [
            "C", "C#", "Db", "D", "D#", "Eb", "E", "F", "F#", "Gb", "G", "G#", "Ab", "A", "A#",
            "Bb", "B", "Cb", "Fb", "E#", "B#", "Bbb", "F##",
        ] {
            let hint = write(&words(&["song", &format!("{root}maj9")]))
                .unwrap_err()
                .hint;
            let (_, example) = hint
                .split_once(", such as ")
                .unwrap_or_else(|| panic!("{root}: {hint}"));
            let (example, _) = example.split_once(';').unwrap();
            assert!(example.starts_with(&format!("{root}/")), "{root}: {hint}");
            assert_eq!(written(&["song", example]).document["title"], example);
        }
    }

    #[test]
    fn a_board_holds_twenty_four_chords_and_forty_eight_boxes() {
        let chords = ["C", "G", "D", "A", "E", "F"];
        let mut line = vec!["song"];
        line.extend(chords.iter().cycle().take(MOST_CHORDS));
        let full = written(&line);
        assert_eq!(full.document["items"].as_array().unwrap().len(), 24);
        assert_eq!(
            full.document["layout"]["column"].as_array().unwrap().len(),
            4
        );

        line.push("C");
        let more = write(&words(&line)).unwrap_err();
        assert_eq!(more.code, Code::BadArguments);
        assert!(
            more.message.contains("at most 24 chords, and was given 25"),
            "{}",
            more.message
        );

        // Each of these has three fingerings but F, which has two: 68 boxes.
        line.pop();
        line.push("--all");
        let all = write(&words(&line)).unwrap_err();
        assert!(
            all.message
                .contains("gives 68 boxes for these 24 chords, and a board holds at most 48"),
            "{}",
            all.message
        );
        let some = written(&["song", "C", "G", "D", "A", "E", "F", "--all"]);
        assert!(some.document["items"].as_array().unwrap().len() <= MOST_BOXES);
    }

    #[test]
    fn left_handed_boxes_mirror_the_right_handed_ones() {
        let right = written(&["song", "F", "A7", "Cm"]);
        let left = written(&["song", "F", "A7", "Cm", "--left-handed"]);

        for (right, left) in right.document["items"]
            .as_array()
            .unwrap()
            .iter()
            .zip(left.document["items"].as_array().unwrap())
        {
            let (right, left) = (&right["content"], &left["content"]);
            let width = right["view"][2].as_f64().unwrap();
            assert_eq!(left["view"], right["view"]);
            let dots = right["shapes"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|shape| shape["circle"].is_array());
            for dot in dots {
                let id = dot["id"].as_str().unwrap();
                let mirrored = &shape(&left["shapes"], id)["circle"];
                assert_eq!(
                    mirrored[0].as_f64().unwrap(),
                    width - dot["circle"][0].as_f64().unwrap(),
                    "{id}"
                );
                assert_eq!(
                    (&mirrored[1], &mirrored[2]),
                    (&dot["circle"][1], &dot["circle"][2]),
                    "{id}"
                );
            }
        }
        // The low E string on the right: the root of Cm's A shape is the A string's, one string from it.
        let cm = &left.document["items"][2]["content"]["shapes"];
        assert_eq!(shape(cm, "s5f3")["circle"], json!([78.0, 56.0, 6.5]));
    }

    #[test]
    fn the_title_and_show_are_the_words_and_the_example_reads() {
        let titled = written(&["song", "Dm", "--title", "Practice", "--show"]);
        assert_eq!(titled.document["title"], "Practice");
        assert!(titled.show);

        // The example, after `canvas guitar chord`.
        let example: Vec<&str> = super::super::CHORD_EXAMPLE.split(' ').skip(3).collect();
        let example = written(&example);
        assert_eq!(example.document["items"].as_array().unwrap().len(), 3);
        assert!(example.show);
    }
}
