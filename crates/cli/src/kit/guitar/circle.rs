//! `canvas guitar circle`: a board of the circle of fifths, with a key marked when one is given ([`circle`]). A click
//! on a band sends [`SENDS`], its `shape` the band's id, so that the agent learns which key the person picked.

use serde_json::{Map, json};
use symbios_canvas_protocol::{Code, Failure};

use super::CIRCLE_TAKES;
use super::picture::{chord_band, circle};
use super::theory::{Key, MOST_ACCIDENTALS};
use crate::kit::Written;
use crate::words::Words;

/// The id of the circle's item.
pub const ITEM: &str = "circle";

/// What a click on the circle sends: the `send` event's `what`.
pub const SENDS: &str = "key";

/// The title of the board `canvas guitar circle` applies when `--title` gives none.
pub const TITLE: &str = "Circle of fifths";

/// The caption of the circle with no key marked.
const NO_KEY: &str = "Major keys outside, their relative minors inside";

/// What `canvas guitar circle` writes from its words: the circle of fifths, the item [`ITEM`], whose clicks send
/// [`SENDS`]; with the key its words name, all of them read as one, and refused when its signature would need more
/// than [`MOST_ACCIDENTALS`] sharps or flats, as A# major's ten, its band marked, its chords' bands lighter with
/// their numerals, and its chords and signature as the caption; the board titled `--title`, or [`TITLE`]; its tab
/// brought to the front with `--show`; and `circle` added to the answer, with the key's name, signature and chords.
pub fn write(words: &Words) -> Result<Written, Failure> {
    let said = words.arguments_from(1).join(" ");
    let key = if said.trim().is_empty() {
        None
    } else {
        Some(Key::read(&said).ok_or_else(|| {
            Failure::new(
                Code::BadArguments,
                format!(
                    "`{said}` is no key: a key is a root, a letter from A to G with # or b, then major or minor"
                ),
                format!(
                    "give a key such as A, Am, A minor, F# major or Ebm, or none for the circle alone; run it as `{}`",
                    CIRCLE_TAKES.usage
                ),
            )
        })?)
    };
    if let Some(refused) = key.and_then(|key| too_many_accidentals(&said, &key)) {
        return Err(refused);
    }
    let mut item = json!({
        "id": ITEM,
        "caption": NO_KEY,
        "do": [{"send": SENDS}],
        "content": circle(key.as_ref()),
    });
    let mut answer = json!({"item": ITEM, "sends": SENDS, "key": null});
    if let Some(key) = &key {
        let chords = key.chords();
        let named: Vec<String> = chords
            .iter()
            .map(|(numeral, chord)| format!("{numeral} {}", chord.name()))
            .collect();
        item["caption"] = json!(format!(
            "{}, {}: {}",
            key.name(),
            key.signature_words(),
            named.join(", ")
        ));
        answer["key"] = json!(key.name());
        answer["signature"] = json!(key.signature_words());
        answer["chords"] = chords
            .iter()
            .map(|(numeral, chord)| {
                json!({"numeral": numeral, "chord": chord.name(), "band": chord_band(chord)})
            })
            .collect();
    }
    Ok(Written {
        document: json!({"title": words.value("title").unwrap_or(TITLE), "items": [item]}),
        show: words.flag("show"),
        reset_state: false,
        wait: None,
        adds: Map::from_iter([("circle".to_owned(), answer)]),
    })
}

/// The failure for the key `key`, which `said` names, when its signature would need more than [`MOST_ACCIDENTALS`]
/// sharps or flats, as A# major's ten, with the key it sounds as in the hint; `None` for a key of seven or fewer.
pub(super) fn too_many_accidentals(said: &str, key: &Key) -> Option<Failure> {
    let sounds_as = key.respelled()?;
    let count = key.signature();
    let kind = if count > 0 { "sharps" } else { "flats" };
    let written = format!(
        "{}{}",
        sounds_as.tonic.name(),
        if sounds_as.minor { "m" } else { "" }
    );
    Some(Failure::new(
        Code::BadArguments,
        format!(
            "`{said}` is a key whose signature would need {} {kind}, and a signature holds at most \
             {MOST_ACCIDENTALS}",
            count.unsigned_abs()
        ),
        format!(
            "{} would need {} {kind}: write {written}, the key it sounds as",
            key.name(),
            count.unsigned_abs()
        ),
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::super::picture::ROOT;
    use super::*;
    use crate::Env;
    use crate::document;

    /// `line` as `canvas guitar circle` reads its words.
    fn words(line: &[&str]) -> Words {
        let line: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
        Words::read(&CIRCLE_TAKES, &line).unwrap()
    }

    /// What `canvas guitar circle` writes from `line`, its document read as `board apply` reads a file's.
    fn written(line: &[&str]) -> Written {
        let written = write(&words(line)).unwrap();
        let read = document::read_text(&written.document.to_string(), &Env::default());
        assert!(read.is_ok(), "{line:?}: {read:?}");
        written
    }

    /// The bands of the circle `written` draws, each its id and fill, in their order.
    fn bands(written: &Written) -> Vec<(String, Value)> {
        written.document["items"][0]["content"]["shapes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|shape| shape["arc"].is_array())
            .map(|band| {
                (
                    band["id"].as_str().unwrap().to_owned(),
                    band["fill"].clone(),
                )
            })
            .collect()
    }

    #[test]
    fn the_circle_has_a_band_for_each_major_key_outside_and_its_relative_minor_inside_each_with_its_signature()
     {
        let written = written(&["keys"]);
        let shapes = &written.document["items"][0]["content"]["shapes"];
        let bands = bands(&written);
        let ids: Vec<&str> = bands.iter().map(|(id, _)| id.as_str()).collect();

        assert_eq!(written.document["title"], "Circle of fifths");
        assert_eq!(written.document["items"][0]["do"], json!([{"send": "key"}]));
        assert_eq!(
            written.document["items"][0]["caption"],
            "Major keys outside, their relative minors inside"
        );
        assert_eq!(
            Value::Object(written.adds.clone()),
            json!({"circle": {"item": "circle", "sends": "key", "key": null}})
        );
        assert_eq!(bands.len(), 24);
        assert_eq!(
            ids.iter().step_by(2).copied().collect::<Vec<_>>(),
            [
                "major-c",
                "major-g",
                "major-d",
                "major-a",
                "major-e",
                "major-b",
                "major-f-sharp",
                "major-d-flat",
                "major-a-flat",
                "major-e-flat",
                "major-b-flat",
                "major-f"
            ]
        );
        assert_eq!(
            ids.iter().skip(1).step_by(2).copied().collect::<Vec<_>>(),
            [
                "minor-a",
                "minor-e",
                "minor-b",
                "minor-f-sharp",
                "minor-c-sharp",
                "minor-g-sharp",
                "minor-d-sharp",
                "minor-b-flat",
                "minor-f",
                "minor-c",
                "minor-g",
                "minor-d"
            ]
        );
        assert!(bands.iter().all(|(_, fill)| *fill == "gray"));
        let band = |id: &str| {
            shapes
                .as_array()
                .unwrap()
                .iter()
                .find(|shape| shape["id"] == id)
                .unwrap()
                .clone()
        };
        // C at the top, A at the right; the three bands at the bottom of each ring name both their keys.
        assert_eq!(band("major-c")["arc"], json!([0, 0, 124.0, -105.0, -75.0]));
        assert_eq!(band("major-a")["arc"], json!([0, 0, 124.0, -15.0, 15.0]));
        assert_eq!(band("minor-f-sharp")["inner"], 44.0);
        assert_eq!(band("major-a")["tip"], "A major: 3 sharps (F# C# G#)");
        for (id, tip) in [
            (
                "major-b",
                "B major: 5 sharps (F# C# G# D# A#); Cb major: 7 flats (Bb Eb Ab Db Gb Cb Fb)",
            ),
            (
                "major-f-sharp",
                "F# major: 6 sharps (F# C# G# D# A# E#); Gb major: 6 flats (Bb Eb Ab Db Gb Cb)",
            ),
            (
                "major-d-flat",
                "C# major: 7 sharps (F# C# G# D# A# E# B#); Db major: 5 flats (Bb Eb Ab Db Gb)",
            ),
            (
                "minor-g-sharp",
                "G# minor: 5 sharps (F# C# G# D# A#); Ab minor: 7 flats (Bb Eb Ab Db Gb Cb Fb)",
            ),
            (
                "minor-d-sharp",
                "D# minor: 6 sharps (F# C# G# D# A# E#); Eb minor: 6 flats (Bb Eb Ab Db Gb Cb)",
            ),
            (
                "minor-b-flat",
                "A# minor: 7 sharps (F# C# G# D# A# E# B#); Bb minor: 5 flats (Bb Eb Ab Db Gb)",
            ),
        ] {
            assert_eq!(band(id)["tip"], tip, "{id}");
        }
        assert_eq!(band("minor-a")["tip"], "A minor: no sharps or flats");
        let texts: Vec<&str> = shapes
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|shape| shape["text"].as_str())
            .collect();
        for words in [
            "C", "B", "Cb", "F#", "Gb", "C#", "Db", "Am", "G#m", "Abm", "D#m", "Ebm", "A#m", "Bbm",
            "Dm",
        ] {
            assert!(texts.contains(&words), "{words}: {texts:?}");
        }
    }

    #[test]
    fn a_major_key_marks_its_band_and_lightens_its_chords_bands_with_their_numerals() {
        let written = written(&["keys", "A"]);
        let bands = bands(&written);
        let fill = |id: &str| bands.iter().find(|(band, _)| band == id).unwrap().1.clone();
        let texts: Vec<&str> = written.document["items"][0]["content"]["shapes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|shape| shape["text"].as_str())
            .collect();

        assert_eq!(fill("major-a"), ROOT);
        for id in [
            "major-d",
            "major-e",
            "minor-b",
            "minor-c-sharp",
            "minor-f-sharp",
        ] {
            assert_eq!(fill(id), "#ffa94d", "{id}");
        }
        assert_eq!(bands.iter().filter(|(_, fill)| *fill == "gray").count(), 18);
        for numeral in ["I", "IV", "V", "ii", "iii", "vi", "A major", "3 sharps"] {
            assert!(texts.contains(&numeral), "{numeral}: {texts:?}");
        }
        assert!(!texts.contains(&"vii°"));
        assert_eq!(
            written.document["items"][0]["caption"],
            "A major, 3 sharps (F# C# G#): I A, ii Bm, iii C#m, IV D, V E, vi F#m, vii° G#dim"
        );
        assert_eq!(
            written.adds["circle"],
            json!({
                "item": "circle", "sends": "key", "key": "A major", "signature": "3 sharps (F# C# G#)",
                "chords": [
                    {"numeral": "I", "chord": "A", "band": "major-a"},
                    {"numeral": "ii", "chord": "Bm", "band": "minor-b"},
                    {"numeral": "iii", "chord": "C#m", "band": "minor-c-sharp"},
                    {"numeral": "IV", "chord": "D", "band": "major-d"},
                    {"numeral": "V", "chord": "E", "band": "major-e"},
                    {"numeral": "vi", "chord": "F#m", "band": "minor-f-sharp"},
                    {"numeral": "vii°", "chord": "G#dim", "band": null}
                ]
            })
        );
    }

    #[test]
    fn a_minor_key_is_marked_inside_its_chords_on_both_rings_and_its_words_may_come_apart() {
        for (line, band) in [
            (&["keys", "F#", "minor"][..], "minor-f-sharp"),
            (&["keys", "F# minor"], "minor-f-sharp"),
            (&["keys", "F#m"], "minor-f-sharp"),
            (&["keys", "Ebm"], "minor-d-sharp"),
            (&["keys", "a", "MINOR"], "minor-a"),
            (&["keys", "Gb", "major"], "major-f-sharp"),
        ] {
            let written = written(line);
            let marked: Vec<String> = bands(&written)
                .into_iter()
                .filter(|(_, fill)| *fill == ROOT)
                .map(|(id, _)| id)
                .collect();
            assert_eq!(marked, [band], "{line:?}");
        }
        let minor = written(&["keys", "F#m"]);
        assert_eq!(
            minor.document["items"][0]["caption"],
            "F# minor, 3 sharps (F# C# G#): i F#m, ii° G#dim, III A, iv Bm, v C#m, VI D, VII E"
        );
        let lighter: Vec<String> = bands(&minor)
            .into_iter()
            .filter(|(_, fill)| *fill == "#ffa94d")
            .map(|(id, _)| id)
            .collect();
        assert_eq!(
            lighter,
            ["major-d", "minor-b", "major-a", "major-e", "minor-c-sharp"]
        );
        // The bands of a key's chords name them as the key spells them: in Eb minor, iv is Abm on the band of G#m,
        // and VI is Cb on B's.
        let flats = written(&["keys", "Ebm"]);
        let texts: Vec<&str> = flats.document["items"][0]["content"]["shapes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|shape| shape["text"].as_str())
            .collect();
        for words in [
            "Ebm", "i", "Abm", "iv", "Bbm", "v", "Gb", "III", "Cb", "VI", "Db", "VII", "Eb minor",
            "6 flats",
        ] {
            assert!(texts.contains(&words), "{words}: {texts:?}");
        }
        for words in ["D#m", "G#m", "F#", "B"] {
            assert!(!texts.contains(&words), "{words}: {texts:?}");
        }
    }

    #[test]
    fn a_key_that_is_none_is_refused_and_the_title_show_and_example_are_the_words() {
        for key in [
            &["keys", "H"][..],
            &["keys", "Am7"],
            &["keys", "A", "dorian"],
        ] {
            let failure = write(&words(key)).unwrap_err();
            assert_eq!(failure.code, Code::BadArguments, "{key:?}");
            assert!(failure.message.contains("is no key"), "{}", failure.message);
            assert!(
                failure.hint.contains("A, Am, A minor, F# major or Ebm"),
                "{}",
                failure.hint
            );
        }
        // A key past seven sharps or flats: refused, with the key it sounds as. Seven or fewer are drawn.
        for (key, says, hint) in [
            (
                &["keys", "A#"][..],
                "`A#` is a key whose signature would need 10 sharps",
                "A# major would need 10 sharps: write Bb",
            ),
            (
                &["keys", "G#", "major"],
                "would need 8 sharps",
                "G# major would need 8 sharps: write Ab",
            ),
            (
                &["keys", "Fbm"],
                "would need 11 flats",
                "Fb minor would need 11 flats: write Em",
            ),
            (
                &["keys", "D#"],
                "would need 9 sharps",
                "D# major would need 9 sharps: write Eb",
            ),
        ] {
            let failure = write(&words(key)).unwrap_err();
            assert_eq!(failure.code, Code::BadArguments, "{key:?}");
            assert!(failure.message.contains(says), "{}", failure.message);
            assert!(failure.message.contains("at most 7"), "{}", failure.message);
            assert!(failure.hint.starts_with(hint), "{}", failure.hint);
        }
        for (key, band) in [
            ("C#", "major-d-flat"),
            ("Cb", "major-b"),
            ("A#m", "minor-b-flat"),
            ("Abm", "minor-g-sharp"),
        ] {
            let drawn = written(&["keys", key]);
            let marked: Vec<String> = bands(&drawn)
                .into_iter()
                .filter(|(_, fill)| *fill == ROOT)
                .map(|(id, _)| id)
                .collect();
            assert_eq!(marked, [band], "{key}");
        }

        let titled = written(&["keys", "C", "--title", "Keys", "--show"]);
        assert_eq!(titled.document["title"], "Keys");
        assert!(titled.show);

        let example: Vec<&str> = super::super::CIRCLE_EXAMPLE.split(' ').skip(3).collect();
        let example = written(&example);
        assert_eq!(example.adds["circle"]["key"], "F# minor");
    }
}
