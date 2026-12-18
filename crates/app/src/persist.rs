//! The boards on disk: every revision of every board, so that the boards survive a restart and `board get
//! --revision N` reads an older one back, and the values of each board's state.
//!
//! Each board has a directory, `<session>/<board>/` under the boards' directory, and each of its revisions a file
//! there, `<revision>.json`, which holds the whole board as it was ([`Saved`]): its items describe their contents,
//! which the store keeps, so a revision is small. The values of the board's state are no revision: they are one file
//! beside the revisions, `state.json`, written in place of the one before whenever they change ([`Disk::save_values`]),
//! and read back for the names the latest revision declares ([`Disk::load_values`]); values that change with a revision
//! are written beside their place before it, and moved there once it is kept ([`Disk::prepare_values`]). Nor are the
//! board's notes (canvas #19): they are one file beside the revisions too, `notes.json`, written whole in place of the
//! one before with each note written or removed, with the number the next note takes ([`Disk::save_notes`]). Nor are
//! the entries of its feeds (canvas #45): one file beside the revisions, `feeds.json`, written whole with each entry,
//! each feed with the number its next entry takes ([`Disk::save_feeds`]). Nor is where its clocks stand (canvas #49):
//! one file beside the revisions, `clocks.json`, written whole as a clock is paused or sought and as the canvas ends,
//! never while a clock only runs ([`Disk::save_clocks`]). Ids name the directories, which is why an id
//! leaves no room for a path; the file system must tell case apart, as ids do, or two boards whose ids differ only in
//! case would share a directory. Everything is private to its owner, and a file is written beside its place and moved
//! there, so that a canvas that stops while it writes leaves no half revision under a number.
//!
//! A revision is not synced to the disk on its own, so that making one costs a frame next to nothing: a power cut
//! can take the last seconds of changes with it, but never a content that a kept revision names, as the store syncs
//! each content before a revision names it. Nothing the canvas cannot read is written over or deleted unasked: a
//! board goes on after revisions that do not read rather than over them ([`Disk::load`]), values, notes and feeds that
//! do not read are set aside in the board's directory ([`Disk::load_values`], [`Disk::load_notes`],
//! [`Disk::load_feeds`]), and the directory left
//! by a board of the same id is set aside when a board is made anew ([`Disk::set_aside`]). Only `board remove` deletes
//! a board, its values and its notes with it.
//!
//! One canvas keeps its boards in a directory at a time: it holds the lock beside it ([`Disk::open`]).
//!
//! Every file here says the format it is of (canvas #74, [`mod@crate::format`]), and a file without one is of format 1.
//! A board a file of which is of a format newer than this build reads, which a newer build wrote, is held back: it is
//! not loaded, nothing in its directory is touched, and `status` lists it ([`Disk::load`]).
//!
//! A revision may be a refresh rather than history (canvas #73, [`Saved::transient`]): the board's next revision takes
//! its place, and it is deleted once that is kept ([`Disk::drop_revision`]), unless it is the board's first. So a
//! board refreshed many times holds its authored revisions, its first, and at most one refresh more, its latest. As
//! a revision is not synced, a power cut can take the latest refresh with it, and the board then goes on from its
//! last authored revision, or from its first: from older words than the refreshes it lost, but never from nothing.

use std::collections::BTreeMap;
use std::fs::{self, File, TryLockError};
use std::io::{self, Write as _};
use std::os::unix::fs::{
    DirBuilderExt as _, FileExt as _, OpenOptionsExt as _, PermissionsExt as _,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};
use std::{process, thread};

use bevy::log::warn;
use serde::{Deserialize, Serialize};
use symbios_canvas_protocol::{
    Clocks, HeldBack, HeldItem, Id, Keys, Node, State, Track, Transition, When, lock_holder,
};

use crate::feeds::{Feed, Feeds};
use crate::format::{self, FORMAT};
use crate::notes::{Note, Notes};
use crate::store::Store;

/// How the name of a file that is still being written begins. Any found as the boards load is one that a canvas
/// which stopped while it wrote left behind, and it is removed.
pub(crate) const WRITING: &str = "writing-";

/// How the name of a board's directory that is being removed begins. It is moved there in one step, so that the
/// board is gone at once, and deleted after; what a removal cut short left is deleted as the boards load. No id
/// begins with a dot, so neither this nor [`SET_ASIDE`] is ever read as a board.
pub(crate) const REMOVING: &str = ".removing-";

/// How the name of a board's directory that was set aside begins: one left by a board of the same id, kept for the
/// person to look into, as its revisions did not read. A board's values that did not read are set aside in its
/// directory under a name that begins so too, which no revision's name does.
const SET_ASIDE: &str = ".unread-";

/// The name of the file that holds the values of a board's state, in the board's directory. No revision's name is
/// it, as a revision's is a number.
const VALUES: &str = "state.json";

/// The name of the file that holds a board's notes, in the board's directory. No revision's name is it either.
const NOTES: &str = "notes.json";

/// The name of the file that holds the entries of a board's feeds, in the board's directory.
const FEEDS: &str = "feeds.json";

/// The name of the file that holds where a board's clocks stand, in the board's directory.
const CLOCKS: &str = "clocks.json";

/// The name of the file that holds where the person put a board (canvas #33): whether it is pinned, whether it is
/// archived, and when it was last in use ([`Shelf`]).
const SHELF: &str = "shelf.json";

/// The highest revision number the canvas reads. A file numbered past it was not written by a canvas, and is left
/// alone; up to it, a number stays exact as a JSON number in any client.
const LAST_REVISION: u64 = 1 << 53;

/// The highest number a note takes, as for revisions: up to it, a number stays exact as a JSON number in any client.
/// A file of notes that numbers one past it, or gives the next note a number past one more, does not read.
pub const LAST_NOTE: u64 = 1 << 53;

/// Tells apart the directories one canvas moves aside.
static MOVED_ASIDE: AtomicU64 = AtomicU64::new(0);

/// Tells apart the files of values one canvas writes, beside their place, before each is moved there.
static VALUES_WRITTEN: AtomicU64 = AtomicU64::new(0);

/// Tells apart the files of notes one canvas writes, beside their place, before each is moved there.
static NOTES_WRITTEN: AtomicU64 = AtomicU64::new(0);

/// Tells apart the files of feeds one canvas writes, beside their place, before each is moved there.
static FEEDS_WRITTEN: AtomicU64 = AtomicU64::new(0);

/// Tells apart the files of clocks one canvas writes, beside their place, before each is moved there.
static CLOCKS_WRITTEN: AtomicU64 = AtomicU64::new(0);

/// Tells apart the files of where boards were put that one canvas writes (canvas #33).
static SHELVES_WRITTEN: AtomicU64 = AtomicU64::new(0);

/// How often the lock is tried while another canvas holds it.
const LOCK_POLL: Duration = Duration::from_millis(50);

/// A board as one of its revisions holds it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Saved {
    /// The format the revision is of (canvas #74): [`FORMAT`] as it is written, and 1 in a revision of a build before
    /// the number. One newer than this build reads does not read ([`format::known`]).
    #[serde(default = "format::first", deserialize_with = "format::known")]
    pub format: u32,
    /// The session the board belongs to.
    pub session: Id,
    /// The board's id in its session.
    pub board: Id,
    /// Where the board stands in the order the boards were made, which is the order of their tabs.
    pub made: u64,
    /// The title on its tab.
    pub title: String,
    /// The revision this is.
    pub revision: u64,
    /// Its layout; none for the default, one column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<Node>,
    /// Its items, in the order they were put.
    pub items: Vec<HeldItem>,
    /// The names of its state its document declares, each with its starting value; the values themselves are not
    /// a revision's ([`Disk::save_values`]).
    #[serde(default, skip_serializing_if = "State::is_empty")]
    pub state: State,
    /// The keys its document binds, each with its actions; none in a revision of a build before them.
    #[serde(default, skip_serializing_if = "Keys::is_empty")]
    pub keys: Keys,
    /// The values its document follows, each with its actions; none in a revision of a build before them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub when: Vec<When>,
    /// The clocks its document declares; none in a revision of a build before them. Where they stand is not a
    /// revision's ([`Disk::save_clocks`]).
    #[serde(default, skip_serializing_if = "Clocks::is_empty")]
    pub clocks: Clocks,
    /// The tracks its document moves its properties with; none in a revision of a build before them (canvas #50).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracks: Vec<Track>,
    /// The properties its document eases to a new value as they change; none in a revision of a build before them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transitions: Vec<Transition>,
    /// Whether the revision is a refresh rather than history (canvas #73): the board's next revision takes its place,
    /// and it is deleted once that is kept. None is in a revision of a build before it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub transient: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// The values of a board's state, as its file of values holds them, with whose they are.
#[derive(Serialize)]
struct ValuesOut<'a> {
    format: u32,
    session: &'a Id,
    board: &'a Id,
    values: &'a State,
}

/// A board's file of values as it is read back.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ValuesIn {
    #[serde(
        rename = "format",
        default = "format::first",
        deserialize_with = "format::known"
    )]
    _format: u32,
    session: Id,
    board: Id,
    values: State,
}

/// A board's notes as their file holds them, with whose they are and the number the next note takes.
#[derive(Serialize)]
struct NotesOut<'a> {
    format: u32,
    session: &'a Id,
    board: &'a Id,
    next: u64,
    notes: &'a [Note],
}

/// A board's file of notes as it is read back.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NotesIn {
    #[serde(
        rename = "format",
        default = "format::first",
        deserialize_with = "format::known"
    )]
    _format: u32,
    session: Id,
    board: Id,
    next: u64,
    notes: Vec<Note>,
}

/// The entries of a board's feeds as their file holds them, with whose they are.
#[derive(Serialize)]
struct FeedsOut<'a> {
    format: u32,
    session: &'a Id,
    board: &'a Id,
    feeds: &'a Feeds,
}

/// A board's file of feeds as it is read back.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FeedsIn {
    #[serde(
        rename = "format",
        default = "format::first",
        deserialize_with = "format::known"
    )]
    _format: u32,
    session: Id,
    board: Id,
    feeds: Feeds,
}

/// Where a board's clocks stand, as their file holds them, with whose they are.
#[derive(Serialize)]
struct ClocksOut<'a> {
    format: u32,
    session: &'a Id,
    board: &'a Id,
    clocks: &'a BTreeMap<Id, f64>,
}

/// Where the person put a board (canvas #33), which no revision holds: one file beside its revisions, [`SHELF`],
/// written whole as it changes ([`Disk::save_shelf`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shelf {
    /// Whether the person pinned it, so that it is never archived for being left unused.
    #[serde(default, skip_serializing_if = "is_false")]
    pub pinned: bool,
    /// Whether it is archived: kept, with no tab, until it is brought back.
    #[serde(default, skip_serializing_if = "is_false")]
    pub archived: bool,
    /// When it was last in use, in seconds since the Unix epoch ([`crate::boards::Board::used`]), written at most once
    /// an hour; none before it was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<f64>,
}

/// A board's shelf as its file holds it, with whose it is.
#[derive(Serialize)]
struct ShelfOut<'a> {
    format: u32,
    session: &'a Id,
    board: &'a Id,
    #[serde(flatten)]
    shelf: &'a Shelf,
}

/// A board's file of its shelf as it is read back.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShelfIn {
    #[serde(
        rename = "format",
        default = "format::first",
        deserialize_with = "format::known"
    )]
    _format: u32,
    session: Id,
    board: Id,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    archived: bool,
    #[serde(default)]
    used: Option<f64>,
}

/// A board's file of clocks as it is read back.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClocksIn {
    #[serde(
        rename = "format",
        default = "format::first",
        deserialize_with = "format::known"
    )]
    _format: u32,
    session: Id,
    board: Id,
    clocks: BTreeMap<Id, f64>,
}

/// What a revision says of itself, read loosely, whatever else it holds (canvas #33): its format, and whether it is a
/// refresh. The collector reads revisions so ([`crate::collect`]), and so does the person's history (canvas #32).
#[derive(Debug, Deserialize)]
pub(crate) struct Header {
    /// Its format, 1 when it says none.
    #[serde(default = "format::first")]
    pub format: u32,
    /// Whether it is a refresh ([`Saved::transient`]).
    #[serde(default)]
    pub transient: bool,
}

/// The files beside a board's revisions, each of which says its format: one of a newer format holds the board back
/// ([`Disk::load`]).
pub(crate) const SIDE_FILES: [&str; 5] = [VALUES, NOTES, FEEDS, CLOCKS, SHELF];

/// The revision a file of a board's directory is, by its name, `<revision>.json`; none for any other file, and for a
/// number past [`LAST_REVISION`], which no canvas wrote.
pub(crate) fn revision_number(name: &str) -> Option<u64> {
    name.strip_suffix(".json")
        .and_then(|number| number.parse::<u64>().ok())
        .filter(|revision| (1..=LAST_REVISION).contains(revision))
}

/// Sets the revision `revision` of the board in `board_dir`, one that does not read and that the board went on past,
/// aside in that directory under a name of its own that begins with [`SET_ASIDE`] ([`Disk::load`]). Where it is kept
/// now, or, when it could not be set aside, where it stays and why: the collector then holds up on it, and says so.
fn set_aside_revision(board_dir: &Path, revision: u64) -> Option<String> {
    let path = board_dir.join(format!("{revision}.json"));
    let since = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let aside = board_dir.join(format!(
        "{SET_ASIDE}revision-{revision}-{since}-{}.json",
        MOVED_ASIDE.fetch_add(1, Ordering::Relaxed)
    ));
    match fs::rename(&path, &aside) {
        Ok(()) => Some(aside.display().to_string()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => Some(format!(
            "{} stays, as it could not be set aside: {error}",
            path.display()
        )),
    }
}

/// The boards on disk as they load ([`Disk::load`]).
#[derive(Debug, Default, PartialEq)]
pub struct Loaded {
    /// Every board at the latest revision that reads, in the order they were made.
    pub boards: Vec<Saved>,
    /// The boards held back, as a file of each is of a format newer than this build reads (canvas #74), ordered by
    /// session and board.
    pub held_back: Vec<HeldBack>,
}

/// Why a revision does not read ([`Disk::read`]).
#[derive(Debug)]
enum Unread {
    /// It is of a format newer than this build reads, which a newer build wrote.
    Newer(u32),
    /// It does not read otherwise, as one a full disk cut short.
    Broken(io::Error),
}

/// The boards' directory, and the lock that makes this canvas the only one that keeps boards there.
#[derive(Debug)]
pub struct Disk {
    dir: PathBuf,
    /// Held while the canvas runs.
    _lock: File,
    /// The store whose contents each revision written names are noted as used in, before it is written (canvas #33,
    /// [`Store::touch_named`]), once the canvas runs ([`Disk::name_in`]); none as the boards load, and in tests.
    store: Option<Store>,
}

/// Takes the lock beside the directory `dir` that holds the canvas's `what`, `<dir>.lock`, made private to its owner
/// with the directory above it when they are missing, and writes this process's id into it. A lock that another
/// canvas holds is waited for up to `wait`, as one that is stopping takes a moment to let go; past that, this canvas
/// is refused with the holder's process id. The lock is held for as long as the file is.
pub fn lock_beside(dir: &Path, what: &str, wait: Duration) -> Result<File, String> {
    let failed = |error: io::Error| format!("the canvas's {what} at {}: {error}", dir.display());
    let lock_path = dir.with_extension("lock");
    if let Some(parent) = lock_path.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(failed)?;
    }
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&lock_path)
        .map_err(failed)?;
    let started = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) if started.elapsed() < wait => thread::sleep(LOCK_POLL),
            Err(TryLockError::WouldBlock) => {
                let holder =
                    lock_holder(&lock_path).map_or_else(String::new, |pid| format!(" (pid {pid})"));
                return Err(format!(
                    "another canvas{holder} keeps its {what} in {}, and two canvases cannot share them: stop that one \
                     first, or give this one directories of its own with XDG_DATA_HOME and XDG_STATE_HOME",
                    dir.display()
                ));
            }
            Err(TryLockError::Error(error)) => return Err(failed(error)),
        }
    }
    lock.set_len(0)
        .and_then(|()| lock.write_all_at(format!("{}\n", process::id()).as_bytes(), 0))
        .map_err(failed)?;
    Ok(lock)
}

impl Disk {
    /// Opens the boards' directory `dir`, private to its owner, and takes the lock beside it, `<dir>.lock`. A lock
    /// that another canvas holds is waited for up to `wait`, as one that is stopping takes a moment to let go; past
    /// that, this canvas is refused with the holder's process id.
    pub fn open(dir: &Path, wait: Duration) -> Result<Self, String> {
        let failed =
            |error: io::Error| format!("the canvas's boards at {}: {error}", dir.display());
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(failed)?;
        if fs::metadata(dir).map_err(failed)?.permissions().mode() & 0o077 != 0 {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(failed)?;
        }
        let lock = lock_beside(dir, "boards", wait)?;
        Ok(Self {
            dir: dir.to_owned(),
            _lock: lock,
            store: None,
        })
    }

    /// Every board at the latest revision that reads, in the order they were made, and the boards held back. A
    /// revision that does not read, such as one a full disk cut short, is passed over for the one before it, and the
    /// log says so. Its number is not used again: the board goes on with a copy of the revision that reads, numbered
    /// after every revision on disk, so that no number ever names two different boards and nothing there is written
    /// over; the revisions passed over are then set aside in the board's directory, under names that begin with
    /// [`SET_ASIDE`], which nothing reads as a revision, so that the collector neither leaves the board's revisions as
    /// they are for them nor holds the collecting of contents up (canvas #33). A board is held back instead (canvas
    /// #74) when the first of its revisions, from the latest, that does not read as broken is of a format newer than
    /// this build reads, or when a file beside its revisions is ([`SIDE_FILES`]): a newer build wrote it, and the board
    /// is not loaded, nothing in its directory is touched, and the log says so. What removals cut short left is
    /// deleted.
    pub fn load(&self) -> Result<Loaded, String> {
        let failed =
            |error: io::Error| format!("reading the boards at {}: {error}", self.dir.display());
        let mut loaded = Loaded::default();
        for (session, session_dir) in ids_in(&self.dir).map_err(failed)? {
            finish_removals(&session_dir);
            for (board, board_dir) in ids_in(&session_dir).map_err(failed)? {
                let mut revisions = Vec::new();
                let mut left = Vec::new();
                for entry in fs::read_dir(&board_dir).map_err(failed)? {
                    let name = entry.map_err(failed)?.file_name();
                    let name = name.to_string_lossy();
                    if name.starts_with(WRITING) {
                        left.push(board_dir.join(name.as_ref()));
                    } else if let Some(revision) = revision_number(&name) {
                        revisions.push(revision);
                    }
                }
                revisions.sort_unstable_by(|a, b| b.cmp(a));
                let highest = revisions.first().copied();
                let mut latest = None;
                let mut newer = None;
                let mut passed_over = Vec::new();
                for revision in revisions {
                    match self.read_revision(&session, &board, revision) {
                        Ok(Some(saved)) => {
                            latest = Some(saved);
                            break;
                        }
                        Ok(None) => {}
                        Err(Unread::Newer(format)) => {
                            newer = Some((format!("{revision}.json"), format));
                            break;
                        }
                        Err(Unread::Broken(error)) => {
                            warn!(
                                "board {session}/{board}: revision {revision} does not read, and is passed over: {error}"
                            );
                            passed_over.push(revision);
                        }
                    }
                }
                if let Some((file, format)) = newer.or_else(|| side_newer(&board_dir)) {
                    warn!(
                        "board {session}/{board} is held back, and left as it is on disk: its {file} is of format \
                         {format}, which a newer build wrote; this build, {}, reads format {FORMAT} and older",
                        format::BUILD
                    );
                    loaded.held_back.push(HeldBack {
                        session: session.clone(),
                        board,
                        file,
                        format,
                    });
                    continue;
                }
                for path in left {
                    // INTENTIONAL: best effort; one left again is removed at the next start.
                    let _ = fs::remove_file(path);
                }
                let Some(mut saved) = latest else {
                    warn!("board {session}/{board} has no revision that reads, and is left out");
                    continue;
                };
                if let Some(highest) = highest.filter(|highest| *highest > saved.revision) {
                    let read = saved.revision;
                    saved.revision = highest + 1;
                    // Written by this build, so of its format, whatever the one it was read from said.
                    saved.format = FORMAT;
                    self.save(&saved).map_err(|error| {
                        format!(
                            "board {session}/{board}: keeping its revision {read} again as {}, after the revisions \
                             that do not read: {error}",
                            saved.revision
                        )
                    })?;
                    let aside: Vec<String> = passed_over
                        .iter()
                        .filter_map(|revision| set_aside_revision(&board_dir, *revision))
                        .collect();
                    warn!(
                        "board {session}/{board} goes on from revision {read}, kept again as {}; the revisions after \
                         {read} do not read, and are kept for the person to look into: {}",
                        saved.revision,
                        aside.join(", ")
                    );
                }
                loaded.boards.push(saved);
            }
        }
        loaded.boards.sort_by_key(|saved| saved.made);
        loaded
            .held_back
            .sort_by(|a, b| (&a.session, &a.board).cmp(&(&b.session, &b.board)));
        Ok(loaded)
    }

    /// Notes in `store`, from now on, each content a revision names as used as the revision is written
    /// ([`Disk::save`]), so that the collector, which may have read the boards before it was written, keeps what it
    /// names (canvas #33).
    pub fn name_in(&mut self, store: Store) {
        self.store = Some(store);
    }

    /// The boards' directory, which the collector reads (canvas #33, [`crate::collect`]).
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Writes a board's revision, once the contents it names are noted as used ([`Disk::name_in`]).
    pub fn save(&self, saved: &Saved) -> io::Result<()> {
        let dir = self.board_dir(&saved.session, &saved.board);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)?;
        let json = serde_json::to_vec(saved).map_err(io::Error::other)?;
        if let Some(store) = &self.store {
            store.touch_named(&json);
        }
        let writing = dir.join(format!("{WRITING}{}-{}", process::id(), saved.revision));
        let written = write_new(&writing, &json)
            .and_then(|()| fs::rename(&writing, dir.join(format!("{}.json", saved.revision))));
        if written.is_err() {
            // INTENTIONAL: best effort; one left is removed at the next start.
            let _ = fs::remove_file(&writing);
        }
        written
    }

    /// Deletes a revision of a board that a later one took the place of, a refresh (canvas #73): best effort, as one
    /// left is only a revision more, and the log says why it stays.
    pub fn drop_revision(&self, session: &Id, board: &Id, revision: u64) {
        let path = self
            .board_dir(session, board)
            .join(format!("{revision}.json"));
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => warn!(
                "board {session}/{board}: revision {revision}, a refresh a later revision took the place of, could \
                 not be deleted, and stays: {error}"
            ),
        }
    }

    /// One revision of a board, or `None` when the board has no such revision. One of a format newer than this build
    /// reads does not read, and says so.
    pub fn read(&self, session: &Id, board: &Id, revision: u64) -> io::Result<Option<Saved>> {
        self.read_revision(session, board, revision)
            .map_err(|unread| match unread {
                Unread::Newer(format) => io::Error::other(format::newer(format)),
                Unread::Broken(error) => error,
            })
    }

    /// [`Disk::read`], with why a revision does not read: a format newer than this build reads, told by the format the
    /// revision says when it does not read as one of this build's, or anything else.
    fn read_revision(
        &self,
        session: &Id,
        board: &Id,
        revision: u64,
    ) -> Result<Option<Saved>, Unread> {
        let path = self
            .board_dir(session, board)
            .join(format!("{revision}.json"));
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(Unread::Broken(error)),
        };
        let saved: Saved = serde_json::from_slice(&bytes).map_err(|error| {
            match format::of(&bytes).filter(|format| *format > FORMAT) {
                Some(format) => Unread::Newer(format),
                None => Unread::Broken(io::Error::other(error)),
            }
        })?;
        if saved.session != *session || saved.board != *board || saved.revision != revision {
            return Err(Unread::Broken(io::Error::other(format!(
                "{} holds revision {} of {}/{}",
                path.display(),
                saved.revision,
                saved.session,
                saved.board
            ))));
        }
        Ok(Some(saved))
    }

    /// Writes the values of a board's state in place of those written before, beside its revisions: as a revision
    /// is, written beside its place and moved there, private to its owner and not synced on its own.
    pub fn save_values(&self, session: &Id, board: &Id, values: &State) -> io::Result<()> {
        self.prepare_values(session, board, values)?.commit()
    }

    /// Writes the values of a board's state beside their place, and moves them there only when the values written
    /// are committed ([`Prepared::commit`]), so that what else must be kept with them, a revision, can be kept in
    /// between: values written so and never committed are removed ([`Prepared`]'s drop), and the values in place
    /// stay as they were.
    pub fn prepare_values(&self, session: &Id, board: &Id, values: &State) -> io::Result<Prepared> {
        let dir = self.board_dir(session, board);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)?;
        let json = serde_json::to_vec(&ValuesOut {
            format: FORMAT,
            session,
            board,
            values,
        })
        .map_err(io::Error::other)?;
        let writing = dir.join(format!(
            "{WRITING}{}-state-{}",
            process::id(),
            VALUES_WRITTEN.fetch_add(1, Ordering::Relaxed)
        ));
        let prepared = Prepared {
            writing,
            place: dir.join(VALUES),
            moved: false,
        };
        write_new(&prepared.writing, &json)?;
        Ok(prepared)
    }

    /// The values of a board's state that the disk keeps, or `None` when it keeps none, as for a board that has
    /// never had one set. They are read as they were written: which of them the board keeps, its latest revision
    /// says. A file of values that does not read, such as one a later build wrote, is set aside under a name of its
    /// own in the board's directory, which no load reads, and the log says so: the board's state starts from its
    /// starting values, and nothing that was there is written over. One that cannot be set aside fails the load.
    pub fn load_values(&self, session: &Id, board: &Id) -> Result<Option<State>, String> {
        let dir = self.board_dir(session, board);
        let path = dir.join(VALUES);
        let read = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<ValuesIn>(&bytes)
                .map_err(|error| error.to_string())
                .and_then(|saved| {
                    if saved.session == *session && saved.board == *board {
                        Ok(saved.values)
                    } else {
                        Err(format!(
                            "it holds the values of {}/{}",
                            saved.session, saved.board
                        ))
                    }
                }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => Err(error.to_string()),
        };
        let error = match read {
            Ok(values) => return Ok(Some(values)),
            Err(error) => error,
        };
        let since = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let aside = dir.join(format!(
            "{SET_ASIDE}state-{since}-{}.json",
            MOVED_ASIDE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::rename(&path, &aside).map_err(|set_aside| {
            format!(
                "board {session}/{board}: its values at {} do not read ({error}), and could not be set aside, so as \
                 not to be written over: {set_aside}",
                path.display()
            )
        })?;
        warn!(
            "board {session}/{board}: its values do not read, and start from the starting values its document \
             declares; what was there is kept at {}: {error}",
            aside.display()
        );
        Ok(None)
    }

    /// Writes a board's notes, all of them, with the number the next note takes, in place of those written before,
    /// beside its revisions: as its values are, written beside their place and moved there, private to its owner and
    /// not synced on its own.
    pub fn save_notes(&self, session: &Id, board: &Id, notes: &Notes) -> io::Result<()> {
        let dir = self.board_dir(session, board);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)?;
        let json = serde_json::to_vec(&NotesOut {
            format: FORMAT,
            session,
            board,
            next: notes.next,
            notes: &notes.list,
        })
        .map_err(io::Error::other)?;
        let writing = dir.join(format!(
            "{WRITING}{}-notes-{}",
            process::id(),
            NOTES_WRITTEN.fetch_add(1, Ordering::Relaxed)
        ));
        let written =
            write_new(&writing, &json).and_then(|()| fs::rename(&writing, dir.join(NOTES)));
        if written.is_err() {
            // INTENTIONAL: best effort; one left is removed at the next start.
            let _ = fs::remove_file(&writing);
        }
        written
    }

    /// The notes of a board that the disk keeps, oldest first, or `None` when it keeps none, as for a board no note
    /// was ever written on, or one a build before notes kept. The number the next note takes is one past every note
    /// read, whatever the file says. A file of notes that does not read, such as one a later build wrote, or one that
    /// numbers a note past [`LAST_NOTE`], is set aside under a name of its own in the board's directory, as values that
    /// do not read are ([`Disk::load_values`]), and the log says so: the board starts with no notes, and nothing that
    /// was there is written over. The numbers it gave out stay given, as far as it still shows them
    /// ([`numbered_past`]), so that a `note` event an agent holds never names a note written after it. One that cannot
    /// be set aside fails the load.
    pub fn load_notes(&self, session: &Id, board: &Id) -> Result<Option<Notes>, String> {
        let dir = self.board_dir(session, board);
        let path = dir.join(NOTES);
        let bytes = match fs::read(&path) {
            Ok(bytes) => Ok(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => Err(error.to_string()),
        };
        let read = bytes.as_deref().map_err(Clone::clone).and_then(|bytes| {
            let saved =
                serde_json::from_slice::<NotesIn>(bytes).map_err(|error| error.to_string())?;
            if saved.session != *session || saved.board != *board {
                return Err(format!(
                    "it holds the notes of {}/{}",
                    saved.session, saved.board
                ));
            }
            if saved.next > LAST_NOTE + 1
                || saved
                    .notes
                    .iter()
                    .any(|note| !(1..=LAST_NOTE).contains(&note.note))
            {
                return Err(format!(
                    "it numbers a note outside 1 to {LAST_NOTE}, the numbers a note takes"
                ));
            }
            Ok(saved)
        });
        let error = match read {
            Ok(saved) => {
                let mut list = saved.notes;
                list.sort_by_key(|note| note.note);
                let past = list.last().map_or(1, |note| note.note + 1);
                return Ok(Some(Notes {
                    list,
                    next: saved.next.max(past),
                }));
            }
            Err(error) => error,
        };
        let next = bytes.as_deref().map_or(1, numbered_past);
        let since = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let aside = dir.join(format!(
            "{SET_ASIDE}notes-{since}-{}.json",
            MOVED_ASIDE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::rename(&path, &aside).map_err(|set_aside| {
            format!(
                "board {session}/{board}: its notes at {} do not read ({error}), and could not be set aside, so as \
                 not to be written over: {set_aside}",
                path.display()
            )
        })?;
        warn!(
            "board {session}/{board}: its notes do not read, and the board starts with none, its next note numbered \
             {next}; what was there is kept at {}: {error}",
            aside.display()
        );
        Ok((next > 1).then(|| Notes {
            list: Vec::new(),
            next,
        }))
    }

    /// Writes where a board's clocks stand, each by its name, in place of what was written before, beside its
    /// revisions, as its feeds are ([`Disk::save_feeds`]).
    pub fn save_clocks(
        &self,
        session: &Id,
        board: &Id,
        clocks: &BTreeMap<Id, f64>,
    ) -> io::Result<()> {
        let dir = self.board_dir(session, board);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)?;
        let json = serde_json::to_vec(&ClocksOut {
            format: FORMAT,
            session,
            board,
            clocks,
        })
        .map_err(io::Error::other)?;
        let writing = dir.join(format!(
            "{WRITING}{}-clocks-{}",
            process::id(),
            CLOCKS_WRITTEN.fetch_add(1, Ordering::Relaxed)
        ));
        let written =
            write_new(&writing, &json).and_then(|()| fs::rename(&writing, dir.join(CLOCKS)));
        if written.is_err() {
            // INTENTIONAL: best effort; one left is removed at the next start.
            let _ = fs::remove_file(&writing);
        }
        written
    }

    /// Where a board's clocks stood when they were last kept, each by its name, or `None` when the disk keeps
    /// nothing of them. Which of them the board keeps, its latest revision says. A file that does not read, such as
    /// one a later build wrote, or one that gives a position that is no finite number, is set aside as values that do
    /// not read are ([`Disk::load_values`]), and the board's clocks stand at 0. One that cannot be set aside fails the
    /// load.
    pub fn load_clocks(
        &self,
        session: &Id,
        board: &Id,
    ) -> Result<Option<BTreeMap<Id, f64>>, String> {
        let dir = self.board_dir(session, board);
        let path = dir.join(CLOCKS);
        let read = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<ClocksIn>(&bytes)
                .map_err(|error| error.to_string())
                .and_then(|saved| {
                    if saved.session != *session || saved.board != *board {
                        Err(format!(
                            "it holds the clocks of {}/{}",
                            saved.session, saved.board
                        ))
                    } else if let Some((name, _)) =
                        saved.clocks.iter().find(|(_, at)| !at.is_finite())
                    {
                        Err(format!("the clock `{name}` stands at no finite position"))
                    } else {
                        Ok(saved.clocks)
                    }
                }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => Err(error.to_string()),
        };
        let error = match read {
            Ok(clocks) => return Ok(Some(clocks)),
            Err(error) => error,
        };
        let since = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let aside = dir.join(format!(
            "{SET_ASIDE}clocks-{since}-{}.json",
            MOVED_ASIDE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::rename(&path, &aside).map_err(|set_aside| {
            format!(
                "board {session}/{board}: its clocks at {} do not read ({error}), and could not be set aside, so as \
                 not to be written over: {set_aside}",
                path.display()
            )
        })?;
        warn!(
            "board {session}/{board}: where its clocks stood does not read, and they stand at 0; what was there is kept \
             at {}: {error}",
            aside.display()
        );
        Ok(None)
    }

    /// Writes where the person put a board (canvas #33) in place of what was written before, beside its revisions, as
    /// where its clocks stand is ([`Disk::save_clocks`]).
    pub fn save_shelf(&self, session: &Id, board: &Id, shelf: &Shelf) -> io::Result<()> {
        let dir = self.board_dir(session, board);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)?;
        let json = serde_json::to_vec(&ShelfOut {
            format: FORMAT,
            session,
            board,
            shelf,
        })
        .map_err(io::Error::other)?;
        let writing = dir.join(format!(
            "{WRITING}{}-shelf-{}",
            process::id(),
            SHELVES_WRITTEN.fetch_add(1, Ordering::Relaxed)
        ));
        let written =
            write_new(&writing, &json).and_then(|()| fs::rename(&writing, dir.join(SHELF)));
        if written.is_err() {
            // INTENTIONAL: best effort; one left is removed at the next start.
            let _ = fs::remove_file(&writing);
        }
        written
    }

    /// Where the person put a board (canvas #33), as its file holds it: none put anywhere when there is none. One that
    /// does not read, as one a later build wrote, is set aside, as values that do not read are ([`Disk::load_values`]),
    /// and the board is neither pinned nor archived; one that cannot be set aside fails the load.
    pub fn load_shelf(&self, session: &Id, board: &Id) -> Result<Shelf, String> {
        let dir = self.board_dir(session, board);
        let path = dir.join(SHELF);
        let read = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<ShelfIn>(&bytes)
                .map_err(|error| error.to_string())
                .and_then(|saved| {
                    if saved.session != *session || saved.board != *board {
                        Err(format!(
                            "it holds where {}/{} was put",
                            saved.session, saved.board
                        ))
                    } else {
                        Ok(Shelf {
                            pinned: saved.pinned,
                            archived: saved.archived,
                            used: saved.used.filter(|used| used.is_finite()),
                        })
                    }
                }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Shelf::default()),
            Err(error) => Err(error.to_string()),
        };
        let error = match read {
            Ok(shelf) => return Ok(shelf),
            Err(error) => error,
        };
        let since = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let aside = dir.join(format!(
            "{SET_ASIDE}shelf-{since}-{}.json",
            MOVED_ASIDE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::rename(&path, &aside).map_err(|set_aside| {
            format!(
                "board {session}/{board}: where it was put, at {}, does not read ({error}), and could not be set \
                 aside, so as not to be written over: {set_aside}",
                path.display()
            )
        })?;
        warn!(
            "board {session}/{board}: where it was put does not read, and it is neither pinned nor archived; what was \
             there is kept at {}: {error}",
            aside.display()
        );
        Ok(Shelf::default())
    }

    /// When a board's revision was written, by the system's clock; none when the disk cannot say.
    pub fn written_at(&self, session: &Id, board: &Id, revision: u64) -> Option<SystemTime> {
        fs::metadata(
            self.board_dir(session, board)
                .join(format!("{revision}.json")),
        )
        .and_then(|meta| meta.modified())
        .ok()
    }

    /// The numbers of the revisions of a board the disk keeps, oldest first, from its directory alone, none of them
    /// read, so that the frame that asks waits on no board's size: the board's history as the person steps through it
    /// (canvas #32). A refresh is deleted as the revision that takes its place is written (canvas #73), so that all but
    /// the latest are revisions its agent authored, but for a refresh that a crash left, until the collector deletes
    /// it.
    pub fn revisions(&self, session: &Id, board: &Id) -> Vec<u64> {
        let Ok(entries) = fs::read_dir(self.board_dir(session, board)) else {
            return Vec::new();
        };
        let mut revisions: Vec<u64> = entries
            .flatten()
            .filter_map(|entry| revision_number(&entry.file_name().to_string_lossy()))
            .collect();
        revisions.sort_unstable();
        revisions
    }

    /// Writes the entries of a board's feeds, all of them, each feed with the number its next entry takes, in place of
    /// those written before, beside its revisions, as its notes are ([`Disk::save_notes`]).
    pub fn save_feeds(&self, session: &Id, board: &Id, feeds: &Feeds) -> io::Result<()> {
        let dir = self.board_dir(session, board);
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)?;
        let json = serde_json::to_vec(&FeedsOut {
            format: FORMAT,
            session,
            board,
            feeds,
        })
        .map_err(io::Error::other)?;
        let writing = dir.join(format!(
            "{WRITING}{}-feeds-{}",
            process::id(),
            FEEDS_WRITTEN.fetch_add(1, Ordering::Relaxed)
        ));
        let written =
            write_new(&writing, &json).and_then(|()| fs::rename(&writing, dir.join(FEEDS)));
        if written.is_err() {
            // INTENTIONAL: best effort; one left is removed at the next start.
            let _ = fs::remove_file(&writing);
        }
        written
    }

    /// The entries of a board's feeds that the disk keeps, each feed's oldest first, with their bytes counted, or
    /// `None` when it keeps none, as for a board no entry was ever written on. Each feed's next entry is numbered past
    /// every entry read, whatever the file says. A file of feeds that does not read, such as one a later build wrote,
    /// one that numbers an entry past [`LAST_NOTE`], or one that holds what the canvas does not keep, such as an
    /// entry's `time` that is not finite or past the year 9999, spans a `say` refuses, or entries past their caps
    /// ([`crate::feeds::check_kept`]), is set aside as notes that do not read are ([`Disk::load_notes`]): the board
    /// starts with no entries, and each feed numbers on past what the file still shows ([`feeds_numbered_past`]), so
    /// that a `chat` event an agent holds never names an entry written after it. One that cannot be set aside fails
    /// the load.
    pub fn load_feeds(&self, session: &Id, board: &Id) -> Result<Option<Feeds>, String> {
        let dir = self.board_dir(session, board);
        let path = dir.join(FEEDS);
        let bytes = match fs::read(&path) {
            Ok(bytes) => Ok(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => Err(error.to_string()),
        };
        let read = bytes.as_deref().map_err(Clone::clone).and_then(|bytes| {
            let saved =
                serde_json::from_slice::<FeedsIn>(bytes).map_err(|error| error.to_string())?;
            if saved.session != *session || saved.board != *board {
                return Err(format!(
                    "it holds the feeds of {}/{}",
                    saved.session, saved.board
                ));
            }
            if saved.feeds.values().any(|feed| {
                feed.next > LAST_NOTE + 1
                    || feed
                        .entries
                        .iter()
                        .any(|entry| !(1..=LAST_NOTE).contains(&entry.entry))
            }) {
                return Err(format!(
                    "it numbers an entry outside 1 to {LAST_NOTE}, the numbers an entry takes"
                ));
            }
            let feeds: Feeds = saved
                .feeds
                .into_iter()
                .map(|(id, feed)| {
                    let mut entries = feed.entries;
                    entries.sort_by_key(|entry| entry.entry);
                    let past = entries.last().map_or(1, |entry| entry.entry + 1);
                    (id, Feed::of(feed.next.max(past), entries))
                })
                .collect();
            crate::feeds::check_kept(&feeds)?;
            Ok(feeds)
        });
        let error = match read {
            Ok(feeds) => return Ok(Some(feeds)),
            Err(error) => error,
        };
        let numbered = bytes
            .as_deref()
            .map_or_else(|_| Feeds::new(), feeds_numbered_past);
        let since = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let aside = dir.join(format!(
            "{SET_ASIDE}feeds-{since}-{}.json",
            MOVED_ASIDE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::rename(&path, &aside).map_err(|set_aside| {
            format!(
                "board {session}/{board}: its feeds at {} do not read ({error}), and could not be set aside, so as \
                 not to be written over: {set_aside}",
                path.display()
            )
        })?;
        warn!(
            "board {session}/{board}: its feeds do not read, and the board starts with no entries, each feed \
             numbering on past what was there; what was there is kept at {}: {error}",
            aside.display()
        );
        Ok((!numbered.is_empty()).then_some(numbered))
    }

    /// Removes a board and every revision of it. Its directory is first moved aside under a name that is no id, in
    /// one step, so that the board is gone whatever happens next, and then deleted; anything left of it is deleted
    /// as the boards next load.
    pub fn remove(&self, session: &Id, board: &Id) -> io::Result<()> {
        let Some(aside) = self.move_aside(session, board, REMOVING)? else {
            return Ok(());
        };
        if let Err(error) = fs::remove_dir_all(&aside) {
            warn!(
                "board {session}/{board} is removed, but {} could not be deleted yet: {error}",
                aside.display()
            );
        }
        // INTENTIONAL: a session directory with other boards in it stays.
        let _ = fs::remove_dir(self.dir.join(session.as_str()));
        Ok(())
    }

    /// Sets aside the directory a board of this id left, such as one whose revisions did not read, so that a board
    /// made anew under the id starts clean and nothing that was there is lost. Where it went, when there was one.
    pub fn set_aside(&self, session: &Id, board: &Id) -> io::Result<Option<PathBuf>> {
        self.move_aside(session, board, SET_ASIDE)
    }

    /// Moves a board's directory, in one step, to a name in its session's directory that begins with `prefix`.
    fn move_aside(&self, session: &Id, board: &Id, prefix: &str) -> io::Result<Option<PathBuf>> {
        let since = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let aside = self.dir.join(session.as_str()).join(format!(
            "{prefix}{board}-{since}-{}",
            MOVED_ASIDE.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::rename(self.board_dir(session, board), &aside) {
            Ok(()) => Ok(Some(aside)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn board_dir(&self, session: &Id, board: &Id) -> PathBuf {
        self.dir.join(session.as_str()).join(board.as_str())
    }
}

/// Values of a board's state written beside their place ([`Disk::prepare_values`]), to be moved there. Dropped
/// without that, they are removed, best effort: one left is removed as the boards next load.
#[derive(Debug)]
pub struct Prepared {
    writing: PathBuf,
    place: PathBuf,
    moved: bool,
}

impl Prepared {
    /// Moves the values into their place, in one step, in place of those written before.
    pub fn commit(mut self) -> io::Result<()> {
        fs::rename(&self.writing, &self.place)?;
        self.moved = true;
        Ok(())
    }
}

impl Drop for Prepared {
    fn drop(&mut self) {
        if !self.moved {
            // INTENTIONAL: best effort; one left is removed at the next start.
            let _ = fs::remove_file(&self.writing);
        }
    }
}

/// Deletes what removals cut short left in a session's directory.
fn finish_removals(session_dir: &Path) {
    let Ok(entries) = fs::read_dir(session_dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with(REMOVING)
            && let Err(error) = fs::remove_dir_all(entry.path())
        {
            warn!(
                "{} is left of a removed board, and could not be deleted: {error}",
                entry.path().display()
            );
        }
    }
}

/// The first file beside the revisions in `board_dir` ([`SIDE_FILES`]) of a format newer than this build reads, with
/// that format, read loosely: one that does not read at all is no newer, and its own load sets it aside.
fn side_newer(board_dir: &Path) -> Option<(String, u32)> {
    SIDE_FILES.iter().find_map(|name| {
        let format = format::of(&fs::read(board_dir.join(name)).ok()?)?;
        (format > FORMAT).then(|| ((*name).to_owned(), format))
    })
}

/// The directories in `dir` whose names are ids, with their paths. Anything else there is not the canvas's, and
/// is left alone.
fn ids_in(dir: &Path) -> io::Result<Vec<(Id, PathBuf)>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        if let Ok(id) = Id::new(entry.file_name().to_string_lossy().into_owned()) {
            found.push((id, entry.path()));
        }
    }
    Ok(found)
}

/// The number the next note takes after a file of notes that does not read, read loosely as any JSON: one past the
/// highest number it still shows, its `next` less one or a note's `note`, each counted only as a whole number from
/// 1 to [`LAST_NOTE`]; 1 when it shows none, as when it is no JSON at all. So a file that a later build wrote, with
/// fields this one does not know, still keeps the numbers it gave out from being given again.
fn numbered_past(bytes: &[u8]) -> u64 {
    let Ok(file) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return 1;
    };
    numbered_past_in(&file, "notes", "note")
}

/// The feeds after a file of feeds that does not read, read loosely as any JSON, each with no entries and the number
/// its next entry takes: one past the highest number the file still shows for it, its `next` less one or an entry's
/// `entry`, each counted only as a whole number from 1 to [`LAST_NOTE`], under a key that is an id. A feed that shows
/// none is left out, as one that starts from 1.
fn feeds_numbered_past(bytes: &[u8]) -> Feeds {
    let Ok(file) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return Feeds::new();
    };
    let Some(feeds) = file.get("feeds").and_then(serde_json::Value::as_object) else {
        return Feeds::new();
    };
    feeds
        .iter()
        .filter_map(|(id, feed)| {
            let id = Id::new(id.clone()).ok()?;
            let next = numbered_past_in(feed, "entries", "entry");
            (next > 1).then(|| (id, Feed::of(next, Vec::new())))
        })
        .collect()
}

/// One past the highest number `file` shows: its `next` less one, or a number `number` of one of its `list`, each
/// counted only as a whole number from 1 to [`LAST_NOTE`]; 1 when it shows none.
fn numbered_past_in(file: &serde_json::Value, list: &str, number: &str) -> u64 {
    let next = file
        .get("next")
        .and_then(serde_json::Value::as_u64)
        .filter(|next| (1..=LAST_NOTE + 1).contains(next))
        .unwrap_or(1);
    let past = file
        .get(list)
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|held| held.get(number).and_then(serde_json::Value::as_u64))
        .filter(|number| (1..=LAST_NOTE).contains(number))
        .max()
        .map_or(1, |number| number + 1);
    next.max(past)
}

/// Writes `bytes` to a new file at `path`, private to its owner.
fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?
        .write_all(bytes)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::control::tests::TestDir;
    use symbios_canvas_protocol::HeldContent;

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    fn saved(session: &str, board: &str, made: u64, revision: u64) -> Saved {
        Saved {
            format: FORMAT,
            transient: false,
            keys: Default::default(),
            when: Vec::new(),
            session: id(session),
            board: id(board),
            made,
            title: format!("{board}, revision {revision}"),
            revision,
            layout: None,
            items: vec![HeldItem {
                links: Default::default(),
                mark: false,
                marks: Vec::new(),
                actions: Vec::new(),
                live: Default::default(),
                id: id("note"),
                title: None,
                caption: None,
                content: HeldContent::Text {
                    hash: "0123456789abcdef0123456789abcdef".into(),
                    size: 8,
                },
            }],
            state: State::new(),
            clocks: Default::default(),
            tracks: Vec::new(),
            transitions: Vec::new(),
        }
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn a_boards_values_are_one_file_beside_its_revisions_which_no_load_takes_for_one() {
        use symbios_canvas_protocol::StateValue;

        let dir = TestDir::new("persist-values");
        let boards = dir.join("boards");
        let declared = State::from([
            (id("bpm"), StateValue::Number(90.0)),
            (id("key"), StateValue::Text("Am".into())),
        ]);
        let values = State::from([
            (id("bpm"), StateValue::Number(120.0)),
            (id("key"), StateValue::Text("C".into())),
        ]);
        {
            let disk = Disk::open(&boards, Duration::ZERO).unwrap();
            assert_eq!(disk.load_values(&id("s1"), &id("plan")).unwrap(), None);
            disk.save(&Saved {
                state: declared.clone(),
                ..saved("s1", "plan", 1, 1)
            })
            .unwrap();
            disk.save_values(&id("s1"), &id("plan"), &State::new())
                .unwrap();
            disk.save_values(&id("s1"), &id("plan"), &values).unwrap();
        }

        let disk = Disk::open(&boards, Duration::ZERO).unwrap();
        let loaded = disk.load().unwrap().boards;

        assert_eq!(loaded.len(), 1, "state.json is no revision");
        assert_eq!(loaded[0].revision, 1);
        assert_eq!(
            loaded[0].state, declared,
            "a revision keeps the starting values"
        );
        assert_eq!(
            disk.load_values(&id("s1"), &id("plan")).unwrap(),
            Some(values),
            "the values written last"
        );
        let plan = boards.join("s1").join("plan");
        assert_eq!(mode(&plan.join(VALUES)), 0o600);
        let names: BTreeSet<String> = fs::read_dir(&plan)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            BTreeSet::from(["1.json".to_owned(), VALUES.to_owned()]),
            "nothing is left beside them"
        );
        // A board whose document declares no state writes none into its revisions.
        let plain = serde_json::to_value(saved("s1", "plan", 1, 1)).unwrap();
        assert_eq!(plain.get("state"), None);
    }

    #[test]
    fn values_written_beside_their_place_replace_those_there_only_when_committed() {
        use symbios_canvas_protocol::StateValue;

        let dir = TestDir::new("persist-values-prepared");
        let boards = dir.join("boards");
        let disk = Disk::open(&boards, Duration::ZERO).unwrap();
        let (s1, plan) = (id("s1"), id("plan"));
        let values = |bpm: f64| State::from([(id("bpm"), StateValue::Number(bpm))]);
        disk.save_values(&s1, &plan, &values(90.0)).unwrap();
        let board_dir = boards.join("s1").join("plan");
        let names = || -> BTreeSet<String> {
            fs::read_dir(&board_dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        };

        let dropped = disk.prepare_values(&s1, &plan, &values(120.0)).unwrap();
        let beside = names().len();
        drop(dropped);
        let after_drop = disk.load_values(&s1, &plan).unwrap();
        disk.prepare_values(&s1, &plan, &values(140.0))
            .unwrap()
            .commit()
            .unwrap();

        assert_eq!(beside, 2, "written beside the values in place");
        assert_eq!(
            after_drop,
            Some(values(90.0)),
            "dropped, the values in place stay"
        );
        assert_eq!(disk.load_values(&s1, &plan).unwrap(), Some(values(140.0)));
        assert_eq!(
            names(),
            BTreeSet::from([VALUES.to_owned()]),
            "nothing is left beside them"
        );
    }

    #[test]
    fn values_that_do_not_read_are_set_aside_in_the_boards_directory_and_never_written_over() {
        let dir = TestDir::new("persist-values-broken");
        let boards = dir.join("boards");
        let disk = Disk::open(&boards, Duration::ZERO).unwrap();
        disk.save(&saved("s1", "plan", 1, 1)).unwrap();
        disk.save(&saved("s1", "song", 2, 1)).unwrap();
        let plan = boards.join("s1").join("plan");
        let song = boards.join("s1").join("song");
        fs::write(plan.join(VALUES), b"{\"cut sh").unwrap();
        // Values of another board, as a file moved by hand would hold them.
        disk.save_values(&id("s1"), &id("plan"), &State::new())
            .unwrap();
        fs::copy(plan.join(VALUES), song.join(VALUES)).unwrap();
        fs::write(plan.join(VALUES), b"{\"cut sh").unwrap();

        let plan_read = disk.load_values(&id("s1"), &id("plan")).unwrap();
        let song_read = disk.load_values(&id("s1"), &id("song")).unwrap();

        assert_eq!((plan_read, song_read), (None, None));
        for (board, kept) in [(&plan, &b"{\"cut sh"[..]), (&song, &b""[..])] {
            assert!(!board.join(VALUES).exists());
            let aside: Vec<PathBuf> = fs::read_dir(board)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| {
                    path.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with(&format!("{SET_ASIDE}state-"))
                })
                .collect();
            assert_eq!(aside.len(), 1, "{}", board.display());
            if !kept.is_empty() {
                assert_eq!(fs::read(&aside[0]).unwrap(), kept, "as it was");
            }
        }
        // The board loads as it did, at its revision, and values written from now on are a file of their own.
        assert_eq!(disk.load().unwrap().boards.len(), 2);
        disk.save_values(&id("s1"), &id("plan"), &State::new())
            .unwrap();
        assert_eq!(
            disk.load_values(&id("s1"), &id("plan")).unwrap(),
            Some(State::new())
        );
    }

    fn note(number: u64, by: crate::boards::Source, text: &str) -> Note {
        Note {
            note: number,
            by,
            time: 1_765_400_000.125,
            item: Some(id("photo")),
            point: Some([240, 160]),
            at: None,
            node: None,
            to: None,
            text: text.into(),
            event: None,
        }
    }

    #[test]
    fn a_boards_notes_are_one_file_beside_its_revisions_written_whole_with_the_next_number() {
        use crate::boards::Source;

        let dir = TestDir::new("persist-notes");
        let boards = dir.join("boards");
        let (s1, plan) = (id("s1"), id("plan"));
        let notes = Notes {
            list: vec![
                note(1, Source::Person, "Less shine here."),
                note(3, Source::Agent, "Done."),
            ],
            next: 5,
        };
        {
            let disk = Disk::open(&boards, Duration::ZERO).unwrap();
            assert_eq!(disk.load_notes(&s1, &plan).unwrap(), None, "none yet");
            disk.save(&saved("s1", "plan", 1, 1)).unwrap();
            disk.save_notes(&s1, &plan, &Notes::default()).unwrap();
            disk.save_notes(&s1, &plan, &notes).unwrap();
        }

        let disk = Disk::open(&boards, Duration::ZERO).unwrap();

        assert_eq!(
            disk.load().unwrap().boards.len(),
            1,
            "notes.json is no revision"
        );
        assert_eq!(disk.load_notes(&s1, &plan).unwrap(), Some(notes.clone()));
        let board_dir = boards.join("s1").join("plan");
        assert_eq!(mode(&board_dir.join(NOTES)), 0o600);
        let names: BTreeSet<String> = fs::read_dir(&board_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            BTreeSet::from(["1.json".to_owned(), NOTES.to_owned()]),
            "nothing is left beside them"
        );
        // A file whose next number is behind its notes, as one put together by hand: the next is past them all.
        let behind = Notes {
            next: 2,
            ..notes.clone()
        };
        disk.save_notes(&s1, &plan, &behind).unwrap();
        assert_eq!(disk.load_notes(&s1, &plan).unwrap().unwrap().next, 4);
        // Removing the board removes its notes.
        disk.remove(&s1, &plan).unwrap();
        assert_eq!(disk.load_notes(&s1, &plan).unwrap(), None);
    }

    #[test]
    fn notes_that_do_not_read_are_set_aside_and_the_board_starts_with_none_numbering_past_them() {
        let dir = TestDir::new("persist-notes-broken");
        let boards = dir.join("boards");
        let disk = Disk::open(&boards, Duration::ZERO).unwrap();
        disk.save(&saved("s1", "plan", 1, 1)).unwrap();
        let plan = boards.join("s1").join("plan");
        // A field a later build may write, on a file whose notes 1 to 6 were given and 3 to 6 removed.
        fs::write(
            plan.join(NOTES),
            br#"{"session":"s1","board":"plan","next":7,"notes":[{"note":2,"pinned":true}],"pinned":[]}"#,
        )
        .unwrap();

        let read = disk.load_notes(&id("s1"), &id("plan")).unwrap();

        assert_eq!(
            read,
            Some(Notes {
                list: Vec::new(),
                next: 7
            }),
            "no number it gave is given again"
        );
        assert!(!plan.join(NOTES).exists());
        let aside: Vec<PathBuf> = fs::read_dir(&plan)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(&format!("{SET_ASIDE}notes-"))
            })
            .collect();
        assert_eq!(aside.len(), 1);
        assert!(
            fs::read_to_string(&aside[0]).unwrap().contains("pinned"),
            "kept as it was"
        );
        assert_eq!(
            disk.load().unwrap().boards.len(),
            1,
            "the board loads as it did"
        );
    }

    #[test]
    fn notes_numbered_past_the_last_number_are_set_aside_and_numbering_goes_on_past_what_still_holds()
     {
        let dir = TestDir::new("persist-notes-past");
        let boards = dir.join("boards");
        let disk = Disk::open(&boards, Duration::ZERO).unwrap();
        disk.save(&saved("s1", "plan", 1, 1)).unwrap();
        let (s1, plan) = (id("s1"), id("plan"));
        let none_past = |next| {
            Some(Notes {
                list: Vec::new(),
                next,
            })
        };
        // A next past the last number, as a file edited by hand may give: it counts for nothing.
        let mut notes = Notes {
            list: vec![note(4, crate::boards::Source::Person, "Here.")],
            next: u64::MAX,
        };
        disk.save_notes(&s1, &plan, &notes).unwrap();
        assert_eq!(disk.load_notes(&s1, &plan).unwrap(), none_past(5));
        // A note numbered past it: the next number still holds.
        notes.next = 9;
        notes.list[0].note = LAST_NOTE + 1;
        disk.save_notes(&s1, &plan, &notes).unwrap();
        assert_eq!(disk.load_notes(&s1, &plan).unwrap(), none_past(9));
        // The last number itself reads, and the next note would take one past it.
        notes.list[0].note = LAST_NOTE;
        disk.save_notes(&s1, &plan, &notes).unwrap();
        assert_eq!(
            disk.load_notes(&s1, &plan).unwrap().unwrap().next,
            LAST_NOTE + 1
        );
        // No JSON at all shows no number to go past.
        fs::write(boards.join("s1").join("plan").join(NOTES), b"not json").unwrap();
        assert_eq!(disk.load_notes(&s1, &plan).unwrap(), None);
    }

    #[test]
    fn boards_load_at_their_latest_revision_in_the_order_they_were_made_and_older_ones_read_back() {
        let dir = TestDir::new("persist-load");
        let boards = dir.join("boards");
        {
            let disk = Disk::open(&boards, Duration::ZERO).unwrap();
            disk.save(&saved("s2", "plan", 2, 1)).unwrap();
            for revision in 1..=3 {
                disk.save(&saved("s1", "plan", 1, revision)).unwrap();
            }
        }

        let disk = Disk::open(&boards, Duration::ZERO).unwrap();
        let loaded = disk.load().unwrap().boards;

        let seen: Vec<(String, u64)> = loaded
            .iter()
            .map(|saved| (format!("{}/{}", saved.session, saved.board), saved.revision))
            .collect();
        assert_eq!(seen, [("s1/plan".to_owned(), 3), ("s2/plan".to_owned(), 1)]);
        assert_eq!(loaded[0], saved("s1", "plan", 1, 3));
        assert_eq!(
            disk.read(&id("s1"), &id("plan"), 2).unwrap(),
            Some(saved("s1", "plan", 1, 2))
        );
        assert_eq!(disk.read(&id("s1"), &id("plan"), 9).unwrap(), None);
        assert_eq!(mode(&boards), 0o700);
        assert_eq!(mode(&boards.join("s1").join("plan")), 0o700);
        assert_eq!(mode(&boards.join("s1").join("plan").join("3.json")), 0o600);
    }

    #[test]
    fn a_revision_that_does_not_read_is_passed_over_and_its_number_never_used_again() {
        let dir = TestDir::new("persist-broken");
        let boards = dir.join("boards");
        let disk = Disk::open(&boards, Duration::ZERO).unwrap();
        disk.save(&saved("s1", "plan", 1, 1)).unwrap();
        disk.save(&saved("s1", "plan", 1, 2)).unwrap();
        let plan = boards.join("s1").join("plan");
        fs::write(plan.join("2.json"), b"{\"cut sh").unwrap();
        fs::write(plan.join(format!("{WRITING}1-3")), b"half").unwrap();
        fs::write(plan.join("notes.txt"), b"the person's").unwrap();
        // Numbers no canvas writes.
        fs::write(plan.join("0.json"), b"{}").unwrap();
        fs::write(plan.join(format!("{}.json", LAST_REVISION + 1)), b"{}").unwrap();
        fs::create_dir_all(boards.join(".hidden").join("plan")).unwrap();
        fs::write(boards.join("README"), b"").unwrap();
        // A revision whose file says it is another.
        disk.save(&saved("s1", "other", 2, 1)).unwrap();
        fs::copy(
            plan.join("1.json"),
            boards.join("s1").join("other").join("1.json"),
        )
        .unwrap();

        let loaded = disk.load().unwrap().boards;
        let again = disk.load().unwrap().boards;

        let goes_on = Saved {
            revision: 3,
            ..saved("s1", "plan", 1, 1)
        };
        assert_eq!(
            loaded,
            std::slice::from_ref(&goes_on),
            "revision 1 goes on as 3, after the cut revision 2, and the mislabelled board is left out"
        );
        let aside: Vec<Vec<u8>> = fs::read_dir(&plan)
            .unwrap()
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(&format!("{SET_ASIDE}revision-2-"))
            })
            .map(|entry| fs::read(entry.path()).unwrap())
            .collect();
        assert_eq!(
            (plan.join("2.json").exists(), aside),
            (false, vec![b"{\"cut sh".to_vec()]),
            "the cut revision is set aside as it is"
        );
        assert_eq!(
            disk.read(&id("s1"), &id("plan"), 3).unwrap(),
            Some(goes_on.clone())
        );
        assert_eq!(again, [goes_on], "loaded again, nothing more is written");
        assert!(!plan.join(format!("{WRITING}1-3")).exists());
        assert!(plan.join("notes.txt").exists() && plan.join("0.json").exists());
    }

    /// The names of the files in `dir`, with their bytes.
    fn files_in(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        fs::read_dir(dir)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    fs::read(entry.path()).unwrap(),
                )
            })
            .collect()
    }

    /// `saved` as JSON, its `format` set to `format`, or left out for `None`, as a build before the number wrote it.
    fn of_format(saved: &Saved, format: Option<u32>) -> Vec<u8> {
        let mut json = serde_json::to_value(saved).unwrap();
        match format {
            Some(format) => json["format"] = format.into(),
            None => {
                json.as_object_mut().unwrap().remove("format");
            }
        }
        serde_json::to_vec(&json).unwrap()
    }

    #[test]
    fn a_board_a_file_of_which_is_of_a_newer_format_is_held_back_and_left_as_it_is() {
        let dir = TestDir::new("persist-newer");
        let boards = dir.join("boards");
        let newer = FORMAT + 1;
        let disk = Disk::open(&boards, Duration::ZERO).unwrap();
        // `plan`: its latest revision a newer build's, with a field this build does not know, after one cut short.
        disk.save(&saved("s1", "plan", 1, 1)).unwrap();
        disk.save(&saved("s1", "plan", 1, 2)).unwrap();
        let plan = boards.join("s1").join("plan");
        let mut later = serde_json::from_slice::<serde_json::Value>(&of_format(
            &saved("s1", "plan", 1, 3),
            Some(newer),
        ))
        .unwrap();
        later["moved"] = true.into();
        fs::write(plan.join("3.json"), serde_json::to_vec(&later).unwrap()).unwrap();
        fs::write(plan.join("4.json"), b"{\"cut sh").unwrap();
        fs::write(plan.join(format!("{WRITING}1-5")), b"{").unwrap();
        // `chart`: its revisions this build's, its values a newer build's.
        disk.save(&saved("s1", "chart", 2, 1)).unwrap();
        let chart = boards.join("s1").join("chart");
        fs::write(
            chart.join(VALUES),
            format!(r#"{{"format": {newer}, "session": "s1", "board": "chart", "values": {{}}}}"#),
        )
        .unwrap();
        // `old`: a revision and values as a build before the number wrote them, which read as format 1.
        let old = saved("s1", "old", 3, 1);
        fs::create_dir_all(boards.join("s1").join("old")).unwrap();
        fs::write(
            boards.join("s1").join("old").join("1.json"),
            of_format(&old, None),
        )
        .unwrap();
        fs::write(
            boards.join("s1").join("old").join(VALUES),
            br#"{"session": "s1", "board": "old", "values": {}}"#,
        )
        .unwrap();
        let plan_before = files_in(&plan);
        let chart_before = files_in(&chart);

        let loaded = disk.load().unwrap();

        assert_eq!(loaded.boards, [old], "today's files load unchanged");
        assert_eq!(
            loaded.held_back,
            [
                HeldBack {
                    session: id("s1"),
                    board: id("chart"),
                    file: VALUES.to_owned(),
                    format: newer,
                },
                HeldBack {
                    session: id("s1"),
                    board: id("plan"),
                    file: "3.json".to_owned(),
                    format: newer,
                },
            ],
            "by session and board"
        );
        assert_eq!(
            files_in(&plan),
            plan_before,
            "nothing is written, moved or deleted"
        );
        assert_eq!(files_in(&chart), chart_before);
        let unread = disk
            .read(&id("s1"), &id("plan"), 3)
            .unwrap_err()
            .to_string();
        assert!(unread.contains(&format!("format {newer}")), "{unread}");
        assert_eq!(
            disk.load_values(&id("s1"), &id("old")).unwrap(),
            Some(State::new())
        );
    }

    #[test]
    fn a_revision_dropped_is_gone_and_one_already_gone_is_no_failure() {
        let dir = TestDir::new("persist-drop");
        let disk = Disk::open(&dir.join("boards"), Duration::ZERO).unwrap();
        let transient = Saved {
            transient: true,
            ..saved("s1", "plan", 1, 2)
        };
        disk.save(&saved("s1", "plan", 1, 1)).unwrap();
        disk.save(&transient).unwrap();
        assert_eq!(
            disk.read(&id("s1"), &id("plan"), 2).unwrap(),
            Some(transient),
            "a refresh says so on disk"
        );

        disk.drop_revision(&id("s1"), &id("plan"), 2);
        disk.drop_revision(&id("s1"), &id("plan"), 2);

        assert_eq!(disk.read(&id("s1"), &id("plan"), 2).unwrap(), None);
        assert!(disk.read(&id("s1"), &id("plan"), 1).unwrap().is_some());
    }

    #[test]
    fn a_removal_cut_short_is_finished_as_the_boards_load_and_a_board_set_aside_is_kept() {
        let dir = TestDir::new("persist-aside");
        let boards = dir.join("boards");
        let disk = Disk::open(&boards, Duration::ZERO).unwrap();
        disk.save(&saved("s1", "plan", 1, 1)).unwrap();
        disk.save(&saved("s1", "notes", 2, 1)).unwrap();
        let cut_short = boards.join("s1").join(format!("{REMOVING}old-1-0"));
        fs::create_dir_all(&cut_short).unwrap();
        fs::write(cut_short.join("1.json"), b"{}").unwrap();

        let aside = disk.set_aside(&id("s1"), &id("notes")).unwrap().unwrap();
        let nothing = disk.set_aside(&id("s1"), &id("missing")).unwrap();
        let loaded = disk.load().unwrap().boards;

        assert_eq!(
            loaded,
            [saved("s1", "plan", 1, 1)],
            "a board set aside is no board"
        );
        assert!(
            aside.join("1.json").exists(),
            "what was set aside is kept whole"
        );
        assert!(
            aside
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(SET_ASIDE)
        );
        assert_eq!(nothing, None);
        assert!(!cut_short.exists(), "the removal cut short is finished");
    }

    #[test]
    fn a_second_canvas_on_the_same_boards_is_refused_with_the_holders_pid() {
        let dir = TestDir::new("persist-lock");
        let boards = dir.join("boards");
        let first = Disk::open(&boards, Duration::ZERO).unwrap();

        let refused = Disk::open(&boards, Duration::from_millis(120)).unwrap_err();
        drop(first);
        let after = Disk::open(&boards, Duration::ZERO);

        assert!(
            refused.contains(&format!("(pid {})", process::id()))
                && refused.contains("XDG_DATA_HOME")
                && refused.contains("XDG_STATE_HOME"),
            "{refused}"
        );
        assert!(after.is_ok());
    }

    #[test]
    fn a_removed_board_goes_with_every_revision() {
        let dir = TestDir::new("persist-remove");
        let boards = dir.join("boards");
        let disk = Disk::open(&boards, Duration::ZERO).unwrap();
        disk.save(&saved("s1", "plan", 1, 1)).unwrap();
        disk.save(&saved("s1", "plan", 1, 2)).unwrap();

        disk.remove(&id("s1"), &id("plan")).unwrap();
        disk.remove(&id("s1"), &id("plan")).unwrap();

        assert_eq!(disk.load().unwrap().boards, []);
        assert!(!boards.join("s1").exists());
    }

    #[test]
    fn feeds_that_do_not_read_are_set_aside_and_each_feed_numbers_on_past_what_still_holds() {
        let dir = TestDir::new("persist-feeds-broken");
        let boards = dir.join("boards");
        let disk = Disk::open(&boards, Duration::ZERO).unwrap();
        disk.save(&saved("s1", "talk", 1, 1)).unwrap();
        let (s1, talk) = (id("s1"), id("talk"));
        let talk_dir = boards.join("s1").join("talk");
        assert_eq!(disk.load_feeds(&s1, &talk).unwrap(), None, "none yet");
        let mut feeds = Feeds::new();
        feeds.insert(
            id("chat"),
            Feed::of(
                3,
                vec![crate::feeds::Entry {
                    entry: 2,
                    by: crate::boards::Source::Person,
                    time: 1.5,
                    spans: vec![symbios_canvas_protocol::Span::plain("Yes.")],
                    event: Some(7),
                }],
            ),
        );
        disk.save_feeds(&s1, &talk, &feeds).unwrap();
        assert_eq!(disk.load_feeds(&s1, &talk).unwrap(), Some(feeds.clone()));
        assert_eq!(mode(&talk_dir.join(FEEDS)), 0o600);
        assert_eq!(
            disk.load().unwrap().boards.len(),
            1,
            "feeds.json is no revision"
        );
        // A field a later build may write: feed `chat` gave 1 to 8, feed `side` 1 to 4, and the key `x y` is no id.
        fs::write(
            talk_dir.join(FEEDS),
            br#"{"session":"s1","board":"talk","feeds":{"chat":{"next":9,"entries":[],"pinned":1},
                "side":{"next":2,"entries":[{"entry":4}]},"x y":{"next":50},"empty":{"next":1}}}"#,
        )
        .unwrap();

        let read = disk.load_feeds(&s1, &talk).unwrap().unwrap();

        let numbered: Vec<(String, u64, usize)> = read
            .iter()
            .map(|(id, feed)| (id.to_string(), feed.next, feed.entries.len()))
            .collect();
        assert_eq!(
            numbered,
            [("chat".to_owned(), 9, 0), ("side".to_owned(), 5, 0)],
            "no number a feed gave is given again"
        );
        assert!(!talk_dir.join(FEEDS).exists());
        let aside = fs::read_dir(&talk_dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(&format!("{SET_ASIDE}feeds-"))
            })
            .count();
        assert_eq!(aside, 1, "kept as it was");
        fs::write(talk_dir.join(FEEDS), b"not json").unwrap();
        assert_eq!(
            disk.load_feeds(&s1, &talk).unwrap(),
            None,
            "nothing to number past"
        );
    }

    #[test]
    fn feeds_that_hold_what_the_canvas_does_not_keep_are_set_aside_as_files_that_do_not_read_are() {
        use serde_json::{Value, json};
        use symbios_canvas_protocol::{MAX_CHAT_LINE_BYTES, MAX_FEED_ENTRIES};
        let dir = TestDir::new("persist-feeds-unkept");
        let boards = dir.join("boards");
        let disk = Disk::open(&boards, Duration::ZERO).unwrap();
        disk.save(&saved("s1", "talk", 1, 1)).unwrap();
        let (s1, talk) = (id("s1"), id("talk"));
        let talk_dir = boards.join("s1").join("talk");
        let entry = |number: usize, by: &str, time: Value, spans: Value| json!({"entry": number, "by": by, "time": time, "spans": spans});
        let plain = |text: &str| json!([{ "text": text }]);
        let at = json!(1_765_400_000.5);
        let file = |feeds: Vec<(&str, Vec<Value>)>| {
            let feeds: serde_json::Map<String, Value> = feeds
                .into_iter()
                .map(|(feed, entries)| {
                    (
                        feed.to_owned(),
                        json!({"next": entries.len() + 1, "entries": entries}),
                    )
                })
                .collect();
            json!({"session": "s1", "board": "talk", "feeds": feeds}).to_string()
        };
        let one = |entry: Value| file(vec![("chat", vec![entry])]);
        let asides = || {
            fs::read_dir(&talk_dir)
                .unwrap()
                .filter(|entry| {
                    entry
                        .as_ref()
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .starts_with(&format!("{SET_ASIDE}feeds-"))
                })
                .count()
        };
        // What the canvas keeps reads, at the edges of each check.
        let most_line = "é".repeat(MAX_CHAT_LINE_BYTES / 2);
        let kept = file(vec![(
            "chat",
            vec![
                entry(
                    1,
                    "agent",
                    json!(-62_167_219_200.0),
                    json!([{"text": "Ship", "strong": true}]),
                ),
                entry(2, "person", json!(253_402_300_799.9), plain(&most_line)),
                entry(3, "stand_in", at.clone(), plain("Yes.")),
            ],
        )]);
        fs::write(talk_dir.join(FEEDS), &kept).unwrap();
        let read = disk.load_feeds(&s1, &talk).unwrap().unwrap();
        assert_eq!(read[&id("chat")].entries.len(), 3, "kept as it was");
        assert_eq!(asides(), 0);

        let many: Vec<Value> = (1..=MAX_FEED_ENTRIES + 1)
            .map(|number| entry(number, "agent", at.clone(), plain("a")))
            .collect();
        let long = |feed: usize| -> Vec<Value> {
            (1..=70)
                .map(|number| {
                    entry(
                        number,
                        "agent",
                        at.clone(),
                        plain(&format!("{feed}{}", "w".repeat(16_000))),
                    )
                })
                .collect()
        };
        let cases = [
            (
                "a time past the year 9999",
                one(entry(1, "agent", json!(1e300), plain("a"))),
            ),
            (
                "a time past what 64 bits of seconds hold",
                one(entry(1, "agent", json!(9.3e18), plain("a"))),
            ),
            (
                "a time before the year 0",
                one(entry(1, "agent", json!(-1e12), plain("a"))),
            ),
            (
                "an agent's link",
                one(entry(
                    1,
                    "agent",
                    at.clone(),
                    json!([{"text": "a", "link": "go"}]),
                )),
            ),
            (
                "an agent's colour that is none",
                one(entry(
                    1,
                    "agent",
                    at.clone(),
                    json!([{"text": "a", "color": "mauve"}]),
                )),
            ),
            (
                "an agent's blank line",
                one(entry(1, "agent", at.clone(), plain(" "))),
            ),
            (
                "an agent's line of no spans",
                one(entry(1, "agent", at.clone(), json!([]))),
            ),
            (
                "a person's line of two spans",
                one(entry(
                    1,
                    "person",
                    at.clone(),
                    json!([{"text": "a"}, {"text": "b"}]),
                )),
            ),
            (
                "a person's styled line",
                one(entry(
                    1,
                    "person",
                    at.clone(),
                    json!([{"text": "You, 05:34", "strong": true}]),
                )),
            ),
            (
                "a stand-in's line past its bytes",
                one(entry(
                    1,
                    "stand_in",
                    at.clone(),
                    plain(&"a".repeat(MAX_CHAT_LINE_BYTES + 1)),
                )),
            ),
            ("a feed past its entries", file(vec![("chat", many)])),
            (
                "a board past its bytes",
                file(vec![("chat", long(1)), ("side", long(2))]),
            ),
        ];
        for (number, (what, written)) in cases.iter().enumerate() {
            fs::write(talk_dir.join(FEEDS), written).unwrap();
            let read = disk.load_feeds(&s1, &talk).unwrap().unwrap();
            assert!(!talk_dir.join(FEEDS).exists(), "{what}: set aside");
            assert_eq!(asides(), number + 1, "{what}: kept as it was, aside");
            assert!(
                read.values()
                    .all(|feed| feed.entries.is_empty() && feed.next > 1),
                "{what}: no entries, numbering on past them: {read:?}"
            );
        }
    }
}
