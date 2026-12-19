//! The content store: the canvas's own copy of everything its boards show and every content a client put for them,
//! one file per content, named by its hash ([`content_hash`]), in a directory only its owner can open. A board names
//! its contents by hash, so it survives its sources changing or going away, and a content that many items show is
//! kept once.
//!
//! The socket's threads keep what a put brings ([`Store::put`]), and what each part of a put in parts brings
//! ([`Store::put_part`], canvas #60), and say which contents the store lacks ([`Store::lacking`]), so that hashing,
//! reading and writing never hold up a frame; the app reads a content back to show it ([`Store::get`]), once it knows
//! that its length is one its kind may have ([`Store::size`]). The contents one call brings are kept as one batch
//! ([`Batch`], canvas #83): written as they come, and made durable together at the call's end, so that a document
//! of many new contents waits for a few of the disk's commits and not for two a content.
//!
//! One canvas uses a store at a time: it holds the lock on its boards ([`crate::persist::Disk::open`]), which are
//! beside the store in the canvas's data directory, before it opens the store.
//!
//! What no board names any more is collected (canvas #33, [`crate::collect`]), with one rule here that keeps a content
//! from going while it is wanted: each content the store is asked about, put, read or checked, or that a revision names
//! as it is written ([`Store::touch_named`]), is noted as used then ([`Store::touch`]), and the collector deletes only
//! a content that was neither used nor written for a while ([`Store::collect`]). The note is taken before the store
//! looks for the file, and the collector reads it and deletes the file in one step under the same lock, so that a call
//! that found a content keeps it, and one that comes after it was deleted finds it gone and says so.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};
use std::{mem, process, thread};

use bevy::log::{debug, warn};
use bevy::prelude::Resource;
use symbios_canvas_protocol::{
    Code, ContentHash, ContentHasher, Failure, MAX_CONTENT_BYTES, MAX_OPEN_PUTS,
    MAX_PART_IDLE_SECS, MAX_PARTED_BYTES,
};

/// How many hexadecimal digits of a content's BLAKE3 hash name it: 128 bits.
const HASH_DIGITS: usize = ContentHash::DIGITS;

/// How the name of a file that a put is still writing begins, a put in parts' too. The canvas removes any it finds as
/// it opens the store: one that a canvas which ended during a put left behind.
const WRITING: &str = "writing-";

/// How a put in parts' file is told from a whole put's, both of which begin with [`WRITING`]: a whole put of a content
/// whose put in parts is under way writes a file of its own.
const PARTED: &str = ".parts";

/// How long a put in parts waits for its next part ([`MAX_PART_IDLE_SECS`]).
const PART_IDLE: Duration = Duration::from_secs(MAX_PART_IDLE_SECS);

/// How many threads at most make the files of one batch durable at once ([`Batch::settle`], canvas #83). A new file
/// is durable once the disk's journal has committed it, and syncs that wait at one time share a commit: on the
/// owner's disk 401 new files took 2,616 ms synced one after another with the directory after each, 1,116 ms one
/// after another with the directory once, 71 ms from 16 threads and 40 ms from 32 (`exports/m83/syncs.py`, its
/// figures in `exports/m83/m/syncs.txt`). The threads wait for the disk and do nothing else.
const SYNCING: usize = 32;

/// How many batches this process has made: each takes its number from here ([`Batch`]).
static BATCHES: AtomicU64 = AtomicU64::new(0);

/// The name of a content: the first 128 bits of its BLAKE3 hash, as 32 lowercase hexadecimal digits, which the
/// protocol crate computes for the canvas and its clients alike ([`ContentHash::of`]).
pub fn content_hash(bytes: &[u8]) -> String {
    ContentHash::of(bytes).into()
}

/// Whether `name` is a content's name: 32 lowercase hexadecimal digits, and so never a path.
pub fn is_content_hash(name: &str) -> bool {
    name.len() == HASH_DIGITS
        && name
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Adds to `names` every content's name that `bytes` show: each run of exactly 32 lowercase hexadecimal digits, with
/// none right before or after it, whatever is around it (canvas #33). The bytes are read as they are, not as any type
/// of file, so that a file this build reads in no other way, such as one of a newer build, still keeps what it names;
/// a run that only looks like a name keeps a content that no board shows, which costs room and nothing else.
pub fn names_in(bytes: &[u8], names: &mut HashSet<String>) {
    let hex = |byte: &u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    let mut start = 0;
    while start < bytes.len() {
        if !hex(&bytes[start]) {
            start += 1;
            continue;
        }
        let run = bytes[start..].iter().take_while(|byte| hex(byte)).count();
        if run == HASH_DIGITS {
            // Hexadecimal digits are ASCII.
            names.insert(String::from_utf8_lossy(&bytes[start..start + run]).into_owned());
        }
        start += run;
    }
}

/// [`names_in`] for the bytes `reader` gives, read a piece at a time, so that a file of any length is read in little
/// memory (canvas #33): a run of hexadecimal digits that a piece ends in is carried into the next, and of one longer
/// than a name only as much as keeps it too long to be one.
pub fn names_in_reader(mut reader: impl io::Read, names: &mut HashSet<String>) -> io::Result<()> {
    const PIECE: usize = 1024 * 1024;
    let hex = |byte: &&u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    let mut buffer: Vec<u8> = Vec::with_capacity(PIECE + HASH_DIGITS + 1);
    let mut piece = vec![0; PIECE];
    loop {
        let read = match reader.read(&mut piece) {
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if read == 0 {
            names_in(&buffer, names);
            return Ok(());
        }
        buffer.extend_from_slice(&piece[..read]);
        let run = buffer.iter().rev().take_while(hex).count();
        let cut = buffer.len() - run;
        names_in(&buffer[..cut], names);
        buffer.drain(..buffer.len() - run.min(HASH_DIGITS + 1));
    }
}

/// The store. A clone shares it: the app holds one, and the socket's threads another.
#[derive(Resource, Clone, Debug)]
pub struct Store(Arc<Shared>);

#[derive(Debug)]
struct Shared {
    dir: PathBuf,
    cap: u64,
    /// What the store holds, what the batches under way have written, and the puts in parts under way. Held while a
    /// put is checked against the cap and written beside its place, while a batch moves its files into their places
    /// and makes the directory durable, and while a part is added, so that two puts never both pass the cap, a
    /// content found in its place is durable there, and two clients that put one content in parts add each part
    /// once; and while the collector deletes a content ([`Store::collect`]). Two batches that bring one content at
    /// one time each write a file of their own, and the second to settle takes the first's place.
    held: Mutex<Held>,
    /// When each content was last used, by its name: asked about, put, read or checked, or named by a revision as it
    /// was written (canvas #33, [`Store::touch`]). Taken after `held` where both are, never the other way round, and
    /// alone by a frame, which never waits on a put's writing.
    touched: Mutex<HashMap<String, Instant>>,
}

/// What one pass of the collector deleted from the store ([`Store::collect`]).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Collected {
    /// How many contents.
    pub contents: u64,
    /// How many bytes they took.
    pub bytes: u64,
}

/// What names a put in parts: the hash of the content it makes, and the size its first part said that content has.
/// Two puts of one hash that say different sizes are two puts, so that a client that gave a wrong size never stands in
/// the way of one that gives the content's own: the wrong one never ends, as no bytes of its size make the content of
/// its hash, and is dropped once it gets no part ([`MAX_PART_IDLE_SECS`]).
type PutKey = (ContentHash, u64);

/// What the store holds, and what it is putting in parts.
#[derive(Debug, Default)]
struct Held {
    /// How many bytes the store's contents take.
    bytes: u64,
    /// How many bytes the batches under way have written beside their places and not yet moved there (canvas #83,
    /// [`Batch`]): room that is taken, from a content's write until its batch settles or is dropped.
    batched: u64,
    /// The puts in parts under way, by the hash and the size of the content each makes (canvas #60).
    parted: HashMap<PutKey, Parted>,
}

impl Held {
    /// The bytes the puts in parts under way reserve: each its whole size, from its first part until it ends.
    fn reserved(&self) -> u64 {
        self.parted
            .values()
            .fold(0, |sum, parted| sum.saturating_add(parted.size))
    }

    /// Drops every put in parts that got no part since `PART_IDLE` before `now`, and removes its file: its room is
    /// free again. Every put runs it, a whole one's and a part's, so that a client that went away keeps the room
    /// only until the next put of any kind; a client that keeps sending parts keeps its put, however slowly it sends.
    fn drop_idle(&mut self, now: Instant) {
        self.parted.retain(|_, parted| {
            let idle = now.saturating_duration_since(parted.last) >= PART_IDLE;
            if idle {
                // INTENTIONAL: best effort; a file left is removed at the next start.
                let _ = fs::remove_file(&parted.path);
            }
            !idle
        });
    }

    /// Ends the put in parts named `key`, if one is under way, and removes its file: a whole put of its content made
    /// it needless.
    fn end_parted(&mut self, key: &PutKey) {
        if let Some(parted) = self.parted.remove(key) {
            // INTENTIONAL: best effort; a file left is removed at the next start.
            let _ = fs::remove_file(&parted.path);
        }
    }
}

/// A put in parts under way: the content's file as far as its parts have come, beside its place, and the hash of
/// what it holds so far, so that the last part costs no reading of the whole.
#[derive(Debug)]
struct Parted {
    /// The whole content's length, as its first part said it.
    size: u64,
    /// How many of its bytes the file holds, from the first.
    received: u64,
    /// The hash of those bytes.
    hasher: ContentHasher,
    /// The file, open to add to.
    file: File,
    /// Where the file is.
    path: PathBuf,
    /// When its last part came.
    last: Instant,
}

impl Store {
    /// Opens the store in `dir`, private to its owner, to hold up to `cap` bytes, and counts what it holds. A file
    /// a put left half written is removed, a put in parts' too: the canvas starts with none under way.
    pub fn open(dir: &Path, cap: u64) -> Result<Self, String> {
        let failed = |error: io::Error| format!("the content store at {}: {error}", dir.display());
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(failed)?;
        // The canvas's own directory: one that others can open is made private again.
        if fs::metadata(dir).map_err(failed)?.permissions().mode() & 0o077 != 0 {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(failed)?;
        }
        let mut held = Held::default();
        for entry in fs::read_dir(dir).map_err(failed)? {
            let entry = entry.map_err(failed)?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if is_content_hash(&name) {
                held.bytes += entry.metadata().map_err(failed)?.len();
            } else if name.starts_with(WRITING) {
                // INTENTIONAL: best effort; a file left again is removed at the next start.
                let _ = fs::remove_file(entry.path());
            }
        }
        Ok(Self(Arc::new(Shared {
            dir: dir.to_owned(),
            cap,
            held: Mutex::new(held),
            touched: Mutex::new(HashMap::new()),
        })))
    }

    /// Notes that the contents `names` were used now, so that the collector leaves them for a while even when nothing
    /// names them ([`Store::collect`]): a client that was told the store has a content names it in its next call.
    pub fn touch<'n>(&self, names: impl IntoIterator<Item = &'n str>) {
        let now = Instant::now();
        let mut touched = self
            .0
            .touched
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for name in names {
            match touched.get_mut(name) {
                Some(at) => *at = now,
                None => {
                    touched.insert(name.to_owned(), now);
                }
            }
        }
    }

    /// Notes every content that `bytes`, a file about to be written such as a revision, names ([`names_in`]), as
    /// used now ([`Store::touch`]): what a revision written after the collector read the boards names is kept by it.
    pub fn touch_named(&self, bytes: &[u8]) {
        let mut names = HashSet::new();
        names_in(bytes, &mut names);
        self.touch(names.iter().map(String::as_str));
    }

    /// Deletes every content of the store that no name of `named` is, and that was neither used ([`Store::touch`])
    /// nor written within `grace` before `now`, by the system's clock for the file and the monotonic one for its use
    /// (canvas #33). A content is looked at, and deleted, under the store's locks, one at a time, so that a put, a
    /// call that checks it, and a frame are kept waiting for one deletion at most. A file that is not a content's, a
    /// put under way's included, is left alone. What it deleted; a content it could not delete stays, and the log says
    /// why.
    pub fn collect(
        &self,
        named: &HashSet<String>,
        grace: Duration,
        now: (Instant, SystemTime),
    ) -> Collected {
        let mut collected = Collected::default();
        let Ok(entries) = fs::read_dir(&self.0.dir) else {
            return collected;
        };
        let names: Vec<String> = entries
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| is_content_hash(name) && !named.contains(name))
            .collect();
        for name in names {
            let mut held = self.0.held.lock().unwrap_or_else(PoisonError::into_inner);
            let mut touched = self
                .0
                .touched
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if touched
                .get(&name)
                .is_some_and(|at| now.0.saturating_duration_since(*at) < grace)
            {
                continue;
            }
            let path = self.0.dir.join(&name);
            let Ok(kept) = fs::symlink_metadata(&path) else {
                continue;
            };
            // A file written later than `now` by the system's clock, which can step back, is as young as can be.
            let young = !kept
                .modified()
                .is_ok_and(|written| now.1.duration_since(written).is_ok_and(|age| age >= grace));
            if !kept.is_file() || young {
                continue;
            }
            match fs::remove_file(&path) {
                Ok(()) => {
                    held.bytes = held.bytes.saturating_sub(kept.len());
                    touched.remove(&name);
                    collected.contents += 1;
                    collected.bytes = collected.bytes.saturating_add(kept.len());
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => warn!(
                    "the store's content {name}, which no board names, could not be deleted, and stays: {error}"
                ),
            }
        }
        // What was used longer ago than the grace needs no note: its file's age keeps it, or nothing does.
        self.0
            .touched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|_, at| now.0.saturating_duration_since(*at) < grace);
        if collected.contents > 0 {
            self.sync_dir();
        }
        collected
    }

    /// Of the contents `names`, those that take at most `most` bytes together when the newest are kept first (canvas
    /// #96): newest by when each was last written, which a put of it and a `content_has` that found it renew
    /// ([`written_now`]), a name breaking a tie. From the first that passes `most` on, every older one is left out, so
    /// that the oldest go first. A name the store holds no file under takes no room and is left out. Nothing is
    /// noted as used, and nothing is deleted: [`Store::collect`] deletes what no name keeps.
    pub fn newest_within<'n>(
        &self,
        names: impl IntoIterator<Item = &'n str>,
        most: u64,
    ) -> HashSet<String> {
        let mut kept: Vec<(SystemTime, &str, u64)> = names
            .into_iter()
            .filter(|name| is_content_hash(name))
            .filter_map(|name| {
                let found = fs::symlink_metadata(self.0.dir.join(name)).ok()?;
                // A file whose time cannot be read counts as the oldest.
                let written = found.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                found.is_file().then_some((written, name, found.len()))
            })
            .collect();
        kept.sort_unstable_by(|one, other| other.0.cmp(&one.0).then(one.1.cmp(other.1)));
        let mut room = most;
        kept.into_iter()
            .map_while(|(_, name, size)| {
                room = room.checked_sub(size)?;
                Some(name.to_owned())
            })
            .collect()
    }

    /// How many bytes the store's contents take, and the most they may.
    pub fn holds(&self) -> (u64, u64) {
        let bytes = self
            .0
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .bytes;
        (bytes, self.0.cap)
    }

    /// Keeps `bytes`, and answers the hash that names them. A content the store has already is not written again.
    /// The file is written beside its place, made durable, and only then moved there, so that a canvas or a
    /// machine that stops during a put leaves no half file under a hash. It is a batch of one ([`Batch`]): a call
    /// that brings several contents keeps them in one batch of its own, which makes them durable together.
    ///
    /// The room the puts in parts under way reserve is not the store's to give (canvas #60), with two exceptions: a
    /// put in parts that got no part for [`MAX_PART_IDLE_SECS`] is dropped first, as at every put, and a put in
    /// parts of these very bytes ends with this put, which makes its content, so that its room is not held against
    /// this put.
    pub fn put(&self, bytes: &[u8]) -> Result<ContentHash, Failure> {
        self.put_at(bytes, Instant::now())
    }

    /// [`Store::put`], for a put that came at `now`.
    fn put_at(&self, bytes: &[u8], now: Instant) -> Result<ContentHash, Failure> {
        let batch = self.batch();
        let hash = batch.put_at(bytes, now)?;
        batch.settle()?;
        Ok(hash)
    }

    /// A batch for the contents one call brings (canvas #83): they are kept with [`Batch::put`], and are in the
    /// store once [`Batch::settle`] has answered.
    pub fn batch(&self) -> Batch<'_> {
        Batch {
            store: self,
            number: BATCHES.fetch_add(1, Ordering::Relaxed),
            waiting: RefCell::default(),
        }
    }

    /// The failure of a put of `size` bytes more than the store has room for, as it holds `bytes`, the calls under
    /// way have written `writing` more that it does not hold yet ([`Batch`]), the refused call's own earlier
    /// contents among them, and the puts in parts under way keep `reserved` more. The room those puts keep frees itself, so the hint
    /// names it first.
    fn full(&self, bytes: u64, writing: u64, reserved: u64, size: u64) -> Failure {
        const CLEAR: &str = "the store keeps every content its boards have shown and every content a client put, until \
                             the person clears it while the canvas is stopped; keep less, such as an image scaled down";
        let written = if writing > 0 {
            format!("; contents that calls under way are writing take {writing} more")
        } else {
            String::new()
        };
        let (kept, hint) = if reserved > 0 {
            (
                format!(", and keeps {reserved} more for the puts in parts under way"),
                format!(
                    "a put in parts keeps its room until it ends, and one whose client sent no part for \
                     {MAX_PART_IDLE_SECS} seconds is dropped at the next put of any kind, which frees its room: try \
                     again once the puts under way have ended or been dropped; past them, {CLEAR}"
                ),
            )
        } else {
            (String::new(), CLEAR.to_owned())
        };
        Failure::new(
            Code::StoreFull,
            format!(
                "the canvas's store holds {bytes} of its {} bytes{kept}{written}, and this content needs {size} more",
                self.0.cap
            ),
            hint,
        )
    }

    /// Makes the moves into the store's directory durable: a move lasts through a power cut once the directory is on
    /// the disk too. A directory that cannot be synced leaves the content kept for this run, which is said in the log
    /// rather than failing the put.
    fn sync_dir(&self) {
        if let Err(error) = File::open(&self.0.dir).and_then(|dir| dir.sync_all()) {
            warn!(
                "the store's directory {} could not be synced after a put: {error}",
                self.0.dir.display()
            );
        }
    }

    /// Adds one part of a content put in parts (canvas #60), and answers how many of its bytes the store holds, from
    /// the first: where the next part goes. `hash` and `size` are the whole content's, and the part is `bytes`, to go
    /// at `offset`.
    ///
    /// A part at `offset` equal to what the put holds is added; any other is not taken, and the answer says where to
    /// go on, so that two clients putting one content write one file. A content the store holds already answers its
    /// whole size at once, and so does the part that ends the put: its file, hashed part by part as they came, is
    /// checked against `hash`, made durable, and moved into place. The first part of a put reserves its whole size,
    /// so that two puts never both pass the cap, nor a put of a whole content pass it while a put in parts is under
    /// way; at most [`MAX_OPEN_PUTS`] are, and one whose client sent no part for [`MAX_PART_IDLE_SECS`] is dropped,
    /// with its file, at the next put of any kind ([`Store::put`] too). A put is named by its `hash` and its `size`
    /// together ([`PutKey`]): a part that says another `size` than a put under way of its hash starts a put of its
    /// own, which reserves its size too, so that a client that gave a wrong size never blocks one that gives the
    /// right one. A part that ends short of `size` leaves the put waiting for the rest, or for the idle drop.
    ///
    /// Refused: a `size` of 0 or a part that is empty or ends past `size`, [`Code::BadRequest`]; a `size` past
    /// [`MAX_PARTED_BYTES`], a part past [`MAX_CONTENT_BYTES`], or a put past [`MAX_OPEN_PUTS`], [`Code::TooLarge`];
    /// a first part the store has no room for, [`Code::StoreFull`], before a byte is written; and parts that do not
    /// make the content of `hash`, [`Code::BadContent`], which drops the put.
    pub fn put_part(
        &self,
        hash: &ContentHash,
        size: u64,
        offset: u64,
        bytes: &[u8],
    ) -> Result<u64, Failure> {
        self.put_part_at(hash, size, offset, bytes, Instant::now())
    }

    /// [`Store::put_part`], for a part that came at `now`.
    fn put_part_at(
        &self,
        hash: &ContentHash,
        size: u64,
        offset: u64,
        bytes: &[u8],
        now: Instant,
    ) -> Result<u64, Failure> {
        check_part(size, offset, bytes)?;
        let mut held = self.0.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.drop_idle(now);
        // Used now, as a whole put's content is (canvas #33).
        self.touch([hash.as_str()]);
        let path = self.0.dir.join(hash.as_str());
        let key = (hash.clone(), size);
        if let Some(parted) = held.parted.get(&key) {
            if offset != parted.received {
                return Ok(parted.received);
            }
        } else {
            // A whole the store holds already is not put again; a copy the disk spoiled is, which mends it.
            if fs::metadata(&path).is_ok_and(|kept| kept.is_file() && kept.len() == size)
                && self.has(hash)
            {
                return Ok(size);
            }
            // A put starts at its first byte.
            if offset != 0 {
                return Ok(0);
            }
            if held.parted.len() >= MAX_OPEN_PUTS {
                return Err(Failure::new(
                    Code::TooLarge,
                    format!(
                        "the canvas has {MAX_OPEN_PUTS} puts in parts under way, the most it makes at once"
                    ),
                    format!(
                        "finish one first, or wait: a put that gets no part for {MAX_PART_IDLE_SECS} seconds is \
                         dropped"
                    ),
                ));
            }
            let taken = held.bytes.saturating_add(held.batched);
            if taken.saturating_add(held.reserved()).saturating_add(size) > self.0.cap {
                return Err(self.full(held.bytes, held.batched, held.reserved(), size));
            }
            // Its size in the name too, as two puts of one hash may say different sizes.
            let writing = self
                .0
                .dir
                .join(format!("{WRITING}{}-{hash}-{size}{PARTED}", process::id()));
            let file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&writing)
                .map_err(|error| could_not_keep(&writing, &error))?;
            held.parted.insert(
                key.clone(),
                Parted {
                    size,
                    received: 0,
                    hasher: ContentHasher::new(),
                    file,
                    path: writing,
                    last: now,
                },
            );
        }
        self.add_part(&mut held, &key, bytes, now)
    }

    /// Adds `bytes` to the put in parts named `key` in `held`, which is under way and holds what comes before them,
    /// and answers what it holds then; the last part moves the whole into place, once it is checked against its hash.
    /// A part that cannot be written, or a whole that is not the content of its hash, drops the put.
    fn add_part(
        &self,
        held: &mut Held,
        key: &PutKey,
        bytes: &[u8],
        now: Instant,
    ) -> Result<u64, Failure> {
        let hash = &key.0;
        let Some(parted) = held.parted.get_mut(key) else {
            return Err(Failure::new(
                Code::Internal,
                format!("a part of `{hash}` came to be added, and no put of it is under way"),
                "this is a bug in the canvas: report it with the command",
            ));
        };
        let drop_put = |held: &mut Held| held.end_parted(key);
        if let Err(error) = parted.file.write_all(bytes) {
            let failure = could_not_keep(&parted.path, &error);
            drop_put(held);
            return Err(failure);
        }
        parted.hasher.update(bytes);
        parted.received += u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        parted.last = now;
        if parted.received < parted.size {
            return Ok(parted.received);
        }
        let made = parted.hasher.finish();
        if made != *hash {
            drop_put(held);
            return Err(Failure::new(
                Code::BadContent,
                format!(
                    "the parts put together are the content `{made}`, not `{hash}`, and the put is dropped"
                ),
                "send the content again from its first byte, each part the bytes of the content the hash names, at \
                 its offset",
            ));
        }
        let path = self.0.dir.join(hash.as_str());
        let size = parted.size;
        // A copy the disk spoiled is replaced, and its bytes no longer count.
        let before = fs::metadata(&path)
            .ok()
            .filter(fs::Metadata::is_file)
            .map_or(0, |kept| kept.len());
        let moved = parted
            .file
            .sync_all()
            .and_then(|()| fs::rename(&parted.path, &path));
        if let Err(error) = moved {
            let failure = could_not_keep(&path, &error);
            drop_put(held);
            return Err(failure);
        }
        held.parted.remove(key);
        held.bytes = held.bytes.saturating_sub(before).saturating_add(size);
        self.sync_dir();
        Ok(size)
    }

    /// The content named `hash`, checked against its hash, so that a copy the disk spoiled is never shown as it. What
    /// is no file under its name, such as a directory, is not found. It is used now ([`Store::touch`]), before it is
    /// looked for.
    pub fn get(&self, hash: &str) -> io::Result<Vec<u8>> {
        if !is_content_hash(hash) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("`{hash}` is not a content's name"),
            ));
        }
        self.touch([hash]);
        let mut bytes = Vec::new();
        open_kept(&self.0.dir.join(hash))?.read_to_end(&mut bytes)?;
        if content_hash(&bytes) != hash {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("the store's copy of {hash} does not match its name"),
            ));
        }
        Ok(bytes)
    }

    /// Up to `most` bytes of the content named `hash`, from `offset` on, and the whole's length (canvas #81): what a
    /// `content_get` answers, read without the rest, so that a long content is read back a part at a time in little
    /// memory. The part is not checked against the content's name, as only the whole can be: the client that has the
    /// whole checks it. An `offset` past the content's end is refused as [`io::ErrorKind::InvalidInput`]; what is no
    /// file under its name is not found, as for [`Store::get`], and it is used now as there, so that the collector
    /// keeps it while it is being read.
    pub fn read_part(&self, hash: &str, offset: u64, most: usize) -> io::Result<(Vec<u8>, u64)> {
        if !is_content_hash(hash) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("`{hash}` is not a content's name"),
            ));
        }
        self.touch([hash]);
        let mut file = open_kept(&self.0.dir.join(hash))?;
        let size = file.metadata()?.len();
        if offset > size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("the content holds {size} bytes, and none at {offset}"),
            ));
        }
        io::Seek::seek(&mut file, io::SeekFrom::Start(offset))?;
        let mut bytes = Vec::new();
        file.take(u64::try_from(most).unwrap_or(u64::MAX))
            .read_to_end(&mut bytes)?;
        Ok((bytes, size))
    }

    /// The length of the store's file named `hash`, from what the disk says of it, without reading it: so that a
    /// content far longer than its kind may be is refused before it is read. What is no file under its name is not
    /// found, as for [`Store::get`], and it is used now as there.
    pub fn size(&self, hash: &str) -> io::Result<u64> {
        if !is_content_hash(hash) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("`{hash}` is not a content's name"),
            ));
        }
        self.touch([hash]);
        let path = self.0.dir.join(hash);
        let kept = fs::metadata(&path)?;
        if !kept.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{} is not a file", path.display()),
            ));
        }
        Ok(kept.len())
    }

    /// Whether the store holds the content named `hash`: a copy whose bytes match their name, read a piece at a time.
    /// A copy the disk spoiled counts as lacking, so that a client sends the content again, and the put mends it. It is
    /// used now, as for [`Store::get`]: a client told that the store has it names it next, and as that may come after
    /// the canvas started again, its file is marked as written now as well ([`written_now`]).
    pub fn has(&self, hash: &ContentHash) -> bool {
        self.touch([hash.as_str()]);
        let Ok(file) = open_kept(&self.0.dir.join(hash.as_str())) else {
            return false;
        };
        let has = ContentHash::of_reader(&file).is_ok_and(|read| read == *hash);
        if has {
            written_now(&file, hash.as_str());
        }
        has
    }

    /// Adds to `named` the name of every content that a content of `named` names in its turn, and so on (canvas
    /// #33): a model names the files beside it, its buffers and images, by their store names, `<hash>.bin`,
    /// `<hash>.png` and `<hash>.jpg` ([`symbios_canvas_protocol::ModelFile`]), where a revision names the model alone.
    /// Only what can name a content is read ([`json_within`]), and nothing is noted as used. Answers each content that
    /// could not be read, with why: what it names is not known, so it holds the collecting of contents up.
    pub fn names_within(&self, named: &mut HashSet<String>) -> Vec<String> {
        let mut held_up = Vec::new();
        let mut left: Vec<String> = named
            .iter()
            .filter(|name| is_content_hash(name))
            .cloned()
            .collect();
        while let Some(name) = left.pop() {
            let path = self.0.dir.join(&name);
            let json = match json_within(&path) {
                Ok(json) => json,
                Err(error) => {
                    held_up.push(format!("{}: it cannot be read: {error}", path.display()));
                    continue;
                }
            };
            let mut found = HashSet::new();
            names_in(&json, &mut found);
            for name in found {
                if named.insert(name.clone()) {
                    left.push(name);
                }
            }
        }
        held_up
    }

    /// Which of `hashes` the store lacks ([`Store::has`]), each once, in the order they come. A list that names a
    /// content many times reads it once.
    pub fn lacking(&self, hashes: &[ContentHash]) -> Vec<ContentHash> {
        let mut asked = HashSet::new();
        hashes
            .iter()
            .filter(|hash| asked.insert(*hash))
            .filter(|hash| !self.has(hash))
            .cloned()
            .collect()
    }

    /// The directory the store keeps its files in.
    #[cfg(test)]
    pub fn dir(&self) -> &Path {
        &self.0.dir
    }

    /// How many bytes the store holds.
    #[cfg(test)]
    pub fn held(&self) -> u64 {
        self.0
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .bytes
    }

    /// How many bytes the batches under way have written and not yet settled.
    #[cfg(test)]
    fn batched(&self) -> u64 {
        self.0
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .batched
    }

    /// How many puts in parts are under way.
    #[cfg(test)]
    fn under_way(&self) -> usize {
        self.0
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .parted
            .len()
    }
}

/// What keeping a call's contents needs of the store ([`crate::items`]): to keep a content, and to read back one it
/// holds. The store answers with each put durable before it returns ([`Store::put`]); a call's batch answers with
/// its puts written, and makes them durable together at the call's end ([`Batch`], canvas #83).
pub trait Keeps {
    /// Keeps `bytes`, and answers the hash that names them.
    fn put(&self, bytes: &[u8]) -> Result<ContentHash, Failure>;

    /// The content named `hash`, checked against its hash.
    fn get(&self, hash: &str) -> io::Result<Vec<u8>>;

    /// The length of the content named `hash`, without reading it.
    fn size(&self, hash: &str) -> io::Result<u64>;
}

impl Keeps for Store {
    fn put(&self, bytes: &[u8]) -> Result<ContentHash, Failure> {
        Store::put(self, bytes)
    }

    fn get(&self, hash: &str) -> io::Result<Vec<u8>> {
        Store::get(self, hash)
    }

    fn size(&self, hash: &str) -> io::Result<u64> {
        Store::size(self, hash)
    }
}

/// The contents one call brings, on their way into the store together (canvas #83). Each is written beside its
/// place as it comes ([`Batch::put`]); at the call's end all of them are made durable at one time, then moved into
/// their places, and the directory is made durable once ([`Batch::settle`]). So a call that brings 401 new contents
/// waits for a few of the disk's commits, where a put of each on its own waited for two a content.
///
/// What a put alone promises holds for a batch: no file is under a hash before its bytes are on the disk, so that a
/// canvas or a machine that stops leaves no half file there; and the call goes on to the app, which writes the
/// revision that names the contents, only once the batch has settled, so that a revision names only contents that
/// are on the disk.
///
/// Until then the batch itself reads back what it wrote ([`Batch::get`], [`Batch::size`]), as the keeping of a
/// document does for a content one of its own items carries. Its bytes count as taken from the write on, for as
/// long as its call is checked, so that two calls at once never both pass the cap. A batch that is dropped
/// unsettled, as when its call is refused, removes what it wrote.
///
/// The count errs to the full side while a batch is under way, never to the other: a content it writes over a
/// spoiled copy, or that another batch writes at the same time, counts twice until one has settled, and a put in
/// parts of a content it brings ends, and gives its room back, only as the batch settles. A call that comes
/// close to the cap in such a moment is refused, and fits when it is sent again.
///
/// One thread fills a batch and settles it.
#[derive(Debug)]
pub struct Batch<'s> {
    store: &'s Store,
    /// Which of the process's batches it is. Its files' names carry it, so that two calls that bring one content at
    /// one time each write a file of their own.
    number: u64,
    /// The contents written beside their places and not yet moved there, by their names.
    waiting: RefCell<HashMap<String, Waiting>>,
}

/// A content of a batch that is written beside its place and waits to be moved there.
#[derive(Debug)]
struct Waiting {
    /// Its name.
    hash: ContentHash,
    /// Its length.
    size: u64,
    /// Where it is written.
    writing: PathBuf,
}

impl Batch<'_> {
    /// Keeps `bytes` for the batch, and answers the hash that names them: as [`Store::put`] does, but that a new
    /// content is only written beside its place, and is in the store once the batch has settled. A content the
    /// store has already, or the batch has written, is not written again.
    pub fn put(&self, bytes: &[u8]) -> Result<ContentHash, Failure> {
        self.put_at(bytes, Instant::now())
    }

    /// [`Batch::put`], for a put that came at `now`.
    fn put_at(&self, bytes: &[u8], now: Instant) -> Result<ContentHash, Failure> {
        let store = &self.store.0;
        let hash = ContentHash::of(bytes);
        let path = store.dir.join(hash.as_str());
        let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        let key = (hash.clone(), size);
        let mut held = store.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.drop_idle(now);
        // Used now, kept or not: its client names it next (canvas #33).
        self.store.touch([hash.as_str()]);
        if self.waiting.borrow().contains_key(hash.as_str()) {
            return Ok(hash);
        }
        // A copy that is not these bytes, of another length or spoiled where it lies, is written again; and what is
        // no file is not read, as a pipe would keep the put waiting.
        let before = fs::metadata(&path)
            .ok()
            .filter(fs::Metadata::is_file)
            .map(|kept| kept.len());
        if before == Some(size) && fs::read(&path).is_ok_and(|kept| kept == bytes) {
            // Its client names it next, which may come after the canvas started again ([`written_now`]).
            if let Ok(file) = File::open(&path) {
                written_now(&file, hash.as_str());
            }
            held.end_parted(&key);
            return Ok(hash);
        }
        // What the batches under way wrote is taken too, this one's among it.
        let taken = held.bytes.saturating_add(held.batched);
        let others = taken.saturating_sub(before.unwrap_or(0));
        // The puts in parts under way keep room for their whole sizes, but for the one this put ends.
        let reserved = held
            .reserved()
            .saturating_sub(held.parted.get(&key).map_or(0, |parted| parted.size));
        if others.saturating_add(reserved).saturating_add(size) > store.cap {
            return Err(self.store.full(held.bytes, held.batched, reserved, size));
        }
        let writing = store
            .dir
            .join(format!("{WRITING}{}-{}-{hash}", process::id(), self.number));
        if let Err(error) = write_new(&writing, bytes) {
            // INTENTIONAL: best effort; a file left is removed at the next start.
            let _ = fs::remove_file(&writing);
            return Err(could_not_keep(&path, &error));
        }
        held.batched = held.batched.saturating_add(size);
        self.waiting.borrow_mut().insert(
            hash.to_string(),
            Waiting {
                hash: hash.clone(),
                size,
                writing,
            },
        );
        Ok(hash)
    }

    /// The content named `hash`: the batch's own when it wrote it, checked against its hash as the store's is, else
    /// the store's ([`Store::get`]).
    pub fn get(&self, hash: &str) -> io::Result<Vec<u8>> {
        let writing = self
            .waiting
            .borrow()
            .get(hash)
            .map(|waiting| waiting.writing.clone());
        let Some(writing) = writing else {
            return self.store.get(hash);
        };
        self.store.touch([hash]);
        let bytes = fs::read(&writing)?;
        if content_hash(&bytes) != hash {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("the batch's copy of {hash} does not match its name"),
            ));
        }
        Ok(bytes)
    }

    /// The length of the content named `hash`: of the batch's own when it wrote it, else of the store's
    /// ([`Store::size`]).
    pub fn size(&self, hash: &str) -> io::Result<u64> {
        let size = self.waiting.borrow().get(hash).map(|waiting| waiting.size);
        match size {
            Some(size) => {
                self.store.touch([hash]);
                Ok(size)
            }
            None => self.store.size(hash),
        }
    }

    /// Puts what the batch wrote into the store: makes every file durable, up to [`SYNCING`] at one time, moves
    /// each into its place, and makes the directory durable once. A batch that wrote nothing touches no disk.
    ///
    /// When a file cannot be made durable none is moved, all are removed, and the call fails. When one cannot be
    /// moved the call fails too, and the others stay in the store, as contents nothing names, for the collector.
    ///
    /// The files are moved and the directory is made durable in one step no other put shares, as a put's own move
    /// always was: a put that finds a content in its place finds it durable there.
    pub fn settle(self) -> Result<(), Failure> {
        self.settle_syncing(&sync_file)
    }

    /// [`Batch::settle`], with `sync` to make the file at a path durable.
    fn settle_syncing(self, sync: &Syncs<'_>) -> Result<(), Failure> {
        if self.waiting.borrow().is_empty() {
            return Ok(());
        }
        let store = &self.store.0;
        // What it wrote stays the batch's until every file is durable: one that ends before then, by a failure
        // here or a panic, removes its files and frees their room as it is dropped.
        {
            let waiting = self.waiting.borrow();
            let files: Vec<&Waiting> = waiting.values().collect();
            if let Err((at, error)) = sync_together(&files, sync) {
                let path = store.dir.join(files[at].hash.as_str());
                return Err(could_not_keep(&path, &error));
            }
        }
        let waiting = mem::take(&mut *self.waiting.borrow_mut());
        let mut failure = None;
        {
            let mut held = store.held.lock().unwrap_or_else(PoisonError::into_inner);
            for one in waiting.values() {
                let path = store.dir.join(one.hash.as_str());
                let before = fs::metadata(&path)
                    .ok()
                    .filter(fs::Metadata::is_file)
                    .map_or(0, |kept| kept.len());
                held.batched = held.batched.saturating_sub(one.size);
                match fs::rename(&one.writing, &path) {
                    Ok(()) => {
                        // In its place now, and counted, whatever follows; the put in parts of it, if one was
                        // under way, is done.
                        held.bytes = held.bytes.saturating_sub(before).saturating_add(one.size);
                        held.end_parted(&(one.hash.clone(), one.size));
                    }
                    Err(error) => {
                        // INTENTIONAL: best effort; a file left is removed at the next start.
                        let _ = fs::remove_file(&one.writing);
                        failure.get_or_insert_with(|| could_not_keep(&path, &error));
                    }
                }
            }
            self.store.sync_dir();
        }
        failure.map_or(Ok(()), Err)
    }
}

impl Keeps for Batch<'_> {
    fn put(&self, bytes: &[u8]) -> Result<ContentHash, Failure> {
        Batch::put(self, bytes)
    }

    fn get(&self, hash: &str) -> io::Result<Vec<u8>> {
        Batch::get(self, hash)
    }

    fn size(&self, hash: &str) -> io::Result<u64> {
        Batch::size(self, hash)
    }
}

impl Drop for Batch<'_> {
    /// A batch that ends unsettled removes what it wrote, and its room is free again.
    fn drop(&mut self) {
        let waiting = mem::take(self.waiting.get_mut());
        if waiting.is_empty() {
            return;
        }
        let mut held = self
            .store
            .0
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for one in waiting.values() {
            // INTENTIONAL: best effort; a file left is removed at the next start.
            let _ = fs::remove_file(&one.writing);
            held.batched = held.batched.saturating_sub(one.size);
        }
    }
}

/// Whether a part of a put in parts keeps to what a part may be: a whole `size` of 1 to [`MAX_PARTED_BYTES`], and
/// `bytes` of 1 to [`MAX_CONTENT_BYTES`] that end at `offset` past their length at most at `size`.
fn check_part(size: u64, offset: u64, bytes: &[u8]) -> Result<(), Failure> {
    if size == 0 {
        return Err(Failure::new(
            Code::BadRequest,
            "a put in parts of 0 bytes has no part to put",
            "put an empty content with `content_put`",
        ));
    }
    if size > MAX_PARTED_BYTES {
        return Err(Failure::new(
            Code::TooLarge,
            format!("the content holds {size} bytes, past the cap of {MAX_PARTED_BYTES}"),
            "show less at once: scale an image down, shorten a sound, or decimate a model",
        ));
    }
    if bytes.is_empty() {
        return Err(Failure::new(
            Code::BadRequest,
            "the part holds no bytes",
            "send each part with 1 to 16 MiB of the content's bytes",
        ));
    }
    if bytes.len() > MAX_CONTENT_BYTES {
        return Err(Failure::new(
            Code::TooLarge,
            format!(
                "the part holds {} bytes, past the cap of {MAX_CONTENT_BYTES}",
                bytes.len()
            ),
            "send the content in parts of at most 16 MiB",
        ));
    }
    let length = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if offset.checked_add(length).is_none_or(|end| end > size) {
        return Err(Failure::new(
            Code::BadRequest,
            format!("the part of {length} bytes at {offset} ends past the content's {size} bytes"),
            "cut the content into parts that end at its size, each at the offset the answer before gave",
        ));
    }
    Ok(())
}

/// The failure of a content the store could not keep at `path`.
fn could_not_keep(path: &Path, error: &io::Error) -> Failure {
    Failure::new(
        Code::Io,
        format!(
            "the canvas could not keep the content in its store as {}: {error}",
            path.display()
        ),
        "check that the disk has room; the canvas's log may say more",
    )
}

/// The store's file at `path`, opened to read, when it is a file: anything else under a content's name, such as a
/// directory, or a pipe that would keep its reader waiting, is no content the store holds, and is not found.
fn open_kept(path: &Path) -> io::Result<File> {
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} is not a file", path.display()),
        ));
    }
    File::open(path)
}

/// Marks the store's content `name`, open as `file`, as written now, by the system's clock (canvas #33): what a client
/// was told the store has is kept through the collector's grace from then, as a content just put is, though the canvas
/// starts again and forgets what was used ([`Store::touch`]). Best effort: a file that keeps its time is kept for the
/// grace while the canvas runs, and the debug log says why.
fn written_now(file: &File, name: &str) {
    if let Err(error) = file.set_modified(SystemTime::now()) {
        debug!(
            "the store's content {name} could not be marked as used now, and is kept for an hour only while the \
             canvas runs: {error}"
        );
    }
}

/// How a GLB begins: its magic, then its version, its length, and its first chunk's length and type, each a
/// little-endian `u32`.
const GLB_MAGIC: &[u8; 4] = b"glTF";

/// The type of a GLB's JSON chunk, which is its first: `JSON` as a little-endian `u32`.
const GLB_JSON: u32 = 0x4E4F_534A;

/// The JSON in the store's file at `path` that can name other contents (canvas #33, [`Store::names_within`]): a GLB's
/// JSON chunk, read without its binary chunk, up to [`MAX_CONTENT_BYTES`]; or the whole file when it holds at most
/// [`MAX_CONTENT_BYTES`] and its first byte but white space is `{`, as a glTF's is, the most a model's JSON may hold.
/// Nothing for any other file, and for what is no file or is gone.
fn json_within(path: &Path) -> io::Result<Vec<u8>> {
    let gone = |error: io::Error| {
        if error.kind() == io::ErrorKind::NotFound {
            Ok(Vec::new())
        } else {
            Err(error)
        }
    };
    let kept = match fs::symlink_metadata(path) {
        Ok(kept) if kept.is_file() => kept,
        Ok(_) => return Ok(Vec::new()),
        Err(error) => return gone(error),
    };
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) => return gone(error),
    };
    let mut head = Vec::with_capacity(20);
    (&mut file).take(20).read_to_end(&mut head)?;
    let cap = u64::try_from(MAX_CONTENT_BYTES).unwrap_or(u64::MAX);
    if head.starts_with(GLB_MAGIC) {
        let word = |at: usize| {
            head.get(at..at + 4)
                .and_then(|word| word.try_into().ok())
                .map(u32::from_le_bytes)
        };
        if word(16) != Some(GLB_JSON) {
            return Ok(Vec::new());
        }
        let length = word(12).map_or(0, u64::from).min(cap);
        let mut json = Vec::new();
        file.take(length).read_to_end(&mut json)?;
        return Ok(json);
    }
    let first = head
        .iter()
        .find(|byte| !matches!(byte, b' ' | b'\t' | b'\n' | b'\r'));
    // A head of white space alone may lead to a `{` further on.
    if first.is_some_and(|byte| *byte != b'{') || kept.len() > cap {
        return Ok(Vec::new());
    }
    let mut json = head;
    file.take(cap).read_to_end(&mut json)?;
    Ok(json)
}

/// Writes `bytes` to a new file at `path`, private to its owner. They are not on the disk yet: the file's batch
/// sees to that before it moves the file into its place ([`Batch::settle`]).
fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?
        .write_all(bytes)
}

/// What makes the file at a path durable: [`sync_file`], or a test's stand-in for it.
type Syncs<'a> = dyn Fn(&Path) -> io::Result<()> + Sync + 'a;

/// Makes the file at `path` durable: its bytes and its length are on the disk when this answers.
fn sync_file(path: &Path) -> io::Result<()> {
    File::open(path).and_then(|file| file.sync_all())
}

/// Makes each file of `waiting` durable with `sync`, up to [`SYNCING`] of them at a time, so that they share the
/// disk's commits. This thread syncs too, and alone when no other can be started. Once a file could not be made
/// durable no further one is begun, as none of the batch is kept then. Where in `waiting` the first of the files is
/// that could not be made durable, and why.
fn sync_together(waiting: &[&Waiting], sync: &Syncs<'_>) -> Result<(), (usize, io::Error)> {
    let next = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let failed: Mutex<Option<(usize, io::Error)>> = Mutex::new(None);
    // Each thread takes the next file nobody has taken, until none is left, or one failed.
    let work = || {
        while !stop.load(Ordering::Relaxed) {
            let at = next.fetch_add(1, Ordering::Relaxed);
            let Some(one) = waiting.get(at) else {
                break;
            };
            if let Err(error) = sync(&one.writing) {
                stop.store(true, Ordering::Relaxed);
                let mut failed = failed.lock().unwrap_or_else(PoisonError::into_inner);
                if failed.as_ref().is_none_or(|(first, _)| at < *first) {
                    *failed = Some((at, error));
                }
            }
        }
    };
    thread::scope(|scope| {
        for _ in 1..waiting.len().min(SYNCING) {
            // INTENTIONAL: a thread that cannot be started leaves its share to the others, and to this one.
            let _ = thread::Builder::new()
                .name("store sync".to_owned())
                .spawn_scoped(scope, work);
        }
        work();
    });
    failed
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
        .map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::tests::TestDir;
    use symbios_canvas_protocol::MAX_STORE_BYTES;

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn a_part_of_a_content_is_read_back_from_where_it_is_asked_with_the_wholes_length() {
        let dir = TestDir::new("store-read-part");
        let store = Store::open(&dir.join("store"), 1_000).unwrap();
        let hash = store.put(b"the plan, read back").unwrap();
        let hash = hash.as_str();

        assert_eq!(
            store.read_part(hash, 0, 8).unwrap(),
            (b"the plan".to_vec(), 19)
        );
        assert_eq!(
            store.read_part(hash, 10, 100).unwrap(),
            (b"read back".to_vec(), 19)
        );
        // At its end there is nothing more, and past it nothing to read.
        assert_eq!(store.read_part(hash, 19, 100).unwrap(), (Vec::new(), 19));
        assert_eq!(
            store.read_part(hash, 20, 100).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            store
                .read_part(content_hash(b"never put").as_str(), 0, 8)
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(
            store.read_part("../plan", 0, 8).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn a_content_is_named_by_128_bits_of_its_hash() {
        let hash = content_hash(b"the plan");

        assert_eq!(hash.len(), 32);
        assert!(is_content_hash(&hash));
        assert_eq!(hash, content_hash(b"the plan"));
        assert_ne!(hash, content_hash(b"the plan."));
        for not_a_hash in ["", "../../etc/passwd", &hash.to_uppercase(), &hash[1..]] {
            assert!(!is_content_hash(not_a_hash), "{not_a_hash}");
        }
    }

    #[test]
    fn a_content_is_kept_once_under_its_hash_privately_and_read_back() {
        let dir = TestDir::new("store-put");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();

        let hash = store.put(b"the plan").unwrap();
        let again = store.clone().put(b"the plan").unwrap();

        assert_eq!(hash.as_str(), content_hash(b"the plan"));
        assert_eq!(again, hash);
        assert_eq!(store.get(hash.as_str()).unwrap(), b"the plan");
        assert_eq!(store.held(), 8);
        assert_eq!(fs::read_dir(store.dir()).unwrap().count(), 1);
        assert_eq!(mode(store.dir()), 0o700);
        assert_eq!(mode(&store.dir().join(hash.as_str())), 0o600);
    }

    #[test]
    fn a_put_past_the_cap_is_refused_and_the_count_survives_a_reopen() {
        let dir = TestDir::new("store-cap");
        let store = Store::open(&dir.join("store"), 10).unwrap();
        store.put(b"123456").unwrap();

        let refused = store.put(b"7890ab").unwrap_err();
        let reopened = Store::open(&dir.join("store"), 10).unwrap();

        assert_eq!(refused.code, Code::StoreFull);
        assert!(
            refused.message.contains("holds 6 of its 10"),
            "{}",
            refused.message
        );
        assert_eq!(reopened.held(), 6);
    }

    #[test]
    fn a_batch_writes_beside_the_store_reads_its_own_back_and_is_in_the_store_once_it_settles() {
        let dir = TestDir::new("store-batch");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let old = store.put(b"kept before").unwrap();
        let batch = store.batch();

        let plan = batch.put(b"the plan").unwrap();
        let again = batch.put(b"the plan").unwrap();
        let known = batch.put(b"kept before").unwrap();
        let notes = batch.put(b"the notes").unwrap();
        let in_place = |names: &[String]| names.iter().filter(|name| is_content_hash(name)).count();
        let before = (
            in_place(&files(&store)),
            files(&store).len(),
            store.held(),
            store.get(plan.as_str()).unwrap_err().kind(),
            batch.get(plan.as_str()).unwrap(),
            batch.size(notes.as_str()).unwrap(),
            batch.get(old.as_str()).unwrap(),
        );
        batch.settle().unwrap();

        assert_eq!((again, known), (plan.clone(), old.clone()));
        assert_eq!(
            before,
            (
                1,
                3,
                11,
                io::ErrorKind::NotFound,
                b"the plan".to_vec(),
                9,
                b"kept before".to_vec()
            ),
            "two written beside, the one the store had left as it was, and the batch reads all three"
        );
        let mut names = vec![old.to_string(), plan.to_string(), notes.to_string()];
        names.sort();
        assert_eq!((files(&store), store.held()), (names, 11 + 8 + 9));
        assert_eq!(store.get(notes.as_str()).unwrap(), b"the notes");
        assert_eq!(mode(&store.dir().join(plan.as_str())), 0o600);
        // A batch that kept nothing new settles without a word.
        let idle = store.batch();
        idle.put(b"the plan").unwrap();
        idle.settle().unwrap();
        assert_eq!(store.held(), 11 + 8 + 9);
    }

    #[test]
    fn a_canvas_that_stops_before_a_batch_settles_leaves_no_file_under_a_hash() {
        let dir = TestDir::new("store-batch-stop");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let batch = store.batch();
        let plan = batch.put(b"the plan").unwrap();
        batch.put(b"the notes").unwrap();

        // The canvas stops here: nothing settles the batch, and nothing drops it.
        mem::forget(batch);
        let left = files(&store);
        let reopened = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();

        assert_eq!(left.len(), 2);
        assert!(
            left.iter().all(|name| name.starts_with(WRITING)),
            "{left:?}"
        );
        assert_eq!((files(&reopened), reopened.held()), (Vec::new(), 0));
        assert_eq!(
            reopened.get(plan.as_str()).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn a_batch_moves_no_file_into_place_before_every_file_is_durable_and_none_when_one_cannot_be() {
        let dir = TestDir::new("store-batch-order");
        // Room for the 40 contents of a batch and one of 400 bytes, and for no byte more.
        let store = Store::open(&dir.join("store"), 800).unwrap();
        let batch = store.batch();
        let hashes: Vec<ContentHash> = (0..40)
            .map(|n| batch.put(format!("content {n:02}").as_bytes()).unwrap())
            .collect();
        let (synced, placed_early) = (AtomicUsize::new(0), AtomicUsize::new(0));

        batch
            .settle_syncing(&|path: &Path| {
                // While any file is still being made durable, no content of the batch is under its name.
                let placed = fs::read_dir(path.parent().unwrap())
                    .unwrap()
                    .filter(|entry| {
                        is_content_hash(&entry.as_ref().unwrap().file_name().to_string_lossy())
                    })
                    .count();
                placed_early.fetch_add(placed, Ordering::Relaxed);
                synced.fetch_add(1, Ordering::Relaxed);
                sync_file(path)
            })
            .unwrap();

        assert_eq!((synced.into_inner(), placed_early.into_inner()), (40, 0));
        assert!(hashes.iter().all(|hash| store.get(hash.as_str()).is_ok()));
        assert_eq!((files(&store).len(), store.held()), (40, 400));
        assert_eq!(store.batched(), 0, "settled, its room is the store's own");

        // One file of the next batch cannot be made durable: none of it is moved, all of it is removed.
        let batch = store.batch();
        let more: Vec<ContentHash> = (0..40)
            .map(|n| batch.put(format!("another {n:02}").as_bytes()).unwrap())
            .collect();
        let unlucky = more[17].to_string();
        let refused = batch
            .settle_syncing(&|path: &Path| {
                if path.to_string_lossy().ends_with(&unlucky) {
                    Err(io::Error::other("the disk said no"))
                } else {
                    sync_file(path)
                }
            })
            .unwrap_err();

        assert_eq!(refused.code, Code::Io);
        assert!(
            refused.message.contains(&unlucky) && refused.message.contains("the disk said no"),
            "{}",
            refused.message
        );
        assert_eq!((files(&store).len(), store.held()), (40, 400));
        assert!(more.iter().all(|hash| store.get(hash.as_str()).is_err()));
        // Its room is free again, to the byte: a content that needs all that is left is kept.
        assert_eq!(store.batched(), 0);
        store.put(&[b'x'; 400]).unwrap();
        assert_eq!((store.held(), store.batched()), (800, 0));
    }

    #[test]
    fn a_batch_one_of_whose_files_cannot_be_moved_keeps_the_others_and_gives_all_its_room_back() {
        let dir = TestDir::new("store-batch-move");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let batch = store.batch();
        let one = batch.put(b"one").unwrap();
        let two = batch.put(b"two!").unwrap();
        let three = batch.put(b"three").unwrap();
        // Something that is no file is in the second one's place, and a file cannot be moved onto it.
        fs::create_dir(store.dir().join(two.as_str())).unwrap();
        fs::write(store.dir().join(two.as_str()).join("in the way"), b"x").unwrap();

        let refused = batch.settle().unwrap_err();

        assert_eq!(refused.code, Code::Io);
        assert!(
            refused.message.contains(two.as_str()),
            "{}",
            refused.message
        );
        assert_eq!(store.get(one.as_str()).unwrap(), b"one");
        assert_eq!(store.get(three.as_str()).unwrap(), b"three");
        let mut left = files(&store);
        left.sort();
        let mut expected = vec![one.to_string(), two.to_string(), three.to_string()];
        expected.sort();
        assert_eq!(left, expected, "no file is left beside its place");
        assert_eq!((store.held(), store.batched()), (8, 0));
    }

    #[test]
    fn what_a_batch_wrote_takes_room_until_it_settles_or_is_dropped() {
        let dir = TestDir::new("store-batch-room");
        let store = Store::open(&dir.join("store"), 10).unwrap();
        let batch = store.batch();
        batch.put(b"123456").unwrap();

        let its_own = batch.put(b"7890ab").unwrap_err();
        let another = store.put(b"7890ab").unwrap_err();
        let parted = store
            .put_part(&ContentHash::of(b"7890ab"), 6, 0, b"7890ab")
            .unwrap_err();
        drop(batch);
        let after = store.put(b"7890ab").unwrap();

        for refused in [its_own, another, parted] {
            assert_eq!(refused.code, Code::StoreFull);
            assert!(
                refused.message.contains(
                    "holds 0 of its 10 bytes; contents that calls under way are writing take 6 more"
                ),
                "{}",
                refused.message
            );
        }
        assert_eq!(
            (files(&store), store.held(), store.batched()),
            (vec![after.to_string()], 6, 0),
            "the dropped batch left no file, and its room went to the put after it"
        );

        // A batch that settles gives its room to the store, which holds its contents then, and no byte twice.
        let batch = store.batch();
        batch.put(b"cd").unwrap();
        let written = (store.held(), store.batched());
        batch.settle().unwrap();
        assert_eq!(written, (6, 2));
        assert_eq!((store.held(), store.batched()), (8, 0));
        store.put(b"ef").unwrap();
        assert_eq!(store.put(b"g").unwrap_err().code, Code::StoreFull);
        assert_eq!((store.held(), store.batched()), (10, 0));
    }

    #[test]
    fn two_batches_that_bring_one_content_each_write_a_file_and_settle_to_one_counted_once() {
        let dir = TestDir::new("store-batch-twice");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let (first, second) = (store.batch(), store.batch());

        let one = first.put(b"the plan").unwrap();
        let other = second.put(b"the plan").unwrap();
        let written = files(&store).len();
        first.settle().unwrap();
        second.settle().unwrap();

        assert_eq!((other, written), (one.clone(), 2));
        assert_eq!((files(&store), store.held()), (vec![one.to_string()], 8));
        assert_eq!(store.batched(), 0, "each gave back what it wrote");
        assert_eq!(store.get(one.as_str()).unwrap(), b"the plan");
    }

    #[test]
    fn a_half_written_file_is_cleared_and_a_spoiled_copy_is_never_read_as_good() {
        let dir = TestDir::new("store-spoiled");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let hash = store.put(b"the plan").unwrap();
        let hash = hash.as_str();
        fs::write(store.dir().join(format!("{WRITING}1-x")), b"half").unwrap();
        fs::write(store.dir().join(hash), b"the plan, spoiled").unwrap();
        fs::set_permissions(store.dir(), fs::Permissions::from_mode(0o755)).unwrap();

        let reopened = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();

        assert_eq!(mode(reopened.dir()), 0o700, "made private again");
        assert_eq!(
            fs::read_dir(reopened.dir()).unwrap().count(),
            1,
            "the half file is gone"
        );
        assert_eq!(
            reopened.get(hash).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            reopened.get("../../etc/passwd").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        // A put of the content mends the spoiled copy, and the count follows.
        assert_eq!(reopened.put(b"the plan").unwrap().as_str(), hash);
        assert_eq!(reopened.get(hash).unwrap(), b"the plan");
        assert_eq!(reopened.held(), 8);
    }

    #[test]
    fn a_copy_spoiled_where_it_lies_at_its_length_is_mended_by_a_put() {
        let dir = TestDir::new("store-rot");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let hash = store.put(b"the plan").unwrap();
        fs::write(store.dir().join(hash.as_str()), b"the plaN").unwrap();

        let spoiled = store.get(hash.as_str()).unwrap_err().kind();
        let lacked = store.has(&hash);
        let again = store.put(b"the plan").unwrap();

        assert_eq!(spoiled, io::ErrorKind::InvalidData);
        assert!(!lacked, "a spoiled copy counts as lacking");
        assert_eq!(again, hash);
        assert_eq!(store.get(hash.as_str()).unwrap(), b"the plan");
        assert!(store.has(&hash), "the put mended it");
        assert_eq!(store.held(), 8, "counted once");
    }

    #[test]
    fn the_store_says_which_contents_it_lacks_each_once_in_the_order_asked() {
        let dir = TestDir::new("store-lacking");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let held = store.put(b"the plan").unwrap();
        let (one, two) = (ContentHash::of(b"one"), ContentHash::of(b"two"));
        // A directory under a content's name is no copy of it.
        fs::create_dir(store.dir().join(two.as_str())).unwrap();

        let lacking = store.lacking(&[
            one.clone(),
            held.clone(),
            two.clone(),
            one.clone(),
            held.clone(),
        ]);

        assert_eq!(lacking, [one, two.clone()]);
        assert!(store.has(&held));
        assert!(store.lacking(&[]).is_empty());
        assert_eq!(
            store.get(two.as_str()).unwrap_err().kind(),
            io::ErrorKind::NotFound,
            "nor read as one"
        );
        // The store removes nothing it did not write: a put says where the directory stands in its way.
        let refused = store.put(b"two").unwrap_err();
        assert_eq!(refused.code, Code::Io);
        assert!(
            refused.message.contains(two.as_str()),
            "{}",
            refused.message
        );
    }

    /// The names of the files in the store's directory, sorted.
    fn files(store: &Store) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(store.dir())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_content_put_in_parts_in_order_is_kept_whole_under_its_hash_once_its_last_part_comes() {
        let dir = TestDir::new("store-parts");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let hash = ContentHash::of(b"0123456789");

        let first = store.put_part(&hash, 10, 0, b"01234").unwrap();
        let half_way = (files(&store), store.has(&hash), store.held());
        let last = store.put_part(&hash, 10, 5, b"56789").unwrap();

        assert_eq!((first, last), (5, 10));
        assert_eq!(half_way.0.len(), 1, "{:?}", half_way.0);
        assert!(half_way.0[0].starts_with(WRITING), "{:?}", half_way.0);
        assert_eq!(
            (half_way.1, half_way.2),
            (false, 0),
            "nothing kept until the last part"
        );
        assert_eq!(store.get(hash.as_str()).unwrap(), b"0123456789");
        assert_eq!(
            files(&store),
            [hash.to_string()],
            "the parts' file moved into place"
        );
        assert_eq!(mode(&store.dir().join(hash.as_str())), 0o600);
        assert_eq!((store.held(), store.under_way()), (10, 0));
        // One part may hold the whole.
        let small = ContentHash::of(b"one part");
        assert_eq!(store.put_part(&small, 8, 0, b"one part").unwrap(), 8);
        assert_eq!(store.get(small.as_str()).unwrap(), b"one part");
    }

    #[test]
    fn a_part_out_of_place_is_not_taken_and_the_answer_says_where_to_go_on() {
        let dir = TestDir::new("store-parts-out");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let hash = ContentHash::of(b"0123456789");

        // No put of it is under way: a part past its start starts none.
        let unstarted = store.put_part(&hash, 10, 5, b"56789").unwrap();
        let none = store.under_way();
        store.put_part(&hash, 10, 0, b"012").unwrap();
        let ahead = store.put_part(&hash, 10, 7, b"789").unwrap();
        let again = store.put_part(&hash, 10, 0, b"XYZ").unwrap();
        let on = store.put_part(&hash, 10, 3, b"3456789").unwrap();

        assert_eq!((unstarted, none), (0, 0));
        assert_eq!((ahead, again, on), (3, 3, 10));
        assert_eq!(
            store.get(hash.as_str()).unwrap(),
            b"0123456789",
            "the part that came again was not written over the first"
        );
    }

    #[test]
    fn two_puts_of_one_content_in_parts_converge_on_one_file() {
        let dir = TestDir::new("store-parts-two");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let other = store.clone();
        let hash = ContentHash::of(b"0123456789");

        // Each client sends its next part at the `received` it was last told.
        let a = store.put_part(&hash, 10, 0, b"01234").unwrap();
        let b = other.put_part(&hash, 10, 0, b"01234").unwrap();
        let b = other.put_part(&hash, 10, b, b"56789").unwrap();
        let a = store.put_part(&hash, 10, a, b"56789").unwrap();

        assert_eq!((a, b), (10, 10));
        assert_eq!(store.get(hash.as_str()).unwrap(), b"0123456789");
        assert_eq!(files(&store), [hash.to_string()]);
        assert_eq!((store.held(), store.under_way()), (10, 0));
    }

    #[test]
    fn a_whole_the_store_holds_answers_at_once_and_a_spoiled_copy_is_mended_by_a_put_in_parts() {
        let dir = TestDir::new("store-parts-held");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let hash = store.put(b"the plan").unwrap();

        let at_once = store.put_part(&hash, 8, 0, b"the").unwrap();
        let past_start = store.put_part(&hash, 8, 3, b" plan").unwrap();

        assert_eq!((at_once, past_start, store.under_way()), (8, 8, 0));
        // A copy the disk spoiled at its length is put again, and counted once.
        fs::write(store.dir().join(hash.as_str()), b"the plaN").unwrap();
        assert_eq!(store.put_part(&hash, 8, 0, b"the").unwrap(), 3);
        assert_eq!(store.put_part(&hash, 8, 3, b" plan").unwrap(), 8);
        assert_eq!(store.get(hash.as_str()).unwrap(), b"the plan");
        assert_eq!(store.held(), 8);
    }

    #[test]
    fn parts_that_do_not_make_the_content_of_their_hash_drop_the_put_and_its_file() {
        let dir = TestDir::new("store-parts-wrong");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let hash = ContentHash::of(b"0123456789");
        store.put_part(&hash, 10, 0, b"01234").unwrap();

        let wrong = store.put_part(&hash, 10, 5, b"5678X").unwrap_err();

        assert_eq!(wrong.code, Code::BadContent);
        assert!(
            wrong.message.contains(&format!(
                "{}`, not `{hash}`",
                ContentHash::of(b"012345678X")
            )),
            "{}",
            wrong.message
        );
        assert_eq!((store.under_way(), store.held()), (0, 0));
        assert!(files(&store).is_empty(), "{:?}", files(&store));
        assert!(!store.has(&hash));
        // The put starts again from its first byte.
        assert_eq!(store.put_part(&hash, 10, 5, b"56789").unwrap(), 0);
        assert_eq!(store.put_part(&hash, 10, 0, b"01234").unwrap(), 5);
    }

    #[test]
    fn a_put_in_parts_reserves_its_size_from_its_first_part_and_one_without_room_writes_nothing() {
        let dir = TestDir::new("store-parts-room");
        let store = Store::open(&dir.join("store"), 20).unwrap();
        let big = ContentHash::of(b"fifteen bytes!!");
        store.put_part(&big, 15, 0, b"fifteen").unwrap();

        let whole = store.put(b"six by").unwrap_err();
        let second = store
            .put_part(&ContentHash::of(b"ten bytes!"), 10, 0, b"ten")
            .unwrap_err();
        let written = files(&store);
        let fits = store.put(b"five!").unwrap();
        let ended = store.put_part(&big, 15, 7, b" bytes!!").unwrap();

        for refused in [&whole, &second] {
            assert_eq!(refused.code, Code::StoreFull);
            assert!(
                refused.message.contains(
                    "holds 0 of its 20 bytes, and keeps 15 more for the puts in parts under way"
                ),
                "{}",
                refused.message
            );
        }
        assert_eq!(
            written.len(),
            1,
            "the refused put wrote nothing: {written:?}"
        );
        assert_eq!(fits, ContentHash::of(b"five!"));
        assert_eq!((ended, store.held()), (15, 20));
    }

    #[test]
    fn a_put_in_parts_that_gets_no_part_for_its_idle_time_is_dropped_as_the_next_part_comes() {
        let dir = TestDir::new("store-parts-idle");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let (one, two) = (
            ContentHash::of(b"0123456789"),
            ContentHash::of(b"abcdefghij"),
        );
        let start = Instant::now();
        store.put_part_at(&one, 10, 0, b"01234", start).unwrap();
        let later = start + PART_IDLE - Duration::from_secs(1);
        store.put_part_at(&two, 10, 0, b"abcde", later).unwrap();

        // A part of another put, as long after the first put's last part as a put waits: the first is dropped.
        store
            .put_part_at(&two, 10, 5, b"fghij", start + PART_IDLE)
            .unwrap();
        let left = (store.under_way(), files(&store));
        let again = store
            .put_part_at(&one, 10, 5, b"56789", start + PART_IDLE)
            .unwrap();

        assert_eq!(
            left,
            (0, vec![two.to_string()]),
            "dropped, and its file gone"
        );
        assert_eq!(
            again, 0,
            "its next part starts it again from its first byte"
        );
    }

    #[test]
    fn a_put_in_parts_whose_client_went_away_is_dropped_by_a_whole_put_which_then_has_its_room() {
        let dir = TestDir::new("store-parts-idle-whole");
        let store = Store::open(&dir.join("store"), 20).unwrap();
        let big = ContentHash::of(b"fifteen bytes!!");
        let start = Instant::now();
        store.put_part_at(&big, 15, 0, b"fifteen", start).unwrap();

        // While the put may still get its next part, its room is its own, and the hint says how it frees itself.
        let waiting = store
            .put_at(b"six by", start + PART_IDLE - Duration::from_secs(1))
            .unwrap_err();
        // Once it has waited as long as a put waits, a whole put drops it, as a part would, and takes the room.
        let whole = store.put_at(b"six by", start + PART_IDLE).unwrap();

        assert_eq!(waiting.code, Code::StoreFull);
        assert!(
            waiting.hint.starts_with(
                "a put in parts keeps its room until it ends, and one whose client sent no part for 600 seconds is \
                 dropped at the next put of any kind, which frees its room"
            ),
            "{}",
            waiting.hint
        );
        assert_eq!(whole, ContentHash::of(b"six by"));
        assert_eq!(
            (store.under_way(), files(&store), store.held()),
            (0, vec![whole.to_string()], 6),
            "dropped, and its file gone"
        );
        // A store full of contents alone says only how to clear it.
        let full = store.put(b"fifteen bytes!!").unwrap_err();
        assert!(
            full.hint.starts_with("the store keeps every content"),
            "{}",
            full.hint
        );
    }

    #[test]
    fn a_whole_put_of_a_content_whose_put_in_parts_is_under_way_ends_that_put_and_counts_its_room_once()
     {
        let dir = TestDir::new("store-parts-whole");
        // Room for the content once, not twice.
        let store = Store::open(&dir.join("store"), 15).unwrap();
        let hash = ContentHash::of(b"0123456789");
        store.put_part(&hash, 10, 0, b"01234").unwrap();

        let whole = store.put(b"0123456789").unwrap();
        let left = (store.under_way(), files(&store), store.held());
        // The client of the put in parts goes on where it was, and is told the whole is there.
        let next = store.put_part(&hash, 10, 5, b"56789").unwrap();

        assert_eq!(whole, hash);
        assert_eq!(
            left,
            (0, vec![hash.to_string()], 10),
            "the put in parts ended, its file gone"
        );
        assert_eq!(next, 10);
        assert_eq!(store.get(hash.as_str()).unwrap(), b"0123456789");
        assert_eq!((store.held(), store.under_way()), (10, 0));
    }

    #[test]
    fn two_puts_of_one_hash_that_say_different_sizes_go_side_by_side_and_the_wrong_one_is_dropped_when_idle()
     {
        let dir = TestDir::new("store-parts-sizes");
        let store = Store::open(&dir.join("store"), 25).unwrap();
        let hash = ContentHash::of(b"0123456789");
        let start = Instant::now();

        // A client that gave a wrong size, and then one that gives the content's own.
        let wrong = store.put_part_at(&hash, 12, 0, b"01234", start).unwrap();
        let right = store.put_part_at(&hash, 10, 0, b"01234", start).unwrap();
        let both = (store.under_way(), files(&store).len());
        // Each reserves its size: 22 of the store's 25 bytes.
        let full = store.put_at(b"four", start).unwrap_err();
        let ended = store
            .put_part_at(&hash, 10, right, b"56789", start)
            .unwrap();
        // The wrong one never ends, and is dropped once it got no part for as long as a put waits.
        let kept = store.put_at(b"four", start + PART_IDLE).unwrap();

        assert_eq!((wrong, right, both), (5, 5, (2, 2)));
        assert_eq!(full.code, Code::StoreFull);
        assert!(
            full.message
                .contains("keeps 22 more for the puts in parts under way"),
            "{}",
            full.message
        );
        assert_eq!(ended, 10);
        assert_eq!(store.get(hash.as_str()).unwrap(), b"0123456789");
        let mut held = vec![hash.to_string(), kept.to_string()];
        held.sort();
        assert_eq!((store.under_way(), files(&store)), (0, held));
        assert_eq!(store.held(), 14);
    }

    #[test]
    fn a_half_put_in_parts_is_removed_when_the_canvas_opens_its_store() {
        let dir = TestDir::new("store-parts-start");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let hash = ContentHash::of(b"0123456789");
        store.put_part(&hash, 10, 0, b"01234").unwrap();
        assert_eq!(files(&store).len(), 1);

        let reopened = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();

        assert!(files(&reopened).is_empty(), "{:?}", files(&reopened));
        assert_eq!((reopened.held(), reopened.under_way()), (0, 0));
        assert_eq!(reopened.put_part(&hash, 10, 5, b"56789").unwrap(), 0);
    }

    #[test]
    fn a_part_past_its_caps_or_its_put_is_refused_and_four_puts_at_once_are_the_most() {
        let dir = TestDir::new("store-parts-caps");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let hash = ContentHash::of(b"0123456789");
        let refused = |size: u64, offset: u64, bytes: &[u8]| {
            let failure = store.put_part(&hash, size, offset, bytes).unwrap_err();
            (failure.code, failure.message)
        };

        assert_eq!(refused(0, 0, b"x").0, Code::BadRequest);
        assert_eq!(
            refused(MAX_PARTED_BYTES + 1, 0, b"x"),
            (
                Code::TooLarge,
                format!(
                    "the content holds {} bytes, past the cap of {MAX_PARTED_BYTES}",
                    MAX_PARTED_BYTES + 1
                )
            )
        );
        assert_eq!(refused(10, 0, b"").0, Code::BadRequest);
        assert_eq!(
            refused(10, 8, b"890"),
            (
                Code::BadRequest,
                "the part of 3 bytes at 8 ends past the content's 10 bytes".to_owned()
            )
        );
        assert_eq!(refused(10, u64::MAX, b"x").0, Code::BadRequest);
        let past = vec![0_u8; MAX_CONTENT_BYTES + 1];
        assert_eq!(refused(MAX_PARTED_BYTES, 0, &past).0, Code::TooLarge);
        assert_eq!(store.under_way(), 0, "none of them started a put");
        store.put_part(&hash, 10, 0, b"01234").unwrap();
        // Four under way at once, and a fifth refused before it writes a byte.
        for name in ["a", "b", "c"] {
            store
                .put_part(&ContentHash::of(name.as_bytes()), 2, 0, b"x")
                .unwrap();
        }
        let fifth = store
            .put_part(&ContentHash::of(b"d"), 2, 0, b"x")
            .unwrap_err();
        assert_eq!(fifth.code, Code::TooLarge);
        assert!(fifth.hint.contains("finish one first"), "{}", fifth.hint);
        assert_eq!((store.under_way(), files(&store).len()), (4, 4));
        // One ended, another may start.
        store.put_part(&hash, 10, 5, b"56789").unwrap();
        assert_eq!(
            store.put_part(&ContentHash::of(b"d"), 1, 0, b"d").unwrap(),
            1
        );
    }

    #[test]
    fn the_size_of_a_content_is_read_without_reading_it_and_what_is_no_file_is_not_found() {
        let dir = TestDir::new("store-size");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let hash = store.put(b"the plan").unwrap();
        let folder = ContentHash::of(b"a folder");
        fs::create_dir(store.dir().join(folder.as_str())).unwrap();

        assert_eq!(store.size(hash.as_str()).unwrap(), 8);
        assert_eq!(
            store.size(folder.as_str()).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(
            store
                .size(ContentHash::of(b"never").as_str())
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(
            store.size("../x").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn the_names_in_bytes_are_the_runs_of_exactly_32_lowercase_hexadecimal_digits_wherever_they_stand()
     {
        let [a, b, c, d, e, f, g, h, i] = [b"a", b"b", b"c", b"d", b"e", b"f", b"g", b"h", b"i"]
            .map(|bytes| ContentHash::of(bytes).as_str().to_owned());
        let mut bytes = format!(
            "{a} {{\"hash\": \"{b}\"}} {c}0 0{d} {} {f}{g} ",
            e.to_uppercase()
        )
        .into_bytes();
        bytes.extend([0xff, 0x00]);
        bytes.extend(h.as_bytes());
        bytes.extend([0x00, b' ']);
        bytes.extend(i.as_bytes());
        let mut names = HashSet::new();

        names_in(&bytes, &mut names);

        assert_eq!(names, HashSet::from([a, b, h, i]));
    }

    #[test]
    fn a_content_found_by_a_check_or_put_again_is_kept_through_the_grace_after_the_canvas_starts_again()
     {
        let dir = TestDir::new("store-checked-kept");
        let (checked, put_again) = {
            let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
            (
                store.put(b"checked").unwrap(),
                store.put(b"put again").unwrap(),
            )
        };
        let hour = Duration::from_secs(60 * 60);
        for hash in [&checked, &put_again] {
            File::options()
                .write(true)
                .open(dir.join("store").join(hash.as_str()))
                .unwrap()
                .set_modified(SystemTime::now() - 3 * hour)
                .unwrap();
        }
        // The canvas starts again, and forgets what was used; a client checks one content and puts the other again.
        {
            let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
            assert!(store.has(&checked));
            assert_eq!(store.put(b"put again").unwrap(), put_again);
        }
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();

        let kept = store.collect(&HashSet::new(), hour, (Instant::now(), SystemTime::now()));
        let later = store.collect(
            &HashSet::new(),
            hour,
            (Instant::now(), SystemTime::now() + 2 * hour),
        );

        assert_eq!((kept.contents, later.contents), (0, 2));
    }

    #[test]
    fn the_names_read_a_piece_at_a_time_are_those_of_the_bytes_read_whole_wherever_a_piece_ends() {
        let name = "0123456789abcdef0123456789abcdef";
        let mut bytes = Vec::new();
        // A name that a piece of a MiB ends in, a run too long that runs over the next end, 36 digits before it, and a
        // name at the very end.
        bytes.resize(1024 * 1024 - 10, b' ');
        bytes.extend_from_slice(name.as_bytes());
        bytes.push(b'"');
        bytes.resize(2 * 1024 * 1024 - 36, b'x');
        bytes.extend_from_slice(&[b'a'; 40]);
        bytes.push(b' ');
        bytes.extend_from_slice(b"ffffffffffffffffffffffffffffffff");
        let (mut whole, mut pieces) = (HashSet::new(), HashSet::new());

        names_in(&bytes, &mut whole);
        names_in_reader(bytes.as_slice(), &mut pieces).unwrap();

        assert_eq!(pieces, whole);
        assert_eq!(
            whole,
            HashSet::from([name.to_owned(), "f".repeat(32)]),
            "the run of 40 is too long to be a name"
        );
    }
    #[test]
    fn the_collector_deletes_a_content_nothing_names_that_was_neither_used_nor_written_within_the_grace()
     {
        let dir = TestDir::new("store-collect");
        let store = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let named = store.put(b"named").unwrap();
        let used = store.put(b"used").unwrap();
        let old = store.put(b"old").unwrap();
        fs::write(store.dir().join("notes.txt"), b"not a content").unwrap();
        let hour = Duration::from_secs(60 * 60);
        // Each was put now, which keeps it through the grace whatever its file's age.
        let in_two_hours = (Instant::now(), SystemTime::now() + 2 * hour);
        let names = HashSet::from([named.as_str().to_owned()]);
        assert_eq!(
            store.collect(&names, hour, in_two_hours),
            Collected::default()
        );
        // A canvas started again knows of no use before it: the files' age counts.
        let store = Store::open(store.dir(), MAX_STORE_BYTES).unwrap();
        store.touch([used.as_str()]);
        let now = (Instant::now(), SystemTime::now());

        assert_eq!(store.collect(&names, hour, now), Collected::default());
        let gone = store.collect(&names, hour, in_two_hours);

        assert_eq!(
            gone,
            Collected {
                contents: 1,
                bytes: 3
            }
        );
        assert!(store.has(&named) && store.has(&used) && !store.has(&old));
        assert_eq!(store.holds(), (9, MAX_STORE_BYTES));
        assert!(store.dir().join("notes.txt").is_file());
    }

    #[test]
    fn reading_checking_or_naming_a_content_in_a_revision_being_written_keeps_it_through_the_grace()
    {
        let dir = TestDir::new("store-touched");
        let first = Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap();
        let [read, sized, checked, written, left] = [
            b"read".as_slice(),
            b"sized",
            b"checked",
            b"written",
            b"left",
        ]
        .map(|bytes| first.put(bytes).unwrap());
        let store = Store::open(first.dir(), MAX_STORE_BYTES).unwrap();

        store.get(read.as_str()).unwrap();
        store.size(sized.as_str()).unwrap();
        assert!(store.has(&checked));
        store.touch_named(format!("{{\"items\": [{{\"hash\": \"{written}\"}}]}}").as_bytes());
        let hour = Duration::from_secs(60 * 60);
        let gone = store.collect(
            &HashSet::new(),
            hour,
            (Instant::now(), SystemTime::now() + 2 * hour),
        );

        assert_eq!(gone.contents, 1);
        assert!(!store.has(&left));
        for kept in [read, sized, checked, written] {
            assert!(store.has(&kept), "{kept}");
        }
    }
}
