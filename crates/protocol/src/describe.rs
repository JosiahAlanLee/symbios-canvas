//! What a canvas knows, for a client to learn it from rather than from a page: each kind of item with what it shows,
//! its fields and their types, and its limits; the fields of an item and of a layout's node; the fields of a
//! `board_apply`, the changes of a `board_patch`, and the types of a board's state; the fields of a `snapshot`
//! ([`snapshot_fields`]); the fields of an event and the kinds of event it sends, each with its payload; the requests
//! it answers and its limits by name ([`Description`]). A
//! canvas describes too what a board does by itself: the keys of an action ([`action_fields`]), what runs a list of
//! them ([`trigger_fields`]) and the keys a document may bind ([`bindable_key_names`]); and the operators of an
//! expression ([`operator_fields`]), with each kind's live properties ([`live_fields`]); and the kinds of chime the
//! person may turn on ([`chime_fields`]). A canvas started for tests lists the requests for tests ([`FOR_TESTS`])
//! among those it answers; a canvas with a window does not answer them. A canvas answers `describe` with it, and
//! `canvas kinds` prints the running canvas's, or the command line's own when none answers. Its tests read and write
//! every field it names through the types it describes, and compare it with the lists of fields and kinds that serde
//! derives from those types, so it cannot fall behind them.
//!
//! A new kind, field or request never raises [`PROTOCOL_VERSION`]. Each kind and field says instead the first build
//! of the canvas that has it, its `since`, to compare with the `app` version that a running canvas's `status`
//! reports; the requests a canvas answers are on its description's list.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::action::bindable_key_names;
use crate::draw::{MAX_GROUP_DEPTH, TEXT_SIZE};
use crate::span::{ColorName, MAX_LINE_NUMBER, MAX_SPAN_SIZE, MIN_SPAN_SIZE};
use crate::track::{
    MAX_BOARD_TRACK_KEYS, MAX_TRACK_KEYS, MAX_TRACKS, MAX_TRANSITION_SECS, MAX_TRANSITIONS,
};
use crate::{
    By, Id, Live, MAX_ACTION_NAMES, MAX_ACTIONS, MAX_ANSWER_SECS, MAX_BOARD_EXPRESSION_NODES,
    MAX_BOARD_ITEMS, MAX_BOARD_MARKS, MAX_CHAT_LINE_BYTES, MAX_CLOCKS, MAX_CODE_LINES,
    MAX_CONTENT_BYTES, MAX_CUES, MAX_CUES_A_FRAME, MAX_DRAW_POINTS, MAX_DRAW_SHAPES,
    MAX_EVENTS_KEPT, MAX_EVENTS_KEPT_BYTES, MAX_EVENTS_PAGE, MAX_EVENTS_PAGE_BYTES,
    MAX_EXPRESSION_DEPTH, MAX_EXPRESSION_NODES, MAX_FEED_ENTRIES, MAX_FEEDS_BYTES,
    MAX_IMAGE_PIXELS, MAX_IMAGE_SIDE, MAX_KEYS, MAX_LABEL_BYTES, MAX_LAYOUT_DEPTH,
    MAX_LAYOUT_NODES, MAX_LINE_BYTES, MAX_LINKS, MAX_MARKS, MAX_NOTE_BYTES, MAX_NOTES,
    MAX_OPEN_PUTS, MAX_PART_IDLE_SECS, MAX_PARTED_BYTES, MAX_PATCH_CHANGES, MAX_SAY_BYTES,
    MAX_SAY_SPANS, MAX_SHAPE_POINTS, MAX_SMALL_LINE_BYTES, MAX_SOUND_SECS, MAX_SOUNDS, MAX_SPANS,
    MAX_STATE_BYTES, MAX_STATE_NAMES, MAX_STATE_TEXT_BYTES, MAX_STORE_BYTES, MAX_TABLE_CELLS,
    MAX_TABLE_COLUMNS, MAX_TRIGGER_ACTIONS, MAX_TRIGGER_SEND_BYTES, MAX_TRIGGER_SENDS,
    MAX_WAIT_SECS, MAX_WATCH_QUEUE, MAX_WATCHES, MAX_WHENS, Node, PROTOCOL_VERSION, Request, Size,
    Step,
};

/// The build of the canvas this crate belongs to, as `status` reports a running canvas's in `app`.
pub const BUILD: &str = env!("CARGO_PKG_VERSION");

/// The requests the protocol has that the canvas of this build does not answer yet, each with the issue or the
/// milestone that brings it, which its description leaves out of the requests it lists. This build answers every
/// request the protocol has.
pub const NOT_YET: &[(&str, &str)] = &[];

/// The kinds of event the protocol has that the canvas of this build does not send yet, each with the issues that
/// bring it. Its description lists the kinds it sends ([`event_kinds`]), and leaves these out. This build sends every
/// kind the protocol has.
pub const EVENTS_LATER: &[(&str, &str)] = &[];

/// The requests that only a canvas started for tests answers: `stand_in`, input in the person's place. A canvas
/// started for tests lists them among the requests it answers; a canvas with a window refuses them, as the person's
/// input is the person's, and leaves them out.
pub const FOR_TESTS: &[&str] = &["stand_in"];

/// The first build of the canvas: the kinds of milestone M1 and their fields.
///
/// A kind or a field added later names as its `since` the first build that has it. The workspace's version is
/// raised to that build, or to a pre-release of it, before the first addition of a cycle lands: then a canvas built
/// with an addition never reports a build older than the addition's `since`, and no released build is named for
/// what it lacks.
const FIRST: &str = "0.1.0";

/// One kind of item, as [`kinds`] describes it. A client reads a description with fields it does not know, which a
/// newer canvas may add, and without fields it knows, which an older canvas may lack: every field but `kind` reads
/// as empty when it is missing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KindInfo {
    /// Its name, as an item's `content` carries it in `kind`.
    pub kind: String,
    /// What the canvas shows of it.
    #[serde(default)]
    pub shows: String,
    /// The first build of the canvas that has it; empty when a description does not say.
    #[serde(default)]
    pub since: String,
    /// Its fields, as an item's `content` carries them beside `kind`.
    #[serde(default)]
    pub fields: Vec<FieldInfo>,
    /// What a put of it keeps to. Past each, the put is refused, and the failure's code says which limit it passed.
    #[serde(default)]
    pub limits: Vec<String>,
    /// Its live properties, as an item's `live` gives them, each an expression of its type ([`live_fields`]).
    #[serde(default)]
    pub live: Vec<FieldInfo>,
}

/// One field of an item, of an item's content, of a layout's node or of a `board_apply`; one change of a
/// `board_patch`, named by its key; or one type of a board's state value. As with [`KindInfo`], every field but `name`
/// reads as empty, or as not required, when it is missing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldInfo {
    /// Its name.
    pub name: String,
    /// Its JSON type: `string`; `id`, a string that keeps the rules for ids; `hash`, a content's hash, 32 lowercase
    /// hexadecimal digits; `base64`, a string of a file's bytes; `number`; `boolean`, `true` or `false`;
    /// `string[]`, an array of strings; `cell[][]`, an array of rows, each an array of cells; `node[]`, an array of a
    /// layout's nodes; `item[]`, an array of items; `option[]`, an array of a choice's options, each a number, a
    /// string or an object; `mark[]`, an array of marks, each an object, an image's regions or a code view's lines;
    /// `span[]`, an array of spans, each an object; `shape[]`, an array of a drawing's shapes, each an object;
    /// `track[]` and `transition[]`, arrays of a document's tracks and transitions, each an object;
    /// `line[]`, an array of a code view's lines, each a string, an
    /// array of spans or an object; `expression`, a literal or an object of one operator; `expression[]`, an array of
    /// them; `array`, an array of anything; or `object`.
    #[serde(default)]
    pub r#type: String,
    /// Whether a put must give it. A kind's content is required, though `hash` may stand in its place, as the
    /// `means` of both say.
    #[serde(default)]
    pub required: bool,
    /// What it holds.
    #[serde(default)]
    pub means: String,
    /// The first build of the canvas that reads it; empty when a description does not say.
    #[serde(default)]
    pub since: String,
}

/// One kind of event the canvas sends, as [`event_kinds`] describes it. A client reads one leniently, as it reads a
/// [`KindInfo`]: every field but `kind` reads as empty when it is missing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventInfo {
    /// Its name, as an event carries it in `kind`.
    pub kind: String,
    /// What happened when the canvas sends it.
    #[serde(default)]
    pub means: String,
    /// The first build of the canvas that sends it; empty when a description does not say.
    #[serde(default)]
    pub since: String,
    /// The fields of its `payload`.
    #[serde(default)]
    pub payload: Vec<FieldInfo>,
}

/// What a canvas knows, as it answers `describe`. A client reads one with fields it does not know and without fields
/// it knows, as with [`KindInfo`]: every field but `build` reads as empty when it is missing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Description {
    /// The canvas's build, as `status` reports it in `app`.
    pub build: String,
    /// The protocol version it speaks.
    #[serde(default)]
    pub protocol: u32,
    /// Every request it answers, by its `command`.
    #[serde(default)]
    pub requests: Vec<String>,
    /// The fields every item has.
    #[serde(default)]
    pub item: Vec<FieldInfo>,
    /// Every kind an item can be.
    #[serde(default)]
    pub kinds: Vec<KindInfo>,
    /// The fields a node of a layout may have.
    #[serde(default)]
    pub layout: Vec<FieldInfo>,
    /// The fields a `board_apply` carries beside `command` and `board`: the document's, and what to do with it.
    #[serde(default)]
    pub apply: Vec<FieldInfo>,
    /// The changes a `board_patch` carries, each named by its key.
    #[serde(default)]
    pub changes: Vec<FieldInfo>,
    /// The types a value of a board's state may have, each named as a message names it.
    #[serde(default)]
    pub values: Vec<FieldInfo>,
    /// The fields every event has, as `events` answers it.
    #[serde(default)]
    pub event: Vec<FieldInfo>,
    /// Every kind of event it sends, each with the fields of its payload.
    #[serde(default)]
    pub events: Vec<EventInfo>,
    /// The keys an action may give ([`action_fields`]): the one that names it, `set`, `toggle`, `step` or `send`, and
    /// what it takes beside it.
    #[serde(default)]
    pub actions: Vec<FieldInfo>,
    /// What runs a list of actions ([`trigger_fields`]): an item's `do`, and a document's `keys` and `when`.
    #[serde(default)]
    pub triggers: Vec<FieldInfo>,
    /// The names of the keys a document's `keys` may bind, as egui names them, each with `Ctrl+`, `Shift+` or
    /// `Ctrl+Shift+` before it or none: all but the canvas's own, F5 and F6 (canvas #52).
    #[serde(default)]
    pub key_names: Vec<String>,
    /// The operators of an expression ([`operator_fields`]), each named by its key, with what it takes and gives.
    #[serde(default)]
    pub operators: Vec<FieldInfo>,
    /// Since 0.1.0 (canvas #50): the fields of a track ([`track_fields`]).
    #[serde(default)]
    pub tracks: Vec<FieldInfo>,
    /// Since 0.1.0 (canvas #50): the fields of a transition ([`transition_fields`]).
    #[serde(default)]
    pub transitions: Vec<FieldInfo>,
    /// Since 0.1.0 (canvas #50): what a track or a transition moves, each target with the properties it takes and
    /// their types ([`target_fields`]).
    #[serde(default)]
    pub targets: Vec<FieldInfo>,
    /// Since 0.1.0 (canvas #50): the eases of a track or a transition ([`ease_fields`]).
    #[serde(default)]
    pub eases: Vec<FieldInfo>,
    /// Since 0.1.0 (canvas #51): the fields of a moment of a `snapshot` ([`moment_fields`]).
    #[serde(default)]
    pub moments: Vec<FieldInfo>,
    /// Since 0.1.0 (canvas #57): the fields a `snapshot` carries beside `command` and `board`
    /// ([`snapshot_fields`]).
    #[serde(default)]
    pub snapshot: Vec<FieldInfo>,
    /// Since 0.1.0 (canvas #31): the kinds of chime, each with what sets it off ([`chime_fields`]): short sounds the
    /// canvas makes of its own as an agent's request asks for the person, each off until the person turns it on.
    #[serde(default)]
    pub chimes: Vec<FieldInfo>,
    /// The keys of a step of a `stand_in` ([`step_fields`]): listed by a canvas started for tests, which alone takes
    /// one, and left out by a canvas with a window.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<FieldInfo>,
    /// Its limits by name, as [`limits`] writes them: each a whole number of bytes, pixels, items or seconds. A limit
    /// that is not one, as a later build might give, is passed over when a description is read.
    #[serde(default, deserialize_with = "whole_limits")]
    pub limits: BTreeMap<String, u64>,
    /// Since 0.1.0 (M6): the Symbios family's content this canvas was built without, each key, a scene node's
    /// geometry, a node's `texture` or a sound's `synth`, with the Cargo feature that brings it, which the canvas
    /// refuses as `bad_content`. Left out by a canvas built with every feature, as a full build is, and by the command
    /// line's own description.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub lacks: BTreeMap<String, String>,
}

/// A description's limits as they are read: every limit that is a whole number, and none of the others, so that a
/// limit a later build gives in another shape cannot keep the rest of its description from reading.
fn whole_limits<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, u64>, D::Error> {
    let limits = BTreeMap::<String, Value>::deserialize(deserializer)?;
    Ok(limits
        .into_iter()
        .filter_map(|(name, cap)| Some((name, cap.as_u64()?)))
        .collect())
}

/// A field of the first build.
fn field(name: &str, r#type: &str, required: bool, means: impl Into<String>) -> FieldInfo {
    FieldInfo {
        name: name.to_owned(),
        r#type: r#type.to_owned(),
        required,
        means: means.into(),
        since: FIRST.to_owned(),
    }
}

/// A kind of the first build.
fn kind(name: &str, shows: &str, fields: Vec<FieldInfo>, limits: Vec<String>) -> KindInfo {
    KindInfo {
        kind: name.to_owned(),
        shows: shows.to_owned(),
        since: FIRST.to_owned(),
        fields,
        limits,
        live: live_fields(name),
    }
}

/// What `describe` says of the live `clip_left`, for the other three clip edges to point at (canvas #24).
const CLIP_LEFT: &str = "a number: the left edge the item is drawn within, a fraction of its box, the box a mark \
                         frames, from its left, 0 when it gives none; outside 0 to 1 it counts as the nearer end, \
                         a left edge at or past the right one, or a top at or past the bottom, draws nothing, and \
                         nothing outside the edges takes the pointer";

/// The live properties of an item of the kind `kind`, in the order of [`Live::PROPERTIES`], as [`Live::of_kind`]
/// gives them: each an expression of its type, which the board's values decide as the board is drawn.
pub fn live_fields(kind: &str) -> Vec<FieldInfo> {
    Live::of_kind(kind)
        .into_iter()
        .map(|property| {
            let means = match property {
                "shown" => "true or false: whether the item is drawn; one not drawn takes no room, and the stand-in \
                            cannot reach it",
                "enabled" => "true or false: whether the control takes input; one not enabled is drawn greyed, and \
                              the stand-in's step at it fails",
                "title" => "text: the heading above the item, in place of its `title`",
                "caption" => "text: the line below the item, in place of its `caption`",
                "mark" => "true or false: whether the item is framed for the person to see, in place of its `mark`; \
                           one that gives no value frames nothing",
                "label" => "text: the control's words, in place of its `label`; a press's event carries them",
                "text" => "text: what the item shows, in place of its content's text",
                "clip_left" => CLIP_LEFT,
                "clip_top" => "a number: the top edge it is drawn within, a fraction of its box from its top, 0 \
                               when it gives none; as `clip_left`",
                "clip_right" => "a number: the right edge it is drawn within, a fraction of its box from its \
                                 left, 1 when it gives none; as `clip_left`",
                "clip_bottom" => "a number: the bottom edge it is drawn within, a fraction of its box from its \
                                  top, 1 when it gives none; as `clip_left`",
                _ => "text: the Markdown the item renders, in place of its content's",
            };
            field(property, "expression", false, means)
        })
        .collect()
}

/// The operators of an expression, by their keys, in the order of
/// [`Expression::OPERATORS`](crate::Expression::OPERATORS): what each takes, and what it gives. A literal, a number,
/// `true` or `false`, or a string, is an expression too, written as it is.
pub fn operator_fields() -> Vec<FieldInfo> {
    let op = |name: &str, r#type: &str, means: &str| field(name, r#type, false, means);
    vec![
        op(
            "value",
            "id",
            "a value of the board's state, by its name, which the state declares: of its type",
        ),
        op(
            "eq",
            "expression[]",
            "two of one type: true while they are equal",
        ),
        op(
            "ne",
            "expression[]",
            "two of one type: true while they differ",
        ),
        op(
            "lt",
            "expression[]",
            "two numbers: true while the first is below the second",
        ),
        op(
            "le",
            "expression[]",
            "two numbers: true while the first is at most the second",
        ),
        op(
            "gt",
            "expression[]",
            "two numbers: true while the first is above the second",
        ),
        op(
            "ge",
            "expression[]",
            "two numbers: true while the first is at least the second",
        ),
        op(
            "and",
            "expression[]",
            "two or more true or false: true while every one is",
        ),
        op(
            "or",
            "expression[]",
            "two or more true or false: true while one is",
        ),
        op(
            "not",
            "expression",
            "true or false, not in a list: the other",
        ),
        op("add", "expression[]", "two or more numbers: their sum"),
        op(
            "sub",
            "expression[]",
            "two numbers: the first less the second",
        ),
        op("mul", "expression[]", "two or more numbers: their product"),
        op(
            "div",
            "expression[]",
            "two numbers: the first divided by the second; 0 for a division by 0",
        ),
        op(
            "mod",
            "expression[]",
            "two numbers: the remainder of the first divided by the second, from 0 up to the second's size, as for \
             turning pages round; 0 for a division by 0",
        ),
        op(
            "choose",
            "expression[]",
            "three: a true or false, then what it gives while that is true and what while it is false, of one type",
        ),
        op(
            "format",
            "array",
            "a template, a string with `{}` where each value goes and `{{` and `}}` for braces, then one expression \
             for each `{}`: text, a whole number with no decimal point, `true` or `false`, a string as it is",
        ),
        op(
            "clock",
            "id",
            "a clock of the board, by its name, which its document declares: its position in beats, a number, as it \
             stands as the expression is worked out; not in a clock's `tempo`",
        ),
        op(
            "playing",
            "id",
            "a clock of the board, by its name, which its document declares: true while it runs, false while it \
             stands; not in a clock's `tempo`",
        ),
        op(
            "sounding",
            "id",
            "a sound item of the board, by its id: true while it plays, from the frame it starts to the frame it ends \
             or is stopped, false while it is quiet and on a board that may not sound yet; not in a clock's `tempo`",
        ),
        op(
            "abs",
            "expression",
            "a number, not in a list: it without its sign",
        ),
        op(
            "floor",
            "expression",
            "a number, not in a list: the whole number at or below it",
        ),
        op(
            "round",
            "expression",
            "a number, not in a list: the whole number nearest it, a half going away from 0",
        ),
        op(
            "sqrt",
            "expression",
            "a number, not in a list: its square root; 0 for a number below 0",
        ),
        op(
            "sin",
            "expression",
            "a number, not in a list, an angle in degrees: its sine, exactly 0, 1 or -1 at a multiple of 90",
        ),
        op(
            "cos",
            "expression",
            "a number, not in a list, an angle in degrees: its cosine, exactly 0, 1 or -1 at a multiple of 90",
        ),
        op(
            "atan2",
            "expression[]",
            "two numbers, `[y, x]`: the angle of that point in degrees, from -180 to 180, counted from the x axis \
             toward the y axis; 0 for `[0, 0]`",
        ),
        op("min", "expression[]", "two or more numbers: the least"),
        op("max", "expression[]", "two or more numbers: the greatest"),
        op(
            "clamp",
            "expression[]",
            "three numbers: the first held from the second up to the third",
        ),
        op(
            "lookup",
            "expression[]",
            "a number, then one or more of one type: the one at that place among them, counted from 0, the number's \
             whole part held to the first and the last; only that one is worked out",
        ),
        op(
            "len",
            "expression",
            "text, not in a list: how many characters it holds",
        ),
        op(
            "random",
            "expression[]",
            "one or more numbers: a number from 0 up to 1 that follows from them alone, the same for the same \
             numbers and unrelated for others; give it a number that changes, a count a `step` adds to or a clock's \
             position, to draw another",
        ),
        op(
            "held",
            "string",
            "a key, named as `keys` names one, without `Ctrl+` or `Shift+`: true while the person holds it down, \
             the board is in front and no widget has the keyboard, false elsewhere and in a picture; not in a \
             clock's `tempo`",
        ),
    ]
}

/// The fields an item has, whatever its kind: `id`, `title`, `caption`, `mark`, `marks`, which only an image's item
/// gives, `content`, `do` and `live`.
pub fn item_fields() -> Vec<FieldInfo> {
    vec![
        field(
            "id",
            "id",
            true,
            format!(
                "the item's id on its board: 1 to {} ASCII letters, digits, `-` and `_`, starting with a letter or a \
                 digit; a put on an id the board has replaces that item in its place",
                Id::MAX_LEN
            ),
        ),
        field(
            "title",
            "string",
            false,
            format!(
                "a heading shown above the item, at most {} bytes",
                thousands(MAX_LABEL_BYTES)
            ),
        ),
        field(
            "caption",
            "string",
            false,
            format!(
                "a line shown below the item, at most {} bytes",
                thousands(MAX_LABEL_BYTES)
            ),
        ),
        field(
            "mark",
            "boolean",
            false,
            "whether the item is marked: drawn with a frame in the accent colour round what it draws, so that the \
             person sees which one is meant; false when left out",
        ),
        field(
            "marks",
            "mark[]",
            false,
            format!(
                "on an image only: regions of it that are marked, at most {MAX_MARKS}, and at most {} on a board's \
                 images together, each drawn over the image as it is scaled, cut at its edges: `at`, [x, y] in the \
                 image's pixels from its top left, each at least 0; `size`, [width, height] in pixels, each above 0, \
                 for a rectangle, or left out for a ring round `at`; and `label`, words drawn beside it on one line, \
                 cut to fit, and whole while the pointer is over the mark, at most {} bytes. A code view's marks go \
                 inside its content",
                thousands(MAX_BOARD_MARKS),
                thousands(MAX_LABEL_BYTES)
            ),
        ),
        field(
            "content",
            "object",
            true,
            "what the item shows: `kind`, which names one of the kinds, and that kind's fields",
        ),
        field(
            "do",
            "action[]",
            false,
            format!(
                "what the item does by itself, a list of at most {MAX_ACTIONS} actions run in their order: a button's \
                 as it is pressed, in place of its `press` event; a field's as the person presses Enter in a field of \
                 one line or Ctrl+Enter in one of several; a text's, a Markdown's, an image's, a table's, a styled \
                 text's, a code view's or a drawing's as the person clicks it. A toggle, a choice, a slider and a number take none: a `when` on their value does \
                 what one would"
            ),
        ),
        field(
            "links",
            "object",
            false,
            format!(
                "on a styled text only: its links, at most {MAX_LINKS}, an object of names, each an id with a list \
                 of at most {MAX_ACTIONS} actions, which a click on a span whose `link` names it runs in place of the \
                 item's `do`; checked and counted as a `do` is. Every link a span names must be one of these"
            ),
        ),
        field(
            "live",
            "object",
            false,
            format!(
                "the item's live properties: each property its kind has, as each kind's `live` lists them, with an \
                 expression of the board's values that decides it as the board is drawn, in place of what the item \
                 says without it; each expression at most {MAX_EXPRESSION_NODES} nodes and {MAX_EXPRESSION_DEPTH} \
                 deep, of the operators `operators` lists, and a board's expressions, in its items' and its layout's \
                 live properties and its actions' `set`s, at most {MAX_BOARD_EXPRESSION_NODES} nodes together"
            ),
        ),
    ]
}

/// The fields a node of a layout may have: `row`, `column`, `item`, `pages`, `scroll` and `layers`, of which a node
/// has exactly one; `page`, which a `pages` node has; and `weight`, `id`, `at` and `size`.
pub fn layout_fields() -> Vec<FieldInfo> {
    let one = "a node has exactly one of `row`, `column`, `item`, `pages`, `scroll` and `layers`";
    let most = thousands(Node::MOST_POINTS);
    vec![
        field(
            "row",
            "node[]",
            false,
            format!("nodes side by side, which share the row's width by weight; {one}"),
        ),
        field(
            "column",
            "node[]",
            false,
            format!(
                "nodes one under another, each the height its content needs; a column that has a height, as the \
                 layout's root has the window's on a board whose layout holds a `scroll` node, gives the nodes in it \
                 that hold one the height the others leave, by weight; {one}"
            ),
        ),
        field(
            "item",
            "id",
            false,
            format!("an item of the board, placed here; {one}"),
        ),
        field(
            "pages",
            "node[]",
            false,
            format!(
                "nodes of which one shows at a time: the one whose index, from 0, the number `page` names holds; \
                 the first for a value below 0, the last for one past the end, the one below for a fraction; {one}"
            ),
        ),
        field(
            "page",
            "id",
            false,
            "with `pages`, and only there: the name of a number the board's state declares, which says the page \
             that shows; no change declares it no more or gives it another type while the layout turns on it",
        ),
        field(
            "scroll",
            "node",
            false,
            format!(
                "a region whose node scrolls inside it, up and down, from its top. A board whose layout holds one \
                 gives the layout's root the window's height when the root holds a region that takes it, and a \
                 column or a row there passes it on; the board scrolls as a whole only when what it shows is taller \
                 than the window. A region that has no height given is as tall as its content, up to the window's \
                 height; {one}"
            ),
        ),
        field(
            "layers",
            "node[]",
            false,
            format!(
                "nodes drawn over one another in one place, each later one over those before it, the place as \
                 large as the largest of them. Layers whose nodes' `at` and `size` reach past the width of the room \
                 they are drawn in are narrowed to it, keeping their shape, as an image is: each node's `at` and \
                 `size` scaled by one factor, a node with neither filling the narrowed place, its words keeping \
                 their font size; never enlarged; {one}"
            ),
        ),
        field(
            "weight",
            "number",
            false,
            "the node's share of its row's width against its siblings' weights, a positive number; 1 when not \
             given",
        ),
        field(
            "id",
            "id",
            false,
            "a name for the node, for live properties and tracks to reach it: each given once in a layout, and \
             apart from the board's item ids, which may be the same words",
        ),
        field(
            "live",
            "object",
            false,
            "the node's live properties: `shown` alone, an expression of the board's values that gives true or false, \
             while which the node and every item in it are drawn; a node not shown takes no room",
        ),
        field(
            "at",
            "number[]",
            false,
            format!(
                "on a child of `layers`, and only there: [x, y], where its top left corner goes, in points from the \
                 top left of the layers' place, each from 0 to {most}; [0, 0] when only `size` is given, and a \
                 child with neither fills the place"
            ),
        ),
        field(
            "size",
            "number[]",
            false,
            format!(
                "on a child of `layers`: [width, height] in points, each above 0 and at most {most}; its content's \
                 size when only `at` is given. On a `pages` node elsewhere, since 0.1.0: the size its page is laid \
                 out at in the full view, [width, height] in points, each from {} to {}, which the full view scales \
                 to fit the window, letterboxed; the normal view lays the page out as before. On no other node",
                thousands(Node::LEAST_PAGE_POINTS),
                thousands(Node::MOST_PAGE_POINTS)
            ),
        ),
    ]
}

/// The keys of a step of a `stand_in`, which only a canvas started for tests takes: `click`, `drag`, `type`, `key`,
/// `scroll`, `note`, `rate`, `chat`, `allow` and `hand`, of which a step has exactly one, and what each takes beside
/// it, such as a `click`'s `link`.
pub fn step_fields() -> Vec<FieldInfo> {
    let one = "a step has exactly one of `click`, `drag`, `type`, `key`, `scroll`, `note`, `rate`, `chat`, `allow` \
               and `hand`";
    vec![
        field(
            "click",
            "id",
            false,
            format!(
                "a press and a release of the primary button on the item's control, at its centre or at `at`; {one}"
            ),
        ),
        field(
            "at",
            "number[]",
            false,
            "with `click`: the spot, two fractions of the control's width and height from its top left corner, each \
             from 0 to 1, of an image with a `do` the image's as it is drawn, so that a spot names a pixel, and of a \
             drawing with a `do` the drawing's as it is drawn, its view's top left corner [0, 0], and of a scene with \
             a `do` the view's, whose click picks the point of the scene there once the page's view of it is built, on \
             a canvas that draws scenes; the centre when not given. With `note` and `on`, an image: the spot of the \
             image as it is drawn whose pixel the note is at, read as a click's; or, since 0.1.0, a 3D view: the spot \
             of the view through which the point of its scene the note is at is picked, as a click's",
        ),
        field(
            "link",
            "id",
            false,
            "with `click`, a styled text, and without `at`: the name of one of its item's links, clicked as the \
             person clicks it, at the middle of the first character in sight of the spans that name it, which runs \
             the link's actions in place of the item's `do`",
        ),
        field(
            "drag",
            "id",
            false,
            format!(
                "a press at `from` on the item's control, a move to `to` with the button held, and a release there; \
                 on a scene it orbits the camera as the person's drag does, or pans it with `shift`, and a camera \
                 field that names a value of the state sets it; one without `shift` that starts on a node with \
                 `drag`, or on what it holds, moves the node instead, writing the values of its `move` as the \
                 person's does; {one}"
            ),
        ),
        field(
            "from",
            "number[]",
            true,
            "with `drag`: where the press is, two fractions as `at` gives them",
        ),
        field(
            "to",
            "number[]",
            true,
            "with `drag`: where the release is, two fractions as `at` gives them",
        ),
        field(
            "type",
            "string",
            false,
            format!("text typed into what has the keyboard focus; {one}"),
        ),
        field(
            "key",
            "string",
            false,
            format!(
                "a key pressed and let go, named as egui names it, such as `Enter`, `Tab` or `ArrowLeft`; {one}"
            ),
        ),
        field(
            "ctrl",
            "boolean",
            false,
            "with `key` or `scroll`: whether Ctrl is held, with which the wheel always zooms a scene",
        ),
        field(
            "shift",
            "boolean",
            false,
            "with `key` or `drag`: whether Shift is held, with which a drag pans a scene's camera",
        ),
        field(
            "hold",
            "boolean",
            false,
            "with `key`, without `ctrl` or `shift`: `true` presses the key and keeps it down on the stand-in's page \
             of the board, where a `held` of the board reads it, through the steps after it and after the call, \
             until a step lets it go with `false`",
        ),
        field(
            "scroll",
            "id",
            false,
            format!(
                "the mouse wheel turned with the pointer over the item, any item the board draws, at the centre of \
                 the part of it in sight, which moves the scrolling region under the pointer by `by`, as far as it \
                 goes; over a scene it zooms the camera instead, a positive dy farther away, with `ctrl`, or once \
                 a step pressed on the scene, until the pointer leaves it, as the person's wheel does; {one}"
            ),
        ),
        field(
            "by",
            "number[]",
            true,
            format!(
                "with `scroll`: [dx, dy], how far the region's content moves, in points, each from -{most} to {most}: \
                 a positive dy brings what is further down into sight; every region scrolls up and down only, so dx \
                 moves nothing yet",
                most = thousands(Step::MOST_SCROLL)
            ),
        ),
        field(
            "note",
            "string",
            false,
            format!(
                "a note written as the person writes one in the window's panel of notes, by `stand_in`, which is a \
                 `note` event as the person's is: its text, from 1 to {} bytes, not blank; on the board, or with \
                 `on` and `at` where they say; {one}",
                thousands(MAX_NOTE_BYTES)
            ),
        ),
        field(
            "on",
            "id",
            false,
            "with `note`: the item the note is on, and with `at`, an image, the one whose pixel it is at, once its \
             picture is there, or, since 0.1.0, a 3D view, the one at whose point of its scene the ray through the \
             spot hits it is, with the node round it, once the view is ready to pick; on the board when not given. \
             With `hand`: the item the pointer is over, which the event names; beside every item when not given",
        ),
        field(
            "rate",
            "string",
            false,
            format!(
                "the board rated as the person rates it with the pair in the window's tab bar, by `stand_in`: \
                 `helpful` or `not_helpful`, at the board's latest revision, which is a `rating` event as the \
                 person's is; the same pick as the last one at that revision records nothing; {one}"
            ),
        ),
        field(
            "chat",
            "id",
            false,
            format!(
                "a line sent in the field of a feed item with `chat`, as the person sends one: a click into the \
                 field, `text` typed at its end and Enter, through the page's input, which is an entry by the \
                 stand-in and a `chat` event by `stand_in`; a blank line is not sent, as the field sends none; {one}"
            ),
        ),
        field(
            "text",
            "string",
            true,
            format!(
                "with `chat`: the words, at most {} bytes, what the field takes",
                thousands(MAX_CHAT_LINE_BYTES)
            ),
        ),
        field(
            "allow",
            "string",
            false,
            format!(
                "`sound`: a press of the board's \"Allow sound here\", the button under its title that shows once a \
                 sound was refused on it, as the person presses it, which allows sound on the board until the canvas \
                 ends; {one}"
            ),
        ),
        field(
            "hand",
            "hash",
            false,
            format!(
                "a content handed over as the person hands one over, by `stand_in`: the hash of one the store \
                 holds already, as a `content_put` kept it, which is a `handed` event as the person's is, a text \
                 and an image as a `paste` and a file as a `drop`; a content the store lacks is refused; {one}"
            ),
        ),
        field(
            "what",
            "string",
            false,
            "with `hand`, which needs it: what the content is handed over as, `text`, `image` or `file`",
        ),
        field(
            "name",
            "string",
            false,
            format!(
                "with `hand` of a `file`, which needs it: the file's name, without a directory, from 1 to {} bytes",
                crate::Step::MOST_NAME
            ),
        ),
    ]
}

/// The fields of a track (canvas #50), as a document's `tracks` gives each.
pub fn track_fields() -> Vec<FieldInfo> {
    let target = "a track names `item`, with `shape` or not, or `node`";
    vec![
        field(
            "clock",
            "id",
            true,
            "the clock whose position the track follows, as its loop wraps it, which the document declares",
        ),
        field(
            "item",
            "id",
            false,
            format!("the item it moves, or whose drawing's shape it moves; {target}"),
        ),
        field(
            "shape",
            "id",
            false,
            "with `item`, a drawing: the id of the shape it moves, a group's moving the shapes it holds",
        ),
        field(
            "node",
            "id",
            false,
            format!("the id of the layout's node it moves; {target}"),
        ),
        field(
            "property",
            "string",
            true,
            "the property it moves, one its target takes, as `targets` lists them; no live expression and no other \
             track moves it",
        ),
        field(
            "keys",
            "array",
            true,
            format!(
                "[[beat, value], ...], 1 to {} a track and {} a board's tracks together, beats within {} either side \
                 of 0, in order and never decreasing, two keys at one beat making a jump there; each value of the \
                 property's type. The value is the first key's before it, the last key's after it, and between two \
                 keys as the ease takes it from one to the next; colours go in linear light",
                thousands(MAX_TRACK_KEYS),
                thousands(MAX_BOARD_TRACK_KEYS),
                thousands(crate::clock::MAX_BEATS)
            ),
        ),
        field(
            "ease",
            "string",
            false,
            "how a number, a point or a colour goes from a key to the next, one of `eases`; `linear` when not \
             given; true or false and strings always step, and another ease on them is refused",
        ),
    ]
}

/// The fields of a transition (canvas #50), as a document's `transitions` gives each.
pub fn transition_fields() -> Vec<FieldInfo> {
    vec![
        field(
            "item",
            "id",
            false,
            "the item whose `shown` it fades; a transition names `item` or `node`",
        ),
        field(
            "node",
            "id",
            false,
            "the id of the layout's node whose `shown` it fades, or whose `page` it slides",
        ),
        field(
            "property",
            "string",
            true,
            "`shown`, which fades in as it is shown, taking its room at once, and fades out as it is hidden, keeping \
             its room until it has faded; or a pages node's `page`, which slides: to a higher page the new one comes \
             in from the right, to a lower page from the left",
        ),
        field(
            "secs",
            "number",
            true,
            format!(
                "how long it takes, above 0 and at most {MAX_TRANSITION_SECS} seconds of the system's clock, whatever \
                 the board's clocks do; it starts in the frame the value changes, and one that starts while another \
                 is under way takes over from it"
            ),
        ),
        field(
            "ease",
            "string",
            false,
            "how it goes, one of `eases` but `step`; `in_out` when not given",
        ),
    ]
}

/// What a track or a transition moves (canvas #50): any item, with the properties every item takes, said once
/// (canvas #76); an item of each kind, with the properties of its kind beside those; a layout's node, a pages node, a
/// shape, a group, and a scene's node and light (canvas #56); each with the properties it takes and their types.
pub fn target_fields() -> Vec<FieldInfo> {
    use crate::track::{On, Takes};
    let kinds = crate::Content::KINDS;
    // The properties every item takes, each the same for every kind.
    let common: Vec<&str> = kinds.first().map_or_else(Vec::new, |first| {
        Takes::properties(On::Item(first))
            .into_iter()
            .filter(|property| {
                kinds.iter().all(|kind| {
                    Takes::of(On::Item(kind), property).is_some()
                        && Takes::of(On::Item(kind), property)
                            == Takes::of(On::Item(first), property)
                })
            })
            .collect()
    });
    let typed_but = |on: On<'_>, but: &[&str]| -> String {
        Takes::properties(on)
            .into_iter()
            .filter(|property| !but.contains(property))
            .filter_map(|property| {
                let takes = Takes::of(on, property)?;
                let what = match takes {
                    Takes::Bool => "true or false".to_owned(),
                    Takes::Text(cap) => format!("a string of at most {} bytes", thousands(cap)),
                    Takes::Number(0.0, 1.0) => "a number from 0 to 1".to_owned(),
                    Takes::Number(0.0, _) => "a number of at least 0".to_owned(),
                    Takes::Number(..) => "a number".to_owned(),
                    Takes::Point => "a point [x, y]".to_owned(),
                    Takes::Colour => "a colour, a name or #rrggbb".to_owned(),
                    Takes::Scale => "a number or [sx, sy]".to_owned(),
                    Takes::Triple => "a point [x, y, z]".to_owned(),
                    Takes::Turn => "degrees, a number about y or [x, y, z]".to_owned(),
                    Takes::Scale3 => "a number or [sx, sy, sz]".to_owned(),
                };
                Some(format!("`{property}`, {what}"))
            })
            .collect::<Vec<_>>()
            .join("; ")
    };
    let typed = |on: On<'_>| typed_but(on, &[]);
    let first = kinds.first().copied().unwrap_or_default();
    let its_own: Vec<&str> = Takes::properties(On::Item(first))
        .into_iter()
        .filter(|property| !common.contains(property))
        .collect();
    let mut targets = vec![field(
        "item",
        "object",
        false,
        format!(
            "any item, by `item`, which takes these and those of its kind, `item:<kind>`: {}",
            typed_but(On::Item(first), &its_own)
        ),
    )];
    targets.extend(kinds.iter().map(|kind| {
        let own = typed_but(On::Item(kind), &common);
        field(
            &format!("item:{kind}"),
            "object",
            false,
            if own.is_empty() {
                format!("an item of the kind `{kind}`, by `item`: those of any item, `item`")
            } else {
                format!(
                    "an item of the kind `{kind}`, by `item`: those of any item, `item`, and {own}"
                )
            },
        )
    }));
    targets.extend([
        field(
            "node",
            "object",
            false,
            format!("a layout's node, by `node`, its `id`: {}", typed(On::Node { pages: false })),
        ),
        field(
            "pages",
            "object",
            false,
            format!(
                "a pages node, by `node`: {}, the page it shows in place of its state value's",
                typed(On::Node { pages: true })
            ),
        ),
        field(
            "shape",
            "object",
            false,
            format!(
                "a drawing's shape, by `item` and `shape`, its `id`: {}; a shape is shown unless a track hides it",
                typed(On::Shape { group: false })
            ),
        ),
        field(
            "group",
            "object",
            false,
            format!(
                "a drawing's group, by `item` and `shape`: {}; `move`, `turn` and `scale` as the group's own are",
                typed(On::Shape { group: true })
            ),
        ),
        field(
            "scene_node",
            "object",
            false,
            format!(
                "a scene's node that is no light, by `item` and `shape`, the node's `id` (canvas #56): {}; a point \
                 light, or a light that gives `aim`, takes no `turn`",
                typed(On::SceneNode { light: false, aims: false })
            ),
        ),
        field(
            "scene_light",
            "object",
            false,
            format!(
                "a scene's light, by `item` and `shape`: {}; the `color` of a key is the light's colour, mixed in \
                 linear light",
                typed(On::SceneNode { light: true, aims: false })
            ),
        ),
    ]);
    targets
}

/// The eases of a track or a transition (canvas #50), each by its name.
pub fn ease_fields() -> Vec<FieldInfo> {
    crate::track::Ease::ALL
        .into_iter()
        .map(|ease| {
            let means = match ease {
                crate::track::Ease::Step => {
                    "the key's value holds until the next key; a track's only, and always \
                                             for true or false and strings"
                }
                crate::track::Ease::Linear => "at an even pace; a track's when it gives none",
                crate::track::Ease::In => "slowly at first, cubic",
                crate::track::Ease::Out => "slowly at the end, cubic",
                crate::track::Ease::InOut => {
                    "slowly at both ends, cubic; a transition's when it gives none"
                }
            };
            field(ease.name(), "string", false, means)
        })
        .collect()
}

/// The kinds of chime (canvas #31), each named as the settings file and `status` name it, with its words in the
/// window's "Chimes" menu and what sets it off. A chime is the person's, never an agent's: no request turns one on or
/// plays one, and none is an event.
pub fn chime_fields() -> Vec<FieldInfo> {
    crate::ChimeKind::ALL
        .into_iter()
        .map(|kind| {
            field(
                kind.name(),
                "string",
                false,
                format!(
                    "\"{}\": {}; off until the person turns it on in the window's \"Chimes\" menu, and passed over \
                     while the person types in the canvas, for the board in front of the window that has the focus, \
                     and within two seconds of the last chime",
                    kind.words(),
                    kind.means()
                ),
            )
        })
        .collect()
}

/// The fields of a moment of a `snapshot` (canvas #51), as its `moments` gives each.
pub fn moment_fields() -> Vec<FieldInfo> {
    vec![
        field(
            "clocks",
            "object",
            false,
            format!(
                "positions in beats by the name of a clock the board's document declares, each within {} either side \
                 of 0, taken as a seek takes one: a loop wraps it, and one below 0 is a count-in; a clock left out \
                 stands where it stands now, playing or not",
                thousands(crate::clock::MAX_BEATS)
            ),
        ),
        field(
            "state",
            "object",
            false,
            "values of the board's state by name, each of its name's type, as `state_set` gives them; a name left \
             out has the value it has now",
        ),
    ]
}

/// The fields a `snapshot` carries beside `command` and `board` (canvas #57): `item`, `size`, `moments`, `full` and
/// `look`.
pub fn snapshot_fields() -> Vec<FieldInfo> {
    vec![
        field(
            "item",
            "id",
            false,
            "the one item to draw, alone across the picture; the whole board when left out",
        ),
        field(
            "size",
            "object",
            false,
            format!(
                "{{\"width\", \"height\"}} in pixels, each {} to {}; the window's size when left out, and with two \
                 moments or more the size of each frame",
                Size::MIN,
                Size::MAX
            ),
        ),
        field(
            "moments",
            "array",
            false,
            format!(
                "1 to {} moments to draw the board at, each its clocks at positions and its state with values in \
                 place (see `moments`), without moving the board the person sees: one gives one picture, two or more \
                 a frame for each, left to right in rows, each under a band that names its moment",
                crate::MAX_MOMENTS
            ),
        ),
        field(
            "full",
            "boolean",
            false,
            "whether to draw the board as the full view draws it: a board whose layout has a `pages` node that gives \
             the size of its page shows that node alone, its page fitted to the picture, centred on the full view's \
             letterbox, without the band that asks the person to allow sound; any other board, and an item, as \
             without it; false when left out",
        ),
        field(
            "look",
            "boolean",
            false,
            "whether the answer also says in words what the picture shows of each item, in `items`: where the item \
             is in the picture, how much of it is in sight, what of its content the item leaves out, and how large \
             an image is drawn; of one picture, so not with two moments or more; false when left out",
        ),
    ]
}

/// The fields a `board_apply` carries beside `command` and `board`: the document's `title`, `items`, `layout`,
/// `state`, `keys` and `when`, and `show` and `reset_state`, which say what to do with it.
pub fn apply_fields() -> Vec<FieldInfo> {
    vec![
        field(
            "title",
            "string",
            false,
            format!(
                "the title on the board's tab, at most {} bytes; the board's id when not given",
                thousands(MAX_LABEL_BYTES)
            ),
        ),
        field(
            "items",
            "item[]",
            false,
            format!(
                "the board's items, in their order, each with its content or its content's hash, at most {}; an item \
                 the document does not name is removed",
                thousands(MAX_BOARD_ITEMS)
            ),
        ),
        field(
            "layout",
            "object",
            false,
            "the board's layout, a node whose fields `layout` describes; the default, one column, when not given",
        ),
        field(
            "state",
            "object",
            false,
            format!(
                "the names of the board's state, at most {}, each an id with its starting value, a number, true or \
                 false, or a string, whose type the name keeps, the strings together at most {} bytes; a name the \
                 board holds a value of that type for keeps it, any other starts from its starting value, and a name \
                 not declared is taken away",
                thousands(MAX_STATE_NAMES),
                thousands(MAX_STATE_BYTES)
            ),
        ),
        field(
            "keys",
            "object",
            false,
            format!(
                "the keys the board binds, at most {MAX_KEYS}, each named as egui names it, with `Ctrl+`, `Shift+` or \
                 `Ctrl+Shift+` before it, and the list of actions it runs as the person presses it while the board \
                 is in front and no widget has the keyboard: {{\"ArrowRight\": [{{\"step\": \"slide\"}}]}}"
            ),
        ),
        field(
            "when",
            "when[]",
            false,
            format!(
                "the values the board follows, at most {MAX_WHENS}, each `changes`, a name its `state` declares, and \
                 `do`, the actions run as that value changes, whoever changed it; a change the actions of a `when` \
                 make sets off no `when`"
            ),
        ),
        field(
            "clocks",
            "object",
            false,
            format!(
                "the board's clocks, at most {MAX_CLOCKS}, each a name with its `tempo`, beats a minute from {} to \
                 {}, or an expression of the state that gives one, 60 when not given; its `loop`, [from, to] in \
                 beats, at least 1/{} of a beat long; and its `cues`, at most {MAX_CUES}, each `at` a position or `every` so many beats, at least \
                 1/{}, from `from`, with `do`, the actions run as the running clock passes it. A clock the board has \
                 keeps whether it runs and where it stands while the document declares it",
                crate::clock::MIN_TEMPO,
                crate::clock::MAX_TEMPO,
                crate::clock::EVERY_PARTS,
                crate::clock::EVERY_PARTS
            ),
        ),
        field(
            "tracks",
            "track[]",
            false,
            format!(
                "since 0.1.0: the board's tracks, at most {MAX_TRACKS}, each the keys of one property against one of \
                 its clocks, as `tracks` describes them; the property moves with the clock's position, and a property \
                 a track moves has no live expression"
            ),
        ),
        field(
            "transitions",
            "transition[]",
            false,
            format!(
                "since 0.1.0: the board's transitions, at most {MAX_TRANSITIONS}, as `transitions` describes them: a \
                 pages node's `page` slides, and an item's or a node's `shown` fades, as it changes"
            ),
        ),
        field(
            "show",
            "boolean",
            false,
            "whether the board's tab comes to the front inside the canvas once the call is done",
        ),
        field(
            "reset_state",
            "boolean",
            false,
            "whether every value of the board's state starts again from its starting value, rather than keep the \
             value it has",
        ),
        field(
            "transient",
            "boolean",
            false,
            "since 0.1.0: whether the revision is a refresh, not history, as of a board kept live: the board's next \
             revision takes its place on disk",
        ),
    ]
}

/// The changes a `board_patch` carries, each an object of one key that names it: `put`, `remove`, `set`, `layout`,
/// `title` and `state`, in the order of [`Change::NAMES`](crate::Change::NAMES).
pub fn change_fields() -> Vec<FieldInfo> {
    vec![
        field(
            "put",
            "object",
            false,
            "an item, with its content or its content's hash: one of an id the board has replaces that item in its \
             place, and a new one goes at the end",
        ),
        field(
            "remove",
            "id",
            false,
            "the item of this id goes, and the layout loses it; one the board does not have is no failure",
        ),
        field(
            "set",
            "object",
            false,
            "`item`, an item on the board, with new words in `title`, `caption` or `alt`, each a string, a new \
             `mark`, true or false, or an image's new `marks`, as an item's, or null to take one away; the item keeps \
             its content and its place",
        ),
        field(
            "layout",
            "object",
            false,
            "the board's layout, every item of which must be on the board; null goes back to the default, one column",
        ),
        field("title", "string", false, "the title on the board's tab"),
        field(
            "state",
            "object",
            false,
            format!(
                "names of the board's state, each with its starting value, or with null to declare the name no more \
                 and take its value away; a name the board declares keeps its value when the starting value is of its \
                 type; after it the board declares at most {} names, their strings at most {} bytes together",
                thousands(MAX_STATE_NAMES),
                thousands(MAX_STATE_BYTES)
            ),
        ),
    ]
}

/// The types a value of a board's state may have: `number`, `bool` and `text`, in the order of
/// [`StateType::ALL`](crate::StateType::ALL). A name keeps the type of the starting value its document declares.
pub fn value_types() -> Vec<FieldInfo> {
    vec![
        field(
            "number",
            "number",
            false,
            "a number, never NaN nor infinite; a whole number within 2^53 reads back as it was written, any other \
             as the nearest 64-bit float",
        ),
        field("bool", "boolean", false, "true or false"),
        field(
            "text",
            "string",
            false,
            format!(
                "a string of at most {} bytes of UTF-8; the strings of a board's values, and those of its starting \
                 values, at most {} bytes together",
                thousands(MAX_STATE_TEXT_BYTES),
                thousands(MAX_STATE_BYTES)
            ),
        ),
    ]
}

/// The fields every event has, as `events` answers it: `seq`, `time`, `session`, `board`, `by`, `kind` and
/// `payload`, in the order an event writes them.
pub fn event_fields() -> Vec<FieldInfo> {
    let causes: Vec<String> = By::ALL
        .iter()
        .map(|by| format!("`{}`", by.name()))
        .collect();
    vec![
        field(
            "seq",
            "number",
            true,
            "the event's number in its session's log, from 1, one more for each event, across restarts; pass the \
             last one seen as `since`",
        ),
        field(
            "time",
            "number",
            true,
            "when it happened, in seconds since the Unix epoch, to the millisecond",
        ),
        field(
            "session",
            "id",
            true,
            "the session whose board it happened on",
        ),
        field("board", "id", true, "the board it happened on"),
        field(
            "by",
            "string",
            true,
            format!(
                "what set it off, one of {}: `person`, the person in the canvas's window, whose alone it is; \
                 `stand_in`, input in the person's place on a canvas started for tests; `agent`, an agent's \
                 `state_set` that changed a value a `when` of the board follows; or `clock`, a cue of a clock of the \
                 board. A note says who wrote it with the same names, `agent` for the agent of the board's session",
                causes.join(", ")
            ),
        ),
        field(
            "kind",
            "string",
            true,
            "what happened: one of the kinds `events` lists",
        ),
        field("payload", "object", true, "the fields of its kind"),
    ]
}

/// The kinds of event the canvas of this build sends, each with the fields of its payload: those the protocol has
/// but [`EVENTS_LATER`].
pub fn event_kinds() -> Vec<EventInfo> {
    vec![
        EventInfo {
            kind: "press".to_owned(),
            means: "a button without `do` was pressed; each press is one, and its count goes up in the board's \
                    state as well"
                .to_owned(),
            since: FIRST.to_owned(),
            payload: vec![
                field("item", "id", true, "the button's item"),
                field(
                    "label",
                    "string",
                    true,
                    "the button's label as it was drawn: its live `label`'s when it has one, or as the board's \
                     document gives it",
                ),
            ],
        },
        EventInfo {
            kind: "send".to_owned(),
            means: "a `send` action ran, of an item's `do`, a key's, a `when`'s or a clock's cue, with the values it \
                    names; one of `item`, `key`, `when` and `clock` says what ran it"
                .to_owned(),
            since: FIRST.to_owned(),
            payload: vec![
                field("what", "id", true, "what the board calls it, as the action gives it"),
                field(
                    "values",
                    "object",
                    true,
                    "the values the action names, each with its value as it stood after the actions before it",
                ),
                field(
                    "item",
                    "id",
                    false,
                    "the item whose `do` ran it, as the person pressed, clicked or sent from it",
                ),
                field(
                    "label",
                    "string",
                    false,
                    "with `item`: the words the person saw on it, a button's or a field's label, or another item's \
                     title; left out when it shows none",
                ),
                field(
                    "point",
                    "number[]",
                    false,
                    "with `item`, when a click on an image, a drawing or a scene ran it: where the click fell, on an \
                     image [x, y] in the stored image's own pixels from its top left, each a whole number from 0 to \
                     its width or height less 1, however the image is drawn, on a drawing [x, y] in the drawing's own \
                     units, rounded to 0.001, and on a scene, since 0.1.0, [x, y, z] on the surface the click hit, in \
                     the scene's metres, rounded to 0.001; left out for a click beside the image, the drawing or the \
                     scene, on its title or its caption, and for a click on a scene that hit nothing",
                ),
                field(
                    "shape",
                    "id",
                    false,
                    "with `item`, a drawing, when a click on it ran it: the id of the topmost shape with an id under \
                     the click, its stroke or its fill counted, a shape without one counting as its innermost group \
                     with one; left out when the click fell on no such shape",
                ),
                field(
                    "node",
                    "id",
                    false,
                    "with `point`, a scene's: the id of the innermost node with an id round the surface the click \
                     hit, a solid or a model itself or a group round it, with `at`; left out for the ground, and for \
                     a surface no node with an id holds",
                ),
                field(
                    "at",
                    "number[]",
                    false,
                    "with `node`: [x, y, z], the point the click hit in the node's own space, its `move`, `turn` and \
                     `scale` undone, rounded to 0.001, as a note's `at` takes it",
                ),
                field(
                    "normal",
                    "number[]",
                    false,
                    "with `point`, a scene's: [x, y, z], the normal of the surface hit, facing the camera, in the \
                     scene's space, of length 1, rounded to 0.001",
                ),
                field(
                    "mesh",
                    "string",
                    false,
                    "with `point`, a scene's: the name of the glTF mesh hit, when a model's mesh was hit and its \
                     file names it",
                ),
                field(
                    "link",
                    "id",
                    false,
                    "with `item`, a styled text, when a click on a span that names a link ran it: the link's name, and \
                     `label` is the span's words",
                ),
                field(
                    "key",
                    "string",
                    false,
                    "the key whose actions ran it, as the document binds it",
                ),
                field(
                    "when",
                    "id",
                    false,
                    "the value whose change a `when` follows, whose actions ran it",
                ),
                field(
                    "clock",
                    "id",
                    false,
                    "the clock whose cue ran it, with `beat`; the event says `by` `clock`",
                ),
                field(
                    "beat",
                    "number",
                    false,
                    "with `clock`: the beat of the cue that ran it, its `at`, or the position of an `every` it passed",
                ),
            ],
        },
        EventInfo {
            kind: "note".to_owned(),
            means: "the person wrote a note, on the board, on an item, at a pixel of an image item or at a point \
                    of a scene item, once it is kept; `note_list` lists it with the rest. An agent's own note is no \
                    event, and neither is a note removed"
                .to_owned(),
            since: FIRST.to_owned(),
            payload: vec![
                field(
                    "note",
                    "number",
                    true,
                    "the note's number on its board, from 1, never given again while the board lasts, which a note \
                     that answers it gives as `to`",
                ),
                field(
                    "item",
                    "id",
                    false,
                    "the item it is on; left out for a note on the board",
                ),
                field(
                    "point",
                    "number[]",
                    false,
                    "with `item`, an image: [x, y], the pixel it is at, in the stored image's own pixels from its top \
                     left, as a `send`'s `point`; left out for a note on the item as a whole",
                ),
                field(
                    "at",
                    "number[]",
                    false,
                    "since 0.1.0, with `item`, a scene: [x, y, z], the point it is at, in the space of `node`, as a \
                     `send`'s `at`, or without `node` in the scene's own space, as a `send`'s `point`",
                ),
                field(
                    "node",
                    "id",
                    false,
                    "since 0.1.0, with `at`: the node of the scene whose space `at` is in",
                ),
                field("text", "string", true, "what the person wrote"),
            ],
        },
        EventInfo {
            kind: "rating".to_owned(),
            means: "the person rated the board with the pair in the tab bar of the canvas's window, \"Helpful\" or \
                    \"Not helpful\": once per pick, as pressing the pick that shows again records nothing and the \
                    other one records the change. The pick holds for the revision it was made at, and only while the \
                    canvas runs"
                .to_owned(),
            since: FIRST.to_owned(),
            payload: vec![
                field(
                    "helpful",
                    "boolean",
                    true,
                    "whether the person found the board helpful",
                ),
                field("revision", "number", true, "the board's revision the person rated"),
            ],
        },
        EventInfo {
            kind: "chat".to_owned(),
            means: "the person sent a line in the field of a feed item with `chat`, once it is the feed's entry; \
                    the agent's own lines, which `say` adds, are no event"
                .to_owned(),
            since: FIRST.to_owned(),
            payload: vec![
                field("item", "id", true, "the feed"),
                field(
                    "entry",
                    "number",
                    true,
                    "the entry's number in the feed, from 1, never given again while the board lasts; a board \
                     removed and made again numbers from 1",
                ),
                field(
                    "text",
                    "string",
                    true,
                    format!(
                        "what the person wrote, one line, not blank, at most {} bytes",
                        thousands(MAX_CHAT_LINE_BYTES)
                    ),
                ),
            ],
        },
        EventInfo {
            kind: "restored".to_owned(),
            means: "the person restored an earlier revision of the board from its history in the window: the board \
                    is that revision's document again, as a new revision, its values kept as a `board_apply` keeps \
                    them; read the board again before changing it"
                .to_owned(),
            since: FIRST.to_owned(),
            payload: vec![
                field("from", "number", true, "the revision restored"),
                field(
                    "revision",
                    "number",
                    true,
                    "the board's new revision, which holds it",
                ),
            ],
        },
        EventInfo {
            kind: "archived".to_owned(),
            means: "the person archived the board: it is kept, with no tab in the window, until the person brings it \
                    back or a `board_show` does; a board archived for being left unused makes none"
                .to_owned(),
            since: FIRST.to_owned(),
            payload: Vec::new(),
        },
        EventInfo {
            kind: "removed".to_owned(),
            means: "the person deleted the board in the window, with its revisions, values, notes and feeds, as a \
                    `board_remove` does"
                .to_owned(),
            since: FIRST.to_owned(),
            payload: Vec::new(),
        },
        EventInfo {
            kind: "handed".to_owned(),
            means: "the person handed the agent a content on the board: pasted what the clipboard held, with \
                    Ctrl+V while no field had the keyboard, or dropped a file on the board. The canvas kept it in \
                    its store as it came, without opening it, and `content_get` reads it back by `hash`; several \
                    files at once are an event each. Nothing of the board changes. The store keeps the content \
                    while the session's log keeps the event, and as long as a board names it"
                .to_owned(),
            since: FIRST.to_owned(),
            payload: vec![
                field("how", "string", true, "how it came: `paste` or `drop`"),
                field(
                    "what",
                    "string",
                    true,
                    "what it is: `text`, in UTF-8; `image`, a PNG file; or `file`, a file of the person's disk as \
                     it is, with its `name`",
                ),
                field(
                    "name",
                    "string",
                    false,
                    "a file's name, without its directory; none for a text and an image",
                ),
                field(
                    "item",
                    "id",
                    false,
                    "the item the pointer was over; none beside every item, and when the window was not told \
                     where the pointer is, as for most drops",
                ),
                field("size", "number", true, "the content's length in bytes"),
                field(
                    "hash",
                    "hash",
                    true,
                    "the content's hash, by which `content_get` reads it and an item may name it",
                ),
            ],
        },
    ]
}

/// The keys an action may give, in the order of [`Action::KEYS`](crate::Action::KEYS): `set`, `toggle`, `step`, `send`,
/// `clock` and `sound`, of which an action has exactly one, and what each takes beside it.
pub fn action_fields() -> Vec<FieldInfo> {
    let one = "an action has exactly one of `set`, `toggle`, `step`, `send`, `clock` and `sound`";
    vec![
        field(
            "set",
            "object",
            false,
            format!(
                "values of the board's state, 1 to {MAX_ACTION_NAMES}, each a name with the value it is set to, a \
                 number, true or false, or a string of the name's type, or an expression that gives one, computed \
                 from the values as they stand after the actions before it; {one}"
            ),
        ),
        field(
            "toggle",
            "id",
            false,
            format!("a true or false of the board's state, which it flips; {one}"),
        ),
        field(
            "step",
            "id",
            false,
            format!(
                "a number of the board's state, to which it adds `by`, kept within `min` and `max`; turning a page is \
                 a step of the number a `pages` node shows; {one}"
            ),
        ),
        field(
            "by",
            "number",
            false,
            "with `step`: what is added, a finite number other than 0; 1 when not given",
        ),
        field(
            "min",
            "number",
            false,
            "with `step`: the lowest the number goes; no end below when not given",
        ),
        field(
            "max",
            "number",
            false,
            "with `step`: the highest the number goes, at least `min`; no end above when not given",
        ),
        field(
            "wrap",
            "boolean",
            false,
            "with `step`: whether a step past `max` goes to `min`, and one below `min` to `max`, rather than stop at \
             the end; it needs both",
        ),
        field(
            "send",
            "id",
            false,
            format!(
                "what the board calls an event of the kind `send` that it records for its agent, with the values \
                 `values` names and what ran it; {one}"
            ),
        ),
        field(
            "values",
            "string[]",
            false,
            format!(
                "with `send`: the names of the values it carries, at most {MAX_ACTION_NAMES}, each once, as they \
                 stand after the actions before it; none when not given"
            ),
        ),
        field(
            "clock",
            "id",
            false,
            format!(
                "a clock the board's document declares, which it seeks, then plays, pauses or flips; it needs \
                 `transport`, `seek` or both; {one}"
            ),
        ),
        field(
            "transport",
            "string",
            false,
            "with `clock`: `play`, `pause` or `toggle`, which plays a clock that stands and pauses one that runs; with \
             `sound`, which it needs: `play`, which plays the sound from the start, again from the start while it \
             plays, `stop`, or `toggle`, which plays a quiet sound and stops one that plays",
        ),
        field(
            "seek",
            "expression",
            false,
            format!(
                "with `clock`: the position it goes to first, in beats, a number within {MAX_BEATS} either side of \
                 0, or an expression that gives one; a seek passes no cue",
                MAX_BEATS = crate::clock::MAX_BEATS
            ),
        ),
        field(
            "sound",
            "id",
            false,
            format!(
                "a sound item of the board, which it plays, stops or flips as `transport` says; nothing sounds on a \
                 board before the person allows it there, by their own direct press, never by a `when`, and a play \
                 before that makes no sound and asks them; {one}"
            ),
        ),
    ]
}

/// What runs a list of actions: `do`, an item's own; and `keys` and `when`, a document's. Each list runs in its order,
/// in the frame it is set off, and every event its `send`s record says in `by` what set it off.
pub fn trigger_fields() -> Vec<FieldInfo> {
    vec![
        field(
            "do",
            "action[]",
            false,
            "an item's: run as the person presses a button, presses Enter in a field of one line or Ctrl+Enter in one \
             of several, or clicks a text, a Markdown, an image, a table, a styled text, a code view, a drawing or a \
             3D view, whose click picks a point of its scene; a button with `do` records no `press`, and may leave \
             out `value`. A click on a span of a styled text that names one of its item's `links` runs that link's \
             actions in its place, and a click on a 3D view's node that gives `do`, or on what the node holds, the \
             `do` of the innermost such node round the surface hit",
        ),
        field(
            "keys",
            "object",
            false,
            "a document's: each key with the actions it runs as the person presses it while the board is in front, \
             the canvas has the keyboard and no widget has it",
        ),
        field(
            "when",
            "when[]",
            false,
            "a document's: each `changes`, a value, with `do`, the actions run as that value changes, whoever \
             changed it, the person, the stand-in, an agent's `state_set` or an action; a change the actions of a \
             `when` make sets off no `when`, so that no loop can form",
        ),
        field(
            "cues",
            "cue[]",
            false,
            format!(
                "a clock's: each `at` a position, or `every` so many beats from `from`, with `do`, the actions run as \
                 the running clock passes it, once each pass and again each time its loop comes round; a seek or a \
                 play passes none, and after late frames at most {MAX_CUES_A_FRAME} run in one frame. Their events \
                 say `by` `clock`"
            ),
        ),
    ]
}

/// The field every kind has besides its own: `hash`, which names a content the store holds in place of `what`, the
/// field or fields that carry the kind's content.
fn hash_field(what: &str, holds: &str) -> FieldInfo {
    field(
        "hash",
        "hash",
        false,
        format!(
            "in place of {what}: the hash of {holds} the canvas's store holds, as `content_put` answers it, so \
             that the content travels once"
        ),
    )
}

/// A control's `label`: words it shows, which `where` says.
fn label_field(required: bool, r#where: &str) -> FieldInfo {
    field(
        "label",
        "string",
        required,
        format!("{where}, at most {} bytes", thousands(MAX_LABEL_BYTES)),
    )
}

/// A control's `value`: the name of the value of the board's state that it shows and changes, of the type `of`.
fn value_field(of: &str, does: &str) -> FieldInfo {
    field(
        "value",
        "id",
        true,
        format!("the name of the value it {does}, which the board's `state` declares, {of}"),
    )
}

/// The limits every control keeps: its `value`, of the type `of`, and its words, `words`.
fn control_limits(of: &str, words: &str, more: Vec<String>) -> Vec<String> {
    more.into_iter()
        .chain([
            format!("`value` a name the board's `state` declares, of {of}"),
            format!("{words} at most {} bytes", thousands(MAX_LABEL_BYTES)),
        ])
        .collect()
}

/// The kinds the person operates, controls, in the order of [`Control::KINDS`](crate::Control::KINDS). Each shows a
/// value of its board's state and changes it in the frame the person touches it, without the agent.
fn control_kinds() -> Vec<KindInfo> {
    vec![
        kind(
            "button",
            "a button with its label; each press adds 1 to its value, so that the agent sees a press as the count \
             going up, and is a `press` event, which `events` brings the agent; a button whose item has `do` runs \
             its actions in place of the event",
            vec![
                label_field(true, "the words on the button"),
                field(
                    "value",
                    "id",
                    false,
                    "the name of the value it counts the presses in, which the board's `state` declares, a number; \
                     it may be left out when the item has `do`, and then it counts none",
                ),
            ],
            control_limits("a number", "`label`", vec![]),
        ),
        kind(
            "toggle",
            "a checkbox with its label, ticked while its value is true; a click flips the value",
            vec![
                label_field(false, "words beside the checkbox"),
                value_field("true or false", "shows and flips"),
            ],
            control_limits("true or false", "`label`", vec![]),
        ),
        kind(
            "choice",
            "its options, side by side as buttons or one per line as radio buttons, with the one equal to its value \
             selected, and none when no option is; a click on an option sets the value to the option's",
            vec![
                label_field(false, "words above the options"),
                value_field(
                    "of the type of the options",
                    "shows and sets, a number or a string",
                ),
                field(
                    "options",
                    "option[]",
                    true,
                    "the options, in order: each the number or the string it sets, or an object of that `value` and \
                     a `label`, the words shown in its place; all numbers or all strings, no two the same",
                ),
                field(
                    "style",
                    "string",
                    false,
                    "`buttons`, the options side by side, the default; or `list`, one per line as radio buttons",
                ),
            ],
            control_limits(
                "the type of the options",
                "`label` and each option's `label`",
                vec![format!(
                    "1 to {} options, all numbers or all strings, no two the same, each string at most {} bytes",
                    crate::control::Choice::MOST_OPTIONS,
                    thousands(MAX_STATE_TEXT_BYTES)
                )],
            ),
        ),
        kind(
            "slider",
            "a slider from `min` to `max`, with its value beside it; a value out of the range shows at the nearer end \
             and is not changed, and a move sets a value within the range, on the step",
            vec![
                label_field(false, "words above the slider"),
                value_field("a number", "shows and sets"),
                field("min", "number", true, "the least value it sets, at its left end"),
                field("max", "number", true, "the most value it sets, at its right end"),
                field(
                    "step",
                    "number",
                    false,
                    "the step between the values it sets, counted from `min`; any value within the range when not \
                     given",
                ),
            ],
            control_limits(
                "a number",
                "`label`",
                vec!["`min` below `max`, both finite; `step`, when given, above 0".to_owned()],
            ),
        ),
        kind(
            "number",
            "the value in a box that the person drags left or right to change it, or clicks to type a number into, \
             which counts once Enter is pressed or the box is left",
            vec![
                label_field(false, "words beside the box"),
                value_field("a number", "shows and sets"),
                field("min", "number", false, "the least value it sets; none when not given"),
                field("max", "number", false, "the most value it sets; none when not given"),
                field(
                    "step",
                    "number",
                    false,
                    "the step between the values it sets, counted from `min`, or from 0 without one, and how much a \
                     drag of one point changes the value; when not given, a drag of one point changes it by 1 and \
                     any value may be typed",
                ),
            ],
            control_limits(
                "a number",
                "`label`",
                vec![
                    "`min` and `max` finite, and `min` at most `max` when both are given; `step`, when given, above 0"
                        .to_owned(),
                ],
            ),
        ),
        kind(
            "field",
            "a box the person types text into, of one line or several; the value follows the text as it is typed",
            vec![
                label_field(false, "words above the box"),
                value_field("a string", "shows and sets"),
                field(
                    "lines",
                    "number",
                    false,
                    format!(
                        "how many lines the box shows, 1 to {}: a box of one line takes no line end, a box of \
                         several takes them; 1 when not given",
                        crate::control::Field::MOST_LINES
                    ),
                ),
                label_field(false, "words shown, greyed, while the text is empty")
                    .renamed("placeholder"),
            ],
            control_limits(
                "a string",
                "`label` and `placeholder`",
                vec![
                    format!("1 to {} `lines`", crate::control::Field::MOST_LINES),
                    format!(
                        "the text at most {} bytes, and the board's strings at most {} bytes together: past them the \
                         box takes no more",
                        thousands(MAX_STATE_TEXT_BYTES),
                        thousands(MAX_STATE_BYTES)
                    ),
                ],
            ),
        ),
        kind(
            "transport",
            "a clock's transport with its label: one button that plays the clock while it stands and pauses it while \
             it runs, the clock's position in beats to one decimal, and a slider that seeks it, over `range` or the \
             clock's loop; it shows no value of the board's state, and the person's use of it is no event",
            vec![
                label_field(false, "words beside it"),
                field(
                    "clock",
                    "id",
                    true,
                    "the name of the clock it plays, pauses and seeks, which the board's `clocks` declares",
                ),
                field(
                    "range",
                    "number[]",
                    false,
                    format!(
                        "[from, to] in beats, `from` below `to`, each within {} either side of 0: the ends of its \
                         slider; the clock's loop when not given, and no slider when the clock has none",
                        crate::clock::MAX_BEATS
                    ),
                ),
            ],
            vec![
                "`clock` a name the board's `clocks` declares".to_owned(),
                format!(
                    "`range` within {} beats either side of 0, `from` below `to`",
                    crate::clock::MAX_BEATS
                ),
                format!("`label` at most {} bytes", thousands(MAX_LABEL_BYTES)),
            ],
        ),
    ]
}

impl FieldInfo {
    /// The same field under another name.
    fn renamed(self, name: &str) -> Self {
        Self {
            name: name.to_owned(),
            ..self
        }
    }
}

/// Every kind an item can be, in the order of [`Content::KINDS`](crate::Content::KINDS): the six that show what the
/// agent puts, and the controls the person operates.
pub fn kinds() -> Vec<KindInfo> {
    let content = bytes(MAX_CONTENT_BYTES);
    // A picture, a sound and a model may be larger in the store, put in parts (canvas #60).
    let parted = bytes(usize::try_from(MAX_PARTED_BYTES).unwrap_or(usize::MAX));
    let or_hash = "; or `hash` in its place";
    // An image's base64 is what the cap of a call is made for; a text's escapes are not.
    let call = format!(
        "the whole call that carries it at most {} bytes, an `item_put`, or a `board_apply` or `board_patch` with \
         all else it carries, in which JSON writes each line end, tab, quote and backslash of the text in two bytes \
         and each other control character in six",
        thousands(MAX_LINE_BYTES)
    );
    let spans_together = format!(
        "the styled texts and code views one `board_apply` or `board_patch` carries in the call hold at most {} \
         spans together, counted as each counts its own; one named by its hash is not counted",
        thousands(MAX_SPANS)
    );
    let colors = {
        let names: Vec<&str> = ColorName::ALL.iter().map(|name| name.name()).collect();
        format!(
            "a name the canvas shades for its theme, one of {}, or #rrggbb, drawn as given",
            names.join(", ")
        )
    };
    vec![
        kind(
            "text",
            "the text as written, in a fixed-width font; a very long text shows its beginning",
            vec![
                field("text", "string", true, format!("the text{or_hash}")),
                hash_field("`text`", "a UTF-8 text"),
            ],
            vec![format!("at most {content} of UTF-8"), call.clone()],
        ),
        kind(
            "markdown",
            "the Markdown rendered: headings, emphasis, inline code and code blocks, lists, quotes, rules, and \
             links, which show where they lead and are never opened",
            vec![
                field(
                    "markdown",
                    "string",
                    true,
                    format!("the Markdown source{or_hash}"),
                ),
                hash_field("`markdown`", "a UTF-8 Markdown source"),
            ],
            vec![format!("at most {content} of UTF-8"), call.clone()],
        ),
        kind(
            "image",
            "the image, scaled down to fit the board; the canvas keeps the file whole",
            vec![
                field(
                    "image",
                    "base64",
                    true,
                    format!("the PNG or JPEG file{or_hash}"),
                ),
                hash_field("`image`", "a PNG or JPEG file"),
                field(
                    "alt",
                    "string",
                    false,
                    format!(
                        "words that stand in for the image where it cannot be seen, at most {} bytes",
                        thousands(MAX_LABEL_BYTES)
                    ),
                ),
            ],
            vec![
                format!(
                    "a PNG or JPEG file of at most {content} carried in its item, or of at most {parted} in the \
                     store, named by `hash`, which `content_part` puts in parts"
                ),
                format!(
                    "at most {} pixels a side and {} pixels in all, as it unpacks",
                    thousands(MAX_IMAGE_SIDE),
                    thousands(MAX_IMAGE_PIXELS)
                ),
                format!(
                    "its item's `marks` at most {MAX_MARKS}, the words of each at most {} bytes, and a board's images' \
                     at most {} together",
                    thousands(MAX_LABEL_BYTES),
                    thousands(MAX_BOARD_MARKS)
                ),
            ],
        ),
        kind(
            "table",
            "the table in rows and columns; a very long table shows its first rows",
            vec![
                field(
                    "columns",
                    "string[]",
                    true,
                    "the columns' names, left to right; or `hash` in place of `columns` and `rows`",
                ),
                field(
                    "rows",
                    "cell[][]",
                    true,
                    "the rows, top to bottom, each with one cell per column; a cell is null, true or false, a number, \
                     or a string. A whole number within 64 bits stays exact; any other number is read as the nearest \
                     64-bit float; or `hash` in place of `columns` and `rows`",
                ),
                hash_field(
                    "`columns` and `rows`",
                    "a table, the JSON object of its columns and rows,",
                ),
            ],
            vec![
                format!("at most {} columns", thousands(MAX_TABLE_COLUMNS)),
                format!(
                    "at most {} cells, each row counting as one cell more",
                    thousands(MAX_TABLE_CELLS)
                ),
                format!("at most {content} as the JSON object of its columns and rows"),
                format!(
                    "the tables one `board_apply` or `board_patch` carries in the call at most {} cells together, \
                     each row counting as one cell more; a table named by its hash is not counted",
                    thousands(MAX_TABLE_CELLS)
                ),
            ],
        ),
        kind(
            "styled",
            "the spans as one wrapped flow, each in its colour and over its background, strong, slanted, \
             monospaced or larger as it says, in the body font; a line end in a span breaks the line; a very long \
             styled text shows its beginning",
            vec![
                field(
                    "spans",
                    "span[]",
                    true,
                    format!(
                        "the runs of words, in their order, each an object: `text`, its words, which may be empty; \
                         and, each optional, `color`, {colors}, the theme's text colour when left out; \
                         `background`, a colour of the same kinds, a name drawn as a faint tint of its hue; `strong`, \
                         true for the theme's strong text colour, which a `color` overrides; `italic`, true for \
                         slanted words; `mono`, true for the monospaced font; `size`, {MIN_SPAN_SIZE} to \
                         {MAX_SPAN_SIZE} times the body size, 1 when left out; and `link`, the name of one of the \
                         item's `links`, drawn underlined in the theme's link colour or its own `color`, a click on \
                         which runs the link's actions in place of the item's `do`; or `hash` in place of `spans`",
                    ),
                ),
                hash_field("`spans`", "a styled text, the JSON object of its spans,"),
            ],
            vec![
                format!("at most {} spans", thousands(MAX_SPANS)),
                format!("at most {MAX_LINKS} links on its item"),
                format!("at most {content} as the JSON object of its spans"),
                spans_together.clone(),
                call.clone(),
            ],
        ),
        kind(
            "code",
            "the lines in the monospaced font, one row each, never wrapped, beside their numbers, on the theme's code \
             background; a diff's added lines tinted green and its removed lines red, with the old file's number, \
             the new file's and a sign; a marked line tinted in the accent colour, with its mark's words after the \
             first line it marks; a rule above a line whose numbers jump; a view wider than the board scrolls \
             sideways",
            vec![
                field(
                    "lines",
                    "line[]",
                    true,
                    format!(
                        "1 to {} lines, top to bottom, none holding a line end, each a string; an array of spans, \
                         each `text` with `color`, `background`, `strong` and `italic` as a styled text's take them; \
                         or an object of `text` or `spans`, exactly one, with, in a diff only, `change`, `added` or \
                         `removed`, and `old` and `new`, the numbers the line has in the old file and in the new one, \
                         from which the lines after it count on; or `hash` in place of `lines`, `first`, `diff` and \
                         `marks`",
                        thousands(MAX_CODE_LINES)
                    ),
                ),
                field(
                    "first",
                    "number",
                    false,
                    format!(
                        "the number of the first line, a whole number from 0 to {}, 1 when left out; the lines count \
                         on from it, one a line; in a diff, the first number of both files",
                        thousands(MAX_LINE_NUMBER)
                    ),
                ),
                field(
                    "diff",
                    "boolean",
                    false,
                    "whether the view is a diff, false when left out: each line has two numbers, the old file's and \
                     the new one's; an added line counts the new one only, a removed line the old one only, and \
                     every other line both",
                ),
                field(
                    "marks",
                    "mark[]",
                    false,
                    format!(
                        "marked lines, at most {MAX_MARKS}, each `line`, a line's number, or `lines`, [first, last], \
                         in the view's numbers, the new file's in a diff, covering the lines between, a diff's \
                         removed lines too; and `label`, optional, words drawn after the first line it marks, cut \
                         to 40 characters and whole while the pointer is over that line, at most {} bytes. A mark of \
                         lines the view lacks shows nothing",
                        thousands(MAX_LABEL_BYTES)
                    ),
                ),
                hash_field(
                    "`lines`, `first`, `diff` and `marks`",
                    "a code view, the JSON object of its fields,",
                ),
            ],
            vec![
                format!(
                    "1 to {} lines, and at most {} spans, each line given as a string or as no spans counting as one",
                    thousands(MAX_CODE_LINES),
                    thousands(MAX_SPANS)
                ),
                format!(
                    "at most {MAX_MARKS} marks, the words of each at most {} bytes",
                    thousands(MAX_LABEL_BYTES)
                ),
                format!("at most {content} as the JSON object of its fields"),
                spans_together,
                call.clone(),
            ],
        ),
        kind(
            "draw",
            "a 2D scene of shapes in the drawing's own units, its view box fitted into its size and centred, as SVG's \
             xMidYMid meet, at most 2,048 points a side and narrowed to the board, keeping its shape, as an image is; \
             each shape drawn in its order over the ones before it, its \
             fill under its stroke, in its colours and opacity; a shape with neither stroke nor fill, its groups' \
             counted, stroked in the theme's text colour, and a text without a fill drawn in it. The pointer over a \
             shape with a `tip` shows its words. A click on the drawing runs the item's `do`, whose `send`s carry \
             where it fell in the drawing's units as `point`, and the id of the shape it fell on as `shape`",
            vec![
                field(
                    "view",
                    "number[]",
                    true,
                    "the drawing's units, as an SVG viewBox: [x, y, w, h], the top left corner and the width and \
                     height, both at least 0.000001; y grows downward; or `hash` in place of `view`, `size` and \
                     `shapes`",
                ),
                field(
                    "size",
                    "number[]",
                    false,
                    "the size it is drawn at, [w, h] in points, held to 2,048 points on its longer side and narrowed \
                     to the board's width, both keeping its shape, never scaled up past it; the view's width and \
                     height taken as points when left out. A view of another shape is fitted into it as SVG's \
                     default, xMidYMid meet, does: scaled by the smaller of the two ratios and centred",
                ),
                field(
                    "shapes",
                    "shape[]",
                    true,
                    format!(
                        "the shapes, drawn in their order, each an object of exactly one geometry key: `line`, [x1, \
                         y1, x2, y2]; `polyline`, 2 points or more, [[x, y], ...]; `polygon`, 3 points or more, \
                         closed, whose edges do not cross; `rect`, [x, y, w, h], with `radius` for rounded corners; \
                         `circle`, [cx, cy, r]; `arc`, [cx, cy, r, from, to], the angles in degrees clockwise from \
                         the x axis, at most 360 apart, turning from `from` to `to`, clockwise when `to` is greater \
                         and counterclockwise when it is less, whose fill fills the slice to the centre, or with \
                         `inner`, a radius below r, the band between, and whose stroke draws its curve alone, the \
                         slice's outline with a fill, and the band's with `inner`, filled or not; `curve`, 3 points, a quadratic Bézier curve, or 4, a \
                         cubic one, whose fill fills it closed by the line between its ends; `text`, one line of \
                         words, with `at`, [x, y], `size`, its height in units, {TEXT_SIZE} when left out, `align`, \
                         `left`, `center` or `right`, and `valign`, `top`, `middle` or `bottom`, both centred when \
                         left out, in the colour of its `fill`, and `background`, a colour of the kinds `stroke` \
                         takes, below, drawn behind the words as the canvas measures them, a quarter of their height \
                         larger on each side, its corners rounded, at the shape's `opacity`, so that a label reads \
                         over a picture without its width guessed; `group`, a list of shapes, with `move`, [dx, dy], \
                         `turn`, degrees clockwise, and `scale`, a number or [sx, sy], each optional, applied as \
                         SVG's translate, rotate and scale, in that order, round the group's origin, at most \
                         {MAX_GROUP_DEPTH} groups deep. And, each optional: `id`, unique in the item, its groups \
                         included, of an item's id's form; `stroke`, {colors}; `stroke_width`, in the drawing's \
                         units, scaled with it, 1 when left out; `fill`, a colour of the same kinds; `opacity`, 0 to \
                         1, 1 when left out; `arrow` on a line, a polyline, an arc or a curve, `start`, `end` or \
                         `both`, a head in the stroke's colour sized from its width, each of two at most half the \
                         line, shorter and narrower where it has less room; and `tip`, words shown while the pointer \
                         is over the shape, at most {} bytes. A group's `stroke`, `stroke_width`, `fill` and `tip` \
                         are its shapes' when they give none, and its `opacity` multiplies theirs. A line and a \
                         polyline have no area: a fill does not fill them, nor keep them from the default stroke. A \
                         shape with no geometry key, two, or a field no shape takes does not read: `bad_request` in \
                         a call, `bad_document` in a document `canvas board apply` or `canvas board patch` reads, \
                         and `bad_content` read from a file or the store; a field its geometry does not take is \
                         `bad_content`. Or `hash` in place of `view`, `size` and `shapes`",
                        thousands(MAX_LABEL_BYTES)
                    ),
                ),
                hash_field(
                    "`view`, `size` and `shapes`",
                    "a drawing, the JSON object of its fields,",
                ),
            ],
            vec![
                format!(
                    "at most {} shapes, its groups and what they hold counted, groups at most {MAX_GROUP_DEPTH} deep",
                    thousands(MAX_DRAW_SHAPES)
                ),
                format!(
                    "at most {} points a shape, a polyline's, a polygon's or a curve's, and {} points together, a \
                     line counting two and each other shape but a group one",
                    thousands(MAX_SHAPE_POINTS),
                    thousands(MAX_DRAW_POINTS)
                ),
                format!(
                    "the drawings one `board_apply` or `board_patch` carries hold at most {} shapes and {} points \
                     together, in one call, counted as each counts its own; one named by its hash is not counted",
                    thousands(MAX_DRAW_SHAPES),
                    thousands(MAX_DRAW_POINTS)
                ),
                "its numbers finite and at most 1,000,000 in magnitude".to_owned(),
                format!(
                    "a text's words and a tip at most {} bytes",
                    thousands(MAX_LABEL_BYTES)
                ),
                format!("at most {content} as the JSON object of its fields"),
                call,
            ],
        ),
        kind(
            "sound",
            "a button that plays the sound and stops it, its label and its length, as m:ss.s, beside it; while it \
             plays, the button stops it. The person's press plays it from the start and allows sound on the board. \
             Nothing sounds on a board before the person allows it there, by their own direct press of a sound's \
             button, of an item whose `do` or link plays one, of a key the board binds to one, or of \"Allow sound \
             here\", never by a `when`, until the canvas ends, or before the settings file allows every board: a \
             play before that makes no sound, and the board shows \"This board tried to play a sound.\" under its \
             title, with that button. A sound stops when its item is removed, put as another kind, or put with \
             another `hash`, `tone`, `synth` or `loop`, and when its board is removed; any other change of its item \
             keeps it playing, and a new `volume` applies as it plays. A sound item that anything of the board names \
             is not removed, nor put as another kind",
            vec![
                field(
                    "tone",
                    "object",
                    true,
                    format!(
                        "a tone the canvas makes: `shape`, `sine`, `square`, `triangle` or `click`; `hz`, from {} to \
                         {}; and `secs`, from {} to {}, which a click may leave out, for {} Hz and {} s, and every \
                         other shape gives. Its peak, at a `volume` of 1, is half of full scale; it fades in and out \
                         over 5 ms, and a click rises in 0.5 ms and dies away with no fade at its end; or `hash` in \
                         its place",
                        crate::sound::MIN_TONE_HZ,
                        crate::sound::MAX_TONE_HZ,
                        crate::sound::MIN_TONE_SECS,
                        crate::sound::MAX_TONE_SECS,
                        crate::sound::CLICK_HZ,
                        crate::sound::CLICK_SECS,
                    ),
                ),
                field(
                    "hash",
                    "hash",
                    false,
                    "the hash of a WAV, its samples PCM of 8, 16, 24 or 32 bits or 32-bit floats, or of an OGG \
                     Vorbis, that the canvas's store holds, as `content_put` answers it; read when the item is put, \
                     its format, length, sample rate and channels, and decoded as it plays; the item gives `hash`, \
                     `tone` or `synth`",
                ),
                field(
                    "synth",
                    "object",
                    false,
                    format!(
                        "a synth's note (canvas #65): `patch`, a symbios-audio `AudioPatch` as its JSON, `{{\"seed\": \
                         0, \"graph\": {{\"nodes\": [...], \"output\": 0}}}}`, at most {} bytes, read as the item is \
                         put and bounded as symbios-audio bounds a patch from elsewhere; `note`, a MIDI note number \
                         from 0 to 127, {} for the patch's own pitch; `secs`, how long the note is held, from {} to {}, \
                         {} when left out; `release`, how long it rings after, from 0 to {}, 0 when left out; and \
                         `velocity`, from 0 to 1, 1 when left out. Each number may be the name of a number of the \
                         board's state, held to its range. The canvas bakes the note in the background, retuned so \
                         that its length stays, its last 5 ms faded out, at 48 kHz in one channel, and plays it as a \
                         file; a play takes the note its values ask for as it plays, and waits for its bake when that \
                         is not done; a change of a value bakes it again, and a sound that plays goes on as it was \
                         baked. A play placed on a clock's beat takes the values as it is placed, ahead of its beat. \
                         Its length on the board is its note's at its fields' defaults, a name read as its default. A \
                         canvas built without its `audio` feature refuses a synth, and `describe`'s `lacks` says so",
                        thousands(crate::sound::MAX_SYNTH_PATCH),
                        crate::sound::SYNTH_NOTE,
                        crate::sound::MIN_TONE_SECS,
                        crate::sound::MAX_SYNTH_SECS,
                        crate::sound::SYNTH_SECS,
                        crate::sound::MAX_SYNTH_RELEASE,
                    ),
                ),
                label_field(false, "words beside its button"),
                field(
                    "loop",
                    "boolean",
                    false,
                    "whether it plays again from the start each time it ends, until it is stopped; false when left \
                     out",
                ),
                field(
                    "volume",
                    "number",
                    false,
                    "its gain, from 0, silent, to 1, the sound as it is; 1 when left out",
                ),
            ],
            vec![
                format!(
                    "a file at most {parted}, in the store, which `content_part` puts in parts past {content}; a \
                     sound that plays holds its file in memory"
                ),
                format!(
                    "a file that plays at most {} seconds once, a day",
                    thousands(u64::from(MAX_SOUND_SECS))
                ),
                format!(
                    "at most {MAX_SOUNDS} sounds at once in the canvas, its boards together: a sound that starts past \
                     it stops the one that started first"
                ),
            ],
        ),
        kind(
            "scene",
            "a 3D view: nodes placed in metres, y up, models the canvas's store holds and solids, lit by the scene's \
             lights, or by the neutral sun when it has none, and an ambient light, over a quiet ground that receives \
             shadows, seen through an orbit camera and drawn in a panel of the scene's size, at most 2,048 points a \
             side and narrowed to the board, keeping its shape. It says \"loading\" until its models are ready; a \
             canvas without a renderer draws a plain panel that names its nodes and models. Held as it is put: its \
             models are read from the store when it is, and `board_get` gives each model's facts and the bounds of \
             what the scene shows, its models and solids",
            vec![
                field(
                    "nodes",
                    "scene_node[]",
                    true,
                    format!(
                        "the scene's nodes, 1 to {}, its groups and what they hold counted, each exactly one of: \
                         `model`, the hash of a GLB, or of a glTF whose buffers and images are inside it as `data:` \
                         URIs or are files the store holds, named in its `uri`s by their store names, `<hash>.bin` \
                         for a buffer and `<hash>.png` or `<hash>.jpg` for an image, that the canvas's store holds, \
                         with `lights`, true to load the model's own `KHR_lights_punctual` lights casting no \
                         shadows, or {{\"shadows\": true}} casting shadows, none when left out or false, its cameras \
                         never; \
                         a solid, centred on its origin, `box` [w, h, d], \
                         `sphere` r, `cylinder` [r, h], `cone` [r, h], its tip up, or `plane` [w, d], facing up, \
                         with `color`, a light grey when left out, `roughness`, 0 to 1, 0.5 when left out, \
                         `metallic`, 0 to 1, and `unlit`, true to draw its colour as it is; a `light`, `sun`, \
                         `point` or `spot`, with `color`, its name's light shade whatever the theme, `strength`, a \
                         factor of the neutral light of its kind, 1 when left out, `range` in metres for a point or a \
                         spot light, {} when left out, `angle` for a spot light, degrees from its axis to its cone's \
                         edge, above 0 to 90, {} when left out, `aim`, the point a sun or a spot light shines at, in \
                         place of its `turn`, and `shadows`, true for a sun and false for the others when left out; \
                         or a `group` of nodes, at most {} deep. {grown} Every node takes, each optional, `id`, unique \
                         in the item, groups included, of an item's id's form; `move`, [x, y, z]; `turn`, degrees, a number \
                         about y, or [x, y, z] applied about the parent's x, then y, then z; and `scale`, a number or \
                         [sx, sy, sz]. A sun without `aim` shines from where the neutral sun does, a spot light \
                         straight down, each turned by its `turn`. Each number of a node's `move`, `turn` and \
                         `scale`, and a light's `strength`, is a number or the name of a number the board's state \
                         declares, which the node follows as the value changes, and a track moves each of them that \
                         names none. A model, a solid or a group with an `id` takes `do`, the actions a click on it \
                         runs in place of the item's, and `drag`, true to let the person move it with a drag in the \
                         horizontal plane through the point pressed, which writes its `move`, three names, as it goes; \
                         a model takes `animation`, {{\"name\": the name of one of its model's animations, \"clock\": \
                         a clock the board's document declares}}, posed at its clock's position in beats taken as \
                         seconds, round the animation's length. A node with no geometry key, two, or a field no node \
                         takes does not read; a field its geometry does not take is `bad_content` at its place",
                        thousands(crate::scene::MAX_SCENE_NODES as u64),
                        crate::scene::LAMP_RANGE,
                        crate::scene::SPOT_ANGLE,
                        crate::draw::MAX_GROUP_DEPTH,
                        grown = grown_nodes(),
                    ),
                ),
                field(
                    "camera",
                    "object",
                    false,
                    format!(
                        "the camera, which orbits its target, each field optional: `yaw`, degrees about y, 0 looking \
                         from +z toward -z, growing toward +x; `pitch`, degrees above the horizontal, -{max} to \
                         {max}; `distance` from the target, above 0; `target`, [x, y, z]; and `fov`, the vertical \
                         field of view in degrees, {} to {}. What it leaves out frames the scene's bounds, its models \
                         and solids, no light and no ground: the target at their centre, the distance at which the \
                         sphere round them fills the view, yaw {}, pitch {} and fov {}. Each of `yaw`, `pitch`, \
                         `distance` and each element of `target` is a number, where the camera starts, or the name of \
                         a number the board's state declares, which the camera follows both ways, as a slider follows \
                         its `value`: the view shows the camera the values say, and the person's orbit (a drag), pan \
                         (a right or Shift drag) and zoom (Ctrl and the wheel, a pinch, or the wheel once the person \
                         pressed on the view, until the pointer leaves it), or the keys once Tab reaches the view \
                         (arrows orbit, Shift and arrows pan, + and - zoom, Home goes back), set them as the person's \
                         change, with no event: the yaw wrapped to -180 to 180, the pitch held within its range, the \
                         distance above 0. A named pitch or distance out of its range is drawn held within it. Two \
                         views that name the same values turn together. The person's turn of a camera given as \
                         numbers is the window's own, kept while the camera stays as it was put, never read back. A \
                         double-click, or Home, brings the camera back to where it starts, a named value to its \
                         starting value. A name the state does not declare is `no_such_state` at its place, such as \
                         `items[2].content.camera.yaw`, and one of another type than a number `bad_document`. A \
                         track by `item` moves `yaw`, `pitch`, `distance` and `target` where they name no value, in \
                         place of the person's turn",
                        crate::scene::FOV_RANGE[0],
                        crate::scene::FOV_RANGE[1],
                        crate::scene::SCENE_YAW,
                        crate::scene::SCENE_PITCH,
                        crate::scene::SCENE_FOV,
                        max = crate::scene::MAX_PITCH,
                    ),
                ),
                field(
                    "size",
                    "number[]",
                    false,
                    "the size it is drawn at, [w, h] in points, held to 2,048 points on its longer side and narrowed \
                     to the board's width, both keeping its shape; [640, 400] when left out",
                ),
                field(
                    "background",
                    "string",
                    false,
                    format!("the colour behind the scene, {colors}; the theme's faint background when left out"),
                ),
                field(
                    "ground",
                    "object",
                    false,
                    format!(
                        "the ground, a disc that receives shadows and casts none: false for none, or each field \
                         optional, `color`, {colors}, a quiet grey when left out, `y`, the height it lies at, the \
                         lowest of the scene's bounds when left out, and `radius`, above 0, round the centre of the \
                         bounds, {} times their radius when left out; the neutral ground when left out",
                        crate::scene::GROUND_REACH
                    ),
                ),
                field(
                    "ambient",
                    "number",
                    false,
                    "the ambient light, a factor of the neutral one, at least 0: 0 for none; 1 when left out",
                ),
                field(
                    "tonemapping",
                    "boolean",
                    false,
                    format!(
                        "whether the colours are tonemapped, as natural light is drawn, which keeps bright light \
                         from clipping and draws a colour a few steps off what it gives; false draws each colour \
                         exactly as given, for diagrams, best with `unlit` solids or soft light. A scene with no \
                         light node is lit by the neutral sun, from yaw {} and {} degrees up, casting shadows; any \
                         light node takes its place, and so does a model node whose lights load and whose model \
                         holds one. True when left out",
                        crate::scene::SUN_YAW,
                        crate::scene::SUN_ELEVATION
                    ),
                ),
                field(
                    "orbit",
                    "boolean",
                    false,
                    "whether the person turns the camera, by hand or by keys: false keeps the person's hand off it, \
                     and the view takes no input; true when left out",
                ),
            ],
            vec![
                format!(
                    "at most {} nodes, groups and what they hold counted, {} distinct models, {} suns, and {} point \
                     and spot lights together, of which {} cast shadows, the lights of its models whose lights load \
                     among them, each model's for each node that shows it",
                    thousands(crate::scene::MAX_SCENE_NODES as u64),
                    crate::scene::MAX_SCENE_MODELS,
                    crate::scene::MAX_SCENE_SUNS,
                    crate::scene::MAX_SCENE_LAMPS,
                    crate::scene::MAX_SCENE_SHADOWED_LAMPS
                ),
                format!(
                    "at most {} scenes a board: past them, the scene that passes them is refused",
                    crate::scene::MAX_BOARD_SCENES
                ),
                format!(
                    "a board's scenes together at most {} GiB of their models' accessors as the canvas reads them and \
                     {} pixels of their images, each distinct model once, {} triangles drawn, and {} point and spot \
                     lights that cast shadows: past them, the scene that passes them is refused",
                    crate::scene::MAX_BOARD_DECODED / (1024 * 1024 * 1024),
                    thousands(crate::scene::MAX_BOARD_PIXELS),
                    thousands(crate::scene::MAX_BOARD_TRIANGLES),
                    crate::scene::MAX_BOARD_SHADOWED_LAMPS
                ),
                format!(
                    "a model at most {parted} in the store, which `content_part` puts in parts past {content}, and \
                     its JSON, a `.gltf` or a GLB's JSON chunk, at most {content}; at most {} triangles in its meshes \
                     and in the scene it shows, {} elements an accessor, {} GiB as the canvas reads it, its \
                     accessors, a GLB's binary chunk, its files, its morph targets, its animations' keyframes and its \
                     nodes' paths of names together, and {} \
                     entities, a node, a mesh's primitive or a light each, all its scenes together; its nodes \
                     trees, each the child of at most one node, nested at most {} deep, and its numbers at most {} \
                     in magnitude",
                    thousands(crate::scene::MAX_MODEL_TRIANGLES),
                    thousands(crate::scene::MAX_ACCESSOR_COUNT),
                    crate::scene::MAX_MODEL_DECODED / (1024 * 1024 * 1024),
                    thousands(crate::scene::MAX_MODEL_ENTITIES),
                    crate::scene::MAX_MODEL_DEPTH,
                    thousands(crate::scene::MAX_MODEL_NUMBER),
                ),
                format!(
                    "a model's images PNG or JPEG, at most {} pixels a side and {} together, and as many again for \
                     each further texture that shows one; no extension required but {}",
                    thousands(MAX_IMAGE_SIDE),
                    thousands(MAX_IMAGE_PIXELS),
                    crate::scene::MODEL_EXTENSIONS.join(", ")
                ),
                format!(
                    "a model's lists at most {} scenes, {} nodes, {} meshes and {} primitives in them together, {} \
                     materials, {} accessors and as many buffer views, {} of each other list, and {} animation \
                     channels and as many samplers, all its animations together",
                    crate::scene::MAX_MODEL_SCENES,
                    thousands(crate::scene::MAX_MODEL_ENTITIES),
                    thousands(crate::scene::MAX_MODEL_MESHES),
                    thousands(crate::scene::MAX_MODEL_PRIMITIVES),
                    thousands(crate::scene::MAX_MODEL_MATERIALS),
                    thousands(crate::scene::MAX_MODEL_ACCESSORS),
                    thousands(crate::scene::MAX_MODEL_LIST),
                    thousands(crate::scene::MAX_MODEL_CHANNELS)
                ),
                format!(
                    "a model's morph targets at most {} a primitive, each with positions, of at most {} vertices, \
                     and {} MiB together, 48 bytes a vertex a target; its lights and its animations as glTF gives \
                     them, each animation's channel naming a sampler, a node and a property of the model",
                    crate::scene::MAX_MORPH_TARGETS,
                    thousands(crate::scene::MAX_MORPH_VERTICES),
                    crate::scene::MAX_MODEL_MORPH / (1024 * 1024)
                ),
                format!(
                    "at most {} entities that its nodes' models spawn together, and {} triangles they draw, each \
                     model's for each node that shows it",
                    thousands(crate::scene::MAX_SCENE_ENTITIES),
                    thousands(crate::scene::MAX_SCENE_TRIANGLES)
                ),
                "its numbers finite and at most 1,000,000 in magnitude, and each node's scale, its own times its \
                 groups', 0.000001 to 1,000,000 in magnitude along each axis"
                    .to_owned(),
            ],
        ),
        kind(
            "feed",
            "a conversation: the feed's entries, oldest first, each the words of a line as a styled text's spans \
             are drawn, under a quieter line that says who wrote it, \"You\", the stand-in or the agent with its \
             session, and when, in the canvas's local time, and in the window, for a line of the person's, whether \
             its `chat` event was given to the agent yet, \"sent\" or \"read\"; as tall as its entries up to the room \
             the layout gives it, and scrolled past that, kept at the newest entry until the person scrolls up. The \
             agent adds an entry with `say`; with `chat`, a field under them where the person writes a line and \
             sends it with Enter or Send, which is the feed's entry and a `chat` event. The field's words are the \
             canvas's own: no request, document or action reads or sets them. A feed's entries stay while its board \
             lasts, kept beside it and not in it, whatever the board's document becomes; `board_get` gives their \
             count, as `entries`",
            vec![field(
                "chat",
                "boolean",
                false,
                "whether the feed has the field the person writes in; false when left out",
            )],
            vec![
                format!(
                    "a `say` of 1 to {} spans, at most {} of words together, and no `link`",
                    thousands(MAX_SAY_SPANS),
                    bytes(MAX_SAY_BYTES)
                ),
                format!(
                    "at most {} entries a feed, of which the oldest goes when another comes",
                    thousands(MAX_FEED_ENTRIES)
                ),
                format!(
                    "at most {} of entries a board, over all its feeds, each entry counted as the JSON it is kept \
                     in; past it, the board's oldest entries go, whichever feed holds them",
                    bytes(MAX_FEEDS_BYTES)
                ),
                format!(
                    "a line the person sends at most {} bytes",
                    thousands(MAX_CHAT_LINE_BYTES)
                ),
            ],
        ),
    ]
    .into_iter()
    .chain(control_kinds())
    .collect()
}

/// The limits of this build by name, each the cap past which a request is refused: the crate's constants without
/// their `MAX_`, in lower case, `id_bytes`, the longest id, and `page_points`, the most points of a side of a `pages`
/// node's page in the full view, whose presence says that the canvas has the full view (canvas #52).
pub fn limits() -> BTreeMap<String, u64> {
    let count = |number: usize| u64::try_from(number).unwrap_or(u64::MAX);
    [
        ("content_bytes", count(MAX_CONTENT_BYTES)),
        ("parted_bytes", MAX_PARTED_BYTES),
        ("open_puts", count(MAX_OPEN_PUTS)),
        ("part_idle_secs", MAX_PART_IDLE_SECS),
        ("image_side", u64::from(MAX_IMAGE_SIDE)),
        ("image_pixels", MAX_IMAGE_PIXELS),
        ("store_bytes", MAX_STORE_BYTES),
        ("line_bytes", count(MAX_LINE_BYTES)),
        ("small_line_bytes", count(MAX_SMALL_LINE_BYTES)),
        ("table_columns", count(MAX_TABLE_COLUMNS)),
        ("table_cells", count(MAX_TABLE_CELLS)),
        ("spans", count(MAX_SPANS)),
        ("code_lines", count(MAX_CODE_LINES)),
        ("draw_shapes", count(MAX_DRAW_SHAPES)),
        ("shape_points", count(MAX_SHAPE_POINTS)),
        ("draw_points", count(MAX_DRAW_POINTS)),
        ("group_depth", count(MAX_GROUP_DEPTH)),
        ("scene_nodes", count(crate::scene::MAX_SCENE_NODES)),
        ("scene_models", count(crate::scene::MAX_SCENE_MODELS)),
        ("scene_suns", count(crate::scene::MAX_SCENE_SUNS)),
        ("scene_lamps", count(crate::scene::MAX_SCENE_LAMPS)),
        (
            "scene_shadowed_lamps",
            count(crate::scene::MAX_SCENE_SHADOWED_LAMPS),
        ),
        ("scene_triangles", crate::scene::MAX_SCENE_TRIANGLES),
        ("board_scenes", count(crate::scene::MAX_BOARD_SCENES)),
        (
            "board_shadowed_lamps",
            count(crate::scene::MAX_BOARD_SHADOWED_LAMPS),
        ),
        ("board_triangles", crate::scene::MAX_BOARD_TRIANGLES),
        ("model_triangles", crate::scene::MAX_MODEL_TRIANGLES),
        ("label_bytes", count(MAX_LABEL_BYTES)),
        ("marks", count(MAX_MARKS)),
        ("board_marks", count(MAX_BOARD_MARKS)),
        ("board_items", count(MAX_BOARD_ITEMS)),
        ("layout_nodes", count(MAX_LAYOUT_NODES)),
        ("layout_depth", count(MAX_LAYOUT_DEPTH)),
        ("patch_changes", count(MAX_PATCH_CHANGES)),
        ("state_names", count(MAX_STATE_NAMES)),
        ("state_bytes", count(MAX_STATE_BYTES)),
        ("state_text_bytes", count(MAX_STATE_TEXT_BYTES)),
        ("wait_secs", u64::from(MAX_WAIT_SECS)),
        ("events_kept", count(MAX_EVENTS_KEPT)),
        ("events_kept_bytes", count(MAX_EVENTS_KEPT_BYTES)),
        ("events_page", count(MAX_EVENTS_PAGE)),
        ("events_page_bytes", count(MAX_EVENTS_PAGE_BYTES)),
        ("watch_queue", count(MAX_WATCH_QUEUE)),
        ("watches", count(MAX_WATCHES)),
        ("answer_secs", u64::from(MAX_ANSWER_SECS)),
        ("id_bytes", count(Id::MAX_LEN)),
        ("actions", count(MAX_ACTIONS)),
        ("links", count(MAX_LINKS)),
        ("keys", count(MAX_KEYS)),
        ("whens", count(MAX_WHENS)),
        ("action_names", count(MAX_ACTION_NAMES)),
        ("trigger_actions", count(MAX_TRIGGER_ACTIONS)),
        ("trigger_sends", count(MAX_TRIGGER_SENDS)),
        ("trigger_send_bytes", count(MAX_TRIGGER_SEND_BYTES)),
        ("expression_nodes", count(MAX_EXPRESSION_NODES)),
        ("expression_depth", count(MAX_EXPRESSION_DEPTH)),
        ("board_expression_nodes", count(MAX_BOARD_EXPRESSION_NODES)),
        ("notes", count(MAX_NOTES)),
        ("note_bytes", count(MAX_NOTE_BYTES)),
        ("feed_entries", count(MAX_FEED_ENTRIES)),
        ("feeds_bytes", count(MAX_FEEDS_BYTES)),
        ("say_spans", count(MAX_SAY_SPANS)),
        ("say_bytes", count(MAX_SAY_BYTES)),
        // The most bytes of a `working` line's words, and the longest it expects to work, in seconds (canvas #79): a
        // canvas that describes them has the line.
        ("working_bytes", count(crate::MAX_WORKING_BYTES)),
        ("working_secs", u64::from(crate::MAX_WORKING_SECS)),
        ("chat_line_bytes", count(MAX_CHAT_LINE_BYTES)),
        ("clocks", count(MAX_CLOCKS)),
        ("sounds", count(MAX_SOUNDS)),
        ("sound_secs", u64::from(MAX_SOUND_SECS)),
        ("cues", count(MAX_CUES)),
        ("cues_a_frame", count(MAX_CUES_A_FRAME)),
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        ("tempo", crate::clock::MAX_TEMPO as u64),
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        ("beats", crate::clock::MAX_BEATS as u64),
        ("tracks", count(MAX_TRACKS)),
        ("track_keys", count(MAX_TRACK_KEYS)),
        ("board_track_keys", count(MAX_BOARD_TRACK_KEYS)),
        ("transitions", count(MAX_TRANSITIONS)),
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        ("transition_secs", MAX_TRANSITION_SECS as u64),
        ("snapshot_moments", count(crate::MAX_MOMENTS)),
        // The most bytes of a `board_list`'s search (canvas #34): a canvas that describes it searches.
        ("search_bytes", count(crate::MAX_SEARCH_BYTES)),
        // The most points of a side of a `pages` node's page in the full view (canvas #52): a canvas that describes it
        // has the full view.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        ("page_points", Node::MOST_PAGE_POINTS as u64),
    ]
    .into_iter()
    .map(|(name, cap)| (name.to_owned(), cap))
    .collect()
}

/// Every request the canvas of this build answers when it has a window: the protocol's, in its order, but those it
/// does not answer yet ([`NOT_YET`]) and those for tests ([`FOR_TESTS`]).
pub fn answered() -> Vec<&'static str> {
    answered_when(false)
}

/// Every request the canvas of this build answers, started for tests or not: the protocol's, in its order, but those
/// it does not answer yet ([`NOT_YET`]), and those for tests ([`FOR_TESTS`]) unless it was started for tests.
pub fn answered_when(for_tests: bool) -> Vec<&'static str> {
    Request::COMMANDS
        .iter()
        .copied()
        .filter(|command| NOT_YET.iter().all(|(later, _)| later != command))
        .filter(|command| for_tests || !FOR_TESTS.contains(command))
        .collect()
}

/// What the canvas of this build knows: its answer to `describe` when it has a window.
pub fn description() -> Description {
    description_when(false)
}

/// What the canvas of this build knows, as it answers `describe`, started for tests or not: one started for tests
/// lists the requests for tests among those it answers, and the steps of a `stand_in`.
pub fn description_when(for_tests: bool) -> Description {
    Description {
        build: BUILD.to_owned(),
        protocol: PROTOCOL_VERSION,
        requests: answered_when(for_tests)
            .into_iter()
            .map(str::to_owned)
            .collect(),
        item: item_fields(),
        kinds: kinds(),
        layout: layout_fields(),
        apply: apply_fields(),
        changes: change_fields(),
        values: value_types(),
        event: event_fields(),
        events: event_kinds(),
        actions: action_fields(),
        triggers: trigger_fields(),
        key_names: bindable_key_names().map(str::to_owned).collect(),
        operators: operator_fields(),
        tracks: track_fields(),
        transitions: transition_fields(),
        targets: target_fields(),
        eases: ease_fields(),
        moments: moment_fields(),
        snapshot: snapshot_fields(),
        chimes: chime_fields(),
        steps: if for_tests { step_fields() } else { Vec::new() },
        limits: limits(),
        lacks: BTreeMap::new(),
    }
}

/// What the `nodes` of a scene say of the nodes the canvas grows with the Symbios family's engines and of a node's
/// texture (M6, canvas #26 to #29).
fn grown_nodes() -> String {
    use crate::grown::{
        BUILDING_LOT, BUILDING_START, MAX_GROWN_TRIANGLES, MAX_PLANT_PROPS, MAX_PLANT_STEPS,
        MAX_SCENE_GROWN, MAX_SCENE_GROWN_TRIANGLES, MAX_SCENE_TEXTURES, MAX_TERRAIN_SIDE,
        MAX_TEXTURE_SIDE, MIN_TEXTURE_SIDE, PLANT_STEPS, TERRAIN_SIDE, TEXTURE_SIDE,
    };
    format!(
        "Since 0.1.0 (M6), where the canvas was built with its feature, a node may instead be one it grows in the \
         background with the Symbios family's engines, at most {MAX_SCENE_GROWN} a scene (a description's `lacks` \
         names what the canvas was built without, which it refuses as `bad_content`): an `avatar`, a body of \
         symbios-avatar standing on its origin, facing +z, {{\"seed\": a whole number, rolled as the `archetype` \
         `humanoid`, `quadruped` or `winged`, a humanoid when left out}} or {{\"record\": a symbios-avatar record, as \
         that crate writes it}}, with `face`, neutral, happy, sad, angry or surprised, and `pose`, {{\"name\": one of \
         its body's gestures, \"at\": its point, 0 to 1}}, held; it takes `do`, `drag` and `animation`, whose \
         `name` is `idle`, `walk` (on the spot), `talk` or one of its body's gestures, played round and round; a \
         `plant`, an L-system grown on its origin, y up, `F` drawing a tube a step long, {{\"source\": its text, \
         `#define`s, `omega:` and rules, a module's name a word, so that `F F` is two steps and `FF` a module of its \
         own that draws nothing, \"finalization\": rules applied once after the steps, the source's cleared, as an \
         Overlands L-system's `finalization_code` is, \"steps\": 0 to {MAX_PLANT_STEPS}, {PLANT_STEPS} when left \
         out, grown one at a time with the clock a step on after each, so that `age` counts steps, \"seed\", \
         \"define\": {{name: number}} over its `#define`s, \"angle\" in degrees, \"step\" and \"width\" in metres \
         over the turtle's own, \"elasticity\": -1,000 to 1,000, how far each step bends toward \"tropism\": \
         [x, y, z], none at or under 0, 0 and none when left out, \"colors\": a colour for each material its `,` \
         names, a bark and leaf palette when left out, \"props\": {{number: shape}}, the shape of each prop number \
         its `~` gives, `leaf`, `twig`, `sphere`, `cone`, `cylinder` or `cube`, at most {MAX_PLANT_PROPS}, a leaf \
         when left out, as an Overlands L-system's `prop_mappings` gives them, \"prop_scale\": 0 to 1,000 over the \
         size each `~` gives, 1}}, each \
         segment of the material in force where it starts, a branch's first at its `[`, so that `,(1) f(0)` in a \
         branch starts a tube of material 1, and a prop, `~(n, s)`, drawn where the turtle stands, turned as it is, \
         a leaf a card 0.8 m long up its heading, `s` times its size, of the material in force there; a `building`, a CGA shape grammar's statements, one a line, derived on a lot centred on its \
         origin, {{\"rules\", \"lot\": [w, d] in metres, [{}, {}] when left out, \"start\", the rule it \
         starts from, `{BUILDING_START}` when left out, \"seed\", \"attr\": {{name: number}} over its `attr`s}}; or \
         a `terrain`, a grid of heights centred on its origin, {{\"heights\": rows along z, each of numbers along \
         x, in metres}} or generated, {{\"size\": samples a side, 2 to {MAX_TERRAIN_SIDE}, {TERRAIN_SIDE} when left \
         out, \"height\": metres from its lowest point to its highest, 4, \"noise\": `fbm`, with `octaves`, \
         `persistence`, `lacunarity` and `frequency`, `diamond`, with `roughness`, or `voronoi`, with `cells` and \
         `terraces`, \"seed\", \"erosion\": drops of rain, \"thermal\": passes of loose ground sliding}}, and \
         `spacing`, the metres between its samples, 0.25. A plant, a building and a terrain take `color`, \
         `roughness`, `metallic` and `unlit`, as a solid does, and they and a solid take `texture`, a \
         symbios-texture generator's maps on its surface, white under its `color`: {{\"config\": {{\"$type\": a \
         generator's name, and any of its fields, its defaults the rest}}, \"seed\", \"size\": pixels a side, \
         {MIN_TEXTURE_SIDE} to {MAX_TEXTURE_SIDE}, {TEXTURE_SIDE} when left out, \"repeat\": times along a face's \
         side, 1}}, at most {MAX_SCENE_TEXTURES} textures a scene. Each of their numbers but a `size` is a number or the name of a number the board's state \
         declares: a change of it grows the node again in the background, the old one shown until the new one is \
         there, and the framing as the scene was put, each name read as its field's default. A view shows \
         \"loading\" until its grown nodes first grow, and says why one fails to, as it does for a model that fails \
         to load: an engine's refusal, or past {} triangles for a node, or {} for a scene's grown nodes together.",
        BUILDING_LOT[0],
        BUILDING_LOT[1],
        thousands(MAX_GROWN_TRIANGLES),
        thousands(MAX_SCENE_GROWN_TRIANGLES),
    )
}

/// A count of bytes as a person reads it: whole mebibytes as such, any other count in bytes.
fn bytes(count: usize) -> String {
    const MIB: usize = 1024 * 1024;
    if count >= MIB && count.is_multiple_of(MIB) {
        format!("{} MiB", count / MIB)
    } else {
        format!("{} bytes", thousands(count))
    }
}

/// A number with its thousands set apart by commas, as the protocol page writes it.
fn thousands(number: impl std::fmt::Display) -> String {
    let digits = number.to_string();
    let mut written = String::with_capacity(digits.len() + digits.len() / 3);
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            written.push(',');
        }
        written.push(digit);
    }
    written
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde::de::DeserializeOwned;
    use serde_json::{Value, json};

    use super::*;
    use crate::{Content, Item};

    /// A hash that keeps the rules, for a content named by its hash.
    const HASH: &str = "4a7d1ed414474e40c3b2a19f0e5d6c7b";

    /// A content of `kind` named by its hash, with every other field it may have beside it.
    fn by_hash(kind: &str) -> Value {
        let mut content = json!({"kind": kind, "hash": HASH});
        if kind == "image" {
            content["alt"] = json!("a bridge");
        }
        content
    }

    /// A content of `kind` with every field it has but `hash`, which stands in for its content, as `item_put`
    /// carries it.
    fn every_field(kind: &str) -> Value {
        match kind {
            "text" => json!({"kind": "text", "text": "the plan"}),
            "markdown" => json!({"kind": "markdown", "markdown": "# The plan"}),
            "image" => json!({"kind": "image", "image": "iVBORw0KGgo=", "alt": "a bridge"}),
            "table" => {
                json!({"kind": "table", "columns": ["build", "seconds"], "rows": [["0.26.2", 41]]})
            }
            "styled" => json!({
                "kind": "styled",
                "spans": [{"text": "fn", "color": "purple", "strong": true}, {"text": " main", "size": 1.5, "link": "open"}]
            }),
            "code" => json!({
                "kind": "code",
                "lines": ["fn main() {", [{"text": "    run", "color": "blue"}], {"text": "}", "change": "added"}],
                "first": 10,
                "diff": true,
                "marks": [{"line": 11, "label": "the call"}]
            }),
            "button" => json!({"kind": "button", "label": "Start", "value": "presses"}),
            "toggle" => json!({"kind": "toggle", "label": "Loop", "value": "looping"}),
            "choice" => json!({
                "kind": "choice",
                "label": "Key",
                "value": "key",
                "options": ["C", {"value": "Am", "label": "A minor"}],
                "style": "list"
            }),
            "slider" => json!({
                "kind": "slider",
                "label": "Tempo",
                "value": "bpm",
                "min": 40,
                "max": 240,
                "step": 0.5
            }),
            "number" => json!({
                "kind": "number",
                "label": "Bars",
                "value": "bars",
                "min": 1,
                "max": 64,
                "step": 1
            }),
            "field" => json!({
                "kind": "field",
                "label": "Notes",
                "value": "notes",
                "lines": 3,
                "placeholder": "a note"
            }),
            "draw" => json!({
                "kind": "draw",
                "view": [0, 0, 100, 60],
                "size": [300, 180],
                "shapes": [{"id": "dot", "circle": [50, 30, 8], "fill": "red"}, {"text": "C", "at": [50, 52]}]
            }),
            "feed" => json!({"kind": "feed", "chat": true}),
            "scene" => json!({
                "kind": "scene",
                "nodes": [{"id": "chair", "model": HASH, "move": [0, 0, 0], "turn": 30, "scale": 2},
                          {"group": [{"box": [1.2, 0.1, 1.2], "color": "gray", "roughness": 0.8},
                                     {"light": "spot", "move": [2, 3, 2], "aim": [0, 0.5, 0], "strength": 2}]}],
                "camera": {"yaw": 30, "pitch": 20, "distance": 4, "target": [0, 0.5, 0], "fov": 45},
                "size": [640, 400],
                "background": "#1e1e1e",
                "ground": {"color": "#303030", "y": 0, "radius": 10},
                "ambient": 0.5,
                "tonemapping": false,
                "orbit": false
            }),
            "sound" => json!({
                "kind": "sound",
                "tone": {"shape": "sine", "hz": 440, "secs": 0.5},
                "label": "A",
                "loop": true,
                "volume": 0.5
            }),
            "transport" => json!({
                "kind": "transport",
                "label": "Song",
                "clock": "song",
                "range": [0, 64]
            }),
            _ => panic!("the tests have no content of the kind `{kind}`: add one"),
        }
    }

    /// Whether `value` is of the JSON type `of`, as a [`FieldInfo`] names it.
    fn is_of(value: &Value, of: &str) -> bool {
        match of {
            "string" | "id" | "base64" => value.is_string(),
            "hash" => value
                .as_str()
                .is_some_and(|text| text.parse::<crate::ContentHash>().is_ok()),
            "number" => value.is_number(),
            "number or number[]" => value.is_number() || is_of(value, "number[]"),
            "boolean" => value.is_boolean(),
            "object" => value.is_object(),
            "item[]" => value
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_object)),
            "node[]" => value
                .as_array()
                .is_some_and(|nodes| nodes.iter().all(Value::is_object)),
            "node" => value.is_object(),
            "number[]" => value
                .as_array()
                .is_some_and(|numbers| numbers.iter().all(Value::is_number)),
            "string[]" => value
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_string)),
            "cell[][]" => value
                .as_array()
                .is_some_and(|rows| rows.iter().all(Value::is_array)),
            "action[]" | "when[]" | "mark[]" | "span[]" | "shape[]" | "cue[]" | "track[]"
            | "scene_node[]" | "transition[]" => value
                .as_array()
                .is_some_and(|list| list.iter().all(Value::is_object)),
            "line[]" => value.as_array().is_some_and(|lines| {
                lines
                    .iter()
                    .all(|line| line.is_string() || line.is_array() || line.is_object())
            }),
            "expression" => !value.is_null() && !value.is_array(),
            "expression[]" => value
                .as_array()
                .is_some_and(|list| list.iter().all(|value| is_of(value, "expression"))),
            "array" => value.is_array(),
            "option[]" => value.as_array().is_some_and(|options| {
                options
                    .iter()
                    .all(|option| option.is_number() || option.is_string() || option.is_object())
            }),
            _ => false,
        }
    }

    /// Checks `fields` against `T`: a value with every field reads, and writes back with the keys `fields` names
    /// and those of `beside`; each field is of its type; and a value without a field reads exactly when it is not
    /// required.
    fn check_fields<T: DeserializeOwned + Serialize>(
        what: &str,
        full: &Value,
        beside: &[&str],
        fields: &[FieldInfo],
    ) {
        let read: T = serde_json::from_value(full.clone())
            .unwrap_or_else(|error| panic!("{what} with every field does not read: {error}"));
        let written = serde_json::to_value(&read).unwrap();
        let keys: BTreeSet<&str> = written
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        let named: BTreeSet<&str> = beside
            .iter()
            .copied()
            .chain(fields.iter().map(|field| field.name.as_str()))
            .collect();
        assert_eq!(
            keys, named,
            "{what}: the fields written are not the ones described"
        );
        for field in fields {
            assert!(
                is_of(&full[&field.name], &field.r#type),
                "{what}: `{}` is not a {}",
                field.name,
                field.r#type
            );
            let mut without = full.clone();
            without.as_object_mut().unwrap().remove(&field.name);
            assert_eq!(
                serde_json::from_value::<T>(without).is_ok(),
                !field.required,
                "{what}: `{}` is described as {}",
                field.name,
                if field.required {
                    "required"
                } else {
                    "optional"
                }
            );
        }
    }

    /// The names in backticks that a serde error lists after `marker`, in its order. A missing marker fails the
    /// test, so that a change in the error's wording cannot let a check pass on nothing.
    fn listed_after(error: &str, marker: &str) -> Vec<String> {
        let (_, listed) = error
            .split_once(marker)
            .unwrap_or_else(|| panic!("no `{marker}` in: {error}"));
        listed
            .split(", ")
            .map(|name| name.trim().trim_matches('`').to_owned())
            .collect()
    }

    /// A build's version as three numbers, without a pre-release or build suffix such as `-dev`.
    fn version(text: &str) -> (u32, u32, u32) {
        let release = text.split(['-', '+']).next().unwrap_or_default();
        let numbers: Vec<u32> = release
            .split('.')
            .map(|number| {
                number
                    .parse()
                    .unwrap_or_else(|_| panic!("`{text}` is no version"))
            })
            .collect();
        assert_eq!(numbers.len(), 3, "`{text}` is no version");
        (numbers[0], numbers[1], numbers[2])
    }

    #[test]
    fn the_kinds_described_are_the_crates_in_its_order() {
        let described: Vec<String> = kinds().into_iter().map(|info| info.kind).collect();
        assert_eq!(described, Content::KINDS);
        // serde names every kind a content reads when it meets one it does not: a kind added to the crate is on
        // that list, which no one keeps by hand.
        let error = serde_json::from_value::<Content>(json!({"kind": "undescribed"}))
            .unwrap_err()
            .to_string();
        assert_eq!(listed_after(&error, "expected one of "), described);
    }

    #[test]
    fn no_field_the_crate_reads_goes_undescribed() {
        // serde names every field a content reads, of whichever kind, when it meets one it does not.
        let error = serde_json::from_value::<Content>(json!({
            "kind": "text",
            "text": "",
            "undescribed": 1
        }))
        .unwrap_err()
        .to_string();
        let listed: BTreeSet<String> = listed_after(&error, "expected one of ")
            .into_iter()
            .collect();
        let described: BTreeSet<String> = std::iter::once("kind".to_owned())
            .chain(
                kinds()
                    .into_iter()
                    .flat_map(|info| info.fields.into_iter().map(|field| field.name)),
            )
            .collect();
        assert_eq!(listed, described, "the fields of every kind");
        // A content with a field of another kind is refused with the fields its own kind has, which says which kind
        // each field belongs to.
        for info in kinds() {
            let stray = if info.kind == "text" {
                "markdown"
            } else {
                "text"
            };
            let mut content = every_field(&info.kind);
            content[stray] = json!("");
            let error = serde_json::from_value::<Content>(content)
                .unwrap_err()
                .to_string();
            let (_, listed) = error
                .split_once("its fields are ")
                .unwrap_or_else(|| panic!("a {}: {error}", info.kind));
            let listed: BTreeSet<&str> = listed.split(", ").map(str::trim).collect();
            let described: BTreeSet<&str> = info
                .fields
                .iter()
                .map(|field| field.name.as_str())
                .collect();
            assert_eq!(listed, described, "a {}", info.kind);
        }
        // An item with a field it does not know is refused with every field it has.
        let error = serde_json::from_value::<Item>(json!({
            "id": "intro",
            "content": every_field("text"),
            "undescribed": 1
        }))
        .unwrap_err()
        .to_string();
        let listed: BTreeSet<String> = listed_after(&error, "expected one of ")
            .into_iter()
            .collect();
        let described: BTreeSet<String> =
            item_fields().into_iter().map(|field| field.name).collect();
        assert_eq!(listed, described, "an item");
    }

    #[test]
    fn every_kinds_fields_are_described_with_their_types_and_whether_a_put_needs_them() {
        for info in kinds() {
            let what = format!("a {}", info.kind);
            // A sound's `synth` stands in for its `tone`, as `hash` does: it is checked on its own below.
            let (hash, own): (Vec<FieldInfo>, Vec<FieldInfo>) = info
                .fields
                .iter()
                .filter(|field| !(info.kind == "sound" && field.name == "synth"))
                .cloned()
                .partition(|field| field.name == "hash");
            check_fields::<Content>(&what, &every_field(&info.kind), &["kind"], &own);
            // A control holds no content, and so has no `hash`, and neither has a feed.
            // Nor a scene, which names its models by their hashes, node by node.
            if crate::Control::KINDS.contains(&info.kind.as_str())
                || info.kind == "feed"
                || info.kind == "scene"
            {
                assert!(hash.is_empty(), "{what}");
                assert!(
                    serde_json::from_value::<Content>(by_hash(&info.kind)).is_err(),
                    "{what}"
                );
                continue;
            }
            // `hash` stands in for the kind's content: a content named by it reads, and writes back with the kind's
            // other fields; beside the content it stands for, it is refused.
            let [hash] = hash.as_slice() else {
                panic!("{what} describes no `hash`, or more than one")
            };
            assert!(
                !hash.required && is_of(&json!(HASH), &hash.r#type),
                "{what}"
            );
            let named = by_hash(&info.kind);
            let read: Content = serde_json::from_value(named.clone())
                .unwrap_or_else(|error| panic!("{what} by its hash does not read: {error}"));
            assert_eq!(serde_json::to_value(&read).unwrap(), named, "{what}");
            let mut both = every_field(&info.kind);
            both["hash"] = json!(HASH);
            assert!(serde_json::from_value::<Content>(both).is_err(), "{what}");
            let carries: Vec<&FieldInfo> = own.iter().filter(|field| field.required).collect();
            assert!(!carries.is_empty(), "{what}");
            for field in carries {
                assert!(
                    field.means.contains("`hash`")
                        && hash.means.contains(&format!("`{}`", field.name)),
                    "{what}: `{}` and `hash` say that one stands in for the other",
                    field.name
                );
            }
        }
        // A sound with a synth's note in its tone's place reads, and writes back as it was put (canvas #65).
        let mut synth = every_field("sound");
        synth.as_object_mut().unwrap().remove("tone");
        synth["synth"] = json!({"patch": {"seed": 1}, "note": 64, "secs": "hold"});
        let read: Content = serde_json::from_value(synth.clone()).unwrap();
        assert_eq!(serde_json::to_value(&read).unwrap(), synth);
        let sound = kinds()
            .into_iter()
            .find(|info| info.kind == "sound")
            .unwrap();
        let field = sound
            .fields
            .iter()
            .find(|field| field.name == "synth")
            .unwrap();
        assert!(!field.required && is_of(&synth["synth"], &field.r#type));
    }

    #[test]
    fn an_items_own_fields_are_described_with_their_types_and_whether_a_put_needs_them() {
        let full = json!({
            "id": "intro",
            "title": "Where we are",
            "caption": "as of today",
            "mark": true,
            "marks": [{"at": [120, 80], "size": [64, 48], "label": "the crack"}, {"at": [410, 96]}],
            "content": every_field("image"),
            "do": [{"toggle": "open"}],
            "links": {"open": [{"send": "open"}]},
            "live": {"shown": {"value": "open"}}
        });
        check_fields::<Item>("an item", &full, &[], &item_fields());
    }

    #[test]
    fn a_styled_texts_links_a_spans_link_a_sends_link_and_a_stand_ins_link_click_are_described() {
        let described = description_when(true);
        let named = |fields: &[FieldInfo], name: &str| {
            fields
                .iter()
                .find(|field| field.name == name)
                .cloned()
                .unwrap_or_else(|| panic!("no `{name}` in {fields:?}"))
        };
        let links = named(&described.item, "links");
        assert_eq!((links.r#type.as_str(), links.required), ("object", false));
        assert!(
            links.means.starts_with("on a styled text only") && links.means.contains("at most 100"),
            "{}",
            links.means
        );
        assert_eq!(described.limits["links"], 100);
        let styled = described
            .kinds
            .iter()
            .find(|info| info.kind == "styled")
            .unwrap();
        let spans = named(&styled.fields, "spans");
        assert!(
            spans
                .means
                .contains("`link`, the name of one of the item's `links`"),
            "{}",
            spans.means
        );
        assert!(
            styled
                .limits
                .iter()
                .any(|limit| limit == "at most 100 links on its item"),
            "{:?}",
            styled.limits
        );
        let send = described
            .events
            .iter()
            .find(|info| info.kind == "send")
            .unwrap();
        let link = named(&send.payload, "link");
        assert_eq!((link.r#type.as_str(), link.required), ("id", false));
        let step = named(&described.steps, "link");
        assert_eq!((step.r#type.as_str(), step.required), ("id", false));
        assert!(step.means.starts_with("with `click`"), "{}", step.means);
        for field in [links, link, step] {
            assert_eq!(field.since, FIRST, "{field:?}");
        }
    }

    #[test]
    fn the_mark_the_marks_their_cap_the_live_mark_and_a_sends_point_are_described_since_the_first_build()
     {
        let described = description();
        let named = |fields: &[FieldInfo], name: &str| {
            fields
                .iter()
                .find(|field| field.name == name)
                .cloned()
                .unwrap_or_else(|| panic!("no `{name}` in {fields:?}"))
        };
        let mark = named(&described.item, "mark");
        assert_eq!((mark.r#type.as_str(), mark.required), ("boolean", false));
        let marks = named(&described.item, "marks");
        assert_eq!((marks.r#type.as_str(), marks.required), ("mark[]", false));
        assert!(marks.means.contains("at most 100"), "{}", marks.means);
        assert!(
            marks
                .means
                .contains("at most 1,000 on a board's images together"),
            "{}",
            marks.means
        );
        assert_eq!(described.limits["marks"], 100);
        assert_eq!(described.limits["board_marks"], 1_000);
        for info in &described.kinds {
            let live = named(&info.live, "mark");
            assert!(live.means.starts_with("true or false"), "{live:?}");
            assert_eq!(live.since, FIRST);
        }
        let image = described
            .kinds
            .iter()
            .find(|info| info.kind == "image")
            .unwrap();
        assert!(
            image.limits[2].contains("`marks` at most 100"),
            "{:?}",
            image.limits
        );
        let set = named(&described.changes, "set");
        assert!(
            set.means.contains("`mark`") && set.means.contains("`marks`"),
            "{}",
            set.means
        );
        let send = described
            .events
            .iter()
            .find(|info| info.kind == "send")
            .unwrap();
        let point = named(&send.payload, "point");
        assert_eq!((point.r#type.as_str(), point.required), ("number[]", false));
        for field in [mark, marks, set, point] {
            assert_eq!(field.since, FIRST, "{field:?}");
        }
    }

    #[test]
    fn every_kind_and_field_names_a_build_no_newer_than_this_one() {
        let build = version(BUILD);
        let infos = kinds();
        let fields: Vec<FieldInfo> = item_fields()
            .into_iter()
            .chain(layout_fields())
            .chain(step_fields())
            .chain(apply_fields())
            .chain(change_fields())
            .chain(value_types())
            .chain(event_fields())
            .chain(event_kinds().into_iter().flat_map(|info| info.payload))
            .chain(action_fields())
            .chain(trigger_fields())
            .chain(operator_fields())
            .chain(infos.iter().flat_map(|info| info.live.clone()))
            .collect();
        let events = event_kinds();
        let since = infos
            .iter()
            .map(|info| (info.kind.as_str(), info.since.as_str()))
            .chain(infos.iter().flat_map(|info| {
                info.fields
                    .iter()
                    .map(|field| (field.name.as_str(), field.since.as_str()))
            }))
            .chain(
                fields
                    .iter()
                    .map(|field| (field.name.as_str(), field.since.as_str())),
            )
            .chain(
                events
                    .iter()
                    .map(|info| (info.kind.as_str(), info.since.as_str())),
            );
        for (what, since) in since {
            assert!(
                version(since) <= build,
                "`{what}` is since {since}, after this build, {BUILD}: raise the workspace's version to the build \
                 that first has it, rather than name an older one"
            );
        }
        assert_eq!(version("0.2.0-dev"), (0, 2, 0));
    }

    #[test]
    fn every_kind_has_a_limit_and_the_limits_carry_the_crates_numbers() {
        let infos = kinds();
        assert!(infos.iter().all(|info| !info.limits.is_empty()));
        let table = infos.iter().find(|info| info.kind == "table").unwrap();
        assert!(table.limits[0].contains("1,000"), "{:?}", table.limits);
        assert!(table.limits[1].contains("250,000"), "{:?}", table.limits);
        let image = infos.iter().find(|info| info.kind == "image").unwrap();
        assert!(image.limits[0].contains("16 MiB"), "{:?}", image.limits);
        for text in infos
            .iter()
            .filter(|info| ["text", "markdown"].contains(&info.kind.as_str()))
        {
            assert!(
                text.limits
                    .iter()
                    .any(|limit| limit.contains(&thousands(MAX_LINE_BYTES))),
                "{:?}",
                text.limits
            );
        }
        assert!(
            image.limits[1].contains("16,384") && image.limits[1].contains("50,000,000"),
            "{:?}",
            image.limits
        );
    }

    #[test]
    fn a_layouts_node_fields_are_the_ones_the_crate_reads_with_their_types() {
        let error = serde_json::from_value::<crate::Node>(json!({"item": "a", "undescribed": 1}))
            .unwrap_err()
            .to_string();
        let listed: BTreeSet<String> = listed_after(&error, "expected one of ")
            .into_iter()
            .collect();
        let fields = layout_fields();
        let described: BTreeSet<String> = fields.iter().map(|field| field.name.clone()).collect();
        assert_eq!(listed, described);

        let node =
            json!({"row": [{"item": "a"}], "weight": 2, "id": "top", "live": {"shown": true}});
        let column = json!({"column": [{"item": "b"}]});
        let deck = json!({"pages": [{"item": "c"}], "page": "slide"});
        let feed = json!({"scroll": {"item": "d"}});
        let map = json!({"layers": [{"item": "e", "at": [1, 2], "size": [3, 4]}]});
        for field in &fields {
            let sample = match field.name.as_str() {
                "column" => &column["column"],
                "item" => &node["row"][0]["item"],
                "pages" | "page" => &deck[&field.name],
                "scroll" => &feed["scroll"],
                "layers" => &map["layers"],
                "at" | "size" => &map["layers"][0][&field.name],
                name => &node[name],
            };
            assert!(
                is_of(sample, &field.r#type),
                "`{}` is not a {}",
                field.name,
                field.r#type
            );
            assert_eq!(field.since, FIRST, "{field:?}");
        }
        let names: Vec<&str> = fields.iter().map(|field| field.name.as_str()).collect();
        for part in crate::Part::NAMES {
            assert!(names.contains(&part), "`{part}` is not described");
        }
        for wire in [node, column, deck, feed, map] {
            let read = serde_json::from_value::<crate::Node>(wire.clone())
                .unwrap_or_else(|error| panic!("{wire}: {error}"));
            assert_eq!(read.check(), Ok(()), "{wire}");
        }
    }

    #[test]
    fn a_stand_in_steps_keys_are_the_ones_the_crate_reads_with_their_types() {
        let error = serde_json::from_value::<crate::Step>(json!({"click": "a", "undescribed": 1}))
            .unwrap_err()
            .to_string();
        let listed: BTreeSet<String> = listed_after(&error, "expected one of ")
            .into_iter()
            .collect();
        let fields = step_fields();
        let described: BTreeSet<String> = fields.iter().map(|field| field.name.clone()).collect();
        assert_eq!(listed, described);
        let names: Vec<&str> = fields.iter().map(|field| field.name.as_str()).collect();
        assert_eq!(names, crate::Step::KEYS);
        let samples = [
            json!({"click": "a", "at": [0.5, 0.5]}),
            json!({"click": "intro", "link": "open"}),
            json!({"drag": "a", "from": [0, 0], "to": [1, 1]}),
            json!({"type": "words"}),
            json!({"key": "Enter", "ctrl": true, "shift": true}),
            json!({"key": "W", "hold": true}),
            json!({"scroll": "feed", "by": [0, 400]}),
            json!({"note": "Less shine here.", "on": "photo", "at": [0.5, 0.25]}),
            json!({"rate": "not_helpful"}),
            json!({"chat": "chat", "text": "Yes, go ahead."}),
            json!({"allow": "sound"}),
            json!({"hand": crate::ContentHash::of(b"ogg"), "what": "file", "name": "riff.ogg", "on": "song"}),
        ];
        for field in &fields {
            let sample = samples
                .iter()
                .find_map(|step| step.get(&field.name))
                .unwrap_or_else(|| panic!("no sample gives `{}`", field.name));
            assert!(
                is_of(sample, &field.r#type),
                "`{}` is not a {}",
                field.name,
                field.r#type
            );
            assert_eq!(field.since, FIRST, "{field:?}");
            assert!(!field.means.is_empty());
        }
        for step in samples {
            assert!(
                serde_json::from_value::<crate::Step>(step.clone()).is_ok(),
                "{step}"
            );
        }
        let scroll = fields.iter().find(|field| field.name == "by").unwrap();
        assert!(scroll.means.contains("100,000"), "{}", scroll.means);
        let rate = fields.iter().find(|field| field.name == "rate").unwrap();
        assert!(
            rate.means.contains("`helpful` or `not_helpful`"),
            "{}",
            rate.means
        );
        for field in &fields {
            if [
                "click", "drag", "type", "key", "scroll", "note", "rate", "chat", "allow", "hand",
            ]
            .contains(&field.name.as_str())
            {
                assert!(
                    field
                        .means
                        .ends_with("`scroll`, `note`, `rate`, `chat`, `allow` and `hand`"),
                    "`{}` names every step: {}",
                    field.name,
                    field.means
                );
            }
        }
    }

    #[test]
    fn a_board_applys_fields_are_the_ones_the_crate_reads_with_their_types() {
        // serde names every field of a request it reads when it meets one it does not.
        let error = serde_json::from_value::<Request>(
            json!({"command": "board_apply", "board": "plan", "undescribed": 1}),
        )
        .unwrap_err()
        .to_string();
        let listed: BTreeSet<String> = listed_after(&error, "expected one of ")
            .into_iter()
            .collect();
        let fields = apply_fields();
        let described: BTreeSet<String> = std::iter::once("board".to_owned())
            .chain(fields.iter().map(|field| field.name.clone()))
            .collect();
        assert_eq!(listed, described);
        let full = json!({
            "command": "board_apply",
            "board": "plan",
            "title": "The plan",
            "items": [{"id": "intro", "content": every_field("text")}],
            "layout": {"item": "intro"},
            "state": {"bpm": 90},
            "keys": {"ArrowRight": [{"step": "bpm"}]},
            "when": [{"changes": "bpm", "do": [{"send": "tempo", "values": ["bpm"]}]}],
            "clocks": {"song": {"tempo": {"value": "bpm"}, "loop": [0, 16], "cues": [{"every": 1, "do": [{"send": "beat"}]}]}},
            "tracks": [{"clock": "song", "item": "intro", "property": "caption", "keys": [[0, "one"], [4, "two"]]}],
            "transitions": [{"item": "intro", "property": "shown", "secs": 0.25}],
            "show": true,
            "reset_state": true,
            "transient": true
        });
        check_fields::<Request>("a board_apply", &full, &["command", "board"], &fields);
    }

    #[test]
    fn a_snapshots_fields_are_the_ones_the_crate_reads_with_their_types() {
        let snapshot = json!({"command": "snapshot", "board": "talk", "item": "intro",
            "size": {"width": 1280, "height": 720}, "moments": [{"state": {"slide": 2}}], "full": true,
            "look": true});
        check_fields::<Request>(
            "a snapshot",
            &snapshot,
            &["command", "board"],
            &snapshot_fields(),
        );
    }

    #[test]
    fn a_moments_fields_are_the_ones_the_crate_reads_with_their_types() {
        let moment = json!({"clocks": {"song": 8}, "state": {"bar": 2}});
        check_fields::<crate::Moment>("a moment", &moment, &[], &moment_fields());
        for field in moment_fields() {
            assert_eq!(field.since, "0.1.0", "{}", field.name);
        }
    }

    #[test]
    fn a_tracks_and_a_transitions_fields_are_the_ones_the_crate_reads_with_their_types() {
        let track = json!({"clock": "song", "item": "bars", "shape": "playhead", "node": "deck", "property": "move",
            "keys": [[0, [0, 0]], [16, [640, 0]]], "ease": "linear"});
        check_fields::<crate::Track>("a track", &track, &[], &track_fields());
        let transition = json!({"item": "note", "node": "deck", "property": "shown", "secs": 0.25, "ease": "out"});
        // `shape` reads, so that the check tells it at its place, and is no field a transition takes.
        check_fields::<crate::Transition>("a transition", &transition, &[], &transition_fields());
        let eases: Vec<String> = ease_fields().into_iter().map(|field| field.name).collect();
        for ease in &eases {
            assert!(
                serde_json::from_value::<crate::Ease>(json!(ease)).is_ok(),
                "{ease}"
            );
        }
        assert_eq!(eases, ["step", "linear", "in", "out", "in_out"]);
        let targets = target_fields();
        assert_eq!(targets.len(), crate::Content::KINDS.len() + 7);
        let any = targets.iter().find(|field| field.name == "item").unwrap();
        assert!(
            any.means.contains("`shown`, true or false")
                && any.means.contains("`clip_left`, a number from 0 to 1"),
            "the properties every item takes are said once: {}",
            any.means
        );
        let text = targets
            .iter()
            .find(|field| field.name == "item:text")
            .unwrap();
        assert!(
            text.means.contains("`text`, a string") && !text.means.contains("`shown`"),
            "{}",
            text.means
        );
        let scene = targets
            .iter()
            .find(|field| field.name == "item:scene")
            .unwrap();
        assert!(
            scene.means.contains("`yaw`, a number")
                && scene.means.contains("`target`, a point [x, y, z]"),
            "{}",
            scene.means
        );
        let node = targets
            .iter()
            .find(|field| field.name == "scene_node")
            .unwrap();
        assert!(
            node.means.contains("`turn`, degrees") && !node.means.contains("`strength`"),
            "{}",
            node.means
        );
        let light = targets
            .iter()
            .find(|field| field.name == "scene_light")
            .unwrap();
        assert!(
            light.means.contains("`strength`, a number of at least 0"),
            "{}",
            light.means
        );
        let draw = targets
            .iter()
            .find(|field| field.name == "item:draw")
            .unwrap();
        assert!(
            draw.means.contains("those of any item") && !draw.means.contains("`shown`"),
            "{}",
            draw.means
        );
        let group = targets.iter().find(|field| field.name == "group").unwrap();
        assert!(
            group.means.contains("`scale`, a number or [sx, sy]"),
            "{}",
            group.means
        );
        for field in track_fields()
            .iter()
            .chain(&transition_fields())
            .chain(&targets)
            .chain(&ease_fields())
        {
            assert_eq!(field.since, FIRST, "{field:?}");
        }
    }

    #[test]
    fn the_chimes_are_the_crates_kinds_each_with_its_words_and_what_sets_it_off() {
        let chimes = chime_fields();
        let names: Vec<&str> = chimes.iter().map(|field| field.name.as_str()).collect();
        assert_eq!(names, ["board", "show", "chat"]);
        for field in &chimes {
            let kind: crate::ChimeKind = serde_json::from_value(json!(field.name)).unwrap();
            assert_eq!(crate::ChimeKind::named(&field.name), Some(kind));
            assert!(field.means.contains(kind.words()), "{field:?}");
            assert!(field.means.contains("agent's"), "{field:?}");
            assert_eq!(field.since, FIRST, "{field:?}");
        }
        assert_eq!(crate::ChimeKind::named("bell"), None);
    }

    #[test]
    fn a_patchs_changes_are_the_crates_in_its_order_with_their_types() {
        let fields = change_fields();
        let names: Vec<&str> = fields.iter().map(|field| field.name.as_str()).collect();
        assert_eq!(names, crate::Change::NAMES);
        let samples = [
            json!({"id": "intro", "content": every_field("text")}),
            json!("intro"),
            json!({"item": "intro", "caption": "as of today"}),
            json!({"item": "intro"}),
            json!("The plan"),
            json!({"bpm": 90, "swing": null}),
        ];
        for (field, sample) in fields.iter().zip(&samples) {
            assert!(
                is_of(sample, &field.r#type),
                "`{}` is not a {}",
                field.name,
                field.r#type
            );
            let change = json!({ field.name.as_str(): sample });
            assert!(
                serde_json::from_value::<crate::Change>(change.clone()).is_ok(),
                "{change}"
            );
        }
    }

    #[test]
    fn the_types_of_a_state_value_are_the_crates_with_their_json_types() {
        let types = value_types();
        let names: Vec<&str> = types.iter().map(|info| info.name.as_str()).collect();
        assert_eq!(names, crate::StateType::ALL.map(crate::StateType::name));
        for (info, sample) in types.iter().zip([json!(90), json!(true), json!("Am")]) {
            assert!(is_of(&sample, &info.r#type), "{}", info.name);
            let value: crate::StateValue = serde_json::from_value(sample).unwrap();
            assert_eq!(value.type_of().name(), info.name);
        }
        assert!(types[2].means.contains("65,536"), "{}", types[2].means);
        assert!(types[2].means.contains("1,048,576"), "{}", types[2].means);
    }

    #[test]
    fn a_canvas_describes_the_requests_it_answers_with_everything_else_this_crate_says() {
        let described = description();
        assert_eq!(described.build, BUILD);
        assert_eq!(described.protocol, PROTOCOL_VERSION);
        assert_eq!(described.requests, answered());
        assert!(
            described
                .requests
                .iter()
                .any(|command| command == "describe")
        );
        for (later, arrives) in NOT_YET {
            assert!(Request::COMMANDS.contains(later), "`{later}` is no request");
            assert!(!described.requests.iter().any(|command| command == later));
            assert!(!arrives.is_empty());
        }
        assert_eq!(
            described.requests.len() + NOT_YET.len() + FOR_TESTS.len(),
            Request::COMMANDS.len()
        );
        // A canvas started for tests answers the requests for tests too, in the protocol's order, and says all else
        // as one with a window says it.
        let for_tests = description_when(true);
        assert_eq!(for_tests.requests, answered_when(true));
        assert_eq!(
            for_tests.requests.len(),
            described.requests.len() + FOR_TESTS.len()
        );
        for command in FOR_TESTS {
            assert!(
                Request::COMMANDS.contains(command),
                "`{command}` is no request"
            );
            assert!(
                for_tests
                    .requests
                    .iter()
                    .any(|answered| answered == command)
            );
            assert!(
                !described
                    .requests
                    .iter()
                    .any(|answered| answered == command)
            );
        }
        assert_eq!(for_tests.steps, step_fields());
        assert!(described.steps.is_empty());
        let written = serde_json::to_value(&for_tests).unwrap();
        assert_eq!(
            serde_json::from_value::<Description>(written).unwrap(),
            for_tests
        );
        assert_eq!(
            Description {
                requests: described.requests.clone(),
                steps: Vec::new(),
                ..for_tests
            },
            described
        );
        assert!(
            serde_json::to_value(&described)
                .unwrap()
                .get("steps")
                .is_none(),
            "a canvas with a window says nothing of the stand-in's steps"
        );
        assert_eq!(described.kinds, kinds());
        assert_eq!(described.item, item_fields());
        assert_eq!(described.layout, layout_fields());
        assert_eq!(described.apply, apply_fields());
        assert_eq!(described.changes, change_fields());
        assert_eq!(described.values, value_types());
        assert_eq!(described.event, event_fields());
        assert_eq!(described.events, event_kinds());
        assert_eq!(described.limits.len(), 81);
        assert_eq!(described.limits["scene_nodes"], 1_000);
        assert_eq!(described.limits["scene_shadowed_lamps"], 4);
        assert_eq!(described.limits["board_shadowed_lamps"], 8);
        assert_eq!(described.limits["scene_triangles"], 10_000_000);
        assert_eq!(described.limits["board_triangles"], 20_000_000);
        assert_eq!(described.limits["scene_suns"], 10);
        assert_eq!(described.limits["scene_lamps"], 64);
        assert_eq!(described.limits["board_scenes"], 16);
        assert_eq!(described.limits["sounds"], 32);
        assert_eq!(described.limits["sound_secs"], 86_400);
        assert_eq!(described.limits["snapshot_moments"], 16);
        assert_eq!(described.limits["page_points"], 10_000);
        assert_eq!(described.limits["search_bytes"], 1_024);
        assert_eq!(described.moments, moment_fields());
        assert_eq!(described.snapshot, snapshot_fields());
        assert_eq!(described.chimes, chime_fields());
        assert_eq!(described.limits["tracks"], 256);
        assert_eq!(described.limits["track_keys"], 1_000);
        assert_eq!(described.limits["board_track_keys"], 10_000);
        assert_eq!(described.limits["transitions"], 256);
        assert_eq!(described.limits["transition_secs"], 10);
        assert_eq!(described.tracks, track_fields());
        assert_eq!(described.transitions, transition_fields());
        assert_eq!(described.targets, target_fields());
        assert_eq!(described.eases, ease_fields());
        assert_eq!(described.limits["clocks"], 16);
        assert_eq!(described.limits["cues"], 256);
        assert_eq!(described.limits["cues_a_frame"], 32);
        assert_eq!(described.limits["tempo"], 1_000);
        assert_eq!(described.limits["beats"], 1_000_000);
        assert_eq!(described.limits["feed_entries"], 1_000);
        assert_eq!(described.limits["feeds_bytes"], 2 * 1_048_576);
        assert_eq!(described.limits["say_spans"], 1_000);
        assert_eq!(described.limits["say_bytes"], 16_384);
        assert_eq!(described.limits["chat_line_bytes"], 4_096);
        assert_eq!(described.limits["working_bytes"], 160);
        assert_eq!(described.limits["working_secs"], 3_600);
        assert_eq!(described.limits["notes"], 200);
        assert_eq!(described.limits["note_bytes"], 4_096);
        for command in ["note_add", "note_list", "note_remove", "say", "working"] {
            assert!(
                described
                    .requests
                    .iter()
                    .any(|answered| answered == command),
                "a canvas lists `{command}` among the requests it answers"
            );
        }
        assert_eq!(described.operators, operator_fields());
        assert_eq!(described.limits["trigger_actions"], 256);
        assert_eq!(described.limits["trigger_sends"], 8);
        assert_eq!(described.limits["trigger_send_bytes"], 1024 * 1024);
        assert_eq!(described.limits["watch_queue"], 1_000);
        assert_eq!(described.limits["watches"], 64);
        assert!(
            described.requests.iter().any(|command| command == "watch"),
            "a canvas lists `watch` among the requests it answers"
        );
        assert_eq!(described.limits["events_kept"], 10_000);
        assert_eq!(described.limits["events_kept_bytes"], 8 * 1024 * 1024);
        assert_eq!(described.limits["events_page"], 1_000);
        assert_eq!(described.limits["events_page_bytes"], 1024 * 1024);
        assert_eq!(described.limits["wait_secs"], 110);
        assert_eq!(described.limits["content_bytes"], 16 * 1024 * 1024);
        assert_eq!(described.limits["parted_bytes"], 256 * 1024 * 1024);
        assert_eq!(described.limits["open_puts"], 4);
        assert_eq!(described.limits["part_idle_secs"], 600);
        assert_eq!(described.limits["store_bytes"], 16 * 1024 * 1024 * 1024);
        assert_eq!(described.limits["state_names"], 1_000);
        assert_eq!(described.limits["state_text_bytes"], 65_536);
        assert_eq!(described.limits["state_bytes"], 1_048_576);
        assert_eq!(described.limits["layout_depth"], 32);
        assert_eq!(described.limits["patch_changes"], 1_000);
        assert_eq!(described.limits["id_bytes"], 64);

        let written = serde_json::to_value(&described).unwrap();
        let read: Description = serde_json::from_value(written).unwrap();
        assert_eq!(read, described);
        // A description of another build, with a field this one does not know and without the ones it lacks.
        let other: Description =
            serde_json::from_value(json!({"build": "0.0.9", "requests": ["status"], "clocks": []}))
                .unwrap();
        assert_eq!(other.build, "0.0.9");
        assert!(other.kinds.is_empty() && other.limits.is_empty());
        assert!(other.apply.is_empty() && other.changes.is_empty() && other.values.is_empty());
        assert!(other.event.is_empty() && other.events.is_empty());
        assert!(
            other.actions.is_empty() && other.triggers.is_empty() && other.key_names.is_empty()
        );
        // A limit in a shape this build does not read is passed over, and the rest of the description reads.
        let shaped: Description = serde_json::from_value(json!({
            "build": "0.9.0",
            "limits": {"content_bytes": 1, "frame_secs": 0.5, "snapshot_side": [16, 4096], "label_bytes": 7}
        }))
        .unwrap();
        assert_eq!(
            shaped.limits,
            BTreeMap::from([
                ("content_bytes".to_owned(), 1),
                ("label_bytes".to_owned(), 7)
            ])
        );
        assert!(serde_json::from_value::<Description>(json!({"requests": []})).is_err());
    }

    /// An event of every kind the protocol has, as the canvas would write it, with every field its payload may have.
    fn every_event_kind() -> Vec<crate::EventKind> {
        use crate::EventKind;
        let item = Id::new("play").unwrap();
        let every = vec![
            EventKind::Note {
                note: 3,
                item: Some(item.clone()),
                point: Some([5, 6]),
                at: Some([0.5, 1.0, 0.0]),
                node: Some(Id::new("seat").unwrap()),
                text: "louder".into(),
            },
            EventKind::Rating {
                helpful: false,
                revision: 7,
            },
            EventKind::Chat {
                item: Id::new("chat").unwrap(),
                entry: 2,
                text: "Yes, go ahead.".into(),
            },
            EventKind::Restored {
                from: 3,
                revision: 8,
            },
            EventKind::Archived {},
            EventKind::Removed {},
            EventKind::Handed {
                how: crate::HandedHow::Drop,
                what: crate::HandedWhat::File,
                name: Some("riff.ogg".into()),
                item: Some(item.clone()),
                size: 3,
                hash: crate::ContentHash::of(b"ogg"),
            },
            EventKind::Press {
                item: item.clone(),
                label: "Play".into(),
            },
            // Every field given, so that the payload shows each.
            EventKind::Send {
                link: Some(Id::new("open").unwrap()),
                what: Id::new("note").unwrap(),
                values: crate::State::from([(
                    Id::new("text").unwrap(),
                    crate::StateValue::Text("hi".into()),
                )]),
                item: Some(item),
                label: Some("Note".into()),
                point: Some(crate::Point::Units([3.0, 4.5])),
                shape: Some(Id::new("dot").unwrap()),
                node: Some(Id::new("seat").unwrap()),
                normal: Some(Box::new([0.0, 1.0, 0.0])),
                mesh: Some("Seat".into()),
                key: Some("Ctrl+Enter".into()),
                when: Some(Id::new("text").unwrap()),
                clock: Some(Id::new("song").unwrap()),
                beat: Some(4.0),
                at: Some(Box::new([0.25, 0.2, 0.0])),
            },
        ];
        for kind in &every {
            // No wildcard: a kind added to the crate stops this compiling until the list above has it.
            match kind {
                EventKind::Note { .. }
                | EventKind::Rating { .. }
                | EventKind::Chat { .. }
                | EventKind::Restored { .. }
                | EventKind::Archived {}
                | EventKind::Removed {}
                | EventKind::Handed { .. }
                | EventKind::Press { .. }
                | EventKind::Send { .. } => {}
            }
        }
        every
    }

    #[test]
    fn describe_lists_the_event_kinds_the_canvas_sends_each_with_its_payloads_fields_and_types() {
        let every = every_event_kind();
        let written: Vec<Value> = every
            .iter()
            .map(|kind| serde_json::to_value(kind).unwrap())
            .collect();
        let names: Vec<&str> = written
            .iter()
            .map(|wire| wire["kind"].as_str().unwrap())
            .collect();
        let described = event_kinds();
        // The kinds sent and the kinds still to come are the protocol's, each once.
        let mut listed: Vec<&str> = described
            .iter()
            .map(|info| info.kind.as_str())
            .chain(EVENTS_LATER.iter().map(|(kind, _)| *kind))
            .collect();
        listed.sort_unstable();
        let mut all = names.clone();
        all.sort_unstable();
        assert_eq!(listed, all);
        assert!(EVENTS_LATER.iter().all(|(_, brings)| !brings.is_empty()));
        for info in &described {
            let wire = &written[names.iter().position(|name| *name == info.kind).unwrap()];
            let keys: BTreeSet<&str> = wire["payload"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            let fields: BTreeSet<&str> = info
                .payload
                .iter()
                .map(|field| field.name.as_str())
                .collect();
            assert_eq!(keys, fields, "the payload of `{}`", info.kind);
            for field in &info.payload {
                assert!(
                    is_of(&wire["payload"][&field.name], &field.r#type),
                    "`{}` of `{}` is not a {}",
                    field.name,
                    info.kind,
                    field.r#type
                );
            }
            assert!(!info.means.is_empty() && info.since == FIRST, "{info:?}");
        }
        assert_eq!(
            described
                .iter()
                .map(|info| info.kind.as_str())
                .collect::<Vec<_>>(),
            [
                "press", "send", "note", "rating", "chat", "restored", "archived", "removed",
                "handed"
            ]
        );
        // This build sends every kind, and a question's answer is a `send`: no list has a kind `answer` any more.
        assert_eq!(listed.len(), described.len(), "{EVENTS_LATER:?}");
        assert!(
            !names.contains(&"answer") && EVENTS_LATER.iter().all(|(kind, _)| *kind != "answer"),
            "{names:?}"
        );
        let rating = described.iter().find(|info| info.kind == "rating").unwrap();
        let required: Vec<(&str, &str, bool)> = rating
            .payload
            .iter()
            .map(|field| (field.name.as_str(), field.r#type.as_str(), field.required))
            .collect();
        assert_eq!(
            required,
            [("helpful", "boolean", true), ("revision", "number", true)]
        );
        let note = described.iter().find(|info| info.kind == "note").unwrap();
        let required: Vec<(&str, bool)> = note
            .payload
            .iter()
            .map(|field| (field.name.as_str(), field.required))
            .collect();
        assert_eq!(
            required,
            [
                ("note", true),
                ("item", false),
                ("point", false),
                ("at", false),
                ("node", false),
                ("text", true)
            ]
        );
    }

    #[test]
    fn the_operators_and_each_kinds_live_properties_are_the_crates_with_their_types_and_caps() {
        let operators = operator_fields();
        let names: Vec<&str> = operators.iter().map(|field| field.name.as_str()).collect();
        assert_eq!(names, crate::Expression::OPERATORS);
        // serde names every operator an expression reads when it meets one it does not.
        let error = serde_json::from_value::<crate::Expression>(json!({"undescribed": 1}))
            .unwrap_err()
            .to_string();
        assert_eq!(listed_after(&error, "expected one of "), names);
        let samples = [
            json!({"value": "count"}),
            json!({"eq": [1, 2]}),
            json!({"ne": ["a", "b"]}),
            json!({"lt": [1, 2]}),
            json!({"le": [1, 2]}),
            json!({"gt": [1, 2]}),
            json!({"ge": [1, 2]}),
            json!({"and": [true, false]}),
            json!({"or": [true, false]}),
            json!({"not": true}),
            json!({"add": [1, 2]}),
            json!({"sub": [1, 2]}),
            json!({"mul": [1, 2]}),
            json!({"div": [1, 2]}),
            json!({"mod": [1, 2]}),
            json!({"choose": [true, 1, 2]}),
            json!({"format": ["{} of {}", 1, 2]}),
            json!({"clock": "song"}),
            json!({"playing": "song"}),
            json!({"sounding": "chime"}),
            json!({"abs": -1}),
            json!({"floor": 1.5}),
            json!({"round": 1.5}),
            json!({"sqrt": 4}),
            json!({"sin": 30}),
            json!({"cos": 60}),
            json!({"atan2": [1, 1]}),
            json!({"min": [1, 2]}),
            json!({"max": [1, 2]}),
            json!({"clamp": [5, 0, 1]}),
            json!({"lookup": [1, "a", "b"]}),
            json!({"len": "words"}),
            json!({"random": [1]}),
            json!({"held": "W"}),
        ];
        assert_eq!(
            operators.len(),
            samples.len(),
            "every operator has a sample"
        );
        for (field, sample) in operators.iter().zip(&samples) {
            assert!(
                is_of(&sample[&field.name], &field.r#type),
                "`{}` is not a {}",
                field.name,
                field.r#type
            );
            assert!(
                !field.required && field.since == FIRST && !field.means.is_empty(),
                "{field:?}"
            );
            let read: crate::Expression = serde_json::from_value(sample.clone()).unwrap();
            assert_eq!(read.check(), Ok(()), "{sample}");
        }
        // Each kind lists the live properties its items may give, each an expression, and an item of the kind reads
        // and keeps its rules with every one of them, and is refused one it lacks.
        for info in kinds() {
            let properties: Vec<&str> = info.live.iter().map(|field| field.name.as_str()).collect();
            assert_eq!(properties, Live::of_kind(&info.kind), "a {}", info.kind);
            let mut live = serde_json::Map::new();
            for field in &info.live {
                assert_eq!(field.r#type, "expression", "{field:?}");
                assert!(!field.required && field.since == FIRST, "{field:?}");
                let sample = match Live::type_of(&field.name) {
                    crate::StateType::Bool => json!(true),
                    crate::StateType::Number => json!(0.5),
                    crate::StateType::Text => json!("words"),
                };
                live.insert(field.name.clone(), sample);
            }
            let item: Item = serde_json::from_value(json!({
                "id": "a",
                "content": every_field(&info.kind),
                "live": live
            }))
            .unwrap();
            assert_eq!(item.check_live(), Ok(()), "a {}", info.kind);
            assert_eq!(serde_json::to_value(&item.live).unwrap(), json!(live));
            for lacked in Live::PROPERTIES
                .iter()
                .filter(|property| !properties.contains(property))
            {
                let item: Item = serde_json::from_value(json!({
                    "id": "a",
                    "content": every_field(&info.kind),
                    "live": {*lacked: "words"}
                }))
                .unwrap();
                assert_eq!(item.check_live().unwrap_err().code, crate::Code::BadContent);
            }
        }
        // Every live property is some kind's, and the layout's node has `shown`.
        let error = serde_json::from_value::<Live>(json!({"undescribed": 1}))
            .unwrap_err()
            .to_string();
        assert_eq!(listed_after(&error, "expected one of "), Live::PROPERTIES);
        let described = description();
        assert_eq!(described.limits["expression_nodes"], 256);
        assert_eq!(described.limits["expression_depth"], 16);
        assert_eq!(described.limits["board_expression_nodes"], 4_096);
        assert_eq!(described.operators, operators);
        let written = serde_json::to_value(&described).unwrap();
        assert_eq!(written["kinds"][10]["kind"], "button");
        assert_eq!(written["kinds"][10]["live"][1]["name"], "enabled");
        let older: KindInfo = serde_json::from_value(json!({"kind": "text"})).unwrap();
        assert!(
            older.live.is_empty(),
            "a kind from before live properties reads"
        );
    }

    #[test]
    fn an_actions_keys_and_what_runs_actions_are_the_crates_with_their_types() {
        // serde names every key an action reads when it meets one it does not.
        let error =
            serde_json::from_value::<crate::Action>(json!({"toggle": "a", "undescribed": 1}))
                .unwrap_err()
                .to_string();
        let listed: BTreeSet<String> = listed_after(&error, "expected one of ")
            .into_iter()
            .collect();
        let fields = action_fields();
        let names: Vec<&str> = fields.iter().map(|field| field.name.as_str()).collect();
        assert_eq!(names, crate::Action::KEYS);
        assert_eq!(
            listed,
            names.iter().map(|name| (*name).to_owned()).collect()
        );
        let samples = [
            json!({"set": {"mode": "edit"}}),
            json!({"toggle": "on"}),
            json!({"step": "slide", "by": 1, "min": 0, "max": 2, "wrap": true}),
            json!({"send": "note", "values": ["text"]}),
            json!({"clock": "song", "transport": "play", "seek": 0}),
            json!({"sound": "chime", "transport": "play"}),
        ];
        for field in &fields {
            let sample = samples
                .iter()
                .find_map(|action| action.get(&field.name))
                .unwrap_or_else(|| panic!("no sample gives `{}`", field.name));
            assert!(
                is_of(sample, &field.r#type),
                "`{}` is not a {}",
                field.name,
                field.r#type
            );
            assert!(
                !field.required && field.since == FIRST && !field.means.is_empty(),
                "{field:?}"
            );
        }
        for action in samples {
            let read: crate::Action = serde_json::from_value(action.clone()).unwrap();
            assert_eq!(read.check(), Ok(()), "{action}");
        }
        let triggers = trigger_fields();
        let names: Vec<&str> = triggers.iter().map(|field| field.name.as_str()).collect();
        assert_eq!(names, ["do", "keys", "when", "cues"]);
        // An item's `do` and the document's `keys` and `when` are described where they are given as well.
        let item_do = item_fields()
            .into_iter()
            .find(|field| field.name == "do")
            .unwrap();
        assert_eq!(item_do.r#type, triggers[0].r#type);
        for name in ["keys", "when"] {
            let given = apply_fields()
                .into_iter()
                .find(|field| field.name == name)
                .unwrap();
            let trigger = triggers.iter().find(|field| field.name == name).unwrap();
            assert_eq!(given.r#type, trigger.r#type, "{name}");
        }
        let described = description();
        assert_eq!(described.actions, fields);
        assert_eq!(described.triggers, triggers);
        // Every key egui names but the canvas's own, F5 and F6, in egui's order.
        let bindable: Vec<&str> = crate::action::KEY_NAMES
            .iter()
            .copied()
            .filter(|name| !crate::action::CANVAS_KEYS.contains(name))
            .collect();
        assert_eq!(described.key_names, bindable);
        assert!(
            !described
                .key_names
                .iter()
                .any(|name| name == "F5" || name == "F6")
        );
        assert_eq!(described.limits["actions"], 32);
        assert_eq!(described.limits["keys"], 100);
        assert_eq!(described.limits["whens"], 100);
        assert_eq!(described.limits["action_names"], 32);
    }

    #[test]
    fn the_fields_of_an_event_are_described_in_the_order_an_event_writes_them() {
        let event = crate::Event {
            seq: 3,
            time: 1_765_400_000.125,
            session: Id::new("s1").unwrap(),
            board: Id::new("song").unwrap(),
            by: By::StandIn,
            what: crate::EventKind::Press {
                item: Id::new("play").unwrap(),
                label: "Play".into(),
            },
        };
        let wire = serde_json::to_value(&event).unwrap();
        let keys: BTreeSet<&str> = wire
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        let fields = event_fields();
        let names: BTreeSet<&str> = fields.iter().map(|field| field.name.as_str()).collect();
        assert_eq!(keys, names);
        // In the order the line writes them, which a JSON value read back does not keep.
        let line = serde_json::to_string(&event).unwrap();
        let at: Vec<usize> = fields
            .iter()
            .map(|field| line.find(&format!("\"{}\":", field.name)).unwrap())
            .collect();
        assert!(at.is_sorted(), "{line}");
        for field in &fields {
            assert!(
                is_of(&wire[&field.name], &field.r#type),
                "`{}` is not a {}",
                field.name,
                field.r#type
            );
        }
        let by = &fields[4].means;
        assert!(by.contains("`person`") && by.contains("`stand_in`"), "{by}");
    }

    #[test]
    fn counts_read_as_the_page_writes_them() {
        assert_eq!(thousands(7), "7");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1_000), "1,000");
        assert_eq!(thousands(50_000_000_u64), "50,000,000");
        assert_eq!(bytes(16 * 1024 * 1024), "16 MiB");
        assert_eq!(bytes(4_096), "4,096 bytes");
        assert_eq!(bytes(1024 * 1024 + 1), "1,048,577 bytes");
    }

    #[test]
    fn a_description_reads_back_as_it_was_written_and_with_fields_a_newer_canvas_adds() {
        let infos = kinds();
        let mut written = serde_json::to_value(&infos).unwrap();
        assert_eq!(written[0]["fields"][0]["type"], "string");
        let read: Vec<KindInfo> = serde_json::from_value(written.clone()).unwrap();
        assert_eq!(read, infos);

        written[0]["tracks"] = json!(["scroll"]);
        written[0]["fields"][0]["default"] = json!("");
        let read: Vec<KindInfo> = serde_json::from_value(written).unwrap();
        assert_eq!(read, infos);
    }

    #[test]
    fn a_description_reads_without_the_fields_an_older_canvas_lacks_but_not_without_a_name() {
        let kind: KindInfo = serde_json::from_value(json!({"kind": "chart"})).unwrap();
        assert_eq!(kind.kind, "chart");
        assert!(kind.shows.is_empty() && kind.since.is_empty());
        assert!(kind.fields.is_empty() && kind.limits.is_empty());
        let field: FieldInfo = serde_json::from_value(json!({"name": "wrap"})).unwrap();
        assert_eq!(field.name, "wrap");
        assert!(!field.required && field.r#type.is_empty() && field.since.is_empty());

        assert!(serde_json::from_value::<KindInfo>(json!({"shows": "a chart"})).is_err());
        assert!(serde_json::from_value::<FieldInfo>(json!({"type": "string"})).is_err());
    }
}
