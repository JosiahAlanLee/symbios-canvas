//! The collector (canvas #33): what keeps the boards' directory and the content store bounded. A thread of its own
//! runs a pass a while after the canvas starts and then every hour ([`start`]), off every frame, and each pass does
//! three things in this order:
//!
//! 1. **Revisions.** Each board keeps its first revision, its latest, and the newest [`KEEP_AUTHORED`] revisions its
//!    agent authored; the rest are deleted: refreshes a later revision took the place of that a crash or a failed
//!    delete left (canvas #73), and authored revisions past the newest. The first is kept as what the board goes on
//!    from after a power cut, as revisions are not synced on their own, and the latest is synced to the disk before
//!    anything older is deleted, so that a power cut never leaves less than it. A board whose directory holds a file
//!    the collector cannot read, a revision that does not read or a file of a newer format, is left as it is.
//! 2. **Names.** Every file under the boards' directory is read as bytes, and each content's name in it is noted
//!    ([`names_in`]): revisions, the files beside them, and what was set aside for the person to look into; a file
//!    longer than any the canvas writes is read a piece at a time, for its names alone, and a link is passed over.
//!    So is every file of the events' directory (canvas #81): a content the person handed over is kept as long as a
//!    session's log keeps the event that names it, and a log set aside keeps what it names. Of the contents that only
//!    those files name, and no file of a board, the newest [`KEEP_HANDED_BYTES`] are kept, by when each was last put,
//!    and the older ones are no longer named (canvas #96, [`Store::newest_within`]): a log that gets no further
//!    events would keep what it names for good, and the person's files fill the store. A
//!    file being written is passed over, as what it names was noted as used before it was written
//!    ([`crate::persist::Disk::save`]), and so is a board being removed; a board's directory that moves as the pass
//!    reads, as one set aside or removed does, keeps the pass from deleting any content. A revision of a board that
//!    does not read as JSON, any file of a format newer than this build reads, and any file that cannot be read hold
//!    the collecting of contents up: the pass deletes no content, and says which files and why, in the log and in
//!    `status`. Then each content a board's file names that can name others in its turn, a model, is read for
//!    them, and so on: the buffers and images a glTF or a GLB names beside it ([`Store::names_within`]). A content
//!    that only an event names keeps no other: the person's file is kept as it came, and never read.
//! 3. **Contents.** Each content of the store that no file names, and that nobody put, asked about or used within
//!    [`GRACE`], is deleted ([`Store::collect`]).
//!
//! Nothing here is the person's or an agent's to set; `CANVAS_COLLECT_SECS`, for tests, runs a pass that many seconds
//! after the start and every that many seconds, with that many seconds of grace.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use bevy::log::{info, warn};
use bevy::prelude::Resource;
use symbios_canvas_protocol::{CollectorPass, Id};

use crate::format::{self, FORMAT};
use crate::persist::{Header, REMOVING, SIDE_FILES, WRITING, revision_number};
use crate::store::{Store, names_in, names_in_reader};

/// How many revisions its agent authored a board keeps, the newest, beside its first and its latest.
pub const KEEP_AUTHORED: usize = 100;

/// How long a content that was put, asked about or used is kept, named by no file or not, and a revision written
/// by the system's clock.
pub const GRACE: Duration = Duration::from_secs(60 * 60);

/// The most bytes of contents that only a session's log names, and no file of a board, that the store keeps (canvas
/// #96): what the person handed over and no board shows. Past them the oldest go first.
pub const KEEP_HANDED_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// How long after the canvas starts the first pass runs: once the boards loaded and the agents that were waiting for
/// the canvas have put what they show.
pub const FIRST_AFTER: Duration = Duration::from_secs(10 * 60);

/// How long one pass waits for the next.
pub const EVERY: Duration = Duration::from_secs(60 * 60);

/// The most bytes of a file under the boards' directory that a pass reads at once, more than any file the canvas
/// writes there holds: a longer one, which the person put there, is read a piece at a time for the names it shows
/// alone ([`names_in_reader`]).
const READ_WHOLE: u64 = 64 * 1024 * 1024;

/// The shortest time `CANVAS_COLLECT_SECS` sets, so that a test's collector never spins.
const SHORTEST: Duration = Duration::from_millis(100);

/// What the collector's last pass did, which `status` says: shared with its thread.
#[derive(Resource, Clone, Debug, Default)]
pub struct Collecting(Arc<Mutex<Option<CollectorPass>>>);

impl Collecting {
    /// What the last pass did; none before the first.
    pub fn last(&self) -> Option<CollectorPass> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The times a collector keeps: when its first pass runs after the start, how long passes wait for each other, and
/// the grace of a content and of a revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Times {
    /// When the first pass runs after the start.
    pub first: Duration,
    /// How long a pass waits for the next.
    pub every: Duration,
    /// How long a content that was used or written is kept whatever names it ([`GRACE`]).
    pub grace: Duration,
}

impl Times {
    /// The collector's times: [`FIRST_AFTER`], [`EVERY`] and [`GRACE`], or each the number of seconds
    /// `CANVAS_COLLECT_SECS` gives, for tests, at least a tenth of a second.
    pub fn from_env() -> Self {
        match std::env::var("CANVAS_COLLECT_SECS")
            .ok()
            .and_then(|secs| secs.trim().parse::<f64>().ok())
            .and_then(|secs| Duration::try_from_secs_f64(secs).ok())
            .filter(|secs| !secs.is_zero())
        {
            Some(secs) => {
                let secs = secs.max(SHORTEST);
                Self {
                    first: secs,
                    every: secs,
                    grace: secs,
                }
            }
            None => Self {
                first: FIRST_AFTER,
                every: EVERY,
                grace: GRACE,
            },
        }
    }
}

/// Starts the collector's thread for the boards in `boards`, the sessions' logs in `events`, when the canvas keeps
/// them on disk, and the contents of `store`, with `times`, writing what each pass did into `collecting`. It runs
/// until the canvas ends.
pub fn start(
    boards: &Path,
    events: Option<PathBuf>,
    store: Store,
    times: Times,
    collecting: Collecting,
) {
    let boards = boards.to_owned();
    let started = thread::Builder::new()
        .name("collector".into())
        .spawn(move || {
            thread::sleep(times.first);
            loop {
                let done = pass(
                    &boards,
                    events.as_deref().map(|dir| (dir, KEEP_HANDED_BYTES)),
                    &store,
                    times.grace,
                    KEEP_AUTHORED,
                );
                if done.held_up.is_empty() {
                    if done.revisions > 0 || done.contents > 0 {
                        info!(
                            "the collector deleted {} revisions and {} contents of {} bytes",
                            done.revisions, done.contents, done.bytes
                        );
                    }
                } else {
                    warn!(
                        "the collector deleted {} revisions and no content, as {} files cannot be read as it reads \
                         them; each stays as it is, and keeps the store from being collected until it is read or \
                         moved away: {}",
                        done.revisions,
                        done.held_up.len(),
                        done.held_up.join("; ")
                    );
                }
                *collecting.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(done);
                thread::sleep(times.every);
            }
        });
    if let Err(error) = started {
        warn!(
            "the collector could not start, and nothing is collected while the canvas runs: {error}"
        );
    }
}

/// One pass over the boards in `boards`, the sessions' logs in the directory `events` names, with the most bytes
/// kept of the contents that only they name, and the contents of `store`, keeping `keep` authored revisions a board
/// and contents used within `grace` (see the module's documentation). What it did.
pub fn pass(
    boards: &Path,
    events: Option<(&Path, u64)>,
    store: &Store,
    grace: Duration,
    keep: usize,
) -> CollectorPass {
    let mut revisions = 0;
    for session_dir in ids_in(boards) {
        for board_dir in ids_in(&session_dir) {
            match trim(&board_dir, keep) {
                Ok(deleted) => revisions += deleted,
                Err(error) => warn!(
                    "the collector left the revisions of {} as they are: {error}",
                    board_dir.display()
                ),
            }
        }
    }
    let mut named = HashSet::new();
    let mut held_up = Vec::new();
    let mut moved = false;
    read_names(boards, (0, false), &mut named, &mut held_up, &mut moved);
    let mut handed = HashSet::new();
    if let Some((events, _)) = events {
        read_event_names(events, &mut handed, &mut held_up);
    }
    // What a model names beside it, its buffers and images, is kept as long as the model is.
    if held_up.is_empty() {
        held_up.extend(store.names_within(&mut named));
    }
    // Of what only the logs name, the newest are kept, up to so many bytes together (canvas #96); what a board
    // names as well is the board's, and counts for nothing here.
    if let Some((_, most)) = events {
        let only_handed = handed.difference(&named).map(String::as_str);
        let kept = store.newest_within(only_handed, most);
        named.extend(kept);
    }
    // A board's directory that moved as the pass read the boards, as one set aside does, may be where it went
    // unread: the next pass collects.
    if moved && held_up.is_empty() {
        info!(
            "a board's directory moved as the collector read the boards, and no content is deleted until its next pass"
        );
    }
    let collected = if held_up.is_empty() && !moved {
        store.collect(&named, grace, (Instant::now(), SystemTime::now()))
    } else {
        crate::store::Collected::default()
    };
    CollectorPass {
        at: SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64(),
        revisions,
        contents: collected.contents,
        bytes: collected.bytes,
        held_up,
    }
}

/// Deletes the revisions of the board in `board_dir` that it keeps no more: all but its first, its latest and the
/// newest `keep` that are no refresh, once the latest is on the disk. A board a revision of which does not read as one,
/// or a file of which is of a newer format, which holds the board back (canvas #74), is left as it is. How many it
/// deleted.
fn trim(board_dir: &Path, keep: usize) -> io::Result<u64> {
    let mut revisions = Vec::new();
    for entry in fs::read_dir(board_dir)? {
        let name = entry?.file_name();
        let Some(revision) = revision_number(&name.to_string_lossy()) else {
            continue;
        };
        let bytes = match fs::read(board_dir.join(&name)) {
            Ok(bytes) => bytes,
            // Gone since the directory was read: a refresh a later revision took the place of.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let header: Header = serde_json::from_slice(&bytes).map_err(|error| {
            io::Error::other(format!("its revision {revision} does not read: {error}"))
        })?;
        if header.format > FORMAT {
            return Ok(0);
        }
        revisions.push((revision, header.transient));
    }
    // A file beside the revisions of a newer format holds the board back as well.
    if SIDE_FILES.iter().any(|name| {
        fs::read(board_dir.join(name))
            .ok()
            .and_then(|bytes| format::of(&bytes))
            .is_some_and(|format| format > FORMAT)
    }) {
        return Ok(0);
    }
    revisions.sort_unstable();
    let (Some(&(first, _)), Some(&(latest, _))) = (revisions.first(), revisions.last()) else {
        return Ok(0);
    };
    let mut kept: HashSet<u64> = HashSet::from([first, latest]);
    kept.extend(
        revisions
            .iter()
            .rev()
            .filter(|(_, transient)| !transient)
            .take(keep)
            .map(|(revision, _)| *revision),
    );
    let gone: Vec<u64> = revisions
        .iter()
        .map(|(revision, _)| *revision)
        .filter(|revision| !kept.contains(revision))
        .collect();
    if gone.is_empty() {
        return Ok(0);
    }
    // The latest reaches the disk before anything older goes, so that a power cut never leaves the board less. One a
    // later revision took the place of since is left for the next pass.
    match File::open(board_dir.join(format!("{latest}.json"))).and_then(|file| file.sync_all()) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    }
    File::open(board_dir)?.sync_all()?;
    let mut deleted = 0;
    for revision in gone {
        match fs::remove_file(board_dir.join(format!("{revision}.json"))) {
            Ok(()) => deleted += 1,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => warn!(
                "the collector could not delete revision {revision} of {}, which stays: {error}",
                board_dir.display()
            ),
        }
    }
    if deleted > 0 {
        File::open(board_dir)?.sync_all()?;
    }
    Ok(deleted)
}

/// Adds to `named` every content's name the files under `dir` show, `depth` directories below the boards' directory,
/// and to `held_up` each file that holds collecting up, with why. `in_board` says that `dir` is a board's own
/// directory, whose revisions must read as JSON. A link is passed over, as the canvas makes none. `moved` is set when a
/// directory went as it was read.
fn read_names(
    dir: &Path,
    (depth, in_board): (usize, bool),
    named: &mut HashSet<String>,
    held_up: &mut Vec<String>,
    moved: &mut bool,
) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        // A board removed or set aside since its session's directory was read.
        Err(error) if error.kind() == io::ErrorKind::NotFound && depth > 0 => {
            *moved = true;
            return;
        }
        Err(error) => {
            held_up.push(format!("{}: it cannot be read: {error}", dir.display()));
            return;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                held_up.push(format!("{}: it cannot be read: {error}", dir.display()));
                continue;
            }
        };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let path = entry.path();
        // A board being removed names nothing any more, and a file being written was noted as it was.
        if name.starts_with(REMOVING) || name.starts_with(WRITING) {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            held_up.push(format!("{}: it cannot be read", path.display()));
            continue;
        };
        if kind.is_dir() {
            // A board's own directory is one whose name, and whose session's, is an id; one set aside is not.
            let board = depth == 1 && Id::new(name.as_ref()).is_ok() && {
                let session = dir.file_name().map(|session| session.to_string_lossy());
                session.is_some_and(|session| Id::new(session.as_ref()).is_ok())
            };
            read_names(&path, (depth + 1, board), named, held_up, moved);
            continue;
        }
        if !kind.is_file() {
            continue;
        }
        // One longer than any the canvas writes is the person's, read for its names alone, a piece at a time.
        if entry.metadata().is_ok_and(|file| file.len() > READ_WHOLE) {
            match File::open(&path).and_then(|file| names_in_reader(file, named)) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    held_up.push(format!("{}: it cannot be read: {error}", path.display()));
                }
            }
            continue;
        }
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            // Gone since the directory was read: a refresh a later revision took the place of.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                held_up.push(format!("{}: it cannot be read: {error}", path.display()));
                continue;
            }
        };
        if let Some(newer) = format::of(&bytes).filter(|format| *format > FORMAT) {
            held_up.push(format!("{}: {}", path.display(), format::newer(newer)));
            continue;
        }
        if in_board
            && revision_number(&name).is_some()
            && let Err(error) = serde_json::from_slice::<serde::de::IgnoredAny>(&bytes)
        {
            held_up.push(format!(
                "{}: the revision does not read as JSON: {error}",
                path.display()
            ));
        }
        names_in(&bytes, named);
    }
}

/// Adds to `named` every content's name the files of the events' directory `dir` show (canvas #81): each session's
/// log, whose `handed` events name what the person handed over, a log being written anew, and one set aside. Each is
/// read a piece at a time, for its names alone. A file that went as the directory was read is passed over, as a log
/// written anew takes its place under its own name; any other that cannot be read is added to `held_up`, with why,
/// as what it names is not known. A canvas without the directory keeps its events in memory, and what they name
/// only for the store's grace.
fn read_event_names(dir: &Path, named: &mut HashSet<String>, held_up: &mut Vec<String>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
        Err(error) => {
            held_up.push(format!("{}: it cannot be read: {error}", dir.display()));
            return;
        }
    };
    for entry in entries {
        let path = match entry {
            Ok(entry) if entry.file_type().is_ok_and(|kind| kind.is_file()) => entry.path(),
            Ok(_) => continue,
            Err(error) => {
                held_up.push(format!("{}: it cannot be read: {error}", dir.display()));
                continue;
            }
        };
        match File::open(&path).and_then(|file| names_in_reader(file, named)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => held_up.push(format!("{}: it cannot be read: {error}", path.display())),
        }
    }
}

/// The directories in `dir` whose names are ids: a session's in the boards' directory, a board's in a session's.
fn ids_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| Id::new(entry.file_name().to_string_lossy().as_ref()).is_ok())
        .map(|entry| entry.path())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::tests::TestDir;
    use symbios_canvas_protocol::{ContentHash, MAX_STORE_BYTES};

    /// Writes revision `revision` of the board in `board_dir`, a refresh when `transient`, whose items show `names`.
    fn revision(board_dir: &Path, revision: u64, transient: bool, names: &[&ContentHash]) {
        let items: Vec<serde_json::Value> = names
            .iter()
            .map(|name| serde_json::json!({"id": "a", "content": {"hash": name.as_str()}}))
            .collect();
        fs::create_dir_all(board_dir).unwrap();
        let saved = serde_json::json!({
            "format": FORMAT, "revision": revision, "transient": transient, "items": items
        });
        fs::write(
            board_dir.join(format!("{revision}.json")),
            serde_json::to_vec(&saved).unwrap(),
        )
        .unwrap();
    }

    /// The revisions in `board_dir`, oldest first.
    fn revisions_in(board_dir: &Path) -> Vec<u64> {
        let mut found: Vec<u64> = fs::read_dir(board_dir)
            .unwrap()
            .flatten()
            .filter_map(|entry| revision_number(&entry.file_name().to_string_lossy()))
            .collect();
        found.sort_unstable();
        found
    }

    #[test]
    fn a_board_keeps_its_first_its_latest_and_its_newest_authored_revisions_and_loses_the_rest() {
        let dir = TestDir::new("collect-trim");
        let plan = dir.join("s1").join("plan");
        for (number, transient) in [
            (1, false),
            (2, false),
            (3, true),
            (4, false),
            (5, false),
            (6, true),
            (7, false),
        ] {
            revision(&plan, number, transient, &[]);
        }
        fs::write(plan.join("state.json"), br#"{"format": 1}"#).unwrap();
        // A refresh that is the latest is kept, and is none of the authored ones.
        let talk = dir.join("s1").join("talk");
        for (number, transient) in [(1, false), (2, false), (3, false), (4, true)] {
            revision(&talk, number, transient, &[]);
        }

        assert_eq!(trim(&plan, 2).unwrap(), 4);
        assert_eq!(trim(&talk, 1).unwrap(), 1);

        assert_eq!(revisions_in(&plan), [1, 5, 7]);
        assert!(plan.join("state.json").is_file());
        assert_eq!(revisions_in(&talk), [1, 3, 4]);
        assert_eq!(trim(&plan, 2).unwrap(), 0);
    }

    #[test]
    fn a_board_with_a_revision_that_does_not_read_or_a_file_of_a_newer_format_keeps_every_revision()
    {
        let dir = TestDir::new("collect-trim-held");
        let (cut, newer, beside) = (
            dir.join("s1").join("cut"),
            dir.join("s1").join("newer"),
            dir.join("s1").join("beside"),
        );
        for board in [&cut, &newer, &beside] {
            for number in 1..=4 {
                revision(board, number, false, &[]);
            }
        }
        let of_newer = format!(r#"{{"format": {}}}"#, FORMAT + 1);
        fs::write(cut.join("2.json"), b"{\"format\": 1, \"items\": [").unwrap();
        fs::write(newer.join("3.json"), &of_newer).unwrap();
        fs::write(beside.join("shelf.json"), &of_newer).unwrap();

        assert!(trim(&cut, 1).is_err());
        assert_eq!(trim(&newer, 1).unwrap(), 0);
        assert_eq!(trim(&beside, 1).unwrap(), 0);

        for board in [&cut, &newer, &beside] {
            assert_eq!(revisions_in(board), [1, 2, 3, 4], "{}", board.display());
        }
    }

    #[test]
    fn a_content_a_sessions_log_names_is_kept_as_long_as_the_log_names_it() {
        let dir = TestDir::new("collect-events");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let [handed, aside, forgotten] =
            [b"handed over".as_slice(), b"in a log set aside", b"gone"]
                .map(|bytes| store.put(bytes).unwrap());
        let boards = dir.join("boards");
        fs::create_dir_all(&boards).unwrap();
        let events = dir.join("events");
        fs::create_dir_all(&events).unwrap();
        let line = |hash: &ContentHash| {
            format!(
                r#"{{"seq":1,"time":1.0,"board":"plan","by":"person","what":{{"handed":{{"how":"paste","what":"text","size":11,"hash":"{hash}"}}}}}}"#
            )
        };
        fs::write(events.join("s1.jsonl"), line(&handed)).unwrap();
        fs::write(events.join(".unread-s2-1.jsonl"), line(&aside)).unwrap();

        // What a log names is kept, a log set aside too, and what nothing names goes.
        let logs = Some((events.as_path(), KEEP_HANDED_BYTES));
        let done = pass(&boards, logs, &store, Duration::ZERO, 0);
        assert_eq!((done.contents, done.held_up.len()), (1, 0), "{done:?}");
        assert!(store.has(&handed) && store.has(&aside) && !store.has(&forgotten));

        // The log written anew without the event, as its oldest events go, lets the content go.
        fs::write(events.join("s1.jsonl"), b"").unwrap();
        let done = pass(&boards, logs, &store, Duration::ZERO, 0);
        assert_eq!(done.contents, 1, "{done:?}");
        assert!(!store.has(&handed) && store.has(&aside));

        // A directory that is not there holds nothing up: a canvas that keeps its events in memory has none.
        let none = dir.join("none");
        let logs = Some((none.as_path(), KEEP_HANDED_BYTES));
        let done = pass(&boards, logs, &store, Duration::ZERO, 0);
        assert_eq!((done.contents, done.held_up.len()), (1, 0), "{done:?}");
    }

    #[test]
    fn of_the_contents_only_a_log_names_the_newest_are_kept_up_to_a_cap_and_what_a_board_names_stays()
     {
        let dir = TestDir::new("collect-handed-cap");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        // Handed over one after another, an hour apart, the oldest first: ten bytes each but the small one.
        let [shown, small, old, newer, newest] = [
            b"shown, 10b".as_slice(),
            b"s",
            b"old, 10 b.",
            b"newer, 10b",
            b"newest 10b",
        ]
        .map(|bytes| store.put(bytes).unwrap());
        let hour = Duration::from_secs(60 * 60);
        for (age, hash) in [
            (6, &shown),
            (5, &small),
            (4, &old),
            (3, &newer),
            (2, &newest),
        ] {
            File::options()
                .write(true)
                .open(store.dir().join(hash.as_str()))
                .unwrap()
                .set_modified(SystemTime::now() - age * hour)
                .unwrap();
        }
        // Looked for on the disk: asking the store would mark what it finds as put now.
        let kept = |hash: &ContentHash| store.dir().join(hash.as_str()).is_file();
        let boards = dir.join("boards");
        // A board shows the oldest of them.
        revision(&boards.join("s1").join("plan"), 1, false, &[&shown]);
        let events = dir.join("events");
        fs::create_dir_all(&events).unwrap();
        let log: String = [&shown, &small, &old, &newer, &newest]
            .iter()
            .map(|hash| format!("{{\"what\":{{\"handed\":{{\"hash\":\"{hash}\"}}}}}}\n"))
            .collect();
        fs::write(events.join("s1.jsonl"), log).unwrap();

        // Within the cap all stay, to the byte.
        let done = pass(&boards, Some((&events, 31)), &store, Duration::ZERO, 0);
        assert_eq!((done.contents, done.held_up.len()), (0, 0), "{done:?}");

        // Room for the newest two: the third passes the cap and goes, and so does the small one before it, which
        // would fit, as the oldest go first. What the board shows is the board's: it stays, and takes none of the
        // room.
        let done = pass(&boards, Some((&events, 25)), &store, Duration::ZERO, 0);
        assert_eq!((done.contents, done.bytes), (2, 11), "{done:?}");
        assert!(kept(&shown) && kept(&newer) && kept(&newest));
        assert!(!kept(&old) && !kept(&small));

        // An event whose content went holds nothing up, and a content handed over again is the newest again.
        store.put(b"old, 10 b.").unwrap();
        let done = pass(&boards, Some((&events, 25)), &store, Duration::ZERO, 0);
        assert_eq!((done.contents, done.held_up.len()), (1, 0), "{done:?}");
        assert!(kept(&shown) && kept(&old) && kept(&newest) && !kept(&newer));

        // Room for none: only what the board shows is left.
        let done = pass(&boards, Some((&events, 0)), &store, Duration::ZERO, 0);
        assert_eq!(done.contents, 2, "{done:?}");
        assert!(kept(&shown) && !kept(&old) && !kept(&newest));
    }

    #[test]
    fn a_pass_deletes_the_contents_no_file_kept_names_once_the_revisions_past_keeping_are_gone() {
        let dir = TestDir::new("collect-pass");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let [shown, dropped, aside, aside_dir, written, removed, nothing] = [
            b"shown".as_slice(),
            b"dropped",
            b"set aside",
            b"a board set aside",
            b"being written",
            b"being removed",
            b"nothing",
        ]
        .map(|bytes| store.put(bytes).unwrap());
        let boards = dir.join("boards");
        let session = boards.join("s1");
        let plan = session.join("plan");
        revision(&plan, 1, false, &[&shown]);
        revision(&plan, 2, false, &[&dropped]);
        revision(&plan, 3, false, &[&shown]);
        // What was set aside is read as bytes, a revision that does not read included, and holds nothing up.
        fs::write(
            plan.join(".unread-notes-1.json"),
            format!("a note on {aside}, cut"),
        )
        .unwrap();
        fs::create_dir_all(session.join(".unread-old")).unwrap();
        fs::write(
            session.join(".unread-old").join("1.json"),
            format!("{{\"items\": [\"{aside_dir}\""),
        )
        .unwrap();
        // A file being written was noted as it was, and a board being removed names nothing.
        fs::write(plan.join("writing-4.json"), format!("\"{written}\"")).unwrap();
        revision(&session.join(".removing-gone"), 1, false, &[&removed]);

        let done = pass(&boards, None, &store, Duration::ZERO, 0);

        assert!(done.held_up.is_empty(), "{:?}", done.held_up);
        assert_eq!(done.revisions, 1);
        assert_eq!(revisions_in(&plan), [1, 3]);
        assert_eq!(done.contents, 4);
        // "dropped", "being written", "being removed" and "nothing".
        assert_eq!(done.bytes, 7 + 13 + 13 + 7);
        for kept in [&shown, &aside, &aside_dir] {
            assert!(store.has(kept), "{kept}");
        }
        for gone in [&dropped, &written, &removed, &nothing] {
            assert!(!store.has(gone), "{gone}");
        }
    }

    #[test]
    fn a_board_that_moves_as_a_pass_reads_the_boards_keeps_the_pass_from_deleting_contents() {
        let dir = TestDir::new("collect-moved");
        let (mut named, mut held_up, mut moved) = (HashSet::new(), Vec::new(), false);

        read_names(
            &dir.join("s1").join("plan"),
            (2, true),
            &mut named,
            &mut held_up,
            &mut moved,
        );

        assert!(moved && held_up.is_empty() && named.is_empty());
    }

    /// A GLB of `json` and `bin`, each chunk padded to four bytes.
    fn glb(json: &[u8], bin: &[u8]) -> Vec<u8> {
        let padded = |bytes: &[u8], with: u8| {
            let mut padded = bytes.to_vec();
            padded.resize(bytes.len().next_multiple_of(4), with);
            padded
        };
        let (json, bin) = (padded(json, b' '), padded(bin, 0));
        let word = |count: usize| u32::try_from(count).unwrap().to_le_bytes();
        let mut file = b"glTF".to_vec();
        file.extend_from_slice(&2_u32.to_le_bytes());
        file.extend_from_slice(&word(12 + 8 + json.len() + 8 + bin.len()));
        file.extend_from_slice(&word(json.len()));
        file.extend_from_slice(b"JSON");
        file.extend_from_slice(&json);
        file.extend_from_slice(&word(bin.len()));
        file.extend_from_slice(b"BIN\0");
        file.extend_from_slice(&bin);
        file
    }

    #[test]
    fn a_model_kept_keeps_the_buffers_and_images_it_names_beside_it_and_only_its_json_is_read() {
        let dir = TestDir::new("collect-models");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let [bin, png, jpg, in_bin, nothing] = [
            b"a buffer".as_slice(),
            b"a png",
            b"a jpeg",
            b"named in a binary chunk",
            b"nothing",
        ]
        .map(|bytes| store.put(bytes).unwrap());
        // A glTF that names its buffer and its image beside it, as the canvas reads them from its store, white space
        // before its JSON.
        let gltf = format!(
            "\n  {{\"asset\": {{\"version\": \"2.0\"}}, \"buffers\": [{{\"byteLength\": 8, \"uri\": \"{bin}.bin\"}}], \
             \"images\": [{{\"uri\": \"{png}.png\"}}]}}"
        );
        let gltf = store.put(gltf.as_bytes()).unwrap();
        // A GLB whose JSON chunk names an image, and whose binary chunk holds what only looks like a name.
        let json =
            format!(r#"{{"asset": {{"version": "2.0"}}, "images": [{{"uri": "{jpg}.jpg"}}]}}"#);
        let binary = store
            .put(&glb(json.as_bytes(), in_bin.as_str().as_bytes()))
            .unwrap();
        let boards = dir.join("boards");
        revision(
            &boards.join("s1").join("models"),
            1,
            false,
            &[&gltf, &binary],
        );

        let done = pass(&boards, None, &store, Duration::ZERO, 0);

        assert!(done.held_up.is_empty(), "{:?}", done.held_up);
        for kept in [&gltf, &binary, &bin, &png, &jpg] {
            assert!(store.has(kept), "{kept}");
        }
        for gone in [&in_bin, &nothing] {
            assert!(!store.has(gone), "{gone}");
        }
        assert_eq!(done.contents, 2);
    }

    #[test]
    fn a_revision_that_is_not_json_or_a_file_of_a_newer_format_holds_the_collecting_of_contents_up()
    {
        let dir = TestDir::new("collect-held-up");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let nothing = store.put(b"nothing").unwrap();
        let boards = dir.join("boards");
        let plan = boards.join("s1").join("plan");
        revision(&plan, 1, false, &[]);
        fs::write(plan.join("2.json"), b"{\"items\": [").unwrap();

        let cut = pass(&boards, None, &store, Duration::ZERO, 0);
        fs::remove_file(plan.join("2.json")).unwrap();
        fs::write(
            plan.join("notes.json"),
            format!(r#"{{"format": {}}}"#, FORMAT + 1),
        )
        .unwrap();
        let newer = pass(&boards, None, &store, Duration::ZERO, 0);
        let kept = store.has(&nothing);
        fs::remove_file(plan.join("notes.json")).unwrap();
        let read = pass(&boards, None, &store, Duration::ZERO, 0);

        assert_eq!((cut.contents, newer.contents), (0, 0));
        assert!(kept);
        assert_eq!(cut.held_up.len(), 1);
        assert!(
            cut.held_up[0].contains("2.json") && cut.held_up[0].contains("does not read as JSON"),
            "{:?}",
            cut.held_up
        );
        assert_eq!(newer.held_up.len(), 1);
        assert!(
            newer.held_up[0].contains("notes.json"),
            "{:?}",
            newer.held_up
        );
        assert!(read.held_up.is_empty(), "{:?}", read.held_up);
        assert_eq!(read.contents, 1);
        assert!(!store.has(&nothing));
    }
}
