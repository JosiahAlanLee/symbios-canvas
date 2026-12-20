//! Content from the person (canvas #81): what the person hands the agent on the board in front, which the canvas keeps
//! in its store as it comes, without opening it, and tells the board's session of in a `handed` event that names it by
//! its hash. The board itself does not change: the person changes a board's state, never its document, and a content
//! handed over is neither.
//!
//! Two ways lead here. **Ctrl+V** hands over what the clipboard holds ([`pasted`]): the files copied in a file
//! manager, each as a file; else its text; else its picture, the PNG the clipboard gives for it. While a field has
//! the keyboard the text is the field's, typed into it as a paste is, and only what is no text is handed over.
//! **A drop** hands over each file dropped on the window ([`take_drops`]), where the window system tells the window
//! of one: winit 0.30 does so under X11 and not under Wayland, which is why Ctrl+V reads copied files too.
//!
//! The clipboard is read as a Wayland compositor gives it to a client of its data-control protocol
//! ([`Wayland`]), which needs no window and no focus; a compositor without the protocol, and X11, give none, and the
//! window says so. Each read asks for one type and stops at a cap, so that neither a picture is decoded nor a
//! source that never ends is waited for past it.
//!
//! Reading takes as long as the clipboard's owner and the disk take, so each hand-over runs on a thread of its own
//! ([`Handing::start`]) and never holds up a frame: it keeps what it read in the store, hands the outcome back, and
//! wakes the canvas, which records an event for each content kept, in the log of the session whose board was in front
//! as the person pressed ([`Handing::take`]), and says in a line at the window's foot what was handed over, or why
//! nothing was ([`show`]). A stand-in hands over a content the store holds already ([`hand`]), so that no request
//! makes the canvas read a file.
//!
//! A file is any file: its bytes are kept as they are, up to [`MAX_PARTED_BYTES`], put in parts past
//! [`MAX_CONTENT_BYTES`] so that it is never held whole in memory; a folder is refused, and so is what is no file. A
//! text and a picture keep to [`MAX_CONTENT_BYTES`]. The store keeps a content handed over while the session's log
//! keeps its event ([`crate::collect`]), and as long as a board names it.
//!
//! The window's line is the one place where the canvas tells the person of their clipboard, so it also says how a
//! copy out of the canvas went ([`Handing::copied`], canvas #101, [`crate::copied`]).

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read as _, Seek as _};
use std::os::unix::ffi::OsStringExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use bevy::log::warn;
use bevy::prelude::{
    DetectChangesMut as _, Entity, MessageReader, MessageWriter, Query, Res, ResMut, Resource, With,
};
use bevy::window::FileDragAndDrop;
use bevy_egui::input::EguiInputEvent;
use bevy_egui::{EguiContext, PrimaryEguiContext, egui};
use symbios_canvas_protocol::{
    Code, ContentHash, Failure, HandedHow, HandedWhat, Id, MAX_CONTENT_BYTES, MAX_PARTED_BYTES,
    MAX_STATE_TEXT_BYTES,
};

use crate::boards::{Boards, Source};
use crate::control::Waker;
use crate::controls::Place;
use crate::events::{EventLog, Happened};
use crate::store::Store;
use crate::tabs::Tabs;

/// The most files one drop or one paste hands over: the rest are named as not taken.
pub const MOST_FILES: usize = 64;

/// The most bytes of the clipboard's list of copied files that is read: more than [`MOST_FILES`] paths take.
const MOST_LIST_BYTES: u64 = 1024 * 1024;

/// The bytes of a file put into the store in one part, one past [`MAX_CONTENT_BYTES`].
const PART: usize = 8 * 1024 * 1024;

/// How long the window's line of a hand-over stays.
const SHOWN_FOR: Duration = Duration::from_secs(8);

/// How long the line stays when it says why something was not handed over, which takes longer to read.
const REFUSAL_SHOWN_FOR: Duration = Duration::from_secs(15);

/// How long the line stays when it says that the words the person marked were copied (canvas #101), which is read
/// at a glance.
const COPY_SHOWN_FOR: Duration = Duration::from_secs(3);

/// The most hand-overs read at once: a further one is refused in a sentence, so that a key pressed again and again
/// starts no more threads, and reads nothing over again.
pub const MOST_UNDER_WAY: usize = 4;

/// The most bytes the files of one hand-over hold together: a file that would take it past them is refused, so that
/// one press cannot fill the store.
pub const MOST_HANDED_BYTES: u64 = 1024 * 1024 * 1024;

/// How long a read of the clipboard waits for the clipboard's owner to give what it offers.
const CLIPBOARD_WAIT: Duration = Duration::from_secs(20);

/// The most reads of a clipboard that wait for an owner at once, those an owner never ended among them, each a
/// thread at rest ([`read_within`]).
const MOST_READS_WAITING: usize = 8;

/// How many reads of a clipboard wait for an owner now ([`read_within`]).
static READS_WAITING: AtomicUsize = AtomicUsize::new(0);

/// The window's line while a hand-over is read, which a large file or a slow clipboard takes a while for.
const READING: &str = "Reading what you hand over ...";

/// How many of the contents of one hand-over the window's line names; the rest are counted.
const MOST_NAMED: usize = 3;

/// How many characters of a file's name the window's line shows.
const MOST_NAME_SHOWN: usize = 48;

/// How a PNG file begins.
const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// The type under which a clipboard offers the files copied in a file manager, a line each (RFC 2483).
const URI_LIST: &str = "text/uri-list";

/// The type under which a clipboard offers a picture as a PNG file.
const IMAGE_PNG: &str = "image/png";

/// The types under which a clipboard offers plain text, the ones known to be UTF-8 first.
const TEXT_TYPES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
    "TEXT",
];

/// A content kept in the store for a hand-over, as its event names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    /// What it is.
    pub what: HandedWhat,
    /// A file's name, without its directory.
    pub name: Option<String>,
    /// Its length in bytes.
    pub size: u64,
    /// Its hash.
    pub hash: ContentHash,
}

/// What one hand-over came to, as its thread hands it back: for the board that was in front as the person pressed.
#[derive(Debug, PartialEq, Eq)]
struct Done {
    session: Id,
    board: Id,
    /// The item the pointer was over.
    item: Option<Id>,
    how: HandedHow,
    /// The field that had the keyboard as the person pressed, which takes a text itself.
    field: Option<egui::Id>,
    /// The contents kept, in the person's order.
    kept: Vec<Kept>,
    /// Why each content that was not kept was not, in a sentence that names it.
    refused: Vec<String>,
    /// The clipboard's text, for `field` to take as a paste.
    typed: Option<String>,
}

impl Done {
    /// Nothing read yet, for the session's board.
    fn new(
        (session, board): (&Id, &Id),
        item: Option<Id>,
        how: HandedHow,
        field: Option<egui::Id>,
    ) -> Self {
        Self {
            session: session.clone(),
            board: board.clone(),
            item,
            how,
            field,
            kept: Vec::new(),
            refused: Vec::new(),
            typed: None,
        }
    }
}

/// What a thread is asked to read.
enum Ask {
    /// The clipboard; `field` says that a field has the keyboard, which takes a text itself.
    Clipboard { field: bool },
    /// Files, by their paths.
    Files(Vec<PathBuf>),
}

/// The line the window shows of the last hand-over.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Notice {
    words: String,
    /// When it goes.
    until: Instant,
}

/// The person's hand-overs under way and the line the window shows of the last one: the canvas's, with a window.
#[derive(Resource)]
pub struct Handing {
    store: Store,
    waker: Waker,
    /// What the threads handed back and no frame took yet; locked by the frame alone, as a resource is shared.
    done: Mutex<mpsc::Receiver<Done>>,
    /// The threads' end of `done`, a clone for each.
    hand_back: mpsc::Sender<Done>,
    /// How many threads have not handed back yet, [`MOST_UNDER_WAY`] at most.
    under_way: usize,
    /// How many of them the window's line says are being read: all but a paste with a field at the keyboard, which
    /// as a rule types a text and is done at once.
    reading: usize,
    notice: Option<Notice>,
    /// Tells the thread that wakes the canvas when the line goes ([`line_thread`]) of when that is; none until the
    /// first line.
    line_goes: Option<mpsc::Sender<Instant>>,
}

impl Handing {
    /// None under way, keeping what comes in `store` and waking the canvas with `waker`.
    pub fn new(store: Store, waker: Waker) -> Self {
        let (hand_back, done) = mpsc::channel();
        Self {
            store,
            waker,
            done: Mutex::new(done),
            hand_back,
            under_way: 0,
            reading: 0,
            notice: None,
            line_goes: None,
        }
    }

    /// Hands over what the clipboard holds, for the session's board, with the pointer over `item`: read on a thread
    /// of its own. `field` is the field that has the keyboard, which takes the clipboard's text itself.
    pub fn paste(&mut self, session: &Id, board: &Id, item: Option<Id>, field: Option<egui::Id>) {
        self.start(
            Done::new((session, board), item, HandedHow::Paste, field),
            Ask::Clipboard {
                field: field.is_some(),
            },
        );
    }

    /// Hands over the files at `paths`, dropped on the window, for the session's board.
    pub fn drop_files(&mut self, session: &Id, board: &Id, paths: Vec<PathBuf>) {
        self.start(
            Done::new((session, board), None, HandedHow::Drop, None),
            Ask::Files(paths),
        );
    }

    /// Says `words` in the window's line, as why nothing is handed over.
    pub fn refuse(&mut self, words: impl Into<String>) {
        self.say(
            format!("Not handed over: {}", words.into()),
            REFUSAL_SHOWN_FOR,
        );
    }

    /// Says in the window's line how a copy of the person's went (canvas #101, [`crate::copied`]): how many
    /// characters the clipboard holds of the words they marked, or why it holds none of them. The canvas is woken
    /// for the frame that shows the line.
    pub fn copied(&mut self, outcome: Result<usize, String>) {
        match outcome {
            Ok(1) => self.say("Copied 1 character".to_owned(), COPY_SHOWN_FOR),
            Ok(characters) => self.say(format!("Copied {characters} characters"), COPY_SHOWN_FOR),
            Err(why) => self.say(format!("Not copied: {why}"), REFUSAL_SHOWN_FOR),
        }
        self.waker.wake();
    }

    /// Starts the thread that reads what `ask` names into `done`, keeps it in the store, hands the outcome back and
    /// wakes the canvas. With [`MOST_UNDER_WAY`] read already it starts none, and one that cannot start says so, each
    /// in the window's line.
    fn start(&mut self, mut done: Done, ask: Ask) {
        if self.under_way >= MOST_UNDER_WAY {
            return self.refuse(format!(
                "{MOST_UNDER_WAY} hand-overs are still being read: wait for one of them"
            ));
        }
        let quiet = done.field.is_some();
        let (store, waker, hand_back) = (
            self.store.clone(),
            self.waker.clone(),
            self.hand_back.clone(),
        );
        let started = thread::Builder::new()
            .name("handing".into())
            .spawn(move || {
                match ask {
                    Ask::Clipboard { field } => read_clipboard(&Wayland, &store, field, &mut done),
                    Ask::Files(paths) => keep_files(&store, &paths, &mut done),
                }
                // INTENTIONAL: a canvas that has ended takes no more.
                let _ = hand_back.send(done);
                waker.wake();
            });
        match started {
            Ok(_) => {
                self.under_way += 1;
                if !quiet {
                    self.reading += 1;
                    // The line says that this one is read, in place of what it said of the last.
                    self.notice = None;
                }
            }
            Err(error) => self.refuse(format!("the canvas could not start reading it: {error}")),
        }
    }

    /// Takes what the threads handed back since the last frame: each content kept is a `handed` event by the person
    /// in the log of its session, when its board is still there, and the window's line says what was handed over and
    /// what was not, of all of them together. Answers the texts fields take as a paste, each with its field.
    pub fn take(&mut self, boards: &Boards, events: &mut EventLog) -> Vec<(egui::Id, String)> {
        let mut typed = Vec::new();
        let handed_back: Vec<Done> = self
            .done
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .try_iter()
            .collect();
        let (mut kept, mut refused) = (Vec::new(), Vec::new());
        for mut done in handed_back {
            self.under_way = self.under_way.saturating_sub(1);
            if done.field.is_none() {
                self.reading = self.reading.saturating_sub(1);
            }
            if let (Some(field), Some(text)) = (done.field, done.typed.take()) {
                typed.push((field, text));
            }
            refused.append(&mut done.refused);
            if done.kept.is_empty() {
                continue;
            }
            if boards.find(&done.session, &done.board).is_none() {
                refused.push(format!(
                    "the board {} / {} is no longer there",
                    done.session, done.board
                ));
                continue;
            }
            for one in done.kept {
                record(
                    Source::Person,
                    (&done.session, &done.board),
                    one.clone(),
                    done.item.clone(),
                    done.how,
                    events,
                );
                kept.push(one);
            }
        }
        if !(kept.is_empty() && refused.is_empty()) {
            let (words, refusal) = notice_of(&kept, &refused);
            self.say(
                words,
                if refusal {
                    REFUSAL_SHOWN_FOR
                } else {
                    SHOWN_FOR
                },
            );
        }
        typed
    }

    /// The window's line now: what was last handed over, or why nothing was, while that stays; else that a
    /// hand-over is being read, while one is.
    pub fn notice(&self, now: Instant) -> Option<&str> {
        self.notice
            .as_ref()
            .filter(|notice| now < notice.until)
            .map(|notice| notice.words.as_str())
            .or((self.reading > 0).then_some(READING))
    }

    /// Says in the window's line that a text of the clipboard was not typed, as the field it was for no longer had
    /// the keyboard when the clipboard gave it.
    fn not_typed(&mut self) {
        self.say(
            "Not pasted: the field lost the keyboard before the clipboard answered".to_owned(),
            REFUSAL_SHOWN_FOR,
        );
    }

    /// Shows `words` in the window's line from now, for as long as `stays`, and has the canvas woken when the line
    /// goes, so that a canvas at rest draws the frame without it.
    fn say(&mut self, words: String, stays: Duration) {
        let until = Instant::now() + stays;
        self.notice = Some(Notice { words, until });
        // A moment after it goes, so that the frame drawn then is one without it.
        let goes = until + Duration::from_millis(50);
        if self
            .line_goes
            .as_ref()
            .is_none_or(|told| told.send(goes).is_err())
        {
            // Without the thread the line stays until the next frame that anything else asks for.
            self.line_goes = line_thread(self.waker.clone(), goes);
        }
    }
}

/// Starts the thread that wakes the canvas with `waker` when the window's line goes, at `first`, and answers the way
/// to tell it of each later line: it waits for the newest it was told of, which is the one that shows, and rests
/// until the next. None when no thread starts. It ends with the canvas, as its teller goes.
fn line_thread(waker: Waker, first: Instant) -> Option<mpsc::Sender<Instant>> {
    let (tell, told) = mpsc::channel::<Instant>();
    tell.send(first).ok()?;
    thread::Builder::new()
        .name("handing-line".into())
        .spawn(move || {
            while let Ok(mut goes) = told.recv() {
                loop {
                    match told.recv_timeout(goes.saturating_duration_since(Instant::now())) {
                        Ok(later) => goes = later,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            waker.wake();
                            break;
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
        })
        .ok()?;
    Some(tell)
}

/// Records the `handed` event of `kept` on the session's board, set off by `by`, the person or the stand-in, and
/// answers its number.
fn record(
    by: Source,
    (session, board): (&Id, &Id),
    kept: Kept,
    item: Option<Id>,
    how: HandedHow,
    events: &mut EventLog,
) -> u64 {
    events.append(
        session,
        board,
        by,
        Happened::Handed {
            how,
            what: kept.what,
            name: kept.name,
            item,
            size: kept.size,
            hash: kept.hash,
        },
    )
}

/// Hands over, in the person's place, the content `hash` that the store holds already, as `what` and with a file's
/// `name`, with the pointer over `item` (the stand-in's `hand` step): a `handed` event by the stand-in on the
/// session's board, a text and a picture as a paste and a file as a drop. A content the store lacks is refused.
pub fn hand(
    (session, board): (&Id, &Id),
    (hash, what, name): (&ContentHash, HandedWhat, Option<&str>),
    item: Option<&Id>,
    store: &Store,
    events: &mut EventLog,
) -> Result<u64, Failure> {
    let size = store.size(hash.as_str()).map_err(|error| {
        Failure::new(
            Code::NoSuchContent,
            format!("the canvas's store holds no content {hash} to hand over: {error}"),
            "put it first, with `canvas content put`, and hand over the hash that answers",
        )
    })?;
    let how = match what {
        HandedWhat::Text | HandedWhat::Image => HandedHow::Paste,
        HandedWhat::File => HandedHow::Drop,
    };
    Ok(record(
        Source::StandIn,
        (session, board),
        Kept {
            what,
            name: name.map(str::to_owned),
            size,
            hash: hash.clone(),
        },
        item.cloned(),
        how,
        events,
    ))
}

/// The window's line for hand-overs that kept `kept` and did not keep what `refused` names, and whether it says a
/// refusal, which stays longer. Several contents are counted and the first [`MOST_NAMED`] named.
fn notice_of(kept: &[Kept], refused: &[String]) -> (String, bool) {
    let mut words = match kept {
        [] => String::new(),
        [one] => format!(
            "Handed to the agent: {}, {}",
            called(one),
            size_words(one.size)
        ),
        many => {
            let kind = if many.iter().all(|kept| kept.what == HandedWhat::File) {
                "files"
            } else {
                "contents"
            };
            let mut named: Vec<String> = many.iter().take(MOST_NAMED).map(called).collect();
            let last = match many.len() - named.len() {
                0 => named.pop().unwrap_or_default(),
                rest => format!("{rest} more"),
            };
            format!(
                "Handed to the agent: {} {kind}, {}: {} and {last}",
                many.len(),
                size_words(many.iter().map(|kept| kept.size).sum()),
                named.join(", ")
            )
        }
    };
    if let Some(first) = refused.first() {
        if !words.is_empty() {
            words.push_str(". ");
        }
        words.push_str("Not handed over: ");
        words.push_str(first);
        if refused.len() > 1 {
            words.push_str(&format!(", and {} more", refused.len() - 1));
        }
    }
    (words, !refused.is_empty())
}

/// What the window's line calls `kept`: a file by its name ([`shown_name`]), a text and a picture as what they are.
fn called(kept: &Kept) -> String {
    match (kept.what, &kept.name) {
        (_, Some(name)) => shown_name(name),
        (HandedWhat::Text, None) => "text".to_owned(),
        (HandedWhat::Image, None) => "a picture".to_owned(),
        (HandedWhat::File, None) => "a file".to_owned(),
    }
}

/// A file's `name` as the window's line shows it: its first [`MOST_NAME_SHOWN`] characters, with `?` for a control
/// character, as a line end, and for a character that turns the direction of reading, so that the line reads as the
/// name is written and a name cannot pass for another.
fn shown_name(name: &str) -> String {
    let turns = |c: char| {
        matches!(
            c,
            '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        )
    };
    let mut shown: String = name
        .chars()
        .take(MOST_NAME_SHOWN)
        .map(|c| if c.is_control() || turns(c) { '?' } else { c })
        .collect();
    if name.chars().nth(MOST_NAME_SHOWN).is_some() {
        shown.push('\u{2026}');
    }
    shown
}

/// `bytes` as a person reads a file's size: in bytes below a thousand, then in kB, MB and GB with one decimal.
fn size_words(bytes: u64) -> String {
    const UNITS: [&str; 3] = ["kB", "MB", "GB"];
    if bytes < 1_000 {
        return format!("{bytes} bytes");
    }
    // A size is far below 2^52, so the conversion is exact enough for one decimal.
    let mut size = bytes as f64 / 1_000.0;
    let mut unit = 0;
    while size >= 999.95 && unit + 1 < UNITS.len() {
        size /= 1_000.0;
        unit += 1;
    }
    format!("{size:.1} {}", UNITS[unit])
}

/// The clipboard, as a paste reads it.
trait Clipboard {
    /// The types it offers now, in its order; none when it is empty.
    fn types(&self) -> Result<Vec<String>, String>;

    /// What it gives as `mime`: its first `most` bytes and one more when it holds more, so that the reader tells.
    fn read(&self, mime: &str, most: u64) -> Result<Vec<u8>, String>;
}

/// The clipboard of the Wayland session, read through the compositor's data-control protocol, on a connection of its
/// own for each read: it needs neither the window nor its focus.
struct Wayland;

impl Clipboard for Wayland {
    fn types(&self) -> Result<Vec<String>, String> {
        use wl_clipboard_rs::paste::{ClipboardType, Error, Seat, get_mime_types_ordered};
        match get_mime_types_ordered(ClipboardType::Regular, Seat::Unspecified) {
            Ok(types) => Ok(types),
            Err(Error::ClipboardEmpty | Error::NoSeats) => Ok(Vec::new()),
            Err(error) => Err(format!(
                "the clipboard cannot be read here, as Ctrl+V needs a Wayland compositor with the data-control \
                 protocol: {error}"
            )),
        }
    }

    fn read(&self, mime: &str, most: u64) -> Result<Vec<u8>, String> {
        use wl_clipboard_rs::paste::{ClipboardType, MimeType, Seat, get_contents};
        let (pipe, _) = get_contents(
            ClipboardType::Regular,
            Seat::Unspecified,
            MimeType::Specific(mime),
        )
        .map_err(|error| format!("the clipboard gave nothing as {mime}: {error}"))?;
        read_within(pipe, most, CLIPBOARD_WAIT)
            .map_err(|why| format!("the clipboard's {mime} {why}"))
    }
}

/// Reads the first `most` bytes of `source` and one more, waiting at most `wait` for them: on a thread of its own,
/// as a read of a pipe has no time limit, and a clipboard's owner that hangs never ends its pipe. A read that took
/// past its time is left to its thread, which ends when the source does; with [`MOST_READS_WAITING`] waiting, no
/// further one starts. A failure says, after what was read, why it gave nothing.
fn read_within(
    source: impl io::Read + Send + 'static,
    most: u64,
    wait: Duration,
) -> Result<Vec<u8>, String> {
    if READS_WAITING.fetch_add(1, Ordering::SeqCst) >= MOST_READS_WAITING {
        READS_WAITING.fetch_sub(1, Ordering::SeqCst);
        return Err(
            "was not read, as earlier reads still wait for the clipboard's owner: copy it again"
                .to_owned(),
        );
    }
    let (give, given) = mpsc::channel();
    let started = thread::Builder::new()
        .name("handing-read".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            let read = source
                .take(most.saturating_add(1))
                .read_to_end(&mut bytes)
                .map(|_| bytes);
            READS_WAITING.fetch_sub(1, Ordering::SeqCst);
            // INTENTIONAL: the hand-over waits no longer for a read that took past its time.
            let _ = give.send(read);
        });
    if let Err(error) = started {
        READS_WAITING.fetch_sub(1, Ordering::SeqCst);
        return Err(format!(
            "could not be read, as no thread started for it: {error}"
        ));
    }
    match given.recv_timeout(wait) {
        Ok(Ok(bytes)) => Ok(bytes),
        Ok(Err(error)) => Err(format!("could not be read: {error}")),
        Err(_) => Err(format!(
            "was not given within {} seconds, as its owner does not answer",
            wait.as_secs()
        )),
    }
}

/// Reads what `clipboard` holds into `done`: the files it lists, each kept as a file; else its text, kept, or with
/// `field` given to the field that has the keyboard; else its picture, kept as the PNG it gives. With `field` a text
/// comes before the files, as a field takes what a clipboard offers as text. What it holds of no such type, and what
/// cannot be read or kept, is refused in a sentence.
fn read_clipboard(clipboard: &dyn Clipboard, store: &Store, field: bool, done: &mut Done) {
    let types = match clipboard.types() {
        Ok(types) => types,
        Err(why) => return done.refused.push(why),
    };
    let offers = |mime: &str| types.iter().any(|offered| offered == mime);
    let text = TEXT_TYPES.into_iter().find(|mime| offers(mime));
    if let Some(mime) = text.filter(|_| field) {
        // A field takes no more than a value of a board's state holds, so no more is read for it.
        match clipboard.read(mime, MAX_STATE_TEXT_BYTES as u64) {
            Ok(mut bytes) => {
                bytes.truncate(MAX_STATE_TEXT_BYTES);
                let text = String::from_utf8_lossy(&bytes);
                done.typed = Some(text.trim_end_matches('\u{fffd}').to_owned());
            }
            Err(why) => done.refused.push(why),
        }
        return;
    }
    if offers(URI_LIST) {
        match clipboard.read(URI_LIST, MOST_LIST_BYTES) {
            Ok(list) => {
                let paths = files_listed(&list);
                if !paths.is_empty() {
                    return keep_files(store, &paths, done);
                }
            }
            Err(why) => return done.refused.push(why),
        }
    }
    let kept = if let Some(mime) = text {
        clipboard
            .read(mime, MAX_CONTENT_BYTES as u64)
            .and_then(|bytes| keep_text(store, &bytes))
    } else if offers(IMAGE_PNG) {
        clipboard
            .read(IMAGE_PNG, MAX_CONTENT_BYTES as u64)
            .and_then(|bytes| keep_picture(store, &bytes))
    } else if types.is_empty() {
        Err("the clipboard is empty".to_owned())
    } else {
        let mut offered = types.iter().take(4).cloned().collect::<Vec<_>>().join(", ");
        if types.len() > 4 {
            offered.push_str(", ...");
        }
        Err(format!(
            "the clipboard holds no text, no PNG picture and no copied file; it offers {offered}"
        ))
    };
    match kept {
        Ok(kept) => done.kept.push(kept),
        Err(why) => done.refused.push(why),
    }
}

/// Keeps the clipboard's text `bytes` in the store, as UTF-8, bytes that are none replaced.
fn keep_text(store: &Store, bytes: &[u8]) -> Result<Kept, String> {
    if bytes.is_empty() {
        return Err("the clipboard's text is empty".to_owned());
    }
    if bytes.len() > MAX_CONTENT_BYTES {
        return Err(format!(
            "the clipboard's text holds more than {MAX_CONTENT_BYTES} bytes: save it to a file, and hand the file \
             over"
        ));
    }
    // Each byte that is no UTF-8 becomes three, so what is kept is measured as well.
    let text = String::from_utf8_lossy(bytes);
    if text.len() > MAX_CONTENT_BYTES {
        return Err(format!(
            "the clipboard's text holds more than {MAX_CONTENT_BYTES} bytes as UTF-8: save it to a file, and hand \
             the file over"
        ));
    }
    keep(store, text.as_bytes(), HandedWhat::Text, None)
}

/// Keeps the clipboard's picture `bytes`, a PNG file by how it begins, in the store, as it is.
fn keep_picture(store: &Store, bytes: &[u8]) -> Result<Kept, String> {
    if !bytes.starts_with(&PNG) {
        return Err("the clipboard's picture is no PNG file".to_owned());
    }
    if bytes.len() > MAX_CONTENT_BYTES {
        return Err(format!(
            "the clipboard's picture holds more than {MAX_CONTENT_BYTES} bytes: save it to a file, and hand the file \
             over"
        ));
    }
    keep(store, bytes, HandedWhat::Image, None)
}

/// Keeps `bytes` in the store whole, at most [`MAX_CONTENT_BYTES`] of them, as a content handed over as `what`.
fn keep(
    store: &Store,
    bytes: &[u8],
    what: HandedWhat,
    name: Option<String>,
) -> Result<Kept, String> {
    if bytes.len() > MAX_CONTENT_BYTES {
        return Err(format!(
            "it holds more than the {MAX_CONTENT_BYTES} bytes kept in one piece"
        ));
    }
    let hash = store.put(bytes).map_err(|failure| failure.message)?;
    Ok(Kept {
        what,
        name,
        size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        hash,
    })
}

/// The paths of the files a clipboard's list of copied files names: of each line that is a `file:` URI, its path
/// with what is written as `%` and two hexadecimal digits read as the byte. A comment and any other URI are passed
/// over.
fn files_listed(list: &[u8]) -> Vec<PathBuf> {
    list.split(|byte| matches!(byte, b'\n' | b'\r'))
        .filter_map(|line| line.strip_prefix(b"file://"))
        .filter_map(|rest| {
            // What stands before the path's first slash is a host: none, or this machine.
            let path = &rest[rest.iter().position(|byte| *byte == b'/')?..];
            let mut bytes = Vec::with_capacity(path.len());
            let mut at = 0;
            while at < path.len() {
                let hex = |index: usize| {
                    path.get(index)
                        .and_then(|digit| char::from(*digit).to_digit(16))
                };
                match (path[at], hex(at + 1), hex(at + 2)) {
                    (b'%', Some(high), Some(low)) => {
                        // Two hexadecimal digits make at most 255.
                        bytes.push(u8::try_from(high * 16 + low).unwrap_or(b'?'));
                        at += 3;
                    }
                    (byte, ..) => {
                        bytes.push(byte);
                        at += 1;
                    }
                }
            }
            Some(PathBuf::from(OsString::from_vec(bytes)))
        })
        .collect()
}

/// Keeps each file at `paths` in the store, into `done`, in their order; one that is not kept is refused in a
/// sentence that names it, and so is every file past [`MOST_FILES`], and each that would take the files kept past
/// [`MOST_HANDED_BYTES`] together.
fn keep_files(store: &Store, paths: &[PathBuf], done: &mut Done) {
    keep_files_within(store, paths, MOST_HANDED_BYTES, done);
}

/// [`keep_files`], for a hand-over whose files may hold `room` bytes together.
fn keep_files_within(store: &Store, paths: &[PathBuf], mut room: u64, done: &mut Done) {
    for path in paths.iter().take(MOST_FILES) {
        match keep_file(store, path, room) {
            Ok(kept) => {
                room = room.saturating_sub(kept.size);
                done.kept.push(kept);
            }
            Err(why) => done.refused.push(why),
        }
    }
    if paths.len() > MOST_FILES {
        done.refused.push(format!(
            "{} of the {} files, as at most {MOST_FILES} are taken at once",
            paths.len() - MOST_FILES,
            paths.len()
        ));
    }
}

/// Keeps the file at `path` in the store, its bytes as they are, under its name without its directory: whole when it
/// holds at most [`MAX_CONTENT_BYTES`], and in parts past that, hashed first, so that it is never held whole in
/// memory. A folder, what is no file, an empty file, a file past [`MAX_PARTED_BYTES`] or past `room`, what its
/// hand-over may still take, one that cannot be read, and one that changes as it is read, are refused.
fn keep_file(store: &Store, path: &Path, room: u64) -> Result<Kept, String> {
    let name = path.file_name().map_or_else(
        || path.to_string_lossy().into_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    // As the window's line names it.
    let shown = shown_name(&name);
    let unread = |error: io::Error| format!("{shown} could not be read: {error}");
    let too_large = |size: u64| {
        if size > MAX_PARTED_BYTES {
            Some(format!(
                "{shown} holds {}, past the {} a content may hold",
                size_words(size),
                size_words(MAX_PARTED_BYTES)
            ))
        } else if size > room {
            Some(format!(
                "{shown} holds {}, and the files of one hand-over hold at most {} together",
                size_words(size),
                size_words(MOST_HANDED_BYTES)
            ))
        } else {
            None
        }
    };
    let found = fs::metadata(path).map_err(unread)?;
    if found.is_dir() {
        return Err(format!(
            "{shown} is a folder, which is not taken: hand its files over"
        ));
    }
    if !found.is_file() {
        return Err(format!("{shown} is no file"));
    }
    if let Some(why) = too_large(found.len()) {
        return Err(why);
    }
    let mut file = File::open(path).map_err(unread)?;
    if found.len() <= MAX_CONTENT_BYTES as u64 {
        if let Some(kept) = keep_whole(store, &mut file, &name, &shown)? {
            return Ok(kept);
        }
        // It grew past one part as it was read: it goes in parts, from its start.
        file.rewind().map_err(unread)?;
    }
    // No further than one byte past the cap, whatever the file says of its length: one that grows, or that gives
    // more than it says, is refused below and never read on.
    let hash = ContentHash::of_reader((&mut file).take(MAX_PARTED_BYTES + 1)).map_err(unread)?;
    let size = file.stream_position().map_err(unread)?;
    if let Some(why) = too_large(size) {
        return Err(why);
    }
    if size <= MAX_CONTENT_BYTES as u64 {
        // It shrank to within one part since it was measured: whole after all, if it holds still now.
        file.rewind().map_err(unread)?;
        return keep_whole(store, &mut file, &name, &shown)?
            .ok_or_else(|| format!("{shown} changed as it was read"));
    }
    let mut part = vec![0; PART];
    let mut at = 0;
    // Each part takes the put forward, but where the store dropped it and it starts again: a few times at most.
    let mut parts_left = size / PART as u64 + 8;
    while at < size {
        if parts_left == 0 {
            return Err(format!(
                "{shown} was not kept: its put in the store was lost"
            ));
        }
        parts_left -= 1;
        file.seek(io::SeekFrom::Start(at)).map_err(unread)?;
        let most = usize::try_from(size - at).map_or(PART, |left| left.min(PART));
        let mut read = 0;
        while read < most {
            match file.read(&mut part[read..most]) {
                Ok(0) => break,
                Ok(more) => read += more,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(unread(error)),
            }
        }
        if read == 0 {
            return Err(format!("{shown} changed as it was read"));
        }
        // Where the store holds the content to: past this part, or where a put of it by another stands.
        at = store
            .put_part(&hash, size, at, &part[..read])
            .map_err(|failure| format!("{shown} was not kept: {}", failure.message))?;
    }
    Ok(Kept {
        what: HandedWhat::File,
        name: Some(name),
        size,
        hash,
    })
}

/// Keeps what `file` holds from where it stands, as the file `name`, when that is at most [`MAX_CONTENT_BYTES`]:
/// read whole, and no further than one byte past them. None for a file that holds more, which goes in parts; an
/// empty file is refused, as there is nothing in it to hand over, under the name `shown`.
fn keep_whole(
    store: &Store,
    file: &mut File,
    name: &str,
    shown: &str,
) -> Result<Option<Kept>, String> {
    let mut bytes = Vec::new();
    file.take(MAX_CONTENT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{shown} could not be read: {error}"))?;
    if bytes.is_empty() {
        return Err(format!("{shown} is empty"));
    }
    if bytes.len() > MAX_CONTENT_BYTES {
        return Ok(None);
    }
    keep(store, &bytes, HandedWhat::File, Some(name.to_owned()))
        .map(Some)
        .map_err(|why| format!("{shown} was not kept: {why}"))
}

/// Whether Ctrl+V was pressed in the pass of `ctx`, pressed rather than repeated as it is held, with neither Alt nor
/// Shift.
pub fn pasted(ctx: &egui::Context) -> bool {
    ctx.input(|input| {
        input.events.iter().any(|event| {
            matches!(
                event,
                egui::Event::Key {
                    key: egui::Key::V,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } if modifiers.command && !modifiers.alt && !modifiers.shift
            )
        })
    })
}

/// The id egui's memory keeps the item under the pointer by, from the pass that drew the board to the system that
/// starts the hand-over.
fn over_id() -> egui::Id {
    egui::Id::new("handed: the item under the pointer")
}

/// Notes the item of `items`, the places a pass drew its items at, that the pointer of `ctx` is over, for
/// [`over`] to take: the smallest whose part in sight holds the pointer, as an item inside another is the one
/// pointed at. Called in a pass in which the person pasted.
pub fn note_over<'i>(ctx: &egui::Context, items: impl IntoIterator<Item = (&'i Id, &'i Place)>) {
    let Some(pointer) = ctx.input(|input| input.pointer.latest_pos()) else {
        return;
    };
    let over = items
        .into_iter()
        .filter(|(_, place)| place.seen.contains(pointer))
        .min_by(|(_, one), (_, other)| one.seen.area().total_cmp(&other.seen.area()))
        .map(|(item, _)| item.clone());
    if let Some(item) = over {
        ctx.data_mut(|data| data.insert_temp(over_id(), item));
    }
}

/// Takes the item the pass noted as under the pointer ([`note_over`]); none when it noted none.
pub fn over(ctx: &egui::Context) -> Option<Id> {
    ctx.data_mut(|data| {
        let over = data.get_temp::<Id>(over_id());
        data.remove::<Id>(over_id());
        over
    })
}

/// Draws the window's line of a hand-over, `words`, at the window's foot, over the board and in either view, where a
/// press goes through it.
pub fn show(ctx: &egui::Context, words: &str) {
    egui::Area::new(egui::Id::new("handed: the window's line"))
        .anchor(egui::Align2::LEFT_BOTTOM, egui::vec2(8.0, -8.0))
        .order(egui::Order::Foreground)
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width((ctx.viewport_rect().width() - 40.0).max(120.0));
                ui.label(words);
            });
        });
}

/// Hands over the files dropped on the window in this frame, for the board in front ([`Handing::drop_files`]); with
/// no board in front the window's line says that there is none to hand them to.
pub fn take_drops(
    mut dropped: MessageReader<FileDragAndDrop>,
    tabs: Res<Tabs>,
    boards: Res<Boards>,
    mut handing: ResMut<Handing>,
) {
    let paths: Vec<PathBuf> = dropped
        .read()
        .filter_map(|message| match message {
            FileDragAndDrop::DroppedFile { path_buf, .. } => Some(path_buf.clone()),
            FileDragAndDrop::HoveredFile { .. } | FileDragAndDrop::HoveredFileCanceled { .. } => {
                None
            }
        })
        .collect();
    if paths.is_empty() {
        return;
    }
    match tabs
        .front_tab()
        .filter(|tab| boards.find(&tab.session, &tab.board).is_some())
    {
        Some(tab) => handing.drop_files(&tab.session, &tab.board, paths),
        None => handing.refuse("no board is in front to hand it to"),
    }
}

/// Takes what the hand-overs under way handed back ([`Handing::take`]), before the frame's input reaches egui, and
/// gives each text a field takes to the window's page as a paste, when that field has the keyboard still: one that
/// lost it meanwhile gets none, nor does another field in its place, and the window's line says so.
pub fn take_done(
    mut handing: ResMut<Handing>,
    boards: Res<Boards>,
    mut events: ResMut<EventLog>,
    mut page: Query<(Entity, &mut EguiContext), With<PrimaryEguiContext>>,
    mut input: MessageWriter<EguiInputEvent>,
) {
    // Read through the resource first, so that a frame with nothing handed back leaves it unchanged.
    if handing.under_way == 0 {
        return;
    }
    let typed = handing.take(&boards, &mut events);
    if typed.is_empty() {
        return;
    }
    let Ok((context, mut page)) = page.single_mut() else {
        warn!("the window has no page to take the text pasted into a field");
        return;
    };
    // The page is read, not changed: no system need hear of it.
    let focused = page
        .bypass_change_detection()
        .get_mut()
        .memory(|memory| memory.focused());
    for (field, text) in typed {
        if focused == Some(field) {
            input.write(EguiInputEvent {
                context,
                event: egui::Event::Paste(text),
            });
        } else {
            handing.not_typed();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use symbios_canvas_protocol::{By, EventKind, MAX_STORE_BYTES};

    use super::*;
    use crate::control::tests::TestDir;

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    fn done() -> Done {
        Done {
            session: id("s1"),
            board: id("plan"),
            item: None,
            how: HandedHow::Paste,
            field: None,
            kept: Vec::new(),
            refused: Vec::new(),
            typed: None,
        }
    }

    /// A clipboard that offers `offers`, in order, and notes what was asked of it.
    struct Offers {
        offers: Vec<(&'static str, Vec<u8>)>,
        asked: RefCell<Vec<(String, u64)>>,
    }

    impl Offers {
        fn of(offers: &[(&'static str, &[u8])]) -> Self {
            Self {
                offers: offers
                    .iter()
                    .map(|(mime, bytes)| (*mime, bytes.to_vec()))
                    .collect(),
                asked: RefCell::default(),
            }
        }
    }

    impl Clipboard for Offers {
        fn types(&self) -> Result<Vec<String>, String> {
            Ok(self
                .offers
                .iter()
                .map(|(mime, _)| (*mime).to_owned())
                .collect())
        }

        fn read(&self, mime: &str, most: u64) -> Result<Vec<u8>, String> {
            self.asked.borrow_mut().push((mime.to_owned(), most));
            let bytes = &self
                .offers
                .iter()
                .find(|(offered, _)| *offered == mime)
                .ok_or("not offered")?
                .1;
            let most = usize::try_from(most).unwrap().saturating_add(1);
            Ok(bytes[..bytes.len().min(most)].to_vec())
        }
    }

    fn store(dir: &TestDir) -> Store {
        Store::open(&dir.join("store"), MAX_STORE_BYTES).unwrap()
    }

    #[test]
    fn a_paste_keeps_the_clipboards_text_as_utf8_and_names_it_by_its_hash() {
        let dir = TestDir::new("handed-text");
        let store = store(&dir);
        // The type known to be UTF-8 is asked for, though another stands first.
        let clipboard = Offers::of(&[
            ("text/html", b"<b>Less shine</b>"),
            ("text/plain", b"latin"),
            (
                "text/plain;charset=utf-8",
                "Less shine, pl\u{e9}ase.".as_bytes(),
            ),
        ]);
        let mut done = done();

        read_clipboard(&clipboard, &store, false, &mut done);

        let words = "Less shine, pl\u{e9}ase.".as_bytes();
        assert_eq!(
            done.kept,
            [Kept {
                what: HandedWhat::Text,
                name: None,
                size: words.len() as u64,
                hash: ContentHash::of(words),
            }]
        );
        assert!(done.refused.is_empty() && done.typed.is_none());
        assert_eq!(store.get(done.kept[0].hash.as_str()).unwrap(), words);
        assert_eq!(
            *clipboard.asked.borrow(),
            [(
                "text/plain;charset=utf-8".to_owned(),
                MAX_CONTENT_BYTES as u64
            )]
        );
    }

    #[test]
    fn a_paste_while_a_field_has_the_keyboard_gives_the_text_to_the_field_and_keeps_nothing() {
        let dir = TestDir::new("handed-field");
        let store = store(&dir);
        let long = "a".repeat(MAX_STATE_TEXT_BYTES + 10);
        // Copied files offer their paths as text too: a field takes the text.
        let clipboard = Offers::of(&[
            (URI_LIST, b"file:///tmp/a.png\r\n"),
            ("text/plain", long.as_bytes()),
        ]);
        let mut done = done();

        read_clipboard(&clipboard, &store, true, &mut done);

        assert!(done.kept.is_empty() && done.refused.is_empty());
        assert_eq!(
            done.typed.as_deref().map(str::len),
            Some(MAX_STATE_TEXT_BYTES)
        );
        assert_eq!(store.held(), 0);

        // A picture is no text: it is handed over though a field has the keyboard.
        let mut png = PNG.to_vec();
        png.extend_from_slice(b"pixels");
        let clipboard = Offers::of(&[(IMAGE_PNG, &png)]);
        let mut done = self::done();
        read_clipboard(&clipboard, &store, true, &mut done);
        assert_eq!(
            done.kept,
            [Kept {
                what: HandedWhat::Image,
                name: None,
                size: png.len() as u64,
                hash: ContentHash::of(&png),
            }]
        );
        assert!(done.typed.is_none());
    }

    #[test]
    fn a_paste_of_copied_files_keeps_each_file_as_it_is_and_a_picture_only_when_it_is_a_png() {
        let dir = TestDir::new("handed-files");
        let store = store(&dir);
        let files = dir.join("files");
        fs::create_dir_all(files.join("a folder")).unwrap();
        fs::write(files.join("riff 1.ogg"), b"ogg").unwrap();
        fs::write(files.join("notes.txt"), b"words").unwrap();
        let list = format!(
            "# copied\r\nfile://{0}/riff%201.ogg\r\nhttps://example.org/x\r\nfile://localhost{0}/notes.txt\r\n\
             file://{0}/a%20folder\r\nfile://{0}/gone.bin\r\n",
            files.display()
        );
        let clipboard = Offers::of(&[("text/plain", b"paths"), (URI_LIST, list.as_bytes())]);
        let mut done = done();

        read_clipboard(&clipboard, &store, false, &mut done);

        assert_eq!(
            done.kept,
            [
                Kept {
                    what: HandedWhat::File,
                    name: Some("riff 1.ogg".into()),
                    size: 3,
                    hash: ContentHash::of(b"ogg"),
                },
                Kept {
                    what: HandedWhat::File,
                    name: Some("notes.txt".into()),
                    size: 5,
                    hash: ContentHash::of(b"words"),
                },
            ]
        );
        assert_eq!(done.refused.len(), 2, "{:?}", done.refused);
        assert!(
            done.refused[0].starts_with("a folder is a folder"),
            "{:?}",
            done.refused
        );
        assert!(
            done.refused[1].starts_with("gone.bin could not be read"),
            "{:?}",
            done.refused
        );

        for (offers, why) in [
            (
                Offers::of(&[(IMAGE_PNG, b"GIF89a")]),
                "the clipboard's picture is no PNG file",
            ),
            (Offers::of(&[]), "the clipboard is empty"),
            (
                Offers::of(&[("image/bmp", b"BM"), ("x-special/thing", b"1")]),
                "the clipboard holds no text, no PNG picture and no copied file; it offers image/bmp, \
                 x-special/thing",
            ),
            (
                Offers::of(&[("text/plain", b"")]),
                "the clipboard's text is empty",
            ),
        ] {
            let mut done = self::done();
            read_clipboard(&offers, &store, false, &mut done);
            assert!(done.kept.is_empty());
            assert_eq!(done.refused, [why]);
        }
    }

    #[test]
    fn a_file_past_one_part_is_kept_in_parts_and_one_past_the_cap_is_refused_unread() {
        let dir = TestDir::new("handed-large");
        let store = store(&dir);
        let path = dir.join("large.bin");
        // Three parts: two whole and one short, of bytes that differ part by part.
        let bytes: Vec<u8> = (0..MAX_CONTENT_BYTES + PART / 2 + 7)
            .map(|at| (at / 4099) as u8)
            .collect();
        fs::write(&path, &bytes).unwrap();

        let kept = keep_file(&store, &path, MOST_HANDED_BYTES).unwrap();

        assert_eq!(
            kept,
            Kept {
                what: HandedWhat::File,
                name: Some("large.bin".into()),
                size: bytes.len() as u64,
                hash: ContentHash::of(&bytes),
            }
        );
        assert_eq!(store.size(kept.hash.as_str()).unwrap(), bytes.len() as u64);
        assert!(store.has(&kept.hash));
        // Handed over again, it is the same content, kept once.
        let held = store.held();
        assert_eq!(keep_file(&store, &path, MOST_HANDED_BYTES).unwrap(), kept);
        assert_eq!(store.held(), held);

        // One past the cap is refused from what the disk says of its length: a sparse file, never read.
        let huge = dir.join("huge.iso");
        File::create(&huge)
            .unwrap()
            .set_len(MAX_PARTED_BYTES + 1)
            .unwrap();
        let why = keep_file(&store, &huge, MOST_HANDED_BYTES).unwrap_err();
        assert_eq!(
            why,
            "huge.iso holds 268.4 MB, past the 268.4 MB a content may hold"
        );
        // And so is one that its hand-over has no room left for, and an empty one.
        let why = keep_file(&store, &path, bytes.len() as u64 - 1).unwrap_err();
        assert_eq!(
            why,
            "large.bin holds 21.0 MB, and the files of one hand-over hold at most 1.1 GB together"
        );
        let empty = dir.join("empty.txt");
        fs::write(&empty, b"").unwrap();
        assert_eq!(
            keep_file(&store, &empty, MOST_HANDED_BYTES).unwrap_err(),
            "empty.txt is empty"
        );
        assert_eq!(store.held(), held);
    }

    #[test]
    fn the_files_of_one_hand_over_keep_to_what_they_may_hold_together_and_a_text_to_its_cap_as_utf8()
     {
        let dir = TestDir::new("handed-room");
        let store = store(&dir);
        // Three files of five bytes each, for a hand-over with room for ten: the third would take it past them.
        let paths: Vec<PathBuf> = (0..3)
            .map(|number| {
                let path = dir.join(format!("{number}.bin"));
                fs::write(&path, format!("file{number}")).unwrap();
                path
            })
            .collect();
        let mut done = done();

        keep_files_within(&store, &paths, 10, &mut done);

        assert_eq!(done.kept.len(), 2, "{:?}", done.refused);
        assert_eq!(
            done.refused,
            ["2.bin holds 5 bytes, and the files of one hand-over hold at most 1.1 GB together"]
        );

        // Bytes that are no UTF-8 take three each once replaced: the text is measured as it is kept.
        let held = store.held();
        let why = keep_text(&store, &vec![0xff; MAX_CONTENT_BYTES / 2]).unwrap_err();
        assert!(why.contains("bytes as UTF-8"), "{why}");
        assert_eq!(store.held(), held);
    }

    #[test]
    fn more_files_than_one_hand_over_takes_are_named_as_not_taken() {
        let dir = TestDir::new("handed-many");
        let store = store(&dir);
        let paths: Vec<PathBuf> = (0..MOST_FILES + 3)
            .map(|number| {
                let path = dir.join(format!("{number}.txt"));
                fs::write(&path, format!("file {number}")).unwrap();
                path
            })
            .collect();
        let mut done = done();

        keep_files(&store, &paths, &mut done);

        assert_eq!(done.kept.len(), MOST_FILES);
        assert_eq!(
            done.refused,
            [format!(
                "3 of the {} files, as at most {MOST_FILES} are taken at once",
                MOST_FILES + 3
            )]
        );
    }

    #[test]
    fn the_windows_line_says_what_was_handed_over_and_the_first_reason_of_what_was_not() {
        let kept = |what, name: Option<&str>, size| Kept {
            what,
            name: name.map(str::to_owned),
            size,
            hash: ContentHash::of(b"x"),
        };
        let text = kept(HandedWhat::Text, None, 412);
        let picture = kept(HandedWhat::Image, None, 48_211);
        let file = kept(HandedWhat::File, Some("photo.png"), 1_234_567);
        for (kept, refused, words, refusal) in [
            (
                vec![text],
                vec![],
                "Handed to the agent: text, 412 bytes",
                false,
            ),
            (
                vec![picture.clone()],
                vec![],
                "Handed to the agent: a picture, 48.2 kB",
                false,
            ),
            (
                vec![file.clone()],
                vec![],
                "Handed to the agent: photo.png, 1.2 MB",
                false,
            ),
            (
                vec![file.clone(), picture],
                vec!["a is a folder"],
                "Handed to the agent: 2 contents, 1.3 MB: photo.png and a picture. Not handed over: a is a folder",
                true,
            ),
            (
                vec![
                    file.clone(),
                    kept(HandedWhat::File, Some("b.pdf"), 10),
                    kept(HandedWhat::File, Some("c.txt"), 10),
                ],
                vec![],
                "Handed to the agent: 3 files, 1.2 MB: photo.png, b.pdf and c.txt",
                false,
            ),
            (
                vec![
                    file.clone(),
                    kept(HandedWhat::File, Some("b.pdf"), 10),
                    kept(HandedWhat::File, Some("c.txt"), 10),
                    kept(HandedWhat::File, Some("d.txt"), 10),
                    kept(HandedWhat::File, Some("e.txt"), 10),
                ],
                vec![],
                "Handed to the agent: 5 files, 1.2 MB: photo.png, b.pdf, c.txt and 2 more",
                false,
            ),
            (
                vec![],
                vec!["a is a folder", "b is no file", "c is no file"],
                "Not handed over: a is a folder, and 2 more",
                true,
            ),
        ] {
            let refused: Vec<String> = refused.into_iter().map(str::to_owned).collect();
            assert_eq!(notice_of(&kept, &refused), (words.to_owned(), refusal));
        }
        // A name shows on one line, as it is written, and no longer than the line has room for.
        assert_eq!(
            shown_name("invoice\u{202e}fdp.exe\nsecond line"),
            "invoice?fdp.exe?second line"
        );
        assert_eq!(
            shown_name(&"n".repeat(MOST_NAME_SHOWN + 1)),
            format!("{}\u{2026}", "n".repeat(MOST_NAME_SHOWN))
        );
        assert_eq!(
            shown_name(&"n".repeat(MOST_NAME_SHOWN)),
            "n".repeat(MOST_NAME_SHOWN)
        );
        for (bytes, words) in [
            (0, "0 bytes"),
            (999, "999 bytes"),
            (1_000, "1.0 kB"),
            (999_949, "999.9 kB"),
            (999_950, "1.0 MB"),
            (MAX_PARTED_BYTES, "268.4 MB"),
            (5_000_000_000_000, "5000.0 GB"),
        ] {
            assert_eq!(size_words(bytes), words);
        }
    }

    #[test]
    fn what_a_thread_hands_back_is_an_event_by_the_person_for_each_content_and_a_line_in_the_window()
     {
        let dir = TestDir::new("handed-take");
        let store = store(&dir);
        let mut handing = Handing::new(store.clone(), Waker::Headless(mpsc::channel().0));
        let mut boards = Boards::default();
        boards.make(&id("s1"), &id("plan"), "Plan").unwrap();
        let mut events = EventLog::default();
        let kept = |name: &str, bytes: &[u8]| Kept {
            what: HandedWhat::File,
            name: Some(name.to_owned()),
            size: bytes.len() as u64,
            hash: store.put(bytes).unwrap(),
        };
        let (photo, riff) = (kept("photo.png", b"png"), kept("riff.ogg", b"ogg"));
        (handing.under_way, handing.reading) = (3, 2);
        let field = egui::Id::new("the chat's field");
        let hand_back = handing.hand_back.clone();
        hand_back
            .send(Done {
                item: Some(id("song")),
                how: HandedHow::Drop,
                kept: vec![photo.clone(), riff.clone()],
                refused: vec!["a is a folder".into()],
                ..done()
            })
            .unwrap();
        // A text for a field is no event and no line.
        hand_back
            .send(Done {
                field: Some(field),
                typed: Some("into the field".into()),
                ..done()
            })
            .unwrap();
        // A board that went as its content was read gets no event.
        hand_back
            .send(Done {
                board: id("gone"),
                kept: vec![photo.clone()],
                ..done()
            })
            .unwrap();
        // While they are read, the line says so.
        assert_eq!(handing.notice(Instant::now()), Some(READING));

        let typed = handing.take(&boards, &mut events);

        assert_eq!(typed, [(field, "into the field".to_owned())]);
        assert_eq!((handing.under_way, handing.reading), (0, 0));
        let page = events.page(&id("s1"), 0, None);
        let handed: Vec<(By, &EventKind)> = page
            .events
            .iter()
            .map(|event| (event.by, &event.what))
            .collect();
        let event = |kept: &Kept| EventKind::Handed {
            how: HandedHow::Drop,
            what: HandedWhat::File,
            name: kept.name.clone(),
            item: Some(id("song")),
            size: kept.size,
            hash: kept.hash.clone(),
        };
        assert_eq!(
            handed,
            [(By::Person, &event(&photo)), (By::Person, &event(&riff))]
        );
        assert!(page.events.iter().all(|event| event.board == id("plan")));
        // One line for all that came back together: what was handed over by name, and what was not.
        let now = Instant::now();
        assert_eq!(
            handing.notice(now),
            Some(
                "Handed to the agent: 2 files, 6 bytes: photo.png and riff.ogg. Not handed over: a is a folder, and \
                 1 more"
            )
        );
        assert_eq!(handing.notice(now + REFUSAL_SHOWN_FOR), None);

        // No more are read at once than a few: a further one starts no thread, and the line says why.
        handing.under_way = MOST_UNDER_WAY;
        handing.drop_files(&id("s1"), &id("plan"), vec![dir.join("photo.png")]);
        assert_eq!((handing.under_way, handing.reading), (MOST_UNDER_WAY, 0));
        assert_eq!(
            handing.notice(Instant::now()),
            Some("Not handed over: 4 hand-overs are still being read: wait for one of them")
        );
    }

    #[test]
    fn the_canvas_is_woken_when_the_windows_line_goes_once_for_the_newest_line() {
        let (wake, woken) = mpsc::channel();
        let soon = |millis| Instant::now() + Duration::from_millis(millis);

        let tell = line_thread(Waker::Headless(wake), soon(30)).unwrap();
        woken.recv_timeout(Duration::from_secs(30)).unwrap();
        // At rest until the next line; of two told, the newer one counts.
        assert!(woken.recv_timeout(Duration::from_millis(100)).is_err());
        tell.send(soon(60_000)).unwrap();
        tell.send(soon(30)).unwrap();
        woken.recv_timeout(Duration::from_secs(30)).unwrap();
        assert!(woken.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn a_read_of_the_clipboard_waits_no_longer_than_its_time_for_an_owner_that_never_ends_it() {
        // An owner that gives and ends: what it gave, to one byte past the most asked for.
        let gave = read_within(
            io::Cursor::new(b"abcdef".to_vec()),
            3,
            Duration::from_secs(30),
        );
        assert_eq!(gave.unwrap(), b"abcd");

        // Owners that never end their pipes: each read gives up after its time, and is left waiting.
        let mut owners = Vec::new();
        for _ in 0..MOST_READS_WAITING {
            let (pipe, owner) = io::pipe().unwrap();
            owners.push(owner);
            assert_eq!(
                read_within(pipe, 16, Duration::from_millis(20)).unwrap_err(),
                "was not given within 0 seconds, as its owner does not answer"
            );
        }
        // No more are left waiting than that: a further read starts none.
        let why = read_within(io::Cursor::new(b"x".to_vec()), 1, Duration::from_secs(30));
        assert!(
            why.unwrap_err()
                .starts_with("was not read, as earlier reads")
        );

        // The owners go, their reads end, and the clipboard is read again.
        drop(owners);
        let until = Instant::now() + Duration::from_secs(30);
        while READS_WAITING.load(Ordering::SeqCst) > 0 && Instant::now() < until {
            thread::sleep(Duration::from_millis(5));
        }
        let gave = read_within(io::Cursor::new(b"x".to_vec()), 1, Duration::from_secs(30));
        assert_eq!(gave.unwrap(), b"x");
    }

    #[test]
    fn the_stand_in_hands_over_a_content_the_store_holds_and_none_that_it_lacks() {
        let dir = TestDir::new("handed-stand-in");
        let store = store(&dir);
        let mut events = EventLog::default();
        let (s1, plan) = (id("s1"), id("plan"));
        let png = store.put(b"png").unwrap();

        let seq = hand(
            (&s1, &plan),
            (&png, HandedWhat::Image, None),
            Some(&id("photo")),
            &store,
            &mut events,
        )
        .unwrap();
        hand(
            (&s1, &plan),
            (&png, HandedWhat::File, Some("photo.png")),
            None,
            &store,
            &mut events,
        )
        .unwrap();
        let lacking = hand(
            (&s1, &plan),
            (&ContentHash::of(b"never put"), HandedWhat::Text, None),
            None,
            &store,
            &mut events,
        )
        .unwrap_err();

        assert_eq!(seq, 1);
        assert_eq!(lacking.code, Code::NoSuchContent);
        let page = events.page(&s1, 0, None);
        let handed: Vec<(By, &EventKind)> = page
            .events
            .iter()
            .map(|event| (event.by, &event.what))
            .collect();
        assert_eq!(
            handed,
            [
                (
                    By::StandIn,
                    &EventKind::Handed {
                        how: HandedHow::Paste,
                        what: HandedWhat::Image,
                        name: None,
                        item: Some(id("photo")),
                        size: 3,
                        hash: png.clone(),
                    }
                ),
                (
                    By::StandIn,
                    &EventKind::Handed {
                        how: HandedHow::Drop,
                        what: HandedWhat::File,
                        name: Some("photo.png".into()),
                        item: None,
                        size: 3,
                        hash: png,
                    }
                ),
            ]
        );
    }

    #[test]
    fn a_paste_is_ctrl_v_pressed_once_and_the_item_under_the_pointer_is_the_innermost_in_sight() {
        let ctx = egui::Context::default();
        let key = |key, modifiers: egui::Modifiers, repeat| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers,
        };
        let mut time = 0.0;
        let mut pass = |events: Vec<egui::Event>, then: &mut dyn FnMut(&egui::Context)| {
            time += 1.0 / 60.0;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                time: Some(time),
                events,
                ..egui::RawInput::default()
            };
            ctx.run_ui(raw, |ui| then(ui.ctx()))
                .drop_without_applying_deltas();
        };
        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..egui::Modifiers::NONE
        };
        for (events, is_paste) in [
            (vec![key(egui::Key::V, ctrl, false)], true),
            (vec![key(egui::Key::V, ctrl, true)], false),
            (vec![key(egui::Key::V, egui::Modifiers::NONE, false)], false),
            (
                vec![key(
                    egui::Key::V,
                    egui::Modifiers {
                        shift: true,
                        ..ctrl
                    },
                    false,
                )],
                false,
            ),
            (vec![key(egui::Key::C, ctrl, false)], false),
            (Vec::new(), false),
        ] {
            let shows = format!("{events:?}");
            pass(events, &mut |ctx| {
                assert_eq!(pasted(ctx), is_paste, "{shows}")
            });
        }

        let place = |rect: egui::Rect, seen: egui::Rect| Place {
            rect,
            seen,
            pixels: None,
        };
        let rect = |x: f32, y: f32, w: f32, h: f32| {
            egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h))
        };
        let items: HashMap<Id, Place> = HashMap::from([
            (
                id("group"),
                place(rect(0.0, 0.0, 400.0, 400.0), rect(0.0, 0.0, 400.0, 400.0)),
            ),
            (
                id("photo"),
                place(
                    rect(100.0, 100.0, 100.0, 100.0),
                    rect(100.0, 100.0, 100.0, 100.0),
                ),
            ),
            // Drawn where the pointer is, and scrolled out of sight there.
            (
                id("hidden"),
                place(rect(140.0, 140.0, 20.0, 20.0), egui::Rect::NOTHING),
            ),
        ]);
        for (pointer, is_over) in [
            (Some(egui::pos2(150.0, 150.0)), Some("photo")),
            (Some(egui::pos2(300.0, 300.0)), Some("group")),
            (Some(egui::pos2(600.0, 500.0)), None),
        ] {
            let events = pointer.map(egui::Event::PointerMoved).into_iter().collect();
            pass(events, &mut |ctx| {
                note_over(ctx, &items);
                assert_eq!(over(ctx), is_over.map(id), "{pointer:?}");
                // Taken once.
                assert_eq!(over(ctx), None);
            });
        }
    }

    #[test]
    fn a_text_for_a_field_reaches_the_windows_page_as_a_paste_in_the_frame_it_is_handed_back() {
        use bevy::prelude::*;
        use bevy_egui::input::{
            EguiFileDragAndDropMessage, ModifierKeysState, WindowToEguiContextMap,
            write_egui_input_system,
        };
        use bevy_egui::{EguiInput, EguiInputSet, EguiPreUpdateSet};

        let dir = TestDir::new("handed-typed");
        let handing = Handing::new(store(&dir), Waker::Headless(mpsc::channel().0));
        let hand_back = handing.hand_back.clone();
        let mut app = App::new();
        app.add_message::<EguiInputEvent>()
            .add_message::<EguiFileDragAndDropMessage>()
            .init_resource::<ModifierKeysState>()
            .init_resource::<WindowToEguiContextMap>()
            .insert_resource(Time::<Real>::default())
            .insert_resource(handing)
            .insert_resource(Boards::default())
            .insert_resource(EventLog::default())
            .configure_sets(
                PreUpdate,
                (EguiPreUpdateSet::ProcessInput, EguiPreUpdateSet::BeginPass).chain(),
            )
            .add_systems(First, take_done)
            .add_systems(
                PreUpdate,
                write_egui_input_system
                    .in_set(EguiInputSet::WriteEguiEvents)
                    .in_set(EguiPreUpdateSet::ProcessInput),
            );
        let context = app
            .world_mut()
            .spawn((PrimaryEguiContext, Camera::default()))
            .id();
        let pasted_in = |app: &mut App| -> Vec<String> {
            app.update();
            let input = app
                .world_mut()
                .get_mut::<EguiInput>(context)
                .unwrap()
                .take();
            input
                .events
                .into_iter()
                .filter_map(|event| match event {
                    egui::Event::Paste(text) => Some(text),
                    _ => None,
                })
                .collect()
        };

        // A frame with nothing handed back gives the page nothing.
        assert!(pasted_in(&mut app).is_empty());
        let (field, other) = (egui::Id::new("a field"), egui::Id::new("another field"));
        let focus = |app: &mut App, on: egui::Id| {
            app.world_mut()
                .get_mut::<EguiContext>(context)
                .unwrap()
                .get_mut()
                .memory_mut(|memory| memory.request_focus(on));
        };
        let hand_back_text = |app: &mut App| {
            app.world_mut().resource_mut::<Handing>().under_way = 1;
            hand_back
                .send(Done {
                    field: Some(field),
                    typed: Some("into the field".into()),
                    ..done()
                })
                .unwrap();
        };
        focus(&mut app, field);
        hand_back_text(&mut app);
        assert_eq!(pasted_in(&mut app), ["into the field"]);
        // Once.
        assert!(pasted_in(&mut app).is_empty());
        let handing = app.world().resource::<Handing>();
        assert_eq!(handing.under_way, 0);
        assert_eq!(handing.notice(Instant::now()), None);

        // The keyboard went to another field before the clipboard answered: neither field gets the text, and the
        // window's line says so.
        focus(&mut app, other);
        hand_back_text(&mut app);
        assert!(pasted_in(&mut app).is_empty());
        assert_eq!(
            app.world().resource::<Handing>().notice(Instant::now()),
            Some("Not pasted: the field lost the keyboard before the clipboard answered")
        );
    }

    #[test]
    fn a_file_dropped_on_the_window_is_handed_over_for_the_board_in_front() {
        use bevy::prelude::*;

        let dir = TestDir::new("handed-drop");
        let store = store(&dir);
        let (wake, woken) = mpsc::channel();
        let (s1, plan) = (id("s1"), id("plan"));
        let mut boards = Boards::default();
        boards.make(&s1, &plan, "Plan").unwrap();
        let mut tabs = Tabs::default();
        let mut app = App::new();
        app.add_message::<FileDragAndDrop>()
            .insert_resource(Handing::new(store.clone(), Waker::Headless(wake)))
            .insert_resource(boards)
            .insert_resource(EventLog::default())
            .add_systems(Update, take_drops);
        let photo = dir.join("photo.png");
        fs::write(&photo, b"png").unwrap();
        let dropped = |app: &mut App, path: &Path| {
            app.world_mut().write_message(FileDragAndDrop::DroppedFile {
                window: Entity::PLACEHOLDER,
                path_buf: path.to_owned(),
            });
            // A file that hovers is none yet.
            app.world_mut().write_message(FileDragAndDrop::HoveredFile {
                window: Entity::PLACEHOLDER,
                path_buf: path.to_owned(),
            });
            app.update();
        };

        // With no board in front, nothing is read, and the window says so.
        app.insert_resource(Tabs::default());
        dropped(&mut app, &photo);
        let handing = app.world().resource::<Handing>();
        assert_eq!(handing.under_way, 0);
        assert_eq!(
            handing.notice(Instant::now()),
            Some("Not handed over: no board is in front to hand it to")
        );

        tabs.put(&s1, &plan, "Plan", 1);
        app.insert_resource(tabs);
        dropped(&mut app, &photo);
        let handing = app.world().resource::<Handing>();
        assert_eq!((handing.under_way, handing.reading), (1, 1));
        // The line says that it is read, in place of what it said of the last one.
        assert_eq!(handing.notice(Instant::now()), Some(READING));
        // The thread wakes the canvas once it has kept the file.
        woken.recv_timeout(Duration::from_secs(30)).unwrap();
        app.world_mut()
            .resource_scope(|world, mut handing: Mut<Handing>| {
                world.resource_scope(|world, mut events: Mut<EventLog>| {
                    handing.take(world.resource::<Boards>(), &mut events);
                });
            });

        let page = app
            .world_mut()
            .resource_mut::<EventLog>()
            .page(&s1, 0, None);
        let handed: Vec<(By, &EventKind)> = page
            .events
            .iter()
            .map(|event| (event.by, &event.what))
            .collect();
        assert_eq!(
            handed,
            [(
                By::Person,
                &EventKind::Handed {
                    how: HandedHow::Drop,
                    what: HandedWhat::File,
                    name: Some("photo.png".into()),
                    item: None,
                    size: 3,
                    hash: ContentHash::of(b"png"),
                }
            )]
        );
        assert_eq!(store.get(ContentHash::of(b"png").as_str()).unwrap(), b"png");
        assert_eq!(
            app.world().resource::<Handing>().notice(Instant::now()),
            Some("Handed to the agent: photo.png, 3 bytes")
        );
    }

    /// Run by hand, on a desktop: `cargo test ... -- --ignored the_desktops_clipboard --nocapture`. It prints the
    /// types the clipboard offers and how many bytes it gives as each type a paste reads, and never the bytes.
    #[test]
    #[ignore = "reads the desktop's clipboard, which a test run has none of"]
    fn the_desktops_clipboard_is_read_through_the_compositor() {
        let types = Wayland.types().unwrap();
        println!("offered: {types:?}");
        for mime in TEXT_TYPES
            .into_iter()
            .chain([URI_LIST, IMAGE_PNG])
            .filter(|mime| types.iter().any(|offered| offered == mime))
        {
            let read = Wayland.read(mime, MAX_CONTENT_BYTES as u64).unwrap();
            println!("{mime}: {} bytes", read.len());
        }
    }

    #[test]
    fn a_list_of_copied_files_gives_the_path_of_each_file_uri_with_its_escapes_read() {
        let list = b"# a comment\r\nfile:///home/a/My%20Photo%2B1.png\r\n\nfile://host/srv/x%zz\r\nfile:///tmp/%C3%A9.txt\nsmb://nas/share/y\r\nfile://\r\n";
        assert_eq!(
            files_listed(list),
            [
                PathBuf::from("/home/a/My Photo+1.png"),
                PathBuf::from("/srv/x%zz"),
                PathBuf::from("/tmp/\u{e9}.txt"),
            ]
        );
        assert!(files_listed(b"").is_empty());
    }
}
