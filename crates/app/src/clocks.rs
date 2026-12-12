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

use std::thread;
use std::time::{Duration, Instant};

use bevy::log::{debug, warn};
use bevy::prelude::{Res, ResMut, Resource};
use symbios_canvas_protocol::MAX_CUES_A_FRAME;
use symbios_canvas_protocol::clock::{Clock, ClockNow, Cue, CueAt, Transport};

use crate::actions::{self, Budget, Run as Actions, Trigger};
use crate::boards::{Boards, Source};
use crate::control::Waker;
use crate::events::EventLog;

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
}

/// The cues a playing clock passed since they last ran ([`Run::due`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Due {
    /// The cues to run, each by its place among the clock's cues with the beat it passed, in the order passed, at
    /// most [`MAX_CUES_A_FRAME`].
    pub cues: Vec<(usize, f64)>,
    /// How many more it passed, which are passed over.
    pub passed_over: u64,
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
        }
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
        self.landed_by = None;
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
            return Due::default();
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
            due.cues
                .retain(|&(cue, at)| cue != index || (at - landed).abs() > LANDED_NEAR);
        }
        self.checked = travel;
        due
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
    let Some((from, to)) = looped else {
        take(cues, start, end, &mut due);
        return due;
    };
    if start < to {
        take(cues, start, end.min(to), &mut due);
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
        take(cues, at, until, &mut due);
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
/// long as it holds fewer than [`MAX_CUES_A_FRAME`]; the rest are counted.
fn take(cues: &[Cue], start: f64, end: f64, due: &mut Due) {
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

/// The time the thread that wakes the canvas for the next cue waits for, so that one waits at a time.
#[derive(Resource, Debug, Default)]
pub struct Cueing {
    waking: Option<Instant>,
}

/// Runs, at the start of each frame, the cues each playing clock of every board passed since they last ran
/// ([`Run::due`]): each as a list of actions of its own, set off by the clock, its `send`s with the clock and the
/// cue's beat, and then the board's `when`s its changes set off, each cue within a [`Budget`] of its own. Cues a late
/// frame passed past [`MAX_CUES_A_FRAME`] a clock do not run, and the log says how many; once a cue plays, pauses or
/// seeks its own clock, the cues after it in the frame do not run either.
pub fn run_cues(mut boards: ResMut<Boards>, mut events: ResMut<EventLog>) {
    cue(&mut boards, &mut events, Instant::now());
}

/// Runs the cues every playing clock passed up to `now`, as [`run_cues`] says.
fn cue(boards: &mut Boards, events: &mut EventLog, now: Instant) {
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
        for (index, at) in due.cues {
            if boards.clock_moves(&session, &board, &clock) != Some(moves) {
                debug!(
                    "board {session}/{board}: a cue of the clock `{clock}` moved it, and the cues after it in the \
                     frame do not run"
                );
                break;
            }
            let Some(cue) = boards
                .find(&session, &board)
                .and_then(|found| found.clocks.get(&clock))
                .and_then(|declared| declared.cues.get(index))
            else {
                break;
            };
            let run = Actions {
                trigger: Trigger::Cue {
                    clock: clock.clone(),
                    index,
                    at,
                },
                actions: cue.actions.clone(),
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

/// Wakes the canvas, at the end of each frame, through `waker`, at the next cue of every playing clock of every
/// board, as an idle canvas draws no frame of its own: a thread sleeps until then, and at least [`SOONEST_WAKE`].
/// One at a time: none starts while one that wakes the canvas by then still sleeps, and the frame it wakes looks
/// again.
pub fn wake_for_cues(boards: Res<Boards>, mut cueing: ResMut<Cueing>, waker: Res<Waker>) {
    let Some(at) = boards.next_cue() else {
        return;
    };
    let now = Instant::now();
    let at = at.max(now + SOONEST_WAKE);
    if cueing
        .waking
        .is_some_and(|waking| waking > now && waking <= at)
    {
        return;
    }
    let wake = waker.clone();
    let spawned = thread::Builder::new()
        .name("cue-due".into())
        .spawn(move || {
            thread::sleep(at.saturating_duration_since(Instant::now()));
            wake.wake();
        });
    match spawned {
        Ok(_) => cueing.waking = Some(at),
        Err(error) => {
            warn!("nothing wakes the canvas for the next cue; the next call or input does: {error}")
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use symbios_canvas_protocol::Id;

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
        assert_eq!(due, Due::default());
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
        // Each send as (by, what, clock, at, when).
        type Sent = (By, String, Option<String>, Option<f64>, Option<String>);
        let sent: Vec<Sent> = page
            .events
            .iter()
            .map(|event| match &event.what {
                EventKind::Send {
                    what,
                    clock,
                    at,
                    when,
                    ..
                } => (
                    event.by,
                    what.to_string(),
                    clock.as_ref().map(ToString::to_string),
                    *at,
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
