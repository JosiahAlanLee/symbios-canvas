//! `canvas ask`: a question for the person on a board of its own, answered with a click on one of its choices or with
//! words written in its field (canvas #20). The answer is the `send` the board's actions record, which `canvas events`
//! prints, and which `--wait` waits for in the same command. Each ask is stamped with a token of its own, which the
//! board's state holds as [`ASKED`] and each of its sends names, so that an answer to an earlier ask of the board is
//! told from this one's.
//!
//! The question is JSON, read from a file or stdin, never from an argument, as every text an agent writes for the
//! person. It is checked whole before anything is sent: a problem is [`Code::BadArguments`], which says what is wrong
//! and where, such as at `choices[2].label`, the first problem found. Only a question past [`MAX_QUESTION_BYTES`] is
//! [`Code::TooLarge`], as every file the command line reads is when it holds too much.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use symbios_canvas_protocol::control::Field;
use symbios_canvas_protocol::{
    Code, Failure, Id, MAX_LABEL_BYTES, MAX_STATE_TEXT_BYTES, MAX_WAIT_SECS,
};

use super::{Wait, Written};
use crate::Env;
use crate::commands::{SESSION, SNAPSHOT, document_path, since, whole};
use crate::content;
use crate::words::{Takes, Words, id, refused};

/// What `canvas ask` takes.
pub const TAKES: Takes = Takes {
    name: "ask",
    usage: "canvas ask <board> (--file <path> | --stdin) [--wait <secs>] [--since <n>] [--show] \
            [--snapshot <path>] [--session <session>]",
    arguments: &["<board>"],
    values: &["file", "wait", "since", SNAPSHOT, SESSION],
    flags: &["stdin", "show"],
    repeats: &[],
};

/// What `canvas ask` does, as `canvas help` says it.
pub const DOES: &str = "put a question to the person on a board of its own, which the person answers with a click \
                        on one of its choices or with words written in its field. The question is JSON, read from a \
                        file or stdin, at most 1 MiB: {\"question\": \"<words>\", \"detail\": \"<Markdown>\", \
                        \"choices\": [\"Yes\", \"No\", {\"value\": \"later\", \"label\": \"Not now\"}]}, or with a \
                        field in place of the choices: {\"question\": \"<words>\", \"field\": {\"lines\": 3, \
                        \"label\": \"<words>\"}}. `question` is not blank and at most 4096 bytes, and `detail`, \
                        Markdown shown under it, may be left out. A question has one of `choices`, 1 to 12, each a \
                        string, its value and its label alike, or {\"value\": ..., \"label\": ...}, each value not \
                        blank and given once, each label not blank and at most 4096 bytes; and `field`, of 1 to 40 \
                        `lines`, 1 when not given, and an optional `label`. Any other key, and any other problem, is \
                        `bad_arguments`, which says what is wrong and where, and nothing is sent. The board, made for \
                        the session when it lacks one of that id, becomes the question, titled with it: the question \
                        as a heading with the detail under it, then a button for each choice, ids `choice-1` to \
                        `choice-12`, each framed while it is the answer; or the field, id `field`, and a Send button, \
                        id `send`, which says once the words are sent. Its value `answer` starts again empty, as with \
                        `board apply --reset-state`, so a question asked again shows no answer, and its value \
                        `asked` holds the ask's own token, 16 hex digits made fresh for each ask. The answer is a \
                        `send` event of the board, by `person`, whose `what` is `answer`: `values.answer` is the \
                        choice's value or the words written, `values.asked` the ask's token, and `label` the words on \
                        the button or the field the person answered with. The person may change the answer: another \
                        choice, or the words sent again, is another `send` with the same `asked`, so read on from the \
                        answer's `seq` before acting on what cannot be undone. The command's answer adds `question`: \
                        the ask's `asked`, which tells its answers from those to an earlier ask of the board, and each \
                        choice's item with its value and label, or the field's item and the Send button's. With \
                        --wait <secs>, 1 to 110, the command waits, up to that many seconds from its start, for the \
                        first answer of this ask by the person: once the board is applied, it reads the session's \
                        events from --since, 0 when not given, and passes over a blank answer, as from Enter in an \
                        empty field; then it adds `answer`: the event as `canvas events` prints it, or null when none \
                        came in time, and `next`, the number to read on from with --since: the answer's `seq`, or \
                        where the reading stopped when none came. The question stays on its board either way, and its answer comes as an event \
                        for `canvas events` too, as the command moves no event on. The events it reads past stay \
                        unread on the person's board, as it reads them as a peek; the answer it prints is read once \
                        more on its own, and so shows as read. To take a question back, remove \
                        its board with `canvas board remove <board>`. With --show, the board's tab comes to the front \
                        inside the canvas; with --snapshot <path>, the board is drawn once it is applied, as for \
                        `board apply`";

/// An example of `canvas ask`, as a shell takes it.
pub const EXAMPLE: &str = "canvas ask go-ahead --file question.json --wait 100";

/// The most bytes the JSON of a question holds: 1 MiB.
pub const MAX_QUESTION_BYTES: usize = 1 << 20;

/// The most choices a question offers.
pub const MOST_CHOICES: usize = 12;

/// The most buttons in one row: a question of more choices has rows of as near the same length as may be.
const ROW_BUTTONS: usize = 4;

/// The value of the board's state that holds the answer, and what its `send` is called.
pub const ANSWER: &str = "answer";

/// The value of the board's state that holds the ask's token ([`token`]), which each `send` of the board names beside
/// [`ANSWER`]. The board is applied with every value started again, so the token of a new ask takes the place of the
/// one before.
pub const ASKED: &str = "asked";

/// The value of the board's state of a question with a field that holds the words last sent, which the Send button's
/// caption tells the person about.
const SENT: &str = "sent";

/// The board `canvas ask` applies: the one its first argument names.
pub fn board(words: &Words) -> Result<Id, Failure> {
    id("board", words.argument(0))
}

/// A question, as `canvas ask` reads it.
#[derive(Debug, Clone, PartialEq)]
struct Question {
    /// The question's words.
    words: String,
    /// The Markdown under them, when it is not blank.
    detail: Option<String>,
    /// How the person answers.
    answers: Answers,
}

/// How the person answers a question.
#[derive(Debug, Clone, PartialEq)]
enum Answers {
    /// With a click on one of the choices, in their order.
    Choices(Vec<Choice>),
    /// With words written in a field of `lines` lines, under `label` when there is one.
    Field { lines: u32, label: Option<String> },
}

/// One choice: its value, which the answer carries, and the words on its button.
#[derive(Debug, Clone, PartialEq)]
struct Choice {
    value: String,
    label: String,
}

/// What `canvas ask` writes from its words: the question read from the file or stdin they name and checked
/// ([`read`]), as a whole board stamped with a fresh token ([`document`], [`token`]), applied with every value started
/// again; the board's tab brought to the front with `--show`; and the wait `--wait` asks for, for this ask's answer,
/// from `--since`. A `--wait` out of range, and a `--since` without `--wait`, are refused before the question is read.
pub fn write(words: &Words, env: &Env) -> Result<Written, Failure> {
    let asked = token();
    let wait = waits(words, &asked)?;
    let path = document_path(&TAKES, words)?;
    let (bytes, from) = content::read_up_to(path, MAX_QUESTION_BYTES, env)?;
    if bytes.len() > MAX_QUESTION_BYTES {
        return Err(Failure::new(
            Code::TooLarge,
            format!("{from} holds more than the {MAX_QUESTION_BYTES} bytes a question may hold"),
            "put less in `detail`: a long text goes on a board of its own, such as with `canvas show`, which the \
             detail can name",
        ));
    }
    let question = read(&bytes, &from)?;
    let (document, adds) = document(&question, &asked);
    Ok(Written {
        document,
        show: words.flag("show"),
        reset_state: true,
        wait,
        adds,
    })
}

/// A token for one ask: 16 lowercase hex digits, a hash of the time in nanoseconds, the process's id and how many
/// tokens the process made before, so that each ask's is fresh, in this process and in any other.
fn token() -> String {
    static MADE: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let mut hasher = DefaultHasher::new();
    (
        nanos,
        std::process::id(),
        MADE.fetch_add(1, Ordering::Relaxed),
    )
        .hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// The wait `--wait` asks for, for the answer of the ask whose token is `asked`, from where `--since` says, or none
/// without `--wait`: a whole number of seconds from 1 to [`MAX_WAIT_SECS`]. A `--since` without `--wait` is refused,
/// as nothing would read from it.
fn waits(words: &Words, asked: &str) -> Result<Option<Wait>, Failure> {
    let Some(word) = words.value("wait") else {
        if words.value("since").is_some() {
            return Err(refused(
                &TAKES,
                "`--since` says where `--wait` starts reading the session's events, and is given without `--wait`: \
                 without it the answer comes as an event, which `canvas events --since <n>` reads"
                    .to_owned(),
            ));
        }
        return Ok(None);
    };
    let secs = whole(word)
        .and_then(|secs| u32::try_from(secs).ok())
        .filter(|secs| (1..=MAX_WAIT_SECS).contains(secs))
        .ok_or_else(|| {
            refused(
                &TAKES,
                format!(
                    "`--wait` is a number of seconds from 1 to {MAX_WAIT_SECS}, under the time an agent harness gives \
                     a command, not `{word}`"
                ),
            )
        })?;
    Ok(Some(Wait {
        what: ANSWER,
        asked: asked.to_owned(),
        secs,
        since: since(&TAKES, words)?,
    }))
}

/// The failure for a question in `from` with `problem`, which names its place first.
fn problem(from: &str, problem: String) -> Failure {
    Failure::new(
        Code::BadArguments,
        format!("the question in {from} has a problem, and nothing was sent: {problem}"),
        "write the question as JSON, such as {\"question\": \"Go ahead?\", \"choices\": [\"Yes\", \"No\"]} or \
         {\"question\": \"What is missing?\", \"field\": {\"lines\": 3}}; `canvas help ask` says more",
    )
}

/// What a JSON value is, as a problem says it.
fn what_is(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "true or false",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

/// The keys of `fields`, an object at `at` that is `a`, such as a choice, each one of `keys`; or the problem with the
/// first key in their order that is not. The place of a key of the question itself is the key alone.
fn only_keys(fields: &Map<String, Value>, at: &str, a: &str, keys: &[&str]) -> Result<(), String> {
    match fields.keys().find(|key| !keys.contains(&key.as_str())) {
        None => Ok(()),
        Some(other) => Err(format!(
            "`{}{other}` is no key of {a}, which has {}",
            if at.is_empty() {
                String::new()
            } else {
                format!("{at}.")
            },
            keys.iter()
                .map(|key| format!("`{key}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// The words at `at`, a string not blank of at most `most` bytes, what `what` names; or the problem.
fn words_at(value: Option<&Value>, at: &str, most: usize, what: &str) -> Result<String, String> {
    match value {
        None => Err(format!("`{at}` is missing: {what}")),
        Some(Value::String(words)) if words.trim().is_empty() => {
            Err(format!("`{at}` is blank: {what}"))
        }
        Some(Value::String(words)) if words.len() > most => Err(format!(
            "`{at}` holds {} bytes, more than the {most} it may hold",
            words.len()
        )),
        Some(Value::String(words)) => Ok(words.clone()),
        Some(other) => Err(format!(
            "`{at}` is a string, {what}, not {}",
            what_is(other)
        )),
    }
}

/// The question in `bytes`, read from `from`, a file or stdin: UTF-8 past a byte order mark, JSON, and a question by
/// every rule `canvas help ask` gives; or the first problem found, with its place ([`problem`]).
fn read(bytes: &[u8], from: &str) -> Result<Question, Failure> {
    let bytes = bytes.strip_prefix("\u{feff}".as_bytes()).unwrap_or(bytes);
    let text = std::str::from_utf8(bytes)
        .map_err(|error| problem(from, format!("it is not UTF-8: {error}")))?;
    let value: Value = serde_json::from_str(text)
        .map_err(|error| problem(from, format!("it does not read as JSON: {error}")))?;
    question(&value).map_err(|found| problem(from, found))
}

/// The question `value` says, or the first problem of it: a key a question does not have, then `question`, `detail`,
/// one of `choices` and `field`, and what that one holds.
fn question(value: &Value) -> Result<Question, String> {
    let Value::Object(fields) = value else {
        return Err(format!(
            "it is {}, and a question is an object of `question`, `detail`, and `choices` or `field`",
            what_is(value)
        ));
    };
    only_keys(
        fields,
        "",
        "a question",
        &["question", "detail", "choices", "field"],
    )?;
    let words = words_at(
        fields.get("question"),
        "question",
        MAX_LABEL_BYTES,
        "the words the person is asked",
    )?;
    let detail = match fields.get("detail") {
        None => None,
        Some(Value::String(detail)) => {
            Some(detail.clone()).filter(|detail| !detail.trim().is_empty())
        }
        Some(other) => {
            return Err(format!(
                "`detail` is a string of Markdown, not {}",
                what_is(other)
            ));
        }
    };
    let answers = match (fields.get("choices"), fields.get("field")) {
        (Some(_), Some(_)) => {
            return Err(
                "it gives both `choices` and `field`, and a question has one of the two".to_owned(),
            );
        }
        (None, None) => {
            return Err(
                "it gives neither `choices` nor `field`: a question has one of the two, the choices the person \
                 picks from or the field the person writes in"
                    .to_owned(),
            );
        }
        (Some(choices), None) => Answers::Choices(choices_of(choices)?),
        (None, Some(field)) => field_of(field)?,
    };
    Ok(Question {
        words,
        detail,
        answers,
    })
}

/// The choices `value` lists, 1 to [`MOST_CHOICES`], each a string, its value and its label alike, or an object of
/// `value` and `label`; each value not blank, at most a text value's bytes and given once, and each label not blank
/// and at most [`MAX_LABEL_BYTES`].
fn choices_of(value: &Value) -> Result<Vec<Choice>, String> {
    let Value::Array(listed) = value else {
        return Err(format!(
            "`choices` is a list of 1 to {MOST_CHOICES} choices, not {}",
            what_is(value)
        ));
    };
    if listed.is_empty() || listed.len() > MOST_CHOICES {
        return Err(format!(
            "`choices` lists {} choices, and a question has 1 to {MOST_CHOICES}",
            listed.len()
        ));
    }
    let mut choices: Vec<Choice> = Vec::with_capacity(listed.len());
    let mut seen: HashMap<String, usize> = HashMap::new();
    for (index, entry) in listed.iter().enumerate() {
        let at = format!("choices[{index}]");
        let choice = match entry {
            Value::String(_) => {
                let label = words_at(
                    Some(entry),
                    &at,
                    MAX_LABEL_BYTES,
                    "the choice's value and label",
                )?;
                Choice {
                    value: label.clone(),
                    label,
                }
            }
            Value::Object(fields) => {
                only_keys(fields, &at, "a choice", &["value", "label"])?;
                Choice {
                    value: words_at(
                        fields.get("value"),
                        &format!("{at}.value"),
                        MAX_STATE_TEXT_BYTES,
                        "what the answer carries",
                    )?,
                    label: words_at(
                        fields.get("label"),
                        &format!("{at}.label"),
                        MAX_LABEL_BYTES,
                        "the words on the choice's button",
                    )?,
                }
            }
            other => {
                return Err(format!(
                    "`{at}` is a choice: a string, or an object of `value` and `label`, not {}",
                    what_is(other)
                ));
            }
        };
        if let Some(first) = seen.insert(choice.value.clone(), index) {
            return Err(format!(
                "`{at}` has the value of `choices[{first}]`, and each choice's value is its own, so that the answer \
                 says which was picked"
            ));
        }
        choices.push(choice);
    }
    Ok(choices)
}

/// The field `value` says: an object of `lines`, a whole number from 1 to [`Field::MOST_LINES`], 1 when not given,
/// and `label`, not blank and at most [`MAX_LABEL_BYTES`], none when not given.
fn field_of(value: &Value) -> Result<Answers, String> {
    let Value::Object(fields) = value else {
        return Err(format!(
            "`field` is an object of `lines` and `label`, each optional, not {}",
            what_is(value)
        ));
    };
    only_keys(fields, "field", "a field", &["lines", "label"])?;
    let lines = match fields.get("lines") {
        None => 1,
        Some(lines) => lines
            .as_u64()
            .and_then(|lines| u32::try_from(lines).ok())
            .filter(|lines| (1..=Field::MOST_LINES).contains(lines))
            .ok_or_else(|| {
                format!(
                    "`field.lines` is a whole number from 1 to {}, not {lines}",
                    Field::MOST_LINES
                )
            })?,
    };
    let label = fields
        .get("label")
        .map(|label| {
            words_at(
                Some(label),
                "field.label",
                MAX_LABEL_BYTES,
                "the words above the field",
            )
        })
        .transpose()?;
    Ok(Answers::Field { lines, label })
}

/// `text` on one line, its runs of white space one space each, with a backslash before each ASCII punctuation mark,
/// so that the canvas's Markdown shows it as written, whatever marks it holds.
fn escaped_line(text: &str) -> String {
    let mut line = String::with_capacity(text.len() * 2);
    for (index, word) in text.split_whitespace().enumerate() {
        if index > 0 {
            line.push(' ');
        }
        for character in word.chars() {
            if character.is_ascii_punctuation() {
                line.push('\\');
            }
            line.push(character);
        }
    }
    line
}

/// How many buttons each row holds for `count` choices: one row up to [`ROW_BUTTONS`], and past that as few rows as
/// hold them, of lengths as near each other as may be, the longer ones first.
fn row_lengths(count: usize) -> Vec<usize> {
    let rows = count.div_ceil(ROW_BUTTONS).max(1);
    (0..rows)
        .map(|row| count / rows + usize::from(row < count % rows))
        .collect()
}

/// The board `question` becomes for the ask whose token is `asked`, and what the command's answer adds: its title the
/// question on one line; the item `question`, Markdown of the question as a heading and the detail under it; then a
/// button for each choice, framed while `answer` is its value, whose actions set `answer` to it and send it, in rows
/// under the question; or a field on `answer` and a Send button, whose actions keep the words sent in `sent` and send
/// `answer`, the button enabled while the field holds words and its caption saying whether they were sent. Each send
/// names `asked` beside `answer`. The state is `answer`, and with a field `sent`, both empty, and `asked`, the token.
/// The answer adds `question`: the token, and the ids and words of the choices, or of the field and its button.
fn document(question: &Question, asked: &str) -> (Value, Map<String, Value>) {
    let title = question
        .words
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut markdown = format!("## {} ##", escaped_line(&question.words));
    if let Some(detail) = &question.detail {
        markdown.push_str("\n\n");
        markdown.push_str(detail);
    }
    let mut items = vec![json!({
        "id": "question",
        "content": {"kind": "markdown", "markdown": markdown}
    })];
    let answer = json!({"value": ANSWER});
    let send = json!({"send": ANSWER, "values": [ANSWER, ASKED]});
    let (layout, state, written) = match &question.answers {
        Answers::Choices(choices) => {
            let mut column = vec![json!({"item": "question"})];
            let mut numbered = choices.iter().enumerate();
            for length in row_lengths(choices.len()) {
                let row: Vec<Value> = numbered
                    .by_ref()
                    .take(length)
                    .map(|(index, _)| json!({"item": format!("choice-{}", index + 1)}))
                    .collect();
                column.push(json!({"row": row}));
            }
            for (index, choice) in choices.iter().enumerate() {
                items.push(json!({
                    "id": format!("choice-{}", index + 1),
                    "content": {"kind": "button", "label": choice.label},
                    "do": [{"set": {ANSWER: choice.value}}, send],
                    "live": {"mark": {"eq": [answer, choice.value]}}
                }));
            }
            let written: Vec<Value> = choices
                .iter()
                .enumerate()
                .map(|(index, choice)| {
                    json!({"item": format!("choice-{}", index + 1), "value": choice.value, "label": choice.label})
                })
                .collect();
            (
                json!({"column": column}),
                json!({ANSWER: "", ASKED: asked}),
                json!({ASKED: asked, "choices": written}),
            )
        }
        Answers::Field { lines, label } => {
            let sends = json!([{"set": {SENT: answer}}, send]);
            let sent = json!({"value": SENT});
            let mut field = json!({
                "kind": "field",
                "value": ANSWER,
                "lines": lines,
                "placeholder": if *lines == 1 {
                    "Write your answer, then press Enter or Send"
                } else {
                    "Write your answer, then press Ctrl+Enter or Send"
                }
            });
            let mut written = json!({"item": "field", "lines": lines});
            if let Some(label) = label {
                field["label"] = json!(label);
                written["label"] = json!(label);
            }
            items.push(json!({"id": "field", "content": field, "do": sends}));
            items.push(json!({
                "id": "send",
                "content": {"kind": "button", "label": "Send"},
                "do": sends,
                "live": {
                    "enabled": {"ne": [answer, ""]},
                    "caption": {"choose": [
                        {"eq": [sent, ""]},
                        "",
                        {"choose": [{"eq": [sent, answer]}, "Sent.", "Changed since it was sent."]}
                    ]}
                }
            }));
            (
                json!({"column": [{"item": "question"}, {"item": "field"}, {"item": "send"}]}),
                json!({ANSWER: "", SENT: "", ASKED: asked}),
                json!({ASKED: asked, "field": written, "send": "send"}),
            )
        }
    };
    let document = json!({
        "title": title,
        "items": items,
        "layout": layout,
        "state": state
    });
    (document, Map::from_iter([("question".to_owned(), written)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `line` read as `canvas ask` reads its words.
    fn words(line: &[&str]) -> Words {
        let line: Vec<String> = line.iter().map(|word| (*word).to_owned()).collect();
        Words::read(&TAKES, &line).unwrap()
    }

    /// What `canvas ask go-ahead --stdin`, with `more` words after, writes for `question`, the JSON on its stdin.
    fn written(question: &Value, more: &[&str]) -> Result<Written, Failure> {
        let line: Vec<&str> = ["go-ahead", "--stdin"]
            .iter()
            .chain(more)
            .copied()
            .collect();
        write(
            &words(&line),
            &Env::default().with_input(question.to_string().into_bytes()),
        )
    }

    /// The document `written` gives, read and checked as `board apply` reads a file's.
    fn checked(written: &Written) {
        crate::document::read_text(&written.document.to_string(), &Env::default())
            .unwrap_or_else(|failure| panic!("{}: {failure:?}", written.document));
    }

    /// The token of the ask `written` writes: its board's value `asked`, 16 lowercase hex digits.
    fn token_of(written: &Written) -> String {
        let asked = written.document["state"]["asked"]
            .as_str()
            .unwrap_or_else(|| panic!("no token in {}", written.document))
            .to_owned();
        assert!(
            asked.len() == 16
                && asked
                    .chars()
                    .all(|digit| digit.is_ascii_digit() || ('a'..='f').contains(&digit)),
            "{asked}"
        );
        asked
    }

    #[test]
    fn choices_given_as_strings_and_as_values_with_labels_make_a_board_of_buttons_that_set_and_send_the_answer()
     {
        let line = words(&["go-ahead", "--stdin"]);
        let made = written(
            &json!({
                "question": "Ship  it\ntoday?",
                "detail": "The **tests** pass.",
                "choices": ["Yes", "No", {"value": "later", "label": "Not now"}]
            }),
            &[],
        )
        .unwrap();

        checked(&made);
        let asked = token_of(&made);
        assert_eq!(board(&line), Ok(Id::new("go-ahead").unwrap()));
        let choice = |number: usize, value: &str, label: &str| {
            json!({
                "id": format!("choice-{number}"),
                "content": {"kind": "button", "label": label},
                "do": [{"set": {"answer": value}}, {"send": "answer", "values": ["answer", "asked"]}],
                "live": {"mark": {"eq": [{"value": "answer"}, value]}}
            })
        };
        assert_eq!(
            made.document,
            json!({
                "title": "Ship it today?",
                "items": [
                    {"id": "question", "content": {"kind": "markdown",
                        "markdown": "## Ship it today\\? ##\n\nThe **tests** pass."}},
                    choice(1, "Yes", "Yes"),
                    choice(2, "No", "No"),
                    choice(3, "later", "Not now")
                ],
                "layout": {"column": [
                    {"item": "question"},
                    {"row": [{"item": "choice-1"}, {"item": "choice-2"}, {"item": "choice-3"}]}
                ]},
                "state": {"answer": "", "asked": asked}
            })
        );
        assert!(made.reset_state, "a question asked again shows no answer");
        assert!(!made.show && made.wait.is_none());
        assert_eq!(
            Value::Object(made.adds),
            json!({"question": {"asked": asked, "choices": [
                {"item": "choice-1", "value": "Yes", "label": "Yes"},
                {"item": "choice-2", "value": "No", "label": "No"},
                {"item": "choice-3", "value": "later", "label": "Not now"}
            ]}})
        );
    }

    #[test]
    fn a_field_makes_a_board_of_a_field_and_a_send_button_that_says_once_the_words_are_sent() {
        let made = written(
            &json!({"question": "What is missing?", "field": {"lines": 3, "label": "Your words"}}),
            &["--show", "--wait", "100", "--since", "41"],
        )
        .unwrap();
        let one_line = written(&json!({"question": "Name?", "field": {}}), &[]).unwrap();

        checked(&made);
        checked(&one_line);
        let (asked, one_line_asked) = (token_of(&made), token_of(&one_line));
        let sends = json!([
            {"set": {"sent": {"value": "answer"}}},
            {"send": "answer", "values": ["answer", "asked"]}
        ]);
        assert_eq!(
            made.document,
            json!({
                "title": "What is missing?",
                "items": [
                    {"id": "question", "content": {"kind": "markdown", "markdown": "## What is missing\\? ##"}},
                    {"id": "field", "content": {"kind": "field", "value": "answer", "lines": 3,
                        "label": "Your words", "placeholder": "Write your answer, then press Ctrl+Enter or Send"},
                     "do": sends},
                    {"id": "send", "content": {"kind": "button", "label": "Send"}, "do": sends, "live": {
                        "enabled": {"ne": [{"value": "answer"}, ""]},
                        "caption": {"choose": [
                            {"eq": [{"value": "sent"}, ""]},
                            "",
                            {"choose": [{"eq": [{"value": "sent"}, {"value": "answer"}]}, "Sent.",
                                "Changed since it was sent."]}
                        ]}
                    }}
                ],
                "layout": {"column": [{"item": "question"}, {"item": "field"}, {"item": "send"}]},
                "state": {"answer": "", "sent": "", "asked": asked}
            })
        );
        assert!(made.show && made.reset_state);
        assert_eq!(
            made.wait,
            Some(Wait {
                what: "answer",
                asked: asked.clone(),
                secs: 100,
                since: 41
            })
        );
        assert_eq!(
            Value::Object(made.adds),
            json!({"question": {
                "asked": asked,
                "field": {"item": "field", "lines": 3, "label": "Your words"},
                "send": "send"
            }})
        );
        assert_eq!(
            one_line.document["items"][1]["content"],
            json!({"kind": "field", "value": "answer", "lines": 1,
                   "placeholder": "Write your answer, then press Enter or Send"})
        );
        assert_eq!(
            Value::Object(one_line.adds),
            json!({"question": {"asked": one_line_asked, "field": {"item": "field", "lines": 1}, "send": "send"}})
        );
    }

    #[test]
    fn each_ask_is_stamped_with_a_fresh_token_in_its_state_in_every_send_and_in_what_the_answer_adds()
     {
        for question in [
            json!({"question": "Ship it?", "choices": ["Yes", "No", {"value": "later", "label": "Not now"}]}),
            json!({"question": "What is missing?", "field": {"lines": 3}}),
        ] {
            let (first, second) = (
                written(&question, &["--wait", "5"]).unwrap(),
                written(&question, &["--wait", "5"]).unwrap(),
            );
            let tokens = [token_of(&first), token_of(&second)];

            assert_ne!(tokens[0], tokens[1], "two asks, two tokens: {question}");
            for (made, asked) in [(&first, &tokens[0]), (&second, &tokens[1])] {
                let sends: Vec<&Value> = made.document["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|item| item["do"].as_array())
                    .flatten()
                    .filter(|action| action.get("send").is_some())
                    .collect();
                assert_eq!(
                    sends.len(),
                    made.document["items"].as_array().unwrap().len() - 1,
                    "every item but the question sends: {}",
                    made.document
                );
                for send in sends {
                    assert_eq!(
                        send,
                        &json!({"send": "answer", "values": ["answer", "asked"]})
                    );
                }
                assert_eq!(made.adds["question"]["asked"], json!(asked));
                assert_eq!(made.wait.as_ref().map(|wait| &wait.asked), Some(asked));
            }
        }
    }

    #[test]
    fn up_to_four_choices_share_a_row_and_more_are_rows_of_near_one_length() {
        let lengths: Vec<Vec<usize>> = (1..=12).map(row_lengths).collect();
        assert_eq!(
            lengths,
            [
                vec![1],
                vec![2],
                vec![3],
                vec![4],
                vec![3, 2],
                vec![3, 3],
                vec![4, 3],
                vec![4, 4],
                vec![3, 3, 3],
                vec![4, 3, 3],
                vec![4, 4, 3],
                vec![4, 4, 4]
            ]
        );
        let twelve: Vec<String> = (1..=12).map(|number| format!("Option {number}")).collect();
        let made = written(&json!({"question": "Which?", "choices": twelve}), &[]).unwrap();
        checked(&made);
        let rows = made.document["layout"]["column"].as_array().unwrap();
        assert_eq!(rows.len(), 4, "the question and three rows");
        assert_eq!(rows[3]["row"][3]["item"], "choice-12");
    }

    #[test]
    fn the_question_shows_as_written_whatever_marks_it_holds() {
        assert_eq!(escaped_line("C# or *C++*?"), "C\\# or \\*C\\+\\+\\*\\?");
        assert_eq!(escaped_line("  a\\b \t [x](y)  "), "a\\\\b \\[x\\]\\(y\\)");
        assert_eq!(escaped_line("« Ünïcödé » fine"), "« Ünïcödé » fine");
        let made = written(&json!({"question": "Use C#", "choices": ["Yes"]}), &[]).unwrap();
        assert_eq!(
            made.document["items"][0]["content"]["markdown"], "## Use C\\# ##",
            "a closing sequence keeps the last mark from being taken for one"
        );
    }

    /// The problem `canvas ask` finds with `question`, as its failure says it after the words every one starts with.
    fn refused_for(question: &Value) -> String {
        let failure = written(question, &[]).unwrap_err();
        assert_eq!(failure.code, Code::BadArguments, "{question}: {failure:?}");
        assert!(
            failure.hint.contains("`canvas help ask`"),
            "{}",
            failure.hint
        );
        failure
            .message
            .strip_prefix("the question in stdin has a problem, and nothing was sent: ")
            .unwrap_or_else(|| panic!("{}", failure.message))
            .to_owned()
    }

    #[test]
    fn each_problem_of_a_question_is_said_with_its_place_before_anything_is_sent() {
        let long = "x".repeat(MAX_LABEL_BYTES + 1);
        let longest = "x".repeat(MAX_LABEL_BYTES);
        let value_too_long = "v".repeat(MAX_STATE_TEXT_BYTES + 1);
        let thirteen: Vec<String> = (1..=13).map(|number| number.to_string()).collect();
        for (question, says) in [
            (json!(["Yes?"]), "it is a list, and a question is an object"),
            (json!({"choices": ["Yes"]}), "`question` is missing"),
            (
                json!({"question": 3, "choices": ["Yes"]}),
                "`question` is a string, the words the person is asked, not a number",
            ),
            (
                json!({"question": " \n\t", "choices": ["Yes"]}),
                "`question` is blank",
            ),
            (
                json!({"question": long, "choices": ["Yes"]}),
                "`question` holds 4097 bytes, more than the 4096",
            ),
            (
                json!({"question": "Q?", "detail": ["x"], "choices": ["Yes"]}),
                "`detail` is a string of Markdown, not a list",
            ),
            (
                json!({"question": "Q?", "choises": ["Yes"]}),
                "`choises` is no key of a question, which has `question`, `detail`, `choices`, `field`",
            ),
            (
                json!({"question": "Q?"}),
                "it gives neither `choices` nor `field`",
            ),
            (
                json!({"question": "Q?", "choices": ["Yes"], "field": {}}),
                "it gives both `choices` and `field`",
            ),
            (
                json!({"question": "Q?", "choices": "Yes"}),
                "`choices` is a list of 1 to 12 choices, not a string",
            ),
            (
                json!({"question": "Q?", "choices": []}),
                "`choices` lists 0 choices, and a question has 1 to 12",
            ),
            (
                json!({"question": "Q?", "choices": thirteen}),
                "`choices` lists 13 choices, and a question has 1 to 12",
            ),
            (
                json!({"question": "Q?", "choices": ["Yes", 2]}),
                "`choices[1]` is a choice: a string, or an object of `value` and `label`, not a number",
            ),
            (
                json!({"question": "Q?", "choices": ["Yes", "  "]}),
                "`choices[1]` is blank",
            ),
            (
                json!({"question": "Q?", "choices": [long]}),
                "`choices[0]` holds 4097 bytes",
            ),
            (
                json!({"question": "Q?", "choices": [{"value": "a", "label": "A", "colour": "red"}]}),
                "`choices[0].colour` is no key of a choice, which has `value`, `label`",
            ),
            (
                json!({"question": "Q?", "choices": [{"label": "A"}]}),
                "`choices[0].value` is missing",
            ),
            (
                json!({"question": "Q?", "choices": [{"value": "a"}]}),
                "`choices[0].label` is missing",
            ),
            (
                json!({"question": "Q?", "choices": [{"value": "", "label": "A"}]}),
                "`choices[0].value` is blank",
            ),
            (
                json!({"question": "Q?", "choices": [{"value": 1, "label": "A"}]}),
                "`choices[0].value` is a string, what the answer carries, not a number",
            ),
            (
                json!({"question": "Q?", "choices": [{"value": value_too_long, "label": "A"}]}),
                "`choices[0].value` holds 65537 bytes, more than the 65536",
            ),
            (
                json!({"question": "Q?", "choices": [{"value": "a", "label": " "}]}),
                "`choices[0].label` is blank",
            ),
            (
                json!({"question": "Q?", "choices": [{"value": "a", "label": long}]}),
                "`choices[0].label` holds 4097 bytes",
            ),
            (
                json!({"question": "Q?", "choices": ["Yes", "No", {"value": "Yes", "label": "Sure"}]}),
                "`choices[2]` has the value of `choices[0]`",
            ),
            (
                json!({"question": "Q?", "field": "words"}),
                "`field` is an object of `lines` and `label`, each optional, not a string",
            ),
            (
                json!({"question": "Q?", "field": {"rows": 3}}),
                "`field.rows` is no key of a field, which has `lines`, `label`",
            ),
            (
                json!({"question": "Q?", "field": {"lines": 0}}),
                "`field.lines` is a whole number from 1 to 40, not 0",
            ),
            (
                json!({"question": "Q?", "field": {"lines": 41}}),
                "`field.lines` is a whole number from 1 to 40, not 41",
            ),
            (
                json!({"question": "Q?", "field": {"lines": 2.5}}),
                "`field.lines` is a whole number from 1 to 40, not 2.5",
            ),
            (
                json!({"question": "Q?", "field": {"label": ""}}),
                "`field.label` is blank",
            ),
            (
                json!({"question": "Q?", "field": {"label": long}}),
                "`field.label` holds 4097 bytes",
            ),
        ] {
            let found = refused_for(&question);
            assert!(found.starts_with(says), "{question}: {found}");
        }
        // At the caps, and a label given twice, are fine.
        let fine = written(
            &json!({"question": longest, "choices": [longest, {"value": "b", "label": longest}]}),
            &[],
        )
        .unwrap();
        checked(&fine);
    }

    #[test]
    fn a_question_that_is_no_json_or_no_utf8_or_too_large_is_refused_and_a_byte_order_mark_is_passed_over()
     {
        let input = |bytes: &[u8]| Env::default().with_input(bytes.to_vec());
        let line = words(&["go-ahead", "--stdin"]);

        let not_json = write(&line, &input(b"{\"question\": ")).unwrap_err();
        let not_utf8 = write(&line, &input(b"{\"question\": \"\xff\"}")).unwrap_err();
        let mut large = br#"{"question": "Q?", "choices": ["Yes"], "detail": ""#.to_vec();
        large.resize(MAX_QUESTION_BYTES + 1, b'x');
        let too_large = write(&line, &input(&large)).unwrap_err();
        let marked = write(
            &line,
            &input("\u{feff}{\"question\": \"Q?\", \"choices\": [\"Yes\"]}".as_bytes()),
        );
        let missing = write(
            &words(&["go-ahead", "--file", "/nowhere/question.json"]),
            &Env::default(),
        )
        .unwrap_err();
        let neither = write(&words(&["go-ahead"]), &Env::default()).unwrap_err();

        assert_eq!(not_json.code, Code::BadArguments);
        assert!(
            not_json.message.contains("does not read as JSON")
                && not_json.message.contains("line 1"),
            "{}",
            not_json.message
        );
        assert_eq!(not_utf8.code, Code::BadArguments);
        assert!(
            not_utf8.message.contains("it is not UTF-8"),
            "{}",
            not_utf8.message
        );
        assert_eq!(too_large.code, Code::TooLarge);
        assert!(
            too_large.message.contains("1048576 bytes a question"),
            "{}",
            too_large.message
        );
        assert!(marked.is_ok(), "{marked:?}");
        assert_eq!(missing.code, Code::Io);
        assert_eq!(neither.code, Code::BadArguments);
        assert!(
            neither.message.contains("needs its content"),
            "{}",
            neither.message
        );
    }

    #[test]
    fn a_wait_out_of_range_and_a_since_without_a_wait_are_refused_before_the_question_is_read() {
        let question = json!({"question": "Q?", "choices": ["Yes"]});
        for (more, says) in [
            (
                &["--wait", "0"][..],
                "`--wait` is a number of seconds from 1 to 110",
            ),
            (&["--wait", "111"][..], "not `111`"),
            (&["--wait", "-1"][..], "not `-1`"),
            (&["--wait", "1.5"][..], "not `1.5`"),
            (&["--wait", "99999999999"][..], "not `99999999999`"),
            (
                &["--since", "4"][..],
                "`--since` says where `--wait` starts reading",
            ),
            (
                &["--wait", "5", "--since", "x"][..],
                "`--since` is the number of the last event seen",
            ),
        ] {
            let failure = written(&question, more).unwrap_err();
            assert_eq!(failure.code, Code::BadArguments, "{more:?}");
            assert!(
                failure.message.contains(says),
                "{more:?}: {}",
                failure.message
            );
            assert!(
                failure.hint.starts_with("run it as `canvas ask <board>"),
                "{}",
                failure.hint
            );
        }
        // Refused before the question is read: a question that does not read is not what is said.
        let failure = write(
            &words(&["go-ahead", "--stdin", "--wait", "0"]),
            &Env::default(),
        )
        .unwrap_err();
        assert!(failure.message.contains("`--wait`"), "{}", failure.message);
        let edges: Vec<u32> = ["1", "110"]
            .iter()
            .map(|secs| {
                written(&question, &["--wait", secs])
                    .unwrap()
                    .wait
                    .unwrap()
                    .secs
            })
            .collect();
        assert_eq!(edges, [1, 110]);
    }
}
