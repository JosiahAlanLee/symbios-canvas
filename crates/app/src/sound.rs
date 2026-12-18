//! Sound (canvas #30): the canvas's sounds, which `sound` items play ([`Sounds`]).
//!
//! A sound plays from a press of its item's button, from a `sound` action ([`crate::actions`]), or from neither: only
//! on a board where the person allowed sound. The person allows it there with their own direct press: of a sound's
//! button, of an item whose `do` or link plays a sound, of a key the board binds to one, or of the board's "Allow sound
//! here"; on a canvas started for tests the stand-in counts as the person. A `when` never allows it, whatever set it
//! off, nor does a clock's cue or an agent: a play from one of them before that makes no sound, is not kept to play
//! later, and the board asks the person, with a line under its title ([`Sounds::asks`]). The consent lasts until the
//! canvas ends, as nothing of it is kept on disk; the settings file can allow every board ([`read_settings`]).
//!
//! The engine keeps each sound's time itself, from its length and the time it started, whatever plays it: it ends a
//! sound at its time, or as its source runs out, whichever comes first ([`Sounds::tick`]), and wakes the canvas then
//! ([`wake_for_sounds`], [`Handle`]), so that its button and its `sounding` follow without a frame between. A sound
//! the engine ended at its time is stopped on the device a quarter of a second later ([`LINGER`]), so that the
//! device's own start delay does not clip its tail. What plays it is an output ([`Output`]): the sound device of the
//! person's machine ([`Device`]), opened at the first play the canvas allows, on a thread of its own as it takes up to
//! a tenth of a second, and closed after [`QUIET`] with nothing playing; or, on a canvas started for tests, a silent
//! one, which opens nothing ([`Silent`]). At most [`MAX_SOUNDS`] sound at once, in every board together: a sound past
//! it stops the one that started first. A sound stops when its item is removed, is no longer a sound, or plays
//! something else, its `hash`, `tone` or `loop` changed, and when its board is removed ([`Sounds::keep_board`],
//! [`Sounds::forget_board`]); any other change of its item keeps it playing, and a new `volume` applies as it plays.
//!
//! A sound is decoded as it plays, from its file's bytes, read once on a thread of their own and shared among the
//! sounds that play them, never copied, and nothing decoded is kept; a tone is made as it plays ([`ToneSource`]). The
//! device's thread never reads a file (canvas #60, whose files reach 256 MiB): a play whose file is being read waits
//! for its bytes while every other play goes on ([`Files`]). Every decoder is built so that
//! one that panics is a sound refused, or one that does not play, and never a call without an answer or a thread that
//! ends ([`check_decodes`]).
//!
//! A clock's cue plays its sound on its beat (canvas #55): its play is placed ahead, at its beat's instant
//! ([`Sounds::place_in`], [`crate::clocks::LOOK_AHEAD`]), and the device starts it at its own sample, from a source of
//! its own in the device's mixer that counts the samples it gives ([`Timeline`]), tied to the system's clock by the
//! instants the device asks for them ([`Line`]). A placed play counts as the clock's: it is placed only on a board
//! where sound is allowed, and its `sounding` turns true at its instant, when the engine starts it as a sound that
//! plays ([`Sounds::tick`]). One that has not started is taken back as its clock's timing changes, as its item no
//! longer plays it, as a stop of its item, and as its board goes ([`Sounds::settle`]); but what the device has
//! computed is committed: a play before its horizon ([`Output::horizon`]) is in its buffer, and is never taken back to
//! be placed again, only cut by a pause, a seek, or its item or board gone. Every other play starts at once, as
//! before.
//!
//! A chime (canvas #31) plays through the same output, at the end of the frame whose agents' requests asked for it
//! ([`Sounds::ring`], [`crate::chimes`]): it is the person's, no board's, and needs no consent.
//!
//! A synth's note (canvas #65) is baked on the canvas's pool into a WAV held in memory ([`Bake`], [`Synths`]), and
//! plays as a file does from then on. Its bake starts as its item is kept on its board, and again as a value of the
//! board's state it names changes, at the start of the next frame; a play takes the bake its values ask for as it
//! plays, and one that comes before that bake is done waits for it on a reading thread, as a play waits for a file's
//! bytes. A sound that plays goes on as it was baked.

use std::collections::{HashMap, HashSet, VecDeque};
use std::f64::consts::TAU;
use std::fmt;
use std::io::Cursor;
use std::num::NonZero;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

use bevy::log::{debug, info, warn};
use bevy::prelude::{Local, Res, ResMut};
use symbios_canvas_protocol::sound::{SoundTransport, Tone, ToneShape};
use symbios_canvas_protocol::{
    BoardSound, ChimeKind, Code, ContentHasher, Failure, HeldContent, HeldItem, Id, MAX_SOUNDS,
    SoundDevice, SoundFacts, SoundFormat, SoundSettings, SoundStatus, State, StateValue, Synth,
    SynthAt,
};

use crate::alarm::Alarm;
use crate::boards::{Boards, Source};
use crate::chimes::{CHIME_VOLUME, ChimeSource, Chimes};
use crate::clocks::Marks;
use crate::control::Waker;
use crate::grown::Grower;
use crate::store::Store;

/// How long the device stays open with nothing playing before it is closed: a minute, so that sounds a little apart
/// do not each wait for it to open, and a canvas that has gone quiet holds no device.
pub const QUIET: Duration = Duration::from_secs(60);

/// How long after the engine ended a sound at its time the device's sound is stopped: a quarter of a second, more
/// than the device's own delay from a play to its first sample, so that the tail of a sound is not clipped.
pub const LINGER: Duration = Duration::from_millis(250);

/// How late a play may be placed (canvas #55), judged as the canvas places it: one whose instant has passed by no
/// more than this is placed, and never dropped, as the device starts it at its own sample, or at the first frame of its
/// next request when that sample is computed already as the play reaches it. One later than that, which the canvas
/// could not place in time, as after a stall, is left to the frame that runs its cue, and is heard late, as #30 played
/// it. 20 ms is a little more than a frame at 60 frames a second: a play that late is no later than a cue's play in its
/// frame was before.
pub const LATE_START: Duration = Duration::from_millis(20);

/// How far ahead of now a silent output has computed its samples, as its committed horizon ([`Output::horizon`]): a
/// request of 2,048 frames at 48 kHz, the one rodio's default output asks the owner's device for, so that a test
/// canvas meets the rule of the committed horizon as the device does, taken as if the device had just asked.
pub const SILENT_REQUEST: Duration = Duration::from_micros(42_667);

/// How much after the last play of a clock's earlier epoch that is still placed a play of the clock declared anew may
/// come and still be covered by it ([`Placing::Committed`]): the rounding of one beat's instant worked out in two
/// epochs, nanoseconds, with room to spare.
const SAME_BEAT: Duration = Duration::from_micros(1);

/// The most plays placed ahead that have not started, in every board together (canvas #55): a cue's play past it is
/// left to the frame that runs its cue. Eight times the sounds that play at once, more than the clocks of the boards
/// a person plays place within [`crate::clocks::LOOK_AHEAD`], and few enough that a board of a thousand cues a second
/// holds neither the engine nor the device's thread.
pub const MAX_PLACED: usize = 8 * MAX_SOUNDS;

/// The most plays a silent output keeps a record of ([`Silent::heard`]): the oldest go first.
const MOST_HEARD: usize = 4096;

/// The sample rate a tone is made at.
pub(crate) const TONE_RATE: u32 = 48_000;

/// The longest a tone fades in and out over, so that it starts and ends without a click; a tone shorter than four of
/// it fades over a quarter of its length.
const FADE: Duration = Duration::from_millis(5);

/// How long a click rises over: half a millisecond, so that it is sharp. It has no fade at its end, as it has died
/// away by then.
const CLICK_ATTACK: Duration = Duration::from_micros(500);

/// How fast a click dies away: its amplitude falls by e each such part of its length.
const CLICK_DECAY_PARTS: f64 = 5.0;

/// The most moves of a device's line that wait for its thread to log them ([`Moved`]): 64. A move told is rare: none
/// while the device keeps its timing, a few a minute while its thread is woken late at random or on a graph's cycles,
/// as a stray now and then ([`HOLD_EARLY`]); the thread logs them at each play it is sent, a beat apart, and a burst
/// past 64 drops the rest, as the device's own callback never waits for the log.
const MOST_MOVES: usize = 64;

/// The least time a thread that wakes the canvas for a sound sleeps, so that sounds ending close together wake it
/// once.
const SOONEST_WAKE: Duration = Duration::from_millis(5);

/// What a sound plays, as an output takes it: a file of the store or a tone, whether it loops, and its gain as it
/// starts, which its [`Handle`] carries from then on.
#[derive(Debug, Clone, PartialEq)]
pub struct Playable {
    /// What it plays.
    pub what: Played,
    /// Whether it plays again from the start each time it ends, until it is stopped.
    pub looped: bool,
    /// Its gain, from 0 to 1.
    pub volume: f32,
}

/// What a [`Playable`] plays.
#[derive(Debug, Clone, PartialEq)]
pub enum Played {
    /// A file the store holds, by its hash, in its format.
    File {
        /// The file's hash.
        hash: String,
        /// Its format.
        format: SoundFormat,
    },
    /// A tone.
    Tone(Tone),
    /// A chime the canvas makes of its own (canvas #31): its notes ([`crate::chimes::ChimeSource`]).
    Chime(ChimeKind),
    /// A synth's note (canvas #65), by the key of what it bakes, and its bake, a WAV once it is there ([`Bake`]).
    Baked {
        /// The key of its patch and its numbers ([`Synths`]).
        key: String,
        /// Its bake.
        bake: Arc<Bake>,
    },
}

impl fmt::Display for Played {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File { hash, format } => write!(f, "the {} `{hash}`", format.name()),
            Self::Tone(tone) => write!(
                f,
                "a {} of {} Hz for {} s",
                tone.shape.name(),
                tone.hz(),
                tone.secs()
            ),
            Self::Chime(kind) => write!(
                f,
                "the chime `{}`, {}",
                kind.name(),
                crate::chimes::described(*kind)
            ),
            Self::Baked { key, .. } => write!(f, "the synth's note `{key}`"),
        }
    }
}

impl Playable {
    /// What the sound item `item` plays, with how long it plays once, in seconds; none for an item that is no sound.
    pub fn of(item: &HeldItem) -> Option<(Self, f64)> {
        let HeldContent::Sound {
            hash,
            format,
            tone,
            secs,
            looped,
            volume,
            ..
        } = &item.content
        else {
            return None;
        };
        let what = match (hash, format, tone) {
            (Some(hash), Some(format), _) => Played::File {
                hash: hash.clone(),
                format: *format,
            },
            (_, _, Some(tone)) => Played::Tone(*tone),
            _ => return None,
        };
        Some((
            Self {
                what,
                looped: *looped,
                volume: gain_of(*volume),
            },
            *secs,
        ))
    }
}

/// The gain of a sound item's `volume`, 1 when it gives none, within 0 and 1.
fn gain_of(volume: Option<f64>) -> f32 {
    #[allow(clippy::cast_possible_truncation)]
    let gain = volume.unwrap_or(1.0).clamp(0.0, 1.0) as f32;
    gain
}

/// Whether two sound items play the same: the same file, tone or synth, looping alike. A change of anything else of a
/// sound item, its volume among them, keeps it playing.
fn plays_alike(before: &HeldItem, after: &HeldItem) -> bool {
    match (&before.content, &after.content) {
        (
            HeldContent::Sound {
                hash,
                tone,
                synth,
                looped,
                ..
            },
            HeldContent::Sound {
                hash: hash_after,
                tone: tone_after,
                synth: synth_after,
                looped: looped_after,
                ..
            },
        ) => {
            hash == hash_after
                && tone == tone_after
                && synth == synth_after
                && looped == looped_after
        }
        _ => false,
    }
}

/// When a sound that plays `secs` seconds from `now` ends: at once when that cannot be counted, as for a length that
/// is no number, below 0, or past what an [`Instant`] holds.
fn ends_after(now: Instant, secs: f64) -> Instant {
    Duration::try_from_secs_f64(secs)
        .ok()
        .and_then(|length| now.checked_add(length))
        .unwrap_or(now)
}

/// A handle's state when the engine stopped its sound, or took back its placed play ([`Handle::stop`]).
const STOPPED: u8 = 1;

/// A handle's state when the device began its placed play ([`Handle::begin`]): it is committed, and is not taken back.
const BEGUN: u8 = 2;

/// What the engine and the source that plays one sound share as it plays: whether the engine stopped it, or the device
/// began it ([`STOPPED`], [`BEGUN`]), whether its source ran out, its gain, which the source reads at each sample, and
/// when the engine ends it.
#[derive(Debug)]
struct Shared {
    /// [`STOPPED`] and [`BEGUN`], as they are set.
    state: AtomicU8,
    ran_out: AtomicBool,
    /// The gain's bits, an `f32`'s.
    gain: AtomicU32,
    /// When the engine ends the sound; none while it loops.
    ends: Option<Instant>,
}

/// The handle of one sound as it plays, which the engine keeps and the output's source holds ([`Stoppable`]): the
/// engine stops the sound with it, and sets its gain; the source ends at the next sample it gives once it is stopped,
/// reads the gain at each, and marks the sound ended when it runs out, so that the engine ends it then.
#[derive(Debug, Clone)]
pub struct Handle(Arc<Shared>);

impl Handle {
    /// The handle of a sound of the gain `volume` that the engine ends at `ends`, none while it loops.
    pub fn new(volume: f32, ends: Option<Instant>) -> Self {
        Self(Arc::new(Shared {
            state: AtomicU8::new(0),
            ran_out: AtomicBool::new(false),
            gain: AtomicU32::new(volume.to_bits()),
            ends,
        }))
    }

    /// Stops the sound.
    pub fn stop(&self) {
        self.0.state.fetch_or(STOPPED, Ordering::AcqRel);
    }

    /// Whether the sound was stopped.
    pub fn stopped(&self) -> bool {
        self.0.state.load(Ordering::Acquire) & STOPPED != 0
    }

    /// Takes back a placed play that the device has not begun, which then never starts (canvas #55): answers whether
    /// it did. One the device began is committed, and is left as it is.
    pub fn take_back(&self) -> bool {
        self.0
            .state
            .compare_exchange(0, STOPPED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
            || self.stopped()
    }

    /// Begins a placed play on the device, as its timeline mixes its first sample: answers whether it may, as one
    /// taken back, or stopped, before then may not.
    fn begin(&self) -> bool {
        self.0
            .state
            .compare_exchange(0, BEGUN, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// Marks the sound's source run out: it gave its last sample.
    pub fn run_out(&self) {
        self.0.ran_out.store(true, Ordering::Relaxed);
    }

    /// Whether the sound's source ran out.
    pub fn ran_out(&self) -> bool {
        self.0.ran_out.load(Ordering::Relaxed)
    }

    /// The sound's gain now.
    pub fn gain(&self) -> f32 {
        f32::from_bits(self.0.gain.load(Ordering::Relaxed))
    }

    /// Sets the sound's gain, which its source applies from its next sample.
    pub fn set_gain(&self, volume: f32) {
        self.0.gain.store(volume.to_bits(), Ordering::Relaxed);
    }

    /// Whether a play of the sound that has not started by `now` must not start: it was stopped, or the engine has
    /// ended it.
    pub fn over(&self, now: Instant) -> bool {
        self.stopped() || self.0.ends.is_some_and(|ends| ends <= now)
    }
}

/// What plays the canvas's sounds: the sound device ([`Device`]), or nothing at all ([`Silent`]). The engine keeps each
/// sound's time itself, so an output only plays.
pub trait Output: Send + Sync {
    /// Plays `sound` from its start until it ends or its `handle` is stopped, opening the device first when it is not
    /// open, as the engine asks for it at `now`.
    fn play(&mut self, sound: Playable, handle: Handle, now: Instant);

    /// Plays `sound` from its start at the instant of `placement`, a clock's beat, until it ends or its `handle` is
    /// stopped, opening the device first when it is not open: a play whose handle is taken back before then never
    /// starts (canvas #55).
    fn place(&mut self, sound: Playable, handle: Handle, placement: Placement);

    /// The output's committed horizon at `now` (canvas #55): the instant up to which it has computed its samples, so
    /// that a placed play whose instant falls before it is in the device's buffer already. None while no device has
    /// asked for samples, as while it opens: nothing is committed then.
    fn horizon(&self, now: Instant) -> Option<Instant>;

    /// Closes the device, when it is open, which ends whatever it still plays.
    fn close(&mut self);

    /// The device, as `status` says it.
    fn device(&self) -> SoundDevice;

    /// How many placed plays the device dropped since the canvas started: those whose instants passed while it opened,
    /// older than the newest of them, and any placed more than [`LATE_START`] after its instant, which the engine never
    /// places ([`Timeline`]).
    fn dropped_late(&self) -> u64 {
        0
    }
}

/// When and how a play is placed ([`Output::place`]): its instant, the instant the canvas placed it at, by which its
/// lateness is judged ([`LATE_START`]), and the handle of the sound of its item it follows, which it ends at its own
/// sample where the device's timeline mixes that sound (canvas #55).
#[derive(Debug, Clone)]
pub struct Placement {
    /// The instant it starts at.
    pub at: Instant,
    /// The instant the canvas placed it at.
    pub placed: Instant,
    /// The handle of the sound of its item that plays, or is placed, before it, if any.
    pub replaces: Option<Handle>,
}

/// The committed horizon of an output that computes no samples, at `now` ([`SILENT_REQUEST`]).
pub fn silent_horizon(now: Instant) -> Option<Instant> {
    now.checked_add(SILENT_REQUEST)
}

/// One play a silent output was asked for ([`Silent::heard`]): when it starts, whether it was placed ahead or plays
/// at once, and what it plays.
#[derive(Debug, Clone, PartialEq)]
pub struct Heard {
    /// When it starts: a placed play's instant, or the engine's `now` as it asked for a play at once.
    pub at: Instant,
    /// Whether it was placed ahead, at a clock's beat.
    pub placed: bool,
    /// What it plays.
    pub what: Played,
}

/// The output of a canvas started for tests: it opens no device and plays nothing, and the engine keeps each sound's
/// time as it does with a device. It keeps a record of the plays it was asked for, each with when it starts, the
/// last [`MOST_HEARD`] of them ([`Silent::heard`]), and says each in the log at `info`, its instant in seconds since
/// the output was made, so that a test of a canvas reads the beats' times exactly, whatever its frames did. Its
/// committed horizon is [`SILENT_REQUEST`] ahead of now, as if a device had just asked for a request.
#[derive(Debug, Clone)]
pub struct Silent {
    /// The instant the log counts from.
    made: Instant,
    heard: Arc<Mutex<VecDeque<Heard>>>,
}

impl Default for Silent {
    fn default() -> Self {
        Self {
            made: Instant::now(),
            heard: Arc::default(),
        }
    }
}

impl Silent {
    /// The plays it was asked for, oldest first.
    #[cfg(test)]
    pub fn heard(&self) -> Vec<Heard> {
        self.heard
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }

    /// Keeps `heard` in the record, and says it in the log.
    fn keep(&self, heard: Heard) {
        let secs = heard.at.saturating_duration_since(self.made).as_secs_f64();
        if heard.placed {
            info!("silent output: {}, placed at {secs:.9} s", heard.what);
        } else {
            info!(
                "silent output: {}, played at once at {secs:.9} s",
                heard.what
            );
        }
        let mut kept = self.heard.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.len() >= MOST_HEARD {
            kept.pop_front();
        }
        kept.push_back(heard);
    }
}

impl Output for Silent {
    fn play(&mut self, sound: Playable, _: Handle, now: Instant) {
        // A canvas started for tests plays nothing aloud; the engine keeps the sound's time.
        self.keep(Heard {
            at: now,
            placed: false,
            what: sound.what,
        });
    }

    fn place(&mut self, sound: Playable, _: Handle, placement: Placement) {
        self.keep(Heard {
            at: placement.at,
            placed: true,
            what: sound.what,
        });
    }

    fn horizon(&self, now: Instant) -> Option<Instant> {
        silent_horizon(now)
    }

    fn close(&mut self) {
        // INTENTIONAL: there is no device to close.
    }

    fn device(&self) -> SoundDevice {
        SoundDevice::Silent
    }
}

/// How a play the engine was asked for went ([`Sounds::ask_at`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    /// It plays, from the start.
    Played,
    /// It stopped.
    Stopped,
    /// Nothing changed: a stop of a quiet sound.
    Nothing,
    /// It was refused, as the person has not allowed sound on its board, which then asks them, or as its board is
    /// archived: it makes no sound.
    Refused,
}

/// One sound as it plays.
#[derive(Debug)]
struct Voice {
    session: Id,
    board: Id,
    /// The sound item, as the board holds it now: a change of what it plays stops the sound ([`plays_alike`]).
    item: HeldItem,
    /// When it started.
    start: Instant,
    /// When it ends; none while it loops.
    ends: Option<Instant>,
    handle: Handle,
}

/// Which play of which pass of a clock's cue a placed play is (canvas #55): the clock of the session's board, its
/// epoch ([`crate::clocks::Run::epoch`]), the cue's place among its cues, the clock's travel at the pass, and the
/// action's place among the cue's actions. The frame that runs the cue's pass finds its placed plays by it.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayKey {
    /// The board's session.
    pub session: Id,
    /// The board.
    pub board: Id,
    /// The clock.
    pub clock: Id,
    /// The clock's epoch.
    pub epoch: u64,
    /// The cue's place among the clock's cues.
    pub cue: usize,
    /// The clock's travel from its base at the pass.
    pub travel: f64,
    /// The play's place among the cue's actions.
    pub action: usize,
}

/// A play of a cue placed ahead that has not started (canvas #55).
#[derive(Debug)]
struct Placed {
    key: PlayKey,
    /// The clock's timing and cuts it was placed at ([`Marks`]): at another timing it is taken back, unless the device
    /// has committed it, and at another count of cuts it is cut.
    marks: Marks,
    /// The sound item, as the board holds it now.
    item: HeldItem,
    /// The instant it starts at.
    start: Instant,
    /// When it ends; none while it loops.
    ends: Option<Instant>,
    handle: Handle,
}

/// How placing a cue's play went ([`Sounds::place_in`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placing {
    /// It is placed, to start at its instant.
    Placed,
    /// The same sound started at that very instant already, as when a press plays a sound and starts a clock whose
    /// first beat plays it: that is this play, and nothing more is placed. Only a sound that has started counts, so
    /// that two clocks that place one item at one instant each place it, and one that pauses leaves the other's.
    Same,
    /// The clock was declared anew, and a play its earlier epoch placed at this instant or later is still placed, which
    /// the device has committed ([`Sounds::settle`]): that covers this play, and nothing more is placed.
    Committed,
    /// It was placed already.
    Already,
    /// Its instant has passed by more than [`LATE_START`], or [`MAX_PLACED`] plays wait: it is left to the frame that
    /// runs its cue.
    Left,
    /// The item is no sound, or the person has not allowed sound on its board: nothing is placed.
    Nothing,
}

/// The canvas's sounds: what plays, on which board, until when; where the person allowed sound; and the output that
/// plays them ([`Output`]).
pub struct Sounds {
    output: Box<dyn Output>,
    /// What the settings file allows.
    settings: SoundSettings,
    /// The boards on which the person allowed sound, by session and board, until the canvas ends.
    allowed: HashSet<(Id, Id)>,
    /// The boards that tried to play a sound the person had not allowed, which ask them until they do.
    tried: HashSet<(Id, Id)>,
    /// The boards the person archived (canvas #33), which no one sees: none sounds, whatever the settings or a press
    /// allowed ([`Sounds::hush`]).
    hushed: HashSet<(Id, Id)>,
    /// The sounds that play, in the order they started.
    voices: Vec<Voice>,
    /// The plays of cues placed ahead that have not started, in the order of their instants (canvas #55).
    placed: Vec<Placed>,
    /// The plays placed ahead that have started, or that were the same as a sound that started at their instant,
    /// until the frame that runs their cue's pass passes over them ([`Sounds::take_placed`]) or their clock moves on
    /// ([`Sounds::settle`]).
    started: Vec<PlayKey>,
    /// How many placed plays the device has said it dropped as it opened, as the log last said it.
    late_said: u64,
    /// The boards whose placed plays a stop of their item, or a change of it, took back, which place again from where
    /// their clocks stand at the end of the frame ([`Sounds::take_again`]): a stop ends what plays, not the beats to
    /// come, and a changed item plays as it is now.
    again: Vec<(Id, Id)>,
    /// The sounds the engine ended at their time, each with when the device stops it ([`LINGER`]).
    lingering: Vec<(Instant, Handle)>,
    /// Since when nothing has played, while the device may be open; none while a sound plays, and once the device
    /// was closed for the quiet.
    quiet_since: Option<Instant>,
    /// The chimes (canvas #31): the kinds the person turned on, what agents' requests asked for in the frame, and the
    /// counts `status` reports. A chime plays through the output, and is no sound of a board's ([`Sounds::ring`]).
    pub chimes: Chimes,
    /// The synths' bakes (canvas #65), and what each board's synths ask for ([`Synths`]).
    pub synths: Synths,
}

impl fmt::Debug for Sounds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sounds")
            .field("device", &self.output.device())
            .field("settings", &self.settings)
            .field("allowed", &self.allowed)
            .field("tried", &self.tried)
            .field("hushed", &self.hushed)
            .field("voices", &self.voices)
            .field("placed", &self.placed)
            .field("started", &self.started)
            .field("lingering", &self.lingering)
            .field("quiet_since", &self.quiet_since)
            .field("chimes", &self.chimes)
            .field("synths", &self.synths)
            .finish()
    }
}

/// The sounds of a canvas that plays nothing aloud, sound allowed board by board: a test's.
impl Default for Sounds {
    fn default() -> Self {
        Self::new(Box::new(Silent::default()), SoundSettings::BoardByBoard)
    }
}

impl Sounds {
    /// The sounds of a canvas that plays them through `output`, with what its settings file allows.
    pub fn new(output: Box<dyn Output>, settings: SoundSettings) -> Self {
        Self {
            output,
            settings,
            allowed: HashSet::new(),
            tried: HashSet::new(),
            hushed: HashSet::new(),
            voices: Vec::new(),
            placed: Vec::new(),
            started: Vec::new(),
            late_said: 0,
            again: Vec::new(),
            lingering: Vec::new(),
            quiet_since: None,
            chimes: Chimes::default(),
            synths: Synths::default(),
        }
    }

    /// Whether the session's board may sound: it is not archived ([`Sounds::hush`]), and the settings allow every
    /// board, or the person allowed this one.
    pub fn allowed(&self, session: &Id, board: &Id) -> bool {
        let key = (session.clone(), board.clone());
        !self.hushed.contains(&key)
            && (self.settings == SoundSettings::Allowed || self.allowed.contains(&key))
    }

    /// Hushes the session's board, as the person archived it, or lets it sound again, as they brought it back (canvas
    /// #33): a board hushed plays nothing, not even from a press, and asks nothing. What plays on it the caller stops
    /// ([`Sounds::forget_board`]).
    pub fn hush(&mut self, session: &Id, board: &Id, hushed: bool) {
        let key = (session.clone(), board.clone());
        if hushed {
            self.tried.remove(&key);
            self.hushed.insert(key);
        } else {
            self.hushed.remove(&key);
        }
    }

    /// Whether the session's board asks the person to allow sound: it tried to play one before they had, and they have
    /// not since. It shows "This board tried to play a sound." under its title, with "Allow sound here".
    pub fn asks(&self, session: &Id, board: &Id) -> bool {
        !self.allowed(session, board) && self.tried.contains(&(session.clone(), board.clone()))
    }

    /// Allows sound on the session's board, as the person's press of its "Allow sound here", or of a sound, does.
    pub fn allow(&mut self, session: &Id, board: &Id) {
        let key = (session.clone(), board.clone());
        self.tried.remove(&key);
        if self.allowed.insert(key) {
            info!("board {session}/{board}: the person allows sound on it until the canvas ends");
        }
    }

    /// Whether the session's board's sound item `item` plays.
    pub fn sounding(&self, session: &Id, board: &Id, item: &Id) -> bool {
        self.voices.iter().any(|voice| {
            voice.session == *session && voice.board == *board && voice.item.id == *item
        })
    }

    /// The session's board's sound items that play, in the order they started.
    pub fn sounding_on(&self, session: &Id, board: &Id) -> Vec<Id> {
        self.voices
            .iter()
            .filter(|voice| voice.session == *session && voice.board == *board)
            .map(|voice| voice.item.id.clone())
            .collect()
    }

    /// What `board_get` says of the session's board's sound, for a board whose items, `items`, hold a sound; none for
    /// one that holds none.
    pub fn board(&self, session: &Id, board: &Id, items: &[HeldItem]) -> Option<BoardSound> {
        items
            .iter()
            .any(|item| matches!(item.content, HeldContent::Sound { .. }))
            .then(|| BoardSound {
                allowed: self.allowed(session, board),
                sounding: self.sounding_on(session, board),
            })
    }

    /// What `status` says of the canvas's sound, its chimes with it (canvas #31).
    pub fn status(&self) -> SoundStatus {
        SoundStatus {
            device: self.output.device(),
            settings: self.settings,
            chimes: Some(self.chimes.status()),
        }
    }

    /// Plays the chime that agents' requests asked for in this frame, at its end, at `now`, unless a rule passes it
    /// over ([`Chimes::take`]) (canvas #31).
    pub fn ring(&mut self, now: Instant) {
        if let Some(kind) = self.chimes.take(now) {
            self.chime(kind, now);
        }
    }

    /// Plays the chime `kind` at `now`, as [`Sounds::ring`] does and as the person's press of its "Play" in the menu
    /// does, whether or not it is on (canvas #31). It is the person's, no board's: it needs no consent, allows none,
    /// stops no sound and is not one of the [`MAX_SOUNDS`], has no item, and no `sounding` reads it. It opens the
    /// device as any sound does, and the quiet minute after which the device closes runs from its end, unless a sound
    /// of a board plays, whose own end it then runs from. It plays whole however long the device takes to open, as a
    /// chime is shorter than an open may take: its handle has no end, and its source ends it ([`Handle::over`]).
    pub fn chime(&mut self, kind: ChimeKind, now: Instant) {
        let ends = now.checked_add(crate::chimes::length(kind)).unwrap_or(now);
        let handle = Handle::new(CHIME_VOLUME, None);
        self.output.play(
            Playable {
                what: Played::Chime(kind),
                looped: false,
                volume: CHIME_VOLUME,
            },
            handle,
            now,
        );
        if self.voices.is_empty() && self.placed.is_empty() {
            self.quiet_since = self.quiet_since.max(Some(ends));
        }
    }

    /// Asks as [`Sounds::ask_at`] does, for a list of actions no cue ran, on a board whose state holds no value: a
    /// test's.
    #[cfg(test)]
    pub fn ask(
        &mut self,
        (who, direct): (Source, bool),
        (session, board): (&Id, &Id),
        item: &HeldItem,
        transport: SoundTransport,
        now: Instant,
    ) -> Asked {
        self.ask_at(
            (who, direct),
            (session, board),
            (item, &State::new()),
            transport,
            now,
            None,
        )
    }

    /// What the session's board's sound item `item` plays, with how long it plays once, in seconds: a synth's note
    /// as the board's `values` ask for it now, its bake started when it has not been ([`Synths::wanted`]); none for an
    /// item that is no sound.
    fn playable(
        &mut self,
        (session, board): (&Id, &Id),
        item: &HeldItem,
        values: &State,
    ) -> Option<(Playable, f64)> {
        if let HeldContent::Sound {
            synth: Some(synth),
            looped,
            volume,
            ..
        } = &item.content
        {
            let (key, bake, at) = self
                .synths
                .wanted((session, board, &item.id), synth, values);
            return Some((
                Playable {
                    what: Played::Baked { key, bake },
                    looped: *looped,
                    volume: gain_of(*volume),
                },
                at.length(),
            ));
        }
        Playable::of(item)
    }

    /// When a play of `playable`, `secs` long, that starts at `from` ends: none while it loops, and none for a synth's
    /// note on the sound device, which may wait for its bake, plays whole however late that makes it, and ends as its
    /// source runs out ([`Stoppable`]). The silent output plays nothing, and keeps every sound's time, a note's too.
    fn ends_of(&self, playable: &Playable, from: Instant, secs: f64) -> Option<Instant> {
        let runs_out = matches!(playable.what, Played::Baked { .. })
            && self.output.device() != SoundDevice::Silent;
        (!playable.looped && !runs_out).then(|| ends_after(from, secs))
    }

    /// Plays, stops or flips the sound item `item` of the session's board, whose state holds `values`, as `transport`
    /// says, at `now`, for `who`, `direct` when it comes from a direct press rather than from a `when`: a synth's note
    /// plays as those values ask for it ([`Sounds::playable`]). A play from the person's or the
    /// stand-in's direct press allows sound on the board first, and any other play is refused on a board the person
    /// has not allowed it on, a `when`'s whatever set it off. A sound that plays starts again from the start; one past
    /// the cap of [`MAX_SOUNDS`] stops the one that started first. An item that is no sound does nothing. A length that
    /// cannot be counted ends the sound at once ([`ends_after`]). A stop stops the item's sounds that started before it
    /// acts (canvas #55): at `now`, those that play, and the plays placed whose instant has come, which sound already,
    /// as voices, never placed again; or, for a list of actions that a clock's cue ran on the beat whose instant is
    /// `beat`, when it is known, as of that instant ([`Sounds::stop_item`]).
    pub fn ask_at(
        &mut self,
        (who, direct): (Source, bool),
        (session, board): (&Id, &Id),
        (item, values): (&HeldItem, &State),
        transport: SoundTransport,
        now: Instant,
        beat: Option<Instant>,
    ) -> Asked {
        if !matches!(item.content, HeldContent::Sound { .. }) {
            return Asked::Nothing;
        }
        let at = self.voices.iter().position(|voice| {
            voice.session == *session && voice.board == *board && voice.item.id == item.id
        });
        if !transport.plays(at.is_some()) {
            return self.stop_item((session, board), &item.id, now, beat);
        }
        if self.hushed.contains(&(session.clone(), board.clone())) {
            debug!(
                "board {session}/{board} is archived, and its sound `{}` makes no sound",
                item.id
            );
            return Asked::Refused;
        }
        let pressed = direct && matches!(who, Source::Person | Source::StandIn);
        if pressed {
            self.allow(session, board);
        } else if !self.allowed(session, board) {
            if self.tried.insert((session.clone(), board.clone())) {
                let by = match who {
                    Source::Person | Source::StandIn => {
                        format!("a `when` that {} set off", who.who())
                    }
                    Source::Agent | Source::Clock => who.who().to_owned(),
                };
                info!(
                    "board {session}/{board}: {by} played the sound `{}` before the person allowed sound on the \
                     board; it makes no sound, and the board asks them",
                    item.id
                );
            }
            return Asked::Refused;
        }
        let Some((playable, secs)) = self.playable((session, board), item, values) else {
            return Asked::Nothing;
        };
        if let Some(at) = at {
            let voice = self.voices.remove(at);
            voice.handle.stop();
        }
        while self.voices.len() >= MAX_SOUNDS {
            let first = self.voices.remove(0);
            first.handle.stop();
            debug!(
                "board {}/{}: the sound `{}` stops, as a sound past the {MAX_SOUNDS} that play at once started",
                first.session, first.board, first.item.id
            );
        }
        let ends = self.ends_of(&playable, now, secs);
        let handle = Handle::new(playable.volume, ends);
        self.output.play(playable, handle.clone(), now);
        self.voices.push(Voice {
            session: session.clone(),
            board: board.clone(),
            item: item.clone(),
            start: now,
            ends,
            handle,
        });
        self.quiet_since = None;
        Asked::Played
    }

    /// Stops the session's board's sound item `item` at `now` (canvas #55). A stop a cue ran acts as of its `beat`: it
    /// stops what started before that instant, and takes back nothing placed at or after it, so that a cue's stop
    /// never ends a play placed on its own beat. Any other stop acts as of `now`: it stops what plays; a play placed
    /// whose instant has come sounds already, and is stopped as a sound that plays, its pass kept as started, never
    /// placed again; one before the committed horizon is in the device's buffer, and is kept; and one past it is taken
    /// back, and placed again from where its clock stands at the end of the frame ([`Sounds::take_again`]): a stop ends
    /// what plays, not the beats to come.
    fn stop_item(
        &mut self,
        (session, board): (&Id, &Id),
        item: &Id,
        now: Instant,
        beat: Option<Instant>,
    ) -> Asked {
        let before = |start: Instant| match beat {
            Some(beat) => start < beat.min(now),
            None => start <= now,
        };
        let horizon = self.output.horizon(now);
        let mut stopped = 0;
        let mut taken = 0;
        let mut at = 0;
        while at < self.placed.len() {
            let placed = &self.placed[at];
            if placed.key.session != *session
                || placed.key.board != *board
                || placed.item.id != *item
            {
                at += 1;
                continue;
            }
            if before(placed.start) {
                let placed = self.placed.remove(at);
                placed.handle.stop();
                self.started.push(placed.key);
                stopped += 1;
            } else if beat.is_none()
                && !horizon.is_some_and(|horizon| placed.start < horizon)
                && placed.handle.take_back()
            {
                self.placed.remove(at);
                taken += 1;
            } else {
                at += 1;
            }
        }
        if taken > 0 {
            self.again.push((session.clone(), board.clone()));
        }
        while let Some(at) = self.voices.iter().position(|voice| {
            voice.session == *session
                && voice.board == *board
                && voice.item.id == *item
                && before(voice.start)
        }) {
            self.stop_at(at, now);
            stopped += 1;
        }
        if stopped + taken > 0 {
            Asked::Stopped
        } else {
            Asked::Nothing
        }
    }

    /// Places the play `key` of a cue's pass, of the sound item `item` of its board, at its clock's `marks`, to start
    /// at `at`, as of `now` (canvas #55): the output plays it from its start at that instant, and the engine starts it
    /// then as a sound that plays ([`Sounds::tick`]), with its time from there. It counts as the clock's: on a board
    /// the person has not allowed sound on, nothing is placed, and the cue's frame refuses its play as before. A play
    /// of a sound that started at that very instant already, as when a press plays a sound and starts the clock whose
    /// first beat plays it, is that play ([`Placing::Same`]); one that a play of the clock's earlier epoch, committed
    /// on the device, covers is that play ([`Placing::Committed`]). One whose instant has passed by more than
    /// [`LATE_START`], or past [`MAX_PLACED`] that wait, is left to the frame that runs its cue. The play carries the
    /// handle of the sound of its item before it, which the device ends at the play's own sample. A synth's note plays
    /// as the board's `values` ask for it as it is placed ([`Sounds::playable`]).
    pub fn place_in(
        &mut self,
        (key, marks): (PlayKey, Marks),
        (item, values): (&HeldItem, &State),
        at: Instant,
        now: Instant,
    ) -> Placing {
        if self.started.contains(&key) || self.placed.iter().any(|placed| placed.key == key) {
            return Placing::Already;
        }
        if !matches!(item.content, HeldContent::Sound { .. }) {
            return Placing::Nothing;
        }
        if !self.allowed(&key.session, &key.board) {
            return Placing::Nothing;
        }
        let of_it = |session: &Id, board: &Id, held: &HeldItem| {
            *session == key.session && *board == key.board && held.id == item.id
        };
        if self
            .voices
            .iter()
            .any(|voice| of_it(&voice.session, &voice.board, &voice.item) && voice.start == at)
        {
            self.started.push(key);
            return Placing::Same;
        }
        let covered = self.placed.iter().any(|placed| {
            placed.key.session == key.session
                && placed.key.board == key.board
                && placed.key.clock == key.clock
                && placed.key.epoch < key.epoch
                && placed
                    .start
                    .checked_add(SAME_BEAT)
                    .is_some_and(|last| at <= last)
        });
        if covered {
            self.started.push(key);
            return Placing::Committed;
        }
        let late = at.checked_add(LATE_START).is_some_and(|late| late < now);
        if late || self.placed.len() >= MAX_PLACED {
            debug!(
                "board {}/{}: a play of the sound `{}` by a cue of the clock `{}` is left to the cue's frame, as {}",
                key.session,
                key.board,
                item.id,
                key.clock,
                if late {
                    "its beat has passed"
                } else {
                    "too many plays wait"
                }
            );
            return Placing::Left;
        }
        let replaces = self
            .voices
            .iter()
            .filter(|voice| of_it(&voice.session, &voice.board, &voice.item))
            .map(|voice| (voice.start, &voice.handle))
            .chain(
                self.placed
                    .iter()
                    .filter(|placed| of_it(&placed.key.session, &placed.key.board, &placed.item))
                    .map(|placed| (placed.start, &placed.handle)),
            )
            .filter(|(start, _)| *start <= at)
            .max_by_key(|(start, _)| *start)
            .map(|(_, handle)| handle.clone());
        let Some((playable, secs)) = self.playable((&key.session, &key.board), item, values) else {
            return Placing::Nothing;
        };
        let ends = self.ends_of(&playable, at, secs);
        let handle = Handle::new(playable.volume, ends);
        self.output.place(
            playable,
            handle.clone(),
            Placement {
                at,
                placed: now,
                replaces,
            },
        );
        let index = self.placed.partition_point(|placed| placed.start <= at);
        self.placed.insert(
            index,
            Placed {
                key,
                marks,
                item: item.clone(),
                start: at,
                ends,
                handle,
            },
        );
        self.quiet_since = None;
        Placing::Placed
    }

    /// Places as [`Sounds::place_in`] does, on a board whose state holds no value: a test's.
    #[cfg(test)]
    pub fn place(
        &mut self,
        (key, marks): (PlayKey, Marks),
        item: &HeldItem,
        at: Instant,
        now: Instant,
    ) -> Placing {
        self.place_in((key, marks), (item, &State::new()), at, now)
    }

    /// Whether the play `key` of a cue's pass was placed ahead, as the frame that runs the pass asks, which then
    /// passes over it: once it has started, the engine forgets it.
    pub fn take_placed(&mut self, key: &PlayKey) -> bool {
        if let Some(at) = self.started.iter().position(|started| started == key) {
            self.started.swap_remove(at);
            return true;
        }
        self.placed.iter().any(|placed| placed.key == *key)
    }

    /// The boards whose placed plays a stop or a changed item took back since the last call, each once, to place
    /// again from where their clocks stand ([`Boards::place_ahead`]).
    pub fn take_again(&mut self) -> Vec<(Id, Id)> {
        let mut again = std::mem::take(&mut self.again);
        again.sort();
        again.dedup();
        again
    }

    /// Whether a play of the session's board's sound item `item` is placed ahead and has not started.
    pub fn placed_of(&self, session: &Id, board: &Id, item: &Id) -> bool {
        self.placed.iter().any(|placed| {
            placed.key.session == *session && placed.key.board == *board && placed.item.id == *item
        })
    }

    /// Whether the session's board holds a play placed ahead, or a pass of a cue whose placed play started: one that
    /// holds neither has nothing to settle ([`Sounds::settle`]).
    pub fn holds(&self, session: &Id, board: &Id) -> bool {
        self.placed
            .iter()
            .any(|placed| placed.key.session == *session && placed.key.board == *board)
            || self
                .started
                .iter()
                .any(|key| key.session == *session && key.board == *board)
    }

    /// Cuts the placed plays that `which` picks, committed or not: their handles are stopped, so that the output
    /// never starts them, or ends them at their next sample. Answers how many.
    fn cut(&mut self, which: impl Fn(&Placed) -> bool) -> usize {
        let before = self.placed.len();
        self.placed.retain(|placed| {
            let cut = which(placed);
            if cut {
                placed.handle.stop();
            }
            !cut
        });
        before - self.placed.len()
    }

    /// Follows the clocks of the session's board as they stand at `now`, each by its name with its [`Marks`] as
    /// `clocks` gives them, none for a clock the board declares no more (canvas #55). A placed play that has not
    /// started by `now` is cut when its clock is gone, or was played, paused or sought since it was placed; and taken
    /// back when its clock's timing changed otherwise, as by a change of tempo or a new declaration, unless the device
    /// has committed it: one before the output's committed horizon ([`Output::horizon`]), or that the device began,
    /// is in its buffer already, and keeps its instant and its pass, so that it is not placed a second time. The
    /// passes of an earlier epoch are forgotten. The board places again from where its clocks stand at the end of the
    /// frame.
    pub fn settle(
        &mut self,
        (session, board): (&Id, &Id),
        clocks: impl Fn(&Id) -> Option<Marks>,
        now: Instant,
    ) {
        let of_board = |placed: &Placed| {
            placed.key.session == *session && placed.key.board == *board && placed.start > now
        };
        let cut = self.cut(|placed| {
            of_board(placed)
                && clocks(&placed.key.clock).is_none_or(|marks| marks.cuts != placed.marks.cuts)
        });
        let horizon = self.output.horizon(now);
        let before = self.placed.len();
        self.placed.retain(|placed| {
            let moved = of_board(placed)
                && clocks(&placed.key.clock)
                    .is_some_and(|marks| marks.timing != placed.marks.timing);
            let committed = horizon.is_some_and(|horizon| placed.start < horizon);
            !(moved && !committed && placed.handle.take_back())
        });
        let taken = before - self.placed.len();
        if cut + taken > 0 {
            debug!(
                "board {session}/{board}: {cut} plays placed ahead are cut, and {taken} taken back, as their clock \
                 moved or changed"
            );
        }
        self.started.retain(|key| {
            key.session != *session
                || key.board != *board
                || clocks(&key.clock).is_some_and(|marks| marks.epoch == key.epoch)
        });
    }

    /// Forgets the passes of the session's board's clock `clock` in its `epoch` before the travel `checked`, which the
    /// frames have run or passed over, whose placed plays have started (canvas #55).
    pub fn forget_run(
        &mut self,
        (session, board, clock): (&Id, &Id, &Id),
        epoch: u64,
        checked: f64,
    ) {
        self.started.retain(|key| {
            key.session != *session
                || key.board != *board
                || key.clock != *clock
                || key.epoch != epoch
                || key.travel >= checked
        });
    }

    /// Stops the sound at `at` of those that play, at `now`.
    fn stop_at(&mut self, at: usize, now: Instant) {
        let voice = self.voices.remove(at);
        voice.handle.stop();
        if self.voices.is_empty() {
            self.quiet_since = Some(now);
        }
    }

    /// Follows a new revision of the session's board, whose items are now `items`, at `now`: a sound whose item is
    /// gone, is no longer a sound, or plays something else, its `hash`, its `tone` or its `loop` changed, stops
    /// ([`plays_alike`]); any other keeps playing, with its item as it is now, and its gain the item's `volume`, which
    /// its source applies as it plays. A play placed ahead is kept with its new gain alike, or else cut when the device
    /// has committed it ([`Output::horizon`]), its pass then kept as started, never placed again; and taken back
    /// otherwise, to be placed again as the item is now.
    pub fn keep_board(&mut self, session: &Id, board: &Id, items: &[HeldItem], now: Instant) {
        let horizon = self.output.horizon(now);
        let mut at = 0;
        while at < self.placed.len() {
            let placed = &mut self.placed[at];
            if placed.key.session != *session || placed.key.board != *board {
                at += 1;
                continue;
            }
            match items.iter().find(|held| held.id == placed.item.id) {
                Some(held) if plays_alike(&placed.item, held) => {
                    if let HeldContent::Sound { volume, .. } = &held.content {
                        placed.handle.set_gain(gain_of(*volume));
                    }
                    placed.item = held.clone();
                    at += 1;
                }
                _ => {
                    let placed = self.placed.remove(at);
                    let committed = horizon.is_some_and(|horizon| placed.start < horizon)
                        || !placed.handle.take_back();
                    placed.handle.stop();
                    if committed {
                        self.started.push(placed.key);
                    } else {
                        self.again.push((session.clone(), board.clone()));
                    }
                }
            }
        }
        let mut at = 0;
        while at < self.voices.len() {
            let voice = &mut self.voices[at];
            if voice.session != *session || voice.board != *board {
                at += 1;
                continue;
            }
            match items.iter().find(|held| held.id == voice.item.id) {
                Some(held) if plays_alike(&voice.item, held) => {
                    if let HeldContent::Sound { volume, .. } = &held.content {
                        voice.handle.set_gain(gain_of(*volume));
                    }
                    voice.item = held.clone();
                    at += 1;
                }
                _ => {
                    debug!(
                        "board {session}/{board}: the sound `{}` stops, as its item was removed or plays something \
                         else",
                        voice.item.id
                    );
                    self.stop_at(at, now);
                }
            }
        }
    }

    /// Stops the sounds of the session's board, which is removed, at `now`, cuts what is placed of them, and forgets
    /// that the person allowed sound on it: a board made again with its id is a new board.
    pub fn forget_board(&mut self, session: &Id, board: &Id, now: Instant) {
        self.cut(|placed| placed.key.session == *session && placed.key.board == *board);
        self.started
            .retain(|key| key.session != *session || key.board != *board);
        while let Some(at) = self
            .voices
            .iter()
            .position(|voice| voice.session == *session && voice.board == *board)
        {
            self.stop_at(at, now);
        }
        let key = (session.clone(), board.clone());
        self.allowed.remove(&key);
        self.tried.remove(&key);
        self.synths.forget_board(session, board);
    }

    /// Follows the synths of the session's board at its `revision`, whose items are `items` and whose state holds
    /// `values` (canvas #65): when either changed since it last did, each synth's note is baked as they ask for it, if
    /// it is not, and the bakes no synth asks for any longer are let go ([`Synths::follow`]).
    pub fn follow_synths(
        &mut self,
        (session, board): (&Id, &Id),
        revision: u64,
        items: &[HeldItem],
        values: &State,
    ) {
        self.synths
            .follow((session, board), revision, items, values);
    }

    /// Starts, as sounds that play, the plays placed ahead whose instant has come by `now`, each stopping the sound of
    /// its item that plays, and the one that started first past [`MAX_SOUNDS`]; ends the sounds whose time has come,
    /// those whose source ran out, and those the device dropped as it opened; stops on the device, [`LINGER`] after its
    /// end, each sound ended at its time, at once on an output that is silent; and closes the device once nothing has
    /// played, nor waits to, for [`QUIET`]. Answers whether a sound ended.
    pub fn tick(&mut self, now: Instant) -> bool {
        let mut started = false;
        while self
            .placed
            .first()
            .is_some_and(|placed| placed.start <= now)
        {
            let placed = self.placed.remove(0);
            if let Some(at) = self.voices.iter().position(|voice| {
                voice.session == placed.key.session
                    && voice.board == placed.key.board
                    && voice.item.id == placed.item.id
            }) {
                self.voices.remove(at).handle.stop();
            }
            while self.voices.len() >= MAX_SOUNDS {
                self.voices.remove(0).handle.stop();
            }
            self.voices.push(Voice {
                session: placed.key.session.clone(),
                board: placed.key.board.clone(),
                item: placed.item,
                start: placed.start,
                ends: placed.ends,
                handle: placed.handle,
            });
            self.started.push(placed.key);
            started = true;
        }
        if started {
            self.quiet_since = None;
        }
        let dropped = self.output.dropped_late();
        if dropped > self.late_said {
            warn!(
                "{} plays placed at a clock's beat came due while the sound device opened, older than the newest of \
                 them, or came too late, and were dropped; {dropped} since the canvas started",
                dropped - self.late_said
            );
            self.late_said = dropped;
        }
        let before = self.voices.len();
        let mut last_end = None;
        let lingers = self.output.device() != SoundDevice::Silent;
        let lingering = &mut self.lingering;
        self.voices.retain(|voice| {
            if voice.handle.ran_out() || voice.handle.stopped() {
                last_end = last_end.max(Some(now));
                return false;
            }
            match voice.ends {
                Some(ends) if ends <= now => {
                    last_end = last_end.max(Some(ends));
                    if lingers {
                        lingering.push((
                            ends.checked_add(LINGER).unwrap_or(ends),
                            voice.handle.clone(),
                        ));
                    } else {
                        voice.handle.stop();
                    }
                    false
                }
                _ => true,
            }
        });
        self.lingering.retain(|(at, handle)| {
            let due = *at <= now;
            if due {
                handle.stop();
            }
            !due
        });
        let ended = self.voices.len() != before;
        if ended && self.voices.is_empty() {
            self.quiet_since = last_end;
        }
        // Plays placed and taken back again leave the device open with nothing to end: the quiet runs from now.
        if self.voices.is_empty() && self.placed.is_empty() && self.quiet_since.is_none() {
            self.quiet_since = Some(now);
        }
        if self.voices.is_empty()
            && self.placed.is_empty()
            && let Some(since) = self.quiet_since
            && now.saturating_duration_since(since) >= QUIET
        {
            self.quiet_since = None;
            if self.output.device() == SoundDevice::Open {
                debug!("nothing has played for a minute: the sound device closes");
                self.output.close();
            }
        }
        ended
    }

    /// When the canvas next needs a frame for its sounds: at the start of the first play placed ahead, at the end of
    /// the first to end, at the stop of the first that lingers on the device ([`LINGER`]), or, with none playing or
    /// placed and a device open, at the end of the quiet minute ([`QUIET`]); none while nothing waits. A sound whose
    /// source runs out wakes the canvas itself ([`Stoppable`]).
    pub fn next_wake(&self) -> Option<Instant> {
        let start = self.placed.first().map(|placed| placed.start);
        let end = self.voices.iter().filter_map(|voice| voice.ends).min();
        let linger = self.lingering.iter().map(|(at, _)| *at).min();
        let quiet = self.voices.is_empty() && self.placed.is_empty();
        let close = match (quiet, self.quiet_since) {
            (true, Some(since)) if self.output.device() == SoundDevice::Open => {
                since.checked_add(QUIET)
            }
            _ => None,
        };
        start
            .into_iter()
            .chain(end)
            .chain(linger)
            .chain(close)
            .min()
    }
}

/// Ends the sounds whose time has come, and closes the device after the quiet minute, at the start of a frame, so
/// that the frame shows them as they are ([`Sounds::tick`]); and bakes the synths' notes whose values changed in the
/// frames before (canvas #65, [`Boards::follow_synths`]).
pub fn tick(mut boards: ResMut<Boards>) {
    boards.follow_synths();
    boards.sounds.tick(Instant::now());
}

/// Wakes the canvas, at the end of each frame, through `waker`, when its sounds next need a frame
/// ([`Sounds::next_wake`]), as an idle canvas draws no frame of its own: its alarm, one thread named `sound-due`,
/// sleeps until then, and at least [`SOONEST_WAKE`] ([`Alarm`]). An earlier wake armed already stands, and the frame
/// it wakes looks again. While no sound plays and the device is closed, nothing wakes it.
pub fn wake_for_sounds(boards: Res<Boards>, mut alarm: Local<Option<Alarm>>, waker: Res<Waker>) {
    let Some(at) = boards.sounds.next_wake() else {
        return;
    };
    let now = Instant::now();
    let at = at.max(now.checked_add(SOONEST_WAKE).unwrap_or(now));
    let alarm = alarm.get_or_insert_with(|| Alarm::new("sound-due"));
    if let Err(error) = alarm.arm(at, &waker) {
        warn!("nothing wakes the canvas as its sounds end; the next call or input does: {error}");
    }
}

/// Where the settings file is: `symbios-canvas/settings.json` in `XDG_CONFIG_HOME` when it is an absolute path, or in
/// `~/.config`; none when neither is set.
pub fn settings_path(env: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    let absolute = |name: &str| {
        env(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let config = absolute("XDG_CONFIG_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".config")))?;
    Some(config.join("symbios-canvas").join("settings.json"))
}

/// What the settings file at `path` allows of sound, read as the canvas starts: `{"sound": "allowed"}` allows sound on
/// every board, and anything else leaves it board by board. Other keys are passed over. A file that is not there says
/// nothing; one that does not read, or whose `sound` is no word the canvas knows, leaves sound board by board, with why
/// for the log. The file is the person's: the canvas writes it only from the person's own change in the window's
/// "Chimes" menu, which sets its `chimes` and keeps every other key ([`crate::chimes::write_chimes`]), and an agent
/// never writes it.
pub fn read_settings(path: &Path) -> (SoundSettings, Option<String>) {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (SoundSettings::BoardByBoard, None);
        }
        Err(error) => {
            return (
                SoundSettings::BoardByBoard,
                Some(format!(
                    "the settings file {} does not read: {error}",
                    path.display()
                )),
            );
        }
    };
    let read: serde_json::Value = match serde_json::from_slice(&bytes) {
        Ok(read) => read,
        Err(error) => {
            return (
                SoundSettings::BoardByBoard,
                Some(format!(
                    "the settings file {} is not JSON: {error}",
                    path.display()
                )),
            );
        }
    };
    let Some(settings) = read.as_object() else {
        return (
            SoundSettings::BoardByBoard,
            Some(format!(
                "the settings file {} is no JSON object",
                path.display()
            )),
        );
    };
    match settings.get("sound") {
        None => (SoundSettings::BoardByBoard, None),
        Some(serde_json::Value::String(word)) if word == "allowed" => {
            (SoundSettings::Allowed, None)
        }
        Some(serde_json::Value::String(word)) if word == "board by board" => {
            (SoundSettings::BoardByBoard, None)
        }
        Some(other) => (
            SoundSettings::BoardByBoard,
            Some(format!(
                "the settings file {} gives `sound` as {other}, and the canvas knows \"allowed\" and \"board by \
                 board\"",
                path.display()
            )),
        ),
    }
}

/// The state of the device's thread, which `status` reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeviceState {
    /// It is being opened.
    Opening,
    /// It is open.
    Open,
    /// It did not open.
    Failed,
    /// It was closed.
    Closed,
}

/// What the engine asks of the device's thread.
enum Command {
    /// Play a sound until it ends or is stopped.
    Play(Playable, Handle),
    /// Play a sound from the instant its placement gives, until it ends or is stopped (canvas #55).
    Place(Playable, Handle, Placement),
    /// Close the device, and end, unless a play comes after it.
    Close,
    /// The bytes of the file of a hash, which a reading thread read, or why they could not be read: the plays that
    /// wait for them go on ([`Files`]).
    Read(String, Result<FileBytes, String>),
}

/// The thread that holds the device open: what it is asked, and how it stands. The engine sends it a play, and the
/// thread decides to close, each with `state` locked, so that no play is sent to a thread that has decided to end.
/// The thread holds only a weak handle of `commands`, to hand to the threads that read its files, so that it still ends
/// once the engine's device lets go of the link.
struct Link {
    commands: Arc<mpsc::Sender<Command>>,
    state: Arc<Mutex<DeviceState>>,
}

impl Link {
    fn state(&self) -> DeviceState {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What reads a sound's file from the store, by its hash, and checks it against its hash, on a reading thread of its
/// own ([`Serving::read_apart`]): never on the device's thread.
type ReadFile = Arc<dyn Fn(&str) -> Result<Vec<u8>, String> + Send + Sync>;

/// What opens the sound device: the default output of the person's machine ([`DefaultOutput`]), or a test's.
trait Opener: Send + Sync {
    /// Opens the device: what plays the sounds added to it until it is dropped, or why it did not open.
    fn open(&self) -> Result<Box<dyn Mixer>, String>;
}

/// An open sound device, which plays each sound added to it, together, until it is dropped.
trait Mixer {
    /// Plays `source` from now on, beside the others.
    fn add(&mut self, source: Stoppable);

    /// The channels and the sample rate the device plays.
    fn format(&self) -> (rodio::ChannelCount, rodio::SampleRate);

    /// Plays `timeline` beside the others, until the device is dropped: the placed sounds play through it.
    fn add_timeline(&mut self, timeline: Timeline);
}

/// The default output of the person's machine, through rodio.
struct DefaultOutput;

impl Opener for DefaultOutput {
    fn open(&self) -> Result<Box<dyn Mixer>, String> {
        let mut sink =
            rodio::DeviceSinkBuilder::open_default_sink().map_err(|error| error.to_string())?;
        sink.log_on_drop(false);
        Ok(Box::new(sink))
    }
}

impl Mixer for rodio::MixerDeviceSink {
    fn add(&mut self, source: Stoppable) {
        self.mixer().add(source);
    }

    fn format(&self) -> (rodio::ChannelCount, rodio::SampleRate) {
        (self.config().channel_count(), self.config().sample_rate())
    }

    fn add_timeline(&mut self, timeline: Timeline) {
        self.mixer().add(timeline);
    }
}

/// The sound device of the person's machine, its default output, through rodio. It is opened at the first play, on a
/// thread of its own, which holds it until it is closed: opening one took 15 to 91 ms on the owner's machine, too
/// long for a frame. The plays that come while it opens wait for it, in their order, those that come after a close
/// too, so that no second thread opens it while one does; a play whose sound has ended or been stopped by the time it
/// opens does not play late ([`Handle::over`]). A device that does not open plays nothing, the log says why once, and
/// the next play tries again. A file is read from the store once for all the sounds that play it, on a thread of its
/// own, and decoded as it plays, so that neither the frame nor the device's thread reads it ([`Files`]).
pub struct Device {
    read: ReadFile,
    opener: Arc<dyn Opener>,
    /// What wakes the canvas as a sound's source runs out.
    wake: Option<Waker>,
    link: Option<Link>,
    /// How many placed plays the device's timelines dropped as it opened ([`Timeline`]).
    late: Arc<AtomicU64>,
    /// What the timeline of the device open now publishes, by which the engine knows its committed horizon.
    published: Arc<Published>,
}

impl Device {
    /// The device, closed, which plays files from `store`, and wakes the canvas through `waker` as a sound runs out.
    pub fn new(store: Store, waker: Waker) -> Self {
        let read: ReadFile = Arc::new(move |hash: &str| {
            store.get(hash).map_err(|error| {
                format!("the sound `{hash}` could not be read from the store: {error}")
            })
        });
        Self::with_opener(read, Arc::new(DefaultOutput), Some(waker))
    }

    /// The device, closed, which `opener` opens, and which reads files with `read`.
    fn with_opener(read: ReadFile, opener: Arc<dyn Opener>, wake: Option<Waker>) -> Self {
        Self {
            read,
            opener,
            wake,
            link: None,
            late: Arc::default(),
            published: Arc::default(),
        }
    }

    /// Opens the device on a thread of its own; `said` when the last try failed and the log said why already.
    fn open(&mut self, said: bool) -> Option<&Link> {
        let (commands, asked) = mpsc::channel();
        let commands = Arc::new(commands);
        let state = Arc::new(Mutex::new(DeviceState::Opening));
        let serving = Serving {
            read: Arc::clone(&self.read),
            back: Arc::downgrade(&commands),
            opener: Arc::clone(&self.opener),
            wake: self.wake.clone(),
            state: Arc::clone(&state),
            late: Arc::clone(&self.late),
            published: Arc::clone(&self.published),
        };
        let spawned = thread::Builder::new()
            .name("sound-device".into())
            .spawn(move || serving.serve(&asked, said));
        match spawned {
            Ok(_) => {
                self.link = Some(Link { commands, state });
                self.link.as_ref()
            }
            Err(error) => {
                warn!("the sound device's thread does not start, and nothing sounds: {error}");
                None
            }
        }
    }
}

impl Device {
    /// Sends `command` to the device's thread, opening the device first when it is not open.
    fn send(&mut self, command: Command) {
        let mut command = command;
        let mut said = false;
        if let Some(link) = &self.link {
            let state = link.state.lock().unwrap_or_else(PoisonError::into_inner);
            match *state {
                // A thread that opens the device, or holds it open, takes the play, even after a close it was sent:
                // it has not decided to end while its state says so.
                DeviceState::Opening | DeviceState::Open => match link.commands.send(command) {
                    Ok(()) => return,
                    Err(mpsc::SendError(back)) => command = back,
                },
                DeviceState::Failed => said = true,
                DeviceState::Closed => {}
            }
        }
        if let Some(link) = self.open(said) {
            // INTENTIONAL: a thread that ends at once failed to open the device, and said why.
            let _ = link.commands.send(command);
        }
    }
}

impl Output for Device {
    fn play(&mut self, sound: Playable, handle: Handle, _: Instant) {
        self.send(Command::Play(sound, handle));
    }

    fn place(&mut self, sound: Playable, handle: Handle, placement: Placement) {
        self.send(Command::Place(sound, handle, placement));
    }

    fn horizon(&self, _: Instant) -> Option<Instant> {
        let open = self.link.as_ref().map(Link::state) == Some(DeviceState::Open);
        open.then(|| self.published.horizon()).flatten()
    }

    fn close(&mut self) {
        if let Some(link) = &self.link {
            // INTENTIONAL: a thread that has ended holds no device.
            let _ = link.commands.send(Command::Close);
        }
    }

    fn device(&self) -> SoundDevice {
        match self.link.as_ref().map(Link::state) {
            Some(DeviceState::Opening | DeviceState::Open) => SoundDevice::Open,
            Some(DeviceState::Failed) => SoundDevice::Failed,
            Some(DeviceState::Closed) | None => SoundDevice::Closed,
        }
    }

    fn dropped_late(&self) -> u64 {
        self.late.load(Ordering::Relaxed)
    }
}

/// What the device's thread works with: how it reads a file, how it opens the device, what wakes the canvas as a
/// sound runs out, and its state, which `status` reads.
struct Serving {
    read: ReadFile,
    /// Where a reading thread sends the bytes it read: the thread's own commands, held weakly, so that the thread
    /// still ends once the engine's device lets go of them ([`Link`]).
    back: Weak<mpsc::Sender<Command>>,
    opener: Arc<dyn Opener>,
    wake: Option<Waker>,
    state: Arc<Mutex<DeviceState>>,
    /// How many placed plays the timeline dropped as the device opened.
    late: Arc<AtomicU64>,
    /// What the timeline publishes for the engine.
    published: Arc<Published>,
}

impl Serving {
    fn set(&self, now: DeviceState) {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = now;
    }

    /// The device's thread: opens the device, says how it went in its state, then plays each sound it is asked, until
    /// it is asked to close it with no play asked after that. One that does not open ends, and the log says why,
    /// unless `said` says it did already.
    fn serve(self, asked: &mpsc::Receiver<Command>, said: bool) {
        let began = Instant::now();
        let mut mixer = match self.opener.open() {
            Ok(mixer) => mixer,
            Err(error) => {
                if !said {
                    warn!(
                        "the sound device does not open, and nothing sounds; the next play tries again: {error}"
                    );
                }
                self.set(DeviceState::Failed);
                // The plays sent to it end at once, as nothing sounds: a synth's note among them, which ends only as
                // its source runs out.
                for command in asked.try_iter() {
                    if let Command::Play(_, handle) | Command::Place(_, handle, _) = &command {
                        self.not_played(handle);
                    }
                }
                return;
            }
        };
        debug!(
            "the sound device is open, in {:.1} ms",
            began.elapsed().as_secs_f64() * 1000.0
        );
        self.set(DeviceState::Open);
        // The timeline that plays the placed sounds, each at its own sample, from now until the device closes; it
        // hands back the sounds it has done with, for this thread to drop, as dropping one may free a file's bytes,
        // and the moves of its line, for this thread to log as the next command comes, as its own thread may not.
        let format = mixer.format();
        let (cue, cued) = mpsc::channel();
        let (spend, spent) = mpsc::sync_channel(MAX_PLACED + MAX_SOUNDS);
        let (tell, told) = mpsc::sync_channel(MOST_MOVES);
        mixer.add_timeline(
            Timeline::new(
                format,
                cued,
                Arc::new(Instant::now),
                (Arc::clone(&self.late), Arc::clone(&self.published)),
                spend,
            )
            .telling(tell),
        );
        let log_moves = || told.try_iter().for_each(|moved| debug!("{moved}"));
        let mut files = Files::default();
        let mut pending = None;
        loop {
            let command = match pending.take() {
                Some(command) => command,
                None => match asked.recv() {
                    Ok(command) => command,
                    Err(mpsc::RecvError) => break,
                },
            };
            spent.try_iter().for_each(drop);
            log_moves();
            match command {
                Command::Play(..) | Command::Place(..) => {
                    if let Some((command, bytes)) = self.gather(&mut files, command) {
                        self.run(&mut *mixer, (&cue, format), command, bytes);
                    }
                }
                Command::Read(hash, read) => {
                    self.deliver(&mut *mixer, (&cue, format), &mut files, hash, read);
                }
                Command::Close => {
                    // The engine closes once nothing plays: a play that waits for its file and is over by now waits
                    // no more.
                    files.forget_over(Instant::now());
                    let closed = loop {
                        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                        match asked.try_recv() {
                            // Bytes read for plays that wait: they go on, without the state held, as the engine
                            // reads it every frame, and the close is decided after them.
                            Ok(Command::Read(hash, read)) => {
                                drop(state);
                                self.deliver(&mut *mixer, (&cue, format), &mut files, hash, read);
                            }
                            // A play that came after the close, as the device opened or played, keeps it open.
                            Ok(after) => {
                                pending = Some(after);
                                break false;
                            }
                            Err(_) => {
                                *state = DeviceState::Closed;
                                break true;
                            }
                        }
                    };
                    if closed {
                        break;
                    }
                }
            }
        }
        let waited = files.waiting();
        if waited > 0 {
            debug!(
                "{waited} sounds that waited for their files' bytes do not play: the sound device closed"
            );
        }
        drop(mixer);
        spent.try_iter().for_each(drop);
        log_moves();
        self.set(DeviceState::Closed);
    }

    /// `command`, a play or a placed play, with the bytes of its file when it plays one and they are here: none when
    /// they are being read, and the command waits for them in `files` ([`Files`]), its file's read started on a thread
    /// of its own if no other command started it. So the device's thread never reads, hashes or copies a file, and a
    /// command after it does not wait for it. A command whose sound is over by now needs no bytes: it goes on at once,
    /// to be passed over.
    fn gather(&self, files: &mut Files, command: Command) -> Option<(Command, Option<FileBytes>)> {
        let (Command::Play(sound, handle) | Command::Place(sound, handle, _)) = &command else {
            return Some((command, None));
        };
        let (hash, bake) = match &sound.what {
            Played::File { hash, .. } => (hash, None),
            Played::Baked { key, bake } => (key, Some(Arc::clone(bake))),
            Played::Tone(_) | Played::Chime(_) => return Some((command, None)),
        };
        if handle.over(Instant::now()) {
            return Some((command, None));
        }
        if let Some(bytes) = files.held(hash) {
            return Some((command, Some(bytes)));
        }
        // A synth's note baked by now plays at once, without a thread to wait on.
        if let Some(Ok(bytes)) = bake.as_ref().and_then(|bake| bake.ready()) {
            files.keep(hash, &bytes);
            return Some((command, Some(bytes)));
        }
        if let Some((_, waiting)) = files.reading.get_mut(hash) {
            waiting.push(command);
            return None;
        }
        let hash = hash.clone();
        match self.read_apart(&hash, bake) {
            Ok(()) => {
                files.reading.insert(hash, (Instant::now(), vec![command]));
            }
            Err(why) => {
                warn!("a sound does not play: {why}");
                self.not_played(handle);
            }
        }
        None
    }

    /// Ends the sound of `handle`, which does not play: marks it run out, so that the engine ends it in the frame this
    /// wakes, a synth's note among them, which has no end of its own on the device ([`Sounds::ends_of`]).
    fn not_played(&self, handle: &Handle) {
        handle.run_out();
        if let Some(wake) = &self.wake {
            wake.wake();
        }
    }

    /// Reads the file `hash` on a thread of its own, which sends its bytes, or why they could not be read, back to
    /// this device's thread as a command ([`Command::Read`]), whose plays wait for them meanwhile; or, for a synth's
    /// note, waits there for its `bake` ([`Bake::wait`]).
    fn read_apart(&self, hash: &str, bake: Option<Arc<Bake>>) -> Result<(), String> {
        let Some(back) = self.back.upgrade().map(|back| (*back).clone()) else {
            return Err(format!(
                "the sound `{hash}` is not read, as the sound device closes"
            ));
        };
        let read = Arc::clone(&self.read);
        let hash = hash.to_owned();
        thread::Builder::new()
            .name("sound-read".into())
            .spawn(move || {
                let bytes = match bake {
                    Some(bake) => bake
                        .wait()
                        .map_err(|why| format!("the synth's note `{hash}` did not bake: {why}")),
                    None => read(&hash).map(FileBytes::from),
                };
                // INTENTIONAL: a device's thread that has ended plays nothing more, and drops the bytes here.
                let _ = back.send(Command::Read(hash, bytes));
            })
            .map(drop)
            .map_err(|error| format!("no thread starts to read a sound's file: {error}"))
    }

    /// Takes the bytes of the file `hash`, as its reading thread `read` them, into `files`, and runs the commands that
    /// waited for them, in their order ([`Serving::run`]). A placed play whose beat has passed meanwhile plays late,
    /// as the timeline starts one placed in time whose frame it has computed, and the log says how late; a file that
    /// could not be read is said in the log once, for all the plays that waited for it.
    fn deliver(
        &self,
        mixer: &mut dyn Mixer,
        cued: (
            &mpsc::Sender<Cued>,
            (rodio::ChannelCount, rodio::SampleRate),
        ),
        files: &mut Files,
        hash: String,
        read: Result<FileBytes, String>,
    ) {
        let Some((began, waiting)) = files.reading.remove(&hash) else {
            return;
        };
        let bytes = match read {
            Ok(bytes) => bytes,
            Err(why) => {
                if !waiting.is_empty() {
                    warn!("{} plays of a sound do not play: {why}", waiting.len());
                }
                for command in &waiting {
                    if let Command::Play(_, handle) | Command::Place(_, handle, _) = command {
                        self.not_played(handle);
                    }
                }
                return;
            }
        };
        files.keep(&hash, &bytes);
        let now = Instant::now();
        debug!(
            "the sound `{hash}` was read in {:.1} ms, and {} plays waited for it",
            now.saturating_duration_since(began).as_secs_f64() * 1000.0,
            waiting.len()
        );
        for command in waiting {
            if let Command::Place(_, handle, placement) = &command
                && placement.at < now
                && !handle.over(now)
            {
                warn!(
                    "a sound placed on a clock's beat plays {:.1} ms late: its file `{hash}` was still being read",
                    now.saturating_duration_since(placement.at).as_secs_f64() * 1000.0
                );
            }
            self.run(mixer, cued, command, Some(bytes.clone()));
        }
    }

    /// Runs `command`, a play or a placed play, with `bytes`, its file's when it plays one.
    fn run(
        &self,
        mixer: &mut dyn Mixer,
        (cue, format): (
            &mpsc::Sender<Cued>,
            (rodio::ChannelCount, rodio::SampleRate),
        ),
        command: Command,
        bytes: Option<FileBytes>,
    ) {
        match command {
            Command::Play(sound, handle) => self.start(mixer, bytes, &sound, handle),
            Command::Place(sound, handle, placement) => {
                self.place(cue, bytes, (&sound, format), handle, placement);
            }
            Command::Close | Command::Read(..) => {}
        }
    }

    /// Starts `sound` on `mixer`, its file's `bytes` given; one whose sound has ended or been stopped by now does not
    /// start ([`Handle::over`]).
    fn start(
        &self,
        mixer: &mut dyn Mixer,
        bytes: Option<FileBytes>,
        sound: &Playable,
        handle: Handle,
    ) {
        if handle.over(Instant::now()) {
            debug!(
                "a sound that ended or was stopped before the device could play it does not play late"
            );
            return;
        }
        // A chime's end changes nothing the window shows: it wakes no frame (canvas #31).
        let wake = match sound.what {
            Played::Chime(_) => None,
            Played::File { .. } | Played::Tone(_) | Played::Baked { .. } => self.wake.clone(),
        };
        match source(bytes, sound) {
            Ok(source) => mixer.add(Stoppable::new(source, handle, wake)),
            Err(why) => {
                warn!("a sound does not play: {why}");
                self.not_played(&handle);
            }
        }
    }
}

impl Serving {
    /// Hands `sound`, its file's `bytes` given, to the timeline through `cue`, as its `placement` says, converted here
    /// to the device's `format`, its channels and its sample rate, so that the timeline builds nothing as it plays; one
    /// stopped by now, or whose time has ended, is not handed on ([`Handle::over`]).
    fn place(
        &self,
        cue: &mpsc::Sender<Cued>,
        bytes: Option<FileBytes>,
        (sound, (channels, rate)): (&Playable, (rodio::ChannelCount, rodio::SampleRate)),
        handle: Handle,
        placement: Placement,
    ) {
        if handle.over(Instant::now()) {
            debug!("a placed sound that was taken back before the device took it does not play");
            return;
        }
        match source(bytes, sound) {
            Ok(source) => {
                let source = rodio::source::UniformSourceIterator::new(
                    Stoppable::new(source, handle.clone(), self.wake.clone()),
                    channels,
                    rate,
                );
                // INTENTIONAL: a timeline gone with its device plays nothing more.
                let _ = cue.send(Cued {
                    source,
                    handle,
                    placement,
                });
            }
            Err(why) => {
                warn!("a sound does not play: {why}");
                self.not_played(&handle);
            }
        }
    }
}

/// The longest a play waits for its synth's bake on its reading thread: past it, the plays that waited do not play,
/// and the log says why.
const MOST_BAKE: Duration = Duration::from_secs(60);

/// A synth's note as it is baked on the canvas's pool, or was (canvas #65): its samples written as a WAV in memory,
/// once they are there, or why they could not be. A play that comes before them waits for them on a reading thread of
/// its own, as a play waits for a file's bytes, while every other play goes on ([`Files`]); the plays share its bytes,
/// never copied.
#[derive(Default)]
pub struct Bake {
    done: Mutex<Option<Result<FileBytes, String>>>,
    ready: Condvar,
}

impl Bake {
    /// Keeps `answer`, the job's, and wakes the plays that wait for it.
    fn finish(&self, answer: Result<Vec<u8>, String>) {
        *self.done.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(answer.map(FileBytes::from));
        self.ready.notify_all();
    }

    /// Its bytes, or why there are none, once the bake is done; none while it runs.
    fn ready(&self) -> Option<Result<FileBytes, String>> {
        self.done
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Its bytes, or why there are none, waiting for the bake at most [`MOST_BAKE`].
    fn wait(&self) -> Result<FileBytes, String> {
        let done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        let (done, _) = self
            .ready
            .wait_timeout_while(done, MOST_BAKE, |done| done.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        done.clone()
            .unwrap_or_else(|| Err(format!("its bake took more than {} s", MOST_BAKE.as_secs())))
    }

    /// Whether it is done, its bytes there or why they are not: a test's.
    #[cfg(all(test, feature = "audio"))]
    pub fn done(&self) -> bool {
        self.ready().is_some()
    }
}

impl fmt::Debug for Bake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = match self.ready() {
            None => "baking".to_owned(),
            Some(Ok(bytes)) => format!("{} bytes", bytes.0.len()),
            Some(Err(why)) => format!("failed: {why}"),
        };
        f.debug_tuple("Bake").field(&state).finish()
    }
}

/// Two bakes are the same when they are one.
impl PartialEq for Bake {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

/// The revision of a board its synths were last followed at, and the numbers their names read then, in their order.
type Followed = (u64, Vec<Option<f64>>);

/// The synths' bakes (canvas #65), on the canvas's pool ([`Grower`]): each by its key, a hash of the patch and the
/// numbers it bakes at, so that the items and the plays that ask for one bake share it; for each board, the revision
/// and the numbers its synths were last followed at; and the key each synth item asks for now. A bake no synth item
/// asks for any longer is let go as the boards are followed: a play that holds it plays on.
#[derive(Default)]
pub struct Synths {
    /// The pool, the canvas's, given as it starts; one of its own, made at the first bake, for a test's sounds.
    grower: Option<Grower>,
    /// The bakes, by their keys.
    bakes: HashMap<String, Arc<Bake>>,
    /// For each board, by session and board: the revision and the numbers its synths were last followed at.
    followed: HashMap<(Id, Id), Followed>,
    /// The key each synth item asks for now, by session, board and item.
    wanted: HashMap<(Id, Id, Id), String>,
}

impl fmt::Debug for Synths {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Synths")
            .field("bakes", &self.bakes)
            .field("wanted", &self.wanted)
            .finish_non_exhaustive()
    }
}

impl Synths {
    /// Bakes on `grower`, the canvas's pool, which grows its scenes' content as well.
    pub fn use_grower(&mut self, grower: Grower) {
        self.grower = Some(grower);
    }

    /// The bakes it holds, by their keys: a test's.
    #[cfg(all(test, feature = "audio"))]
    pub fn held(&self) -> Vec<(&String, &Arc<Bake>)> {
        let mut held: Vec<_> = self.bakes.iter().collect();
        held.sort_by_key(|(key, _)| *key);
        held
    }

    /// The bake of `synth`, the session's board's item `item`'s, at the numbers `values` gives its names, which the
    /// item asks for from then on, with its key and its numbers: the bake held already of that patch at those numbers,
    /// or one started now.
    pub fn wanted(
        &mut self,
        (session, board, item): (&Id, &Id, &Id),
        synth: &Synth,
        values: &State,
    ) -> (String, Arc<Bake>, SynthAt) {
        let at = synth.at(&|name| number_in(values, name));
        let key = key_of(synth, at);
        let bake = self.bake(&key, synth, at);
        self.wanted
            .insert((session.clone(), board.clone(), item.clone()), key.clone());
        (key, bake, at)
    }

    /// The bake `key`, of `synth` at `at`: the one held, or one started now on the pool, under `catch_unwind`, whose
    /// failure the log says once. The job holds its bake weakly: one that nothing holds by the time the pool comes to
    /// it, no item asking for it and no play waiting on it, is not baked, as a slider dragged asks for a note at each
    /// number it passes, and the jobs of those it passed would hold up the last.
    fn bake(&mut self, key: &str, synth: &Synth, at: SynthAt) -> Arc<Bake> {
        if let Some(bake) = self.bakes.get(key) {
            return Arc::clone(bake);
        }
        let bake = Arc::new(Bake::default());
        self.bakes.insert(key.to_owned(), Arc::clone(&bake));
        let baking = Arc::downgrade(&bake);
        let patch = synth.patch.clone();
        let named = key.to_owned();
        let grower = self.grower.get_or_insert_with(Grower::default);
        // INTENTIONAL: the answer is the bake's own, which the plays that want it wait on: the ticket goes unread.
        drop(grower.start(move || {
            let Some(baking) = baking.upgrade() else {
                return Ok(());
            };
            let answer = catch_unwind(AssertUnwindSafe(|| crate::grown::synth::bake(&patch, at)))
                .unwrap_or_else(|panic| Err(crate::grown::panic_words(panic.as_ref())));
            if let Err(why) = &answer {
                warn!("the synth's note `{named}` does not bake: {why}");
            }
            baking.finish(answer);
            Ok(())
        }));
        bake
    }

    /// Follows the synths of the session's board at its `revision`, whose items are `items` and whose state holds
    /// `values`: when the revision, or a number its synths name, changed since it last did, each synth item asks for
    /// its note at the numbers now, baked if it is not, and the bakes no item asks for are let go.
    pub fn follow(
        &mut self,
        (session, board): (&Id, &Id),
        revision: u64,
        items: &[HeldItem],
        values: &State,
    ) {
        let synths: Vec<(&Id, &Synth)> = items
            .iter()
            .filter_map(|item| match &item.content {
                HeldContent::Sound {
                    synth: Some(synth), ..
                } => Some((&item.id, &**synth)),
                _ => None,
            })
            .collect();
        let place = (session.clone(), board.clone());
        if synths.is_empty() {
            if self.followed.contains_key(&place) {
                self.forget_board(session, board);
            }
            return;
        }
        let numbers: Vec<Option<f64>> = synths
            .iter()
            .flat_map(|(_, synth)| synth.follows())
            .map(|(_, name)| number_in(values, name))
            .collect();
        if self
            .followed
            .get(&place)
            .is_some_and(|(followed, held)| *followed == revision && *held == numbers)
        {
            return;
        }
        self.followed.insert(place, (revision, numbers));
        self.wanted
            .retain(|(of, on, _), _| of != session || on != board);
        for (item, synth) in synths {
            self.wanted((session, board, item), synth, values);
        }
        self.let_go();
    }

    /// Forgets the session's board, which is removed or holds no synth, and lets go of the bakes its synths asked for.
    fn forget_board(&mut self, session: &Id, board: &Id) {
        self.followed.remove(&(session.clone(), board.clone()));
        self.wanted
            .retain(|(of, on, _), _| of != session || on != board);
        self.let_go();
    }

    /// Lets go of the bakes no synth item asks for: a play that holds one plays on.
    fn let_go(&mut self) {
        let asked: HashSet<&String> = self.wanted.values().collect();
        self.bakes.retain(|key, _| asked.contains(key));
    }
}

/// The number `name` holds in `values`; none when it holds no number.
fn number_in(values: &State, name: &Id) -> Option<f64> {
    match values.get(name)? {
        StateValue::Number(number) => Some(*number),
        _ => None,
    }
}

/// The key of `synth`'s bake at `at`: `synth-` and a hash of its patch, written as JSON, and its numbers.
fn key_of(synth: &Synth, at: SynthAt) -> String {
    let mut hasher = ContentHasher::new();
    hasher.update(&serde_json::to_vec(&synth.patch).unwrap_or_default());
    for number in [at.note, at.secs, at.release, at.velocity] {
        hasher.update(&number.to_bits().to_le_bytes());
    }
    format!("synth-{}", hasher.finish())
}

/// A sound's file as the sounds that play it share it: the one buffer its reading thread read it into, which every
/// decoder that plays it reads through a cursor of its own, so that a file of 256 MiB is held once, never copied, while
/// it plays.
#[derive(Clone)]
struct FileBytes(Arc<Vec<u8>>);

impl From<Vec<u8>> for FileBytes {
    /// The bytes `read`, shared as they are, without a copy.
    fn from(read: Vec<u8>) -> Self {
        Self(Arc::new(read))
    }
}

impl AsRef<[u8]> for FileBytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// The files the device's sounds play, by their hashes (canvas #60): each read from the store once for all the sounds
/// that play it at once, which share its bytes, and let go when the last of them ends; and the files being read, each
/// on a thread of its own ([`Serving::read_apart`]), with the commands that wait for its bytes, in their order, and the
/// instant its read began. Only the commands of a file being read wait for it: every other command goes on at once,
/// so that a file of 256 MiB, which takes a tenth of a second or more to read and check against its hash, never
/// holds up a cue placed on another beat, a chime, or another sound.
#[derive(Default)]
struct Files {
    held: HashMap<String, Weak<Vec<u8>>>,
    reading: HashMap<String, (Instant, Vec<Command>)>,
}

impl Files {
    /// The bytes of the file `hash`, when a sound that plays it holds them.
    fn held(&self, hash: &str) -> Option<FileBytes> {
        self.held.get(hash).and_then(Weak::upgrade).map(FileBytes)
    }

    /// Keeps a weak handle of `bytes`, the file `hash`'s, for the plays of it that come while a sound holds them, and
    /// lets go of those of files no sound holds any longer.
    fn keep(&mut self, hash: &str, bytes: &FileBytes) {
        self.held.retain(|_, held| held.strong_count() > 0);
        self.held.insert(hash.to_owned(), Arc::downgrade(&bytes.0));
    }

    /// Drops the commands that wait for a file and whose sounds are over by `now` ([`Handle::over`]); the files' reads
    /// go on, and their bytes go to the commands that come for them after.
    fn forget_over(&mut self, now: Instant) {
        for (_, waiting) in self.reading.values_mut() {
            waiting.retain(|command| match command {
                Command::Play(_, handle) | Command::Place(_, handle, _) => !handle.over(now),
                Command::Close | Command::Read(..) => false,
            });
        }
    }

    /// How many commands wait for their files' bytes.
    fn waiting(&self) -> usize {
        self.reading
            .values()
            .map(|(_, waiting)| waiting.len())
            .sum()
    }
}

/// The source that plays `sound`, made as it plays, at a gain of 1, as its handle gives the gain
/// ([`Stoppable`]): a file's `bytes`, or a synth's baked note's, decoded as it plays, from the start again each time it
/// ends while it loops ([`decoder`]); a tone ([`ToneSource`]); or a chime's notes ([`ChimeSource`]).
fn source(
    bytes: Option<FileBytes>,
    sound: &Playable,
) -> Result<Box<dyn rodio::Source + Send>, String> {
    Ok(match &sound.what {
        Played::Tone(tone) => Box::new(ToneSource::new(tone, 1.0, sound.looped)),
        Played::Chime(kind) => Box::new(ChimeSource::new(*kind)),
        Played::File { hash, format } => {
            let bytes = bytes.ok_or_else(|| format!("the sound `{hash}` came without its file"))?;
            decoder(bytes, *format, sound.looped)
                .map_err(|why| format!("the sound `{hash}` does not decode: {why}"))?
        }
        Played::Baked { key, .. } => {
            let bytes = bytes
                .ok_or_else(|| format!("the synth's note `{key}` came without its samples"))?;
            decoder(bytes, SoundFormat::Wav, sound.looped)
                .map_err(|why| format!("the synth's note `{key}` does not decode: {why}"))?
        }
    })
}

/// The name rodio's decoders know `format` by.
fn hint(format: SoundFormat) -> &'static str {
    match format {
        SoundFormat::Wav => "wav",
        SoundFormat::Ogg => "ogg",
    }
}

/// What a panic's `payload` says.
fn panic_words(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|words| (*words).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "it panicked".to_owned())
}

/// The decoder of a file `bytes` of `format`, which loops when `looped`, built so that a decoder that panics as it is
/// built is an error, and leaves the thread that builds it running.
fn decoder(
    bytes: FileBytes,
    format: SoundFormat,
    looped: bool,
) -> Result<Box<dyn rodio::Source + Send>, String> {
    let built = catch_unwind(AssertUnwindSafe(
        || -> Result<Box<dyn rodio::Source + Send>, rodio::decoder::DecoderError> {
            let builder = rodio::decoder::DecoderBuilder::new()
                .with_data(Cursor::new(bytes))
                .with_hint(hint(format));
            let source: Box<dyn rodio::Source + Send> = if looped {
                Box::new(builder.build_looped()?)
            } else {
                Box::new(builder.build()?)
            };
            Ok(source)
        },
    ));
    match built {
        Ok(Ok(source)) => Ok(source),
        Ok(Err(error)) => Err(error.to_string()),
        Err(panic) => Err(format!("its decoder failed: {}", panic_words(&*panic))),
    }
}

/// Whether the file `bytes`, a sound whose header reads as `facts` say ([`symbios_canvas_protocol::read_sound`]),
/// decodes as the canvas will play it: its decoder, the one that plays it, built, its first sample read, and its
/// sample rate and channels those of `facts`, as a put of a sound checks it, so that a file whose header reads and
/// whose samples do not, or that its decoder reads otherwise than its header, is refused then, [`Code::BadContent`].
/// A decoder that panics is a refusal too, and the call that put the sound is answered. It takes the bytes, as the
/// decoder reads from bytes of its own: a put of a sound of 256 MiB holds it once, never a copy beside it (canvas #60).
pub fn check_decodes(bytes: Vec<u8>, facts: &SoundFacts) -> Result<(), Failure> {
    let not = |why: String| {
        Failure::new(
            Code::BadContent,
            format!("the sound does not decode: {why}"),
            "check that the file is a whole WAV or OGG Vorbis; play it in a player, or export it again",
        )
    };
    let decoded = catch_unwind(AssertUnwindSafe(|| {
        let mut decoder = rodio::decoder::DecoderBuilder::new()
            .with_data(Cursor::new(bytes))
            .with_hint(hint(facts.format))
            .build()?;
        let channels = rodio::Source::channels(&decoder).get();
        let rate = rodio::Source::sample_rate(&decoder).get();
        let sampled = decoder.next().is_some();
        Ok::<_, rodio::decoder::DecoderError>((channels, rate, sampled))
    }));
    let (channels, rate, sampled) = match decoded {
        Ok(Ok(read)) => read,
        Ok(Err(error)) => return Err(not(error.to_string())),
        Err(panic) => {
            return Err(not(format!("its decoder failed: {}", panic_words(&*panic))));
        }
    };
    if (channels, rate) != (facts.channels, facts.rate) {
        return Err(not(format!(
            "its decoder reads {channels} channels at {rate} samples a second, and its header says {} at {}",
            facts.channels, facts.rate
        )));
    }
    if !sampled {
        return Err(not("it gives no sample".to_owned()));
    }
    Ok(())
}

/// The source of one sound on the device: it ends at its next sample once its handle is stopped, gives each sample at
/// the handle's gain as it stands then, and as its own source runs out marks the handle run out and wakes the canvas,
/// so that the engine ends the sound then ([`Sounds::tick`]).
struct Stoppable {
    inner: Box<dyn rodio::Source + Send>,
    handle: Handle,
    /// What wakes the canvas as the source runs out, until it has.
    wake: Option<Waker>,
}

impl Stoppable {
    fn new(inner: Box<dyn rodio::Source + Send>, handle: Handle, wake: Option<Waker>) -> Self {
        Self {
            inner,
            handle,
            wake,
        }
    }
}

impl Iterator for Stoppable {
    type Item = rodio::Sample;

    fn next(&mut self) -> Option<rodio::Sample> {
        if self.handle.stopped() {
            return None;
        }
        match self.inner.next() {
            Some(sample) => Some(sample * self.handle.gain()),
            None => {
                if !self.handle.ran_out() {
                    self.handle.run_out();
                    if let Some(wake) = self.wake.take() {
                        wake.wake();
                    }
                }
                None
            }
        }
    }
}

impl rodio::Source for Stoppable {
    fn current_span_len(&self) -> Option<usize> {
        if self.handle.stopped() {
            Some(0)
        } else {
            self.inner.current_span_len()
        }
    }

    fn channels(&self) -> rodio::ChannelCount {
        self.inner.channels()
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
}

/// How many frames, a sample of each channel, the timeline gives between two looks at the system's clock: 16, a third
/// of a millisecond at 48 kHz, which keeps the look's cost, a read of the clock, to one in 32 samples of a stereo
/// device, and its error, as a device's request rarely starts on a look, within a third of a millisecond.
const LOOK_EVERY: u64 = 16;

/// How long a pause of the device's thread must be, as a part of the last request the line followed, for the look
/// after it to be taken as the first of a new request ([`Timeline::look`]): a quarter, and never less than half of
/// [`LOOK_EVERY`]'s duration. A device asks for its next request a period after the one before, less the little time
/// computing that one took, so that the pause before a request is most of a period. A pause within a request, as the
/// thread is preempted, interrupted or meets a page fault while it computes, lasts a few milliseconds at most, less
/// than a quarter of the owner's period of 2,048 frames, 11.6 ms at 44.1 kHz; taken for a request, it would be one
/// early by as much of the request as was computed before it, up to a whole period (canvas #55, joint test of
/// 2026-12-13). The look after a longer one is taken for a request, and held when it comes more than [`HOLD_EARLY`]
/// early: a look held starts no request, so that a second pause in the same request is measured against the whole
/// request, as the first was.
const REQUEST_PAUSE: f64 = 0.25;

/// How many requests the line takes as the device opens, its first among them, in which every one more than
/// [`MOST_EARLY`] early moves it at once ([`Line`]): four. As it opens, a device asks for the periods of its buffer
/// back to back, two on the owner's machine, and each the timeline tells apart from the one before comes early on the
/// line drawn through those before it, by up to a period; four take in a buffer of up to four periods. After them, one
/// more than [`HOLD_EARLY`] early is held for the next to confirm, so that one stray look does not move the beat.
const OPENING: u64 = 4;

/// How long every request must come more than [`STEP_LATE`] after the line before the line steps later at once
/// ([`Line`]), in seconds: half a second, ten or more requests of a device, so that a gap the device did not make up,
/// as after an underrun, is followed within it, not over seconds at the [`MOST_STRAY`] cap, and a few late wakes of
/// the device's thread never set it off.
const STEP_SPAN: f64 = 0.5;

/// How much later than the line every request of [`STEP_SPAN`] must come for the line to step later ([`Line`]), in
/// seconds: 4 ms, far above a device's jitter of a fraction of a millisecond. A loaded desktop wakes the device's
/// thread late now and then, not every one of its wakes of half a second by more than this: one in time ends the run.
/// Were every one late, the line would step by the least lateness of them, which the thread could not have beaten, and
/// step back as the load ends: the requests then come early on it, and the second of them anchors it again.
const STEP_LATE: f64 = 0.004;

/// How much earlier than the line a request must come, after the device's opening, to be held for the next to confirm
/// rather than anchor the line at once ([`Line`]), in seconds: 4 ms. A look the timeline takes for a request after a
/// pause within one ([`REQUEST_PAUSE`]) comes early by as much of the request as was computed before the pause, less
/// the pause, mostly far more than this. The device's own requests come early on the line by less: between two that
/// anchor it, the line drifts later than their lower envelope, as each late request pulls it a little, by up to a few
/// milliseconds while the device's thread is woken late at random or on a graph's cycles (10.67 ms on the owner's
/// machine). Anchoring on each of those at once keeps the beat on the envelope; holding them, the line drifts later
/// between two in a row, and the beat with it (canvas #55: with wakes 2 to 8 ms late, half the requests more than 4 ms
/// off the line instead of a quarter, with a graph's cycles, two thirds instead of a tenth). A stray look of less than
/// this anchors the line by no more than it, which each request after it then corrects.
const HOLD_EARLY: f64 = 0.004;

/// How long the line through the device's requests is smoothed over, in seconds ([`Line`]): two, so that a request
/// late by the scheduler moves it by a hundredth of its lateness at most, while a device's clock a little fast or slow
/// is followed within seconds.
const SMOOTHING: f64 = 2.0;

/// The most one request moves the line before it is smoothed, in seconds ([`Line`]): 2 ms, more than the jitter of a
/// device's requests, so that one late by a wake of its thread, tens of milliseconds, counts as no more than that.
const MOST_STEP: f64 = 0.002;

/// How far the line's seconds a sample may stray from the device's own rate, as a fraction of it: a device's clock is
/// within a few parts in ten thousand of its rate, and a hundred times that keeps a line a run of late requests bent
/// from running away.
const MOST_STRAY: f64 = 0.01;

/// How much earlier than the line a request may come before the line is taken to be late, in seconds ([`Line`]): 1 ms,
/// more than the jitter of a device's requests about the line, which keeps to their average lateness, and less than a
/// period of any device. A request comes late, never early: one earlier than that shows that the requests the line
/// was drawn through came late, as the first two do, which a device asks for back to back to fill its buffer.
const MOST_EARLY: f64 = 0.001;

/// The line that ties a device's samples to the system's clock (canvas #55): the instant each sample is asked for,
/// worked out from the instants the device asked for the first sample of each of its requests. A device asks for a
/// buffer of samples at a time, at instants that follow its own clock, which runs a little fast or slow against the
/// system's, and a request comes late now and then, as its thread is woken late, but never early. So the line is
/// anchored on the lower envelope of the requests: one that comes more than [`MOST_EARLY`] before the line moves it to
/// that request at once, which takes the device's first requests, asked for back to back to fill its buffer, out of
/// it, and keeps the line on the envelope as the device's thread is woken late. After the device's opening, its first
/// [`OPENING`] requests, one more than [`HOLD_EARLY`] before the line is held, and the line, the frame and the instant
/// it counts from, stays at the request before: when the next comes more than [`HOLD_EARLY`] before the line too, and
/// on the line through the held one or after it, the step was real, and the line is anchored on that next one;
/// otherwise the held one was a stray, a look the timeline took for a request, and is passed over, and the next is
/// held in its place or followed. When every request of [`STEP_SPAN`] comes more than [`STEP_LATE`] after the line,
/// the device's requests stepped later, as after a gap it did not make up, and the line steps later at once by the
/// least lateness of them, its rate as it is. Otherwise each request corrects it towards itself, by at most
/// [`MOST_STEP`]: by a least-squares fit of the requests since it was anchored, or since it last stepped, while they
/// are few, and then smoothed over [`SMOOTHING`] seconds, so that the rate is found within a second, a slow drift is
/// followed, and one late request does not move the beat. A sample is heard the device's own latency after the line's
/// instant, a constant, so that the beat heard keeps to the beat the window shows. Each anchoring of the opening, each
/// step and each stray is told to the caller ([`Moved`]), for the log; an anchoring after the opening, by no more than
/// [`HOLD_EARLY`], is the line's own course, as each correction is, and is not told.
#[derive(Debug, Clone)]
struct Line {
    /// The seconds a sample at the device's rate.
    nominal: f64,
    /// The instant the first request was looked at, which the line's seconds count from; none before it.
    origin: Option<Instant>,
    /// The frame last looked at.
    frame: u64,
    /// The line's instant for it, in seconds since `origin`.
    secs: f64,
    /// The line's seconds a frame.
    per_frame: f64,
    /// How many requests it has fitted since its first, or since it last stepped, which set the gains of its fit while
    /// they are few.
    fitted: u64,
    /// How many requests it has taken, its first among them, which tells the device's opening ([`OPENING`]).
    taken: u64,
    /// A request after the opening that came more than [`HOLD_EARLY`] before the line, held for the next to confirm:
    /// what the log says of it, should it be a stray, and its instant, in seconds since `origin`.
    held: Option<(Moved, f64)>,
    /// The run of requests that came more than [`STEP_LATE`] after the line, up to the last: the line's seconds its
    /// first was asked at, and the least lateness of them, in seconds.
    late: Option<(f64, f64)>,
}

/// What moved a device's line, or what it passed over (canvas #55), as [`Line::observe`] tells it: small and with no
/// allocation, so that the device's own callback can hand it on for the log.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Moved {
    /// What it was.
    kind: MoveKind,
    /// How far the line moved, or how early the stray came, in seconds: below 0 earlier, above 0 later.
    secs: f64,
    /// The frame of the request.
    frame: u64,
    /// How many frames after the request before it the request came.
    after: u64,
}

/// What moved a device's line, or what it passed over ([`Moved`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MoveKind {
    /// A request more than [`MOST_EARLY`] early anchored the line as the device opened.
    Opening,
    /// A request more than [`HOLD_EARLY`] early, on the line through the one held before it or after it, anchored the
    /// line: the step was real.
    Confirmed,
    /// A request more than [`HOLD_EARLY`] early, held, was a stray: the next came on the line, or less early, or
    /// earlier than the line through the held one, and it was passed over.
    Stray,
    /// Every request of [`STEP_SPAN`] came more than [`STEP_LATE`] late, and the line stepped later.
    LateStep,
}

impl fmt::Display for Moved {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ms = self.secs.abs() * 1000.0;
        let (frame, after) = (self.frame, self.after);
        match self.kind {
            MoveKind::Opening => write!(
                f,
                "the sound device's line is anchored as it opens, {ms:.2} ms earlier"
            ),
            MoveKind::Confirmed => write!(
                f,
                "the sound device's line steps {ms:.2} ms earlier, as two requests in a row came early"
            ),
            MoveKind::Stray => write!(
                f,
                "a request {ms:.2} ms before the sound device's line was a stray, and is passed over"
            ),
            MoveKind::LateStep => write!(
                f,
                "the sound device's line steps {ms:.2} ms later, as every request of {STEP_SPAN} s came late"
            ),
        }?;
        write!(
            f,
            ", at frame {frame}, {after} frames after the request before it"
        )
    }
}

impl Line {
    /// The line of a device of `rate` frames a second, before its first request.
    fn new(rate: u32) -> Self {
        let nominal = 1.0 / f64::from(rate.max(1));
        Self {
            nominal,
            origin: None,
            frame: 0,
            secs: 0.0,
            per_frame: nominal,
            fitted: 0,
            taken: 0,
            held: None,
            late: None,
        }
    }

    /// Seconds from the line's origin to `at`, before it when negative.
    fn secs_of(origin: Instant, at: Instant) -> f64 {
        if at >= origin {
            at.duration_since(origin).as_secs_f64()
        } else {
            -origin.duration_since(at).as_secs_f64()
        }
    }

    /// Follows a request of the device that asked for the frame `frame` at `at`, or holds it for the next to confirm
    /// ([`Line::holds`]); what moved the line, or was passed over, when the line stepped or a held request was a stray.
    fn observe(&mut self, frame: u64, at: Instant) -> Option<Moved> {
        let Some(origin) = self.origin else {
            self.origin = Some(at);
            self.frame = frame;
            self.secs = 0.0;
            self.fitted = 1;
            self.taken = 1;
            return None;
        };
        if frame <= self.frame {
            return None;
        }
        #[allow(clippy::cast_precision_loss)]
        let (frames, fitted) = ((frame - self.frame) as f64, self.fitted as f64);
        let predicted = self.secs + frames * self.per_frame;
        let asked = Self::secs_of(origin, at);
        let after = frame - self.frame;
        let moved = move |kind, secs| Moved {
            kind,
            secs,
            frame,
            after,
        };
        let held = self.held.take();
        let off = asked - predicted;
        if off < -HOLD_EARLY && self.taken >= OPENING {
            // A request is never early: the line is late, or this look was no request. A run of late requests ends
            // at a held look, so that no stray is told with a step later.
            self.late = None;
            if let Some((stray, held_asked)) = held {
                #[allow(clippy::cast_precision_loss)]
                let on_held = asked - (held_asked + (frame - stray.frame) as f64 * self.per_frame);
                if on_held >= -MOST_EARLY {
                    // The second early in a row, on the line through the first: the step was real, and the line is
                    // anchored on this request. Its fit starts again from here, so that a rate bent by requests that
                    // came off a line it no longer keeps is found again.
                    self.frame = frame;
                    self.taken += 1;
                    self.secs = asked;
                    self.fitted = 1;
                    // The held one was a request, the one before this one.
                    return Some(Moved {
                        after: frame - stray.frame,
                        ..moved(MoveKind::Confirmed, off)
                    });
                }
                // Earlier than the line through the held one, so that the two lie on no one line, as two pauses within
                // one request do not: the held one was a stray, and this one is held in its place.
                self.held = Some((moved(MoveKind::Stray, off), asked));
                return Some(stray);
            }
            // Held for the next request to confirm: the line, its frame and its instant, stays at the request before.
            self.held = Some((moved(MoveKind::Stray, off), asked));
            return None;
        }
        // A request: one held before it was a stray, passed over, as this one came on the line, or less early.
        let stray = held.map(|(stray, _)| stray);
        self.frame = frame;
        self.taken += 1;
        if off < -MOST_EARLY {
            // A request is never early: the line is late, and is anchored on this request, as the device opens and
            // after it. Only the anchorings of the opening are told: after it, one is the line's own course.
            self.late = None;
            self.secs = asked;
            if self.taken <= OPENING {
                return Some(moved(MoveKind::Opening, off));
            }
            return stray;
        }
        if off > STEP_LATE {
            let (since, least) = self
                .late
                .map_or((asked, off), |(since, least)| (since, least.min(off)));
            if asked - since >= STEP_SPAN {
                // Every request of the span came late: the line steps later by the least of them, its rate as it is.
                // A held request ends a run, so that no stray is told here. The fit starts again from the step, so
                // that a rate bent by the requests before it, as by a gap in the device's first second, which the
                // fit's high gains then take for a rate, is found again within a second rather than sawed out of
                // over seconds.
                self.late = None;
                self.secs = predicted + least;
                self.fitted = 1;
                return Some(moved(MoveKind::LateStep, least));
            }
            self.late = Some((since, least));
        } else {
            self.late = None;
        }
        let error = off.clamp(-MOST_STEP, MOST_STEP);
        let smooth = 1.0 - (-(frames * self.per_frame) / SMOOTHING).exp();
        // While the requests are few, the gains of a least-squares fit of a line through them, which find the rate
        // within a second; then those of the smoothing, as they fall below them.
        let phase = smooth.max(2.0 * (2.0 * fitted + 1.0) / ((fitted + 1.0) * (fitted + 2.0)));
        let rate = (smooth * smooth / 2.0).max(6.0 / ((fitted + 1.0) * (fitted + 2.0)));
        self.secs = predicted + phase * error;
        self.per_frame = (self.per_frame + rate * error / frames).clamp(
            self.nominal * (1.0 - MOST_STRAY),
            self.nominal * (1.0 + MOST_STRAY),
        );
        self.fitted += 1;
        stray
    }

    /// Whether the line holds the look at `frame` for the next request to confirm ([`Line::observe`]): a look held
    /// starts no request ([`Timeline::look`]).
    fn holds(&self, frame: u64) -> bool {
        self.held.is_some_and(|(held, _)| held.frame == frame)
    }

    /// The frame the line gives the instant `at`, rounded, before the first when negative; the frame last looked at
    /// before the line has a request.
    fn frame_of(&self, at: Instant) -> i128 {
        #[allow(clippy::cast_precision_loss)]
        let last = self.frame as f64;
        let Some(origin) = self.origin else {
            return i128::from(self.frame);
        };
        #[allow(clippy::cast_possible_truncation)]
        let frame =
            (last + (Self::secs_of(origin, at) - self.secs) / self.per_frame).round() as i128;
        frame
    }

    /// The instant the line gives the frame `frame`; none before its first request.
    fn instant_of(&self, frame: u64) -> Option<Instant> {
        #[allow(clippy::cast_precision_loss)]
        let secs = self.secs + (frame as f64 - self.frame as f64) * self.per_frame;
        let origin = self.origin?;
        if secs >= 0.0 {
            origin.checked_add(Duration::try_from_secs_f64(secs).ok()?)
        } else {
            origin.checked_sub(Duration::try_from_secs_f64(-secs).ok()?)
        }
    }
}

/// What a device's timeline publishes for the engine (canvas #55): how many frames it has given, counted to the end of
/// the request it computes as far as it can tell, and its line, by which the engine maps them to the instant up to
/// which the device has computed its samples, its committed horizon ([`Output::horizon`]).
#[derive(Debug, Default)]
struct Published {
    /// The frames given.
    given: AtomicU64,
    /// The line, as of the device's last request; none before its first.
    line: Mutex<Option<Line>>,
}

impl Published {
    /// The committed horizon: the instant the line gives the frames given; none before the device's first request.
    fn horizon(&self) -> Option<Instant> {
        let line = self
            .line
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()?;
        line.instant_of(self.given.load(Ordering::Acquire))
    }

    /// Starts again, for a timeline that has given nothing.
    fn reset(&self) {
        *self.line.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.given.store(0, Ordering::Release);
    }
}

/// A sound placed for an instant, on its way to the timeline ([`Timeline`]), converted to the device's channels and
/// sample rate already.
struct Cued {
    /// What plays.
    source: Converted,
    /// Its handle, which takes it back.
    handle: Handle,
    /// Its instant, when it was placed, and the sound before it that it ends.
    placement: Placement,
}

/// A placed sound as the timeline mixes it, converted to the device's channels and sample rate.
type Converted = rodio::source::UniformSourceIterator<Stoppable>;

/// What a clock that the timeline reads gives: the system's own, or a test's.
type ReadClock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// The device's own source in its mixer (canvas #55), which plays the placed sounds, each from its own sample: it
/// counts the frames it has given, ties them to the system's clock by the instants the device asks for them
/// ([`Line`]), looking at the clock every [`LOOK_EVERY`] frames, a request's first look being the one that comes after
/// a pause of more than [`REQUEST_PAUSE`] of the request before; publishes the frames it has given and its line
/// ([`Published`]); takes each placed sound as it comes, and starts it at the frame of its instant, mixed with the
/// others at the gain its handle gives, ending there the sound of its item it follows. A sound placed in time, no more
/// than [`LATE_START`] after its instant, is never dropped: one whose frame the timeline has computed already as it
/// reaches it starts at the first frame of the device's next request. One exception, as the device opens: of the
/// sounds whose instants passed while it opened, only those of the newest instant start, at once, and the older are
/// dropped, counted in `late`, so that a slow open never sums several beats into one; and one placed more than
/// [`LATE_START`] after its instant, which the engine leaves to its cue's frame and never sends, is dropped and counted
/// alike. It gives silence while nothing plays, and never ends: the device ends it as it closes. It allocates nothing
/// it can avoid as it plays, its queues reserved as it is made, and it hands each sound it has done with back to the
/// device's thread to drop ([`Files`]), and each move of its line to that thread to log ([`Moved`]).
struct Timeline {
    channels: rodio::ChannelCount,
    rate: rodio::SampleRate,
    /// The frame the next sample belongs to.
    frame: u64,
    /// The channel of the frame the next sample is of.
    channel: u16,
    /// The placed sounds the device's thread hands on.
    incoming: mpsc::Receiver<Cued>,
    /// The placed sounds taken that have not started, each with its frame, in their order.
    waiting: VecDeque<(i128, Cued)>,
    /// The placed sounds that came after their frame was computed, which start at the next request's first frame.
    next_request: Vec<Cued>,
    /// The placed sounds that play.
    playing: Vec<Converted>,
    line: Line,
    clock: ReadClock,
    /// When it last looked at the clock.
    last_look: Option<Instant>,
    /// The frame the request it computes started at, and how many frames the one before it gave.
    request: (u64, u64),
    /// How many placed sounds it dropped as the device opened, with the device's timelines before it.
    late: Arc<AtomicU64>,
    /// What it publishes for the engine.
    published: Arc<Published>,
    /// Where it hands the sounds it has done with, for the device's thread to drop.
    spend: mpsc::SyncSender<Converted>,
    /// Where it hands each move of its line, for the device's thread to log; none when nothing logs them.
    moved: Option<mpsc::SyncSender<Moved>>,
}

impl Timeline {
    /// The timeline of a device that plays `format`, its channels and its sample rate, which takes the sounds placed
    /// for it from `incoming`, reads the system's time with `clock`, counts those it drops in `late`, publishes what
    /// the engine reads in `published`, and hands the sounds it has done with to `spend`.
    fn new(
        (channels, rate): (rodio::ChannelCount, rodio::SampleRate),
        incoming: mpsc::Receiver<Cued>,
        clock: ReadClock,
        (late, published): (Arc<AtomicU64>, Arc<Published>),
        spend: mpsc::SyncSender<Converted>,
    ) -> Self {
        published.reset();
        Self {
            channels,
            rate,
            frame: 0,
            channel: 0,
            incoming,
            waiting: VecDeque::with_capacity(MAX_PLACED),
            next_request: Vec::with_capacity(MAX_PLACED),
            playing: Vec::with_capacity(MAX_SOUNDS),
            line: Line::new(rate.get()),
            clock,
            last_look: None,
            request: (0, 0),
            late,
            published,
            spend,
            moved: None,
        }
    }

    /// The timeline, which hands each move of its line to `moved`, for the log, and drops it when `moved` is full.
    fn telling(self, moved: mpsc::SyncSender<Moved>) -> Self {
        Self {
            moved: Some(moved),
            ..self
        }
    }

    /// Hands `spent`, a sound it has done with, back to the device's thread to drop; drops it here only when the
    /// thread has a full queue of them.
    fn retire(&self, spent: Converted) {
        // INTENTIONAL: a queue that is full, or a thread gone, leaves the sound to drop here.
        let _ = self.spend.try_send(spent);
    }

    /// Starts `cued` now, unless it was taken back before, ending the sound of its item it follows.
    fn start(&mut self, cued: Cued) {
        if !cued.handle.begin() {
            self.retire(cued.source);
            return;
        }
        if let Some(earlier) = &cued.placement.replaces {
            earlier.stop();
        }
        self.playing.push(cued.source);
    }

    /// Looks at the clock; at the first look of a request, after a pause ([`REQUEST_PAUSE`]), follows the request,
    /// hands on what moved its line, and publishes the line; takes the placed sounds that have come; at the first look
    /// of a request, starts the sounds that wait for it and drops those taken back; and publishes the frames given. A
    /// look the line holds for the next request to confirm ([`Line::holds`]) starts no request: the request it counts
    /// the next pause and the frames given from stays the one before, and the sounds that wait for the next request
    /// wait on.
    fn look(&mut self) {
        let now = (self.clock)();
        let first = self.line.origin.is_none();
        // A pause of a part of the request before ([`REQUEST_PAUSE`]); within the device's first request, which has
        // none before it, of half a look's frames, as before, so that its first requests are taken as they were.
        #[allow(clippy::cast_precision_loss)]
        let pause = (LOOK_EVERY as f64 / 2.0).max(self.request.1 as f64 * REQUEST_PAUSE)
            * self.line.nominal;
        let mut requested = self
            .last_look
            .is_none_or(|last| now.saturating_duration_since(last).as_secs_f64() > pause);
        if requested {
            let held = self.line.held.map(|(held, _)| held.frame);
            let moved = self.line.observe(self.frame, now);
            if let Some(moved) = moved
                && let Some(log) = &self.moved
            {
                // INTENTIONAL: a full queue, or a thread gone, drops the move; the log is not worth a wait here.
                let _ = log.try_send(moved);
            }
            if self.line.holds(self.frame) {
                // Held: no request, until the next confirms it.
                requested = false;
            } else {
                if let Ok(mut line) = self.published.line.try_lock() {
                    *line = Some(self.line.clone());
                }
                // A request that confirms the one held before it: that one was a request, and gave the frames since.
                let start = match (moved, held) {
                    (Some(moved), Some(held)) if moved.kind == MoveKind::Confirmed => held,
                    _ => self.request.0,
                };
                self.request = (self.frame, self.frame - start);
            }
        }
        self.last_look = Some(now);
        while let Ok(cued) = self.incoming.try_recv() {
            let Placement { at, placed, .. } = cued.placement;
            if placed.saturating_duration_since(at) > LATE_START {
                // Placed too late to place at all, which the engine leaves to its cue's frame and never sends.
                cued.handle.stop();
                self.late.fetch_add(1, Ordering::Relaxed);
            }
            if cued.handle.stopped() {
                self.retire(cued.source);
                continue;
            }
            let frame = self.line.frame_of(at);
            if !first && frame < i128::from(self.frame) {
                // Its frame is computed already: it starts at the first frame of the next request.
                self.next_request.push(cued);
                continue;
            }
            let at = self.waiting.partition_point(|(waits, _)| *waits <= frame);
            self.waiting.insert(at, (frame, cued));
        }
        if first {
            // As the device opens: of the sounds whose instants passed while it opened, those of the newest start.
            let newest = self
                .waiting
                .iter()
                .map(|(frame, _)| *frame)
                .filter(|frame| *frame < 0)
                .max();
            while let Some(newest) = newest
                && self
                    .waiting
                    .front()
                    .is_some_and(|(frame, _)| *frame < newest)
            {
                if let Some((_, cued)) = self.waiting.pop_front() {
                    cued.handle.stop();
                    self.late.fetch_add(1, Ordering::Relaxed);
                    self.retire(cued.source);
                }
            }
        }
        if requested {
            let mut ready = std::mem::take(&mut self.next_request);
            for cued in ready.drain(..) {
                self.start(cued);
            }
            self.next_request = ready;
            let mut at = 0;
            while at < self.waiting.len() {
                if self.waiting[at].1.handle.stopped() {
                    if let Some((_, cued)) = self.waiting.remove(at) {
                        self.retire(cued.source);
                    }
                } else {
                    at += 1;
                }
            }
        }
        let (start, length) = self.request;
        let given = (start + length).max(self.frame + LOOK_EVERY);
        self.published.given.store(given, Ordering::Release);
    }

    /// Starts the placed sounds whose frame has come.
    fn start_due(&mut self) {
        let now = i128::from(self.frame);
        while self.waiting.front().is_some_and(|(frame, _)| *frame <= now) {
            let Some((_, cued)) = self.waiting.pop_front() else {
                break;
            };
            self.start(cued);
        }
    }

    /// How many placed sounds wait to start, and how many play.
    #[cfg(test)]
    fn held(&self) -> (usize, usize) {
        (
            self.waiting.len() + self.next_request.len(),
            self.playing.len(),
        )
    }
}

impl Iterator for Timeline {
    type Item = rodio::Sample;

    fn next(&mut self) -> Option<rodio::Sample> {
        if self.channel == 0 {
            if self.frame.is_multiple_of(LOOK_EVERY) {
                self.look();
            }
            self.start_due();
        }
        let mut sum = 0.0;
        let mut at = 0;
        while at < self.playing.len() {
            if let Some(sample) = self.playing[at].next() {
                sum += sample;
                at += 1;
            } else {
                let spent = self.playing.swap_remove(at);
                self.retire(spent);
            }
        }
        self.channel += 1;
        if self.channel >= self.channels.get() {
            self.channel = 0;
            self.frame += 1;
        }
        Some(sum)
    }
}

impl rodio::Source for Timeline {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        self.channels
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        self.rate
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// A tone, made as it plays at [`TONE_RATE`] in one channel: its wave at its pitch, its peak half of full scale times
/// its volume, faded in and out over [`FADE`], or a quarter of its length when that is shorter. A click is a sine that
/// dies away, which rises over [`CLICK_ATTACK`] and has no fade at its end. A tone that loops plays again from its
/// start each time it ends, fades and all.
#[derive(Debug, Clone)]
pub struct ToneSource {
    shape: ToneShape,
    hz: f64,
    /// Its length in samples.
    frames: u64,
    /// The next sample.
    at: u64,
    /// The length of its fade in, and of its fade out when it has one, in samples.
    fade: u64,
    /// Whether it fades out at its end: every shape but a click.
    fades_out: bool,
    peak: f64,
    looped: bool,
}

impl ToneSource {
    /// The tone `tone` at `volume`, looping when `looped`.
    pub fn new(tone: &Tone, volume: f32, looped: bool) -> Self {
        let rate = f64::from(TONE_RATE);
        let secs = tone.secs();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let frames = (secs * rate).round().max(1.0) as u64;
        let fading = match tone.shape {
            ToneShape::Click => CLICK_ATTACK.as_secs_f64(),
            _ => FADE.as_secs_f64(),
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let fade = (fading.min(secs / 4.0) * rate).round().max(1.0) as u64;
        Self {
            shape: tone.shape,
            hz: tone.hz(),
            frames,
            at: 0,
            fade,
            fades_out: tone.shape != ToneShape::Click,
            peak: 0.5 * f64::from(volume.clamp(0.0, 1.0)),
            looped,
        }
    }

    /// The sample at `at`, from 0 to its length.
    fn sample(&self, at: u64) -> f64 {
        #[allow(clippy::cast_precision_loss)]
        let (t, frames, fade, at_f) = (
            at as f64 / f64::from(TONE_RATE),
            self.frames as f64,
            self.fade as f64,
            at as f64,
        );
        let phase = (t * self.hz).fract();
        let wave = match self.shape {
            ToneShape::Sine => (TAU * phase).sin(),
            ToneShape::Square => {
                if phase < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            ToneShape::Triangle => 1.0 - 4.0 * (phase - 0.5).abs(),
            ToneShape::Click => {
                let length = frames / f64::from(TONE_RATE);
                (TAU * phase).sin() * (-t * CLICK_DECAY_PARTS / length).exp()
            }
        };
        let rising = at_f / fade;
        let envelope = if self.fades_out {
            rising.min((frames - at_f) / fade)
        } else {
            rising
        }
        .clamp(0.0, 1.0);
        self.peak * wave * envelope
    }
}

impl Iterator for ToneSource {
    type Item = rodio::Sample;

    fn next(&mut self) -> Option<rodio::Sample> {
        if self.at >= self.frames {
            if !self.looped {
                return None;
            }
            self.at = 0;
        }
        let sample = self.sample(self.at);
        self.at += 1;
        #[allow(clippy::cast_possible_truncation)]
        Some(sample as rodio::Sample)
    }
}

impl rodio::Source for ToneSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        NonZero::<u16>::MIN
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        NonZero::new(TONE_RATE).unwrap_or(NonZero::<u32>::MIN)
    }

    fn total_duration(&self) -> Option<Duration> {
        #[allow(clippy::cast_precision_loss)]
        let secs = self.frames as f64 / f64::from(TONE_RATE);
        if self.looped {
            None
        } else {
            Duration::try_from_secs_f64(secs).ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use serde_json::json;
    use symbios_canvas_protocol::{Item, read_sound};

    use super::*;
    use crate::control::tests::TestDir;
    use crate::items;

    fn id(name: &str) -> Id {
        Id::new(name).unwrap()
    }

    /// The item `content` puts, as the board holds it.
    fn held(store: &Store, name: &str, content: serde_json::Value) -> HeldItem {
        let item: Item = serde_json::from_value(json!({"id": name, "content": content})).unwrap();
        items::keep(store, &item).unwrap()
    }

    /// A store of its own in `dir`.
    fn store(dir: &TestDir) -> Store {
        Store::open(&dir.join("store"), 1 << 24).unwrap()
    }

    /// The sound item `name`: a sine of `secs` seconds.
    fn tone(store: &Store, name: &str, secs: f64) -> HeldItem {
        held(
            store,
            name,
            json!({"kind": "sound", "tone": {"shape": "sine", "hz": 440, "secs": secs}}),
        )
    }

    /// A WAV of PCM written by hand: its RIFF header, then `frames` frames of a quiet saw in `channels` channels of
    /// `bits` bits.
    fn wav(channels: u16, rate: u32, bits: u16, frames: u32) -> Vec<u8> {
        let align = channels * (bits / 8);
        let data = frames * u32::from(align);
        let mut file = b"RIFF".to_vec();
        file.extend_from_slice(&(36 + data).to_le_bytes());
        file.extend_from_slice(b"WAVEfmt ");
        file.extend_from_slice(&16u32.to_le_bytes());
        file.extend_from_slice(&1u16.to_le_bytes());
        file.extend_from_slice(&channels.to_le_bytes());
        file.extend_from_slice(&rate.to_le_bytes());
        file.extend_from_slice(&(rate * u32::from(align)).to_le_bytes());
        file.extend_from_slice(&align.to_le_bytes());
        file.extend_from_slice(&bits.to_le_bytes());
        file.extend_from_slice(b"data");
        file.extend_from_slice(&data.to_le_bytes());
        for at in 0..data {
            file.push(u8::try_from(at % 16).unwrap());
        }
        file
    }

    /// An output that counts what it is asked, open from its first play until it is closed, and keeps the handle of
    /// each sound it was asked to play, and the instant and the handle of each it was asked to place.
    #[derive(Clone, Default)]
    struct Counted {
        plays: Arc<AtomicUsize>,
        closes: Arc<AtomicUsize>,
        open: Arc<AtomicBool>,
        handles: Arc<Mutex<Vec<Handle>>>,
        placed: Arc<Mutex<Vec<(Instant, Handle)>>>,
    }

    impl Output for Counted {
        fn play(&mut self, _: Playable, handle: Handle, _: Instant) {
            self.plays.fetch_add(1, Ordering::Relaxed);
            self.open.store(true, Ordering::Relaxed);
            self.handles.lock().unwrap().push(handle);
        }

        fn place(&mut self, _: Playable, handle: Handle, placement: Placement) {
            self.open.store(true, Ordering::Relaxed);
            self.placed.lock().unwrap().push((placement.at, handle));
        }

        fn horizon(&self, now: Instant) -> Option<Instant> {
            silent_horizon(now)
        }

        fn close(&mut self) {
            self.closes.fetch_add(1, Ordering::Relaxed);
            self.open.store(false, Ordering::Relaxed);
        }

        fn device(&self) -> SoundDevice {
            if self.open.load(Ordering::Relaxed) {
                SoundDevice::Open
            } else {
                SoundDevice::Closed
            }
        }
    }

    impl Counted {
        fn plays(&self) -> usize {
            self.plays.load(Ordering::Relaxed)
        }

        fn closes(&self) -> usize {
            self.closes.load(Ordering::Relaxed)
        }

        /// The handle of the `at`th sound it was asked to play.
        fn handle(&self, at: usize) -> Handle {
            self.handles.lock().unwrap()[at].clone()
        }
    }

    #[test]
    fn only_the_persons_press_or_the_stand_ins_allows_sound_on_a_board() {
        let dir = TestDir::new("sound-consent");
        let store = store(&dir);
        let chime = tone(&store, "chime", 0.2);
        let (s1, plan, other) = (id("s1"), id("plan"), id("other"));
        let mut sounds = Sounds::default();
        let now = Instant::now();

        for who in [Source::Agent, Source::Clock] {
            let asked = sounds.ask((who, true), (&s1, &plan), &chime, SoundTransport::Play, now);
            assert_eq!(asked, Asked::Refused, "{who:?}");
        }
        assert!(!sounds.allowed(&s1, &plan));
        assert!(
            !sounds.sounding(&s1, &plan, &chime.id),
            "a refused play is not kept"
        );
        assert!(sounds.asks(&s1, &plan), "the board asks the person");
        assert!(
            !sounds.asks(&s1, &other),
            "a board that tried nothing asks nothing"
        );

        let asked = sounds.ask(
            (Source::Person, true),
            (&s1, &plan),
            &chime,
            SoundTransport::Play,
            now,
        );
        assert_eq!(asked, Asked::Played);
        assert!(sounds.allowed(&s1, &plan) && !sounds.asks(&s1, &plan));
        assert!(sounds.sounding(&s1, &plan, &chime.id));
        let asked = sounds.ask(
            (Source::Clock, true),
            (&s1, &plan),
            &chime,
            SoundTransport::Toggle,
            now,
        );
        assert_eq!(
            asked,
            Asked::Stopped,
            "once allowed, a cue plays and stops it"
        );
        let asked = sounds.ask(
            (Source::Agent, true),
            (&s1, &plan),
            &chime,
            SoundTransport::Play,
            now,
        );
        assert_eq!(asked, Asked::Played);

        assert!(!sounds.allowed(&s1, &other), "consent is the board's own");
        let asked = sounds.ask(
            (Source::StandIn, true),
            (&s1, &other),
            &chime,
            SoundTransport::Play,
            now,
        );
        assert_eq!(asked, Asked::Played, "the stand-in counts as the person");
        assert!(sounds.allowed(&s1, &other));
        assert_eq!(
            sounds.sounding_on(&s1, &other),
            std::slice::from_ref(&chime.id)
        );
    }

    #[test]
    fn a_stop_neither_needs_consent_nor_asks_for_it() {
        let dir = TestDir::new("sound-stop");
        let store = store(&dir);
        let chime = tone(&store, "chime", 0.2);
        let (s1, plan) = (id("s1"), id("plan"));
        let mut sounds = Sounds::default();

        let asked = sounds.ask(
            (Source::Agent, true),
            (&s1, &plan),
            &chime,
            SoundTransport::Stop,
            Instant::now(),
        );

        assert_eq!(asked, Asked::Nothing);
        assert!(!sounds.asks(&s1, &plan));
    }

    #[test]
    fn allow_sound_here_allows_the_board_and_the_line_goes() {
        let dir = TestDir::new("sound-allow");
        let store = store(&dir);
        let chime = tone(&store, "chime", 0.2);
        let (s1, plan) = (id("s1"), id("plan"));
        let mut sounds = Sounds::default();
        let now = Instant::now();
        sounds.ask(
            (Source::Clock, true),
            (&s1, &plan),
            &chime,
            SoundTransport::Play,
            now,
        );
        assert!(sounds.asks(&s1, &plan));

        sounds.allow(&s1, &plan);

        assert!(!sounds.asks(&s1, &plan));
        let asked = sounds.ask(
            (Source::Clock, true),
            (&s1, &plan),
            &chime,
            SoundTransport::Play,
            now,
        );
        assert_eq!(asked, Asked::Played);
        assert_eq!(
            sounds.board(&s1, &plan, std::slice::from_ref(&chime)),
            Some(BoardSound {
                allowed: true,
                sounding: vec![chime.id.clone()],
            })
        );
        assert_eq!(
            sounds.board(&s1, &plan, &[]),
            None,
            "a board without a sound says nothing of it"
        );

        sounds.forget_board(&s1, &plan, now);
        assert!(
            !sounds.allowed(&s1, &plan),
            "a removed board forgets its consent"
        );
        assert!(
            sounds.sounding_on(&s1, &plan).is_empty(),
            "and its sounds stop"
        );
    }

    #[test]
    fn the_settings_file_can_allow_every_board() {
        let dir = TestDir::new("sound-settings");
        let store = store(&dir);
        let chime = tone(&store, "chime", 0.2);
        let path = dir.join("settings.json");
        let read = |text: &str| {
            std::fs::write(&path, text).unwrap();
            read_settings(&path)
        };

        assert_eq!(
            read_settings(&dir.join("none.json")),
            (SoundSettings::BoardByBoard, None)
        );
        assert_eq!(
            read(r#"{"sound": "allowed", "theme": "dark"}"#),
            (SoundSettings::Allowed, None)
        );
        assert_eq!(
            read(r#"{"sound": "board by board"}"#),
            (SoundSettings::BoardByBoard, None)
        );
        assert_eq!(
            read(r#"{"theme": "dark"}"#),
            (SoundSettings::BoardByBoard, None)
        );
        for (text, says) in [
            (r#"{"sound": "loud"}"#, "gives `sound` as \"loud\""),
            (r#"{"sound": true}"#, "gives `sound` as true"),
            ("[1]", "no JSON object"),
            ("{", "is not JSON"),
        ] {
            let (settings, why) = read(text);
            assert_eq!(settings, SoundSettings::BoardByBoard, "{text}");
            assert!(
                why.as_deref().is_some_and(|why| why.contains(says)),
                "{text}: {why:?}"
            );
        }

        let mut sounds = Sounds::new(Box::new(Silent::default()), SoundSettings::Allowed);
        let (s1, plan) = (id("s1"), id("plan"));
        let asked = sounds.ask(
            (Source::Agent, true),
            (&s1, &plan),
            &chime,
            SoundTransport::Play,
            Instant::now(),
        );
        assert_eq!(asked, Asked::Played);
        assert_eq!(
            sounds.status(),
            SoundStatus {
                device: SoundDevice::Silent,
                settings: SoundSettings::Allowed,
                chimes: Some(symbios_canvas_protocol::ChimeStatus {
                    on: Vec::new(),
                    played: 0,
                    passed_over: 0,
                }),
            }
        );
    }

    #[test]
    fn the_settings_file_is_in_the_config_directory() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| std::ffi::OsString::from(value))
            }
        };

        assert_eq!(
            settings_path(env(&[("XDG_CONFIG_HOME", "/c"), ("HOME", "/h")])),
            Some(PathBuf::from("/c/symbios-canvas/settings.json"))
        );
        assert_eq!(
            settings_path(env(&[("XDG_CONFIG_HOME", "rel"), ("HOME", "/h")])),
            Some(PathBuf::from("/h/.config/symbios-canvas/settings.json"))
        );
        assert_eq!(settings_path(env(&[])), None);
    }

    #[test]
    fn a_silent_output_keeps_each_sounds_time() {
        let dir = TestDir::new("sound-time");
        let store = store(&dir);
        let chime = tone(&store, "chime", 0.2);
        let (s1, plan) = (id("s1"), id("plan"));
        let mut sounds = Sounds::default();
        let start = Instant::now();
        let at = |secs: f64| start + Duration::from_secs_f64(secs);

        sounds.ask(
            (Source::Person, true),
            (&s1, &plan),
            &chime,
            SoundTransport::Play,
            start,
        );
        assert_eq!(sounds.next_wake(), Some(at(0.2)));
        assert!(!sounds.tick(at(0.1)));
        assert!(sounds.sounding(&s1, &plan, &chime.id));
        // Played again, it starts again from the start.
        sounds.ask(
            (Source::Person, true),
            (&s1, &plan),
            &chime,
            SoundTransport::Play,
            at(0.1),
        );
        assert_eq!(sounds.next_wake(), Some(at(0.3)));
        assert!(!sounds.tick(at(0.25)));
        assert!(sounds.tick(at(0.3)));
        assert!(!sounds.sounding(&s1, &plan, &chime.id));
        assert_eq!(
            sounds.next_wake(),
            None,
            "a silent output holds no device to close"
        );

        let looped = held(
            &store,
            "hum",
            json!({"kind": "sound", "tone": {"shape": "square", "hz": 110, "secs": 0.2}, "loop": true}),
        );
        sounds.ask(
            (Source::Person, true),
            (&s1, &plan),
            &looped,
            SoundTransport::Toggle,
            start,
        );
        assert!(
            !sounds.tick(at(3600.0)),
            "a sound that loops plays until it is stopped"
        );
        assert_eq!(sounds.next_wake(), None);
        let asked = sounds.ask(
            (Source::Person, true),
            (&s1, &plan),
            &looped,
            SoundTransport::Toggle,
            at(3600.0),
        );
        assert_eq!(asked, Asked::Stopped);
        assert!(sounds.sounding_on(&s1, &plan).is_empty());
    }

    #[test]
    fn the_device_opens_at_the_first_allowed_play_and_closes_after_a_quiet_minute() {
        let dir = TestDir::new("sound-device");
        let store = store(&dir);
        let chime = tone(&store, "chime", 0.2);
        let (s1, plan) = (id("s1"), id("plan"));
        let output = Counted::default();
        let mut sounds = Sounds::new(Box::new(output.clone()), SoundSettings::BoardByBoard);
        let start = Instant::now();
        let at = |secs: f64| start + Duration::from_secs_f64(secs);

        sounds.ask(
            (Source::Agent, true),
            (&s1, &plan),
            &chime,
            SoundTransport::Play,
            start,
        );
        assert_eq!(
            (output.plays(), sounds.status().device),
            (0, SoundDevice::Closed)
        );
        sounds.ask(
            (Source::Person, true),
            (&s1, &plan),
            &chime,
            SoundTransport::Play,
            start,
        );
        assert_eq!(
            (output.plays(), sounds.status().device),
            (1, SoundDevice::Open)
        );

        sounds.tick(at(0.2));
        assert_eq!(
            sounds.next_wake(),
            Some(at(0.45)),
            "the device's sound is stopped a quarter of a second after its end"
        );
        sounds.tick(at(0.45));
        assert_eq!(
            sounds.next_wake(),
            Some(at(60.2)),
            "the quiet minute runs from the sound's end"
        );
        sounds.tick(at(60.1));
        assert_eq!(output.closes(), 0);
        // A sound within the minute keeps the device open, and the minute runs again from its end.
        sounds.ask(
            (Source::Person, true),
            (&s1, &plan),
            &chime,
            SoundTransport::Play,
            at(30.0),
        );
        sounds.tick(at(30.2));
        sounds.tick(at(60.2));
        assert_eq!(output.closes(), 0);
        assert_eq!(sounds.next_wake(), Some(at(90.2)));
        sounds.tick(at(90.2));
        assert_eq!(
            (output.closes(), sounds.status().device),
            (1, SoundDevice::Closed)
        );
        assert_eq!(sounds.next_wake(), None, "a closed device wakes nothing");
        sounds.tick(at(200.0));
        assert_eq!(output.closes(), 1);

        sounds.ask(
            (Source::Person, true),
            (&s1, &plan),
            &chime,
            SoundTransport::Play,
            at(300.0),
        );
        assert_eq!(
            (output.plays(), sounds.status().device),
            (3, SoundDevice::Open)
        );
    }

    #[test]
    fn a_chime_opens_the_device_as_a_sound_does_and_is_no_boards_sound() {
        let dir = TestDir::new("sound-chime-device");
        let store = store(&dir);
        let chime = tone(&store, "chime", 0.2);
        let (s1, plan) = (id("s1"), id("plan"));
        let output = Counted::default();
        let mut sounds = Sounds::new(Box::new(output.clone()), SoundSettings::BoardByBoard);
        sounds.chimes = Chimes::new(&[ChimeKind::Board], None);
        let start = Instant::now();
        let at = |secs: f64| start + Duration::from_secs_f64(secs);

        // Agents' requests ask for one in a frame; it plays at its end, with no consent, at its gain.
        sounds.chimes.ask(ChimeKind::Board, false);
        sounds.chimes.ask(ChimeKind::Chat, false);
        sounds.ring(start);
        assert_eq!(
            (output.plays(), sounds.status().device),
            (1, SoundDevice::Open)
        );
        let handle = output.handle(0);
        assert_eq!(handle.gain(), CHIME_VOLUME);
        assert!(!sounds.allowed(&s1, &plan) && !sounds.asks(&s1, &plan));
        assert!(
            sounds.voices.is_empty(),
            "no board's sound, of none of the cap"
        );
        assert_eq!(
            sounds.status().chimes,
            Some(symbios_canvas_protocol::ChimeStatus {
                on: vec!["board".into()],
                played: 1,
                passed_over: 0,
            }),
            "`chat` is off, and counts for nothing"
        );
        assert!(
            !handle.over(at(10.0)),
            "it plays whole, however late the device opens"
        );

        // The quiet minute runs from its end, and closes the device.
        sounds.tick(at(0.1));
        assert_eq!(sounds.next_wake(), Some(at(60.21)));
        sounds.tick(at(60.2));
        assert_eq!(output.closes(), 0);
        sounds.tick(at(60.21));
        assert_eq!(
            (output.closes(), sounds.status().device),
            (1, SoundDevice::Closed)
        );

        // A press of "Play" plays one that is off, counted as no agent's; a board's sound beside a chime keeps its
        // own time, and the chime stops none.
        sounds.allow(&s1, &plan);
        sounds.ask(
            (Source::Person, true),
            (&s1, &plan),
            &chime,
            SoundTransport::Play,
            at(100.0),
        );
        sounds.chime(ChimeKind::Show, at(100.1));
        assert_eq!(output.plays(), 3);
        assert_eq!(
            sounds.sounding_on(&s1, &plan),
            std::slice::from_ref(&chime.id)
        );
        assert_eq!(sounds.status().chimes.unwrap().played, 1);
        sounds.tick(at(100.2));
        assert_eq!(sounds.next_wake(), Some(at(100.45)));
    }

    #[test]
    fn a_sound_past_the_cap_stops_the_one_that_started_first() {
        let dir = TestDir::new("sound-cap");
        let store = store(&dir);
        let (s1, plan) = (id("s1"), id("plan"));
        let mut sounds = Sounds::default();
        let now = Instant::now();
        let all: Vec<HeldItem> = (0..=MAX_SOUNDS)
            .map(|at| tone(&store, &format!("t{at}"), 1.0))
            .collect();

        for item in &all[..MAX_SOUNDS] {
            sounds.ask(
                (Source::Person, true),
                (&s1, &plan),
                item,
                SoundTransport::Play,
                now,
            );
        }
        assert_eq!(sounds.sounding_on(&s1, &plan).len(), MAX_SOUNDS);
        let first = sounds.voices[0].handle.clone();
        sounds.ask(
            (Source::Person, true),
            (&s1, &plan),
            &all[MAX_SOUNDS],
            SoundTransport::Play,
            now,
        );

        let sounding = sounds.sounding_on(&s1, &plan);
        assert_eq!(sounding.len(), MAX_SOUNDS);
        assert_eq!(sounding[0], all[1].id);
        assert!(!sounds.sounding(&s1, &plan, &all[0].id));
        assert!(first.stopped(), "its output stops it too");
    }

    #[test]
    fn a_replaced_or_removed_sound_stops() {
        let dir = TestDir::new("sound-replaced");
        let store = store(&dir);
        let chime = tone(&store, "chime", 1.0);
        let bell = tone(&store, "bell", 1.0);
        let (s1, plan) = (id("s1"), id("plan"));
        let mut sounds = Sounds::default();
        let now = Instant::now();
        sounds.ask(
            (Source::Person, true),
            (&s1, &plan),
            &chime,
            SoundTransport::Play,
            now,
        );
        sounds.ask(
            (Source::Person, true),
            (&s1, &plan),
            &bell,
            SoundTransport::Play,
            now,
        );
        let stop = sounds.voices[0].handle.clone();

        sounds.keep_board(&s1, &plan, &[chime.clone(), bell.clone()], now);
        assert_eq!(
            sounds.sounding_on(&s1, &plan).len(),
            2,
            "a revision that keeps them keeps them playing"
        );

        let louder = tone(&store, "chime", 2.0);
        sounds.keep_board(&s1, &plan, &[louder, bell.clone()], now);
        assert_eq!(
            sounds.sounding_on(&s1, &plan),
            std::slice::from_ref(&bell.id)
        );
        assert!(stop.stopped());

        sounds.keep_board(&s1, &plan, &[], now);
        assert!(sounds.sounding_on(&s1, &plan).is_empty());
    }

    #[test]
    fn a_tone_has_its_length_its_fades_and_its_peak() {
        let shaped = |shape: &str, volume: f32| {
            let tone: Tone =
                serde_json::from_value(json!({"shape": shape, "hz": 440, "secs": 0.5})).unwrap();
            ToneSource::new(&tone, volume, false)
        };
        for shape in ["sine", "square", "triangle"] {
            let source = shaped(shape, 1.0);
            let fade = source.fade;
            assert_eq!(source.frames, 24_000, "{shape}");
            assert_eq!(
                rodio::Source::total_duration(&source),
                Some(Duration::from_millis(500))
            );
            let samples: Vec<f32> = source.collect();
            assert_eq!(samples.len(), 24_000, "{shape}");
            let peak = samples
                .iter()
                .fold(0.0f32, |peak, sample| peak.max(sample.abs()));
            assert!((0.49..=0.5).contains(&peak), "{shape}: {peak}");
            #[allow(clippy::cast_precision_loss)]
            for at in 0..fade as usize {
                let most = 0.5 * at as f32 / fade as f32 + 1e-6;
                assert!(samples[at].abs() <= most, "{shape} fades in: {at}");
                assert!(
                    samples[samples.len() - 1 - at].abs() <= most + 0.5 / fade as f32,
                    "{shape} fades out: {at}"
                );
            }
            assert_eq!(fade, 240, "a fade of 5 ms at 48 kHz");
        }
        let quiet: Vec<f32> = shaped("square", 0.5).collect();
        let peak = quiet
            .iter()
            .fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        assert!((peak - 0.25).abs() < 1e-6, "{peak}");

        let click: Tone = serde_json::from_value(json!({"shape": "click"})).unwrap();
        let source = ToneSource::new(&click, 1.0, false);
        assert_eq!(source.frames, 1440, "a click is 0.03 s");
        assert!((source.hz - 2000.0).abs() < f64::EPSILON);
        let samples: Vec<f32> = source.collect();
        let first = samples[..480]
            .iter()
            .fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        let last = samples[960..]
            .iter()
            .fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        assert!(last < first / 5.0, "a click dies away: {first} then {last}");

        let looped: Vec<f32> = ToneSource::new(&click, 1.0, true)
            .take(1440 * 2 + 1)
            .collect();
        assert_eq!(looped.len(), 1440 * 2 + 1, "a tone that loops goes on");
        assert!(
            (looped[1440] - looped[0]).abs() < f32::EPSILON,
            "from its start each time"
        );
    }

    #[test]
    fn a_sound_item_shows_its_length_as_minutes_seconds_and_tenths() {
        for (secs, shown) in [
            (0.03, "0:00.0"),
            (0.5, "0:00.5"),
            (9.96, "0:10.0"),
            (75.34, "1:15.3"),
            (3600.0, "60:00.0"),
        ] {
            assert_eq!(crate::controls::length(secs), shown, "{secs}");
        }
    }

    #[test]
    fn a_wav_or_an_ogg_put_by_its_hash_is_held_with_its_facts() {
        let dir = TestDir::new("sound-facts");
        let store = store(&dir);
        let wav_hash = store.put(&wav(2, 8000, 16, 2000)).unwrap();
        // Made with `sox -n -r 22050 -c 1 tone.ogg synth 0.5 sine 440`.
        let ogg = include_bytes!("../tests/fixtures/tone-440hz-0.5s.ogg");
        let ogg_hash = store.put(ogg).unwrap();

        let from_wav = held(
            &store,
            "chime",
            json!({"kind": "sound", "hash": wav_hash.to_string(), "label": "Chime", "volume": 0.5}),
        );
        let HeldContent::Sound {
            format,
            secs,
            rate,
            channels,
            label,
            volume,
            ..
        } = &from_wav.content
        else {
            panic!("{from_wav:?}");
        };
        assert_eq!(*format, Some(SoundFormat::Wav));
        assert!((secs - 0.25).abs() < 1e-9, "{secs}");
        assert_eq!((*rate, *channels), (Some(8000), Some(2)));
        assert_eq!((label.as_deref(), *volume), (Some("Chime"), Some(0.5)));
        let (playable, secs) = Playable::of(&from_wav).unwrap();
        assert_eq!(
            playable.what,
            Played::File {
                hash: wav_hash.to_string(),
                format: SoundFormat::Wav
            }
        );
        assert!((playable.volume - 0.5).abs() < f32::EPSILON && (secs - 0.25).abs() < 1e-9);

        let from_ogg = held(
            &store,
            "tone",
            json!({"kind": "sound", "hash": ogg_hash.to_string()}),
        );
        let HeldContent::Sound {
            format,
            secs,
            rate,
            channels,
            ..
        } = &from_ogg.content
        else {
            panic!("{from_ogg:?}");
        };
        assert_eq!(*format, Some(SoundFormat::Ogg));
        assert!((secs - 0.5).abs() < 0.01, "{secs}");
        assert_eq!((*rate, *channels), (Some(22_050), Some(1)));
        assert!(check_decodes(ogg.to_vec(), &read_sound(ogg).unwrap()).is_ok());
    }

    #[test]
    fn a_sound_whose_header_reads_and_whose_samples_do_not_is_refused() {
        let dir = TestDir::new("sound-undecoded");
        let store = store(&dir);
        // The OGG's first page alone: its header reads, and it holds no sample.
        let ogg = include_bytes!("../tests/fixtures/tone-440hz-0.5s.ogg");
        let first_page = 27
            + usize::from(ogg[26])
            + ogg[27..27 + usize::from(ogg[26])]
                .iter()
                .map(|length| usize::from(*length))
                .sum::<usize>();
        let cut = &ogg[..first_page];
        let headed = read_sound(cut);
        let failure = match headed {
            Ok(facts) => check_decodes(cut.to_vec(), &facts).unwrap_err(),
            Err(failure) => failure,
        };
        assert_eq!(failure.code, Code::BadContent);

        let empty = wav(1, 8000, 16, 0);
        let facts = SoundFacts {
            format: SoundFormat::Wav,
            secs: 0.0,
            rate: 8000,
            channels: 1,
        };
        let failure = check_decodes(empty, &facts).unwrap_err();
        assert_eq!(failure.code, Code::BadContent);
        assert!(
            failure.message.contains("does not decode"),
            "{}",
            failure.message
        );

        let hash = store.put(&b"RIFF\0\0\0\0WAVEjunk"[..]).unwrap();
        let item: Item = serde_json::from_value(
            json!({"id": "bad", "content": {"kind": "sound", "hash": hash.to_string()}}),
        )
        .unwrap();
        assert_eq!(
            items::keep(&store, &item).unwrap_err().code,
            Code::BadContent
        );
    }

    /// The item `name` with the sound `content`, and its `title`, as the board holds it.
    fn titled(store: &Store, name: &str, title: &str, content: serde_json::Value) -> HeldItem {
        let item: Item =
            serde_json::from_value(json!({"id": name, "title": title, "content": content}))
                .unwrap();
        items::keep(store, &item).unwrap()
    }

    #[test]
    fn a_sound_whose_length_cannot_be_counted_ends_at_once_and_nothing_panics() {
        let dir = TestDir::new("sound-length");
        let store = store(&dir);
        let (s1, plan) = (id("s1"), id("plan"));
        let mut sounds = Sounds::default();
        let now = Instant::now();
        for secs in [f64::INFINITY, f64::NAN, -1.0, 1e300, f64::MAX, 1e19] {
            let mut chime = tone(&store, "chime", 0.2);
            if let HeldContent::Sound { secs: length, .. } = &mut chime.content {
                *length = secs;
            }
            let asked = sounds.ask(
                (Source::Person, true),
                (&s1, &plan),
                &chime,
                SoundTransport::Play,
                now,
            );
            assert_eq!(asked, Asked::Played, "{secs}");
            assert_eq!(sounds.next_wake(), Some(now), "{secs}");
            assert!(sounds.tick(now), "{secs}: it ends at once");
            assert!(!sounds.sounding(&s1, &plan, &chime.id), "{secs}");
        }
        // A length that is long, and still counted, plays until then.
        let mut long = tone(&store, "long", 0.2);
        if let HeldContent::Sound { secs, .. } = &mut long.content {
            *secs = 1e10;
        }
        sounds.ask(
            (Source::Person, true),
            (&s1, &plan),
            &long,
            SoundTransport::Play,
            now,
        );
        assert!(!sounds.tick(now));
        assert!(sounds.sounding(&s1, &plan, &long.id));
        assert!(sounds.next_wake().is_some_and(|at| at > now));
    }

    /// A WAV of `wav`'s 800 frames at 8,000 samples a second in one channel of 16 bits, whose `fact` chunk, before its
    /// `data`, hides a second `fmt ` chunk of the rate `rate`, which the canvas's header walk passes over and hound
    /// reads.
    fn hidden_fmt(rate: u32) -> Vec<u8> {
        let plain = wav(1, 8000, 16, 800);
        let mut fmt = b"fmt ".to_vec();
        fmt.extend_from_slice(&16u32.to_le_bytes());
        fmt.extend_from_slice(&1u16.to_le_bytes());
        fmt.extend_from_slice(&1u16.to_le_bytes());
        fmt.extend_from_slice(&rate.to_le_bytes());
        fmt.extend_from_slice(&(rate * 2).to_le_bytes());
        fmt.extend_from_slice(&2u16.to_le_bytes());
        fmt.extend_from_slice(&16u16.to_le_bytes());
        let mut file = plain[..36].to_vec();
        file.extend_from_slice(b"fact");
        file.extend_from_slice(&u32::try_from(4 + fmt.len()).unwrap().to_le_bytes());
        file.extend_from_slice(&800u32.to_le_bytes());
        file.extend_from_slice(&fmt);
        file.extend_from_slice(&plain[36..]);
        file
    }

    #[test]
    fn a_wav_its_decoder_reads_otherwise_than_its_header_is_refused_and_a_decoder_that_panics_is_answered()
     {
        let dir = TestDir::new("sound-hidden-fmt");
        let store = store(&dir);
        for (rate, says) in [
            (0, "its decoder failed"),
            (
                16_000,
                "its decoder reads 1 channels at 16000 samples a second, and its header says 1 at 8000",
            ),
        ] {
            let file = hidden_fmt(rate);
            let facts = read_sound(&file).unwrap();
            assert_eq!((facts.rate, facts.channels), (8000, 1), "the header walk");
            let failure = check_decodes(file.clone(), &facts).unwrap_err();
            assert_eq!(failure.code, Code::BadContent);
            assert!(
                failure.message.contains(says),
                "{rate}: {}",
                failure.message
            );
            // A put of it is answered, and refused.
            let hash = store.put(&file).unwrap();
            let item: Item = serde_json::from_value(
                json!({"id": "bad", "content": {"kind": "sound", "hash": hash.to_string()}}),
            )
            .unwrap();
            let refused = items::keep(&store, &item).unwrap_err();
            assert_eq!(refused.code, Code::BadContent, "{rate}");
        }
        // As it starts on the device, the same decoder is no source, and no panic.
        let Err(error) = decoder(hidden_fmt(0).into(), SoundFormat::Wav, false) else {
            panic!("a decoder that panics is no source");
        };
        assert!(error.contains("its decoder failed"), "{error}");
        assert!(decoder(hidden_fmt(0).into(), SoundFormat::Wav, true).is_err());
    }

    #[test]
    fn a_sound_stops_only_when_it_plays_something_else_and_its_volume_applies_as_it_plays() {
        let dir = TestDir::new("sound-kept");
        let store = store(&dir);
        let (s1, plan) = (id("s1"), id("plan"));
        let output = Counted::default();
        let mut sounds = Sounds::new(Box::new(output.clone()), SoundSettings::BoardByBoard);
        let now = Instant::now();
        let sine = json!({"kind": "sound", "tone": {"shape": "square", "hz": 440, "secs": 1}});
        let chime = titled(&store, "chime", "Chime", sine.clone());
        sounds.ask(
            (Source::Person, true),
            (&s1, &plan),
            &chime,
            SoundTransport::Play,
            now,
        );
        let handle = output.handle(0);
        assert!((handle.gain() - 1.0).abs() < f32::EPSILON);
        // What the device plays, through its handle.
        let square: Tone =
            serde_json::from_value(json!({"shape": "square", "hz": 440, "secs": 1})).unwrap();
        let mut playing = Stoppable::new(
            Box::new(ToneSource::new(&square, 1.0, false)),
            handle.clone(),
            None,
        );
        let loud = playing.nth(1000).unwrap().abs();
        assert!((loud - 0.5).abs() < 1e-6, "{loud}");

        // A new title, caption and label keep it playing, with the item as it is now.
        let mut renamed = titled(&store, "chime", "The chime", sine.clone());
        renamed.caption = Some("rings".to_owned());
        sounds.keep_board(&s1, &plan, std::slice::from_ref(&renamed), now);
        assert!(sounds.sounding(&s1, &plan, &chime.id));
        assert!(!handle.stopped());
        assert_eq!(sounds.voices[0].item, renamed);

        // A new volume reaches the source as it plays.
        let mut quieter_content = sine.clone();
        quieter_content["volume"] = json!(0.25);
        let quieter = titled(&store, "chime", "The chime", quieter_content);
        sounds.keep_board(&s1, &plan, std::slice::from_ref(&quieter), now);
        assert!(sounds.sounding(&s1, &plan, &chime.id) && !handle.stopped());
        assert!((handle.gain() - 0.25).abs() < f32::EPSILON);
        let soft = playing.next().unwrap().abs();
        assert!((soft - 0.125).abs() < 1e-6, "{soft}");

        // A new `loop` stops it.
        let mut looped_content = sine.clone();
        looped_content["loop"] = json!(true);
        let looped = titled(&store, "chime", "The chime", looped_content);
        sounds.keep_board(&s1, &plan, std::slice::from_ref(&looped), now);
        assert!(!sounds.sounding(&s1, &plan, &chime.id));
        assert!(handle.stopped());
        assert_eq!(playing.next(), None, "its source ends");

        // A new `hash` stops it.
        let first = store.put(&wav(1, 8000, 16, 800)).unwrap();
        let second = store.put(&wav(1, 8000, 16, 801)).unwrap();
        let take = titled(
            &store,
            "take",
            "Take",
            json!({"kind": "sound", "hash": first.to_string()}),
        );
        sounds.ask(
            (Source::Person, true),
            (&s1, &plan),
            &take,
            SoundTransport::Play,
            now,
        );
        let retitled = titled(
            &store,
            "take",
            "Take two",
            json!({"kind": "sound", "hash": first.to_string()}),
        );
        sounds.keep_board(&s1, &plan, std::slice::from_ref(&retitled), now);
        assert!(sounds.sounding(&s1, &plan, &take.id));
        let other = titled(
            &store,
            "take",
            "Take two",
            json!({"kind": "sound", "hash": second.to_string()}),
        );
        sounds.keep_board(&s1, &plan, std::slice::from_ref(&other), now);
        assert!(!sounds.sounding(&s1, &plan, &take.id));
        assert!(output.handle(1).stopped());
    }

    #[test]
    fn a_sound_ends_as_its_source_runs_out_and_the_device_stops_it_a_quarter_second_after_its_time()
    {
        let dir = TestDir::new("sound-ends");
        let store = store(&dir);
        let chime = tone(&store, "chime", 0.2);
        let (s1, plan) = (id("s1"), id("plan"));
        let output = Counted::default();
        let mut sounds = Sounds::new(Box::new(output.clone()), SoundSettings::BoardByBoard);
        let start = Instant::now();
        let at = |secs: f64| start + Duration::from_secs_f64(secs);
        let play = |sounds: &mut Sounds, when: Instant| {
            sounds.ask(
                (Source::Person, true),
                (&s1, &plan),
                &chime,
                SoundTransport::Play,
                when,
            )
        };

        // The source runs out before the engine's time: the sound ends then.
        play(&mut sounds, start);
        output.handle(0).run_out();
        assert!(sounds.tick(at(0.1)), "it ends as its source runs out");
        assert!(!sounds.sounding(&s1, &plan, &chime.id));

        // At the engine's time the sound ends, and the device's goes on for a quarter of a second, then stops.
        play(&mut sounds, at(1.0));
        assert!(sounds.tick(at(1.2)));
        assert!(!sounds.sounding(&s1, &plan, &chime.id));
        let lingering = output.handle(1);
        assert!(!lingering.stopped(), "its tail still plays");
        assert_eq!(sounds.next_wake(), Some(at(1.45)));
        assert!(!sounds.tick(at(1.44)));
        assert!(!lingering.stopped());
        sounds.tick(at(1.45));
        assert!(lingering.stopped());
        assert_eq!(sounds.next_wake(), Some(at(61.2)), "then the quiet minute");

        // A source on the device marks its handle run out, once, and wakes the canvas.
        let click: Tone = serde_json::from_value(json!({"shape": "click"})).unwrap();
        let (wakes, woken) = mpsc::channel();
        let handle = Handle::new(1.0, None);
        let source = Stoppable::new(
            Box::new(ToneSource::new(&click, 1.0, false)),
            handle.clone(),
            Some(Waker::Headless(wakes)),
        );
        assert_eq!(source.count(), 1440);
        assert!(handle.ran_out());
        assert_eq!(woken.try_iter().count(), 1);
        // One the engine stopped does not count as run out.
        let stopped = Handle::new(1.0, None);
        stopped.stop();
        let mut source = Stoppable::new(
            Box::new(ToneSource::new(&click, 1.0, false)),
            stopped.clone(),
            None,
        );
        assert_eq!(source.next(), None);
        assert!(!stopped.ran_out());
    }

    /// The sources a fake device plays, until it closes or a test takes them.
    type Kept = Arc<Mutex<Vec<Stoppable>>>;

    /// What a fake device saw: a sound added, by its gain, or the device closed.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Seen {
        Added(f32),
        Closed,
    }

    /// The opener of a fake device: it counts its opens, waits for `release` before each when it has one, tells `seen`
    /// what the device plays, and keeps the sources it plays in `kept` until it closes or a test takes them.
    struct Fake {
        opens: Arc<AtomicUsize>,
        release: Option<Mutex<mpsc::Receiver<()>>>,
        seen: mpsc::Sender<Seen>,
        kept: Kept,
        /// The timeline of the device it opened last.
        timeline: Arc<Mutex<Option<Timeline>>>,
    }

    struct FakeMixer {
        seen: mpsc::Sender<Seen>,
        kept: Kept,
        timeline: Arc<Mutex<Option<Timeline>>>,
    }

    impl Mixer for FakeMixer {
        fn add(&mut self, source: Stoppable) {
            let gain = source.handle.gain();
            self.kept.lock().unwrap().push(source);
            self.seen.send(Seen::Added(gain)).unwrap();
        }

        fn format(&self) -> (rodio::ChannelCount, rodio::SampleRate) {
            (NonZero::<u16>::MIN, NonZero::new(48_000).unwrap())
        }

        fn add_timeline(&mut self, timeline: Timeline) {
            *self.timeline.lock().unwrap() = Some(timeline);
        }
    }

    impl Drop for FakeMixer {
        fn drop(&mut self) {
            self.kept.lock().unwrap().clear();
            // INTENTIONAL: a test that has ended reads nothing more.
            let _ = self.seen.send(Seen::Closed);
        }
    }

    impl Opener for Fake {
        fn open(&self) -> Result<Box<dyn Mixer>, String> {
            self.opens.fetch_add(1, Ordering::Relaxed);
            if let Some(release) = &self.release {
                release
                    .lock()
                    .unwrap()
                    .recv()
                    .map_err(|_| "the test ended".to_owned())?;
            }
            Ok(Box::new(FakeMixer {
                seen: self.seen.clone(),
                kept: Arc::clone(&self.kept),
                timeline: Arc::clone(&self.timeline),
            }))
        }
    }

    /// A fake device's opener that waits for its release when `waits`, with its count of opens, the release, what it
    /// saw and what it keeps.
    fn fake(
        waits: bool,
    ) -> (
        Fake,
        Arc<AtomicUsize>,
        mpsc::Sender<()>,
        mpsc::Receiver<Seen>,
        Kept,
    ) {
        let opens = Arc::new(AtomicUsize::new(0));
        let (release, released) = mpsc::channel();
        let (seen, saw) = mpsc::channel();
        let kept = Arc::new(Mutex::new(Vec::new()));
        let opener = Fake {
            opens: Arc::clone(&opens),
            release: waits.then(|| Mutex::new(released)),
            seen,
            kept: Arc::clone(&kept),
            timeline: Arc::default(),
        };
        (opener, opens, release, saw, kept)
    }

    /// What the fake device saw next, within five seconds.
    fn next_seen(saw: &mpsc::Receiver<Seen>) -> Seen {
        saw.recv_timeout(Duration::from_secs(5))
            .expect("the device's thread does what it was asked within five seconds")
    }

    /// A click, as the device plays it.
    fn click() -> Playable {
        Playable {
            what: Played::Tone(serde_json::from_value(json!({"shape": "click"})).unwrap()),
            looped: false,
            volume: 1.0,
        }
    }

    #[test]
    fn while_the_device_opens_no_second_opener_starts_and_a_play_over_by_then_does_not_play_late() {
        let (opener, opens, release, saw, _) = fake(true);
        let no_file: ReadFile = Arc::new(|hash: &str| Err(format!("no file `{hash}`")));
        let mut device = Device::with_opener(no_file, Arc::new(opener), None);
        let far = Instant::now() + Duration::from_secs(3600);

        device.play(click(), Handle::new(0.1, Some(far)), Instant::now());
        let began = Instant::now();
        while opens.load(Ordering::Relaxed) == 0 && began.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(opens.load(Ordering::Relaxed), 1);
        // While it opens: a close, a play, a play stopped before it opens, a play whose time has ended by then, a
        // close and a play.
        device.close();
        device.play(click(), Handle::new(0.2, Some(far)), Instant::now());
        let stopped = Handle::new(0.3, Some(far));
        device.play(click(), stopped.clone(), Instant::now());
        stopped.stop();
        device.play(
            click(),
            Handle::new(0.4, Some(Instant::now())),
            Instant::now(),
        );
        device.close();
        device.play(click(), Handle::new(0.5, None), Instant::now());
        assert_eq!(device.device(), SoundDevice::Open, "it opens");
        assert_eq!(
            opens.load(Ordering::Relaxed),
            1,
            "no second opener while one opens"
        );

        release.send(()).unwrap();
        for gain in [0.1, 0.2, 0.5] {
            assert_eq!(next_seen(&saw), Seen::Added(gain));
        }
        device.close();
        assert_eq!(next_seen(&saw), Seen::Closed);
        assert_eq!(device.device(), SoundDevice::Closed);
        assert_eq!(opens.load(Ordering::Relaxed), 1);

        // A play after it closed opens it again.
        release.send(()).unwrap();
        device.play(click(), Handle::new(0.6, Some(far)), Instant::now());
        assert_eq!(next_seen(&saw), Seen::Added(0.6));
        assert_eq!(opens.load(Ordering::Relaxed), 2);
        device.close();
        assert_eq!(next_seen(&saw), Seen::Closed);
    }

    #[test]
    fn thirty_two_plays_of_one_file_read_it_once_and_its_bytes_go_with_the_last_that_plays_it() {
        let (opener, _, _, saw, kept) = fake(false);
        let reads = Arc::new(AtomicUsize::new(0));
        let bytes = wav(1, 8000, 16, 800);
        let read: ReadFile = {
            let reads = Arc::clone(&reads);
            Arc::new(move |_: &str| {
                reads.fetch_add(1, Ordering::Relaxed);
                Ok(bytes.clone())
            })
        };
        let mut device = Device::with_opener(read, Arc::new(opener), None);
        let far = Instant::now() + Duration::from_secs(3600);
        let file = Playable {
            what: Played::File {
                hash: "0e7d91c4b2f35a6819e2d3c4b5a69788".to_owned(),
                format: SoundFormat::Wav,
            },
            looped: false,
            volume: 1.0,
        };

        for _ in 0..MAX_SOUNDS {
            device.play(file.clone(), Handle::new(1.0, Some(far)), Instant::now());
        }
        for _ in 0..MAX_SOUNDS {
            assert_eq!(next_seen(&saw), Seen::Added(1.0));
        }
        assert_eq!(reads.load(Ordering::Relaxed), 1, "read once");

        // The sounds end: their bytes go, and the next play reads the file again.
        kept.lock().unwrap().clear();
        device.play(file.clone(), Handle::new(0.5, Some(far)), Instant::now());
        assert_eq!(next_seen(&saw), Seen::Added(0.5));
        assert_eq!(reads.load(Ordering::Relaxed), 2);
        device.close();
        assert_eq!(next_seen(&saw), Seen::Closed);
    }

    #[test]
    fn a_synths_note_waits_for_its_bake_apart_and_plays_once_it_is_there_while_a_click_goes_on() {
        let (opener, _, _, saw, _) = fake(false);
        let no_file: ReadFile = Arc::new(|hash: &str| Err(format!("no file `{hash}`")));
        let mut device = Device::with_opener(no_file, Arc::new(opener), None);
        let far = Instant::now() + Duration::from_secs(3600);
        let bake = Arc::new(Bake::default());
        let note = Playable {
            what: Played::Baked {
                key: "synth-test".to_owned(),
                bake: Arc::clone(&bake),
            },
            looped: false,
            volume: 1.0,
        };

        device.play(note.clone(), Handle::new(0.5, Some(far)), Instant::now());
        device.play(click(), Handle::new(0.25, Some(far)), Instant::now());
        assert_eq!(next_seen(&saw), Seen::Added(0.25), "the click goes on");
        bake.finish(Ok(wav(1, 48_000, 16, 480)));
        assert_eq!(next_seen(&saw), Seen::Added(0.5), "the note, once baked");
        device.play(note, Handle::new(0.75, Some(far)), Instant::now());
        assert_eq!(
            next_seen(&saw),
            Seen::Added(0.75),
            "baked, it plays at once"
        );
        // A note whose bake fails does not play, and ends at once, as it has no end of its own on the device.
        let failing = Arc::new(Bake::default());
        let handle = Handle::new(1.0, None);
        device.play(
            Playable {
                what: Played::Baked {
                    key: "synth-fails".to_owned(),
                    bake: Arc::clone(&failing),
                },
                looped: false,
                volume: 1.0,
            },
            handle.clone(),
            Instant::now(),
        );
        failing.finish(Err("the patch has no output".to_owned()));
        let began = Instant::now();
        while !handle.ran_out() && began.elapsed() < Duration::from_secs(10) {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(handle.ran_out(), "a note whose bake failed ends");
        device.close();
        assert_eq!(next_seen(&saw), Seen::Closed);
    }

    #[test]
    fn a_synths_note_on_the_device_ends_as_it_runs_out_however_late_it_starts_and_in_silence_at_its_length()
     {
        let note = Playable {
            what: Played::Baked {
                key: "synth-test".to_owned(),
                bake: Arc::new(Bake::default()),
            },
            looped: false,
            volume: 1.0,
        };
        let now = Instant::now();
        let (opener, ..) = fake(false);
        let no_file: ReadFile = Arc::new(|hash: &str| Err(format!("no file `{hash}`")));
        let device = Device::with_opener(no_file, Arc::new(opener), None);
        let on_device = Sounds::new(Box::new(device), SoundSettings::Allowed);
        assert_eq!(on_device.ends_of(&note, now, 1.0), None);
        assert_eq!(
            on_device.ends_of(&click(), now, 1.0),
            Some(now + Duration::from_secs(1)),
            "any other sound keeps its time"
        );
        let silent = Sounds::new(Box::new(Silent::default()), SoundSettings::Allowed);
        assert_eq!(
            silent.ends_of(&note, now, 1.0),
            Some(now + Duration::from_secs(1))
        );
    }

    /// A sine of 440 Hz, half of full scale, as symbios-audio writes a patch.
    #[cfg(feature = "audio")]
    fn sine() -> serde_json::Value {
        json!({
            "seed": 1,
            "graph": {"nodes": [{"id": 0, "kind": {"kind": "Sine", "freq_hz": 440.0, "amplitude": 0.5}}], "output": 0}
        })
    }

    #[cfg(feature = "audio")]
    #[test]
    fn a_bake_let_go_before_the_pool_comes_to_it_is_held_by_nothing_and_its_job_bakes_nothing() {
        // Each of the pool's threads busy, and known to be: the note's job waits behind them.
        let grower = Grower::default();
        let (started, running) = mpsc::channel();
        let gate = Arc::new(std::sync::Barrier::new(crate::grown::POOL_THREADS + 1));
        let busy: Vec<_> = (0..crate::grown::POOL_THREADS)
            .map(|_| {
                let (started, gate) = (started.clone(), Arc::clone(&gate));
                grower.start(move || {
                    started.send(()).unwrap();
                    gate.wait();
                    Ok(())
                })
            })
            .collect();
        for _ in 0..crate::grown::POOL_THREADS {
            running.recv_timeout(Duration::from_secs(30)).unwrap();
        }
        let mut synths = Synths::default();
        synths.use_grower(grower);
        let synth: Synth =
            serde_json::from_value(json!({"patch": sine(), "note": "pitch"})).unwrap();
        let (s1, plan, note) = (id("s1"), id("plan"), id("note"));
        let (_, bake, _) = synths.wanted((&s1, &plan, &note), &synth, &State::new());
        let held = Arc::downgrade(&bake);
        drop(bake);
        synths.forget_board(&s1, &plan);
        assert!(
            held.upgrade().is_none(),
            "a bake no item asks for and no play waits on is gone, its job still queued"
        );
        gate.wait();
        for ticket in busy {
            let began = Instant::now();
            while ticket.take().is_none() && began.elapsed() < Duration::from_secs(30) {
                thread::sleep(Duration::from_millis(5));
            }
        }
    }

    #[cfg(feature = "audio")]
    #[test]
    fn a_synths_note_bakes_as_its_board_is_followed_again_as_a_value_it_names_changes_and_plays_as_they_ask()
     {
        let dir = TestDir::new("sound-synth");
        let store = store(&dir);
        let (s1, plan) = (id("s1"), id("plan"));
        let note = held(
            &store,
            "note",
            json!({"kind": "sound", "synth": {"patch": sine(), "note": "pitch", "secs": 0.05}}),
        );
        let values = |pitch: f64| State::from([(id("pitch"), StateValue::Number(pitch))]);
        let output = Silent::default();
        let mut sounds = Sounds::new(Box::new(output.clone()), SoundSettings::Allowed);
        let keys = |sounds: &Sounds| -> Vec<String> {
            sounds
                .synths
                .held()
                .into_iter()
                .map(|(key, _)| key.clone())
                .collect()
        };

        sounds.follow_synths((&s1, &plan), 1, std::slice::from_ref(&note), &values(60.0));
        let first = keys(&sounds);
        assert_eq!(first.len(), 1);
        sounds.follow_synths((&s1, &plan), 1, std::slice::from_ref(&note), &values(60.0));
        assert_eq!(keys(&sounds), first, "nothing changed, nothing bakes");

        // A value it names changes: it bakes again, and the bake no item asks for is let go.
        sounds.follow_synths((&s1, &plan), 1, std::slice::from_ref(&note), &values(72.0));
        let second = keys(&sounds);
        assert_eq!(second.len(), 1);
        assert_ne!(second, first);
        let bake = Arc::clone(sounds.synths.held()[0].1);
        let began = Instant::now();
        while !bake.done() && began.elapsed() < Duration::from_secs(30) {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(matches!(bake.ready(), Some(Ok(_))), "{bake:?}");

        // A play takes the note its values ask for as it plays, and lasts its length.
        let asked = sounds.ask_at(
            (Source::Person, true),
            (&s1, &plan),
            (&note, &values(72.0)),
            SoundTransport::Play,
            Instant::now(),
            None,
        );
        assert_eq!(asked, Asked::Played);
        let heard = output.heard();
        let Played::Baked { key, bake: played } = &heard[0].what else {
            panic!("a synth's note plays as baked: {:?}", heard[0].what);
        };
        assert_eq!((key, Arc::ptr_eq(played, &bake)), (&second[0], true));

        // Another patch plays something else; a board with no synth lets its bakes go.
        let other = held(
            &store,
            "note",
            json!({"kind": "sound", "synth": {"patch": sine(), "note": 61}}),
        );
        assert!(!plays_alike(&note, &other));
        assert!(plays_alike(&note, &note.clone()));
        sounds.follow_synths((&s1, &plan), 2, &[], &values(72.0));
        assert!(sounds.synths.held().is_empty());
    }

    #[test]
    fn a_file_slow_to_read_holds_up_no_other_play_nor_a_cue_and_a_cue_of_it_plays_late_rather_than_never()
     {
        let (opener, _, _, saw, _) = fake(false);
        let timeline = Arc::clone(&opener.timeline);
        // A reader that holds the file's bytes until the test lets it go, as a disk does with a file of 256 MiB.
        let (release, released) = mpsc::channel::<()>();
        let released = Mutex::new(released);
        let reads = Arc::new(AtomicUsize::new(0));
        let bytes = wav(1, 8000, 16, 800);
        let read: ReadFile = {
            let reads = Arc::clone(&reads);
            Arc::new(move |_: &str| {
                reads.fetch_add(1, Ordering::Relaxed);
                released
                    .lock()
                    .unwrap()
                    .recv()
                    .map_err(|_| "the test ended".to_owned())?;
                Ok(bytes.clone())
            })
        };
        let mut device = Device::with_opener(read, Arc::new(opener), None);
        let far = Instant::now() + Duration::from_secs(3600);
        let file = Playable {
            what: Played::File {
                hash: "0e7d91c4b2f35a6819e2d3c4b5a69788".to_owned(),
                format: SoundFormat::Wav,
            },
            looped: false,
            volume: 1.0,
        };

        // A play of the file, whose read waits; a cue of a click placed ahead; a cue of the file itself, on a beat
        // that passes while it is read; and a click at once.
        device.play(file.clone(), Handle::new(0.25, Some(far)), Instant::now());
        device.place(
            click(),
            Handle::new(1.0, Some(far + Duration::from_secs(1))),
            Placement {
                at: far,
                placed: Instant::now(),
                replaces: None,
            },
        );
        let beat = Instant::now();
        device.place(
            file.clone(),
            Handle::new(0.75, Some(far)),
            Placement {
                at: beat,
                placed: beat,
                replaces: None,
            },
        );
        device.play(click(), Handle::new(0.5, Some(far)), Instant::now());

        // The click plays, and the cue reaches the timeline, before its beat, while the file is still being read.
        assert_eq!(next_seen(&saw), Seen::Added(0.5));
        let mut held = timeline
            .lock()
            .unwrap()
            .take()
            .expect("the device has a timeline");
        let samples: Vec<f32> = held.by_ref().take(64).collect();
        assert!(samples.iter().all(|sample| *sample == 0.0));
        assert_eq!(held.held(), (1, 0), "the click's cue waits for its beat");
        // The file read, its play starts, and its cue too, late, rather than never; the file was read once for both.
        release.send(()).unwrap();
        assert_eq!(next_seen(&saw), Seen::Added(0.25));
        device.play(click(), Handle::new(0.125, Some(far)), Instant::now());
        assert_eq!(next_seen(&saw), Seen::Added(0.125));
        let _: Vec<f32> = held.by_ref().take(64).collect();
        let (waiting, playing) = held.held();
        assert_eq!(
            waiting + playing,
            2,
            "both cues on the timeline: {:?}",
            held.held()
        );
        assert_eq!(device.dropped_late(), 0);
        assert_eq!(reads.load(Ordering::Relaxed), 1, "read once");
        device.close();
        assert_eq!(next_seen(&saw), Seen::Closed);
        // The bytes a reading thread hands over are the ones the sounds share, never copied.
        let read = wav(1, 8000, 16, 8);
        let at = read.as_ptr();
        let shared = FileBytes::from(read);
        assert_eq!(shared.clone().as_ref().as_ptr(), at);
    }

    /// The marks of a clock in `epoch` at `timing`, never cut.
    fn marks(epoch: u64, timing: u64) -> Marks {
        Marks {
            epoch,
            timing,
            cuts: 0,
        }
    }

    /// The play `action` of the pass at `travel` of the cue `cue` of the clock `song` of the board `plan` of the
    /// session `s1`, in the clock's first epoch.
    fn key(cue: usize, travel: f64, action: usize) -> PlayKey {
        PlayKey {
            session: id("s1"),
            board: id("plan"),
            clock: id("song"),
            epoch: 1,
            cue,
            travel,
            action,
        }
    }

    #[test]
    fn a_placed_play_starts_at_its_instant_and_one_at_the_instant_its_sound_started_is_that_sound()
    {
        let dir = TestDir::new("sound-placed");
        let store = store(&dir);
        let chime = tone(&store, "chime", 0.2);
        let (s1, plan) = (id("s1"), id("plan"));
        let output = Counted::default();
        let mut sounds = Sounds::new(Box::new(output.clone()), SoundSettings::BoardByBoard);
        let start = Instant::now();
        let at = |secs: f64| start + Duration::from_secs_f64(secs);

        // Not allowed: nothing is placed, and the board does not ask, as the cue's frame will.
        assert_eq!(
            sounds.place((key(0, 1.0, 0), marks(1, 1)), &chime, at(1.0), start),
            Placing::Nothing
        );
        assert!(!sounds.asks(&s1, &plan));
        sounds.allow(&s1, &plan);

        assert_eq!(
            sounds.place((key(0, 1.0, 0), marks(1, 1)), &chime, at(1.0), start),
            Placing::Placed
        );
        assert_eq!(
            sounds.place((key(0, 1.0, 0), marks(1, 1)), &chime, at(1.0), at(0.1)),
            Placing::Already
        );
        assert_eq!(output.placed.lock().unwrap()[0].0, at(1.0));
        assert_eq!(output.plays(), 0, "placed, not played at once");
        assert_eq!(
            sounds.next_wake(),
            Some(at(1.0)),
            "it wakes the canvas then"
        );
        assert!(
            sounds.take_placed(&key(0, 1.0, 0)),
            "its frame passes over it"
        );
        assert!(!sounds.tick(at(0.999)));
        assert!(
            !sounds.sounding(&s1, &plan, &chime.id),
            "not before its instant"
        );
        sounds.tick(at(1.0));
        assert!(sounds.sounding(&s1, &plan, &chime.id), "from its instant");
        assert_eq!(
            sounds.next_wake(),
            Some(at(1.2)),
            "its time runs from its instant"
        );
        assert!(sounds.take_placed(&key(0, 1.0, 0)));
        assert!(!sounds.take_placed(&key(0, 1.0, 0)), "once");
        assert!(sounds.tick(at(1.2)));

        // A press plays it at 2, and a clock started by the same press reaches its beat at 2: the same sound.
        sounds.ask(
            (Source::Person, true),
            (&s1, &plan),
            &chime,
            SoundTransport::Play,
            at(2.0),
        );
        assert_eq!(
            sounds.place((key(0, 0.0, 0), marks(1, 2)), &chime, at(2.0), at(2.004)),
            Placing::Same
        );
        assert_eq!(
            output.placed.lock().unwrap().len(),
            1,
            "nothing more placed"
        );
        assert!(
            sounds.take_placed(&key(0, 0.0, 0)),
            "and its frame does not play it"
        );
        // A beat a hair later is another play, which starts it again.
        assert_eq!(
            sounds.place(
                (key(0, 0.001, 0), marks(1, 2)),
                &chime,
                at(2.001),
                at(2.004)
            ),
            Placing::Placed
        );

        // A beat past by more than LATE_START is left to its frame; one past by less is placed.
        assert_eq!(
            sounds.place((key(1, 4.0, 0), marks(1, 2)), &chime, at(4.0), at(4.021)),
            Placing::Left
        );
        assert_eq!(
            sounds.place((key(1, 4.0, 0), marks(1, 2)), &chime, at(4.0), at(4.019)),
            Placing::Placed
        );
        // The engine starts what is placed in the order of the instants, each stopping its sound before it.
        sounds.tick(at(4.0));
        assert_eq!(
            sounds.sounding_on(&s1, &plan),
            std::slice::from_ref(&chime.id)
        );
        assert!(
            output.placed.lock().unwrap()[1].1.stopped(),
            "the play at 2.001 stopped"
        );
    }

    #[test]
    fn a_stop_a_changed_item_a_moved_clock_and_a_removed_board_take_back_what_is_placed() {
        let dir = TestDir::new("sound-taken-back");
        let store = store(&dir);
        let chime = tone(&store, "chime", 0.2);
        let (s1, plan) = (id("s1"), id("plan"));
        let output = Counted::default();
        let mut sounds = Sounds::new(Box::new(output.clone()), SoundSettings::Allowed);
        let start = Instant::now();
        let at = |secs: f64| start + Duration::from_secs_f64(secs);
        let handle = |at: usize| output.placed.lock().unwrap()[at].1.clone();

        // A stop of the sound takes back what is placed of it, though it does not play.
        sounds.place((key(0, 1.0, 0), marks(1, 1)), &chime, at(1.0), start);
        let asked = sounds.ask(
            (Source::Person, true),
            (&s1, &plan),
            &chime,
            SoundTransport::Stop,
            start,
        );
        assert_eq!(asked, Asked::Stopped);
        assert!(handle(0).stopped());
        assert!(
            !sounds.take_placed(&key(0, 1.0, 0)),
            "its frame plays it, as it runs"
        );

        // A new volume reaches a placed play; a new tone takes it back.
        sounds.place((key(0, 2.0, 0), marks(1, 1)), &chime, at(2.0), start);
        let mut quiet = json!({"kind": "sound", "tone": {"shape": "sine", "hz": 440, "secs": 0.2}});
        quiet["volume"] = json!(0.5);
        sounds.keep_board(&s1, &plan, &[held(&store, "chime", quiet)], start);
        assert!(!handle(1).stopped());
        assert!((handle(1).gain() - 0.5).abs() < f32::EPSILON);
        let other = tone(&store, "chime", 0.3);
        sounds.keep_board(&s1, &plan, std::slice::from_ref(&other), start);
        assert!(handle(1).stopped());

        // A clock's new timing takes back what has not started by then, and keeps what has.
        sounds.place((key(0, 3.0, 0), marks(1, 1)), &chime, at(3.0), start);
        sounds.place((key(0, 4.0, 0), marks(1, 1)), &chime, at(4.0), start);
        sounds.settle((&s1, &plan), |_| Some(marks(1, 1)), at(3.5));
        assert!(
            !handle(2).stopped() && !handle(3).stopped(),
            "the same timing"
        );
        sounds.settle((&s1, &plan), |_| Some(marks(1, 2)), at(3.5));
        assert!(!handle(2).stopped(), "started by then");
        assert!(handle(3).stopped(), "taken back");
        // A new epoch forgets the passes of the one before, started or not.
        sounds.tick(at(3.5));
        sounds.settle((&s1, &plan), |_| Some(marks(2, 3)), at(3.6));
        assert!(!sounds.take_placed(&key(0, 3.0, 0)));

        // A clock the board declares no more takes back all of its, and a removed board all of its.
        sounds.place((key(0, 5.0, 0), marks(1, 4)), &chime, at(5.0), at(4.0));
        sounds.settle((&s1, &plan), |_| None, at(4.0));
        assert!(handle(4).stopped());
        sounds.place((key(0, 6.0, 0), marks(1, 4)), &chime, at(6.0), at(4.0));
        sounds.forget_board(&s1, &plan, at(4.0));
        assert!(handle(5).stopped());
        assert!(sounds.placed.is_empty() && sounds.started.is_empty());
    }

    #[test]
    fn a_silent_output_records_each_play_with_its_instant() {
        let dir = TestDir::new("sound-silent-record");
        let store = store(&dir);
        let chime = tone(&store, "chime", 0.2);
        let (s1, plan) = (id("s1"), id("plan"));
        let silent = Silent::default();
        let mut sounds = Sounds::new(Box::new(silent.clone()), SoundSettings::Allowed);
        let start = Instant::now();
        let at = |secs: f64| start + Duration::from_secs_f64(secs);

        sounds.ask(
            (Source::Person, true),
            (&s1, &plan),
            &chime,
            SoundTransport::Play,
            start,
        );
        sounds.place((key(0, 1.0, 0), marks(1, 1)), &chime, at(0.5), start);
        let heard = silent.heard();
        assert_eq!(heard.len(), 2);
        assert!(!heard[0].placed && heard[0].at >= start);
        assert!(heard[1].placed);
        assert_eq!(heard[1].at, at(0.5), "exactly the instant placed");
        assert_eq!(heard[1].what.to_string(), "a sine of 440 Hz for 0.2 s");
        // Its time runs from its instant, silent as it is.
        sounds.tick(at(0.5));
        assert_eq!(sounds.next_wake(), Some(at(0.7)));
    }

    /// A source of one channel at 48 kHz that gives 0.5 for `frames` samples.
    struct Halves(usize);

    impl Iterator for Halves {
        type Item = rodio::Sample;

        fn next(&mut self) -> Option<rodio::Sample> {
            self.0 = self.0.checked_sub(1)?;
            Some(0.5)
        }
    }

    impl rodio::Source for Halves {
        fn current_span_len(&self) -> Option<usize> {
            None
        }

        fn channels(&self) -> rodio::ChannelCount {
            NonZero::<u16>::MIN
        }

        fn sample_rate(&self) -> rodio::SampleRate {
            NonZero::new(48_000).unwrap()
        }

        fn total_duration(&self) -> Option<Duration> {
            None
        }
    }

    /// A timeline of one channel at 48 kHz, which reads the time from the clock it gives back, and the sender of what
    /// is placed on it, and its count of the sounds it dropped.
    fn timeline() -> (
        Timeline,
        Arc<Mutex<Instant>>,
        mpsc::Sender<Cued>,
        Arc<AtomicU64>,
    ) {
        timeline_at(48_000)
    }

    /// A timeline of one channel at `rate` frames a second, as [`timeline`] gives it.
    fn timeline_at(
        rate: u32,
    ) -> (
        Timeline,
        Arc<Mutex<Instant>>,
        mpsc::Sender<Cued>,
        Arc<AtomicU64>,
    ) {
        let now = Arc::new(Mutex::new(Instant::now()));
        let clock: ReadClock = {
            let now = Arc::clone(&now);
            Arc::new(move || *now.lock().unwrap())
        };
        let (cue, cued) = mpsc::channel();
        let late = Arc::new(AtomicU64::new(0));
        let (spend, _) = mpsc::sync_channel(1);
        let line = Timeline::new(
            (NonZero::<u16>::MIN, NonZero::new(rate).unwrap()),
            cued,
            clock,
            (Arc::clone(&late), Arc::default()),
            spend,
        );
        (line, now, cue, late)
    }

    /// A sound of `frames` halves placed at `placed` for the instant `at`, with its handle.
    fn halves_placed(frames: usize, at: Instant, placed: Instant) -> (Cued, Handle) {
        let handle = Handle::new(1.0, None);
        let cued = Cued {
            source: rodio::source::UniformSourceIterator::new(
                Stoppable::new(Box::new(Halves(frames)), handle.clone(), None),
                NonZero::<u16>::MIN,
                NonZero::new(48_000).unwrap(),
            ),
            handle: handle.clone(),
            placement: Placement {
                at,
                placed,
                replaces: None,
            },
        };
        (cued, handle)
    }

    /// A sound of `frames` halves placed in time for the instant `at`, with its handle.
    fn halves(frames: usize, at: Instant) -> (Cued, Handle) {
        halves_placed(frames, at, at)
    }

    /// The samples of `requests` requests of `frames` frames each, the device asking for each `every` seconds after
    /// the one before, from `from` on, as the clock `now` says.
    fn pull(
        timeline: &mut Timeline,
        now: &Mutex<Instant>,
        (from, every): (Instant, f64),
        (requests, frames): (usize, usize),
    ) -> Vec<f32> {
        let mut samples = Vec::with_capacity(requests * frames);
        for request in 0..requests {
            #[allow(clippy::cast_precision_loss)]
            let at = from + Duration::from_secs_f64(every * request as f64);
            *now.lock().unwrap() = at;
            samples.extend(timeline.by_ref().take(frames));
        }
        samples
    }

    #[test]
    fn a_placed_sound_starts_at_the_sample_of_its_instant_and_one_whose_sample_is_computed_at_the_next_request()
     {
        let (mut line, now, cue, late) = timeline();
        let origin = *now.lock().unwrap();
        let at = |secs: f64| origin + Duration::from_secs_f64(secs);
        // A device that asks for 480 frames each 10 ms: frame n is asked for at n / 48,000 seconds.
        let (one, _) = halves(100, at(0.1));
        let (two, _) = halves(100, at(0.123_456));
        cue.send(one).unwrap();
        cue.send(two).unwrap();
        let samples = pull(&mut line, &now, (origin, 0.01), (30, 480));
        let first = samples.iter().position(|sample| *sample > 0.0).unwrap();
        assert_eq!(first, 4800, "at 0.1 s");
        let second = samples[4900..]
            .iter()
            .position(|sample| *sample > 0.0)
            .unwrap()
            + 4900;
        assert_eq!(second, 5926, "at 0.123456 s, 5925.888 samples, rounded");
        assert_eq!(samples[4800..4900], [0.5; 100]);
        assert_eq!(line.held(), (0, 0), "both ended");

        // One placed at 0.3 s, 19 ms after its instant, whose sample the request at 0.29 s computed already: it is
        // not dropped, and starts at the first frame of the next request, at 0.3 s.
        let (soon, soon_handle) = halves_placed(10, at(0.281), at(0.3));
        cue.send(soon).unwrap();
        let samples = pull(&mut line, &now, (at(0.3), 0.01), (2, 480));
        assert_eq!(samples[..10], [0.5; 10]);
        assert!(samples[10..].iter().all(|sample| *sample == 0.0));
        assert_eq!(late.load(Ordering::Relaxed), 0);
        assert!(!soon_handle.stopped());

        // A sound taken back before its sample never starts.
        let (taken, taken_handle) = halves(10, at(0.335));
        cue.send(taken).unwrap();
        assert!(taken_handle.take_back());
        let samples = pull(&mut line, &now, (at(0.32), 0.01), (2, 480));
        assert!(samples.iter().all(|sample| *sample == 0.0));
    }

    #[test]
    fn a_sound_placed_before_the_device_opened_starts_as_it_opens() {
        let (mut line, now, cue, late) = timeline();
        let origin = *now.lock().unwrap();
        // Placed 30 ms before the device's first request, as a beat placed while the device opens.
        let (early, _) = halves(10, origin.checked_sub(Duration::from_millis(30)).unwrap());
        cue.send(early).unwrap();
        let samples = pull(&mut line, &now, (origin, 0.01), (1, 480));
        assert_eq!(samples[..10], [0.5; 10]);
        assert_eq!(late.load(Ordering::Relaxed), 0);
    }

    /// The next of a sequence of numbers from 0 to 1 that `seed` holds, the same each run.
    fn next_fraction(seed: &mut u64) -> f64 {
        *seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        #[allow(clippy::cast_precision_loss)]
        let fraction = (*seed >> 11) as f64 / (1u64 << 53) as f64;
        fraction
    }

    /// How far from the true instant of the first frame of each request the line puts it, at most, in seconds, over
    /// the last half of a minute of requests of 1,024 frames from a device whose clock runs `drift` fast, asked for up
    /// to 0.3 ms late each, and once, at the 2,000th, `once` seconds late; the true instant being when it is asked for
    /// at the least.
    fn line_error(drift: f64, once: f64) -> f64 {
        let mut line = Line::new(48_000);
        let origin = Instant::now();
        let mut seed = 7;
        let mut worst: f64 = 0.0;
        for request in 0..2_800u64 {
            let frame = request * 1024;
            #[allow(clippy::cast_precision_loss)]
            let truth = frame as f64 / (48_000.0 * (1.0 + drift));
            let mut asked = truth + 0.0003 * next_fraction(&mut seed);
            if request == 2_000 {
                asked += once;
            }
            line.observe(frame, origin + Duration::from_secs_f64(asked));
            if truth > 30.0 {
                #[allow(clippy::cast_precision_loss)]
                let next = (frame + 1024) as f64 / (48_000.0 * (1.0 + drift));
                let given = Line::secs_of(origin, line.instant_of(frame + 1024).unwrap());
                // Its requests come 0.15 ms late on average, a constant the line keeps.
                worst = worst.max((given - next - 0.000_15).abs());
            }
        }
        worst
    }

    #[test]
    fn the_line_follows_a_slow_drift_of_the_devices_clock_and_not_one_late_request() {
        for drift in [0.0, 1e-4, -1e-4, 5e-4] {
            let error = line_error(drift, 0.0);
            assert!(error < 0.000_1, "drift {drift}: {:.4} ms", error * 1000.0);
        }
        // One request 20 ms late moves the line by less than a tenth of a millisecond.
        let error = line_error(1e-4, 0.020);
        assert!(error < 0.000_1, "{:.4} ms", error * 1000.0);
    }

    #[test]
    fn a_placed_play_reaches_the_timeline_of_the_device_it_opens() {
        let (opener, opens, _, saw, _) = fake(false);
        let timeline = Arc::clone(&opener.timeline);
        let no_file: ReadFile = Arc::new(|hash: &str| Err(format!("no file `{hash}`")));
        let mut device = Device::with_opener(no_file, Arc::new(opener), None);
        let far = Instant::now() + Duration::from_secs(3600);

        device.place(
            click(),
            Handle::new(1.0, Some(far + Duration::from_secs(1))),
            Placement {
                at: far,
                placed: Instant::now(),
                replaces: None,
            },
        );
        // A play at once goes beside the timeline, as before.
        device.play(click(), Handle::new(0.5, Some(far)), Instant::now());
        assert_eq!(next_seen(&saw), Seen::Added(0.5));
        assert_eq!(opens.load(Ordering::Relaxed), 1);
        let mut held = timeline
            .lock()
            .unwrap()
            .take()
            .expect("the device has a timeline");
        // The timeline takes it as it looks at the clock, and holds it until its instant.
        let samples: Vec<f32> = held.by_ref().take(64).collect();
        assert!(samples.iter().all(|sample| *sample == 0.0));
        assert_eq!(held.held(), (1, 0));
        assert_eq!(device.dropped_late(), 0);
        device.close();
        assert_eq!(next_seen(&saw), Seen::Closed);
    }

    #[test]
    fn a_click_rises_in_half_a_millisecond_to_its_peak_and_does_not_fade_out() {
        let click: Tone = serde_json::from_value(json!({"shape": "click"})).unwrap();
        let source = ToneSource::new(&click, 1.0, false);
        assert_eq!(source.fade, 24, "half a millisecond at 48 kHz");
        let samples: Vec<f32> = source.collect();
        let (at, peak) =
            samples
                .iter()
                .enumerate()
                .fold((0, 0.0f32), |(at, peak), (here, sample)| {
                    if sample.abs() > peak {
                        (here, sample.abs())
                    } else {
                        (at, peak)
                    }
                });
        assert!((0.44..=0.46).contains(&peak), "its peak: {peak}");
        assert!(at < 48, "its peak within a millisecond: sample {at}");
        #[allow(clippy::cast_precision_loss)]
        for (here, sample) in samples[..24].iter().enumerate() {
            assert!(sample.abs() <= 0.5 * here as f32 / 24.0 + 1e-6, "{here}");
        }
        // No fade at its end: its last samples are its decay alone, e to the -5 of its peak's scale.
        let last = samples[samples.len() - 24..]
            .iter()
            .fold(0.0f32, |most, sample| most.max(sample.abs()));
        assert!(last > 0.5 * 0.006, "{last}");
    }

    #[test]
    fn a_play_placed_in_time_is_never_dropped_whatever_the_offset_of_the_devices_request() {
        // A device that asks for 2,048 frames every 42.67 ms, as rodio's default output asks the owner's: a play
        // placed at once, as Space starts a clock whose first beat is at its own instant, while the device's request
        // has computed that sample already, at each offset within the request.
        let period = Duration::from_secs_f64(2048.0 / 48_000.0);
        for eighth in 0..8u32 {
            let (mut line, now, cue, late) = timeline();
            let origin = *now.lock().unwrap();
            let request = |k: u32| origin + period * k;
            pull(&mut line, &now, (origin, period.as_secs_f64()), (10, 2048));
            let placed = request(9) + period * eighth / 8;
            let (space, handle) = halves(10, placed);
            cue.send(space).unwrap();
            let samples = pull(
                &mut line,
                &now,
                (request(10), period.as_secs_f64()),
                (2, 2048),
            );
            let sounding: Vec<usize> = samples
                .iter()
                .enumerate()
                .filter(|(_, sample)| **sample > 0.0)
                .map(|(at, _)| at)
                .collect();
            assert_eq!(
                sounding,
                (0..10).collect::<Vec<_>>(),
                "at {eighth}/8 of the request: at the first frame of the next"
            );
            assert_eq!(late.load(Ordering::Relaxed), 0);
            assert!(!handle.stopped());
        }
        // One placed 15 ms after its instant, as a beat the canvas reached a frame late, sounds too.
        let (mut line, now, cue, late) = timeline();
        let origin = *now.lock().unwrap();
        pull(&mut line, &now, (origin, 0.01), (10, 480));
        let at = origin + Duration::from_millis(85);
        let (beat, _) = halves_placed(10, at, at + Duration::from_millis(15));
        cue.send(beat).unwrap();
        let samples = pull(
            &mut line,
            &now,
            (origin + Duration::from_millis(100), 0.01),
            (1, 480),
        );
        assert_eq!(samples[..10], [0.5; 10]);
        assert_eq!(late.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn plays_due_while_the_device_opens_leave_those_of_the_newest_instant() {
        let (mut line, now, cue, late) = timeline();
        let origin = *now.lock().unwrap();
        let before = |ms: u64| origin.checked_sub(Duration::from_millis(ms)).unwrap();
        // Three beats came due while the device opened, the last of them with two plays, as an accent and a tick.
        let mut handles = Vec::new();
        for ms in [60, 40, 20, 20] {
            let (cued, handle) = halves(10, before(ms));
            cue.send(cued).unwrap();
            handles.push(handle);
        }
        let samples = pull(&mut line, &now, (origin, 0.01), (1, 480));
        assert_eq!(
            samples[..10],
            [1.0; 10],
            "the newest instant's two, at once"
        );
        assert_eq!(samples[10], 0.0);
        assert_eq!(
            late.load(Ordering::Relaxed),
            2,
            "the older two dropped, and counted"
        );
        assert!(handles[0].stopped() && handles[1].stopped());
        assert!(!handles[2].stopped() && !handles[3].stopped());
    }

    #[test]
    fn a_placed_play_ends_the_sound_of_its_item_before_it_at_its_own_sample() {
        let (mut line, now, cue, _) = timeline();
        let origin = *now.lock().unwrap();
        let at = |frames: u32| origin + Duration::from_secs_f64(f64::from(frames) / 48_000.0);
        let (first, first_handle) = halves(1000, at(100));
        let (mut second, _) = halves(1000, at(400));
        second.placement.replaces = Some(first_handle.clone());
        cue.send(first).unwrap();
        cue.send(second).unwrap();
        let samples = pull(&mut line, &now, (origin, 0.01), (3, 480));
        assert_eq!(samples[99], 0.0);
        assert_eq!(samples[100..400], [0.5; 300]);
        assert_eq!(samples[400..1400], [0.5; 1000], "never the two together");
        assert!(first_handle.stopped());
    }

    #[test]
    fn the_timeline_reserves_its_queues_and_hands_back_what_it_is_done_with() {
        let (cue, cued) = mpsc::channel();
        let (spend, spent) = mpsc::sync_channel(MAX_PLACED + MAX_SOUNDS);
        let now = Instant::now();
        let mut line = Timeline::new(
            (NonZero::<u16>::MIN, NonZero::new(48_000).unwrap()),
            cued,
            Arc::new(move || now),
            (Arc::default(), Arc::default()),
            spend,
        );
        assert!(
            line.waiting.capacity() >= MAX_PLACED && line.next_request.capacity() >= MAX_PLACED
        );
        assert!(line.playing.capacity() >= MAX_SOUNDS);
        // One that plays and ends, and one taken back before its sample: both come back to be dropped off the
        // device's own thread, which may free a file's bytes.
        let (ends, _) = halves(10, now);
        let (taken, taken_handle) = halves(10, now + Duration::from_secs(1));
        cue.send(ends).unwrap();
        cue.send(taken).unwrap();
        let samples: Vec<f32> = line.by_ref().take(64).collect();
        assert_eq!(samples[..10], [0.5; 10]);
        assert_eq!(spent.try_iter().count(), 1, "the one that ended");
        assert_eq!(line.held(), (1, 0));
        // The one taken back goes at the device's next request, not at its instant.
        assert!(taken_handle.take_back());
        line.by_ref().take(16).for_each(drop);
        assert_eq!(spent.try_iter().count(), 0, "within the request");
        let next = now + Duration::from_millis(10);
        line.clock = Arc::new(move || next);
        line.by_ref().take(16).for_each(drop);
        assert_eq!(spent.try_iter().count(), 1, "the one taken back");
        assert_eq!(line.held(), (0, 0));
    }

    /// How far from the true instant of each request's first frame the line puts it, at most, from a second on, over a
    /// minute of requests of `period` frames from a device whose clock runs `drift` fast, whose first two requests come
    /// at once, to fill its buffer, and then one each period, each up to 0.3 ms late; the true instant being when it
    /// is asked for at the least.
    fn prefill_error(period: u64, drift: f64) -> f64 {
        let mut line = Line::new(48_000);
        let origin = Instant::now();
        let rate = 48_000.0 * (1.0 + drift);
        #[allow(clippy::cast_precision_loss)]
        let ahead = period as f64 / rate;
        let truth = |frame: u64| {
            #[allow(clippy::cast_precision_loss)]
            let at = frame as f64 / rate;
            (at - ahead).max(0.0)
        };
        let mut seed = 11;
        let mut worst: f64 = 0.0;
        for request in 0.. {
            let frame = request * period;
            let asked = truth(frame) + 0.0003 * next_fraction(&mut seed);
            line.observe(frame, origin + Duration::from_secs_f64(asked));
            if truth(frame) >= 1.0 {
                let given = Line::secs_of(origin, line.instant_of(frame + period).unwrap());
                worst = worst.max((given - truth(frame + period)).abs());
            }
            if truth(frame) > 60.0 {
                break;
            }
        }
        worst
    }

    #[test]
    fn the_line_takes_the_devices_first_requests_in_at_once_and_follows_a_rate_a_tenth_of_a_percent_off()
     {
        for period in [1024, 2048] {
            for drift in [1e-3, -1e-3] {
                let error = prefill_error(period, drift);
                eprintln!(
                    "requests of {period} frames, a clock {drift:+} off: the line within {:.3} ms from 1 s on",
                    error * 1000.0
                );
                assert!(
                    error < 0.001,
                    "{period} frames, drift {drift}: {:.3} ms",
                    error * 1000.0
                );
            }
        }
    }

    /// The seconds of a request of 2,048 frames at 48 kHz, as rodio's default output asks the owner's device.
    const PERIOD: f64 = 2048.0 / 48_000.0;

    /// The instant `secs` seconds after `origin`.
    fn after(origin: Instant, secs: f64) -> Instant {
        origin + Duration::from_secs_f64(secs)
    }

    #[test]
    fn a_pause_shorter_than_a_quarter_request_within_a_request_is_not_taken_for_a_request() {
        let (mut line, now, _, _) = timeline();
        let origin = *now.lock().unwrap();
        pull(&mut line, &now, (origin, PERIOD), (20, 2048));
        // Request 20, its thread paused for 10 ms half way, less than a quarter of the request, 10.67 ms.
        *now.lock().unwrap() = after(origin, 20.0 * PERIOD);
        line.by_ref().take(1024).for_each(drop);
        *now.lock().unwrap() = after(origin, 20.0 * PERIOD + 0.010);
        line.by_ref().take(1024).for_each(drop);
        assert_eq!(line.line.frame, 20 * 2048, "the pause is no request");
        assert_eq!(line.request, (20 * 2048, 2048));
        // The next request is one.
        pull(
            &mut line,
            &now,
            (after(origin, 21.0 * PERIOD), PERIOD),
            (1, 2048),
        );
        assert_eq!(line.line.frame, 21 * 2048);
        assert_eq!(line.request, (21 * 2048, 2048));
    }

    #[test]
    fn a_stray_early_look_in_mid_run_moves_the_line_no_more_than_its_smoothing_and_plays_land_on_their_frames()
     {
        let (mut line, now, cue, _) = timeline();
        let (tell, told) = mpsc::sync_channel(MOST_MOVES);
        line = line.telling(tell);
        let origin = *now.lock().unwrap();
        pull(&mut line, &now, (origin, PERIOD), (20, 2048));
        let before = line.line.instant_of(30 * 2048).unwrap();
        // Request 20, its thread paused for 12 ms, more than a quarter of the request, with 1,904 frames of it
        // computed: the look after the pause is taken for a request 27.7 ms before the line.
        *now.lock().unwrap() = after(origin, 20.0 * PERIOD);
        line.by_ref().take(1904).for_each(drop);
        *now.lock().unwrap() = after(origin, 20.0 * PERIOD + 0.012);
        line.by_ref().take(144).for_each(drop);
        assert!(
            line.line.holds(20 * 2048 + 1904),
            "taken for a request, and held"
        );
        assert_eq!(
            line.line.frame,
            20 * 2048,
            "the line stays at the request before"
        );
        assert_eq!(
            line.request,
            (20 * 2048, 2048),
            "a held look starts no request"
        );
        assert_eq!(
            line.published.given.load(Ordering::Acquire),
            21 * 2048,
            "the frames given to the end of the request, as the line tells it"
        );
        // A play placed after it, for frame 25 * 2048 + 1000.
        let frame = 25 * 2048 + 1000;
        #[allow(clippy::cast_precision_loss)]
        let (play, _) = halves(10, after(origin, frame as f64 / 48_000.0));
        cue.send(play).unwrap();
        let samples = pull(
            &mut line,
            &now,
            (after(origin, 21.0 * PERIOD), PERIOD),
            (6, 2048),
        );
        let moved = Line::secs_of(before, line.line.instant_of(30 * 2048).unwrap()).abs();
        assert!(moved < 0.000_1, "the line moved {:.4} ms", moved * 1000.0);
        let first = samples.iter().position(|sample| *sample > 0.0).unwrap();
        assert_eq!(
            first,
            usize::try_from(frame - 21 * 2048).unwrap(),
            "on its frame"
        );
        let told: Vec<Moved> = told.try_iter().collect();
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(
            (told[0].kind, told[0].frame, told[0].after),
            (MoveKind::Stray, 20 * 2048 + 1904, 1904)
        );
        assert!((told[0].secs + 0.027_667).abs() < 0.000_01, "{told:?}");
    }

    #[test]
    fn two_pauses_within_one_request_do_not_confirm_each_other() {
        let (mut line, now, _, _) = timeline();
        let (tell, told) = mpsc::sync_channel(MOST_MOVES);
        line = line.telling(tell);
        let origin = *now.lock().unwrap();
        pull(&mut line, &now, (origin, PERIOD), (20, 2048));
        let before = line.line.instant_of(30 * 2048).unwrap();
        // Request 20: paused 11.5 ms after 1,000 frames (more than a quarter request, 10.67 ms: taken, 9.5 ms early,
        // held), and again 6 ms after 1,800 (more than a quarter of the 1,008 frames a held "request" would give,
        // 5.25 ms: taken were it one, early).
        *now.lock().unwrap() = after(origin, 20.0 * PERIOD);
        line.by_ref().take(1000).for_each(drop);
        *now.lock().unwrap() = after(origin, 20.0 * PERIOD + 0.0115);
        line.by_ref().take(800).for_each(drop);
        *now.lock().unwrap() = after(origin, 20.0 * PERIOD + 0.0175);
        line.by_ref().take(248).for_each(drop);
        pull(
            &mut line,
            &now,
            (after(origin, 21.0 * PERIOD), PERIOD),
            (2, 2048),
        );
        let moved = Line::secs_of(before, line.line.instant_of(30 * 2048).unwrap()).abs();
        let told: Vec<Moved> = told.try_iter().collect();
        assert!(
            moved < 0.000_1,
            "the line moved {:.3} ms: {told:?}",
            moved * 1000.0
        );
        assert!(
            told.iter().all(|moved| moved.kind == MoveKind::Stray),
            "{told:?}"
        );
    }

    /// A line of a device whose requests of 2,048 frames came on its clock, 48 kHz, `requests` of them, from a second
    /// after `origin` on, and the instant the device asks for `frame` at, `shift` seconds off that clock.
    fn steady(origin: Instant, requests: u64) -> (Line, impl Fn(u64, f64) -> Instant) {
        #[allow(clippy::cast_precision_loss)]
        let asks =
            move |frame: u64, shift: f64| after(origin, 1.0 + frame as f64 / 48_000.0 + shift);
        let mut line = Line::new(48_000);
        for request in 0..requests {
            assert_eq!(
                line.observe(request * 2048, asks(request * 2048, 0.0)),
                None
            );
        }
        (line, asks)
    }

    #[test]
    fn an_earlier_step_of_the_devices_requests_is_held_and_followed_one_request_later() {
        let (mut line, asks) = steady(Instant::now(), 40);
        let before = line.instant_of(42 * 2048).unwrap();
        // From request 40 on, the device asks 5 ms earlier.
        assert_eq!(
            line.observe(40 * 2048, asks(40 * 2048, -0.005)),
            None,
            "held"
        );
        assert_eq!(
            line.instant_of(42 * 2048),
            Some(before),
            "the line stays as it is"
        );
        let moved = line.observe(41 * 2048, asks(41 * 2048, -0.005)).unwrap();
        assert_eq!(
            (moved.kind, moved.frame, moved.after),
            (MoveKind::Confirmed, 41 * 2048, 2048)
        );
        let off = Line::secs_of(asks(42 * 2048, -0.005), line.instant_of(42 * 2048).unwrap());
        assert!(off.abs() < 0.000_001, "{:.4} ms", off * 1000.0);
    }

    #[test]
    fn a_later_step_of_the_devices_requests_is_followed_within_the_span_and_a_request() {
        let (mut line, asks) = steady(Instant::now(), 200);
        // From request 200 on, the device asks 30 ms later, a gap it does not make up.
        let late = |frame: u64| asks(frame, 0.030);
        let by = late(200 * 2048) + Duration::from_secs_f64(STEP_SPAN + PERIOD);
        let mut steps = Vec::new();
        let mut worst_after: f64 = 0.0;
        for request in 200..300 {
            let frame = request * 2048;
            steps.extend(line.observe(frame, late(frame)));
            let off = Line::secs_of(late(frame + 2048), line.instant_of(frame + 2048).unwrap());
            if late(frame) >= by {
                worst_after = worst_after.max(off.abs());
            }
        }
        assert_eq!(steps.len(), 1, "{steps:?}");
        assert_eq!(steps[0].kind, MoveKind::LateStep);
        let stepped = asks(steps[0].frame, 0.030);
        assert!(
            stepped <= by,
            "{:?} after the gap",
            stepped - late(200 * 2048)
        );
        assert!(
            worst_after < MOST_EARLY,
            "the line within {:.3} ms of the requests after it",
            worst_after * 1000.0
        );
    }

    #[test]
    fn as_the_device_opens_an_early_request_anchors_the_line_at_once_as_before() {
        let origin = Instant::now();
        // A buffer of three periods filled back to back, a tenth of a millisecond apart, then a request a period on.
        let mut line = Line::new(48_000);
        assert_eq!(line.observe(0, origin), None);
        for (request, gap) in [(1, 0.000_1), (2, 0.000_2)] {
            let moved = line.observe(request * 2048, after(origin, gap)).unwrap();
            assert_eq!(moved.kind, MoveKind::Opening);
            assert_eq!(
                line.instant_of(request * 2048),
                Some(after(origin, gap)),
                "at once"
            );
        }
        assert_eq!(
            line.observe(3 * 2048, after(origin, 0.000_2 + PERIOD)),
            None
        );
        let off = Line::secs_of(
            after(origin, 0.000_2 + 2.0 * PERIOD),
            line.instant_of(4 * 2048).unwrap(),
        );
        assert!(off.abs() < 0.000_001, "{:.4} ms", off * 1000.0);
    }

    #[test]
    fn a_second_early_look_off_the_line_through_the_held_one_confirms_nothing() {
        let (mut line, asks) = steady(Instant::now(), 40);
        let before = line.instant_of(42 * 2048).unwrap();
        // Request 39, its thread paused for 12 ms after 1,000 frames and again after 1,800: two looks taken for
        // requests, 8.8 ms and then 13.5 ms before the line, the second 4.7 ms before the line through the first.
        let first = 39 * 2048 + 1000;
        assert_eq!(line.observe(first, asks(39 * 2048, 0.012)), None, "held");
        let second = line.observe(39 * 2048 + 1800, asks(39 * 2048, 0.024));
        assert_eq!(
            second.map(|moved| (moved.kind, moved.frame)),
            Some((MoveKind::Stray, first)),
            "{second:?}"
        );
        assert!(line.holds(39 * 2048 + 1800), "held in its place");
        let third = line.observe(40 * 2048, asks(40 * 2048, 0.0));
        assert_eq!(
            third.map(|moved| (moved.kind, moved.frame)),
            Some((MoveKind::Stray, 39 * 2048 + 1800)),
            "{third:?}"
        );
        let moved = Line::secs_of(before, line.instant_of(42 * 2048).unwrap()).abs();
        assert!(moved < 0.000_01, "the line moved {:.4} ms", moved * 1000.0);
    }

    #[test]
    fn after_the_opening_a_request_a_little_early_anchors_the_line_at_once() {
        let (mut line, asks) = steady(Instant::now(), 40);
        // Request 40 comes 3 ms early, less than a stray look would: the line is anchored on it, and nothing is told.
        assert_eq!(line.observe(40 * 2048, asks(40 * 2048, -0.003)), None);
        assert!(!line.holds(40 * 2048));
        let off = Line::secs_of(asks(41 * 2048, -0.003), line.instant_of(41 * 2048).unwrap());
        assert!(off.abs() < 0.000_001, "{:.4} ms", off * 1000.0);
        // A held look and a request a little early after it: the held one was a stray, and the request anchors.
        let held = 40 * 2048 + 1500;
        assert_eq!(line.observe(held, asks(40 * 2048, -0.003)), None);
        assert!(line.holds(held));
        let moved = line.observe(41 * 2048, asks(41 * 2048, -0.005)).unwrap();
        assert_eq!((moved.kind, moved.frame), (MoveKind::Stray, held));
        let off = Line::secs_of(asks(42 * 2048, -0.005), line.instant_of(42 * 2048).unwrap());
        assert!(off.abs() < 0.000_001, "{:.4} ms", off * 1000.0);
    }

    /// How far the line of a device at 44.1 kHz, its requests of 2,048 frames up to 0.3 ms late, puts the next request
    /// from 2 s on, at most, in seconds, and how far its rate is off at the end, as a fraction, over 300 requests of
    /// which those from the count `from` to before `to` come `late` seconds later; with what moved the line.
    fn early_lateness_error((from, to, late): (u64, u64, f64)) -> (f64, f64, Vec<MoveKind>) {
        let origin = Instant::now();
        let period = 2048.0 / 44_100.0;
        #[allow(clippy::cast_precision_loss)]
        let truth = |request: u64| {
            request as f64 * period
                + if (from..to).contains(&request) {
                    late
                } else {
                    0.0
                }
        };
        let mut line = Line::new(44_100);
        let mut seed = 5;
        let mut moves = Vec::new();
        let mut worst: f64 = 0.0;
        for request in 0..300u64 {
            let asked = truth(request) + 0.0003 * next_fraction(&mut seed);
            moves.extend(
                line.observe(request * 2048, after(origin, asked))
                    .map(|moved| moved.kind),
            );
            if truth(request) >= 2.0 {
                let given = Line::secs_of(origin, line.instant_of((request + 1) * 2048).unwrap());
                // Its requests come 0.15 ms late on average, a constant the line keeps.
                worst = worst.max((given - truth(request + 1) - 0.000_15).abs());
            }
        }
        (worst, (line.per_frame / line.nominal - 1.0).abs(), moves)
    }

    #[test]
    fn a_gap_or_a_few_late_requests_in_the_devices_first_second_leave_no_rate_bent() {
        // From its tenth request on, the device asks 30 ms later, as after an underrun: the line steps later within
        // the span; or its requests 5 to 8 come 20 ms late, as its thread is woken late, and the next come early on
        // the line those bent: the second of them confirms the first. Either way, the rate is found again.
        for (name, lateness, moved) in [
            ("a gap", (10, u64::MAX, 0.030), MoveKind::LateStep),
            ("four late requests", (5, 9, 0.020), MoveKind::Confirmed),
        ] {
            let (worst, bent, moves) = early_lateness_error(lateness);
            eprintln!(
                "after {name} in the first second: the line within {:.3} ms from 2 s on, its rate {:.4} % off",
                worst * 1000.0,
                bent * 100.0
            );
            assert_eq!(moves, [moved], "{name}");
            assert!(worst < 0.000_2, "{name}: {:.3} ms", worst * 1000.0);
            assert!(bent < 0.000_1, "{name}: {:.4} %", bent * 100.0);
        }
    }

    /// How far the line of a timeline at 44.1 kHz strays from the device's true requests of 2,048 frames, over a
    /// minute: the share of requests, from 3 s on, for whose next the line is more than 4 ms off, and the most it is
    /// off, in seconds. The device fills two periods back to back as it opens, then asks for one a period after the
    /// one before, its thread woken at the instant `wake` gives for the ideal instant and the request's count, from
    /// the numbers of `seed`, and never before it finished the request before; it computes each in 4 ms, looking at
    /// the clock every [`LOOK_EVERY`] frames as it goes.
    fn jitter_error(wake: impl Fn(f64, u64, &mut u64) -> f64, mut seed: u64) -> (f64, f64) {
        const FRAMES: usize = 2048;
        const COMPUTE: f64 = 0.004;
        let (mut line, now, _, _) = timeline_at(44_100);
        let origin = *now.lock().unwrap();
        #[allow(clippy::cast_precision_loss)]
        let period = FRAMES as f64 / 44_100.0;
        let compute = |line: &mut Timeline, from: f64| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
            for look in (0..FRAMES).step_by(LOOK_EVERY as usize) {
                *now.lock().unwrap() = after(origin, from + COMPUTE * look as f64 / FRAMES as f64);
                line.by_ref().take(LOOK_EVERY as usize).for_each(drop);
            }
            from + COMPUTE
        };
        let mut end = compute(&mut line, 0.0);
        end = compute(&mut line, end);
        let start = end;
        let (mut off, mut worst, mut counted) = (0u32, 0.0f64, 0u32);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let requests = (60.0 / period) as u64;
        for request in 2..requests {
            #[allow(clippy::cast_precision_loss)]
            let ideal = start + (request - 1) as f64 * period;
            let woken = wake(ideal, request, &mut seed).max(end);
            end = compute(&mut line, woken);
            #[allow(clippy::cast_precision_loss)]
            let next = start + request as f64 * period;
            let given = Line::secs_of(origin, line.line.instant_of((request + 1) * 2048).unwrap());
            if ideal > 3.0 {
                counted += 1;
                off += u32::from((given - next).abs() > 0.004);
                worst = worst.max((given - next).abs());
            }
        }
        (f64::from(off) / f64::from(counted), worst)
    }

    /// The bounds are those of the rule before canvas #55's fix round of 2026-12-13, which anchored the line on every
    /// request more than [`MOST_EARLY`] early, with a little room: it measured 10.7 % and 5.27 ms on a graph's cycles,
    /// 25.6 % and 7.07 ms woken 2 to 8 ms late; holding every such request for the next to confirm measured about 64 %
    /// and 52 % in a simulation of it.
    #[test]
    fn the_line_keeps_to_the_lower_envelope_of_requests_woken_late_at_random_or_on_a_graphs_cycles()
    {
        let quantum = 512.0 / 48_000.0;
        let on_cycles = |ideal: f64, _: u64, seed: &mut u64| {
            (ideal / quantum).ceil() * quantum + 0.0003 * next_fraction(seed)
        };
        let loaded = |ideal: f64, request: u64, seed: &mut u64| {
            if request > 215 {
                ideal + 0.002 + 0.006 * next_fraction(seed)
            } else {
                ideal + 0.0003 * next_fraction(seed)
            }
        };
        for (name, wake, (most_share, most_off)) in [
            (
                "on a graph's cycles of 10.67 ms",
                &on_cycles as &dyn Fn(f64, u64, &mut u64) -> f64,
                (0.12, 0.0055),
            ),
            ("2 to 8 ms late at random", &loaded, (0.28, 0.0075)),
        ] {
            let (mut share, mut worst) = (0.0, 0.0f64);
            for seed in 1..=4 {
                let (off, most) = jitter_error(wake, seed);
                share += off / 4.0;
                worst = worst.max(most);
            }
            eprintln!(
                "woken {name}: {:.1} % of requests more than 4 ms off the line, at most {:.2} ms",
                share * 100.0,
                worst * 1000.0
            );
            assert!(share <= most_share, "{name}: {:.1} %", share * 100.0);
            assert!(worst <= most_off, "{name}: {:.2} ms", worst * 1000.0);
        }
    }

    #[test]
    fn two_clocks_that_place_one_item_at_one_instant_each_place_it_and_one_that_pauses_leaves_the_other()
     {
        let dir = TestDir::new("sound-two-clocks");
        let store = store(&dir);
        let chime = tone(&store, "chime", 0.2);
        let output = Counted::default();
        let mut sounds = Sounds::new(Box::new(output.clone()), SoundSettings::Allowed);
        let start = Instant::now();
        let at = start + Duration::from_secs(1);
        let other = PlayKey {
            clock: id("other"),
            ..key(0, 4.0, 0)
        };
        assert_eq!(
            sounds.place((key(0, 4.0, 0), marks(1, 1)), &chime, at, start),
            Placing::Placed
        );
        assert_eq!(
            sounds.place((other, marks(1, 1)), &chime, at, start),
            Placing::Placed,
            "a play placed, not started, is not the same"
        );
        // The clock `song` pauses: its play is cut, and the other's stays.
        let paused = Marks {
            cuts: 1,
            ..marks(2, 2)
        };
        sounds.settle(
            (&id("s1"), &id("plan")),
            |clock| {
                Some(if *clock == id("song") {
                    paused
                } else {
                    marks(1, 1)
                })
            },
            start,
        );
        let placed = output.placed.lock().unwrap().clone();
        assert!(placed[0].1.stopped());
        assert!(!placed[1].1.stopped());
        sounds.tick(at);
        assert!(sounds.sounding(&id("s1"), &id("plan"), &chime.id));
    }
}
