//! The kit's colours for source code: a lexer of its own, by the file's extension, that finds the runs of a file's
//! text a colour is given to ([`tokens`]), and the spans of one line of it ([`line_words`]).
//!
//! Rust is coloured in full: keywords, types, strings, lifetimes, comments, numbers, attributes, and the names of
//! macros and functions. The other languages it knows get their strings, numbers and comments only, and JSON its
//! strings and numbers. It reads the whole file, so that a comment or a string opened above the lines shown colours
//! them right. It never fails and always moves on, each byte read a bounded number of times: what it cannot read is
//! left uncoloured, and a comment, a raw string, or a string of Rust or a shell, left open, runs to the end of the
//! file. A string of any other language that is not triple-quoted ends at its line's end at the latest.

use std::path::Path;

use symbios_canvas_protocol::{ColorName, LineWords, Span};

use super::source::Source;

/// A language the kit colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    /// Rust, coloured in full.
    Rust,
    /// C, with `//` and `/* */` comments.
    C,
    /// C++.
    Cpp,
    /// C#.
    CSharp,
    /// Go.
    Go,
    /// Java.
    Java,
    /// JavaScript.
    JavaScript,
    /// TypeScript.
    TypeScript,
    /// Kotlin.
    Kotlin,
    /// Swift.
    Swift,
    /// Scala.
    Scala,
    /// Python, with `#` comments and triple-quoted strings.
    Python,
    /// The shells: sh, bash and zsh.
    Shell,
    /// TOML, with triple-quoted strings.
    Toml,
    /// YAML.
    Yaml,
    /// Ruby.
    Ruby,
    /// JSON: strings and numbers.
    Json,
}

/// How a language's comments are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Comments {
    /// `//` to the end of the line, and `/* */`, nested in Rust only.
    Slashes,
    /// `#` to the end of the line, wherever it stands outside a string.
    Hash,
    /// `#` to the end of the line, at the line's start or after a space, as in a shell or YAML.
    SpacedHash,
    /// None.
    None,
}

impl Language {
    /// The language of the file at `path`, by its extension, whatever its case; none for any other.
    pub fn of(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_string_lossy().to_ascii_lowercase();
        Some(match extension.as_str() {
            "rs" => Self::Rust,
            "c" | "h" => Self::C,
            "cc" | "cpp" | "hpp" => Self::Cpp,
            "cs" => Self::CSharp,
            "go" => Self::Go,
            "java" => Self::Java,
            "js" | "jsx" => Self::JavaScript,
            "ts" | "tsx" => Self::TypeScript,
            "kt" => Self::Kotlin,
            "swift" => Self::Swift,
            "scala" => Self::Scala,
            "py" => Self::Python,
            "sh" | "bash" | "zsh" => Self::Shell,
            "toml" => Self::Toml,
            "yaml" | "yml" => Self::Yaml,
            "rb" => Self::Ruby,
            "json" => Self::Json,
            _ => return None,
        })
    }

    /// Its name, as the answer of `canvas code` gives it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::C => "c",
            Self::Cpp => "cpp",
            Self::CSharp => "csharp",
            Self::Go => "go",
            Self::Java => "java",
            Self::JavaScript => "javascript",
            Self::TypeScript => "typescript",
            Self::Kotlin => "kotlin",
            Self::Swift => "swift",
            Self::Scala => "scala",
            Self::Python => "python",
            Self::Shell => "shell",
            Self::Toml => "toml",
            Self::Yaml => "yaml",
            Self::Ruby => "ruby",
            Self::Json => "json",
        }
    }

    fn comments(self) -> Comments {
        match self {
            Self::Rust
            | Self::C
            | Self::Cpp
            | Self::CSharp
            | Self::Go
            | Self::Java
            | Self::JavaScript
            | Self::TypeScript
            | Self::Kotlin
            | Self::Swift
            | Self::Scala => Comments::Slashes,
            Self::Python | Self::Toml | Self::Ruby => Comments::Hash,
            Self::Shell | Self::Yaml => Comments::SpacedHash,
            Self::Json => Comments::None,
        }
    }
}

/// What a run of text is, which gives its colour ([`Class::span`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// A keyword, or `true`, `false`, `self`, `Self` or `crate`: purple.
    Keyword,
    /// A type, a name that starts with an upper-case letter: yellow.
    Type,
    /// A string, a raw string, a byte string or a char: green.
    String,
    /// A lifetime or a label, such as `'a`: pink.
    Lifetime,
    /// A comment, a doc comment too: gray and italic.
    Comment,
    /// A number, with its prefix, its `_`, its exponent and its suffix: orange.
    Number,
    /// An attribute, `#[...]` or `#![...]`, whole: teal.
    Attribute,
    /// The name of a macro with its `!`, or of a function after `fn`: blue.
    Function,
}

impl Class {
    /// The colour it is drawn in.
    pub fn color(self) -> ColorName {
        match self {
            Self::Keyword => ColorName::Purple,
            Self::Type => ColorName::Yellow,
            Self::String => ColorName::Green,
            Self::Lifetime => ColorName::Pink,
            Self::Comment => ColorName::Gray,
            Self::Number => ColorName::Orange,
            Self::Attribute => ColorName::Teal,
            Self::Function => ColorName::Blue,
        }
    }

    /// A span of the words `text` in its colour, slanted for a comment.
    pub fn span(self, text: &str) -> Span {
        Span {
            color: Some(self.color().name().to_owned()),
            italic: self == Self::Comment,
            ..Span::plain(text)
        }
    }
}

/// A run of a text that is given a colour: its bytes, from `start` up to `end`, both on a character's edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    /// Where it starts.
    pub start: usize,
    /// Where it ends.
    pub end: usize,
    /// What it is.
    pub class: Class,
}

/// Rust's keywords, the strict ones and the reserved ones, without `union`, which is one only before a name, and the
/// words drawn as keywords besides: `true`, `false`, `self`, `Self` and `crate`.
const RUST_KEYWORDS: [&str; 52] = [
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type",
    "unsafe", "use", "where", "while", "abstract", "become", "box", "do", "final", "gen", "macro",
    "override", "priv", "try", "typeof", "unsized", "virtual", "yield",
];

/// The most characters an escaped char holds after its escaped character, up to its closing `'`, as in
/// `'\u{10FFFF}'`: the lexer looks no further, so that a line of odd `'\` takes no longer than its length.
const MAX_ESCAPE_CHARS: usize = 10;

/// The most `#` a raw string opens with, as Rust's own limit: a longer run opens none, and stays uncoloured.
const MAX_RAW_HASHES: usize = 255;

/// The prefixes of a Python string, such as `f` in `f"{x}"`, in lower case.
const PYTHON_PREFIXES: [&str; 8] = ["r", "b", "f", "u", "rb", "br", "fr", "rf"];

/// Whether `byte` is part of a name: an ASCII letter, a digit, `_`, or any byte of a character past ASCII, so that a
/// name never ends inside a character.
fn is_name(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

/// Whether `byte` starts a name: as [`is_name`], but not a digit.
fn starts_name(byte: u8) -> bool {
    is_name(byte) && !byte.is_ascii_digit()
}

/// The runs of `text` that `language` gives a colour, in their order, none overlapping.
pub fn tokens(language: Language, text: &str) -> Vec<Token> {
    let mut lexer = Lexer {
        text,
        bytes: text.as_bytes(),
        at: 0,
        tokens: Vec::new(),
        language,
        after_fn: false,
    };
    lexer.run();
    lexer.tokens
}

/// The lexer's place in a text, and the runs it found.
struct Lexer<'a> {
    text: &'a str,
    bytes: &'a [u8],
    at: usize,
    tokens: Vec<Token>,
    language: Language,
    /// Whether the last word read, Rust's, was `fn`, so that the next name is a function's.
    after_fn: bool,
}

impl Lexer<'_> {
    /// The byte `ahead` bytes on from the place, or 0 past the end.
    fn peek(&self, ahead: usize) -> u8 {
        self.bytes.get(self.at + ahead).copied().unwrap_or(0)
    }

    /// The byte at `at`, or 0 past the end.
    fn byte(&self, at: usize) -> u8 {
        self.bytes.get(at).copied().unwrap_or(0)
    }

    /// Notes the run from `start` to `end` as `class`, and moves on to `end`.
    fn push(&mut self, start: usize, end: usize, class: Class) {
        let end = end.min(self.bytes.len());
        if end > start {
            self.tokens.push(Token { start, end, class });
        }
        self.at = end.max(start + 1);
    }

    fn run(&mut self) {
        let rust = self.language == Language::Rust;
        let comments = self.language.comments();
        while self.at < self.bytes.len() {
            let start = self.at;
            let byte = self.bytes[start];
            if byte.is_ascii_whitespace() {
                self.at += 1;
                continue;
            }
            if comments == Comments::Slashes && byte == b'/' && self.peek(1) == b'/' {
                let end = self.line_end(start);
                self.push(start, end, Class::Comment);
                continue;
            }
            if comments == Comments::Slashes && byte == b'/' && self.peek(1) == b'*' {
                let end = self.block_comment_end(start + 2, rust);
                self.push(start, end, Class::Comment);
                continue;
            }
            if byte == b'#' && self.hash_comment(start, comments) {
                let end = self.line_end(start);
                self.push(start, end, Class::Comment);
                continue;
            }
            let fn_before = std::mem::take(&mut self.after_fn);
            if rust
                && byte == b'#'
                && (self.peek(1) == b'[' || (self.peek(1) == b'!' && self.peek(2) == b'['))
            {
                let end = self.attribute_end(start);
                self.push(start, end, Class::Attribute);
                continue;
            }
            if byte == b'"' && self.language != Language::Rust {
                let end = self.quoted_end(start);
                self.push(start, end, Class::String);
                continue;
            }
            if byte == b'"' {
                let end = self.string_end(start + 1, b'"', false);
                self.push(start, end, Class::String);
                continue;
            }
            if byte == b'\'' && rust {
                self.rust_quote(start);
                continue;
            }
            if byte == b'\'' && self.language != Language::Json && !self.after_name(start) {
                let end = self.quoted_end(start);
                self.push(start, end, Class::String);
                continue;
            }
            if byte.is_ascii_digit() {
                let end = self.number_end(start);
                self.push(start, end, Class::Number);
                continue;
            }
            if starts_name(byte) {
                let end = self.name_end(start);
                if rust {
                    self.rust_word(start, end, fn_before);
                } else if self.language == Language::Python
                    && matches!(self.byte(end), b'"' | b'\'')
                    && PYTHON_PREFIXES
                        .contains(&self.text[start..end].to_ascii_lowercase().as_str())
                {
                    self.at = end;
                    let string_end = self.quoted_end(end);
                    self.push(start, string_end, Class::String);
                } else {
                    self.at = end;
                }
                continue;
            }
            self.at += 1;
        }
    }

    /// Where the name that starts at `start` ends.
    fn name_end(&self, start: usize) -> usize {
        let mut end = start;
        while end < self.bytes.len() && is_name(self.bytes[end]) {
            end += 1;
        }
        end
    }

    /// Whether the byte before `at` is part of a name, as in `it's`, whose `'` opens no string.
    fn after_name(&self, at: usize) -> bool {
        at > 0 && is_name(self.bytes[at - 1])
    }

    /// Where the line `at` is on ends: at its `\n`, or at the end of the text.
    fn line_end(&self, at: usize) -> usize {
        self.bytes[at..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(self.bytes.len(), |found| at + found)
    }

    /// Whether the `#` at `at` starts a comment, as the language's `comments` say.
    fn hash_comment(&self, at: usize, comments: Comments) -> bool {
        match comments {
            Comments::Hash => true,
            Comments::SpacedHash => {
                at == 0
                    || self.bytes[at - 1].is_ascii_whitespace()
                    || (self.language == Language::Shell && b";|&()".contains(&self.bytes[at - 1]))
            }
            Comments::Slashes | Comments::None => false,
        }
    }

    /// Where a block comment whose text starts at `from`, after its `/*`, ends: after the `*/` that closes it, which
    /// in Rust is the one that closes every `/*` opened inside it too; or at the end of the text.
    fn block_comment_end(&self, from: usize, nested: bool) -> usize {
        let mut depth = 1_usize;
        let mut at = from;
        while at < self.bytes.len() {
            match (self.bytes[at], self.byte(at + 1)) {
                (b'/', b'*') if nested => {
                    depth += 1;
                    at += 2;
                }
                (b'*', b'/') => {
                    depth -= 1;
                    at += 2;
                    if depth == 0 {
                        return at;
                    }
                }
                _ => at += 1,
            }
        }
        self.bytes.len()
    }

    /// Where a string whose text starts at `from`, after its opening `quote`, ends: after the `quote` that closes it,
    /// passing over each character after a `\`; at the line end, before its `\n`, when it is `one_line` and that line
    /// end follows no `\`; or at the end of the text.
    fn string_end(&self, from: usize, quote: u8, one_line: bool) -> usize {
        let mut at = from;
        while at < self.bytes.len() {
            match self.bytes[at] {
                b'\\' => at += 2,
                b'\n' if one_line => return at,
                byte if byte == quote => return at + 1,
                _ => at += 1,
            }
        }
        self.bytes.len()
    }

    /// Where the string of a language other than Rust that opens at `start` ends: a triple-quoted one, in Python and
    /// TOML, after its closing three quotes; one of a shell, which may span lines, as [`Lexer::string_end`] says; and
    /// any other at its line's end at the latest, so that a stray quote colours no line after its own.
    fn quoted_end(&self, start: usize) -> usize {
        let quote = self.bytes[start];
        let triple = [quote; 3];
        if matches!(self.language, Language::Python | Language::Toml)
            && self.bytes[start..].starts_with(&triple)
        {
            let mut at = start + 3;
            while at < self.bytes.len() {
                if self.bytes[at] == b'\\' {
                    at += 2;
                } else if self.bytes[at..].starts_with(&triple) {
                    return at + 3;
                } else {
                    at += 1;
                }
            }
            return self.bytes.len();
        }
        self.string_end(start + 1, quote, self.language != Language::Shell)
    }

    /// Where a number that starts at `start` ends: past its prefix (`0x`, `0o`, `0b`) and digits, `_` among them;
    /// for a decimal one, past a `.` with a digit after it, and an exponent; and past its suffix, such as `u8` or
    /// `f64`.
    fn number_end(&self, start: usize) -> usize {
        let mut at = start;
        let digits = |at: &mut usize, digit: fn(u8) -> bool| {
            while *at < self.bytes.len() && (digit(self.bytes[*at]) || self.bytes[*at] == b'_') {
                *at += 1;
            }
        };
        if self.bytes[at] == b'0'
            && matches!(self.byte(at + 1), b'x' | b'X' | b'o' | b'O' | b'b' | b'B')
        {
            at += 2;
            digits(&mut at, |byte| byte.is_ascii_hexdigit());
        } else {
            digits(&mut at, |byte| byte.is_ascii_digit());
            if self.byte(at) == b'.' && self.byte(at + 1).is_ascii_digit() {
                at += 1;
                digits(&mut at, |byte| byte.is_ascii_digit());
            }
            let sign = usize::from(matches!(self.byte(at + 1), b'+' | b'-'));
            if matches!(self.byte(at), b'e' | b'E') && self.byte(at + 1 + sign).is_ascii_digit() {
                at += 1 + sign;
                digits(&mut at, |byte| byte.is_ascii_digit());
            }
        }
        self.name_end(at)
    }

    /// Where a Rust attribute that starts at `start`, with its `#`, ends: after the `]` that closes its `[`, passing
    /// over the strings in it; or at the end of the text.
    fn attribute_end(&self, start: usize) -> usize {
        let mut depth = 0_usize;
        let mut at = start + 1;
        while at < self.bytes.len() {
            match self.bytes[at] {
                b'"' => {
                    at = self.string_end(at + 1, b'"', false);
                    continue;
                }
                b'[' => depth += 1,
                b']' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return at + 1;
                    }
                }
                _ => {}
            }
            at += 1;
        }
        self.bytes.len()
    }

    /// Where a Rust char whose `'` is at `quote` ends, after its closing `'`: one character, or a `\` and what it
    /// escapes, closed on the same line; none when no char starts there.
    fn rust_char_end(&self, quote: usize) -> Option<usize> {
        let rest = &self.text[quote + 1..];
        let mut characters = rest.char_indices();
        let (_, first) = characters.next()?;
        if first == '\n' || first == '\'' {
            return None;
        }
        if first == '\\' {
            // The escaped character, then the closing quote, which may be a while on, as in '\u{1F600}'.
            let (_, escaped) = characters.next()?;
            if escaped == '\n' {
                return None;
            }
            return characters
                .take(MAX_ESCAPE_CHARS)
                .take_while(|(_, character)| *character != '\n')
                .find(|(_, character)| *character == '\'')
                .map(|(at, _)| quote + 1 + at + 1);
        }
        let (at, next) = characters.next()?;
        (next == '\'').then_some(quote + 1 + at + 1)
    }

    /// A Rust `'` at `start`: a char, green; a lifetime or a label, `'` and a name, pink; or, for neither, no colour.
    fn rust_quote(&mut self, start: usize) {
        if let Some(end) = self.rust_char_end(start) {
            self.push(start, end, Class::String);
        } else if starts_name(self.byte(start + 1)) {
            let end = self.name_end(start + 1);
            self.push(start, end, Class::Lifetime);
        } else {
            self.at = start + 1;
        }
    }

    /// A Rust word from `start` to `end`: the prefix of a raw string (`r`, `br`, `cr`), a byte or C string (`b`,
    /// `c`) or a byte char (`b`); a raw name such as `r#type`; a macro's name, with its `!`; a function's name, after
    /// `fn` (`fn_before`); a keyword; a type; or a name with no colour.
    fn rust_word(&mut self, start: usize, end: usize, fn_before: bool) {
        let word = &self.text[start..end];
        let next = self.byte(end);
        if matches!(word, "r" | "br" | "cr") && matches!(next, b'"' | b'#') {
            // Counted no further than one past the cap, so that a long run is read once, by the main loop.
            let hashes = self.bytes[end..]
                .iter()
                .take(MAX_RAW_HASHES + 1)
                .take_while(|byte| **byte == b'#')
                .count();
            if hashes <= MAX_RAW_HASHES && self.byte(end + hashes) == b'"' {
                let string_end = self.raw_string_end(end + hashes + 1, hashes);
                self.push(start, string_end, Class::String);
                return;
            }
            if word == "r" && hashes == 1 && starts_name(self.byte(end + 1)) {
                // A raw name, such as `r#type`: a name, whatever its word.
                self.at = self.name_end(end + 1);
                return;
            }
        }
        if matches!(word, "b" | "c") && next == b'"' {
            let string_end = self.string_end(end + 1, b'"', false);
            self.push(start, string_end, Class::String);
            return;
        }
        if word == "b"
            && next == b'\''
            && let Some(char_end) = self.rust_char_end(end)
        {
            self.push(start, char_end, Class::String);
            return;
        }
        let keyword = RUST_KEYWORDS.contains(&word) || (word == "union" && self.name_follows(end));
        if next == b'!' && self.byte(end + 1) != b'=' && !keyword {
            self.push(start, end + 1, Class::Function);
            return;
        }
        if fn_before && !keyword {
            self.push(start, end, Class::Function);
        } else if keyword {
            self.push(start, end, Class::Keyword);
            self.after_fn = word == "fn";
        } else if word.as_bytes()[0].is_ascii_uppercase() {
            self.push(start, end, Class::Type);
        } else {
            self.at = end;
        }
    }

    /// Whether a name follows `at`, after spaces: as after `union` in `union Bits`, where `union` is a keyword.
    fn name_follows(&self, at: usize) -> bool {
        let spaces = self.bytes[at..]
            .iter()
            .take_while(|byte| byte.is_ascii_whitespace())
            .count();
        spaces > 0 && starts_name(self.byte(at + spaces))
    }

    /// Where a raw string whose text starts at `from`, after its `"`, ends: after the `"` followed by `hashes` `#`;
    /// or at the end of the text. Each `"` counts the `#` after it up to the first byte that is no `#`, and the search
    /// goes on after them, so that each byte is read once.
    fn raw_string_end(&self, from: usize, hashes: usize) -> usize {
        let mut at = from;
        while at < self.bytes.len() {
            if self.bytes[at] != b'"' {
                at += 1;
                continue;
            }
            let closing = self.bytes[at + 1..]
                .iter()
                .take(hashes)
                .take_while(|byte| **byte == b'#')
                .count();
            if closing == hashes {
                return at + 1 + hashes;
            }
            at += 1 + closing;
        }
        self.bytes.len()
    }
}

/// The pieces `tokens` cut the line at `index` of `source` into, in order, each given to `each` with its token's
/// class, or with none for a plain piece around them; no piece at all when no token lies on the line.
fn pieces(
    source: &Source,
    index: usize,
    tokens: &[Token],
    mut each: impl FnMut(std::ops::Range<usize>, Option<Class>),
) {
    let span = source.span(index);
    let first = tokens.partition_point(|token| token.end <= span.start);
    let mut at = span.start;
    let mut any = false;
    for token in tokens[first..]
        .iter()
        .take_while(|token| token.start < span.end)
    {
        let (start, end) = (token.start.max(span.start), token.end.min(span.end));
        if start > at {
            each(at..start, None);
        }
        each(start..end, Some(token.class));
        at = end;
        any = true;
    }
    if any && at < span.end {
        each(at..span.end, None);
    }
}

/// The words of the line at `index` of `source`, in the colours `tokens` give the source's text: spans, plain where
/// no token lies, or the line's text alone when none does.
pub fn line_words(source: &Source, index: usize, tokens: &[Token]) -> LineWords {
    let mut spans = Vec::new();
    pieces(source, index, tokens, |range, class| {
        let text = &source.text[range];
        spans.push(class.map_or_else(|| Span::plain(text), |class| class.span(text)));
    });
    if spans.is_empty() {
        return LineWords::Text(source.line(index).to_owned());
    }
    LineWords::Spans(spans)
}

/// How many spans [`line_words`] gives the line at `index` of `source`, as a code view counts them
/// ([`CodeView::spans`](symbios_canvas_protocol::CodeView::spans)): a line with no spans as one. It builds none, so
/// that a view past its cap is refused before it is made.
pub fn span_count(source: &Source, index: usize, tokens: &[Token]) -> usize {
    let mut count = 0;
    pieces(source, index, tokens, |_, _| count += 1);
    count.max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The coloured runs of `text` as `language` colours them: each run's words and class.
    fn runs(language: Language, text: &str) -> Vec<(&str, Class)> {
        tokens(language, text)
            .into_iter()
            .map(|token| (&text[token.start..token.end], token.class))
            .collect()
    }

    #[test]
    fn every_class_of_a_rust_sample_has_its_colour() {
        let text = r##"#![allow(dead_code)]
/// Doc of `Point`.
#[derive(Debug, Clone)]
pub struct Point<'a> { name: &'a str, x: f64 }

fn main() {
    let c = 'x'; let e = '\n'; let u = '\u{1F600}'; let b = b'q';
    let s = "say \"hi\""; let raw = r#"a "quoted" word"#; let bytes = b"\x00"; let rb = br"\d";
    let n = 0x_FF_u8 + 1_000 + 0b1010 + 0o17; let f = 1.5e-3_f64 + 2E10 + 7usize;
    'outer: loop { break 'outer; }
    println!("{}", Self::new(true, false, self, crate::x)); /* a /* nested */ comment */
    union Bits { a: u32 } let union = 1; vec![1]; x != y; r#type;
}
"##;
        let runs = runs(Language::Rust, text);
        let class_of = |words: &str| {
            runs.iter()
                .find(|(run, _)| *run == words)
                .map(|(_, class)| *class)
        };
        for (words, class) in [
            ("#![allow(dead_code)]", Class::Attribute),
            ("/// Doc of `Point`.", Class::Comment),
            ("#[derive(Debug, Clone)]", Class::Attribute),
            ("pub", Class::Keyword),
            ("struct", Class::Keyword),
            ("Point", Class::Type),
            ("'a", Class::Lifetime),
            ("fn", Class::Keyword),
            ("main", Class::Function),
            ("let", Class::Keyword),
            ("'x'", Class::String),
            ("'\\n'", Class::String),
            ("'\\u{1F600}'", Class::String),
            ("b'q'", Class::String),
            ("\"say \\\"hi\\\"\"", Class::String),
            ("r#\"a \"quoted\" word\"#", Class::String),
            ("b\"\\x00\"", Class::String),
            ("br\"\\d\"", Class::String),
            ("0x_FF_u8", Class::Number),
            ("1_000", Class::Number),
            ("0b1010", Class::Number),
            ("0o17", Class::Number),
            ("1.5e-3_f64", Class::Number),
            ("2E10", Class::Number),
            ("7usize", Class::Number),
            ("'outer", Class::Lifetime),
            ("loop", Class::Keyword),
            ("break", Class::Keyword),
            ("println!", Class::Function),
            ("vec!", Class::Function),
            ("Self", Class::Keyword),
            ("true", Class::Keyword),
            ("false", Class::Keyword),
            ("self", Class::Keyword),
            ("crate", Class::Keyword),
            ("/* a /* nested */ comment */", Class::Comment),
            ("union", Class::Keyword),
            ("Bits", Class::Type),
        ] {
            assert_eq!(class_of(words), Some(class), "{words}");
        }
        // `union` as a name, `x`, `!=`, a raw name and `f64` in a type place have no colour.
        assert_eq!(
            runs.iter().filter(|(run, _)| *run == "union").count(),
            1,
            "{runs:?}"
        );
        // A function called, not declared, has no colour either.
        for plain in [
            "new",
            "x",
            "y",
            "r#type",
            "type",
            "str",
            "f64",
            "u32",
            "dead_code",
        ] {
            assert_eq!(class_of(plain), None, "{plain}");
        }
    }

    #[test]
    fn what_is_left_open_runs_to_the_end_and_odd_input_never_stops_the_lexer() {
        for (text, last) in [
            ("let s = \"open", "\"open"),
            ("/* open /* deeper */ still", "/* open /* deeper */ still"),
            ("let r = r##\"open\"# still", "r##\"open\"# still"),
            ("// to the end", "// to the end"),
            ("#[open(attr", "#[open(attr"),
        ] {
            let runs = runs(Language::Rust, text);
            assert_eq!(runs.last().map(|(run, _)| *run), Some(last), "{text}");
        }
        for text in [
            "'",
            "'\\",
            "'\\\n'",
            "b'",
            "r#",
            "r#\"",
            "br#",
            "0x",
            "1e",
            "1.",
            "#",
            "#!",
            "#![",
            "\\",
            "\"\\",
            "'a",
            "fn",
            "é'ü'",
            "'é'",
            "\u{1F600}!",
            "0b2",
            "x!",
            "''",
        ] {
            for language in [
                Language::Rust,
                Language::C,
                Language::Python,
                Language::Shell,
                Language::Json,
            ] {
                let found = tokens(language, text);
                for pair in found.windows(2) {
                    assert!(
                        pair[0].end <= pair[1].start,
                        "{text:?} {language:?}: {found:?}"
                    );
                }
                for token in &found {
                    assert!(
                        token.start < token.end && token.end <= text.len(),
                        "{text:?}: {token:?}"
                    );
                    assert!(text.is_char_boundary(token.start) && text.is_char_boundary(token.end));
                }
            }
        }
        assert_eq!(runs(Language::Rust, "'é'"), [("'é'", Class::String)]);
        assert_eq!(runs(Language::Rust, "'\\'"), []);
    }

    #[test]
    fn other_languages_colour_their_strings_numbers_and_comments_only() {
        assert_eq!(
            runs(
                Language::Python,
                "x = f'{a}' + \"\"\"two\nlines\"\"\" # it's 3\nif 2: pass"
            ),
            [
                ("f'{a}'", Class::String),
                ("\"\"\"two\nlines\"\"\"", Class::String),
                ("# it's 3", Class::Comment),
                ("2", Class::Number),
            ]
        );
        assert_eq!(
            runs(Language::Shell, "echo it's $# \"a\" # done\nx=${#y}"),
            [("\"a\"", Class::String), ("# done", Class::Comment)]
        );
        assert_eq!(
            runs(
                Language::C,
                "int main() { /* c */ return 'a' + 0x1F; } // end"
            ),
            [
                ("/* c */", Class::Comment),
                ("'a'", Class::String),
                ("0x1F", Class::Number),
                ("// end", Class::Comment),
            ]
        );
        assert_eq!(
            runs(
                Language::Json,
                "{\"a\": [1.5e3, -2, true, null], \"b'\": \"x # y\"}"
            ),
            [
                ("\"a\"", Class::String),
                ("1.5e3", Class::Number),
                ("2", Class::Number),
                ("\"b'\"", Class::String),
                ("\"x # y\"", Class::String),
            ]
        );
        assert_eq!(
            runs(Language::Yaml, "key: it's 'quoted' # note\nurl: a#b"),
            [("'quoted'", Class::String), ("# note", Class::Comment)]
        );
    }

    #[test]
    fn a_raw_string_of_many_hashes_is_read_in_one_pass_and_past_255_hashes_none_opens() {
        let hashes = "#".repeat(MAX_RAW_HASHES);
        // Every `"` but the last is followed by another `"`, not by the 255 `#` that close the string.
        let quotes = format!("r{hashes}\"{}{hashes};", "\"".repeat(200_000));
        let opener = format!("let s = r{}\"x\";", "#".repeat(300_000));
        // A `"` followed by fewer `#` than close the string, again and again.
        let near = format!(
            "r{hashes}\"{}\"{hashes}",
            format!("\"{}", "#".repeat(254)).repeat(2_000)
        );

        for (text, expected) in [
            (&quotes, vec![(&quotes[..quotes.len() - 1], Class::String)]),
            (
                &opener,
                vec![("let", Class::Keyword), ("\"x\"", Class::String)],
            ),
            (&near, vec![(near.as_str(), Class::String)]),
        ] {
            let started = std::time::Instant::now();
            let found = runs(Language::Rust, text);
            let took = started.elapsed();

            assert_eq!(found, expected, "{}", &text[..40]);
            assert!(
                took < std::time::Duration::from_millis(500),
                "{took:?} for {} bytes",
                text.len()
            );
        }
        // At the cap a raw string opens, as Rust opens it.
        let most = format!("r{hashes}\"a\"{hashes}");
        assert_eq!(
            runs(Language::Rust, &most),
            [(most.as_str(), Class::String)]
        );
    }

    #[test]
    fn outside_rust_and_a_shell_a_string_ends_at_its_lines_end() {
        assert_eq!(
            runs(Language::JavaScript, "s.replace(/[\"]/g, \"\")\nlet n = 1;"),
            [
                ("\"]/g, \"", Class::String),
                ("\")", Class::String),
                ("1", Class::Number),
            ]
        );
        assert_eq!(
            runs(Language::Python, "x = \"oops\ny = 'it\nz = 3 # done"),
            [
                ("\"oops", Class::String),
                ("'it", Class::String),
                ("3", Class::Number),
                ("# done", Class::Comment),
            ]
        );
        // A `\` before the line end carries the string on, as these languages read it.
        assert_eq!(
            runs(Language::C, "s = \"a\\\nb\"; 2"),
            [("\"a\\\nb\"", Class::String), ("2", Class::Number)]
        );
        // A shell's string, and Rust's, may span lines.
        assert_eq!(
            runs(Language::Shell, "echo \"two\nlines\" # end"),
            [("\"two\nlines\"", Class::String), ("# end", Class::Comment)]
        );
        assert_eq!(
            runs(Language::Rust, "\"two\nlines\" 1"),
            [("\"two\nlines\"", Class::String), ("1", Class::Number)]
        );
    }

    #[test]
    fn a_lines_span_count_is_what_its_words_hold_a_line_without_spans_as_one() {
        let source = Source::of(
            "#[derive(Debug)]\nfn main() {\n\n    let s = \"a\"; /* open\n\nstill */ x\n    plain();\n}",
        );
        let found = tokens(Language::Rust, &source.text);

        for index in 0..source.len() {
            let built = match line_words(&source, index, &found) {
                LineWords::Text(_) => 1,
                LineWords::Spans(spans) => spans.len().max(1),
            };
            assert_eq!(span_count(&source, index, &found), built, "line {index}");
        }
        assert_eq!(
            span_count(&source, 3, &found),
            6,
            "{:?}",
            line_words(&source, 3, &found)
        );
    }

    #[test]
    fn a_files_language_is_its_extensions_whatever_its_case() {
        for (name, language) in [
            ("main.rs", Some(Language::Rust)),
            ("MAIN.RS", Some(Language::Rust)),
            ("a.h", Some(Language::C)),
            ("a.HPP", Some(Language::Cpp)),
            ("a.tsx", Some(Language::TypeScript)),
            ("a.zsh", Some(Language::Shell)),
            ("a.yml", Some(Language::Yaml)),
            ("a.json", Some(Language::Json)),
            ("a.md", None),
            ("Makefile", None),
            (".rs", None),
        ] {
            assert_eq!(Language::of(Path::new(name)), language, "{name}");
        }
    }

    #[test]
    fn a_lines_words_are_cut_from_the_runs_that_cross_it() {
        let source = Source::of("let a = 1; /* one\ntwo */ b\nplain");
        let found = tokens(Language::Rust, &source.text);

        assert_eq!(
            line_words(&source, 0, &found),
            LineWords::Spans(vec![
                Class::Keyword.span("let"),
                Span::plain(" a = "),
                Class::Number.span("1"),
                Span::plain("; "),
                Class::Comment.span("/* one"),
            ])
        );
        assert_eq!(
            line_words(&source, 1, &found),
            LineWords::Spans(vec![Class::Comment.span("two */"), Span::plain(" b")])
        );
        assert_eq!(
            line_words(&source, 2, &found),
            LineWords::Text("plain".to_owned())
        );
    }
}
