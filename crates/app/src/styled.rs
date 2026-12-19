//! Styled text and code views as the window draws them (canvas #44): spans in colours, made ready off the frame by
//! the loaders ([`ShownStyled`], [`ShownCode`]) and drawn from that in each pass ([`draw_styled`], [`draw_code`]).
//!
//! A colour a span names is shaded for the theme in use ([`shade`]): a light shade on the dark theme and a dark one on
//! the light theme, each readable on its panel and on every row a code view draws, tinted or not; as a background, a
//! faint tint of its hue ([`tint`]). A colour given as `#rrggbb` is drawn as given.
//!
//! A styled text is one wrapped flow, laid out as Markdown's paragraphs are. A span that names a link of its item is
//! drawn underlined, in the theme's link colour or its own `color`, and the drawn text says where each link's words
//! went ([`Linked`]), so that the page can let the person click them ([`crate::controls::Controls::links`]). A code
//! view is drawn row by row in the monospaced font, never wrapped, on the background of a text edit, a diff's changed
//! rows and its marked ones each in an opaque colour of the theme ([`row_fill`]): the window blends a translucent
//! colour in linear light, which washes a faint tint out, and an opaque one is drawn as given. It takes its whole
//! height and its widest line's width, worked out from its characters, its tabs expanded and its wide characters
//! counted twice, so that placing it lays out nothing, and only the rows in sight are laid out and painted, so that a
//! view of 20,000 lines costs a pass what a screenful does. Its numbers are worked out once, as it is made ready
//! ([`numbered`]).

use std::ops::Range;
use std::sync::Arc;

use bevy_egui::egui;
use symbios_canvas_protocol::{
    CodeLine, CodeMark, CodeView, Color, ColorName, LineChange, LineWords, Span,
};

use crate::shown::cut;

/// How many characters of a code view's line are drawn, each tab counted as the spaces it is expanded to; the rest is
/// cut with "…". The store keeps the whole line.
pub const SHOWN_LINE_CHARS: usize = 2_000;

/// A tab of a code view's line is expanded to spaces up to the next multiple of this many columns, as epaint would
/// draw it as four spaces wherever it stands.
const TAB_COLUMNS: usize = 4;

/// How many characters of a mark's words a code view draws after the first line the mark covers; the pointer over
/// that line shows them whole.
const MARK_WORDS_CHARS: usize = 40;

/// How far a code view's rows sit from the edges of its background, in points.
const CODE_PAD: f32 = 6.0;

/// How wide the bar of a marked line at the gutter's edge is, in points.
const MARK_BAR: f32 = 3.0;

/// The opacity of a named background's tint.
const TINT_ALPHA: u8 = 204;

/// The colours of a code view's tinted rows on the dark theme, on its gray 10 ([`row_fill`]): added, removed,
/// marked, added and marked, removed and marked. Opaque, as the window blends a translucent colour in linear light,
/// which washes a faint tint out; each keeps the theme's text, egui's gray 140, and every name's shade at 4.5. The bar
/// at the gutter's edge, in the accent colour, is what tells a marked row at a glance.
const DARK_ROWS: [[u8; 3]; 5] = [
    [16, 40, 24],
    [48, 18, 20],
    [8, 34, 46],
    [10, 40, 38],
    [34, 22, 44],
];

/// The colours of a code view's tinted rows on the light theme, on its white ([`row_fill`]), in the order of
/// [`DARK_ROWS`]: opaque, each keeping the theme's text and every name's shade at 4.5.
const LIGHT_ROWS: [[u8; 3]; 5] = [
    [220, 245, 224],
    [252, 226, 226],
    [222, 238, 252],
    [208, 240, 236],
    [236, 226, 244],
];

/// The text shade of each name, in the order of [`ColorName::ALL`], on the dark theme: light, each with a contrast of
/// at least 4.5 against the dark theme's panel and every row a code view draws ([`draw_code`]).
const DARK_SHADES: [[u8; 3]; 9] = [
    [255, 140, 130],
    [255, 170, 90],
    [240, 215, 90],
    [130, 215, 120],
    [90, 210, 200],
    [130, 180, 255],
    [200, 160, 255],
    [255, 145, 200],
    [175, 175, 175],
];

/// The text shade of each name on the light theme: dark, each with a contrast of at least 4.5 against the light
/// theme's panel and every row a code view draws ([`draw_code`]).
const LIGHT_SHADES: [[u8; 3]; 9] = [
    [170, 30, 30],
    [140, 64, 0],
    [111, 83, 0],
    [20, 102, 29],
    [0, 97, 97],
    [22, 79, 187],
    [117, 53, 176],
    [162, 28, 105],
    [86, 86, 86],
];

/// The tint of each name as a background on the dark theme, drawn at [`TINT_ALPHA`]: a dark hue, on which the
/// theme's text keeps a contrast of at least 4.5 over its panel and over every row a code view draws.
const DARK_TINTS: [[u8; 3]; 9] = [
    [73, 18, 18],
    [56, 31, 7],
    [41, 37, 4],
    [14, 42, 16],
    [7, 41, 41],
    [23, 36, 65],
    [44, 28, 63],
    [67, 20, 47],
    [36, 36, 36],
];

/// The tint of each name as a background on the light theme, drawn at [`TINT_ALPHA`]: a pale hue, on which the
/// theme's text keeps a contrast of at least 4.5 over its panel and over every row a code view draws.
const LIGHT_TINTS: [[u8; 3]; 9] = [
    [255, 205, 205],
    [255, 220, 180],
    [250, 235, 160],
    [200, 240, 200],
    [190, 235, 235],
    [205, 220, 255],
    [230, 215, 255],
    [255, 205, 235],
    [220, 220, 220],
];

/// Where a name is in the tables of shades and tints.
fn index(name: ColorName) -> usize {
    match name {
        ColorName::Red => 0,
        ColorName::Orange => 1,
        ColorName::Yellow => 2,
        ColorName::Green => 3,
        ColorName::Teal => 4,
        ColorName::Blue => 5,
        ColorName::Purple => 6,
        ColorName::Pink => 7,
        ColorName::Gray => 8,
    }
}

/// The colour of words a span gives as `color`, on the dark theme or the light one.
pub fn shade(color: Color, dark: bool) -> egui::Color32 {
    match color {
        Color::Rgb([red, green, blue]) => egui::Color32::from_rgb(red, green, blue),
        Color::Named(name) => {
            let [red, green, blue] = if dark { DARK_SHADES } else { LIGHT_SHADES }[index(name)];
            egui::Color32::from_rgb(red, green, blue)
        }
    }
}

/// The colour behind words a span gives as `background`, on the dark theme or the light one: a name's faint tint, or
/// `#rrggbb` as given.
pub fn tint(color: Color, dark: bool) -> egui::Color32 {
    match color {
        Color::Rgb([red, green, blue]) => egui::Color32::from_rgb(red, green, blue),
        Color::Named(name) => {
            let [red, green, blue] = if dark { DARK_TINTS } else { LIGHT_TINTS }[index(name)];
            egui::Color32::from_rgba_unmultiplied(red, green, blue, TINT_ALPHA)
        }
    }
}

/// The opaque colour of a code view's row across the view, on the dark theme or the light one, for a diff's `change`
/// and whether it is `marked`; `None` for a row that is neither, which shows the view's background.
pub(crate) fn row_fill(
    change: Option<LineChange>,
    marked: bool,
    dark: bool,
) -> Option<egui::Color32> {
    let at = match (change, marked) {
        (None, false) => return None,
        (Some(LineChange::Added), false) => 0,
        (Some(LineChange::Removed), false) => 1,
        (None, true) => 2,
        (Some(LineChange::Added), true) => 3,
        (Some(LineChange::Removed), true) => 4,
    };
    let [red, green, blue] = if dark { DARK_ROWS } else { LIGHT_ROWS }[at];
    Some(egui::Color32::from_rgb(red, green, blue))
}

/// The ranges of characters a code view counts two columns wide, as a monospaced terminal draws them: East Asian Wide
/// and Fullwidth (Hangul, CJK, kana, fullwidth forms) and emoji. epaint draws them from a fallback font, wider than
/// the monospaced advance. Counting one too wide only leaves room to scroll into; one too narrow would cut its line.
const WIDE: [(u32, u32); 39] = [
    (0x1100, 0x115F),   // Hangul Jamo, leading consonants
    (0x231A, 0x231B),   // watch, hourglass
    (0x2329, 0x232A),   // angle brackets
    (0x23E9, 0x23EC),   // media buttons
    (0x23F0, 0x23F0),   // alarm clock
    (0x23F3, 0x23F3),   // hourglass flowing
    (0x25FD, 0x25FE),   // small squares
    (0x2600, 0x27BF),   // Miscellaneous Symbols and Dingbats, many drawn as emoji
    (0x2B1B, 0x2B1C),   // large squares
    (0x2B50, 0x2B50),   // star
    (0x2B55, 0x2B55),   // circle
    (0x2E80, 0x303E), // CJK radicals, Kangxi, ideographic description, CJK symbols and punctuation
    (0x3041, 0x33FF), // Hiragana, Katakana, Bopomofo, Hangul compatibility Jamo, Kanbun, CJK compatibility
    (0x3400, 0x4DBF), // CJK Unified Ideographs Extension A
    (0x4E00, 0x9FFF), // CJK Unified Ideographs
    (0xA000, 0xA4CF), // Yi
    (0xA960, 0xA97F), // Hangul Jamo Extended-A
    (0xAC00, 0xD7A3), // Hangul syllables
    (0xF900, 0xFAFF), // CJK compatibility ideographs
    (0xFE10, 0xFE19), // vertical forms
    (0xFE30, 0xFE6F), // CJK compatibility forms, small form variants
    (0xFF00, 0xFF60), // fullwidth forms
    (0xFFE0, 0xFFE6), // fullwidth signs
    (0x16FE0, 0x16FFF), // ideographic symbols
    (0x17000, 0x18DFF), // Tangut, Khitan
    (0x1AFF0, 0x1B2FF), // Kana supplements, Nushu
    (0x1F000, 0x1F0FF), // Mahjong, domino and playing cards
    (0x1F100, 0x1F2FF), // enclosed alphanumerics and ideographs, regional indicators
    (0x1F300, 0x1F64F), // pictographs, emoticons
    (0x1F650, 0x1F67F), // ornamental dingbats
    (0x1F680, 0x1F6FF), // transport and map
    (0x1F700, 0x1F77F), // alchemical symbols
    (0x1F780, 0x1F7FF), // geometric shapes extended
    (0x1F800, 0x1F8FF), // supplemental arrows
    (0x1F900, 0x1F9FF), // supplemental symbols and pictographs
    (0x1FA00, 0x1FA6F), // chess symbols
    (0x1FA70, 0x1FAFF), // symbols and pictographs extended
    (0x20000, 0x2FFFD), // CJK ideographs, planes 2
    (0x30000, 0x3FFFD), // and 3
];

/// How many columns of the monospaced font a code view counts `character` as: two for a wide one ([`WIDE`]), one for
/// any other.
fn columns_of(character: char) -> usize {
    let code = u32::from(character);
    let wide = WIDE
        .binary_search_by(|&(from, to)| {
            if to < code {
                std::cmp::Ordering::Less
            } else if from > code {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok();
    if wide { 2 } else { 1 }
}

/// How many columns of the monospaced font `text`, which holds no tab, takes ([`columns_of`]).
fn columns(text: &str) -> usize {
    text.chars().map(columns_of).sum()
}

/// A span as it is drawn: its words, its colours parsed, and its style.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    text: String,
    color: Option<Color>,
    background: Option<Color>,
    strong: bool,
    italic: bool,
    mono: bool,
    size: f32,
    link: bool,
}

impl Run {
    /// The span `span` as it is drawn, with the words `text`. A colour that is none the protocol reads, which a
    /// checked content never has, is drawn as none.
    fn of(span: &Span, text: String) -> Self {
        Self {
            text,
            color: span.color.as_deref().and_then(Color::parse),
            background: span.background.as_deref().and_then(Color::parse),
            strong: span.strong,
            italic: span.italic,
            mono: span.mono,
            size: span.size.map_or(1.0, |size| size as f32),
            link: span.link.is_some(),
        }
    }

    /// Plain words in the theme's text colour.
    fn plain(text: String) -> Self {
        Self {
            text,
            color: None,
            background: None,
            strong: false,
            italic: false,
            mono: false,
            size: 1.0,
            link: false,
        }
    }

    fn bytes(&self) -> usize {
        size_of::<Self>() + self.text.len()
    }

    /// Its format in `font`, as the theme of `visuals` draws it: its colour, the link colour for a link, or the strong
    /// or the plain text colour, without one; its slant; its tint behind it; and a link's underline, in its colour.
    fn format(&self, font: egui::FontId, visuals: &egui::Visuals) -> egui::TextFormat {
        let dark = visuals.dark_mode;
        let color = self.color.map_or_else(
            || {
                if self.link {
                    visuals.hyperlink_color
                } else if self.strong {
                    visuals.strong_text_color()
                } else {
                    visuals.text_color()
                }
            },
            |color| shade(color, dark),
        );
        let mut format = egui::TextFormat::simple(font, color);
        format.italics = self.italic;
        if self.link {
            format.underline = egui::Stroke::new(1.0, color);
        }
        if let Some(background) = self.background {
            format.background = tint(background, dark);
        }
        format
    }
}

/// A styled text as an item shows it: its spans up to its first `most` characters, and how many bytes of words follow
/// them; and the runs that name a link, in their order ([`LinkRun`]).
pub struct ShownStyled {
    runs: Vec<Run>,
    more: usize,
    links: Arc<[LinkRun]>,
}

/// A run of a styled text that names a link of its item: the characters of the drawn text it holds, from the start of
/// the text, the link's name, and the words the person sees, which a click's `send` carries as its `label`.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkRun {
    /// Its characters in the drawn text, counted from its first.
    pub chars: Range<usize>,
    /// The name of the link.
    pub link: String,
    /// Its words, as drawn.
    pub words: String,
}

/// Where a styled text drew the words of its links in a pass, for the page to let the person click them: the galley
/// drawn, its top left corner, and the runs that name a link ([`LinkRun`]).
pub struct Linked {
    /// The top left corner the galley was drawn at.
    pub at: egui::Pos2,
    /// The galley, as laid out.
    pub galley: Arc<egui::Galley>,
    /// The runs that name a link, in their order, which follows their characters'.
    pub runs: Arc<[LinkRun]>,
}

impl ShownStyled {
    /// The spans `spans` up to their first `most` characters.
    pub fn of(spans: &[Span], most: usize) -> Self {
        let mut left = most;
        let mut runs = Vec::new();
        let mut more = 0;
        let (mut links, mut at) = (Vec::new(), 0);
        for span in spans {
            if left == 0 {
                more += span.text.len();
                continue;
            }
            let shown = match span.text.char_indices().nth(left) {
                Some((end, _)) => {
                    more += span.text.len() - end;
                    left = 0;
                    span.text[..end].to_owned()
                }
                None => {
                    left -= span.text.chars().count();
                    span.text.clone()
                }
            };
            let chars = shown.chars().count();
            if let Some(link) = &span.link
                && chars > 0
            {
                links.push(LinkRun {
                    chars: at..at + chars,
                    link: link.clone(),
                    words: shown.clone(),
                });
            }
            at += chars;
            runs.push(Run::of(span, shown));
        }
        Self {
            runs,
            more,
            links: links.into(),
        }
    }

    /// How many bytes of words follow the characters it shows.
    pub fn more(&self) -> usize {
        self.more
    }

    /// About how many bytes it holds.
    pub fn bytes(&self) -> usize {
        self.runs.iter().map(Run::bytes).sum::<usize>()
            + self
                .links
                .iter()
                .map(|run| size_of::<LinkRun>() + run.link.len() + run.words.len())
                .sum::<usize>()
    }
}

/// The runs of a styled text as one flow of `ui`'s style, in the body font or the monospaced one, each span at its
/// size and in its colours, for [`draw_styled`] or a feed's entry ([`crate::feeds`]) to lay out.
pub fn styled_job(ui: &egui::Ui, styled: &ShownStyled) -> egui::text::LayoutJob {
    let style = ui.style();
    let (body, mono) = (
        egui::TextStyle::Body.resolve(style),
        egui::TextStyle::Monospace.resolve(style),
    );
    let visuals = ui.visuals();
    let mut job = egui::text::LayoutJob::default();
    for run in &styled.runs {
        let mut font = if run.mono { mono.clone() } else { body.clone() };
        font.size *= run.size;
        job.append(&run.text, 0.0, run.format(font, visuals));
    }
    job
}

/// Draws a styled text as one wrapped flow, in the body font or the monospaced one, each span at its size, a link's
/// underlined in its colour, and says how much more the store keeps. Gives back where the links' words went
/// ([`Linked`]), when a span names one.
pub fn draw_styled(ui: &mut egui::Ui, styled: &ShownStyled) -> Option<Linked> {
    let job = styled_job(ui, styled);
    let linked = if styled.links.is_empty() {
        ui.add(egui::Label::new(job).wrap());
        None
    } else {
        // Laid out and painted as a label is, keeping the galley, whose glyphs say where each link's words went.
        let (at, galley, response) = egui::Label::new(job).wrap().layout_in_ui(ui);
        if ui.is_rect_visible(response.rect) {
            let color = ui.visuals().text_color();
            if ui.style().interaction.selectable_labels {
                egui::text_selection::LabelSelectionState::label_text_selection(
                    ui,
                    &response,
                    at,
                    galley.clone(),
                    color,
                    egui::Stroke::NONE,
                );
            } else {
                ui.painter()
                    .add(egui::epaint::TextShape::new(at, galley.clone(), color));
            }
        }
        Some(Linked {
            at,
            galley,
            runs: styled.links.clone(),
        })
    };
    if styled.more > 0 {
        ui.weak(format!(
            "… {} more bytes of words; the whole text is kept",
            styled.more
        ));
    }
    linked
}

/// The numbers of one line of a code view, as [`numbered`] works them out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Numbers {
    /// Its number in the old file, in a diff; none for an added line, and outside a diff.
    pub old: Option<u64>,
    /// Its number in the view: the new file's in a diff, none for a removed line.
    pub new: Option<u64>,
    /// Whether its numbers do not follow on from the line before, where a rule is drawn above it.
    pub rule: bool,
}

/// The numbers of a code view's lines. They start at `first` and count on, one a line. In a diff each line has the old
/// file's number and the new one's, both starting at `first`: an added line counts only the new one, a removed line
/// only the old one, and every other line both; a line that gives `old` or `new` sets that number, and the lines after
/// it count on from it. A line that sets a number other than the one counting would give it has a rule above it.
pub fn numbered(view: &CodeView) -> Vec<Numbers> {
    if !view.diff {
        return (0..view.lines.len())
            .map(|at| Numbers {
                old: None,
                new: Some(view.first.saturating_add(at as u64)),
                rule: false,
            })
            .collect();
    }
    let (mut old, mut new) = (view.first, view.first);
    view.lines
        .iter()
        .enumerate()
        .map(|(at, line)| {
            let jumps =
                |given: Option<u64>, counted: u64| given.is_some_and(|given| given != counted);
            let rule = at > 0 && (jumps(line.old, old) || jumps(line.new, new));
            old = line.old.unwrap_or(old);
            new = line.new.unwrap_or(new);
            let (has_old, has_new) = match line.change {
                None => (true, true),
                Some(LineChange::Added) => (false, true),
                Some(LineChange::Removed) => (true, false),
            };
            let numbers = Numbers {
                old: has_old.then_some(old),
                new: has_new.then_some(new),
                rule,
            };
            old = old.saturating_add(u64::from(has_old));
            new = new.saturating_add(u64::from(has_new));
            numbers
        })
        .collect()
}

/// Which rows of a view numbered `numbers` the marks `marks` cover, and the words drawn after each: a mark covers the
/// rows its numbers name, in the view's numbers, and a run of rows without one (a diff's removed lines) between two
/// rows it covers; its words go after the first row it covers, those of two marks there joined by "; ".
fn covered(numbers: &[Numbers], marks: &[CodeMark]) -> (Vec<bool>, Vec<Option<String>>) {
    let mut marked = vec![false; numbers.len()];
    let mut words: Vec<Option<String>> = vec![None; numbers.len()];
    for mark in marks {
        let [from, to] = mark.lines;
        let named: Vec<bool> = numbers
            .iter()
            .map(|row| row.new.is_some_and(|number| (from..=to).contains(&number)))
            .collect();
        let mut first = None;
        // The last row with a number before each row, and whether the mark names it.
        let mut before = None;
        let mut at = 0;
        while at < numbers.len() {
            if numbers[at].new.is_some() {
                if named[at] {
                    marked[at] = true;
                    first.get_or_insert(at);
                }
                before = Some(named[at]);
                at += 1;
                continue;
            }
            // A run of rows without a number: covered when the rows on both sides of it are.
            let end = (at..numbers.len())
                .find(|row| numbers[*row].new.is_some())
                .unwrap_or(numbers.len());
            if before == Some(true) && end < numbers.len() && named[end] {
                marked[at..end].iter_mut().for_each(|row| *row = true);
            }
            at = end;
        }
        if let (Some(first), Some(label)) = (
            first,
            mark.label.as_deref().filter(|label| !label.is_empty()),
        ) {
            let joined = match words[first].take() {
                Some(before) => format!("{before}; {label}"),
                None => label.to_owned(),
            };
            words[first] = Some(joined);
        }
    }
    (marked, words)
}

/// One row of a code view as it is drawn.
struct Row {
    numbers: Numbers,
    change: Option<LineChange>,
    runs: Vec<Run>,
    /// How many columns of the monospaced font its words take, as they are drawn ([`columns_of`]).
    columns: usize,
    marked: bool,
    /// The words of the marks whose first row it is, whole.
    words: Option<String>,
}

impl Row {
    fn bytes(&self) -> usize {
        size_of::<Self>()
            + self.runs.iter().map(Run::bytes).sum::<usize>()
            + self.words.as_ref().map_or(0, String::len)
    }
}

/// A code view as an item shows it: its rows, each with its numbers worked out, its tabs expanded, its words cut at
/// [`SHOWN_LINE_CHARS`], and whether a mark covers it; the widest row's columns, and the widest number's digits.
pub struct ShownCode {
    rows: Vec<Row>,
    widest: usize,
    digits: usize,
    diff: bool,
}

/// A line's runs, each tab expanded to spaces up to the next multiple of [`TAB_COLUMNS`] columns of the line, each run
/// keeping its span's style, cut after [`SHOWN_LINE_CHARS`] characters with "…"; and how many columns they take, a
/// wide character counting two ([`columns_of`]).
fn line_runs(line: &CodeLine) -> (Vec<Run>, usize) {
    let spans: Vec<(Option<&Span>, &str)> = match &line.words {
        LineWords::Text(text) => vec![(None, text.as_str())],
        LineWords::Spans(spans) => spans
            .iter()
            .map(|span| (Some(span), span.text.as_str()))
            .collect(),
    };
    let run = |span: Option<&Span>, shown: String| match span {
        Some(span) => Run::of(span, shown),
        None => Run::plain(shown),
    };
    let mut runs = Vec::with_capacity(spans.len());
    let (mut chars, mut columns) = (0, 0);
    for (span, text) in spans {
        let mut shown = String::new();
        for character in text.chars() {
            // A tab is as many spaces as reach the next stop, each a character and a column of its own.
            let (put, times, each) = if character == '\t' {
                (' ', TAB_COLUMNS - columns % TAB_COLUMNS, 1)
            } else {
                (character, 1, columns_of(character))
            };
            for _ in 0..times {
                if chars == SHOWN_LINE_CHARS {
                    runs.push(run(span, shown));
                    runs.push(Run::plain("…".to_owned()));
                    return (runs, columns + 1);
                }
                shown.push(put);
                chars += 1;
                columns += each;
            }
        }
        runs.push(run(span, shown));
    }
    (runs, columns)
}

/// The words of the marks whose first row a row is, as a code view draws them after it: cut at [`MARK_WORDS_CHARS`]
/// with "…", on one line, a line end or a tab in them a space.
fn mark_line(words: &str) -> String {
    cut(words, MARK_WORDS_CHARS)
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}

impl ShownCode {
    /// The view `view` as it is drawn.
    pub fn of(view: &CodeView) -> Self {
        let numbers = numbered(view);
        let (marked, mut words) = covered(&numbers, &view.marks);
        let rows: Vec<Row> = view
            .lines
            .iter()
            .zip(numbers)
            .zip(marked)
            .enumerate()
            .map(|(at, ((line, numbers), marked))| {
                let (runs, columns) = line_runs(line);
                Row {
                    numbers,
                    change: line.change,
                    runs,
                    columns,
                    marked,
                    words: words[at].take(),
                }
            })
            .collect();
        let widest = rows
            .iter()
            .map(|row| {
                row.columns
                    + row
                        .words
                        .as_ref()
                        .map_or(0, |words| 2 + columns(&mark_line(words)))
            })
            .max()
            .unwrap_or(0);
        let highest = rows
            .iter()
            .flat_map(|row| [row.numbers.old, row.numbers.new])
            .flatten()
            .max()
            .unwrap_or(0);
        Self {
            rows,
            widest,
            digits: highest.to_string().len(),
            diff: view.diff,
        }
    }

    /// About how many bytes it holds.
    pub fn bytes(&self) -> usize {
        self.rows.iter().map(Row::bytes).sum()
    }

    /// How many characters its gutter takes: the numbers, and in a diff the old and the new number and the sign, with
    /// a space between each.
    fn gutter_chars(&self) -> usize {
        if self.diff {
            self.digits * 2 + 3
        } else {
            self.digits
        }
    }
}

/// A row's numbers as the gutter shows them, each right-aligned in `digits`: in a diff the old and the new, blank where
/// the row has none, and its sign.
fn gutter(row: &Row, digits: usize, diff: bool) -> String {
    let number = |number: Option<u64>| {
        number.map_or_else(|| " ".repeat(digits), |number| format!("{number:>digits$}"))
    };
    if !diff {
        return number(row.numbers.new);
    }
    let sign = match row.change {
        None => ' ',
        Some(LineChange::Added) => '+',
        Some(LineChange::Removed) => '-',
    };
    format!(
        "{} {} {sign}",
        number(row.numbers.old),
        number(row.numbers.new)
    )
}

/// The words of a code view's row as one job in `font`, in the theme of `visuals`, never wrapped.
fn row_job(row: &Row, font: &egui::FontId, visuals: &egui::Visuals) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    for run in &row.runs {
        job.append(&run.text, 0.0, run.format(font.clone(), visuals));
    }
    job
}

/// Draws a code view on the background of the theme's text edit, its extreme background, inside a thin border, so that
/// every name's shade and the theme's text read at 4.5 on each of its rows, tinted or not; in the monospaced font at
/// one row height, never wrapped: the gutter of numbers in the quieter colour, a diff's added and removed rows and a
/// marked row each in one opaque colour across the view ([`row_fill`]), a marked row with a bar of the accent colour
/// at the gutter's edge, a mark's words
/// after its first row, and a rule above a row whose numbers jump. It takes its whole height and the width of its
/// widest row, or the board's when that is wider, and scrolls sideways when it is wider than the board; only the rows
/// in sight are laid out and painted. `salt`, the item's id, keeps two views on one board apart. Gives back the row the
/// pointer is over, where it shows, with its marks' words, when it has any.
pub fn draw_code(ui: &mut egui::Ui, code: &ShownCode, salt: &str) -> Option<(egui::Rect, String)> {
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let (advance, row_height) = ui
        .ctx()
        .fonts_mut(|fonts| (fonts.glyph_width(&font, '0'), fonts.row_height(&font)));
    let gutter_width = code.gutter_chars() as f32 * advance;
    let text_left = CODE_PAD + gutter_width + advance;
    let width = text_left + code.widest as f32 * advance + CODE_PAD;
    let height = 2.0 * CODE_PAD + code.rows.len() as f32 * row_height;
    let mut pointed = None;
    egui::ScrollArea::horizontal()
        .id_salt(("code-scroll", salt))
        .show(ui, |ui| {
            let size = egui::vec2(width.max(ui.available_width()), height);
            let (place, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            let clip = ui.clip_rect().intersect(place);
            if clip.width() <= 0.0 || clip.height() <= 0.0 {
                return;
            }
            let visuals = ui.visuals();
            let dark = visuals.dark_mode;
            let painter = ui.painter().with_clip_rect(clip);
            // Not Markdown's code background: the theme's text reads below 4.5 on it.
            painter.rect_filled(place, 4.0, visuals.extreme_bg_color);
            let top = place.top() + CODE_PAD;
            // The rows in sight, from the clip: those above and below it are neither laid out nor painted.
            let first = ((clip.top() - top) / row_height).floor().max(0.0) as usize;
            let last = (((clip.bottom() - top) / row_height).ceil().max(0.0) as usize)
                .min(code.rows.len());
            // The gutter's numbers and a mark's words are in egui's weak text colour, the quieter one egui gives what
            // is secondary, and are not held to 4.5 as the line's words are: they are not what the view is read for,
            // and the weak text egui draws itself keeps to no ratio either.
            let (weak, accent) = (visuals.weak_text_color(), visuals.selection.stroke.color);
            let bar_x = place.left() + CODE_PAD + gutter_width + advance / 2.0;
            for at in first..last.max(first) {
                let row = &code.rows[at];
                let y = top + at as f32 * row_height;
                let across = egui::Rect::from_min_max(
                    egui::pos2(place.left(), y),
                    egui::pos2(place.right(), y + row_height),
                );
                if let Some(fill) = row_fill(row.change, row.marked, dark) {
                    painter.rect_filled(across, 0.0, fill);
                }
                if row.marked {
                    painter.rect_filled(
                        egui::Rect::from_min_max(
                            egui::pos2(bar_x - MARK_BAR / 2.0, y),
                            egui::pos2(bar_x + MARK_BAR / 2.0, y + row_height),
                        ),
                        0.0,
                        accent,
                    );
                }
                if row.numbers.rule {
                    painter.hline(place.x_range(), y, egui::Stroke::new(1.0, weak));
                }
                painter.text(
                    egui::pos2(place.left() + CODE_PAD, y),
                    egui::Align2::LEFT_TOP,
                    gutter(row, code.digits, code.diff),
                    font.clone(),
                    weak,
                );
                let galley = painter.layout_job(row_job(row, &font, visuals));
                let after = place.left() + text_left + galley.size().x;
                painter.galley(
                    egui::pos2(place.left() + text_left, y),
                    galley,
                    visuals.text_color(),
                );
                if let Some(words) = &row.words {
                    painter.text(
                        egui::pos2(after + 2.0 * advance, y),
                        egui::Align2::LEFT_TOP,
                        mark_line(words),
                        font.clone(),
                        weak,
                    );
                    let seen = across.intersect(clip);
                    if ui.rect_contains_pointer(seen) {
                        pointed = Some((seen, words.clone()));
                    }
                }
            }
            // A thin border over the rows' colours, which sets the view off the panel on the light theme.
            painter.rect_stroke(
                place,
                4.0,
                visuals.widgets.noninteractive.bg_stroke,
                egui::StrokeKind::Inside,
            );
        });
    pointed
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::json;

    use super::*;

    /// A code view read from its content's JSON.
    fn view(wire: serde_json::Value) -> CodeView {
        match serde_json::from_value(wire).unwrap() {
            symbios_canvas_protocol::Content::Code(view) => view,
            other => panic!("{other:?}"),
        }
    }

    /// The numbers of each row: old, new and whether a rule is above it.
    fn numbers_of(view: &CodeView) -> Vec<(Option<u64>, Option<u64>, bool)> {
        numbered(view)
            .into_iter()
            .map(|numbers| (numbers.old, numbers.new, numbers.rule))
            .collect()
    }

    #[test]
    fn a_views_lines_count_on_from_first_one_a_line() {
        let plain = view(json!({"kind": "code", "lines": ["a", "b", "c"], "first": 41}));
        assert_eq!(
            numbers_of(&plain),
            [
                (None, Some(41), false),
                (None, Some(42), false),
                (None, Some(43), false)
            ]
        );
        let from_one = view(json!({"kind": "code", "lines": ["a"]}));
        assert_eq!(numbers_of(&from_one), [(None, Some(1), false)]);
    }

    #[test]
    fn a_diffs_lines_count_the_old_and_the_new_file_and_old_or_new_set_them_with_a_rule_where_they_jump()
     {
        let diff = view(json!({
            "kind": "code",
            "diff": true,
            "first": 10,
            "lines": [
                "context",
                {"text": "gone", "change": "removed"},
                {"text": "gone too", "change": "removed"},
                {"text": "came", "change": "added"},
                "context again",
                // A second hunk: both numbers jump.
                {"text": "far on", "old": 80, "new": 79},
                {"text": "new there", "change": "added"},
                // Numbers that follow on from the line before: no rule.
                {"text": "follows", "old": 81, "new": 81},
                // Only the new number jumps.
                {"text": "jumps", "new": 200},
                "last"
            ]
        }));

        assert_eq!(
            numbers_of(&diff),
            [
                (Some(10), Some(10), false),
                (Some(11), None, false),
                (Some(12), None, false),
                (None, Some(11), false),
                (Some(13), Some(12), false),
                (Some(80), Some(79), true),
                (None, Some(80), false),
                (Some(81), Some(81), false),
                (Some(82), Some(200), true),
                (Some(83), Some(201), false),
            ]
        );
        // The first line never has a rule, whatever it gives.
        let first = view(
            json!({"kind": "code", "diff": true, "lines": [{"text": "a", "old": 7, "new": 9}]}),
        );
        assert_eq!(numbers_of(&first), [(Some(7), Some(9), false)]);
    }

    #[test]
    fn a_mark_covers_its_lines_by_the_views_numbers_with_the_removed_lines_between_and_its_words_go_on_its_first()
     {
        let diff = view(json!({
            "kind": "code",
            "diff": true,
            "lines": [
                "one",
                {"text": "two", "change": "removed"},
                {"text": "three", "change": "removed"},
                "four",
                {"text": "five", "change": "removed"},
                "six"
            ],
            "marks": [
                {"lines": [1, 2], "label": "both"},
                {"line": 3, "label": "the last"},
                {"line": 1, "label": "again"},
                {"lines": [50, 60], "label": "not here"}
            ]
        }));
        let numbers = numbered(&diff);
        let new: Vec<Option<u64>> = numbers.iter().map(|row| row.new).collect();
        assert_eq!(new, [Some(1), None, None, Some(2), None, Some(3)]);

        let (marked, words) = covered(&numbers, &diff.marks);

        assert_eq!(marked, [true, true, true, true, false, true]);
        assert_eq!(
            words,
            [
                Some("both; again".to_owned()),
                None,
                None,
                None,
                None,
                Some("the last".to_owned())
            ]
        );
    }

    #[test]
    fn a_line_is_cut_at_the_cap_with_an_ellipsis_and_the_widest_line_sets_the_width() {
        let long = "x".repeat(SHOWN_LINE_CHARS + 50);
        let code = ShownCode::of(&view(json!({
            "kind": "code",
            "lines": ["short", [{"text": "ab", "color": "red"}, {"text": long}], "mid"],
            "first": 998,
            "marks": [{"line": 998, "label": "w".repeat(100)}]
        })));

        assert_eq!(code.rows[1].columns, SHOWN_LINE_CHARS + 1);
        assert_eq!(code.rows[1].runs.last().unwrap().text, "…");
        assert_eq!(
            code.rows[1].runs[0].color,
            Some(Color::Named(ColorName::Red))
        );
        assert_eq!(code.widest, SHOWN_LINE_CHARS + 1);
        assert_eq!(code.digits, 4, "998 to 1000");
        // The words of a mark count as drawn: two spaces, then cut with "…".
        let marked = ShownCode::of(&view(json!({
            "kind": "code",
            "lines": ["short"],
            "marks": [{"line": 1, "label": "w".repeat(100)}]
        })));
        assert_eq!(marked.widest, 5 + 2 + MARK_WORDS_CHARS + 1);
    }

    #[test]
    fn a_styled_text_shows_its_first_characters_and_says_how_many_bytes_follow() {
        let spans = [
            Span::plain("héllo"),
            Span::plain(" world"),
            Span::plain("!"),
        ];

        let shown = ShownStyled::of(&spans, 7);
        let whole = ShownStyled::of(&spans, 100);

        let texts: Vec<&str> = shown.runs.iter().map(|run| run.text.as_str()).collect();
        assert_eq!(texts, ["héllo", " w"]);
        assert_eq!(shown.more, "orld!".len());
        assert_eq!(whole.runs.len(), 3);
        assert_eq!(whole.more, 0);
    }

    /// The relative luminance of `color`, as WCAG 2 defines it.
    pub(crate) fn luminance(color: egui::Color32) -> f64 {
        let linear = |channel: u8| {
            let channel = f64::from(channel) / 255.0;
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
    }

    /// The contrast ratio of two opaque colours, as WCAG 2 defines it: 1 to 21.
    pub(crate) fn contrast(one: egui::Color32, other: egui::Color32) -> f64 {
        let (one, other) = (luminance(one), luminance(other));
        (one.max(other) + 0.05) / (one.min(other) + 0.05)
    }

    /// `over`, premultiplied as egui keeps a colour, drawn on the opaque `under`: in linear light (`linear`) as the
    /// window composites it, or in sRGB as egui's own painters do. The window's bevy_egui shader turns each
    /// premultiplied sRGB channel into linear light and blends it so into an sRGB target (`Rgba8UnormSrgb`), which a
    /// snapshot is drawn into as well; egui's painters, and the critic of round (a), blend the sRGB values. Each
    /// contrast is held under both.
    fn blend(over: egui::Color32, under: egui::Color32, linear: bool) -> egui::Color32 {
        use egui::ecolor::{gamma_u8_from_linear_f32, linear_f32_from_gamma_u8};
        let keep = 1.0 - f32::from(over.a()) / 255.0;
        let mix = |top: u8, below: u8| {
            if linear {
                gamma_u8_from_linear_f32(
                    linear_f32_from_gamma_u8(top) + linear_f32_from_gamma_u8(below) * keep,
                )
            } else {
                (f32::from(top) + f32::from(below) * keep)
                    .round()
                    .min(255.0) as u8
            }
        };
        egui::Color32::from_rgb(
            mix(over.r(), under.r()),
            mix(over.g(), under.g()),
            mix(over.b(), under.b()),
        )
    }

    /// The name of the theme of `visuals`.
    fn theme(visuals: &egui::Visuals) -> &'static str {
        if visuals.dark_mode { "dark" } else { "light" }
    }

    /// Every colour a row of a code view has behind its words in the theme of `visuals`, each with what it is: the
    /// view's background, or a tinted row's opaque colour, drawn as given with no blending.
    fn rows(visuals: &egui::Visuals) -> Vec<(&'static str, egui::Color32)> {
        let dark = visuals.dark_mode;
        let kinds = [
            ("plain", None, false),
            ("added", Some(LineChange::Added), false),
            ("removed", Some(LineChange::Removed), false),
            ("marked", None, true),
            ("added and marked", Some(LineChange::Added), true),
            ("removed and marked", Some(LineChange::Removed), true),
        ];
        kinds
            .into_iter()
            .map(|(what, change, marked)| {
                let fill = row_fill(change, marked, dark);
                assert_eq!(fill.is_none(), what == "plain", "{what}");
                assert!(fill.is_none_or(|fill| fill.is_opaque()), "{what}: {fill:?}");
                (what, fill.unwrap_or(visuals.extreme_bg_color))
            })
            .collect()
    }

    /// Whether every contrast `told` gives, each with what it is, is at least 4.5; gives back the lowest.
    fn at_least_4_5(told: Vec<(String, f64)>) -> (String, f64) {
        let failing: Vec<String> = told
            .iter()
            .filter(|(_, ratio)| *ratio < 4.5)
            .map(|(what, ratio)| format!("{what}: {ratio:.2}"))
            .collect();
        assert!(failing.is_empty(), "below 4.5: {failing:#?}");
        told.into_iter()
            .min_by(|one, other| one.1.total_cmp(&other.1))
            .unwrap()
    }

    #[test]
    fn every_names_shade_and_the_themes_text_read_at_4_5_on_the_panel_and_every_row_of_a_code_view_of_both_themes()
     {
        for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
            let mut told = Vec::new();
            let mut behind = rows(&visuals);
            // A styled text's words, on the panel.
            behind.push(("panel", visuals.panel_fill));
            let mut words: Vec<(&str, egui::Color32)> = ColorName::ALL
                .iter()
                .map(|name| (name.name(), shade(Color::Named(*name), visuals.dark_mode)))
                .collect();
            words.push(("text", visuals.text_color()));
            words.push(("strong text", visuals.strong_text_color()));
            for (row, background) in &behind {
                for (what, color) in &words {
                    told.push((
                        format!("{what} on the {row} row of the {} theme", theme(&visuals)),
                        contrast(*color, *background),
                    ));
                }
            }
            let (lowest, ratio) = at_least_4_5(told);
            eprintln!("lowest: {lowest}: {ratio:.2}");
        }
    }

    #[test]
    fn the_themes_text_reads_at_4_5_on_every_names_tint_over_the_panel_and_every_row_of_a_code_view_of_both_themes()
     {
        for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
            let mut told = Vec::new();
            for linear in [true, false] {
                let mut under = rows(&visuals);
                // A styled text's background, over the panel.
                under.push(("panel", visuals.panel_fill));
                for name in ColorName::ALL {
                    let tinted = tint(Color::Named(name), visuals.dark_mode);
                    for (row, background) in &under {
                        let behind = blend(tinted, *background, linear);
                        for (what, words) in [
                            ("text", visuals.text_color()),
                            ("strong text", visuals.strong_text_color()),
                        ] {
                            told.push((
                                format!(
                                    "the {what} on {} over the {row} row of the {} theme, blended in {}",
                                    name.name(),
                                    theme(&visuals),
                                    if linear { "linear light" } else { "sRGB" }
                                ),
                                contrast(words, behind),
                            ));
                        }
                    }
                    // A tint: of its hue, and faint, so that it is told from the panel but stays near it.
                    assert_ne!(
                        blend(tinted, visuals.panel_fill, linear),
                        visuals.panel_fill,
                        "{}",
                        name.name()
                    );
                }
            }
            let (lowest, ratio) = at_least_4_5(told);
            eprintln!("lowest: {lowest}: {ratio:.2}");
        }
        // `#rrggbb` is drawn as given, whatever the theme.
        let given = Color::Rgb([1, 2, 3]);
        for dark in [true, false] {
            assert_eq!(shade(given, dark), egui::Color32::from_rgb(1, 2, 3));
            assert_eq!(tint(given, dark), egui::Color32::from_rgb(1, 2, 3));
        }
    }

    #[test]
    fn a_diffs_added_and_removed_rows_and_a_marked_one_stay_told_apart_in_both_themes() {
        for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
            let behind: Vec<egui::Color32> =
                rows(&visuals).into_iter().map(|(_, color)| color).collect();
            for (at, one) in behind.iter().enumerate() {
                assert!(
                    !behind[at + 1..].contains(one),
                    "two rows alike in the {} theme: {behind:?}",
                    theme(&visuals)
                );
            }
            // Added and removed, plain or marked, differ by at least 20 in some channel.
            let dark = visuals.dark_mode;
            for marked in [false, true] {
                let added = row_fill(Some(LineChange::Added), marked, dark).unwrap();
                let removed = row_fill(Some(LineChange::Removed), marked, dark).unwrap();
                let apart = (0..3)
                    .map(|channel| added[channel].abs_diff(removed[channel]))
                    .max()
                    .unwrap();
                assert!(
                    apart >= 20,
                    "added {added:?} and removed {removed:?}, marked {marked}, in the {} theme",
                    theme(&visuals)
                );
            }
        }
    }

    /// The words drawn in one pass of a window of `size` that draws `code` alone.
    fn drawn(code: &ShownCode, size: egui::Vec2) -> Vec<String> {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..egui::RawInput::default()
        };
        let mut shapes = Vec::new();
        // The first pass has no fonts to measure with; the second draws.
        for _ in 0..2 {
            let mut output = ctx.run_ui(raw.clone(), |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| draw_code(ui, code, "view"));
                });
            });
            output.textures_delta.clear();
            shapes = output.shapes;
        }
        shapes
            .into_iter()
            .filter_map(|clipped| match clipped.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn only_the_rows_in_sight_of_a_long_view_are_laid_out() {
        let lines: Vec<String> = (0..symbios_canvas_protocol::MAX_CODE_LINES)
            .map(|at| format!("line {at}"))
            .collect();
        let long = ShownCode::of(&view(json!({"kind": "code", "lines": lines})));
        let short = ShownCode::of(&view(
            json!({"kind": "code", "lines": ["line 0", "line 1"]}),
        ));

        let texts = drawn(&long, egui::vec2(600.0, 300.0));
        let few = drawn(&short, egui::vec2(600.0, 300.0));

        // A screenful: a gutter and a line for each row in sight, which a short window holds some twenty of.
        assert!(texts.len() < 80, "{} texts laid out", texts.len());
        assert!(
            texts.contains(&"line 0".to_owned()) && texts.contains(&"    1".to_owned()),
            "{texts:?}"
        );
        assert!(!texts.contains(&"line 19999".to_owned()));
        assert_eq!(few.len(), 4, "{few:?}");
    }

    /// The words of each row of `code`, its runs joined.
    fn words_of(code: &ShownCode) -> Vec<String> {
        code.rows
            .iter()
            .map(|row| row.runs.iter().map(|run| run.text.as_str()).collect())
            .collect()
    }

    #[test]
    fn a_tab_is_expanded_to_the_next_stop_of_four_columns_and_each_span_keeps_its_colour() {
        let code = ShownCode::of(&view(json!({
            "kind": "code",
            "lines": [
                "\tx\t\ty",
                [{"text": "\t", "color": "red"}, {"text": "ab\tc", "color": "blue"}, {"text": "\t"}],
                "日本\tx"
            ]
        })));

        assert_eq!(
            words_of(&code),
            ["    x       y", "    ab  c   ", "日本    x"]
        );
        let coloured: Vec<(&str, Option<Color>)> = code.rows[1]
            .runs
            .iter()
            .map(|run| (run.text.as_str(), run.color))
            .collect();
        assert_eq!(
            coloured,
            [
                ("    ", Some(Color::Named(ColorName::Red))),
                ("ab  c", Some(Color::Named(ColorName::Blue))),
                ("   ", None)
            ]
        );
        // Two wide characters take four columns, and the tab after them reaches the stop at eight.
        let columns: Vec<usize> = code.rows.iter().map(|row| row.columns).collect();
        assert_eq!(columns, [13, 12, 9]);
        assert_eq!(code.widest, 13);
        // A line of tabs is cut after its first characters as they are drawn, the spaces they expand to.
        let tabs = ShownCode::of(&view(
            json!({"kind": "code", "lines": ["\t".repeat(SHOWN_LINE_CHARS)]}),
        ));
        assert_eq!(
            words_of(&tabs)[0],
            format!("{}…", " ".repeat(SHOWN_LINE_CHARS))
        );
        assert_eq!(tabs.rows[0].columns, SHOWN_LINE_CHARS + 1);
    }

    #[test]
    fn a_character_is_counted_two_columns_wide_where_it_is_east_asian_wide_fullwidth_or_an_emoji() {
        for wide in [
            '日', 'の', 'コ', '、', '한', 'ｆ', '￥', '😀', '🚀', '🦀', '🫠', '✅', '⭐', '𠀋',
        ] {
            assert_eq!(columns_of(wide), 2, "{wide:?} U+{:04X}", u32::from(wide));
        }
        for narrow in [
            'a',
            ' ',
            'é',
            'ж',
            'λ',
            '…',
            '→',
            '─',
            '\u{ff61}',
            '\u{10ffff}',
        ] {
            assert_eq!(
                columns_of(narrow),
                1,
                "{narrow:?} U+{:04X}",
                u32::from(narrow)
            );
        }
        // The table is sorted and its ranges apart, as its search needs.
        assert!(WIDE.iter().all(|(from, to)| from <= to));
        assert!(WIDE.windows(2).all(|pair| pair[0].1 < pair[1].0));
    }

    #[test]
    fn a_code_views_width_covers_its_lines_with_tabs_and_wide_characters_as_egui_lays_them_out() {
        let code = ShownCode::of(&view(json!({
            "kind": "code",
            "lines": [
                "\tfn main() {\t// a tab\t\tand two",
                [{"text": "\t", "color": "red"}, {"text": "let 名前 = \"日本語のコード、한국어 ｆｕｌｌ\";", "color": "teal"}],
                "emoji 😀🚀🦀 and ✅ ⭐",
                "plain"
            ],
            "marks": [{"line": 2, "label": "漢字の言葉 😀 and some more words past the cut"}]
        })));
        let ctx = egui::Context::default();
        let mut measured = Vec::new();
        // The first pass has no fonts to measure with; the second lays out.
        for _ in 0..2 {
            measured.clear();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let font = egui::TextStyle::Monospace.resolve(ui.style());
                let advance = ui.ctx().fonts_mut(|fonts| fonts.glyph_width(&font, '0'));
                for row in &code.rows {
                    let line = ui
                        .painter()
                        .layout_job(row_job(row, &font, ui.visuals()))
                        .size()
                        .x;
                    let words = row.words.as_ref().map_or(0.0, |words| {
                        ui.painter()
                            .layout_no_wrap(mark_line(words), font.clone(), egui::Color32::WHITE)
                            .size()
                            .x
                    });
                    measured.push((advance, line, words));
                }
            });
            output.textures_delta.clear();
        }

        let advance = measured[0].0;
        assert!(advance > 0.0);
        for (row, (_, line, words)) in code.rows.iter().zip(&measured) {
            // The line as counted covers the line as laid out, to within the rounding of a galley's size; and with its
            // mark's words after it, the view's width.
            assert!(
                *line <= row.columns as f32 * advance + 0.5,
                "{line} laid out, {} columns of {advance}",
                row.columns
            );
            let drawn = line
                + if *words > 0.0 {
                    2.0 * advance + words
                } else {
                    0.0
                };
            assert!(
                drawn <= code.widest as f32 * advance + 0.5,
                "{drawn} drawn, {} columns of {advance}",
                code.widest
            );
        }
        // Expanded, a tab is as wide as the spaces it stands for: the first line's ASCII is measured exactly, to the
        // half point egui rounds a galley's size to.
        assert!(
            (measured[0].1 - code.rows[0].columns as f32 * advance).abs() < 0.5,
            "{} against {}",
            measured[0].1,
            code.rows[0].columns as f32 * advance
        );
    }

    #[test]
    fn a_code_view_is_drawn_on_the_text_edits_background_inside_a_thin_border_in_both_themes() {
        let code = ShownCode::of(&view(json!({"kind": "code", "lines": ["a"]})));
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            let ctx = egui::Context::default();
            ctx.set_theme(theme);
            let visuals = theme.default_visuals();
            let mut shapes = Vec::new();
            for _ in 0..2 {
                let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    egui::CentralPanel::default().show(ui, |ui| draw_code(ui, &code, "view"));
                });
                output.textures_delta.clear();
                shapes = output.shapes;
            }
            let rects: Vec<&egui::epaint::RectShape> = shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect) => Some(rect),
                    _ => None,
                })
                .collect();
            assert!(
                rects
                    .iter()
                    .any(|rect| rect.fill == visuals.extreme_bg_color),
                "{theme:?}: {rects:?}"
            );
            assert!(
                rects.iter().any(
                    |rect| rect.stroke == visuals.widgets.noninteractive.bg_stroke
                        && rect.fill == egui::Color32::TRANSPARENT
                ),
                "{theme:?}: {rects:?}"
            );
            assert!(
                !rects.iter().any(|rect| rect.fill == visuals.code_bg_color),
                "{theme:?}: {rects:?}"
            );
        }
    }
}
