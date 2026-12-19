//! Calls: one request to the running canvas over its socket, and its answer; and a `watch`, whose events follow its
//! answer on the same connection ([`watch`]).

use std::io::{self, BufReader, Write as _};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use serde_json::Value;
use symbios_canvas_protocol::{
    Answer, Call, Code, Failure, MAX_LINE_BYTES, MAX_SMALL_LINE_BYTES, PROTOCOL_VERSION, Request,
    read_line,
};

/// How much longer than the canvas a client waits, so that the canvas's own answer, which says what took too long,
/// comes first.
const MARGIN: Duration = Duration::from_secs(5);

/// The canvas's answer to one call: the line as it came, which the command line prints as it is, and what it says.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    /// The answer line, without its newline.
    pub line: String,
    /// The answer, read from the line.
    pub answer: Answer,
}

impl Reply {
    /// The result of a done answer, or a failed one as a [`Refusal`] that keeps its line.
    pub fn into_result(self) -> Result<Value, Refusal> {
        match self.answer {
            Answer::Done(result) => Ok(result),
            Answer::Failed(failure) => Err(Refusal::Passed {
                line: self.line,
                failure,
            }),
        }
    }
}

/// Why a command did not work: a failure of the command line's own, or the canvas's failed answer, which is printed
/// as it came, so that a code or a field this build does not know keeps its name.
#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    /// The command line's own failure, such as no canvas on the socket.
    Made(Failure),
    /// The canvas's failed answer: its line, and the failure read from it.
    Passed {
        /// The answer line, without its newline.
        line: String,
        /// The failure, as it reads.
        failure: Failure,
    },
}

impl Refusal {
    /// The failure, as it reads.
    pub fn failure(&self) -> &Failure {
        match self {
            Self::Made(failure) | Self::Passed { failure, .. } => failure,
        }
    }
}

impl From<Failure> for Refusal {
    fn from(failure: Failure) -> Self {
        Self::Made(failure)
    }
}

/// `result`, the canvas's answer to `command`, as `T`; a bug when it does not read as one.
pub(crate) fn read_answer<T: serde::de::DeserializeOwned>(
    command: &str,
    result: Value,
) -> Result<T, Failure> {
    serde_json::from_value(result).map_err(|error| {
        Failure::new(
            Code::Internal,
            format!("the canvas's answer to `{command}` does not read: {error}"),
            "this is a bug in the canvas or in this command line: report it with the command",
        )
    })
}

/// Whether the canvas whose `status` result is `status` speaks this command line's protocol: a
/// [`Code::ProtocolMismatch`] failure when it does not. Only the version is read, so that the status of a canvas of
/// another build, whose other fields may have changed, still says which version it speaks.
pub fn check_protocol(status: &Value) -> Result<(), Failure> {
    let canvas = status
        .get("protocol")
        .and_then(Value::as_u64)
        .and_then(|version| u32::try_from(version).ok())
        .ok_or_else(|| {
            Failure::new(
                Code::Internal,
                "the canvas's status names no protocol version",
                "this is a bug in the canvas or in this command line: report it with the command",
            )
        })?;
    if canvas == PROTOCOL_VERSION {
        Ok(())
    } else {
        Err(Failure::protocol_mismatch(canvas, PROTOCOL_VERSION))
    }
}

/// Sends `call` to the canvas on `socket` and reads its answer, waiting as long as the canvas may take to give it.
///
/// A call longer than the canvas reads it, [`MAX_LINE_BYTES`] for one that carries content (an `item_put`, a
/// `content_put`, a `board_apply` or a `board_patch`) and [`MAX_SMALL_LINE_BYTES`] for any other, is a
/// [`Code::TooLarge`] failure before it is sent. No canvas there is a [`Code::NotRunning`] failure. A canvas that
/// stops reading a call past its cap answers why before it hangs up, so a send cut short still reads that answer
/// rather than reporting the broken pipe.
pub fn call(socket: &Path, call: &Call) -> Result<Reply, Failure> {
    call_within(socket, call, call.request.answer_within() + MARGIN)
}

/// Sends `call` as [`call`] does, but waits for the answer at most `within`: a canvas that keeps it waiting longer is
/// a [`Code::Io`] failure.
pub fn call_within(socket: &Path, call: &Call, within: Duration) -> Result<Reply, Failure> {
    let (stream, cut) = send(socket, call, within)?;
    read_reply(&stream).map_err(|failure| cut.map_or(failure, |error| connection_failed(&error)))
}

/// Sends a `watch` call to the canvas on `socket`, and hands `each` every line that comes back as it comes, the
/// answer first and then one event a line, until the watch ends. Answers the line that ends it: the canvas's refusal
/// of the call, which `each` is not handed, or the last line of a watch that ended so, such as one that fell behind.
/// A watch that ends with no line more, as when the canvas ends, is a [`Code::NotRunning`] failure; a line `each`
/// fails to take, as when the reader of the command line's output has gone, a [`Code::Io`] failure. The answer is
/// waited for as long as the canvas may take to give it, and the events for as long as the watch lasts.
pub fn watch(
    socket: &Path,
    call: &Call,
    each: &mut dyn FnMut(&str) -> io::Result<()>,
) -> Result<Reply, Failure> {
    watch_held(socket, call, &mut |_| {}, each)
}

/// Follows a watch as [`watch`] does, and first hands `hold` a second handle on its connection, once the call is sent:
/// a helper that ends shuts it down with that handle, which ends the watch at once, as the canvas reads the connection
/// closed, and wakes the thread that reads it (the helpers' `kit::helper` does so). A connection that gives no second
/// handle hands `hold` none, and the watch goes on.
pub fn watch_held(
    socket: &Path,
    call: &Call,
    hold: &mut dyn FnMut(UnixStream),
    each: &mut dyn FnMut(&str) -> io::Result<()>,
) -> Result<Reply, Failure> {
    let (stream, cut) = send(socket, call, call.request.answer_within() + MARGIN)?;
    if let Ok(held) = stream.try_clone() {
        hold(held);
    }
    let mut reader = BufReader::new(&stream);
    let answer = read_reply_from(&mut reader)
        .map_err(|failure| cut.map_or(failure, |error| connection_failed(&error)))?;
    if !answer.answer.is_ok() {
        return Ok(answer);
    }
    each(&answer.line).map_err(|error| not_printed(&error))?;
    stream
        .set_read_timeout(None)
        .map_err(|error| connection_failed(&error))?;
    loop {
        let line = match read_line(&mut reader, MAX_SMALL_LINE_BYTES) {
            Ok(Some(line)) => line,
            // The canvas ended, and the watch with it; a canvas that went at once resets the connection.
            Ok(None) => return Err(watch_ended()),
            Err(failure) if failure.code == Code::Io => return Err(watch_ended()),
            Err(failure) => return Err(failure),
        };
        let value: Value = serde_json::from_str(&line).map_err(|error| {
            Failure::new(
                Code::Internal,
                format!("a line the canvas sent the watch does not read: {error}"),
                "this is a bug in the canvas or in this command line: report it with the command",
            )
        })?;
        // An event has no `ok`; the line that ends the watch is an answer.
        if value.get("ok").is_some() {
            let answer = serde_json::from_value(value).map_err(|error| unreadable(&error))?;
            return Ok(Reply { line, answer });
        }
        each(&line).map_err(|error| not_printed(&error))?;
    }
}

/// The failure of a watch that ended with no line more: the canvas ended.
fn watch_ended() -> Failure {
    Failure::new(
        Code::NotRunning,
        "the canvas ended, and the watch with it",
        "start the canvas again with `canvas start` when it is needed, and watch again from the last `seq` read, \
         with `canvas watch --since <seq>`",
    )
}

/// The failure of a watch whose line could not be handed on.
fn not_printed(error: &io::Error) -> Failure {
    Failure::new(
        Code::Io,
        format!("a line of the watch could not be printed: {error}"),
        "keep reading the command's output while the watch lasts",
    )
}

/// Sends `call` to the canvas on `socket`, with its answer waited for at most `within`: the connection, to read the
/// answer from, and the error of a send that the canvas cut short by hanging up, whose answer may still say why. See
/// [`call`] for the failures.
fn send(
    socket: &Path,
    call: &Call,
    within: Duration,
) -> Result<(UnixStream, Option<io::Error>), Failure> {
    let mut line = serde_json::to_vec(call).map_err(|error| {
        Failure::new(
            Code::Internal,
            format!("the command line could not write the call as JSON: {error}"),
            "this is a bug in the command line: report it with the command",
        )
    })?;
    check_length(&call.request, line.len())?;
    line.push(b'\n');
    let mut stream = UnixStream::connect(socket).map_err(|error| unreachable(socket, &error))?;
    stream
        .set_read_timeout(Some(within))
        .map_err(|error| connection_failed(&error))?;
    if let Err(error) = stream.write_all(&line) {
        return match error.kind() {
            io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset => Ok((stream, Some(error))),
            _ => Err(connection_failed(&error)),
        };
    }
    Ok((stream, None))
}

/// Whether a call line of `length` bytes keeps to the cap the canvas reads `request` with: [`MAX_LINE_BYTES`] for a
/// call that carries content ([`Request::carries_content`]), [`MAX_SMALL_LINE_BYTES`] for any other. A content within
/// its own cap can still pass it, as JSON writes a text's line ends, tabs, quotes and backslashes in two bytes each and
/// its other control characters in six, and the canvas's refusal could not say so.
fn check_length(request: &Request, length: usize) -> Result<(), Failure> {
    let (cap, hint) = match request {
        request if Request::carries_content(request.command()) => (
            MAX_LINE_BYTES,
            "split the content over several items: in the call, a text's line ends, tabs, quotes and backslashes \
             take two bytes each, and its other control characters six",
        ),
        Request::Snapshot {
            moments: Some(moments),
            ..
        } if moments.len() > 1 => (
            MAX_SMALL_LINE_BYTES,
            "a snapshot's moments share its call, and each --at carries every --state value again: give fewer --at, or \
             shorter values",
        ),
        _ => (MAX_SMALL_LINE_BYTES, "send less at once"),
    };
    if length <= cap {
        return Ok(());
    }
    Err(Failure::new(
        Code::TooLarge,
        format!(
            "the call holds {length} bytes, past the cap of {cap} with which the canvas reads it"
        ),
        hint,
    ))
}

/// The one answer on `stream`.
fn read_reply(stream: &UnixStream) -> Result<Reply, Failure> {
    read_reply_from(&mut BufReader::new(stream))
}

/// The answer that `reader` reads next.
fn read_reply_from(reader: &mut impl io::BufRead) -> Result<Reply, Failure> {
    // An answer has no cap of its own; the longest one, a snapshot's, keeps within a call's.
    let line = read_line(reader, MAX_LINE_BYTES)?.ok_or_else(|| {
        Failure::new(
            Code::Io,
            "the canvas closed the connection without answering",
            "try again; `canvas status` shows whether it still runs",
        )
    })?;
    let answer = serde_json::from_str(&line).map_err(|error| unreadable(&error))?;
    Ok(Reply { line, answer })
}

fn unreadable(error: &serde_json::Error) -> Failure {
    Failure::new(
        Code::Internal,
        format!("the canvas's answer does not read: {error}"),
        "this is a bug in the canvas or in this command line: report it with the command",
    )
}

fn unreachable(socket: &Path, error: &io::Error) -> Failure {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => Failure::new(
            Code::NotRunning,
            format!("no canvas answers on {}", socket.display()),
            "start one with `canvas start`",
        ),
        _ => Failure::new(
            Code::Io,
            format!(
                "could not reach the canvas at {}: {error}",
                socket.display()
            ),
            "check CANVAS_SOCKET and XDG_RUNTIME_DIR, then try again",
        ),
    }
}

fn connection_failed(error: &io::Error) -> Failure {
    Failure::new(
        Code::Io,
        format!("the connection to the canvas failed: {error}"),
        "try again; `canvas status` shows whether it still runs",
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::{BufRead as _, Read as _};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::thread;
    use std::time::Instant;

    use serde_json::json;
    use symbios_canvas_protocol::{Content, Id, Item, Request};

    use super::*;

    /// A directory of its own for one test, short enough to hold a socket, removed when the test ends.
    pub(crate) struct TestDir(PathBuf);

    impl TestDir {
        pub(crate) fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("scc-{name}-{}", std::process::id()));
            // INTENTIONAL: usually there is nothing to remove.
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl std::ops::Deref for TestDir {
        type Target = Path;

        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            // INTENTIONAL: best effort.
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The next connection to a stand-in canvas's `listener`, waited for at most 10 seconds: a call that does not come
    /// fails the test, rather than leaving it waiting for ever.
    pub(crate) fn accept(listener: &UnixListener) -> UnixStream {
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    return stream;
                }
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("the stand-in canvas was not called: {error}"),
            }
        }
    }

    /// A stand-in canvas on `socket` that reads one line and answers `answer`, as a canvas of any build might.
    pub(crate) fn stand_in(socket: &Path, answer: &str) -> thread::JoinHandle<String> {
        let listener = UnixListener::bind(socket).unwrap();
        let answer = format!("{answer}\n");
        thread::spawn(move || {
            let stream = accept(&listener);
            let mut call = String::new();
            BufReader::new(&stream).read_line(&mut call).unwrap();
            (&stream).write_all(answer.as_bytes()).unwrap();
            call
        })
    }

    fn status_call() -> Call {
        Call::new(None, Request::Status)
    }

    #[test]
    fn no_canvas_on_the_socket_says_how_to_start_one() {
        let dir = TestDir::new("none");

        let failure = call(&dir.join("c.sock"), &status_call()).unwrap_err();

        assert_eq!(failure.code, Code::NotRunning);
        assert!(failure.hint.contains("canvas start"), "{}", failure.hint);
    }

    #[test]
    fn the_answer_line_is_kept_as_it_came_with_what_this_build_does_not_know() {
        let dir = TestDir::new("line");
        let socket = dir.join("c.sock");
        let line = r#"{"ok": false, "error": {"code": "queue_full", "message": "m", "hint": "h", "retry": 3}}"#;
        let canvas = stand_in(&socket, line);

        let reply = call(&socket, &status_call()).unwrap();

        assert_eq!(reply.line, line);
        let Answer::Failed(failure) = reply.answer else {
            panic!("read as done");
        };
        assert_eq!(failure.code, Code::Unknown);
        let sent = canvas.join().unwrap();
        assert!(
            sent.contains(&format!("\"protocol\":{PROTOCOL_VERSION}")),
            "{sent}"
        );
    }

    #[test]
    fn a_canvas_that_hangs_up_mid_send_is_answered_with_its_reason() {
        let dir = TestDir::new("cut");
        let socket = dir.join("c.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        // The stand-in reads a little, answers why it stopped, and hangs up with the rest unread, as the canvas does
        // past a call's cap.
        let canvas = thread::spawn(move || {
            let mut stream = accept(&listener);
            let mut first = [0_u8; 16];
            let _ = stream.read(&mut first);
            stream
                .write_all(b"{\"ok\": false, \"error\": {\"code\": \"too_large\", \"message\": \"m\", \"hint\": \"h\"}}\n")
                .unwrap();
        });
        // Far past what the socket buffers, so that the send is still going when the stand-in hangs up.
        let big = Call::new(
            Some(Id::new("s1").unwrap()),
            Request::ItemPut {
                board: Id::new("b").unwrap(),
                item: Item {
                    links: Default::default(),
                    mark: false,
                    marks: Vec::new(),
                    actions: Vec::new(),
                    live: Default::default(),
                    id: Id::new("i").unwrap(),
                    title: None,
                    caption: None,
                    content: Content::Text {
                        text: "a".repeat(8 << 20),
                    },
                },
                transient: false,
            },
        );

        let reply = call(&socket, &big).unwrap();

        canvas.join().unwrap();
        let Answer::Failed(failure) = reply.answer else {
            panic!("read as done");
        };
        assert_eq!(failure.code, Code::TooLarge);
    }

    #[test]
    fn a_call_longer_than_the_canvas_reads_is_refused_before_it_is_sent() {
        let dir = TestDir::new("long");
        // No canvas listens here, so a call that went out would fail as not running.
        let socket = dir.join("none.sock");
        // 4 MiB of control characters keeps well within a content's cap, but each takes six bytes in the call.
        let put = Call::new(
            Some(Id::new("s1").unwrap()),
            Request::ItemPut {
                board: Id::new("b").unwrap(),
                item: Item {
                    links: Default::default(),
                    mark: false,
                    marks: Vec::new(),
                    actions: Vec::new(),
                    live: Default::default(),
                    id: Id::new("i").unwrap(),
                    title: None,
                    caption: None,
                    content: Content::Text {
                        text: "\u{1}".repeat(4 << 20),
                    },
                },
                transient: false,
            },
        );

        let failure = call(&socket, &put).unwrap_err();

        assert_eq!(failure.code, Code::TooLarge);
        assert!(
            failure.message.contains(&MAX_LINE_BYTES.to_string()),
            "{}",
            failure.message
        );
        assert!(
            failure.hint.contains("control characters"),
            "{}",
            failure.hint
        );
        assert_eq!(
            call(&socket, &status_call()).unwrap_err().code,
            Code::NotRunning
        );

        // A snapshot's moments share its call: a value within its own cap, given to 16 moments, passes the call's, and
        // the hint says why.
        let moment: symbios_canvas_protocol::Moment = serde_json::from_value(json!({
            "clocks": {"song": 4},
            "state": {"words": "w".repeat(65_536)}
        }))
        .unwrap();
        let snapshot = |moments: usize| {
            Call::new(
                Some(Id::new("s1").unwrap()),
                Request::Snapshot {
                    board: Id::new("b").unwrap(),
                    item: None,
                    size: None,
                    moments: Some(vec![moment.clone(); moments]),
                    full: false,
                    look: false,
                },
            )
        };
        let failure = call(&socket, &snapshot(16)).unwrap_err();
        assert_eq!(failure.code, Code::TooLarge);
        assert!(
            failure
                .hint
                .contains("each --at carries every --state value again"),
            "{}",
            failure.hint
        );
        assert_eq!(
            call(&socket, &snapshot(2)).unwrap_err().code,
            Code::NotRunning,
            "two such moments are within the call's cap, and go out"
        );
    }

    #[test]
    fn a_canvas_that_closes_without_answering_is_an_io_failure() {
        let dir = TestDir::new("silent");
        let socket = dir.join("c.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let canvas = thread::spawn(move || drop(accept(&listener)));

        let failure = call(&socket, &status_call()).unwrap_err();

        canvas.join().unwrap();
        assert_eq!(failure.code, Code::Io);
    }

    #[test]
    fn a_failed_answer_is_refused_with_its_line_and_a_done_one_gives_its_result() {
        let line = r#"{"ok": false, "error": {"code": "queue_full", "message": "m", "hint": "h"}}"#;
        let failed = Reply {
            line: line.to_owned(),
            answer: serde_json::from_str(line).unwrap(),
        };
        let done = Reply {
            line: r#"{"ok": true, "result": 7}"#.to_owned(),
            answer: Answer::done(7),
        };

        let refusal = failed.into_result().unwrap_err();

        assert_eq!(done.into_result(), Ok(json!(7)));
        assert_eq!(refusal.failure().code, Code::Unknown);
        assert!(matches!(refusal, Refusal::Passed { line: kept, .. } if kept == line));
    }

    #[test]
    fn only_the_version_of_a_status_is_checked() {
        let other_shapes = json!({"protocol": PROTOCOL_VERSION, "sessions": {"count": 2}});
        assert_eq!(check_protocol(&other_shapes), Ok(()));

        let later = json!({"protocol": PROTOCOL_VERSION + 1, "sessions": [1, 2]});
        assert_eq!(
            check_protocol(&later).unwrap_err().code,
            Code::ProtocolMismatch
        );

        for unreadable in [
            json!({"app": "0.1.0"}),
            json!({"protocol": "1"}),
            json!({"protocol": u64::MAX}),
        ] {
            assert_eq!(
                check_protocol(&unreadable).unwrap_err().code,
                Code::Internal,
                "{unreadable}"
            );
        }
    }
}
