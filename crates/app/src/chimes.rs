//! Chimes (canvas #31): a short sound the canvas makes of its own as an agent's request asks for the person, each kind
//! off until the person turns it on ([`ChimeKind`]). `board` plays as an agent's request makes a board its session did
//! not have, `show` as one brings a board to the front and marks its tab, and `chat` as an agent says a line in a feed.
//! A change of a board makes none: an agent may change a board many times a second, and the marked tab of a
//! `board_show` is how it says "look".
//!
//! Only an agent's request sets one off ([`crate::control`]), never the person, the stand-in, a clock's cue or a
//! `when`. A chime is the person's own choice, so it needs no consent of a board's: it plays on every board, is no
//! board's sound, with no item and no `sounding`, and allows no sound on a board. It plays through the canvas's
//! output as a sound does ([`crate::sound::Sounds::ring`]), which opens the device and closes it after the quiet
//! minute; on a canvas started for tests the silent output records it, with its notes.
//!
//! Three rules pass a chime over, which then never plays, and `status` counts it ([`Chimes`]): while the person types
//! in the canvas, a key pressed in one of its fields in the last [`TYPING_SPAN`]; for a board the person looks at, in
//! front in the window that has the focus as the request comes; and within [`QUIET_BETWEEN`] of the last chime that
//! played, of any kind, so that an agent that makes ten boards at once makes one. Of several asked for in one frame one
//! plays, `show` before `chat` before `board` ([`ChimeKind::rank`]).
//!
//! The kinds turned on are the settings file's `chimes`, read as the canvas starts ([`read_chimes`]), and the window's
//! "Chimes" menu, at the right end of the tab bar, turns each on and off and plays it ([`menu`]). A change there takes
//! effect at once and is written to the settings file ([`write_chimes`]): the file stays the person's, and the canvas
//! writes it only from the person's own change in that menu, never from an agent's request.

use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bevy::log::debug;
use bevy_egui::egui;
use symbios_canvas_protocol::sound::{Tone, ToneShape};
use symbios_canvas_protocol::{ChimeKind, ChimeStatus};

use crate::sound::{TONE_RATE, ToneSource};

/// How long after a key pressed in one of the canvas's fields the person counts as typing, and a chime is passed
/// over: two seconds, the pause between words of a person who is still writing, so that a chime never breaks into a
/// line being typed and comes back soon after the typing stops.
pub const TYPING_SPAN: Duration = Duration::from_secs(2);

/// How long after a chime played every other is passed over: two seconds, so that an agent that makes ten boards, or
/// says ten lines, at once makes one chime, and two requests a moment apart do not ring twice for one look.
pub const QUIET_BETWEEN: Duration = Duration::from_secs(2);

/// How long each note of a chime sounds: 90 ms, long enough to hear its pitch, short enough that three notes are over
/// in a third of a second.
pub const NOTE_SECS: f64 = 0.09;

/// The silence between two notes of a chime: 30 ms, enough to hear them as notes rather than one tone that bends.
pub const NOTE_GAP_SECS: f64 = 0.03;

/// The gain a chime plays at: 0.5, a soft sound, as a sound item at a `volume` of 0.5, a quarter of full scale at its
/// peak, so that a chime is never louder than what the person plays.
pub const CHIME_VOLUME: f32 = 0.5;

/// C5, in hertz: the first note of `show`.
const C5: f64 = 523.251;

/// E5, in hertz: the first note of `board`, the second of `show`.
const E5: f64 = 659.255;

/// G5, in hertz: the last note of `show`.
const G5: f64 = 783.991;

/// A5, in hertz: the last note of `board`, and `chat`'s one note.
const A5: f64 = 880.0;

/// The notes of the chime `kind`, in hertz, in their order: `board` two rising a fourth, E5 then A5; `show` three
/// rising, the major triad C5, E5, G5; `chat` one, A5.
pub fn notes(kind: ChimeKind) -> &'static [f64] {
    match kind {
        ChimeKind::Board => &[E5, A5],
        ChimeKind::Show => &[C5, E5, G5],
        ChimeKind::Chat => &[A5],
    }
}

/// How long the chime `kind` plays: its notes and the silences between them.
pub fn length(kind: ChimeKind) -> Duration {
    let count = notes(kind).len();
    #[allow(clippy::cast_precision_loss)]
    let secs = count as f64 * NOTE_SECS + count.saturating_sub(1) as f64 * NOTE_GAP_SECS;
    Duration::from_secs_f64(secs)
}

/// The chime `kind` as a person reads it, with its notes: "sines of 659.255 Hz, 880 Hz, each 0.09 s, 0.03 s apart".
pub fn described(kind: ChimeKind) -> String {
    let hz: Vec<String> = notes(kind).iter().map(|hz| format!("{hz} Hz")).collect();
    format!(
        "sines of {}, each {NOTE_SECS} s, {NOTE_GAP_SECS} s apart",
        hz.join(", ")
    )
}

/// The source that plays the chime `kind` (canvas #31): each of its notes a sine of [`NOTE_SECS`] with a tone's fades
/// ([`ToneSource`]), its peak half of full scale, as its handle gives the gain, [`NOTE_GAP_SECS`] of silence between
/// two, in one channel at the rate a tone is made at.
#[derive(Debug, Clone)]
pub struct ChimeSource {
    /// The notes still to play, the one that plays first.
    notes: std::collections::VecDeque<ToneSource>,
    /// The samples of silence between two notes.
    gap: u64,
    /// The samples of silence still to give before the next note.
    rest: u64,
}

impl ChimeSource {
    /// The source of the chime `kind`.
    pub fn new(kind: ChimeKind) -> Self {
        let notes = notes(kind)
            .iter()
            .map(|hz| {
                let tone = Tone {
                    shape: ToneShape::Sine,
                    hz: Some(*hz),
                    secs: Some(NOTE_SECS),
                };
                ToneSource::new(&tone, 1.0, false)
            })
            .collect();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let gap = (NOTE_GAP_SECS * f64::from(TONE_RATE)).round() as u64;
        Self {
            notes,
            gap,
            rest: 0,
        }
    }
}

impl Iterator for ChimeSource {
    type Item = rodio::Sample;

    fn next(&mut self) -> Option<rodio::Sample> {
        loop {
            if self.rest > 0 {
                self.rest -= 1;
                return Some(0.0);
            }
            let note = self.notes.front_mut()?;
            if let Some(sample) = note.next() {
                return Some(sample);
            }
            self.notes.pop_front();
            if self.notes.is_empty() {
                return None;
            }
            self.rest = self.gap;
        }
    }
}

impl rodio::Source for ChimeSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        std::num::NonZero::<u16>::MIN
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        std::num::NonZero::new(TONE_RATE).unwrap_or(std::num::NonZero::<u32>::MIN)
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// The canvas's chimes: the kinds the person turned on, where the settings file is that keeps them, why the last
/// change of the menu was not kept there, the chimes agents' requests asked for in this frame, when the last played and
/// the person last typed, and the counts `status` reports.
#[derive(Debug, Default)]
pub struct Chimes {
    /// The kinds turned on, in the order of [`ChimeKind::ALL`].
    on: Vec<ChimeKind>,
    /// The settings file; none when there is no place for it.
    file: Option<PathBuf>,
    /// Why the last change of the menu was not written to the settings file, which the menu says.
    unwritten: Option<Unwritten>,
    /// The chimes asked for in this frame, of kinds turned on, that no rule has passed over yet.
    asked: Vec<ChimeKind>,
    /// When a chime last played.
    last: Option<Instant>,
    /// When the person last pressed a key in one of the canvas's fields.
    typed: Option<Instant>,
    /// How many played since the canvas started.
    played: u64,
    /// How many were passed over since the canvas started.
    passed_over: u64,
}

impl Chimes {
    /// The chimes of a canvas whose settings file, at `file`, turns on the kinds `on`.
    pub fn new(on: &[ChimeKind], file: Option<PathBuf>) -> Self {
        Self {
            on: in_order(on),
            file,
            ..Self::default()
        }
    }

    /// The kinds turned on, in the order of [`ChimeKind::ALL`].
    pub fn on(&self) -> &[ChimeKind] {
        &self.on
    }

    /// Why the last change of the menu was not written to the settings file; none when it was.
    pub fn unwritten(&self) -> Option<&Unwritten> {
        self.unwritten.as_ref()
    }

    /// Whether agents' requests asked for a chime in this frame, which its end plays or passes over ([`Chimes::take`]).
    pub fn asked(&self) -> bool {
        !self.asked.is_empty()
    }

    /// What `status` says of the chimes.
    pub fn status(&self) -> ChimeStatus {
        ChimeStatus {
            on: self.on.iter().map(|kind| kind.name().to_owned()).collect(),
            played: self.played,
            passed_over: self.passed_over,
        }
    }

    /// The person pressed a key in one of the canvas's fields at `now`, in the window or, on a canvas started for
    /// tests, as the stand-in: they type, and a chime is passed over until [`TYPING_SPAN`] after it.
    pub fn typed(&mut self, now: Instant) {
        self.typed = Some(now);
    }

    /// An agent's request asks for the chime `kind`, `looked_at` when its board is in front of the window that has the
    /// focus as the request comes. A kind that is off asks for nothing, and counts for nothing; one for a board the
    /// person looks at is passed over; any other waits for the end of the frame ([`Chimes::take`]).
    pub fn ask(&mut self, kind: ChimeKind, looked_at: bool) {
        if !self.on.contains(&kind) {
            return;
        }
        if looked_at {
            self.pass_over(kind, "its board is in front of the window the person is in");
            return;
        }
        self.asked.push(kind);
    }

    /// The chime to play at the end of the frame, at `now`, of those asked for in it: the highest
    /// ([`ChimeKind::rank`]), which counts as played, the others passed over; or none, every one passed over, when the
    /// person typed within [`TYPING_SPAN`] or a chime played within [`QUIET_BETWEEN`].
    pub fn take(&mut self, now: Instant) -> Option<ChimeKind> {
        let mut asked = std::mem::take(&mut self.asked);
        asked.sort_by_key(|kind| std::cmp::Reverse(kind.rank()));
        let mut asked = asked.into_iter();
        let first = asked.next()?;
        for other in asked {
            self.pass_over(other, "a chime of the same frame plays in its place");
        }
        let within = |at: Option<Instant>, span: Duration| {
            at.is_some_and(|at| now.saturating_duration_since(at) < span)
        };
        if within(self.typed, TYPING_SPAN) {
            self.pass_over(first, "the person types in the canvas");
            return None;
        }
        if within(self.last, QUIET_BETWEEN) {
            self.pass_over(first, "a chime played less than two seconds ago");
            return None;
        }
        self.last = Some(now);
        self.played += 1;
        debug!("the chime `{}` plays", first.name());
        Some(first)
    }

    /// Counts the chime `kind` passed over, and says `why` in the log.
    fn pass_over(&mut self, kind: ChimeKind, why: &str) {
        self.passed_over += 1;
        debug!("the chime `{}` is passed over: {why}", kind.name());
    }

    /// Turns the chime `kind` on or off, as the person's change in the menu does: at once, and in the settings file,
    /// which [`write_chimes`] changes for that one kind, on the list as the file holds it now; the kinds the canvas
    /// knows on the list it wrote are then the kinds turned on, so that a kind the person added by hand meanwhile turns
    /// on as well. When the file is not written, only `kind` changes, the change holds until the canvas ends, and the
    /// menu says why.
    pub fn turn(&mut self, kind: ChimeKind, on: bool) {
        let written = match &self.file {
            Some(file) => write_chimes(file, kind, on),
            None => Err(Unwritten::new(
                Reason::NoPlace,
                "there is no place for the settings file, as neither XDG_CONFIG_HOME nor HOME is set to an absolute \
                 path: the change holds until the canvas ends"
                    .to_owned(),
            )),
        };
        match written {
            Ok(kinds) => {
                self.on = kinds;
                self.unwritten = None;
            }
            Err(why) => {
                let mut kinds = self.on.clone();
                kinds.retain(|turned| *turned != kind);
                if on {
                    kinds.push(kind);
                }
                self.on = in_order(&kinds);
                self.unwritten = Some(why);
            }
        }
        match &self.unwritten {
            Some(why) => bevy::log::warn!(
                "the person turned the chime `{}` {}; it is not kept: {}",
                kind.name(),
                if on { "on" } else { "off" },
                why.full
            ),
            None => bevy::log::info!(
                "the person turned the chime `{}` {}, kept in the settings file",
                kind.name(),
                if on { "on" } else { "off" }
            ),
        }
    }
}

/// Why a change of the "Chimes" menu was not written to the settings file ([`write_chimes`]): the reason, which the
/// menu says in a short line of the person's words ([`Reason::words`]), and the whole of it, with the file's path,
/// which the log says and the menu shows as the pointer rests on that line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unwritten {
    /// The reason.
    pub reason: Reason,
    /// The whole of it, with the file's path.
    pub full: String,
}

impl Unwritten {
    /// Why a change was not written: `reason`, the whole of it `full`.
    fn new(reason: Reason, full: String) -> Self {
        Self { reason, full }
    }
}

/// The reasons a change of the "Chimes" menu is not written to the settings file ([`Unwritten`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// There is no place for the file: neither `XDG_CONFIG_HOME` nor `HOME` is set to an absolute path.
    NoPlace,
    /// The file is a symbolic link that leads to no file.
    BrokenLink,
    /// The file does not read.
    DoesNotRead,
    /// The file is no JSON object: not JSON, or JSON of another kind.
    NotAnObject,
    /// Its owner's mode bits do not let the file be written.
    ReadOnly,
    /// The file has more than one hard link, which a new file in its place would part.
    HardLinked,
    /// The file's `chimes` is not a list of names.
    NotAList,
    /// Writing it failed: its directory, the partial file beside it, or the move onto it.
    WriteFailed,
}

impl Reason {
    /// The menu's short line for the reason, in the person's words, without a path or mode bits.
    pub fn words(self) -> &'static str {
        match self {
            Self::NoPlace => "Not saved: there is no place for the settings file.",
            Self::BrokenLink => "Not saved: the settings file is a link that leads to no file.",
            Self::DoesNotRead => "Not saved: the settings file cannot be read.",
            Self::NotAnObject => "Not saved: the settings file is not a JSON object.",
            Self::ReadOnly => "Not saved: the settings file is read-only.",
            Self::HardLinked => "Not saved: the settings file has other hard links.",
            Self::NotAList => "Not saved: the chimes in the settings file are not a list of names.",
            Self::WriteFailed => "Not saved: the settings file could not be written.",
        }
    }
}

/// What the menu says under a change it could not save: for how long the change holds.
pub const UNSAVED_HOLDS: &str = "This change lasts until the canvas closes.";

/// The kinds `kinds`, each once, in the order of [`ChimeKind::ALL`].
fn in_order(kinds: &[ChimeKind]) -> Vec<ChimeKind> {
    ChimeKind::ALL
        .into_iter()
        .filter(|kind| kinds.contains(kind))
        .collect()
}

/// The settings file at `path` as an object of its keys: none when it is not there; why, when it does not read, is
/// not JSON or is no JSON object.
fn read_object(
    path: &Path,
) -> Result<Option<serde_json::Map<String, serde_json::Value>>, Unwritten> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(Unwritten::new(
                Reason::DoesNotRead,
                format!(
                    "the settings file {} does not read: {error}",
                    path.display()
                ),
            ));
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(serde_json::Value::Object(object)) => Ok(Some(object)),
        Ok(_) => Err(Unwritten::new(
            Reason::NotAnObject,
            format!("the settings file {} is no JSON object", path.display()),
        )),
        Err(error) => Err(Unwritten::new(
            Reason::NotAnObject,
            format!("the settings file {} is not JSON: {error}", path.display()),
        )),
    }
}

/// The kinds of chime the settings file at `path` turns on, read as the canvas starts: its `chimes`, a list of the
/// kinds' names, such as `["board", "show", "chat"]`; none when it leaves `chimes` out or gives `[]`, and when there
/// is no file. A name the canvas does not know is passed over, and so is a `chimes` that is no list, each with why for
/// the log. A file that does not read turns none on, with nothing more to say: [`crate::sound::read_settings`] says
/// why already.
pub fn read_chimes(path: &Path) -> (Vec<ChimeKind>, Vec<String>) {
    let Ok(Some(settings)) = read_object(path) else {
        return (Vec::new(), Vec::new());
    };
    let mut why = Vec::new();
    let mut on = Vec::new();
    match settings.get("chimes") {
        None => {}
        Some(serde_json::Value::Array(names)) => {
            for name in names {
                match name.as_str().and_then(ChimeKind::named) {
                    Some(kind) => on.push(kind),
                    None => why.push(format!(
                        "the settings file {} turns on the chime {name}, which the canvas does not know; it knows \
                         \"board\", \"show\" and \"chat\", and passes it over",
                        path.display()
                    )),
                }
            }
        }
        Some(other) => why.push(format!(
            "the settings file {} gives `chimes` as {other}, and the canvas reads a list of the kinds turned on, such \
             as [\"board\", \"show\", \"chat\"]; no chime is on",
            path.display()
        )),
    }
    (in_order(&on), why)
}

/// How many partial files this canvas has written beside a settings file, for the name of the next ([`write_chimes`]).
static PARTIALS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Turns the chime `kind` on or off in the settings file at `path`, as the person's change in the menu asks: the file
/// read anew, `kind` added to its `chimes` or taken from it, every other entry of that list kept as it stands, kinds
/// the canvas does not know with them, and every other key; the kinds the canvas knows on the list written, in the
/// order of [`ChimeKind::ALL`]. The keys are written in the order of their names, as the canvas keeps no other.
///
/// The canvas never replaces what the person's file is. A symbolic link is followed to its target, which is written,
/// and the link stays. The new text is written to a partial file of its own beside the target, named for the process
/// and a count so that two canvases writing at once never write into one ([`PARTIALS`]), made with `create_new`, and
/// then moved onto the target, so that a reader finds the old file or the new one whole; a partial file that fails is
/// removed. An existing file keeps its mode; a new one is made owner-only, in a directory made owner-only when there is
/// none.
///
/// Left as it is, with why ([`Unwritten`]): a file that does not read, is not JSON or is no JSON object; one whose
/// `chimes` is not a list of strings; one, or a link's target, that its owner's mode bits do not let be written, or
/// that has more than one hard link, which a new file in its place would part; a link that does not resolve; and one
/// whose directory cannot be written.
pub fn write_chimes(path: &Path, kind: ChimeKind, on: bool) -> Result<Vec<ChimeKind>, Unwritten> {
    write_settings(path, |settings, target| {
        let mut names = match settings.get("chimes") {
            None => Vec::new(),
            Some(serde_json::Value::Array(list))
                if list.iter().all(serde_json::Value::is_string) =>
            {
                list.clone()
            }
            Some(other) => {
                return Err(Unwritten::new(
                    Reason::NotAList,
                    format!(
                        "the settings file {} gives `chimes` as {other}, not a list of the kinds' names such as \
                         [\"board\", \"chat\"]: the canvas leaves it as it is",
                        target.display()
                    ),
                ));
            }
        };
        names.retain(|name| name.as_str() != Some(kind.name()));
        if on {
            names.push(serde_json::Value::from(kind.name()));
        }
        let kinds: Vec<ChimeKind> = names
            .iter()
            .filter_map(|name| name.as_str().and_then(ChimeKind::named))
            .collect();
        settings.insert("chimes".to_owned(), serde_json::Value::Array(names));
        Ok(in_order(&kinds))
    })
}

/// Writes the settings file at `path` with what `change` makes of it, given its keys and the file it writes, a link's
/// target: the file read anew, and every key `change` leaves as it stands written back, in the order of their names,
/// as the canvas keeps no other. What `change` answers; why the file was left as it is when it was (the rules are
/// those of [`write_chimes`], whose change this was first).
pub fn write_settings<T>(
    path: &Path,
    change: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>, &Path) -> Result<T, Unwritten>,
) -> Result<T, Unwritten> {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    let linked = std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink());
    let target = if linked {
        std::fs::canonicalize(path).map_err(|error| {
            Unwritten::new(
                Reason::BrokenLink,
                format!(
                    "the settings file {} is a link that does not lead to a file: {error}; the canvas leaves it as it \
                     is",
                    path.display()
                ),
            )
        })?
    } else {
        path.to_owned()
    };
    let existing = match std::fs::metadata(&target) {
        Ok(meta) => Some(meta),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(Unwritten::new(
                Reason::DoesNotRead,
                format!(
                    "the settings file {} does not read: {error}",
                    target.display()
                ),
            ));
        }
    };
    if let Some(meta) = &existing {
        let mode = meta.permissions().mode() & 0o7777;
        if mode & 0o200 == 0 {
            return Err(Unwritten::new(
                Reason::ReadOnly,
                format!(
                    "the settings file {} is not writable by its owner (mode {mode:o}): the canvas leaves it as it is",
                    target.display()
                ),
            ));
        }
        if meta.nlink() > 1 {
            return Err(Unwritten::new(
                Reason::HardLinked,
                format!(
                    "the settings file {} has {} hard links, which a new file in its place would part: the canvas \
                     leaves it as it is",
                    target.display(),
                    meta.nlink()
                ),
            ));
        }
    }
    let mut settings = read_object(&target)?.unwrap_or_default();
    let changed = change(&mut settings, &target)?;
    let failed = |error: std::io::Error| {
        Unwritten::new(
            Reason::WriteFailed,
            format!(
                "the settings file {} could not be written: {error}",
                target.display()
            ),
        )
    };
    let dir = target
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if existing.is_none() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(failed)?;
    }
    let mut text = serde_json::to_vec_pretty(&settings)
        .map_err(|error| failed(std::io::Error::other(error)))?;
    text.push(b'\n');
    let count = PARTIALS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = target
        .file_name()
        .map_or_else(|| "settings.json".into(), |name| name.to_string_lossy());
    let partial = dir.join(format!(".{name}.{}.{count}.partial", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&partial)
        .map_err(failed)?;
    let written = (|| {
        if let Some(meta) = &existing {
            file.set_permissions(std::fs::Permissions::from_mode(
                meta.permissions().mode() & 0o777,
            ))?;
        }
        file.write_all(&text)?;
        file.sync_all()?;
        std::fs::rename(&partial, &target)
    })();
    if let Err(error) = written {
        // INTENTIONAL: what was written beside the file is of no use, and the error says what failed.
        let _ = std::fs::remove_file(&partial);
        return Err(failed(error));
    }
    Ok(changed)
}

/// Whether the person types in a field of `ctx` in the pass that begins: a text field has the keyboard as it begins,
/// and its input holds a key pressed, text or a paste ([`Chimes::typed`]).
pub fn typing(ctx: &egui::Context) -> bool {
    ctx.text_edit_focused() && ctx.input(|input| keys_in(&input.events))
}

/// Whether `events`, a pass's input, hold a key pressed, text or a paste: what a person types.
pub fn keys_in(events: &[egui::Event]) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            egui::Event::Text(_) | egui::Event::Paste(_) | egui::Event::Key { pressed: true, .. }
        )
    })
}

/// What the person did in the "Chimes" menu in a pass ([`menu`]).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Asked {
    /// A kind they turned on, or off.
    pub turned: Option<(ChimeKind, bool)>,
    /// A kind whose "Play" they pressed, to hear it.
    pub play: Option<ChimeKind>,
}

/// The id of the menu's popup, by which it stays open from one pass to the next.
pub fn menu_id() -> egui::Id {
    egui::Id::new("chimes-menu")
}

/// When the chime `kind` plays, as the menu tells the person as they hover its box: plain words, without the names of
/// requests or code, which [`ChimeKind::means`] gives `describe`.
pub fn when_it_plays(kind: ChimeKind) -> &'static str {
    match kind {
        ChimeKind::Board => "When an agent makes a board you have not seen yet",
        ChimeKind::Show => "When an agent brings a board to the front for you to look at",
        ChimeKind::Chat => "When an agent writes a line in a chat",
    }
}

/// The "Chimes" button and its menu, in `ui`: a check box for each kind, with its words, checked while `on` holds it,
/// and a "Play" button beside it that plays it, even while it is off; under them, when the last change was not kept in
/// the settings file, a separator and a short warning in the theme's warning colour, the reason in the person's words
/// and for how long the change holds ([`Reason::words`], [`UNSAVED_HOLDS`]), wrapped to the width the rows give the
/// menu, which it never widens; the whole of `unwritten`, with the file's path, shows as the pointer rests on it.
/// Hovered, a box says when its kind plays, in the person's words ([`when_it_plays`]). A menu draws its buttons without
/// a frame and its boxes without an edge, so here each box has an edge in the colour of the theme's text and each
/// "Play" a button's fill, room and that edge, to be read at a glance in the light theme as in the dark. What the
/// person did, for the caller to do after the pass.
///
/// The menu stays open as its boxes and buttons are pressed, and closes with Escape or a click outside it. While it is
/// open the board's keys do not run, so that the Escape that closes it, or a key pressed in it, does only that
/// ([`crate::ui`]). The click outside that closes it also reaches what is under it, as egui's menus do: a button there
/// is pressed by that click, as in every menu of egui.
pub fn menu(ui: &mut egui::Ui, on: &[ChimeKind], unwritten: Option<&Unwritten>) -> Asked {
    let mut asked = Asked::default();
    let button = ui.button("Chimes").on_hover_text(
        "a short sound as an agent asks for you, each off until you turn it on here; never for the board in front \
         while you are in the window, nor while you type",
    );
    egui::Popup::menu(&button)
        .id(menu_id())
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.label("Chime for");
            // What the menu's style takes away: an edge for each box and for each button, a button's fill, and the
            // room round a button's words.
            ui.spacing_mut().button_padding = ui.ctx().global_style().spacing.button_padding;
            let edge = egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.fg_stroke.color);
            let widgets = &mut ui.visuals_mut().widgets;
            widgets.inactive.weak_bg_fill = widgets.inactive.bg_fill;
            for state in [
                &mut widgets.inactive,
                &mut widgets.hovered,
                &mut widgets.active,
            ] {
                state.bg_stroke = edge;
            }
            // The boxes in a column, and their Play buttons in another beside them.
            egui::Grid::new("chimes-kinds")
                .num_columns(2)
                .show(ui, |ui| {
                    for kind in ChimeKind::ALL {
                        let mut checked = on.contains(&kind);
                        if ui
                            .checkbox(&mut checked, kind.words())
                            .on_hover_text(when_it_plays(kind))
                            .changed()
                        {
                            asked.turned = Some((kind, checked));
                        }
                        if ui
                            .add(egui::Button::new("Play").frame(true))
                            .on_hover_text("hear it now, even while it is off")
                            .clicked()
                        {
                            asked.play = Some(kind);
                        }
                        ui.end_row();
                    }
                });
            if let Some(why) = unwritten {
                // As wide as the rows, which the warning wraps to and never widens; its lines from the left, not
                // spread across the width as the menu's justified layout would spread them.
                let width = ui.min_rect().width();
                let plain = egui::UiBuilder::new().layout(egui::Layout::top_down(egui::Align::Min));
                ui.scope_builder(plain, |ui| {
                    ui.set_max_width(width);
                    ui.separator();
                    let warning = format!("\u{26a0} {}\n{UNSAVED_HOLDS}", why.reason.words());
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(warning).color(ui.visuals().warn_fg_color),
                        )
                        .wrap(),
                    )
                    .on_hover_text(&why.full);
                });
            }
        });
    asked
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use serde_json::json;

    use super::*;
    use crate::control::tests::TestDir;

    #[test]
    fn the_settings_file_turns_on_the_kinds_it_lists_and_passes_over_those_the_canvas_does_not_know()
     {
        let dir = TestDir::new("chimes-read");
        let path = dir.join("settings.json");
        let read = |text: &str| {
            std::fs::write(&path, text).unwrap();
            read_chimes(&path)
        };

        assert_eq!(
            read_chimes(&dir.join("none.json")),
            (Vec::new(), Vec::new())
        );
        assert_eq!(read(r#"{"sound": "allowed"}"#), (Vec::new(), Vec::new()));
        assert_eq!(read(r#"{"chimes": []}"#), (Vec::new(), Vec::new()));
        assert_eq!(
            read(r#"{"chimes": ["chat", "board", "show", "chat"], "theme": "dark"}"#),
            (ChimeKind::ALL.to_vec(), Vec::new()),
            "each once, in their order"
        );
        let (on, why) = read(r#"{"chimes": ["bell", "chat", 3]}"#);
        assert_eq!(on, [ChimeKind::Chat]);
        assert_eq!(why.len(), 2, "{why:?}");
        assert!(why[0].contains("the chime \"bell\""), "{why:?}");
        assert!(why[1].contains("the chime 3"), "{why:?}");
        let (on, why) = read(r#"{"chimes": "board"}"#);
        assert!(on.is_empty());
        assert!(why[0].contains("gives `chimes` as \"board\""), "{why:?}");
        // A file that does not read turns none on, and `read_settings` says why.
        assert_eq!(read("{"), (Vec::new(), Vec::new()));
        assert_eq!(read("[1]"), (Vec::new(), Vec::new()));
    }

    #[test]
    fn a_change_writes_chimes_keeps_every_other_key_and_leaves_a_file_that_does_not_read_alone() {
        let dir = TestDir::new("chimes-write");
        let path = dir.join("symbios-canvas").join("settings.json");

        // No file and no directory: both are made, owner-only.
        let mut chimes = Chimes::new(&[], Some(path.clone()));
        chimes.turn(ChimeKind::Chat, true);
        assert_eq!(chimes.on(), [ChimeKind::Chat]);
        assert_eq!(chimes.unwritten(), None);
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(written, json!({"chimes": ["chat"]}));
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);

        // The file read anew: what the person wrote meanwhile stays, every key of it.
        std::fs::write(
            &path,
            r#"{"sound": "allowed", "theme": {"dark": true}, "chimes": ["chat"], "z": [1, 2]}"#,
        )
        .unwrap();
        chimes.turn(ChimeKind::Board, true);
        chimes.turn(ChimeKind::Show, true);
        chimes.turn(ChimeKind::Chat, false);
        assert_eq!(chimes.on(), [ChimeKind::Board, ChimeKind::Show]);
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            written,
            json!({"sound": "allowed", "theme": {"dark": true}, "chimes": ["board", "show"], "z": [1, 2]})
        );
        assert_eq!(read_chimes(&path).0, [ChimeKind::Board, ChimeKind::Show]);
        assert_eq!(
            crate::sound::read_settings(&path),
            (symbios_canvas_protocol::SoundSettings::Allowed, None),
            "the canvas reads its own file"
        );
        assert_eq!(
            listed(path.parent().unwrap()),
            ["settings.json"],
            "nothing is left beside it"
        );

        // A file that does not read, or whose `chimes` is not a list of names, is left as it is; the change holds, and
        // the menu says why.
        for (broken, reason) in [
            ("{\"sound\": ", Reason::NotAnObject),
            ("[\"board\"]", Reason::NotAnObject),
            (r#"{"chimes": ["board", 3]}"#, Reason::NotAList),
            (r#"{"chimes": "board"}"#, Reason::NotAList),
        ] {
            std::fs::write(&path, broken).unwrap();
            chimes.turn(ChimeKind::Chat, true);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
            assert!(chimes.on().contains(&ChimeKind::Chat));
            let why = chimes.unwritten().unwrap();
            assert!(why.full.contains("settings file"), "{why:?}");
            assert_eq!(why.reason, reason, "{broken}");
            chimes.turn(ChimeKind::Chat, false);
        }

        // No place for the file: the change holds until the canvas ends.
        let mut placeless = Chimes::new(&[], None);
        placeless.turn(ChimeKind::Board, true);
        assert_eq!(placeless.on(), [ChimeKind::Board]);
        assert!(placeless.unwritten().is_some_and(
            |why| why.full.contains("until the canvas ends") && why.reason == Reason::NoPlace
        ));
    }

    /// The names of the files in `dir`, in order.
    fn listed(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_box_changes_only_its_own_kind_on_the_list_the_file_holds_now_and_keeps_the_kinds_the_canvas_does_not_know()
     {
        let dir = TestDir::new("chimes-own-kind");
        let path = dir.join("settings.json");
        std::fs::write(&path, r#"{"chimes": ["chat", "bell"], "theme": "dark"}"#).unwrap();
        let mut chimes = Chimes::new(&read_chimes(&path).0, Some(path.clone()));
        assert_eq!(chimes.on(), [ChimeKind::Chat]);

        // The person adds `show` by hand while the canvas runs; a change of `board` in the menu keeps it, and turns it
        // on, and the kind the canvas does not know stays where it is.
        std::fs::write(
            &path,
            r#"{"chimes": ["chat", "bell", "show"], "theme": "dark"}"#,
        )
        .unwrap();
        chimes.turn(ChimeKind::Board, true);
        assert_eq!(chimes.unwritten(), None);
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            written,
            json!({"chimes": ["chat", "bell", "show", "board"], "theme": "dark"})
        );
        assert_eq!(chimes.on(), ChimeKind::ALL, "`show` is on as the file says");

        // Turned off by hand meanwhile, a kind turns off in memory too; the unknown kind survives each write.
        std::fs::write(&path, r#"{"chimes": ["bell", "board"]}"#).unwrap();
        chimes.turn(ChimeKind::Chat, false);
        assert_eq!(chimes.on(), [ChimeKind::Board]);
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(written, json!({"chimes": ["bell", "board"]}));
    }

    #[test]
    fn each_reason_has_a_short_line_in_the_persons_words_and_a_link_to_no_file_is_one() {
        let reasons = [
            Reason::NoPlace,
            Reason::BrokenLink,
            Reason::DoesNotRead,
            Reason::NotAnObject,
            Reason::ReadOnly,
            Reason::HardLinked,
            Reason::NotAList,
            Reason::WriteFailed,
        ];
        for reason in reasons {
            let words = reason.words();
            assert!(
                words.starts_with("Not saved: ") && words.ends_with('.'),
                "{words}"
            );
            for code in ['/', '`', '(', '_', '{'] {
                assert!(!words.contains(code), "{words}");
            }
            assert!(!words.contains("mode") && !words.contains("XDG"), "{words}");
        }
        let dir = TestDir::new("chimes-dangling");
        let path = dir.join("settings.json");
        std::os::unix::fs::symlink("nowhere.json", &path).unwrap();
        let mut chimes = Chimes::new(&[], Some(path.clone()));
        chimes.turn(ChimeKind::Chat, true);
        let why = chimes.unwritten().unwrap();
        assert_eq!(why.reason, Reason::BrokenLink);
        assert!(why.full.contains(&*path.to_string_lossy()), "{why:?}");
        assert_eq!(chimes.on(), [ChimeKind::Chat], "the change holds");
    }

    /// The "Chimes" menu, open, in a window of 1,000 by 600 points, the warning of `unwritten` under it when given:
    /// the rect of the popup, and the words it drew, each with its rect.
    fn menu_drawn(unwritten: Option<&Unwritten>) -> (egui::Rect, Vec<(String, egui::Rect)>) {
        let ctx = egui::Context::default();
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        egui::Popup::open_id(&ctx, menu_id());
        let mut shapes = Vec::new();
        for _ in 0..3 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 600.0),
                    )),
                    ..egui::RawInput::default()
                },
                |ui| {
                    menu(ui, &[ChimeKind::Chat], unwritten);
                },
            );
            output.textures_delta.clear();
            shapes = output.shapes;
        }
        let words = shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => {
                    Some((text.galley.text().to_owned(), text.visual_bounding_rect()))
                }
                _ => None,
            })
            .collect();
        let rect = ctx
            .memory(|memory| memory.area_rect(menu_id()))
            .expect("the menu is open");
        (rect, words)
    }

    #[test]
    fn the_menus_warning_is_short_wraps_to_its_rows_and_never_widens_it() {
        let (bare, _) = menu_drawn(None);
        let long = Unwritten::new(
            Reason::NotAList,
            format!(
                "the settings file /{}/settings.json gives `chimes` as \"board\", not a list of the kinds' names: the \
                 canvas leaves it as it is",
                "a-very-long-directory-name".repeat(8)
            ),
        );
        let (warned, words) = menu_drawn(Some(&long));
        assert!(
            (warned.width() - bare.width()).abs() < 2.0,
            "{} points wide with the warning, {} without",
            warned.width(),
            bare.width()
        );
        assert!(
            warned.height() > bare.height() + 30.0,
            "the warning is under the rows"
        );
        let warning = words
            .iter()
            .find(|(text, _)| text.contains("Not saved"))
            .unwrap_or_else(|| panic!("{words:?}"));
        assert!(warning.0.contains(Reason::NotAList.words()), "{warning:?}");
        assert!(warning.0.ends_with(UNSAVED_HOLDS), "{warning:?}");
        assert!(
            !warning.0.contains("a-very-long"),
            "the path is not on the menu: {warning:?}"
        );
        assert!(warning.1.width() <= bare.width(), "{warning:?} in {bare:?}");
    }

    #[test]
    fn a_link_stays_a_link_and_its_target_in_another_directory_takes_the_change() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = TestDir::new("chimes-link");
        let config = dir.join("config");
        let dotfiles = dir.join("dotfiles");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::create_dir_all(&dotfiles).unwrap();
        let target = dotfiles.join("canvas.json");
        std::fs::write(&target, r#"{"sound": "allowed"}"#).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640)).unwrap();
        let path = config.join("settings.json");
        std::os::unix::fs::symlink("../dotfiles/canvas.json", &path).unwrap();

        let mut chimes = Chimes::new(&[], Some(path.clone()));
        chimes.turn(ChimeKind::Show, true);
        assert_eq!(chimes.unwritten(), None);
        assert_eq!(chimes.on(), [ChimeKind::Show]);
        assert!(
            std::fs::symlink_metadata(&path)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the link stays a link"
        );
        assert_eq!(
            std::fs::read_link(&path).unwrap(),
            Path::new("../dotfiles/canvas.json")
        );
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&target).unwrap()).unwrap();
        assert_eq!(written, json!({"sound": "allowed", "chimes": ["show"]}));
        assert_eq!(
            std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o640,
            "it keeps its mode"
        );
        assert_eq!(listed(&config), ["settings.json"]);
        assert_eq!(
            listed(&dotfiles),
            ["canvas.json"],
            "nothing is left beside it"
        );
    }

    #[test]
    fn a_read_only_or_hard_linked_file_or_one_in_a_directory_that_cannot_be_written_is_left_byte_for_byte()
     {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |path: &Path, mode: u32| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        let text = "{\"chimes\": [\"chat\"],\n  \"sound\": \"allowed\"}";

        // Read-only by its owner's mode bits.
        let dir = TestDir::new("chimes-read-only");
        let path = dir.join("settings.json");
        std::fs::write(&path, text).unwrap();
        mode(&path, 0o444);
        let mut chimes = Chimes::new(&[ChimeKind::Chat], Some(path.clone()));
        chimes.turn(ChimeKind::Board, true);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert_eq!(
            chimes.on(),
            [ChimeKind::Board, ChimeKind::Chat],
            "the change holds"
        );
        let why = chimes.unwritten().unwrap();
        assert!(
            why.full.contains("is not writable by its owner")
                && why.full.contains("leaves it as it is"),
            "{why:?}"
        );
        assert_eq!(why.reason, Reason::ReadOnly);
        mode(&path, 0o644);

        // Two hard links: a new file in its place would part them.
        let dir = TestDir::new("chimes-hard-link");
        let path = dir.join("settings.json");
        std::fs::write(&path, text).unwrap();
        std::fs::hard_link(&path, dir.join("backup.json")).unwrap();
        let mut chimes = Chimes::new(&[ChimeKind::Chat], Some(path.clone()));
        chimes.turn(ChimeKind::Chat, false);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert_eq!(
            std::fs::read_to_string(dir.join("backup.json")).unwrap(),
            text
        );
        assert!(chimes.on().is_empty(), "the change holds");
        let why = chimes.unwritten().unwrap();
        assert!(why.full.contains("has 2 hard links"), "{why:?}");
        assert_eq!(why.reason, Reason::HardLinked);

        // A directory that cannot be written: nothing is made in it.
        let dir = TestDir::new("chimes-closed-dir");
        let path = dir.join("settings.json");
        std::fs::write(&path, text).unwrap();
        mode(&dir, 0o500);
        let mut chimes = Chimes::new(&[ChimeKind::Chat], Some(path.clone()));
        chimes.turn(ChimeKind::Show, true);
        mode(&dir, 0o700);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert_eq!(listed(&dir), ["settings.json"]);
        assert_eq!(chimes.on(), [ChimeKind::Show, ChimeKind::Chat]);
        let why = chimes.unwritten().unwrap();
        assert!(why.full.contains("could not be written"), "{why:?}");
        assert_eq!(why.reason, Reason::WriteFailed);
    }

    #[test]
    fn two_writers_at_once_never_tear_the_file_and_leave_nothing_beside_it() {
        let dir = TestDir::new("chimes-two-writers");
        let path = dir.join("settings.json");
        std::fs::write(&path, r#"{"theme": "dark"}"#).unwrap();
        let done = std::sync::atomic::AtomicBool::new(false);
        // What each writer failed with, and what the reader found torn: the threads say, and never panic, so that the
        // reader stops whatever the writers met.
        let (failed, torn) = std::thread::scope(|scope| {
            let writers: Vec<_> = [ChimeKind::Board, ChimeKind::Show, ChimeKind::Chat]
                .into_iter()
                .map(|kind| {
                    let path = &path;
                    scope.spawn(move || {
                        (0..100)
                            .filter_map(|round| write_chimes(path, kind, round % 2 == 0).err())
                            .map(|why| why.full)
                            .collect::<Vec<String>>()
                    })
                })
                .collect();
            // A reader finds the old file or the new one, whole, every time.
            let reader = scope.spawn(|| {
                let mut torn = Vec::new();
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    let text = std::fs::read(&path).unwrap_or_default();
                    let read: Option<serde_json::Value> = serde_json::from_slice(&text).ok();
                    if read.is_none_or(|read| read["theme"] != "dark") {
                        torn.push(String::from_utf8_lossy(&text).into_owned());
                    }
                }
                torn
            });
            let failed: Vec<String> = writers
                .into_iter()
                .flat_map(|writer| writer.join().unwrap_or_default())
                .collect();
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            (failed, reader.join().unwrap_or_default())
        });
        assert!(
            failed.is_empty(),
            "{} failed: {:?}",
            failed.len(),
            failed.first()
        );
        assert!(
            torn.is_empty(),
            "{} read torn: {:?}",
            torn.len(),
            torn.first()
        );
        assert_eq!(listed(&dir), ["settings.json"], "every partial file went");
    }

    #[test]
    fn the_menu_tells_the_person_when_a_kind_plays_in_plain_words() {
        for kind in ChimeKind::ALL {
            let words = when_it_plays(kind);
            assert!(words.starts_with("When an agent "), "{words}");
            for code in ['`', '_', '(', ':'] {
                assert!(!words.contains(code), "{words}");
            }
            for request in ["board_", "say", "apply", "patch", "request", "--show"] {
                assert!(!words.contains(request), "{words}");
            }
            assert_ne!(words, kind.means(), "`describe` keeps its own");
        }
        assert_eq!(
            when_it_plays(ChimeKind::Board),
            "When an agent makes a board you have not seen yet"
        );
    }

    #[test]
    fn a_chime_is_passed_over_for_the_board_looked_at_while_typing_and_within_two_seconds() {
        let now = Instant::now();
        let later = |millis: u64| now + Duration::from_millis(millis);

        // Off, nothing at all.
        let mut off = Chimes::new(&[], None);
        off.ask(ChimeKind::Board, false);
        assert_eq!(off.take(now), None);
        assert_eq!(
            off.status(),
            ChimeStatus {
                on: Vec::new(),
                played: 0,
                passed_over: 0
            }
        );

        let mut chimes = Chimes::new(&ChimeKind::ALL, None);
        // The board the person looks at.
        chimes.ask(ChimeKind::Show, true);
        assert_eq!(chimes.take(now), None);
        assert_eq!((chimes.played, chimes.passed_over), (0, 1));
        // Any other plays.
        chimes.ask(ChimeKind::Chat, false);
        assert_eq!(chimes.take(now), Some(ChimeKind::Chat));
        assert_eq!((chimes.played, chimes.passed_over), (1, 1));
        // Within two seconds of it, of any kind, none; at two seconds, again.
        chimes.ask(ChimeKind::Board, false);
        assert_eq!(chimes.take(later(1_999)), None);
        assert_eq!((chimes.played, chimes.passed_over), (1, 2));
        chimes.ask(ChimeKind::Board, false);
        assert_eq!(chimes.take(later(2_000)), Some(ChimeKind::Board));
        // Typing: a key pressed in a field less than two seconds ago.
        chimes.typed(later(3_000));
        chimes.ask(ChimeKind::Chat, false);
        assert_eq!(chimes.take(later(4_999)), None);
        chimes.ask(ChimeKind::Chat, false);
        assert_eq!(chimes.take(later(5_000)), Some(ChimeKind::Chat));
        assert_eq!((chimes.played, chimes.passed_over), (3, 3));

        // Several in one frame: one plays, `show` before `chat` before `board`, and the rest are passed over.
        for (asked, plays) in [
            (
                vec![ChimeKind::Board, ChimeKind::Chat, ChimeKind::Show],
                ChimeKind::Show,
            ),
            (vec![ChimeKind::Board, ChimeKind::Chat], ChimeKind::Chat),
            (vec![ChimeKind::Board, ChimeKind::Board], ChimeKind::Board),
        ] {
            let mut chimes = Chimes::new(&ChimeKind::ALL, None);
            for kind in &asked {
                chimes.ask(*kind, false);
            }
            assert_eq!(chimes.take(now), Some(plays), "{asked:?}");
            assert_eq!(chimes.status().passed_over, asked.len() as u64 - 1);
            assert_eq!(chimes.take(now), None, "nothing is kept for later");
        }
    }

    #[test]
    fn each_chime_is_its_notes_each_a_sine_with_a_tones_fades_and_silence_between() {
        for (kind, hz) in [
            (ChimeKind::Board, vec![E5, A5]),
            (ChimeKind::Show, vec![C5, E5, G5]),
            (ChimeKind::Chat, vec![A5]),
        ] {
            assert_eq!(notes(kind), hz.as_slice());
            let samples: Vec<f32> = ChimeSource::new(kind).collect();
            let note = (NOTE_SECS * f64::from(TONE_RATE)).round() as usize;
            let gap = (NOTE_GAP_SECS * f64::from(TONE_RATE)).round() as usize;
            assert_eq!(
                samples.len(),
                hz.len() * note + (hz.len() - 1) * gap,
                "{kind:?}"
            );
            assert_eq!(
                Duration::from_secs_f64(samples.len() as f64 / f64::from(TONE_RATE)),
                length(kind)
            );
            for (at, pitch) in hz.iter().enumerate() {
                let start = at * (note + gap);
                let one = &samples[start..start + note];
                // Each note is the tone a sound item of a sine of its pitch makes, fades and all.
                let tone = Tone {
                    shape: ToneShape::Sine,
                    hz: Some(*pitch),
                    secs: Some(NOTE_SECS),
                };
                let alone: Vec<f32> = ToneSource::new(&tone, 1.0, false).collect();
                assert_eq!(one, alone.as_slice(), "{kind:?}, note {at}");
                assert_eq!(one[0], 0.0, "it fades in");
                let peak = one
                    .iter()
                    .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
                assert!((peak - 0.5).abs() < 0.01, "{peak}");
                if at + 1 < hz.len() {
                    assert!(
                        samples[start + note..start + note + gap]
                            .iter()
                            .all(|sample| *sample == 0.0),
                        "silence after note {at}"
                    );
                }
            }
        }
        assert_eq!(
            described(ChimeKind::Board),
            "sines of 659.255 Hz, 880 Hz, each 0.09 s, 0.03 s apart"
        );
        assert_eq!(length(ChimeKind::Show), Duration::from_millis(330));
    }
}
