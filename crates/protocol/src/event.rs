//! Events: what happened on a board that its session's agent should hear about, as the canvas tells it.

use serde::Serialize;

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

/// What set an event off, as an event says it in `by`. Only [`By::Person`] is the person's own; more causes come
/// with later builds, such as a board's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum By {
    /// The person, in the canvas's window.
    Person,
    /// The stand-in, which a canvas started for tests takes in the person's place (`stand_in`).
    StandIn,
    /// An agent's request: a `state_set` that changed a value a `when` of the board follows, whose actions sent the
    /// event.
    Agent,
}

impl By {
    /// Every cause this build names, in its order.
    pub const ALL: [Self; 3] = [Self::Person, Self::StandIn, Self::Agent];

    /// Its name, as an event carries it in `by`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Person => "person",
            Self::StandIn => "stand_in",
            Self::Agent => "agent",
        }
    }
}

/// What happened, by `kind`, with the kind's `payload`. The canvas of this build sends `press` and `send`; the others
/// are the protocol's for the channels of milestone M2 still to come (docs/plan.md), and may grow before the first
/// release.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
pub enum EventKind {
    /// The person wrote a note, on an item or on the board.
    Note {
        /// The item it is on; the board when not given.
        #[serde(skip_serializing_if = "Option::is_none")]
        item: Option<Id>,
        /// What the person wrote.
        text: String,
    },
    /// The person answered a question an agent put.
    Answer {
        /// The question's id.
        question: Id,
        /// The choice the person made, or the words the person wrote.
        answer: String,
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
    /// actions before it, and what ran it: an item, a key or a value's change, one of `item`, `key` and `when`.
    Send {
        /// What the board calls it, as the action gives it.
        what: Id,
        /// The values it names, each with its value then; empty when it names none.
        values: State,
        /// The item whose `do` ran it, as the person pressed, clicked or sent from it.
        #[serde(skip_serializing_if = "Option::is_none")]
        item: Option<Id>,
        /// The words the person saw on that item: a button's or a field's label, or a text's, a Markdown's, an image's
        /// or a table's title; none when it shows none.
        #[serde(skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        /// Where the click on an image that ran it fell: `[x, y]` in the stored image's own pixels from its top left,
        /// each a whole number from 0 to the image's width or height less 1, however the image is drawn scaled. None
        /// for a click on the item beside the image, such as on its title or its caption, and for anything but a
        /// click on an image.
        #[serde(skip_serializing_if = "Option::is_none")]
        point: Option<[u32; 2]>,
        /// The key whose actions ran it, as the document binds it, such as `Ctrl+S`.
        #[serde(skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        /// The value whose change a `when` follows, whose actions ran it.
        #[serde(skip_serializing_if = "Option::is_none")]
        when: Option<Id>,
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
                    item: None,
                    text: "Less shine, please.".into(),
                },
                "note",
                json!({ "text": "Less shine, please." }),
            ),
            (
                4,
                EventKind::Answer {
                    question: item("which"),
                    answer: "after".into(),
                },
                "answer",
                json!({ "question": "which", "answer": "after" }),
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
                    key: None,
                    when: None,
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
                    key: Some("Ctrl+N".into()),
                    when: None,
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
                    point: Some([412, 96]),
                    key: None,
                    when: None,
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
        ] {
            let mut wire = head(seq);
            wire["kind"] = json!(kind);
            wire["payload"] = payload;
            assert_eq!(serde_json::to_value(event(seq, what)).unwrap(), wire);
        }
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
