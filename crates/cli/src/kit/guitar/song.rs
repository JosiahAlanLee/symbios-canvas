//! A song as `canvas guitar progression` reads it ([`super::progression`]): bars of chords, from one argument with `|`
//! between the bars, or from a song file of lines of bars with a head, parts and comments ([`Song::read`]).
//!
//! A bar holds one chord for the whole bar, one word a beat with `.` holding the chord before, as `| C . . G |`, or as
//! many chords as divide the bar evenly, two in 4/4; `%` repeats the bar before, and `N.C.` is no chord. A chord is
//! written by its name, as `canvas guitar chord` reads one, or, with a key, by its Roman numeral ([`Numeral`]). Every
//! word is read before anything is written, and a word the kit cannot read, a bar that does not divide, and a song past
//! a limit ([`MOST_LINES`] of at most [`MOST_PER_LINE`] bars, [`MOST_CHANGES`], [`MOST_PARTS`], [`MOST_ROWS`],
//! [`MOST_WORDS`]) are refused with [`Code::BadArguments`] at that word or that line, with a hint.
//!
//! A song file may give the words sung over a line of bars: a `>` line under it, its bars between `|` as the line's
//! are, each bar's words divided with `/` into as many places as divide the bar evenly, so that each place starts on a
//! beat, and the words before its first `|` sung before the line's first beat ([`Sung`]). More `>` lines under one line
//! of bars are the verses sung over it, one under another.

use std::ops::Range;

use symbios_canvas_protocol::{Code, Failure, MAX_LABEL_BYTES};

use super::chord::{self, Named};
use super::circle::too_many_accidentals;
use super::theory::{Key, Numeral};

/// The most lines of bars a song holds, 512 bars of [`MOST_PER_LINE`]: a chart of more lines than its window shows
/// moves on a line as each ends ([`super::progression`]), so that a whole song's lines need not fit one drawing.
pub const MOST_LINES: usize = 64;

/// The most changes of chord a song holds, over all its bars: the boxes of its strip.
pub const MOST_CHANGES: usize = 200;

/// The most parts a song holds, so that the expressions that loop a part, which name each part, keep within their
/// nodes.
pub const MOST_PARTS: usize = 20;

/// The most rows of words a line of bars holds: the verses sung over the same bars, one under another.
pub const MOST_ROWS: usize = 4;

/// The most runs of words a song holds, its pickups among them: each is a text on the board's chart.
pub const MOST_WORDS: usize = 1_000;

/// The most bars a line of the board holds, so that the chart is drawn at its full size: 8 bars are 1,758 points
/// wide.
pub const MOST_PER_LINE: usize = 8;

/// The bars a line holds when the bars come as one argument and `--per-line` gives no other number.
pub const PER_LINE: usize = 4;

/// The tempo, in beats a minute, when neither `--tempo` nor the song file gives one.
pub const TEMPO: u32 = 90;

/// The slowest tempo: the left end of the board's tempo slider.
pub const LEAST_TEMPO: u32 = 30;

/// The fastest tempo: the right end of the board's tempo slider.
pub const MOST_TEMPO: u32 = 240;

/// The most beats a bar holds.
pub const MOST_BEATS: u32 = 16;

/// The most bytes a song file holds.
pub const MOST_SONG_BYTES: usize = 1024 * 1024;

/// How to write a bar, as a hint says it.
const BAR_HINT: &str = "a bar holds one chord, one word a beat with `.` holding the chord before, such as | C . . G \
                        |, or as many chords as divide its beats evenly, such as | C G | in 4/4; `%` repeats the bar \
                        before, and N.C. is no chord";

/// How to write a numeral, as a hint says it.
const NUMERAL_HINT: &str = "with a key, a numeral stands for a chord: I to VII, uppercase for a major chord and \
                            lowercase for a minor one, with b or # before it when its root is not the key's and the \
                            quality after it, such as I7, ii7, vi, bVII or vii°, and for a slash chord / and the \
                            bass's degree of the key, 1 to 7, such as IV/6";

/// How to write a song file, as a hint says it.
const FILE_HINT: &str = "a song file holds a head of `title:`, `key:`, `tempo:` and `time:` lines, `[Name]` lines that \
                         start a part, `#` lines of comments, lines of bars between |, such as | A7 | D7 | A7 | A7 |, \
                         and under a line of bars `>` lines of the words sung over it, | between their bars";

/// How to write a line of words, as a hint says it.
const WORDS_HINT: &str = "write a line's words as its bars, | between them, each bar's divided with / into as many \
                          places as divide it evenly, such as > Here we | sing a / line of words | in 4/4; the \
                          words before the first | are sung before the line's first beat";

/// A song's time: beats a bar, and the note a beat is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Time {
    /// Beats a bar, 1 to [`MOST_BEATS`].
    pub beats: u32,
    /// The note a beat is: 1, 2, 4, 8 or 16.
    pub unit: u32,
}

impl Time {
    /// The time `text` names, `<beats>/<unit>`, such as 4/4, 3/4 or 6/8.
    pub fn read(text: &str) -> Option<Self> {
        let (beats, unit) = text.trim().split_once('/')?;
        let (beats, unit) = (beats.trim().parse().ok()?, unit.trim().parse().ok()?);
        ((1..=MOST_BEATS).contains(&beats) && [1, 2, 4, 8, 16].contains(&unit))
            .then_some(Self { beats, unit })
    }

    /// Its name: 4/4.
    pub fn name(self) -> String {
        format!("{}/{}", self.beats, self.unit)
    }
}

/// What sounds from a beat on: a chord, or none.
#[derive(Debug, Clone, PartialEq)]
pub enum Sound {
    /// A chord, as its word gives it, with its fingerings.
    Chord(Box<Named>),
    /// No chord: N.C.
    Rest,
}

impl Sound {
    /// Its name: the chord's, or N.C.
    pub fn name(&self) -> &str {
        match self {
            Self::Chord(named) => &named.name,
            Self::Rest => "N.C.",
        }
    }

    /// Whether it sounds as `other` does: the same name and the same first fingering, so that a chord held on is
    /// one change, and the same name with frets of its own another.
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Chord(one), Self::Chord(two)) => {
                one.name == two.name && one.fingerings.first() == two.fingerings.first()
            }
            (Self::Rest, Self::Rest) => true,
            _ => false,
        }
    }
}

/// A bar: where each of its words that is no `.` starts, in beats from the bar's start, with what sounds from there.
/// A bar whose first word is `.` holds the chord of the bar before until its first slot.
#[derive(Debug, Clone, PartialEq)]
pub struct Bar {
    /// Its slots, in order.
    pub slots: Vec<(u32, Sound)>,
}

/// A line of the board: bars from `first`, `count` of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    /// Its first bar, from 0.
    pub first: usize,
    /// How many bars it holds.
    pub count: usize,
}

/// A row of words sung over a line of bars, as a `>` line under it gives them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sung {
    /// The words sung just before the line's first beat, at the end of the line before; empty for none.
    pub pickup: String,
    /// Its runs of words, each with the beat it is sung from, counted from the line's first beat, in order.
    pub words: Vec<(u32, String)>,
}

/// A part of a song, `[Name]` in its file: its name and its bars, which start a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// Its name as written.
    pub name: String,
    /// Its first bar, from 0.
    pub first: usize,
    /// How many bars it holds.
    pub count: usize,
}

/// What sounds over a span of beats: the boxes of a strip.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    /// Its first beat.
    pub from: u32,
    /// The beat it ends at, where the next starts.
    pub to: u32,
    /// What sounds.
    pub sound: Sound,
}

/// A song, read.
#[derive(Debug, Clone, PartialEq)]
pub struct Song {
    /// Its title, when its file gives one.
    pub title: Option<String>,
    /// Its key, when `--key` or its file gives one.
    pub key: Option<Key>,
    /// Its tempo, in beats a minute.
    pub tempo: u32,
    /// Its time.
    pub time: Time,
    /// Its bars.
    pub bars: Vec<Bar>,
    /// The board's lines of bars, in order, every bar in one.
    pub lines: Vec<Line>,
    /// The words sung over each of its lines, in the lines' order: the rows the `>` lines under it give, none for a
    /// line without.
    pub sung: Vec<Vec<Sung>>,
    /// Its parts, in order; none when its bars come as one argument or its file names none.
    pub parts: Vec<Part>,
}

/// Where a song's bars come from.
#[derive(Debug, Clone, Copy)]
pub enum Source<'a> {
    /// One argument, `|` between the bars, laid out `per_line` bars a line.
    Bars(&'a str),
    /// A song file: its path, as the words name it, and its text.
    File {
        /// Its path.
        path: &'a str,
        /// Its text.
        text: &'a str,
    },
}

/// What the command's options say of the song: each wins over its file's head.
#[derive(Debug, Clone, Copy, Default)]
pub struct Said<'a> {
    /// `--key`.
    pub key: Option<&'a str>,
    /// `--tempo`.
    pub tempo: Option<&'a str>,
    /// `--time`.
    pub time: Option<&'a str>,
    /// `--per-line`, which only bars of one argument take.
    pub per_line: Option<&'a str>,
}

/// A bar as written, and where.
struct Written<'a> {
    /// Its words, between its `|`.
    text: &'a str,
    /// Where it is, as a failure says it: bar 3, or song.txt, line 5, bar 2.
    place: String,
}

/// A word of a bar, read.
enum Word {
    /// `.`: the chord before goes on.
    Hold,
    /// `%`: the bar before again.
    Repeat,
    /// A chord, or none.
    Sound(Sound),
}

/// The failure `failure`, said at `place`.
fn at(place: &str, failure: Failure) -> Failure {
    Failure {
        message: format!("{place}: {}", failure.message),
        ..failure
    }
}

/// A failure of the song, `message`, with `hint`.
fn wrong(message: String, hint: impl Into<String>) -> Failure {
    Failure::new(Code::BadArguments, message, hint)
}

/// The failure of a song past a limit.
fn too_much(what: &str, most: usize, has: usize) -> Failure {
    wrong(
        format!("a progression holds at most {most} {what}, and this song has {has}"),
        "split it into boards of their own, a part or a few lines each",
    )
}

/// The failure of a song of `lines` lines, past [`MOST_LINES`], of `bars` bars; given as one argument when `given`,
/// so that `--per-line` lays it out.
fn too_long(lines: usize, bars: usize, given: bool) -> Failure {
    let fewer = bars.div_ceil(MOST_LINES);
    let hint = if given && fewer <= MOST_PER_LINE {
        format!(
            "give --per-line {fewer} or more, up to {MOST_PER_LINE}, or split the song into boards of their own, a \
             part or a few lines each"
        )
    } else if given {
        format!(
            "split the song into boards of their own, a part or a few lines each: {MOST_LINES} lines of \
             --per-line {MOST_PER_LINE} hold {} bars",
            MOST_LINES * MOST_PER_LINE
        )
    } else {
        format!(
            "put up to {MOST_PER_LINE} bars on a line of the file, or split the song into boards of their own, a part \
             or a few lines each"
        )
    };
    wrong(
        format!(
            "a progression holds at most {MOST_LINES} lines of bars, and this song takes {lines}"
        ),
        hint,
    )
}

impl Song {
    /// Its beats, its bars' together.
    pub fn beats(&self) -> u32 {
        self.time.beats * self.bars.len() as u32
    }

    /// What sounds at the start of the bar `bar`: its own first slot, at its first beat, or what the bars before
    /// left sounding.
    fn sounding_at(&self, bar: usize) -> Sound {
        self.bars[..=bar]
            .iter()
            .rev()
            .enumerate()
            .find_map(|(back, held)| {
                let slot = if back == 0 {
                    held.slots.first().filter(|(beat, _)| *beat == 0)
                } else {
                    held.slots.last()
                };
                slot.map(|(_, sound)| sound.clone())
            })
            .unwrap_or(Sound::Rest)
    }

    /// The spans of the bars `bars`, a chord held on as one: the first from their first beat, with what sounds there,
    /// the last to their end.
    pub fn spans(&self, bars: Range<usize>) -> Vec<Span> {
        let beats = self.time.beats;
        let (from, to) = (bars.start as u32 * beats, bars.end as u32 * beats);
        let mut spans = vec![Span {
            from,
            to,
            sound: self.sounding_at(bars.start),
        }];
        for (index, bar) in self.bars[bars.clone()].iter().enumerate() {
            let start = (bars.start + index) as u32 * beats;
            for (beat, sound) in &bar.slots {
                let last = spans.len() - 1;
                if spans[last].sound.same(sound) {
                    continue;
                }
                spans[last].to = start + beat;
                spans.push(Span {
                    from: start + beat,
                    to,
                    sound: sound.clone(),
                });
            }
        }
        spans
    }

    /// The song `source` holds, with what `said` gives: every word read, every limit kept; or the first problem
    /// found, at its place.
    pub fn read(source: Source<'_>, said: Said<'_>) -> Result<Self, Failure> {
        let mut head: [Option<(String, String)>; 4] = Default::default();
        let mut written: Vec<Written<'_>> = Vec::new();
        // Each line's bars, as indices into `written`, and the parts, each with its first line.
        let mut lines: Vec<Range<usize>> = Vec::new();
        let mut parts: Vec<(String, usize, String)> = Vec::new();
        // Each `>` line: the line of bars it is under, its words after its `>`, and its place.
        let mut said_words: Vec<(usize, &str, String)> = Vec::new();
        match source {
            Source::Bars(text) => {
                for (index, bar) in text
                    .split('|')
                    .map(str::trim)
                    .filter(|bar| !bar.is_empty())
                    .enumerate()
                {
                    written.push(Written {
                        text: bar,
                        place: format!("bar {}", index + 1),
                    });
                }
                let per_line = match said.per_line {
                    None => PER_LINE,
                    Some(word) => word
                        .parse()
                        .ok()
                        .filter(|per_line| (1..=MOST_PER_LINE).contains(per_line))
                        .ok_or_else(|| {
                            wrong(
                                format!("`--per-line {word}` is no number of bars a line"),
                                format!("give a number from 1 to {MOST_PER_LINE}"),
                            )
                        })?,
                };
                let mut first = 0;
                while first < written.len() {
                    let end = (first + per_line).min(written.len());
                    lines.push(first..end);
                    first = end;
                }
            }
            Source::File { path, text } => {
                if said.per_line.is_some() {
                    return Err(wrong(
                        "`--per-line` lays out bars given as one argument, and a song file's lines are the board's \
                         lines"
                            .to_owned(),
                        "leave out --per-line, or break the file's lines where the board's should break",
                    ));
                }
                // The line of bars a `>` line here would be under: the last one, until a part or a head comes.
                let mut under = None;
                for (number, line) in text
                    .lines()
                    .enumerate()
                    .map(|(index, line)| (index + 1, line))
                {
                    let trimmed = line.trim().trim_start_matches('\u{feff}').trim();
                    let place = format!("{path}, line {number}");
                    if trimmed.is_empty() || trimmed.starts_with('#') {
                        continue;
                    }
                    if let Some(words) = trimmed.strip_prefix('>') {
                        let Some(line) = under else {
                            return Err(wrong(
                                format!(
                                    "{place}: a `>` line gives the words sung over the line of bars above it, and \
                                     none is"
                                ),
                                "put a line's words right under its line of bars, after its other `>` lines",
                            ));
                        };
                        said_words.push((line, words, place));
                        continue;
                    }
                    if let Some(name) = trimmed.strip_prefix('[') {
                        if name
                            .split_once(']')
                            .is_some_and(|(_, after)| !after.trim().is_empty())
                        {
                            return Err(wrong(
                                format!(
                                    "{place}: `{trimmed}` holds more than a part's name: a `[Name]` line holds the \
                                     name alone"
                                ),
                                "put the part's name on a line of its own, such as [Verse], and its bars on the lines \
                                 after it",
                            ));
                        }
                        let Some(name) = name
                            .strip_suffix(']')
                            .map(str::trim)
                            .filter(|name| !name.is_empty())
                        else {
                            return Err(wrong(
                                format!(
                                    "{place}: `{trimmed}` starts a part with no name between [ and ]"
                                ),
                                "start a part with its name between brackets, such as [Verse]",
                            ));
                        };
                        parts.push((name.to_owned(), lines.len(), place));
                        under = None;
                        continue;
                    }
                    if !trimmed.contains('|') {
                        let Some((name, value)) = trimmed.split_once(':') else {
                            return Err(wrong(
                                format!(
                                    "{place}: `{trimmed}` is neither a line of bars between |, a part's [Name], a \
                                     head such as key: A, nor a comment"
                                ),
                                FILE_HINT,
                            ));
                        };
                        let which = ["title", "key", "tempo", "time"]
                            .iter()
                            .position(|known| known.eq_ignore_ascii_case(name.trim()))
                            .ok_or_else(|| {
                                wrong(
                                    format!(
                                        "{place}: `{}` is no head a song file has",
                                        name.trim()
                                    ),
                                    FILE_HINT,
                                )
                            })?;
                        if head[which].is_some() {
                            return Err(wrong(
                                format!("{place}: `{}` is given twice", name.trim()),
                                FILE_HINT,
                            ));
                        }
                        head[which] = Some((value.trim().to_owned(), place));
                        under = None;
                        continue;
                    }
                    let first = written.len();
                    for (index, bar) in trimmed
                        .split('|')
                        .map(str::trim)
                        .filter(|bar| !bar.is_empty())
                        .enumerate()
                    {
                        written.push(Written {
                            text: bar,
                            place: format!("{place}, bar {}", index + 1),
                        });
                    }
                    if written.len() - first > MOST_PER_LINE {
                        return Err(wrong(
                            format!(
                                "{place} holds {} bars, and a line of the board holds at most {MOST_PER_LINE}",
                                written.len() - first
                            ),
                            "break the line in two",
                        ));
                    }
                    if written.len() > first {
                        lines.push(first..written.len());
                        under = Some(lines.len() - 1);
                    } else {
                        under = None;
                    }
                }
            }
        }
        // The limits first, which cost nothing to check.
        if written.is_empty() {
            return Err(wrong(
                "the song holds no bars".to_owned(),
                "give bars between |, such as \"A7 | D7 | A7 | E7\", or a song file with --file",
            ));
        }
        // A part starts a line, and a line holds at most MOST_PER_LINE bars: the lines hold the parts and the bars
        // to their limits as well.
        if lines.len() > MOST_LINES {
            return Err(too_long(
                lines.len(),
                written.len(),
                matches!(source, Source::Bars(_)),
            ));
        }
        if parts.len() > MOST_PARTS {
            return Err(too_much("parts", MOST_PARTS, parts.len()));
        }
        let [title, head_key, head_tempo, head_time] = head;
        let key = match (said.key, &head_key) {
            (Some(word), _) => Some(key(word, &format!("`--key {word}`"))?),
            (None, Some((word, place))) => Some(key(word, &format!("{place}: `{word}`"))?),
            (None, None) => None,
        };
        let tempo = match (said.tempo, &head_tempo) {
            (Some(word), _) => tempo(word, &format!("`--tempo {word}`"))?,
            (None, Some((word, place))) => tempo(word, &format!("{place}: `{word}`"))?,
            (None, None) => TEMPO,
        };
        let time = match (said.time, &head_time) {
            (Some(word), _) => time(word, &format!("`--time {word}`"))?,
            (None, Some((word, place))) => time(word, &format!("{place}: `{word}`"))?,
            (None, None) => Time { beats: 4, unit: 4 },
        };
        let mut bars: Vec<Bar> = Vec::with_capacity(written.len());
        for one in &written {
            let read = bar(one.text, time, key.as_ref(), bars.last())
                .map_err(|failure| at(&one.place, failure))?;
            if bars.is_empty() && read.slots.first().is_none_or(|(beat, _)| *beat != 0) {
                return Err(wrong(
                    format!(
                        "{}: the song's first bar begins with `.`, which holds no chord before it",
                        one.place
                    ),
                    "begin the song with a chord, or with N.C.",
                ));
            }
            bars.push(read);
        }
        let mut sung: Vec<Vec<Sung>> = vec![Vec::new(); lines.len()];
        let mut runs = 0;
        for (line, words, place) in &said_words {
            if sung[*line].len() == MOST_ROWS {
                return Err(wrong(
                    format!(
                        "{place}: the line of bars above it has {MOST_ROWS} rows of words already, the most a line \
                         holds"
                    ),
                    format!(
                        "give a line at most {MOST_ROWS} rows of words, or write its other verses out as lines of \
                         their own"
                    ),
                ));
            }
            let row = self::sung(words, lines[*line].len(), time)
                .map_err(|failure| at(place, failure))?;
            runs += row.words.len() + usize::from(!row.pickup.is_empty());
            sung[*line].push(row);
        }
        if runs > MOST_WORDS {
            return Err(too_much("runs of words", MOST_WORDS, runs));
        }
        let mut song = Self {
            title: title.map(|(title, _)| title),
            key,
            tempo,
            time,
            bars,
            lines: lines
                .iter()
                .map(|line| Line {
                    first: line.start,
                    count: line.len(),
                })
                .collect(),
            sung,
            parts: Vec::new(),
        };
        for (index, (name, line, place)) in parts.iter().enumerate() {
            let first = lines.get(*line).map_or(written.len(), |line| line.start);
            let end = parts
                .get(index + 1)
                .and_then(|(_, next, _)| lines.get(*next))
                .map_or(written.len(), |next| next.start);
            if end == first {
                return Err(wrong(
                    format!("{place}: the part [{name}] holds no bars"),
                    "give a part a line of bars at least, or leave out its [Name]",
                ));
            }
            song.parts.push(Part {
                name: name.clone(),
                first,
                count: end - first,
            });
        }
        let changes = song.spans(0..song.bars.len()).len();
        if changes > MOST_CHANGES {
            return Err(too_much("changes of chord", MOST_CHANGES, changes));
        }
        Ok(song)
    }
}

/// The key `word` names, which `said` says where; or why it is none the song can be in.
fn key(word: &str, said: &str) -> Result<Key, Failure> {
    let key = Key::read(word).ok_or_else(|| {
        wrong(
            format!("{said} is no key: a key is a root, a letter from A to G with # or b, then major or minor"),
            "give a key such as A, Am, A minor, F# major or Ebm",
        )
    })?;
    match too_many_accidentals(word, &key) {
        Some(refused) => Err(refused),
        None => Ok(key),
    }
}

/// The tempo `word` gives, which `said` says where.
fn tempo(word: &str, said: &str) -> Result<u32, Failure> {
    word.parse()
        .ok()
        .filter(|tempo| (LEAST_TEMPO..=MOST_TEMPO).contains(tempo))
        .ok_or_else(|| {
            wrong(
                format!(
                    "{said} is no tempo the board's slider takes: a whole number of beats a minute from \
                     {LEAST_TEMPO} to {MOST_TEMPO}"
                ),
                format!("give a tempo from {LEAST_TEMPO} to {MOST_TEMPO}, such as {TEMPO}"),
            )
        })
}

/// The time `word` gives, which `said` says where.
fn time(word: &str, said: &str) -> Result<Time, Failure> {
    Time::read(word).ok_or_else(|| {
        wrong(
            format!("{said} is no time the kit reads"),
            format!(
                "give beats a bar from 1 to {MOST_BEATS}, / and the note a beat is, 1, 2, 4, 8 or 16, such as 4/4, \
                 3/4 or 6/8"
            ),
        )
    })
}

/// The bar `text` holds in `time`, its numerals spelled in `key`, after the bar `before`; or why it is none.
fn bar(text: &str, time: Time, key: Option<&Key>, before: Option<&Bar>) -> Result<Bar, Failure> {
    let words: Vec<Word> = text
        .split_whitespace()
        .map(|word| self::word(word, key))
        .collect::<Result<_, _>>()?;
    if words.iter().any(|word| matches!(word, Word::Repeat)) {
        if words.len() > 1 {
            return Err(wrong(
                format!("`{text}` holds `%` among other words, and `%` stands alone in its bar"),
                BAR_HINT,
            ));
        }
        return before.cloned().ok_or_else(|| {
            wrong(
                "`%` repeats the bar before, and this is the song's first bar".to_owned(),
                BAR_HINT,
            )
        });
    }
    let count = words.len() as u32;
    if !time.beats.is_multiple_of(count) {
        return Err(wrong(
            format!(
                "`{text}` holds {count} words, which do not divide the bar's {} beats evenly",
                time.beats
            ),
            format!("write one word a beat, `.` holding the chord before; {BAR_HINT}"),
        ));
    }
    let step = time.beats / count;
    let slots = words
        .into_iter()
        .enumerate()
        .filter_map(|(index, word)| match word {
            Word::Sound(sound) => Some((index as u32 * step, sound)),
            _ => None,
        })
        .collect();
    Ok(Bar { slots })
}

/// The row of words `text` gives, a `>` line's after its `>`, over a line of `bars` bars in `time`; or why it is
/// none.
fn sung(text: &str, bars: usize, time: Time) -> Result<Sung, Failure> {
    let mut pieces = text.split('|');
    let pickup = tidy(pieces.next().unwrap_or_default());
    let mut pieces: Vec<&str> = pieces.collect();
    // A closing `|` leaves nothing after it.
    if pieces.last().is_some_and(|piece| piece.trim().is_empty()) {
        pieces.pop();
    }
    if pieces.len() > bars {
        return Err(wrong(
            format!(
                "its words take {} bars, and the line of bars above it holds {bars}",
                pieces.len()
            ),
            WORDS_HINT,
        ));
    }
    let mut words = Vec::new();
    for (bar, piece) in pieces.iter().enumerate() {
        let places: Vec<&str> = piece.split('/').collect();
        let count = places.len() as u32;
        if !time.beats.is_multiple_of(count) {
            return Err(wrong(
                format!(
                    "bar {} of its words, `{}`, takes {count} places, which do not divide the bar's {} beats evenly",
                    bar + 1,
                    piece.trim(),
                    time.beats
                ),
                WORDS_HINT,
            ));
        }
        let step = time.beats / count;
        for (place, run) in places.iter().enumerate() {
            let run = tidy(run);
            if !run.is_empty() {
                words.push((bar as u32 * time.beats + place as u32 * step, run));
            }
        }
    }
    if let Some(long) = std::iter::once(&pickup)
        .chain(words.iter().map(|(_, run)| run))
        .find(|run| run.len() > MAX_LABEL_BYTES)
    {
        return Err(wrong(
            format!(
                "a run of its words holds {} bytes, and a text on the board at most {MAX_LABEL_BYTES}",
                long.len()
            ),
            WORDS_HINT,
        ));
    }
    Ok(Sung { pickup, words })
}

/// `text` with each run of white space one space, and none at its ends.
fn tidy(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What `word` of a bar is, its numerals spelled in `key`; or why the kit cannot read it.
fn word(word: &str, key: Option<&Key>) -> Result<Word, Failure> {
    match word {
        "." => return Ok(Word::Hold),
        "%" => return Ok(Word::Repeat),
        _ => {}
    }
    if ["N.C.", "N.C", "NC"]
        .iter()
        .any(|rest| rest.eq_ignore_ascii_case(word))
    {
        return Ok(Word::Sound(Sound::Rest));
    }
    // A chord with its frets given is a label and frets, whatever its label begins with: IV=x00232 as Am=x02210.
    if word.contains('=') {
        return Ok(Word::Sound(Sound::Chord(Box::new(chord::read(word)?))));
    }
    let named = match Numeral::read(word) {
        Some(Ok(numeral)) => {
            let key = key.ok_or_else(|| {
                wrong(
                    format!("`{word}` is a numeral, and the song has no key to spell it in"),
                    format!(
                        "give the key with --key, or with key: in the song file; {NUMERAL_HINT}"
                    ),
                )
            })?;
            chord::named(word, key.chord_of(&numeral))?
        }
        Some(Err(why)) => {
            return Err(wrong(
                format!("`{word}` is no numeral the kit reads: {why}"),
                NUMERAL_HINT,
            ));
        }
        None => chord::read(word)?,
    };
    Ok(Word::Sound(Sound::Chord(Box::new(named))))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The song of the bars `text`, with `said`.
    fn bars(text: &str, said: Said<'_>) -> Song {
        Song::read(Source::Bars(text), said).unwrap_or_else(|failure| panic!("{text}: {failure:?}"))
    }

    /// The failure of the bars `text`, with `said`.
    fn refused(text: &str, said: Said<'_>) -> Failure {
        Song::read(Source::Bars(text), said).unwrap_err()
    }

    /// Each bar's slots of `song`, as beats and names.
    fn slots(song: &Song) -> Vec<Vec<(u32, String)>> {
        song.bars
            .iter()
            .map(|bar| {
                bar.slots
                    .iter()
                    .map(|(beat, sound)| (*beat, sound.name().to_owned()))
                    .collect()
            })
            .collect()
    }

    /// The spans of the whole of `song`, as beats and names.
    fn spans(song: &Song) -> Vec<(u32, u32, String)> {
        song.spans(0..song.bars.len())
            .into_iter()
            .map(|span| (span.from, span.to, span.sound.name().to_owned()))
            .collect()
    }

    /// The span `from`-`to` of `name`.
    fn span(from: u32, to: u32, name: &str) -> (u32, u32, String) {
        (from, to, name.to_owned())
    }

    /// The A key.
    const IN_A: Said<'static> = Said {
        key: Some("A"),
        tempo: None,
        time: None,
        per_line: None,
    };

    #[test]
    fn a_bar_holds_one_chord_one_word_a_beat_or_an_even_division_and_percent_repeats_the_bar_before()
     {
        let song = bars(
            "A7 | C . . G | C G | % | N.C. | . . D . | Am7 . | E",
            Said::default(),
        );

        assert_eq!(
            slots(&song),
            [
                vec![(0, "A7".to_owned())],
                vec![(0, "C".to_owned()), (3, "G".to_owned())],
                vec![(0, "C".to_owned()), (2, "G".to_owned())],
                vec![(0, "C".to_owned()), (2, "G".to_owned())],
                vec![(0, "N.C.".to_owned())],
                vec![(2, "D".to_owned())],
                vec![(0, "Am7".to_owned())],
                vec![(0, "E".to_owned())],
            ]
        );
        // A chord held on is one span; N.C. is one; `.` at a bar's start holds the chord before.
        assert_eq!(
            spans(&song),
            [
                span(0, 4, "A7"),
                span(4, 7, "C"),
                span(7, 8, "G"),
                span(8, 10, "C"),
                span(10, 12, "G"),
                span(12, 14, "C"),
                span(14, 16, "G"),
                span(16, 22, "N.C."),
                span(22, 24, "D"),
                span(24, 28, "Am7"),
                span(28, 32, "E"),
            ]
        );
        assert_eq!(song.beats(), 32);
        assert_eq!(
            (song.time, song.tempo, song.key),
            (Time { beats: 4, unit: 4 }, TEMPO, None)
        );
        assert_eq!(song.parts, []);
        // Four bars a line, unless --per-line says otherwise.
        assert_eq!(
            song.lines,
            [Line { first: 0, count: 4 }, Line { first: 4, count: 4 }]
        );
        let three = bars(
            "A | B | C | D | E",
            Said {
                per_line: Some("3"),
                ..Said::default()
            },
        );
        assert_eq!(
            three.lines,
            [Line { first: 0, count: 3 }, Line { first: 3, count: 2 }]
        );
        // In 3/4, three words a beat each, and in 6/8, two of three beats each.
        let waltz = bars(
            "C . G | Am Em",
            Said {
                time: Some("6/8"),
                ..Said::default()
            },
        );
        assert_eq!(
            slots(&waltz),
            [
                vec![(0, "C".to_owned()), (4, "G".to_owned())],
                vec![(0, "Am".to_owned()), (3, "Em".to_owned())],
            ]
        );
    }

    #[test]
    fn numerals_are_spelled_from_the_key() {
        let blues = bars(
            "I7 | IV7 | I7 | I7 | IV7 | IV7 | I7 | I7 | V7 | IV7 | I7 | V7",
            IN_A,
        );
        let written = bars(
            "A7 | D7 | A7 | A7 | D7 | D7 | A7 | A7 | E7 | D7 | A7 | E7",
            IN_A,
        );
        assert_eq!(blues, written);
        assert_eq!(
            slots(&bars(
                "ii7 | iii | vi | bVII | vii° | IV | I/3 | #iv° | V+ | IV/6 | V/7",
                IN_A
            ))
            .into_iter()
            .map(|bar| bar[0].1.clone())
            .collect::<Vec<_>>(),
            [
                "Bm7", "C#m", "F#m", "G", "G#dim", "D", "A/C#", "D#dim", "Eaug", "D/F#", "E/G#"
            ]
        );
        // The numeral of each chord in the key, which the board writes under its name, reads back as it.
        let key = Key::read("A").unwrap();
        for word in [
            "I7", "ii7", "iii", "vi", "bVII", "vii°", "viiø7", "vii°7", "IVmaj7", "V+", "I/3",
            "#iv°", "IV/6", "I/b3",
        ] {
            let Some(Ok(numeral)) = Numeral::read(word) else {
                panic!("{word}");
            };
            assert_eq!(key.numeral_of(&key.chord_of(&numeral)), word);
        }
        // A minor key counts its own scale, as the circle's numerals do: III is C, VII G.
        let minor = bars(
            "i | III | iv | v | VI | VII",
            Said {
                key: Some("A minor"),
                ..Said::default()
            },
        );
        assert_eq!(
            slots(&minor)
                .into_iter()
                .map(|bar| bar[0].1.clone())
                .collect::<Vec<_>>(),
            ["Am", "C", "Dm", "Em", "F", "G"]
        );
        // A flat before III, VI or VII names the same degree in a minor key, as songs write it; vii° and its sevenths
        // stand on the raised seventh, and the bass's 3 is the minor key's own.
        let named = |text: &str| {
            slots(&bars(
                text,
                Said {
                    key: Some("A minor"),
                    ..Said::default()
                },
            ))
            .into_iter()
            .map(|bar| bar[0].1.clone())
            .collect::<Vec<_>>()
        };
        assert_eq!(named("i | bVII | bVI | V"), ["Am", "G", "F", "E"]);
        assert_eq!(named("i | VII | VI | V"), ["Am", "G", "F", "E"]);
        assert_eq!(
            named("vii° | vii°7 | viiø7 | vii | i/3 | bIII"),
            ["G#dim", "G#dim7", "G#m7b5", "Gm", "Am/C", "C"]
        );
    }

    #[test]
    fn a_word_with_frets_given_is_a_chord_whatever_its_label_and_a_files_first_line_after_a_bom_reads()
     {
        // Labels that begin as numerals, read as `guitar chord` reads them, with a key or without.
        let song = bars("IV=x00232 | Vamp=x02200 | intro=x02210 | I", IN_A);
        assert_eq!(
            slots(&song)
                .into_iter()
                .map(|bar| bar[0].1.clone())
                .collect::<Vec<_>>(),
            ["IV", "Vamp", "intro", "A"]
        );
        let Sound::Chord(named) = &song.bars[0].slots[0].1 else {
            panic!("IV=x00232 is a chord");
        };
        assert_eq!(
            named.fingerings[0].frets,
            [None, Some(0), Some(0), Some(2), Some(3), Some(2)]
        );
        let unkeyed = bars("IV=x00232 | Vamp=x02200 | intro=x02210", Said::default());
        assert_eq!(unkeyed.bars[1].slots[0].1.name(), "Vamp");
        // A file that starts with a byte-order mark, its first line bars.
        let song = Song::read(
            Source::File {
                path: "bom.txt",
                text: "\u{feff}| A | D |\n| E |",
            },
            Said::default(),
        )
        .unwrap();
        assert_eq!(
            slots(&song),
            [
                vec![(0, "A".to_owned())],
                vec![(0, "D".to_owned())],
                vec![(0, "E".to_owned())]
            ]
        );
        assert_eq!(
            song.lines,
            [Line { first: 0, count: 2 }, Line { first: 2, count: 1 }]
        );
    }

    #[test]
    fn a_song_file_has_a_head_parts_and_comments_and_its_lines_are_the_boards() {
        let text = "\u{feff}title: Twelve-bar blues in A\nkey: A\ntempo: 100\ntime: 4/4\n\n# The verse, twice over\n\
                    [Verse]\n| I7 | IV7 | I7 | I7 |\n| IV7 | IV7 | I7 | I7 |\n[Turnaround]\n| V7 | IV7 | I7 | V7 |\n";
        let song = Song::read(
            Source::File {
                path: "blues.txt",
                text,
            },
            Said::default(),
        )
        .unwrap();
        assert_eq!(song.title.as_deref(), Some("Twelve-bar blues in A"));
        assert_eq!(song.key, Key::read("A"));
        assert_eq!((song.tempo, song.time.name()), (100, "4/4".to_owned()));
        assert_eq!(
            song.lines,
            [
                Line { first: 0, count: 4 },
                Line { first: 4, count: 4 },
                Line { first: 8, count: 4 }
            ]
        );
        assert_eq!(
            song.parts,
            [
                Part {
                    name: "Verse".to_owned(),
                    first: 0,
                    count: 8
                },
                Part {
                    name: "Turnaround".to_owned(),
                    first: 8,
                    count: 4
                }
            ]
        );
        assert_eq!(
            song.bars,
            bars(
                "A7 | D7 | A7 | A7 | D7 | D7 | A7 | A7 | E7 | D7 | A7 | E7",
                IN_A
            )
            .bars
        );
        // The options win over the head.
        let fast = Song::read(
            Source::File {
                path: "blues.txt",
                text,
            },
            Said {
                key: Some("E"),
                tempo: Some("180"),
                ..Said::default()
            },
        )
        .unwrap();
        assert_eq!((fast.tempo, fast.bars[0].slots[0].1.name()), (180, "E7"));
        // A part's spans start with what sounds at its start.
        let held = Song::read(
            Source::File {
                path: "held.txt",
                text: "| C | G |\n[Out]\n| . . Am . |",
            },
            Said::default(),
        )
        .unwrap();
        assert_eq!(
            held.spans(2..3)
                .into_iter()
                .map(|span| (span.from, span.to, span.sound.name().to_owned()))
                .collect::<Vec<_>>(),
            [span(8, 10, "G"), span(10, 12, "Am")]
        );
    }

    #[test]
    fn each_word_the_kit_cannot_read_is_refused_at_its_place_with_a_hint() {
        for (text, said, says, hints) in [
            (
                "A7 | H7",
                Said::default(),
                "bar 2: `H7` is no chord",
                "such as A, Am",
            ),
            (
                "A7 | C G D",
                Said::default(),
                "bar 2: `C G D` holds 3 words, which do not divide the bar's 4 beats",
                "| C . . G |",
            ),
            (
                "I7 | IV7",
                Said::default(),
                "bar 1: `I7` is a numeral, and the song has no key",
                "--key",
            ),
            (
                "I7 | ivmaj7",
                IN_A,
                "bar 2: `ivmaj7` is no numeral the kit reads: a lowercase numeral is minor",
                "vii°",
            ),
            (
                "I7 | VIII",
                IN_A,
                "bar 2: `VIII` is no numeral the kit reads: `I` is no quality",
                "bVII",
            ),
            (
                "I7 | I/C#",
                IN_A,
                "bar 2: `I/C#` is no numeral the kit reads: `C#` after the / is a note",
                "IV/6",
            ),
            (
                "I7 | iisus4",
                IN_A,
                "bar 2: `iisus4` is no numeral the kit reads: a lowercase numeral is minor, and `sus4` is a quality \
                 with no minor third",
                "vii°",
            ),
            (
                "% | A",
                Said::default(),
                "bar 1: `%` repeats the bar before",
                "N.C.",
            ),
            (
                "A | % G",
                Said::default(),
                "bar 2: `% G` holds `%` among other words",
                "N.C.",
            ),
            (
                ". . A . | A",
                Said::default(),
                "bar 1: the song's first bar begins with `.`",
                "N.C.",
            ),
            (
                "Cmaj7/B",
                Said::default(),
                "bar 1: `Cmaj7/B` is a chord the kit knows no fingering for",
                "Am=x02210",
            ),
            (
                "A",
                Said {
                    key: Some("H"),
                    ..Said::default()
                },
                "`--key H` is no key",
                "Ebm",
            ),
            (
                "A",
                Said {
                    key: Some("A#"),
                    ..Said::default()
                },
                "would need 10 sharps",
                "write Bb",
            ),
            (
                "A",
                Said {
                    tempo: Some("300"),
                    ..Said::default()
                },
                "`--tempo 300` is no tempo",
                "from 30 to 240",
            ),
            (
                "A",
                Said {
                    time: Some("5/3"),
                    ..Said::default()
                },
                "`--time 5/3` is no time",
                "6/8",
            ),
            (
                "A",
                Said {
                    per_line: Some("9"),
                    ..Said::default()
                },
                "`--per-line 9`",
                "from 1 to 8",
            ),
            ("| |", Said::default(), "the song holds no bars", "--file"),
        ] {
            let failure = refused(text, said);
            assert_eq!(failure.code, Code::BadArguments, "{text}");
            assert!(
                failure.message.contains(says),
                "{text}: {}",
                failure.message
            );
            assert!(failure.hint.contains(hints), "{text}: {}", failure.hint);
        }
        for (text, says, hints) in [
            (
                "| A |\n| H7 |",
                "song.txt, line 2, bar 1: `H7` is no chord",
                "such as A, Am",
            ),
            (
                "capo: 2\n| A |",
                "song.txt, line 1: `capo` is no head",
                "title:",
            ),
            (
                "key: A\nkey: E\n| A |",
                "song.txt, line 2: `key` is given twice",
                "title:",
            ),
            (
                "tempo: fast\n| A |",
                "song.txt, line 1: `fast` is no tempo",
                "from 30 to 240",
            ),
            (
                "A7 D7",
                "song.txt, line 1: `A7 D7` is neither a line of bars",
                "[Name]",
            ),
            (
                "[Verse]\n[Chorus]\n| A |",
                "song.txt, line 1: the part [Verse] holds no bars",
                "[Name]",
            ),
            (
                "[ ]\n| A |",
                "song.txt, line 1: `[ ]` starts a part with no name",
                "[Verse]",
            ),
            (
                "| A | A | A | A | A | A | A | A | A |",
                "line 1 holds 9 bars, and a line of the board holds at most 8",
                "in two",
            ),
            (
                "[Verse] | A |",
                "song.txt, line 1: `[Verse] | A |` holds more than a part's name: a `[Name]` line holds the name \
                 alone",
                "its bars on the lines after it",
            ),
        ] {
            let failure = Song::read(
                Source::File {
                    path: "song.txt",
                    text,
                },
                Said::default(),
            )
            .unwrap_err();
            assert!(
                failure.message.contains(says),
                "{text}: {}",
                failure.message
            );
            assert!(failure.hint.contains(hints), "{text}: {}", failure.hint);
        }
        let per_line = Song::read(
            Source::File {
                path: "song.txt",
                text: "| A |",
            },
            Said {
                per_line: Some("2"),
                ..Said::default()
            },
        )
        .unwrap_err();
        assert!(
            per_line.message.contains("`--per-line`"),
            "{}",
            per_line.message
        );
    }

    #[test]
    fn a_song_past_a_limit_is_refused_with_a_hint_to_split_it() {
        let bars_of = |count: usize, word: &str| vec![word; count].join(" | ");
        let per_line = |count: &'static str| Said {
            per_line: Some(count),
            ..Said::default()
        };
        // 64 lines of 8 bars, the most a song holds; a bar more takes 65 lines.
        let most = MOST_LINES * MOST_PER_LINE;
        let at_most = bars(&bars_of(most, "A"), per_line("8"));
        assert_eq!((at_most.bars.len(), at_most.lines.len()), (512, 64));
        let more = refused(&bars_of(most + 1, "A"), per_line("8"));
        assert!(
            more.message
                .contains("at most 64 lines of bars, and this song takes 65"),
            "{}",
            more.message
        );
        assert!(more.hint.contains("boards of their own"), "{}", more.hint);
        // 257 bars at 4 a line take 65 lines, and fit at 5.
        let more = refused(&bars_of(257, "A"), Said::default());
        assert!(
            more.message.contains("this song takes 65"),
            "{}",
            more.message
        );
        assert!(
            more.hint.contains("give --per-line 5 or more, up to 8"),
            "{}",
            more.hint
        );
        assert_eq!(bars(&bars_of(257, "A"), per_line("5")).lines.len(), 52);
        let one = refused(&bars_of(65, "A"), per_line("1"));
        assert!(one.hint.contains("--per-line 2 or more"), "{}", one.hint);

        let changes: Vec<&str> = ["A", "D"]
            .iter()
            .copied()
            .cycle()
            .take(MOST_CHANGES)
            .collect();
        assert_eq!(
            spans(&bars(&changes.join(" | "), per_line("8"))).len(),
            MOST_CHANGES
        );
        let more: Vec<&str> = ["A", "D"]
            .iter()
            .copied()
            .cycle()
            .take(MOST_CHANGES + 1)
            .collect();
        let more = refused(&more.join(" | "), per_line("8"));
        assert!(
            more.message
                .contains("at most 200 changes of chord, and this song has 201"),
            "{}",
            more.message
        );

        // 20 parts read, and 21 are refused: the expressions that loop a part name each; a file's 65 lines are a
        // line too many, its bars 8 a line at most.
        let parts = |count: usize| {
            (0..count)
                .map(|part| format!("[Part {part}]\n| A |\n"))
                .collect::<String>()
        };
        let file = |text: &str| {
            Song::read(
                Source::File {
                    path: "song.txt",
                    text,
                },
                Said::default(),
            )
        };
        assert_eq!(file(&parts(MOST_PARTS)).unwrap().parts.len(), 20);
        let more = file(&parts(MOST_PARTS + 1)).unwrap_err();
        assert!(
            more.message
                .contains("at most 20 parts, and this song has 21"),
            "{}",
            more.message
        );
        assert!(more.hint.contains("boards of their own"), "{}", more.hint);
        let lines = "| A |\n".repeat(MOST_LINES + 1);
        let more = file(&lines).unwrap_err();
        assert!(
            more.message.contains("this song takes 65"),
            "{}",
            more.message
        );
        assert!(
            more.hint.contains("up to 8 bars on a line of the file"),
            "{}",
            more.hint
        );
    }

    #[test]
    fn a_line_of_bars_takes_the_words_sung_over_it_each_at_its_beat_with_a_pickup_and_its_verses() {
        let text = "time: 4/4\n[Verse]\n| Am Em | C F |\n> Oh the | river / runs down | to the / / sea / and |\n\
                    # the second verse\n>  |  rain  falls  /  over | / / / the |\n| Dm | F E7 |\n";
        let song = Song::read(
            Source::File {
                path: "song.txt",
                text,
            },
            Said::default(),
        )
        .unwrap();
        let run = |beat: u32, words: &str| (beat, words.to_owned());
        assert_eq!(
            song.sung,
            [
                vec![
                    Sung {
                        pickup: "Oh the".to_owned(),
                        words: vec![
                            run(0, "river"),
                            run(2, "runs down"),
                            run(4, "to the"),
                            run(6, "sea"),
                            run(7, "and")
                        ]
                    },
                    Sung {
                        pickup: String::new(),
                        words: vec![run(0, "rain falls"), run(2, "over"), run(7, "the")]
                    }
                ],
                vec![]
            ]
        );
    }

    #[test]
    fn words_with_no_line_of_bars_above_them_or_that_do_not_fit_it_are_refused_where_they_are() {
        let read = |text: &str| {
            Song::read(
                Source::File {
                    path: "song.txt",
                    text,
                },
                Said::default(),
            )
        };
        // Before the first bars, after a part's name, and after a head, a `>` line is under no line of bars.
        for text in [
            "> la |\n| A |\n",
            "| A |\n[Chorus]\n> la |\n| D |\n",
            "| A |\ntempo: 90\n> la |\n",
        ] {
            let failure = read(text).unwrap_err();
            assert!(
                failure.message.contains("above it, and none is"),
                "{}",
                failure.message
            );
        }
        let wider = read("| A | D |\n> | la | la | la |\n").unwrap_err();
        assert!(
            wider.message.contains(
                "song.txt, line 2: its words take 3 bars, and the line of bars above it holds 2"
            ),
            "{}",
            wider.message
        );
        let uneven = read("| A |\n> | la / la / la |\n").unwrap_err();
        assert!(
            uneven.message.contains(
                "song.txt, line 2: bar 1 of its words, `la / la / la`, takes 3 places, which do not divide the \
                 bar's 4 beats evenly"
            ),
            "{}",
            uneven.message
        );
        assert!(
            uneven.hint.contains("/ into as many places"),
            "{}",
            uneven.hint
        );
        let five = read(&format!("| A |\n{}", "> la\n".repeat(MOST_ROWS + 1))).unwrap_err();
        assert!(
            five.message.contains(
                "song.txt, line 6: the line of bars above it has 4 rows of words already"
            ),
            "{}",
            five.message
        );
        // 1,000 runs read, the most a song holds, and a pickup more is refused.
        let runs = |last: &str| {
            format!(
                "{}| A | A | A | A |\n> {last}\n",
                "| A | A | A | A |\n> | a/b/c/d | a/b/c/d | a/b/c/d | a/b/c/d |\n".repeat(62)
            )
        };
        assert!(read(&runs("| a/b/c/d | a/b/c/d |")).is_ok());
        let more = read(&runs("x | a/b/c/d | a/b/c/d |")).unwrap_err();
        assert!(
            more.message
                .contains("at most 1000 runs of words, and this song has 1001"),
            "{}",
            more.message
        );
    }
}
