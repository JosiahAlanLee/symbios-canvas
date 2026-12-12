//! Helpers (canvas #54): processes on the command line's side that hold a watch and answer their board's events in
//! milliseconds, with values of its state and patches, for logic a board cannot hold, such as checking an answer and
//! choosing the next question. The agent starts one in the background and hears from it when it ends; nothing the
//! person does on its board costs the agent a turn.
//!
//! A helper works in a session of its own, so that the agent's own watcher never wakes for its board, and so that the
//! board's subtitle says whether the helper listens: once it has gone, the board says that its session is not
//! listening, as a board says of an agent that has gone. This module is the loop any helper can use: [`Watch`] reads
//! the session's events on a thread of its own into a channel, and [`run`] waits on that channel with a timeout for
//! the helper's timers, hands it each of the person's events of its board ([`is_heard`]) and passes over the rest, asks
//! every [`CHECK_EVERY`] while it hears nothing whether its board is still there, and ends on the helper's word, on
//! its board's removal, on a watch that ends, or when nobody answered for its idle time. [`Calls`] sends the helper's
//! calls for its board, and tells a board that has gone ([`Ended::Removed`]) from any other refusal.

use std::io;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;
use symbios_canvas_protocol::{By, Call, Code, Failure, Id, Request};

use crate::client::{self, Refusal};

/// How often a helper that hears nothing asks whether its board is still there: a board an agent removed ends its
/// helper within this time, with [`Ended::Removed`].
pub const CHECK_EVERY: Duration = Duration::from_secs(10);

/// How long a helper waits for the answer of its watch.
const OPEN_WITHIN: Duration = Duration::from_secs(35);

/// Why a helper ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Ended {
    /// The person ended it, as with a board's Done.
    Done,
    /// Nobody answered for this long.
    Idle(Duration),
    /// Its board was removed, which the helper found at its next call or at its check ([`CHECK_EVERY`]).
    Removed,
    /// The canvas ended, its watch ended, or a call was refused otherwise: the failure, which the helper's last line
    /// says.
    Failed(Refusal),
}

impl Ended {
    /// The word its last line gives it: `done`, `idle`, `removed`, or `failed`.
    pub fn word(&self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Idle(_) => "idle",
            Self::Removed => "removed",
            Self::Failed(_) => "failed",
        }
    }
}

/// What a helper does with what [`run`] hands it. Each method answers `Some` to end the helper, with why.
pub trait Helps {
    /// Answers one of the person's events on its board ([`is_heard`]), heard at `now`.
    fn heard(&mut self, event: &Value, now: Instant) -> Option<Ended>;
    /// When its own timer is due, if it has one: [`run`] wakes it then ([`Helps::wake`]).
    fn due(&self) -> Option<Instant>;
    /// Wakes it at its timer.
    fn wake(&mut self, now: Instant) -> Option<Ended>;
    /// Asks whether its board is still there, as it has heard nothing for [`CHECK_EVERY`].
    fn check(&mut self) -> Option<Ended>;
}

/// What the thread of a [`Watch`] hands on.
#[derive(Debug)]
pub enum Heard {
    /// A line of the watch: its answer first, then one event a line.
    Line(Value),
    /// The watch ended: the canvas's refusal or last line, or the command line's failure, such as `not_running` for a
    /// canvas that ended.
    Ended(Refusal),
}

/// A watch of a session's events, read on a thread of its own into [`Watch::lines`], which ends when the watch does
/// or when it is closed ([`Watch::close`]), as it is when dropped.
pub struct Watch {
    /// The events, one a line, after the watch's answer, and last why it ended.
    pub lines: Receiver<Heard>,
    /// A second handle on its connection, to close it with.
    held: Option<UnixStream>,
}

impl Watch {
    /// Opens a watch of `session` on the canvas on `socket` from after the event `since`, and waits for its answer: the
    /// watch once the canvas answered it, or the canvas's refusal.
    pub fn open(socket: &Path, session: &Id, since: u64) -> Result<Self, Refusal> {
        let (send, lines) = mpsc::channel();
        let (hold, held) = mpsc::channel();
        let call = Call::new(Some(session.clone()), Request::Watch { since });
        let socket = socket.to_owned();
        thread::spawn(move || {
            let each = send.clone();
            let ended = client::watch_held(
                &socket,
                &call,
                &mut |stream| {
                    // INTENTIONAL: the opener may have stopped waiting; the watch then ends with its reader.
                    let _ = hold.send(stream);
                },
                &mut |line| {
                    let value = serde_json::from_str(line).map_err(io::Error::other)?;
                    each.send(Heard::Line(value))
                        .map_err(|_| io::Error::other("the helper has gone"))
                },
            );
            let refusal = match ended {
                Ok(reply) => match reply.into_result() {
                    Err(refusal) => refusal,
                    Ok(result) => Refusal::Made(Failure::new(
                        Code::Internal,
                        format!("the watch ended with a line that is no failure: {result}"),
                        "this is a bug in the canvas or in this command line: report it with the command",
                    )),
                },
                Err(failure) => Refusal::Made(failure),
            };
            // INTENTIONAL: a helper that has ended reads no more.
            let _ = send.send(Heard::Ended(refusal));
        });
        match lines.recv_timeout(OPEN_WITHIN) {
            Ok(Heard::Line(_)) => Ok(Self {
                lines,
                held: held.try_recv().ok(),
            }),
            Ok(Heard::Ended(refusal)) => Err(refusal),
            Err(_) => Err(Refusal::Made(Failure::new(
                Code::Io,
                "the canvas did not answer the helper's watch in time",
                "try again; `canvas status` shows whether it still runs",
            ))),
        }
    }

    /// Ends the watch: its connection shut, which the canvas reads as its reader gone, and which ends its thread.
    pub fn close(&mut self) {
        if let Some(held) = self.held.take() {
            // INTENTIONAL: a connection the canvas closed already needs no shutting.
            let _ = held.shutdown(Shutdown::Both);
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.close();
    }
}

/// Whether `event`, a line of a watch, is one a helper of `board` answers: a `send` of that board, set off by the
/// person or, in tests, by the stand-in. Every other event, an agent's or a clock's, of another board, or of another
/// kind, is passed over.
pub fn is_heard(event: &Value, board: &Id) -> bool {
    event["board"] == board.as_str()
        && event["kind"] == "send"
        && [By::Person, By::StandIn]
            .iter()
            .any(|by| event["by"] == by.name())
}

/// Runs a helper of `board` until it ends: waits on `lines`, a watch's ([`Watch`]), with a timeout for the helper's
/// timer ([`Helps::due`]), for its check every [`CHECK_EVERY`] while it hears nothing ([`Helps::check`]), and for its
/// idle end, `idle` after the last of the person's events it heard, or after it started; hands it each event
/// [`is_heard`] says it answers, and passes over the rest. Times come from `now`, a clock a test passes in.
pub fn run(
    lines: &Receiver<Heard>,
    board: &Id,
    helps: &mut dyn Helps,
    idle: Duration,
    now: &dyn Fn() -> Instant,
) -> Ended {
    let mut heard_at = now();
    let mut checked_at = heard_at;
    loop {
        let at = now();
        let idle_at = heard_at + idle;
        if at >= idle_at {
            return Ended::Idle(idle);
        }
        if let Some(due) = helps.due()
            && due <= at
        {
            if let Some(ended) = helps.wake(at) {
                return ended;
            }
            continue;
        }
        if at >= checked_at + CHECK_EVERY {
            checked_at = at;
            if let Some(ended) = helps.check() {
                return ended;
            }
            continue;
        }
        let wake = [Some(idle_at), helps.due(), Some(checked_at + CHECK_EVERY)]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(idle_at);
        match lines.recv_timeout(wake.saturating_duration_since(at)) {
            Ok(Heard::Line(event)) if is_heard(&event, board) => {
                let at = now();
                (heard_at, checked_at) = (at, at);
                if let Some(ended) = helps.heard(&event, at) {
                    return ended;
                }
            }
            Ok(Heard::Line(_)) | Err(RecvTimeoutError::Timeout) => {}
            Ok(Heard::Ended(refusal)) => return Ended::Failed(refusal),
            Err(RecvTimeoutError::Disconnected) => {
                return Ended::Failed(Refusal::Made(Failure::new(
                    Code::NotRunning,
                    "the helper's watch ended with no line more",
                    "`canvas status` shows whether the canvas still runs",
                )));
            }
        }
    }
}

/// The calls a helper sends for its board, in its session.
#[derive(Debug, Clone)]
pub struct Calls {
    socket: PathBuf,
    session: Id,
    board: Id,
}

impl Calls {
    /// Calls for `board` of `session` on the canvas on `socket`.
    pub fn new(socket: PathBuf, session: Id, board: Id) -> Self {
        Self {
            socket,
            session,
            board,
        }
    }

    /// The board.
    pub fn board(&self) -> &Id {
        &self.board
    }

    /// Sends `request`, and answers its result; a board the session no longer has, [`Ended::Removed`]; any other
    /// refusal, [`Ended::Failed`] with it, the canvas's line kept.
    pub fn call(&self, request: Request) -> Result<Value, Ended> {
        let call = Call::new(Some(self.session.clone()), request);
        let reply = client::call(&self.socket, &call)
            .map_err(|failure| Ended::Failed(Refusal::Made(failure)))?;
        reply.into_result().map_err(|refusal| {
            if refusal.failure().code == Code::NoSuchBoard {
                Ended::Removed
            } else {
                Ended::Failed(refusal)
            }
        })
    }

    /// Whether the board is still there: a `state_get` of its values, which answers [`Ended::Removed`] once it has
    /// gone.
    pub fn check(&self) -> Result<(), Ended> {
        self.call(Request::StateGet {
            board: self.board.clone(),
            names: Vec::new(),
        })
        .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::mpsc::Sender;

    use serde_json::json;

    use super::*;

    /// A helper that records what it heard, moves the test's clock on by `advance` as it hears each event, and ends
    /// at a `send` whose `what` is `done`.
    struct Recorder {
        clock: Rc<Cell<Instant>>,
        advance: Vec<Duration>,
        heard: Vec<Value>,
        checks: usize,
    }

    impl Helps for Recorder {
        fn heard(&mut self, event: &Value, _now: Instant) -> Option<Ended> {
            self.heard.push(event.clone());
            if event["payload"]["what"] == "done" {
                return Some(Ended::Done);
            }
            let by = self.advance.remove(0);
            self.clock.set(self.clock.get() + by);
            None
        }

        fn due(&self) -> Option<Instant> {
            None
        }

        fn wake(&mut self, _now: Instant) -> Option<Ended> {
            None
        }

        fn check(&mut self) -> Option<Ended> {
            self.checks += 1;
            None
        }
    }

    /// An event of `board`, set off by `by`, of the kind `kind`, whose `send` calls it `what`.
    fn event(board: &str, by: &str, kind: &str, what: &str) -> Value {
        json!({
            "seq": 1, "time": 1_765_400_000.5, "session": "s1-quiz", "board": board, "by": by, "kind": kind,
            "payload": {"what": what, "values": {"q": 1}, "key": "Num1"}
        })
    }

    /// The lines of a watch, `events`, sent ahead, with the sender kept so that the channel stays open.
    fn lines(events: Vec<Value>) -> (Sender<Heard>, Receiver<Heard>) {
        let (send, lines) = mpsc::channel();
        for event in events {
            send.send(Heard::Line(event)).unwrap();
        }
        (send, lines)
    }

    fn recorder(clock: &Rc<Cell<Instant>>, advance: &[u64]) -> Recorder {
        Recorder {
            clock: Rc::clone(clock),
            advance: advance
                .iter()
                .map(|minutes| Duration::from_secs(minutes * 60))
                .collect(),
            heard: Vec::new(),
            checks: 0,
        }
    }

    #[test]
    fn only_the_persons_and_the_stand_ins_sends_on_its_own_board_are_heard() {
        let board = Id::new("quiz").unwrap();

        assert!(is_heard(&event("quiz", "person", "send", "answer"), &board));
        assert!(is_heard(&event("quiz", "stand_in", "send", "next"), &board));
        for (event, why) in [
            (event("other", "person", "send", "answer"), "another board"),
            (event("quiz", "agent", "send", "answer"), "an agent's"),
            (event("quiz", "clock", "send", "answer"), "a clock's"),
            (event("quiz", "person", "note", "answer"), "a note"),
            (event("quiz", "person", "press", "answer"), "a press"),
        ] {
            assert!(!is_heard(&event, &board), "{why}");
        }
    }

    #[test]
    fn a_helper_ends_idle_once_nobody_answered_for_its_idle_time_by_the_clock_it_is_given() {
        let idle = Duration::from_secs(30 * 60);
        let clock = Rc::new(Cell::new(Instant::now()));
        let now = {
            let clock = Rc::clone(&clock);
            move || clock.get()
        };
        let board = Id::new("quiz").unwrap();

        // The person answers, and then nothing comes for 31 minutes: the helper ends idle, having heard only that
        // answer, with no wait of its own.
        let (_keep, heard) = lines(vec![event("quiz", "person", "send", "answer")]);
        let mut helper = recorder(&clock, &[31]);
        assert_eq!(
            run(&heard, &board, &mut helper, idle, &now),
            Ended::Idle(idle)
        );
        assert_eq!(helper.heard.len(), 1);

        // Answers 20 minutes apart keep it going past 30 minutes from its start: at 40 minutes it reads on, to Done.
        // Between them, an agent's event and another board's are passed over, and the checks every 10 seconds of a
        // helper that hears nothing run.
        let (_keep, heard) = lines(vec![
            event("quiz", "person", "send", "answer"),
            event("quiz", "agent", "send", "answer"),
            event("other", "person", "send", "answer"),
            event("quiz", "stand_in", "send", "next"),
            event("quiz", "person", "send", "done"),
        ]);
        let mut helper = recorder(&clock, &[20, 20]);
        assert_eq!(run(&heard, &board, &mut helper, idle, &now), Ended::Done);
        let heard: Vec<&Value> = helper.heard.iter().map(|event| &event["by"]).collect();
        assert_eq!(
            heard,
            [&json!("person"), &json!("stand_in"), &json!("person")]
        );
        assert_eq!(
            helper.checks, 2,
            "one check after each 20 minutes heard nothing"
        );
    }

    #[test]
    fn a_watch_that_ends_ends_the_helper_with_its_failure() {
        let board = Id::new("quiz").unwrap();
        let clock = Rc::new(Cell::new(Instant::now()));
        let now = {
            let clock = Rc::clone(&clock);
            move || clock.get()
        };
        let idle = Duration::from_secs(60);

        let (send, heard) = mpsc::channel();
        send.send(Heard::Ended(Refusal::Made(Failure::new(
            Code::NotRunning,
            "the canvas ended, and the watch with it",
            "start it again",
        ))))
        .unwrap();
        let ended = run(&heard, &board, &mut recorder(&clock, &[]), idle, &now);
        let Ended::Failed(refusal) = ended else {
            panic!("{ended:?}");
        };
        assert_eq!(refusal.failure().code, Code::NotRunning);
        assert_eq!(Ended::Failed(refusal).word(), "failed");

        // A watch whose thread has gone with no last line ends it as not running.
        drop(send);
        let ended = run(&heard, &board, &mut recorder(&clock, &[]), idle, &now);
        assert!(
            matches!(&ended, Ended::Failed(refusal) if refusal.failure().code == Code::NotRunning),
            "{ended:?}"
        );
    }
}
