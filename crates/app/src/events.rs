//! The event log (canvas #17): what happened on each session's boards that its agent should hear about, numbered, on
//! disk, and read by `events` a page at a time, or waited for.
//!
//! An event is a button pressed, whoever pressed it: the person in the window, or the stand-in in the person's place
//! on a canvas started for tests, which the event says in `by` ([`Source`]); or a `send` that a board's actions ran
//! (canvas #42), set off by the person, the stand-in, or an agent's `state_set` that changed a value a `when` follows
//! ([`crate::actions`]); or a note the person, or the stand-in, wrote, once it is kept (canvas #19,
//! [`crate::boards::Boards::add_note`]); or the person's, or the stand-in's, Helpful or Not helpful for a board's
//! revision (canvas #20, [`crate::rating`]). A toggle, a choice, a slider, a number or a field the person changes is
//! state, which the agent reads, and no event (docs/plan.md, "Model"); nor is an agent's own note, or a note
//! removed.
//!
//! Each session has a log of its own, `events/<session>.jsonl` in the canvas's state directory, which is
//! `$XDG_STATE_HOME/symbios-canvas`, private to its owner, one event a line in a form of the app's own ([`Record`]):
//! the wire's [`Event`] serializes and never deserializes, so that no client can make one up. An event is appended in
//! the frame it happens, and numbered from 1 over the log's whole life: a log is read back the first time its session
//! is touched after a start, and its numbers go on from there. A line that does not read, such as one a canvas cut
//! short as it stopped, is passed over with a warning. A session keeps its newest [`MAX_EVENTS_KEPT`] events and at
//! most [`MAX_EVENTS_KEPT_BYTES`] of them; the file is written anew, beside its place and moved there, once it holds
//! twice that, and an `events` page counts in `dropped` the events after its `since` that went unread. A session's log
//! is read in the frame that first touches the session, up to those caps, and stays in memory until the canvas ends.
//! Its lines carry no format of their own (canvas #74): the state directory's covers them ([`mod@crate::format`]), and a
//! session's file of what its agent was given says its own.
//!
//! One canvas writes the events of a state directory at a time: it holds the lock beside the events' directory
//! ([`EventLog::open_checked`]). An event the disk fails to keep is kept in memory, still read and waited for, and the log's
//! file is written anew from memory at a later event; a file that fails to be written anew is tried again after a
//! pause that grows, up to [`REWRITE_PAUSE_MOST`], so that a full or read-only disk does not cost every frame a
//! rewrite.
//!
//! An `events` call that finds no event waits ([`EventLog::wait`]): the first event of its session answers every
//! call of the session that waits, in the frame the event happens. The canvas keeps no timer, frame or thread for a
//! call that waits: the connection's own thread answers the empty page at the call's deadline, and the log drops
//! the calls past their deadline when it next touches the session's calls. A call whose client has gone, as its
//! connection marks it, counts as waiting and listening no more from the frame the connection wakes the app for
//! ([`EventLog::caller_left`]), and is still answered as before: a client that closed only its sending side reads its
//! page, and for one that closed the whole connection the write fails, which gives nothing.
//!
//! What the canvas gave each session's agent (canvas #46, [`crate::heard`]) it learns from the connections: an
//! `events` answer's connection tells it what it wrote ([`EventLog::written`]), and a watch's notes what it wrote of
//! its lines ([`EventLog::hear_watches`]). Making a page, or handing a line to a connection, gives nothing.
//!
//! A `watch` follows its session's events ([`EventLog::watch`]): it is handed the events after its `since` that the
//! log keeps, as they are kept, for its connection's thread to make into lines ([`Backlog`]), and then each new event
//! of its session, in the frame it is appended, made into its line once for every watch of the session. The log never
//! waits for a watch: one that holds [`MAX_WATCH_QUEUE`](symbios_canvas_protocol::MAX_WATCH_QUEUE) new events its
//! connection has not taken yet fell behind, and is let go of
//! ([`WatchState::hold_one`](crate::control::WatchState::hold_one)). So is one whose reader has gone, as its
//! connection marks it, in the frame the connection wakes the app for, and whenever the log looks at the watches
//! otherwise: at the session's next event, at a watch, and at a `status`, which counts the watches still open
//! ([`EventLog::watchers`]). At most [`MAX_WATCHES`] are open at once. The canvas keeps no timer for a watch
//! either.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use bevy::log::warn;
use bevy::prelude::{AppExit, MessageReader, Res, ResMut, Resource};
use serde::{Deserialize, Serialize};
use symbios_canvas_protocol::{
    Answer, Code, ContentHash, Event, EventKind, EventPage, Failure, HandedHow, HandedWhat, Id,
    MAX_EVENTS_KEPT, MAX_EVENTS_KEPT_BYTES, MAX_EVENTS_PAGE, MAX_EVENTS_PAGE_BYTES, MAX_WATCHES,
    Point, State, Watching, Working,
};

use crate::boards::Source;
use crate::control::{CallState, Waker, Watch, WatchLine, WatchState, Written};
use crate::heard::{CHECK_FOR, Heard, LISTEN_AFTER, Mark, Owned, Ranges, WORK_STANDS};

/// The extension of a session's log: one JSON line an event.
const EXTENSION: &str = "jsonl";

/// How the name of a log that is being written anew begins, beside its place. No id begins with a dot, so neither
/// this nor [`SET_ASIDE`] is ever taken for a session's log.
const WRITING: &str = ".writing-";

/// How the name of a log that could not be read begins, set aside for the person to look into.
const SET_ASIDE: &str = ".unread-";

/// Tells apart the files one canvas writes beside their place, and the files it sets aside.
static WRITTEN: AtomicU64 = AtomicU64::new(0);

/// How long the log waits to write a session's file anew again after the first time it failed to.
const REWRITE_PAUSE_FIRST: Duration = Duration::from_secs(1);

/// The longest it waits, the pause doubling after each failure until it is this long.
const REWRITE_PAUSE_MOST: Duration = Duration::from_secs(60);

/// The extension of the file of what a session's agent was given, beside its log (canvas #46): `<session>.read.json`.
/// No id holds a dot, so it is never taken for a log, nor a log for it.
const READ_EXTENSION: &str = "read.json";

/// How often, at most, a session's file of what its agent was given is written while it changes.
const READ_SAVE_EVERY: Duration = Duration::from_secs(1);

/// The most of a session's file of what its agent was given that is read: one that holds more is set aside.
const READ_FILE_MOST: u64 = 1 << 20;

/// The most ranges a session's file of what its agent was given holds: as many as the events a log keeps can make,
/// none touching another. One that holds more is set aside.
const READ_RANGES_MOST: usize = MAX_EVENTS_KEPT / 2 + 1;

/// How long a call that was answered, or whose wait ran out, still counts as listening, until its connection tells the
/// app that it wrote the page, which the session looks in: so that the line under a board's title does not flicker to
/// "not listening" for the moment in between.
const WRITTEN_WITHIN: Duration = Duration::from_secs(1);

/// How many times a log's file that fails to be read is read again before it is set aside, and how long apart.
const READ_RETRIES: usize = 3;
const READ_RETRY_PAUSE: Duration = Duration::from_millis(10);

/// One event as a session's log keeps it, a line each. The session is the log's own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    /// Its number in the session's log.
    seq: u64,
    /// When it happened, in seconds since the Unix epoch, to the millisecond.
    time: f64,
    /// The board it happened on.
    board: Id,
    /// What set it off.
    by: Source,
    /// What happened.
    what: Happened,
}

impl Record {
    /// The event as `events` answers it, of `session`.
    fn event(&self, session: &Id) -> Event {
        Event {
            seq: self.seq,
            time: self.time,
            session: session.clone(),
            board: self.board.clone(),
            by: self.by.by(),
            what: match &self.what {
                Happened::Press { item, label } => EventKind::Press {
                    item: item.clone(),
                    label: label.clone(),
                },
                Happened::Send {
                    what,
                    values,
                    item,
                    label,
                    point,
                    shape,
                    node,
                    normal,
                    mesh,
                    link,
                    key,
                    when,
                    clock,
                    beat,
                    at,
                } => EventKind::Send {
                    what: what.clone(),
                    values: values.clone(),
                    item: item.clone(),
                    label: label.clone(),
                    point: *point,
                    shape: shape.clone(),
                    node: node.clone(),
                    normal: normal.clone(),
                    mesh: mesh.clone(),
                    link: link.clone(),
                    key: key.clone(),
                    when: when.clone(),
                    clock: clock.clone(),
                    beat: *beat,
                    at: at.clone(),
                },
                Happened::Note {
                    note,
                    item,
                    point,
                    at,
                    node,
                    text,
                } => EventKind::Note {
                    note: *note,
                    item: item.clone(),
                    point: *point,
                    at: *at,
                    node: node.clone(),
                    text: text.clone(),
                },
                Happened::Rating { helpful, revision } => EventKind::Rating {
                    helpful: *helpful,
                    revision: *revision,
                },
                Happened::Chat { item, entry, text } => EventKind::Chat {
                    item: item.clone(),
                    entry: *entry,
                    text: text.clone(),
                },
                Happened::Restored { from, revision } => EventKind::Restored {
                    from: *from,
                    revision: *revision,
                },
                Happened::Archived {} => EventKind::Archived {},
                Happened::Removed {} => EventKind::Removed {},
                Happened::Handed {
                    how,
                    what,
                    name,
                    item,
                    size,
                    hash,
                } => EventKind::Handed {
                    how: *how,
                    what: *what,
                    name: name.clone(),
                    item: item.clone(),
                    size: *size,
                    hash: hash.clone(),
                },
            },
        }
    }

    /// The line the log keeps it as, with its newline.
    fn line(&self) -> Vec<u8> {
        // INTENTIONAL: a record of ids, numbers and a string always writes.
        let mut line = serde_json::to_vec(self).unwrap_or_default();
        line.push(b'\n');
        line
    }
}

/// What happened, as the log keeps it: the kinds of event this build sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Happened {
    /// A button was pressed.
    Press {
        /// The button's item.
        item: Id,
        /// The button's label as it was drawn: its live `label`'s when it has one, or as the board's document gives it.
        label: String,
    },
    /// A `send` action ran, with the values it names and what ran it.
    Send {
        /// What the board calls it.
        what: Id,
        /// The values it names, each with its value then.
        values: State,
        /// The item whose `do` ran it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<Id>,
        /// The words the person saw on the item.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        /// Where on the image the click that ran it fell, in the stored image's pixels, on the drawing, in its units,
        /// or on the scene, in its metres.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        point: Option<Point>,
        /// The shape of the drawing the click that ran it fell on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shape: Option<Id>,
        /// The node of the scene the click that ran it hit.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<Id>,
        /// The normal of the scene's surface the click that ran it hit.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        normal: Option<Box<[f64; 3]>>,
        /// The glTF mesh of the scene the click that ran it hit.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mesh: Option<Box<str>>,
        /// The link of a styled text whose actions ran it, as a span that names it was clicked.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<Id>,
        /// The key whose actions ran it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        /// The value whose `when` ran it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        when: Option<Id>,
        /// The clock whose cue ran it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clock: Option<Id>,
        /// The beat of that cue.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        beat: Option<f64>,
        /// The point the click hit in the space of `node`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Box<[f64; 3]>>,
    },
    /// A note was written, and kept on disk beside its board.
    Note {
        /// Its number on its board.
        note: u64,
        /// The item it is on; none for a note on the board.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<Id>,
        /// The pixel of the item's image it is at, in the stored image's pixels.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        point: Option<[u32; 2]>,
        /// The point of the item's scene it is at, in the space of `node` or the scene's own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<[f64; 3]>,
        /// The node of the item's scene whose space `at` is in.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node: Option<Id>,
        /// What it says.
        text: String,
    },
    /// The board was rated, Helpful or Not helpful, at one of its revisions.
    Rating {
        /// Whether it was rated helpful.
        helpful: bool,
        /// The revision rated.
        revision: u64,
    },
    /// A line was sent in a feed's field, and kept on disk as the feed's entry (canvas #45).
    Chat {
        /// The feed.
        item: Id,
        /// The entry's number in the feed.
        entry: u64,
        /// The line.
        text: String,
    },
    /// An earlier revision of the board was restored from its history, as a new revision (canvas #32).
    Restored {
        /// The revision restored.
        from: u64,
        /// The new revision that holds it.
        revision: u64,
    },
    /// The board was archived (canvas #33).
    Archived {},
    /// The board was deleted (canvas #33).
    Removed {},
    /// A content was handed over on the board, and kept in the store (canvas #81).
    Handed {
        /// How it came.
        how: HandedHow,
        /// What it is.
        what: HandedWhat,
        /// A file's name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// The item the pointer was over.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<Id>,
        /// The content's length in bytes.
        size: u64,
        /// The content's hash: its name in the store, which the collector reads here ([`crate::collect`]).
        hash: ContentHash,
    },
}

impl Happened {
    /// The item whose press, click, Enter or choice made it, for an item to show its mark ([`crate::heard`]): a
    /// press's button, and a `send`'s item; none for a `send` of a key or a `when`, and for every other kind, which
    /// shows elsewhere: a content handed over with the pointer over an item is the board's, as the window's line of
    /// it says.
    fn sent_from(&self) -> Option<&Id> {
        match self {
            Self::Press { item, .. } => Some(item),
            Self::Send { item, .. } => item.as_ref(),
            Self::Note { .. }
            | Self::Rating { .. }
            | Self::Chat { .. }
            | Self::Restored { .. }
            | Self::Archived {}
            | Self::Removed {}
            | Self::Handed { .. } => None,
        }
    }

    /// Whether it is the event of `owned`, a chat entry or a note ([`Owned`]).
    fn is(&self, owned: &Owned) -> bool {
        match (self, owned) {
            (
                Self::Chat { item, entry, .. },
                Owned::Chat {
                    item: theirs,
                    entry: their_entry,
                },
            ) => item == theirs && entry == their_entry,
            (Self::Note { note, .. }, Owned::Note(theirs)) => note == theirs,
            _ => false,
        }
    }
}

/// A call that waits for its session's next event.
struct Waiter {
    /// The `since` it asked with.
    since: u64,
    /// The `until` it asked with: the newest event its page may hold.
    upto: Option<u64>,
    /// When its wait is over: from then on the connection's thread answers it with the empty page itself.
    until: Instant,
    /// Where its answer goes.
    reply: mpsc::Sender<Answer>,
    /// Whether its client has gone, as its connection marks it.
    caller: Arc<CallState>,
}

/// Every session's log, read from disk as each is first touched, and the calls that wait for their session's next
/// event.
#[derive(Resource, Default)]
pub struct EventLog {
    /// The events' directory; none for a log kept in memory only, as in tests.
    dir: Option<PathBuf>,
    /// The lock beside the events' directory, held while the canvas runs; none for a log kept in memory only.
    _lock: Option<File>,
    sessions: HashMap<Id, SessionLog>,
    waiting: HashMap<Id, Vec<Waiter>>,
    /// Each session's watches still open, as far as the log has looked.
    watching: HashMap<Id, Vec<Watch>>,
    /// The watches the log let go of whose connections have not ended yet, each with its session: they may still
    /// write the lines they hold, which the log gives the agent as they do ([`EventLog::hear_watches`]).
    ending: Vec<(Id, Arc<WatchState>)>,
    /// How many times what the window shows of the sessions' sends changed (canvas #46): an event of the person's or
    /// the stand-in's appended, or an event given to an agent. A pass of the window in which it changed asks for
    /// another frame.
    changes: u64,
    /// When the window next needs a frame to show how the board in front stands with its agent: a session that stops
    /// listening as time passes, or a check whose time is over. Set by the window each frame; none without one.
    window_due: Option<Instant>,
    /// When a thread that sleeps wakes the canvas, for a file of what an agent was given that waits to be written or
    /// for the window ([`keep_read`]); none while none sleeps.
    waking: Option<Instant>,
}

/// How a session listens, as of a moment ([`EventLog::listening`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Listening {
    /// How many watches of it are open.
    pub watches: usize,
    /// How many `events` calls of it wait.
    pub waiting: usize,
    /// Whether it listens: a watch is open, a call waits, or it looked less than [`LISTEN_AFTER`] ago.
    pub listens: bool,
    /// When it stops listening as time passes, when it listens with no watch open.
    pub ends: Option<Instant>,
    /// When it last looked, in seconds since the Unix epoch; none when it has not since the canvas started.
    pub looked: Option<f64>,
}

impl EventLog {
    /// The events' directory, for the collector to read what the logs name (canvas #81); none for a log kept in
    /// memory only.
    pub fn dir(&self) -> Option<PathBuf> {
        self.dir.clone()
    }

    /// [`EventLog::open_checked`] with no check of the directory, for tests.
    #[cfg(test)]
    pub fn open(dir: PathBuf, wait: Duration) -> Result<Self, String> {
        Self::open_checked(dir, wait, || Ok(()))
    }

    /// The logs kept in `dir`, one file a session, with the lock beside it, `<dir>.lock`, taken as the boards' is
    /// ([`crate::persist::lock_beside`]): two canvases that wrote one session's log would number its events twice
    /// over. A lock that another canvas holds is waited for up to `wait`; past that, this canvas is refused. Once the
    /// lock is held, and before anything in the directory is read or written, `check` runs, the caller's check of the
    /// format of the directory the logs are in (canvas #74), and its refusal is this one's. What a canvas that stopped
    /// while it wrote a log anew left beside it is removed. Nothing is read until a session is touched, and the
    /// directory is made, private to its owner, when the first event is appended.
    pub fn open_checked(
        dir: PathBuf,
        wait: Duration,
        check: impl FnOnce() -> Result<(), String>,
    ) -> Result<Self, String> {
        let lock = crate::persist::lock_beside(&dir, "events", wait)?;
        check()?;
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().starts_with(WRITING) {
                    // INTENTIONAL: best effort; one left again is removed at the next start.
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        Ok(Self {
            dir: Some(dir),
            _lock: Some(lock),
            ..Self::default()
        })
    }

    /// The session's log, read from disk the first time.
    fn session(&mut self, session: &Id) -> &mut SessionLog {
        let dir = self.dir.as_deref();
        self.sessions
            .entry(session.clone())
            .or_insert_with(|| SessionLog::load(session, dir))
    }

    /// The session's events after `since`, oldest first, up to the one numbered `upto` when it is given: at most
    /// [`MAX_EVENTS_PAGE`] of them and [`MAX_EVENTS_PAGE_BYTES`] of their JSON, with `next`, the last one's number, or
    /// `since` when there is none; and `dropped`, how many of the events after `since` went unread. A `since` past the
    /// newest event, which a client holds only when the log was cleared, reads as 0, so that no event is missed.
    ///
    /// The page answers an `events` call. Making it gives nothing to the session's agent: its connection tells the log
    /// once it has written it ([`EventLog::written`]).
    pub fn page(&mut self, session: &Id, since: u64, upto: Option<u64>) -> EventPage {
        self.session(session).page(session, since, upto)
    }

    /// The session's page after `since`, as an `events` call's connection writes it and tells the log so: its events
    /// given to the session's agent, which looked now. For tests.
    #[cfg(test)]
    pub fn read(&mut self, session: &Id, since: u64) -> EventPage {
        let page = self.page(session, since, None);
        let events = page
            .events
            .first()
            .zip(page.events.last())
            .map(|(first, last)| (first.seq, last.seq));
        self.written(&Written {
            session: session.clone(),
            events,
        });
        page
    }

    /// Takes what the connection of an `events` call of the session wrote of its answer (canvas #46): the session
    /// looked now, and listens for [`LISTEN_AFTER`]; and the events of the page written, from its first to its last,
    /// are given to the agent, and read from now on ([`crate::heard`]). An empty page and a peek's give none.
    pub fn written(&mut self, written: &Written) {
        let now = Instant::now();
        let log = self.session(&written.session);
        log.looked_at(now);
        if let Some((first, last)) = written.events
            && log.give(first, last, now)
        {
            self.changes += 1;
        }
    }

    /// The number the session's next event takes, its log read from disk the first time: for a chat entry or a note
    /// kept before its event is appended, which keeps the number of its event ([`crate::feeds::send`]).
    pub fn next_seq(&mut self, session: &Id) -> u64 {
        self.session(session).newest + 1
    }

    /// The number of the session's newest event, 0 before the first, its log read from disk the first time: the `next`
    /// a page of the events after it would answer now, so that the events after it are exactly those to come.
    pub fn newest(&mut self, session: &Id) -> u64 {
        self.session(session).newest
    }

    /// Appends an event of the session's board, set off by `by`, answers every call of the session that waits for
    /// one, and sends it to every watch of the session, in this frame. Its number is one more than the session's
    /// newest; the disk failing to keep it is told of in the log, and the event is still read and waited for until
    /// the canvas ends. Answers its number.
    ///
    /// An event of the person's or the stand-in's is unread until it is given to the agent; the item whose press,
    /// click, Enter or choice made it shows its mark until then, and a moment after ([`crate::heard`]).
    pub fn append(&mut self, session: &Id, board: &Id, by: Source, what: Happened) -> u64 {
        let log = self.session(session);
        if matches!(by, Source::Person | Source::StandIn) {
            let seq = log.newest + 1;
            log.unread.insert(seq, board.clone());
            if let Some(item) = what.sent_from() {
                log.sent
                    .insert((board.clone(), item.clone()), Sent { seq, read_at: None });
            }
            self.changes += 1;
        }
        let log = self.session(session);
        let record = Record {
            seq: log.newest + 1,
            time: now(),
            board: board.clone(),
            by,
            what,
        };
        let seq = record.seq;
        let event = self
            .watching
            .contains_key(session)
            .then(|| record.event(session));
        self.session(session).append(session, record);
        self.answer_waiting(session);
        if let Some(event) = event {
            self.send_watching(session, &event);
        }
        seq
    }

    /// Appends a press of the button `item` of the session's board, with the button's `label`, set off by `source`.
    /// Answers its number.
    pub fn press(
        &mut self,
        source: Source,
        session: &Id,
        board: &Id,
        item: &Id,
        label: &str,
    ) -> u64 {
        self.append(
            session,
            board,
            source,
            Happened::Press {
                item: item.clone(),
                label: label.to_owned(),
            },
        )
    }

    /// Keeps a call of the session that found no event after `since`, up to `upto` when it is given, until the
    /// session's next event answers it on `reply`, or `until` passes, after which the connection's thread answers it
    /// itself, or its client goes, as its connection marks it in `caller`. Calls of the session past their deadline
    /// are dropped first, and so is this one when its deadline has passed already.
    pub fn wait(
        &mut self,
        session: &Id,
        (since, upto): (u64, Option<u64>),
        until: Instant,
        reply: mpsc::Sender<Answer>,
        caller: Arc<CallState>,
    ) {
        let now = Instant::now();
        self.session(session);
        self.drop_past(session, now);
        let waiting = self.waiting.entry(session.clone()).or_default();
        if until <= now {
            return;
        }
        waiting.push(Waiter {
            since,
            upto,
            until,
            reply,
            caller,
        });
    }

    /// Answers every call of the session that waits, each with the page after its own `since`, and drops those past
    /// their deadline, which their connections have answered, and those whose clients have gone.
    fn answer_waiting(&mut self, session: &Id) {
        let now = Instant::now();
        self.drop_past(session, now);
        let Some(waiting) = self.waiting.remove(session) else {
            return;
        };
        for waiter in waiting {
            // It listens on until its connection tells the log it wrote the page, a moment from now; a call whose
            // client went listens no more, and is still answered, as a client that closed only its sending side reads
            // its page.
            if !waiter.caller.is_gone() {
                let log = self.session(session);
                log.heard_until = log.heard_until.max(Some(now + WRITTEN_WITHIN));
            }
            let answer = Answer::done(self.page(session, waiter.since, waiter.upto));
            // INTENTIONAL: a client that stopped waiting has nobody left to tell; the event stays in the log.
            let _ = waiter.reply.send(answer);
        }
    }

    /// Drops the session's calls that wait past their deadline, which their connections answered with the empty page
    /// at it; the session looks once a connection tells the log it wrote it ([`EventLog::written`]).
    fn drop_past(&mut self, session: &Id, now: Instant) {
        let Some(waiting) = self.waiting.get_mut(session) else {
            return;
        };
        waiting.retain(|waiter| waiter.until > now);
        if waiting.is_empty() {
            self.waiting.remove(session);
        }
    }

    /// Notes that the client of a call that waits has gone, as its connection marked it ([`CallState`]): the call counts
    /// as waiting no more, nor as listening, which the frame the connection's wake brings shows. It is still answered
    /// as before, at its session's next event or by its connection at its deadline: a client that closed only its
    /// sending side, as `socat` does after a call, reads its page, and for one that closed the whole connection the
    /// write fails, which gives nothing.
    pub fn caller_left(&mut self) {
        self.changes += 1;
    }

    /// Follows the session's events from after `since` on `watch`: hands it the events after `since` that the log
    /// keeps, oldest first, in one [`Backlog`], which its connection's thread makes the lines of, so that none is made
    /// in this frame; and keeps it, so that each new event of the session is sent to it in the frame it is appended.
    /// The events are given to the agent as the connection writes their lines ([`EventLog::hear_watches`]).
    /// Answers where the watch starts, and what it missed: `since`, or 0 when that is past the newest event, as for a
    /// page, and how many of the events after it the log let go unread. The watches whose readers have gone, of every
    /// session, are dropped first; past that, a watch beyond [`MAX_WATCHES`] is refused with [`Code::TooLarge`]. The
    /// events kept are not counted towards [`MAX_WATCH_QUEUE`](symbios_canvas_protocol::MAX_WATCH_QUEUE): the log
    /// keeps at most its own caps of them, and hands them over at once.
    pub fn watch(&mut self, session: &Id, since: u64, watch: Watch) -> Result<Watching, Failure> {
        self.drop_gone();
        let open = self.open_watches();
        if open >= MAX_WATCHES {
            return Err(Failure::new(
                Code::TooLarge,
                format!("the canvas has {open} watches open, its cap of {MAX_WATCHES}"),
                "end a watch first, by closing its connection, then watch again",
            ));
        }
        let log = self.session(session);
        let since = if since > log.newest { 0 } else { since };
        let dropped = log.dropped(since);
        let from = log.kept.partition_point(|(record, _)| record.seq <= since);
        let records: Vec<Arc<Record>> = log
            .kept
            .range(from..)
            .map(|(record, _)| record.clone())
            .collect();
        log.looked_at(Instant::now());
        if !records.is_empty() {
            // INTENTIONAL: a connection that went has nobody to send them to, and the watch is dropped at its next
            // look; one that took them gives them to the agent as it writes them.
            let _ = watch.lines.send(WatchLine::Kept(Backlog {
                session: session.clone(),
                records,
            }));
        }
        self.watching
            .entry(session.clone())
            .or_default()
            .push(watch);
        Ok(Watching { since, dropped })
    }

    /// Sends `event`, the session's newest, to every watch of the session, and lets go of those that fell behind,
    /// whose readers have gone, or whose connections went: none is waited for. Sending gives the agent nothing: the
    /// connection's writing does ([`EventLog::hear_watches`]); a watch let go of ends, which counts as the session
    /// looking.
    fn send_watching(&mut self, session: &Id, event: &Event) {
        self.hear_watches();
        let Some(watching) = self.watching.get_mut(session) else {
            return;
        };
        let json = line_of(event);
        let ending = &mut self.ending;
        let mut ended = false;
        watching.retain(|watch| {
            let sent = !watch.state.is_gone()
                && watch.state.hold_one()
                && watch
                    .lines
                    .send(WatchLine::New {
                        seq: event.seq,
                        json: json.clone(),
                    })
                    .is_ok();
            if !sent {
                ending.push((session.clone(), watch.state.clone()));
                ended = true;
            }
            sent
        });
        if watching.is_empty() {
            self.watching.remove(session);
        }
        if ended && let Some(log) = self.sessions.get_mut(session) {
            log.looked_at(Instant::now());
        }
    }

    /// Gives each session's agent what the connections of its watches wrote since the log last looked (canvas #46):
    /// the events of the lines written, as each watch's state notes them, and the session looked now. A watch the log
    /// let go of is looked at until its connection has ended. In each frame, before its calls, and before a watch is
    /// let go of.
    pub fn hear_watches(&mut self) {
        let now = Instant::now();
        let sessions = &mut self.sessions;
        let mut changed = false;
        for (session, watching) in &self.watching {
            for watch in watching {
                changed |= hear_watch(sessions, session, &watch.state, now);
            }
        }
        self.ending.retain(|(session, state)| {
            // Whether it ended is read first, so that a line written before it ended is taken now.
            let ended = state.has_ended();
            changed |= hear_watch(sessions, session, state, now);
            !ended
        });
        if changed {
            self.changes += 1;
        }
    }

    /// How many watches are open, of every session; those whose readers have gone are dropped first.
    pub fn watchers(&mut self) -> usize {
        self.drop_gone();
        self.open_watches()
    }

    /// Drops every watch whose reader has gone, of every session: its connection's thread ends as its channel goes.
    /// The session of a watch that is dropped looked until then.
    pub fn drop_gone(&mut self) {
        self.hear_watches();
        let sessions = &mut self.sessions;
        let ending = &mut self.ending;
        let now = Instant::now();
        self.watching.retain(|session, watching| {
            let before = watching.len();
            watching.retain(|watch| {
                let gone = watch.state.is_gone();
                if gone {
                    ending.push((session.clone(), watch.state.clone()));
                }
                !gone
            });
            if watching.len() < before
                && let Some(log) = sessions.get_mut(session)
            {
                log.looked_at(now);
            }
            !watching.is_empty()
        });
    }

    /// How many watches the log holds, of every session, those whose readers have gone and that it has not dropped
    /// yet among them.
    pub fn open_watches(&self) -> usize {
        self.watching.values().map(Vec::len).sum()
    }

    /// Ends every watch, as the canvas ends: each connection writes the events it holds, and closes with no line
    /// more.
    pub fn end_watches(&mut self) {
        self.watching.clear();
        self.ending.clear();
    }

    /// How many calls of the session wait.
    #[cfg(test)]
    pub fn waiting(&self, session: &Id) -> usize {
        self.waiting.get(session).map_or(0, Vec::len)
    }

    /// How many times what the window shows of the sessions' sends changed, for the window to ask for another frame
    /// when it changed in a pass.
    pub fn changes(&self) -> u64 {
        self.changes
    }

    /// How the session listens at `now` (canvas #46): the watches of it open, those whose readers have gone not
    /// counted; the calls of it that wait, those whose clients have gone not counted; whether it listens, and when it
    /// stops as time passes; and when it last looked. A call whose wait ran out still listens for [`WRITTEN_WITHIN`],
    /// until its connection tells the log that it wrote the empty page, which counts as a look.
    pub fn listening(&self, session: &Id, now: Instant) -> Listening {
        let watches = self.watching.get(session).map_or(0, |watching| {
            watching
                .iter()
                .filter(|watch| !watch.state.is_gone())
                .count()
        });
        let waiters = self.waiting.get(session).map_or(&[][..], Vec::as_slice);
        let mut waiting = 0;
        let log = self.sessions.get(session);
        let mut until = log.and_then(|log| log.heard_until);
        let looked = log.and_then(|log| log.looked);
        for waiter in waiters.iter().filter(|waiter| !waiter.caller.is_gone()) {
            if waiter.until > now {
                waiting += 1;
            }
            until = until.max(Some(waiter.until + WRITTEN_WITHIN));
        }
        let until = until.filter(|until| *until > now);
        Listening {
            watches,
            waiting,
            listens: watches > 0 || waiting > 0 || until.is_some(),
            ends: until.filter(|_| watches == 0),
            looked,
        }
    }

    /// How the session's board stands with the session's agent at `now`, as the window and the stand-in's page show it
    /// ([`Heard`]), its log read from disk the first time, with what each of the person's and the stand-in's entries
    /// and notes on the board in `owned` says of its event ([`crate::heard::owned`]); and when that next changes as
    /// time passes, if it does: a session that stops listening, a check whose [`CHECK_FOR`] is over, or the session's
    /// line that its agent is at work, which goes by itself (canvas #79).
    pub fn heard(
        &mut self,
        session: &Id,
        board: &Id,
        now: Instant,
        owned: &[(u64, Owned)],
    ) -> (Heard, Option<Instant>) {
        self.session(session);
        let listening = self.listening(session, now);
        let mut next = listening.ends;
        let work = self
            .sessions
            .get(session)
            .and_then(|log| log.work.as_ref())
            .filter(|work| work.until > now);
        if let Some(work) = work {
            next = Some(next.map_or(work.until, |next| next.min(work.until)));
        }
        let working = work.map(|work| work.said.clone());
        let mut marks = HashMap::new();
        let (waiting, receipts) = match self.sessions.get(session) {
            Some(log) => {
                for ((on, item), sent) in &log.sent {
                    if on != board || !log.keeps(sent.seq) {
                        continue;
                    }
                    match sent.read_at {
                        None => {
                            marks.insert(item.clone(), Mark::Ring);
                        }
                        Some(at) if now < at + CHECK_FOR => {
                            marks.insert(item.clone(), Mark::Check);
                            next =
                                Some(next.map_or(at + CHECK_FOR, |next| next.min(at + CHECK_FOR)));
                        }
                        Some(_) => {}
                    }
                }
                let receipts = owned
                    .iter()
                    .filter(|(seq, owned)| log.keeps_as(*seq, board, owned))
                    .map(|(seq, owned)| {
                        let receipt = if log.read.contains(*seq) {
                            "read"
                        } else {
                            "sent"
                        };
                        (*seq, (owned.clone(), receipt))
                    })
                    .collect();
                (
                    log.unread.values().filter(|on| *on == board).count(),
                    receipts,
                )
            }
            None => (0, HashMap::new()),
        };
        let heard = Heard {
            session: session.clone(),
            listening: listening.listens,
            looked: listening.looked,
            waiting,
            receipts,
            marks,
            working,
        };
        (heard, next)
    }

    /// Sets the session's line that its agent is at work (canvas #79), or takes it back: `line` is what the agent
    /// works on, and for how many seconds it expects to, as the protocol's `check_working` checked them; none takes
    /// the line back. A line replaces the one before it, and goes by itself once [`WORK_STANDS`] times those seconds
    /// have passed since `now`. Answers the line as it stands then. It is kept in memory only, makes no event, and
    /// the session's log is read from disk the first time, so that `status` lists the session.
    pub fn work(
        &mut self,
        session: &Id,
        line: Option<(String, u32)>,
        now: Instant,
    ) -> Option<Working> {
        let work = line.map(|(words, secs)| {
            let stands = Duration::from_secs(u64::from(secs) * u64::from(WORK_STANDS));
            let since = self::now();
            Work {
                said: Working {
                    words,
                    since,
                    secs,
                    until: since + stands.as_secs_f64(),
                },
                until: now + stands,
            }
        });
        let log = self.session(session);
        if log.work != work {
            log.work = work;
            self.changes += 1;
        }
        self.working(session, now)
    }

    /// The session changed something, by a request of its agent's that the canvas answered: its line that its agent
    /// is at work goes with it (canvas #79), as the work it named has shown. Answers whether it had one.
    pub fn end_work(&mut self, session: &Id) -> bool {
        let had = self
            .sessions
            .get_mut(session)
            .is_some_and(|log| log.work.take().is_some());
        if had {
            self.changes += 1;
        }
        had
    }

    /// Whether the session's log holds a line that its agent is at work, one whose time has passed included.
    pub fn has_work(&self, session: &Id) -> bool {
        self.sessions
            .get(session)
            .is_some_and(|log| log.work.is_some())
    }

    /// The session's line that its agent is at work, while it stands at `now` (canvas #79): none once
    /// [`WORK_STANDS`] times the seconds it expected have passed.
    pub fn working(&self, session: &Id, now: Instant) -> Option<Working> {
        self.sessions
            .get(session)
            .and_then(|log| log.work.as_ref())
            .filter(|work| work.until > now)
            .map(|work| work.said.clone())
    }

    /// How each session whose log the canvas holds listens, ordered by session, for `status`: the watches open, those
    /// whose readers have gone dropped first, and the calls that wait; the newest event given to its agent, 0 for
    /// none; its log's newest; when it last looked; and its line that its agent is at work, while it stands (canvas
    /// #79).
    pub fn listening_all(&mut self) -> Vec<symbios_canvas_protocol::Listening> {
        self.drop_gone();
        let now = Instant::now();
        let mut sessions: Vec<&Id> = self.sessions.keys().collect();
        sessions.sort();
        sessions
            .into_iter()
            .map(|session| {
                let listening = self.listening(session, now);
                let log = &self.sessions[session];
                symbios_canvas_protocol::Listening {
                    session: session.clone(),
                    watches: u32::try_from(listening.watches).unwrap_or(u32::MAX),
                    waiting: u32::try_from(listening.waiting).unwrap_or(u32::MAX),
                    read: log.read.newest(),
                    newest: log.newest,
                    looked: listening.looked,
                    working: self.working(session, now),
                }
            })
            .collect()
    }

    /// Notes when the window next needs a frame to show how the board in front stands with its agent, as time passes:
    /// none when nothing it shows changes so.
    pub fn wake_window_at(&mut self, at: Option<Instant>) {
        self.window_due = at;
    }

    /// Writes the file of what each session's agent was given, for the sessions whose ranges changed since it was
    /// last written, at most once every [`READ_SAVE_EVERY`] each, or every pause after a failure. Answers when the
    /// next one that waits is due.
    fn save_read(&mut self, now: Instant) -> Option<Instant> {
        let mut due: Option<Instant> = None;
        for (session, log) in &mut self.sessions {
            if !log.read_changed {
                continue;
            }
            let at = log.read_tried.map_or(now, |tried| tried + log.read_pause);
            if at > now {
                due = Some(due.map_or(at, |due| due.min(at)));
                continue;
            }
            log.save_read(session, now);
            if log.read_changed {
                let at = now + log.read_pause;
                due = Some(due.map_or(at, |due| due.min(at)));
            }
        }
        due
    }

    /// Writes the file of what each session's agent was given whose ranges changed since it was last written, the
    /// wait passed over, as the canvas ends.
    fn save_read_at_exit(&mut self) {
        let now = Instant::now();
        for (session, log) in &mut self.sessions {
            if log.read_changed {
                log.save_read(session, now);
            }
        }
    }

    /// Wakes the canvas, through `waker`, at `at`, as an idle canvas draws no frame of its own: a thread sleeps until
    /// then. None starts while one that wakes the canvas by then still sleeps, and the frame it wakes looks again. A
    /// time earlier than the one a thread sleeps until starts another; the first still wakes the canvas at its own
    /// time, a frame more that finds nothing due, or wakes another thread for what is due then.
    fn wake_at(&mut self, at: Instant, now: Instant, waker: &Waker) {
        if self
            .waking
            .is_some_and(|waking| waking > now && waking <= at)
        {
            return;
        }
        let wake = waker.clone();
        let spawned = thread::Builder::new()
            .name("heard-due".into())
            .spawn(move || {
                thread::sleep(at.saturating_duration_since(Instant::now()));
                wake.wake();
            });
        match spawned {
            Ok(_) => self.waking = Some(at),
            Err(error) => warn!(
                "nothing wakes the canvas to keep what the agents were given, or to show that one stopped listening; \
                 the next call or input does: {error}"
            ),
        }
    }

    /// Moves every time the log holds of the sessions' sends and listening back by `by`, as if `by` had passed.
    #[cfg(test)]
    pub fn rewind(&mut self, by: Duration) {
        let back = |at: Instant| at.checked_sub(by).unwrap_or(at);
        for log in self.sessions.values_mut() {
            log.heard_until = log.heard_until.map(back);
            if let Some(work) = &mut log.work {
                work.until = back(work.until);
            }
            for sent in log.sent.values_mut() {
                sent.read_at = sent.read_at.map(back);
            }
        }
        for waiters in self.waiting.values_mut() {
            for waiter in waiters {
                waiter.until = back(waiter.until);
            }
        }
    }
}

/// Keeps on disk, at the end of a frame, what each session's agent was given (canvas #46), at most once a second
/// while it changes ([`READ_SAVE_EVERY`]), and wakes the canvas, through `waker`, when the next write is due, or when
/// the window next needs a frame to show how the board in front stands with its agent ([`EventLog::wake_window_at`]).
/// In the frame the app ends in, every file that waits is written, the wait passed over.
pub fn keep_read(
    mut exits: MessageReader<AppExit>,
    mut events: ResMut<EventLog>,
    waker: Res<Waker>,
) {
    if exits.read().next().is_some() {
        events.save_read_at_exit();
        return;
    }
    let now = Instant::now();
    let due = events.save_read(now);
    let window = events.window_due.filter(|at| *at > now);
    let at = match (due, window) {
        (Some(due), Some(window)) => Some(due.min(window)),
        (due, window) => due.or(window),
    };
    if let Some(at) = at {
        events.wake_at(at, now, &waker);
    }
}

/// The later of `one`, if any, and `other`, two times in seconds since the Unix epoch.
fn later(one: Option<f64>, other: f64) -> f64 {
    one.map_or(other, |one| one.max(other))
}

/// Gives the agent of `session`, in `sessions`, what the connection of the watch whose state is `state` wrote since
/// the log last looked: the session looked at `now`. Answers whether any event was not given before.
fn hear_watch(
    sessions: &mut HashMap<Id, SessionLog>,
    session: &Id,
    state: &WatchState,
    now: Instant,
) -> bool {
    let Some((first, last)) = state.newly_written() else {
        return false;
    };
    let Some(log) = sessions.get_mut(session) else {
        return false;
    };
    log.looked_at(now);
    log.give(first, last, now)
}

/// The send of an item's latest press, click, Enter or choice by the person or the stand-in, for the item's mark
/// ([`crate::heard::Mark`]): its event's number, and when it was given to the agent.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Sent {
    seq: u64,
    read_at: Option<Instant>,
}

/// What a session's file of what its agent was given holds: its format (canvas #74), the session, and the ranges of
/// numbers.
#[derive(Serialize)]
struct ReadOut<'a> {
    format: u32,
    session: &'a Id,
    read: &'a Ranges,
}

/// What a file of what a session's agent was given is read as.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadIn {
    #[serde(
        rename = "format",
        default = "crate::format::first",
        deserialize_with = "crate::format::known"
    )]
    _format: u32,
    session: Id,
    read: Vec<[u64; 2]>,
}

/// The bytes of the regular file at `path`, of which at most [`READ_FILE_MOST`] are read: an error for one that is
/// none, such as a pipe or a directory, which would hold the frame up or not read, and for one that holds more.
fn read_capped(path: &Path) -> io::Result<Vec<u8>> {
    let not_a_file = || io::Error::other("it is no regular file");
    if !fs::metadata(path)?.is_file() {
        return Err(not_a_file());
    }
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(not_a_file());
    }
    let mut bytes = Vec::new();
    file.take(READ_FILE_MOST + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > READ_FILE_MOST {
        return Err(io::Error::other(format!(
            "it holds more than {READ_FILE_MOST} bytes, more than the ranges of the events a log keeps can take"
        )));
    }
    Ok(bytes)
}

/// The JSON line of `event`, without its line end, as a watch sends it: once for every watch of its session.
fn line_of(event: &Event) -> Arc<str> {
    json_of(event).into()
}

/// The JSON of `event`, as an `events` page holds it.
fn json_of(event: &Event) -> String {
    // INTENTIONAL: an event of ids, numbers and strings always writes.
    serde_json::to_string(event).unwrap_or_default()
}

/// The events a session's log kept after a watch's `since` as the watch began, oldest first, as the log keeps them:
/// handed to the watch's connection in one message, which makes each into its line as it writes it
/// ([`Self::lines`]), so that the frame the watch is answered in makes none, and the watch shares the log's events
/// rather than holding a copy.
#[derive(Debug, PartialEq)]
pub struct Backlog {
    session: Id,
    records: Vec<Arc<Record>>,
}

impl Backlog {
    /// Each event's number, and its JSON as an `events` page holds it, without a line end, made as it is asked for.
    pub fn lines(&self) -> impl Iterator<Item = (u64, String)> + '_ {
        self.records
            .iter()
            .map(|record| (record.seq, json_of(&record.event(&self.session))))
    }
}

/// Makes the directory of the log's file at `path`, private to its owner, when it is missing.
fn make_dir(path: &Path) -> io::Result<()> {
    match path.parent() {
        Some(dir) => fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir),
        None => Ok(()),
    }
}

/// Writes the ranges `read` of `session` to the file at `path`, beside its place and moved there, private to its
/// owner, its directory made when missing.
fn write_read(path: &Path, session: &Id, read: &Ranges) -> io::Result<()> {
    make_dir(path)?;
    let dir = path.parent().unwrap_or(Path::new("."));
    let json = serde_json::to_vec(&ReadOut {
        format: crate::format::FORMAT,
        session,
        read,
    })
    .map_err(io::Error::other)?;
    let writing = dir.join(format!(
        "{WRITING}{}-{}",
        process::id(),
        WRITTEN.fetch_add(1, Ordering::Relaxed)
    ));
    let written = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&writing)
        .and_then(|mut file| file.write_all(&json))
        .and_then(|()| fs::rename(&writing, path));
    if written.is_err() {
        // INTENTIONAL: best effort; one left is removed at the next start.
        let _ = fs::remove_file(&writing);
    }
    written
}

/// The time now in seconds since the Unix epoch, to the millisecond: an event's `time`, and a note's.
pub(crate) fn now() -> f64 {
    let millis = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    // A count of milliseconds stays exact in a 64-bit float for some 285,000 years.
    millis as f64 / 1000.0
}

/// One session's log: the events it keeps, newest last, and its file.
#[derive(Debug, Default)]
struct SessionLog {
    /// Its file; none for a log kept in memory only, as in tests, or for one whose file could neither be read nor
    /// set aside, which is not written over.
    path: Option<PathBuf>,
    /// The file, opened to append to once an event was appended.
    file: Option<File>,
    /// The events it keeps, oldest first, each with the bytes of its line; shared with the watches that began while
    /// it kept them, which have yet to send them ([`Backlog`]).
    kept: VecDeque<(Arc<Record>, usize)>,
    /// The bytes of the lines of the events it keeps, together.
    kept_bytes: usize,
    /// The newest event's number; 0 before the first.
    newest: u64,
    /// The lines in its file, the events it no longer keeps and those that do not read among them.
    file_lines: usize,
    /// The bytes in its file.
    file_bytes: usize,
    /// Whether its file ends in a line cut short, which the next line appended must end first, so that the two do
    /// not read as one.
    torn: bool,
    /// Whether its file lacks events it keeps, as one failed to be written: the next event writes the file anew from
    /// what it keeps, in place of appending to it.
    behind: bool,
    /// How long it waited to write its file anew after the last failure to; zero when the last one did not fail.
    rewrite_pause: Duration,
    /// Before when its file is not written anew again, after a failure to.
    rewrite_after: Option<Instant>,
    /// The numbers of the events the canvas gave the session's agent (canvas #46), never fewer but for those below the
    /// oldest event the log keeps; given only once written to the agent's connection.
    read: Ranges,
    /// The file `read` is kept in, beside the log's; none for a log kept in memory only, or for one whose file could
    /// neither be read nor set aside, which is not written over.
    read_path: Option<PathBuf>,
    /// Whether `read` changed since its file was last written.
    read_changed: bool,
    /// When its file was last written, or tried.
    read_tried: Option<Instant>,
    /// How long after the last try it is written again while it changes: [`READ_SAVE_EVERY`], doubled after each
    /// failure up to [`REWRITE_PAUSE_MOST`].
    read_pause: Duration,
    /// The events of the person's and the stand-in's not given to the agent yet, by number, each with its board.
    unread: BTreeMap<u64, Id>,
    /// The latest send of each item by the person or the stand-in, by board and item, kept in memory only.
    sent: HashMap<(Id, Id), Sent>,
    /// Until when the session listens after its last `events` answer.
    heard_until: Option<Instant>,
    /// When the session last looked, in seconds since the Unix epoch; none when it has not since the canvas started.
    looked: Option<f64>,
    /// The session's line that its agent is at work (canvas #79), kept in memory only; none while it has none. One
    /// whose time has passed stays until the next line or the session's next change, and shows no more.
    work: Option<Work>,
}

/// A session's line that its agent is at work (canvas #79), as its log keeps it.
#[derive(Debug, Clone, PartialEq)]
struct Work {
    /// What the agent said, and when, as `working` answers it and `status` reports it.
    said: Working,
    /// When the line goes by itself.
    until: Instant,
}

impl SessionLog {
    /// The session's log, read from its file in `dir`: each line that reads, in order, its numbers rising; a line
    /// that does not read, or does not number past the one before, is passed over with a warning. A file that cannot
    /// be read is read again a few times, and then set aside, and the log starts empty; one that cannot be set aside
    /// either is not written over, and the session's events are kept in memory only until the canvas ends.
    ///
    /// What the session's agent was given is read from its own file beside the log ([`SessionLog::load_read`]).
    fn load(session: &Id, dir: Option<&Path>) -> Self {
        let mut log = Self::load_events(session, dir);
        if let Some(dir) = dir {
            log.load_read(session, dir);
        }
        log
    }

    /// The session's log, its events read from its file in `dir`, as [`SessionLog::load`] reads them.
    fn load_events(session: &Id, dir: Option<&Path>) -> Self {
        let Some(dir) = dir else {
            return Self::default();
        };
        let path = dir.join(format!("{session}.{EXTENSION}"));
        let mut read = fs::read(&path);
        for _ in 0..READ_RETRIES {
            match &read {
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    thread::sleep(READ_RETRY_PAUSE);
                    read = fs::read(&path);
                }
                _ => break,
            }
        }
        let bytes = match read {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Self {
                    path: Some(path),
                    ..Self::default()
                };
            }
            Err(error) => return Self::set_aside(session, dir, path, &error),
        };
        let mut log = Self {
            path: Some(path),
            file_bytes: bytes.len(),
            torn: !bytes.is_empty() && !bytes.ends_with(b"\n"),
            ..Self::default()
        };
        let mut passed_over = 0;
        for line in bytes
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
        {
            log.file_lines += 1;
            match serde_json::from_slice::<Record>(line) {
                Ok(record) if record.seq > log.newest => {
                    log.newest = record.seq;
                    log.keep(record, line.len() + 1);
                }
                Ok(_) | Err(_) => passed_over += 1,
            }
        }
        if passed_over > 0 {
            warn!(
                "the event log of session {session}: {passed_over} of its {} lines do not read, or are out of order, \
                 and are passed over",
                log.file_lines
            );
        }
        log
    }

    /// Reads what the session's agent was given from its file in `dir`, `<session>.read.json`, kept to the numbers
    /// of the events the log holds now, from its oldest to its newest, and counts the person's and the stand-in's
    /// events the log keeps that are not among them as unread, each item whose latest send is one of them marked
    /// ([`crate::heard::Mark::Ring`]). A file that does not read, holds another session's, is
    /// no regular file, holds more than [`READ_FILE_MOST`] bytes, or more than [`READ_RANGES_MOST`] ranges, which no
    /// log needs, is set aside as a log that cannot be read is, and the session starts with none given; one that
    /// cannot be set aside either is not written over, and what the agent is given is kept in memory only until the
    /// canvas ends.
    fn load_read(&mut self, session: &Id, dir: &Path) {
        let path = dir.join(format!("{session}.{READ_EXTENSION}"));
        self.read_pause = READ_SAVE_EVERY;
        let (oldest, newest) = (
            self.kept
                .front()
                .map_or(self.newest + 1, |(oldest, _)| oldest.seq),
            self.newest,
        );
        let read = match read_capped(&path) {
            Ok(bytes) => serde_json::from_slice::<ReadIn>(&bytes)
                .map_err(|error| error.to_string())
                .and_then(|file| {
                    if file.session != *session {
                        Err(format!("it holds what session {} was given", file.session))
                    } else if file.read.len() > READ_RANGES_MOST {
                        Err(format!(
                            "it holds {} ranges, more than the {READ_RANGES_MOST} the events a log keeps can make",
                            file.read.len()
                        ))
                    } else {
                        Ranges::of(&file.read, oldest, newest)
                    }
                }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Ranges::default()),
            Err(error) => Err(error.to_string()),
        };
        match read {
            Ok(read) => {
                self.read = read;
                self.read_path = Some(path);
            }
            Err(error) => {
                let aside = dir.join(format!(
                    "{SET_ASIDE}{session}-{}-{}.{READ_EXTENSION}",
                    process::id(),
                    WRITTEN.fetch_add(1, Ordering::Relaxed)
                ));
                match fs::rename(&path, &aside) {
                    Ok(()) => {
                        warn!(
                            "what the agent of session {session} was given does not read, and the session starts with \
                             none given; what was there is kept at {}: {error}",
                            aside.display()
                        );
                        self.read_path = Some(path);
                    }
                    Err(set_aside) => warn!(
                        "what the agent of session {session} was given, at {}, does not read ({error}), nor could it \
                         be set aside ({set_aside}): what it is given is kept in memory only until the canvas ends",
                        path.display()
                    ),
                }
            }
        }
        // Each item's latest send among the events kept, as `append` keeps it, so that an item whose latest send is
        // unread shows its ring again; one whose latest send was read before shows nothing, its check long over.
        let mut latest: HashMap<(Id, Id), u64> = HashMap::new();
        for (record, _) in &self.kept {
            if matches!(record.by, Source::Person | Source::StandIn) {
                if !self.read.contains(record.seq) {
                    self.unread.insert(record.seq, record.board.clone());
                }
                if let Some(item) = record.what.sent_from() {
                    latest.insert((record.board.clone(), item.clone()), record.seq);
                }
            }
        }
        for (sent_on, seq) in latest {
            if !self.read.contains(seq) {
                self.sent.insert(sent_on, Sent { seq, read_at: None });
            }
        }
    }

    /// Gives the events numbered `from` to `to`, both in, to the session's agent at `now`: they are read from now on,
    /// none of them waits unread, and each item whose latest send is among them shows its check from now. Answers
    /// whether any was not given before.
    fn give(&mut self, from: u64, to: u64, now: Instant) -> bool {
        if !self.read.add(from, to) {
            return false;
        }
        self.read_changed = true;
        let given: Vec<u64> = self.unread.range(from..=to).map(|(seq, _)| *seq).collect();
        for seq in given {
            self.unread.remove(&seq);
        }
        for sent in self.sent.values_mut() {
            if sent.read_at.is_none() && (from..=to).contains(&sent.seq) {
                sent.read_at = Some(now);
            }
        }
        true
    }

    /// The session's agent looked at `now`: in an `events` answer written, in the lines a watch wrote, or a watch
    /// that ended. It listens for [`LISTEN_AFTER`] after, so that a session listens exactly while a watch of it is
    /// open, a call of it waits, or less than that has passed since it last looked, as `status` reports it.
    fn looked_at(&mut self, now: Instant) {
        self.heard_until = self.heard_until.max(Some(now + LISTEN_AFTER));
        self.looked = Some(later(self.looked, self::now()));
    }

    /// Whether the log keeps the event numbered `seq`.
    fn keeps(&self, seq: u64) -> bool {
        self.kept_record(seq).is_some()
    }

    /// The event numbered `seq`, when the log keeps it.
    fn kept_record(&self, seq: u64) -> Option<&Record> {
        let at = self.kept.partition_point(|(record, _)| record.seq < seq);
        self.kept
            .get(at)
            .map(|(record, _)| &**record)
            .filter(|record| record.seq == seq)
    }

    /// Whether the log keeps, under the number `seq`, the event of `owned`, an entry or a note on `board` by the person
    /// or the stand-in: not when it let that event go, nor when it started anew and the number is another event's.
    fn keeps_as(&self, seq: u64, board: &Id, owned: &Owned) -> bool {
        self.kept_record(seq).is_some_and(|record| {
            record.board == *board
                && matches!(record.by, Source::Person | Source::StandIn)
                && record.what.is(owned)
        })
    }

    /// Writes what the session's agent was given to its file, beside its place and moved there, private to its owner;
    /// a failure is told of in the log, and tried again after a pause that doubles with each failure.
    fn save_read(&mut self, session: &Id, now: Instant) {
        self.read_tried = Some(now);
        let Some(path) = self.read_path.clone() else {
            self.read_changed = false;
            return;
        };
        match write_read(&path, session, &self.read) {
            Ok(()) => {
                self.read_changed = false;
                self.read_pause = READ_SAVE_EVERY;
            }
            Err(error) => {
                self.read_pause = (self.read_pause * 2).clamp(READ_SAVE_EVERY, REWRITE_PAUSE_MOST);
                warn!(
                    "what the agent of session {session} was given could not be kept on disk, and is tried again in \
                     {} s: {error}",
                    self.read_pause.as_secs()
                );
            }
        }
    }

    /// The log of a session whose file at `path` could not be read: the file set aside in `dir`, and the log empty.
    fn set_aside(session: &Id, dir: &Path, path: PathBuf, error: &io::Error) -> Self {
        let aside = dir.join(format!(
            "{SET_ASIDE}{session}-{}-{}.{EXTENSION}",
            process::id(),
            WRITTEN.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::rename(&path, &aside) {
            Ok(()) => {
                warn!(
                    "the event log of session {session} could not be read, and starts anew; what was there is kept \
                     at {}: {error}",
                    aside.display()
                );
                Self {
                    path: Some(path),
                    ..Self::default()
                }
            }
            Err(set_aside) => {
                warn!(
                    "the event log of session {session} at {} could not be read ({error}), nor set aside \
                     ({set_aside}): its events are kept in memory only until the canvas ends",
                    path.display()
                );
                Self::default()
            }
        }
    }

    /// Keeps `record`, whose line takes `bytes`, as the newest, and lets go of the oldest past the caps, the newest
    /// always kept, and with them what the canvas holds of them ([`SessionLog::forget_below`]).
    fn keep(&mut self, record: Record, bytes: usize) {
        self.kept.push_back((Arc::new(record), bytes));
        self.kept_bytes += bytes;
        let mut let_go = false;
        while self.kept.len() > 1
            && (self.kept.len() > MAX_EVENTS_KEPT || self.kept_bytes > MAX_EVENTS_KEPT_BYTES)
        {
            if let Some((_, gone)) = self.kept.pop_front() {
                self.kept_bytes -= gone;
                let_go = true;
            }
        }
        if let_go && let Some((oldest, _)) = self.kept.front() {
            let oldest = oldest.seq;
            self.forget_below(oldest);
        }
    }

    /// Lets go of what the canvas holds of the events below `oldest`, which the log no longer keeps: the numbers given
    /// below it, the events unread below it, which no agent can read now, and the marks of their items, which show
    /// nothing of an event the log let go.
    fn forget_below(&mut self, oldest: u64) {
        if self
            .unread
            .first_key_value()
            .is_some_and(|(seq, _)| *seq < oldest)
        {
            self.unread = self.unread.split_off(&oldest);
        }
        self.sent.retain(|_, sent| sent.seq >= oldest);
        self.read.trim_below(oldest);
    }

    /// Appends `record` to the log, and to its file; writes the file anew once it holds twice what the log keeps, or
    /// in place of appending while the file lacks events the log keeps. After a failure to write it anew, the file is
    /// not written anew again for a pause, which doubles with each failure up to [`REWRITE_PAUSE_MOST`]; while the
    /// file lacks events, the events of that pause are kept in memory only until it can be written anew.
    fn append(&mut self, session: &Id, record: Record) {
        let line = record.line();
        self.newest = record.seq;
        let bytes = line.len();
        self.keep(record, bytes);
        if self.path.is_none() {
            return;
        }
        let paused = self
            .rewrite_after
            .is_some_and(|after| Instant::now() < after);
        if self.behind {
            if !paused {
                self.rewrite(session);
            }
            return;
        }
        if let Err(error) = self.write(&line) {
            self.behind = true;
            warn!(
                "event {} of session {session} could not be written to its log, and is kept in memory until the \
                 log is written anew from memory, at a later event: {error}",
                self.newest
            );
            return;
        }
        self.file_lines += 1;
        self.file_bytes += bytes;
        if !paused
            && (self.file_lines > 2 * MAX_EVENTS_KEPT
                || self.file_bytes > 2 * MAX_EVENTS_KEPT_BYTES)
        {
            self.rewrite(session);
        }
    }

    /// Writes the file anew ([`Self::write_anew`]); after a failure, not again for a pause that doubles with each
    /// failure.
    fn rewrite(&mut self, session: &Id) {
        match self.write_anew() {
            Ok(()) => {
                self.behind = false;
                self.rewrite_pause = Duration::ZERO;
                self.rewrite_after = None;
            }
            Err(error) => {
                self.rewrite_pause = if self.rewrite_pause.is_zero() {
                    REWRITE_PAUSE_FIRST
                } else {
                    (self.rewrite_pause * 2).min(REWRITE_PAUSE_MOST)
                };
                self.rewrite_after = Some(Instant::now() + self.rewrite_pause);
                let meanwhile = if self.behind {
                    "its newest events are kept in memory only"
                } else {
                    "it grows on"
                };
                warn!(
                    "the event log of session {session} could not be written anew, and is tried again at an event \
                     {} s or more from now; until then {meanwhile}: {error}",
                    self.rewrite_pause.as_secs()
                );
            }
        }
    }

    /// Writes `line` at the end of the log's file, opened the first time, the line cut short at its end ended first.
    /// A failure once the file is open leaves it ending in a line cut short, as far as the log can tell.
    fn write(&mut self, line: &[u8]) -> io::Result<()> {
        let file = match &mut self.file {
            Some(file) => file,
            None => {
                let path = self
                    .path
                    .as_deref()
                    .ok_or_else(|| io::Error::other("no file"))?;
                make_dir(path)?;
                self.file.insert(
                    fs::OpenOptions::new()
                        .append(true)
                        .create(true)
                        .mode(0o600)
                        .open(path)?,
                )
            }
        };
        if self.torn {
            file.write_all(b"\n")?;
            self.torn = false;
            self.file_bytes += 1;
        }
        let written = file.write_all(line);
        if written.is_err() {
            self.torn = true;
        }
        written
    }

    /// Writes the events the log keeps to a new file beside its place, synced to the disk, and moves it there, in
    /// place of the file that held the ones it let go of too, or lacked some it keeps.
    fn write_anew(&mut self) -> io::Result<()> {
        let path = self
            .path
            .clone()
            .ok_or_else(|| io::Error::other("no file"))?;
        make_dir(&path)?;
        let dir = path.parent().unwrap_or(Path::new("."));
        let writing = dir.join(format!(
            "{WRITING}{}-{}",
            process::id(),
            WRITTEN.fetch_add(1, Ordering::Relaxed)
        ));
        let mut lines = Vec::with_capacity(self.kept_bytes);
        for (record, _) in &self.kept {
            lines.extend(record.line());
        }
        let written = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&writing)
            .and_then(|mut file| file.write_all(&lines).and_then(|()| file.sync_all()))
            .and_then(|()| fs::rename(&writing, &path));
        if written.is_err() {
            // INTENTIONAL: best effort; the log goes on in the file it had.
            let _ = fs::remove_file(&writing);
            return written;
        }
        // INTENTIONAL: best effort; the move is kept on disk with the directory's next sync if not now.
        let _ = File::open(dir).and_then(|dir| dir.sync_all());
        self.file = None;
        self.torn = false;
        self.file_lines = self.kept.len();
        self.file_bytes = lines.len();
        Ok(())
    }

    /// How many of the events after `since` the log let go of unread.
    fn dropped(&self, since: u64) -> u64 {
        self.kept.front().map_or(0, |(oldest, _)| {
            oldest.seq.saturating_sub(since.saturating_add(1))
        })
    }

    /// The events after `since`, up to `upto` when it is given, as [`EventLog::page`] gives them.
    fn page(&self, session: &Id, since: u64, upto: Option<u64>) -> EventPage {
        let since = if since > self.newest { 0 } else { since };
        let dropped = self.dropped(since);
        let from = self.kept.partition_point(|(record, _)| record.seq <= since);
        let mut events = Vec::new();
        // The list's brackets, and each event with the comma after it, the last one's in place of the bracket.
        let mut bytes = 1;
        for (record, _) in self.kept.range(from..) {
            if upto.is_some_and(|upto| record.seq > upto) {
                break;
            }
            let event = record.event(session);
            let more = serde_json::to_vec(&event).map_or(0, |json| json.len()) + 1;
            if events.len() == MAX_EVENTS_PAGE
                || (!events.is_empty() && bytes + more > MAX_EVENTS_PAGE_BYTES)
            {
                break;
            }
            bytes += more;
            events.push(event);
        }
        let next = events.last().map_or(since, |event| event.seq);
        EventPage {
            events,
            next,
            dropped,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use symbios_canvas_protocol::{By, MAX_WATCH_QUEUE};

    use super::*;
    use crate::control::tests::TestDir;

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    fn press(log: &mut EventLog, session: &str, item: &str) -> u64 {
        log.append(
            &id(session),
            &id("song"),
            Source::StandIn,
            Happened::Press {
                item: id(item),
                label: format!("Press {item}"),
            },
        )
    }

    fn seqs(page: &EventPage) -> Vec<u64> {
        page.events.iter().map(|event| event.seq).collect()
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn events_are_appended_numbered_from_1_and_go_on_after_a_restart_which_reads_the_file_back() {
        let dir = TestDir::new("events-restart");
        let events = dir.join("state").join("events");
        let mut log = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        let before = log.page(&id("s1"), 0, None);
        let made_before = events.exists();

        let first = press(&mut log, "s1", "play");
        let second = log.append(
            &id("s1"),
            &id("song"),
            Source::Person,
            Happened::Press {
                item: id("stop"),
                label: "Stop".into(),
            },
        );
        let page = log.page(&id("s1"), 0, None);
        drop(log);
        let mut restarted = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        let back = restarted.page(&id("s1"), 0, None);
        let third = press(&mut restarted, "s1", "play");

        assert!(before.events.is_empty() && before.next == 0 && before.dropped == 0);
        assert!(!made_before, "nothing is written before the first event");
        assert_eq!((first, second, third), (1, 2, 3));
        assert_eq!(seqs(&page), [1, 2]);
        assert_eq!(page.next, 2);
        let event = &page.events[1];
        assert_eq!(event.session, id("s1"));
        assert_eq!(event.board, id("song"));
        assert_eq!(event.by, By::Person);
        assert_eq!(
            event.what,
            EventKind::Press {
                item: id("stop"),
                label: "Stop".into()
            }
        );
        assert_eq!(page.events[0].by, By::StandIn);
        let time = event.time;
        assert!(time > 1.7e9 && (time * 1000.0).fract() == 0.0, "{time}");
        assert_eq!(back, page, "read back as it was written");
        assert_eq!(seqs(&restarted.page(&id("s1"), 2, None)), [3]);
        assert_eq!(mode(&events), 0o700);
        assert_eq!(mode(&events.join("s1.jsonl")), 0o600);
        assert_eq!(
            fs::read_to_string(events.join("s1.jsonl"))
                .unwrap()
                .lines()
                .count(),
            3
        );
    }

    #[test]
    fn a_notes_event_is_kept_with_its_place_and_reads_back_after_a_restart() {
        let dir = TestDir::new("events-notes");
        let events = dir.join("state").join("events");
        let mut log = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        let note = |note, item: Option<&str>, point| Happened::Note {
            note,
            item: item.map(id),
            point,
            at: None,
            node: None,
            text: "Less shine here.".into(),
        };

        log.append(
            &id("s1"),
            &id("review"),
            Source::Person,
            note(1, None, None),
        );
        log.append(
            &id("s1"),
            &id("review"),
            Source::StandIn,
            note(2, Some("photo"), Some([240, 160])),
        );
        // A note at a point of a scene, and a click on one whose `send` carries all a pick gives (canvas #23).
        log.append(
            &id("s1"),
            &id("review"),
            Source::Person,
            Happened::Note {
                note: 3,
                item: Some(id("chair")),
                point: None,
                at: Some([0.25, 1.0, -0.5]),
                node: Some(id("seat")),
                text: "Less shine here.".into(),
            },
        );
        let picked = Happened::Send {
            what: id("spot"),
            values: State::new(),
            item: Some(id("chair")),
            label: None,
            point: Some(Point::Scene([0.25, 1.0, -0.5])),
            shape: None,
            node: Some(id("seat")),
            normal: Some(Box::new([0.0, 1.0, 0.0])),
            mesh: Some("Seat".into()),
            link: None,
            key: None,
            when: None,
            clock: None,
            beat: None,
            at: Some(Box::new([0.25, 0.2, 0.0])),
        };
        log.append(&id("s1"), &id("review"), Source::Person, picked);
        let page = log.page(&id("s1"), 0, None);
        drop(log);
        let back = EventLog::open(events.clone(), Duration::ZERO)
            .unwrap()
            .page(&id("s1"), 0, None);

        assert_eq!(
            page.events[1].what,
            EventKind::Note {
                note: 2,
                item: Some(id("photo")),
                point: Some([240, 160]),
                at: None,
                node: None,
                text: "Less shine here.".into()
            }
        );
        assert_eq!(
            serde_json::to_value(&page.events[2]).unwrap()["payload"],
            serde_json::json!({"note": 3, "item": "chair", "at": [0.25, 1.0, -0.5], "node": "seat",
                               "text": "Less shine here."})
        );
        assert_eq!(
            serde_json::to_value(&page.events[3]).unwrap()["payload"],
            serde_json::json!({"what": "spot", "values": {}, "item": "chair", "point": [0.25, 1.0, -0.5],
                               "node": "seat", "normal": [0.0, 1.0, 0.0], "mesh": "Seat", "at": [0.25, 0.2, 0.0]})
        );
        assert_eq!(
            (page.events[0].by, page.events[1].by),
            (By::Person, By::StandIn)
        );
        assert_eq!(back, page, "read back as it was written");
        let line = fs::read_to_string(events.join("s1.jsonl")).unwrap();
        assert!(
            line.lines()
                .next()
                .unwrap()
                .contains(r#""what":{"note":{"note":1,"text":"Less shine here."}}"#),
            "{line}"
        );
    }

    #[test]
    fn a_rating_is_kept_with_its_revision_and_reads_back_after_a_restart() {
        let dir = TestDir::new("events-ratings");
        let events = dir.join("state").join("events");
        let mut log = EventLog::open(events.clone(), Duration::ZERO).unwrap();

        log.append(
            &id("s1"),
            &id("plan"),
            Source::Person,
            Happened::Rating {
                helpful: true,
                revision: 3,
            },
        );
        log.append(
            &id("s1"),
            &id("plan"),
            Source::StandIn,
            Happened::Rating {
                helpful: false,
                revision: 4,
            },
        );
        let page = log.page(&id("s1"), 0, None);
        drop(log);
        let back = EventLog::open(events.clone(), Duration::ZERO)
            .unwrap()
            .page(&id("s1"), 0, None);

        let seen: Vec<(By, EventKind)> = page
            .events
            .iter()
            .map(|event| (event.by, event.what.clone()))
            .collect();
        assert_eq!(
            seen,
            [
                (
                    By::Person,
                    EventKind::Rating {
                        helpful: true,
                        revision: 3
                    }
                ),
                (
                    By::StandIn,
                    EventKind::Rating {
                        helpful: false,
                        revision: 4
                    }
                )
            ]
        );
        assert_eq!(back, page, "read back as it was written");
        let line = fs::read_to_string(events.join("s1.jsonl")).unwrap();
        assert!(
            line.contains(r#""what":{"rating":{"helpful":true,"revision":3}}"#),
            "{line}"
        );
    }

    #[test]
    fn a_session_reads_only_its_own_events() {
        let dir = TestDir::new("events-sessions");
        let mut log = EventLog::open(dir.join("events"), Duration::ZERO).unwrap();

        press(&mut log, "s1", "play");
        press(&mut log, "s2", "play");
        press(&mut log, "s2", "stop");
        press(&mut log, "s1", "stop");

        let one = log.page(&id("s1"), 0, None);
        let two = log.page(&id("s2"), 0, None);
        assert_eq!(seqs(&one), [1, 2], "each session numbers its own");
        assert_eq!(seqs(&two), [1, 2]);
        assert!(one.events.iter().all(|event| event.session == id("s1")));
        assert!(two.events.iter().all(|event| event.session == id("s2")));
        let items = |page: &EventPage| -> Vec<String> {
            page.events
                .iter()
                .map(|event| match &event.what {
                    EventKind::Press { item, .. } => item.to_string(),
                    other => panic!("{other:?}"),
                })
                .collect()
        };
        assert_eq!(items(&one), ["play", "stop"]);
        assert_eq!(items(&two), ["play", "stop"]);
        assert!(log.page(&id("s3"), 0, None).events.is_empty());
        assert!(dir.join("events").join("s1.jsonl").exists());
        assert!(!dir.join("events").join("s3.jsonl").exists());
    }

    #[test]
    fn a_session_keeps_its_newest_events_by_count_and_says_how_many_after_since_were_dropped() {
        let dir = TestDir::new("events-count");
        let events = dir.join("events");
        let mut log = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        let total = 2 * MAX_EVENTS_KEPT + 5;
        for _ in 0..total {
            press(&mut log, "s1", "play");
        }
        let file = events.join("s1.jsonl");
        let lines = fs::read_to_string(&file).unwrap().lines().count();

        let page = log.page(&id("s1"), 0, None);
        let total = total as u64;
        let oldest = total - MAX_EVENTS_KEPT as u64 + 1;
        assert_eq!(page.events[0].seq, oldest, "the newest are kept");
        assert_eq!(page.dropped, oldest - 1);
        assert_eq!(log.page(&id("s1"), 3, None).dropped, oldest - 4);
        assert_eq!(log.page(&id("s1"), oldest - 1, None).dropped, 0);
        assert_eq!(log.page(&id("s1"), total - 1, None).dropped, 0);
        // Written anew once it held twice what is kept: the kept ones, and those appended since.
        assert!(
            lines > MAX_EVENTS_KEPT && lines <= 2 * MAX_EVENTS_KEPT,
            "{lines} lines"
        );
        drop(log);
        let mut back = EventLog::open(events, Duration::ZERO).unwrap();
        let read = back.page(&id("s1"), 0, None);
        assert_eq!(read.events[0].seq, oldest);
        assert_eq!(read.dropped, oldest - 1);
        assert_eq!(press(&mut back, "s1", "play"), total + 1);
    }

    #[test]
    fn a_session_keeps_at_most_its_cap_of_bytes_of_events() {
        let mut log = EventLog::default();
        let label = "x".repeat(4_000);
        let mut line = 0;
        for _ in 0..3_000 {
            let seq = log.append(
                &id("s1"),
                &id("song"),
                Source::Person,
                Happened::Press {
                    item: id("play"),
                    label: label.clone(),
                },
            );
            line = log.sessions[&id("s1")].kept.back().unwrap().1;
            assert!(seq > 0);
        }
        let session = &log.sessions[&id("s1")];
        assert!(session.kept_bytes <= MAX_EVENTS_KEPT_BYTES);
        assert!(
            session.kept_bytes + line > MAX_EVENTS_KEPT_BYTES,
            "as many as fit"
        );
        assert!(session.kept.len() < MAX_EVENTS_KEPT);
        let page = log.page(&id("s1"), 0, None);
        let kept = log.sessions[&id("s1")].kept.len() as u64;
        assert_eq!(page.dropped, 3_000 - kept);
        assert_eq!(page.events[0].seq, 3_000 - kept + 1);
    }

    #[test]
    fn a_line_cut_short_or_that_does_not_read_is_passed_over_and_the_next_event_starts_a_line_of_its_own()
     {
        let dir = TestDir::new("events-torn");
        let events = dir.join("events");
        let mut log = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        press(&mut log, "s1", "play");
        press(&mut log, "s1", "stop");
        drop(log);
        let file = events.join("s1.jsonl");
        let mut written = fs::read(&file).unwrap();
        written.extend(b"not an event\n");
        // The third event, cut short as the canvas stopped.
        written
            .extend(br#"{"seq":3,"time":1765400000.5,"board":"song","by":"person","what":{"pre"#);
        fs::write(&file, written).unwrap();

        let mut back = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        let page = back.page(&id("s1"), 0, None);
        let next = press(&mut back, "s1", "again");
        drop(back);
        let mut again = EventLog::open(events, Duration::ZERO).unwrap();

        assert_eq!(seqs(&page), [1, 2]);
        assert_eq!(
            next, 3,
            "the number of the line cut short was never answered"
        );
        assert_eq!(seqs(&again.page(&id("s1"), 0, None)), [1, 2, 3]);
        let text = fs::read_to_string(&file).unwrap();
        assert!(
            text.ends_with("\"again\",\"label\":\"Press again\"}}}\n"),
            "{text}"
        );
    }

    #[test]
    fn a_since_past_the_newest_event_reads_as_0() {
        let mut log = EventLog::default();
        assert_eq!(log.page(&id("s1"), 41, None).next, 0, "an empty log");
        press(&mut log, "s1", "play");
        press(&mut log, "s1", "stop");

        let past = log.page(&id("s1"), 41, None);
        let newest = log.page(&id("s1"), 2, None);

        assert_eq!(seqs(&past), [1, 2]);
        assert_eq!((past.next, past.dropped), (2, 0));
        assert!(newest.events.is_empty());
        assert_eq!((newest.next, newest.dropped), (2, 0));
    }

    #[test]
    fn a_page_holds_at_most_its_cap_of_events_and_of_bytes_and_next_says_where_the_next_begins() {
        let mut log = EventLog::default();
        for _ in 0..(MAX_EVENTS_PAGE + 10) {
            press(&mut log, "s1", "play");
        }
        let first = log.page(&id("s1"), 0, None);
        let second = log.page(&id("s1"), first.next, None);
        assert_eq!(first.events.len(), MAX_EVENTS_PAGE);
        assert_eq!(first.next, MAX_EVENTS_PAGE as u64);
        assert_eq!(seqs(&second), (1_001..=1_010).collect::<Vec<u64>>());
        assert_eq!(second.next, 1_010);
        assert_eq!(log.page(&id("s1"), second.next, None).next, 1_010);

        // Long labels fill a page's bytes before its count.
        let mut long = EventLog::default();
        let label = "y".repeat(4_000);
        for _ in 0..400 {
            long.append(
                &id("s1"),
                &id("song"),
                Source::Person,
                Happened::Press {
                    item: id("play"),
                    label: label.clone(),
                },
            );
        }
        let page = long.page(&id("s1"), 0, None);
        let json = serde_json::to_vec(&page.events).unwrap().len();
        assert!(
            page.events.len() < 400 && json <= MAX_EVENTS_PAGE_BYTES,
            "{json}"
        );
        let one_more = serde_json::to_vec(&long.page(&id("s1"), 0, None).events[0])
            .unwrap()
            .len();
        assert!(json + one_more > MAX_EVENTS_PAGE_BYTES, "as many as fit");
        assert_eq!(page.next, page.events.len() as u64);
        let rest = long.page(&id("s1"), page.next, None);
        assert_eq!(rest.events[0].seq, page.next + 1);
    }

    #[test]
    fn a_waiting_call_is_answered_by_its_sessions_first_event_and_not_by_another_sessions() {
        let mut log = EventLog::default();
        let until = Instant::now() + Duration::from_secs(60);
        let (reply, answer) = mpsc::channel();
        let (other_reply, other_answer) = mpsc::channel();
        log.wait(&id("s1"), (0, None), until, reply, Arc::default());
        log.wait(&id("s2"), (0, None), until, other_reply, Arc::default());

        press(&mut log, "s2", "play");
        let after_other = answer.try_recv();
        press(&mut log, "s1", "play");

        assert!(
            after_other.is_err(),
            "another session's event answers no call of s1"
        );
        let Ok(Answer::Done(page)) = answer.try_recv() else {
            panic!("the call was not answered in the frame of the event");
        };
        assert_eq!(page["events"][0]["seq"], 1);
        assert_eq!(page["events"][0]["session"], "s1");
        assert_eq!(page["events"][0]["by"], "stand_in");
        assert_eq!(page["next"], 1);
        let Ok(Answer::Done(other)) = other_answer.try_recv() else {
            panic!("s2's call was not answered");
        };
        assert_eq!(other["events"][0]["session"], "s2");
        assert_eq!(log.waiting(&id("s1")), 0, "each call is answered once");
        assert_eq!(log.waiting(&id("s2")), 0);
    }

    #[test]
    fn a_waiting_call_past_its_deadline_is_dropped_unanswered() {
        let mut log = EventLog::default();
        let (late, late_answer) = mpsc::channel();
        let (live, live_answer) = mpsc::channel();
        log.wait(
            &id("s1"),
            (0, None),
            Instant::now() - Duration::from_millis(1),
            late,
            Arc::default(),
        );
        // Touching the session's calls drops the one past its deadline.
        log.wait(
            &id("s1"),
            (0, None),
            Instant::now() + Duration::from_secs(60),
            live,
            Arc::default(),
        );
        let waiting = log.waiting(&id("s1"));
        let (later, later_answer) = mpsc::channel();
        log.wait(
            &id("s1"),
            (0, None),
            Instant::now() + Duration::from_millis(1),
            later,
            Arc::default(),
        );
        std::thread::sleep(Duration::from_millis(5));

        press(&mut log, "s1", "play");

        assert_eq!(waiting, 1, "the call past its deadline went");
        assert_eq!(
            late_answer.try_recv(),
            Err(mpsc::TryRecvError::Disconnected),
            "dropped unanswered: its connection answers it"
        );
        assert_eq!(
            later_answer.try_recv(),
            Err(mpsc::TryRecvError::Disconnected),
            "past its deadline when the event came"
        );
        assert!(live_answer.try_recv().unwrap().is_ok());
    }

    #[test]
    fn a_second_canvas_on_the_same_events_is_refused_with_the_holders_pid() {
        let dir = TestDir::new("events-lock");
        let events = dir.join("state").join("events");
        let first = EventLog::open(events.clone(), Duration::ZERO).unwrap();

        let refused = EventLog::open(events.clone(), Duration::from_millis(120))
            .err()
            .unwrap();
        drop(first);
        let after = EventLog::open(events.clone(), Duration::ZERO);

        assert!(
            refused.contains(&format!("(pid {})", process::id()))
                && refused.contains("XDG_DATA_HOME")
                && refused.contains("XDG_STATE_HOME"),
            "{refused}"
        );
        assert!(after.is_ok());
        assert_eq!(mode(&dir.join("state").join("events.lock")), 0o600);
    }

    #[test]
    fn what_a_canvas_left_as_it_wrote_a_log_anew_is_removed_as_the_log_opens() {
        let dir = TestDir::new("events-leftover");
        let events = dir.join("events");
        let mut log = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        press(&mut log, "s1", "play");
        drop(log);
        let left = events.join(format!("{WRITING}1-0"));
        fs::write(&left, b"half").unwrap();
        let aside = events.join(format!("{SET_ASIDE}s1-1-0.{EXTENSION}"));
        fs::write(&aside, b"kept").unwrap();

        let mut log = EventLog::open(events.clone(), Duration::ZERO).unwrap();

        assert!(!left.exists(), "the leftover is gone");
        assert!(
            aside.exists(),
            "a log set aside is the person's to look into"
        );
        assert_eq!(seqs(&log.page(&id("s1"), 0, None)), [1]);
    }

    /// A watch as a connection hands it to the log, and the connection's ends of it.
    fn new_watch() -> (
        Watch,
        mpsc::Receiver<WatchLine>,
        Arc<crate::control::WatchState>,
    ) {
        let (lines, received) = mpsc::channel();
        let state = Arc::new(crate::control::WatchState::default());
        (
            Watch {
                lines,
                state: state.clone(),
            },
            received,
            state,
        )
    }

    /// The lines a watch was sent so far, as its connection writes them: each event's number, whether it was a new
    /// event, and its JSON.
    fn sent_lines(received: &mpsc::Receiver<WatchLine>) -> Vec<(u64, bool, String)> {
        received
            .try_iter()
            .flat_map(|line| match line {
                WatchLine::Kept(backlog) => backlog
                    .lines()
                    .map(|(seq, json)| (seq, false, json))
                    .collect::<Vec<_>>(),
                WatchLine::New { seq, json } => vec![(seq, true, json.to_string())],
            })
            .collect()
    }

    /// The numbers of the lines a watch was sent so far, and whether each was a new event.
    fn sent(received: &mpsc::Receiver<WatchLine>) -> Vec<(u64, bool)> {
        sent_lines(received)
            .into_iter()
            .map(|(seq, new, _)| (seq, new))
            .collect()
    }

    #[test]
    fn a_watch_is_sent_the_events_after_its_since_and_then_each_new_one_in_the_frame_it_comes() {
        let mut log = EventLog::default();
        for item in ["one", "two", "three"] {
            press(&mut log, "s1", item);
        }
        let (watch, received, _state) = new_watch();

        let watching = log.watch(&id("s1"), 1, watch).unwrap();
        let kept = sent(&received);
        press(&mut log, "s1", "four");
        let at_once = sent(&received);
        press(&mut log, "s1", "five");
        let (seq, _, json) = sent_lines(&received).remove(0);
        let (from_past, _past, _) = new_watch();
        let past = log.watch(&id("s1"), 41, from_past).unwrap();

        assert_eq!(
            watching,
            Watching {
                since: 1,
                dropped: 0
            }
        );
        assert_eq!(
            kept,
            [(2, false), (3, false)],
            "the events kept, oldest first"
        );
        assert_eq!(at_once, [(4, true)], "sent in the frame of the event");
        assert_eq!(seq, 5);
        let event: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(
            event,
            serde_json::to_value(&log.page(&id("s1"), 4, None).events[0]).unwrap(),
            "the event as a page holds it"
        );
        assert_eq!(
            past,
            Watching {
                since: 0,
                dropped: 0
            },
            "a since past the newest reads as 0"
        );
        assert_eq!(log.watchers(), 2);
    }

    #[test]
    fn a_watch_hears_only_its_own_sessions_events_and_says_how_many_it_missed() {
        let mut log = EventLog::default();
        for _ in 0..(MAX_EVENTS_KEPT + 3) {
            press(&mut log, "s1", "play");
        }
        let (mine, received, _) = new_watch();
        let (other, other_received, _) = new_watch();
        let watching = log.watch(&id("s1"), 0, mine).unwrap();
        log.watch(&id("s2"), 0, other).unwrap();
        let kept = sent(&received).len();

        press(&mut log, "s2", "play");
        let after_other = sent(&received);
        press(&mut log, "s1", "stop");

        assert_eq!(watching.since, 0);
        assert_eq!(watching.dropped, 3, "the events the log let go of");
        assert_eq!(kept, MAX_EVENTS_KEPT);
        assert!(
            after_other.is_empty(),
            "another session's event reaches no watch of s1"
        );
        assert_eq!(sent(&received), [(MAX_EVENTS_KEPT as u64 + 4, true)]);
        let theirs: Vec<serde_json::Value> = sent_lines(&other_received)
            .into_iter()
            .map(|(_, _, json)| serde_json::from_str(&json).unwrap())
            .collect();
        assert_eq!(theirs.len(), 1);
        assert_eq!(theirs[0]["session"], "s2");
    }

    #[test]
    fn a_watch_that_falls_behind_is_let_go_of_without_waiting_after_the_events_it_holds() {
        let mut log = EventLog::default();
        for _ in 0..5 {
            press(&mut log, "s1", "play");
        }
        let (watch, received, state) = new_watch();
        log.watch(&id("s1"), 0, watch).unwrap();
        let (keeping_up, kept_up, kept_up_state) = new_watch();
        log.watch(&id("s1"), 5, keeping_up).unwrap();
        let mut kept_up_with = 0;

        // Nobody reads the first watch; the second takes each event as it comes.
        let started = Instant::now();
        for _ in 0..MAX_WATCH_QUEUE {
            press(&mut log, "s1", "play");
            for _ in kept_up.try_iter() {
                kept_up_state.took_one();
                kept_up_with += 1;
            }
        }
        let full = (state.fell_behind(), log.watchers());
        press(&mut log, "s1", "one-more");
        for _ in kept_up.try_iter() {
            kept_up_state.took_one();
            kept_up_with += 1;
        }
        let pressed_in = started.elapsed();
        let behind = (state.fell_behind(), log.watchers());
        let held = sent(&received);

        assert_eq!(
            full,
            (false, 2),
            "the events it was sent before them do not count"
        );
        assert_eq!(behind, (true, 1), "one more, and it fell behind");
        assert_eq!(held.len(), 5 + MAX_WATCH_QUEUE, "it keeps what it was sent");
        assert!(held.iter().zip(1..).all(|((seq, _), want)| *seq == want));
        assert_eq!(
            received.try_recv(),
            Err(mpsc::TryRecvError::Disconnected),
            "let go of: its connection writes what it holds, then says it fell behind"
        );
        assert_eq!(
            kept_up_with,
            MAX_WATCH_QUEUE + 1,
            "a watch that keeps up is not held up"
        );
        assert!(!kept_up_state.fell_behind());
        assert!(pressed_in < Duration::from_secs(5), "{pressed_in:?}");
    }

    #[test]
    fn a_watch_whose_reader_went_is_dropped_when_the_log_next_looks_and_the_canvas_ending_ends_every_watch()
     {
        let mut log = EventLog::default();
        let (gone, gone_received, gone_state) = new_watch();
        let (dropped, dropped_received, _) = new_watch();
        let (open, open_received, open_state) = new_watch();
        log.watch(&id("s1"), 0, gone).unwrap();
        log.watch(&id("s1"), 0, dropped).unwrap();
        log.watch(&id("s2"), 0, open).unwrap();
        let before = log.watchers();

        // The connection noticed the client's end closing; status looks, and drops it.
        gone_state.reader_gone();
        let after_status = log.watchers();
        // A connection that went: the next event finds its channel closed.
        drop(dropped_received);
        let still_counted = log.watchers();
        press(&mut log, "s1", "play");
        let after_event = log.watchers();
        log.end_watches();

        assert_eq!((before, after_status), (3, 2));
        assert_eq!(
            gone_received.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        );
        assert_eq!(still_counted, 2, "noticed at the next event");
        assert_eq!(after_event, 1);
        assert_eq!(log.watchers(), 0);
        assert_eq!(
            open_received.try_recv(),
            Err(mpsc::TryRecvError::Disconnected),
            "ended with the canvas"
        );
        assert!(!open_state.fell_behind(), "with no line more");
    }

    #[test]
    fn a_watch_past_the_cap_is_refused_until_one_whose_client_closed_is_dropped() {
        let mut log = EventLog::default();
        press(&mut log, "s1", "play");
        let mut open = Vec::new();
        for at in 0..MAX_WATCHES {
            let (watch, received, state) = new_watch();
            let session = if at % 2 == 0 { "s1" } else { "s2" };
            log.watch(&id(session), 0, watch).unwrap();
            open.push((received, state));
        }

        let (past, past_received, _) = new_watch();
        let refused = log.watch(&id("s3"), 0, past).unwrap_err();
        // A client closes one: its connection marks it, and the frame its wake brings drops it.
        open[4].1.client_closed();
        log.drop_gone();
        let after_drop = log.open_watches();
        let (again, _again_received, _) = new_watch();
        let taken = log.watch(&id("s3"), 0, again);

        assert_eq!(refused.code, Code::TooLarge);
        assert!(
            refused.message.contains("64 watches open"),
            "{}",
            refused.message
        );
        assert!(
            refused.hint.contains("end a watch first"),
            "{}",
            refused.hint
        );
        assert_eq!(
            past_received.try_recv(),
            Err(mpsc::TryRecvError::Disconnected),
            "the refused watch is not kept"
        );
        assert_eq!(after_drop, MAX_WATCHES - 1);
        assert!(taken.is_ok());
        assert_eq!(log.watchers(), MAX_WATCHES);
        assert_eq!(
            open[4].0.try_iter().count(),
            1,
            "the closed watch keeps what it was sent: the event kept"
        );
        assert_eq!(
            open[4].0.try_recv(),
            Err(mpsc::TryRecvError::Disconnected),
            "and is let go of"
        );
    }

    /// The session's log, as a test reaches into it.
    fn session_log<'a>(log: &'a mut EventLog, session: &str) -> &'a mut SessionLog {
        log.sessions.get_mut(&id(session)).unwrap()
    }

    /// A file every write to which fails, as on a full disk.
    fn full_disk() -> File {
        fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap()
    }

    #[test]
    fn an_event_the_disk_fails_to_keep_is_still_answered_and_the_next_writes_the_log_anew_with_it()
    {
        let dir = TestDir::new("events-failed");
        let events = dir.join("events");
        let file = events.join("s1.jsonl");
        let mut log = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        press(&mut log, "s1", "play");
        // A write that fails once the file is open, as on a full disk.
        session_log(&mut log, "s1").file = Some(full_disk());
        let (reply, answer) = mpsc::channel();
        log.wait(
            &id("s1"),
            (1, None),
            Instant::now() + Duration::from_secs(60),
            reply,
            Arc::default(),
        );

        let failed = press(&mut log, "s1", "stop");
        let marked = {
            let session = session_log(&mut log, "s1");
            (session.torn, session.behind)
        };
        let answered = answer.try_recv();
        let next = press(&mut log, "s1", "again");
        let cleared = {
            let session = session_log(&mut log, "s1");
            (session.torn, session.behind)
        };
        // A file the log cannot open: the event stays in memory, and the next one writes the file anew.
        drop(log);
        fs::set_permissions(&file, fs::Permissions::from_mode(0o400)).unwrap();
        let mut log = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        let unopened = press(&mut log, "s1", "four");
        let behind = session_log(&mut log, "s1").behind;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        let last = press(&mut log, "s1", "five");
        drop(log);
        let mut back = EventLog::open(events, Duration::ZERO).unwrap();

        assert_eq!((failed, next, unopened, last), (2, 3, 4, 5));
        assert_eq!(
            marked,
            (true, true),
            "the file may end in a line cut short, and lacks event 2"
        );
        let Ok(Answer::Done(page)) = answered else {
            panic!("the waiting call was not answered: {answered:?}");
        };
        assert_eq!(
            page["events"][0]["seq"], 2,
            "the agent hears the press the disk failed to keep"
        );
        assert_eq!(cleared, (false, false));
        assert!(behind, "a file that cannot be opened lacks the event too");
        assert_eq!(seqs(&back.page(&id("s1"), 0, None)), [1, 2, 3, 4, 5]);
        assert_eq!(mode(&file), 0o600);
        assert_eq!(fs::read_to_string(&file).unwrap().lines().count(), 5);
    }

    #[test]
    fn a_log_that_fails_to_be_written_anew_is_not_tried_again_until_its_pause_is_over() {
        let dir = TestDir::new("events-pause");
        let events = dir.join("events");
        let mut log = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        press(&mut log, "s1", "play");
        session_log(&mut log, "s1").file = Some(full_disk());
        // No new file can be made in the directory: writing anew fails.
        fs::set_permissions(&events, fs::Permissions::from_mode(0o500)).unwrap();

        press(&mut log, "s1", "two");
        press(&mut log, "s1", "three");
        let first = session_log(&mut log, "s1").rewrite_pause;
        press(&mut log, "s1", "four");
        let paused = session_log(&mut log, "s1").rewrite_pause;
        // The pause over, and the directory still read-only: it doubles.
        session_log(&mut log, "s1").rewrite_after = Some(Instant::now());
        press(&mut log, "s1", "five");
        let doubled = session_log(&mut log, "s1").rewrite_pause;
        for _ in 0..10 {
            session_log(&mut log, "s1").rewrite_after = Some(Instant::now());
            press(&mut log, "s1", "more");
        }
        let most = session_log(&mut log, "s1").rewrite_pause;
        let behind = session_log(&mut log, "s1").behind;
        fs::set_permissions(&events, fs::Permissions::from_mode(0o700)).unwrap();
        session_log(&mut log, "s1").rewrite_after = Some(Instant::now());
        let last = press(&mut log, "s1", "last");
        let session = session_log(&mut log, "s1");
        let after = (session.behind, session.rewrite_pause, session.rewrite_after);
        drop(log);
        let mut back = EventLog::open(events, Duration::ZERO).unwrap();

        assert_eq!(first, REWRITE_PAUSE_FIRST);
        assert_eq!(
            paused, REWRITE_PAUSE_FIRST,
            "not tried again within its pause"
        );
        assert_eq!(doubled, 2 * REWRITE_PAUSE_FIRST);
        assert_eq!(most, REWRITE_PAUSE_MOST);
        assert!(behind);
        assert_eq!(after, (false, Duration::ZERO, None));
        assert_eq!(
            seqs(&back.page(&id("s1"), 0, None)),
            (1..=last).collect::<Vec<u64>>()
        );
    }

    /// The ranges of what the canvas gave the session's agent, as a test reads them.
    fn given(log: &mut EventLog, session: &str) -> Vec<[u64; 2]> {
        log.session(&id(session));
        session_log(log, session).read.ranges().to_vec()
    }

    /// A press of the item `item` on the board `board` of `s1` by `by`.
    fn press_by(log: &mut EventLog, board: &str, item: &str, by: Source) -> u64 {
        log.append(
            &id("s1"),
            &id(board),
            by,
            Happened::Press {
                item: id(item),
                label: item.to_owned(),
            },
        )
    }

    #[test]
    fn a_page_gives_the_events_it_carried_once_written_and_a_page_made_or_a_peek_gives_none() {
        let mut log = EventLog::default();
        let s1 = id("s1");
        for item in ["a", "b", "c", "d", "e"] {
            press(&mut log, "s1", item);
        }
        let made = log.page(&s1, 0, None);
        let after_made = given(&mut log, "s1");
        let looked_after_made = log.listening(&s1, Instant::now()).looked;
        // A peek's page, written: a look, and nothing given.
        log.written(&Written {
            session: s1.clone(),
            events: None,
        });
        let after_peek = given(&mut log, "s1");
        let peek_looked = log.listening(&s1, Instant::now());
        let next = log.next_seq(&s1);
        let page = log.read(&s1, 2);
        let after_page = given(&mut log, "s1");
        let empty = log.read(&s1, 5);
        let after_empty = given(&mut log, "s1");
        let changes = log.changes();
        let past = log.read(&s1, 99);
        let after_past = given(&mut log, "s1");
        let upto = log.page(&s1, 1, Some(3));
        let one = log.page(&s1, 2, Some(3));
        let none = log.page(&s1, 3, Some(3));

        assert_eq!(seqs(&made), [1, 2, 3, 4, 5]);
        assert!(after_made.is_empty(), "a page made gives nothing");
        assert_eq!(looked_after_made, None, "and is no look");
        assert!(after_peek.is_empty(), "a peek gives nothing");
        assert!(
            peek_looked.listens && peek_looked.looked.is_some(),
            "a peek is a look"
        );
        assert_eq!(next, 6);
        assert_eq!(seqs(&page), [3, 4, 5]);
        assert_eq!(
            after_page,
            [[3, 5]],
            "the events carried: a since on its own gives nothing"
        );
        assert!(empty.events.is_empty());
        assert_eq!(after_empty, [[3, 5]], "an empty page gives nothing");
        assert_eq!(
            seqs(&past),
            [1, 2, 3, 4, 5],
            "a since past the newest reads as 0"
        );
        assert_eq!(after_past, [[1, 5]], "and gives from its first, merged");
        assert!(log.changes() > changes, "a page that gave more is a change");
        assert_eq!(session_log(&mut log, "s1").unread.len(), 0);
        assert_eq!((seqs(&upto), upto.next), (vec![2, 3], 3), "up to its until");
        assert_eq!(seqs(&one), [3], "exactly the one event");
        assert_eq!((seqs(&none), none.next), (vec![], 3));
    }

    #[test]
    fn a_page_gives_from_the_first_event_it_carried_not_from_numbers_the_log_let_go() {
        let mut log = EventLog::default();
        let total = MAX_EVENTS_KEPT as u64 + 5;
        for _ in 0..total {
            press(&mut log, "s1", "a");
        }
        let page = log.read(&id("s1"), 0);

        assert_eq!(page.events[0].seq, 6, "the oldest kept");
        assert_eq!(
            given(&mut log, "s1"),
            [[6, page.next]],
            "the numbers the log let go of were never carried, and are not given"
        );
    }

    #[test]
    fn a_page_that_skips_events_leaves_a_hole_which_a_later_page_fills_and_merges() {
        let mut log = EventLog::default();
        for item in ["a", "b", "c", "d", "e", "f"] {
            press(&mut log, "s1", item);
        }
        log.read(&id("s1"), 4);
        let holed = given(&mut log, "s1");
        let unread: Vec<u64> = session_log(&mut log, "s1").unread.keys().copied().collect();
        log.read(&id("s1"), 1);
        let filled = given(&mut log, "s1");

        assert_eq!(holed, [[5, 6]]);
        assert_eq!(unread, [1, 2, 3, 4], "the events read past stay unread");
        assert_eq!(filled, [[2, 6]]);
        assert_eq!(
            session_log(&mut log, "s1")
                .unread
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            [1]
        );
    }

    #[test]
    fn a_watch_gives_the_lines_its_connection_wrote_and_none_it_was_only_handed() {
        let mut log = EventLog::default();
        let s1 = id("s1");
        for item in ["a", "b", "c"] {
            press(&mut log, "s1", item);
        }
        let (watch, received, state) = new_watch();
        log.watch(&s1, 1, watch).unwrap();
        let handed = given(&mut log, "s1");
        // Its connection writes the backlog's first line, then stalls.
        state.wrote(2);
        log.hear_watches();
        let one = given(&mut log, "s1");
        state.wrote(3);
        log.rewind(LISTEN_AFTER);
        let changes = log.changes();
        log.hear_watches();
        let backlog = given(&mut log, "s1");
        let looked = log.sessions[&s1].heard_until;
        let changed = log.changes() > changes;
        press(&mut log, "s1", "d");
        press(&mut log, "s1", "e");
        let queued = given(&mut log, "s1");
        let unread: Vec<u64> = session_log(&mut log, "s1").unread.keys().copied().collect();
        state.wrote(4);
        log.hear_watches();
        let written = given(&mut log, "s1");
        let lines = sent(&received);

        assert!(handed.is_empty(), "handed to the connection, not written");
        assert_eq!(one, [[2, 2]]);
        assert_eq!(backlog, [[2, 3]]);
        assert!(
            looked.is_some_and(|until| until > Instant::now()),
            "lines written are a look"
        );
        assert!(changed);
        assert_eq!(queued, [[2, 3]], "lines queued but not written stay unread");
        assert_eq!(unread, [1, 4, 5]);
        assert_eq!(written, [[2, 4]]);
        assert_eq!(lines, [(2, false), (3, false), (4, true), (5, true)]);
    }

    #[test]
    fn a_watch_let_go_of_gives_what_its_connection_still_writes_until_it_ends() {
        let mut log = EventLog::default();
        let s1 = id("s1");
        press(&mut log, "s1", "a");
        let (watch, received, state) = new_watch();
        log.watch(&s1, 0, watch).unwrap();
        // Its client closes; the connection marks it, and still writes what it held.
        state.client_closed();
        log.drop_gone();
        let dropped = log.watchers();
        state.wrote(1);
        log.hear_watches();
        let written = given(&mut log, "s1");
        state.end();
        log.hear_watches();
        let ending = log.ending.len();
        drop(received);

        assert_eq!(dropped, 0);
        assert_eq!(written, [[1, 1]]);
        assert_eq!(ending, 0, "let go of once its connection ended");
    }

    #[test]
    fn what_the_agent_was_given_is_written_and_read_back_and_a_file_that_does_not_read_is_set_aside()
     {
        let dir = TestDir::new("events-read");
        let events = dir.join("events");
        let file = events.join("s1.read.json");
        let mut log = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        for item in ["a", "b", "c", "d"] {
            press(&mut log, "s1", item);
        }
        log.read(&id("s1"), 2);
        let now = Instant::now();
        let due = log.save_read(now);
        let written = fs::read_to_string(&file).unwrap();
        drop(log);

        let mut back = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        let read_back = given(&mut back, "s1");
        let unread: Vec<u64> = session_log(&mut back, "s1")
            .unread
            .keys()
            .copied()
            .collect();
        drop(back);
        fs::write(&file, b"{\"session\": \"s1\", \"read\": [[0, 2]]}").unwrap();
        let mut aside = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        let after_aside = given(&mut aside, "s1");
        let set_aside: Vec<String> = fs::read_dir(&events)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(SET_ASIDE) && name.ends_with(READ_EXTENSION))
            .collect();
        aside.read(&id("s1"), 3);
        aside.save_read(Instant::now());
        let rewritten = fs::read_to_string(&file).unwrap();

        assert_eq!(due, None, "nothing waits once written");
        assert_eq!(written, r#"{"format":1,"session":"s1","read":[[3,4]]}"#);
        assert_eq!(mode(&file), 0o600);
        assert_eq!(read_back, [[3, 4]]);
        assert_eq!(
            unread,
            [1, 2],
            "the events not given are unread after a restart"
        );
        assert!(
            after_aside.is_empty(),
            "a file that does not read starts the session with none given"
        );
        assert_eq!(set_aside.len(), 1, "{set_aside:?}");
        assert_eq!(rewritten, r#"{"format":1,"session":"s1","read":[[4,4]]}"#);
    }

    #[test]
    fn an_items_unread_latest_send_shows_its_ring_again_after_a_restart_and_a_read_one_shows_nothing()
     {
        let dir = TestDir::new("events-ring-restart");
        let events = dir.join("events");
        let (s1, song) = (id("s1"), id("song"));
        let mut log = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        press_by(&mut log, "song", "play", Source::Person);
        press_by(&mut log, "song", "stop", Source::Person);
        log.read(&s1, 0);
        press_by(&mut log, "song", "play", Source::Person);
        press_by(&mut log, "song", "loud", Source::Agent);
        log.save_read(Instant::now());
        drop(log);

        let mut back = EventLog::open(events, Duration::ZERO).unwrap();
        let (waiting, due) = back.heard(&s1, &song, Instant::now(), &[]);
        back.read(&s1, 2);
        let (read, _) = back.heard(&s1, &song, Instant::now(), &[]);

        assert_eq!(
            waiting.marks,
            HashMap::from([(id("play"), Mark::Ring)]),
            "play's latest press waits; stop's was read before the restart, and the agent's press shows none"
        );
        assert_eq!(waiting.waiting, 1);
        assert_eq!(due, None, "nothing changes as time passes");
        assert_eq!(
            read.marks,
            HashMap::from([(id("play"), Mark::Check)]),
            "read after the restart, it shows its check"
        );
    }

    #[test]
    fn what_the_agent_was_given_is_kept_to_the_events_the_log_holds_as_it_reads_back() {
        let dir = TestDir::new("events-read-trimmed");
        let events = dir.join("events");
        let mut log = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        for item in ["a", "b", "c"] {
            press(&mut log, "s1", item);
        }
        log.read(&id("s1"), 0);
        log.save_read(Instant::now());
        drop(log);
        // The log goes, and starts anew: the numbers it gave are not those of its new events.
        fs::remove_file(events.join("s1.jsonl")).unwrap();
        let mut anew = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        let after = given(&mut anew, "s1");
        press(&mut anew, "s1", "a");

        assert!(after.is_empty());
        assert_eq!(
            session_log(&mut anew, "s1").unread.len(),
            1,
            "the new event is unread"
        );
    }

    #[test]
    fn the_file_is_written_at_most_once_a_second_while_it_changes_and_when_the_canvas_ends() {
        let dir = TestDir::new("events-read-pace");
        let events = dir.join("events");
        let file = events.join("s1.read.json");
        let mut log = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        press(&mut log, "s1", "a");
        log.read(&id("s1"), 0);
        let start = Instant::now();
        let first = log.save_read(start);
        let first_written = fs::read_to_string(&file).unwrap();
        press(&mut log, "s1", "b");
        log.read(&id("s1"), 1);
        let soon = log.save_read(start + Duration::from_millis(500));
        let soon_written = fs::read_to_string(&file).unwrap();
        let unchanged = log.save_read(start + Duration::from_millis(600));
        let later = log.save_read(start + READ_SAVE_EVERY);
        let later_written = fs::read_to_string(&file).unwrap();
        press(&mut log, "s1", "c");
        log.read(&id("s1"), 2);
        log.save_read_at_exit();
        let at_exit = fs::read_to_string(&file).unwrap();

        assert_eq!(first, None);
        assert_eq!(
            first_written,
            r#"{"format":1,"session":"s1","read":[[1,1]]}"#
        );
        assert_eq!(
            soon,
            Some(start + READ_SAVE_EVERY),
            "within the second, it waits"
        );
        assert_eq!(soon_written, first_written);
        assert_eq!(unchanged, Some(start + READ_SAVE_EVERY));
        assert_eq!(later, None);
        assert_eq!(
            later_written,
            r#"{"format":1,"session":"s1","read":[[1,2]]}"#
        );
        assert_eq!(
            at_exit, r#"{"format":1,"session":"s1","read":[[1,3]]}"#,
            "the end passes over the wait"
        );
    }

    #[test]
    fn a_working_line_stands_until_it_is_replaced_ended_or_twice_its_time_has_passed_and_wakes_the_window_then()
     {
        let mut log = EventLog::default();
        let (s1, s2, plan) = (id("s1"), id("s2"), id("plan"));
        let now = Instant::now();
        let changes = log.changes();
        assert_eq!(log.working(&s1, now), None);
        assert!(!log.end_work(&s1), "none to end");
        assert_eq!(log.changes(), changes);

        let said = log
            .work(&s1, Some(("running the gate".to_owned(), 30)), now)
            .unwrap();

        assert_eq!((said.words.as_str(), said.secs), ("running the gate", 30));
        assert!((said.since - super::now()).abs() < 5.0, "{said:?}");
        assert_eq!(said.until, said.since + 60.0);
        assert_eq!(log.changes(), changes + 1, "the window draws it");
        assert!(log.has_work(&s1) && !log.has_work(&s2));
        // The board in front says it, and the window is woken as it goes by itself.
        let (heard, due) = log.heard(&s1, &plan, now, &[]);
        assert_eq!(heard.working.as_ref(), Some(&said));
        assert_eq!(due, Some(now + Duration::from_secs(60)));
        assert_eq!(log.heard(&s2, &plan, now, &[]).0.working, None);
        // `status` reports it with how the session listens, and none for another session.
        let listed = log.listening_all();
        assert_eq!(listed.len(), 2, "{listed:?}");
        assert_eq!(listed[0].working.as_ref(), Some(&said));
        assert_eq!(listed[1].working, None);

        // Twice the time it expected, and it shows no more.
        let before = now + Duration::from_secs(59);
        assert_eq!(log.working(&s1, before), Some(said.clone()));
        let after = now + Duration::from_secs(60);
        assert_eq!(log.working(&s1, after), None);
        let (heard, due) = log.heard(&s1, &plan, after, &[]);
        assert_eq!((heard.working, due), (None, None));
        log.rewind(Duration::from_secs(60));
        assert_eq!(log.working(&s1, now), None, "as time passes");
        assert_eq!(log.listening_all()[0].working, None);

        // A line replaces the one before it, one past its time included; none takes it back.
        let next = log
            .work(&s1, Some(("writing it up".to_owned(), 5)), now)
            .unwrap();
        assert_eq!((next.words.as_str(), next.secs), ("writing it up", 5));
        assert_eq!(
            log.heard(&s1, &plan, now, &[]).1,
            Some(now + Duration::from_secs(10))
        );
        assert_eq!(log.work(&s1, None, now), None);
        assert!(!log.has_work(&s1));
        // A change of the session's ends it, and says that it did.
        log.work(&s1, Some(("on it".to_owned(), 5)), now);
        log.work(&s2, Some(("elsewhere".to_owned(), 5)), now);
        let changes = log.changes();
        assert!(log.end_work(&s1));
        assert_eq!(log.changes(), changes + 1);
        assert_eq!(log.working(&s1, now), None);
        assert_eq!(log.working(&s2, now).unwrap().words, "elsewhere");
    }

    #[test]
    fn a_working_line_goes_before_a_session_stops_listening_when_it_ends_first() {
        let mut log = EventLog::default();
        let (s1, plan) = (id("s1"), id("plan"));
        log.read(&s1, 0);
        let now = Instant::now();
        log.work(&s1, Some(("a look".to_owned(), 2)), now);

        let (_, due) = log.heard(&s1, &plan, now, &[]);

        assert_eq!(
            due,
            Some(now + Duration::from_secs(4)),
            "before the ten seconds"
        );
        log.work(&s1, Some(("a longer look".to_owned(), 600)), now);
        let (_, due) = log.heard(&s1, &plan, now, &[]);
        assert!(
            due.is_some_and(|due| due < now + Duration::from_secs(11)),
            "it stops listening first: {due:?}"
        );
    }

    #[test]
    fn a_session_listens_while_a_watch_is_open_while_a_call_waits_and_ten_seconds_after_an_answer()
    {
        let mut log = EventLog::default();
        let s1 = id("s1");
        press(&mut log, "s1", "a");
        let now = Instant::now();
        let fresh = log.listening(&s1, now);

        log.read(&s1, 0);
        let answered = log.listening(&s1, Instant::now());
        log.rewind(LISTEN_AFTER);
        let after_ten = log.listening(&s1, Instant::now());

        let (reply, _answer) = mpsc::channel();
        let until = Instant::now() + Duration::from_secs(30);
        log.wait(&s1, (1, None), until, reply, Arc::default());
        let waiting = log.listening(&s1, Instant::now());
        let (left_reply, left_answer) = mpsc::channel();
        let left = Arc::new(CallState::default());
        log.wait(&s1, (1, None), until, left_reply, left.clone());
        let both = log.listening(&s1, Instant::now());
        // Its client goes: its connection marks it, and it counts as waiting no more, though it waits on, to be
        // answered as before.
        left.client_gone();
        let marked = log.listening(&s1, Instant::now());
        log.caller_left();
        let kept = log.waiting(&s1);
        let told = left_answer.try_recv();
        let (watch, lines, state) = new_watch();
        log.watch(&s1, 1, watch).unwrap();
        let watched = log.listening(&s1, Instant::now());
        let listed = log.listening_all();
        state.reader_gone();
        log.drop_gone();
        let unwatched = log.listening(&s1, Instant::now());
        drop(lines);

        assert_eq!((fresh.listens, fresh.looked), (false, None), "{fresh:?}");
        assert!(answered.listens && answered.watches == 0 && answered.waiting == 0);
        let ends = answered.ends.unwrap();
        assert!(
            ends > now + LISTEN_AFTER - Duration::from_secs(1),
            "{ends:?}"
        );
        let looked = answered.looked.unwrap();
        assert!((looked - super::now()).abs() < 5.0, "{looked}");
        assert!(
            !after_ten.listens,
            "ten seconds after the answer, it listens no more"
        );
        assert_eq!(after_ten.looked, answered.looked, "looked stays");
        assert!(waiting.listens && waiting.waiting == 1);
        assert_eq!(
            waiting.ends,
            Some(until + WRITTEN_WITHIN),
            "a wait runs out as its connection writes the empty page"
        );
        assert_eq!(both.waiting, 2);
        assert_eq!(marked.waiting, 1, "a call whose client went counts no more");
        assert_eq!(kept, 2, "it waits on, to be answered as before");
        assert!(
            told.is_err(),
            "and is not answered before its session's next event"
        );
        assert!(watched.listens && watched.watches == 1);
        assert_eq!(
            watched.ends, None,
            "a watch ends when it closes, not as time passes"
        );
        assert_eq!(listed.len(), 1);
        assert_eq!(
            (
                listed[0].session.as_str(),
                listed[0].watches,
                listed[0].waiting,
                listed[0].read,
                listed[0].newest
            ),
            ("s1", 1, 1, 1, 1)
        );
        assert_eq!(unwatched.watches, 0);
        assert!(
            unwatched.looked >= watched.looked,
            "a watch that ends looked until then"
        );
    }

    #[test]
    fn a_call_whose_wait_ran_out_listens_until_its_connection_writes_the_empty_page_and_no_longer()
    {
        let mut log = EventLog::default();
        let s1 = id("s1");
        press(&mut log, "s1", "a");
        let (reply, _answer) = mpsc::channel();
        log.wait(
            &s1,
            (1, None),
            Instant::now() + Duration::from_millis(1),
            reply,
            Arc::default(),
        );
        std::thread::sleep(Duration::from_millis(5));
        let past = log.listening(&s1, Instant::now());
        log.rewind(WRITTEN_WITHIN);
        let unwritten = log.listening(&s1, Instant::now());
        // Its connection writes the empty page, and tells the log.
        log.written(&Written {
            session: s1.clone(),
            events: None,
        });
        let written = log.listening(&s1, Instant::now());
        let given = given(&mut log, "s1");

        assert_eq!(past.waiting, 0);
        assert!(past.listens && past.looked.is_none(), "{past:?}");
        assert!(
            !unwritten.listens,
            "without its connection's word, a moment later, no longer"
        );
        assert!(written.listens, "the empty page written is a look");
        assert!(written.looked.unwrap() > super::now() - 1.0, "{written:?}");
        assert!(given.is_empty());
    }

    #[test]
    fn a_waiting_call_whose_client_went_is_still_answered_its_page_and_listens_no_more() {
        let mut log = EventLog::default();
        let s1 = id("s1");
        let (reply, answer) = mpsc::channel();
        let caller = Arc::new(CallState::default());
        log.wait(
            &s1,
            (0, None),
            Instant::now() + Duration::from_secs(60),
            reply,
            caller.clone(),
        );
        caller.client_gone();
        // The press comes before the frame that notes the call's client went.
        press(&mut log, "s1", "a");

        let answered = answer.try_recv().unwrap();
        assert!(
            matches!(answered, Answer::Done(_)),
            "answered its page, as before: {answered:?}"
        );
        assert_eq!(log.waiting(&s1), 0, "answered, it waits no more");
        assert!(
            !log.listening(&s1, Instant::now()).listens,
            "a call whose client went listens no more"
        );
        assert_eq!(
            session_log(&mut log, "s1").unread.len(),
            1,
            "the press stays unread: no connection wrote it"
        );
    }

    #[test]
    fn an_items_latest_send_by_the_person_shows_a_ring_until_read_then_a_check_and_then_nothing() {
        let mut log = EventLog::default();
        let (s1, song) = (id("s1"), id("song"));
        press_by(&mut log, "song", "play", Source::Person);
        press_by(&mut log, "song", "stop", Source::Agent);
        log.append(
            &s1,
            &song,
            Source::StandIn,
            Happened::Send {
                what: id("keyed"),
                values: State::new(),
                item: None,
                label: None,
                point: None,
                shape: None,
                node: None,
                normal: None,
                mesh: None,
                link: None,
                key: Some("Space".into()),
                when: None,
                clock: None,
                beat: None,
                at: None,
            },
        );
        press_by(&mut log, "other", "play", Source::Person);
        let now = Instant::now();
        let (waiting, due) = log.heard(&s1, &song, now, &[]);
        log.read(&s1, 0);
        let (read, read_due) = log.heard(&s1, &song, Instant::now(), &[]);
        log.rewind(CHECK_FOR);
        let (gone, _) = log.heard(&s1, &song, Instant::now(), &[]);

        assert_eq!(
            waiting.marks,
            HashMap::from([(id("play"), Mark::Ring)]),
            "the agent's press shows none"
        );
        assert_eq!(
            waiting.waiting, 2,
            "the key's send counts too, the agent's and another board's do not"
        );
        assert!(!waiting.listening);
        assert_eq!(due, None, "nothing changes as time passes");
        assert_eq!(read.marks, HashMap::from([(id("play"), Mark::Check)]));
        assert_eq!(read.waiting, 0);
        assert!(read.listening);
        let read_due = read_due.unwrap();
        assert!(
            read_due <= Instant::now() + CHECK_FOR,
            "the check's end is the first change"
        );
        assert!(gone.marks.is_empty(), "three seconds later, nothing");
    }

    #[test]
    fn what_the_log_lets_go_of_by_its_caps_is_neither_read_nor_unread_any_more() {
        let mut log = EventLog::default();
        for _ in 0..MAX_EVENTS_PAGE {
            press(&mut log, "s1", "a");
        }
        let page = log.read(&id("s1"), 0);
        let before = given(&mut log, "s1");
        for _ in 0..MAX_EVENTS_KEPT {
            press(&mut log, "s1", "b");
        }
        let after = given(&mut log, "s1");
        let session = session_log(&mut log, "s1");
        let oldest = session.kept.front().unwrap().0.seq;

        assert_eq!(page.next, MAX_EVENTS_PAGE as u64);
        assert_eq!(before, [[1, MAX_EVENTS_PAGE as u64]]);
        assert_eq!(oldest, MAX_EVENTS_PAGE as u64 + 1);
        assert!(
            after.is_empty(),
            "the numbers below the oldest kept go: {after:?}"
        );
        assert_eq!(session.unread.len(), MAX_EVENTS_KEPT);
        assert_eq!(
            session.unread.first_key_value().map(|(seq, _)| *seq),
            Some(oldest)
        );
    }

    #[test]
    fn a_file_of_what_was_given_too_large_with_too_many_ranges_or_no_file_at_all_is_set_aside_at_once()
     {
        let dir = TestDir::new("events-read-hostile");
        let events = dir.join("events");
        let file = events.join("s1.read.json");
        let mut log = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        for _ in 0..10 {
            press(&mut log, "s1", "a");
        }
        drop(log);
        let ranges = |count: usize| {
            let mut json = String::from(r#"{"session":"s1","read":["#);
            for at in 0..count {
                json.push_str(if at == 0 { "[1,1]" } else { ",[1,1]" });
            }
            json.push_str("]}");
            json.into_bytes()
        };
        let mut padded = br#"{"session":"s1","read":[[1,2]]}"#.to_vec();
        padded.extend(std::iter::repeat_n(b' ', 2 << 20));
        let set_aside = || {
            fs::read_dir(&events)
                .unwrap()
                .filter(|entry| {
                    let name = entry.as_ref().unwrap().file_name();
                    let name = name.to_string_lossy();
                    name.starts_with(SET_ASIDE) && name.ends_with(READ_EXTENSION)
                })
                .count()
        };
        let mut read = Vec::new();
        for (what, bytes) in [
            ("a million ranges", Some(ranges(1_000_000))),
            (
                "more ranges than a log can make",
                Some(ranges(READ_RANGES_MOST + 1)),
            ),
            ("as many as a log can make", Some(ranges(READ_RANGES_MOST))),
            ("past its cap of bytes", Some(padded)),
            ("a directory", None),
        ] {
            match bytes {
                Some(bytes) => fs::write(&file, bytes).unwrap(),
                None => fs::create_dir(&file).unwrap(),
            }
            let before = set_aside();
            let mut log = EventLog::open(events.clone(), Duration::ZERO).unwrap();
            let started = Instant::now();
            let given = given(&mut log, "s1");
            read.push((what, given, set_aside() - before, started.elapsed()));
            drop(log);
            // INTENTIONAL: the file that read is left for the next.
            let _ = fs::remove_file(&file);
        }

        for (what, given, aside, took) in read {
            let fine = what == "as many as a log can make";
            assert_eq!(given, if fine { vec![[1, 1]] } else { vec![] }, "{what}");
            assert_eq!(aside, usize::from(!fine), "{what}");
            assert!(took < Duration::from_secs(1), "{what}: {took:?}");
        }
    }

    #[test]
    fn an_entry_or_a_note_says_sent_or_read_only_while_the_log_keeps_its_event_as_its_own() {
        let mut log = EventLog::default();
        let (s1, talk) = (id("s1"), id("talk"));
        let chat = |entry| Happened::Chat {
            item: id("chat"),
            entry,
            text: "Yes.".into(),
        };
        let line = log.append(&s1, &talk, Source::StandIn, chat(1));
        let note = log.append(
            &s1,
            &talk,
            Source::Person,
            Happened::Note {
                note: 1,
                item: None,
                point: None,
                at: None,
                node: None,
                text: "Here.".into(),
            },
        );
        let agents = log.append(&s1, &talk, Source::Agent, chat(2));
        let played = press_by(&mut log, "talk", "play", Source::Person);
        log.read(&s1, line);
        let entry = |entry| Owned::Chat {
            item: id("chat"),
            entry,
        };
        let owned = [
            (line, entry(1)),
            (note, Owned::Note(1)),
            (note, entry(7)),
            (agents, entry(2)),
            (99, Owned::Note(5)),
        ];
        let (heard, _) = log.heard(&s1, &talk, Instant::now(), &owned);
        let (elsewhere, _) = log.heard(&s1, &id("other"), Instant::now(), &owned);
        // The log lets them go, while the press's check still shows.
        for _ in 0..MAX_EVENTS_KEPT {
            press_by(&mut log, "song", "x", Source::Agent);
        }
        let (gone, _) = log.heard(&s1, &talk, Instant::now(), &owned);

        assert_eq!(heard.receipt(line, &entry(1)), Some("sent"));
        assert_eq!(heard.receipt(note, &Owned::Note(1)), Some("read"));
        assert_eq!(
            heard.receipt(note, &entry(7)),
            None,
            "the number is another's event"
        );
        assert_eq!(heard.receipt(agents, &entry(2)), None, "an agent's");
        assert_eq!(
            heard.receipt(99, &Owned::Note(5)),
            None,
            "a number the log does not hold"
        );
        assert_eq!(
            heard.marks,
            HashMap::from([(id("play"), Mark::Check)]),
            "{played}"
        );
        assert!(elsewhere.receipts.is_empty(), "another board's");
        assert_eq!(
            gone.receipt(line, &entry(1)),
            None,
            "let go of: neither sent nor read"
        );
        assert_eq!(gone.receipt(note, &Owned::Note(1)), None);
        assert!(gone.marks.is_empty(), "nor a mark");
    }

    #[test]
    fn an_entry_whose_number_a_log_started_anew_gave_another_event_says_neither() {
        let dir = TestDir::new("events-anew");
        let events = dir.join("events");
        let (s1, talk) = (id("s1"), id("talk"));
        let mut log = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        let chat = Happened::Chat {
            item: id("chat"),
            entry: 1,
            text: "Yes.".into(),
        };
        let line = log.append(&s1, &talk, Source::StandIn, chat);
        drop(log);
        // The log goes, as a state directory cleared while the boards stay; its next event takes the number 1 again.
        fs::remove_file(events.join("s1.jsonl")).unwrap();
        let mut anew = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        let pressed = press_by(&mut anew, "talk", "play", Source::StandIn);
        anew.read(&s1, 0);
        let owned = [(
            line,
            Owned::Chat {
                item: id("chat"),
                entry: 1,
            },
        )];
        let (heard, _) = anew.heard(&s1, &talk, Instant::now(), &owned);

        assert_eq!((line, pressed), (1, 1));
        assert_eq!(
            heard.receipt(line, &owned[0].1),
            None,
            "not \"read\" for the press's reading"
        );
    }

    #[test]
    fn what_the_person_does_to_a_board_itself_is_told_to_its_agent_and_reads_back_after_a_restart()
    {
        let dir = TestDir::new("events-curation");
        let events = dir.join("state").join("events");
        let mut log = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        for happened in [
            Happened::Restored {
                from: 2,
                revision: 6,
            },
            Happened::Archived {},
            Happened::Removed {},
        ] {
            log.append(&id("s1"), &id("plan"), Source::Person, happened);
        }
        drop(log);

        let back = EventLog::open(events, Duration::ZERO)
            .unwrap()
            .page(&id("s1"), 0, None);

        let seen: Vec<(By, serde_json::Value)> = back
            .events
            .iter()
            .map(|event| (event.by, serde_json::to_value(&event.what).unwrap()))
            .collect();
        assert_eq!(
            seen,
            [
                (
                    By::Person,
                    serde_json::json!({"kind": "restored", "payload": {"from": 2, "revision": 6}})
                ),
                (
                    By::Person,
                    serde_json::json!({"kind": "archived", "payload": {}})
                ),
                (
                    By::Person,
                    serde_json::json!({"kind": "removed", "payload": {}})
                ),
            ]
        );
    }
}
