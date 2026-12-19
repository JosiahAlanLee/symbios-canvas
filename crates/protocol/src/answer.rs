//! Answers: what every request gets back, and what the command line prints.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::Id;

/// One request's answer, and what the command line prints, as one JSON object: `{"ok": true, "result": ...}` when
/// it worked, `{"ok": false, "error": {...}}` when it did not.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(into = "Envelope", try_from = "Envelope")]
pub enum Answer {
    /// The request worked; this is its result.
    Done(Value),
    /// The request failed.
    Failed(Failure),
}

impl Answer {
    /// An answer carrying `result`, which is one of this crate's result types or `null`.
    ///
    /// A result that cannot be written as JSON becomes an [`Code::Internal`] failure rather than a panic; none of
    /// this crate's types can fail so.
    pub fn done(result: impl Serialize) -> Self {
        match serde_json::to_value(result) {
            Ok(value) => Self::Done(value),
            Err(error) => Self::Failed(Failure::new(
                Code::Internal,
                format!("the canvas could not write its result as JSON: {error}"),
                "this is a bug in the canvas: report it with the command that caused it",
            )),
        }
    }

    /// Whether the request worked. The command line's exit code follows it: 0 when it did, 1 when it did not.
    pub fn is_ok(&self) -> bool {
        matches!(self, Self::Done(_))
    }
}

impl From<Failure> for Answer {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}

/// Why a request failed, and what to do about it.
///
/// Read tolerantly, as the whole answer is: a field that a canvas of another build adds is passed over, so that a
/// client can read what a canvas of another protocol version answers to `status`, to `stop` and to a mismatch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    /// The kind of failure, for an agent to match on.
    pub code: Code,
    /// What went wrong.
    pub message: String,
    /// What to do next.
    pub hint: String,
    /// For a document with problems ([`Code::BadDocument`]), every problem found, each with its place. Empty, and
    /// left out, for any other failure.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<Problem>,
}

impl Failure {
    /// A failure of kind `code`.
    pub fn new(code: Code, message: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            hint: hint.into(),
            problems: Vec::new(),
        }
    }

    /// The failure for a document with `problems`, of which there is at least one: [`Code::BadDocument`], whose
    /// message names the first, so that a reader of the message alone still learns what to fix first; of a long one
    /// its first 200 characters, as the list has it whole (canvas #87). A long hint that several problems share is
    /// said once, and a later problem names where the first is.
    pub fn document(problems: Vec<Problem>) -> Self {
        Self::problems_in("document", problems)
    }

    /// The failure for a patch with `problems`, such as a `board_patch` call, of which there is at least one: as
    /// [`Failure::document`] says it, of a patch.
    pub fn patch(problems: Vec<Problem>) -> Self {
        Self::problems_in("patch", problems)
    }

    /// The failure for a call whose values have `problems`, of which there is at least one: a `state_set`'s, each at
    /// its value's place, such as `values.bpm`, or the value an `item_put`'s control shows, at `item.content.value`:
    /// as [`Failure::document`] says it, of the call.
    pub fn values(problems: Vec<Problem>) -> Self {
        Self::problems_in("call", problems)
    }

    fn problems_in(what: &str, mut problems: Vec<Problem>) -> Self {
        said_once(&mut problems);
        // The first problem's words, up to their first MOST_FIRST_CHARS characters: `problems` has them whole.
        let first = problems.first().map_or_else(String::new, |first| {
            let mut words: String = first.message.chars().take(MOST_FIRST_CHARS).collect();
            if words.len() < first.message.len() {
                words.push_str("...");
            }
            format!(": {}: {words}", first.at)
        });
        let message = match problems.len() {
            1 => format!("the {what} has a problem, and nothing was changed{first}"),
            count => format!(
                "the {what} has {count} problems, and nothing was changed; the first{first}"
            ),
        };
        Self {
            code: Code::BadDocument,
            message,
            hint: format!(
                "`problems` lists each, with where it is in the {what} (`at`), and what to do about it: fix them \
                 all, and send the {what} again"
            ),
            problems,
        }
    }

    /// The failure for a canvas and a client that speak different protocol versions, each named by its side.
    pub fn protocol_mismatch(canvas: u32, client: u32) -> Self {
        Self::new(
            Code::ProtocolMismatch,
            format!(
                "the running canvas speaks protocol {canvas} and this client protocol {client}"
            ),
            "use the canvas command from the build the running canvas came from, or run `canvas restart` to start \
             the canvas that came with this command",
        )
    }
}

/// One problem of a document, such as a `board_apply` or a `board_patch` call, or the file `canvas board apply` or
/// `canvas board patch` reads: where it is, and what is wrong there, as a [`Failure`] of its own says it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    /// Where in the document: `title`, `items`, `items[2]` for the third item, `layout`, `state`, `state.bpm` for
    /// the starting value of `bpm`, `changes[2]` for the third change of a patch, `values.bpm` for the value of `bpm`
    /// in a `state_set`, or for a document that does not read, its line and column.
    pub at: String,
    /// The id of the item the problem is in, when it has one that reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<Id>,
    /// The kind of problem, as a failure's code names it.
    pub code: Code,
    /// What is wrong.
    pub message: String,
    /// What to do about it. Where an earlier problem of the same failure was given the same words, and they are
    /// long, where that one is, as "the same as at `items[0]`", in place of the words.
    pub hint: String,
}

/// The longest hint that problems of one failure repeat as it is: about what naming an earlier problem takes.
const MOST_REPEATED_HINT: usize = 80;

/// The most characters of the first problem's message that the failure's own message repeats.
const MOST_FIRST_CHARS: usize = 200;

/// Says each long hint once (canvas #87): a problem whose hint an earlier one of `problems` gave word for word names
/// where that one is, in place of the words. A document with the same fault in many items was told what a document
/// looks like, 350 bytes of it, once an item.
fn said_once(problems: &mut [Problem]) {
    for index in 1..problems.len() {
        let (earlier, later) = problems.split_at_mut(index);
        let problem = &mut later[0];
        if problem.hint.len() > MOST_REPEATED_HINT
            && let Some(first) = earlier.iter().find(|first| first.hint == problem.hint)
        {
            problem.hint = format!("the same as at `{}`", first.at);
        }
    }
}

impl Problem {
    /// The problem that `failure` says, at `at`, in the item `item` when it is one.
    pub fn new(at: impl Into<String>, item: Option<&Id>, failure: Failure) -> Self {
        Self {
            at: at.into(),
            item: item.cloned(),
            code: failure.code,
            message: failure.message,
            hint: failure.hint,
        }
    }
}

/// The kind of a [`Failure`]: a stable name, written in snake case, such as `no_such_board`.
///
/// A name this build does not know, from a canvas of another build, reads as [`Code::Unknown`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Code {
    /// The command line has no such command.
    UnknownCommand,
    /// A command's arguments are missing, unknown or malformed.
    BadArguments,
    /// The canvas could not read the request: not JSON, or not the shape of any request this protocol has. Also the
    /// last line of a `watch` whose caller closed its sending side of the connection, which a watch needs open both
    /// ways while it lasts.
    BadRequest,
    /// The canvas and the client speak different protocol versions.
    ProtocolMismatch,
    /// The running canvas is of an older build than the command line, and lacks what the call uses or may lack it: it
    /// could not read the call, or does not answer its request. The canvas never answers with it: the command line
    /// does, in place of the canvas's refusal, from the canvas's [`Description`](crate::describe::Description), which
    /// names what it lacks where it shows it.
    OlderCanvas,
    /// No canvas answers on the socket.
    NotRunning,
    /// A request that needs a session came without one.
    SessionRequired,
    /// A name breaks the rules for an [`Id`].
    BadId,
    /// The session has no board of that id.
    NoSuchBoard,
    /// The board has no item of that id.
    NoSuchItem,
    /// The board has no note of that number: a `note_add`'s `to` names no note of its board.
    NoSuchNote,
    /// The board has no revision of that number.
    NoSuchRevision,
    /// The board's document declares no value of that name in its `state`.
    NoSuchState,
    /// Since 0.1.0 (canvas #49): the board's document declares no clock of that name in its `clocks`.
    NoSuchClock,
    /// The canvas's store has no content of that hash, or only a copy the disk spoiled: put it with `content_put`,
    /// which mends a spoiled copy too.
    NoSuchContent,
    /// Content the canvas cannot show: an image that is neither PNG nor JPEG, a table whose rows and columns
    /// disagree, a snapshot size out of range; or a note whose text is blank, or whose `point` is on an item that is no
    /// image, or past its pixels.
    BadContent,
    /// A layout the board cannot take: an empty row or column, a weight that is not a positive number, weights in
    /// one row or column that add up past what a number can hold, an item named twice or not on the board.
    BadLayout,
    /// Content past [`MAX_CONTENT_BYTES`](crate::MAX_CONTENT_BYTES), a table past its caps, a call line past
    /// its cap, a `watch` past the [`MAX_WATCHES`](crate::MAX_WATCHES) open at once, a note's text past
    /// [`MAX_NOTE_BYTES`](crate::MAX_NOTE_BYTES), or a note on a board that holds
    /// [`MAX_NOTES`](crate::MAX_NOTES) already.
    TooLarge,
    /// A document with problems, such as a `board_apply` or a `board_patch` call, a `state_set` whose values have
    /// problems, or an `item_put` whose control shows a value its board's state does not declare, or one of another
    /// type: nothing was changed, and the failure's [`problems`](Failure::problems) list every problem found, each
    /// with its place and its own code.
    BadDocument,
    /// The canvas's store has no room for more content.
    StoreFull,
    /// A `watch` fell behind: its reader read more slowly than the session's events came, and the canvas held
    /// [`MAX_WATCH_QUEUE`](crate::MAX_WATCH_QUEUE) events for it that its connection could not send yet. The watch
    /// ends with it, as its last line, after the events it held; watching again from the last `seq` read misses none.
    FellBehind,
    /// A file could not be read or written.
    Io,
    /// Since 0.1.0 (canvas #80): a script of the kit, which the command line runs as `canvas <name>`, may not run or
    /// did not answer as a command does: it is no file that may be run, it or its directory can be written by others,
    /// it printed something other than one answer, or its exit code disagrees with its answer. The canvas never
    /// answers with it: the command line does.
    BadScript,
    /// Something went wrong inside the canvas: a bug.
    Internal,
    /// A code this build does not know, read from a canvas of another build. The canvas never answers with it, and
    /// a client that passes an answer on passes the canvas's own line, which keeps the real name.
    Unknown,
}

impl Code {
    /// Every code a failure carries, from the canvas or from the command line: all but [`Code::Unknown`].
    pub const ALL: [Self; 24] = [
        Self::UnknownCommand,
        Self::BadArguments,
        Self::BadRequest,
        Self::ProtocolMismatch,
        Self::OlderCanvas,
        Self::NotRunning,
        Self::SessionRequired,
        Self::BadId,
        Self::NoSuchBoard,
        Self::NoSuchItem,
        Self::NoSuchNote,
        Self::NoSuchRevision,
        Self::NoSuchState,
        Self::NoSuchClock,
        Self::NoSuchContent,
        Self::BadContent,
        Self::BadLayout,
        Self::TooLarge,
        Self::BadDocument,
        Self::StoreFull,
        Self::FellBehind,
        Self::Io,
        Self::BadScript,
        Self::Internal,
    ];

    /// The code's name, as an answer carries it.
    pub fn name(self) -> &'static str {
        match self {
            Self::UnknownCommand => "unknown_command",
            Self::BadArguments => "bad_arguments",
            Self::BadRequest => "bad_request",
            Self::ProtocolMismatch => "protocol_mismatch",
            Self::OlderCanvas => "older_canvas",
            Self::NotRunning => "not_running",
            Self::SessionRequired => "session_required",
            Self::BadId => "bad_id",
            Self::NoSuchBoard => "no_such_board",
            Self::NoSuchItem => "no_such_item",
            Self::NoSuchNote => "no_such_note",
            Self::NoSuchRevision => "no_such_revision",
            Self::NoSuchState => "no_such_state",
            Self::NoSuchClock => "no_such_clock",
            Self::NoSuchContent => "no_such_content",
            Self::BadContent => "bad_content",
            Self::BadLayout => "bad_layout",
            Self::TooLarge => "too_large",
            Self::BadDocument => "bad_document",
            Self::StoreFull => "store_full",
            Self::FellBehind => "fell_behind",
            Self::Io => "io",
            Self::BadScript => "bad_script",
            Self::Internal => "internal",
            Self::Unknown => "unknown",
        }
    }
}

impl Serialize for Code {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

impl<'de> Deserialize<'de> for Code {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        Ok(Self::ALL
            .into_iter()
            .find(|code| code.name() == name)
            .unwrap_or(Self::Unknown))
    }
}

/// The wire shape of an [`Answer`]: `ok`, and either `result` or `error`. Other keys are passed over, as a canvas
/// of another build may add some.
#[derive(Serialize, Deserialize)]
struct Envelope {
    ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<Failure>,
}

impl From<Answer> for Envelope {
    fn from(answer: Answer) -> Self {
        match answer {
            // A `null` result is written out, so that a done answer always has its `result`.
            Answer::Done(result) => Self {
                ok: true,
                result: Some(result),
                error: None,
            },
            Answer::Failed(failure) => Self {
                ok: false,
                result: None,
                error: Some(failure),
            },
        }
    }
}

impl TryFrom<Envelope> for Answer {
    type Error = &'static str;

    fn try_from(envelope: Envelope) -> Result<Self, Self::Error> {
        match envelope {
            // A `null` result reads back as no result at all; both mean the request had nothing to say.
            Envelope {
                ok: true,
                result,
                error: None,
            } => Ok(Self::Done(result.unwrap_or(Value::Null))),
            Envelope {
                ok: false,
                result: None,
                error: Some(failure),
            } => Ok(Self::Failed(failure)),
            _ => Err(
                "an answer carries a result when `ok` is true and an error when it is false, never both",
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn failure() -> Failure {
        Failure::new(
            Code::UnknownCommand,
            "this canvas has no command `draw`",
            "run `canvas help` for the commands it has",
        )
    }

    #[test]
    fn a_done_answer_is_ok_carries_its_result_and_reads_back_the_same() {
        let answer = Answer::Done(json!({ "board": "plan", "revision": 3 }));
        let line = serde_json::to_string(&answer).unwrap();
        assert_eq!(
            line,
            r#"{"ok":true,"result":{"board":"plan","revision":3}}"#
        );
        assert_eq!(serde_json::from_str::<Answer>(&line).unwrap(), answer);
        assert!(answer.is_ok());
    }

    #[test]
    fn a_failed_answer_is_not_ok_carries_its_error_and_reads_back_the_same() {
        let answer = Answer::Failed(failure());
        let line = serde_json::to_string(&answer).unwrap();
        assert_eq!(
            line,
            r#"{"ok":false,"error":{"code":"unknown_command","message":"this canvas has no command `draw`","hint":"run `canvas help` for the commands it has"}}"#
        );
        assert_eq!(serde_json::from_str::<Answer>(&line).unwrap(), answer);
        assert!(!answer.is_ok());
    }

    #[test]
    fn a_null_result_reads_back_as_null() {
        let answer = Answer::done(());
        let line = serde_json::to_string(&answer).unwrap();
        assert_eq!(line, r#"{"ok":true,"result":null}"#);
        assert_eq!(serde_json::from_str::<Answer>(&line).unwrap(), answer);
    }

    #[test]
    fn an_answer_with_both_or_neither_of_result_and_error_is_refused() {
        let error = serde_json::to_value(failure()).unwrap();
        for wrong in [
            json!({ "ok": true, "error": error }),
            json!({ "ok": false }),
            json!({ "ok": false, "result": 1, "error": error }),
        ] {
            assert!(
                serde_json::from_value::<Answer>(wrong.clone()).is_err(),
                "{wrong} was accepted"
            );
        }
    }

    #[test]
    fn keys_and_codes_that_a_canvas_of_another_build_adds_are_passed_over() {
        let done = json!({ "ok": true, "result": 1, "warning": "a key from a later build" });
        assert_eq!(
            serde_json::from_value::<Answer>(done).unwrap(),
            Answer::Done(json!(1))
        );

        let failed = json!({
            "ok": false,
            "error": {
                "code": "board_frozen",
                "message": "the board is frozen",
                "hint": "unfreeze it",
                "since": 12
            }
        });
        let Answer::Failed(failure) = serde_json::from_value::<Answer>(failed).unwrap() else {
            panic!("a failed answer read as done");
        };
        assert_eq!(failure.code, Code::Unknown);
        assert_eq!(failure.message, "the board is frozen");
        assert_eq!(failure.hint, "unfreeze it");
    }

    #[test]
    fn a_long_hint_that_several_problems_share_is_said_once_and_the_later_ones_name_where() {
        let long = "write the document as JSON, with each of its many parts as the reference for a document says it";
        assert!(long.len() > MOST_REPEATED_HINT);
        let problem = |at: &str, hint: &str| {
            Problem::new(
                at,
                None,
                Failure::new(Code::BadDocument, "it does not read", hint),
            )
        };
        let failure = Failure::document(vec![
            problem("items[0]", long),
            problem("items[1]", "name a file"),
            problem("items[2]", long),
            problem("items[3]", "name a file"),
            problem(
                "items[4]",
                "another long hint, of more than eighty bytes, that only this one problem is given here",
            ),
            problem("items[5]", long),
        ]);
        let hints: Vec<&str> = failure
            .problems
            .iter()
            .map(|problem| problem.hint.as_str())
            .collect();
        assert_eq!(
            hints,
            [
                long,
                "name a file",
                "the same as at `items[0]`",
                "name a file",
                "another long hint, of more than eighty bytes, that only this one problem is given here",
                "the same as at `items[0]`",
            ],
            "a short hint is repeated as it is: naming the first would be no shorter"
        );
        assert!(failure.message.contains("6 problems"));
        assert!(
            failure
                .message
                .ends_with("the first: items[0]: it does not read")
        );
        // The first problem's words begin the failure's own, which leaves the rest of a long one to the list.
        let long_words = format!(
            "unknown field `words`, expected one of {}",
            "`a`, ".repeat(100)
        );
        let wordy = Failure::document(vec![Problem::new(
            "items[0]",
            None,
            Failure::new(Code::BadDocument, long_words.clone(), "h"),
        )]);
        let said: String = long_words.chars().take(MOST_FIRST_CHARS).collect();
        assert!(
            wordy.message.ends_with(&format!(": items[0]: {said}...")),
            "{}",
            wordy.message
        );
        assert_eq!(wordy.problems[0].message, long_words);
        // A patch's and a call's problems alike, and a list of one is as it was.
        let patch = Failure::patch(vec![
            problem("changes[0]", long),
            problem("changes[1]", long),
        ]);
        assert_eq!(patch.problems[1].hint, "the same as at `changes[0]`");
        let values = Failure::values(vec![problem("values.bpm", long)]);
        assert_eq!(values.problems[0].hint, long);
        // Read back, it is what was written: a reader gets the place, as the writer gave it.
        let line = serde_json::to_string(&Answer::Failed(patch.clone())).unwrap();
        assert_eq!(
            serde_json::from_str::<Answer>(&line).unwrap(),
            Answer::Failed(patch)
        );
    }

    #[test]
    fn every_code_is_written_in_snake_case_and_reads_back() {
        let table = [
            (Code::UnknownCommand, "unknown_command"),
            (Code::BadArguments, "bad_arguments"),
            (Code::BadRequest, "bad_request"),
            (Code::ProtocolMismatch, "protocol_mismatch"),
            (Code::OlderCanvas, "older_canvas"),
            (Code::NotRunning, "not_running"),
            (Code::SessionRequired, "session_required"),
            (Code::BadId, "bad_id"),
            (Code::NoSuchBoard, "no_such_board"),
            (Code::NoSuchItem, "no_such_item"),
            (Code::NoSuchNote, "no_such_note"),
            (Code::NoSuchRevision, "no_such_revision"),
            (Code::NoSuchState, "no_such_state"),
            (Code::NoSuchClock, "no_such_clock"),
            (Code::NoSuchContent, "no_such_content"),
            (Code::BadContent, "bad_content"),
            (Code::BadLayout, "bad_layout"),
            (Code::TooLarge, "too_large"),
            (Code::BadDocument, "bad_document"),
            (Code::StoreFull, "store_full"),
            (Code::FellBehind, "fell_behind"),
            (Code::Io, "io"),
            (Code::BadScript, "bad_script"),
            (Code::Internal, "internal"),
        ];
        assert_eq!(
            table.map(|(code, _)| code),
            Code::ALL,
            "the table and Code::ALL list the same codes in the same order"
        );
        for (code, name) in table {
            assert_eq!(code.name(), name);
            assert_eq!(serde_json::to_value(code).unwrap(), json!(name));
            assert_eq!(serde_json::from_value::<Code>(json!(name)).unwrap(), code);
        }
        assert!(!Code::ALL.contains(&Code::Unknown));
    }

    #[test]
    fn a_protocol_mismatch_names_both_versions_and_the_way_out() {
        let failure = Failure::protocol_mismatch(2, 1);
        assert_eq!(failure.code, Code::ProtocolMismatch);
        assert!(
            failure.message.contains("protocol 2"),
            "{}",
            failure.message
        );
        assert!(
            failure.message.contains("protocol 1"),
            "{}",
            failure.message
        );
        assert!(failure.hint.contains("canvas restart"), "{}", failure.hint);
    }

    #[test]
    fn a_document_with_problems_lists_each_with_its_place_and_names_the_first_in_its_message() {
        let figure: Id = "figure".parse().unwrap();
        let problems = vec![
            Problem::new(
                "items[1]",
                Some(&figure),
                Failure::new(
                    Code::NoSuchContent,
                    "the store has no `0e7d`",
                    "put it first",
                ),
            ),
            Problem::new(
                "layout",
                None,
                Failure::new(Code::BadLayout, "the layout names `x`", "leave it out"),
            ),
        ];

        let document = Failure::document(problems.clone());
        let one = Failure::document(problems[..1].to_vec());
        let line = serde_json::to_string(&Answer::Failed(document.clone())).unwrap();

        assert_eq!(document.code, Code::BadDocument);
        assert_eq!(
            document.message,
            "the document has 2 problems, and nothing was changed; the first: items[1]: the store has no `0e7d`"
        );
        assert_eq!(
            one.message,
            "the document has a problem, and nothing was changed: items[1]: the store has no `0e7d`"
        );
        assert!(line.ends_with(
            r#""problems":[{"at":"items[1]","item":"figure","code":"no_such_content","message":"the store has no `0e7d`","hint":"put it first"},{"at":"layout","code":"bad_layout","message":"the layout names `x`","hint":"leave it out"}]}}"#
        ), "{line}");
        assert_eq!(
            serde_json::from_str::<Answer>(&line).unwrap(),
            Answer::Failed(document)
        );
        // Any other failure has none, and leaves the field out.
        let plain = serde_json::to_value(failure()).unwrap();
        assert_eq!(plain.get("problems"), None);
    }

    #[test]
    fn a_state_set_with_problems_says_them_of_the_call() {
        let problems = vec![Problem::new(
            "values.bpm",
            None,
            Failure::new(
                Code::NoSuchState,
                "the board `plan` declares no `bpm`",
                "declare it",
            ),
        )];

        let values = Failure::values(problems);

        assert_eq!(values.code, Code::BadDocument);
        assert_eq!(
            values.message,
            "the call has a problem, and nothing was changed: values.bpm: the board `plan` declares no `bpm`"
        );
        assert!(
            values.hint.contains("send the call again"),
            "{}",
            values.hint
        );
    }
}
