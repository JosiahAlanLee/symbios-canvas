//! Styled text and code views (canvas #44): runs of text in colours, each a [`Span`], as the kinds `styled` and
//! `code` carry them.
//!
//! - A styled text is a list of spans drawn as one wrapped flow: `{"kind": "styled", "spans": [...]}`. The store keeps
//!   it as the JSON object `{"spans": [...]}` ([`check_styled`], [`read_styled`]).
//! - A code view is a list of lines, each one row of a monospaced font, numbered, with marked lines, and in a diff
//!   with the lines added and removed ([`CodeView`], [`read_code`]). The store keeps it as the JSON object of its
//!   fields, those that hold their default left out.
//! - A colour is a name the canvas shades for its theme, or `#rrggbb`, drawn as given ([`Color`]). The canvas knows
//!   no languages: the colours are the agent's, or the kit's.
//!
//! Reading copies nothing: a line is read by a visitor of its own, as a table's cell is, and the lines and the spans
//! are counted as they are read, so that reading stops past [`MAX_CODE_LINES`] or [`MAX_SPANS`]. A content past a
//! cap is [`Code::TooLarge`] ([`content_cap_failure`](crate::content_cap_failure)); what reads but breaks a rule, a
//! colour no name and no `#rrggbb`, a size out of its range, a line end in a line, is [`Code::BadContent`] at its
//! place, such as `lines[12][3].color`, as a table's rows that disagree with its columns are.

use std::fmt;

use serde::de::{self, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};

use crate::{Code, Failure, MAX_CODE_LINES, MAX_MARKS, MAX_SPANS, check_label};

/// The least `size` a span takes, times the body size.
pub const MIN_SPAN_SIZE: f64 = 0.5;

/// The most `size` a span takes, times the body size.
pub const MAX_SPAN_SIZE: f64 = 4.0;

/// The highest number a code view's line has: its `first`, a line's `old` and `new`, and a mark's lines keep to 0 to
/// it.
pub const MAX_LINE_NUMBER: u64 = 1_000_000_000;

/// A colour a span gives, as `color` or `background`: a name the canvas shades for its theme, or `#rrggbb`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Color {
    /// A name the canvas shades for its theme: a light shade on the dark theme, a dark one on the light theme, and
    /// as a background a faint tint of its hue.
    Named(ColorName),
    /// Red, green and blue, drawn as given whatever the theme.
    Rgb([u8; 3]),
}

impl Color {
    /// The colour `text` names: one of [`ColorName::ALL`] by its name, or `#rrggbb` in hexadecimal digits of either
    /// case; none for anything else.
    pub fn parse(text: &str) -> Option<Self> {
        if let Some(hex) = text.strip_prefix('#') {
            if hex.len() != 6 || !hex.bytes().all(|digit| digit.is_ascii_hexdigit()) {
                return None;
            }
            let byte = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
            return Some(Self::Rgb([byte(0)?, byte(2)?, byte(4)?]));
        }
        ColorName::ALL
            .into_iter()
            .find(|name| name.name() == text)
            .map(Self::Named)
    }
}

/// The colours a span names, which the canvas shades for its theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColorName {
    /// `red`.
    Red,
    /// `orange`.
    Orange,
    /// `yellow`.
    Yellow,
    /// `green`.
    Green,
    /// `teal`.
    Teal,
    /// `blue`.
    Blue,
    /// `purple`.
    Purple,
    /// `pink`.
    Pink,
    /// `gray`.
    Gray,
}

impl ColorName {
    /// Every name, in the order the protocol lists them.
    pub const ALL: [Self; 9] = [
        Self::Red,
        Self::Orange,
        Self::Yellow,
        Self::Green,
        Self::Teal,
        Self::Blue,
        Self::Purple,
        Self::Pink,
        Self::Gray,
    ];

    /// The name, as a span gives it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Red => "red",
            Self::Orange => "orange",
            Self::Yellow => "yellow",
            Self::Green => "green",
            Self::Teal => "teal",
            Self::Blue => "blue",
            Self::Purple => "purple",
            Self::Pink => "pink",
            Self::Gray => "gray",
        }
    }
}

/// The colours a span may name, as a message lists them.
fn colors_listed() -> String {
    let names: Vec<&str> = ColorName::ALL.iter().map(|name| name.name()).collect();
    format!("one of {}, or #rrggbb", names.join(", "))
}

/// A run of text in one style: one of a styled text's `spans`, or of a code view's line.
///
/// ```json
/// {"text": "fn", "color": "purple", "strong": true}
/// {"text": "warning", "color": "#b00020", "background": "yellow", "italic": true, "size": 1.5}
/// ```
///
/// Only `text` is required, and it may be empty. A code view's span takes `color`, `background`, `strong` and
/// `italic`: every line keeps one height and one font.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Span {
    /// The words. In a styled text a `\n` breaks the line; a code view's line holds none.
    pub text: String,
    /// The colour of the words ([`Color`]); the theme's text colour when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// The colour behind the words ([`Color`]), a name drawn as a faint tint of its hue; none when not given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    /// Whether the words are strong: in the theme's strong text colour, unless `color` gives one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub strong: bool,
    /// Whether the words slant.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    /// Whether the words are in the monospaced font; a styled text's only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mono: bool,
    /// The size of the words, [`MIN_SPAN_SIZE`] to [`MAX_SPAN_SIZE`] times the body size, 1 when not given; a styled
    /// text's only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<f64>,
    /// The name of a link of its item ([`Links`](crate::Links)), whose actions a click on the span runs, in place of
    /// the item's `do`; a styled text's only. The item must have a link of that name ([`check_span_links`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

impl Span {
    /// A span of the words `text` in the theme's text colour.
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    /// Whether it keeps its rules, at `place`, such as `spans[3]`: its colours names or `#rrggbb`, its size within
    /// its range; in a code view's line (`in_code`), no line end, and none of `size`, `mono` and `link`. Each fault is
    /// [`Code::BadContent`]. Whether its `link` names a link its item has, [`check_span_links`] checks.
    fn check(&self, place: &str, in_code: bool) -> Result<(), Failure> {
        if in_code {
            for (field, given) in [
                ("size", self.size.is_some()),
                ("mono", self.mono),
                ("link", self.link.is_some()),
            ] {
                if given {
                    return Err(Failure::new(
                        Code::BadContent,
                        format!(
                            "`{place}` gives `{field}`, which a code view's span does not take: every line keeps one \
                             height and one font"
                        ),
                        "leave `size`, `mono` and `link` out of a code view's spans; a span of a styled text takes \
                         them",
                    ));
                }
            }
            check_one_line(place, &self.text)?;
        }
        for (field, given) in [("color", &self.color), ("background", &self.background)] {
            if let Some(given) = given
                && Color::parse(given).is_none()
            {
                return Err(Failure::new(
                    Code::BadContent,
                    format!(
                        "`{place}.{field}` is {given:?}, and a colour is {}",
                        colors_listed()
                    ),
                    "name a colour the canvas shades for its theme, or give #rrggbb in hexadecimal digits, drawn as \
                     given",
                ));
            }
        }
        if let Some(size) = self.size
            && !(MIN_SPAN_SIZE..=MAX_SPAN_SIZE).contains(&size)
        {
            return Err(Failure::new(
                Code::BadContent,
                format!(
                    "`{place}.size` is {size}, and a span's size is {MIN_SPAN_SIZE} to {MAX_SPAN_SIZE} times the \
                     body size"
                ),
                "give a size from 0.5 to 4, or leave it out for the body size",
            ));
        }
        Ok(())
    }
}

/// The names of the links `spans` name, sorted, each once: what a styled text's held content keeps
/// ([`HeldContent::Styled`](crate::HeldContent::Styled)), so that its item's `links` can be checked against it
/// without reading the content again.
pub fn span_links(spans: &[Span]) -> Vec<String> {
    let mut names: Vec<String> = spans.iter().filter_map(|span| span.link.clone()).collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// Whether every span of `spans`, a styled text's, that names a link names one of `links`, its item's: the first that
/// does not is [`Code::BadContent`], at its place, such as `content.spans[4].link`.
pub fn check_span_links(spans: &[Span], links: &crate::Links) -> Result<(), Failure> {
    for (index, span) in spans.iter().enumerate() {
        if let Some(name) = &span.link
            && !links.has(name)
        {
            return Err(missing_link(&format!("content.spans[{index}].link"), name));
        }
    }
    Ok(())
}

/// The failure for a span, at `place`, that names the link `name`, which its item's `links` lack.
pub fn missing_link(place: &str, name: &str) -> Failure {
    Failure::new(
        Code::BadContent,
        format!("`{place}` names the link `{name}`, and the item's `links` have none of that name"),
        format!(
            "give the item the link in `links`, beside its `do`: {{\"links\": {{\"{name}\": [{{\"send\": \
             \"{name}\"}}]}}}}; or leave `link` out of the span"
        ),
    )
}

/// Whether the words `text` of a code view's line, at `place`, hold no line end, [`Code::BadContent`] otherwise.
fn check_one_line(place: &str, text: &str) -> Result<(), Failure> {
    if text.contains(['\n', '\r']) {
        return Err(Failure::new(
            Code::BadContent,
            format!("`{place}` holds a line end, and a code view's line is one line"),
            "give each line of the code as a line of its own, without its `\\n` or `\\r`",
        ));
    }
    Ok(())
}

/// Whether a styled text's `spans` keep their rules: at most [`MAX_SPANS`] of them, [`Code::TooLarge`] otherwise,
/// and each as its rules say, [`Code::BadContent`] at its place, such as `spans[3].color`.
pub fn check_styled(spans: &[Span]) -> Result<(), Failure> {
    if spans.len() > MAX_SPANS {
        return Err(spans_too_large());
    }
    for (index, span) in spans.iter().enumerate() {
        span.check(&format!("spans[{index}]"), false)?;
    }
    Ok(())
}

/// A styled text as the canvas's store keeps it: `{"spans": [...]}`.
#[derive(Serialize)]
pub struct StoredStyled<'a> {
    /// Its spans, in their order.
    pub spans: &'a [Span],
}

/// A styled text as the store keeps it, the JSON object of its spans ([`StoredStyled`]), read with its spans counted
/// as they are read, and checked as a put of it is ([`check_styled`]). Its bytes are a file's or the store's, never a
/// call's: it travels by its hash, and counts against a [`MAX_SPANS`] of its own while a
/// [`SharedCells`](crate::SharedCells) lives too.
pub fn read_styled(bytes: &[u8]) -> Result<Vec<Span>, Failure> {
    /// The stored object, its one field there.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Stored {
        #[serde(deserialize_with = "own_spans")]
        spans: Option<Vec<Span>>,
    }

    let stored: Stored = serde_json::from_slice(bytes).map_err(|error| {
        cap_failure(&error).unwrap_or_else(|| {
            Failure::new(
                Code::BadContent,
                format!("the content is not a styled text, the JSON object of its spans: {error}"),
                "write a styled text as {\"spans\": [{\"text\": \"words\", \"color\": \"red\"}, ...]}",
            )
        })
    })?;
    let spans = stored.spans.unwrap_or_default();
    check_styled(&spans)?;
    Ok(spans)
}

/// A code view: its lines, each one row of a monospaced font, numbered, with marks, and in a diff with the lines
/// added and removed. It is written as the store keeps it: `lines`, and `first`, `diff` and `marks` when they do not
/// hold their default.
///
/// ```json
/// {"lines": ["fn main() {", [{"text": "    run", "color": "blue"}, {"text": "();"}], "}"], "first": 10,
///  "marks": [{"line": 11, "label": "this call"}]}
/// ```
///
/// Its numbers start at `first` and count on, one a line. In a diff each line has two numbers, the old file's and the
/// new one's, both starting at `first`: an added line counts only the new one, a removed line only the old one, and
/// every other line both; a line that gives `old` or `new` sets that number, and the lines after it count on from it.
/// A mark's numbers are the view's: the new file's in a diff.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CodeView {
    /// The lines, top to bottom: 1 to [`MAX_CODE_LINES`].
    pub lines: Vec<CodeLine>,
    /// The number of the first line, 0 to [`MAX_LINE_NUMBER`]; 1 when not given.
    #[serde(skip_serializing_if = "is_one")]
    pub first: u64,
    /// Whether it is a diff, whose lines may be added or removed and have two numbers each.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub diff: bool,
    /// Its marked lines, at most [`MAX_MARKS`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<CodeMark>,
}

/// Whether a code view's `first` is 1, its default, which is written as none.
fn is_one(first: &u64) -> bool {
    *first == 1
}

impl Default for CodeView {
    fn default() -> Self {
        Self {
            lines: Vec::new(),
            first: 1,
            diff: false,
            marks: Vec::new(),
        }
    }
}

impl CodeView {
    /// How many spans it holds, as [`MAX_SPANS`] counts them: a line's spans, and a line given as a string, or as no
    /// spans, as one.
    pub fn spans(&self) -> usize {
        self.lines
            .iter()
            .map(|line| match &line.words {
                LineWords::Text(_) => 1,
                LineWords::Spans(spans) => spans.len().max(1),
            })
            .sum()
    }

    /// Whether it keeps its rules: 1 to [`MAX_CODE_LINES`] lines and at most [`MAX_SPANS`] spans ([`CodeView::spans`])
    /// and [`MAX_MARKS`] marks, [`Code::TooLarge`] past them; each line one line, with spans a code view takes; its
    /// numbers within 0 to [`MAX_LINE_NUMBER`]; `change`, `old` and `new` in a diff only; each mark's first line no
    /// later than its last, and its words within [`MAX_LABEL_BYTES`](crate::MAX_LABEL_BYTES). Each fault but the caps
    /// is [`Code::BadContent`], at its place, such as `lines[12][3].color` or `marks[1]`.
    pub fn check(&self) -> Result<(), Failure> {
        if self.lines.is_empty() {
            return Err(Failure::new(
                Code::BadContent,
                "the code view has no lines",
                "give it at least one line; an empty line is \"\"",
            ));
        }
        if self.lines.len() > MAX_CODE_LINES {
            return Err(lines_too_many());
        }
        if self.spans() > MAX_SPANS {
            return Err(spans_too_large());
        }
        if self.marks.len() > MAX_MARKS {
            return Err(Failure::new(
                Code::TooLarge,
                format!(
                    "the code view has {} marks, past the cap of {MAX_MARKS}",
                    self.marks.len()
                ),
                marks_hint(),
            ));
        }
        check_number("first", self.first)?;
        for (index, line) in self.lines.iter().enumerate() {
            line.check(index, self.diff)?;
        }
        for (index, mark) in self.marks.iter().enumerate() {
            mark.check(&format!("marks[{index}]"))?;
        }
        Ok(())
    }
}

/// Whether a code view's number `number`, which `what` names, keeps to 0 to [`MAX_LINE_NUMBER`].
fn check_number(what: &str, number: u64) -> Result<(), Failure> {
    if number <= MAX_LINE_NUMBER {
        return Ok(());
    }
    Err(Failure::new(
        Code::BadContent,
        format!("`{what}` is {number}, past {MAX_LINE_NUMBER}, the highest number a line has"),
        "number the lines as the file does, from 0 to 1,000,000,000",
    ))
}

/// What to do about a code view's marks past their cap.
fn marks_hint() -> &'static str {
    "mark the lines the person should look at now: a mark of `lines` covers a range"
}

/// One line of a code view: its words, and in a diff whether it was added or removed and the numbers it sets.
///
/// On the wire it is a string; an array of spans; or an object of `text` or `spans`, exactly one of the two, with, in
/// a diff, `change` and `old` or `new`. It is written in the shortest of the three that says it all.
#[derive(Debug, Clone, PartialEq)]
pub struct CodeLine {
    /// Its words.
    pub words: LineWords,
    /// Whether a diff's line was added or removed; none for a line both files have.
    pub change: Option<LineChange>,
    /// The number it has in the old file, from which the old file's numbers count on; a diff's only.
    pub old: Option<u64>,
    /// The number it has in the new file, from which the new file's numbers count on; a diff's only.
    pub new: Option<u64>,
}

impl CodeLine {
    /// A line of the words `text`, uncoloured.
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            words: LineWords::Text(text.into()),
            change: None,
            old: None,
            new: None,
        }
    }

    /// Whether it says more than its words, and is written as an object.
    fn is_object(&self) -> bool {
        self.change.is_some() || self.old.is_some() || self.new.is_some()
    }

    /// Whether the line at `index` of a code view, a diff's or not, keeps its rules ([`CodeView::check`]).
    fn check(&self, index: usize, diff: bool) -> Result<(), Failure> {
        let place = format!("lines[{index}]");
        if !diff {
            for (field, given) in [
                ("change", self.change.is_some()),
                ("old", self.old.is_some()),
                ("new", self.new.is_some()),
            ] {
                if given {
                    return Err(Failure::new(
                        Code::BadContent,
                        format!("`{place}` gives `{field}`, which only a diff's lines have"),
                        "give the view \"diff\": true, or leave `change`, `old` and `new` out of its lines",
                    ));
                }
            }
        }
        for (field, number) in [("old", self.old), ("new", self.new)] {
            if let Some(number) = number {
                check_number(&format!("{place}.{field}"), number)?;
            }
        }
        match &self.words {
            LineWords::Text(text) => check_one_line(&place, text),
            LineWords::Spans(spans) => {
                // Written as an object, its spans are under `spans`; else the line is the array of them.
                let within = if self.is_object() {
                    format!("{place}.spans")
                } else {
                    place
                };
                spans
                    .iter()
                    .enumerate()
                    .try_for_each(|(at, span)| span.check(&format!("{within}[{at}]"), true))
            }
        }
    }
}

impl Serialize for CodeLine {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if !self.is_object() {
            return match &self.words {
                LineWords::Text(text) => serializer.serialize_str(text),
                LineWords::Spans(spans) => spans.serialize(serializer),
            };
        }
        let fields = 1
            + usize::from(self.change.is_some())
            + usize::from(self.old.is_some())
            + usize::from(self.new.is_some());
        let mut map = serializer.serialize_map(Some(fields))?;
        match &self.words {
            LineWords::Text(text) => map.serialize_entry("text", text)?,
            LineWords::Spans(spans) => map.serialize_entry("spans", spans)?,
        }
        if let Some(change) = &self.change {
            map.serialize_entry("change", change)?;
        }
        if let Some(old) = &self.old {
            map.serialize_entry("old", old)?;
        }
        if let Some(new) = &self.new {
            map.serialize_entry("new", new)?;
        }
        map.end()
    }
}

/// The words of a code view's line.
#[derive(Debug, Clone, PartialEq)]
pub enum LineWords {
    /// Words in the theme's text colour.
    Text(String),
    /// Spans, each in its own colour ([`Span`]).
    Spans(Vec<Span>),
}

/// How a diff's line changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineChange {
    /// Only the new file has it: it counts only the new file's number, and is drawn tinted green, with `+`.
    Added,
    /// Only the old file has it: it counts only the old file's number, and is drawn tinted red, with `-`.
    Removed,
}

/// A mark of a code view's lines, `{"line": n}` or `{"lines": [from, to]}`, in the view's numbers (the new file's in a
/// diff), with words drawn after the first line it marks. It covers every line from the first numbered `from` to the
/// last numbered `to`, a diff's removed lines between them too; a mark of lines the view lacks shows nothing there.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(try_from = "MarkWire")]
pub struct CodeMark {
    /// The first and the last number it marks, the same for a mark of one line.
    pub lines: [u64; 2],
    /// Its words, at most [`MAX_LABEL_BYTES`](crate::MAX_LABEL_BYTES); none when not given.
    pub label: Option<String>,
}

impl CodeMark {
    /// Whether it keeps its rules, at `place`, such as `marks[2]`: its numbers within 0 to [`MAX_LINE_NUMBER`] and the
    /// first no later than the last, [`Code::BadContent`] otherwise, and its words within
    /// [`MAX_LABEL_BYTES`](crate::MAX_LABEL_BYTES) ([`check_label`]).
    fn check(&self, place: &str) -> Result<(), Failure> {
        let [from, to] = self.lines;
        check_number(&format!("{place}.lines"), from.max(to))?;
        if from > to {
            return Err(Failure::new(
                Code::BadContent,
                format!(
                    "`{place}` gives `lines` as [{from}, {to}], and its first line comes after its last"
                ),
                "give a mark's lines as [first, last], or one line as `line`",
            ));
        }
        if let Some(label) = &self.label {
            check_label(&format!("label of `{place}`"), label)?;
        }
        Ok(())
    }
}

impl Serialize for CodeMark {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(1 + usize::from(self.label.is_some())))?;
        let [from, to] = self.lines;
        if from == to {
            map.serialize_entry("line", &from)?;
        } else {
            map.serialize_entry("lines", &self.lines)?;
        }
        if let Some(label) = &self.label {
            map.serialize_entry("label", label)?;
        }
        map.end()
    }
}

/// A code view's mark as it is written: `line` or `lines`, and `label`. A field it does not have is refused with
/// what a code view's mark takes, and with where an image's marks go, as those are the marks an agent most likely
/// meant ([`MarkKey`]).
#[derive(Default)]
struct MarkWire {
    line: Option<u64>,
    lines: Option<[u64; 2]>,
    label: Option<String>,
}

/// The fields of a code view's mark.
const MARK_FIELDS: &[&str] = &["line", "lines", "label"];

/// A key of a code view's mark.
enum MarkKey {
    Line,
    Lines,
    Label,
}

impl<'de> Deserialize<'de> for MarkKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Key;

        impl Visitor<'_> for Key {
            type Value = MarkKey;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a field of a code view's mark: `line`, `lines` or `label`")
            }

            fn visit_str<E: de::Error>(self, key: &str) -> Result<MarkKey, E> {
                match key {
                    "line" => Ok(MarkKey::Line),
                    "lines" => Ok(MarkKey::Lines),
                    "label" => Ok(MarkKey::Label),
                    other => Err(E::custom(format!(
                        "unknown field `{other}` in a code view's mark, which takes `line`, a line's number, or \
                         `lines`, [first, last], and `label`; an image's marks go beside `content`, as the item's \
                         `marks`"
                    ))),
                }
            }
        }

        deserializer.deserialize_identifier(Key)
    }
}

impl<'de> Deserialize<'de> for MarkWire {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Mark;

        impl<'de> Visitor<'de> for Mark {
            type Value = MarkWire;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a code view's mark: an object with `line` or `lines`, and `label`")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<MarkWire, A::Error> {
                let mut mark = MarkWire::default();
                while let Some(key) = map.next_key::<MarkKey>()? {
                    match key {
                        MarkKey::Line if mark.line.is_some() => {
                            return Err(de::Error::duplicate_field("line"));
                        }
                        MarkKey::Line => mark.line = map.next_value()?,
                        MarkKey::Lines if mark.lines.is_some() => {
                            return Err(de::Error::duplicate_field("lines"));
                        }
                        MarkKey::Lines => mark.lines = map.next_value()?,
                        MarkKey::Label if mark.label.is_some() => {
                            return Err(de::Error::duplicate_field("label"));
                        }
                        MarkKey::Label => mark.label = map.next_value()?,
                    }
                }
                Ok(mark)
            }

            // A list of the fields in their order, as a derived struct reads one: a known limit.
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<MarkWire, A::Error> {
                let mark = MarkWire {
                    line: seq.next_element()?.flatten(),
                    lines: seq.next_element()?.flatten(),
                    label: seq.next_element()?.flatten(),
                };
                if seq.next_element::<de::IgnoredAny>()?.is_some() {
                    return Err(de::Error::invalid_length(4, &self));
                }
                Ok(mark)
            }
        }

        deserializer.deserialize_struct("MarkWire", MARK_FIELDS, Mark)
    }
}

impl TryFrom<MarkWire> for CodeMark {
    type Error = String;

    fn try_from(wire: MarkWire) -> Result<Self, Self::Error> {
        let lines = match (wire.line, wire.lines) {
            (Some(line), None) => [line, line],
            (None, Some(lines)) => lines,
            (Some(_), Some(_)) => {
                return Err(
                    "a code view's mark gives `line` or `lines`, not both: `line` for one line, `lines` for a range"
                        .into(),
                );
            }
            (None, None) => {
                return Err(
                    "a code view's mark needs `line`, a line's number, or `lines`, [first, last]"
                        .into(),
                );
            }
        };
        Ok(Self {
            lines,
            label: wire.label,
        })
    }
}

/// A code view as the store keeps it, the JSON object of its fields ([`CodeView`]), read with its lines, its spans and
/// its marks counted as they are read, and checked as a put of it is ([`CodeView::check`]). Its bytes are a file's or
/// the store's, never a call's: it travels by its hash, and counts against a [`MAX_SPANS`] of its own while a
/// [`SharedCells`](crate::SharedCells) lives too.
pub fn read_code(bytes: &[u8]) -> Result<CodeView, Failure> {
    /// The stored object: `lines` there, the rest when not at its default.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Stored {
        #[serde(deserialize_with = "own_lines")]
        lines: Vec<CodeLine>,
        #[serde(default)]
        first: Option<u64>,
        #[serde(default)]
        diff: Option<bool>,
        #[serde(default, deserialize_with = "capped_marks")]
        marks: Option<Vec<CodeMark>>,
    }

    let stored: Stored = serde_json::from_slice(bytes).map_err(|error| {
        cap_failure(&error).unwrap_or_else(|| {
            Failure::new(
                Code::BadContent,
                format!("the content is not a code view, the JSON object of its fields: {error}"),
                "write a code view as {\"lines\": [\"fn main() {\", \"}\"], \"first\": 1, \"diff\": false, \
                 \"marks\": [{\"line\": 1}]}, of which only `lines` is needed",
            )
        })
    })?;
    let view = CodeView {
        lines: stored.lines,
        first: stored.first.unwrap_or(1),
        diff: stored.diff.unwrap_or(false),
        marks: stored.marks.unwrap_or_default(),
    };
    view.check()?;
    Ok(view)
}

/// The failure of a styled text or a code view past [`MAX_SPANS`].
fn spans_too_large() -> Failure {
    Failure::new(
        Code::TooLarge,
        format!(
            "a styled text or a code view holds at most {MAX_SPANS} spans, a code view's line given as a string or \
             as no spans counting as one"
        ),
        "show the part that matters, or split it over several items",
    )
}

/// The failure for the styled texts and code views of one call that hold more spans together than one may.
fn call_spans_too_large() -> Failure {
    Failure::new(
        Code::TooLarge,
        format!(
            "the styled texts and code views one call carries hold at most {MAX_SPANS} spans together, a code view's \
             line given as a string or as no spans counting as one"
        ),
        "name a large one by its hash: keep it with `content_put` first, as `canvas board apply` does with one it \
         reads from a file",
    )
}

/// The failure of a code view past [`MAX_CODE_LINES`].
fn lines_too_many() -> Failure {
    Failure::new(
        Code::TooLarge,
        format!("a code view holds at most {MAX_CODE_LINES} lines"),
        "show the lines that matter, or split the code over several items",
    )
}

/// The failure of a code view whose marks pass [`MAX_MARKS`] as they are read.
fn marks_too_many() -> Failure {
    Failure::new(
        Code::TooLarge,
        format!("a code view holds at most {MAX_MARKS} marks"),
        marks_hint(),
    )
}

/// The failure for a read that stopped where a styled text or a code view passed one of its caps, when `error` is
/// that; none for any other fault ([`content_cap_failure`](crate::content_cap_failure)).
pub(crate) fn cap_failure(error: &serde_json::Error) -> Option<Failure> {
    let message = error.to_string();
    [
        spans_too_large(),
        call_spans_too_large(),
        lines_too_many(),
        marks_too_many(),
    ]
    .into_iter()
    .find(|failure| message.starts_with(&failure.message))
    .map(|failure| Failure { message, ..failure })
}

thread_local! {
    /// The spans the styled texts and code views a call carries, read on this thread, may still hold together, while
    /// a [`SharedCells`](crate::SharedCells) lives; none otherwise, when each has [`MAX_SPANS`] of its own. One read
    /// from a file's or the store's bytes ([`read_styled`], [`read_code`]) never counts against it.
    static SHARED_SPANS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Begins one budget of [`MAX_SPANS`] for the styled texts and code views read on this thread, and gives back what
/// was left before, for [`end_shared`].
pub(crate) fn begin_shared() -> Option<usize> {
    SHARED_SPANS.replace(Some(MAX_SPANS))
}

/// Ends the budget [`begin_shared`] began, giving back what was left before it.
pub(crate) fn end_shared(before: Option<usize>) {
    SHARED_SPANS.set(before);
}

/// The spans one styled text or code view may still hold as it is read: its own [`MAX_SPANS`], or, for one a call
/// carries, what the contents read before it in the call left, when that is less.
struct Budget {
    left: usize,
    start: usize,
    shared: Option<usize>,
    past: fn() -> Failure,
}

impl Budget {
    /// The budget of a styled text or code view read from a file's or the store's bytes: its own [`MAX_SPANS`],
    /// whatever a call shares. Such a content travels by its hash, and the canvas reads it back from its store with a
    /// budget of its own.
    fn own() -> Self {
        Self {
            left: MAX_SPANS,
            start: MAX_SPANS,
            shared: None,
            past: spans_too_large,
        }
    }

    /// The budget of a styled text or code view a call carries in its content: its own [`MAX_SPANS`], or what the
    /// contents before it in the call left, while a [`SharedCells`](crate::SharedCells) lives.
    fn in_call() -> Self {
        let shared = SHARED_SPANS.get();
        let start = shared.map_or(MAX_SPANS, |left| left.min(MAX_SPANS));
        // Where what the contents before left binds tighter than a content's own cap, running out is theirs.
        let past = if start < MAX_SPANS {
            call_spans_too_large
        } else {
            spans_too_large
        };
        Self {
            left: start,
            start,
            shared,
            past,
        }
    }

    fn spend<E: de::Error>(&mut self) -> Result<(), E> {
        self.left = self
            .left
            .checked_sub(1)
            .ok_or_else(|| E::custom((self.past)().message))?;
        Ok(())
    }

    /// Gives what was spent back to the call's budget, when one is shared.
    fn end(self) {
        if let Some(left) = self.shared {
            SHARED_SPANS.set(Some(left - (self.start - self.left)));
        }
    }
}

/// Spans read into a list, each spending one of `budget` but the first when `first_free`, as a line's first span is
/// the line's own.
struct SpansSeed<'b> {
    budget: &'b mut Budget,
    first_free: bool,
}

impl<'de> DeserializeSeed<'de> for SpansSeed<'_> {
    type Value = Vec<Span>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Vec<Span>, D::Error> {
        deserializer.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for SpansSeed<'_> {
    type Value = Vec<Span>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a list of spans, each an object with `text`")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<Span>, A::Error> {
        spans_of(seq_spans(&mut seq), self.budget, self.first_free)
    }
}

/// The spans `next` gives, one by one, read into a list, each spending one of `budget` but the first when
/// `first_free`.
fn spans_of<E: de::Error>(
    mut next: impl FnMut() -> Result<Option<Span>, E>,
    budget: &mut Budget,
    first_free: bool,
) -> Result<Vec<Span>, E> {
    let mut spans = Vec::new();
    while let Some(span) = next()? {
        if !(first_free && spans.is_empty()) {
            budget.spend()?;
        }
        spans.push(span);
    }
    Ok(spans)
}

/// The next span of `seq`, as [`spans_of`] takes it.
fn seq_spans<'de, 'a, A: SeqAccess<'de>>(
    seq: &'a mut A,
) -> impl FnMut() -> Result<Option<Span>, A::Error> + 'a {
    || seq.next_element::<Span>()
}

/// A styled text's spans as a call carries them, read with their count spent from the call's budget
/// ([`Budget::in_call`]).
pub(crate) fn capped_spans<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<Span>>, D::Error> {
    spans_within(deserializer, Budget::in_call()).map(Some)
}

/// A styled text's spans as the store keeps them, read with their count spent from a budget of their own
/// ([`Budget::own`]).
fn own_spans<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Vec<Span>>, D::Error> {
    spans_within(deserializer, Budget::own()).map(Some)
}

/// A styled text's spans, read with their count spent from `budget`.
fn spans_within<'de, D: Deserializer<'de>>(
    deserializer: D,
    mut budget: Budget,
) -> Result<Vec<Span>, D::Error> {
    let spans = deserializer.deserialize_seq(SpansSeed {
        budget: &mut budget,
        first_free: false,
    })?;
    budget.end();
    Ok(spans)
}

/// A code view's lines, read one by one, at most [`MAX_CODE_LINES`] of them, each with its spans spent from the
/// budget ([`Budget`]).
struct Lines<'b> {
    budget: &'b mut Budget,
}

impl<'de> Visitor<'de> for Lines<'_> {
    type Value = Vec<CodeLine>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "a code view's lines: a list of lines, each a string, a list of spans, or an object",
        )
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<CodeLine>, A::Error> {
        let mut lines = Vec::new();
        while let Some(line) = seq.next_element_seed(LineSeed {
            budget: self.budget,
        })? {
            if lines.len() == MAX_CODE_LINES {
                return Err(de::Error::custom(lines_too_many().message));
            }
            lines.push(line);
        }
        Ok(lines)
    }
}

/// A code view's lines as the store keeps them, read as [`Lines`] reads them, with a budget of their own
/// ([`Budget::own`]).
fn own_lines<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<CodeLine>, D::Error> {
    let mut budget = Budget::own();
    deserializer.deserialize_seq(Lines {
        budget: &mut budget,
    })
}

/// What a content's `lines` gives: a text field's number of lines, or a code view's lines.
#[derive(Debug)]
pub(crate) enum WireLines {
    /// A number: how many lines a text field's box shows.
    Count(u32),
    /// A list: a code view's lines.
    Code(Vec<CodeLine>),
}

/// A content's `lines`, read as what it is: a number for a text field, a list of lines for a code view, read as
/// [`Lines`] reads them; `null` as none, as when it is left out.
pub(crate) fn wire_lines<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<WireLines>, D::Error> {
    struct Either;

    impl<'de> Visitor<'de> for Either {
        type Value = Option<WireLines>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a field's number of lines, or a code view's list of lines")
        }

        fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
            u32::try_from(value)
                .map(|count| Some(WireLines::Count(count)))
                .map_err(|_| E::invalid_value(de::Unexpected::Unsigned(value), &self))
        }

        fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
            u32::try_from(value)
                .map(|count| Some(WireLines::Count(count)))
                .map_err(|_| E::invalid_value(de::Unexpected::Signed(value), &self))
        }

        fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
            let mut budget = Budget::in_call();
            let lines = Lines {
                budget: &mut budget,
            }
            .visit_seq(seq)?;
            budget.end();
            Ok(Some(WireLines::Code(lines)))
        }

        // `null`, which an `Option` reads as none: a field's `"lines": null` read so before code views came.
        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
    }

    deserializer.deserialize_any(Either)
}

/// One line of a code view, spending one of the budget for itself, and one for each span past its first.
struct LineSeed<'b> {
    budget: &'b mut Budget,
}

impl<'de> DeserializeSeed<'de> for LineSeed<'_> {
    type Value = CodeLine;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<CodeLine, D::Error> {
        deserializer.deserialize_any(self)
    }
}

/// The keys of a line written as an object.
#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "snake_case")]
enum LineKey {
    Text,
    Spans,
    Change,
    Old,
    New,
}

impl<'de> Visitor<'de> for LineSeed<'_> {
    type Value = CodeLine;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "a code view's line: a string, a list of spans, or an object of `text` or `spans`, with `change`, `old` \
             and `new` in a diff",
        )
    }

    fn visit_str<E: de::Error>(self, text: &str) -> Result<CodeLine, E> {
        self.visit_string(text.to_owned())
    }

    fn visit_string<E: de::Error>(self, text: String) -> Result<CodeLine, E> {
        self.budget.spend()?;
        Ok(CodeLine::plain(text))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<CodeLine, A::Error> {
        self.budget.spend()?;
        let spans = spans_of(seq_spans(&mut seq), self.budget, true)?;
        Ok(CodeLine {
            words: LineWords::Spans(spans),
            change: None,
            old: None,
            new: None,
        })
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<CodeLine, A::Error> {
        self.budget.spend()?;
        let (mut words, mut change, mut old, mut new) = (None, None, None, None);
        let twice = |key: &'static str| de::Error::duplicate_field(key);
        while let Some(key) = map.next_key::<LineKey>()? {
            match key {
                LineKey::Text | LineKey::Spans if words.is_some() => {
                    return Err(match (&words, key) {
                        (Some(LineWords::Text(_)), LineKey::Text) => twice("text"),
                        (Some(LineWords::Spans(_)), LineKey::Spans) => twice("spans"),
                        _ => de::Error::custom(
                            "a code view's line written as an object gives `text` or `spans`, not both",
                        ),
                    });
                }
                LineKey::Text => words = Some(LineWords::Text(map.next_value()?)),
                LineKey::Spans => {
                    words = Some(LineWords::Spans(map.next_value_seed(SpansSeed {
                        budget: self.budget,
                        first_free: true,
                    })?));
                }
                LineKey::Change if change.is_some() => return Err(twice("change")),
                LineKey::Change => change = Some(map.next_value::<LineChange>()?),
                LineKey::Old if old.is_some() => return Err(twice("old")),
                LineKey::Old => old = Some(map.next_value::<u64>()?),
                LineKey::New if new.is_some() => return Err(twice("new")),
                LineKey::New => new = Some(map.next_value::<u64>()?),
            }
        }
        let words = words.ok_or_else(|| {
            de::Error::custom(
                "a code view's line written as an object needs `text`, its words, or `spans`, its words in colours",
            )
        })?;
        Ok(CodeLine {
            words,
            change,
            old,
            new,
        })
    }
}

/// A code view's marks, read with their count capped at [`MAX_MARKS`].
pub(crate) fn capped_marks<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<CodeMark>>, D::Error> {
    struct Marks;

    impl<'de> Visitor<'de> for Marks {
        type Value = Vec<CodeMark>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a code view's marks: a list of objects, each with `line` or `lines`")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<CodeMark>, A::Error> {
            let mut marks = Vec::new();
            while let Some(mark) = seq.next_element::<CodeMark>()? {
                if marks.len() == MAX_MARKS {
                    return Err(de::Error::custom(marks_too_many().message));
                }
                marks.push(mark);
            }
            Ok(marks)
        }
    }

    deserializer.deserialize_seq(Marks).map(Some)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::{
        Content, ContentHash, Item, Kind, MAX_LABEL_BYTES, SharedCells, content_cap_failure,
    };

    /// The content `wire` read, from a value and from its text alike.
    fn read(wire: &Value) -> Result<Content, String> {
        let from_value =
            serde_json::from_value::<Content>(wire.clone()).map_err(|error| error.to_string());
        let from_text =
            serde_json::from_str::<Content>(&wire.to_string()).map_err(|error| error.to_string());
        assert_eq!(from_value.is_ok(), from_text.is_ok(), "{wire}");
        from_text
    }

    /// The failure a content `wire` that reads is checked with.
    fn refused(wire: Value) -> Failure {
        read(&wire)
            .unwrap_or_else(|error| panic!("{wire} does not read: {error}"))
            .check()
            .expect_err("refused")
    }

    /// Whether `failure` is of `code` and says `says`, its words and its hint without a run of two spaces.
    fn says(failure: &Failure, code: Code, says: &str) {
        assert_eq!(failure.code, code, "{}", failure.message);
        assert!(failure.message.contains(says), "{}", failure.message);
        // A line continuation lost in the source leaves a run of spaces in the words.
        for words in [&failure.message, &failure.hint] {
            assert!(!words.contains("  "), "a run of spaces in {words:?}");
        }
    }

    #[test]
    fn a_colour_is_a_name_or_rrggbb_in_hex_of_either_case() {
        assert_eq!(Color::parse("teal"), Some(Color::Named(ColorName::Teal)));
        assert_eq!(Color::parse("#00ff7F"), Some(Color::Rgb([0, 255, 127])));
        assert_eq!(
            Color::parse("#A0b0C0"),
            Some(Color::Rgb([0xa0, 0xb0, 0xc0]))
        );
        for wrong in [
            "Red", "grey", "", "#fff", "#1234567", "#12345g", "00ff00", "#+1ff00", "# 1ff00",
        ] {
            assert_eq!(Color::parse(wrong), None, "{wrong}");
        }
        let names: Vec<&str> = ColorName::ALL.iter().map(|name| name.name()).collect();
        assert_eq!(
            names,
            [
                "red", "orange", "yellow", "green", "teal", "blue", "purple", "pink", "gray"
            ]
        );
    }

    #[test]
    fn both_kinds_read_inline_and_by_hash_and_write_back_as_read() {
        let styled = json!({
            "kind": "styled",
            "spans": [
                {"text": "fn", "color": "purple", "strong": true},
                {"text": " main", "background": "#FFEE00", "italic": true, "mono": true, "size": 1.5},
                {"text": ""}
            ]
        });
        let code = json!({
            "kind": "code",
            "lines": [
                "fn main() {",
                [{"text": "    run", "color": "blue"}, {"text": "();", "strong": true}],
                {"text": "    go();", "change": "removed", "old": 12},
                {"spans": [{"text": "    went();", "italic": true}], "change": "added", "new": 12},
                {"text": "}", "old": 40, "new": 41}
            ],
            "first": 10,
            "diff": true,
            "marks": [{"line": 11}, {"lines": [12, 13], "label": "the change"}]
        });
        for wire in [&styled, &code] {
            let content = read(wire).unwrap();
            assert_eq!(&serde_json::to_value(&content).unwrap(), wire);
            assert_eq!(content.check(), Ok(()), "{wire}");
        }
        let Content::Code(view) = read(&code).unwrap() else {
            panic!("a code view")
        };
        assert_eq!(view.lines.len(), 5);
        assert_eq!(view.lines[2].change, Some(LineChange::Removed));
        assert_eq!((view.lines[4].old, view.lines[4].new), (Some(40), Some(41)));
        assert_eq!(view.marks[0].lines, [11, 11]);
        // By its hash, in place of all it carries; and in an item, with a `do`, as a text takes one.
        let hash = ContentHash::of(b"x");
        for kind in [Kind::Styled, Kind::Code] {
            let wire = json!({"kind": kind.name(), "hash": hash});
            let stored = read(&wire).unwrap();
            assert_eq!(
                stored,
                Content::Stored {
                    kind,
                    hash: hash.clone(),
                    alt: None
                }
            );
            assert_eq!(serde_json::to_value(&stored).unwrap(), wire);
        }
        let item: Item = serde_json::from_value(json!({
            "id": "view", "content": code, "do": [{"send": "looked"}]
        }))
        .unwrap();
        assert_eq!(item.check_do(), Ok(()));
        assert_eq!(item.content.kind(), "code");
        // Defaults are written as none: a line of only words in its shortest form, and a view's `first` of 1, `diff`
        // false and no marks left out.
        let defaults = read(&json!({
            "kind": "code",
            "lines": [{"text": "a"}, {"spans": [{"text": "b", "strong": false}]}],
            "first": 1,
            "diff": false,
            "marks": []
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(&defaults).unwrap(),
            json!({"kind": "code", "lines": ["a", [{"text": "b"}]]})
        );
    }

    #[test]
    fn a_hash_beside_what_it_stands_for_or_neither_is_refused_with_the_fields_each_kind_needs() {
        let hash = ContentHash::of(b"x").to_string();
        for (wrong, reason) in [
            (
                json!({"kind": "styled", "spans": [], "hash": hash}),
                "a styled item gives `spans`, or `hash` in its place, not both",
            ),
            (
                json!({"kind": "code", "first": 3, "hash": hash}),
                "a code item gives `lines`, `first`, `diff` and `marks`, or `hash` in their place, not both",
            ),
            (
                json!({"kind": "styled"}),
                "a styled item needs `spans`, or `hash`",
            ),
            (
                json!({"kind": "code"}),
                "a code item needs `lines`, or `hash`",
            ),
            (
                json!({"kind": "code", "diff": true}),
                "a code item needs `lines`",
            ),
            (
                json!({"kind": "code", "lines": 3}),
                "a code item's `lines` is a list of lines",
            ),
            (
                json!({"kind": "field", "value": "v", "lines": ["a"]}),
                "how many lines its box shows",
            ),
            (
                json!({"kind": "text", "text": "", "spans": []}),
                "a text item has no `spans`",
            ),
            (
                json!({"kind": "field", "value": "v", "lines": -1}),
                "a field's number of lines",
            ),
        ] {
            let error = read(&wrong).unwrap_err();
            assert!(error.contains(reason), "{wrong}: {error}");
        }
        // A text field's lines still read as its number of lines.
        let field = read(&json!({"kind": "field", "value": "v", "lines": 3})).unwrap();
        assert_eq!(serde_json::to_value(&field).unwrap()["lines"], 3);
    }

    #[test]
    fn a_colour_that_is_no_name_nor_rrggbb_is_bad_content_at_its_place() {
        let failure = refused(
            json!({"kind": "styled", "spans": [{"text": "a"}, {"text": "b", "color": "reddish"}]}),
        );
        says(
            &failure,
            Code::BadContent,
            "`spans[1].color` is \"reddish\"",
        );
        assert!(
            failure.message.contains("red, orange, yellow"),
            "{}",
            failure.message
        );
        let failure = refused(json!({
            "kind": "code",
            "lines": ["x", [{"text": "y"}, {"text": "z", "background": "Blue"}]]
        }));
        says(
            &failure,
            Code::BadContent,
            "`lines[1][1].background` is \"Blue\"",
        );
    }

    #[test]
    fn a_colour_in_hex_that_is_not_six_hex_digits_is_bad_content() {
        for wrong in ["#12345g", "#abc", "#1234567", "ff0000"] {
            let failure =
                refused(json!({"kind": "styled", "spans": [{"text": "a", "color": wrong}]}));
            says(&failure, Code::BadContent, "`spans[0].color`");
        }
        assert_eq!(
            read(&json!({"kind": "styled", "spans": [{"text": "a", "color": "#Ab12eF"}]}))
                .unwrap()
                .check(),
            Ok(())
        );
    }

    #[test]
    fn a_size_out_of_its_range_is_bad_content_and_its_ends_are_not() {
        for wrong in [0.49, 4.01, 0.0, -1.0] {
            let failure =
                refused(json!({"kind": "styled", "spans": [{"text": "a", "size": wrong}]}));
            says(&failure, Code::BadContent, "`spans[0].size`");
        }
        for fine in [json!(0.5), json!(1), json!(4)] {
            let content =
                read(&json!({"kind": "styled", "spans": [{"text": "a", "size": fine}]})).unwrap();
            assert_eq!(content.check(), Ok(()), "{fine}");
        }
    }

    #[test]
    fn a_code_spans_size_mono_or_link_is_bad_content_each() {
        for (field, value) in [
            ("size", json!(2)),
            ("mono", json!(true)),
            ("link", json!("open")),
        ] {
            let mut span = json!({"text": "x"});
            span[field] = value;
            let failure = refused(json!({"kind": "code", "lines": ["a", [span]]}));
            says(
                &failure,
                Code::BadContent,
                &format!("`lines[1][0]` gives `{field}`, which a code view's span does not take"),
            );
        }
        // In a line written as an object, the place names its spans.
        let failure = refused(json!({
            "kind": "code",
            "diff": true,
            "lines": [{"spans": [{"text": "x", "mono": true}], "change": "added"}]
        }));
        says(
            &failure,
            Code::BadContent,
            "`lines[0].spans[0]` gives `mono`",
        );
        // `mono: false` is as good as none.
        assert_eq!(
            read(&json!({"kind": "code", "lines": [[{"text": "x", "mono": false}]]}))
                .unwrap()
                .check(),
            Ok(())
        );
    }

    /// The item `wire` read, and checked as the canvas checks an item's `links` after its content and its `do`.
    fn item_links(wire: Value) -> Result<(), Failure> {
        let item: crate::Item =
            serde_json::from_value(wire.clone()).unwrap_or_else(|error| panic!("{wire}: {error}"));
        item.content.check()?;
        item.check_do()?;
        item.check_links()
    }

    #[test]
    fn a_styled_texts_span_names_a_link_its_item_has_and_one_it_lacks_is_bad_content_at_the_span() {
        let links = json!({"open": [{"send": "open"}], "next": [{"step": "page"}]});
        let spans = json!([
            {"text": "Open "},
            {"text": "the file", "link": "open", "color": "teal"},
            {"text": " or "},
            {"text": "go on", "link": "next"},
            {"text": " or ", "link": "open"}
        ]);
        let good =
            json!({"id": "t", "content": {"kind": "styled", "spans": spans}, "links": links});
        assert_eq!(item_links(good.clone()), Ok(()));
        // Read back as it was written, the links in their order: from text, as a `Value` sorts its keys.
        let item: crate::Item = serde_json::from_str(
            r#"{"id": "t", "links": {"open": [{"send": "open"}], "next": [{"step": "page"}]},
                "content": {"kind": "styled", "spans": [{"text": "go", "link": "next"}]}}"#,
        )
        .unwrap();
        assert!(
            serde_json::to_string(&item)
                .unwrap()
                .contains(r#""links":{"open":[{"send":"open"}],"next":[{"step":"page"}]}"#)
        );
        assert_eq!(
            item.links
                .0
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            ["open", "next"]
        );
        assert_eq!(
            span_links(&serde_json::from_value::<Vec<Span>>(spans.clone()).unwrap()),
            ["next", "open"]
        );
        // A link a span names that the item lacks, without `links` or with others.
        let mut lacking = good.clone();
        lacking["content"]["spans"][3]["link"] = json!("back");
        let failure = item_links(lacking).unwrap_err();
        says(
            &failure,
            Code::BadContent,
            "`content.spans[3].link` names the link `back`, and the item's `links` have none of that name",
        );
        let mut none = good;
        none.as_object_mut().unwrap().remove("links");
        says(
            &item_links(none).unwrap_err(),
            Code::BadContent,
            "`content.spans[1].link` names the link `open`",
        );
        // A link no span names is no fault: a later content may name it.
        assert_eq!(
            item_links(
                json!({"id": "t", "content": {"kind": "styled", "spans": [{"text": "a"}]}, "links": links})
            ),
            Ok(())
        );
    }

    #[test]
    fn links_are_a_styled_texts_only_capped_given_once_and_each_checked_as_a_do() {
        for kind in [
            json!({"kind": "text", "text": "a"}),
            json!({"kind": "code", "lines": ["a"]}),
            json!({"kind": "button", "label": "Go", "value": "n"}),
        ] {
            let failure = item_links(
                json!({"id": "t", "content": kind, "links": {"open": [{"send": "open"}]}}),
            )
            .unwrap_err();
            says(&failure, Code::BadContent, "takes no `links`");
        }
        let styled = |links: Value| json!({"id": "t", "content": {"kind": "styled", "spans": []}, "links": links});
        let most: serde_json::Map<String, Value> = (0..crate::MAX_LINKS)
            .map(|index| (format!("l{index}"), json!([{"send": "open"}])))
            .collect();
        assert_eq!(item_links(styled(Value::Object(most.clone()))), Ok(()));
        let mut past = most;
        past.insert("one-more".into(), json!([{"send": "open"}]));
        says(
            &item_links(styled(Value::Object(past))).unwrap_err(),
            Code::TooLarge,
            "the item has 101 links, past the 100 an item has",
        );
        // A name given twice, read as written.
        let twice = r#"{"id": "t", "content": {"kind": "styled", "spans": []}, "links": {"a": [], "a": []}}"#;
        let item: crate::Item = serde_json::from_str(twice).unwrap();
        says(
            &item.check_links().unwrap_err(),
            Code::BadContent,
            "the link `a` is given twice",
        );
        // Each list as a `do`'s: capped, and each action by its own rules.
        let many: Vec<Value> = (0..=crate::MAX_ACTIONS)
            .map(|_| json!({"toggle": "on"}))
            .collect();
        says(
            &item_links(styled(json!({"many": many}))).unwrap_err(),
            Code::TooLarge,
            "`links.many` holds 33 actions",
        );
        let broken = item_links(styled(
            json!({"go": [{"toggle": "on"}, {"step": "n", "by": 0}]}),
        ))
        .unwrap_err();
        assert!(
            broken.message.starts_with("links.go[1]: "),
            "{}",
            broken.message
        );
        // A name that is no id does not read, as a `do` that does not read.
        assert!(serde_json::from_value::<crate::Item>(styled(json!({"a b": []}))).is_err());
        // A code view's span still takes no `link`.
        let failure = refused(json!({"kind": "code", "lines": [[{"text": "x", "link": "open"}]]}));
        says(&failure, Code::BadContent, "`lines[0][0]` gives `link`");
    }

    #[test]
    fn a_line_end_in_a_code_views_line_is_bad_content() {
        for (lines, place) in [
            (json!(["a", "b\nc"]), "`lines[1]` holds a line end"),
            (json!(["a\r"]), "`lines[0]` holds a line end"),
            (
                json!([[{"text": "a"}, {"text": "b\n"}]]),
                "`lines[0][1]` holds a line end",
            ),
        ] {
            let failure = refused(json!({"kind": "code", "lines": lines}));
            says(&failure, Code::BadContent, place);
        }
        // A styled text breaks its lines with them.
        assert_eq!(
            read(&json!({"kind": "styled", "spans": [{"text": "a\nb"}]}))
                .unwrap()
                .check(),
            Ok(())
        );
    }

    #[test]
    fn change_old_and_new_outside_a_diff_are_bad_content_each() {
        for (field, value) in [
            ("change", json!("added")),
            ("old", json!(3)),
            ("new", json!(4)),
        ] {
            let mut line = json!({"text": "x"});
            line[field] = value;
            let failure = refused(json!({"kind": "code", "lines": ["a", line]}));
            says(
                &failure,
                Code::BadContent,
                &format!("`lines[1]` gives `{field}`, which only a diff's lines have"),
            );
            let diff = read(&json!({"kind": "code", "diff": true, "lines": ["a", line]})).unwrap();
            assert_eq!(diff.check(), Ok(()), "{field} in a diff");
        }
    }

    #[test]
    fn a_line_object_with_both_or_neither_of_text_and_spans_does_not_read() {
        // Written as text, as a JSON value keeps one of two keys alike.
        for (line, reason) in [
            (
                r#"{"text": "a", "spans": []}"#,
                "gives `text` or `spans`, not both",
            ),
            (
                r#"{"spans": [], "text": "a"}"#,
                "gives `text` or `spans`, not both",
            ),
            (
                r#"{"change": "added"}"#,
                "needs `text`, its words, or `spans`",
            ),
            ("{}", "needs `text`, its words, or `spans`"),
            (r#"{"text": "a", "text": "b"}"#, "duplicate field `text`"),
            (
                r#"{"text": "a", "old": 1, "old": 2}"#,
                "duplicate field `old`",
            ),
        ] {
            let wire = format!(r#"{{"kind": "code", "diff": true, "lines": [{line}]}}"#);
            let error = serde_json::from_str::<Content>(&wire)
                .unwrap_err()
                .to_string();
            assert!(error.contains(reason), "{wire}: {error}");
        }
        // From the store, as nothing but its hash says what the bytes are, it is bad content.
        let failure = read_code(br#"{"lines": [{"text": "a", "spans": []}]}"#).unwrap_err();
        says(&failure, Code::BadContent, "not both");
    }

    #[test]
    fn a_marks_first_line_after_its_last_is_bad_content() {
        let failure = refused(
            json!({"kind": "code", "lines": ["a"], "marks": [{"line": 1}, {"lines": [9, 3]}]}),
        );
        says(
            &failure,
            Code::BadContent,
            "`marks[1]` gives `lines` as [9, 3], and its first line comes after its last",
        );
        // A mark of lines the view lacks is no problem: it shows nothing there.
        let past = read(&json!({"kind": "code", "lines": ["a"], "marks": [{"lines": [500, 900]}]}))
            .unwrap();
        assert_eq!(past.check(), Ok(()));
        for wrong in [
            json!({"line": 1, "lines": [1, 2]}),
            json!({"label": "x"}),
            json!({"line": 1, "colour": "red"}),
            json!({"lines": [1]}),
        ] {
            let error =
                read(&json!({"kind": "code", "lines": ["a"], "marks": [wrong]})).unwrap_err();
            assert!(!error.is_empty(), "{wrong}");
        }
    }

    #[test]
    fn a_marks_words_past_their_cap_are_too_large() {
        let words = |bytes: usize| json!({"kind": "code", "lines": ["a"], "marks": [{"line": 1, "label": "w".repeat(bytes)}]});
        assert_eq!(read(&words(MAX_LABEL_BYTES)).unwrap().check(), Ok(()));
        let failure = read(&words(MAX_LABEL_BYTES + 1))
            .unwrap()
            .check()
            .unwrap_err();
        assert_eq!(failure.code, Code::TooLarge);
        assert_eq!(
            failure.message,
            "the label of `marks[0]` holds 4097 bytes, past the cap of 4096"
        );
    }

    #[test]
    fn more_marks_than_the_cap_stop_reading_and_are_too_large() {
        let marks = |count: usize| json!(vec![json!({"line": 1}); count]);
        let at_the_cap =
            read(&json!({"kind": "code", "lines": ["a"], "marks": marks(MAX_MARKS)})).unwrap();
        assert_eq!(at_the_cap.check(), Ok(()));
        // One past the cap, then something that does not read: reading stops at the cap, before it.
        let wire = format!(
            r#"{{"kind": "code", "lines": ["a"], "marks": [{}, {{"line": "x"}}]}}"#,
            vec![r#"{"line": 1}"#; MAX_MARKS + 1].join(",")
        );
        let error = serde_json::from_str::<Content>(&wire).unwrap_err();
        let failure = content_cap_failure(&error).unwrap_or_else(|| panic!("not a cap: {error}"));
        says(
            &failure,
            Code::TooLarge,
            "a code view holds at most 100 marks",
        );
        // A view made with more, as a kit might make one, is refused by its check.
        let view = CodeView {
            lines: vec![CodeLine::plain("a")],
            marks: vec![
                CodeMark {
                    lines: [1, 1],
                    label: None
                };
                MAX_MARKS + 1
            ],
            ..CodeView::default()
        };
        says(
            &view.check().unwrap_err(),
            Code::TooLarge,
            "the code view has 101 marks",
        );
    }

    #[test]
    fn numbers_past_their_range_and_a_view_of_no_lines_are_bad_content() {
        for (wire, place) in [
            (
                json!({"kind": "code", "lines": ["a"], "first": 1_000_000_001_u64}),
                "`first` is 1000000001",
            ),
            (
                json!({"kind": "code", "diff": true, "lines": [{"text": "a", "old": 1_000_000_001_u64}]}),
                "`lines[0].old` is",
            ),
            (
                json!({"kind": "code", "diff": true, "lines": [{"text": "a", "new": 2_000_000_000_u64}]}),
                "`lines[0].new` is",
            ),
            (
                json!({"kind": "code", "lines": ["a"], "marks": [{"line": 1_000_000_001_u64}]}),
                "`marks[0].lines` is",
            ),
            (
                json!({"kind": "code", "lines": []}),
                "the code view has no lines",
            ),
        ] {
            says(&refused(wire), Code::BadContent, place);
        }
        let highest =
            read(&json!({"kind": "code", "lines": ["a"], "first": MAX_LINE_NUMBER})).unwrap();
        assert_eq!(highest.check(), Ok(()));
        // A number below 0 does not read at all.
        assert!(read(&json!({"kind": "code", "lines": ["a"], "first": -1})).is_err());
    }

    #[test]
    fn fields_a_span_a_line_or_a_stored_content_does_not_have_are_refused() {
        for wrong in [
            json!({"kind": "styled", "spans": [{"text": "a", "colour": "red"}]}),
            json!({"kind": "styled", "spans": [{"color": "red"}]}),
            json!({"kind": "code", "lines": [{"text": "a", "colour": "red"}]}),
            json!({"kind": "code", "diff": true, "lines": [{"text": "a", "change": "moved"}]}),
            json!({"kind": "code", "lines": [3]}),
            json!({"kind": "styled", "spans": "words"}),
        ] {
            assert!(read(&wrong).is_err(), "{wrong} reads");
        }
        for (bytes, reason) in [
            (
                &br#"{"spans": [], "lines": []}"#[..],
                "unknown field `lines`",
            ),
            (br#"{"spans": [{"text": "a", "colour": "red"}]}"#, "colour"),
            (br#"{"text": "a"}"#, "unknown field `text`"),
        ] {
            says(&read_styled(bytes).unwrap_err(), Code::BadContent, reason);
        }
        for (bytes, reason) in [
            (
                &br#"{"lines": ["a"], "spans": []}"#[..],
                "unknown field `spans`",
            ),
            (br#"{"first": 3}"#, "missing field `lines`"),
            (br#"["a"]"#, "not a code view"),
        ] {
            says(&read_code(bytes).unwrap_err(), Code::BadContent, reason);
        }
    }

    #[test]
    fn each_is_stored_as_the_json_object_of_its_fields_and_reads_back_the_same() {
        let styled = read(
            &json!({"kind": "styled", "spans": [{"text": "a", "color": "red"}, {"text": "b\n"}]}),
        )
        .unwrap();
        let code = read(&json!({
            "kind": "code",
            "lines": ["x", {"text": "y", "change": "added"}],
            "diff": true,
            "marks": [{"lines": [1, 2], "label": "both"}]
        }))
        .unwrap();

        let (styled_kept, code_kept) = (styled.stored().unwrap(), code.stored().unwrap());

        assert_eq!(
            std::str::from_utf8(&styled_kept).unwrap(),
            r#"{"spans":[{"text":"a","color":"red"},{"text":"b\n"}]}"#
        );
        assert_eq!(
            std::str::from_utf8(&code_kept).unwrap(),
            r#"{"lines":["x",{"text":"y","change":"added"}],"diff":true,"marks":[{"lines":[1,2],"label":"both"}]}"#
        );
        let Content::Styled { spans } = &styled else {
            unreachable!()
        };
        assert_eq!(&read_styled(&styled_kept).unwrap(), spans);
        let Content::Code(view) = &code else {
            unreachable!()
        };
        assert_eq!(&read_code(&code_kept).unwrap(), view);
        // What the store holds is checked as a put is: a bad colour kept by `content_put` is refused when named.
        says(
            &read_styled(br#"{"spans": [{"text": "a", "color": "rouge"}]}"#).unwrap_err(),
            Code::BadContent,
            "`spans[0].color`",
        );
        says(
            &read_code(br#"{"lines": ["a\nb"]}"#).unwrap_err(),
            Code::BadContent,
            "line end",
        );
    }

    /// `count` lines, each the string `"x"`, as JSON list items.
    fn lines(count: usize) -> String {
        vec![r#""x""#; count].join(",")
    }

    /// `count` spans, each `{"text": "x"}`, as JSON list items.
    fn spans(count: usize) -> String {
        vec![r#"{"text":"x"}"#; count].join(",")
    }

    #[test]
    fn a_code_view_past_its_lines_stops_reading_at_the_cap_and_is_too_large() {
        let fits = format!(
            r#"{{"kind": "code", "lines": [{}]}}"#,
            lines(MAX_CODE_LINES)
        );
        assert!(
            serde_json::from_str::<Content>(&fits)
                .unwrap()
                .check()
                .is_ok()
        );
        // One line past the cap, then a line that does not read: reading stops at the cap, before it.
        let past = format!(
            r#"{{"kind": "code", "lines": [{}, 7]}}"#,
            lines(MAX_CODE_LINES + 1)
        );
        let error = serde_json::from_str::<Content>(&past).unwrap_err();
        let failure = content_cap_failure(&error).unwrap_or_else(|| panic!("not a cap: {error}"));
        says(
            &failure,
            Code::TooLarge,
            "a code view holds at most 20000 lines",
        );
        // From the store alike.
        let stored = format!(r#"{{"lines": [{}]}}"#, lines(MAX_CODE_LINES + 1));
        says(
            &read_code(stored.as_bytes()).unwrap_err(),
            Code::TooLarge,
            "20000 lines",
        );
    }

    #[test]
    fn spans_past_the_cap_stop_reading_at_it_and_are_too_large() {
        let fits = format!(r#"{{"kind": "styled", "spans": [{}]}}"#, spans(MAX_SPANS));
        assert!(
            serde_json::from_str::<Content>(&fits)
                .unwrap()
                .check()
                .is_ok()
        );
        let past = format!(
            r#"{{"kind": "styled", "spans": [{}, 7]}}"#,
            spans(MAX_SPANS + 1)
        );
        let error = serde_json::from_str::<Content>(&past).unwrap_err();
        let failure = content_cap_failure(&error).unwrap_or_else(|| panic!("not a cap: {error}"));
        says(&failure, Code::TooLarge, "at most 250000 spans");
        // A code view's spans of all its lines together: one line of them all, and lines of one each.
        let one_line = format!(
            r#"{{"kind": "code", "lines": [[{}], 7]}}"#,
            spans(MAX_SPANS + 1)
        );
        let error = serde_json::from_str::<Content>(&one_line).unwrap_err();
        says(
            &content_cap_failure(&error).unwrap(),
            Code::TooLarge,
            "at most 250000 spans",
        );
        let per_line = format!("[{}]", spans(13));
        let many = format!(
            r#"{{"kind": "code", "lines": [{}]}}"#,
            vec![per_line.as_str(); MAX_SPANS / 13 + 1].join(",")
        );
        let error = serde_json::from_str::<Content>(&many).unwrap_err();
        says(
            &content_cap_failure(&error).unwrap(),
            Code::TooLarge,
            "spans",
        );
        says(
            &read_styled(format!(r#"{{"spans": [{}]}}"#, spans(MAX_SPANS + 1)).as_bytes())
                .unwrap_err(),
            Code::TooLarge,
            "spans",
        );
        // A view made with more, as a kit might make one, is refused by its check.
        let view = CodeView {
            lines: vec![CodeLine {
                words: LineWords::Spans(vec![Span::plain("x"); MAX_SPANS + 1]),
                change: None,
                old: None,
                new: None,
            }],
            ..CodeView::default()
        };
        says(&view.check().unwrap_err(), Code::TooLarge, "spans");
        says(
            &check_styled(&vec![Span::plain("x"); MAX_SPANS + 1]).unwrap_err(),
            Code::TooLarge,
            "spans",
        );
    }

    #[test]
    fn the_spans_of_one_call_share_one_budget_while_one_is_begun() {
        let half = format!(
            r#"{{"kind": "styled", "spans": [{}]}}"#,
            spans(MAX_SPANS / 2 + 1)
        );
        let shared = SharedCells::begin();
        assert!(serde_json::from_str::<Content>(&half).is_ok());
        let error = serde_json::from_str::<Content>(&half).unwrap_err();
        drop(shared);
        let failure = content_cap_failure(&error).unwrap();
        says(
            &failure,
            Code::TooLarge,
            "one call carries hold at most 250000 spans together",
        );
        // Without one, each has a budget of its own.
        assert!(serde_json::from_str::<Content>(&half).is_ok());
        assert!(serde_json::from_str::<Content>(&half).is_ok());
    }

    #[test]
    fn a_styled_text_or_code_view_read_from_a_files_or_the_stores_bytes_keeps_a_budget_of_its_own_in_a_call()
     {
        let more_than_half = MAX_SPANS / 2 + 1;
        let styled = format!(r#"{{"spans": [{}]}}"#, spans(more_than_half));
        let view = format!(r#"{{"lines": [[{}]]}}"#, spans(more_than_half));
        let whole = format!(r#"{{"lines": [[{}]]}}"#, spans(MAX_SPANS));
        let inline = format!(
            r#"{{"kind": "styled", "spans": [{}]}}"#,
            spans(more_than_half)
        );

        let shared = SharedCells::begin();
        let read_stored = (
            read_styled(styled.as_bytes()),
            read_code(view.as_bytes()),
            read_code(view.as_bytes()),
            read_code(whole.as_bytes()),
        );
        // They spent nothing of the call's: one inline past half the cap still reads, and a second does not.
        let first_inline = serde_json::from_str::<Content>(&inline);
        let second_inline = serde_json::from_str::<Content>(&inline);
        // And what the call spent does not bind them either.
        let stored_after = read_code(view.as_bytes());
        drop(shared);

        assert!(
            read_stored.0.is_ok()
                && read_stored.1.is_ok()
                && read_stored.2.is_ok()
                && read_stored.3.is_ok()
        );
        assert!(first_inline.is_ok());
        says(
            &content_cap_failure(&second_inline.unwrap_err()).unwrap(),
            Code::TooLarge,
            "one call carries hold at most 250000 spans together",
        );
        assert!(stored_after.is_ok());
        // Past its own cap, one is refused as its own.
        says(
            &read_code(format!(r#"{{"lines": [[{}]]}}"#, spans(MAX_SPANS + 1)).as_bytes())
                .unwrap_err(),
            Code::TooLarge,
            "a styled text or a code view holds at most 250000 spans",
        );
    }

    #[test]
    fn a_fields_or_a_code_views_lines_of_null_read_as_none() {
        let field = read(&json!({"kind": "field", "value": "v", "lines": null})).unwrap();
        assert_eq!(
            field,
            read(&json!({"kind": "field", "value": "v"})).unwrap()
        );
        assert_eq!(field.check(), Ok(()));
        // A code view's, as one left out: it needs its lines.
        for wire in [
            json!({"kind": "code", "lines": null}),
            json!({"kind": "code"}),
        ] {
            let error = read(&wire).unwrap_err();
            assert!(
                error.contains("a code item needs `lines`, or `hash`"),
                "{wire}: {error}"
            );
        }
        let hash = ContentHash::of(b"x");
        assert_eq!(
            read(&json!({"kind": "code", "lines": null, "hash": hash})).unwrap(),
            Content::Stored {
                kind: Kind::Code,
                hash,
                alt: None
            }
        );
    }

    #[test]
    fn an_unknown_field_of_a_mark_inside_a_content_says_what_a_code_views_mark_takes_and_where_an_images_go()
     {
        let image_marks =
            read(&json!({"kind": "text", "text": "t", "marks": [{"at": [1, 1]}]})).unwrap_err();
        assert!(
            image_marks.contains("unknown field `at` in a code view's mark")
                && image_marks.contains(
                    "takes `line`, a line's number, or `lines`, [first, last], and `label`"
                )
                && image_marks
                    .contains("an image's marks go beside `content`, as the item's `marks`"),
            "{image_marks}"
        );
        // A code view's own bad mark reads as well, and its other faults as a derived struct's did.
        let colour =
            read(&json!({"kind": "code", "lines": ["a"], "marks": [{"line": 1, "colour": "red"}]}))
                .unwrap_err();
        assert!(
            colour.contains("unknown field `colour` in a code view's mark, which takes `line`"),
            "{colour}"
        );
        for (mark, reason) in [
            (r#"{"line": 1, "line": 2}"#, "duplicate field `line`"),
            (
                r#"{"lines": [1, 2], "lines": [1, 2]}"#,
                "duplicate field `lines`",
            ),
            (
                r#"{"line": 1, "label": "a", "label": "b"}"#,
                "duplicate field `label`",
            ),
            (r#"{"line": "one"}"#, "invalid type: string \"one\""),
            (
                r#"{"label": "x"}"#,
                "needs `line`, a line's number, or `lines`",
            ),
            (
                r#"{"line": 1, "lines": [1, 2]}"#,
                "`line` or `lines`, not both",
            ),
            ("[1, null, \"a\", 4]", "invalid length 4"),
        ] {
            let wire = format!(r#"{{"kind": "code", "lines": ["a"], "marks": [{mark}]}}"#);
            let error = serde_json::from_str::<Content>(&wire)
                .unwrap_err()
                .to_string();
            assert!(error.contains(reason), "{wire}: {error}");
        }
        let marks = read(&json!({
            "kind": "code",
            "lines": ["a", "b"],
            "marks": [{"label": "both", "lines": [1, 2]}, {"line": 2}, [1, null, "first"]]
        }))
        .unwrap();
        let Content::Code(view) = marks else {
            panic!("a code view")
        };
        assert_eq!(
            view.marks,
            [
                CodeMark {
                    lines: [1, 2],
                    label: Some("both".into())
                },
                CodeMark {
                    lines: [2, 2],
                    label: None
                },
                CodeMark {
                    lines: [1, 1],
                    label: Some("first".into())
                },
            ]
        );
    }

    #[test]
    fn a_styled_text_or_code_view_past_the_stores_cap_is_named_in_words() {
        let words = "x".repeat(crate::MAX_CONTENT_BYTES);
        let styled = Content::Styled {
            spans: vec![Span::plain(words.clone())],
        };
        let code = Content::Code(CodeView {
            lines: vec![CodeLine::plain(words)],
            ..CodeView::default()
        });
        for (content, named) in [
            (styled, "the styled text holds"),
            (code, "the code view holds"),
        ] {
            let failure = content.stored().unwrap_err();
            says(&failure, Code::TooLarge, named);
        }
    }
}
