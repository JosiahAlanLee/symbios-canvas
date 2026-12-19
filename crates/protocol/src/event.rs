//! Events: what happened on a board that its session's agent should hear about, as the canvas tells it.

use serde::{Deserialize, Serialize};

use crate::{ContentHash, Id, State};

/// Something that happened on a board, numbered: what `events` answers.
///
/// ```json
/// {"seq": 42, "time": 1765400000.125, "session": "s1", "board": "song", "by": "person",
///  "kind": "press", "payload": {"item": "play", "label": "Play"}}
/// ```
///
/// Only the canvas writes events, from what happens in its window. The type serializes and never deserializes, so
/// no request can carry one, and no client can make up something the person did: a request type holding an event
/// would not compile. The app keeps its log on disk in a form of its own that it reads back, so this one stays out
/// of reach of anything that reads.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Event {
    /// The event's number in its session's log: increasing from 1 over the log's whole life, across restarts.
    pub seq: u64,
    /// When it happened, in seconds since the Unix epoch, to the millisecond.
    pub time: f64,
    /// The session whose board it happened on.
    pub session: Id,
    /// The board.
    pub board: Id,
    /// What set it off ([`By`]): only an event `by` the person is the person's.
    pub by: By,
    /// What happened: its `kind`, and the kind's `payload`.
    #[serde(flatten)]
    pub what: EventKind,
}

/// What set an event off, as an event says it in `by`, or who wrote a note ([`Note`](crate::Note)). Only
/// [`By::Person`] is the person's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum By {
    /// The person, in the canvas's window.
    Person,
    /// The stand-in, which a canvas started for tests takes in the person's place (`stand_in`).
    StandIn,
    /// An agent's request: a `state_set` that changed a value a `when` of the board follows, whose actions sent the
    /// event; or, for a note, the agent of the board's session, which wrote it with `note_add`. An agent's note is no
    /// event.
    Agent,
    /// Since 0.1.0 (canvas #49): a clock of the board, whose cue ran the actions that sent the event, or changed a
    /// value a `when` of the board follows. A clock writes no note.
    Clock,
}

impl By {
    /// Every cause this build names, in its order.
    pub const ALL: [Self; 4] = [Self::Person, Self::StandIn, Self::Agent, Self::Clock];

    /// Its name, as an event carries it in `by`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Person => "person",
            Self::StandIn => "stand_in",
            Self::Agent => "agent",
            Self::Clock => "clock",
        }
    }
}

/// Where a click that ran a `send` fell on what it clicked, as the event's `point` says it: a pixel of an image, a
/// spot of a drawing in its own units, or a point of a 3D view's scene in its metres.
///
/// It reads back as well as it writes, as the canvas keeps its events in a log of its own: a pixel is two whole
/// numbers, a drawing's spot two numbers written with a point, and a scene's point three numbers, so that each reads
/// back as what it was.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Point {
    /// `[x, y]`, the pixel of the stored image a click on an image item fell on, from its top left, each a whole number
    /// from 0 to the image's width or height less 1.
    Pixel([u32; 2]),
    /// `[x, y]`, the spot of a drawing a click on a drawing item fell on, in the drawing's own units, each rounded to
    /// 0.001 (canvas #48).
    Units([f64; 2]),
    /// `[x, y, z]`, where a click on a scene item fell on the surface it hit, in the scene's metres, each rounded to
    /// 0.001 (canvas #23).
    Scene([f64; 3]),
}

impl From<[u32; 2]> for Point {
    fn from(pixel: [u32; 2]) -> Self {
        Self::Pixel(pixel)
    }
}

/// How the person handed a content over, as a `handed` event says it in `how` (canvas #81).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandedHow {
    /// With Ctrl+V on the board: what the clipboard held.
    Paste,
    /// Dropped on the board from another window.
    Drop,
}

/// What a content the person handed over is, as a `handed` event says it in `what` (canvas #81).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandedWhat {
    /// A text, in UTF-8, as the clipboard gave it.
    Text,
    /// A picture, the PNG file the clipboard gave for it.
    Image,
    /// A file of the person's disk, its bytes as they are, with its `name`.
    File,
}

/// What happened, by `kind`, with the kind's `payload`. The canvas of this build sends every kind: `press`, `send`,
/// `note`, `rating`, `chat`, `restored`, `archived`, `removed` and `handed`. A question the agent puts with `canvas ask` is a board like any other, and its answer
/// a `send`; a line of the person's in a feed's field is a `chat`, of its own, never an answer.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
pub enum EventKind {
    /// The person wrote a note ([`Note`](crate::Note)): on the board, on an item, or at a pixel of an image item. It is
    /// recorded once the note is kept. An agent's own note is no event, and neither is a note removed.
    Note {
        /// The note's number on its board, as `note_list` gives it, and a note that answers it gives as `to`.
        note: u64,
        /// The item it is on; on the board when not given.
        #[serde(skip_serializing_if = "Option::is_none")]
        item: Option<Id>,
        /// With `item`, an image: the pixel it is at, `[x, y]` in the stored image's own pixels from its top left, as a
        /// `send`'s `point` gives one, however the image is drawn.
        #[serde(skip_serializing_if = "Option::is_none")]
        point: Option<[u32; 2]>,
        /// Since 0.1.0 (canvas #23): with `item`, a scene, the point it is at, `[x, y, z]`, in the space of `node`, or
        /// in the scene's own space without one.
        #[serde(skip_serializing_if = "Option::is_none")]
        at: Option<[f64; 3]>,
        /// Since 0.1.0 (canvas #23): with `at`, the node of the scene whose space `at` is in, by its id.
        #[serde(skip_serializing_if = "Option::is_none")]
        node: Option<Id>,
        /// What the person wrote.
        text: String,
    },
    /// The person rated the board: pressed "Helpful" or "Not helpful" in the tab bar of the canvas's window, beside
    /// the board's notes. It is recorded once per pick: pressing the pick that shows again records nothing, and
    /// pressing the other one records the change. The pick holds for the board's revision it was made at, and only in
    /// the window's memory: a new revision or a restart of the canvas shows the board unrated again.
    Rating {
        /// Whether the person found the board helpful.
        helpful: bool,
        /// The board's revision the person rated.
        revision: u64,
    },
    /// The person wrote a line in a feed's field and sent it, with Enter or the Send button (canvas #45): the line is
    /// the feed's entry `entry` by the person, and reaches the session of the feed's board alone. Only that field makes
    /// one: no request, document, control, action or `when` can, and a blank line is not sent.
    Chat {
        /// The feed.
        item: Id,
        /// The entry the line became, by its number in the feed.
        entry: u64,
        /// The line, as the person wrote it, a line end in it a space: at most
        /// [`MAX_CHAT_LINE_BYTES`](crate::MAX_CHAT_LINE_BYTES) bytes, not blank.
        text: String,
    },
    /// Since 0.1.0 (canvas #32): the person restored an earlier revision of the board from its history in the canvas's
    /// window: the board is that revision's document again, as its new revision `revision`, the values of its state
    /// kept as a `board_apply` keeps them. It is the one change of what a board is that the person makes: read the
    /// board again before changing it.
    Restored {
        /// The revision restored.
        from: u64,
        /// The board's new revision, which holds it.
        revision: u64,
    },
    /// Since 0.1.0 (canvas #33): the person archived the board: it is kept, with no tab in the window, until the person
    /// brings it back or a `board_show` does. A board archived for being left unused, after the time the person set,
    /// makes none.
    Archived {},
    /// Since 0.1.0 (canvas #33): the person deleted the board in the canvas's window, with every revision of it, its
    /// values, its notes and its feeds, as a `board_remove` does. A board of its id made anew starts empty.
    Removed {},
    /// Since 0.1.0 (canvas #81): the person handed the agent a content on the board: pasted what the clipboard held,
    /// with Ctrl+V while no field had the keyboard, or dropped a file on the board, where the window system tells
    /// the canvas's window of a drop. The canvas kept it in its store as it came, without opening it, and
    /// `content_get` reads it back by `hash`. Several files handed over at once are an event each, in their order.
    /// Nothing of the board changes: neither its document nor its values. The store keeps the content while the
    /// session's log keeps the event, and as long as a board names it, as an item may once the agent puts one that
    /// does.
    Handed {
        /// How it came ([`HandedHow`]).
        how: HandedHow,
        /// What it is ([`HandedWhat`]).
        what: HandedWhat,
        /// A file's name, without its directory, as the person's disk has it, bytes that are no UTF-8 replaced; none
        /// for a text and an image.
        #[serde(skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// The item the pointer was over, when it was over one that the window draws; none beside every item, and
        /// when the window was not told where the pointer is, as for most drops.
        #[serde(skip_serializing_if = "Option::is_none")]
        item: Option<Id>,
        /// The content's length in bytes.
        size: u64,
        /// The content's hash, by which `content_get` reads it and an item may name it.
        hash: ContentHash,
    },
    /// A button was pressed: each press is one, as a button is how the person tells the agent something. Its
    /// count goes up in the board's state as well. A button whose item has `do` runs its actions in its place.
    Press {
        /// The button's item.
        item: Id,
        /// The button's label as it was drawn: its live `label`'s when it has one, or as the board's document gives it.
        label: String,
    },
    /// A `send` action ran ([`Action::Send`](crate::Action::Send)), with the values it names as they stood after the
    /// actions before it, and what ran it: an item, a key, a value's change or a clock's cue, one of `item`, `key`,
    /// `when` and `clock`.
    Send {
        /// What the board calls it, as the action gives it.
        what: Id,
        /// The values it names, each with its value then; empty when it names none.
        values: State,
        /// The item whose `do` ran it, as the person pressed, clicked or sent from it.
        #[serde(skip_serializing_if = "Option::is_none")]
        item: Option<Id>,
        /// The words the person saw on that item: a button's or a field's label, or a text's, a Markdown's, an image's
        /// or a table's title, or the words of the span of a link clicked, cut to
        /// [`MAX_LABEL_BYTES`](crate::MAX_LABEL_BYTES); none when it shows none.
        #[serde(skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        /// Where the click on an image, a drawing or a scene that ran it fell ([`Point`]): on an image, `[x, y]` in the
        /// stored image's own pixels from its top left, each a whole number from 0 to the image's width or height less
        /// 1, however the image is drawn scaled; on a drawing, `[x, y]` in the drawing's own units, rounded to 0.001;
        /// on a scene, since 0.1.0, `[x, y, z]` on the surface the click hit, in the scene's metres, rounded to 0.001.
        /// None for a click on the item beside the image, the drawing or the scene, such as on its title or its
        /// caption, for a click on a scene that hit nothing, and for anything but such a click.
        #[serde(skip_serializing_if = "Option::is_none")]
        point: Option<Point>,
        /// Since 0.1.0: the id of the shape a click on a drawing fell on, the topmost shape with an id under the
        /// click's press, its stroke or its fill counted, a shape without one counting as its innermost group with
        /// one. None for a click on a drawing beside every such shape, and for anything but a click on a drawing.
        #[serde(skip_serializing_if = "Option::is_none")]
        shape: Option<Id>,
        /// Since 0.1.0 (canvas #23): the id of the node a click on a scene hit, the innermost node with an id round the
        /// surface hit, a solid or a model itself or a group round it, with `at`. None for a click on the ground, on
        /// a surface no node with an id holds, or on nothing, and for anything but a click on a scene.
        #[serde(skip_serializing_if = "Option::is_none")]
        node: Option<Id>,
        /// Since 0.1.0 (canvas #23): with `node`, `[x, y, z]`, the point the click hit in the node's own space, its
        /// `move`, `turn` and `scale` undone, each rounded to 0.001, as a note's `at` takes it; boxed, as an event is
        /// kept small. Only ever a point: a clock's beat is `beat`.
        #[serde(skip_serializing_if = "Option::is_none")]
        at: Option<Box<[f64; 3]>>,
        /// Since 0.1.0 (canvas #23): with `point`, a scene's, the normal of the surface the click hit, facing the
        /// camera, in the scene's space, of length 1, each rounded to 0.001; boxed, as an event is kept small.
        #[serde(skip_serializing_if = "Option::is_none")]
        normal: Option<Box<[f64; 3]>>,
        /// Since 0.1.0 (canvas #23): with `point`, a scene's, the name of the glTF mesh the click hit, when a model's
        /// mesh was hit and its file names it; a boxed string, as an event is kept small.
        #[serde(skip_serializing_if = "Option::is_none")]
        mesh: Option<Box<str>>,
        /// The link of a styled text whose actions ran it, as the person clicked a span that names it, in place of the
        /// item's `do`: the link's name, with `item`, and the span's words as `label`. None for anything but a click on
        /// a link.
        #[serde(skip_serializing_if = "Option::is_none")]
        link: Option<Id>,
        /// The key whose actions ran it, as the document binds it, such as `Ctrl+S`.
        #[serde(skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        /// The value whose change a `when` follows, whose actions ran it.
        #[serde(skip_serializing_if = "Option::is_none")]
        when: Option<Id>,
        /// Since 0.1.0 (canvas #49): the clock whose cue ran it, with `beat`; the event says `by` `clock`.
        #[serde(skip_serializing_if = "Option::is_none")]
        clock: Option<Id>,
        /// Since 0.1.0 (canvas #49): with `clock`, the beat of the cue that ran it, the cue's `at` or the position of
        /// an `every` it passed, written as a whole number when it is one.
        #[serde(
            skip_serializing_if = "Option::is_none",
            serialize_with = "crate::control::write_some_number"
        )]
        beat: Option<f64>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(seq: u64, what: EventKind) -> Event {
        Event {
            seq,
            time: 1_765_400_000.125,
            session: Id::new("s1").unwrap(),
            board: Id::new("plan").unwrap(),
            by: By::Person,
            what,
        }
    }

    fn item(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    #[test]
    fn an_event_is_flat_with_its_kind_and_payload() {
        let head = |seq: u64| json!({ "seq": seq, "time": 1_765_400_000.125, "session": "s1", "board": "plan", "by": "person" });
        for (seq, what, kind, payload) in [
            (
                3,
                EventKind::Note {
                    note: 1,
                    item: None,
                    point: None,
                    at: None,
                    node: None,
                    text: "Less shine, please.".into(),
                },
                "note",
                json!({ "note": 1, "text": "Less shine, please." }),
            ),
            (
                3,
                EventKind::Note {
                    note: 2,
                    item: Some(item("photo")),
                    point: None,
                    at: None,
                    node: None,
                    text: "Less shine, please.".into(),
                },
                "note",
                json!({ "note": 2, "item": "photo", "text": "Less shine, please." }),
            ),
            (
                3,
                EventKind::Note {
                    note: 7,
                    item: Some(item("photo")),
                    point: Some([240, 160]),
                    at: None,
                    node: None,
                    text: "Here.".into(),
                },
                "note",
                json!({ "note": 7, "item": "photo", "point": [240, 160], "text": "Here." }),
            ),
            (
                4,
                EventKind::Rating {
                    helpful: true,
                    revision: 3,
                },
                "rating",
                json!({ "helpful": true, "revision": 3 }),
            ),
            (
                5,
                EventKind::Handed {
                    how: HandedHow::Paste,
                    what: HandedWhat::Image,
                    name: None,
                    item: None,
                    size: 48_211,
                    hash: crate::ContentHash::of(b"a screenshot"),
                },
                "handed",
                json!({ "how": "paste", "what": "image", "size": 48_211,
                        "hash": crate::ContentHash::of(b"a screenshot") }),
            ),
            (
                6,
                EventKind::Handed {
                    how: HandedHow::Drop,
                    what: HandedWhat::File,
                    name: Some("riff.ogg".into()),
                    item: Some(item("song")),
                    size: 3,
                    hash: crate::ContentHash::of(b"ogg"),
                },
                "handed",
                json!({ "how": "drop", "what": "file", "name": "riff.ogg", "item": "song", "size": 3,
                        "hash": crate::ContentHash::of(b"ogg") }),
            ),
            (
                4,
                EventKind::Rating {
                    helpful: false,
                    revision: 12,
                },
                "rating",
                json!({ "helpful": false, "revision": 12 }),
            ),
            (
                5,
                EventKind::Chat {
                    item: item("chat"),
                    entry: 4,
                    text: "Yes, go ahead.".into(),
                },
                "chat",
                json!({ "item": "chat", "entry": 4, "text": "Yes, go ahead." }),
            ),
            (
                6,
                EventKind::Restored {
                    from: 4,
                    revision: 9,
                },
                "restored",
                json!({ "from": 4, "revision": 9 }),
            ),
            (7, EventKind::Archived {}, "archived", json!({})),
            (8, EventKind::Removed {}, "removed", json!({})),
            (
                5,
                EventKind::Press {
                    item: item("play"),
                    label: "Play".into(),
                },
                "press",
                json!({ "item": "play", "label": "Play" }),
            ),
            (
                6,
                EventKind::Send {
                    what: item("note"),
                    values: State::from([(item("text"), crate::StateValue::Text("hi".into()))]),
                    item: Some(item("box")),
                    label: Some("Note".into()),
                    point: None,
                    shape: None,
                    node: None,
                    normal: None,
                    mesh: None,
                    link: None,
                    key: None,
                    when: None,
                    clock: None,
                    beat: None,
                    at: None,
                },
                "send",
                json!({ "what": "note", "values": {"text": "hi"}, "item": "box", "label": "Note" }),
            ),
            (
                7,
                EventKind::Send {
                    what: item("next"),
                    values: State::new(),
                    item: None,
                    label: None,
                    point: None,
                    shape: None,
                    node: None,
                    normal: None,
                    mesh: None,
                    link: None,
                    key: Some("Ctrl+N".into()),
                    when: None,
                    clock: None,
                    beat: None,
                    at: None,
                },
                "send",
                json!({ "what": "next", "values": {}, "key": "Ctrl+N" }),
            ),
            (
                8,
                EventKind::Send {
                    what: item("picked"),
                    values: State::from([(item("picked"), crate::StateValue::Text("b".into()))]),
                    item: Some(item("b")),
                    label: Some("Bridge".into()),
                    point: Some(Point::Pixel([412, 96])),
                    shape: None,
                    node: None,
                    normal: None,
                    mesh: None,
                    link: None,
                    key: None,
                    when: None,
                    clock: None,
                    beat: None,
                    at: None,
                },
                "send",
                json!({
                    "what": "picked",
                    "values": {"picked": "b"},
                    "item": "b",
                    "label": "Bridge",
                    "point": [412, 96]
                }),
            ),
            (
                9,
                EventKind::Send {
                    what: item("open"),
                    values: State::new(),
                    item: Some(item("intro")),
                    label: Some("the plan".into()),
                    point: None,
                    shape: None,
                    node: None,
                    normal: None,
                    mesh: None,
                    link: Some(item("open-plan")),
                    key: None,
                    when: None,
                    clock: None,
                    beat: None,
                    at: None,
                },
                "send",
                json!({
                    "what": "open",
                    "values": {},
                    "item": "intro",
                    "label": "the plan",
                    "link": "open-plan"
                }),
            ),
            (
                10,
                EventKind::Send {
                    what: item("picked"),
                    values: State::new(),
                    item: Some(item("chord")),
                    label: None,
                    point: Some(Point::Units([12.5, 40.0])),
                    shape: Some(item("root")),
                    node: None,
                    normal: None,
                    mesh: None,
                    link: None,
                    key: None,
                    when: None,
                    clock: None,
                    beat: None,
                    at: None,
                },
                "send",
                json!({"what": "picked", "values": {}, "item": "chord", "point": [12.5, 40.0], "shape": "root"}),
            ),
            (
                11,
                EventKind::Send {
                    what: item("beat"),
                    values: State::new(),
                    item: None,
                    label: None,
                    point: None,
                    shape: None,
                    node: None,
                    normal: None,
                    mesh: None,
                    link: None,
                    key: None,
                    when: None,
                    clock: Some(item("song")),
                    beat: Some(4.0),
                    at: None,
                },
                "send",
                json!({"what": "beat", "values": {}, "clock": "song", "beat": 4}),
            ),
            (
                12,
                EventKind::Send {
                    what: item("spot"),
                    values: State::new(),
                    item: Some(item("chair")),
                    label: Some("The chair".into()),
                    point: Some(Point::Scene([0.25, 1.0, -0.5])),
                    shape: None,
                    node: Some(item("seat")),
                    normal: Some(Box::new([0.0, 1.0, 0.0])),
                    mesh: Some("Seat cushion".into()),
                    link: None,
                    key: None,
                    when: None,
                    clock: None,
                    beat: None,
                    at: Some(Box::new([0.25, 0.2, 0.0])),
                },
                "send",
                json!({
                    "what": "spot",
                    "values": {},
                    "item": "chair",
                    "label": "The chair",
                    "point": [0.25, 1.0, -0.5],
                    "node": "seat",
                    "normal": [0.0, 1.0, 0.0],
                    "mesh": "Seat cushion",
                    "at": [0.25, 0.2, 0.0]
                }),
            ),
            (
                13,
                EventKind::Send {
                    what: item("spot"),
                    values: State::new(),
                    item: Some(item("chair")),
                    label: None,
                    point: Some(Point::Scene([1.5, 0.0, 2.0])),
                    shape: None,
                    node: None,
                    normal: Some(Box::new([0.0, 1.0, 0.0])),
                    mesh: None,
                    link: None,
                    key: None,
                    when: None,
                    clock: None,
                    beat: None,
                    at: None,
                },
                "send",
                json!({"what": "spot", "values": {}, "item": "chair", "point": [1.5, 0.0, 2.0], "normal": [0.0, 1.0, 0.0]}),
            ),
            (
                14,
                EventKind::Note {
                    note: 8,
                    item: Some(item("chair")),
                    point: None,
                    at: Some([0.25, 0.2, 0.0]),
                    node: Some(item("seat")),
                    text: "A tear here.".into(),
                },
                "note",
                json!({"note": 8, "item": "chair", "at": [0.25, 0.2, 0.0], "node": "seat", "text": "A tear here."}),
            ),
        ] {
            let mut wire = head(seq);
            wire["kind"] = json!(kind);
            wire["payload"] = payload;
            assert_eq!(serde_json::to_value(event(seq, what)).unwrap(), wire);
        }
    }

    #[test]
    fn a_point_reads_back_as_the_pixel_the_spot_of_a_drawing_or_the_point_of_a_scene_it_was() {
        for point in [
            Point::Pixel([412, 96]),
            Point::Units([12.0, 40.5]),
            Point::Units([0.001, -3.0]),
            Point::Scene([0.25, -1.0, 3.5]),
            Point::Scene([1.0, 2.0, 3.0]),
        ] {
            let written = serde_json::to_string(&point).unwrap();
            assert_eq!(
                serde_json::from_str::<Point>(&written).unwrap(),
                point,
                "{written}"
            );
        }
        assert_eq!(
            serde_json::to_string(&Point::Units([12.0, 3.0])).unwrap(),
            "[12.0,3.0]"
        );
        assert_eq!(
            serde_json::to_string(&Point::Scene([1.0, 2.0, 3.0])).unwrap(),
            "[1.0,2.0,3.0]"
        );
        // Three whole numbers, as an older log or another writer may give them, are still a scene's point.
        assert_eq!(
            serde_json::from_str::<Point>("[1, 2, 3]").unwrap(),
            Point::Scene([1.0, 2.0, 3.0])
        );
    }

    #[test]
    fn a_send_names_a_clocks_beat_beat_and_a_points_place_in_a_node_at_each_with_one_type() {
        let send = |beat: Option<f64>, at: Option<[f64; 3]>| EventKind::Send {
            what: item("x"),
            values: State::new(),
            item: None,
            label: None,
            point: None,
            shape: None,
            node: at.map(|_| item("seat")),
            normal: None,
            mesh: None,
            link: None,
            key: None,
            when: None,
            clock: beat.map(|_| item("song")),
            beat,
            at: at.map(Box::new),
        };
        // A whole beat is written as a whole number, as a value of the board's state is, and never under `at`.
        let beat = serde_json::to_value(send(Some(4.0), None)).unwrap();
        assert_eq!(beat["payload"]["beat"], json!(4));
        assert!(beat["payload"].get("at").is_none(), "{beat}");
        let half = serde_json::to_value(send(Some(2.5), None)).unwrap();
        assert_eq!(half["payload"]["beat"], json!(2.5));
        // A point in a node's space is three numbers under `at`, and never a beat.
        let point = serde_json::to_value(send(None, Some([1.0, 0.0, 0.5]))).unwrap();
        assert_eq!(point["payload"]["at"], json!([1.0, 0.0, 0.5]));
        assert!(point["payload"].get("beat").is_none(), "{point}");
    }

    #[test]
    fn an_event_says_what_set_it_off_and_its_time_to_the_millisecond() {
        let mut pressed = event(
            7,
            EventKind::Press {
                item: item("play"),
                label: "Play".into(),
            },
        );
        pressed.by = By::StandIn;
        let written = serde_json::to_string(&pressed).unwrap();
        assert_eq!(
            written,
            r#"{"seq":7,"time":1765400000.125,"session":"s1","board":"plan","by":"stand_in","kind":"press","payload":{"item":"play","label":"Play"}}"#
        );
        for by in By::ALL {
            assert_eq!(serde_json::to_value(by).unwrap(), json!(by.name()));
        }
    }
}
