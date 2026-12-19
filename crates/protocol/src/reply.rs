//! Results: what each request answers when it works, as the `result` of a done [`Answer`](crate::Answer).

use serde::{Deserialize, Serialize};

use std::collections::BTreeMap;

use crate::{
    Bytes, ClockNow, Clocks, ContentHash, Event, HeldItem, Id, Keys, Node, Note, State, Track,
    Transition, When,
};

/// What `status` answers. `app` and `protocol` keep their names and meanings in every version, since `status` is
/// answered whatever the version. The other fields may change in a later version: they read as 0 when a canvas
/// leaves them out, and fields a canvas adds are passed over.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Status {
    /// The canvas app's version.
    pub app: String,
    /// The protocol version the canvas speaks.
    pub protocol: u32,
    /// How long the canvas has been running, in seconds.
    #[serde(default)]
    pub uptime_secs: u64,
    /// How many sessions have boards on the canvas.
    #[serde(default)]
    pub sessions: u32,
    /// How many boards the canvas holds.
    #[serde(default)]
    pub boards: u32,
    /// How many `watch` connections are open, of every session: each follows its session's events as they come.
    #[serde(default)]
    pub watchers: u32,
    /// The canvas's process id, for a person who has to end a canvas that no longer answers.
    #[serde(default)]
    pub pid: u32,
    /// Since 0.1.0: how each session whose event log the canvas holds listens, and what its agent was given, ordered by
    /// session; empty for a canvas that holds none, and when a canvas leaves it out.
    #[serde(default)]
    pub listening: Vec<Listening>,
    /// Since 0.1.0: what the canvas's window knows of its person (canvas #21), for an agent to judge whether a board
    /// will be seen now; null when the canvas runs without a window, and when a canvas leaves it out.
    #[serde(default)]
    pub window: Option<WindowStatus>,
    /// Since 0.1.0 (canvas #30): the canvas's sound, whether its device is open and what its settings allow; null
    /// when a canvas leaves it out.
    #[serde(default)]
    pub sound: Option<SoundStatus>,
    /// Since 0.1.0 (canvas #74): the format of the files the canvas writes on disk, the newest it reads; 0 when a
    /// canvas leaves it out.
    #[serde(default)]
    pub format: u32,
    /// Since 0.1.0 (canvas #74): the boards the canvas holds back, as a file of each is of a format newer than it
    /// reads, which a newer build wrote: each stays on disk as it is, and no board is made anew under its id. Left out
    /// when there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_back: Vec<HeldBack>,
    /// Since 0.1.0 (canvas #33): the canvas's store of contents, how full it is, and what its collector did last; null
    /// when a canvas leaves it out.
    #[serde(default)]
    pub store: Option<StoreStatus>,
}

/// The canvas's store of contents, as `status` reports it in `store` (canvas #33).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoreStatus {
    /// How many bytes its contents take.
    pub bytes: u64,
    /// The most they may take.
    pub cap: u64,
    /// What the collector's last pass did; null before its first, which runs a while after the canvas starts.
    #[serde(default)]
    pub collected: Option<CollectorPass>,
}

/// What a pass of the collector did (canvas #33): it deletes the revisions a board keeps no more, and then the contents
/// that no file of the boards names and that nobody used for a while.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CollectorPass {
    /// When it ended, in seconds since the Unix epoch.
    pub at: f64,
    /// How many revisions it deleted.
    pub revisions: u64,
    /// How many contents it deleted.
    pub contents: u64,
    /// How many bytes those contents took.
    pub bytes: u64,
    /// The files that kept it from deleting any content, each its path and why: a revision that does not read, a
    /// file of a format newer than the canvas reads, or one that cannot be read at all. Left out when none did.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_up: Vec<String>,
}

/// A board the canvas holds back (canvas #74), as `status` reports it in `held_back`: a file of the board is of a
/// format newer than the canvas reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldBack {
    /// The board's session.
    pub session: Id,
    /// The board.
    pub board: Id,
    /// The file of a newer format, by its name in the board's directory, such as `7.json` for a revision or
    /// `state.json` for the values of its state.
    pub file: String,
    /// The format that file is of.
    pub format: u32,
}

/// The canvas's sound, as `status` reports it in `sound` (canvas #30).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundStatus {
    /// The sound device: `closed` while nothing has played for a minute, or nothing since the canvas started;
    /// `open` while it is open; `silent` for a canvas started for tests, which opens no device and keeps each
    /// sound's time in silence; `failed` when the last try to open it failed, which the next play tries again.
    pub device: SoundDevice,
    /// What the settings file allows: `allowed`, sound on every board, or `board by board`, each board once the person
    /// allows it there.
    pub settings: SoundSettings,
    /// Since 0.1.0 (canvas #31): the chimes, which kinds are on and how many played or were passed over; null when a
    /// canvas leaves it out.
    #[serde(default)]
    pub chimes: Option<ChimeStatus>,
}

/// The canvas's chimes (canvas #31), as `status` reports them in `sound`'s `chimes`: short sounds the canvas makes of
/// its own as an agent's request asks for the person ([`ChimeKind`](crate::ChimeKind)).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChimeStatus {
    /// The names of the kinds the person turned on, in the order of [`ChimeKind::ALL`](crate::ChimeKind::ALL); none
    /// until they do. Names rather than [`ChimeKind`](crate::ChimeKind)s, so that a kind a newer canvas has reads
    /// here as its name: [`ChimeKind::named`](crate::ChimeKind::named) gives the kinds this build knows.
    pub on: Vec<String>,
    /// How many chimes played since the canvas started, set off by agents' requests.
    pub played: u64,
    /// How many chimes of a kind turned on were passed over since the canvas started, not played then or later: as the
    /// person typed in the canvas, as the board was in front of the window that had the focus, as a chime had played
    /// less than two seconds before, or as another chime of the same frame played in its place.
    pub passed_over: u64,
}

/// The state of the canvas's sound device ([`SoundStatus`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundDevice {
    /// Not open.
    Closed,
    /// Open.
    Open,
    /// No device: a canvas started for tests keeps each sound's time in silence.
    Silent,
    /// The last try to open it failed.
    Failed,
}

/// What the canvas's settings file allows of sound ([`SoundStatus`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SoundSettings {
    /// Sound on every board: the file says `{"sound": "allowed"}`.
    #[serde(rename = "allowed")]
    Allowed,
    /// Sound on a board once the person allows it there.
    #[serde(rename = "board by board")]
    BoardByBoard,
}

/// Whether a board may sound, and which of its sound items play, as `board_get` reports it in `sound` (canvas #30).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardSound {
    /// Whether the board may sound: the person allowed it there since the canvas started, or the settings file allows
    /// every board.
    pub allowed: bool,
    /// The board's sound items that play now, in the order they started.
    pub sounding: Vec<Id>,
}

/// What the canvas's window knows of whether its person is there, as `status` reports it in `window` (canvas #21):
/// where its keyboard focus is, whether the person can see it, when they last used it, and the board in front. Only
/// the window's own input is read, nothing outside the canvas, and none of it is kept on disk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowStatus {
    /// Whether the window has the keyboard focus, where the person's keys go. The desktop may give it to the window
    /// once, when it opens, with nobody there: while `last_input` is null, it says nothing of the person.
    #[serde(default)]
    pub focused: bool,
    /// Whether the person can see the window, as far as the canvas can tell: false while the windowing system says
    /// it is fully covered, whatever has the focus or the pointer; else true while it has the keyboard focus or the
    /// pointer is over it; else null, as Wayland tells a window neither that it is covered nor that it is minimized.
    #[serde(default)]
    pub visible: Option<bool>,
    /// When the person last used the window: a key or a mouse button pressed, the wheel turned, a touch, a touchpad
    /// gesture, text from an input method, or the pointer moved over it; in seconds since the Unix epoch, to the
    /// millisecond; null when not since the canvas started.
    #[serde(default)]
    pub last_input: Option<f64>,
    /// The board in front: the one the window shows; null while there is none.
    #[serde(default)]
    pub front: Option<Front>,
    /// Since 0.1.0 (canvas #52): the board the full view shows, which hides the tab bar and fills the window with
    /// it; null while the window shows its tabs, and when a canvas leaves it out.
    #[serde(default)]
    pub full: Option<Front>,
}

/// The board in front of the window, as [`WindowStatus`] names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Front {
    /// The session the board belongs to.
    pub session: Id,
    /// The board's id in its session.
    pub board: Id,
}

/// How one session listens, as `status` reports it in `listening` (canvas #46). A session listens while a watch of it
/// is open, while an `events` call of it waits, and for 10 seconds after it last looked: after the answer of an
/// `events` call of it was written to its connection, after a watch of it wrote lines, and after a watch of it ended.
/// A call or a watch whose client has gone counts no more. An event is given to the agent, and so read, once its line
/// was written to the agent's connection: the canvas knows no more than that it reached the socket's buffer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Listening {
    /// The session.
    pub session: Id,
    /// How many `watch` connections of it are open.
    #[serde(default)]
    pub watches: u32,
    /// How many `events` calls of it wait for its next event.
    #[serde(default)]
    pub waiting: u32,
    /// The number of the newest event the canvas gave its agent, written in an `events` page that was not a peek, or
    /// as a watch's line; 0 for none.
    #[serde(default)]
    pub read: u64,
    /// The number of its log's newest event; 0 before the first.
    #[serde(default)]
    pub newest: u64,
    /// When it last looked: its last `events` answer written, the last lines a watch of it wrote, or a watch of it
    /// that ended; in seconds since the Unix epoch, to the millisecond; null when it has not since the canvas started.
    #[serde(default)]
    pub looked: Option<f64>,
    /// Since 0.1.0 (canvas #79): the session's line that its agent is at work, while it stands; left out when the
    /// session has none, and when a canvas leaves it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working: Option<Working>,
}

/// A session's line that its agent is at work (canvas #79), as `working` answers it and `status` reports it in
/// `listening`: what the agent said, when, and for how long it expects to work. The line under the title of each of
/// the session's boards says it, until the session's next change, a `working` call that replaces it or takes it back,
/// or `until`, whichever comes first. The canvas knows no more than that the agent said so.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Working {
    /// What the agent works on, in its own words.
    pub words: String,
    /// When the agent said so, in seconds since the Unix epoch, to the millisecond.
    #[serde(default)]
    pub since: f64,
    /// How long the agent expects to work from then, in seconds.
    #[serde(default)]
    pub secs: u32,
    /// When the line goes by itself, in seconds since the Unix epoch, to the millisecond: once twice `secs` have
    /// passed since `since`.
    #[serde(default)]
    pub until: f64,
}

/// What `working` answers (canvas #79): the session's line as it stands after the call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkingSet {
    /// The line, or null once it is taken back.
    #[serde(default)]
    pub working: Option<Working>,
}

/// What `board_new` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardCreated {
    /// The board.
    pub board: Id,
    /// Its revision now.
    pub revision: u64,
    /// Whether the board is new; false when the session had it already and it took the new title.
    pub created: bool,
}

/// What `board_apply` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardApplied {
    /// The board.
    pub board: Id,
    /// Its revision now: 1 for a board the document made, one more when it changed one, and the revision as it was
    /// when nothing changed.
    pub revision: u64,
    /// Whether the document made the board, which the session did not have.
    pub created: bool,
    /// Whether the document changed the board, and so made a revision: false when the board was already what it
    /// says.
    pub changed: bool,
    /// Since 0.1.0 (canvas #82): the items of the document whose content is longer than an item shows, each with
    /// what it leaves out ([`ItemCut`]), when the document changed the board. Left out when none is, and by a
    /// canvas from before it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cut: Vec<ItemCut>,
}

/// What `board_patch` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardPatched {
    /// The board.
    pub board: Id,
    /// Its revision now: one more when the patch changed it, and the revision as it was when nothing changed.
    pub revision: u64,
    /// Whether the patch changed the board, and so made a revision: false when its changes left the board as it
    /// was.
    pub changed: bool,
    /// Since 0.1.0 (canvas #82): the items the patch put whose content is longer than an item shows, each with what
    /// it leaves out ([`ItemCut`]), when the patch changed the board. Left out when none is, and by a canvas from
    /// before it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cut: Vec<ItemCut>,
}

/// What `board_list` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardList {
    /// The boards, in the order their tabs stand.
    pub boards: Vec<BoardSummary>,
}

/// One board in a [`BoardList`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardSummary {
    /// The board's id in its session.
    pub board: Id,
    /// The session the board belongs to.
    pub session: Id,
    /// The title on its tab.
    pub title: String,
    /// Its latest revision.
    pub revision: u64,
    /// How many items it holds.
    pub items: u32,
    /// Since 0.1.0 (canvas #33): whether the person pinned it, so that it is never archived for being left unused.
    /// Left out when not.
    #[serde(default, skip_serializing_if = "is_false")]
    pub pinned: bool,
    /// Since 0.1.0 (canvas #33): whether it is archived: kept, with no tab in the window, until the person brings it
    /// back or an agent's `board_show` does. Left out when not.
    #[serde(default, skip_serializing_if = "is_false")]
    pub archived: bool,
}

/// Whether `value` is false, for a field left out when it is.
fn is_false(value: &bool) -> bool {
    !*value
}

/// What `board_get` answers: a board at one revision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Board {
    /// The board's id in its session.
    pub board: Id,
    /// The session the board belongs to.
    pub session: Id,
    /// The title on its tab.
    pub title: String,
    /// The revision this is.
    pub revision: u64,
    /// Its layout; `null` for the default, one column.
    #[serde(default)]
    pub layout: Option<Node>,
    /// Its items, in the order they were put.
    pub items: Vec<HeldItem>,
    /// The names of its state that its document declares at this revision, each with its starting value as declared,
    /// not the value it has now, which `state_get` reads; left out when it declares none.
    #[serde(default, skip_serializing_if = "State::is_empty")]
    pub state: State,
    /// The keys its document binds at this revision, each with its actions; left out when it binds none.
    #[serde(default, skip_serializing_if = "Keys::is_empty")]
    pub keys: Keys,
    /// The values its document follows at this revision, each with its actions; left out when it follows none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub when: Vec<When>,
    /// Since 0.1.0 (canvas #49): the clocks its document declares at this revision, each with its tempo, its loop and
    /// its cues; left out when it declares none. Whether each runs, and where it stands, `state_get` reads.
    #[serde(default, skip_serializing_if = "Clocks::is_empty")]
    pub clocks: Clocks,
    /// Since 0.1.0 (canvas #50): the tracks its document gives at this revision; left out when it gives none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracks: Vec<Track>,
    /// Since 0.1.0 (canvas #50): the transitions its document gives at this revision; left out when it gives none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transitions: Vec<Transition>,
    /// Since 0.1.0 (canvas #30): whether the board may sound and which of its sound items play now; left out for a
    /// board that holds no sound item at this revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<BoardSound>,
}

/// What `board_remove` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardRemoved {
    /// The board.
    pub board: Id,
    /// Whether there was a board to remove.
    pub removed: bool,
}

/// What `board_show` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardShown {
    /// The board whose tab is now in front.
    pub board: Id,
    /// Since 0.1.0 (canvas #52): whether the window shows it in the full view now, as the call left the view; false
    /// when a canvas leaves it out.
    #[serde(default)]
    pub full: bool,
}

/// What `item_put` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemWritten {
    /// The board.
    pub board: Id,
    /// The item.
    pub item: Id,
    /// The board's revision now.
    pub revision: u64,
    /// Whether an item of that id was there before, and is replaced.
    pub replaced: bool,
    /// Since 0.1.0 (canvas #82): the item, when its content is longer than an item shows, with what it leaves out
    /// ([`ItemCut`]). Left out when it shows its content whole, and by a canvas from before it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cut: Vec<ItemCut>,
}

/// What an item leaves out of a content that is longer than an item shows (canvas #82): the answer to a change says
/// it of what the change put ([`ItemCut`]), and a look of what a picture shows ([`Looked`]), so that an agent learns
/// without a picture that the person sees less than it sent. The store keeps the content whole. Each field is given
/// for the kind it is of, and only when something is left out.
///
/// It tells of the rows, the characters and the blocks an item does not show. The smaller cuts it does not tell
/// of, each of which the item marks with "…": a long cell of a table, a long line of a code view, a long title,
/// caption or words of an image.
///
/// ```json
/// {"rows": [500, 10000]}
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cut {
    /// A table's: how many of its rows the item shows, its first, and how many it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<[u64; 2]>,
    /// A text's, a document's or a styled text's: how many characters the item shows, its first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chars: Option<u64>,
    /// With `chars`: how many bytes of text follow them, as UTF-8.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more_bytes: Option<u64>,
    /// A document's: how many of its blocks the item draws, the first, and how many the characters it shows make.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocks: Option<[u64; 2]>,
}

impl Cut {
    /// Whether nothing is left out.
    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }
}

/// An item whose content is longer than the item shows, and what it leaves out (canvas #82), as the answer to a
/// change says it: [`Cut`]'s fields beside the item's id.
///
/// ```json
/// {"item": "builds", "rows": [500, 10000]}
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemCut {
    /// The item.
    pub item: Id,
    /// What it leaves out.
    #[serde(flatten)]
    pub cut: Cut,
}

/// How much of an item's place is in a picture (canvas #82, [`Looked`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Seen {
    /// All of it.
    All,
    /// A part of it: the rest is past the picture's edge, or past the edge of a region that scrolls.
    Part,
    /// None of it: it is further down than the picture reaches, or scrolled out of its region, or the picture did
    /// not draw it at all.
    None,
}

/// What a picture shows of one item (canvas #82), as a `snapshot` with `look` answers it: a look in words, for
/// what an agent would else read a picture for.
///
/// ```json
/// {"id": "builds", "at": [8, 96, 1264, 540], "seen": "all", "cut": {"rows": [500, 10000]}}
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Looked {
    /// The item.
    pub id: Id,
    /// Where the picture drew it, its title and caption with it, in the picture's pixels: x and y of its top left
    /// corner from the picture's, then its width and height. A place can reach past the picture. Left out for an
    /// item the picture did not draw: one whose `shown` gives false, one on a page of a `pages` node that does not
    /// show, one the layout does not place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<[i32; 4]>,
    /// How much of that place is in the picture.
    pub seen: Seen,
    /// What the item leaves out of its content; left out when it shows it whole, and while its content is not ready.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<Cut>,
    /// For an image the picture drew: the width and height it is drawn at, in the picture's pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawn: Option<[u32; 2]>,
    /// With `drawn`: the width and height of the image's file in pixels, so that the two say how far it is scaled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pixels: Option<[u32; 2]>,
}

/// What `item_remove` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemRemoved {
    /// The board.
    pub board: Id,
    /// The item.
    pub item: Id,
    /// The board's revision now, which a remove of nothing leaves as it was.
    pub revision: u64,
    /// Whether there was an item to remove.
    pub removed: bool,
}

/// What `layout_set` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutWritten {
    /// The board.
    pub board: Id,
    /// The board's revision now.
    pub revision: u64,
}

/// What `state_get` answers: the values of a board's state now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StateRead {
    /// The board.
    pub board: Id,
    /// The values asked for, or every value the board holds, in the order of their names.
    pub state: State,
    /// Since 0.1.0 (canvas #49): each clock the board's document declares, by its name, as it stands now: whether it
    /// runs, its position in beats and its tempo ([`ClockNow`]); left out when it declares none, and when the call
    /// names values.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub clocks: BTreeMap<Id, ClockNow>,
}

/// What the request `clock` answers (canvas #49): the clock as it stands once the call is done.
///
/// ```json
/// {"board": "song", "clock": "song", "playing": true, "position": 0, "tempo": 90}
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClockRead {
    /// The board.
    pub board: Id,
    /// The clock.
    pub clock: Id,
    /// Whether it runs, its position and its tempo now.
    #[serde(flatten)]
    pub now: ClockNow,
}

/// What `state_set` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateWritten {
    /// The board.
    pub board: Id,
    /// Whether a value changed: one set to the value it has already changes nothing, and nothing is written.
    pub changed: bool,
}

/// What `content_put` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentKept {
    /// The content's hash, by which an item names it.
    pub hash: ContentHash,
    /// Its length in bytes.
    pub size: u64,
}

/// What `content_part` answers (canvas #60): where the put of the content stands once the part came, whether it was
/// taken or not, so that a client carries on from `received`, and so does a second client putting the same content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentPartKept {
    /// The whole content's hash, as the part named it.
    pub hash: ContentHash,
    /// The whole content's length in bytes, as the part said it.
    pub size: u64,
    /// How many of its bytes the canvas holds, from the first: where the next part goes. Equal to `size` once the whole
    /// is in the store, checked against its hash, and an item may name it.
    pub received: u64,
}

/// What `content_has` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentLacking {
    /// The hashes asked about that the store lacks, each once, in the order they were asked: those to send with
    /// `content_put` before an item names them.
    pub lacking: Vec<ContentHash>,
}

/// What `content_get` answers (canvas #81): bytes of a content of the store, from `offset` on, and how long the whole
/// is. The canvas reads the part alone and does not check it against the content's hash: a client that has the whole
/// does, so that a copy the disk spoiled is never taken for the content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentRead {
    /// The content's hash, as the request named it.
    pub hash: ContentHash,
    /// The whole content's length in bytes.
    pub size: u64,
    /// Where in the content `bytes` start, as the request said, or 0.
    pub offset: u64,
    /// The content's bytes from `offset` on: all that follow, or the first
    /// [`MAX_CONTENT_BYTES`](crate::MAX_CONTENT_BYTES) of them. The content goes on where they end, until `offset`
    /// and their count make `size`.
    pub bytes: Bytes,
}

/// What the command line prints for `content get` (canvas #81), in place of the canvas's [`ContentRead`]s: it reads
/// the content part by part, checks the whole against its hash, and writes it to the file `--out` names, so that an
/// agent's context never carries a file's bytes; without `--out` it prints a short text as it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentGot {
    /// The content's hash.
    pub hash: ContentHash,
    /// Its length in bytes.
    pub size: u64,
    /// The file it was written to, as an absolute path; with `--out`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The content itself, a text in UTF-8 of at most [`MAX_STATE_TEXT_BYTES`](crate::MAX_STATE_TEXT_BYTES) bytes;
    /// without `--out`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// What `snapshot` answers: the picture itself, which the command line writes where the agent asked. The canvas
/// keeps no copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotTaken {
    /// The PNG file's bytes.
    pub png: Bytes,
    /// Its width in pixels.
    pub width: u32,
    /// Its height in pixels.
    pub height: u32,
    /// The board's revision the picture shows.
    pub revision: u64,
    /// Since 0.1.0 (canvas #47): when the picture's pixels came back from the GPU, before its PNG was written, in
    /// microseconds since the Unix epoch by the system's real-time clock: when the frame that shows the board was
    /// drawn. Left out by a canvas from before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawn_at: Option<u64>,
    /// Since 0.1.0 (canvas #51): how many moments the picture draws, as the call asked for them; left out for a
    /// picture of the board as it stands now, which the call asked for with none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moments: Option<u32>,
    /// Since 0.1.0 (canvas #51): for a strip, a picture of two moments or more, where each moment's frame is in it, in
    /// the order of the moments. Empty, and left out, for a picture of one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<SnapshotFrame>,
    /// Since 0.1.0 (canvas #82): for a call with `look`, what the picture shows of each item, in the order of the
    /// board's items; of the one item for a picture of an item alone. Left out without `look`, and by a canvas from
    /// before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<Looked>>,
}

/// Where one moment's frame is in a strip (canvas #51): the board's picture at the moment, of the snapshot's size,
/// and above it, in the rows from `y - band` to `y`, a band whose `words` name the moment.
///
/// ```json
/// {"x": 320, "y": 22, "width": 320, "height": 200, "band": 22, "words": "song 8, bar=2"}
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotFrame {
    /// The column of the frame's left edge in the strip, in pixels from its left.
    pub x: u32,
    /// The row of the top of the board's picture in the strip, below its band, in pixels from its top.
    pub y: u32,
    /// The width of the board's picture, the snapshot's.
    pub width: u32,
    /// The height of the board's picture, the snapshot's, its band not counted.
    pub height: u32,
    /// The height of the band above it, in pixels.
    pub band: u32,
    /// The words of the band, which name the moment: each clock with its position as the call gave it, then each
    /// name `=` its value, such as `song 8, bar=2`; `now` for a moment that gives neither. They are one line, cut past
    /// [`MAX_BAND_CHARS`](crate::MAX_BAND_CHARS) characters ([`Moment::words`](crate::Moment::words)).
    pub words: String,
}

/// What the command line prints for `snapshot`, in place of the canvas's [`SnapshotTaken`]: it writes the picture
/// to a file and names the file, so that an agent's context never carries the picture's bytes. Every other answer
/// the command line prints as the canvas wrote it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotSaved {
    /// The file the picture was written to, as an absolute path.
    pub path: String,
    /// Its width in pixels.
    pub width: u32,
    /// Its height in pixels.
    pub height: u32,
    /// The board's revision the picture shows.
    pub revision: u64,
    /// Since 0.1.0 (canvas #47): when the picture's pixels came back from the GPU, in microseconds since the Unix
    /// epoch, as the canvas's [`SnapshotTaken`] says it; left out when the canvas's answer leaves it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawn_at: Option<u64>,
    /// Since 0.1.0 (canvas #51): how many moments the picture draws, as the canvas's [`SnapshotTaken`] says it;
    /// left out for a picture of now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moments: Option<u32>,
    /// Since 0.1.0 (canvas #51): for a strip, where each moment's frame is in the picture, as the canvas's
    /// [`SnapshotTaken`] says it; left out for a picture of one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<SnapshotFrame>,
    /// Since 0.1.0 (canvas #82): with `--look`, what the picture shows of each item, as the canvas's
    /// [`SnapshotTaken`] says it; left out without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<Looked>>,
}

/// What the command line prints for `look` (canvas #82): what a picture of a board shows of each of its items, in
/// words, with no picture written. The canvas draws the picture all the same, as only a drawn board says where its
/// items are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookTaken {
    /// The board.
    pub board: Id,
    /// The board's revision the look is of.
    pub revision: u64,
    /// The width of the picture the items' places are in, in pixels.
    pub width: u32,
    /// Its height.
    pub height: u32,
    /// What it shows of each item.
    pub items: Vec<Looked>,
}

/// What `watch` answers, as the first line of its connection, before the events it sends one a line: where it
/// starts, and what it missed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watching {
    /// The `since` the watch starts after: the one asked for, or 0 when that is past the session's newest event, as
    /// for `events` ([`Request::Watch`](crate::Request::Watch)).
    pub since: u64,
    /// How many of the session's events after `since` the log dropped unread, as it keeps only the newest.
    pub dropped: u64,
}

/// What `events` answers. Like an [`Event`], it serializes and never deserializes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EventPage {
    /// The session's events after `since`, oldest first.
    pub events: Vec<Event>,
    /// What to pass as `since` next time: the last event's `seq`, or `since` itself when there was none. A `since`
    /// past the newest event reads as 0 ([`Request::Events`](crate::Request::Events)), and `next` follows it.
    pub next: u64,
    /// How many of the session's events after `since` the log dropped unread, as it keeps only the newest.
    pub dropped: u64,
}

/// What `note_add` answers: the number the board gave the agent's note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteAdded {
    /// The board.
    pub board: Id,
    /// The note's number on the board, which `note_remove` takes, and a later note's `to`.
    pub note: u64,
}

/// What `say` answers: the number the feed gave the agent's entry, and where the session's log of events stood as the
/// entry was made.
///
/// ```json
/// {"board": "talk", "item": "chat", "entry": 4, "since": 17}
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Said {
    /// The board.
    pub board: Id,
    /// The feed.
    pub item: Id,
    /// The entry's number in the feed: from 1, one more for each entry, never given again while the board lasts, which
    /// a `chat` event's `entry` counts on from. A board removed and made again numbers from 1.
    pub entry: u64,
    /// The number of the session's newest event as the entry was made, which is the `next` an `events` call would
    /// have answered then: `events` with it as `since` reads exactly what came after the entry, such as the person's
    /// reply. Read on from it with `canvas events --since`.
    pub since: u64,
}

/// What `note_list` answers. Like a [`Note`], it serializes and never deserializes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NoteList {
    /// The board.
    pub board: Id,
    /// Every note of the board, oldest first: the person's, the stand-in's and the agents'.
    pub notes: Vec<Note>,
}

/// What `note_remove` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteRemoved {
    /// The board.
    pub board: Id,
    /// The note's number.
    pub note: u64,
    /// Whether there was such a note to remove.
    pub removed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Answer, By, HeldContent, Part, StateValue};
    use serde_json::json;

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    fn round_trip<T>(result: &T, wire: serde_json::Value)
    where
        T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug,
    {
        assert_eq!(serde_json::to_value(result).unwrap(), wire);
        assert_eq!(&serde_json::from_value::<T>(wire).unwrap(), result);
    }

    #[test]
    fn every_result_reads_back_the_same() {
        round_trip(
            &Status {
                app: "0.1.0".into(),
                protocol: 1,
                uptime_secs: 3600,
                sessions: 2,
                boards: 5,
                watchers: 1,
                pid: 4242,
                listening: vec![
                    Listening {
                        session: id("s1"),
                        watches: 1,
                        waiting: 0,
                        read: 42,
                        newest: 43,
                        looked: Some(1_765_400_031.5),
                        working: Some(Working {
                            words: "running the gate".into(),
                            since: 1_765_400_030.25,
                            secs: 300,
                            until: 1_765_400_630.25,
                        }),
                    },
                    Listening {
                        session: id("s2"),
                        watches: 0,
                        waiting: 0,
                        read: 0,
                        newest: 0,
                        looked: None,
                        working: None,
                    },
                ],
                window: Some(WindowStatus {
                    focused: false,
                    visible: None,
                    last_input: Some(1_765_400_020.25),
                    front: Some(Front {
                        session: id("s1"),
                        board: id("plan"),
                    }),
                    full: Some(Front {
                        session: id("s1"),
                        board: id("plan"),
                    }),
                }),
                sound: Some(SoundStatus {
                    device: SoundDevice::Closed,
                    settings: SoundSettings::BoardByBoard,
                    chimes: Some(ChimeStatus {
                        on: vec!["board".into(), "chat".into()],
                        played: 3,
                        passed_over: 1,
                    }),
                }),
                format: 1,
                held_back: vec![HeldBack {
                    session: id("s1"),
                    board: id("chart"),
                    file: "7.json".into(),
                    format: 2,
                }],
                store: Some(StoreStatus {
                    bytes: 2_200_000,
                    cap: 17_179_869_184,
                    collected: Some(CollectorPass {
                        at: 1_765_400_100.5,
                        revisions: 12,
                        contents: 3,
                        bytes: 40_960,
                        held_up: vec!["/home/me/.local/share/symbios-canvas/boards/s1/chart/7.json: it is of format 2, which a newer build wrote".into()],
                    }),
                }),
            },
            json!({ "app": "0.1.0", "protocol": 1, "uptime_secs": 3600, "sessions": 2, "boards": 5, "watchers": 1, "pid": 4242,
                    "format": 1, "held_back": [{"session": "s1", "board": "chart", "file": "7.json", "format": 2}],
                    "store": {"bytes": 2_200_000, "cap": 17_179_869_184_u64, "collected": {"at": 1_765_400_100.5, "revisions": 12,
                              "contents": 3, "bytes": 40_960,
                              "held_up": ["/home/me/.local/share/symbios-canvas/boards/s1/chart/7.json: it is of format 2, which a newer build wrote"]}},
                    "listening": [
                        {"session": "s1", "watches": 1, "waiting": 0, "read": 42, "newest": 43, "looked": 1_765_400_031.5,
                         "working": {"words": "running the gate", "since": 1_765_400_030.25, "secs": 300,
                                     "until": 1_765_400_630.25}},
                        {"session": "s2", "watches": 0, "waiting": 0, "read": 0, "newest": 0, "looked": null}
                    ],
                    "window": {"focused": false, "visible": null, "last_input": 1_765_400_020.25,
                               "front": {"session": "s1", "board": "plan"},
                               "full": {"session": "s1", "board": "plan"}},
                    "sound": {"device": "closed", "settings": "board by board",
                              "chimes": {"on": ["board", "chat"], "played": 3, "passed_over": 1}} }),
        );
        round_trip(
            &WindowStatus {
                focused: true,
                visible: Some(true),
                last_input: None,
                front: None,
                full: None,
            },
            json!({ "focused": true, "visible": true, "last_input": null, "front": null, "full": null }),
        );
        // A canvas from before the full view leaves `full` out.
        assert_eq!(
            serde_json::from_value::<WindowStatus>(json!({ "focused": true, "front": null }))
                .unwrap()
                .full,
            None
        );
        round_trip(
            &Watching {
                since: 41,
                dropped: 0,
            },
            json!({ "since": 41, "dropped": 0 }),
        );
        // A line that an agent is at work (canvas #79), and the answer once it is taken back.
        round_trip(
            &WorkingSet {
                working: Some(Working {
                    words: "reading the plan".into(),
                    since: 1_765_400_030.25,
                    secs: 60,
                    until: 1_765_400_150.25,
                }),
            },
            json!({ "working": {"words": "reading the plan", "since": 1_765_400_030.25, "secs": 60,
                                "until": 1_765_400_150.25} }),
        );
        round_trip(&WorkingSet { working: None }, json!({ "working": null }));
        // A canvas from before the line leaves `working` out of how a session listens.
        assert_eq!(
            serde_json::from_value::<Listening>(json!({ "session": "s1", "looked": null }))
                .unwrap()
                .working,
            None
        );
        round_trip(
            &BoardCreated {
                board: id("plan"),
                revision: 1,
                created: true,
            },
            json!({ "board": "plan", "revision": 1, "created": true }),
        );
        round_trip(
            &BoardApplied {
                board: id("plan"),
                revision: 4,
                created: false,
                changed: false,
                cut: Vec::new(),
            },
            json!({ "board": "plan", "revision": 4, "created": false, "changed": false }),
        );
        round_trip(
            &BoardApplied {
                board: id("data"),
                revision: 2,
                created: false,
                changed: true,
                cut: vec![
                    ItemCut {
                        item: id("builds"),
                        cut: Cut {
                            rows: Some([500, 10_000]),
                            ..Cut::default()
                        },
                    },
                    ItemCut {
                        item: id("log"),
                        cut: Cut {
                            chars: Some(100_000),
                            more_bytes: Some(4_096),
                            ..Cut::default()
                        },
                    },
                ],
            },
            json!({ "board": "data", "revision": 2, "created": false, "changed": true, "cut": [
                { "item": "builds", "rows": [500, 10000] },
                { "item": "log", "chars": 100000, "more_bytes": 4096 },
            ]}),
        );
        round_trip(
            &Looked {
                id: id("photo"),
                at: Some([8, 96, 1264, 540]),
                seen: Seen::Part,
                cut: None,
                drawn: Some([640, 360]),
                pixels: Some([1920, 1080]),
            },
            json!({ "id": "photo", "at": [8, 96, 1264, 540], "seen": "part", "drawn": [640, 360],
                "pixels": [1920, 1080] }),
        );
        round_trip(
            &Looked {
                id: id("later"),
                at: None,
                seen: Seen::None,
                cut: Some(Cut {
                    blocks: Some([2_000, 2_450]),
                    ..Cut::default()
                }),
                drawn: None,
                pixels: None,
            },
            json!({ "id": "later", "seen": "none", "cut": { "blocks": [2000, 2450] } }),
        );
        assert!(Cut::default().is_none());
        round_trip(
            &BoardList {
                boards: vec![
                    BoardSummary {
                        board: id("plan"),
                        session: id("s1"),
                        title: "The plan".into(),
                        revision: 4,
                        items: 3,
                        pinned: false,
                        archived: false,
                    },
                    BoardSummary {
                        board: id("old"),
                        session: id("s1"),
                        title: "Old".into(),
                        revision: 9,
                        items: 1,
                        pinned: true,
                        archived: true,
                    },
                ],
            },
            json!({ "boards": [
                { "board": "plan", "session": "s1", "title": "The plan", "revision": 4, "items": 3 },
                { "board": "old", "session": "s1", "title": "Old", "revision": 9, "items": 1, "pinned": true,
                  "archived": true }
            ] }),
        );
        round_trip(
            &Board {
                keys: Default::default(),
                when: Vec::new(),
                clocks: Default::default(),
                tracks: Vec::new(),
                transitions: Vec::new(),
                sound: None,
                board: id("plan"),
                session: id("s1"),
                title: "The plan".into(),
                revision: 4,
                layout: Some(Node::new(Part::Item(id("intro")))),
                items: vec![HeldItem {
                    links: Default::default(),
                    mark: false,
                    marks: Vec::new(),
                    actions: Vec::new(),
                    live: Default::default(),
                    id: id("intro"),
                    title: None,
                    caption: None,
                    content: HeldContent::Text {
                        hash: "5e1f".into(),
                        size: 5,
                    },
                }],
                state: State::from([(id("bpm"), StateValue::Number(90.0))]),
            },
            json!({
                "board": "plan",
                "session": "s1",
                "title": "The plan",
                "revision": 4,
                "layout": { "item": "intro" },
                "items": [{ "id": "intro", "content": { "kind": "text", "hash": "5e1f", "size": 5 } }],
                "state": { "bpm": 90 }
            }),
        );
        round_trip(
            &BoardRemoved {
                board: id("plan"),
                removed: false,
            },
            json!({ "board": "plan", "removed": false }),
        );
        round_trip(
            &BoardShown {
                board: id("plan"),
                full: true,
            },
            json!({ "board": "plan", "full": true }),
        );
        // A canvas from before the full view leaves `full` out.
        assert_eq!(
            serde_json::from_value::<BoardShown>(json!({ "board": "plan" })).unwrap(),
            BoardShown {
                board: id("plan"),
                full: false,
            }
        );
        round_trip(
            &ItemWritten {
                board: id("plan"),
                item: id("intro"),
                revision: 5,
                replaced: true,
                cut: Vec::new(),
            },
            json!({ "board": "plan", "item": "intro", "revision": 5, "replaced": true }),
        );
        round_trip(
            &ItemRemoved {
                board: id("plan"),
                item: id("intro"),
                revision: 6,
                removed: true,
            },
            json!({ "board": "plan", "item": "intro", "revision": 6, "removed": true }),
        );
        round_trip(
            &LayoutWritten {
                board: id("plan"),
                revision: 7,
            },
            json!({ "board": "plan", "revision": 7 }),
        );
        round_trip(
            &StateRead {
                board: id("plan"),
                state: State::from([
                    (id("bpm"), StateValue::Number(90.0)),
                    (id("key"), StateValue::Text("Am".into())),
                    (id("playing"), StateValue::Bool(false)),
                    (id("swing"), StateValue::Number(0.5)),
                ]),
                clocks: Default::default(),
            },
            json!({ "board": "plan", "state": { "bpm": 90, "key": "Am", "playing": false, "swing": 0.5 } }),
        );
        round_trip(
            &StateWritten {
                board: id("plan"),
                changed: true,
            },
            json!({ "board": "plan", "changed": true }),
        );
        let hash = ContentHash::of(b"the plan");
        round_trip(
            &ContentKept {
                hash: hash.clone(),
                size: 8,
            },
            json!({ "hash": hash, "size": 8 }),
        );
        round_trip(
            &ContentPartKept {
                hash: hash.clone(),
                size: 52_428_800,
                received: 16_777_216,
            },
            json!({ "hash": hash, "size": 52_428_800, "received": 16_777_216 }),
        );
        round_trip(
            &ContentLacking {
                lacking: vec![hash.clone()],
            },
            json!({ "lacking": [hash] }),
        );
        round_trip(
            &SnapshotTaken {
                png: Bytes(b"\x89PNG".to_vec()),
                width: 640,
                height: 400,
                revision: 7,
                drawn_at: Some(1_765_400_000_125_000),
                moments: None,
                frames: Vec::new(),
                items: None,
            },
            json!({
                "png": "iVBORw==", "width": 640, "height": 400, "revision": 7, "drawn_at": 1_765_400_000_125_000_u64
            }),
        );
        round_trip(
            &SnapshotSaved {
                path: "/home/me/plan.png".into(),
                width: 640,
                height: 400,
                revision: 7,
                drawn_at: Some(1_765_400_000_125_000),
                moments: None,
                frames: Vec::new(),
                items: None,
            },
            json!({
                "path": "/home/me/plan.png", "width": 640, "height": 400, "revision": 7,
                "drawn_at": 1_765_400_000_125_000_u64
            }),
        );
        let frame = |x: u32, words: &str| SnapshotFrame {
            x,
            y: 22,
            width: 320,
            height: 200,
            band: 22,
            words: words.into(),
        };
        round_trip(
            &SnapshotTaken {
                png: Bytes(b"\x89PNG".to_vec()),
                width: 640,
                height: 222,
                revision: 7,
                drawn_at: Some(1_765_400_000_125_000),
                moments: Some(2),
                frames: vec![frame(0, "song 0"), frame(320, "song 8, bar=2")],
                items: None,
            },
            json!({
                "png": "iVBORw==", "width": 640, "height": 222, "revision": 7, "drawn_at": 1_765_400_000_125_000_u64,
                "moments": 2, "frames": [
                    {"x": 0, "y": 22, "width": 320, "height": 200, "band": 22, "words": "song 0"},
                    {"x": 320, "y": 22, "width": 320, "height": 200, "band": 22, "words": "song 8, bar=2"}
                ]
            }),
        );
        round_trip(
            &SnapshotSaved {
                path: "/home/me/song.png".into(),
                width: 320,
                height: 200,
                revision: 7,
                drawn_at: None,
                moments: Some(1),
                frames: Vec::new(),
                items: None,
            },
            json!({"path": "/home/me/song.png", "width": 320, "height": 200, "revision": 7, "moments": 1}),
        );
        round_trip(
            &NoteAdded {
                board: id("plan"),
                note: 4,
            },
            json!({ "board": "plan", "note": 4 }),
        );
        round_trip(
            &NoteRemoved {
                board: id("plan"),
                note: 4,
                removed: false,
            },
            json!({ "board": "plan", "note": 4, "removed": false }),
        );
    }

    #[test]
    fn a_note_list_holds_every_note_as_a_note_is_written() {
        let list = NoteList {
            board: id("plan"),
            notes: vec![
                Note {
                    note: 1,
                    by: By::Person,
                    time: 1_765_400_000.125,
                    item: Some(id("photo")),
                    point: Some([240, 160]),
                    at: None,
                    node: None,
                    to: None,
                    text: "Less shine here.".into(),
                },
                Note {
                    note: 2,
                    by: By::Agent,
                    time: 1_765_400_001.5,
                    item: Some(id("photo")),
                    point: Some([240, 160]),
                    at: None,
                    node: None,
                    to: Some(1),
                    text: "Toned down.".into(),
                },
            ],
        };
        assert_eq!(
            serde_json::to_value(&list).unwrap(),
            json!({"board": "plan", "notes": [
                {"note": 1, "by": "person", "time": 1_765_400_000.125, "item": "photo", "point": [240, 160],
                 "text": "Less shine here."},
                {"note": 2, "by": "agent", "time": 1_765_400_001.5, "item": "photo", "point": [240, 160], "to": 1,
                 "text": "Toned down."}
            ]})
        );
    }

    #[test]
    fn a_status_from_a_canvas_of_another_version_still_reads() {
        let later = json!({ "app": "0.9.0", "protocol": 2, "boards": 4, "queues": 1 });
        assert_eq!(
            serde_json::from_value::<Status>(later).unwrap(),
            Status {
                app: "0.9.0".into(),
                protocol: 2,
                uptime_secs: 0,
                sessions: 0,
                boards: 4,
                watchers: 0,
                pid: 0,
                listening: Vec::new(),
                window: None,
                sound: None,
                format: 0,
                held_back: Vec::new(),
                store: None,
            }
        );
        // A canvas that holds no board back leaves `held_back` out.
        let none_held = serde_json::to_value(Status {
            app: "0.1.0".into(),
            protocol: 1,
            uptime_secs: 0,
            sessions: 0,
            boards: 0,
            watchers: 0,
            pid: 1,
            listening: Vec::new(),
            window: None,
            sound: None,
            format: 1,
            held_back: Vec::new(),
            store: None,
        })
        .unwrap();
        assert_eq!(none_held.get("held_back"), None);
        assert_eq!(none_held["format"], 1);
        // A canvas older than the chimes (canvas #31) leaves them out of its sound.
        let before_chimes = json!({"device": "open", "settings": "allowed"});
        assert_eq!(
            serde_json::from_value::<SoundStatus>(before_chimes).unwrap(),
            SoundStatus {
                device: SoundDevice::Open,
                settings: SoundSettings::Allowed,
                chimes: None,
            }
        );
        // A newer canvas's kind of chime reads as its name, beside the kinds this build knows.
        let newer = json!({"device": "silent", "settings": "allowed",
                           "chimes": {"on": ["board", "bell"], "played": 2, "passed_over": 0}});
        let chimes = serde_json::from_value::<SoundStatus>(newer)
            .unwrap()
            .chimes
            .unwrap();
        assert_eq!(chimes.on, ["board", "bell"]);
        let known: Vec<crate::ChimeKind> = chimes
            .on
            .iter()
            .filter_map(|name| crate::ChimeKind::named(name))
            .collect();
        assert_eq!(known, [crate::ChimeKind::Board]);
    }

    #[test]
    fn a_snapshot_from_a_canvas_that_does_not_say_when_it_was_drawn_still_reads_and_passes_on_without_it()
     {
        let taken = serde_json::from_value::<SnapshotTaken>(
            json!({ "png": "iVBORw==", "width": 640, "height": 400, "revision": 7 }),
        )
        .unwrap();
        assert_eq!(taken.drawn_at, None);
        let saved = SnapshotSaved {
            path: "/home/me/plan.png".into(),
            width: taken.width,
            height: taken.height,
            revision: taken.revision,
            drawn_at: taken.drawn_at,
            moments: taken.moments,
            frames: taken.frames,
            items: None,
        };
        assert_eq!(
            serde_json::to_value(&saved).unwrap(),
            json!({ "path": "/home/me/plan.png", "width": 640, "height": 400, "revision": 7 })
        );
    }

    #[test]
    fn a_board_without_a_layout_says_so_with_null() {
        let board = Board {
            keys: Default::default(),
            when: Vec::new(),
            clocks: Default::default(),
            tracks: Vec::new(),
            transitions: Vec::new(),
            sound: None,
            board: id("plan"),
            session: id("s1"),
            title: "The plan".into(),
            revision: 1,
            layout: None,
            items: vec![],
            state: State::new(),
        };
        assert_eq!(serde_json::to_value(&board).unwrap()["layout"], json!(null));
        assert_eq!(
            serde_json::to_value(&board).unwrap().get("state"),
            None,
            "a board whose document declares no state leaves it out"
        );
    }

    #[test]
    fn a_result_becomes_the_answer_the_command_line_prints() {
        let answer = Answer::done(LayoutWritten {
            board: id("plan"),
            revision: 7,
        });
        assert_eq!(
            serde_json::to_string(&answer).unwrap(),
            r#"{"ok":true,"result":{"board":"plan","revision":7}}"#
        );
    }
}
