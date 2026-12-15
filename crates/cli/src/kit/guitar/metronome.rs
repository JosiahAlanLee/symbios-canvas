//! `canvas guitar metronome`: a metronome, a click on each beat at a tempo the person sets, with a light for the beat
//! of the bar (canvas #55).
//!
//! The canvas keeps the time and plays the clicks; the board is made of a clock, two sounds and shapes, with no helper
//! and no change to the canvas: the clock [`CLOCK`], whose tempo follows the value [`BPM`] and which loops over a bar,
//! with a cue on each beat that plays the bar's first click, [`ACCENT`], higher, or the others', [`TICK`]; the canvas
//! places each cue's click on the sound device ahead, at its beat's instant, so that the clicks keep the tempo whatever
//! the frames do. A drawing, [`LIGHT`], shows a dot for each beat of the bar, and a step track moves the light onto the
//! dot of the beat the clock is in. Start and Stop show one at a time, by whether the clock plays.
//!
//! Start plays the clock from the bar's start and the first click itself, so that the person's press of it allows
//! sound on the board, as no cue's play does. The canvas counts a cue's click placed at the very instant the same
//! sound started as that sound, so that the press's click is the first beat's, and nothing sounds twice as it starts.

use serde_json::{Map, Value, json};
use symbios_canvas_protocol::{Failure, Id};

use super::METRONOME_TAKES;
use super::picture::{LINES, NOTE, ROOT, SCALE, at};
use crate::kit::Written;
use crate::words::{Words, id, refused};

/// The clock that keeps the beat.
pub const CLOCK: &str = "beat";

/// The value of the board's state that holds the tempo, in beats a minute, which the clock's tempo follows.
pub const BPM: &str = "bpm";

/// The sound item of the bar's first beat: a click higher than the others'.
pub const ACCENT: &str = "accent";

/// The sound item of every other beat, and of every beat with `--no-accent`.
pub const TICK: &str = "tick";

/// The drawing of the beat light, a dot for each beat of the bar.
pub const LIGHT: &str = "light";

/// The board a metronome is on when `--board` names none.
const BOARD: &str = "metronome";

/// The board's title.
const TITLE: &str = "Metronome";

/// The tempo, in beats a minute, when `--tempo` gives none.
const TEMPO: u32 = 90;

/// The slowest tempo: the left end of the slider.
pub const LEAST_TEMPO: u32 = 30;

/// The fastest tempo: the right end of the slider.
pub const MOST_TEMPO: u32 = 300;

/// The beats of a bar when `--beats` gives none.
const BEATS: u32 = 4;

/// The most beats a bar takes, as `guitar progression`'s time does.
const MOST_BEATS: u32 = 16;

/// The pitch of the tick, in hertz: the canvas's click.
pub(super) const TICK_HZ: f64 = 2_000.0;

/// The pitch of the accent, in hertz: half as high again as the tick, a fifth above it, heard apart at once.
pub(super) const ACCENT_HZ: f64 = 3_000.0;

/// A dot's radius, in the drawing's units.
const DOT: f64 = 13.0;

/// From one dot's centre to the next's.
pub(super) const SPACING: f64 = 40.0;

/// Around the dots.
const MARGIN: f64 = 8.0;

/// The light's ring, round the dot it lights.
const RING: f64 = 4.0;

/// What `canvas guitar metronome` writes from its words: the board of the metronome, its tab brought to the front with
/// `--show`, its tempo the one given, or [`TEMPO`]; and what the answer adds: the clock, the tempo, the beats, whether
/// the bar's first is accented, and that the sound starts with the person's press of Start.
pub fn write(words: &Words) -> Result<Written, Failure> {
    let tempo = number(words, "tempo", TEMPO, LEAST_TEMPO..=MOST_TEMPO)?;
    let beats = number(words, "beats", BEATS, 1..=MOST_BEATS)?;
    let accent = !words.flag("no-accent");
    let title = words.value("title").unwrap_or(TITLE);
    let (document, adds) = board(tempo, beats, accent, title);
    Ok(Written {
        document,
        show: words.flag("show"),
        // The tempo is the one the command gives, not one the person set on a board of this id before.
        reset_state: true,
        wait: None,
        adds,
    })
}

/// The board a metronome is on: `--board`, or [`BOARD`].
pub fn board_of(words: &Words) -> Result<Id, Failure> {
    id("board", words.value("board").unwrap_or(BOARD))
}

/// The whole number the option `name` gives, within `range`, or `default` when it is not given.
fn number(
    words: &Words,
    name: &str,
    default: u32,
    range: std::ops::RangeInclusive<u32>,
) -> Result<u32, Failure> {
    let Some(word) = words.value(name) else {
        return Ok(default);
    };
    word.parse()
        .ok()
        .filter(|number| range.contains(number))
        .ok_or_else(|| {
            refused(
                &METRONOME_TAKES,
                format!(
                    "`--{name} {word}` is not a whole number from {} to {}",
                    range.start(),
                    range.end()
                ),
            )
        })
}

/// The document of a metronome at `tempo` with `beats` a bar, its first beat accented when `accent`, titled `title`,
/// and what the answer adds.
fn board(tempo: u32, beats: u32, accent: bool, title: &str) -> (Value, Map<String, Value>) {
    let first = if accent { ACCENT } else { TICK };
    let mut items = vec![json!({"id": LIGHT, "content": light(beats, accent)})];
    items.push(json!({
        "id": "start",
        "content": {"kind": "button", "label": "Start"},
        "do": [
            {"clock": CLOCK, "seek": 0, "transport": "play"},
            {"sound": first, "transport": "play"}
        ],
        "live": {"shown": {"not": {"playing": CLOCK}}}
    }));
    items.push(json!({
        "id": "stop",
        "content": {"kind": "button", "label": "Stop"},
        "do": [{"clock": CLOCK, "seek": 0, "transport": "pause"}],
        "live": {"shown": {"playing": CLOCK}}
    }));
    items.push(json!({"id": "tempo", "content": {
        "kind": "slider", "label": "Tempo, beats a minute", "value": BPM, "min": LEAST_TEMPO, "max": MOST_TEMPO,
        "step": 1
    }}));
    items.push(click(TICK, TICK_HZ, "Tick"));
    if accent {
        items.push(click(ACCENT, ACCENT_HZ, "Accent"));
    }

    // A cue on each beat: the bar's first plays the accent, the others the tick; with no accent, one cue plays the
    // tick on every beat. A bar of one beat has no other beats.
    let cues = if accent {
        let mut cues = vec![json!({"at": 0, "do": [{"sound": ACCENT, "transport": "play"}]})];
        if beats > 1 {
            cues.push(json!({"every": 1, "from": 1, "do": [{"sound": TICK, "transport": "play"}]}));
        }
        cues
    } else {
        vec![json!({"every": 1, "do": [{"sound": TICK, "transport": "play"}]})]
    };
    let mut tracks = vec![json!({
        "clock": CLOCK, "item": LIGHT, "shape": "lit", "property": "move", "ease": "step",
        "keys": (0..beats).map(|beat| json!([beat, [at(SPACING * f64::from(beat)), 0]])).collect::<Vec<_>>()
    })];
    if accent && beats > 1 {
        tracks.push(json!({
            "clock": CLOCK, "item": LIGHT, "shape": "lit-dot", "property": "fill", "ease": "step",
            "keys": [[0, ROOT], [1, NOTE]]
        }));
    }
    // Space starts and stops the clock from the bar's start, as the buttons do, but plays no click itself: a stop that
    // clicked would be odd, so the press of Space does not allow sound, and a board whose sound is not allowed yet
    // lights the beats and asks for sound, as any cue's play does there.
    let step = |by: i32| json!([{"step": BPM, "by": by, "min": LEAST_TEMPO, "max": MOST_TEMPO}]);
    let keys = json!({
        "Space": [{"clock": CLOCK, "seek": 0, "transport": "toggle"}],
        "ArrowUp": step(1),
        "ArrowDown": step(-1),
        "Shift+ArrowUp": step(10),
        "Shift+ArrowDown": step(-10)
    });
    let document = json!({
        "title": title,
        "items": items,
        "layout": {"column": [
            {"item": LIGHT},
            {"row": [{"layers": [{"item": "start"}, {"item": "stop"}]}, {"item": "tempo", "weight": 3}]}
        ]},
        "state": {BPM: tempo},
        "keys": keys,
        "clocks": {CLOCK: {"tempo": {"value": BPM}, "loop": [0, beats], "cues": cues}},
        "tracks": tracks
    });
    let adds = Map::from_iter([
        ("clock".to_owned(), json!(CLOCK)),
        ("tempo".to_owned(), json!(tempo)),
        ("beats".to_owned(), json!(beats)),
        ("accent".to_owned(), json!(accent)),
        (
            "sound".to_owned(),
            json!(
                "the clicks start when the person presses Start, which allows sound on the board; before that, \
                 Space and an agent's play only light the beats. Set the tempo with `canvas state set <board> \
                 bpm=<30 to 300>`, which the clicks follow at once"
            ),
        ),
    ]);
    (document, adds)
}

/// The sound item `name`, a click at `hz` labelled `label`, which no layout shows: a cue plays it.
pub(super) fn click(name: &str, hz: f64, label: &str) -> Value {
    json!({"id": name, "content": {
        "kind": "sound", "tone": {"shape": "click", "hz": hz}, "label": label
    }, "live": {"shown": false}})
}

/// The beat light: a dim dot for each of `beats`, the first ringed in the accent's colour when `accent`, and the light,
/// the group `lit`, over the first, which a track moves to the beat the clock is in; its dot, `lit-dot`, is in the
/// accent's colour on the bar's first beat when `accent`, which another track changes.
pub(super) fn light(beats: u32, accent: bool) -> Value {
    let y = MARGIN + DOT;
    let x = |beat: u32| at(MARGIN + DOT + SPACING * f64::from(beat));
    let mut shapes: Vec<Value> = (0..beats)
        .map(|beat| json!({"circle": [x(beat), y, DOT], "fill": LINES, "opacity": 0.35, "stroke": LINES}))
        .collect();
    // The ring is a shape of its own, so that the dots' dimming leaves it bright.
    if accent {
        shapes.push(json!({"circle": [x(0), y, DOT], "stroke": ROOT, "stroke_width": 2}));
    }
    let lit = if accent { ROOT } else { NOTE };
    shapes.push(json!({"id": "lit", "group": [
        {"id": "lit-dot", "circle": [x(0), y, DOT + RING], "fill": lit}
    ]}));
    let width = 2.0 * (MARGIN + DOT) + SPACING * f64::from(beats - 1);
    let height = 2.0 * (MARGIN + DOT);
    json!({
        "kind": "draw",
        "view": [0, 0, at(width), height],
        "size": [at(width * SCALE), at(height * SCALE)],
        "shapes": shapes
    })
}

#[cfg(test)]
mod tests {
    use symbios_canvas_protocol::Code;

    use super::*;
    use crate::Env;
    use crate::document;

    /// What `canvas guitar metronome` writes from `line`, its document read as `board apply` reads a file's.
    fn written(line: &[&str]) -> Written {
        let line: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
        let words = Words::read(&METRONOME_TAKES, &line).unwrap();
        let written = write(&words).unwrap_or_else(|failure| panic!("{line:?}: {failure:?}"));
        let read = document::read_text(&written.document.to_string(), &Env::default());
        assert!(read.is_ok(), "{line:?}: {read:?}");
        written
    }

    /// The item `id` of `document`.
    fn item<'a>(document: &'a Value, id: &str) -> &'a Value {
        document["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == id)
            .unwrap_or_else(|| panic!("no item `{id}`"))
    }

    #[test]
    fn a_metronome_is_a_light_start_and_stop_a_tempo_and_two_clicks_its_clock_a_bar_with_a_cue_each_beat()
     {
        let written = written(&[]);
        let document = &written.document;
        assert!(written.reset_state, "the tempo is the command's");
        assert_eq!(document["state"], json!({"bpm": 90}));
        assert_eq!(
            document["clocks"],
            json!({"beat": {"tempo": {"value": "bpm"}, "loop": [0, 4], "cues": [
                {"at": 0, "do": [{"sound": "accent", "transport": "play"}]},
                {"every": 1, "from": 1, "do": [{"sound": "tick", "transport": "play"}]}
            ]}})
        );
        // Two clicks, the accent higher, neither shown: the cues and Start play them.
        for (id, hz) in [("tick", 2000.0), ("accent", 3000.0)] {
            let sound = item(document, id);
            assert_eq!(
                sound["content"]["tone"],
                json!({"shape": "click", "hz": hz})
            );
            assert_eq!(sound["live"], json!({"shown": false}));
        }
        // Start plays the clock from the bar's start and the bar's first click, so that the person's press allows
        // sound; Stop pauses it at the bar's start; one shows at a time.
        let start = item(document, "start");
        assert_eq!(
            start["do"],
            json!([
                {"clock": "beat", "seek": 0, "transport": "play"},
                {"sound": "accent", "transport": "play"}
            ])
        );
        assert_eq!(
            start["live"],
            json!({"shown": {"not": {"playing": "beat"}}})
        );
        assert_eq!(
            document["layout"]["column"][1]["row"][0],
            json!({"layers": [{"item": "start"}, {"item": "stop"}]}),
            "in one place"
        );
        let stop = item(document, "stop");
        assert_eq!(
            stop["do"],
            json!([{"clock": "beat", "seek": 0, "transport": "pause"}])
        );
        assert_eq!(stop["live"], json!({"shown": {"playing": "beat"}}));
        let tempo = &item(document, "tempo")["content"];
        assert_eq!(
            (&tempo["value"], &tempo["min"], &tempo["max"]),
            (&json!("bpm"), &json!(30), &json!(300))
        );
        // The light moves onto each beat's dot, and is the accent's colour on the first.
        let tracks = document["tracks"].as_array().unwrap();
        assert_eq!(
            tracks[0]["keys"],
            json!([
                [0, [0.0, 0]],
                [1, [40.0, 0]],
                [2, [80.0, 0]],
                [3, [120.0, 0]]
            ])
        );
        assert_eq!(tracks[0]["ease"], "step");
        assert_eq!(tracks[1]["keys"], json!([[0, ROOT], [1, NOTE]]));
        let shapes = item(document, "light")["content"]["shapes"]
            .as_array()
            .unwrap();
        assert_eq!(shapes.len(), 6, "four dots, the first's ring and the light");
        assert!(shapes[..4].iter().all(|dot| dot["stroke"] == LINES));
        assert_eq!(shapes[4]["stroke"], ROOT);
        assert_eq!(shapes[4]["circle"], shapes[0]["circle"]);
        // The answer names the clock, the tempo and the beats, and says that sound starts with the person's Start.
        assert_eq!(written.adds["tempo"], 90);
        assert_eq!(written.adds["beats"], 4);
        assert_eq!(written.adds["clock"], "beat");
        assert!(
            written.adds["sound"]
                .as_str()
                .unwrap()
                .starts_with("the clicks start when the person presses Start")
        );
    }

    #[test]
    fn the_keys_start_and_stop_with_space_and_step_the_tempo_by_one_and_with_shift_by_ten() {
        let keys = &written(&[]).document["keys"];
        assert_eq!(
            keys["Space"],
            json!([{"clock": "beat", "seek": 0, "transport": "toggle"}]),
            "no click of its own: a stop would click"
        );
        for (key, by) in [
            ("ArrowUp", 1),
            ("ArrowDown", -1),
            ("Shift+ArrowUp", 10),
            ("Shift+ArrowDown", -10),
        ] {
            assert_eq!(
                keys[key],
                json!([{"step": "bpm", "by": by, "min": 30, "max": 300}]),
                "{key}"
            );
        }
    }

    #[test]
    fn the_tempo_the_beats_and_no_accent_shape_the_bar_and_its_clicks() {
        let waltz = written(&[
            "--tempo",
            "208",
            "--beats",
            "3",
            "--no-accent",
            "--title",
            "Waltz",
        ]);
        let document = &waltz.document;
        assert_eq!(document["title"], "Waltz");
        assert_eq!(document["state"], json!({"bpm": 208}));
        assert_eq!(
            document["clocks"]["beat"],
            json!({"tempo": {"value": "bpm"}, "loop": [0, 3], "cues": [
                {"every": 1, "do": [{"sound": "tick", "transport": "play"}]}
            ]})
        );
        assert!(
            document["items"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["id"] != "accent"),
            "no accent"
        );
        assert_eq!(
            item(document, "start")["do"][1],
            json!({"sound": "tick", "transport": "play"})
        );
        assert_eq!(
            document["tracks"].as_array().unwrap().len(),
            1,
            "the light alone"
        );
        let shapes = item(document, "light")["content"]["shapes"]
            .as_array()
            .unwrap();
        assert!(shapes[..3].iter().all(|dot| dot["stroke"] == LINES));
        assert_eq!(shapes[3]["group"][0]["fill"], NOTE);
        assert_eq!(waltz.adds["accent"], false);

        // A bar of one beat accents each, with no other cue; sixteen beats is the most.
        let one = written(&["--beats", "1"]).document;
        assert_eq!(one["clocks"]["beat"]["cues"].as_array().unwrap().len(), 1);
        assert_eq!(one["tracks"].as_array().unwrap().len(), 1);
        written(&["--beats", "16", "--tempo", "30"]);
        written(&["--tempo", "300"]);
    }

    #[test]
    fn a_tempo_or_beats_out_of_range_are_refused_and_board_names_the_board() {
        for line in [
            ["--tempo", "29"],
            ["--tempo", "301"],
            ["--tempo", "90.5"],
            ["--beats", "0"],
            ["--beats", "17"],
        ] {
            let line: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
            let words = Words::read(&METRONOME_TAKES, &line).unwrap();
            let failure = write(&words).unwrap_err();
            assert_eq!(failure.code, Code::BadArguments, "{line:?}");
            assert!(
                failure.message.contains(&line[1]),
                "{line:?}: {}",
                failure.message
            );
        }
        let named = |line: &[&str]| {
            let line: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
            board_of(&Words::read(&METRONOME_TAKES, &line).unwrap())
        };
        assert_eq!(named(&[]).unwrap().as_str(), "metronome");
        assert_eq!(
            named(&["--board", "practice"]).unwrap().as_str(),
            "practice"
        );
        assert_eq!(named(&["--board", "no id"]).unwrap_err().code, Code::BadId);
    }
}
