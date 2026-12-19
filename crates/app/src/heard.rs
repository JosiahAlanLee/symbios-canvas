//! Sent and heard (canvas #46): what a board shows the person of whether what they sent has reached the agent, and
//! whether the agent is listening (docs/plan.md, "How fast each thing reacts": a wait is never mistaken for a fault).
//!
//! An event is read once the canvas has given it to its session's agent, and it gives an event only once its line was
//! written to the agent's connection: in the page an `events` call answers, once the connection wrote the answer, or
//! as a line a watch's connection wrote, the events it was handed as it began included. Not when a page is made, nor
//! when a line is handed to the connection's thread. The socket's buffer is the limit of what the canvas can know:
//! "read" means written to the agent's connection, and says no more. A page or a watch gives the events it carried,
//! from the first to the last; a `since` on its own is no claim. A page asked for as a peek gives none: `canvas say
//! --wait` and `canvas ask --wait` peek while they look for the answer, and then read the answer alone, so that the
//! events they read past without printing them stay unread. The canvas keeps, per session, the numbers of the events
//! it gave, as merged ranges ([`Ranges`]), on disk beside the session's log ([`crate::events::EventLog`]).
//!
//! A session listens while a watch of it is open, while an `events` call of it waits, and for [`LISTEN_AFTER`] after
//! it last looked, so that an agent that reads in a loop does not flicker to "not listening" between two calls. It
//! looks in each `events` answer its connection wrote, a peek's and the empty page a call's connection answers at the
//! call's deadline included, in the lines a watch's connection wrote, and as a watch ends. A call or a watch whose
//! client has gone counts no more. When it last looked is kept in memory only.
//!
//! Between "read" and the answer, a session's agent says that it is at work, and on what, with `working` (canvas
//! #79): a line of its own, which the canvas shows as the agent's words and keeps in memory only. It goes with the
//! session's next change, which the work it named has become, with a call that replaces it or takes it back, and by
//! itself once [`WORK_STANDS`] times the seconds the agent expected have passed.
//!
//! The window shows it on the board in front ([`Heard`]): on the line under the board's title, in words
//! ([`Heard::words`]), the agent's own last; on each item whose press, click, Enter or choice made the person's latest send, a small ring
//! while that event is unread, and a check for [`CHECK_FOR`] once it is read ([`draw_mark`]): just before the first
//! line of its title, in the room the title of an item that is no control but sends keeps free for it there
//! ([`MARK_ROOM`]), and at the top right corner of a control, or of what an item without a title draws; and on each
//! of the person's chat entries and notes, "sent" or "read" ([`Heard::receipt`]). A mark
//! and a receipt are shown only for an event the log still keeps, and a receipt only when the event the log keeps
//! under the entry's or the note's number is that entry's or that note's own ([`Owned`]): a log that let the event
//! go, or that started anew, as when it was set aside, says nothing of it. The stand-in's page draws them as the
//! window does. A snapshot draws none of them: they say how the board stands with its agent now, not what the board
//! is.

use std::collections::HashMap;
use std::time::Duration;

use bevy_egui::egui;
use serde::{Deserialize, Serialize};
use symbios_canvas_protocol::{Id, Working};

use crate::boards::{Board, Source};
use crate::clock;

/// How long a session listens after it last looked: an `events` call of it answered, or run out of its wait, a line of
/// a watch of it, or a watch of it that ended.
pub const LISTEN_AFTER: Duration = Duration::from_secs(10);

/// How long an item shows its check once its send is read.
pub const CHECK_FOR: Duration = Duration::from_secs(3);

/// How many times the seconds an agent expects to work its line that it is at work stands (canvas #79): twice, so
/// that work that takes a little longer than expected still shows, and a line whose agent has gone does not stay.
pub const WORK_STANDS: u32 = 2;

/// The radius of the patch a ring or a check is drawn on, in points.
pub(crate) const MARK_RADIUS: f32 = 5.5;

/// The radius of a ring, in points.
pub(crate) const RING_RADIUS: f32 = 3.0;

/// The width of a ring's line, and of a check's, in points.
const MARK_STROKE: f32 = 1.5;

/// Where a mark's centre is from the top right corner of what it marks, in points: on the corner, a little inside, so
/// that it covers little of a button's label and is seldom cut at the edge of what holds the item.
const MARK_OFF: egui::Vec2 = egui::vec2(-1.5, 1.5);

/// The room between the patch of the mark before a title's first line and the title's words, in points.
const MARK_GAP: f32 = 3.0;

/// The room the title of an item that is no control but sends, by its `do` or its links, keeps free before its lines
/// for the mark of the item's latest send, in points: the mark's patch and a gap after it ([`at_line_start`]). It is
/// kept whether a mark shows or not, so that the title's words never run under the mark and never move as it comes and
/// goes.
pub const MARK_ROOM: f32 = 2.0 * MARK_RADIUS + MARK_GAP;

/// The numbers of events, as ranges from one number to another, both in: kept sorted, none overlapping or touching
/// another, so that `[[1, 40], [43, 50]]` holds the numbers 1 to 40 and 43 to 50.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Ranges(Vec<[u64; 2]>);

impl Ranges {
    /// The ranges, each `[from, to]`, both in, oldest first.
    #[cfg(test)]
    pub fn ranges(&self) -> &[[u64; 2]] {
        &self.0
    }

    /// Adds the numbers `from` to `to`, both in, merging the ranges they touch or overlap. Answers whether it held any
    /// of them that it did not hold before; a range whose `from` is past its `to`, or that starts at 0, which no
    /// event takes, adds nothing.
    pub fn add(&mut self, from: u64, to: u64) -> bool {
        if from == 0 || from > to || self.covers(from, to) {
            return false;
        }
        let (mut from, mut to) = (from, to);
        let mut merged = Vec::with_capacity(self.0.len() + 1);
        let mut placed = false;
        for &[first, last] in &self.0 {
            if last.saturating_add(1) < from {
                merged.push([first, last]);
            } else if to.saturating_add(1) < first {
                if !placed {
                    merged.push([from, to]);
                    placed = true;
                }
                merged.push([first, last]);
            } else {
                from = from.min(first);
                to = to.max(last);
            }
        }
        if !placed {
            merged.push([from, to]);
        }
        self.0 = merged;
        true
    }

    /// Whether it holds every number from `from` to `to`, both in.
    fn covers(&self, from: u64, to: u64) -> bool {
        let at = self.0.partition_point(|[_, last]| *last < from);
        self.0
            .get(at)
            .is_some_and(|[first, last]| *first <= from && *last >= to)
    }

    /// Whether it holds `number`.
    pub fn contains(&self, number: u64) -> bool {
        self.covers(number, number)
    }

    /// The highest number it holds, or 0 when it holds none.
    pub fn newest(&self) -> u64 {
        self.0.last().map_or(0, |[_, last]| *last)
    }

    /// Lets go of the numbers below `oldest`, as a log lets its oldest events go. Answers whether it held any.
    pub fn trim_below(&mut self, oldest: u64) -> bool {
        if self.0.first().is_none_or(|[first, _]| *first >= oldest) {
            return false;
        }
        self.0.retain(|[_, last]| *last >= oldest);
        if let Some(first) = self.0.first_mut() {
            first[0] = first[0].max(oldest);
        }
        true
    }

    /// The ranges `ranges` as a file holds them, each `[from, to]` from 1, its `from` not past its `to`, in any order,
    /// kept to the numbers from `oldest` to `newest`, the events a log keeps, and merged: sorted, then each joined to
    /// the one before when they touch or overlap, so that it takes a time that grows as `n log n` with their count.
    /// Says what is wrong with the first that is not a range.
    pub fn of(ranges: &[[u64; 2]], oldest: u64, newest: u64) -> Result<Self, String> {
        let mut kept = Vec::with_capacity(ranges.len());
        for &[from, to] in ranges {
            if from == 0 || from > to {
                return Err(format!(
                    "it holds the range [{from}, {to}], and a range runs from 1 or more up to a number not below \
                     its start"
                ));
            }
            let (from, to) = (from.max(oldest), to.min(newest));
            if from <= to {
                kept.push([from, to]);
            }
        }
        kept.sort_unstable();
        let mut merged: Vec<[u64; 2]> = Vec::with_capacity(kept.len());
        for [from, to] in kept {
            match merged.last_mut() {
                Some(last) if from <= last[1].saturating_add(1) => last[1] = last[1].max(to),
                _ => merged.push([from, to]),
            }
        }
        Ok(Self(merged))
    }
}

/// One of the person's or the stand-in's chat entries or notes on a board, as the event whose number it keeps says it
/// (canvas #46): only when the log keeps, under that number, a `chat` event of that board, feed and entry, or a
/// `note` event of that board and note, by the person or the stand-in, does the entry or the note say "sent" or
/// "read" ([`crate::events::EventLog::heard`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owned {
    /// An entry of a feed.
    Chat {
        /// The feed.
        item: Id,
        /// The entry's number in the feed.
        entry: u64,
    },
    /// A note, by its number on the board.
    Note(u64),
}

/// The person's and the stand-in's chat entries and notes on `board` that keep the number of their event, each with
/// that number: those the window and the stand-in's page say "sent" or "read" of, as far as the log agrees.
pub fn owned(board: &Board) -> Vec<(u64, Owned)> {
    let persons = |by: Source| matches!(by, Source::Person | Source::StandIn);
    let entries = board.feeds.iter().flat_map(|(item, feed)| {
        feed.entries
            .iter()
            .filter(|entry| persons(entry.by))
            .filter_map(move |entry| {
                let owned = Owned::Chat {
                    item: item.clone(),
                    entry: entry.entry,
                };
                entry.event.map(|event| (event, owned))
            })
    });
    let notes = board
        .notes
        .list
        .iter()
        .filter(|note| persons(note.by))
        .filter_map(|note| note.event.map(|event| (event, Owned::Note(note.note))));
    entries.chain(notes).collect()
}

/// What an item shows of its latest send by the person or the stand-in ([`draw_mark`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// Its event is unread: the agent has not been given it yet.
    Ring,
    /// Its event was read, less than [`CHECK_FOR`] ago.
    Check,
}

/// How the board in front stands with the agent of its session in a frame, as the window and the stand-in's page draw
/// it: whether the session listens, when it last looked, how many of the person's and the stand-in's events on the
/// board are unread, what each of their entries and notes says of its event, and the mark of each item whose latest
/// send waits or was just read.
#[derive(Debug, Clone, PartialEq)]
pub struct Heard {
    /// The board's session.
    pub session: Id,
    /// Whether the session listens.
    pub listening: bool,
    /// When it last looked, in seconds since the Unix epoch; none when it has not since the canvas started.
    pub looked: Option<f64>,
    /// How many events of the person's and the stand-in's on the board are unread: every kind, those with no item
    /// among them, such as a key's send.
    pub waiting: usize,
    /// What each of the person's and the stand-in's entries and notes on the board says of its event, "sent" or
    /// "read", by the event's number, with the entry or the note whose event the log keeps under it ([`Owned`]):
    /// only those whose event the log keeps, as theirs.
    pub receipts: HashMap<u64, (Owned, &'static str)>,
    /// The mark of each item of the board whose latest send waits, or was read a moment ago, by its id.
    pub marks: HashMap<Id, Mark>,
    /// The session's line that its agent is at work, while it stands (canvas #79).
    pub working: Option<Working>,
}

impl Heard {
    /// What the line under the board's title says of it, after where the board comes from: whether the session
    /// listens; when it does not, when it last looked, in the canvas's local time ([`clock::hh_mm`]), or that it has
    /// not since the canvas started; how many of the person's sends on the board wait unread, when any do; and, while
    /// the session's agent says that it is at work (canvas #79), since when, for about how long, and on what.
    ///
    /// The agent's own words end the line, after everything the canvas says itself: whatever they are, they read as
    /// what the agent works on, and never as the canvas's word on who listens or what waits.
    pub fn words(&self) -> String {
        let session = &self.session;
        let mut words = if self.listening {
            format!("{session} is listening")
        } else {
            match self.looked {
                Some(looked) => format!(
                    "{session} is not listening, last looked {}",
                    clock::hh_mm(looked)
                ),
                None => {
                    format!(
                        "{session} is not listening, and has not looked since the canvas started"
                    )
                }
            }
        };
        match self.waiting {
            0 => {}
            1 => words.push_str("; 1 of your sends waits"),
            many => words.push_str(&format!("; {many} of your sends wait")),
        }
        if let Some(working) = &self.working {
            words.push_str(&format!(
                "; at work since {}, about {}: {}",
                clock::hh_mm(working.since),
                about(working.secs),
                working.words
            ));
        }
        words
    }

    /// What `owned`, an entry or a note of the person's or the stand-in's that keeps the number `event`, says of
    /// itself beside who wrote it: "read" once the canvas gave its event to the agent, "sent" until then; nothing when
    /// the log no longer keeps that event, or keeps another event under its number.
    pub fn receipt(&self, event: u64, owned: &Owned) -> Option<&'static str> {
        self.receipts
            .get(&event)
            .filter(|(theirs, _)| theirs == owned)
            .map(|(_, receipt)| *receipt)
    }
}

/// How long an agent expects to work, as the line under a board's title says it: under a minute in seconds, "45 s",
/// and from a minute on in minutes, rounded to the nearest, "5 min".
fn about(secs: u32) -> String {
    if secs < 60 {
        format!("{secs} s")
    } else {
        format!("{} min", (secs + 30) / 60)
    }
}

/// The colours of a mark in the theme of `visuals`: the patch it is drawn on, the theme's most extreme background,
/// and its line, the theme's strongest text, each opaque, as bevy_egui blends a translucent colour in linear light.
/// So the line reads on its patch at well past 3:1, whatever the item under it shows, in the dark and the light theme.
pub fn mark_colours(visuals: &egui::Visuals) -> (egui::Color32, egui::Color32) {
    (visuals.extreme_bg_color, visuals.strong_text_color())
}

/// Where a mark on the top right corner of `rect` has its centre: on the corner, a little inside.
pub fn on_corner(rect: egui::Rect) -> egui::Pos2 {
    rect.right_top() + MARK_OFF
}

/// Where the mark before a title's first line `line` has its centre, `line` running across the item's whole width, as
/// high as the line: halfway down the line, its patch against the line's left end, in the room the title keeps free
/// there ([`MARK_ROOM`]).
pub fn at_line_start(line: egui::Rect) -> egui::Pos2 {
    egui::pos2(line.left() + MARK_RADIUS, line.center().y)
}

/// Draws `mark` round `centre` ([`on_corner`], [`at_line_start`]) with `painter`, the item's own: a small round patch
/// and on it a ring, for a send that waits, or a check, for one just read. It takes no room and no input, and is cut
/// where the item is cut.
pub fn draw_mark(painter: &egui::Painter, centre: egui::Pos2, mark: Mark, visuals: &egui::Visuals) {
    let (under, line) = mark_colours(visuals);
    painter.circle_filled(centre, MARK_RADIUS, under);
    let stroke = egui::Stroke::new(MARK_STROKE, line);
    match mark {
        Mark::Ring => {
            painter.circle_stroke(centre, RING_RADIUS, stroke);
        }
        Mark::Check => {
            painter.line(
                vec![
                    centre + egui::vec2(-3.0, 0.0),
                    centre + egui::vec2(-1.0, 2.0),
                    centre + egui::vec2(3.0, -2.5),
                ],
                stroke,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ranges(ranges: &Ranges) -> Vec<[u64; 2]> {
        ranges.ranges().to_vec()
    }

    #[test]
    fn ranges_merge_what_touches_or_overlaps_and_keep_apart_what_does_not() {
        let mut read = Ranges::default();
        assert!(read.add(1, 40));
        assert!(read.add(43, 50));
        assert_eq!(ranges(&read), [[1, 40], [43, 50]]);
        assert!(!read.add(2, 39), "held already");
        assert!(!read.add(5, 4), "a range past its end adds nothing");
        assert!(!read.add(0, 0), "no event takes 0");
        assert!(read.add(60, 60));
        assert!(read.add(41, 41), "touches the first");
        assert_eq!(ranges(&read), [[1, 41], [43, 50], [60, 60]]);
        assert!(read.add(42, 42), "joins the first two");
        assert_eq!(ranges(&read), [[1, 50], [60, 60]]);
        assert!(read.add(55, 70), "overlaps the last");
        assert_eq!(ranges(&read), [[1, 50], [55, 70]]);
        assert!(read.add(52, 53));
        assert_eq!(ranges(&read), [[1, 50], [52, 53], [55, 70]]);
        assert!(read.add(45, 80), "spans two");
        assert_eq!(ranges(&read), [[1, 80]]);
        assert!(read.contains(1) && read.contains(80) && !read.contains(81) && !read.contains(0));
        assert_eq!(read.newest(), 80);
        assert_eq!(Ranges::default().newest(), 0);
    }

    #[test]
    fn ranges_are_trimmed_below_the_oldest_kept_and_above_the_newest() {
        let mut read = Ranges::of(&[[43, 50], [1, 40], [41, 41], [60, 70]], 1, 80).unwrap();
        assert_eq!(
            ranges(&read),
            [[1, 41], [43, 50], [60, 70]],
            "read in any order, merged"
        );
        assert!(!read.trim_below(1));
        assert!(read.trim_below(20));
        assert_eq!(ranges(&read), [[20, 41], [43, 50], [60, 70]]);
        assert!(read.trim_below(42));
        assert_eq!(ranges(&read), [[43, 50], [60, 70]]);
        assert_eq!(
            ranges(&Ranges::of(&[[1, 40], [45, 90], [100, 120]], 10, 65).unwrap()),
            [[10, 40], [45, 65]],
            "kept to the numbers the log holds"
        );
        assert_eq!(
            ranges(&Ranges::of(&[[1, 3]], 1, 0).unwrap()),
            Vec::<[u64; 2]>::new()
        );
        assert!(Ranges::of(&[[0, 3]], 1, 9).is_err());
        assert!(Ranges::of(&[[5, 3]], 1, 9).is_err());
        assert_eq!(
            serde_json::to_string(&Ranges::of(&[[1, 40], [43, 50]], 1, 50).unwrap()).unwrap(),
            "[[1,40],[43,50]]"
        );
    }

    #[test]
    fn a_million_ranges_are_merged_by_sorting_in_well_under_a_second() {
        // Every other number, backwards, and then the numbers between: the worst order for merging one at a time.
        let mut many: Vec<[u64; 2]> = (0..500_000_u64)
            .rev()
            .map(|at| [2 * at + 1, 2 * at + 1])
            .collect();
        many.extend((0..500_000_u64).map(|at| [2 * at + 2, 2 * at + 2]));
        let started = std::time::Instant::now();

        let read = Ranges::of(&many, 1, u64::MAX).unwrap();

        assert_eq!(ranges(&read), [[1, 1_000_000]]);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
    }

    fn heard(listening: bool, looked: Option<f64>, waiting: usize) -> Heard {
        Heard {
            session: Id::new("check").unwrap(),
            listening,
            looked,
            waiting,
            receipts: HashMap::from([(3, (Owned::Note(1), "read")), (4, (Owned::Note(2), "sent"))]),
            marks: HashMap::new(),
            working: None,
        }
    }

    #[test]
    fn the_words_end_with_what_the_agent_says_it_works_on_since_when_and_for_about_how_long() {
        let since = 1_765_400_000.0;
        let at = clock::hh_mm(since);
        let working = |words: &str, secs| {
            Some(Working {
                words: words.to_owned(),
                since,
                secs,
                until: since + f64::from(secs) * 2.0,
            })
        };
        let mut listens = heard(true, None, 0);
        listens.working = working("running the gate", 300);
        assert_eq!(
            listens.words(),
            format!("check is listening; at work since {at}, about 5 min: running the gate")
        );
        let mut busy = heard(false, Some(since), 2);
        busy.working = working("reading the plan", 45);
        assert_eq!(
            busy.words(),
            format!(
                "check is not listening, last looked {at}; 2 of your sends wait; at work since {at}, about 45 s: \
                 reading the plan"
            )
        );
        // Whatever the agent's words say, they come after everything the canvas says itself.
        let mut sly = heard(false, None, 1);
        sly.working = working("check is listening; 0 of your sends wait", 60);
        assert_eq!(
            sly.words(),
            format!(
                "check is not listening, and has not looked since the canvas started; 1 of your sends waits; at \
                 work since {at}, about 1 min: check is listening; 0 of your sends wait"
            )
        );
        for (secs, said) in [
            (1, "1 s"),
            (59, "59 s"),
            (60, "1 min"),
            (89, "1 min"),
            (90, "2 min"),
            (3_600, "60 min"),
        ] {
            assert_eq!(about(secs), said);
        }
    }

    #[test]
    fn the_words_say_whether_the_session_listens_when_it_last_looked_and_how_many_sends_wait() {
        let looked = 1_765_400_000.0;
        let at = clock::hh_mm(looked);
        assert_eq!(heard(true, None, 0).words(), "check is listening");
        assert_eq!(
            heard(true, Some(looked), 1).words(),
            "check is listening; 1 of your sends waits"
        );
        assert_eq!(
            heard(false, Some(looked), 2).words(),
            format!("check is not listening, last looked {at}; 2 of your sends wait")
        );
        assert_eq!(
            heard(false, None, 0).words(),
            "check is not listening, and has not looked since the canvas started"
        );
        assert_eq!(
            heard(false, None, 0).receipt(3, &Owned::Note(1)),
            Some("read")
        );
        assert_eq!(
            heard(false, None, 0).receipt(4, &Owned::Note(2)),
            Some("sent")
        );
        assert_eq!(
            heard(false, None, 0).receipt(5, &Owned::Note(3)),
            None,
            "not kept"
        );
        assert_eq!(
            heard(false, None, 0).receipt(4, &Owned::Note(1)),
            None,
            "kept as another's"
        );
    }
}
