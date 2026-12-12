//! Events: what happened on a board that its session's agent should hear about, as the canvas tells it.

use serde::{Deserialize, Serialize};

use crate::{Id, State};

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

/// Where a click that ran a `send` fell on what it clicked, as the event's `point` says it: a pixel of an image, or a
/// spot of a drawing in its own units.
///
/// It reads back as well as it writes, as the canvas keeps its events in a log of its own: a pixel is two whole
/// numbers, and a drawing's spot two numbers written with a point, so that each reads back as what it was.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Point {
    /// `[x, y]`, the pixel of the stored image a click on an image item fell on, from its top left, each a whole number
    /// from 0 to the image's width or height less 1.
    Pixel([u32; 2]),
    /// `[x, y]`, the spot of a drawing a click on a drawing item fell on, in the drawing's own units, each rounded to
    /// 0.001 (canvas #48).
    Units([f64; 2]),
}

impl From<[u32; 2]> for Point {
    fn from(pixel: [u32; 2]) -> Self {
        Self::Pixel(pixel)
    }
}

/// What happened, by `kind`, with the kind's `payload`. The canvas of this build sends every kind: `press`, `send`,
/// `note`, `rating` and `chat`. A question the agent puts with `canvas ask` is a board like any other, and its answer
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
        /// Where the click on an image or a drawing that ran it fell ([`Point`]): on an image, `[x, y]` in the stored
        /// image's own pixels from its top left, each a whole number from 0 to the image's width or height less 1,
        /// however the image is drawn scaled; on a drawing, `[x, y]` in the drawing's own units, rounded to 0.001.
        /// None for a click on the item beside the image or the drawing, such as on its title or its caption, and for
        /// anything but a click on an image or a drawing.
        #[serde(skip_serializing_if = "Option::is_none")]
        point: Option<Point>,
        /// Since 0.1.0: the id of the shape a click on a drawing fell on, the topmost shape with an id under the
        /// click's press, its stroke or its fill counted, a shape without one counting as its innermost group with
        /// one. None for a click on a drawing beside every such shape, and for anything but a click on a drawing.
        #[serde(skip_serializing_if = "Option::is_none")]
        shape: Option<Id>,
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
        /// Since 0.1.0 (canvas #49): the clock whose cue ran it, with `at`; the event says `by` `clock`.
        #[serde(skip_serializing_if = "Option::is_none")]
        clock: Option<Id>,
        /// Since 0.1.0 (canvas #49): with `clock`, the beat of the cue that ran it: its `at`, or the position of an
        /// `every` it passed.
        #[serde(
            skip_serializing_if = "Option::is_none",
            serialize_with = "crate::control::write_some_number"
        )]
        at: Option<f64>,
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
                    link: None,
                    key: None,
                    when: None,
                    clock: None,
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
                    link: None,
                    key: Some("Ctrl+N".into()),
                    when: None,
                    clock: None,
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
                    link: None,
                    key: None,
                    when: None,
                    clock: None,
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
                    link: Some(item("open-plan")),
                    key: None,
                    when: None,
                    clock: None,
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
                    link: None,
                    key: None,
                    when: None,
                    clock: None,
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
                    link: None,
                    key: None,
                    when: None,
                    clock: Some(item("song")),
                    at: Some(4.0),
                },
                "send",
                json!({"what": "beat", "values": {}, "clock": "song", "at": 4}),
            ),
        ] {
            let mut wire = head(seq);
            wire["kind"] = json!(kind);
            wire["payload"] = payload;
            assert_eq!(serde_json::to_value(event(seq, what)).unwrap(), wire);
        }
    }

    #[test]
    fn a_point_reads_back_as_the_pixel_or_the_spot_of_a_drawing_it_was() {
        for point in [
            Point::Pixel([412, 96]),
            Point::Units([12.0, 40.5]),
            Point::Units([0.001, -3.0]),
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
