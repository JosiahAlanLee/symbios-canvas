//! `canvas guitar scale`: a board of one fretboard with a scale's notes, each where it sounds on each string from the
//! open string to the last fret shown ([`Fretboard`]).

use serde_json::{Map, json};
use symbios_canvas_protocol::{Code, Failure};

use super::SCALE_TAKES;
use super::picture::{Dot, Fretboard, tip};
use super::theory::{Note, SCALES, Scale};
use super::voicing::{MOST_FRET, pitch};
use crate::commands::whole;
use crate::kit::Written;
use crate::words::{Words, refused};

/// The id of the fretboard's item.
pub const ITEM: &str = "fretboard";

/// The last fret a fretboard shows when `--frets` gives none.
pub const LAST_FRET: u8 = 12;

/// What `canvas guitar scale` writes from its words: a fretboard, the item [`ITEM`], from the open strings to
/// `--frets` or [`LAST_FRET`], with a dot for each note of the scale the words name from the root, its name on it, or
/// its degree with `--degrees`; mirrored with `--left-handed`; the board titled `--title`, or with the root and the
/// scale; its tab brought to the front with `--show`; and `scale` added to the answer, its notes and their degrees.
pub fn write(words: &Words) -> Result<Written, Failure> {
    let last = match words.value("frets") {
        None => LAST_FRET,
        Some(word) => whole(word)
            .and_then(|last| u8::try_from(last).ok())
            .filter(|last| (1..=MOST_FRET).contains(last))
            .ok_or_else(|| {
                refused(
                    &SCALE_TAKES,
                    format!("`--frets` is the last fret the fretboard shows, from 1 to {MOST_FRET}, not `{word}`"),
                )
            })?,
    };
    let word = words.argument(1);
    let root = Note::read(word).ok_or_else(|| {
        Failure::new(
            Code::BadArguments,
            format!("`{word}` is no root: a root is a letter from A to G, with # or b, such as A, F# or Bb"),
            format!(
                "give the root, then the scale, such as A minor pentatonic; run it as `{}`",
                SCALE_TAKES.usage
            ),
        )
    })?;
    let named = words.arguments_from(2);
    let scale = Scale::read(named).ok_or_else(|| {
        let known: Vec<String> = SCALES
            .iter()
            .map(|scale| {
                let others: Vec<String> = scale.names()[1..]
                    .iter()
                    .map(|name| name.replace('-', " "))
                    .collect();
                if others.is_empty() {
                    scale.name.to_owned()
                } else {
                    format!("{} ({})", scale.name, others.join(", "))
                }
            })
            .collect();
        Failure::new(
            Code::BadArguments,
            format!("`{}` is no scale the kit knows", named.join(" ")),
            format!(
                "the kit knows {}; give a scale's words after its root, such as A minor pentatonic",
                known.join(", ")
            ),
        )
    })?;
    let notes = scale.notes(root);
    let names: Vec<String> = notes.iter().map(|note| note.name()).collect();
    let degrees: Vec<String> = scale.degrees.iter().map(|degree| degree.name()).collect();
    let by_degree = words.flag("degrees");
    let mut dots = Vec::new();
    for string in 0..6 {
        for fret in 0..=last {
            let sounded = pitch(string, fret);
            let Some(at) = notes.iter().position(|note| note.pitch() == sounded) else {
                continue;
            };
            dots.push(Dot {
                string,
                fret,
                root: at == 0,
                words: Some(if by_degree {
                    degrees[at].clone()
                } else {
                    names[at].clone()
                }),
                tip: tip(string, fret, &names[at], Some(scale.degrees[at].words())),
            });
        }
    }
    let board = Fretboard {
        last,
        dots,
        left_handed: words.flag("left-handed"),
    };
    let named = format!("{} {}", root.name(), scale.name);
    let item = json!({
        "id": ITEM,
        "caption": format!("{named}: {} ({})", names.join(" "), degrees.join(" ")),
        "content": board.content(),
    });
    let answer = json!({
        "item": ITEM,
        "root": root.name(),
        "scale": scale.name,
        "notes": names,
        "degrees": degrees,
        "last_fret": last,
    });
    Ok(Written {
        document: json!({"title": words.value("title").unwrap_or(&named), "items": [item]}),
        show: words.flag("show"),
        reset_state: false,
        wait: None,
        adds: Map::from_iter([("scale".to_owned(), answer)]),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::picture::{NOTE, ROOT};
    use super::*;
    use crate::Env;
    use crate::document;

    /// `line` as `canvas guitar scale` reads its words.
    fn words(line: &[&str]) -> Words {
        let line: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
        Words::read(&SCALE_TAKES, &line).unwrap()
    }

    /// What `canvas guitar scale` writes from `line`, its document read as `board apply` reads a file's.
    fn written(line: &[&str]) -> Written {
        let written = write(&words(line)).unwrap();
        let read = document::read_text(&written.document.to_string(), &Env::default());
        assert!(read.is_ok(), "{line:?}: {read:?}");
        written
    }

    /// The dots of the fretboard `written` shows: each one's id, fill and the words on it, in their order.
    fn dots(written: &Written) -> Vec<(String, Value, String)> {
        let shapes = written.document["items"][0]["content"]["shapes"]
            .as_array()
            .unwrap();
        shapes
            .iter()
            .enumerate()
            .filter(|(_, shape)| shape["circle"].is_array() && shape["id"].is_string())
            .map(|(at, dot)| {
                (
                    dot["id"].as_str().unwrap().to_owned(),
                    dot["fill"].clone(),
                    shapes[at + 1]["text"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    #[test]
    fn a_minor_pentatonic_puts_its_five_notes_on_every_string_its_roots_orange_and_says_its_notes()
    {
        let written = written(&["neck", "A", "minor", "pentatonic"]);
        let dots = dots(&written);
        let roots: Vec<&str> = dots
            .iter()
            .filter(|(_, fill, _)| *fill == ROOT)
            .map(|(id, ..)| id.as_str())
            .collect();

        assert_eq!(written.document["title"], "A minor pentatonic");
        assert_eq!(
            written.document["items"][0]["caption"],
            "A minor pentatonic: A C D E G (1 b3 4 5 b7)"
        );
        assert_eq!(
            Value::Object(written.adds.clone()),
            json!({"scale": {
                "item": "fretboard", "root": "A", "scale": "minor pentatonic", "notes": ["A", "C", "D", "E", "G"],
                "degrees": ["1", "b3", "4", "5", "b7"], "last_fret": 12
            }})
        );
        // Five notes on each string in twelve frets, and the open string's again at the twelfth when it is one.
        assert_eq!(dots.len(), 35);
        assert_eq!(
            roots,
            ["s6f5", "s5f0", "s5f12", "s4f7", "s3f2", "s2f10", "s1f5"]
        );
        assert!(
            dots.iter()
                .all(|(_, fill, words)| (*fill == ROOT) == (words == "A")
                    && (*fill == ROOT || *fill == NOTE))
        );
        let shapes = &written.document["items"][0]["content"]["shapes"];
        let open_a = shapes
            .as_array()
            .unwrap()
            .iter()
            .find(|shape| shape["id"] == "s5f0")
            .unwrap();
        // The open A left of the nut, on the A string, the fifth from the top.
        assert_eq!(open_a["circle"], json!([40.0, 94.0, 8.5]));
        assert_eq!(open_a["tip"], "A string, open: A, the root");
        let g = shapes
            .as_array()
            .unwrap()
            .iter()
            .find(|shape| shape["id"] == "s3f2")
            .unwrap();
        assert_eq!(g["circle"], json!([109.0, 54.0, 8.5]));
        assert_eq!(g["tip"], "G string, second fret: A, the root");
        // The inlays under the low E string, clear of its dots, the twelfth fret's two side by side.
        let inlays = shapes
            .as_array()
            .unwrap()
            .iter()
            .find_map(|shape| {
                shape["group"]
                    .as_array()
                    .filter(|group| group[0]["circle"].is_array())
            })
            .unwrap();
        let inlays: Vec<&Value> = inlays.iter().map(|inlay| &inlay["circle"]).collect();
        assert_eq!(
            inlays,
            [
                &json!([143.0, 127.0, 2.5]),
                &json!([211.0, 127.0, 2.5]),
                &json!([279.0, 127.0, 2.5]),
                &json!([347.0, 127.0, 2.5]),
                &json!([444.0, 127.0, 2.5]),
                &json!([454.0, 127.0, 2.5])
            ]
        );
        assert_eq!(
            written.document["items"][0]["content"]["view"],
            json!([0.0, 0.0, 478.0, 148.0])
        );
    }

    #[test]
    fn degrees_name_the_dots_by_their_degree_and_frets_reach_up_to_the_twenty_fourth() {
        let by_degree = written(&["neck", "C", "--degrees", "--frets", "24"]);
        let dots = dots(&by_degree);

        assert_eq!(by_degree.document["title"], "C major");
        assert!(
            dots.iter()
                .any(|(id, _, words)| id == "s5f3" && words == "1")
        );
        assert!(
            dots.iter()
                .any(|(id, _, words)| id == "s1f24" && words == "3")
        );
        assert!(
            dots.iter()
                .all(|(_, _, words)| ["1", "2", "3", "4", "5", "6", "7"].contains(&words.as_str()))
        );
        assert_eq!(by_degree.adds["scale"]["last_fret"], 24);
        // Seven notes on each string in 24 frets twice over, and the open string's at the twenty-fourth: E A D G B E
        // are all in C major.
        assert_eq!(dots.len(), 6 * 15);
        let one = written(&["neck", "E", "--frets", "1"]);
        assert_eq!(one.adds["scale"]["last_fret"], 1);
    }

    #[test]
    fn a_scale_is_spelled_from_its_root_by_its_degrees() {
        let lydian = written(&["neck", "F", "Lydian"]);
        let locrian = written(&["neck", "Gb", "locrian"]);
        let blues = written(&["neck", "C#", "major-blues"]);

        assert_eq!(
            lydian.adds["scale"]["notes"],
            json!(["F", "G", "A", "B", "C", "D", "E"])
        );
        assert_eq!(
            locrian.adds["scale"]["notes"],
            json!(["Gb", "Abb", "Bbb", "Cb", "Dbb", "Ebb", "Fb"])
        );
        assert_eq!(
            blues.adds["scale"]["notes"],
            json!(["C#", "D#", "E", "E#", "G#", "A#"])
        );
        assert_eq!(blues.adds["scale"]["scale"], "major blues");
        assert!(
            dots(&locrian)
                .iter()
                .any(|(id, _, words)| id == "s2f0" && words == "Cb")
        );
    }

    #[test]
    fn a_root_or_a_scale_the_kit_does_not_know_and_frets_out_of_range_are_refused() {
        for (line, says, hints) in [
            (
                &["neck", "H", "minor"][..],
                "`H` is no root",
                "such as A minor pentatonic",
            ),
            (
                &["neck", "Am", "pentatonic"],
                "`Am` is no root",
                "such as A minor pentatonic",
            ),
            (
                &["neck", "A", "minor", "pentatonc"],
                "`minor pentatonc` is no scale the kit knows",
                "major (ionian), minor (natural minor, aeolian), harmonic minor",
            ),
            (
                &["neck", "A", "--frets", "0"],
                "from 1 to 24, not `0`",
                "canvas guitar scale",
            ),
            (
                &["neck", "A", "--frets", "25"],
                "not `25`",
                "canvas guitar scale",
            ),
            (
                &["neck", "A", "--frets", "+5"],
                "not `+5`",
                "canvas guitar scale",
            ),
        ] {
            let failure = write(&words(line)).unwrap_err();
            assert_eq!(failure.code, Code::BadArguments, "{line:?}");
            assert!(
                failure.message.contains(says),
                "{line:?}: {}",
                failure.message
            );
            assert!(failure.hint.contains(hints), "{line:?}: {}", failure.hint);
        }
    }

    #[test]
    fn a_left_handed_fretboard_mirrors_the_right_handed_one_and_the_example_reads() {
        let right = written(&["neck", "E", "minor", "--frets", "5"]);
        let left = written(&["neck", "E", "minor", "--frets", "5", "--left-handed"]);
        let (right, left) = (
            &right.document["items"][0]["content"],
            &left.document["items"][0]["content"],
        );
        let width = right["view"][2].as_f64().unwrap();

        assert_eq!(left["view"], right["view"]);
        for (right, left) in right["shapes"]
            .as_array()
            .unwrap()
            .iter()
            .zip(left["shapes"].as_array().unwrap())
            .filter(|(right, _)| right["circle"].is_array())
        {
            assert_eq!(left["id"], right["id"]);
            assert_eq!(
                left["circle"][0].as_f64().unwrap(),
                width - right["circle"][0].as_f64().unwrap(),
                "{right}"
            );
        }

        let example: Vec<&str> = super::super::SCALE_EXAMPLE.split(' ').skip(3).collect();
        let example = written(&example);
        assert_eq!(example.adds["scale"]["last_fret"], 15);
        assert_eq!(example.document["title"], "A minor pentatonic");
    }
}
