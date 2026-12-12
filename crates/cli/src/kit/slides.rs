//! `canvas slides`: a Markdown file as a deck, a board of pages that turn by key and by button, with build steps and
//! transitions (canvas #52).
//!
//! The canvas has every block a deck needs (pages nodes, live `shown`, keys, buttons, `set` actions with expressions,
//! transitions), and the kit writes a board of them: no Markdown crate, the deck is cut by lines ([`Deck::read`]), and
//! nothing new in the protocol or the canvas.
//!
//! The person's place is one number of the board's state, [`SLIDE`]: the page's index from 0, plus [`BUILD`], 1/64,
//! for each build step shown, which is exact in binary, so that no step is lost to rounding. The pages node shows its
//! whole part, and build step `k` of page `i` shows while the value is at least `i + k/64`. Next and Back are each one
//! `set` of the value to an expression with the deck's build counts in it as literals ([`next`], [`back`]), repeated
//! in each key and button that runs it. A deck at every limit keeps within the caps of one board
//! (`a_deck_at_every_limit_keeps_within_the_caps_of_one_board`).

use std::path::Path;

use serde_json::{Map, Value, json};
use symbios_canvas_protocol::{Code, Failure, Id, MAX_BOARD_ITEMS, MAX_LABEL_BYTES};

use super::Written;
use super::source::MAX_SOURCE_BYTES;
use crate::Env;
use crate::commands::{SESSION, SNAPSHOT};
use crate::content;
use crate::words::{Takes, Words, id, refused};

/// What `canvas slides` takes.
pub const TAKES: Takes = Takes {
    name: "slides",
    usage: "canvas slides <board> (--file <path> | --stdin) [--title <title>] [--size <w>x<h>] [--show] \
            [--snapshot <path>] [--session <session>]",
    arguments: &["<board>"],
    values: &["file", "title", "size", SNAPSHOT, SESSION],
    flags: &["stdin", "show"],
    repeats: &[],
};

/// What `canvas slides` does, as `canvas help` says it.
pub const DOES: &str = "write a board of a deck of pages from Markdown, read from --file or stdin, UTF-8 of at most \
                        8 MiB. A front matter block at the very start, a line --- whose next line reads as YAML, a \
                        key then `:`, up to the next line --- or ..., is skipped, and a `title:` line in it titles the \
                        board; any other --- first line parts the pages. Lines --- (spaces after allowed) with a blank \
                        line or the file's start before them, outside fenced code blocks of ``` or ~~~, part the \
                        pages, as Marp and pandoc read a deck; a --- right under a line of text stays in the page, \
                        drawn as a rule. A file without such a line is parted at each heading # or ##, outside fenced \
                        code blocks, so that a document reads as a deck as it stands; the text before the first \
                        heading is a page of its own. One such --- anywhere cuts the whole file at its rules, and \
                        none at its headings: the answer's `cut` says which, \"rules\" or \"headings\". A line \
                        `. . .` ends a build step: what follows it on the page shows at the next step, fading in. A \
                        paragraph that is only ![alt](path), or such a line with a heading right after it, is an \
                        image item, its path read from the Markdown file's folder, or from the current one with \
                        --stdin, PNG or JPEG, sent only when the canvas's store lacks it, any other format refused at \
                        its item as `show` refuses it; a path with :// stays Markdown text, as the canvas fetches \
                        nothing. A rule, a `. . .` and an image count only on a line indented at most 3 spaces: one \
                        indented more is code, and stays text. Pages and steps of only blank lines are dropped, and a \
                        file with no page is refused. Each step is a Markdown item `p<page>-<step>`, both counted from \
                        0, with `-2`, `-3` and on for the items after it when an image splits it, in a column node of \
                        the same id, in the column node `p<page>`, a page of the pages node `deck`; above it a row of \
                        the buttons `back` and `next`, together at its left, and the Markdown `count` after them, \
                        which says the page as \"3 / 10\". Next (ArrowRight, Space, PageDown, or the button) shows the \
                        page's next build while it has one, else the next page at its start; Back (ArrowLeft, PageUp, \
                        or the button) hides the last build shown, and at a page's start goes to the page before, \
                        fully built; Home goes to the first page, and End to the last, fully built. Back is greyed at \
                        the first page's start, and Next on the last page fully built. The page slides as it turns, \
                        and a build fades in and out. The board's state is one number, `slide`: the page's index from \
                        0, plus 1/64 for each build step shown, so that `canvas state set <board> slide=4` sends the \
                        person to the fifth page at its start. A value past a page's builds shows the page fully \
                        built, and Back takes a press for each 64th it is past them, as after an edit took builds \
                        away. The board is titled --title, else the front matter's title, else the words of the \
                        deck's first heading that has some, without the marks the canvas draws as style: a code \
                        span's backticks, ** and *, and a link's target; underscores stay. The same file again \
                        changes nothing and makes no revision; an edited file changes the pages it changed, and \
                        `slide` keeps its value, so that the person stays on the same page and build. The pages node \
                        gives the size of its page, 1280x720 points, or --size <w>x<h>, each side from 320 to 3840: \
                        `canvas board show <board> --full` shows the page alone in the full view, laid out at that \
                        size and scaled to fit the window, letterboxed, so that the deck looks the same on any \
                        screen; a smaller size makes the words larger there. Escape leaves the full view, F6 shows \
                        the notes, and the zoom keys do nothing while the page is fitted. At most 200 pages, 32 \
                        builds a page, 200 builds and 32 pages with builds in all, and 1000 items, images and the \
                        three controls counted: a deck past one is refused with what to do, and nothing is applied. \
                        --show brings its tab to the front inside the canvas, and with --snapshot <path> the board is \
                        drawn to that file once it is applied. The answer adds `cut`, `size`, the page's size as \
                        [w, h], and `pages`: for each page, in order, `heading`, the words of its first heading that \
                        has some, as the title takes them, or null, `builds`, how many it has, and `items`, its \
                        items' ids in order";

/// An example of `canvas slides`, as a shell takes it.
pub const EXAMPLE: &str = "canvas slides talk --file talk.md --show";

/// The value of the board's state that holds the person's place: the page's index from 0, plus [`BUILD`] for each
/// build step shown.
pub const SLIDE: &str = "slide";

/// The id of the pages node, whose page is [`SLIDE`].
pub const DECK: &str = "deck";

/// The button that runs Back.
pub const BACK: &str = "back";

/// The Markdown that says which page shows, as "3 / 10".
pub const COUNT: &str = "count";

/// The button that runs Next.
pub const NEXT: &str = "next";

/// What a build step adds to [`SLIDE`]: 1/64, exact in binary.
pub const BUILD: f64 = 1.0 / 64.0;

/// The most pages a deck has.
pub const MOST_PAGES: usize = 200;

/// The most builds a page has: 32 sixty-fourths, so that a page's builds stay inside its whole part with room.
pub const MOST_PAGE_BUILDS: usize = 32;

/// The most builds a deck has, its pages' together: each is a transition, and a board takes 256.
pub const MOST_BUILDS: usize = 200;

/// The most pages of a deck that have builds: Next's expression grows by 7 nodes for each, 246 at 32, and one
/// expression holds at most 256.
pub const MOST_BUILT_PAGES: usize = 32;

/// The size of a deck's page in points, which the full view lays it out at and scales to fit the window (canvas
/// #52), when `--size` gives none: 1280 by 720, the owner's.
pub const PAGE_SIZE: [u32; 2] = [1280, 720];

/// The fewest points `--size` gives a side of the page.
pub const LEAST_PAGE_SIDE: u32 = 320;

/// The most points `--size` gives a side of the page.
pub const MOST_PAGE_SIDE: u32 = 3840;

/// The keys that run Next.
pub const NEXT_KEYS: [&str; 3] = ["ArrowRight", "Space", "PageDown"];

/// The keys that run Back.
pub const BACK_KEYS: [&str; 2] = ["ArrowLeft", "PageUp"];

/// How long a page takes to slide, in seconds.
const PAGE_SECS: f64 = 0.35;

/// How long a build step takes to fade in or out, in seconds.
const BUILD_SECS: f64 = 0.25;

/// The board `canvas slides` applies: the one its words name.
pub fn board(words: &Words) -> Result<Id, Failure> {
    id("board", words.argument(0))
}

/// What `canvas slides` writes from its words, with the Markdown they name read in `env`: the board of the deck,
/// titled `--title`, else by the front matter or the first heading; its tab brought to the front with `--show`; and
/// `pages` added to the answer.
pub fn write(words: &Words, env: &Env) -> Result<Written, Failure> {
    if let Some(given) = words.value("title")
        && given.len() > MAX_LABEL_BYTES
    {
        return Err(refused(
            &TAKES,
            format!(
                "`--title` holds {} bytes, and one holds at most {MAX_LABEL_BYTES}",
                given.len()
            ),
        ));
    }
    let path = match (words.value("file"), words.flag("stdin")) {
        (Some(_), true) => {
            return Err(refused(
                &TAKES,
                "`slides` reads its Markdown from --file or from stdin with --stdin, and was given both".to_owned(),
            ));
        }
        (None, false) => {
            return Err(refused(
                &TAKES,
                "`slides` needs a deck in Markdown: --file <path>, or --stdin".to_owned(),
            ));
        }
        (path, _) => path,
    };
    let size = words
        .value("size")
        .map(page_size)
        .transpose()?
        .unwrap_or(PAGE_SIZE);
    let text = read(path, env)?;
    // An image's path is read from the Markdown file's folder, or from the current one for stdin.
    let base = path.map(|path| Path::new(path).parent().unwrap_or(Path::new("")));
    let deck = Deck::read(&text, base);
    deck.check(path.unwrap_or("stdin"))?;
    let title = words
        .value("title")
        .map(str::to_owned)
        .or_else(|| deck.title.clone())
        .or_else(|| deck.pages.iter().find_map(|page| page.heading.clone()))
        .map(|title| cut(&title, MAX_LABEL_BYTES).to_owned());
    let (document, adds) = deck.board_at(title, size);
    Ok(Written {
        document,
        show: words.flag("show"),
        reset_state: false,
        wait: None,
        adds,
    })
}

/// The size of the page that `--size` gives as `written`, such as `1024x768`: two whole numbers of points, each from
/// [`LEAST_PAGE_SIDE`] to [`MOST_PAGE_SIDE`].
fn page_size(written: &str) -> Result<[u32; 2], Failure> {
    let side = |word: &str| {
        word.bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| word.parse::<u32>().ok())
            .flatten()
            .filter(|side| (LEAST_PAGE_SIDE..=MOST_PAGE_SIDE).contains(side))
    };
    match written.split_once('x').map(|(w, h)| (side(w), side(h))) {
        Some((Some(width), Some(height))) => Ok([width, height]),
        _ => Err(refused(
            &TAKES,
            format!(
                "`--size` is the size of a page in points, a width and a height each from {LEAST_PAGE_SIDE} to \
                 {MOST_PAGE_SIDE}, such as 1280x720, not `{written}`"
            ),
        )),
    }
}

/// The Markdown at `path`, or on stdin when there is none: UTF-8 of at most [`MAX_SOURCE_BYTES`].
fn read(path: Option<&str>, env: &Env) -> Result<String, Failure> {
    let (bytes, from) = content::read_up_to(path, MAX_SOURCE_BYTES, env)?;
    if bytes.len() > MAX_SOURCE_BYTES {
        return Err(Failure::new(
            Code::BadArguments,
            format!(
                "{from} holds more than the {MAX_SOURCE_BYTES} bytes (8 MiB) `canvas slides` reads"
            ),
            "split the deck into files of their own, each a board",
        ));
    }
    String::from_utf8(bytes).map_err(|error| {
        let bytes = error.as_bytes();
        let line = bytes[..error.utf8_error().valid_up_to()]
            .iter()
            .filter(|byte| **byte == b'\n')
            .count()
            + 1;
        Failure::new(
            Code::BadArguments,
            format!("{from} is not UTF-8 text: line {line} holds a byte that is not"),
            "`canvas slides` reads Markdown in UTF-8: convert the file first, such as with iconv",
        )
    })
}

/// `text` cut to at most `most` bytes, where a character ends.
fn cut(text: &str, most: usize) -> &str {
    if text.len() <= most {
        return text;
    }
    let mut end = most;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// A deck read from Markdown: its title from the front matter, if any, how it was cut, and its pages.
#[derive(Debug, Clone, PartialEq)]
pub struct Deck {
    /// The `title:` of the front matter, when it gives one.
    pub title: Option<String>,
    /// What parted the pages.
    pub cut: Cut,
    /// The pages, in order, none of only blank lines.
    pub pages: Vec<Page>,
}

/// What parted a deck's pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    /// Lines `---` with a blank line or the start before them: one such line makes every page.
    Rules,
    /// Headings `#` and `##`, in a file without such a line.
    Headings,
}

impl Cut {
    /// Its name in the answer: "rules" or "headings".
    pub fn name(self) -> &'static str {
        match self {
            Self::Rules => "rules",
            Self::Headings => "headings",
        }
    }
}

/// A page of a deck.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// The line of the file its first step starts on, counted from 1.
    pub line: usize,
    /// The words of its first heading, `#` to `######`, that has some, without the marks the canvas draws as style
    /// ([`plain`]), when it has one.
    pub heading: Option<String>,
    /// Its build steps, in order: the first shows with the page, each after it at a press of Next. Never empty.
    pub steps: Vec<Step>,
}

impl Page {
    /// How many builds it has: its steps after the first.
    pub fn builds(&self) -> usize {
        self.steps.len() - 1
    }
}

/// A build step of a page: what shows at one press of Next.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// The line of the file it starts on, counted from 1.
    pub line: usize,
    /// Its items' contents, in order: never empty.
    pub parts: Vec<Part>,
}

/// What an item of a step shows.
#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    /// Markdown: the step's lines, or those an image splits off, without blank lines at either end.
    Text(String),
    /// An image: its words, empty for none, and its path, read from the Markdown file's folder.
    Image {
        /// The image's words, `alt`: empty for none.
        alt: String,
        /// The path the command line reads it from.
        path: String,
    },
}

impl Deck {
    /// The deck of `text`, Markdown, whose images' relative paths are read from `base`, the Markdown file's folder, or
    /// as they are written when it is `None`, from stdin.
    ///
    /// A front matter block at the very start, a first line `---` whose next line reads as YAML, `key:`, up to the
    /// next line `---` or `...`, is skipped, and a `title:` line in it is the deck's title. When the rest has a line
    /// `---` (spaces after it allowed) outside a fenced code block, with a blank line or its start before it, those
    /// lines part the pages ([`Cut::Rules`]); a `---` right under a line of text stays in the page, drawn as a rule.
    /// Otherwise each heading `#` or `##` outside a fenced code block starts a page ([`Cut::Headings`]), and the text
    /// before the first heading is a page of its own. A line `. . .` outside a fenced code block ends a build step. A
    /// rule, a pause and an image count only on a line indented at most 3 spaces: one indented more is code. Fences
    /// are ``` and ~~~ of three or more, indented at most 3 spaces, closed by a run of the same character at least as
    /// long, with nothing after it but spaces; one never closed runs to the end. A step of only blank lines is
    /// dropped, and so is a page with no step left. A paragraph that is only an image, `![alt](path)`, with a path
    /// that holds no `://`, is an image part, and splits its step into the parts before it, itself and the parts after
    /// it; a heading right before or after its line ends the paragraph.
    pub fn read(text: &str, base: Option<&Path>) -> Self {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut lines: Vec<&str> = text
            .split('\n')
            .map(|line| line.strip_suffix('\r').unwrap_or(line))
            .collect();
        if lines.last() == Some(&"") {
            lines.pop();
        }
        let (start, title) = front_matter(&lines);
        let body = Body {
            fenced: fenced(&lines[start..]),
            lines: &lines[start..],
            first: start + 1,
            base,
        };
        let (cut, ranges) = body.pages();
        let pages = ranges
            .into_iter()
            .filter_map(|range| body.page(range))
            .collect();
        Self { title, cut, pages }
    }

    /// Whether the deck keeps within the limits of one board: some page, at most [`MOST_PAGES`], at most
    /// [`MOST_PAGE_BUILDS`] builds a page, [`MOST_BUILDS`] in all and [`MOST_BUILT_PAGES`] pages with builds, and at
    /// most [`MAX_BOARD_ITEMS`] items, the three controls counted. `from` names where it was read, for the messages.
    pub fn check(&self, from: &str) -> Result<(), Failure> {
        let too_many =
            |message: String, hint: &str| Err(Failure::new(Code::BadArguments, message, hint));
        if self.pages.is_empty() {
            return too_many(
                format!("{from} holds no page: every line of it is blank, or in its front matter"),
                "write the deck's pages in Markdown, parted by lines `---` with a blank line before each, or by \
                 headings `#` and `##`",
            );
        }
        if self.pages.len() > MOST_PAGES {
            return too_many(
                format!(
                    "the deck has {} pages, and a deck holds at most {MOST_PAGES}",
                    self.pages.len()
                ),
                "split it into decks of their own, each a board",
            );
        }
        if let Some((index, page)) = self
            .pages
            .iter()
            .enumerate()
            .find(|(_, page)| page.builds() > MOST_PAGE_BUILDS)
        {
            return too_many(
                format!(
                    "page {} (from line {}) has {} builds, and a page holds at most {MOST_PAGE_BUILDS}",
                    index + 1,
                    page.line,
                    page.builds()
                ),
                "take some of its `. . .` lines out, or split it into two pages",
            );
        }
        let builds: usize = self.pages.iter().map(Page::builds).sum();
        if builds > MOST_BUILDS {
            return too_many(
                format!("the deck has {builds} builds, and a deck holds at most {MOST_BUILDS}"),
                "take some `. . .` lines out: each build fades in and out, and a board eases at most 256 things",
            );
        }
        let built = self.pages.iter().filter(|page| page.builds() > 0).count();
        if built > MOST_BUILT_PAGES {
            return too_many(
                format!(
                    "{built} pages of the deck have builds, and at most {MOST_BUILT_PAGES} of a deck have them"
                ),
                "take the `. . .` lines out of some pages: Next and Back work out each page with builds, and one \
                 expression holds at most 256 nodes",
            );
        }
        let items = self.items();
        if items > MAX_BOARD_ITEMS {
            return too_many(
                format!(
                    "the deck makes {items} items, its images and its 3 controls counted, and a board holds at most \
                     {MAX_BOARD_ITEMS}"
                ),
                "split it into decks of their own, each a board",
            );
        }
        Ok(())
    }

    /// How many items the board of the deck has: one a part, and the three controls.
    pub fn items(&self) -> usize {
        3 + self
            .pages
            .iter()
            .flat_map(|page| &page.steps)
            .map(|step| step.parts.len())
            .sum::<usize>()
    }

    /// The board of the deck, titled `title` when it is given, its page of [`PAGE_SIZE`], and what the answer adds:
    /// `cut`, `size` and `pages`.
    #[cfg(test)]
    pub fn board(&self, title: Option<String>) -> (Value, Map<String, Value>) {
        self.board_at(title, PAGE_SIZE)
    }

    /// The board of the deck, titled `title` when it is given, and what the answer adds: `cut`, `size` and `pages`.
    /// Its pages node gives `size`, the size of its page in points, which the full view lays the page out at and
    /// scales to fit the window (canvas #52).
    pub fn board_at(&self, title: Option<String>, size: [u32; 2]) -> (Value, Map<String, Value>) {
        let builds: Vec<usize> = self.pages.iter().map(Page::builds).collect();
        let pages = self.pages.len();
        let end = place(pages - 1, builds[pages - 1]);
        let next = next(&builds);
        let back = back(&builds);

        let mut items = vec![
            json!({"id": BACK, "content": {"kind": "button", "label": "Back"},
                   "do": [{"set": {SLIDE: back}}], "live": {"enabled": {"gt": [slide(), 0]}}}),
            json!({"id": NEXT, "content": {"kind": "button", "label": "Next"},
                   "do": [{"set": {SLIDE: next}}], "live": {"enabled": {"lt": [slide(), end]}}}),
            json!({"id": COUNT, "content": {"kind": "markdown", "markdown": format!("1 / {pages}")},
                   "live": {"markdown": count(pages)}}),
        ];
        let mut page_nodes = Vec::with_capacity(pages);
        let mut transitions = vec![json!({"node": DECK, "property": "page", "secs": PAGE_SECS})];
        let mut answered = Vec::with_capacity(pages);
        for (index, page) in self.pages.iter().enumerate() {
            let mut step_nodes = Vec::with_capacity(page.steps.len());
            let mut ids = Vec::new();
            for (number, step) in page.steps.iter().enumerate() {
                let node = format!("p{index}-{number}");
                let mut held = Vec::with_capacity(step.parts.len());
                for (at, part) in step.parts.iter().enumerate() {
                    let item = if at == 0 {
                        node.clone()
                    } else {
                        format!("{node}-{}", at + 1)
                    };
                    let content = match part {
                        Part::Text(markdown) => json!({"kind": "markdown", "markdown": markdown}),
                        Part::Image { alt, path } if alt.is_empty() => {
                            json!({"kind": "image", "file": path})
                        }
                        Part::Image { alt, path } => {
                            json!({"kind": "image", "file": path, "alt": alt})
                        }
                    };
                    items.push(json!({"id": item, "content": content}));
                    held.push(json!({"item": item}));
                    ids.push(item);
                }
                let mut step_node = json!({"column": held, "id": node});
                if number > 0 {
                    step_node["live"] = json!({"shown": {"ge": [slide(), place(index, number)]}});
                    transitions
                        .push(json!({"node": node, "property": "shown", "secs": BUILD_SECS}));
                }
                step_nodes.push(step_node);
            }
            page_nodes.push(json!({"column": step_nodes, "id": format!("p{index}")}));
            answered.push(json!({"heading": page.heading, "builds": page.builds(), "items": ids}));
        }

        let set = |to: &Value| json!([{"set": {SLIDE: to}}]);
        let mut keys = Map::new();
        for key in NEXT_KEYS {
            keys.insert(key.to_owned(), set(&next));
        }
        for key in BACK_KEYS {
            keys.insert(key.to_owned(), set(&back));
        }
        keys.insert("Home".to_owned(), set(&json!(0)));
        keys.insert("End".to_owned(), set(&end));

        let mut document = Map::new();
        if let Some(title) = title {
            document.insert("title".to_owned(), json!(title));
        }
        document.insert("items".to_owned(), Value::Array(items));
        // The buttons take a sixth of the row each, together at its left whatever a page's height and the window's
        // width, and the count the rest.
        document.insert(
            "layout".to_owned(),
            json!({"column": [
                {"row": [{"item": BACK}, {"item": NEXT}, {"item": COUNT, "weight": 4}]},
                {"pages": page_nodes, "page": SLIDE, "id": DECK, "size": size}
            ]}),
        );
        document.insert("state".to_owned(), json!({SLIDE: 0}));
        document.insert("keys".to_owned(), Value::Object(keys));
        document.insert("transitions".to_owned(), Value::Array(transitions));
        (
            Value::Object(document),
            Map::from_iter([
                ("cut".to_owned(), json!(self.cut.name())),
                ("size".to_owned(), json!(size)),
                ("pages".to_owned(), Value::Array(answered)),
            ]),
        )
    }
}

/// The expression of the value [`SLIDE`].
fn slide() -> Value {
    json!({"value": SLIDE})
}

/// The value of [`SLIDE`] at build `build` of page `page`, both from 0, as JSON: a whole number without a decimal
/// point.
fn place(page: usize, build: usize) -> Value {
    if build == 0 {
        json!(page)
    } else {
        json!(page as f64 + build as f64 * BUILD)
    }
}

/// `terms` joined by `operator`, `or` or `add`, which take two or more: one term stands alone, and none is `None`.
fn joined(operator: &str, mut terms: Vec<Value>) -> Option<Value> {
    match terms.len() {
        0 => None,
        1 => terms.pop(),
        _ => Some(json!({operator: terms})),
    }
}

/// The whole part of [`SLIDE`]: the page that shows, for a value from 0.
fn whole() -> Value {
    json!({"sub": [slide(), {"mod": [slide(), 1]}]})
}

/// What Next sets [`SLIDE`] to, on a deck whose pages have `builds`, in order: 0 from a value below 0; the next build
/// while the page has one left, `i <= slide < i + b/64` for some page `i` of `b` builds; else the next page at its
/// start while the page is not the last; else the value as it is, on the last page fully built or past it.
pub fn next(builds: &[usize]) -> Value {
    let last = builds.len() - 1;
    let left: Vec<Value> = builds
        .iter()
        .enumerate()
        .filter(|(_, builds)| **builds > 0)
        .map(|(page, builds)| {
            json!({"and": [{"ge": [slide(), page]}, {"lt": [slide(), place(page, *builds)]}]})
        })
        .collect();
    let mut on = json!({"choose": [{"lt": [slide(), last]}, {"add": [whole(), 1]}, slide()]});
    if let Some(left) = joined("or", left) {
        on = json!({"choose": [left, {"add": [slide(), BUILD]}, on]});
    }
    json!({"choose": [{"lt": [slide(), 0]}, 0, on]})
}

/// What Back sets [`SLIDE`] to, on a deck whose pages have `builds`, in order: the last page fully built from a value
/// past it; the value as it is from 0 or below; a value with a fraction, less [`BUILD`], which hides the last build
/// shown, or down to the 64th below it when it is no 64th, as an agent may set it, so that Back reaches the page's
/// start again; and a whole number from 1, the page before it, fully built, by one term for each page with builds
/// that has a page after it. A 64th past a page's builds takes a press of its own, as after an edit took builds away.
pub fn back(builds: &[usize]) -> Value {
    let last = builds.len() - 1;
    let end = place(last, builds[last]);
    let before: Vec<Value> = builds[..last]
        .iter()
        .enumerate()
        .filter(|(_, builds)| **builds > 0)
        .map(|(page, builds)| {
            json!({"choose": [{"eq": [slide(), page + 1]}, *builds as f64 * BUILD, 0]})
        })
        .collect();
    let mut page_before = vec![json!({"sub": [slide(), 1]})];
    page_before.extend(before);
    let page_before = joined("add", page_before).unwrap_or_else(|| json!(0));
    let off = json!({"mod": [slide(), BUILD]});
    let fraction = json!({"choose": [
        {"gt": [off, 0]}, {"sub": [slide(), off]}, {"sub": [slide(), BUILD]}
    ]});
    json!({"choose": [{"gt": [slide(), end]}, end, {"choose": [{"le": [slide(), 0]}, slide(), {"choose": [
        {"gt": [{"mod": [slide(), 1]}, 0]}, fraction, page_before
    ]}]}]})
}

/// The words of the count, as "3 / 10" on a deck of `pages`: the page that shows, from 1, 1 for a value below 1 and
/// the last for one past it.
fn count(pages: usize) -> Value {
    let page = json!({"choose": [{"lt": [slide(), 1]}, 1, {"choose": [
        {"lt": [slide(), pages - 1]}, {"add": [whole(), 1]}, pages
    ]}]});
    json!({"format": [format!("{{}} / {pages}"), page]})
}

/// The front matter of a file of `lines`: where the rest starts, and the `title:` it gives. A front matter is a first
/// line `---` whose next line reads as YAML, a key of letters, digits, `_` and `-` then `:`, up to the next line
/// `---` or `...`; a file without one starts at its first line, where a `---` is a rule that parts the pages.
fn front_matter(lines: &[&str]) -> (usize, Option<String>) {
    if lines.first().map(|line| line.trim_end()) != Some("---")
        || !lines.get(1).is_some_and(|line| yaml_key(line))
    {
        return (0, None);
    }
    let Some(end) = lines[1..]
        .iter()
        .position(|line| matches!(line.trim_end(), "---" | "..."))
        .map(|at| at + 1)
    else {
        return (0, None);
    };
    let title = lines[1..end]
        .iter()
        .find_map(|line| line.strip_prefix("title:"))
        .map(|title| unquoted(title.trim()).to_owned())
        .filter(|title| !title.is_empty());
    (end + 1, title)
}

/// Whether `line` starts as a line of YAML does: a key of letters, digits, `_` and `-`, then `:`.
fn yaml_key(line: &str) -> bool {
    let key = line.trim_start_matches(|character: char| {
        character.is_alphanumeric() || matches!(character, '_' | '-')
    });
    key.len() < line.len() && key.starts_with(':')
}

/// `words` without the quotes round them, `"` or `'`, when it has them.
fn unquoted(words: &str) -> &str {
    for quote in ['"', '\''] {
        if words.len() >= 2
            && let Some(inside) = words
                .strip_prefix(quote)
                .and_then(|rest| rest.strip_suffix(quote))
        {
            return inside;
        }
    }
    words
}

/// `line` without the spaces that indent it, when they are at most 3; `None` for a line indented by 4 or more, which
/// Markdown reads as code.
fn unindented(line: &str) -> Option<&str> {
    let rest = line.trim_start_matches(' ');
    (line.len() - rest.len() <= 3).then_some(rest)
}

/// The fence `line` opens, its character and its length: a run of three or more ``` ` ``` or `~`, indented at most 3
/// spaces; a run of backticks has none after it on the line.
fn fence_of(line: &str) -> Option<(char, usize)> {
    let rest = unindented(line)?;
    let mark = rest
        .chars()
        .next()
        .filter(|mark| matches!(mark, '`' | '~'))?;
    let length = rest
        .chars()
        .take_while(|character| *character == mark)
        .count();
    (length >= 3 && !(mark == '`' && rest[length..].contains('`'))).then_some((mark, length))
}

/// Whether `line` closes the fence `(mark, length)`: a run of `mark` at least as long, indented at most 3 spaces, with
/// nothing after it but spaces.
fn closes(line: &str, (mark, length): (char, usize)) -> bool {
    unindented(line).is_some_and(|rest| {
        let run = rest
            .chars()
            .take_while(|character| *character == mark)
            .count();
        run >= length && rest[run..].trim().is_empty()
    })
}

/// For each of `lines`, whether it is in a fenced code block: a fence's own lines, and those between them.
fn fenced(lines: &[&str]) -> Vec<bool> {
    let mut open = None;
    lines
        .iter()
        .map(|line| match open {
            Some(fence) => {
                if closes(line, fence) {
                    open = None;
                }
                true
            }
            None => {
                open = fence_of(line);
                open.is_some()
            }
        })
        .collect()
}

/// The level and the words of the heading `line` is, `#` to `######` and a space or the line's end after it, without
/// a closing run of `#`.
fn heading(line: &str) -> Option<(usize, String)> {
    let rest = unindented(line)?;
    let level = rest
        .chars()
        .take_while(|character| *character == '#')
        .count();
    let after = &rest[level..];
    if !(1..=6).contains(&level) || !(after.is_empty() || after.starts_with([' ', '\t'])) {
        return None;
    }
    let words = after.trim();
    let open = words.trim_end_matches('#');
    let words = if open.is_empty() {
        ""
    } else if open.ends_with([' ', '\t']) {
        open.trim_end()
    } else {
        words
    };
    Some((level, words.to_owned()))
}

/// `words`, a heading's, without the marks the canvas draws as style, as its Markdown reads a line: a code span's
/// backticks, a `**` or `*` that opens or closes emphasis, a link `[words](target)` or an image `![words](target)`
/// as its words, and a `\` before a mark; underscores stay, as in snake_case names, and so does a mark the canvas
/// shows as written. Without spaces at either end.
fn plain(words: &str) -> String {
    let chars: Vec<char> = words.chars().collect();
    let mut out = String::with_capacity(words.len());
    unstyled(&chars, &mut out);
    out.trim().to_owned()
}

/// Adds `chars` to `out` without the marks [`plain`] drops, in one pass, as the canvas reads a line: where each
/// mark's partner stands is found once ([`Partners`]), so that no mark sends a search to the end of the line.
fn unstyled(chars: &[char], out: &mut String) {
    // The last places where `*` and `**` can close: after a character that is not a space.
    let mut last_close = [None; 2];
    for at in 1..chars.len() {
        if chars[at] == '*' && !chars[at - 1].is_whitespace() {
            last_close[0] = Some(at);
            if chars.get(at + 1) == Some(&'*') {
                last_close[1] = Some(at);
            }
        }
    }
    let mut partners = Partners::of(chars);
    let (mut strong, mut emphasis) = (false, false);
    let mut at = 0;
    while at < chars.len() {
        let mark = chars[at];
        let after = chars.get(at + 1).copied();
        if mark == '\\' && after.is_some_and(|after| after.is_ascii_punctuation()) {
            out.extend(after);
            at += 2;
            continue;
        }
        if mark == '`'
            && let Some(end) = partners.next(at + 1, '`')
        {
            out.extend(&chars[at + 1..end]);
            at = end + 1;
            continue;
        }
        let open = if mark == '!' { at + 1 } else { at };
        if chars.get(open) == Some(&'[')
            && let Some(close) = partners.next(open + 1, ']')
            && chars.get(close + 1) == Some(&'(')
            && let Some(end) = partners.next(close + 2, ')')
        {
            unstyled(&chars[open + 1..close], out);
            at = end + 1;
            continue;
        }
        if mark == '*' {
            let double = after == Some('*');
            let width = if double { 2 } else { 1 };
            let opened = if double { strong } else { emphasis };
            let can_open = !opened
                && chars
                    .get(at + width)
                    .is_some_and(|after| !after.is_whitespace())
                && last_close[usize::from(double)].is_some_and(|last| last > at + width);
            let can_close = opened && at > 0 && !chars[at - 1].is_whitespace();
            if can_open || can_close {
                if double {
                    strong = !strong;
                } else {
                    emphasis = !emphasis;
                }
                at += width;
                continue;
            }
        }
        out.push(mark);
        at += 1;
    }
}

/// Where the next backtick, `]` and `)` of a line stand, each found by one search that the next ask reuses while it
/// still lies ahead, so that the asks of one pass over the line, from places that only move on, read it once.
struct Partners<'a> {
    /// The line.
    chars: &'a [char],
    /// For a backtick, `]` and `)`, in turn: the place the last search started from, and what it found.
    found: [Option<(usize, Option<usize>)>; 3],
}

impl<'a> Partners<'a> {
    /// No search made yet in `chars`.
    fn of(chars: &'a [char]) -> Self {
        Self {
            chars,
            found: [None; 3],
        }
    }

    /// Where the next `mark`, a backtick, `]` or `)`, stands from `from` on.
    fn next(&mut self, from: usize, mark: char) -> Option<usize> {
        let slot = match mark {
            '`' => 0,
            ']' => 1,
            _ => 2,
        };
        if let Some((started, found)) = self.found[slot]
            && started <= from
            && found.is_none_or(|at| at >= from)
        {
            return found;
        }
        let found = self
            .chars
            .get(from..)
            .and_then(|rest| rest.iter().position(|character| *character == mark))
            .map(|at| at + from);
        self.found[slot] = Some((from, found));
        found
    }
}

/// Whether `line` parts two pages, `---` indented at most 3 spaces, with spaces after it allowed; whether it does
/// depends on the line before.
fn is_rule(line: &str) -> bool {
    unindented(line).is_some_and(|rest| rest.trim_end() == "---")
}

/// Whether `line` ends a build step: `. . .`, pandoc's pause, indented at most 3 spaces.
fn is_pause(line: &str) -> bool {
    unindented(line).is_some_and(|rest| rest.trim_end() == ". . .")
}

/// Whether `line` is blank.
fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

/// The words and the path of the image `line` is, `![alt](path)` alone on its line, indented at most 3 spaces, its
/// path optionally in `<>` and followed by a title in quotes or parentheses.
fn image(line: &str) -> Option<(String, String)> {
    let inner = unindented(line)?
        .trim_end()
        .strip_prefix("![")?
        .strip_suffix(')')?;
    let (alt, destination) = inner.split_once("](")?;
    if alt.contains(['[', ']']) {
        return None;
    }
    let destination = destination.trim();
    let (path, rest) = match destination.strip_prefix('<') {
        Some(inside) => inside.split_once('>')?,
        None => destination
            .split_once(char::is_whitespace)
            .unwrap_or((destination, "")),
    };
    let rest = rest.trim();
    let titled = rest.is_empty()
        || [('"', '"'), ('\'', '\''), ('(', ')')]
            .iter()
            .any(|(open, close)| {
                rest.len() >= 2 && rest.starts_with(*open) && rest.ends_with(*close)
            });
    (titled && !path.is_empty() && !path.contains(['<', '>']))
        .then(|| (alt.to_owned(), path.to_owned()))
}

/// The lines of a deck after its front matter, as [`Deck::read`] cuts them.
struct Body<'a> {
    /// The lines.
    lines: &'a [&'a str],
    /// For each line, whether it is in a fenced code block.
    fenced: Vec<bool>,
    /// The number of the file's line the first one is, counted from 1.
    first: usize,
    /// The folder an image's relative path is read from: the Markdown file's, or none for stdin.
    base: Option<&'a Path>,
}

impl Body<'_> {
    /// What parts the pages, and the lines of each page, as ranges of [`Body::lines`]: the lines `---` that a blank
    /// line or the start comes before, outside fenced code blocks, which are no page's; or when there are none, each
    /// heading `#` or `##` outside a fenced code block, which starts a page, the lines before the first a page of
    /// their own.
    fn pages(&self) -> (Cut, Vec<std::ops::Range<usize>>) {
        let free = |at: usize| !self.fenced[at];
        let rules: Vec<usize> = (0..self.lines.len())
            .filter(|&at| {
                free(at) && is_rule(self.lines[at]) && (at == 0 || is_blank(self.lines[at - 1]))
            })
            .collect();
        if !rules.is_empty() {
            let mut pages = Vec::with_capacity(rules.len() + 1);
            let mut from = 0;
            for rule in rules {
                pages.push(from..rule);
                from = rule + 1;
            }
            pages.push(from..self.lines.len());
            return (Cut::Rules, pages);
        }
        let mut starts: Vec<usize> = (0..self.lines.len())
            .filter(|&at| free(at) && heading(self.lines[at]).is_some_and(|(level, _)| level <= 2))
            .collect();
        if starts.first() != Some(&0) {
            starts.insert(0, 0);
        }
        let pages = starts
            .iter()
            .enumerate()
            .map(|(index, from)| *from..starts.get(index + 1).copied().unwrap_or(self.lines.len()))
            .collect();
        (Cut::Headings, pages)
    }

    /// The page of the lines `range`: its steps parted by the lines `. . .` outside fenced code blocks, those of only
    /// blank lines dropped, and its heading, the words of its first heading that has some, as [`plain`] gives them;
    /// `None` when no step is left.
    fn page(&self, range: std::ops::Range<usize>) -> Option<Page> {
        let mut steps = Vec::new();
        let mut from = range.start;
        for at in range.clone() {
            if !self.fenced[at] && is_pause(self.lines[at]) {
                steps.extend(self.step(from..at));
                from = at + 1;
            }
        }
        steps.extend(self.step(from..range.end));
        let heading = range.filter(|&at| !self.fenced[at]).find_map(|at| {
            let (_, words) = heading(self.lines[at])?;
            Some(plain(&words)).filter(|words| !words.trim().is_empty())
        });
        Some(Page {
            line: steps.first()?.line,
            heading,
            steps,
        })
    }

    /// The step of the lines `range`: a Markdown part of its lines, split by each paragraph that is only an image,
    /// whose path holds no `://`, into the parts before it, the image and the parts after it; `None` for a step of
    /// only blank lines. A heading right before or after an image's line ends the paragraph, as CommonMark has it.
    fn step(&self, range: std::ops::Range<usize>) -> Option<Step> {
        let line = range.clone().find(|&at| !is_blank(self.lines[at]))? + self.first;
        let mut parts = Vec::new();
        let mut text_from = range.start;
        for at in range.clone() {
            if self.fenced[at] {
                continue;
            }
            let parts_at = |other: usize| {
                is_blank(self.lines[other])
                    || (!self.fenced[other] && heading(self.lines[other]).is_some())
            };
            let alone = (at == range.start || parts_at(at - 1))
                && (at + 1 == range.end || parts_at(at + 1));
            let Some((alt, path)) = image(self.lines[at]).filter(|_| alone) else {
                continue;
            };
            if path.contains("://") {
                continue;
            }
            parts.extend(self.text(text_from..at));
            let path = match self.base {
                Some(base) => base.join(&path).to_string_lossy().into_owned(),
                None => path,
            };
            parts.push(Part::Image { alt, path });
            text_from = at + 1;
        }
        parts.extend(self.text(text_from..range.end));
        Some(Step { line, parts })
    }

    /// The Markdown of the lines `range`, without the blank lines at either end; `None` when every one is blank.
    fn text(&self, range: std::ops::Range<usize>) -> Option<Part> {
        let lines = &self.lines[range];
        let first = lines.iter().position(|line| !is_blank(line))?;
        let last = lines.iter().rposition(|line| !is_blank(line))?;
        Some(Part::Text(lines[first..=last].join("\n")))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use symbios_canvas_protocol::{
        Expression, MAX_BOARD_EXPRESSION_NODES, MAX_EXPRESSION_DEPTH, MAX_EXPRESSION_NODES,
        MAX_LAYOUT_NODES, StateValue,
    };

    use super::*;
    use crate::client::tests::TestDir;
    use crate::document;

    /// `line` read as `canvas slides` reads its words.
    fn words(line: &[&str]) -> Words {
        let line: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
        Words::read(&TAKES, &line).unwrap()
    }

    /// The deck of `text`, read from stdin.
    fn deck(text: &str) -> Deck {
        Deck::read(text, None)
    }

    /// Each page of `deck` as the Markdown of its steps, an image as `[image <alt> <path>]`.
    fn shown(deck: &Deck) -> Vec<Vec<Vec<String>>> {
        deck.pages
            .iter()
            .map(|page| {
                page.steps
                    .iter()
                    .map(|step| {
                        step.parts
                            .iter()
                            .map(|part| match part {
                                Part::Text(text) => text.clone(),
                                Part::Image { alt, path } => format!("[image {alt} {path}]"),
                            })
                            .collect()
                    })
                    .collect()
            })
            .collect()
    }

    /// One page of one step of one Markdown part, for [`shown`].
    fn one(text: &str) -> Vec<Vec<String>> {
        vec![vec![text.to_owned()]]
    }

    #[test]
    fn a_front_matter_is_skipped_and_titles_the_deck_and_rules_with_a_blank_line_before_part_the_pages()
     {
        let read = deck(
            "---\ntitle: \"The plan\"\nauthor: me\n---\n# One\n\nFirst.\n\n---\n\n\
             ## Two\nA line\n---\n\nStill two.\n\n---   \nThree\n",
        );

        assert_eq!(read.title.as_deref(), Some("The plan"));
        assert_eq!(read.cut, Cut::Rules);
        assert_eq!(
            shown(&read),
            [
                one("# One\n\nFirst."),
                // A `---` right under a line of text stays in the page, drawn as a rule.
                one("## Two\nA line\n---\n\nStill two."),
                one("Three"),
            ]
        );
        assert_eq!(
            read.pages.iter().map(|page| page.line).collect::<Vec<_>>(),
            [5, 11, 18]
        );
        assert_eq!(read.pages[0].heading.as_deref(), Some("One"));
        assert_eq!(read.pages[2].heading, None);
        // A front matter with no end is no front matter: its first line parts the pages, as the file's start comes
        // before it.
        let open = deck("---\ntitle: x\n# Not a front matter\n");
        assert_eq!(open.title, None);
        assert_eq!(shown(&open), [one("title: x\n# Not a front matter")]);
        // ... ends one as well, and a quote of one kind stays.
        let dots = deck("---\ntitle: 'It''s'\n...\nBody");
        assert_eq!(dots.title.as_deref(), Some("It''s"));
        assert_eq!(shown(&dots), [one("Body")]);
    }

    #[test]
    fn an_opening_rule_is_a_front_matter_only_when_yaml_follows_it_and_else_a_page_break() {
        // A blank line after the opening `---`: a page break, and the empty page before it is dropped.
        let broken = deck("---\n\n# Intro\n\nHello\n\n---\n\n# Two\n");
        assert_eq!(broken.title, None);
        assert_eq!(broken.cut, Cut::Rules);
        assert_eq!(shown(&broken), [one("# Intro\n\nHello"), one("# Two")]);
        assert_eq!(broken.pages[0].heading.as_deref(), Some("Intro"));
        // A line that does not read as YAML: no front matter either, and the closing `---` under it stays as a rule.
        let prose = deck("---\nnot yaml\n---\n");
        assert_eq!(prose.title, None);
        assert_eq!(shown(&prose), [one("not yaml\n---")]);
        // Keys of letters, digits, `_` and `-` read as YAML, and a title among them still titles the deck.
        let front = deck("---\nmarp: true\nsub-title_2: x\ntitle: The talk\n---\n\n# One\n");
        assert_eq!(front.title.as_deref(), Some("The talk"));
        assert_eq!(shown(&front), [one("# One")]);
        for not_a_key in ["---\n: x\n---\nBody\n", "---\nno key: x\n---\nBody\n"] {
            assert_eq!(deck(not_a_key).title, None, "{not_a_key:?}");
        }
    }

    #[test]
    fn without_a_rule_the_headings_one_and_two_start_the_pages_and_three_does_not() {
        let read = deck(
            "Before the first heading.\n# One\nText\n### Three is no page\n## Two ##\n#Not a heading\n####### seven\n",
        );
        assert_eq!(read.cut, Cut::Headings);

        assert_eq!(
            shown(&read),
            [
                one("Before the first heading."),
                one("# One\nText\n### Three is no page"),
                one("## Two ##\n#Not a heading\n####### seven"),
            ]
        );
        assert_eq!(
            read.pages
                .iter()
                .map(|page| page.heading.clone())
                .collect::<Vec<_>>(),
            [None, Some("One".to_owned()), Some("Two".to_owned())]
        );
        // A heading at the very start makes no page before it.
        assert_eq!(shown(&deck("# A\n## B\n")), [one("# A"), one("## B")]);
    }

    #[test]
    fn fences_of_backticks_and_tildes_hold_rules_headings_and_pauses_as_code() {
        let read = deck(
            "# One\n\n```md\n---\n# Not a page\n. . .\n```\n\n~~~\n```\n\n---\n## Nor this\n~~~~\n. . .\nAfter\n",
        );

        assert_eq!(
            shown(&read),
            [vec![
                vec![
                    "# One\n\n```md\n---\n# Not a page\n. . .\n```\n\n~~~\n```\n\n---\n## Nor this\n~~~~".to_owned()
                ],
                vec!["After".to_owned()]
            ]]
        );
        // A fence of backticks with a backtick after it on the line opens none, and a fence never closed runs to the
        // end.
        let open = deck("# A\n``` x`y\n# B\n````\n# C\n```\n# D\n");
        assert_eq!(
            shown(&open),
            [one("# A\n``` x`y"), one("# B\n````\n# C\n```\n# D")]
        );
    }

    #[test]
    fn pauses_part_the_builds_and_blank_pages_and_empty_steps_are_dropped() {
        let read = deck(
            "\n\n---\n\n\n---\n. . .\n\nOne\n. . .\n. . .\n\nTwo\n\n. . .\n   \n---\nThree\n. . .\n",
        );

        assert_eq!(
            shown(&read),
            [
                vec![vec!["One".to_owned()], vec!["Two".to_owned()]],
                one("Three")
            ]
        );
        assert_eq!(read.pages[0].builds(), 1);
        assert_eq!(read.pages[0].steps[1].line, 13);
        assert_eq!(read.pages[1].builds(), 0);
        let empty = deck("---\ntitle: Nothing\n---\n\n---\n. . .\n");
        assert!(empty.pages.is_empty());
        let refused = empty.check("deck.md").unwrap_err();
        assert_eq!(refused.code, Code::BadArguments);
        assert!(
            refused.message.starts_with("deck.md holds no page"),
            "{}",
            refused.message
        );
    }

    #[test]
    fn an_image_alone_in_its_paragraph_is_an_item_of_its_own_read_from_the_markdown_files_folder() {
        let text = "# Look\n![the plot](plot.png)\n\nWords\n\n![](<my pic.jpg> \"title\")\n\n\
                    ![inline](a.png) and more\n\n![far](https://example.org/a.png)\n\n![abs](/tmp/x.png)\n\
                    . . .\n![](last.png)\n";
        let from_file = Deck::read(text, Some(Path::new("talks/deck.md").parent().unwrap()));
        let from_stdin = deck(text);

        assert_eq!(
            shown(&from_file),
            [vec![
                vec![
                    "# Look".to_owned(),
                    "[image the plot talks/plot.png]".to_owned(),
                    "Words".to_owned(),
                    "[image  talks/my pic.jpg]".to_owned(),
                    // An image with more on its line, and one with a path of `://`, stay Markdown.
                    "![inline](a.png) and more\n\n![far](https://example.org/a.png)".to_owned(),
                    "[image abs /tmp/x.png]".to_owned(),
                ],
                vec!["[image  talks/last.png]".to_owned()],
            ]]
        );
        assert_eq!(
            shown(&from_stdin)[0][0][1],
            "[image the plot plot.png]",
            "from stdin, a path as it is written, from the current folder"
        );
        // A deck file in the current folder: the path as written.
        let here = Deck::read("![](a.png)", Some(Path::new("deck.md").parent().unwrap()));
        assert_eq!(shown(&here), [one("[image  a.png]")]);
        // A heading right after an image's line ends its paragraph, as CommonMark has it.
        assert_eq!(
            shown(&deck("![](a.png)\n### Next\nWords\n")),
            [vec![vec![
                "[image  a.png]".to_owned(),
                "### Next\nWords".to_owned()
            ]]]
        );
        assert_eq!(
            shown(&deck("Intro\n\n---\n\n![](a.png)\n# Next\n")),
            [
                one("Intro"),
                vec![vec!["[image  a.png]".to_owned(), "# Next".to_owned()]]
            ]
        );
    }

    #[test]
    fn a_line_indented_four_spaces_is_code_and_no_rule_pause_or_image_and_three_spaces_still_are() {
        // Indented code keeps an image, a rule and a pause as its text.
        let code = deck("Write one so:\n\n    ![x](pic.png)\n\n    ---\n\n    . . .\n\nAfter\n");
        assert_eq!(code.cut, Cut::Headings);
        assert_eq!(
            shown(&code),
            [one(
                "Write one so:\n\n    ![x](pic.png)\n\n    ---\n\n    . . .\n\nAfter"
            )]
        );
        // So does a tab, which indents as four.
        assert_eq!(
            shown(&deck("One\n\n\t. . .\n\n\t---\n")),
            [one("One\n\n\t. . .\n\n\t---")]
        );
        // Three spaces are no code: each is a rule, a pause and an image.
        let three = deck("One\n\n   . . .\n\nTwo\n\n   ---\n\n   ![](a.png)\n");
        assert_eq!(three.cut, Cut::Rules);
        assert_eq!(
            shown(&three),
            [
                vec![vec!["One".to_owned()], vec!["Two".to_owned()]],
                one("[image  a.png]")
            ]
        );
    }

    #[test]
    fn the_board_names_its_pages_steps_and_items_and_the_answer_lists_them() {
        let read = deck("# Intro\nHello\n. . .\nMore\n\n![](a.png)\n\nAfter\n\n---\n\n## Second\n");
        let (document, adds) = read.board(Some("Talk".to_owned()));

        assert_eq!(document["title"], "Talk");
        assert_eq!(
            document["layout"]["column"][0],
            json!({"row": [{"item": "back"}, {"item": "next"}, {"item": "count", "weight": 4}]})
        );
        let deck_node = &document["layout"]["column"][1];
        assert_eq!(deck_node["id"], DECK);
        assert_eq!(deck_node["page"], SLIDE);
        assert_eq!(deck_node["size"], json!([1280, 720]), "the owner's size");
        assert_eq!(
            deck_node["pages"][0],
            json!({"id": "p0", "column": [
                {"id": "p0-0", "column": [{"item": "p0-0"}]},
                {"id": "p0-1", "column": [{"item": "p0-1"}, {"item": "p0-1-2"}, {"item": "p0-1-3"}],
                 "live": {"shown": {"ge": [{"value": "slide"}, BUILD]}}}
            ]})
        );
        assert_eq!(
            deck_node["pages"][1],
            json!({"id": "p1", "column": [{"id": "p1-0", "column": [{"item": "p1-0"}]}]})
        );
        let ids: Vec<&str> = document["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            ids,
            [
                "back", "next", "count", "p0-0", "p0-1", "p0-1-2", "p0-1-3", "p1-0"
            ]
        );
        assert_eq!(
            document["items"][5]["content"],
            json!({"kind": "image", "file": "a.png"})
        );
        assert_eq!(document["state"], json!({"slide": 0}));
        assert_eq!(
            document["transitions"],
            json!([
                {"node": "deck", "property": "page", "secs": 0.35},
                {"node": "p0-1", "property": "shown", "secs": 0.25}
            ])
        );
        let keys: Vec<&String> = document["keys"].as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            [
                "ArrowLeft",
                "ArrowRight",
                "End",
                "Home",
                "PageDown",
                "PageUp",
                "Space"
            ]
        );
        assert_eq!(document["keys"]["End"], json!([{"set": {"slide": 1}}]));
        assert_eq!(
            Value::Object(adds),
            json!({"cut": "rules", "size": [1280, 720], "pages": [
                {"heading": "Intro", "builds": 1, "items": ["p0-0", "p0-1", "p0-1-2", "p0-1-3"]},
                {"heading": "Second", "builds": 0, "items": ["p1-0"]}
            ]})
        );
        // Without a title, the document gives none, and the board takes its id.
        assert!(read.board(None).0.get("title").is_none());
    }

    #[test]
    fn the_title_is_the_words_else_the_front_matters_else_the_first_headings_else_none() {
        let dir = TestDir::new("slides-title");
        let file = |name: &str, text: &str| {
            let path = dir.join(name);
            std::fs::write(&path, text).unwrap();
            path.to_string_lossy().into_owned()
        };
        let front = file(
            "front.md",
            "---\ntitle: From the front\n---\nText\n\n# Heading\n",
        );
        let headed = file("headed.md", "Text\n\n## The heading `x` ##\n");
        // An empty heading gives no title: the next heading with words does.
        let empty = file(
            "empty.md",
            "#\n\nText\n\n# \n\n## **Bold**, *it* and [a link](x.md) of snake_case\n",
        );
        let only_empty = file("only-empty.md", "#\n\nText\n");
        let bare = file("bare.md", "Text alone\n");
        let title =
            |line: &[&str]| write(&words(line), &Env::default()).unwrap().document["title"].clone();

        assert_eq!(title(&["d", "--file", &front, "--title", "Given"]), "Given");
        assert_eq!(title(&["d", "--file", &front]), "From the front");
        // The marks the canvas draws as style are no words.
        assert_eq!(title(&["d", "--file", &headed]), "The heading x");
        assert_eq!(
            title(&["d", "--file", &empty]),
            "Bold, it and a link of snake_case"
        );
        assert_eq!(title(&["d", "--file", &bare]), Value::Null);
        assert_eq!(title(&["d", "--file", &only_empty]), Value::Null);
        let pages = write(&words(&["d", "--file", &empty]), &Env::default())
            .unwrap()
            .adds["pages"]
            .clone();
        assert_eq!(
            pages
                .as_array()
                .unwrap()
                .iter()
                .map(|page| page["heading"].clone())
                .collect::<Vec<_>>(),
            [
                Value::Null,
                Value::Null,
                json!("Bold, it and a link of snake_case")
            ]
        );
        let long = "x".repeat(MAX_LABEL_BYTES + 1);
        let refused = write(
            &words(&["d", "--file", &bare, "--title", &long]),
            &Env::default(),
        )
        .unwrap_err();
        assert_eq!(refused.code, Code::BadArguments);
    }

    #[test]
    fn the_page_is_1280_by_720_points_unless_size_gives_another_within_its_bounds() {
        let input = || Env::default().with_input(b"# One\n\n---\n\n# Two\n".to_vec());
        let written = |line: &[&str]| write(&words(line), &input());
        let plain = written(&["d", "--stdin"]).unwrap();
        assert_eq!(
            plain.document["layout"]["column"][1]["size"],
            json!([1280, 720])
        );
        assert_eq!(plain.adds["size"], json!([1280, 720]));

        for (given, size) in [("1024x768", [1024, 768]), ("320x3840", [320, 3840])] {
            let sized = written(&["d", "--stdin", "--size", given]).unwrap();
            assert_eq!(
                sized.document["layout"]["column"][1]["size"],
                json!(size),
                "{given}"
            );
            assert_eq!(sized.adds["size"], json!(size), "{given}");
        }
        for wrong in [
            "319x720",
            "1280x3841",
            "1280",
            "1280x",
            "x720",
            "+1280x720",
            "1280.5x720",
            "1280X720",
        ] {
            let refused = written(&["d", "--stdin", "--size", wrong]).unwrap_err();
            assert_eq!(refused.code, Code::BadArguments, "{wrong}");
            assert!(
                refused.message.contains("from 320 to 3840") && refused.message.contains(wrong),
                "{wrong}: {}",
                refused.message
            );
        }
        // The size the canvas checks a page's against.
        let side = |sides: u32| f64::from(sides);
        assert!(side(LEAST_PAGE_SIDE) >= symbios_canvas_protocol::Node::LEAST_PAGE_POINTS);
        assert!(side(MOST_PAGE_SIDE) <= symbios_canvas_protocol::Node::MOST_PAGE_POINTS);
    }

    #[test]
    fn the_deck_comes_from_a_file_or_stdin_and_not_both_or_neither() {
        let dir = TestDir::new("slides-source");
        let path = dir.join("deck.md");
        let text = "# One\n---\n";
        std::fs::write(&path, "# One\n\n---\n\n# Two\n").unwrap();
        let path = path.to_string_lossy().into_owned();

        let from_file = write(&words(&["d", "--file", &path]), &Env::default()).unwrap();
        let from_stdin = write(
            &words(&["d", "--stdin"]),
            &Env::default().with_input(text.as_bytes().to_vec()),
        )
        .unwrap();
        assert_eq!(from_file.adds["pages"].as_array().unwrap().len(), 2);
        assert_eq!(from_stdin.adds["pages"].as_array().unwrap().len(), 1);
        assert!(!from_file.show && !from_file.reset_state && from_file.wait.is_none());
        assert!(
            write(&words(&["d", "--file", &path, "--show"]), &Env::default())
                .unwrap()
                .show
        );
        assert_eq!(
            board(&words(&["talk", "--stdin"])),
            Ok(Id::new("talk").unwrap())
        );
        for (line, says) in [
            (&["d", "--file", &path, "--stdin"][..], "was given both"),
            (&["d"][..], "needs a deck in Markdown"),
        ] {
            let refused = write(&words(line), &Env::default()).unwrap_err();
            assert_eq!(refused.code, Code::BadArguments);
            assert!(refused.message.contains(says), "{}", refused.message);
        }
        let latin = dir.join("latin.md");
        std::fs::write(&latin, b"# Caf\xe9\n").unwrap();
        let refused = write(
            &words(&["d", "--file", &latin.to_string_lossy()]),
            &Env::default(),
        )
        .unwrap_err();
        assert!(
            refused.message.contains("is not UTF-8"),
            "{}",
            refused.message
        );
    }

    #[test]
    fn a_missing_image_and_a_gif_are_refused_at_their_items_when_the_document_is_read() {
        let dir = TestDir::new("slides-images");
        std::fs::write(dir.join("anim.gif"), b"GIF89a").unwrap();
        std::fs::write(dir.join("ok.png"), b"\x89PNG\r\n\x1a\nthe rest").unwrap();
        let path = dir.join("deck.md");
        std::fs::write(
            &path,
            "# One\n\n![](ok.png)\n\n---\n\n![a gif](anim.gif)\n\n---\n\n![](gone.png)\n",
        )
        .unwrap();
        let written = write(
            &words(&["d", "--file", &path.to_string_lossy()]),
            &Env::default(),
        )
        .unwrap();

        let failure =
            document::read_text(&written.document.to_string(), &Env::default()).unwrap_err();
        let at: Vec<(String, Option<String>)> = failure
            .problems
            .iter()
            .map(|problem| {
                (
                    problem.at.clone(),
                    problem.item.as_ref().map(ToString::to_string),
                )
            })
            .collect();
        assert_eq!(
            at,
            [
                ("items[5]".to_owned(), Some("p1-0".to_owned())),
                ("items[6]".to_owned(), Some("p2-0".to_owned())),
            ],
            "{failure:?}"
        );
        assert!(
            failure.problems[0]
                .message
                .contains("neither a PNG nor a JPEG"),
            "{}",
            failure.problems[0].message
        );
        assert!(
            failure.problems[1].message.contains("gone.png"),
            "{}",
            failure.problems[1].message
        );
    }

    /// A deck of `builds` pages, each with that many builds.
    fn deck_of(builds: &[usize]) -> String {
        builds
            .iter()
            .enumerate()
            .map(|(page, builds)| {
                let mut text = format!("# Page {page}\n");
                for build in 1..=*builds {
                    text.push_str(&format!(". . .\nBuild {build}\n"));
                }
                text
            })
            .collect::<Vec<_>>()
            .join("\n---\n\n")
    }

    #[test]
    fn every_limit_is_refused_with_what_to_do_and_a_deck_at_it_is_not() {
        let at_limits = [
            vec![0; MOST_PAGES],
            vec![MOST_PAGE_BUILDS],
            vec![1; MOST_BUILT_PAGES],
            {
                let mut builds = vec![MOST_BUILDS / 8; 8];
                builds.push(0);
                builds
            },
        ];
        for builds in &at_limits {
            assert_eq!(deck(&deck_of(builds)).check("stdin"), Ok(()), "{builds:?}");
        }
        let past = [
            (
                vec![0; MOST_PAGES + 1],
                "the deck has 201 pages, and a deck holds at most 200",
            ),
            (
                vec![0, MOST_PAGE_BUILDS + 1],
                "page 2 (from line 5) has 33 builds, and a page holds at most 32",
            ),
            (
                vec![1; MOST_BUILT_PAGES + 1],
                "33 pages of the deck have builds, and at most 32",
            ),
            (
                {
                    let mut builds = vec![MOST_PAGE_BUILDS; 6];
                    builds.push(MOST_BUILDS + 1 - 6 * MOST_PAGE_BUILDS);
                    builds
                },
                "the deck has 201 builds, and a deck holds at most 200",
            ),
        ];
        for (builds, says) in past {
            let refused = deck(&deck_of(&builds)).check("stdin").unwrap_err();
            assert_eq!(refused.code, Code::BadArguments);
            assert!(refused.message.starts_with(says), "{}", refused.message);
            assert!(!refused.hint.is_empty());
        }
        // Items: one a part, an image splitting its step, and the 3 controls.
        let images = |count: usize| {
            let mut text = String::from("Words\n");
            for _ in 0..count {
                text.push_str("\n![](a.png)\n");
            }
            text
        };
        assert_eq!(deck(&images(MAX_BOARD_ITEMS - 4)).check("stdin"), Ok(()));
        let refused = deck(&images(MAX_BOARD_ITEMS - 3))
            .check("stdin")
            .unwrap_err();
        assert!(
            refused.message.starts_with("the deck makes 1001 items"),
            "{}",
            refused.message
        );
    }

    /// The expressions of `document`, a board's, as the protocol reads them: each item's `do` sets and live
    /// properties, the layout's nodes' `shown`, and each key's sets, each with its place.
    fn expressions(document: &Value) -> Vec<(String, Expression)> {
        let read = |value: &Value| serde_json::from_value::<Expression>(value.clone()).unwrap();
        let mut found = Vec::new();
        let sets = |at: String, actions: &Value, found: &mut Vec<(String, Expression)>| {
            for (index, action) in actions.as_array().unwrap().iter().enumerate() {
                for (name, value) in action["set"].as_object().unwrap() {
                    found.push((format!("{at}[{index}].set.{name}"), read(value)));
                }
            }
        };
        for item in document["items"].as_array().unwrap() {
            let id = item["id"].as_str().unwrap();
            if let Some(actions) = item.get("do") {
                sets(format!("{id}.do"), actions, &mut found);
            }
            if let Some(live) = item.get("live") {
                for (property, value) in live.as_object().unwrap() {
                    found.push((format!("{id}.live.{property}"), read(value)));
                }
            }
        }
        fn nodes(node: &Value, found: &mut Vec<(String, Expression)>) {
            if let Some(shown) = node.get("live").and_then(|live| live.get("shown")) {
                found.push((
                    format!("node {}", node["id"]),
                    serde_json::from_value(shown.clone()).unwrap(),
                ));
            }
            for key in ["row", "column", "pages"] {
                for child in node
                    .get(key)
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    nodes(child, found);
                }
            }
        }
        nodes(&document["layout"], &mut found);
        for (key, actions) in document["keys"].as_object().unwrap() {
            sets(format!("keys.{key}"), actions, &mut found);
        }
        found
    }

    /// How many nodes `node` holds, itself and every node under it.
    fn layout_nodes(node: &Value) -> usize {
        1 + ["row", "column", "pages"]
            .iter()
            .flat_map(|key| {
                node.get(*key)
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
            })
            .map(layout_nodes)
            .sum::<usize>()
    }

    #[test]
    fn a_deck_at_every_limit_keeps_within_the_caps_of_one_board() {
        // 200 pages, 32 of them with builds, 200 builds, one page of 32; and images after the first steps' words,
        // which bring the items to 1000 with the controls.
        let dir = TestDir::new("slides-limits");
        std::fs::write(dir.join("a.png"), b"\x89PNG\r\n\x1a\nthe rest").unwrap();
        let mut builds = vec![0; MOST_PAGES];
        builds[0] = MOST_PAGE_BUILDS;
        for (page, count) in builds
            .iter_mut()
            .enumerate()
            .skip(1)
            .take(MOST_BUILT_PAGES - 1)
        {
            *count = if page <= 13 { 6 } else { 5 };
        }
        assert_eq!(builds.iter().sum::<usize>(), MOST_BUILDS);
        let mut text = String::new();
        let mut images = MAX_BOARD_ITEMS - 3 - MOST_PAGES - MOST_BUILDS;
        for (page, count) in builds.iter().enumerate() {
            text.push_str(&format!("\n---\n\n# Page {page}\n"));
            for build in 0..=*count {
                if build > 0 {
                    text.push_str(&format!(". . .\nBuild {build}\n"));
                }
                // Two images after a step's words, each an item of its own, until the items are 1000.
                let here = images.min(2);
                for _ in 0..here {
                    text.push_str("\n![](a.png)\n");
                }
                images -= here;
            }
        }
        assert_eq!(images, 0);
        let path = dir.join("deck.md");
        std::fs::write(&path, &text).unwrap();
        let written = write(
            &words(&["limits", "--file", &path.to_string_lossy()]),
            &Env::default(),
        )
        .unwrap();
        let document = &written.document;

        // The command line reads it with every check of the canvas's: no problem.
        let read = document::read_text(&document.to_string(), &Env::default());
        assert!(read.is_ok(), "{:?}", read.err());
        let found = expressions(document);
        let total: usize = found.iter().map(|(_, expression)| expression.nodes()).sum();
        let (largest_at, largest) = found
            .iter()
            .max_by_key(|(_, expression)| expression.nodes())
            .unwrap();
        let deepest = found
            .iter()
            .map(|(_, expression)| expression.depth())
            .max()
            .unwrap();
        let item_count = document["items"].as_array().unwrap().len();
        let nodes = layout_nodes(&document["layout"]);
        let transitions = document["transitions"].as_array().unwrap().len();
        let by_what: HashMap<&str, usize> =
            found
                .iter()
                .fold(HashMap::new(), |mut sums, (at, expression)| {
                    let what = if at.contains(".set.") {
                        "sets"
                    } else if at.starts_with("node") {
                        "shown"
                    } else {
                        "live"
                    };
                    *sums.entry(what).or_default() += expression.nodes();
                    sums
                });
        eprintln!(
            "a deck at every limit: {total} expression nodes ({by_what:?}), the largest {} at {largest_at}, the \
             deepest {deepest}; {nodes} layout nodes, {item_count} items, {transitions} transitions",
            largest.nodes()
        );
        assert!(total <= MAX_BOARD_EXPRESSION_NODES, "{total}");
        assert!(
            largest.nodes() <= MAX_EXPRESSION_NODES,
            "{}",
            largest.nodes()
        );
        assert!(deepest <= MAX_EXPRESSION_DEPTH, "{deepest}");
        assert!(nodes <= MAX_LAYOUT_NODES, "{nodes}");
        assert_eq!(item_count, MAX_BOARD_ITEMS);
        assert_eq!(transitions, 1 + MOST_BUILDS);
        assert!(transitions <= 256);
        assert_eq!(largest.nodes(), 246, "Next's, 7 a page with builds");
        assert_eq!(key(document, "ArrowLeft").nodes(), 226, "Back's");
    }

    /// The value `slide` after `expression` runs with `slide` at `at`, as the canvas works it out.
    fn run(expression: &Expression, at: f64) -> f64 {
        let value = StateValue::Number(at);
        let name = Id::new(SLIDE).unwrap();
        match expression.eval(&|asked| (*asked == name).then_some(&value)) {
            Some(StateValue::Number(number)) => number,
            other => panic!("{other:?} from {at}"),
        }
    }

    /// The expression the board's key `key` sets `slide` to.
    fn key(document: &Value, key: &str) -> Expression {
        serde_json::from_value(document["keys"][key][0]["set"][SLIDE].clone()).unwrap()
    }

    #[test]
    fn next_and_back_step_through_every_place_of_a_deck_and_back_as_the_canvas_works_them_out() {
        for builds in [
            vec![2, 0, 3, 0, 1, 0],
            vec![0, 4, 0, 0, 2],
            vec![1, 1, 1],
            vec![0, 0, 0, 0],
            vec![0],
            vec![3],
        ] {
            let read = deck(&deck_of(&builds));
            let document = read.board(None).0;
            let (next, back) = (key(&document, "ArrowRight"), key(&document, "ArrowLeft"));
            // Every binding of one runs the same expression as its button.
            for name in NEXT_KEYS {
                assert_eq!(key(&document, name), next, "{name}");
            }
            for name in BACK_KEYS {
                assert_eq!(key(&document, name), back, "{name}");
            }
            let button = |id: &str| -> Expression {
                let item = document["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|item| item["id"] == id)
                    .unwrap();
                serde_json::from_value(item["do"][0]["set"][SLIDE].clone()).unwrap()
            };
            assert_eq!(button(NEXT), next);
            assert_eq!(button(BACK), back);

            // Every place, in order: each page's start and its builds.
            let places: Vec<f64> = builds
                .iter()
                .enumerate()
                .flat_map(|(page, count)| {
                    (0..=*count).map(move |build| page as f64 + build as f64 * BUILD)
                })
                .collect();
            let mut at = 0.0;
            let mut forward = vec![at];
            loop {
                let to = run(&next, at);
                if to == at {
                    break;
                }
                forward.push(to);
                at = to;
                assert!(forward.len() <= places.len(), "{builds:?}: {forward:?}");
            }
            assert_eq!(
                forward, places,
                "{builds:?}: Next from the start to the end"
            );
            let end = *places.last().unwrap();
            assert_eq!(
                key(&document, "End"),
                serde_json::from_value(json!(end)).unwrap()
            );
            let mut backward = vec![at];
            loop {
                let to = run(&back, at);
                if to == at {
                    break;
                }
                backward.push(to);
                at = to;
                assert!(backward.len() <= places.len(), "{builds:?}: {backward:?}");
            }
            backward.reverse();
            assert_eq!(
                backward, places,
                "{builds:?}: Back from the end to the start"
            );

            // Stale values: past the end, Next stays and Back goes to the end; a fraction past a page's builds, Next
            // goes to the next page's start and Back loses 1/64; below 0, Next goes to the start and Back stays.
            let last = (builds.len() - 1) as f64;
            for past in [end + BUILD, last + 0.5, last + 3.0, 1000.0] {
                assert_eq!(run(&next, past), past, "{builds:?}: Next from {past}");
                assert_eq!(run(&back, past), end, "{builds:?}: Back from {past}");
            }
            for (page, count) in builds.iter().enumerate().take(builds.len() - 1) {
                let stale = page as f64 + (count + 1) as f64 * BUILD;
                assert_eq!(
                    run(&next, stale),
                    page as f64 + 1.0,
                    "{builds:?}: Next from {stale}"
                );
                assert_eq!(
                    run(&back, stale),
                    stale - BUILD,
                    "{builds:?}: Back from {stale}"
                );
            }
            for below in [-0.5, -1.0, -7.0] {
                assert_eq!(run(&next, below), 0.0, "{builds:?}: Next from {below}");
                assert_eq!(run(&back, below), below, "{builds:?}: Back from {below}");
            }
        }
    }

    #[test]
    fn a_headings_words_lose_the_marks_the_canvas_draws_as_style_and_keep_those_it_shows_as_written()
     {
        for (heading, words) in [
            ("The `canvas slides` command", "The canvas slides command"),
            (
                "**Strong** and *emphasis*, ***both***",
                "Strong and emphasis, both",
            ),
            (
                "A [link](https://example.org) and ![an image](a.png)",
                "A link and an image",
            ),
            ("[**Bold link**](x)", "Bold link"),
            ("`a*b*c` in code", "a*b*c in code"),
            ("snake_case and __dunder__", "snake_case and __dunder__"),
            ("2 * 3 and a lone ` tick", "2 * 3 and a lone ` tick"),
            (
                "\\*not emphasis\\* and [no target]",
                "*not emphasis* and [no target]",
            ),
            ("  `` ", ""),
        ] {
            assert_eq!(plain(heading), words, "{heading:?}");
        }
        // A long line of marks that never pair, each of which asks for a partner, is read in one pass.
        let marks = format!("`{}", "[x](".repeat(250_000));
        assert_eq!(plain(&marks), marks);
    }

    #[test]
    fn back_from_a_value_that_is_no_64th_comes_down_to_the_64ths_and_on_to_the_start() {
        // The ten-page deck of the end-to-end test, set by an agent to values that are no 64th.
        let builds = [0, 2, 0, 0, 3, 0, 0, 1, 0, 0];
        let document = deck(&deck_of(&builds)).board(None).0;
        let (next, back) = (key(&document, "ArrowRight"), key(&document, "ArrowLeft"));
        let sixty_fourths = |page: f64, from: usize| -> Vec<f64> {
            (0..=from)
                .rev()
                .map(|build| page + build as f64 * BUILD)
                .collect()
        };
        let after_page_4 = [3.0, 2.0, 1.0 + 2.0 * BUILD, 1.0 + BUILD, 1.0, 0.0];
        for (start, down_to, presses) in [(4.1, 4.0, 13), (2.3, 2.0, 24)] {
            // Down to the 64th below it, then a 64th a press to the page's start, past builds it lacks as well.
            let mut want = sixty_fourths(down_to, ((start - down_to) / BUILD).floor() as usize);
            want.extend(after_page_4.iter().filter(|at| **at < down_to));
            let mut at = start;
            let mut walked = Vec::new();
            loop {
                let to = run(&back, at);
                if to == at {
                    break;
                }
                walked.push(to);
                at = to;
                assert!(walked.len() <= 64, "Back from {start}: {walked:?}");
            }
            assert_eq!(walked, want, "Back from {start}");
            assert_eq!(walked.len(), presses, "Back from {start}");
            // Next goes on to the next page's start, or the page's next build.
            assert_eq!(
                run(&next, start),
                if start > 4.0 { 5.0 } else { 3.0 },
                "Next from {start}"
            );
        }
        // A value a 64th apart from one is no 64th either: 0.5/64 past the second page's first build.
        let half = 1.0 + 1.5 * BUILD;
        assert_eq!(run(&back, half), 1.0 + BUILD);
        assert_eq!(run(&next, half), 1.0 + 2.5 * BUILD);
    }

    #[test]
    fn the_count_says_the_page_from_one_and_the_buttons_grey_at_either_end() {
        let builds = [1, 0, 2];
        let document = deck(&deck_of(&builds)).board(None).0;
        let item = |id: &str| {
            document["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["id"] == id)
                .unwrap()
                .clone()
        };
        let live = |id: &str, property: &str| -> Expression {
            serde_json::from_value(item(id)["live"][property].clone()).unwrap()
        };
        let at = |expression: &Expression, slide: f64| {
            let value = StateValue::Number(slide);
            expression.eval(&|_| Some(&value)).unwrap()
        };
        let words = live(COUNT, "markdown");
        for (slide, says) in [
            (-2.0, "1 / 3"),
            (0.0, "1 / 3"),
            (BUILD, "1 / 3"),
            (1.0, "2 / 3"),
            (2.0 + 2.0 * BUILD, "3 / 3"),
            (9.5, "3 / 3"),
        ] {
            assert_eq!(
                at(&words, slide),
                StateValue::Text(says.to_owned()),
                "{slide}"
            );
        }
        assert_eq!(
            item(COUNT)["content"],
            json!({"kind": "markdown", "markdown": "1 / 3"})
        );
        let (back, next) = (live(BACK, "enabled"), live(NEXT, "enabled"));
        for (slide, back_on, next_on) in [
            (0.0, false, true),
            (BUILD, true, true),
            (2.0 + BUILD, true, true),
            (2.0 + 2.0 * BUILD, true, false),
            (5.0, true, false),
        ] {
            assert_eq!(
                at(&back, slide),
                StateValue::Bool(back_on),
                "Back at {slide}"
            );
            assert_eq!(
                at(&next, slide),
                StateValue::Bool(next_on),
                "Next at {slide}"
            );
        }
    }

    #[test]
    fn the_same_file_writes_the_same_document_and_an_edit_changes_only_its_pages_items() {
        let before = deck("# One\n\n---\n\n# Two\n. . .\nBuild\n\n---\n\n# Three\n").board(None);
        let again = deck("# One\n\n---\n\n# Two\n. . .\nBuild\n\n---\n\n# Three\n").board(None);
        let edited =
            deck("# One\n\n---\n\n# Two, changed\n. . .\nBuild\n\n---\n\n# Three\n").board(None);

        assert_eq!(before, again);
        let differing: Vec<&str> = before.0["items"]
            .as_array()
            .unwrap()
            .iter()
            .zip(edited.0["items"].as_array().unwrap())
            .filter(|(one, other)| one != other)
            .map(|(one, _)| one["id"].as_str().unwrap())
            .collect();
        assert_eq!(differing, ["p1-0"]);
        for field in ["layout", "state", "keys", "transitions"] {
            assert_eq!(before.0[field], edited.0[field], "{field}");
        }
    }
}
