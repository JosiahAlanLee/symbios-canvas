//! The messages between the symbios-canvas app and its clients: protocol v1.
//!
//! The app listens on a local socket. A client, such as the `canvas` command line, a test or later an MCP server,
//! opens a connection, writes one [`Call`] as one line of JSON, and reads one [`Answer`] line back. The app and the
//! command line both build on this crate, so they cannot disagree about a message's shape. docs/protocol.md shows
//! every request with its answer.
//!
//! - A board's tracks move its properties with a clock, and its transitions ease a property to its new value (canvas
//!   #50, [`track`]): an item's live properties, a layout node's `shown` and a `pages` node's `page`, and a drawing's
//!   shapes; [`track_problems`] checks them with their document.
//! - A board can have clocks (canvas #49), its own time ([`clock`]): a position in beats, a tempo, which may follow
//!   its state, a loop, and cues, actions run as a running clock passes a position. The canvas keeps the time from
//!   the time passed, never from frames drawn; whether a clock runs, and where it stands, is the board's state, which
//!   `state_get` reads ([`ClockNow`]), the request `clock`, a `clock` action and a `transport` control change.
//! - A [`Call`] carries the protocol version, the session it comes from and a [`Request`]. The canvas reads a line
//!   with [`read_line`] and the call in it with [`read_call`], which checks the version before anything else.
//! - An [`Answer`] is `{"ok": true, "result": ...}` or `{"ok": false, "error": ...}`. Each request's result has a
//!   type here, such as [`Board`]; an error is a [`Failure`], with a [`Code`], a message and a hint at what to do
//!   next.
//! - Sessions, boards and items are named by an [`Id`]. A session's boards are its own: every request reaches only
//!   the boards of the session it names.
//! - Content travels inside the messages: text as text, an image's file as base64 ([`Bytes`]). The app never reads
//!   or writes a path that a client names. A board's answer describes its items rather than carrying them.
//! - A content travels once: `content_put` keeps it in the canvas's store, and an item names it from then on by its
//!   [`ContentHash`], which both sides compute alike, so a client can ask which of its contents the store lacks.
//! - A whole board goes up in one call: `board_apply` makes a board what a document says. A document with problems
//!   is refused with every problem found, each a [`Problem`] with its place. [`document_problems`] checks a
//!   document as a whole, for the canvas and the command line alike.
//! - A board changes in one call too: `board_patch` carries a list of small changes, each a [`Change`], applied in
//!   their order, together or not at all, as one revision; a patch with problems is refused so as well.
//! - A board holds named values, its [`State`]: each a [`StateValue`], a number, true or false, or text. Its
//!   document declares each name with its starting value, `state_get` and `state_set` read and set them, and they
//!   are kept on disk beside the board, never as revisions. [`state_problems`] checks a document's state, as
//!   [`document_problems`] checks the rest.
//! - Some items are controls the person operates, each a [`Control`]: a button, a toggle, a choice, a slider, a
//!   number or a text field. A control shows a value of its board's state and changes it, in the frame the person
//!   touches it, without the agent; the value it names must be one the state declares, of its type
//!   ([`control_problems`]).
//! - A board's layout ([`Node`]) arranges its items in rows and columns, pages of which one shows as a number of its
//!   state says, scrolling regions and layers; each `pages` node must turn on a number the state declares
//!   ([`page_problems`]).
//! - A board acts by itself, with no agent attached, from a fixed list of actions ([`Action`]): it sets, flips or
//!   steps values of its state, or sends its agent an event. A button's or another item's `do`, a key the document
//!   binds ([`Keys`]) and a value that changes ([`When`]) run them; each value they name must be one the state
//!   declares, of the type each needs ([`action_problems`]).
//! - A property of an item, or whether a layout's node shows, can follow the board's state through an [`Expression`],
//!   a JSON tree of a fixed list of operators with no loop: an item's `live` ([`Live`]). A `set` can set a value to
//!   one. The values an expression names must be ones the state declares, of the types its operators take, and it
//!   must give its property's type ([`live_problems`]); a board's expressions hold at most
//!   [`MAX_BOARD_EXPRESSION_NODES`] nodes together ([`board_expression_problem`]).
//! - An item can be marked, so that the person sees which one the agent means: `mark` frames it, as a live `mark`
//!   does while the board's state says so, and an image's `marks` are regions of it, in its pixels ([`Mark`]); a
//!   board's images have at most [`MAX_BOARD_MARKS`] marks together ([`board_marks_problem`]). A click on an image
//!   whose `do` runs gives the pixel it fell on to each `send` event its actions record, so that the agent hears
//!   which spot the person picked.
//! - A styled text is spans of words in colours, drawn as one wrapped flow, and a code view lines numbered in a
//!   monospaced font, with marked lines, and in a diff with lines added and removed ([`span`]): a [`Span`]'s colour is
//!   a name the canvas shades for its theme or `#rrggbb` ([`Color`]). The canvas knows no languages: the colours are
//!   the agent's. A styled text's item may have `links` ([`Links`]), lists of actions that a click on a span naming
//!   one runs in place of the item's `do`.
//! - A drawing is a 2D scene of shapes in its own units, in a view box the canvas scales ([`draw`]): lines, polylines,
//!   polygons, rectangles, circles, arcs, curves and text, in groups that move, turn and scale, each [`Shape`] with
//!   an optional id, which a click on it names in the `send` events the item's `do` records.
//! - A scene is a 3D view (canvas #22, [`scene`]): models the store holds, GLBs or glTFs named by their hashes and
//!   read as they are put ([`read_model`]), a glTF's files in the store too, named by their store names
//!   ([`ModelFile`]), placed in metres and seen through an orbit camera.
//! - A board holds notes beside it, never in a revision: remarks fixed to the board, to one of its items or to a pixel
//!   of an image item, each a [`Note`], by the person in the canvas's window or by the session's agent, which
//!   writes one with `note_add` and reads them all with `note_list` ([`NoteList`]). A note of the person's reaches the
//!   agent as a `note` event, and only the person removes it; `note_remove` removes one of the agent's.
//!   [`check_note`] checks a note's own shape, for the canvas and the command line alike.
//! - A board can hold a conversation (canvas #45): a `feed` item ([`Feed`]) shows its entries, oldest first, kept
//!   beside the board by the feed's id, never in a revision. The session's agent adds a line with `say`, whose spans
//!   [`check_say`] checks; the person writes one in the feed's own field, which no request fills, and each line of
//!   theirs reaches the session as a `chat` event.
//! - A session's agent says that it is at work, in a few words and for how long it expects to be, with `working`
//!   (canvas #79, [`Working`]): the line under the title of the session's boards says so until the session's next
//!   change, or until twice that time has passed. It is the agent's own line, which [`check_working`] checks: no
//!   event, no revision, and kept in memory only.
//! - A canvas started for tests takes input in the person's place, `stand_in`, each a [`Step`]: a click, a drag, text
//!   typed, a key, a turn of the mouse wheel, a note written or a chat line sent. No other canvas takes it.
//! - An [`Event`] is something that happened on a board that its session's agent should hear about, such as a
//!   button pressed, numbered in the session's log, with what set it off ([`By`]). `events` reads the log a page at
//!   a time ([`EventPage`]), and waits for the next event when there is none. `watch` keeps its connection open
//!   ([`Watching`]) and sends each event of the session as a line of its own, in the frame it happens. Events
//!   serialize and never deserialize, so no request can carry one, and no client can make one up.
//! - The socket is at [`socket_path`], and the canvas that listens there holds the lock at [`lock_path`] while it
//!   runs, with its process id written in it ([`lock_holder`]).
//! - A snapshot can draw a board at moments of its clocks and with values of its state, without moving the board the
//!   person sees, several side by side in a strip (canvas #51, [`moment`]): each a [`Moment`], which
//!   [`check_moments`] and [`check_moments_on`] check.
//! - A `sound` item plays a WAV or an OGG Vorbis from the store, or a tone the canvas makes, with a button the person
//!   presses (canvas #30, [`sound`]); a `sound` action plays and stops one, and `{"sounding": "<item>"}` says whether
//!   it plays. Nothing sounds on a board before the person allows it there, by their own press. A chime is a short
//!   sound the canvas makes of its own as an agent's request asks for the person, off until the person turns it on
//!   (canvas #31, [`ChimeKind`]).
//! - [`describe`] says what each kind of item shows, its fields and its limits, for a client to learn them from:
//!   `canvas kinds` prints it.

pub mod action;
mod answer;
mod bytes;
pub mod clock;
pub mod control;
pub mod describe;
mod document;
pub mod draw;
mod event;
pub mod expression;
mod feed;
pub mod grown;
mod hash;
mod id;
mod item;
mod layout;
mod line;
pub mod moment;
mod note;
mod patch;
mod place;
mod reply;
mod request;
pub mod scene;
pub mod sound;
pub mod span;
mod stand_in;
mod state;
pub mod track;

pub use action::{Action, Keys, SetTo, When, action_problems, doing_problems};
pub use answer::{Answer, Code, Failure, Problem};
pub use bytes::Bytes;
pub use clock::{
    Clock, ClockNow, Clocks, Cue, CueAt, Transport, clock_problems, clock_use_problems,
};
pub use control::{Control, Shows, TransportControl, control_problems, synth_shows};
pub use document::document_problems;
pub use draw::{Drawing, Geometry, Shape, read_draw};
pub use event::{By, Event, EventKind, HandedHow, HandedWhat, Point};
pub use expression::{
    Count, Expression, Function, Live, Operator, board_expression_problem, live_problems,
};
pub use feed::{Feed, check_chat_line, check_say};
pub use hash::{ContentHash, ContentHasher, HashError};
pub use id::{Id, IdError};
pub use item::{
    Cell, Content, HeldContent, HeldItem, ImageFormat, Item, KINDS_WITH_DO, Kind, Links, Lists,
    Mark, SharedCells, StoredTable, board_marks_problem, check_label, check_marks,
    check_marks_kind, content_cap_failure, past_board_marks, read_table,
};
pub use layout::{Node, Part, page_failure, page_problems};
pub use line::read_line;
pub use moment::{MAX_BAND_CHARS, MAX_MOMENTS, Moment, check_moments, check_moments_on};
pub use note::{Note, NotePlace, check_note};
pub use patch::{Change, ItemSet, check_layouts_len};
pub use place::{MAX_SOCKET_PATH_BYTES, data_dir, lock_holder, lock_path, socket_path, state_dir};
pub use reply::{
    Board, BoardApplied, BoardCreated, BoardList, BoardPatched, BoardRemoved, BoardShown,
    BoardSound, BoardSummary, ChimeStatus, ClockRead, CollectorPass, ContentGot, ContentKept,
    ContentLacking, ContentPartKept, ContentRead, Cut, EventPage, Front, HeldBack, ItemCut,
    ItemRemoved, ItemWritten, LayoutWritten, Listening, LookTaken, Looked, NoteAdded, NoteList,
    NoteRemoved, Said, Seen, SnapshotFrame, SnapshotSaved, SnapshotTaken, SoundDevice,
    SoundSettings, SoundStatus, StateRead, StateWritten, Status, StoreStatus, Watching,
    WindowStatus, Working, WorkingSet,
};
pub use request::{Call, Request, Size, check_working, read_call, search_words};
pub use scene::{
    CameraAt, CameraField, CameraValue, Ground, GroundDisc, LightKind, ModelFacts, ModelFile,
    ModelFiles, ModelFormat, ModelLights, ModelLightsWith, NodeAnimation, NodeGeometry, Scene,
    SceneCamera, SceneNode, board_costs_past, board_decoded_failure, board_scenes_failure,
    board_scenes_problem, check_model_size, no_files, read_model,
};
pub use sound::{
    ChimeKind, Sound, SoundFacts, SoundFormat, SoundSource, SoundTransport, Synth, SynthAt, Tone,
    ToneShape, read_sound, sound_use_problems,
};
pub use span::{
    CodeLine, CodeMark, CodeView, Color, ColorName, LineChange, LineWords, Span, check_span_links,
    check_styled, read_code, read_styled, span_links,
};
pub use stand_in::Step;
pub use state::{
    State, StateType, StateValue, check_state_change, check_state_len, state_problems,
};
pub use track::{Ease, SceneOf, Track, Transition, track_problems};

/// The protocol version. The app compares it on every request and refuses a client that speaks another, with a
/// hint; the command line compares it with what `status` reports. `status` and `stop` are answered whatever the
/// version, so a command line from another build can always see and stop a running canvas.
pub const PROTOCOL_VERSION: u32 = 1;

/// The most bytes one piece of content may hold when it travels in one call: the bytes of a `content_put`, of one
/// part of a `content_part`, and an item's content carried inline, such as an image's file, a text, a table written as
/// JSON. A text, a Markdown source, a table, a styled text, a code view and a drawing hold no more in the store
/// either, as their caps of cells, spans, lines and points bind well before it and their JSON costs many times its
/// size as it is read; and neither does a model's JSON, a `.gltf` or a GLB's JSON chunk. Past it, a put is refused
/// with [`Code::TooLarge`]. A snapshot's PNG is held to it too, as it travels in its answer.
pub const MAX_CONTENT_BYTES: usize = 16 * 1024 * 1024;

/// The most bytes a content put in parts may hold (canvas #60): a picture's file, a sound's, a model's (a GLB or a
/// `.gltf`) and a file beside a glTF, sent with `content_part` in parts of at most [`MAX_CONTENT_BYTES`] each. Each of
/// those kinds may hold up to it in the store, and is checked as its kind is; the rest keep to
/// [`MAX_CONTENT_BYTES`]. Past it, a put is refused with [`Code::TooLarge`].
pub const MAX_PARTED_BYTES: u64 = 256 * 1024 * 1024;

/// The most contents the canvas puts in parts at once, each reserving its whole size in the store until it ends or is
/// dropped: a fifth put's first part is refused with [`Code::TooLarge`], so that clients that start puts and never end
/// them cannot hold the store's room.
pub const MAX_OPEN_PUTS: usize = 4;

/// How long a put in parts waits for its next part, in seconds. A put whose client sent no part for that long is
/// dropped, with the bytes it holds and the room it reserves, at the next put of any kind: a `content_put`, a part of
/// any `content_part`, or a content an `item_put`, a `board_apply` or a `board_patch` carries. A client that keeps
/// sending parts keeps its put, however slowly it sends.
pub const MAX_PART_IDLE_SECS: u64 = 600;

/// The widest and the tallest image the canvas shows, in pixels. Past it, a put is refused with [`Code::TooLarge`].
pub const MAX_IMAGE_SIDE: u32 = 16_384;

/// The most pixels an image the canvas shows may have, so that a small file cannot unpack into more memory than a
/// photograph's. Past it, a put is refused with [`Code::TooLarge`].
pub const MAX_IMAGE_PIXELS: u64 = 50_000_000;

/// The most bytes the canvas's store keeps in all: every content its boards show, and every content put for them,
/// each kept once, and the whole size of each put in parts under way. Sixty-four contents of [`MAX_PARTED_BYTES`]
/// (owner, canvas #60): nothing is collected yet, so a store of 2 GiB would be full after some eight large models.
/// Past it, a put of new content is refused with [`Code::StoreFull`].
pub const MAX_STORE_BYTES: u64 = 16 * 1024 * 1024 * 1024;

/// The longest call line the canvas reads: an `item_put`, a `content_put`, a `content_part`, a `board_apply` or a
/// `board_patch` carrying an image or a part at [`MAX_CONTENT_BYTES`] in base64, with a mebibyte to spare for the rest of it, or a
/// `state_set` of as long a line. An answer has no cap of its own: a board's answer describes its items, a snapshot's
/// PNG keeps to [`MAX_CONTENT_BYTES`], a board's state to [`MAX_STATE_NAMES`] values of [`MAX_STATE_BYTES`] of
/// text, and a `note_list` to [`MAX_NOTES`] notes of [`MAX_NOTE_BYTES`] each, some 5 MB written with every byte
/// escaped. A client reads an answer's line up to this cap.
pub const MAX_LINE_BYTES: usize = MAX_CONTENT_BYTES.div_ceil(3) * 4 + 1024 * 1024;

/// The longest line of any call but `item_put`, `content_put`, `content_part`, `board_apply`, `board_patch` and
/// `state_set`, which alone carry content or long values ([`Request::carries_content`]); the most a `board_apply`'s
/// layout may hold ([`Node::check_text_len`]), and the layouts of a `board_patch` together ([`check_layouts_len`]). A
/// tighter cap for the rest keeps what reading a call may cost small.
pub const MAX_SMALL_LINE_BYTES: usize = 1024 * 1024;

/// The most columns a table may have.
pub const MAX_TABLE_COLUMNS: usize = 1_000;

/// The most cells a table may hold, each row counting as one cell more, so that a flood of empty rows costs what
/// it takes to read. Reading stops where a table passes it.
pub const MAX_TABLE_CELLS: usize = 250_000;

/// The most spans a styled text holds, and a code view's lines together, a line given as a string or as no spans
/// counting as one; and the most the styled texts and code views of one `board_apply` or `board_patch` hold together
/// in the call, as [`MAX_TABLE_CELLS`] holds its tables'. Reading stops where a content passes it, with
/// [`Code::TooLarge`].
pub const MAX_SPANS: usize = 250_000;

/// The most lines a code view holds ([`CodeView`]). Reading stops where one passes it, with [`Code::TooLarge`].
pub const MAX_CODE_LINES: usize = 20_000;

/// The most shapes a drawing holds ([`Drawing`]), its groups and what they hold counted. Reading stops where one
/// passes it, with [`Code::TooLarge`].
pub const MAX_DRAW_SHAPES: usize = 10_000;

/// The most points one shape of a drawing gives: a polyline's, a polygon's or a curve's ([`Shape::points`]). Past it,
/// the drawing is refused with [`Code::TooLarge`], at the shape.
pub const MAX_SHAPE_POINTS: usize = 4_096;

/// The most points a drawing's shapes give together ([`Shape::points`]). Reading stops where one passes it, with
/// [`Code::TooLarge`].
pub const MAX_DRAW_POINTS: usize = 100_000;

/// The most bytes of an item's title, its caption, an image's words (`alt`), or a board's title: words read at a
/// glance, which every revision of the board keeps. Past it, a put or a `board_new` is refused with
/// [`Code::TooLarge`].
pub const MAX_LABEL_BYTES: usize = 4_096;

/// The most regions one image's `marks` holds ([`Mark`]), each drawn over the image whenever it is in sight, with
/// its words, which keep to [`MAX_LABEL_BYTES`]; and the most marks of lines a code view holds ([`CodeMark`]). Past
/// it, the document, the put or the patch is refused with [`Code::TooLarge`].
pub const MAX_MARKS: usize = 100;

/// The most regions a board's images mark together: the `marks` of all its items, each image's at most
/// [`MAX_MARKS`], so that drawing a board's marks costs little whatever its images. Past it, the document, the put or
/// the patch is refused with [`Code::TooLarge`], at the item that takes them past it ([`board_marks_problem`]); a
/// change that brings no marks is not, so that a board can always have marks taken away.
pub const MAX_BOARD_MARKS: usize = 1_000;

/// The most items one board holds, as every revision keeps them all. Past it, a put of a new item is refused with
/// [`Code::TooLarge`]; one that replaces an item is not.
pub const MAX_BOARD_ITEMS: usize = 1_000;

/// The most nodes a board's layout has, its rows, its columns and its items counted together: room for every item
/// of a full board in rows and columns of its own, while the window lays out a layout in every frame. Past it,
/// `layout_set` is refused with [`Code::TooLarge`].
pub const MAX_LAYOUT_NODES: usize = 4_096;

/// The deepest a board's layout goes: its nodes from the outermost to an item, both counted, so that rows and
/// columns inside one another fit any call that carries the layout, whose JSON readers stop at a depth. Past it,
/// `layout_set` is refused with [`Code::BadLayout`].
pub const MAX_LAYOUT_DEPTH: usize = 32;

/// The most changes one `board_patch` carries: as many as a board holds items, so that one patch can put or remove
/// each of them, while a whole board in one call is a `board_apply`. Reading stops where a patch passes it, with
/// [`Code::TooLarge`].
pub const MAX_PATCH_CHANGES: usize = 1_000;

/// The most names a board's state holds, each with its value: as many as a board holds items. A document, a patch's
/// `state` change or a `state_set` of more is refused with [`Code::TooLarge`], and reading stops where one passes it.
pub const MAX_STATE_NAMES: usize = 1_000;

/// The most bytes of a text in a board's state, as a document's starting value or as a value set: a setting such
/// as a key or a name, which the canvas writes to disk with the board's other values whenever one of them changes.
/// Past it, the document or the `state_set` is refused with [`Code::TooLarge`].
pub const MAX_STATE_TEXT_BYTES: usize = 65_536;

/// The most bytes of text a board's state holds together, the UTF-8 of its text values added up, numbers and true or
/// false not counted: once for the starting values its document declares, which every revision keeps, and once for
/// its values now, which every `board_get` of the state and every write of them carry. Past it, the document, the
/// patch or the `state_set` is refused with [`Code::TooLarge`].
pub const MAX_STATE_BYTES: usize = 1_048_576;

/// The most actions one list holds: an item's `do`, a key's actions, or a `when`'s. A document or a put of more is
/// refused with [`Code::TooLarge`].
pub const MAX_ACTIONS: usize = 32;

/// The most links one styled text's item has ([`Links`]), each a list of actions that a click on a span naming it
/// runs. Past it, the document or the put is refused with [`Code::TooLarge`].
pub const MAX_LINKS: usize = 100;

/// The most keys one board's document binds ([`Keys`]). Past it, the document is refused with [`Code::TooLarge`].
pub const MAX_KEYS: usize = 100;

/// The most `when`s one board's document has ([`When`]). Past it, the document is refused with [`Code::TooLarge`].
pub const MAX_WHENS: usize = 100;

/// The most values one action names: the values a `set` sets, or those a `send` carries. Past it, the document or the
/// put is refused with [`Code::TooLarge`].
pub const MAX_ACTION_NAMES: usize = 32;

/// The most actions one trigger runs: a press, a click, a key, a field's send, a stand-in's step or an agent's
/// `state_set`, with the `when`s it sets off. Past it, the rest of the trigger's actions do not run, and the canvas's
/// log says which board and trigger met which cap.
pub const MAX_TRIGGER_ACTIONS: usize = 256;

/// The most `send` events one trigger records, as for [`MAX_TRIGGER_ACTIONS`]: so that no trigger floods the session's
/// events, which keep its newest [`MAX_EVENTS_KEPT`]. Past it, the rest of the trigger's actions do not run.
pub const MAX_TRIGGER_SENDS: usize = 8;

/// The most bytes of JSON the values of one trigger's `send` events carry together, as for [`MAX_TRIGGER_SENDS`].
/// Past it, the `send` that would pass it is not recorded, and the rest of the trigger's actions do not run.
pub const MAX_TRIGGER_SEND_BYTES: usize = 1024 * 1024;

/// The most nodes one expression has ([`Expression`]): its operators, its literals and the values it names, counted
/// together. Past it, the document or the patch is refused with [`Code::TooLarge`].
pub const MAX_EXPRESSION_NODES: usize = 256;

/// The deepest one expression goes ([`Expression`]): its nodes from its operator down to a literal or a value, both
/// counted, so that evaluating it as a board is drawn costs little. Past it, the document or the patch is refused with
/// [`Code::TooLarge`].
pub const MAX_EXPRESSION_DEPTH: usize = 16;

/// The most nodes a board's expressions have together ([`board_expression_problem`]): those of its items' and its
/// layout's live properties and those its actions' `set`s set values to, in its items' `do`, its keys and its whens;
/// as many as its layout's nodes, so that evaluating them all as a board is drawn costs little. Past it, the document
/// or the patch is refused with [`Code::TooLarge`], at the expression that takes them past it.
pub const MAX_BOARD_EXPRESSION_NODES: usize = 4_096;

/// The most clocks one board's document declares ([`Clocks`]). Past it, the document is refused with
/// [`Code::TooLarge`], at `clocks`.
pub const MAX_CLOCKS: usize = 16;

/// The most sounds that play at once in the canvas, its boards together (canvas #30): a sound that starts past it
/// stops the one that started first, so that a board cannot pile up sounds the person cannot stop.
pub const MAX_SOUNDS: usize = 32;

/// The longest a sound's file plays once, in seconds: a day (canvas #30). A file whose header says it plays longer is
/// refused as it is put, [`Code::BadContent`], as one whose header does not read is ([`read_sound`]).
pub const MAX_SOUND_SECS: u32 = 86_400;

/// The most cues one clock has ([`Cue`]). Past it, the document is refused with [`Code::TooLarge`], at the clock's
/// `cues`.
pub const MAX_CUES: usize = 256;

/// The most cues one running clock runs in one frame of the canvas, drawn or not: those it passed since the frame
/// before, in their order, when frames came late or not at all. The rest are passed over, and the canvas's log says
/// how many.
pub const MAX_CUES_A_FRAME: usize = 32;

/// The most bytes of a note's text ([`Note`]): a remark, as the person writes one in the one line of the window's
/// panel of notes, which takes at most 1,000 characters, or as an agent writes one with `note_add`. Past it,
/// `note_add` is refused with [`Code::TooLarge`]; a text that is blank, with [`Code::BadContent`] ([`check_note`]).
pub const MAX_NOTE_BYTES: usize = 4_096;

/// The most notes one board holds, the person's and the agents' together ([`Note`]). Past it, `note_add` is refused
/// with [`Code::TooLarge`], and the window's field for a note is disabled until a note is removed.
pub const MAX_NOTES: usize = 200;

/// The most entries one feed keeps ([`Feed`]), the agent's and the person's together: a new one past it takes the
/// place of the oldest, which goes.
pub const MAX_FEED_ENTRIES: usize = 1_000;

/// The most bytes of entries one board keeps over all its feeds together, each entry counted as the JSON the canvas
/// keeps it in: past it, the board's oldest entries go, by when they were written, whichever feed holds them, as past
/// [`MAX_FEED_ENTRIES`] of one feed. So that the file a board's entries are kept in, which each entry writes anew,
/// stays small whatever the lines are.
pub const MAX_FEEDS_BYTES: usize = 2 * 1024 * 1024;

/// The most spans one `say` carries ([`check_say`]). Past it, the `say` is refused with [`Code::TooLarge`].
pub const MAX_SAY_SPANS: usize = 1_000;

/// The most bytes of words one `say` carries, its spans' `text` together ([`check_say`]). Past it, the `say` is
/// refused with [`Code::TooLarge`].
pub const MAX_SAY_BYTES: usize = 16 * 1024;

/// The most bytes of the words a `board_list` searches for (canvas #34, [`search_words`]). Past it, the call is
/// refused with [`Code::TooLarge`].
pub const MAX_SEARCH_BYTES: usize = 1_024;

/// The most bytes of the words of a `working` line (canvas #79, [`check_working`]): a few words, read at a glance on
/// the line under a board's title. Past it, the call is refused with [`Code::TooLarge`].
pub const MAX_WORKING_BYTES: usize = 160;

/// The longest an agent says it expects to work, the `secs` of a `working` call, in seconds (canvas #79,
/// [`check_working`]): an hour. An agent that works for longer says so again.
pub const MAX_WORKING_SECS: u32 = 3_600;

/// How long an agent that gives a `working` call no `secs` expects to work, in seconds (canvas #79).
pub const DEFAULT_WORKING_SECS: u32 = 60;

/// The most bytes of a line the person writes in a feed's field, which takes no more ([`check_chat_line`]); a
/// stand-in's `chat` step of more is refused with [`Code::TooLarge`].
pub const MAX_CHAT_LINE_BYTES: usize = 4_096;

/// The longest an `events` request waits for something to happen, in seconds: under the two minutes after which an
/// agent harness typically gives up on a command.
pub const MAX_WAIT_SECS: u32 = 110;

/// The most events the canvas keeps of a session: its newest. An older one goes as a newer one comes, and an `events`
/// page counts in `dropped` those after its `since` that went unread.
pub const MAX_EVENTS_KEPT: usize = 10_000;

/// The most bytes of events the canvas keeps of a session, as its log on disk writes them, one JSON line each: its
/// newest, as for [`MAX_EVENTS_KEPT`].
pub const MAX_EVENTS_KEPT_BYTES: usize = 8 * 1024 * 1024;

/// The most events one `events` page holds; `next` says where the next page starts.
pub const MAX_EVENTS_PAGE: usize = 1_000;

/// The most bytes of JSON the events of one `events` page hold together, as [`MAX_EVENTS_PAGE`] holds their count.
pub const MAX_EVENTS_PAGE_BYTES: usize = 1024 * 1024;

/// The most events the canvas holds for a `watch` that its connection has not sent yet, as the watcher reads more
/// slowly than they come: one more, and the watcher has fallen behind, and its watch ends with [`Code::FellBehind`],
/// so that a reader that stopped reading never holds up the canvas, nor fills its memory.
pub const MAX_WATCH_QUEUE: usize = 1_000;

/// The most `watch`es the canvas keeps open at once, of every session: each holds a connection and two threads. A
/// watch past it is refused with [`Code::TooLarge`], once the watches whose readers have gone are dropped.
pub const MAX_WATCHES: usize = 64;

/// The longest the canvas takes to answer a call, in seconds, after the wait of an `events` call
/// ([`Request::answer_within`]): it answers in its next frame, and past this it answers with [`Code::Internal`] that
/// it did not. A client waits a little longer, so that the canvas's answer, which says what took too long, comes
/// first.
pub const MAX_ANSWER_SECS: u32 = 30;
