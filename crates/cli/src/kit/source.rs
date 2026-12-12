//! A source file as `canvas code` and `canvas diff` read it: UTF-8 text of at most [`MAX_SOURCE_BYTES`], cut into
//! lines, its tabs made spaces, so that what the canvas draws keeps the file's columns.

use std::path::Path;

use symbios_canvas_protocol::{Code, Failure};

use crate::Env;
use crate::content;
use crate::words::Takes;

/// The most bytes a source file holds for `canvas code` and `canvas diff`: 8 MiB.
pub const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;

/// How many columns a tab reaches to: the next multiple of it.
pub const TAB_COLUMNS: usize = 4;

/// A source file read into lines: its text with every line end made one `\n` and every tab made spaces, and where
/// each line starts in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// The text, its lines joined by `\n`, without one after the last.
    pub text: String,
    /// Where each line starts in `text`, the first at 0: one a line, so never empty.
    starts: Vec<usize>,
}

impl Source {
    /// The source of `text`: `\n` and `\r\n` end a line, and a `\n` at the end of the text ends its last line and
    /// starts none; any other `\r` is a space; a tab is spaces up to the next multiple of [`TAB_COLUMNS`] columns,
    /// each character one column; a byte order mark at its start is dropped. An empty text is one empty line.
    pub fn of(text: &str) -> Self {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut made = String::with_capacity(text.len());
        let mut starts = vec![0];
        let mut column = 0;
        for (at, character) in text.char_indices() {
            match character {
                '\n' => {
                    made.push('\n');
                    starts.push(made.len());
                    column = 0;
                }
                // The `\n` after it ends the line.
                '\r' if text[at + 1..].starts_with('\n') => {}
                '\r' => {
                    made.push(' ');
                    column += 1;
                }
                '\t' => {
                    let spaces = TAB_COLUMNS - column % TAB_COLUMNS;
                    made.extend(std::iter::repeat_n(' ', spaces));
                    column += spaces;
                }
                character => {
                    made.push(character);
                    column += 1;
                }
            }
        }
        if made.ends_with('\n') {
            made.pop();
            starts.pop();
        }
        Self { text: made, starts }
    }

    /// How many lines it has: one at least.
    pub fn len(&self) -> usize {
        self.starts.len()
    }

    /// Where the line at `index` (from 0) lies in [`Source::text`], without its `\n`.
    pub fn span(&self, index: usize) -> std::ops::Range<usize> {
        let start = self.starts[index];
        let end = self
            .starts
            .get(index + 1)
            .map_or(self.text.len(), |next| next - 1);
        start..end
    }

    /// The line at `index`, from 0, without its `\n`.
    pub fn line(&self, index: usize) -> &str {
        &self.text[self.span(index)]
    }
}

/// The file at `path`, read as a source ([`Source::of`]), for the command `takes` names: a file that is not UTF-8,
/// or holds more than [`MAX_SOURCE_BYTES`], is [`Code::BadArguments`]; one that cannot be read is [`Code::Io`].
pub fn read(path: &str, takes: &Takes, env: &Env) -> Result<Source, Failure> {
    read_text(path, takes, env).map(|text| Source::of(&text))
}

/// The lines of `text` as they are, for a diff: `\n` and `\r\n` end a line, and a line end at the end of the text
/// starts no line after it; a byte order mark at its start is dropped. Nothing else is made alike: a tab and a lone
/// `\r` stay as they are. An empty text has no lines. Line `i` is the one [`Source::of`] gives at `i`, as it shows it.
pub fn raw_lines(text: &str) -> Vec<&str> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut pieces = text.split('\n');
    // The piece after the last `\n`, or the whole text when it has none: a line unless it is empty, and its `\r` ends
    // no line.
    let last = pieces.next_back().unwrap_or_default();
    let mut lines: Vec<&str> = pieces
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    if !last.is_empty() {
        lines.push(last);
    }
    lines
}

/// The text of the file at `path`, as it is, for the command `takes` names, as [`read`] reads it.
pub fn read_text(path: &str, takes: &Takes, env: &Env) -> Result<String, Failure> {
    let (bytes, _) = content::read_up_to(Some(path), MAX_SOURCE_BYTES, env)?;
    if bytes.len() > MAX_SOURCE_BYTES {
        return Err(Failure::new(
            Code::BadArguments,
            format!(
                "{path} holds more than the {MAX_SOURCE_BYTES} bytes (8 MiB) `canvas {}` reads",
                takes.name
            ),
            "show a smaller file, or write the part to show to a file of its own",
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
            format!("{path} is not UTF-8 text: line {line} holds a byte that is not"),
            format!(
                "`canvas {}` shows text files in UTF-8: convert the file first, such as with iconv",
                takes.name
            ),
        )
    })
}

/// The name the person knows the file at `path` by: its last part, or the whole path when it has none.
pub fn name(path: &str) -> String {
    Path::new(path).file_name().map_or_else(
        || path.to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lines of `text`, read as a source.
    fn lines(text: &str) -> Vec<String> {
        let source = Source::of(text);
        (0..source.len())
            .map(|index| source.line(index).to_owned())
            .collect()
    }

    #[test]
    fn lines_end_at_a_newline_or_a_crlf_and_a_lone_cr_is_a_space() {
        assert_eq!(lines(""), [""]);
        assert_eq!(lines("\n"), [""]);
        assert_eq!(lines("one"), ["one"]);
        assert_eq!(lines("one\n"), ["one"]);
        assert_eq!(lines("one\n\n"), ["one", ""]);
        assert_eq!(lines("one\r\ntwo\r\n"), ["one", "two"]);
        assert_eq!(lines("one\rtwo\r"), ["one two "]);
        assert_eq!(lines("a\r\r\nb"), ["a ", "b"]);
        assert_eq!(lines("\u{feff}fn main() {}\n"), ["fn main() {}"]);
    }

    #[test]
    fn a_tab_reaches_the_next_multiple_of_four_columns_counted_in_characters() {
        assert_eq!(lines("\tx"), ["    x"]);
        assert_eq!(lines("ab\tx"), ["ab  x"]);
        assert_eq!(lines("abcd\tx"), ["abcd    x"]);
        assert_eq!(lines("é\t|\n\t\t|"), ["é   |", "        |"]);
        assert_eq!(lines("a\r\tb"), ["a   b"]);
    }

    #[test]
    fn raw_lines_make_only_line_ends_alike_and_an_empty_text_has_none() {
        assert_eq!(raw_lines(""), Vec::<&str>::new());
        assert_eq!(raw_lines("\u{feff}"), Vec::<&str>::new());
        assert_eq!(raw_lines("\n"), [""]);
        assert_eq!(raw_lines("one\r\ntwo\n"), ["one", "two"]);
        assert_eq!(raw_lines("one\ntwo"), ["one", "two"]);
        assert_eq!(raw_lines("\u{feff}\ta\rb\r"), ["\ta\rb\r"]);
        assert_eq!(raw_lines("a\r\r\nb"), ["a\r", "b"]);
        // Each raw line is the one the source shows at its index, a text that is not empty alike.
        for text in ["a\r\r\nb", "\tx\n\n", "\n", "one\rtwo\r", "\u{feff}a\r\nb"] {
            let source = Source::of(text);
            assert_eq!(raw_lines(text).len(), source.len(), "{text:?}");
        }
    }

    #[test]
    fn each_lines_span_lies_in_the_text_without_its_newline() {
        let source = Source::of("ab\n\ncd");

        assert_eq!(source.text, "ab\n\ncd");
        assert_eq!(source.len(), 3);
        assert_eq!(
            [source.span(0), source.span(1), source.span(2)],
            [0..2, 3..3, 4..6]
        );
    }
}
