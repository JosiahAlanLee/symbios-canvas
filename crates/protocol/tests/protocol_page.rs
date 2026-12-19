//! docs/protocol.md against the crate, so that the page cannot drift from the types it shows.
//!
//! In every `json` block, a call must be one the canvas reads, and the answer below it must fit that call's result,
//! field for field; a `watch`'s events may follow its answer, and a last line that fails with `fell_behind` may end
//! them. Events must be ones the crate writes, and layout nodes must read as layouts. A call in a `text`
//! block may be refused, and then the answer below it must be the very failure the crate gives. A `json printed`
//! block holds what the command line prints in place of an answer. Notes, which serialize only as events do, are
//! rebuilt from their fields. Every request must have an example, the tables
//! of codes, kinds and limits must say what the crate says, and each kind's fields must be those the crate describes.
//! A description shows the crate's limits and requests, and each field, kind and chime it shows as the crate describes
//! it.

use std::collections::BTreeSet;
use std::fmt::Display;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use symbios_canvas_protocol::clock::{MAX_BEATS, MAX_TEMPO, MIN_TEMPO};
use symbios_canvas_protocol::draw::{GEOMETRIES, MAX_GROUP_DEPTH, SHAPE_FIELDS, TEXT_SIZE};
use symbios_canvas_protocol::scene::{
    GROUND_REACH, LAMP_RANGE, MAX_BOARD_DECODED, MAX_BOARD_PIXELS, MAX_BOARD_SCENES,
    MAX_BOARD_SHADOWED_LAMPS, MAX_BOARD_TRIANGLES, MAX_MODEL_ACCESSORS, MAX_MODEL_CHANNELS,
    MAX_MODEL_DECODED, MAX_MODEL_ENTITIES, MAX_MODEL_LIST, MAX_MODEL_MATERIALS, MAX_MODEL_MESHES,
    MAX_MODEL_MORPH, MAX_MODEL_PRIMITIVES, MAX_MODEL_SCENES, MAX_MODEL_TRIANGLES,
    MAX_MORPH_TARGETS, MAX_MORPH_VERTICES, MAX_SCENE_LAMPS, MAX_SCENE_MODELS, MAX_SCENE_NODES,
    MAX_SCENE_SCALE, MAX_SCENE_SHADOWED_LAMPS, MAX_SCENE_SUNS, MAX_SCENE_TRIANGLES,
    MIN_SCENE_SCALE, NODE_FIELDS, NODE_GEOMETRIES, SPOT_ANGLE, SUN_ELEVATION, SUN_YAW,
};
use symbios_canvas_protocol::sound::{MAX_TONE_HZ, MAX_TONE_SECS, MIN_TONE_HZ, MIN_TONE_SECS};
use symbios_canvas_protocol::span::{
    ColorName, MAX_LINE_NUMBER, MAX_SPAN_SIZE, MIN_SPAN_SIZE, Span,
};
use symbios_canvas_protocol::track::{
    MAX_BOARD_TRACK_KEYS, MAX_TRACK_KEYS, MAX_TRACKS, MAX_TRANSITION_SECS, MAX_TRANSITIONS,
};
use symbios_canvas_protocol::{
    Answer, Board, BoardApplied, BoardCreated, BoardList, BoardPatched, BoardRemoved, BoardShown,
    By, ClockRead, Code, Content, ContentKept, ContentLacking, ContentPartKept, ContentRead, Event,
    EventKind, EventPage, Id, ItemRemoved, ItemWritten, LayoutWritten, LookTaken, MAX_ACTION_NAMES,
    MAX_ACTIONS, MAX_ANSWER_SECS, MAX_BOARD_EXPRESSION_NODES, MAX_BOARD_ITEMS, MAX_BOARD_MARKS,
    MAX_CHAT_LINE_BYTES, MAX_CLOCKS, MAX_CODE_LINES, MAX_CONTENT_BYTES, MAX_CUES, MAX_CUES_A_FRAME,
    MAX_DRAW_POINTS, MAX_DRAW_SHAPES, MAX_EVENTS_KEPT, MAX_EVENTS_KEPT_BYTES, MAX_EVENTS_PAGE,
    MAX_EVENTS_PAGE_BYTES, MAX_EXPRESSION_DEPTH, MAX_EXPRESSION_NODES, MAX_FEED_ENTRIES,
    MAX_FEEDS_BYTES, MAX_IMAGE_PIXELS, MAX_IMAGE_SIDE, MAX_KEYS, MAX_LABEL_BYTES, MAX_LAYOUT_DEPTH,
    MAX_LAYOUT_NODES, MAX_LINE_BYTES, MAX_LINKS, MAX_MARKS, MAX_MOMENTS, MAX_NOTE_BYTES, MAX_NOTES,
    MAX_OPEN_PUTS, MAX_PART_IDLE_SECS, MAX_PARTED_BYTES, MAX_PATCH_CHANGES, MAX_SAY_BYTES,
    MAX_SAY_SPANS, MAX_SEARCH_BYTES, MAX_SHAPE_POINTS, MAX_SMALL_LINE_BYTES, MAX_SOCKET_PATH_BYTES,
    MAX_SOUND_SECS, MAX_SOUNDS, MAX_SPANS, MAX_STATE_BYTES, MAX_STATE_NAMES, MAX_STATE_TEXT_BYTES,
    MAX_STORE_BYTES, MAX_TABLE_CELLS, MAX_TABLE_COLUMNS, MAX_TRIGGER_ACTIONS,
    MAX_TRIGGER_SEND_BYTES, MAX_TRIGGER_SENDS, MAX_WAIT_SECS, MAX_WATCH_QUEUE, MAX_WATCHES,
    MAX_WHENS, MAX_WORKING_BYTES, MAX_WORKING_SECS, Node, Note, NoteAdded, NoteList, NoteRemoved,
    PROTOCOL_VERSION, Request, Said, Size, SnapshotSaved, SnapshotTaken, StateRead, StateWritten,
    Status, Watching, WorkingSet, describe, read_call,
};

const PAGE: &str = include_str!("../../../docs/protocol.md");

/// A fenced block of the page: its info string and its lines.
struct Block<'a> {
    language: &'a str,
    lines: Vec<&'a str>,
}

fn blocks(page: &str) -> Vec<Block<'_>> {
    let mut found = Vec::new();
    let mut open: Option<Block> = None;
    for line in page.lines() {
        match (open.take(), line.strip_prefix("```")) {
            (None, Some(language)) => {
                open = Some(Block {
                    language,
                    lines: Vec::new(),
                })
            }
            (Some(block), Some(_)) => found.push(block),
            (Some(mut block), None) => {
                block.lines.push(line);
                open = Some(block);
            }
            (None, None) => {}
        }
    }
    assert!(open.is_none(), "the page ends inside a code block");
    found
}

/// Whether two JSON values say the same, a number written `3` and one written `3.0` alike.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, a)| b.get(key).is_some_and(|b| same(a, b)))
        }
        _ => a == b,
    }
}

/// That `result` reads as a `T` and writes back the same, so that no field on the page is missing, extra or
/// misspelt.
fn fits<T: DeserializeOwned + Serialize>(result: &Value) {
    let typed: T = serde_json::from_value(result.clone()).unwrap_or_else(|error| {
        panic!("{result} is not a {}: {error}", std::any::type_name::<T>())
    });
    let back = serde_json::to_value(&typed).unwrap();
    assert!(same(&back, result), "{result} reads back as {back}");
}

fn check_result(command: &str, result: &Value) {
    match command {
        "status" => fits::<Status>(result),
        "stop" => assert_eq!(result, &Value::Null, "stop answers null"),
        "describe" => check_description(result),
        "board_new" => fits::<BoardCreated>(result),
        "board_apply" => fits::<BoardApplied>(result),
        "board_patch" => fits::<BoardPatched>(result),
        "board_list" => fits::<BoardList>(result),
        "board_get" => fits::<Board>(result),
        "board_remove" => fits::<BoardRemoved>(result),
        "board_show" => fits::<BoardShown>(result),
        "item_put" => fits::<ItemWritten>(result),
        "item_remove" => fits::<ItemRemoved>(result),
        "layout_set" => fits::<LayoutWritten>(result),
        "state_get" => fits::<StateRead>(result),
        "state_set" => fits::<StateWritten>(result),
        "clock" => fits::<ClockRead>(result),
        "content_put" => fits::<ContentKept>(result),
        "content_part" => fits::<ContentPartKept>(result),
        "content_has" => fits::<ContentLacking>(result),
        "content_get" => fits::<ContentRead>(result),
        "snapshot" => fits::<SnapshotTaken>(result),
        "stand_in" => fits::<StateRead>(result),
        "watch" => fits::<Watching>(result),
        "note_add" => fits::<NoteAdded>(result),
        "note_remove" => fits::<NoteRemoved>(result),
        "say" => fits::<Said>(result),
        "working" => fits::<WorkingSet>(result),
        "note_list" => {
            let notes = result["notes"]
                .as_array()
                .unwrap_or_else(|| panic!("{result} has no list of notes"))
                .iter()
                .map(rebuild_note)
                .collect();
            let list = NoteList {
                board: id(&result["board"]),
                notes,
            };
            let back = serde_json::to_value(&list).unwrap();
            assert!(same(&back, result), "{result} is written {back}");
        }
        "events" => {
            let events = result["events"]
                .as_array()
                .unwrap_or_else(|| panic!("{result} has no list of events"))
                .iter()
                .map(rebuild_event)
                .collect();
            let page = EventPage {
                events,
                next: whole(&result["next"]),
                dropped: whole(&result["dropped"]),
            };
            let back = serde_json::to_value(&page).unwrap();
            assert!(same(&back, result), "{result} is written {back}");
        }
        other => panic!("the page shows a result for `{other}`, which has no result type here"),
    }
}

/// That a description on the page fits [`describe::Description`] and says what the crate says: all of the crate's
/// limits, every request of the protocol in its order, and each field, kind, change, type of a value, field of an
/// event and kind of event it shows, of which the page shows a few, as the crate describes it.
fn check_description(result: &Value) {
    fits::<describe::Description>(result);
    let shown: describe::Description = serde_json::from_value(result.clone()).unwrap();
    assert_eq!(shown.protocol, PROTOCOL_VERSION);
    assert_eq!(shown.limits, describe::limits(), "a description's limits");
    // The page shows a canvas that answers every request.
    assert_eq!(
        shown.requests,
        Request::COMMANDS,
        "a description's requests"
    );
    let (item, layout, kinds) = (
        describe::item_fields(),
        describe::layout_fields(),
        describe::kinds(),
    );
    let (apply, changes, values) = (
        describe::apply_fields(),
        describe::change_fields(),
        describe::value_types(),
    );
    let (event, events) = (describe::event_fields(), describe::event_kinds());
    let steps = describe::step_fields();
    let (actions, triggers) = (describe::action_fields(), describe::trigger_fields());
    let operators = describe::operator_fields();
    let (moments, snapshot) = (describe::moment_fields(), describe::snapshot_fields());
    let chimes = describe::chime_fields();
    for (field, of) in shown
        .item
        .iter()
        .map(|field| (field, &item))
        .chain(shown.layout.iter().map(|field| (field, &layout)))
        .chain(shown.apply.iter().map(|field| (field, &apply)))
        .chain(shown.changes.iter().map(|field| (field, &changes)))
        .chain(shown.values.iter().map(|field| (field, &values)))
        .chain(shown.event.iter().map(|field| (field, &event)))
        .chain(shown.steps.iter().map(|field| (field, &steps)))
        .chain(shown.actions.iter().map(|field| (field, &actions)))
        .chain(shown.triggers.iter().map(|field| (field, &triggers)))
        .chain(shown.operators.iter().map(|field| (field, &operators)))
        .chain(shown.moments.iter().map(|field| (field, &moments)))
        .chain(shown.snapshot.iter().map(|field| (field, &snapshot)))
        .chain(shown.chimes.iter().map(|field| (field, &chimes)))
    {
        assert!(
            of.contains(field),
            "{field:?} is not as the crate describes it"
        );
    }
    for kind in &shown.kinds {
        assert!(
            kinds.contains(kind),
            "{kind:?} is not as the crate describes it"
        );
    }
    for kind in &shown.events {
        assert!(
            events.contains(kind),
            "{kind:?} is not as the crate describes it"
        );
    }
    assert!(
        !shown.event.is_empty() && !shown.events.is_empty(),
        "the page shows a field of an event and a kind of event"
    );
    assert!(
        !shown.item.is_empty() && !shown.kinds.is_empty() && !shown.layout.is_empty(),
        "the page shows a field of an item, a kind and a field of a node"
    );
    assert!(
        !shown.apply.is_empty() && !shown.changes.is_empty() && !shown.values.is_empty(),
        "the page shows a field of an apply, a change of a patch and a type of a value"
    );
    assert!(
        !shown.actions.is_empty() && !shown.triggers.is_empty() && !shown.operators.is_empty(),
        "the page shows a key of an action, what runs actions and an operator"
    );
    for name in &shown.key_names {
        assert!(
            describe::description().key_names.contains(name),
            "`{name}` is no key the crate names"
        );
    }
    assert!(!shown.chimes.is_empty(), "the page shows a kind of chime");
    assert!(
        !shown.snapshot.is_empty(),
        "the page shows a field of a snapshot"
    );
    // The page shows a canvas started for tests, which lists the keys of a stand-in's step.
    assert!(
        !shown.steps.is_empty(),
        "the page shows a key of a stand-in's step"
    );
}

/// Events only serialize, so an event on the page is rebuilt from its fields and written back: a key that is
/// missing, extra, misspelt or of the wrong type shows.
fn rebuild_event(event: &Value) -> Event {
    let payload = &event["payload"];
    let what = match event["kind"].as_str() {
        Some("note") => EventKind::Note {
            note: whole(&payload["note"]),
            item: payload.get("item").map(id),
            point: payload.get("point").map(|point| {
                serde_json::from_value(point.clone())
                    .unwrap_or_else(|error| panic!("{event}: {error}"))
            }),
            at: payload.get("at").map(|at| {
                serde_json::from_value(at.clone())
                    .unwrap_or_else(|error| panic!("{event}: {error}"))
            }),
            node: payload.get("node").map(id),
            text: text(&payload["text"]),
        },
        Some("rating") => EventKind::Rating {
            helpful: payload["helpful"]
                .as_bool()
                .unwrap_or_else(|| panic!("{event}: `helpful` is not a boolean")),
            revision: whole(&payload["revision"]),
        },
        Some("chat") => EventKind::Chat {
            item: id(&payload["item"]),
            entry: whole(&payload["entry"]),
            text: text(&payload["text"]),
        },
        Some("press") => EventKind::Press {
            item: id(&payload["item"]),
            label: text(&payload["label"]),
        },
        Some("send") => EventKind::Send {
            link: payload.get("link").map(id),
            what: id(&payload["what"]),
            values: serde_json::from_value(payload["values"].clone())
                .unwrap_or_else(|error| panic!("{event}: {error}")),
            item: payload.get("item").map(id),
            label: payload.get("label").map(text),
            point: payload.get("point").map(|point| {
                serde_json::from_value(point.clone())
                    .unwrap_or_else(|error| panic!("{event}: {error}"))
            }),
            shape: payload.get("shape").map(id),
            node: payload.get("node").map(id),
            normal: payload.get("normal").map(|normal| {
                serde_json::from_value(normal.clone())
                    .unwrap_or_else(|error| panic!("{event}: {error}"))
            }),
            mesh: payload.get("mesh").map(|mesh| text(mesh).into()),
            key: payload.get("key").map(text),
            when: payload.get("when").map(id),
            clock: payload.get("clock").map(id),
            beat: payload.get("beat").map(|beat| {
                beat.as_f64()
                    .unwrap_or_else(|| panic!("{event}: a beat is a number"))
            }),
            at: payload.get("at").map(|at| {
                serde_json::from_value(at.clone())
                    .unwrap_or_else(|error| panic!("{event}: {error}"))
            }),
        },
        Some("restored") => EventKind::Restored {
            from: whole(&payload["from"]),
            revision: whole(&payload["revision"]),
        },
        Some("archived") => EventKind::Archived {},
        Some("removed") => EventKind::Removed {},
        Some("handed") => EventKind::Handed {
            how: serde_json::from_value(payload["how"].clone())
                .unwrap_or_else(|error| panic!("{event}: {error}")),
            what: serde_json::from_value(payload["what"].clone())
                .unwrap_or_else(|error| panic!("{event}: {error}")),
            name: payload.get("name").map(text),
            item: payload.get("item").map(id),
            size: whole(&payload["size"]),
            hash: serde_json::from_value(payload["hash"].clone())
                .unwrap_or_else(|error| panic!("{event}: {error}")),
        },
        _ => panic!("an event of no kind the crate has: {event}"),
    };
    let by = By::ALL
        .into_iter()
        .find(|by| event["by"] == by.name())
        .unwrap_or_else(|| panic!("an event set off by no cause the crate has: {event}"));
    let rebuilt = Event {
        seq: whole(&event["seq"]),
        time: number(&event["time"]),
        session: id(&event["session"]),
        board: id(&event["board"]),
        by,
        what,
    };
    let back = serde_json::to_value(&rebuilt).unwrap();
    assert!(same(&back, event), "{event} is written {back}");
    rebuilt
}

/// Notes only serialize, as events do, so a note on the page is rebuilt from its fields and written back.
fn rebuild_note(note: &Value) -> Note {
    let by = By::ALL
        .into_iter()
        .find(|by| note["by"] == by.name())
        .unwrap_or_else(|| panic!("a note by no one the crate names: {note}"));
    let rebuilt = Note {
        note: whole(&note["note"]),
        by,
        time: number(&note["time"]),
        item: note.get("item").map(id),
        point: note.get("point").map(|point| {
            serde_json::from_value(point.clone()).unwrap_or_else(|error| panic!("{note}: {error}"))
        }),
        at: note.get("at").map(|at| {
            serde_json::from_value(at.clone()).unwrap_or_else(|error| panic!("{note}: {error}"))
        }),
        node: note.get("node").map(id),
        to: note.get("to").map(whole),
        text: text(&note["text"]),
    };
    let back = serde_json::to_value(&rebuilt).unwrap();
    assert!(same(&back, note), "{note} is written {back}");
    rebuilt
}

fn id(value: &Value) -> Id {
    serde_json::from_value(value.clone())
        .unwrap_or_else(|error| panic!("{value} is not an id: {error}"))
}

fn whole(value: &Value) -> u64 {
    value
        .as_u64()
        .unwrap_or_else(|| panic!("{value} is not a whole number"))
}

fn number(value: &Value) -> f64 {
    value
        .as_f64()
        .unwrap_or_else(|| panic!("{value} is not a number"))
}

fn text(value: &Value) -> String {
    value
        .as_str()
        .unwrap_or_else(|| panic!("{value} is not a string"))
        .to_owned()
}

/// The kind of every event the crate has, as the crate writes it.
fn event_kinds() -> Vec<String> {
    let item = Id::new("a").unwrap();
    let every = [
        EventKind::Note {
            note: 1,
            item: None,
            point: None,
            at: None,
            node: None,
            text: String::new(),
        },
        EventKind::Rating {
            helpful: true,
            revision: 1,
        },
        EventKind::Chat {
            item: item.clone(),
            entry: 1,
            text: String::new(),
        },
        EventKind::Press {
            item: item.clone(),
            label: String::new(),
        },
        EventKind::Send {
            link: None,
            what: item,
            values: Default::default(),
            item: None,
            label: None,
            point: None,
            shape: None,
            node: None,
            normal: None,
            mesh: None,
            key: None,
            when: None,
            clock: None,
            beat: None,
            at: None,
        },
        EventKind::Restored {
            from: 1,
            revision: 2,
        },
        EventKind::Archived {},
        EventKind::Removed {},
        EventKind::Handed {
            how: symbios_canvas_protocol::HandedHow::Paste,
            what: symbios_canvas_protocol::HandedWhat::Text,
            name: None,
            item: None,
            size: 1,
            hash: symbios_canvas_protocol::ContentHash::of(b"a"),
        },
    ];
    for kind in &every {
        // No wildcard: a kind added to the crate stops this compiling until the list above has it.
        match kind {
            EventKind::Note { .. }
            | EventKind::Rating { .. }
            | EventKind::Chat { .. }
            | EventKind::Press { .. }
            | EventKind::Send { .. }
            | EventKind::Restored { .. }
            | EventKind::Archived {}
            | EventKind::Removed {}
            | EventKind::Handed { .. } => {}
        }
    }
    every
        .iter()
        .map(|kind| text(&serde_json::to_value(kind).unwrap()["kind"]))
        .collect()
}

/// The rows of the table whose header row starts with `header`, each as its cells.
fn table(header: &str) -> Vec<Vec<String>> {
    let mut lines = PAGE.lines().skip_while(|line| !line.starts_with(header));
    assert!(
        lines.next().is_some(),
        "the page has no table headed `{header}`"
    );
    lines
        .skip(1)
        .take_while(|line| line.starts_with('|'))
        .map(|line| {
            line.trim()
                .trim_matches('|')
                .split('|')
                .map(|cell| cell.trim().to_owned())
                .collect()
        })
        .collect()
}

/// The first cell of every row of the table headed `header`, without its backticks.
fn first_column(header: &str) -> Vec<String> {
    table(header)
        .into_iter()
        .map(|row| row[0].trim_matches('`').to_owned())
        .collect()
}

/// The fields a cell of the page's kinds table names, in its order: each name in backticks that a colon follows, or
/// `, optional`, which marks it optional. Other words in backticks, such as `null`, are not fields.
fn fields_named(cell: &str) -> Vec<(String, bool)> {
    let mut named = Vec::new();
    let mut rest = cell;
    while let Some((_, opened)) = rest.split_once('`') {
        let Some((name, after)) = opened.split_once('`') else {
            break;
        };
        if after.starts_with(':') {
            named.push((name.to_owned(), false));
        } else if after.starts_with(", optional") {
            named.push((name.to_owned(), true));
        }
        rest = after;
    }
    named
}

/// A number as the page writes it: `23,418,200`.
fn thousands(number: impl Display) -> String {
    let digits = number.to_string();
    let mut written = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            written.push(',');
        }
        written.push(digit);
    }
    written
}

#[test]
fn every_example_on_the_page_is_one_the_crate_reads_and_answers_so() {
    let mut shown = BTreeSet::new();
    let mut pairs = 0;
    let mut printed = 0;
    for block in blocks(PAGE) {
        match block.language {
            "json" | "text" => {}
            "json printed" => {
                for line in block.lines {
                    let answer: Answer = serde_json::from_str(line)
                        .unwrap_or_else(|error| panic!("{line}: {error}"));
                    // The results the command line writes itself: a snapshot's file; a look in words, which has a
                    // picture's size and no file (canvas #82); and a board as the document `board apply` takes
                    // (canvas #93), which must read as that call does.
                    if let Answer::Done(result) = answer {
                        if result.get("path").is_some() {
                            fits::<SnapshotSaved>(&result);
                        } else if result.get("width").is_some() {
                            fits::<LookTaken>(&result);
                        } else if result.get("items").is_some() {
                            let mut request = result;
                            request["command"] = json!("board_apply");
                            request["board"] = json!("plan");
                            let call = json!({"protocol": PROTOCOL_VERSION, "session": "s1", "request": request});
                            read_call(&call.to_string())
                                .unwrap_or_else(|failure| panic!("{line}: {failure:?}"));
                        } else {
                            fits::<SnapshotSaved>(&result);
                        }
                    }
                    printed += 1;
                }
                continue;
            }
            _ => continue,
        }
        let mut call = None;
        // Whether the lines go on with a watch's stream: its events, and a last line that may end it.
        let mut watching = false;
        for line in block.lines {
            let Ok(value) = serde_json::from_str::<Value>(line) else {
                assert_ne!(
                    block.language, "json",
                    "a line in a json block is not JSON: {line}"
                );
                continue;
            };
            if value.get("protocol").is_some() {
                watching = false;
                let read = read_call(line);
                if block.language == "json" {
                    let read = read
                        .as_ref()
                        .unwrap_or_else(|failure| panic!("{line}: {failure:?}"));
                    shown.insert(read.request.command());
                }
                call = Some(read);
            } else if value.get("ok").is_some() {
                let answer: Answer =
                    serde_json::from_str(line).unwrap_or_else(|error| panic!("{line}: {error}"));
                if call.is_none() && watching {
                    // A watch's last line, after its events.
                    let Answer::Failed(failure) = &answer else {
                        panic!("a watch ends with a failure, if with a line at all: {line}");
                    };
                    assert_eq!(failure.code, Code::FellBehind, "{line}");
                    watching = false;
                    continue;
                }
                let read = call
                    .take()
                    .unwrap_or_else(|| panic!("an answer with no call above it: {line}"));
                watching = matches!(
                    (&read, &answer),
                    (Ok(read), Answer::Done(_)) if matches!(read.request, Request::Watch { .. })
                );
                pairs += 1;
                match (read, answer) {
                    (Ok(read), Answer::Done(result)) => {
                        check_result(read.request.command(), &result)
                    }
                    // Where the crate decides the failure, the page must show it word for word.
                    (Ok(read), Answer::Failed(failure))
                        if failure.code == Code::SessionRequired =>
                    {
                        assert_eq!(Some(failure), read.require_session().err(), "{line}");
                    }
                    (Ok(_), Answer::Failed(_)) => {}
                    (Err(refused), answer) => assert_eq!(answer, Answer::Failed(refused), "{line}"),
                }
            } else if value.get("seq").is_some() {
                rebuild_event(&value);
            } else {
                let node: Node =
                    serde_json::from_value(value).unwrap_or_else(|error| panic!("{line}: {error}"));
                node.check()
                    .unwrap_or_else(|failure| panic!("{line}: {failure:?}"));
            }
        }
        assert!(
            call.is_none(),
            "a call with no answer below it in a {} block",
            block.language
        );
    }
    assert!(pairs >= Request::COMMANDS.len(), "only {pairs} examples");
    for command in Request::COMMANDS {
        assert!(
            shown.contains(command),
            "the page has no example of `{command}`"
        );
    }
    assert!(
        printed > 0,
        "the page does not show what the command line prints for a snapshot"
    );
}

#[test]
fn the_codes_and_kinds_on_the_page_are_the_crates() {
    let codes: Vec<&str> = Code::ALL.iter().map(|code| code.name()).collect();
    assert_eq!(first_column("| Code |"), codes);
    assert_eq!(first_column("| Kind | Fields |"), Content::KINDS);
    // Each kind's row names the fields the crate describes for it, in its order, and no other, and says which of
    // them are optional.
    for (row, info) in table("| Kind | Fields |").iter().zip(describe::kinds()) {
        let described: Vec<(String, bool)> = info
            .fields
            .iter()
            .map(|field| (field.name.clone(), !field.required))
            .collect();
        assert_eq!(
            fields_named(&row[1]),
            described,
            "the page's `{}` row, as (field, optional)",
            info.kind
        );
    }
    let items = PAGE
        .split_once("## Items")
        .and_then(|(_, after)| after.split_once("| Kind | Fields |"))
        .expect("the page has an Items section with its table of kinds")
        .0;
    for field in describe::item_fields() {
        assert!(
            items.contains(&format!("`{}`", field.name)),
            "the page's Items section does not name an item's `{}`",
            field.name
        );
    }
    assert_eq!(
        first_column("| Kind | Fields in `board_get` |"),
        Content::KINDS
    );
    assert_eq!(first_column("| Kind | Payload |"), event_kinds());
}

#[test]
fn the_page_says_what_a_span_and_a_code_view_take_as_the_crate_reads_them() {
    let section = PAGE
        .split_once("### Styled text and code")
        .and_then(|(_, after)| after.split_once("\n## "))
        .expect("the page has a section on styled text and code")
        .0
        .replace('\n', " ");
    for name in ColorName::ALL {
        assert!(
            section.contains(&format!("`{}`", name.name())),
            "the page does not name the colour `{}`",
            name.name()
        );
    }
    for said in [
        format!("`size` is {MIN_SPAN_SIZE} to {MAX_SPAN_SIZE} times the body size"),
        format!("from 0 to {}", thousands(MAX_LINE_NUMBER)),
        format!("`marks`, at most {MAX_MARKS}"),
        format!("at most {} bytes", thousands(MAX_LABEL_BYTES)),
        format!("on a styled text only, at most {MAX_LINKS}"),
        "never the item's `do`".to_owned(),
        "never in a snapshot, and not while the person picks a spot for a note".to_owned(),
        "such as `content.spans[4].link`".to_owned(),
    ] {
        assert!(section.contains(&said), "the page does not say {said:?}");
    }
    // Every field a span reads is named there, as serde lists them when it meets one it does not know.
    let error = serde_json::from_value::<Span>(serde_json::json!({"text": "", "undescribed": 1}))
        .unwrap_err()
        .to_string();
    let (_, listed) = error
        .split_once("expected one of ")
        .expect("serde lists a span's fields");
    for field in listed.split(", ") {
        let field = field.trim().trim_matches('`');
        assert!(
            section.contains(&format!("`{field}`")) || section.contains(&format!("\"{field}\"")),
            "{field}"
        );
    }
}

#[test]
fn the_page_says_what_a_drawing_takes_as_the_crate_reads_it() {
    let section = PAGE
        .split_once("### Drawings")
        .and_then(|(_, after)| after.split_once("\n## "))
        .expect("the page has a section on drawings")
        .0
        .replace('\n', " ");
    // Each geometry and each field a shape reads, each named where it is said what it takes.
    for field in SHAPE_FIELDS {
        assert!(
            section.contains(&format!("`{field}`")),
            "the page does not name a shape's `{field}`"
        );
    }
    for geometry in GEOMETRIES {
        assert!(
            section.contains(&format!("- `{geometry}`:")),
            "the page does not say what a `{geometry}` takes"
        );
    }
    for said in [
        format!("{TEXT_SIZE} when not given"),
        format!("Groups go at most {MAX_GROUP_DEPTH} deep"),
        format!("at most {} shapes", thousands(MAX_DRAW_SHAPES)),
        format!("and {} points", thousands(MAX_DRAW_POINTS)),
        format!("more than {} points", thousands(MAX_SHAPE_POINTS)),
        format!("of at most {} bytes", thousands(MAX_LABEL_BYTES)),
        "rounded to 0.001".to_owned(),
        "such as `items[2].content.shapes[4].group[1].fill`".to_owned(),
    ] {
        assert!(section.contains(&said), "the page does not say {said:?}");
    }
    // Its examples are a chord box and a circle of fifths, whose shapes with ids a click names.
    let examples: Vec<Value> = PAGE
        .split_once("### Drawings")
        .unwrap()
        .1
        .lines()
        .filter(|line| {
            line.contains(r#""command": "item_put""#) && line.contains(r#""kind": "draw""#)
        })
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let ids = |example: &Value| -> Vec<String> {
        let mut ids = Vec::new();
        let mut shapes: Vec<&Value> = example["request"]["item"]["content"]["shapes"]
            .as_array()
            .unwrap()
            .iter()
            .collect();
        while let Some(shape) = shapes.pop() {
            if let Some(id) = shape["id"].as_str() {
                ids.push(id.to_owned());
            }
            if let Some(group) = shape["group"].as_array() {
                shapes.extend(group);
            }
        }
        ids
    };
    assert_eq!(examples.len(), 2, "a chord box and a circle of fifths");
    assert_eq!(ids(&examples[0]).len(), 3, "the chord box's dots");
    assert_eq!(ids(&examples[1]).len(), 12, "the circle of fifths' bands");
}

#[test]
fn the_page_says_what_a_scenes_nodes_take_as_the_crate_reads_them() {
    let section = PAGE
        .split_once("### 3D views")
        .and_then(|(_, after)| after.split_once("\n## "))
        .expect("the page has a section on 3D views")
        .0
        .replace('\n', " ");
    for field in NODE_FIELDS {
        assert!(
            section.contains(&format!("`{field}`")),
            "the page does not name a node's `{field}`"
        );
    }
    for geometry in NODE_GEOMETRIES {
        assert!(
            section.contains(&format!("- `{geometry}`:")),
            "the page does not say what a `{geometry}` takes"
        );
    }
    assert_eq!(GROUND_REACH, 4.0, "the page says four times");
    for said in [
        format!("Groups go at most {MAX_GROUP_DEPTH} deep"),
        format!("in metres, {LAMP_RANGE} when not given"),
        format!("above 0 to 90, {SPOT_ANGLE} when not given"),
        format!("from yaw {SUN_YAW} and {SUN_ELEVATION} degrees up"),
        "four times their radius".to_owned(),
        format!(
            "at most {MAX_SCENE_SUNS} suns and {MAX_SCENE_LAMPS} point and spot lights, and a board at most \
             {MAX_BOARD_SCENES} scenes"
        ),
        "such as `items[1].content.nodes[3].range`".to_owned(),
        "`tonemapping` true".to_owned(),
        r#"`true` loads them casting no shadows, and `{"shadows": true}` casting shadows"#
            .to_owned(),
        "and so does a model node whose lights load and whose model holds one".to_owned(),
        format!(
            "channels and samplers are at most {} each, all its animations together",
            thousands(MAX_MODEL_CHANNELS)
        ),
        format!(
            "at most {MAX_MORPH_TARGETS} morph targets, each with positions, of at most {} vertices",
            thousands(MAX_MORPH_VERTICES)
        ),
        format!(
            "take at most {} MiB, 48 bytes a vertex a target",
            MAX_MODEL_MORPH / (1024 * 1024)
        ),
    ] {
        assert!(section.contains(&said), "the page does not say {said:?}");
    }
}

#[test]
fn the_limits_on_the_page_are_the_crates() {
    let mib = |bytes: usize| format!("{} MiB", bytes / (1024 * 1024));
    let gib = |bytes: u64| format!("{} GiB", bytes / (1024 * 1024 * 1024));
    let expected = [
        ("One piece of content in one call", mib(MAX_CONTENT_BYTES)),
        (
            "A content put in parts",
            mib(usize::try_from(MAX_PARTED_BYTES).unwrap()),
        ),
        ("Puts in parts under way at once", thousands(MAX_OPEN_PUTS)),
        (
            "How long a put in parts waits for its next part",
            format!("{MAX_PART_IDLE_SECS} seconds"),
        ),
        ("A table's columns", thousands(MAX_TABLE_COLUMNS)),
        ("A table's cells", thousands(MAX_TABLE_CELLS)),
        ("A styled text's spans", thousands(MAX_SPANS)),
        ("A code view's lines", thousands(MAX_CODE_LINES)),
        ("A drawing's shapes", thousands(MAX_DRAW_SHAPES)),
        (
            "A drawing's points",
            format!(
                "{} a shape, and {} an item",
                thousands(MAX_SHAPE_POINTS),
                thousands(MAX_DRAW_POINTS)
            ),
        ),
        ("A drawing's groups", format!("{MAX_GROUP_DEPTH} deep")),
        ("A scene's nodes", thousands(MAX_SCENE_NODES)),
        ("A scene's groups", format!("{MAX_GROUP_DEPTH} deep")),
        ("A scene's distinct models", thousands(MAX_SCENE_MODELS)),
        (
            "A scene's lights",
            format!("{MAX_SCENE_SUNS} suns, and {MAX_SCENE_LAMPS} point and spot lights"),
        ),
        ("A board's scenes", thousands(MAX_BOARD_SCENES)),
        ("A model's triangles", thousands(MAX_MODEL_TRIANGLES)),
        ("A model's lists", {
            // One number for the nodes, the meshes and the primitives, as the page gives them.
            const {
                assert!(
                    MAX_MODEL_ENTITIES == MAX_MODEL_MESHES
                        && MAX_MODEL_MESHES == MAX_MODEL_PRIMITIVES
                );
            }
            format!(
                "{MAX_MODEL_SCENES}; {} each; {}; {} each; {}; {} each",
                thousands(MAX_MODEL_MESHES),
                thousands(MAX_MODEL_MATERIALS),
                thousands(MAX_MODEL_ACCESSORS),
                thousands(MAX_MODEL_LIST),
                thousands(MAX_MODEL_CHANNELS)
            )
        }),
        (
            "A model's nodes",
            format!("{} entities", thousands(MAX_MODEL_ENTITIES)),
        ),
        ("A scene's node's scale", {
            assert_eq!((MIN_SCENE_SCALE, MAX_SCENE_SCALE), (1e-6, 1e6));
            "0.000001 to 1,000,000 in magnitude, a negative one too".to_owned()
        }),
        (
            "A scene's triangles drawn",
            format!(
                "{} a scene, and {} a board",
                thousands(MAX_SCENE_TRIANGLES),
                thousands(MAX_BOARD_TRIANGLES)
            ),
        ),
        (
            "A scene's point and spot lights that cast shadows",
            format!("{MAX_SCENE_SHADOWED_LAMPS} a scene, and {MAX_BOARD_SHADOWED_LAMPS} a board"),
        ),
        ("A model's accessors", gib(MAX_MODEL_DECODED)),
        (
            "A model's morph targets",
            format!(
                "{MAX_MORPH_TARGETS} a primitive, {} vertices, and {} MiB",
                thousands(MAX_MORPH_VERTICES),
                MAX_MODEL_MORPH / (1024 * 1024)
            ),
        ),
        (
            "A board's models",
            format!(
                "{}, and {} pixels",
                gib(MAX_BOARD_DECODED),
                thousands(MAX_BOARD_PIXELS)
            ),
        ),
        (
            "An image",
            format!(
                "{} pixels a side, {} pixels in all",
                thousands(usize::try_from(MAX_IMAGE_SIDE).unwrap()),
                thousands(usize::try_from(MAX_IMAGE_PIXELS).unwrap())
            ),
        ),
        (
            "A title, a caption",
            format!("{} bytes", thousands(MAX_LABEL_BYTES)),
        ),
        ("An image's marks", thousands(MAX_MARKS)),
        ("A board's marks", thousands(MAX_BOARD_MARKS)),
        ("A board's items", thousands(MAX_BOARD_ITEMS)),
        ("A layout's nodes", thousands(MAX_LAYOUT_NODES)),
        ("A layout's depth", thousands(MAX_LAYOUT_DEPTH)),
        (
            "The size of a `pages` node's page",
            format!(
                "{} to {} points a side",
                Node::LEAST_PAGE_POINTS,
                thousands(Node::MOST_PAGE_POINTS)
            ),
        ),
        ("A patch's changes", thousands(MAX_PATCH_CHANGES)),
        ("A list of actions", thousands(MAX_ACTIONS)),
        ("The values one action names", thousands(MAX_ACTION_NAMES)),
        ("A board's keys", thousands(MAX_KEYS)),
        ("A board's `when`s", thousands(MAX_WHENS)),
        ("An expression's nodes", thousands(MAX_EXPRESSION_NODES)),
        ("An expression's depth", thousands(MAX_EXPRESSION_DEPTH)),
        (
            "A board's expressions",
            thousands(MAX_BOARD_EXPRESSION_NODES),
        ),
        (
            "The actions one trigger runs",
            thousands(MAX_TRIGGER_ACTIONS),
        ),
        (
            "The `send` events one trigger records",
            format!(
                "{}, and {} of JSON",
                thousands(MAX_TRIGGER_SENDS),
                mib(MAX_TRIGGER_SEND_BYTES)
            ),
        ),
        ("A board's state", thousands(MAX_STATE_NAMES)),
        (
            "A text value of a board's state",
            format!("{} bytes", thousands(MAX_STATE_TEXT_BYTES)),
        ),
        (
            "The text of a board's state",
            format!("{} bytes", thousands(MAX_STATE_BYTES)),
        ),
        ("A board's clocks", thousands(MAX_CLOCKS)),
        ("A clock's cues", thousands(MAX_CUES)),
        (
            "The cues one clock runs in a frame",
            thousands(MAX_CUES_A_FRAME),
        ),
        (
            "A clock's tempo",
            format!("{MIN_TEMPO} to {}", thousands(MAX_TEMPO)),
        ),
        (
            "A position in beats",
            format!("{} either side of 0", thousands(MAX_BEATS)),
        ),
        ("A board's tracks", thousands(MAX_TRACKS)),
        (
            "A track's keys",
            format!(
                "{} a track, and {} a board",
                thousands(MAX_TRACK_KEYS),
                thousands(MAX_BOARD_TRACK_KEYS)
            ),
        ),
        ("A board's transitions", thousands(MAX_TRANSITIONS)),
        (
            "A transition's time",
            format!("{MAX_TRANSITION_SECS} seconds"),
        ),
        ("Sounds at once in the canvas", thousands(MAX_SOUNDS)),
        (
            "A sound's file: how long it plays once",
            format!("{} seconds", thousands(MAX_SOUND_SECS)),
        ),
        (
            "A tone",
            format!(
                "{MIN_TONE_HZ} to {} Hz, {MIN_TONE_SECS} to {MAX_TONE_SECS} seconds",
                thousands(MAX_TONE_HZ)
            ),
        ),
        (
            "An `item_put`, `content_put`, `content_part`, `board_apply`, `board_patch` or `state_set` line",
            format!("{} bytes", thousands(MAX_LINE_BYTES)),
        ),
        (
            "The line of any other call",
            format!("{} bytes", thousands(MAX_SMALL_LINE_BYTES)),
        ),
        ("An id", format!("{} bytes", Id::MAX_LEN)),
        (
            "A snapshot's side",
            format!("{} to {} pixels", Size::MIN, thousands(Size::MAX)),
        ),
        ("A snapshot's PNG", mib(MAX_CONTENT_BYTES)),
        (
            "A snapshot's moments",
            format!("{MAX_MOMENTS}, and {} pixels a side", thousands(Size::MAX)),
        ),
        ("Everything the canvas's store keeps", gib(MAX_STORE_BYTES)),
        (
            "How long `events` waits",
            format!("{MAX_WAIT_SECS} seconds"),
        ),
        (
            "How long the canvas takes to answer",
            format!("{MAX_ANSWER_SECS} seconds"),
        ),
        (
            "The events the canvas keeps of a session",
            format!(
                "{}, and {}",
                thousands(MAX_EVENTS_KEPT),
                mib(MAX_EVENTS_KEPT_BYTES)
            ),
        ),
        (
            "An `events` page",
            format!(
                "{} events, and {} of JSON",
                thousands(MAX_EVENTS_PAGE),
                mib(MAX_EVENTS_PAGE_BYTES)
            ),
        ),
        (
            "A watcher's queue",
            format!("{} events", thousands(MAX_WATCH_QUEUE)),
        ),
        ("Watches open at once", thousands(MAX_WATCHES)),
        ("A board's notes", thousands(MAX_NOTES)),
        (
            "A note's text",
            format!("{} bytes", thousands(MAX_NOTE_BYTES)),
        ),
        ("A feed's entries", thousands(MAX_FEED_ENTRIES)),
        ("A board's entries over all its feeds", mib(MAX_FEEDS_BYTES)),
        (
            "A `say`",
            format!(
                "{} spans, and {} bytes of words",
                thousands(MAX_SAY_SPANS),
                thousands(MAX_SAY_BYTES)
            ),
        ),
        (
            "A `working` line",
            format!(
                "{MAX_WORKING_BYTES} bytes of words, and {} seconds",
                thousands(MAX_WORKING_SECS)
            ),
        ),
        (
            "A `board_list`'s `search`",
            format!("{} bytes", thousands(MAX_SEARCH_BYTES)),
        ),
        (
            "A line the person sends in a feed",
            format!("{} bytes", thousands(MAX_CHAT_LINE_BYTES)),
        ),
        (
            "The socket's path",
            format!("{MAX_SOCKET_PATH_BYTES} bytes"),
        ),
    ];
    let rows = table("| Limit |");
    assert_eq!(
        rows.len(),
        expected.len(),
        "the limits table has a row this test does not check"
    );
    for (label, value) in expected {
        let row = rows
            .iter()
            .find(|row| row[0].starts_with(label))
            .unwrap_or_else(|| panic!("the limits table has no row `{label}`"));
        assert_eq!(row[1], value, "{label}");
    }
    assert_eq!(thousands(1_000), "1,000");
    assert_eq!(thousands(64), "64");
}
