//! Requests: what a client asks of the canvas, and the line that carries it.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use serde::de::{self, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;

use crate::{
    Bytes, Change, Clocks, Code, ContentHash, DEFAULT_WORKING_SECS, Failure, Id, Item, ItemSet,
    Keys, MAX_ANSWER_SECS, MAX_LINE_BYTES, MAX_PATCH_CHANGES, MAX_SMALL_LINE_BYTES, MAX_WAIT_SECS,
    MAX_WORKING_BYTES, MAX_WORKING_SECS, Node, PROTOCOL_VERSION, State, StateValue, Step, Track,
    Transition, Transport, When,
};

/// One request with what surrounds it: the line a client writes to the socket.
///
/// ```json
/// {"protocol": 1, "session": "a1", "request": {"command": "board_new", "board": "plan", "title": "The plan"}}
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    /// The protocol version the client speaks: the [`PROTOCOL_VERSION`] of its build.
    pub protocol: u32,
    /// The agent session the request comes from. A session reaches only its own boards and their events. Every
    /// request names one but `status`, `stop`, `describe`, `board_list` with `all`, `content_put`, `content_part`,
    /// `content_has` and `content_get` ([`Request::needs_session`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<Id>,
    /// What the client asks.
    pub request: Request,
}

impl Call {
    /// A call from this build, which speaks [`PROTOCOL_VERSION`].
    pub fn new(session: Option<Id>, request: Request) -> Self {
        Self {
            protocol: PROTOCOL_VERSION,
            session,
            request,
        }
    }

    /// The session the request comes from, or the failure that says it needs one and came without.
    pub fn require_session(&self) -> Result<&Id, Failure> {
        self.session.as_ref().ok_or_else(|| {
            Failure::new(
                Code::SessionRequired,
                format!(
                    "`{}` needs a session, and the request names none",
                    self.request.command()
                ),
                "pass --session with a name for this agent session, or set CANVAS_SESSION",
            )
        })
    }
}

/// What a client asks of the canvas, named by its `command`. Each one's result is the type its line names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    /// The canvas's versions, how long it has run, and how many sessions and boards it holds:
    /// [`Status`](crate::Status). Answered whatever the protocol version: [`read_call`] reads it from the version
    /// and the command alone, and passes over whatever else the line holds.
    Status,
    /// End the canvas; its boards stay on disk. The result is `null`. Read as `status` is, whatever the version.
    Stop,
    /// What the canvas knows: the requests it answers, the fields of an item and of a layout's node, the kinds of
    /// item with their fields, and its limits: [`Description`](crate::describe::Description). A client newer than the
    /// canvas learns from it what the canvas lacks.
    Describe,
    /// Make a board, or give the session's board of that id a new title: [`BoardCreated`](crate::BoardCreated).
    BoardNew {
        /// The board's id in its session.
        board: Id,
        /// The title on the board's tab.
        title: String,
    },
    /// Make the session's board what a document says, in one call: its title, its items in their order, its layout,
    /// the names of its state with their starting values, and what it does by itself, its keys and its whens:
    /// [`BoardApplied`](crate::BoardApplied). The board is
    /// made when the session has none of that id, and the items the document does not name are removed, so that the
    /// document is the board. A document that changes nothing makes no revision, and one with problems changes
    /// nothing: it is refused with [`Code::BadDocument`], which lists every problem found, each with its place.
    BoardApply {
        /// The board.
        board: Id,
        /// The title on the board's tab; the board's id when not given.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// The board's items, in their order, each with its content or its content's hash.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        items: Vec<Item>,
        /// The board's layout; the default, one column, when not given.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layout: Option<Node>,
        /// The names of the board's state, each with its starting value, whose type the name keeps; none when not
        /// given, or `null`. A name the board holds a value of the same type for keeps that value, unless `reset_state`
        /// says to start again; any other starts from its starting value, and a name the document does not declare is
        /// taken away with its value. At most [`MAX_STATE_NAMES`](crate::MAX_STATE_NAMES) names.
        #[serde(
            default,
            skip_serializing_if = "State::is_empty",
            deserialize_with = "crate::state::names_or_none"
        )]
        state: State,
        /// The keys the board binds, each with the actions it runs as the person presses it while the board is in
        /// front and no widget has the keyboard ([`Keys`]): at most [`MAX_KEYS`](crate::MAX_KEYS). None when not
        /// given.
        #[serde(default, skip_serializing_if = "Keys::is_empty")]
        keys: Keys,
        /// The values the board follows, each with the actions it runs as the value changes ([`When`]): at most
        /// [`MAX_WHENS`](crate::MAX_WHENS). None when not given.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        when: Vec<When>,
        /// Since 0.1.0 (canvas #49): the board's clocks, each by its name with its tempo, its loop and its cues
        /// ([`Clocks`]): at most [`MAX_CLOCKS`](crate::MAX_CLOCKS). A clock the board has keeps whether it runs and
        /// where it stands while the document declares it; one it no longer declares goes. None when not given.
        #[serde(default, skip_serializing_if = "Clocks::is_empty")]
        clocks: Clocks,
        /// Since 0.1.0 (canvas #50): the board's tracks, each the keys of one property against one of its clocks
        /// ([`Track`]): at most [`MAX_TRACKS`](crate::track::MAX_TRACKS). None when not given.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tracks: Vec<Track>,
        /// Since 0.1.0 (canvas #50): the board's transitions, each easing a property to its new value as it changes
        /// ([`Transition`]): at most [`MAX_TRANSITIONS`](crate::track::MAX_TRANSITIONS). None when not given.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        transitions: Vec<Transition>,
        /// Whether the board's tab comes to the front inside the canvas once the call is done, as `board_show`
        /// brings it.
        #[serde(default, skip_serializing_if = "is_false")]
        show: bool,
        /// Whether every value of the board's state starts again from its starting value, rather than keep the value
        /// it has. It changes no revision of its own: a document the board has already, applied with it, starts the
        /// values again and makes no revision.
        #[serde(default, skip_serializing_if = "is_false")]
        reset_state: bool,
        /// Since 0.1.0 (canvas #73): whether the revision the call makes is a refresh, not history, as of a board kept
        /// live. It keeps its number, and the board's next revision, of either kind, takes its place on disk, so that
        /// the board's history holds what was authored. A call without it on a board whose latest revision is a
        /// refresh, which changes nothing else, keeps that revision as history.
        #[serde(default, skip_serializing_if = "is_false")]
        transient: bool,
    },
    /// Change the session's board by a list of small changes, in one call: [`BoardPatched`](crate::BoardPatched).
    /// Each [`Change`] meets the board as the changes before it left it, and they apply together or not at all, as
    /// one revision. A patch that changes nothing makes no revision, and one with problems changes nothing: it is
    /// refused with [`Code::BadDocument`], which lists every problem found, each with its place, `changes[2]` for the
    /// third change. A patch changes a board the session has, and `board_apply` or `board_new` makes one: a board the
    /// session does not have is [`Code::NoSuchBoard`].
    BoardPatch {
        /// The board.
        board: Id,
        /// The changes, in the order they apply: at most [`MAX_PATCH_CHANGES`].
        changes: Vec<Change>,
        /// Whether the board's tab comes to the front inside the canvas once the patch is made, as `board_show`
        /// brings it.
        #[serde(default, skip_serializing_if = "is_false")]
        show: bool,
        /// Since 0.1.0 (canvas #73): whether the revision the patch makes is a refresh, not history, as
        /// `board_apply`'s `transient` says.
        #[serde(default, skip_serializing_if = "is_false")]
        transient: bool,
    },
    /// The session's boards, or with `all` every board with its session: [`BoardList`](crate::BoardList).
    BoardList {
        /// Every session's boards rather than the session's own.
        #[serde(default, skip_serializing_if = "is_false")]
        all: bool,
        /// Since 0.1.0 (canvas #34): only the boards that hold each of these words, case aside ([`search_words`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        search: Option<String>,
    },
    /// A board, at its latest revision or at `revision`: [`Board`](crate::Board).
    BoardGet {
        /// The board.
        board: Id,
        /// The revision to read back; the latest when not given.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<u64>,
    },
    /// Remove a board: [`BoardRemoved`](crate::BoardRemoved). Removing one that is not there is no failure.
    BoardRemove {
        /// The board.
        board: Id,
    },
    /// Bring the board's tab to the front inside the canvas and mark it, without raising the window over the
    /// person's work: [`BoardShown`](crate::BoardShown).
    BoardShow {
        /// The board.
        board: Id,
        /// Since 0.1.0 (canvas #52): whether the window shows the board in the full view, which hides the tab bar
        /// and fills the window with the board: true brings it to the front and into the full view, false leaves
        /// the full view; none, when not given, leaves the view as it is.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        full: Option<bool>,
    },
    /// Put an item on a board, replacing the item of the same id, which keeps its place:
    /// [`ItemWritten`](crate::ItemWritten).
    ItemPut {
        /// The board.
        board: Id,
        /// The item, with its content.
        item: Item,
        /// Since 0.1.0 (canvas #73): whether the revision the put makes is a refresh, not history, as
        /// `board_apply`'s `transient` says.
        #[serde(default, skip_serializing_if = "is_false")]
        transient: bool,
    },
    /// Remove an item from a board: [`ItemRemoved`](crate::ItemRemoved). The layout loses it too, with any row or
    /// column it leaves empty ([`Node::without_item`]). Removing one that is not there is no failure.
    ItemRemove {
        /// The board.
        board: Id,
        /// The item's id.
        item: Id,
    },
    /// Set a board's layout, or with none go back to the default, one column:
    /// [`LayoutWritten`](crate::LayoutWritten). Every item the layout names must be on the board; the layout the
    /// board has already changes nothing, and makes no revision.
    LayoutSet {
        /// The board.
        board: Id,
        /// The layout; `null` or absent for the default.
        #[serde(default)]
        layout: Option<Node>,
    },
    /// The values of a board's state now, every one or those named: [`StateRead`](crate::StateRead). A name the
    /// board's document does not declare is [`Code::NoSuchState`], whose message names every such name asked for.
    StateGet {
        /// The board.
        board: Id,
        /// The names to read; every name the board declares when none is given. At most
        /// [`MAX_STATE_NAMES`](crate::MAX_STATE_NAMES), as a board declares no more: reading stops past them, with
        /// [`Code::TooLarge`].
        #[serde(
            default,
            skip_serializing_if = "Vec::is_empty",
            deserialize_with = "crate::state::asked_names"
        )]
        names: Vec<Id>,
    },
    /// Set values of a board's state, together or not at all: [`StateWritten`](crate::StateWritten). Each name must be
    /// one the board's latest document declares, and each value of the type of its starting value and within its
    /// caps; a call with a problem changes nothing, and is refused with [`Code::BadDocument`], which lists every
    /// problem found, each at its value's place, such as `values.bpm`. Values are not revisions: the board's revision
    /// stays as it is, and its tab is not marked.
    StateSet {
        /// The board.
        board: Id,
        /// Each name with its value now.
        #[serde(deserialize_with = "crate::state::names")]
        values: State,
    },
    /// Since 0.1.0 (canvas #49): seek a clock of a board, play it, pause it or flip between the two, or seek it and
    /// then play, pause or flip it, as a `clock` action does, and answer it as it stands then:
    /// [`ClockRead`](crate::ClockRead). It needs `transport`, `seek` or both. A clock the board's document does not
    /// declare is [`Code::NoSuchClock`]. Whether it runs and where it stands are the board's state, not a revision.
    Clock {
        /// The board.
        board: Id,
        /// The clock.
        clock: Id,
        /// Whether it plays, pauses or flips, after the seek; none when not given.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transport: Option<Transport>,
        /// The position it goes to first, in beats, within
        /// [`MAX_BEATS`](crate::clock::MAX_BEATS) either side of 0; none when not given.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            serialize_with = "crate::control::write_some_number"
        )]
        seek: Option<f64>,
    },
    /// Keep a content in the canvas's store, and answer its hash: [`ContentKept`](crate::ContentKept). An item names
    /// it by that hash from then on, in place of its bytes ([`Content::Stored`](crate::Content::Stored)). The store is
    /// the canvas's, not a session's, so it needs no session. A content the store holds already is not written
    /// again, and a copy of it the disk spoiled is mended.
    ContentPut {
        /// The content's bytes, as the store keeps them for its kind: a text's UTF-8, an image's file, a table as
        /// the JSON object of its columns and rows.
        bytes: Bytes,
    },
    /// Since 0.1.0 (canvas #60): one part of a content put in parts, one too large for a `content_put`, of up to
    /// [`MAX_PARTED_BYTES`](crate::MAX_PARTED_BYTES): [`ContentPartKept`](crate::ContentPartKept), where the put
    /// stands, taken or not. A part at `offset` equal to what the canvas holds of the content, `received`, is added to
    /// it; any other is not taken, and the answer says where to go on, so that a client that lost an answer, or a
    /// second one that puts the same content, carries on from there, and every order in which parts so sent arrive
    /// writes the same file. Once `received` is `size`, the whole is in the store, checked against `hash`, and an item
    /// names it by that hash as one a `content_put` kept. A content the store holds already answers so at once. It
    /// needs no session.
    ContentPart {
        /// The whole content's hash, which the client computes from its file before it sends a byte.
        hash: ContentHash,
        /// The whole content's length in bytes, 1 to [`MAX_PARTED_BYTES`](crate::MAX_PARTED_BYTES).
        size: u64,
        /// Where in the content the part goes: the bytes before it the canvas holds already.
        offset: u64,
        /// The part's bytes, 1 to [`MAX_CONTENT_BYTES`](crate::MAX_CONTENT_BYTES), which end at most at `size`.
        bytes: Bytes,
    },
    /// Which of `hashes` the canvas's store lacks: [`ContentLacking`](crate::ContentLacking). A copy the disk spoiled
    /// counts as lacking, so that a client sends it again, which mends it. It needs no session.
    ContentHas {
        /// The hashes to look for.
        hashes: Vec<ContentHash>,
    },
    /// Since 0.1.0 (canvas #81): a content of the canvas's store read back, or one part of a long one:
    /// [`ContentRead`](crate::ContentRead). What the person handed over, which a `handed` event names by its hash, is
    /// read so, and so is any other content of the store, which is the canvas's and not a session's. The answer holds
    /// at most [`MAX_CONTENT_BYTES`](crate::MAX_CONTENT_BYTES) of it from `offset` on, and says the whole's `size`:
    /// a client asks on from where the bytes it has end, and checks the whole against `hash` once it has it all, as
    /// the canvas reads a part without reading the rest. It needs no session.
    ContentGet {
        /// The content's hash.
        hash: ContentHash,
        /// Where in the content the answer's bytes start, at most its size; its first byte when not given.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<u64>,
    },
    /// Render a board, or one item of it, off screen to a PNG: [`SnapshotTaken`](crate::SnapshotTaken).
    Snapshot {
        /// The board.
        board: Id,
        /// The one item to render; the whole board when not given.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<Id>,
        /// The picture's size; the canvas's own when not given. With two moments or more, the size of each frame.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<Size>,
        /// Since 0.1.0 (canvas #51): the moments to draw the board at, 1 to [`MAX_MOMENTS`](crate::MAX_MOMENTS),
        /// each its clocks at positions and its state with values in place ([`Moment`](crate::Moment)), without
        /// moving the board the person sees. One gives one picture; two or more one picture of a frame for each, in
        /// their order, left to right in rows, each under a band that names its moment. The board as it stands now
        /// when not given; an empty list is [`Code::BadRequest`].
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::moment::capped"
        )]
        moments: Option<Vec<crate::Moment>>,
        /// Since 0.1.0 (canvas #57): whether to draw the board as the full view draws it. A board whose layout has a
        /// `pages` node that gives the size of its page shows that node alone, its page fitted to the picture,
        /// centred on the full view's letterbox, without the band that asks the person to allow sound; any other
        /// board, and an item with `item`, as without it. False when not given.
        #[serde(default, skip_serializing_if = "is_false")]
        full: bool,
        /// Since 0.1.0 (canvas #82): whether the answer also says in words what the picture shows of each item, its
        /// `items` ([`Looked`](crate::Looked)): where the item is, how much of it is in the picture, what of its
        /// content the item leaves out, and how large an image is drawn. Of one picture: with two moments or more it
        /// is [`Code::BadRequest`]. False when not given.
        #[serde(default, skip_serializing_if = "is_false")]
        look: bool,
    },
    /// The session's events after `since`, waiting up to `wait_secs` for one when there are none:
    /// [`EventPage`](crate::EventPage).
    Events {
        /// The last event already seen, as the previous page's `next` gave it; 0 for all. A `since` past the
        /// newest event, which a client can hold only when the canvas's log was cleared, reads as 0, so that no
        /// event is missed.
        #[serde(default)]
        since: u64,
        /// How long to wait for an event when there is none, in seconds, up to [`MAX_WAIT_SECS`], as which the canvas
        /// takes a longer wait; 0 answers at once. The session's first event answers a call that waits, and one that
        /// sees none is answered at the end of its wait with the page it would have had at once.
        #[serde(default)]
        wait_secs: u32,
        /// Whether to read the page without giving its events to the agent (canvas #46): they stay unread, so that a
        /// client that reads past events it does not hand on, such as `canvas say --wait` looking for the person's
        /// reply, tells the person nothing false. A peek still counts for listening while it waits, and its answer
        /// as a look. False when not given. Since 0.1.0.
        #[serde(default, skip_serializing_if = "is_false")]
        peek: bool,
        /// The newest event the page may hold: the page ends with the event numbered `until`, or before it. A call
        /// that waits, and whose `until` is the log's newest event or older, waits for nothing and is answered at
        /// once. No end when not given. Since 0.1.0.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until: Option<u64>,
    },
    /// Follow the session's events as they come, on a connection that stays open: the first line back is the answer,
    /// [`Watching`](crate::Watching), and after it the canvas sends one line per event, each the
    /// [`Event`](crate::Event) as an `events` page holds it: first the events after `since` that the log still keeps,
    /// oldest first, then each new event of the session, in the frame it happens. A watch sees only its own session's
    /// events. It ends when the canvas ends, with no line more; when its reader falls more than
    /// [`MAX_WATCH_QUEUE`](crate::MAX_WATCH_QUEUE) events behind, with a last line that fails with
    /// [`Code::FellBehind`]; or when its caller closes its sending side of the connection, with a last line that fails
    /// with [`Code::BadRequest`]. At most [`MAX_WATCHES`](crate::MAX_WATCHES) are open at once, and one more is
    /// refused with [`Code::TooLarge`]. A watch whose reader has gone is dropped.
    Watch {
        /// The last event already seen; 0 for all the log keeps. A `since` past the newest event reads as 0, as for
        /// `events`.
        #[serde(default)]
        since: u64,
    },
    /// Write a note on a board, as the session's agent: [`NoteAdded`](crate::NoteAdded), with the note's number
    /// ([`Note`](crate::Note)). The note is kept beside the board, makes no revision and no event, and marks the
    /// board's tab, as `board_show` does, without bringing it to the front. The canvas checks in this order: the
    /// note's own shape ([`check_note`](crate::check_note)): a blank text is [`Code::BadContent`], one past
    /// [`MAX_NOTE_BYTES`](crate::MAX_NOTE_BYTES) [`Code::TooLarge`], and a `point` or an `at` without an `item`, a
    /// `node` without an `at`, a `point` with an `at`, or a `to` with a place of its own, [`Code::BadRequest`]; then
    /// the board, [`Code::NoSuchBoard`]; then what the note names: a `to` that names no note of the board is
    /// [`Code::NoSuchNote`], an `item` the board does not have [`Code::NoSuchItem`], a `point` on an item that is no
    /// image, or past its pixels, an `at` on an item that is no scene, and a `node` the scene does not have,
    /// [`Code::BadContent`]; last, a board that holds [`MAX_NOTES`](crate::MAX_NOTES) notes is [`Code::TooLarge`].
    NoteAdd {
        /// The board.
        board: Id,
        /// What the note says: from 1 to [`MAX_NOTE_BYTES`](crate::MAX_NOTE_BYTES) bytes, not blank.
        text: String,
        /// The item it is on; on the board when not given.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<Id>,
        /// With `item`, an image: the pixel it is at, `[x, y]` in the stored image's own pixels from its top left, as
        /// a `send` event's `point` gives one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        point: Option<[u32; 2]>,
        /// Since 0.1.0 (canvas #23): with `item`, a scene, the point it is at, `[x, y, z]`, in the space of `node`, its
        /// `move`, `turn` and `scale` undone, as a `send` event's `at` gives one, or without `node` in the scene's own
        /// space, in metres, as a `send` event's `point` gives one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<[f64; 3]>,
        /// Since 0.1.0 (canvas #23): with `at`, the node of the scene whose space `at` is in, by its id, as a `send`
        /// event's `node` names it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<Id>,
        /// The note it answers, by its number, whose place it takes: it gives none of its own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<u64>,
    },
    /// Every note of a board, oldest first, the person's and the agents': [`NoteList`](crate::NoteList).
    NoteList {
        /// The board.
        board: Id,
    },
    /// Remove one of the agents' notes from a board: [`NoteRemoved`](crate::NoteRemoved). A note of the person's, or
    /// of the stand-in in the person's place, is refused with [`Code::BadRequest`], as the person's words are theirs
    /// and only the person removes them, in the window. Removing a note that is not there is no failure. A note
    /// removed makes no event, and its number is not given again.
    NoteRemove {
        /// The board.
        board: Id,
        /// The note's number.
        note: u64,
    },
    /// Add a line of the agent's to a feed of a board (canvas #45): [`Said`](crate::Said), with the entry's number and
    /// where the session's log of events stood as the entry was made, its `since`. The entry is kept beside the board,
    /// by the feed's id, makes no revision and no event, and marks the board's tab, as an agent's note does, without
    /// bringing it to the front. The canvas checks in this order: the spans
    /// ([`check_say`](crate::check_say)), none [`Code::BadContent`], past
    /// [`MAX_SAY_SPANS`](crate::MAX_SAY_SPANS) or [`MAX_SAY_BYTES`](crate::MAX_SAY_BYTES) [`Code::TooLarge`], a
    /// blank line, a `link` or a span a styled text refuses [`Code::BadContent`] at its place; then the board,
    /// [`Code::NoSuchBoard`]; then the item, [`Code::NoSuchItem`], and an item that is no feed, [`Code::BadRequest`].
    /// A feed that holds [`MAX_FEED_ENTRIES`](crate::MAX_FEED_ENTRIES) lets its oldest entry go, and a board whose
    /// entries pass [`MAX_FEEDS_BYTES`](crate::MAX_FEEDS_BYTES) its oldest, whichever feed holds them.
    Say {
        /// The board.
        board: Id,
        /// The feed, an item of the board of the kind `feed`.
        item: Id,
        /// The line's words, as a styled text's spans without `link`: 1 to [`MAX_SAY_SPANS`](crate::MAX_SAY_SPANS),
        /// at most [`MAX_SAY_BYTES`](crate::MAX_SAY_BYTES) of words together.
        spans: Vec<crate::Span>,
    },
    /// Since 0.1.0 (canvas #79): say that the session's agent is at work, in a few words and for how long it expects
    /// to be, or take that back: [`WorkingSet`](crate::WorkingSet), the line as it stands then. The line under the
    /// title of each of the session's boards says so, after what the canvas says of the session itself, until the
    /// session's next change, a `working` call that replaces it or takes it back, or twice `secs` have passed since
    /// the call. It is the agent's own line: it makes no event and no revision, marks no tab, and is kept in memory
    /// only. The canvas checks the words and the time ([`check_working`]) before it changes anything.
    Working {
        /// What the agent works on: 1 to [`MAX_WORKING_BYTES`] bytes on one line, not blank. Left out, the session's
        /// line is taken back.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        words: Option<String>,
        /// How long the agent expects to work, in seconds: 1 to [`MAX_WORKING_SECS`]; [`DEFAULT_WORKING_SECS`] when
        /// left out. Only with `words`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secs: Option<u32>,
    },
    /// Input in the person's place, for tests: the board's values after it, as
    /// [`StateRead`](crate::StateRead) gives them. Only a canvas started for tests (with `CANVAS_HEADLESS` set) takes
    /// it, and a canvas with a window refuses it with [`Code::BadRequest`], as the person's input is the person's.
    /// The canvas draws the board's page off screen, as large as `size`, and feeds it each step in turn as the
    /// person's pointer and keyboard would reach it; what the controls change goes to the board's values as the
    /// person's changes go. A step that does not read, aims at an item the board lacks, or clicks or drags an item
    /// that is no control, is refused before any step runs. The page keeps what has the keyboard focus from one call
    /// to the next, so text typed in one call goes into the field clicked in the call before, and how far each
    /// scrolling region is scrolled.
    StandIn {
        /// The board.
        board: Id,
        /// The steps, in order: up to [`Step::MOST_IN_A_CALL`].
        input: Vec<Step>,
        /// The size of the page the steps meet; 1280x800 when not given.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<Size>,
    },
}

impl Request {
    /// Every request's name, as `command` carries it, in the order of the protocol page. A canvas may answer fewer:
    /// `describe` lists the ones it does.
    pub const COMMANDS: &[&str] = &[
        "status",
        "stop",
        "describe",
        "board_new",
        "board_apply",
        "board_patch",
        "board_list",
        "board_get",
        "board_remove",
        "board_show",
        "item_put",
        "item_remove",
        "layout_set",
        "state_get",
        "state_set",
        "clock",
        "content_put",
        "content_part",
        "content_has",
        "content_get",
        "snapshot",
        "events",
        "watch",
        "note_add",
        "note_list",
        "note_remove",
        "say",
        "working",
        "stand_in",
    ];

    /// The request's name, as `command` carries it.
    pub fn command(&self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Stop => "stop",
            Self::Describe => "describe",
            Self::BoardNew { .. } => "board_new",
            Self::BoardApply { .. } => "board_apply",
            Self::BoardPatch { .. } => "board_patch",
            Self::BoardList { .. } => "board_list",
            Self::BoardGet { .. } => "board_get",
            Self::BoardRemove { .. } => "board_remove",
            Self::BoardShow { .. } => "board_show",
            Self::ItemPut { .. } => "item_put",
            Self::ItemRemove { .. } => "item_remove",
            Self::LayoutSet { .. } => "layout_set",
            Self::StateGet { .. } => "state_get",
            Self::StateSet { .. } => "state_set",
            Self::Clock { .. } => "clock",
            Self::ContentPut { .. } => "content_put",
            Self::ContentPart { .. } => "content_part",
            Self::ContentHas { .. } => "content_has",
            Self::ContentGet { .. } => "content_get",
            Self::Snapshot { .. } => "snapshot",
            Self::Events { .. } => "events",
            Self::Watch { .. } => "watch",
            Self::NoteAdd { .. } => "note_add",
            Self::NoteList { .. } => "note_list",
            Self::NoteRemove { .. } => "note_remove",
            Self::Say { .. } => "say",
            Self::Working { .. } => "working",
            Self::StandIn { .. } => "stand_in",
        }
    }

    /// Whether the request needs a session: all but `status`, `stop`, `describe`, `board_list` with `all`,
    /// `content_put`, `content_part`, `content_has` and `content_get`.
    pub fn needs_session(&self) -> bool {
        !matches!(
            self,
            Self::Status
                | Self::Stop
                | Self::Describe
                | Self::BoardList { all: true, .. }
                | Self::ContentPut { .. }
                | Self::ContentPart { .. }
                | Self::ContentHas { .. }
                | Self::ContentGet { .. }
        )
    }

    /// Whether the request carries content or long values, and so is read with the cap of [`MAX_LINE_BYTES`] rather
    /// than [`MAX_SMALL_LINE_BYTES`], on a path of its own: `item_put`, `content_put`, `content_part`, `board_apply`,
    /// `board_patch` and `state_set`, whose values may hold texts of up to
    /// [`MAX_STATE_TEXT_BYTES`](crate::MAX_STATE_TEXT_BYTES) each.
    pub fn carries_content(command: &str) -> bool {
        matches!(
            command,
            "item_put"
                | "content_put"
                | "content_part"
                | "board_apply"
                | "board_patch"
                | "state_set"
        )
    }

    /// The longest the canvas takes to answer the request: [`MAX_ANSWER_SECS`], after the wait that an `events`
    /// request asks for, up to [`MAX_WAIT_SECS`]. Past it the canvas answers with [`Code::Internal`] that it did not.
    pub fn answer_within(&self) -> Duration {
        let wait = match self {
            Self::Events { wait_secs, .. } => (*wait_secs).min(MAX_WAIT_SECS),
            _ => 0,
        };
        Duration::from_secs(u64::from(MAX_ANSWER_SECS) + u64::from(wait))
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// A snapshot's size in pixels; written `1280x800` on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Size {
    /// The width.
    pub width: u32,
    /// The height.
    pub height: u32,
}

impl Size {
    /// The least a side may be, in pixels.
    pub const MIN: u32 = 16;
    /// The most a side may be, in pixels. A snapshot's PNG travels in its answer, so one whose file would still
    /// pass [`MAX_CONTENT_BYTES`](crate::MAX_CONTENT_BYTES) is refused with [`Code::TooLarge`].
    pub const MAX: u32 = 4096;

    /// Whether both sides lie within [`Size::MIN`] and [`Size::MAX`].
    pub fn check(&self) -> Result<(), Failure> {
        let range = Self::MIN..=Self::MAX;
        if range.contains(&self.width) && range.contains(&self.height) {
            return Ok(());
        }
        Err(Failure::new(
            Code::BadContent,
            format!("a snapshot of {self} is out of range"),
            format!("give each side {} to {} pixels", Self::MIN, Self::MAX),
        ))
    }
}

impl fmt::Display for Size {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}x{}", self.width, self.height)
    }
}

impl FromStr for Size {
    type Err = Failure;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        // Digits only: a `u32` would also read from `+800`.
        let read = |side: &str| {
            if side.bytes().all(|byte| byte.is_ascii_digit()) {
                side.parse::<u32>().ok()
            } else {
                None
            }
        };
        match text.split_once('x') {
            Some((width, height)) => match (read(width), read(height)) {
                (Some(width), Some(height)) => Ok(Self { width, height }),
                _ => Err(bad_size(text)),
            },
            None => Err(bad_size(text)),
        }
    }
}

/// The words of a `board_list`'s `search` (canvas #34), each lowercased, in order, each once: those its whitespace
/// parts. None, for a search that is blank, which every board matches. One past [`MAX_SEARCH_BYTES`] bytes is
/// refused with [`Code::TooLarge`].
///
/// [`MAX_SEARCH_BYTES`]: crate::MAX_SEARCH_BYTES
pub fn search_words(search: &str) -> Result<Vec<String>, Failure> {
    if search.len() > crate::MAX_SEARCH_BYTES {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "a search of {} bytes is past the {} a board list takes",
                search.len(),
                crate::MAX_SEARCH_BYTES
            ),
            "search for fewer words: a board must hold each of them",
        ));
    }
    let mut words: Vec<String> = Vec::new();
    for word in search.split_whitespace().map(str::to_lowercase) {
        if !words.contains(&word) {
            words.push(word);
        }
    }
    Ok(words)
}

/// Checks what a `working` call carries (canvas #79), for the canvas and the command line alike, and answers how
/// long the agent expects to work, in seconds, or none for a call that takes the session's line back, which carries
/// no `words`. The words are a few, read at a glance on the line under a board's title: past [`MAX_WORKING_BYTES`]
/// bytes they are refused with [`Code::TooLarge`], and blank, or with a line end or another control character, with
/// [`Code::BadContent`]. Then the time: `secs` of 0 or past [`MAX_WORKING_SECS`] is [`Code::BadContent`], and none is
/// [`DEFAULT_WORKING_SECS`]. A call with `secs` and no words is [`Code::BadRequest`], as there is no work whose time
/// it could be.
pub fn check_working(words: Option<&str>, secs: Option<u32>) -> Result<Option<u32>, Failure> {
    let Some(words) = words else {
        return match secs {
            None => Ok(None),
            Some(_) => Err(Failure::new(
                Code::BadRequest,
                "a `working` call gives `secs` and no `words`: there is no work whose time it could be",
                "give `words`, what the agent works on, or leave `secs` out to take the session's line back",
            )),
        };
    };
    if words.len() > MAX_WORKING_BYTES {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "the words of a `working` line hold {} bytes, past the cap of {MAX_WORKING_BYTES}",
                words.len()
            ),
            "say what the work is in a few words, read at a glance: a longer text goes on a board",
        ));
    }
    if words.trim().is_empty() {
        return Err(Failure::new(
            Code::BadContent,
            "a `working` line carries no words: they are blank",
            "say what the agent works on, or leave `words` out to take the session's line back",
        ));
    }
    if words.chars().any(char::is_control) {
        return Err(Failure::new(
            Code::BadContent,
            "the words of a `working` line hold a line end or another control character",
            "write the words on one line",
        ));
    }
    match secs {
        None => Ok(Some(DEFAULT_WORKING_SECS)),
        Some(secs) if (1..=MAX_WORKING_SECS).contains(&secs) => Ok(Some(secs)),
        Some(secs) => Err(Failure::new(
            Code::BadContent,
            format!("a `working` line that expects {secs} seconds of work is out of range"),
            format!(
                "give `secs` 1 to {MAX_WORKING_SECS}; an agent that works for longer says so again"
            ),
        )),
    }
}

fn bad_size(text: &str) -> Failure {
    Failure::new(
        Code::BadArguments,
        format!("`{text}` is not a size"),
        "write a size as WIDTHxHEIGHT in pixels, such as 1280x800",
    )
}

/// Reads one call line as the canvas reads it: the version and the command first, then the rest.
///
/// - `status` and `stop` are read from the version and the command alone, in every version, and whatever else the
///   line holds is passed over: so a client of any build can see the canvas and stop it.
/// - Any other call in another protocol version is refused with [`Code::ProtocolMismatch`] before the rest of it is
///   read, since its shape may be one this build does not know.
/// - A line past [`MAX_LINE_BYTES`] is refused with [`Code::TooLarge`], and so is one past
///   [`MAX_SMALL_LINE_BYTES`] unless it is an `item_put`, a `content_put`, a `content_part`, a `board_apply`, a
///   `board_patch` or a `state_set`, the calls that carry content or long values ([`Request::carries_content`]). Each of those is read
///   straight into place, without the intermediate copy of the whole line that reading a [`Request`] makes, and a
///   table in an item past its caps, a patch past [`MAX_PATCH_CHANGES`], or a state past
///   [`MAX_STATE_NAMES`](crate::MAX_STATE_NAMES), is refused with [`Code::TooLarge`] where reading passes them; so
///   is a `state_get` that asks for more names than that.
/// - A line that does not read is refused with [`Code::BadRequest`].
pub fn read_call(line: &str) -> Result<Call, Failure> {
    if line.len() > MAX_LINE_BYTES {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "the request holds {} bytes, past the cap of {MAX_LINE_BYTES}",
                line.len()
            ),
            "send less at once: a `content_put` or a part of a `content_part` carries at most 16 MiB",
        ));
    }
    // An array would read as the fields in order, which no client means.
    if !line.trim_start().starts_with('{') {
        return Err(bad_request("the request is not a JSON object".into()));
    }
    let probe: Probe =
        serde_json::from_str(line).map_err(|error| bad_request(error.to_string()))?;
    let protocol = match probe.protocol {
        Probed::Absent => return Err(bad_request("the request has no `protocol`".into())),
        Probed::Number(number) => u32::try_from(number).ok(),
        _ => None,
    }
    .ok_or_else(|| {
        bad_request(format!(
            "`protocol` is a version number such as {PROTOCOL_VERSION}, not {}",
            probe.protocol.describe()
        ))
    })?;
    let command = match probe.request {
        Probed::Object(command) => command,
        _ => None,
    };
    match command.as_deref() {
        Some("status") => return Ok(Call::new_in(protocol, Request::Status)),
        Some("stop") => return Ok(Call::new_in(protocol, Request::Stop)),
        _ => {}
    }
    if protocol != PROTOCOL_VERSION {
        return Err(Failure::protocol_mismatch(PROTOCOL_VERSION, protocol));
    }
    match command.as_deref() {
        Some("item_put") => {
            let call: ItemPutCall = serde_json::from_str(line).map_err(|error| {
                crate::item::content_cap_failure(&error)
                    .unwrap_or_else(|| bad_request(error.to_string()))
            })?;
            return Ok(Call {
                protocol,
                session: call.session,
                request: Request::ItemPut {
                    board: call.request.board,
                    item: call.request.item,
                    transient: call.request.transient,
                },
            });
        }
        Some("content_put") => {
            let call: ContentPutCall =
                serde_json::from_str(line).map_err(|error| bad_request(error.to_string()))?;
            return Ok(Call {
                protocol,
                session: call.session,
                request: Request::ContentPut {
                    bytes: call.request.bytes,
                },
            });
        }
        Some("content_part") => {
            let call: ContentPartCall =
                serde_json::from_str(line).map_err(|error| bad_request(error.to_string()))?;
            let ContentPartRequest {
                hash,
                size,
                offset,
                bytes,
                ..
            } = call.request;
            return Ok(Call {
                protocol,
                session: call.session,
                request: Request::ContentPart {
                    hash,
                    size,
                    offset,
                    bytes,
                },
            });
        }
        Some("board_apply") => {
            // Its tables share one budget, so that many hold no more than one may, and so do its styled texts and code
            // views, and its drawings.
            let tables = crate::SharedCells::begin();
            let call: BoardApplyCall<'_> = serde_json::from_str(line).map_err(|error| {
                crate::item::content_cap_failure(&error)
                    .or_else(|| crate::state::names_cap_failure(&error))
                    .unwrap_or_else(|| bad_request(error.to_string()))
            })?;
            drop(tables);
            let BoardApplyRequest {
                board,
                title,
                items,
                layout,
                state,
                keys,
                when,
                clocks,
                tracks,
                transitions,
                show,
                reset_state,
                transient,
                ..
            } = call.request;
            // The layout is read from its text once that is known to be no longer than a layout may be.
            let layout = match layout {
                None => None,
                Some(text) => {
                    Node::check_text_len(text.get().len())?;
                    serde_json::from_str(text.get()).map_err(|error| {
                        bad_request(format!("the layout does not read: {error}"))
                    })?
                }
            };
            return Ok(Call {
                protocol,
                session: call.session,
                request: Request::BoardApply {
                    board,
                    title,
                    items,
                    layout,
                    state,
                    keys,
                    when,
                    clocks,
                    tracks,
                    transitions,
                    show,
                    reset_state,
                    transient,
                },
            });
        }
        Some("board_patch") => {
            // Its tables share one budget, as a `board_apply`'s do, and so do its spans and its drawings.
            let tables = crate::SharedCells::begin();
            let call: BoardPatchCall<'_> = serde_json::from_str(line).map_err(|error| {
                crate::item::content_cap_failure(&error)
                    .or_else(|| crate::patch::changes_cap_failure(&error))
                    .or_else(|| crate::state::names_cap_failure(&error))
                    .unwrap_or_else(|| bad_request(error.to_string()))
            })?;
            drop(tables);
            let BoardPatchRequest {
                board,
                changes,
                show,
                transient,
                ..
            } = call.request;
            return Ok(Call {
                protocol,
                session: call.session,
                request: Request::BoardPatch {
                    board,
                    changes: read_changes(changes)?,
                    show,
                    transient,
                },
            });
        }
        Some("state_set") => {
            let call: StateSetCall = serde_json::from_str(line).map_err(|error| {
                crate::state::names_cap_failure(&error)
                    .unwrap_or_else(|| bad_request(error.to_string()))
            })?;
            return Ok(Call {
                protocol,
                session: call.session,
                request: Request::StateSet {
                    board: call.request.board,
                    values: call.request.values,
                },
            });
        }
        _ => {}
    }
    if line.len() > MAX_SMALL_LINE_BYTES {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "the request holds {} bytes, past the cap of {MAX_SMALL_LINE_BYTES} for a request that carries no \
                 content",
                line.len()
            ),
            "send less at once: only item_put, content_put, content_part, board_apply, board_patch and state_set \
             carry content or long values, and any other request is short",
        ));
    }
    serde_json::from_str(line).map_err(|error| {
        crate::state::names_cap_failure(&error)
            .or_else(|| crate::moment::moments_cap_failure(&error))
            .unwrap_or_else(|| bad_request(error.to_string()))
    })
}

impl Call {
    /// A `status` or `stop` call as [`read_call`] reads it: the version and the request, no session.
    fn new_in(protocol: u32, request: Request) -> Self {
        Self {
            protocol,
            session: None,
            request,
        }
    }
}

fn bad_request(message: String) -> Failure {
    Failure::new(
        Code::BadRequest,
        format!("the canvas could not read the request: {message}"),
        "write requests as docs/protocol.md shows them, or use the canvas command, which writes them for you; \
         `canvas kinds` lists the fields of each kind of item",
    )
}

/// What [`read_call`] reads first: the version and the command's name. Everything else is passed over unread,
/// whatever its shape, as a line of another version may hold shapes this build does not know.
#[derive(Deserialize)]
struct Probe {
    #[serde(default)]
    protocol: Probed,
    #[serde(default)]
    request: Probed,
}

/// One value as the probe reads it. A whole number and a string are kept, and so is an object's `command` when it
/// is a string; anything else is passed over and only named, so that reading a shape this build does not know
/// holds nothing in memory.
#[derive(Debug, Default, PartialEq)]
enum Probed {
    /// Not there.
    #[default]
    Absent,
    /// A whole number, at least 0.
    Number(u64),
    /// A string.
    Text(String),
    /// An object, with its `command` when that is a string.
    Object(Option<String>),
    /// Anything else, named for a message: `-1`, `1.5`, `true`, `null`, `an array`.
    Other(String),
}

impl Probed {
    /// The value named for a message, without repeating a string or an object, which may be long.
    fn describe(&self) -> String {
        match self {
            Self::Absent => "nothing".into(),
            Self::Number(number) => number.to_string(),
            Self::Text(_) => "a string".into(),
            Self::Object(_) => "an object".into(),
            Self::Other(what) => what.clone(),
        }
    }
}

impl<'de> Deserialize<'de> for Probed {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(ProbedVisitor)
    }
}

struct ProbedVisitor;

impl<'de> Visitor<'de> for ProbedVisitor {
    type Value = Probed;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any JSON value")
    }

    fn visit_u64<E: de::Error>(self, number: u64) -> Result<Probed, E> {
        Ok(Probed::Number(number))
    }

    fn visit_i64<E: de::Error>(self, number: i64) -> Result<Probed, E> {
        Ok(
            u64::try_from(number)
                .map_or_else(|_| Probed::Other(number.to_string()), Probed::Number),
        )
    }

    fn visit_f64<E: de::Error>(self, number: f64) -> Result<Probed, E> {
        // Debug keeps the point, so that 1.0 is not named 1.
        Ok(Probed::Other(format!("{number:?}")))
    }

    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Probed, E> {
        Ok(Probed::Other(value.to_string()))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Probed, E> {
        Ok(Probed::Other("null".into()))
    }

    fn visit_str<E: de::Error>(self, text: &str) -> Result<Probed, E> {
        Ok(Probed::Text(text.to_owned()))
    }

    fn visit_string<E: de::Error>(self, text: String) -> Result<Probed, E> {
        Ok(Probed::Text(text))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Probed, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Probed::Other("an array".into()))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Probed, A::Error> {
        let mut command = None;
        while let Some(key) = map.next_key::<String>()? {
            if key != "command" {
                map.next_value::<IgnoredAny>()?;
            } else if command.is_some() {
                return Err(de::Error::duplicate_field("command"));
            } else {
                command = Some(map.next_value::<Probed>()?);
            }
        }
        Ok(Probed::Object(match command {
            Some(Probed::Text(command)) => Some(command),
            _ => None,
        }))
    }
}

/// An `item_put` call, read on a path of its own. Read as a [`Request`], whose `command` may come after the
/// fields, the whole line would first be copied into an intermediate tree; this plain shape reads the content
/// straight into place. The probe has read `protocol` and `command` already.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ItemPutCall {
    #[serde(rename = "protocol")]
    _protocol: IgnoredAny,
    #[serde(default)]
    session: Option<Id>,
    request: ItemPutRequest,
}

/// The request of an [`ItemPutCall`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ItemPutRequest {
    #[serde(rename = "command")]
    _command: IgnoredAny,
    board: Id,
    item: Item,
    #[serde(default)]
    transient: bool,
}

/// A `content_put` call, read on a path of its own for the same reason as an [`ItemPutCall`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContentPutCall {
    #[serde(rename = "protocol")]
    _protocol: IgnoredAny,
    #[serde(default)]
    session: Option<Id>,
    request: ContentPutRequest,
}

/// The request of a [`ContentPutCall`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContentPutRequest {
    #[serde(rename = "command")]
    _command: IgnoredAny,
    bytes: Bytes,
}

/// A `content_part` call, read on a path of its own for the same reason as an [`ItemPutCall`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContentPartCall {
    #[serde(rename = "protocol")]
    _protocol: IgnoredAny,
    #[serde(default)]
    session: Option<Id>,
    request: ContentPartRequest,
}

/// The request of a [`ContentPartCall`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContentPartRequest {
    #[serde(rename = "command")]
    _command: IgnoredAny,
    hash: ContentHash,
    size: u64,
    offset: u64,
    bytes: Bytes,
}

/// A `board_apply` call, read on a path of its own for the same reason as an [`ItemPutCall`]: its items may carry
/// their contents.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BoardApplyCall<'a> {
    #[serde(rename = "protocol")]
    _protocol: IgnoredAny,
    #[serde(default)]
    session: Option<Id>,
    #[serde(borrow)]
    request: BoardApplyRequest<'a>,
}

/// The request of a [`BoardApplyCall`], with the defaults of [`Request::BoardApply`]. Its layout is kept as its
/// text, which is read once its length is known to be one a layout may have: the line is far longer than a layout
/// may be, and a layout's nodes cost more than its text.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BoardApplyRequest<'a> {
    #[serde(rename = "command")]
    _command: IgnoredAny,
    board: Id,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    items: Vec<Item>,
    #[serde(default, borrow)]
    layout: Option<&'a RawValue>,
    #[serde(default, deserialize_with = "crate::state::names_or_none")]
    state: State,
    #[serde(default)]
    keys: Keys,
    #[serde(default)]
    when: Vec<When>,
    #[serde(default)]
    clocks: Clocks,
    #[serde(default)]
    tracks: Vec<Track>,
    #[serde(default)]
    transitions: Vec<Transition>,
    #[serde(default)]
    show: bool,
    #[serde(default)]
    reset_state: bool,
    #[serde(default)]
    transient: bool,
}

/// A `board_patch` call, read on a path of its own for the same reason as an [`ItemPutCall`]: its puts may carry
/// their contents.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BoardPatchCall<'a> {
    #[serde(rename = "protocol")]
    _protocol: IgnoredAny,
    #[serde(default)]
    session: Option<Id>,
    #[serde(borrow)]
    request: BoardPatchRequest<'a>,
}

/// The request of a [`BoardPatchCall`]: its changes, read with their count capped.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BoardPatchRequest<'a> {
    #[serde(rename = "command")]
    _command: IgnoredAny,
    board: Id,
    #[serde(borrow, deserialize_with = "capped_changes")]
    changes: Vec<ChangeWire<'a>>,
    #[serde(default)]
    show: bool,
    #[serde(default)]
    transient: bool,
}

/// A `state_set` call, read on a path of its own for the same reason as an [`ItemPutCall`]: its values may hold long
/// texts.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StateSetCall {
    #[serde(rename = "protocol")]
    _protocol: IgnoredAny,
    #[serde(default)]
    session: Option<Id>,
    request: StateSetRequest,
}

/// The request of a [`StateSetCall`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StateSetRequest {
    #[serde(rename = "command")]
    _command: IgnoredAny,
    board: Id,
    #[serde(deserialize_with = "crate::state::names")]
    values: State,
}

/// A [`Change`] as a call carries it, its layout kept as its text, as a `board_apply`'s is: each is read once the
/// layouts of the call are known to hold together no more than one layout may ([`crate::check_layouts_len`]).
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ChangeWire<'a> {
    /// Boxed, as an item with its live properties is far larger than any other change.
    Put(Box<Item>),
    Remove(Id),
    Set(ItemSet),
    Layout(#[serde(borrow)] &'a RawValue),
    Title(String),
    State(#[serde(deserialize_with = "crate::state::names")] BTreeMap<Id, Option<StateValue>>),
}

/// A patch's changes, read with their count capped at [`MAX_PATCH_CHANGES`]: reading stops at the first past it.
fn capped_changes<'de: 'a, 'a, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<ChangeWire<'a>>, D::Error> {
    struct Changes<'a>(std::marker::PhantomData<ChangeWire<'a>>);

    impl<'de: 'a, 'a> Visitor<'de> for Changes<'a> {
        type Value = Vec<ChangeWire<'a>>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a list of changes")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut changes = Vec::new();
            while let Some(change) = seq.next_element()? {
                if changes.len() == MAX_PATCH_CHANGES {
                    return Err(de::Error::custom(crate::patch::too_many_changes().message));
                }
                changes.push(change);
            }
            Ok(changes)
        }
    }

    deserializer.deserialize_seq(Changes(std::marker::PhantomData))
}

/// A patch's changes as a call carries them, each layout read from its text once their texts together are known to
/// be no longer than a patch's layouts may be.
fn read_changes(changes: Vec<ChangeWire<'_>>) -> Result<Vec<Change>, Failure> {
    let layouts = changes
        .iter()
        .map(|change| match change {
            ChangeWire::Layout(text) => text.get().len(),
            _ => 0,
        })
        .sum();
    crate::check_layouts_len(layouts)?;
    changes
        .into_iter()
        .enumerate()
        .map(|(index, change)| {
            Ok(match change {
                ChangeWire::Put(item) => Change::Put(*item),
                ChangeWire::Remove(id) => Change::Remove(id),
                ChangeWire::Set(set) => Change::Set(set),
                ChangeWire::Layout(text) => {
                    Change::Layout(serde_json::from_str(text.get()).map_err(|error| {
                        bad_request(format!(
                            "the layout of changes[{index}] does not read: {error}"
                        ))
                    })?)
                }
                ChangeWire::Title(title) => Change::Title(title),
                ChangeWire::State(names) => Change::State(names),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Bytes, Content};
    use serde_json::{Value, json};

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    /// `status` and `stop` go without a session here, since the canvas reads them from the version and the command
    /// alone.
    fn round_trip(request: Request, wire: Value) {
        let session = (!matches!(request, Request::Status | Request::Stop)).then(|| id("s1"));
        let call = Call::new(session.clone(), request);
        let mut line = json!({ "protocol": PROTOCOL_VERSION, "request": wire });
        if let Some(session) = session {
            line["session"] = json!(session);
        }
        assert_eq!(serde_json::to_value(&call).unwrap(), line);
        assert_eq!(read_call(&line.to_string()).unwrap(), call);
    }

    #[test]
    fn the_canvas_answers_within_its_limit_after_the_wait_an_events_request_asks_for() {
        let secs = |secs: u32| Duration::from_secs(u64::from(secs));
        let events = |wait_secs| Request::Events {
            since: 0,
            wait_secs,
            peek: false,
            until: None,
        };
        assert_eq!(Request::Status.answer_within(), secs(MAX_ANSWER_SECS));
        assert_eq!(events(0).answer_within(), secs(MAX_ANSWER_SECS));
        assert_eq!(
            events(100).answer_within(),
            secs(MAX_ANSWER_SECS) + secs(100)
        );
        assert_eq!(
            events(u32::MAX).answer_within(),
            secs(MAX_ANSWER_SECS) + secs(MAX_WAIT_SECS)
        );
    }

    #[test]
    fn every_request_is_one_tagged_object_and_reads_back_the_same() {
        round_trip(Request::Status, json!({ "command": "status" }));
        round_trip(Request::Stop, json!({ "command": "stop" }));
        round_trip(Request::Describe, json!({ "command": "describe" }));
        round_trip(
            Request::BoardNew {
                board: id("plan"),
                title: "The plan".into(),
            },
            json!({ "command": "board_new", "board": "plan", "title": "The plan" }),
        );
        round_trip(
            Request::BoardApply {
                keys: Default::default(),
                when: Vec::new(),
                clocks: Default::default(),
                tracks: Vec::new(),
                transitions: Vec::new(),
                board: id("plan"),
                title: None,
                items: vec![],
                layout: None,
                state: State::new(),
                show: false,
                reset_state: false,
                transient: false,
            },
            json!({ "command": "board_apply", "board": "plan" }),
        );
        round_trip(
            Request::BoardApply {
                keys: Default::default(),
                when: Vec::new(),
                clocks: Default::default(),
                tracks: Vec::new(),
                transitions: Vec::new(),
                board: id("plan"),
                title: Some("The plan".into()),
                items: vec![Item {
                    links: Default::default(),
                    mark: false,
                    marks: Vec::new(),
                    actions: Vec::new(),
                    live: Default::default(),
                    id: id("figure"),
                    title: None,
                    caption: Some("0.26.1".into()),
                    content: Content::Stored {
                        kind: crate::Kind::Image,
                        hash: crate::ContentHash::of(b"a figure"),
                        alt: None,
                    },
                }],
                layout: Some(Node::new(crate::Part::Item(id("figure")))),
                state: State::new(),
                show: false,
                reset_state: false,
                transient: false,
            },
            json!({
                "command": "board_apply",
                "board": "plan",
                "title": "The plan",
                "items": [{
                    "id": "figure",
                    "caption": "0.26.1",
                    "content": { "kind": "image", "hash": crate::ContentHash::of(b"a figure") }
                }],
                "layout": { "item": "figure" }
            }),
        );
        round_trip(
            Request::BoardList {
                all: false,
                search: None,
            },
            json!({ "command": "board_list" }),
        );
        round_trip(
            Request::BoardList {
                all: true,
                search: None,
            },
            json!({ "command": "board_list", "all": true }),
        );
        round_trip(
            Request::BoardList {
                all: true,
                search: Some("hair shine".into()),
            },
            json!({ "command": "board_list", "all": true, "search": "hair shine" }),
        );
        round_trip(
            Request::BoardGet {
                board: id("plan"),
                revision: Some(3),
            },
            json!({ "command": "board_get", "board": "plan", "revision": 3 }),
        );
        round_trip(
            Request::BoardRemove { board: id("plan") },
            json!({ "command": "board_remove", "board": "plan" }),
        );
        round_trip(
            Request::BoardShow {
                board: id("plan"),
                full: None,
            },
            json!({ "command": "board_show", "board": "plan" }),
        );
        round_trip(
            Request::BoardShow {
                board: id("plan"),
                full: Some(true),
            },
            json!({ "command": "board_show", "board": "plan", "full": true }),
        );
        round_trip(
            Request::BoardShow {
                board: id("plan"),
                full: Some(false),
            },
            json!({ "command": "board_show", "board": "plan", "full": false }),
        );
        round_trip(
            Request::ItemPut {
                board: id("plan"),
                item: Item {
                    links: Default::default(),
                    mark: false,
                    marks: Vec::new(),
                    actions: Vec::new(),
                    live: Default::default(),
                    id: id("intro"),
                    title: None,
                    caption: None,
                    content: Content::Text {
                        text: "Hello".into(),
                    },
                },
                transient: false,
            },
            json!({
                "command": "item_put",
                "board": "plan",
                "item": { "id": "intro", "content": { "kind": "text", "text": "Hello" } }
            }),
        );
        round_trip(
            Request::ItemRemove {
                board: id("plan"),
                item: id("intro"),
            },
            json!({ "command": "item_remove", "board": "plan", "item": "intro" }),
        );
        round_trip(
            Request::LayoutSet {
                board: id("plan"),
                layout: None,
            },
            json!({ "command": "layout_set", "board": "plan", "layout": null }),
        );
        round_trip(
            Request::ContentPut {
                bytes: Bytes(b"the plan".to_vec()),
            },
            json!({ "command": "content_put", "bytes": "dGhlIHBsYW4=" }),
        );
        round_trip(
            Request::ContentHas {
                hashes: vec![crate::ContentHash::of(b"the plan")],
            },
            json!({ "command": "content_has", "hashes": [crate::ContentHash::of(b"the plan")] }),
        );
        round_trip(
            Request::Snapshot {
                board: id("plan"),
                item: Some(id("intro")),
                size: Some(Size {
                    width: 1280,
                    height: 800,
                }),
                moments: None,
                full: false,
                look: false,
            },
            json!({
                "command": "snapshot",
                "board": "plan",
                "item": "intro",
                "size": { "width": 1280, "height": 800 }
            }),
        );
        round_trip(
            Request::Snapshot {
                board: id("talk"),
                item: None,
                size: None,
                moments: None,
                full: true,
                look: false,
            },
            json!({ "command": "snapshot", "board": "talk", "full": true }),
        );
        round_trip(
            Request::Snapshot {
                board: id("data"),
                item: None,
                size: None,
                moments: None,
                full: false,
                look: true,
            },
            json!({ "command": "snapshot", "board": "data", "look": true }),
        );
        round_trip(
            Request::Snapshot {
                board: id("song"),
                item: None,
                size: None,
                moments: Some(vec![
                    crate::Moment {
                        clocks: [(id("song"), 8.0)].into(),
                        state: [(id("bar"), StateValue::Number(2.0))].into(),
                    },
                    crate::Moment {
                        clocks: [(id("song"), -4.5)].into(),
                        state: State::new(),
                    },
                    crate::Moment::default(),
                ]),
                full: false,
                look: false,
            },
            json!({
                "command": "snapshot",
                "board": "song",
                "moments": [{"clocks": {"song": 8}, "state": {"bar": 2}}, {"clocks": {"song": -4.5}}, {}]
            }),
        );
        round_trip(
            Request::Events {
                since: 41,
                wait_secs: 100,
                peek: false,
                until: None,
            },
            json!({ "command": "events", "since": 41, "wait_secs": 100 }),
        );
        round_trip(
            Request::Events {
                since: 41,
                wait_secs: 0,
                peek: true,
                until: Some(42),
            },
            json!({ "command": "events", "since": 41, "wait_secs": 0, "peek": true, "until": 42 }),
        );
        round_trip(
            Request::Watch { since: 41 },
            json!({ "command": "watch", "since": 41 }),
        );
        let from_the_start = json!({ "protocol": PROTOCOL_VERSION, "session": "s1", "request": { "command": "watch" } });
        assert_eq!(
            read_call(&from_the_start.to_string()).unwrap().request,
            Request::Watch { since: 0 },
            "a watch without `since` follows every event the log keeps"
        );
        round_trip(
            Request::BoardPatch {
                board: id("plan"),
                changes: vec![
                    Change::Remove(id("times")),
                    Change::Set(ItemSet {
                        item: id("after"),
                        title: None,
                        caption: Some(Some("0.26.3".into())),
                        alt: Some(None),
                        mark: None,
                        marks: None,
                    }),
                    Change::Layout(None),
                    Change::Title("The plan".into()),
                ],
                show: false,
                transient: false,
            },
            json!({
                "command": "board_patch",
                "board": "plan",
                "changes": [
                    { "remove": "times" },
                    { "set": { "item": "after", "caption": "0.26.3", "alt": null } },
                    { "layout": null },
                    { "title": "The plan" }
                ]
            }),
        );
        round_trip(
            Request::BoardApply {
                keys: Default::default(),
                when: Vec::new(),
                clocks: Default::default(),
                tracks: Vec::new(),
                transitions: Vec::new(),
                board: id("song"),
                title: None,
                items: vec![],
                layout: None,
                state: State::from([
                    (id("bpm"), StateValue::Number(90.0)),
                    (id("key"), StateValue::Text("Am".into())),
                    (id("playing"), StateValue::Bool(false)),
                ]),
                show: false,
                reset_state: true,
                transient: false,
            },
            json!({
                "command": "board_apply",
                "board": "song",
                "state": { "bpm": 90, "key": "Am", "playing": false },
                "reset_state": true
            }),
        );
        round_trip(
            Request::BoardPatch {
                board: id("song"),
                changes: vec![Change::State(BTreeMap::from([
                    (id("bpm"), Some(StateValue::Number(120.0))),
                    (id("swing"), None),
                ]))],
                show: false,
                transient: false,
            },
            json!({
                "command": "board_patch",
                "board": "song",
                "changes": [{ "state": { "bpm": 120, "swing": null } }]
            }),
        );
        round_trip(
            Request::StateGet {
                board: id("song"),
                names: vec![],
            },
            json!({ "command": "state_get", "board": "song" }),
        );
        round_trip(
            Request::StateGet {
                board: id("song"),
                names: vec![id("bpm"), id("key")],
            },
            json!({ "command": "state_get", "board": "song", "names": ["bpm", "key"] }),
        );
        round_trip(
            Request::StateSet {
                board: id("song"),
                values: State::from([
                    (id("bpm"), StateValue::Number(120.5)),
                    (id("playing"), StateValue::Bool(true)),
                ]),
            },
            json!({ "command": "state_set", "board": "song", "values": { "bpm": 120.5, "playing": true } }),
        );
        round_trip(
            Request::NoteAdd {
                board: id("plan"),
                text: "Less shine here.".into(),
                item: None,
                point: None,
                at: None,
                node: None,
                to: None,
            },
            json!({ "command": "note_add", "board": "plan", "text": "Less shine here." }),
        );
        round_trip(
            Request::NoteAdd {
                board: id("plan"),
                text: "Here.".into(),
                item: Some(id("photo")),
                point: Some([240, 160]),
                at: None,
                node: None,
                to: None,
            },
            json!({
                "command": "note_add", "board": "plan", "text": "Here.", "item": "photo", "point": [240, 160]
            }),
        );
        round_trip(
            Request::NoteAdd {
                board: id("plan"),
                text: "Toned down.".into(),
                item: None,
                point: None,
                at: None,
                node: None,
                to: Some(1),
            },
            json!({ "command": "note_add", "board": "plan", "text": "Toned down.", "to": 1 }),
        );
        round_trip(
            Request::NoteAdd {
                board: id("plan"),
                text: "A tear.".into(),
                item: Some(id("chair")),
                point: None,
                at: Some([0.25, 1.0, -0.5]),
                node: Some(id("seat")),
                to: None,
            },
            json!({
                "command": "note_add", "board": "plan", "text": "A tear.", "item": "chair", "at": [0.25, 1.0, -0.5],
                "node": "seat"
            }),
        );
        round_trip(
            Request::NoteList { board: id("plan") },
            json!({ "command": "note_list", "board": "plan" }),
        );
        round_trip(
            Request::NoteRemove {
                board: id("plan"),
                note: 2,
            },
            json!({ "command": "note_remove", "board": "plan", "note": 2 }),
        );
        round_trip(
            Request::Say {
                board: id("talk"),
                item: id("chat"),
                spans: vec![
                    crate::Span::plain("Done: "),
                    crate::Span {
                        strong: true,
                        color: Some("green".into()),
                        ..crate::Span::plain("3 files")
                    },
                ],
            },
            json!({
                "command": "say", "board": "talk", "item": "chat",
                "spans": [{"text": "Done: "}, {"text": "3 files", "color": "green", "strong": true}]
            }),
        );
        round_trip(
            Request::Working {
                words: Some("running the gate".into()),
                secs: Some(300),
            },
            json!({ "command": "working", "words": "running the gate", "secs": 300 }),
        );
        round_trip(
            Request::Working {
                words: Some("reading the plan".into()),
                secs: None,
            },
            json!({ "command": "working", "words": "reading the plan" }),
        );
        round_trip(
            Request::Working {
                words: None,
                secs: None,
            },
            json!({ "command": "working" }),
        );
        round_trip(
            Request::StandIn {
                board: id("song"),
                input: vec![],
                size: None,
            },
            json!({ "command": "stand_in", "board": "song", "input": [] }),
        );
        round_trip(
            Request::StandIn {
                board: id("song"),
                input: vec![
                    Step::Click {
                        item: id("tempo"),
                        at: Some([0.75, 0.5]),
                    },
                    Step::Drag {
                        item: id("bars"),
                        from: [0.5, 0.5],
                        to: [0.9, 0.5],
                        shift: false,
                    },
                    Step::Type {
                        text: "a note".into(),
                    },
                    Step::Key {
                        key: "Enter".into(),
                        ctrl: false,
                        shift: true,
                        hold: None,
                    },
                    Step::Note {
                        text: "Less shine here.".into(),
                        on: Some(id("photo")),
                        at: Some([0.25, 0.75]),
                    },
                ],
                size: Some(Size {
                    width: 640,
                    height: 480,
                }),
            },
            json!({
                "command": "stand_in",
                "board": "song",
                "input": [
                    { "click": "tempo", "at": [0.75, 0.5] },
                    { "drag": "bars", "from": [0.5, 0.5], "to": [0.9, 0.5] },
                    { "type": "a note" },
                    { "key": "Enter", "shift": true },
                    { "note": "Less shine here.", "on": "photo", "at": [0.25, 0.75] }
                ],
                "size": { "width": 640, "height": 480 }
            }),
        );
    }

    #[test]
    fn a_state_set_carries_long_values_past_the_small_cap_and_is_read_on_its_own_path() {
        // As much text as a board's state holds together, which JSON writes in a line past the small cap.
        let text = "x".repeat(crate::MAX_STATE_TEXT_BYTES);
        let values: State = (0..crate::MAX_STATE_BYTES / crate::MAX_STATE_TEXT_BYTES)
            .map(|n| (id(&format!("t{n}")), StateValue::Text(text.clone())))
            .collect();
        let call = Call::new(
            Some(id("s1")),
            Request::StateSet {
                board: id("song"),
                values,
            },
        );
        let line = serde_json::to_string(&call).unwrap();
        assert!(line.len() > MAX_SMALL_LINE_BYTES);
        assert!(Request::carries_content("state_set"));
        assert!(!Request::carries_content("state_get"));
        assert_eq!(read_call(&line).unwrap(), call);
        // The command may come last.
        let last = r#"{"request": {"values": {"bpm": 90}, "board": "song", "command": "state_set"}, "session": "s1", "protocol": 1}"#;
        assert_eq!(
            read_call(last).unwrap().request,
            Request::StateSet {
                board: id("song"),
                values: State::from([(id("bpm"), StateValue::Number(90.0))]),
            }
        );
        let set = |values: &str| {
            format!(
                r#"{{"protocol": 1, "session": "s1", "request": {{"command": "state_set", "board": "song", "values": {values}}}}}"#
            )
        };
        for (values, reason) in [
            (r#"{"bpm": null}"#, "a number, true or false, or a string"),
            (r#"{"bpm": [90]}"#, "a number, true or false, or a string"),
            (r#"{"a b": 90}"#, "an id"),
            (
                r#"{"bpm": 90, "bpm": 120}"#,
                "the name `bpm` is given twice",
            ),
            ("[]", "an object of names"),
        ] {
            let failure = read_call(&set(values)).unwrap_err();
            assert_eq!(failure.code, Code::BadRequest, "{values}");
            assert!(
                failure.message.contains(reason),
                "{values}: {}",
                failure.message
            );
        }
        let without = r#"{"protocol": 1, "session": "s1", "request": {"command": "state_set", "board": "song"}}"#;
        assert!(read_call(without).unwrap_err().message.contains("values"));
        let extra = r#"{"protocol": 1, "session": "s1", "request": {"command": "state_set", "board": "song", "values": {}, "colour": 1}}"#;
        assert!(read_call(extra).unwrap_err().message.contains("colour"));
    }

    #[test]
    fn a_state_past_its_names_is_too_large_wherever_a_call_carries_it_and_reading_stops_there() {
        let names = |count: usize| {
            let entries: Vec<String> = (0..count).map(|n| format!(r#""n{n}": {n}"#)).collect();
            format!("{{{}}}", entries.join(", "))
        };
        let lines = |state: &str| {
            [
                format!(
                    r#"{{"protocol": 1, "session": "s1", "request": {{"command": "state_set", "board": "song", "values": {state}}}}}"#
                ),
                format!(
                    r#"{{"protocol": 1, "session": "s1", "request": {{"command": "board_apply", "board": "song", "state": {state}}}}}"#
                ),
                format!(
                    r#"{{"protocol": 1, "session": "s1", "request": {{"command": "board_patch", "board": "song", "changes": [{{"state": {state}}}]}}}}"#
                ),
            ]
        };
        for line in lines(&names(crate::MAX_STATE_NAMES)) {
            assert!(read_call(&line).is_ok(), "{}", &line[..120]);
        }
        for line in lines(&names(crate::MAX_STATE_NAMES + 1)) {
            let failure = read_call(&line).unwrap_err();
            assert_eq!(failure.code, Code::TooLarge, "{}", &line[..120]);
            assert!(
                failure.message.starts_with(&format!(
                    "a board's state holds at most {} names",
                    crate::MAX_STATE_NAMES
                )),
                "{}",
                failure.message
            );
        }
        // A document's state of null is none, as its title's and its layout's are.
        let none = r#"{"protocol": 1, "session": "s1", "request": {"command": "board_apply", "board": "song", "state": null}}"#;
        let Request::BoardApply { state, .. } = read_call(none).unwrap().request else {
            panic!("not an apply")
        };
        assert!(state.is_empty());
        assert_eq!(
            serde_json::from_str::<Request>(
                r#"{"command": "board_apply", "board": "song", "state": null}"#
            )
            .unwrap(),
            read_call(none).unwrap().request
        );
        // A state small enough reads, with what a document's state may not hold left to the document's checks.
        let long = format!(
            r#"{{"key": "{}"}}"#,
            "w".repeat(crate::MAX_STATE_TEXT_BYTES + 1)
        );
        let Request::BoardApply { state, .. } = read_call(&lines(&long)[1]).unwrap().request else {
            panic!("not an apply")
        };
        assert_eq!(state.len(), 1);
    }

    #[test]
    fn a_snapshots_moments_read_back_the_same_and_past_their_cap_reading_stops_as_too_large() {
        let line = |moments: &str| {
            format!(
                r#"{{"protocol": {PROTOCOL_VERSION}, "session": "s1", "request": {{"command": "snapshot", "board": "song", "moments": {moments}}}}}"#
            )
        };
        let moments = |count: usize| {
            let one = r#"{"clocks": {"song": 4}}"#;
            format!("[{}]", vec![one; count].join(", "))
        };
        let Request::Snapshot {
            moments: Some(most),
            ..
        } = read_call(&line(&moments(crate::MAX_MOMENTS)))
            .unwrap()
            .request
        else {
            panic!("a snapshot with its moments");
        };
        assert_eq!(most.len(), crate::MAX_MOMENTS);
        assert_eq!(most[15].clocks[&id("song")], 4.0);

        let past = read_call(&line(&moments(crate::MAX_MOMENTS + 1))).unwrap_err();
        assert_eq!(past.code, Code::TooLarge);
        assert!(
            past.message
                .starts_with("moments[16]: a snapshot draws at most 16 moments"),
            "{}",
            past.message
        );
        // The first past the cap is one too many, whatever it holds: it is not read as a moment.
        for seventeenth in [r#"{"at": 8}"#, r#""now""#, "[]"] {
            let most = moments(crate::MAX_MOMENTS);
            let past = read_call(&line(&format!(
                "{}, {seventeenth}]",
                most.trim_end_matches(']')
            )))
            .unwrap_err();
            assert_eq!(past.code, Code::TooLarge, "{seventeenth}: {}", past.message);
            assert!(
                past.message.starts_with("moments[16]: "),
                "{seventeenth}: {}",
                past.message
            );
        }

        // An empty list reads, to be refused where the moments are checked; a list that is not one does not read.
        let empty = read_call(&line("[]")).unwrap();
        assert!(matches!(
            empty.request,
            Request::Snapshot { moments: Some(ref moments), .. } if moments.is_empty()
        ));
        for wrong in [
            "null",
            "{}",
            r#"[{"clocks": {"song": "8"}}]"#,
            r#"[{"when": 8}]"#,
        ] {
            assert_eq!(
                read_call(&line(wrong)).unwrap_err().code,
                Code::BadRequest,
                "{wrong}"
            );
        }
        // A moment's state past the names a board holds is too large, as any state is.
        let names: Vec<String> = (0..=crate::MAX_STATE_NAMES)
            .map(|index| format!(r#""n{index}": 1"#))
            .collect();
        let state = format!(r#"[{{"state": {{{}}}}}]"#, names.join(", "));
        assert_eq!(read_call(&line(&state)).unwrap_err().code, Code::TooLarge);
    }

    #[test]
    fn a_state_get_that_asks_for_more_names_than_a_board_holds_is_too_large_where_reading_passes_them()
     {
        let get = |count: usize| {
            let names: Vec<String> = (0..count).map(|n| format!(r#""n{n}""#)).collect();
            format!(
                r#"{{"protocol": 1, "session": "s1", "request": {{"command": "state_get", "board": "song", "names": [{}]}}}}"#,
                names.join(", ")
            )
        };

        let most = read_call(&get(crate::MAX_STATE_NAMES)).unwrap();
        let past = read_call(&get(crate::MAX_STATE_NAMES + 1)).unwrap_err();
        let bad = read_call(&get(1).replace("n0", "a b")).unwrap_err();

        let Request::StateGet { names, .. } = most.request else {
            panic!("not a state_get")
        };
        assert_eq!(names.len(), crate::MAX_STATE_NAMES);
        assert_eq!(past.code, Code::TooLarge);
        assert!(
            past.message.starts_with(&format!(
                "a `state_get` asks for at most {} names",
                crate::MAX_STATE_NAMES
            )),
            "{}",
            past.message
        );
        assert!(past.hint.contains("for none"), "{}", past.hint);
        assert_eq!(bad.code, Code::BadRequest, "{}", bad.message);
    }

    #[test]
    fn a_board_apply_carries_its_keys_and_whens_and_reads_back_the_same_on_its_own_path() {
        let line = json!({
            "protocol": PROTOCOL_VERSION,
            "session": "s1",
            "request": {
                "command": "board_apply",
                "board": "deck",
                "items": [{"id": "next", "content": {"kind": "button", "label": "Next"}, "do": [{"step": "slide"}]}],
                "state": {"slide": 0},
                "keys": {"ArrowLeft": [{"step": "slide", "by": -1, "min": 0}]},
                "when": [{"changes": "slide", "do": [{"send": "turned", "values": ["slide"]}]}]
            }
        });
        let call = read_call(&line.to_string()).unwrap();
        let Request::BoardApply {
            items, keys, when, ..
        } = &call.request
        else {
            panic!("{call:?}");
        };
        assert_eq!(items[0].actions.len(), 1);
        assert_eq!(keys.0[0].0, "ArrowLeft");
        assert_eq!(when[0].changes, id("slide"));
        assert_eq!(serde_json::to_value(&call).unwrap(), line);
        // A key that does not read is a bad request, as any field that does not read.
        let mut wrong = line.clone();
        wrong["request"]["keys"] = json!({"N": [{"flip": "a"}]});
        let failure = read_call(&wrong.to_string()).unwrap_err();
        assert_eq!(failure.code, Code::BadRequest);
        assert!(failure.message.contains("flip"), "{}", failure.message);
    }

    #[test]
    fn the_commands_listed_are_every_request_the_crate_reads_in_its_order() {
        // serde names every request it reads when it meets a command it does not: a request added to the crate is
        // on that list, which no one keeps by hand.
        let error = serde_json::from_value::<Request>(json!({ "command": "undescribed" }))
            .unwrap_err()
            .to_string();
        let (_, listed) = error
            .split_once("expected one of ")
            .unwrap_or_else(|| panic!("{error}"));
        let listed: Vec<&str> = listed
            .split(", ")
            .map(|name| name.trim().trim_matches('`'))
            .collect();
        assert_eq!(listed, Request::COMMANDS);
    }

    #[test]
    fn a_request_names_its_command_as_the_wire_does() {
        let requests = [
            Request::Status,
            Request::BoardList {
                all: true,
                search: None,
            },
            Request::LayoutSet {
                board: id("b"),
                layout: None,
            },
            Request::Events {
                since: 0,
                wait_secs: 0,
                peek: false,
                until: None,
            },
            Request::Watch { since: 0 },
            Request::NoteAdd {
                board: id("b"),
                text: "x".into(),
                item: None,
                point: None,
                at: None,
                node: None,
                to: Some(1),
            },
            Request::NoteList { board: id("b") },
            Request::NoteRemove {
                board: id("b"),
                note: 1,
            },
            Request::Say {
                board: id("b"),
                item: id("c"),
                spans: vec![crate::Span::plain("x")],
            },
            Request::Working {
                words: Some("x".into()),
                secs: None,
            },
        ];
        for request in requests {
            assert_eq!(
                serde_json::to_value(&request).unwrap()["command"],
                request.command()
            );
        }
    }

    #[test]
    fn a_line_from_another_protocol_is_refused_but_status_and_stop() {
        let newer = PROTOCOL_VERSION + 1;
        let board_new = json!({
            "protocol": newer,
            "session": "s1",
            "request": { "command": "board_new", "board": "plan", "title": "x", "colour": "a field v1 lacks" }
        });
        let failure = read_call(&board_new.to_string()).unwrap_err();
        assert_eq!(failure.code, Code::ProtocolMismatch);
        assert!(
            failure.message.contains(&format!("protocol {newer}")),
            "{}",
            failure.message
        );

        for (command, request) in [("status", Request::Status), ("stop", Request::Stop)] {
            let line = json!({ "protocol": newer, "session": "s1", "request": { "command": command, "since": 1 } });
            let call = read_call(&line.to_string()).unwrap();
            assert_eq!(call.request, request);
            assert_eq!(call.protocol, newer);
        }

        // Whatever shape another version gives the rest, the answer is the mismatch, not a bad request.
        for request in [
            json!("board_new"),
            json!([1, 2]),
            json!({ "command": 7 }),
            json!({}),
        ] {
            let line = json!({ "protocol": newer, "request": request, "trace": { "deep": [1, { "x": null }] } });
            let failure = read_call(&line.to_string()).unwrap_err();
            assert_eq!(failure.code, Code::ProtocolMismatch, "{line}");
        }

        // The mismatch comes before the cap of a call without content, which another version may set otherwise.
        let long = json!({
            "protocol": newer,
            "session": "s1",
            "request": { "command": "board_new", "board": "plan", "title": "x".repeat(MAX_SMALL_LINE_BYTES) }
        });
        assert_eq!(
            read_call(&long.to_string()).unwrap_err().code,
            Code::ProtocolMismatch
        );
    }

    #[test]
    fn a_line_that_does_not_read_is_a_bad_request_with_the_reason() {
        for (line, reason) in [
            ("not json", "not a JSON object"),
            ("[1, null, {\"command\": \"status\"}]", "not a JSON object"),
            (r#"{"protocol": 1,"#, "EOF"),
            (r#"{"request": {"command": "status"}}"#, "no `protocol`"),
            (
                r#"{"protocol": "1", "request": {"command": "status"}}"#,
                "not a string",
            ),
            (
                r#"{"protocol": -1, "request": {"command": "status"}}"#,
                "not -1",
            ),
            (
                r#"{"protocol": 1.0, "request": {"command": "status"}}"#,
                "not 1.0",
            ),
            (
                r#"{"protocol": null, "request": {"command": "status"}}"#,
                "not null",
            ),
            (
                r#"{"protocol": [1], "request": {"command": "status"}}"#,
                "not an array",
            ),
            (
                r#"{"protocol": 4294967296, "request": {"command": "status"}}"#,
                "not 4294967296",
            ),
            (
                r#"{"protocol": 1, "protocol": 1, "request": {"command": "status"}}"#,
                "duplicate field `protocol`",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "status", "command": "stop"}}"#,
                "duplicate field `command`",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "teleport"}}"#,
                "teleport",
            ),
            (r#"{"protocol": 1, "request": "status"}"#, "invalid type"),
            (
                r#"{"protocol": 1, "request": {"command": "board_get"}}"#,
                "board",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "board_get", "board": "a/b"}}"#,
                "not '/'",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "board_list"}, "extra": 1}"#,
                "extra",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "board_show", "board": "a", "tab": 2}}"#,
                "tab",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "note_add", "board": "a"}}"#,
                "missing field `text`",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "note_add", "text": "x"}}"#,
                "missing field `board`",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "note_add", "board": "a", "text": 3}}"#,
                "invalid type",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "note_add", "board": "a", "text": "x", "point": [1]}}"#,
                "array",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "note_add", "board": "a", "text": "x", "point": [1, 2, 3]}}"#,
                "invalid length 3",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "note_add", "board": "a", "text": "x", "point": [-1, 2]}}"#,
                "-1",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "note_add", "board": "a", "text": "x", "point": [1.5, 2]}}"#,
                "1.5",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "note_add", "board": "a", "text": "x", "at": [1, 2]}}"#,
                "invalid length 2",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "note_add", "board": "a", "text": "x", "node": "a b"}}"#,
                "not ' '",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "note_add", "board": "a", "text": "x", "to": "1"}}"#,
                "invalid type",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "note_add", "board": "a", "text": "x", "by": "person"}}"#,
                "unknown field `by`",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "note_add", "board": "a", "text": "x", "item": "a b"}}"#,
                "an id holds only",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "note_list"}}"#,
                "missing field `board`",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "say", "board": "a", "item": "c"}}"#,
                "missing field `spans`",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "say", "board": "a", "spans": []}}"#,
                "missing field `item`",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "say", "board": "a", "item": "c", "text": "hi"}}"#,
                "unknown field `text`",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "say", "board": "a", "item": "c", "spans": "hi"}}"#,
                "invalid type",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "say", "board": "a", "item": "c", "spans": [{"words": "hi"}]}}"#,
                "unknown field `words`",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "say", "board": "a", "item": "c", "spans": [], "by": "person"}}"#,
                "unknown field `by`",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "working", "words": "x", "by": "person"}}"#,
                "unknown field `by`",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "working", "words": "x", "board": "a"}}"#,
                "unknown field `board`",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "working", "words": ["x"]}}"#,
                "invalid type",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "working", "words": "x", "secs": -1}}"#,
                "invalid value",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "note_list", "board": "a", "since": 1}}"#,
                "unknown field `since`",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "note_remove", "board": "a"}}"#,
                "missing field `note`",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "note_remove", "board": "a", "note": -2}}"#,
                "-2",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "note_remove", "board": "a", "note": 2, "by": "person"}}"#,
                "unknown field `by`",
            ),
        ] {
            let failure = read_call(line).unwrap_err();
            assert_eq!(failure.code, Code::BadRequest, "{line}");
            assert!(
                failure.message.contains(reason),
                "{line}: {}",
                failure.message
            );
        }
    }

    /// They take no fields. Whatever else the line holds is passed over rather than refused, in this version as in
    /// any other: what any build sends as `status` or `stop` is answered.
    #[test]
    fn status_and_stop_pass_over_whatever_else_the_line_holds() {
        for (command, request) in [("status", Request::Status), ("stop", Request::Stop)] {
            let line = json!({
                "protocol": PROTOCOL_VERSION,
                "session": "not/an/id",
                "request": { "command": command, "verbose": true, "since": [1, 2] },
                "trace": { "id": 7 }
            });
            let call = read_call(&line.to_string()).unwrap();
            assert_eq!(call, Call::new(None, request));
        }
    }

    #[test]
    fn a_line_past_the_cap_is_refused_as_too_large_before_it_is_read() {
        let line = "x".repeat(MAX_LINE_BYTES + 1);
        assert_eq!(read_call(&line).unwrap_err().code, Code::TooLarge);
    }

    #[test]
    fn a_call_without_content_past_its_cap_is_too_large_and_an_item_put_is_not() {
        let board_new = json!({
            "protocol": PROTOCOL_VERSION,
            "session": "s1",
            "request": { "command": "board_new", "board": "plan", "title": "x".repeat(MAX_SMALL_LINE_BYTES) }
        });
        let failure = read_call(&board_new.to_string()).unwrap_err();
        assert_eq!(failure.code, Code::TooLarge);
        assert!(failure.hint.contains("item_put"), "{}", failure.hint);

        let text = "x".repeat(2 * MAX_SMALL_LINE_BYTES);
        let item_put = json!({
            "protocol": PROTOCOL_VERSION,
            "session": "s1",
            "request": { "command": "item_put", "board": "plan", "item": { "id": "long", "content": { "kind": "text", "text": text } } }
        });
        let call = read_call(&item_put.to_string()).unwrap();
        let Request::ItemPut { item, .. } = call.request else {
            panic!("an item_put read as {:?}", call.request.command());
        };
        assert_eq!(item.content, Content::Text { text });
    }

    #[test]
    fn a_table_past_its_caps_is_too_large_and_reading_stops_there() {
        let rows = vec!["[0]"; crate::MAX_TABLE_CELLS].join(",");
        let line = format!(
            r#"{{"protocol": 1, "session": "s1", "request": {{"command": "item_put", "board": "plan", "item": {{"id": "t", "content": {{"kind": "table", "columns": ["n"], "rows": [{rows}]}}}}}}}}"#
        );
        let failure = read_call(&line).unwrap_err();
        assert_eq!(failure.code, Code::TooLarge, "{}", failure.message);
        assert!(failure.message.contains("at most"), "{}", failure.message);
        assert!(failure.hint.contains("split the table"), "{}", failure.hint);
    }

    #[test]
    fn an_item_put_is_read_on_its_own_path_with_the_same_rules() {
        // The command may come last, and the kind after its fields.
        let line = r#"{"session": "s1", "request": {"item": {"content": {"text": "Hi", "kind": "text"}, "id": "a"}, "board": "plan", "command": "item_put"}, "protocol": 1}"#;
        let call = read_call(line).unwrap();
        assert_eq!(
            call,
            Call::new(
                Some(id("s1")),
                Request::ItemPut {
                    board: id("plan"),
                    item: Item {
                        links: Default::default(),
                        mark: false,
                        marks: Vec::new(),
                        actions: Vec::new(),
                        live: Default::default(),
                        id: id("a"),
                        title: None,
                        caption: None,
                        content: Content::Text { text: "Hi".into() },
                    },
                    transient: false,
                },
            )
        );

        for (line, reason) in [
            (
                r#"{"protocol": 1, "request": {"command": "item_put", "board": "plan", "item": {"id": "a", "content": {"kind": "text", "text": "Hi"}}, "colour": 1}}"#,
                "colour",
            ),
            (
                r#"{"protocol": 1, "extra": 1, "request": {"command": "item_put", "board": "plan", "item": {"id": "a", "content": {"kind": "text", "text": "Hi"}}}}"#,
                "extra",
            ),
            (
                r#"{"protocol": 1, "session": "a b", "request": {"command": "item_put", "board": "plan", "item": {"id": "a", "content": {"kind": "text", "text": "Hi"}}}}"#,
                "not ' '",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "item_put", "board": "plan"}}"#,
                "item",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "item_put", "board": "plan", "item": {"id": "a", "content": {"kind": "text", "markdown": "Hi"}}}}"#,
                "markdown",
            ),
        ] {
            let failure = read_call(line).unwrap_err();
            assert_eq!(failure.code, Code::BadRequest, "{line}");
            assert!(
                failure.message.contains(reason),
                "{line}: {}",
                failure.message
            );
        }
    }

    #[test]
    fn a_content_put_carries_content_past_the_small_cap_and_is_read_on_its_own_path() {
        let bytes = vec![0x5a; 2 * MAX_SMALL_LINE_BYTES];
        let call = Call::new(
            None,
            Request::ContentPut {
                bytes: Bytes(bytes),
            },
        );
        let line = serde_json::to_string(&call).unwrap();
        assert!(line.len() > MAX_SMALL_LINE_BYTES);
        assert_eq!(read_call(&line).unwrap(), call);
        // The command may come last, and a field the request lacks is refused as on the common path.
        let last = r#"{"request": {"bytes": "eA==", "command": "content_put"}, "protocol": 1}"#;
        assert_eq!(
            read_call(last).unwrap().request,
            Request::ContentPut {
                bytes: Bytes(b"x".to_vec())
            }
        );
        for (line, reason) in [
            (
                r#"{"protocol": 1, "request": {"command": "content_put", "bytes": "eA==", "kind": "text"}}"#,
                "kind",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "content_put"}}"#,
                "bytes",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "content_put", "bytes": "not base64!"}}"#,
                "base64",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "content_has", "hashes": ["5e1f"]}}"#,
                "32 lowercase",
            ),
        ] {
            let failure = read_call(line).unwrap_err();
            assert_eq!(failure.code, Code::BadRequest, "{line}");
            assert!(
                failure.message.contains(reason),
                "{line}: {}",
                failure.message
            );
        }
        assert!(Request::carries_content("content_put") && Request::carries_content("item_put"));
        assert!(!Request::carries_content("content_has"));
    }

    #[test]
    fn a_content_part_carries_a_part_past_the_small_cap_on_its_own_path_and_needs_no_session() {
        let hash = ContentHash::of(b"the whole");
        let call = Call::new(
            None,
            Request::ContentPart {
                hash: hash.clone(),
                size: 3 * MAX_SMALL_LINE_BYTES as u64,
                offset: 0,
                bytes: Bytes(vec![0x5a; 2 * MAX_SMALL_LINE_BYTES]),
            },
        );
        let line = serde_json::to_string(&call).unwrap();
        assert!(line.len() > MAX_SMALL_LINE_BYTES);
        assert_eq!(read_call(&line).unwrap(), call);
        assert!(Request::carries_content("content_part"));
        assert!(!call.request.needs_session());
        // The command may come last; the fields keep the protocol page's order when written.
        let last = format!(
            r#"{{"request": {{"bytes": "eA==", "offset": 7, "size": 8, "hash": "{hash}", "command": "content_part"}}, "protocol": 1}}"#
        );
        assert_eq!(
            read_call(&last).unwrap().request,
            Request::ContentPart {
                hash: hash.clone(),
                size: 8,
                offset: 7,
                bytes: Bytes(b"x".to_vec())
            }
        );
        assert_eq!(
            serde_json::to_value(read_call(&last).unwrap().request).unwrap(),
            json!({"command": "content_part", "hash": hash, "size": 8, "offset": 7, "bytes": "eA=="})
        );
        for (line, reason) in [
            (
                format!(
                    r#"{{"protocol": 1, "request": {{"command": "content_part", "hash": "{hash}", "size": 8, "offset": 0, "bytes": "eA==", "kind": "text"}}}}"#
                ),
                "kind",
            ),
            (
                format!(
                    r#"{{"protocol": 1, "request": {{"command": "content_part", "hash": "{hash}", "size": 8, "bytes": "eA=="}}}}"#
                ),
                "offset",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "content_part", "hash": "5e1f", "size": 8, "offset": 0, "bytes": "eA=="}}"#.to_owned(),
                "32 lowercase",
            ),
            (
                format!(
                    r#"{{"protocol": 1, "request": {{"command": "content_part", "hash": "{hash}", "size": -1, "offset": 0, "bytes": "eA=="}}}}"#
                ),
                "-1",
            ),
        ] {
            let failure = read_call(&line).unwrap_err();
            assert_eq!(failure.code, Code::BadRequest, "{line}");
            assert!(
                failure.message.contains(reason),
                "{line}: {}",
                failure.message
            );
        }
    }

    #[test]
    fn an_image_at_the_content_cap_fits_in_a_line() {
        let item = Item {
            links: Default::default(),
            mark: false,
            marks: Vec::new(),
            actions: Vec::new(),
            live: Default::default(),
            id: id("big"),
            title: None,
            caption: None,
            content: Content::Image {
                image: Bytes(vec![0xff; crate::MAX_CONTENT_BYTES]),
                alt: None,
            },
        };
        let call = Call::new(
            Some(id("s1")),
            Request::ItemPut {
                board: id("plan"),
                item,
                transient: false,
            },
        );
        let line = serde_json::to_string(&call).unwrap();
        assert!(
            line.len() <= MAX_LINE_BYTES,
            "{} > {MAX_LINE_BYTES}",
            line.len()
        );
        assert_eq!(read_call(&line).unwrap(), call);
    }

    #[test]
    fn a_board_apply_carries_content_past_the_small_cap_and_is_read_on_its_own_path() {
        let text = "x".repeat(2 * MAX_SMALL_LINE_BYTES);
        let call = Call::new(
            Some(id("s1")),
            Request::BoardApply {
                keys: Default::default(),
                when: Vec::new(),
                clocks: Default::default(),
                tracks: Vec::new(),
                transitions: Vec::new(),
                board: id("plan"),
                title: Some("The plan".into()),
                items: vec![Item {
                    links: Default::default(),
                    mark: false,
                    marks: Vec::new(),
                    actions: Vec::new(),
                    live: Default::default(),
                    id: id("long"),
                    title: None,
                    caption: None,
                    content: Content::Text { text },
                }],
                layout: None,
                state: State::new(),
                show: false,
                reset_state: false,
                transient: false,
            },
        );
        let line = serde_json::to_string(&call).unwrap();
        assert!(line.len() > MAX_SMALL_LINE_BYTES);
        assert_eq!(read_call(&line).unwrap(), call);
        // The command may come last, every field but the board may be left out, and `null` is the default layout.
        let last = r#"{"request": {"layout": null, "board": "plan", "command": "board_apply"}, "session": "s1", "protocol": 1}"#;
        assert_eq!(
            read_call(last).unwrap().request,
            Request::BoardApply {
                keys: Default::default(),
                when: Vec::new(),
                clocks: Default::default(),
                tracks: Vec::new(),
                transitions: Vec::new(),
                board: id("plan"),
                title: None,
                items: vec![],
                layout: None,
                state: State::new(),
                show: false,
                reset_state: false,
                transient: false,
            }
        );
        for (line, reason) in [
            (
                r#"{"protocol": 1, "request": {"command": "board_apply", "board": "plan", "colour": 1}}"#,
                "colour",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "board_apply"}}"#,
                "board",
            ),
            (
                r#"{"protocol": 1, "request": {"command": "board_apply", "board": "plan", "items": [{"id": "a", "content": {"kind": "text", "markdown": "Hi"}}]}}"#,
                "markdown",
            ),
        ] {
            let failure = read_call(line).unwrap_err();
            assert_eq!(failure.code, Code::BadRequest, "{line}");
            assert!(
                failure.message.contains(reason),
                "{line}: {}",
                failure.message
            );
        }
        let rows = vec!["[0]"; crate::MAX_TABLE_CELLS].join(",");
        let table = format!(
            r#"{{"protocol": 1, "session": "s1", "request": {{"command": "board_apply", "board": "plan", "items": [{{"id": "t", "content": {{"kind": "table", "columns": ["n"], "rows": [{rows}]}}}}]}}}}"#
        );
        assert_eq!(read_call(&table).unwrap_err().code, Code::TooLarge);
    }

    #[test]
    fn the_tables_of_a_board_apply_share_one_budget_and_its_layout_is_read_within_a_layouts_cap() {
        let table = |id: &str, rows: usize| {
            format!(
                r#"{{"id": "{id}", "content": {{"kind": "table", "columns": ["n"], "rows": [{}]}}}}"#,
                vec!["[0]"; rows].join(",")
            )
        };
        let apply = |items: &[String], layout: &str| {
            format!(
                r#"{{"protocol": 1, "session": "s1", "request": {{"command": "board_apply", "board": "plan", "items": [{}], "layout": {layout}}}}}"#,
                items.join(",")
            )
        };
        // A row of one cell counts two against the cap, so two tables of a quarter of the cap's rows fill it.
        let quarter = crate::MAX_TABLE_CELLS / 4;

        let fits = read_call(&apply(&[table("a", quarter), table("b", quarter)], "null"));
        let past = read_call(&apply(
            &[table("a", quarter), table("b", quarter), table("c", 1)],
            "null",
        ))
        .unwrap_err();
        // A call read after it has the whole budget again, as an `item_put` of a table at its cap shows.
        let alone = read_call(&format!(
            r#"{{"protocol": 1, "session": "s1", "request": {{"command": "item_put", "board": "plan", "item": {}}}}}"#,
            table("a", quarter * 2)
        ));
        let spaced = read_call(&apply(
            &[],
            &format!(r#"{{"item":{}"a"}}"#, " ".repeat(MAX_SMALL_LINE_BYTES)),
        ))
        .unwrap_err();
        let unread = read_call(&apply(&[], r#"{"rows": []}"#)).unwrap_err();
        let laid = read_call(&apply(&[], r#"{"row": [{"item": "a"}]}"#)).unwrap();

        assert!(fits.is_ok(), "{fits:?}");
        assert_eq!(past.code, Code::TooLarge);
        assert!(
            past.message
                .starts_with("the tables one call carries hold at most"),
            "{}",
            past.message
        );
        assert!(alone.is_ok(), "{alone:?}");
        assert_eq!(spaced.code, Code::TooLarge);
        assert!(
            spaced.message.starts_with("the layout's JSON holds"),
            "{}",
            spaced.message
        );
        assert_eq!(unread.code, Code::BadRequest);
        assert!(unread.message.contains("rows"), "{}", unread.message);
        let Request::BoardApply { layout, .. } = laid.request else {
            panic!("{laid:?}")
        };
        assert_eq!(
            layout,
            Some(Node::new(crate::Part::Row(vec![Node::new(
                crate::Part::Item(id("a"))
            )])))
        );
    }

    #[test]
    fn the_drawings_of_a_board_apply_share_one_budget_and_one_read_from_the_store_keeps_its_own() {
        let drawing = |id: &str, shapes: usize| {
            format!(
                r#"{{"id": "{id}", "content": {{"kind": "draw", "view": [0, 0, 10, 10], "shapes": [{}]}}}}"#,
                vec![r#"{"circle": [5, 5, 1]}"#; shapes].join(",")
            )
        };
        let apply = |items: &[String]| {
            format!(
                r#"{{"protocol": 1, "session": "s1", "request": {{"command": "board_apply", "board": "plan", "items": [{}]}}}}"#,
                items.join(",")
            )
        };

        let one = read_call(&apply(&[drawing("a", 6_000)]));
        let two = read_call(&apply(&[drawing("a", 6_000), drawing("b", 6_000)])).unwrap_err();
        // A call read after it has the whole budget again.
        let again = read_call(&apply(&[drawing("a", 6_000)]));
        // Points too: two drawings of 60,000 points, each within a drawing's own cap.
        let polylines = |id: &str| {
            let polyline = format!(
                r#"{{"polyline": [{}]}}"#,
                vec!["[0, 0]"; crate::MAX_SHAPE_POINTS].join(",")
            );
            format!(
                r#"{{"id": "{id}", "content": {{"kind": "draw", "view": [0, 0, 1, 1], "shapes": [{}]}}}}"#,
                vec![polyline; 60_000 / crate::MAX_SHAPE_POINTS].join(",")
            )
        };
        let points = read_call(&apply(&[polylines("a"), polylines("b")])).unwrap_err();
        // A drawing read from the store's bytes, as the canvas reads one named by its hash, keeps its own budget.
        let shared = crate::SharedCells::begin();
        let stored = format!(
            r#"{{"view": [0, 0, 10, 10], "shapes": [{}]}}"#,
            vec![r#"{"circle": [5, 5, 1]}"#; 6_000].join(",")
        );
        let from_store = (
            crate::read_draw(stored.as_bytes()),
            crate::read_draw(stored.as_bytes()),
        );
        drop(shared);

        assert!(one.is_ok(), "{one:?}");
        assert_eq!(two.code, Code::TooLarge, "{}", two.message);
        assert!(
            two.message
                .starts_with("the drawings one call carries hold at most 10000 shapes together"),
            "{}",
            two.message
        );
        assert!(again.is_ok(), "{again:?}");
        assert_eq!(points.code, Code::TooLarge, "{}", points.message);
        assert!(
            points
                .message
                .starts_with("the drawings one call carries give at most 100000 points together"),
            "{}",
            points.message
        );
        assert!(from_store.0.is_ok() && from_store.1.is_ok());
    }

    #[test]
    fn a_board_patch_carries_content_past_the_small_cap_and_is_read_on_its_own_path() {
        let text = "x".repeat(2 * MAX_SMALL_LINE_BYTES);
        let call = Call::new(
            Some(id("s1")),
            Request::BoardPatch {
                board: id("plan"),
                changes: vec![
                    Change::Put(Item {
                        links: Default::default(),
                        mark: false,
                        marks: Vec::new(),
                        actions: Vec::new(),
                        live: Default::default(),
                        id: id("long"),
                        title: None,
                        caption: None,
                        content: Content::Text { text },
                    }),
                    Change::Layout(Some(Node::new(crate::Part::Row(vec![Node::new(
                        crate::Part::Item(id("long")),
                    )])))),
                ],
                show: false,
                transient: false,
            },
        );
        let line = serde_json::to_string(&call).unwrap();
        assert!(line.len() > MAX_SMALL_LINE_BYTES);
        assert_eq!(read_call(&line).unwrap(), call);
        // The command may come last, and a patch of no changes reads.
        let last = r#"{"request": {"changes": [], "board": "plan", "command": "board_patch"}, "session": "s1", "protocol": 1}"#;
        assert_eq!(
            read_call(last).unwrap().request,
            Request::BoardPatch {
                board: id("plan"),
                changes: vec![],
                show: false,
                transient: false,
            }
        );
        let patch = |changes: &str| {
            format!(
                r#"{{"protocol": 1, "session": "s1", "request": {{"command": "board_patch", "board": "plan", "changes": [{changes}]}}}}"#
            )
        };
        for (changes, reason) in [
            (r#"{"move": "a"}"#, "move"),
            (r#"{"remove": "a", "title": "b"}"#, "could not read"),
            (r#"{"set": {"item": "a", "colour": "b"}}"#, "colour"),
            (r#"{"layout": {"rows": []}}"#, "the layout of changes[0]"),
            (
                r#"{"remove": "a"}, {"put": {"id": "a", "content": {"kind": "text", "markdown": "Hi"}}}"#,
                "markdown",
            ),
        ] {
            let failure = read_call(&patch(changes)).unwrap_err();
            assert_eq!(failure.code, Code::BadRequest, "{changes}");
            assert!(
                failure.message.contains(reason),
                "{changes}: {}",
                failure.message
            );
        }
        let without = r#"{"protocol": 1, "session": "s1", "request": {"command": "board_patch", "board": "plan"}}"#;
        assert!(read_call(without).unwrap_err().message.contains("changes"));
    }

    #[test]
    fn a_board_patch_stops_past_its_changes_and_its_tables_and_layouts_share_their_caps() {
        let patch = |changes: &[String]| {
            format!(
                r#"{{"protocol": 1, "session": "s1", "request": {{"command": "board_patch", "board": "plan", "changes": [{}]}}}}"#,
                changes.join(",")
            )
        };
        let removes = |count: usize| vec![r#"{"remove": "a"}"#.to_owned(); count];
        let table = |id: &str, rows: usize| {
            format!(
                r#"{{"put": {{"id": "{id}", "content": {{"kind": "table", "columns": ["n"], "rows": [{}]}}}}}}"#,
                vec!["[0]"; rows].join(",")
            )
        };
        let layout =
            |spaces: usize| format!(r#"{{"layout": {{"item":{}"a"}}}}"#, " ".repeat(spaces));
        let quarter = crate::MAX_TABLE_CELLS / 4;
        // `{"item":"a"}` is 12 bytes.
        let half = (MAX_SMALL_LINE_BYTES - 2 * 12) / 2;

        let most = read_call(&patch(&removes(MAX_PATCH_CHANGES)));
        let past = read_call(&patch(&removes(MAX_PATCH_CHANGES + 1))).unwrap_err();
        let tables = read_call(&patch(&[table("a", quarter), table("b", quarter)]));
        let past_tables = read_call(&patch(&[
            table("a", quarter),
            table("b", quarter),
            table("c", 1),
        ]))
        .unwrap_err();
        let layouts = read_call(&patch(&[layout(half), layout(half)]));
        let past_layouts = read_call(&patch(&[layout(half), layout(half + 1)])).unwrap_err();

        assert!(most.is_ok(), "{most:?}");
        assert_eq!(past.code, Code::TooLarge);
        assert!(
            past.message.starts_with(&format!(
                "a patch carries at most {MAX_PATCH_CHANGES} changes"
            )),
            "{}",
            past.message
        );
        assert!(tables.is_ok(), "{tables:?}");
        assert_eq!(past_tables.code, Code::TooLarge);
        assert!(
            past_tables
                .message
                .starts_with("the tables one call carries hold at most")
        );
        assert!(layouts.is_ok(), "{layouts:?}");
        assert_eq!(past_layouts.code, Code::TooLarge);
        assert!(
            past_layouts
                .message
                .starts_with("the layouts of the patch hold"),
            "{}",
            past_layouts.message
        );
    }

    #[test]
    fn a_search_is_its_words_lowercased_each_once_and_one_too_long_is_refused() {
        assert_eq!(
            search_words("  Hair\tshine hair  SHINE\nÄrger ").unwrap(),
            ["hair", "shine", "ärger"]
        );
        assert_eq!(search_words(" \n ").unwrap(), Vec::<String>::new());
        let longest = "a".repeat(crate::MAX_SEARCH_BYTES);
        assert_eq!(
            search_words(&longest).unwrap(),
            std::slice::from_ref(&longest)
        );
        assert_eq!(
            search_words(&format!("{longest}a")).unwrap_err().code,
            Code::TooLarge
        );
    }

    #[test]
    fn a_working_line_is_a_few_words_on_one_line_for_a_time_within_an_hour_and_none_takes_it_back()
    {
        assert_eq!(
            check_working(Some("running the gate"), Some(300)),
            Ok(Some(300))
        );
        assert_eq!(
            check_working(Some("reading"), None),
            Ok(Some(DEFAULT_WORKING_SECS)),
            "no time given is a minute"
        );
        assert_eq!(check_working(Some("x"), Some(1)), Ok(Some(1)));
        assert_eq!(
            check_working(Some("x"), Some(MAX_WORKING_SECS)),
            Ok(Some(MAX_WORKING_SECS))
        );
        assert_eq!(check_working(None, None), Ok(None), "no words take it back");
        let longest = "ä".repeat(MAX_WORKING_BYTES / 2);
        assert_eq!(check_working(Some(&longest), None), Ok(Some(60)));
        let code = |words: Option<&str>, secs| check_working(words, secs).unwrap_err().code;
        let longer = format!("{longest}a");
        assert_eq!(code(Some(&longer), None), Code::TooLarge);
        assert_eq!(code(Some(""), None), Code::BadContent);
        assert_eq!(code(Some(" \u{a0} "), Some(5)), Code::BadContent);
        for words in ["one\ntwo", "tab\there", "bell\u{7}", "next\u{85}line"] {
            assert_eq!(code(Some(words), None), Code::BadContent, "{words:?}");
        }
        assert_eq!(code(Some("x"), Some(0)), Code::BadContent);
        assert_eq!(
            code(Some("x"), Some(MAX_WORKING_SECS + 1)),
            Code::BadContent
        );
        // The words are checked first, so that a call with two faults names the one an agent mends first.
        assert_eq!(code(Some(""), Some(0)), Code::BadContent);
        assert_eq!(code(Some(&longer), Some(0)), Code::TooLarge);
        assert_eq!(code(None, Some(30)), Code::BadRequest);
    }

    #[test]
    fn every_request_but_six_needs_a_session() {
        assert!(!Request::Status.needs_session());
        assert!(!Request::Stop.needs_session());
        assert!(!Request::Describe.needs_session());
        assert!(
            !Request::BoardList {
                all: true,
                search: Some("plan".into())
            }
            .needs_session()
        );
        assert!(
            !Request::ContentPut {
                bytes: Bytes::default()
            }
            .needs_session()
        );
        assert!(!Request::ContentHas { hashes: vec![] }.needs_session());
        assert!(
            Request::BoardList {
                all: false,
                search: None
            }
            .needs_session()
        );
        assert!(
            Request::BoardShow {
                board: id("b"),
                full: None,
            }
            .needs_session()
        );
        assert!(Request::NoteList { board: id("b") }.needs_session());
        // A line that an agent is at work is its session's (canvas #79).
        assert!(
            Request::Working {
                words: None,
                secs: None
            }
            .needs_session()
        );
        assert!(
            Request::NoteRemove {
                board: id("b"),
                note: 1
            }
            .needs_session()
        );
        assert!(
            Request::NoteAdd {
                board: id("b"),
                text: "x".into(),
                item: None,
                point: None,
                at: None,
                node: None,
                to: None
            }
            .needs_session()
        );
        assert!(
            Request::BoardApply {
                keys: Default::default(),
                when: Vec::new(),
                clocks: Default::default(),
                tracks: Vec::new(),
                transitions: Vec::new(),
                board: id("b"),
                title: None,
                items: vec![],
                layout: None,
                state: State::new(),
                show: false,
                reset_state: false,
                transient: false,
            }
            .needs_session()
        );
        let call = Call::new(
            None,
            Request::BoardShow {
                board: id("b"),
                full: None,
            },
        );
        let failure = call.require_session().unwrap_err();
        assert_eq!(failure.code, Code::SessionRequired);
        assert!(failure.hint.contains("CANVAS_SESSION"), "{}", failure.hint);
    }

    #[test]
    fn a_size_reads_from_width_x_height_and_keeps_its_range() {
        let size: Size = "1280x800".parse().unwrap();
        assert_eq!(
            size,
            Size {
                width: 1280,
                height: 800
            }
        );
        assert_eq!(size.to_string(), "1280x800");
        assert!(size.check().is_ok());
        for wrong in [
            "1280",
            "x800",
            "1280x",
            "12.5x8",
            "-1x5",
            "1280X800",
            "+1280x800",
            "1280x+800",
            "1280x800x2",
        ] {
            assert_eq!(
                wrong.parse::<Size>().unwrap_err().code,
                Code::BadArguments,
                "{wrong}"
            );
        }
        for out_of_range in [
            Size {
                width: 15,
                height: 800,
            },
            Size {
                width: 800,
                height: 4097,
            },
        ] {
            assert_eq!(out_of_range.check().unwrap_err().code, Code::BadContent);
        }
    }

    #[test]
    fn an_apply_or_a_patch_asks_for_its_board_to_be_shown_only_when_it_says_so() {
        round_trip(
            Request::BoardApply {
                keys: Default::default(),
                when: Vec::new(),
                clocks: Default::default(),
                tracks: Vec::new(),
                transitions: Vec::new(),
                board: id("plan"),
                title: None,
                items: vec![],
                layout: None,
                state: State::new(),
                show: true,
                reset_state: false,
                transient: false,
            },
            json!({ "command": "board_apply", "board": "plan", "show": true }),
        );
        round_trip(
            Request::BoardPatch {
                board: id("plan"),
                changes: vec![Change::Title("Plan B".into())],
                show: true,
                transient: false,
            },
            json!({ "command": "board_patch", "board": "plan", "changes": [{ "title": "Plan B" }], "show": true }),
        );
        for command in [r#""board_apply""#, r#""board_patch", "changes": []"#] {
            let line = format!(
                r#"{{"protocol": 1, "session": "s1", "request": {{"command": {command}, "board": "plan", "show": "yes"}}}}"#
            );
            let failure = read_call(&line).unwrap_err();
            assert_eq!(failure.code, Code::BadRequest, "{command}");
            assert!(failure.message.contains("boolean"), "{}", failure.message);
        }
    }

    #[test]
    fn an_apply_a_patch_or_a_put_is_a_refresh_only_when_it_says_so() {
        // Each is read on a path of its own, which keeps the mark (canvas #73).
        round_trip(
            Request::BoardApply {
                keys: Default::default(),
                when: Vec::new(),
                clocks: Default::default(),
                tracks: Vec::new(),
                transitions: Vec::new(),
                board: id("chart"),
                title: None,
                items: vec![],
                layout: None,
                state: State::new(),
                show: false,
                reset_state: false,
                transient: true,
            },
            json!({ "command": "board_apply", "board": "chart", "transient": true }),
        );
        round_trip(
            Request::BoardPatch {
                board: id("chart"),
                changes: vec![Change::Title("Load".into())],
                show: false,
                transient: true,
            },
            json!({ "command": "board_patch", "board": "chart", "changes": [{ "title": "Load" }], "transient": true }),
        );
        round_trip(
            Request::ItemPut {
                board: id("chart"),
                item: Item {
                    links: Default::default(),
                    mark: false,
                    marks: Vec::new(),
                    actions: Vec::new(),
                    live: Default::default(),
                    id: id("load"),
                    title: None,
                    caption: None,
                    content: Content::Text { text: "42".into() },
                },
                transient: true,
            },
            json!({
                "command": "item_put",
                "board": "chart",
                "item": { "id": "load", "content": { "kind": "text", "text": "42" } },
                "transient": true
            }),
        );
    }
}
