//! A board's clocks as they run (canvas #49): where each stands, whether it plays, and the cues it passes.
//!
//! A clock's position comes from the time passed, never from the frames counted. A clock keeps a base, the position
//! it last stood at or was sought to, and how far it has travelled from there, in beats, as of an [`Instant`]: its
//! position now is the base, plus that travel, plus the time since at its tempo, wrapped by its loop ([`Run`]). A
//! change of tempo carries the travel over to the instant of the change, so that the beat stays where it is; a seek, a
//! pause or a play starts a new base. So the position is right whenever it is read: with the window covered, hidden,
//! or drawing no frames at all.
//!
//! The cues a playing clock passed since a frame last looked run in the next frame, in their order, at most
//! [`MAX_CUES_A_FRAME`] a frame for each clock; the rest are passed over, and the log says how many ([`run_cues`]).
//! A thread wakes the canvas at the next cue of every playing clock, through the waker calls use, so that cues keep
//! their time with no frame to draw ([`wake_for_cues`]). A cue's actions run as the person's do, but `by` the clock,
//! and an event a cue sends says which clock and which beat ran it.
//!
//! What a frame tells of a clock or shows of it, in the answers to its calls, its snapshots, the window's draw, the
//! stand-in's and the expressions of its actions, is where the clock stood at the instant the frame's cues ran
//! ([`Boards::clock_time`], canvas #89), so that it agrees with them: a clock read later in the frame, past the end of
//! its loop, would stand past the wrap before the cue the wrap runs had sought it. Every move the frame makes of a
//! clock, by the person, the agent, an action or a new document, it makes at that instant too, as a move made past
//! the wrap would start the clock again from there, and the cue would never run.
//!
//! A cue's own plays of a sound are not left to that frame (canvas #55): at the end of each frame, and of each wake,
//! the canvas looks [`LOOK_AHEAD`] along every playing clock of every board where sound is allowed, and places each
//! play of a cue in that time on the sound device, at the instant of its beat ([`place_cues`],
//! [`Boards::place_ahead`]). The frame that runs the cue later runs its other actions, and passes over the plays
//! placed for that pass of it. Each pass of a cue is named by the clock's travel at it ([`Due::travels`]) within its
//! epoch, the clock's coordinates between two moves ([`Run::epoch`]); what was placed and has not started is taken
//! back as the clock's timing changes, unless the device has committed it, and cut as the clock is played, paused or
//! sought ([`Marks`]). Placing stops at a cue whose actions move its own clock, as a frame runs no cue after it.

use std::time::{Duration, Instant};

use bevy::log::{debug, warn};
use bevy::prelude::{Res, ResMut, Resource};
use symbios_canvas_protocol::MAX_CUES_A_FRAME;
use symbios_canvas_protocol::clock::{Clock, ClockNow, Cue, CueAt, Transport};

use symbios_canvas_protocol::{Action, Id, SoundTransport};

use crate::actions::{self, Budget, Run as Actions, Trigger};
use crate::alarm::Alarm;
use crate::boards::{Boards, Source};
use crate::control::Waker;
use crate::events::EventLog;
use crate::sound::PlayKey;

/// One clock of a board as it runs: where it stands, whether it plays, and the cues it has passed.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// Whether it plays: a playing clock whose tempo has no value stands where it is until it has one, and still plays.
    pub playing: bool,
    /// Where it started from: the position it stood at as it was played, or was sought to.
    base: f64,
    /// How far it had travelled from `base` at `since`, in beats, as the loop does not wrap it.
    travel: f64,
    /// The instant `travel` was worked out for.
    since: Instant,
    /// Its tempo from `since` on, in beats a minute; none while it holds.
    tempo: Option<f64>,
    /// How far from `base` its cues have run: those before it have, and the one at it has not.
    checked: f64,
    /// How often it was played, paused or sought, so that a list of cues stops once one of them moved the clock.
    moves: u64,
    /// The cue, by its place among the clock's cues, whose own actions made its last move, until the clock has run
    /// on from where that move left it: that cue does not run there again ([`Run::landed`]).
    landed_by: Option<usize>,
    /// How often its coordinates started again from a new base: each play, pause, seek and new declaration. A pass
    /// of a cue is named by its travel within one epoch (canvas #55).
    epoch: u64,
    /// How often its timing changed: each move, and each change of tempo. What was placed on the sound device for
    /// its cues at an earlier timing, and has not started, is taken back (canvas #55).
    timing: u64,
    /// How far from `base` its cues' plays have been placed ahead on the sound device: those before it have been
    /// looked at, and the one at it has not (canvas #55).
    placed_to: f64,
    /// How often it was played, paused or sought: what was placed for its cues before is cut, committed on the device
    /// or not (canvas #55).
    cuts: u64,
    /// Whether placing holds at `placed_to`, the pass of a cue whose actions move the clock, until a frame runs it
    /// (canvas #55).
    held: bool,
}

/// Where a clock's coordinates stand, as the plays placed on the sound device for its cues follow them (canvas #55):
/// its epoch, in which a pass of a cue is named by its travel ([`Run::epoch`]); its timing, at another of which what is
/// placed is taken back unless the device has committed it; and its cuts, at another count of which what is placed is
/// cut.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Marks {
    /// Its epoch.
    pub epoch: u64,
    /// Its timing.
    pub timing: u64,
    /// How often it was played, paused or sought.
    pub cuts: u64,
}

/// The cues a playing clock passed since they last ran ([`Run::due`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Due {
    /// The cues to run, each by its place among the clock's cues with the beat it passed, in the order passed, at
    /// most [`MAX_CUES_A_FRAME`].
    pub cues: Vec<(usize, f64)>,
    /// How many more it passed, which are passed over.
    pub passed_over: u64,
    /// The clock's travel from its base at each cue of `cues`, in their order, which names that pass of the cue
    /// within the clock's epoch (canvas #55).
    pub travels: Vec<f64>,
    /// The clock's epoch, in which `travels` count ([`Run::epoch`]).
    pub epoch: u64,
}

/// The passes of cues a running clock will make within a while ahead ([`Run::ahead`]), whose plays are placed on the
/// sound device (canvas #55).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ahead {
    /// Each pass, in the order passed: the cue's place among the clock's cues, its beat, the clock's travel at it, and
    /// the instant it comes at, at the clock's tempo now. At most [`MAX_CUES_A_FRAME`].
    pub cues: Vec<(usize, f64, f64, Instant)>,
    /// The clock's marks: its epoch, in which the travels count, and its timing, as of which the instants hold.
    pub marks: Marks,
}

impl Run {
    /// A clock that stands at `position`, paused, with `tempo`.
    pub fn standing(position: f64, tempo: Option<f64>, now: Instant) -> Self {
        Self {
            playing: false,
            base: position,
            travel: 0.0,
            since: now,
            tempo,
            checked: 0.0,
            moves: 0,
            landed_by: None,
            epoch: 0,
            timing: 0,
            placed_to: 0.0,
            cuts: 0,
            held: false,
        }
    }

    /// Its marks, as the plays placed for its cues follow them.
    pub fn marks(&self) -> Marks {
        Marks {
            epoch: self.epoch,
            timing: self.timing,
            cuts: self.cuts,
        }
    }

    /// How often its coordinates started again from a new base: a pass of a cue is named by its travel within one
    /// epoch.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// How far from its base its cues have run: the passes before it have run, or were passed over.
    pub fn ran_to(&self) -> f64 {
        self.checked
    }

    /// How often it was played, paused or sought.
    pub fn moves(&self) -> u64 {
        self.moves
    }

    /// Whether it moves: it plays, with a tempo.
    pub fn runs(&self) -> bool {
        self.playing && self.tempo.is_some()
    }

    /// How far it has travelled from its base at `now`.
    fn travel_at(&self, now: Instant) -> f64 {
        match self.tempo {
            Some(tempo) if self.playing => {
                self.travel + now.saturating_duration_since(self.since).as_secs_f64() * tempo / 60.0
            }
            _ => self.travel,
        }
    }

    /// Its position at `now`, in beats, as `clock`'s loop wraps it.
    pub fn position(&self, clock: &Clock, now: Instant) -> f64 {
        place(self.base, self.travel_at(now), clock.loop_range())
    }

    /// Where it stands at `now`, as `state_get` and the request `clock` answer it, and as an expression reads it.
    pub fn now(&self, clock: &Clock, now: Instant) -> ClockNow {
        ClockNow {
            playing: self.playing,
            position: self.position(clock, now),
            tempo: self.tempo,
        }
    }

    /// Follows a tempo that changed at `now`, or that the board's values gave no value for or one out of range,
    /// `None`, which holds the clock: what it travelled up to then is kept, so that the beat stays where it is.
    /// Answers whether the tempo changed.
    pub fn retempo(&mut self, tempo: Option<f64>, now: Instant) -> bool {
        if tempo == self.tempo {
            return false;
        }
        self.travel = self.travel_at(now);
        self.since = now;
        self.tempo = tempo;
        // The plays placed past where it stands are taken back, and placed again at the new tempo, but for those the
        // device has committed, which keep their instants; those before have started; all keep their names, as the
        // travel goes on.
        self.timing += 1;
        self.placed_to = self.placed_to.min(self.travel);
        self.held = false;
        true
    }

    /// Starts again from where it stands at `now`, as `clock` wraps it, playing or not as it was: what it travelled
    /// is now its base, and no cue behind it runs.
    fn rebase(&mut self, clock: &Clock, now: Instant) {
        self.base = self.position(clock, now);
        self.travel = 0.0;
        self.checked = 0.0;
        self.since = now;
        self.landed_by = None;
        self.new_epoch();
    }

    /// Starts a new epoch, and a new timing: its travel counts from a new base, and no play is placed from it yet.
    /// Places its passes again from where the frames have run it to, as a stop of a sound, or a change of its item,
    /// took back what was placed of them (canvas #55): what is still placed answers that it is placed already.
    pub fn place_again(&mut self) {
        self.placed_to = 0.0;
        self.held = false;
    }

    fn new_epoch(&mut self) {
        self.epoch += 1;
        self.timing += 1;
        self.placed_to = 0.0;
        self.held = false;
    }

    /// Plays it from where it stands at `now`, or pauses it there: as `transport` says, `toggle` turning a playing
    /// clock to paused and a paused one to playing. A play passes no cue: the one at the position it starts from
    /// runs. Answers whether it changed.
    pub fn transport(&mut self, transport: Transport, clock: &Clock, now: Instant) -> bool {
        let playing = transport.plays(self.playing);
        if playing == self.playing {
            return false;
        }
        self.rebase(clock, now);
        self.playing = playing;
        self.moves += 1;
        self.cuts += 1;
        true
    }

    /// Sets its position to `beats` at `now`, playing or paused as it was. A seek passes no cue: the one at `beats`
    /// runs as the clock plays on from there.
    pub fn seek(&mut self, beats: f64, now: Instant) {
        self.base = beats;
        self.travel = 0.0;
        self.checked = 0.0;
        self.since = now;
        self.moves += 1;
        self.cuts += 1;
        self.landed_by = None;
        self.new_epoch();
    }

    /// Notes that its last move was made by its own cue `index`, the cue's place among its cues: that cue does not
    /// run where the move left the clock, so that a cue that seeks its clock to its own beat, or plays it from there,
    /// does not run again and again in every frame. The clock's other cues there run as after any move.
    pub fn landed(&mut self, index: usize) {
        self.landed_by = Some(index);
    }

    /// Starts it again from where it stands at `now` as `was`, the clock as the board's document declared it, wraps
    /// it, as the document that declares it as `clock` now takes the board's: its position is kept, as is whether it
    /// plays, and the new loop wraps it from there.
    pub fn redeclare(&mut self, was: &Clock, now: Instant) {
        self.rebase(was, now);
        self.moves += 1;
    }

    /// The cues of `clock` it passed between when they last ran and `now`, in the order passed, at most
    /// [`MAX_CUES_A_FRAME`], the rest counted; from now on, those after it. Each pass of a loop passes its cues
    /// again. A clock that does not run passes none, and a cue whose own move left the clock where it stands does not
    /// run there again ([`Run::landed`]).
    pub fn due(&mut self, clock: &Clock, now: Instant) -> Due {
        let travel = self.travel_at(now);
        if !self.playing || travel <= self.checked || clock.cues.is_empty() {
            self.checked = self.checked.max(travel);
            return Due {
                epoch: self.epoch,
                ..Due::default()
            };
        }
        let mut due = passed(
            &clock.cues,
            self.base,
            self.checked,
            travel,
            clock.loop_range(),
        );
        if let Some(index) = self.landed_by.take() {
            let landed = place(self.base, self.checked, clock.loop_range());
            (due.cues, due.travels) = due
                .cues
                .iter()
                .copied()
                .zip(due.travels.iter().copied())
                .filter(|&((cue, at), _)| cue != index || (at - landed).abs() > LANDED_NEAR)
                .unzip();
        }
        self.checked = travel;
        due.epoch = self.epoch;
        due
    }

    /// The instant of the pass of a cue at `travel` beats past its base in its `epoch`, at its tempo now: none in
    /// another epoch, and as [`Run::instant_of`] says.
    pub fn pass_instant(&self, epoch: u64, travel: f64) -> Option<Instant> {
        (epoch == self.epoch)
            .then(|| self.instant_of(travel))
            .flatten()
    }

    /// The instant it reaches `travel` beats past its base, at its tempo now: none while it does not run, or for a
    /// travel before its last change of tempo, which the tempo now does not reach back to.
    fn instant_of(&self, travel: f64) -> Option<Instant> {
        let tempo = self.tempo.filter(|_| self.playing)?;
        if travel < self.travel {
            return None;
        }
        let secs = ((travel - self.travel) * 60.0 / tempo).min(1e9);
        self.since
            .checked_add(Duration::try_from_secs_f64(secs).ok()?)
    }

    /// The passes of `clock`'s cues it makes from where they were last placed, or from where they last ran when that
    /// is further, up to where it stands `look` after `now`, each with the instant it comes at, at the tempo now: at
    /// most [`MAX_CUES_A_FRAME`], in the order passed, and none after the first pass of a cue whose actions play,
    /// pause or seek the clock itself, `name`, as a frame runs no cue after it ([`run_cues`]). From now on those after
    /// them are placed, or, when the cap left some out, or such a cue ended them, those from the last one given, which
    /// the plays placed already name, so that none is placed twice; after such a cue, once a frame has run it
    /// ([`Run::next_placing`]). A clock that does not run passes none.
    pub fn ahead(&mut self, clock: &Clock, name: &Id, now: Instant, look: Duration) -> Ahead {
        let mut ahead = Ahead {
            marks: self.marks(),
            ..Ahead::default()
        };
        if !self.runs() || clock.cues.is_empty() {
            return ahead;
        }
        let from = self.placed_to.max(self.checked);
        let until = self.travel_at(now.checked_add(look).unwrap_or(now));
        if until <= from {
            return ahead;
        }
        let mut passed = passed(&clock.cues, self.base, from, until, clock.loop_range());
        let moving = passed.cues.iter().position(|&(index, _)| {
            clock
                .cues
                .get(index)
                .is_some_and(|cue| moves_its_clock(cue, name))
        });
        if let Some(moving) = moving {
            passed.cues.truncate(moving + 1);
            passed.travels.truncate(moving + 1);
        }
        self.held = moving.is_some();
        self.placed_to = match passed.travels.last() {
            Some(&last) if (passed.passed_over > 0 && last > from) || self.held => last,
            _ => until,
        };
        ahead.cues = passed
            .cues
            .iter()
            .zip(&passed.travels)
            .filter_map(|(&(index, beat), &travel)| {
                Some((index, beat, travel, self.instant_of(travel)?))
            })
            .collect();
        ahead
    }

    /// When the next pass of `clock`'s cues past where their plays were last placed is due to be placed, `look`
    /// before it comes, at its tempo now: none while it does not run, when no cue lies ahead, or while placing holds
    /// at a cue that moves the clock, which no frame has run yet: the wake for that cue places on from there.
    pub fn next_placing(&self, clock: &Clock, look: Duration) -> Option<Instant> {
        if !self.runs() || (self.held && self.checked <= self.placed_to) {
            return None;
        }
        let from = self.placed_to.max(self.checked);
        let ahead = ahead(&clock.cues, self.base + from, self.base, clock.loop_range())?;
        let at = self.instant_of((from + ahead).max(self.travel))?;
        Some(at.checked_sub(look).unwrap_or(at))
    }

    /// When it next passes a cue of `clock`, at its tempo now: none while it does not run, or when no cue lies ahead.
    pub fn next_cue(&self, clock: &Clock) -> Option<Instant> {
        let tempo = self.tempo.filter(|_| self.playing)?;
        let ahead = ahead(
            &clock.cues,
            self.base + self.checked,
            self.base,
            clock.loop_range(),
        )?;
        let beats = self.checked + ahead - self.travel;
        let secs = (beats.max(0.0) * 60.0 / tempo).min(1e9);
        Some(self.since + std::time::Duration::from_secs_f64(secs))
    }
}

/// How near a cue's beat lies to where its own move left its clock for it not to run there again ([`Run::landed`]),
/// in beats: far less than the finest `every`, and more than the rounding of a cue's beat worked out as `from` plus
/// so many times `every`.
const LANDED_NEAR: f64 = 1e-9;

/// How soon after a frame the canvas is woken for a cue at the soonest: a cue already due runs in the next frame,
/// which comes no sooner than this, so that cues that keep moving their clocks back to where cues run cannot spin it.
const SOONEST_WAKE: Duration = Duration::from_millis(1);

/// The position `travel` beats past `base`, as `looped`, a loop `(from, to)`, wraps it: at `to` or past it, it goes on
/// from `from`, the overshoot kept, wherever it started; before `from`, it runs into the loop. With no loop it runs on.
pub fn place(base: f64, travel: f64, looped: Option<(f64, f64)>) -> f64 {
    let at = base + travel;
    match looped {
        Some((from, to)) if at >= to => from + (at - to) % (to - from),
        _ => at,
    }
}

/// The cues among `cues` that lie in the beats from `travelled` to `travel` past `base`, the first one in and the
/// last one out, as `looped` wraps them ([`place`]): at most [`MAX_CUES_A_FRAME`] in the order passed, each with its
/// beat, and how many more.
fn passed(cues: &[Cue], base: f64, travelled: f64, travel: f64, looped: Option<(f64, f64)>) -> Due {
    let mut due = Due::default();
    let (start, end) = (base + travelled, base + travel);
    // Before the loop wraps it, a position `p` lies `p - base` past the base.
    let Some((from, to)) = looped else {
        take(cues, (start, end), -base, &mut due);
        return due;
    };
    if start < to {
        take(cues, (start, end.min(to)), -base, &mut due);
    }
    if end <= to {
        return due;
    }
    // Past `to`, each pass of the loop from `from` to `to` in turn, by how far past `to` it lies.
    let span = to - from;
    let (past_start, past_end) = ((start - to).max(0.0), end - to);
    let first = (past_start / span).floor();
    let last = (past_end / span).ceil();
    // The whole passes between the first and the last are only counted once the cues to run are all found, or when
    // the loop holds no cue, so that the work is the same however many passes a late frame covers.
    let per_pass = count(cues, from, to);
    let mut pass = first;
    while pass < last {
        if pass > first
            && pass + 1.0 < last
            && (per_pass == 0 || due.cues.len() >= MAX_CUES_A_FRAME)
        {
            let whole = last - 1.0 - pass;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let more = (whole * per_pass as f64) as u64;
            due.passed_over = due.passed_over.saturating_add(more);
            pass = last - 1.0;
            continue;
        }
        let at = from + (past_start - pass * span).max(0.0);
        let until = from + (past_end - pass * span).min(span);
        // In this pass, a position `p` of the loop lies `to + pass * span + (p - from)` past where the clock would
        // be unwrapped, so `p` plus this past the base.
        take(cues, (at, until), to + pass * span - from - base, &mut due);
        pass += 1.0;
    }
    due
}

/// The positions of `cue` from `start` on, before `end`: the first `n` with its index, from `n_start` before `n_end`.
fn span_of(cue: &Cue, start: f64, end: f64) -> (f64, f64) {
    match cue.when {
        CueAt::At(at) => {
            if at >= start && at < end {
                (0.0, 1.0)
            } else {
                (0.0, 0.0)
            }
        }
        CueAt::Every { every, from } => {
            let from = from.unwrap_or(0.0);
            let first = ((start - from) / every).ceil().max(0.0);
            let past = ((end - from) / every).ceil().max(0.0);
            (first, past.max(first))
        }
    }
}

/// How many positions of `cues` lie from `start` on, before `end`.
fn count(cues: &[Cue], start: f64, end: f64) -> u64 {
    cues.iter()
        .map(|cue| {
            let (first, past) = span_of(cue, start, end);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let count = (past - first) as u64;
            count
        })
        .fold(0, u64::saturating_add)
}

/// Adds to `due` the cues of `cues` from `start` on, before `end`, in the order passed, ties in the cues' order, as
/// long as it holds fewer than [`MAX_CUES_A_FRAME`]; the rest are counted. Each comes with the clock's travel at it,
/// its position plus `shift`.
fn take(cues: &[Cue], (start, end): (f64, f64), shift: f64, due: &mut Due) {
    if end <= start {
        return;
    }
    let room = MAX_CUES_A_FRAME.saturating_sub(due.cues.len());
    let mut found: Vec<(f64, usize)> = Vec::new();
    let mut total: u64 = 0;
    for (index, cue) in cues.iter().enumerate() {
        let (first, past) = span_of(cue, start, end);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let many = (past - first) as u64;
        total = total.saturating_add(many);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        for n in (first as u64)..(first as u64).saturating_add(many.min(room as u64)) {
            if let Some(at) = cue.nth(n) {
                found.push((at, index));
            }
        }
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    found.truncate(room);
    let ran = found.len() as u64;
    due.travels.extend(found.iter().map(|(at, _)| at + shift));
    due.cues
        .extend(found.into_iter().map(|(at, index)| (index, at)));
    due.passed_over = due.passed_over.saturating_add(total.saturating_sub(ran));
}

/// How many beats past `at` the next cue of `cues` lies, the one at `at` itself at 0, as a clock from `base` that
/// `looped` wraps reaches it; none when no cue lies ahead.
fn ahead(cues: &[Cue], at: f64, base: f64, looped: Option<(f64, f64)>) -> Option<f64> {
    let first_from = |start: f64, end: f64| -> Option<f64> {
        cues.iter()
            .filter_map(|cue| {
                let (first, past) = span_of(cue, start, end);
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                (past > first).then(|| cue.nth(first as u64)).flatten()
            })
            .min_by(f64::total_cmp)
    };
    let Some((from, to)) = looped else {
        return first_from(at, f64::INFINITY).map(|cue| cue - at);
    };
    // Where the loop has wrapped it to; then on to `to`, and from `from` again.
    let here = place(base, at - base, looped);
    if let Some(cue) = first_from(here, to) {
        return Some(cue - here);
    }
    first_from(from, to).map(|cue| (to - here) + (cue - from))
}

/// The alarm that wakes the canvas for the next cue: one thread, named `cue-due` ([`Alarm`]).
#[derive(Resource, Debug)]
pub struct Cueing {
    alarm: Alarm,
}

impl Default for Cueing {
    fn default() -> Self {
        Self {
            alarm: Alarm::new("cue-due"),
        }
    }
}

/// Runs, at the start of each frame, the cues each playing clock of every board passed since they last ran
/// ([`Run::due`]): each as a list of actions of its own, set off by the clock, its `send`s with the clock and the
/// cue's beat, and then the board's `when`s its changes set off, each cue within a [`Budget`] of its own. Cues a late
/// frame passed past [`MAX_CUES_A_FRAME`] a clock do not run, and the log says how many; once a cue plays, pauses or
/// seeks its own clock, the cues after it in the frame do not run either.
pub fn run_cues(mut boards: ResMut<Boards>, mut events: ResMut<EventLog>) {
    cue(&mut boards, &mut events, Instant::now());
}

/// Runs the cues every playing clock passed up to `now`, as [`run_cues`] says; the rest of the frame reads and moves
/// every clock at `now` ([`Boards::clock_time`], canvas #89).
fn cue(boards: &mut Boards, events: &mut EventLog, now: Instant) {
    boards.cue_at(now);
    for (session, board, clock, due) in boards.due_cues(now) {
        if due.passed_over > 0 {
            warn!(
                "board {session}/{board}: the clock `{clock}` passed {} cues more than the {MAX_CUES_A_FRAME} a frame \
                 runs, and passes them over",
                due.passed_over
            );
        }
        let Some(moves) = boards.clock_moves(&session, &board, &clock) else {
            continue;
        };
        for ((index, at), travel) in due.cues.into_iter().zip(due.travels) {
            if boards.clock_moves(&session, &board, &clock) != Some(moves) {
                debug!(
                    "board {session}/{board}: a cue of the clock `{clock}` moved it, and the cues after it in the \
                     frame do not run"
                );
                break;
            }
            let Some(actions) = boards
                .find(&session, &board)
                .and_then(|found| found.clocks.get(&clock))
                .and_then(|declared| declared.cues.get(index))
                .map(|cue| cue.actions.clone())
            else {
                break;
            };
            // The plays of this pass placed on the sound device ahead of it have been played there, at its beat.
            let mut placed = 0;
            let mut cued = Vec::with_capacity(actions.len());
            for (action, done) in actions.into_iter().enumerate() {
                if plays_sound(&done) {
                    let key = PlayKey {
                        session: session.clone(),
                        board: board.clone(),
                        clock: clock.clone(),
                        epoch: due.epoch,
                        cue: index,
                        travel,
                        action,
                    };
                    if boards.sounds.take_placed(&key) {
                        placed += 1;
                        continue;
                    }
                }
                cued.push(done);
            }
            if placed > 0 {
                debug!(
                    "board {session}/{board}: the cue at beat {at} of the clock `{clock}` passes over its {placed} \
                     plays placed on the sound device ahead of it"
                );
            }
            if cued.is_empty() {
                continue;
            }
            // A stop among its actions acts as of its beat's instant (canvas #55).
            let beat = boards.pass_instant(&session, &board, &clock, due.epoch, travel);
            let run = Actions {
                trigger: Trigger::Cue {
                    clock: clock.clone(),
                    index,
                    at,
                    beat,
                },
                actions: cued,
            };
            let before = actions::before(boards, &session, &board);
            let mut budget = Budget::default();
            actions::perform(
                Source::Clock,
                &session,
                &board,
                std::slice::from_ref(&run),
                &mut budget,
                boards,
                events,
            );
            if let Some(before) = before {
                actions::follow(
                    Source::Clock,
                    &session,
                    &board,
                    &before,
                    &mut budget,
                    boards,
                    events,
                );
            }
        }
    }
}

/// How far ahead along a playing clock the plays of its cues are placed on the sound device (canvas #55): a quarter of
/// a second. It is more than the longest a frame of a minimized window, or a wake, came late on the owner's machine,
/// 41.5 ms (canvas #49), and than the device's own buffer, so that a play reaches the device before its beat even
/// when the frame before it is late; and it is short enough that a change of tempo, a pause or a seek, which takes
/// back what was placed past it, takes back at most a beat or so, and that an item changed is heard soon.
pub const LOOK_AHEAD: Duration = Duration::from_millis(250);

/// Whether `action` plays a sound, as a cue's play placed ahead does: a `sound` action that plays or flips.
pub fn plays_sound(action: &Action) -> bool {
    matches!(
        action,
        Action::Sound {
            transport: SoundTransport::Play | SoundTransport::Toggle,
            ..
        }
    )
}

/// Whether `cue`'s actions play, pause or seek the clock `name` they belong to, so that a frame runs no cue after it
/// ([`run_cues`]), and its clock's plays are placed no further (canvas #55).
pub fn moves_its_clock(cue: &Cue, name: &Id) -> bool {
    cue.actions.iter().any(|action| {
        matches!(action, Action::Clock { clock, seek, transport }
            if clock == name && (seek.is_some() || transport.is_some()))
    })
}

/// Whether a cue of `clock` plays a sound ([`plays_sound`]), so that its plays are placed ahead.
pub fn cues_play_sound(clock: &Clock) -> bool {
    clock
        .cues
        .iter()
        .any(|cue| cue.actions.iter().any(plays_sound))
}

/// Places on the sound device, at the end of each frame and of each wake, the plays of the cues every playing clock
/// of every board where sound is allowed passes within [`LOOK_AHEAD`], each at its beat's instant
/// ([`Boards::place_ahead`]).
pub fn place_cues(mut boards: ResMut<Boards>) {
    boards.place_ahead(Instant::now());
}

/// Wakes the canvas, at the end of each frame, through `waker`, at the next cue of every playing clock of every
/// board, or [`LOOK_AHEAD`] before the next whose plays are to be placed on the sound device, whichever comes first,
/// as an idle canvas draws no frame of its own: its alarm sleeps until then, and at least [`SOONEST_WAKE`]
/// ([`Cueing`]). An earlier wake armed already stands, and the frame it wakes looks again.
pub fn wake_for_cues(boards: Res<Boards>, mut cueing: ResMut<Cueing>, waker: Res<Waker>) {
    let Some(at) = boards.next_cue() else {
        return;
    };
    let at = at.max(Instant::now() + SOONEST_WAKE);
    if let Err(error) = cueing.alarm.arm(at, &waker) {
        warn!("nothing wakes the canvas for the next cue; the next call or input does: {error}");
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use symbios_canvas_protocol::{Id, State, StateValue};

    use super::*;

    fn clock(wire: serde_json::Value) -> Clock {
        serde_json::from_value(wire).unwrap()
    }

    fn secs(start: Instant, secs: f64) -> Instant {
        start + Duration::from_secs_f64(secs)
    }

    /// A clock of `wire` that plays from `position` at `start`, at its document's tempo.
    fn playing(wire: &Clock, position: f64, start: Instant) -> Run {
        let mut run = Run::standing(position, wire.tempo_with(&|_| None), start);
        run.transport(Transport::Play, wire, start);
        run
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn the_position_comes_from_the_anchor_and_the_time_passed_at_the_tempo() {
        let start = Instant::now();
        let song = clock(json!({"tempo": 90}));
        let run = playing(&song, 2.0, start);

        assert!(close(run.position(&song, start), 2.0));
        // 90 beats a minute is 1.5 beats a second.
        assert!(close(run.position(&song, secs(start, 2.0)), 5.0));
        assert!(close(run.position(&song, secs(start, 60.0)), 92.0));
        let now = run.now(&song, secs(start, 1.0));
        assert!(now.playing);
        assert!(close(now.position, 3.5));
        assert_eq!(now.tempo, Some(90.0));
        // No tempo is 60 beats a minute: a clock of seconds.
        let seconds = clock(json!({}));
        assert!(close(
            playing(&seconds, 0.0, start).position(&seconds, secs(start, 7.25)),
            7.25
        ));
        // An instant before the anchor reads as the anchor.
        assert!(close(
            run.position(
                &song,
                start.checked_sub(Duration::from_secs(1)).unwrap_or(start)
            ),
            2.0
        ));
    }

    #[test]
    fn a_change_of_tempo_keeps_the_beat_where_it_is_and_runs_on_at_the_new_tempo() {
        let start = Instant::now();
        let song = clock(json!({"tempo": 60}));
        let mut run = playing(&song, 0.0, start);

        assert!(run.retempo(Some(120.0), secs(start, 4.0)));
        assert!(!run.retempo(Some(120.0), secs(start, 4.0)));
        assert!(close(run.position(&song, secs(start, 4.0)), 4.0));
        assert!(close(run.position(&song, secs(start, 5.0)), 6.0));
        assert!(run.retempo(Some(30.0), secs(start, 6.0)));
        assert!(close(run.position(&song, secs(start, 8.0)), 9.0));
    }

    #[test]
    fn a_loop_wraps_the_position_with_the_overshoot_kept_wherever_the_clock_started() {
        let start = Instant::now();
        let song = clock(json!({"loop": [4, 8]}));
        let run = playing(&song, 0.0, start);

        assert!(close(run.position(&song, secs(start, 7.5)), 7.5));
        assert!(close(run.position(&song, secs(start, 8.0)), 4.0));
        assert!(close(run.position(&song, secs(start, 9.25)), 5.25));
        assert!(close(
            run.position(&song, secs(start, 8.0 + 4.0 * 1000.0 + 0.5)),
            4.5
        ));
        // Played or sought at the loop's end or past it, as a slider at its right end seeks, it is in the loop at once.
        let past = playing(&song, 10.0, start);
        assert!(close(past.position(&song, secs(start, 0.0)), 6.0));
        assert!(close(past.position(&song, secs(start, 3.0)), 5.0));
        let at_end = playing(&song, 8.0, start);
        assert!(close(at_end.position(&song, secs(start, 0.0)), 4.0));
        assert!(close(at_end.position(&song, secs(start, 1.5)), 5.5));
        // Before the loop, it runs into it.
        assert!(close(place(-2.0, 1.0, Some((0.0, 4.0))), -1.0));
        assert!(close(place(-2.0, 11.0, Some((0.0, 4.0))), 1.0));
    }

    #[test]
    fn a_clock_sought_past_its_loop_runs_the_cues_of_the_loop_and_wakes_for_them() {
        let start = Instant::now();
        let song = clock(json!({"tempo": 60, "loop": [0, 4], "cues": [
            {"at": 1, "do": [{"send": "one"}]}
        ]}));
        let mut run = playing(&song, 0.0, start);
        run.seek(10.0, start);

        // At 10, the loop holds it at 2: the cue at 1 is 3 beats ahead, round the loop's end.
        assert_eq!(run.next_cue(&song), Some(secs(start, 3.0)));
        assert_eq!(beats(&run.due(&song, secs(start, 2.5))), []);
        assert_eq!(beats(&run.due(&song, secs(start, 3.5))), [(0, 1.0)]);
        assert_eq!(beats(&run.due(&song, secs(start, 7.5))), [(0, 1.0)]);
    }

    #[test]
    fn a_loop_whose_passes_hold_no_cue_is_not_walked_pass_by_pass() {
        let start = Instant::now();
        // The shortest loop at the fastest tempo, with cues it never reaches: a frame late by days counts nothing.
        let short = clock(json!({"tempo": 1000, "loop": [0, 0.015625], "cues": [
            {"at": 5, "do": [{"send": "x"}]},
            {"every": 1, "from": 0.5, "do": [{"send": "y"}]}
        ]}));
        let mut run = playing(&short, 0.0, start);
        let due = run.due(&short, secs(start, 3.0 * 24.0 * 3600.0));
        assert_eq!(
            due,
            Due {
                epoch: run.epoch(),
                ..Due::default()
            }
        );
        assert_eq!(run.next_cue(&short), None);
        // With a cue in it, the passes past the 32 that run are counted, not walked.
        let cued = clock(json!({"tempo": 1000, "loop": [0, 0.015625], "cues": [
            {"at": 0, "do": [{"send": "x"}]}
        ]}));
        let mut run = playing(&cued, 0.0, start);
        let due = run.due(&cued, secs(start, 60.0));
        assert_eq!(due.cues.len(), MAX_CUES_A_FRAME);
        assert_eq!(due.passed_over + MAX_CUES_A_FRAME as u64, 64 * 1000);
    }

    #[test]
    fn a_cue_that_moves_its_own_clock_does_not_run_again_where_it_left_it_and_the_others_there_do()
    {
        let start = Instant::now();
        let song = clock(json!({"tempo": 60, "cues": [
            {"at": 4, "do": [{"clock": "song", "seek": 4}]},
            {"at": 4, "do": [{"send": "four"}]}
        ]}));
        let mut run = playing(&song, 0.0, start);
        assert_eq!(
            beats(&run.due(&song, secs(start, 4.5))),
            [(0, 4.0), (1, 4.0)]
        );
        // The first cue sought its own clock back to 4, in the frame at 4.5.
        run.seek(4.0, secs(start, 4.5));
        run.landed(0);
        assert_eq!(beats(&run.due(&song, secs(start, 4.6))), [(1, 4.0)]);
        assert_eq!(beats(&run.due(&song, secs(start, 4.7))), []);
        // A move by anyone else lands as any move does: both run where it leaves the clock.
        run.seek(4.0, secs(start, 5.0));
        assert_eq!(
            beats(&run.due(&song, secs(start, 5.1))),
            [(0, 4.0), (1, 4.0)]
        );
    }

    #[test]
    fn a_tempo_from_the_state_follows_it_and_one_with_no_value_or_out_of_range_holds_the_clock() {
        use symbios_canvas_protocol::StateValue;

        let start = Instant::now();
        let song = clock(json!({"tempo": {"value": "bpm"}}));
        let bpm = |value: Option<StateValue>| song.tempo_with(&|_| value.as_ref());
        let given = |value: f64| bpm(Some(StateValue::Number(value)));
        assert_eq!(given(120.0), Some(120.0));
        assert_eq!(given(0.5), None);
        assert_eq!(given(1001.0), None);
        assert_eq!(bpm(Some(StateValue::Text("fast".into()))), None);
        assert_eq!(bpm(None), None);
        assert_eq!(given(1.0), Some(1.0));
        assert_eq!(given(1000.0), Some(1000.0));

        let mut run = Run::standing(0.0, given(120.0), start);
        run.transport(Transport::Play, &song, start);
        assert!(run.runs());
        run.retempo(given(5000.0), secs(start, 1.0));
        assert!(run.playing);
        assert!(!run.runs());
        assert!(close(run.position(&song, secs(start, 30.0)), 2.0));
        assert_eq!(run.now(&song, secs(start, 30.0)).tempo, None);
        run.retempo(given(60.0), secs(start, 30.0));
        assert!(close(run.position(&song, secs(start, 31.0)), 3.0));
        run.retempo(bpm(None), secs(start, 31.0));
        assert!(close(run.position(&song, secs(start, 99.0)), 3.0));
    }

    #[test]
    fn a_seek_a_pause_and_a_play_each_set_a_new_anchor() {
        let start = Instant::now();
        let song = clock(json!({"tempo": 60, "loop": [0, 8]}));
        let mut run = Run::standing(0.0, Some(60.0), start);

        // Paused, it stands still.
        assert!(close(run.position(&song, secs(start, 5.0)), 0.0));
        assert!(run.transport(Transport::Toggle, &song, secs(start, 5.0)));
        assert!(!run.transport(Transport::Play, &song, secs(start, 5.0)));
        assert!(close(run.position(&song, secs(start, 7.0)), 2.0));
        assert!(run.transport(Transport::Pause, &song, secs(start, 7.0)));
        assert!(!run.transport(Transport::Pause, &song, secs(start, 8.0)));
        assert!(close(run.position(&song, secs(start, 50.0)), 2.0));
        // A seek keeps it paused, or playing.
        run.seek(6.0, secs(start, 50.0));
        assert!(!run.playing);
        assert!(close(run.position(&song, secs(start, 60.0)), 6.0));
        run.transport(Transport::Toggle, &song, secs(start, 60.0));
        assert!(close(run.position(&song, secs(start, 63.0)), 1.0));
        run.seek(-3.0, secs(start, 63.0));
        assert!(run.playing);
        assert!(close(run.position(&song, secs(start, 64.0)), -2.0));
        assert!(close(run.position(&song, secs(start, 74.0)), 0.0));
        assert_eq!(run.moves(), 5);
    }

    fn beats(due: &Due) -> Vec<(usize, f64)> {
        due.cues.clone()
    }

    #[test]
    fn a_cue_at_a_beat_runs_once_a_pass_and_again_on_each_pass_of_the_loop() {
        let start = Instant::now();
        let song = clock(json!({"loop": [0, 4], "cues": [
            {"at": 1, "do": [{"send": "one"}]},
            {"at": 6, "do": [{"send": "never"}]}
        ]}));
        let mut run = playing(&song, 0.0, start);

        assert_eq!(beats(&run.due(&song, secs(start, 0.5))), []);
        assert_eq!(beats(&run.due(&song, secs(start, 1.0))), []);
        assert_eq!(beats(&run.due(&song, secs(start, 1.5))), [(0, 1.0)]);
        assert_eq!(beats(&run.due(&song, secs(start, 3.9))), []);
        assert_eq!(beats(&run.due(&song, secs(start, 5.5))), [(0, 1.0)]);
        // A late frame that passed two loops runs the cue of each.
        assert_eq!(
            beats(&run.due(&song, secs(start, 13.5))),
            [(0, 1.0), (0, 1.0)]
        );
        assert_eq!(run.next_cue(&song), Some(secs(start, 17.0)));
    }

    #[test]
    fn a_cue_every_beat_counts_from_its_from_and_a_seek_or_a_play_passes_nothing() {
        let start = Instant::now();
        let song = clock(json!({"tempo": 120, "cues": [
            {"every": 0.5, "from": 2, "do": [{"send": "half"}]}
        ]}));
        let mut run = playing(&song, 0.0, start);

        // 120 beats a minute: 2 beats a second.
        assert_eq!(run.next_cue(&song), Some(secs(start, 1.0)));
        assert_eq!(beats(&run.due(&song, secs(start, 0.9))), []);
        assert_eq!(
            beats(&run.due(&song, secs(start, 1.6))),
            [(0, 2.0), (0, 2.5), (0, 3.0)]
        );
        // A seek ahead passes the cues between, and runs the one it lands on as it plays on.
        run.seek(10.0, secs(start, 1.6));
        assert_eq!(run.next_cue(&song), Some(secs(start, 1.6)));
        assert_eq!(beats(&run.due(&song, secs(start, 1.8))), [(0, 10.0)]);
        // Paused, it passes nothing; played again, nothing it passed while paused.
        run.transport(Transport::Pause, &song, secs(start, 1.8));
        assert_eq!(run.next_cue(&song), None);
        assert_eq!(beats(&run.due(&song, secs(start, 9.0))), []);
        run.transport(Transport::Play, &song, secs(start, 9.0));
        assert_eq!(beats(&run.due(&song, secs(start, 9.2))), [(0, 10.5)]);
        // A seek behind runs the cues from there again.
        run.seek(2.0, secs(start, 9.2));
        assert_eq!(
            beats(&run.due(&song, secs(start, 9.5))),
            [(0, 2.0), (0, 2.5)]
        );
    }

    #[test]
    fn late_frames_catch_up_at_most_thirty_two_cues_in_their_order_and_count_the_rest() {
        let start = Instant::now();
        let song = clock(json!({"tempo": 60, "cues": [
            {"every": 1, "do": [{"send": "beat"}]},
            {"every": 4, "from": 0.5, "do": [{"send": "bar"}]}
        ]}));
        let mut run = playing(&song, 0.0, start);

        let due = run.due(&song, secs(start, 100.0));
        assert_eq!(due.cues.len(), MAX_CUES_A_FRAME);
        assert_eq!(&due.cues[..3], [(0, 0.0), (1, 0.5), (0, 1.0)]);
        let ran_last = due.cues.last().unwrap().1;
        assert!(ran_last < 26.0, "{ran_last}");
        // 100 beats and 25 bars passed: those that did not run are counted.
        assert_eq!(due.passed_over, 125 - MAX_CUES_A_FRAME as u64);
        // The next frame goes on from there.
        assert_eq!(
            beats(&run.due(&song, secs(start, 101.0))),
            [(0, 100.0), (1, 100.5)]
        );

        // A loop passed millions of times while the canvas slept is counted, not walked.
        let short = clock(
            json!({"tempo": 1000, "loop": [0, 1], "cues": [{"at": 0, "do": [{"send": "x"}]}]}),
        );
        let mut fast = playing(&short, 0.0, start);
        let due = fast.due(&short, secs(start, 6.0 * 3600.0));
        assert_eq!(due.cues.len(), MAX_CUES_A_FRAME);
        assert_eq!(due.passed_over + MAX_CUES_A_FRAME as u64, 6 * 60 * 1000);
    }

    #[test]
    fn a_cues_send_is_by_the_clock_with_its_clock_and_beat_and_marks_nothing_the_agent_has_not_read()
     {
        use symbios_canvas_protocol::{By, EventKind, Keys, State, StateValue};

        use crate::boards::Document;

        let id = |name: &str| Id::new(name).unwrap();
        let (s1, song) = (id("s1"), id("song"));
        let mut boards = Boards::default();
        let mut events = EventLog::default();
        boards
            .apply(
                &s1,
                &song,
                Document {
                    title: "Song".into(),
                    items: Vec::new(),
                    layout: None,
                    state: State::from([(id("n"), StateValue::Number(0.0))]),
                    keys: Keys::default(),
                    when: serde_json::from_value(
                        json!([{"changes": "n", "do": [{"send": "counted"}]}]),
                    )
                    .unwrap(),
                    clocks: serde_json::from_value(json!({"song": {"tempo": 90, "cues": [
                        {"every": 1, "do": [{"send": "beat", "values": ["n"]}, {"step": "n"}]},
                        {"at": 1, "do": [{"clock": "song", "transport": "pause"}]},
                        {"at": 1.5, "do": [{"send": "never"}]}
                    ]}}))
                    .unwrap(),
                    tracks: Vec::new(),
                    transitions: Vec::new(),
                },
                false,
            )
            .unwrap();
        let start = Instant::now();
        boards
            .move_clock(&s1, &song, &id("song"), None, Some(Transport::Play), start)
            .unwrap();

        // 90 beats a minute: in 1.2 seconds it passes beats 0, 1 and 1.5; the pause at 1 stops the rest.
        cue(&mut boards, &mut events, secs(start, 1.2));

        let page = events.page(&s1, 0, None);
        // Each send as (by, what, clock, beat, when).
        type Sent = (By, String, Option<String>, Option<f64>, Option<String>);
        let sent: Vec<Sent> = page
            .events
            .iter()
            .map(|event| match &event.what {
                EventKind::Send {
                    what,
                    clock,
                    beat,
                    at,
                    when,
                    ..
                } => (
                    event.by,
                    what.to_string(),
                    clock.as_ref().map(ToString::to_string),
                    {
                        assert_eq!(*at, None, "a cue's send has a beat and no point");
                        *beat
                    },
                    when.as_ref().map(ToString::to_string),
                ),
                other => panic!("{other:?}"),
            })
            .collect();
        let song_name = Some("song".to_owned());
        assert_eq!(
            sent,
            [
                (By::Clock, "beat".into(), song_name.clone(), Some(0.0), None),
                (By::Clock, "counted".into(), None, None, Some("n".into())),
                (By::Clock, "beat".into(), song_name, Some(1.0), None),
                (By::Clock, "counted".into(), None, None, Some("n".into())),
            ]
        );
        let EventKind::Send { values, .. } = &page.events[2].what else {
            unreachable!()
        };
        assert_eq!(values.get(&id("n")), Some(&StateValue::Number(1.0)));
        assert!(
            !boards
                .clock_now(&s1, &song, &id("song"), secs(start, 1.2))
                .unwrap()
                .playing
        );
        // No item is marked, and none counts as waiting for the agent.
        let (heard, _) = events.heard(&s1, &song, Instant::now(), &[]);
        assert_eq!(heard.waiting, 0);
        assert!(heard.marks.is_empty());
        // The next frame passes nothing: the clock is paused.
        cue(&mut boards, &mut events, secs(start, 5.0));
        assert_eq!(events.page(&s1, 0, None).events.len(), 4);
        assert_eq!(boards.next_cue(), None);
    }

    /// Plays the turnaround of a song of 48 beats on the session `s1`'s board `song`, looped by a cue at beat 0, which
    /// the wrap runs, seeking to 32: the loop of a part that ends where the song does, as the guitar kit makes it
    /// (canvas #89). It plays from 47.5, ten seconds ago at a beat a second: by the clock on the wall it is past the
    /// end of its loop, in bar 3, and no frame has run the cue there yet. Answers the instant it started.
    fn turnaround(boards: &mut Boards) -> Instant {
        use symbios_canvas_protocol::Keys;

        use crate::boards::Document;

        let id = |name: &str| Id::new(name).unwrap();
        let (s1, song) = (id("s1"), id("song"));
        boards
            .apply(
                &s1,
                &song,
                Document {
                    title: "Song".into(),
                    items: Vec::new(),
                    layout: None,
                    state: State::new(),
                    keys: Keys::default(),
                    when: Vec::new(),
                    clocks: serde_json::from_value(json!({"song": {"tempo": 60, "loop": [0, 48],
                        "cues": [{"at": 0, "do": [{"clock": "song", "seek": 32}]}]}}))
                    .unwrap(),
                    tracks: Vec::new(),
                    transitions: Vec::new(),
                },
                false,
            )
            .unwrap();
        let start = Instant::now()
            .checked_sub(Duration::from_secs(10))
            .expect("the machine has run for ten seconds");
        boards
            .move_clock(
                &s1,
                &song,
                &id("song"),
                Some(47.5),
                Some(Transport::Play),
                start,
            )
            .unwrap();
        start
    }

    /// Where the clock of [`turnaround`] stands as the frame answers it, and whether it plays.
    fn turned(boards: &Boards) -> (f64, bool) {
        let id = |name: &str| Id::new(name).unwrap();
        let read = &boards.state(&id("s1"), &id("song"), &[]).unwrap().clocks[&id("song")];
        (read.position, read.playing)
    }

    #[test]
    fn a_frame_reads_its_clocks_where_its_cues_left_them_and_never_past_a_wrap_whose_cue_has_not_run()
     {
        let id = |name: &str| Id::new(name).unwrap();
        let mut boards = Boards::default();
        let mut events = EventLog::default();
        let start = turnaround(&mut boards);

        // A frame whose cues ran just before the end: all it says of the clock is where it stood then.
        cue(&mut boards, &mut events, secs(start, 0.4));
        assert!(close(turned(&boards).0, 47.9), "{:?}", turned(&boards));
        assert!(close(
            boards
                .find(&id("s1"), &id("song"))
                .unwrap()
                .clocks_shown(boards.clock_time())[&id("song")]
                .now
                .position,
            47.9
        ));
        // The next frame's cues ran the wrap's cue, which sought the turnaround's start.
        cue(&mut boards, &mut events, secs(start, 0.6));
        assert!(close(turned(&boards).0, 32.0), "{:?}", turned(&boards));
    }

    #[test]
    fn a_frame_moves_its_clocks_where_its_cues_left_them_and_a_move_in_the_frame_of_a_wrap_loses_no_cue()
     {
        let id = |name: &str| Id::new(name).unwrap();
        let (s1, song) = (id("s1"), id("song"));
        let mut boards = Boards::default();
        let mut events = EventLog::default();
        let start = turnaround(&mut boards);
        let toggle = |boards: &mut Boards| {
            crate::ui::move_clocks(
                Source::Person,
                &s1,
                &song,
                vec![(id("song"), crate::controls::ClockMove::Toggle)],
                boards,
            );
        };

        // The person pauses it in the frame of the wrap, after the frame's cues ran and before the wrap's cue did: it
        // stands where the frame showed it, before the wrap, and not past it, where the cue would never run.
        cue(&mut boards, &mut events, secs(start, 0.4));
        toggle(&mut boards);
        assert!(!turned(&boards).1);
        assert!(close(turned(&boards).0, 47.9), "{:?}", turned(&boards));
        cue(&mut boards, &mut events, secs(start, 2.0));
        assert!(close(turned(&boards).0, 47.9), "{:?}", turned(&boards));
        // Played again, it passes the wrap, and the cue there seeks the turnaround's start.
        toggle(&mut boards);
        cue(&mut boards, &mut events, secs(start, 2.2));
        assert!(turned(&boards).1);
        assert!(close(turned(&boards).0, 32.0), "{:?}", turned(&boards));
        // So does an archive, which pauses the board's clocks, in the frame of the next wrap.
        boards
            .move_clock(
                &s1,
                &song,
                &id("song"),
                Some(47.5),
                None,
                boards.clock_time(),
            )
            .unwrap();
        cue(&mut boards, &mut events, secs(start, 2.6));
        assert!(boards.archive(&s1, &song, true).unwrap());
        assert!(!turned(&boards).1);
        assert!(close(turned(&boards).0, 47.9), "{:?}", turned(&boards));
    }

    /// The pieces of a board that sounds: the session `s1`'s board `song`, with the sound items `tick`, a click, and
    /// `accent`, a click at 3,000 Hz, the clock `song` of `wire`, whose tempo may follow the value `bpm`, which starts
    /// at `bpm`, its sounds played by `output`, sound allowed on it by the settings when `allowed`.
    mod sounding {
        use std::time::{Duration, Instant};

        use serde_json::json;
        use symbios_canvas_protocol::{HeldItem, Id, Item, Keys, SoundSettings, State, StateValue};

        use crate::boards::{Boards, Document};
        use crate::control::tests::TestDir;
        use crate::events::EventLog;
        use crate::items;
        use crate::sound::{Output, Sounds};
        use crate::store::Store;

        pub fn id(name: &str) -> Id {
            Id::new(name).unwrap()
        }

        /// The sound item `name`: a click at `hz`.
        fn click(store: &Store, name: &str, hz: f64) -> HeldItem {
            let item: Item = serde_json::from_value(json!({"id": name, "content": {
                "kind": "sound", "tone": {"shape": "click", "hz": hz}
            }}))
            .unwrap();
            items::keep(store, &item).unwrap()
        }

        /// The document of the board, with the clock `wire`.
        pub fn document(dir: &TestDir, wire: serde_json::Value, bpm: f64) -> Document {
            let store = Store::open(&dir.join("store"), 1 << 20).unwrap();
            Document {
                title: "Song".into(),
                items: vec![
                    click(&store, "tick", 2000.0),
                    click(&store, "accent", 3000.0),
                ],
                layout: None,
                state: State::from([(id("bpm"), StateValue::Number(bpm))]),
                keys: Keys::default(),
                when: Vec::new(),
                clocks: serde_json::from_value(json!({"song": wire})).unwrap(),
                tracks: Vec::new(),
                transitions: Vec::new(),
            }
        }

        pub fn board(
            dir: &TestDir,
            wire: serde_json::Value,
            bpm: f64,
            output: Box<dyn Output>,
            allowed: bool,
        ) -> (Boards, EventLog) {
            let mut boards = Boards::default();
            let settings = if allowed {
                SoundSettings::Allowed
            } else {
                SoundSettings::BoardByBoard
            };
            boards.sounds = Sounds::new(output, settings);
            boards
                .apply(&id("s1"), &id("song"), document(dir, wire, bpm), false)
                .unwrap();
            (boards, EventLog::default())
        }

        /// How the frames come: every `Some` apart, with a few milliseconds more now and then, as a window in front
        /// draws them; or, with `None`, only at each wake the canvas asks for, each `late` after it, as while the
        /// window is minimized.
        pub struct Frames {
            pub every: Option<Duration>,
            pub late: Duration,
        }

        impl Frames {
            /// The frame after one at `at`, for `boards`.
            pub fn after(&self, at: Instant, boards: &Boards, seed: &mut u64) -> Instant {
                *seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                let wobble = Duration::from_micros((*seed >> 33) % 4_000);
                match self.every {
                    Some(every) => at + every + wobble,
                    None => {
                        let woken = [boards.next_cue(), boards.sounds.next_wake()]
                            .into_iter()
                            .flatten()
                            .min()
                            .unwrap_or(at + Duration::from_secs(3600));
                        (woken + self.late).max(at + Duration::from_millis(1))
                    }
                }
            }
        }
    }

    /// An output that keeps the instant of each play it was asked to place, and counts those it was asked to play at
    /// once.
    #[derive(Clone, Default)]
    struct Placings {
        placed: std::sync::Arc<std::sync::Mutex<Vec<(Instant, crate::sound::Handle)>>>,
        played: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl crate::sound::Output for Placings {
        fn play(&mut self, _: crate::sound::Playable, _: crate::sound::Handle, _: Instant) {
            self.played
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }

        fn place(
            &mut self,
            _: crate::sound::Playable,
            handle: crate::sound::Handle,
            placement: crate::sound::Placement,
        ) {
            self.placed.lock().unwrap().push((placement.at, handle));
        }

        fn horizon(&self, now: Instant) -> Option<Instant> {
            crate::sound::silent_horizon(now)
        }

        fn close(&mut self) {}

        fn device(&self) -> symbios_canvas_protocol::SoundDevice {
            symbios_canvas_protocol::SoundDevice::Open
        }
    }

    impl Placings {
        fn instants(&self) -> Vec<Instant> {
            self.placed
                .lock()
                .unwrap()
                .iter()
                .map(|(at, _)| *at)
                .collect()
        }

        fn handle(&self, at: usize) -> crate::sound::Handle {
            self.placed.lock().unwrap()[at].1.clone()
        }

        fn played(&self) -> usize {
            self.played.load(std::sync::atomic::Ordering::Relaxed)
        }
    }

    /// One frame of the canvas at `at`, as its systems run in it: the sounds' tick and the cues due first, and the
    /// placing ahead at its end.
    fn frame(boards: &mut Boards, events: &mut EventLog, at: Instant) {
        boards.sounds.tick(at);
        cue(boards, events, at);
        boards.place_ahead(at);
    }

    /// How far apart two instants are, in nanoseconds.
    fn apart_ns(one: Instant, other: Instant) -> u128 {
        one.checked_duration_since(other)
            .or_else(|| other.checked_duration_since(one))
            .unwrap_or_default()
            .as_nanos()
    }

    #[test]
    fn a_cues_plays_are_placed_at_their_beats_instants_whatever_the_frames_and_none_starts_in_a_frame()
     {
        use crate::control::tests::TestDir;
        use sounding::{Frames, board, id};

        let dir = TestDir::new("clocks-placed");
        // A bar of four that loops, its first beat's cue apart from the others'.
        let wire = json!({"tempo": {"value": "bpm"}, "loop": [0, 4], "cues": [
            {"at": 0, "do": [{"sound": "accent", "transport": "play"}]},
            {"every": 1, "from": 1, "do": [{"sound": "tick", "transport": "toggle"}, {"send": "beat"}]}
        ]});
        for bpm in [60.0, 120.0, 208.0] {
            for (how, frames) in [
                (
                    "in front",
                    Frames {
                        every: Some(Duration::from_micros(16_667)),
                        late: Duration::ZERO,
                    },
                ),
                (
                    "minimized",
                    Frames {
                        every: None,
                        late: Duration::from_micros(41_500),
                    },
                ),
            ] {
                let output = Placings::default();
                let (mut boards, mut events) =
                    board(&dir, wire.clone(), bpm, Box::new(output.clone()), true);
                let start = Instant::now();
                boards
                    .move_clock(
                        &id("s1"),
                        &id("song"),
                        &id("song"),
                        None,
                        Some(Transport::Play),
                        start,
                    )
                    .unwrap();
                boards.place_ahead(start);
                let (mut at, mut seed, mut least_ahead) = (start, 11, Duration::MAX);
                let until = start + Duration::from_secs(6);
                while at < until {
                    let before = output.instants().len();
                    let next = frames.after(at, &boards, &mut seed);
                    at = next;
                    frame(&mut boards, &mut events, at);
                    for placed in &output.instants()[before..] {
                        least_ahead = least_ahead.min(placed.saturating_duration_since(at));
                    }
                }
                let beat = 60.0 / bpm;
                let placed = output.instants();
                let mut worst = 0;
                for (k, placed) in placed.iter().enumerate() {
                    #[allow(clippy::cast_precision_loss)]
                    let due = start + Duration::from_secs_f64(k as f64 * beat);
                    worst = worst.max(apart_ns(*placed, due));
                }
                eprintln!(
                    "{bpm} beats a minute, {how}: {} plays placed, each within {worst} ns of its beat, the least \
                     {:.1} ms ahead of it",
                    placed.len(),
                    least_ahead.as_secs_f64() * 1000.0
                );
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let beats = (6.0 / beat) as usize;
                assert!(
                    placed.len() > beats,
                    "{bpm} {how}: every beat placed, in its order"
                );
                assert!(worst <= 1_000, "{bpm} {how}: {worst} ns from the beat");
                assert_eq!(
                    output.played(),
                    0,
                    "{bpm} {how}: no cue's play starts in its frame"
                );
                // Every pass ran its other actions in its frame: a `send` a beat but the bar's first.
                let sends = events.page(&id("s1"), 0, None).events.len();
                assert!(sends + 2 >= beats * 3 / 4, "{bpm} {how}: {sends} sends");
            }
        }
    }

    #[test]
    fn a_pause_a_seek_a_change_of_tempo_or_of_loop_takes_back_what_was_placed_past_it() {
        use crate::control::tests::TestDir;
        use sounding::{board, document, id};

        let dir = TestDir::new("clocks-taken-back");
        let (s1, song) = (id("s1"), id("song"));
        // At 60 beats a minute, a cue each 0.2 beats: two passes, at 0 and 0.2 s, within the look ahead.
        let wire = json!({"tempo": {"value": "bpm"}, "loop": [0, 16], "cues": [
            {"every": 0.2, "do": [{"sound": "tick", "transport": "play"}]}
        ]});
        let output = Placings::default();
        let (mut boards, _) = board(&dir, wire.clone(), 60.0, Box::new(output.clone()), true);
        let start = Instant::now();
        let at = |secs: f64| start + Duration::from_secs_f64(secs);
        let play = |boards: &mut Boards, when: Instant| {
            boards
                .move_clock(&s1, &song, &song, None, Some(Transport::Play), when)
                .unwrap();
            boards.place_ahead(when);
        };

        play(&mut boards, start);
        assert_eq!(output.instants(), [start, at(0.2)]);
        // A pause at 0.1 s takes back the pass at 0.2 s; the one at 0 has started.
        boards
            .move_clock(&s1, &song, &song, None, Some(Transport::Pause), at(0.1))
            .unwrap();
        assert!(!output.handle(0).stopped());
        assert!(output.handle(1).stopped());
        boards.place_ahead(at(0.11));
        assert_eq!(output.instants().len(), 2, "a paused clock places nothing");

        // Played again from 0.1 at 1 s: the pass at 0.2 at 1.1 s; a seek to 10 at 1.05 s takes it back, and places
        // from 10 at once.
        play(&mut boards, at(1.0));
        assert_eq!(output.instants()[2], at(1.1));
        boards
            .move_clock(&s1, &song, &song, Some(10.0), None, at(1.05))
            .unwrap();
        assert!(output.handle(2).stopped());
        boards.place_ahead(at(1.05));
        assert_eq!(output.instants()[3..], [at(1.05), at(1.25)]);

        // A stop of the tick at 1.1 s, as the first has started, stops it and takes back the pass at 1.25 s, which the
        // end of the frame places again: a stop ends what plays, not the beats to come.
        boards.sounds.tick(at(1.06));
        let tick = boards.find(&s1, &song).unwrap().items[0].clone();
        assert_eq!(tick.id, id("tick"));
        boards.sounds.ask(
            (Source::Agent, false),
            (&s1, &song),
            &tick,
            SoundTransport::Stop,
            at(1.1),
        );
        assert!(output.handle(3).stopped() && output.handle(4).stopped());
        boards.place_ahead(at(1.1));
        assert_eq!(output.instants()[5..], [at(1.25)]);

        // A change of tempo, made now, takes back what is placed past now, and places it again at the new tempo.
        let now = Instant::now();
        boards
            .move_clock(&s1, &song, &song, Some(0.0), None, now)
            .unwrap();
        boards.place_ahead(now);
        let placed = output.instants().len();
        assert_eq!(
            output.instants()[placed - 2..],
            [now, now + Duration::from_millis(200)]
        );
        let values = State::from([(id("bpm"), StateValue::Number(30.0))]);
        boards.set_state(&s1, &song, &values).unwrap();
        let changed = Instant::now();
        assert!(
            changed < now + Duration::from_millis(200),
            "the test ran in time"
        );
        assert!(
            output.handle(placed - 1).stopped(),
            "taken back at the change"
        );
        assert!(!output.handle(placed - 2).stopped());
        boards.place_ahead(changed + Duration::from_millis(300));
        // The clock ran at 60 beats a minute from `now` to the change, and at 30 from there: the pass at 0.2 comes
        // 0.4 s after `now`, less the time to the change.
        let again = output.instants()[placed];
        let due = now + Duration::from_millis(400) - (changed - now);
        assert!(
            apart_ns(again, due) <= 1_000 + (changed - now).as_nanos(),
            "the pass at 0.2 beats again, at 30 beats a minute: {:?} from {:?}",
            again - now,
            due - now
        );

        // A new loop, as a document declares the clock anew, takes back what is placed.
        let placed = output.instants().len();
        let mut looped = wire.clone();
        looped["loop"] = json!([0, 8]);
        boards
            .apply(&s1, &song, document(&dir, looped, 30.0), false)
            .unwrap();
        assert!(output.handle(placed - 1).stopped());
    }

    #[test]
    fn a_board_not_allowed_places_nothing_its_cues_ask_in_their_frames_and_nothing_wakes_it_early()
    {
        use crate::control::tests::TestDir;
        use sounding::{board, id};

        let dir = TestDir::new("clocks-not-allowed");
        let (s1, song) = (id("s1"), id("song"));
        let wire = json!({"tempo": 60, "cues": [{"every": 1, "do": [{"sound": "tick", "transport": "play"}]}]});
        let output = Placings::default();
        let (mut boards, mut events) = board(&dir, wire, 60.0, Box::new(output.clone()), false);
        let start = Instant::now();
        boards
            .move_clock(&s1, &song, &song, None, Some(Transport::Play), start)
            .unwrap();
        boards.place_ahead(start);
        assert_eq!(
            boards.next_cue(),
            Some(start),
            "the cue at 0, not a placing"
        );
        for at in [0.01, 1.01, 2.01] {
            frame(
                &mut boards,
                &mut events,
                start + Duration::from_secs_f64(at),
            );
        }
        assert!(output.instants().is_empty());
        assert_eq!(output.played(), 0, "refused in its frame");
        assert!(boards.sounds.asks(&s1, &song));
        assert_eq!(
            boards.next_cue(),
            Some(start + Duration::from_secs(3)),
            "the next cue wakes it, and nothing before"
        );
    }

    #[test]
    fn a_press_that_plays_a_click_and_starts_its_clock_allows_sound_and_sounds_once_as_it_starts() {
        use crate::actions::{self, Budget};
        use crate::control::tests::TestDir;
        use crate::sound::Silent;
        use sounding::{board, id};

        let dir = TestDir::new("clocks-start");
        let (s1, song) = (id("s1"), id("song"));
        // A metronome at 120 beats a minute, four beats a bar, as `canvas guitar metronome` writes it.
        let wire = json!({"tempo": {"value": "bpm"}, "loop": [0, 4], "cues": [
            {"at": 0, "do": [{"sound": "accent", "transport": "play"}]},
            {"every": 1, "from": 1, "do": [{"sound": "tick", "transport": "play"}]}
        ]});
        let silent = Silent::default();
        let (mut boards, mut events) = board(&dir, wire, 120.0, Box::new(silent.clone()), false);
        let start: Vec<actions::Run> = vec![actions::Run {
            trigger: Trigger::Item {
                item: id("start"),
                label: Some("Start".into()),
                point: None,
                shape: None,
                link: None,
                picked: None,
            },
            actions: serde_json::from_value(json!([
                {"clock": "song", "seek": 0, "transport": "play"},
                {"sound": "accent", "transport": "play"}
            ]))
            .unwrap(),
        }];
        let pressed = Instant::now();
        actions::perform(
            Source::StandIn,
            &s1,
            &song,
            &start,
            &mut Budget::default(),
            &mut boards,
            &mut events,
        );
        assert!(boards.sounds.allowed(&s1, &song), "the press allows sound");
        let mut at = Instant::now();
        boards.place_ahead(at);
        let until = at + Duration::from_millis(4_200);
        while at < until {
            at += Duration::from_micros(16_667);
            frame(&mut boards, &mut events, at);
        }

        let heard = silent.heard();
        let accent = |what: &crate::sound::Played| what.to_string().contains("3000 Hz");
        let at_once: Vec<_> = heard.iter().filter(|heard| !heard.placed).collect();
        assert_eq!(
            at_once.len(),
            1,
            "the press's click alone plays at once: {heard:?}"
        );
        assert!(accent(&at_once[0].what));
        let placed: Vec<_> = heard.iter().filter(|heard| heard.placed).collect();
        // Beats 1 to 8: the first beat is the press's click, and is not placed again.
        let first_tick = placed[0].at;
        let beat0 = first_tick - Duration::from_millis(500);
        assert!(at_once[0].at >= beat0 && at_once[0].at < pressed + Duration::from_millis(100));
        let beats: Vec<(u128, bool)> = placed
            .iter()
            .map(|heard| {
                (
                    heard.at.duration_since(beat0).as_nanos(),
                    accent(&heard.what),
                )
            })
            .collect();
        assert_eq!(
            beats[..8],
            [
                (500_000_000, false),
                (1_000_000_000, false),
                (1_500_000_000, false),
                (2_000_000_000, true),
                (2_500_000_000, false),
                (3_000_000_000, false),
                (3_500_000_000, false),
                (4_000_000_000, true),
            ]
        );
    }

    /// A board whose clock plays `tick` at each beat at 120 beats a minute from 1 s before `now` and `ahead`, so that
    /// its third beat, at 1 s, comes `ahead` after `now`: a frame between its second beat and its third has run the
    /// first two, and the frame at `now` has placed the third. The board, its output, and that beat's instant.
    fn beat_ahead(
        dir: &crate::control::tests::TestDir,
        wire: &serde_json::Value,
        ahead: Duration,
        now: Instant,
    ) -> (Boards, EventLog, Placings, Instant) {
        use sounding::{board, id};

        let output = Placings::default();
        let (mut boards, mut events) =
            board(dir, wire.clone(), 120.0, Box::new(output.clone()), true);
        let start = now + ahead - Duration::from_secs(1);
        boards
            .move_clock(
                &id("s1"),
                &id("song"),
                &id("song"),
                None,
                Some(Transport::Play),
                start,
            )
            .unwrap();
        // The first two beats run late in a frame of their own, and play at once. Run in the frame at `now`, they would
        // play at its instant (canvas #89), which at `ahead` 0 is the third beat's, and the third would be their
        // sound ([`crate::sound::Placing::Same`]).
        frame(&mut boards, &mut events, start + Duration::from_millis(700));
        frame(&mut boards, &mut events, now);
        let beat = start + Duration::from_secs(1);
        assert_eq!(output.instants(), [beat], "the third beat placed");
        (boards, events, output, beat)
    }

    /// How often the beat placed first sounds, as the device plays it: once when it is kept, or when it was cut once
    /// the device had computed it, as it was in its buffer, `committed`; and once more for each play placed after it.
    fn sounded(output: &Placings, committed: bool) -> usize {
        usize::from(!output.handle(0).stopped() || committed) + output.instants().len() - 1
    }

    #[test]
    fn what_the_device_computed_is_committed_a_change_of_tempo_or_a_stop_near_a_beat_sounds_it_once()
     {
        use crate::control::tests::TestDir;
        use crate::sound::SILENT_REQUEST;
        use sounding::{document, id};

        let dir = TestDir::new("clocks-committed");
        let (s1, song) = (id("s1"), id("song"));
        let wire = json!({"tempo": {"value": "bpm"}, "cues": [{"every": 1, "do": [{"sound": "tick", "transport": "play"}]}]});
        for ms in (0..=60).step_by(5) {
            let ahead = Duration::from_millis(ms);

            // A change of tempo, `ahead` before the beat: as the board's values change at once, in real time.
            let (mut boards, _, output, beat) = beat_ahead(&dir, &wire, ahead, Instant::now());
            let changed = Instant::now();
            let values = State::from([(id("bpm"), StateValue::Number(130.0))]);
            boards.set_state(&s1, &song, &values).unwrap();
            boards.place_ahead(Instant::now());
            let committed = beat < changed + SILENT_REQUEST;
            assert!(
                !committed || !output.handle(0).stopped(),
                "{ms} ms: a change of tempo never cuts what the device computed"
            );
            assert_eq!(sounded(&output, committed), 1, "{ms} ms: a change of tempo");

            // A stop of the item by the agent, `ahead` before the beat.
            let now = Instant::now();
            let (mut boards, _, output, beat) = beat_ahead(&dir, &wire, ahead, now);
            let tick = boards.find(&s1, &song).unwrap().items[0].clone();
            boards.sounds.ask(
                (Source::Agent, false),
                (&s1, &song),
                &tick,
                SoundTransport::Stop,
                now,
            );
            boards.place_ahead(now);
            let committed = beat < now + SILENT_REQUEST;
            assert!(
                !committed || beat <= now || !output.handle(0).stopped(),
                "{ms} ms: a stop before the beat never cuts what the device computed"
            );
            assert_eq!(sounded(&output, committed), 1, "{ms} ms: a stop");

            // The clock declared anew, as a new loop does, in real time: its new epoch places the beat no second time,
            // and its frame does not play it.
            let (mut boards, mut events, output, beat) =
                beat_ahead(&dir, &wire, ahead, Instant::now());
            let changed = Instant::now();
            let mut looped = wire.clone();
            looped["loop"] = json!([0, 64]);
            boards
                .apply(&s1, &song, document(&dir, looped, 120.0), false)
                .unwrap();
            boards.place_ahead(Instant::now());
            let committed = beat < changed + SILENT_REQUEST;
            let played = output.played();
            frame(&mut boards, &mut events, beat + Duration::from_millis(10));
            assert!(
                !committed || !output.handle(0).stopped(),
                "{ms} ms: a clock declared anew never cuts what the device computed"
            );
            assert_eq!(
                sounded(&output, committed),
                1,
                "{ms} ms: a clock declared anew"
            );
            assert_eq!(output.played(), played, "{ms} ms: its frame passes over it");
        }

        // A pause inside the horizon cuts the beat, and nothing is placed again.
        let now = Instant::now();
        let (mut boards, _, output, _) = beat_ahead(&dir, &wire, Duration::from_millis(20), now);
        boards
            .move_clock(&s1, &song, &song, None, Some(Transport::Pause), now)
            .unwrap();
        boards.place_ahead(now);
        assert!(output.handle(0).stopped());
        assert_eq!(output.instants().len(), 1);
    }

    #[test]
    fn placing_stops_at_the_first_pass_of_a_cue_that_moves_its_own_clock() {
        use crate::control::tests::TestDir;
        use sounding::{board, id};

        let dir = TestDir::new("clocks-moving-cue");
        let (s1, song) = (id("s1"), id("song"));
        let start = Instant::now();
        let at = |secs: f64| start + Duration::from_secs_f64(secs);
        let frames = |boards: &mut Boards, events: &mut EventLog, until: f64| {
            let mut secs = 0.0;
            while secs < until {
                secs += 1.0 / 60.0;
                frame(boards, events, at(secs.min(until)));
            }
        };
        let play = |boards: &mut Boards| {
            boards
                .move_clock(&s1, &song, &song, None, Some(Transport::Play), start)
                .unwrap();
            boards.place_ahead(start);
        };

        // A cue at beat 4 that seeks to 0, before a cue each beat that plays: nothing is placed past beat 4.
        let seeks = json!({"tempo": 60, "cues": [
            {"at": 4, "do": [{"clock": "song", "seek": 0}]},
            {"every": 1, "do": [{"sound": "tick", "transport": "play"}]}
        ]});
        let output = Placings::default();
        let (mut boards, mut events) = board(&dir, seeks, 60.0, Box::new(output.clone()), true);
        play(&mut boards);
        frames(&mut boards, &mut events, 3.99);
        assert_eq!(output.instants(), [at(0.0), at(1.0), at(2.0), at(3.0)]);
        assert_eq!(
            boards.next_cue(),
            Some(at(4.0)),
            "the seek's own cue wakes it, and no placing before"
        );
        assert_eq!(output.played(), 0);

        // A cue that pauses at beat 8, and a sound at 8.25: none is placed at 8.25.
        let pauses = json!({"tempo": 60, "cues": [
            {"at": 8, "do": [{"clock": "song", "transport": "pause"}]},
            {"at": 8.25, "do": [{"sound": "tick", "transport": "play"}]}
        ]});
        let output = Placings::default();
        let (mut boards, mut events) = board(&dir, pauses, 60.0, Box::new(output.clone()), true);
        play(&mut boards);
        frames(&mut boards, &mut events, 7.99);
        assert_eq!(boards.next_cue(), Some(at(8.0)));
        frames(&mut boards, &mut events, 9.0);
        assert!(output.instants().is_empty());
        assert_eq!(output.played(), 0);
    }

    #[test]
    fn a_stop_a_cue_runs_acts_as_of_its_beat_and_leaves_the_play_placed_on_it() {
        use crate::control::tests::TestDir;
        use sounding::{board, id};

        let dir = TestDir::new("clocks-cue-stop");
        let (s1, song) = (id("s1"), id("song"));
        let tick = id("tick");
        for (how, wire, late) in [
            (
                "[stop, play] in one cue",
                json!({"tempo": 60, "cues": [
                    {"every": 1, "do": [{"sound": "tick", "transport": "stop"}, {"sound": "tick", "transport": "play"}]}
                ]}),
                Duration::from_millis(10),
            ),
            (
                "a stop's cue before a play's on one beat, run late in its frame",
                json!({"tempo": 60, "cues": [
                    {"every": 1, "do": [{"sound": "tick", "transport": "stop"}]},
                    {"every": 1, "do": [{"sound": "tick", "transport": "play"}]}
                ]}),
                Duration::from_millis(25),
            ),
        ] {
            let output = Placings::default();
            let (mut boards, mut events) = board(&dir, wire, 60.0, Box::new(output.clone()), true);
            let start = Instant::now();
            boards
                .move_clock(&s1, &song, &song, None, Some(Transport::Play), start)
                .unwrap();
            boards.place_ahead(start);
            for beat in 0..3u32 {
                let on = start + Duration::from_secs(beat.into());
                if beat > 0 {
                    frame(&mut boards, &mut events, on - Duration::from_millis(200));
                }
                frame(&mut boards, &mut events, on + late);
                assert!(
                    boards.sounds.sounding(&s1, &song, &tick),
                    "{how}: beat {beat} sounds"
                );
                let index = usize::try_from(beat).unwrap();
                assert!(
                    !output.handle(index).stopped(),
                    "{how}: beat {beat} is not stopped"
                );
                assert_eq!(
                    output.instants().len(),
                    index + 1,
                    "{how}: beat {beat} placed once"
                );
            }
            assert_eq!(output.played(), 0, "{how}: nothing plays again in a frame");
        }
    }

    #[test]
    fn a_stop_just_after_or_before_a_beat_leaves_it_sounding_at_most_once_and_the_next_beats_on_time()
     {
        use crate::control::tests::TestDir;
        use sounding::{board, id};

        let dir = TestDir::new("clocks-stop-near");
        let (s1, song) = (id("s1"), id("song"));
        let wire = json!({"tempo": 60, "cues": [{"every": 1, "do": [{"sound": "tick", "transport": "play"}]}]});
        for stop in [1.01, 0.97] {
            let output = Placings::default();
            let (mut boards, mut events) =
                board(&dir, wire.clone(), 60.0, Box::new(output.clone()), true);
            let start = Instant::now();
            let at = |secs: f64| start + Duration::from_secs_f64(secs);
            boards
                .move_clock(&s1, &song, &song, None, Some(Transport::Play), start)
                .unwrap();
            boards.place_ahead(start);
            frame(&mut boards, &mut events, at(0.8));
            assert_eq!(output.instants(), [at(0.0), at(1.0)]);
            // The agent stops the tick, before a frame looks.
            let tick = boards.find(&s1, &song).unwrap().items[0].clone();
            boards.sounds.ask(
                (Source::Agent, false),
                (&s1, &song),
                &tick,
                SoundTransport::Stop,
                at(stop),
            );
            boards.place_ahead(at(stop));
            assert_eq!(
                output.handle(1).stopped(),
                stop > 1.0,
                "a stop at {stop} s stops the beat only once it sounds"
            );
            let mut secs = stop;
            while secs < 3.1 {
                secs += 1.0 / 60.0;
                frame(&mut boards, &mut events, at(secs));
            }
            assert_eq!(
                output.instants(),
                [at(0.0), at(1.0), at(2.0), at(3.0)],
                "a stop at {stop} s: the beat at 1 s placed once, the next on time"
            );
            assert_eq!(
                output.played(),
                0,
                "a stop at {stop} s: no frame plays it again"
            );
        }
    }

    #[test]
    fn the_next_cue_lies_ahead_across_the_end_of_a_loop() {
        let start = Instant::now();
        let song = clock(json!({"tempo": 60, "loop": [2, 6], "cues": [
            {"at": 3, "do": [{"send": "three"}]}
        ]}));
        let mut run = playing(&song, 0.0, start);

        assert_eq!(run.next_cue(&song), Some(secs(start, 3.0)));
        run.due(&song, secs(start, 3.5));
        // From 3.5 on: to 6, wrapped to 2, and on to 3.
        assert_eq!(run.next_cue(&song), Some(secs(start, 7.0)));
        run.due(&song, secs(start, 7.5));
        assert_eq!(run.next_cue(&song), Some(secs(start, 11.0)));
        let quiet = clock(json!({"loop": [0, 2], "cues": [{"at": 5, "do": [{"send": "x"}]}]}));
        assert_eq!(playing(&quiet, 0.0, start).next_cue(&quiet), None);
    }
}
