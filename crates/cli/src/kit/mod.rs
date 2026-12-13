//! The kit: commands that turn a few arguments into a board document, which the command line applies as `canvas
//! board apply` applies one read from a file (docs/plan.md, "The kit").
//!
//! A kit command only writes. It names the board ([`Kit::board`]), and then writes the document, the JSON a person
//! could write for `board apply` ([`crate::document`] reads it), and says what it adds to the canvas's answer, and what
//! it waits for once the board is applied ([`Written`]). The command line checks the session between the two, so that
//! nothing is opened for a call the canvas would refuse, then reads and checks the document as it reads a file's,
//! sends the contents the canvas's store lacks, and applies the board in one call; for a command that waits, it then
//! reads the session's events until the one waited for comes or the time is up ([`Wait`]). So a kit command asks
//! nothing new of the canvas, and is tested by the document it writes. A problem with what it was given is said as a
//! problem of that document, at the item written for it, or, for what a command reads besides its words, such as the
//! question `canvas ask` reads, as a problem of its arguments, at its place there.
//!
//! A kit command's module holds the whole of it: what it takes, what `canvas help` says it does, with an example,
//! and what it writes.
//!
//! One kit command does more than write: `canvas guitar quiz` is a helper, which keeps running after its board is
//! applied and answers the person's presses on it itself ([`helper`], [`guitar::quiz`]).

pub mod ask;
pub mod chart;
pub mod chat;
pub mod code;
pub mod colour;
pub mod compare;
pub mod diff;
pub mod guitar;
pub mod helper;
pub mod show;
pub mod slides;
pub mod source;

use serde_json::{Map, Value};
use symbios_canvas_protocol::{By, Failure, Id};

use crate::Env;
use crate::words::Words;

/// A kit command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kit {
    /// `canvas show`: files on a board, each as the kind its name or its first bytes say ([`show`]).
    Show,
    /// `canvas ask`: a question for the person, on a board of its own, answered with a choice or words ([`ask`]).
    Ask,
    /// `canvas code`: a source file, or lines of it, as a code view in the kit's colours ([`code`]).
    Code,
    /// `canvas diff`: what changed from one file to another, as a code view of a diff ([`diff`]).
    Diff,
    /// `canvas chat`: a board of one feed the person writes in, a conversation with the agent ([`chat`]).
    Chat,
    /// `canvas chart`: a table's columns as a line, bar or scatter chart ([`chart`]).
    Chart,
    /// `canvas slides`: a Markdown file as a deck of pages that turn by key and by button, with build steps
    /// ([`slides`]).
    Slides,
    /// `canvas compare`: a before and an after, a wipe from one picture to the other or two 3D views that turn
    /// together ([`compare`]).
    Compare,
    /// `canvas guitar chord`: a box for each chord, with its fingering ([`guitar::chord`]).
    GuitarChord,
    /// `canvas guitar scale`: a scale's notes on a fretboard ([`guitar::scale`]).
    GuitarScale,
    /// `canvas guitar circle`: the circle of fifths, with a key marked ([`guitar::circle`]).
    GuitarCircle,
    /// `canvas guitar progression`: a board that plays a song's chords at a tempo the person sets
    /// ([`guitar::progression`]).
    GuitarProgression,
    /// `canvas guitar metronome`: a click on each beat at a tempo the person sets, with a light for the beat of the
    /// bar ([`guitar::metronome`]).
    GuitarMetronome,
}

impl Kit {
    /// The board the kit command applies, as its words name it, made for the session when it lacks one of that id:
    /// known before anything is written, as it reads no file.
    pub fn board(self, words: &Words) -> Result<Id, Failure> {
        match self {
            Self::Show => show::board(words),
            Self::Ask => ask::board(words),
            Self::Code => code::board(words),
            Self::Diff => diff::board(words),
            Self::Chat => chat::board(words),
            Self::Chart => chart::board(words),
            Self::Slides => slides::board(words),
            Self::Compare => compare::board(words),
            Self::GuitarChord
            | Self::GuitarScale
            | Self::GuitarCircle
            | Self::GuitarProgression => guitar::board(words),
            Self::GuitarMetronome => guitar::metronome::board_of(words),
        }
    }

    /// What the kit command writes from its words, and from what they name for it to read in `env`, such as a file or
    /// stdin; or why it writes nothing.
    pub fn write(self, words: &Words, env: &Env) -> Result<Written, Failure> {
        match self {
            Self::Show => show::write(words),
            Self::Ask => ask::write(words, env),
            Self::Code => code::write(words, env),
            Self::Diff => diff::write(words, env),
            Self::Chat => chat::write(words),
            Self::Chart => chart::write(words, env),
            Self::Slides => slides::write(words, env),
            Self::Compare => compare::write(words, env),
            Self::GuitarChord => guitar::chord::write(words),
            Self::GuitarScale => guitar::scale::write(words),
            Self::GuitarCircle => guitar::circle::write(words),
            Self::GuitarProgression => guitar::progression::write(words, env),
            Self::GuitarMetronome => guitar::metronome::write(words),
        }
    }

    /// With the words of a kit command that writes a file in place of applying its board, as `canvas chart --write`
    /// does, the file written from them and from what they name for it to read in `env`, and the answer, or why it
    /// was not written; `None` for a command that applies its board, which needs no canvas for this.
    pub fn write_file(self, words: &Words, env: &Env) -> Option<Result<Value, Failure>> {
        match self {
            Self::Chart => chart::write_file(words, env),
            _ => None,
        }
    }
}

/// What a kit command writes: the document its board is to become, and what the agent is told once it has.
#[derive(Debug, Clone, PartialEq)]
pub struct Written {
    /// The document, as `canvas board apply` reads one from a file.
    pub document: Value,
    /// Whether the board's tab comes to the front inside the canvas in the same call, as `--show` asks of `board
    /// apply`.
    pub show: bool,
    /// Whether every value of the board's state starts again from its starting value, as `--reset-state` asks of
    /// `board apply`.
    pub reset_state: bool,
    /// What the command waits for once the board is applied; `None` for a command that does not wait.
    pub wait: Option<Wait>,
    /// The fields added to the canvas's answer once the board is applied: what the agent could not tell from that
    /// answer, and needs for its next change, such as the ids the command gave.
    pub adds: Map<String, Value>,
}

/// What a kit command waits for once its board is applied: the first event of the session's log that answers this
/// ask ([`Wait::is_answer`]), which the command line reads once the board is applied, from `since` on, page by page,
/// for at most `secs` seconds from the command's start; once they are up, it still reads what the log holds by then.
/// The answer adds the event, as `canvas events` prints it, or `null` when none came in time. The reading and the
/// waiting move nothing on for the agent: the events stay for `canvas events` as they were, and those read past stay
/// unread on the person's board, as the pages are read as peeks; the answer is read once more on its own, and so is
/// given to the agent (canvas #46).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wait {
    /// What the board's `send` action calls the event waited for, and the value of the board's state that holds the
    /// answer, which the `send` carries.
    pub what: &'static str,
    /// The token of this ask, made fresh for it, which the board's state holds as [`ASKED`](ask::ASKED) and each `send`
    /// of the board names, so that an answer to an earlier ask of the board, which names that ask's token, is told
    /// apart.
    pub asked: String,
    /// How long to wait at most, in seconds, from 1 to
    /// [`MAX_WAIT_SECS`](symbios_canvas_protocol::MAX_WAIT_SECS).
    pub secs: u32,
    /// Where the reading of the session's log starts: the number of an event the agent saw, or 0.
    pub since: u64,
}

impl Wait {
    /// Whether `event`, as `canvas events` prints it, is this ask's answer on `board`: a `send` of that board whose
    /// `what` is the wait's, set off by the person or, in tests, the stand-in, whose values name this ask's token as
    /// [`ASKED`](ask::ASKED), and hold words in the value the answer is carried in, not blank once trimmed. So an
    /// answer to an earlier ask of the board, which names another token, a board of a build before tokens, which names
    /// none, a `send` an agent's change set off, and a blank answer, as from Enter in an empty field, are none.
    pub fn is_answer(&self, board: &Id, event: &Value) -> bool {
        let values = &event["payload"]["values"];
        event["board"] == board.as_str()
            && event["kind"] == "send"
            && event["payload"]["what"] == self.what
            && [By::Person, By::StandIn]
                .iter()
                .any(|by| event["by"] == by.name())
            && values[ask::ASKED] == self.asked.as_str()
            && values[self.what]
                .as_str()
                .is_some_and(|answer| !answer.trim().is_empty())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A wait for the answer of the ask whose token is `asked`.
    fn wait(asked: &str) -> Wait {
        Wait {
            what: ask::ANSWER,
            asked: asked.to_owned(),
            secs: 20,
            since: 0,
        }
    }

    /// An answer to the ask whose token is `0123456789abcdef` on board `go`, by the person, as `canvas events` prints
    /// it, with `change` made to it.
    fn answer(change: impl FnOnce(&mut Value)) -> Value {
        let mut event = json!({
            "seq": 7, "time": 1_765_400_000.5, "session": "s1", "board": "go", "by": "person", "kind": "send",
            "payload": {
                "what": "answer",
                "values": {"answer": "later", "asked": "0123456789abcdef"},
                "item": "choice-2",
                "label": "Not now"
            }
        });
        change(&mut event);
        event
    }

    #[test]
    fn an_answer_is_a_send_of_the_board_by_the_person_or_the_stand_in_that_names_this_asks_token_and_holds_words()
     {
        let wait = wait("0123456789abcdef");
        let board = Id::new("go").unwrap();
        let is_answer = |change: fn(&mut Value)| wait.is_answer(&board, &answer(change));

        assert!(is_answer(|_| {}), "a good answer");
        assert!(
            is_answer(|event| event["by"] = json!("stand_in")),
            "the stand-in's, in tests"
        );
        assert!(
            is_answer(|event| event["payload"]["values"]["answer"] = json!(" Ten days. ")),
            "words with spaces around them"
        );
        for (change, why) in [
            (
                (|event| event["board"] = json!("other")) as fn(&mut Value),
                "another board",
            ),
            (
                |event| {
                    event["kind"] = json!("press");
                    event["payload"] = json!({"item": "choice-2", "label": "Not now"});
                },
                "another kind",
            ),
            (
                |event| event["payload"]["what"] = json!("picked"),
                "another `what`",
            ),
            (|event| event["by"] = json!("agent"), "by the agent"),
            (
                |event| event["payload"]["values"]["asked"] = json!("fedcba9876543210"),
                "another ask's token",
            ),
            (
                |event| {
                    event["payload"]["values"]
                        .as_object_mut()
                        .unwrap()
                        .remove("asked");
                },
                "no token, as from a board of a build before tokens",
            ),
            (
                |event| event["payload"]["values"]["answer"] = json!(""),
                "a blank answer",
            ),
            (
                |event| event["payload"]["values"]["answer"] = json!(" \t\n "),
                "an answer of spaces",
            ),
            (
                |event| {
                    event["payload"]["values"]
                        .as_object_mut()
                        .unwrap()
                        .remove("answer");
                },
                "no answer",
            ),
        ] {
            assert!(!is_answer(change), "{why}");
        }
    }
}
