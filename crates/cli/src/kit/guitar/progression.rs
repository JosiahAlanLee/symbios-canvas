//! `canvas guitar progression`: a board that plays a song's chords at a tempo the person sets ([`super::song`] reads
//! the song).
//!
//! The canvas keeps the time and draws shapes; the board is made of them, with no helper and no change to the canvas:
//! a clock, [`CLOCK`], whose tempo follows the value `bpm` and which loops over the whole song; a transport, a button
//! and a slider for it; a strip of chord boxes, [`STRIP`], which a track eases one box on as each chord ends, so that
//! the next lands in the frame on the beat; and the song's lines of bars as on a chord chart, [`CHART`], whose bar
//! being played a step track lights and which a playhead crosses at the tempo. A song of two parts or more can loop a
//! part: the value `part` holds the beat the part starts at, or -1 for the whole song, a cue at each part's end seeks
//! back by its length while it is the part picked, a strip of the part's own chords shows while it is, a `when` on
//! `part` seeks to the part's start as the person picks it, and the arrows wrap round it. A `part` that starts none of
//! the song's parts, as one an older song left, or an agent set, picks none: it loops nothing and moves nothing.
//!
//! The strips draw a compact box ([`ChordBox`] without the notes under the strings). A song at every limit, 20 lines
//! of 8 bars and 100 changes of chord, keeps within the shapes and the points the drawings of one document share, and
//! its chart is drawn at its full size (`a_song_at_every_limit_reads_within_the_shapes_one_document_carries`).

use serde_json::{Map, Value, json};
use symbios_canvas_protocol::{Code, Failure};

use super::PROGRESSION_TAKES;
use super::chord::strings;
use super::picture::{BOX_WIDTH, ChordBox, LINES, NOTE, ROOT, SCALE, at};
use super::song::{LEAST_TEMPO, MOST_SONG_BYTES, MOST_TEMPO, Said, Song, Sound, Source, Span};
use crate::Env;
use crate::content;
use crate::kit::Written;
use crate::words::{Words, refused};

/// The board's clock, which plays the song.
pub const CLOCK: &str = "song";

/// The item of the strip of every chord of the song.
pub const STRIP: &str = "chords";

/// The item of the song's lines of bars.
pub const CHART: &str = "bars";

/// The value of the board's state that the clock's tempo follows, in beats a minute.
pub const BPM: &str = "bpm";

/// The value of the board's state that names the part looped, by the beat it starts at; -1 for none.
pub const PART: &str = "part";

/// The board's title when neither `--title` nor the song file gives one.
const TITLE: &str = "Progression";

/// The boxes a strip shows: the chord being played, in the frame, and the next three.
const SHOWN: usize = 4;

/// The most beats a box takes to ease on to the next, before the change: half a beat, or half its chord when that
/// is shorter.
const EASE: f64 = 0.5;

/// Where a box's line of how long its chord lasts is down, in its units.
const LENGTH_AT: f64 = 164.0;

/// A strip's height in its units: a box of five frets, and its line under it.
const STRIP_HEIGHT: f64 = 174.0;

/// A bar's width on the chart, in its units.
const BAR: f64 = 144.0;

/// The room left and right of the chart's lines.
const MARGIN: f64 = 10.0;

/// The room above the chart's first line.
const TOP: f64 = 4.0;

/// A line's height on the chart: the part's name over it, the bars, their names and numerals.
const LINE: f64 = 66.0;

/// Where a line's bars start down, under the part's name.
const BARS_TOP: f64 = 18.0;

/// The bars' height.
const BARS_HEIGHT: f64 = 42.0;

/// Where a chord's name is down in its line.
const NAME_AT: f64 = 31.0;

/// Where a chord's numeral is down in its line.
const NUMERAL_AT: f64 = 49.0;

/// A beat's tick, up from the bars' bottom.
const TICK: f64 = 5.0;

/// A number past the most a seek takes, which so seeks nothing: what a cue or a `when` seeks to when it is not to
/// move the clock.
const NOWHERE: f64 = 1e9;

/// What `canvas guitar progression` writes from its words, with the song file they name read in `env`: the board of
/// the song, its tab brought to the front with `--show`, and what an agent needs to follow it added to the answer:
/// the clock, the beats, the bars, the beats a bar, the parts and the chords, each with the beats it takes.
pub fn write(words: &Words, env: &Env) -> Result<Written, Failure> {
    let given = words.arguments_from(1).join(" ");
    let text;
    let source = match (given.trim().is_empty(), words.value("file")) {
        (false, Some(_)) => {
            return Err(refused(
                &PROGRESSION_TAKES,
                "`guitar progression` takes its bars as an argument or from a song file with --file, and was given \
                 both"
                    .to_owned(),
            ));
        }
        (true, None) => {
            return Err(refused(
                &PROGRESSION_TAKES,
                "`guitar progression` needs bars, such as \"A7 | D7 | A7 | E7\", or a song file with --file"
                    .to_owned(),
            ));
        }
        (false, None) => Source::Bars(&given),
        (true, Some(path)) => {
            let (bytes, _) = content::read_up_to(Some(path), MOST_SONG_BYTES, env)?;
            if bytes.len() > MOST_SONG_BYTES {
                return Err(Failure::new(
                    Code::BadArguments,
                    format!(
                        "{path} holds more than the {MOST_SONG_BYTES} bytes a song file may hold"
                    ),
                    "split the song into files of their own, a part or a few lines each",
                ));
            }
            text = String::from_utf8(bytes).map_err(|_| {
                Failure::new(
                    Code::BadArguments,
                    format!("{path} is not UTF-8 text"),
                    "give a song file of text: a head, [Name] lines that start a part, and lines of bars between |",
                )
            })?;
            Source::File { path, text: &text }
        }
    };
    let song = Song::read(
        source,
        Said {
            key: words.value("key"),
            tempo: words.value("tempo"),
            time: words.value("time"),
            per_line: words.value("per-line"),
        },
    )?;
    let title = words
        .value("title")
        .map(str::to_owned)
        .or_else(|| song.title.clone())
        .unwrap_or_else(|| TITLE.to_owned());
    let (document, adds) = board(&song, &title, words.flag("left-handed"));
    Ok(Written {
        document,
        show: words.flag("show"),
        reset_state: false,
        wait: None,
        adds,
    })
}

/// The board of `song`, titled `title`, its boxes mirrored when `left_handed`, and what the answer adds.
fn board(song: &Song, title: &str, left_handed: bool) -> (Value, Map<String, Value>) {
    let bpb = song.time.beats;
    let beats = song.beats();
    let spans = song.spans(0..song.bars.len());
    // A part loops only on a song of two parts or more, each named by the beat it starts at.
    let parts: Vec<(&str, u32, u32, std::ops::Range<usize>)> = song
        .parts
        .iter()
        .map(|part| {
            let bars = part.first..part.first + part.count;
            (
                part.name.as_str(),
                bars.start as u32 * bpb,
                bars.end as u32 * bpb,
                bars,
            )
        })
        .collect();
    let looped = parts.len() >= 2;
    let part = || json!({"value": PART});
    let clock = || json!({"clock": CLOCK});
    // Whether `part` picks one of the song's parts, and the length of the one it picks, 0 for none: a `part` left by
    // an older song, or set by an agent to a beat that starts no part, picks none.
    let picked = json!({"or": parts
        .iter()
        .map(|(_, from, ..)| json!({"eq": [part(), from]}))
        .collect::<Vec<_>>()});
    let length = json!({"add": parts
        .iter()
        .map(|(_, from, to, _)| json!({"choose": [{"eq": [part(), from]}, to - from, 0]}))
        .collect::<Vec<_>>()});

    let mut items = Vec::new();
    let mut tracks = Vec::new();
    let mut layout = vec![json!({"row": [
        {"item": "play", "weight": 2}, {"item": "top"}, {"item": "tempo", "weight": 2}
    ]})];
    let key_words = song.key.map_or_else(String::new, |key| {
        if key.minor {
            format!(" in {} minor", key.tonic.name())
        } else {
            format!(" in {}", key.tonic.name())
        }
    });
    let bars = song.bars.len();
    items.push(json!({"id": "play", "content": {
        "kind": "transport",
        "label": format!("{bars} bar{} of {}{key_words}", if bars == 1 { "" } else { "s" }, song.time.name()),
        "clock": CLOCK
    }}));
    // From the top: one bar before the part looped, or before the song's start, and play.
    let top_seek = if looped {
        json!({"choose": [picked, {"sub": [part(), bpb]}, -f64::from(bpb)]})
    } else {
        json!(-f64::from(bpb))
    };
    let top = json!([{"clock": CLOCK, "seek": top_seek, "transport": "play"}]);
    items.push(
        json!({"id": "top", "content": {"kind": "button", "label": "From the top"}, "do": top}),
    );
    items.push(json!({"id": "tempo", "content": {
        "kind": "slider", "label": "Tempo, beats a minute", "value": BPM, "min": LEAST_TEMPO, "max": MOST_TEMPO,
        "step": 1
    }}));
    if looped {
        let mut options = vec![json!({"value": -1, "label": "Whole song"})];
        for (name, from, _, bars) in &parts {
            let bars = if bars.len() == 1 {
                format!("bar {}", bars.end)
            } else {
                format!("bars {}-{}", bars.start + 1, bars.end)
            };
            options.push(json!({"value": from, "label": format!("{name}, {bars}")}));
        }
        let style = if options.len() > 6 { "list" } else { "buttons" };
        items.push(json!({"id": "loop", "content": {
            "kind": "choice", "label": "Loop", "value": PART, "options": options, "style": style
        }}));
        layout.push(json!({"item": "loop"}));
    }

    // The strip of every chord, shown while no part's strip is.
    let mut strip_item = json!({"id": STRIP, "content": strip(&spans, bpb, left_handed)});
    if looped {
        strip_item["live"] = json!({"shown": {"not": picked}});
    }
    items.push(strip_item);
    layout.push(json!({"item": STRIP}));
    tracks.push(strip_track(STRIP, &spans, 0));
    if looped {
        for (_, from, _, bars) in &parts {
            let own = song.spans(bars.clone());
            let id = format!("{STRIP}-{from}");
            items.push(json!({
                "id": id,
                "content": strip(&own, bpb, left_handed),
                "live": {"shown": {"eq": [part(), from]}}
            }));
            layout.push(json!({"item": id}));
            tracks.push(strip_track(&id, &own, *from));
        }
    }

    let (drawn, light, playhead) = chart(song);
    items.push(json!({"id": CHART, "content": drawn}));
    layout.push(json!({"item": CHART}));
    tracks.push(json!({
        "clock": CLOCK, "item": CHART, "shape": "light", "property": "move", "keys": light, "ease": "step"
    }));
    tracks.push(json!({
        "clock": CLOCK, "item": CHART, "shape": "playhead", "property": "move", "keys": playhead, "ease": "linear"
    }));

    // The cues that loop a part: at its end, back by its length while it is the part picked; for the part that ends
    // where the song does, at the song's start, which the clock's wrap runs, on by the part's start.
    let mut cues = Vec::new();
    if looped {
        for (_, from, to, _) in &parts {
            let picked = json!({"eq": [part(), from]});
            let (beat, moved) = if *to == beats {
                (0, json!({"add": [clock(), from]}))
            } else {
                (*to, json!({"sub": [clock(), to - from]}))
            };
            cues.push(json!({"at": beat, "do": [{"clock": CLOCK, "seek": {"choose": [picked, moved, NOWHERE]}}]}));
        }
    }
    let mut song_clock = json!({"tempo": {"value": BPM}, "loop": [0, beats]});
    if !cues.is_empty() {
        song_clock["cues"] = json!(cues);
    }
    // The bar the clock is in starts where its position less the part past the bar's start is. The arrows go to the
    // bar after it, a seek past the loop's end wrapping as the clock does, and to the bar before it, no lower than 0;
    // with a part picked, they wrap round the part: its start, and the bars from it, modulo its length.
    let bar_start = json!({"sub": [clock(), {"mod": [clock(), bpb]}]});
    let before = json!({"sub": [bar_start, bpb]});
    let mut right = json!({"add": [bar_start, bpb]});
    let mut left = json!({"choose": [{"lt": [before, 0]}, 0, before]});
    let home = if looped {
        let within =
            |bar: Value| json!({"add": [part(), {"mod": [{"sub": [bar, part()]}, length]}]});
        right = json!({"choose": [picked, within(json!({"add": [bar_start, bpb]})), right]});
        left = json!({"choose": [picked, within(before.clone()), left]});
        json!({"choose": [picked, part(), 0]})
    } else {
        json!(0)
    };
    let keys = json!({
        "Space": [{"clock": CLOCK, "transport": "toggle"}],
        "Enter": top,
        "Home": [{"clock": CLOCK, "seek": home}],
        "ArrowLeft": [{"clock": CLOCK, "seek": left}],
        "ArrowRight": [{"clock": CLOCK, "seek": right}],
        "ArrowUp": [{"step": BPM, "by": 5, "min": LEAST_TEMPO, "max": MOST_TEMPO}],
        "ArrowDown": [{"step": BPM, "by": -5, "min": LEAST_TEMPO, "max": MOST_TEMPO}]
    });
    let mut document = json!({
        "title": title,
        "items": items,
        "layout": {"column": layout},
        "state": {BPM: song.tempo, PART: -1},
        "keys": keys,
        "clocks": {CLOCK: song_clock},
        "tracks": tracks
    });
    if looped {
        document["when"] = json!([{"changes": PART, "do": [
            {"clock": CLOCK, "seek": {"choose": [picked, part(), NOWHERE]}}
        ]}]);
    }

    let adds = Map::from_iter([
        ("clock".to_owned(), json!(CLOCK)),
        ("beats".to_owned(), json!(beats)),
        ("bars".to_owned(), json!(bars)),
        ("beats_per_bar".to_owned(), json!(bpb)),
        (
            "parts".to_owned(),
            parts
                .iter()
                .map(|(name, from, to, _)| json!({"label": name, "from": from, "to": to}))
                .collect(),
        ),
        (
            "chords".to_owned(),
            spans
                .iter()
                .map(|span| json!({"chord": span.sound.name(), "from": span.from, "to": span.to}))
                .collect(),
        ),
    ]);
    (document, adds)
}

/// How long a chord of `beats` lasts, as the line under its box says it: 1 beat, 3 beats, or a whole number of bars
/// of two bars or more, as 2 bars.
fn lasts(beats: u32, bpb: u32) -> String {
    if beats.is_multiple_of(bpb) && beats / bpb >= 2 {
        format!("{} bars", beats / bpb)
    } else if beats == 1 {
        "1 beat".to_owned()
    } else {
        format!("{beats} beats")
    }
}

/// A strip of the chords of `spans`, each a compact box with how long it lasts under it, in a row in the group
/// `strip`, which a track moves ([`strip_track`]): its view shows [`SHOWN`] boxes, the first in a frame, and copies of
/// the first boxes follow the last, so that the boxes after it show while it plays and the wrap is seamless.
fn strip(spans: &[Span], bpb: u32, left_handed: bool) -> Value {
    let middle = ChordBox::middle(left_handed);
    let boxes: Vec<Value> = spans
        .iter()
        .chain(spans.iter().cycle().take(SHOWN))
        .enumerate()
        .map(|(index, span)| {
            let mut shapes = match &span.sound {
                Sound::Chord(named) => {
                    let fingering = &named.fingerings[0];
                    ChordBox {
                        name: &named.name,
                        fingering,
                        notes: strings(named, fingering),
                        left_handed,
                        names: false,
                    }
                    .shapes(&format!("b{index}-"))
                }
                Sound::Rest => vec![json!({"text": "N.C.", "at": [middle, 80], "size": 20})],
            };
            shapes.push(json!({
                "text": lasts(span.to - span.from, bpb), "at": [middle, LENGTH_AT], "size": 11
            }));
            json!({"group": shapes, "move": [at(index as f64 * BOX_WIDTH), 0]})
        })
        .collect();
    let width = BOX_WIDTH * SHOWN as f64;
    json!({
        "kind": "draw",
        "view": [0, 0, width, STRIP_HEIGHT],
        "size": [at(width * SCALE), at(STRIP_HEIGHT * SCALE)],
        "shapes": [
            {"id": "strip", "group": boxes},
            {"rect": [2, 2, BOX_WIDTH - 4.0, STRIP_HEIGHT - 4.0], "radius": 6, "stroke": "yellow", "stroke_width": 2}
        ]
    })
}

/// The track that moves the strip `item`, of the chords of `spans` from the beat `start`: it stands while a chord
/// lasts and eases one box on over the last half beat before the change, or half the chord when it is shorter, so
/// that the next box lands in the frame on the beat.
fn strip_track(item: &str, spans: &[Span], start: u32) -> Value {
    let mut keys = vec![json!([start, [0, 0]])];
    for (index, span) in spans.iter().enumerate() {
        let ease = (f64::from(span.to - span.from) / 2.0).min(EASE);
        let here = -(index as f64) * BOX_WIDTH;
        keys.push(json!([f64::from(span.to) - ease, [at(here), 0]]));
        keys.push(json!([span.to, [at(here - BOX_WIDTH), 0]]));
    }
    json!({"clock": CLOCK, "item": item, "shape": "strip", "property": "move", "keys": keys, "ease": "in_out"})
}

/// The chart of `song`'s lines of bars, and the keys of the tracks that light the bar being played and move the
/// playhead: each bar with its chords at their beats, their numerals under them when the song has a key, a tick a
/// beat, and a part's name over its first line.
fn chart(song: &Song) -> (Value, Vec<Value>, Vec<Value>) {
    let bpb = song.time.beats;
    let beat = BAR / f64::from(bpb);
    let widest = song.lines.iter().map(|line| line.count).max().unwrap_or(1);
    let mut shapes = vec![json!({"id": "light", "group": [
        {"rect": [MARGIN, TOP + BARS_TOP, BAR, BARS_HEIGHT], "fill": NOTE, "opacity": 0.4}
    ]})];
    let (mut light, mut playhead) = (Vec::new(), Vec::new());
    for (row, line) in song.lines.iter().enumerate() {
        let y = TOP + LINE * row as f64;
        let (top, bottom) = (y + BARS_TOP, y + BARS_TOP + BARS_HEIGHT);
        let right = MARGIN + BAR * line.count as f64;
        shapes.push(json!({
            "rect": [MARGIN, top, BAR * line.count as f64, BARS_HEIGHT], "stroke": LINES
        }));
        if line.count > 1 {
            let bar_lines: Vec<[f64; 2]> = (1..line.count)
                .flat_map(|bar| {
                    let x = MARGIN + BAR * bar as f64;
                    if bar % 2 == 1 {
                        [[x, top], [x, bottom]]
                    } else {
                        [[x, bottom], [x, top]]
                    }
                })
                .collect();
            shapes.push(json!({"polyline": bar_lines, "stroke": LINES}));
        }
        if bpb > 1 {
            let mut ticks = vec![[MARGIN, bottom]];
            for bar in 0..line.count {
                for tick in 1..bpb {
                    let x = at(MARGIN + BAR * bar as f64 + beat * f64::from(tick));
                    ticks.extend([[x, bottom], [x, bottom - TICK], [x, bottom]]);
                }
            }
            ticks.push([right, bottom]);
            shapes.push(json!({"polyline": ticks, "stroke": LINES}));
        }
        if let Some(part) = song.parts.iter().find(|part| part.first == line.first) {
            shapes.push(json!({
                "text": part.name, "at": [MARGIN, y + 9.0], "size": 11, "align": "left"
            }));
        }
        let (start, end) = (
            line.first as u32 * bpb,
            (line.first + line.count) as u32 * bpb,
        );
        playhead.push(json!([start, [0, at(LINE * row as f64)]]));
        playhead.push(json!([
            end,
            [at(BAR * line.count as f64), at(LINE * row as f64)]
        ]));
        for column in 0..line.count {
            let index = line.first + column;
            light.push(json!([
                index as u32 * bpb,
                [at(BAR * column as f64), at(LINE * row as f64)]
            ]));
            // A name at the beat of each word of the bar that changes the chord, and at its first word's always, so
            // that a bar names what it starts with, even the chord held on from the bar before; a bar that begins
            // with `.` names nothing at its start, where the chord before goes on. Each is sized to the room before
            // the next.
            let slots = &song.bars[index].slots;
            let drawn: Vec<&(u32, Sound)> = slots
                .iter()
                .enumerate()
                .filter(|(place, (_, sound))| *place == 0 || slots[place - 1].1 != *sound)
                .map(|(_, slot)| slot)
                .collect();
            for (at_slot, (from, sound)) in drawn.iter().enumerate() {
                let next = drawn.get(at_slot + 1).map_or(bpb, |(next, _)| *next);
                let room = beat * f64::from(next - from) - 6.0;
                let name = sound.name();
                let size = (room / (0.62 * name.chars().count().max(1) as f64)).clamp(7.0, 13.0);
                let x = at(MARGIN + BAR * column as f64 + beat * f64::from(*from) + 5.0);
                shapes.push(json!({
                    "text": name, "at": [x, at(y + NAME_AT)], "size": at(size), "align": "left"
                }));
                if let (Some(key), Sound::Chord(named)) = (&song.key, sound)
                    && let Some(chord) = &named.chord
                {
                    shapes.push(json!({
                        "text": key.numeral_of(chord), "at": [x, at(y + NUMERAL_AT)], "size": at(size.min(10.0)),
                        "align": "left", "fill": LINES, "opacity": 0.65
                    }));
                }
            }
        }
    }
    shapes.push(json!({"id": "playhead", "group": [
        {"line": [MARGIN, TOP + BARS_TOP - 5.0, MARGIN, TOP + BARS_TOP + BARS_HEIGHT + 5.0], "stroke": ROOT,
         "stroke_width": 2.5}
    ]}));
    let (width, height) = (
        2.0 * MARGIN + BAR * widest as f64,
        TOP + LINE * song.lines.len() as f64 + 2.0,
    );
    let content = json!({
        "kind": "draw",
        "view": [0, 0, width, at(height)],
        "size": [at(width * SCALE), at(height * SCALE)],
        "shapes": shapes,
    });
    (content, light, playhead)
}

#[cfg(test)]
mod tests {
    use serde_json::Value;
    use symbios_canvas_protocol::track::{MAX_BOARD_TRACK_KEYS, MAX_TRACK_KEYS, MAX_TRACKS};
    use symbios_canvas_protocol::{
        Expression, MAX_BOARD_EXPRESSION_NODES, MAX_BOARD_ITEMS, MAX_CUES, MAX_DRAW_POINTS,
        MAX_DRAW_SHAPES, MAX_EXPRESSION_DEPTH, MAX_EXPRESSION_NODES,
    };

    use super::super::song::{MOST_CHANGES, MOST_LINES, MOST_PER_LINE};

    use super::super::counted;
    use super::*;
    use crate::client::tests::TestDir;
    use crate::document;

    /// The twelve-bar blues in A, written out.
    const BLUES: &str = "A7 | D7 | A7 | A7 | D7 | D7 | A7 | A7 | E7 | D7 | A7 | E7";

    /// The twelve-bar blues, in numerals.
    const NUMERALS: &str = "I7 | IV7 | I7 | I7 | IV7 | IV7 | I7 | I7 | V7 | IV7 | I7 | V7";

    /// The blues as a song file of two parts: bars 1-8 and 9-12.
    const TWO_PARTS: &str = "title: Blues in A\nkey: A\ntempo: 120\n[Verse]\n| I7 | IV7 | I7 | I7 |\n\
                             | IV7 | IV7 | I7 | I7 |\n[Turnaround]\n| V7 | IV7 | I7 | V7 |\n";

    /// What `canvas guitar progression` writes from `line`, with `env`, its document read as `board apply` reads a
    /// file's.
    fn written_in(line: &[&str], env: &Env) -> Written {
        let line: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
        let words = Words::read(&PROGRESSION_TAKES, &line).unwrap();
        let written = write(&words, env).unwrap_or_else(|failure| panic!("{line:?}: {failure:?}"));
        let read = document::read_text(&written.document.to_string(), &Env::default());
        assert!(read.is_ok(), "{line:?}: {read:?}");
        written
    }

    /// What `canvas guitar progression` writes from `line`.
    fn written(line: &[&str]) -> Written {
        written_in(line, &Env::default())
    }

    /// What `canvas guitar progression` writes from the song file `text`, with `more` words after it.
    fn from_file(dir: &TestDir, text: &str, more: &[&str]) -> Written {
        let path = dir.join("song.txt");
        std::fs::write(&path, text).unwrap();
        let mut line = vec!["song", "--file", path.to_str().unwrap()];
        line.extend(more);
        written_in(&line, &Env::default())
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

    /// The track of `document` that moves the shape `shape` of the item `id`.
    fn track<'a>(document: &'a Value, id: &str, shape: &str) -> &'a Value {
        document["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|track| track["item"] == id && track["shape"] == shape)
            .unwrap_or_else(|| panic!("no track of `{id}`'s `{shape}`"))
    }

    /// The keys of `track`, each its beat and the move it gives.
    fn keys(track: &Value) -> Vec<(f64, [f64; 2])> {
        track["keys"]
            .as_array()
            .unwrap()
            .iter()
            .map(|key| {
                (
                    key[0].as_f64().unwrap(),
                    [key[1][0].as_f64().unwrap(), key[1][1].as_f64().unwrap()],
                )
            })
            .collect()
    }

    /// What the expression `expression` gives, as the canvas works it out, with the value `part` and the clock at
    /// `clock`: the operators the board uses, `add` and `or` of two or more, and `mod` by 0 giving 0, as
    /// docs/protocol.md, "Live properties", says.
    fn worked(expression: &Value, part: f64, clock: f64) -> Value {
        if expression.is_number() || expression.is_boolean() {
            return expression.clone();
        }
        let (operator, on) = expression.as_object().unwrap().iter().next().unwrap();
        let number = |at: usize| worked(&on[at], part, clock).as_f64().unwrap();
        let truth = |of: &Value| worked(of, part, clock).as_bool().unwrap();
        match operator.as_str() {
            "value" => {
                assert_eq!(on, PART);
                json!(part)
            }
            "clock" => {
                assert_eq!(on, CLOCK);
                json!(clock)
            }
            "lt" => json!(number(0) < number(1)),
            "eq" => json!(number(0) == number(1)),
            "add" => {
                let all = on.as_array().unwrap();
                assert!(all.len() >= 2, "`add` takes two or more: {expression}");
                json!((0..all.len()).map(number).sum::<f64>())
            }
            "sub" => json!(number(0) - number(1)),
            "mod" => {
                let by = number(1);
                json!(if by == 0.0 {
                    0.0
                } else {
                    number(0).rem_euclid(by)
                })
            }
            "choose" => {
                if truth(&on[0]) {
                    worked(&on[1], part, clock)
                } else {
                    worked(&on[2], part, clock)
                }
            }
            "not" => json!(!truth(on)),
            "or" => {
                let all = on.as_array().unwrap();
                assert!(all.len() >= 2, "`or` takes two or more: {expression}");
                // Every one is read, as the canvas reads them, whichever comes first.
                let truths: Vec<bool> = all.iter().map(truth).collect();
                json!(truths.contains(&true))
            }
            other => panic!("the board uses no `{other}`"),
        }
    }

    /// Where the `clock` action `action` seeks, with the value `part` and the clock at `clock`; `None` for no seek, as
    /// a position past the range a seek takes is none.
    fn seeks(action: &Value, part: f64, clock: f64) -> Option<f64> {
        assert_eq!(action["clock"], CLOCK, "{action}");
        let to = worked(&action["seek"], part, clock).as_f64().unwrap();
        (to.abs() <= 1_000_000.0).then_some(to)
    }

    #[test]
    fn the_blues_is_a_board_of_a_transport_a_button_a_slider_a_strip_and_the_bars_and_its_numerals_write_the_same()
     {
        let written = written(&["song", BLUES, "--key", "A"]);
        let document = &written.document;

        assert_eq!(
            self::written(&["song", NUMERALS, "--key", "A"]).document,
            *document,
            "the numerals in A are the chords written out"
        );
        assert_eq!(document["title"], "Progression");
        let ids: Vec<&Value> = document["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| &item["id"])
            .collect();
        assert_eq!(ids, ["play", "top", "tempo", "chords", "bars"]);
        assert_eq!(
            document["layout"],
            json!({"column": [
                {"row": [{"item": "play", "weight": 2}, {"item": "top"}, {"item": "tempo", "weight": 2}]},
                {"item": "chords"},
                {"item": "bars"}
            ]})
        );
        assert_eq!(
            item(document, "play")["content"],
            json!({"kind": "transport", "label": "12 bars of 4/4 in A", "clock": "song"})
        );
        assert_eq!(
            item(document, "tempo")["content"],
            json!({"kind": "slider", "label": "Tempo, beats a minute", "value": "bpm", "min": 30, "max": 240,
                   "step": 1})
        );
        assert_eq!(document["state"], json!({"bpm": 90, "part": -1}));
        assert_eq!(
            document["clocks"],
            json!({"song": {"tempo": {"value": "bpm"}, "loop": [0, 48]}})
        );
        assert!(document.get("when").is_none());
        assert!(item(document, "chords").get("live").is_none());

        // From the top: a bar before the song, and play; Enter does the same, Home goes to 0, and the arrows go a bar
        // back, no lower than 0, or a bar on, or change the tempo by 5 within the slider's range.
        let top = &item(document, "top")["do"];
        assert_eq!(top[0]["transport"], "play");
        assert_eq!(seeks(&top[0], -1.0, 30.0), Some(-4.0));
        let bound = &document["keys"];
        assert_eq!(bound["Enter"], *top);
        assert_eq!(
            bound["Space"],
            json!([{"clock": "song", "transport": "toggle"}])
        );
        assert_eq!(seeks(&bound["Home"][0], -1.0, 30.0), Some(0.0));
        for (clock, left, right) in [
            (13.5, 8.0, 16.0),
            (12.0, 8.0, 16.0),
            (2.0, 0.0, 4.0),
            (0.0, 0.0, 4.0),
            (-2.0, 0.0, 0.0),
            (47.9, 40.0, 48.0),
        ] {
            assert_eq!(
                seeks(&bound["ArrowLeft"][0], -1.0, clock),
                Some(left),
                "{clock}"
            );
            assert_eq!(
                seeks(&bound["ArrowRight"][0], -1.0, clock),
                Some(right),
                "{clock}"
            );
        }
        assert_eq!(
            (&bound["ArrowUp"], &bound["ArrowDown"]),
            (
                &json!([{"step": "bpm", "by": 5, "min": 30, "max": 240}]),
                &json!([{"step": "bpm", "by": -5, "min": 30, "max": 240}])
            )
        );

        // The strip: a box for each change of chord, then copies of the first four, each in its place, the first in
        // the frame; a track stands while a chord lasts and eases one box on over the last half beat before a change.
        let strip = &item(document, "chords")["content"];
        assert_eq!(strip["view"], json!([0, 0, 504.0, 174.0]));
        let boxes = strip["shapes"][0]["group"].as_array().unwrap();
        let named: Vec<(&Value, &Value, &Value)> = boxes
            .iter()
            .map(|one| {
                let shapes = one["group"].as_array().unwrap();
                let name = shapes
                    .iter()
                    .rev()
                    .nth(1)
                    .map_or(&Value::Null, |name| &name["text"]);
                (name, &shapes.last().unwrap()["text"], &one["move"][0])
            })
            .collect();
        let changes = [
            ("A7", "4 beats"),
            ("D7", "4 beats"),
            ("A7", "2 bars"),
            ("D7", "2 bars"),
            ("A7", "2 bars"),
            ("E7", "4 beats"),
            ("D7", "4 beats"),
            ("A7", "4 beats"),
            ("E7", "4 beats"),
        ];
        let wanted: Vec<(Value, Value, Value)> = changes
            .iter()
            .chain(changes.iter().take(4))
            .enumerate()
            .map(|(index, (name, lasts))| (json!(name), json!(lasts), json!(126.0 * index as f64)))
            .collect();
        assert_eq!(
            named,
            wanted
                .iter()
                .map(|(name, lasts, x)| (name, lasts, x))
                .collect::<Vec<_>>()
        );
        // A compact box: no note's name under the strings, and the root's ring orange.
        let first = boxes[0]["group"].as_array().unwrap();
        assert!(first.iter().all(|shape| shape["text"] != "C#"));
        let root = first.iter().find(|shape| shape["id"] == "b0-s5f0").unwrap();
        assert_eq!(root["stroke"], ROOT);
        let moved = keys(track(document, "chords", "strip"));
        let mut want = vec![(0.0, [0.0, 0.0])];
        for (index, end) in [4.0, 8.0, 16.0, 24.0, 32.0, 36.0, 40.0, 44.0, 48.0]
            .iter()
            .enumerate()
        {
            want.push((end - 0.5, [-126.0 * index as f64, 0.0]));
            want.push((*end, [-126.0 * (index + 1) as f64, 0.0]));
        }
        assert_eq!(moved, want);
        assert_eq!(track(document, "chords", "strip")["ease"], "in_out");

        // The bars: the bar being played lit by a step track, a bar on at each bar's first beat; the playhead
        // crossing each line of four bars, 144 units a bar, at the tempo, and jumping to the next at its start.
        let light = track(document, "bars", "light");
        assert_eq!(light["ease"], "step");
        let lit: Vec<(f64, [f64; 2])> = (0..12)
            .map(|bar| {
                (
                    4.0 * f64::from(bar),
                    [144.0 * f64::from(bar % 4), 66.0 * f64::from(bar / 4)],
                )
            })
            .collect();
        assert_eq!(keys(light), lit);
        let playhead = track(document, "bars", "playhead");
        assert_eq!(playhead["ease"], "linear");
        assert_eq!(
            keys(playhead),
            [
                (0.0, [0.0, 0.0]),
                (16.0, [576.0, 0.0]),
                (16.0, [0.0, 66.0]),
                (32.0, [576.0, 66.0]),
                (32.0, [0.0, 132.0]),
                (48.0, [576.0, 132.0])
            ]
        );
        // Each bar's chord at its first beat, with its numeral under it in gray.
        let chart = &item(document, "bars")["content"]["shapes"];
        let texts: Vec<&str> = chart
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|shape| shape["text"].as_str())
            .collect();
        assert_eq!(texts[..6], ["A7", "I7", "D7", "IV7", "A7", "I7"]);
        assert_eq!(texts.iter().filter(|text| **text == "V7").count(), 2);
        let numeral = chart
            .as_array()
            .unwrap()
            .iter()
            .find(|shape| shape["text"] == "IV7")
            .unwrap();
        assert_eq!(
            (&numeral["at"], &numeral["fill"]),
            (&json!([159.0, 53.0]), &json!(LINES))
        );
        // Without a key, no numerals.
        let unkeyed = self::written(&["song", BLUES]);
        assert_eq!(
            item(&unkeyed.document, "play")["content"]["label"],
            "12 bars of 4/4"
        );
        assert!(
            !unkeyed.document.to_string().contains("\"I7\""),
            "no numerals without a key"
        );
    }

    #[test]
    fn the_answer_adds_the_clock_the_beats_the_bars_the_parts_and_each_change_of_chord_with_its_beats()
     {
        let dir = TestDir::new("progression-answer");
        let written = from_file(&dir, TWO_PARTS, &[]);
        let adds = &written.adds;

        assert_eq!(adds["clock"], "song");
        assert_eq!(
            (&adds["beats"], &adds["bars"], &adds["beats_per_bar"]),
            (&json!(48), &json!(12), &json!(4))
        );
        assert_eq!(
            adds["parts"],
            json!([{"label": "Verse", "from": 0, "to": 32}, {"label": "Turnaround", "from": 32, "to": 48}])
        );
        assert_eq!(
            adds["chords"],
            json!([
                {"chord": "A7", "from": 0, "to": 4}, {"chord": "D7", "from": 4, "to": 8},
                {"chord": "A7", "from": 8, "to": 16}, {"chord": "D7", "from": 16, "to": 24},
                {"chord": "A7", "from": 24, "to": 32}, {"chord": "E7", "from": 32, "to": 36},
                {"chord": "D7", "from": 36, "to": 40}, {"chord": "A7", "from": 40, "to": 44},
                {"chord": "E7", "from": 44, "to": 48}
            ])
        );
        assert_eq!(adds.len(), 6);
        assert_eq!(written.document["title"], "Blues in A");
        assert_eq!(written.document["state"], json!({"bpm": 120, "part": -1}));
        let titled = from_file(&dir, TWO_PARTS, &["--title", "Practice", "--show"]);
        assert_eq!(titled.document["title"], "Practice");
        assert!(titled.show && !titled.reset_state && titled.wait.is_none());
    }

    #[test]
    fn a_song_of_two_parts_loops_the_one_picked_with_its_own_strip_its_cues_and_a_when() {
        let dir = TestDir::new("progression-parts");
        let written = from_file(&dir, TWO_PARTS, &[]);
        let document = &written.document;

        let ids: Vec<&Value> = document["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| &item["id"])
            .collect();
        assert_eq!(
            ids,
            [
                "play",
                "top",
                "tempo",
                "loop",
                "chords",
                "chords-0",
                "chords-32",
                "bars"
            ]
        );
        assert_eq!(
            item(document, "loop")["content"],
            json!({"kind": "choice", "label": "Loop", "value": "part", "style": "buttons", "options": [
                {"value": -1, "label": "Whole song"}, {"value": 0, "label": "Verse, bars 1-8"},
                {"value": 32, "label": "Turnaround, bars 9-12"}
            ]})
        );
        // Which strip shows: the whole song's while no part's start is picked, as -1 or a part of an older song.
        let shown = |id: &str, part: f64| {
            worked(&item(document, id)["live"]["shown"], part, 0.0)
                .as_bool()
                .unwrap()
        };
        for (part, strip) in [
            (-1.0, "chords"),
            (0.0, "chords-0"),
            (32.0, "chords-32"),
            (16.0, "chords"),
        ] {
            for id in ["chords", "chords-0", "chords-32"] {
                assert_eq!(shown(id, part), id == strip, "{id} with part {part}");
            }
        }
        // A part's strip holds its own chords, then copies of its first four, and moves from its own start.
        let turnaround = &item(document, "chords-32")["content"]["shapes"][0]["group"];
        assert_eq!(turnaround.as_array().unwrap().len(), 4 + 4);
        let moved = keys(track(document, "chords-32", "strip"));
        assert_eq!(
            moved[..3],
            [
                (32.0, [0.0, 0.0]),
                (35.5, [0.0, 0.0]),
                (36.0, [-126.0, 0.0])
            ]
        );
        assert_eq!(moved.last(), Some(&(48.0, [-504.0, 0.0])));
        assert_eq!(
            item(document, "chords-0")["content"]["shapes"][0]["group"]
                .as_array()
                .unwrap()
                .len(),
            5 + 4
        );

        // The cues: at the verse's end, back by its 32 beats while it is picked; at the song's start, which the
        // clock's wrap runs, on to the turnaround's start while it is picked, the overshoot kept; else no seek.
        let cues = document["clocks"]["song"]["cues"].as_array().unwrap();
        assert_eq!(cues.len(), 2);
        assert_eq!((&cues[0]["at"], &cues[1]["at"]), (&json!(32), &json!(0)));
        let verse = &cues[0]["do"][0];
        assert_eq!(seeks(verse, 0.0, 32.25), Some(0.25));
        assert_eq!(seeks(verse, -1.0, 32.25), None);
        assert_eq!(seeks(verse, 32.0, 32.25), None);
        let turnaround = &cues[1]["do"][0];
        assert_eq!(seeks(turnaround, 32.0, 0.25), Some(32.25));
        assert_eq!(seeks(turnaround, -1.0, 0.25), None);
        assert_eq!(seeks(turnaround, 0.0, 0.25), None);
        // The `when`: to the part's start as it is picked; the whole song seeks nothing.
        let when = &document["when"];
        assert_eq!(when.as_array().unwrap().len(), 1);
        assert_eq!(when[0]["changes"], "part");
        assert_eq!(seeks(&when[0]["do"][0], 32.0, 5.0), Some(32.0));
        assert_eq!(seeks(&when[0]["do"][0], 0.0, 40.0), Some(0.0));
        assert_eq!(seeks(&when[0]["do"][0], -1.0, 40.0), None);
        // From the top and Home, with a part and without.
        let top = &item(document, "top")["do"][0];
        assert_eq!(document["keys"]["Enter"], item(document, "top")["do"]);
        assert_eq!(seeks(top, 32.0, 40.0), Some(28.0));
        assert_eq!(seeks(top, 0.0, 40.0), Some(-4.0));
        assert_eq!(seeks(top, -1.0, 40.0), Some(-4.0));
        let home = &document["keys"]["Home"][0];
        assert_eq!(seeks(home, 32.0, 40.0), Some(32.0));
        assert_eq!(seeks(home, 0.0, 40.0), Some(0.0));
        assert_eq!(seeks(home, -1.0, 40.0), Some(0.0));
        // A `part` that starts none of the song's parts, as one an older song left (20 and 64) or an agent set (5):
        // nothing is picked, so From the top goes a bar before the song, Home to 0, the `when` seeks nothing, the
        // arrows go as with the whole song, and the song's strip shows.
        let (right, left) = (
            &document["keys"]["ArrowRight"][0],
            &document["keys"]["ArrowLeft"][0],
        );
        for stale in [20.0, 64.0, 5.0] {
            assert_eq!(seeks(top, stale, 40.0), Some(-4.0), "{stale}");
            assert_eq!(seeks(home, stale, 40.0), Some(0.0), "{stale}");
            assert_eq!(seeks(&when[0]["do"][0], stale, 40.0), None, "{stale}");
            assert_eq!(seeks(right, stale, 45.0), Some(48.0), "{stale}");
            assert_eq!(seeks(left, stale, 2.0), Some(0.0), "{stale}");
            assert_eq!(seeks(left, stale, 13.5), Some(8.0), "{stale}");
            assert!(shown("chords", stale), "{stale}");
            for cue in cues {
                assert_eq!(seeks(&cue["do"][0], stale, 32.25), None, "{stale}");
            }
        }
        // With each part picked, the arrows wrap round it.
        for (part, clock, wants_right, wants_left) in [
            (0.0, 30.0, 0.0, 24.0),
            (0.0, 1.0, 4.0, 28.0),
            (32.0, 45.0, 32.0, 40.0),
            (32.0, 33.0, 36.0, 44.0),
        ] {
            assert_eq!(
                seeks(right, part, clock),
                Some(wants_right),
                "{part} {clock}"
            );
            assert_eq!(seeks(left, part, clock), Some(wants_left), "{part} {clock}");
        }
        // The part's name over its first line.
        let chart = item(document, "bars")["content"]["shapes"].to_string();
        assert!(chart.contains("\"Verse\"") && chart.contains("\"Turnaround\""));
    }

    #[test]
    fn the_arrows_wrap_round_the_part_picked_at_every_bar_of_a_song_of_three_parts() {
        let dir = TestDir::new("progression-arrows");
        let text =
            "key: C\n[A]\n| C | F | G | C |\n[B]\n| Am | F | C | G |\n[C]\n| F | G | C | C |\n";
        let written = from_file(&dir, text, &[]);
        let document = &written.document;
        assert_eq!(
            written.adds["parts"],
            json!([{"label": "A", "from": 0, "to": 16}, {"label": "B", "from": 16, "to": 32},
                   {"label": "C", "from": 32, "to": 48}])
        );
        let (right, left) = (
            &document["keys"]["ArrowRight"][0],
            &document["keys"]["ArrowLeft"][0],
        );
        for (from, to) in [(0.0, 16.0), (16.0, 32.0), (32.0, 48.0)] {
            // Every bar of the part, at its first beat and inside it: the bar after it, the part's start after its
            // last bar; the bar before it, the part's last bar before its first.
            for bar in (0..4).map(|bar| from + 4.0 * f64::from(bar)) {
                for clock in [bar, bar + 1.5, bar + 3.99] {
                    let after = if bar + 4.0 < to { bar + 4.0 } else { from };
                    let ahead = if bar > from { bar - 4.0 } else { to - 4.0 };
                    assert_eq!(
                        seeks(right, from, clock),
                        Some(after),
                        "part {from}, clock {clock}"
                    );
                    assert_eq!(
                        seeks(left, from, clock),
                        Some(ahead),
                        "part {from}, clock {clock}"
                    );
                }
            }
            // The count-in From the top plays, the bar before the part's start, counts as its last bar: the bar after
            // it is the part's first, and the bar before it the part's last but one.
            for clock in [from - 4.0, from - 1.0] {
                assert_eq!(seeks(right, from, clock), Some(from), "count-in of {from}");
                assert_eq!(
                    seeks(left, from, clock),
                    Some(to - 8.0),
                    "count-in of {from}"
                );
            }
        }
        // The length of the part picked is 0 with none, so the wrap round it, were it worked out, would be a `mod`
        // by 0, which gives 0: the part's start, and never a failure.
        let wrapped = &right["seek"]["choose"][1];
        let length = &wrapped["add"][1]["mod"][1];
        assert_eq!(length["add"].as_array().unwrap().len(), 3);
        for (part, wants) in [
            (0.0, 16.0),
            (16.0, 16.0),
            (32.0, 16.0),
            (-1.0, 0.0),
            (8.0, 0.0),
        ] {
            assert_eq!(worked(length, part, 0.0), json!(wants), "{part}");
        }
        assert_eq!(worked(wrapped, 8.0, 21.0), json!(8.0));
        // With no part, the bar after, which a seek past the song's end wraps, and the bar before, no lower than 0.
        for (clock, after, ahead) in [
            (0.0, 4.0, 0.0),
            (14.0, 16.0, 8.0),
            (16.0, 20.0, 12.0),
            (46.0, 48.0, 40.0),
            (-3.0, 0.0, 0.0),
        ] {
            assert_eq!(seeks(right, -1.0, clock), Some(after), "{clock}");
            assert_eq!(seeks(left, -1.0, clock), Some(ahead), "{clock}");
        }
    }

    #[test]
    fn a_part_whose_last_line_is_shorter_lights_its_bars_and_loops_its_own_length() {
        let dir = TestDir::new("progression-short");
        let text = "[A]\n| C | G | C | G |\n| F |\n[B]\n| D | E | D | E |\n";
        let written = from_file(&dir, text, &[]);
        let document = &written.document;
        assert_eq!(
            written.adds["parts"],
            json!([{"label": "A", "from": 0, "to": 20}, {"label": "B", "from": 20, "to": 36}])
        );
        assert_eq!(
            item(document, "loop")["content"]["options"][1]["label"],
            "A, bars 1-5"
        );
        let mut lit: Vec<(f64, [f64; 2])> = (0..4)
            .map(|bar| (4.0 * f64::from(bar), [144.0 * f64::from(bar), 0.0]))
            .collect();
        lit.push((16.0, [0.0, 66.0]));
        lit.extend(
            (0..4).map(|bar| (20.0 + 4.0 * f64::from(bar), [144.0 * f64::from(bar), 132.0])),
        );
        assert_eq!(keys(track(document, "bars", "light")), lit);
        assert_eq!(
            keys(track(document, "bars", "playhead")),
            [
                (0.0, [0.0, 0.0]),
                (16.0, [576.0, 0.0]),
                (16.0, [0.0, 66.0]),
                (20.0, [144.0, 66.0]),
                (20.0, [0.0, 132.0]),
                (36.0, [576.0, 132.0])
            ]
        );
        let (right, left) = (
            &document["keys"]["ArrowRight"][0],
            &document["keys"]["ArrowLeft"][0],
        );
        assert_eq!(seeks(right, 0.0, 17.0), Some(0.0));
        assert_eq!(seeks(left, 0.0, 1.0), Some(16.0));
        assert_eq!(seeks(right, 20.0, 33.0), Some(20.0));
        let cues = document["clocks"]["song"]["cues"].as_array().unwrap();
        assert_eq!(seeks(&cues[0]["do"][0], 0.0, 20.5), Some(0.5));
        assert_eq!(seeks(&cues[1]["do"][0], 20.0, 0.5), Some(20.5));
    }

    #[test]
    fn the_light_and_the_playhead_follow_lines_of_one_bar_and_of_eight() {
        let nine = "A | D | E | A | D | E | A | D | E";
        let one = written(&["song", nine, "--per-line", "1"]);
        let lit: Vec<(f64, [f64; 2])> = (0..9)
            .map(|bar| (4.0 * f64::from(bar), [0.0, 66.0 * f64::from(bar)]))
            .collect();
        assert_eq!(keys(track(&one.document, "bars", "light")), lit);
        let crossed: Vec<(f64, [f64; 2])> = (0..9)
            .flat_map(|bar| {
                let (from, y) = (4.0 * f64::from(bar), 66.0 * f64::from(bar));
                [(from, [0.0, y]), (from + 4.0, [144.0, y])]
            })
            .collect();
        assert_eq!(keys(track(&one.document, "bars", "playhead")), crossed);
        assert_eq!(
            item(&one.document, "bars")["content"]["view"],
            json!([0, 0, 164.0, 600.0])
        );

        let eight = written(&["song", nine, "--per-line", "8"]);
        let mut lit: Vec<(f64, [f64; 2])> = (0..8)
            .map(|bar| (4.0 * f64::from(bar), [144.0 * f64::from(bar), 0.0]))
            .collect();
        lit.push((32.0, [0.0, 66.0]));
        assert_eq!(keys(track(&eight.document, "bars", "light")), lit);
        assert_eq!(
            keys(track(&eight.document, "bars", "playhead")),
            [
                (0.0, [0.0, 0.0]),
                (32.0, [1152.0, 0.0]),
                (32.0, [0.0, 66.0]),
                (36.0, [144.0, 66.0])
            ]
        );
    }

    /// Every expression of `document`: its items' live properties, the seeks of its actions, its keys', its `when`'s
    /// and its clock's cues', and its clock's tempo.
    fn expressions(document: &Value) -> Vec<Value> {
        let mut found = Vec::new();
        let actions = |list: &Value, found: &mut Vec<Value>| {
            for action in list.as_array().into_iter().flatten() {
                if let Some(seek) = action.get("seek") {
                    found.push(seek.clone());
                }
            }
        };
        for item in document["items"].as_array().unwrap() {
            actions(&item["do"], &mut found);
            for live in item["live"]
                .as_object()
                .into_iter()
                .flat_map(|live| live.values())
            {
                found.push(live.clone());
            }
        }
        for bound in document["keys"].as_object().unwrap().values() {
            actions(bound, &mut found);
        }
        for when in document["when"].as_array().into_iter().flatten() {
            actions(&when["do"], &mut found);
        }
        for clock in document["clocks"].as_object().unwrap().values() {
            found.push(clock["tempo"].clone());
            for cue in clock["cues"].as_array().into_iter().flatten() {
                actions(&cue["do"], &mut found);
            }
        }
        found
    }

    #[test]
    fn a_song_at_every_limit_reads_within_the_shapes_one_document_carries() {
        // 20 lines of 8 bars of 16 beats; 100 changes of chord, each in a bar's middle so that the chart names it,
        // none at a part's start, so that each part's strip begins with a chord held from before; six chords whose
        // boxes fret all six strings under a barre, the most a box draws. With an intro line before the first part,
        // every part splits a chord, and 19 parts fit; without one, 20 parts fit and all but the first split one.
        let chords = ["F", "F#", "G#", "Fm", "F#m", "G#m"];
        let mut worst = (0, 0, 0);
        for intro in [true, false] {
            let mut text = String::from("key: F\ntime: 16/16\n");
            let (mut changes, mut now) = (0, 0);
            for line in 0..MOST_LINES {
                if line > 0 || !intro {
                    text.push_str(&format!("[Part {}]\n", line + 1));
                }
                for _ in 0..MOST_PER_LINE {
                    let here = chords[now];
                    if (line > 0 || !intro) && changes < MOST_CHANGES - 1 {
                        now = (now + 1) % chords.len();
                        changes += 1;
                        text.push_str(&format!("| {here} . {} . ", chords[now]));
                    } else {
                        text.push_str(&format!("| {here} "));
                    }
                }
                text.push_str("|\n");
            }
            let dir = TestDir::new("progression-limits");
            let written = from_file(&dir, &text, &[]);
            let document = &written.document;
            let parts = if intro { 19 } else { 20 };

            assert_eq!(written.adds["bars"], 160);
            assert_eq!(
                written.adds["chords"].as_array().unwrap().len(),
                MOST_CHANGES
            );
            assert_eq!(written.adds["parts"].as_array().unwrap().len(), parts);
            let items = document["items"].as_array().unwrap();
            assert!(items.len() <= MAX_BOARD_ITEMS);
            let boxes: usize = items
                .iter()
                .filter(|item| {
                    item["id"]
                        .as_str()
                        .is_some_and(|id| id.starts_with("chords"))
                })
                .map(|item| {
                    item["content"]["shapes"][0]["group"]
                        .as_array()
                        .unwrap()
                        .len()
                })
                .sum();
            // 104 on the song's strip; on the parts', the 99 changes after the song's first chord, the first box of
            // each part, a chord held from before at every part's start but the song's, and 4 copies each.
            assert_eq!(boxes, 104 + 99 + parts + 4 * parts, "intro {intro}");
            let (shapes, points) = items
                .iter()
                .filter(|item| item["content"]["kind"] == "draw")
                .map(|item| counted(item["content"]["shapes"].as_array().unwrap()))
                .fold((0, 0), |(shapes, points), (more, more_points)| {
                    (shapes + more, points + more_points)
                });
            assert!(
                shapes <= MAX_DRAW_SHAPES && points <= MAX_DRAW_POINTS,
                "{shapes} {points}"
            );
            // The chart at its full size: its view at 1.5 points a unit, within the 2,048 a drawing is held to.
            let chart = &item(document, "bars")["content"];
            let drawn = counted(chart["shapes"].as_array().unwrap());
            let (view, size) = (&chart["view"], &chart["size"]);
            assert_eq!(view, &json!([0, 0, 1172.0, 1326.0]));
            assert_eq!(size, &json!([1758.0, 1989.0]));
            assert!(size[0].as_f64().unwrap().max(size[1].as_f64().unwrap()) <= 2048.0);

            // Every other cap: the tracks and their keys, the cues, and the expressions, each and together.
            let tracks = document["tracks"].as_array().unwrap();
            let track_keys: Vec<usize> = tracks
                .iter()
                .map(|track| track["keys"].as_array().unwrap().len())
                .collect();
            assert!(tracks.len() <= MAX_TRACKS);
            assert!(track_keys.iter().all(|keys| *keys <= MAX_TRACK_KEYS));
            let all_keys: usize = track_keys.iter().sum();
            assert!(all_keys <= MAX_BOARD_TRACK_KEYS);
            let cues = document["clocks"]["song"]["cues"].as_array().unwrap().len();
            assert_eq!(cues, parts);
            assert!(cues <= MAX_CUES);
            let (mut nodes, mut most, mut deepest) = (0, 0, 0);
            for expression in expressions(document) {
                let read: Expression = serde_json::from_value(expression.clone()).unwrap();
                nodes += read.nodes();
                most = most.max(read.nodes());
                deepest = deepest.max(read.depth());
            }
            assert!(most <= MAX_EXPRESSION_NODES && deepest <= MAX_EXPRESSION_DEPTH);
            assert!(nodes <= MAX_BOARD_EXPRESSION_NODES);
            eprintln!(
                "the largest song, {}: {parts} parts, {boxes} boxes on {} strips; {shapes} shapes and {points} \
                 points, the chart's {} and {} at {size}; {} tracks of {all_keys} keys, the most {}; {cues} cues; \
                 the largest expression {most} nodes, the deepest {deepest}, {nodes} nodes in all; {} items",
                if intro {
                    "an intro and parts"
                } else {
                    "parts alone"
                },
                parts + 1,
                drawn.0,
                drawn.1,
                tracks.len(),
                track_keys.iter().max().unwrap(),
                items.len()
            );
            if boxes > worst.0 {
                worst = (boxes, shapes, points);
            }
        }
        // The parts alone are the worst case: a part more is 5 boxes more, its 4 copies and its chord held.
        assert_eq!(worst.0, 303);
    }

    #[test]
    fn bars_and_a_file_together_or_neither_or_a_file_that_is_no_text_are_refused() {
        let refused = |line: &[&str]| {
            let line: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
            write(
                &Words::read(&PROGRESSION_TAKES, &line).unwrap(),
                &Env::default(),
            )
            .unwrap_err()
        };
        let dir = TestDir::new("progression-refused");
        let path = dir.join("song.txt");
        std::fs::write(&path, [0xff, 0xfe, b'|']).unwrap();
        let path = path.to_str().unwrap();
        for (line, says) in [
            (vec!["song", BLUES, "--file", path], "was given both"),
            (vec!["song"], "needs bars"),
            (vec!["song", "--file", path], "is not UTF-8 text"),
            (vec!["song", "A | H7"], "bar 2: `H7` is no chord"),
        ] {
            let failure = refused(&line);
            assert_eq!(failure.code, Code::BadArguments, "{line:?}");
            assert!(
                failure.message.contains(says),
                "{line:?}: {}",
                failure.message
            );
        }
        let missing = refused(&["song", "--file", "/no/such/song.txt"]);
        assert_eq!(missing.code, Code::Io);
    }

    #[test]
    fn the_example_reads_and_left_handed_boxes_mirror() {
        let example: Vec<String> = super::super::PROGRESSION_EXAMPLE
            .split('"')
            .enumerate()
            .flat_map(|(index, part)| {
                if index % 2 == 1 {
                    vec![part.to_owned()]
                } else {
                    part.split_whitespace().map(str::to_owned).collect()
                }
            })
            .skip(3)
            .collect();
        let example: Vec<&str> = example.iter().map(String::as_str).collect();
        let written = written(&example);
        assert!(written.show);
        assert_eq!(written.adds["chords"][2]["chord"], "A7");

        let right = self::written(&["song", "A7 | N.C."]);
        let left = self::written(&["song", "A7 | N.C.", "--left-handed"]);
        let ring = |written: &Written| {
            item(&written.document, "chords")["content"]["shapes"][0]["group"][0]["group"]
                .as_array()
                .unwrap()
                .iter()
                .find(|shape| shape["id"] == "b0-s5f0")
                .unwrap()["circle"][0]
                .as_f64()
                .unwrap()
        };
        assert_eq!(ring(&left), 126.0 - ring(&right));
        // No chord is a box of its own words.
        let rest = &item(&right.document, "chords")["content"]["shapes"][0]["group"][1]["group"];
        assert_eq!(rest[0]["text"], "N.C.");
    }
}
