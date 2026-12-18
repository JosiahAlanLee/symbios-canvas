//! `canvas diff`: what changed from one file to another, as a code view of a diff on a board: hunks of the lines
//! removed and added, with lines of context around them, in the kit's colours.
//!
//! The diff is the kit's own ([`script`]): the lines both files start and end with are taken off, and the rest is
//! diffed with Myers' algorithm, which finds the fewest lines removed and added. It keeps one array a step, so its
//! memory grows with the square of the lines changed: past [`MAX_EDITS`] lines removed and added, or past
//! [`MAX_WORK`] lines compared, it stops, and the changed middle shows whole, its old lines removed, then its new
//! ones added.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::ops::Range;
use std::path::Path;

use serde_json::{Map, Value, json};
use symbios_canvas_protocol::{
    Code, CodeLine, CodeView, ColorName, Failure, Id, LineChange, MAX_CODE_LINES, Span,
};

use super::Written;
use super::code::{check_spans, fits, line};
use super::colour::{self, Language};
use super::show::item_id;
use super::source::{self, Source};
use crate::Env;
use crate::commands::{SESSION, SNAPSHOT};
use crate::words::{Takes, Words, id, refused};

/// What `canvas diff` takes.
pub const TAKES: Takes = Takes {
    name: "diff",
    usage: "canvas diff <old> <new> [--context <n>] [--board <board>] [--title <title>] [--transient] [--snapshot \
            <path>] [--session <session>]",
    arguments: &["<old>", "<new>"],
    values: &["context", "board", "title", SNAPSHOT, SESSION],
    flags: &["transient"],
    repeats: &[],
};

/// What `canvas diff` does, as `canvas help` says it.
pub const DOES: &str = "show what changed from the file <old> to the file <new> on a board, as a code view of a \
                        diff: hunks of the lines removed, tinted red with -, and added, tinted green with +, each \
                        line with its number in the old file and in the new one, and --context lines both files \
                        have around each change, 3 when not given, 0 to 1000. Hunks at most twice the context \
                        apart are one, as in a unified diff. Both files are read as `canvas code` reads one, and \
                        coloured by the new file's extension as it colours one, each file whole; their lines are \
                        compared as they are, only \\n and \\r\\n made alike and a byte order mark at the start \
                        dropped, so a tab made spaces shows as a line removed and one added that look alike. The \
                        diff finds the fewest lines removed and added; past 2000 of them it shows the changed part \
                        whole, its old lines removed, then its new ones added, and says `whole`. The board, `diff` \
                        unless --board names another, becomes this one item and nothing else, with --title as its \
                        title, and its tab comes to the front inside the canvas. The item's id is made of the new \
                        file's name as `canvas show` makes it, and its title is \"<old name> -> <new name>\", the \
                        paths as given when the names are the same. Two files with the same lines show a text that \
                        says so, and whether they differ only in their line ends or a byte order mark. The answer \
                        adds `diff`: the `old` and `new` paths, the item, how many lines were `added` and \
                        `removed`, how many `hunks`, whether the files have the `same` lines, whether they are \
                        `identical`, byte for byte, and whether the diff is `whole`; with --snapshot <path>, the \
                        board is drawn to that file once it is applied, as for `board apply`. A change of more \
                        than 20000 lines, a diff of more than 20000 lines with its context, or one past the caps \
                        of a code view, is `bad_arguments`, and nothing is sent. \
                        With --transient, the board's revision is a refresh, not history, as `board apply \
                        --transient` makes it";

/// An example of `canvas diff`, as a shell takes it.
pub const EXAMPLE: &str = "canvas diff before/main.rs src/main.rs --context 5";

/// The board `canvas diff` puts its view on when `--board` names none.
pub const BOARD: &str = "diff";

/// The lines of context around each change when `--context` gives none.
pub const CONTEXT: usize = 3;

/// The most lines of context `--context` gives.
pub const MAX_CONTEXT: usize = 1000;

/// The most lines removed and added that the diff finds the fewest of; past them, the changed middle shows whole. Its
/// steps keep at most `(MAX_EDITS + 1)²` numbers of 4 bytes, 15.3 MiB.
pub const MAX_EDITS: usize = 2000;

/// The most comparisons of two lines the diff makes; past them, the changed middle shows whole. Two files of 20000
/// lines each never reach it within [`MAX_EDITS`]: it bounds the time for files of far more lines.
pub const MAX_WORK: u64 = 250_000_000;

/// The board `canvas diff` applies: the one `--board` names, or [`BOARD`].
pub fn board(words: &Words) -> Result<Id, Failure> {
    id("board", words.value("board").unwrap_or(BOARD))
}

/// One line of a diff: one both files have, at its index in each, from 0; one only the old file has; or one only the
/// new file has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// A line both files have: its index in the old file and in the new one.
    Same(usize, usize),
    /// A line only the old file has: its index there.
    Removed(usize),
    /// A line only the new file has: its index there.
    Added(usize),
}

/// A diff: every line of both files in order, each [`Op`]; in each run of changes, the lines removed come before
/// those added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    /// The lines.
    pub ops: Vec<Op>,
    /// Whether the changed middle shows whole, as removed then added, as the diff stopped past [`MAX_EDITS`] or
    /// [`MAX_WORK`].
    pub whole: bool,
}

/// The diff from `old` to `new`: the lines both start and end with taken off, and the rest diffed with Myers'
/// algorithm, which finds the fewest lines removed and added, as long as they are at most `most` and the lines
/// compared at most [`MAX_WORK`]; past either, the rest shows whole.
pub fn script<T: Eq + Hash>(old: &[T], new: &[T], most: usize) -> Script {
    let prefix = old
        .iter()
        .zip(new)
        .take_while(|(one, other)| one == other)
        .count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(one, other)| one == other)
        .count();
    let (old_end, new_end) = (old.len() - suffix, new.len() - suffix);
    // Each line as a number, the same for the same line, so that a comparison costs one.
    let mut numbers: HashMap<&T, u32> = HashMap::new();
    let mut number = |line| {
        let next = u32::try_from(numbers.len()).unwrap_or(u32::MAX);
        *numbers.entry(line).or_insert(next)
    };
    let one: Vec<u32> = old[prefix..old_end].iter().map(&mut number).collect();
    let other: Vec<u32> = new[prefix..new_end].iter().map(&mut number).collect();
    let (middle, whole) = match myers(&one, &other, most) {
        Some(middle) => (middle, false),
        None => (
            (0..one.len())
                .map(Op::Removed)
                .chain((0..other.len()).map(Op::Added))
                .collect(),
            true,
        ),
    };
    let mut ops: Vec<Op> = (0..prefix).map(|at| Op::Same(at, at)).collect();
    ops.extend(middle.into_iter().map(|op| match op {
        Op::Same(at_old, at_new) => Op::Same(prefix + at_old, prefix + at_new),
        Op::Removed(at) => Op::Removed(prefix + at),
        Op::Added(at) => Op::Added(prefix + at),
    }));
    ops.extend((0..suffix).map(|back| Op::Same(old_end + back, new_end + back)));
    removed_first(&mut ops);
    Script { ops, whole }
}

/// Puts the lines removed before those added in each run of changes, which keeps the diff as short and as right.
fn removed_first(ops: &mut [Op]) {
    for run in ops.split_mut(|op| matches!(op, Op::Same(..))) {
        run.sort_by_key(|op| matches!(op, Op::Added(_)));
    }
}

/// The step on to diagonal `k` at step `d` of Myers' algorithm, from the furthest points `before` reached on the
/// diagonals of step `d - 1`, of `n` old lines and `m` new ones: whether it comes down, adding a line, from diagonal
/// `k + 1`, or right, removing one, from `k - 1`, and the old line it reaches; none when neither stays within the
/// lines. A point not reached is -1.
fn step(before: impl Fn(isize) -> i32, k: isize, d: isize, n: i32, m: i32) -> Option<(bool, i32)> {
    let right = (k != -d)
        .then(|| before(k - 1))
        .filter(|x| *x >= 0 && *x < n)
        .map(|x| x + 1);
    let down = (k != d)
        .then(|| before(k + 1))
        .filter(|x| *x >= 0 && (*x as isize - (k + 1)) < m as isize);
    match (down, right) {
        (Some(down), Some(right)) if down >= right => Some((true, down)),
        (_, Some(right)) => Some((false, right)),
        (Some(down), None) => Some((true, down)),
        (None, None) => None,
    }
}

/// Myers' diff of `old` and `new`, each line a number, as long as it removes and adds at most `most` lines and
/// compares at most [`MAX_WORK`]: the furthest point reached on each diagonal, kept for each step, read back from
/// the end.
fn myers(old: &[u32], new: &[u32], most: usize) -> Option<Vec<Op>> {
    let (n, m) = (
        i32::try_from(old.len()).ok()?,
        i32::try_from(new.len()).ok()?,
    );
    let most = isize::try_from(most).ok()?.min(n as isize + m as isize);
    // The furthest old line reached on each diagonal k, -most - 1 to most + 1, at `k + offset`.
    let offset = most + 1;
    let mut reached = vec![-1_i32; usize::try_from(2 * most + 3).ok()?];
    let at = |k: isize| usize::try_from(k + offset).unwrap_or(0);
    let mut steps: Vec<Vec<i32>> = Vec::new();
    let mut work = 0_u64;
    for d in 0..=most {
        let mut done = false;
        for k in (-d..=d).step_by(2) {
            let start = if d == 0 {
                Some(0)
            } else {
                step(|k| reached[at(k)], k, d, n, m).map(|(_, x)| x)
            };
            let Some(mut x) = start else {
                reached[at(k)] = -1;
                continue;
            };
            let mut y = x as isize - k;
            if y < 0 || y > m as isize {
                reached[at(k)] = -1;
                continue;
            }
            while x < n && (y as i32) < m && old[x as usize] == new[y as usize] {
                x += 1;
                y += 1;
                work += 1;
            }
            reached[at(k)] = x;
            if x == n && y == m as isize {
                done = true;
                break;
            }
        }
        steps.push(reached[at(-d)..=at(d)].to_vec());
        if done {
            return Some(back(&steps, n, m));
        }
        if work > MAX_WORK {
            return None;
        }
    }
    None
}

/// The diff read back from the end along the steps Myers' algorithm kept, each the furthest points of its diagonals,
/// `-d` to `d`, at step `d`.
fn back(steps: &[Vec<i32>], n: i32, m: i32) -> Vec<Op> {
    let mut ops = Vec::new();
    let (mut x, mut y) = (n as isize, m as isize);
    for d in (1..steps.len() as isize).rev() {
        let before = &steps[(d - 1) as usize];
        let k = x - y;
        let read = |k: isize| {
            usize::try_from(k + d - 1)
                .ok()
                .and_then(|at| before.get(at))
                .copied()
                .unwrap_or(-1)
        };
        let Some((down, start)) = step(read, k, d, n, m) else {
            break;
        };
        let start = start as isize;
        while x > start {
            x -= 1;
            y -= 1;
            ops.push(Op::Same(x as usize, y as usize));
        }
        if down {
            y -= 1;
            ops.push(Op::Added(y as usize));
        } else {
            x -= 1;
            ops.push(Op::Removed(x as usize));
        }
    }
    while x > 0 && y > 0 {
        x -= 1;
        y -= 1;
        ops.push(Op::Same(x as usize, y as usize));
    }
    ops.reverse();
    ops
}

/// The hunks of `ops`: each change with `context` lines around it, those of changes no more than twice `context`
/// lines apart in one, as a unified diff's are; each a range of `ops`.
pub fn hunks(ops: &[Op], context: usize) -> Vec<Range<usize>> {
    let mut hunks: Vec<Range<usize>> = Vec::new();
    for (at, op) in ops.iter().enumerate() {
        if matches!(op, Op::Same(..)) {
            continue;
        }
        let (start, end) = (
            at.saturating_sub(context),
            (at + 1 + context).min(ops.len()),
        );
        match hunks.last_mut() {
            Some(last) if start <= last.end => last.end = last.end.max(end),
            _ => hunks.push(start..end),
        }
    }
    hunks
}

/// What `canvas diff` writes from its words, with the files they name read in `env`: one item, a code view of the
/// diff's hunks, or a styled text that says the files have the same lines, and whether only their line ends or a byte
/// order mark differ; `--title` as the board's title, when it
/// is given; the board's tab brought to the front; and `diff` added to the answer.
pub fn write(words: &Words, env: &Env) -> Result<Written, Failure> {
    let (old_path, new_path) = (words.argument(0), words.argument(1));
    let context = match words.value("context") {
        None => CONTEXT,
        Some(word) => word
            .bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| word.parse::<usize>().ok())
            .flatten()
            .filter(|context| *context <= MAX_CONTEXT)
            .ok_or_else(|| {
                refused(
                    &TAKES,
                    format!(
                        "`--context` is a number of lines from 0 to {MAX_CONTEXT}, not `{word}`"
                    ),
                )
            })?,
    };
    let old_text = source::read_text(old_path, &TAKES, env)?;
    let new_text = source::read_text(new_path, &TAKES, env)?;
    let identical = old_text == new_text;
    // The lines as they are, so that a tab made spaces is a change; tabs are made spaces only for what is shown.
    let (old_lines, new_lines) = (source::raw_lines(&old_text), source::raw_lines(&new_text));
    let Script { ops, whole } = script(&old_lines, &new_lines, MAX_EDITS);
    let removed = ops.iter().filter(|op| matches!(op, Op::Removed(_))).count();
    let added = ops.iter().filter(|op| matches!(op, Op::Added(_))).count();
    let same = removed == 0 && added == 0;
    let hunks = hunks(&ops, context);
    let item = item_id(Path::new(new_path), &mut HashSet::new())?;
    let (old_name, new_name) = (source::name(old_path), source::name(new_path));
    let title = if old_name == new_name {
        format!("{old_path} -> {new_path}")
    } else {
        format!("{old_name} -> {new_name}")
    };
    let content = if same {
        let says = if identical {
            "The two files are the same."
        } else {
            "The two files have the same lines; they differ only in their line ends or a byte order mark."
        };
        json!({"kind": "styled", "spans": [
            Span {
                color: Some(ColorName::Gray.name().to_owned()),
                italic: true,
                ..Span::plain(says)
            }
        ]})
    } else {
        let changed = added + removed;
        if changed > MAX_CODE_LINES {
            return Err(Failure::new(
                Code::BadArguments,
                format!(
                    "the change removes {removed} lines and adds {added}, {changed} in all, and a code view shows at \
                     most {MAX_CODE_LINES}: the change is too large to show"
                ),
                "diff smaller files, or copy the ranges of lines to compare to files of their own and diff those",
            ));
        }
        let shown: usize = hunks.iter().map(ExactSizeIterator::len).sum();
        if shown > MAX_CODE_LINES {
            return Err(refused(
                &TAKES,
                format!(
                    "the diff shows {shown} lines, and a code view shows at most {MAX_CODE_LINES}: give a smaller \
                     --context, now {context}"
                ),
            ));
        }
        let (old, new) = (Source::of(&old_text), Source::of(&new_text));
        let language = Language::of(Path::new(new_path));
        let tokens = |source: &Source| {
            language.map_or_else(Vec::new, |language| colour::tokens(language, &source.text))
        };
        let (old_tokens, new_tokens) = (tokens(&old), tokens(&new));
        let sources = [&old, &new];
        let tokens = [old_tokens.as_slice(), new_tokens.as_slice()];
        let smaller = format!("give a smaller --context, now {context}, or diff smaller files");
        // Counted before any line is built, so that a diff past the cap costs no more than its tokens.
        check_spans(shown_spans(&ops, &hunks, sources, tokens), &smaller)?;
        fits(view(&ops, &hunks, sources, tokens), &smaller)?
    };
    let mut document = Map::new();
    if let Some(title) = words.value("title") {
        document.insert("title".to_owned(), json!(title));
    }
    document.insert(
        "items".to_owned(),
        json!([{"id": item, "title": title, "content": content}]),
    );
    let diff = json!({
        "old": old_path,
        "new": new_path,
        "item": item,
        "added": added,
        "removed": removed,
        "hunks": hunks.len(),
        "same": same,
        "identical": identical,
        "whole": whole,
    });
    Ok(Written {
        document: Value::Object(document),
        show: true,
        reset_state: false,
        wait: None,
        adds: Map::from_iter([("diff".to_owned(), diff)]),
    })
}

/// How many spans the code view of the diff `ops` in its `hunks` holds ([`view`]), as
/// [`CodeView::spans`](symbios_canvas_protocol::CodeView::spans) counts them, without building it: each line shown
/// counted in the colours of its side.
fn shown_spans(
    ops: &[Op],
    hunks: &[Range<usize>],
    sources: [&Source; 2],
    tokens: [&[colour::Token]; 2],
) -> usize {
    let [old, new] = sources;
    let [old_tokens, new_tokens] = tokens;
    hunks
        .iter()
        .flat_map(|hunk| &ops[hunk.clone()])
        .map(|op| match *op {
            Op::Same(_, index) | Op::Added(index) => colour::span_count(new, index, new_tokens),
            Op::Removed(index) => colour::span_count(old, index, old_tokens),
        })
        .sum()
}

/// The code view of the diff `ops` in its `hunks`, of the files `sources`, old and new, in the colours `tokens` give
/// each: a line both have in the new file's, a removed one in the old file's, an added one in the new file's. The
/// first line of each hunk gives its numbers in both files.
fn view(
    ops: &[Op],
    hunks: &[Range<usize>],
    sources: [&Source; 2],
    tokens: [&[colour::Token]; 2],
) -> CodeView {
    let [old, new] = sources;
    let [old_tokens, new_tokens] = tokens;
    let mut lines = Vec::new();
    // The lines of each file before each op, counted on as the ops pass.
    let (mut old_seen, mut new_seen, mut passed) = (0, 0, 0);
    for hunk in hunks {
        for op in &ops[passed..hunk.start] {
            old_seen += usize::from(!matches!(op, Op::Added(_)));
            new_seen += usize::from(!matches!(op, Op::Removed(_)));
        }
        for (at, op) in ops[hunk.clone()].iter().enumerate() {
            let mut shown: CodeLine = match *op {
                Op::Same(_, index) => line(new, index, new_tokens),
                Op::Removed(index) => CodeLine {
                    change: Some(LineChange::Removed),
                    ..line(old, index, old_tokens)
                },
                Op::Added(index) => CodeLine {
                    change: Some(LineChange::Added),
                    ..line(new, index, new_tokens)
                },
            };
            if at == 0 {
                shown.old = Some(old_seen as u64 + 1);
                shown.new = Some(new_seen as u64 + 1);
            }
            old_seen += usize::from(!matches!(op, Op::Added(_)));
            new_seen += usize::from(!matches!(op, Op::Removed(_)));
            lines.push(shown);
        }
        passed = hunk.end;
    }
    CodeView {
        lines,
        first: 1,
        diff: true,
        marks: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::tests::TestDir;

    /// A random number maker of its own, xorshift, so that each run makes the same numbers.
    struct Random(u64);

    impl Random {
        /// A number below `below`.
        fn below(&mut self, below: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % below as u64) as usize
        }
    }

    /// The length of the longest run of lines `old` and `new` have in common, in order, by the plain table of their
    /// prefixes.
    fn common(old: &[u8], new: &[u8]) -> usize {
        let mut table = vec![vec![0; new.len() + 1]; old.len() + 1];
        for (at, one) in old.iter().enumerate() {
            for (to, other) in new.iter().enumerate() {
                table[at + 1][to + 1] = if one == other {
                    table[at][to] + 1
                } else {
                    table[at][to + 1].max(table[at + 1][to])
                };
            }
        }
        table[old.len()][new.len()]
    }

    /// Whether `ops` are a diff of `old` and `new`: they pass every old line in order once, as the same or removed,
    /// and every new line once, as the same or added; a line the same in both is; and in each run of changes, the
    /// removed lines come first. So the old lines, with the removed ones taken out and the added ones put in, give
    /// the new.
    fn is_diff(ops: &[Op], old: &[u8], new: &[u8]) -> bool {
        let olds: Vec<usize> = ops
            .iter()
            .filter_map(|op| match op {
                Op::Same(at, _) | Op::Removed(at) => Some(*at),
                Op::Added(_) => None,
            })
            .collect();
        let made: Vec<u8> = ops
            .iter()
            .filter_map(|op| match op {
                Op::Same(_, at) | Op::Added(at) => Some(new[*at]),
                Op::Removed(_) => None,
            })
            .collect();
        let alike = ops.iter().all(|op| match op {
            Op::Same(one, other) => old[*one] == new[*other],
            _ => true,
        });
        let removed_first = ops
            .windows(2)
            .all(|pair| !matches!(pair, [Op::Added(_), Op::Removed(_)]));
        olds == (0..old.len()).collect::<Vec<_>>() && made == new && alike && removed_first
    }

    #[test]
    fn the_diff_removes_and_adds_as_few_lines_as_a_plain_table_says_and_gives_the_new_lines() {
        let mut random = Random(0x9e37_79b9_7f4a_7c15);
        for round in 0..4000 {
            let letters = 1 + random.below(4);
            let old: Vec<u8> = (0..random.below(14))
                .map(|_| random.below(letters) as u8)
                .collect();
            let new: Vec<u8> = (0..random.below(14))
                .map(|_| random.below(letters) as u8)
                .collect();

            let Script { ops, whole } = script(&old, &new, MAX_EDITS);
            let changed = ops.iter().filter(|op| !matches!(op, Op::Same(..))).count();

            assert!(!whole, "{round}: {old:?} {new:?}");
            assert!(
                is_diff(&ops, &old, &new),
                "{round}: {old:?} {new:?}: {ops:?}"
            );
            assert_eq!(
                changed,
                old.len() + new.len() - 2 * common(&old, &new),
                "{round}: {old:?} {new:?}: {ops:?}"
            );

            // Past a cap of 3, the middle shows whole, and still gives the new lines.
            let capped = script(&old, &new, 3);
            assert_eq!(capped.whole, changed > 3, "{round}: {old:?} {new:?}");
            assert!(is_diff(&capped.ops, &old, &new), "{round}: {capped:?}");
        }
    }

    #[test]
    fn past_two_thousand_lines_removed_and_added_the_changed_middle_shows_whole_between_what_both_keep()
     {
        let lines = |prefix: &str, count: usize| -> Vec<String> {
            let mut lines = vec!["head".to_owned()];
            lines.extend((0..count).map(|at| format!("{prefix}{at}")));
            lines.push("tail".to_owned());
            lines
        };

        let at_most = script(&lines("a", 1000), &lines("b", 1000), MAX_EDITS);
        let past = script(&lines("a", 1001), &lines("b", 1001), MAX_EDITS);

        assert!(!at_most.whole);
        assert_eq!(at_most.ops.len(), 2002);
        assert!(past.whole);
        assert_eq!(past.ops.len(), 2004);
        assert_eq!(past.ops[0], Op::Same(0, 0));
        assert_eq!(past.ops[1], Op::Removed(1));
        assert_eq!(past.ops[1001], Op::Removed(1001));
        assert_eq!(past.ops[1002], Op::Added(1));
        assert_eq!(past.ops[2003], Op::Same(1002, 1002));
    }

    #[test]
    fn changes_at_most_twice_the_context_apart_share_a_hunk() {
        let ops = |marks: &str| -> Vec<Op> {
            marks
                .bytes()
                .enumerate()
                .map(|(at, mark)| {
                    if mark == b'=' {
                        Op::Same(at, at)
                    } else {
                        Op::Removed(at)
                    }
                })
                .collect()
        };
        // Two changes with four lines both have between them.
        let two = ops("==-====-==");

        assert_eq!(hunks(&two, 0), [2..3, 7..8]);
        assert_eq!(hunks(&two, 1), [1..4, 6..9]);
        assert_eq!(
            hunks(&two, 2),
            vec![0..10],
            "four lines apart, twice the context: one hunk"
        );
        assert_eq!(hunks(&two, 3), vec![0..10]);
        assert_eq!(hunks(&ops("===="), 3), Vec::<Range<usize>>::new());
        assert_eq!(hunks(&ops("-"), 1000), vec![0..1]);
    }

    /// `line` read as `canvas diff` reads its words.
    fn words(line: &[&str]) -> Words {
        let line: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
        Words::read(&TAKES, &line).unwrap()
    }

    /// The files `old` and `new` written in `dir` as `old_name` and `new_name`, and what `canvas diff` writes for them
    /// with `more` words.
    fn diffed(
        dir: &TestDir,
        [old_name, new_name]: [&str; 2],
        [old, new]: [&str; 2],
        more: &[&str],
    ) -> Result<Written, Failure> {
        let (old_path, new_path) = (dir.join(old_name), dir.join(new_name));
        std::fs::create_dir_all(old_path.parent().unwrap()).unwrap();
        std::fs::create_dir_all(new_path.parent().unwrap()).unwrap();
        std::fs::write(&old_path, old).unwrap();
        std::fs::write(&new_path, new).unwrap();
        let mut line = vec![old_path.to_str().unwrap(), new_path.to_str().unwrap()];
        line.extend(more);
        write(&words(&line), &Env::default())
    }

    /// The lines `l1` to `l20`, with those at `changed` (from 1) in upper case.
    fn twenty(changed: &[usize]) -> String {
        (1..=20)
            .map(|at| {
                if changed.contains(&at) {
                    format!("L{at}\n")
                } else {
                    format!("l{at}\n")
                }
            })
            .collect()
    }

    #[test]
    fn each_hunk_starts_with_its_numbers_in_both_files_and_has_the_context_asked_for() {
        let dir = TestDir::new("diff-hunks");
        let (old, new) = (twenty(&[]), twenty(&[5, 16]));
        let lines = |context: &str| {
            let written = diffed(
                &dir,
                ["old.txt", "new.txt"],
                [&old, &new],
                &["--context", context],
            )
            .unwrap();
            (
                written.document["items"][0]["content"].clone(),
                written.adds["diff"].clone(),
            )
        };

        let (three, said) = lines("3");
        let (none, _) = lines("0");
        let (five, five_said) = lines("5");
        let (default, _) = {
            let written = diffed(&dir, ["old.txt", "new.txt"], [&old, &new], &[]).unwrap();
            (written.document["items"][0]["content"].clone(), ())
        };

        assert_eq!(
            three,
            json!({"kind": "code", "diff": true, "lines": [
                {"text": "l2", "old": 2, "new": 2}, "l3", "l4",
                {"text": "l5", "change": "removed"}, {"text": "L5", "change": "added"},
                "l6", "l7", "l8",
                {"text": "l13", "old": 13, "new": 13}, "l14", "l15",
                {"text": "l16", "change": "removed"}, {"text": "L16", "change": "added"},
                "l17", "l18", "l19"
            ]})
        );
        assert_eq!(default, three, "3 lines of context when none is given");
        assert_eq!(
            said,
            json!({
                "old": dir.join("old.txt").to_str().unwrap(), "new": dir.join("new.txt").to_str().unwrap(),
                "item": "new", "added": 2, "removed": 2, "hunks": 2, "same": false, "identical": false,
                "whole": false
            })
        );
        assert_eq!(
            none["lines"],
            json!([
                {"text": "l5", "change": "removed", "old": 5, "new": 5}, {"text": "L5", "change": "added"},
                {"text": "l16", "change": "removed", "old": 16, "new": 16}, {"text": "L16", "change": "added"}
            ])
        );
        // Ten lines apart, twice the context of 5: one hunk, from the first line to the last.
        assert_eq!(five_said["hunks"], 1);
        assert_eq!(five["lines"].as_array().unwrap().len(), 22);
        assert_eq!(five["lines"][0], json!({"text": "l1", "old": 1, "new": 1}));
    }

    #[test]
    fn a_hunk_that_starts_with_an_added_line_gives_the_number_the_old_file_counts_on_from() {
        let dir = TestDir::new("diff-added");

        let written = diffed(
            &dir,
            ["a.txt", "b.txt"],
            ["a\nb\nc\n", "a\nb\nX\nc\n"],
            &["--context", "0"],
        )
        .unwrap();

        assert_eq!(
            written.document["items"][0]["content"]["lines"],
            json!([{"text": "X", "change": "added", "old": 3, "new": 3}])
        );
    }

    #[test]
    fn files_with_the_same_lines_show_a_text_that_says_so() {
        let dir = TestDir::new("diff-same");

        // A line end of another kind, or none after the last line, leaves the lines the same.
        let written = diffed(
            &dir,
            ["one/x.rs", "two/x.rs"],
            ["fn a() {}\r\n", "fn a() {}"],
            &[],
        )
        .unwrap();

        let item = &written.document["items"][0];
        assert_eq!(item["id"], "x");
        assert_eq!(
            item["title"],
            format!(
                "{} -> {}",
                dir.join("one/x.rs").display(),
                dir.join("two/x.rs").display()
            ),
            "the paths, as the names are the same"
        );
        assert_eq!(item["content"]["kind"], "styled");
        assert!(
            item["content"]["spans"][0]["text"]
                .as_str()
                .unwrap()
                .contains("same lines"),
            "{item}"
        );
        assert_eq!(
            (
                &written.adds["diff"]["same"],
                &written.adds["diff"]["hunks"],
                &written.adds["diff"]["added"]
            ),
            (&json!(true), &json!(0), &json!(0))
        );
    }

    #[test]
    fn the_raw_lines_are_compared_and_only_line_ends_and_a_byte_order_mark_are_made_alike() {
        let dir = TestDir::new("diff-raw");
        let said = |old: &str, new: &str| {
            let written = diffed(&dir, ["a.txt", "b.txt"], [old, new], &[]).unwrap();
            let words = written.document["items"][0]["content"]["spans"][0]["text"].clone();
            let diff = &written.adds["diff"];
            (diff["same"].clone(), diff["identical"].clone(), words)
        };
        let alike = json!("The two files are the same.");
        let ends = json!(
            "The two files have the same lines; they differ only in their line ends or a byte order mark."
        );

        for (old, new, same, identical, words) in [
            ("fn a() {}\n", "fn a() {}\n", true, true, &alike),
            ("", "", true, true, &alike),
            ("a\r\nb\r\n", "a\nb\n", true, false, &ends),
            ("a\nb", "a\nb\n", true, false, &ends),
            ("\u{feff}a\n", "a\n", true, false, &ends),
            ("\tx\n", "    x\n", false, false, &Value::Null),
            ("a\rb\n", "a b\n", false, false, &Value::Null),
            ("a\r", "a", false, false, &Value::Null),
        ] {
            assert_eq!(
                said(old, new),
                (json!(same), json!(identical), words.clone()),
                "{old:?} -> {new:?}"
            );
        }
        // A tab made spaces shows as a line removed and one added that look alike, as the old file's tab is shown.
        let written = diffed(&dir, ["a.txt", "b.txt"], ["\tx\n", "    x\n"], &[]).unwrap();
        assert_eq!(
            written.document["items"][0]["content"]["lines"],
            json!([
                {"text": "    x", "change": "removed", "old": 1, "new": 1},
                {"text": "    x", "change": "added"}
            ])
        );
    }

    #[test]
    fn an_empty_file_has_no_lines_so_a_diff_from_or_to_one_shows_only_the_other_files_lines() {
        let dir = TestDir::new("diff-empty");
        let diff = |[old, new]: [&str; 2]| {
            let written = diffed(&dir, ["a.txt", "b.txt"], [old, new], &[]).unwrap();
            (
                written.document["items"][0]["content"]["lines"].clone(),
                written.adds["diff"].clone(),
            )
        };

        let (created, created_said) = diff(["", "one\ntwo\n"]);
        let (deleted, deleted_said) = diff(["one\ntwo\n", ""]);
        let (one_end, one_end_said) = diff(["", "\n"]);

        assert_eq!(
            created,
            json!([
                {"text": "one", "change": "added", "old": 1, "new": 1},
                {"text": "two", "change": "added"}
            ])
        );
        assert_eq!(
            (&created_said["added"], &created_said["removed"]),
            (&json!(2), &json!(0))
        );
        assert_eq!(
            deleted,
            json!([
                {"text": "one", "change": "removed", "old": 1, "new": 1},
                {"text": "two", "change": "removed"}
            ])
        );
        assert_eq!(
            (&deleted_said["added"], &deleted_said["removed"]),
            (&json!(0), &json!(2))
        );
        // A file of one line end has one empty line: not the same as an empty file.
        assert_eq!(
            one_end,
            json!([{"text": "", "change": "added", "old": 1, "new": 1}])
        );
        assert_eq!(
            (
                &one_end_said["added"],
                &one_end_said["removed"],
                &one_end_said["same"]
            ),
            (&json!(1), &json!(0), &json!(false))
        );
    }

    #[test]
    fn the_spans_of_a_diff_are_counted_as_its_built_view_counts_them() {
        let old = Source::of("/* note\nlet a = 1;\n*/\nlet b = \"x\";\n\tplain\n");
        let new = Source::of("let a = 1;\nlet b = \"y\"; // c\n\n\tplain\n");
        let lines = |source: &Source| -> Vec<String> {
            (0..source.len())
                .map(|index| source.line(index).to_owned())
                .collect()
        };
        let Script { ops, .. } = script(&lines(&old), &lines(&new), MAX_EDITS);
        let (old_tokens, new_tokens) = (
            colour::tokens(Language::Rust, &old.text),
            colour::tokens(Language::Rust, &new.text),
        );
        let tokens = [old_tokens.as_slice(), new_tokens.as_slice()];

        for context in [0, 1, 3] {
            let hunks = hunks(&ops, context);
            assert_eq!(
                shown_spans(&ops, &hunks, [&old, &new], tokens),
                view(&ops, &hunks, [&old, &new], tokens).spans(),
                "context {context}"
            );
        }
    }

    #[test]
    fn each_side_is_coloured_whole_by_the_new_files_extension_and_the_title_names_both_files() {
        let dir = TestDir::new("diff-colours");

        let written = diffed(
            &dir,
            ["before.rs", "after.rs"],
            [
                "/* note\nlet a = 1;\n*/\nlet b = 2;\n",
                "let a = 1;\nlet b = 2;\n",
            ],
            &["--context", "0"],
        )
        .unwrap();

        let item = &written.document["items"][0];
        assert_eq!(
            (&item["id"], &item["title"]),
            (&json!("after"), &json!("before.rs -> after.rs"))
        );
        let comment = |text: &str| json!({"text": text, "color": "gray", "italic": true});
        assert_eq!(
            item["content"]["lines"],
            json!([
                {"spans": [comment("/* note")], "change": "removed", "old": 1, "new": 1},
                {"spans": [comment("*/")], "change": "removed", "old": 3, "new": 2}
            ]),
            "the old file's `*/` closes its comment, whatever the new file holds"
        );
    }

    #[test]
    fn a_diff_past_two_thousand_changes_shows_whole_and_one_past_twenty_thousand_lines_is_refused()
    {
        let dir = TestDir::new("diff-whole");
        let lines = |prefix: &str, count: usize| -> String {
            (0..count).map(|at| format!("{prefix}{at}\n")).collect()
        };

        let whole = diffed(
            &dir,
            ["a.txt", "b.txt"],
            [&lines("a", 1001), &lines("b", 1001)],
            &[],
        )
        .unwrap();
        let refused = diffed(
            &dir,
            ["a.txt", "b.txt"],
            [&lines("a", 10_001), &lines("b", 10_000)],
            &[],
        )
        .unwrap_err();

        assert_eq!(
            whole.adds["diff"],
            json!({
                "old": dir.join("a.txt").to_str().unwrap(), "new": dir.join("b.txt").to_str().unwrap(),
                "item": "b", "added": 1001, "removed": 1001, "hunks": 1, "same": false, "identical": false,
                "whole": true
            })
        );
        let shown = &whole.document["items"][0]["content"]["lines"];
        assert_eq!(shown[1000], json!({"text": "a1000", "change": "removed"}));
        assert_eq!(shown[1001], json!({"text": "b0", "change": "added"}));
        assert_eq!(refused.code, Code::BadArguments);
        assert!(
            refused
                .message
                .contains("10001 lines and adds 10000, 20001 in all")
                && refused.message.contains("the change is too large to show")
                && !refused.message.contains("--context")
                && refused.hint.contains("diff smaller files"),
            "{refused:?}"
        );
    }

    #[test]
    fn a_diff_past_twenty_thousand_lines_only_with_its_context_asks_for_a_smaller_context() {
        let dir = TestDir::new("diff-context-cap");
        // 21000 lines, one in each 1000 changed: 21 changes, whose hunks of 1000 lines of context all merge.
        let lines = |changed: bool| -> String {
            (0..21_000)
                .map(|at| {
                    if changed && at % 1000 == 500 {
                        format!("changed {at}\n")
                    } else {
                        format!("line {at}\n")
                    }
                })
                .collect()
        };

        let refused = diffed(
            &dir,
            ["a.txt", "b.txt"],
            [&lines(false), &lines(true)],
            &["--context", "1000"],
        )
        .unwrap_err();
        let fits = diffed(
            &dir,
            ["a.txt", "b.txt"],
            [&lines(false), &lines(true)],
            &["--context", "10"],
        )
        .unwrap();

        assert_eq!(refused.code, Code::BadArguments);
        assert!(
            refused
                .message
                .contains("give a smaller --context, now 1000")
                && !refused.message.contains("too large to show"),
            "{}",
            refused.message
        );
        assert_eq!(fits.adds["diff"]["hunks"], 21);
        assert_eq!(fits.adds["diff"]["added"], 21);
    }

    #[test]
    fn a_context_out_of_range_or_a_file_that_is_not_text_is_refused() {
        let dir = TestDir::new("diff-refused");
        let refusal = |files: [&str; 2], more: &[&str]| {
            diffed(&dir, ["a.txt", "b.txt"], files, more).unwrap_err()
        };

        for (failure, says) in [
            (
                refusal(["a", "b"], &["--context", "1001"]),
                "from 0 to 1000, not `1001`",
            ),
            (refusal(["a", "b"], &["--context", "+3"]), "not `+3`"),
        ] {
            assert_eq!(failure.code, Code::BadArguments);
            assert!(failure.message.contains(says), "{}", failure.message);
        }
        std::fs::write(dir.join("bad.txt"), b"ok\n\xff").unwrap();
        let bad = write(
            &words(&[
                dir.join("bad.txt").to_str().unwrap(),
                dir.join("a.txt").to_str().unwrap(),
            ]),
            &Env::default(),
        )
        .unwrap_err();
        assert_eq!(bad.code, Code::BadArguments);
        assert!(
            bad.message.contains("not UTF-8") && bad.message.contains("line 2"),
            "{}",
            bad.message
        );
    }
}
