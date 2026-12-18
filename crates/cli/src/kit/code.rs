//! `canvas code`: a source file, or a range of its lines, as a code view on a board, numbered, in the kit's colours
//! ([`colour`]), with marked lines.
//!
//! The file is read and coloured here, so that what it shows is checked before anything is sent: a file the kit
//! cannot read as text, a range or a mark outside the file, and a view past the caps of a code view are each
//! [`Code::BadArguments`], which says what to give instead.

use std::collections::HashSet;
use std::path::Path;

use serde_json::{Map, Value, json};
use symbios_canvas_protocol::{
    Code, CodeLine, CodeMark, CodeView, Content, Failure, Id, MAX_CODE_LINES, MAX_CONTENT_BYTES,
    MAX_MARKS, MAX_SPANS,
};

use super::Written;
use super::colour::{self, Language};
use super::show::item_id;
use super::source::{self, Source};
use crate::Env;
use crate::commands::{SESSION, SNAPSHOT};
use crate::words::{Takes, Words, id, refused};

/// What `canvas code` takes.
pub const TAKES: Takes = Takes {
    name: "code",
    usage: "canvas code <file> [--lines <a>-<b>] [--mark <n>|<a>-<b>]... [--board <board>] [--title <title>] \
            [--transient] [--snapshot <path>] [--session <session>]",
    arguments: &["<file>"],
    values: &["lines", "mark", "board", "title", SNAPSHOT, SESSION],
    flags: &["transient"],
    repeats: &["mark"],
};

/// What `canvas code` does, as `canvas help` says it.
pub const DOES: &str = "show a source file, or the lines --lines a-b of it, on a board as a code view: numbered from \
                        the first line shown, in one monospaced font, coloured by the file's extension, whatever its \
                        case. Rust (.rs) in full: keywords purple, types yellow, strings and chars green, lifetimes \
                        pink, comments gray and slanted, numbers orange, attributes teal, macros and the names of \
                        functions blue; strings, numbers and comments only for .c, .h, .cc, .cpp, .hpp, .cs, .go, \
                        .java, .js, .jsx, .ts, .tsx, .kt, .swift, .scala (// and /* */ comments), .py, .sh, .bash, \
                        .zsh, .toml, .yaml, .yml and .rb (# comments), and strings and numbers for .json; any other \
                        file uncoloured. The whole file is coloured before the lines are cut, so a comment opened \
                        above them colours them right. The file is UTF-8 text of at most 8 MiB; \\n and \\r\\n end a \
                        line, any other \\r is a space, and a tab is spaces to the next multiple of 4 columns. \
                        --lines a-b, 1 <= a <= b <= the file's line count, shows at most 20000 lines, and a file of \
                        more lines needs it. --mark n or --mark a-b, given as often as needed, at most 100 times, \
                        frames a line or a run of lines among those shown, with no words. The board, `code` unless \
                        --board names another, becomes this one item and nothing else, with --title as its title, \
                        and its tab comes to the front inside the canvas. The item's id is made of the file's name as \
                        `canvas show` makes it, and its title is the file's name, with \", lines a-b\" for --lines. \
                        The answer adds `file`: the path, the item, the lines shown [a, b], and the `language` it was \
                        coloured as, or null; with --snapshot <path>, the board is drawn to that file once it is \
                        applied, as for `board apply`. The view travels once: the same command again sends nothing \
                        and makes no revision. A file the command cannot read as text, a range or a mark outside it, \
                        and a view past the caps of a code view are `bad_arguments`, and nothing is sent. \
                        With --transient, the board's revision is a refresh, not history, as `board apply \
                        --transient` makes it";

/// An example of `canvas code`, as a shell takes it.
pub const EXAMPLE: &str = "canvas code src/main.rs --lines 10-40 --mark 12 --mark 20-22";

/// The board `canvas code` puts its view on when `--board` names none.
pub const BOARD: &str = "code";

/// The board `canvas code` applies: the one `--board` names, or [`BOARD`].
pub fn board(words: &Words) -> Result<Id, Failure> {
    id("board", words.value("board").unwrap_or(BOARD))
}

/// What `canvas code` writes from its words, with the file they name read in `env`: one item, a code view of the
/// lines shown, from the first, in the colours of the file's language, with the marks; `--title` as the board's
/// title, when it is given; the board's tab brought to the front; and `file` added to the answer.
pub fn write(words: &Words, env: &Env) -> Result<Written, Failure> {
    let path = words.argument(0);
    // The words first, which cost nothing to check, then the file.
    let lines = words.value("lines").map(range).transpose()?;
    let marks = words
        .values("mark")
        .iter()
        .map(|word| mark(word))
        .collect::<Result<Vec<_>, _>>()?;
    if marks.len() > MAX_MARKS {
        return Err(refused(
            &TAKES,
            format!(
                "`--mark` is given {} times, and a code view has at most {MAX_MARKS} marks",
                marks.len()
            ),
        ));
    }
    let source = source::read(path, &TAKES, env)?;
    let count = source.len();
    let (first, last) = match lines {
        Some((first, last)) => {
            if first < 1 || last > count {
                return Err(refused(
                    &TAKES,
                    format!(
                        "`--lines {first}-{last}` is not within the {count} lines of {path}: give a range within \
                         1-{count}"
                    ),
                ));
            }
            if last - first + 1 > MAX_CODE_LINES {
                return Err(refused(
                    &TAKES,
                    format!(
                        "`--lines {first}-{last}` names {} lines, and a code view shows at most {MAX_CODE_LINES}: \
                         {path} has {count}",
                        last - first + 1
                    ),
                ));
            }
            (first, last)
        }
        None if count > MAX_CODE_LINES => {
            return Err(refused(
                &TAKES,
                format!(
                    "{path} has {count} lines, and a code view shows at most {MAX_CODE_LINES}: give --lines a-b, \
                     such as --lines 1-{MAX_CODE_LINES}"
                ),
            ));
        }
        None => (1, count),
    };
    for (from, to) in &marks {
        if *from < first || *to > last {
            let named = if from == to {
                format!("--mark {from}")
            } else {
                format!("--mark {from}-{to}")
            };
            return Err(refused(
                &TAKES,
                format!(
                    "`{named}` is not among the lines shown, {first}-{last}: mark lines within them"
                ),
            ));
        }
    }
    let language = Language::of(Path::new(path));
    let tokens = language.map_or_else(Vec::new, |language| colour::tokens(language, &source.text));
    // Counted before any line is built, so that a range past the cap costs no more than its tokens.
    let shorter = "give a shorter --lines range";
    check_spans(
        (first - 1..last)
            .map(|index| colour::span_count(&source, index, &tokens))
            .sum(),
        shorter,
    )?;
    let view = CodeView {
        lines: (first - 1..last)
            .map(|index| line(&source, index, &tokens))
            .collect(),
        first: first as u64,
        diff: false,
        marks: marks
            .iter()
            .map(|(from, to)| CodeMark {
                lines: [*from as u64, *to as u64],
                label: None,
            })
            .collect(),
    };
    let content = fits(view, shorter)?;
    let item = item_id(Path::new(path), &mut HashSet::new())?;
    let name = source::name(path);
    let title = if lines.is_some() {
        format!("{name}, lines {first}-{last}")
    } else {
        name
    };
    let mut document = Map::new();
    if let Some(title) = words.value("title") {
        document.insert("title".to_owned(), json!(title));
    }
    document.insert(
        "items".to_owned(),
        json!([{"id": item, "title": title, "content": content}]),
    );
    let file = json!({
        "path": path,
        "item": item,
        "lines": [first, last],
        "language": language.map(Language::name),
    });
    Ok(Written {
        document: Value::Object(document),
        show: true,
        reset_state: false,
        wait: None,
        adds: Map::from_iter([("file".to_owned(), file)]),
    })
}

/// The line at `index` of `source`, from 0, in the colours `tokens` give its text.
pub(crate) fn line(source: &Source, index: usize, tokens: &[colour::Token]) -> CodeLine {
    CodeLine {
        words: colour::line_words(source, index, tokens),
        change: None,
        old: None,
        new: None,
    }
}

/// Whether a code view of `spans` spans, as [`CodeView::spans`] counts them, keeps to [`MAX_SPANS`]: one past it is
/// [`Code::BadArguments`], whose hint is `shorter`, what to give for a smaller one. The commands count the spans
/// before they build the view ([`colour::span_count`]), so that one past the cap is refused before it is made.
pub(crate) fn check_spans(spans: usize, shorter: &str) -> Result<(), Failure> {
    if spans > MAX_SPANS {
        return Err(Failure::new(
            Code::BadArguments,
            format!(
                "the code view would hold {spans} coloured spans, and one holds at most {MAX_SPANS}"
            ),
            shorter,
        ));
    }
    Ok(())
}

/// `view` as the content of an item, once it is known to keep to the caps of a code view: at most [`MAX_SPANS`]
/// spans ([`check_spans`]) and [`MAX_CONTENT_BYTES`] as the store keeps it. A view past them is
/// [`Code::BadArguments`], whose hint is `shorter`, what to give for a smaller one.
pub(crate) fn fits(view: CodeView, shorter: &str) -> Result<Value, Failure> {
    check_spans(view.spans(), shorter)?;
    let content = Content::Code(view);
    let bytes = content.stored()?.len();
    if bytes > MAX_CONTENT_BYTES {
        return Err(Failure::new(
            Code::BadArguments,
            format!(
                "the code view would take {bytes} bytes as the store keeps it, and a content takes at most \
                 {MAX_CONTENT_BYTES}"
            ),
            shorter,
        ));
    }
    serde_json::to_value(&content).map_err(|error| {
        Failure::new(
            Code::Internal,
            format!("the code view could not be written: {error}"),
            "this is a bug in the command line: report it with the command",
        )
    })
}

/// A line number given in a word, digits only, as `parse` would take `+3` as well.
fn number(word: &str) -> Option<usize> {
    (!word.is_empty() && word.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| word.parse().ok())
        .flatten()
}

/// `--lines a-b`: its first and its last line, the first no later than the last.
fn range(word: &str) -> Result<(usize, usize), Failure> {
    let read = word
        .split_once('-')
        .and_then(|(from, to)| Some((number(from)?, number(to)?)));
    match read {
        Some((from, to)) if from <= to => Ok((from, to)),
        Some((from, to)) => Err(refused(
            &TAKES,
            format!("`--lines {word}` starts after it ends: give it as {to}-{from}"),
        )),
        None => Err(refused(
            &TAKES,
            format!("`--lines` is a range of lines such as 10-40, not `{word}`"),
        )),
    }
}

/// `--mark n` or `--mark a-b`: the first and the last line it marks, the first no later than the last.
fn mark(word: &str) -> Result<(usize, usize), Failure> {
    let read = match word.split_once('-') {
        Some((from, to)) => number(from).zip(number(to)),
        None => number(word).map(|line| (line, line)),
    };
    match read {
        Some((from, to)) if from <= to => Ok((from, to)),
        Some((from, to)) => Err(refused(
            &TAKES,
            format!("`--mark {word}` starts after it ends: give it as {to}-{from}"),
        )),
        None => Err(refused(
            &TAKES,
            format!("`--mark` is a line such as 12, or a range such as 12-14, not `{word}`"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::TestDir;

    /// `line` read as `canvas code` reads its words.
    fn words(line: &[&str]) -> Words {
        let line: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
        Words::read(&TAKES, &line).unwrap()
    }

    /// The file `bytes` written in `dir` as `name`, and what `canvas code` writes for it with `more` words.
    fn coded(dir: &TestDir, name: &str, bytes: &[u8], more: &[&str]) -> Result<Written, Failure> {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        let mut line = vec![path.to_str().unwrap()];
        line.extend(more);
        write(&words(&line), &Env::default())
    }

    /// A span of `text` in `color`.
    fn coloured(text: &str, color: &str) -> Value {
        json!({"text": text, "color": color})
    }

    /// A plain span of `text`.
    fn plain(text: &str) -> Value {
        json!({"text": text})
    }

    #[test]
    fn a_rust_file_is_one_code_view_on_the_board_code_each_class_of_its_words_in_its_colour() {
        let dir = TestDir::new("code-rust");
        let sample = "#[derive(Debug)]\n/// A point.\nstruct Point<'a>(&'a str, u8);\nfn main() {\n    let c = 'x'; \
                      println!(\"{}\", 0x1F);\n}\n";

        let written = coded(&dir, "sample.rs", sample.as_bytes(), &[]).unwrap();

        assert_eq!(board(&words(&["sample.rs"])), Ok(Id::new("code").unwrap()));
        assert!(written.show);
        assert_eq!(
            written.document,
            json!({"items": [{"id": "sample", "title": "sample.rs", "content": {"kind": "code", "lines": [
                [coloured("#[derive(Debug)]", "teal")],
                [{"text": "/// A point.", "color": "gray", "italic": true}],
                [
                    coloured("struct", "purple"), plain(" "), coloured("Point", "yellow"), plain("<"),
                    coloured("'a", "pink"), plain(">(&"), coloured("'a", "pink"), plain(" str, u8);")
                ],
                [coloured("fn", "purple"), plain(" "), coloured("main", "blue"), plain("() {")],
                [
                    plain("    "), coloured("let", "purple"), plain(" c = "), coloured("'x'", "green"), plain("; "),
                    coloured("println!", "blue"), plain("("), coloured("\"{}\"", "green"), plain(", "),
                    coloured("0x1F", "orange"), plain(");")
                ],
                "}"
            ]}}]})
        );
        assert_eq!(
            Value::Object(written.adds),
            json!({"file": {
                "path": dir.join("sample.rs").to_str().unwrap(), "item": "sample", "lines": [1, 6],
                "language": "rust"
            }})
        );
    }

    #[test]
    fn lines_under_a_comment_opened_above_them_are_coloured_as_the_comment_and_marks_keep_within_them()
     {
        let dir = TestDir::new("code-lines");
        let text = b"let a = 1;\n/* open\nstill\n*/ b\nc\n";

        let written = coded(
            &dir,
            "x.RS",
            text,
            &[
                "--lines",
                "3-4",
                "--mark",
                "3",
                "--mark=3-4",
                "--board",
                "look",
                "--title",
                "A look",
            ],
        )
        .unwrap();

        let comment = |text: &str| json!({"text": text, "color": "gray", "italic": true});
        assert_eq!(
            written.document,
            json!({"title": "A look", "items": [{"id": "x", "title": "x.RS, lines 3-4", "content": {
                "kind": "code", "first": 3,
                "lines": [[comment("still")], [comment("*/"), plain(" b")]],
                "marks": [{"line": 3}, {"lines": [3, 4]}]
            }}]})
        );
        assert_eq!(written.adds["file"]["lines"], json!([3, 4]));
        assert_eq!(written.adds["file"]["language"], "rust");
        assert_eq!(
            board(&words(&["x.rs", "--board", "look"])),
            Ok(Id::new("look").unwrap())
        );
        for (more, says) in [
            (
                &["--lines", "3-4", "--mark", "5"][..],
                "`--mark 5` is not among the lines shown, 3-4",
            ),
            (
                &["--lines", "3-4", "--mark", "2-3"][..],
                "`--mark 2-3` is not among the lines shown",
            ),
            (
                &["--mark", "4-3"][..],
                "starts after it ends: give it as 3-4",
            ),
            (&["--mark", "x"][..], "not `x`"),
            (&["--mark", "-3"][..], "not `-3`"),
            (&["--lines", "0-2"][..], "not within the 5 lines of"),
            (&["--lines", "4-6"][..], "give a range within 1-5"),
            (&["--lines", "4-2"][..], "starts after it ends"),
            (
                &["--lines", "4"][..],
                "a range of lines such as 10-40, not `4`",
            ),
        ] {
            let path = dir.join("x.RS");
            let mut line = vec![path.to_str().unwrap()];
            line.extend(more);
            let line: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
            let failure = Words::read(&TAKES, &line)
                .and_then(|words| write(&words, &Env::default()))
                .unwrap_err();
            assert_eq!(failure.code, Code::BadArguments, "{more:?}");
            assert!(
                failure.message.contains(says),
                "{more:?}: {}",
                failure.message
            );
        }
    }

    #[test]
    fn tabs_line_ends_and_an_empty_file_read_as_lines_and_a_file_that_is_not_text_is_refused() {
        let dir = TestDir::new("code-read");
        let lines = |written: Written| written.document["items"][0]["content"]["lines"].clone();

        let crlf = coded(&dir, "a.txt", b"one\r\n\ttwo\r\nx\tthree\rfour\r\n", &[]).unwrap();
        let empty = coded(&dir, "empty", b"", &[]).unwrap();
        let not_text = coded(&dir, "b.txt", b"fine\nstill fine\nnot \xff fine\n", &[]).unwrap_err();
        let missing = write(
            &words(&[dir.join("missing.rs").to_str().unwrap()]),
            &Env::default(),
        )
        .unwrap_err();

        assert_eq!(
            lines(crlf.clone()),
            json!(["one", "    two", "x   three four"])
        );
        assert_eq!(crlf.adds["file"]["language"], Value::Null);
        assert_eq!(lines(empty), json!([""]));
        assert_eq!(not_text.code, Code::BadArguments);
        assert!(not_text.message.contains("line 3"), "{}", not_text.message);
        assert_eq!(missing.code, Code::Io);
    }

    #[test]
    fn a_file_of_more_than_twenty_thousand_lines_needs_lines_and_a_view_past_the_caps_is_refused() {
        let dir = TestDir::new("code-long");
        let long = "x\n".repeat(MAX_CODE_LINES + 1);
        let dense = "1 2 3 4 5 6 7 8 9 10 11 12 13\n".repeat(MAX_CODE_LINES);

        let whole = coded(&dir, "long.txt", long.as_bytes(), &[]).unwrap_err();
        let too_many =
            coded(&dir, "long.txt", long.as_bytes(), &["--lines", "1-20001"]).unwrap_err();
        let cut = coded(&dir, "long.txt", long.as_bytes(), &["--lines", "2-20001"]).unwrap();
        let spans = coded(&dir, "dense.rs", dense.as_bytes(), &[]).unwrap_err();
        let fewer = coded(&dir, "dense.rs", dense.as_bytes(), &["--lines", "1-100"]).unwrap();

        assert!(
            whole.message.contains("has 20001 lines") && whole.hint.contains("--lines"),
            "{whole:?}"
        );
        assert!(
            too_many.message.contains("names 20001 lines"),
            "{}",
            too_many.message
        );
        assert_eq!(cut.document["items"][0]["content"]["first"], 2);
        assert_eq!(
            cut.document["items"][0]["content"]["lines"]
                .as_array()
                .unwrap()
                .len(),
            MAX_CODE_LINES
        );
        assert_eq!(spans.code, Code::BadArguments);
        assert!(
            spans.message.contains("spans") && spans.hint.contains("shorter --lines"),
            "{spans:?}"
        );
        assert_eq!(
            fewer.document["items"][0]["content"]["lines"]
                .as_array()
                .unwrap()
                .len(),
            100
        );
    }

    #[test]
    fn the_spans_are_counted_as_the_built_view_counts_them_and_a_count_past_the_cap_is_refused_unbuilt()
     {
        let sample = Source::of(
            "#![allow(x)]\n/* a\n\n b */ fn f<'a>(s: &'a str) -> u8 {\n\tlet t = r#\"q\"#; 0x1F\n}\n\nplain words\n",
        );
        let tokens = colour::tokens(Language::Rust, &sample.text);
        let view = CodeView {
            lines: (0..sample.len())
                .map(|index| line(&sample, index, &tokens))
                .collect(),
            first: 1,
            diff: false,
            marks: Vec::new(),
        };
        let counted: usize = (0..sample.len())
            .map(|index| colour::span_count(&sample, index, &tokens))
            .sum();
        assert_eq!(counted, view.spans());

        assert_eq!(check_spans(MAX_SPANS, "shorter"), Ok(()));
        let past = check_spans(MAX_SPANS + 1, "shorter").unwrap_err();
        assert_eq!(past.code, Code::BadArguments);
        assert_eq!(past.hint, "shorter");
        // A dense file whose count passes the cap: `write` refuses it on this count, before it builds a line.
        let dense = Source::of(&"1 2 3 4 5 6 7 8 9 10 11 12 13\n".repeat(MAX_CODE_LINES));
        let tokens = colour::tokens(Language::Rust, &dense.text);
        let counted: usize = (0..dense.len())
            .map(|index| colour::span_count(&dense, index, &tokens))
            .sum();
        assert_eq!(counted, 25 * MAX_CODE_LINES);
        assert!(check_spans(counted, "shorter").is_err());
    }

    #[test]
    fn more_marks_than_a_code_view_holds_are_refused_before_the_file_is_read() {
        let mut line = vec!["missing.rs".to_owned()];
        for _ in 0..=MAX_MARKS {
            line.extend(["--mark".to_owned(), "1".to_owned()]);
        }

        let failure = write(&Words::read(&TAKES, &line).unwrap(), &Env::default()).unwrap_err();

        assert_eq!(failure.code, Code::BadArguments);
        assert!(failure.message.contains("101 times"), "{}", failure.message);
    }
}
