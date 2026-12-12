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
//!
//! One canvas writes the events of a state directory at a time: it holds the lock beside the events' directory
//! ([`EventLog::open`]). An event the disk fails to keep is kept in memory, still read and waited for, and the log's
//! file is written anew from memory at a later event; a file that fails to be written anew is tried again after a
//! pause that grows, up to [`REWRITE_PAUSE_MOST`], so that a full or read-only disk does not cost every frame a
//! rewrite.
//!
//! An `events` call that finds no event waits ([`EventLog::wait`]): the first event of its session answers every
//! call of the session that waits, in the frame the event happens. The canvas keeps no timer, frame or thread for a
//! call that waits: the connection's own thread answers the empty page at the call's deadline, and the log drops
//! the calls past their deadline when it next touches the session's calls.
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

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use bevy::log::warn;
use bevy::prelude::Resource;
use serde::{Deserialize, Serialize};
use symbios_canvas_protocol::{
    Answer, Code, Event, EventKind, EventPage, Failure, Id, MAX_EVENTS_KEPT, MAX_EVENTS_KEPT_BYTES,
    MAX_EVENTS_PAGE, MAX_EVENTS_PAGE_BYTES, MAX_WATCHES, State, Watching,
};

use crate::boards::Source;
use crate::control::{Watch, WatchLine};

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
                    link,
                    key,
                    when,
                } => EventKind::Send {
                    what: what.clone(),
                    values: values.clone(),
                    item: item.clone(),
                    label: label.clone(),
                    point: *point,
                    link: link.clone(),
                    key: key.clone(),
                    when: when.clone(),
                },
                Happened::Note {
                    note,
                    item,
                    point,
                    text,
                } => EventKind::Note {
                    note: *note,
                    item: item.clone(),
                    point: *point,
                    text: text.clone(),
                },
                Happened::Rating { helpful, revision } => EventKind::Rating {
                    helpful: *helpful,
                    revision: *revision,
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
        /// Where on the image the click that ran it fell, in the stored image's pixels.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        point: Option<[u32; 2]>,
        /// The link of a styled text whose actions ran it, as a span that names it was clicked.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<Id>,
        /// The key whose actions ran it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        /// The value whose `when` ran it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        when: Option<Id>,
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
}

/// A call that waits for its session's next event.
struct Waiter {
    /// The `since` it asked with.
    since: u64,
    /// When its wait is over: from then on the connection's thread answers it with the empty page itself.
    until: Instant,
    /// Where its answer goes.
    reply: mpsc::Sender<Answer>,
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
}

impl EventLog {
    /// The logs kept in `dir`, one file a session, with the lock beside it, `<dir>.lock`, taken as the boards' is
    /// ([`crate::persist::lock_beside`]): two canvases that wrote one session's log would number its events twice
    /// over. A lock that another canvas holds is waited for up to `wait`; past that, this canvas is refused. What a
    /// canvas that stopped while it wrote a log anew left beside it is removed. Nothing is read until a session is
    /// touched, and the directory is made, private to its owner, when the first event is appended.
    pub fn open(dir: PathBuf, wait: Duration) -> Result<Self, String> {
        let lock = crate::persist::lock_beside(&dir, "events", wait)?;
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

    /// The session's events after `since`, oldest first: at most [`MAX_EVENTS_PAGE`] of them and
    /// [`MAX_EVENTS_PAGE_BYTES`] of their JSON, with `next`, the last one's number, or `since` when there is none;
    /// and `dropped`, how many of the events after `since` went unread. A `since` past the newest event, which a
    /// client holds only when the log was cleared, reads as 0, so that no event is missed.
    pub fn page(&mut self, session: &Id, since: u64) -> EventPage {
        self.session(session).page(session, since)
    }

    /// Appends an event of the session's board, set off by `by`, answers every call of the session that waits for
    /// one, and sends it to every watch of the session, in this frame. Its number is one more than the session's
    /// newest; the disk failing to keep it is told of in the log, and the event is still read and waited for until
    /// the canvas ends. Answers its number.
    pub fn append(&mut self, session: &Id, board: &Id, by: Source, what: Happened) -> u64 {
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

    /// Keeps a call of the session that found no event after `since` until the session's next event answers it on
    /// `reply`, or `until` passes, after which the connection's thread answers it itself. Calls of the session past
    /// their deadline are dropped first, and so is this one when its deadline has passed already.
    pub fn wait(&mut self, session: &Id, since: u64, until: Instant, reply: mpsc::Sender<Answer>) {
        let now = Instant::now();
        let waiting = self.waiting.entry(session.clone()).or_default();
        waiting.retain(|waiter| waiter.until > now);
        if until <= now {
            return;
        }
        waiting.push(Waiter {
            since,
            until,
            reply,
        });
    }

    /// Answers every call of the session that waits, each with the page after its own `since`, and drops those past
    /// their deadline, which their connections have answered.
    fn answer_waiting(&mut self, session: &Id) {
        let Some(waiting) = self.waiting.remove(session) else {
            return;
        };
        let now = Instant::now();
        for waiter in waiting.into_iter().filter(|waiter| waiter.until > now) {
            let page = self.page(session, waiter.since);
            // INTENTIONAL: a client that stopped waiting has nobody left to tell; the event stays in the log.
            let _ = waiter.reply.send(Answer::done(page));
        }
    }

    /// Follows the session's events from after `since` on `watch`: hands it the events after `since` that the log
    /// keeps, oldest first, in one [`Backlog`], which its connection's thread makes the lines of, so that none is made
    /// in this frame; and keeps it, so that each new event of the session is sent to it in the frame it is appended.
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
        if !records.is_empty() {
            // INTENTIONAL: a connection that went has nobody to send them to; the watch is dropped at its next look.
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
    /// whose readers have gone, or whose connections went: none is waited for.
    fn send_watching(&mut self, session: &Id, event: &Event) {
        let Some(watching) = self.watching.get_mut(session) else {
            return;
        };
        let json = line_of(event);
        watching.retain(|watch| {
            if watch.state.is_gone() || !watch.state.hold_one() {
                return false;
            }
            watch
                .lines
                .send(WatchLine::New {
                    seq: event.seq,
                    json: json.clone(),
                })
                .is_ok()
        });
        if watching.is_empty() {
            self.watching.remove(session);
        }
    }

    /// How many watches are open, of every session; those whose readers have gone are dropped first.
    pub fn watchers(&mut self) -> usize {
        self.drop_gone();
        self.open_watches()
    }

    /// Drops every watch whose reader has gone, of every session: its connection's thread ends as its channel goes.
    pub fn drop_gone(&mut self) {
        self.watching.retain(|_, watching| {
            watching.retain(|watch| !watch.state.is_gone());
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
    }

    /// How many calls of the session wait.
    #[cfg(test)]
    pub fn waiting(&self, session: &Id) -> usize {
        self.waiting.get(session).map_or(0, Vec::len)
    }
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
}

impl SessionLog {
    /// The session's log, read from its file in `dir`: each line that reads, in order, its numbers rising; a line
    /// that does not read, or does not number past the one before, is passed over with a warning. A file that cannot
    /// be read is read again a few times, and then set aside, and the log starts empty; one that cannot be set aside
    /// either is not written over, and the session's events are kept in memory only until the canvas ends.
    fn load(session: &Id, dir: Option<&Path>) -> Self {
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
    /// always kept.
    fn keep(&mut self, record: Record, bytes: usize) {
        self.kept.push_back((Arc::new(record), bytes));
        self.kept_bytes += bytes;
        while self.kept.len() > 1
            && (self.kept.len() > MAX_EVENTS_KEPT || self.kept_bytes > MAX_EVENTS_KEPT_BYTES)
        {
            if let Some((_, gone)) = self.kept.pop_front() {
                self.kept_bytes -= gone;
            }
        }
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

    /// The events after `since`, as [`EventLog::page`] gives them.
    fn page(&self, session: &Id, since: u64) -> EventPage {
        let since = if since > self.newest { 0 } else { since };
        let dropped = self.dropped(since);
        let from = self.kept.partition_point(|(record, _)| record.seq <= since);
        let mut events = Vec::new();
        // The list's brackets, and each event with the comma after it, the last one's in place of the bracket.
        let mut bytes = 1;
        for (record, _) in self.kept.range(from..) {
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
        let before = log.page(&id("s1"), 0);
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
        let page = log.page(&id("s1"), 0);
        drop(log);
        let mut restarted = EventLog::open(events.clone(), Duration::ZERO).unwrap();
        let back = restarted.page(&id("s1"), 0);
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
        assert_eq!(seqs(&restarted.page(&id("s1"), 2)), [3]);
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
        let page = log.page(&id("s1"), 0);
        drop(log);
        let back = EventLog::open(events.clone(), Duration::ZERO)
            .unwrap()
            .page(&id("s1"), 0);

        assert_eq!(
            page.events[1].what,
            EventKind::Note {
                note: 2,
                item: Some(id("photo")),
                point: Some([240, 160]),
                text: "Less shine here.".into()
            }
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
        let page = log.page(&id("s1"), 0);
        drop(log);
        let back = EventLog::open(events.clone(), Duration::ZERO)
            .unwrap()
            .page(&id("s1"), 0);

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

        let one = log.page(&id("s1"), 0);
        let two = log.page(&id("s2"), 0);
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
        assert!(log.page(&id("s3"), 0).events.is_empty());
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

        let page = log.page(&id("s1"), 0);
        let total = total as u64;
        let oldest = total - MAX_EVENTS_KEPT as u64 + 1;
        assert_eq!(page.events[0].seq, oldest, "the newest are kept");
        assert_eq!(page.dropped, oldest - 1);
        assert_eq!(log.page(&id("s1"), 3).dropped, oldest - 4);
        assert_eq!(log.page(&id("s1"), oldest - 1).dropped, 0);
        assert_eq!(log.page(&id("s1"), total - 1).dropped, 0);
        // Written anew once it held twice what is kept: the kept ones, and those appended since.
        assert!(
            lines > MAX_EVENTS_KEPT && lines <= 2 * MAX_EVENTS_KEPT,
            "{lines} lines"
        );
        drop(log);
        let mut back = EventLog::open(events, Duration::ZERO).unwrap();
        let read = back.page(&id("s1"), 0);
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
        let page = log.page(&id("s1"), 0);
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
        let page = back.page(&id("s1"), 0);
        let next = press(&mut back, "s1", "again");
        drop(back);
        let mut again = EventLog::open(events, Duration::ZERO).unwrap();

        assert_eq!(seqs(&page), [1, 2]);
        assert_eq!(
            next, 3,
            "the number of the line cut short was never answered"
        );
        assert_eq!(seqs(&again.page(&id("s1"), 0)), [1, 2, 3]);
        let text = fs::read_to_string(&file).unwrap();
        assert!(
            text.ends_with("\"again\",\"label\":\"Press again\"}}}\n"),
            "{text}"
        );
    }

    #[test]
    fn a_since_past_the_newest_event_reads_as_0() {
        let mut log = EventLog::default();
        assert_eq!(log.page(&id("s1"), 41).next, 0, "an empty log");
        press(&mut log, "s1", "play");
        press(&mut log, "s1", "stop");

        let past = log.page(&id("s1"), 41);
        let newest = log.page(&id("s1"), 2);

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
        let first = log.page(&id("s1"), 0);
        let second = log.page(&id("s1"), first.next);
        assert_eq!(first.events.len(), MAX_EVENTS_PAGE);
        assert_eq!(first.next, MAX_EVENTS_PAGE as u64);
        assert_eq!(seqs(&second), (1_001..=1_010).collect::<Vec<u64>>());
        assert_eq!(second.next, 1_010);
        assert_eq!(log.page(&id("s1"), second.next).next, 1_010);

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
        let page = long.page(&id("s1"), 0);
        let json = serde_json::to_vec(&page.events).unwrap().len();
        assert!(
            page.events.len() < 400 && json <= MAX_EVENTS_PAGE_BYTES,
            "{json}"
        );
        let one_more = serde_json::to_vec(&long.page(&id("s1"), 0).events[0])
            .unwrap()
            .len();
        assert!(json + one_more > MAX_EVENTS_PAGE_BYTES, "as many as fit");
        assert_eq!(page.next, page.events.len() as u64);
        let rest = long.page(&id("s1"), page.next);
        assert_eq!(rest.events[0].seq, page.next + 1);
    }

    #[test]
    fn a_waiting_call_is_answered_by_its_sessions_first_event_and_not_by_another_sessions() {
        let mut log = EventLog::default();
        let until = Instant::now() + Duration::from_secs(60);
        let (reply, answer) = mpsc::channel();
        let (other_reply, other_answer) = mpsc::channel();
        log.wait(&id("s1"), 0, until, reply);
        log.wait(&id("s2"), 0, until, other_reply);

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
            0,
            Instant::now() - Duration::from_millis(1),
            late,
        );
        // Touching the session's calls drops the one past its deadline.
        log.wait(&id("s1"), 0, Instant::now() + Duration::from_secs(60), live);
        let waiting = log.waiting(&id("s1"));
        let (later, later_answer) = mpsc::channel();
        log.wait(
            &id("s1"),
            0,
            Instant::now() + Duration::from_millis(1),
            later,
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
        assert_eq!(seqs(&log.page(&id("s1"), 0)), [1]);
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
            serde_json::to_value(&log.page(&id("s1"), 4).events[0]).unwrap(),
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
            1,
            Instant::now() + Duration::from_secs(60),
            reply,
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
        assert_eq!(seqs(&back.page(&id("s1"), 0)), [1, 2, 3, 4, 5]);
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
            seqs(&back.page(&id("s1"), 0)),
            (1..=last).collect::<Vec<u64>>()
        );
    }
}
