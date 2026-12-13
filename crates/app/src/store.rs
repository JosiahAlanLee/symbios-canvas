//! The content store: the canvas's own copy of everything its boards show and every content a client put for them,
//! one file per content, named by its hash ([`content_hash`]), in a directory only its owner can open. A board names
//! its contents by hash, so it survives its sources changing or going away, and a content that many items show is
//! kept once.
//!
//! The socket's threads keep what a put brings ([`Store::put`]), and what each part of a put in parts brings
//! ([`Store::put_part`], canvas #60), and say which contents the store lacks ([`Store::lacking`]), so that hashing,
//! reading and writing never hold up a frame; the app reads a content back to show it ([`Store::get`]), once it knows
//! that its length is one its kind may have ([`Store::size`]).
//!
//! One canvas uses a store at a time: it holds the lock on its boards ([`crate::persist::Disk::open`]), which are
//! beside the store in the canvas's data directory, before it opens the store.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bevy::log::warn;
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

/// The store. A clone shares it: the app holds one, and the socket's threads another.
#[derive(Resource, Clone, Debug)]
pub struct Store(Arc<Shared>);

#[derive(Debug)]
struct Shared {
    dir: PathBuf,
    cap: u64,
    /// What the store holds, and the puts in parts under way. Held while a put writes, and while a part is added, so
    /// that two puts never both pass the cap, nor write one content at once, and two clients that put one content in
    /// parts add each part once.
    held: Mutex<Held>,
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
        })))
    }

    /// Keeps `bytes`, and answers the hash that names them. A content the store has already is not written again.
    /// The file is written beside its place, made durable, and only then moved there, so that a canvas or a
    /// machine that stops during a put leaves no half file under a hash.
    ///
    /// The room the puts in parts under way reserve is not the store's to give (canvas #60), with two exceptions: a
    /// put in parts that got no part for [`MAX_PART_IDLE_SECS`] is dropped first, as at every put, and a put in
    /// parts of these very bytes ends with this put, which makes its content, so that its room is this put's and is
    /// not counted twice.
    pub fn put(&self, bytes: &[u8]) -> Result<ContentHash, Failure> {
        self.put_at(bytes, Instant::now())
    }

    /// [`Store::put`], for a put that came at `now`.
    fn put_at(&self, bytes: &[u8], now: Instant) -> Result<ContentHash, Failure> {
        let hash = ContentHash::of(bytes);
        let path = self.0.dir.join(hash.as_str());
        let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        let key = (hash.clone(), size);
        let mut held = self.0.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.drop_idle(now);
        // A copy that is not these bytes, of another length or spoiled where it lies, is written again; and what is
        // no file is not read, as a pipe would keep the put waiting.
        let before = fs::metadata(&path)
            .ok()
            .filter(fs::Metadata::is_file)
            .map(|kept| kept.len());
        if before == Some(size) && fs::read(&path).is_ok_and(|kept| kept == bytes) {
            held.end_parted(&key);
            return Ok(hash);
        }
        let others = held.bytes.saturating_sub(before.unwrap_or(0));
        // The puts in parts under way keep room for their whole sizes, but for the one this put ends.
        let reserved = held
            .reserved()
            .saturating_sub(held.parted.get(&key).map_or(0, |parted| parted.size));
        if others.saturating_add(reserved).saturating_add(size) > self.0.cap {
            return Err(self.full(held.bytes, reserved, size));
        }
        let writing = self
            .0
            .dir
            .join(format!("{WRITING}{}-{hash}", process::id()));
        let written = write_whole(&writing, bytes).and_then(|()| fs::rename(&writing, &path));
        if let Err(error) = written {
            // INTENTIONAL: best effort; a file left is removed at the next start.
            let _ = fs::remove_file(&writing);
            return Err(could_not_keep(&path, &error));
        }
        // In its place now, and counted, whatever follows; the put in parts of it, if one was under way, is done.
        held.bytes = others + size;
        held.end_parted(&key);
        self.sync_dir();
        Ok(hash)
    }

    /// The failure of a put of `size` bytes more than the store has room for, as it holds `bytes` and the puts in
    /// parts under way keep `reserved` more. The room those puts keep frees itself, so the hint names it first.
    fn full(&self, bytes: u64, reserved: u64, size: u64) -> Failure {
        const CLEAR: &str = "the store keeps every content its boards have shown and every content a client put, until \
                             the person clears it while the canvas is stopped; keep less, such as an image scaled down";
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
                "the canvas's store holds {bytes} of its {} bytes{kept}, and this content needs {size} more",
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
            if held
                .bytes
                .saturating_add(held.reserved())
                .saturating_add(size)
                > self.0.cap
            {
                return Err(self.full(held.bytes, held.reserved(), size));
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
    /// is no file under its name, such as a directory, is not found.
    pub fn get(&self, hash: &str) -> io::Result<Vec<u8>> {
        if !is_content_hash(hash) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("`{hash}` is not a content's name"),
            ));
        }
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

    /// The length of the store's file named `hash`, from what the disk says of it, without reading it: so that a
    /// content far longer than its kind may be is refused before it is read. What is no file under its name is not
    /// found, as for [`Store::get`].
    pub fn size(&self, hash: &str) -> io::Result<u64> {
        if !is_content_hash(hash) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("`{hash}` is not a content's name"),
            ));
        }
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
    /// A copy the disk spoiled counts as lacking, so that a client sends the content again, and the put mends it.
    pub fn has(&self, hash: &ContentHash) -> bool {
        open_kept(&self.0.dir.join(hash.as_str()))
            .and_then(ContentHash::of_reader)
            .is_ok_and(|read| read == *hash)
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

/// Writes `bytes` to a new file at `path`, private to its owner, and makes sure they are on the disk.
fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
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
}
